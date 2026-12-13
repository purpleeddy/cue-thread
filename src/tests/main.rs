use super::*;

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
    );
    let source = InputSource::System;
    app.session = 1;
    app.phase = Phase::Live;
    app.inputs[source.index()].state = InputPhase::Active;
    app.inputs[source.index()].epoch = 1;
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
    );
    let source = InputSource::System;
    app.session = 1;
    app.phase = Phase::Live;
    app.speaker_timeline = true;
    app.speaker_corroboration = false;
    app.inputs[source.index()].state = InputPhase::Active;
    app.inputs[source.index()].epoch = 1;
    app.add_caption(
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

    app.dirty = false;
    app.handle(update(800, vec![]), &events, now);
    assert_eq!(app.inputs[source.index()].speaker.committed_ms, 800);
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
    let views = serde_json::to_value(app.captions.views()).unwrap();
    assert_eq!(views[0]["speaker"]["id"], "first");

    app.dirty = false;
    app.handle(update(2_400, vec![]), &events, now);
    assert_eq!(app.inputs[source.index()].speaker.committed_ms, 2_400);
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
    );
    let source = InputSource::Microphone;
    let index = source.index();
    app.phase = Phase::Starting;
    app.session = 1;
    app.inputs[index] = InputLane {
        state: InputPhase::Starting,
        epoch: 1,
        feed: Some(Arc::new(AudioFeed::default())),
        ..InputLane::new(true)
    };

    assert!(app.handle_audio(source, 1, AudioEvent::Ready, now));
    assert!(app.handle_audio(source, 1, AudioEvent::Pcm { end_ms: 80 }, now));
    assert!(app.inputs[index].signal == InputSignal::Quiet);
    let _ = app.pump(now + PCM_TIMEOUT);
    assert!(app.inputs[index].signal == InputSignal::Stalled);
    assert!(app.handle_audio(
        source,
        1,
        AudioEvent::Pcm { end_ms: 160 },
        now + PCM_TIMEOUT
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
    assert!(app.inputs[index].signal == InputSignal::Speech);
    app.add_caption(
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
    assert!(app.phase == Phase::Live);
    assert_eq!(app.captions.views().len(), 1);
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
    );
    app.phase = Phase::Live;
    app.inputs[0].sentences.push(
        Piece {
            id: 1,
            start_ms: 0,
            end_ms: 500,
            is_final: true,
            text: "My name is".into(),
        },
        now,
    );
    assert!(app.captions.views().is_empty());

    app.handle(Event::Ui(Request::Stop), &events, now);
    assert!(app.phase == Phase::Stopped);
    let views = serde_json::to_value(app.captions.views()).unwrap();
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
    );
    app.session = 7;
    app.phase = Phase::Live;
    app.translation_warm = true;
    app.speaker_timeline = false;
    app.inputs[0] = InputLane {
        state: InputPhase::Active,
        epoch: 4,
        feed: Some(Arc::new(AudioFeed::default())),
        ..InputLane::new(true)
    };
    app.handle(Event::Ui(Request::Stop), &events, now);
    assert!(app.phase == Phase::Finishing);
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
    assert!(app.phase == Phase::Stopped);
    let views = serde_json::to_value(app.captions.views()).unwrap();
    assert_eq!(views[0]["korean"], "파란 열차는 여덟 시에 출발합니다.");
    assert_eq!(app.active.load(Ordering::Acquire), 0);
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
    );
    app.session = 7;
    app.translation_warm = true;
    app.phase = Phase::Live;
    app.started_at = Some(now - Duration::from_secs(2));
    for source in InputSource::ALL {
        let epoch = source.index() as u64 + 10;
        app.inputs[source.index()] = InputLane {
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
    assert_eq!(app.captions.views().len(), 2);
    let _ = app.pump(now);
    let TranslationCommand::Run { session, work } = translation_jobs.try_recv().unwrap() else {
        panic!("expected a queued translation");
    };

    app.handle(Event::Ui(Request::CancelToHome), &events, now);
    assert!(app.phase == Phase::Idle);
    assert_eq!(app.elapsed(now), 0);
    assert_eq!(app.active.load(Ordering::Acquire), 0);
    assert!(
        app.inputs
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
    assert!(app.captions.views().is_empty());
    assert!(app.inputs.iter().all(|lane| lane.feed.is_none()));
}

#[test]
fn english_passthrough_cannot_pass_the_korean_readiness_test() {
    assert!(korean(Ok(SAMPLE.into())).is_err());
    assert!(korean(Ok("진정한 사랑을 발견했습니다.".into())).is_ok());
}

#[test]
fn standalone_acknowledgments_exclude_questions_and_clauses() {
    for source in ["Yeah.", "Okay. Perfect.", "THANK YOU!", "Yes, okay."] {
        assert!(is_standalone_acknowledgment(source), "{source}");
    }
    for source in [
        "",
        "Okay?",
        "Yeah？",
        "That is perfect.",
        "Yes, we did.",
        "Not okay.",
    ] {
        assert!(!is_standalone_acknowledgment(source), "{source}");
    }
}

#[test]
fn final_question_translation_preserves_punctuation_and_quotes() {
    for (source, translated, expected) in [
        (
            "Where is the file?",
            "파일이 어디 있나요.",
            "파일이 어디 있나요?",
        ),
        (
            "Where is the file?",
            "파일이 어디 있나요?",
            "파일이 어디 있나요?",
        ),
        ("“Are you ready?”", "“준비됐나요.”", "“준비됐나요?”"),
        ("Are you ready?!", "준비됐나요!", "준비됐나요!?"),
        ("Are you ready?", "준비됐나요。", "준비됐나요?"),
        ("Are you ready?", "준비됐나요…", "준비됐나요…?"),
        ("This is ready.", "준비됐습니다.", "준비됐습니다."),
        (
            "Could you tell me where",
            "어디인지 알려 주실 수",
            "어디인지 알려 주실 수",
        ),
    ] {
        assert_eq!(
            translation_punctuation(source, translated.into(), true),
            expected
        );
        assert_eq!(
            translation_punctuation(source, translated.into(), false),
            translated
        );
    }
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
    let translated =
        translation_punctuation(&retried.text, "다 끝내셨나요.".into(), retried.is_final);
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
fn echo_guard_preserves_native_repro_five_and_skips_shared_endings() {
    let previous = [ContextTurn {
        english: "Please keep the red folder on the wooden desk.".into(),
        korean: "나무 책상 위의 빨간 폴더를 잘 보관해 주세요.".into(),
    }];
    assert!(echoes_previous_translation(
        "We moved the meeting from Tuesday to Friday.",
        "배경 정보에 따라 나무 책상 위의 빨간 서류함을 그대로 두었습니다.",
        &previous,
    ));
    let questions = [ContextTurn {
        english: "Could you inspect the invoice?".into(),
        korean: "청구서를 확인해 주실 수 있나요?".into(),
    }];
    assert!(!echoes_previous_translation(
        "Would you review tomorrow's agenda?",
        "내일 의제를 확인해 주실 수 있나요?",
        &questions,
    ));
    let paraphrase = [ContextTurn {
        english: "We need a decent profit margin.".into(),
        korean: "합리적인 이윤을 남겨야 합니다.".into(),
    }];
    assert!(!echoes_previous_translation(
        "A sensible return is necessary.",
        "합리적인 이윤을 남겨야 합니다.",
        &paraphrase,
    ));
}

#[test]
fn echo_guard_catches_long_whole_turn_despite_a_shared_auxiliary() {
    let previous = [ContextTurn {
        english: "The server must be restarted tomorrow after maintenance.".into(),
        korean: "점검이 끝난 뒤 서버를 내일 다시 시작해야 합니다.".into(),
    }];
    assert!(echoes_previous_translation(
        "The budget must be approved today.",
        &previous[0].korean,
        &previous,
    ));
    assert!(!echoes_previous_translation(
        "The server must be restarted next week.",
        &previous[0].korean,
        &previous,
    ));
}

#[test]
fn unresolved_echo_is_bounded_and_never_returned_as_a_normal_translation() {
    let context = [ContextTurn {
        english: "Return the parcel to the front desk.".into(),
        korean: "소포를 일 층 안내 데스크에 맡겨 주세요.".into(),
    }];
    let echo = "앞서 말씀하신 대로 소포를 일 층 안내 데스크에 맡겼습니다.";
    for retry in [
        Err("timeout".to_owned()),
        Ok(echo.to_owned()),
        Ok("Wrong language.".to_owned()),
    ] {
        let mut calls = 0;
        let (result, trace) = translate_checked_with(
            "Lunch starts after the inspection.",
            &context,
            true,
            "",
            |_, supplied, _| {
                calls += 1;
                if calls == 1 {
                    assert_eq!(supplied.len(), 1);
                    Ok(echo.into())
                } else {
                    assert!(supplied.is_empty());
                    retry.clone()
                }
            },
        );
        assert_eq!(calls, 2);
        assert_eq!(
            result.as_ref().err().map(String::as_str),
            Some(captions::CONTEXT_ECHO_REVIEW)
        );
        assert!(trace.echo_detected && trace.no_context_retry_attempted && trace.unresolved_echo);
        assert!(!trace.no_context_correction_used);
    }
}

#[test]
fn echo_correction_and_preview_paths_record_only_the_context_actually_used() {
    let context = [ContextTurn {
        english: "Return the parcel to the front desk.".into(),
        korean: "소포를 일 층 안내 데스크에 맡겨 주세요.".into(),
    }];
    let echo = "앞서 말씀하신 대로 소포를 일 층 안내 데스크에 맡겼습니다.";
    let mut calls = 0;
    let (result, trace) = translate_checked_with(
        "Lunch starts after the inspection.",
        &context,
        true,
        "",
        |_, supplied, _| {
            calls += 1;
            if calls == 1 {
                Ok(echo.into())
            } else {
                assert!(supplied.is_empty());
                Ok("점검이 끝나면 점심을 먹습니다.".into())
            }
        },
    );
    assert_eq!(calls, 2);
    assert_eq!(result.unwrap(), "점검이 끝나면 점심을 먹습니다.");
    assert!(trace.no_context_retry_attempted && trace.no_context_correction_used);
    assert!(!trace.unresolved_echo);

    let mut calls = 0;
    let (result, trace) = translate_checked_with(
        "Lunch starts after the inspection.",
        &context,
        false,
        "",
        |_, _, _| {
            calls += 1;
            Ok(echo.into())
        },
    );
    assert_eq!(calls, 1);
    assert_eq!(
        result.as_ref().err().map(String::as_str),
        Some(captions::CONTEXT_ECHO_REVIEW)
    );
    assert!(trace.unresolved_echo && !trace.no_context_retry_attempted);

    let mut calls = 0;
    let (result, trace) = translate_checked_with(
        "Lunch starts after the inspection.",
        &context,
        true,
        "source_only",
        |_, supplied, _| {
            calls += 1;
            assert!(supplied.is_empty());
            Ok(echo.into())
        },
    );
    assert_eq!(calls, 1);
    assert!(result.is_ok());
    assert!(!trace.echo_detected && !trace.no_context_retry_attempted);
}

#[test]
fn echo_review_is_per_row_without_a_global_notice() {
    let (asr, _) = mpsc::channel();
    let (translator, _) = mpsc::channel();
    let (events, _) = mpsc::channel();
    let now = Instant::now();
    let mut app = App::new(
        Arc::new(AtomicU64::new(1)),
        asr,
        translator,
        mpsc::sync_channel(1).0,
    );
    app.phase = Phase::Live;
    app.session = 1;
    app.captions.ingest(
        1,
        0,
        1_000,
        true,
        "Lunch starts after the inspection.",
        vec![],
        false,
        now,
    );
    let work = app.captions.next_translation(now).unwrap();
    app.handle(
        Event::Translation {
            session: 1,
            work: Some(work),
            result: Err(captions::CONTEXT_ECHO_REVIEW.into()),
        },
        &events,
        now,
    );
    assert!(app.translation_error.is_none());
    let views = serde_json::to_value(app.captions.views()).unwrap();
    assert_eq!(views[0]["status"], "uncertain");
    assert_eq!(views[0]["reason"], captions::CONTEXT_ECHO_REVIEW);
}

#[test]
fn unrelated_translations_repeating_a_previous_korean_passage_are_rechecked() {
    let previous = [ContextTurn {
        english: "Return the parcel to the front desk.".into(),
        korean: "소포를 일 층 안내 데스크에 맡겨 주세요.".into(),
    }];
    let echo = "앞서 말씀하신 대로 소포를 일 층 안내 데스크에 맡겼습니다.";
    assert!(echoes_previous_translation(
        "Lunch starts after the inspection.",
        echo,
        &previous
    ));
    assert!(!echoes_previous_translation(
        "Lunch starts after the inspection.",
        "점검이 끝나면 점심을 먹습니다.",
        &previous
    ));
    assert!(!echoes_previous_translation(
        "Leave another parcel at the entrance.",
        echo,
        &previous
    ));
    assert!(!echoes_previous_translation(
        "Can we send it again?",
        echo,
        &previous
    ));
    assert!(!echoes_previous_translation(
        "Yes, please.",
        echo,
        &previous
    ));
}

fn turns(texts: &[&str]) -> Vec<ContextTurn> {
    texts
        .iter()
        .map(|text| ContextTurn {
            english: text.to_string(),
            korean: String::new(),
        })
        .collect()
}

#[test]
fn context_skips_fillers_but_keeps_recent_meaning_in_order() {
    let history = turns(&[
        "Old.",
        "Server.",
        "Okay.",
        "Firewall.",
        "Let me check.",
        "I see.",
    ]);
    for final_input in [false, true] {
        assert_eq!(
            translation_context("Open the port.", &history, final_input, ""),
            turns(&["Server.", "Firewall."])
        );
    }
    assert_eq!(
        translation_context("Open the port.", &history, true, "recent_two"),
        history[4..]
    );
    assert!(translation_context("Thanks.", &history, true, "").is_empty());
    assert!(
        translation_context(
            "Next.",
            &turns(&[
                "Old.",
                "Okay.",
                "Um.",
                "I see.",
                "One moment.",
                "All right.",
                "Ok."
            ]),
            true,
            ""
        )
        .is_empty()
    );
}

#[test]
fn context_respects_topic_boundaries_and_substantive_answers() {
    for text in [
        "Yes.",
        "No.",
        "Okay, deploy it.",
        "No, 15 ms.",
        "Okay?",
        "Changing the subject line is easy.",
    ] {
        assert_eq!(
            translation_context("Then what?", &turns(&[text]), true, ""),
            turns(&[text])
        );
    }
    let answer = turns(&["Should I deploy?", "Okay."]);
    assert_eq!(translation_context("Do it.", &answer, true, ""), answer);
    assert!(translation_context("Switching gears, we need a port.", &answer, true, "").is_empty());
    assert_eq!(
        translation_context(
            "Is it ready?",
            &turns(&["Old.", "Changing the subject.", "New.", "I see."]),
            true,
            ""
        ),
        turns(&["New."])
    );
    assert_eq!(
        translation_context(
            "Is it ready?",
            &turns(&["Old.", "Moving on to shipping."]),
            true,
            ""
        ),
        turns(&["Moving on to shipping."])
    );
}

#[test]
fn replay_expires_each_context_candidate_at_fifteen_seconds() {
    let mut history = eval_replay::TranslationHistory::default();
    history.push(1000, turns(&["Old."]).remove(0));
    history.push(9000, turns(&["Recent."]).remove(0));
    assert_eq!(history.recent(16000).len(), 2);
    assert_eq!(history.recent(16001), turns(&["Recent."]));
}

#[test]
fn selective_context_limits_previous_turns_to_fragments_and_references() {
    let previous = vec![ContextTurn {
        english: "The deployment is scheduled for Thursday.".into(),
        korean: "배포는 목요일로 예정되어 있습니다.".into(),
    }];
    for source in [
        "Thanks.",
        "Friday at noon.",
        "Please move the rollout to Friday morning.",
    ] {
        assert!(translation_context(source, &previous, true, "selective_context").is_empty());
    }
    for source in [
        "Can we move it to Friday morning?",
        "But we need two more days.",
        "That seems right.",
    ] {
        assert_eq!(
            translation_context(source, &previous, true, "selective_context"),
            previous
        );
    }
    assert_eq!(
        translation_context("Thanks.", &previous, true, "context_baseline"),
        previous
    );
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
            captions::translation_review(english, korean).is_some(),
            flagged,
            "{english}"
        );
    }
}
