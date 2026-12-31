//! Browser ABI for shared speech detection, sentence assembly and translation checks.
//! A single module instance belongs to one capture. JS copies results before reuse.
#![allow(dead_code, unused_imports)]
#[path = "models/hy/amounts.rs"]
mod amounts;
#[path = "models/hy"]
mod hy {
    use super::{amounts, quoted};
    pub(crate) mod source;
}
mod experiments;
mod repetition;
mod sentences;
mod system_noise;
#[path = "models/hy/technology.rs"]
mod technology;
mod translation;
mod models {
    include!("quoted.rs");
    pub(crate) use crate::technology::literal_product;
}
use models::quoted;
use sentences::{Finality, Piece, SentenceAssembler};
use std::cell::RefCell;
use std::sync::LazyLock;
use std::time::Duration;
thread_local! {
    static BUFFER: RefCell<[u8; 65536]> = const { RefCell::new([0;65536]) };
}
#[unsafe(no_mangle)]
pub extern "C" fn buffer() -> *mut u8 {
    BUFFER.with(|b| b.as_ptr().cast())
}

#[unsafe(no_mangle)]
pub extern "C" fn normalize(len: usize, en: bool) -> i32 {
    BUFFER.with_borrow_mut(|buf| {
        let Some(source) = buf.get(..len).and_then(|b| std::str::from_utf8(b).ok()) else {
            return 0;
        };
        let (result, direct) = translation::browser::input(source, en);
        if result.len() > buf.len() {
            return 0;
        }
        buf[..result.len()].copy_from_slice(result.as_bytes());
        let n = result.len() as i32;
        if direct { -n } else { n }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn currency_retry(len: usize) -> usize {
    BUFFER.with_borrow_mut(|buf| {
        let Some(source) = buf.get(..len).and_then(|b| std::str::from_utf8(b).ok()) else {
            return 0;
        };
        let Some(retry) = translation::browser::currency_retry(source) else {
            return 0;
        };
        let mut cursor = std::io::Cursor::new(&mut buf[..]);
        if serde_json::to_writer(&mut cursor, &retry).is_err() {
            return 0;
        }
        cursor.position() as usize
    })
}

include!("speech_gate.rs");

#[unsafe(no_mangle)]
pub extern "C" fn max_utterance_ms() -> u32 {
    MAX_UTTERANCE_MS as u32
}

#[derive(Default)]
struct TabInput {
    gate: SpeechGate,
    evidence: system_noise::Evidence,
    pcm: Vec<i16>,
    audible: bool,
    draft: SpeechDraft,
    draft_id: u32,
    withheld: bool,
    english: bool,
    trailing_ms: i64,
}

thread_local! {
    static INPUT: RefCell<TabInput> = RefCell::new(TabInput::default());
}

// The returned pointer is valid until the next frame. Copy only for a decode.
#[unsafe(no_mangle)]
pub extern "C" fn samples() -> *const i16 {
    INPUT.with_borrow(|input| input.pcm.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn trailing_silence() -> u32 {
    INPUT.with_borrow(|input| input.trailing_ms as u32)
}

// Whisper punctuates unfinished prefixes too. A completed Korean ending
// can close a longer tab utterance only if it reaches the current pause.
fn tab_sentence_end(gate: &SpeechGate, draft: &SpeechDraft, now: i64) -> bool {
    if now - gate.start_ms < 4_000 {
        return false;
    }
    let mut gap = gate.soft_gap_ms.max(gate.quiet_ms);
    if gate.formal_gap_ms >= 400 {
        gap = gap.max(gate.formal_gap_ms);
    }
    // Allow two audio frames for a trailing consonant or breath.
    if gap < 320 || draft.preview_through_ms + 2 * FRAME_MS < now - gap {
        return false;
    }
    let text = &draft.hypothesis;
    let body = text.trim_end_matches(['.', '!', '?']);
    body.len() < text.len() && !quoted(text) && sentences::korean_ending(body)
}

#[unsafe(no_mangle)]
pub extern "C" fn frame(at_ms: u32, len: usize, flush: bool, id: u32) -> i32 {
    INPUT.with_borrow_mut(|input| {
        let TabInput {
            gate,
            evidence,
            pcm,
            audible,
            draft,
            draft_id,
            withheld,
            english,
            trailing_ms,
        } = input;
        if !gate.open {
            pcm.clear();
            *evidence = system_noise::Evidence::default();
            *audible = false;
        }
        let mut end = flush;
        if len > 0 && len <= FRAME_MS as usize * SAMPLES_PER_MS {
            let mut samples = [0i16; FRAME_MS as usize * SAMPLES_PER_MS];
            BUFFER.with_borrow(|b| {
                for (sample, pair) in samples.iter_mut().zip(b[..2 * len].chunks_exact(2)) {
                    *sample = i16::from_le_bytes([pair[0], pair[1]]);
                }
            });
            end |= gate.push(at_ms.into(), &samples[..len]) == Frame::End;
        }
        if !gate.open {
            return 0;
        }
        // A draft may arrive between audio frames. Recheck the current
        // pause without advancing the clock or adding silence to the PCM.
        let now = i64::from(at_ms) + (len / SAMPLES_PER_MS) as i64;
        if !end && *draft_id == id && !*withheld {
            end = draft.ends_turn(gate, now, *english, false)
                || *english && tab_sentence_end(gate, draft, now);
        }
        pcm.append(&mut gate.pending);
        if !*audible {
            let width = UPDATE_MS as usize * SAMPLES_PER_MS;
            let offset = pcm.len().saturating_sub(len);
            if offset / width < pcm.len() / width {
                let through = pcm.len() / width * width;
                *audible = evidence.allows(&pcm[through - width..through]);
            }
            let remainder = pcm.len() % width;
            if end && !*audible && remainder > 0 {
                *audible = evidence.allows(&pcm[pcm.len() - remainder..]);
            }
        }
        *trailing_ms = gate.clean_gap_ms;
        if end {
            gate.reset();
        }
        if !*audible {
            0
        } else if end {
            -(pcm.len() as i32)
        } else {
            pcm.len() as i32
        }
    })
}

thread_local! {
    static SENTENCES: RefCell<SentenceAssembler> = RefCell::new(SentenceAssembler::default());
}

// Reuse a previously heard phrase only when the same turn supports it.
// Korean 이/일 can become the digits 2/1 inside a word in a longer decode.
fn restore_prefix(previous: &str, text: &mut String) {
    if previous.is_empty()
        || (!text.starts_with('2') && !text.contains(" 회 이는 "))
        || quoted(text)
        || quoted(previous)
    {
        return;
    }
    if previous.starts_with("이 ") && text.starts_with('2') {
        static OBJECT: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r"^2(파일|파 ?1|문서|폴더|버튼|링크|항목|계정|설정|기능|프로젝트)([은는이가을를]) ([가-힣]{2})",
            )
            .unwrap()
        });
        if let Some(c) = OBJECT.captures(text) {
            let name = if c[1].ends_with('1') { "파일" } else { &c[1] };
            let phrase = format!("이 {name}{} {}", &c[2], &c[3]);
            if previous.starts_with(&phrase) {
                text.replace_range(..c[0].len(), &phrase);
            }
        }
    }
    if let Some((start, rest)) = text.split_once(" 회 이는 ")
        && matches!(
            start.split_whitespace().next_back(),
            Some("다음" | "지난" | "이번" | "오늘" | "내일")
        )
        && previous.starts_with(&format!("{start} 회의는 "))
        && rest.contains("요일")
    {
        *text = format!("{start} 회의는 {rest}");
    }
}

// Whisper may end each prefix with punctuation, even mid-number. Keep the
// topic visible until the number survives another decode or the turn ends.
fn preview_topic<'a>(previous: &str, text: &'a str) -> Option<&'a str> {
    if quoted(text) {
        return None;
    }
    if let Some(topic) = sentences::pending_korean_predicate(text)
        .or_else(|| translation::amount::pending_scale_direction(text))
    {
        return Some(topic);
    }
    fn bare(word: &str) -> &str {
        word.trim_end_matches(['.', ',', '!', '?'])
    }
    let mut prior = previous.split_whitespace();
    let mut matched = true;
    let mut rest = text;
    let mut start = None;
    for word in text.split_whitespace() {
        rest = rest.trim_start();
        matched &= prior.next().is_some_and(|old| bare(old) == bare(word));
        let number = word.bytes().any(|c| c.is_ascii_digit())
            || word.is_ascii() && translation::cardinal(&bare(word).to_ascii_lowercase());
        if number {
            let offset = *start.get_or_insert(text.len() - rest.len());
            if !matched && (word.len() == rest.len() || word.bytes().any(|c| c.is_ascii_digit())) {
                let topic = text[..offset].trim_end();
                // Keep both sides of a changing range together. Chrome can
                // turn a trailing "from" into a spurious object or command.
                let prefix = topic.rsplit_once(' ').map_or(topic, |(head, tail)| {
                    if tail.eq_ignore_ascii_case("a") || tail.eq_ignore_ascii_case("an") {
                        head
                    } else {
                        topic
                    }
                });
                if let Some((head, tail)) = prefix.rsplit_once(' ')
                    && matches!(tail.to_ascii_lowercase().as_str(), "from" | "to" | "by")
                {
                    return Some(head);
                }
                return Some(topic);
            }
        } else if word.ends_with(['.', '?', '!']) {
            start = None;
        }
        rest = &rest[word.len()..];
    }
    None
}

// The assembler can shorten "300 and" to "300". Match the withheld
// suffix against either form without shortening an earlier joined clause.
fn visible_topic<'a>(assembled: &'a str, tail: &str) -> Option<&'a str> {
    let remove = |suffix: &str| {
        assembled
            .strip_suffix(suffix)
            .filter(|head| head.is_empty() || head.ends_with(' '))
    };
    remove(tail).or_else(|| remove(sentences::opening_preview(tail)?))
}

// Whisper returns a complete window. The shared decoder guard can detect
// a loop mid-phrase, so walk back to its first copy before keeping it.
fn trim_loop(text: &mut String, previous: &str) {
    let mut words = Vec::new();
    for word in text.split_whitespace() {
        words.push(word);
        let Some((size, copies)) = repetition::repeated_suffix(&words, 0) else {
            continue;
        };
        let mut start = words.len() - size * copies;
        while start > 0 && words[start - 1] == words[start - 1 + size] {
            start -= 1;
        }
        let mut end = start + size;
        // A short unpunctuated loop can wrap around the last valid word.
        // Only use the earlier draft to locate a matching cut, never for text.
        let prior: Vec<_> = previous.split_whitespace().collect();
        if start >= 4
            && (start + 1..end).contains(&prior.len())
            && !words[start..end]
                .iter()
                .any(|w| w.ends_with(['.', '?', '!']))
            && prior.last() == words.get(prior.len() - 1)
            && prior[..start]
                .iter()
                .zip(&words)
                .filter(|(a, b)| a == b)
                .count()
                * 3
                >= start * 2
        {
            end = prior.len();
        }
        *text = words[..end].join(" ");
        break;
    }
}

// One assembler per tab. All timestamps are relative to the input sample clock.
#[unsafe(no_mangle)]
pub extern "C" fn assemble(
    len: usize,
    id: u32,
    start: u32,
    end: u32,
    en: bool,
    mode: u32,
) -> usize {
    BUFFER.with_borrow_mut(|b| {
        SENTENCES.with_borrow_mut(|a| {
            let Some(text) = b.get(..len).and_then(|buf| std::str::from_utf8(buf).ok()) else {
                return 0;
            };
            let mut text = if translation::foreign_script(text) {
                String::new()
            } else {
                text.to_owned()
            };
            let mut withheld = None;
            if mode < 2 && !text.is_empty() {
                INPUT.with_borrow_mut(|input| {
                    if input.draft_id != id {
                        input.draft_id = id;
                        input.draft = SpeechDraft::default();
                    }
                    input.english = en;
                    trim_loop(&mut text, &input.draft.hypothesis);
                    restore_prefix(&input.draft.hypothesis, &mut text);
                    if mode == 0
                        && let Some(topic) = preview_topic(&input.draft.hypothesis, &text)
                    {
                        let tail = &text[topic.len()..];
                        withheld = Some(tail.split_whitespace().collect::<Vec<_>>().join(" "));
                    }
                    // A provisional period after a changing value must not
                    // turn a brief hesitation into a sentence boundary.
                    input.withheld = withheld.is_some();
                    input
                        .draft
                        .observe(std::mem::take(&mut text), end.into(), mode == 1, en, true);
                    text.clone_from(&input.draft.hypothesis);
                });
            }
            a.english_target = en;
            let now = Duration::from_millis(end.into());
            let mut removed = None;
            let mut invalidated = None;
            let piece = |text| Piece {
                id: id.into(),
                start_ms: start.into(),
                end_ms: end.into(),
                finality: Finality::from_asr(mode == 1),
                text,
            };
            let mut parts = match mode {
                1 if text.is_empty() => a
                    .withdraw(id.into())
                    .and_then(|withdrawal| {
                        if withdrawal.replacement.is_none() {
                            removed = Some(withdrawal.id);
                        }
                        withdrawal.replacement
                    })
                    .into_iter()
                    .collect(),
                2 => a.flush_due(now).into_iter().collect(),
                3 => a.flush().into_iter().collect(),
                _ => a.push(piece(text), now),
            };
            if mode < 2
                && let Some(obsolete) = a.invalidated_preview()
            {
                // A revised predicate can invalidate the raw draft while the
                // visible topic remains valid. Never replace a joined prefix.
                if obsolete == u64::from(id) && withheld.is_some() {
                    parts.push(piece(
                        INPUT.with_borrow(|input| input.draft.hypothesis.clone()),
                    ));
                } else {
                    invalidated = Some(obsolete);
                }
            }
            let mut rows: Vec<_> = parts
                .into_iter()
                .filter_map(|mut p| {
                    // The assembler always sees the complete hypothesis. Only
                    // shorten the visible draft, never a join or a final.
                    if !p.finality.is_final()
                        && p.end_ms == i64::from(end)
                        && let Some(tail) = &withheld
                        && let Some(topic) = visible_topic(&p.text, tail)
                    {
                        if topic.trim().is_empty() {
                            invalidated = Some(p.id);
                            return None;
                        }
                        p.text = format!("{}…", topic.trim_end());
                    }
                    Some(serde_json::json!({
                        "id":p.id.to_string(),"start_ms":p.start_ms,"end_ms":p.end_ms,
                        "source_text":p.text,"final":p.finality.is_final()
                    }))
                })
                .collect();
            if let Some(id) = removed {
                rows.push(serde_json::json!({"type":"remove","id":id.to_string()}));
            } else if let Some(id) = invalidated {
                rows.push(serde_json::json!({"type":"invalidate","id":id.to_string()}));
            }
            let mut cursor = std::io::Cursor::new(&mut b[..]);
            if serde_json::to_writer(&mut cursor, &rows).is_err() {
                return 0;
            }
            cursor.position() as usize
        })
    })
}

fn caption_pair(buf: &[u8], first: usize, total: usize) -> Option<(&str, &str)> {
    std::str::from_utf8(buf.get(..total)?)
        .ok()?
        .split_at_checked(first)
}

#[unsafe(no_mangle)]
pub extern "C" fn measurements_changed(previous_len: usize, total: usize) -> bool {
    BUFFER.with_borrow(|b| {
        caption_pair(b, previous_len, total)
            .is_none_or(|(previous, current)| translation::measurements_changed(previous, current))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn check_translation(source_len: usize, total: usize, en: bool) -> i32 {
    // Zero accepts the existing JS string without a second UTF-8 copy.
    BUFFER.with_borrow_mut(|b| {
        let Some((source, target)) = caption_pair(b, source_len, total) else {
            return -1;
        };
        let diagnostics = translation::TranslationDiagnostics {
            english_target: en,
            ..Default::default()
        };
        let aligned = translation::align_output(source, target, en);
        let target = aligned.as_deref().unwrap_or(target);
        if !translation::browser::valid_script(source, target, en)
            || diagnostics.review(source, target).is_some()
        {
            return -1;
        }
        let revised = if en {
            None
        } else {
            translation::browser::revise_korean(source, target)
        };
        if let Some(text) = revised.or(aligned) {
            let Some(out) = b.get_mut(..text.len()) else {
                return -1;
            };
            out.copy_from_slice(text.as_bytes());
            return text.len() as i32;
        }
        0
    })
}
