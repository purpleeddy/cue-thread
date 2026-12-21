use crate::Result;
use crate::ops::{Norm, add, attention, linear};
use crate::weights::Weights;
use cue_qwen_core::BINS;
use rten_simd::SimdUnaryOp;
use rten_vecmath::Gelu;

const CHANNELS: usize = 480;
const CHUNK: usize = 100;
const TOKENS: usize = CHUNK.div_ceil(8);
const WINDOW: usize = 8 * TOKENS;

struct Dense {
    width: usize,
    weights: Vec<f32>,
    bias: Vec<f32>,
}

impl Dense {
    fn load(w: &mut Weights, name: &str, width: usize, outputs: usize) -> Result<Self> {
        Ok(Self {
            width,
            weights: w.floats(&format!("{name}.weight"), &[outputs, width])?,
            bias: w.floats(&format!("{name}.bias"), &[outputs])?,
        })
    }

    fn conv(w: &mut Weights, number: usize, channels: usize) -> Result<Self> {
        let name = format!("audio_tower.conv2d{number}");
        let src = w.floats(&format!("{name}.weight"), &[CHANNELS, channels, 3, 3])?;
        // Input rows are laid out as [time, frequency, channel]. Transpose
        // each kernel once to allow contiguous copies of the channel vectors.
        let mut weights = vec![0.; src.len()];
        for (i, row) in weights.chunks_exact_mut(channels * 9).enumerate() {
            for dt in 0..3 {
                for df in 0..3 {
                    for c in 0..channels {
                        row[(dt * 3 + df) * channels + c] =
                            src[(i * channels + c) * 9 + df * 3 + dt];
                    }
                }
            }
        }
        Ok(Self {
            width: 9 * channels,
            weights,
            bias: w.floats(&format!("{name}.bias"), &[CHANNELS])?,
        })
    }

    fn apply(&self, x: &[f32]) -> Result<Vec<f32>> {
        linear(x, self.width, &self.weights, Some(&self.bias))
    }

    fn convolve(&self, x: &[f32], bins: usize) -> Result<Vec<f32>> {
        let channels = self.width / 9;
        let frames = x.len() / (bins * channels);
        let mut patches = vec![0.; frames.div_ceil(2) * (bins / 2) * self.width];
        for (i, patch) in patches.chunks_exact_mut(self.width).enumerate() {
            let t = i / (bins / 2) * 2;
            let f = i % (bins / 2) * 2;
            for (j, dst) in patch.chunks_exact_mut(channels).enumerate() {
                let time = (t + j / 3).wrapping_sub(1);
                let freq = (f + j % 3).wrapping_sub(1);
                if time < frames && freq < bins {
                    let start = (time * bins + freq) * channels;
                    dst.copy_from_slice(&x[start..start + channels]);
                }
            }
        }
        let mut output = self.apply(&patches)?;
        Gelu {}.map_mut(&mut output);
        Ok(output)
    }
}

struct Layer {
    before_attention: Norm,
    q: Dense,
    k: Dense,
    v: Dense,
    out: Dense,
    before_mlp: Norm,
    fc1: Dense,
    fc2: Dense,
}

impl Layer {
    fn load(w: &mut Weights, index: usize) -> Result<Self> {
        let d = w.audio_dim;
        let name = format!("audio_tower.layers.{index}");
        let attn = format!("{name}.self_attn");
        Ok(Self {
            before_attention: Norm::load(w, &format!("{name}.self_attn_layer_norm"), d, true)?,
            q: Dense::load(w, &format!("{attn}.q_proj"), d, d)?,
            k: Dense::load(w, &format!("{attn}.k_proj"), d, d)?,
            v: Dense::load(w, &format!("{attn}.v_proj"), d, d)?,
            out: Dense::load(w, &format!("{attn}.out_proj"), d, d)?,
            before_mlp: Norm::load(w, &format!("{name}.final_layer_norm"), d, true)?,
            fc1: Dense::load(w, &format!("{name}.fc1"), d, 4 * d)?,
            fc2: Dense::load(w, &format!("{name}.fc2"), 4 * d, d)?,
        })
    }

    fn apply(&self, x: &mut [f32]) -> Result<()> {
        let n = self.before_attention.apply(x);
        let q = self.q.apply(&n)?;
        let k = self.k.apply(&n)?;
        let v = self.v.apply(&n)?;
        let h = attention(&q, &k, &v, self.q.width, 64, false)?;
        add(x, &self.out.apply(&h)?);
        let mut h = self.fc1.apply(&self.before_mlp.apply(x))?;
        Gelu {}.map_mut(&mut h);
        add(x, &self.fc2.apply(&h)?);
        Ok(())
    }
}

/// Reuse only a common prefix of *complete* one-second chunks.
/// Both late peaks and right-edge reflection can change values in
/// previous rows. Matching audio length or peak alone is insufficient.
#[derive(Default)]
pub(super) struct Cache {
    features: Box<[f32]>,
    projected: Box<[f32]>,
    attended: Box<[f32]>,
}

const FEATURE_CHUNK: usize = CHUNK * BINS;
const CHUNKS_PER_WINDOW: usize = WINDOW / TOKENS;

impl Cache {
    fn common_chunks(&self, features: &[f32]) -> usize {
        self.features
            .as_chunks::<FEATURE_CHUNK>()
            .0
            .iter()
            .zip(features.as_chunks::<FEATURE_CHUNK>().0)
            .take_while(|(a, b)| a.iter().zip(*b).all(|(x, y)| x.to_bits() == y.to_bits()))
            .count()
    }
}

pub struct Encoder {
    convs: [Dense; 3],
    conv_out: Vec<f32>,
    positions: Vec<f32>,
    layers: Vec<Layer>,
    post: Norm,
    proj1: Dense,
    proj2: Dense,
}

impl Encoder {
    pub fn load(w: &mut Weights) -> Result<Self> {
        let d = w.audio_dim;
        let mut positions = vec![0.; TOKENS * d];
        let step = 10_000f32.ln() / (d / 2 - 1) as f32;
        for (t, pos) in positions.chunks_exact_mut(d).enumerate() {
            for i in 0..d / 2 {
                (pos[i], pos[i + d / 2]) = (t as f32 * (-step * i as f32).exp()).sin_cos();
            }
        }
        Ok(Self {
            convs: [
                Dense::conv(w, 1, 1)?,
                Dense::conv(w, 2, CHANNELS)?,
                Dense::conv(w, 3, CHANNELS)?,
            ],
            conv_out: w.floats("audio_tower.conv_out.weight", &[d, CHANNELS * (BINS / 8)])?,
            positions,
            layers: (0..w.audio_layers)
                .map(|i| Layer::load(w, i))
                .collect::<Result<_>>()?,
            post: Norm::load(w, "audio_tower.ln_post", d, true)?,
            proj1: Dense::load(w, "audio_tower.proj1", d, d)?,
            proj2: Dense::load(w, "audio_tower.proj2", d, w.text_dim)?,
        })
    }

    pub fn encode(&self, features: &[f32], cache: Option<&mut Cache>) -> Result<Vec<f32>> {
        let d = self.proj1.width;
        let padded = features.len().min(CHUNK * BINS);
        let common = cache.as_deref().map_or(0, |c| c.common_chunks(features));
        let mut hidden = Vec::with_capacity(features.len().div_ceil(FEATURE_CHUNK) * TOKENS * d);
        if let Some(prior) = &cache {
            hidden.extend_from_slice(&prior.projected[..common * TOKENS * d]);
        }
        for chunk in features[common * FEATURE_CHUNK..].chunks(FEATURE_CHUNK) {
            let count = (chunk.len() / BINS).div_ceil(8);
            let mut x = chunk.to_vec();
            x.resize(padded, 0.);
            for (i, conv) in self.convs.iter().enumerate() {
                x = conv.convolve(&x, BINS >> i)?;
            }
            // Flatten frequency inside channels for the last projection.
            let width = CHANNELS * (BINS / 8);
            let mut flat = vec![0.; count * width];
            for (frame, row) in x.chunks_exact(width).zip(flat.chunks_exact_mut(width)) {
                for (i, v) in frame.iter().enumerate() {
                    row[(i % CHANNELS) * (BINS / 8) + i / CHANNELS] = *v;
                }
            }
            let mut projected = linear(&flat, width, &self.conv_out, None)?;
            add(&mut projected, &self.positions[..count * d]);
            hidden.extend(projected);
        }
        let complete = features.len() / FEATURE_CHUNK;
        let projected: Option<Box<[f32]>> = cache
            .as_ref()
            .map(|_| hidden[..complete * TOKENS * d].into());
        // The attention is bidirectional. Even when a short last chunk
        // already emits 13 tokens, the window can still change.
        let ready = common / CHUNKS_PER_WINDOW * WINDOW * d;
        if let Some(prior) = &cache {
            hidden[..ready].copy_from_slice(&prior.attended[..ready]);
        }
        for window in hidden[ready..].chunks_mut(WINDOW * d) {
            for layer in &self.layers {
                layer.apply(window)?;
            }
        }
        if let (Some(cache), Some(projected)) = (cache, projected) {
            *cache = Cache {
                features: features[..complete * FEATURE_CHUNK].into(),
                projected,
                attended: hidden[..complete / CHUNKS_PER_WINDOW * WINDOW * d].into(),
            };
        }
        let mut out = self.proj1.apply(&self.post.apply(&hidden))?;
        Gelu {}.map_mut(&mut out);
        self.proj2.apply(&out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_never_crosses_a_change_in_a_normalized_frame() {
        let mut features = vec![0.; FEATURE_CHUNK * (CHUNKS_PER_WINDOW + 1)];
        let cache = Cache {
            features: features.clone().into_boxed_slice(),
            ..Default::default()
        };
        assert_eq!(cache.common_chunks(&features), CHUNKS_PER_WINDOW + 1);
        let end = FEATURE_CHUNK * CHUNKS_PER_WINDOW;
        assert_eq!(
            cache.common_chunks(&features[..end - 1]),
            CHUNKS_PER_WINDOW - 1
        );
        features[end - 1] = -0.;
        assert_eq!(cache.common_chunks(&features), CHUNKS_PER_WINDOW - 1);
        features[0] = f32::from_bits(1);
        assert_eq!(cache.common_chunks(&features), 0);
    }
}
