//! Local, single-utterance Qwen3-ASR inference on the CPU.
//!
//! Architecture and preprocessing follow Qwen's reference inference code at
//! <https://github.com/QwenLM/Qwen3-ASR> and the two portable catalog configs.
//! This implementation reads checkpoint data only and never fetches a model.
#![forbid(unsafe_code)]

mod decoder;
mod draft;
mod encoder;
mod ops;
mod weights;

use cue_qwen_core::{Mel, Vocabulary};
use decoder::Decoder;
use draft::Draft;
use encoder::Encoder;
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::path::Path;
use std::sync::Arc;
use weights::Weights;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub struct Recognizer {
    pool: ThreadPool,
    mel: Mel,
    encoder: Encoder,
    decoder: Decoder,
    vocab: Vocabulary,
}

/// One utterance bound to one model. Dropping the utterance releases
/// all acoustic history and token candidates.
pub struct Utterance {
    owner: Arc<Recognizer>,
    cache: encoder::Cache,
    draft: Draft,
}

impl Utterance {
    /// Decode a growing prefix of the utterance. An edit or decrease in
    /// length is allowed and invalidates the changed acoustic suffix.
    pub fn transcribe(
        &mut self,
        pcm: &[f32],
        language: Option<&str>,
        max_tokens: usize,
    ) -> std::result::Result<String, String> {
        let prior = self.draft.take(pcm.len(), language);
        let (text, raw) =
            self.owner
                .run(pcm, language, max_tokens, Some(&mut self.cache), &prior)?;
        self.draft = Draft::new(pcm.len(), language, &raw);
        Ok(text)
    }
}

impl Recognizer {
    /// Load a local 0.6B or 1.7B model. No files in the directory are modified.
    pub fn load(root: &Path) -> std::result::Result<Self, String> {
        Self::open(root).map_err(|e| format!("Could not load Qwen3-ASR: {e}"))
    }

    fn open(root: &Path) -> Result<Self> {
        if !root.is_absolute() {
            return Err("Expected an absolute local Qwen checkpoint path".into());
        }
        let mut weights = Weights::open(root)?;
        // Repeated matrix-vector products saturate memory bandwidth quickly.
        // Keep the work inside one local pool instead of dispatching to every
        // logical CPU on each token while capture and translation are running.
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(8);
        Ok(Self {
            pool: ThreadPoolBuilder::new().num_threads(workers).build()?,
            vocab: Vocabulary::load(root)?,
            mel: Mel::new(),
            encoder: Encoder::load(&mut weights)?,
            decoder: Decoder::load(&mut weights)?,
        })
    }

    pub fn utterance(self: &Arc<Self>) -> Utterance {
        Utterance {
            owner: self.clone(),
            cache: encoder::Cache::default(),
            draft: Draft::default(),
        }
    }

    /// Transcribe up to 30 seconds of normalized 16 kHz mono samples. Pass
    /// `None` for language detection, or force `"English"` or `"Korean"`.
    pub fn transcribe(
        &self,
        pcm: &[f32],
        language: Option<&str>,
        max_tokens: usize,
    ) -> std::result::Result<String, String> {
        self.run(pcm, language, max_tokens, None, &[])
            .map(|(text, _)| text)
    }

    fn run(
        &self,
        pcm: &[f32],
        language: Option<&str>,
        max_tokens: usize,
        cache: Option<&mut encoder::Cache>,
        prior: &[usize],
    ) -> std::result::Result<(String, Vec<usize>), String> {
        if pcm.is_empty() || pcm.len() > 30 * 16_000 || !pcm.iter().all(|x| x.is_finite()) {
            return Err("Expected 16 kHz mono PCM, up to 30 seconds".into());
        }
        if !(1..=768).contains(&max_tokens) {
            return Err("Expected a token limit of 1 to 768".into());
        }
        self.pool
            .install(|| -> Result<_> {
                let audio = self.encoder.encode(&self.mel.features(pcm), cache)?;
                let raw = self.decoder.generate(&audio, language, max_tokens, prior)?;
                let text = self
                    .vocab
                    .text(decoder::transcript(&raw, language.is_none()));
                Ok((text, raw))
            })
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_relative_checkpoint() {
        assert!(Recognizer::load(Path::new("qwen")).is_err());
    }

    #[test]
    #[ignore = "requires CUE_QWEN_MODEL pointing to a portable catalog checkpoint"]
    fn transcribe_sample() {
        let path = std::env::var_os("CUE_QWEN_MODEL").unwrap();
        let recognizer = Recognizer::load(Path::new(&path)).unwrap();
        assert!(recognizer.transcribe(&[], None, 768).is_err());
        assert!(recognizer.transcribe(&[f32::NAN], None, 768).is_err());
        assert!(recognizer.transcribe(&[0.; 160], None, 0).is_err());
        assert!(recognizer.transcribe(&vec![0.; 480001], None, 768).is_err());
        let pcm: Vec<_> = include_bytes!("../../../support/sample.pcm")
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| i16::from_le_bytes(*s) as f32 / 32768.)
            .collect();
        for language in [Some("English"), None] {
            let start = std::time::Instant::now();
            let text = recognizer.transcribe(&pcm, language, 768).unwrap();
            eprintln!("{language:?} {:?}: {text}", start.elapsed());
            assert_eq!(
                text,
                "In this case, as in most others, what may be taken as certain in advance is rather vague."
            );
        }
    }

    #[test]
    #[ignore = "requires CUE_QWEN_MODEL pointing to a portable catalog checkpoint"]
    fn verified_prefix_matches_greedy_ids_even_after_edits() {
        let root = std::env::var_os("CUE_QWEN_MODEL").unwrap();
        let model = Recognizer::load(Path::new(&root)).unwrap();
        let mut cache = encoder::Cache::default();
        let mut draft = Draft::default();
        let pcm: Vec<_> = include_bytes!("../../../support/sample.pcm")
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| f32::from(i16::from_le_bytes(*v)) / 32768.)
            .collect();
        let en = Some("English");
        // The second input grows normally. The third starts somewhere
        // else, so the previous transcript cannot be trusted at all.
        for (slice, language) in [
            (&pcm[..32_000], en),
            (&pcm[..48_000], en),
            (&pcm[16_000..80_000], en),
            (&pcm[..80_000], None),
            (&pcm[..96_000], None),
        ] {
            let baseline = model.run(slice, language, 128, None, &[]).unwrap();
            let hints = draft.take(slice.len(), language);
            let actual = model
                .run(slice, language, 128, Some(&mut cache), &hints)
                .unwrap();
            assert_eq!(baseline, actual);
            draft = Draft::new(slice.len(), language, &actual.1);
        }
    }

    #[test]
    #[ignore = "requires CUE_QWEN_MODEL pointing to a portable catalog checkpoint"]
    fn cached_stream_matches_full_decodes_across_a_gain_change() {
        let root = std::env::var_os("CUE_QWEN_MODEL").unwrap();
        let model = Arc::new(Recognizer::load(Path::new(&root)).unwrap());
        let mut turn = model.utterance();
        let mut pcm: Vec<_> = include_bytes!("../../../support/sample.pcm")
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| f32::from(i16::from_le_bytes(*v)) / 131_072.)
            .cycle()
            .take(160_000)
            .collect();
        // Immediately before the attention window closes, a reflected tail
        // can already produce the full token count. The audio later gets louder.
        for n in [127_840, 128_000, 136_000, 160_000, 24_000] {
            if n == 160_000 {
                for x in &mut pcm[136_000..] {
                    *x *= 4.;
                }
            }
            model.pool.install(|| {
                let mel = model.mel.features(&pcm[..n]);
                let expected = model.encoder.encode(&mel, None).unwrap();
                let actual = model.encoder.encode(&mel, Some(&mut turn.cache)).unwrap();
                assert_eq!(expected.len(), actual.len());
                assert!(
                    expected
                        .iter()
                        .zip(actual)
                        .all(|(x, y)| x.is_finite() && x.to_bits() == y.to_bits()),
                    "prefix of {n} samples"
                );
            });
        }
        let reference = model
            .transcribe(&pcm[..48000], Some("English"), 128)
            .unwrap();
        assert_eq!(
            turn.transcribe(&pcm[..48000], Some("English"), 128)
                .unwrap(),
            reference
        );
        drop(turn);
        assert_eq!(Arc::strong_count(&model), 1);
    }
}
