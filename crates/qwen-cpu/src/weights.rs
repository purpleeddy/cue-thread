use crate::Result;
use cue_qwen_core::{Architecture, Dtype, Shard};
use std::path::Path;

pub struct Weights {
    shards: Vec<Shard>,
    pub audio_dim: usize,
    pub audio_layers: usize,
    pub text_dim: usize,
}

impl Weights {
    pub fn open(root: &Path) -> Result<Self> {
        let Architecture {
            audio_dim,
            audio_layers,
            text_dim,
            bits,
        } = Architecture::open(root)?;
        if bits.is_some() {
            return Err("Expected the portable Qwen checkpoint".into());
        }
        let files = if audio_dim == 896 {
            &["model.safetensors"][..]
        } else {
            &[
                "model-00001-of-00002.safetensors",
                "model-00002-of-00002.safetensors",
            ][..]
        };
        let shards = files
            .iter()
            .map(|file| Shard::open(&root.join(file)))
            .collect::<Result<_>>()?;
        Ok(Self {
            shards,
            audio_dim,
            audio_layers,
            text_dim,
        })
    }
    pub fn bf16(&mut self, name: &str, shape: &[usize]) -> Result<Vec<u8>> {
        let name = format!("thinker.{name}");
        for shard in &mut self.shards {
            if let Some((_, bytes)) = shard.read(&name, shape, &[Dtype::BF16])? {
                return Ok(bytes);
            }
        }
        Err(format!("Missing Qwen tensor {name}").into())
    }
    pub fn floats(&mut self, name: &str, shape: &[usize]) -> Result<Vec<f32>> {
        Ok(expand(&self.bf16(name, shape)?))
    }
}

// BF16 is the upper half of an IEEE 754 float. All computation is in f32.
#[inline]
pub fn bf16(value: [u8; 2]) -> f32 {
    f32::from_bits(u32::from(u16::from_le_bytes(value)) << 16)
}

pub fn expand(bytes: &[u8]) -> Vec<f32> {
    bytes.as_chunks::<2>().0.iter().copied().map(bf16).collect()
}

#[test]
fn every_bf16_word_preserves_its_exact_bits() {
    let bytes: Vec<_> = (0..=u16::MAX).flat_map(u16::to_le_bytes).collect();
    let expanded = expand(&bytes);
    assert_eq!(expanded.len(), 65536);
    for (word, value) in expanded.iter().enumerate() {
        let [lo, hi] = (word as u16).to_le_bytes();
        assert_eq!(value.to_le_bytes(), [0, 0, lo, hi]);
    }
}
