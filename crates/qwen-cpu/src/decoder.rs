use crate::Result;
use crate::ops::{Norm, Projection, add, attention};
use crate::weights::Weights;
use rten_simd::SimdUnaryOp;
use rten_vecmath::Silu;

#[cfg(test)]
mod tests;

const HEAD: usize = 128;
const WIDTH: usize = 16 * HEAD;
const KV: usize = 8 * HEAD;
const VOCAB: usize = 151936;
const BLOCK: usize = 4;
use cue_qwen_core::{
    ASR_TEXT, BILINGUAL, END_OF_TEXT, IM_END, LANGUAGE, PREFIX, SUFFIX, language_tokens,
    other_language,
};

#[derive(Default)]
struct Cache {
    keys: Vec<f32>,
    values: Vec<f32>,
}

impl Cache {
    fn context(&self, q: &[f32], verify: bool) -> Result<Vec<f32>> {
        if !verify {
            return attention(q, &self.keys, &self.values, WIDTH, HEAD, true);
        }
        // Use exactly one query and its original context length. Padding
        // future scores can change the GEMV or softmax reduction order.
        let past = self.keys.len() / KV - q.len() / WIDTH;
        let mut result = Vec::with_capacity(q.len());
        for (i, query) in q.as_chunks::<WIDTH>().0.iter().enumerate() {
            let end = (past + i + 1) * KV;
            result.extend(attention(
                query,
                &self.keys[..end],
                &self.values[..end],
                WIDTH,
                HEAD,
                true,
            )?);
        }
        Ok(result)
    }
}

// The mismatching row predicts the replacement token. Keep that row,
// dropping only inputs that followed it and depended on a rejected ID.
fn rewind(cache: &mut [Cache], offset: &mut usize, discarded: usize) {
    *offset -= discarded;
    for layer in cache {
        layer.keys.truncate(*offset * KV);
        layer.values.truncate(*offset * KV);
    }
}

// The three position axes have identical indices for this ASR prompt.
fn rotary(x: &mut [f32], width: usize, angles: &[(f32, f32)]) {
    for (row, positions) in x
        .chunks_exact_mut(width)
        .zip(angles.as_chunks::<{ HEAD / 2 }>().0)
    {
        for head in row.as_chunks_mut::<HEAD>().0 {
            let (a, b) = head.split_at_mut(HEAD / 2);
            for (i, &(sin, cos)) in positions.iter().enumerate() {
                (a[i], b[i]) = (a[i] * cos - b[i] * sin, b[i] * cos + a[i] * sin);
            }
        }
    }
}

struct Layer {
    input: Norm,
    q: Projection,
    q_norm: Norm,
    k: Projection,
    k_norm: Norm,
    v: Projection,
    out: Projection,
    post: Norm,
    up: Projection,
    gate: Projection,
    down: Projection,
}

impl Layer {
    fn load(w: &mut Weights, index: usize) -> Result<Self> {
        let d = w.text_dim;
        let name = format!("model.layers.{index}");
        let attn = format!("{name}.self_attn");
        Ok(Self {
            input: Norm::load(w, &format!("{name}.input_layernorm"), d, false)?,
            q: Projection::load(w, &format!("{attn}.q_proj"), d, WIDTH)?,
            q_norm: Norm::load(w, &format!("{attn}.q_norm"), HEAD, false)?,
            k: Projection::load(w, &format!("{attn}.k_proj"), d, KV)?,
            k_norm: Norm::load(w, &format!("{attn}.k_norm"), HEAD, false)?,
            v: Projection::load(w, &format!("{attn}.v_proj"), d, KV)?,
            out: Projection::load(w, &format!("{attn}.o_proj"), WIDTH, d)?,
            post: Norm::load(w, &format!("{name}.post_attention_layernorm"), d, false)?,
            up: Projection::load(w, &format!("{name}.mlp.up_proj"), d, 3 * d)?,
            gate: Projection::load(w, &format!("{name}.mlp.gate_proj"), d, 3 * d)?,
            down: Projection::load(w, &format!("{name}.mlp.down_proj"), 3 * d, d)?,
        })
    }

    fn apply(&self, x: &mut [f32], angles: &[(f32, f32)], cache: &mut Cache) -> Result<()> {
        let n = self.input.apply(x);
        // Only the initial prompt uses tiled GEMM and its expansion buffers.
        let rows = angles.len() / (HEAD / 2);
        let prompt = cache.keys.is_empty();
        let verify = !prompt && rows > 1;
        let project = |p: &Projection, x: &[f32]| if verify { p.batch(x) } else { p.apply(x) };
        let project_q = || -> Result<_> { Ok(self.q_norm.apply(&project(&self.q, &n)?)) };
        let project_k = || -> Result<_> { Ok(self.k_norm.apply(&project(&self.k, &n)?)) };
        let project_v = || project(&self.v, &n);
        let (q, (k, v)) = if !prompt {
            rayon::join(project_q, || rayon::join(project_k, project_v))
        } else {
            (project_q(), (project_k(), project_v()))
        };
        let (mut q, mut k) = (q?, k?);
        rotary(&mut q, WIDTH, angles);
        rotary(&mut k, KV, angles);
        cache.keys.extend(k);
        cache.values.extend(v?);
        let context = cache.context(&q, verify)?;
        add(x, &project(&self.out, &context)?);
        let n = self.post.apply(x);
        let gate = || -> Result<_> {
            let mut h = project(&self.gate, &n)?;
            let width = if verify { h.len() / rows } else { h.len() };
            for row in h.chunks_exact_mut(width) {
                Silu {}.map_mut(row);
            }
            Ok(h)
        };
        let up = || project(&self.up, &n);
        let (gate, up) = if !prompt {
            rayon::join(gate, up)
        } else {
            (gate(), up())
        };
        let mut h = gate?;
        for (v, up) in h.iter_mut().zip(up?) {
            *v *= up;
        }
        add(x, &project(&self.down, &h)?);
        Ok(())
    }
}

// Vocabulary::text skips all special IDs, including the terminal. In
// automatic mode discard everything through the last language marker.
pub(super) fn transcript(raw: &[usize], auto: bool) -> &[usize] {
    if auto && cue_qwen_core::incomplete_header(raw) {
        return &[];
    }
    if auto && let Some(i) = raw.iter().rposition(|&t| t == ASR_TEXT) {
        return &raw[i + 1..];
    }
    raw
}

fn greedy(logits: &[f32], language_name: bool) -> Result<usize> {
    let mut token = 0;
    for (i, &score) in logits.iter().enumerate() {
        if !score.is_finite() {
            return Err("Non-finite Qwen logits".into());
        }
        if score > logits[token] {
            token = i;
        }
    }
    if language_name && other_language(token) {
        let [en, ko] = BILINGUAL;
        token = if logits[ko] > logits[en] { ko } else { en };
    }
    Ok(token)
}

pub struct Decoder {
    dim: usize,
    embed: Projection,
    layers: Vec<Layer>,
    norm: Norm,
}

impl Decoder {
    pub fn load(w: &mut Weights) -> Result<Self> {
        let d = w.text_dim;
        Ok(Self {
            dim: d,
            // Architecture::open requires tied embeddings. Both portable
            // checkpoints store a duplicate lm_head that we can skip.
            embed: Projection::load(w, "model.embed_tokens", d, VOCAB)?,
            layers: (0..28).map(|i| Layer::load(w, i)).collect::<Result<_>>()?,
            norm: Norm::load(w, "model.norm", d, false)?,
        })
    }

    pub fn generate(
        &self,
        audio: &[f32],
        language: Option<&str>,
        limit: usize,
        mut prior: &[usize],
    ) -> Result<Vec<usize>> {
        let forced = language_tokens(language)?;
        let mut x = Vec::new();
        for &token in PREFIX {
            x.extend(self.embed.row(token));
        }
        x.extend_from_slice(audio);
        for &token in SUFFIX.iter().chain(forced) {
            x.extend(self.embed.row(token));
        }

        let mut cache: Vec<_> = self.layers.iter().map(|_| Cache::default()).collect();
        let mut offset = 0;
        let mut raw = Vec::new();
        let frequencies: Vec<_> = (0..HEAD / 2)
            .map(|i| 1_000_000f32.powf(-(2. * i as f32) / HEAD as f32))
            .collect();
        while raw.len() < limit {
            // Always evaluate the full prompt alone. A later block starts
            // with the already verified seed and at most three proposals.
            let mut rows = 1;
            if let Some(&seed) = raw.last() {
                x = self.embed.row(seed);
                rows = BLOCK.min(1 + prior.len()).min(limit - raw.len());
                for &id in &prior[..rows - 1] {
                    x.extend(self.embed.row(id));
                }
            }
            let end = offset + x.len() / self.dim;
            let angles: Vec<_> = (offset..end)
                .flat_map(|t| frequencies.iter().map(move |f| (t as f32 * f).sin_cos()))
                .collect();
            offset = end;
            for (layer, kv) in self.layers.iter().zip(&mut cache) {
                layer.apply(&mut x, &angles, kv)?;
            }
            let last = self.norm.apply(&x[x.len() - rows * self.dim..]);
            let logits = if rows == 1 {
                self.embed.apply(&last)?
            } else {
                self.embed.batch(&last)?
            };
            for (i, scores) in logits.as_chunks::<VOCAB>().0.iter().enumerate() {
                let token = greedy(scores, language.is_none() && raw == [LANGUAGE])?;
                raw.push(token);
                if matches!(token, END_OF_TEXT | IM_END) {
                    return Ok(raw);
                }
                if let Some((&expected, rest)) = prior.split_first() {
                    if expected != token {
                        rewind(&mut cache, &mut offset, rows - i - 1);
                        prior = &[];
                        break;
                    }
                    prior = rest;
                }
            }
        }
        Err("ASR exhausted its token limit".into())
    }
}

#[test]
#[ignore = "requires CUE_QWEN_MODEL pointing to a portable catalog checkpoint"]
fn catalog_embeddings_are_tied() {
    let path = std::env::var_os("CUE_QWEN_MODEL").unwrap();
    let mut weights = Weights::open(std::path::Path::new(&path)).unwrap();
    let shape = [VOCAB, weights.text_dim];
    let embedding = weights.bf16("model.embed_tokens.weight", &shape).unwrap();
    let head = weights.bf16("lm_head.weight", &shape).unwrap();
    assert!(embedding == head, "checkpoint has distinct output weights");
}
