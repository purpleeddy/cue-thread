//! One background operation at a time. Only explicit transfers can use the network.
//! The old active.json remains readable by CueThread 0.1.x.
use crate::{
    Event,
    device::{Device, complete_sample, content_warning},
    inventory::{activation_record, active_id, read_json, store},
    models::{self, Models},
};
use cue_model_store::read_selection as setup_selection;
use serde::Deserialize;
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
use benchmark::Failure;
pub(crate) mod location;
pub(crate) mod performance;
use performance::{Context, History};
mod pending;
mod speaker;
pub(crate) use speaker::labels_enabled;
mod transfer;

const SAMPLE: &[u8] = include_bytes!("../support/sample.pcm");
// Higher priority requests replace pending ones, including during shutdown.
const YIELD: u64 = 1;
const PAUSE: u64 = 2;
const CANCEL: u64 = 3;
type Result<T> = std::result::Result<T, String>;

#[must_use]
pub(crate) struct OperationLock(fs::File);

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

// Only use after hardware binding, pin/revision validation and file verification.
// A manual retest and a new installation always run the full sample.
fn reusable_sample(action: &str, stats: &Value) -> bool {
    action == "activate" && stats["expired"] != true && complete_sample(stats)
}

// Recheck in the worker. A resumed install or an expired measurement may
// reach us after the UI decided which action was appropriate.
fn requires_review(action: &str, cached: bool, scan: &Value, id: &str) -> bool {
    matches!(action, "install" | "activate")
        && !cached
        && scan["profiles"]
            .as_array()
            .and_then(|profiles| profiles.iter().find(|p| p["id"] == id))
            .is_none_or(crate::catalog::requires_activation)
}

// A previous speed check allows reuse. Accepting its warning is a separate
// decision tied to exactly the files, input context and result shown in the UI.
fn warning_token(
    context: Context,
    id: &str,
    revision: &str,
    stats: &Value,
    usage: Option<&str>,
) -> Option<String> {
    use sha2::{Digest, Sha256};
    if !reusable_sample("activate", stats)
        || (stats["content_warning"] != true && !Device::limited_sample(stats) && usage.is_none())
    {
        return None;
    }
    let key = json!(["activate", context, id, revision, stats, usage]);
    Some(format!("{:x}", Sha256::digest(key.to_string().as_bytes())))
}

fn tested_before(history: &History, action: &str, id: &str, sample: &Value) -> bool {
    action == "benchmark" && Device::verified_sample(sample, history.evidence(id, sample).0)
}

// Only an exception to the initial RAM requirement needs an extra scan.
// Use the files under the operation lock, even when setup was opened earlier.
fn has_test_memory(
    device: &Device,
    history: &History,
    action: &str,
    id: &str,
    scan: impl FnOnce() -> Result<Value>,
) -> Result<bool> {
    if id == "speaker"
        || !matches!(action, "install" | "trial" | "activate" | "benchmark")
        || !device.test_memory(id, false).1
    {
        return Ok(true);
    }
    if matches!(action, "activate" | "benchmark") {
        let sample = history.installed_sample(id, &scan()?["paths"][id]);
        if reusable_sample(action, &sample)
            || (tested_before(history, action, id, &sample) && !device.test_memory(id, true).1)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

const SAMPLE_FIELDS: &[&str] = &[
    "slow",
    "limited",
    "failed",
    "failure_stage",
    "failure_code",
    "needs_review",
    "content_warning",
    "content_issue",
    "expired",
    "asr_ratio",
    "final_ms",
    "final_request_ms",
    "final_asr_ms",
    "peak_final_asr_ms",
    "source_ms",
    "first_ms",
    "request_ms",
];

pub(crate) fn clear_advice(profile: &mut serde_json::Map<String, Value>) {
    for &key in SAMPLE_FIELDS.iter().chain(
        [
            "evidence",
            "usage_warning",
            "warning_token",
            "related_warning",
            "reason",
            "sample_scope",
            "load_warning",
            "test_deferred",
            "manual_test",
            "memory_bytes",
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

// Cached activation can change just the saved pair, even when both defaults
// use the same recognizer. Ignore unrelated legacy measurements.
fn selection_identity(state: &Value) -> Value {
    json!([state["active"], state["previous"]])
}

#[derive(Default)]
pub struct Manager {
    task: Option<thread::JoinHandle<()>>,
    signal: Arc<AtomicU64>,
    pub busy: bool,
    current: String,
    transfer: transfer::State,
    pub context: Context,
    checks: Value,
    preference: (String, String),
    pub pending: Option<performance::Observation>,
}
impl Manager {
    pub fn take_checks(&mut self, details: &mut Value) {
        self.checks = details
            .as_object_mut()
            .and_then(|v| v.remove("checks"))
            .unwrap_or_default();
    }

    fn check_history(&self, root: &Path) -> Result<()> {
        if self.checks["history"] != History::current_stamp(root) {
            return Err(
                "성능 기록이 바뀌었습니다. 모델 설정에서 검사 결과를 다시 확인하세요.".into(),
            );
        }
        Ok(())
    }

    // Starting a session is read-only, including in the Chrome companion.
    // Explicit evaluation paths do not use a selection from the model store.
    pub fn check_start(&self, chooser: &crate::chooser::Chooser) -> Result<()> {
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        if chooser.live_selected {
            return Ok(());
        }
        let Some(active) = self.checks["active"].as_str() else {
            return Ok(());
        };
        self.check_local_profile(
            &models::model_root()?,
            crate::catalog::catalog()?,
            chooser.local_profile().unwrap_or(active),
        )
    }

    pub fn guard_local_change(&self, id: Option<&str>) -> Result<Option<OperationLock>> {
        let Some(id) = id else {
            return Ok(None);
        };
        self.guard_local_profile(&models::model_root()?, crate::catalog::catalog()?, id)
    }

    fn guard_local_profile(
        &self,
        root: &Path,
        catalog: &Value,
        id: &str,
    ) -> Result<Option<OperationLock>> {
        let lock = self.selection_lock(root)?;
        self.check_local_profile(root, catalog, id)?;
        Ok(lock)
    }

    fn check_local_profile(&self, root: &Path, catalog: &Value, id: &str) -> Result<()> {
        self.check_history(root)?;
        if self.checks["selection"] != selection_identity(&setup_selection(root)?) {
            return Err("현재 모델이 변경되었습니다. 다시 확인하세요.".into());
        }
        let active = self.checks["active"]
            .as_str()
            .ok_or("모델 선택 정보를 확인할 수 없습니다.")?;
        if id != active
            && crate::catalog::profile(id).is_none_or(crate::catalog::requires_activation)
        {
            return Err("검사 결과를 확인한 뒤 다시 선택하세요.".into());
        }
        let changed = |profile: &str| {
            cue_model_store::installed_revision(root, catalog, profile)
                .is_none_or(|rev| self.checks["files"][profile] != rev)
        };
        if changed(active) || (id != active && changed(id)) {
            return Err("모델 파일이 변경되었습니다. 다시 확인하세요.".into());
        }
        Ok(())
    }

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
    pub fn track_progress(&mut self, job: &Value) {
        if self.busy && job["id"] == "speaker" && self.current != "speaker" {
            self.current = "speaker".into();
        }
    }
    pub fn interrupt(&self, id: &str, cancel: bool) {
        if self.busy && self.current == id {
            self.signal
                .fetch_max(if cancel { CANCEL } else { PAUSE }, Ordering::Release);
        }
    }
    pub fn shutdown(&mut self) {
        // A pending user cancellation takes priority over pausing on exit.
        self.signal.fetch_max(PAUSE, Ordering::Release);
        if let Some(t) = self.task.take() {
            let _ = t.join();
        }
    }
    pub fn launch(
        &mut self,
        action: &'static str,
        id: String,
        confirmation: Option<String>,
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
                confirmation: confirmation.as_deref(),
            };

            let mut ready = (false, false);
            let moved = (action == "move").then(|| location::change(&id, &task.signal, context));
            models.refresh_root();
            let probe = Probe {
                runtime: Some((&mut models, &mut ready)),
                preference: (&preference.0, &preference.1),
            };
            // Restoring from a disconnected drive can fail before the old
            // inventory is readable. Preserve the reason the restore failed.
            let root = models::model_root().map_err(|message| match &moved {
                Some(Err(error)) => error.clone(),
                _ => message,
            });
            let result = root.and_then(|root| {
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
struct Probe<'a> {
    runtime: Option<(&'a mut Models, &'a mut (bool, bool))>,
    preference: (&'a str, &'a str),
}

#[derive(Clone)]
struct Task<'a> {
    context: Context,
    signal: Arc<AtomicU64>,
    events: &'a Sender<Event>,
    id: &'a str,
    confirmation: Option<&'a str>,
}
impl Task<'_> {
    fn failure_job(&self, action: &str, failure: Failure) -> Value {
        let mut job =
            json!({"id":self.id,"action":action,"stage":"error","message":failure.message()});
        failure.annotate(&mut job);
        job
    }

    fn deferred_job(&self, action: &str, issue: Failure) -> Value {
        let mut job = self.failure_job(action, issue);
        job["stage"] = "ready".into();
        job["test_deferred"] = true.into();
        job
    }

    fn progress(&self, mut job: Value) {
        job["id"] = if matches!(
            job["action"].as_str(),
            Some("clear" | "clear_partials" | "remove_components")
        ) {
            json!("")
        } else {
            json!(self.id)
        };
        let _ = self.events.send(Event::InstallUpdate(job));
    }
    fn script(&self, root: &Path, action: &str) -> Result<Value> {
        // File verification is one stage of both operations. Keep the original
        // action in progress events so a reopened dialog can resume the test.
        let command = match action {
            "activate" | "benchmark" => "verify",
            other => other,
        };
        store::run_with_token(
            root,
            command,
            self.id,
            self.confirmation
                .filter(|_| matches!(action, "remove" | "remove_current" | "remove_components")),
            || self.signal.load(Ordering::Acquire) != 0,
            |mut job| {
                job["action"] = json!(action);
                self.progress(job)
            },
        )
    }

    fn accepts_warning(&self, token: Option<&str>, cached: bool) -> bool {
        cached && token.is_some() && self.confirmation == token
    }

    fn select_checked(
        &self,
        root: &Path,
        action: &str,
        state: &mut Value,
        scan: &Value,
        stats: &Value,
        confirmed: bool,
    ) -> Result<bool> {
        let warning = stats["content_warning"] == true || Device::limited_sample(stats);
        let select = complete_sample(stats)
            && matches!(action, "activate" | "install")
            // A fresh warning must be visible before the user can accept it.
            && (!warning || (action == "activate" && confirmed));
        let was_previous = state["previous"]["id"] == self.id;
        if select {
            if self.signal.load(Ordering::Acquire) != 0 {
                return Err("작업 중단".into());
            }
            let before = active_id(scan, state);
            let entry = |id: &str| {
                let revision = scan["paths"][id]["revision"]
                    .as_str()
                    .ok_or(models::FILES_UNAVAILABLE)?;
                activation_record(id, revision)
            };
            let active = entry(self.id)?;
            if before != self.id && !before.is_empty() {
                state["previous"] = entry(before)?;
            } else if was_previous {
                state["previous"] = Value::Null;
            }
            state["active"] = active;
            // Drop obsolete timings from older app versions only on a selection write.
            if let Some(fields) = state.as_object_mut() {
                fields.remove("first_install");
                fields.remove("hardware");
                fields.remove("measurements");
            }
            models::atomic_write(&root.join("selection.json"), state.to_string().as_bytes())?;
        }
        // Even reselecting the same preset replaces selection.json, which
        // invalidates the file identity in the removal preview.
        Ok(select)
    }

    fn execute(
        &self,
        root: &Path,
        action: &str,
        state: &mut Value,
        history: &mut History,
        resume_test: bool,
        measure: fn() -> Device,
    ) -> Result<(Value, Value)> {
        let command = match action {
            "install" if resume_test => "verify",
            "speaker_on" | "speaker_off" => "scan",
            other => other,
        };
        let mut scan = if self.id == "speaker" && matches!(action, "install" | "verify") {
            self.check_speaker(root, command)?
        } else {
            self.script(root, command)?
        };
        let mut job = json!({"id":self.id,"stage":"ready","message":"파일 검증이 완료되었습니다."});
        match action {
            "remove_components" => {
                job = json!({"stage":"done","action":action,"removed":self.id.split(',').collect::<Vec<_>>()});
            }
            "remove" | "remove_current" | "clear" | "clear_partials" | "cancel" => {
                job = json!({"stage":"idle"});
            }
            "download" => {
                job["message"] = json!("모델 다운로드와 파일 확인을 마쳤습니다.");
            }
            "scan" | "speaker_on" | "speaker_off" => {
                if action != "scan" {
                    speaker::set_enabled(root, &scan, action == "speaker_on")?;
                }
                job = pending::job(root);
            }
            "install" | "verify" if self.id == "speaker" => {
                job["message"] = json!("화자 구분 준비를 마쳤습니다.");
            }
            "install" | "activate" | "benchmark" | "trial" => {
                let paths = &scan["paths"][self.id];
                let files = paths["revision"]
                    .as_str()
                    .ok_or(models::FILES_UNAVAILABLE)?;
                let previous = history.installed_sample(self.id, paths);
                let cached = reusable_sample(action, &previous);
                // A transfer may have outlived the free-memory reading. Leave
                // verified files in place and keep pressure out of the history.
                if !cached {
                    let device = measure();
                    let tested = tested_before(history, action, self.id, &previous);
                    if !device.can_test_now(
                        self.id,
                        tested,
                        resume_test || matches!(action, "trial" | "benchmark"),
                    ) {
                        let issue =
                            Failure::deferred(&device, device.test_memory(self.id, tested).0);
                        return Ok((scan, self.deferred_job(action, issue)));
                    }
                }
                let result = Models::for_candidate(root, paths, &self.signal)
                    .map_err(|e| Failure::startup(&e))
                    .and_then(|mut models| {
                        if cached {
                            return match Failure::runtime(&models.runtime_status()) {
                                Some(issue) => Err(issue),
                                None => Ok(None),
                            };
                        }
                        self.progress(json!({"stage":"testing","action":action,"message":"내장 음성으로 실제 번역 속도를 확인하고 있습니다."}));
                        benchmark::run(&mut models, history.context).map(Some)
                    });
                let failure = result.as_ref().err().copied();
                let deferred = failure.and_then(|issue| issue.defer_timeout(measure));
                let interrupted = self.signal.load(Ordering::Acquire) != 0;
                // Do not replace an earlier measurement or change the selection
                // when load rose during the check. Cancellation still wins.
                if !interrupted && let Some(issue) = deferred {
                    return Ok((scan, self.deferred_job(action, issue)));
                }
                let mut stats = match result.transpose() {
                    Some(check) => history.checked(root, self.id, files, check, interrupted)?,
                    None if interrupted => return Err("작업 중단".into()),
                    None => previous,
                };
                if let Some(issue) = failure {
                    let mut job = self.failure_job(action, issue);
                    job["measurement"] = stats;
                    return Ok((self.script(root, "scan")?, job));
                }
                if action == "activate" {
                    job["action"] = json!(action);
                    job["reused_measurement"] = json!(cached);
                }
                let usage = history.evidence(self.id, &stats).1;
                let token = warning_token(history.context, self.id, files, &stats, usage);
                let confirmed = self.accepts_warning(token.as_deref(), cached);
                if let Some(issue) = usage {
                    stats["usage_warning"] = issue.into();
                    stats["limited"] = true.into();
                }
                if token.is_some() && !confirmed && matches!(action, "activate" | "install") {
                    job["confirmation_required"] = true.into();
                }
                let limited = stats["limited"] == true;
                // A repair may have pinned the previous effective selection
                // before making a shared component visible.
                *state = setup_selection(root)?;
                let before = scan["active"].as_str().unwrap_or_default().to_owned();
                let review = requires_review(action, cached, &scan, self.id);
                let changed = !review
                    && self.select_checked(root, action, state, &scan, &stats, confirmed)?;
                if action == "activate" {
                    job["activated"] = changed.into();
                }
                if changed {
                    // Refresh removal previews with the new active and previous profiles.
                    scan = self.script(root, "scan")?;
                }
                let note = if stats["needs_review"] == true {
                    "샘플 번역을 확인하지 못했습니다. 다시 검사해 주세요."
                } else if stats["content_warning"] == true {
                    content_warning(&stats)
                } else if matches!(action, "install" | "activate")
                    && limited
                    && !before.is_empty()
                    && before != self.id
                {
                    "자막이 밀릴 수 있어 기존 구성을 유지했습니다."
                } else if limited {
                    "자막이 밀릴 수 있습니다. 다른 앱을 닫거나 가벼운 구성을 비교하세요."
                } else if review {
                    "검사 결과를 확인한 뒤 다시 선택하세요."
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
                    job["message"] = if job["confirmation_required"] == true {
                        "검사 결과를 확인한 뒤 다시 선택하세요.".into()
                    } else {
                        "".into()
                    };
                }
                job["measurement"] = stats;
            }
            _ => {}
        }
        Ok((scan, job))
    }

    fn perform(
        &self,
        root: &Path,
        action: &str,
        state: &mut Value,
        history: &mut History,
        include_speaker: bool,
        measure: fn() -> Device,
    ) -> Result<(Value, Value)> {
        // Resuming a transfer never grants permission to bypass automatic test checks.
        let resume_test = action == "resume_test";
        let action = if resume_test { "install" } else { action };
        let transfer = matches!(action, "install" | "download" | "trial");
        let reservation = transfer
            .then(|| pending::Reservation::claim(root, self.id, action, include_speaker))
            .transpose()?;
        if action == "cancel" {
            pending::check_cancel(root, self.id, false)?;
        }
        let result = self.execute(root, action, state, history, resume_test, measure);
        if let Some(reservation) = &reservation {
            reservation.check(&result)?;
        }
        let (scan, mut job) = match (result, self.signal.load(Ordering::Acquire)) {
            (Ok(done), _) => done,
            (Err(_), CANCEL) if transfer => (self.script(root, "cancel")?, json!({"stage":"idle"})),
            (Err(_), PAUSE) if transfer => (
                self.script(root, "scan")?,
                json!({"id":self.id,"stage":"paused","message":"다운로드를 일시 정지했습니다."}),
            ),
            (Err(e), _) if action != "scan" => {
                let mut job = json!({"stage":"error","id":self.id,"message":e,"action":action});
                if matches!(action, "verify" | "activate" | "benchmark") && e == store::TIMEOUT {
                    job = self.failure_job(action, Failure::VERIFY_TIMEOUT);
                } else if matches!(
                    action,
                    "install" | "trial" | "download" | "verify" | "activate" | "benchmark"
                ) && let Some(failure) = Failure::verification(&e)
                {
                    failure.annotate(&mut job);
                }
                (self.script(root, "scan")?, job)
            }
            (Err(e), _) => return Err(e),
        };
        if self.id == "speaker" && matches!(action, "install" | "cancel") {
            speaker::discard_unpublished(root, &scan);
        }
        if action != "scan" {
            // Report the durable selection even when the worker was cancelled
            // after publishing a repair or a selection write failed.
            *state = setup_selection(root)?;
        }
        if matches!(action, "clear" | "clear_partials" | "remove_components") {
            job["id"] = json!("");
        }
        if transfer || matches!(action, "clear" | "clear_partials" | "benchmark") {
            job["action"] = json!(action);
        }
        // A completed pair still has an explicitly requested speaker step.
        // Retain that consent across rescans and restarts until resume or cancel.
        if include_speaker && job["test_deferred"] == true {
            job["stage"] = "paused".into();
            job["include_speaker"] = true.into();
        }
        if include_speaker
            && scan["selection_error"].is_null()
            && speaker::ready(&job)
            && let Some(reservation) = reservation
        {
            if let Err(message) = reservation.handoff_speaker(self.id) {
                job["speaker_error"] = message.into();
            }
        } else if (transfer && job["stage"] != "paused")
            || (action == "activate" && job["activated"] == true)
            || (matches!(action, "cancel" | "remove" | "remove_current") && job["stage"] != "error")
        {
            pending::release(root, self.id)?;
        }
        Ok((scan, job))
    }

    fn run(&self, root: &Path, action: &str, probe: Option<Probe<'_>>) -> Result<Value> {
        self.run_with(root, action, probe, Device::measure)
    }

    fn run_with(
        &self,
        root: &Path,
        action: &str,
        probe: Option<Probe<'_>>,
        measure: fn() -> Device,
    ) -> Result<Value> {
        let requested = action == "install_with_speaker";
        let action = if requested { "install" } else { action };
        // Bind the intent observed in this window to the operation under
        // lock. Another window may have replaced the same ID's pending file.
        let resume_test = action == "resume_test";
        let resume = match action {
            "resume" | "resume_test" => Some("install"),
            "resume_trial" => Some("trial"),
            "resume_download" => Some("download"),
            _ => None,
        };
        let dismiss = action == "dismiss_pending"
            && self.id.is_empty()
            && self
                .confirmation
                .is_some_and(crate::catalog::is_confirmation_token);
        let clear_history = action == "clear_performance" && self.id.is_empty();
        let setting = matches!(action, "speaker_on" | "speaker_off") && self.id.is_empty();
        if !clear_history
            && !dismiss
            && !setting
            && action != "scan"
            && !crate::catalog::allows(resume.unwrap_or(action), self.id)
        {
            return Err("등록되지 않은 모델입니다.".into());
        }
        let _operation = match (action != "scan").then(|| lock_operation(root)).transpose() {
            Ok(lock) => lock,
            Err(message) if action == "remove_components" => {
                // No write was attempted. Probe the other window's current
                // inventory so the error cannot disable a working pair.
                let mut details = self.run_with(root, "scan", probe, measure)?;
                details["job"] = json!({"stage":"error","action":action,"id":"","message":message});
                return Ok(details);
            }
            Err(message) => return Err(message),
        };
        // A damaged file must not hide installed models or silently activate a
        // legacy pair. Use a read-only view until selection metadata is fixed.
        let (mut state, selection_error) = match setup_selection(root) {
            Ok(state) => (state, None),
            Err(e) if action == "scan" => (json!({"active":false}), Some(e)),
            Err(e) => return Err(e),
        };
        let device = measure();
        let mut history = History::load(root, device.hardware_key(), self.context);
        let action = if dismiss {
            // The worker must still agree on the catalog in which this ID is unknown.
            self.script(root, "scan")?;
            pending::dismiss(root, self.confirmation.unwrap())?;
            "scan"
        } else if clear_history {
            "scan"
        } else {
            action
        };
        let pending = root.join("pending.json");
        let mut resume_speaker = false;
        let action = if let Some(intent) = resume {
            // Another window may have cancelled or replaced the transfer while
            // this window was live. Refresh the pair without starting a new job.
            let Ok(with_speaker) = pending::resume(root, self.id, intent) else {
                return self.run_with(root, "scan", probe, measure);
            };
            resume_speaker = with_speaker;
            // Approval may have expired since the last scan. Keep the record
            // and its normal cancellation path without dispatching a transfer.
            let catalog = crate::catalog::catalog()?;
            if !cue_model_store::can_fetch(catalog, self.id)
                || resume_test
                    && (!resume_speaker
                        || cue_model_store::installed_revision(root, catalog, self.id).is_none())
            {
                return self.run_with(root, "scan", probe, measure);
            }
            intent
        } else {
            action
        };
        let can_start = has_test_memory(&device, &history, action, self.id, || {
            self.script(root, "scan")
        })?;
        let include_speaker = can_start
            && action == "install"
            && self.id != "speaker"
            && (requested && !pending.exists() || resume_speaker)
            && speaker::eligible(
                root,
                &self.script(root, "scan")?,
                &state,
                resume_speaker.then_some(self.id),
            );
        if can_start && resume_speaker && !include_speaker {
            // Another selection or a changed speaker preference invalidates
            // this first-install intent. Leave cancellation available.
            return self.run_with(root, "scan", probe, measure);
        }
        let (mut scan, mut job) = if can_start {
            self.perform(
                root,
                if resume_test { "resume_test" } else { action },
                &mut state,
                &mut history,
                include_speaker,
                measure,
            )?
        } else {
            (
                self.script(root, "scan")?,
                self.failure_job(action, Failure::BLOCKED),
            )
        };
        // The worker can encounter a read failure after our initial check.
        let selection_error =
            selection_error.or_else(|| scan["selection_error"].as_str().map(str::to_owned));
        if let Some(message) = &selection_error {
            job = json!({"stage":"error", "message":message});
        }
        // A scan must confirm the worker's catalog before we change either file.
        if clear_history {
            history.clear(root)?;
            if let Some(fields) = state.as_object_mut()
                && (fields.remove("measurements").is_some() | fields.remove("hardware").is_some())
            {
                models::atomic_write(&root.join("selection.json"), state.to_string().as_bytes())?;
                // Rewriting a legacy selection invalidates removal previews.
                scan = self.script(root, "scan")?;
            }
        }
        if include_speaker {
            self.add_speaker(root, &mut state, &mut history, &mut scan, &mut job);
        }
        let speaker_offer = !pending.exists() && speaker::eligible(root, &scan, &state, None);
        history.context.speaker = speaker::annotate(root, &mut scan["speaker"]);
        // The model worker resolved the selection and removal revision
        // together. A second window can change selection during a scan.
        let active = scan["active"].as_str().ok_or("모델 목록 오류")?;
        // Installation or benchmarking can take minutes. Refresh transient load.
        let device = if action == "scan" { device } else { measure() };
        let mut list = scan["profiles"].as_array().ok_or("모델 목록 오류")?.clone();
        for p in &mut list {
            let id = p["id"].as_str().unwrap_or_default();
            let measured = &history.installed_sample(id, &scan["paths"][id]);
            let (evidence, warning) = history.evidence(id, measured);
            let token = scan["paths"][id]["revision"]
                .as_str()
                .and_then(|files| warning_token(history.context, id, files, measured, warning));
            let description = p["detail"].as_str().ok_or("모델 목록 오류")?;
            let detail = if let Some(ms) = measured["final_ms"]
                .as_u64()
                .filter(|_| measured["expired"] != true)
            {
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
            crate::catalog::annotate(crate::catalog::catalog()?, p).ok_or("모델 구성 오류")?;
            p["evidence"] = if p["installed"] != true && measured.is_null() {
                "estimated"
            } else {
                evidence
            }
            .into();
            p["usage_warning"] = warning.into();
            if let Some(token) = token {
                p["warning_token"] = token.into();
            }
            p["reason"] = json!(detail);
            for &key in SAMPLE_FIELDS {
                if let Some(value) = measured.get(key) {
                    p[key] = value.clone();
                }
            }
            p["sample_scope"] = measured["scope"].clone();
            device.assess_profile(p);
            if p["failed"] == true {
                if p["expired"] != true
                    && p["suitability"] == "unknown"
                    && let Ok(issue) = Failure::deserialize(measured)
                {
                    p["suitability_reason"] = issue.message().into();
                }
            } else if p["test_blocked"] == true {
                Failure::BLOCKED.annotate(p);
            } else if p["test_deferred"] == true {
                Failure::deferred(&device, p["memory_bytes"].as_u64()).annotate(p);
            }
        }
        let mut stored = std::collections::HashSet::new();
        let mut unique_bytes = 0;
        for p in &mut list {
            for (field, size, installed) in [
                ("qwen", "asr_bytes", "asr_installed"),
                ("hy", "mt_bytes", "mt_installed"),
            ] {
                let key = p[field].as_str().ok_or("모델 구성 오류")?;
                let bytes = p[size].as_u64().ok_or("모델 크기 오류")?;
                if p[installed] == true && stored.insert(key.to_owned()) {
                    unique_bytes += bytes;
                }
            }
        }
        Device::annotate_related_profiles(&mut list);
        // A trial must not revive a damaged selection. A separate download
        // pins the effective fallback before replacing any shared files.
        let stale_selection = scan["stale_selection"] == true;
        if job["stage"] == "paused" && job["action"] != "orphan" {
            let item = if job["id"] == "speaker" {
                Some(&scan["speaker"])
            } else {
                list.iter().find(|p| p["id"] == job["id"])
            };
            if let Some(p) = item {
                if (stale_selection && job["action"] == "trial")
                    || p["available"] == false
                    || (job["include_speaker"] == true
                        && !speaker::eligible(root, &scan, &state, job["id"].as_str()))
                    || !cue_model_store::can_fetch(
                        crate::catalog::catalog()?,
                        job["id"].as_str().unwrap_or_default(),
                    )
                {
                    job["resume_blocked"] = true.into();
                    job["message"] = pending::UNAVAILABLE.into();
                }
                if job["include_speaker"] == true
                    && job["resume_blocked"] != true
                    && p["installed"] == true
                {
                    job["awaiting_test"] = true.into();
                    job["message"] =
                        "모델 파일을 확인했습니다. 성능 검사 후 화자 구분을 설치합니다.".into();
                }
                let done = p["partial_bytes"].as_u64().unwrap_or_default();
                job["received"] = json!(done);
                job["total"] = json!(done + p["download_bytes"].as_u64().unwrap_or_default());
            } else {
                job = pending::job(root);
            }
        }
        let free = scan["free_bytes"].as_u64().unwrap_or_default();
        let preference = probe.as_ref().map(|p| p.preference).unwrap_or_default();
        let current = crate::chooser::effective_profile(&list, active, preference).to_owned();
        let (mut recommended, mut reason) = device.system_recommendation(&list, &current);
        let inventory_error = job["stage"] == "error" && job["id"].is_null();
        let mut allow_comparison = !stale_selection && !inventory_error;
        let checks = if probe.is_some() && selection_error.is_none() {
            local_checks(&scan, &state, history.stamp)
        } else {
            Value::Null
        };
        if let Some((models, ready)) = probe.and_then(|p| p.runtime) {
            let status = models.probe_inventory(&scan["paths"][active]);
            *ready = status.as_ref().copied().unwrap_or_default();
            if !active.is_empty()
                && let Some(issue) = Failure::runtime(&status)
            {
                recommended.clear();
                allow_comparison = false;
                reason = issue.into();
                // An actual failed launch supersedes an earlier successful sample.
                if let Some(p) = list.iter_mut().find(|p| p["id"] == active) {
                    issue.annotate(p);
                    p["suitability"] = json!("unsupported");
                    p["suitability_reason"] = json!(reason);
                    p["load_warning"] = Value::Null;
                }
            }
        }
        let defaults = device.comparison_defaults(&list);
        let (comparison, memory_saver) = if allow_comparison {
            (
                device.comparison(&list, &current, &recommended, free),
                device.memory_saver(&list, &defaults),
            )
        } else {
            (Default::default(), "")
        };
        let tiers = Device::comparison_tiers(defaults.iter().copied(), &recommended, &current);
        let mut result = json!({"context":history.context, "assessed":current, "usage_history": history.has_records() || state["measurements"].as_object().is_some_and(|m| !m.is_empty()),
                "speaker_enabled":history.context.speaker, "speaker_offer":speaker_offer, "speaker_default":device.speaker_default(),
                "custom_folder":root.join(".cuethread-store").is_file(),
                "model_folder":if root.join(".cuethread-store").is_file() {root.parent().and_then(Path::file_name).and_then(|s|s.to_str()).unwrap_or("사용자 지정")}else{"기본 위치"},
                "unique_bytes":unique_bytes,"comparison_defaults":defaults,"tiers":tiers,"memory_saver":memory_saver,
                "trial":comparison.trial,"trial_reason":comparison.trial_reason,"alternative":comparison.alternative,
                "component_info":crate::catalog::component_info()?, "can_refresh_catalog":crate::catalog::approved::enabled(),
            "profiles":list,"speaker_profile":scan["speaker"],"speaker":scan["speaker"]["installed"],
            "active":active,"previous":scan["previous"],"stale_selection":stale_selection,
            "recommended":recommended,"reason":reason,
            "resource_warning":device.current_warning(),"available_memory":device.available_memory(),
            "partials":scan["partials"],
            "component_removal":scan["component_removal"],
            "clear_bytes":scan["clear_bytes"],"clear_profiles":scan["clear_profiles"],"clear_keys":scan["clear_keys"],
            "clear_token":scan["clear_token"],"clear_reason":scan["clear_reason"],
            "model_folder_available":root.is_dir() && !root.is_symlink(),
            "free_bytes":scan["free_bytes"],"device":device.summary(),"device_overview":device.overview(),"job":job});
        // Report what the OS exposes to the process, including inside a VM.
        // Engine builds vary, so these flags are advisory only.
        #[cfg(target_arch = "x86_64")]
        {
            result["x64"] = json!({
                "avx": std::is_x86_feature_detected!("avx"),
                "avx2": std::is_x86_feature_detected!("avx2"),
                "f16c": std::is_x86_feature_detected!("f16c"),
                "fma": std::is_x86_feature_detected!("fma"),
                "bmi2": std::is_x86_feature_detected!("bmi2"),
                "sse42": std::is_x86_feature_detected!("sse4.2"),
            });
        }
        if selection_error.is_some() {
            result["selection_unreadable"] = true.into();
        }
        if checks["files"].is_object() {
            result["checks"] = checks;
        }
        Ok(result)
    }
}

fn local_checks(scan: &Value, state: &Value, history: u64) -> Value {
    // Scans run without the operation lock. Never bind the chooser's base to
    // a different selection read before another window's activation.
    let active = active_id(scan, state);
    if active.is_empty() || scan["active"] != active {
        return Value::Null;
    }
    let mut checks =
        json!({"history":history, "active":active, "selection":selection_identity(state)});
    if let Some(paths) = scan["paths"].as_object() {
        for (id, path) in paths {
            if let Some(revision) = path.get("revision") {
                checks["files"][id] = revision.clone();
            }
        }
    }
    checks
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
        confirmation: None,
    }
    .run(&models::model_root()?, action, None)?;
    command_result(result, activate.then_some(id))
}

fn command_result(mut result: Value, activate: Option<&str>) -> Result<Value> {
    let job = result["job"].take();
    if job["stage"] != "ready"
        || job["test_deferred"] == true
        || activate.is_some_and(|id| job["activated"] != true || result["active"] != id)
    {
        return Err(job["message"]
            .as_str()
            .filter(|message| !message.is_empty())
            .unwrap_or("Model validation failed.")
            .into());
    }
    Ok(job)
}
// Only the usage report can describe two inputs. The built-in sample has one.
fn report_context(mut args: Vec<String>) -> Result<Context> {
    let Some(index) = args.iter().position(|arg| arg == "--inputs") else {
        return command_context(args);
    };
    let inputs = match (index % 2, args.get(index + 1).map(String::as_str)) {
        (0, Some("1")) => 1,
        (0, Some("2")) => 2,
        _ => return Err("Expected --inputs 1 or 2.".into()),
    };
    args.drain(index..index + 2);
    Ok(Context {
        inputs,
        ..command_context(args)?
    })
}

// Reports and tab translation both use the saved pair and the requested
// language route, without starting a transfer or saving a new preference.
pub(crate) fn read_only_inventory(context: Context) -> Result<(crate::chooser::Chooser, Value)> {
    // Never apply the user's quick pick to an isolated test store.
    let directory = std::env::var_os("CUETHREAD_MODEL_HOME")
        .is_none()
        .then(crate::storage::data_dir)
        .flatten();
    let chooser = crate::chooser::Chooser::read_only(directory);
    let (tx, _) = mpsc::channel();
    let report = Task {
        context,
        events: &tx,
        signal: Arc::default(),
        id: "",
        confirmation: None,
    }
    .run(
        &models::model_root()?,
        "scan",
        Some(Probe {
            runtime: None,
            preference: chooser.preferred_pair(),
        }),
    )?;
    Ok((chooser, report))
}

pub fn report(args: Vec<String>) -> Result<Value> {
    let (_, mut report) = read_only_inventory(report_context(args)?)?;
    if let Some(fields) = report.as_object_mut() {
        fields.remove("checks");
    }
    Ok(report)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::catalog;

    impl Task<'_> {
        // Exercise transfer and recovery independently of the host's RAM.
        pub(super) fn run_on_test_pc(&self, root: &Path, action: &str) -> Result<Value> {
            self.run_with(root, action, None, || {
                Device::from_cpu_probe(
                    br#"{"total":17179869184,"available":12884901888,"cores":8,"load":0.1}"#,
                )
            })
        }
    }

    #[test]
    fn insufficient_total_ram_leaves_the_transfer_slot_free() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (events, _) = mpsc::channel();
        let task = Task {
            id: "light",
            confirmation: None,
            context: Context::default(),
            events: &events,
            signal: Arc::new(AtomicU64::new(PAUSE)),
        };
        for action in ["trial", "install", "install_with_speaker"] {
            let result = task
                .run_with(root, action, None, || {
                    Device::from_cpu_probe(
                        br#"{"total":4294967296,"available":3221225472,"cores":4}"#,
                    )
                })
                .unwrap();
            assert_eq!(result["job"]["stage"], "error");
            assert_eq!(result["job"]["failure_code"], "insufficient_memory");
            assert!(!root.join("pending.json").exists());
            assert!(!root.join("selection.json").exists());
        }
        let next = task.run_on_test_pc(root, "trial").unwrap();
        assert_eq!(next["job"]["stage"], "paused");
        assert_eq!(read_json(&root.join("pending.json"))["action"], "trial");
    }

    #[test]
    fn setup_reports_cpu_features_before_installation_only_on_x64() {
        let root = tempfile::tempdir().unwrap();
        let (events, _) = mpsc::channel();
        let scan = Task {
            context: Context::default(),
            events: &events,
            id: "",
            confirmation: None,
            signal: Arc::default(),
        }
        .run(root.path(), "scan", None)
        .unwrap();
        if cfg!(target_arch = "x86_64") {
            let flags = scan["x64"].as_object().unwrap();
            let keys = ["avx", "avx2", "f16c", "fma", "bmi2", "sse42"];
            assert_eq!(flags.len(), keys.len());
            for key in keys {
                assert!(flags[key].is_boolean());
            }
        } else {
            assert!(scan.get("x64").is_none());
        }
    }

    #[test]
    fn runtime_failure_names_only_the_unavailable_engine() {
        assert_eq!(Failure::runtime(&Ok((true, true))), None);
        for (ready, label) in [
            ((true, false), "음성 인식"),
            ((false, true), "로컬 번역"),
            ((false, false), "모델 실행 환경"),
        ] {
            let message = Failure::runtime(&Ok(ready)).unwrap().message();
            assert!(message.contains(label) && message.contains("다시 분석"));
            assert!(!message.contains("권한"));
        }
    }

    #[test]
    fn verification_and_past_execution_failures_are_separate() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (events, _) = mpsc::channel();
        let task = Task {
            context: Context::default(),
            events: &events,
            id: "light",
            confirmation: None,
            signal: Arc::default(),
        };
        let mut history = History::load(root, Device::measure().hardware_key(), task.context);
        let issue = benchmark::Stage::TranslationInference.failed("private model output");
        let failed = history
            .checked(root, task.id, "previous", Err(issue), false)
            .unwrap();
        let before = fs::read(root.join("performance.json")).unwrap();
        let scan = task.run(root, "verify", None).unwrap();
        let job = &scan["job"];
        assert_eq!(job["stage"], "error");
        assert_eq!(job["failure_stage"], "verification");
        assert_eq!(job["failure_code"], "files_missing");
        assert!(job.get("measurement").is_none());
        let row = scan["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == task.id)
            .unwrap();
        assert_eq!(row["expired"], true);
        for key in ["failed", "failure_stage", "failure_code"] {
            assert_eq!(row[key], failed[key]);
        }
        assert!(!scan.to_string().contains("private model output"));
        assert!(!String::from_utf8_lossy(&before).contains("private model output"));
        assert_eq!(fs::read(root.join("performance.json")).unwrap(), before);
        assert!(!root.join("selection.json").exists());
    }

    #[test]
    fn a_restricted_pair_needs_an_explicit_switch_after_its_first_check() {
        let mut scan = json!({"profiles":[{"id":"test"}]});
        assert!(!requires_review("install", false, &scan, "test"));
        for access in ["experimental", "manual", "eligible"] {
            scan["profiles"][0]["access"] = access.into();
            assert!(requires_review("install", false, &scan, "test"));
            assert!(requires_review("activate", false, &scan, "test"));
            assert!(!requires_review("activate", true, &scan, "test"));
            assert!(!requires_review("benchmark", false, &scan, "test"));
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
    fn an_uncached_activation_checks_total_memory_before_loading_models() {
        let root = tempfile::tempdir().unwrap();
        let device =
            Device::from_cpu_probe(br#"{"total":8589934592,"available":4294967296,"cores":4}"#);
        let history = History::load(root.path(), device.hardware_key(), Context::default());
        let check = |action, id| {
            has_test_memory(&device, &history, action, id, || {
                assert!(matches!(action, "activate" | "benchmark"));
                assert_eq!(id, "balanced");
                Ok(Value::Null)
            })
            .unwrap()
        };
        for action in ["activate", "benchmark", "trial", "install"] {
            assert!(!check(action, "balanced"));
            assert!(check(action, "wsmall_hy18q4"));
        }
        for action in ["verify", "remove", "cancel"] {
            assert!(check(action, "balanced"));
        }
        assert!(check("install", "speaker"));
    }

    #[test]
    fn session_start_and_quick_switch_recheck_the_saved_default_and_latest_test() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let selection = root.join("selection.json");
        let original = json!({"active":{"id":"light"}});
        fs::write(&selection, original.to_string()).unwrap();
        // Exercise real store revisions without allocating full-size weights.
        let mut data = catalog().unwrap().clone();
        for (key, part) in data["components"].as_object_mut().unwrap() {
            let dir = root.join("components").join(key);
            fs::create_dir_all(&dir).unwrap();
            for file in part["files"].as_array_mut().unwrap() {
                file["size"] = 1.into();
                fs::write(dir.join(file["path"].as_str().unwrap()), b"x").unwrap();
            }
        }
        let scan = cue_model_store::run(
            root,
            &data,
            cue_model_store::Request {
                action: "scan",
                id: "",
                token: None,
                protected: &[],
            },
            |_| Ok(()),
        )
        .unwrap();
        let mut details =
            json!({"checks":local_checks(&scan, &original, History::current_stamp(root))});
        let mut manager = Manager::default();
        manager.take_checks(&mut details);
        let switch = || manager.guard_local_profile(root, &data, "balanced");
        let start = || manager.check_local_profile(root, &data, "light");
        assert!(start().is_ok());
        assert!(!root.join(".operation.lock").exists());
        assert!(
            manager
                .check_local_profile(root, &data, "wsmallq8_hy18q4")
                .unwrap_err()
                .contains("검사 결과")
        );
        let held = switch().unwrap();
        assert!(lock_operation(root).is_err());
        drop(held);
        for id in ["accurate", "balanced", "qwen06_hy7q4"] {
            let updated = json!({"active":{"id":id},"previous":{"id":"light"}});
            fs::write(&selection, updated.to_string()).unwrap();
            let error = "현재 모델이 변경되었습니다. 다시 확인하세요.";
            assert_eq!(switch().err().unwrap(), error);
            assert_eq!(start().unwrap_err(), error);
            assert_eq!(setup_selection(root).unwrap(), updated);
        }
        fs::write(&selection, b"{").unwrap();
        assert_eq!(switch().err().unwrap(), setup_selection(root).unwrap_err());
        fs::remove_file(&selection).unwrap();
        assert!(switch().is_err());
        fs::write(&selection, original.to_string()).unwrap();
        assert!(switch().is_ok());
        assert!(start().is_ok());
        let mut other = History::load(root, "test".into(), Context::default());
        let revision = scan["paths"]["light"]["revision"].as_str().unwrap();
        other
            .checked(root, "light", revision, Err(Failure::NO_TRANSCRIPT), false)
            .unwrap();
        assert!(start().unwrap_err().contains("성능 기록"));
        assert!(switch().is_err());
        let mut details =
            json!({"checks":local_checks(&scan, &original, History::current_stamp(root))});
        manager.take_checks(&mut details);
        let switch = || manager.guard_local_profile(root, &data, "balanced");
        assert!(switch().is_ok());
        // Balanced remains available when only the base translator disappears.
        fs::remove_file(scan["paths"]["light"]["hy"].as_str().unwrap()).unwrap();
        assert!(cue_model_store::installed_revision(root, &data, "balanced").is_some());
        assert!(switch().is_err());
    }

    #[test]
    fn quick_switch_checks_require_a_consistent_scan_and_preserve_custom_defaults() {
        let scan = json!({"active":"qwen06_hy7q4","paths":{
            "qwen06_hy7q4":{"qwen":"asr","revision":"custom"},
            "light":{"qwen":"asr","revision":"light"}
        }});
        let previous = json!({"active":{"id":"light"}});
        assert!(local_checks(&scan, &previous, 0).is_null());
        let state = json!({"active":{"id":"qwen06_hy7q4"}});
        let checks = local_checks(&scan, &state, 0);
        assert_eq!(checks["active"], "qwen06_hy7q4");
        assert_eq!(checks["files"]["qwen06_hy7q4"], "custom");
        assert_eq!(checks["files"]["light"], "light");
        assert_ne!(checks["selection"], selection_identity(&previous));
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
            confirmation: None,
            signal: Arc::default(),
        };
        let scan = task.run(&root, "scan", None).unwrap();
        assert!(!scan["profiles"].as_array().unwrap().is_empty());
        assert_eq!(scan["active"], "");
        assert_eq!(scan["selection_unreadable"], true);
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
            confirmation: None,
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
            confirmation: None,
            signal: Arc::default(),
        };
        let pending = root.join("pending.json");
        let failed = task.run_on_test_pc(&root, "install").unwrap();
        assert_eq!(failed["job"]["stage"], "error");
        assert_eq!(failed["speaker_profile"]["partial_bytes"], 6);
        assert!(!pending.exists());

        task.id = "balanced";
        task.signal.store(PAUSE, Ordering::Release);
        let paused = task.run_on_test_pc(&root, "install").unwrap();
        assert_eq!(paused["job"]["stage"], "paused");
        assert_eq!(read_json(&pending)["id"], "balanced");
        task.id = "speaker";
        assert!(task.run_on_test_pc(&root, "install").is_err());
        assert_eq!(read_json(&pending)["id"], "balanced");
        assert_eq!(fs::read(partial).unwrap(), b"sample");
        fs::remove_dir_all(root).unwrap();
    }

    fn copy_components(root: &Path, keys: &[&str]) {
        let source =
            std::path::PathBuf::from(std::env::var_os("CUETHREAD_TEST_TRIAL_FIXTURES").unwrap());
        for &key in keys {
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
    }

    pub(super) fn copy_trial_models(root: &Path) -> &'static str {
        copy_components(root, &["wsmall", "hy18q4"]);
        "wsmall_hy18q4"
    }

    #[test]
    #[ignore = "requires packaged CUETHREAD_TEST_EXECUTABLE and five pinned components in CUETHREAD_TEST_TRIAL_FIXTURES"]
    fn offline_whisper_trials_require_an_explicit_switch_and_recheck_after_reinstall() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let keys = ["wsmallq8", "wmediumq5", "turboq5", "hy18q4", "hy18q8"];
        copy_components(root, &keys);
        let total: u64 = keys
            .iter()
            .map(|key| crate::catalog::component_bytes(key).unwrap())
            .sum();
        let (events, progress) = mpsc::channel();
        let task = Task {
            context: command_context(vec![]).unwrap(),
            events: &events,
            id: "",
            confirmation: None,
            signal: Arc::default(),
        };
        let pair = |report: &Value, id: &str| {
            report["profiles"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == id)
                .unwrap()
                .clone()
        };
        let mut active = String::new();
        for key in &keys[..3] {
            for mt in &keys[3..] {
                let id = format!("{key}_{mt}");
                let trial = Task {
                    id: &id,
                    signal: Arc::default(),
                    ..task
                };
                // No network. Verify every byte before a transfer-capable action.
                trial.script(root, "benchmark").unwrap();
                assert!(progress.try_iter().any(|event| matches!(event,
                    Event::InstallUpdate(job) if job["id"] == id && job["stage"] == "verifying" &&
                    job["action"] == "benchmark"
                )));
                let checked = trial.run(root, "trial", None).unwrap();
                assert_eq!(checked["active"], active);
                assert_eq!(checked["unique_bytes"], total);
                let p = pair(&checked, &id);
                assert!(complete_sample(&p), "{}: {}", id, checked["job"]);
                assert_eq!(p["test_first"], false);
                assert_eq!(p["access"], "experimental");
                let confirmation = p["warning_token"].as_str();
                if confirmation.is_some() {
                    let held = trial.run(root, "activate", None).unwrap();
                    assert_eq!(held["job"]["confirmation_required"], true);
                    assert_eq!(held["active"], active);
                }
                let use_pair = Task {
                    confirmation,
                    ..trial
                };
                let selected = use_pair.run(root, "activate", None).unwrap();
                assert_eq!(selected["job"]["reused_measurement"], true);
                assert_eq!(selected["active"], id, "{}", selected["job"]);
                assert_ne!(selected["recommended"], id);
                if !active.is_empty() {
                    assert_eq!(selected["previous"], active);
                }
                active = id;
            }
        }
        let before = task.run(root, "scan", None).unwrap();
        let preview = cue_model_store::preview_model_removal(
            &before["component_removal"],
            &["wsmallq8".into()],
        )
        .unwrap();
        let remove = Task {
            id: "wsmallq8",
            confirmation: preview["token"].as_str(),
            signal: Arc::default(),
            ..task
        };
        let after = remove.run(root, "remove_components", None).unwrap();
        assert_eq!(after["active"], active);
        assert_eq!(
            after["unique_bytes"],
            total - crate::catalog::component_bytes("wsmallq8").unwrap()
        );
        copy_components(root, &["wsmallq8"]);
        let restored = task.run(root, "scan", None).unwrap();
        assert_eq!(restored["active"], active);
        assert_eq!(restored["unique_bytes"], total);
        for id in ["wsmallq8_hy18q4", "wsmallq8_hy18q8"] {
            let p = pair(&restored, id);
            assert_eq!(p["installed"], true);
            assert_eq!(p["test_first"], true);
        }
    }

    #[test]
    #[ignore = "requires CUETHREAD_TEST_EXECUTABLE and local CUETHREAD_TEST_TRIAL_FIXTURES containing wsmall and hy18q4"]
    fn offline_trial_uses_real_engines_without_activating_the_pair() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let id = copy_trial_models(root);
        let (events, _) = mpsc::channel();
        let task = Task {
            context: Context::default(),
            events: &events,
            id,
            confirmation: None,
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
            confirmation: None,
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
            for action in ["trial", "benchmark"] {
                assert!(
                    !task
                        .select_checked(root, action, &mut state, &Value::Null, &Value::Null, false)
                        .unwrap()
                );
                assert_eq!(fs::read_to_string(&selection).unwrap(), original);
            }
        }
    }

    fn installed_pairs() -> Value {
        json!({"active":"light","paths":{
            "light":{"qwen":"asr","revision":"q4"},
            "balanced":{"qwen":"asr","revision":"q8"},
            "wsmallq8_hy18q4":{"qwen":"small","revision":"small-q4"}
        }})
    }

    #[test]
    fn approved_trial_selection_survives_a_restart_and_stops_at_file_replacement() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (events, _) = mpsc::channel();
        let id = "wsmallq8_hy18q4";
        let task = Task {
            context: Context::default(),
            events: &events,
            id,
            confirmation: None,
            signal: Arc::default(),
        };
        let mut scan = installed_pairs();
        let mut state = json!({"active":{"id":"light"}});
        let sample = json!({"first_ms":1200,"final_ms":380,"asr_ratio":0.4,"slow":false});
        assert!(
            task.select_checked(root, "activate", &mut state, &scan, &sample, false)
                .unwrap()
        );
        let restored = setup_selection(root).unwrap();
        assert_eq!(
            restored,
            json!({"active":{"id":id,"revision":"small-q4"},"previous":{"id":"light"}})
        );
        assert_eq!(active_id(&scan, &restored), id);
        scan["active"] = id.into();
        let regular = Task {
            id: "balanced",
            ..task
        };
        assert!(
            regular
                .select_checked(root, "activate", &mut state, &scan, &sample, false)
                .unwrap()
        );
        assert_eq!(state["previous"], restored["active"]);
        assert_eq!(state["active"], json!({"id":"balanced"}));
        scan["paths"][id]["revision"] = "replacement".into();
        assert_eq!(active_id(&scan, &restored), "light");
        scan["paths"]["balanced"] = Value::Null;
        assert!(active_id(&scan, &state).is_empty());
    }

    #[test]
    fn new_sample_warnings_require_a_separate_explicit_activation() {
        let scan = installed_pairs();
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (events, _) = mpsc::channel();
        let task = Task {
            context: Context::default(),
            events: &events,
            id: "balanced",
            confirmation: None,
            signal: Arc::default(),
        };
        for warning in [
            json!({"content_warning":true}),
            json!({"usage_warning":"recognition"}),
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
                        .select_checked(root, action, &mut state, &scan, &sample, false)
                        .unwrap()
                );
                assert_eq!(state, initial);
                assert_eq!(setup_selection(root).unwrap(), initial);
            }
            assert!(!reusable_sample("install", &sample));
            let cached = reusable_sample("activate", &sample);
            assert!(cached);
            let usage = sample["usage_warning"].as_str();
            let token = warning_token(task.context, task.id, "files", &sample, usage).unwrap();
            assert!(!task.accepts_warning(Some(&token), cached));
            let approved = Task {
                confirmation: Some(&token),
                ..task.clone()
            };
            assert!(!approved.accepts_warning(None, cached));
            assert!(!approved.accepts_warning(Some(&token), false));
            let mut changed = sample.clone();
            changed["first_ms"] = json!(4100);
            let other = Context {
                inputs: task.context.inputs + 1,
                ..task.context
            };
            for stale in [
                warning_token(other, task.id, "files", &sample, usage),
                warning_token(task.context, "light", "files", &sample, usage),
                warning_token(task.context, task.id, "new", &sample, usage),
                warning_token(task.context, task.id, "files", &changed, usage),
                warning_token(task.context, task.id, "files", &sample, Some("translation")),
            ] {
                assert!(!approved.accepts_warning(stale.as_deref(), cached));
            }
            let confirmed = approved.accepts_warning(Some(&token), cached);
            assert!(
                approved
                    .select_checked(root, "activate", &mut state, &scan, &sample, confirmed)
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
        let scan = installed_pairs();
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (events, _) = mpsc::channel();
        let task = Task {
            context: Context::default(),
            events: &events,
            id: "balanced",
            confirmation: None,
            signal: Arc::default(),
        };
        let mut state = json!({"active":{"id":"light"},"previous":{"id":"accurate"}});
        let initial = state.clone();
        let mut sample = json!({"first_ms":1100,"final_ms":350,"slow":false,"asr_ratio":0.4,"needs_review":true});
        for action in ["activate", "install"] {
            assert!(
                !task
                    .select_checked(root, action, &mut state, &scan, &sample, false)
                    .unwrap()
            );
            assert!(
                !task
                    .select_checked(root, action, &mut state, &scan, &Value::Null, false)
                    .unwrap()
            );
        }
        sample["needs_review"] = false.into();
        task.signal.store(CANCEL, Ordering::Release);
        assert!(
            task.select_checked(root, "activate", &mut state, &scan, &sample, false)
                .is_err()
        );
        assert_eq!(state, initial);
        assert!(!root.join("selection.json").exists());
        task.signal.store(0, Ordering::Release);
        assert!(
            task.select_checked(root, "activate", &mut state, &scan, &sample, false)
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
            confirmation: None,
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
        // A rejected worker scan must leave both legacy and current history intact.
        fs::write(root.join("components"), "invalid").unwrap();
        assert!(task.run(root, "clear_performance", None).is_err());
        assert_eq!(
            fs::read(root.join("performance.json")).unwrap(),
            b"corrupted"
        );
        assert_eq!(
            fs::read(root.join("selection.json")).unwrap(),
            legacy.to_string().as_bytes()
        );
        fs::remove_file(root.join("components")).unwrap();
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
    fn activation_command_must_commit_the_requested_selection() {
        let refused = json!({"stage":"ready","message":"check","confirmation_required":true,"activated":false});
        let result = json!({"active":"light","job":refused});
        assert_eq!(
            command_result(result.clone(), Some("balanced")).unwrap_err(),
            "check"
        );
        assert!(command_result(result.clone(), Some("light")).is_err());
        assert_eq!(command_result(result, None).unwrap(), refused);
        let mut result = json!({"active":"balanced","job":{"stage":"ready","activated":true}});
        assert!(command_result(result.clone(), Some("balanced")).is_ok());
        assert!(command_result(result.clone(), Some("light")).is_err());
        result["job"]["test_deferred"] = true.into();
        assert!(command_result(result, None).is_err());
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
    fn report_selects_an_input_count_without_changing_the_sample() {
        let args = |s: &str| s.split_whitespace().map(str::to_owned).collect();
        let route = "--target en --recognition auto";
        let sample = command_context(args(route)).unwrap();
        assert_eq!(report_context(args(route)).unwrap(), sample);
        assert_eq!(
            report_context(args(&format!("--inputs 1 {route}"))).unwrap(),
            sample
        );
        let both = report_context(args("--target en --inputs 2 --recognition auto")).unwrap();
        assert_eq!(both.inputs, 2);
        assert_eq!(both.sample(), sample);
        for bad in [
            "--inputs",
            "--inputs 0",
            "--inputs 3",
            "--inputs 02",
            "--inputs 1 --inputs 2",
            "--target --inputs 2 en",
        ] {
            assert!(report_context(args(bad)).is_err(), "{bad}");
        }
        assert!(command_context(args("--inputs 2")).is_err());
    }

    #[test]
    fn missing_active_files_require_a_separate_download_before_a_trial() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (tx, _) = mpsc::channel();
        let task = Task {
            context: Context::default(),
            events: &tx,
            id: "light",
            confirmation: None,
            signal: Arc::default(),
        };
        let selection = root.join("selection.json");
        fs::write(&selection, br#"{"active":{"id":"light"}}"#).unwrap();
        for action in ["trial", "download"] {
            let intent = json!({"id":"light","action":action});
            fs::write(root.join("pending.json"), intent.to_string()).unwrap();
            let scan = task.run(root, "scan", None).unwrap();
            assert_eq!(scan["stale_selection"], true);
            assert_eq!(scan["active"], "");
            assert_eq!(scan["job"]["resume_blocked"] == true, action == "trial");
            assert_eq!(read_json(&selection)["active"]["id"], "light");
        }
        fs::write(&selection, br#"{"previous":{"id":"light"}}"#).unwrap();
        assert_eq!(
            task.run(root, "scan", None).unwrap()["stale_selection"],
            true
        );
        fs::write(selection, br#"{"active":false}"#).unwrap();
        assert_eq!(
            task.run(root, "scan", None).unwrap()["stale_selection"],
            false
        );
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
            confirmation: None,
            signal: Arc::new(AtomicU64::new(PAUSE)),
        };
        // Fail before any transfer even after clearing the pause signal.
        fs::create_dir(root.join(".models.lock")).unwrap();
        for action in ["trial", "scan", "resume_trial"] {
            let details = task.run_on_test_pc(root, action).unwrap();
            assert_eq!(details["job"]["stage"], "paused");
            assert_eq!(details["job"]["action"], "trial");
        }
        for action in ["install", "download"] {
            assert!(task.run_on_test_pc(root, action).is_err());
            assert_eq!(read_json(&root.join("pending.json"))["action"], "trial");
        }
        let pending = root.join("pending.json");
        let stale = task.run_on_test_pc(root, "resume").unwrap();
        assert_eq!(stale["job"]["stage"], "paused");
        assert_eq!(stale["job"]["action"], "trial");
        fs::remove_file(&pending).unwrap();
        let cancelled = task.run_on_test_pc(root, "resume_download").unwrap();
        assert_eq!(cancelled["job"]["stage"], "idle");
        assert!(!pending.exists());
        assert!(!root.join("selection.json").exists());
        fs::write(&pending, br#"{"id":"light","action":"install"}"#).unwrap();
        for action in ["resume_trial", "resume_download"] {
            let stale = task.run_on_test_pc(root, action).unwrap();
            assert_eq!(stale["job"]["stage"], "paused");
            assert_eq!(stale["job"]["action"], "install");
            assert_eq!(read_json(&pending)["action"], "install");
        }
        fs::write(&pending, br#"{"id":"light","action":"trial"}"#).unwrap();
        task.signal.store(0, Ordering::Release);
        for action in ["resume_trial", "trial"] {
            let details = task.run_on_test_pc(root, action).unwrap();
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
                confirmation: None,
                signal: Arc::default(),
            };
            assert!(task.run(&root, action, None).is_err());
            assert_eq!(read_json(&pending)["id"], "light");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn component_removal_refuses_pending_installs_before_verification() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let folder = root.join("components/speaker");
        fs::create_dir_all(&folder).unwrap();
        let entry = &catalog().unwrap()["components"]["speaker"]["files"][0];
        let file = folder.join(entry["path"].as_str().unwrap());
        fs::File::create(&file)
            .unwrap()
            .set_len(entry["size"].as_u64().unwrap())
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let mut task = Task {
            context: Context::default(),
            events: &tx,
            id: "speaker",
            confirmation: None,
            signal: Arc::default(),
        };
        let scan = task.run(root, "scan", None).unwrap();
        let preview =
            cue_model_store::preview_model_removal(&scan["component_removal"], &["speaker".into()])
                .unwrap();
        task.confirmation = Some(preview["token"].as_str().unwrap());
        let lock = lock_operation(root).unwrap();
        let blocked = task.run(root, "remove_components", None).unwrap();
        assert_eq!(blocked["job"]["stage"], "error");
        assert_eq!(blocked["job"]["action"], "remove_components");
        assert_eq!(blocked["component_removal"], scan["component_removal"]);
        assert!(file.is_file() && rx.try_recv().is_err());
        drop(lock);
        // A second window can start an install after the preview.
        let pending = root.join("pending.json");
        let saved = br#"{"id":"light","action":"install","include_speaker":true}"#;
        fs::write(&pending, saved).unwrap();
        let blocked = task.run(root, "remove_components", None).unwrap();
        assert_eq!(blocked["job"]["stage"], "error");
        assert_eq!(blocked["job"]["action"], "remove_components");
        assert_eq!(blocked["job"]["id"], "");
        assert!(
            blocked["job"]["message"]
                .as_str()
                .unwrap()
                .contains("다운로드")
        );
        assert_eq!(fs::read(&pending).unwrap(), saved);
        assert!(file.is_file() && rx.try_recv().is_err());

        fs::remove_file(pending).unwrap();
        let rejected = task.run(root, "remove_components", None).unwrap();
        assert!(
            rejected["job"]["message"]
                .as_str()
                .unwrap()
                .contains("무결성")
        );
        assert!(rx.try_iter().any(|event| matches!(event, Event::InstallUpdate(job)
            if job["action"] == "remove_components" && job["id"] == "" && job["stage"] == "verifying")));
        assert!(file.is_file());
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
            confirmation: None,
            signal: Arc::default(),
        };
        let scan = task.script(&root, "scan").unwrap();
        let token = scan["speaker"]["removal_token"].as_str().unwrap();
        assert!(crate::catalog::is_confirmation_token(token));
        assert_eq!(scan["clear_keys"], json!([]));
        assert!(task.script(&root, "remove").is_err());
        task.confirmation = Some(token);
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
            confirmation: None,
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
