use super::context::is_standalone_acknowledgment;
use super::validation::{
    Review, echoes_previous_translation, leaked_background, missing_duration, restores_duration,
};
use super::*;
use crate::eval_replay;

#[test]
fn english_passthrough_cannot_pass_the_korean_readiness_test() {
    assert!(korean(Ok(SAMPLE.into())).is_err());
    assert!(korean(Ok("진정한 사랑을 발견했습니다.".into())).is_ok());
}

#[test]
fn standalone_acknowledgments_exclude_questions_and_clauses() {
    for source in [
        "Yeah.",
        "Okay. Perfect.",
        "THANK YOU!",
        "Yes, okay.",
        "Good. Thank you.",
        "Great, thank you!",
    ] {
        assert!(is_standalone_acknowledgment(source), "{source}");
    }
    for source in [
        "",
        "Okay?",
        "Yeah？",
        "That is perfect.",
        "Yes, we did.",
        "Not okay.",
        "Good. Thank you for your help.",
        "Right, thank you?",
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
            Experiment::Default,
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
            Some(CONTEXT_ECHO_REVIEW)
        );
        assert!(trace.echo_detected && trace.no_context_retry_attempted && trace.unresolved_echo);
        assert_eq!(trace.retry_reason, Some(Review::ContextEcho));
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
        Experiment::Default,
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
        Experiment::Default,
        |_, _, _| {
            calls += 1;
            Ok(echo.into())
        },
    );
    assert_eq!(calls, 1);
    assert_eq!(
        result.as_ref().err().map(String::as_str),
        Some(CONTEXT_ECHO_REVIEW)
    );
    assert!(trace.unresolved_echo && !trace.no_context_retry_attempted);
    assert_eq!(trace.retry_reason, None);

    let mut calls = 0;
    let (result, trace) = translate_checked_with(
        "Lunch starts after the inspection.",
        &context,
        true,
        Experiment::SourceOnly,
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
            translation_context("Open the port.", &history, final_input, Experiment::Default),
            turns(&["Server.", "Firewall."])
        );
    }
    assert_eq!(
        translation_context("Open the port.", &history, true, Experiment::RecentTwo),
        history[4..]
    );
    for final_input in [false, true] {
        for reply in ["Thanks.", "Good. Thank you.", "Okay."] {
            assert!(
                translation_context(reply, &history, final_input, Experiment::Default).is_empty()
            );
        }
    }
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
            Experiment::Default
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
            translation_context("Then what?", &turns(&[text]), true, Experiment::Default),
            turns(&[text])
        );
    }
    let answer = turns(&["Should I deploy?", "Okay."]);
    assert_eq!(
        translation_context("Do it.", &answer, true, Experiment::Default),
        answer
    );
    assert!(
        translation_context(
            "Switching gears, we need a port.",
            &answer,
            true,
            Experiment::Default
        )
        .is_empty()
    );
    assert_eq!(
        translation_context(
            "Is it ready?",
            &turns(&["Old.", "Changing the subject.", "New.", "I see."]),
            true,
            Experiment::Default
        ),
        turns(&["New."])
    );
    assert_eq!(
        translation_context(
            "Is it ready?",
            &turns(&["Old.", "Moving on to shipping."]),
            true,
            Experiment::Default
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
        assert!(
            translation_context(source, &previous, true, Experiment::SelectiveContext).is_empty()
        );
    }
    for source in [
        "Can we move it to Friday morning?",
        "But we need two more days.",
        "That seems right.",
    ] {
        assert_eq!(
            translation_context(source, &previous, true, Experiment::SelectiveContext),
            previous
        );
    }
    assert_eq!(
        translation_context("Thanks.", &previous, true, Experiment::ContextBaseline),
        previous
    );
}

#[test]
fn korean_replies_bypass_translation_but_mixed_requests_do_not() {
    let reply = "내일은 3시에 만나요.";
    let (text, _) = translate_checked_with(
        reply,
        &[],
        true,
        Experiment::Default,
        |_, _, _| unreachable!(),
    );
    assert_eq!(text.unwrap(), reply);
    for source in [
        "이번 주에는 check the budget 부탁드립니다.",
        "Check the budget.",
        "2026",
    ] {
        let mut called = false;
        let _ = translate_checked_with(source, &[], true, Experiment::Default, |_, _, _| {
            called = true;
            Ok("예산을 확인해 주세요.".into())
        });
        assert!(called);
    }
}

#[test]
fn spoken_durations_retry_once_only_when_the_contextual_final_omits_the_unit() {
    let context = [ContextTurn {
        english: "We release every month.".into(),
        korean: "매달 출시합니다.".into(),
    }];
    let source = "We have met that deadline for six years.";
    for final_input in [true, false] {
        let mut calls = 0;
        let (result, trace) = translate_checked_with(
            source,
            &context,
            final_input,
            Experiment::Default,
            |_, turns, _| {
                calls += 1;
                if turns.is_empty() {
                    Ok("6년간 기한을 지켰습니다.".into())
                } else {
                    Ok("기한을 지켰습니다.".into())
                }
            },
        );
        assert_eq!(calls, if final_input { 2 } else { 1 });
        assert_eq!(trace.no_context_correction_used, final_input);
        assert_eq!(
            trace.retry_reason,
            final_input.then_some(Review::MissingDuration)
        );
        assert_eq!(result.unwrap().contains("6년"), final_input);
    }
    assert!(missing_duration("We waited two months.", "두 달 기다렸습니다.").is_none());
    assert!(missing_duration("Five minutes.", "오 분입니다.").is_none());
    assert!(missing_duration("Read the minutes.", "회의록을 읽으세요.").is_none());
    assert_eq!(
        missing_duration("For fifteen seconds.", "잠깐 기다리세요."),
        Some((15, "초"))
    );
    assert!(restores_duration("6 년을 기다렸습니다.", 6, "년"));
    assert!(!restores_duration("16년을 기다렸습니다.", 6, "년"));
}

#[test]
fn duration_checks_bind_the_whole_count_to_the_unit() {
    for wrong in ["해결했습니다.", "16년", "1.6년", "십육 년", "열여섯 해"] {
        assert_eq!(missing_duration("For six years.", wrong), Some((6, "년")));
        assert!(!restores_duration(wrong, 6, "년"));
    }
    for correct in ["6년간", "육 년 동안", "여섯 해가 지났습니다."] {
        assert!(missing_duration("For six years.", correct).is_none());
    }
    for compound in [
        "Twenty six years.",
        "Twenty-six years.",
        "One hundred six years.",
        "One hundred and six years.",
        "One point six years.",
    ] {
        assert!(missing_duration(compound, "오래됐습니다.").is_none());
    }
    for (source, correction) in [
        ("Wait for two months.", "두 달 기다리세요."),
        ("Wait for five minutes.", "오 분 기다리세요."),
        ("Wait for fifteen seconds.", "십오 초 기다리세요."),
    ] {
        let context = [ContextTurn {
            english: "The schedule changed.".into(),
            korean: String::new(),
        }];
        let (result, trace) = translate_checked_with(
            source,
            &context,
            true,
            Experiment::Default,
            |_, turns, _| {
                Ok(if turns.is_empty() {
                    correction
                } else {
                    "기다리세요."
                }
                .into())
            },
        );
        assert!(trace.no_context_correction_used);
        assert_eq!(result.unwrap(), correction);
    }
}

#[test]
fn a_retry_must_preserve_all_durations_even_when_the_first_is_restored() {
    let context = [ContextTurn {
        english: "We release every month.".into(),
        korean: "매달 출시합니다.".into(),
    }];
    let source = "We waited for six years and two months.";
    let original = "두 달 기다렸습니다.";
    let mut calls = 0;
    let (result, trace) = translate_checked_with(
        source,
        &context,
        true,
        Experiment::Default,
        |_, turns, _| {
            calls += 1;
            Ok(if turns.is_empty() {
                "6년 기다렸습니다."
            } else {
                original
            }
            .into())
        },
    );
    assert_eq!(calls, 2);
    assert_eq!(result.unwrap(), original);
    assert!(!trace.no_context_correction_used);
    assert!(trace.review(source, original).is_some());
}

#[test]
fn background_leaks_retry_once_without_clipping_the_current_answer() {
    let context = [ContextTurn {
        english: "We have moved the entire workshop to next Thursday morning.".into(),
        korean: "전체 워크숍 일정을 다음 주 목요일 오전으로 옮겼습니다.".into(),
    }];
    let source = "Can we confirm the date?";
    for output in [
        "회의 일정입니다.\n번역된 소스 텍스트: 날짜를 확인할까요?",
        "전체 워크숍 일정을 다음 주 목요일 오전으로 옮겼습니다. 자세한 내용을 다시 한번 말씀드리겠습니다.\n날짜를 확인할까요?",
    ] {
        let mut calls = 0;
        let (result, trace) = translate_checked_with(
            source,
            &context,
            true,
            Experiment::Default,
            |_, turns, _| {
                calls += 1;
                Ok(if turns.is_empty() {
                    "날짜를 확인할까요?"
                } else {
                    output
                }
                .into())
            },
        );
        assert_eq!(calls, 2);
        assert!(trace.no_context_correction_used);
        assert_eq!(result.unwrap(), "날짜를 확인할까요?");
    }
    assert!(!leaked_background(
        "Read the source text.",
        "[소스 텍스트] 신청 조건",
        &context
    ));
    assert!(!leaked_background(
        "Two updates.",
        "첫째, 일정입니다.\n둘째, 예산입니다.",
        &context
    ));
    assert!(!leaked_background(
        "Can you repeat it?",
        &context[0].korean,
        &context
    ));
}

#[test]
fn review_preserves_the_first_warning_and_distinguishes_unit_mismatches() {
    for (source, target, issue, message) in [
        (
            "Never wait −20 ms.",
            "20밀리초 기다리세요.",
            Review::NumberMismatch,
            "원문과 번역의 숫자 또는 부호가 다릅니다.",
        ),
        (
            "10 ms and 5%.",
            "5밀리초와 10%입니다.",
            Review::UnitMismatch,
            "번역에서 숫자에 해당하는 단위를 확인해 주세요.",
        ),
        (
            "Count milliseconds.",
            "시간을 세세요.",
            Review::MissingUnit,
            "번역에서 원문의 단위가 확인되지 않습니다.",
        ),
        (
            "Never wait.",
            "기다리세요.",
            Review::MissingNegation,
            "금지나 부정을 나타내는 표현을 다시 확인하세요.",
        ),
    ] {
        assert_eq!(translation_review(source, target), Some(issue));
        assert_eq!(
            TranslationDiagnostics::default().review(source, target),
            Some(message)
        );
    }
    assert_eq!(
        translation_review("Wait 20 ms.", "20밀리초 기다리세요."),
        None
    );
}

#[test]
fn review_retry_keeps_selected_context_and_rejects_a_new_error() {
    let source = "Never wait 20 ms.";
    let original = "10밀리초 기다리지 마세요.";
    let history = turns(&["Check the server.", "Okay."]);
    let mut calls = 0;
    let (result, trace) = translate_checked_with(
        source,
        &history,
        true,
        Experiment::from("unknown"),
        |input, context, review| {
            assert_eq!(input, source);
            assert_eq!(context, ["Check the server."]);
            assert_eq!(review, calls == 1);
            calls += 1;
            Ok(if review {
                "20밀리초 기다리세요."
            } else {
                original
            }
            .into())
        },
    );
    assert_eq!(calls, 2);
    assert_eq!(result.unwrap(), original);
    assert_eq!(trace.initial_context, history[..1]);
    assert_eq!(
        trace.review(source, original),
        Some(Review::NumberMismatch.message())
    );
    let serialized = serde_json::to_value(&trace).unwrap();
    assert!(serialized.get("initial_context").is_none());
    assert_eq!(serialized["retry_reason"], "number_mismatch");
}

#[test]
fn preview_duration_review_depends_on_the_selected_turns_only() {
    let recent = turns(&["Check the server."]);
    let source = "Wait for two minutes.";
    for (experiment, uses_context) in [
        ("selective_context", false),
        ("semantic_fidelity", false),
        ("source_only", true),
        ("context_baseline", true),
        ("recent_two", true),
        ("", true),
    ] {
        let (result, trace) = translate_checked_with(
            source,
            &recent,
            false,
            experiment.into(),
            |input, context, review| {
                assert_eq!(input, source);
                assert_eq!(!context.is_empty(), uses_context);
                assert!(!review);
                Ok("기다리세요.".into())
            },
        );
        assert_eq!(
            trace.context_omits_duration(source, &result.unwrap()),
            uses_context
        );
    }
}
