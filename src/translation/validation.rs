use super::context::{ContextTurn, may_depend_on_previous_turn};
use super::measurements::{
    BareScales, Quantity, Unit, korean_duration, measurements, review_measurements,
};
use crate::sentences;
use regex::Regex;
use std::sync::LazyLock;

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

#[cfg(any(test, feature = "private-cli"))]
pub(crate) fn translation_review(english: &str, korean: &str) -> Option<Review> {
    review_with_glossary(english, korean, false, false)
}

// A second number can be a unit conversion, time, version or digit count.
// Check only a single labelled identifier, never an arbitrary numeric phrase.
fn identifier_mismatch(
    source: &str,
    target: &str,
    expected: &str,
    translated: &[(String, Option<Unit>)],
) -> bool {
    static SINGLE_ID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:(?:the|my|your|our) )?",
            r"(?:(?:(?:access|security|verification|confirmation) )?code|pin|",
            r"(?:(?:user|order|ticket) )?id|(?:order|ticket|reference|confirmation) number)",
            r"(?: is |: ?| #?)[0-9]{3,12}[.!]?$",
        ))
        .unwrap()
    });
    static ALTERNATIVES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:^|[^a-z0-9.])([0-9]{3,12})\s*(?:또는|혹은|아니면|및|와|과|[,，、/])\s*",
            r"([0-9]{3,12})(?:번|입니다|이에요|예요|이다|이야|야|$|[.!?。])",
        ))
        .unwrap()
    });
    if !SINGLE_ID.is_match(source.trim()) {
        return false;
    }
    let bare = |value: &str| {
        translated
            .iter()
            .any(|(n, unit)| n == value && unit.is_none())
    };
    // An expiry of 120 seconds alone cannot supply code 120.
    if !bare(expected) {
        return translated.iter().any(|(n, unit)| {
            n == expected && matches!(unit, Some(Unit::Millisecond | Unit::Quantity(_)))
        });
    }
    translated.len() > 1
        && ALTERNATIVES.captures_iter(target.trim_end()).any(|pair| {
            let (a, b) = (&pair[1], &pair[2]);
            a != b && ((a == expected && bare(b)) || (b == expected && bare(a)))
        })
}

// An untyped "3" in May 3 must not be satisfied by the month in 3월 5일.
// Consume a single complete date on both sides. That also keeps leading
// zeros significant elsewhere (for example, a confirmation code).
fn check_calendar_date(
    source: &mut String,
    target: &mut String,
    spoken: bool,
) -> Result<(), Review> {
    if !target.contains('월') || !target.contains('일') {
        return Ok(());
    }
    static EN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b([a-z]{3,9})\.?\s+([0-9]{1,2})(?:st|nd|rd|th)?\b").unwrap()
    });
    static KO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|[^0-9])([0-9]{1,2})\s*월\s*([0-9]{1,2})\s*일").unwrap());
    let numeric = EN.captures_iter(source).filter_map(|caps| {
        let month = super::time::month(&caps[1])?;
        let day = caps[2].parse::<usize>().ok()?;
        (1..=31)
            .contains(&day)
            .then_some((month, day, caps.get(0)?.range()))
    });
    fn single<T>(mut values: impl Iterator<Item = T>) -> Option<T> {
        let first = values.next()?;
        values.next().is_none().then_some(first)
    }
    let spoken_dates = spoken
        .then(|| super::time::spoken_dates(source))
        .into_iter()
        .flatten();
    let (Some((month, day, span)), Some(date)) = (
        single(numeric.chain(spoken_dates)),
        single(KO.captures_iter(target)),
    ) else {
        return Ok(());
    };
    if date[1].parse() != Ok(month) || date[2].parse() != Ok(day) {
        return Err(Review::NumberMismatch);
    }
    source.replace_range(span, " ");
    let date_span = date.get(1).unwrap().start()..date.get(0).unwrap().end();
    target.replace_range(date_span, " ");
    Ok(())
}

fn direct_prohibition(source: &str) -> bool {
    let mut words = source.split_whitespace().peekable();
    words.next_if(|word| matches!(*word, "please" | "please,"));
    match words.next() {
        Some("do") if words.next() == Some("not") => {}
        Some("don't" | "never") => {}
        Some("you" | "we") => match words.next() {
            Some("must") if matches!(words.next(), Some("not" | "never")) => {}
            Some("mustn't") => {}
            _ => return false,
        },
        _ => return false,
    }
    // Questions, conditions and stacked negatives can legitimately become
    // affirmative Korean requests, as can "don't forget to" and "never mind".
    let Some(&verb) = words.peek() else {
        return false;
    };
    if matches!(verb, "have" | "need") && words.clone().nth(1) == Some("to") {
        return false;
    }
    !source.trim_end().ends_with('?')
        && !matches!(
            verb.trim_end_matches(['.', '!', ',']),
            "forget" | "fail" | "hesitate" | "mind" | "only"
        )
        && !words.any(|word| {
            matches!(
                word,
                "not" | "don't" | "never" | "if" | "unless" | "without"
            )
        })
}

fn korean_prohibition(target: &str) -> bool {
    // 안 must begin a word (not 보안, 해안 or 방안). Require an actual
    // imperative ending after 지마 so that 하지만 is not a prohibition.
    static CUE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b안(?:\s|돼|되|됩|된|됨|될)|",
            r"지\s*(?:마(?:\b|세|십|시|라|요|셔)|말|맙|않|못)|",
            r"\b수\s*없|금지|불가|엄금|삼가|자제|(?:피하|피해\s*주)(?:세|십|시)",
        ))
        .unwrap()
    });
    // Mask whole permissions and obligations. In "하지 않으면 안 됩니다"
    // both negatives express a requirement to act. A prohibition in a
    // different clause must still be found.
    static NON_PROHIBITION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"지\s*않(?:(?:으면|으시면)\s*안\s*(?:돼|되|됩|된|됨|될)|",
            r"(?:을|으실)\s*수[가는]?\s*없)|",
            r"(?:지\s*않(?:아|으셔|으시어)|안\s+[가-힣]{1,10})도\s*",
            r"(?:돼|되|됩|된|괜찮|무방|상관\s*없|좋)|",
            r"(?:금지|엄금|불가능)(?:",
            r"\s*(?:되|하|되어\s*있|돼\s*있|하고\s*있)(?:지[는도]?|진)\s*않|",
            r"\s*(?:할|될)\s*수\s*없|",
            r"(?:된\s*(?:것|게|건))?[가이은는도]?\s*(?:아니|아닙|아냐|아닌)|",
            r"\s*안\s*(?:되|돼|됩|합|해))|불가피",
        ))
        .unwrap()
    });
    CUE.is_match(&NON_PROHIBITION.replace_all(target, " "))
}

// Called only for two distinct measured values in reverse order. The
// measurements already account for grouped amounts and compound Korean
// scales. Check which roles the surrounding words assign to the values.
fn reversed_change(source: &str, target: &str) -> bool {
    static ENDPOINT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:from|to)\s+(?:(?:minus|negative|positive)\s+)?[+−$€£₩-]*\.?[0-9]")
            .unwrap()
    });
    let mut endpoints = ENDPOINT.find_iter(source);
    let (Some(from), Some(to)) = (endpoints.next(), endpoints.next()) else {
        return false;
    };
    if !from.as_str().starts_with("from") || !to.as_str().starts_with("to") {
        return false;
    }

    // In "1억 2,500만 미국 달러" the last digit belongs to the lower
    // group. Skip split modifiers before the unit carrying the particle.
    fn endpoint_word(text: &str) -> Option<&str> {
        let (_, suffix) = text.rsplit_once(|c: char| c.is_ascii_digit())?;
        suffix.split_whitespace().find(|word| {
            !matches!(
                *word,
                "천" | "만" | "백만" | "천만" | "억" | "조" | "미국" | "퍼센트"
            )
        })
    }

    // The starting marker must belong to the first amount, not a place
    // name or another clause in a valid destination-first rendering.
    static START: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(에서|부터)\s*(?:(?:영하|음수|마이너스)\s*)?[+−$€£₩-]*\.?[0-9]").unwrap()
    });
    if !START.captures_iter(target).any(|caps| {
        let marker = caps.get(1).unwrap();
        endpoint_word(&target[..marker.end()]).is_some_and(|word| word.ends_with(marker.as_str()))
    }) {
        return false;
    }
    // The final 로 in 유로 belongs to the currency.
    let Some(end) = endpoint_word(target) else {
        return false;
    };
    let end = end.trim_end_matches(|ch: char| !ch.is_alphanumeric());
    end.ends_with("까지") || (end.ends_with('로') && !end.ends_with("유로"))
}

// A shared count is common in parallel lists or emphatic repetition. Check
// only two successive timed actions with a single surviving duration.
fn omitted_step_duration(
    source: &str,
    target: &str,
    duration: &(String, Option<Unit>),
    explicit_durations: usize,
) -> bool {
    let Some((before, after)) = source.split_once(" then ") else {
        return false;
    };
    let digit = |c: char| c.is_ascii_digit();
    if !before.contains(digit)
        || !after.contains(digit)
        || !after.starts_with(|c: char| c.is_ascii_alphabetic())
    {
        return false;
    }
    let korean = match duration.1 {
        Some(Unit::Millisecond) => "밀리초",
        Some(Unit::Quantity(Quantity::Second)) => "초",
        Some(Unit::Quantity(Quantity::Minute)) => "분",
        Some(Unit::Quantity(Quantity::Hour)) => "시간",
        _ => return false,
    };
    // The second count can be in words (10초, 십 초) or shared (각각 10초씩).
    let spelled = match duration.0.parse::<usize>() {
        Ok(n @ 1..=19) => target
            .split(digit)
            .any(|part| restores_duration(part, n, korean)),
        // For larger counts only an extra unit can indicate a spelled
        // duration. The two labels in "30초 ... 40초" are already taken.
        _ => target.matches(korean).nth(explicit_durations).is_some(),
    };
    !spelled
        && ![
            "씩",
            "각각",
            "각 ",
            "같은",
            "동일",
            "모두",
            "둘 다",
            "만큼",
            "마찬가지",
        ]
        .iter()
        .any(|marker| target.contains(marker))
}

pub(super) fn review_with_glossary(
    english: &str,
    korean: &str,
    glossary_price: bool,
    glossary_time: bool,
) -> Option<Review> {
    let price = (!glossary_price)
        .then(|| super::measurements::normalized_price(english))
        .flatten();
    let mut source = price
        .as_deref()
        .unwrap_or(english)
        .to_ascii_lowercase()
        .replace('’', "'");
    let mut target = korean.to_lowercase();
    let quoted = crate::models::quoted(english);
    let spoken_time = !glossary_time && !quoted;
    if spoken_time && !super::time::match_clocks(&mut source, &mut target) {
        return Some(Review::NumberMismatch);
    }
    if let Err(issue) = check_calendar_date(&mut source, &mut target, spoken_time) {
        return Some(issue);
    }
    if !glossary_price
        && !quoted
        && let Some(price) = super::amount::compound_price(&source)
    {
        source = price;
    }
    let mut original = review_measurements(&source, BareScales::English);
    // A spoken positive balance can also be rendered as an unsigned amount.
    // Preserve explicit plus signs on either side, including those in codes.
    if source.contains("positive") && !source.contains('+') && !target.contains('+') {
        for (value, _) in &mut original {
            if value.starts_with('+') {
                value.remove(0);
            }
        }
    }
    let translated = if original.iter().any(|(_, u)| *u == Some(Unit::BareScale)) {
        review_measurements(&target, BareScales::Korean(&original))
    } else {
        measurements(&target)
    };
    for (number, unit) in &original {
        if translated.iter().any(|(value, other)| {
            value == number
                && (unit == other
                    || matches!(
                        (unit, other),
                        (
                            Some(Unit::Bps),
                            Some(Unit::BitsPerSecond | Unit::BasisPoint)
                        ) | (
                            Some(Unit::BitsPerSecond | Unit::BasisPoint),
                            Some(Unit::Bps)
                        )
                    ))
        }) {
            continue;
        }
        // A digit in the ASR output may legitimately be rendered as a
        // native Korean count. Check the whole number and the same unit.
        if let Some(Unit::Quantity(q)) = unit
            && let Some(label) = q.duration()
            && let Ok(n @ 1..=19) = number.parse::<usize>()
            && n.to_string() == *number
            && restores_duration(&target, n, label)
        {
            continue;
        }
        if !translated.iter().any(|(value, _)| value == number) {
            return Some(Review::NumberMismatch);
        }
        if unit.is_none() {
            continue;
        }
        // An unmarked value may represent an abbreviation, unless it already
        // accounts for another occurrence of that number in the source.
        if matches!(unit, Some(Unit::Quantity(_))) {
            let unmarked = |values: &[(String, Option<Unit>)]| {
                values
                    .iter()
                    .filter(|(n, u)| n == number && u.is_none())
                    .count()
            };
            if unmarked(&translated) > unmarked(&original) {
                continue;
            }
        }
        return Some(Review::UnitMismatch);
    }
    if let [(number, None)] = original.as_slice()
        && identifier_mismatch(&source, &target, number, &translated)
    {
        return Some(Review::NumberMismatch);
    }
    // Bind one spoken count to one explicit duration. Both a different
    // count and a different unit can be a conversion (two days = 48 hours).
    let mut durations = spoken_durations(&source);
    if original.is_empty()
        && let [(number, Some(Unit::Quantity(quantity)))] = translated.as_slice()
        && let Some(label) = quantity.duration()
        && let Some((count, unit)) = durations.next()
        && durations.next().is_none()
        && !restores_duration(&target, count, unit)
    {
        if label == unit {
            return Some(Review::NumberMismatch);
        }
        if number == &count.to_string() {
            return Some(Review::UnitMismatch);
        }
    }
    if let [first, second] = original.as_slice() {
        let mismatch = match translated.as_slice() {
            [a, b] if first.0 != second.0 && first.0 == b.0 && second.0 == a.0 => {
                reversed_change(&source, &target)
            }
            values
                if first == second
                    && values.iter().all(|v| v.1 == first.1)
                    && values.iter().filter(|v| *v == first).count() == 1 =>
            {
                omitted_step_duration(&source, &target, first, values.len())
            }
            _ => false,
        };
        if mismatch {
            return Some(Review::NumberMismatch);
        }
    }
    let word = |test: &str| {
        source
            .split(|c: char| !c.is_alphanumeric())
            .any(|token| token == test)
    };
    static POINTS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"%p|(?:%|퍼센트)\s*포인트").unwrap());
    if (source.contains("percentage point") || source.contains("%p")) && !POINTS.is_match(&target) {
        return Some(Review::MissingUnit);
    }
    let units: &[(bool, &[&str])] = &[
        (
            word("millisecond") || word("milliseconds") || (word("ms") && milliseconds(english)),
            &["밀리초", "ms"],
        ),
        (
            word("usd") || word("dollars") || source.contains('$'),
            &["달러", "usd", "$"],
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
    if direct_prohibition(&source) && !korean_prohibition(&target) {
        return Some(Review::MissingNegation);
    }
    None
}

// Lowercasing turns a speaker's title into a unit. Check each occurrence
// separately so "Ms. Chen measured 20 ms" still requires a duration.
fn milliseconds(text: &str) -> bool {
    static MS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bms\b").unwrap());
    MS.find_iter(text).any(|m| {
        let after = &text[m.end()..];
        let name = after.strip_prefix('.').unwrap_or(after);
        m.as_str() != "Ms"
            || text[..m.start()].trim_end().ends_with(char::is_numeric)
            || !name.starts_with(char::is_whitespace)
            || !name.trim_start().starts_with(char::is_uppercase)
    })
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
    spoken_durations(source).find(|&(count, unit)| !restores_duration(translated, count, unit))
}

fn spoken_durations(source: &str) -> impl Iterator<Item = (usize, &'static str)> + '_ {
    let mut compound = false;
    let mut count = None;
    source.split_ascii_whitespace().filter_map(move |word| {
        let word = word.trim_matches(|c: char| !c.is_alphabetic());
        let previous = count;
        count = small_cardinal(word).filter(|&n| n >= 2 && !compound);
        let lower = word.to_ascii_lowercase();
        compound = cardinal(&lower) || lower == "point" || (compound && lower == "and");
        Some((
            previous?,
            match lower.as_str() {
                "years" => "년",
                "months" => "개월",
                "weeks" => "주",
                "days" => "일",
                "hours" => "시간",
                "minutes" => "분",
                "seconds" => "초",
                _ => return None,
            },
        ))
    })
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
    let Some(&(sino, native)) = COUNTS.get(count) else {
        return false;
    };
    // Spaces between the tens and ones are possible in transcripts.
    // Neither "열 세 시간" nor "십 삼 시간" confirms three hours.
    let starts_number = |before: &str| {
        !before.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '.' | ',' | '-' | '+'))
            && !matches!(
                before.split_whitespace().next_back(),
                Some(
                    "열" | "스물"
                        | "서른"
                        | "마흔"
                        | "쉰"
                        | "예순"
                        | "일흔"
                        | "여든"
                        | "아흔"
                        | "십"
                        | "이십"
                        | "삼십"
                        | "사십"
                        | "오십"
                        | "육십"
                        | "칠십"
                        | "팔십"
                        | "구십"
                )
            )
    };
    if unit == "일" {
        // The idiomatic forms have no separate unit. An embedded 이틀
        // in 열이틀 must not confirm a two-day interval.
        const DAYS: [&str; 20] = [
            "",
            "하루",
            "이틀",
            "사흘",
            "나흘",
            "닷새",
            "엿새",
            "이레",
            "여드레",
            "아흐레",
            "열흘",
            "열하루",
            "열이틀",
            "열사흘",
            "열나흘",
            "보름",
            "열엿새",
            "열이레",
            "열여드레",
            "열아흐레",
        ];
        let day = DAYS[count];
        if !day.is_empty()
            && text
                .match_indices(day)
                .any(|(i, _)| starts_number(&text[..i]) && korean_duration(&text[i..], day))
        {
            return true;
        }
    }
    let digits = count.to_string();
    let matches = |unit: &str| {
        text.match_indices(unit).any(|(i, _)| {
            if !korean_duration(&text[i..], unit) {
                return false;
            }
            let prefix = text[..i].trim_end();
            [digits.as_str(), sino, native]
                .iter()
                .any(|number| prefix.strip_suffix(number).is_some_and(starts_number))
        })
    };
    matches(unit)
        || match unit {
            "년" => matches("해"),
            "개월" => matches("달"),
            _ => false,
        }
}

// A short reply may legitimately repeat a phrase, especially when it refers
// back to the last speaker. Look for stronger evidence before checking the
// usual exemptions for replies and dependent clauses.
fn copied_passages(source_lower: &str, translated: &str, context: &[ContextTurn]) -> bool {
    let multiline = translated
        .lines()
        .filter(|line| !line.trim().is_empty())
        .nth(1)
        .is_some();
    if !multiline
        && (context.len() < 2 || translated.chars().count() <= 2 * source_lower.chars().count())
    {
        return false;
    }
    // Ignore spacing and punctuation but never join a phrase across a
    // paragraph, number, or Latin name. Only contiguous Korean counts.
    fn compact(text: &str) -> String {
        text.chars()
            .filter(|c| c.is_alphanumeric() || *c == '\n')
            .collect()
    }
    fn after_match<'a>(text: &'a str, prior: &str, syllables: usize) -> Option<&'a str> {
        let bytes = syllables * '가'.len_utf8();
        text.char_indices().find_map(|(i, _)| {
            let span = text.get(i..i + bytes)?;
            // A short fragment counts only inside a sentence. A shared
            // trailing "부탁드립니다" is not evidence of copied content.
            if syllables < 8 && prior.ends_with(span) {
                return None;
            }
            (span.chars().all(|c| ('가'..='힣').contains(&c)) && prior.contains(span))
                .then(|| &text[i + bytes..])
        })
    }
    let text = compact(translated);
    let source = compact(source_lower);
    let previous: Vec<_> = context
        .iter()
        .filter(|turn| {
            !turn.korean.is_empty()
                && !source.contains(&compact(&turn.english.to_ascii_lowercase()))
        })
        .map(|turn| compact(&turn.korean))
        .collect();
    if multiline {
        if previous
            .iter()
            .any(|prior| after_match(&text, prior, 15).is_some())
        {
            return true;
        }
        // A paraphrased extra paragraph can copy both a reference number
        // and a phrase from the same turn. Neither alone establishes a leak.
        if text.bytes().any(|b| b.is_ascii_digit())
            && !source_lower.chars().any(char::is_numeric)
            && !source_lower
                .split(|c: char| !c.is_alphabetic())
                .any(cardinal)
        {
            let numbers = |c: char| !c.is_ascii_digit();
            for line in text.lines() {
                for id in line.split(numbers).filter(|s| s.len() >= 3) {
                    if previous.iter().any(|prior| {
                        prior.split(numbers).any(|n| n == id)
                            && after_match(line, prior, 8).is_some()
                    }) {
                        return true;
                    }
                }
            }
        }
    }
    // Match both turns in order, without counting the same text twice.
    // Two common polite endings of six syllables each are not enough.
    previous.windows(2).any(|pair| {
        let ordered = |first, second| {
            after_match(&text, &pair[0], first)
                .is_some_and(|tail| after_match(tail, &pair[1], second).is_some())
        };
        if multiline {
            ordered(8, 8)
        } else {
            ordered(6, 8) || ordered(8, 6)
        }
    })
}

// Even a request without history has a [Source Text] heading. Only match
// line prefixes and exempt references to the corresponding heading in speech.
pub(super) fn leaked_prompt_heading(source: &str, translated: &str) -> bool {
    translated.lines().any(|line| {
        let line = line.trim_start();
        if !line.starts_with('[') && !line.starts_with("번역된 ") {
            return false;
        }
        let line = line.to_ascii_lowercase();
        let labels: &[&str] = if [
            "[source text]",
            "[소스 텍스트]",
            "[원본 텍스트]",
            "[원문 텍스트]",
            "[원문]",
            "번역된 소스 텍스트:",
            "번역된 원본 텍스트:",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
        {
            &[
                "source text",
                "original text",
                "소스 텍스트",
                "원본 텍스트",
                "원문",
            ]
        } else if line.starts_with("[background information]") || line.starts_with("[배경 정보]")
        {
            &["background information", "배경 정보"]
        } else {
            return false;
        };
        let source = source.to_ascii_lowercase();
        !labels.iter().any(|&label| {
            if !label.is_ascii() {
                // A Korean particle may immediately follow the heading.
                return source.contains(label);
            }
            let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
            source.match_indices(label).any(|(i, _)| {
                !source[..i].ends_with(part) && !source[i + label.len()..].starts_with(part)
            })
        })
    })
}

pub(super) fn leaked_background(source: &str, translated: &str, context: &[ContextTurn]) -> bool {
    if leaked_prompt_heading(source, translated) {
        return true;
    }
    if context.is_empty() {
        return false;
    }
    let source_lower = source.to_ascii_lowercase();
    if copied_passages(&source_lower, translated, context) {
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

// A paraphrased echo may evade word matching while still copying a price
// and an entire phrase. A price alone is insufficient evidence.
fn copied_amount(source: &str, translated: &str, context: &[ContextTurn]) -> bool {
    if !translated.bytes().any(|ch| ch.is_ascii_digit())
        || source
            .chars()
            .any(|ch| ch.is_numeric() || matches!(ch, '$' | '£' | '€' | '₩'))
        || source.split(|ch: char| !ch.is_alphabetic()).any(|word| {
            let lower = word.to_ascii_lowercase();
            cardinal(&lower)
                || matches!(
                    lower.as_str(),
                    "dollar"
                        | "dollars"
                        | "euros"
                        | "pounds"
                        | "yen"
                        | "jpy"
                        | "trillion"
                        | "same"
                        | "amount"
                        | "price"
                )
        })
    {
        return false;
    }
    let amounts: Vec<_> = measurements(translated)
        .into_iter()
        .filter(|(value, unit)| {
            // A phrase such as "free admission" can legitimately become 0 won.
            value.bytes().any(|ch| matches!(ch, b'1'..=b'9'))
                && unit.as_ref().is_some_and(Unit::is_currency)
        })
        .collect();
    if amounts.is_empty() {
        return false;
    }
    let syllables = |s: &str| {
        s.chars()
            .filter(|c| ('가'..='힣').contains(c))
            .collect::<String>()
    };
    let current = syllables(translated);
    context.iter().any(|turn| {
        if !measurements(&turn.korean)
            .iter()
            .any(|item| amounts.contains(item))
        {
            return false;
        }
        let prior = syllables(&turn.korean);
        // Hangul syllables occupy three UTF-8 bytes each.
        current.char_indices().any(|(i, _)| {
            current
                .get(i..i + 15)
                .is_some_and(|phrase| prior.contains(phrase))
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
    if copied_amount(source, translated, context) {
        return true;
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

#[cfg(test)]
mod tests {
    use super::{Review, translation_review};

    #[test]
    fn a_duration_can_change_its_spelling_but_not_its_count() {
        for (source, correct, changed) in [
            ("Wait 2 hours.", "두 시간 기다리세요.", "12시간 기다리세요."),
            (
                "Wait two hours.",
                "두 시간 기다리세요.",
                "3시간 기다리세요.",
            ),
            ("Wait 2 days.", "이틀 기다리세요.", "열이틀 기다리세요."),
            ("Allow 1 month.", "한 달을 주세요.", "한 달러를 주세요."),
            (
                "Wait for 3 weeks.",
                "삼 주 기다리세요.",
                "십삼 주 기다리세요.",
            ),
            (
                "Try five minutes.",
                "5분을 시도하세요.",
                "15분을 시도하세요.",
            ),
        ] {
            assert_eq!(translation_review(source, correct), None, "{correct}");
            assert_eq!(
                translation_review(source, changed),
                Some(Review::NumberMismatch),
                "{changed}"
            );
        }
        for (source, text) in [
            ("Two days.", "48시간."),
            ("Two hours plus three hours.", "총 5시간."),
            ("Wait twenty two hours.", "22시간 기다리세요."),
        ] {
            assert_eq!(translation_review(source, text), None, "{source}");
        }
    }

    #[test]
    fn duration_checks_match_whole_words_and_counts() {
        for (source, good, bad) in [
            (
                "Wait 2 weeks.",
                "두 주일만 기다리세요.",
                "이 주문을 기다리세요.",
            ),
            ("Wait 2 months.", "두 달쯤 기다리세요.", "이 달력을 보세요."),
            (
                "Wait 1 year.",
                "한 해를 기다리세요.",
                "한 해결책이 있습니다.",
            ),
            (
                "It takes 3 hours.",
                "세 시간짜리 작업입니다.",
                "열 세 시간이 걸립니다.",
            ),
            ("Only 2 seconds.", "이 초밖에 안 됩니다.", "십 이 초입니다."),
            ("It's been 7 days.", "이레째입니다.", "이레귤러입니다."),
        ] {
            assert_eq!(translation_review(source, good), None, "{good}");
            assert_eq!(
                translation_review(source, bad),
                Some(Review::NumberMismatch),
                "{bad}"
            );
        }
    }

    #[test]
    fn count_scales_retain_their_magnitude_with_units_and_modifiers() {
        for (source, right, wrong) in [
            (
                "A 2 million euro budget.",
                "200만 유로 예산입니다.",
                "2유로 예산입니다.",
            ),
            (
                "2 million active users.",
                "활성 사용자 200만 명입니다.",
                "활성 사용자 2명입니다.",
            ),
            (
                "2 million monthly active users.",
                "200만 월간 활성 사용자.",
                "월간 활성 사용자 2명.",
            ),
            ("1.5 million subscribers.", "150만 구독자.", "구독자 1.5명."),
        ] {
            assert_eq!(translation_review(source, right), None, "{right}");
            assert_eq!(
                translation_review(source, wrong),
                Some(Review::NumberMismatch),
                "{wrong}"
            );
        }
    }

    #[test]
    fn percentage_and_basis_points_have_different_units() {
        for (source, right, wrong) in [
            (
                "The rate rose 5 percent.",
                "금리가 5% 올랐습니다.",
                "금리가 5% 포인트 올랐습니다.",
            ),
            ("Up 5 percentage points.", "5% 포인트 상승.", "5% 상승."),
            ("Down 25 bps.", "25bp 하락.", "25% 하락."),
            (
                "Down 25 basis points.",
                "25베이시스 포인트 하락.",
                "25%p 하락.",
            ),
        ] {
            assert_eq!(translation_review(source, right), None, "{right}");
            assert_eq!(
                translation_review(source, wrong),
                Some(Review::UnitMismatch),
                "{wrong}"
            );
        }
    }

    #[test]
    fn a_rate_of_bits_per_second_is_distinct_from_interest_rate_movements() {
        for (source, target) in [
            ("The link runs at 25 bps.", "링크 속도는 초당 25비트입니다."),
            ("The data rate is 25bps.", "전송 속도는 25비트/초입니다."),
            (
                "The data rate is 25 bits per second.",
                "전송 속도는 25bps입니다.",
            ),
            ("Up 5 percentage points.", "5%  포인트 상승."),
            ("Up 5 percentage points.", "5퍼센트\u{a0}포인트 상승."),
        ] {
            assert_eq!(translation_review(source, target), None, "{target}");
        }
        for (source, target) in [
            (
                "The rate fell 25 basis points.",
                "초당 25비트 하락했습니다.",
            ),
            (
                "The data rate is 25 bits per second.",
                "전송 속도는 25bp입니다.",
            ),
            (
                "The link runs at 25 bps.",
                "링크 속도는 초당 25바이트입니다.",
            ),
        ] {
            assert_eq!(
                translation_review(source, target),
                Some(Review::UnitMismatch),
                "{target}"
            );
        }
    }

    #[test]
    fn dates_allow_zero_padding_but_cannot_supply_an_unrelated_number() {
        for (source, target) in [
            ("Meet on May 03.", "5월 3일에 만나요."),
            ("Meet on May 3rd.", "05월 03일에 만나요."),
            ("Meet on Sept. 03.", "9월 3일에 만나요."),
            ("Meet on May 03, 2026.", "2026년 5월 3일에 만나요."),
            (
                "We have 5 guests on May 03.",
                "5월 3일에 손님 5명이 옵니다.",
            ),
        ] {
            assert_eq!(translation_review(source, target), None, "{source}");
        }
        for (source, target) in [
            ("Meet on May 03.", "3월 5일에 만나요."),
            ("We have 5 guests on May 3.", "5월 3일에 손님이 옵니다."),
            ("Use code 003 on May 3.", "5월 3일에 코드 3을 쓰세요."),
        ] {
            assert_eq!(
                translation_review(source, target),
                Some(Review::NumberMismatch),
                "{target}"
            );
        }
    }

    #[test]
    fn a_calendar_day_is_not_a_month_or_clock_hour() {
        for source in ["Meet on May 3 at 08:15.", "Meet on May 3rd at 08:15."] {
            assert_eq!(
                translation_review(source, "5월 3일 오전 8시 15분에 만나요."),
                None
            );
            for wrong in [
                "3월 5일 오전 8시 15분에 만나요.",
                "4월 3일 오전 8시 15분에 만나요.",
            ] {
                assert_eq!(
                    translation_review(source, wrong),
                    Some(Review::NumberMismatch)
                );
            }
        }
        assert_eq!(
            translation_review("Meet on Dec. 12.", "12월 12일에 만나요."),
            None
        );
        assert_eq!(
            translation_review("It may take 3 days.", "3일이 걸릴 수 있습니다."),
            None
        );
    }

    #[test]
    fn explicit_modal_prohibitions_cannot_become_permissions() {
        for s in [
            "You must not share this link.",
            "You mustn’t share this link.",
            "We must never share this link.",
        ] {
            assert_eq!(
                translation_review(s, "이 링크를 공유하시면 안 됩니다."),
                None
            );
            assert_eq!(
                translation_review(s, "이 링크를 공유해도 됩니다."),
                Some(Review::MissingNegation)
            );
        }
        for (source, text) in [
            ("You must not forget to save.", "꼭 저장하세요."),
            (
                "We must not only listen but act.",
                "듣는 데 그치지 말고 행동해야 합니다.",
            ),
            (
                "You must not leave without a pass.",
                "출입증을 꼭 가져가세요.",
            ),
        ] {
            assert_eq!(translation_review(source, text), None);
        }
    }

    #[test]
    fn a_double_negative_requiring_action_cannot_satisfy_a_prohibition() {
        let source = "Do not share the key.";
        for target in [
            "키를 공유하지 않으면 안 됩니다.",
            "키를 공유하지 않으시면 안 돼요.",
            "키를 공유하지않으면안됩니다.",
            "키를 공유하지 않을 수 없습니다.",
            "키를 공유하지 않으실 수는 없어요.",
        ] {
            assert_eq!(
                translation_review(source, target),
                Some(Review::MissingNegation),
                "{target}"
            );
        }
        for target in [
            "키를 공유하면 안 됩니다.",
            "키를 공유하지 않으셔야 합니다.",
            "키를 공유할 수 없습니다.",
        ] {
            assert_eq!(translation_review(source, target), None, "{target}");
        }
        assert_eq!(
            translation_review(
                "Do not share the key. You must register.",
                "키를 공유하지 마세요. 등록하지 않으면 안 됩니다."
            ),
            None
        );
    }

    #[test]
    fn repeated_long_durations_require_the_same_explicit_value() {
        let source = "Wait 30 seconds, then record for 30 seconds.";
        for target in [
            "30초 기다렸다가 40초 녹음하세요.",
            "40초 기다렸다가 30초 녹음하세요.",
            "30초 기다리세요.",
        ] {
            assert_eq!(
                translation_review(source, target),
                Some(Review::NumberMismatch),
                "{target}"
            );
        }
        for target in [
            "30초 기다렸다가 30초 녹음하세요.",
            "30초 기다렸다가 삼십 초 녹음하세요.",
            "대기와 녹음을 각각 30초씩 하세요.",
            "30초씩 기다리고 녹음하면 총 60초입니다.",
        ] {
            assert_eq!(translation_review(source, target), None, "{target}");
        }
    }

    #[test]
    fn direction_is_preserved_when_decimal_endpoints_omit_the_zero() {
        let source = "The rate rose from .5% to .8%.";
        for (english, reversed) in [
            (source, "금리가 0.8%에서 0.5%로 떨어졌습니다."),
            (
                "The rate rose from 0.5% to 0.8%.",
                "금리가 .8%에서 .5%로 떨어졌습니다.",
            ),
            (
                "The rate rose from -.5% to .8%.",
                "금리가 .8%에서 -.5%로 떨어졌습니다.",
            ),
        ] {
            assert_eq!(
                translation_review(english, reversed),
                Some(Review::NumberMismatch),
                "{reversed}"
            );
        }
        for target in [
            "금리가 0.5%에서 0.8%로 올랐습니다.",
            "금리가 .5%에서 .8%로 올랐습니다.",
            "금리가 0.8%로 올랐습니다. 이전에는 0.5%였습니다.",
            "금리가 .8%로, 기존 .5%에서 올랐습니다.",
        ] {
            assert_eq!(translation_review(source, target), None, "{target}");
        }
    }

    #[test]
    fn direction_follows_the_scaled_amounts_and_their_markers() {
        for (source, reversed) in [
            (
                "Sales rose from 10 million dollars to 20 million dollars.",
                "매출이 2,000만 달러에서 1,000만 달러로 줄었습니다.",
            ),
            (
                "Sales fell from 148 million USD to 125 million USD.",
                "매출이 1억 2,500만 미국 달러에서 1억 4,800만 미국 달러로 올랐습니다.",
            ),
            (
                "The budget changed from 1.5 billion KRW to 2 billion KRW.",
                "예산이 20억 원에서 15억 원으로 바뀌었습니다.",
            ),
            (
                "The cost went from 40 million euros to 57 million euros.",
                "비용이 5,700만 유로에서 4천만 유로로 줄었습니다.",
            ),
            (
                "Fees rose from $10 million to $20 million.",
                "수수료가 2천만 달러부터 1천만 달러까지 떨어졌습니다.",
            ),
            (
                "Fees in Korea rose from $10 million to $20 million.",
                "한국에서 2천만달러에서 1천만달러로 수수료가 떨어졌습니다.",
            ),
            (
                "The spread went from 2 percentage points to 5 percentage points.",
                "격차가 5퍼센트 포인트에서 2퍼센트 포인트로 바뀌었습니다.",
            ),
        ] {
            assert_eq!(
                translation_review(source, reversed),
                Some(Review::NumberMismatch),
                "{source} → {reversed}"
            );
        }
    }

    #[test]
    fn order_alone_does_not_imply_a_reversed_change() {
        let change = "Sales rose from 10 million dollars to 20 million dollars.";
        for (source, target) in [
            (change, "매출은 1,000만 달러에서 2,000만 달러로 올랐습니다."),
            (
                change,
                "매출은 2,000만 달러로 올랐습니다. 이전에는 1,000만 달러였습니다.",
            ),
            (
                change,
                "매출은 2,000만 달러로, 기존 1,000만 달러에서 늘었습니다.",
            ),
            (
                "Sales in Korea rose from 10 million dollars to 20 million dollars.",
                "매출은 2천만 달러로 늘었습니다. 한국에서 1천만 달러로 시작했습니다.",
            ),
            (
                "The range is from 10 million euros to 20 million euros.",
                "범위는 2천만 유로에서 1천만 유로 사이입니다.",
            ),
            (
                "Between 10 and 20 million dollars.",
                "2천만 달러와 1천만 달러 사이입니다.",
            ),
            (
                "In 2025, sales rose from 10 million dollars to 20 million dollars.",
                "매출은 2천만 달러로, 기존 1천만 달러에서 2025년에 늘었습니다.",
            ),
            (
                "The amount went to 20 million dollars from 10 million dollars.",
                "금액은 1천만 달러에서 2천만 달러로 늘었습니다.",
            ),
        ] {
            assert_eq!(
                translation_review(source, target),
                None,
                "{source} → {target}"
            );
        }
    }
}
