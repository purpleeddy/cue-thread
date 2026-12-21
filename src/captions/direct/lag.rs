//! A soft timing prior for English → Korean Live. A previous row can be
//! misaligned, so measure repeated language cues directly from incoming deltas.
//! The prior never changes text, suppresses deltas or forces a row break.
use std::collections::VecDeque;

const HISTORY: usize = 64;
const TOKEN_BYTES: usize = 36;
const MAX_DELAY: i64 = 35_000;

#[derive(Default)]
pub(super) struct Lag {
    spoken: VecDeque<(i64, Cue)>,
    // Record gaps as well as estimates. A provisional cut can still refer
    // to a sentence preceding the latest silence or observation.
    estimates: VecDeque<(i64, Option<i64>)>,
    distant: Option<(i64, i64, Cue)>,
    word: [String; 2],
    last: [Option<i64>; 2],
}

#[derive(Clone, Copy, PartialEq)]
enum Cue {
    Number(u32),
    Month(u32),
    Turn(usize),
}

const NUMBERS: &str = "zero one two three four five six seven eight nine ten eleven twelve \
    thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty";
const MONTHS: &str =
    "january february march april may june july august september october november december";
const TURNS: &[(&[&str], &[&str])] = &[
    (&["thank", "thanks", "cheers"], &["감사", "고맙", "고마"]),
    (&["sorry"], &["죄송", "미안"]),
    (&["question", "questions"], &["질문"]),
    (&["last", "lastly", "finally"], &["마지막"]),
    (&["today"], &["오늘"]),
    (&["yesterday"], &["어제"]),
    (&["tomorrow"], &["내일"]),
    (&["morning"], &["오전", "아침"]),
    (&["afternoon"], &["오후"]),
];

fn token(word: &str, target: bool, next: char) -> Option<Cue> {
    if let Ok(n) = word.parse::<u32>() {
        return Some(if target && next == '월' && (1..=12).contains(&n) {
            Cue::Month(n)
        } else {
            Cue::Number(n)
        });
    }
    if target {
        return None;
    }
    if let Some(i) = NUMBERS.split_ascii_whitespace().position(|w| w == word) {
        return Some(Cue::Number(i as u32));
    }
    if let Some(i) = MONTHS.split_ascii_whitespace().position(|w| w == word) {
        return Some(Cue::Month(i as u32 + 1));
    }
    TURNS
        .iter()
        .position(|(en, _)| en.contains(&word))
        .map(Cue::Turn)
}

fn remember<T>(history: &mut VecDeque<T>, item: T) {
    if history.len() == HISTORY {
        history.pop_front();
    }
    history.push_back(item);
}

impl Lag {
    pub(super) fn observe(&mut self, ms: i64, target: bool, text: &str) {
        let i = target as usize;
        if self.last[i].is_some_and(|t| ms - t >= 5000) {
            self.word[i].clear();
            if target {
                self.distant = None;
                remember(&mut self.estimates, (ms, None));
            }
        }
        for ch in text.chars() {
            // Deltas can divide a number or word anywhere. Wait for the
            // delimiter and timestamp the cue with its last character.
            let word = &self.word[i];
            if !word.is_empty()
                && (!ch.is_alphanumeric()
                    || word.as_bytes()[0].is_ascii_digit() != ch.is_ascii_digit())
            {
                if word.len() <= TOKEN_BYTES
                    && let Some(cue) = token(word, target, ch)
                {
                    self.mark(self.last[i].unwrap_or(ms), target, cue);
                }
                self.word[i].clear();
            }
            self.last[i] = Some(ms);
            // One extra character marks overflow. Never match a suffix of
            // a long numeric identifier as a separate number.
            if !ch.is_alphanumeric() || self.word[i].len() > TOKEN_BYTES {
                continue;
            }
            self.word[i].push(ch.to_ascii_lowercase());
            if target
                && ('가'..='힣').contains(&ch)
                && let Some(j) = TURNS
                    .iter()
                    .position(|(_, ko)| ko.iter().any(|k| self.word[i].ends_with(k)))
            {
                self.mark(ms, true, Cue::Turn(j));
            }
        }
    }

    fn mark(&mut self, ms: i64, target: bool, cue: Cue) {
        if !target {
            remember(&mut self.spoken, (ms, cue));
            return;
        }
        let prior = self.at(ms);
        let lag = prior.unwrap_or(2500);
        let mut count = 0;
        let Some((index, delay)) = self
            .spoken
            .iter()
            .enumerate()
            .filter(|(_, (t, c))| *c == cue && (1..=MAX_DELAY).contains(&(ms - *t)))
            .map(|(i, (t, _))| (i, ms - t))
            .inspect(|_| count += 1)
            .min_by_key(|(_, d)| (d - lag).abs())
        else {
            return;
        };
        if count > 1 && prior.is_none() {
            return;
        }
        let diff = delay - lag;
        let (gain, tolerance) = match cue {
            Cue::Number(0..=9) => (70, 10_000),
            Cue::Turn(_) => (85, 14_000),
            _ => (90, 14_000),
        };
        // After a long unobserved stretch, require two distinct cues to
        // agree before accepting a delay far outside the current estimate.
        if diff.abs() > tolerance {
            if count > 1 {
                return;
            }
            let previous = self.distant.replace((ms, delay, cue));
            if !previous
                .is_some_and(|(t, d, c)| ms - t <= 45_000 && c != cue && (d - delay).abs() <= 4000)
            {
                return;
            }
        }
        self.distant = None;
        self.spoken.remove(index);
        let gain = if count > 1 { gain * 3 / 4 } else { gain };
        let estimate = (lag + diff * gain / 100).max(1400);
        remember(&mut self.estimates, (ms, Some(estimate)));
    }

    // Keep ordinary exchanges on the existing timing rule. On sustained
    // delay, blend with the current row so the estimate can adapt between cues.
    pub(super) fn estimate(&self, ms: i64, observed: i64) -> i64 {
        match self.at(ms) {
            Some(prior) if prior >= 6000 || observed >= 7000 => {
                (prior * 2 + observed.clamp(0, MAX_DELAY)) / 3
            }
            _ => observed.clamp(0, 14_000),
        }
    }
    fn at(&self, ms: i64) -> Option<i64> {
        self.estimates
            .iter()
            .rev()
            .find(|(t, _)| *t <= ms && ms - *t < 90_000)?
            .1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_numbers_and_months_use_their_own_last_delta() {
        let mut lag = Lag::default();
        lag.observe(1000, false, "20");
        lag.observe(1500, false, "24 ");
        lag.observe(2000, false, "Apr");
        lag.observe(2500, false, "il ");
        lag.observe(9000, true, "20");
        assert_eq!(lag.at(9000), None);
        lag.observe(9500, true, "24");
        assert_eq!(lag.at(9500), None);
        lag.observe(9800, true, "년 4");
        assert_eq!(lag.at(9400), None);
        assert!(lag.at(9500).is_some_and(|n| (7000..8000).contains(&n)));
        lag.observe(10_000, true, "월");
        assert_eq!(lag.estimates.len(), 2);
        assert!(lag.spoken.is_empty());
    }

    #[test]
    fn ignore_an_ambiguous_start_and_never_reuse_a_source_cue() {
        let mut lag = Lag::default();
        lag.observe(1000, false, "thanks ");
        lag.observe(4000, false, "thank you ");
        lag.observe(8000, true, "감사합니다.");
        assert_eq!(lag.at(8000), None);
        lag.observe(8200, false, "twelve ");
        lag.observe(12_000, true, "12개, 12개");
        assert_eq!(lag.estimates.len(), 1);
        lag.observe(12_300, true, "고맙습니다.");
        assert_eq!(lag.estimates.len(), 2);
        assert_eq!(lag.spoken.len(), 1);
    }

    #[test]
    fn silence_resets_future_estimates_without_rewriting_the_past() {
        let mut lag = Lag::default();
        lag.observe(100, false, "tomorrow ");
        lag.observe(8400, true, "내");
        lag.observe(8500, true, "일");
        let before = lag.at(8500).unwrap();
        assert!(before > 6000);
        lag.observe(14_000, true, "다시 ");
        assert_eq!(lag.at(8500), Some(before));
        assert_eq!(lag.at(14_000), None);
        lag.observe(15_000, false, "nine ");
        lag.observe(17_500, true, "9개");
        assert!(lag.at(17_500).is_some());
        assert_eq!(lag.at(110_000), None);
    }

    #[test]
    fn marker_queues_gaps_and_overlong_tokens_are_bounded() {
        let mut lag = Lag::default();
        lag.observe(0, false, &"0".repeat(20_000));
        assert!(lag.word[0].len() <= TOKEN_BYTES + 4);
        lag.observe(1, false, "42 ");
        assert!(lag.spoken.is_empty());
        for i in 2..1002 {
            lag.observe(i, false, "1 ");
        }
        for i in 1..1001 {
            lag.observe(i * 6000, true, ".");
        }
        assert_eq!(lag.spoken.len(), HISTORY);
        assert_eq!(lag.estimates.len(), HISTORY);
        assert_eq!(lag.at(6_000_000), None);
    }

    #[test]
    fn long_cold_start_needs_two_independent_cues() {
        let mut lag = Lag::default();
        lag.observe(1000, false, "42 ");
        lag.observe(2000, false, "tomorrow ");
        lag.observe(23000, true, "42개");
        assert_eq!(lag.at(23000), None);
        assert_eq!(lag.estimate(23000, 2000), 2000);
        lag.observe(23500, true, "42개");
        assert_eq!(lag.at(23500), None);
        lag.observe(24000, true, "내일");
        assert!(lag.estimate(24000, 5000) > 14000);
        assert_eq!(lag.estimate(23000, 2000), 2000);
    }
}
