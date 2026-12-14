use super::{
    CONTEXT_ECHO_REVIEW,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_reason: Option<Review>,
    pub echo_detected: bool,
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
        !self.initial_context.is_empty() && missing_duration(source, translated).is_some()
    }
}

pub(super) fn translate_checked_with(
    source: &str,
    recent: &[ContextTurn],
    verify_final: bool,
    experiment: Experiment,
    mut translate: impl FnMut(&str, &[String], bool) -> Result<String, String>,
) -> (Result<String, String>, TranslationDiagnostics) {
    // Preserve a Korean reply verbatim. Mixed turns still need the translator.
    if source.chars().any(|c| ('가'..='힣').contains(&c))
        && !source
            .chars()
            .any(|c| c.is_alphabetic() && !('가'..='힣').contains(&c))
    {
        return (Ok(source.to_owned()), TranslationDiagnostics::default());
    }
    let context = translation_context(source, recent, verify_final, experiment);
    let english_context: Vec<_> = context.iter().map(|turn| turn.english.clone()).collect();
    let mut diagnostics = TranslationDiagnostics {
        initial_context: context,
        ..Default::default()
    };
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
        let context = &diagnostics.initial_context;
        let echoed = echoes_previous_translation(source, &original, context);
        diagnostics.echo_detected = echoed;
        let review = if verify_final {
            translation_review(source, &original)
        } else {
            None
        };
        let omitted = verify_final && diagnostics.context_omits_duration(source, &original);
        if !echoed && review.is_none() && !omitted {
            return Ok(translation_punctuation(source, original, verify_final));
        }
        // A changing draft must not double every preview's inference cost. Its final
        // source gets one normal attempt and at most one corrective request.
        if echoed && !verify_final {
            diagnostics.unresolved_echo = true;
            return Err(CONTEXT_ECHO_REVIEW.into());
        }
        // A single request can address both a factual mismatch and copied context.
        diagnostics.retry_reason = if echoed {
            Some(Review::ContextEcho)
        } else if omitted {
            Some(Review::MissingDuration)
        } else {
            review
        };
        let retry_without_context = echoed || omitted;
        diagnostics.no_context_retry_attempted = retry_without_context;
        let candidate = translate(
            source,
            if retry_without_context {
                &[]
            } else {
                &english_context
            },
            review.is_some(),
        );
        if let Ok(candidate) = candidate
            && (!expects_korean || candidate.chars().any(|c| ('가'..='힣').contains(&c)))
            && translation_review(source, &candidate).is_none()
            && missing_duration(source, &candidate).is_none()
            && !echoes_previous_translation(source, &candidate, context)
        {
            diagnostics.no_context_correction_used = retry_without_context;
            return Ok(translation_punctuation(source, candidate, verify_final));
        }
        diagnostics.unresolved_duration = omitted;
        if echoed {
            diagnostics.unresolved_echo = true;
            Err(CONTEXT_ECHO_REVIEW.into())
        } else {
            Ok(translation_punctuation(source, original, verify_final))
        }
    })();
    (result, diagnostics)
}
