//! Window-based recognition for Whisper and the portable CPU engine. Bound
//! intermediate work by the observed decode time and always flush at the end.
use super::{INPUT_ERROR, MAX_SAMPLES, RATE, Recognizer, Result, STREAM_ERROR, Transcript};
use std::time::Instant;

pub(super) const MAX_INTERVAL: usize = 4 * RATE;

pub(super) trait Decoder {
    type State: Default;

    fn decode(&mut self, audio: &[f32]) -> Result<String>;

    fn update(&mut self, audio: &[f32], _state: &mut Self::State) -> Result<String> {
        self.decode(audio)
    }

    /// None withholds an incomplete preview. A final must always use a
    /// strict decode, including when it arrives without any more audio.
    fn preview(&mut self, audio: &[f32], state: &mut Self::State) -> Result<Option<String>> {
        self.update(audio, state).map(Some)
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
    text: Option<String>,
}

pub(super) struct Windowed<D: Decoder> {
    decoder: D,
    lanes: [Option<Lane<D::State>>; 2],
}

impl<D: Decoder> Windowed<D> {
    pub(super) fn new(decoder: D) -> Self {
        Self {
            decoder,
            lanes: [None, None],
        }
    }
}

fn interval(seconds: f64) -> usize {
    ((3. * seconds * RATE as f64) as usize).clamp(RATE, MAX_INTERVAL)
}

impl<D: Decoder> Recognizer for Windowed<D> {
    fn recognize(&mut self, samples: &[f32]) -> Result<String> {
        self.decoder.decode(samples)
    }
    fn start(&mut self, channel: usize, _: &str, _: bool) -> Result<()> {
        self.lanes[channel] = Some(Lane {
            state: D::State::default(),
            pcm: Vec::new(),
            pending: 0,
            interval: RATE,
            text: None,
        });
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
        let threshold = if behind { MAX_INTERVAL } else { lane.interval };
        let decode = lane.pending >= threshold
            || (finish && !lane.pcm.is_empty() && (lane.pending > 0 || lane.text.is_none()));
        if decode {
            let begin = Instant::now();
            let text = if !finish {
                self.decoder.preview(&lane.pcm, &mut lane.state)?
            } else if lane.pending == lane.pcm.len() {
                // No prefix to reuse, and no follow-up that could use a cache.
                Some(self.decoder.decode(&lane.pcm)?)
            } else {
                Some(self.decoder.update(&lane.pcm, &mut lane.state)?)
            };
            lane.text = text.map(|s| s.trim().to_owned());
            lane.interval = interval(begin.elapsed().as_secs_f64());
            lane.pending = 0;
        }
        let text = lane.text.as_deref().unwrap_or_default();
        let result = Transcript {
            rejected: finish && text.is_empty(),
            text: text.to_owned(),
            chunks: usize::from(decode && lane.text.is_some()),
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
            fn preview(&mut self, audio: &[f32], _: &mut ()) -> Result<Option<String>> {
                if audio.len() == 2 * RATE {
                    return Ok(None);
                }
                self.decode(audio).map(Some)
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
