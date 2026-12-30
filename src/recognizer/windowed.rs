//! Window-based recognition for Whisper and the portable CPU engine. Bound
//! intermediate work by the observed decode time and always flush at the end.
use super::{INPUT_ERROR, MAX_SAMPLES, RATE, Recognizer, Result, STREAM_ERROR, Transcript};
use std::time::Instant;

const NORMAL_LIMIT: usize = 4 * RATE;

#[derive(Default)]
pub(super) enum Preview {
    #[default]
    Pending,
    Compact(String),
    // Suppressed full decode. Recover only if no more audio arrives.
    Deferred(String),
    Full(String),
}

impl Preview {
    fn text(&self) -> Option<&str> {
        match self {
            Self::Pending | Self::Deferred(_) => None,
            Self::Compact(text) | Self::Full(text) => Some(text.trim()),
        }
    }
}

pub(super) trait Decoder {
    type State: Default;
    // Whisper recomputes the entire window. Incremental decoders can keep
    // their ordinary cadence even when a long prefix takes time to finish.
    const FULL_WINDOW: bool = false;

    fn decode(&mut self, audio: &[f32]) -> Result<String>;

    fn update(&mut self, audio: &[f32], _state: &mut Self::State) -> Result<String> {
        self.decode(audio)
    }

    fn preview(&mut self, audio: &[f32], state: &mut Self::State, _slow: bool) -> Result<Preview> {
        self.update(audio, state).map(Preview::Full)
    }

    fn recover(&mut self, text: String, _audio: &[f32]) -> String {
        text
    }
}

#[cfg(any(not(target_os = "macos"), feature = "model-lab"))]
struct Cpu {
    model: std::sync::Arc<cue_qwen_cpu::Recognizer>,
    language: Option<&'static str>,
}

#[cfg(any(not(target_os = "macos"), feature = "model-lab"))]
impl Decoder for Cpu {
    type State = Option<cue_qwen_cpu::Utterance>;

    fn update(&mut self, audio: &[f32], state: &mut Self::State) -> Result<String> {
        state
            .get_or_insert_with(|| self.model.utterance())
            .transcribe(audio, self.language, 768)
            .map_err(|_| super::DECODE_ERROR)
    }

    fn decode(&mut self, audio: &[f32]) -> Result<String> {
        self.model
            .transcribe(audio, self.language, 768)
            .map_err(|_| super::DECODE_ERROR)
    }
}

#[cfg(any(not(target_os = "macos"), feature = "model-lab"))]
pub(super) fn cpu(root: &std::path::Path, automatic: bool) -> Result<Box<dyn Recognizer>> {
    let model = cue_qwen_cpu::Recognizer::load(root).map_err(|_| super::LOAD_ERROR)?;
    Ok(Box::new(Windowed::new(Cpu {
        model: std::sync::Arc::new(model),
        language: (!automatic).then_some(if super::fixed_korean() {
            "Korean"
        } else {
            "English"
        }),
    })))
}

struct Lane<S> {
    state: S,
    pcm: Vec<f32>,
    pending: usize,
    interval: usize,
    preview: Preview,
}

pub(super) struct Windowed<D: Decoder> {
    decoder: D,
    // A slow system-audio turn must not delay the microphone's first draft.
    slow_window: [usize; 2],
    lanes: [Option<Lane<D::State>>; 2],
}

impl<D: Decoder> Windowed<D> {
    pub(super) fn new(decoder: D) -> Self {
        Self {
            decoder,
            slow_window: [0; 2],
            lanes: [None, None],
        }
    }

    fn begin(&mut self, channel: usize, pcm: Vec<f32>) {
        self.lanes[channel] = Some(Lane {
            state: D::State::default(),
            pending: pcm.len(),
            pcm,
            // On slow decoders wait through the next half-second packet.
            interval: (self.slow_window[channel] + RATE / 2).clamp(RATE, 3 * RATE),
            preview: Preview::Pending,
        });
    }

    fn observe(&mut self, channel: usize, seconds: f64) -> usize {
        if D::FULL_WINDOW && seconds > 1. {
            let cost = ((seconds * RATE as f64) as usize).min(super::MAX_WINDOW_PENDING);
            self.slow_window[channel] = cost;
            slow_interval(cost)
        } else {
            self.slow_window[channel] = 0;
            interval(seconds)
        }
    }

    fn next_preview(&mut self, channel: usize, seconds: f64, lane: &Lane<D::State>) -> usize {
        let compact = matches!(lane.preview, Preview::Compact(_));
        let opening = D::FULL_WINDOW && seconds > 1. && lane.pcm.len() <= NORMAL_LIMIT;
        let ready = (compact || opening)
            && lane
                .preview
                .text()
                .is_some_and(|s| !crate::sentences::complete_clause(s).is_empty());
        // A cheap draft with a translatable clause does not make the final
        // decode cheaper. Keep the time budget measured on the full window.
        if compact && ready {
            return slow_interval(self.slow_window[channel]);
        }
        let wait = self.observe(channel, seconds);
        if opening && !ready {
            // Revisit an unfinished opening near eight seconds of speech.
            // Leave room for two passes even if the first one was very slow.
            let remaining = super::MAX_WINDOW_PENDING - lane.pcm.len();
            return wait.min(remaining.max(2 * self.slow_window[channel]));
        }
        wait
    }
}

fn slow_interval(cost: usize) -> usize {
    (3 * cost).min(super::MAX_WINDOW_PENDING)
}

fn interval(seconds: f64) -> usize {
    ((3. * seconds * RATE as f64) as usize).clamp(RATE, NORMAL_LIMIT)
}

impl<D: Decoder> Recognizer for Windowed<D> {
    fn recognize(&mut self, samples: &[f32]) -> Result<String> {
        self.decoder.decode(samples)
    }
    fn start(&mut self, channel: usize, _: &str, _: bool) -> Result<()> {
        self.begin(channel, Vec::new());
        Ok(())
    }
    #[cfg(target_os = "macos")]
    fn resume(&mut self, channel: usize, audio: Vec<f32>) -> Result<()> {
        if !D::FULL_WINDOW || self.lanes[channel].is_some() || audio.len() > MAX_SAMPLES {
            return Err(STREAM_ERROR);
        }
        // Restore the prefix without running inference or emitting old captions.
        self.begin(channel, audio);
        Ok(())
    }
    fn discard(&mut self, channel: usize) {
        self.lanes[channel] = None;
    }
    fn append(
        &mut self,
        channel: usize,
        samples: &[f32],
        finish: bool,
        behind: bool,
    ) -> Result<Transcript> {
        let mut lane = self.lanes[channel].take().ok_or(STREAM_ERROR)?;
        if lane.pcm.len() + samples.len() > MAX_SAMPLES {
            return Err(INPUT_ERROR);
        }
        lane.pcm.extend_from_slice(samples);
        lane.pending += samples.len();
        // Each preview decodes the growing utterance. When capture is
        // already ahead, batch the backlog instead of spending another
        // full decode on obsolete intermediate text. Keep the normal
        // interval on the other lane and flush even an empty final packet.
        let cost = self.slow_window[channel];
        if behind && cost > 0 {
            // Budget for both a draft and a final. Keep batching even if
            // capture catches up a packet before the end of the turn.
            lane.interval = lane
                .interval
                .max((2 * cost).clamp(NORMAL_LIMIT, super::MAX_WINDOW_PENDING));
        }
        let threshold = if behind {
            NORMAL_LIMIT.max(lane.interval)
        } else {
            lane.interval
        };
        // Even an empty flush must replace a compact or incomplete draft.
        let strict = lane.pending > 0 || !matches!(lane.preview, Preview::Full(_));
        let decode = lane.pending >= threshold || (finish && !lane.pcm.is_empty() && strict);
        if decode {
            let begin = Instant::now();
            let mut full_cost = 0;
            lane.preview = if !finish {
                self.decoder.preview(&lane.pcm, &mut lane.state, cost > 0)?
            } else if lane.pending == lane.pcm.len() {
                // No prefix to reuse, and no follow-up that could use a cache.
                Preview::Full(self.decoder.decode(&lane.pcm)?)
            } else if lane.pending == 0
                && let Preview::Deferred(text) = lane.preview
            {
                // A cheap recovery says nothing about the cost of the full window.
                full_cost = cost;
                Preview::Full(self.decoder.recover(text, &lane.pcm))
            } else {
                Preview::Full(self.decoder.update(&lane.pcm, &mut lane.state)?)
            };
            let seconds = begin.elapsed().as_secs_f64();
            if finish {
                self.observe(channel, seconds);
                self.slow_window[channel] = self.slow_window[channel].max(full_cost);
            } else {
                lane.interval = self.next_preview(channel, seconds, &lane);
            }
            lane.pending = 0;
        }
        let draft = lane.preview.text();
        let text = draft.unwrap_or_default();
        let result = Transcript {
            rejected: finish && text.is_empty(),
            text: text.to_owned(),
            chunks: usize::from(decode && draft.is_some()),
            pending: lane.pending,
            windowed: true,
            ..Default::default()
        };
        if !finish {
            self.lanes[channel] = Some(lane);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Length;
    impl Decoder for Length {
        type State = ();
        fn decode(&mut self, data: &[f32]) -> Result<String> {
            Ok(data.len().to_string())
        }
    }
    #[test]
    fn acoustic_state_is_owned_by_one_turn_and_one_input() {
        struct Tracked;
        impl Decoder for Tracked {
            type State = Vec<f32>;

            fn decode(&mut self, _: &[f32]) -> Result<String> {
                Ok("one-shot".into())
            }
            fn update(&mut self, pcm: &[f32], prefix: &mut Self::State) -> Result<String> {
                assert!(pcm.starts_with(prefix));
                let before = prefix.len();
                prefix.extend_from_slice(&pcm[before..]);
                if pcm.last() == Some(&-1.) {
                    return Err(INPUT_ERROR);
                }
                Ok(before.to_string())
            }
        }
        let mut engine = Windowed::new(Tracked);
        for channel in [0, 1] {
            engine.start(channel, "", false).unwrap();
            let first = engine
                .append(channel, &vec![channel as f32; RATE], false, false)
                .unwrap();
            assert_eq!(first.text, "0");
        }
        let closed = engine.append(1, &[0.25], true, false).unwrap();
        assert_eq!(closed.text, RATE.to_string());
        assert!(engine.append(1, &[], true, false).is_err());
        engine.start(1, "", false).unwrap();
        assert_eq!(
            engine.append(1, &[0.5], true, false).unwrap().text,
            "one-shot"
        );
        assert_eq!(
            engine
                .append(0, &vec![0.3; RATE], false, false)
                .unwrap()
                .text,
            RATE.to_string()
        );
        engine.discard(0);
        assert!(engine.append(0, &[], true, false).is_err());
        engine.start(0, "", false).unwrap();
        assert_eq!(
            engine
                .append(0, &vec![0.75; RATE], false, false)
                .unwrap()
                .text,
            "0"
        );
        assert!(engine.append(0, &[-1.], true, false).is_err());
        assert!(engine.append(0, &[], true, false).is_err());
        engine.start(0, "", false).unwrap();
        assert_eq!(
            engine
                .append(0, &vec![0.4; RATE], false, false)
                .unwrap()
                .text,
            "0"
        );
    }

    #[test]
    fn incomplete_preview_keeps_audio_and_never_becomes_a_final() {
        struct Partial;
        impl Decoder for Partial {
            type State = ();
            fn decode(&mut self, audio: &[f32]) -> Result<String> {
                if audio.len() == 2 * RATE {
                    return Err(super::super::DECODE_ERROR);
                }
                Ok(audio.len().to_string())
            }
            fn preview(&mut self, audio: &[f32], _: &mut (), _: bool) -> Result<Preview> {
                if audio.len() == 2 * RATE {
                    return Ok(Preview::Pending);
                }
                self.decode(audio).map(Preview::Full)
            }
        }
        let mut engine = Windowed::new(Partial);
        for channel in [0, 1] {
            engine.start(channel, "", false).unwrap();
            let first = engine.append(channel, &[0.; RATE], false, false).unwrap();
            assert_eq!(first.text, RATE.to_string());
            let incomplete = engine.append(channel, &[0.; RATE], false, false).unwrap();
            assert_eq!(incomplete.chunks, 0);
            assert!(!incomplete.rejected && incomplete.text.is_empty());
        }
        assert_eq!(
            engine.append(0, &[], true, false).err(),
            Some(super::super::DECODE_ERROR)
        );
        assert_eq!(engine.append(0, &[], true, false).err(), Some(STREAM_ERROR));
        let closed = engine.append(1, &[0.], true, false).unwrap();
        assert_eq!(closed.text, (2 * RATE + 1).to_string());
        assert_eq!(closed.pending, 0);
    }

    #[test]
    fn deferred_recovery_tracks_the_input_and_keeps_the_full_decode_budget() {
        struct Deferred;
        impl Decoder for Deferred {
            type State = ();
            const FULL_WINDOW: bool = true;
            fn decode(&mut self, audio: &[f32]) -> Result<String> {
                Ok(audio.len().to_string())
            }
            fn preview(&mut self, audio: &[f32], _: &mut (), _: bool) -> Result<Preview> {
                Ok(Preview::Deferred(audio[0].to_string()))
            }
            fn recover(&mut self, text: String, audio: &[f32]) -> String {
                assert_eq!(text, audio[0].to_string());
                format!("recovered {text}")
            }
        }
        let mut engine = Windowed::new(Deferred);
        for channel in [0, 1] {
            engine.start(channel, "", false).unwrap();
            let pcm = vec![channel as f32; RATE];
            let draft = engine.append(channel, &pcm, false, false).unwrap();
            assert!(draft.text.is_empty() && !draft.rejected);
            assert_eq!(draft.chunks, 0);
        }
        engine.observe(0, 2.5);
        let closed = engine.append(0, &[], true, false).unwrap();
        assert_eq!(closed.text, "recovered 0");
        assert_eq!(closed.chunks, 1);
        assert_eq!(engine.slow_window, [5 * RATE / 2, 0]);
        let changed = engine.append(1, &[0.5], true, false).unwrap();
        assert_eq!(changed.text, (RATE + 1).to_string());
        engine.start(0, "", false).unwrap();
        assert_eq!(engine.append(0, &[1.], true, false).unwrap().text, "1");
    }

    #[test]
    fn compact_preview_is_replaced_even_without_a_tail() {
        struct Padded;
        impl Decoder for Padded {
            type State = ();
            const FULL_WINDOW: bool = true;
            fn decode(&mut self, audio: &[f32]) -> Result<String> {
                Ok(audio.len().to_string())
            }
            fn preview(&mut self, audio: &[f32], _: &mut (), slow: bool) -> Result<Preview> {
                if slow {
                    Ok(Preview::Compact("An early draft.".into()))
                } else {
                    self.decode(audio).map(Preview::Full)
                }
            }
        }
        let mut engine = Windowed::new(Padded);
        let pcm = vec![0.; 5 * RATE];
        for tail in [&[][..], &[0.5][..]] {
            engine.observe(0, 2.5);
            for channel in [0, 1] {
                engine.start(channel, "", false).unwrap();
            }
            let draft = engine.append(0, &pcm, false, false).unwrap();
            assert_eq!(draft.text, "An early draft.");
            assert_eq!(engine.slow_window[0], 5 * RATE / 2);
            let fast = engine.append(1, &pcm, false, false).unwrap();
            assert_eq!(fast.text, pcm.len().to_string());
            let closed = engine.append(0, tail, true, false).unwrap();
            assert_eq!(closed.text, (pcm.len() + tail.len()).to_string());
            assert_eq!(closed.chunks, 1);
            let cached = engine.append(1, &[], true, false).unwrap();
            assert_eq!(cached.text, fast.text);
            assert_eq!(cached.chunks, 0);
        }

        // Without a complete clause a faster preview can bring forward the next pass.
        engine.start(0, "", false).unwrap();
        let mut lane = engine.lanes[0].take().unwrap();
        lane.pcm.resize(3 * RATE, 0.);
        lane.preview = Preview::Full("We asked for".into());
        assert_eq!(engine.next_preview(0, 2.5, &lane), 5 * RATE);
        lane.preview = Preview::Full("The meeting ended.".into());
        assert_eq!(engine.next_preview(0, 2.5, &lane), 15 * RATE / 2);
        lane.pcm.resize(5 * RATE, 0.);
        lane.preview = Preview::Compact("We asked for".into());
        engine.observe(0, 2.5);
        assert_eq!(engine.next_preview(0, 1.5, &lane), 9 * RATE / 2);
    }

    #[test]
    fn backlogged_audio_batches_without_delaying_other_channels_or_the_final() {
        let mut e = Windowed::new(Length);
        for ch in 0..2 {
            e.start(ch, "", false).unwrap();
        }
        for i in 1..4 {
            let queued = e.append(0, &[0.; RATE], false, true).unwrap();
            assert_eq!((queued.chunks, queued.pending), (0, i * RATE));
        }
        assert_eq!(e.append(1, &[0.; RATE], false, false).unwrap().chunks, 1);
        let ready = e.append(0, &[0.; RATE], false, true).unwrap();
        assert_eq!((ready.chunks, ready.pending), (1, 0));
        assert_eq!(ready.text, "64000");
        e.append(0, &[0.; RATE], false, true).unwrap();
        let caught_up = e.append(0, &[0.; 800], false, false).unwrap();
        assert_eq!(caught_up.text, "80800");
        e.append(0, &[0.; 200], false, true).unwrap();
        let closed = e.append(0, &[], true, true).unwrap();
        assert_eq!(closed.text, "81000");
        assert_eq!(closed.pending, 0);
    }

    #[test]
    fn full_window_pacing_learns_cost_without_sharing_turns_or_delaying_the_final() {
        struct Full;
        impl Decoder for Full {
            type State = ();
            const FULL_WINDOW: bool = true;
            fn decode(&mut self, pcm: &[f32]) -> Result<String> {
                Ok(pcm.len().to_string())
            }
        }
        let mut e = Windowed::new(Full);
        let mut incremental = Windowed::new(Length);
        for seconds in [0., 0.333, 0.5, 1.] {
            assert_eq!(e.observe(0, seconds), incremental.observe(0, seconds));
            assert_eq!(e.slow_window, [0; 2]);
        }
        assert_eq!(incremental.observe(0, 2.5), NORMAL_LIMIT);
        assert_eq!(incremental.slow_window, [0; 2]);
        assert_eq!(e.observe(0, 20.), super::super::MAX_WINDOW_PENDING);
        assert_eq!(e.observe(0, 2.5), 7 * RATE + RATE / 2);
        for channel in [0, 1] {
            e.start(channel, "", false).unwrap();
        }
        let second = vec![0.; RATE];
        for n in 1..=3 {
            let batch = e.append(0, &second, false, n == 1).unwrap();
            assert_eq!((batch.chunks, batch.pending), (0, n * RATE));
        }
        assert_eq!(e.append(1, &second, false, false).unwrap().text, "16000");
        assert_eq!(e.append(1, &second, false, false).unwrap().text, "32000");
        assert_eq!(e.append(1, &second, false, false).unwrap().text, "48000");
        let final_turn = e.append(0, &[], true, false).unwrap();
        assert_eq!(final_turn.text, "48000");
        assert_eq!(final_turn.pending, 0);
        e.start(0, "", false).unwrap();
        assert_eq!(e.append(0, &second, false, false).unwrap().text, "16000");
        assert_eq!(e.append(1, &[0.], true, false).unwrap().text, "48001");

        // A six-second draft would occupy the worker just as the final
        // arrives. Buffer the tail even if the backlog briefly clears.
        e.observe(1, 5.);
        e.start(1, "", false).unwrap();
        for n in 1..=7 {
            let batch = e.append(1, &second, false, n < 6).unwrap();
            assert_eq!((batch.chunks, batch.pending), (0, n * RATE));
        }
        let complete = e.append(1, &[0.], true, false).unwrap();
        assert_eq!(complete.text, (7 * RATE + 1).to_string());
    }

    #[test]
    fn slow_preview_never_drops_tail_or_blocks_other_input() {
        let mut e = Windowed::new(Length);
        for ch in 0..2 {
            e.start(ch, "", false).unwrap();
        }
        e.append(0, &[0.; RATE], false, false).unwrap();
        assert_eq!(
            [interval(0.), interval(0.5), interval(2.)],
            [16000, 24000, 64000]
        );
        e.lanes[0].as_mut().unwrap().interval = interval(2.);
        for n in 1..4 {
            let draft = e.append(0, &[0.; RATE], false, false).unwrap();
            assert_eq!((draft.chunks, draft.pending), (0, n * RATE));
        }
        assert_eq!(e.append(1, &[0.; RATE], false, false).unwrap().chunks, 1);
        let final_result = e.append(0, &[0.; 300], true, false).unwrap();
        assert_eq!(final_result.text, "64300");
        assert_eq!(final_result.pending, 0);
    }
}
