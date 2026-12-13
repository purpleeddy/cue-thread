//! Optional on-device models. Nothing is downloaded until an explicit installation request.
//! Requests use owned local workers; transcript/audio never enters a shell,
//! model service URL, log file, or cloud API.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[cfg(any(unix, test))]
use std::fs::File;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::{fs::PermissionsExt, process::CommandExt};

const WORKER: &str = include_str!("../support/model_worker.py");
const HY_REV: &str = "02969629feae5b30a9c084179517a5de188f8862";
const QWEN_REV: &str = "a8379a2e2f9e313c9292cdf1af4055ab56d50d55";
const LLAMA_REV: &str = "1579b02545274244eb159d204218d8dfab37baf0";
const HY_FILE: &str = "Hy-MT3-1.8B-Q8_0.gguf";
const HY_SHA: &str = "03e246991a57d31fe01ac203331e032eabd327ffd0098e570411b811f6119af8";
const QWEN_SHA: &str = "bf304b009cc7eca79283056f787b44c952d24ac22cec787b39732bba3c23c13c";
const HY_BYTES: u64 = 1_908_528_448;
const QWEN_BYTES: u64 = 2_467_859_030;
const MAX_LINE: usize = 1_500_000;
const LOAD_TIMEOUT: Duration =
    Duration::from_secs(if cfg!(target_os = "macos") { 90 } else { 180 });
const TRANSLATE_TIMEOUT: Duration = Duration::from_secs(25);
const ASR_TIMEOUT: Duration = Duration::from_secs(if cfg!(target_os = "macos") { 40 } else { 120 });

/// Current full utterance, not a delta. Empty text before a 500ms decode is
/// normal. `is_final` means the caller finished this utterance, not confidence.
#[derive(Debug, Clone)]
pub struct StreamTranscript {
    pub text: String,
    pub is_final: bool,
    pub decoded_chunks: u64,
    pub pending_samples: usize,
    /// SDK rollback heuristic; a later hypothesis may still revise this part.
    #[allow(dead_code)]
    pub stable_text: String,
}

#[derive(Default)]
struct CapabilityCache {
    stamp: Option<SystemTime>,
    probed: Option<(Installation, (bool, bool))>,
}

pub struct Models {
    root: Result<PathBuf, String>,
    capabilities: Arc<Mutex<CapabilityCache>>,
    candidate: Option<Installation>,
    hy: Option<Worker>,
    qwen: Option<Worker>,
    next_request: u64,
    cancellation: Option<Cancellation>,
    eval_hy_path: Option<PathBuf>,
    eval_qwen_path: Option<PathBuf>,
    glossary: Vec<(String, String)>,
    user_terms: Vec<(String, String)>,
    asr_glossary: bool,
    fidelity_prompt: bool,
}

impl Default for Models {
    fn default() -> Self {
        Self::new()
    }
}

impl Models {
    pub fn new() -> Self {
        Self {
            root: model_root(),
            capabilities: Arc::default(),
            candidate: None,
            hy: None,
            qwen: None,
            next_request: 0,
            cancellation: None,
            eval_hy_path: None,
            eval_qwen_path: None,
            glossary: load_glossary(),
            user_terms: Vec::new(),
            asr_glossary: false,
            fidelity_prompt: std::env::var("CUETHREAD_EXPERIMENT_TRANSLATION").as_deref()
                == Ok("semantic_fidelity"),
        }
    }

    pub(crate) fn worker_models(&self) -> Self {
        Self {
            root: self.root.clone(),
            capabilities: Arc::clone(&self.capabilities),
            user_terms: self.user_terms.clone(),
            asr_glossary: self.asr_glossary,
            ..Self::new()
        }
    }

    pub fn set_user_terms(&mut self, terms: &[(String, String)]) {
        self.user_terms = terms
            .iter()
            .filter(|(key, value)| {
                key.is_ascii() && valid_term(key) && (value.is_empty() || valid_term(value))
            })
            .cloned()
            .collect();
    }

    pub fn set_asr_glossary(&mut self, enabled: bool) {
        self.asr_glossary = enabled;
    }

    fn merged_terms(&self, translation: bool) -> Vec<(String, String)> {
        let mut terms: Vec<_> = self
            .user_terms
            .iter()
            .filter(|(_, value)| {
                if translation {
                    !value.is_empty()
                } else {
                    self.asr_glossary
                }
            })
            .cloned()
            .collect();
        let user_count = terms.len();
        for (key, value) in &self.glossary {
            if !terms[..user_count]
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case(key))
            {
                terms.push((key.clone(), value.clone()));
            }
        }
        if translation {
            terms.sort_by_key(|(key, _)| std::cmp::Reverse(key.len()));
        }
        terms
    }

    pub(crate) fn with_translation_evaluation_model(
        mut self,
        path: Option<&Path>,
    ) -> Result<Self, String> {
        if path.is_some_and(|path| {
            !path.is_absolute()
                || !path.is_file()
                || path.extension().is_none_or(|ext| ext != "gguf")
        }) {
            return Err("--hy-model requires an absolute path to a local .gguf file.".into());
        }
        self.eval_hy_path = path.map(Path::to_path_buf);
        Ok(self)
    }

    pub(crate) fn with_asr_evaluation_model(mut self, path: Option<&Path>) -> Result<Self, String> {
        if path.is_some_and(|path| {
            !path.is_absolute() || !path.is_dir() || !path.join("config.json").is_file()
        }) {
            return Err("--qwen-model requires an absolute path to a local checkpoint directory containing config.json.".into());
        }
        self.eval_qwen_path = path.map(Path::to_path_buf);
        Ok(self)
    }

    /// The UI increments `generation` on stop/restart. Both cold loading and
    /// decoding observe it every 50ms, including while stdin is backpressured.
    pub fn set_cancellation(&mut self, generation: Arc<AtomicU64>, expected: u64) {
        self.cancellation = Some(Cancellation {
            generation,
            expected,
        });
    }

    /// Weights, tokenizer/config files, exact package version, native MLX/Metal,
    /// and the pinned llama executable must all be present. No model is loaded.
    /// Activation changes selection.json. Explicit verification invalidates the cache too.
    pub fn capabilities(&self) -> (bool, bool) {
        self.probed_installation()
            .map_or((false, false), |(_, ready)| ready)
    }

    fn probed_installation(&self) -> Option<(Installation, (bool, bool))> {
        let root = self.root.as_ref().ok()?;
        let mut cache = self.capabilities.lock().ok()?;
        let stamp = fs::metadata(if root.join("selection.json").is_file() {
            root.join("selection.json")
        } else {
            root.join("active.json")
        })
        .and_then(|m| m.modified())
        .ok();
        if cache.stamp == stamp && cache.probed.is_some() {
            return cache.probed.clone();
        }
        let installation = self
            .candidate
            .clone()
            .or_else(|| Installation::read(root))?;
        let mut command = installation.command("probe");
        let output = capture(
            &mut command,
            Duration::from_secs(if cfg!(target_os = "macos") { 10 } else { 60 }),
            self.cancellation.as_ref(),
        )
        .ok()?;
        let probe = serde_json::from_slice::<Value>(&output).ok()?;
        check_cancellation(self.cancellation.as_ref()).ok()?;
        let ready = (probe.get("hy")?.as_bool()?, probe.get("qwen")?.as_bool()?);
        let probed = (installation, ready);
        *cache = CapabilityCache {
            stamp,
            probed: Some(probed.clone()),
        };
        Some(probed)
    }

    pub fn translate(&mut self, english: &str, context: &[String]) -> Result<String, String> {
        self.translate_with_review(english, context, false)
    }

    pub fn translate_with_review(
        &mut self,
        english: &str,
        context: &[String],
        review: bool,
    ) -> Result<String, String> {
        if english.trim().is_empty() {
            return Err("번역할 원문이 없습니다.".into());
        }
        if english.len() > 6000 {
            return Err("번역 입력이 너무 깁니다. 발화를 더 짧게 나누세요.".into());
        }
        let context: Vec<String> = context
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(|s| s.chars().take(1000).collect())
            .collect();
        let merged;
        let dictionary = if self.user_terms.is_empty() {
            &self.glossary
        } else {
            merged = self.merged_terms(true);
            &merged
        };
        let terminology = matching_terms(dictionary, english);
        self.request(
            "hy",
            json!({"text": english, "context": context, "review": review, "terminology": terminology,
                "fidelity": self.fidelity_prompt}),
            TRANSLATE_TIMEOUT,
        )
    }

    #[allow(dead_code)] // Retained for optional raw-audio second-pass recognition.
    pub fn recognize(&mut self, mono16k: &[i16]) -> Result<String, String> {
        if mono16k.is_empty() || mono16k.len() > 30 * 16_000 {
            return Err("재인식에는 30초 이내의 모노 16kHz 원음이 필요합니다.".into());
        }
        let mut bytes = Vec::with_capacity(mono16k.len() * 2);
        for sample in mono16k {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        self.request(
            "qwen",
            json!({"pcm_s16le": STANDARD.encode(bytes)}),
            ASR_TIMEOUT,
        )
    }

    #[allow(dead_code)] // Convenience API when only the system lane is used.
    pub fn stream_start(&mut self) -> Result<(), String> {
        self.stream_start_for(0)
    }

    /// 0 = system, 1 = microphone. Both lanes share the loaded ASR model.
    pub fn stream_start_for(&mut self, channel: u32) -> Result<(), String> {
        self.stream_start_with_context(channel, &[])
    }

    pub fn stream_start_with_context(
        &mut self,
        channel: u32,
        recent: &[String],
    ) -> Result<(), String> {
        if channel > 1 {
            return Err("지원하지 않는 오디오 선로입니다.".into());
        }
        let mut request = json!({"op":"stream_start", "channel":channel});
        if cfg!(target_os = "macos") {
            let experiment = std::env::var("CUETHREAD_EXPERIMENT_ASR_CONTEXT").unwrap_or_default();
            let protect_terms = (experiment.is_empty() && self.asr_glossary) || experiment == "H";
            let mode = if protect_terms { "G" } else { &experiment };
            if matches!(mode, "B" | "C" | "D" | "E" | "F" | "G") {
                let context = if experiment.is_empty() {
                    // The visible vocabulary is the complete consent boundary.
                    asr_context(mode, recent, &self.user_terms)
                } else {
                    asr_context(mode, recent, &self.merged_terms(false))
                };
                if !context.is_empty() {
                    request["context"] = Value::String(context);
                    request["protect_terms"] = Value::Bool(protect_terms);
                }
            }
        }
        let result = self.rpc("qwen", request, ASR_TIMEOUT)?;
        if result["started"] != true {
            return Err("Qwen 스트리밍 준비를 확인하지 못했습니다.".into());
        }
        Ok(())
    }

    pub fn stream_discard_for(&mut self, channel: u32) -> Result<(), String> {
        if self.qwen.is_some() {
            self.rpc(
                "qwen",
                json!({"op":"stream_discard", "channel":channel}),
                Duration::from_secs(2),
            )?;
        }
        Ok(())
    }

    #[allow(dead_code)] // Convenience API when only the system lane is used.
    pub fn stream_append(&mut self, pcm: &[i16], finish: bool) -> Result<StreamTranscript, String> {
        self.stream_append_for(0, pcm, finish)
    }

    /// Append ordered mono 16kHz PCM (at most 1s per call). `finish=true` flushes
    /// pending audio, including an empty tail, then closes this utterance state.
    pub fn stream_append_for(
        &mut self,
        channel: u32,
        pcm: &[i16],
        finish: bool,
    ) -> Result<StreamTranscript, String> {
        if channel > 1 || pcm.len() > 16_000 || (pcm.is_empty() && !finish) {
            return Err(
                "스트리밍 입력은 선로 0·1과 1초 이내의 모노 16kHz 원음이어야 합니다.".into(),
            );
        }
        let mut bytes = Vec::with_capacity(pcm.len() * 2);
        for sample in pcm {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let result = self.rpc(
            "qwen",
            json!({"op":"stream_append", "channel":channel,
            "pcm_s16le":STANDARD.encode(bytes), "finish":finish}),
            ASR_TIMEOUT,
        )?;
        parse_stream_result(&result, finish)
    }

    fn request(&mut self, mode: &str, request: Value, timeout: Duration) -> Result<String, String> {
        let result = self.rpc(mode, request, timeout)?;
        response_text(&result, false)
    }

    fn rpc(&mut self, mode: &str, mut request: Value, timeout: Duration) -> Result<Value, String> {
        let cancellation = self.cancellation.clone();
        check_cancellation(cancellation.as_ref())?;
        let worker_ready = if mode == "hy" {
            self.hy.is_some()
        } else {
            self.qwen.is_some()
        };
        if !worker_ready {
            // Use the exact release that passed this process's installation probe.
            let probed = self.probed_installation();
            check_cancellation(cancellation.as_ref())?;
            let (installation, _) = probed
                .filter(|(_, ready)| if mode == "hy" { ready.0 } else { ready.1 })
                .ok_or_else(|| "로컬 모델이 설치되지 않았거나 런타임을 사용할 수 없습니다. 설정에서 두 모델의 설치 상태를 확인하세요.".to_string())?;
            let mut command = installation.command(mode);
            let (evaluation_flag, evaluation_model) = if mode == "hy" {
                ("--eval-hy-model", &self.eval_hy_path)
            } else {
                ("--eval-qwen-model", &self.eval_qwen_path)
            };
            if let Some(path) = evaluation_model {
                command.arg(evaluation_flag).arg(path);
            }
            let worker = Worker::spawn(command, cancellation.as_ref())?;
            if mode == "hy" {
                self.hy = Some(worker);
            } else {
                self.qwen = Some(worker);
            }
        }
        let slot = if mode == "hy" {
            &mut self.hy
        } else {
            &mut self.qwen
        };
        self.next_request = self.next_request.wrapping_add(1);
        let id = self.next_request;
        request["id"] = json!(id);
        let result = slot
            .as_mut()
            .unwrap()
            .rpc(id, request, timeout, cancellation.as_ref());
        if result.is_err() {
            // A timed-out response can never be mistaken for a later request.
            // Dropping the whole process group also cancels in-flight decoding.
            slot.take();
        }
        result
    }

    /// Explicitly release model memory on meeting stop, as well as on Drop.
    pub fn stop(&mut self) {
        self.hy.take();
        self.qwen.take();
    }

    pub(crate) fn for_candidate(root: &Path, paths: &Value) -> Result<Self, String> {
        let installation = Installation::candidate(root, paths)
            .ok_or("모델 파일 또는 앱에 포함된 실행 환경을 확인하세요.")?;
        let mut models = Self::new();
        models.candidate = Some(installation);
        Ok(models)
    }

    pub(crate) fn probe_inventory(&mut self, paths: &Value) -> (bool, bool) {
        self.invalidate();
        self.candidate = self
            .root
            .as_ref()
            .ok()
            .and_then(|root| Installation::candidate(root, paths));
        if self.candidate.is_none() {
            return (false, false);
        }
        self.capabilities()
    }

    fn invalidate(&self) {
        if let Ok(mut cache) = self.capabilities.lock() {
            *cache = CapabilityCache::default();
        }
    }
}

fn valid_term(term: &str) -> bool {
    !term.is_empty()
        && term.trim() == term
        && term.len() <= 120
        && !term.chars().any(char::is_control)
}

fn explicit_hint(text: &str) -> bool {
    text.len() <= 60
        && text.bytes().any(|c| c.is_ascii_alphabetic())
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" .-+_#'&/".contains(&c))
        && !text.to_ascii_lowercase().contains("www.")
}

fn safe_hint(text: &str) -> bool {
    text.len() <= 120
        && !text.to_ascii_lowercase().contains("www.")
        && text.bytes().any(|c| c.is_ascii_alphabetic())
        && text
            .bytes()
            .all(|c| c.is_ascii_alphabetic() || b" ,.!?'-".contains(&c))
        && !text
            .split_whitespace()
            .any(|w| w.trim_end_matches('.').contains('.'))
}

// Only finalized English enters this ephemeral prompt. A is the unprompted control.
// E matches glossary keys against history. G allows explicitly registered terms
// before they have been spoken, only with separate consent to ASR biasing.
fn asr_context(mode: &str, recent: &[String], glossary: &[(String, String)]) -> String {
    let recent = &recent[recent.len().saturating_sub(6)..];
    let previous = |count| {
        recent[recent.len().saturating_sub(count)..]
            .iter()
            .filter(|s| safe_hint(s))
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    };
    match mode {
        "B" => return previous(1),
        "C" => {
            let pair = previous(2);
            return if pair.len() <= 160 { pair } else { previous(1) };
        }
        "D" | "E" | "F" | "G" => {}
        _ => return String::new(),
    }
    let mut terms = Vec::new();
    if mode == "G" {
        terms.extend(
            glossary
                .iter()
                .map(|(k, _)| k.as_str())
                .filter(|k| explicit_hint(k)),
        );
    } else {
        let history: Vec<_> = recent.iter().rev().filter(|s| safe_hint(s)).collect();
        if mode != "D" {
            for line in &history {
                terms.extend(
                    matching_terms(glossary, line)
                        .into_iter()
                        .map(|(k, _)| k)
                        .filter(|k| explicit_hint(k)),
                );
            }
        }
        if mode != "E" {
            // Require a capitalized name/acronym in two distinct finals.
            let mut seen = BTreeMap::new();
            for (index, line) in history.iter().enumerate() {
                for word in line.split_whitespace().skip(1) {
                    let word = word.trim_matches(|c: char| !c.is_ascii_alphabetic());
                    if (3..=32).contains(&word.len())
                        && word.as_bytes()[0].is_ascii_uppercase()
                        && word.bytes().all(|b| b.is_ascii_alphabetic())
                        && *seen.entry(word).or_insert(index) != index
                    {
                        terms.push(word);
                    }
                }
            }
        }
    }
    let mut prompt = if mode == "F" {
        previous(1)
    } else {
        String::new()
    };
    let mut used = Vec::new();
    for term in terms {
        let separator = if prompt.is_empty() {
            ""
        } else if used.is_empty() {
            " "
        } else {
            ", "
        };
        if prompt.len() + separator.len() + term.len() <= 160 && !used.contains(&term) {
            prompt.push_str(separator);
            prompt.push_str(term);
            used.push(term);
            if used.len() == 8 {
                break;
            }
        }
    }
    prompt
}

fn load_glossary() -> Vec<(String, String)> {
    let Some(path) = std::env::var_os("CUETHREAD_GLOSSARY").map(PathBuf::from) else {
        return Vec::new();
    };
    if !path.is_absolute()
        || fs::metadata(&path).map_or(true, |file| !file.is_file() || file.len() > 32_000)
    {
        return Vec::new();
    }
    let dictionary: BTreeMap<String, String> = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut glossary = dictionary
        .into_iter()
        .filter(|(source, target)| source.is_ascii() && valid_term(source) && valid_term(target))
        .collect::<Vec<_>>();
    glossary.sort_by_key(|(term, _)| std::cmp::Reverse(term.len()));
    glossary
}

fn matching_terms<'a>(glossary: &'a [(String, String)], source: &str) -> Vec<(&'a str, &'a str)> {
    if glossary.is_empty() {
        return Vec::new();
    }
    let lower = source.to_ascii_lowercase();
    let mut accepted: Vec<std::ops::Range<usize>> = Vec::new();
    glossary
        .iter()
        .filter_map(|(term, translation)| {
            let case_sensitive = !term.bytes().any(|byte| byte.is_ascii_lowercase());
            let (haystack, needle) = if case_sensitive {
                (source, term.clone())
            } else {
                (lower.as_str(), term.to_ascii_lowercase())
            };
            let matched = haystack.match_indices(&needle).find_map(|(start, value)| {
                let end = start + value.len();
                let outside_word = |index: Option<usize>| {
                    index
                        .and_then(|i| haystack.as_bytes().get(i))
                        .is_none_or(|byte| !byte.is_ascii_alphanumeric())
                };
                (outside_word(start.checked_sub(1))
                    && outside_word(Some(end))
                    && accepted
                        .iter()
                        .all(|used| end <= used.start || start >= used.end))
                .then_some(start..end)
            })?;
            accepted.push(matched);
            Some((term.as_str(), translation.as_str()))
        })
        .take(4)
        .collect()
}

fn response_text(result: &Value, allow_empty: bool) -> Result<String, String> {
    let text = result["text"]
        .as_str()
        .ok_or("로컬 모델에 텍스트 결과가 없습니다.")?
        .trim();
    if (!allow_empty && text.is_empty()) || text.len() > 16_000 {
        return Err("로컬 모델 결과가 비어 있거나 너무 깁니다.".into());
    }
    Ok(text.to_string())
}

fn parse_stream_result(result: &Value, finish: bool) -> Result<StreamTranscript, String> {
    let text = response_text(result, true)?;
    let is_final = result["is_final"]
        .as_bool()
        .ok_or("스트리밍 결과 종료 표시가 없습니다.")?;
    if is_final != finish {
        return Err("스트리밍 결과 종료 상태가 요청과 다릅니다.".into());
    }
    let decoded_chunks = result["decoded_chunks"].as_u64().unwrap_or(1);
    let pending_samples = result["pending_samples"].as_u64().unwrap_or(0);
    let preview_limit = if cfg!(target_os = "macos") {
        16_000
    } else {
        64_000
    };
    if pending_samples >= preview_limit || (finish && pending_samples > 0) {
        return Err("스트리밍 모델이 처리하지 않은 오디오 길이가 올바르지 않습니다.".into());
    }
    let stable = result["stable_text"].as_str().unwrap_or("").trim();
    let stable_text = if text.starts_with(stable) {
        stable.to_string()
    } else {
        String::new()
    };
    Ok(StreamTranscript {
        text,
        is_final,
        decoded_chunks,
        pending_samples: pending_samples as usize,
        stable_text,
    })
}

#[derive(Clone)]
struct Cancellation {
    generation: Arc<AtomicU64>,
    expected: u64,
}

fn check_cancellation(cancellation: Option<&Cancellation>) -> Result<(), String> {
    if cancellation.is_some_and(|c| c.generation.load(Ordering::Acquire) != c.expected) {
        return Err("로컬 모델 작업이 취소되었습니다.".into());
    }
    Ok(())
}

#[derive(Clone)]
struct Installation {
    release: PathBuf,
    python: PathBuf,
    paths: Option<(PathBuf, PathBuf)>,
}

impl Installation {
    fn candidate(root: &Path, paths: &Value) -> Option<Self> {
        let qwen = PathBuf::from(paths["qwen"].as_str()?);
        let hy = PathBuf::from(paths["hy"].as_str()?);
        let canonical = root.canonicalize().ok()?;
        if ![&qwen, &hy]
            .iter()
            .all(|p| p.is_absolute() && p.canonicalize().is_ok_and(|p| p.starts_with(&canonical)))
            || !qwen.join("config.json").is_file()
            || !(qwen.join("model.safetensors").is_file()
                || (cfg!(not(target_os = "macos"))
                    && qwen.join("model.safetensors.index.json").is_file()))
            || !hy.is_file()
            || hy.extension()? != "gguf"
        {
            return None;
        }
        let mut install = if resources().is_some() {
            Self {
                release: root.to_owned(),
                python: runtime_python(),
                paths: None,
            }
        } else {
            Self::legacy(root)?
        };
        install.paths = Some((qwen, hy));
        Some(install)
    }
    fn read(root: &Path) -> Option<Self> {
        if !root.join("selection.json").is_file() && !root.join("active.json").is_file() {
            return None;
        }
        let paths = crate::setup::active_paths(root)?;
        Self::candidate(root, &paths)
    }
    fn legacy(root: &Path) -> Option<Self> {
        let metadata = fs::metadata(root.join("active.json")).ok()?;
        if metadata.len() > 32_000 {
            return None;
        }
        let manifest: Value =
            serde_json::from_slice(&fs::read(root.join("active.json")).ok()?).ok()?;
        if manifest["schema"] != 1
            || manifest["hy_revision"] != HY_REV
            || manifest["qwen_revision"] != QWEN_REV
            || manifest["llama_commit"] != LLAMA_REV
            || manifest["hy_sha256"] != HY_SHA
            || manifest["qwen_sha256"] != QWEN_SHA
            || manifest["model_bytes"].as_u64()? != HY_BYTES + QWEN_BYTES
        {
            return None;
        }
        let directory = manifest["directory"].as_str()?;
        if !directory.starts_with("v1-")
            || directory.len() != 35
            || !directory[3..].bytes().all(|c| c.is_ascii_hexdigit())
        {
            return None;
        }
        let release = root.join("releases").join(directory);
        if fs::metadata(release.join("hy").join(HY_FILE)).ok()?.len() != HY_BYTES {
            return None;
        }
        let expected = [
            ".gitattributes",
            "README.md",
            "chat_template.json",
            "config.json",
            "generation_config.json",
            "merges.txt",
            "model.safetensors",
            "model.safetensors.index.json",
            "preprocessor_config.json",
            "tokenizer_config.json",
            "vocab.json",
        ];
        let files = manifest["qwen_files"].as_array()?;
        if files.len() != expected.len() {
            return None;
        }
        let mut total = 0u64;
        for name in expected {
            let entries: Vec<&Value> = files.iter().filter(|v| v["path"] == name).collect();
            if entries.len() != 1 {
                return None;
            }
            let size = entries[0]["size"].as_u64()?;
            if fs::metadata(release.join("qwen").join(name)).ok()?.len() != size {
                return None;
            }
            total = total.checked_add(size)?;
        }
        if total != QWEN_BYTES {
            return None;
        }
        let python = resources()
            .map(|r| r.join("runtime/bin/python3"))
            .unwrap_or_else(|| release.join("runtime/bin/python3"));
        if !python.is_file()
            || !resources()
                .map(|r| r.join("llama-server"))
                .unwrap_or_else(|| release.join("llama/build/bin/llama-server"))
                .is_file()
        {
            return None;
        }
        Some(Self {
            release,
            python,
            paths: None,
        })
    }

    fn command(&self, mode: &str) -> Command {
        let mut command = local_command(&self.python);
        command
            .args(["-I", "-B", "-u", "-c", WORKER, "--release"])
            .arg(&self.release)
            .arg("--mode")
            .arg(mode);
        if let Some(resources) = resources() {
            command
                .arg("--server")
                .arg(resources.join(if cfg!(windows) {
                    "llama-server.exe"
                } else {
                    "llama-server"
                }));
        }
        if let Some((qwen, hy)) = &self.paths {
            command
                .arg("--eval-qwen-model")
                .arg(qwen)
                .arg("--eval-hy-model")
                .arg(hy);
        }
        command
    }
}

struct Worker {
    _process: Process,
    writer: mpsc::SyncSender<Vec<u8>>,
    output: mpsc::Receiver<Result<Vec<u8>, String>>,
}

pub(crate) struct MicVad {
    worker: Worker,
    id: u64,
}

impl MicVad {
    pub(crate) fn bundled() -> Option<Self> {
        let base = resources()?;
        let model = base.join("silero_vad.onnx");
        let python = if cfg!(target_os = "macos") {
            base.join("runtime/bin/speaker-python3")
        } else {
            runtime_python()
        };
        Self::load(python, model)
    }

    pub(crate) fn load(python: PathBuf, model: PathBuf) -> Option<Self> {
        if !model.is_file() {
            return None;
        }
        let mut command = local_command(&python);
        command
            .args([
                "-I",
                "-B",
                "-u",
                "-c",
                include_str!("../support/speaker_worker.py"),
                "--microphone-gate",
            ])
            .arg(model);
        let worker = Worker::spawn_with_timeout(command, None, Duration::from_secs(3)).ok()?;
        Some(Self { worker, id: 0 })
    }

    pub(crate) fn detect(&mut self, pcm: &[i16]) -> Option<bool> {
        self.id += 1;
        let bytes: Vec<_> = pcm.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.worker
            .rpc(
                self.id,
                json!({"id":self.id,"pcm_s16le":STANDARD.encode(bytes)}),
                Duration::from_millis(250),
                None,
            )
            .ok()?["speech"]
            .as_bool()
    }
}

impl Worker {
    fn spawn(command: Command, cancellation: Option<&Cancellation>) -> Result<Self, String> {
        Self::spawn_with_timeout(command, cancellation, LOAD_TIMEOUT)
    }

    fn spawn_with_timeout(
        mut command: Command,
        cancellation: Option<&Cancellation>,
        timeout: Duration,
    ) -> Result<Self, String> {
        check_cancellation(cancellation)?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut process = Process::spawn(&mut command)?;
        let stdout = process.child.stdout.take().ok_or("모델 출력 연결 실패")?;
        let mut stdin = process.child.stdin.take().ok_or("모델 입력 연결 실패")?;
        let output = line_channel(stdout);
        let (writer, queue) = mpsc::sync_channel::<Vec<u8>>(1);
        thread::spawn(move || {
            for data in queue {
                if stdin.write_all(&data).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let worker = Self {
            _process: process,
            writer,
            output,
        };
        let hello = worker.read(timeout, cancellation)?;
        if hello["ready"] != true {
            return Err(hello["error"]
                .as_str()
                .unwrap_or("로컬 모델 로드 실패")
                .to_string());
        }
        Ok(worker)
    }

    fn read(
        &self,
        timeout: Duration,
        cancellation: Option<&Cancellation>,
    ) -> Result<Value, String> {
        let deadline = Instant::now() + timeout;
        let line = loop {
            check_cancellation(cancellation)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("로컬 모델 응답 시간 초과. 이번 결과를 생략했습니다. 다시 시도하면 모델을 새로 로드합니다.".into());
            }
            match self
                .output
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(result) => break result?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(
                    "로컬 모델 작업자가 종료되었습니다. 다시 시도하거나 모델을 다시 설치하세요."
                        .into(),
                ),
            }
        };
        check_cancellation(cancellation)?;
        serde_json::from_slice(&line).map_err(|_| "로컬 모델 응답 형식 오류".into())
    }

    #[cfg(test)]
    fn request(
        &mut self,
        id: u64,
        request: Value,
        timeout: Duration,
        cancellation: Option<&Cancellation>,
    ) -> Result<String, String> {
        let result = self.rpc(id, request, timeout, cancellation)?;
        response_text(&result, false)
    }

    fn rpc(
        &mut self,
        id: u64,
        request: Value,
        timeout: Duration,
        cancellation: Option<&Cancellation>,
    ) -> Result<Value, String> {
        check_cancellation(cancellation)?;
        let mut bytes = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        self.writer
            .try_send(bytes)
            .map_err(|_| "로컬 모델 입력 작업이 지연되거나 종료되었습니다.".to_string())?;
        let result = self.read(timeout, cancellation)?;
        if result["id"].as_u64() != Some(id) {
            return Err("로컬 모델 응답 번호가 다릅니다. 이전 결과를 폐기했습니다.".into());
        }
        if let Some(error) = result["error"].as_str() {
            return Err(error.to_string());
        }
        Ok(result)
    }
}

/// Every model process and its descendants share a dedicated group. Timeout,
/// normal stop, installer error, and Models::drop all reap owned children.
pub(crate) struct Process {
    pub(crate) child: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

impl Process {
    pub(crate) fn spawn(command: &mut Command) -> Result<Self, String> {
        #[cfg(unix)]
        command.process_group(0);
        let child = command
            .spawn()
            .map_err(|e| format!("로컬 런타임을 시작할 수 없습니다: {e}"))?;
        #[cfg(windows)]
        let mut child = child;
        #[cfg(windows)]
        let job = crate::job::attach(&mut child)?;
        Ok(Self {
            child,
            #[cfg(windows)]
            _job: job,
        })
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn kill(pid: i32, signal: i32) -> i32;
            }
            let group = -(self.child.id() as i32);
            // TERM first, then a bounded KILL even if Python has already exited:
            // a llama-server grandchild may still hold the group open.
            unsafe {
                kill(group, 15);
            }
            thread::sleep(Duration::from_millis(100));
            unsafe {
                kill(group, 9);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn line_channel(
    reader: impl Read + Send + 'static,
) -> mpsc::Receiver<Result<Vec<u8>, String>> {
    let (tx, rx) = mpsc::sync_channel(4);
    thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        loop {
            let mut line = Vec::new();
            match reader
                .by_ref()
                .take(MAX_LINE as u64 + 1)
                .read_until(b'\n', &mut line)
            {
                Ok(0) => break,
                Ok(_) if line.len() > MAX_LINE => {
                    let _ = tx.send(Err("로컬 작업자 출력이 제한을 넘었습니다.".into()));
                    break;
                }
                Ok(_) => {
                    if tx.send(Ok(line)).is_err() {
                        break;
                    }
                }
                Err(_) => {
                    let _ = tx.send(Err("로컬 작업자 출력 연결이 끊겼습니다.".into()));
                    break;
                }
            }
        }
    });
    rx
}

fn capture(
    command: &mut Command,
    timeout: Duration,
    cancellation: Option<&Cancellation>,
) -> Result<Vec<u8>, String> {
    check_cancellation(cancellation)?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut process = Process::spawn(command)?;
    let mut stdout = process.child.stdout.take().ok_or("런타임 출력 연결 실패")?;
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.by_ref().take(128_001).read_to_end(&mut bytes);
        let _ = tx.send(result.map(|_| bytes));
    });
    let deadline = Instant::now() + timeout;
    let bytes = loop {
        check_cancellation(cancellation)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("로컬 런타임 검사 시간 초과".into());
        }
        match rx.recv_timeout(remaining.min(Duration::from_millis(50))) {
            Ok(result) => {
                break result.map_err(|_| "로컬 런타임 출력을 읽을 수 없습니다.".to_string())?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("로컬 런타임 출력 연결이 끊겼습니다.".into());
            }
        }
    };
    if bytes.len() > 128_000 {
        return Err("런타임 출력 크기 초과".into());
    }
    // EOF can precede process exit. Wait only within the original deadline.
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        check_cancellation(cancellation)?;
        match process.child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(bytes),
            Ok(Some(_)) => return Err("로컬 런타임 검사 실패".into()),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => return Err("로컬 런타임이 검사를 종료하지 않았습니다.".into()),
        }
    }
}

pub(crate) fn local_command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
        command.args(["-X", "utf8"]);
    }
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.starts_with("PYTHON")
            || name.starts_with("LLAMA_")
            || name.starts_with("HF_")
            || name.starts_with("HUGGING_FACE_")
            || name.to_ascii_lowercase().ends_with("_proxy")
        {
            command.env_remove(&key);
        }
    }
    command
        .env("HF_HUB_OFFLINE", "1")
        .env("HF_HUB_DISABLE_TELEMETRY", "1")
        .env("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1")
        .env("TRANSFORMERS_OFFLINE", "1")
        .env("DO_NOT_TRACK", "1")
        .env("TOKENIZERS_PARALLELISM", "false");
    command
}

pub(crate) fn model_root() -> Result<PathBuf, String> {
    if let Some(override_path) = std::env::var_os("CUETHREAD_MODEL_HOME") {
        let path = PathBuf::from(override_path);
        return if path.is_absolute() {
            Ok(path)
        } else {
            Err("CUETHREAD_MODEL_HOME은 절대 경로여야 합니다.".into())
        };
    }
    Ok(crate::storage::data_dir()
        .ok_or("사용자 데이터 경로를 찾을 수 없습니다.")?
        .join("LocalModels"))
}

pub(crate) fn resources() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?;
    #[cfg(not(target_os = "macos"))]
    return Some(parent.join("resources"));
    #[cfg(target_os = "macos")]
    (parent.file_name()? == "MacOS").then(|| parent.parent().unwrap().join("Resources"))
}

pub(crate) fn atomic_write(path: &Path, contents: &[u8]) -> Result<(), String> {
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = path.with_extension(format!("{}.{}.tmp", std::process::id(), suffix));
    let result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        #[cfg(unix)]
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(contents)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|e| format!("모델 지원 파일을 쓸 수 없습니다: {e}"))
}

pub(crate) fn runtime_python() -> PathBuf {
    if let Some(base) = resources() {
        let executable = base.join(if cfg!(windows) {
            "runtime/python.exe"
        } else {
            "runtime/bin/python3"
        });
        if cfg!(target_os = "macos") || base.join("runtime").is_dir() {
            return executable;
        }
    }
    std::env::var_os("CUETHREAD_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "python.exe"
            } else {
                "python3"
            }
            .into()
        })
}

#[cfg(test)]
#[path = "tests/models.rs"]
mod tests;
