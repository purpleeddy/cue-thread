use crate::{Event, TranslationCommand, models::Models};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{Receiver, Sender},
};

use super::{
    ContextTurn, TranslationDiagnostics, english, is_caption_review, korean_input, retry,
    with_english_input,
};
// Keep the diagnostic sample separate from the latency-sensitive session probe.
const WARMUP: &str = "Thank you.";
pub(crate) const SAMPLE: &str = "This is the story of a young woman who married an older man for security, but unexpectedly found true love.";

pub(crate) fn translate(
    mut models: Models,
    queue: Receiver<TranslationCommand>,
    events: Sender<Event>,
    active: Arc<AtomicU64>,
) {
    let mut loaded_profile = None;
    for command in queue {
        match command {
            TranslationCommand::Vocabulary(v) => models.set_user_terms(&v.terms),
            TranslationCommand::Release => {
                models.stop();
                models.clear_translation_pick();
                loaded_profile = None;
            }
            TranslationCommand::Run {
                session,
                mut work,
                english_target,
                profile,
            } => {
                if active.load(Ordering::Acquire) != session {
                    continue;
                }
                models.set_cancellation(Arc::clone(&active), session);
                let draft = work.as_mut().and_then(|w| w.duration_draft.take());
                let warmup = if english_target {
                    "감사합니다."
                } else {
                    WARMUP
                };
                let (source, context) = work.as_ref().map_or((warmup, &[][..]), |work| {
                    (work.text.as_str(), work.context.as_slice())
                });
                let translate = |models: &mut Models, draft| {
                    if english_target {
                        return translate_for_target(
                            models,
                            source,
                            context,
                            work.as_ref().is_some_and(|w| w.is_final),
                            true,
                        );
                    }
                    translate_work(
                        models,
                        source,
                        context,
                        work.as_ref().is_some_and(|work| work.is_final),
                        work.as_ref().map_or(&[], |w| w.rejected_context.as_slice()),
                        draft,
                    )
                };
                let switched = match &profile {
                    Some(p) if loaded_profile.as_deref() != Some(p.id.as_str()) => {
                        models.select_translation(&p.id, &p.base).map(|()| {
                            loaded_profile = Some(p.id.clone());
                        })
                    }
                    None if loaded_profile.take().is_some() => {
                        models.clear_translation_pick();
                        Ok(())
                    }
                    _ => Ok(()),
                };
                let (mut result, mut diagnostics) = match switched {
                    Ok(()) => translate(&mut models, draft),
                    Err(e) => (Err(e), TranslationDiagnostics::default()),
                };
                // Installation errors and cold-load failures are recoverable.
                // A quality warning still belongs to that caption and model.
                if let Some(profile) = profile
                    && profile.allow_fallback
                    && result
                        .as_ref()
                        .is_err_and(|error| !is_caption_review(error))
                    && active.load(Ordering::Acquire) == session
                    && models
                        .select_translation(&profile.base, &profile.base)
                        .is_ok()
                {
                    loaded_profile = None;
                    let retry = translate(&mut models, None);
                    if retry.0.is_ok() && active.load(Ordering::Acquire) == session {
                        (result, diagnostics) = retry;
                        let _ = events.send(Event::LocalFallback { session, profile });
                    }
                }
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

pub(crate) fn translate_for_target(
    models: &mut Models,
    source: &str,
    context: &[ContextTurn],
    verify_final: bool,
    english_target: bool,
) -> (Result<String, String>, TranslationDiagnostics) {
    if english_target {
        with_english_input(source, |input| {
            english::translate(source, context, verify_final, |background, pass| {
                models.translate_with_review(input, background, &[], pass, true)
            })
        })
    } else {
        translate_checked(models, source, context, verify_final)
    }
}

pub(crate) fn translate_checked(
    models: &mut Models,
    source: &str,
    context: &[ContextTurn],
    verify_final: bool,
) -> (Result<String, String>, TranslationDiagnostics) {
    translate_work(models, source, context, verify_final, &[], None)
}

fn translate_work(
    models: &mut Models,
    source: &str,
    context: &[ContextTurn],
    verify_final: bool,
    rejected: &[String],
    mut draft: Option<String>,
) -> (Result<String, String>, TranslationDiagnostics) {
    let terms = models.translation_terms(source);
    let input = terms.is_empty().then(|| korean_input(source)).flatten();
    retry::translate_excluding(
        source,
        context,
        verify_final,
        models.translation_experiment,
        rejected,
        &terms,
        |source, context, pass| match draft.take() {
            Some(text) => Ok(text),
            None => models.translate_with_review(
                input.as_deref().unwrap_or(source),
                context,
                &terms,
                pass,
                false,
            ),
        },
    )
}
