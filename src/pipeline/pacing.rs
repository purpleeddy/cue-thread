//! Local preview backpressure. Finals and source hypotheses always stay on their usual lanes.
use crate::captions::PreviewPolicy;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const CHECK: Duration = Duration::from_millis(250);
const TRANSLATION_LIMIT: Duration = Duration::from_millis(1600);
const SLOW: Duration = Duration::from_secs(10);
const RECOVER: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Usage {
    pub seconds: u32,
    pub recognition: u32,
    pub translation: u32,
}

impl Usage {
    pub fn valid(&self) -> bool {
        self.seconds >= 60 && self.recognition <= self.seconds && self.translation <= self.seconds
    }
}

#[derive(Default)]
pub(super) struct Pacing {
    last: Option<Instant>,
    elapsed: Duration,
    recognition: Duration,
    translation: Duration,
    dispatched: Option<Instant>,
    waiting: Option<Instant>,
    under_load: Duration,
    recovered: Duration,
    pub(super) limited: bool,
    pub warning: Option<&'static str>,
}

impl Pacing {
    pub fn dispatched(&mut self, now: Instant) {
        self.dispatched = Some(now);
    }

    pub fn returned(&mut self) {
        self.dispatched = None;
    }

    pub fn observe(&mut self, now: Instant, asr_late: bool, queued: impl FnOnce() -> bool) {
        let since = now.saturating_duration_since(*self.last.get_or_insert(now));
        if since < CHECK {
            return;
        }
        self.last = Some(now);
        // Sleep and a suspended event loop are not throughput measurements.
        if since > Duration::from_secs(2) {
            self.waiting = None;
            self.under_load = Duration::ZERO;
            self.recovered = Duration::ZERO;
            return;
        }
        if queued() {
            self.waiting.get_or_insert(now);
        } else {
            self.waiting = None;
        }
        let mt_late = [self.waiting, self.dispatched]
            .into_iter()
            .flatten()
            .any(|t| now.saturating_duration_since(t) >= TRANSLATION_LIMIT);
        self.elapsed += since;
        if asr_late {
            self.recognition += since;
        }
        if mt_late {
            self.translation += since;
        }
        if asr_late || mt_late {
            self.recovered = Duration::ZERO;
            self.under_load += since;
            if self.under_load >= SLOW {
                self.limited = true;
                self.warning = Some(if asr_late {
                    "recognition"
                } else {
                    "translation"
                });
            }
        } else {
            self.under_load = Duration::ZERO;
            self.recovered += since;
            if self.recovered >= RECOVER {
                self.limited = false;
            }
        }
    }

    pub fn policy(&self, configured: PreviewPolicy) -> PreviewPolicy {
        match configured {
            PreviewPolicy::Adaptive if self.limited => PreviewPolicy::Conservative,
            PreviewPolicy::Adaptive => PreviewPolicy::Baseline,
            other => other,
        }
    }

    pub fn usage(&self, translated: Duration) -> Option<Usage> {
        // Keep preview pacing on wall time. Only count observed translated
        // speech toward recommendations. A backlog can outlast the speech.
        let seconds = self.elapsed.min(translated).as_secs() as u32;
        let usage = Usage {
            seconds,
            recognition: seconds.min(self.recognition.as_secs() as u32),
            translation: seconds.min(self.translation.as_secs() as u32),
        };
        usage.valid().then_some(usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{captions::Captions, live::InputSource};

    #[test]
    fn only_translated_speech_counts_toward_sustained_usage() {
        let mut pacing = Pacing::default();
        let t = Instant::now();
        for i in 0..=2400 {
            pacing.observe(t + CHECK * i, i <= 80, || false);
        }
        let mut captions = Captions::default();
        assert!(pacing.usage(captions.translated_duration(1)).is_none());

        // Three short replies in ten minutes, with most of the time spent
        // in silence or waiting for a push-to-talk press.
        let source = "Please start the meeting.";
        let output = "회의를 시작해 주세요.";
        let mut add = |id, input, start, end, text: &str, result: &str| {
            captions.ingest_from(input, id, start, end, true, text, vec![], false, t);
            let work = captions
                .next_translation(t + Duration::from_secs(1))
                .unwrap();
            assert!(captions.translated(&work, Ok(result.into())));
            captions.translated_duration(1)
        };
        use InputSource::{Microphone, System};
        for i in 1..=3 {
            let start = i * 100_000;
            let duration = add(i as u64, Microphone, start, start + 4000, source, output);
            assert!(pacing.usage(duration).is_none());
        }
        assert_eq!(add(4, System, 0, 60_000, output, output).as_secs(), 12);
        // Out-of-order simultaneous speech only earns credit once. A long
        // merged caption cannot qualify a session by itself.
        assert_eq!(
            add(5, System, 98_000, 106_000, source, output).as_secs(),
            16
        );
        assert_eq!(
            add(6, System, 350_000, 450_000, source, output).as_secs(),
            28
        );
        for i in 0..4 {
            let start = 460_000 + i * 10_000;
            add(i as u64 + 7, System, start, start + 8000, source, output);
        }
        captions.stop();
        let usage = pacing.usage(captions.translated_duration(2)).unwrap();
        assert_eq!(usage.seconds, 60);
        assert_eq!(usage.recognition, 20);
        assert_eq!(usage.translation, 0);
    }

    #[test]
    fn dual_input_evidence_requires_sustained_speech_from_each_input() {
        let mut captions = Captions::default();
        let t = Instant::now();
        for id in 0..=32 {
            let input = if id < 30 {
                InputSource::System
            } else {
                InputSource::Microphone
            };
            let start = id as i64 % 30 * 10_000;
            captions.ingest_from(
                input,
                id,
                start,
                start + 10_000,
                true,
                "Please start the meeting.",
                vec![],
                false,
                t,
            );
            let work = captions
                .next_translation(t + Duration::from_secs(1))
                .unwrap();
            assert!(captions.translated(&work, Ok("회의를 시작해 주세요.".into())));
            if id >= 29 {
                assert_eq!(captions.translated_duration(1).as_secs(), 300);
                assert_eq!(
                    captions.translated_duration(2).as_secs(),
                    if id < 31 { 0 } else { 300 }
                );
            }
        }
    }

    #[test]
    fn passthrough_drafts_and_failed_translations_do_not_count_as_work() {
        let t = Instant::now();
        let mut captions = Captions::default();
        captions.english_target = true;
        captions.ingest(1, 0, 4000, true, "Ready to start.", vec![], false, t);
        assert!(captions.next_translation(t).is_none());
        captions.english_target = false;
        for (id, source, result) in [
            (
                2,
                "회의를 시작해 주세요",
                Ok("회의를 시작해 주세요.".into()),
            ),
            (3, "Please start the meeting.", Err("failed".into())),
            (
                4,
                "Please start the meeting.",
                Ok("회의를 시작해 주세요.".into()),
            ),
        ] {
            captions.ingest(id, 4000, 9000, id != 4, source, vec![], false, t);
            let work = captions
                .next_translation(t + Duration::from_secs(1))
                .unwrap();
            assert!(captions.translated(&work, result));
        }
        captions.stop();
        assert_eq!(captions.translated_duration(1), Duration::ZERO);
    }

    #[test]
    fn adaptive_only_changes_after_sustained_pressure_and_recovers() {
        let mut pacing = Pacing::default();
        let t = Instant::now();
        let observe =
            |p: &mut Pacing, i: u64, lag| p.observe(t + CHECK * (i as u32), lag, || false);
        for i in 0..40 {
            observe(&mut pacing, i, true);
        }
        assert_eq!(
            pacing.policy(PreviewPolicy::Adaptive),
            PreviewPolicy::Baseline
        );
        observe(&mut pacing, 40, true);
        assert_eq!(
            pacing.policy(PreviewPolicy::Adaptive),
            PreviewPolicy::Conservative
        );
        assert_eq!(
            pacing.policy(PreviewPolicy::Baseline),
            PreviewPolicy::Baseline
        );
        assert_eq!(pacing.warning, Some("recognition"));
        for i in 41..160 {
            observe(&mut pacing, i, false);
        }
        assert_eq!(
            pacing.policy(PreviewPolicy::Adaptive),
            PreviewPolicy::Conservative
        );
        observe(&mut pacing, 160, false);
        assert_eq!(
            pacing.policy(PreviewPolicy::Adaptive),
            PreviewPolicy::Baseline
        );
        assert!(pacing.usage(Duration::ZERO).is_none());
    }

    #[test]
    fn sustained_queue_and_blocked_worker_are_separate_from_recognition() {
        for queue in [true, false] {
            let mut pacing = Pacing::default();
            let t = Instant::now();
            let speech = Duration::from_secs(60);
            if !queue {
                pacing.dispatched(t);
            }
            for i in 0..=240 {
                pacing.observe(t + CHECK * i, false, || queue);
            }
            assert_eq!(pacing.warning, Some("translation"));
            let usage = pacing.usage(speech).unwrap();
            assert_eq!(usage.seconds, 60);
            assert_eq!(usage.recognition, 0);
            assert!((58..60).contains(&usage.translation));
            pacing.observe(t + Duration::from_secs(2000), false, || true);
            assert_eq!(pacing.usage(speech).unwrap().seconds, 60);
        }
    }
}
