//! Private build only. The worker receives a single final English line. It has
//! no audio, history, glossary, storage handles or access to the local pipeline.
use super::{Choice, Selection};
use crate::{
    Event,
    captions::{Captions, ReviewLine},
    private_providers::{self, Inventory, Provider},
    translation,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

// Leave room for CLI startup and inference (roughly 5–8 s in the subtitle
// trial), but never hold a live line for the longer manual review timeout.
const LIVE_TIMEOUT: Duration = Duration::from_secs(12);

enum Task {
    Discover(&'static str),
    Translate {
        provider: &'static str,
        model: String,
        effort: String,
        english: String,
    },
}

enum Outcome {
    Models(Result<Vec<private_providers::ModelChoice>, String>),
    Text(Result<String, String>),
}

pub(crate) struct Reply {
    serial: u64,
    outcome: Outcome,
}

struct Worker {
    queue: Option<SyncSender<(u64, Task)>>,
    current: Arc<AtomicU64>,
    handle: Option<thread::JoinHandle<()>>,
}

enum SubmitError {
    Busy,
    Stopped,
}

impl Worker {
    fn new(events: Sender<Event>) -> Self {
        let (queue, jobs) = mpsc::sync_channel::<(u64, Task)>(1);
        let current = Arc::new(AtomicU64::new(0));
        let active = Arc::clone(&current);
        let handle = thread::spawn(move || {
            for (serial, task) in jobs {
                let cancelled = || serial != active.load(Ordering::Acquire);
                if cancelled() {
                    continue;
                }
                let outcome = match task {
                    Task::Discover(provider) => {
                        Outcome::Models(private_providers::discover(provider, &cancelled))
                    }
                    Task::Translate {
                        provider,
                        model,
                        effort,
                        english,
                    } => {
                        let prompt = translation::cli_prompt(&english);
                        Outcome::Text(private_providers::complete(
                            provider, &model, &prompt, &effort, &cancelled,
                        ))
                    }
                };
                if !cancelled()
                    && events
                        .send(Event::External(Reply { serial, outcome }))
                        .is_err()
                {
                    break;
                }
            }
        });
        Self {
            queue: Some(queue),
            current,
            handle: Some(handle),
        }
    }

    fn cancel(&self) {
        self.current.fetch_add(1, Ordering::AcqRel);
    }

    fn submit(&self, task: Task) -> Result<u64, SubmitError> {
        let serial = self.current.fetch_add(1, Ordering::AcqRel) + 1;
        let queue = self.queue.as_ref().ok_or(SubmitError::Stopped)?;
        queue.try_send((serial, task)).map_err(|err| match err {
            mpsc::TrySendError::Full(_) => SubmitError::Busy,
            mpsc::TrySendError::Disconnected(_) => SubmitError::Stopped,
        })?;
        Ok(serial)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
        self.queue.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct Selected {
    choice: Choice,
    effort: String,
    automatic: bool,
    from_ms: i64,
}

struct Pending {
    serial: u64,
    provider: &'static str,
    line: Option<ReviewLine>,
    live_deadline: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct External {
    worker: Option<Worker>,
    inventory: Inventory,
    #[cfg(target_os = "macos")]
    live_runtime: bool,
    checking: bool,
    choices: Vec<Choice>,
    connection_attempt: u64,
    connection_error: Option<(&'static str, String)>,
    // Permission to send one explicitly selected caption never authorizes
    // automatic processing of subsequent ones.
    approved: Vec<&'static str>,
    consent_version: u64,
    selected: Option<Selected>,
    pending: Option<Pending>,
    notice: String,
    skipped: usize,
}

impl External {
    pub(crate) fn install(&mut self, events: Sender<Event>) {
        if cfg!(target_os = "macos") {
            self.worker = Some(Worker::new(events.clone()));
            #[cfg(target_os = "macos")]
            self.refresh(&events);
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn refresh(&mut self, events: &Sender<Event>) {
        self.start_scan(events, private_providers::scan);
    }

    #[cfg(target_os = "macos")]
    fn start_scan(
        &mut self,
        events: &Sender<Event>,
        scan: impl FnOnce() -> Inventory + Send + 'static,
    ) {
        // Connection and review jobs share a cancellation serial. Inventory
        // must neither bump that serial nor queue behind a running translation.
        if self.checking || self.worker.is_none() {
            return;
        }
        self.checking = true;
        let events = events.clone();
        if thread::Builder::new()
            .spawn(move || {
                let _ = events.send(Event::TranslationProviders(scan()));
            })
            .is_err()
        {
            self.scanned(Inventory::scan_failed());
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn scanned(&mut self, inventory: Inventory) {
        self.live_runtime = crate::private_providers::live_python().is_some();
        self.inventory = inventory;
        self.checking = false;
        self.connection_error = None;
        // A later reinstallation must not silently resume automatic sending.
        // Keep linked catalogs and any explicit single-caption review intact.
        if self
            .selected
            .as_ref()
            .is_some_and(|s| s.automatic && !self.installed(s.choice.provider))
        {
            self.return_local();
            self.notice = "CLI를 확인할 수 없어 기기 번역으로 전환했습니다.".into();
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn live_available(&self) -> bool {
        self.worker.is_some() && self.installed("codex") && self.live_runtime
    }

    #[cfg(target_os = "macos")]
    pub(super) fn approve_live(&mut self, request: &super::Selection) -> bool {
        if request.id != super::CODEX_LIVE
            || !request.confirmed
            || !request.automatic
            || !request.effort.is_empty()
            || request.consent_version != Some(self.consent_version)
            || !self.live_available()
        {
            return false;
        }
        self.reset_session();
        true
    }

    fn installed(&self, id: &str) -> bool {
        self.inventory.installed.iter().any(|p| p.id() == id)
    }

    pub(super) fn choices(&self) -> impl Iterator<Item = &Choice> {
        self.choices.iter()
    }

    pub(super) fn invalidate_confirmation(&mut self) {
        self.consent_version += 1;
    }

    pub(crate) fn reset_session(&mut self) {
        self.invalidate_confirmation();
        self.clear_selection();
        self.approved.clear();
    }

    pub(super) fn selected(&self) -> bool {
        self.selected.is_some()
    }

    pub(crate) fn reviewing(&self) -> bool {
        self.pending.as_ref().is_some_and(|job| job.line.is_some())
    }

    pub(crate) fn return_local(&mut self) {
        if self.selected.is_some() {
            self.invalidate_confirmation();
        }
        self.clear_selection();
    }

    fn clear_selection(&mut self) {
        if self.reviewing() {
            self.cancel();
        }
        self.selected = None;
        self.skipped = 0;
        self.notice.clear();
    }

    fn cancel(&mut self) {
        self.pending = None;
        if let Some(worker) = &self.worker {
            worker.cancel();
        }
    }

    pub(crate) fn connect(&mut self, provider: &str, enabled: bool) {
        let Some(adapter) = Provider::parse(provider) else {
            return;
        };
        let provider = adapter.id();
        let connected = self.choices.iter().any(|c| c.provider == provider);
        if !enabled {
            let pending = self
                .pending
                .as_ref()
                .is_some_and(|p| p.provider == provider);
            if !connected && !pending {
                return;
            }
            self.invalidate_confirmation();
            if pending {
                self.cancel();
            }
            if self
                .selected
                .as_ref()
                .is_some_and(|s| s.choice.provider == provider)
            {
                self.clear_selection();
            }
            self.approved.retain(|id| *id != provider);
            self.choices.retain(|c| c.provider != provider);
            return;
        }
        if self.checking
            || !self.inventory.installed.contains(&adapter)
            || self.pending.is_some()
            || connected
        {
            return;
        }
        // A fast failure can reach the UI before its pending snapshot. Give
        // identical failures distinct IDs so stale frames cannot end a retry.
        self.connection_attempt = self.connection_attempt.wrapping_add(1);
        match self.enqueue(Task::Discover(provider)) {
            Ok(serial) => {
                self.connection_error = None;
                self.pending = Some(Pending {
                    serial,
                    provider,
                    line: None,
                    live_deadline: None,
                });
            }
            Err(error) => {
                let message = match error {
                    SubmitError::Busy => "진행 중인 작업을 마친 뒤 다시 연결해 주세요.",
                    SubmitError::Stopped => "CLI 연결을 시작할 수 없습니다.",
                };
                self.connection_error = Some((provider, message.into()));
            }
        }
    }

    fn enqueue(&self, task: Task) -> Result<u64, SubmitError> {
        self.worker
            .as_ref()
            .ok_or(SubmitError::Stopped)?
            .submit(task)
    }

    pub(super) fn select(&mut self, request: &Selection, boundary: i64) -> bool {
        if request.consent_version != Some(self.consent_version) {
            return false;
        }
        let Some(choice) = self.choices.iter().find(|c| c.id == request.id).cloned() else {
            return false;
        };
        if !self.installed(choice.provider)
            || !private_providers::supports_effort(&choice.efforts, &request.effort)
        {
            return false;
        }
        // Only manual permission is reusable. Automatic dispatch always
        // requires a fresh opt-in, even for another model of the same service.
        let approved = self.approved.contains(&choice.provider);
        if (request.automatic || !approved) && !request.confirmed {
            return false;
        }
        if !request.automatic && !approved {
            self.approved.push(choice.provider);
        }
        // Consume an automatic confirmation once. Switching back to manual
        // also invalidates any outstanding automatic confirmation dialog.
        if request.automatic || self.selected.as_ref().is_some_and(|s| s.automatic) {
            self.invalidate_confirmation();
        }
        self.clear_selection();
        self.selected = Some(Selected {
            choice,
            effort: request.effort.clone(),
            automatic: request.automatic,
            from_ms: boundary,
        });
        true
    }

    pub(crate) fn review(
        &mut self,
        captions: &Captions,
        id: &str,
        caption: u64,
        version: u64,
        confirmed: bool,
    ) {
        if !confirmed
            || self.selected.as_ref().is_none_or(|s| {
                s.automatic || s.choice.id != id || !self.installed(s.choice.provider)
            })
        {
            return;
        }
        match captions.review_line(caption, version, id) {
            Ok(line) => self.submit(line),
            Err(message) => self.notice = message.into(),
        }
    }

    pub(crate) fn on_final(&mut self, captions: &mut Captions, source_id: u64) {
        self.cancel_superseded(captions);
        let Some(current) = &self.selected else {
            return;
        };
        if current.automatic
            && let Some(line) = captions.automatic_line(source_id, current.from_ms)
        {
            self.submit(line);
        }
    }

    // A late failure for a corrected or evicted line must not disable
    // automatic translation or block the next confirmed sentence.
    fn cancel_superseded(&mut self, captions: &Captions) -> bool {
        let Some(line) = self.pending.as_ref().and_then(|job| job.line.as_ref()) else {
            return false;
        };
        if captions.review_is_current(line) {
            return false;
        }
        self.cancel();
        if self.selected.as_ref().is_some_and(|s| !s.automatic) {
            self.notice = "원문이 바뀌어 재번역을 취소했습니다.".into();
        }
        true
    }

    fn expire_live(&mut self, now: Instant) -> bool {
        let timed_out = self
            .pending
            .as_ref()
            .and_then(|job| job.live_deadline)
            .is_some_and(|deadline| now >= deadline);
        if timed_out {
            self.return_local();
            self.notice = "응답이 늦어 기기 번역으로 전환했습니다.".into();
        }
        timed_out
    }

    pub(crate) fn route_local_work(&mut self, captions: &mut Captions, now: Instant) -> bool {
        let changed = self.cancel_superseded(captions) || self.expire_live(now);
        let from_ms = self
            .selected
            .as_ref()
            .filter(|s| s.automatic)
            .map(|s| s.from_ms);
        let pending = self.pending.as_ref().and_then(|job| job.line.as_ref());
        captions.route_automatic(from_ms, pending);
        changed
    }

    fn submit(&mut self, line: ReviewLine) {
        let Some(current) = &self.selected else {
            return;
        };
        // Don't queue speech behind a slow CLI. Only an accepted request
        // reserves a final line. Every other line can run locally.
        let provider = current.choice.provider;
        let result = if self.pending.is_some() {
            Err(SubmitError::Busy)
        } else {
            self.enqueue(Task::Translate {
                provider,
                model: current.choice.profile.clone(),
                effort: current.effort.clone(),
                english: line.english.clone(),
            })
        };
        match result {
            Ok(serial) => {
                self.pending = Some(Pending {
                    serial,
                    provider,
                    line: Some(line),
                    live_deadline: current.automatic.then(|| Instant::now() + LIVE_TIMEOUT),
                });
                self.notice.clear();
            }
            // A cancelled job can still occupy the single slot until the
            // worker sees its invalidated serial. Fall back for this line only.
            Err(SubmitError::Busy) if current.automatic => self.skipped += 1,
            Err(SubmitError::Busy) => {
                self.notice = "진행 중인 작업을 마친 뒤 다시 번역해 주세요.".into()
            }
            Err(SubmitError::Stopped) => {
                self.return_local();
                self.notice = "CLI를 시작하지 못해 기기 번역으로 전환했습니다.".into();
            }
        }
    }

    pub(crate) fn handle(&mut self, reply: Reply, captions: &mut Captions) {
        self.handle_at(reply, captions, Instant::now());
    }

    fn handle_at(&mut self, reply: Reply, captions: &mut Captions, now: Instant) {
        // A reply can be the first event after the deadline, before the next pump.
        if self.cancel_superseded(captions) || self.expire_live(now) {
            return;
        }
        let Some(pending) = self.pending.take_if(|job| job.serial == reply.serial) else {
            return;
        };
        let provider = pending.provider;
        match (pending.line, reply.outcome) {
            (None, Outcome::Models(Ok(models))) => {
                self.choices.extend(models.into_iter().map(|model| Choice {
                    id: format!("{provider}:{}", model.id),
                    name: model.name,
                    provider,
                    preset: None,
                    warning: None,
                    warning_token: None,
                    profile: model.id,
                    test_first: false,
                    efforts: model.efforts,
                    default_effort: model.default_effort,
                    has_persistent: model.has_persistent,
                }));
            }
            (None, Outcome::Models(Err(message))) => {
                self.connection_error = Some((provider, message))
            }
            (Some(line), Outcome::Text(Ok(text))) => {
                if let Some(current) = &self.selected {
                    match checked(&line.english, text) {
                        Ok(text) => {
                            if !captions.apply_review(&line, text, &current.choice.id) {
                                self.notice =
                                    "원문이 바뀌어 번역 결과를 적용하지 않았습니다.".into();
                            }
                        }
                        Err(message) if current.automatic => {
                            self.skipped += 1;
                            self.notice = format!("이 문장은 기기에서 번역합니다. {message}");
                        }
                        Err(message) => {
                            self.notice = format!("기존 번역을 유지했습니다. {message}")
                        }
                    }
                }
            }
            (Some(_), Outcome::Text(Err(message))) => {
                self.return_local();
                self.approved.retain(|id| *id != provider);
                self.notice = format!("이 기기의 번역으로 돌아왔습니다. {message}");
            }
            _ => (),
        }
    }

    pub(super) fn annotate(&self, view: &mut Value) {
        if self.worker.is_none() {
            return;
        }
        // Keep the disconnect action available even if the CLI disappeared.
        let providers: Vec<_> = Provider::ALL
            .into_iter()
            .filter(|provider| {
                self.inventory.installed.contains(provider)
                    || self
                        .choices
                        .iter()
                        .any(|choice| choice.provider == provider.id())
            })
            .map(Provider::id)
            .collect();
        view["provider_scan"] = if self.checking { "checking" } else { "ready" }.into();
        let mut issues = json!({});
        for &provider in &providers {
            if !self.installed(provider) {
                issues[provider] = "missing".into();
            }
        }
        for provider in &self.inventory.invalid {
            issues[provider.id()] = "invalid".into();
        }
        for provider in &self.inventory.failed {
            issues[provider.id()] = "failed".into();
        }
        view["provider_issues"] = issues;
        if let Some((provider, message)) = &self.connection_error {
            view["connection_error"] = json!({
                "provider": provider, "message": message, "attempt": self.connection_attempt
            });
        }
        view["providers"] = json!(providers);
        view["live_timeout_s"] = LIVE_TIMEOUT.as_secs().into();
        view["consent_version"] = self.consent_version.into();
        view["approved"] = json!(self.approved);
        if let Some(current) = &self.selected {
            view["selected"] = json!(current.choice.id);
            view["effort"] = json!(current.effort);
            view["automatic"] = json!(current.automatic);
        }
        if let Some(job) = &self.pending {
            if let Some(line) = &job.line {
                view["reviewing"] = line.id().to_string().into();
            } else {
                view["connecting"] = job.provider.into();
            }
        }
        if !self.notice.is_empty() {
            view["notice"] = json!(self.notice);
        }
        view["skipped"] = json!(self.skipped);
    }
}

fn checked(english: &str, text: String) -> Result<String, String> {
    let text = translation::korean(Ok(text))?;
    if text.chars().any(char::is_control)
        || text.chars().count() > (english.chars().count() * 3).max(80)
    {
        return Err("자막 형식에 맞지 않는 응답입니다.".into());
    }
    if let Some(issue) = translation::translation_review(english, &text) {
        return Err(issue.message().into());
    }
    Ok(translation::translation_punctuation(english, text, true))
}

#[cfg(test)]
#[path = "../tests/external.rs"]
mod tests;
