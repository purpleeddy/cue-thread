//! Qwen3-ASR audio tower. The convolutions reset every second, but attention
//! is bidirectional over eight seconds. Cache each stage only at its own boundary.
use super::{
    tensor::{Array, Gpu},
    weights::{Quantized, Weights},
};
use crate::recognizer::Result;
use cue_qwen_core::BINS;

const CHUNK: usize = 100;
const PER_CHUNK: i32 = 13;
pub(super) const WINDOW: usize = 800;
pub(super) const TOKENS: i32 = 104;

// Layer norms and convolutions use dense weights and an additive bias.
struct Pair {
    w: Array,
    b: Array,
}
impl Pair {
    fn read(weights: &mut Weights, key: &str, shape: &[i32]) -> Result<Self> {
        let w = weights.floats(&format!("audio_tower.{key}.weight"), shape)?;
        let b = weights.floats(&format!("audio_tower.{key}.bias"), &shape[..1])?;
        Ok(Self { w, b })
    }

    fn norm(&self, x: &Array) -> Result<Array> {
        x.layer_norm(&self.w, &self.b)
    }
}

// The catalog uses dense audio projections. The optional offline INT8
// experiment stores the very same matrices with affine group quantization.
enum Matrix {
    Dense(Array),
    Packed(Quantized),
}

impl Matrix {
    fn load(w: &mut Weights, keys: &[&str], input: i32, output: i32) -> Result<Self> {
        if w.packed_audio() {
            let mut parts = keys
                .iter()
                .map(|key| w.quantized(&format!("audio_tower.{key}"), input, output))
                .collect::<Result<Vec<_>>>()?;
            let q = if parts.len() == 1 {
                parts.remove(0)
            } else {
                Quantized::join(&parts)?
            };
            Ok(Self::Packed(q))
        } else {
            let mut parts = keys
                .iter()
                .map(|key| w.floats(&format!("audio_tower.{key}.weight"), &[output, input]))
                .collect::<Result<Vec<_>>>()?;
            let x = if parts.len() == 1 {
                parts.remove(0)
            } else {
                Array::concat(&parts.iter().collect::<Vec<_>>(), 0)?
            };
            Ok(Self::Dense(x.transpose(&[1, 0])?))
        }
    }
    fn project(&self, x: &Array) -> Result<Array> {
        match self {
            Self::Dense(w) => x.matmul(w),
            Self::Packed(w) => w.project(x),
        }
    }
    fn collect<'a>(&'a self, arrays: &mut Vec<&'a Array>) {
        match self {
            Self::Dense(w) => arrays.push(w),
            Self::Packed(w) => arrays.extend(w.arrays()),
        }
    }
}
struct Linear {
    weight: Matrix,
    bias: Array,
}
impl Linear {
    fn load(w: &mut Weights, keys: &[&str], input: i32, output: i32) -> Result<Self> {
        let weight = Matrix::load(w, keys, input, output)?;
        let mut biases = keys
            .iter()
            .map(|key| w.floats(&format!("audio_tower.{key}.bias"), &[output]))
            .collect::<Result<Vec<_>>>()?;
        let bias = if biases.len() == 1 {
            biases.remove(0)
        } else {
            Array::concat(&biases.iter().collect::<Vec<_>>(), 0)?
        };
        Ok(Self { weight, bias })
    }
    fn apply(&self, x: &Array) -> Result<Array> {
        match &self.weight {
            Matrix::Dense(w) => x.affine(w, &self.bias),
            Matrix::Packed(w) => w.project(x)?.add(&self.bias),
        }
    }
    fn collect<'a>(&'a self, arrays: &mut Vec<&'a Array>) {
        self.weight.collect(arrays);
        arrays.push(&self.bias);
    }
}

struct Layer {
    attn_norm: Pair,
    combined: Linear,
    out: Linear,
    final_norm: Pair,
    fc1: Linear,
    fc2: Linear,
}
impl Layer {
    fn load(w: &mut Weights, index: usize) -> Result<Self> {
        let d = w.audio;
        let name = format!("layers.{index}");
        let attn = format!("{name}.self_attn");
        let combined = Linear::load(
            w,
            &[
                &format!("{attn}.q_proj"),
                &format!("{attn}.k_proj"),
                &format!("{attn}.v_proj"),
            ],
            d,
            d,
        )?;
        let layer = Self {
            attn_norm: Pair::read(w, &format!("{name}.self_attn_layer_norm"), &[d])?,
            combined,
            out: Linear::load(w, &[&format!("{attn}.out_proj")], d, d)?,
            final_norm: Pair::read(w, &format!("{name}.final_layer_norm"), &[d])?,
            fc1: Linear::load(w, &[&format!("{name}.fc1")], d, 4 * d)?,
            fc2: Linear::load(w, &[&format!("{name}.fc2")], 4 * d, d)?,
        };
        // Eagerly finish BF16 → FP16 conversion one layer at a time. Keeping
        // these lazy until the first caption would double the resident weights.
        let mut arrays = vec![
            &layer.attn_norm.w,
            &layer.attn_norm.b,
            &layer.final_norm.w,
            &layer.final_norm.b,
        ];
        for projection in [&layer.combined, &layer.out, &layer.fc1, &layer.fc2] {
            projection.collect(&mut arrays);
        }
        Array::evaluate(&arrays)?;
        Ok(layer)
    }

    fn forward(&self, x: &Array, n: i32, encoder: &Encoder) -> Result<Array> {
        let d = encoder.dim;
        let merged = self.combined.apply(&self.attn_norm.norm(x)?)?;
        let part = |index: i32| {
            merged
                .slice([0, index * d], [n, (index + 1) * d])?
                .reshape(&[1, n, d / 64, 64])?
                .transpose(&[0, 2, 1, 3])
        };
        let attn = part(0)?
            .attention(&part(1)?, &part(2)?, 64, false)?
            .transpose(&[0, 2, 1, 3])?
            .reshape(&[n, d])?;
        let x = x.add(&self.out.apply(&attn)?)?;
        let hidden = encoder.gelu(&self.fc1.apply(&self.final_norm.norm(&x)?)?)?;
        x.add(&self.fc2.apply(&hidden)?)?
            .clip(&encoder.minimum, &encoder.maximum)
    }
}

pub(super) struct Encoder {
    gpu: Gpu,
    dim: i32,
    conv: [Pair; 3],
    conv_out: Matrix,
    positions: Array,
    layers: Vec<Layer>,
    norm: Pair,
    proj1: Linear,
    proj2: Linear,
    minimum: Array,
    maximum: Array,
    inv_sqrt_two: Array,
    one: Array,
    half: Array,
}

#[derive(Default)]
pub(super) struct ConvCache {
    first: usize,
    count: usize,
    rows: Option<Array>,
}

impl Encoder {
    pub fn load(w: &mut Weights) -> Result<Self> {
        let d = w.audio;
        let mut positions = Vec::with_capacity((PER_CHUNK * d) as usize);
        let step = 10_000f32.ln() / ((d / 2 - 1) as f32);
        for time in 0..PER_CHUNK {
            let angles = (0..d / 2).map(|i| time as f32 * (-step * i as f32).exp());
            positions.extend(angles.clone().map(f32::sin));
            positions.extend(angles.map(f32::cos));
        }
        let conv = [
            Pair::read(w, "conv2d1", &[480, 3, 3, 1])?,
            Pair::read(w, "conv2d2", &[480, 3, 3, 480])?,
            Pair::read(w, "conv2d3", &[480, 3, 3, 480])?,
        ];
        let conv_out = Matrix::load(w, &["conv_out"], 7680, d)?;
        let proj1 = Linear::load(w, &["proj1"], d, d)?;
        let proj2 = Linear::load(w, &["proj2"], d, w.text)?;
        let norm = Pair::read(w, "ln_post", &[d])?;
        let mut arrays = vec![
            &conv[0].w, &conv[1].w, &conv[2].w, &conv[0].b, &conv[1].b, &conv[2].b, &norm.w,
            &norm.b,
        ];
        conv_out.collect(&mut arrays);
        proj1.collect(&mut arrays);
        proj2.collect(&mut arrays);
        Array::evaluate(&arrays)?;
        Ok(Self {
            gpu: w.gpu.clone(),
            dim: d,
            conv,
            conv_out,
            proj1,
            proj2,
            norm,
            positions: w.gpu.floats(&positions, &[PER_CHUNK, d])?,
            layers: (0..w.layers)
                .map(|i| Layer::load(w, i))
                .collect::<Result<_>>()?,
            minimum: w.gpu.floats(&[-64504.], &[])?,
            maximum: w.gpu.floats(&[64504.], &[])?,
            inv_sqrt_two: w.gpu.floats(&[std::f32::consts::FRAC_1_SQRT_2], &[])?,
            one: w.gpu.floats(&[1.], &[])?,
            half: w.gpu.floats(&[0.5], &[])?,
        })
    }

    fn gelu(&self, x: &Array) -> Result<Array> {
        x.mul(&x.mul(&self.inv_sqrt_two)?.erf()?.add(&self.one)?)?
            .mul(&self.half)
    }

    /// Work on the new chunks as a batch. A tail in a multi-chunk input
    /// must be padded *before* the convolutions. Biases affect the last token.
    fn convolve(&self, mel: &[f32], pad: bool) -> Result<Array> {
        let frames = mel.len() / BINS;
        let chunks = frames.div_ceil(CHUNK);
        let width = if pad { CHUNK } else { frames.min(CHUNK) };
        let mut padded = Vec::new();
        let samples = if frames == chunks * width {
            mel
        } else {
            padded.extend_from_slice(mel);
            padded.resize(chunks * width * BINS, 0.);
            &padded
        };
        let batch = chunks as i32;
        let mut x = self
            .gpu
            .floats(samples, &[batch, width as i32, BINS as i32, 1])?
            .transpose(&[0, 2, 1, 3])?;
        for conv in &self.conv {
            x = self.gelu(&x.conv(&conv.w)?.add(&conv.b)?)?;
        }
        let time = width.div_ceil(8) as i32;
        let x = x.transpose(&[0, 2, 3, 1])?.reshape(&[batch * time, 7680])?;
        let x = self
            .conv_out
            .project(&x)?
            .reshape(&[batch, time, self.dim])?;
        x.add(&self.positions.slice([0, 0], [time, self.dim])?)?
            .reshape(&[batch * time, self.dim])?
            .slice([0, 0], [tokens(frames), self.dim])
    }

    fn embed(&self, mel: &[f32], first: usize, cache: &mut ConvCache) -> Result<(Array, i32)> {
        let frames = mel.len() / BINS;
        let n = tokens(frames);
        // Right reflection affects up to one frame. Never reuse a chunk until
        // a later frame has arrived, even if its 100th row was already emitted.
        let complete = (frames - 1) / CHUNK;
        if cache.first != first || cache.count > complete {
            *cache = ConvCache {
                first,
                ..Default::default()
            };
        }
        // A short tail after a frozen attention window is still part of
        // a multi-chunk input. Its convolution must match a full decode.
        let tail = self.convolve(&mel[cache.count * CHUNK * BINS..], first + frames >= CHUNK)?;
        let x = if let Some(fixed) = &cache.rows {
            Array::concat(&[fixed, &tail], 0)?
        } else {
            tail
        };
        if complete > cache.count {
            cache.rows = Some(x.slice([0, 0], [complete as i32 * PER_CHUNK, self.dim])?);
            cache.count = complete;
        }
        Ok((x, n))
    }

    pub fn encode(&self, mel: &[f32], first: usize, cache: &mut ConvCache) -> Result<(Array, i32)> {
        let (x, n) = self.embed(mel, first, cache)?;
        let mut parts = Vec::new();
        for i in (0..n).step_by(TOKENS as usize) {
            let end = (i + TOKENS).min(n);
            let mut block = x.slice([i, 0], [end, self.dim])?;
            for layer in &self.layers {
                block = layer.forward(&block, end - i, self)?;
            }
            parts.push(block);
        }
        let out = if parts.len() == 1 {
            parts.remove(0)
        } else {
            Array::concat(&parts.iter().collect::<Vec<_>>(), 0)?
        };
        let h = self.norm.norm(&out)?;
        let h = self.gelu(&self.proj1.apply(&h)?)?;
        Ok((self.proj2.apply(&h)?, n))
    }
}

fn tokens(frames: usize) -> i32 {
    (frames / CHUNK) as i32 * PER_CHUNK + (frames % CHUNK).div_ceil(8) as i32
}
