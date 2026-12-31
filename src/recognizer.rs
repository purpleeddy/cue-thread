//! Private, bounded JSON-lines protocol for local recognizers. A worker owns
//! one copy of the weights and independent utterance state for each input.
#[cfg(all(feature = "model-lab", target_os = "macos", target_arch = "aarch64"))]
pub(crate) mod cohere;
#[cfg(target_os = "macos")]
mod mlx;
#[cfg(any(test, feature = "model-lab"))]
mod nemotron;
#[cfg(any(target_os = "macos", test))]
mod streaming;
mod whisper;
mod windowed;

use crate::runtime_process;
use base64::{Engine as _, engine::general_purpose::STANDARD};
#[cfg(any(test, feature = "model-lab"))]
pub(crate) use nemotron::is_nemotron;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(crate) const RATE: usize = 16_000;
pub(crate) const MAX_WINDOW_PENDING: usize = 8 * RATE;
const MAX_LINE: usize = 1_400_000;
pub(crate) const MAX_SAMPLES: usize = 30 * RATE;
const INPUT_ERROR: &str = "음성 인식 입력을 확인하세요.";
const LOAD_ERROR: &str = "음성 인식 모델을 불러올 수 없습니다.";
const DECODE_ERROR: &str = "음성을 인식하지 못했습니다.";
const STREAM_ERROR: &str = "음성 인식을 먼저 시작하세요.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
struct Request {
    id: u64,
    #[serde(flatten)]
    operation: Operation,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Operation {
    Recognize {
        pcm_s16le: String,
    },
    StreamStart {
        channel: usize,
        #[serde(default)]
        context: String,
        #[serde(default)]
        protect_terms: bool,
    },
    #[cfg(target_os = "macos")]
    StreamResume {
        channel: usize,
        pcm_s16le: String,
    },
    StreamAppend {
        channel: usize,
        pcm_s16le: String,
        finish: bool,
        #[serde(default)]
        behind: bool,
    },
    StreamDiscard {
        channel: usize,
    },
}

#[derive(Default)]
struct Transcript {
    text: String,
    rejected: bool,
    uncertain_language: bool,
    stable: String,
    chunks: usize,
    pending: usize,
    windowed: bool,
}

trait Recognizer {
    fn recognize(&mut self, samples: &[f32]) -> Result<String>;
    fn start(&mut self, channel: usize, context: &str, protect: bool) -> Result<()>;
    #[cfg(target_os = "macos")]
    fn resume(&mut self, _channel: usize, _audio: Vec<f32>) -> Result<()> {
        Err(STREAM_ERROR)
    }
    fn append(
        &mut self,
        channel: usize,
        samples: &[f32],
        finish: bool,
        behind: bool,
    ) -> Result<Transcript>;
    fn discard(&mut self, channel: usize);
}

fn valid_context(s: &str) -> bool {
    s.len() <= 256
        && !s.to_ascii_lowercase().contains("www.")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ,.!?'+_#&/-".contains(&b))
}

fn pcm(encoded: &str, max_samples: usize, allow_empty: bool) -> Result<Vec<f32>> {
    if encoded.len() > (2 * max_samples).div_ceil(3) * 4 {
        return Err(INPUT_ERROR);
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| INPUT_ERROR)?;
    if bytes.len() % 2 != 0 || bytes.len() > 2 * max_samples || (!allow_empty && bytes.is_empty()) {
        return Err(INPUT_ERROR);
    }
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.)
        .collect())
}

fn invoke(engine: &mut dyn Recognizer, operation: Operation) -> Result<Value> {
    let result = match operation {
        Operation::Recognize { pcm_s16le } => {
            let text = engine.recognize(&pcm(&pcm_s16le, MAX_SAMPLES, false)?)?;
            if text.trim().is_empty() || crate::translation::foreign_script(&text) {
                return Err(DECODE_ERROR);
            }
            json!({"text":text.trim()})
        }
        Operation::StreamStart {
            channel,
            context,
            protect_terms,
        } if channel < 2 && valid_context(&context) => {
            engine.start(channel, &context, protect_terms)?;
            json!({"text":"","started":true,"stable_text":"","is_final":false})
        }
        #[cfg(target_os = "macos")]
        Operation::StreamResume { channel, pcm_s16le } if channel < 2 => {
            engine.resume(channel, pcm(&pcm_s16le, MAX_SAMPLES, true)?)?;
            json!({"text":"","resumed":true})
        }
        Operation::StreamDiscard { channel } if channel < 2 => {
            engine.discard(channel);
            json!({"text":""})
        }
        Operation::StreamAppend {
            channel,
            pcm_s16le,
            finish,
            behind,
        } if channel < 2 => {
            let samples = pcm(&pcm_s16le, RATE, finish)?;
            let mut t = engine.append(channel, &samples, finish, behind)?;
            let limit = if t.windowed { MAX_WINDOW_PENDING } else { RATE };
            if t.pending >= limit || (finish && t.pending > 0) {
                return Err(DECODE_ERROR);
            }
            // An unsupported final must withdraw any previous draft. Never
            // let a cached stable prefix reintroduce it in the live pipeline.
            if crate::translation::foreign_script(&t.text) {
                t.text.clear();
                t.rejected = finish;
            }
            let stable = if finish {
                &t.text
            } else if t.text.starts_with(&t.stable)
                && !crate::translation::foreign_script(&t.stable)
            {
                &t.stable
            } else {
                ""
            };
            json!({"text":t.text,"stable_text":stable,"is_final":finish,"windowed":t.windowed,
                "uncertain_language":t.uncertain_language,
                "decoded_chunks":t.chunks,"pending_samples":t.pending,"rejected":t.rejected})
        }
        _ => return Err(INPUT_ERROR),
    };
    if result["text"].as_str().is_none_or(|s| s.len() > 16_000) {
        return Err(DECODE_ERROR);
    }
    Ok(result)
}

fn serve(
    engine: &mut dyn Recognizer,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    writeln!(output, "{}", json!({"ready":true}))?;
    output.flush()?;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = input
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(());
        }
        if n > MAX_LINE || line.last() != Some(&b'\n') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid recognition frame",
            ));
        }
        let reply = match serde_json::from_slice::<Request>(&line) {
            Ok(req) => match invoke(engine, req.operation) {
                Ok(mut result) => {
                    result["id"] = json!(req.id);
                    result
                }
                Err(reason) => json!({"id":req.id,"error":reason}),
            },
            Err(_) => json!({"id":null,"error":INPUT_ERROR}),
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
}

fn server_available() -> bool {
    let Some(path) = runtime_process::server_path() else {
        return false;
    };
    if !path.is_file() || path.is_symlink() {
        return false;
    }
    // The outer supervisor already enforces the probe's sandbox and deadline.
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
        if std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).is_err() {
            return false;
        }
    }
    let Ok(output) = cmd.arg("--version").stdin(Stdio::null()).output() else {
        return false;
    };
    output.status.success()
        && [&output.stdout, &output.stderr]
            .iter()
            .any(|s| s.windows(7).any(|x| x == b"1579b02"))
}

pub(crate) fn is_checkpoint(root: &Path) -> bool {
    #[cfg(all(feature = "model-lab", target_os = "macos", target_arch = "aarch64"))]
    if cohere::candidate(root) {
        return cohere::checkpoint(root);
    }
    if root.join("model.bin").is_file() || root.join("config.json").is_file() {
        return true;
    }
    #[cfg(any(test, feature = "model-lab"))]
    if is_nemotron(root) {
        return true;
    }
    false
}

// Only the research build can evaluate portable weights alongside MLX.
#[cfg(all(target_os = "macos", feature = "model-lab"))]
pub(crate) fn portable_qwen(root: &Path) -> bool {
    cue_qwen_core::Architecture::open(root).is_ok_and(|config| config.bits.is_none())
}

fn available(root: &Path, _verify_abi: bool) -> bool {
    if root.join("model.bin").is_file() {
        return whisper::available();
    }
    #[cfg(any(test, feature = "model-lab"))]
    if is_nemotron(root) {
        return nemotron::available();
    }
    if !root.join("config.json").is_file() {
        return false;
    }
    #[cfg(all(target_os = "macos", feature = "model-lab"))]
    if portable_qwen(root) {
        return true;
    }
    #[cfg(target_os = "macos")]
    return if _verify_abi {
        mlx::linked()
    } else {
        mlx::available()
    };
    #[cfg(not(target_os = "macos"))]
    true
}

fn fixed_korean() -> bool {
    std::env::var_os("CUETHREAD_FIXED_KOREAN").is_some_and(|v| v == "1")
}

fn open(root: &Path) -> Result<Box<dyn Recognizer>> {
    let automatic = std::env::var_os("CUETHREAD_BILINGUAL").is_some_and(|v| v == "1");
    let whisper = root.join("model.bin");
    if whisper.is_file() {
        return Ok(Box::new(windowed::Windowed::new(whisper::Whisper::load(
            &whisper, automatic,
        )?)));
    }
    #[cfg(any(test, feature = "model-lab"))]
    if is_nemotron(root) {
        return nemotron::open(root, automatic);
    }
    #[cfg(all(target_os = "macos", feature = "model-lab"))]
    if portable_qwen(root) {
        return windowed::cpu(root, automatic);
    }
    #[cfg(not(target_os = "macos"))]
    return windowed::cpu(root, automatic);
    #[cfg(target_os = "macos")]
    Ok(Box::new(streaming::Streaming::new(
        mlx::Model::load(root)?,
        automatic,
    )))
}

pub(crate) fn worker() -> i32 {
    let mut args = std::env::args_os().skip(2);
    let (Some(mode), Some(root), None) = (args.next(), args.next(), args.next()) else {
        return 2;
    };
    let root = PathBuf::from(root);
    if !root.is_absolute() || !root.is_dir() {
        return 2;
    }
    #[cfg(any(test, feature = "model-lab"))]
    if mode == "hy-probe" {
        println!("{}", server_available());
        return 0;
    }
    if mode == "probe" || mode == "verify" {
        println!(
            "{}",
            json!({"hy":server_available(),"qwen":available(&root, mode == "verify")})
        );
        return 0;
    }
    let engine = match mode.to_str() {
        Some("qwen") => open(&root),
        #[cfg(all(feature = "model-lab", target_os = "macos", target_arch = "aarch64"))]
        Some("cohere-lab") => cohere::open(&root),
        #[cfg(all(feature = "model-lab", target_os = "macos", target_arch = "aarch64"))]
        Some("cohere-probe") => {
            println!(
                "{}",
                json!({"hy":server_available(),"qwen":cohere::available(&root)})
            );
            return 0;
        }
        _ => return 2,
    };
    match engine {
        Ok(mut engine) => {
            i32::from(serve(engine.as_mut(), io::stdin().lock(), io::stdout().lock()).is_err())
        }
        Err(reason) => {
            println!("{}", json!({"error":reason}));
            1
        }
    }
}

#[cfg(test)]
mod tests;
