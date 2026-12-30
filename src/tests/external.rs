// Offline tests use a fake channel. The separate ignored trial requires an
// explicit CLI model and sends only its fixed synthetic test sentences.
#[cfg(target_os = "macos")]
#[path = "external_live.rs"]
mod live_trial;

use super::*;
use crate::{
    App, InputSource, Phase, Pipeline, Request, TranslationCommand, capture::Silent,
    models::Models, sentences::Piece, session_store,
};
use std::{
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

const ID: &str = "codex:example";
const TEXT: &str = "Please send the schedule.";
type Jobs = Receiver<(u64, Task)>;

fn with_inventory(inventory: Inventory) -> (External, Jobs) {
    let (queue, jobs) = mpsc::sync_channel(1);
    let engine = External {
        inventory,
        worker: Some(Worker {
            queue: Some(queue),
            current: Arc::default(),
            handle: None,
        }),
        ..Default::default()
    };
    (engine, jobs)
}

fn connected() -> (External, Jobs) {
    let (mut engine, jobs) = with_inventory(Inventory {
        installed: Provider::ALL.to_vec(),
        ..Default::default()
    });
    connect(&mut engine, &jobs, "codex");
    (engine, jobs)
}

fn connect(engine: &mut External, jobs: &Jobs, provider: &str) {
    engine.connect(provider, true);
    let (serial, Task::Discover(discovered)) = jobs.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(discovered, provider);
    let models = vec![private_providers::ModelChoice {
        id: "example".into(),
        name: "Example".into(),
        efforts: vec!["low".into()],
        default_effort: Some("low".into()),
        has_persistent: false,
    }];
    engine.handle(
        Reply {
            serial,
            outcome: Outcome::Models(Ok(models)),
        },
        &mut Captions::default(),
    );
}

fn selection(automatic: bool) -> Selection {
    Selection {
        id: ID.into(),
        effort: "low".into(),
        automatic,
        confirmed: true,
        warning_token: None,
        consent_version: Some(0),
    }
}

fn source(captions: &mut Captions, id: u64, at: i64, text: &str, done: bool) -> u64 {
    captions.ingest(id, at, at + 600, done, text, vec![], false, Instant::now());
    let rows = json!(captions.history_page().0);
    let expected = id.to_string();
    rows.as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == expected)
        .unwrap()["review_version"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

fn receive(jobs: &Jobs, expected: &str) -> u64 {
    receive_from(jobs, "codex", expected)
}

fn receive_from(jobs: &Jobs, service: &str, expected: &str) -> u64 {
    let (
        serial,
        Task::Translate {
            provider,
            model,
            effort,
            english,
        },
    ) = jobs.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (provider, model.as_str(), effort.as_str()),
        (service, "example", "low")
    );
    assert_eq!(english, expected);
    serial
}

fn reply(serial: u64, korean: &str) -> Reply {
    Reply {
        serial,
        outcome: Outcome::Text(Ok(korean.to_owned())),
    }
}

fn view(engine: &External) -> Value {
    let mut view = json!({});
    engine.annotate(&mut view);
    view
}

#[test]
fn provider_inventory_ignores_unavailable_connections() {
    assert_eq!(view(&External::default()), json!({}));
    let (mut engine, jobs) = with_inventory(Inventory::default());
    let empty = view(&engine);
    assert_eq!(empty["provider_scan"], "ready");
    assert_eq!(empty["providers"], json!([]));
    assert_eq!(empty["provider_issues"], json!({}));
    engine.inventory.invalid.push(Provider::Codex);
    assert_eq!(view(&engine)["provider_issues"], json!({"codex":"invalid"}));
    engine.inventory.failed.push(Provider::Claude);
    assert_eq!(
        view(&engine)["provider_issues"],
        json!({"codex":"invalid","claude":"failed"})
    );
    engine.inventory.failed.clear();
    engine.inventory.installed.push(Provider::Claude);
    assert_eq!(view(&engine)["provider_issues"], json!({"codex":"invalid"}));
    engine.inventory.invalid.clear();
    let before = view(&engine);
    assert_eq!(before["provider_scan"], "ready");
    assert_eq!(before["providers"], json!(["claude"]));
    for id in [
        "codex",
        "antigravity",
        "agy",
        "cursor",
        "grok-bot",
        "bogus",
        "../claude",
    ] {
        engine.connect(id, true);
        engine.connect(id, false);
    }
    assert_eq!(view(&engine), before);
    assert!(jobs.try_recv().is_err());
    connect(&mut engine, &jobs, "claude");
    assert_eq!(view(&engine)["providers"], json!(["claude"]));
}

#[cfg(target_os = "macos")]
#[test]
fn refreshing_runs_separately_and_preserves_review_consent_and_disconnect() {
    let (mut engine, jobs) = connected();
    assert!(engine.select(&selection(false), 0));
    let mut captions = Captions::default();
    let version = source(&mut captions, 1, 0, TEXT, true);
    engine.review(&captions, ID, 1, version, true);
    let serial = receive(&jobs, TEXT);
    let (events, inbox) = mpsc::channel();
    let caller = thread::current().id();
    engine.start_scan(&events, move || {
        assert_ne!(thread::current().id(), caller);
        Inventory::default()
    });
    engine.start_scan(&events, || panic!("duplicate scan"));
    assert_eq!(view(&engine)["provider_scan"], "checking");
    assert_eq!(
        view(&engine)["providers"],
        json!(["codex", "claude", "antigravity"])
    );
    let Event::TranslationProviders(inventory) =
        inbox.recv_timeout(Duration::from_secs(2)).unwrap()
    else {
        panic!()
    };
    engine.scanned(inventory);
    let after = view(&engine);
    assert_eq!(after["provider_scan"], "ready");
    assert_eq!(after["providers"], json!(["codex"]));
    assert_eq!(after["provider_issues"], json!({"codex": "missing"}));
    assert_eq!(after["selected"], ID);
    assert_eq!(after["reviewing"], "1");
    assert_eq!(after["approved"], json!(["codex"]));
    assert_eq!(after["consent_version"], 0);
    assert_eq!(
        engine
            .worker
            .as_ref()
            .unwrap()
            .current
            .load(Ordering::Acquire),
        serial
    );
    engine.handle(reply(serial, "일정을 보내 주세요."), &mut captions);
    assert_eq!(captions.archive()[0].korean, "일정을 보내 주세요.");
    assert!(!engine.select(&selection(true), 0));
    let version = source(&mut captions, 2, 1_000, TEXT, true);
    engine.review(&captions, ID, 2, version, true);
    assert!(jobs.try_recv().is_err());
    engine.connect("codex", false);
    assert_eq!(view(&engine)["providers"], json!([]));
    assert_eq!(view(&engine)["provider_issues"], json!({}));
    engine.connect("codex", true);
    assert!(jobs.try_recv().is_err());
    // A later refresh can add a newly installed service without restarting.
    engine.start_scan(&events, || Inventory {
        installed: vec![Provider::Claude],
        ..Default::default()
    });
    let Event::TranslationProviders(inventory) =
        inbox.recv_timeout(Duration::from_secs(2)).unwrap()
    else {
        panic!()
    };
    engine.scanned(inventory);
    assert_eq!(view(&engine)["providers"], json!(["claude"]));
    connect(&mut engine, &jobs, "claude");
}

#[cfg(target_os = "macos")]
#[test]
fn losing_the_verified_cli_stops_automatic_sending_until_a_fresh_opt_in() {
    let (mut engine, jobs) = connected();
    assert!(engine.select(&selection(true), 0));
    let mut captions = Captions::default();
    source(&mut captions, 1, 0, TEXT, true);
    engine.on_final(&mut captions, 1);
    let serial = receive(&jobs, TEXT);
    let stale = Selection {
        consent_version: Some(engine.consent_version),
        ..selection(true)
    };
    engine.scanned(Inventory {
        invalid: vec![Provider::Codex],
        ..Default::default()
    });
    assert_eq!(view(&engine)["provider_issues"], json!({"codex":"invalid"}));
    assert_eq!(view(&engine)["providers"], json!(["codex"]));
    assert!(engine.selected.is_none() && !engine.reviewing());
    assert!(engine.notice.contains("기기 번역"));
    engine.handle(reply(serial, "늦은 응답입니다."), &mut captions);
    assert!(captions.archive()[0].korean.is_empty());
    engine.scanned(Inventory {
        installed: vec![Provider::Codex],
        ..Default::default()
    });
    assert!(!engine.select(&stale, 0));
    source(&mut captions, 2, 1_000, TEXT, true);
    engine.on_final(&mut captions, 2);
    assert!(jobs.try_recv().is_err());
}

#[test]
fn retrying_antigravity_discovery_never_sends_a_caption_or_inherits_a_grant() {
    let (mut engine, jobs) = connected();
    assert!(engine.select(&selection(false), 0));
    engine.connect("antigravity", true);
    let (serial, Task::Discover("antigravity")) = jobs.try_recv().unwrap() else {
        panic!()
    };
    let mut captions = Captions::default();
    engine.handle(
        Reply {
            serial,
            outcome: Outcome::Models(Err("로그인이 필요합니다.".into())),
        },
        &mut captions,
    );
    let status = view(&engine);
    assert_eq!(
        status["connection_error"],
        json!({"provider":"antigravity","message":"로그인이 필요합니다.","attempt":2})
    );
    assert!(status["notice"].is_null());
    assert_eq!(status["selected"], ID);
    connect(&mut engine, &jobs, "antigravity");
    assert!(view(&engine)["connection_error"].is_null());
    assert_eq!(view(&engine)["selected"], ID);
    assert_eq!(view(&engine)["approved"], json!(["codex"]));
    let mut grant = Selection {
        id: "antigravity:example".into(),
        confirmed: false,
        ..selection(false)
    };
    assert!(!engine.select(&grant, 0));
    grant.automatic = true;
    assert!(!engine.select(&grant, 0));
    source(&mut captions, 1, 0, TEXT, true);
    engine.on_final(&mut captions, 1);
    assert!(jobs.try_recv().is_err());
    grant.confirmed = true;
    assert!(engine.select(&grant, 1_000));
    engine.on_final(&mut captions, 1);
    assert!(jobs.try_recv().is_err());
    source(&mut captions, 2, 2_000, TEXT, true);
    engine.on_final(&mut captions, 2);
    let serial = receive_from(&jobs, "antigravity", TEXT);
    engine.handle(reply(serial, "일정을 보내 주세요."), &mut captions);
    assert_eq!(captions.archive()[1].korean, "일정을 보내 주세요.");
}

#[test]
fn consent_is_scoped_to_the_provider_session_and_mode() {
    let (mut engine, _) = connected();
    let mut manual = selection(false);
    manual.confirmed = false;
    assert!(!engine.select(&manual, 0));
    for invalid in [
        Selection {
            consent_version: None,
            ..selection(false)
        },
        Selection {
            id: "claude:example".into(),
            ..selection(false)
        },
        Selection {
            effort: "unknown".into(),
            ..selection(false)
        },
    ] {
        assert!(!engine.select(&invalid, 0));
    }
    assert!(engine.select(&selection(false), 0));
    let mut automatic = selection(true);
    automatic.confirmed = false;
    assert!(!engine.select(&automatic, 0));
    assert!(engine.select(&selection(true), 0));
    assert!(!engine.select(&selection(true), 0));
    let before_stop = Selection {
        consent_version: Some(engine.consent_version),
        ..selection(true)
    };
    engine.return_local();
    assert!(!engine.select(&before_stop, 0));
    assert!(!engine.select(&selection(true), 0));
    automatic.consent_version = Some(engine.consent_version);
    assert!(!engine.select(&automatic, 0));
    manual.consent_version = Some(engine.consent_version);
    assert!(engine.select(&manual, 0));
    engine.reset_session();
    assert!(!engine.select(&manual, 0));
    assert!(!engine.select(&selection(true), 0));
    let mut fresh = selection(true);
    fresh.consent_version = Some(engine.consent_version);
    assert!(engine.select(&fresh, 0));
    engine.connect("codex", false);
    assert!(!engine.select(&fresh, 0));
}

#[test]
fn late_approval_cannot_reenable_a_reconnected_service() {
    let (mut engine, jobs) = connected();
    let stale = selection(true);
    engine.connect("codex", false);
    connect(&mut engine, &jobs, "codex");
    assert!(!engine.select(&stale, 0));
    let mut fresh = selection(true);
    fresh.consent_version = Some(engine.consent_version);
    assert!(engine.select(&fresh, 0));
}

#[test]
fn model_efforts_round_trip_without_authorizing_persistent_or_implicit_overrides() {
    let (mut engine, _) = connected();
    let model = engine.choices.first_mut().unwrap();
    model.efforts = ["low", "medium", "high", "xhigh", "max", "ultra"]
        .map(String::from)
        .to_vec();
    model.has_persistent = true;
    let menu = json!(engine.choices);
    assert_eq!(menu[0]["default_effort"], "low");
    assert_eq!(menu[0]["has_persistent"], true);
    for effort in ["low", "medium", "high", "xhigh", "max", "ultra"] {
        let mut input = selection(false);
        input.effort = effort.into();
        assert!(engine.select(&input, 0));
        let mut view = json!({});
        engine.annotate(&mut view);
        assert_eq!(view["effort"], effort);
    }
    let mut input = selection(false);
    for illegal in ["persistent", "", "ultracode", "bogus"] {
        input.effort = illegal.into();
        assert!(!engine.select(&input, 0));
    }
    engine.choices[0].efforts.clear();
    assert!(!engine.select(&selection(false), 0));
    input.effort.clear();
    assert!(engine.select(&input, 0));
}

#[test]
fn manual_review_binds_the_exact_displayed_english_and_session() {
    let (mut engine, jobs) = connected();
    assert!(engine.select(&selection(false), 0));
    let mut captions = Captions::default();
    let old = source(&mut captions, 7, 0, TEXT, true);
    engine.on_final(&mut captions, 7);
    let updated = "Please send the schedule to Michael.";
    let version = source(&mut captions, 7, 0, updated, true);
    assert_ne!(version, old);
    engine.review(&captions, ID, 7, old, true);
    engine.review(&captions, "claude:other", 7, version, true);
    engine.review(&captions, ID, 7, version, false);
    assert!(jobs.try_recv().is_err());
    engine.review(&captions, ID, 7, version, true);
    let serial = receive(&jobs, updated);
    source(&mut captions, 7, 0, "The schedule has changed.", true);
    engine.handle(reply(serial, "옛 문장입니다."), &mut captions);
    assert!(captions.archive()[0].korean.is_empty());
    let mut other = Captions::default();
    source(&mut other, 7, 0, updated, true);
    engine.review(&other, ID, 7, version, true);
    assert!(jobs.try_recv().is_err());
}

#[test]
fn automatic_translation_skips_older_speech_mixed_text_duplicates_and_backlog() {
    let (mut engine, jobs) = connected();
    assert!(engine.select(&selection(true), 1_000));
    let mut captions = Captions::default();
    source(&mut captions, 1, 900, "Please send", false);
    source(&mut captions, 1, 1_100, TEXT, true);
    engine.on_final(&mut captions, 1);
    for (id, text, done) in [
        (2, "아직입니다.", true),
        (3, "Use 서울.", true),
        (4, "In progress", false),
    ] {
        source(&mut captions, id, id as i64 * 2000, text, done);
        engine.on_final(&mut captions, id);
    }
    assert!(jobs.try_recv().is_err());
    let version = source(&mut captions, 5, 10_000, TEXT, true);
    engine.on_final(&mut captions, 5);
    engine.on_final(&mut captions, 5);
    let serial = receive(&jobs, TEXT);
    source(&mut captions, 6, 12_000, "This is local only.", true);
    engine.on_final(&mut captions, 6);
    assert_eq!(engine.skipped, 1);
    engine.handle(reply(serial, "일정을 보내 주세요."), &mut captions);
    engine.on_final(&mut captions, 5);
    engine.review(&captions, ID, 5, version, true);
    engine.on_final(&mut captions, 6);
    assert!(jobs.try_recv().is_err());
    assert_eq!(
        captions
            .archive()
            .iter()
            .filter(|row| row.korean == "일정을 보내 주세요.")
            .count(),
        1
    );
}

// Exercise the live scheduler with both worker queues observable. No device,
// installed model, user transcript or provider account is needed.
fn live(automatic: bool, from_ms: i64) -> (Pipeline, Jobs, Receiver<TranslationCommand>) {
    let (mut external, jobs) = connected();
    assert!(external.select(&selection(automatic), from_ms));
    let (translator, local) = mpsc::channel();
    let mut pipeline = Pipeline::new(
        Arc::default(),
        mpsc::channel().0,
        translator,
        mpsc::sync_channel(1).0,
        Arc::new(Silent),
    );
    pipeline.phase = Phase::Live;
    pipeline.translation_warm = true;
    pipeline.speaker_timeline = false;
    pipeline.chooser.external = external;
    (pipeline, jobs, local)
}

fn speak(pipeline: &mut Pipeline, id: u64, text: &str, is_final: bool, now: Instant) {
    let start_ms = id as i64 * 2_000;
    pipeline.add_caption(
        InputSource::System,
        Piece {
            id,
            start_ms,
            end_ms: start_ms + 1200,
            text: text.into(),
            finality: crate::sentences::Finality::from_asr(is_final),
        },
        now,
    );
}

fn local_result(
    pipeline: &mut Pipeline,
    local: &Receiver<TranslationCommand>,
    id: u64,
    now: Instant,
) {
    let TranslationCommand::Run {
        session,
        work: Some(work),
        ..
    } = local.try_recv().unwrap()
    else {
        panic!("expected a local translation");
    };
    assert_eq!(work.id, id);
    pipeline.handle(
        Event::Translation {
            session,
            work: Some(work),
            result: Ok("기기 번역입니다.".into()),
        },
        now,
        |_, _| {},
    );
}

#[test]
fn automatic_translation_uses_the_cli_once_without_a_local_draft_or_second_translation() {
    let (mut p, jobs, local) = live(true, 0);
    let now = Instant::now();
    let ready = now + Duration::from_secs(1);
    speak(&mut p, 1, "Please send the schedule, and", false, now);
    assert!(p.pump(ready).is_none());
    assert!(jobs.try_recv().is_err());
    speak(&mut p, 1, TEXT, true, ready);
    let serial = receive(&jobs, TEXT);
    let deadline = p
        .chooser
        .external
        .pending
        .as_ref()
        .unwrap()
        .live_deadline
        .unwrap();
    let just_in_time = deadline - Duration::from_nanos(1);
    assert!(p.pump(ready).is_none());
    assert!(p.pump(just_in_time).is_none());
    assert!(p.captions.archive()[0].korean.is_empty());
    p.chooser.external.handle_at(
        reply(serial, "일정을 보내 주세요."),
        &mut p.captions,
        just_in_time,
    );
    assert!(p.pump(deadline).is_none());
    assert!(local.try_recv().is_err() && jobs.try_recv().is_err());
    assert_eq!(p.captions.archive()[0].korean, "일정을 보내 주세요.");
    assert_eq!(p.captions.evaluation_pending(), (0, 0));
    assert_eq!(json!(p.captions.views())[0]["revised"], false);
}

#[test]
fn interrupted_capture_and_failed_drains_keep_the_draft_on_device() {
    use crate::{
        captions::AudioEvent,
        live::AsrEvent,
        pipeline::{InputLane, InputPhase},
    };
    let now = Instant::now();
    for (capture_error, draining) in [(true, false), (false, false), (false, true)] {
        let (mut p, jobs, local) = live(true, 0);
        let session = p.session;
        let source = if draining {
            InputSource::Microphone
        } else {
            InputSource::System
        };
        let epoch = 3;
        let lane = InputLane {
            state: InputPhase::Active,
            epoch,
            feed: Some(Arc::default()),
            ..InputLane::new(true)
        };
        if draining {
            p.drains[source.index()].push_back(lane);
        } else {
            p.inputs[source.index()] = lane;
        }
        for (id, text, is_final) in [(1, "My name is.", true), (2, "Teresa.", false)] {
            let event = AsrEvent::Transcript {
                source,
                epoch,
                id,
                is_final,
                start_ms: (id as i64 - 1) * 500,
                end_ms: id as i64 * 500,
                text: text.into(),
            };
            p.handle(Event::Asr { session, event }, now, |_, _| {});
        }
        assert!(p.pump(now + Duration::from_millis(600)).is_none());
        let event = if capture_error {
            Event::Audio {
                session,
                source,
                epoch,
                event: AudioEvent::Error {
                    action: String::new(),
                    message: "capture failed".into(),
                },
            }
        } else {
            Event::Asr {
                session,
                event: AsrEvent::Error {
                    source: Some(source),
                    epoch,
                    message: "decode failed".into(),
                },
            }
        };
        p.handle(event, now + Duration::from_millis(700), |_, _| {});
        assert!(jobs.try_recv().is_err());
        assert_eq!(p.captions.archive()[0].english, "My name is Teresa.");
        assert_eq!(json!(p.captions.views())[0]["can_review"], false);
        p.pump(now + Duration::from_secs(2))
            .expect("interrupted text stays local");
        local_result(
            &mut p,
            &local,
            (epoch << 32) | 1,
            now + Duration::from_secs(3),
        );
        assert!(jobs.try_recv().is_err());
    }
}

#[test]
fn a_confirmed_suffix_cannot_export_the_rest_of_a_draft() {
    let (mut p, jobs, local) = live(true, 0);
    let now = Instant::now();
    speak(&mut p, 1, TEXT, false, now);
    p.add_caption(
        InputSource::System,
        Piece {
            id: 2,
            start_ms: 2_800,
            end_ms: 3_300,
            finality: crate::sentences::Finality::Confirmed,
            text: "the schedule.".into(),
        },
        now,
    );
    assert_eq!(p.captions.archive().len(), 1);
    assert!(jobs.try_recv().is_err());
    p.pump(now + Duration::from_secs(1)).unwrap();
    local_result(&mut p, &local, 1, now + Duration::from_secs(2));
    assert!(jobs.try_recv().is_err());
}

fn opt_in(p: &mut Pipeline, now: Instant) {
    p.chooser.inventory(&json!({
        "active":"base",
        "profiles":[{"id":"base","qwen":"asr","hy":"mt","translation":"Local","installed":true}]
    }));
    let mut automatic = selection(true);
    automatic.consent_version = Some(p.chooser.external.consent_version);
    p.choose_translation(automatic, now);
}

#[test]
fn automatic_consent_excludes_audio_buffered_in_active_inputs_and_all_released_presses() {
    use crate::{
        live::AudioFeed,
        pipeline::{InputLane, InputPhase},
    };
    let buffered = |offset_ms, end_ms| {
        let feed = Arc::new(AudioFeed::default());
        feed.advance(end_ms);
        InputLane {
            state: InputPhase::Active,
            offset_ms,
            feed: Some(feed),
            ..InputLane::new(true)
        }
    };
    for (active_offset, last_press_offset) in [(3_000, 2_000), (2_000, 3_000)] {
        let (mut p, jobs, local) = live(false, 0);
        p.inputs[InputSource::System.index()] = buffered(active_offset, 1_000);
        p.drains[InputSource::Microphone.index()].push_back(buffered(0, 500));
        p.drains[InputSource::Microphone.index()].push_back(buffered(last_press_offset, 1_000));
        let now = Instant::now();
        opt_in(&mut p, now);
        assert_eq!(p.chooser.external.selected.as_ref().unwrap().from_ms, 4_001);
        speak(&mut p, 2, "This was already buffered.", true, now);
        assert!(jobs.try_recv().is_err());
        speak(&mut p, 3, TEXT, true, now);
        receive(&jobs, TEXT);
        assert_eq!(p.pump(now).unwrap().id, 2);
        local_result(&mut p, &local, 2, now);
        assert!(p.pump(now).is_none());
    }
}

#[test]
fn automatic_consent_excludes_unreported_samples_only_on_their_input_epoch() {
    use crate::{
        captions::AudioEvent,
        capture::Capture,
        live::AsrEvent,
        pipeline::ptt::{Mode, Origin},
    };
    use InputSource::{Microphone, System};

    struct Buffered {
        source: InputSource,
        epoch: AtomicU64,
        samples: Option<i64>,
    }
    impl Capture for Buffered {
        fn start_audio(&self, _: u64, source: InputSource, epoch: u64) {
            if source == self.source {
                self.epoch.store(epoch, Ordering::Relaxed);
            }
        }
        fn consent_cutoff(
            &self,
            session: u64,
            source: InputSource,
            epoch: u64,
            _begin: bool,
        ) -> Option<i64> {
            assert_eq!(session, 1);
            if source != self.source {
                return Some(0);
            }
            assert_eq!(epoch, self.epoch.load(Ordering::Relaxed));
            self.samples
        }
        fn read_audio(&self, _: u64, _: InputSource, _: u64, _: i64, _: i64) -> Vec<i16> {
            Vec::new()
        }
    }

    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for (source, mode) in [
        (System, Mode::Always),
        (Microphone, Mode::Always),
        (Microphone, Mode::Hold),
    ] {
        let other = if source == System { Microphone } else { System };
        // The device has 40 ms and a fraction before its first notification,
        // or has disappeared before a safe position could be established.
        for (ready_ms, samples) in [
            (4_000, Some(641)),
            (990, Some(641)),
            (4_000, Some(0)),
            (4_000, None),
        ] {
            let (mut p, jobs, local) = live(false, 0);
            let capture = Arc::new(Buffered {
                source,
                epoch: AtomicU64::default(),
                samples,
            });
            p.capture = capture.clone();
            p.phase = Phase::Idle;
            p.set_microphone_mode(mode, start);
            p.start(start, false);
            assert!(matches!(
                local.try_recv(),
                Ok(TranslationCommand::Run { work: None, .. })
            ));
            p.speaker_timeline = false;
            p.translation_warm = true;
            p.handle(
                Event::Asr {
                    session: 1,
                    event: AsrEvent::Warm { whisper: false },
                },
                start,
                |_, _| {},
            );
            if mode == Mode::Hold {
                p.hold_mic(1, true, Origin::Button, at(900));
            }
            let physical = capture.epoch.load(Ordering::Relaxed);
            let other_epoch = p.inputs[other.index()].epoch;
            assert!(p.handle_audio(other, other_epoch, AudioEvent::Ready, start, |_, _| {}));
            if ready_ms < 1_000 {
                assert!(p.handle_audio(
                    source,
                    physical,
                    AudioEvent::Ready,
                    at(ready_ms),
                    |_, _| {}
                ));
            }
            opt_in(&mut p, at(1_000));
            if ready_ms > 1_000 {
                assert!(p.handle_audio(
                    source,
                    physical,
                    AudioEvent::Ready,
                    at(ready_ms),
                    |_, _| {}
                ));
            }
            let epoch = p.inputs[source.index()].epoch;
            let transcript = |source, epoch, id, start_ms, text: &str| Event::Asr {
                session: 1,
                event: AsrEvent::Transcript {
                    source,
                    epoch,
                    id,
                    start_ms,
                    end_ms: start_ms + 200,
                    is_final: true,
                    text: text.into(),
                },
            };
            let now = at(5_000);
            let onset = if samples == Some(0) { 0 } else { 40 };
            p.handle(
                transcript(source, epoch, 1, onset, "This was already buffered."),
                now,
                |_, _| {},
            );
            assert!(jobs.try_recv().is_err());
            assert_eq!(
                json!(p.captions.views())[0]["at_ms"],
                ready_ms + onset as u64
            );
            let first = (epoch << 32) | 1;
            assert_eq!(p.pump(now).unwrap().id, first);
            local_result(&mut p, &local, first, now);

            // An unrelated lane need not wait for this device to connect.
            p.handle(
                transcript(other, other_epoch, 1, 1_001, TEXT),
                now,
                |_, _| {},
            );
            let serial = receive(&jobs, TEXT);
            p.chooser
                .external
                .handle(reply(serial, "일정을 보내 주세요."), &mut p.captions);
            p.handle(
                transcript(source, epoch, 2, 400, "This came later."),
                now,
                |_, _| {},
            );
            if samples.is_some() {
                receive(&jobs, "This came later.");
            } else {
                assert!(jobs.try_recv().is_err());
                assert_eq!(p.pump(now).unwrap().id, (epoch << 32) | 2);
            }
        }
    }
}

#[test]
fn automatic_consent_waits_for_verified_device_time_and_freezes_before_unregister() {
    use crate::{
        capture::Capture,
        live::AudioFeed,
        pipeline::{InputLane, InputPhase},
        sentences::Finality,
    };
    use std::sync::atomic::AtomicI64;

    const SYSTEM: InputSource = InputSource::System;
    struct Timed(AtomicI64);
    impl Capture for Timed {
        fn start_audio(&self, _: u64, _: InputSource, _: u64) {}
        fn consent_cutoff(
            &self,
            _: u64,
            source: InputSource,
            epoch: u64,
            begin: bool,
        ) -> Option<i64> {
            assert_eq!((source, epoch), (SYSTEM, 1));
            if begin {
                self.0.store(-1, Ordering::Relaxed);
            }
            let samples = self.0.load(Ordering::Relaxed);
            (samples >= 0).then_some(samples)
        }
        fn read_audio(&self, _: u64, _: InputSource, _: u64, start: i64, end: i64) -> Vec<i16> {
            vec![0; (end - start) as usize * 16]
        }
        fn freeze_audio(&self, _: u64, _: InputSource, _: u64) -> i64 {
            self.0.store(16_500 * 16, Ordering::Relaxed);
            18_000
        }
        fn stop_audio(&self, _: u64, _: InputSource, _: u64) {
            self.0.store(-1, Ordering::Relaxed);
        }
    }

    let (mut p, jobs, _local) = live(false, 0);
    let clock = Arc::new(Timed(AtomicI64::new(0)));
    p.capture = clock.clone();
    let start = Instant::now();
    p.started_at = Some(start);
    let now = start + Duration::from_millis(12_025);
    let feed = Arc::new(AudioFeed::default());
    feed.advance(11_904);
    p.inputs[SYSTEM.index()] = InputLane {
        state: InputPhase::Active,
        epoch: 1,
        offset_ms: 100,
        feed: Some(feed),
        ..InputLane::new(true)
    };
    opt_in(&mut p, now);
    let caption = |p: &mut Pipeline, id: u64, onset: i64, send: bool| {
        let at = start + Duration::from_millis(onset as u64 + 600);
        p.add_caption(
            SYSTEM,
            Piece {
                id: (1 << 32) | id,
                start_ms: onset + 100,
                end_ms: onset + 500,
                text: TEXT.into(),
                finality: Finality::Confirmed,
            },
            at,
        );
        if send {
            let serial = receive(&jobs, TEXT);
            p.chooser
                .external
                .handle(reply(serial, "일정을 보내 주세요."), &mut p.captions);
        } else {
            assert!(jobs.try_recv().is_err(), "onset {onset}");
        }
    };
    // Ready arrived 100 ms late. Neither wall time nor the committed audio
    // prefix covers the 12 s ASR split inside a not-yet-delivered tap.
    caption(&mut p, 1, 12_000, false);
    clock.0.store(12_096 * 16 + 3, Ordering::Relaxed);
    caption(&mut p, 2, 13_000, true);
    clock.0.store(-1, Ordering::Relaxed);
    caption(&mut p, 3, 14_000, false);
    clock.0.store(15_000 * 16 + 3, Ordering::Relaxed);
    caption(&mut p, 4, 15_000, false);
    caption(&mut p, 5, 15_800, true);
    p.toggle_input(SYSTEM, start + Duration::from_secs(18));
    assert_eq!(clock.0.load(Ordering::Relaxed), -1);
    caption(&mut p, 6, 16_450, false);
    caption(&mut p, 7, 17_100, true);
}

#[test]
fn only_the_pending_revision_is_reserved_and_automatic_mode_never_sends_a_manual_click() {
    let (mut p, jobs, local) = live(true, 3_000);
    let old = source(&mut p.captions, 1, 2_000, TEXT, true);
    let now = Instant::now();
    let ready = now + Duration::from_secs(1);
    p.chooser.external.review(&p.captions, ID, 1, old, true);
    assert!(jobs.try_recv().is_err());
    speak(&mut p, 2, TEXT, true, now);
    let serial = receive(&jobs, TEXT);
    speak(&mut p, 3, "Please send the invoice.", true, now);
    speak(&mut p, 4, "We met in 서울.", true, now);
    for id in [1, 3, 4] {
        assert_eq!(p.pump(ready).unwrap().id, id);
        local_result(&mut p, &local, id, ready);
    }
    assert!(p.pump(ready).is_none());
    assert_eq!(p.chooser.external.skipped, 1);
    speak(&mut p, 2, "Please send the revised schedule.", true, ready);
    assert!(!p.chooser.external.reviewing());
    assert_ne!(
        p.chooser
            .external
            .worker
            .as_ref()
            .unwrap()
            .current
            .load(Ordering::Acquire),
        serial
    );
    assert_eq!(p.pump(ready).unwrap().id, 2);
    local_result(&mut p, &local, 2, ready);
    p.chooser
        .external
        .handle(reply(serial, "이전 문장입니다."), &mut p.captions);
    assert!(jobs.try_recv().is_err());
    assert!(
        p.captions
            .archive()
            .iter()
            .all(|row| row.korean == "기기 번역입니다.")
    );
}

#[test]
fn a_superseded_request_cannot_disconnect_the_next_automatic_translation() {
    for reply_before_tick in [true, false] {
        let (mut engine, jobs) = connected();
        let mut captions = Captions::default();
        // Only a prior manual opt-in establishes a reusable approval.
        assert!(engine.select(&selection(false), 0));
        assert!(engine.select(&selection(true), 0));
        source(&mut captions, 1, 0, TEXT, true);
        engine.on_final(&mut captions, 1);
        let serial = receive(&jobs, TEXT);
        source(&mut captions, 1, 0, "Please send the new schedule.", true);
        if !reply_before_tick {
            assert!(engine.route_local_work(&mut captions, Instant::now()));
        }
        engine.handle(
            Reply {
                serial,
                outcome: Outcome::Text(Err("연결 실패".into())),
            },
            &mut captions,
        );
        assert!(!engine.reviewing());
        assert!(engine.selected.as_ref().unwrap().automatic);
        assert!(engine.approved.contains(&"codex"));
        source(&mut captions, 2, 10_000, "A new line.", true);
        engine.on_final(&mut captions, 2);
        assert_ne!(receive(&jobs, "A new line."), serial);
    }
}

#[test]
fn a_cancelled_task_in_the_mailbox_skips_only_the_next_line() {
    let (mut engine, jobs) = connected();
    let mut captions = Captions::default();
    assert!(engine.select(&selection(true), 0));
    source(&mut captions, 1, 0, TEXT, true);
    engine.on_final(&mut captions, 1);
    // Leave the job in the mailbox until the corrected line has been
    // processed. The worker will discard its invalidated serial.
    source(&mut captions, 1, 0, "Please send the update.", true);
    engine.route_local_work(&mut captions, Instant::now());
    assert!(!engine.reviewing());
    source(&mut captions, 2, 2_000, "Stays on device.", true);
    engine.on_final(&mut captions, 2);
    assert_eq!(engine.skipped, 1);
    let cancelled = receive(&jobs, TEXT);
    assert_ne!(
        engine
            .worker
            .as_ref()
            .unwrap()
            .current
            .load(Ordering::Acquire),
        cancelled
    );
    source(&mut captions, 3, 4_000, "Next line.", true);
    engine.on_final(&mut captions, 3);
    receive(&jobs, "Next line.");
}

#[test]
fn retrying_local_work_does_not_cancel_a_review_of_the_same_source() {
    let (mut engine, jobs) = connected();
    let mut captions = Captions::default();
    assert!(engine.select(&selection(false), 0));
    let version = source(&mut captions, 1, 0, TEXT, true);
    let now = Instant::now() + Duration::from_secs(1);
    let work = captions.next_translation(now).unwrap();
    assert!(captions.translated(&work, Err("기기 번역 실패".into())));
    engine.review(&captions, ID, 1, version, true);
    let serial = receive(&jobs, TEXT);
    captions.retry_failed_translations();
    let retry = captions.next_translation(now).unwrap();
    engine.route_local_work(&mut captions, now);
    assert!(engine.reviewing());
    engine.handle(reply(serial, "일정을 보내 주세요."), &mut captions);
    assert!(!captions.translated(&retry, Ok("기기 번역입니다.".into())));
    assert_eq!(captions.archive()[0].korean, "일정을 보내 주세요.");
}

#[test]
fn cancellation_and_failed_automatic_requests_reopen_the_local_queue_without_new_audio() {
    for reason in [
        "off",
        "disconnect",
        "switch",
        "invalid",
        "error",
        "timeout",
        "late-reply",
        "stop",
    ] {
        let (mut p, jobs, local) = live(true, 0);
        let now = Instant::now();
        speak(&mut p, 1, TEXT, true, now);
        let serial = receive(&jobs, TEXT);
        assert!(p.pump(now).is_none());
        assert!(p.pump(now).is_none());
        let mut ready = now + Duration::from_secs(1);
        let cli = &mut p.chooser.external;
        match reason {
            "off" => cli.return_local(),
            "disconnect" => cli.connect("codex", false),
            "switch" => assert!(cli.select(
                &Selection {
                    consent_version: Some(cli.consent_version),
                    ..selection(false)
                },
                0
            )),
            "invalid" => {
                cli.handle(reply(serial, "Not Korean"), &mut p.captions);
                assert!(cli.notice.contains("기기에서 번역"));
            }
            "error" => cli.handle(
                Reply {
                    serial,
                    outcome: Outcome::Text(Err("연결 실패".into())),
                },
                &mut p.captions,
            ),
            "timeout" | "late-reply" => {
                ready = cli.pending.as_ref().unwrap().live_deadline.unwrap();
                if reason == "late-reply" {
                    cli.handle_at(reply(serial, "늦은 번역입니다."), &mut p.captions, ready);
                }
            }
            "stop" => p.begin_finish(now),
            _ => unreachable!(),
        }
        assert_eq!(p.pump(ready).map(|work| work.id), Some(1), "{reason}");
        if matches!(reason, "timeout" | "late-reply") {
            assert!(p.chooser.external.selected.is_none());
            assert!(p.chooser.external.notice.contains("기기 번역"));
            assert!(!p.chooser.external.select(&selection(true), 0));
        }
        p.chooser
            .external
            .handle(reply(serial, "늦은 번역입니다."), &mut p.captions);
        local_result(&mut p, &local, 1, ready);
        assert!(p.pump(ready).is_none());
        assert!(jobs.try_recv().is_err());
        assert_eq!(
            p.captions.archive()[0].korean,
            "기기 번역입니다.",
            "{reason}"
        );
        if reason == "stop" {
            assert!(p.phase == Phase::Stopped && !p.stop_timed_out);
        }
    }
}

#[test]
fn manual_retranslation_keeps_local_previews_and_waits_for_an_explicit_request() {
    let (mut p, jobs, local) = live(false, 0);
    let now = Instant::now();
    let ready = now + Duration::from_secs(1);
    speak(&mut p, 1, "Please send the schedule, and", false, now);
    assert!(!p.pump(ready).unwrap().is_final);
    local_result(&mut p, &local, 1, ready);
    speak(&mut p, 1, TEXT, true, ready);
    if let Some(work) = p.pump(ready) {
        assert!(work.is_final);
        local_result(&mut p, &local, 1, ready);
    }
    assert!(jobs.try_recv().is_err());
    let version = json!(p.captions.views())[0]["review_version"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    p.chooser.external.review(&p.captions, ID, 1, version, true);
    let serial = receive(&jobs, TEXT);
    assert!(p.pump(ready + LIVE_TIMEOUT).is_none());
    assert_eq!(p.captions.archive()[0].korean, "기기 번역입니다.");
    p.chooser
        .external
        .handle(reply(serial, "일정을 보내 주세요."), &mut p.captions);
    assert_eq!(p.captions.archive()[0].korean, "일정을 보내 주세요.");
}

#[test]
fn completed_review_survives_late_local_work_and_rejects_a_repeat_for_the_same_source() {
    let (mut engine, jobs) = connected();
    assert!(engine.select(&selection(false), 0));
    let mut captions = Captions::default();
    let version = source(&mut captions, 1, 0, TEXT, true);
    let work = captions
        .next_translation(Instant::now() + Duration::from_secs(1))
        .unwrap();
    engine.review(&captions, ID, 1, version, true);
    engine.handle(
        reply(receive(&jobs, TEXT), "일정을 보내 주세요."),
        &mut captions,
    );
    assert!(!captions.translated(&work, Ok("늦은 번역입니다.".into())));
    assert_eq!(json!(captions.history_page().0)[0]["reviewed_by"], ID);
    assert!(json!(captions.archive())[0].get("reviewed_by").is_none());
    engine.review(&captions, ID, 1, version, true);
    assert!(jobs.try_recv().is_err());
    assert!(!engine.reviewing());
    assert_eq!(captions.archive()[0].korean, "일정을 보내 주세요.");

    let changed = "Please send the new schedule.";
    let next = source(&mut captions, 1, 0, changed, true);
    assert_ne!(version, next);
    assert_eq!(json!(captions.history_page().0)[0]["reviewed_by"], "");
    engine.review(&captions, ID, 1, version, true);
    assert!(jobs.try_recv().is_err());
    engine.review(&captions, ID, 1, next, true);
    receive(&jobs, changed);
}

#[test]
fn invalid_response_keeps_the_local_translation_and_allows_a_retry() {
    for invalid in ["No Korean", "잘못된\n응답", "내일 42개를 보내 주세요."] {
        assert!(checked("Send 12 items tomorrow.", invalid.into()).is_err());
    }
    let (mut engine, jobs) = connected();
    assert!(engine.select(&selection(false), 0));
    let mut captions = Captions::default();
    let version = source(&mut captions, 1, 0, TEXT, true);
    let work = captions
        .next_translation(Instant::now() + Duration::from_secs(1))
        .unwrap();
    assert!(captions.translated(&work, Ok("일정을 전달해 주세요.".into())));
    engine.review(&captions, ID, 1, version, true);
    engine.handle(reply(receive(&jobs, TEXT), "Not Korean."), &mut captions);
    assert_eq!(captions.archive()[0].korean, "일정을 전달해 주세요.");
    assert_eq!(json!(captions.history_page().0)[0]["reviewed_by"], "");
    assert!(!engine.notice.is_empty());
    engine.review(&captions, ID, 1, version, true);
    engine.handle(
        reply(receive(&jobs, TEXT), "일정을 보내 주세요."),
        &mut captions,
    );
    assert_eq!(captions.archive()[0].korean, "일정을 보내 주세요.");
    assert_eq!(json!(captions.history_page().0)[0]["reviewed_by"], ID);
}

#[test]
fn identical_model_names_use_provider_ids_and_failed_switches_keep_the_previous_result() {
    let (mut engine, jobs) = connected();
    connect(&mut engine, &jobs, "claude");
    assert_eq!(engine.choices[0].name, engine.choices[1].name);
    let mut captions = Captions::default();
    let version = source(&mut captions, 1, 0, TEXT, true);
    assert!(engine.select(&selection(false), 0));
    engine.review(&captions, ID, 1, version, true);
    engine.handle(
        reply(receive(&jobs, TEXT), "일정을 보내 주세요."),
        &mut captions,
    );

    let other = Selection {
        id: "claude:example".into(),
        ..selection(false)
    };
    assert!(engine.select(&other, 0));
    engine.review(&captions, &other.id, 1, version, true);
    engine.handle(
        reply(receive_from(&jobs, "claude", TEXT), "Not Korean."),
        &mut captions,
    );
    assert!(!engine.notice.is_empty());
    assert_eq!(captions.archive()[0].korean, "일정을 보내 주세요.");
    assert_eq!(json!(captions.history_page().0)[0]["reviewed_by"], ID);
    assert!(engine.select(&selection(false), 0));
    engine.review(&captions, ID, 1, version, true);
    assert!(jobs.try_recv().is_err());

    assert!(engine.select(&other, 0));
    engine.review(&captions, &other.id, 1, version, true);
    engine.handle(
        reply(receive_from(&jobs, "claude", TEXT), "일정을 전달해 주세요."),
        &mut captions,
    );
    assert_eq!(captions.archive()[0].korean, "일정을 전달해 주세요.");
    assert_eq!(json!(captions.history_page().0)[0]["reviewed_by"], other.id);
    engine.review(&captions, &other.id, 1, version, true);
    assert!(jobs.try_recv().is_err());
}

#[test]
fn returning_local_cancels_pending_work_and_stale_replies_do_not_replace_new_jobs() {
    let (mut engine, jobs) = connected();
    let mut captions = Captions::default();
    let version = source(&mut captions, 1, 0, TEXT, true);
    engine.select(&selection(true), 0);
    engine.on_final(&mut captions, 1);
    let old = receive(&jobs, TEXT);
    engine.return_local();
    assert!(!engine.reviewing());
    assert_ne!(
        engine
            .worker
            .as_ref()
            .unwrap()
            .current
            .load(Ordering::Acquire),
        old
    );
    assert!(engine.select(
        &Selection {
            consent_version: Some(engine.consent_version),
            ..selection(false)
        },
        0
    ));
    engine.review(&captions, ID, 1, version, true);
    let serial = receive(&jobs, TEXT);
    engine.handle(reply(old, "늦은 응답입니다."), &mut captions);
    assert!(engine.reviewing());
    assert!(captions.archive()[0].korean.is_empty());
    engine.handle(
        Reply {
            serial,
            outcome: Outcome::Text(Err("구독 한도".into())),
        },
        &mut captions,
    );
    assert!(engine.selected.is_none() && engine.approved.is_empty());
    assert!(engine.notice.contains("구독 한도"));
    assert!(!engine.select(&selection(true), 0));
}

#[test]
fn save_waits_for_review_but_revocation_works_even_if_the_local_probe_fails() {
    let (mut engine, jobs) = connected();
    engine.select(&selection(false), 0);
    let mut app = App::new(
        Arc::default(),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(Silent),
        Models::new(),
    );
    let (sender, requests) = mpsc::channel();
    app.library.commands = Some(sender);
    app.pipeline.phase = Phase::Stopped;
    let version = source(&mut app.pipeline.captions, 1, 0, TEXT, true);
    engine.review(&app.pipeline.captions, ID, 1, version, true);
    receive(&jobs, TEXT);
    app.pipeline.chooser.external = engine;
    let events = mpsc::channel().0;
    let save = || {
        Event::Ui(Request::SaveSession {
            title: String::new(),
        })
    };
    app.handle(save(), &events, Instant::now());
    assert!(requests.try_recv().is_err());
    app.model_view.installing = true;
    app.handle(
        Event::Ui(Request::SelectTranslation(Selection {
            id: "local:base".into(),
            ..selection(false)
        })),
        &events,
        Instant::now(),
    );
    assert!(!app.pipeline.chooser.external.reviewing());
    assert!(app.pipeline.chooser.external.selected.is_none());
    app.handle(save(), &events, Instant::now());
    assert!(matches!(
        requests.try_recv(),
        Ok(session_store::Command::Save(_))
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn speech_consent_is_separate_from_text_and_expires_on_reset() {
    let (mut engine, _jobs) = connected();
    engine.live_runtime = true;
    let mut chooser = crate::chooser::Chooser {
        external: engine,
        ..Default::default()
    };
    chooser.inventory(&json!({"active":"a","profiles":[{"id":"a","installed":true,"qwen":"q","hy":"h","translation":"H"}]}));
    let before = chooser.view();
    assert!(
        before["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["kind"] == "speech")
    );
    let mut request = Selection {
        id: crate::chooser::CODEX_LIVE.into(),
        effort: String::new(),
        automatic: true,
        confirmed: false,
        warning_token: None,
        consent_version: before["consent_version"].as_u64(),
    };
    chooser.select_live(&request);
    assert!(!chooser.live_selected);
    assert!(chooser.live_check.is_none());
    request.confirmed = true;
    request.automatic = false;
    chooser.select_live(&request);
    assert!(!chooser.live_selected);
    assert!(chooser.live_check.is_none());
    request.automatic = true;
    chooser.select_live(&request);
    assert!(chooser.live_selected);
    assert!(chooser.live_check.is_some());
    assert!(chooser.external.selected.is_none());
    assert_eq!(chooser.view()["selected"], crate::chooser::CODEX_LIVE);
    chooser.start();
    chooser.reset_session();
    chooser.select_live(&request);
    assert!(!chooser.live_selected);
    assert!(chooser.live_check.is_none());
    assert_eq!(chooser.view()["selected"], before["local"]);
    assert_eq!(chooser.view()["recent"], before["recent"]);
}
