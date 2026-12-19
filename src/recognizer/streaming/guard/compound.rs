//! Resolve a disputed technical noun phrase. The acronym and the head noun
//! must survive the revision. Two independent reads must agree on the words
//! between them. Neither read is prompted with candidate terms.
use super::{Model, RATE};
use crate::recognizer::streaming::FIRST;
use regex::Regex;
use std::sync::LazyLock;

static INITIALS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[A-Z]{2,5}\b").unwrap());
static PHRASE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ ([a-zA-Z]{3,14}) ((?i:team|model|system|agent|limit))\b").unwrap()
});

fn anchor(text: &str) -> Option<regex::Match<'_>> {
    let mut tags = INITIALS.find_iter(text);
    let tag = tags.next()?;
    tags.next().is_none().then_some(tag)
}

fn agreed_spelling(mut a: String, b: String) -> Option<String> {
    if a == b {
        return Some(a);
    }
    // A title-case variant can use the attested lowercase form. Disputed
    // internal capitals may be part of a name, so leave the caption alone.
    if !a.eq_ignore_ascii_case(&b)
        || [&a, &b]
            .iter()
            .any(|word| word.bytes().skip(1).any(|c| c.is_ascii_uppercase()))
    {
        return None;
    }
    a.make_ascii_lowercase();
    Some(a)
}

struct Phrase<'a> {
    middle: &'a str,
    noun: &'a str,
    start: usize,
}

// Store at most one initialism and two short phrases per utterance.
#[derive(Default)]
pub(in crate::recognizer::streaming) struct History {
    tag: String,
    at: usize,
    first: Option<(String, String)>,
    second: Option<String>,
}

impl History {
    fn phrase<'a>(&self, text: &'a str) -> Option<Phrase<'a>> {
        let tag = anchor(text)?;
        if tag.as_str() != self.tag {
            return None;
        }
        let parts = PHRASE.captures(&text[tag.end()..])?;
        Some(Phrase {
            middle: parts.get(1)?.as_str(),
            noun: parts.get(2)?.as_str(),
            start: tag.end() + parts.get(1)?.start(),
        })
    }

    pub(in crate::recognizer::streaming) fn observe(&mut self, text: &str, end: usize) {
        if self.at == 0 {
            if end <= RATE * 4
                && text
                    .as_bytes()
                    .windows(2)
                    .any(|b| b[0].is_ascii_uppercase() && b[1].is_ascii_uppercase())
                && let Some(tag) = anchor(text)
            {
                self.at = end;
                self.tag.push_str(tag.as_str());
            }
        } else if end == self.at + FIRST
            && let Some(p) = self.phrase(text)
        {
            self.first = Some((p.middle.to_owned(), p.noun.to_owned()));
        } else if end == self.at + RATE
            && let Some((_, noun)) = &self.first
            && let Some(p) = self.phrase(text)
            && p.noun == noun
        {
            self.second = Some(p.middle.to_owned());
        }
    }

    pub(in crate::recognizer::streaming) fn confirm<M: Model>(
        &self,
        model: &mut M,
        audio: &[f32],
        text: &str,
        decodes: &mut usize,
    ) -> Option<String> {
        let second = self.second.as_deref()?;
        let (first, noun) = self.first.as_ref()?;
        let original = self.phrase(text)?;
        let word = original.middle;
        if original.noun != noun
            || !word.bytes().all(|b| b.is_ascii_lowercase())
            || (word.eq_ignore_ascii_case(first) && word.eq_ignore_ascii_case(second))
            || self.at < RATE
            || audio.len() > 6 * RATE
            || !text.is_ascii()
        {
            return None;
        }
        // The first full phrase was heard one half-second after the tag.
        // Keep 500 ms of tail, then move the two-second window by 250 ms.
        let start = self.at - RATE;
        let end = self.at + RATE;
        let shift = RATE / 4;
        // The second draft ended at `end`. Requiring audio beyond it also
        // rules out an empty flush that reuses that draft as the final text.
        let window = audio.get(start..end + shift)?;
        if window.iter().any(|s| !s.is_finite()) {
            return None;
        }
        let mut read = |offset: usize| {
            *decodes += 1;
            let words = model
                .decode(
                    &mut M::State::default(),
                    &window[offset..offset + RATE * 2],
                    "",
                    Some("English"),
                    32,
                )
                .ok()?;
            let check = self.phrase(&words)?;
            if !check.noun.eq_ignore_ascii_case(noun) || check.middle.eq_ignore_ascii_case(word) {
                return None;
            }
            Some(check.middle.to_owned())
        };
        let candidate = read(0)?;
        // A reversal of two drafts must return to one of them. Only a
        // repeated early reading justifies checking a third interpretation.
        if (first != second
            && !first.eq_ignore_ascii_case(&candidate)
            && !second.eq_ignore_ascii_case(&candidate))
            || !crate::captions::important_words(word).is_empty()
            || !crate::captions::important_words(&candidate).is_empty()
        {
            return None;
        }
        let agreed = agreed_spelling(candidate, read(shift)?)?;
        let mut result = text.to_owned();
        result.replace_range(original.start..original.start + word.len(), &agreed);
        Some(result)
    }
}
