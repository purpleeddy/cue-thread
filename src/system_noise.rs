//! Check system audio before publishing a new utterance. Whisper can also
//! verify a pause or a short tail while the full audio is still available.
#[derive(Default)]
pub(super) struct Evidence {
    envelope: [[f64; 25]; 2],
    sustained: bool,
    samples: usize,
    short_clip: Vec<i16>,
    levels: usize,
    audible: usize,
    lag_power: f64,
    diff_sum: f64,
    diff_squares: f64,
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
        // Keep at most 1.5 seconds for one isolated end-of-turn check.
        if self.samples <= 24_000 {
            self.short_clip.extend_from_slice(pcm);
        }
        // Preserve a deliberately flushed recording shorter than a gate frame.
        if self.samples < 960 {
            return true;
        }
        for block in pcm.as_chunks::<320>().0 {
            let power = block
                .iter()
                .map(|&v| i64::from(v) * i64::from(v))
                .sum::<i64>() as f64
                / 320.;
            let level = power.sqrt();
            if level >= 2.0 {
                let difference_power = |lag: usize| {
                    let energy = block
                        .iter()
                        .zip(&block[lag..])
                        .map(|(&a, &b)| (i64::from(a) - i64::from(b)).pow(2))
                        .sum::<i64>();
                    energy as f64 / (block.len() - lag) as f64
                };
                let diff_power = difference_power(1);
                self.lag_power += difference_power(2);
                self.diff_sum += diff_power.sqrt();
                self.diff_squares += diff_power;
                self.levels += 1;
                self.audible += usize::from(level >= 8.0);
                self.sum += level;
                self.squares += power;
            }
            if !self.sustained {
                self.sustained = self.observe(level);
            }
        }
        // Preserve extended passages even when speech has an unusual envelope.
        if !self.sustained && self.audible < 75 {
            return false;
        }
        // Low-frequency noise can vary in amplitude like speech while the
        // RMS of sample-to-sample differences stays nearly constant. Require
        // stronger amplitude modulation only while that variation is <= 5%.
        // White noise can mask a short response. Unlike rumble, its
        // difference energy barely grows when the lag doubles.
        let stationary = self.lag_power > 1.5 * self.diff_squares
            && self.diff_squares * self.levels as f64 <= self.diff_sum * self.diff_sum * 1.0025;
        let min_cv = if stationary {
            0.50
        } else if self.sum < 36.0 * self.levels as f64 {
            0.32
        } else {
            0.08
        };
        let varying = self.levels < 12
            || self.squares * self.levels as f64 > self.sum * self.sum * (1. + min_cv * min_cv);
        self.passed = varying;
        self.passed
    }
    // A fragment after a window cut can be decoded as a sign-off or a
    // spurious language switch. A short response alone is not a reason to
    // drop it. Require the full clip and an explicit negative speech check.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn unvoiced_tail(
        &self,
        last: &[i16],
        text: &str,
        ms: i64,
        after_limit: bool,
        detect: impl FnOnce(&[i16]) -> Option<bool>,
    ) -> bool {
        if !(400..=640).contains(&ms)
            || self.short_clip.len() + last.len() != ms as usize * super::SAMPLES_PER_MS
        {
            return false;
        }
        let syllables = text.chars().filter(|c| ('가'..='힣').contains(c)).count() as i64;
        let latin = text.bytes().filter(u8::is_ascii_alphabetic).count() as i64;
        let too_long = syllables >= 6 && latin > 0 && (syllables + latin) * 1000 > ms * 16;
        let switch = after_limit
            && latin > 4
            && latin * 1000 > ms * 12
            && crate::translation::latin_only(text);
        if !too_long && !switch {
            return false;
        }
        let joined;
        let clip = if self.short_clip.is_empty() {
            last
        } else {
            joined = [self.short_clip.as_slice(), last].concat();
            &joined
        };
        if switch {
            let tail = &clip[clip.len() - super::FRAME_MS as usize * super::SAMPLES_PER_MS..];
            if tail.iter().map(|&v| i64::from(v).pow(2)).sum::<i64>() >= 36 * 36 * tail.len() as i64
            {
                return false;
            }
        }
        detect(clip) == Some(false)
    }

    // A click can trigger Silero on its own. Require a continuous 100 ms
    // before allowing the detector to rescue a blocked short response.
    pub(super) fn short_response(&self) -> Option<&[i16]> {
        if self.samples != self.short_clip.len() || self.passed {
            return None;
        }
        let mut run = 0;
        for block in self.short_clip.as_chunks::<320>().0 {
            let energy: i64 = block.iter().map(|&x| i64::from(x).pow(2)).sum();
            if energy >= 320 * 12 * 12 {
                run += 1;
                if run == 5 {
                    return Some(&self.short_clip);
                }
            } else {
                run = 0;
            }
        }
        None
    }

    // Slide by 20 ms, including across model packets. A click can occupy
    // several frames, but concentrates most of its energy in a short peak.
    fn observe(&mut self, level: f64) -> bool {
        let history = self.envelope.as_flattened_mut();
        history.rotate_left(1);
        history[49] = level;
        let window = &history[25..];
        // Cap one outlier so that a key strike cannot mask a simultaneous word.
        let (mut largest, mut second) = (0.0_f64, 0.0_f64);
        for &value in window {
            second = second.max(largest.min(value));
            largest = largest.max(value);
        }
        let recent = history[..25].iter().copied().fold(largest, f64::max);
        let floor = (recent * 0.05).clamp(2.0, 8.0).max(second * 0.1);
        let mut run = 0;
        let mut longest = 0;
        let mut sum = 0.0;
        let mut squares = 0.0;
        let mut count = 0;
        for &value in window {
            if value >= floor {
                run += 1;
                longest = longest.max(run);
                sum += value;
                squares += value * value;
                count += 1;
            } else {
                run = 0;
            }
        }
        if longest < 6 {
            return false;
        }
        // The remaining frames need their own modulation. A single click
        // superimposed on a stationary noise floor cannot supply it.
        sum -= largest;
        squares -= largest * largest;
        // Quiet bursts can straddle a frame boundary. Require up to 30 ms
        // more support at their peak, capped at two frames of RMS 36.
        let margin = (second * 1.5).min(2.0 * 36.0);
        sum + second >= second * 5.5 + margin && squares * f64::from(count - 1) > sum * sum * 1.01
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(super) struct NoiseGap {
    clip: Vec<i16>,
    low: f64,
    high: f64,
}

#[cfg(not(target_arch = "wasm32"))]
impl NoiseGap {
    pub(super) fn reset(&mut self) {
        self.clip.clear();
    }

    pub(super) fn observe(
        &mut self,
        gate: &super::SpeechGate,
        end_ms: i64,
        frame: &[i16],
        detect: impl FnOnce(&[i16]) -> Option<bool>,
    ) -> bool {
        let level = gate.level;
        // A steady noise floor may mask an otherwise clear pause. Require
        // a longer speech-free run when the energy gate still reports voice.
        let quiet = gate.quiet_ms > 0;
        let samples = if quiet { 400 } else { 720 } * super::SAMPLES_PER_MS;
        if end_ms - gate.start_ms < 1_600
            || gate.recent_voice_level < 600.
            || level < 36.
            || level > (gate.recent_voice_level * 0.24).min(240.)
        {
            self.reset();
            return false;
        }
        self.low = self.low.min(level);
        self.high = self.high.max(level);
        if self.clip.is_empty()
            || gate.quiet_ms == super::FRAME_MS
            || self.high > self.low * if quiet { 2. } else { 1.5 }
        {
            self.reset();
            self.low = level;
            self.high = level;
        }
        if self.clip.len() >= samples {
            return false;
        }
        self.clip.extend_from_slice(frame);
        self.clip.len() == samples && detect(&self.clip) == Some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn soft_sustained_audio_can_reach_the_detector_without_passing_the_gate() {
        let mut e = Evidence::default();
        let mut packet = [0; 8000];
        packet[1600..3520].fill(18);
        assert!(!e.allows(&packet));
        assert_eq!(e.short_response(), Some(packet.as_slice()));
        let mut scattered = Evidence::default();
        for block in packet.as_chunks_mut::<640>().0 {
            block[..320].fill(0);
        }
        assert!(!scattered.allows(&packet));
        assert!(scattered.short_response().is_none());
    }

    #[test]
    fn only_continuous_short_audio_can_request_a_second_opinion() {
        let mut e = Evidence::default();
        let mut packet = [0; 8000];
        packet[6720..].fill(180);
        assert!(!e.allows(&packet));
        assert!(e.short_response().is_none());
        packet.fill(0);
        packet[..320].fill(180);
        assert!(!e.allows(&packet));
        assert_eq!(e.short_response().unwrap().len(), 16000);
        assert!(!e.allows(&[0; 8000]));
        assert!(!e.allows(&[0; 320]));
        assert!(e.short_response().is_none());
    }

    #[test]
    fn a_quiet_burst_needs_more_than_a_few_peak_frames() {
        let mut e = Evidence::default();
        let mut packet = [0; 8000];
        for (block, level) in packet
            .as_chunks_mut::<320>()
            .0
            .iter_mut()
            .zip([12, 24, 27, 30, 32, 28, 20, 12])
        {
            block.fill(level);
        }
        assert!(!e.allows(&packet));
        packet[8 * 320..14 * 320].fill(10);
        assert!(Evidence::default().allows(&packet));
    }

    #[test]
    fn repeated_clicks_over_a_quiet_floor_do_not_latch() {
        let mut e = Evidence::default();
        let mut packet = [6; 8000];
        packet[3100..3320].fill(2700);
        for _ in 0..5 {
            assert!(!e.allows(&packet));
        }
    }

    #[test]
    fn a_single_impulse_cannot_mask_a_short_response() {
        let mut e = Evidence::default();
        let mut packet = [0; 8000];
        for (frame, level) in packet
            .as_chunks_mut::<320>()
            .0
            .iter_mut()
            .zip([55, 81, 96, 128, 3000, 102, 88, 72, 57])
        {
            frame.fill(level);
        }
        assert!(e.allows(&packet));
    }

    #[test]
    fn a_decaying_click_and_its_tail_are_not_speech() {
        let mut e = Evidence::default();
        let mut packet = [0i16; 8000];
        for (frame, level) in packet
            .as_chunks_mut::<320>()
            .0
            .iter_mut()
            .zip([700, 550, 300, 180, 110, 90, 45, 22])
        {
            frame.fill(level);
        }
        assert!(!e.allows(&packet));
        assert!(!e.allows(&[0; 3200]));
        assert!(!e.allows(&[]));
        assert!(!Evidence::default().allows(&[1500; 960]));
    }

    #[test]
    fn short_soft_answer_can_start_across_packets() {
        let mut e = Evidence::default();
        let mut packet = [0i16; 8000];
        packet[6400..].fill(25);
        assert!(!e.allows(&packet));
        packet.fill(0);
        packet[..1600].fill(16);
        assert!(e.allows(&packet));
        assert!(e.allows(&[]));
    }

    #[test]
    fn a_soft_vowel_under_broadband_noise_is_not_rumble() {
        let mut seed = 8123_u32;
        let mut packet = [0_i16; 8000];
        for (i, sample) in packet.iter_mut().enumerate() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (seed >> 16) as f64 / 80.0 - 410.0;
            let amplitude = if i < 3200 { 1200.0 } else { 750.0 };
            *sample = (noise + amplitude * (i as f64 * 0.05).sin()).round() as i16;
        }
        assert!(Evidence::default().allows(&packet));
    }

    #[test]
    fn loud_rumble_does_not_latch_before_speech() {
        let mut e = Evidence::default();
        let mut seed = 123456_u32;
        let mut filtered = 0.;
        let mut packet = [0i16; 8000];
        for _ in 0..6 {
            for sample in &mut packet {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (seed >> 16) as f64 - 32768.;
                filtered = 0.97 * filtered + 0.03 * noise;
                *sample = filtered.round() as i16;
            }
            assert!(!e.allows(&packet));
        }
        for (i, sample) in packet.iter_mut().take(3200).enumerate() {
            *sample += (5000. * (i as f64 * 0.12).sin()) as i16;
        }
        assert!(e.allows(&packet));
    }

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

/// An instrumental track sometimes produces its first short English caption
/// after several blank decodes. Keep the onset until we know whether we need
/// audio confirmation. Normal speech and previously published text bypass it.
#[derive(Default)]
pub(super) struct LateOnset {
    pending: Vec<i16>,
    checked: bool,
    confirmed: bool,
}

impl LateOnset {
    pub(super) fn require_voice(&mut self) {
        self.checked = true;
    }

    pub(super) fn allows(
        &mut self,
        pcm: &[i16],
        candidate: &str,
        mut detect: impl FnMut(&[i16]) -> Option<bool>,
    ) -> bool {
        if self.confirmed
            || candidate
                .chars()
                .any(|c| !c.is_ascii() && c.is_alphabetic())
        {
            return true;
        }
        self.pending.extend_from_slice(pcm);
        // With 500 ms packets, at most two independent windows per call,
        // even if the first non-empty hypothesis arrives after many seconds.
        // A very short interjection can surface one packet earlier than
        // longer musical hallucinations. Never delay an immediate reply.
        let short_onset = self.pending.len() >= 24_000
            && !candidate.is_empty()
            && candidate
                .chars()
                .filter(char::is_ascii_alphabetic)
                .take(3)
                .count()
                < 3;
        if self.pending.len() < 32_000 && !short_onset && (!self.checked || candidate.is_empty()) {
            return true;
        }
        for start in (0..self.pending.len()).step_by(24_000) {
            let end = (start + 24_000).min(self.pending.len());
            let clip = &self.pending[end.saturating_sub(24_000)..end];
            if clip.len() >= 1_600 && detect(clip) != Some(false) {
                self.confirmed = true;
                self.pending.clear();
                return true;
            }
        }
        self.checked = true;
        self.pending
            .drain(..self.pending.len().saturating_sub(8_000));
        candidate.is_empty()
    }
}

#[cfg(test)]
mod late_onset_tests {
    use super::*;
    #[test]
    fn normal_speech_and_service_errors_are_not_silenced() {
        let mut late = LateOnset::default();
        assert!(late.allows(&[0; 8000], "Yes.", |_| panic!()));
        assert!(late.allows(&[0; 32000], "안녕하세요", |_| panic!()));
        assert!(late.allows(&[0; 32000], "Good morning", |_| None));
    }

    #[test]
    fn late_interjection_uses_audio_not_a_word_blacklist() {
        for speech in [false, true] {
            let mut onset = LateOnset::default();
            for _ in 0..2 {
                assert!(onset.allows(&[0; 8000], "", |_| panic!()));
            }
            assert_eq!(onset.allows(&[0; 8000], "Oh.", |_| Some(speech)), speech);
        }
        let mut early = LateOnset::default();
        assert!(early.allows(&[0; 8000], "Oh.", |_| panic!()));
    }

    #[test]
    fn uncertain_language_checks_the_full_short_onset_even_on_empty_flush() {
        for speech in [None, Some(true), Some(false)] {
            let mut onset = LateOnset::default();
            assert!(onset.allows(&[1; 8000], "", |_| panic!()));
            assert!(onset.allows(&[2; 8000], "", |_| panic!()));
            onset.require_voice();
            let allowed = onset.allows(&[], "Thank you.", |pcm| {
                assert_eq!(pcm.len(), 16000);
                assert_eq!((pcm[0], pcm[15999]), (1, 2));
                speech
            });
            assert_eq!(allowed, speech != Some(false));
        }
    }

    #[test]
    fn withhold_music_until_new_speech_without_forgetting_onset() {
        let mut late = LateOnset::default();
        for _ in 0..4 {
            assert!(late.allows(&[0; 8000], "", |_| Some(false)));
        }
        assert!(!late.allows(&[0; 8000], "I", |_| Some(false)));
        assert!(!late.allows(&[0; 8000], "I am", |_| Some(false)));
        assert!(late.allows(&[1; 8000], "Hello", |s| Some(s.contains(&1))));
        let mut slow = LateOnset::default();
        slow.allows(&[1; 8000], "", |_| None);
        assert!(slow.allows(&[0; 32000], "Late", |s| Some(s.contains(&1))));
    }
}
