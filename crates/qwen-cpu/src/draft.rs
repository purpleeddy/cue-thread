//! Local hints only. No previous waveform, model state or accepted transcript
//! is required to prove a token for the current prefix.
const LIMIT: usize = 32;

use cue_qwen_core::{END_OF_TEXT, IM_END};

#[derive(Default)]
pub(super) struct Draft {
    samples: usize,
    language: Option<String>,
    ids: Box<[usize]>,
}

impl Draft {
    pub fn new(samples: usize, language: Option<&str>, raw: &[usize]) -> Self {
        // Successful generations always end with a stop ID. Preserve raw
        // automatic language markers but never propose the previous stop.
        let [body @ .., END_OF_TEXT | IM_END] = raw else {
            return Self::default();
        };
        Self {
            samples,
            language: language.map(str::to_owned),
            ids: body[..body.len().min(LIMIT)].into(),
        }
    }

    // Take before validation and inference. Any error leaves an empty draft.
    // Growth does not imply equal audio. Even edited inputs are safe because
    // the decoder validates every proposed ID against the current logits.
    pub fn take(&mut self, samples: usize, language: Option<&str>) -> Box<[usize]> {
        let previous = std::mem::take(self);
        if samples > previous.samples && language == previous.language.as_deref() {
            previous.ids
        } else {
            Box::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cue_qwen_core::ASR_TEXT;

    #[test]
    fn raw_header_and_cap_survive_but_terminator_and_old_turns_do_not() {
        let mut a = Draft::new(8, None, &[11528, 16134, ASR_TEXT, 8, END_OF_TEXT]);
        let mut b = Draft::new(8, None, &(0..100).chain([IM_END]).collect::<Vec<_>>());
        assert_eq!(&*a.take(9, None), &[11528, 16134, ASR_TEXT, 8]);
        assert_eq!(&*b.take(9, None), (0..LIMIT).collect::<Vec<_>>());
        // Without a new successful commit, the next call sees no draft.
        assert!(a.take(10, None).is_empty());
        assert!(Draft::new(8, None, &[]).take(9, None).is_empty());
        assert!(Draft::new(8, None, &[37]).take(9, None).is_empty());
        assert!(Draft::default().take(10, None).is_empty());
        assert!(Draft::new(8, None, &[IM_END]).take(9, None).is_empty());
    }

    #[test]
    fn no_hint_after_language_switch_or_non_growing_update() {
        for previous in [None, Some("English"), Some("Korean")] {
            for language in [None, Some("English"), Some("Korean")] {
                for samples in [7, 8, 9] {
                    let mut d = Draft::new(8, previous, &[17, IM_END]);
                    let hints = d.take(samples, language);
                    assert_eq!(
                        hints.len(),
                        usize::from(language == previous && samples > 8)
                    );
                    assert!(d.take(10, previous).is_empty());
                }
            }
        }
    }
}
