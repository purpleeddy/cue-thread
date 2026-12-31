//! Bounded recovery for known ASR failure modes. Candidate words must come
//! from a second decode of the same PCM, never from an unconditional edit.
mod compound;
mod quantity;
mod switch;

pub(super) use compound::History as CompoundHistory;

use super::{Model, RATE};

fn words(text: &str) -> Vec<String> {
    // Dropping Hangul would turn "API를 확인하세요" into a bare glossary
    // entry, or make two terms separated by a Korean clause look adjacent.
    // Keep symbols inside technical names such as C++ and C#. Separately
    // spoken punctuation still doesn't count as a word.
    text.split(|c: char| !c.is_alphanumeric() && !matches!(c, '+' | '#'))
        .filter(|s| s.chars().any(char::is_alphanumeric))
        .map(str::to_ascii_lowercase)
        .collect()
}

fn hangul(c: char) -> bool {
    ('가'..='힣').contains(&c)
}

pub(super) struct Guard {
    bilingual: bool,
    pub(super) quantity: Option<quantity::Evidence>,
    pub(super) switch_history: Option<switch::History>,
    terms: Vec<Vec<String>>,
}

impl Guard {
    pub(super) fn new(context: &str, protect: bool, bilingual: bool) -> Option<Self> {
        if !bilingual && (!protect || context.is_empty()) {
            return None;
        }
        let terms = if protect {
            context
                .split(", ")
                .map(words)
                .filter(|w| !w.is_empty())
                .collect()
        } else {
            Vec::new()
        };
        Some(Self {
            bilingual,
            quantity: (bilingual && context.is_empty() && super::english_captions())
                .then(quantity::Evidence::default),
            switch_history: (bilingual && context.is_empty()).then(switch::History::default),
            terms,
        })
    }
    pub(super) fn wrong_script(&self, text: &str, samples: usize) -> bool {
        self.bilingual && samples <= RATE * 3 && crate::translation::foreign_script(text)
    }

    /// Adjacent glossary entries in insertion order are suspicious immediately.
    /// A single isolated term is withheld until the end of the utterance.
    pub(super) fn hint_match(&self, text: &str) -> (bool, bool) {
        if self.terms.is_empty() {
            return (false, false);
        }
        let found = words(text);
        let copied = self.terms.windows(2).any(|pair| {
            found
                .windows(pair[0].len() + pair[1].len())
                .any(|part| part.starts_with(&pair[0]) && part.ends_with(&pair[1]))
        });
        let repeated = self.terms.iter().any(|term| {
            found.len() > term.len()
                && found.len().is_multiple_of(term.len())
                && found.chunks_exact(term.len()).all(|chunk| chunk == term)
        });
        (copied || repeated, self.terms.contains(&found))
    }
    pub(super) fn recover_switch<M: Model>(
        &self,
        model: &mut M,
        audio: &[f32],
        text: &str,
        decodes: &mut usize,
    ) -> Option<String> {
        let history = self.switch_history.as_ref()?;
        if !(RATE * 3 / 2..=switch::MAX_SAMPLES).contains(&audio.len()) {
            return None;
        }
        let syllables = switch::short_korean(text, 4)?;
        // Neither elapsed time nor a prompted continuation establishes
        // that anything was actually spoken in a pause. Require surplus
        // voice, two earlier stable drafts and two agreeing audio reads.
        if !history.has_stable_prefix() || audio.iter().any(|s| !s.is_finite()) {
            return None;
        }
        history
            .locate(audio, text, syllables)?
            .confirm(model, audio, text, decodes)
    }
}
