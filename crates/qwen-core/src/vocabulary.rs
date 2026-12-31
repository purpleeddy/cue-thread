use crate::Result;
use std::{collections::HashMap, path::Path};
pub const ASR_TEXT: usize = 151704;
pub const IM_END: usize = 151645;
pub const END_OF_TEXT: usize = 151643;

// Fixed, context-free token sequences for the catalog's chat_template.json.
// <|im_start|>system\n<|im_end|>\n<|im_start|>user\n<|audio_start|>
pub const PREFIX: &[usize] = &[151644, 8948, 198, IM_END, 198, 151644, 872, 198, 151669];
// <|audio_end|><|im_end|>\n<|im_start|>assistant\n
pub const SUFFIX: &[usize] = &[151670, IM_END, 198, 151644, 77091, 198];

pub const LANGUAGE: usize = 11528;
const ENGLISH: usize = 6364;
const KOREAN: usize = 16134;
const NONE: usize = 2240;
const LOWER_NONE: usize = 6857;
pub const BILINGUAL: [usize; 2] = [ENGLISH, KOREAN];

// Only the name after the opening "language" token is a choice. Keep
// " None", " none", empty transcripts and stop predictions intact.
pub fn other_language(token: usize) -> bool {
    !matches!(
        token,
        ENGLISH | KOREAN | NONE | LOWER_NONE | ASR_TEXT | END_OF_TEXT | IM_END
    )
}

// CPU includes the end marker, MLX stops just before it. Never hide the
// same words when spoken after ASR_TEXT or in a forced-language session.
pub fn incomplete_header(raw: &[usize]) -> bool {
    let raw = match raw {
        [prefix @ .., END_OF_TEXT | IM_END] => prefix,
        _ => raw,
    };
    matches!(
        raw,
        [LANGUAGE] | [LANGUAGE, ENGLISH | KOREAN | NONE | LOWER_NONE]
    )
}

pub fn language_tokens(language: Option<&str>) -> Result<&'static [usize]> {
    match language {
        None => Ok(&[]),
        Some("English") => Ok(&[LANGUAGE, ENGLISH, ASR_TEXT]),
        Some("Korean") => Ok(&[LANGUAGE, KOREAN, ASR_TEXT]),
        _ => Err("Unsupported forced Qwen language".into()),
    }
}

/// Qwen uses byte-level BPE. Decode the entire token sequence to bytes before
/// converting it to UTF-8 because a token can end partway through a character.
pub struct Vocabulary {
    bytes: Vec<u8>,
    // One start per token followed by the end of the last token.
    offsets: Vec<u32>,
}

impl Vocabulary {
    pub fn load(root: &Path) -> Result<Self> {
        let vocab: HashMap<String, usize> = crate::read_json(&root.join("vocab.json"), 4_000_000)?;
        if vocab.len() != END_OF_TEXT {
            return Err("Unsupported Qwen vocabulary".into());
        }
        Self::pack(vocab)
    }

    fn pack(vocab: HashMap<String, usize>) -> Result<Self> {
        // The JSON limit bounds both the number of decoded bytes and every
        // offset to 4 MB. Each vocabulary character represents exactly one byte.
        let mut offsets = vec![0u32; vocab.len() + 1];
        for (piece, &id) in &vocab {
            if id >= vocab.len() || offsets[id + 1] != 0 || piece.is_empty() {
                return Err("Invalid Qwen vocabulary entry".into());
            }
            offsets[id + 1] = piece.chars().count() as u32;
        }
        let mut total = 0;
        for end in &mut offsets[1..] {
            total += *end;
            *end = total;
        }
        let mut byte_map = [None; 324];
        let mut surrogate = 256;
        for n in 0..=255u8 {
            let id = if matches!(n, 33..=126 | 161..=172 | 174..=255) {
                n as usize
            } else {
                surrogate += 1;
                surrogate - 1
            };
            byte_map[id] = Some(n);
        }
        let mut bytes = vec![0; total as usize];
        for (piece, id) in vocab {
            let out = &mut bytes[offsets[id] as usize..offsets[id + 1] as usize];
            for (byte, ch) in out.iter_mut().zip(piece.chars()) {
                *byte = byte_map
                    .get(ch as usize)
                    .copied()
                    .flatten()
                    .ok_or("Invalid byte in Qwen vocabulary")?;
            }
        }
        Ok(Self { bytes, offsets })
    }

    pub fn piece(&self, id: usize) -> Option<&[u8]> {
        let &[start, end] = self.offsets.get(id..)?.first_chunk()?;
        Some(&self.bytes[start as usize..end as usize])
    }

    pub fn text(&self, ids: &[usize]) -> String {
        let mut bytes = Vec::with_capacity(ids.len());
        for &id in ids {
            if let Some(piece) = self.piece(id) {
                bytes.extend_from_slice(piece);
            }
        }
        String::from_utf8_lossy(&bytes).trim().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilingual_choices_match_fixed_prompts_and_preserve_silence() {
        for (name, id) in ["English", "Korean"].into_iter().zip(BILINGUAL) {
            assert_eq!(
                language_tokens(Some(name)).unwrap(),
                [LANGUAGE, id, ASR_TEXT]
            );
            assert!(!other_language(id));
        }
        for token in [2240, 6857, ASR_TEXT, END_OF_TEXT, IM_END] {
            assert!(!other_language(token));
        }
        assert!(other_language(8453)); // " Chinese"
        for token in [ENGLISH, KOREAN, NONE, LOWER_NONE] {
            assert!(incomplete_header(&[LANGUAGE, token, IM_END]));
            assert!(incomplete_header(&[LANGUAGE, token]));
            assert!(!incomplete_header(&[ASR_TEXT, LANGUAGE, token]));
        }
    }

    #[test]
    fn joins_utf8_bytes_before_decoding() {
        let vocabulary =
            Vocabulary::pack(HashMap::from([("ķľĠ".into(), 1), ("Ġí".into(), 0)])).unwrap();
        assert_eq!(vocabulary.piece(0), Some([32, 0xed].as_slice()));
        assert_eq!(vocabulary.piece(1), Some([0x95, 0x9c, 32].as_slice()));
        assert_eq!(vocabulary.text(&[0, 1]), "한");
        assert_eq!(vocabulary.text(&[0]), "�");
        for id in [2, ASR_TEXT, usize::MAX] {
            assert_eq!(vocabulary.piece(id), None);
            assert_eq!(vocabulary.text(&[0, id, 1]), "한");
        }
    }

    #[test]
    fn rejects_wrong_vocabulary_size() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("vocab.json"), br#"{"abc":0}"#).unwrap();
        assert!(Vocabulary::load(root.path()).is_err());
    }

    #[test]
    fn rejects_duplicate_or_invalid_ids_and_pieces() {
        for (piece, id) in [("B", 0), ("B", 2), ("B", usize::MAX), ("", 1), ("한", 1)] {
            let entries = HashMap::from([("A".into(), 0), (piece.into(), id)]);
            assert!(Vocabulary::pack(entries).is_err());
        }
    }
}
