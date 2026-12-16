use super::*;
use crate::{
    captions::Captions,
    live::AudioFeed,
    pipeline::{InputLane, InputPhase, InputSignal, PCM_TIMEOUT},
    sentences::{Piece, SentenceAssembler},
};
use std::sync::atomic::Ordering;

#[test]
fn settings_show_the_compiled_app_version() {
    let expected = format!(
        r#"<span class="app-version">CueThread 버전 {}</span>"#,
        env!("CARGO_PKG_VERSION")
    );
    assert!(interface().contains(&expected));
}

#[test]
fn repeated_recognition_without_a_caption_change_does_not_redraw() {
    let (asr, _) = mpsc::channel();
    let (translator, _) = mpsc::channel();
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut app = App::new(
        Arc::new(AtomicU64::new(1)),
        asr,
        translator,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    let source = InputSource::System;
    app.pipeline.session = 1;
    app.pipeline.phase = Phase::Live;
    app.pipeline.inputs[source.index()].state = InputPhase::Active;
    app.pipeline.inputs[source.index()].epoch = 1;
    let event = |end_ms| Event::Asr {
        session: 1,
        event: AsrEvent::Transcript {
            source,
            epoch: 1,
            id: 1,
            start_ms: 0,
            end_ms,
            is_final: false,
            text: "The draft is ready.".into(),
        },
    };
    app.dirty = false;
    app.handle(event(500), &events, now);
    assert!(app.dirty);
    app.dirty = false;
    app.handle(event(700), &events, now + Duration::from_millis(200));
    assert!(!app.dirty);
}

#[test]
fn a_speaker_timeline_only_redraws_when_a_visible_label_changes() {
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut app = App::new(
        Arc::new(AtomicU64::new(1)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    let source = InputSource::System;
    app.pipeline.session = 1;
    app.pipeline.phase = Phase::Live;
    app.pipeline.speaker_timeline = true;
    app.pipeline.speaker_corroboration = false;
    app.pipeline.inputs[source.index()].state = InputPhase::Active;
    app.pipeline.inputs[source.index()].epoch = 1;
    app.pipeline.add_caption(
        source,
        Piece {
            id: 1,
            start_ms: 200,
            end_ms: 1_600,
            is_final: true,
            text: "We can start now.".into(),
        },
        now,
    );
    let update = |through_ms, spans| Event::SpeakerTimeline {
        session: 1,
        source,
        epoch: 1,
        through_ms,
        spans: Some(spans),
    };

    let _ = app.pump(now);
    app.dirty = false;
    app.handle(update(800, vec![]), &events, now);
    assert_eq!(
        app.pipeline.inputs[source.index()].speaker.committed_ms,
        800
    );
    assert!(!app.dirty);

    let span = speakers::SpeechSpan {
        start_ms: 800,
        end_ms: 1_600,
        profile: speakers::Profile {
            id: "first".into(),
            name: "첫 화자".into(),
            avatar: 0,
            color: 0,
        },
    };
    app.handle(update(1_600, vec![span]), &events, now);
    assert!(app.dirty);
    let views = serde_json::to_value(app.pipeline.captions.views()).unwrap();
    assert_eq!(views[0]["speaker"]["id"], "first");

    app.dirty = false;
    app.handle(update(2_400, vec![]), &events, now);
    assert_eq!(
        app.pipeline.inputs[source.index()].speaker.committed_ms,
        2_400
    );
    assert!(!app.dirty);
}

#[test]
fn microphone_status_and_english_do_not_wait_for_translation_warmup() {
    let (asr, _) = mpsc::channel();
    let (translator, translation_jobs) = mpsc::channel();
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut app = App::new(
        Arc::new(AtomicU64::new(1)),
        asr,
        translator,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    let source = InputSource::Microphone;
    let index = source.index();
    app.pipeline.phase = Phase::Starting;
    app.pipeline.session = 1;
    app.pipeline.inputs[index] = InputLane {
        state: InputPhase::Starting,
        epoch: 1,
        feed: Some(Arc::new(AudioFeed::default())),
        ..InputLane::new(true)
    };

    assert!(
        app.pipeline
            .handle_audio(source, 1, AudioEvent::Ready, now, |_, _| {})
    );
    assert!(app.pipeline.handle_audio(
        source,
        1,
        AudioEvent::Pcm {
            end_ms: 80,
            peak: 32768
        },
        now,
        |_, _| {}
    ));
    assert!(app.pipeline.inputs[index].signal == InputSignal::Quiet);
    let _ = app.pump(now + PCM_TIMEOUT);
    assert!(app.pipeline.inputs[index].signal == InputSignal::Stalled);
    assert!(app.pipeline.handle_audio(
        source,
        1,
        AudioEvent::Pcm {
            end_ms: 160,
            peak: 0
        },
        now + PCM_TIMEOUT,
        |_, _| {}
    ));

    app.handle(
        Event::Asr {
            session: 1,
            event: AsrEvent::Warm,
        },
        &events,
        now,
    );
    app.handle(
        Event::Asr {
            session: 1,
            event: AsrEvent::Activity {
                source,
                epoch: 1,
                speaking: true,
            },
        },
        &events,
        now,
    );
    assert!(app.pipeline.inputs[index].signal == InputSignal::Speech);
    app.pipeline.add_caption(
        source,
        Piece {
            id: 1,
            start_ms: 80,
            end_ms: 980,
            is_final: true,
            text: "The microphone is ready.".into(),
        },
        now,
    );
    assert!(app.pipeline.phase == Phase::Live);
    assert_eq!(app.pipeline.captions.views().len(), 1);
    let _ = app.pump(now);
    assert!(translation_jobs.try_recv().is_err());

    app.handle(
        Event::Translation {
            session: 1,
            work: None,
            result: Ok("번역을 시작합니다.".into()),
        },
        &events,
        now,
    );
    let _ = app.pump(now);
    assert!(matches!(
        translation_jobs.try_recv(),
        Ok(TranslationCommand::Run {
            session: 1,
            work: Some(_)
        })
    ));
}

#[test]
fn stopping_retains_the_last_recognized_words() {
    let (asr, _) = mpsc::channel();
    let (translator, _) = mpsc::channel();
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut app = App::new(
        Arc::new(AtomicU64::new(1)),
        asr,
        translator,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    app.pipeline.phase = Phase::Live;
    app.pipeline.inputs[0].sentences.push(
        Piece {
            id: 1,
            start_ms: 0,
            end_ms: 500,
            is_final: true,
            text: "My name is".into(),
        },
        now,
    );
    assert!(app.pipeline.captions.views().is_empty());

    app.handle(Event::Ui(Request::Stop), &events, now);
    assert!(app.pipeline.phase == Phase::Stopped);
    let views = serde_json::to_value(app.pipeline.captions.views()).unwrap();
    assert_eq!(views[0]["english"], "My name is");
    assert_eq!(views[0]["status"], "untranslated");
}

#[test]
fn stopping_an_active_input_drains_the_last_transcript_and_its_translation() {
    let (asr, asr_jobs) = mpsc::channel();
    let (translator, translations) = mpsc::channel();
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut app = App::new(
        Arc::new(AtomicU64::new(7)),
        asr,
        translator,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    app.pipeline.session = 7;
    app.pipeline.phase = Phase::Live;
    app.pipeline.translation_warm = true;
    app.pipeline.speaker_timeline = false;
    app.pipeline.inputs[0] = InputLane {
        state: InputPhase::Active,
        epoch: 4,
        feed: Some(Arc::new(AudioFeed::default())),
        ..InputLane::new(true)
    };
    app.handle(Event::Ui(Request::Stop), &events, now);
    assert!(app.pipeline.phase == Phase::Finishing);
    assert!(matches!(
        asr_jobs.try_recv(),
        Ok(AsrCommand::Finish {
            session: 7,
            epoch: 4,
            ..
        })
    ));
    app.handle(
        Event::Asr {
            session: 7,
            event: AsrEvent::Transcript {
                source: InputSource::System,
                epoch: 4,
                id: 1,
                is_final: true,
                start_ms: 0,
                end_ms: 1_000,
                text: "The blue train leaves at eight.".into(),
            },
        },
        &events,
        now,
    );
    app.handle(
        Event::Asr {
            session: 7,
            event: AsrEvent::Drained {
                source: InputSource::System,
                epoch: 4,
                end_ms: 1_000,
            },
        },
        &events,
        now,
    );
    let _ = app.pump(now);
    let TranslationCommand::Run {
        session,
        work: Some(work),
    } = translations.try_recv().unwrap()
    else {
        panic!("last translation should be scheduled before stopping");
    };
    app.handle(
        Event::Translation {
            session,
            work: Some(work),
            result: Ok("파란 열차는 여덟 시에 출발합니다.".into()),
        },
        &events,
        now,
    );
    let _ = app.pump(now);
    assert!(app.pipeline.phase == Phase::Stopped);
    let views = serde_json::to_value(app.pipeline.captions.views()).unwrap();
    assert_eq!(views[0]["korean"], "파란 열차는 여덟 시에 출발합니다.");
    assert_eq!(app.pipeline.active.load(Ordering::Acquire), 0);
}

#[test]
fn cancel_returns_home_and_drops_results_from_the_closed_session() {
    let (asr, asr_jobs) = mpsc::channel();
    let (translator, translation_jobs) = mpsc::channel();
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut app = App::new(
        Arc::new(AtomicU64::new(7)),
        asr,
        translator,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    app.pipeline.session = 7;
    app.pipeline.translation_warm = true;
    app.pipeline.phase = Phase::Live;
    app.pipeline.started_at = Some(now - Duration::from_secs(2));
    for source in InputSource::ALL {
        let epoch = source.index() as u64 + 10;
        app.pipeline.inputs[source.index()] = InputLane {
            state: InputPhase::Active,
            epoch,
            feed: Some(Arc::new(AudioFeed::default())),
            ..InputLane::new(true)
        };
        app.handle(
            Event::Asr {
                session: 7,
                event: AsrEvent::Transcript {
                    source,
                    epoch,
                    id: 1,
                    start_ms: 0,
                    end_ms: 1000,
                    is_final: true,
                    text: "I have a question.".into(),
                },
            },
            &events,
            now,
        );
    }
    assert_eq!(app.pipeline.captions.views().len(), 2);
    let _ = app.pump(now);
    let TranslationCommand::Run { session, work } = translation_jobs.try_recv().unwrap() else {
        panic!("expected a queued translation");
    };

    app.handle(Event::Ui(Request::CancelToHome), &events, now);
    assert!(app.pipeline.phase == Phase::Idle);
    assert_eq!(app.pipeline.elapsed(now), 0);
    assert_eq!(app.pipeline.active.load(Ordering::Acquire), 0);
    assert!(
        app.pipeline
            .inputs
            .iter()
            .all(|lane| lane.enabled && lane.state == InputPhase::Ready)
    );
    for source in InputSource::ALL {
        assert!(
            matches!(asr_jobs.try_recv(), Ok(AsrCommand::Disable { session: 7, source: closed, .. }) if closed == source)
        );
    }
    assert!(matches!(
        asr_jobs.try_recv(),
        Ok(AsrCommand::Release { session: 7 })
    ));
    assert!(matches!(
        translation_jobs.try_recv(),
        Ok(TranslationCommand::Release)
    ));

    app.handle(
        Event::Translation {
            session,
            work,
            result: Ok("질문이 있습니다.".into()),
        },
        &events,
        now,
    );
    app.handle(
        Event::Audio {
            session: 7,
            source: InputSource::Microphone,
            epoch: 11,
            event: AudioEvent::Ready,
        },
        &events,
        now,
    );
    assert!(app.pipeline.captions.views().is_empty());
    assert!(app.pipeline.inputs.iter().all(|lane| lane.feed.is_none()));
}

#[test]
fn question_correction_and_translation_retry_persist_both_question_marks() {
    let now = Instant::now();
    let mut assembler = SentenceAssembler::default();
    let mut captions = Captions::default();
    let input = |text: &str| Piece {
        id: 5,
        start_ms: 0,
        end_ms: 1000,
        is_final: true,
        text: text.into(),
    };
    for piece in assembler.push(input("You finished."), now) {
        captions.ingest(
            piece.id,
            piece.start_ms,
            piece.end_ms,
            piece.is_final,
            &piece.text,
            Vec::new(),
            false,
            now,
        );
    }
    let original = captions
        .next_translation(now + Duration::from_secs(2))
        .unwrap();
    assert!(captions.translated(&original, Ok("다 끝내셨습니다.".into())));

    // A Qwen final may change only the original punctuation, at the same
    // timestamp. That must invalidate an older translation of the statement.
    for piece in assembler.push(input("You finished?"), now) {
        captions.ingest(
            piece.id,
            piece.start_ms,
            piece.end_ms,
            piece.is_final,
            &piece.text,
            Vec::new(),
            false,
            now,
        );
    }
    let corrected = captions
        .next_translation(now + Duration::from_secs(2))
        .unwrap();
    assert!(corrected.is_final);
    assert_eq!(corrected.text, "You finished?");
    assert!(!captions.translated(&original, Ok("다 끝내셨습니다.".into())));
    assert!(captions.translated(&corrected, Err("일시적인 번역 실패".into())));
    captions.retry_failed_translations();
    let retried = captions
        .next_translation(now + Duration::from_secs(2))
        .unwrap();
    let translated = translation::translation_punctuation(
        &retried.text,
        "다 끝내셨나요.".into(),
        retried.is_final,
    );
    assert!(captions.translated(&retried, Ok(translated)));
    let views = serde_json::to_value(captions.views()).unwrap();
    assert_eq!(views[0]["english"], "You finished?");
    assert_eq!(views[0]["korean"], "다 끝내셨나요?");
    assert_eq!(views[0]["status"], "final");
    assert!(
        captions
            .next_translation(now + Duration::from_secs(3))
            .is_none()
    );
}

#[test]
fn translation_review_is_per_row_without_a_global_notice() {
    for reason in [translation::CONTEXT_ECHO_REVIEW, translation::SCRIPT_REVIEW] {
        let (asr, _) = mpsc::channel();
        let (translator, _) = mpsc::channel();
        let (events, _) = mpsc::channel();
        let now = Instant::now();
        let mut app = App::new(
            Arc::new(AtomicU64::new(1)),
            asr,
            translator,
            mpsc::sync_channel(1).0,
            Arc::new(capture::Silent),
            Models::new(),
        );
        app.pipeline.phase = Phase::Live;
        app.pipeline.session = 1;
        app.pipeline.captions.ingest(
            1,
            0,
            1_000,
            true,
            "Lunch starts after the inspection.",
            vec![],
            false,
            now,
        );
        let work = app.pipeline.captions.next_translation(now).unwrap();
        app.handle(
            Event::Translation {
                session: 1,
                work: Some(work),
                result: Err(reason.into()),
            },
            &events,
            now,
        );
        assert!(app.pipeline.translation_error.is_none());
        let views = serde_json::to_value(app.pipeline.captions.views()).unwrap();
        assert_eq!(views[0]["status"], "uncertain");
        assert_eq!(views[0]["reason"], reason);
    }
}

#[test]
fn meeting_replay_flags_changed_values_units_and_negation() {
    let cases = [
        ("Set it to −15 ms.", "15밀리초로 설정하세요.", true),
        ("We cut it by 1 percentage point.", "1% 줄였습니다.", true),
        ("We cut it by 1 percentage point.", "1%p 줄였습니다.", false),
        (
            "Do not enable the rollout until Friday.",
            "금요일부터 배포를 시작하세요.",
            true,
        ),
        (
            "Do not enable the rollout until Friday.",
            "금요일까지는 배포를 시작하지 마세요.",
            false,
        ),
        ("The price is $112.50.", "가격은 112.50달러입니다.", false),
        ("The price is $112.50.", "가격은 112.50원입니다.", true),
        (
            "Set it to 15, sorry, 50 milliseconds.",
            "15, 정정해서 50밀리초로 설정하세요.",
            false,
        ),
    ];
    for (english, korean, flagged) in cases {
        assert_eq!(
            translation::translation_review(english, korean).is_some(),
            flagged,
            "{english}"
        );
    }
}

#[test]
fn language_is_saved_only_on_explicit_changes_outside_a_session() {
    let dir = std::env::temp_dir().join(format!("cue-language-{}", std::process::id()));
    let load = |forced| recognition::LanguagePreference::load(Some(dir.clone()), forced);
    let mut app = App::new(
        Arc::new(AtomicU64::new(0)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    let (events, _) = mpsc::channel();
    app.language = Some(load(false));
    assert!(!app.language.as_ref().unwrap().bilingual);
    let change = |app: &mut App, phase, enabled| {
        app.pipeline.phase = phase;
        app.handle(
            Event::Ui(Request::SetBilingual { enabled }),
            &events,
            Instant::now(),
        );
    };
    for phase in [Phase::Starting, Phase::Live, Phase::Finishing] {
        change(&mut app, phase, true);
    }
    assert!(!dir.exists());
    change(&mut app, Phase::Idle, true);
    assert!(load(false).bilingual);
    change(&mut app, Phase::Stopped, false);
    assert!(!load(false).bilingual);
    app.language = Some(load(true));
    change(&mut app, Phase::Idle, false);
    assert!(app.language.as_ref().unwrap().bilingual);
    assert!(!load(false).bilingual);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn restarting_rejects_old_results_and_replaced_audio_epochs() {
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut app = App::new(
        Arc::new(AtomicU64::new(0)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    app.model_view.hy = true;
    app.model_view.qwen = true;
    let source = InputSource::System;
    app.start(now);
    let old = app.pipeline.session;
    app.cancel_to_home(now);
    app.start(now);
    let session = app.pipeline.session;
    assert_ne!(session, old);
    app.handle(
        Event::Asr {
            session,
            event: AsrEvent::Warm,
        },
        &events,
        now,
    );
    let epoch = app.pipeline.inputs[0].epoch;
    for _ in 0..2 {
        app.handle(Event::Ui(Request::ToggleSystem), &events, now);
    }
    let current = app.pipeline.inputs[0].epoch;
    assert_ne!(epoch, current);
    app.handle(
        Event::Audio {
            session,
            source,
            epoch: current,
            event: AudioEvent::Ready,
        },
        &events,
        now,
    );
    app.pipeline.speaker_timeline = true;
    app.dirty = false;
    for (stale_session, stale_epoch) in [(old, current), (session, epoch)] {
        app.handle(
            Event::Asr {
                session: stale_session,
                event: AsrEvent::Transcript {
                    source,
                    epoch: stale_epoch,
                    id: 1,
                    start_ms: 0,
                    end_ms: 900,
                    is_final: true,
                    text: "The meeting is over.".into(),
                },
            },
            &events,
            now,
        );
        app.handle(
            Event::SpeakerTimeline {
                session: stale_session,
                source,
                epoch: stale_epoch,
                through_ms: 900,
                spans: None,
            },
            &events,
            now,
        );
    }
    app.handle(
        Event::SpeakerUnavailable {
            session: old,
            error: "stale".into(),
        },
        &events,
        now,
    );
    app.handle(
        Event::Translation {
            session: old,
            work: None,
            result: Ok(String::new()),
        },
        &events,
        now,
    );
    assert!(!app.dirty);
    assert!(app.pipeline.speaker_timeline);
    assert!(app.pipeline.speaker_notice.is_empty());
    assert!(!app.pipeline.translation_warm);
    assert!(app.pipeline.captions.views().is_empty());
}

#[test]
fn unknown_profile_cannot_start_a_model_job() {
    let (events, _) = mpsc::channel();
    let mut app = App::new(
        Arc::new(AtomicU64::new(0)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    app.dirty = false;
    app.handle(
        Event::Ui(Request::InstallModels {
            id: "unknown_profile".into(),
        }),
        &events,
        Instant::now(),
    );
    assert!(!app.setup.busy && !app.model_view.installing && !app.dirty);
}

#[test]
fn disconnected_translation_queue_releases_reserved_caption() {
    let mut app = App::new(
        Arc::new(AtomicU64::new(1)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    let now = Instant::now();
    app.pipeline.phase = Phase::Live;
    app.pipeline.session = 1;
    app.pipeline.translation_warm = true;
    app.pipeline
        .captions
        .ingest(1, 0, 950, true, "We should leave now.", vec![], false, now);
    assert_eq!(app.pipeline.captions.evaluation_pending().0, 1);
    assert!(app.pump(now).is_none());
    assert!(app.pipeline.translation_error.is_some());
    assert_eq!(app.pipeline.captions.evaluation_pending().0, 0);
    let views = serde_json::to_value(app.pipeline.captions.views()).unwrap();
    assert_eq!(views[0]["status"], "untranslated");
}

#[test]
fn save_failure_keeps_the_draft_and_success_returns_home() {
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut app = App::new(
        Arc::new(AtomicU64::new(0)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    app.library.commands = Some(mpsc::channel().0);
    app.library.busy = true;
    app.pipeline.phase = Phase::Stopped;
    app.pipeline
        .captions
        .ingest(1, 0, 950, true, "We should leave now.", vec![], false, now);
    app.handle(
        Event::Library(session_store::Change::Saved(Err("Disk full".into()))),
        &events,
        now,
    );
    assert!(!app.library.show && !app.library.busy);
    assert_eq!(app.pipeline.captions.views().len(), 1);
    assert_eq!(app.library.message, "Disk full");
    let meta = serde_json::from_value(serde_json::json!({
        "schema_version":1,"id":"sample","title":"Meeting","created_at_ms":1000,
        "elapsed_ms":950,"caption_count":1
    }))
    .unwrap();
    app.library.busy = true;
    app.handle(
        Event::Library(session_store::Change::Saved(Ok(meta))),
        &events,
        now,
    );
    assert!(app.library.show && !app.library.busy);
    assert!(app.pipeline.captions.views().is_empty());
    assert_eq!(app.library.sessions[0].id, "sample");
    assert!(!app.library.message.is_empty());
}
