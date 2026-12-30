#[cfg(all(feature = "private-cli", target_os = "macos"))]
mod direct;
#[cfg(all(feature = "private-cli", target_os = "macos"))]
pub(crate) use direct::DirectRows;

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::{
    live::InputSource,
    sentences::{
        Finality, Piece, Withdrawal, complete_clause, has_question_ending, korean_ending,
        retains_korean_clause, retracted_predicate, with_question_mark,
    },
    speakers::{Profile, Stage},
    translation::{
        CONTEXT_CANDIDATES, CONTEXT_ECHO_REVIEW, ContextTurn, MAX_CONTEXT_GAP_MS,
        TranslationDiagnostics,
        amount::{direction_preview, pending_scale_direction, scale_conflict},
        cardinal, important_numbers, is_caption_review, measurements_changed,
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PreviewPolicy {
    #[default]
    Baseline,
    Adaptive,
    Responsive,
    Conservative,
}

impl PreviewPolicy {
    fn refresh(self, growing_korean: bool) -> Duration {
        let interval = match self {
            Self::Baseline | Self::Adaptive => PREVIEW_INTERVAL,
            Self::Responsive => Duration::from_millis(350),
            Self::Conservative => UPDATE_INTERVAL,
        };
        if growing_korean {
            interval * 2
        } else {
            interval
        }
    }
}

const PREVIEW_INTERVAL: Duration = Duration::from_millis(550);
const PREVIEW_GROWTH_WORDS: usize = 7;
const LONG_DRAFT_WORDS: usize = 5;
const UPDATE_INTERVAL: Duration = PREVIEW_INTERVAL.saturating_mul(2);
const FRAGMENT_GRACE: Duration = Duration::from_millis(800);
const MAX_CAPTIONS: usize = 8192;
pub(crate) const HISTORY_PAGE: usize = 120;
pub(crate) const HISTORY_STEP: usize = HISTORY_PAGE / 2;
const MAX_PENDING: usize = 12;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AudioEvent {
    Ready,
    Pcm {
        end_ms: i64,
        #[serde(default)]
        peak: u16,
    },
    Progress {
        message: String,
    },
    Error {
        message: String,
        #[serde(default)]
        action: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptionStatus {
    Partial,
    Translating,
    Checking,
    Final,
    Uncertain,
    Untranslated,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MirroredCaption {
    pub id: String,
    pub revision: u64,
    pub source_text: String,
    pub target_text: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub r#final: bool,
    pub speaker_profile: Option<Profile>,
    #[serde(default)]
    pub clear_translation: bool,
}

#[derive(PartialEq)]
pub(crate) struct CaptionSnapshot<T, P> {
    pub id: u64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub source: T,
    pub target: T,
    pub speaker: Option<P>,
    pub microphone: bool,
    pub clear_translation: bool,
    pub done: bool,
}

impl<T, P> CaptionSnapshot<T, P> {
    pub fn map<'a, U, Q>(
        &'a self,
        text: impl Fn(&'a T) -> U,
        profile: impl Fn(&'a P) -> Q,
    ) -> CaptionSnapshot<U, Q> {
        CaptionSnapshot {
            id: self.id,
            start_ms: self.start_ms,
            end_ms: self.end_ms,
            source: text(&self.source),
            target: text(&self.target),
            speaker: self.speaker.as_ref().map(profile),
            microphone: self.microphone,
            clear_translation: self.clear_translation,
            done: self.done,
        }
    }
}

#[derive(Serialize)]
pub struct CaptionView<'a> {
    id: String,
    source: InputSource,
    speaker: Option<&'a Profile>,
    at_ms: i64,
    end_ms: i64,
    english: &'a str,
    korean: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    clear_translation: bool,
    status: CaptionStatus,
    revised: bool,
    reason: &'a str,
    #[cfg(feature = "private-cli")]
    can_review: bool,
    #[cfg(feature = "private-cli")]
    review_version: String,
    #[cfg(feature = "private-cli")]
    reviewed_by: &'a str,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ArchivedCaption {
    pub id: String,
    pub source: InputSource,
    pub speaker: Option<Profile>,
    pub at_ms: i64,
    pub end_ms: i64,
    #[serde(alias = "source_text")]
    pub english: String,
    #[serde(alias = "target_text")]
    pub korean: String,
    pub status: CaptionStatus,
    pub reason: String,
}

#[derive(PartialEq, Eq)]
pub(crate) struct EvaluationCaption<'a> {
    pub id: u64,
    pub source: InputSource,
    speaker: Option<Cow<'a, Profile>>,
    pub start_ms: i64,
    pub end_ms: i64,
    source_ids: Cow<'a, [u64]>,
    pub(crate) final_input: bool,
    pub(crate) local_only_input: bool,
    revision: u64,
    has_translation_source: bool,
    translation_was_final: Option<bool>,
    clear_translation: bool,
    translating: bool,
    pub status: CaptionStatus,
    pub english: Cow<'a, str>,
    pub korean: Cow<'a, str>,
    reason: Cow<'a, str>,
}

impl EvaluationCaption<'_> {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id.to_string(), "source": self.source, "speaker": self.speaker,
            "start_ms": self.start_ms, "end_ms": self.end_ms,
            "source_ids": self.source_ids.iter().map(u64::to_string).collect::<Vec<_>>(),
            "final_input": self.final_input, "local_only_input": self.local_only_input,
            "revision": self.revision,
            "has_translation_source": self.has_translation_source,
            "translation_was_final": self.translation_was_final,
            "clear_translation": self.clear_translation,
            "translating": self.translating, "status": self.status,
            "english": self.english, "korean": self.korean, "reason": self.reason,
        })
    }

    pub fn into_owned(self) -> EvaluationCaption<'static> {
        EvaluationCaption {
            speaker: self.speaker.map(|profile| Cow::Owned(profile.into_owned())),
            source_ids: Cow::Owned(self.source_ids.into_owned()),
            english: Cow::Owned(self.english.into_owned()),
            korean: Cow::Owned(self.korean.into_owned()),
            reason: Cow::Owned(self.reason.into_owned()),
            ..self
        }
    }
}

#[derive(PartialEq, Eq)]
pub(crate) enum TranslationUpdate {
    Ignored,
    Changed,
    Confirmed,
}

#[derive(Clone)]
pub struct Work {
    pub id: u64,
    pub onset_ms: i64,
    pub revision: u64,
    pub text: String,
    pub is_final: bool,
    pub context: Vec<ContextTurn>,
    pub diagnostics: TranslationDiagnostics,
    pub duration_draft: Option<String>,
    pub rejected_context: Vec<String>,
}

// Queue timing belongs to the event loop, not the model worker.
pub(crate) struct TranslationDispatch {
    pub id: u64,
    pub revision: u64,
    pub is_final: bool,
    pub source_bytes: usize,
    pub context_turns: usize,
    pub first_candidate_age: Duration,
    pub candidate_age: Duration,
    pub eligible_wait: Duration,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Check {
    None,
    Waiting,
    #[cfg_attr(not(test), allow(dead_code))]
    Active,
    #[cfg(test)]
    Verified,
    Unresolved,
}

#[cfg(feature = "private-cli")]
#[derive(Clone, Copy, PartialEq, Eq)]
struct SourceRevision {
    id: u64,
    version: u64,
    onset_ms: i64,
}

#[cfg(feature = "private-cli")]
pub(crate) struct ReviewLine {
    source: SourceRevision,
    pub english: String,
}

#[cfg(feature = "private-cli")]
impl ReviewLine {
    pub(crate) fn id(&self) -> u64 {
        self.source.id
    }
}

// Only the live, consented route holds work back from the device translator.
// The queue never owns a second copy of the English line or a CLI job.
#[cfg(feature = "private-cli")]
#[derive(PartialEq, Eq)]
struct AutomaticRoute {
    from_ms: i64,
    pending: Option<SourceRevision>,
}

#[cfg(feature = "private-cli")]
impl AutomaticRoute {
    fn handles(&self, caption: &Caption) -> bool {
        if caption.finality.is_final() {
            self.pending == Some(caption.source_revision())
        } else {
            // Wait for the recognizer to finish. Never send a draft to the CLI.
            !caption.automatic_closed
                && caption.onset_ms >= self.from_ms
                && caption.external_english()
        }
    }
}

struct Caption {
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    direct: bool,
    english_target: bool,
    #[cfg(feature = "private-cli")]
    review_version: u64,
    #[cfg(feature = "private-cli")]
    reviewed_by: String,
    #[cfg(feature = "private-cli")]
    // This line either predates consent or has already had its one automatic attempt.
    automatic_closed: bool,
    id: u64,
    source: InputSource,
    source_ids: Vec<u64>,
    speaker: Option<Profile>,
    speaker_stage: Option<Stage>,
    speaker_pending: bool,
    speaker_filled: bool,
    // Corrections can move the visible start later. Consent and model boundaries cannot.
    onset_ms: i64,
    start_ms: i64,
    end_ms: i64,
    english: String,
    display_source: Option<String>,
    alternatives: Vec<String>,
    korean: String,
    discard_cached_translation: bool,
    translated_source: String,
    translated_as_final: bool,
    pause_after_preview: bool,
    preview_omits_duration: bool,
    rejected_context: Vec<String>,
    preview_text: String,
    preview_invalidated: bool,
    // Only the generated request has an ellipsis. Keep it out of the transcript.
    introductory_preview: Option<Box<str>>,
    first_candidate: Option<Instant>,
    candidate_since: Instant,
    next_preview: Instant,
    ready_after: Instant,
    unchanged_since: Instant,
    finality: Finality,
    revised: bool,
    risk_changed: bool,
    revision: u64,
    translating: bool,
    in_flight_source: String,
    retry_requested: bool,
    failed: bool,
    failure_reason: String,
    needs_review: bool,
    check: Check,
    check_source: String,
    check_reason: String,
    joined_fragment: bool,
    qwen_available: bool,
}

impl Caption {
    fn draft(
        source: InputSource,
        id: u64,
        start_ms: i64,
        end_ms: i64,
        qwen_available: bool,
        now: Instant,
    ) -> Self {
        Self {
            #[cfg(feature = "private-cli")]
            review_version: 0,
            #[cfg(all(feature = "private-cli", target_os = "macos"))]
            direct: false,
            english_target: false,
            #[cfg(feature = "private-cli")]
            reviewed_by: String::new(),
            #[cfg(feature = "private-cli")]
            automatic_closed: false,
            id,
            source,
            source_ids: vec![id],
            speaker: None,
            speaker_stage: None,
            speaker_pending: false,
            speaker_filled: false,
            onset_ms: start_ms,
            start_ms,
            end_ms,
            english: String::new(),
            display_source: None,
            alternatives: Vec::new(),
            korean: String::new(),
            discard_cached_translation: false,
            translated_source: String::new(),
            translated_as_final: false,
            pause_after_preview: false,
            preview_omits_duration: false,
            rejected_context: Vec::new(),
            preview_text: String::new(),
            preview_invalidated: false,
            introductory_preview: None,
            first_candidate: None,
            candidate_since: now,
            next_preview: now + Duration::from_millis(160),
            ready_after: now,
            unchanged_since: now,
            finality: Finality::Draft,
            revised: false,
            risk_changed: false,
            revision: 0,
            translating: false,
            in_flight_source: String::new(),
            retry_requested: false,
            failed: false,
            failure_reason: String::new(),
            needs_review: false,
            check: Check::None,
            check_source: String::new(),
            check_reason: String::new(),
            joined_fragment: false,
            qwen_available,
        }
    }

    fn set_source(&mut self, text: &str) {
        if !self.translated_source.is_empty() && !self.korean.is_empty() {
            self.discard_cached_translation = measurements_changed(&self.translated_source, text);
        }
        self.english = text.to_owned();
        self.display_source = if self.english_target {
            crate::translation::display_source(text)
        } else {
            None
        };
    }

    // Retain the prior result for revision tracking and same-source retries.
    // Never pair an obsolete quantity with a corrected source on screen.
    fn visible_translation(&self) -> &str {
        if self.discard_cached_translation {
            ""
        } else {
            &self.korean
        }
    }

    fn archive(&self) -> ArchivedCaption {
        let view = self.view();
        // Save only a visible translation of the exact final source.
        let current = self.finality.is_final()
            && !self.discard_cached_translation
            && self.translated_source == self.english;
        // Recording checkpoints can run before the final speaker reply.
        let settled = self.finality.is_final()
            && !self.speaker_pending
            && self.speaker_stage != Some(Stage::Preview);
        ArchivedCaption {
            id: view.id,
            source: self.source,
            speaker: if settled { self.speaker.clone() } else { None },
            at_ms: self.start_ms,
            end_ms: self.end_ms,
            english: self.english.clone(),
            korean: if current {
                self.korean.clone()
            } else {
                String::new()
            },
            status: if current {
                view.status
            } else {
                CaptionStatus::Untranslated
            },
            reason: view.reason.to_owned(),
        }
    }

    fn pending(&self, now: Instant) -> bool {
        self.awaits_translation() && self.translation_ready(now)
    }

    fn ready_at(&self) -> Instant {
        if self.finality.is_final() {
            self.ready_after
        } else {
            self.ready_after.max(self.next_preview)
        }
    }

    fn translation_ready(&self, now: Instant) -> bool {
        now >= self.ready_at()
    }

    fn translation_pending(&self) -> bool {
        self.translating || self.awaits_translation()
    }

    fn awaits_translation(&self) -> bool {
        let candidate = self.candidate();
        !self.translating
            && !self.failed
            && !candidate.is_empty()
            && (self.translated_source != candidate || self.retry_requested)
    }

    fn candidate(&self) -> &str {
        if self.finality.is_final() {
            &self.english
        } else {
            &self.preview_text
        }
    }

    fn is_confirmed_question(&self, source: &str) -> bool {
        self.finality.is_final() && self.english == source && has_question_ending(source)
    }

    fn discard_stale_review(&mut self, next: &str) {
        // Keep the last readable text, but don't certify a rejected
        // translation if ASR retracts an edit, even a hidden one.
        if (self.needs_review || self.retry_requested)
            && self.translated_source == self.candidate()
            && next != self.candidate()
        {
            self.discard_cached_translation |= measurements_changed(&self.translated_source, "");
            self.translated_source.clear();
        }
    }

    fn cancel_superseded(&mut self) {
        self.translating = false;
        self.in_flight_source.clear();
        self.retry_requested = false;
        self.rejected_context.clear();
        self.revision += 1;
        self.failed = false;
        self.needs_review = false;
        self.failure_reason.clear();
        self.check = Check::None;
        self.check_source.clear();
        self.check_reason.clear();
    }

    fn retract_translation(&mut self) {
        self.translated_source.clear();
        self.translated_as_final = false;
        self.korean.clear();
        self.discard_cached_translation = true;
    }

    fn is_lead(&self, source: &str) -> bool {
        self.introductory_preview.as_deref() == Some(source)
    }

    fn provisional_korean(&self, source: &str) -> bool {
        is_topic_preview(source) || self.is_lead(source)
    }

    fn retract_lead(&mut self, text: &str) {
        let Some(request) = self.introductory_preview.as_deref() else {
            return;
        };
        let lead = request.trim_end_matches('.');
        let visible = self.translated_source == request;
        if retains_lead(lead, text, visible) {
            return;
        }
        let active = self.in_flight_source == request;
        if self.preview_text == request {
            self.preview_text.clear();
        }
        self.introductory_preview = None;
        if active {
            self.cancel_superseded();
        }
        if visible {
            self.retract_translation();
        }
    }

    fn coalesce_preview(&self, now: Instant) -> bool {
        if self.finality.is_final()
            || self.korean.is_empty()
            || self.pause_after_preview
            || (self.english_target && self.provisional_korean(&self.translated_source))
            || (!self.english_target && direction_preview(&self.translated_source))
            || now >= self.next_preview + UPDATE_INTERVAL
            || !source_prefix(&self.translated_source, &self.preview_text)
        {
            return false;
        }
        // A Korean predicate often supplies the meaning missing from the
        // prefix. Refresh the full draft at normal spacing, without treating
        // ASR punctuation as confirmation or releasing a withheld suffix.
        if self.english_target
            && self.preview_text == self.english
            && (self.english.ends_with("습니다.") || self.english.ends_with("합니다."))
        {
            return false;
        }
        let translated_words = self.translated_source.split_whitespace().count();
        // A second sentence after a short translated clause may refresh
        // sooner. An early full stop that disappears as speech continues
        // is not a new sentence.
        if translated_words < LONG_DRAFT_WORDS
            && self.translated_source.ends_with(['.', '?', '!'])
            && self.preview_text.starts_with(&self.translated_source)
            && now >= self.next_preview + PREVIEW_INTERVAL
        {
            return false;
        }
        // Refresh a long prefix less often. Do not defer a new number,
        // negation, or correction just because the edit is short.
        let mut added = self.preview_text.split_whitespace().skip(translated_words);
        if added.clone().nth(PREVIEW_GROWTH_WORDS - 1).is_some() {
            return false;
        }
        !added.any(|word| !important_words(word).is_empty())
    }

    fn can_apply_translation(&self, work: &Work) -> bool {
        self.id == work.id
            && self.revision == work.revision
            && source_prefix(&work.text, &self.english)
            && !measurements_changed(&work.text, &self.english)
            // A corrected source can need a shorter result. Keep the longer
            // result when both still apply to the restored source.
            && (self.discard_cached_translation
                || !source_prefix(&self.translated_source, &self.english)
                || !source_prefix(&work.text, &self.translated_source)
                || source_prefix(&self.translated_source, &work.text))
    }

    fn refresh_check(&mut self) {
        let source = self.candidate().to_string();
        if !self.qwen_available {
            self.check = Check::None;
            self.check_source.clear();
            self.check_reason.clear();
            return;
        }
        let isolated_fragment = self.finality.is_final()
            && !self.joined_fragment
            && self.english.split_whitespace().count() == 1
            && self.english.chars().next().is_some_and(char::is_lowercase);
        if isolated_fragment {
            self.check = Check::Unresolved;
            self.check_source = source;
            self.check_reason = "짧은 확정 조각의 앞 문맥은 후속 입력으로 확인해야 합니다.".into();
            return;
        }
        let needs_check = self.risk_changed || risky(&source) || self.joined_fragment;
        if source.is_empty() || !needs_check {
            self.check = Check::None;
            self.check_source.clear();
            self.check_reason.clear();
            return;
        }
        // Finish a still-valid prefix check before checking a longer candidate.
        if self.check_source == source
            || (matches!(self.check, Check::Waiting | Check::Active)
                && source_prefix(&self.check_source, &self.english))
        {
            return;
        }
        self.check_source = source;
        self.check = if self.qwen_available {
            Check::Waiting
        } else {
            Check::Unresolved
        };
        self.check_reason = if self.joined_fragment && !self.qwen_available {
            "시간·문자가 일치하는 확정 조각을 연결했습니다. 원음 재확인 모델이 없어 앞부분은 후속 입력으로 확인해야 합니다.".into()
        } else if self.joined_fragment {
            "시간 범위와 문자가 일치하는 확정 조각을 연결했습니다. 앞부분의 원음 확인이 필요합니다."
                .into()
        } else if !self.qwen_available {
            "원음 재확인 모델을 사용할 수 없어 숫자·부정·고유명사 등의 표현을 확인하지 못했습니다."
                .into()
        } else {
            "숫자·부정·고유명사 등의 표현을 원음과 재확인하고 있습니다.".into()
        };
    }

    fn status(&self) -> CaptionStatus {
        match self.check {
            _ if self.failed && self.needs_review => CaptionStatus::Uncertain,
            _ if self.failed => CaptionStatus::Untranslated,
            Check::Unresolved => CaptionStatus::Uncertain,
            Check::Waiting | Check::Active if !self.korean.is_empty() => CaptionStatus::Checking,
            _ if self.translating => CaptionStatus::Translating,
            _ if self.finality.is_final()
                && self.english == self.translated_source
                && !self.retry_requested =>
            {
                CaptionStatus::Final
            }
            _ if self.finality.is_final() => CaptionStatus::Translating,
            _ => CaptionStatus::Partial,
        }
    }

    fn reason(&self) -> &str {
        if self.failed {
            &self.failure_reason
        } else {
            &self.check_reason
        }
    }

    #[cfg(feature = "private-cli")]
    fn source_changed(&mut self) {
        // A caption ID may recur in another meeting, and an extension of
        // the same sentence need not invalidate local translation previews.
        // Give each displayed source a distinct process-wide review token.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.review_version = NEXT.fetch_add(1, Ordering::Relaxed);
        self.reviewed_by.clear();
    }

    #[cfg(feature = "private-cli")]
    fn can_review(&self) -> bool {
        self.finality == Finality::Confirmed && self.external_english()
    }

    #[cfg(feature = "private-cli")]
    fn external_english(&self) -> bool {
        !self.english_target
            && self.english.len() <= 4096
            && self.english.bytes().any(|c| c.is_ascii_alphabetic())
            && !self
                .english
                .chars()
                .any(|c| c.is_alphabetic() && !c.is_ascii())
    }

    #[cfg(feature = "private-cli")]
    fn source_revision(&self) -> SourceRevision {
        // Local retries have their own generation. They can race with a
        // manual review without changing the English the user approved.
        SourceRevision {
            id: self.id,
            version: self.review_version,
            onset_ms: self.onset_ms,
        }
    }

    #[cfg(feature = "private-cli")]
    fn review_line(&self) -> ReviewLine {
        ReviewLine {
            source: self.source_revision(),
            english: self.english.clone(),
        }
    }

    #[cfg(feature = "private-cli")]
    fn matches_review(&self, line: &ReviewLine) -> bool {
        self.source_revision() == line.source && self.can_review() && self.english == line.english
    }

    fn view(&self) -> CaptionView<'_> {
        CaptionView {
            id: self.id.to_string(),
            source: self.source,
            speaker: self.speaker.as_ref(),
            at_ms: self.start_ms,
            end_ms: self.end_ms,
            english: self.display_source.as_deref().unwrap_or(&self.english),
            korean: self.visible_translation(),
            // A withdrawal or ASR correction can reuse a display ID. Keep clearing
            // the cached draft even if the first UI update is skipped.
            clear_translation: self.discard_cached_translation,
            status: self.status(),
            revised: self.revised,
            reason: self.reason(),
            #[cfg(feature = "private-cli")]
            can_review: self.can_review(),
            #[cfg(feature = "private-cli")]
            review_version: self.review_version.to_string(),
            #[cfg(feature = "private-cli")]
            reviewed_by: &self.reviewed_by,
        }
    }
}

#[derive(Default)]
pub struct Captions {
    pub(crate) english_target: bool,
    pub(crate) whisper_leads: bool,
    entries: Vec<Caption>,
    history_order: OnceCell<Vec<usize>>,
    // Lower bound for local work. A correction or retry can move this back.
    translation_start: usize,
    service_failure: Cell<Option<usize>>,
    #[cfg(feature = "private-cli")]
    automatic_route: Option<AutomaticRoute>,
    evicted_archive: Vec<ArchivedCaption>,
    page_anchor: Option<u64>,
    evicted: u32,
    translation_omitted: u32,
    preview_skipped: u32,
    pub dropped: u32,
}

#[derive(Serialize)]
pub struct HistoryView {
    older_count: usize,
    newer_count: usize,
    evicted: u32,
    translation_omitted: u32,
    preview_skipped: u32,
    following: bool,
}

pub enum HistoryAction {
    Older,
    Newer,
    Pause,
    Latest,
}

impl Captions {
    pub(crate) fn was_evicted(&self, id: u64) -> bool {
        let id = id.to_string();
        self.evicted_archive.iter().any(|row| row.id == id)
    }

    pub(crate) fn withdraw(
        &mut self,
        source: InputSource,
        withdrawal: &Withdrawal,
        now: Instant,
    ) -> bool {
        let id = withdrawal.id;
        let Some(index) = self
            .entries
            .iter()
            .position(|caption| caption.source_ids.contains(&id))
        else {
            // An unfinished prefix may never have been published.
            return withdrawal.replacement.is_some();
        };
        let caption = &mut self.entries[index];
        if caption.source != source || caption.finality.is_final() || caption.id != id {
            return false;
        }
        self.history_order.take();
        if let Some(piece) = &withdrawal.replacement {
            // Keep its position and consent boundary, but discard all work
            // derived from the rejected text or its longer audio range.
            *caption = Caption {
                revision: caption.revision + 1,
                onset_ms: caption.onset_ms,
                #[cfg(feature = "private-cli")]
                automatic_closed: caption.automatic_closed,
                discard_cached_translation: true,
                ..Caption::draft(
                    source,
                    id,
                    piece.start_ms,
                    piece.end_ms,
                    caption.qwen_available,
                    now,
                )
            };
        } else {
            if self.page_anchor == Some(id) {
                let key = (caption.start_ms, id);
                self.page_anchor = self
                    .entries
                    .iter()
                    .map(|row| (row.start_ms, row.id))
                    .filter(|&candidate| candidate < key)
                    .max()
                    .map(|(_, id)| id);
            }
            self.entries.remove(index);
            if index < self.translation_start {
                self.translation_start -= 1;
            }
        }
        true
    }

    pub fn has_archive_content(&self) -> bool {
        !self.entries.is_empty() || !self.evicted_archive.is_empty()
    }

    pub fn archive(&self) -> Vec<ArchivedCaption> {
        let mut saved = self.evicted_archive.clone();
        saved.extend(self.entries.iter().map(Caption::archive));
        saved.sort_by_key(|row| (row.at_ms, row.id.parse::<u64>().unwrap_or(0)));
        saved
    }

    // The view reads fresh caption text, status and speakers on every update.
    // Cache only the permutation. Invalidate it on membership or timing changes.
    fn ordered_indices(&self) -> &[usize] {
        self.history_order.get_or_init(|| {
            let mut order: Vec<_> = (0..self.entries.len()).collect();
            order.sort_unstable_by_key(|&i| self.order_key(i));
            order
        })
    }

    fn order_key(&self, index: usize) -> (i64, u64) {
        let caption = &self.entries[index];
        (caption.start_ms, caption.id)
    }

    fn page_end(&self, order: &[usize]) -> usize {
        self.page_anchor.map_or(order.len(), |anchor| {
            order
                .iter()
                .rposition(|&i| self.entries[i].id == anchor)
                .map_or_else(|| order.len().min(HISTORY_PAGE), |position| position + 1)
        })
    }

    pub fn navigate(&mut self, action: HistoryAction) {
        if matches!(action, HistoryAction::Latest) {
            self.page_anchor = None;
            return;
        }
        let order = self.ordered_indices();
        let end = self.page_end(order);
        let end = match action {
            HistoryAction::Older => end
                .saturating_sub(HISTORY_STEP)
                .max(order.len().min(HISTORY_PAGE)),
            HistoryAction::Newer => (end + HISTORY_STEP).min(order.len()),
            _ => end,
        };
        self.page_anchor = end.checked_sub(1).map(|i| self.entries[order[i]].id);
    }

    #[cfg(target_os = "macos")]
    pub fn seek(&mut self, ms: u64) {
        if self.entries.len() <= HISTORY_PAGE {
            return;
        }
        let order = self.ordered_indices();
        let index = order
            .partition_point(|&i| self.entries[i].start_ms <= ms as i64)
            .saturating_sub(1);
        let end = self.page_end(order);
        if index < end.saturating_sub(HISTORY_PAGE) || index >= end {
            let next = (index + HISTORY_STEP).clamp(HISTORY_PAGE, order.len());
            self.page_anchor = Some(self.entries[order[next - 1]].id);
        }
    }

    pub(crate) fn recent(
        &self,
        since: Option<i64>,
    ) -> impl Iterator<Item = CaptionSnapshot<&str, &Profile>> {
        self.entries
            .iter()
            .rev()
            .take(HISTORY_PAGE)
            .filter(move |caption| since.is_none_or(|ms| caption.onset_ms >= ms))
            .rev()
            .map(|caption| CaptionSnapshot {
                id: caption.id,
                start_ms: caption.start_ms,
                end_ms: caption.end_ms,
                source: caption
                    .display_source
                    .as_deref()
                    .unwrap_or(&caption.english),
                target: caption.visible_translation(),
                speaker: caption.speaker.as_ref(),
                microphone: caption.source == InputSource::Microphone,
                clear_translation: caption.discard_cached_translation,
                done: matches!(
                    caption.status(),
                    CaptionStatus::Final | CaptionStatus::Uncertain | CaptionStatus::Untranslated
                ),
            })
    }

    pub(crate) fn mirror(&mut self, id: u64, line: MirroredCaption) -> bool {
        let mut caption = Caption::draft(
            InputSource::System,
            id,
            line.start_ms,
            line.end_ms,
            false,
            Instant::now(),
        );
        caption.english = line.source_text;
        caption.korean = line.target_text;
        caption.speaker = line.speaker_profile;
        caption.discard_cached_translation = line.clear_translation && caption.korean.is_empty();
        caption.revision = line.revision;
        if line.r#final {
            caption.finality = Finality::Confirmed;
            caption.translated_source.clone_from(&caption.english);
        }
        if let Some(previous) = self.entries.iter_mut().find(|entry| entry.id == id) {
            if previous.revision >= caption.revision
                || previous.finality.is_final() && !line.r#final
            {
                return false;
            }
            *previous = caption;
        } else {
            if self.entries.len() >= MAX_CAPTIONS {
                return false;
            }
            self.entries.push(caption);
        }
        self.history_order.take();
        true
    }

    pub fn history_page(&self) -> (Vec<CaptionView<'_>>, HistoryView) {
        let order = self.ordered_indices();
        let end = self.page_end(order);
        let start = end.saturating_sub(HISTORY_PAGE);
        let page = order[start..end]
            .iter()
            .map(|&i| self.entries[i].view())
            .collect();
        let summary = HistoryView {
            older_count: start,
            newer_count: order.len() - end,
            evicted: self.evicted,
            translation_omitted: self.translation_omitted,
            preview_skipped: self.preview_skipped,
            following: self.page_anchor.is_none(),
        };
        (page, summary)
    }

    #[cfg(test)]
    pub fn views(&self) -> Vec<CaptionView<'_>> {
        let mut views: Vec<_> = self.entries.iter().map(Caption::view).collect();
        views.sort_by_key(|view| view.at_ms);
        views
    }

    pub fn evaluation_snapshot(&self) -> impl Iterator<Item = EvaluationCaption<'_>> {
        self.entries.iter().map(|caption| EvaluationCaption {
            id: caption.id,
            source: caption.source,
            speaker: caption.speaker.as_ref().map(Cow::Borrowed),
            start_ms: caption.start_ms,
            end_ms: caption.end_ms,
            source_ids: Cow::Borrowed(&caption.source_ids),
            final_input: caption.finality.is_final(),
            local_only_input: caption.finality == Finality::LocalOnly,
            revision: caption.revision,
            has_translation_source: !caption.candidate().is_empty(),
            translation_was_final: (!caption.visible_translation().is_empty())
                .then_some(caption.translated_as_final),
            clear_translation: caption.discard_cached_translation,
            translating: caption.translating,
            status: caption.status(),
            english: Cow::Borrowed(&caption.english),
            korean: Cow::Borrowed(caption.visible_translation()),
            reason: Cow::Borrowed(caption.reason()),
        })
    }

    pub(crate) fn final_waiting(&self) -> bool {
        self.entries
            .iter()
            .skip(self.translation_start)
            .any(|caption| {
                caption.finality.is_final() && !caption.translating && caption.awaits_translation()
            })
    }

    pub(crate) fn has_speaker_labels(&self) -> bool {
        self.entries.iter().any(|line| line.speaker.is_some())
    }

    /// Count translated speech once across both inputs, excluding idle gaps,
    /// withdrawn drafts, rejected results and same-language replies.
    pub(crate) fn translated_duration(&self, inputs: u8) -> Duration {
        // A joined caption may span a pause. Credit at most one ASR window.
        const MAX_CREDIT_MS: i64 = 12_000;
        let mut through = [0; 3];
        let mut total = [0; 3];
        for &i in self.ordered_indices() {
            let line = &self.entries[i];
            let punctuation = |c: char| !c.is_alphanumeric();
            if line.finality != Finality::Confirmed
                || line.status() != CaptionStatus::Final
                || !line.korean.contains(char::is_alphabetic)
                || line
                    .english
                    .trim_matches(punctuation)
                    .eq_ignore_ascii_case(line.korean.trim_matches(punctuation))
            {
                continue;
            }
            let end = line.end_ms.min(line.start_ms.saturating_add(MAX_CREDIT_MS));
            // Track the union and each input independently, including overlaps.
            for lane in [0, line.source.index() + 1] {
                let start = line.start_ms.max(through[lane]);
                if end > start {
                    total[lane] += end - start;
                    through[lane] = end;
                }
            }
        }
        let [speech, system, mic] = total;
        // An armed push-to-talk microphone may never have carried speech.
        if inputs > 1 && system.min(mic) < 10_000.max(speech / 20) {
            return Duration::ZERO;
        }
        Duration::from_millis(speech as u64)
    }

    pub fn awaiting_final_translation(&self) -> bool {
        self.entries
            .iter()
            .rev()
            .any(|c| c.finality == Finality::Confirmed && c.translation_pending())
    }

    pub fn evaluation_pending(&self) -> (usize, usize) {
        let translation = self
            .entries
            .iter()
            .filter(|caption| caption.translation_pending())
            .count();
        (
            translation,
            self.entries
                .iter()
                .filter(|caption| caption.speaker_pending)
                .count(),
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn ingest(
        &mut self,
        id: u64,
        start_ms: i64,
        end_ms: i64,
        is_final: bool,
        text: &str,
        alternatives: Vec<String>,
        qwen_available: bool,
        now: Instant,
    ) {
        self.ingest_from(
            InputSource::System,
            id,
            start_ms,
            end_ms,
            is_final,
            text,
            alternatives,
            qwen_available,
            now,
        );
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn ingest_from(
        &mut self,
        source: InputSource,
        id: u64,
        start_ms: i64,
        end_ms: i64,
        is_final: bool,
        text: &str,
        alternatives: Vec<String>,
        qwen_available: bool,
        now: Instant,
    ) {
        self.ingest_piece(
            source,
            &Piece {
                id,
                start_ms,
                end_ms,
                finality: Finality::from_asr(is_final),
                text: text.to_owned(),
            },
            alternatives,
            qwen_available,
            now,
        );
    }

    fn append(&mut self, caption: Caption) -> usize {
        if self.entries.len() >= MAX_CAPTIONS {
            let evicted = self.entries.remove(0);
            self.translation_start = self.translation_start.saturating_sub(1);
            self.history_order.take();
            if evicted.finality.is_final() && evicted.translated_source != evicted.english {
                self.translation_omitted += 1;
            }
            self.evicted_archive.push(evicted.archive());
            self.dropped += 1;
            self.evicted += 1;
        }
        let (start_ms, id) = (caption.start_ms, caption.id);
        self.entries.push(caption);
        let next = self.entries.len() - 1;
        // Usually append. A delayed packet from the other channel can
        // belong earlier in the same timeline.
        if let Some(order) = self.history_order.get_mut() {
            let at = order.partition_point(|&i| {
                let c = &self.entries[i];
                (c.start_ms, c.id) < (start_ms, id)
            });
            order.insert(at, next);
        }
        next
    }

    pub fn ingest_piece(
        &mut self,
        source: InputSource,
        piece: &Piece,
        alternatives: Vec<String>,
        qwen_available: bool,
        now: Instant,
    ) {
        let (id, start_ms, end_ms) = (piece.id, piece.start_ms, piece.end_ms);
        let is_final = piece.finality.is_final();
        let text = piece.text.trim();
        if text.is_empty() || end_ms < start_ms {
            return;
        }
        let mut index = self
            .entries
            .iter()
            .rposition(|caption| caption.source_ids.contains(&id));
        // Some recognizers finalize only a suffix. Match within the same input.
        let merged = if is_final {
            index
                .or_else(|| {
                    self.entries
                        .iter()
                        .rposition(|caption| caption.source == source)
                })
                .and_then(|candidate| {
                    merge_final_suffix(&self.entries[candidate], start_ms, end_ms, text)
                        .map(|text| (candidate, text))
                })
        } else {
            None
        };
        if let Some((candidate, _)) = &merged {
            index = Some(*candidate);
            if !self.entries[*candidate].source_ids.contains(&id) {
                self.entries[*candidate].source_ids.push(id);
            }
        }
        let joined_fragment = merged.is_some();
        let text = merged.as_ref().map_or(text, |(_, merged)| merged.as_str());
        if index.is_none() {
            index = Some(self.append(Caption::draft(
                source,
                id,
                start_ms,
                end_ms,
                qwen_available,
                now,
            )));
        }
        let index = index.unwrap();
        let caption = &mut self.entries[index];
        caption.english_target = self.english_target;
        caption.onset_ms = caption.onset_ms.min(start_ms);
        if caption.finality.is_final()
            && (!is_final || (caption.english == text && !caption.joined_fragment))
        {
            return;
        }
        self.translation_start = self.translation_start.min(index);
        if caption.speaker_filled && (caption.start_ms != start_ms || caption.end_ms != end_ms) {
            caption.speaker = None;
            caption.speaker_filled = false;
        }
        if qwen_available && caption.english != text && !caption.risk_changed {
            let previous = important_words(&caption.english);
            if !previous.is_empty() {
                let current = important_words(text);
                caption.risk_changed = previous.iter().any(|word| !current.contains(word));
            }
        }
        caption.retract_lead(text);
        // A verbatim Latin draft or provisional topic must not stay on
        // screen beside a different subject when a replacement fails.
        let provisional = if self.english_target {
            crate::translation::latin_only(&caption.translated_source)
                || is_topic_preview(&caption.translated_source)
        } else {
            direction_preview(&caption.translated_source)
        };
        if (!caption.translated_source.is_empty()
            && provisional
            && !source_prefix(&caption.translated_source, text))
            || (self.english_target
                && !caption.translated_as_final
                && retracted_predicate(&caption.translated_source, text))
        {
            caption.retract_translation();
        }
        let prefix = stable_prefix(&caption.english, text);
        let min_words = if caption.korean.is_empty() && important_words(&prefix).is_empty() {
            3
        } else {
            4
        };
        let mut preview = if prefix.split_whitespace().count() >= min_words {
            prefix
        } else {
            String::new()
        };
        for candidate in [caption.preview_text.as_str(), complete_clause(text)] {
            if source_prefix(candidate, text) && candidate.len() > preview.len() {
                preview = candidate.to_owned();
            }
        }
        // Allow an initial Korean phrase only when its first word survived
        // an earlier hypothesis. Never speed up a correction or negation.
        if self.english_target
            && !is_final
            && preview.is_empty()
            && caption.korean.is_empty()
            && !caption.risk_changed
            && korean_opening(&caption.english, text)
        {
            preview = text.to_string();
        }
        // Korean polarity and tense often arrive at the end of a clause.
        if self.english_target && !is_final {
            if let Some(body) = preview.strip_suffix('.')
                && pending_korean_before(body)
            {
                preview = complete_clause(body).to_owned();
            }
            if !preview.ends_with(['.', '!', '?'])
                || (lost_korean_boundary(&preview, text) && !caption.provisional_korean(&preview))
            {
                preview.clear();
                // A lead-in must never delay a complete sentence.
                if (caption.korean.is_empty() || caption.is_lead(&caption.translated_source))
                    && !caption.risk_changed
                {
                    if let Some(sentence) = korean_sentence_before_tail(text) {
                        preview.push_str(sentence);
                    } else if !caption.preview_invalidated
                        && end_ms > caption.end_ms
                        && (!caption.translating || caption.is_lead(&caption.in_flight_source))
                    {
                        if let Some(sentence) = agreed_korean_predicate(&caption.english, text) {
                            preview.push_str(sentence);
                        } else if self.whisper_leads
                            && caption.first_candidate.is_none()
                            && let Some(lead) = agreed_korean_lead(&caption.english, text)
                        {
                            preview = format!("{lead}...");
                            caption.introductory_preview = Some(preview.as_str().into());
                        }
                    }
                    // A busy worker may not have picked up the first lead yet.
                    if preview.is_empty()
                        && caption.korean.is_empty()
                        && !caption.translating
                        && caption.is_lead(&caption.preview_text)
                    {
                        preview.push_str(&caption.preview_text);
                    }
                }
            }
        }
        // A single trailing syllable can grow into a different word or a
        // negated date. Keep the real transcript and translate just the topic.
        if self.english_target
            && !is_final
            && preview == text
            && (caption.korean.is_empty() || is_topic_preview(&caption.translated_source))
            && !caption.risk_changed
            && let Some(topic) = korean_topic(&caption.english, text)
        {
            preview = format!("{topic}...");
        }
        if !self.english_target
            && !is_final
            && !preview.is_empty()
            && let Some(direction) = pending_scale_direction(text).or_else(|| {
                // The stable prefix can still omit a newly heard unit.
                (preview != text)
                    .then(|| pending_scale_direction(&preview))
                    .flatten()
            })
        {
            // "to two" can still be a valid prefix of "to two billion".
            // Neither the visible amount nor its late reply is usable now.
            let outdated = |s: &str| {
                !s.is_empty()
                    && source_prefix(direction, s)
                    && s.split_whitespace()
                        .nth(direction.split_whitespace().count())
                        .is_some_and(|word| equivalent_word(word, "to"))
            };
            let retract = outdated(&caption.translated_source);
            if outdated(&caption.in_flight_source) || retract {
                caption.cancel_superseded();
            }
            if retract {
                caption.retract_translation();
            }
            preview = format!("{direction}...");
        }
        if !is_final && measurements_changed(&preview, text) {
            preview.clear();
        }
        // A full first clause needs no extra debounce. Never shorten the
        // interval between refreshes, or the wait for a sensitive draft.
        if !is_final
            && caption.english.is_empty()
            && preview.ends_with('.')
            && (preview.split_whitespace().nth(3).is_some()
                || (self.english_target && preview.chars().any(|c| ('가'..='힣').contains(&c))))
            && !risky(text)
        {
            caption.next_preview = now;
        }
        let next_candidate = if is_final { text } else { preview.as_str() };
        if next_candidate != caption.candidate() || is_final != caption.finality.is_final() {
            caption.candidate_since = now;
        }
        caption.discard_stale_review(next_candidate);
        // Growing text does not invalidate work already sent for a usable prefix.
        // Keep that request active until its result, then schedule the longer prefix.
        // A final spelling correction over the same words supersedes that request.
        let same_range_correction =
            is_final && caption.candidate() != text && source_prefix(text, caption.candidate());
        // The synthetic ellipsis never belongs to a confirmed number or date.
        let pending_topic = is_final
            && caption.translating
            && if self.english_target {
                caption.provisional_korean(&caption.in_flight_source)
            } else {
                direction_preview(&caption.in_flight_source)
            };
        let retracted = self.english_target
            && caption.translating
            && !caption.finality.is_final()
            && ((lost_korean_boundary(&caption.in_flight_source, text)
                && !caption.provisional_korean(&caption.in_flight_source))
                || retracted_predicate(&caption.in_flight_source, text));
        // A queued draft may have grown past the prefix actually being
        // translated. A change in that suffix alone cannot supersede the work.
        let pending = if caption.translating {
            &caption.in_flight_source
        } else {
            caption.candidate()
        };
        if retracted
            || measurements_changed(&caption.in_flight_source, text)
            || (!pending.is_empty()
                && (!source_prefix(pending, text) || same_range_correction || pending_topic))
        {
            caption.cancel_superseded();
            if !joined_fragment && caption.start_ms != start_ms {
                self.history_order.take();
                caption.start_ms = start_ms;
            }
        }
        if caption.english != text {
            #[cfg(feature = "private-cli")]
            caption.source_changed();
            caption.unchanged_since = now;
        }
        if is_final && !caption.finality.is_final() {
            let short_question = self.english_target
                && text.ends_with('?')
                && text.chars().any(|c| ('가'..='힣').contains(&c))
                && !joined_fragment
                && !caption.risk_changed
                && !risky(text);
            if text.split_whitespace().count() <= 2
                && !short_question
                && !crate::translation::complete_short_reply(text)
                && !(self.english_target
                    && piece.finality == Finality::Confirmed
                    && !joined_fragment
                    && !caption.risk_changed
                    && crate::translation::korean_reply(text))
            {
                // A confirmed fragment may have already spent its grace period
                // unchanged on screen. Corrections and sensitive words still wait.
                let stable = text.ends_with(['.', '!'])
                    && !joined_fragment
                    && !caption.risk_changed
                    && !risky(text);
                let since = if stable { caption.unchanged_since } else { now };
                caption.ready_after = since + FRAGMENT_GRACE;
            }
            if caption.preview_omits_duration && caption.translated_source == text {
                caption.retry_requested = true;
            }
            if caption.failed {
                // Final translation gets one attempt even if the draft failed
                // and the recognizer did not change the source.
                caption.retry_requested = true;
                caption.failed = false;
                caption.needs_review = false;
                caption.failure_reason.clear();
            }
        }
        if caption.needs_review
            && !next_candidate.is_empty()
            && next_candidate != caption.candidate()
        {
            caption.failed = false;
            caption.needs_review = false;
            caption.failure_reason.clear();
            caption.retry_requested = false;
        }
        caption.pause_after_preview = false;
        caption.preview_invalidated = false;
        caption.preview_text = preview;
        let check_scale = piece.finality == Finality::Confirmed
            && !qwen_available
            && !joined_fragment
            && !caption.finality.is_final()
            && scale_conflict(&caption.english, text);
        caption.set_source(text);
        // A suffix can restore a longer visible draft. Its prefix may never
        // have been confirmed by ASR, so keep that reconstruction local.
        caption.finality = if joined_fragment {
            Finality::LocalOnly
        } else {
            piece.finality
        };
        caption.end_ms = end_ms;
        caption.qwen_available = qwen_available;
        if is_final {
            if !caption.is_lead(&caption.translated_source) {
                caption.introductory_preview = None;
            }
            caption.alternatives = alternatives;
            caption.joined_fragment = joined_fragment;
        }
        // Wait for final ASR before accepting a bare number: a draft can grow a unit.
        let number = if self.english_target && is_final && caption.display_source.is_some() {
            crate::translation::spoken_number(text)
        } else {
            None
        };
        if self.english_target && (number.is_some() || crate::translation::latin_only(text)) {
            if caption.translating || caption.failed {
                caption.cancel_superseded();
            }
            caption.translated_as_final = is_final;
            caption.translated_source = text.to_string();
            caption.korean = number.unwrap_or_else(|| text.to_owned());
            caption.discard_cached_translation = false;
            caption.retry_requested = false;
            caption.preview_text = text.to_string();
            caption.qwen_available = false;
        } else if !caption.candidate().is_empty() {
            caption.first_candidate.get_or_insert(now);
        }
        if caption.is_confirmed_question(&caption.translated_source) {
            let marked = with_question_mark(&caption.korean);
            if marked != caption.korean {
                caption.korean = marked;
                caption.revised = true;
            }
        }
        caption.refresh_check();
        if check_scale {
            caption.check = Check::Unresolved;
            caption.check_reason = "같은 구간에서 1,000배 이상 차이 나는 숫자가 인식됐습니다. 원음에서 숫자와 단위를 확인해 주세요.".into();
        }
        let waiting = caption.check == Check::Waiting;
        self.limit_pending(now, waiting);
    }

    /// A recognizer correction can be incomplete and therefore have no
    /// replacement row yet. Ignore any late response for the old wording.
    pub(crate) fn invalidate_preview(
        &mut self,
        source: InputSource,
        id: u64,
        correction: &str,
    ) -> bool {
        if let Some(caption) = self
            .entries
            .iter_mut()
            .rev()
            .find(|c| c.source == source && c.source_ids.contains(&id))
            && !caption.finality.is_final()
            && (!caption.preview_invalidated || caption.introductory_preview.is_some())
            && (caption.english_target || !caption.preview_text.is_empty())
        {
            // A hidden edit invalidates the last observation. Keep an
            // unchanged lead visible, but recheck it on later edits.
            let visible_lead = caption.is_lead(&caption.translated_source);
            let keep_lead = visible_lead
                && retains_lead(
                    caption.translated_source.trim_end_matches('.'),
                    correction,
                    true,
                );
            if caption.preview_invalidated && keep_lead {
                return false;
            }
            caption.preview_invalidated = true;
            caption.pause_after_preview = false;
            let retract = caption.english_target
                && (korean_ending(&caption.translated_source) || (visible_lead && !keep_lead));
            if retract {
                caption.retract_translation();
            }
            caption.discard_stale_review("");
            if !keep_lead {
                caption.introductory_preview = None;
            }
            caption.cancel_superseded();
            caption.preview_text.clear();
            return retract && (visible_lead || self.whisper_leads);
        }
        false
    }

    // Once capture stops, the final decode is imminent. Keep any visible
    // lead but don't flash a new one while the last words are draining.
    pub(crate) fn finish_leads(&mut self) {
        if !std::mem::take(&mut self.whisper_leads) {
            return;
        }
        for caption in &mut self.entries {
            if caption.finality.is_final() || caption.introductory_preview.is_none() {
                continue;
            }
            if caption.is_lead(&caption.preview_text) {
                caption.preview_text.clear();
            }
            if caption.is_lead(&caption.in_flight_source) {
                caption.cancel_superseded();
            }
        }
    }

    /// Bring forward a local refresh only. This never finalizes an ASR
    /// hypothesis, bypasses minimum spacing, or opts into a CLI request.
    pub(crate) fn preview_pause(&mut self, source: InputSource, id: u64) {
        if let Some(caption) = self
            .entries
            .iter_mut()
            .rev()
            .find(|c| c.source == source && c.source_ids.contains(&id))
            && !caption.finality.is_final()
            && !caption.failed
            && !caption.needs_review
            && !caption.risk_changed
            && caption.preview_text == caption.english
            && caption.english.ends_with(['.', '?', '!'])
        {
            caption.pause_after_preview = true;
        }
    }

    pub fn queue_speaker(&mut self, id: u64, stage: Stage, submit: impl FnOnce() -> bool) {
        let Some(caption) = self
            .entries
            .iter_mut()
            .find(|caption| caption.source_ids.contains(&id))
        else {
            return;
        };
        if caption
            .speaker_stage
            .is_some_and(|previous| previous >= stage)
        {
            return;
        }
        if submit() {
            caption.speaker_stage = Some(stage);
            caption.speaker_pending = true;
        } else if stage == Stage::Final {
            // The preview covers a shorter range than this final caption.
            caption.speaker_stage = Some(Stage::Final);
            caption.speaker = None;
            caption.speaker_pending = false;
            caption.speaker_filled = false;
        }
    }

    pub fn cancel_pending_speakers(&mut self) {
        for caption in self.entries.iter_mut().filter(|c| c.speaker_pending) {
            // A pending final can still be showing a shorter preview's label.
            caption.speaker = None;
            caption.speaker_stage = None;
            caption.speaker_pending = false;
            caption.speaker_filled = false;
        }
    }

    pub fn recover_speaker(&mut self, id: u64, profile: &Profile) {
        if let Some(caption) = self.entries.iter_mut().find(|c| c.source_ids == [id])
            && caption.finality.is_final()
            && caption.speaker_stage == Some(Stage::Final)
            && !caption.speaker_pending
            && caption.speaker.is_none()
        {
            caption.speaker = Some(profile.clone());
            caption.speaker_filled = true;
        }
    }

    pub fn speaker_identified(&mut self, id: u64, stage: Stage, profile: Option<Profile>) -> bool {
        let Some(caption) = self
            .entries
            .iter_mut()
            .find(|caption| caption.source_ids.contains(&id))
        else {
            return false;
        };
        if caption.speaker_stage != Some(stage) {
            return false;
        }
        caption.speaker_pending = false;
        if stage == Stage::Final || profile.is_some() {
            caption.speaker = profile;
            caption.speaker_filled = false;
            return true;
        }
        false
    }

    pub(crate) fn apply_speaker_timeline(
        &mut self,
        source: InputSource,
        input_start_ms: i64,
        after_ms: i64,
        through_ms: i64,
        spans: &[crate::speakers::SpeechSpan],
    ) -> bool {
        let mut changed = false;
        for caption in self.entries.iter_mut().filter(|caption| {
            caption.source == source
                && caption.start_ms >= input_start_ms
                && caption.end_ms > after_ms
                && caption.start_ms < through_ms
        }) {
            let observed_end = caption.end_ms.min(through_ms);
            let complete = caption.finality.is_final() && caption.end_ms <= through_ms;
            let profile = if complete {
                crate::speakers::dominant_profile(spans, caption.start_ms, caption.end_ms)
            } else if caption.speaker.is_none() && observed_end - caption.start_ms >= 1_000 {
                // Give long utterances a provisional label from committed audio,
                // without bouncing among names while the caption is still growing.
                crate::speakers::dominant_profile(spans, caption.start_ms, observed_end)
            } else {
                continue;
            };
            caption.speaker_stage = Some(if complete {
                Stage::Final
            } else {
                Stage::Preview
            });
            if caption.speaker != profile {
                caption.speaker = profile;
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn fill_missing_speakers(
        &mut self,
        source: InputSource,
        input_start_ms: i64,
        through_ms: i64,
        spans: &[crate::speakers::SpeechSpan],
    ) -> bool {
        if spans.is_empty() {
            return false;
        }
        let evidence_start = through_ms.saturating_sub(60_000).max(input_start_ms);
        let mut eligible: Vec<_> = self
            .entries
            .iter_mut()
            .filter(|caption| {
                caption.source == source
                    && caption.finality.is_final()
                    && !caption.speaker_pending
                    && !caption.speaker_filled
                    && caption.start_ms >= evidence_start
                    && caption.end_ms <= through_ms
                    && (caption.speaker_stage == Some(Stage::Final)
                        || caption.end_ms - caption.start_ms
                            < crate::speakers::minimum_utterance_ms())
            })
            .collect();
        if eligible.iter().all(|caption| caption.speaker.is_some()) {
            return false;
        }
        eligible.sort_by_key(|caption| (caption.end_ms, caption.start_ms, caption.id));
        let mut votes: HashMap<String, HashMap<String, (Profile, usize)>> = HashMap::new();
        let mut changed = false;
        for caption in eligible {
            let Some(timed) =
                crate::speakers::dominant_profile(spans, caption.start_ms, caption.end_ms)
            else {
                continue;
            };
            let candidates = votes.entry(timed.id).or_default();
            if let Some(verified) = caption.speaker.as_ref() {
                let (_, count) = candidates
                    .entry(verified.id.clone())
                    .or_insert_with(|| (verified.clone(), 0));
                *count += 1;
                continue;
            }
            let all: usize = candidates.values().map(|(_, count)| count).sum();
            if let Some((profile, count)) = candidates.values().max_by_key(|(_, count)| count)
                && *count >= 2
                && *count * 4 >= all * 3
            {
                caption.speaker = Some(profile.clone());
                caption.speaker_filled = true;
                changed = true;
            }
        }
        changed
    }

    fn limit_pending(&mut self, now: Instant, check_pending: bool) {
        let candidates = &mut self.entries[self.translation_start..];
        let mut translations = candidates
            .iter()
            .filter(|caption| caption.pending(now))
            .count();
        if translations > MAX_PENDING {
            for caption in candidates.iter_mut().filter(|caption| caption.pending(now)) {
                if !caption.finality.is_final() {
                    caption.preview_text.clear();
                    self.dropped += 1;
                    self.preview_skipped += 1;
                    translations -= 1;
                    if translations <= MAX_PENDING {
                        break;
                    }
                }
            }
        }
        if !check_pending {
            return;
        }
        // Confirmed captions are the queue. Only previews can be discarded under
        // pressure, and the worker still owns at most one active translation.
        for caption in self
            .entries
            .iter_mut()
            .rev()
            .filter(|caption| caption.check == Check::Waiting)
            .skip(MAX_PENDING)
        {
            caption.check = Check::Unresolved;
            caption.check_reason = "원음 재확인 대기 한도를 넘었습니다.".into();
        }
    }

    #[cfg(test)]
    pub fn next_translation(&mut self, now: Instant) -> Option<Work> {
        self.next_translation_with_previews(now, true, false)
    }

    #[cfg(feature = "private-cli")]
    pub(crate) fn route_automatic(&mut self, from_ms: Option<i64>, pending: Option<&ReviewLine>) {
        let route = from_ms.map(|from_ms| AutomaticRoute {
            from_ms,
            pending: pending.map(|line| line.source),
        });
        if self.automatic_route != route {
            // An empty queue can become runnable on cancellation, rejection
            // or disconnect even if no new audio has arrived.
            self.automatic_route = route;
            self.translation_start = 0;
        }
    }

    #[cfg(test)]
    pub fn next_translation_with_previews(
        &mut self,
        now: Instant,
        allow_previews: bool,
        coalesce_previews: bool,
    ) -> Option<Work> {
        self.next_for_inputs(
            now,
            [allow_previews; 2],
            coalesce_previews,
            PreviewPolicy::Baseline,
        )
        .map(|(work, _)| work)
    }

    pub fn next_for_inputs(
        &mut self,
        now: Instant,
        allow_previews: [bool; 2],
        coalesce_previews: bool,
        policy: PreviewPolicy,
    ) -> Option<(Work, TranslationDispatch)> {
        if self.translation_start == self.entries.len() {
            return None;
        }
        // Let a new line or final correction take precedence over refreshing a
        // visible draft. Age overdue drafts back into the same queue.
        let mut first_waiting = self.entries.len();
        let index = self
            .entries
            .iter()
            .enumerate()
            .skip(self.translation_start)
            .filter(|(i, caption)| {
                if !caption.awaits_translation() {
                    return false;
                }
                #[cfg(feature = "private-cli")]
                if self
                    .automatic_route
                    .as_ref()
                    .is_some_and(|route| route.handles(caption))
                {
                    return false;
                }
                first_waiting = first_waiting.min(*i);
                (caption.finality.is_final() || allow_previews[caption.source.index()])
                    && caption.translation_ready(now)
                    && (!coalesce_previews || !caption.coalesce_preview(now))
            })
            .min_by_key(|(_, caption)| {
                let update = !caption.finality.is_final() && !caption.korean.is_empty();
                (
                    policy == PreviewPolicy::Conservative && !caption.finality.is_final(),
                    update && now < caption.next_preview + UPDATE_INTERVAL,
                    caption.next_preview,
                )
            })
            .map(|(index, _)| index);
        // A delayed or temporarily blocked preview can become eligible without a new event.
        self.translation_start = first_waiting;
        let index = index?;
        let current = &self.entries[index];
        let mut preceding: Vec<_> = self
            .entries
            .iter()
            .filter(|caption| {
                caption.id != current.id
                    && caption.source == current.source
                    && caption.finality.is_final()
                    && caption.start_ms < current.start_ms
                    && current.start_ms.saturating_sub(caption.end_ms) <= MAX_CONTEXT_GAP_MS
            })
            .collect();
        preceding.sort_by_key(|caption| caption.start_ms);
        let context = preceding
            .into_iter()
            .rev()
            .take(CONTEXT_CANDIDATES)
            .map(|caption| ContextTurn {
                english: caption.english.clone(),
                korean: if caption.translated_source == caption.english
                    && !caption.failed
                    && !caption.needs_review
                    && !caption.retry_requested
                {
                    caption.korean.clone()
                } else {
                    String::new()
                },
            })
            .collect::<Vec<_>>();
        let caption = &mut self.entries[index];
        // Snapshot the selected wording before advancing the refresh deadline.
        let dispatched = TranslationDispatch {
            id: caption.id,
            revision: caption.revision,
            is_final: caption.finality.is_final(),
            source_bytes: caption.candidate().len(),
            context_turns: context.len(),
            first_candidate_age: now.saturating_duration_since(
                caption.first_candidate.unwrap_or(caption.candidate_since),
            ),
            candidate_age: now.saturating_duration_since(caption.candidate_since),
            eligible_wait: now
                .saturating_duration_since(caption.ready_at().max(caption.candidate_since)),
        };
        caption.translating = true;
        caption.in_flight_source = caption.candidate().to_string();
        caption.pause_after_preview = false;
        // A growing Korean clause can change tense or polarity at the end.
        // Coalesce intermediate refreshes after the first visible translation.
        // The first preview and confirmed inputs never wait on this interval.
        caption.next_preview =
            now + policy.refresh(caption.english_target && !caption.korean.is_empty());
        let work = Work {
            id: caption.id,
            onset_ms: caption.onset_ms,
            revision: caption.revision,
            text: caption.candidate().to_string(),
            is_final: caption.finality.is_final(),
            context: context.into_iter().rev().collect(),
            rejected_context: caption.rejected_context.clone(),
            duration_draft: (caption.finality.is_final()
                && caption.preview_omits_duration
                && caption.translated_source == caption.english)
                .then(|| caption.korean.clone()),
            diagnostics: TranslationDiagnostics::default(),
        };
        Some((work, dispatched))
    }

    #[cfg(feature = "private-cli")]
    pub(crate) fn review_line(
        &self,
        id: u64,
        version: u64,
        model_id: &str,
    ) -> Result<ReviewLine, &'static str> {
        let caption = self
            .entries
            .iter()
            .find(|c| c.id == id && c.review_version == version && c.can_review())
            .ok_or("원문이 바뀌어 보내지 않았습니다. 자막을 다시 확인해 주세요.")?;
        // Model names can overlap even when the provider or the model differs.
        if caption.reviewed_by == model_id {
            return Err("이 모델로 이미 재번역한 문장입니다.");
        }
        Ok(caption.review_line())
    }

    #[cfg(feature = "private-cli")]
    pub(crate) fn exclude_automatic(&mut self, source_id: u64) {
        // Later ASR revisions may move the visible start past the cutoff.
        if let Some(caption) = self
            .entries
            .iter_mut()
            .rev()
            .find(|c| c.source_ids.contains(&source_id))
        {
            caption.automatic_closed = true;
        }
    }

    #[cfg(feature = "private-cli")]
    pub(crate) fn automatic_line(&mut self, source_id: u64, from_ms: i64) -> Option<ReviewLine> {
        let caption = self
            .entries
            .iter_mut()
            .rev()
            .find(|c| c.source_ids.contains(&source_id))?;
        if caption.automatic_closed || caption.onset_ms < from_ms || !caption.can_review() {
            return None;
        }
        caption.automatic_closed = true;
        Some(caption.review_line())
    }

    #[cfg(feature = "private-cli")]
    pub(crate) fn review_is_current(&self, line: &ReviewLine) -> bool {
        self.entries.iter().rev().any(|c| c.matches_review(line))
    }

    #[cfg(feature = "private-cli")]
    pub(crate) fn apply_review(&mut self, line: &ReviewLine, text: String, model_id: &str) -> bool {
        let Some(caption) = self
            .entries
            .iter_mut()
            .rev()
            .find(|c| c.matches_review(line))
        else {
            return false;
        };
        // Invalidate local work still running for this exact revision. The
        // local queue and other captions continue independently.
        caption.revision += 1;
        caption.translating = false;
        caption.in_flight_source.clear();
        caption.failed = false;
        caption.failure_reason.clear();
        caption.needs_review = false;
        caption.retry_requested = false;
        caption.preview_omits_duration = false;
        caption.rejected_context.clear();
        caption.revised |= !caption.korean.is_empty() && caption.korean != text;
        caption.korean = text;
        caption.discard_cached_translation = false;
        caption.translated_source.clone_from(&line.english);
        caption.translated_as_final = true;
        caption.reviewed_by = model_id.to_owned();
        true
    }

    pub fn translated(&mut self, work: &Work, result: Result<String, String>) -> bool {
        self.apply_translation(work, result) != TranslationUpdate::Ignored
    }

    pub(crate) fn apply_translation(
        &mut self,
        work: &Work,
        result: Result<String, String>,
    ) -> TranslationUpdate {
        let Some((index, caption)) = self
            .entries
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(_, caption)| caption.id == work.id)
        else {
            return TranslationUpdate::Ignored;
        };
        let current = caption.revision == work.revision && caption.in_flight_source == work.text;
        if current {
            caption.translating = false;
            caption.in_flight_source.clear();
            self.translation_start = self.translation_start.min(index);
        }
        if !caption.can_apply_translation(work) {
            return TranslationUpdate::Ignored;
        }
        self.translation_start = self.translation_start.min(index);
        let retry_final = caption.finality.is_final() && !work.is_final;
        match result {
            Ok(text) if !text.trim().is_empty() => {
                caption.retry_requested = false;
                caption.failed = false;
                caption.needs_review = false;
                caption.failure_reason.clear();
                if let Some(reason) = work.diagnostics.review(&work.text, &text) {
                    // A review is specific to the text that was checked. Keep
                    // the last readable translation while a newer candidate waits.
                    if retry_final || caption.candidate() != work.text {
                        caption.retry_requested = true;
                        return TranslationUpdate::Changed;
                    }
                    caption.failed = true;
                    caption.needs_review = true;
                    caption.failure_reason = reason.into();
                    if caption.discard_cached_translation && !caption.korean.is_empty() {
                        return TranslationUpdate::Changed;
                    }
                }
                let text = if caption.is_confirmed_question(&work.text) {
                    with_question_mark(text.trim())
                } else {
                    text.trim().to_owned()
                };
                if !caption.korean.is_empty() && caption.korean != text {
                    caption.revised = true;
                }
                caption.preview_omits_duration =
                    !work.is_final && work.diagnostics.context_omits_duration(&work.text, &text);
                caption.retry_requested =
                    retry_final && caption.preview_omits_duration && caption.english == work.text;
                if !caption.english_target
                    && work.text == caption.english
                    && let Some(amount) = crate::translation::amount::english(&work.text)
                {
                    caption.display_source = (text == amount.ko).then_some(amount.en);
                }
                caption.korean = text;
                caption.discard_cached_translation = false;
                if !caption.is_lead(&work.text) {
                    caption.introductory_preview = None;
                }
                caption.translated_source = work.text.clone();
                caption.translated_as_final = work.is_final;
                if caption.finality.is_final() && caption.english == work.text {
                    caption.rejected_context.clear();
                    if current
                        && work.is_final
                        && !caption.failed
                        && caption.finality == Finality::Confirmed
                    {
                        return TranslationUpdate::Confirmed;
                    }
                }
            }
            Err(message) if is_caption_review(&message) => {
                // A growing preview can repeatedly copy the same background.
                // Schedule the latest source, never a stale synchronous retry.
                if message == CONTEXT_ECHO_REVIEW
                    && !work.is_final
                    && work.diagnostics.unresolved_echo
                    && !work.diagnostics.initial_context.is_empty()
                {
                    caption.rejected_context = work
                        .diagnostics
                        .initial_context
                        .iter()
                        .map(|turn| turn.english.clone())
                        .collect();
                    if caption.korean.is_empty() {
                        caption.retry_requested = true;
                        caption.next_preview = caption.ready_after;
                        return TranslationUpdate::Changed;
                    }
                }
                if retry_final || caption.candidate() != work.text {
                    caption.retry_requested = true;
                    return TranslationUpdate::Changed;
                }
                // Keep the last usable Korean without certifying a rejected result.
                // A new final source or the existing explicit retry can try again.
                caption.failed = true;
                caption.needs_review = true;
                caption.failure_reason = message;
                caption.retry_requested = false;
            }
            result if caption.translated_source != work.text || caption.retry_requested => {
                if retry_final {
                    caption.retry_requested = true;
                    return TranslationUpdate::Changed;
                }
                caption.failed = true;
                self.service_failure.set(Some(index));
                let message = result
                    .err()
                    .filter(|message| !message.trim().is_empty())
                    .unwrap_or_else(|| "빈 번역 응답을 받았습니다.".into());
                caption.failure_reason = format!(
                    "{} 번역을 사용할 수 없습니다: {}",
                    if caption.english_target {
                        "영어"
                    } else {
                        "한국어"
                    },
                    message.trim()
                );
            }
            _ => {}
        }
        TranslationUpdate::Changed
    }

    /// Whether a result or fallback for this request can still apply to the source.
    #[cfg(test)]
    fn source_has_work(&self, work: &Work) -> bool {
        self.entries
            .iter()
            .any(|caption| caption.can_apply_translation(work))
    }

    /// Only a service failure warrants a session-wide retry. A withdrawal,
    /// correction or eviction can retire or move the last failed row.
    pub fn translation_error(&self) -> Option<&str> {
        let index = self.service_failure.get()?;
        let failed = |caption: &Caption| caption.failed && !caption.needs_review;
        if let Some(caption) = self.entries.get(index).filter(|row| failed(row)) {
            return Some(&caption.failure_reason);
        }
        let next = self.entries.iter().rposition(failed);
        self.service_failure.set(next);
        Some(&self.entries[next?].failure_reason)
    }

    /// Retry translation failures without clearing independent source uncertainties.
    pub fn retry_failed_translations(&mut self) {
        self.service_failure.set(None);
        self.translation_start = 0;
        for caption in &mut self.entries {
            #[cfg(all(feature = "private-cli", target_os = "macos"))]
            if caption.direct {
                continue;
            }
            if caption.failed {
                caption.failed = false;
                caption.needs_review = false;
                caption.failure_reason.clear();
                caption.translating = false;
                caption.in_flight_source.clear();
                // A numeric disagreement also needs a new translation of the same text.
                // Keep the visible Korean associated with its last translated source.
                caption.retry_requested = true;
                caption.revision += 1;
                if caption.check == Check::Active {
                    caption.check = Check::Waiting;
                }
            }
        }
    }

    #[cfg(test)]
    pub fn next_check(&mut self) -> Option<(Work, i64, i64)> {
        let caption = self
            .entries
            .iter_mut()
            .find(|caption| caption.check == Check::Waiting)?;
        caption.check = Check::Active;
        Some((
            Work {
                id: caption.id,
                onset_ms: caption.onset_ms,
                revision: caption.revision,
                text: caption.check_source.clone(),
                is_final: caption.finality.is_final(),
                context: Vec::new(),
                duration_draft: None,
                rejected_context: Vec::new(),
                diagnostics: TranslationDiagnostics::default(),
            },
            caption.start_ms.saturating_sub(220).max(0),
            caption.end_ms,
        ))
    }

    #[cfg(test)]
    pub fn checked(&mut self, work: &Work, result: Result<String, String>) -> bool {
        self.translation_start = 0;
        let Some(caption) = self.current(work) else {
            return false;
        };
        if caption.check_source != work.text || !source_prefix(&work.text, &caption.english) {
            return false;
        }
        let Ok(result) = result else {
            caption.check = Check::Unresolved;
            caption.check_reason = "원음 재확인에 실패했습니다. 원문을 함께 확인해 주세요.".into();
            return true;
        };
        let candidate = canonical(&result);
        // Agreement with a candidate independently offered by Apple is enough to choose it;
        // otherwise a discrepancy still requires confirmation.
        let full_source = caption.english == work.text;
        let apple_agrees = if full_source {
            canonical(&caption.english) == candidate
                || caption
                    .alternatives
                    .iter()
                    .any(|alternative| canonical(alternative) == candidate)
        } else {
            source_prefix(&work.text, &result)
        };
        if !candidate.is_empty() && apple_agrees {
            caption.check = Check::Verified;
            caption.check_reason.clear();
            caption.joined_fragment = false;
            let corrected = result.trim();
            if full_source && !corrected.is_empty() && caption.english != corrected {
                #[cfg(feature = "private-cli")]
                caption.source_changed();
                caption.set_source(corrected);
                caption.revision += 1;
                caption.translating = false;
                caption.in_flight_source.clear();
                caption.retry_requested = false;
                caption.failed = false;
                caption.needs_review = false;
                caption.failure_reason.clear();
            }
            if full_source {
                caption.check_source = caption.candidate().to_string();
            }
            // An extended source can contain another risky expression after the
            // checked prefix; that remainder still needs its own check.
            caption.refresh_check();
        } else {
            caption.check = Check::Unresolved;
            caption.check_reason =
                "인식 후보와 원음 재확인 결과가 달라 후속 입력 또는 원음 확인이 필요합니다.".into();
        }
        true
    }

    pub fn stop(&mut self) {
        self.service_failure.set(None);
        self.translation_start = 0;
        for caption in &mut self.entries {
            if (caption.english != caption.translated_source || caption.retry_requested)
                && !caption.failed
            {
                caption.failed = true;
                caption.failure_reason = "번역 중지 시점까지 받은 원문입니다.".into();
            }
            if !caption.finality.is_final() {
                caption.finality = Finality::LocalOnly;
            }
            caption.translating = false;
            caption.in_flight_source.clear();
            if matches!(caption.check, Check::Waiting | Check::Active) {
                caption.check = Check::None;
                caption.check_reason.clear();
            }
        }
    }

    #[cfg(test)]
    fn current(&mut self, work: &Work) -> Option<&mut Caption> {
        self.entries
            .iter_mut()
            .find(|caption| caption.id == work.id && caption.revision == work.revision)
    }
}

fn source_prefix(prefix: &str, source: &str) -> bool {
    if prefix.is_empty() {
        return false;
    }
    let mut words = source.split_whitespace();
    prefix.split_whitespace().all(|word| {
        words
            .next()
            .is_some_and(|current| equivalent_word(word, current))
    })
}

fn is_topic_preview(source: &str) -> bool {
    source.strip_suffix("...").is_some_and(korean_subject)
}

// Whisper can expand a demonstrative on one pass and contract it on the
// next. Preserve an already visible lead only if every other word agrees.
fn retains_lead(lead: &str, text: &str, visible: bool) -> bool {
    if retains_korean_clause(lead, text) {
        return true;
    }
    if !visible {
        return false;
    }
    fn form(word: &str) -> &str {
        match word {
            "이러한" => "이런",
            "그러한" => "그런",
            "저러한" => "저런",
            _ => word,
        }
    }
    let end = text
        .match_indices(' ')
        .nth(lead.matches(' ').count())
        .map_or(text.len(), |(end, _)| end);
    let current = &text[..end];
    lead.split(' ').map(form).eq(current.split(' ').map(form))
        && retains_korean_clause(current, text)
}

fn sensitive_korean_clause(text: &str) -> bool {
    // Spelled-out counters can be ambiguous even when the display formatter
    // leaves them unchanged. Hold these and explicit name, condition, negative
    // and correction cues for a sentence boundary.
    static RISK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"[^가-힣 ]|님|씨\b|이름|면\b|기 전|만약|",
            r"\b안(?:\b|되|돼|됩|하|합|했)|못|않|없|아니|아닙|아닌|정정|취소|말아|마세요|",
            r"\b(?:[영공일이삼사오육칠팔구십백천만억조점]+|열?[한두세네]|다섯|여섯|일곱|여덟|아홉|열) *",
            r"(?:원|달러|퍼센트|시간|개월|[시분초년월일명개번대건회])",
        )).unwrap()
    });
    RISK.is_match(text) || crate::translation::display_source(text).is_some()
}

// A connective is only a lead-in if speech continues past it. Do not infer
// the main verb, translate bare noun phrases, or reuse a corrected prefix.
fn agreed_korean_lead<'a>(previous: &str, text: &'a str) -> Option<&'a str> {
    let lead = text
        .match_indices(char::is_whitespace)
        .skip(2)
        .map(|(end, _)| &text[..end])
        .find(|body| {
            ["면서", "보니까", "처럼", "는데", "위해서", " 경우에도"]
                .iter()
                .any(|ending| body.ends_with(ending))
        })?;
    // Only the lead goes to the translator. A name or date later in the
    // sentence need not delay it, but an immediate correction must block it.
    let next = text[lead.len()..].split_whitespace().next()?;
    (retains_korean_clause(lead, previous)
        && retains_korean_clause(lead, text)
        && previous[lead.len()..].split_whitespace().next() == Some(next)
        && next.chars().nth(1).is_some()
        && !sensitive_korean_clause(lead)
        && !sensitive_korean_clause(next)
        && !text.contains("다시 말")
        && !lead.trim_end_matches(" 경우에도").contains("경우"))
    .then_some(lead)
}

// Two successive decodes must agree verbatim through the predicate.
// Keep the original punctuation and leave any continuation out of the request.
fn agreed_korean_predicate<'a>(previous: &str, text: &'a str) -> Option<&'a str> {
    let body = text
        .match_indices(char::is_whitespace)
        .map(|(end, _)| &text[..end])
        .chain(std::iter::once(text))
        .find(|s| korean_ending(s))?;
    (body.split_whitespace().nth(2).is_some()
        && previous
            .strip_prefix(body)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
        && !retracted_predicate(body, previous)
        && !retracted_predicate(body, text)
        && !body.contains("경우")
        && !sensitive_korean_clause(body))
    .then_some(body)
}

// Word matching ignores punctuation. A Korean predicate may still change if
// the recognizer retracts its sentence boundary. Topic ellipses are synthetic.
fn lost_korean_boundary(prefix: &str, text: &str) -> bool {
    prefix.ends_with(['.', '!', '?'])
        && !text
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        && prefix.chars().any(|c| ('가'..='힣').contains(&c))
        && !is_topic_preview(prefix)
}

fn korean_sentence_before_tail(text: &str) -> Option<&str> {
    let (end, _) = text
        .rmatch_indices(['.', '!', '?'])
        .find(|(i, _)| text[i + 1..].starts_with(char::is_whitespace))?;
    let body = &text[..end];
    let mut words = body.split_whitespace();
    let last = words.next_back()?;
    // Require a Korean ending, not just punctuation after a number, a
    // clipped action or a pending negative auxiliary.
    (last.ends_with(['다', '요', '죠', '까', '네'])
        && last.chars().nth(1).is_some()
        && words.nth(1).is_some()
        && !pending_korean_before(body)
        && !risky(body))
    .then_some(&text[..=end])
}

fn korean_subject(topic: &str) -> bool {
    let Some((first, word)) = topic.split_once(' ') else {
        return false;
    };
    matches!(
        first,
        "이" | "그" | "저" | "다음" | "이번" | "지난" | "현재" | "오늘" | "최소" | "최대"
    ) && word.strip_suffix(['은', '는']).is_some_and(|noun| {
        noun.chars().count() >= 2 && noun.chars().all(|c| ('가'..='힣').contains(&c))
    })
}

fn korean_topic<'a>(previous: &str, text: &'a str) -> Option<&'a str> {
    let body = text.strip_suffix('.')?;
    // Avoid publishing successively larger guesses while a spoken amount
    // grows from 이천 through 이 천만 원 to an unambiguous 2천만 원.
    let first = previous.split_whitespace().next()?.trim_end_matches('.');
    let anchored =
        |topic: &str| topic.split_whitespace().next() == Some(first) && korean_subject(topic);
    if let Some((topic, scale)) = body.rsplit_once(" 이 ")
        && crate::translation::amount::won_scale_predicate(scale)
    {
        return anchored(topic).then_some(topic);
    }
    let (topic, tail) = body.rsplit_once(' ')?;
    // Require an earlier anchor. Never abbreviate an explicit negative.
    let short = tail.chars().count() == 1
        && tail.starts_with(|c| ('가'..='힣').contains(&c))
        && !matches!(tail, "안" | "못" | "않" | "말" | "없");
    let digits = !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit());
    let partial_scale = tail.ends_with(['십', '백', '천', '만', '억', '조'])
        && tail
            .chars()
            .all(|c| "일이삼사오육칠팔구십백천만억조".contains(c));
    ((short || digits || partial_scale) && anchored(topic)).then_some(topic)
}

// ASR can punctuate a clipped action after “before …” just before a
// prohibition arrives. Keep any earlier sentence eligible for translation.
fn pending_korean_before(body: &str) -> bool {
    let before = |s: &str| s.ends_with("기 전에") || s.ends_with("기 전에는");
    let body = body
        .strip_suffix(" 안")
        .or_else(|| body.strip_suffix(" 못"))
        .unwrap_or(body);
    if before(body) {
        return true;
    }
    let Some((condition, word)) = body.rsplit_once(' ') else {
        return false;
    };
    if !before(condition) || !word.chars().all(|c| ('가'..='힣').contains(&c)) {
        return false;
    }
    word.ends_with("하면")
        || word.ends_with("하지")
        || ((2..=3).contains(&word.chars().count())
            && !word.ends_with(['다', '요', '죠', '어', '아', '해', '자', '라', '돼', '네']))
}

fn korean_opening(previous: &str, text: &str) -> bool {
    let Some(body) = text.strip_suffix('.') else {
        return false;
    };
    let Some((first, last)) = body.split_once(' ') else {
        return false;
    };
    if first.chars().count() < 2
        || last.chars().count() < 2
        || !first
            .chars()
            .chain(last.chars())
            .all(|c| ('가'..='힣').contains(&c))
        || previous
            .split_whitespace()
            .next()
            .map(|word| word.trim_end_matches('.'))
            != Some(first)
        || body.chars().count() < 6
    {
        return false;
    }
    ![
        "지",
        "면",
        "아니라",
        "고",
        "않",
        "못",
        "안",
        "는데",
        "때문에",
        "거나",
    ]
    .iter()
    .any(|end| last.ends_with(end))
}

fn merge_final_suffix(
    caption: &Caption,
    start_ms: i64,
    end_ms: i64,
    fragment: &str,
) -> Option<String> {
    let count = fragment.split_whitespace().count();
    if count > 3
        || caption.english.split_whitespace().count() <= count
        || start_ms <= caption.start_ms
        || start_ms >= caption.end_ms
        || end_ms.abs_diff(caption.end_ms) > 350
    {
        return None;
    }
    let suffix_start = caption
        .english
        .char_indices()
        .filter(|(index, ch)| {
            !ch.is_whitespace()
                && (*index == 0
                    || caption.english[..*index]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_whitespace))
        })
        .map(|(index, _)| index)
        .rev()
        .nth(count - 1)?;
    if canonical(&caption.english[suffix_start..]) != canonical(fragment) {
        return None;
    }
    Some(format!("{}{}", &caption.english[..suffix_start], fragment))
}

fn stable_prefix(previous: &str, current: &str) -> String {
    let mut prefix = String::new();
    for (old, new) in previous.split_whitespace().zip(current.split_whitespace()) {
        if !equivalent_word(old, new) {
            break;
        }
        if !prefix.is_empty() {
            prefix.push(' ');
        }
        prefix.push_str(new);
    }
    prefix
}

fn trim_word(word: &str) -> &str {
    word.trim_matches(|c: char| {
        c.is_ascii_punctuation() && !matches!(c, '-' | '+' | '%' | '$' | '\'')
    })
}

fn equivalent_word(a: &str, b: &str) -> bool {
    let (a, b) = (trim_word(a), trim_word(b));
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

fn canonical(text: &str) -> String {
    text.split_whitespace()
        .map(|word| trim_word(word).to_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn important_words(text: &str) -> Vec<String> {
    let line = canonical(text).replace('’', "'");
    let mut flags = important_numbers(text);
    flags.extend(
        line.split_whitespace()
            .filter(|word| {
                cardinal(word)
                    || matches!(
                        *word,
                        "percent"
                            | "minus"
                            | "plus"
                            | "dollar"
                            | "dollars"
                            | "milliseconds"
                            | "cannot"
                            | "without"
                            | "never"
                            | "not"
                            | "no"
                            | "unless"
                            | "except"
                            | "sorry"
                            | "correction"
                            | "instead"
                    )
                    || word.ends_with("n't")
            })
            .map(str::to_owned),
    );
    flags
}

fn risky(text: &str) -> bool {
    !important_words(text).is_empty()
        || text.split_whitespace().skip(1).any(|word| {
            word.chars().next().is_some_and(char::is_uppercase)
                && word.trim_matches(|c: char| !c.is_alphabetic()).len() > 1
        })
}

#[cfg(test)]
#[path = "tests/captions.rs"]
mod tests;
