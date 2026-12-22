//! One background operation at a time. Only explicit transfers can use the network.
//! The old active.json remains readable by CueThread 0.1.x.
use crate::{
    Event,
    device::{CONTENT_WARNING, Device},
    inventory::{active_id, read_json, store},
    models::{self, Models},
};
use cue_model_store::read_selection as setup_selection;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

mod benchmark;
pub(crate) mod location;
pub(crate) mod performance;
use performance::{Context, History};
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

fn complete_sample(stats: &Value) -> bool {
    stats["slow"].is_boolean()
        && stats["final_ms"].is_u64()
        && stats["asr_ratio"].as_f64().is_some_and(|r| r > 0.)
        && (stats["slow"] == true || stats["first_ms"].is_u64())
}

// Only use after hardware binding, pin/revision validation and file verification.
// A manual retest and a new installation always run the full sample.
fn reusable_sample(action: &str, stats: &Value) -> bool {
    action == "activate"
        && stats["failed"] != true
        && stats["needs_review"] != true
        && complete_sample(stats)
}

// A removed model must pass the first-install checks again. Preserve evidence
// of a slow or failed run so deleting it cannot trigger the same recommendation.
fn applicable_sample(sample: &Value, installed: bool) -> &Value {
    if installed
        || sample["failed"] == true
        || sample["needs_review"] == true
        || sample["content_warning"] == true
        || Device::limited_sample(sample)
    {
        sample
    } else {
        &Value::Null
    }
}

const SAMPLE_FIELDS: &[&str] = &[
    "slow",
    "limited",
    "failed",
    "needs_review",
    "content_warning",
    "asr_ratio",
    "final_ms",
    "final_request_ms",
    "final_asr_ms",
    "source_ms",
    "first_ms",
    "request_ms",
];

pub(crate) fn clear_advice(profile: &mut serde_json::Map<String, Value>) {
    for &key in SAMPLE_FIELDS.iter().chain(
        [
            "evidence",
            "usage_warning",
            "reason",
            "sample_scope",
            "load_warning",
            "suitability",
            "suitability_reason",
        ]
        .iter(),
    ) {
        // Keep activation guards until a fresh scan replaces the inventory.
        if matches!(key, "failed" | "needs_review")
            || key == "suitability" && profile.get(key).is_some_and(|s| s == "unsupported")
        {
            continue;
        }
        profile.remove(key);
    }
}

#[derive(Default)]
pub struct Manager {
    task: Option<thread::JoinHandle<()>>,
    signal: Arc<AtomicU64>,
    pub busy: bool,
    current: String,
    transfer: transfer::State,
    pub context: Context,
    preference: (String, String),
    pub pending: Option<performance::Observation>,
}
impl Manager {
    pub fn matches(&self, context: Context, chooser: &crate::chooser::Chooser) -> bool {
        self.context == context
            && (self.preference.0.as_str(), self.preference.1.as_str()) == chooser.preferred_pair()
    }

    pub fn bind(&mut self, context: Context, chooser: &crate::chooser::Chooser) {
        self.context = context;
        let (base, hy) = chooser.preferred_pair();
        self.preference = (base.into(), hy.into());
    }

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
        let context = self.context;
        let preference = self.preference.clone();
        let pending = self.pending.take();
        self.task = Some(thread::spawn(move || {
            if action != "clear_performance"
                && let Some(observation) = pending
            {
                // A read-only store must not prevent a scan or a model change.
                let _ = observation.save();
            }
            let task = Task {
                context,
                signal,
                events: &events,
                id: &id,
                removal_token: removal_token.as_deref(),
            };

            let mut ready = (false, false);
            let moved = (action == "move").then(|| location::change(&id, &task.signal, context));
            models.refresh_root();
            let probe = Probe {
                models: &mut models,
                ready: &mut ready,
                preference: (&preference.0, &preference.1),
            };
            let result = models::model_root().and_then(|root| {
                let Some(change) = moved else {
                    return task.run(&root, action, Some(probe));
                };
                let scan = Task { id: "", ..task };
                let mut details = scan.run(&root, "scan", Some(probe))?;
                details["job"] = match change {
                    Ok(()) => json!({"stage":"done","action":"move","message":"저장 위치를 확인했습니다. 기존 파일은 유지됩니다."}),
                    Err(message) => json!({"stage":"error","action":"move","message":message}),
                };
                Ok(details)
            });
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

struct Probe<'a> {
    models: &'a mut Models,
    ready: &'a mut (bool, bool),
    preference: (&'a str, &'a str),
}

struct Task<'a> {
    context: Context,
    signal: Arc<AtomicU64>,
    events: &'a Sender<Event>,
    id: &'a str,
    removal_token: Option<&'a str>,
}
impl Task<'_> {
    fn progress(&self, mut job: Value) {
        job["id"] = if matches!(job["action"].as_str(), Some("clear" | "clear_partials")) {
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

    fn select_checked(
        &self,
        root: &Path,
        action: &str,
        state: &mut Value,
        before: &str,
        stats: &Value,
        cached: bool,
    ) -> Result<bool> {
        let warning = stats["content_warning"] == true || Device::limited_sample(stats);
        let select = complete_sample(stats)
            && stats["needs_review"] != true
            && stats["failed"] != true
            && matches!(action, "activate" | "install")
            // A fresh warning must be visible before the user can accept it.
            && (!warning || (action == "activate" && cached));
        let was_previous = state["previous"]["id"] == self.id;
        if select {
            if self.signal.load(Ordering::Acquire) != 0 {
                return Err("작업 중단".into());
            }
            if before != self.id && !before.is_empty() {
                state["previous"] = json!({"id":before});
            } else if was_previous {
                state["previous"] = Value::Null;
            }
            state["active"] = json!({"id":self.id});
            // Drop obsolete timings from older app versions only on a selection write.
            if let Some(fields) = state.as_object_mut() {
                fields.remove("hardware");
                fields.remove("measurements");
            }
            models::atomic_write(&root.join("selection.json"), state.to_string().as_bytes())?;
        }
        Ok(select && (before != self.id || was_previous))
    }

    fn execute(
        &self,
        root: &Path,
        action: &str,
        state: &mut Value,
        history: &mut History,
    ) -> Result<(Value, Value)> {
        let command = match action {
            "activate" | "benchmark" => "verify",
            other => other,
        };
        let mut scan = self.script(root, command)?;
        history.context.speaker = scan["speaker"]["installed"] == true;
        let mut job = json!({"id":self.id,"stage":"ready","message":"파일 검증이 완료되었습니다."});
        match action {
            "remove" | "remove_current" | "clear" | "clear_partials" | "cancel" => {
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
                if speaker.embed(&benchmark::pcm(&SAMPLE[..64000]))?.is_empty() {
                    return Err("화자 구분 실행을 확인할 수 없습니다.".into());
                }
                job["message"] = json!("화자 구분 준비를 마쳤습니다.");
            }
            "install" | "activate" | "benchmark" | "trial" => {
                let previous = history.sample(self.id);
                let cached = reusable_sample(action, &previous);
                let paths = &scan["paths"][self.id];
                let result = Models::for_candidate(root, paths).and_then(|mut models| {
                    models.set_cancellation(self.signal.clone(), 0);
                    if cached {
                        if let Some(issue) = runtime_issue(models.capabilities()) {
                            return Err(issue.into());
                        }
                        return Ok(None);
                    }
                    self.progress(json!({"stage":"testing","action":action,"message":"내장 음성으로 실제 번역 속도를 확인하고 있습니다."}));
                    benchmark::run(&mut models, history.context).map(Some)
                });
                let interrupted = self.signal.load(Ordering::Acquire) != 0;
                let stats = match result.transpose() {
                    Some(check) => history.checked(root, self.id, check, interrupted)?,
                    None if interrupted => return Err("작업 중단".into()),
                    None => previous,
                };
                if action == "activate" {
                    job["action"] = json!(action);
                    job["reused_measurement"] = json!(cached);
                }
                let limited = stats["limited"] == true;
                // A repair may have pinned the previous effective selection
                // before making a shared component visible.
                *state = setup_selection(root)?;
                let before = active_id(&scan, state).to_owned();
                let changed = self.select_checked(root, action, state, &before, &stats, cached)?;
                if changed {
                    // Refresh removal previews with the new active and previous profiles.
                    scan = self.script(root, "scan")?;
                }
                let note = if stats["needs_review"] == true {
                    "샘플 번역을 확인하지 못했습니다. 다시 검사해 주세요."
                } else if stats["content_warning"] == true {
                    CONTENT_WARNING
                } else if matches!(action, "install" | "activate")
                    && limited
                    && !before.is_empty()
                    && before != self.id
                {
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

    fn run(&self, root: &Path, action: &str, probe: Option<Probe<'_>>) -> Result<Value> {
        // Bind the intent observed in this window to the operation under
        // lock. Another window may have replaced the same ID's pending file.
        let resume = match action {
            "resume" => Some("install"),
            "resume_trial" => Some("trial"),
            "resume_download" => Some("download"),
            _ => None,
        };
        let clear_history = action == "clear_performance" && self.id.is_empty();
        if !clear_history
            && action != "scan"
            && !crate::catalog::allows(resume.unwrap_or(action), self.id)
        {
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
        let mut history = History::load(root, device.hardware_key(), self.context);
        let action = if clear_history {
            history.clear(root)?;
            if let Some(fields) = state.as_object_mut() {
                let legacy =
                    fields.remove("measurements").is_some() | fields.remove("hardware").is_some();
                if legacy {
                    models::atomic_write(
                        &root.join("selection.json"),
                        state.to_string().as_bytes(),
                    )?;
                }
            }
            "scan"
        } else {
            action
        };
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
        let result = self.execute(root, action, &mut state, &mut history);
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
        if action != "scan" {
            // Report the durable selection even when the worker was cancelled
            // after publishing a repair or a selection write failed.
            state = setup_selection(root)?;
        }
        if matches!(action, "clear" | "clear_partials") {
            job["id"] = json!("");
        }
        if transfer || matches!(action, "clear" | "clear_partials" | "benchmark") {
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
        let mut list = scan["profiles"].as_array().ok_or("모델 목록 오류")?.clone();
        for p in &mut list {
            let id = p["id"].as_str().unwrap_or_default();
            let sample = history.sample(id);
            let measured = applicable_sample(&sample, p["installed"] == true);
            let (evidence, warning) = history.evidence(id, measured);
            let kind = crate::catalog::recognizer_kind(p["qwen"].as_str().unwrap_or_default());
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
            p["recognizer_kind"] = kind.into();
            p["evidence"] = if p["installed"] != true && measured.is_null() {
                "estimated"
            } else {
                evidence
            }
            .into();
            p["usage_warning"] = warning.into();
            p["reason"] = json!(detail);
            for &key in SAMPLE_FIELDS {
                if let Some(value) = measured.get(key) {
                    p[key] = value.clone();
                }
            }
            p["sample_scope"] = measured["scope"].clone();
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
        let preference = probe.as_ref().map(|p| p.preference).unwrap_or_default();
        let current = crate::chooser::effective_profile(&list, active, preference).to_owned();
        let slow = history.sample(&current)["slow"] == true;
        let (mut recommended, mut reason) = device.recommend(&list, &current, slow, free);
        // The store refuses a trial that could revive a damaged selection.
        let stale_selection = state["active"].is_object() && state["active"]["id"] != active;
        let mut trial = if stale_selection || job["stage"] == "error" && job["id"].is_null() {
            None
        } else {
            device.trial_candidate(&list, &current, &recommended, free)
        };
        if let Some(Probe { models, ready, .. }) = probe {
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
        let memory_saver = device.memory_saver();
        let tiers = Device::include_alternatives(
            device.display_tiers(&recommended, &current),
            &recommended,
            &current,
            trial,
            memory_saver,
            &list,
        );
        Ok(
            json!({"context":history.context, "assessed":current, "usage_history": history.has_records() || state["measurements"].as_object().is_some_and(|m| !m.is_empty()),
                "custom_folder":root.join(".cuethread-store").is_file(),
                "model_folder":if root.join(".cuethread-store").is_file() {root.parent().and_then(Path::file_name).and_then(|s|s.to_str()).unwrap_or("사용자 지정")}else{"기본 위치"},
                "unique_bytes":unique_bytes,"tiers":tiers,"memory_saver":memory_saver,"trial":trial,"trial_reason":trial_reason,"profiles":list,"speaker_profile":scan["speaker"],"speaker":scan["speaker"]["installed"],
            "active":active,"previous":crate::inventory::selected_id(&state,"previous"),"recommended":recommended,"reason":reason,
            "partials":scan["partials"],
            "clear_bytes":scan["clear_bytes"],"clear_profiles":scan["clear_profiles"],"clear_keys":scan["clear_keys"],
            "clear_token":scan["clear_token"],"clear_reason":scan["clear_reason"],
            "model_folder_available":root.is_dir() && !root.is_symlink(),
            "free_bytes":scan["free_bytes"],"device":device.summary(),"device_overview":device.overview(),"job":job}),
        )
    }
}
/// Explicit local-only diagnostic and activation. Never fetch missing components.
fn command_context(mut args: Vec<String>) -> Result<Context> {
    use crate::recognition::{Language, RecognitionMode};
    let english = crate::eval_replay::target_arg(&mut args)?;
    let recognition = RecognitionMode::for_evaluation(&mut args, english)?;
    if !args.is_empty()
        || matches!(
            (recognition, english),
            (RecognitionMode::Ko, false) | (RecognitionMode::En, true)
        )
    {
        return Err(
            "Expected a translation route with --target en|ko and --recognition auto|en|ko.".into(),
        );
    }
    Ok(Context {
        target: if english { Language::En } else { Language::Ko },
        recognition,
        ..Context::default()
    })
}

pub fn check_installed(id: &str, activate: bool, args: Vec<String>) -> Result<Value> {
    let context = command_context(args)?;
    let action = if activate { "activate" } else { "benchmark" };
    let (tx, _) = mpsc::channel();
    let result = Task {
        context,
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
pub fn report(args: Vec<String>) -> Result<Value> {
    let (tx, _) = mpsc::channel();
    Task {
        context: command_context(args)?,
        events: &tx,
        signal: Arc::default(),
        id: "",
        removal_token: None,
    }
    .run(&models::model_root()?, "scan", None)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::catalog;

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
    fn a_removed_pair_loses_its_success_badge_but_keeps_evidence_of_risk() {
        let good = json!({"slow":false,"asr_ratio":0.3,"first_ms":1000,"final_ms":450});
        assert_eq!(applicable_sample(&good, true), &good);
        assert!(applicable_sample(&good, false).is_null());
        for sample in [
            json!({"failed":true}),
            json!({"content_warning":true}),
            json!({"slow":true}),
            json!({"slow":false, "asr_ratio":0.81}),
        ] {
            assert_eq!(applicable_sample(&sample, false), &sample);
        }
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
            context: Context::default(),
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
    fn bundled_sample_has_voice_and_fits_stream() {
        let data = benchmark::pcm(SAMPLE);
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
            context: Context::default(),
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
            context: Context::default(),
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
            context: Context::default(),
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
            assert!(!root.join("selection.json").exists());
            let history = History::load(root, Device::measure().hardware_key(), task.context);
            assert!(complete_sample(&history.sample(id)));
            assert!(!root.join("pending.json").exists());
        }
    }

    #[test]
    fn checks_never_rewrite_selection() {
        let (tx, _) = mpsc::channel();
        let task = Task {
            context: Context::default(),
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
            let selection = root.join("selection.json");
            let original = initial.to_string();
            fs::write(&selection, &original).unwrap();
            let mut state = initial.clone();
            let before = initial["active"]["id"].as_str().unwrap_or_default();
            for action in ["trial", "benchmark"] {
                assert!(
                    !task
                        .select_checked(root, action, &mut state, before, &Value::Null, false)
                        .unwrap()
                );
                assert_eq!(fs::read_to_string(&selection).unwrap(), original);
            }
        }
    }

    #[test]
    fn new_sample_warnings_require_a_separate_explicit_activation() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (events, _) = mpsc::channel();
        let task = Task {
            context: Context::default(),
            events: &events,
            id: "balanced",
            removal_token: None,
            signal: Arc::default(),
        };
        for warning in [
            json!({"content_warning":true}),
            json!({"first_ms":3600}),
            json!({"final_ms":1600}),
            json!({"asr_ratio":0.8}),
            json!({"slow":true}),
        ] {
            let mut sample = json!({"first_ms":1100,"final_ms":350,"slow":false,"asr_ratio":0.4,
            "needs_review":false,"content_warning":false});
            sample
                .as_object_mut()
                .unwrap()
                .extend(warning.as_object().unwrap().clone());
            let mut state = json!({"active":{"id":"light"},"previous":{"id":"accurate"}});
            let initial = state.clone();
            fs::write(root.join("selection.json"), initial.to_string()).unwrap();
            for action in ["install", "activate", "trial", "benchmark"] {
                assert!(
                    !task
                        .select_checked(root, action, &mut state, "light", &sample, false)
                        .unwrap()
                );
                assert_eq!(state, initial);
                assert_eq!(setup_selection(root).unwrap(), initial);
            }
            assert!(!reusable_sample("install", &sample));
            let cached = reusable_sample("activate", &sample);
            assert!(cached);
            assert!(
                task.select_checked(root, "activate", &mut state, "light", &sample, cached)
                    .unwrap()
            );
            assert_eq!(
                setup_selection(root).unwrap(),
                json!({"active":{"id":"balanced"},"previous":{"id":"light"}})
            );
        }
    }

    #[test]
    fn an_unverified_or_cancelled_activation_cannot_change_the_default() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (events, _) = mpsc::channel();
        let task = Task {
            context: Context::default(),
            events: &events,
            id: "balanced",
            removal_token: None,
            signal: Arc::default(),
        };
        let mut state = json!({"active":{"id":"light"},"previous":{"id":"accurate"}});
        let initial = state.clone();
        let mut sample = json!({"first_ms":1100,"final_ms":350,"slow":false,"asr_ratio":0.4,"needs_review":true});
        for action in ["activate", "install"] {
            assert!(
                !task
                    .select_checked(root, action, &mut state, "light", &sample, false)
                    .unwrap()
            );
            assert!(
                !task
                    .select_checked(root, action, &mut state, "light", &Value::Null, false)
                    .unwrap()
            );
        }
        sample["needs_review"] = false.into();
        task.signal.store(CANCEL, Ordering::Release);
        assert!(
            task.select_checked(root, "activate", &mut state, "light", &sample, false)
                .is_err()
        );
        assert_eq!(state, initial);
        assert!(!root.join("selection.json").exists());
        task.signal.store(0, Ordering::Release);
        assert!(
            task.select_checked(root, "activate", &mut state, "light", &sample, false)
                .unwrap()
        );
        assert_eq!(
            setup_selection(root).unwrap(),
            json!({"active":{"id":"balanced"},"previous":{"id":"light"}})
        );
    }

    #[test]
    fn clearing_performance_preserves_other_state_and_interrupted_downloads() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (events, _) = mpsc::channel();
        let task = Task {
            context: Context::default(),
            events: &events,
            id: "",
            removal_token: None,
            signal: Arc::default(),
        };
        let expected = json!({"active":{"id":"light"},"previous":{"id":"accurate"},"other":1});
        let pending = json!({"id":"efficient","action":"trial"});
        let mut legacy = expected.clone();
        legacy["hardware"] = "old".into();
        legacy["measurements"] = json!({"light":{"slow":false}});
        fs::write(root.join("selection.json"), legacy.to_string()).unwrap();
        fs::write(root.join("pending.json"), pending.to_string()).unwrap();
        fs::write(root.join("performance.json"), "corrupted").unwrap();
        let bad = Task {
            id: "light",
            ..task
        };
        assert!(bad.run(root, "clear_performance", None).is_err());
        assert!(root.join("performance.json").exists());
        let task = Task { id: "", ..bad };
        for _ in 0..2 {
            let scan = task.run(root, "clear_performance", None).unwrap();
            assert_eq!(scan["usage_history"], false);
            assert_eq!(scan["job"]["stage"], "paused");
            assert_eq!(scan["job"]["action"], "trial");
            assert_eq!(setup_selection(root).unwrap(), expected);
            assert_eq!(read_json(&root.join("pending.json")), pending);
            assert!(!root.join("performance.json").exists());
        }
    }

    #[test]
    fn report_and_benchmark_share_unambiguous_route_options() {
        use crate::recognition::{Language, RecognitionMode};
        let options = |target: &str, mode: &str| {
            command_context(vec![
                "--target".into(),
                target.into(),
                "--recognition".into(),
                mode.into(),
            ])
        };
        assert_eq!(options("en", "auto").unwrap().target, Language::En);
        assert_eq!(
            options("ko", "en").unwrap().recognition,
            RecognitionMode::En
        );
        for (target, mode) in [("ko", "ko"), ("en", "en"), ("de", "en"), ("ko", "xx")] {
            assert!(options(target, mode).is_err());
        }
        assert!(command_context(vec!["--ignored".into()]).is_err());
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
            context: Context::default(),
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
                context: Context::default(),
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
            context: Context::default(),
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
            context: Context::default(),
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
        let job = &task.run(&root, "scan", None).unwrap()["job"];
        assert_eq!(job["stage"], "paused");
        assert_eq!(job["action"], "install");
        models::atomic_write(
            &root.join("pending.json"),
            br#"{"id":"light","action":"download"}"#,
        )
        .unwrap();
        let job = &task.run(&root, "scan", None).unwrap()["job"];
        assert_eq!(job["stage"], "paused");
        assert_eq!(job["action"], "download");
        task.script(&root, "cancel").unwrap();
        assert!(!partial.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
