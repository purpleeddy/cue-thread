//! Offline aggregation of the evaluator's UI ticks, including the final drain.
//! The journal already owns the latest caption text. No extra text is stored.
use super::{CaptionStatus, EvaluationCaption, Journal};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Default, Serialize)]
pub(super) struct Timing {
    first_seen_wall_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_english_wall_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_korean_wall_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_final_wall_ms: Option<u64>,
    // Keep the original timing fields in the two JSONL files.
    #[serde(skip)]
    current_pair_wall_ms: Option<u64>,
    #[serde(skip)]
    stable_final_wall_ms: Option<u64>,
    #[serde(skip)]
    start_changed: bool,
    #[serde(skip)]
    first_pair_replaced: bool,
}

impl Timing {
    pub(super) fn new(wall_ms: u64) -> Self {
        Self {
            first_seen_wall_ms: wall_ms,
            ..Self::default()
        }
    }

    pub(super) fn observe(
        &mut self,
        previous: Option<&EvaluationCaption<'_>>,
        caption: &EvaluationCaption<'_>,
        wall_ms: u64,
    ) {
        if !caption.english.is_empty() {
            self.first_english_wall_ms.get_or_insert(wall_ms);
        }
        if !caption.korean.is_empty() {
            self.first_korean_wall_ms.get_or_insert(wall_ms);
        }
        if caption.status == CaptionStatus::Final {
            self.first_final_wall_ms.get_or_insert(wall_ms);
        }

        self.start_changed |= previous.is_some_and(|prior| prior.start_ms != caption.start_ms);
        let text_changed = previous
            .is_none_or(|prior| prior.english != caption.english || prior.korean != caption.korean);
        // Track the current uninterrupted pair even before confirmation.
        // A withdrawn prefix or an edit to either language starts a new run.
        let empty = caption.korean.trim().is_empty();
        self.first_pair_replaced |= text_changed && self.current_pair_wall_ms.is_some();
        if empty {
            self.current_pair_wall_ms = None;
        } else if text_changed {
            self.current_pair_wall_ms = Some(wall_ms);
        }

        // Only a continuous final state for the same translation counts.
        // A speaker label or a bookkeeping update can arrive much later.
        if caption.status != CaptionStatus::Final || !caption.final_input || empty {
            self.stable_final_wall_ms = None;
        } else if self.stable_final_wall_ms.is_none()
            || text_changed
            || previous.is_some_and(|prior| prior.end_ms != caption.end_ms)
        {
            self.stable_final_wall_ms = Some(wall_ms);
        }
    }

    fn delays(&self, caption: &EvaluationCaption<'_>) -> [Option<u64>; 3] {
        // The retained segment and the wall clock are both clip-relative.
        // A corrected onset may have moved past an already visible draft.
        // Count those displays separately instead of inventing zero delays.
        let start = caption.start_ms.max(0) as u64;
        let end = caption.end_ms.max(0) as u64;
        [
            self.first_english_wall_ms
                .and_then(|t| t.checked_sub(start)),
            self.first_korean_wall_ms.and_then(|t| t.checked_sub(start)),
            self.stable_final_wall_ms.map(|t| t.saturating_sub(end)),
        ]
    }
}

#[derive(Default, Serialize)]
struct Coverage {
    // All retained captions, including rows that never reached final input.
    retained: usize,
    never_korean: usize,
    start_changed: usize,
    first_english_before_start: usize,
    first_korean_before_start: usize,
    // Closed input = final_korean.count + untranslated + uncertain + pending.
    final_input: usize,
    // Subset closed locally after interruption or suffix reconstruction.
    local_only_input: usize,
    untranslated: usize,
    uncertain: usize,
    pending: usize,
    // Only successful final translations have a final pair to match.
    first_pair_replaced: usize,
    first_matching_korean_before_start: usize,
}

pub(super) fn distribution(mut samples: Vec<u64>) -> Value {
    samples.sort_unstable();
    let count = samples.len();
    let rank = |p: usize| (count > 0).then(|| samples[(count * p).div_ceil(100) - 1]);
    json!({
        "count": count,
        "p50_ms": rank(50),
        "p95_ms": rank(95),
        "max_ms": samples.last(),
    })
}

impl Journal {
    pub(super) fn caption_latency(&self) -> Value {
        // Use the same population as captions.jsonl. This keeps evicted
        // captions but excludes intentional withdrawals and superseded drafts.
        let mut english = Vec::new();
        let mut korean = Vec::new();
        let mut matching_korean = Vec::new();
        let mut final_korean = Vec::new();
        let mut after_voice = Vec::new();
        let mut coverage = Coverage {
            retained: self.latest.len(),
            ..Coverage::default()
        };
        for (id, caption) in &self.latest {
            let timing = &self.times[id];
            let [first_en, first_ko, last_ko] = timing.delays(caption);
            english.extend(first_en);
            korean.extend(first_ko);
            coverage.never_korean += usize::from(timing.first_korean_wall_ms.is_none());
            coverage.start_changed += usize::from(timing.start_changed);
            coverage.first_english_before_start +=
                usize::from(timing.first_english_wall_ms.is_some() && first_en.is_none());
            coverage.first_korean_before_start +=
                usize::from(timing.first_korean_wall_ms.is_some() && first_ko.is_none());

            if !caption.final_input {
                continue;
            }
            coverage.final_input += 1;
            coverage.local_only_input += usize::from(caption.local_only_input);
            if let Some(delay) = last_ko {
                final_korean.push(delay);
                // Joined captions keep the first part's ID. Their last ASR
                // boundary is unambiguous on the input's own time line.
                // Hard splits without a quiet tail have no measured offset.
                let boundary = (caption.source.index(), caption.end_ms);
                if let Some(quiet_ms) = self.quiet_at_end_ms.get(&boundary)
                    && let Some(voice_end) = caption.end_ms.checked_sub(*quiet_ms)
                    && voice_end >= caption.start_ms.max(0)
                    && let Some(wait) = timing
                        .stable_final_wall_ms
                        .and_then(|t| t.checked_sub(voice_end as u64))
                {
                    after_voice.push(wait);
                }
                coverage.first_pair_replaced += usize::from(timing.first_pair_replaced);
                let start = caption.start_ms.max(0) as u64;
                if let Some(age) = timing
                    .current_pair_wall_ms
                    .and_then(|t| t.checked_sub(start))
                {
                    matching_korean.push(age);
                } else {
                    coverage.first_matching_korean_before_start += 1;
                }
            } else {
                match caption.status {
                    CaptionStatus::Final | CaptionStatus::Untranslated => {
                        coverage.untranslated += 1
                    }
                    CaptionStatus::Uncertain => coverage.uncertain += 1,
                    CaptionStatus::Partial
                    | CaptionStatus::Translating
                    | CaptionStatus::Checking => coverage.pending += 1,
                }
            }
        }
        json!({
            "coverage": coverage,
            "first_english": distribution(english),
            "first_korean": distribution(korean),
            "first_matching_korean": distribution(matching_korean),
            "final_korean": distribution(final_korean),
            "final_korean_from_last_voice": distribution(after_voice),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        captions::Captions,
        speakers::{Profile, Stage},
    };
    use std::time::Instant;

    #[test]
    fn nearest_rank_rounds_up_and_keeps_empty_statistics_null() {
        assert_eq!(
            distribution(vec![]),
            json!({"count":0, "p50_ms":null, "p95_ms":null, "max_ms":null})
        );
        assert_eq!(
            distribution((1..=20).rev().collect()),
            json!({"count":20, "p50_ms":10, "p95_ms":19, "max_ms":20})
        );
        assert_eq!(
            distribution((1..=21).rev().collect()),
            json!({"count":21, "p50_ms":11, "p95_ms":20, "max_ms":21})
        );
        assert_eq!(distribution(vec![0])["p95_ms"], 0);
    }

    fn snapshot(captions: &Captions) -> EvaluationCaption<'static> {
        captions.evaluation_snapshot().next().unwrap().into_owned()
    }

    fn journal(out: &tempfile::TempDir, now: Instant) -> Journal {
        let options = super::super::Options::parse(vec![
            "fixture.wav".into(),
            "--out".into(),
            out.path().to_str().unwrap().into(),
            "--start-ms".into(),
            "65000".into(),
        ])
        .unwrap();
        Journal::open(&options, now).unwrap()
    }

    #[test]
    fn aggregate_preserves_preview_times_and_uses_clip_relative_coordinates_after_eviction() {
        let out = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut journal = journal(&out, now);
        let mut rows = Captions::default();
        let text = "Where is the ticket?";
        rows.ingest(1, 300, 1_000, false, text, vec![], false, now);
        let job = rows
            .next_translation(now + std::time::Duration::from_secs(1))
            .unwrap();
        assert!(rows.translated(&job, Ok("표는 어디에 있습니까?".into())));
        let preview = snapshot(&rows);
        let mut timing = Timing::new(1_500);
        timing.observe(None, &preview, 1_500);
        assert_eq!(timing.delays(&preview), [Some(1_200), Some(1_200), None]);
        rows.ingest(1, 300, 1_800, true, text, vec![], false, now);
        let done = snapshot(&rows);
        timing.observe(Some(&preview), &done, 2_100);
        journal.latest.insert(1, done);
        journal.times.insert(1, timing);
        journal.visible.insert(1);
        journal.captions(&Captions::default(), 3_000, true).unwrap();
        let first = json!({"count":1,"p50_ms":1200,"p95_ms":1200,"max_ms":1200});
        assert_eq!(
            journal.caption_latency(),
            json!({
                "coverage": {
                    "retained":1, "never_korean":0, "start_changed":0,
                    "first_english_before_start":0, "first_korean_before_start":0,
                    "final_input":1, "local_only_input":0, "untranslated":0, "uncertain":0, "pending":0,
                    "first_pair_replaced":0, "first_matching_korean_before_start":0
                },
                "first_english":first, "first_korean":first,
                "first_matching_korean":first,
                "final_korean":{"count":1,"p50_ms":300,"p95_ms":300,"max_ms":300},
                "final_korean_from_last_voice":distribution(vec![])
            })
        );
        let source = journal.latest[&1].source.index();
        journal.quiet_at_end_ms.insert((1 - source, 1_800), 480);
        journal.quiet_at_end_ms.insert((source, 1_790), 400);
        assert_eq!(
            journal.caption_latency()["final_korean_from_last_voice"]["count"],
            0
        );
        journal.quiet_at_end_ms.insert((source, 1_800), 560);
        let timing = journal.caption_latency();
        assert_eq!(
            timing["final_korean_from_last_voice"],
            distribution(vec![860])
        );
        assert_eq!(timing["final_korean"], distribution(vec![300]));
    }

    #[test]
    fn correct_final_tick_survives_a_late_speaker_but_restarts_for_each_text_or_end_change() {
        let now = Instant::now();
        let mut rows = Captions::default();
        rows.ingest(
            1,
            300,
            1_000,
            true,
            "The train arrived.",
            vec![],
            false,
            now,
        );
        let source = snapshot(&rows);
        let mut t = Timing::new(1_100);
        t.observe(None, &source, 1_100);
        assert_eq!(t.delays(&source), [Some(800), None, None]);
        assert_eq!(
            json!(t),
            json!({"first_seen_wall_ms":1100, "first_english_wall_ms":1100})
        );
        let job = rows.next_translation(now).unwrap();
        assert!(rows.translated(&job, Ok("기차가 왔습니다.".into())));
        let translated = snapshot(&rows);
        t.observe(Some(&source), &translated, 1_250);
        rows.queue_speaker(1, Stage::Final, || true);
        assert!(rows.speaker_identified(
            1,
            Stage::Final,
            Some(Profile {
                id: "speaker".into(),
                name: "Speaker".into(),
                avatar: 0,
                color: 0,
            })
        ));
        let speaker = snapshot(&rows);
        assert!(speaker != translated);
        t.observe(Some(&translated), &speaker, 4_000);
        assert_eq!(t.delays(&speaker), [Some(800), Some(950), Some(250)]);
        assert_eq!(t.current_pair_wall_ms, Some(1_250));

        let mut timing_change = snapshot(&rows);
        timing_change.end_ms = 1_300;
        t.observe(Some(&speaker), &timing_change, 4_100);
        assert_eq!(t.stable_final_wall_ms, Some(4_100));
        assert_eq!(t.current_pair_wall_ms, Some(1_250));
        let mut source_change = snapshot(&rows);
        source_change.end_ms = 1_300;
        source_change.english = "The train arrived!".into();
        t.observe(Some(&timing_change), &source_change, 4_300);
        assert_eq!(t.stable_final_wall_ms, Some(4_300));
        assert_eq!(t.current_pair_wall_ms, Some(4_300));
        let mut target_change = snapshot(&rows);
        target_change.end_ms = 1_300;
        target_change.english = "The train arrived!".into();
        target_change.korean = "기차가 도착했습니다!".into();
        t.observe(Some(&source_change), &target_change, 4_500);
        assert_eq!(t.current_pair_wall_ms, Some(4_500));
        assert_eq!(
            t.delays(&target_change),
            [Some(800), Some(950), Some(3_200)]
        );
        assert_eq!(
            json!(t),
            json!({
                "first_seen_wall_ms":1100, "first_english_wall_ms":1100,
                "first_korean_wall_ms":1250, "first_final_wall_ms":1250
            })
        );
    }

    #[test]
    fn a_failed_or_reopened_caption_keeps_first_displays_but_loses_final_latency() {
        let now = Instant::now();
        let mut rows = Captions::default();
        rows.ingest(
            1,
            300,
            1_000,
            true,
            "The train arrived.",
            vec![],
            false,
            now,
        );
        let job = rows.next_translation(now).unwrap();
        assert!(rows.translated(&job, Ok("기차가 왔습니다.".into())));
        let done = snapshot(&rows);
        let mut t = Timing::new(1_100);
        t.observe(None, &done, 1_100);
        for status in [
            CaptionStatus::Translating,
            CaptionStatus::Untranslated,
            CaptionStatus::Uncertain,
        ] {
            let mut changed = snapshot(&rows);
            changed.status = status;
            t.observe(Some(&done), &changed, 1_200);
            assert_eq!(t.delays(&changed), [Some(800), Some(800), None]);
            t.observe(Some(&changed), &done, 1_500);
            assert_eq!(t.delays(&done), [Some(800), Some(800), Some(500)]);
            assert_eq!(t.current_pair_wall_ms, Some(1_100));
        }
        let mut empty = snapshot(&rows);
        empty.korean = "".into();
        t.observe(Some(&done), &empty, 1_600);
        assert_eq!(t.stable_final_wall_ms, None);
        assert_eq!(t.current_pair_wall_ms, None);
        t.observe(Some(&empty), &done, 1_800);
        assert_eq!(t.current_pair_wall_ms, Some(1_800));
        assert!(t.first_pair_replaced);
    }

    #[test]
    fn missing_translations_stay_in_the_confirmed_denominator() {
        use CaptionStatus::*;
        let out = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut journal = journal(&out, now);
        let mut rows = Captions::default();
        rows.ingest(
            1,
            300,
            1_000,
            true,
            "The train arrived.",
            vec![],
            false,
            now,
        );
        for (id, status, korean) in [
            (1, Final, "기차가 왔습니다."),
            (2, Untranslated, ""),
            (3, Uncertain, "열차가 왔습니다."),
            (4, Checking, "기차가 왔습니다."),
            (5, Translating, ""),
            (6, Partial, ""),
        ] {
            let mut row = snapshot(&rows);
            row.id = id;
            row.final_input = status != Partial;
            row.local_only_input = id == 2;
            row.status = status;
            row.korean = korean.into();
            let mut timing = Timing::new(1_100);
            timing.observe(None, &row, 1_100);
            journal.latest.insert(id, row);
            journal.times.insert(id, timing);
        }
        let stats = journal.caption_latency();
        let coverage = &stats["coverage"];
        assert_eq!(coverage["retained"], 6);
        assert_eq!(coverage["never_korean"], 3);
        assert_eq!(coverage["final_input"], 5);
        assert_eq!(coverage["local_only_input"], 1);
        assert_eq!(coverage["untranslated"], 1);
        assert_eq!(coverage["uncertain"], 1);
        assert_eq!(coverage["pending"], 2);
        assert_eq!(stats["first_korean"]["count"], 3);
        assert_eq!(stats["first_matching_korean"]["count"], 1);
        assert_eq!(stats["final_korean"]["count"], 1);
    }

    #[test]
    fn a_withdrawn_id_cannot_lend_its_translation_time_to_a_new_row() {
        let out = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut journal = journal(&out, now);
        let mut rows = Captions::default();
        let text = "Where is the ticket?";
        rows.ingest(1, 0, 500, false, text, vec![], false, now);
        let job = rows
            .next_translation(now + std::time::Duration::from_secs(1))
            .unwrap();
        assert!(rows.translated(&job, Ok("표는 어디에 있습니까?".into())));
        journal.captions(&rows, 500, false).unwrap();
        assert!(journal.times[&1].current_pair_wall_ms.is_some());

        let withdrawal = crate::sentences::Withdrawal {
            id: 1,
            replacement: None,
        };
        assert!(rows.withdraw(crate::live::InputSource::System, &withdrawal, now));
        journal.captions(&rows, 600, false).unwrap();
        assert_eq!(journal.caption_latency()["coverage"]["retained"], 0);
        rows.ingest(1, 0, 700, true, text, vec![], false, now);
        journal.captions(&rows, 700, true).unwrap();
        assert!(journal.times[&1].current_pair_wall_ms.is_none());
        assert_eq!(journal.caption_latency()["coverage"]["never_korean"], 1);
    }

    #[test]
    fn corrected_starts_cannot_turn_rejected_previews_into_zero_latency() {
        let out = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut journal = journal(&out, now);
        let mut rows = Captions::default();
        rows.ingest(
            1,
            300,
            1_000,
            false,
            "The train arrived.",
            vec![],
            false,
            now,
        );
        for id in [1, 2] {
            let mut preview = snapshot(&rows);
            preview.id = id;
            preview.korean = "기차가 왔습니다.".into();
            let mut timing = Timing::new(1_100);
            timing.observe(None, &preview, 1_100);
            let mut done = snapshot(&rows);
            done.id = id;
            done.start_ms = 1_800;
            done.end_ms = 2_300;
            done.final_input = true;
            done.status = CaptionStatus::Final;
            done.korean = if id == 1 {
                "열차가 도착했습니다."
            } else {
                "기차가 왔습니다."
            }
            .into();
            timing.observe(Some(&preview), &done, 2_500);
            journal.latest.insert(id, done);
            journal.times.insert(id, timing);
        }
        let stats = journal.caption_latency();
        let coverage = &stats["coverage"];
        assert_eq!(coverage["start_changed"], 2);
        assert_eq!(coverage["first_pair_replaced"], 1);
        assert_eq!(coverage["first_english_before_start"], 2);
        assert_eq!(coverage["first_korean_before_start"], 2);
        assert_eq!(coverage["first_matching_korean_before_start"], 1);
        assert_eq!(stats["first_english"], distribution(vec![]));
        assert_eq!(stats["first_korean"], distribution(vec![]));
        assert_eq!(stats["first_matching_korean"], distribution(vec![700]));
        assert_eq!(stats["final_korean"], distribution(vec![200, 200]));
    }
}
