//! Greedy Qwen3 decoder. The three position axes coincide for speech, so
//! standard non-interleaved RoPE gives the same rotation on all three.
use super::{
    tensor::{Array, Gpu},
    tokenizer::{Repetition, stop_repetition},
    weights::{Quantized, Weights},
};
use crate::recognizer::{DECODE_ERROR, Result};
use cue_qwen_core::{BILINGUAL, END_OF_TEXT, IM_END, LANGUAGE, other_language};

const WIDTH: i32 = 2048; // 16 query heads, dimension 128
const KV: i32 = 1024; // 8 key/value heads

struct Layer {
    input: Array,
    qkv: Quantized,
    q_norm: Array,
    k_norm: Array,
    out: Quantized,
    post: Array,
    gate_up: Quantized,
    down: Quantized,
    hidden: i32,
}
impl Layer {
    fn load(w: &mut Weights, i: usize) -> Result<Self> {
        let d = w.text;
        let hidden = 3 * d;
        let name = format!("model.layers.{i}");
        let attn = format!("{name}.self_attn");
        let mlp = format!("{name}.mlp");
        let layer = Self {
            input: w.floats(&format!("{name}.input_layernorm.weight"), &[d])?,
            qkv: Quantized::join(&[
                w.quantized(&format!("{attn}.q_proj"), d, WIDTH)?,
                w.quantized(&format!("{attn}.k_proj"), d, KV)?,
                w.quantized(&format!("{attn}.v_proj"), d, KV)?,
            ])?,
            q_norm: w.floats(&format!("{attn}.q_norm.weight"), &[128])?,
            k_norm: w.floats(&format!("{attn}.k_norm.weight"), &[128])?,
            out: w.quantized(&format!("{attn}.o_proj"), WIDTH, d)?,
            post: w.floats(&format!("{name}.post_attention_layernorm.weight"), &[d])?,
            gate_up: Quantized::join(&[
                w.quantized(&format!("{mlp}.gate_proj"), d, hidden)?,
                w.quantized(&format!("{mlp}.up_proj"), d, hidden)?,
            ])?,
            down: w.quantized(&format!("{mlp}.down_proj"), hidden, d)?,
            hidden,
        };
        let mut arrays = vec![&layer.input, &layer.q_norm, &layer.k_norm, &layer.post];
        for group in [&layer.qkv, &layer.out, &layer.gate_up, &layer.down] {
            arrays.extend(group.arrays());
        }
        Array::evaluate(&arrays)?;
        Ok(layer)
    }

    fn forward(
        &self,
        x: &Array,
        n: i32,
        offset: i32,
        cache: &mut Option<KeyValue>,
    ) -> Result<Array> {
        let all = self.qkv.project(&x.rms(&self.input, 1e-6)?)?;
        let heads = |start: i32, width: i32| {
            all.slice([0, start], [n, start + width])?
                .reshape(&[1, n, width / 128, 128])?
                .transpose(&[0, 2, 1, 3])
        };
        // The reference uses the layer default (1e-5) on the two head
        // normalizers, and the checkpoint's 1e-6 for all residuals.
        let q = heads(0, WIDTH)?.rms(&self.q_norm, 1e-5)?.rope(offset)?;
        let mut k = heads(WIDTH, KV)?.rms(&self.k_norm, 1e-5)?.rope(offset)?;
        let mut v = heads(WIDTH + KV, KV)?;
        if let Some(previous) = cache.take() {
            k = Array::concat(&[&previous.key, &k], 2)?;
            v = Array::concat(&[&previous.value, &v], 2)?;
        }
        let attended = q
            .attention(&k, &v, 128, n > 1)?
            .transpose(&[0, 2, 1, 3])?
            .reshape(&[n, WIDTH])?;
        *cache = Some(KeyValue { key: k, value: v });
        let x = x.add(&self.out.project(&attended)?)?;
        let hidden = self.gate_up.project(&x.rms(&self.post, 1e-6)?)?;
        let gate = hidden.slice([0, 0], [n, self.hidden])?.silu()?;
        let up = hidden.slice([0, self.hidden], [n, 2 * self.hidden])?;
        x.add(&self.down.project(&gate.mul(&up)?)?)
    }
}

struct KeyValue {
    key: Array,
    value: Array,
}

impl KeyValue {
    fn through(&self, positions: i32) -> Result<Self> {
        let trim = |a: &Array| a.slice([0; 4], [1, KV / 128, positions, 128]);
        Ok(Self {
            key: trim(&self.key)?,
            value: trim(&self.value)?,
        })
    }
}

pub(super) struct Prefix {
    positions: i32,
    kv: Vec<KeyValue>,
}

impl Prefix {
    fn capture(cache: &[Option<KeyValue>], positions: i32) -> Result<Self> {
        let kv = cache
            .iter()
            .map(|item| item.as_ref().ok_or(DECODE_ERROR)?.through(positions))
            .collect::<Result<_>>()?;
        Ok(Self { positions, kv })
    }
    fn fork(&self) -> Result<Vec<Option<KeyValue>>> {
        self.kv
            .iter()
            .map(|p| {
                Ok(Some(KeyValue {
                    key: p.key.share()?,
                    value: p.value.share()?,
                }))
            })
            .collect()
    }
}

pub(super) struct Decoder {
    gpu: Gpu,
    embed: Quantized,
    layers: Vec<Layer>,
    norm: Array,
    dim: i32,
}

/// A fixed prefix can cover complete attention windows only. The trailing
/// prompt and the ASR text always belong to the mutable part of the cache.
pub(super) struct Input<'a> {
    pub head: &'a [i32],
    pub audio: &'a Array,
    pub length: i32,
    pub tail: &'a [i32],
    pub freeze: i32,
    pub draft: &'a [usize],
    pub automatic: bool,
    pub limit: usize,
}

/// Predictions past the first mismatch depend on a rejected token. Neither
/// those predictions nor the corresponding KV entries can be used again.
/// Return the first mismatch or successor together with its already evaluated
/// MLX slice. A stop prediction ends generation even if the draft disagrees.
fn verify<T>(
    ids: &mut Vec<usize>,
    draft: &[usize],
    mut prediction: impl FnMut(i32) -> Result<(usize, T)>,
) -> Result<Option<(usize, T)>> {
    let start = ids.len();
    loop {
        let i = ids.len() - start;
        let (id, token) = prediction(i as i32)?;
        if matches!(id, END_OF_TEXT | IM_END) {
            return Ok(None);
        }
        if draft.get(i) != Some(&id) {
            return Ok(Some((id, token)));
        }
        ids.push(id);
        if stop_repetition(ids, start).is_some() {
            return Ok(None);
        }
    }
}

fn bounded_draft(draft: &[usize], limit: usize) -> &[usize] {
    // Reserve one position for the first new token or end marker.
    let max = crate::recognizer::streaming::MAX_DRAFT.min(limit.saturating_sub(1));
    &draft[..draft.len().min(max)]
}

impl Decoder {
    pub fn load(w: &mut Weights) -> Result<Self> {
        let dim = w.text;
        let embed = w.quantized("model.embed_tokens", dim, 151936)?;
        Array::evaluate(&embed.arrays())?;
        Ok(Self {
            gpu: w.gpu.clone(),
            dim,
            embed,
            layers: (0..28).map(|i| Layer::load(w, i)).collect::<Result<_>>()?,
            norm: w.floats("model.norm.weight", &[dim])?,
        })
    }

    fn logits(
        &self,
        mut x: Array,
        n: i32,
        offset: i32,
        cache: &mut [Option<KeyValue>],
        predict: i32,
    ) -> Result<Array> {
        for (layer, history) in self.layers.iter().zip(cache) {
            x = layer.forward(&x, n, offset, history)?;
        }
        // The causal mask lets us verify previous hypotheses and predict
        // their successor in one pass over the newly encoded audio.
        let last = x
            .slice([n - predict, 0], [n, self.dim])?
            .rms(&self.norm, 1e-6)?;
        self.embed.project(&last)
    }

    fn language(&self, logits: &Array) -> Result<(usize, Array)> {
        let [en, ko] = BILINGUAL.map(|i| i as i32);
        let english = logits.slice([1, en], [2, en + 1])?;
        let korean = logits.slice([1, ko], [2, ko + 1])?;
        let best = Array::concat(&[&english, &korean], 1)?.argmax()?.token()?;
        let id = BILINGUAL[best];
        Ok((id, self.gpu.ids(&[id as i32])?))
    }

    /// Return whether a third language won before applying the bilingual constraint.
    pub fn generate(
        &self,
        input: Input<'_>,
        prefix: &mut Option<Prefix>,
        ids: &mut Vec<usize>,
    ) -> Result<bool> {
        if input.limit == 0 {
            return Err(DECODE_ERROR);
        }
        let cached_audio = prefix.is_some();
        let bilingual = input.automatic && ids.is_empty() && input.limit > 1;
        // Verify the marker along with the prompt. Only if it matches
        // does row 1 select a language. Never filter the spoken words.
        let draft = if bilingual && input.draft.first() != Some(&LANGUAGE) {
            &[LANGUAGE][..]
        } else {
            bounded_draft(input.draft, input.limit)
        };
        let mut context = input.tail.to_vec();
        context.extend(ids.iter().chain(draft).map(|&id| id as i32));
        let tail = self.embed.rows(&self.gpu.ids(&context)?)?;
        let (mut cache, mut offset, mut n, x) = if let Some(fixed) = prefix.as_ref() {
            (
                fixed.fork()?,
                fixed.positions,
                input.length + context.len() as i32,
                Array::concat(&[input.audio, &tail], 0)?,
            )
        } else {
            let head = self.embed.rows(&self.gpu.ids(input.head)?)?;
            (
                self.layers.iter().map(|_| None).collect(),
                0,
                input.length + (input.head.len() + context.len()) as i32,
                Array::concat(&[&head, input.audio, &tail], 0)?,
            )
        };
        let start = ids.len();
        let logits = self.logits(x, n, offset, &mut cache, 1 + draft.len() as i32)?;
        if input.freeze > 0 && prefix.is_none() {
            *prefix = Some(Prefix::capture(
                &cache,
                input.head.len() as i32 + input.freeze,
            )?);
        }
        let mut redirected = false;
        let mut known = None;
        let mut token = if draft.is_empty() {
            logits.argmax()?
        } else {
            let token = logits.argmax_rows()?;
            token.eval()?;
            let Some((id, row)) = verify(ids, draft, |i| {
                let row = token.slice([i], [i + 1])?;
                let id = row.token()?;
                if bilingual && i == 1 && other_language(id) {
                    redirected = true;
                    return self.language(&logits);
                }
                Ok((id, row))
            })?
            else {
                return Ok(redirected);
            };
            known = Some(id);
            let accepted = ids.len() - start;
            let rejected = draft.len() - accepted;
            if rejected > 0 {
                n -= rejected as i32;
                for kv in cache.iter_mut().flatten() {
                    *kv = kv.through(offset + n)?;
                }
            }
            row
        };
        drop(logits);
        for used in (ids.len() - start)..input.limit {
            // Only unknown predictions need GPU submission. Overlap their
            // evaluation with building the lazy graph when another step fits.
            let next = if used + 1 < input.limit {
                if known.is_none() {
                    token.submit()?;
                }
                offset += n;
                n = 1;
                Some(
                    self.logits(
                        self.embed.rows(&token.reshape(&[1])?)?,
                        1,
                        offset,
                        &mut cache,
                        1,
                    )?
                    .argmax()?,
                )
            } else {
                None
            };
            let id = known.take().map_or_else(|| token.token(), Ok)?;
            if matches!(id, END_OF_TEXT | IM_END) {
                return Ok(redirected);
            }
            ids.push(id);
            match stop_repetition(ids, start) {
                Some(Repetition::Stop) => return Ok(redirected),
                Some(Repetition::RetryWithoutText) => {
                    // Reuse the same encoded audio. If this call just
                    // captured a window, the input still contains it.
                    if !cached_audio {
                        *prefix = None;
                    }
                    drop(cache);
                    ids.clear();
                    // Empty text makes this a single bounded retry.
                    return self.generate(
                        Input {
                            draft: &[],
                            ..input
                        },
                        prefix,
                        ids,
                    );
                }
                None => {}
            }
            token = next.ok_or(DECODE_ERROR)?;
        }
        Err(DECODE_ERROR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_verified_prefix_survives_a_mismatch() {
        let draft = [2, 4, 6, 8, 10];
        for n in 0..=draft.len() {
            let mut ids = vec![10, 20];
            let mut reads = Vec::new();
            let successor = verify(&mut ids, &draft, |i| {
                let i = i as usize;
                assert!(i <= n, "lookup beyond the first rejected prediction");
                reads.push(i);
                Ok((if i == n { 7 } else { draft[i] }, i))
            })
            .unwrap();
            assert_eq!(successor, Some((7, n)));
            assert_eq!(reads, (0..=n).collect::<Vec<_>>());
            assert_eq!(&ids[..2], [10, 20]);
            assert_eq!(&ids[2..], &draft[..n]);
        }
    }

    #[test]
    fn predicted_stop_before_or_after_the_draft_never_requests_a_successor() {
        let draft = [12, 34, 56];
        for stop in [IM_END, END_OF_TEXT] {
            for n in 0..=draft.len() {
                let mut ids = vec![7];
                let mut reads = 0;
                let next = verify(&mut ids, &draft, |i| {
                    let i = i as usize;
                    assert_eq!(i, reads);
                    assert!(i <= n);
                    reads += 1;
                    Ok((if i == n { stop } else { draft[i] }, i))
                })
                .unwrap();
                assert_eq!(next, None);
                assert_eq!(reads, n + 1);
                assert_eq!(&ids[1..], &draft[..n]);
            }
        }
    }

    #[test]
    fn verification_honors_generation_budget_end_tokens_and_repetition() {
        let draft = [1, 2, 3];
        assert!(bounded_draft(&draft, 0).is_empty());
        assert!(bounded_draft(&draft, 1).is_empty());
        assert_eq!(bounded_draft(&draft, 3), [1, 2]);
        assert_eq!(bounded_draft(&draft, 256), draft);
        assert_eq!(bounded_draft(&[0; 256], 256).len(), 10);
        let mut ids = vec![7];
        let limited = bounded_draft(&draft, 3);
        let successor = verify(&mut ids, limited, |i| {
            let i = i as usize;
            Ok((draft[i], i))
        })
        .unwrap();
        assert_eq!(ids, [7, 1, 2]);
        assert_eq!(successor, Some((3, 2)));
        for stop in [IM_END, END_OF_TEXT] {
            let mut ids = vec![7];
            assert_eq!(verify(&mut ids, &[stop], |_| Ok((stop, ()))).unwrap(), None);
            assert_eq!(ids, [7]);
        }
        let mut ids = vec![3, 7];
        assert_eq!(verify(&mut ids, &[5; 25], |_| Ok((5, ()))).unwrap(), None);
        assert_eq!(ids, [3, 7, 5]);
        assert!(verify::<()>(&mut ids, &[1], |_| Err(DECODE_ERROR)).is_err());
    }
}
