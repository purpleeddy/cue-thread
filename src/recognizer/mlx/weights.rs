//! Only catalog tensors are loaded. Keys, shapes, dtype and the one local
//! filename are all known independently of the checkpoint's index.
use super::tensor::{Array, Gpu};
use crate::recognizer::{LOAD_ERROR, Result};
use cue_qwen_core::{Architecture, Dtype, Shard};
use std::path::Path;

pub(super) struct Weights {
    pub gpu: Gpu,
    pub audio: i32,
    pub layers: usize,
    pub text: i32,
    pub bits: i32,
    shard: Shard,
}

impl Weights {
    pub fn open(root: &Path) -> Result<Self> {
        #[cfg(feature = "model-lab")]
        let config = Architecture::open_mlx_lab(root);
        #[cfg(not(feature = "model-lab"))]
        let config = Architecture::open(root);
        let config = config.map_err(|_| LOAD_ERROR)?;
        let bits = config.bits.ok_or(LOAD_ERROR)? as i32;
        Ok(Self {
            shard: Shard::open(&root.join("model.safetensors")).map_err(|_| LOAD_ERROR)?,
            gpu: Gpu::open()?,
            audio: config.audio_dim as i32,
            layers: config.audio_layers,
            text: config.text_dim as i32,
            bits,
        })
    }
    fn read(&mut self, key: &str, shape: &[i32], types: &[Dtype]) -> Result<Array> {
        let dims: Vec<_> = shape.iter().map(|&d| d as usize).collect();
        let (dtype, bytes) = self
            .shard
            .read(key, &dims, types)
            .map_err(|_| LOAD_ERROR)?
            .ok_or(LOAD_ERROR)?;
        self.gpu.weight(shape, dtype, bytes)
    }

    pub fn floats(&mut self, key: &str, shape: &[i32]) -> Result<Array> {
        self.read(key, shape, &[Dtype::BF16, Dtype::F16, Dtype::F32])
    }

    pub fn packed_audio(&self) -> bool {
        self.shard.dtype("audio_tower.conv_out.weight") == Some(Dtype::U32)
    }

    pub fn quantized(&mut self, key: &str, input: i32, output: i32) -> Result<Quantized> {
        let bits = if key.starts_with("audio_tower.") {
            8
        } else {
            self.bits
        };
        let groups = [output, input / 64];
        let data = self.read(
            &format!("{key}.weight"),
            &[output, input * bits / 32],
            &[Dtype::U32],
        )?;
        let scale = self.floats(&format!("{key}.scales"), &groups)?;
        let bias = self.floats(&format!("{key}.biases"), &groups)?;
        Ok(Quantized {
            data,
            scale,
            bias,
            bits,
        })
    }
}

pub(super) struct Quantized {
    data: Array,
    scale: Array,
    bias: Array,
    bits: i32,
}

impl Quantized {
    /// One kernel for compatible projections. Concatenate already quantized
    /// rows and side tables together, without changing any quantization value.
    pub fn join(parts: &[Self]) -> Result<Self> {
        let bits = parts.first().ok_or(LOAD_ERROR)?.bits;
        let join =
            |get: fn(&Self) -> &Array| Array::concat(&parts.iter().map(get).collect::<Vec<_>>(), 0);
        Ok(Self {
            data: join(|q| &q.data)?,
            scale: join(|q| &q.scale)?,
            bias: join(|q| &q.bias)?,
            bits,
        })
    }
    pub fn arrays(&self) -> [&Array; 3] {
        [&self.data, &self.scale, &self.bias]
    }
    pub fn project(&self, x: &Array) -> Result<Array> {
        x.quantized(&self.data, &self.scale, &self.bias, self.bits)
    }
    pub fn rows(&self, ids: &Array) -> Result<Array> {
        self.data
            .gather(ids)?
            .unpack(&self.scale.gather(ids)?, &self.bias.gather(ids)?, self.bits)
    }
}
