//! An adapter describes what the bundled runtime can load. File names alone
//! cannot turn an unknown checkpoint into a supported recognizer.
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Adapter {
    QwenMlx,
    QwenCpu,
    Whisper,
    HyMt3,
    WeSpeaker,
}

impl Adapter {
    pub(super) fn read(component: &Value) -> Option<Self> {
        Some(match component["adapter"].as_str()? {
            "qwen_mlx" => Self::QwenMlx,
            "qwen_cpu" => Self::QwenCpu,
            "whisper" => Self::Whisper,
            "hy_mt3" => Self::HyMt3,
            "wespeaker" => Self::WeSpeaker,
            _ => return None,
        })
    }

    pub(super) fn recognizer(self) -> Option<&'static str> {
        match self {
            Self::Whisper => Some("whisper"),
            Self::QwenMlx | Self::QwenCpu => Some("qwen"),
            _ => None,
        }
    }

    pub(super) fn reserve(self) -> Option<u64> {
        // The CPU encoder expands to FP32. Allow space for its working
        // buffers without changing download and disk accounting.
        match self {
            Self::QwenCpu => Some(1 << 30),
            Self::Whisper | Self::QwenMlx => Some(0),
            _ => None,
        }
    }

    fn supports(self, part: &Value, portable: bool) -> Option<()> {
        let info = &part["info"];
        let precision = info["precision"].as_str()?;
        let files = part["files"].as_array()?;
        let contains = |name: &str| files.iter().any(|f| f["path"] == name);
        let single = || {
            files
                .first()?
                .get("path")?
                .as_str()
                .filter(|_| files.len() == 1)
        };
        let compatible = match self {
            Self::QwenMlx | Self::QwenCpu => {
                let cpu = self == Self::QwenCpu;
                portable == cpu
                    && info["family"] == "Qwen3-ASR"
                    && (if cpu {
                        precision == "BF16"
                    } else {
                        matches!(precision, "4-bit" | "8-bit")
                    })
                    && (contains("model.safetensors")
                        || (cpu
                            && contains("model.safetensors.index.json")
                            && contains("model-00001-of-00002.safetensors")
                            && contains("model-00002-of-00002.safetensors")))
                    && [
                        "config.json",
                        "preprocessor_config.json",
                        "vocab.json",
                        "merges.txt",
                        "tokenizer_config.json",
                    ]
                    .into_iter()
                    .all(contains)
                    && !contains("model.bin")
            }
            Self::Whisper => {
                info["family"] == "Whisper"
                    && matches!(
                        (part["checkpoint"].as_str()?, precision),
                        ("small", "Q5_1" | "Q8_0")
                            | ("medium", "Q5_0")
                            | ("large-v3-turbo", "Q5_0" | "Q8_0")
                    )
                    && single()? == "model.bin"
            }
            Self::HyMt3 => {
                matches!(info["family"].as_str()?, "Hy-MT3 1.8B" | "Hy-MT3 7B")
                    && matches!(precision, "IQ2" | "Q4_K_M" | "Q8_0")
                    && single()?.ends_with(".gguf")
            }
            Self::WeSpeaker => {
                info["family"] == "WeSpeaker"
                    && precision == "FP32"
                    && single()? == "wespeaker_en_voxceleb_resnet34.onnx"
            }
        };
        if self != Self::WeSpeaker {
            let languages = info["languages"].as_array()?;
            for lang in ["en", "ko"] {
                languages.iter().find(|v| *v == lang)?;
            }
        }
        compatible.then_some(())
    }
}

pub(super) fn validate(data: &Value, portable: bool) -> Option<()> {
    let parts = &data["components"];
    for (key, part) in parts.as_object()? {
        let engine = Adapter::read(part)?;
        if (key == "speaker") != (engine == Adapter::WeSpeaker) {
            return None;
        }
        engine.supports(part, portable)?;
        super::file_bytes(part).filter(|n| *n > 0)?;
    }
    for profile in data["profiles"].as_array()? {
        Adapter::read(&parts[profile["qwen"].as_str()?])?.recognizer()?;
        if Adapter::read(&parts[profile["hy"].as_str()?])? != Adapter::HyMt3 {
            return None;
        }
    }
    parts.get("speaker").map(|_| ())
}
