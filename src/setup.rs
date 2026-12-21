//! One background operation at a time. Only explicit transfers can use the network.
//! The old active.json remains readable by CueThread 0.1.x.
use crate::{
    Event,
    catalog::catalog,
    device::Device,
    inventory::{active_id, read_json, store},
    models::{self, Models},
};
use cue_model_store::read_selection as setup_selection;
use serde_json::{Value, json};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) mod location;
mod transfer;

const SAMPLE: &[u8] = include_bytes!("../support/sample.pcm");
const PAUSE: u64 = 1;
const CANCEL: u64 = 2;
type Result<T> = std::result::Result<T, String>;

#[must_use]
struct OperationLock(fs::File);

impl Drop for OperationLock {
    fn drop(&mut self) {
        // A concurrent fork can briefly keep the file description alive after
        // close. Release the lock when this operation ends, even in that window.
        let _ = self.0.unlock();
    }
}

// Hold the same lock across the transfer, runtime check and selection commit.
// The installer subprocess has a separate, shorter lock around component writes.
fn lock_operation(root: &Path) -> Result<OperationLock> {
    let path = root.join(".operation.lock");
    if root.is_symlink() || path.is_symlink() {
        return Err("모델 보관 위치를 확인하세요.".into());
    }
    crate::storage::private_dir()
        .recursive(true)
        .create(root)
        .map_err(|_| "모델 폴더를 만들 수 없습니다.")?;
    let file = crate::storage::private_file_options()
        .write(true)
        .create(true)
        .open(path)
        .map_err(|_| "모델 폴더의 쓰기 권한을 확인하세요.")?;
    file.try_lock()
        .map_err(|_| "다른 모델 작업이 진행 중입니다. 잠시 후 다시 시도하세요.")?;
    Ok(OperationLock(file))
}

// Bump when pacing, inference settings or latency thresholds change.
// Revision 3 replaces measurements from the previous inference workers.
const BENCHMARK_REVISION: u32 = 3;

// This local cache key never substitutes for SHA-256 file verification.
fn measurement_key(catalog: &Value, id: &str, sample: &[u8], revision: u32) -> Option<String> {
    let profile = catalog["profiles"]
        .as_array()?
        .iter()
        .find(|p| p["id"] == id)?;
    let mut hash = DefaultHasher::new();
    (
        revision,
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        sample,
    )
        .hash(&mut hash);
    for kind in ["qwen", "hy"] {
        let key = profile[kind].as_str()?;
        key.hash(&mut hash);
        for file in catalog["components"][key]["files"].as_array()? {
            (file["path"].as_str()?, file["sha256"].as_str()?).hash(&mut hash);
        }
    }
    Some(format!("{:016x}", hash.finish()))
}

fn complete_sample(stats: &Value) -> bool {
    stats["slow"].is_boolean()
        && stats["final_ms"].is_u64()
        && stats["asr_ratio"].as_f64().is_some_and(|r| r > 0.)
        && (stats["slow"] == true || stats["first_ms"].is_u64())
}

// Only use after hardware binding, pin/revision validation and file verification.
// A manual retest and a new installation always run the full sample.
fn reusable_sample(action: &str, stats: &Value) -> bool {
    action == "activate" && stats["failed"] != true && complete_sample(stats)
}

fn retain_current_measurements(state: &mut Value, catalog: &Value) {
    let Some(records) = state["measurements"].as_object_mut() else {
        state["measurements"] = json!({});
        return;
    };
    records.retain(|id, stats| {
        (complete_sample(stats) || stats["failed"] == true)
            && measurement_key(catalog, id, SAMPLE, BENCHMARK_REVISION)
                .is_some_and(|key| stats["key"] == key)
    });
}

// Called only after the installer verified all files. A failed execution must
// supersede a cached success. Cancelling a job says nothing about performance.
fn checked_sample(
    root: &Path,
    state: &mut Value,
    id: &str,
    result: Result<Value>,
    interrupted: bool,
) -> Result<Value> {
    if interrupted {
        return Err("작업 중단".into());
    }
    let key = measurement_key(catalog()?, id, SAMPLE, BENCHMARK_REVISION)
        .ok_or("모델 구성을 확인할 수 없습니다.")?;
    match result {
        Ok(mut stats) => {
            stats["key"] = key.into();
            stats["limited"] = Device::limited_sample(&stats).into();
            Ok(stats)
        }
        Err(message) => {
            state["measurements"][id] = json!({"key":key, "failed":true});
            models::atomic_write(&root.join("selection.json"), state.to_string().as_bytes())?;
            Err(message)
        }
    }
}

fn bind_measurements(state: &mut Value, device: &Device) {
    let key = device.hardware_key();
    if state["hardware"] != key {
        state["measurements"] = json!({});
        state["hardware"] = json!(key);
    }
}

// A removed model must pass the first-install checks again. Preserve evidence
// of a slow or failed run so deleting it cannot trigger the same recommendation.
fn applicable_sample(sample: &Value, installed: bool) -> &Value {
    if installed || sample["failed"] == true || Device::limited_sample(sample) {
        sample
    } else {
        &Value::Null
    }
}

#[derive(Default)]
pub struct Manager {
    task: Option<thread::JoinHandle<()>>,
    signal: Arc<AtomicU64>,
    pub busy: bool,
    current: String,
    transfer: transfer::State,
}
impl Manager {
    pub fn scanning(&self) -> bool {
        self.busy && self.current.is_empty()
    }
    pub fn interrupt(&self, id: &str, cancel: bool) {
        if self.busy && self.current == id {
            self.signal
                .store(if cancel { CANCEL } else { PAUSE }, Ordering::Release)
        }
    }
    pub fn shutdown(&mut self) {
        self.signal.store(PAUSE, Ordering::Release);
        if let Some(t) = self.task.take() {
            let _ = t.join();
        }
    }
    pub fn launch(
        &mut self,
        action: &'static str,
        id: String,
        removal_token: Option<String>,
        events: Sender<Event>,
        mut models: Models,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.current = id.clone();
        self.signal = Arc::default();
        let signal = self.signal.clone();
        self.task = Some(thread::spawn(move || {
            let task = Task {
                signal,
                events: &events,
                id: &id,
                removal_token: removal_token.as_deref(),
            };

            let mut ready = (false, false);
            let result = if action == "move" {
                let change = location::change(&id, &task.signal);
                models.refresh_root();
                models::model_root().and_then(|root| {
                    let scan = Task { id:"", ..task };
                    let mut details = scan.run(&root, "scan",Some((&mut models, &mut ready)))?;
                    details["job"]=match change {
                        Ok(())=>json!({"stage":"done","action":"move","message":"저장 위치를 확인했습니다. 기존 파일은 유지됩니다."}),
                        Err(message)=>json!({"stage":"error","action":"move","message":message}),
                    };
                    Ok(details)
                })
            } else {
                models.refresh_root();
                models::model_root()
                    .and_then(|root| task.run(&root, action, Some((&mut models, &mut ready))))
            };
            let _ = events.send(Event::SetupFinished(result, ready));
        }));
    }
}
fn pending_action(saved: &Value) -> &'static str {
    match saved.get("action") {
        Some(action) if action == "trial" => "trial",
        Some(action) if action == "download" => "download",
        Some(action) if action == "install" => "install",
        // Older pending files predate download-only mode.
        None => "install",
        Some(_) => "unknown",
    }
}

// Only an interrupted, paused or staged transfer owns the pending slot.
// A failed download can be retried from partial files without blocking the
// next model the user selects. The caller holds the store operation lock.
fn release_pending(pending: &Path, id: &str) -> Result<()> {
    if read_json(pending)["id"] == id {
        fs::remove_file(pending).map_err(|_| "다운로드 상태를 확인하세요.")?;
    }
    Ok(())
}

// The probe checks the bundled engines. A failure alone cannot diagnose
// permissions or network access, and the macOS probe never opens a TCP port.
fn runtime_issue((translation, recognition): (bool, bool)) -> Option<&'static str> {
    match (translation, recognition) {
        (true, true) => None,
        (true, false) => Some("음성 인식 엔진을 확인하지 못했습니다. ‘기기 다시 분석’을 누르세요."),
        (false, true) => Some("로컬 번역 엔진을 확인하지 못했습니다. ‘기기 다시 분석’을 누르세요."),
        (false, false) => {
            Some("모델 실행 환경을 확인하지 못했습니다. ‘기기 다시 분석’을 누르세요.")
        }
    }
}

struct Task<'a> {
    signal: Arc<AtomicU64>,
    events: &'a Sender<Event>,
    id: &'a str,
    removal_token: Option<&'a str>,
}
impl Task<'_> {
    fn progress(&self, mut job: Value) {
        job["id"] = if job["action"] == "clear" {
            json!("")
        } else {
            json!(self.id)
        };
        let _ = self.events.send(Event::InstallUpdate(job));
    }
    fn script(&self, root: &Path, action: &str) -> Result<Value> {
        store::run_with_token(
            root,
            action,
            self.id,
            self.removal_token,
            || self.signal.load(Ordering::Acquire) != 0,
            |mut job| {
                job["action"] = json!(action);
                self.progress(job)
            },
        )
    }

    fn save_sample(
        &self,
        root: &Path,
        action: &str,
        state: &mut Value,
        stats: &Value,
        before: &str,
        keep: bool,
    ) -> Result<bool> {
        let select = matches!(action, "install" | "activate") && !keep;
        let was_previous = state["previous"]["id"] == self.id;
        if select {
            if before != self.id && !before.is_empty() {
                state["previous"] = json!({"id":before});
            } else if was_previous {
                state["previous"] = Value::Null;
            }
            state["active"] = json!({"id":self.id});
        }
        state["measurements"][self.id] = stats.clone();
        models::atomic_write(&root.join("selection.json"), state.to_string().as_bytes())?;
        Ok(select && (before != self.id || was_previous))
    }

    fn execute(&self, root: &Path, action: &str, state: &mut Value) -> Result<(Value, Value)> {
        let command = match action {
            "activate" | "benchmark" => "verify",
            other => other,
        };
        let mut scan = self.script(root, command)?;
        let mut job = json!({"id":self.id,"stage":"ready","message":"파일 검증이 완료되었습니다."});
        match action {
            "remove" | "remove_current" | "clear" | "cancel" => {
                job = json!({"stage":"idle"});
            }
            "download" => {
                job["message"] = json!("모델 다운로드와 파일 확인을 마쳤습니다.");
            }
            "scan" => {
                job = json!({"stage":"idle"});
                let pending = read_json(&root.join("pending.json"));
                if let Some(id) = pending["id"].as_str() {
                    job = json!({"id":id,"action":pending_action(&pending),"stage":"paused","message":"중단된 설치를 이어받을 수 있습니다."});
                }
            }
            // A speaker retry checks the existing files and runs the same
            // local sample again, without touching the selected caption pair.
            "install" | "verify" if self.id == "speaker" => {
                self.progress(json!({"stage":"testing","message":"내장 음성으로 화자 구분 모델을 확인하고 있습니다."}));
                let mut speaker = crate::speaker_engine::SpeakerEngine::open()?;
                if speaker.embed(&samples()[..32000])?.is_empty() {
                    return Err("화자 구분 실행을 확인할 수 없습니다.".into());
                }
                job["message"] = json!("화자 구분 준비를 마쳤습니다.");
            }
            "install" | "activate" | "benchmark" | "trial" => {
                let cached = reusable_sample(action, &state["measurements"][self.id]);
                let paths = &scan["paths"][self.id];
                let result = Models::for_candidate(root, paths).and_then(|mut models| {
                    models.set_cancellation(self.signal.clone(), 0);
                    if cached {
                        // Probe the selected runtime before replacing a working pair.
                        if let Some(issue) = runtime_issue(models.capabilities()) {
                            return Err(issue.into());
                        }
                        return Ok(state["measurements"][self.id].clone());
                    }
                    self.progress(json!({"stage":"testing","action":action,"message":"내장 음성으로 실제 번역 속도를 확인하고 있습니다."}));
                    benchmark(&mut models)
                });
                let stats = checked_sample(
                    root,
                    state,
                    self.id,
                    result,
                    self.signal.load(Ordering::Acquire) != 0,
                )?;
                if action == "activate" {
                    job["action"] = json!(action);
                    job["reused_measurement"] = json!(cached);
                }
                let limited = stats["limited"] == true;
                let before = active_id(&scan, state).to_owned();
                let keep =
                    limited && !before.is_empty() && before != self.id && action == "install";
                let changed = self.save_sample(root, action, state, &stats, &before, keep)?;
                if changed {
                    // Refresh removal previews with the new active and previous profiles.
                    scan = self.script(root, "scan")?;
                }
                let note = if keep {
                    "자막이 밀릴 수 있어 기존 구성을 유지했습니다."
                } else if limited {
                    "자막이 밀릴 수 있습니다. 다른 앱을 닫거나 가벼운 구성을 비교하세요."
                } else {
                    "샘플 번역을 마쳤습니다."
                };
                job["message"] = json!(format!(
                    "{} 인식 {:.2}배속 · 마지막 번역 {}ms",
                    note,
                    1.0 / stats["asr_ratio"].as_f64().unwrap_or(1.).max(0.001),
                    stats["final_ms"]
                ));
                if let Some(first) = stats["first_ms"].as_u64() {
                    job["message"] = json!(format!(
                        "{} · 첫 번역 {}ms",
                        job["message"].as_str().unwrap_or_default(),
                        first
                    ));
                }
                if cached {
                    // Do not claim a fresh benchmark or publish stale timings as a new result.
                    job["message"] = json!("");
                }
                job["measurement"] = stats;
            }
            _ => {}
        }
        Ok((scan, job))
    }

    fn run(
        &self,
        root: &Path,
        action: &str,
        probe: Option<(&mut Models, &mut (bool, bool))>,
    ) -> Result<Value> {
        // Bind the intent observed in this window to the operation under
        // lock. Another window may have replaced the same ID's pending file.
        let resume = match action {
            "resume" => Some("install"),
            "resume_trial" => Some("trial"),
            "resume_download" => Some("download"),
            _ => None,
        };
        if action != "scan" && !crate::catalog::allows(resume.unwrap_or(action), self.id) {
            return Err("등록되지 않은 모델입니다.".into());
        }
        let _operation = (action != "scan")
            .then(|| lock_operation(root))
            .transpose()?;
        // A damaged file must not hide installed models or silently activate a
        // legacy pair. Use a read-only view until selection metadata is fixed.
        let (mut state, selection_error) = match setup_selection(root) {
            Ok(state) => (state, None),
            Err(e) if action == "scan" => (json!({"active":false}), Some(e)),
            Err(e) => return Err(e),
        };
        let device = Device::measure();
        bind_measurements(&mut state, &device);
        retain_current_measurements(&mut state, catalog()?);
        let pending = root.join("pending.json");
        let action = if let Some(intent) = resume {
            let saved = read_json(&pending);
            if saved["id"] != self.id || pending_action(&saved) != intent {
                return Err("이어받을 모델을 다시 확인하세요.".into());
            }
            intent
        } else {
            action
        };
        let transfer = matches!(action, "install" | "download" | "trial");
        if transfer {
            if pending.exists() {
                let saved = read_json(&pending);
                if saved["id"] != self.id || pending_action(&saved) != action {
                    return Err("기존 다운로드를 마치거나 취소하세요.".into());
                }
            }
            models::atomic_write(
                &pending,
                json!({"id":self.id,"action":action}).to_string().as_bytes(),
            )?;
        }
        let result = self.execute(root, action, &mut state);
        let (scan, mut job) = match (result, self.signal.load(Ordering::Acquire)) {
            (Ok(done), _) => done,
            (Err(_), CANCEL) if transfer => (self.script(root, "cancel")?, json!({"stage":"idle"})),
            (Err(_), PAUSE) if transfer => (
                self.script(root, "scan")?,
                json!({"id":self.id,"stage":"paused","message":"다운로드를 일시 정지했습니다."}),
            ),
            (Err(e), _) if action != "scan" => (
                self.script(root, "scan")?,
                json!({"stage":"error","id":self.id,"message":e,"action":action}),
            ),
            (Err(e), _) => return Err(e),
        };
        if let Some(message) = selection_error {
            job = json!({"stage":"error", "message":message});
        }
        if matches!(action, "remove" | "remove_current" | "clear" | "download") {
            // The installer owns deselection and download-only repair under its lock.
            let saved = setup_selection(root)?;
            for key in ["active", "previous"] {
                state[key] = saved[key].clone();
            }
        }
        if action == "clear" {
            job["id"] = json!("");
        }
        if transfer || matches!(action, "clear" | "benchmark") {
            job["action"] = json!(action);
        }
        if (transfer && job["stage"] != "paused")
            || (matches!(action, "cancel" | "activate" | "remove" | "remove_current")
                && job["stage"] != "error")
        {
            release_pending(&pending, self.id)?;
        }
        let active = active_id(&scan, &state);
        // Installation or benchmarking can take minutes. Refresh transient load.
        let device = if action == "scan" {
            device
        } else {
            Device::measure()
        };
        let slow = state["measurements"][active]["slow"] == true;
        let mut list = scan["profiles"].as_array().ok_or("모델 목록 오류")?.clone();
        for p in &mut list {
            let id = p["id"].as_str().unwrap_or_default();
            let measured = applicable_sample(&state["measurements"][id], p["installed"] == true);
            let description = p["detail"].as_str().ok_or("모델 목록 오류")?;
            let detail = if let Some(ms) = measured["final_ms"].as_u64() {
                format!(
                    "{} 샘플 최종 지연 {}ms{}",
                    description,
                    ms,
                    if measured["slow"] == true {
                        " · 지연 주의"
                    } else {
                        ""
                    }
                )
            } else {
                description.to_string()
            };
            p["preset"] = crate::catalog::PRESETS.contains(&id).into();
            p["reason"] = json!(detail);
            p["slow"] = measured["slow"].clone();
            if complete_sample(measured) {
                p["limited"] = Device::limited_sample(measured).into();
            }
            p["failed"] = measured["failed"].clone();
            p["asr_ratio"] = measured["asr_ratio"].clone();
            p["final_ms"] = measured["final_ms"].clone();
            p["first_ms"] = measured["first_ms"].clone();
            device.assess_profile(p);
        }
        let mut stored = std::collections::HashSet::new();
        let mut unique_bytes = 0;
        for p in &mut list {
            for (field, size, installed) in [
                ("qwen", "asr_bytes", "asr_installed"),
                ("hy", "mt_bytes", "mt_installed"),
            ] {
                let key = p[field].as_str().ok_or("모델 구성 오류")?;
                let bytes = crate::catalog::component_bytes(key).ok_or("모델 크기 오류")?;
                if p[installed] == true && stored.insert(key.to_owned()) {
                    unique_bytes += bytes;
                }
                p[size] = json!(bytes);
            }
        }
        Device::annotate_related_profiles(&mut list);
        if job["stage"] == "paused" {
            let item = if job["id"] == "speaker" {
                Some(&scan["speaker"])
            } else {
                list.iter().find(|p| p["id"] == job["id"])
            };
            if let Some(p) = item {
                let done = p["partial_bytes"].as_u64().unwrap_or_default();
                job["received"] = json!(done);
                job["total"] = json!(done + p["download_bytes"].as_u64().unwrap_or_default());
            } else {
                job = json!({"stage":"idle"});
            }
        }
        let free = scan["free_bytes"].as_u64().unwrap_or_default();
        let (mut recommended, mut reason) = device.recommend(&list, active, slow, free);
        // The store refuses a trial that could revive a damaged selection.
        let stale_selection = state["active"].is_object() && state["active"]["id"] != active;
        let mut trial = if stale_selection || job["stage"] == "error" && job["id"].is_null() {
            None
        } else {
            device.trial_candidate(&list, active, &recommended, free)
        };
        if let Some((models, ready)) = probe {
            *ready = models.probe_inventory(&scan["paths"][active]);
            if !active.is_empty()
                && let Some(issue) = runtime_issue(*ready)
            {
                recommended.clear();
                trial = None;
                reason = issue.into();
                // An actual failed launch supersedes an earlier successful sample.
                if let Some(p) = list.iter_mut().find(|p| p["id"] == active) {
                    p["suitability"] = json!("unsupported");
                    p["suitability_reason"] = json!(reason);
                    p["load_warning"] = Value::Null;
                }
            }
        }
        let (trial, trial_reason) = trial.unwrap_or_default();
        let tiers = Device::include_trial(
            device.display_tiers(&recommended, active),
            &recommended,
            active,
            trial,
        );
        Ok(
            json!({"custom_folder":root.join(".cuethread-store").is_file(),
                "model_folder":if root.join(".cuethread-store").is_file() {root.parent().and_then(Path::file_name).and_then(|s|s.to_str()).unwrap_or("사용자 지정")}else{"기본 위치"},
                "unique_bytes":unique_bytes,"tiers":tiers,"trial":trial,"trial_reason":trial_reason,"profiles":list,"speaker_profile":scan["speaker"],"speaker":scan["speaker"]["installed"],
            "active":active,"previous":crate::inventory::selected_id(&state,"previous"),"recommended":recommended,"reason":reason,
            "clear_bytes":scan["clear_bytes"],"clear_profiles":scan["clear_profiles"],"clear_keys":scan["clear_keys"],
            "clear_token":scan["clear_token"],"clear_reason":scan["clear_reason"],
            "model_folder_available":root.is_dir() && !root.is_symlink(),
            "free_bytes":scan["free_bytes"],"device":device.summary(),"device_overview":device.overview(),"job":job}),
        )
    }
}
/// Explicit local-only diagnostic and activation. Never fetch missing components.
pub fn check_installed(id: &str, activate: bool) -> Result<Value> {
    let action = if activate { "activate" } else { "benchmark" };
    let (tx, _) = mpsc::channel();
    let result = Task {
        events: &tx,
        signal: Arc::default(),
        id,
        removal_token: None,
    }
    .run(&models::model_root()?, action, None)?;
    if result["job"]["stage"] == "error" {
        return Err(result["job"]["message"]
            .as_str()
            .unwrap_or("Model validation failed.")
            .into());
    }
    Ok(result["job"].clone())
}
pub fn report() -> Result<Value> {
    let (tx, _) = mpsc::channel();
    Task {
        events: &tx,
        signal: Arc::default(),
        id: "",
        removal_token: None,
    }
    .run(&models::model_root()?, "scan", None)
}
fn samples() -> Vec<i16> {
    SAMPLE
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| i16::from_le_bytes([s[0], s[1]]))
        .collect()
}
fn benchmark(models: &mut Models) -> Result<Value> {
    let pcm = samples();
    models.stream_start()?;
    crate::translation::korean(models.translate("Please start the meeting.", &[]))?;
    let mut compute = Duration::ZERO;
    let mut english = None;
    let mut first = None;
    let start = Instant::now();
    let mut text = String::new();
    for (i, chunk) in pcm.chunks(8000).enumerate() {
        let due = Duration::from_micros(((i * 8000 + chunk.len()) * 1_000_000 / 16000) as u64);
        thread::sleep(due.saturating_sub(start.elapsed()));
        let tick = Instant::now();
        let last = i * 8000 + chunk.len() == pcm.len();
        let update = models.stream_append(chunk, last)?;
        compute += tick.elapsed();
        if last && (!update.is_final || update.text.trim().is_empty()) {
            return Err("최종 음성 인식 결과가 없습니다. 모델을 재검사하세요.".into());
        }
        if !update.text.trim().is_empty() {
            english.get_or_insert(start.elapsed().as_millis());
            text = update.text;
            if first.is_none() && !last && text.split_whitespace().count() >= 3 {
                crate::translation::korean(models.translate(&text, &[]))?;
                first = Some(start.elapsed().as_millis());
            }
        }
    }
    if text.is_empty() {
        return Err("내장 음성을 인식하지 못했습니다. 모델을 재검사하세요.".into());
    }
    crate::translation::korean(models.translate(&text, &[]))?;
    let duration = pcm.len() as f64 / 16000.;
    let ratio = compute.as_secs_f64() / duration;
    let lag = (start.elapsed().as_secs_f64() - duration).max(0.);
    Ok(
        json!({"asr_ratio":ratio,"english_ms":english,"first_ms":first,"final_ms":(lag*1000.) as u64,"slow":ratio>=1. || lag>2. || first.is_none_or(|ms|ms>4500)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_failure_names_only_the_unavailable_engine() {
        assert_eq!(runtime_issue((true, true)), None);
        for (ready, label) in [
            ((true, false), "음성 인식"),
            ((false, true), "로컬 번역"),
            ((false, false), "모델 실행 환경"),
        ] {
            let message = runtime_issue(ready).unwrap();
            assert!(message.contains(label) && message.contains("기기 다시 분석"));
            assert!(!message.contains("권한"));
        }
    }

    #[test]
    fn only_verified_switches_reuse_complete_successful_measurements() {
        let measured = json!({"slow":false,"first_ms":800,"final_ms":220,"asr_ratio":0.4});
        assert!(reusable_sample("activate", &measured));
        for action in [
            "benchmark",
            "install",
            "trial",
            "verify",
            "download",
            "scan",
        ] {
            assert!(!reusable_sample(action, &measured));
        }
        for invalid in [
            Value::Null,
            json!({"failed":true}),
            json!({"slow":false,"asr_ratio":0.4,"final_ms":220}),
        ] {
            assert!(!reusable_sample("activate", &invalid));
        }
        let mut failed = measured;
        failed["failed"] = true.into();
        assert!(!reusable_sample("activate", &failed));
    }

    #[test]
    fn measurements_follow_sample_method_and_component_pins() {
        let mut catalog = catalog().unwrap().clone();
        let key = |id| measurement_key(&catalog, id, SAMPLE, BENCHMARK_REVISION).unwrap();
        let light = key("light");
        assert_ne!(
            measurement_key(&catalog, "light", b"new", BENCHMARK_REVISION).unwrap(),
            light
        );
        assert_ne!(
            measurement_key(&catalog, "light", SAMPLE, BENCHMARK_REVISION + 1).unwrap(),
            light
        );
        let mut state = json!({
            "active":{"id":"light"}, "previous":{"id":"accurate"},
            "measurements":{
                "light":{"key":light, "slow":true, "final_ms":2300, "asr_ratio":1.1},
                "accurate":{"key":key("accurate"), "slow":false, "final_ms":300, "asr_ratio":0.4,"first_ms":1100},
                "balanced":{"slow":false, "final_ms":300, "asr_ratio":0.4,"first_ms":1100},
                "efficient":{"key":key("efficient"), "slow":true},
                "advanced":{"key":key("advanced"), "slow":false,"final_ms":300}
            }
        });
        retain_current_measurements(&mut state, &catalog);
        assert_eq!(state["measurements"].as_object().unwrap().len(), 2);
        catalog["components"]["hy18q4"]["files"][0]["sha256"] = json!("changed");
        retain_current_measurements(&mut state, &catalog);
        assert!(state["measurements"]["light"].is_null());
        assert_eq!(state["measurements"]["accurate"]["final_ms"], 300);
        assert_eq!(state["active"]["id"], "light");
        assert_eq!(state["previous"]["id"], "accurate");
    }

    #[test]
    fn native_inference_discards_legacy_timings_and_failures_without_changing_selection() {
        for portable in [false, true] {
            let data = crate::catalog::test_catalog(portable);
            let legacy = |id| measurement_key(&data, id, SAMPLE, 2).unwrap();
            let current = measurement_key(&data, "accurate", SAMPLE, BENCHMARK_REVISION).unwrap();
            let valid =
                json!({"key":current,"slow":false,"final_ms":350,"asr_ratio":0.3,"first_ms":900});
            let mut state = json!({
                "active":{"id":"qwen06_hy7q4"}, "previous":{"id":"balanced"},
                "measurements":{
                    "qwen06_hy7q4":{"key":legacy("qwen06_hy7q4"),"slow":false,"final_ms":200,"asr_ratio":0.2,"first_ms":800},
                    "balanced":{"key":legacy("balanced"),"slow":true,"final_ms":2400,"asr_ratio":1.2},
                    "light":{"key":legacy("light"),"failed":true},
                    "accurate":valid
                }
            });
            retain_current_measurements(&mut state, &data);
            assert_eq!(state["measurements"], json!({"accurate":valid}));
            assert_eq!(state["active"]["id"], "qwen06_hy7q4");
            assert_eq!(state["previous"]["id"], "balanced");
        }
    }

    #[test]
    fn a_removed_pair_loses_its_success_badge_but_keeps_evidence_of_risk() {
        let good = json!({"slow":false,"asr_ratio":0.3,"first_ms":1000,"final_ms":450});
        assert_eq!(applicable_sample(&good, true), &good);
        assert!(applicable_sample(&good, false).is_null());
        for sample in [
            json!({"failed":true}),
            json!({"slow":true}),
            json!({"slow":false, "asr_ratio":0.81}),
        ] {
            assert_eq!(applicable_sample(&sample, false), &sample);
        }
    }

    #[test]
    fn failed_sample_replaces_cached_success_and_retest_recovers_without_switching() {
        let root = std::env::temp_dir().join(format!("ct-failed-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut state = json!({"active":{"id":"balanced"}, "measurements":{}});
        let sample = json!({"slow":false,"asr_ratio":0.4,"first_ms":1100,"final_ms":550});
        for cached in [false, true] {
            if cached {
                let prior =
                    checked_sample(&root, &mut state, "advanced", Ok(sample.clone()), false)
                        .unwrap();
                state["measurements"]["advanced"] = prior;
            }
            let before = state.clone();
            assert!(
                checked_sample(&root, &mut state, "advanced", Err("cancel".into()), true).is_err()
            );
            assert_eq!(state, before);
            assert!(
                checked_sample(&root, &mut state, "advanced", Err("runtime".into()), false)
                    .is_err()
            );
            state = setup_selection(&root).unwrap();
            retain_current_measurements(&mut state, catalog().unwrap());
            let failed = &state["measurements"]["advanced"];
            assert_eq!(failed["failed"], true);
            assert!(failed["final_ms"].is_null());
            assert_eq!(state["active"]["id"], "balanced");
        }
        let mut marginal = sample.clone();
        marginal["asr_ratio"] = json!(0.8);
        assert_eq!(
            checked_sample(&root, &mut state, "advanced", Ok(marginal), false).unwrap()["limited"],
            true
        );
        let recovered = checked_sample(&root, &mut state, "advanced", Ok(sample), false).unwrap();
        assert_eq!(recovered["limited"], false);
        assert!(recovered["failed"].is_null());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unreadable_or_invalid_selection_is_never_replaced_by_sample_results() {
        let root = std::env::temp_dir().join(format!("ct-bad-selection-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("selection.json");
        assert_eq!(setup_selection(&root).unwrap(), json!({}));
        let valid = json!({"active":false, "previous":{"id":"balanced"}}).to_string();
        std::fs::write(&path, &valid).unwrap();
        assert_eq!(setup_selection(&root).unwrap()["active"], false);
        for bytes in ["[".into(), "null".into(), valid + &" ".repeat(32000)] {
            std::fs::write(&path, &bytes).unwrap();
            assert!(setup_selection(&root).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bytes);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn broken_selection_preserves_inventory_but_disables_changes() {
        let root = std::env::temp_dir().join(format!("ct-readonly-scan-{}", std::process::id()));
        let speaker = root.join("components/speaker");
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(&speaker).unwrap();
        let entry = &catalog().unwrap()["components"]["speaker"]["files"][0];
        let file = speaker.join(entry["path"].as_str().unwrap());
        fs::File::create(&file)
            .unwrap()
            .set_len(entry["size"].as_u64().unwrap())
            .unwrap();
        let selection = root.join("selection.json");
        let pending = root.join("pending.json");
        fs::write(&selection, b"{").unwrap();
        fs::write(&pending, br#"{"id":"speaker","action":"download"}"#).unwrap();
        let (tx, _) = mpsc::channel();
        let task = Task {
            events: &tx,
            id: "speaker",
            removal_token: None,
            signal: Arc::default(),
        };
        let scan = task.run(&root, "scan", None).unwrap();
        assert!(!scan["profiles"].as_array().unwrap().is_empty());
        assert_eq!(scan["active"], "");
        assert_eq!(scan["speaker"], true);
        assert_eq!(scan["speaker_profile"]["removable"], false);
        assert_eq!(scan["clear_keys"], json!([]));
        assert_eq!(scan["job"]["stage"], "error");
        let message = setup_selection(&root).unwrap_err();
        assert_eq!(scan["job"]["message"], message);
        for action in ["remove", "cancel", "install"] {
            assert_eq!(task.run(&root, action, None).unwrap_err(), message);
        }
        assert!(file.is_file());
        assert_eq!(fs::read(selection).unwrap(), b"{");
        assert_eq!(read_json(&pending)["action"], "download");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn transferring_installations_requires_new_timings_but_keeps_both_selections() {
        let mut state = json!({
            "active":{"id":"accurate"}, "previous":{"id":"balanced"},
            "measurements":{"accurate":{"final_ms":800,"slow":false}}
        });
        let mut machine: Device = serde_json::from_value(json!({
            "cpu":"machine A", "cores":14, "total":25769803776u64, "gpu":"gpu"
        }))
        .unwrap();
        bind_measurements(&mut state, &machine);
        assert_eq!(state["measurements"], json!({}));
        state["measurements"]["accurate"] = json!({"final_ms":800,"slow":false});
        bind_measurements(&mut state, &machine);
        assert_eq!(state["measurements"]["accurate"]["final_ms"], 800);
        machine = serde_json::from_value(json!({
            "cpu":"machine B", "cores":14, "total":25769803776u64, "gpu":"gpu"
        }))
        .unwrap();
        bind_measurements(&mut state, &machine);
        assert_eq!(state["measurements"], json!({}));
        assert_eq!(state["active"]["id"], "accurate");
        assert_eq!(state["previous"]["id"], "balanced");
    }

    #[test]
    fn bundled_sample_has_voice_and_fits_stream() {
        let data = samples();
        assert_eq!(data.len(), 108800);
        assert!(data.iter().any(|s| s.unsigned_abs() > 1000));
    }
    #[test]
    fn competing_operations_leave_pending_selection_untouched() {
        let root = std::env::temp_dir().join(format!("ct-model-lock-{}", std::process::id()));
        let guard = lock_operation(&root).unwrap();
        // Simulate an unrelated child that inherited this descriptor before exec.
        #[cfg(unix)]
        let _inherited = guard.0.try_clone().unwrap();
        let pending = root.join("pending.json");
        fs::write(&pending, br#"{"id":"light","action":"download"}"#).unwrap();
        let (tx, _) = mpsc::channel();
        let task = Task {
            events: &tx,
            id: "balanced",
            removal_token: None,
            signal: Arc::default(),
        };
        for action in ["install", "download", "activate", "benchmark", "remove"] {
            assert!(
                task.run(&root, action, None)
                    .unwrap_err()
                    .contains("다른 모델 작업")
            );
        }
        assert_eq!(
            read_json(&pending),
            json!({"id":"light","action":"download"})
        );
        drop(guard);
        drop(lock_operation(&root).unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_speaker_install_releases_the_slot_but_keeps_partial_files() {
        let root = std::env::temp_dir().join(format!("ct-speaker-retry-{}", std::process::id()));
        let folder = root.join("partial/speaker");
        fs::create_dir_all(&folder).unwrap();
        let entry = &catalog().unwrap()["components"]["speaker"]["files"][0];
        let partial = folder.join(entry["path"].as_str().unwrap());
        fs::write(&partial, b"sample").unwrap();
        // A directory here makes the installer fail before any network I/O.
        // Read-only scans can still inspect the incomplete transfer.
        fs::create_dir(root.join(".models.lock")).unwrap();
        let (tx, _) = mpsc::channel();
        let mut task = Task {
            events: &tx,
            id: "speaker",
            removal_token: None,
            signal: Arc::default(),
        };
        let pending = root.join("pending.json");
        let failed = task.run(&root, "install", None).unwrap();
        assert_eq!(failed["job"]["stage"], "error");
        assert_eq!(failed["speaker_profile"]["partial_bytes"], 6);
        assert!(!pending.exists());

        task.id = "balanced";
        task.signal.store(PAUSE, Ordering::Release);
        let paused = task.run(&root, "install", None).unwrap();
        assert_eq!(paused["job"]["stage"], "paused");
        assert_eq!(read_json(&pending)["id"], "balanced");
        task.id = "speaker";
        assert!(task.run(&root, "install", None).is_err());
        assert_eq!(read_json(&pending)["id"], "balanced");
        assert_eq!(fs::read(partial).unwrap(), b"sample");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "requires CUETHREAD_TEST_EXECUTABLE and local CUETHREAD_TEST_TRIAL_FIXTURES containing wsmall and hy18q4"]
    fn offline_trial_uses_real_engines_without_activating_the_pair() {
        let source =
            std::path::PathBuf::from(std::env::var_os("CUETHREAD_TEST_TRIAL_FIXTURES").unwrap());
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let id = "wsmall_hy18q4";
        for key in ["wsmall", "hy18q4"] {
            let folder = root.join("components").join(key);
            fs::create_dir_all(&folder).unwrap();
            for f in catalog().unwrap()["components"][key]["files"]
                .as_array()
                .unwrap()
            {
                let name = f["path"].as_str().unwrap();
                fs::copy(source.join(key).join(name), folder.join(name)).unwrap();
            }
        }
        let (events, _) = mpsc::channel();
        let task = Task {
            events: &events,
            id,
            removal_token: None,
            signal: Arc::default(),
        };
        // Check complete pinned files before entering a transfer-capable action.
        let scan = task.script(root, "verify").unwrap();
        assert!(scan["paths"][id]["qwen"].is_string());
        for action in ["trial", "benchmark"] {
            let result = task.run(root, action, None).unwrap();
            let job = &result["job"];
            eprintln!("{job}");
            assert_eq!(job["stage"], "ready");
            assert_eq!(job["action"], action);
            assert!(complete_sample(&job["measurement"]));
            assert_eq!(result["active"], "");
            let state = read_json(&root.join("selection.json"));
            assert!(state["active"]["id"].is_null() && state["previous"]["id"].is_null());
            assert!(complete_sample(&state["measurements"][id]));
            assert!(!root.join("pending.json").exists());
        }
    }

    #[test]
    fn trial_records_fast_slow_and_failed_samples_without_selecting() {
        let (tx, _) = mpsc::channel();
        let task = Task {
            events: &tx,
            id: "light",
            removal_token: None,
            signal: Arc::default(),
        };
        for initial in [
            json!({}),
            json!({"active":false}),
            json!({"active":{"id":"balanced"},"previous":{"id":"light"}}),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let root = folder.path();
            let mut state = initial.clone();
            let before = initial["active"]["id"].as_str().unwrap_or_default();
            for slow in [false, true] {
                let sample = json!({"slow":slow,"asr_ratio":0.4,"final_ms":550,"first_ms":800});
                let stats = checked_sample(root, &mut state, task.id, Ok(sample), false).unwrap();
                assert!(
                    !task
                        .save_sample(root, "trial", &mut state, &stats, before, false)
                        .unwrap()
                );
                let saved = setup_selection(root).unwrap();
                assert_eq!(saved["measurements"]["light"]["slow"], slow);
                for key in ["active", "previous"] {
                    assert_eq!(saved.get(key), initial.get(key));
                }
            }
            assert!(
                checked_sample(root, &mut state, task.id, Err("runtime".into()), false).is_err()
            );
            let saved = setup_selection(root).unwrap();
            assert_eq!(saved["measurements"]["light"]["failed"], true);
            for key in ["active", "previous"] {
                assert_eq!(saved.get(key), initial.get(key));
            }
        }
    }

    #[test]
    fn trial_keeps_its_intent_across_scan_resume_and_failed_retry() {
        let request: crate::Request =
            serde_json::from_value(json!({"type":"trial_models","id":"light"})).unwrap();
        assert_eq!(request.model_action(), Some(("trial", "light", None)));
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (tx, _) = mpsc::channel();
        let task = Task {
            events: &tx,
            id: "light",
            removal_token: None,
            signal: Arc::new(AtomicU64::new(PAUSE)),
        };
        // Fail before any transfer even after clearing the pause signal.
        fs::create_dir(root.join(".models.lock")).unwrap();
        for action in ["trial", "scan", "resume_trial"] {
            let details = task.run(root, action, None).unwrap();
            assert_eq!(details["job"]["stage"], "paused");
            assert_eq!(details["job"]["action"], "trial");
        }
        for action in ["install", "download"] {
            assert!(task.run(root, action, None).is_err());
            assert_eq!(read_json(&root.join("pending.json"))["action"], "trial");
        }
        let pending = root.join("pending.json");
        assert!(task.run(root, "resume", None).is_err());
        fs::write(&pending, br#"{"id":"light","action":"install"}"#).unwrap();
        for action in ["resume_trial", "resume_download"] {
            assert!(task.run(root, action, None).is_err());
            assert_eq!(read_json(&pending)["action"], "install");
        }
        fs::write(&pending, br#"{"id":"light","action":"trial"}"#).unwrap();
        task.signal.store(0, Ordering::Release);
        for action in ["resume_trial", "trial"] {
            let details = task.run(root, action, None).unwrap();
            assert_eq!(details["job"]["stage"], "error");
            assert_eq!(details["job"]["action"], "trial");
            assert!(!root.join("pending.json").exists());
            assert!(!root.join("selection.json").exists());
        }
    }

    #[test]
    fn unknown_install_cannot_overwrite_pending_selection() {
        let root = std::env::temp_dir().join(format!("ct-unknown-install-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let pending = root.join("pending.json");
        fs::write(&pending, br#"{"id":"light"}"#).unwrap();
        let (tx, _) = mpsc::channel();
        for (id, action) in [
            ("unknown", "install"),
            ("speaker", "activate"),
            ("speaker", "benchmark"),
            ("speaker", "trial"),
        ] {
            let task = Task {
                events: &tx,
                id,
                removal_token: None,
                signal: Arc::default(),
            };
            assert!(task.run(&root, action, None).is_err());
            assert_eq!(read_json(&pending)["id"], "light");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn removal_token_reaches_the_offline_installer() {
        let root = std::env::temp_dir().join(format!("ct-removal-token-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join(".cuethread-store"), b"test").unwrap();
        let speaker = root.join("components/speaker");
        fs::create_dir_all(&speaker).unwrap();
        let file = &catalog().unwrap()["components"]["speaker"]["files"][0];
        let path = speaker.join(file["path"].as_str().unwrap());
        // A same-size synthetic file can be inventoried but must fail verification.
        fs::File::create(&path)
            .unwrap()
            .set_len(file["size"].as_u64().unwrap())
            .unwrap();
        let (tx, _) = mpsc::channel();
        let mut task = Task {
            events: &tx,
            id: "speaker",
            removal_token: None,
            signal: Arc::default(),
        };
        let scan = task.script(&root, "scan").unwrap();
        let token = scan["speaker"]["removal_token"].as_str().unwrap();
        assert!(crate::catalog::is_removal_token(token));
        assert_eq!(scan["clear_keys"], json!([]));
        assert!(task.script(&root, "remove").is_err());
        task.removal_token = Some(token);
        assert!(task.script(&root, "remove").unwrap_err().contains("무결성"));
        assert!(path.is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fresh_inventory_and_interrupted_install_are_offline() {
        let root = std::env::temp_dir().join(format!("ct-inventory-{}", std::process::id()));
        let (tx, _) = mpsc::channel();
        let task = Task {
            events: &tx,
            id: "light",
            removal_token: None,
            signal: Arc::default(),
        };
        let scan = task.script(&root, "scan").unwrap();
        assert!(scan["paths"].as_object().unwrap().is_empty());
        assert!(!root.exists());
        let catalog = catalog().unwrap();
        let partial = root
            .join("partial")
            .join(catalog["profiles"][0]["qwen"].as_str().unwrap());
        fs::create_dir_all(&partial).unwrap();
        models::atomic_write(&root.join("pending.json"), br#"{"id":"light"}"#).unwrap();
        let (_, job) = task.execute(&root, "scan", &mut Value::Null).unwrap();
        assert_eq!(job["stage"], "paused");
        assert_eq!(job["action"], "install");
        models::atomic_write(
            &root.join("pending.json"),
            br#"{"id":"light","action":"download"}"#,
        )
        .unwrap();
        let (_, job) = task.execute(&root, "scan", &mut Value::Null).unwrap();
        assert_eq!(job["stage"], "paused");
        assert_eq!(job["action"], "download");
        task.script(&root, "cancel").unwrap();
        assert!(!partial.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
