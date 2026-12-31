pub(crate) use crate::experiments::TranslationMode as Experiment;
use crate::sentences;

pub(crate) const MAX_CONTEXT_GAP_MS: i64 = 15_000;
pub(crate) const CONTEXT_CANDIDATES: usize = 6;
const MAX_SELECTED: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize), serde(deny_unknown_fields))]
pub struct ContextTurn {
    pub english: String,
    pub korean: String,
}

// Only the selected turns feed both Hy-MT3 and the translation-echo check.
pub(crate) fn translation_context(
    source: &str,
    context: &[ContextTurn],
    is_final: bool,
    experiment: Experiment,
) -> Vec<ContextTurn> {
    let recent = &context[context.len().saturating_sub(CONTEXT_CANDIDATES)..];
    let legacy = || recent[recent.len().saturating_sub(MAX_SELECTED)..].to_vec();
    if matches!(
        experiment,
        Experiment::SelectiveContext | Experiment::SemanticFidelity
    ) {
        return if may_depend_on_previous_turn(source) && !is_standalone_acknowledgment(source) {
            legacy()
        } else {
            Vec::new()
        };
    }
    // A preview may become the final caption without another translation.
    if (is_final && experiment == Experiment::SourceOnly)
        || (experiment != Experiment::ContextBaseline && is_standalone_acknowledgment(source))
    {
        return Vec::new();
    }
    if matches!(
        experiment,
        Experiment::ContextBaseline | Experiment::RecentTwo
    ) {
        return legacy();
    }
    // Isolated fillers can copy a previous translation. They may still grow
    // into a clause, so they must not bypass the caption fragment grace period.
    if (experiment == Experiment::Default && discourse_filler(source))
        || topic_change(source).is_some()
    {
        return Vec::new();
    }

    let mut selected = Vec::with_capacity(MAX_SELECTED);
    for (i, turn) in recent.iter().enumerate().rev() {
        if let Some(has_content) = topic_change(&turn.english) {
            if has_content {
                selected.push(turn.clone());
            }
            break;
        }
        // Do not drop replies to questions, or any explicit yes/no or correction.
        let reply = i > 0 && sentences::has_question_ending(&recent[i - 1].english);
        // Keep history selection independent. Removing an interjection from
        // history can pull an older, unrelated statement into the next prompt.
        if !reply && context_filler(&turn.english) {
            continue;
        }
        selected.push(turn.clone());
        if selected.len() == MAX_SELECTED {
            break;
        }
    }
    // Parallel commands can shift "only" from the condition to the new object.
    if !selected.is_empty() {
        exclude_parallel_commands(source, &mut selected);
    }
    selected.reverse();
    selected
}

fn exclude_parallel_commands(source: &str, history: &mut Vec<ContextTurn>) {
    fn parts(text: &str) -> Option<(&str, &str, &str)> {
        let text = text.trim().trim_end_matches('.');
        let (command, condition) = text.split_once(" only if ")?;
        let (verb, object) = command.split_once(" the ")?;
        (!verb.is_empty()
            && verb.bytes().all(|b| b.is_ascii_alphabetic())
            && !object.is_empty()
            && condition.split_whitespace().count() >= 2
            && !text.contains(['?', '!', ',', '.', ';']))
        .then_some((verb, object, condition))
    }

    let lower = source.to_ascii_lowercase();
    if let Some((verb, object, condition)) = parts(&lower)
        && !may_depend_on_previous_turn(source)
    {
        history.retain(|turn| {
            let previous = turn.english.to_ascii_lowercase();
            !parts(&previous).is_some_and(|(action, item, clause)| {
                verb == action && object != item && condition == clause
            })
        });
    }
}

// Some(true) denotes an explicit transition followed by a new topic in this turn.
pub(crate) fn topic_change(text: &str) -> Option<bool> {
    let lower = text.trim().to_ascii_lowercase();
    for marker in [
        "changing the subject",
        "switching gears",
        "on another note",
        "moving on to",
        "let's move on to",
        "let’s move on to",
        "next topic",
    ] {
        if let Some(rest) = lower.strip_prefix(marker)
            && (rest.is_empty()
                || rest.starts_with([',', ':', '.', '!', '?', '—'])
                || (marker.ends_with(" to") && rest.starts_with(' ')))
        {
            return Some(rest.chars().any(char::is_alphanumeric));
        }
    }
    None
}

const BACKCHANNELS: [&str; 4] = ["uh", "um", "uh-huh", "mm-hmm"];

fn discourse_filler(text: &str) -> bool {
    // Compare the entire utterance. In particular, keep question marks.
    let phrase = text
        .trim()
        .trim_end_matches(['.', '!', ',', '…'])
        .trim_end();
    BACKCHANNELS
        .into_iter()
        .chain(["oh", "hmm", "like", "uh huh", "mm hmm"])
        .any(|word| phrase.eq_ignore_ascii_case(word))
}

// Only self-contained turns with a deliberately empty prompt history can
// reuse a previous answer. Keep the exact original casing and punctuation
// as the cache key. In particular "Okay?" is a different speech act.
pub(crate) fn reusable_reply(text: &str) -> bool {
    text.len() <= 32 && (discourse_filler(text) || is_standalone_acknowledgment(text))
}

// Self-contained, polite responses. Bare 네/예 can begin a count or a name,
// so only the model reply cache accepts them, never the early release path.
pub(crate) fn korean_reply(text: &str) -> bool {
    matches!(
        text.strip_suffix(['.', '!']),
        Some(
            "감사합니다"
                | "고맙습니다"
                | "안녕하세요"
                | "알겠습니다"
                | "네, 알겠습니다"
                | "네, 감사합니다"
                | "좋습니다"
                | "반갑습니다"
        )
    )
}

// Called only after the sentence assembler has closed the turn. A single
// terminal mark distinguishes a reply from a trailing hesitation or question.
pub(crate) fn complete_short_reply(text: &str) -> bool {
    let Some(body) = text.strip_suffix(['.', '!']) else {
        return false;
    };
    if body.ends_with(['.', '!', ',', '…', '?']) {
        return false;
    }
    is_standalone_acknowledgment(body)
        || BACKCHANNELS
            .into_iter()
            .chain(["oh", "hmm", "uh huh", "mm hmm"])
            .any(|reply| body.eq_ignore_ascii_case(reply))
}

fn context_filler(text: &str) -> bool {
    let phrase = text
        .trim()
        .trim_end_matches(['.', '!', ','])
        .to_ascii_lowercase();
    BACKCHANNELS.contains(&phrase.as_str())
        || matches!(
            phrase.as_str(),
            "ok" | "okay" | "all right" | "alright" | "i see" | "one moment" | "let me check"
        )
}

pub(super) fn may_depend_on_previous_turn(source: &str) -> bool {
    let lower = source.to_ascii_lowercase().replace('’', "'");
    let mut words = lower
        .split(|ch: char| !ch.is_ascii_alphabetic() && ch != '\'')
        .filter(|word| !word.is_empty());
    let Some(first) = words.next() else {
        return false;
    };
    if matches!(
        first,
        "and" | "but" | "so" | "also" | "because" | "then" | "otherwise" | "which"
    ) {
        return true;
    }
    std::iter::once(first).chain(words).any(|word| {
        let base = word.split('\'').next().unwrap_or(word);
        matches!(
            base,
            "it" | "its"
                | "this"
                | "that"
                | "these"
                | "those"
                | "they"
                | "their"
                | "them"
                | "he"
                | "him"
                | "his"
                | "she"
                | "her"
                | "same"
                | "previous"
                | "former"
                | "latter"
        )
    })
}

pub(crate) fn is_standalone_acknowledgment(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let mut words = lower
        .split(|character: char| character.is_whitespace() || matches!(character, '.' | ',' | '!'))
        .filter(|word| !word.is_empty());
    let acknowledgment =
        |word| matches!(word, "yes" | "yeah" | "okay" | "ok" | "perfect" | "thanks");
    match (words.next(), words.next(), words.next()) {
        (Some("sure"), None, None) => true,
        (Some("thank"), Some("you"), None) => true,
        (Some("good" | "great" | "right"), Some("thank"), Some("you")) => words.next().is_none(),
        (Some(first), second, None) => acknowledgment(first) && second.is_none_or(acknowledgment),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(english: &str) -> ContextTurn {
        ContextTurn {
            english: english.into(),
            korean: String::new(),
        }
    }

    #[test]
    fn isolated_fillers_never_inherit_background() {
        let previous = turn("The meeting starts at noon.");
        let next = turn("We have the agenda.");
        for source in [
            "Oh.", "Hmm.", "Uh-huh.", "Like.", "Uh.", "Um.", "MM-HMM!", "  oh... ", "hmm…",
            "LIKE,", "um", "Uh huh.", "Mm hmm.",
        ] {
            // Fragment assembly still waits for a possible continuation.
            assert!(!is_standalone_acknowledgment(source), "{source}");
            for is_final in [false, true] {
                assert!(
                    translation_context(
                        source,
                        std::slice::from_ref(&previous),
                        is_final,
                        Experiment::Default
                    )
                    .is_empty(),
                    "{source}"
                );
            }
        }
        let history = [previous, turn("Uh huh."), next];
        assert_eq!(
            translation_context("Can we share it?", &history, true, Experiment::Default),
            history[1..]
        );
    }

    #[test]
    fn questions_clauses_and_answers_retain_context() {
        let question = turn("Should I send it?");
        for is_final in [false, true] {
            for source in [
                "Oh?",
                "Hmm？",
                "Like what?",
                "Like, send it today.",
                "Uh, no.",
                "Oh. I see.",
                "Um, at noon.",
                "No.",
                "At noon.",
            ] {
                let history = [turn("The agenda is ready.")];
                assert_eq!(
                    translation_context(source, &history, is_final, Experiment::Default),
                    history,
                    "{source}"
                );
                assert_eq!(
                    translation_context(
                        "Then what?",
                        &[turn(source)],
                        is_final,
                        Experiment::Default
                    ),
                    [turn(source)],
                    "{source}"
                );
            }
            let answer = [question.clone(), turn("Uh-huh.")];
            assert_eq!(
                translation_context("Do it.", &answer, is_final, Experiment::Default),
                answer
            );
        }
    }

    #[test]
    fn filler_filter_leaves_context_experiments_unchanged() {
        let history = [turn("The agenda is ready."), turn("Oh.")];
        for is_final in [false, true] {
            for mode in [Experiment::ContextBaseline, Experiment::RecentTwo] {
                assert_eq!(
                    translation_context("Um.", &history, is_final, mode),
                    history
                );
            }
            for mode in [Experiment::SelectiveContext, Experiment::SemanticFidelity] {
                assert_eq!(
                    translation_context("Send it.", &history, is_final, mode),
                    history
                );
            }
        }
        assert_eq!(
            translation_context("Um.", &history, false, Experiment::SourceOnly),
            history
        );
        assert!(translation_context("Um.", &history, true, Experiment::SourceOnly).is_empty());
    }
}
