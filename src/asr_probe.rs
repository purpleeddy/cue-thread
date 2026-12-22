//! Offline diagnostics only. A second pass is never queued on a live capture lane.
use crate::{
    captions::important_words,
    live::{self, AsrEvent, InputSource},
    models::Models,
};
use serde::Deserialize;
use std::{
    cell::RefCell,
    io::{self, BufRead},
    time::Instant,
};

#[derive(Deserialize)]
struct Clip {
    id: String,
    pcm: std::path::PathBuf,
    #[serde(default)]
    mic: bool,
    #[serde(default)]
    terms: Vec<String>,
}

#[derive(Default)]
struct Risk {
    previous: Vec<String>,
    previous_flags: Vec<String>,
    edits: std::collections::HashMap<usize, usize>,
    changed: bool,
}
impl Risk {
    fn observe(&mut self, text: &str) {
        let flags = important_words(text);
        // A new trailing number isn't a revision of an earlier one.
        self.changed |= !flags.starts_with(&self.previous_flags);
        self.previous_flags = flags;
        let words: Vec<_> = text
            .split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| c.is_ascii_punctuation())
                    .to_ascii_lowercase()
            })
            .collect();
        for (i, (old, new)) in self.previous.iter().zip(&words).enumerate() {
            if old != new {
                *self.edits.entry(i).or_default() += 1;
            }
        }
        self.previous = words;
    }
    fn score(&self, pcm: &[i16], terms: &[String]) -> u8 {
        let peak = pcm
            .iter()
            .map(|v| v.unsigned_abs())
            .max()
            .unwrap_or_default();
        let near_term = terms.iter().any(|term| {
            let term = term.to_ascii_lowercase();
            term.len() >= 5
                && self.previous.iter().any(|word| {
                    word.len() >= 4
                        && term != *word
                        && word.is_ascii()
                        && term.is_ascii()
                        && crate::asr_probe::one_edit(word, &term)
                })
        });
        3 * u8::from(self.changed)
            + 2 * u8::from(self.edits.values().any(|&n| n >= 2))
            + 2 * u8::from(pcm.len() >= 12 * 16000)
            + u8::from(!(512..32760).contains(&peak))
            + u8::from(near_term)
    }
}

fn one_edit(a: &str, b: &str) -> bool {
    let (a, b) = if a.len() > b.len() { (b, a) } else { (a, b) };
    if b.len() - a.len() > 1 {
        return false;
    }
    let n = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    if n == a.len() {
        return b.len() > n;
    }
    a[n + usize::from(a.len() == b.len())..] == b[n + 1..]
}

// Preserve these markers in the raw transcript and count them before a
// scorer normalizes away punctuation and other non-alphanumeric symbols.
fn mark_replacements(item: &mut serde_json::Value, text: &str, field: &str) {
    let count = text.matches(char::REPLACEMENT_CHARACTER).count();
    if count != 0 {
        item[field] = serde_json::json!(count);
    }
}

pub fn run(mut args: Vec<String>) -> Result<(), String> {
    use crate::recognition::RecognitionMode;
    let english = crate::eval_replay::target_arg(&mut args)?;
    let recognition = RecognitionMode::for_evaluation(&mut args, english)?;
    let checkpoint = match args.as_slice() {
        [] => None,
        [flag, path] if flag == "--qwen-model" => Some(std::path::Path::new(path)),
        _ => return Err("Usage: CueThread --probe-asr [--target en|ko] [--recognition auto|en|ko] [--qwen-model <absolute directory>]".into()),
    };
    let mut models = Models::new().with_asr_evaluation_model(checkpoint)?;
    models.set_english_captions(english);
    models.set_bilingual_recognition(recognition == RecognitionMode::Auto);
    models.set_korean_recognition(recognition == RecognitionMode::Ko);
    if checkpoint.is_none() && !models.capabilities().1 {
        return Err("Install a speech recognition model before running the probe.".into());
    }
    for line in io::stdin().lock().lines() {
        let clip: Clip =
            serde_json::from_str(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let vocab = crate::recognition::Vocabulary {
            enabled: !clip.terms.is_empty(),
            terms: clip
                .terms
                .iter()
                .map(|t| (t.clone(), String::new()))
                .collect(),
        };
        vocab.validate()?;
        models.set_user_terms(&vocab.terms);
        models.set_asr_glossary(vocab.enabled);
        let meta = std::fs::metadata(&clip.pcm).map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() > 19_200_000 {
            return Err("Provide a PCM file of up to 10 minutes.".into());
        }
        let raw = std::fs::read(&clip.pcm).map_err(|e| e.to_string())?;
        if raw.len() % 2 != 0 || raw.is_empty() || raw.len() > 19_200_000 {
            return Err(
                "Provide a nonempty 16 kHz mono S16LE PCM file of up to 10 minutes.".into(),
            );
        }
        let mut pcm: Vec<_> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| i16::from_le_bytes([p[0], p[1]]))
            .collect();
        pcm.resize(pcm.len() + 16000, 0);
        let lane = if clip.mic {
            InputSource::Microphone
        } else {
            InputSource::System
        };
        let events = RefCell::new(Vec::new());
        let start = Instant::now();
        live::replay_input(&pcm, &mut models, lane, |e| {
            if matches!(e, AsrEvent::Transcript { .. } | AsrEvent::Withdraw { .. }) {
                events.borrow_mut().push(e);
            }
            true
        })?;
        let elapsed = start.elapsed().as_millis();
        let mut results = Vec::new();
        let mut risk = Risk::default();
        for event in events.into_inner() {
            let AsrEvent::Transcript {
                start_ms: a,
                end_ms: b,
                text,
                is_final,
                ..
            } = event
            else {
                // This probe replays a single lane. A withdrawn draft must
                // not increase the risk score of the following utterance.
                risk = Risk::default();
                continue;
            };
            risk.observe(&text);
            if !is_final {
                continue;
            }
            let signal = &pcm[a.max(0) as usize * 16..(b.max(0) as usize * 16).min(pcm.len())];
            let score = risk.score(signal, &clip.terms);
            let mut item = serde_json::json!({"start_ms":a,"end_ms":b,"text":text,"risk":score});
            mark_replacements(&mut item, &text, "replacement_chars");
            if score >= 2 && !signal.is_empty() && signal.len() <= 6 * 16000 {
                let t = Instant::now();
                let check = models.recognize(signal)?;
                item["verify_ms"] = serde_json::json!(t.elapsed().as_millis());
                mark_replacements(&mut item, &check, "candidate_replacement_chars");
                item["candidate"] = serde_json::json!(check);
            }
            results.push(item);
            risk = Risk::default();
        }
        println!(
            "{}",
            serde_json::json!({"id":clip.id,"elapsed_ms":elapsed,"results":results})
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_and_verification_replacement_counts_are_independent() {
        let mut item = serde_json::json!({});
        mark_replacements(&mut item, "good", "replacement_chars");
        assert_eq!(item, serde_json::json!({}));
        mark_replacements(&mut item, "앞�뒤", "replacement_chars");
        mark_replacements(&mut item, "a�b�c", "candidate_replacement_chars");
        assert_eq!(
            item,
            serde_json::json!({
                "replacement_chars": 1, "candidate_replacement_chars": 2
            })
        );
    }

    #[test]
    fn edits_and_numbers_are_separate() {
        let mut r = Risk::default();
        r.observe("We have fifteen");
        r.observe("We have fifteen units");
        assert_eq!(r.score(&[900], &[]), 0);
        r.observe("We have fifty units");
        assert_eq!(r.score(&[900], &[]), 3);
        r.observe("We have five units");
        assert_eq!(r.score(&[900], &[]), 5);
        assert!(one_edit("alpha", "alpa"));
        assert!(!one_edit("other", "apple"));
    }
}
