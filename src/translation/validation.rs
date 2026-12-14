use super::context::{ContextTurn, may_depend_on_previous_turn};
use crate::sentences;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Review {
    NumberMismatch,
    UnitMismatch,
    MissingUnit,
    MissingNegation,
    MissingDuration,
    ContextEcho,
}

pub(crate) fn translation_review(english: &str, korean: &str) -> Option<Review> {
    let source = english.to_ascii_lowercase().replace('’', "'");
    let target = korean.to_lowercase();
    let translated = measurements(&target);
    for (number, unit) in measurements(&source) {
        if !translated.iter().any(|(value, _)| value == &number) {
            return Some(Review::NumberMismatch);
        }
        if unit.is_some() && !translated.contains(&(number, unit)) {
            return Some(Review::UnitMismatch);
        }
    }
    let word = |test: &str| {
        source
            .split(|c: char| !c.is_alphanumeric())
            .any(|token| token == test)
    };
    let units: &[(bool, &[&str])] = &[
        (
            word("ms") || word("millisecond") || word("milliseconds"),
            &["밀리초", "ms"],
        ),
        (
            word("usd") || word("dollars") || source.contains('$'),
            &["달러", "usd", "$"],
        ),
        (
            source.contains("percentage point") || source.contains("%p"),
            &["퍼센트포인트", "퍼센트 포인트", "%p", "%포인트"],
        ),
        (
            source.contains("basis point") || word("bp"),
            &["베이시스", "기준점", "bp"],
        ),
    ];
    if units.iter().any(|(used, alternatives)| {
        *used
            && !alternatives
                .iter()
                .any(|alternative| target.contains(alternative))
    }) {
        return Some(Review::MissingUnit);
    }
    let forbids = ["do not ", "don't ", "never "]
        .iter()
        .any(|prefix| source.trim_start().starts_with(prefix));
    if forbids
        && ![
            "지 마", "지마", "지 말", "지 않", "안 ", "안됩", "안 됩", "금지", "불가",
        ]
        .iter()
        .any(|cue| target.contains(cue))
    {
        return Some(Review::MissingNegation);
    }
    None
}

pub(crate) fn important_numbers(text: &str) -> Vec<String> {
    measurements(text)
        .into_iter()
        .map(|(value, _)| value)
        .collect()
}

#[derive(PartialEq)]
enum Unit {
    Millisecond,
    Percent,
    PercentagePoint,
    Dollar,
}

// Bind only explicit, adjacent units. A separate check covers shared units in lists.
fn adjacent_unit(before: &str, after: &str) -> Option<Unit> {
    let tail = after.trim_start();
    let starts = |token: &str| {
        tail.strip_prefix(token)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphabetic()))
    };
    if starts("%p")
        || tail.starts_with("percentage point")
        || tail.starts_with("퍼센트 포인트")
        || tail.starts_with("퍼센트포인트")
        || tail.starts_with("%포인트")
    {
        Some(Unit::PercentagePoint)
    } else if tail.starts_with('%') || starts("percent") || tail.starts_with("퍼센트") {
        Some(Unit::Percent)
    } else if starts("ms")
        || starts("milliseconds")
        || starts("millisecond")
        || tail.starts_with("밀리초")
    {
        Some(Unit::Millisecond)
    } else if before.trim_end().ends_with('$')
        || starts("usd")
        || starts("dollars")
        || starts("dollar")
        || tail.starts_with("달러")
    {
        Some(Unit::Dollar)
    } else {
        None
    }
}

fn measurements(text: &str) -> Vec<(String, Option<Unit>)> {
    // Attach signs and decimal points to the literal. Ignore thousands separators.
    let mut numbers = Vec::new();
    let mut literal = String::new();
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        if literal.is_empty() {
            start = index;
        }
        let after = text[index + ch.len_utf8()..].chars().next();
        match ch {
            '0'..='9' => literal.push(ch),
            '-' | '−' | '+' if literal.is_empty() && after.is_some_and(|c| c.is_ascii_digit()) => {
                literal.push(if ch == '−' { '-' } else { ch });
            }
            '.' if literal.chars().last().is_some_and(|c| c.is_ascii_digit())
                && after.is_some_and(|c| c.is_ascii_digit()) =>
            {
                literal.push(ch)
            }
            ',' if literal.chars().last().is_some_and(|c| c.is_ascii_digit())
                && after.is_some_and(|c| c.is_ascii_digit()) => {}
            _ if !literal.is_empty() => numbers.push((
                std::mem::take(&mut literal),
                adjacent_unit(&text[..start], &text[index..]),
            )),
            _ => {}
        }
    }
    if !literal.is_empty() {
        numbers.push((literal, adjacent_unit(&text[..start], "")));
    }
    numbers
}

fn small_cardinal(word: &str) -> Option<usize> {
    const NUMBERS: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    NUMBERS
        .iter()
        .position(|number| word.eq_ignore_ascii_case(number))
}

pub(crate) fn cardinal(word: &str) -> bool {
    small_cardinal(word).is_some()
        || matches!(
            word,
            "twenty"
                | "thirty"
                | "forty"
                | "fifty"
                | "sixty"
                | "seventy"
                | "eighty"
                | "ninety"
                | "hundred"
                | "thousand"
                | "million"
                | "billion"
        )
}

// Restrict this check to simple spoken counts. A trailing "six" in
// "twenty six years" must never authorize a six-year correction.
pub(super) fn missing_duration(source: &str, translated: &str) -> Option<(usize, &'static str)> {
    let mut compound = false;
    let mut count = None;
    for word in source.split_ascii_whitespace() {
        let word = word.trim_matches(|c: char| !c.is_alphabetic());
        if let Some(value) = count {
            let unit = match word.to_ascii_lowercase().as_str() {
                "years" => "년",
                "months" => "개월",
                "weeks" => "주",
                "hours" => "시간",
                "minutes" => "분",
                "seconds" => "초",
                _ => "",
            };
            if !unit.is_empty() && !restores_duration(translated, value, unit) {
                return Some((value, unit));
            }
        }
        count = small_cardinal(word).filter(|&n| n >= 2 && !compound);
        let lower = word.to_ascii_lowercase();
        compound = cardinal(&lower) || lower == "point" || (compound && lower == "and");
    }
    None
}

pub(super) fn restores_duration(text: &str, count: usize, unit: &str) -> bool {
    const COUNTS: [(&str, &str); 20] = [
        ("영", "영"),
        ("일", "한"),
        ("이", "두"),
        ("삼", "세"),
        ("사", "네"),
        ("오", "다섯"),
        ("육", "여섯"),
        ("칠", "일곱"),
        ("팔", "여덟"),
        ("구", "아홉"),
        ("십", "열"),
        ("십일", "열한"),
        ("십이", "열두"),
        ("십삼", "열세"),
        ("십사", "열네"),
        ("십오", "열다섯"),
        ("십육", "열여섯"),
        ("십칠", "열일곱"),
        ("십팔", "열여덟"),
        ("십구", "열아홉"),
    ];
    let (sino, native) = COUNTS[count];
    let digits = count.to_string();
    let matches = |unit: &str| {
        text.match_indices(unit).any(|(i, _)| {
            let prefix = text[..i].trim_end();
            [digits.as_str(), sino, native].iter().any(|number| {
                prefix.strip_suffix(number).is_some_and(|before| {
                    !before.ends_with(|c: char| {
                        c.is_alphanumeric() || matches!(c, '.' | ',' | '-' | '+')
                    })
                })
            })
        })
    };
    matches(unit)
        || match unit {
            "년" => matches("해"),
            "개월" => matches("달"),
            _ => false,
        }
}

// A model may translate its prompt headings or prepend the entire background
// as a separate paragraph. Retry the source alone instead of trimming speech.
pub(super) fn leaked_background(source: &str, translated: &str, context: &[ContextTurn]) -> bool {
    if context.is_empty() {
        return false;
    }
    let source_lower = source.to_ascii_lowercase();
    if ![
        "source text",
        "background information",
        "소스 텍스트",
        "배경 정보",
    ]
    .iter()
    .any(|term| source_lower.contains(term))
        && translated.lines().any(|line| {
            let line = line.trim_start().to_ascii_lowercase();
            [
                "[source text]",
                "[background information]",
                "번역된 소스 텍스트:",
                "[소스 텍스트]",
                "[배경 정보]",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
        })
    {
        return true;
    }
    let Some((first, rest)) = translated.split_once('\n') else {
        return false;
    };
    if rest.trim().is_empty() || translated.chars().count() < 2 * source.chars().count() {
        return false;
    }
    // Require an entire, long, verbatim Korean passage in an extra paragraph.
    let offsets: Vec<_> = first
        .char_indices()
        .map(|(i, _)| i)
        .chain([first.len()])
        .collect();
    context.iter().any(|turn| {
        !turn.korean.is_empty()
            && !source_lower.contains(&turn.english.to_ascii_lowercase())
            && offsets.windows(25).any(|bounds| {
                let window = &first[bounds[0]..bounds[24]];
                window
                    .chars()
                    .filter(|&c| ('가'..='힣').contains(&c))
                    .count()
                    >= 10
                    && turn.korean.contains(window)
            })
    })
}

pub(super) fn echoes_previous_translation(
    source: &str,
    translated: &str,
    context: &[ContextTurn],
) -> bool {
    if leaked_background(source, translated, context) {
        return true;
    }
    if context.is_empty()
        || source.split_whitespace().nth(3).is_none()
        || may_depend_on_previous_turn(source)
    {
        return false;
    }
    fn words(text: &str) -> Vec<&str> {
        text.split_whitespace()
            .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|word| !word.is_empty())
            .collect()
    }
    let current = words(translated);
    if current.len() < 4 {
        return false;
    }
    let source_lower = source.to_ascii_lowercase();
    let source_terms: Vec<_> = source_lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| {
            (word.len() >= 4 || word.chars().any(|c| c.is_ascii_digit()))
                && !sentences::auxiliary(word)
        })
        .collect();
    context
        .iter()
        .filter(|turn| !turn.korean.is_empty())
        .any(|turn| {
            if turn
                .english
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| {
                    source_terms
                        .iter()
                        .any(|term| term.eq_ignore_ascii_case(word))
                })
            {
                return false;
            }
            let prior = words(&turn.korean);
            for left in 0..prior.len().saturating_sub(3) {
                for right in 0..current.len().saturating_sub(3) {
                    let length = prior[left..]
                        .iter()
                        .zip(&current[right..])
                        .take_while(|(a, b)| {
                            a == b && a.chars().any(|c| ('가'..='힣').contains(&c))
                        })
                        .count();
                    if length < 4 {
                        continue;
                    }
                    let shared_ending =
                        left + length == prior.len() && right + length == current.len();
                    let material_outside = length < prior.len() && length < current.len();
                    // Shared trailing endings are weak evidence; an internal passage or
                    // a long copied complete turn is a stronger cross-topic signal.
                    let whole_turn = left == 0 && length == prior.len() && length >= 6;
                    if whole_turn || (!shared_ending && material_outside) {
                        return true;
                    }
                }
            }
            false
        })
}
