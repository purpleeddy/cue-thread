//! Offline speaker verification embeddings, independent of speech recognition.
//! Open once on the speaker background lane, reuse for all utterances, and drop
//! at session end. No downloads, persisted audio, network, or transcript logs.

use crate::speakers::TimelineWork;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
#[cfg(test)]
use std::process::Command;
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant};

const WORKER: &str = include_str!("../support/speaker_worker.py");
const MODEL_NAME: &str = "wespeaker_en_voxceleb_resnet34.onnx";
const MODEL_BYTES: u64 = 26_534_404;
const MODEL_SHA: &str = "6928c40c3b5c695352998c261cb6f2250c4e52a991e324c0f63c2e10fe7c31f8";
const DIMENSION: usize = 256;
const MAX_RESULT: usize = 24_000;
const LOAD_TIMEOUT: Duration = Duration::from_secs(25);
const EMBED_TIMEOUT: Duration = Duration::from_secs(5);
const SPEECH_TIMEOUT: Duration = Duration::from_millis(500);
const SPEECH_VAD_SHA: &str = "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6";

#[derive(Clone)]
struct Runtime {
    python: PathBuf,
    model: PathBuf,
}

pub struct SpeakerEngine {
    child: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
    input: SyncSender<Vec<u8>>,
    output: Receiver<Result<Value, String>>,
    request_id: u64,
    healthy: bool,
    speech_available: bool,
    timeline_available: bool,
    restart_base: bool,
    runtime: Option<Runtime>,
}

impl SpeakerEngine {
    /// Synchronous; call from a dedicated background lane. Installation is an
    /// explicit separate step, never a side effect.
    pub fn open() -> Result<Self, String> {
        Self::open_with_timeline(None)
    }

    pub fn open_timeline() -> Result<Self, String> {
        let models = timeline_models().ok_or("화자 분리 모델을 사용할 수 없습니다.")?;
        Self::open_with_timeline(Some(models))
    }

    fn open_with_timeline(timeline: Option<(PathBuf, PathBuf)>) -> Result<Self, String> {
        let runtime = if let Some(resources) = crate::models::resources() {
            let python = if cfg!(target_os = "macos") {
                resources.join("runtime/bin/speaker-python3")
            } else {
                crate::models::runtime_python()
            };
            let store = crate::models::model_root()?;
            let component = store.join("components/speaker").join(MODEL_NAME);
            let model = if !store.join("speaker.invalid").exists()
                && fs::metadata(&component).is_ok_and(|m| m.len() == MODEL_BYTES)
            {
                component
            } else if store.join("speaker.legacy.invalid").exists() {
                return Err("화자 모델을 다시 설치하세요.".into());
            } else {
                Self::legacy_release()?.join(MODEL_NAME)
            };
            Runtime { python, model }
        } else {
            let release = Self::legacy_release()?;
            Runtime {
                python: release.join("runtime/bin/python3"),
                model: release.join(MODEL_NAME),
            }
        };
        if (runtime.python.is_absolute() && !runtime.python.is_file())
            || fs::metadata(&runtime.model).map(|m| m.len()).ok() != Some(MODEL_BYTES)
        {
            return Err("화자 모델을 사용할 수 없습니다.".into());
        }
        let speech_model = timeline
            .is_none()
            .then(|| std::env::var_os("CUETHREAD_EXPERIMENT_SPEECH_VAD_MODEL"))
            .flatten()
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        Self::launch(runtime, speech_model, timeline)
    }

    fn legacy_release() -> Result<PathBuf, String> {
        let root = root()?;
        let manifest_path = root.join("active.json");
        let missing = || "화자 모델이 없습니다. 화자 전용 모델을 먼저 설치하세요.".to_string();
        if fs::metadata(&manifest_path).map_err(|_| missing())?.len() > 4096 {
            return Err(missing());
        }
        let manifest: Value =
            serde_json::from_slice(&fs::read(manifest_path).map_err(|_| missing())?)
                .map_err(|_| missing())?;
        let directory = manifest["directory"].as_str().ok_or_else(missing)?;
        if manifest["schema"] != 1
            || manifest["sherpa_version"] != "2.0.4"
            || manifest["model"] != MODEL_NAME
            || manifest["model_bytes"] != MODEL_BYTES
            || manifest["model_sha256"] != MODEL_SHA
            || !directory.starts_with("v1-")
            || directory.len() != 35
            || !directory[3..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(missing());
        }
        Ok(root.join("releases").join(directory))
    }

    fn launch(
        runtime: Runtime,
        speech_model: Option<PathBuf>,
        timeline: Option<(PathBuf, PathBuf)>,
    ) -> Result<Self, String> {
        let mut command = crate::models::local_command(&runtime.python);
        #[cfg(target_os = "macos")]
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
        command
            .args(["-I", "-u", "-c", WORKER, "--model"])
            .arg(&runtime.model)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(model) = speech_model {
            command.arg("--speech-vad-model").arg(model);
        }
        let timeline_only = timeline.is_some();
        if let Some((segment, embedding)) = timeline {
            command
                .args(["--timeline-only", "--segment-model"])
                .arg(segment)
                .arg("--timeline-embedding")
                .arg(embedding);
        }
        let child = command
            .spawn()
            .map_err(|_| "화자 분석기를 시작하지 못했습니다.".to_string())?;
        let mut engine = Self::connect(child, LOAD_TIMEOUT, timeline_only)?;
        engine.runtime = Some(runtime);
        Ok(engine)
    }

    fn connect(mut child: Child, timeout: Duration, timeline_only: bool) -> Result<Self, String> {
        #[cfg(windows)]
        let job = crate::job::attach(&mut child)?;
        let mut stdin = child.stdin.take().ok_or("화자 분석 입력 연결 실패")?;
        let stdout = child.stdout.take().ok_or("화자 분석 출력 연결 실패")?;
        let (input, requests) = mpsc::sync_channel::<Vec<u8>>(1);
        let (results, output) = mpsc::sync_channel(1);
        thread::spawn(move || {
            for bytes in requests {
                if stdin.write_all(&bytes).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                let read = reader
                    .by_ref()
                    .take((MAX_RESULT + 1) as u64)
                    .read_until(b'\n', &mut line);
                let value = match read {
                    Ok(0) => break,
                    Ok(_) if line.len() > MAX_RESULT || line.last() != Some(&b'\n') => {
                        Err("화자 분석 응답 크기가 올바르지 않습니다.".to_string())
                    }
                    Ok(_) => serde_json::from_slice(&line)
                        .map_err(|_| "화자 분석 응답 형식이 올바르지 않습니다.".to_string()),
                    Err(_) => Err("화자 분석 응답을 읽지 못했습니다.".to_string()),
                };
                let stop = value.is_err();
                if results.send(value).is_err() || stop {
                    break;
                }
            }
        });
        let mut engine = Self {
            #[cfg(windows)]
            _job: job,
            child,
            input,
            output,
            request_id: 0,
            healthy: true,
            speech_available: false,
            timeline_available: false,
            restart_base: false,
            runtime: None,
        };
        let hello = engine.read(timeout)?;
        let model_ready = if timeline_only {
            hello["timeline_ready"] == true
        } else {
            hello["dimension"] == DIMENSION && hello["model_sha256"] == MODEL_SHA
        };
        if hello["ready"] != true || !model_ready {
            return Err("화자 인식 모델을 열지 못했습니다. 화자 모델 설치를 확인하세요.".into());
        }
        engine.speech_available =
            hello["speech_vad_ready"] == true && hello["speech_vad_sha256"] == SPEECH_VAD_SHA;
        engine.timeline_available = hello["timeline_ready"] == true;
        Ok(engine)
    }

    /// Input must be mono 16kHz signed PCM, 0.9–12 seconds. Returns the actual
    /// learned 256-dimensional vector; caller applies L2 normalization. Short,
    /// silent, or unusable clips return Ok(empty); Err means a runtime failure.
    pub fn embed(&mut self, pcm: &[i16]) -> Result<Vec<f32>, String> {
        if !(14_400..=192_000).contains(&pcm.len()) {
            return Ok(Vec::new());
        }
        if self.restart_base && self.reconnect_base().is_err() {
            // Optional-gate recovery must not permanently disable the base
            // speaker lane. Leave a later clip free to retry base-only loading.
            return Ok(Vec::new());
        }
        if !self.healthy {
            return Err("화자 분석기를 다시 시작해야 합니다.".into());
        }
        let result = self.embed_inner(pcm);
        if !self.healthy {
            let _ = self.child.kill();
        }
        result
    }

    fn embed_inner(&mut self, pcm: &[i16]) -> Result<Vec<f32>, String> {
        // Transport/protocol failures poison this instance. A valid per-clip
        // error (e.g. silence) leaves the loaded model available for the next
        // utterance instead of paying another cold load.
        self.healthy = false;
        let response = self.request_pcm(pcm, None, EMBED_TIMEOUT)?;
        if response["rejected"] == true {
            self.healthy = true;
            return Ok(Vec::new());
        }
        let values = response["embedding"]
            .as_array()
            .ok_or("이 구간의 화자를 분석하지 못했습니다.")?;
        if values.len() != DIMENSION {
            return Err("화자 임베딩 차원이 올바르지 않습니다.".into());
        }
        let vector: Vec<f32> = values
            .iter()
            .map(|v| {
                v.as_f64()
                    .map(|n| n as f32)
                    .filter(|n| n.is_finite())
                    .ok_or("화자 임베딩 값이 올바르지 않습니다.".to_string())
            })
            .collect::<Result<_, _>>()?;
        if vector.iter().map(|v| v * v).sum::<f32>() < 1e-12 {
            return Err("화자 임베딩이 비어 있습니다.".into());
        }
        self.healthy = true;
        Ok(vector)
    }

    /// Optional timing support for an already assigned label. None means keep
    /// that label. No extra request is sent on the default path or >12s clips.
    pub fn speech_present(&mut self, pcm: &[i16]) -> Option<bool> {
        if !self.speech_available || !self.healthy || !(14_400..=192_000).contains(&pcm.len()) {
            return None;
        }
        match self.request_pcm(pcm, Some("speech"), SPEECH_TIMEOUT) {
            Ok(response) => match response["speech"].as_bool() {
                Some(detected) => Some(detected),
                None => {
                    self.speech_available = false;
                    None
                }
            },
            Err(_) => {
                // A late result cannot be mistaken for the next embedding.
                // Keep this label; replace only this worker with a base-only
                // worker on the next embedding request, retaining all Voices.
                self.speech_available = false;
                self.restart_base = true;
                self.healthy = false;
                let _ = self.child.kill();
                let _ = self.child.wait();
                None
            }
        }
    }

    fn reconnect_base(&mut self) -> Result<(), String> {
        let runtime = self
            .runtime
            .clone()
            .ok_or("화자 분석기를 다시 시작해야 합니다.")?;
        let replacement = Self::launch(runtime, None, None)?;
        *self = replacement;
        Ok(())
    }

    pub fn timeline(&mut self, work: &TimelineWork) -> Result<Vec<(i64, i64, u8)>, String> {
        if !self.timeline_available {
            return Err("화자 분리 모델을 사용할 수 없습니다.".into());
        }
        let response = self.request_pcm_metadata(
            &work.pcm,
            json!({
                "operation":"timeline", "channel":work.source.index(), "epoch":work.epoch,
                "offset": work.read_from_ms, "start":work.start_ms, "end":work.end_ms
            }),
            Duration::from_secs(2),
        )?;
        let segments: Vec<(i64, i64, u8)> = serde_json::from_value(response["segments"].clone())
            .map_err(|_| "화자 분리 응답을 읽을 수 없습니다.".to_string())?;
        if segments.iter().any(|&(start, end, label)| {
            start < work.start_ms || end > work.end_ms || end <= start || label >= 64
        }) {
            return Err("화자 분리 시간 범위가 올바르지 않습니다.".into());
        }
        Ok(segments)
    }

    fn request_pcm(
        &mut self,
        pcm: &[i16],
        operation: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, String> {
        let metadata =
            operation.map_or_else(|| json!({}), |operation| json!({"operation":operation}));
        self.request_pcm_metadata(pcm, metadata, timeout)
    }

    fn request_pcm_metadata(
        &mut self,
        pcm: &[i16],
        mut payload: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.request_id = self.request_id.wrapping_add(1);
        let mut bytes = Vec::with_capacity(pcm.len() * 2);
        for sample in pcm {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        payload["id"] = json!(self.request_id);
        payload["pcm_s16le"] = json!(STANDARD.encode(bytes));
        let mut request = serde_json::to_vec(&payload)
            .map_err(|_| "화자 분석 입력을 만들지 못했습니다.".to_string())?;
        request.push(b'\n');
        let start = Instant::now();
        loop {
            match self.input.try_send(request) {
                Ok(()) => break,
                Err(TrySendError::Full(returned)) if start.elapsed() < timeout => {
                    request = returned;
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return Err("화자 분석 입력 연결이 끊겼습니다.".into()),
            }
        }
        let response = self.read(timeout.saturating_sub(start.elapsed()))?;
        if response["id"].as_u64() != Some(self.request_id) {
            return Err("화자 분석 응답 순서가 올바르지 않습니다.".into());
        }
        Ok(response)
    }

    fn read(&mut self, timeout: Duration) -> Result<Value, String> {
        self.output
            .recv_timeout(timeout)
            .map_err(|_| "화자 분석 응답 대기 시간이 초과되었거나 연결이 끊겼습니다.".to_string())?
    }
}

pub(crate) fn timeline_models() -> Option<(PathBuf, PathBuf)> {
    let segment = PathBuf::from(std::env::var_os("CUETHREAD_EXPERIMENT_SEGMENTATION")?);
    let embedding = PathBuf::from(std::env::var_os("CUETHREAD_EXPERIMENT_TIMELINE_EMBEDDING")?);
    (segment.is_absolute() && embedding.is_absolute()).then_some((segment, embedding))
}

impl Drop for SpeakerEngine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn root() -> Result<PathBuf, String> {
    let path = if let Some(path) = std::env::var_os("CUETHREAD_SPEAKER_HOME") {
        PathBuf::from(path)
    } else if crate::models::resources().is_some() {
        crate::models::model_root()?
            .parent()
            .ok_or("모델 폴더 경로를 찾을 수 없습니다.")?
            .join("SpeakerModels")
    } else {
        PathBuf::from(std::env::var_os("HOME").ok_or("사용자 폴더를 찾을 수 없습니다.")?)
            .join("Library/Application Support/CueThread/SpeakerModels")
    };
    if !path.is_absolute() {
        return Err("화자 모델 경로는 절대 경로여야 합니다.".into());
    }
    Ok(path)
}

#[cfg(test)]
#[path = "tests/speaker_engine.rs"]
mod tests;
