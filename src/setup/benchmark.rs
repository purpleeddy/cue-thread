//! A paced local check of the selected route. Keep cold start separate from speech latency.
mod clips;
mod failure;
use super::{Models, Result, performance::Context};
use crate::{
    captions::{Captions, PreviewPolicy, Work},
    live::InputSource,
    recognition::{Language, RecognitionMode},
    sentences::{Finality, Piece},
    translation::translate_for_target,
};
pub(super) use clips::FINGERPRINT;
use clips::{EN, KO};
pub(super) use failure::{Failure, Stage};
use serde::{Deserialize, Serialize};
use std::{
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ContentIssue {
    Recognition,
    Translation,
    Both,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sample {
    pub slow: bool,
    pub needs_review: bool,
    pub content_warning: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_issue: Option<ContentIssue>,
    pub asr_ratio: f64,
    pub source_ms: u64,
    pub first_ms: Option<u64>,
    pub request_ms: u64,
    pub final_request_ms: u64,
    pub final_asr_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_final_asr_ms: Option<u64>,
    pub final_ms: u64,
    pub warm_ms: u64,
    pub audio_ms: u64,
    pub clips: u8,
}

impl Sample {
    // A missing source fact cannot also diagnose the translator. A control
    // clip exercises recognition and passthrough only.
    fn check_content(
        &mut self,
        clip: clips::Clip,
        text: &str,
        result: &str,
        english: bool,
        control: bool,
    ) {
        let issue = if !clip.matches(text, english == control) {
            ContentIssue::Recognition
        } else if !control && !clip.matches(result, english) {
            ContentIssue::Translation
        } else {
            return;
        };
        self.content_warning = true;
        self.content_issue = Some(match self.content_issue {
            Some(previous) if previous != issue => ContentIssue::Both,
            _ => issue,
        });
    }

    pub fn valid(&self) -> bool {
        self.asr_ratio > 0.
            && self.asr_ratio.is_finite()
            && self.source_ms > 0
            && self.request_ms > 0
            && self.final_asr_ms <= self.final_request_ms
            && self
                .peak_final_asr_ms
                .is_none_or(|peak| (self.final_asr_ms..=self.final_ms).contains(&peak))
            && self.final_request_ms <= self.final_ms
            && self.first_ms.is_some_and(|ms| ms >= self.request_ms)
            && (self.content_warning || self.content_issue.is_none())
            && (10_000..=20_000).contains(&self.audio_ms)
            && (2..=3).contains(&self.clips)
    }

    fn record_final(
        &mut self,
        duration: Duration,
        asr: Duration,
        request: Duration,
        end: Duration,
    ) {
        let lag = |t: Duration| t.saturating_sub(duration).as_millis() as u64;
        // The slowest recognition and the slowest translation can be on different clips.
        let asr_ms = lag(asr.min(request));
        self.peak_final_asr_ms = Some(self.peak_final_asr_ms.unwrap_or_default().max(asr_ms));
        if lag(end) > self.final_ms {
            self.final_ms = lag(end);
            self.final_request_ms = lag(request);
            self.final_asr_ms = asr_ms;
        }
    }
}

pub(super) fn pcm(bytes: &[u8]) -> Vec<i16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
        .collect()
}

fn matches_language(text: &str, english: bool) -> bool {
    !text.contains(char::REPLACEMENT_CHARACTER)
        && if english {
            crate::translation::latin_only(text) && text.bytes().any(|c| c.is_ascii_alphabetic())
        } else {
            text.chars().any(|c| ('가'..='힣').contains(&c))
        }
}

fn valid_pair(source: &str, output: &str, english: bool, control: bool, flagged: bool) -> bool {
    !flagged
        && matches_language(source, english == control)
        && matches_language(output, english)
        && if control {
            output.trim() == source.trim()
        } else {
            output.trim() != source.trim()
        }
}

// A rejected translation is evidence about this pair, not an engine outage.
fn reviewed(result: Result<String>) -> Result<String> {
    match result {
        Err(message) if crate::translation::is_caption_review(&message) => Ok(String::new()),
        other => other,
    }
}

// A language match alone does not make an unstable fragment visible. Feed
// each hypothesis through the same draft selection used by a live meeting.
fn first_preview(
    captions: &mut Captions,
    text: &str,
    end_ms: Option<i64>,
    now: Instant,
) -> Option<Work> {
    if let Some(end_ms) = end_ms {
        let piece = Piece {
            id: 1,
            start_ms: 0,
            end_ms,
            finality: Finality::Draft,
            text: text.to_owned(),
        };
        captions.ingest_piece(InputSource::System, &piece, Vec::new(), false, now);
    }
    // A debounce can expire while the recognizer buffers more audio.
    captions
        .next_for_inputs(now, [true, false], false, PreviewPolicy::Baseline)
        .map(|(work, _)| work)
}

pub(super) fn run(models: &mut Models, context: Context) -> std::result::Result<Sample, Failure> {
    let context = context.sample();
    let english = context.target == Language::En;
    let auto = context.recognition == RecognitionMode::Auto;
    models.set_english_captions(english);
    models.set_bilingual_recognition(auto);
    models.set_korean_recognition(context.recognition == RecognitionMode::Ko);
    let cold = Instant::now();
    // Both loaders use the same cached probe. Keep it inside cold start.
    if let Some(issue) = Failure::runtime(&models.runtime_status()) {
        return Err(issue);
    }
    models
        .stream_start()
        .map_err(|e| Stage::RecognitionLoad.failed(&e))?;
    models
        .prepare_translation()
        .map_err(|e| Stage::TranslationLoad.failed(&e))?;
    let warmup = if english {
        "회의를 시작해 주세요."
    } else {
        "Please start the meeting."
    };
    reviewed(translate_for_target(models, warmup, &[], true, english).0)
        .map_err(|e| Stage::TranslationInference.failed(&e))?;
    let mut stats = Sample {
        warm_ms: cold.elapsed().as_millis() as u64,
        ..Sample::default()
    };
    let (translated, original) = if english { (KO, EN[1]) } else { (EN, KO[1]) };
    let mut compute = Duration::ZERO;
    let mut translated_ms = 0;
    for (i, clip) in translated
        .into_iter()
        .chain(auto.then_some(original))
        .enumerate()
    {
        if i != 0 {
            models
                .stream_start()
                .map_err(|e| Stage::RecognitionInference.failed(&e))?;
        }
        let control = i == translated.len();
        let data = pcm(clip.audio);
        let mut captions = Captions::default();
        captions.english_target = english;
        let mut text = String::new();
        let mut source = None;
        let mut first = None;
        let start = Instant::now();
        let mut sent = 0;
        let mut asr_ready = Duration::ZERO;
        for chunk in data.chunks(8000) {
            sent += chunk.len();
            let due = Duration::from_micros((sent * 1_000_000 / 16000) as u64);
            thread::sleep(due.saturating_sub(start.elapsed()));
            let last = sent == data.len();
            let tick = Instant::now();
            let update = models
                .stream_append(chunk, last)
                .map_err(|e| Stage::RecognitionInference.failed(&e))?;
            if !control {
                // The preview blocks this probe but not the live ASR worker.
                // Reconstruct the ASR queue from chunk arrivals and service times.
                let cost = tick.elapsed();
                compute += cost;
                asr_ready = asr_ready.max(due) + cost;
            }
            if last && (!update.is_final || update.text.trim().is_empty()) {
                return Err(Failure::NO_TRANSCRIPT);
            }
            if update.text.trim().is_empty() {
                continue;
            }
            let end_ms = update.decoded_end_ms(due.as_millis() as i64);
            if end_ms.is_some() {
                source.get_or_insert(start.elapsed());
                text = update.text;
            }
            if !control
                && !last
                && first.is_none()
                && let Some(mut work) = first_preview(&mut captions, &text, end_ms, Instant::now())
            {
                let request = start.elapsed();
                let (result, diagnostics) =
                    translate_for_target(models, &work.text, &[], false, english);
                // A later successful final cannot recover timing lost to a
                // worker restart. Ordinary draft rejections still go to captions.
                if let Err(message) = &result
                    && let Some(issue) = Stage::TranslationInference.timeout(message)
                {
                    return Err(issue);
                }
                work.diagnostics = diagnostics;
                if result.as_ref().is_ok_and(|s| {
                    let flagged = work.diagnostics.review(&work.text, s).is_some();
                    valid_pair(&work.text, s, english, false, flagged)
                }) {
                    first = Some((request, start.elapsed()));
                }
                captions.translated(&work, result);
            }
        }
        let request = start.elapsed();
        let (result, diagnostics) = translate_for_target(models, &text, &[], true, english);
        let result = reviewed(result).map_err(|e| Stage::TranslationInference.failed(&e))?;
        stats.needs_review |= !valid_pair(
            &text,
            &result,
            english,
            control,
            diagnostics.review(&text, &result).is_some(),
        );
        let duration = Duration::from_micros((sent * 1_000_000 / 16000) as u64);
        let elapsed = start.elapsed();
        // Keep reference matching outside the measured interval.
        stats.check_content(clip, &text, &result, english, control);
        stats.clips += 1;
        stats.audio_ms += duration.as_millis() as u64;
        // Same-language controls verify passthrough but never change speed estimates.
        if control {
            continue;
        }
        translated_ms += duration.as_millis() as u64;
        stats.source_ms = stats
            .source_ms
            .max(source.unwrap_or(elapsed).as_millis() as u64);
        // Pair each worst latency with its own request, even on different clips.
        stats.record_final(duration, asr_ready, request, elapsed);
        let (request, first) = first.unwrap_or((request, elapsed));
        let first_ms = first.as_millis() as u64;
        if stats.first_ms.is_none_or(|ms| first_ms > ms) {
            stats.request_ms = request.as_millis() as u64;
            stats.first_ms = Some(first_ms);
        }
    }
    stats.asr_ratio = compute.as_secs_f64() * 1000. / translated_ms as f64;
    stats.slow =
        stats.asr_ratio >= 1. || stats.final_ms > 2000 || stats.first_ms.is_none_or(|ms| ms > 4500);
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_deadlines_use_the_same_failure_stage_as_a_final() {
        use crate::models::{MT_LOAD_TIMEOUT_MESSAGE, MT_TIMEOUT_MESSAGE};
        let draft = Stage::TranslationInference;
        assert_eq!(
            draft.timeout(MT_LOAD_TIMEOUT_MESSAGE),
            Some(Stage::TranslationLoad.failed(MT_LOAD_TIMEOUT_MESSAGE))
        );
        assert_eq!(
            draft.timeout(MT_TIMEOUT_MESSAGE),
            Some(draft.failed(MT_TIMEOUT_MESSAGE))
        );
        assert_eq!(draft.timeout("unusable draft"), None);
    }

    #[test]
    fn missing_facts_are_attributed_before_comparing_another_model() {
        let source = "Three people were in the car. Nobody was hurt.";
        let translation = "차에 세 명이 있었고 다친 사람은 없었습니다.";
        let mut sample = Sample::default();
        sample.check_content(EN[1], source, translation, false, false);
        sample.check_content(
            EN[1],
            source,
            "세 명 모두 부상을 입지 않았습니다.",
            false,
            false,
        );
        assert!(!sample.content_warning);
        sample.check_content(EN[1], source, "차에 두 명이 있었습니다.", false, false);
        assert_eq!(sample.content_issue, Some(ContentIssue::Translation));
        let mut sample = Sample::default();
        sample.check_content(
            EN[1],
            source,
            "세 명 모두 무사하지 않았습니다.",
            false,
            false,
        );
        assert_eq!(sample.content_issue, Some(ContentIssue::Translation));
        sample.check_content(EN[1], "Two people.", "", false, false);
        assert_eq!(sample.content_issue, Some(ContentIssue::Both));

        let mut control = Sample::default();
        control.check_content(
            KO[1],
            "작별이 아니라 새로운 장애의 시작입니다.",
            "",
            false,
            true,
        );
        assert_eq!(control.content_issue, Some(ContentIssue::Recognition));
        control.check_content(
            EN[1],
            "Two people.",
            "차에 두 명이 있었습니다.",
            false,
            false,
        );
        assert_eq!(control.content_issue, Some(ContentIssue::Recognition));
        assert!(control.content_warning);
        control.check_content(KO[0], "70km에서 100km", "60 km to 100 km", true, false);
        assert_eq!(control.content_issue, Some(ContentIssue::Both));
    }

    #[test]
    fn benchmark_waits_for_a_translatable_korean_clause() {
        let mut captions = Captions::default();
        captions.english_target = true;
        let start = Instant::now();
        let mut push = |text: &str, ms: u64| {
            first_preview(
                &mut captions,
                text,
                Some(ms as i64),
                start + Duration::from_millis(ms),
            )
        };
        assert!(push("승인을 받기 전에는", 1500).is_none());
        assert!(push("승인을 받기 전에는 배포하면 안", 2000).is_none());
        let work = push("승인을 받기 전에는 배포하면 안 됩니다.", 3000).unwrap();
        assert!(work.text.ends_with("안 됩니다."));
    }

    #[test]
    fn buffered_audio_can_release_a_waiting_clause_but_cannot_confirm_a_prefix() {
        let start = Instant::now();
        for (text, ready) in [
            ("All tests passed.", true),
            ("We expect demand to rise", false),
        ] {
            let mut captions = Captions::default();
            assert!(first_preview(&mut captions, text, Some(1500), start).is_none());
            let later = start + Duration::from_millis(500);
            assert_eq!(
                first_preview(&mut captions, text, None, later).is_some(),
                ready
            );
        }
    }

    #[test]
    fn preview_blocking_is_not_recognition_time() {
        let ms = Duration::from_millis;
        let mut sample = Sample::default();
        sample.record_final(ms(6000), ms(7700), ms(7700), ms(7800));
        sample.record_final(ms(5280), ms(5380), ms(7100), ms(7250));
        assert_eq!(sample.final_ms, 1970);
        assert_eq!(sample.final_request_ms, 1820);
        assert_eq!(sample.final_asr_ms, 100);
        assert_eq!(sample.peak_final_asr_ms, Some(1700));
    }

    #[test]
    fn quality_review_does_not_mark_the_engine_unavailable() {
        for message in [
            crate::translation::SCRIPT_REVIEW,
            crate::translation::INVALID_KOREAN,
            crate::translation::INVALID_ENGLISH,
            crate::translation::INVALID_OUTPUT,
        ] {
            assert!(reviewed(Err(message.into())).unwrap().is_empty());
        }
        assert!(reviewed(Err("engine failed".into())).is_err());
    }

    #[test]
    fn both_directions_require_a_real_translation_and_a_verbatim_control() {
        for (source, target, english) in [
            ("Please wait.", "기다려 주세요.", false),
            ("기다려 주세요.", "Please wait.", true),
        ] {
            assert!(valid_pair(source, target, english, false, false));
            assert!(valid_pair(target, target, english, true, false));
            assert!(!valid_pair(target, target, english, false, false));
            assert!(!valid_pair(source, target, english, true, false));
            assert!(!valid_pair(source, target, english, false, true));
            assert!(!valid_pair(source, "", english, false, false));
            assert!(!valid_pair(
                &format!("{source}�"),
                target,
                english,
                false,
                false
            ));
        }
    }

    #[test]
    fn samples_are_distinct_audible_and_bounded() {
        for clip in EN.into_iter().chain(KO) {
            assert_eq!(clip.audio.len() % 2, 0);
            assert!(pcm(clip.audio).iter().any(|x| x.unsigned_abs() > 4000));
        }
        for clips in [[EN[0], EN[1], KO[1]], [KO[0], KO[1], EN[1]]] {
            assert_ne!(clips[0].audio, clips[1].audio);
            assert_ne!(clips[1].audio, clips[2].audio);
            let duration = clips.iter().map(|a| a.audio.len()).sum::<usize>() / 32;
            assert!((15000..=20000).contains(&duration));
        }
    }
}
