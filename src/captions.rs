use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::{
    live::InputSource,
    sentences::{has_question_ending, with_question_mark},
    speakers::{Profile, Stage},
    translation::{
        CONTEXT_CANDIDATES, CONTEXT_ECHO_REVIEW, ContextTurn, MAX_CONTEXT_GAP_MS,
        TranslationDiagnostics, cardinal, important_numbers, is_caption_review,
    },
};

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

#[derive(Serialize)]
pub struct CaptionView<'a> {
    id: String,
    source: InputSource,
    speaker: Option<&'a Profile>,
    at_ms: i64,
    end_ms: i64,
    english: &'a str,
    korean: &'a str,
    status: CaptionStatus,
    revised: bool,
    reason: &'a str,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ArchivedCaption {
    pub id: String,
    pub source: InputSource,
    pub speaker: Option<Profile>,
    pub at_ms: i64,
    pub end_ms: i64,
    pub english: String,
    pub korean: String,
    pub status: CaptionStatus,
    pub reason: String,
}

#[derive(PartialEq, Eq)]
pub(crate) struct EvaluationCaption<'a> {
    pub id: u64,
    source: InputSource,
    speaker: Option<Cow<'a, Profile>>,
    pub start_ms: i64,
    pub end_ms: i64,
    source_ids: Cow<'a, [u64]>,
    final_input: bool,
    revision: u64,
    has_translation_source: bool,
    translation_was_final: Option<bool>,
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
            "final_input": self.final_input, "revision": self.revision,
            "has_translation_source": self.has_translation_source,
            "translation_was_final": self.translation_was_final,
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

#[derive(Clone)]
pub struct Work {
    pub id: u64,
    pub revision: u64,
    pub text: String,
    pub is_final: bool,
    pub context: Vec<ContextTurn>,
    pub diagnostics: TranslationDiagnostics,
    pub duration_draft: Option<String>,
    pub rejected_context: Vec<String>,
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

struct Caption {
    id: u64,
    source: InputSource,
    source_ids: Vec<u64>,
    speaker: Option<Profile>,
    speaker_stage: Option<Stage>,
    speaker_pending: bool,
    speaker_filled: bool,
    start_ms: i64,
    end_ms: i64,
    english: String,
    alternatives: Vec<String>,
    korean: String,
    translated_source: String,
    translated_as_final: bool,
    preview_omits_duration: bool,
    rejected_context: Vec<String>,
    preview_text: String,
    next_preview: Instant,
    ready_after: Instant,
    unchanged_since: Instant,
    final_input: bool,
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
    fn archive(&self) -> ArchivedCaption {
        let view = self.view();
        ArchivedCaption {
            id: view.id,
            source: self.source,
            speaker: self.speaker.clone(),
            at_ms: self.start_ms,
            end_ms: self.end_ms,
            english: self.english.clone(),
            korean: self.korean.clone(),
            status: if self.final_input {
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

    fn translation_ready(&self, now: Instant) -> bool {
        now >= self.ready_after && (self.final_input || now >= self.next_preview)
    }

    fn awaits_translation(&self) -> bool {
        let candidate = self.candidate();
        !self.translating
            && !self.failed
            && !candidate.is_empty()
            && (self.translated_source != candidate || self.retry_requested)
    }

    fn candidate(&self) -> &str {
        if self.final_input {
            &self.english
        } else {
            &self.preview_text
        }
    }

    fn is_confirmed_question(&self, source: &str) -> bool {
        self.final_input && self.english == source && has_question_ending(source)
    }

    fn coalesce_preview(&self, now: Instant) -> bool {
        if self.final_input
            || self.korean.is_empty()
            || now >= self.next_preview + UPDATE_INTERVAL
            || !source_prefix(&self.translated_source, &self.preview_text)
        {
            return false;
        }
        let translated_words = self.translated_source.split_whitespace().count();
        let long = translated_words >= LONG_DRAFT_WORDS;
        if !long && now >= self.next_preview + PREVIEW_INTERVAL {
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
            // A corrected source can need a shorter result. Keep the longer
            // result when both still apply to the restored source.
            && (!source_prefix(&self.translated_source, &self.english)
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
        let isolated_fragment = self.final_input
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
            _ if self.final_input
                && self.english == self.translated_source
                && !self.retry_requested =>
            {
                CaptionStatus::Final
            }
            _ if self.final_input => CaptionStatus::Translating,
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

    fn view(&self) -> CaptionView<'_> {
        CaptionView {
            id: self.id.to_string(),
            source: self.source,
            speaker: self.speaker.as_ref(),
            at_ms: self.start_ms,
            end_ms: self.end_ms,
            english: &self.english,
            korean: &self.korean,
            status: self.status(),
            revised: self.revised,
            reason: self.reason(),
        }
    }
}

#[derive(Default)]
pub struct Captions {
    entries: Vec<Caption>,
    translation_queue_empty: bool,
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
    pub fn has_archive_content(&self) -> bool {
        !self.entries.is_empty() || !self.evicted_archive.is_empty()
    }

    pub fn archive(&self) -> Vec<ArchivedCaption> {
        let mut saved = self.evicted_archive.clone();
        saved.extend(self.entries.iter().map(Caption::archive));
        saved.sort_by_key(|row| (row.at_ms, row.id.parse::<u64>().unwrap_or(0)));
        saved
    }

    fn ordered(&self) -> Vec<&Caption> {
        let mut entries: Vec<_> = self.entries.iter().collect();
        entries.sort_unstable_by_key(|caption| (caption.start_ms, caption.id));
        entries
    }

    fn page_end(&self, ordered: &[&Caption]) -> usize {
        self.page_anchor.map_or(ordered.len(), |anchor| {
            ordered
                .iter()
                .position(|caption| caption.id == anchor)
                .map_or_else(|| ordered.len().min(HISTORY_PAGE), |position| position + 1)
        })
    }

    pub fn navigate(&mut self, action: HistoryAction) {
        if matches!(action, HistoryAction::Latest) {
            self.page_anchor = None;
            return;
        }
        let ordered = self.ordered();
        let end = self.page_end(&ordered);
        let end = match action {
            HistoryAction::Older => end
                .saturating_sub(HISTORY_STEP)
                .max(ordered.len().min(HISTORY_PAGE)),
            HistoryAction::Newer => (end + HISTORY_STEP).min(ordered.len()),
            _ => end,
        };
        self.page_anchor = end.checked_sub(1).map(|index| ordered[index].id);
    }

    pub fn seek(&mut self, ms: u64) {
        if self.entries.len() <= HISTORY_PAGE {
            return;
        }
        let rows = self.ordered();
        let index = rows
            .partition_point(|c| c.start_ms <= ms as i64)
            .saturating_sub(1);
        let end = self.page_end(&rows);
        if index < end.saturating_sub(HISTORY_PAGE) || index >= end {
            let next = (index + HISTORY_STEP).clamp(HISTORY_PAGE, rows.len());
            self.page_anchor = Some(rows[next - 1].id);
        }
    }

    pub fn history_page(&self) -> (Vec<CaptionView<'_>>, HistoryView) {
        let mut entries: Vec<_> = self.entries.iter().collect();
        let count = entries.len();
        let key = |caption: &&Caption| (caption.start_ms, caption.id);
        let end = self.page_anchor.map_or(count, |anchor| {
            let Some(boundary) = entries.iter().find(|caption| caption.id == anchor) else {
                return count.min(HISTORY_PAGE);
            };
            let boundary = key(boundary);
            entries
                .iter()
                .filter(|caption| key(caption) <= boundary)
                .count()
        });
        let start = end.saturating_sub(HISTORY_PAGE);
        // Partition around the selected range, then sort only the visible page.
        if end < count {
            entries.select_nth_unstable_by_key(end, key);
        }
        let entries = &mut entries[..end];
        if start > 0 {
            entries.select_nth_unstable_by_key(start, key);
        }
        let page = &mut entries[start..];
        page.sort_unstable_by_key(key);
        let summary = HistoryView {
            older_count: start,
            newer_count: count - end,
            evicted: self.evicted,
            translation_omitted: self.translation_omitted,
            preview_skipped: self.preview_skipped,
            following: self.page_anchor.is_none(),
        };
        (page.iter().map(|caption| caption.view()).collect(), summary)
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
            final_input: caption.final_input,
            revision: caption.revision,
            has_translation_source: !caption.candidate().is_empty(),
            translation_was_final: (!caption.korean.is_empty())
                .then_some(caption.translated_as_final),
            translating: caption.translating,
            status: caption.status(),
            english: Cow::Borrowed(&caption.english),
            korean: Cow::Borrowed(&caption.korean),
            reason: Cow::Borrowed(caption.reason()),
        })
    }

    pub fn evaluation_pending(&self) -> (usize, usize) {
        let translation = self
            .entries
            .iter()
            .filter(|caption| caption.translating || caption.awaits_translation())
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
        let text = text.trim();
        if text.is_empty() || end_ms < start_ms {
            return;
        }
        let mut index = self
            .entries
            .iter()
            .position(|caption| caption.source_ids.contains(&id));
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
            if self.entries.len() >= MAX_CAPTIONS {
                let evicted = self.entries.remove(0);
                if evicted.final_input && evicted.translated_source != evicted.english {
                    self.translation_omitted += 1;
                }
                self.evicted_archive.push(evicted.archive());
                self.dropped += 1;
                self.evicted += 1;
            }
            self.entries.push(Caption {
                id,
                source,
                source_ids: vec![id],
                speaker: None,
                speaker_stage: None,
                speaker_pending: false,
                speaker_filled: false,
                start_ms,
                end_ms,
                english: String::new(),
                alternatives: Vec::new(),
                korean: String::new(),
                translated_source: String::new(),
                translated_as_final: false,
                preview_omits_duration: false,
                rejected_context: Vec::new(),
                preview_text: String::new(),
                next_preview: now + Duration::from_millis(160),
                ready_after: now,
                unchanged_since: now,
                final_input: false,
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
            });
            index = Some(self.entries.len() - 1);
        }
        let caption = &mut self.entries[index.unwrap()];
        if caption.final_input
            && (!is_final || (caption.english == text && !caption.joined_fragment))
        {
            return;
        }
        self.translation_queue_empty = false;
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
        for candidate in [&caption.preview_text, &complete_clause(text)] {
            if source_prefix(candidate, text) && candidate.len() > preview.len() {
                preview = candidate.clone();
            }
        }
        // Growing text does not invalidate work already sent for a usable prefix.
        // Keep that request active until its result, then schedule the longer prefix.
        // A final spelling correction over the same words supersedes that request.
        let same_range_correction =
            is_final && caption.candidate() != text && source_prefix(text, caption.candidate());
        if !caption.candidate().is_empty()
            && (!source_prefix(caption.candidate(), text) || same_range_correction)
        {
            caption.translating = false;
            caption.in_flight_source.clear();
            caption.retry_requested = false;
            caption.rejected_context.clear();
            caption.revision += 1;
            caption.failed = false;
            caption.needs_review = false;
            caption.failure_reason.clear();
            caption.check = Check::None;
            caption.check_source.clear();
            caption.check_reason.clear();
            if !joined_fragment {
                caption.start_ms = start_ms;
            }
        }
        if caption.english != text {
            caption.unchanged_since = now;
        }
        if is_final && !caption.final_input {
            if text.split_whitespace().count() <= 2
                && !(text.ends_with(['.', '!'])
                    && crate::translation::is_standalone_acknowledgment(text))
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
        let next_candidate = if is_final { text } else { preview.as_str() };
        if caption.failed
            && is_caption_review(&caption.failure_reason)
            && !next_candidate.is_empty()
            && next_candidate != caption.candidate()
        {
            caption.failed = false;
            caption.needs_review = false;
            caption.failure_reason.clear();
            caption.retry_requested = false;
        }
        caption.preview_text = preview;
        caption.english = text.to_string();
        caption.final_input = is_final;
        caption.end_ms = end_ms;
        caption.qwen_available = qwen_available;
        if is_final {
            caption.alternatives = alternatives;
            caption.joined_fragment = joined_fragment;
        }
        if caption.is_confirmed_question(&caption.translated_source) {
            let marked = with_question_mark(&caption.korean);
            if marked != caption.korean {
                caption.korean = marked;
                caption.revised = true;
            }
        }
        caption.refresh_check();
        self.limit_pending(now);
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

    pub fn recover_speaker(&mut self, id: u64, profile: &Profile) {
        if let Some(caption) = self.entries.iter_mut().find(|c| c.source_ids == [id])
            && caption.final_input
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
            let profile = if caption.final_input && caption.end_ms <= through_ms {
                crate::speakers::dominant_profile(spans, caption.start_ms, caption.end_ms)
            } else if caption.speaker.is_none() && observed_end - caption.start_ms >= 1_000 {
                // Give long utterances a provisional label from committed audio,
                // without bouncing among names while the caption is still growing.
                crate::speakers::dominant_profile(spans, caption.start_ms, observed_end)
            } else {
                continue;
            };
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
                    && caption.final_input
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

    fn limit_pending(&mut self, now: Instant) {
        let mut translations = self
            .entries
            .iter()
            .filter(|caption| caption.pending(now))
            .count();
        if translations > MAX_PENDING {
            for caption in self
                .entries
                .iter_mut()
                .filter(|caption| caption.pending(now))
            {
                if !caption.final_input {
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

    pub fn next_translation_with_previews(
        &mut self,
        now: Instant,
        allow_previews: bool,
        coalesce_previews: bool,
    ) -> Option<Work> {
        if self.translation_queue_empty {
            return None;
        }
        // Let a new line or final correction take precedence over refreshing a
        // visible draft. Age overdue drafts back into the same queue.
        let mut has_waiting = false;
        let index = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, caption)| {
                if !caption.awaits_translation() {
                    return false;
                }
                has_waiting = true;
                (caption.final_input || allow_previews)
                    && caption.translation_ready(now)
                    && (!coalesce_previews || !caption.coalesce_preview(now))
            })
            .min_by_key(|(_, caption)| {
                let update = !caption.final_input && !caption.korean.is_empty();
                (
                    update && now < caption.next_preview + UPDATE_INTERVAL,
                    caption.next_preview,
                )
            })
            .map(|(index, _)| index);
        // A delayed or temporarily blocked preview can become eligible without a new event.
        self.translation_queue_empty = !has_waiting;
        let index = index?;
        let current = &self.entries[index];
        let mut preceding: Vec<_> = self
            .entries
            .iter()
            .filter(|caption| {
                caption.id != current.id
                    && caption.source == current.source
                    && caption.final_input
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
                {
                    caption.korean.clone()
                } else {
                    String::new()
                },
            })
            .collect::<Vec<_>>();
        let caption = &mut self.entries[index];
        caption.translating = true;
        caption.in_flight_source = caption.candidate().to_string();
        caption.next_preview = now + PREVIEW_INTERVAL;
        Some(Work {
            id: caption.id,
            revision: caption.revision,
            text: caption.candidate().to_string(),
            is_final: caption.final_input,
            context: context.into_iter().rev().collect(),
            rejected_context: caption.rejected_context.clone(),
            duration_draft: (caption.final_input
                && caption.preview_omits_duration
                && caption.translated_source == caption.english)
                .then(|| caption.korean.clone()),
            diagnostics: TranslationDiagnostics::default(),
        })
    }

    pub fn translated(&mut self, work: &Work, result: Result<String, String>) -> bool {
        let Some(caption) = self
            .entries
            .iter_mut()
            .find(|caption| caption.id == work.id)
        else {
            return false;
        };
        if caption.revision == work.revision && caption.in_flight_source == work.text {
            caption.translating = false;
            caption.in_flight_source.clear();
            self.translation_queue_empty = false;
        }
        if !caption.can_apply_translation(work) {
            return false;
        }
        self.translation_queue_empty = false;
        let retry_final = caption.final_input && !work.is_final;
        match result {
            Ok(text) if !text.trim().is_empty() => {
                caption.retry_requested = false;
                caption.failed = false;
                caption.needs_review = false;
                caption.failure_reason.clear();
                if let Some(reason) = work.diagnostics.review(&work.text, &text) {
                    if retry_final {
                        caption.retry_requested = true;
                        return true;
                    }
                    caption.failed = true;
                    caption.needs_review = true;
                    caption.failure_reason = reason.into();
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
                caption.korean = text;
                caption.translated_source = work.text.clone();
                caption.translated_as_final = work.is_final;
                if caption.final_input && caption.english == work.text {
                    caption.rejected_context.clear();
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
                        return true;
                    }
                }
                if retry_final || caption.candidate() != work.text {
                    caption.retry_requested = true;
                    return true;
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
                    return true;
                }
                caption.failed = true;
                let message = result
                    .err()
                    .filter(|message| !message.trim().is_empty())
                    .unwrap_or_else(|| "빈 번역 응답을 받았습니다.".into());
                caption.failure_reason =
                    format!("한국어 번역을 사용할 수 없습니다: {}", message.trim());
            }
            _ => {}
        }
        true
    }

    /// Whether a result or fallback for this request can still apply to the source.
    #[cfg(test)]
    fn source_has_work(&self, work: &Work) -> bool {
        self.entries
            .iter()
            .any(|caption| caption.can_apply_translation(work))
    }

    /// Retry translation failures without clearing independent source uncertainties.
    pub fn retry_failed_translations(&mut self) {
        self.translation_queue_empty = false;
        for caption in &mut self.entries {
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
                revision: caption.revision,
                text: caption.check_source.clone(),
                is_final: caption.final_input,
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
        self.translation_queue_empty = false;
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
                caption.english = corrected.to_string();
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
        self.translation_queue_empty = false;
        for caption in &mut self.entries {
            if (caption.english != caption.translated_source || caption.retry_requested)
                && !caption.failed
            {
                caption.failed = true;
                caption.failure_reason = "번역 중지 시점까지 받은 원문입니다.".into();
            }
            caption.final_input = true;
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

fn complete_clause(text: &str) -> String {
    text.char_indices()
        .rfind(|(index, ch)| {
            matches!(ch, '.' | '?' | '!' | ',' | ';' | ':')
                && text[index + ch.len_utf8()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        })
        .map(|(index, ch)| &text[..index + ch.len_utf8()])
        .filter(|clause| {
            clause.split_whitespace().count()
                >= if clause.ends_with(['.', '?', '!']) {
                    3
                } else {
                    4
                }
        })
        .unwrap_or("")
        .to_string()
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
