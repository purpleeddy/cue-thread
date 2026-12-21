//! WASAPI returns no packets while the render endpoint is idle. Count both
//! emitted silence and real PCM on one 16 kHz timeline excluding system sleep.
use super::{BLOCK, WINDOW};

const TICKS_PER_SAMPLE: u64 = 625; // GetBuffer reports 100 ns units.
const MAX_FILL: u64 = 8 * BLOCK as u64; // At most 160 ms of silence per read.

#[cfg(windows)]
pub(crate) fn awake_ticks() -> u64 {
    use windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTimePrecise;
    // SAFETY: The Windows binding supplies the output pointer. The result
    // counts 100 ns units since boot, excluding sleep and hibernation.
    unsafe { QueryUnbiasedInterruptTimePrecise() }
}

#[cfg(all(test, not(windows)))]
pub(crate) fn awake_ticks() -> u64 {
    // Fixed snapshot for the headless capture fixture.
    10_000_000
}

// The consent snapshot runs outside the device thread. The committed cursor
// can exclude an idle prefix, a packet being copied and the queued buffer.
// Use the stream's own start time, independent of when Ready was processed.
pub(super) struct Bound {
    start: u64,
    capacity: i64,
}

impl Bound {
    pub(super) fn new(start: u64, capacity: u32) -> Self {
        Self {
            start,
            capacity: capacity.into(),
        }
    }

    pub(super) fn consent_cursor(&self, captured: i64, now: u64) -> i64 {
        let elapsed = (now.saturating_sub(self.start) / TICKS_PER_SAMPLE) as i64;
        captured.max(elapsed).saturating_add(2 * self.capacity)
    }
}

pub(crate) struct Clock {
    through: u64,
    packet_end: u64,
    empty_at: u64,
    capacity: u64,
    draining_stale: bool,
    pending: Option<(u64, Vec<i16>)>,
}

impl Clock {
    pub(crate) fn new(start: u64, capacity: u32) -> Self {
        let through = start / TICKS_PER_SAMPLE;
        Self {
            through,
            packet_end: through,
            empty_at: through,
            capacity: capacity.into(),
            draining_stale: false,
            pending: None,
        }
    }

    fn fill_to(&mut self, target: u64) -> usize {
        let missing = target.saturating_sub(self.through);
        let count = missing.min(MAX_FILL);
        // Keep ordinary catch-up debt for subsequent reads. Bound recovery
        // from an awake worker outage longer than the entire capture ring.
        if missing > WINDOW as u64 {
            self.through = target;
        } else {
            self.through += count;
        }
        count as usize
    }

    pub(crate) fn idle(&mut self, now: u64) -> Option<Vec<i16>> {
        self.draining_stale = false;
        // Leave room for a packet still in flight. Count whole blocks from
        // the previous cursor so fractional poll intervals never accumulate.
        self.empty_at = now / TICKS_PER_SAMPLE;
        let safe = self.empty_at.saturating_sub(self.capacity);
        if safe <= self.packet_end {
            return None;
        }
        let blocks = safe.saturating_sub(self.through) / BLOCK as u64;
        let count = self.fill_to(self.through + blocks * BLOCK as u64);
        (count > 0).then(|| vec![0; count])
    }

    pub(crate) fn resume(
        &mut self,
        now: u64,
        qpc_now: u64,
        position: Option<u64>,
        pcm: Vec<i16>,
    ) -> Vec<i16> {
        let frames = pcm.len() as u64;
        // QPC includes sleep. Project only a recent packet's age onto the
        // awake clock, so a queued pre-sleep timestamp cannot reset it.
        let measured = position
            .and_then(|at| qpc_now.checked_sub(at))
            .filter(|&age| age <= self.capacity * 2 * TICKS_PER_SAMPLE)
            .and_then(|age| now.checked_sub(age))
            .map(|at| at / TICKS_PER_SAMPLE);
        // The first pre-sleep packet can be the oldest of a full queue.
        // Append the queue contiguously, even across TIMESTAMP_ERROR, until
        // a fresh position or an empty queue establishes a new reference.
        if position.is_some() {
            self.draining_stale = measured.is_none();
        }
        let now = now / TICKS_PER_SAMPLE;
        let start = measured.unwrap_or_else(|| {
            // TIMESTAMP_ERROR: estimate the first frame from the poll,
            // but never move queued audio past a long worker stall.
            if self.draining_stale || now.saturating_sub(self.empty_at) > self.capacity {
                self.through
            } else {
                now.saturating_sub(frames)
            }
        });
        // Ignore sub-ms device drift. Correct from the cumulative emitted
        // cursor once it trails by 4 ms, or a full block when only polling
        // time is available and scheduling jitter can look like a gap.
        let gap = start.saturating_sub(self.packet_end);
        self.packet_end = start + frames;
        let threshold = if measured.is_some() {
            4 * 16
        } else {
            BLOCK as u64
        };
        let target = if gap >= 16 && start.saturating_sub(self.through) >= threshold {
            start
        } else {
            self.through
        };
        self.deliver(target, pcm)
    }

    // Keep only one owned packet. Drain its prefix before polling WASAPI
    // again, so the first real sample never overtakes outstanding silence.
    pub(crate) fn pending(&mut self) -> Option<Vec<i16>> {
        let (target, pcm) = self.pending.take()?;
        Some(self.deliver(target, pcm))
    }

    fn deliver(&mut self, target: u64, mut pcm: Vec<i16>) -> Vec<i16> {
        let prefix = self.fill_to(target);
        if self.through < target {
            self.pending = Some((target, pcm));
            return vec![0; prefix];
        }
        self.through += pcm.len() as u64;
        if prefix > 0 {
            pcm.resize(pcm.len() + prefix, 0);
            pcm.rotate_right(prefix);
        }
        pcm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 23_000_000_000;

    fn at(ms: u64) -> u64 {
        START + ms * 10_000
    }

    #[test]
    fn sleep_during_idle_does_not_advance_audio_or_consent() {
        for sleep_ms in [5_000, 61_000, 3_600_000] {
            let mut clock = Clock::new(START, 1280);
            let bound = Bound::new(START, 1280);
            let mut written = 0;
            while let Some(pcm) = clock.idle(at(1000)) {
                written += pcm.len();
            }
            assert_eq!(written, 920 * 16);
            let consent = bound.consent_cursor(written as i64, at(1000));
            assert_eq!(consent, 1160 * 16);
            // QPC advances over sleep. Neither the idle poll nor a second
            // consent snapshot should move until more awake time passes.
            assert!(clock.idle(at(1000)).is_none());
            assert_eq!(bound.consent_cursor(written as i64, at(1000)), consent);
            for ms in (1000..2000).step_by(20) {
                let pcm = clock.resume(
                    at(ms + 25),
                    at(ms + sleep_ms + 25),
                    Some(at(ms + sleep_ms)),
                    vec![7; BLOCK],
                );
                assert_eq!(&pcm[pcm.len() - BLOCK..], &[7; BLOCK]);
                written += pcm.len();
                assert_eq!(written as u64, (ms + 20) * 16);
                assert!(clock.pending().is_none());
            }
            assert!(written as i64 > consent);
        }
    }

    #[test]
    fn pre_sleep_packet_keeps_pcm_then_new_positions_preserve_awake_gaps() {
        let mut clock = Clock::new(START, 1280);
        let sleep = 90_000;
        let first = clock.resume(at(20), at(20), Some(at(0)), vec![1; BLOCK]);
        assert_eq!(first, [1; BLOCK]);
        let queued = clock.resume(at(40), at(sleep + 40), Some(at(20)), vec![2; BLOCK]);
        assert_eq!(queued, [2; BLOCK]);
        let next = clock.resume(at(95), at(sleep + 95), Some(at(sleep + 70)), vec![3; BLOCK]);
        assert_eq!(next, [vec![0; 30 * 16], vec![3; BLOCK]].concat());
        assert!(clock.pending().is_none());
    }

    #[test]
    fn pre_sleep_queue_does_not_shift_following_audio_by_the_poll_delay() {
        let sleep = 90_000;
        for missing_after_first in [false, true] {
            let mut clock = Clock::new(at(940), 1280);
            for i in 0..6 {
                let position = (i == 0 || !missing_after_first).then(|| at(940 + i * 10));
                let packet = vec![i as i16 + 1; 160];
                let pcm = clock.resume(at(1001), at(sleep + 1001), position, packet.clone());
                assert_eq!(pcm, packet);
            }
            assert_eq!(clock.through, at(1000) / TICKS_PER_SAMPLE);
            // A valid first-frame timestamp restores gap correction, and
            // subsequent packets remain aligned to the awake sample clock.
            for ms in (1030..2030).step_by(10) {
                let pcm = clock.resume(
                    at(ms + 11),
                    at(sleep + ms + 11),
                    Some(at(sleep + ms)),
                    vec![9; 160],
                );
                if ms == 1030 {
                    assert_eq!(pcm, [vec![0; 30 * 16], vec![9; 160]].concat());
                } else {
                    assert_eq!(pcm, [9; 160]);
                }
                assert_eq!(clock.through, at(ms + 10) / TICKS_PER_SAMPLE);
            }
        }
    }

    #[test]
    fn first_play_after_idle_matches_the_elapsed_sample_cursor() {
        let mut clock = Clock::new(START, 1280);
        let mut written = 0;
        for ms in (0..30_000).step_by(7) {
            if let Some(pcm) = clock.idle(at(ms)) {
                assert_eq!(pcm, [0; BLOCK]);
                written += pcm.len();
            }
        }
        // The capture cursor advances before playback, including when
        // an opt-in occurs between native feed notifications.
        assert!((29_900 * 16..30_000 * 16).contains(&written));
        let pcm = clock.resume(
            at(30_012),
            at(30_012),
            Some(at(30_000)),
            vec![17; BLOCK / 2],
        );
        let prefix = pcm.len() - BLOCK / 2;
        assert_eq!(written + prefix, 30_000 * 16);
        assert!(pcm[..prefix].iter().all(|&v| v == 0));
        assert_eq!(&pcm[prefix..], &[17; BLOCK / 2]);
    }

    #[test]
    fn midstream_gap_is_filled_once_even_when_polling_misses_the_pause() {
        let mut clock = Clock::new(START, 1280);
        let first = clock.resume(at(25), at(25), Some(at(0)), vec![1; BLOCK]);
        assert_eq!(first, [1; BLOCK]);
        let idle = clock.idle(at(145)).unwrap();
        assert_eq!(idle, [0; 2 * BLOCK]);
        let next = clock.resume(at(155), at(155), Some(at(133)), vec![2; BLOCK]);
        assert_eq!(first.len() + idle.len() + next.len(), 153 * 16);
        assert_eq!(&next[73 * 16..], &[2; BLOCK]);
        let last = clock.resume(at(236), at(236), Some(at(211)), vec![3; BLOCK]);
        assert_eq!(last.len(), 78 * 16);
        assert_eq!(&last[58 * 16..], &[3; BLOCK]);
    }

    #[test]
    fn normal_packets_ignore_jitter_and_gradual_clock_drift() {
        let mut clock = Clock::new(START, 1280);
        for i in 0..10_000 {
            let start = at(i * 10) + i * 100 + (i % 3) * 500;
            let pcm = clock.resume(
                start + 120_000,
                start + 120_000,
                Some(start),
                vec![5; BLOCK / 2],
            );
            assert_eq!(pcm, [5; BLOCK / 2]);
            assert!(clock.idle(start + 160_000).is_none());
        }
    }

    #[test]
    fn missing_first_timestamp_and_repeated_sub_block_gaps_do_not_accumulate() {
        let mut clock = Clock::new(START, 1280);
        let mut written = 0;
        for ms in (0..=1000).step_by(10) {
            if let Some(pcm) = clock.idle(at(ms)) {
                written += pcm.len();
            }
        }
        assert_eq!(written, 920 * 16);
        let first = clock.resume(at(1010), at(1010), None, vec![1; 160]);
        assert_eq!(first, [vec![0; 80 * 16], vec![1; 160]].concat());
        written += first.len();
        // One 10 ms packet is dropped each second for a minute.
        for ms in (1010..61_000).step_by(10) {
            if ms % 1000 == 500 {
                continue;
            }
            let pcm = clock.resume(at(ms + 10), at(ms + 10), Some(at(ms)), vec![1; 160]);
            written += pcm.len();
            assert_eq!(written as u64, (ms + 10) * 16);
        }
    }

    #[test]
    fn worker_stall_drains_bounded_silence_before_the_real_packet() {
        let mut clock = Clock::new(START, 1280);
        let mut result = clock.idle(at(500)).unwrap();
        assert_eq!(result.len(), MAX_FILL as usize);
        result.extend(clock.resume(at(510), at(510), Some(at(500)), vec![7; 160]));
        while let Some(pcm) = clock.pending() {
            assert!(pcm.len() <= MAX_FILL as usize + 160);
            result.extend(pcm);
        }
        assert_eq!(result.len(), 510 * 16);
        assert!(result[..500 * 16].iter().all(|&v| v == 0));
        assert_eq!(&result[500 * 16..], &[7; 160]);
        assert!(clock.idle(at(510)).is_none());
    }

    #[test]
    fn invalid_positions_and_extreme_worker_outages_cannot_generate_a_backlog() {
        let mut clock = Clock::new(START, 1280);
        for position in [None, Some(0), Some(u64::MAX), Some(at(501))] {
            let pcm = clock.resume(at(500), at(500), position, vec![8; BLOCK]);
            assert_eq!(pcm, [8; BLOCK]);
        }
        assert!(clock.idle(0).is_none());
        assert_eq!(clock.idle(u64::MAX).unwrap().len(), MAX_FILL as usize);
        assert!(clock.idle(u64::MAX).is_none());
        let mut clock = Clock::new(START, 1280);
        let pcm = clock.resume(
            at(3_600_020),
            at(3_600_020),
            Some(at(3_600_000)),
            vec![8; BLOCK],
        );
        assert_eq!(pcm.len(), BLOCK + MAX_FILL as usize);
        assert!(clock.idle(at(3_600_020)).is_none());
    }

    #[test]
    fn polling_jitter_alone_does_not_split_contiguous_untimestamped_audio() {
        let mut clock = Clock::new(START, 1280);
        for i in 0..100 {
            let now = at(i * 10 + 10 + (i % 2) * 6);
            let pcm = clock.resume(now, now, None, vec![5; 160]);
            assert_eq!(pcm, [5; 160]);
            assert!(clock.idle(now).is_none());
        }
    }
}
