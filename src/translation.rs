//! Context selection, translation review and the local translation worker.
use crate::{
    Event, TranslationCommand,
    captions::{self, ContextTurn, TranslationDiagnostics},
    models::Models,
    sentences,
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{Receiver, Sender},
};

pub(crate) const SAMPLE: &str = "This is the story of a young woman who married an older man for security, but unexpectedly found true love.";

pub(crate) fn translate(
    mut models: Models,
    queue: Receiver<TranslationCommand>,
    events: Sender<Event>,
    active: Arc<AtomicU64>,
) {
    for command in queue {
        match command {
            TranslationCommand::Vocabulary(v) => models.set_user_terms(&v.terms),
            TranslationCommand::Release => models.stop(),
            TranslationCommand::Run { session, mut work } => {
                if active.load(Ordering::Acquire) != session {
                    continue;
                }
                models.set_cancellation(Arc::clone(&active), session);
                let (source, context) = work.as_ref().map_or((SAMPLE, &[][..]), |work| {
                    (work.text.as_str(), work.context.as_slice())
                });
                let (result, diagnostics) = translate_checked(
                    &mut models,
                    source,
                    context,
                    work.as_ref().is_some_and(|work| work.is_final),
                );
                if let Some(work) = work.as_mut() {
                    work.diagnostics = diagnostics;
                }
                if events
                    .send(Event::Translation {
                        session,
                        work,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
            }
        }
    }
    models.stop();
}

pub(crate) fn translate_checked(
    models: &mut Models,
    source: &str,
    context: &[ContextTurn],
    verify_final: bool,
) -> (Result<String, String>, TranslationDiagnostics) {
    let experiment = std::env::var("CUETHREAD_EXPERIMENT_TRANSLATION").unwrap_or_default();
    translate_checked_with(
        source,
        context,
        verify_final,
        &experiment,
        |source, context, review| models.translate_with_review(source, context, review),
    )
}

fn translate_checked_with(
    source: &str,
    recent: &[ContextTurn],
    verify_final: bool,
    experiment: &str,
    mut translate: impl FnMut(&str, &[String], bool) -> Result<String, String>,
) -> (Result<String, String>, TranslationDiagnostics) {
    let context = translation_context(source, recent, verify_final, experiment);
    let english_context: Vec<_> = context.iter().map(|turn| turn.english.clone()).collect();
    let mut diagnostics = TranslationDiagnostics::default();
    let result = (|| {
        let original = translate(source, &english_context, false)?;
        let expects_korean = source
            .split_whitespace()
            .filter(|word| word.starts_with(|c: char| c.is_ascii_alphabetic()))
            .count()
            >= 2;
        let original = if expects_korean {
            korean(Ok(original))?
        } else {
            original
        };
        let echoed = echoes_previous_translation(source, &original, &context);
        diagnostics.echo_detected = echoed;
        let review = verify_final && captions::translation_review(source, &original).is_some();
        if !echoed && !review {
            return Ok(translation_punctuation(source, original, verify_final));
        }
        // A changing draft must not double every preview's inference cost. Its final
        // source gets one normal attempt and at most one corrective request.
        if echoed && !verify_final {
            diagnostics.unresolved_echo = true;
            return Err(captions::CONTEXT_ECHO_REVIEW.into());
        }
        diagnostics.no_context_retry_attempted = echoed;
        let candidate = translate(source, if echoed { &[] } else { &english_context }, review);
        if let Ok(candidate) = candidate
            && (!expects_korean || candidate.chars().any(|c| ('가'..='힣').contains(&c)))
            && captions::translation_review(source, &candidate).is_none()
            && (!echoed || !echoes_previous_translation(source, &candidate, &context))
        {
            diagnostics.no_context_correction_used = echoed;
            return Ok(translation_punctuation(source, candidate, verify_final));
        }
        if echoed {
            diagnostics.unresolved_echo = true;
            Err(captions::CONTEXT_ECHO_REVIEW.into())
        } else {
            Ok(translation_punctuation(source, original, verify_final))
        }
    })();
    (result, diagnostics)
}

fn echoes_previous_translation(source: &str, translated: &str, context: &[ContextTurn]) -> bool {
    if context.is_empty()
        || source.split_whitespace().nth(3).is_none()
        || may_depend_on_previous_turn(source)
    {
        return false;
    }
    fn words(text: &str) -> Vec<&str> {
        text.split_whitespace()
            .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|word| !word.is_empty())
            .collect()
    }
    let current = words(translated);
    if current.len() < 4 {
        return false;
    }
    let source_lower = source.to_ascii_lowercase();
    let source_terms: Vec<_> = source_lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| {
            (word.len() >= 4 || word.chars().any(|c| c.is_ascii_digit()))
                && !sentences::auxiliary(word)
        })
        .collect();
    context
        .iter()
        .filter(|turn| !turn.korean.is_empty())
        .any(|turn| {
            if turn
                .english
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| {
                    source_terms
                        .iter()
                        .any(|term| term.eq_ignore_ascii_case(word))
                })
            {
                return false;
            }
            let prior = words(&turn.korean);
            for left in 0..prior.len().saturating_sub(3) {
                for right in 0..current.len().saturating_sub(3) {
                    let length = prior[left..]
                        .iter()
                        .zip(&current[right..])
                        .take_while(|(a, b)| {
                            a == b && a.chars().any(|c| ('가'..='힣').contains(&c))
                        })
                        .count();
                    if length < 4 {
                        continue;
                    }
                    let shared_ending =
                        left + length == prior.len() && right + length == current.len();
                    let material_outside = length < prior.len() && length < current.len();
                    // Shared trailing endings are weak evidence; an internal passage or
                    // a long copied complete turn is a stronger cross-topic signal.
                    let whole_turn = left == 0 && length == prior.len() && length >= 6;
                    if whole_turn || (!shared_ending && material_outside) {
                        return true;
                    }
                }
            }
            false
        })
}

// Only the selected turns feed both Hy-MT3 and the translation-echo check.
pub(crate) fn translation_context(
    source: &str,
    context: &[ContextTurn],
    is_final: bool,
    experiment: &str,
) -> Vec<ContextTurn> {
    let recent = &context[context.len().saturating_sub(captions::CONTEXT_CANDIDATES)..];
    let legacy = || recent[recent.len().saturating_sub(2)..].to_vec();
    if matches!(experiment, "selective_context" | "semantic_fidelity") {
        return if may_depend_on_previous_turn(source) && !is_standalone_acknowledgment(source) {
            legacy()
        } else {
            Vec::new()
        };
    }
    // A preview may become the final caption without another translation.
    if (is_final && experiment == "source_only")
        || (experiment != "context_baseline" && is_standalone_acknowledgment(source))
    {
        return Vec::new();
    }
    if matches!(experiment, "context_baseline" | "recent_two") {
        return legacy();
    }
    if topic_change(source).is_some() {
        return Vec::new();
    }

    let mut selected = Vec::with_capacity(2);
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
        if selected.len() == 2 {
            break;
        }
    }
    selected.reverse();
    selected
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

fn may_depend_on_previous_turn(source: &str) -> bool {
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

fn is_standalone_acknowledgment(text: &str) -> bool {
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

pub(crate) fn translation_punctuation(source: &str, translated: String, is_final: bool) -> String {
    if is_final && sentences::has_question_ending(source) {
        sentences::with_question_mark(&translated)
    } else {
        translated
    }
}

pub(crate) fn korean(result: Result<String, String>) -> Result<String, String> {
    let text = result?;
    if text.chars().any(|c| ('가'..='힣').contains(&c)) {
        Ok(text)
    } else {
        Err("번역 모델이 한국어 문장을 반환하지 않았습니다.".into())
    }
}

#[cfg(test)]
#[path = "tests/translation.rs"]
mod tests;
