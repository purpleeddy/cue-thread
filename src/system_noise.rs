//! A lightweight publication check on the system lane only. Keep sending every
//! sample to Qwen, so speech starting in background sound has full context.
//! Never examine the words, and never retract a previously displayed utterance.
#[derive(Default)]
pub(super) struct Evidence {
    run: usize,
    longest: usize,
    samples: usize,
    levels: usize,
    sum: f64,
    squares: f64,
    passed: bool,
}

impl Evidence {
    pub(super) fn allows(&mut self, pcm: &[i16]) -> bool {
        if self.passed {
            return true;
        }
        // Streaming packets are exactly 500 ms except the very last one.
        self.samples += pcm.len();
        for block in pcm.chunks_exact(320) {
            let power = block
                .iter()
                .map(|&v| i64::from(v) * i64::from(v))
                .sum::<i64>() as f64
                / 320.;
            if power < 4. {
                self.run = 0;
                continue;
            }
            self.run += 1;
            self.longest = self.longest.max(self.run);
            self.levels += 1;
            self.sum += power.sqrt();
            self.squares += power;
        }
        // Three consecutive 20 ms blocks filter out isolated clicks. Quiet audio
        // needs more RMS variation to distinguish speech from steady rumble.
        // Skip the variation check on short tails.
        let min_cv = if self.sum < 36.0 * self.levels as f64 {
            0.32
        } else {
            0.08
        };
        let varying = self.levels < 12
            || self.squares * self.levels as f64 > self.sum * self.sum * (1. + min_cv * min_cv);
        self.passed = (self.longest >= 3 && varying) || self.samples < 960;
        self.passed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn low_level_rumble_needs_more_evidence() {
        let mut e = Evidence::default();
        let mut pcm = [18i16; 8000];
        pcm[..3200].fill(-25);
        assert!(!e.allows(&pcm));
        pcm[..3200].fill(-45);
        assert!(e.allows(&pcm));
    }

    #[test]
    fn clicks_tones_and_a_real_onset_in_the_same_window() {
        let mut e = Evidence::default();
        let mut packet = [0i16; 8000];
        packet[120..200].fill(1100);
        assert!(!e.allows(&packet));
        packet.fill(220);
        let mut e = Evidence::default();
        assert!(!e.allows(&packet));
        assert!(!e.allows(&packet));
        packet[2000..5000].fill(-880);
        assert!(e.allows(&packet));
        assert!(e.allows(&[0; 8000]));
        assert!(e.allows(&[]));
    }
}
