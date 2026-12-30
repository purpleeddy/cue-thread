//! A different alignment can break a Whisper loop. Retry once with silence
//! *before* the recording, preserving every sample and the full encoder.
use super::{MAX_SAMPLES, Preview, Result, hangul};
use crate::{recognizer::RATE, repetition::repeated_suffix};

fn excessive(text: &str, samples: usize) -> bool {
    let limit = samples * 64 / RATE;
    text.len() > limit && text.chars().count() > limit
}

fn period(text: &str) -> Option<usize> {
    repeated_suffix(text.trim_end_matches(['.', '!', '?']).as_bytes(), 0).map(|(n, _)| n)
}

fn runaway_period(text: &str, samples: usize) -> Option<usize> {
    excessive(text, samples).then(|| period(text)).flatten()
}

// Defer runaway drafts, including cut-off numbers. Only retry the stricter
// patterns below, and only when finalizing the full recording.
pub(super) fn looping_preview(text: &str, samples: usize) -> bool {
    runaway_period(text, samples).is_some()
        || runaway_korean_tail(text, samples)
        || korean_loop(text, samples).is_some()
}

fn cycle_threshold(samples: usize) -> usize {
    128.max(samples * 20 / RATE)
}

// A valid opening can precede a loop that ends mid-word. Hold the draft
// without authorizing a retry that could replace the opening.
fn runaway_korean_tail(text: &str, samples: usize) -> bool {
    let threshold = cycle_threshold(samples);
    if text.len() < 3 * threshold
        || !text.chars().all(|c| hangul(c) || c == ' ')
        || text.chars().filter(|&c| hangul(c)).count() < threshold
    {
        return false;
    }
    let repeats = |words: &[&str], next: &str| {
        (2..=24.min(words.len() / 16)).any(|n| {
            let tail = &words[words.len() - 16 * n..];
            tail[0].starts_with(next) && tail[n..] == tail[..15 * n]
        })
    };
    let words: Vec<_> = text.split_ascii_whitespace().collect();
    repeats(&words, "")
        || words
            .split_last()
            .is_some_and(|(last, rest)| repeats(rest, last))
}

enum Pattern<'a> {
    Opening(&'a str),
    KoreanPrefix(&'a str),
    KoreanCycle,
}

pub(super) fn retry(
    text: &str,
    audio: &[f32],
    decode: impl FnOnce(&[f32]) -> Result<Preview>,
) -> Option<String> {
    let samples = audio.len();
    let pattern = repeated_sentence(text, samples)
        .map(Pattern::Opening)
        .or_else(|| korean_loop(text, samples))?;
    let padding_ms = match pattern {
        Pattern::Opening(_) => 160,
        Pattern::KoreanPrefix(_) => 240,
        Pattern::KoreanCycle => 320,
    };
    let padding = padding_ms * RATE / 1000;
    if samples + padding > MAX_SAMPLES {
        return None;
    }
    let mut padded = Vec::with_capacity(samples + padding);
    padded.resize(padding, 0.);
    padded.extend_from_slice(audio);
    let Preview::Full(candidate) = decode(&padded).ok()? else {
        return None;
    };
    let accepted = match pattern {
        Pattern::KoreanPrefix(prefix) => candidate.trim_end_matches(['.', '!', '?']) == prefix,
        _ if invalid_retry(&candidate, samples) => false,
        Pattern::KoreanCycle => varied_korean(candidate.chars(), 8..=samples * 12 / RATE),
        Pattern::Opening(expected) => continuation(expected, &candidate),
    };
    accepted.then_some(candidate)
}

fn invalid_retry(text: &str, samples: usize) -> bool {
    if text.contains(char::REPLACEMENT_CHARACTER)
        || excessive(text, samples)
        || period(text).is_some()
    {
        return true;
    }
    // A different ending can hide another loop. Scan only retry candidates
    // and compare characters so a Korean phrase fits the same period limit.
    let mut letters = Vec::new();
    text.chars().filter(|c| c.is_alphanumeric()).any(|c| {
        letters.push(c.to_ascii_lowercase());
        repeated_suffix(&letters, 0).is_some()
    })
}

fn continuation(expected: &str, candidate: &str) -> bool {
    let Some(rest) = candidate.strip_prefix(expected) else {
        return false;
    };
    rest.starts_with([' ', ',', '.', '!', '?'])
        && rest.split(|c: char| !c.is_alphabetic()).any(|word| {
            !word.is_empty()
                && !expected
                    .split_whitespace()
                    .any(|w| w.eq_ignore_ascii_case(word))
        })
}

// The token budget may cut off partway through the final copy. Require
// the entire output to follow the same period, with no unique words lost.
fn repeated_phrase(text: &str, width: usize, copies: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    if bytes.len() < copies * width || bytes[width..] != bytes[..bytes.len() - width] {
        return None;
    }
    let unit = text.get(..width)?.strip_suffix(' ')?;
    unit.contains(' ').then_some(unit)
}

fn repeated_sentence(text: &str, samples: usize) -> Option<&str> {
    let period = runaway_period(text, samples)?;
    let raw = text.trim_end_matches(['.', '!', '?']);
    let opening = repeated_phrase(raw, period, 6)?.strip_suffix(['.', '!', '?'])?;
    opening
        .bytes()
        .all(|b| b.is_ascii_alphabetic() || b == b' ')
        .then_some(opening)
}

fn varied_korean(
    chars: impl Iterator<Item = char> + Clone,
    length: std::ops::RangeInclusive<usize>,
) -> bool {
    let syllables = chars.filter(|&c| hangul(c));
    length.contains(&syllables.clone().count())
        && syllables.collect::<std::collections::HashSet<_>>().len() >= 8
}

fn korean_loop(text: &str, samples: usize) -> Option<Pattern<'_>> {
    let limit = samples * 12 / RATE;
    if text.len() <= 3 * limit {
        return None;
    }
    let syllables = text.chars().filter(|&c| hangul(c)).count();
    if syllables <= limit || !text.chars().all(|c| hangul(c) || matches!(c, ' ' | ',')) {
        return None;
    }
    // A short phrase can fill the entire token budget. Require an exact
    // cycle from the first byte, with no digits or unique ending to lose.
    if syllables >= cycle_threshold(samples)
        && let Some(n) = period(text)
        && repeated_phrase(text, n, 16).is_some_and(|unit| !unit.contains(','))
    {
        return Some(Pattern::KoreanCycle);
    }

    // A longer phrase can repeat three times and then recombine only
    // those words. Preserve the entire prefix through the first copy.
    let words: Vec<_> = text.split(' ').collect();
    for start in 0..words.len() {
        let remaining = &words[start..];
        for n in 4..=24.min(remaining.len().saturating_sub(3) / 3) {
            let phrase = &remaining[..n];
            if phrase != &remaining[n..2 * n] || phrase != &remaining[2 * n..3 * n] {
                continue;
            }
            let tail = &remaining[3 * n..];
            let (&last, rest) = tail.split_last()?;
            // A fourth copy cut off in the middle of a word is still
            // regular. Require a change in word order before retrying.
            let partial_copy = phrase.starts_with(rest)
                && phrase.get(rest.len()).is_some_and(|w| w.starts_with(last));
            if tail.starts_with(phrase)
                || partial_copy
                || !rest.iter().all(|w| phrase.contains(w))
                || !phrase.iter().any(|w| w.starts_with(last))
            {
                continue;
            }
            if varied_korean(phrase.iter().flat_map(|w| w.chars()), 16..=64) {
                let end = words[..start + n]
                    .iter()
                    .map(|w| w.len() + 1)
                    .sum::<usize>()
                    - 1;
                return Some(Pattern::KoreanPrefix(&text[..end]));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recognizer::DECODE_ERROR;

    #[test]
    fn a_cut_off_sentence_loop_gets_one_full_retry_without_trimming_audio() {
        let audio = vec![0.25; 9_680 * RATE / 1_000];
        let candidate = "Thank you, Mayor. This is a special use permit.";
        for ending in ["Thank", "Thank.", "Thank you."] {
            let draft = format!("{}{ending}", "Thank you. ".repeat(73));
            assert!(looping_preview(&draft, audio.len()));
            let recovered = retry(&draft, &audio, |pcm| {
                let (pad, original) = pcm.split_at(160 * RATE / 1000);
                assert!(pad.iter().all(|&s| s == 0.));
                assert_eq!(original, audio);
                Ok(Preview::Full(candidate.into()))
            });
            assert_eq!(recovered.as_deref(), Some(candidate));
        }
    }

    #[test]
    fn a_failed_retry_keeps_the_original_result() {
        let audio = vec![0.; 9 * RATE];
        let draft = format!("{}Thank", "Thank you. ".repeat(73));
        for candidate in [
            "",
            "Thank you.",
            "Thank you. Thank you.",
            "Thank yourself for this.",
            "Thanks, Mayor.",
            "Thank you, Ma�or.",
            &draft,
        ] {
            assert!(retry(&draft, &audio, |_| Ok(Preview::Full(candidate.into()))).is_none());
        }
        assert!(retry(&draft, &audio, |_| Err(DECODE_ERROR)).is_none());
        assert!(retry(&draft, &audio, |_| Ok(Preview::Pending)).is_none());
    }

    #[test]
    fn normal_refrains_new_words_and_numbers_do_not_retry() {
        let audio = vec![0.; RATE];
        for text in [
            "Thank you. Thank you.",
            "Thank you. Thank you. Thank you.",
            &"Please stay on the line. ".repeat(4),
            &format!("Meeting adjourned. {}Thank", "Thank you. ".repeat(73)),
            &format!("{}Thank you, Mayor.", "Thank you. ".repeat(73)),
            &format!("Revenue rose to 2,406{}.", ",000".repeat(105)),
            &"Call 911. ".repeat(73),
        ] {
            assert!(retry(text, &audio, |_| panic!("{text}")).is_none());
        }
        let long = format!("{}Thank", "Thank you. ".repeat(210));
        assert!(retry(&long, &vec![0.; MAX_SAMPLES], |_| panic!()).is_none());
    }

    #[test]
    fn a_dense_korean_cycle_can_hide_the_entire_sentence() {
        let audio = vec![0.25; 12 * RATE];
        let cycle = format!("{}이", "이 부분은 ".repeat(73));
        let speech = "그런 것들이 음성 인식의 경우에도 1,990년대까지는 성능이 항상";
        assert!(looping_preview(&cycle, audio.len()));
        let recovered = retry(&cycle, &audio, |pcm| {
            let (pad, original) = pcm.split_at(320 * RATE / 1_000);
            assert!(pad.iter().all(|&s| s == 0.));
            assert_eq!(original, audio);
            Ok(Preview::Full(speech.into()))
        });
        assert_eq!(recovered.as_deref(), Some(speech));
        for invalid in [
            "",
            "이 부분은",
            "a different language",
            &cycle,
            &format!("{speech}�"),
            &format!("{speech} {}", "그런 것들이 ".repeat(16)),
            &format!("{}끝", "가나다라마바사아 ".repeat(16)),
            &format!("앞부분 {}뒷부분", "새로운 문장이 나와요. ".repeat(10)),
        ] {
            assert!(retry(&cycle, &audio, |_| Ok(Preview::Full(invalid.into()))).is_none());
        }
        assert!(retry(&cycle, &audio, |_| Err(DECODE_ERROR)).is_none());
        assert!(!looping_preview(&cycle, 25 * RATE));
        for ordinary in [
            "이 부분은 ".repeat(7),
            format!("시작합니다 {cycle}"),
            format!("{cycle} 문장이 끝났습니다"),
            "항목 25 ".repeat(96),
            "말".repeat(360),
        ] {
            assert!(retry(ordinary.trim(), &audio, |_| panic!("{ordinary}")).is_none());
        }
    }

    #[test]
    fn a_runaway_korean_suffix_waits_for_new_audio_without_retrying_the_prefix() {
        let phrase = "체감할 수 있는 과제에 좀 ";
        for (draft, seconds) in [
            (
                format!("그리고 {}지금 이 분", "지금 이 분이 ".repeat(54)),
                8,
            ),
            (
                format!("국민들이 체감할 수 있고 기업들이 {}체", phrase.repeat(23)),
                10,
            ),
            (format!("여기에서 {}", phrase.repeat(16).trim_end()), 6),
        ] {
            let audio = vec![0.; seconds * RATE];
            assert!(looping_preview(&draft, audio.len()), "{seconds}s");
            assert!(retry(&draft, &audio, |_| panic!()).is_none());
            assert!(!looping_preview(&draft, 25 * RATE));
        }
        let tail = phrase.repeat(16);
        // A different next word may fit the separate recombination check.
        assert!(!runaway_korean_tail(
            &format!("여기에서 {tail}수"),
            6 * RATE
        ));
        for draft in [
            format!("여기에서 {}체", phrase.repeat(15)),
            format!("여기에서 {tail}마지막 발언입니다"),
            format!("열두 번, {tail}체"),
            format!("열두 번 {tail}12"),
            format!("AI 관련 {tail}체"),
        ] {
            assert!(!looping_preview(&draft, 6 * RATE), "{draft}");
        }
    }

    #[test]
    fn broken_korean_cycles_must_confirm_the_entire_original_prefix() {
        let audio = vec![0.2; 5 * RATE];
        let phrase = "도서관의 새로운 운영 시간과 열람실 위치를 안내합니다";
        let expected = format!("지금부터 {phrase}");
        let repeated = format!("{expected} {phrase} {phrase}");
        let broken = format!("{repeated} 열람실 위치를 열람실 위치를 안");
        assert!(looping_preview(&broken, audio.len()));
        assert_eq!(
            retry(&broken, &audio, |pcm| {
                assert_eq!(&pcm[240 * RATE / 1000..], audio);
                Ok(Preview::Full(expected.clone()))
            }),
            Some(expected.clone())
        );
        for changed in [phrase, &format!("{expected} 다음"), &broken] {
            assert!(retry(&broken, &audio, |_| Ok(Preview::Full(changed.into()))).is_none());
        }
        for normal in [
            repeated.clone(),
            format!("{repeated} {phrase}"),
            format!("{repeated} 도서관의 새로운 운영 시간과 열람실 위"),
            format!("{broken} 다음 회의는 금요일입니다"),
            format!("{broken} 30"),
        ] {
            assert!(retry(&normal, &audio, |_| panic!("{normal}")).is_none());
        }
        assert!(!looping_preview(&broken, 20 * RATE));
    }
}
