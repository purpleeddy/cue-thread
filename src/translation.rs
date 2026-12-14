//! Context selection, translation review and the local translation worker.
use crate::{Event, TranslationCommand, models::Models, sentences};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{Receiver, Sender},
};

mod context;
mod retry;
mod validation;

pub(crate) use context::{CONTEXT_CANDIDATES, ContextTurn, MAX_CONTEXT_GAP_MS, topic_change};
#[cfg(test)]
pub(crate) use context::{Experiment, translation_context};
pub(crate) use retry::TranslationDiagnostics;
use retry::translate_checked_with;
use validation::Review;
#[cfg(test)]
pub(crate) use validation::translation_review;
pub(crate) use validation::{cardinal, important_numbers};

impl Review {
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::NumberMismatch => "원문과 번역의 숫자 또는 부호가 다릅니다.",
            Self::UnitMismatch => "번역에서 숫자에 해당하는 단위를 확인해 주세요.",
            Self::MissingUnit => "번역에서 원문의 단위가 확인되지 않습니다.",
            Self::MissingNegation => "금지나 부정을 나타내는 표현을 다시 확인하세요.",
            Self::MissingDuration => "번역에서 원문의 기간이나 소요 시간을 확인해 주세요.",
            Self::ContextEcho => {
                "이전 발언의 번역이 반복되어 확인이 필요합니다. 원문을 확인하거나 다시 번역해 주세요."
            }
        }
    }
}

pub(crate) const CONTEXT_ECHO_REVIEW: &str = Review::ContextEcho.message();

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
                let mut draft = work.as_mut().and_then(|w| w.duration_draft.take());
                let (source, context) = work.as_ref().map_or((SAMPLE, &[][..]), |work| {
                    (work.text.as_str(), work.context.as_slice())
                });
                // Reuse the contextual draft as the first pass. Only the
                // corrective, context-free request needs another model call.
                let (result, diagnostics) = translate_checked_with(
                    source,
                    context,
                    work.as_ref().is_some_and(|work| work.is_final),
                    models.translation_experiment,
                    |source, context, review| match draft.take() {
                        Some(text) => Ok(text),
                        None => models.translate_with_review(source, context, review),
                    },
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
    translate_checked_with(
        source,
        context,
        verify_final,
        models.translation_experiment,
        |source, context, review| models.translate_with_review(source, context, review),
    )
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
