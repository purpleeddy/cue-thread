use super::{
    CONTEXT_ECHO_REVIEW, SCRIPT_REVIEW, TranslationPass,
    context::{ContextTurn, Experiment, translation_context},
    korean, translation_punctuation,
    validation::{Review, echoes_previous_translation, missing_duration, translation_review},
};

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct TranslationDiagnostics {
    // Capture the selected turns for preview checks and evaluation fingerprints.
    // Neither the source text nor a previous translation belongs in the trace.
    #[serde(skip)]
    pub initial_context: Vec<ContextTurn>,
    #[serde(skip)]
    pub withheld_context: Vec<ContextTurn>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_reason: Option<Review>,
    pub echo_detected: bool,
    pub script_detected: bool,
    pub no_context_retry_attempted: bool,
    pub no_context_correction_used: bool,
    pub unresolved_echo: bool,
    pub unresolved_duration: bool,
}

impl TranslationDiagnostics {
    pub fn review(&self, source: &str, translated: &str) -> Option<&'static str> {
        translation_review(source, translated)
            .or_else(|| self.unresolved_duration.then_some(Review::MissingDuration))
            .map(Review::message)
    }

    pub(crate) fn context_omits_duration(&self, source: &str, translated: &str) -> bool {
        (!self.initial_context.is_empty() || !self.withheld_context.is_empty())
            && missing_duration(source, translated).is_some()
    }
}

// Keep punctuation shared by Korean and Japanese (e.g. the middle dot)
// out of this check. Han characters and Latin product names are also valid.
fn kana(c: char) -> bool {
    matches!(
        c,
        '\u{3041}'..='\u{3096}'
            | '\u{3099}'..='\u{309f}'
            | '\u{30a1}'..='\u{30fa}'
            | '\u{30fc}'..='\u{30ff}'
            | '\u{31f0}'..='\u{31ff}'
            | '\u{ff66}'..='\u{ff9f}'
            | '\u{1aff0}'..='\u{1afff}'
            | '\u{1b000}'..='\u{1b16f}'
    )
}

fn unexpected_kana(source: &str, text: &str, terms: &[(String, String)]) -> bool {
    if !text.chars().any(kana) {
        return false;
    }
    // Only a complete matched glossary spelling grants an exception. A
    // matching character or a kana string in the background is insufficient.
    let mut remaining = std::borrow::Cow::Borrowed(text);
    for (_, target) in terms {
        if target.chars().any(kana) && remaining.contains(target.as_str()) {
            remaining = std::borrow::Cow::Owned(remaining.replace(target.as_str(), " "));
        }
    }
    let runs = |c: char| !kana(c);
    remaining
        .split(runs)
        .any(|run| !run.is_empty() && !source.split(runs).any(|original| original == run))
}

fn literal_kana_term(source: &str, text: &str, terms: &[(String, String)]) -> bool {
    // A multiword product name may have a kana-only registered spelling.
    // It cannot excuse dropping the rest of a sentence.
    let punctuation = ['.', '?', '!', '。', '？', '！'];
    terms.iter().any(|(key, value)| {
        value.chars().any(kana)
            && key.eq_ignore_ascii_case(source.trim_end_matches(punctuation))
            && value == text.trim_end_matches(punctuation)
    })
}

// Only a complete spelling can be rendered without guessing a separator or
// trusting a model to reproduce each digit. "I" may be a pronoun.
fn spoken_identifier(source: &str) -> Option<String> {
    const DIGITS: [&str; 10] = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    let source = source.trim();
    let mut words = source
        .strip_suffix('.')
        .unwrap_or(source)
        .split_whitespace()
        .peekable();
    let mut code = String::new();
    while let Some(letter) = words
        .next_if(|word| word.len() == 1 && word.as_bytes()[0].is_ascii_uppercase() && *word != "I")
    {
        if code.len() == 5 {
            return None;
        }
        code.push_str(letter);
    }
    let initials = code.len();
    if initials < 2 {
        return None;
    }
    for word in words {
        if code.len() - initials == 8 {
            return None;
        }
        let digit = DIGITS
            .iter()
            .position(|name| word.eq_ignore_ascii_case(name))?;
        code.push(char::from(b'0' + digit as u8));
    }
    if code.len() - initials < 2 {
        return None;
    }
    if source.ends_with('.') {
        code.push('.');
    }
    Some(code)
}

#[cfg(test)]
pub(super) fn translate_checked_with(
    source: &str,
    recent: &[ContextTurn],
    verify_final: bool,
    experiment: Experiment,
    translate: impl FnMut(&str, &[String], TranslationPass) -> Result<String, String>,
) -> (Result<String, String>, TranslationDiagnostics) {
    translate_excluding(
        source,
        recent,
        verify_final,
        experiment,
        &[],
        &[],
        translate,
    )
}

pub(super) fn translate_excluding(
    source: &str,
    recent: &[ContextTurn],
    verify_final: bool,
    experiment: Experiment,
    rejected: &[String],
    terms: &[(String, String)],
    mut translate: impl FnMut(&str, &[String], TranslationPass) -> Result<String, String>,
) -> (Result<String, String>, TranslationDiagnostics) {
    // Preserve a Korean reply verbatim. Mixed turns still need the translator.
    if source.chars().any(|c| ('가'..='힣').contains(&c))
        && !source
            .chars()
            .any(|c| c.is_alphabetic() && !('가'..='힣').contains(&c))
    {
        return (Ok(source.to_owned()), TranslationDiagnostics::default());
    }
    // An unchanged preview may become the final caption without another pass.
    if terms.is_empty()
        && let Some(code) = spoken_identifier(source)
    {
        return (Ok(code), TranslationDiagnostics::default());
    }
    let context = translation_context(source, recent, verify_final, experiment);
    // Keep echo detection independent of the context sent to the model.
    let suppress = !rejected.is_empty() && context.iter().map(|turn| &turn.english).eq(rejected);
    let (context, withheld_context) = if suppress {
        (Vec::new(), context)
    } else {
        (context, Vec::new())
    };
    let english_context: Vec<_> = context.iter().map(|turn| turn.english.clone()).collect();
    let mut diagnostics = TranslationDiagnostics {
        initial_context: context,
        withheld_context,
        ..Default::default()
    };
    let result = (|| {
        let original = translate(source, &english_context, TranslationPass::Standard)?;
        let script = unexpected_kana(source, &original, terms);
        diagnostics.script_detected = script;
        if script && !verify_final {
            return Err(SCRIPT_REVIEW.into());
        }
        let expects_korean = source
            .split_whitespace()
            .filter(|word| word.starts_with(|c: char| c.is_ascii_alphabetic()))
            .count()
            >= 2;
        let original = if expects_korean && !script && !literal_kana_term(source, &original, terms)
        {
            korean(Ok(original))?
        } else {
            original
        };
        let context = if suppress {
            &diagnostics.withheld_context
        } else {
            &diagnostics.initial_context
        };
        let echoed = echoes_previous_translation(source, &original, context);
        diagnostics.echo_detected = echoed;
        let review = if verify_final {
            translation_review(source, &original)
        } else {
            None
        };
        let omitted = verify_final && diagnostics.context_omits_duration(source, &original);
        if !script && !echoed && review.is_none() && !omitted {
            return Ok(translation_punctuation(source, original, verify_final));
        }
        // A changing draft must not double every preview's inference cost. Its final
        // source gets one normal attempt and at most one corrective request.
        if !script && echoed && (!verify_final || suppress) {
            diagnostics.unresolved_echo = true;
            return Err(CONTEXT_ECHO_REVIEW.into());
        }
        // The first pass already ran without context. Repeating the same
        // request cannot restore a missing duration.
        if !script && suppress && omitted && review.is_none() {
            diagnostics.unresolved_duration = true;
            return Ok(translation_punctuation(source, original, verify_final));
        }
        // A single request can address both a factual mismatch and copied context.
        diagnostics.retry_reason = if echoed {
            Some(Review::ContextEcho)
        } else if omitted {
            Some(Review::MissingDuration)
        } else {
            review
        };
        let retry_without_context = script || echoed || omitted;
        diagnostics.no_context_retry_attempted = retry_without_context;
        let candidate = translate(
            source,
            if retry_without_context {
                &[]
            } else {
                &english_context
            },
            if script {
                TranslationPass::Script
            } else if review.is_some() {
                TranslationPass::Review
            } else {
                TranslationPass::Standard
            },
        );
        if let Ok(candidate) = candidate
            && !candidate.trim().is_empty()
            && !unexpected_kana(source, &candidate, terms)
            && ((!expects_korean && !script)
                || candidate.chars().any(|c| ('가'..='힣').contains(&c))
                || literal_kana_term(source, &candidate, terms))
            && translation_review(source, &candidate).is_none()
            && missing_duration(source, &candidate).is_none()
            && !echoes_previous_translation(source, &candidate, context)
        {
            diagnostics.no_context_correction_used = retry_without_context;
            return Ok(translation_punctuation(source, candidate, verify_final));
        }
        diagnostics.unresolved_duration = omitted;
        if script {
            Err(SCRIPT_REVIEW.into())
        } else if echoed {
            diagnostics.unresolved_echo = true;
            Err(CONTEXT_ECHO_REVIEW.into())
        } else {
            Ok(translation_punctuation(source, original, verify_final))
        }
    })();
    (result, diagnostics)
}
