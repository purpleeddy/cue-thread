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
fn spoken_identifiers_preserve_digits_in_previews_and_finals() {
    for (source, code) in [
        ("Q Z zero nine", "QZ09"),
        ("Q Z zero nine.", "QZ09."),
        (
            "L M X W T One two three four five six seven eight",
            "LMXWT12345678",
        ),
    ] {
        for is_final in [false, true] {
            let (result, trace) = translate_checked_with(
                source,
                &[],
                is_final,
                Experiment::Default,
                |_, _, _| unreachable!(),
            );
            assert_eq!(result.unwrap(), code);
            assert_eq!(trace.review(source, code), None);
        }
    }
    // Once the preview grows into a sentence, translate the entire utterance.
    let sentence = "Q Z zero nine is ready.";
    for is_final in [false, true] {
        let (result, _) = translate_checked_with(
            sentence,
            &[],
            is_final,
            Experiment::Default,
            |source, _, _| {
                assert_eq!(source, sentence);
                Ok("QZ09가 준비됐어요.".into())
            },
        );
        assert_eq!(result.unwrap(), "QZ09가 준비됐어요.");
    }
}

#[test]
fn ambiguous_or_registered_identifiers_still_require_translation() {
    for source in [
        "Q zero nine",
        "Q Z M T W E zero nine",
        "Q Z nine",
        "Q Z one two three four five six seven eight nine",
        "I M zero nine",
        "Q z zero nine",
        "QZ zero nine",
        "Q Z oh nine",
        "Q Z zero nine?",
        "Q Z zero, nine",
        "Q Z zero nine more",
    ] {
        let (result, _) =
            translate_checked_with(source, &[], true, Experiment::Default, |_, _, _| {
                Ok("Unrelated text".into())
            });
        assert!(result.is_err(), "{source}");
    }
    let (result, _) = retry::translate_excluding(
        "Q Z zero nine",
        &[],
        true,
        Experiment::Default,
        &[],
        &[("Q Z".into(), "큐제트".into())],
        |_, _, _| Ok("큐제트09".into()),
    );
    assert_eq!(result.unwrap(), "큐제트09");
}

#[test]
fn unexpected_kana_is_withheld_in_previews_and_corrected_once_on_final() {
    let history = turns(&["Check the server."]);
    for final_input in [false, true] {
        let mut passes = Vec::new();
        let (result, trace) = translate_checked_with(
            "For telemetry.",
            &history,
            final_input,
            Experiment::Default,
            |_, context, pass| {
                passes.push(pass);
                if pass == TranslationPass::Standard {
                    assert_eq!(context, ["Check the server."]);
                    Ok("テレ메틱에 관해서는.".into())
                } else {
                    assert_eq!(pass, TranslationPass::Script);
                    assert!(context.is_empty());
                    Ok("원격 측정에 관해서는.".into())
                }
            },
        );
        assert!(trace.script_detected);
        assert_eq!(trace.no_context_retry_attempted, final_input);
        assert_eq!(trace.no_context_correction_used, final_input);
        if final_input {
            assert_eq!(passes, [TranslationPass::Standard, TranslationPass::Script]);
            assert_eq!(result.unwrap(), "원격 측정에 관해서는.");
        } else {
            assert_eq!(passes, [TranslationPass::Standard]);
            assert_eq!(result.unwrap_err(), SCRIPT_REVIEW);
        }
    }
}

#[test]
fn kana_and_numeric_errors_share_one_corrective_request() {
    for candidate in [
        Err("timeout".into()),
        Ok("テレ메트리를 15로 설정하세요.".into()),
        Ok("원격 측정값을 50으로 설정하세요.".into()),
        Ok("Set telemetry to 15.".into()),
    ] {
        let mut passes = Vec::new();
        let (result, _) = translate_checked_with(
            "Set telemetry to 15.",
            &[],
            true,
            Experiment::Default,
            |_, _, pass| {
                passes.push(pass);
                if passes.len() == 1 {
                    Ok("ﾃﾚ메트리를 50으로 설정하세요.".into())
                } else {
                    candidate.clone()
                }
            },
        );
        assert_eq!(passes, [TranslationPass::Standard, TranslationPass::Script]);
        assert_eq!(result.unwrap_err(), SCRIPT_REVIEW);
    }
    let mut passes = Vec::new();
    let first = "원격 측정값을 50으로 설정하세요.";
    let (result, _) = translate_checked_with(
        "Set telemetry to 15.",
        &[],
        true,
        Experiment::Default,
        |_, _, pass| {
            passes.push(pass);
            Ok(if passes.len() == 1 {
                first
            } else {
                "テレ메트리를 15로 설정하세요."
            }
            .into())
        },
    );
    assert_eq!(passes, [TranslationPass::Standard, TranslationPass::Review]);
    assert_eq!(result.unwrap(), first);
}

#[test]
fn only_kana_from_the_source_or_complete_matched_targets_is_allowed() {
    let history = turns(&["We discussed テレ yesterday."]);
    let terms = [("Blue Vale".into(), "ブルーベール".into())];
    for (source, text, allowed) in [
        ("For telemetry.", "テレ메틱에 관해서는.", false),
        ("Telemetry.", "てれ메틱.", false),
        ("Telemetry.", "ﾃﾚﾒﾄﾘ", false),
        ("Use テレメトリ.", "テレ메트리를 사용하세요.", false),
        ("Use テレメトリ.", "テレメトリ를 사용하세요.", true),
        ("Use Blue Vale.", "ブルーベール을 사용하세요.", true),
        ("Blue Vale.", "ブルーベール.", true),
        ("Use Blue Vale.", "ブルー를 사용하세요.", false),
        ("Use Blue Vale.", "ブルーベール과 テレ를 사용하세요.", false),
        ("Use the API.", "API・漢字를 사용하세요.", true),
    ] {
        let matched = if source.contains("Blue Vale") {
            &terms[..]
        } else {
            &[]
        };
        let (result, _) = retry::translate_excluding(
            source,
            &history,
            false,
            Experiment::Default,
            &[],
            matched,
            |_, _, pass| {
                assert_eq!(pass, TranslationPass::Standard);
                Ok(text.into())
            },
        );
        if allowed {
            assert_eq!(result.unwrap(), text);
        } else {
            assert_eq!(result.unwrap_err(), SCRIPT_REVIEW);
        }
    }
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
fn parallel_commands_keep_only_on_the_condition() {
    let history = turns(&["Print the report only if the printer is ready."]);
    for is_final in [false, true] {
        let context = |text| translation_context(text, &history, is_final, Experiment::Default);
        assert!(context("Print the list only if the printer is ready.").is_empty());
        let clarification = "By list I mean the attendance register.";
        let recent = turns(&[&history[0].english, clarification]);
        assert_eq!(
            translation_context(
                "Print the list ONLY IF the printer is ready.",
                &recent,
                is_final,
                Experiment::Default
            ),
            turns(&[clarification])
        );
        for text in [
            "Print the report only if the printer is ready.",
            "Print the list only if the manager agrees.",
            "Send the list only if the printer is ready.",
            "Print the previous list only if the printer is ready.",
            "Print the list only if the printer is ready?",
            "Print the list only if",
            "Print it only if the printer is ready.",
        ] {
            assert_eq!(context(text), history, "{text}");
        }
    }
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
        |input, context, pass| {
            assert_eq!(input, source);
            assert_eq!(context, ["Check the server."]);
            assert_eq!(pass == TranslationPass::Review, calls == 1);
            calls += 1;
            Ok(if pass == TranslationPass::Review {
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
            |input, context, pass| {
                assert_eq!(input, source);
                assert_eq!(!context.is_empty(), uses_context);
                assert_eq!(pass, TranslationPass::Standard);
                Ok("기다리세요.".into())
            },
        );
        assert_eq!(
            trace.context_omits_duration(source, &result.unwrap()),
            uses_context
        );
    }
}

#[test]
fn withheld_context_still_requires_duration_review() {
    let history = turns(&["Return the parcel to the front desk."]);
    let source = "Wait for two minutes.";
    for final_input in [false, true] {
        let mut calls = 0;
        let (result, trace) = retry::translate_excluding(
            source,
            &history,
            final_input,
            Experiment::Default,
            &[history[0].english.clone()],
            &[],
            |_, ctx, _| {
                calls += 1;
                assert!(ctx.is_empty());
                Ok("기다리세요.".into())
            },
        );
        let text = result.unwrap();
        assert_eq!(calls, 1);
        assert!(trace.context_omits_duration(source, &text));
        assert_eq!(trace.review(source, &text).is_some(), final_input);
    }
}

#[test]
fn withheld_background_is_still_checked_for_echoes() {
    let history = [ContextTurn {
        english: "Return the parcel to the front desk.".into(),
        korean: "소포를 일 층 안내 데스크에 맡겨 주세요.".into(),
    }];
    let rejected = [history[0].english.clone()];
    let source = "Lunch starts after the inspection.";
    for final_input in [false, true] {
        let mut calls = 0;
        let (result, trace) = retry::translate_excluding(
            source,
            &history,
            final_input,
            Experiment::Default,
            &rejected,
            &[],
            |_, supplied, _| {
                calls += 1;
                assert!(supplied.is_empty());
                Ok(history[0].korean.clone())
            },
        );
        assert_eq!(calls, 1);
        assert_eq!(result.unwrap_err(), CONTEXT_ECHO_REVIEW);
        assert!(trace.unresolved_echo && trace.initial_context.is_empty());
        let input = eval_replay::translation_input(source, &trace);
        assert_eq!(input["context_withheld"], true);
        assert_eq!(input["initial_context_turns"], 0);
        assert!(!input.to_string().contains("parcel"));
    }
    let (result, trace) = retry::translate_excluding(
        source,
        &history,
        true,
        Experiment::Default,
        &["Different topic.".into()],
        &[],
        |_, supplied, _| {
            assert_eq!(supplied, &rejected);
            Ok("점검 후 점심을 먹습니다.".into())
        },
    );
    assert!(result.is_ok() && trace.withheld_context.is_empty());
}

#[test]
fn currency_scaling_preserves_exact_amounts_and_units() {
    for (source, target, ok) in [
        ("1.6 billion dollars", "16억 달러", true),
        ("$3.6 billion", "36억 달러", true),
        ("£7 billion", "70억 파운드", true),
        ("4.7 billion pounds", "47억 파운드", true),
        ("4.7 billion pounds", "4.7억 파운드", false),
        ("4.7 billion pounds", "47억 달러", false),
        ("2 million pounds", "200만 파운드", true),
        ("5 pounds", "5 lb", true),
        ("2 million pounds of grain", "2 million lb의 곡물", true),
        ("2 million lbs", "200만 파운드", true),
        ("5 million pounders", "5백만 파운드", false),
        ("€2.5 million", "250만 유로", true),
        ("58 million yen", "5,800만 엔", true),
        ("7.4 billion yen", "74억 엔", true),
        ("7.4 billion JPY", "74억 엔입니다.", true),
        ("58 million yen", "580만 엔", false),
        ("7.4 billion yen", "74억 원", false),
        ("7.4 billion yen", "-74억 엔", false),
        ("58 yen", "58엔 부족합니다.", false),
        ("58 yen", "58 엔진", false),
        ("58 yen", "¥58", false),
        ("58 million yen", "5,800만엔 못 미칩니다.", false),
        ("$2 million", "2달러", false),
        ("$2 million", "2억 달러", false),
        ("£7 billion", "70억 달러", false),
        ("$2 million", "-200만 달러", false),
        ("-$2 million", "200만 달러", false),
        ("-$2 million", "-200만 달러", true),
        ("−£50", "50파운드", false),
        ("$1,000", "$1천만", false),
        ("$10 million", "$1천만", true),
        ("Only 2", "2만", true),
        ("$0.025 million", "25,000달러", true),
    ] {
        assert_eq!(
            translation_review(source, target).is_none(),
            ok,
            "{source} → {target}"
        );
    }
}

#[test]
fn clock_notation_preserves_minutes_and_meridiem() {
    for (source, target, ok) in [
        (
            "11:00 a.m. to 1:00 p.m.",
            "오전 11시부터 오후 1시까지",
            true,
        ),
        ("1:05 pm", "오후 1시 5분", true),
        ("1:05 pm", "13:05", true),
        ("12:30 pm", "오후 12시 반", true),
        ("12 am", "오전 12시", true),
        ("11:00 a.m.", "오후 11시", false),
        ("1:30 pm", "오후 1시", false),
        ("at 5 in the morning", "오전 5시에", true),
        ("at 2 in the morning", "새벽 2시에", true),
        ("at 6 in the morning", "아침 6시", true),
        ("at 6 in the morning", "저녁 6시", false),
        ("6 in the evening", "저녁 6시", true),
        ("3 in the afternoon", "오전 3시", false),
        ("12 AM", "밤 12시", true),
        ("9 PM", "밤 9시", true),
        ("3 PM", "오후 3시 45", false),
        ("1 pm", "오후 1시간", false),
        ("2 amps", "2 암페어", true),
        ("Wait 30 minutes.", "30분 기다리세요.", true),
    ] {
        assert_eq!(
            translation_review(source, target).is_none(),
            ok,
            "{source} → {target}"
        );
    }
}

#[test]
fn normalized_clocks_still_reject_near_misses() {
    for hour in 0..24 {
        for minute in [0, 1, 15, 30, 45, 59] {
            let half = if hour < 12 { "a.m." } else { "p.m." };
            let marker = if hour < 12 { "오전" } else { "오후" };
            let wrong = if hour < 12 { "오후" } else { "오전" };
            let clock = (hour + 11) % 12 + 1;
            let en = format!("{clock}:{minute:02} {half}");
            let ko = format!("{marker} {clock}시 {minute}분");
            assert_eq!(translation_review(&en, &ko), None, "{en} → {ko}");
            assert!(translation_review(&en, &ko.replace(marker, wrong)).is_some());
            assert!(
                translation_review(&en, &format!("{marker} {clock}시 {}분", (minute + 1) % 60))
                    .is_some()
            );
        }
    }
}

#[test]
fn scaled_amounts_must_retain_their_sign_currency_and_magnitude() {
    for n in 1..=100 {
        let source = format!("{}.{} billion dollars", n / 10, n % 10);
        assert_eq!(translation_review(&source, &format!("{n}억 달러")), None);
        for wrong in [
            format!("-{n}억 달러"),
            format!("{n}억 유로"),
            format!("{n}만 달러"),
        ] {
            assert!(translation_review(&source, &wrong).is_some());
        }
    }
}

#[test]
fn quantities_reject_explicit_swaps_and_allow_unmarked_abbreviations() {
    for (source, correct, incorrect) in [
        ("1 hour", "1시간", "1초"),
        ("25 minutes", "25분 동안", "25시간 동안"),
        ("10 seconds", "10초간", "10분간"),
        ("5 grams", "5그램을", "5킬로그램을"),
        ("3 kilograms", "3킬로그램씩", "3그램씩"),
        ("8 meters", "8미터로", "8킬로미터로"),
        ("14 kilometers", "14킬로미터입니다", "14미터입니다"),
    ] {
        assert_eq!(translation_review(source, correct), None);
        assert_eq!(
            translation_review(source, incorrect),
            Some(Review::UnitMismatch)
        );
    }
    assert_eq!(translation_review("4 meters", "4m"), None);
    assert_eq!(translation_review("3 to 5 seconds", "3~5초"), None);
    assert_eq!(
        translation_review("2 minutes and 3 seconds", "3초와 2분"),
        None
    );
    assert_eq!(
        translation_review("2 minutes and 3 seconds", "2초와 3분"),
        Some(Review::UnitMismatch)
    );
}

#[test]
fn copied_amount_requires_a_shared_phrase_and_an_unrelated_source() {
    let context = [ContextTurn {
        english: "The operating budget reached 4 million dollars.".into(),
        korean: "운영 예산은 400만 달러로 이번 분기 목표를 달성했습니다.".into(),
    }];
    let echo = "이번 분기 목표를 달성한 금액은 400만 달러입니다.";
    let unrelated = "Our engineering department started recruiting designers.";
    assert!(echoes_previous_translation(unrelated, echo, &context));
    for source in [
        "Our new target is four million dollars.",
        "The target remains $4000000.",
        "Please confirm the same amount.",
    ] {
        assert!(!echoes_previous_translation(source, echo, &context));
    }
    assert!(!echoes_previous_translation(
        unrelated,
        "신규 투자는 400만 달러입니다.",
        &context
    ));
    assert!(!echoes_previous_translation(
        unrelated,
        "이번 분기 목표를 달성한 금액은 500만 달러입니다.",
        &context
    ));
}

#[test]
fn implicit_prices_and_repeated_values_are_not_conflated() {
    let history = [ContextTurn {
        english: "Children get in free.".into(),
        korean: "어린이 입장료는 0원입니다.".into(),
    }];
    assert!(!echoes_previous_translation(
        "Admission is free today.",
        "오늘 입장료는 0원입니다.",
        &history
    ));
    let source = "At checkpoint 5 wait 5 minutes.";
    assert_eq!(
        translation_review(source, "5번 검문소에서 5초 기다리세요."),
        Some(Review::UnitMismatch)
    );
    assert_eq!(
        translation_review(source, "5번 검문소에서 5분 기다리세요."),
        None
    );
}

#[test]
fn mixed_fraction_prices_keep_the_scale_and_currency() {
    for (phrase, amount) in [
        ("a quarter", "12.25"),
        ("a half", "12.5"),
        ("three quarters", "12.75"),
    ] {
        let source = format!("They borrowed 12 and {phrase} million USD.");
        assert_eq!(
            measurements::normalized_price(&source),
            Some(format!("They borrowed {amount} million USD."))
        );
        assert_eq!(
            translation_review(&source, "12만 달러입니다."),
            Some(Review::NumberMismatch)
        );
    }
    assert_eq!(
        translation_review(
            "It cost 12 and a half million dollars.",
            "1,250만 달러였습니다."
        ),
        None
    );
    for source in [
        "Between 12 and a half million dollars.",
        "They sold 12 and a half million shares.",
        "The ratio is 1.2 and a half million dollars.",
        "Use 12 and a quarter million euros or 35 million euros.",
        "It was 12 dollars and a half million dollars.",
        "The range was 2-12 and a half million dollars.",
        "From 12 and a half million USD to next year.",
        "Version 3.12 and a quarter million USD.",
        "The phrase is “12 and a half million dollars”.",
    ] {
        assert!(measurements::normalized_price(source).is_none(), "{source}");
    }
}

#[test]
fn signed_prices_keep_their_sign_and_exact_magnitude() {
    for (source, expected) in [
        (
            "The value is negative 2.015 billion EUR.",
            "The value is -2,015,000,000 EUR.",
        ),
        ("Income was -0.012 million USD.", "Income was -12,000 USD."),
        ("Minus 7 thousand euros.", "-7,000 euros."),
        (
            "잔액 is −12.5 million dollars.",
            "잔액 is -12,500,000 dollars.",
        ),
    ] {
        assert_eq!(
            measurements::normalized_price(source).as_deref(),
            Some(expected)
        );
    }
    let source = "The balance was negative 2.5 million USD.";
    assert_eq!(
        translation_review(source, "잔액은 -250만 달러입니다."),
        None
    );
    assert_eq!(
        translation_review(source, "잔액은 250만 달러입니다."),
        Some(Review::NumberMismatch)
    );
    for source in [
        "Profit minus 4 million dollars.",
        "It was -5 million shares.",
        "The value is negative 2 million USD in 2030.",
        "It was -5. million dollars.",
        "It was -3.1254 thousand euros.",
        "It was -0 million USD.",
        "Between -4 million USD and zero.",
        "A-12 million USD.",
        "It was -5 million EUR-denominated bonds.",
        "It was -5 million GBP/JPY.",
    ] {
        assert!(measurements::normalized_price(source).is_none(), "{source}");
    }
}

#[test]
fn shared_currency_ranges_require_each_magnitude_and_unit() {
    let source = "The cost is between 32 and 37 billion USD.";
    for correct in [
        "320억~370억 미국 달러",
        "320억 달러에서 370억 달러",
        "320억에서 370억 달러",
    ] {
        assert_eq!(translation_review(source, correct), None, "{correct}");
    }
    for wrong in [
        "32~370억 달러",
        "320억~37억 달러",
        "320억~370억 유로",
        "320억 유로에서 370억 달러",
        "-320억~370억 달러",
        "320억~370억",
    ] {
        assert!(translation_review(source, wrong).is_some(), "{wrong}");
    }
    assert_eq!(
        translation_review("Between 7 and 8 million users", "7에서 8 사이"),
        None
    );
}

#[test]
fn compound_prices_preserve_sign_currency_and_lower_digits() {
    let source = "The cost was 431 million euros.";
    for correct in ["4억3100만 유로입니다.", "4억 3100만 유로"] {
        assert_eq!(translation_review(source, correct), None);
    }
    for wrong in [
        "4억 310만 유로",
        "4억 3100만 달러",
        "-4억 3100만 유로",
        "4억에서 3100만 유로",
        "3억 13100만 유로",
    ] {
        assert!(translation_review(source, wrong).is_some());
    }
    assert_eq!(
        translation_review("Loss was -431 million euros.", "-4억3100만 유로"),
        None
    );
}

#[test]
fn grouped_currency_ranges_keep_both_endpoints() {
    for (source, valid, invalid) in [
        (
            "Between 125 and 148 million USD",
            "1억 2,500만~1억 4,800만 달러",
            "1억 25,00만~1억 4,800만 달러",
        ),
        (
            "Between 40 and 57 million GBP",
            "4천만에서 5,700만 파운드",
            "4천만에서 5,700만 주",
        ),
        (
            "Between 90 and 109 billion EUR",
            "900억에서 1,090억 유로",
            "900억에서 109억 유로",
        ),
        (
            "Between 95 and 104 million dollars",
            "9,500만~1억 400만 달러",
            "9,500만~1억 40만 달러",
        ),
    ] {
        assert_eq!(translation_review(source, valid), None, "{valid}");
        assert!(translation_review(source, invalid).is_some(), "{invalid}");
    }
}
