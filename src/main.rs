#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod asr_probe;
mod captions;
mod capture;
mod catalog;
mod chooser;
mod chrome;
#[cfg(all(test, feature = "private-cli", target_os = "macos"))]
#[path = "tests/cli_trial.rs"]
mod cli_trial;
mod device;
mod eval_replay;
mod experiments;
mod inventory;
#[cfg(windows)]
mod job;
mod live;
#[cfg(target_os = "macos")]
mod media;
mod models;
mod pipeline;
#[cfg(target_os = "macos")]
mod platform;
#[cfg(not(target_os = "macos"))]
#[path = "desktop.rs"]
mod platform;
#[cfg(target_os = "macos")]
mod playback;
#[cfg(feature = "private-cli")]
mod private_providers;
mod recognition;
mod recognizer;
#[cfg(target_os = "macos")]
mod recording;
mod repetition;
mod runtime_process;
mod sentences;
mod session_store;
mod setup;
mod share;
mod speaker_engine;
mod speakers;
mod storage;
mod translation;

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::AtomicU64,
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use captions::{AudioEvent, TranslationDispatch, Work};
use live::{AsrCommand, AsrEvent, InputSource};
use models::Models;
use pipeline::{Phase, Pipeline};
use serde::{Deserialize, Serialize};
use translation::{SAMPLE, korean, translate};

const TICK: Duration = Duration::from_millis(40);

// A pending caption has a display deadline measured from the last frame.
// Starting a fresh timeout after every input event can add a second tick.
fn frame_wait(pending: bool, since_frame: Duration, direct: bool) -> Duration {
    // A translation can arrive just after its source. Only shorten the draw
    // deadline for a dirty Live frame. Idle Live waits retain the audio cadence.
    match (direct, pending) {
        (true, true) => Duration::from_millis(16).saturating_sub(since_frame),
        (true, false) => Duration::from_millis(20),
        (false, true) => TICK.saturating_sub(since_frame),
        (false, false) => TICK,
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Request {
    SetLanguage(recognition::Settings),
    SetBilingual {
        enabled: bool,
    },
    SaveVocabulary {
        vocabulary: recognition::Vocabulary,
    },
    Ready,
    Start,
    Stop,
    CancelToHome,
    ShareChrome,
    ToggleSystem,
    ToggleMicrophone,
    SelectTranslation(chooser::Selection),
    PinTranslation {
        id: String,
    },
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    RefreshTranslationProviders,
    #[cfg(feature = "private-cli")]
    ConnectTranslation {
        provider: String,
        enabled: bool,
    },
    #[cfg(feature = "private-cli")]
    ReviewTranslation {
        id: String,
        caption: String,
        version: String,
        confirmed: bool,
    },
    SetMicrophoneMode {
        mode: pipeline::ptt::Mode,
    },
    EditPtt {
        editing: bool,
    },
    SetPtt {
        key: String,
        fast: bool,
    },
    PttHeld {
        session: u64,
        held: bool,
        origin: pipeline::ptt::Origin,
    },
    PttShortcut {
        key: String,
        scope: pipeline::ptt::Scope,
        label: String,
        reason: String,
    },
    RetrySystem,
    RetryMicrophone,
    LoadOlderCaptions,
    LoadNewerCaptions,
    PauseCaptionFollow,
    ShowLatestCaptions,
    InstallModels {
        id: String,
        #[serde(default)]
        include_speaker: bool,
    },
    SetSpeakerLabels {
        enabled: bool,
    },
    TrialModels {
        id: String,
    },
    DownloadModels {
        id: String,
    },
    PauseInstall {
        id: String,
    },
    ResumeInstall {
        id: String,
    },
    ResumeTest {
        id: String,
    },
    CancelInstall {
        id: String,
    },
    DismissPending {
        token: String,
    },
    VerifyModels {
        id: String,
    },
    BenchmarkModels {
        id: String,
    },
    ActivateProfile {
        id: String,
        warning_token: Option<String>,
    },
    RemoveProfile {
        id: String,
        token: String,
    },
    RemoveCurrentProfile {
        id: String,
        token: String,
    },
    PreviewModelRemoval {
        keys: Vec<String>,
    },
    RemoveModelComponents {
        keys: Vec<String>,
        token: String,
    },
    AnalyzeDevice,
    RefreshModelCatalog,
    ClearPerformance,
    RevealModels,
    ChooseModelFolder {
        parent: String,
    },
    RestoreModelFolder,
    ClearModels {
        token: String,
    },
    ClearPartials {
        token: String,
    },
    OpenPermissions,
    OpenMicrophonePermissions,
    Refresh,
    PrepareSession,
    OpenLibrary,
    SaveSession {
        title: String,
    },
    OpenSession {
        id: String,
    },
    RevealSession,
    TrashSession {
        id: String,
    },
    #[cfg(target_os = "macos")]
    SetRecording {
        enabled: bool,
    },
    #[cfg(target_os = "macos")]
    SetRecordingDefault {
        enabled: bool,
    },
    #[cfg(target_os = "macos")]
    SetAudioIncluded {
        enabled: bool,
    },
    #[cfg(target_os = "macos")]
    TrashAudio,
    #[cfg(target_os = "macos")]
    RecoverAudio {
        discard: bool,
    },
    #[cfg(target_os = "macos")]
    PlayAudio(playback::Play),
    #[cfg(target_os = "macos")]
    PauseAudio,
    #[cfg(target_os = "macos")]
    FollowAudio {
        enabled: bool,
    },
}

impl Request {
    fn model_action(&self) -> Option<(&'static str, &str, Option<&str>)> {
        let (action, id) = match self {
            Self::InstallModels { id, .. } => ("install", id),
            Self::TrialModels { id } => ("trial", id),
            Self::DownloadModels { id } => ("download", id),
            Self::ResumeInstall { id } => ("resume", id),
            Self::ResumeTest { id } => ("resume_test", id),
            Self::PauseInstall { id } => ("pause", id),
            Self::CancelInstall { id } => ("cancel", id),
            Self::VerifyModels { id } => ("verify", id),
            Self::BenchmarkModels { id } => ("benchmark", id),
            Self::ActivateProfile { id, warning_token } => {
                let token = warning_token.as_deref();
                if token.is_some_and(|t| !catalog::is_confirmation_token(t)) {
                    return None;
                }
                return Some(("activate", id, token));
            }
            Self::RemoveProfile { id, token } if catalog::is_confirmation_token(token) => {
                return Some(("remove", id, Some(token)));
            }
            Self::RemoveCurrentProfile { id, token } if catalog::is_confirmation_token(token) => {
                return Some(("remove_current", id, Some(token)));
            }
            Self::ClearModels { token } => ("clear", token),
            Self::ClearPartials { token } => ("clear_partials", token),
            _ => return None,
        };
        Some((action, id, None))
    }
}

enum Event {
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    LiveWake,
    Chrome(chrome::Incoming, SyncSender<()>),
    ChromeWindowClosed,
    Ui(Request),
    Audio {
        session: u64,
        source: InputSource,
        epoch: u64,
        event: AudioEvent,
    },
    Asr {
        session: u64,
        event: AsrEvent,
    },
    Translation {
        session: u64,
        work: Option<Work>,
        result: Result<String, String>,
    },
    Speaker {
        session: u64,
        id: u64,
        stage: speakers::Stage,
        recovered: Option<u64>,
        profile: Option<speakers::Profile>,
    },
    SpeakerUnavailable {
        session: u64,
        error: String,
    },
    SpeakerTimeline {
        session: u64,
        source: InputSource,
        epoch: u64,
        through_ms: i64,
        spans: Option<Vec<speakers::SpeechSpan>>,
    },
    LocalFallback {
        session: u64,
        profile: chooser::LocalProfile,
    },
    #[cfg(feature = "private-cli")]
    External(chooser::external::Reply),
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    TranslationProviders(private_providers::Inventory),
    InstallUpdate(serde_json::Value),
    TransferFinished(serde_json::Value, Option<serde_json::Value>),
    SetupFinished(Result<serde_json::Value, String>, (bool, bool)),
    Library(session_store::Change),
    SourceEof {
        source: InputSource,
        samples: u64,
        padding_samples: usize,
        result: Result<(), String>,
    },
    Shutdown,
}

#[derive(Default, Serialize)]
struct ModelView {
    hy: bool,
    qwen: bool,
    #[cfg(target_os = "macos")]
    #[serde(skip)]
    whisper: bool,
    installing: bool,
    changing_pair: bool,
    retest_required: bool,
    unsupported: bool,
    #[serde(skip)]
    advice_invalid: bool,
    #[serde(flatten)]
    details: serde_json::Value,
    message: String,
}

impl ModelView {
    // A quick pick can change the consequence of removal without changing
    // the saved selection or any files in the store.
    fn removal_preview(&self, keys: &[String], current: Option<&str>) -> Option<serde_json::Value> {
        let inventory = &self.details["component_removal"];
        let mut preview = cue_model_store::preview_model_removal(inventory, keys)?;
        preview["revision"] = inventory["revision"].clone();
        let selected = if self.hy && self.qwen {
            current.or_else(|| self.details["active"].as_str().filter(|id| !id.is_empty()))
        } else {
            None
        };
        preview["current"] = serde_json::json!(selected);
        Some(preview)
    }

    fn confirm_removal(&mut self, keys: &[String], token: &str, current: Option<&str>) -> bool {
        let preview = self.details["removal_preview"].take();
        preview["token"] == token && self.removal_preview(keys, current).as_ref() == Some(&preview)
    }

    fn refresh_downloads(&mut self, mut scan: serde_json::Value) {
        for key in ["free_bytes", "partials"] {
            self.details[key] = scan[key].take();
        }
        if let (Some(profiles), Some(fresh)) = (
            self.details["profiles"].as_array_mut(),
            scan["profiles"].as_array_mut(),
        ) {
            // A shared download updates every pair that refers to its files.
            let mut rows = fresh
                .iter_mut()
                .filter_map(|row| Some((row["id"].as_str()?.to_owned(), row)))
                .collect::<std::collections::HashMap<_, _>>();
            for p in profiles {
                if let Some(next) = p["id"].as_str().and_then(|id| rows.remove(id)) {
                    for key in [
                        "partial_bytes",
                        "download_bytes",
                        "required_bytes",
                        "stage_required_bytes",
                    ] {
                        p[key] = next[key].take();
                    }
                }
            }
        }
    }

    // A stale control must not activate a pair that now needs an explicit
    // choice after its test. Paused transfers keep their original intent.
    fn checked_action(
        &self,
        action: &'static str,
        id: &str,
        current: Option<&str>,
    ) -> Option<&'static str> {
        let job = &self.details["job"];
        let resume = matches!(action, "resume" | "resume_test");
        if resume && (job["resume_blocked"] == true || job["stage"] == "paused" && job["id"] != id)
        {
            return None;
        }
        if id == "speaker" {
            return Some(action);
        }
        let pair = self.details["profiles"]
            .as_array()
            .and_then(|list| list.iter().find(|p| p["id"] == id));
        if action == "resume_test"
            && (job["stage"] != "paused"
                || job["action"] != "install"
                || job["awaiting_test"] != true
                || job["include_speaker"] != true
                || !pair.is_some_and(|p| p["installed"] == true))
        {
            return None;
        }
        if resume && pair.is_some_and(|p| p["available"] == false) {
            return None;
        }
        let test_first = self.details["trial"] == id
            || pair.is_some_and(|p| p["test_first"] == true || p["manual_test"] == true);
        if action == "activate" && pair.is_some_and(device::Device::untested_deferred) {
            return None;
        }
        if pair.is_some_and(|p| p["test_blocked"] == true)
            && (matches!(
                action,
                "install" | "trial" | "benchmark" | "download" | "resume_test"
            ) || action == "activate" && test_first
                || action == "resume" && self.details["job"]["action"] == "trial")
        {
            return None;
        }
        let saved = current.is_some_and(|picked| picked == id || self.details["active"] == id);
        Some(match action {
            "install" if test_first => "trial",
            "activate" if test_first && !saved => "benchmark",
            _ => action,
        })
    }

    fn begin_setup(&mut self, action: &str, id: &str) {
        if let Some(data) = self.details.as_object_mut() {
            data.remove("removal_preview");
        }
        // Worker progress can change the displayed action to "verify".
        // Retain the original intent until SetupFinished.
        self.changing_pair = id != "speaker"
            && matches!(
                action,
                "install" | "install_with_speaker" | "resume" | "resume_test" | "activate"
            );
    }

    // A new target, input mix or quick pick can arrive before a scan returns.
    // Preserve inventory and ongoing transfers, but never show advice for the old route.
    fn invalidate_advice(&mut self) {
        let Some(data) = self.details.as_object_mut() else {
            return;
        };
        if data.remove("context").is_none() {
            return;
        }
        self.advice_invalid = true;
        for key in [
            "recommended",
            "resource_warning",
            "available_memory",
            "memory_saver",
            "alternative",
            "trial",
            "trial_reason",
            "reason",
            "assessed",
        ] {
            data.remove(key);
        }
        if let Some(job) = data
            .get_mut("job")
            .and_then(serde_json::Value::as_object_mut)
            && job.remove("measurement").is_some()
        {
            job.remove("message");
            job.remove("failure_stage");
            job.remove("failure_code");
            self.message.clear();
        }
        if let Some(profiles) = data
            .get_mut("profiles")
            .and_then(serde_json::Value::as_array_mut)
        {
            for p in profiles
                .iter_mut()
                .filter_map(serde_json::Value::as_object_mut)
            {
                setup::clear_advice(p);
            }
        }
    }
}

// Work is the frequent variant. Keep it inline to avoid allocating on every preview.
#[allow(clippy::large_enum_variant)]
enum TranslationCommand {
    Vocabulary(recognition::Vocabulary),
    Run {
        english_target: bool,
        session: u64,
        work: Option<Work>,
        profile: Option<chooser::LocalProfile>,
    },
    Release,
}

#[derive(Default)]
struct LibraryState {
    #[cfg(target_os = "macos")]
    audio: media::Audio,
    #[cfg(target_os = "macos")]
    recording_default: bool,
    #[cfg(target_os = "macos")]
    recovery: Vec<session_store::Draft>,
    commands: Option<Sender<session_store::Command>>,
    sessions: Vec<session_store::SessionMeta>,
    selected: Option<session_store::Opened>,
    draft: session_store::Draft,
    show: bool,
    busy: bool,
    message: String,
}

impl LibraryState {
    fn audio_bytes(&self) -> u64 {
        #[cfg(target_os = "macos")]
        {
            self.audio.bytes
        }
        #[cfg(not(target_os = "macos"))]
        {
            0
        }
    }

    fn playing(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.audio.playing()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    fn apply(&mut self, change: session_store::Change) {
        use session_store::Change;
        match change {
            Change::Listed(Ok(sessions)) => self.sessions = sessions,
            Change::Listed(Err(error)) => self.message = error,
            Change::Saved(Ok(meta)) => {
                self.busy = false;
                self.sessions.retain(|record| record.id != meta.id);
                self.sessions.push(meta);
                self.sessions
                    .sort_by_key(|record| std::cmp::Reverse(record.created_at_ms));
                self.message = "번역 기록을 저장했습니다.".into();
            }
            Change::Opened(Ok(record)) => {
                self.busy = false;
                self.selected = Some(record);
                self.show = false;
            }
            Change::Revealed(Ok(())) => self.busy = false,
            Change::Trashed(Ok(id)) => {
                self.busy = false;
                self.sessions.retain(|record| record.id != id);
                if self
                    .selected
                    .as_ref()
                    .is_some_and(|record| record.meta.id == id)
                {
                    self.selected = None;
                    self.show = true;
                }
                self.message = "번역 기록을 휴지통으로 옮겼습니다.".into();
            }
            #[cfg(target_os = "macos")]
            Change::AudioTrashed(Ok(meta)) => {
                self.busy = false;
                if let Some(record) = self.sessions.iter_mut().find(|r| r.id == meta.id) {
                    *record = meta.clone();
                }
                if let Some(record) = &mut self.selected
                    && record.meta.id == meta.id
                {
                    record.meta = meta;
                }
                self.message = "녹음만 휴지통으로 옮겼습니다.".into();
            }
            #[cfg(target_os = "macos")]
            Change::AudioTrashed(Err(error)) => {
                self.busy = false;
                self.message = error;
            }
            Change::Saved(Err(error))
            | Change::Opened(Err(error))
            | Change::Revealed(Err(error))
            | Change::Trashed(Err(error)) => {
                self.busy = false;
                self.message = error;
            }
        }
    }
}

struct App {
    chrome: Option<&'static str>,
    sharing: share::Sharing,
    pipeline: Pipeline,
    setup: setup::Manager,
    model_probe: Models,
    vocabulary_update: Option<serde_json::Value>,
    applied_vocabulary: Option<recognition::Vocabulary>,
    language: Option<recognition::LanguagePreference>,
    model_view: ModelView,
    dirty: bool,
    window_ready: bool,
    library: LibraryState,
}

fn interface() -> String {
    include_str!("../ui/index.html")
        .replace("<!--__CUE_VERSION__-->", env!("CARGO_PKG_VERSION"))
        .replace("/*__CUE_TOKENS__*/", include_str!("../ui/tokens.css"))
        .replace(
            "/*__CUE_STYLE__*/",
            concat!(
                include_str!("../ui/controls.css"),
                "\n",
                include_str!("../ui/welcome.css"),
                "\n",
                include_str!("../ui/caption-render.css"),
                "\n",
                include_str!("../ui/style.css")
            ),
        )
        .replace(
            "<!--__CUE_SPEAKER_AVATARS__-->",
            include_str!("../ui/speaker-avatars.svg"),
        )
        .replace(
            "/*__CUE_SCRIPT__*/",
            concat!(
                include_str!("../ui/locale.js"),
                "\n",
                include_str!("../ui/shortcuts.js"),
                "\n",
                include_str!("../ui/caption-models.js"),
                "\n",
                include_str!("../ui/translation-picker.js"),
                "\n",
                include_str!("../ui/welcome.js"),
                "\n",
                include_str!("../ui/caption-render.js"),
                "\n",
                include_str!("../ui/app.js"),
            ),
        )
}

fn main() {
    match std::env::args_os()
        .nth(1)
        .and_then(|arg| arg.into_string().ok())
        .as_deref()
    {
        Some("--chrome-host") => return chrome::run(std::env::args().nth(2)),
        Some(origin) if origin.starts_with("chrome-extension://") => {
            return chrome::run(Some(origin.to_owned()));
        }
        Some("--model-store") => runtime_process::run_worker(inventory::store::worker),
        Some("--microphone-gate" | "--speaker-worker") => {
            runtime_process::run_worker(speaker_engine::worker)
        }
        Some("--recognizer") => runtime_process::run_worker(recognizer::worker),
        _ => {}
    }
    std::sync::LazyLock::force(&experiments::OPTIONS);
    let mut arguments = std::env::args().skip(1);
    match arguments.next().as_deref() {
        Some(command @ ("--activate-installed" | "--benchmark-installed")) => {
            let result = arguments
                .next()
                .ok_or("Provide the installed model profile ID.".to_owned())
                .and_then(|id| {
                    setup::check_installed(
                        &id,
                        command == "--activate-installed",
                        arguments.collect(),
                    )
                });
            match result {
                Ok(job) => println!("{job}"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(2);
                }
            }
            return;
        }
        #[cfg(any(windows, target_os = "linux"))]
        Some("--check-window") => {
            let (events, _inbox) = mpsc::channel();
            #[cfg(windows)]
            if let Err(reason) = platform::check_bundle(false) {
                eprintln!("{reason}");
                std::process::exit(1);
            }
            if let Err(reason) = platform::run_window(events, true) {
                eprintln!("{reason}");
                std::process::exit(1);
            }
            return;
        }
        Some("--model-report") => {
            match setup::report(arguments.collect()) {
                Ok(report) => println!("{report}"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(2)
                }
            }
            return;
        }
        Some("--probe-asr") => {
            if let Err(e) = asr_probe::run(arguments.collect()) {
                eprintln!("{e}");
                std::process::exit(2);
            }
            return;
        }
        Some("--model-status") => {
            let models = Models::new();
            let (hy, ready) = models.capabilities();
            println!("Hy-MT3: {hy}\n{}: {ready}", models.asr_name());
            return;
        }
        Some("--check-local-translation") => {
            match korean(Models::new().translate(SAMPLE, &[])) {
                Ok(text) => println!("{text}"),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            }
            return;
        }
        Some("--replay-pcm") => {
            let result = arguments
                .next()
                .ok_or(
                    "Usage: CueThread --replay-pcm <headerless 16 kHz mono S16LE file>".to_owned(),
                )
                .and_then(|path| eval_replay::replay(Path::new(&path)));
            if let Err(error) = result {
                eprintln!("{error}");
                std::process::exit(2);
            }
            return;
        }
        Some("--eval-meeting") => {
            if let Err(error) = eval_replay::run(arguments.collect()) {
                eprintln!("{error}");
                std::process::exit(2);
            }
            return;
        }
        Some("--eval-translate") => {
            if let Err(error) = eval_replay::translate_reference(arguments.collect()) {
                eprintln!("{error}");
                std::process::exit(2);
            }
            return;
        }
        _ => {}
    }
    #[cfg(all(windows, not(debug_assertions)))]
    if let Err(reason) = platform::check_bundle(true) {
        platform::launch_error(reason);
    }
    let _catalog_session = catalog::approved::on_launch();
    let (events, inbox) = mpsc::channel();
    let app_events = events.clone();
    let state = thread::spawn(move || event_loop(inbox, app_events));
    platform::run(events.clone());
    let _ = events.send(Event::Shutdown);
    let _ = state.join();
}

fn event_loop(inbox: Receiver<Event>, events: Sender<Event>) {
    let probe = Models::new();
    let (mut app, workers) = App::launch(
        &events,
        Arc::new(capture::Native),
        probe.worker_models(),
        probe.worker_models(),
        probe,
        false,
    );
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    {
        app.pipeline.direct_wake = Some(events.clone());
    }
    app.pipeline.ptt.load(storage::data_dir());
    app.pipeline.chooser.load(storage::data_dir());
    #[cfg(feature = "private-cli")]
    app.pipeline.chooser.external.install(events.clone());
    // CLI evaluations use only their explicit environment, never the UI preference.
    {
        #[cfg(target_os = "macos")]
        let system = Some(if platform::prefers_korean() {
            recognition::Language::Ko
        } else {
            recognition::Language::En
        });
        #[cfg(not(target_os = "macos"))]
        let system = None;
        app.language = Some(recognition::LanguagePreference::load_with_system(
            storage::data_dir(),
            std::env::var("CUETHREAD_BILINGUAL").as_deref() == Ok("1"),
            system,
        ));
    }
    let (library, wait_library) = session_store::start(events.clone());
    app.library.commands = Some(library);
    #[cfg(target_os = "macos")]
    {
        app.library.recording_default = platform::recording_default();
        app.library.recovery = session_store::recoverable();
    }
    app.library.show = true;
    app.launch_setup("scan", String::new(), None, &events);
    let mut last_ui = Instant::now() - TICK;
    let mut usage = setup::performance::Tracker::default();
    loop {
        let wait = if app.dirty || app.library.playing() || app.pipeline.phase.session_active() {
            frame_wait(
                app.window_ready && app.dirty,
                last_ui.elapsed(),
                app.pipeline.direct_active(),
            )
        } else {
            Duration::from_secs(5)
        };
        let event = match inbox.recv_timeout(wait) {
            Ok(Event::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(event) => Some(event),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        };
        let now = Instant::now();
        // Publish press/release edges immediately, even if a caption update
        // was just drawn. A short hold must not disappear between UI ticks.
        let mic_edge = matches!(event, Some(Event::Ui(Request::PttHeld { .. })));
        if let Some(event) = event {
            app.handle(event, &events, now);
        }
        let _ = app.pump(now);
        app.dirty |= app.sharing.tick(&app.pipeline);
        let context = app.performance_context();
        if let Some(observation) = usage.observe(&app.pipeline, context) {
            app.setup.pending = Some(observation);
        }
        if app.needs_performance_scan(context) {
            app.launch_setup("scan", String::new(), None, &events);
        }
        if let Some(id) = app.setup.next_transfer(&app.pipeline, now, &events) {
            app.model_view.installing = true;
            app.launch_setup("resume_download", id, None, &events);
        }
        if app.window_ready
            && app.dirty
            && (mic_edge
                || frame_wait(
                    true,
                    now.duration_since(last_ui),
                    app.pipeline.direct_active(),
                )
                .is_zero())
        {
            app.show(now);
            last_ui = now;
        }
    }
    app.shutdown(workers);
    let _ = wait_library.join();
}

impl App {
    // The desktop and paced replay must share channel capacities, worker lifecycle
    // and the same capture instance for recognition and speaker attribution.
    fn launch(
        events: &Sender<Event>,
        capture: Arc<dyn capture::Capture>,
        asr_models: Models,
        translation_models: Models,
        model_probe: Models,
        measure_decodes: bool,
    ) -> (Self, [Receiver<()>; 3]) {
        let (asr, audio_jobs) = mpsc::channel::<AsrCommand>();
        let (translator, translation_jobs) = mpsc::channel::<TranslationCommand>();
        let (speaker, speaker_jobs) = mpsc::sync_channel(6);
        let (asr_done, wait_asr) = mpsc::channel();
        let (translation_done, wait_translation) = mpsc::channel();
        let (speaker_done, wait_speaker) = mpsc::channel();
        let active = Arc::new(AtomicU64::new(0));
        let app = App::new(
            Arc::clone(&active),
            asr,
            translator,
            speaker,
            Arc::clone(&capture),
            model_probe,
        );

        let asr_active = Arc::clone(&active);
        let asr_events = events.clone();
        thread::spawn(move || {
            live::run(
                asr_models,
                audio_jobs,
                asr_events,
                asr_active,
                measure_decodes,
                capture.as_ref(),
            );
            let _ = asr_done.send(());
        });

        let translation_active = Arc::clone(&active);
        let translation_events = events.clone();
        thread::spawn(move || {
            translate(
                translation_models,
                translation_jobs,
                translation_events,
                translation_active,
            );
            let _ = translation_done.send(());
        });
        let speaker_active = Arc::clone(&active);
        let speaker_events = events.clone();
        thread::spawn(move || {
            speakers::run(speaker_jobs, speaker_events, speaker_active);
            let _ = speaker_done.send(());
        });
        (app, [wait_asr, wait_translation, wait_speaker])
    }

    fn shutdown(mut self, workers: [Receiver<()>; 3]) {
        #[cfg(target_os = "macos")]
        self.finish_recording_before_close(Instant::now());
        self.pipeline.end(Phase::Stopped, Instant::now());
        self.setup.shutdown();
        // Close the command queues before waiting for model calls to unwind.
        drop(self);
        for done in workers {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
    }

    fn new(
        active: Arc<AtomicU64>,
        asr: Sender<AsrCommand>,
        translator: Sender<TranslationCommand>,
        speaker_jobs: SyncSender<speakers::Command>,
        capture: Arc<dyn capture::Capture>,
        model_probe: Models,
    ) -> Self {
        Self {
            chrome: None,
            sharing: share::Sharing::default(),
            pipeline: Pipeline::new(active, asr, translator, speaker_jobs, capture),
            setup: setup::Manager::default(),
            model_probe,
            vocabulary_update: None,
            applied_vocabulary: None,
            language: None,
            model_view: ModelView::default(),
            dirty: true,
            window_ready: false,
            library: LibraryState::default(),
        }
    }

    fn pump(&mut self, now: Instant) -> Option<TranslationDispatch> {
        #[cfg(target_os = "macos")]
        self.media_tick(now);
        let dispatch = self.pipeline.pump(now);
        #[cfg(target_os = "macos")]
        if !self.pipeline.phase.session_active() {
            self.library.audio.finish(&self.pipeline);
        }
        self.dirty |= std::mem::take(&mut self.pipeline.changed);
        dispatch
    }

    fn performance_context(&self) -> setup::performance::Context {
        let settings = self
            .language
            .as_ref()
            .map(|l| l.settings)
            .unwrap_or_default();
        setup::performance::Context {
            target: settings.target,
            recognition: settings.recognition,
            inputs: self
                .pipeline
                .inputs
                .iter()
                .filter(|lane| lane.enabled)
                .count()
                .max(1) as u8,
            speaker: self.model_view.details["speaker_enabled"] == true,
        }
    }

    fn route_changed(&self) -> bool {
        let current = self.performance_context();
        current.target != self.setup.context.target
            || current.recognition != self.setup.context.recognition
    }

    // A transfer can hold the worker slot before the new direction's scan
    // starts. Keep pause/cancel available while guarding only session start.
    fn route_check_pending(&self) -> bool {
        self.setup.scanning() || (self.setup.busy && self.route_changed())
    }

    fn launch_setup(
        &mut self,
        action: &'static str,
        id: String,
        token: Option<String>,
        events: &Sender<Event>,
    ) {
        if !self.setup.busy {
            let context = self.performance_context();
            if !self.setup.matches(context, &self.pipeline.chooser) {
                self.model_view.invalidate_advice();
            }
            self.setup.bind(context, &self.pipeline.chooser);
            self.model_view.advice_invalid = false;
            self.model_view.begin_setup(action, &id);
            self.setup.launch(
                action,
                id,
                token,
                events.clone(),
                self.model_probe.worker_models(),
            );
        }
    }

    fn needs_performance_scan(&mut self, context: setup::performance::Context) -> bool {
        let stale = !self.setup.matches(context, &self.pipeline.chooser);
        if stale {
            self.model_view.invalidate_advice();
        }
        !self.setup.busy
            && !self.pipeline.phase.session_active()
            && (stale || self.model_view.advice_invalid || self.setup.pending.is_some())
    }

    fn can_save(&self) -> bool {
        self.library.commands.is_some()
            && self.library.selected.is_none()
            && matches!(self.pipeline.phase, Phase::Stopped | Phase::Error)
            && (self.pipeline.captions.has_archive_content() || self.library.audio_bytes() > 0)
    }

    fn library_request(&mut self, command: session_store::Command) {
        self.library.message.clear();
        self.library.busy = self
            .library
            .commands
            .as_ref()
            .is_some_and(|sender| sender.send(command).is_ok());
        if !self.library.busy {
            self.library.message = "번역 기록을 열 수 없습니다. 앱을 다시 실행해 주세요.".into();
        }
    }

    fn navigate_captions(&mut self, action: captions::HistoryAction) {
        if let Some(record) = self.library.selected.as_mut() {
            record.navigate(action);
        } else {
            self.pipeline.captions.navigate(action);
        }
    }

    fn clear_model_issue(&mut self) {
        if self.model_view.hy
            && self.model_view.qwen
            && !self.model_view.unsupported
            && !self.model_view.retest_required
            && matches!(self.pipeline.capture_issue, Some(("models", _)))
        {
            self.pipeline.phase = Phase::Idle;
            self.pipeline.capture_issue = None;
            self.pipeline.status = "모델을 사용할 수 있습니다.".into();
        }
    }

    fn manage_models(
        &mut self,
        action: &'static str,
        id: &str,
        confirmation: Option<&str>,
        include_speaker: bool,
        events: &Sender<Event>,
    ) {
        if !catalog::allows(action, id) {
            return;
        }
        let Some(action) =
            self.model_view
                .checked_action(action, id, self.pipeline.chooser.local_profile())
        else {
            self.dirty = true;
            return;
        };
        let profile = if matches!(action, "clear" | "clear_partials" | "remove_components") {
            ""
        } else {
            id
        };
        if action == "pause" || (action == "cancel" && self.setup.busy) {
            self.setup.interrupt(id, action == "cancel");
        } else if self.setup.busy {
            return;
        } else if action == "download"
            || (action == "resume" && self.model_view.details["job"]["action"] == "download")
        {
            self.setup
                .stage(id.into(), events.clone(), action == "resume");
            self.model_view.details["job"] = serde_json::json!({"id":id,"stage":"downloading","action":"download","message":"다운로드 준비 중"});
        } else if action == "cancel" && self.model_view.details["job"]["action"] == "download" {
            self.setup.cancel_staged(id.into(), events.clone());
        } else if self.pipeline.phase.session_active() {
            self.model_view.details["job"] = serde_json::json!({
                "id":profile, "stage":"error", "message":"번역을 마친 뒤 모델을 관리할 수 있습니다."
            });
        } else {
            self.model_view.installing = true;
            let stage = if matches!(action, "install" | "trial" | "download" | "resume") {
                "downloading"
            } else {
                "verifying"
            };
            let intent =
                if action == "resume" && self.model_view.details["job"]["action"] == "trial" {
                    "trial"
                } else {
                    action
                };
            self.model_view.details["job"] = serde_json::json!({
                "id":profile, "stage":stage, "action":intent, "message":"모델 파일 확인 중"
            });
            self.launch_setup(
                if action == "resume" && intent == "trial" {
                    "resume_trial"
                } else if action == "install"
                    && id != "speaker"
                    && include_speaker
                    && self.model_view.details["speaker_offer"] == true
                {
                    "install_with_speaker"
                } else {
                    action
                },
                id.into(),
                confirmation.map(str::to_owned),
                events,
            );
        }
        self.dirty = true;
    }

    fn handle(&mut self, event: Event, events: &Sender<Event>, now: Instant) {
        #[cfg(target_os = "macos")]
        if self.media_event(&event) {
            return;
        }
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        if self.pipeline.direct_active()
            && matches!(
                &event,
                Event::Ui(
                    Request::SelectTranslation(_)
                        | Request::ToggleSystem
                        | Request::ToggleMicrophone
                        | Request::SetMicrophoneMode { .. }
                        | Request::PttHeld { .. }
                        | Request::ReviewTranslation { .. }
                        | Request::RetrySystem
                        | Request::RetryMicrophone
                )
            )
        {
            return;
        }
        if let Event::Ui(request) = &event
            && let Some((action, id, confirmation)) = request.model_action()
        {
            let include = matches!(
                request,
                Request::InstallModels {
                    include_speaker: true,
                    ..
                }
            );
            self.manage_models(action, id, confirmation, include, events);
            return;
        }
        match event {
            Event::Ui(Request::DismissPending { token }) => {
                let job = &self.model_view.details["job"];
                if !self.setup.busy
                    && !self.pipeline.phase.session_active()
                    && job["stage"] == "paused"
                    && job["action"] == "orphan"
                    && catalog::is_confirmation_token(&token)
                    && job["dismiss_token"] == token
                {
                    self.launch_setup("dismiss_pending", String::new(), Some(token), events);
                }
            }
            Event::Ui(Request::PreviewModelRemoval { keys }) => {
                if !self.setup.busy
                    && !self.pipeline.phase.session_active()
                    && self.model_view.details["job"]["stage"] != "paused"
                {
                    self.model_view.details["removal_preview"] = self
                        .model_view
                        .removal_preview(&keys, self.pipeline.chooser.local_profile())
                        .unwrap_or_default();
                }
            }
            Event::Ui(Request::RemoveModelComponents { keys, token }) => {
                if self.setup.busy
                    || self.pipeline.phase.session_active()
                    || self.model_view.details["job"]["stage"] == "paused"
                {
                    return;
                }
                if self.model_view.confirm_removal(
                    &keys,
                    &token,
                    self.pipeline.chooser.local_profile(),
                ) {
                    self.manage_models(
                        "remove_components",
                        &keys.join(","),
                        Some(&token),
                        false,
                        events,
                    );
                } else {
                    self.model_view.details["job"] = serde_json::json!({
                        "stage":"error", "action":"remove_components",
                        "message":"설치 상태가 바뀌었습니다. 삭제할 모델을 다시 확인하세요."
                    });
                }
            }
            Event::Ui(Request::Ready) => {
                // WebKit can replace the page while it is capturing a binding.
                self.pipeline.edit_ptt(false);
                self.window_ready = true;
                let loaded = self
                    .applied_vocabulary
                    .clone()
                    .map(Ok)
                    .unwrap_or_else(recognition::Vocabulary::load);
                self.update_vocabulary(loaded, false);
            }
            Event::Ui(Request::SetLanguage(settings)) => {
                if let Some(pref) = &mut self.language {
                    pref.update(
                        settings,
                        self.pipeline.phase.session_active() || self.model_view.changing_pair,
                    );
                    #[cfg(feature = "private-cli")]
                    if pref.settings.target == recognition::Language::En {
                        self.pipeline.chooser.external.reset_session();
                    }
                }
            }
            Event::Ui(Request::SetBilingual { enabled }) => {
                if !self.pipeline.phase.session_active()
                    && !self.model_view.changing_pair
                    && let Some(language) = &mut self.language
                {
                    language.save(enabled);
                }
            }
            Event::Ui(Request::SetSpeakerLabels { enabled })
                if !self.pipeline.phase.session_active()
                    && !self.setup.busy
                    && self.model_view.details["speaker_profile"]["installed"] == true
                    && self.model_view.details["speaker_profile"]["needs_retry"] != true
                    && self.model_view.details["speaker_enabled"] != enabled =>
            {
                let action = if enabled { "speaker_on" } else { "speaker_off" };
                self.model_view.details["job"] =
                    serde_json::json!({"id":"speaker","action":action,"stage":"idle"});
                self.launch_setup(action, String::new(), None, events);
            }
            Event::Ui(Request::SaveVocabulary { vocabulary }) => {
                let saved = if self.pipeline.phase.session_active() {
                    Err("번역을 마친 뒤 용어집을 변경하세요.")
                } else {
                    vocabulary.save().map(|_| vocabulary)
                };
                self.update_vocabulary(saved, true);
            }
            Event::Ui(Request::PrepareSession)
                if self.library.show && !self.library.busy && !self.can_save() =>
            {
                #[cfg(target_os = "macos")]
                self.library.audio.prepare(self.library.recording_default);
                self.library.show = false;
                self.library.selected = None;
                self.library.message.clear();
                self.pipeline.phase = Phase::Idle;
            }
            Event::Ui(Request::OpenLibrary)
                if !self.pipeline.phase.session_active() && !self.library.busy =>
            {
                self.pipeline.chooser.reset_session();
                self.library.show = true;
                self.library.selected = None;
                self.library.message.clear();
            }
            Event::Ui(Request::SaveSession { title }) if self.can_save() && !self.library.busy => {
                #[cfg(feature = "private-cli")]
                if self.pipeline.chooser.external.reviewing() {
                    self.library.message =
                        "재번역이 끝난 뒤 저장하거나 ‘재번역 끄기’를 눌러 중단하세요.".into();
                    self.dirty = true;
                    return;
                }
                self.pipeline.chooser.reset_session();
                self.library_request(session_store::Command::Save(session_store::Save {
                    target: self.pipeline.target,
                    id: self.library.draft.id.clone(),
                    title,
                    created_at_ms: self.library.draft.created_at_ms,
                    elapsed_ms: self.pipeline.elapsed_ms,
                    captions: self.pipeline.captions.archive(),
                    #[cfg(target_os = "macos")]
                    include_audio: self.library.audio.included,
                    #[cfg(not(target_os = "macos"))]
                    include_audio: false,
                }));
            }
            Event::Ui(Request::OpenSession { id })
                if self.library.show && !self.library.busy && !self.can_save() =>
            {
                self.pipeline.chooser.reset_session();
                self.library_request(session_store::Command::Open(id));
            }
            Event::Ui(Request::RevealSession) if !self.library.busy => {
                if let Some(record) = &self.library.selected {
                    self.library_request(session_store::Command::Reveal(record.meta.id.clone()));
                }
            }
            Event::Ui(Request::TrashSession { id })
                if !self.pipeline.phase.session_active()
                    && !self.library.busy
                    && (self.library.show
                        || self
                            .library
                            .selected
                            .as_ref()
                            .is_some_and(|record| record.meta.id == id)) =>
            {
                self.library_request(session_store::Command::Trash(id));
            }
            Event::Library(change) => {
                if matches!(change, session_store::Change::Saved(Ok(_))) {
                    self.cancel_to_home(now);
                }
                self.library.apply(change);
            }
            Event::Ui(Request::Start)
                if !self.pipeline.phase.session_active()
                    && !self.library.show
                    && self.library.selected.is_none()
                    && !self.library.busy
                    && !self.can_save() =>
            {
                self.start(now);
            }
            Event::Ui(Request::Stop)
                if matches!(self.pipeline.phase, Phase::Starting | Phase::Live) =>
            {
                self.pipeline.begin_finish(now);
            }
            Event::Ui(Request::CancelToHome) if !self.library.busy => {
                self.cancel_to_home(now);
            }
            Event::Ui(Request::RetrySystem) => self.pipeline.retry_input(InputSource::System),
            Event::Ui(Request::RetryMicrophone) => {
                self.pipeline.retry_input(InputSource::Microphone)
            }
            Event::Ui(Request::PinTranslation { id }) => self.pipeline.chooser.pin(id),
            Event::Ui(Request::SelectTranslation(selection)) => {
                #[cfg(all(feature = "private-cli", target_os = "macos"))]
                if selection.id == chooser::CODEX_LIVE {
                    if !self.pipeline.phase.session_active()
                        && !self.library.busy
                        && !self.can_save()
                        && self.library.selected.is_none()
                        && !self.model_view.installing
                        && self.model_view.hy
                        && self.model_view.qwen
                    {
                        self.pipeline.chooser.select_live(&selection);
                        self.dirty = true;
                    }
                    return;
                }
                // Revocation must work even while a scan or install makes
                // the local picker temporarily unavailable.
                #[cfg(feature = "private-cli")]
                if selection.id.starts_with("local:") {
                    self.pipeline.chooser.external.return_local();
                    #[cfg(target_os = "macos")]
                    if self.pipeline.chooser.live_selected {
                        self.pipeline.chooser.reset_session();
                        self.dirty = true;
                    }
                } else if self
                    .language
                    .as_ref()
                    .is_some_and(|l| l.settings.target == recognition::Language::En)
                    || self.pipeline.target == recognition::Language::En
                        && self.pipeline.phase != Phase::Idle
                    || selection.automatic
                        && !matches!(
                            self.pipeline.phase,
                            Phase::Idle | Phase::Starting | Phase::Live
                        )
                {
                    return;
                }
                if !self.model_view.installing
                    && self.model_view.hy
                    && self.model_view.qwen
                    && self.pipeline.phase != Phase::Finishing
                    && !self.library.busy
                    && self.library.selected.is_none()
                {
                    let local = self.pipeline.chooser.changing_local(&selection);
                    // A download can delay the scan for a new language route.
                    if local.is_some() && self.route_check_pending() {
                        self.dirty = true;
                        return;
                    }
                    let _guard = match self.setup.guard_local_change(local) {
                        Ok(lock) => lock,
                        Err(message) => {
                            self.pipeline.chooser.warn(message);
                            self.model_view.invalidate_advice();
                            self.dirty = true;
                            return;
                        }
                    };
                    self.pipeline.choose_translation(selection, now);
                    self.pipeline
                        .chooser
                        .sync_comparison(&mut self.model_view.details);
                }
            }
            #[cfg(all(feature = "private-cli", target_os = "macos"))]
            Event::Ui(Request::RefreshTranslationProviders) => {
                self.pipeline.chooser.live_check = None;
                self.pipeline.chooser.external.refresh(events);
            }
            #[cfg(all(feature = "private-cli", target_os = "macos"))]
            Event::TranslationProviders(inventory) => {
                self.pipeline.chooser.external.scanned(inventory);
            }
            #[cfg(feature = "private-cli")]
            Event::Ui(Request::ConnectTranslation { provider, enabled }) => {
                self.pipeline.chooser.external.connect(&provider, enabled);
            }
            #[cfg(feature = "private-cli")]
            Event::Ui(Request::ReviewTranslation {
                id,
                caption,
                version,
                confirmed,
            }) => {
                if self.pipeline.target == recognition::Language::Ko
                    && !self.library.busy
                    && !self.library.show
                    && self.library.selected.is_none()
                    && matches!(
                        self.pipeline.phase,
                        Phase::Live | Phase::Stopped | Phase::Error
                    )
                    && let Ok(caption) = caption.parse()
                    && let Ok(version) = version.parse()
                {
                    self.pipeline.chooser.external.review(
                        &self.pipeline.captions,
                        &id,
                        caption,
                        version,
                        confirmed,
                    );
                }
            }
            #[cfg(feature = "private-cli")]
            Event::External(reply) => self
                .pipeline
                .chooser
                .external
                .handle(reply, &mut self.pipeline.captions),
            Event::Ui(Request::ShareChrome) => self.sharing.toggle(&self.pipeline, now),
            Event::Ui(Request::ToggleSystem) => {
                self.pipeline.toggle_input(InputSource::System, now)
            }
            Event::Ui(Request::ToggleMicrophone) => {
                self.pipeline.toggle_input(InputSource::Microphone, now)
            }
            Event::Ui(Request::SetMicrophoneMode { mode }) => {
                self.pipeline.set_microphone_mode(mode, now)
            }
            Event::Ui(Request::EditPtt { editing }) => self.pipeline.edit_ptt(editing),
            Event::Ui(Request::SetPtt { key, fast }) => self.pipeline.configure_ptt(key, fast),
            Event::Ui(Request::PttHeld {
                session,
                held,
                origin,
            }) => self.pipeline.hold_mic(session, held, origin, now),
            Event::Ui(Request::PttShortcut {
                key,
                scope,
                label,
                reason,
            }) => self.pipeline.ptt.shortcut(key, scope, label, reason),
            Event::Ui(Request::LoadOlderCaptions) => {
                self.navigate_captions(captions::HistoryAction::Older)
            }
            Event::Ui(Request::LoadNewerCaptions) => {
                self.navigate_captions(captions::HistoryAction::Newer)
            }
            Event::Ui(Request::PauseCaptionFollow) => {
                self.navigate_captions(captions::HistoryAction::Pause)
            }
            Event::Ui(Request::ShowLatestCaptions) => {
                self.navigate_captions(captions::HistoryAction::Latest)
            }
            Event::Ui(Request::Refresh) => {
                if !self.pipeline.phase.session_active() && !self.setup.busy {
                    self.launch_setup("scan", String::new(), None, events);
                }
                self.pipeline.retry_translations();
                self.clear_model_issue();
            }
            Event::Ui(
                request @ (Request::ChooseModelFolder { .. } | Request::RestoreModelFolder),
            ) => {
                if !self.setup.busy && !self.pipeline.phase.session_active() {
                    let parent = match request {
                        Request::ChooseModelFolder { parent } => parent,
                        _ => String::new(),
                    };
                    self.model_view.installing = true;
                    self.model_view.details["job"] = serde_json::json!({"stage":"moving","action":"move","message":"모델 파일을 복사하고 확인합니다."});
                    self.launch_setup("move", parent, None, events);
                }
            }
            Event::Ui(Request::RevealModels) => {
                // Only reveal the application-owned location. Never accept a path from the page.
                if let Ok(root) = models::model_root()
                    && root.is_dir()
                    && !root.is_symlink()
                {
                    platform::reveal_record(&root);
                }
            }
            Event::Ui(Request::OpenPermissions) => platform::open_permissions(),
            Event::Ui(Request::OpenMicrophonePermissions) => {
                platform::open_microphone_permissions()
            }
            Event::Ui(Request::ClearPerformance)
                if !self.setup.busy && !self.pipeline.phase.session_active() =>
            {
                self.launch_setup("clear_performance", String::new(), None, events);
            }
            Event::Ui(Request::RefreshModelCatalog)
                if !self.setup.busy && !self.pipeline.phase.session_active() =>
            {
                catalog::approved::refresh();
            }
            Event::Ui(Request::AnalyzeDevice) if !self.setup.busy => {
                self.launch_setup("scan", String::new(), None, events);
            }
            Event::TransferFinished(job, storage) => {
                self.setup.finish_transfer(&job);
                if let Some(scan) = storage {
                    self.model_view.refresh_downloads(scan);
                }
                self.model_view.details["job"] = job;
            }
            Event::InstallUpdate(job) => {
                self.setup.track_progress(&job);
                self.model_view.details["job"] = job;
            }
            Event::SetupFinished(result, ready) => {
                let job = &self.model_view.details["job"];
                let moving = job["action"] == "move" && job["stage"] == "moving";
                let independent = job["action"] == "trial"
                    || job["action"] == "orphan"
                    || job["id"] == "speaker"
                        && !self.model_view.changing_pair
                        && (self.model_view.installing
                            || matches!(
                                job["action"].as_str(),
                                Some("speaker_on" | "speaker_off")
                            ));
                self.setup.busy = false;
                self.model_view.installing = false;
                self.model_view.changing_pair = false;
                // An independent job can fail before the lock or engine probes.
                if let Err(message) = &result
                    && independent
                    && models::model_root().is_ok()
                {
                    let job = &mut self.model_view.details["job"];
                    *job = serde_json::json!({"id":job["id"],"action":job["action"],"stage":"error","message":message});
                    self.model_view.message = message.clone();
                    self.dirty = true;
                    return;
                }
                #[cfg(feature = "private-cli")]
                if result.is_err() || ready != (true, true) {
                    self.pipeline.chooser.external.reset_session();
                }
                match result {
                    Ok(mut details) => {
                        if details["job"]["action"] == "move" {
                            self.model_probe.refresh_root();
                        }
                        // A stale failure must not reset a saved quick pick.
                        // The event loop immediately scans the current route.
                        if self.route_changed() {
                            self.dirty = true;
                            return;
                        }
                        self.setup.context.speaker = details["speaker_enabled"] == true;
                        self.setup.take_checks(&mut details);
                        self.pipeline.chooser.inventory(&details);
                        let pick = self.pipeline.chooser.local_profile();
                        let current =
                            pick.unwrap_or_else(|| details["active"].as_str().unwrap_or_default());
                        let selected = details["profiles"]
                            .as_array()
                            .filter(|_| !current.is_empty())
                            .and_then(|profiles| profiles.iter().find(|p| p["id"] == current));
                        #[cfg(target_os = "macos")]
                        {
                            self.model_view.whisper =
                                selected.is_some_and(|p| p["recognizer_kind"] == "whisper");
                        }
                        let rejected = selected.filter(|_| pick.is_none());
                        self.model_view.retest_required = rejected
                            .is_some_and(|p| p["failed"] == true || p["needs_review"] == true);
                        self.model_view.unsupported =
                            rejected.is_some_and(|p| p["suitability"] == "unsupported");
                        if details["assessed"] == current {
                            self.setup.bind(self.setup.context, &self.pipeline.chooser);
                        }
                        self.pipeline.chooser.sync_comparison(&mut details);
                        self.model_view.details = details;
                        self.model_view.advice_invalid = false;
                    }
                    Err(message) => {
                        if models::model_root().is_err() {
                            self.model_view.details["custom_folder"] = true.into();
                            self.model_view.details["model_folder"] = "연결 끊김".into();
                        }
                        self.model_view.details["job"] =
                            serde_json::json!({"stage":"error","message":message});
                        if moving {
                            self.model_view.details["job"]["action"] = "move".into();
                        }
                        self.model_view.details["reason"] = serde_json::json!(message);
                    }
                }
                self.model_view.message = self.model_view.details["job"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .into();
                (self.model_view.hy, self.model_view.qwen) = ready;
                self.clear_model_issue();
            }
            other => {
                let ready = self.window_ready;
                self.pipeline.handle(other, now, |source, peak| {
                    if ready {
                        platform::show(
                            serde_json::json!({"meter": source, "peak": peak}).to_string(),
                        );
                    }
                });
                self.dirty |= std::mem::take(&mut self.pipeline.changed);
                return;
            }
        }
        self.dirty = true;
    }

    fn start(&mut self, now: Instant) {
        if self.model_view.installing || self.route_check_pending() {
            self.pipeline.status = "모델 작업을 마친 뒤 번역을 시작하세요.".into();
            return;
        }
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        if self.pipeline.chooser.live_selected
            && (self
                .pipeline
                .inputs
                .iter()
                .filter(|lane| lane.enabled)
                .count()
                != 1
                || self.pipeline.microphone_mode() == pipeline::ptt::Mode::Hold)
        {
            self.pipeline.status =
                "Codex Live에서는 시스템 소리 또는 항상 켜진 마이크 중 하나만 선택하세요.".into();
            return;
        }
        if !self.pipeline.inputs.iter().any(|lane| lane.enabled) {
            self.pipeline.status = "시스템 소리나 마이크를 켜세요.".into();
            return;
        }
        if self.model_view.unsupported
            || self.model_view.retest_required
            || !self.model_view.hy
            || !self.model_view.qwen
        {
            self.pipeline.phase = Phase::Error;
            let message = if self.model_view.unsupported {
                "다음 번역을 시작하려면 다른 구성을 선택하세요."
            } else if self.model_view.retest_required {
                "현재 구성을 다시 검사하거나 다른 구성을 선택하세요."
            } else {
                "상단의 모델 버튼을 눌러 설치 상태를 확인하세요."
            };
            self.pipeline.status = message.into();
            self.pipeline.capture_issue = Some(("models", message.into()));
            return;
        }
        if let Err(message) = self.setup.check_start(&self.pipeline.chooser) {
            self.model_view.invalidate_advice();
            self.pipeline.chooser.warn(message.clone());
            self.pipeline.status = message;
            return;
        }
        if self.library.commands.is_some() {
            self.library.draft = session_store::Draft::start();
        }
        let settings = self
            .language
            .as_ref()
            .map(|l| l.settings)
            .unwrap_or_default();
        // The glossary belongs to the English-to-Korean profile. Reset ASR
        // hints on entry to other profiles and restore them on return.
        if let Some(v) = self.applied_vocabulary.as_ref().filter(|v| v.enabled) {
            let hints = if settings.target == recognition::Language::Ko
                && settings.recognition != recognition::RecognitionMode::Ko
            {
                v.clone()
            } else {
                recognition::Vocabulary::default()
            };
            let _ = self.pipeline.asr.send(AsrCommand::Vocabulary(hints));
        }
        self.pipeline.target = settings.target;
        self.pipeline.fixed_korean = settings.recognition == recognition::RecognitionMode::Ko;
        self.pipeline.speaker_enabled = self.model_view.details["speaker_enabled"] == true;
        #[cfg(target_os = "macos")]
        {
            self.pipeline.defer_translation_warmup = self.model_view.whisper;
        }
        self.pipeline.start(
            now,
            settings.recognition == recognition::RecognitionMode::Auto,
        );
        #[cfg(target_os = "macos")]
        if self.library.commands.is_some() {
            self.library
                .audio
                .start(&self.library.draft, &self.pipeline);
        }
    }

    fn cancel_to_home(&mut self, now: Instant) {
        #[cfg(target_os = "macos")]
        {
            self.finish_recording_before_close(now);
            let id = &self.library.draft.id;
            if self.library.audio.has_draft()
                && !id.is_empty()
                && session_store::discard_draft(id).is_err()
            {
                self.pipeline.end(Phase::Stopped, now);
                self.library.message =
                    "임시 녹음을 정리하지 못했습니다. 폴더 권한을 확인하세요.".into();
                return;
            }
            self.library.audio = media::Audio::default();
            self.library.draft = session_store::Draft::default();
        }
        self.pipeline.reset(now);
        self.library.selected = None;
        self.library.show = self.library.commands.is_some();
        self.library.message.clear();
    }

    fn refresh(&mut self) {
        (self.model_view.hy, self.model_view.qwen) = self.model_probe.capabilities();
        #[cfg(target_os = "macos")]
        {
            self.model_view.whisper = self.model_view.qwen && self.model_probe.whisper_selected();
        }
    }

    fn update_vocabulary(
        &mut self,
        result: Result<recognition::Vocabulary, &'static str>,
        saved: bool,
    ) {
        self.vocabulary_update = Some(match result {
            Ok(v) => {
                if !self.pipeline.phase.session_active() {
                    self.applied_vocabulary = Some(v.clone());
                    let _ = self.pipeline.asr.send(AsrCommand::Vocabulary(v.clone()));
                    let _ = self
                        .pipeline
                        .translator
                        .send(TranslationCommand::Vocabulary(v.clone()));
                }
                serde_json::json!({"value":v,"saved":saved,"asr_supported":cfg!(target_os="macos")})
            }
            Err(message) => serde_json::json!({"error":message,"saved":false}),
        });
    }

    fn show(&mut self, now: Instant) {
        let (action, notice_message) = self
            .pipeline
            .capture_issue
            .as_ref()
            .or_else(|| {
                self.pipeline
                    .inputs
                    .iter()
                    .filter_map(|lane| lane.issue.as_ref())
                    .find(|(action, _)| !action.is_empty())
            })
            .or_else(|| {
                self.pipeline
                    .inputs
                    .iter()
                    .find_map(|lane| lane.issue.as_ref())
            })
            .map(|(action, message)| (*action, message.as_str()))
            .or_else(|| {
                self.pipeline
                    .translation_error()
                    .map(|message| ("retry_translation", message))
            })
            .or_else(|| {
                if self.pipeline.phase != Phase::Stopped || self.pipeline.stop_timed_out {
                    return None;
                }
                self.pipeline.lag_warning().map(|stage| {
                    (
                        "lag",
                        if stage == "recognition" {
                            "인식 대기가 길어졌습니다. 다음 번역에 사용할 모델을 비교해 보세요."
                        } else {
                            "최근 사용 시 번역이 늦었습니다."
                        },
                    )
                })
            })
            .unwrap_or(("", ""));
        let (caption_data, history, phase, elapsed_ms) =
            if let Some(record) = &self.library.selected {
                let (captions, history) = record.page();
                (
                    serde_json::json!(captions),
                    history,
                    Phase::Stopped,
                    record.meta.elapsed_ms,
                )
            } else if self.library.show {
                (
                    serde_json::json!([]),
                    serde_json::json!({"following": true}),
                    self.pipeline.phase,
                    self.pipeline.elapsed(now),
                )
            } else {
                let (captions, history) = self.pipeline.captions.history_page();
                (
                    serde_json::json!(captions),
                    serde_json::json!(history),
                    self.pipeline.phase,
                    self.pipeline.elapsed(now),
                )
            };
        let mut snapshot = serde_json::json!({
            "chrome": self.chrome,
            "chrome_share": self.chrome.is_none().then(|| self.sharing.state(&self.pipeline)).flatten(),
            "phase": phase,
            "status": self.pipeline.status,
            "action": action,
            "notice_message": notice_message,
            "elapsed_ms": elapsed_ms,
            "models": self.model_view,
            "language": self.language,
            "caption_target": self.library.selected.as_ref().map_or(self.pipeline.target, |record|record.meta.target),
            "ptt": self.pipeline.ptt_view(),
            "translations": self.pipeline.chooser.view(),
            "inputs": { "system": self.pipeline.inputs[0], "microphone": self.pipeline.inputs[1] },
            "speaker_notice": self.pipeline.speaker_notice,
            "library": {
                "show": self.library.show,
                "sessions": if self.library.show { self.library.sessions.as_slice() } else { &[] },
                "selected": self.library.selected.as_ref().map(|record| &record.meta),
                "message": self.library.message,
                "busy": self.library.busy,
                "can_save": self.can_save(),
            },
        });
        // The page is already a JSON value. Move it into the snapshot instead
        // of serializing all of its caption strings through json! again.
        snapshot["models"]["scanning"] =
            (self.setup.scanning() && !self.model_view.installing).into();
        snapshot["models"]["route_pending"] = self.route_check_pending().into();
        #[cfg(target_os = "macos")]
        {
            if self.chrome.is_none() {
                snapshot["library"]["audio"] = self.library.audio.view(
                    !self.library.recovery.is_empty(),
                    self.library.recording_default,
                );
            }
        }
        snapshot["captions"] = caption_data;
        snapshot["history"] = history;
        if let Some(change) = self.vocabulary_update.take() {
            snapshot["vocabulary"] = change;
        }
        platform::show(snapshot.to_string());
        self.dirty = false;
    }
}

#[cfg(test)]
#[path = "tests/main.rs"]
mod tests;
