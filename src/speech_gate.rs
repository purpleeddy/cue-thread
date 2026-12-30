const MAX_UTTERANCE_MS: i64 = 12_000;
const PAUSE_MS: i64 = 560;
const UPDATE_MS: i64 = 500;
const FRAME_MS: i64 = 80;
const SAMPLES_PER_MS: usize = 16;
#[derive(PartialEq, Eq, Debug)]
enum Frame {
    Silence,
    Opened,
    Continuing,
    End,
}

// Opt-in comparisons. Parse once per input epoch so lane timing and the
// detector always agree, even when capture stalls or ends between frames.
#[derive(Clone, Copy, PartialEq, Eq)]
struct GateSettings {
    allow_noise: bool,
    system_floor: u8,
    normal_hold_ms: i64,
    frame_ms: i64,
    pause_ms: i64,
    system_ms: usize,
    mic_ms: usize,
    early: bool,
    clause_ms: i64,
    system_vad: bool,
    gain_db: u8,
    high_pass_hz: u8,
}

impl Default for GateSettings {
    fn default() -> Self {
        Self {
            allow_noise: false,
            system_floor: 8,
            normal_hold_ms: MAX_UTTERANCE_MS,
            frame_ms: FRAME_MS,
            pause_ms: PAUSE_MS,
            system_ms: 160,
            mic_ms: 320,
            early: false,
            clause_ms: 8_000,
            system_vad: false,
            gain_db: 0,
            high_pass_hz: 0,
        }
    }
}

impl GateSettings {
    fn parse(options: &str) -> Self {
        let mut settings = Self::default();
        for option in options.split(',') {
            match option.trim() {
                "allow_noise" => settings.allow_noise = true,
                "floor36" => settings.system_floor = 36,
                "floor16" => {
                    settings.system_floor = 16;
                    settings.normal_hold_ms = 0;
                }
                "floor8" => settings.normal_hold_ms = 0,
                "hold3" => settings.normal_hold_ms = 3_000,
                "frame40" => settings.frame_ms = 40,
                "system240" => settings.system_ms = 240,
                "system320" => settings.system_ms = 320,
                "mic480" => settings.mic_ms = 480,
                "pause400" => settings.pause_ms = 400,
                "pause720" => settings.pause_ms = 720,
                "early" => settings.early = true,
                "clause6" => settings.clause_ms = 6_000,
                "system_vad" => settings.system_vad = true,
                "gain6" => settings.gain_db = 6,
                "gain12" => settings.gain_db = 12,
                "hp70" => settings.high_pass_hz = 70,
                "hp100" => settings.high_pass_hz = 100,
                _ => {}
            }
        }
        settings
    }
}

#[derive(Default)]
struct SpeechGate {
    settings: GateSettings,
    microphone: bool,
    dc: f64,
    #[cfg(not(target_arch = "wasm32"))]
    vad: Option<crate::models::MicVad>,
    open: bool,
    start_ms: i64,
    quiet_ms: i64,
    clean_gap_ms: i64,
    soft_gap_ms: i64,
    formal_gap_ms: i64,
    room_level: f64,
    #[cfg(not(target_arch = "wasm32"))]
    level: f64,
    recent_voice_level: f64,
    strong_until_ms: i64,
    silence_ms: i64,
    resume_ms: i64,
    lead_in: Vec<i16>,
    pending: Vec<i16>,
}

fn modulated(pcm: &[i16]) -> bool {
    let mut min = i64::MAX;
    let mut max = 0;
    for block in pcm.as_chunks::<320>().0 {
        let energy: i64 = block.iter().map(|&v| i64::from(v) * i64::from(v)).sum();
        min = min.min(energy);
        max = max.max(energy);
    }
    min != i64::MAX && max * 2 > min * 3
}

impl SpeechGate {
    fn pause(&self) -> Duration {
        Duration::from_millis(self.settings.pause_ms as u64)
    }

    fn filter<'a>(&mut self, pcm: &'a [i16]) -> std::borrow::Cow<'a, [i16]> {
        // Filter only the mic lane's private ASR copy. The ring, speaker
        // analysis and other lane continue to see the original samples.
        if self.microphone && self.settings.high_pass_hz != 0 {
            let alpha = 1.0
                - (-std::f64::consts::TAU * f64::from(self.settings.high_pass_hz) / 16_000.0).exp();
            let filtered = pcm
                .iter()
                .map(|&x| {
                    let x = f64::from(x);
                    self.dc += alpha * (x - self.dc);
                    (x - self.dc).round() as i16
                })
                .collect::<Vec<_>>();
            std::borrow::Cow::Owned(filtered)
        } else {
            std::borrow::Cow::Borrowed(pcm)
        }
    }

    fn append_tail(&mut self, pcm: &[i16]) {
        // The final partial frame bypasses the detector, so a preceding
        // quiet run is not evidence that this turn ended in silence.
        self.quiet_ms = 0;
        let filtered = self.filter(pcm);
        self.pending.extend_from_slice(&filtered);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn detect_voice(&mut self, pcm: &[i16]) -> Option<bool> {
        let detected = self.vad.as_mut().and_then(|vad| vad.detect(pcm));
        if detected.is_none() {
            self.vad = None;
        }
        detected
    }

    #[cfg(target_arch = "wasm32")]
    fn detect_voice(&mut self, _: &[i16]) -> Option<bool> {
        None
    }

    fn push(&mut self, at_ms: i64, pcm: &[i16]) -> Frame {
        let filtered = self.filter(pcm);
        let pcm = filtered.as_ref();
        // A 40 or 80 ms frame of i16 samples has an exact integer sum of squares.
        // Accumulate as integers so the compiler can vectorize the frame reduction.
        let power = pcm
            .iter()
            .map(|&sample| {
                let sample = i32::from(sample);
                i64::from(sample * sample)
            })
            .sum::<i64>();
        let level = (power as f64 / pcm.len() as f64).sqrt();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.level = level;
        }
        let margin = if self.open { 1.28 } else { 1.65 };
        // Once normal-volume speech is present, keep the original pause
        // threshold through short gaps. Expire across utterances on this
        // input clock so a quieter speaker can still open the next turn.
        if !self.microphone {
            // A quiet source can follow a loud source after a full pause.
            // Use the same RMS floor as the publication evidence check.
            if level >= 144.0 {
                self.strong_until_ms = at_ms + self.settings.normal_hold_ms;
                self.silence_ms = 0;
                self.resume_ms = 0;
            } else if at_ms < self.strong_until_ms {
                if self.silence_ms >= PAUSE_MS {
                    // One isolated frame after silence is often a click.
                    // The 160 ms lead-in retains both frames on confirmation.
                    self.resume_ms = if level >= 8.0 {
                        self.resume_ms + self.settings.frame_ms
                    } else {
                        0
                    };
                    if self.resume_ms >= 160 {
                        self.strong_until_ms = 0;
                    }
                } else if level < 2.0 {
                    self.silence_ms += self.settings.frame_ms;
                } else {
                    self.silence_ms = 0;
                }
            }
        }
        let cutoff = (self.room_level * margin)
            .max(self.recent_voice_level * 0.06)
            .max(if self.microphone || at_ms < self.strong_until_ms {
                36.0
            } else {
                f64::from(self.settings.system_floor)
            });
        // Never require a loud onset for a soft voice. If the optional worker
        // fails, revert to the energy gate for the rest of this input epoch.
        let speech = self.detect_voice(pcm);
        // Require a changing envelope for quiet onsets. Once open, preserve
        // weak syllables and pauses.
        let audible = speech.unwrap_or_else(|| {
            level >= cutoff && (self.microphone || self.open || level >= 36.0 || modulated(pcm))
        });
        // Preserve the time constants when the frame duration changes.
        let short = self.settings.frame_ms == 40;
        self.recent_voice_level *= if short { 0.975_f64.sqrt() } else { 0.975 };
        if audible {
            self.recent_voice_level = self.recent_voice_level.max(level);
        }
        if !self.open {
            if !audible {
                self.room_level = if short {
                    let retain = 0.9_f64.sqrt();
                    retain * self.room_level + (1.0 - retain) * level
                } else {
                    0.9 * self.room_level + 0.1 * level
                };
                // Keep the onset while the detector accumulates speech evidence.
                let retained = SAMPLES_PER_MS
                    * if speech.is_some() && self.microphone {
                        self.settings.mic_ms
                    } else {
                        self.settings.system_ms
                    };
                self.lead_in.extend_from_slice(pcm);
                // Also trim a longer Silero history on a fallback to energy.
                let excess = self.lead_in.len().saturating_sub(retained);
                self.lead_in.drain(..excess);
                return Frame::Silence;
            }
            self.open = true;
            self.start_ms = at_ms - (self.lead_in.len() / SAMPLES_PER_MS) as i64;
            self.pending.append(&mut self.lead_in);
            self.append_frame(pcm, level, speech == Some(true));
            return Frame::Opened;
        }
        self.append_frame(pcm, level, speech == Some(true));
        let frame_ms = self.settings.frame_ms;
        self.quiet_ms = if audible { 0 } else { self.quiet_ms + frame_ms };
        let duration = at_ms + frame_ms - self.start_ms;
        // A distant microphone or music can keep RMS above the ordinary
        // silence floor. This weaker signal must never end a turn by itself.
        self.formal_gap_ms = if (self.recent_voice_level >= 1800.0
            || (duration >= 8_000 && self.recent_voice_level >= 1200.0))
            && level < self.recent_voice_level * 0.16
        {
            self.formal_gap_ms + frame_ms
        } else {
            0
        };
        self.soft_gap_ms = if self.recent_voice_level >= 1800.0
            && level < (self.recent_voice_level * 0.08).min(300.0)
        {
            self.soft_gap_ms + frame_ms
        } else {
            0
        };
        // A clean gap late in a long system turn is a safer boundary than
        // a forced split in the middle of the next speaker's sentence.
        self.clean_gap_ms = if !audible && level < 8.0 {
            self.clean_gap_ms + frame_ms
        } else {
            0
        };
        let handoff = !self.microphone
            && self.settings.pause_ms == PAUSE_MS
            && at_ms < self.strong_until_ms
            && duration >= 7_200
            && self.quiet_ms >= 400
            && self.clean_gap_ms >= 320;
        if handoff
            || self.quiet_ms >= self.settings.pause_ms
            || duration >= MAX_UTTERANCE_MS
            || (self.settings.early && duration >= MAX_UTTERANCE_MS - 2_000 && self.quiet_ms >= 160)
        {
            Frame::End
        } else {
            Frame::Continuing
        }
    }

    // A brief dip alone is not evidence of a handoff. Only cut a long,
    // loud clause if the recognizer also predicts a complete sentence.
    fn ends_clause(&self, end_ms: i64, text: &str) -> bool {
        !self.microphone
            && self.settings.pause_ms == PAUSE_MS
            && self.quiet_ms >= 160
            && end_ms - self.start_ms - self.quiet_ms >= self.settings.clause_ms
            && self.recent_voice_level >= 1_000.0
            && end_ms < self.strong_until_ms
            && crate::sentences::single_complete_sentence(text)
    }

    fn formal_pause(&self, end_ms: i64, through_ms: i64, repeats: u8) -> bool {
        // Only relax the level-drop window near the forced 12 s boundary,
        // after the same completed sentence has surfaced three times.
        let gap = if repeats >= 2 && end_ms - self.start_ms >= 8_000 {
            240
        } else {
            400
        };
        !self.microphone
            && self.formal_gap_ms >= gap
            && end_ms - self.start_ms >= 5_000
            && through_ms >= end_ms - self.formal_gap_ms
            && end_ms - through_ms <= UPDATE_MS
    }

    fn korean_sentence_pause(&self, end_ms: i64, through_ms: i64, text: &str) -> bool {
        if self.microphone
            || self.soft_gap_ms < 320
            || end_ms - self.start_ms < 4_000
            || through_ms < end_ms - self.soft_gap_ms
            || !text.ends_with(['.', '!', '?'])
        {
            return false;
        }
        // A rising Korean question followed by a dip often marks a speaker
        // handoff. Declaratives in continuous speech are too ambiguous.
        let body = text.trim_end_matches(['.', '!', '?']);
        [
            "나요",
            "까요",
            "습니까",
            "합니까",
            "인가요",
            "는지요",
            "신가요",
        ]
        .iter()
        .any(|ending| body.ends_with(ending))
    }

    fn append_frame(&mut self, pcm: &[i16], level: f64, confirmed: bool) {
        // Only boost Silero-confirmed speech. Leave lead-in, pauses, the noise
        // floor and already loud or near-clipped frames at unity gain.
        if self.settings.gain_db != 0 && confirmed && (36.0..1000.0).contains(&level) {
            let peak = pcm.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0);
            let gain = 10.0_f64
                .powf(f64::from(self.settings.gain_db) / 20.0)
                .min(1000.0 / level)
                .min(31_000.0 / f64::from(peak.max(1)));
            if gain > 1.0 {
                self.pending
                    .extend(pcm.iter().map(|&x| (f64::from(x) * gain).round() as i16));
                return;
            }
        }
        self.pending.extend_from_slice(pcm);
    }

    fn reset(&mut self) {
        self.open = false;
        self.quiet_ms = 0;
        self.clean_gap_ms = 0;
        self.soft_gap_ms = 0;
        self.formal_gap_ms = 0;
        self.recent_voice_level = 0.0;
        self.pending.clear();
        self.lead_in.clear();
    }
}

#[derive(Default)]
struct SpeechDraft {
    hypothesis: String,
    preview_through_ms: i64,
    ending_repeats: u8,
    technical_drafts: crate::translation::TechnicalDrafts,
}

impl SpeechDraft {
    fn observe(
        &mut self,
        mut best: String,
        end_ms: i64,
        finish: bool,
        english: bool,
        system: bool,
    ) {
        if !best.trim().is_empty() {
            if english {
                self.technical_drafts.observe(&mut best);
                if finish {
                    crate::translation::amount::restore_won_spacing(&self.hypothesis, &mut best);
                }
            }
            // Repeated punctuation alone is not a boundary. Only a stable
            // formal Korean ending and a sustained level drop can split early.
            self.ending_repeats = if !finish
                && english
                && system
                && best.ends_with("니다.")
                && best == self.hypothesis
            {
                self.ending_repeats.saturating_add(1)
            } else {
                0
            };
            self.hypothesis = best;
            if !finish {
                self.preview_through_ms = end_ms;
            }
        }
    }

    fn ends_turn(&self, gate: &SpeechGate, end_ms: i64, english: bool, behind: bool) -> bool {
        // Do not infer a boundary from punctuation on an old audio window.
        if self.preview_through_ms + UPDATE_MS >= end_ms - gate.quiet_ms
            && gate.ends_clause(end_ms, &self.hypothesis)
        {
            return true;
        }
        !behind
            && english
            && (gate.soft_gap_ms >= 320 || self.ending_repeats > 0)
            && (gate.korean_sentence_pause(end_ms, self.preview_through_ms, &self.hypothesis)
                || self.ending_repeats > 0
                    && gate.formal_pause(end_ms, self.preview_through_ms, self.ending_repeats))
    }
}
