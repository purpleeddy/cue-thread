//! A single Native Messaging connection owns a single desktop draft.
//! Tab PCM never crosses the platform system-audio bridge.
use crate::{
    App, Event, InputSource, Models, Phase, Pipeline, Request, TICK,
    captions::{AudioEvent, CaptionSnapshot, MirroredCaption as Line},
    capture::{Capture, Native},
    live::AudioFeed,
    platform,
    recognition::{Language, LanguagePreference, RecognitionMode, Vocabulary},
    session_store, setup,
    speakers::Profile,
    storage,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    thread,
    time::Instant,
};

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Incoming {
    Hello { version: u8 },
    Start { target: Language },
    Mirror { target: Language },
    Share,
    Audio { seq: u64, pcm: String },
    Caption(Line),
    Remove { id: String },
    Stop,
    Save { title: String },
}

fn read_frame(mut reader: impl Read) -> io::Result<Incoming> {
    let mut prefix = [0; 4];
    reader.read_exact(&mut prefix)?;
    let size = u32::from_le_bytes(prefix) as usize;
    if !(1..=16384).contains(&size) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

pub(super) fn write_frame(value: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut writer = io::stdout().lock();
    writer.write_all(&(bytes.len() as u32).to_le_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn error(message: &str) -> io::Result<()> {
    write_frame(&json!({"type":"error","message":message}))
}

fn model_error(message: &str) -> io::Result<()> {
    write_frame(&json!({"type":"error","code":"models","message":message}))
}

#[derive(Default)]
pub(super) struct Publisher {
    revision: u64,
    recent: HashMap<u64, CaptionSnapshot<String, Profile>>,
    since: Option<i64>,
}

impl Publisher {
    pub fn since(ms: i64) -> Self {
        Self {
            since: Some(ms),
            ..Default::default()
        }
    }
}

pub(super) fn publish(pipeline: &Pipeline, output: &mut Publisher) -> Vec<Value> {
    let mut next = HashMap::with_capacity(output.recent.len());
    let mut frames = Vec::new();
    for row in pipeline.captions.recent(output.since) {
        let previous = output.recent.remove(&row.id);
        let snapshot = if let Some(previous) =
            previous.filter(|p| p.map(String::as_str, |s| s) == row)
        {
            previous
        } else {
            output.revision += 1;
            let mut frame = json!({"type":"caption","id":row.id.to_string(),"revision":output.revision,
                "source_text":row.source,"target_text":row.target,"start_ms":row.start_ms,
                "end_ms":row.end_ms,"final":row.done});
            if let Some(speaker) = row.speaker {
                frame["speaker"] = speaker.name.as_str().into();
                frame["speaker_profile"] = json!(speaker);
            } else if row.microphone {
                frame["speaker"] = "Mic".into();
            }
            if row.clear_translation {
                frame["clear_translation"] = true.into();
            }
            frames.push(frame);
            row.map(|s| (*s).to_owned(), |p| (*p).clone())
        };
        next.insert(snapshot.id, snapshot);
    }
    for prior in output.recent.values().filter(|row| !row.done) {
        output.revision += 1;
        frames.push(json!({"type":"remove","id":prior.id.to_string(),"revision":output.revision}));
    }
    output.recent = next;
    frames
}

struct Tab {
    events: Sender<Event>,
    ring: AudioFeed,
}

impl Capture for Tab {
    fn start_audio(&self, session: u64, source: InputSource, epoch: u64) {
        if source == InputSource::Microphone {
            return Native.start_audio(session, source, epoch);
        }
        let _ = self.events.send(Event::Audio {
            session,
            source,
            epoch,
            event: AudioEvent::Ready,
        });
    }
    fn read_audio(
        &self,
        session: u64,
        source: InputSource,
        epoch: u64,
        start: i64,
        end: i64,
    ) -> Vec<i16> {
        match source {
            InputSource::System => self.ring.read(start, end, Vec::new),
            InputSource::Microphone => Native.read_audio(session, source, epoch, start, end),
        }
    }
    fn freeze_audio(&self, session: u64, source: InputSource, epoch: u64) -> i64 {
        match source {
            InputSource::System => self.ring.end(),
            InputSource::Microphone => Native.freeze_audio(session, source, epoch),
        }
    }
    fn stop_audio(&self, session: u64, source: InputSource, epoch: u64) {
        if source == InputSource::Microphone {
            Native.stop_audio(session, source, epoch);
        }
    }
    fn start_standby(&self, session: u64, epoch: u64) -> bool {
        Native.start_standby(session, epoch)
    }
    fn set_gate(&self, session: u64, epoch: u64, open: bool) -> Option<i64> {
        Native.set_gate(session, epoch, open)
    }
}

impl Tab {
    fn append(&self, seq: u64, pcm: &str) -> io::Result<AudioEvent> {
        if seq != self.ring.end() as u64 / 40 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let bytes = STANDARD
            .decode(pcm)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        if bytes.len() != 1280 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let samples: Vec<_> = bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        let peak = samples
            .iter()
            .map(|s| s.unsigned_abs())
            .max()
            .unwrap_or_default();
        self.ring.append_press(samples);
        Ok(AudioEvent::Pcm {
            end_ms: self.ring.end(),
            peak,
        })
    }
}

pub(super) fn allowed_origin() -> Option<&'static str> {
    let origin = option_env!("CUE_CHROME_ORIGIN")?;
    let id = origin
        .strip_prefix("chrome-extension://")?
        .strip_suffix('/')?;
    (!cfg!(feature = "private-cli")
        && id.len() == 32
        && id.bytes().all(|b| (b'a'..=b'p').contains(&b)))
    .then_some(origin)
}

pub(super) fn run(origin: Option<String>) {
    if origin.is_none() || origin.as_deref() != allowed_origin() {
        return;
    }
    if let Err(reason) = connect()
        && reason.kind() != io::ErrorKind::UnexpectedEof
    {
        let _ = error("CueThread could not start the requested session.");
    }
}

fn connect() -> io::Result<()> {
    if !matches!(read_frame(io::stdin())?, Incoming::Hello { version: 1 }) {
        return error("Unsupported protocol version.");
    }
    let probe = Models::new();
    let available = cfg!(target_os = "macos") && probe.capabilities() == (true, true);
    let targets = if available {
        json!(["ko", "en"])
    } else {
        json!([])
    };
    write_frame(&json!({"type":"ready","targets":targets,"speaker_profiles":true}))?;
    let (target, mirror) = match read_frame(io::stdin())? {
        Incoming::Share => {
            return crate::share::relay()
                .or_else(|_| error("Choose Share with Chrome in a live CueThread session first."));
        }
        Incoming::Start { target } => (target, false),
        Incoming::Mirror { target } => (target, true),
        _ => return error("Expected a session request."),
    };
    if !mirror && !available {
        return model_error("Install and activate local models in CueThread first.");
    }
    let (events, inbox) = mpsc::channel();
    let ui = events.clone();
    let state = thread::spawn(move || {
        let tab = Arc::new(Tab {
            events: events.clone(),
            ring: AudioFeed::for_press(),
        });
        let (mut app, workers) = App::launch(
            &events,
            tab.clone(),
            probe.worker_models(),
            probe.worker_models(),
            probe,
            false,
        );
        let (library, worker) = session_store::start(events.clone());
        app.library.commands = Some(library);
        if let Err(reason) = session(&mut app, &tab, inbox, target, mirror)
            && reason.kind() == io::ErrorKind::InvalidData
        {
            let _ = error("Invalid message or missing audio frame.");
        }
        app.shutdown(workers);
        let _ = worker.join();
        #[cfg(target_os = "macos")]
        platform::stop_window();
        #[cfg(not(target_os = "macos"))]
        std::process::exit(0);
    });
    #[cfg(target_os = "macos")]
    platform::run_companion(ui.clone());
    #[cfg(not(target_os = "macos"))]
    platform::run(ui.clone());
    let _ = ui.send(Event::ChromeWindowClosed);
    let _ = state.join();
    Ok(())
}

fn read_commands(events: Sender<Event>) {
    // Bound pending audio even if the event loop is waiting for a model.
    let (ack, wait) = mpsc::sync_channel(1);
    loop {
        match read_frame(io::stdin()) {
            Ok(command) => {
                if events.send(Event::Chrome(command, ack.clone())).is_err() || wait.recv().is_err()
                {
                    return;
                }
            }
            Err(reason) => {
                if reason.kind() == io::ErrorKind::InvalidData {
                    let _ = error("Invalid message.");
                }
                let _ = events.send(Event::Shutdown);
                return;
            }
        }
    }
}

fn start_tab(
    app: &mut App,
    mut chooser: crate::chooser::Chooser,
    mut details: Value,
    directory: Option<std::path::PathBuf>,
) -> bool {
    // A runtime probe alone cannot validate the saved translator for this
    // language route. The desktop chooser excludes failed and unsupported
    // pairs, but can keep a working quick pick when its base failed a test.
    chooser.inventory(&details);
    if chooser.local_profile().is_none() {
        return false;
    }
    app.pipeline.chooser = chooser;
    app.setup.take_checks(&mut details);
    app.model_view.details = details;
    // The companion handles UI Ready after startup, when glossary changes
    // are already locked for the session.
    app.update_vocabulary(Vocabulary::load_from(directory.as_deref()), false);
    app.pipeline.ptt.load(directory);
    app.start(Instant::now());
    matches!(app.pipeline.phase, Phase::Starting | Phase::Live)
}

fn session(
    app: &mut App,
    tab: &Tab,
    inbox: mpsc::Receiver<Event>,
    target: Language,
    mirror: bool,
) -> io::Result<()> {
    let events = &tab.events;
    app.chrome = Some(if mirror { "mirror" } else { "tab" });
    let mut language = LanguagePreference::load(storage::data_dir(), false);
    language.settings.target = target;
    language.settings.recognition = RecognitionMode::Auto;
    language.bilingual = true;
    app.language = Some(language);
    app.refresh();
    if mirror {
        app.library.draft = session_store::Draft::start();
        app.pipeline.phase = Phase::Live;
        app.pipeline.target = target;
        app.pipeline.started_at = Some(Instant::now());
        app.pipeline.inputs[0].state = crate::pipeline::InputPhase::Active;
    } else {
        let Ok((chooser, details)) = setup::read_only_inventory(app.performance_context()) else {
            return model_error("Could not check the installed CueThread models.");
        };
        if !start_tab(app, chooser, details, storage::data_dir()) {
            return model_error(
                "Check the selected models in CueThread before translating this tab.",
            );
        }
    }
    write_frame(&json!({"type":"started","target":target}))?;
    let reader = events.clone();
    thread::spawn(move || read_commands(reader));
    let mut publisher = Publisher::default();
    let mut ids = HashMap::new();
    let mut previous = Instant::now() - TICK;
    let mut stopped = false;
    loop {
        let event = match inbox.recv_timeout(TICK) {
            Ok(Event::ChromeWindowClosed) => return write_frame(&json!({"type":"closed"})),
            Ok(Event::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Ok(event) => Some(event),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        };
        let now = Instant::now();
        let running = matches!(app.pipeline.phase, Phase::Live | Phase::Starting);
        let event = match event {
            Some(Event::Chrome(command, ack)) => {
                let _ = ack.send(());
                match command {
                    Incoming::Audio { seq, pcm } if !mirror && running => Some(Event::Audio {
                        session: app.pipeline.session,
                        source: InputSource::System,
                        epoch: app.pipeline.inputs[0].epoch,
                        event: tab.append(seq, &pcm)?,
                    }),
                    Incoming::Caption(line) if mirror && running => {
                        if line.id.is_empty()
                            || line.id.len() > 128
                            || line.start_ms < 0
                            || line.end_ms < line.start_ms
                            || line.end_ms > 604800000
                            || line.speaker_profile.as_ref().is_some_and(|p| {
                                p.id.is_empty()
                                    || p.id.len() > 32
                                    || !p.id.bytes().all(|b| b.is_ascii_digit())
                                    || p.name.trim().is_empty()
                                    || p.name.len() > 128
                                    || p.name.contains(char::is_control)
                                    || p.avatar >= 12
                                    || p.color >= 8
                            })
                        {
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        let next = ids.len() as u64 + 1;
                        if next > 8192 && !ids.contains_key(&line.id) {
                            return error("Caption limit reached.");
                        }
                        let id = *ids.entry(line.id.clone()).or_insert(next);
                        app.dirty |= app.pipeline.captions.mirror(id, line);
                        None
                    }
                    Incoming::Remove { id } if mirror && running => {
                        if let Some(&id) = ids.get(&id) {
                            let withdrawal = crate::sentences::Withdrawal {
                                id,
                                replacement: None,
                            };
                            app.dirty |= app.pipeline.captions.withdraw(
                                InputSource::System,
                                &withdrawal,
                                now,
                            );
                        }
                        None
                    }
                    Incoming::Stop => Some(Event::Ui(Request::Stop)),
                    Incoming::Save { title } if app.can_save() && !app.library.busy => {
                        Some(Event::Ui(Request::SaveSession { title }))
                    }
                    Incoming::Save { .. } => {
                        error("Stop and wait for captions before saving.")?;
                        None
                    }
                    Incoming::Audio { .. } | Incoming::Caption(_) | Incoming::Remove { .. }
                        if !running =>
                    {
                        None
                    }
                    _ => return Err(io::ErrorKind::InvalidData.into()),
                }
            }
            // Only the local window can opt in to microphone capture. No system,
            // archive browsing, provider changes or recording in this process.
            Some(Event::Ui(request)) => match request {
                Request::Ready
                | Request::Stop
                | Request::SaveSession { .. }
                | Request::LoadOlderCaptions
                | Request::LoadNewerCaptions
                | Request::PauseCaptionFollow
                | Request::ShowLatestCaptions => Some(Event::Ui(request)),
                Request::ToggleMicrophone
                | Request::RetryMicrophone
                | Request::OpenMicrophonePermissions
                | Request::PttHeld { .. }
                | Request::PttShortcut { .. }
                | Request::SetMicrophoneMode { .. }
                    if !mirror && running =>
                {
                    Some(Event::Ui(request))
                }
                Request::CancelToHome if !app.library.busy => {
                    return write_frame(&json!({"type":"closed"}));
                }
                _ => None,
            },
            Some(Event::Library(session_store::Change::Saved(Ok(_)))) => {
                return write_frame(&json!({"type":"saved"}));
            }
            Some(Event::Library(session_store::Change::Saved(Err(message)))) => {
                error("Could not save captions.")?;
                Some(Event::Library(session_store::Change::Saved(Err(message))))
            }
            other => other,
        };
        if let Some(event) = event {
            if mirror && running && matches!(event, Event::Ui(Request::Stop)) {
                app.pipeline.end(Phase::Stopped, now);
                app.dirty = true;
            } else {
                app.handle(event, events, now);
            }
        }
        if !mirror {
            app.pump(now);
        }
        if app.pipeline.phase == Phase::Error {
            return model_error("Local recognition failed. Check CueThread models.");
        }
        let finished = app.pipeline.phase == Phase::Stopped;
        if app.dirty && (previous.elapsed() >= TICK || finished) {
            if !mirror && !stopped {
                for frame in publish(&app.pipeline, &mut publisher) {
                    write_frame(&frame)?;
                }
            }
            if app.window_ready {
                app.show(now);
            }
            previous = now;
        }
        if finished && !stopped {
            write_frame(&json!({"type":"stopped","timed_out":app.pipeline.stop_timed_out}))?;
            stopped = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab_app() -> App {
        let mut app = App::new(
            Arc::default(),
            mpsc::channel().0,
            mpsc::channel().0,
            mpsc::sync_channel(1).0,
            Arc::new(crate::capture::Silent),
            Models::new(),
        );
        app.model_view.hy = true;
        app.model_view.qwen = true;
        app
    }

    fn tab_inventory() -> Value {
        json!({"active":"light", "profiles":[
            {"id":"light","qwen":"qwen06","hy":"hy18q4","translation":"Q4","installed":true},
            {"id":"balanced","qwen":"qwen06","hy":"hy18q8","translation":"Q8","installed":true,
              "test_deferred":true,"suitability":"possible_lag"}
        ]})
    }

    #[test]
    fn tab_uses_saved_translator_and_speaker_setting_without_writing_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let directory = Some(dir.path().to_owned());
        let file = dir.path().join("translations.json");
        let prefs = br#"{"base":"light","local":"local:hy18q8"}"#;
        std::fs::write(&file, prefs).unwrap();
        for enabled in [false, true] {
            let mut details = tab_inventory();
            details["speaker_enabled"] = enabled.into();
            details["profiles"][0]["failed"] = true.into();
            let mut app = tab_app();
            let chooser = crate::chooser::Chooser::read_only(directory.clone());
            assert!(start_tab(&mut app, chooser, details, directory.clone()));
            assert_eq!(app.pipeline.speaker_enabled, enabled);
            let translator = app.pipeline.chooser.profile_at(0).unwrap();
            assert_eq!(translator.id, "balanced");
            assert!(!translator.allow_fallback);
        }
        // A missing quick pick can fall back for this tab only.
        let mut details = tab_inventory();
        details["profiles"][1]["installed"] = false.into();
        let mut app = tab_app();
        let chooser = crate::chooser::Chooser::read_only(directory.clone());
        assert!(start_tab(&mut app, chooser, details, directory));
        assert_eq!(app.pipeline.chooser.local_profile(), Some("light"));
        assert_eq!(std::fs::read(file).unwrap(), prefs);
    }

    #[test]
    fn tab_loads_desktop_vocabulary_before_worker_warmup_and_ui_ready() {
        use crate::{AsrCommand, TranslationCommand};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("vocabulary.json");
        for (target, enabled) in [
            (Language::Ko, true),
            (Language::Ko, false),
            (Language::En, true),
        ] {
            let vocabulary = Vocabulary {
                enabled,
                terms: vec![("Beam".into(), "빔".into())],
            };
            let saved = serde_json::to_vec(&vocabulary).unwrap();
            std::fs::write(&file, &saved).unwrap();
            let mut app = tab_app();
            let mut language = LanguagePreference::load(None, true);
            language.settings.target = target;
            app.language = Some(language);
            let (asr_tx, asr) = mpsc::channel();
            let (translator_tx, translator) = mpsc::channel();
            app.pipeline.asr = asr_tx;
            app.pipeline.translator = translator_tx;
            assert!(start_tab(
                &mut app,
                Default::default(),
                tab_inventory(),
                Some(dir.path().into())
            ));
            assert!(!app.window_ready);
            assert_eq!(app.applied_vocabulary.as_ref(), Some(&vocabulary));
            let commands: Vec<_> = asr.try_iter().collect();
            let [.., AsrCommand::Vocabulary(hints), AsrCommand::Warm { .. }] = commands.as_slice()
            else {
                panic!("missing glossary before ASR warmup");
            };
            if target == Language::Ko {
                assert_eq!(hints, &vocabulary);
            } else {
                assert_eq!(hints, &Vocabulary::default());
            }
            assert!(
                matches!(translator.try_recv(), Ok(TranslationCommand::Vocabulary(v)) if v == vocabulary)
            );
            assert!(matches!(
                translator.try_recv(),
                Ok(TranslationCommand::Run { work: None, .. })
            ));
            app.handle(
                Event::Ui(Request::Ready),
                &mpsc::channel().0,
                Instant::now(),
            );
            assert!(asr.try_recv().is_err() && translator.try_recv().is_err());
            assert_eq!(std::fs::read(&file).unwrap(), saved);
        }
    }

    #[test]
    fn tab_rejects_an_unusable_selection_before_starting_audio() {
        for (key, value) in [
            ("failed", json!(true)),
            ("needs_review", json!(true)),
            ("suitability", json!("unsupported")),
            ("installed", json!(false)),
        ] {
            let mut app = tab_app();
            let mut details = tab_inventory();
            details["profiles"][0][key] = value;
            assert!(!start_tab(&mut app, Default::default(), details, None));
            assert_eq!(app.pipeline.session, 0);
        }
        let mut app = tab_app();
        app.model_view.hy = false;
        let details = tab_inventory();
        assert!(!start_tab(&mut app, Default::default(), details, None));
        assert_eq!(app.pipeline.session, 0);
    }

    #[test]
    fn native_frame_bounds_and_schema() {
        let frame = |v: &str| [(v.len() as u32).to_le_bytes().as_slice(), v.as_bytes()].concat();
        assert!(matches!(
            read_frame(&frame(r#"{"type":"hello","version":1}"#)[..]),
            Ok(Incoming::Hello { version: 1 })
        ));
        assert!(read_frame(&frame(r#"{"type":"start","target":"ko","mic":true}"#)[..]).is_err());
        assert!(read_frame(&frame(r#"{"type":"start","target":"fr"}"#)[..]).is_err());
        assert!(read_frame(&u32::MAX.to_le_bytes()[..]).is_err());
        assert!(read_frame(&[0u8; 4][..]).is_err());
    }
    #[test]
    fn tab_pcm_contiguous_exact_and_bounded() {
        let tab = Tab {
            events: mpsc::channel().0,
            ring: AudioFeed::for_press(),
        };
        let bytes = STANDARD.encode([1u8, 128].repeat(640));
        assert!(tab.append(0, "AA==").is_err());
        assert!(tab.append(1, &bytes).is_err());
        assert!(matches!(
            tab.append(0, &bytes),
            Ok(AudioEvent::Pcm {
                end_ms: 40,
                peak: 32767
            })
        ));
        assert!(tab.append(0, &bytes).is_err());
        assert_eq!(
            tab.read_audio(1, InputSource::System, 1, 0, 40),
            vec![-32767; 640]
        );
        for seq in 1..=1500 {
            tab.append(seq, &bytes).unwrap();
        }
        assert!(tab.read_audio(1, InputSource::System, 1, 0, 40).is_empty());
        assert_eq!(tab.freeze_audio(1, InputSource::System, 1), 60040);
    }
    #[test]
    fn mirror_versions_and_explicit_archive() {
        let mut rows = crate::captions::Captions::default();
        let line = |revision, text: &str| Line {
            id: "a".into(),
            revision,
            source_text: "one".into(),
            target_text: text.into(),
            start_ms: 0,
            end_ms: 40,
            r#final: true,
            clear_translation: false,
            speaker_profile: Some(Profile {
                id: "1".into(),
                name: "아늑한 잎새".into(),
                avatar: 0,
                color: 2,
            }),
        };
        let mut rejected = line(1, "");
        rejected.r#final = false;
        rejected.clear_translation = true;
        assert!(rows.mirror(1, rejected));
        assert!(rows.recent(None).next().unwrap().clear_translation);
        assert!(rows.mirror(1, line(2, "하나")));
        assert!(!rows.mirror(1, line(1, "둘")));
        assert_eq!(rows.archive()[0].korean, "하나");
        assert_eq!(rows.archive()[0].speaker.as_ref().unwrap().id, "1");
        assert_eq!(rows.recent(None).next().unwrap().speaker.unwrap().color, 2);
    }
}
