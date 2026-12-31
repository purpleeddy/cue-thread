//! Local Apple-silicon Qwen3-ASR inference. The Rust graph uses the catalog
//! checkpoint, native MLX operations and no downloaded code or tokenizer cache.
//! Reference architecture: https://github.com/QwenLM/Qwen3-ASR
mod decoder;
mod encoder;
mod ffi;
mod tensor;
mod tokenizer;
mod weights;

use super::{INPUT_ERROR, LOAD_ERROR, MAX_SAMPLES, Result, streaming};
use cue_qwen_core::{BINS, Mel, MelCache};
use decoder::{Decoder, Input, Prefix};
use encoder::{ConvCache, Encoder, TOKENS, WINDOW};
use tokenizer::Tokenizer;

pub(super) fn available() -> bool {
    tensor::Gpu::open().is_ok()
}

// A build runner may have no Metal device. Check every imported function
// without claiming the installed GPU can run the user's model.
pub(super) fn linked() -> bool {
    ffi::api().is_ok()
}

pub(super) struct Model {
    mel: Mel,
    encoder: Encoder,
    decoder: Decoder,
    tokenizer: Tokenizer,
    compact_17: bool,
}

#[derive(Default)]
pub(super) struct State {
    mel: MelCache,
    peak: Option<f32>,
    conv: ConvCache,
    prefix: Option<Prefix>,
    prompt: Option<(Vec<i32>, Vec<i32>)>,
    ids: Vec<usize>,
    korean: bool,
    uncertain: bool,
    updates: usize,
    recheck: Option<Acoustics>,
}

// A complete acoustic window is independent of the text prompt. A tail
// whose first eight seconds are already in the decoder KV cannot be reused
// after a language or glossary change.
struct Acoustics {
    samples: usize,
    audio: tensor::Array,
    length: i32,
}

impl State {
    // The 1.7B 4-bit decoder can fill the entire draft with English before
    // hearing two seconds of Korean. Reverify that prefix on the fourth
    // scheduled update. This uses the normal bounded draft and no extra pass.
    fn long_early_draft(&self, samples: usize) -> bool {
        self.updates == 3
            && !self.korean
            && self.ids.len() > streaming::MAX_DRAFT
            && (2 * super::RATE..=3 * super::RATE).contains(&samples)
    }
}

impl Model {
    fn acoustic_input(
        &mut self,
        state: &mut State,
        samples: &[f32],
        limit: usize,
    ) -> Result<(Acoustics, i32)> {
        if let Some(input) = state.recheck.take()
            && state.updates == 0
            && input.samples == samples.len()
        {
            return Ok((input, 0));
        }
        let (mel, peak) = self.mel.extend(samples, &mut state.mel);
        if state.peak != Some(peak) {
            state.conv = ConvCache::default();
            state.prefix = None;
            state.peak = Some(peak);
        }
        let first = if state.prefix.is_some() { WINDOW } else { 0 };
        let freeze = if mel.len() / BINS > WINDOW && limit == 256 {
            TOKENS
        } else {
            0
        };
        let (audio, length) = self
            .encoder
            .encode(&mel[first * BINS..], first, &mut state.conv)?;
        Ok((
            Acoustics {
                samples: samples.len(),
                audio,
                length,
            },
            freeze,
        ))
    }

    pub(super) fn load(root: &std::path::Path) -> Result<Self> {
        let mut weights = weights::Weights::open(root)?;
        Ok(Self {
            compact_17: weights.text == 2048 && weights.bits == 4,
            mel: Mel::new(),
            tokenizer: Tokenizer::load(root)?,
            encoder: Encoder::load(&mut weights).map_err(|_| LOAD_ERROR)?,
            decoder: Decoder::load(&mut weights).map_err(|_| LOAD_ERROR)?,
        })
    }
}

impl streaming::Model for Model {
    type State = State;

    fn uncertain_language(state: &State) -> bool {
        state.uncertain
    }

    fn for_recheck(previous: State) -> State {
        // Retries use the very same PCM. Reuse the fixed mel and convolution
        // rows for the next append, never the previous prompt or text KV.
        State {
            mel: previous.mel,
            peak: previous.peak,
            conv: previous.conv,
            recheck: previous.recheck,
            ..State::default()
        }
    }

    fn decode(
        &mut self,
        s: &mut State,
        samples: &[f32],
        context: &str,
        language: Option<&str>,
        limit: usize,
    ) -> Result<String> {
        if samples.is_empty() || samples.len() > MAX_SAMPLES {
            return Err(INPUT_ERROR);
        }
        let (input, freeze) = self.acoustic_input(s, samples, limit)?;
        // Do not freeze a spurious third-language header from the first
        // second. Let the next scheduled update reconsider it with more
        // audio, without adding a decode or forcing English into Korean.
        let reconsider = language.is_none()
            && limit == 256
            && ((self.compact_17 && context.is_empty() && s.long_early_draft(samples.len()))
                || (samples.len() <= 3 * super::RATE && s.uncertain));
        let draft = if s.updates >= 2 && !reconsider {
            self.tokenizer
                .rollback(&mut s.ids, streaming::revision(language, s.korean))
        } else {
            std::mem::take(&mut s.ids)
        };
        if s.prompt.is_none() {
            s.prompt = Some(self.tokenizer.prompt(context, language)?);
        }
        let (head, tail) = s.prompt.as_ref().ok_or(INPUT_ERROR)?;
        let redirected = self.decoder.generate(
            Input {
                head,
                audio: &input.audio,
                length: input.length,
                tail,
                freeze,
                draft: &draft,
                automatic: language.is_none(),
                limit,
            },
            &mut s.prefix,
            &mut s.ids,
        )?;
        s.uncertain = language.is_none() && (redirected || tokenizer::third_language(&s.ids));
        // Keep no extra reference for ordinary English.
        if freeze == 0 && limit == 256 && (language.is_none() || !context.is_empty()) {
            s.recheck = Some(input);
        }
        s.updates += 1;
        let text = self.tokenizer.display_text(&s.ids, language);
        s.korean = language != Some("English") && streaming::has_hangul(&text);
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::encoder::{TOKENS, WINDOW};
    use super::streaming::Model as _;
    use super::{Model, State};

    #[test]
    fn early_language_check_is_bounded_to_one_oversized_draft() {
        let mut s = State {
            updates: 3,
            ids: vec![1; super::streaming::MAX_DRAFT + 1],
            ..Default::default()
        };
        assert!(s.long_early_draft(32_000));
        assert!(s.long_early_draft(40_000));
        assert!(!s.long_early_draft(24_000));
        assert!(!s.long_early_draft(64_000));
        s.updates += 1;
        assert!(!s.long_early_draft(40_000));
        s.updates -= 1;
        s.korean = true;
        assert!(!s.long_early_draft(32_000));
        s.korean = false;
        s.ids.pop();
        assert!(!s.long_early_draft(32_000));
    }

    #[test]
    #[ignore = "set CUETHREAD_TEST_ASR to a Qwen checkpoint and build native libraries"]
    fn prompt_recheck_reuses_only_the_same_complete_audio() {
        let path = std::env::var_os("CUETHREAD_TEST_ASR").unwrap();
        let mut model = Model::load(path.as_ref()).unwrap();
        let audio: Vec<_> = include_bytes!("../../support/sample.pcm")
            .chunks_exact(2)
            .map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.)
            .collect();
        let plain = Some("English");
        let mut times = [Vec::new(), Vec::new()];
        let mut next_times = [Vec::new(), Vec::new()];
        for i in 0..8 {
            let n = 24_000 + 8_000 * i;
            let mut prior = State::default();
            model
                .decode(&mut prior, &audio[..n], "Camera, Battery", plain, 256)
                .unwrap();
            assert!(prior.recheck.is_some());
            let peak = prior.peak;
            let mut retry = Model::for_recheck(prior);
            assert!(retry.ids.is_empty() && retry.prefix.is_none() && retry.prompt.is_none());
            let mut fresh = State::default();
            let order = if i % 2 == 0 { [0, 1] } else { [1, 0] };
            for variant in order {
                let state = if variant == 0 { &mut fresh } else { &mut retry };
                let start = std::time::Instant::now();
                model.decode(state, &audio[..n], "", plain, 256).unwrap();
                times[variant].push(start.elapsed().as_micros());
            }
            assert_eq!(retry.ids, fresh.ids);
            assert_eq!(retry.peak, peak);
            assert!(peak.is_some() && retry.recheck.is_none());
            let mut next = audio[..n + 800].to_owned();
            if i >= 4 {
                for (i, x) in next[n..].iter_mut().enumerate() {
                    *x = if i % 2 == 0 { 1.0 } else { -1.0 };
                }
            }
            // Match a cold acoustic pass, retaining only the fresh prompt's
            // decoder history so both paths verify the same draft.
            fresh.mel = Default::default();
            fresh.peak = None;
            for variant in order {
                let state = if variant == 0 { &mut fresh } else { &mut retry };
                let start = std::time::Instant::now();
                model.decode(state, &next, "", plain, 256).unwrap();
                next_times[variant].push(start.elapsed().as_micros());
            }
            assert_eq!(retry.peak, fresh.peak);
            if i >= 4 {
                assert_ne!(retry.peak, peak);
            }
            assert_eq!(retry.ids, fresh.ids);
        }
        let [mut direct, mut reused] = next_times;
        for range in [0..4, 4..8] {
            direct[range.clone()].sort_unstable();
            reused[range.clone()].sort_unstable();
            let i = range.start + 1;
            eprintln!(
                "4 appends (gain change {}), median {} → {} µs",
                i >= 4,
                direct[i],
                reused[i]
            );
        }
        let [mut direct, mut reused] = times;
        direct.sort_unstable();
        reused.sort_unstable();
        eprintln!(
            "8 complete prompt rechecks, median {} → {} µs",
            direct[3], reused[3]
        );
    }

    #[test]
    fn attention_window_uses_thirteen_tokens_per_full_chunk() {
        assert_eq!(WINDOW / 100 * 13, TOKENS as usize);
    }

    #[test]
    #[ignore = "set CUETHREAD_TEST_ASR to a Qwen checkpoint and build native libraries"]
    fn cached_short_tail_matches_a_full_acoustic_pass() {
        let path = std::env::var_os("CUETHREAD_TEST_ASR").unwrap();
        let mut model = Model::load(path.as_ref()).unwrap();
        // Repeat a quieter copy to extend the sample past the first window
        // without changing the peak that controls normalization.
        let mut pcm: Vec<_> = include_bytes!("../../support/sample.pcm")
            .chunks_exact(2)
            .map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.)
            .collect();
        pcm.extend_from_within(..);
        for x in &mut pcm[8 * 16000..] {
            *x *= 0.5;
        }
        let mut cached = State::default();
        for n in [8 * 16000, 8 * 16000 + 8000] {
            model
                .decode(&mut cached, &pcm[..n], "", Some("English"), 256)
                .unwrap();
        }
        assert!(cached.prefix.is_some());
        for frames in [860, 899, 900, 901] {
            let mut fresh = State {
                ids: cached.ids.clone(),
                updates: cached.updates,
                ..Default::default()
            };
            let peak = cached.peak;
            let audio = &pcm[..frames * 160];
            for state in [&mut cached, &mut fresh] {
                model
                    .decode(state, audio, "", Some("English"), 256)
                    .unwrap();
            }
            assert_eq!(cached.peak, peak);
            assert_eq!(cached.ids, fresh.ids, "frame count {frames}");
        }
    }
}
