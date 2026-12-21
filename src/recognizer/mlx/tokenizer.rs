//! The catalog uses Qwen byte-level BPE. Only the bounded printable-ASCII
//! glossary can enter the system prompt. Generated text supports full UTF-8.
use super::super::{DECODE_ERROR, LOAD_ERROR, Result};
use cue_qwen_core::{ASR_TEXT, END_OF_TEXT, PREFIX, SUFFIX, Vocabulary, language_tokens};
use std::{collections::HashMap, fs::File, io::Read, path::Path};

const SPACE: char = 'Ġ';
type MergeTable = HashMap<(i32, i32), (u32, i32)>;

pub(super) struct Tokenizer {
    vocab: Vocabulary,
    // Most sessions have no glossary. Build the merge table only if needed.
    rules: String,
    merges: Option<MergeTable>,
}

fn single(byte: u8) -> i32 {
    if byte == b' ' {
        220
    } else {
        i32::from(byte) - 33
    }
}

/// ASCII subset of the Qwen2 pre-tokenization pattern. Keep a leading space
/// with a following word or punctuation and split numbers into single digits.
fn next_piece(s: &str) -> usize {
    let input = s.as_bytes();
    if input[0] == b'\'' {
        for suffix in ["'s", "'t", "'re", "'ve", "'m", "'ll", "'d"] {
            if s.get(..suffix.len())
                .is_some_and(|x| x.eq_ignore_ascii_case(suffix))
            {
                return suffix.len();
            }
        }
    }
    if input[0].is_ascii_digit() {
        return 1;
    }
    let start = usize::from(!input[0].is_ascii_alphabetic());
    let letters = input[start..]
        .iter()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    if letters > 0 {
        return start + letters;
    }
    let start = usize::from(input[0] == b' ');
    let symbols = input[start..]
        .iter()
        .take_while(|c| c.is_ascii_punctuation())
        .count();
    if symbols > 0 {
        return start + symbols;
    }
    let spaces = input.iter().take_while(|&&c| c == b' ').count();
    if spaces == input.len() {
        spaces
    } else {
        spaces.saturating_sub(1).max(1)
    }
}

/// Only inspect a complete language declaration, never words in the transcript.
pub(super) fn third_language(ids: &[usize]) -> bool {
    let Some(end) = ids.iter().take(8).position(|&id| id == ASR_TEXT) else {
        return false;
    };
    let english = language_tokens(Some("English")).unwrap();
    let korean = language_tokens(Some("Korean")).unwrap();
    let header = &ids[..=end];
    end >= 2 && header[0] == english[0] && header != english && header != korean
}

#[test]
fn third_language_requires_explicit_complete_header() {
    for language in ["Korean", "English"] {
        assert!(!third_language(language_tokens(Some(language)).unwrap()));
    }
    assert!(!third_language(&[ASR_TEXT, 11528, 55]));
    assert!(!third_language(&[11528, 55]));
    assert!(third_language(&[11528, 55, 66, ASR_TEXT, 33]));
}

impl Tokenizer {
    pub fn load(root: &Path) -> Result<Self> {
        let vocab = Vocabulary::load(root).map_err(|_| LOAD_ERROR)?;
        let mut rules = String::new();
        let path = root.join("merges.txt");
        if path.is_symlink() || !path.is_file() {
            return Err(LOAD_ERROR);
        }
        File::open(path)
            .and_then(|f| f.take(2_000_001).read_to_string(&mut rules))
            .map_err(|_| LOAD_ERROR)?;
        if rules.len() > 2_000_000 || !rules.starts_with("#version:") {
            return Err(LOAD_ERROR);
        }
        Ok(Self {
            vocab,
            rules,
            merges: None,
        })
    }

    fn build(&mut self) {
        let entries: HashMap<_, _> = (0..END_OF_TEXT)
            .filter_map(|i| {
                self.vocab
                    .piece(i)
                    .filter(|p| p.is_ascii())
                    .map(|s| (s, i as i32))
            })
            .collect();
        let mut table = HashMap::new();
        for (rank, line) in self.rules.lines().enumerate() {
            if line.starts_with('#') {
                continue;
            }
            let Some((a, b)) = line.split_once(' ') else {
                continue;
            };
            if !a
                .chars()
                .chain(b.chars())
                .all(|c| c.is_ascii() || c == SPACE)
            {
                continue;
            }
            let (left, right) = (a.replace(SPACE, " "), b.replace(SPACE, " "));
            if let (Some(&l), Some(&r), Some(&id)) = (
                entries.get(left.as_bytes()),
                entries.get(right.as_bytes()),
                entries.get([left.as_bytes(), right.as_bytes()].concat().as_slice()),
            ) {
                table.insert((l, r), (rank as u32, id));
            }
        }
        self.merges = Some(table);
        self.rules = String::new();
    }
    fn encode(&mut self, mut text: &str) -> Result<Vec<i32>> {
        if text.is_empty() {
            return Ok(Vec::new());
        }
        if text.len() > 256 || !text.bytes().all(|c| matches!(c, 32..=126)) {
            return Err(DECODE_ERROR);
        }
        if self.merges.is_none() {
            self.build();
        }
        let table = self.merges.as_ref().ok_or(LOAD_ERROR)?;
        let mut result = Vec::new();
        while !text.is_empty() {
            let (piece, rest) = text.split_at(next_piece(text));
            text = rest;
            let mut ids: Vec<_> = piece.bytes().map(single).collect();
            while let Some((_, left, right, merged)) = ids
                .windows(2)
                .filter_map(|p| {
                    table
                        .get(&(p[0], p[1]))
                        .map(|&(rank, v)| (rank, p[0], p[1], v))
                })
                .min_by_key(|x| x.0)
            {
                let mut next = Vec::with_capacity(ids.len());
                let mut i = 0;
                while i < ids.len() {
                    if ids[i] == left && ids.get(i + 1) == Some(&right) {
                        next.push(merged);
                        i += 2;
                    } else {
                        next.push(ids[i]);
                        i += 1;
                    }
                }
                ids = next;
            }
            result.extend(ids);
        }
        Ok(result)
    }
    pub fn prompt(
        &mut self,
        context: &str,
        language: Option<&str>,
    ) -> Result<(Vec<i32>, Vec<i32>)> {
        let mut head: Vec<_> = PREFIX[..3].iter().map(|&x| x as i32).collect();
        head.extend(self.encode(context)?);
        head.extend(PREFIX[3..].iter().map(|&x| x as i32));
        let tail = SUFFIX
            .iter()
            .chain(language_tokens(language).map_err(|_| DECODE_ERROR)?)
            .map(|&x| x as i32)
            .collect();
        Ok((head, tail))
    }
    fn text(&self, raw: &[usize]) -> String {
        let start = raw.iter().position(|&t| t == ASR_TEXT).map_or(0, |i| i + 1);
        self.vocab.text(&raw[start..])
    }
    pub fn display_text(&self, raw: &[usize], language: Option<&str>) -> String {
        if incomplete_auto_header(raw, language) {
            return String::new();
        }
        self.text(raw)
    }
    pub fn rollback(&self, raw: &mut Vec<usize>, count: usize) -> Vec<usize> {
        let mut cut = raw.len().saturating_sub(count);
        // A token may contain only part of a UTF-8 character. Never fix
        // half a syllable as the unchangeable start of the next caption.
        while cut != 0 && self.text(&raw[..cut]).contains('\u{fffd}') {
            cut -= 1;
        }
        // Keep an automatic language declaration and its separator together.
        // Otherwise a short early hint can lock in half the declaration.
        if cut > 0
            && raw
                .iter()
                .position(|&id| id == ASR_TEXT)
                .is_some_and(|end| cut <= end)
        {
            cut = 0;
        }
        raw.split_off(cut)
    }
}

// In auto mode EOS can arrive inside the generated language header, before
// ASR_TEXT. Match the entire raw sequence so actual speech after the marker
// (even the same words) is preserved. Forced prompts already carry the header.
fn incomplete_auto_header(raw: &[usize], language: Option<&str>) -> bool {
    language.is_none()
        && !raw.is_empty()
        && ["English", "Korean"].into_iter().any(|name| {
            language_tokens(Some(name))
                .is_ok_and(|header| raw.len() < header.len() && header.starts_with(raw))
        })
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Repetition {
    Stop,
    RetryWithoutText,
}

/// Only count tokens from the current update. A wrong frozen transcript
/// can force a whole phrase to loop until the decoder exhausts its budget.
pub(super) fn stop_repetition(generated: &mut Vec<usize>, start: usize) -> Option<Repetition> {
    let n = generated.len() - start;
    if n < 20 {
        return None;
    }
    for size in 1..=32.min(n / 3) {
        // Two copies of a spoken phrase are common. Require a third
        // full copy while keeping the existing short-loop limits.
        let count = if size > 10 && start == 0 {
            // A fresh decode can cover the entire recording, including
            // a deliberately repeated phrase and a different ending.
            4
        } else {
            (20 / size).max(3)
        };
        if n < count * size {
            continue;
        }
        let last = &generated[generated.len() - size..];
        if generated[start..]
            .rchunks_exact(size)
            .take(count)
            .all(|s| s == last)
        {
            if size > 10 && start > 0 {
                return Some(Repetition::RetryWithoutText);
            }
            generated.truncate(generated.len() - size * (count - 1));
            return Some(Repetition::Stop);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_auto_mode_hides_a_truncated_language_header() {
        for name in ["English", "Korean"] {
            let header = language_tokens(Some(name)).unwrap();
            for cut in 1..header.len() {
                let truncated = &header[..cut];
                assert!(incomplete_auto_header(truncated, None));
                for forced in ["English", "Korean"] {
                    assert!(!incomplete_auto_header(truncated, Some(forced)));
                }
                let spoken = [header, truncated].concat();
                assert!(!incomplete_auto_header(&spoken, None));
            }
            assert!(!incomplete_auto_header(header, None));
        }
    }

    #[test]
    fn automatic_speech_can_begin_with_language_or_a_language_name() {
        let korean = language_tokens(Some("Korean")).unwrap();
        let language = korean[0];
        let name = korean[1];
        // Use byte tokens for the suffix so this test needs no vocabulary file.
        for (mut spoken, suffix) in [
            (vec![language], " models."),
            (vec![language, name], " is ..."),
            (vec![language, name], "."),
            (vec![name], ""),
            (vec![ASR_TEXT, language, name], ""),
        ] {
            spoken.extend(suffix.bytes().map(|b| single(b) as usize));
            assert!(!incomplete_auto_header(&spoken, None));
        }
    }

    #[test]
    fn loops_are_bounded_and_do_not_consume_a_previous_turn() {
        let mut ids = vec![1, 2, 3, 4];
        ids.extend([9, 8].repeat(10));
        assert_eq!(stop_repetition(&mut ids, 4), Some(Repetition::Stop));
        assert_eq!(ids, [1, 2, 3, 4, 9, 8]);
        assert!(stop_repetition(&mut (0..25).collect(), 0).is_none());
    }

    #[test]
    fn two_spoken_phrases_can_repeat_before_a_different_ending() {
        for size in 7..=32 {
            let phrase: Vec<_> = (1..=size).collect();
            let mut ids: Vec<_> = (50..56).collect();
            ids.extend(phrase.repeat(2));
            let spoken = ids.clone();
            assert!(stop_repetition(&mut ids, 0).is_none());
            assert_eq!(ids, spoken);
            ids.push(100);
            assert!(stop_repetition(&mut ids, 0).is_none());
        }
    }

    #[test]
    fn short_loops_still_stop_at_twenty_and_longer_loops_by_the_third_copy() {
        for size in 1..=10 {
            let mut ids = vec![90, 91];
            let limit = (3 * size).max(20);
            for i in 1..=limit {
                ids.push(i % size);
                assert_eq!(
                    stop_repetition(&mut ids, 2).is_some(),
                    i == limit,
                    "size {size}, token {i}"
                );
            }
            assert_eq!(&ids[..2], [90, 91]);
            if size >= 7 {
                assert_eq!(ids.len(), 2 + size);
            }
        }
    }
    #[test]
    fn long_loops_only_request_a_retry_with_frozen_text() {
        for size in 11..=32 {
            let phrase: Vec<_> = (1..=size).collect();
            let mut ids = phrase.repeat(3);
            // One copy belongs to the previous update.
            assert!(stop_repetition(&mut ids, size).is_none());
            ids.extend(&phrase);
            assert_eq!(
                stop_repetition(&mut ids, size),
                Some(Repetition::RetryWithoutText)
            );
            // The same loop without a frozen prefix cannot retry again.
            let mut fresh = phrase.repeat(3);
            assert!(stop_repetition(&mut fresh, 0).is_none());
            fresh.push(100);
            assert!(stop_repetition(&mut fresh, 0).is_none());
            fresh.pop();
            fresh.extend(&phrase);
            assert_eq!(stop_repetition(&mut fresh, 0), Some(Repetition::Stop));
            assert_eq!(fresh, phrase);
        }
    }
    #[test]
    #[ignore = "set CUETHREAD_TEST_ASR to a local Qwen catalog directory"]
    fn reference_prompt_ids() {
        let mut t =
            Tokenizer::load(Path::new(&std::env::var_os("CUETHREAD_TEST_ASR").unwrap())).unwrap();
        assert_eq!(
            t.encode("Remote control, Battery").unwrap(),
            [24703, 2524, 11, 33612]
        );
        assert_eq!(
            t.encode("OpenRouter, OpenAI, Calendar, K-pop").unwrap(),
            [5002, 9523, 11, 5264, 15469, 11, 16841, 11, 730, 40252]
        );
        assert_eq!(
            t.encode("A & B / C++  123.4").unwrap(),
            [32, 609, 425, 608, 356, 1027, 220, 220, 16, 17, 18, 13, 19]
        );
        assert_eq!(
            t.encode(
                "Transcribe Korean in Hangul and English in English, preserving language changes."
            )
            .unwrap(),
            [
                3167, 3114, 16134, 304, 40775, 360, 323, 6364, 304, 6364, 11, 46895, 4128, 4344, 13
            ]
        );
        assert_eq!(
            t.prompt("", Some("Korean")).unwrap().1[6..],
            [11528, 16134, 151704]
        );
        let mut tokens = vec![32];
        for byte in "한".as_bytes() {
            let id = (0..END_OF_TEXT)
                .find(|&i| t.vocab.piece(i) == Some(&[*byte]))
                .unwrap();
            tokens.push(id);
        }
        assert_eq!(t.text(&tokens), "A한");
        let draft = t.rollback(&mut tokens, 1);
        assert_eq!(tokens, [32]);
        assert_eq!(t.text(&draft), "한");
        assert_eq!(t.rollback(&mut tokens, 5), [32]);
        assert!(tokens.is_empty());
        for language in ["English", "Korean"] {
            let header = language_tokens(Some(language)).unwrap();
            for length in 3..=6 {
                let mut raw = header.to_vec();
                raw.extend(std::iter::repeat_n(32, length));
                let original = raw.clone();
                let draft = t.rollback(&mut raw, 5);
                let keep = if length < 5 {
                    0
                } else {
                    header.len() + length - 5
                };
                assert_eq!(raw, original[..keep]);
                assert_eq!(draft, original[keep..]);
            }
        }
    }
}
