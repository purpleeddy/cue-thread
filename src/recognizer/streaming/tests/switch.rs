use super::*;

const FRAME: usize = RATE / 50;
const HEAD: &str = "준비가 됐죠";
const FULL: &str = "준비가 됐죠 시작해요?";

// Five syllables, 200 ms pause, English, 200 ms pause, four syllables.
// The 17 extra samples exercise non-aligned final packets.
fn speech() -> Vec<f32> {
    let mut pcm = vec![0.25; 142 * FRAME + 17];
    pcm[40 * FRAME..50 * FRAME].fill(0.);
    pcm[100 * FRAME..110 * FRAME].fill(0.);
    pcm
}

#[test]
fn short_reply_rechecks_a_language_flip_once_without_forcing_korean() {
    for (early, late, retry, expected) in [
        ("나야.", "Daiya.", "나야.", "나야."),
        ("나야.", "Daiya.", "다른 말.", "Daiya."),
        ("Hi.", "Daiya.", "나야.", "Daiya."),
        ("나야.", "나야.", "Me.", "나야."),
    ] {
        let mut e = Streaming::new(
            Script {
                draft: early,
                answers: [Ok(retry), Err("unexpected second retry")],
                ..Default::default()
            },
            true,
        );
        e.start(1, "", false).unwrap();
        e.append(1, &[0.2; FIRST], false, false).unwrap();
        e.model.draft = late;
        let out = e.append(1, &[0.; FIRST], true, false).unwrap();
        assert_eq!(out.text, expected);
        if early == "나야." && late == "Daiya." {
            assert_eq!(out.chunks, 2);
            assert_eq!(e.model.slices.len(), 1);
            assert_eq!(e.model.slices[0].len(), FIRST + 8 * FRAME);
            assert_eq!(e.model.slices[0][..FIRST], [0.2; FIRST]);
        } else {
            assert!(e.model.slices.is_empty());
        }
    }
}

struct Script {
    draft: &'static str,
    text: &'static str,
    answers: [Result<&'static str>; 2],
    slices: Vec<Vec<f32>>,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            draft: HEAD,
            text: FULL,
            answers: [Ok("Let's go!"), Ok("let's GO.")],
            slices: Vec::new(),
        }
    }
}

impl Model for Script {
    type State = usize;
    fn decode(
        &mut self,
        state: &mut usize,
        samples: &[f32],
        context: &str,
        language: Option<&str>,
        limit: usize,
    ) -> Result<String> {
        if limit == 256 {
            assert!(*state < samples.len());
            *state = samples.len();
            return Ok(if samples.len() <= 3 * FIRST {
                self.draft
            } else {
                self.text
            }
            .into());
        }
        // A prompted fallback or reuse of the original or first retry's
        // state would make the second read dependent on earlier predictions.
        assert_eq!((limit, context, language, *state), (32, "", None, 0));
        *state = samples.len();
        let answer = self.answers[self.slices.len()];
        self.slices.push(samples.to_vec());
        answer.map(str::to_owned)
    }
}

#[test]
fn independent_reads_confirm_one_middle_or_final_phrase() {
    for (draft, text, expected, tail) in [
        (HEAD, FULL, "준비가 됐죠 Let's go 시작해요?", true),
        (
            "준비가 되면",
            "준비가 되면. 시작해요.",
            "준비가 되면 Let's go! 시작해요.",
            true,
        ),
        (
            "준비가 되면",
            "준비가 되면.",
            "준비가 되면 Let's go!",
            false,
        ),
    ] {
        let mut pcm = speech();
        if !tail {
            pcm.truncate(100 * FRAME + 17);
        }
        let mut e = Streaming::new(
            Script {
                draft,
                text,
                ..Default::default()
            },
            true,
        );
        e.start(0, "", false).unwrap();
        // Batched intermediate predictions must still be observed.
        let result = e.append(0, &pcm, true, false).unwrap();
        assert_eq!(result.text, expected);
        assert_eq!(result.chunks, if tail { 6 + 2 } else { 4 + 2 });
        let end = (105 * FRAME).min(pcm.len());
        assert_eq!(e.model.slices.len(), 2);
        assert!(e.model.slices[0] == pcm[45 * FRAME..end]);
        assert!(e.model.slices[1] == pcm[40 * FRAME..(end + 5 * FRAME).min(pcm.len())]);
    }
}

#[test]
fn failed_checks_never_trigger_a_prompted_third_attempt() {
    for (answers, attempts) in [
        ([Err("error"), Ok("")], 1),
        ([Ok("go"), Ok("go")], 1),
        ([Ok("가자 go"), Ok("")], 1),
        ([Ok("Transcribe Korean"), Ok("")], 1),
        ([Ok("Let's go"), Err("error")], 2),
        ([Ok("Let's go"), Ok("Let's go now")], 2),
        ([Ok("Let's go"), Ok("Lets go")], 2),
    ] {
        let text = "준비가 되면 시작해요.";
        let mut e = Streaming::new(
            Script {
                draft: "준비가 되면",
                text,
                answers,
                ..Default::default()
            },
            true,
        );
        e.start(0, "", false).unwrap();
        let result = e.append(0, &speech(), true, false).unwrap();
        assert_eq!(result.text, text);
        assert_eq!(result.chunks, 6 + attempts);
        assert_eq!(e.model.slices.len(), attempts);
    }
}

#[test]
fn a_switch_needs_uninterrupted_bilingual_streaming_without_context() {
    let pcm = speech();
    for (auto, context, early, late) in [
        (false, "", false, false),
        (true, "Editor", false, false),
        (true, "", true, false),
        (true, "", false, true),
    ] {
        let mut e = Streaming::new(Script::default(), auto);
        e.start(0, context, false).unwrap();
        e.append(0, &pcm[..3 * FIRST], false, early).unwrap();
        let result = e.append(0, &pcm[3 * FIRST..], true, late).unwrap();
        assert_eq!(result.text, FULL);
        assert!(e.model.slices.is_empty());
    }
}

#[test]
fn only_this_turns_drafts_can_justify_inserting_words() {
    let pcm = speech();
    let mut e = Streaming::new(Script::default(), true);
    e.start(0, "", false).unwrap();
    e.append(0, &pcm[..3 * FIRST], false, false).unwrap();
    assert!(e.model.slices.is_empty());
    e.model.draft = "";
    e.start(1, "", false).unwrap();
    assert_eq!(e.append(1, &pcm, true, false).unwrap().text, FULL);
    e.discard(0);
    e.start(0, "", false).unwrap();
    assert_eq!(e.append(0, &pcm, true, false).unwrap().text, FULL);
    assert!(e.model.slices.is_empty());
}

fn with_drafts(updates: &[(usize, &str)]) -> Guard {
    let mut guard = Guard::new("", false, true).unwrap();
    for &(end, text) in updates {
        guard.switch_history.as_mut().unwrap().observe(text, end);
    }
    guard
}

#[test]
fn half_step_rounding_needs_a_clause_boundary_in_the_final_text() {
    // Move the pause midpoint by 10 ms at a time. The first two drafts
    // end at 0.5 and 1.0 s, the next pair at 1.5 and 2.0 s.
    for (start, midpoint_ms, accepted) in [
        (1, 690, true),
        (1, 750, true),
        (1, 760, false),
        (3, 790, true),
        (3, 750, true),
        (3, 740, false),
    ] {
        let mut pcm = speech();
        pcm[..100 * FRAME].fill(0.25);
        let first = (midpoint_ms - 100) / 20;
        let last = midpoint_ms / 10 - first;
        pcm[first * FRAME..last * FRAME].fill(0.);
        for (draft, text, linked) in [
            ("준비가 되면", "준비가 되면 시작해요?", true),
            ("떠나기전에", "떠나기 전에, 시작해요?", true),
            ("준비할때", "준비할 때 시작해요?", true),
            ("준비할 때", "준비할때 시작해요?", false),
            ("컴퓨터 화면", "컴퓨터 화면 시작해요?", false),
            ("지금은 국면", "지금은 국면 시작해요?", false),
            ("준비가 되면", "준비가 되겠죠 시작해요?", false),
        ] {
            let guard = with_drafts(&[(start * FIRST, draft), ((start + 1) * FIRST, draft)]);
            let mut calls = 0;
            let result = guard.recover_switch(&mut Script::default(), &pcm, text, &mut calls);
            assert_eq!(
                result.is_some(),
                accepted && linked,
                "{start} {midpoint_ms} {text}"
            );
            assert_eq!(calls, if accepted && linked { 2 } else { 0 });
        }
    }
}

#[test]
fn equally_supported_positions_are_ambiguous_but_exact_evidence_beats_rounding() {
    // Two speech intervals could each account for the excess duration.
    let mut pcm = vec![0.25; 160 * FRAME];
    pcm[40 * FRAME..50 * FRAME].fill(0.);
    pcm[85 * FRAME..95 * FRAME].fill(0.);
    pcm[133 * FRAME..].fill(0.);
    let full = "준비가 됐죠 시작하면";
    for (step, expected) in [(4, None), (5, Some("준비가 됐죠 Let's go 시작하면"))] {
        let guard = with_drafts(&[
            (2 * FIRST, HEAD),
            (3 * FIRST, HEAD),
            (step * FIRST, full),
            ((step + 1) * FIRST, full),
        ]);
        let mut calls = 0;
        let result = guard.recover_switch(&mut Script::default(), &pcm, full, &mut calls);
        assert_eq!(result.as_deref(), expected);
        assert_eq!(calls, if expected.is_some() { 2 } else { 0 });
    }
}

#[test]
fn ordinary_english_phrases_are_distinct_from_decoder_metadata() {
    let guard = with_drafts(&[(2 * FIRST, HEAD), (3 * FIRST, HEAD)]);
    for (answer, valid) in [
        ("Save changes", true),
        ("Speak English", true),
        ("Language English", false),
        ("Transcribe in Korean", false),
    ] {
        let mut model = Script {
            answers: [Ok(answer); 2],
            ..Script::default()
        };
        let mut calls = 0;
        let result = guard.recover_switch(&mut model, &speech(), FULL, &mut calls);
        assert_eq!(result.is_some(), valid);
        assert_eq!(calls, if valid { 2 } else { 1 });
    }
}

#[test]
fn a_withdrawn_ending_must_agree_with_the_audio_and_immediately_follow_the_prefix() {
    let mut pcm = speech();
    pcm.truncate(100 * FRAME + 17);
    let previous = "준비가 됐죠. Let's go.";
    for (draft, attempts, expected) in [
        (previous, 2, Some("준비가 됐죠. Let's go!")),
        ("준비가 됐죠. Don't go.", 1, None),
        ("준비가 안 됐죠. Let's go.", 0, None),
        ("준비가 됐죠. Let's go 다시", 0, None),
        ("준비가 됐죠. Go.", 0, None),
    ] {
        let history = with_drafts(&[(2 * FIRST, HEAD), (3 * FIRST, draft)]);
        let mut calls = 0;
        let result =
            history.recover_switch(&mut Script::default(), &pcm, "준비가 됐죠.", &mut calls);
        assert_eq!(result.as_deref(), expected);
        assert_eq!(calls, attempts);
    }
    for history in [
        with_drafts(&[(2 * FIRST, HEAD), (4 * FIRST, previous)]),
        with_drafts(&[(2 * FIRST, HEAD), (3 * FIRST, previous), (4 * FIRST, "")]),
        with_drafts(&[
            (2 * FIRST, HEAD),
            (3 * FIRST, previous),
            (4 * FIRST, "다른 말"),
        ]),
    ] {
        let mut calls = 0;
        let result = history.recover_switch(&mut Script::default(), &pcm, HEAD, &mut calls);
        assert!(result.is_none());
        assert_eq!(calls, 0);
    }
    let history = with_drafts(&[(2 * FIRST, HEAD), (3 * FIRST, previous)]);
    let mut calls = 0;
    assert!(
        history
            .recover_switch(&mut Script::default(), &speech(), FULL, &mut calls)
            .is_none()
    );
    assert!(
        history
            .recover_switch(&mut Script::default(), &pcm[..3 * FIRST], HEAD, &mut calls)
            .is_none()
    );
    assert_eq!(calls, 0);
}

#[test]
fn a_noun_ending_in_myeon_keeps_its_period() {
    let mut pcm = speech();
    pcm.truncate(100 * FRAME + 17);
    let head = "컴퓨터 화면.";
    let history = with_drafts(&[(2 * FIRST, head), (3 * FIRST, head)]);
    let answer = history.recover_switch(&mut Script::default(), &pcm, head, &mut 0);
    assert_eq!(answer.as_deref(), Some("컴퓨터 화면. Let's go!"));
}

#[test]
fn duration_limits_include_both_endpoints() {
    let guard = with_drafts(&[(2 * FIRST, HEAD), (3 * FIRST, HEAD)]);
    for (len, expected) in [(96_000, true), (96_001, false)] {
        let mut pcm = speech();
        pcm.resize(len, 0.);
        let mut model = Script::default();
        let mut calls = 0;
        let result = guard.recover_switch(&mut model, &pcm, FULL, &mut calls);
        assert_eq!(result.is_some(), expected, "{len}");
        assert_eq!(calls, if expected { 2 } else { 0 });
    }

    let guard = with_drafts(&[(FIRST, "일정은"), (2 * FIRST, "일정은")]);
    for (len, expected) in [(23_999, false), (24_000, true)] {
        let mut pcm = vec![0.25; len];
        pcm[20 * FRAME..25 * FRAME].fill(0.);
        let mut model = Script::default();
        let mut calls = 0;
        let result = guard.recover_switch(&mut model, &pcm, "일정은.", &mut calls);
        assert_eq!(result.is_some(), expected, "{len}");
        assert_eq!(calls, if expected { 2 } else { 0 });
    }
}

#[test]
fn an_empty_finish_cannot_make_the_last_draft_its_own_witness() {
    for empty_finish in [false, true] {
        let mut engine = Streaming::new(
            Script {
                draft: "",
                ..Script::default()
            },
            true,
        );
        engine.start(0, "", false).unwrap();
        let audio = speech();
        engine.append(0, &audio[..FIRST], false, false).unwrap();
        engine.model.draft = HEAD;
        engine
            .append(0, &audio[FIRST..2 * FIRST], false, false)
            .unwrap();
        let mut end = engine
            .append(0, &audio[2 * FIRST..3 * FIRST], !empty_finish, false)
            .unwrap();
        if empty_finish {
            end = engine.append(0, &[], true, false).unwrap();
        }
        assert_eq!(end.text, HEAD);
        assert!(engine.model.slices.is_empty());
    }
}

#[test]
fn stale_skipped_or_revised_drafts_cannot_place_a_switch() {
    let mut model = Script::default();
    let mut calls = 0;
    let pcm = speech();
    for updates in [
        [(FIRST, HEAD), (2 * FIRST, HEAD)],
        [(FIRST, HEAD), (3 * FIRST, HEAD)],
        [(3 * FIRST, HEAD), (4 * FIRST, HEAD)],
        [(2 * FIRST, HEAD), (3 * FIRST, "준비가 됐어")],
        [(2 * FIRST, HEAD), (usize::MAX, HEAD)],
    ] {
        let guard = with_drafts(&updates);
        assert!(
            guard
                .recover_switch(&mut model, &pcm, FULL, &mut calls)
                .is_none()
        );
    }
    let guard = with_drafts(&[(2 * FIRST, HEAD), (3 * FIRST, "준비가됐죠!")]);
    for text in [
        "준비가 됐어 시작해요.",
        "준비가 됐죠시작해요.",
        "준비가 됐죠 go 시작해요.",
        "준비가 됐죠 봐.",
    ] {
        assert!(
            guard
                .recover_switch(&mut model, &pcm, text, &mut calls)
                .is_none()
        );
    }
    assert_eq!(calls, 0);
    assert!(
        guard
            .recover_switch(&mut model, &pcm, FULL, &mut calls)
            .is_some()
    );
    assert_eq!(calls, 2);
}

#[test]
fn silence_noise_and_invalid_frames_cannot_supply_an_english_phrase() {
    let guard = with_drafts(&[(2 * FIRST, HEAD), (3 * FIRST, HEAD)]);
    let mut model = Script::default();
    let mut calls = 0;
    let mut reject = |pcm: &[f32]| {
        assert!(
            guard
                .recover_switch(&mut model, pcm, FULL, &mut calls)
                .is_none()
        );
    };
    for value in [0., 0.0001, 0.25, f32::MAX] {
        reject(&vec![value; RATE * 6]);
    }
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut pcm = speech();
        pcm[50 * FRAME] = value;
        reject(&pcm);
        let mut pcm = speech();
        *pcm.last_mut().unwrap() = value;
        reject(&pcm);
    }
    let mut pcm = speech();
    pcm[50 * FRAME..100 * FRAME].fill(0.);
    reject(&pcm);
    assert_eq!(calls, 0);
}
