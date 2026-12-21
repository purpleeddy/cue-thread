//! Scripted recognizer. The two checks must start from empty decoder states
//! and overlap the same speech with different boundary samples.
use super::*;

const FINAL: &str = "Please ask the AI writing team to help.";
const DRAFT: &str = "Please ask the AI rating team.";
const CONFIRMED: &str = "Please ask the AI research team to help.";
const STEPS: [&str; 6] = ["Please", "Please ask the AI.", DRAFT, DRAFT, FINAL, FINAL];

struct Script {
    drafts: [&'static str; 6],
    checks: [Result<&'static str>; 2],
    calls: usize,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            drafts: STEPS,
            checks: [Ok("The AI research team."), Ok("AI Research Team to help.")],
            calls: 0,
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
        if limit == 32 {
            assert_eq!(*state, 0);
            *state = 1;
            assert!(context.is_empty());
            assert_eq!(language, Some("English"));
            assert_eq!(samples.len(), 2 * RATE);
            assert_eq!(
                samples[0],
                (self.calls * (RATE / 4)) as f32 / (3 * RATE) as f32
            );
            self.calls += 1;
            return self.checks[self.calls - 1].map(str::to_owned);
        }
        assert_eq!(limit, 256);
        if context == "Remote control, Battery" {
            return Ok("Remote control. Battery!".into());
        }
        let i = *state;
        *state += 1;
        Ok(self.drafts[i.min(5)].to_owned())
    }
}

fn streamed(script: Script, auto: bool, hint: &str, delay: bool) -> (String, usize) {
    let mut engine = Streaming::new(script, auto);
    engine.later = None;
    engine.start(0, hint, !hint.is_empty()).unwrap();
    let pcm: Vec<_> = (0..3 * RATE)
        .map(|i| i as f32 / (3 * RATE) as f32)
        .collect();
    for (i, chunk) in pcm.as_chunks::<FIRST>().0.iter().enumerate() {
        let result = engine.append(0, chunk, i == 5, delay && i == 2).unwrap();
        if i < 5 {
            assert_eq!(engine.model.calls, 0);
        } else {
            assert_eq!(result.chunks, 1 + engine.model.calls);
            assert!(engine.lanes[0].is_none());
            return (result.text, engine.model.calls);
        }
    }
    unreachable!()
}

#[test]
fn audio_must_confirm_one_word_between_two_unchanged_anchors() {
    let result = streamed(Script::default(), false, "", false);
    assert_eq!(result, (CONFIRMED.into(), 2));

    // A reversal is allowed to return to the other early draft.
    let mut script = Script::default();
    script.drafts[3] = CONFIRMED;
    assert_eq!(streamed(script, false, "", false), (CONFIRMED.into(), 2));
    for agreed_draft in [2, 3] {
        let mut script = Script::default();
        script.drafts[2..4].fill(FINAL);
        script.drafts[agreed_draft] = CONFIRMED;
        assert_eq!(streamed(script, false, "", false), (CONFIRMED.into(), 2));
    }
}

#[test]
fn preserve_agreed_names_and_use_attested_lowercase_for_title_case() {
    for (a, b, expected) in [
        ("AI Claude team.", "The AI Claude Team.", "Claude"),
        ("AI OpenAI team.", "The AI OpenAI team.", "OpenAI"),
        ("AI red team.", "The AI red team.", "red"),
        ("AI Red Team.", "The AI red team.", "red"),
        ("AI red team.", "The AI Red Team.", "red"),
    ] {
        let script = Script {
            checks: [Ok(a), Ok(b)],
            ..Default::default()
        };
        assert_eq!(
            streamed(script, false, "", false),
            (FINAL.replace("writing", expected), 2)
        );
    }
}

#[test]
fn empty_flush_cannot_count_the_final_prediction_as_a_prior_draft() {
    let mut script = Script::default();
    script.drafts[2] = CONFIRMED;
    script.drafts[3] = FINAL;
    let mut engine = Streaming::new(script, false);
    engine.later = None;
    engine.start(0, "", false).unwrap();
    let last = engine.append(0, &[0.; 2 * RATE], false, false).unwrap();
    assert_eq!(last.text, FINAL);
    let result = engine.append(0, &[], true, false).unwrap();
    assert_eq!(result.text, FINAL);
    assert_eq!(result.chunks, 0);
    assert_eq!(engine.model.calls, 0);
}

#[test]
fn unprompted_glossary_retry_cannot_enable_optional_checks() {
    for behind in [true, false] {
        let mut engine = Streaming::new(Script::default(), false);
        engine.later = None;
        engine.start(0, "Remote control, Battery", true).unwrap();
        let retry = engine.append(0, &[0.; FIRST], false, behind).unwrap();
        assert_eq!(retry.chunks, 2);
        assert!(engine.lanes[0].as_ref().unwrap().compound.is_none());
        for _ in 0..5 {
            engine.append(0, &[0.; FIRST], false, false).unwrap();
        }
        let result = engine.append(0, &[], true, false).unwrap();
        assert_eq!(result.text, FINAL);
        assert_eq!(engine.model.calls, 0);
    }
}

#[test]
fn one_second_appends_and_empty_final_flush_use_the_same_audio() {
    let pcm: Vec<_> = (0..3 * RATE)
        .map(|i| i as f32 / (3 * RATE) as f32)
        .collect();
    let mut engine = Streaming::new(Script::default(), false);
    engine.later = None;
    engine.start(0, "", false).unwrap();
    for chunk in pcm.as_chunks::<RATE>().0 {
        let result = engine.append(0, chunk, false, false).unwrap();
        assert_eq!(result.chunks, 2);
    }
    let result = engine.append(0, &[], true, false).unwrap();
    assert_eq!(result.chunks, 2);
    assert_eq!(result.text, CONFIRMED);
}

#[test]
fn disagreement_errors_and_critical_words_never_change_the_caption() {
    for pair in [
        [Ok("The AI research team."), Ok("AI writing team.")],
        [Ok("The AI research team."), Ok("AI safety team.")],
        [Ok("AI OpenAI team."), Ok("AI Openai team.")],
        [Ok("AI openai team."), Ok("AI OpenAI team.")],
        [Ok("The AI research team."), Err("busy")],
        [Err("busy"), Ok("AI research team.")],
        [Ok("AI research model."), Ok("AI research model.")],
        [Ok("The IT research team."), Ok("IT research team.")],
        [Ok("AI two team."), Ok("AI two team.")],
        [Ok("AI Two team."), Ok("AI Two team.")],
        [Ok("AI not team."), Ok("AI not team.")],
    ] {
        let script = Script {
            checks: pair,
            ..Default::default()
        };
        assert_eq!(streamed(script, false, "", false).0, FINAL);
    }
    let mut script = Script::default();
    script.drafts[3] = "Please ask the AI other team.";
    assert_eq!(streamed(script, false, "", false).0, FINAL);
    let mut script = Script::default();
    script.drafts[5] = "AI two team.";
    assert_eq!(streamed(script, false, "", false).0, "AI two team.");
}

#[test]
fn ordinary_phrases_hints_and_backlog_add_no_checks() {
    for (auto, hint, busy) in [
        (false, "", true),
        (true, "", false),
        (false, "Brand", false),
    ] {
        assert_eq!(
            streamed(Script::default(), auto, hint, busy),
            (FINAL.into(), 0)
        );
    }
    for (i, replacement) in [
        (2, "Please ask the AI."),
        (3, "The team is here."),
        (3, "Please ask the AI rating agent."),
        (5, "Please ask the AI Rating Team."),
        (5, "Please ask the AI rating team again."),
        (5, "Please ask the AI writing team at MIT."),
        (5, "Please ask the AI writing agent."),
        (5, "Please ask the IT writing team."),
    ] {
        let mut script = Script::default();
        script.drafts[i] = replacement;
        let expected = script.drafts[5].to_owned();
        assert_eq!(
            streamed(script, false, "", false),
            (expected, 0),
            "{replacement}"
        );
    }
}
