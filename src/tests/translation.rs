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
    for final_input in [false, true] {
        for reply in ["Thanks.", "Good. Thank you.", "Okay."] {
            assert!(translation_context(reply, &history, final_input, "").is_empty());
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
