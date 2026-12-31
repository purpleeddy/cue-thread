mod compound;
mod switch;

use super::*;

#[derive(Default)]
struct Fake {
    calls: Vec<(usize, String, Option<String>)>,
    prompted: Option<&'static str>,
    plain: Option<&'static str>,
}
impl Model for Fake {
    type State = usize;
    fn decode(
        &mut self,
        state: &mut usize,
        samples: &[f32],
        context: &str,
        language: Option<&str>,
        _: usize,
    ) -> Result<String> {
        assert!(samples.len() > *state);
        *state = samples.len();
        self.calls
            .push((*state, context.to_owned(), language.map(str::to_owned)));
        Ok(if context.is_empty() {
            self.plain
        } else {
            self.prompted
        }
        .unwrap_or("These first few words arrive now before the end of speech.")
        .to_owned())
    }
}

#[test]
fn a_short_final_overrun_does_not_decode_twice_or_drop_the_end() {
    for (size, finish, chunks, pending) in [
        (8_320, true, 1, 0),
        (9_280, true, 1, 0),
        (9_281, true, 2, 0),
        (8_320, false, 1, 320),
        (16_000, true, 2, 0),
    ] {
        let mut e = Streaming::new(Fake::default(), false);
        e.later = None;
        e.start(0, "", false).unwrap();
        for _ in 0..2 {
            e.append(0, &[0.; 8000], false, false).unwrap();
        }
        let output = e.append(0, &vec![0.; size], finish, false).unwrap();
        assert_eq!((output.chunks, output.pending), (chunks, pending));
        assert_eq!(e.model.calls.last().unwrap().0, 16_000 + size - pending);
        assert_eq!(e.lanes[0].is_none(), finish);
    }

    let mut e = Streaming::new(
        Fake {
            prompted: Some("Groove"),
            plain: Some("Group."),
            ..Default::default()
        },
        false,
    );
    e.start(0, "Groove", true).unwrap();
    let end = e.append(0, &[0.; 8_320], true, false).unwrap();
    assert_eq!(end.chunks, 2); // One recognition, one unprompted check.
    assert_eq!(end.text, "Group.");
    assert_eq!(end.pending, 0);
    assert_eq!(e.model.calls[1].0, 8_320);
    assert_eq!(e.model.calls[2].0, 8_320);
}

#[test]
fn warming_does_not_pollute_either_lane_and_finish_flushes_only_tail() {
    let mut e = Streaming::new(Fake::default(), false);
    e.start(0, "A", false).unwrap();
    e.start(1, "B", false).unwrap();
    assert_eq!(e.model.calls, [(8000, "".into(), Some("English".into()))]);
    assert_eq!(e.append(0, &[0.; 100], false, false).unwrap().pending, 100);
    assert_eq!(e.append(1, &[0.; 16000], false, false).unwrap().chunks, 2);
    assert_eq!(e.append(0, &[], true, false).unwrap().chunks, 1);
    assert_eq!(e.append(1, &[], true, false).unwrap().chunks, 0);
    assert_eq!(e.model.calls[1].1, "B");
    assert_eq!(e.model.calls.last().unwrap().0, 100);
    assert_eq!(e.model.calls.last().unwrap().1, "A");
    assert!(e.append(0, &[], true, false).is_err());
    assert!(e.recognize(&[0.; 40]).is_ok());
}

#[test]
fn backlog_and_experimental_cadence_are_per_turn_and_preserve_all_samples() {
    for later in [None, Some(12000), Some(16000)] {
        let mut e = Streaming::new(Fake::default(), false);
        e.later = later;
        for lane in 0..2 {
            e.start(lane, "", false).unwrap();
            for i in 0..3 {
                let t = e.append(lane, &[0.; 8000], false, lane == 0).unwrap();
                assert_eq!(t.chunks, 1);
                assert_eq!(t.stable, if i < 2 { "" } else { "These" });
            }
        }
        assert_eq!(
            e.append(0, &[0.; 8000], false, false).unwrap().pending,
            8000
        );
        assert_eq!(
            e.append(1, &[0.; 8000], false, false).unwrap().pending,
            if later.is_none() { 0 } else { 8000 }
        );
        assert_eq!(
            e.append(0, &[0.; 8000], false, false).unwrap().pending,
            16000 - later.unwrap_or(16000)
        );
        assert_eq!(e.append(0, &[0.; 160], true, false).unwrap().chunks, 1);
        assert_eq!(e.model.calls.last().unwrap().0, 40160);
        e.start(0, "", false).unwrap();
        assert_eq!(e.append(0, &[0.; 8000], false, false).unwrap().pending, 0);
    }
}

#[test]
fn wrong_script_replays_early_automatic_speech_only_once() {
    let guard = Guard::new("", false, true).unwrap();
    for s in [
        "응.",
        "네, API는 v2.1이에요.",
        "É.",
        "ㄴ",
        "C++",
        "1.2.3",
        "오늘 大韓民國",
        "Example 中文測試",
        "삼성 สวัสดี",
        "Hi مرحبا",
        "๑๒๓…",
    ] {
        assert!(!guard.wrong_script(s, 8000));
    }
    for s in [
        "我啊. .",
        "嗯。",
        "え。",
        "係係。",
        "สวัสดี",
        "Пример",
        "こんにちは",
        "مرحبا",
        "你好世界",
    ] {
        assert!(guard.wrong_script(s, 8000));
        assert!(!guard.wrong_script(s, 48_001));
    }
    assert!(!guard.wrong_script("你好世界", 48001));
    let mut e = Streaming::new(
        Fake {
            plain: Some("你好世界"),
            ..Default::default()
        },
        true,
    );
    e.start(0, "", false).unwrap();
    e.start(1, "", false).unwrap();
    let draft = e.append(0, &[0.; 8000], false, false).unwrap();
    assert!(draft.text.is_empty() && draft.stable.is_empty());
    assert_eq!(e.model.calls.last().unwrap().2.as_deref(), Some("Korean"));
    e.model.plain = Some("The second part is clear.");
    let next = e.append(0, &[0.; 8000], false, false).unwrap();
    assert_eq!(next.text, "The second part is clear.");
    assert_eq!(e.model.calls.len(), 4);
    assert_eq!(
        e.model.calls.last().unwrap(),
        &(16_000, String::new(), None)
    );
    e.model.plain = Some("你好世界");
    let end = e.append(0, &[0.; 300], true, false).unwrap();
    assert!(end.rejected && end.text.is_empty() && end.chunks == 1);
    assert!(e.lanes[1].as_ref().unwrap().language.is_none());
    e.discard(1);
    assert!(e.lanes[1].is_none());
}

#[test]
fn short_foreign_drafts_wait_for_more_audio_or_one_final_recheck() {
    for finish in [false, true] {
        let mut e = Streaming::new(
            Fake {
                plain: Some("我啊. ."),
                ..Default::default()
            },
            true,
        );
        e.start(1, "", false).unwrap();
        let draft = e.append(1, &[0.; FIRST], false, false).unwrap();
        assert!(draft.text.is_empty() && draft.stable.is_empty() && !draft.rejected);
        assert_eq!(draft.chunks, 1);
        e.model.plain = Some(if finish { "나야." } else { "I am here." });
        let tail = if finish { &[][..] } else { &[0.; FIRST][..] };
        let result = e.append(1, tail, true, false).unwrap();
        assert!(!result.rejected);
        assert_eq!(result.text, e.model.plain.unwrap());
        assert_eq!(result.chunks, 1);
        let last = e.model.calls.last().unwrap();
        assert_eq!(last.0, FIRST + tail.len());
        assert_eq!(last.2.as_deref(), finish.then_some("Korean"));
    }
}

#[test]
fn unconfirmed_one_character_retry_cannot_become_a_caption() {
    let mut e = Streaming::new(
        Fake {
            plain: Some("嗯。"),
            ..Default::default()
        },
        true,
    );
    e.start(0, "", false).unwrap();
    let end = e.append(0, &[0.; 5100], true, false).unwrap();
    assert!(end.rejected && end.text.is_empty() && end.stable.is_empty());
    assert_eq!(end.chunks, 2);
}

#[test]
fn script_check_uses_the_decoded_prefix_even_when_more_pcm_is_buffered() {
    for extra in [0, 1, 1_279] {
        let mut engine = Streaming::new(Fake::default(), true);
        engine.later = None;
        engine.start(0, "", false).unwrap();
        engine.append(0, &vec![0.; 40_000], false, false).unwrap();
        engine.model.plain = Some("你好世界");
        let result = engine
            .append(0, &vec![0.; 8_000 + extra], false, false)
            .unwrap();
        assert_eq!(result.pending, extra);
        assert_eq!(
            engine.model.calls.last().unwrap(),
            &(48_000, String::new(), Some("Korean".to_owned()))
        );
    }
}

#[test]
fn echo_recovery_isolated_term_can_resolve_to_blank() {
    for hint in [
        "Remote control. Battery!",
        "First Remote control, Battery",
        "Battery.",
    ] {
        let mut e = Streaming::new(
            Fake {
                prompted: Some(hint),
                plain: Some(""),
                ..Default::default()
            },
            false,
        );
        e.start(0, "Remote control, Battery", true).unwrap();
        e.start(1, "Remote control, Battery", true).unwrap();
        let draft = e.append(0, &[0.; 8000], false, false).unwrap();
        assert!(draft.text.is_empty() && draft.stable.is_empty());
        assert_eq!(e.model.calls.len(), if hint == "Battery." { 2 } else { 3 });
        let final_result = e.append(0, &[], true, false).unwrap();
        assert!(final_result.text.is_empty() && final_result.rejected);
        assert_eq!(e.model.calls.len(), 3);
        assert_eq!(e.model.calls[2], (8000, "".into(), Some("English".into())));
        assert!(e.lanes[1].as_ref().unwrap().guard.is_some());
    }
    let g = Guard::new("Blue Vale, Red Pine", true, false).unwrap();
    assert_eq!(g.hint_match("Red Pine by Blue Vale"), (false, false));
}

#[test]
fn withdrawn_term_never_confirms_the_last_visible_hypothesis() {
    let mut engine = Streaming::new(Fake::default(), false);
    for empty_flush in [false, true] {
        engine.start(0, "Project Falcon", true).unwrap();
        engine.model.prompted = Some("Project Falcon is ready.");
        let draft = engine.append(0, &[0.; FIRST], false, false).unwrap();
        assert_eq!(draft.text, "Project Falcon is ready.");
        engine.model.prompted = Some("Project Falcon.");
        let withheld = engine.append(0, &[0.; FIRST], false, false).unwrap();
        assert!(withheld.text.is_empty() && !withheld.rejected);
        engine.model.prompted = Some("");
        let mut end = engine.append(0, &[0.; FIRST], !empty_flush, false).unwrap();
        if empty_flush {
            assert!(!end.rejected);
            end = engine.append(0, &[], true, false).unwrap();
            assert_eq!(end.chunks, 0);
        }
        assert!(end.text.is_empty() && end.rejected);
    }
}

#[test]
fn standalone_repeated_glossary_echo_requires_an_unprompted_read() {
    let guard = Guard::new("Project Falcon", true, false).unwrap();
    for text in [
        "Project Falcon. Project Falcon!",
        "Project Falcon, project falcon, Project Falcon.",
    ] {
        assert_eq!(guard.hint_match(text), (true, false));
    }
    assert_eq!(
        guard.hint_match("Project Falcon, Project Falcon is ready."),
        (false, false)
    );
}

#[test]
fn technical_terms_keep_their_symbols_without_hiding_korean_particles() {
    for term in ["C", "C++", "C#"] {
        let guard = Guard::new(term, true, true).unwrap();
        for candidate in ["C", "C++", "C#"] {
            let text = format!("{}.", candidate.to_ascii_lowercase());
            assert_eq!(guard.hint_match(&text), (false, candidate == term));
        }
    }
    let guard = Guard::new("C++, C#", true, true).unwrap();
    assert_eq!(guard.hint_match("C++, C#."), (true, false));
    for sentence in [
        "C, C.",
        "C#, C++",
        "C++를",
        "C++ 그리고 C#",
        "C++과 C#을 비교하세요.",
    ] {
        assert_eq!(guard.hint_match(sentence), (false, false), "{sentence}");
    }

    let mut e = Streaming::new(
        Fake {
            prompted: Some("C#."),
            plain: Some(""),
            ..Fake::default()
        },
        true,
    );
    e.start(0, "C++", true).unwrap();
    let result = e.append(0, &[0.; 8000], true, false).unwrap();
    assert_eq!(result.text, "C#.");
    assert_eq!(result.chunks, 1);
    assert!(!result.rejected);
}

#[test]
fn korean_words_and_particles_do_not_turn_into_a_glossary_echo() {
    let guard = Guard::new("API, SDK", true, true).unwrap();
    for text in [
        "API를 확인하세요.",
        "API, 그리고 SDK",
        "API를 확인한 뒤 SDK를 실행하세요.",
    ] {
        assert_eq!(guard.hint_match(text), (false, false));
    }
    assert_eq!(guard.hint_match("API, SDK"), (true, false));
    assert_eq!(guard.hint_match("API."), (false, true));
    let mut e = Streaming::new(
        Fake {
            prompted: Some("API를 확인하세요."),
            ..Default::default()
        },
        true,
    );
    e.start(0, "API, SDK", true).unwrap();
    let result = e.append(0, &[0.; 8000], true, false).unwrap();
    assert_eq!(result.text, "API를 확인하세요.");
    assert_eq!(result.chunks, 1);
    assert!(!result.rejected);
}

#[test]
fn long_suspect_turn_is_checked_once_including_the_final_short_packet() {
    let mut e = Streaming::new(
        Fake {
            prompted: Some("Battery ready."),
            plain: Some(""),
            ..Default::default()
        },
        false,
    );
    e.start(0, "Battery", true).unwrap();
    for _ in 0..23 {
        let draft = e.append(0, &[0.; 8000], false, false).unwrap();
        assert_eq!(draft.text, "Battery ready.");
    }
    e.model.prompted = Some("Battery.");
    let before = e.model.calls.len();
    let result = e.append(0, &[0.; 127], true, false).unwrap();
    assert_eq!(result.chunks, 2);
    assert!(result.rejected);
    assert_eq!(e.model.calls.len(), before + 2);
    assert_eq!(
        e.model.calls[before + 1],
        (184_127, "".into(), Some("English".into()))
    );
}

#[test]
fn a_pause_alone_never_prompts_a_missing_instruction() {
    let mut decoder = Fake {
        prompted: Some("준비가 되면 do not start. 바로 시작하세요."),
        ..Default::default()
    };
    let mut guard = Guard::new("", false, true).unwrap();
    for t in [FIRST, 2 * FIRST] {
        guard
            .switch_history
            .as_mut()
            .unwrap()
            .observe("준비가 되면", t);
    }
    let mut decodes = 0;
    for source in ["준비가 되면 바로 시작하세요.", "지금 화면.", "끝나기 전에."]
    {
        let mut audio = vec![0.; 60_000];
        audio[FIRST..2 * FIRST].fill(0.25);
        assert!(
            guard
                .recover_switch(&mut decoder, &audio, source, &mut decodes)
                .is_none()
        );
    }
    assert_eq!(decodes, 0);
    assert!(decoder.calls.is_empty());
}

#[test]
fn switch_recovery_skips_busy_contextual_long_or_unambiguous_speech() {
    let mut decoder = Fake::default();
    let mut decodes = 0;
    let guard = Guard::new("", false, true).unwrap();
    let prompt = Guard::new("Editor", false, true).unwrap();
    assert!(prompt.switch_history.is_none());
    for len in [0, 23999, 96001] {
        assert!(
            guard
                .recover_switch(&mut decoder, &vec![0.; len], "끝나기 전에.", &mut decodes)
                .is_none()
        );
    }
    for source in [
        "사용법을 알려주세요.",
        "끝나기 전에 3개.",
        "끝나기 전에 call me.",
        "끝나기 전에 다시 알려주세요.",
    ] {
        assert!(
            guard
                .recover_switch(&mut decoder, &vec![0.; 40000], source, &mut decodes)
                .is_none()
        );
    }
    assert!(decoder.calls.is_empty());
    assert_eq!(decodes, 0);
    let mut e = Streaming::new(decoder, true);
    e.start(0, "", false).unwrap();
    e.append(0, &[0.; 8000], false, true).unwrap();
    assert!(
        e.lanes[0]
            .as_ref()
            .unwrap()
            .guard
            .as_ref()
            .unwrap()
            .switch_history
            .is_none()
    );
    assert!(e.append(0, &vec![0.; LIMIT], false, false).is_err());
    assert!(e.lanes[0].is_none());
}

#[test]
fn stable_prefix_never_splits_a_code_point() {
    assert_eq!(stable_prefix("한국어로말해요", None), "한국");
    assert_eq!(stable_prefix("a  b c d e f g", None), "a  b");
    assert_eq!(stable_prefix("hello", None), "");
    assert_eq!(stable_prefix("a b c d e f g", Some("English")), "");
    assert_eq!(stable_prefix("a b c d e f g h i j k", Some("English")), "a");
}

#[test]
fn only_korean_speech_in_the_english_caption_profile_uses_the_extended_rewind() {
    for language in [Some("Korean"), None] {
        assert_eq!(rewind(language, true, true), 12);
        assert_eq!(rewind(language, true, false), 5);
        assert_eq!(rewind(language, false, true), 5);
    }
    assert_eq!(rewind(Some("English"), true, true), MAX_DRAFT);
    assert_eq!(rewind(Some("English"), false, false), MAX_DRAFT);
}

#[test]
fn unstable_language_header_hides_only_early_automatic_drafts() {
    #[derive(Default)]
    struct Uncertain;
    impl Model for Uncertain {
        type State = ();
        fn uncertain_language(_: &()) -> bool {
            true
        }
        fn decode(
            &mut self,
            _: &mut (),
            _: &[f32],
            _: &str,
            _: Option<&str>,
            _: usize,
        ) -> Result<String> {
            Ok("A short utterance.".into())
        }
    }
    let mut auto = Streaming::new(Uncertain, true);
    auto.start(0, "", false).unwrap();
    let first = auto.append(0, &[0.; FIRST], false, false).unwrap();
    assert!(first.text.is_empty() && first.stable.is_empty());
    assert_eq!(
        auto.append(0, &[], true, false).unwrap().text,
        "A short utterance."
    );
    auto.start(0, "", false).unwrap();
    for _ in 0..2 {
        assert!(
            auto.append(0, &[0.; FIRST], false, false)
                .unwrap()
                .text
                .is_empty()
        );
    }
    assert_eq!(
        auto.append(0, &[0.; FIRST], false, false).unwrap().text,
        "A short utterance."
    );
    let mut fixed = Streaming::new(Uncertain, false);
    fixed.start(0, "", false).unwrap();
    assert_eq!(
        fixed.append(0, &[0.; FIRST], false, false).unwrap().text,
        "A short utterance."
    );
}

#[test]
fn weak_language_choice_allows_one_unprompted_check_when_caught_up() {
    struct Reply {
        confirmed: bool,
        checks: usize,
    }
    impl Model for Reply {
        type State = bool;
        fn uncertain_language(state: &bool) -> bool {
            *state
        }
        fn decode(
            &mut self,
            weak: &mut bool,
            pcm: &[f32],
            context: &str,
            language: Option<&str>,
            limit: usize,
        ) -> Result<String> {
            if limit == 256 {
                *weak = true;
                return Ok("Last.".into());
            }
            assert_eq!((limit, context, language, *weak), (32, "", None, false));
            assert_eq!(pcm.len(), FIRST + 2560);
            assert!(pcm[..2560].iter().all(|s| *s == 0.));
            assert!(pcm[2560..].iter().all(|s| *s == 0.2));
            self.checks += 1;
            *weak = !self.confirmed;
            Ok("마지막입니다.".into())
        }
    }
    for (confirmed, behind, context, rechecks) in [
        (true, false, "", 1),
        (false, false, "", 1),
        (true, true, "", 0),
        (true, false, "API", 0),
    ] {
        let mut e = Streaming::new(
            Reply {
                confirmed,
                checks: 0,
            },
            true,
        );
        e.start(0, context, false).unwrap();
        let final_ = e.append(0, &[0.2; FIRST], true, behind).unwrap();
        assert_eq!(e.model.checks, rechecks);
        assert_eq!(final_.chunks, 1 + rechecks);
        if rechecks == 1 && confirmed {
            assert_eq!(final_.text, "마지막입니다.");
            assert!(!final_.uncertain_language);
        } else {
            assert_eq!(final_.text, "Last.");
            assert!(final_.uncertain_language);
        }
    }
}
