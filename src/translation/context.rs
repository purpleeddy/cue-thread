pub(crate) use crate::experiments::TranslationMode as Experiment;
use crate::sentences;

pub(crate) const MAX_CONTEXT_GAP_MS: i64 = 15_000;
pub(crate) const CONTEXT_CANDIDATES: usize = 6;
const MAX_SELECTED: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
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
    if topic_change(source).is_some() {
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

fn context_filler(text: &str) -> bool {
    matches!(
        text.trim()
            .trim_end_matches(['.', '!', ','])
            .to_ascii_lowercase()
            .as_str(),
        "ok" | "okay"
            | "all right"
            | "alright"
            | "i see"
            | "one moment"
            | "let me check"
            | "uh"
            | "um"
            | "uh-huh"
            | "mm-hmm"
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
        (Some("thank"), Some("you"), None) => true,
        (Some("good" | "great" | "right"), Some("thank"), Some("you")) => words.next().is_none(),
        (Some(first), second, None) => acknowledgment(first) && second.is_none_or(acknowledgment),
        _ => false,
    }
}
