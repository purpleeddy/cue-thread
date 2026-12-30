//! Read only the catalog's two local layouts. Never follow paths from an index.
use crate::Result;
pub use safetensors::tensor::Dtype;
use safetensors::tensor::Metadata;
use serde::Deserialize;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Deserialize)]
struct Config {
    model_type: String,
    thinker_config: Thinker,
    quantization: Option<Quantization>,
}

#[derive(Deserialize)]
struct Quantization {
    bits: usize,
    group_size: usize,
    mode: String,
}

#[derive(Deserialize)]
struct Thinker {
    audio_config: Audio,
    text_config: Text,
}

#[derive(Deserialize)]
struct Audio {
    d_model: usize,
    encoder_layers: usize,
    encoder_attention_heads: usize,
    encoder_ffn_dim: usize,
    output_dim: usize,
    downsample_hidden_size: usize,
    num_mel_bins: usize,
    n_window: usize,
    n_window_infer: usize,
}

#[derive(Deserialize)]
struct Text {
    hidden_size: usize,
    intermediate_size: usize,
    tie_word_embeddings: bool,
    num_hidden_layers: usize,
    num_attention_heads: usize,
    num_key_value_heads: usize,
    head_dim: usize,
    vocab_size: usize,
    rope_theta: f32,
}

pub struct Shard {
    file: File,
    start: u64,
    metadata: Metadata,
}

impl Shard {
    pub fn open(path: &Path) -> Result<Self> {
        if path.is_symlink() || !path.is_file() {
            return Err("Missing local Qwen checkpoint".into());
        }
        let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut len = [0; 8];
        file.read_exact(&mut len)?;
        let len = u64::from_le_bytes(len);
        if len > 1024 * 1024 {
            return Err("Qwen tensor header exceeds 1 MiB".into());
        }
        let mut header = vec![0; len as usize];
        file.read_exact(&mut header)?;
        // Deserializing Metadata checks each shape, data length and offset.
        let metadata: Metadata = serde_json::from_slice(&header)?;
        let start = 8 + len;
        if start.checked_add(metadata.data_len() as u64) != Some(file.metadata()?.len()) {
            return Err("Wrong Qwen checkpoint length".into());
        }
        Ok(Self {
            file,
            start,
            metadata,
        })
    }

    pub fn dtype(&self, name: &str) -> Option<Dtype> {
        self.metadata.info(name).map(|info| info.dtype)
    }

    /// Avoid untrusted dimensions in the native tensor API. Only read bytes
    /// for a known key, type and exact shape after validating the full header.
    pub fn read(
        &mut self,
        name: &str,
        shape: &[usize],
        types: &[Dtype],
    ) -> Result<Option<(Dtype, Vec<u8>)>> {
        let Some(info) = self.metadata.info(name) else {
            return Ok(None);
        };
        if info.shape != shape || !types.contains(&info.dtype) {
            return Err(format!("Incompatible Qwen tensor {name}").into());
        }
        let (from, to) = info.data_offsets;
        self.file.seek(SeekFrom::Start(self.start + from as u64))?;
        let mut bytes = vec![0; to - from];
        self.file.read_exact(&mut bytes)?;
        Ok(Some((info.dtype, bytes)))
    }
}

#[derive(Clone, Copy)]
pub struct Architecture {
    pub audio_dim: usize,
    pub audio_layers: usize,
    pub text_dim: usize,
    pub bits: Option<usize>,
}

impl Architecture {
    pub fn open(root: &Path) -> Result<Self> {
        Self::read(root, &[4, 8])
    }

    // Keep the production reader strict even when Cargo unifies features
    // with another workspace member. Only the MLX lab loader opts in.
    #[cfg(feature = "model-lab")]
    pub fn open_mlx_lab(root: &Path) -> Result<Self> {
        Self::read(root, &[4, 5, 6, 8])
    }

    fn read(root: &Path, affine_bits: &[usize]) -> Result<Self> {
        if !root.is_absolute() {
            return Err("Expected an absolute local checkpoint".into());
        }
        let config: Config = crate::read_json(&root.join("config.json"), 65_536)?;
        let a = config.thinker_config.audio_config;
        let t = config.thinker_config.text_config;

        if !matches!(
            (a.d_model, a.encoder_layers, t.hidden_size),
            (896, 18, 1024) | (1024, 24, 2048)
        ) {
            return Err("Unsupported Qwen3-ASR variant".into());
        }
        if config.model_type != "qwen3_asr"
            || a.encoder_attention_heads != a.d_model / 64
            || a.encoder_ffn_dim != 4 * a.d_model
            || a.output_dim != t.hidden_size
            || (
                a.downsample_hidden_size,
                a.num_mel_bins,
                a.n_window,
                a.n_window_infer,
            ) != (480, 128, 50, 800)
            || (
                t.num_hidden_layers,
                t.num_attention_heads,
                t.num_key_value_heads,
                t.head_dim,
            ) != (28, 16, 8, 128)
            || t.intermediate_size != 3 * t.hidden_size
            || !t.tie_word_embeddings
            || t.vocab_size != 151936
            || t.rope_theta != 1_000_000.0
        {
            return Err("Incompatible Qwen3-ASR configuration".into());
        }

        let bits = match config.quantization {
            None => None,
            Some(q)
                if affine_bits.contains(&q.bits) && q.group_size == 64 && q.mode == "affine" =>
            {
                Some(q.bits)
            }
            _ => return Err("Incompatible Qwen quantization".into()),
        };
        Ok(Self {
            audio_dim: a.d_model,
            audio_layers: a.encoder_layers,
            text_dim: t.hidden_size,
            bits,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn intermediate_mlx_precisions_require_explicit_lab_loading() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |bits: usize, group_size: usize, mode: &str| {
            let config = json!({
                "model_type": "qwen3_asr",
                "quantization": { "bits":bits, "mode":mode, "group_size":group_size },
                "thinker_config": {
                    "audio_config": {
                        "d_model":896, "encoder_layers":18, "encoder_attention_heads":14,
                        "encoder_ffn_dim":3584, "output_dim":1024, "downsample_hidden_size":480,
                        "num_mel_bins":128, "n_window":50, "n_window_infer":800
                    },
                    "text_config": {
                        "hidden_size":1024, "intermediate_size":3072, "tie_word_embeddings":true,
                        "num_hidden_layers":28, "num_attention_heads":16, "num_key_value_heads":8,
                        "head_dim":128, "vocab_size":151936, "rope_theta":1000000
                    }
                }
            });
            std::fs::write(root.join("config.json"), config.to_string()).unwrap();
        };
        for bits in 1..=9 {
            write(bits, 64, "affine");
            assert_eq!(Architecture::open(root).is_ok(), matches!(bits, 4 | 8));
            #[cfg(feature = "model-lab")]
            assert_eq!(
                Architecture::open_mlx_lab(root).is_ok(),
                matches!(bits, 4..=6 | 8)
            );
        }
        for (bits, group, mode) in [(5, 32, "affine"), (6, 64, "other"), (8, 128, "affine")] {
            write(bits, group, mode);
            assert!(Architecture::open(root).is_err());
            #[cfg(feature = "model-lab")]
            assert!(Architecture::open_mlx_lab(root).is_err());
        }
    }
}
