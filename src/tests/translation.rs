use super::context::is_standalone_acknowledgment;
use super::validation::{
    Review, echoes_previous_translation, leaked_background, missing_duration, restores_duration,
};
use super::*;
use crate::eval_replay;

#[test]
fn software_terms_require_an_infrastructure_context() {
    for text in [
        "차량 점검 시간을 서버에 등록했습니다.",
        "개발 서버의 운영 환경은 리눅스입니다.",
        "서버에 차량 상태 검사 내역을 올리세요.",
        "차량 점검 시간과 서버 점검 시간을 비교했어요.",
        "운영 환경 설문지를 직원들에게 배포했어요.",
        "배포는 마쳤고 매장 운영 환경도 바꿨어요.",
        "차량 상태 검사를 통과하는 서버입니다.",
    ] {
        assert_eq!(with_english_input(text, str::to_owned), text);
    }
    for (text, expected) in [
        (
            "서버 점검 시간에 배포했어요.",
            "서버 maintenance window에 배포했어요.",
        ),
        (
            "운영 환경의 API 상태 검사입니다.",
            "production environment의 API health check입니다.",
        ),
        (
            "의사가 환자 상태 검사를 서버에 기록했어요.",
            "의사가 환자 상태 검사를 서버에 기록했어요.",
        ),
        ("서버의 “운영 환경” 버튼", "서버의 “운영 환경” 버튼"),
        ("점검 시간을 알려 주세요.", "점검 시간을 알려 주세요."),
        ("서버 점검 시간표", "서버 점검 시간표"),
        (
            "운영 환경에 바로 배포하세요.",
            "production environment에 바로 배포하세요.",
        ),
        (
            "운영 환경에서 웹 서버를 재시작합니다.",
            "production environment에서 웹 서버를 재시작합니다.",
        ),
    ] {
        assert_eq!(with_english_input(text, str::to_owned), expected);
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MeetingCase {
    text: String,
    #[serde(default)]
    context: Vec<ContextTurn>,
    expect: String,
    reject: Option<String>,
}

fn meeting_cases() -> Vec<MeetingCase> {
    serde_json::from_str(include_str!("../../tests/fixtures/meeting.json")).unwrap()
}

fn english_meeting_cases() -> Vec<MeetingCase> {
    serde_json::from_str(include_str!("../../tests/fixtures/meeting-en.json")).unwrap()
}

#[test]
fn synthetic_meeting_checks_have_distinct_sources_and_valid_patterns() {
    let mut seen = std::collections::HashSet::new();
    for case in meeting_cases().into_iter().chain(english_meeting_cases()) {
        assert!(!case.text.trim().is_empty() && seen.insert(case.text));
        assert!(
            case.context
                .iter()
                .all(|turn| !turn.english.is_empty() && !turn.korean.is_empty())
        );
        for rule in std::iter::once(case.expect).chain(case.reject) {
            assert!(!regex::Regex::new(&rule).unwrap().is_match(""));
        }
    }
    assert!(!seen.is_empty());
}

// Check specific semantics, not a single reference string. The positive
// and negative patterns can both matter, e.g. mute vs unmute.
#[test]
#[ignore = "requires installed profile, CUETHREAD_TEST_EXECUTABLE and CUETHREAD_TEST_GGUF (1.8B Q8)"]
fn installed_meeting_semantics() {
    check_installed_meeting(meeting_cases(), false);
}

#[test]
#[ignore = "requires installed profile, CUETHREAD_TEST_EXECUTABLE and CUETHREAD_TEST_GGUF (1.8B Q8)"]
fn installed_english_meeting_semantics() {
    check_installed_meeting(english_meeting_cases(), true);
}

fn check_installed_meeting(cases: Vec<MeetingCase>, english_target: bool) {
    let file = std::env::var_os("CUETHREAD_TEST_GGUF").unwrap();
    let mut models = Models::new()
        .with_translation_evaluation_model(Some(file.as_ref()), crate::models::Translator::Hy)
        .unwrap();
    let mut failed = Vec::new();
    for case in cases {
        let (result, checks) =
            translate_for_target(&mut models, &case.text, &case.context, true, english_target);
        let text = result.expect("installed translator");
        let matches = |pattern: &str| regex::Regex::new(pattern).unwrap().is_match(&text);
        if checks.review(&case.text, &text).is_some()
            || !matches(&case.expect)
            || case.reject.as_deref().is_some_and(matches)
        {
            failed.push((case.text, text));
        }
    }
    assert!(
        failed.is_empty(),
        "Review these synthetic translations: {failed:?}"
    );
}

#[test]
fn english_passthrough_cannot_pass_the_korean_readiness_test() {
    for final_input in [false, true] {
        let (result, _) =
            translate_checked_with(SAMPLE, &[], final_input, Experiment::Default, |_, _, _| {
                Ok(SAMPLE.into())
            });
        let error = result.unwrap_err();
        assert_eq!(error, INVALID_KOREAN);
        assert!(is_caption_review(&error));
    }
    assert!(korean(Ok("진정한 사랑을 발견했습니다.".into())).is_ok());
}

#[test]
fn an_article_can_be_dropped_only_for_an_exact_unregistered_initialism() {
    for final_input in [false, true] {
        let translate = |source, text: &str, terms: &[(String, String)]| {
            retry::translate_excluding(
                source,
                &[],
                final_input,
                Experiment::Default,
                &[],
                terms,
                |_, _, _| Ok(text.into()),
            )
            .0
        };
        assert_eq!(translate("The API.", "API.", &[]).unwrap(), "API.");
        assert_eq!(translate("the QXRT", "QXRT", &[]).unwrap(), "QXRT");
        assert_eq!(translate("The BANK.", "은행.", &[]).unwrap(), "은행.");
        assert!(translate("The API.", "API.", &[("API".into(), "인터페이스".into())]).is_err());
        for (source, text) in [
            ("The API.", "The API."),
            ("The API.", "APK."),
            ("The API.", "api."),
            ("The API?", "API."),
            ("The book.", "book."),
            ("The API is down.", "API."),
            ("Use API.", "API."),
        ] {
            assert!(translate(source, text, &[]).is_err(), "{source}: {text}");
        }
    }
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
fn short_foreign_outputs_have_the_same_retry_budget_as_long_sentences() {
    for verify in [false, true] {
        let mut passes = Vec::new();
        let (result, trace) =
            translate_checked_with("Me.", &[], verify, Experiment::Default, |_, _, pass| {
                passes.push(pass);
                Ok(if pass == TranslationPass::Script {
                    "나야."
                } else {
                    "我啊. ."
                }
                .into())
            });
        assert!(trace.script_detected);
        if verify {
            assert_eq!(passes, [TranslationPass::Standard, TranslationPass::Script]);
            assert_eq!(result.unwrap(), "나야.");
        } else {
            assert_eq!(passes, [TranslationPass::Standard]);
            assert_eq!(result.unwrap_err(), INVALID_KOREAN);
        }
    }
    let (result, _) = translate_checked_with("Me.", &[], true, Experiment::Default, |_, _, _| {
        Ok("我".into())
    });
    assert_eq!(result.unwrap_err(), INVALID_KOREAN);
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
        "Sure.",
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
        "Sure?",
        "Not sure.",
        "Sure, I can.",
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

#[test]
fn two_prior_turns_or_a_copied_paragraph_get_one_source_only_retry() {
    let history = [
        ContextTurn {
            english: "Lunch has been moved to the roof.".into(),
            korean: "점심 식사 장소가 옥상으로 바뀌었습니다.".into(),
        },
        ContextTurn {
            english: "The client expects a delivery on Thursday.".into(),
            korean: "고객은 목요일까지 물건이 도착할 것으로 예상합니다.".into(),
        },
    ];
    for (source, leaked, correction) in [
        (
            "And now?",
            "점심 식사 장소, 고객은 목요일까지 물건이 도착할까요?",
            "이제는요?",
        ),
        (
            "Could you check the updated train timetable when you get to the station?",
            "점심 식사 장소가 옥상으로\n고객은 목요일까지 물건이",
            "역에 도착하면 바뀐 열차 시간표를 확인해 주시겠어요?",
        ),
        (
            "But is that correct?",
            "맞나요?\n고객은 목요일까지 물건이 도착할 것으로 예상합니다.",
            "그런데 그게 맞나요?",
        ),
    ] {
        let mut calls = 0;
        let (result, trace) = translate_checked_with(
            source,
            &history,
            true,
            Experiment::Default,
            |_, supplied, _| {
                calls += 1;
                if calls == 1 {
                    assert_eq!(supplied.len(), 2);
                    Ok(leaked.into())
                } else {
                    assert!(supplied.is_empty());
                    Ok(correction.into())
                }
            },
        );
        assert_eq!(calls, 2, "{source}");
        assert_eq!(result.unwrap(), correction);
        assert!(trace.echo_detected && trace.no_context_correction_used);
    }
}

#[test]
fn ordinary_endings_shared_words_and_deliberate_repetition_are_not_leaks() {
    let history = [
        ContextTurn {
            english: "We verified the address.".into(),
            korean: "주소를 확인했습니다.".into(),
        },
        ContextTurn {
            english: "Please sign by Monday.".into(),
            korean: "월요일까지 서명 부탁드립니다.".into(),
        },
    ];
    for (source, text) in [
        (
            "I checked the map. Please return the forms.",
            "지도를 확인했습니다.\n서류 반납 부탁드립니다.",
        ),
        ("Both?", "지도를 확인했습니다. 서류 반납 부탁드립니다."),
        (
            "Both?",
            "월요일까지 서명 부탁드립니다. 주소를 확인했습니다.",
        ),
        ("Both?", "주소를 확인했습니다. 부탁드립니다."),
        (
            "We verified the address! Please sign by Monday.",
            "주소를 확인했습니다.\n월요일까지 서명 부탁드립니다.",
        ),
    ] {
        assert!(
            !leaked_background(source, text, &history),
            "{source} → {text}"
        );
    }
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
        for reply in ["Thanks.", "Good. Thank you.", "Okay.", "Sure."] {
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
    history.push(1000, "Old.", None, None);
    history.push(9000, "Recent.", None, None);
    assert_eq!(history.recent(16000).len(), 2);
    assert_eq!(history.recent(16001), turns(&["Recent."]));
}

#[test]
fn replay_uses_only_verified_translations_as_echo_references() {
    let mut history = eval_replay::TranslationHistory::default();
    history.push(
        1000,
        "The limit is 50.",
        Some("한도는 15입니다.".into()),
        Some("number mismatch"),
    );
    history.push(2000, "Please wait.", Some("기다려 주세요.".into()), None);
    let context = history.recent(3000);
    assert_eq!(context[0].english, "The limit is 50.");
    assert!(context[0].korean.is_empty());
    assert_eq!(context[1].korean, "기다려 주세요.");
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
        "Check the 2026 budget.",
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
fn unambiguous_numbers_and_amounts_preserve_digits_without_a_model_call() {
    for (source, expected) in [
        ("2026", "2026"),
        ("0016.", "0016"),
        ("Sixteen point nine.", "16.9"),
        ("One hundred fifty million won.", "150,000,000원"),
        ("One hundred fifty million yen.", "150,000,000엔"),
        (
            "Three million two hundred sixty-seven thousand five hundred twenty-one.",
            "3,267,521",
        ),
    ] {
        let (result, trace) =
            translate_checked_with(source, &[], true, Experiment::Default, |_, _, _| {
                panic!("unexpected model call: {source}")
            });
        assert_eq!(result.unwrap(), expected);
        assert_eq!(trace.review(source, expected), None);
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
fn spoken_days_include_native_korean_forms_and_protect_the_unit() {
    for (source, correct, wrong) in [
        (
            "Keep backups for two days.",
            "백업을 이틀간 보관하세요.",
            "백업을 2주간 보관하세요.",
        ),
        (
            "Keep the recordings for three days.",
            "녹화본은 사흘간 보관하세요.",
            "녹화본은 3년간 보관하세요.",
        ),
        ("For four days.", "나흘 동안.", "4시간 동안."),
        ("For ten days.", "열흘 동안.", "10개월 동안."),
        ("For twelve days.", "열이틀 동안.", "12주 동안."),
        ("For fifteen days.", "보름 동안.", "15분 동안."),
        ("For three weeks.", "3주 동안.", "3일 동안."),
    ] {
        assert_eq!(missing_duration(source, correct), None, "{correct}");
        assert_eq!(translation_review(source, correct), None);
        assert_eq!(
            translation_review(source, wrong),
            Some(Review::UnitMismatch),
            "{wrong}"
        );
    }
    assert!(missing_duration("Two days.", "열이틀입니다.").is_some());
    assert!(missing_duration("Two days.", "열 이틀입니다.").is_some());
    assert_eq!(missing_duration("Twenty two days.", "22일"), None);
    assert_eq!(translation_review("Two days.", "48시간."), None);
    let mut passes = vec![];
    let (result, trace) = translate_checked_with(
        "Keep the recordings for three days.",
        &[],
        true,
        Experiment::Default,
        |_, _, pass| {
            passes.push(pass);
            Ok(if passes.len() == 1 {
                "녹화본을 3년간 보관하세요."
            } else {
                "녹화본을 사흘간 보관하세요."
            }
            .into())
        },
    );
    assert_eq!(passes, [TranslationPass::Standard, TranslationPass::Review]);
    assert_eq!(trace.retry_reason, Some(Review::UnitMismatch));
    assert_eq!(result.unwrap(), "녹화본을 사흘간 보관하세요.");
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
fn prompt_headings_without_history_get_one_distinct_final_pass_only() {
    let source = "Try sharing just the tab with the video in it.";
    let leaked = concat!(
        "목록에 있는 용어가 원본에 나타나면 해당 번역을 사용하십시오:\n",
        "tab = 브라우저 탭\n[원본 텍스트]\n그 안에 비디오만을 탭으로 공유해 보세요."
    );
    let clean = "동영상이 있는 브라우저 탭만 공유해 보세요.";
    for final_input in [false, true] {
        let mut passes = Vec::new();
        let (result, trace) = retry::translate_excluding(
            source,
            &[],
            final_input,
            Experiment::Default,
            &[],
            &[("tab".into(), "브라우저 탭".into())],
            |_, context, pass| {
                assert!(context.is_empty());
                passes.push(pass);
                Ok(if passes.len() == 1 { leaked } else { clean }.into())
            },
        );
        assert!(trace.echo_detected);
        assert_eq!(trace.no_context_retry_attempted, final_input);
        assert_eq!(trace.no_context_correction_used, final_input);
        assert_eq!(trace.unresolved_echo, !final_input);
        if final_input {
            assert_eq!(passes, [TranslationPass::Standard, TranslationPass::Review]);
            assert_eq!(trace.retry_reason, Some(Review::ContextEcho));
            assert_eq!(result.unwrap(), clean);
        } else {
            assert_eq!(passes, [TranslationPass::Standard]);
            assert_eq!(trace.retry_reason, None);
            assert_eq!(result.unwrap_err(), CONTEXT_ECHO_REVIEW);
        }
    }
}

#[test]
fn failed_heading_correction_never_falls_back_to_the_prompt() {
    for correction in [
        "[Source Text]",
        "  [원본 텍스트]\n5분 기다리세요.",
        "10분 기다리세요.",
    ] {
        let mut passes = Vec::new();
        let (result, trace) = translate_checked_with(
            "Wait 5 minutes.",
            &[],
            true,
            Experiment::Default,
            |_, _, pass| {
                passes.push(pass);
                Ok(if passes.len() == 1 {
                    "[Source Text]"
                } else {
                    correction
                }
                .into())
            },
        );
        assert_eq!(passes, [TranslationPass::Standard, TranslationPass::Review]);
        assert_eq!(result.unwrap_err(), CONTEXT_ECHO_REVIEW);
        assert!(trace.unresolved_echo && !trace.no_context_correction_used);
    }
}

#[test]
fn quoted_heading_and_ordinary_speech_are_preserved_without_history() {
    for (source, text) in [
        (
            "Read the '[Source Text]' label.",
            "[원본 텍스트] 라벨을 읽으세요.",
        ),
        ("Say '[원본 텍스트]'.", "[원본 텍스트]"),
        ("‘원문’을 읽어 주세요.", "[원문]을 읽어 주세요."),
        ("Use the original text.", "원본 텍스트를 사용하세요."),
        ("Open the tab.", "[브라우저 탭]을 여세요."),
    ] {
        assert!(!echoes_previous_translation(source, text, &[]), "{source}");
    }
    assert!(echoes_previous_translation(
        "Read the background information.",
        "[원본 텍스트]\n배경 정보를 읽으세요.",
        &[]
    ));
    for source in ["Check the resource text.", "Read this original textbook."] {
        assert!(echoes_previous_translation(
            source,
            "[Source Text]\n확인해 주세요.",
            &[]
        ));
    }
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
            "숫자의 값과 부호, 순서를 원문과 비교해 주세요.",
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
fn prohibitions_are_not_satisfied_by_the_last_syllable_of_a_noun() {
    for (source, target) in [
        ("Please do not restart.", "다시 시작하세요."),
        ("Please, don’t share the key.", "키를 공유하세요."),
        ("Do not share the security key.", "보안 키를 공개하세요."),
        ("Don't take the coastal road.", "해안 도로로 가세요."),
        ("Never discuss the proposal.", "방안 내용을 논의하세요."),
        ("Do not restart.", "하지만 다시 시작하세요."),
    ] {
        assert_eq!(
            translation_review(source, target),
            Some(Review::MissingNegation),
            "{source} → {target}"
        );
    }
}

#[test]
fn prohibition_review_respects_korean_forms_and_ambiguous_english() {
    for target in [
        "보안 키를 공유하지 마세요.",
        "공유하지마십시오.",
        "공유하지 말아 주세요.",
        "공유하지말고 보관하세요.",
        "공유하지 맙시다.",
        "공유하지 않도록 해 주세요.",
        "공유하지않습니다.",
        "공유하면 안 됩니다.",
        "공유해선 안돼요.",
        "안 보이게 해 주세요.",
        "보안 키 공유 금지.",
        "보안 키 공유는 불가합니다.",
        "공유를 삼가 주세요.",
        "공유를 자제해 주세요.",
        "공유를 피하세요.",
        "공유를 피해 주세요.",
        "공유할 수 없습니다.",
    ] {
        assert_eq!(
            translation_review("Do not share the key.", target),
            None,
            "{target}"
        );
    }
    for (source, target) in [
        (
            "If it fails, please do not restart.",
            "실패하면 그대로 두세요.",
        ),
        (
            "Please do not restart unless asked.",
            "요청한 경우에만 다시 시작하세요.",
        ),
        ("Please don't forget to save.", "꼭 저장하세요."),
        ("Do not fail to save.", "반드시 저장하세요."),
        ("Please do not hesitate to ask.", "편하게 질문하세요."),
        (
            "Please do not go without a badge.",
            "출입증을 꼭 지참하세요.",
        ),
        ("Please do not not call.", "꼭 전화하세요."),
        ("Don't you remember?", "기억하시나요?"),
        ("Never mind.", "괜찮아요."),
        (
            "She said ‘please do not restart’.",
            "그녀는 그대로 두라고 했어요.",
        ),
    ] {
        assert_eq!(translation_review(source, target), None, "{source}");
    }
}

#[test]
fn a_prohibition_cannot_be_relaxed_to_an_optional_action() {
    for target in [
        "보안 키를 공유하지 않으셔도 됩니다.",
        "공유하지 않아도 돼요.",
        "공유하지않아도 괜찮습니다.",
        "공유를 안 해도 됩니다.",
        "안 하셔도 돼요.",
        "보안 키 공유는 금지되지 않습니다.",
        "그 키는 공유 금지가 아닙니다.",
        "공유가 금지된 건 아니에요.",
        "공유가 금지되어 있지 않습니다.",
        "키 공유를 금지할 수 없습니다.",
        "키 공유는 불가능하지 않습니다.",
        "키 공유가 불가피합니다.",
    ] {
        assert_eq!(
            translation_review("Please don't share the security key.", target),
            Some(Review::MissingNegation),
            "{target}"
        );
    }
    for (source, target) in [
        (
            "We don't have to finish this today.",
            "오늘 끝내지 않아도 됩니다.",
        ),
        ("Don't have to share it.", "공유할 필요는 없습니다."),
        ("Do not need to pay.", "결제할 필요가 없어요."),
        ("Don't skip the test.", "테스트를 건너뛰면 안 됩니다."),
        ("Do not share the key.", "공유하지 않으셔야 합니다."),
        (
            "Do not share the key. Sharing the link is allowed.",
            "보안 키는 공유 금지입니다. 링크 공유는 금지되지 않습니다.",
        ),
        (
            "Do not share the key. You can skip registration.",
            "키를 공유하지 마세요. 등록은 안 해도 됩니다.",
        ),
    ] {
        assert_eq!(
            translation_review(source, target),
            None,
            "{source} → {target}"
        );
    }
}

#[test]
fn a_single_numeric_identifier_cannot_be_lost_or_gain_an_alternative() {
    for (source, target) in [
        ("The code is 123.", "코드는 123 또는 456입니다."),
        (
            "Your verification code is 0078.",
            "인증 코드는 0078 혹은 0079예요.",
        ),
        ("PIN: 1200", "비밀번호는 3456, 1200입니다."),
        ("The ticket number is 775.", "티켓 번호는 775와 776입니다."),
        ("The code is 0078.", "코드는 78입니다."),
        ("Your PIN is 0123.", "비밀번호를 확인하세요."),
        ("The ID is 123.", "ID는 1234입니다."),
        ("The code is 120.", "코드를 120초 이내에 입력하세요."),
        ("The code is 120.", "코드는 456입니다. 120초간 유효합니다."),
    ] {
        assert_eq!(
            translation_review(source, target),
            Some(Review::NumberMismatch),
            "{source} → {target}"
        );
    }
    for (source, target) in [
        ("Your PIN is 0123.", "비밀번호는 0123입니다."),
        ("The code is 123.", "코드는 123, 다시 한 번 123입니다."),
        ("The code is 123.", "3자리 인증 코드는 123입니다."),
        ("The code is 123.", "코드는 123입니다. 120초간 유효합니다."),
        ("The code is 120.", "코드는 120입니다. 120초간 유효합니다."),
        ("The code is 123.", "코드는 123, 120초간 유효합니다."),
        ("The code is 123.", "코드는 123, 120 秒 이내에 입력하세요."),
        ("The code is 123.", "코드는 123입니다. 오후 1시까지입니다."),
        ("The code is 123.", "코드는 123입니다. v2.0 빌드입니다."),
        ("The code is 123 or 456.", "코드는 123 또는 456입니다."),
        ("The code is １２３.", "코드는 １２３입니다."),
        ("验证码是一二三。", "인증 코드는 123입니다."),
        ("Version 1.2.3.", "버전은 1.2.3입니다."),
        ("Wait 120 seconds.", "120초(2분) 기다리세요."),
        ("The price is 2 million dollars.", "200만 달러입니다."),
        ("Ms. Mead.", "미드 씨."),
        ("Ms Chen measured 5 ms.", "첸 씨는 5밀리초를 측정했습니다."),
        (
            "The budget is 39.5 billion rand.",
            "예산은 395억 랜드입니다.",
        ),
    ] {
        assert_eq!(
            translation_review(source, target),
            None,
            "{source} → {target}"
        );
    }
}

#[test]
fn final_review_asks_for_one_correction_of_a_factual_mismatch() {
    for (source, wrong, corrected, reason) in [
        (
            "Please do not share the key.",
            "보안 키를 공유하세요.",
            "보안 키를 공유하지 마세요.",
            Review::MissingNegation,
        ),
        (
            "The code is 123.",
            "코드는 123 또는 456입니다.",
            "코드는 123입니다.",
            Review::NumberMismatch,
        ),
        (
            "Please don't share the security key.",
            "보안 키를 공유하지 않으셔도 됩니다.",
            "보안 키는 공유하지 마세요.",
            Review::MissingNegation,
        ),
        (
            "Temperatures fell from 5 to minus 12 degrees Celsius.",
            "기온은 섭씨 5도에서 12도로 떨어졌습니다.",
            "기온은 섭씨 5도에서 영하 12도로 떨어졌습니다.",
            Review::NumberMismatch,
        ),
        (
            "The delay went from 700 milliseconds to 230 milliseconds.",
            "지연 시간이 230밀리초에서 700밀리초로 바뀌었습니다.",
            "지연 시간이 700밀리초에서 230밀리초로 줄었습니다.",
            Review::NumberMismatch,
        ),
        (
            "Wait 10 seconds, then record for 10 seconds.",
            "10초 기다리세요.",
            "10초 기다린 다음 10초 동안 녹음하세요.",
            Review::NumberMismatch,
        ),
    ] {
        for experiment in [
            Experiment::Default,
            Experiment::SelectiveContext,
            Experiment::SemanticFidelity,
            Experiment::SourceOnly,
            Experiment::ContextBaseline,
            Experiment::RecentTwo,
        ] {
            let mut passes = Vec::new();
            let (result, trace) =
                translate_checked_with(source, &[], true, experiment, |input, _, pass| {
                    assert_eq!(input, source);
                    passes.push(pass);
                    Ok(if pass == TranslationPass::Standard {
                        wrong
                    } else {
                        corrected
                    }
                    .into())
                });
            assert_eq!(passes, [TranslationPass::Standard, TranslationPass::Review]);
            assert_eq!(trace.retry_reason, Some(reason));
            assert_eq!(result.unwrap(), corrected);
            assert_eq!(trace.review(source, corrected), None);
        }
    }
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
fn heading_leak_takes_priority_over_missing_duration_with_withheld_history() {
    let history = turns(&["Return the parcel to the front desk."]);
    let mut passes = Vec::new();
    let (result, trace) = retry::translate_excluding(
        "Wait for two minutes.",
        &history,
        true,
        Experiment::Default,
        &[history[0].english.clone()],
        &[],
        |_, context, pass| {
            assert!(context.is_empty());
            passes.push(pass);
            Ok("[원본 텍스트]\n기다리세요.".into())
        },
    );
    assert_eq!(passes, [TranslationPass::Standard, TranslationPass::Review]);
    assert_eq!(result.unwrap_err(), CONTEXT_ECHO_REVIEW);
    assert!(trace.unresolved_echo && trace.unresolved_duration);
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
fn currency_scaling_combines_groups_without_losing_signs_or_other_numbers() {
    for invalid in [
        "The total was 2 billion point five million won.",
        "The total was 2 million 3 billion won.",
        "The total was 2 billion -3 million won.",
        "The total was 2 billion 3 million won the vote.",
        "The total was 2 billion to 3 million won.",
    ] {
        assert_eq!(amount::compound_price(invalid), None, "{invalid}");
    }
    assert_eq!(
        translation_review(
            "The cost was 2 million 350 thousand yen.",
            "비용은 235만 엔이었습니다."
        ),
        None
    );
    assert_eq!(
        translation_review(
            "The cost was 2 million 350 thousand dollars.",
            "비용은 235만 달러였습니다."
        ),
        None
    );
    assert!(measurements::spoken_price_in_term(
        "The cost was two million three thousand won.",
        &[("two million".into(), "이백만".into())]
    ));

    let source = "Revenue rose to 2 billion 470 million won.";
    let target = "수익은 24억 7000만 원으로 증가했습니다.";
    for phrase in [
        "2 billion 470 million",
        "two billion 470 million",
        "2 billion four hundred seventy million",
        "two billion four hundred and seventy million",
    ] {
        let text = format!("Revenue rose to {phrase} won.");
        assert_eq!(translation_review(&text, target), None, "{text}");
    }
    assert_eq!(
        translation_review(source, "수익은 24억 7000만 달러로 증가했습니다."),
        Some(Review::UnitMismatch)
    );
    for wrong in [
        "24억 700만 원",
        "24억 7001만 원",
        "-24억 7000만 원",
        "470만 원",
    ] {
        assert_eq!(
            translation_review(source, wrong),
            Some(Review::NumberMismatch),
            "{wrong}"
        );
    }
    for (sign, expected) in [("negative ", "-"), ("-", "-"), ("−", "-"), ("+", "+")] {
        let text = format!("The balance was {sign}2 billion 470 million won.");
        assert_eq!(
            translation_review(&text, &format!("{expected}24억 7000만 원")),
            None
        );
        assert_eq!(
            translation_review(&text, target),
            Some(Review::NumberMismatch)
        );
    }
    let dated = "In 2024 revenue rose to 2 billion 470 million won.";
    assert_eq!(translation_review(dated, &format!("2024년 {target}")), None);
    assert_eq!(
        translation_review(dated, &format!("2023년 {target}")),
        Some(Review::NumberMismatch)
    );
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
            "Fire rescue crews eventually doused the fire by 11.35 p.m.",
            "소방대는 결국 오후 11시 35분에 화재를 진압했습니다.",
            true,
        ),
        ("11.35 p.m.", "자정 11시 35분", false),
        ("11.35", "오후 11시 35분", false),
        ("11.350 PM", "오후 11시 35분", false),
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
            let ko = format!("{marker} {clock}시 {minute}분");
            for separator in [':', '.'] {
                let en = format!("{clock}{separator}{minute:02} {half}");
                assert_eq!(translation_review(&en, &ko), None, "{en} → {ko}");
                assert!(translation_review(&en, &ko.replace(marker, wrong)).is_some());
                assert!(
                    translation_review(&en, &format!("{marker} {clock}시 {}분", (minute + 1) % 60))
                        .is_some()
                );
            }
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
fn a_correct_negative_reading_must_not_be_retried_as_positive() {
    let source = "Temperatures fell from 5 to minus 12 degrees Celsius.";
    let correct = "기온은 섭씨 5도에서 -12도로 떨어졌습니다.";
    let (result, diagnostics) =
        translate_checked_with(source, &[], true, Experiment::Default, |_, _, pass| {
            Ok(if pass == TranslationPass::Standard {
                correct
            } else {
                "기온은 섭씨 5도에서 12도로 떨어졌습니다."
            }
            .into())
        });
    assert_eq!(result.unwrap(), correct);
    assert_eq!(diagnostics.retry_reason, None);
    assert_eq!(diagnostics.review(source, correct), None);
}

#[test]
fn spoken_signs_are_unary_and_keep_their_units() {
    for (source, right, wrong) in [
        ("Minus 12 degrees.", "영하 12도입니다.", "영상 12도입니다."),
        ("It is negative 2.5.", "마이너스 2.5입니다.", "2.5입니다."),
        ("The temperature is -10.", "영하10도입니다.", "10도입니다."),
        (
            "We have a reading of negative 20 volts.",
            "측정값은 음수 20볼트입니다.",
            "측정값은 양수 20볼트입니다.",
        ),
        (
            "From minus 7 to 3 degrees.",
            "영하 7도에서 3도까지.",
            "7도에서 3도까지.",
        ),
        (
            "At minus 20 percent.",
            "마이너스 20퍼센트입니다.",
            "20퍼센트입니다.",
        ),
        ("It was 5 degrees.", "영상 5도입니다.", "영하 5도입니다."),
        (
            "The balance was minus $5.",
            "잔액은 -5달러였습니다.",
            "잔액은 5달러였습니다.",
        ),
        (
            "At negative € 2.50.",
            "마이너스 2.50유로에서.",
            "2.50유로에서.",
        ),
        ("Minus ₩50,000.", "마이너스 5만 원입니다.", "5만 원입니다."),
        ("Negative £30.", "마이너스 30파운드.", "30파운드."),
    ] {
        assert_eq!(
            translation_review(source, right),
            None,
            "{source} → {right}"
        );
        assert_eq!(
            translation_review(source, wrong),
            Some(Review::NumberMismatch),
            "{source} → {wrong}"
        );
    }
    for (source, target) in [
        ("20 minus 5 is 15.", "20에서 5를 빼면 15입니다."),
        ("$20 minus $5.", "20달러에서 5달러를 뺍니다."),
        ("Profit minus $4.", "수익에서 4달러를 뺍니다."),
        ("We need 5 bottles of water.", "음용수 5병이 필요합니다."),
        ("20 minus 5 is 15.", "20 마이너스 5는 15입니다."),
        (
            "20 dollars minus 5 dollars.",
            "20달러 마이너스 5달러입니다.",
        ),
        ("From 5 to minus 2 degrees.", "5도에서 마이너스 2도로."),
        (
            "Profit minus 4 million dollars.",
            "수익에서 400만 달러를 뺍니다.",
        ),
        ("Ten minus 4.", "십에서 4를 뺍니다."),
        (
            "The test was negative 3 weeks ago.",
            "검사 결과는 3주 전에 음성이었습니다.",
        ),
        (
            "We tested negative 3 days ago.",
            "3일 전에 음성 판정을 받았습니다.",
        ),
    ] {
        assert_eq!(
            translation_review(source, target),
            None,
            "{source} → {target}"
        );
    }
}

#[test]
fn calendar_durations_cannot_switch_explicit_units() {
    for (source, correct, wrong) in [
        (
            "Keep the backups for 2 days.",
            "백업을 2일간 보관하세요.",
            "백업을 2년간 보관하세요.",
        ),
        (
            "The trial lasts 3 weeks.",
            "체험 기간은 3주입니다.",
            "체험 기간은 3개월입니다.",
        ),
        (
            "Try it for 1 month.",
            "1개월 동안 사용해 보세요.",
            "1주일 동안 사용해 보세요.",
        ),
        ("It takes 6 months.", "6달이 걸립니다.", "6일이 걸립니다."),
        (
            "Wait for 2 years.",
            "2년간 기다리세요.",
            "2시간 기다리세요.",
        ),
    ] {
        assert_eq!(translation_review(source, correct), None, "{source}");
        assert_eq!(
            translation_review(source, wrong),
            Some(Review::UnitMismatch),
            "{wrong}"
        );
    }
    for (source, target) in [
        ("We signed in 2025.", "2025년에 서명했습니다."),
        ("The bill is 2 dollars.", "청구액은 2달러입니다."),
        ("The trial lasts 3 weeks.", "체험 기간은 3주일입니다."),
        ("Save it for 2 days.", "2일 동안 보관하세요."),
    ] {
        assert_eq!(translation_review(source, target), None, "{source}");
    }
}

#[test]
fn only_explicit_changes_bind_the_order_of_both_endpoints() {
    for (source, target) in [
        (
            "The delay changed from 700 ms to 230 ms.",
            "지연이 230ms에서 700ms로 바뀌었습니다.",
        ),
        ("From 2 hours to 3 hours.", "3시간에서 2시간으로."),
        ("From 5 to minus 12 degrees.", "영하 12도에서 5도로."),
    ] {
        assert_eq!(
            translation_review(source, target),
            Some(Review::NumberMismatch),
            "{source} → {target}"
        );
    }
    for (source, target) in [
        (
            "From 700 ms to 230 ms.",
            "230밀리초로 줄었습니다. 원래는 700밀리초였습니다.",
        ),
        (
            "From 700 ms to 230 ms.",
            "230밀리초로, 기존 700밀리초에서 줄었습니다.",
        ),
        (
            "230 ms instead of 700 ms.",
            "700밀리초에서 230밀리초로 줄었습니다.",
        ),
        ("Between 3 and 5 seconds.", "5초와 3초 사이입니다."),
        (
            "From 700 ms to 230 ms.",
            "700밀리초에서 230밀리초로 줄었습니다.",
        ),
    ] {
        assert_eq!(
            translation_review(source, target),
            None,
            "{source} → {target}"
        );
    }
}

#[test]
fn repeated_durations_can_be_shared_but_separate_steps_still_need_a_duration() {
    let source = "Wait 10 seconds, then record for 10 seconds.";
    assert_eq!(
        translation_review(source, "10초 기다렸다가 20초 녹음하세요."),
        Some(Review::NumberMismatch)
    );
    assert_eq!(
        translation_review(
            "Analyze for 5 minutes, then discuss for 5 minutes.",
            "5분간 분석하세요."
        ),
        Some(Review::NumberMismatch)
    );
    assert_eq!(
        translation_review(source, "10초 기다리세요."),
        Some(Review::NumberMismatch)
    );
    for (english, target) in [
        (source, "10초 기다렸다가 10초 녹음하세요."),
        (source, "대기와 녹음을 각각 10초씩 하세요."),
        (source, "10초씩 기다리고 녹음하면 총 20초입니다."),
        (source, "10초 기다렸다가 같은 시간 동안 녹음하세요."),
        (source, "10초 기다린 뒤 십 초 녹음하세요."),
        (
            "The first run took 10 seconds and the second took 10 seconds.",
            "두 번 다 10초 걸렸습니다.",
        ),
        ("I said 10 seconds, 10 seconds!", "10초라고 했어요!"),
        ("The code is 555, I repeat, 555.", "코드는 555입니다."),
    ] {
        assert_eq!(
            translation_review(english, target),
            None,
            "{english} → {target}"
        );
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
fn paraphrased_background_needs_both_the_number_and_phrase_in_one_paragraph() {
    let previous = [ContextTurn {
        english: "Can we see a preview of release one hundred and thirty-one?".into(),
        korean: "131번 릴리스에 대한 미리 보기를 보여 주시겠어요?".into(),
    }];
    let source = "I wanted to mention that I started drafting the schedule.";
    let echo = "네, 좋아요.\n131번 발매작에 대한 미리 보기를 보여주고 싶었던 건데요?";
    assert!(echoes_previous_translation(source, echo, &previous));
    for spoken in [
        "Please show the preview of release 131 again.",
        "Can I see the preview of release one hundred and thirty-one?",
    ] {
        assert!(!echoes_previous_translation(spoken, echo, &previous));
    }
    for translation in [
        "네, 좋아요.\n1131번 발매작에 대한 미리 보기를 진행하겠습니다.",
        "131번입니다.\n발매작에 대한 미리 보기를 진행하겠습니다.",
        "네, 좋아요.\n131번 작업에 들어가겠습니다.",
        "131번 발매작에 대한 미리 보기를 보여주고 싶었던 건데요?",
    ] {
        assert!(!leaked_background(source, translation, &previous));
    }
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
fn isolated_cardinals_keep_both_digits_and_terminal_punctuation() {
    let tens = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let digits = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    for (decade, tens) in (2..=9).zip(tens) {
        for (digit, ones) in (1..=9).zip(digits) {
            let source = format!("{tens}-{ones}");
            assert_eq!(
                measurements::standalone_cardinal(&source),
                Some(format!("{decade}{digit}"))
            );
            let price = format!("The fee is two hundred {source} dollars.");
            assert_eq!(
                measurements::normalized_price(&price),
                Some(format!("The fee is 2{decade}{digit} dollars."))
            );
        }
    }
    for (source, expected) in [
        ("Forty-seven.", "47."),
        ("  EIGHTY-THREE! ", "83!"),
        ("Sixty-Two?", "62?"),
    ] {
        let (result, _) = translate_checked_with(
            source,
            &[],
            true,
            Experiment::Default,
            |_, _, _| unreachable!(),
        );
        assert_eq!(result.unwrap(), expected);
    }
}

#[test]
fn registered_names_and_longer_phrases_are_not_isolated_cardinals() {
    for source in [
        "Forty seven.",
        "Forty-zero.",
        "Forty-seventh.",
        "Twenty-ten.",
        "Seventeen-one.",
        "Forty--seven.",
        "Forty – seven.",
        "Forty-seven to fifty-three.",
        "Forty-seven-five.",
        "Nineteen forty-seven.",
        "In twenty twenty-seven.",
        "B forty-seven.",
        "Q Z four seven.",
        "Route forty-seven.",
        "Forty-seven dollars.",
        "Forty-seven million.",
        "Forty-seven percent.",
        "Forty-seven and a half.",
        "Minus forty-seven.",
        "Forty-seven, please.",
        "“Forty-seven.”",
    ] {
        assert!(
            measurements::standalone_cardinal(source).is_none(),
            "{source}"
        );
    }
}

#[test]
fn glossary_names_with_numbers_are_preserved_through_retry_and_final_review() {
    for (source, term, target, expected_review) in [
        ("Forty-seven.", "Forty-seven", "포티세븐.", false),
        (
            "The Forty-Seven Dollar Club.",
            "forty-seven dollar club",
            "포티세븐 달러 클럽.",
            false,
        ),
        (
            "The fee is forty-seven dollars.",
            "fee",
            "수수료는 40달러입니다.",
            true,
        ),
        (
            "The fee is 47 dollars.",
            "fee",
            "수수료는 40달러입니다.",
            true,
        ),
    ] {
        let mut attempts = 0;
        let (result, trace) = retry::translate_excluding(
            source,
            &[],
            true,
            Experiment::Default,
            &[],
            &[(term.into(), target.into())],
            |_, _, _| {
                attempts += 1;
                Ok(target.into())
            },
        );
        assert_eq!(result.unwrap(), target);
        assert_eq!(attempts, if expected_review { 2 } else { 1 });
        assert_eq!(trace.review(source, target).is_some(), expected_review);
    }
}

#[test]
fn spoken_dollar_prices_keep_ones_and_bind_the_currency() {
    for (source, expected, amount) in [
        (
            "The fee is two hundred forty-seven dollars.",
            "The fee is 247 dollars.",
            247,
        ),
        (
            "The total was nine hundred and ninety-nine dollars!",
            "The total was 999 dollars!",
            999,
        ),
        ("I paid twenty-one dollars.", "I paid 21 dollars.", 21),
        ("Thirty-eight DOLLARS?", "38 DOLLARS?", 38),
        (
            "Taking two hundred forty-seven dollar package.",
            "Taking 247 dollar package.",
            247,
        ),
        (
            "Choosing a three hundred and fifty-four dollar membership.",
            "Choosing a 354 dollar membership.",
            354,
        ),
        ("A twenty-nine dollar fee.", "A 29 dollar fee.", 29),
        ("Forty-six dollar ticket.", "46 dollar ticket.", 46),
        (
            "It costs one hundred seventy six dollars.",
            "It costs 176 dollars.",
            176,
        ),
    ] {
        assert_eq!(
            measurements::normalized_price(source).as_deref(),
            Some(expected),
            "{source}"
        );
        assert_eq!(
            translation_review(source, &format!("{amount}달러입니다.")),
            None
        );
        for wrong in [
            format!("{}달러", amount / 10 * 10),
            format!("{amount}만 달러"),
            format!("-{amount}달러"),
        ] {
            assert_eq!(
                translation_review(source, &wrong),
                Some(Review::NumberMismatch),
                "{source} → {wrong}"
            );
        }
        assert_eq!(
            translation_review(source, &format!("{amount}유로")),
            Some(Review::UnitMismatch)
        );
    }
}

#[test]
fn a_dropped_ones_digit_in_a_spoken_fee_gets_one_verified_retry() {
    let source = "The fee is two hundred forty-seven dollars.";
    for (candidate, passed) in [
        ("수수료는 247달러입니다.", true),
        ("수수료는 247유로입니다.", false),
        ("수수료는 24달러입니다.", false),
    ] {
        let original = "수수료는 240달러입니다.";
        let mut passes = Vec::new();
        let (text, trace) =
            translate_checked_with(source, &[], true, Experiment::Default, |input, _, pass| {
                assert_eq!(input, source);
                passes.push(pass);
                Ok(if pass == TranslationPass::Standard {
                    original
                } else {
                    candidate
                }
                .to_owned())
            });
        let text = text.unwrap();
        assert_eq!(passes, [TranslationPass::Standard, TranslationPass::Review]);
        assert_eq!(trace.retry_reason, Some(Review::NumberMismatch));
        assert_eq!(text, if passed { candidate } else { original });
        assert_eq!(trace.review(source, &text).is_none(), passed);
    }
}

#[test]
fn ambiguous_spoken_prices_never_normalize_a_trailing_number() {
    for source in [
        "Between forty-seven and fifty-three dollars.",
        "From twenty-one to forty-seven dollars.",
        "It costs forty-seven or fifty-three dollars.",
        "It was minus forty-seven dollars.",
        "It was -forty-seven dollars.",
        "The fee is two thousand two hundred forty-seven dollars.",
        "The fee is forty-seven million dollars.",
        "The fee is a million and forty-seven dollars.",
        "The fee is two hundred hundred forty-seven dollars.",
        "The fee is zero hundred forty-seven dollars.",
        "The fee is nineteen forty-seven dollars.",
        "The fee is twenty-one hundred forty-seven dollars.",
        "The fee is forty-seven dollars and twenty cents.",
        "The fee is forty-seven and a half dollars.",
        "The fee is two point forty-seven dollars.",
        "The fee is 2 hundred forty-seven dollars.",
        "The fee is forty-seven dollars per 2 users.",
        "I paid forty-seven pounds.",
        "The fee is “forty-seven dollars”.",
        "Version X forty-seven dollars.",
        "The fee is twenty-first dollars.",
        "The fee is forty-seven-dollar bonds.",
        "Taking two thousand two hundred forty-seven dollar package.",
        "Taking two hundred forty-seven million dollar package.",
        "Taking a million and forty-seven dollar package.",
        "Taking between twenty-one and forty-seven dollar packages.",
        "Taking a forty-seven to fifty-three dollar package.",
        "Taking a forty-seven or fifty-three dollar package.",
        "Taking a half million forty-seven dollar package.",
        "Taking a negative forty-seven dollar balance.",
        "Taking a fifty-five dollar ticket and forty-seven dollar package.",
        "Taking a forty-seven dollar package and fifty cents.",
        "Taking a forty-seven dollar million.",
        "Taking a forty-seven dollar.",
        "Taking a forty-seven dollar-based package.",
        "Choosing a nine hundred and forty-seven dollars package.",
        "Choosing a forty-seven dollar package for 2 users.",
        "Taking a 3.5 and forty-seven dollar package.",
        "The version is X forty-seven dollar package.",
        "I bought twenty five dollar tickets.",
        "Twenty two dollar coins.",
    ] {
        assert!(measurements::normalized_price(source).is_none(), "{source}");
    }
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
fn fractional_budgets_preserve_spoken_and_digit_amounts() {
    for amount in ["39.5 billion", "39,500,000,000"] {
        let original = format!("It costs {amount} rand.");
        assert_eq!(
            korean_input(&original),
            Some(format!("It costs {amount} ZAR."))
        );
    }
    for source in [
        "It costs 39.5 billion random tokens.",
        "It costs 39.5 billion rand-denominated units.",
        "We discussed ‘39.5 billion rand’.",
        "Version 1.39.5 billion rand.",
    ] {
        assert!(measurements::prompt_price(source).is_none(), "{source}");
    }
    for amount in ["thirty-nine", "39"] {
        let source = format!(
            "A planned spend of {amount} and a half billion rand over the next three financial years."
        );
        assert_eq!(
            korean_input(&source).as_deref(),
            Some("A planned spend of 39.5 billion ZAR over the next three financial years.")
        );
        let term = [("rand".to_owned(), "랜드".to_owned())];
        assert!(!measurements::spoken_price_in_term(&source, &term));
        for good in ["395억 랜드", "395억 ZAR"] {
            assert_eq!(translation_review(&source, good), None);
        }
        for wrong in ["369억 랜드", "39억 5천만 랜드", "395억 달러"] {
            assert!(translation_review(&source, wrong).is_some(), "{wrong}");
        }
    }
    assert_eq!(
        measurements::normalized_price("It costs forty-two and a quarter million dollars.")
            .as_deref(),
        Some("It costs 42.25 million dollars.")
    );
    for ambiguous in [
        "One hundred thirty-nine and a half billion rand.",
        "One hundred 39 and a half billion rand.",
        "− 39 and a half billion rand.",
        "+ 39 and a half billion rand.",
        "Between thirty-nine and a half billion rand.",
        "It costs 2 or thirty-nine and a half billion rand.",
        "It costs thirty-nine and a half billion random tokens.",
        "We discussed ‘thirty-nine and a half billion rand’.",
        "The value is v2.39 and a half billion rand.",
        "It costs thirty-nine and a half billion rand-denominated units.",
    ] {
        assert!(
            measurements::normalized_price(ambiguous).is_none(),
            "{ambiguous}"
        );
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
    let users = "Between 7 and 8 million users";
    assert_eq!(translation_review(users, "700만~800만 명"), None);
    assert!(translation_review(users, "7에서 8 사이").is_some());
}

#[test]
fn magnitude_checks_keep_currency_counts_and_units_separate() {
    for (source, correct, wrong) in [
        ("1.2 billion won", "12억 원", "1.2원"),
        ("1.2 billion KRW", "1,200,000,000원", "12억 달러"),
        ("2 million Korean won", "200만 원입니다.", "2억 원입니다."),
        (
            "The budget is 45 million won per year.",
            "연간 예산은 4,500만 원입니다.",
            "연간 예산은 45원입니다.",
        ),
        ("2 million users", "200만 명", "2명"),
        ("2 million users", "2,000,000명", "200만 달러"),
        ("123 million customers", "1억 2,300만 명", "1억 230만 명"),
        ("15 million tokens", "1,500만 토큰", "1,500만 건"),
        ("1.5 million requests", "150만 건", "150건"),
        ("2 million seconds", "200만 초", "2초"),
        ("1,234,567 dollars", "1,234,567달러", "1,234달러"),
        (
            "Enable flags 1,2,3.",
            "플래그 1, 2, 3을 켜세요.",
            "플래그 123을 켜세요.",
        ),
        (
            "Below minus 12 degrees.",
            "영하 12도 아래",
            "영상 12도 아래",
        ),
        (
            "Warmer than negative 1.5 degrees.",
            "영하 1.5도보다 따뜻함",
            "1.5도보다 따뜻함",
        ),
    ] {
        assert_eq!(
            translation_review(source, correct),
            None,
            "{source} → {correct}"
        );
        assert!(
            translation_review(source, wrong).is_some(),
            "{source} → {wrong}"
        );
    }
    for (source, target) in [
        ("Only 2", "2만"),
        ("2 won the vote.", "2명이 투표에서 이겼습니다."),
        ("2 won't work.", "2는 작동하지 않습니다."),
        ("Only 2 of 7 users.", "사용자 7명 중 2명만."),
        ("7 and 8 million users.", "7과 사용자 800만 명."),
        ("20 minus 12 is 8.", "20에서 12를 빼면 8입니다."),
    ] {
        assert_eq!(
            translation_review(source, target),
            None,
            "{source} → {target}"
        );
    }
    assert_eq!(
        important_numbers("1,2,3, 01,02,03"),
        ["1", "2", "3", "01", "02", "03"]
    );
    assert_eq!(
        important_numbers("-12,345,678.90,1234"),
        ["-12345678.90", "1234"]
    );
    assert_eq!(important_numbers("1,234.56,789"), ["1234.56", "789"]);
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

#[test]
fn compound_price_prompt_keeps_the_unit_and_rejects_ambiguous_scales() {
    assert_eq!(
        amount::english_in_sentence(
            "Revenue rose to two billion four hundred and seventy million won."
        )
        .as_deref(),
        Some("Revenue rose to 2,470,000,000 won.")
    );
    assert_eq!(
        amount::english_in_sentence("The total was 2 billion point five million won."),
        None
    );
    assert_eq!(
        amount::compound_price("The shipment was 2 million 350 thousand pounds."),
        None
    );
}

#[test]
fn unlabelled_scales_preserve_value_and_sign_across_sentences() {
    let source =
        "Selling price 25. Profit aims 50 million. But more important is the international.";
    let target = "판매 가격 25. 이익 목표 5천만. 하지만 더 중요한 것은 국제적인 것입니다.";
    assert_eq!(translation_review(source, target), None);
    for amount in ["5백만", "50만", "50", "-5천만", "5천만 달러"] {
        assert!(
            translation_review(source, &target.replace("5천만", amount)).is_some(),
            "{amount}"
        );
    }
    for (source, target) in [
        ("Projected 50 million.", "예상 5,000만."),
        ("Loss of -50 million.", "손실 -50,000,000."),
        ("Target 1.2 billion.", "목표 12억."),
    ] {
        assert_eq!(translation_review(source, target), None, "{source}");
    }
    assert!(translation_review("Loss of -50 million.", "손실 5천만.").is_some());
    assert!(translation_review("Target 50 million dollars.", "목표 5천만 원.").is_some());
}

#[test]
fn bare_scales_require_a_matching_value_and_a_complete_korean_ending() {
    for (source, target) in [
        ("The target is 5 million.", "목표는 5백만입니다."),
        ("Only 2. Target 5 million.", "2만. 목표 5백만."),
        ("Target 50 million.", "목표 50,000,000입니다."),
        ("Target 50 million.", "목표 5,000만이에요."),
    ] {
        assert_eq!(translation_review(source, target), None, "{target}");
    }
    for target in [
        "목표 50,000,000엔.",
        "목표 50,000,000억입니다.",
        "목표 50,000,000원.",
        "목표 5천만엔.",
        "목표 5천만입니다만.",
        "목표 5백만입니다.",
        "목표 -5천만입니다.",
    ] {
        assert!(
            translation_review("Target 50 million.", target).is_some(),
            "{target}"
        );
    }
}

#[test]
fn measured_prefixes_survive_only_compatible_revisions() {
    for (old, new) in [
        ("The margin is 32%.", "The margin is 32.3% to 36.2%."),
        (
            "The price is forty-seven dollars.",
            "The price is 48 dollars.",
        ),
        (
            "The price is forty-seven dollars.",
            "The price is forty-eight dollars.",
        ),
        ("예산은 삼십만 원입니다.", "예산은 사십만 원입니다."),
        ("The margin is 32%.", "The margin is"),
        ("Wait 15 seconds.", "Wait 15 minutes."),
        ("비용은 15달러입니다.", "비용은 15원입니다."),
        ("We sold 2.", "We sold 2 million units."),
        ("15 USD", "15 EUR"),
        ("60 MB/s", "60 Mb/s"),
        ("Margin is 32%.", "Revenue is 32%, margin is 32.3%."),
        ("At .5 mg.", "At 5 mg."),
        ("Before −17.", "Before +17."),
        ("15 20", "20 15"),
        ("15 15", "15"),
    ] {
        assert!(measurements_changed(old, new), "{old} → {new}");
    }
    for (old, new) in [
        ("15% of revenue", "15% of revenue and 18% of income"),
        ("It cost $1,500.", "It cost $1500. It took 2 weeks."),
        (
            "The price is forty-seven dollars.",
            "The price is 47 dollars.",
        ),
        (
            "The price is forty-seven dollars.",
            "The price is forty-seven dollars. We sold 3.",
        ),
        ("It was 32.3%.", "It was 32.3%."),
        ("Please wait.", "Please wait for 2 minutes."),
        ("먼저 15초", "먼저 15초 기다린 뒤 2분 더 쉬세요."),
    ] {
        assert!(!measurements_changed(old, new), "{old} → {new}");
    }
}
