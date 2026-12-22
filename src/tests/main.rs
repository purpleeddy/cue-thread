use super::*;
use crate::{
    captions::Captions,
    live::AudioFeed,
    pipeline::{InputLane, InputPhase, InputSignal, PCM_TIMEOUT},
    sentences::{Piece, SentenceAssembler},
};
use std::sync::atomic::Ordering;

#[test]
fn pending_caption_waits_only_until_next_display_deadline() {
    let just_before = TICK - Duration::from_millis(1);
    assert_eq!(frame_wait(true, Duration::ZERO, false), TICK);
    assert_eq!(
        frame_wait(true, just_before, false),
        Duration::from_millis(1)
    );
    assert_eq!(frame_wait(true, TICK * 2, false), Duration::ZERO);
    assert_eq!(frame_wait(false, TICK * 2, false), TICK);
}

#[test]
fn live_translation_just_after_source_draw_uses_the_same_short_deadline() {
    let ms = Duration::from_millis;
    // Source just drew. Translation follows at +1ms and audio at +17ms.
    assert_eq!(frame_wait(true, ms(1), true), ms(15));
    assert_eq!(frame_wait(true, ms(15), true), ms(1));
    assert!(frame_wait(true, ms(16), true).is_zero());
    assert!(frame_wait(true, ms(17), true).is_zero());
    assert_eq!(frame_wait(true, ms(20), false), ms(20));
    assert_eq!(frame_wait(false, ms(40), true), ms(20));
}

#[test]
fn a_background_transfer_updates_space_for_shared_pairs_only() {
    use serde_json::json;
    let mut view = ModelView {
        details: json!({
            "active": "accurate", "recommended": "light", "free_bytes": 5000,
            "profiles": [{"id":"light","first_ms":1500},{"id":"balanced"}]
        }),
        ..ModelView::default()
    };
    view.refresh_downloads(json!({
        "active":"", "free_bytes":4500, "partials":{"bytes":500},
        "profiles":[
            {"id":"light","partial_bytes":500,"download_bytes":200,"required_bytes":264,"stage_required_bytes":712},
            {"id":"balanced","partial_bytes":500,"download_bytes":800,"required_bytes":864,"stage_required_bytes":1312}
        ]
    }));
    let data = view.details;
    assert_eq!(data["active"], "accurate");
    assert_eq!(data["recommended"], "light");
    assert_eq!(data["free_bytes"], 4500);
    assert_eq!(data["partials"]["bytes"], 500);
    assert_eq!(data["profiles"][0]["first_ms"], 1500);
    assert_eq!(data["profiles"][0]["download_bytes"], 200);
    assert_eq!(data["profiles"][1]["stage_required_bytes"], 1312);
}

#[test]
fn individual_removal_requires_the_confirmed_token() {
    for (kind, action) in [
        ("remove_profile", "remove"),
        ("remove_current_profile", "remove_current"),
    ] {
        let mut data = serde_json::json!({"type":kind,"id":"light"});
        assert!(serde_json::from_value::<Request>(data.clone()).is_err());
        for token in [String::new(), "a".repeat(63), "g".repeat(64)] {
            data["token"] = token.into();
            let request: Request = serde_json::from_value(data.clone()).unwrap();
            assert!(request.model_action().is_none());
        }
        let token = "a1".repeat(32);
        data["token"] = token.clone().into();
        let request: Request = serde_json::from_value(data).unwrap();
        assert_eq!(
            request.model_action(),
            Some((action, "light", Some(token.as_str())))
        );
    }
}

#[test]
fn settings_show_the_compiled_app_version() {
    let expected = format!(
        r#"<span class="app-version">CueThread 버전 {}</span>"#,
        env!("CARGO_PKG_VERSION")
    );
    assert!(interface().contains(&expected));
}

#[test]
fn withdraw_routes_only_to_the_active_session_and_matching_audio_or_ptt_drain() {
    let now = Instant::now();
    let mut pipeline = pipeline::Pipeline::new(
        Arc::new(AtomicU64::new(7)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
    );
    pipeline.session = 7;
    pipeline.phase = Phase::Live;
    let lane = |epoch| InputLane {
        state: InputPhase::Active,
        epoch,
        ..InputLane::new(true)
    };
    let system = InputSource::System;
    let mic = InputSource::Microphone;
    pipeline.inputs[system.index()] = lane(1);
    pipeline.inputs[mic.index()] = lane(3);
    pipeline.drains[InputSource::Microphone.index()].push_back(lane(2));
    let send = |pipeline: &mut pipeline::Pipeline, session, event| {
        pipeline.handle(Event::Asr { session, event }, now, |_, _| {});
    };
    let transcript = |source, epoch, id, is_final, text: &str| AsrEvent::Transcript {
        source,
        epoch,
        id,
        is_final,
        start_ms: (id as i64 - 1) * 500,
        end_ms: id as i64 * 500,
        text: text.into(),
    };
    let withdraw = |source, epoch, id| AsrEvent::Withdraw { source, epoch, id };
    send(
        &mut pipeline,
        7,
        transcript(system, 1, 1, true, "My name is."),
    );
    send(&mut pipeline, 7, transcript(system, 1, 2, false, "Teresa."));
    send(&mut pipeline, 7, transcript(mic, 2, 1, false, "Old press."));
    send(
        &mut pipeline,
        7,
        transcript(mic, 3, 1, false, "Current press."),
    );
    assert_eq!(pipeline.captions.views().len(), 3);
    pipeline.changed = false;
    send(&mut pipeline, 6, withdraw(system, 1, 2));
    send(&mut pipeline, 7, withdraw(system, 2, 1));
    send(&mut pipeline, 7, withdraw(mic, 4, 1));
    send(&mut pipeline, 7, withdraw(system, 1, 1));
    assert!(!pipeline.changed);
    send(&mut pipeline, 7, withdraw(mic, 2, 1));
    assert!(pipeline.changed);
    send(
        &mut pipeline,
        7,
        AsrEvent::Drained {
            source: mic,
            epoch: 2,
            end_ms: 500,
        },
    );
    assert!(pipeline.drains[InputSource::Microphone.index()].is_empty());
    assert_eq!(pipeline.captions.views().len(), 2);
    pipeline.phase = Phase::Finishing;
    send(&mut pipeline, 7, withdraw(system, 1, 2));
    send(&mut pipeline, 7, withdraw(system, 1, 1));
    send(
        &mut pipeline,
        7,
        AsrEvent::Drained {
            source: system,
            epoch: 1,
            end_ms: 1_000,
        },
    );
    let rows = pipeline.captions.archive();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].english, "My name is.");
    assert_eq!(rows[0].end_ms, 500);
    assert_eq!(rows[1].english, "Current press.");
    assert!(
        pipeline
            .captions
            .evaluation_snapshot()
            .next()
            .unwrap()
            .final_input
    );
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
fn unavailable_speaker_model_releases_only_pending_labels_before_stop() {
    use speakers::Stage;

    let mut pipeline = Pipeline::new(
        Arc::new(AtomicU64::new(2)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
    );
    let now = Instant::now();
    pipeline.session = 2;
    pipeline.phase = Phase::Live;
    let speaker = speakers::Profile {
        id: "1".into(),
        name: "첫 화자".into(),
        avatar: 0,
        color: 0,
    };
    for (id, text) in [(1, "Let's start."), (2, "How are you?"), (3, "I am fine.")] {
        let start = id as i64 * 5000;
        let captions = &mut pipeline.captions;
        captions.ingest(id, start, start + 4000, true, text, vec![], false, now);
        let stage = if id == 1 {
            Stage::Final
        } else {
            Stage::Preview
        };
        captions.queue_speaker(id, stage, || true);
        if id < 3 {
            assert!(captions.speaker_identified(id, stage, Some(speaker.clone())));
            let work = captions
                .next_translation(now + Duration::from_secs(1))
                .unwrap();
            assert!(captions.translated(&work, Ok("번역 완료.".into())));
        }
    }
    pipeline.captions.queue_speaker(2, Stage::Final, || true);
    let unavailable = |session| Event::SpeakerUnavailable {
        session,
        error: "missing speaker model".into(),
    };
    pipeline.begin_finish(now);
    pipeline.handle(unavailable(1), now, |_, _| {});
    assert_eq!(pipeline.captions.evaluation_pending(), (1, 2));
    pipeline.handle(unavailable(2), now, |_, _| {});
    assert_eq!(pipeline.captions.evaluation_pending(), (1, 0));
    assert!(
        !pipeline
            .captions
            .speaker_identified(2, Stage::Final, Some(speaker.clone()))
    );
    let work = pipeline
        .captions
        .next_translation(now + Duration::from_secs(1))
        .unwrap();
    assert!(pipeline.captions.translated(&work, Ok("괜찮아요.".into())));
    pipeline.pump(now + Duration::from_secs(1));
    assert!(pipeline.phase == Phase::Stopped && !pipeline.stop_timed_out);
    let rows = pipeline.captions.archive();
    assert_eq!(rows[0].speaker.as_ref(), Some(&speaker));
    assert!(rows[1].speaker.is_none() && rows[2].speaker.is_none());
    assert_eq!(rows[2].korean, "괜찮아요.");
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
            finality: crate::sentences::Finality::Confirmed,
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
            finality: crate::sentences::Finality::Confirmed,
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
            work: Some(_),
            ..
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
            finality: crate::sentences::Finality::Confirmed,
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
        ..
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
    let TranslationCommand::Run { session, work, .. } = translation_jobs.try_recv().unwrap() else {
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
        finality: crate::sentences::Finality::Confirmed,
        text: text.into(),
    };
    for piece in assembler.push(input("You finished."), now) {
        captions.ingest_piece(InputSource::System, &piece, Vec::new(), false, now);
    }
    let original = captions
        .next_translation(now + Duration::from_secs(2))
        .unwrap();
    assert!(captions.translated(&original, Ok("다 끝내셨습니다.".into())));

    // A Qwen final may change only the original punctuation, at the same
    // timestamp. That must invalidate an older translation of the statement.
    for piece in assembler.push(input("You finished?"), now) {
        captions.ingest_piece(InputSource::System, &piece, Vec::new(), false, now);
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
fn captions_retry_preserves_other_results_and_survives_an_unrelated_success() {
    let mut pipeline = pipeline::Pipeline::new(
        Arc::new(AtomicU64::new(1)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
    );
    let now = Instant::now();
    pipeline.phase = Phase::Live;
    pipeline.session = 1;
    pipeline.translation_warm = true;
    let send = |pipeline: &mut pipeline::Pipeline, result| {
        let work = pipeline.captions.next_translation(now).unwrap();
        let id = work.id;
        pipeline.handle(
            Event::Translation {
                session: 1,
                work: Some(work),
                result,
            },
            now,
            |_, _| {},
        );
        id
    };
    let captions = &mut pipeline.captions;
    captions.ingest(1, 0, 1000, true, "The limit is 15.", vec![], false, now);
    assert_eq!(send(&mut pipeline, Ok("한도는 15입니다.".into())), 1);
    let captions = &mut pipeline.captions;
    captions.ingest(1, 0, 1100, true, "The limit is 50.", vec![], false, now);
    assert_eq!(send(&mut pipeline, Err("연결 실패".into())), 1);
    pipeline.captions.ingest_from(
        InputSource::Microphone,
        2,
        400,
        1200,
        true,
        "The file is ready.",
        vec![],
        false,
        now,
    );
    assert_eq!(send(&mut pipeline, Ok("파일이 준비됐어요.".into())), 2);
    assert!(pipeline.translation_error().unwrap().contains("연결 실패"));
    pipeline.retry_translations();
    assert_eq!(
        serde_json::json!(pipeline.captions.views())[0]["korean"],
        "한도는 15입니다."
    );
    let rows = pipeline.captions.archive();
    assert!(rows[0].korean.is_empty());
    assert_eq!(rows[1].korean, "파일이 준비됐어요.");
    assert_eq!(send(&mut pipeline, Ok("한도는 50입니다.".into())), 1);
    assert!(pipeline.translation_error().is_none());
    assert_eq!(pipeline.captions.evaluation_pending().0, 0);
    assert_eq!(pipeline.captions.archive()[0].korean, "한도는 50입니다.");
}

#[test]
fn captions_refresh_after_stop_keeps_failed_rows_in_the_archive() {
    let mut pipeline = pipeline::Pipeline::new(
        Arc::new(AtomicU64::new(0)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
    );
    let now = Instant::now();
    let captions = &mut pipeline.captions;
    captions.ingest(1, 0, 1000, true, "It was 15.", vec![], false, now);
    let work = captions.next_translation(now).unwrap();
    assert!(captions.translated(&work, Ok("50이었습니다.".into())));
    captions.stop();
    let before = serde_json::json!(captions.archive());
    assert_eq!(before[0]["status"], "uncertain");
    for phase in [Phase::Stopped, Phase::Error] {
        pipeline.phase = phase;
        pipeline.retry_translations();
        assert_eq!(serde_json::json!(pipeline.captions.archive()), before);
        assert_eq!(pipeline.captions.evaluation_pending().0, 0);
    }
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
        assert!(app.pipeline.translation_error().is_none());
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

#[cfg(target_os = "macos")]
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
    assert!(app.pipeline.translation_error().is_some());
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

#[test]
fn hidden_corrections_invalidate_queued_and_in_flight_previews_then_can_recover() {
    for in_flight in [false, true] {
        let mut p = Pipeline::new(
            Arc::default(),
            mpsc::channel().0,
            mpsc::channel().0,
            mpsc::sync_channel(1).0,
            Arc::new(capture::Silent),
        );
        p.phase = Phase::Live;
        let now = Instant::now();
        let source = InputSource::System;
        p.inputs[source.index()] = InputLane {
            state: InputPhase::Active,
            epoch: 1,
            ..InputLane::new(true)
        };
        let update = |p: &mut Pipeline, end_ms, text: &str| {
            let event = AsrEvent::Transcript {
                source,
                epoch: 1,
                id: 7,
                start_ms: 0,
                end_ms,
                text: text.into(),
                is_final: false,
            };
            p.handle(
                Event::Asr {
                    session: p.session,
                    event,
                },
                now + Duration::from_millis(end_ms as u64),
                |_, _| {},
            );
        };
        let time = |ms| now + Duration::from_millis(ms);
        update(&mut p, 1_000, "We can send the updated files.");
        let first = p.captions.next_translation(time(1_000)).unwrap();
        assert!(
            p.captions
                .translated(&first, Ok("수정한 파일을 보낼 수 있습니다.".into()))
        );
        let draft = "We can send the updated files tomorrow.";
        update(&mut p, 1_500, draft);
        let event = AsrEvent::PreviewPause {
            source,
            epoch: 1,
            id: 7,
        };
        p.handle(
            Event::Asr {
                session: p.session,
                event,
            },
            time(1_610),
            |_, _| {},
        );
        let active = in_flight.then(|| {
            p.captions
                .next_translation_with_previews(time(1_660), true, true)
                .unwrap()
        });
        update(&mut p, 2_000, "We can send the updated files next week if");
        if let Some(work) = active {
            assert!(
                !p.captions
                    .translated(&work, Ok("내일 보낼 수 있습니다.".into()))
            );
        }
        assert!(p.captions.next_translation(time(2_250)).is_none());
        update(&mut p, 2_500, draft);
        assert_eq!(
            p.captions.next_translation(time(2_700)).unwrap().text,
            draft
        );
    }
}

#[test]
fn a_slow_system_input_leaves_live_microphone_translation_available_and_vice_versa() {
    for delayed in InputSource::ALL {
        let (tx, rx) = mpsc::channel();
        let mut p = Pipeline::new(
            Arc::default(),
            mpsc::channel().0,
            tx,
            mpsc::sync_channel(1).0,
            Arc::new(capture::Silent),
        );
        let now = Instant::now();
        p.phase = Phase::Live;
        p.translation_warm = true;
        for source in InputSource::ALL {
            let feed = Arc::new(AudioFeed::default());
            if source == delayed {
                feed.advance(3_000);
            }
            let epoch = source.index() as u64 + 1;
            p.inputs[source.index()] = InputLane {
                state: InputPhase::Active,
                epoch,
                feed: Some(feed),
                ..InputLane::new(true)
            };
            let event = AsrEvent::Transcript {
                source,
                epoch,
                id: 1,
                start_ms: 0,
                end_ms: 1_200,
                text: "The meeting starts now.".into(),
                is_final: false,
            };
            p.handle(
                Event::Asr {
                    session: p.session,
                    event,
                },
                now,
                |_, _| {},
            );
        }
        p.pump(now + Duration::from_millis(200))
            .expect("the current input's preview");
        let TranslationCommand::Run {
            work: Some(work), ..
        } = rx.try_recv().unwrap()
        else {
            panic!("expected local work")
        };
        assert_eq!(work.id >> 32, 2 - delayed.index() as u64);
        assert!(!work.is_final);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn language_route_is_locked_but_display_preferences_are_independent() {
    use recognition::{Language, LanguagePreference, Locale, RecognitionMode};
    let dir = tempfile::tempdir().unwrap();
    let load = || LanguagePreference::load(Some(dir.path().to_owned()), false);
    std::fs::write(dir.path().join("bilingual.json"), b"true").unwrap();
    let mut pref = load();
    assert_eq!(pref.settings.recognition, RecognitionMode::Auto);
    let Request::SetLanguage(mut next)=serde_json::from_str(r#"{"type":"set_language","locale":"en","recognition":"ko","target":"en","show_original":false}"#).unwrap() else{panic!()};
    pref.update(next, true);
    assert_eq!(load().settings.target, Language::Ko);
    pref.update(next, false);
    assert_eq!(load().settings, next);
    assert_eq!(
        serde_json::to_value(load()).unwrap()["other"]["recognition"],
        "auto"
    );
    next.locale = Locale::Ko;
    next.show_original = true;
    pref.update(next, true);
    assert_eq!(load().settings, next);
    assert_eq!(
        std::fs::read(dir.path().join("bilingual.json")).unwrap(),
        b"true"
    );
}

#[test]
fn english_output_and_korean_input_clear_asr_hints_and_restore_them_on_return() {
    use recognition::{Language, RecognitionMode, Vocabulary};
    let (asr, commands) = mpsc::channel();
    let mut app = App::new(
        Arc::new(AtomicU64::new(0)),
        asr,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    );
    app.model_view.hy = true;
    app.model_view.qwen = true;
    app.pipeline.inputs[0].enabled = true;
    let hints = Vocabulary {
        enabled: true,
        terms: vec![("Beam".into(), "빔".into())],
    };
    app.applied_vocabulary = Some(hints.clone());
    for (target, mode, enabled) in [
        (Language::En, RecognitionMode::Auto, false),
        (Language::Ko, RecognitionMode::Ko, false),
        (Language::Ko, RecognitionMode::En, true),
    ] {
        let mut language = recognition::LanguagePreference::load(None, false);
        language.settings.target = target;
        language.settings.recognition = mode;
        app.language = Some(language);
        app.start(Instant::now());
        let mut jobs = commands.try_iter();
        let Some(AsrCommand::Vocabulary(v)) = jobs.next() else {
            panic!("missing ASR hints")
        };
        assert_eq!(
            v,
            if enabled {
                hints.clone()
            } else {
                Vocabulary::default()
            }
        );
        assert!(
            matches!(jobs.next(),Some(AsrCommand::Warm{english_captions,fixed_korean,bilingual,..})
            if english_captions==(target==Language::En) && fixed_korean==(mode==RecognitionMode::Ko) && bilingual==(mode==RecognitionMode::Auto))
        );
        app.pipeline.reset(Instant::now());
        commands.try_iter().for_each(drop);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn desktop_language_defaults_are_seeded_once_and_respect_legacy_choices() {
    use recognition::{Language, LanguagePreference, Locale, RecognitionMode};
    for (first, second) in [(Language::Ko, Language::En), (Language::En, Language::Ko)] {
        let dir = tempfile::tempdir().unwrap();
        let load = |lang| {
            LanguagePreference::load_with_system(Some(dir.path().to_owned()), false, Some(lang))
        };
        let mut pref = load(first);
        assert_eq!(pref.settings.target, first);
        assert_eq!(pref.settings.locale, Locale::System);
        assert_eq!(pref.settings.recognition, RecognitionMode::Auto);
        assert!(!pref.settings.show_original);
        assert_eq!(load(second).settings, pref.settings);
        let mut next = pref.settings;
        next.target = second;
        next.locale = Locale::Ko;
        next.recognition = RecognitionMode::Ko;
        next.show_original = true;
        pref.update(next, false);
        assert_eq!(pref.settings, next);
        next.recognition = RecognitionMode::Auto;
        assert_eq!(load(first).settings, next);
        std::fs::remove_file(dir.path().join("language.json")).unwrap();
        std::fs::write(dir.path().join("bilingual.json"), b"false").unwrap();
        let legacy = load(Language::En);
        assert_eq!(legacy.settings.target, Language::Ko);
        assert_eq!(legacy.settings.recognition, RecognitionMode::Auto);
        assert!(legacy.settings.show_original);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn desktop_clears_hidden_input_overrides_for_both_targets_only() {
    use recognition::{Language, LanguagePreference, Locale, RecognitionMode};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("language.json");
    let old = br#"{"target":"ko","locale":"en","recognition":"en","show_original":true,"other":{"recognition":"ko","show_original":false}}"#;
    std::fs::write(&path, old).unwrap();
    let load =
        || LanguagePreference::load_with_system(Some(dir.path().into()), false, Some(Language::En));
    let mut pref = load();
    assert!(pref.bilingual && pref.settings.show_original);
    assert_eq!(pref.settings.target, Language::Ko);
    assert_eq!(pref.settings.locale, Locale::En);
    assert_eq!(
        serde_json::to_value(&pref).unwrap()["other"],
        serde_json::json!({"recognition":"auto","show_original":false})
    );
    assert_eq!(std::fs::read(&path).unwrap(), old);
    let mut manual = pref.settings;
    manual.recognition = RecognitionMode::En;
    pref.update(manual, false);
    assert!(!pref.bilingual);
    manual.target = Language::En;
    manual.recognition = RecognitionMode::Ko;
    pref.update(manual, false);
    assert_eq!(pref.settings, manual);
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["recognition"], "auto");
    assert_eq!(saved["other"]["recognition"], "auto");
    assert!(load().bilingual);
}

fn idle_model_app() -> App {
    App::new(
        Arc::new(AtomicU64::new(0)),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(capture::Silent),
        Models::new(),
    )
}

#[cfg(target_os = "macos")]
#[test]
fn a_pending_pair_change_locks_only_the_measured_route() {
    use recognition::{Language, LanguagePreference, Locale, RecognitionMode};
    let folder = tempfile::tempdir().unwrap();
    let mut app = idle_model_app();
    app.language = Some(LanguagePreference::load(Some(folder.path().into()), false));
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut settings = app.language.as_ref().unwrap().settings;
    let mut next = settings;
    next.target = Language::En;
    next.recognition = RecognitionMode::Auto;
    for action in ["install", "resume", "activate"] {
        app.model_view.begin_setup(action, "balanced");
        app.handle(
            Event::InstallUpdate(serde_json::json!({"stage":"verifying","action":"verify"})),
            &events,
            now,
        );
        app.handle(Event::Ui(Request::SetLanguage(next)), &events, now);
        app.handle(
            Event::Ui(Request::SetBilingual { enabled: true }),
            &events,
            now,
        );
        assert_eq!(app.language.as_ref().unwrap().settings, settings);
        settings.locale = Locale::En;
        settings.show_original = !settings.show_original;
        app.handle(Event::Ui(Request::SetLanguage(settings)), &events, now);
        assert_eq!(app.language.as_ref().unwrap().settings, settings);
        app.handle(
            Event::SetupFinished(Ok(serde_json::json!({})), (false, false)),
            &events,
            now,
        );
        assert!(!app.model_view.changing_pair);
    }
    for (action, id) in [
        ("install", "speaker"),
        ("trial", "light"),
        ("resume_trial", "light"),
        ("scan", ""),
    ] {
        app.model_view.begin_setup(action, id);
        assert!(!app.model_view.changing_pair);
    }
    app.handle(Event::Ui(Request::SetLanguage(next)), &events, now);
    assert_eq!(app.language.as_ref().unwrap().settings, next);
}

#[test]
fn a_stale_route_cannot_start_or_cancel_a_working_quick_pick() {
    use recognition::{Language, LanguagePreference, RecognitionMode};
    let mut app = idle_model_app();
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut data = serde_json::json!({
        "active":"light","assessed":"light","context":app.performance_context(),
        "profiles":[
            {"id":"light", "qwen":"qwen06","hy":"hy18q4","translation":"Q4","installed":true},
            {"id":"balanced", "qwen":"qwen06","hy":"hy18q8","translation":"Q8","installed":true}
        ]
    });
    let report = |data| Event::SetupFinished(Ok(data), (true, true));
    app.handle(report(data.clone()), &events, now);
    let quick = serde_json::from_value(serde_json::json!({"id":"local:hy18q8"})).unwrap();
    assert!(app.pipeline.chooser.select(quick, 0));
    app.pipeline.inputs[0].enabled = true;
    app.setup
        .bind(app.performance_context(), &app.pipeline.chooser);
    app.setup.busy = true;
    let mut language = LanguagePreference::load(None, false);
    language.settings.target = Language::En;
    language.settings.recognition = RecognitionMode::Auto;
    app.language = Some(language);
    app.start(now);
    assert_eq!(app.pipeline.session, 0);

    // A failed test from the old language must not save a fallback.
    data["profiles"][1]["failed"] = true.into();
    app.handle(report(data.clone()), &events, now);
    assert_eq!(app.pipeline.chooser.local_profile(), Some("balanced"));
    let current = app.performance_context();
    assert!(app.needs_performance_scan(current));
    app.setup.bind(current, &app.pipeline.chooser);
    app.setup.busy = true;
    app.start(now);
    assert_eq!(app.pipeline.session, 0);

    data["context"] = serde_json::json!(current);
    data["assessed"] = "balanced".into();
    data["profiles"][0]["failed"] = true.into();
    data["profiles"][1]["failed"] = false.into();
    app.handle(report(data), &events, now);
    assert_eq!(app.pipeline.chooser.local_profile(), Some("balanced"));
    assert!(!app.route_check_pending());
    assert!(!app.model_view.retest_required && !app.model_view.unsupported);
}

#[test]
fn a_hard_device_limit_blocks_start_but_a_load_warning_does_not() {
    let mut app = idle_model_app();
    app.pipeline.inputs[0].enabled = true;
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let report = |grade: &str| {
        let data = serde_json::json!({"active":"efficient","assessed":"efficient","profiles":[
            {"id":"efficient","qwen":"qwen17cpu","hy":"hy18q4","translation":"Q4",
             "installed":true,"suitability":grade}
        ]});
        Event::SetupFinished(Ok(data), (true, true))
    };
    app.handle(report("unsupported"), &events, now);
    app.start(now);
    assert!(app.model_view.unsupported);
    assert!(matches!(app.pipeline.capture_issue, Some(("models", _))));
    assert_eq!(app.pipeline.session, 0);
    app.handle(report("possible_lag"), &events, now);
    assert!(!app.model_view.unsupported && !app.model_view.retest_required);
    assert!(app.pipeline.capture_issue.is_none());
    app.start(now);
    assert_eq!(app.pipeline.session, 1);
}

#[test]
fn runtime_readiness_cannot_override_a_rejected_default() {
    for flag in ["needs_review", "failed"] {
        let mut app = idle_model_app();
        app.pipeline.inputs[0].enabled = true;
        let now = Instant::now();
        let mut data = serde_json::json!({"active":"light", "profiles":[
            {"id":"light", "qwen":"qwen06","hy":"hy18q4","translation":"Q4","installed":true}
        ]});
        data["profiles"][0][flag] = true.into();
        let report = |data| Event::SetupFinished(Ok(data), (true, true));
        app.handle(report(data.clone()), &mpsc::channel().0, now);
        assert!(app.model_view.retest_required);
        app.start(now);
        assert!(matches!(app.pipeline.capture_issue, Some(("models", _))));
        assert!(!app.pipeline.phase.session_active());
        data["profiles"][0][flag] = false.into();
        app.handle(report(data), &mpsc::channel().0, now);
        assert!(!app.model_view.retest_required);
        assert!(app.pipeline.capture_issue.is_none());
    }
}

#[test]
fn an_early_trial_failure_preserves_the_working_pair_and_retry_intent() {
    let (events, _) = mpsc::channel();
    let mut app = idle_model_app();
    app.model_view.hy = true;
    app.model_view.qwen = true;
    app.model_view.installing = true;
    app.model_view.details = serde_json::json!({
        "active":"light", "job":{"action":"trial","id":"turbo_hy18q4","stage":"downloading"}
    });
    app.handle(
        Event::SetupFinished(Err("busy".into()), (false, false)),
        &events,
        Instant::now(),
    );
    assert!(app.model_view.hy && app.model_view.qwen && !app.model_view.installing);
    assert_eq!(app.model_view.details["active"], "light");
    assert_eq!(
        app.model_view.details["job"],
        serde_json::json!({
            "action":"trial","id":"turbo_hy18q4","stage":"error","message":"busy"
        })
    );
}

#[test]
fn returning_to_the_original_route_still_refreshes_advice_once_after_stop() {
    let mut app = idle_model_app();
    app.pipeline.inputs[0].enabled = true;
    app.pipeline.inputs[1].enabled = false;
    let original = app.performance_context();
    app.setup.bind(original, &app.pipeline.chooser);
    let inventory = serde_json::json!({"context":original,"profiles":[]});
    app.model_view.details = inventory.clone();
    app.pipeline.phase = Phase::Live;
    app.pipeline.inputs[1].enabled = true;
    assert!(!app.needs_performance_scan(app.performance_context()));
    assert!(app.model_view.advice_invalid);
    app.pipeline.inputs[1].enabled = false;
    assert!(!app.needs_performance_scan(app.performance_context()));
    app.pipeline.phase = Phase::Stopped;
    assert!(app.needs_performance_scan(original));
    app.setup.busy = true;
    assert!(!app.needs_performance_scan(original));
    app.handle(
        Event::SetupFinished(Ok(inventory), (false, false)),
        &mpsc::channel().0,
        Instant::now(),
    );
    assert!(!app.needs_performance_scan(original));
}

#[test]
fn changing_route_hides_previous_measurements_without_losing_installed_models() {
    let mut view = ModelView {
        details: serde_json::json!({
            "context":{"target":"ko"}, "active":"light", "trial":"efficient", "recommended":"accurate",
            "job":{"action":"benchmark","stage":"ready","message":"old", "measurement":{"final_ms":321}},
            "profiles":[
                {"id":"light","installed":true,"evidence":"usage","final_ms":321,"suitability":"measured_good"},
                {"id":"unsupported","failed":true,"suitability":"unsupported"}
            ]
        }),
        message: "old".into(),
        ..Default::default()
    };
    view.invalidate_advice();
    view.invalidate_advice();
    assert!(view.advice_invalid);
    assert!(
        serde_json::to_value(&view)
            .unwrap()
            .get("advice_invalid")
            .is_none()
    );
    assert_eq!(view.details["profiles"][1]["suitability"], "unsupported");
    assert_eq!(view.details["profiles"][1]["failed"], true);
    assert_eq!(
        view.details["profiles"][0],
        serde_json::json!({"id":"light","installed":true})
    );
    assert_eq!(view.details["active"], "light");
    assert!(view.details["job"]["measurement"].is_null());
    assert!(view.details["recommended"].is_null());
    assert!(view.message.is_empty());
}
