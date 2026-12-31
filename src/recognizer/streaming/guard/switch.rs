//! Locate a possible missing English phrase using both the audio and the
//! Korean drafts. Only independent reads of that audio can supply the words.
use super::{Model, RATE, hangul};
use crate::recognizer::streaming::FIRST;
use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

pub(super) const MAX_SAMPLES: usize = 6 * RATE;
const FRAME: usize = RATE / 50; // 20 ms
const MAX_FRAMES: usize = MAX_SAMPLES / FRAME;
static ENGLISH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z]{1,18}(?:['’][A-Za-z]{1,3})?(?: [A-Za-z]{1,18}(?:['’][A-Za-z]{1,3})?){1,5}[.?!]?$").unwrap()
});

static CLAUSE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:되면|하면|으면|이면|려면|면서|기 ?전에|[가-힣] (?:후에|때))$").unwrap()
});
// Formatting alone can also join a topic or a longer inflected verb.
// A bare 면 is ambiguous, e.g. the noun 화면 may end a sentence.
static LINKED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:에는|[가-힣](?:나면|가면|오면|리면|지면|내면))$").unwrap());
// A genuine English instruction can contain words like “language” or
// “changes”. Reject decoder metadata, not individual vocabulary.
static METADATA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:language (?:english|korean)|transcribe (?:in )?(?:english|korean|hangul))\b",
    )
    .unwrap()
});

pub(super) fn korean(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|&c| hangul(c))
}

// Stop at the first non-Korean word, before collecting any draft text.
pub(super) fn short_korean(text: &str, min_chars: usize) -> Option<usize> {
    let mut chars = 0;
    let mut syllables = 0;
    for c in text.chars() {
        chars += 1;
        if chars > 48 {
            return None;
        }
        if hangul(c) {
            syllables += 1;
        } else if !" ,.!?".contains(c) {
            return None;
        }
    }
    (chars >= min_chars).then_some(syllables)
}

// At most twelve half-second updates per turn. Keep a single copy of each
// consecutive run of identical syllables, ignoring spacing and punctuation.
#[derive(Default)]
pub(in crate::recognizer::streaming) struct History(Vec<Run>);
struct Run {
    spoken: String,
    first: usize,
    last: usize,
    // A single Korean draft may be followed by the same prefix plus a
    // complete English ending, withdrawn by the final update. That ending
    // can veto either fresh read, but cannot supply text on its own.
    ending: Option<String>,
}

impl Run {
    fn english_suffix(&self, text: &str) -> Option<String> {
        let at = text.find(|c: char| c.is_ascii_alphabetic())?;
        let (head, ending) = text.split_at(at);
        short_korean(head, 2)?;
        (head.ends_with(' ') && korean(head).eq(self.spoken.chars()) && ENGLISH.is_match(ending))
            .then(|| ending.to_owned())
    }
}

impl History {
    // A short Korean reply may turn into a similar-sounding English name
    // after the pause. Recheck at a different boundary without a language
    // prompt. A confident final also needs an agreeing earlier draft.
    pub(in crate::recognizer::streaming) fn short_reply<M: Model>(
        &self,
        model: &mut M,
        audio: &[f32],
        text: &str,
        uncertain: bool,
        decodes: &mut usize,
    ) -> Option<String> {
        if !(RATE / 5..=3 * FIRST).contains(&audio.len())
            || (!uncertain && self.0.is_empty())
            || !text.contains(|c: char| c.is_ascii_alphabetic())
            || !crate::translation::latin_only(text)
        {
            return None;
        }
        let margin = 8 * FRAME; // 160 ms
        let end = audio.iter().rposition(|s| s.abs() > 0.001)? + 1;
        let mut padded;
        let clip = if end + 2 * margin <= audio.len() {
            &audio[..end + margin]
        } else if uncertain {
            padded = Vec::with_capacity(margin + audio.len());
            padded.resize(margin, 0.);
            padded.extend_from_slice(audio);
            &padded
        } else {
            return None;
        };
        *decodes += 1;
        let mut state = M::State::default();
        let reply = model.decode(&mut state, clip, "", None, 32).ok()?;
        if M::uncertain_language(&state) || short_korean(&reply, 1)? == 0 {
            return None;
        }
        (uncertain || self.0.iter().any(|r| korean(&reply).eq(r.spoken.chars()))).then_some(reply)
    }

    pub(in crate::recognizer::streaming) fn observe(&mut self, text: &str, end: usize) {
        if !(FIRST..=MAX_SAMPLES).contains(&end) {
            return;
        }
        let plain = short_korean(text, 2).is_some_and(|n| n >= 2);
        if let Some(prev) = self.0.last_mut() {
            prev.ending = None;
            if end < prev.last + FIRST {
                return;
            }
            if end == prev.last + FIRST {
                if plain && korean(text).eq(prev.spoken.chars()) {
                    prev.last = end;
                    return;
                }
                if !plain && prev.first == prev.last {
                    prev.ending = prev.english_suffix(text);
                }
            }
        }
        if plain {
            self.0.push(Run {
                spoken: korean(text).collect(),
                first: end,
                last: end,
                ending: None,
            });
        }
    }

    pub(super) fn has_stable_prefix(&self) -> bool {
        self.0
            .iter()
            .any(|run| run.first < run.last || run.ending.is_some())
    }

    pub(super) fn locate(&self, audio: &[f32], text: &str, syllables: usize) -> Option<Gap<'_>> {
        // Score only intervals that can be placed in the final transcript.
        // A similarly long Korean tail can otherwise outrank the actual gap.
        let mut matches = Vec::new();
        for interval in intervals(audio, syllables)? {
            let target = interval.left.sample + FIRST;
            for run in &self.0 {
                let through = if run.ending.is_some() {
                    run.last + FIRST
                } else {
                    run.last
                };
                if run.first == through
                    || through >= audio.len()
                    || run.first >= interval.right.sample
                {
                    continue;
                }
                let distance = target.abs_diff(target.clamp(run.first, through));
                if distance > RATE / 4
                    || (run.ending.is_some() && (distance != 0 || interval.tail != 0))
                {
                    continue;
                }
                let Some(split) = interval.split(text, &run.spoken, syllables) else {
                    continue;
                };
                // The pause may fall between half-second updates. Allow up
                // to half a step of rounding only after a clear clause ending
                // in the final text, never using a draft's punctuation.
                if distance != 0
                    && !CLAUSE.is_match(text[..split].trim_end_matches([' ', ',', '.']))
                {
                    continue;
                }
                let rank = (distance != 0, interval.score);
                let gap = Gap {
                    audio: interval.left.sample..interval.right.sample,
                    split,
                    expected: run.ending.as_deref(),
                };
                matches.push((rank, gap));
            }
        }
        // Prefer a directly observed position. If the evidence at that
        // confidence permits two insertion points, leave the sentence alone.
        let ((rounded, _), best) = matches.iter().min_by_key(|(rank, _)| rank)?;
        if matches
            .iter()
            .any(|((other, _), g)| other == rounded && g.split != best.split)
        {
            return None;
        }
        Some(best.clone())
    }
}

#[derive(Clone, Copy)]
struct Interval {
    left: Pause,
    right: Pause,
    tail: usize,
    score: usize,
}

impl Interval {
    fn split(&self, text: &str, head: &str, syllables: usize) -> Option<usize> {
        let n = head.chars().count();
        if !korean(text).take(n).eq(head.chars()) {
            return None;
        }
        // Require plausible speech rates on both sides. A lone trailing
        // syllable is too ambiguous to anchor the end of the phrase.
        let after = syllables.checked_sub(n)?;
        if !(n * 4..=n * 12).contains(&self.left.voiced)
            || !(after * 4..=after * 12).contains(&self.tail)
            || after == 1
        {
            return None;
        }
        if after == 0 {
            return Some(text.len());
        }
        let (at, _) = text.char_indices().filter(|&(_, c)| hangul(c)).nth(n)?;
        text[..at]
            .ends_with([' ', ',', '.', '!', '?'])
            .then_some(at)
    }
}

#[derive(Clone, Copy)]
struct Pause {
    sample: usize,
    voiced: usize, // voiced frames before this pause
    width: usize,  // silent frames
}

fn intervals(audio: &[f32], syllables: usize) -> Option<Vec<Interval>> {
    // The 95th percentile of frame energy sets a gain-relative threshold.
    // Ignore a partial frame for scoring but include it in a final slice.
    let frames = audio.as_chunks::<FRAME>().0;
    let len = frames.len();
    let mut power = [0.; MAX_FRAMES];
    for (slot, frame) in power.get_mut(..len)?.iter_mut().zip(frames) {
        *slot = frame.iter().map(|x| x * x).sum::<f32>();
        if !slot.is_finite() {
            return None;
        }
    }
    if len == 0 {
        return None;
    }
    let mut sorted = power;
    let peak = *sorted[..len]
        .select_nth_unstable_by(len * 95 / 100, f32::total_cmp)
        .1;
    if peak < FRAME as f32 * (80.0 / 32768_f32).powi(2) {
        return None;
    }
    let floor = peak * 0.04_f32.powi(2);
    let mut pauses = Vec::new();
    let mut voiced = 0;
    let mut next = 0;
    for (i, &p) in power[..len].iter().enumerate() {
        if p < floor {
            continue;
        }
        let width = i - next;
        if voiced >= 16 && (4..=24).contains(&width) {
            pauses.push(Pause {
                sample: (i + next) * FRAME / 2,
                voiced,
                width,
            });
        }
        next = i + 1;
        voiced += 1;
    }

    // Estimate eight voiced frames per Korean syllable. Require at least
    // 500 ms of excess speech, excluding leading and trailing silence.
    if syllables > voiced / 10 {
        return None;
    }
    let missing = voiced - syllables * 8;
    if missing < 25 {
        return None;
    }
    let finish = Pause {
        sample: audio.len(),
        voiced,
        width: 0,
    };
    let mut candidates = Vec::new();
    for (i, &left) in pauses.iter().enumerate() {
        for &right in pauses[i + 1..].iter().chain([&finish]) {
            let middle = right.voiced - left.voiced;
            let tail = voiced - right.voiced;
            let mismatch = missing.abs_diff(middle);
            if !(25..=130).contains(&middle)
                || right.sample - left.sample > RATE * 7 / 2
                || (right.sample != audio.len() && tail < 16)
                || mismatch > 2 * syllables + 5
            {
                continue;
            }
            // Prefer a duration near the surplus, then wider pauses.
            // Treat the end of speech like a 16-frame pause.
            let score =
                3 * mismatch + 24 - left.width + if tail > 0 { 24 - right.width } else { 8 };
            candidates.push(Interval {
                left,
                right,
                tail,
                score,
            });
        }
    }
    Some(candidates)
}

#[derive(Clone)]
pub(super) struct Gap<'a> {
    audio: Range<usize>,
    split: usize,
    expected: Option<&'a str>,
}

impl Gap<'_> {
    pub(super) fn confirm<M: Model>(
        &self,
        model: &mut M,
        audio: &[f32],
        text: &str,
        decodes: &mut usize,
    ) -> Option<String> {
        let mut read = |samples: &[f32]| {
            *decodes += 1;
            model
                .decode(&mut M::State::default(), samples, "", None, 32)
                .ok()
        };
        let segment = read(&audio[self.audio.clone()])?;
        let phrase = segment.trim_end_matches(['.', '?', '!']);
        let agrees = |s: &str| phrase.eq_ignore_ascii_case(s.trim_end_matches(['.', '?', '!']));
        if !ENGLISH.is_match(&segment)
            || METADATA.is_match(&segment)
            || self.expected.is_some_and(|s| !agrees(s))
        {
            return None;
        }
        // Widen by 100 ms on each available side. Require identical words
        // apart from ASCII case and sentence-final punctuation.
        let margin = 5 * FRAME;
        let start = self.audio.start.saturating_sub(margin);
        let end = (self.audio.end + margin).min(audio.len());
        let extra = read(&audio[start..end])?;
        if !agrees(&extra) {
            return None;
        }

        let (before, after) = text.split_at(self.split);
        let mut before = before.trim_end();
        let prefix = before.trim_end_matches(['.', ',', ' ']);
        let linked = CLAUSE.is_match(prefix) || LINKED.is_match(prefix);
        if linked {
            before = before.trim_end_matches('.');
        }
        if after.is_empty() {
            return Some(format!("{before} {segment}"));
        }
        let english = if linked { &segment } else { phrase };
        Some(format!("{before} {english} {after}"))
    }
}
