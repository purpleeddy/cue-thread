//! Optional on-device models. Nothing is downloaded until an explicit installation request.
//! Requests use owned local workers; transcript/audio never enters a shell,
//! model service URL, log file, or cloud API.

#[cfg(any(target_os = "linux", test))]
mod cpu;
mod hy;
#[cfg(target_os = "macos")]
mod whisper;
pub(crate) use hy::{Translator, literal_product, quoted};

use crate::runtime_process::Process;
use crate::runtime_process::{line_channel, local_command, resources};
use crate::translation::TranslationPass;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[cfg(any(unix, test))]
use std::fs::File;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const LOAD_TIMEOUT: Duration =
    Duration::from_secs(if cfg!(target_os = "macos") { 90 } else { 180 });
const ASR_TIMEOUT: Duration = Duration::from_secs(if cfg!(target_os = "macos") { 40 } else { 120 });
const PROBE_TIMEOUT: Duration =
    Duration::from_secs(if cfg!(target_os = "macos") { 10 } else { 60 });
pub(crate) const PROBE_TIMEOUT_MESSAGE: &str = "로컬 런타임 검사 시간 초과";
pub(crate) const ASR_TIMEOUT_MESSAGE: &str =
    "로컬 모델 응답 시간 초과. 이번 결과를 생략했습니다. 다시 시도하면 모델을 새로 로드합니다.";
pub(crate) const MT_LOAD_TIMEOUT_MESSAGE: &str = "번역 모델을 불러오는 시간이 초과되었습니다.";
pub(crate) const MT_TIMEOUT_MESSAGE: &str = "번역 모델 응답 시간이 초과되었습니다.";
pub(crate) const FILES_UNAVAILABLE: &str = "모델 파일을 다시 확인하세요.";

/// Current full utterance, not a delta. Empty text before a 500ms decode is
/// normal. `is_final` means the caller finished this utterance, not confidence.
#[derive(Debug, Clone)]
pub struct StreamTranscript {
    pub text: String,
    pub is_final: bool,
    /// A guard explicitly ruled out this draft. Ordinary empty flushes keep it.
    pub rejected: bool,
    /// A short automatic final still depends on a language fallback.
    pub uncertain_language: bool,
    pub decoded_chunks: u64,
    pub windowed: bool,
    pub pending_samples: usize,
    /// Token rollback heuristic; a later hypothesis may still revise this part.
    #[allow(dead_code)]
    pub stable_text: String,
}

impl StreamTranscript {
    // A buffered append repeats the last hypothesis. It contributes no
    // new speech evidence, even if the returned text is nonempty.
    pub fn decoded_end_ms(&self, sent_ms: i64) -> Option<i64> {
        let pending_ms = self
            .pending_samples
            .div_ceil(crate::recognizer::RATE / 1000);
        (self.is_final || self.decoded_chunks > 0).then_some(sent_ms - pending_ms as i64)
    }
}

#[derive(Default)]
struct CapabilityCache {
    stamp: Option<SystemTime>,
    probed: Option<(Installation, (bool, bool))>,
}

pub struct Models {
    root: Result<PathBuf, String>,
    capabilities: Arc<Mutex<CapabilityCache>>,
    #[cfg(target_os = "linux")]
    cpu: Arc<cpu::Turns>,
    candidate: Option<Installation>,
    hy: Option<hy::Server>,
    qwen: Option<Worker>,
    next_request: u64,
    cancellation: Option<Cancellation>,
    translator: Translator,
    eval_hy: Option<hy::Weights>,
    eval_qwen_path: Option<PathBuf>,
    glossary: Vec<(String, String)>,
    user_terms: Vec<(String, String)>,
    asr_glossary: bool,
    bilingual: bool,
    fixed_korean: bool,
    pub(crate) english_captions: bool,
    pub(crate) translation_experiment: crate::experiments::TranslationMode,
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
            #[cfg(target_os = "linux")]
            cpu: Arc::default(),
            candidate: None,
            hy: None,
            qwen: None,
            next_request: 0,
            cancellation: None,
            translator: Translator::Hy,
            eval_hy: None,
            eval_qwen_path: None,
            glossary: load_glossary(),
            user_terms: Vec::new(),
            asr_glossary: false,
            bilingual: false,
            fixed_korean: false,
            english_captions: false,
            translation_experiment: crate::experiments::TranslationMode::from(
                crate::experiments::OPTIONS
                    .translation
                    .as_deref()
                    .unwrap_or_default(),
            ),
        }
    }

    pub(crate) fn worker_models(&self) -> Self {
        Self {
            root: self.root.clone(),
            capabilities: Arc::clone(&self.capabilities),
            #[cfg(target_os = "linux")]
            cpu: Arc::clone(&self.cpu),
            candidate: self.candidate.clone(),
            translator: self.translator,
            eval_hy: self.eval_hy.clone(),
            eval_qwen_path: self.eval_qwen_path.clone(),
            user_terms: self.user_terms.clone(),
            asr_glossary: self.asr_glossary,
            bilingual: self.bilingual,
            fixed_korean: self.fixed_korean,
            english_captions: self.english_captions,
            translation_experiment: self.translation_experiment,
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

    pub(crate) fn set_bilingual_recognition(&mut self, enabled: bool) {
        if self.bilingual != enabled {
            self.qwen.take();
            self.bilingual = enabled;
        }
    }

    pub(crate) fn set_korean_recognition(&mut self, enabled: bool) {
        if self.fixed_korean != enabled {
            self.qwen.take();
            self.fixed_korean = enabled;
        }
    }

    pub(crate) fn set_english_captions(&mut self, enabled: bool) {
        if self.english_captions != enabled {
            self.qwen.take();
            self.english_captions = enabled;
        }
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
        translator: Translator,
    ) -> Result<Self, String> {
        if translator != Translator::Hy && path.is_none() {
            return Err("A research translator requires an explicit --hy-model file.".into());
        }
        self.eval_hy = path
            .map(|path| hy::Weights::evaluation(path, translator))
            .transpose()?;
        self.hy.take();
        self.translator = translator;
        Ok(self)
    }

    #[cfg(any(test, feature = "model-lab"))]
    pub(crate) fn record_translation_verification(&self, item: &mut Value) {
        if let Some((digest, elapsed)) = self.eval_hy.as_ref().and_then(hy::Weights::verification) {
            item["translator"] = json!(self.translator);
            item["translation_sha256"] = json!(digest);
            item["translation_verify_ms"] = json!(elapsed.as_millis());
        }
    }

    pub(crate) fn with_asr_evaluation_model(mut self, path: Option<&Path>) -> Result<Self, String> {
        if path.is_some_and(|path| {
            !path.is_absolute() || !path.is_dir() || !crate::recognizer::is_checkpoint(path)
        }) {
            return Err(
                "--qwen-model requires an absolute path to a supported local checkpoint directory."
                    .into(),
            );
        }
        self.eval_qwen_path = path.map(Path::to_path_buf);
        Ok(self)
    }

    /// The UI increments `generation` on stop/restart. Both cold loading and
    /// decoding observe it every 50ms, including while stdin is backpressured.
    pub fn set_cancellation(&mut self, generation: Arc<AtomicU64>, expected: u64) {
        if self
            .cancellation
            .as_ref()
            .is_none_or(|old| old.expected != expected)
        {
            self.refresh_root();
            #[cfg(target_os = "macos")]
            if let Some(replay) = self.whisper_replay() {
                replay.clear();
            }
            if let Some(server) = self.hy.as_mut() {
                server.clear_replies();
            }
        }
        self.cancellation = Some(Cancellation {
            generation,
            expected,
        });
    }

    pub(crate) fn asr_name(&self) -> &'static str {
        match self.recognizer_path() {
            #[cfg(all(feature = "model-lab", target_os = "macos", target_arch = "aarch64"))]
            Some(dir)
                if self.eval_qwen_path.is_some() && crate::recognizer::cohere::candidate(&dir) =>
            {
                "Cohere Transcribe 2.0 Nano"
            }
            #[cfg(any(test, feature = "model-lab"))]
            Some(dir) if crate::recognizer::is_nemotron(&dir) => "Nemotron 3.5",
            Some(dir) if dir.join("model.bin").is_file() => "Whisper",
            #[cfg(all(target_os = "macos", feature = "model-lab"))]
            Some(dir) if crate::recognizer::portable_qwen(&dir) => "Qwen3-ASR CPU",
            Some(_) => "Qwen3-ASR",
            None => "ASR",
        }
    }

    fn recognizer_path(&self) -> Option<PathBuf> {
        self.eval_qwen_path.clone().or_else(|| {
            self.probed_installation()
                .ok()
                .filter(|(_, ready)| ready.1)
                .map(|(install, _)| install.recognizer)
        })
    }

    fn asr_command(&self, path: &Path, mode: &str) -> Result<Command, String> {
        #[cfg(all(feature = "model-lab", target_os = "macos", target_arch = "aarch64"))]
        if self.eval_qwen_path.as_deref() == Some(path)
            && crate::recognizer::cohere::candidate(path)
        {
            let mode = match mode {
                "probe" => "cohere-probe",
                "qwen" if self.bilingual && !self.fixed_korean => "cohere-lab",
                _ => return Err("Cohere Transcribe 2.0 Nano requires --recognition auto.".into()),
            };
            return recognizer_command(path, mode, true);
        }
        recognizer_command(path, mode, self.bilingual)
    }

    /// Probe the selected backend and translation runtime without loading weights.
    pub fn capabilities(&self) -> (bool, bool) {
        self.runtime_status().unwrap_or_default()
    }

    pub(crate) fn whisper_selected(&self) -> bool {
        self.recognizer_path()
            .is_some_and(|dir| dir.join("model.bin").is_file())
    }

    pub(crate) fn runtime_status(&self) -> Result<(bool, bool), String> {
        self.probed_installation().map(|(_, ready)| ready)
    }

    fn probed_installation(&self) -> Result<(Installation, (bool, bool)), String> {
        const UNAVAILABLE: &str = "로컬 런타임 검사 실패";
        let root = self.root.as_ref().map_err(|_| UNAVAILABLE)?;
        let mut cache = self.capabilities.lock().map_err(|_| UNAVAILABLE)?;
        let stamp = fs::metadata(if root.join("selection.json").is_file() {
            root.join("selection.json")
        } else {
            root.join("active.json")
        })
        .and_then(|m| m.modified())
        .ok();
        if cache.stamp == stamp
            && let Some(probed) = &cache.probed
        {
            return Ok(probed.clone());
        }
        let installation = match (&self.eval_qwen_path, &self.eval_hy) {
            (Some(asr), Some(mt)) => Installation {
                recognizer: asr.clone(),
                translator: mt.path().to_owned(),
                server: crate::runtime_process::server_path().ok_or(UNAVAILABLE)?,
            },
            _ => self
                .candidate
                .clone()
                .or_else(|| Installation::read(root))
                .ok_or(UNAVAILABLE)?,
        };
        let mut command = self.asr_command(&installation.recognizer, "probe")?;
        let output = capture(&mut command, PROBE_TIMEOUT, self.cancellation.as_ref())?;
        let probe = serde_json::from_slice::<Value>(&output).map_err(|_| UNAVAILABLE)?;
        check_cancellation(self.cancellation.as_ref())?;
        let ready = (
            probe["hy"].as_bool().ok_or(UNAVAILABLE)?,
            probe["qwen"].as_bool().ok_or(UNAVAILABLE)?,
        );
        let probed = (installation, ready);
        *cache = CapabilityCache {
            stamp,
            probed: Some(probed.clone()),
        };
        Ok(probed)
    }

    pub fn translate(&mut self, english: &str, context: &[String]) -> Result<String, String> {
        let terms = self.translation_terms(english);
        self.translate_with_review(english, context, &terms, TranslationPass::Standard, false)
    }

    // The output check and both translation attempts must use exactly the
    // same matched targets, even when another glossary entry contains kana.
    pub(crate) fn translation_terms(&self, english: &str) -> Vec<(String, String)> {
        let merged;
        let dictionary = if self.user_terms.is_empty() {
            &self.glossary
        } else {
            merged = self.merged_terms(true);
            &merged
        };
        matching_terms(dictionary, english)
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect()
    }

    // Text-only i1 experiments need the same llama.cpp revision as meeting
    // replay, without requiring a speech checkpoint or a saved selection.
    #[cfg(any(test, feature = "model-lab"))]
    pub(crate) fn check_translation_runtime(&self) -> Result<(), String> {
        if self.translator == Translator::HyI1 {
            let root = self
                .eval_hy
                .as_ref()
                .and_then(|w| w.path().parent())
                .ok_or("Missing i1 path")?;
            let mut command = recognizer_command(root, "hy-probe", false)?;
            let output = capture(&mut command, PROBE_TIMEOUT, self.cancellation.as_ref())?;
            if !matches!(serde_json::from_slice::<bool>(&output), Ok(true)) {
                return Err("Expected the bundled translation server for i1 evaluation.".into());
            }
        }
        Ok(())
    }

    // The built-in check times cold start separately and needs to know
    // whether loading the translator or requesting a translation failed.
    pub(crate) fn prepare_translation(&mut self) -> Result<(), String> {
        let cancellation = self.cancellation.as_ref();
        check_cancellation(cancellation)?;
        if self.hy.is_none() {
            let (server, weights) = match &self.eval_hy {
                Some(weights) => {
                    crate::runtime_process::server_path().map(|server| (server, weights.clone()))
                }
                None => self
                    .probed_installation()
                    .ok()
                    .filter(|(_, ready)| ready.0)
                    .map(|(install, _)| {
                        (install.server, hy::Weights::standard(install.translator))
                    }),
            }
            .ok_or("번역 모델과 실행 환경을 확인하세요.")?;
            self.hy = Some(hy::Server::start(&server, &weights, cancellation)?);
        }
        Ok(())
    }

    pub(crate) fn translate_with_review(
        &mut self,
        source: &str,
        context: &[String],
        terminology: &[(String, String)],
        pass: TranslationPass,
        english_target: bool,
    ) -> Result<String, String> {
        hy::validate_source(source)?;
        let context: Vec<String> = context
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(|s| s.chars().take(1000).collect())
            .collect();
        self.prepare_translation()?;
        let cancellation = self.cancellation.as_ref();
        let request = hy::Request {
            translator: self.translator,
            text: source.to_owned(),
            english_target,
            context,
            terminology: terminology.to_vec(),
            review: pass == TranslationPass::Review,
            script_review: pass == TranslationPass::Script,
            fidelity: self.translation_experiment
                == crate::experiments::TranslationMode::SemanticFidelity,
        };
        #[cfg(target_os = "linux")]
        let _turn = self.cpu.enter(cancellation)?;
        let result = self
            .hy
            .as_mut()
            .expect("translation server initialized")
            .translate(&request, cancellation);
        if result
            .as_ref()
            .is_err_and(|e| !crate::translation::is_caption_review(e))
            || self.hy.as_ref().is_some_and(hy::Server::failed)
        {
            // This also releases a failed optional correction, even if its
            // original translation could be kept. The next request must not inherit an interrupted completion.
            self.hy.take();
        }
        result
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
        let reply = self.asr_rpc(
            json!({"op":"recognize","pcm_s16le": STANDARD.encode(bytes)}),
            ASR_TIMEOUT,
        )?;
        response_text(&reply, false)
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
            let experiment = crate::experiments::OPTIONS.asr_context.as_str();
            let protect_terms = (experiment.is_empty() && self.asr_glossary) || experiment == "H";
            let mode = if protect_terms { "G" } else { experiment };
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
        let result = self.asr_rpc(request, ASR_TIMEOUT)?;
        if result["started"] != true {
            return Err("음성 인식 준비를 확인하지 못했습니다.".into());
        }
        #[cfg(target_os = "macos")]
        if let Some(replay) = self.whisper_replay() {
            replay.start(channel);
        }
        Ok(())
    }

    pub fn stream_discard_for(&mut self, channel: u32) -> Result<(), String> {
        if self.qwen.is_some() {
            self.asr_rpc(
                json!({"op":"stream_discard", "channel":channel}),
                Duration::from_secs(2),
            )?;
            #[cfg(target_os = "macos")]
            self.forget_stream_audio(channel);
        }
        Ok(())
    }

    #[allow(dead_code)] // Convenience API when only the system lane is used.
    pub fn stream_append(&mut self, pcm: &[i16], finish: bool) -> Result<StreamTranscript, String> {
        self.stream_append_for(0, pcm, finish, false)
    }

    /// Append ordered mono 16kHz PCM (at most 1s per call). `finish=true` flushes
    /// pending audio, including an empty tail, then closes this utterance state.
    pub fn stream_append_for(
        &mut self,
        channel: u32,
        pcm: &[i16],
        finish: bool,
        behind: bool,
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
        #[cfg(target_os = "linux")]
        let cpu = Arc::clone(&self.cpu);
        #[cfg(target_os = "linux")]
        let turn = cpu.enter(self.cancellation.as_ref())?;
        #[cfg(target_os = "linux")]
        let start = Instant::now();
        let result = self.asr_rpc(
            json!({"op":"stream_append", "channel":channel,
            "pcm_s16le":STANDARD.encode(&bytes), "finish":finish, "behind":behind}),
            ASR_TIMEOUT,
        )?;
        let transcript = parse_stream_result(&result, finish)?;
        #[cfg(target_os = "macos")]
        if let Some(replay) = self.whisper_replay() {
            replay.accept(channel, &bytes, finish);
        }
        #[cfg(target_os = "linux")]
        if turn.is_none()
            && transcript.decoded_chunks > 0
            && start.elapsed() > Duration::from_secs(1)
            && let Some(session) = &self.cancellation
        {
            cpu.check(session, || {
                cue_desktop::inference_limits().is_some_and(|limits| limits.share_turns)
                    && self.whisper_selected()
            });
        }
        Ok(transcript)
    }

    fn asr_rpc(&mut self, mut request: Value, timeout: Duration) -> Result<Value, String> {
        let cancellation = self.cancellation.clone();
        check_cancellation(cancellation.as_ref())?;
        if self.qwen.is_none() {
            let recognizer = self
                .recognizer_path()
                .ok_or("음성 인식 모델과 실행 환경을 확인하세요.")?;
            let mut command = self.asr_command(&recognizer, "qwen")?;
            command.env(
                "CUETHREAD_ENGLISH_CAPTIONS",
                if self.english_captions { "1" } else { "0" },
            );
            command.env(
                "CUETHREAD_FIXED_KOREAN",
                if self.fixed_korean { "1" } else { "0" },
            );
            let worker =
                Worker::spawn_with_timeout(&mut command, cancellation.as_ref(), LOAD_TIMEOUT)?;
            #[cfg(target_os = "macos")]
            let worker = worker.with_whisper_replay(&recognizer, command);
            self.qwen = Some(worker);
        }
        #[cfg(target_os = "macos")]
        let deadline = Instant::now() + timeout;
        let worker = self.qwen.as_mut().unwrap();
        let error = match worker.send(
            &mut self.next_request,
            &mut request,
            timeout,
            cancellation.as_ref(),
        ) {
            Ok(reply) => return Ok(reply),
            Err(error) => error,
        };
        #[cfg(target_os = "macos")]
        if matches!(error, RpcError::Closed)
            && request["op"] == "stream_append"
            && let Some(replay) = worker.replay.take()
        {
            self.qwen.take();
            return replay.resume(self, request, deadline);
        }
        // Drop the process group before another request can see a late reply.
        self.qwen.take();
        Err(error.into())
    }

    pub(crate) fn refresh_root(&mut self) {
        let root = model_root();
        if self.root != root {
            self.stop();
            self.root = root;
            self.candidate = None;
            self.invalidate();
        }
    }

    pub fn stop(&mut self) {
        self.hy.take();
        self.qwen.take();
    }

    // Installation checks must stay on the verified candidate. Binding a live
    // session would reload the configured store and discard a different root.
    pub(crate) fn for_candidate(
        root: &Path,
        paths: &Value,
        signal: &Arc<AtomicU64>,
    ) -> Result<Self, String> {
        let installation = Installation::candidate(root, paths)?;
        let mut models = Self::new();
        models.root = Ok(root.to_path_buf());
        models.candidate = Some(installation);
        models.cancellation = Some(Cancellation {
            generation: Arc::clone(signal),
            expected: 0,
        });
        Ok(models)
    }

    /// Only called by the translation worker. A quick pick gets its own
    /// capability cache, leaving the shared ASR and installer probe unchanged.
    pub(crate) fn select_translation(&mut self, profile: &str, base: &str) -> Result<(), String> {
        let root = self.root.as_ref().map_err(Clone::clone)?;
        let candidate = crate::inventory::translation_paths(root, profile, base, || {
            self.cancellation
                .as_ref()
                .is_some_and(Cancellation::cancelled)
        })
        .and_then(|paths| Installation::candidate(root, &paths).ok())
        .ok_or("선택한 번역 모델을 사용할 수 없습니다.")?;
        check_cancellation(self.cancellation.as_ref())?;
        self.hy.take();
        self.candidate = Some(candidate);
        self.capabilities = Arc::default();
        Ok(())
    }

    pub(crate) fn clear_translation_pick(&mut self) {
        if self.candidate.take().is_some() {
            self.hy.take();
            self.capabilities = Arc::default();
        }
    }

    pub(crate) fn probe_inventory(&mut self, paths: &Value) -> Result<(bool, bool), String> {
        self.invalidate();
        self.candidate = None;
        if paths.is_null() {
            return Ok((false, false));
        }
        let root = self.root.as_ref().map_err(|_| FILES_UNAVAILABLE)?;
        self.candidate = Some(Installation::candidate(root, paths)?);
        self.runtime_status()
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
    let windowed = result["windowed"] == true;
    let preview_limit = if windowed {
        crate::recognizer::MAX_WINDOW_PENDING as u64
    } else if cfg!(target_os = "macos") {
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
    let rejected = result["rejected"] == true;
    if rejected && (!finish || !text.is_empty()) {
        return Err("음성 인식 결과의 기각 상태가 올바르지 않습니다.".into());
    }
    Ok(StreamTranscript {
        text,
        is_final,
        rejected,
        uncertain_language: result["uncertain_language"] == true,
        decoded_chunks,
        windowed,
        pending_samples: pending_samples as usize,
        stable_text,
    })
}

#[derive(Clone)]
struct Cancellation {
    generation: Arc<AtomicU64>,
    expected: u64,
}

impl Cancellation {
    fn cancelled(&self) -> bool {
        self.generation.load(Ordering::Acquire) != self.expected
    }
}

fn check_cancellation(cancellation: Option<&Cancellation>) -> Result<(), String> {
    if cancellation.is_some_and(Cancellation::cancelled) {
        return Err("로컬 모델 작업이 취소되었습니다.".into());
    }
    Ok(())
}

#[derive(Clone)]
struct Installation {
    recognizer: PathBuf,
    translator: PathBuf,
    server: PathBuf,
}

impl Installation {
    fn candidate(root: &Path, paths: &Value) -> Result<Self, &'static str> {
        let (recognizer, translator) =
            crate::inventory::candidate_paths(root, paths).ok_or(FILES_UNAVAILABLE)?;
        Ok(Self {
            recognizer,
            translator,
            server: crate::runtime_process::server_path()
                .ok_or("모델 실행 환경을 확인하지 못했습니다. ‘다시 분석’을 누르세요.")?,
        })
    }

    fn read(root: &Path) -> Option<Self> {
        let paths = crate::inventory::active_paths(root)?;
        Self::candidate(root, &paths).ok()
    }
}

fn recognizer_command(recognizer: &Path, mode: &str, bilingual: bool) -> Result<Command, String> {
    let mut command = local_command(&crate::runtime_process::worker_path()?);
    command.env_remove("CUETHREAD_WHISPER_THREADS");
    if mode == "qwen" {
        command.env("CUETHREAD_BILINGUAL", if bilingual { "1" } else { "0" });
        #[cfg(any(windows, target_os = "linux"))]
        if recognizer.join("model.bin").is_file()
            && let Some(threads) = cue_desktop::inference_limits().and_then(|l| l.threads)
            && threads < 4
        {
            command.env("CUETHREAD_WHISPER_THREADS", threads.to_string());
        }
    }
    command.arg("--recognizer").arg(mode).arg(recognizer);
    Ok(command)
}

struct Worker {
    _process: Process,
    writer: mpsc::SyncSender<Vec<u8>>,
    output: mpsc::Receiver<Result<Vec<u8>, String>>,
    #[cfg(target_os = "macos")]
    replay: Option<Box<whisper::Replay>>,
}

#[derive(Debug)]
enum RpcError {
    Closed,
    Other(String),
}

impl From<String> for RpcError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<RpcError> for String {
    fn from(error: RpcError) -> Self {
        match error {
            RpcError::Closed => {
                "로컬 모델 작업자가 종료되었습니다. 다시 시도하거나 모델을 다시 설치하세요.".into()
            }
            RpcError::Other(message) => message,
        }
    }
}

pub(crate) struct MicVad {
    worker: Worker,
    id: u64,
}

impl MicVad {
    pub(crate) fn bundled() -> Option<Self> {
        let base = resources()?;
        let model = base.join("silero_vad.onnx");
        Self::load(crate::runtime_process::worker_path().ok()?, model)
    }

    pub(crate) fn load(executable: PathBuf, model: PathBuf) -> Option<Self> {
        if !model.is_file() {
            return None;
        }
        let mut command = local_command(&executable);
        command.arg("--microphone-gate").arg(model);
        let worker = Worker::spawn_with_timeout(&mut command, None, Duration::from_secs(3)).ok()?;
        Some(Self { worker, id: 0 })
    }

    pub(crate) fn detect(&mut self, pcm: &[i16]) -> Option<bool> {
        self.request(pcm, false)
    }

    pub(crate) fn detect_clip(&mut self, pcm: &[i16]) -> Option<bool> {
        self.request(pcm, true)
    }

    fn request(&mut self, pcm: &[i16], isolated: bool) -> Option<bool> {
        self.id += 1;
        let bytes: Vec<_> = pcm.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.worker
            .rpc(
                self.id,
                &json!({"id":self.id,"pcm_s16le":STANDARD.encode(bytes),"isolated":isolated}),
                Duration::from_millis(250),
                None,
            )
            .ok()?["speech"]
            .as_bool()
    }
}

impl Worker {
    #[cfg(test)]
    fn spawn(mut command: Command, cancellation: Option<&Cancellation>) -> Result<Self, String> {
        Self::spawn_with_timeout(&mut command, cancellation, LOAD_TIMEOUT)
    }

    fn spawn_with_timeout(
        command: &mut Command,
        cancellation: Option<&Cancellation>,
        timeout: Duration,
    ) -> Result<Self, String> {
        check_cancellation(cancellation)?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut process = Process::spawn(command)?;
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
            #[cfg(target_os = "macos")]
            replay: None,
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
    ) -> Result<Value, RpcError> {
        let deadline = Instant::now() + timeout;
        let line = loop {
            check_cancellation(cancellation)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(RpcError::Other(ASR_TIMEOUT_MESSAGE.into()));
            }
            match self
                .output
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(result) => break result?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(RpcError::Closed),
            }
        };
        check_cancellation(cancellation)?;
        serde_json::from_slice(&line)
            .map_err(|_| RpcError::Other("로컬 모델 응답 형식 오류".into()))
    }

    #[cfg(test)]
    fn request(
        &mut self,
        id: u64,
        request: Value,
        timeout: Duration,
        cancellation: Option<&Cancellation>,
    ) -> Result<String, String> {
        let result = self.rpc(id, &request, timeout, cancellation)?;
        response_text(&result, false)
    }

    fn send(
        &mut self,
        next: &mut u64,
        request: &mut Value,
        timeout: Duration,
        cancellation: Option<&Cancellation>,
    ) -> Result<Value, RpcError> {
        *next = next.wrapping_add(1);
        request["id"] = json!(*next);
        self.rpc(*next, request, timeout, cancellation)
    }

    fn rpc(
        &mut self,
        id: u64,
        request: &Value,
        timeout: Duration,
        cancellation: Option<&Cancellation>,
    ) -> Result<Value, RpcError> {
        check_cancellation(cancellation)?;
        let mut bytes = serde_json::to_vec(request).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        self.writer.try_send(bytes).map_err(|err| match err {
            mpsc::TrySendError::Disconnected(_) => RpcError::Closed,
            mpsc::TrySendError::Full(_) => {
                RpcError::Other("로컬 모델 입력 작업이 지연되거나 종료되었습니다.".into())
            }
        })?;
        let result = self.read(timeout, cancellation)?;
        if result["id"].as_u64() != Some(id) {
            return Err(RpcError::Other(
                "로컬 모델 응답 번호가 다릅니다. 이전 결과를 폐기했습니다.".into(),
            ));
        }
        if let Some(error) = result["error"].as_str() {
            return Err(RpcError::Other(error.to_string()));
        }
        Ok(result)
    }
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
            return Err(PROBE_TIMEOUT_MESSAGE.into());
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
            Ok(None) => return Err(PROBE_TIMEOUT_MESSAGE.into()),
            Err(_) => return Err("로컬 런타임이 검사를 종료하지 않았습니다.".into()),
        }
    }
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
    crate::setup::location::configured()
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

#[cfg(test)]
#[path = "tests/models.rs"]
mod tests;
