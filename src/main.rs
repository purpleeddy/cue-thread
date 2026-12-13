#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod asr_probe;
mod captions;
mod device;
mod eval_replay;
#[cfg(windows)]
mod job;
mod live;
mod models;
#[cfg(target_os = "macos")]
mod platform;
#[cfg(not(target_os = "macos"))]
#[path = "desktop.rs"]
mod platform;
mod recognition;
mod sentences;
mod session_store;
mod setup;
mod speaker_engine;
mod speakers;
mod storage;

use std::{
    cell::RefCell,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use captions::{AudioEvent, Captions, ContextTurn, TranslationDiagnostics, Work};
use live::{AsrCommand, AsrEvent, AudioFeed, InputSource};
use models::Models;
use sentences::{Piece, SentenceAssembler};
use serde::{Deserialize, Serialize};

const TICK: Duration = Duration::from_millis(40);
const PCM_TIMEOUT: Duration = Duration::from_secs(3);
const ASR_BACKLOG_MS: i64 = 2_000;
const FINISH_TIMEOUT: Duration =
    Duration::from_secs(if cfg!(target_os = "macos") { 5 } else { 15 });
const COLD_FINISH_TIMEOUT: Duration =
    Duration::from_secs(if cfg!(target_os = "macos") { 12 } else { 45 });
const SAMPLE: &str = "This is the story of a young woman who married an older man for security, but unexpectedly found true love.";

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Request {
    SaveVocabulary { vocabulary: recognition::Vocabulary },
    Ready,
    Start,
    Stop,
    CancelToHome,
    ToggleSystem,
    ToggleMicrophone,
    RetrySystem,
    RetryMicrophone,
    LoadOlderCaptions,
    LoadNewerCaptions,
    PauseCaptionFollow,
    ShowLatestCaptions,
    InstallModels { id: String },
    PauseInstall { id: String },
    ResumeInstall { id: String },
    CancelInstall { id: String },
    VerifyModels { id: String },
    BenchmarkModels { id: String },
    ActivateProfile { id: String },
    RemoveProfile { id: String },
    AnalyzeDevice,
    OpenPermissions,
    OpenMicrophonePermissions,
    Refresh,
    PrepareSession,
    OpenLibrary,
    SaveSession { title: String },
    OpenSession { id: String },
    RevealSession,
    TrashSession { id: String },
}

enum Event {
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
    InstallUpdate(serde_json::Value),
    SetupFinished(Result<serde_json::Value, String>, (bool, bool)),
    Library(session_store::Change),
    Evaluation(eval_replay::Signal),
    Shutdown,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Idle,
    Starting,
    Live,
    Finishing,
    Stopped,
    Error,
}

impl Phase {
    fn session_active(self) -> bool {
        matches!(self, Self::Starting | Self::Live | Self::Finishing)
    }

    fn processes_audio(self) -> bool {
        matches!(self, Self::Live | Self::Finishing)
    }
}

#[derive(Default, Serialize)]
struct ModelView {
    hy: bool,
    qwen: bool,
    installing: bool,
    #[serde(flatten)]
    details: serde_json::Value,
    message: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum InputPhase {
    Off,
    Ready,
    Starting,
    Active,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum InputSignal {
    Waiting,
    Quiet,
    Speech,
    Stalled,
}

#[derive(Serialize)]
struct InputLane {
    enabled: bool,
    state: InputPhase,
    signal: InputSignal,
    #[serde(skip)]
    last_pcm: Option<Instant>,
    #[serde(skip)]
    epoch: u64,
    #[serde(skip)]
    offset_ms: i64,
    #[serde(skip)]
    feed: Option<Arc<AudioFeed>>,
    #[serde(skip)]
    speaker: SpeakerCursor,
    #[serde(skip)]
    awaiting_asr_drain: bool,
    #[serde(skip)]
    sentences: SentenceAssembler,
    #[serde(skip)]
    issue: Option<(&'static str, String)>,
}

#[derive(Default)]
struct SpeakerCursor {
    next_ms: i64,
    in_flight: bool,
    eof: bool,
    committed_ms: i64,
    spans: Vec<speakers::SpeechSpan>,
}

impl InputLane {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            state: if enabled {
                InputPhase::Ready
            } else {
                InputPhase::Off
            },
            signal: InputSignal::Waiting,
            last_pcm: None,
            epoch: 0,
            offset_ms: 0,
            feed: None,
            speaker: SpeakerCursor::default(),
            awaiting_asr_drain: false,
            sentences: SentenceAssembler::default(),
            issue: None,
        }
    }
}

enum TranslationCommand {
    Vocabulary(recognition::Vocabulary),
    Run { session: u64, work: Option<Work> },
    Release,
}

struct TranslationDispatch {
    id: u64,
    revision: u64,
    is_final: bool,
    source_bytes: usize,
    context_turns: usize,
}

#[derive(Default)]
struct LibraryState {
    commands: Option<Sender<session_store::Command>>,
    sessions: Vec<session_store::SessionMeta>,
    selected: Option<session_store::Opened>,
    draft: session_store::Draft,
    show: bool,
    busy: bool,
    message: String,
}

struct App {
    phase: Phase,
    status: String,
    capture_issue: Option<(&'static str, String)>,
    translation_error: Option<String>,
    session: u64,
    captions: Captions,
    inputs: [InputLane; 2],
    capture_epoch: u64,
    setup: setup::Manager,
    model_probe: Models,
    vocabulary_update: Option<serde_json::Value>,
    applied_vocabulary: Option<recognition::Vocabulary>,
    model_view: ModelView,
    active: Arc<AtomicU64>,
    asr: Sender<AsrCommand>,
    translator: Sender<TranslationCommand>,
    speaker_jobs: SyncSender<speakers::Command>,
    speaker_notice: String,
    speaker_timeline: bool,
    speaker_corroboration: bool,
    coalesce_previews: bool,
    pcm_wakeups: bool,
    translation_warm: bool,
    translating: Option<u64>,
    started_at: Option<Instant>,
    stop_deadline: Option<Instant>,
    stop_timed_out: bool,
    elapsed_ms: u64,
    dirty: bool,
    window_ready: bool,
    library: LibraryState,
}

fn interface() -> String {
    include_str!("../ui/index.html")
        .replace("/*__CUE_TOKENS__*/", include_str!("../ui/tokens.css"))
        .replace("/*__CUE_STYLE__*/", include_str!("../ui/style.css"))
        .replace(
            "<!--__CUE_SPEAKER_AVATARS__-->",
            include_str!("../ui/speaker-avatars.svg"),
        )
        .replace("/*__CUE_SCRIPT__*/", include_str!("../ui/app.js"))
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    match arguments.next().as_deref() {
        Some("--activate-installed") => {
            let result = arguments
                .next()
                .ok_or("Provide the installed model profile ID.".to_owned())
                .and_then(|id| setup::activate_installed(&id));
            match result {
                Ok(job) => println!("{job}"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(2);
                }
            }
            return;
        }
        Some("--model-report") => {
            match setup::report() {
                Ok(report) => println!("{report}"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(2)
                }
            }
            return;
        }
        Some("--probe-asr") => {
            if let Err(e) = asr_probe::run() {
                eprintln!("{e}");
                std::process::exit(2);
            }
            return;
        }
        Some("--model-status") => {
            let (hy, qwen) = Models::new().capabilities();
            println!("Hy-MT3: {hy}\nQwen3-ASR: {qwen}");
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
                .and_then(|path| replay(Path::new(&path)));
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
    let (events, inbox) = mpsc::channel();
    let app_events = events.clone();
    let state = thread::spawn(move || event_loop(inbox, app_events));
    platform::run(events.clone());
    let _ = events.send(Event::Shutdown);
    let _ = state.join();
}

fn replay(path: &Path) -> Result<(), String> {
    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.len() < 2 || metadata.len() % 2 != 0 || metadata.len() > 19_200_000 {
        return Err("Provide a nonempty 16 kHz mono S16LE PCM file of up to 10 minutes.".into());
    }
    let mut models = Models::new();
    if models.capabilities() != (true, true) {
        return Err("Install Qwen3-ASR and Hy-MT3 before replaying audio.".into());
    }
    let audio = std::fs::read(path).map_err(|error| error.to_string())?;
    let pcm = audio
        .chunks_exact(2)
        .map(|sample| i16::from_le_bytes([sample[0], sample[1]]))
        .collect::<Vec<_>>();
    let source_clock = Instant::now();
    let assembler = RefCell::new(SentenceAssembler::default());
    let finals = RefCell::new(Vec::<Piece>::new());
    live::replay_pcm(&pcm, &mut models, |event| {
        if let AsrEvent::Transcript {
            id,
            start_ms,
            end_ms,
            is_final,
            text,
            ..
        } = event
        {
            let mut assembler = assembler.borrow_mut();
            let mut finals = finals.borrow_mut();
            let time = source_clock + Duration::from_millis(end_ms.max(0) as u64);
            if let Some(piece) = assembler.flush_due(time) {
                finals.push(piece);
            }
            let piece = Piece {
                id,
                start_ms,
                end_ms,
                is_final,
                text,
            };
            finals.extend(
                assembler
                    .push(piece, time)
                    .into_iter()
                    .filter(|piece| piece.is_final),
            );
        }
        true
    })?;
    let asr_wall_ms = source_clock.elapsed().as_millis();
    let mut finals = finals.into_inner();
    if let Some(last) = assembler.into_inner().flush() {
        finals.push(last);
    }
    if finals.is_empty() {
        return Err("No speech was recognized during replay.".into());
    }
    let mut history = eval_replay::TranslationHistory::default();
    let mut speaker_detector = speakers::Detector::open().ok();
    let mut failed = 0;
    for piece in &finals {
        let context = history.recent(piece.start_ms);
        let started = Instant::now();
        let (translated, diagnostics) = translate_checked(&mut models, &piece.text, &context, true);
        let translated = translated.and_then(|text| korean(Ok(text)));
        let review = translated
            .as_ref()
            .ok()
            .and_then(|text| captions::translation_review(&piece.text, text));
        failed += usize::from(translated.is_err() || review.is_some());
        let translation_ms = started.elapsed().as_millis();
        let from = (piece.start_ms.max(0) as usize * 16).min(pcm.len());
        let to = (piece.end_ms.max(piece.start_ms).max(0) as usize * 16).min(pcm.len());
        let speaker = speaker_detector
            .as_mut()
            .and_then(|detector| detector.identify(&pcm[from..to]).ok().flatten());
        println!(
            "{}",
            serde_json::json!({
                "id": piece.id, "start_ms": piece.start_ms, "end_ms": piece.end_ms,
                "english": piece.text, "korean": translated.as_ref().ok(), "review": review,
                "translation_diagnostics": diagnostics,
                "input": eval_replay::translation_input(&piece.text, &context, true, &diagnostics),
                "error": translated.as_ref().err(), "translation_ms": translation_ms,
                "speaker": speaker,
            })
        );
        history.push(
            piece.end_ms,
            ContextTurn {
                english: piece.text.clone(),
                korean: translated.unwrap_or_default(),
            },
        );
    }
    println!(
        "{}",
        serde_json::json!({
            "measurement": "offline_sequential", "audio_ms": pcm.len() / 16, "asr_wall_ms": asr_wall_ms,
            "final_sentences": finals.len(), "untranslated_or_review": failed,
        })
    );
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("Translations requiring review: {failed}."))
    }
}

fn event_loop(inbox: Receiver<Event>, events: Sender<Event>) {
    let (asr, audio_jobs) = mpsc::channel::<AsrCommand>();
    let (translator, translation_jobs) = mpsc::channel::<TranslationCommand>();
    let (speaker, speaker_jobs) = mpsc::sync_channel(6);
    let (asr_done, wait_asr) = mpsc::channel();
    let (translation_done, wait_translation) = mpsc::channel();
    let (speaker_done, wait_speaker) = mpsc::channel();
    let active = Arc::new(AtomicU64::new(0));
    let mut app = App::new(Arc::clone(&active), asr, translator, speaker);
    let asr_models = app.model_probe.worker_models();
    let asr_active = Arc::clone(&active);
    let asr_events = events.clone();
    thread::spawn(move || {
        live::run(asr_models, audio_jobs, asr_events, asr_active, false);
        let _ = asr_done.send(());
    });
    let translation_models = app.model_probe.worker_models();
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
    let (library, wait_library) = session_store::start(events.clone());
    app.library.commands = Some(library);
    app.library.show = true;
    app.setup.launch(
        "scan",
        String::new(),
        events.clone(),
        app.model_probe.worker_models(),
    );
    let mut last_ui = Instant::now() - TICK;
    loop {
        let wait = if app.dirty || app.phase.session_active() {
            TICK
        } else {
            Duration::from_secs(5)
        };
        let event = match inbox.recv_timeout(wait) {
            Ok(Event::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(event) => Some(event),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        };
        let now = Instant::now();
        if let Some(event) = event {
            app.handle(event, &events, now);
        }
        let _ = app.pump(now);
        if app.window_ready && app.dirty && now.duration_since(last_ui) >= TICK {
            app.show(now);
            last_ui = now;
        }
    }
    app.setup.shutdown();
    app.end(Phase::Stopped, Instant::now());
    drop(app.asr);
    drop(app.translator);
    drop(app.speaker_jobs);
    drop(app.library.commands);
    let _ = wait_asr.recv_timeout(Duration::from_secs(2));
    let _ = wait_translation.recv_timeout(Duration::from_secs(2));
    let _ = wait_speaker.recv_timeout(Duration::from_secs(2));
    let _ = wait_library.join();
}

fn translate(
    mut models: Models,
    queue: Receiver<TranslationCommand>,
    events: Sender<Event>,
    active: Arc<AtomicU64>,
) {
    for command in queue {
        match command {
            TranslationCommand::Vocabulary(v) => models.set_user_terms(&v.terms),
            TranslationCommand::Release => models.stop(),
            TranslationCommand::Run { session, mut work } => {
                if active.load(Ordering::Acquire) != session {
                    continue;
                }
                models.set_cancellation(Arc::clone(&active), session);
                let (source, context) = work.as_ref().map_or((SAMPLE, &[][..]), |work| {
                    (work.text.as_str(), work.context.as_slice())
                });
                let (result, diagnostics) = translate_checked(
                    &mut models,
                    source,
                    context,
                    work.as_ref().is_some_and(|work| work.is_final),
                );
                if let Some(work) = work.as_mut() {
                    work.diagnostics = diagnostics;
                }
                if events
                    .send(Event::Translation {
                        session,
                        work,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
            }
        }
    }
    models.stop();
}

fn translate_checked(
    models: &mut Models,
    source: &str,
    context: &[ContextTurn],
    verify_final: bool,
) -> (Result<String, String>, TranslationDiagnostics) {
    let experiment = std::env::var("CUETHREAD_EXPERIMENT_TRANSLATION").unwrap_or_default();
    translate_checked_with(
        source,
        context,
        verify_final,
        &experiment,
        |source, context, review| models.translate_with_review(source, context, review),
    )
}

fn translate_checked_with(
    source: &str,
    recent: &[ContextTurn],
    verify_final: bool,
    experiment: &str,
    mut translate: impl FnMut(&str, &[String], bool) -> Result<String, String>,
) -> (Result<String, String>, TranslationDiagnostics) {
    let context = translation_context(source, recent, verify_final, experiment);
    let english_context: Vec<_> = context.iter().map(|turn| turn.english.clone()).collect();
    let mut diagnostics = TranslationDiagnostics::default();
    let result = (|| {
        let original = translate(source, &english_context, false)?;
        let expects_korean = source
            .split_whitespace()
            .filter(|word| word.starts_with(|c: char| c.is_ascii_alphabetic()))
            .count()
            >= 2;
        let original = if expects_korean {
            korean(Ok(original))?
        } else {
            original
        };
        let echoed = echoes_previous_translation(source, &original, &context);
        diagnostics.echo_detected = echoed;
        let review = verify_final && captions::translation_review(source, &original).is_some();
        if !echoed && !review {
            return Ok(translation_punctuation(source, original, verify_final));
        }
        // A changing draft must not double every preview's inference cost. Its final
        // source gets one normal attempt and at most one corrective request.
        if echoed && !verify_final {
            diagnostics.unresolved_echo = true;
            return Err(captions::CONTEXT_ECHO_REVIEW.into());
        }
        diagnostics.no_context_retry_attempted = echoed;
        let candidate = translate(source, if echoed { &[] } else { &english_context }, review);
        if let Ok(candidate) = candidate
            && (!expects_korean || candidate.chars().any(|c| ('가'..='힣').contains(&c)))
            && captions::translation_review(source, &candidate).is_none()
            && (!echoed || !echoes_previous_translation(source, &candidate, &context))
        {
            diagnostics.no_context_correction_used = echoed;
            return Ok(translation_punctuation(source, candidate, verify_final));
        }
        if echoed {
            diagnostics.unresolved_echo = true;
            Err(captions::CONTEXT_ECHO_REVIEW.into())
        } else {
            Ok(translation_punctuation(source, original, verify_final))
        }
    })();
    (result, diagnostics)
}

fn echoes_previous_translation(source: &str, translated: &str, context: &[ContextTurn]) -> bool {
    if context.is_empty()
        || source.split_whitespace().nth(3).is_none()
        || may_depend_on_previous_turn(source)
    {
        return false;
    }
    fn words(text: &str) -> Vec<&str> {
        text.split_whitespace()
            .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|word| !word.is_empty())
            .collect()
    }
    let current = words(translated);
    if current.len() < 4 {
        return false;
    }
    let source_lower = source.to_ascii_lowercase();
    let source_terms: Vec<_> = source_lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| {
            (word.len() >= 4 || word.chars().any(|c| c.is_ascii_digit()))
                && !sentences::auxiliary(word)
        })
        .collect();
    context
        .iter()
        .filter(|turn| !turn.korean.is_empty())
        .any(|turn| {
            if turn
                .english
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| {
                    source_terms
                        .iter()
                        .any(|term| term.eq_ignore_ascii_case(word))
                })
            {
                return false;
            }
            let prior = words(&turn.korean);
            for left in 0..prior.len().saturating_sub(3) {
                for right in 0..current.len().saturating_sub(3) {
                    let length = prior[left..]
                        .iter()
                        .zip(&current[right..])
                        .take_while(|(a, b)| {
                            a == b && a.chars().any(|c| ('가'..='힣').contains(&c))
                        })
                        .count();
                    if length < 4 {
                        continue;
                    }
                    let shared_ending =
                        left + length == prior.len() && right + length == current.len();
                    let material_outside = length < prior.len() && length < current.len();
                    // Shared trailing endings are weak evidence; an internal passage or
                    // a long copied complete turn is a stronger cross-topic signal.
                    let whole_turn = left == 0 && length == prior.len() && length >= 6;
                    if whole_turn || (!shared_ending && material_outside) {
                        return true;
                    }
                }
            }
            false
        })
}

// Only the selected turns feed both Hy-MT3 and the translation-echo check.
fn translation_context(
    source: &str,
    context: &[ContextTurn],
    is_final: bool,
    experiment: &str,
) -> Vec<ContextTurn> {
    let recent = &context[context.len().saturating_sub(captions::CONTEXT_CANDIDATES)..];
    let legacy = || recent[recent.len().saturating_sub(2)..].to_vec();
    if matches!(experiment, "selective_context" | "semantic_fidelity") {
        return if may_depend_on_previous_turn(source) && !is_standalone_acknowledgment(source) {
            legacy()
        } else {
            Vec::new()
        };
    }
    if is_final
        && (experiment == "source_only"
            || (experiment != "context_baseline" && is_standalone_acknowledgment(source)))
    {
        return Vec::new();
    }
    if matches!(experiment, "context_baseline" | "recent_two") {
        return legacy();
    }
    if topic_change(source).is_some() {
        return Vec::new();
    }

    let mut selected = Vec::with_capacity(2);
    for (i, turn) in recent.iter().enumerate().rev() {
        if let Some(has_content) = topic_change(&turn.english) {
            if has_content {
                selected.push(turn.clone());
            }
            break;
        }
        // Do not drop replies to questions, or any explicit yes/no or correction.
        let reply = i > 0 && sentences::has_question_ending(&recent[i - 1].english);
        if !reply && context_filler(&turn.english) {
            continue;
        }
        selected.push(turn.clone());
        if selected.len() == 2 {
            break;
        }
    }
    selected.reverse();
    selected
}

// Some(true) denotes an explicit transition followed by a new topic in this turn.
fn topic_change(text: &str) -> Option<bool> {
    let lower = text.trim().to_ascii_lowercase();
    for marker in [
        "changing the subject",
        "switching gears",
        "on another note",
        "moving on to",
        "let's move on to",
        "let’s move on to",
        "next topic",
    ] {
        if let Some(rest) = lower.strip_prefix(marker)
            && (rest.is_empty()
                || rest.starts_with([',', ':', '.', '!', '?', '—'])
                || (marker.ends_with(" to") && rest.starts_with(' ')))
        {
            return Some(rest.chars().any(char::is_alphanumeric));
        }
    }
    None
}

fn context_filler(text: &str) -> bool {
    matches!(
        text.trim()
            .trim_end_matches(['.', '!', ','])
            .to_ascii_lowercase()
            .as_str(),
        "ok" | "okay"
            | "all right"
            | "alright"
            | "i see"
            | "one moment"
            | "let me check"
            | "uh"
            | "um"
            | "uh-huh"
            | "mm-hmm"
    )
}

fn may_depend_on_previous_turn(source: &str) -> bool {
    let lower = source.to_ascii_lowercase().replace('’', "'");
    let mut words = lower
        .split(|ch: char| !ch.is_ascii_alphabetic() && ch != '\'')
        .filter(|word| !word.is_empty());
    let Some(first) = words.next() else {
        return false;
    };
    if matches!(
        first,
        "and" | "but" | "so" | "also" | "because" | "then" | "otherwise" | "which"
    ) {
        return true;
    }
    std::iter::once(first).chain(words).any(|word| {
        let base = word.split('\'').next().unwrap_or(word);
        matches!(
            base,
            "it" | "its"
                | "this"
                | "that"
                | "these"
                | "those"
                | "they"
                | "their"
                | "them"
                | "he"
                | "him"
                | "his"
                | "she"
                | "her"
                | "same"
                | "previous"
                | "former"
                | "latter"
        )
    })
}

fn is_standalone_acknowledgment(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let mut words = lower
        .split(|character: char| character.is_whitespace() || matches!(character, '.' | ',' | '!'))
        .filter(|word| !word.is_empty());
    let acknowledgment =
        |word| matches!(word, "yes" | "yeah" | "okay" | "ok" | "perfect" | "thanks");
    match (words.next(), words.next(), words.next()) {
        (Some("thank"), Some("you"), None) => true,
        (Some(first), second, None) => acknowledgment(first) && second.is_none_or(acknowledgment),
        _ => false,
    }
}

fn translation_punctuation(source: &str, translated: String, is_final: bool) -> String {
    if is_final && sentences::has_question_ending(source) {
        sentences::with_question_mark(&translated)
    } else {
        translated
    }
}

fn korean(result: Result<String, String>) -> Result<String, String> {
    let text = result?;
    if text.chars().any(|c| ('가'..='힣').contains(&c)) {
        Ok(text)
    } else {
        Err("번역 모델이 한국어 문장을 반환하지 않았습니다.".into())
    }
}

impl App {
    fn new(
        active: Arc<AtomicU64>,
        asr: Sender<AsrCommand>,
        translator: Sender<TranslationCommand>,
        speaker_jobs: SyncSender<speakers::Command>,
    ) -> Self {
        Self {
            phase: Phase::Idle,
            status: String::new(),
            capture_issue: None,
            translation_error: None,
            session: 0,
            captions: Captions::default(),
            inputs: [InputLane::new(true), InputLane::new(false)],
            capture_epoch: 0,
            setup: setup::Manager::default(),
            model_probe: Models::new(),
            vocabulary_update: None,
            applied_vocabulary: None,
            model_view: ModelView::default(),
            active,
            asr,
            translator,
            speaker_jobs,
            speaker_notice: String::new(),
            speaker_timeline: speaker_engine::timeline_models().is_some(),
            speaker_corroboration: std::env::var("CUETHREAD_EXPERIMENT_SPEAKER")
                .is_ok_and(|value| value == "corroborate"),
            coalesce_previews: std::env::var("CUETHREAD_EXPERIMENT_PREVIEWS").as_deref()
                != Ok("immediate"),
            pcm_wakeups: live::pcm_wakeups_enabled(),
            translation_warm: false,
            translating: None,
            started_at: None,
            stop_deadline: None,
            stop_timed_out: false,
            elapsed_ms: 0,
            dirty: true,
            window_ready: false,
            library: LibraryState::default(),
        }
    }

    fn can_save(&self) -> bool {
        self.library.commands.is_some()
            && self.library.selected.is_none()
            && matches!(self.phase, Phase::Stopped | Phase::Error)
            && self.captions.has_archive_content()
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
            self.captions.navigate(action);
        }
    }

    fn handle(&mut self, event: Event, events: &Sender<Event>, now: Instant) {
        match event {
            Event::Ui(Request::Ready) => {
                self.window_ready = true;
                let loaded = self
                    .applied_vocabulary
                    .clone()
                    .map(Ok)
                    .unwrap_or_else(recognition::Vocabulary::load);
                self.update_vocabulary(loaded, false);
            }
            Event::Ui(Request::SaveVocabulary { vocabulary }) => {
                let saved = if self.phase.session_active() {
                    Err("번역을 마친 뒤 용어집을 변경하세요.")
                } else {
                    vocabulary.save().map(|_| vocabulary)
                };
                self.update_vocabulary(saved, true);
            }
            Event::Ui(Request::PrepareSession)
                if self.library.show && !self.library.busy && !self.can_save() =>
            {
                self.library.show = false;
                self.library.selected = None;
                self.library.message.clear();
                self.phase = Phase::Idle;
            }
            Event::Ui(Request::OpenLibrary)
                if !self.phase.session_active() && !self.library.busy =>
            {
                self.library.show = true;
                self.library.selected = None;
                self.library.message.clear();
            }
            Event::Ui(Request::SaveSession { title }) if self.can_save() && !self.library.busy => {
                self.library_request(session_store::Command::Save(session_store::Save {
                    id: self.library.draft.id.clone(),
                    title,
                    created_at_ms: self.library.draft.created_at_ms,
                    elapsed_ms: self.elapsed_ms,
                    captions: self.captions.archive(),
                }));
            }
            Event::Ui(Request::OpenSession { id }) if self.library.show && !self.library.busy => {
                self.library_request(session_store::Command::Open(id));
            }
            Event::Ui(Request::RevealSession) if !self.library.busy => {
                if let Some(record) = &self.library.selected {
                    self.library_request(session_store::Command::Reveal(record.meta.id.clone()));
                }
            }
            Event::Ui(Request::TrashSession { id })
                if !self.phase.session_active()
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
                use session_store::Change;
                match change {
                    Change::Listed(Ok(sessions)) => self.library.sessions = sessions,
                    Change::Listed(Err(error)) => self.library.message = error,
                    Change::Saved(Ok(meta)) => {
                        self.library.busy = false;
                        self.library.sessions.retain(|record| record.id != meta.id);
                        self.library.sessions.push(meta);
                        self.library
                            .sessions
                            .sort_by_key(|record| std::cmp::Reverse(record.created_at_ms));
                        self.cancel_to_home(now);
                        self.library.message = "번역 기록을 저장했습니다.".into();
                    }
                    Change::Opened(Ok(record)) => {
                        self.library.busy = false;
                        self.library.selected = Some(record);
                        self.library.show = false;
                    }
                    Change::Revealed(Ok(())) => self.library.busy = false,
                    Change::Trashed(Ok(id)) => {
                        self.library.busy = false;
                        self.library.sessions.retain(|record| record.id != id);
                        if self
                            .library
                            .selected
                            .as_ref()
                            .is_some_and(|record| record.meta.id == id)
                        {
                            self.library.selected = None;
                            self.library.show = true;
                        }
                        self.library.message = "번역 기록을 휴지통으로 옮겼습니다.".into();
                    }
                    Change::Saved(Err(error))
                    | Change::Opened(Err(error))
                    | Change::Revealed(Err(error))
                    | Change::Trashed(Err(error)) => {
                        self.library.busy = false;
                        self.library.message = error;
                    }
                }
            }
            Event::Ui(Request::Start)
                if !self.phase.session_active()
                    && !self.library.show
                    && self.library.selected.is_none()
                    && !self.library.busy
                    && !self.can_save() =>
            {
                self.start(now);
            }
            Event::Ui(Request::Stop) if matches!(self.phase, Phase::Starting | Phase::Live) => {
                self.begin_finish(now);
            }
            Event::Ui(Request::CancelToHome) if !self.library.busy => {
                self.cancel_to_home(now);
            }
            Event::Ui(Request::RetrySystem) => self.retry_input(InputSource::System),
            Event::Ui(Request::RetryMicrophone) => self.retry_input(InputSource::Microphone),
            Event::Ui(Request::ToggleSystem) => self.toggle_input(InputSource::System, now),
            Event::Ui(Request::ToggleMicrophone) => self.toggle_input(InputSource::Microphone, now),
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
                if !self.phase.session_active() && !self.setup.busy {
                    self.setup.launch(
                        "scan",
                        String::new(),
                        events.clone(),
                        self.model_probe.worker_models(),
                    );
                }
                if self.phase.session_active()
                    && !self.translation_warm
                    && self.translation_error.is_some()
                {
                    let _ = self.translator.send(TranslationCommand::Run {
                        session: self.session,
                        work: None,
                    });
                }
                self.translation_error = None;
                self.captions.retry_failed_translations();
                if matches!(self.capture_issue, Some(("models", _)))
                    && self.model_view.hy
                    && self.model_view.qwen
                {
                    self.phase = Phase::Idle;
                    self.capture_issue = None;
                    self.status = "모델을 사용할 수 있습니다.".into();
                }
            }
            Event::Ui(Request::OpenPermissions) => platform::open_permissions(),
            Event::Ui(Request::OpenMicrophonePermissions) => {
                platform::open_microphone_permissions()
            }
            Event::Ui(Request::PauseInstall { id }) => self.setup.interrupt(&id, false),
            Event::Ui(Request::CancelInstall { id }) if self.setup.busy => {
                self.setup.interrupt(&id, true)
            }
            Event::Ui(Request::AnalyzeDevice) if !self.setup.busy => {
                self.setup.launch(
                    "scan",
                    String::new(),
                    events.clone(),
                    self.model_probe.worker_models(),
                );
            }
            Event::Ui(
                request @ (Request::InstallModels { .. }
                | Request::ResumeInstall { .. }
                | Request::CancelInstall { .. }
                | Request::VerifyModels { .. }
                | Request::BenchmarkModels { .. }
                | Request::ActivateProfile { .. }
                | Request::RemoveProfile { .. }),
            ) if !self.setup.busy => {
                let (action, id) = match request {
                    Request::InstallModels { id } | Request::ResumeInstall { id } => {
                        ("install", id)
                    }
                    Request::CancelInstall { id } => ("cancel", id),
                    Request::VerifyModels { id } => ("verify", id),
                    Request::BenchmarkModels { id } => ("benchmark", id),
                    Request::ActivateProfile { id } => ("activate", id),
                    Request::RemoveProfile { id } => ("remove", id),
                    _ => unreachable!(),
                };
                if !matches!(
                    id.as_str(),
                    "light" | "balanced" | "accurate" | "efficient" | "speaker"
                ) {
                    return;
                }
                if self.phase.session_active() {
                    self.model_view.details["job"] = serde_json::json!({"id":id,"stage":"error","message":"번역을 마친 뒤 모델을 관리할 수 있습니다."});
                } else {
                    self.model_view.installing = true;
                    self.model_view.details["job"] = serde_json::json!({"id":id,"stage":if action=="install"{"downloading"}else{"verifying"},"message":"모델 파일 확인 중"});
                    self.setup
                        .launch(action, id, events.clone(), self.model_probe.worker_models());
                }
            }
            Event::InstallUpdate(job) => self.model_view.details["job"] = job,
            Event::SetupFinished(result, ready) => {
                self.setup.busy = false;
                self.model_view.installing = false;
                match result {
                    Ok(details) => self.model_view.details = details,
                    Err(message) => {
                        self.model_view.details["job"] =
                            serde_json::json!({"stage":"error","message":message});
                        self.model_view.details["reason"] = serde_json::json!(message);
                    }
                }
                self.model_view.message = self.model_view.details["job"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .into();
                (self.model_view.hy, self.model_view.qwen) = ready;
                if self.model_view.hy
                    && self.model_view.qwen
                    && matches!(self.capture_issue, Some(("models", _)))
                {
                    self.phase = Phase::Idle;
                    self.capture_issue = None;
                    self.status = "모델을 사용할 수 있습니다.".into();
                }
            }
            Event::Audio {
                session,
                source,
                epoch,
                event,
            } if matches!(self.phase, Phase::Starting | Phase::Live) && session == self.session => {
                if !self.handle_audio(source, epoch, event, now) {
                    return;
                }
            }
            Event::Asr { session, event }
                if session == self.session && self.phase.session_active() =>
            {
                match event {
                    AsrEvent::Warm if self.phase == Phase::Starting => {
                        self.phase = Phase::Live;
                        self.update_input_status();
                    }
                    AsrEvent::Activity {
                        source,
                        epoch,
                        speaking,
                    } if self.input_active(source, epoch) => {
                        let lane = &mut self.inputs[source.index()];
                        lane.signal = if speaking {
                            InputSignal::Speech
                        } else {
                            InputSignal::Quiet
                        };
                    }
                    AsrEvent::Transcript {
                        source,
                        epoch,
                        id,
                        start_ms,
                        end_ms,
                        is_final,
                        text,
                    } if self.phase.processes_audio() && self.input_active(source, epoch) => {
                        let lane = &mut self.inputs[source.index()];
                        let piece = Piece {
                            id: (epoch << 32) | id,
                            start_ms: lane.offset_ms + start_ms,
                            end_ms: lane.offset_ms + end_ms,
                            is_final,
                            text,
                        };
                        let pieces = lane.sentences.push(piece, now);
                        if pieces.is_empty() {
                            return;
                        }
                        for piece in pieces {
                            self.add_caption(source, piece, now);
                        }
                    }
                    AsrEvent::Drained { source, epoch, .. }
                        if self.phase == Phase::Finishing && self.input_active(source, epoch) =>
                    {
                        let lane = &mut self.inputs[source.index()];
                        lane.awaiting_asr_drain = false;
                        if let Some(piece) = lane.sentences.flush() {
                            self.add_caption(source, piece, now);
                        }
                    }
                    AsrEvent::Error {
                        source: Some(source),
                        epoch,
                        message,
                    } if self.input_active(source, epoch) => {
                        self.fail_input(source, "", message, now);
                    }
                    AsrEvent::Error {
                        source: None,
                        message,
                        ..
                    } => self.fail("", message, now),
                    _ => return,
                }
            }
            Event::Translation {
                session,
                work,
                result,
            } => {
                if self.translating == Some(session) && work.is_some() {
                    self.translating = None;
                }
                if session != self.session || !self.phase.session_active() {
                    return;
                }
                if let Some(work) = work {
                    let error = result
                        .as_ref()
                        .err()
                        .filter(|error| error.as_str() != captions::CONTEXT_ECHO_REVIEW)
                        .cloned();
                    if self.captions.translated(&work, result) {
                        self.translation_error = error;
                    }
                } else {
                    self.translation_warm = result.is_ok();
                    self.translation_error = result.err();
                }
            }
            Event::Speaker {
                session,
                id,
                stage,
                profile,
            } if self.phase.processes_audio() && session == self.session => {
                if !self.captions.speaker_identified(id, stage, profile) {
                    return;
                }
                if self.speaker_timeline && self.speaker_corroboration {
                    for source in InputSource::ALL {
                        self.fill_missing_speakers(source);
                    }
                }
            }
            Event::SpeakerUnavailable { session, error }
                if self.phase.processes_audio() && session == self.session =>
            {
                self.speaker_notice = error;
            }
            Event::SpeakerTimeline {
                session,
                source,
                epoch,
                through_ms,
                spans,
            } if self.phase.processes_audio()
                && session == self.session
                && self.input_active(source, epoch) =>
            {
                let lane = &mut self.inputs[source.index()];
                lane.speaker.in_flight = false;
                if let Some(spans) = spans {
                    lane.speaker.spans.extend(spans);
                    lane.speaker
                        .spans
                        .retain(|span| span.end_ms > through_ms - 60_000);
                    let previous_ms = lane.speaker.committed_ms;
                    lane.speaker.committed_ms = through_ms;
                    let changed = if self.speaker_corroboration {
                        self.fill_missing_speakers(source)
                    } else {
                        self.captions.apply_speaker_timeline(
                            source,
                            lane.offset_ms,
                            previous_ms,
                            through_ms,
                            &lane.speaker.spans,
                        )
                    };
                    if !changed {
                        return;
                    }
                } else {
                    self.speaker_timeline = false;
                }
            }
            _ => return,
        }
        self.dirty = true;
    }

    fn start(&mut self, now: Instant) {
        if self.model_view.installing {
            self.status = "모델 작업을 마친 뒤 번역을 시작하세요.".into();
            return;
        }
        if !self.inputs.iter().any(|lane| lane.enabled) {
            self.status = "시스템 소리나 마이크를 켜세요.".into();
            return;
        }
        if eval_replay::is_active() {
            self.refresh();
        }
        if !self.model_view.hy || !self.model_view.qwen {
            self.phase = Phase::Error;
            let message = if self.model_view.installing {
                "로컬 모델을 설치하고 있습니다. 설치가 끝나면 번역을 시작하세요."
            } else {
                "설정에서 모델과 실행 환경을 확인하세요."
            };
            self.status = message.into();
            self.capture_issue = Some(("models", message.into()));
            return;
        }
        self.session += 1;
        if self.library.commands.is_some() {
            self.library.draft = session_store::Draft::start();
        }
        self.active.store(self.session, Ordering::Release);
        self.captions = Captions::default();
        self.elapsed_ms = 0;
        self.started_at = Some(now);
        self.translation_warm = false;
        self.speaker_notice.clear();
        self.speaker_timeline = speaker_engine::timeline_models().is_some();
        self.translation_error = None;
        self.capture_issue = None;
        self.phase = Phase::Starting;
        self.status = "Qwen 음성 모델을 불러오는 중입니다.".into();
        let _ = self.asr.send(AsrCommand::Warm {
            session: self.session,
        });
        let _ = self.translator.send(TranslationCommand::Run {
            session: self.session,
            work: None,
        });
        for source in InputSource::ALL {
            if self.inputs[source.index()].enabled {
                self.enable_input(source);
            }
        }
    }

    fn handle_audio(
        &mut self,
        source: InputSource,
        epoch: u64,
        event: AudioEvent,
        now: Instant,
    ) -> bool {
        let offset_ms = self.elapsed(now) as i64;
        let lane = &mut self.inputs[source.index()];
        let Some(feed) = &lane.feed else {
            return false;
        };
        if lane.epoch != epoch {
            return false;
        }
        match event {
            AudioEvent::Ready if lane.state == InputPhase::Starting => {
                lane.offset_ms = offset_ms;
                lane.state = InputPhase::Active;
                lane.last_pcm = Some(now);
                let _ = self.asr.send(AsrCommand::Enable {
                    session: self.session,
                    source,
                    epoch,
                    feed: Arc::clone(feed),
                });
                if self.phase == Phase::Live {
                    self.update_input_status();
                }
            }
            AudioEvent::Pcm { end_ms } => {
                if feed.advance(end_ms) && self.pcm_wakeups {
                    feed.wake(&self.asr);
                }
                lane.last_pcm = Some(now);
                if !matches!(lane.signal, InputSignal::Waiting | InputSignal::Stalled) {
                    return false;
                }
                lane.signal = InputSignal::Quiet;
            }
            AudioEvent::Progress { message } if lane.state == InputPhase::Starting => {
                if self
                    .inputs
                    .iter()
                    .any(|lane| lane.state == InputPhase::Active)
                {
                    return false;
                }
                self.status = message;
            }
            AudioEvent::Error { message, action } => {
                let action = match action.as_str() {
                    "permissions" => "permissions",
                    "microphone_permissions" => "microphone_permissions",
                    _ => "",
                };
                self.fail_input(source, action, message, now);
            }
            _ => return false,
        }
        true
    }

    fn input_active(&self, source: InputSource, epoch: u64) -> bool {
        let lane = &self.inputs[source.index()];
        lane.state == InputPhase::Active && lane.epoch == epoch
    }

    // A delayed second click must never turn off an already recovered input.
    fn retry_input(&mut self, source: InputSource) {
        if matches!(self.phase, Phase::Starting | Phase::Live)
            && self.inputs[source.index()].state == InputPhase::Error
        {
            self.enable_input(source);
            self.update_input_status();
        }
    }

    fn toggle_input(&mut self, source: InputSource, now: Instant) {
        if self.phase == Phase::Finishing {
            return;
        }
        let lane = &mut self.inputs[source.index()];
        if lane.enabled {
            self.disable_input(source, Some(now));
        } else if matches!(self.phase, Phase::Starting | Phase::Live) {
            self.enable_input(source);
        } else {
            *lane = InputLane::new(true);
        }
        if self.phase == Phase::Live {
            self.update_input_status();
        } else if self.phase == Phase::Idle {
            self.status.clear();
        }
    }

    fn enable_input(&mut self, source: InputSource) {
        self.capture_epoch += 1;
        let lane = &mut self.inputs[source.index()];
        *lane = InputLane {
            state: InputPhase::Starting,
            epoch: self.capture_epoch,
            feed: Some(Arc::new(AudioFeed::default())),
            ..InputLane::new(true)
        };
        platform::start_audio(self.session, source, lane.epoch);
    }

    fn disable_input(&mut self, source: InputSource, flush_at: Option<Instant>) {
        let lane = &mut self.inputs[source.index()];
        if let Some(now) = flush_at
            && let Some(piece) = lane.sentences.flush()
        {
            self.add_caption(source, piece, now);
        }
        let lane = std::mem::replace(&mut self.inputs[source.index()], InputLane::new(false));
        if lane.feed.is_some() {
            platform::stop_audio(self.session, source, lane.epoch);
            let _ = self.asr.send(AsrCommand::Disable {
                session: self.session,
                source,
                epoch: lane.epoch,
            });
        }
    }

    fn fail_input(
        &mut self,
        source: InputSource,
        action: &'static str,
        message: String,
        now: Instant,
    ) {
        self.disable_input(source, Some(now));
        let lane = &mut self.inputs[source.index()];
        lane.state = InputPhase::Error;
        lane.issue = Some((action, message));
        self.update_input_status();
    }

    fn update_input_status(&mut self) {
        let active = self
            .inputs
            .each_ref()
            .map(|lane| lane.state == InputPhase::Active);
        self.status = match active {
            [true, true] => "시스템 소리와 마이크를 듣고 있습니다.",
            [true, false] => "시스템 소리를 듣고 있습니다.",
            [false, true] => "마이크를 듣고 있습니다.",
            [false, false]
                if self
                    .inputs
                    .iter()
                    .any(|lane| lane.state == InputPhase::Starting) =>
            {
                "오디오 입력을 연결하고 있습니다."
            }
            [false, false] => "입력이 꺼져 있습니다. 시스템 소리나 마이크를 켜세요.",
        }
        .into();
    }

    fn pump(&mut self, now: Instant) -> Option<TranslationDispatch> {
        let microphone = &mut self.inputs[InputSource::Microphone.index()];
        if microphone.state == InputPhase::Active
            && microphone.signal != InputSignal::Stalled
            && microphone
                .last_pcm
                .is_some_and(|last| now.saturating_duration_since(last) >= PCM_TIMEOUT)
        {
            microphone.signal = InputSignal::Stalled;
            self.dirty = true;
        }
        if !self.phase.processes_audio() {
            return None;
        }
        if let Some(deadline) = self.stop_deadline {
            let (translations, speakers) = self.captions.evaluation_pending();
            let settled = self.inputs.iter().all(|lane| !lane.awaiting_asr_drain)
                && translations == 0
                && self.translating.is_none()
                && speakers == 0
                && !self.speaker_timeline_pending();
            if settled || now >= deadline {
                self.finish(now, settled);
                return None;
            }
        }
        for source in InputSource::ALL {
            if let Some(piece) = self.inputs[source.index()].sentences.flush_due(now) {
                self.add_caption(source, piece, now);
            }
            if self.speaker_timeline {
                self.pump_speaker_timeline(source);
            }
        }
        if !self.translation_warm || self.translating.is_some() {
            return None;
        }
        let capture_catching_up = self
            .inputs
            .iter()
            .filter(|lane| lane.state == InputPhase::Active)
            .filter_map(|lane| lane.feed.as_ref())
            .any(|feed| feed.processing_lag_ms() > ASR_BACKLOG_MS);
        let work = self.captions.next_translation_with_previews(
            now,
            !capture_catching_up,
            self.coalesce_previews,
        )?;
        let dispatched = TranslationDispatch {
            id: work.id,
            revision: work.revision,
            is_final: work.is_final,
            source_bytes: work.text.len(),
            context_turns: work.context.len(),
        };
        self.translator
            .send(TranslationCommand::Run {
                session: self.session,
                work: Some(work),
            })
            .ok()?;
        self.translating = Some(self.session);
        self.dirty = true;
        Some(dispatched)
    }

    fn begin_finish(&mut self, now: Instant) {
        self.stop_timed_out = false;
        let waiting_for_asr = self.phase == Phase::Starting;
        if self
            .inputs
            .iter()
            .all(|lane| lane.state != InputPhase::Active)
        {
            self.finish(now, true);
            return;
        }
        self.phase = Phase::Finishing;
        self.status = "입력을 멈추고 마지막 문장을 정리하고 있어요…".into();
        self.elapsed_ms = self.elapsed(now);
        self.started_at = None;
        self.stop_deadline = Some(
            now + if waiting_for_asr {
                COLD_FINISH_TIMEOUT
            } else {
                FINISH_TIMEOUT
            },
        );
        for source in InputSource::ALL {
            let lane = &mut self.inputs[source.index()];
            if let Some(feed) = &lane.feed {
                feed.advance(platform::freeze_audio(self.session, source, lane.epoch));
                if lane.state == InputPhase::Active {
                    lane.awaiting_asr_drain = self
                        .asr
                        .send(AsrCommand::Finish {
                            session: self.session,
                            source,
                            epoch: lane.epoch,
                        })
                        .is_ok();
                    lane.speaker.eof = true;
                }
            }
        }
    }

    fn finish(&mut self, now: Instant, settled: bool) {
        self.end(Phase::Stopped, now);
        self.stop_timed_out = !settled;
        self.status = if settled {
            "번역을 중지했습니다."
        } else {
            "마지막 자막 처리 시간이 지나 확인된 내용까지 남겼습니다."
        }
        .into();
        self.capture_issue = None;
        self.translation_error = None;
        self.dirty = true;
    }

    fn speaker_timeline_pending(&self) -> bool {
        self.speaker_timeline
            && self.inputs.iter().any(|lane| {
                lane.state == InputPhase::Active
                    && lane.feed.as_ref().is_some_and(|feed| {
                        lane.speaker.in_flight || lane.speaker.next_ms < feed.end()
                    })
            })
    }

    fn pump_speaker_timeline(&mut self, source: InputSource) {
        const STEP_MS: i64 = 2_000;
        const HISTORY_MS: i64 = 6_600;
        const LOOKAHEAD_MS: i64 = 1_400;

        let lane = &mut self.inputs[source.index()];
        let Some(feed) = lane
            .feed
            .as_ref()
            .filter(|_| lane.state == InputPhase::Active)
        else {
            return;
        };
        let cursor = &mut lane.speaker;
        if cursor.in_flight {
            return;
        }
        let captured_ms = feed.end();
        cursor.next_ms = cursor.next_ms.max(captured_ms - 53_000);
        let start_ms = cursor.next_ms;
        let end_ms = if cursor.eof {
            (start_ms + STEP_MS).min(captured_ms)
        } else {
            start_ms + STEP_MS
        };
        if end_ms <= start_ms || (!cursor.eof && captured_ms < end_ms + LOOKAHEAD_MS) {
            return;
        }
        let read_from_ms = (start_ms - HISTORY_MS).max(0);
        let right_ms = (end_ms + LOOKAHEAD_MS).min(captured_ms);
        let pcm = platform::read_audio(self.session, source, lane.epoch, read_from_ms, right_ms);
        if pcm.len() != (right_ms - read_from_ms) as usize * 16 {
            return;
        }
        let work = speakers::TimelineWork {
            session: self.session,
            source,
            epoch: lane.epoch,
            read_from_ms,
            start_ms,
            end_ms,
            lane_offset_ms: lane.offset_ms,
            pcm,
        };
        if self
            .speaker_jobs
            .try_send(speakers::Command::Timeline(work))
            .is_ok()
        {
            cursor.in_flight = true;
            cursor.next_ms = end_ms;
        }
    }

    fn add_caption(&mut self, source: InputSource, piece: Piece, now: Instant) {
        self.captions.ingest_from(
            source,
            piece.id,
            piece.start_ms,
            piece.end_ms,
            piece.is_final,
            &piece.text,
            Vec::new(),
            false,
            now,
        );
        let length = piece.end_ms - piece.start_ms;
        let lane = &self.inputs[source.index()];
        if self.speaker_timeline && !self.speaker_corroboration {
            self.captions.apply_speaker_timeline(
                source,
                lane.offset_ms,
                piece.start_ms.saturating_sub(1),
                lane.speaker.committed_ms,
                &lane.speaker.spans,
            );
        } else if lane.state == InputPhase::Active
            && self.active.load(Ordering::Acquire) == self.session
            && self.speaker_notice.is_empty()
            && length >= speakers::minimum_utterance_ms()
            && (piece.is_final || length >= speakers::PREVIEW_UTTERANCE_MS)
        {
            let stage = if piece.is_final {
                speakers::Stage::Final
            } else {
                speakers::Stage::Preview
            };
            self.captions.queue_speaker(piece.id, stage, || {
                let pcm = platform::read_audio(
                    self.session,
                    source,
                    lane.epoch,
                    (piece.start_ms - lane.offset_ms).max(0),
                    piece.end_ms - lane.offset_ms,
                );
                if pcm.is_empty() {
                    return false;
                }
                let work = speakers::Work {
                    session: self.session,
                    id: piece.id,
                    stage,
                    pcm,
                };
                self.speaker_jobs
                    .try_send(speakers::Command::Analyze(work))
                    .is_ok()
            });
        }
        if self.speaker_timeline && self.speaker_corroboration && piece.is_final {
            self.fill_missing_speakers(source);
        }
        self.dirty = true;
    }

    fn fill_missing_speakers(&mut self, source: InputSource) -> bool {
        let lane = &self.inputs[source.index()];
        self.captions.fill_missing_speakers(
            source,
            lane.offset_ms,
            lane.speaker.committed_ms,
            &lane.speaker.spans,
        )
    }

    fn fail(&mut self, action: &'static str, message: String, now: Instant) {
        self.end(Phase::Error, now);
        self.status.clone_from(&message);
        self.capture_issue = Some((action, message));
    }

    fn end(&mut self, phase: Phase, now: Instant) {
        self.stop_deadline = None;
        self.active.store(0, Ordering::Release);
        let flush_at = (phase == Phase::Stopped).then_some(now);
        for source in InputSource::ALL {
            let enabled = self.inputs[source.index()].enabled;
            self.disable_input(source, flush_at);
            self.inputs[source.index()] = InputLane::new(enabled);
        }
        let _ = self.asr.send(AsrCommand::Release {
            session: self.session,
        });
        let _ = self.translator.send(TranslationCommand::Release);
        let _ = self.speaker_jobs.try_send(speakers::Command::Reset);
        self.translating = None;
        self.captions.stop();
        self.elapsed_ms = self.elapsed(now);
        self.started_at = None;
        self.phase = phase;
    }

    fn cancel_to_home(&mut self, now: Instant) {
        self.end(Phase::Idle, now);
        self.captions = Captions::default();
        self.status.clear();
        self.capture_issue = None;
        self.translation_error = None;
        self.speaker_notice.clear();
        self.elapsed_ms = 0;
        self.library.selected = None;
        self.library.show = self.library.commands.is_some();
        self.library.message.clear();
    }

    fn elapsed(&self, now: Instant) -> u64 {
        self.started_at.map_or(self.elapsed_ms, |start| {
            now.duration_since(start).as_millis() as u64
        })
    }

    fn refresh(&mut self) {
        (self.model_view.hy, self.model_view.qwen) = self.model_probe.capabilities();
    }

    fn update_vocabulary(
        &mut self,
        result: Result<recognition::Vocabulary, &'static str>,
        saved: bool,
    ) {
        self.vocabulary_update = Some(match result {
            Ok(v) => {
                if !self.phase.session_active() {
                    self.applied_vocabulary = Some(v.clone());
                    let _ = self.asr.send(AsrCommand::Vocabulary(v.clone()));
                    let _ = self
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
            .capture_issue
            .as_ref()
            .or_else(|| {
                self.inputs
                    .iter()
                    .filter_map(|lane| lane.issue.as_ref())
                    .find(|(action, _)| !action.is_empty())
            })
            .or_else(|| self.inputs.iter().find_map(|lane| lane.issue.as_ref()))
            .map(|(action, message)| (*action, message.as_str()))
            .or_else(|| {
                self.translation_error
                    .as_deref()
                    .map(|message| ("retry_translation", message))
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
                    self.phase,
                    self.elapsed(now),
                )
            } else {
                let (captions, history) = self.captions.history_page();
                (
                    serde_json::json!(captions),
                    serde_json::json!(history),
                    self.phase,
                    self.elapsed(now),
                )
            };
        let mut snapshot = serde_json::json!({
            "phase": phase,
            "status": self.status,
            "action": action,
            "notice_message": notice_message,
            "elapsed_ms": elapsed_ms,
            "models": self.model_view,
            "inputs": { "system": self.inputs[0], "microphone": self.inputs[1] },
            "speaker_notice": self.speaker_notice,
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
