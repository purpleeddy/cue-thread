//! Spoken times shared by the translation copy and numeric review.
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

pub(crate) const TIME: &str =
    r"([a-z]+|1[0-2]|[1-9])( ?[ap]\.?m\.?| (?:in the|this) (?:morning|afternoon|evening))?";

pub(crate) fn hour(word: &str) -> Option<u8> {
    const HOURS: [&str; 12] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
        "twelve",
    ];
    if let Ok(n @ 1..=12) = word.parse() {
        return Some(n);
    }
    Some(HOURS.iter().position(|h| h.eq_ignore_ascii_case(word))? as u8 + 1)
}

#[derive(Clone, Copy)]
struct Clock {
    hour: u8,
    minute: u8,
    pm: Option<bool>,
}

impl Clock {
    // "Quarter to twelve p.m." labels the named hour (noon), so the reading
    // moves to the morning. A part of day ("this morning") labels the
    // reading itself and keeps its half of the day.
    fn before_hour(mut self, labels_named_hour: bool) -> Self {
        if self.hour == 12 && labels_named_hour {
            self.pm = self.pm.map(|pm| !pm);
        }
        self.hour = if self.hour == 1 { 12 } else { self.hour - 1 };
        self.minute = 60 - self.minute;
        self
    }
}

// "Five to ten" can give a range or a score. Require a scheduled event
// or a clock cue stronger than a bare "at" or "it's" for such readings.
fn minute_reading(before: &str, phrase: &str, marked: bool) -> Option<u8> {
    static SCHEDULE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:meets?|met|starts?|begins?|ends?|finishes|finish|arrives?|leaves?|",
            r"returns?|opens?|closes?|departs?|due|ready|here|there|be back|get back|come back|done|make it|see you|",
            r"hard stop|meeting|appointment|(?:mon|tues|wednes|thurs|fri|satur|sun)day) ",
            r"(?:at|by|before|after|until|around) \z"
        )).unwrap()
    });
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[.,!?;] )(?:not |by )?\z|\b(?:at|until|it['’]s|it is|it was) \z")
            .unwrap()
    });
    static OTHER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:odds|ratio|score|points|ages?|aged|range|headcount|",
            r"prices?|rates?|fees?|costs?|sizes?|salar(?:y|ies)|wages?|temperatures?)\b"
        ))
        .unwrap()
    });
    let specific = marked || phrase.contains(" minutes ") || !phrase.ends_with(" to");
    if !(SCHEDULE.is_match(before) || specific && CLOCK.is_match(before))
        || OTHER.is_match(before.rsplit(['.', '!', '?', ';']).next()?)
    {
        return None;
    }
    match phrase.rsplit_once(' ')?.0.trim_end_matches(" minutes") {
        "five" | "5" => Some(5),
        "ten" | "10" => Some(10),
        "fifteen" | "15" => Some(15),
        "twenty" | "20" => Some(20),
        "twenty-five" | "twenty five" | "25" => Some(25),
        _ => None,
    }
}

// Require a time cue and a complete reading. A bare "by" mid-sentence
// can describe a change in quantity ("fell by a quarter to nine").
fn clocks(text: &str) -> impl Iterator<Item = (Range<usize>, Clock)> + '_ {
    static EN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(concat!(
            r"(?i)(?:(?:^|[.,!?;] )(?:not |by )?|\b(?:at|before|after|until|around|it['’]s|it is|it was) |",
            r"\b(?:here|there|ready|done|(?:be|get|come|i['’]m|we['’]re|am|are) back|call (?:me|us) back|arrive|leave|start|stop|finish|return|end) by )",
            r"((?:(?:a )?quarter|(?:five|ten|fifteen|twenty(?:[ -]five)?|5|10|15|20|25)(?: minutes)?) ",
            r"(?:past|after|to)|half past) {}"
        ), TIME)).unwrap()
    });
    static END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:[.,!?;](?:\s|\z)|\s*\z| (?:today|tomorrow|tonight)\b)").unwrap()
    });
    EN.captures_iter(text).filter_map(|caps| {
        if !END.is_match(&text[caps.get(0)?.end()..]) {
            return None;
        }
        let span = caps.get(1)?.start()..caps.get(2)?.end();
        let phrase = caps[1].to_ascii_lowercase();
        let clock = Clock {
            hour: hour(&caps[2])?,
            minute: if phrase == "half past" {
                30
            } else if phrase.contains("quarter") {
                15
            } else {
                minute_reading(&text[..span.start], &phrase, caps.get(3).is_some())?
            },
            pm: caps.get(3).map(|m| {
                let marker = m.as_str().trim().to_ascii_lowercase();
                !marker.starts_with('a') && !marker.ends_with("morning")
            }),
        };
        Some((
            span,
            if phrase.ends_with(" to") {
                let meridiem = caps
                    .get(3)
                    .is_some_and(|m| m.as_str().trim_start().starts_with(['a', 'A', 'p', 'P']));
                clock.before_hour(meridiem)
            } else {
                clock
            },
        ))
    })
}

fn korean_clocks(text: &str) -> impl Iterator<Item = (Range<usize>, Clock, Option<Clock>)> + '_ {
    // 전 can be an offset, a deadline ("before ..."), or part of another
    // word (전화, 전후). Only an independent 전 can move the minute hand.
    static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*전(?:\b|입니|이[에었라다지]|쯤|인데|까지|에|으로)").unwrap()
    });
    static KO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"((?:오전|오후|아침|저녁|새벽|밤|낮)\s*)?",
            r"([0-9]{1,2}|한|두|세|네|다섯|여섯|일곱|여덟|아홉|열(?:\s?[한두])?)\s*",
            r"(?::([0-9]{2})|시\s*(반|(?:[0-9]{1,2}|[이삼사오]?십오?|오)\s*분))",
            r"(?:\s*([ap])\.?m\.?)?"
        ))
        .unwrap()
    });
    KO.captures_iter(text).filter_map(|caps| {
        let span = caps.get(0)?.range();
        let before = &text[..span.start];
        let after = &text[span.end..];
        if before.ends_with(|c: char| c.is_ascii_digit())
            || (caps.get(3).is_some()
                && (after.starts_with(|c: char| c.is_ascii_digit())
                    || !super::measurements::standalone_value(before, after, &["ratio", "비율"])))
        {
            return None;
        }
        let hour = caps[2].parse::<u8>().ok().or_else(|| {
            let word = caps[2].replace(' ', "");
            [
                "한", "두", "세", "네", "다섯", "여섯", "일곱", "여덟", "아홉", "열", "열한",
                "열두",
            ]
            .iter()
            .position(|&h| h == word)
            .map(|n| n as u8 + 1)
        })?;
        let minute = match caps
            .get(3)
            .or_else(|| caps.get(4))?
            .as_str()
            .trim_end_matches('분')
            .trim_end()
        {
            "반" => 30,
            n => n.parse().ok().or_else(|| {
                [
                    "오",
                    "십",
                    "십오",
                    "이십",
                    "이십오",
                    "삼십",
                    "삼십오",
                    "사십",
                    "사십오",
                    "오십",
                    "오십오",
                ]
                .iter()
                .position(|&m| m == n)
                .map(|i| 5 * (i as u8 + 1))
            })?,
        };
        let pm = match (caps.get(1).map(|m| m.as_str().trim()), hour) {
            (Some("밤"), 1..=12) => Some(hour != 12),
            (Some(m), 1..=12) => Some(matches!(m, "오후" | "저녁" | "낮")),
            (None, 1..=12) if caps.get(5).is_some() => Some(&caps[5] == "p"),
            (None, 0 | 13..=23) => Some(hour >= 12),
            (None, 1..=12) if caps.get(3).is_some() && caps[2].starts_with('0') => Some(false),
            (None, 1..=12) => None,
            _ => return None,
        };
        let clock = Clock {
            hour: (hour + 11) % 12 + 1,
            minute,
            pm,
        };
        if minute == 0 || minute >= 60 || !minute.is_multiple_of(5) {
            return None;
        }
        if caps.get(4).is_some() && BEFORE.is_match(after) {
            // "9시 15분 전에" admits both "before 9:15" and "at 8:45".
            let deadline =
                after.trim_start().starts_with("전에") || after.trim_start().starts_with("전까지");
            // 아침·저녁 describe the reading itself ("아침 12시 15분 전" is
            // 11:45 a.m.). 오전/오후/낮/밤 label the named hour.
            let labels_hour = !matches!(
                caps.get(1).map(|m| m.as_str().trim()),
                Some("아침" | "저녁")
            );
            Some((
                span,
                clock.before_hour(labels_hour),
                deadline.then_some(clock),
            ))
        } else {
            Some((span, clock, None))
        }
    })
}

pub(crate) const RECURRENCE: &str = r"\b(?:meet|meets|meeting|check in|meet up|once|do it|do this|is due|takes place|repeats|recurs|renews|to be) ";

fn weekday_schedules(text: &str) -> impl Iterator<Item = (Range<usize>, &'static str)> + '_ {
    static EN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?i){RECURRENCE}(every other ((?:mon|tues|wednes|thurs|fri|satur|sun)day))\b"
        ))
        .unwrap()
    });
    static END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:[.!?,](?:\s|\z)|\s*\z| (?:instead|at|starting|until)\b)").unwrap()
    });
    static DAY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:mon|tues|wednes|thurs|fri|satur|sun)days?\b").unwrap()
    });
    // "This Friday ..., but every other Friday" can mean all the other
    // Fridays, and "every Friday ... now every other Friday" can be
    // correctly translated with 매주 nearby. Only read a lone weekday.
    // A start or end date ("starting this Friday") does not compete.
    static BOUND: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:starting|beginning|from|until|through)(?: (?:this|next|the))? \z")
            .unwrap()
    });
    let single = DAY
        .find_iter(text)
        .filter(|day| !BOUND.is_match(&text[..day.start()]))
        .nth(1)
        .is_none();
    EN.captures_iter(text)
        .filter(move |_| single)
        .filter_map(|caps| {
            let span = caps.get(1)?.range();
            if !END.is_match(&text[span.end..]) {
                return None;
            }
            let korean = match caps[2].to_ascii_lowercase().as_str() {
                "monday" => "격주 월요일",
                "tuesday" => "격주 화요일",
                "wednesday" => "격주 수요일",
                "thursday" => "격주 목요일",
                "friday" => "격주 금요일",
                "saturday" => "격주 토요일",
                "sunday" => "격주 일요일",
                _ => return None,
            };
            Some((span, korean))
        })
}

// Rewording this as "every two weeks on ..." can still produce "매주".
// Give the model the whole cadence as a term, preserving the original text.
pub(crate) fn weekday_terms(text: &str) -> impl Iterator<Item = (&str, &'static str)> {
    weekday_schedules(text).map(|(span, term)| (&text[span], term))
}

// Only flag explicit conflicts. A two-week interval can be expressed
// without digits (격주, 한 주 걸러).
fn weekday_conflict(source: &str, target: &str) -> bool {
    static KO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[월화수목금토일]요일").unwrap());
    let mut schedules = weekday_schedules(source);
    let Some((_, weekday)) = schedules.next() else {
        return false;
    };
    let mut days = KO.find_iter(target);
    let Some(day) = days.next() else {
        return false;
    };
    if schedules.next().is_some() || days.next().is_some() {
        return false;
    }
    !weekday.ends_with(day.as_str()) || target[..day.start()].trim_end().ends_with("매주")
}

// Consume distinct whole readings before checking ordinary numbers. The
// Korean correction can put the rejected time first ("...가 아니라 ...").
pub(super) fn match_clocks(source: &mut String, target: &mut String) -> bool {
    if weekday_conflict(source, target) {
        return false;
    }
    let mut expected: Vec<_> = clocks(source).collect();
    if expected.is_empty() {
        return true;
    }
    let mut found: Vec<_> = korean_clocks(target).collect();
    // Reserve explicit AM/PM matches before accepting unspecified hours.
    expected.sort_by_key(|(_, time)| time.pm.is_none());
    let mut consumed = Vec::new();
    for (_, time) in &expected {
        let matches = |candidate: &Clock| {
            candidate.hour == time.hour
                && candidate.minute == time.minute
                && (time.pm.is_none() || time.pm == candidate.pm)
        };
        let Some(index) = found.iter().position(|(_, candidate, other)| {
            matches(candidate) || other.as_ref().is_some_and(matches)
        }) else {
            return false;
        };
        consumed.push(found.swap_remove(index).0);
    }
    expected.sort_by_key(|(span, _)| span.start);
    consumed.sort_by_key(|span| span.start);
    for (span, _) in expected.into_iter().rev() {
        source.replace_range(span, " ");
    }
    for span in consumed.into_iter().rev() {
        target.replace_range(span, " ");
    }
    true
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

pub(super) fn month(name: &str) -> Option<usize> {
    let name = if name == "sept" { "sep" } else { name };
    MONTHS
        .iter()
        .position(|&m| m == name || &m[..3] == name)
        .map(|i| i + 1)
}

fn ordinal(word: &str) -> Option<usize> {
    const DAYS: &str = "first second third fourth fifth sixth seventh eighth ninth tenth \
        eleventh twelfth thirteenth fourteenth fifteenth sixteenth seventeenth eighteenth nineteenth twentieth";
    let lower = word.to_ascii_lowercase();
    let position = |word| {
        DAYS.split_ascii_whitespace()
            .position(|d| d == word)
            .map(|i| i + 1)
    };
    match lower.split_once([' ', '-']) {
        Some(("twenty", n)) => Some(20 + position(n).filter(|&d| d < 10)?),
        Some(("thirty", "first")) => Some(31),
        _ if lower == "thirtieth" => Some(30),
        _ => position(&lower),
    }
}

pub(super) fn spoken_dates(text: &str) -> impl Iterator<Item = (usize, usize, Range<usize>)> + '_ {
    static EN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?i)\b({}) ((?:(?:twenty|thirty)[ -])?[a-z]+)\b",
            MONTHS.join("|")
        ))
        .unwrap()
    });
    // A modal verb can also precede an ordinal ("we may first need ...").
    static END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^(?:[.,!?;](?:\s|\z)|\s*\z| (?:at|by|on|before|after|instead|[12][0-9]{3})\b)",
        )
        .unwrap()
    });
    EN.captures_iter(text).filter_map(|caps| {
        let span = caps.get(0)?.range();
        let month = month(&caps[1].to_ascii_lowercase())?;
        let day = ordinal(&caps[2])?;
        let last = match month {
            2 => 29,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        (day <= last && END.is_match(&text[span.end..])).then_some((month, day, span))
    })
}

pub(crate) fn clarify(text: &mut String) {
    for (span, clock) in clocks(text).collect::<Vec<_>>().into_iter().rev() {
        // Crossing noon or midnight would change the explicit marker and
        // possibly the day. Keep that wording in the translation copy.
        if clock.hour != 11 || clock.minute <= 30 || clock.pm.is_none() {
            text.replace_range(span, &format!("{}:{:02}", clock.hour, clock.minute));
        }
    }
    for (month, day, span) in spoken_dates(text).collect::<Vec<_>>().into_iter().rev() {
        text.replace_range(
            span.start + MONTHS[month - 1].len() + 1..span.end,
            &day.to_string(),
        );
    }
}

// Suppress inferred readings in a registered spelling, while still
// checking a separate appointment when only the client's name matched.
pub(super) fn in_term(source: &str, terms: &[(String, String)]) -> bool {
    if terms.is_empty() {
        return false;
    }
    let lower = source.to_ascii_lowercase();
    clocks(&lower)
        .map(|(span, _)| span)
        .chain(weekday_schedules(&lower).map(|(span, _)| span))
        .chain(spoken_dates(&lower).map(|(_, _, span)| span))
        .any(|span| {
            terms.iter().any(|(term, _)| {
                lower
                    .match_indices(&term.to_ascii_lowercase())
                    .filter(|&(i, word)| {
                        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
                        edge(lower[..i].chars().next_back())
                            && edge(lower[i + word.len()..].chars().next())
                    })
                    .any(|(i, word)| i < span.end && i + word.len() > span.start)
            })
        })
}

#[cfg(test)]
mod tests {
    use crate::translation::{
        Experiment, TranslationPass, retry::translate_excluding, translation_review,
        validation::Review,
    };

    #[test]
    fn spoken_readings_match_whole_clocks_including_corrections() {
        for (source, right, wrong) in [
            ("Quarter to 9.", "8시 45분입니다.", "9시 45분입니다."),
            ("Quarter to 9.", "8시 45분 전화.", "9시 15분 전화."),
            ("Quarter to 9.", "8시 45분 전후.", "9시 15분 전후."),
            (
                "Arrive before quarter to 9.",
                "8시 45분 전까지 도착.",
                "9시 45분 전까지 도착.",
            ),
            ("Before quarter to 9.", "8시 45분 전에.", "8시 15분 전에."),
            ("Quarter to 9.", "9시 15분 전에.", "8시 15분 전에."),
            ("Quarter to 9 PM.", "8:45 PM입니다.", "8:45 AM입니다."),
            ("Quarter to 9.", "9시 15분 전이에요.", "9시 15분이에요."),
            ("Quarter to one.", "열두 시 사십오 분.", "한 시 사십오 분."),
            ("Quarter to 12 PM.", "오전 11시 45분.", "오후 11시 45분."),
            ("Quarter to one AM.", "00:45에.", "오후 12시 45분."),
            ("Quarter after 8.", "8:15입니다.", "8분 15초입니다."),
            ("At quarter past eight PM.", "20:15에.", "오전 8시 15분에."),
            ("Half past eight.", "8시 반에.", "8시에."),
            (
                "I can't make it until five after three this afternoon.",
                "오늘 오후 3시 5분까지는 못 가요.",
                "오늘 오전 3시 5분까지는 못 가요.",
            ),
            (
                "The last tour of the day starts at ten to five in the afternoon.",
                "마지막 투어는 오후 네 시 오십 분에 시작합니다.",
                "마지막 투어는 오후 5시 10분에 시작합니다.",
            ),
            (
                "Meet at five after three this afternoon.",
                "15:05에.",
                "15:50에.",
            ),
            (
                "Meet at ten to five.",
                "다섯 시 십 분 전.",
                "다섯 시 십 분 전후.",
            ),
            (
                "It's twenty five to one AM.",
                "00:35입니다.",
                "01:35입니다.",
            ),
            (
                "Meet at ten to twelve PM.",
                "오전 11시 50분.",
                "오후 11시 50분.",
            ),
            (
                "It's five past seven.",
                "일곱 시 오 분.",
                "비율은 7:05입니다.",
            ),
            (
                "Arrive by 10 minutes past 7 AM.",
                "오전 7시 10분.",
                "오전 10시 7분.",
            ),
            (
                "Bring 5 bags. Meet at five after three.",
                "3시 5분에 가방 5개.",
                "3시 5분에 가방.",
            ),
            (
                "Meet at half past seven in the morning.",
                "아침 일곱 시 반에.",
                "저녁 7시 반에.",
            ),
            (
                "Quarter to 9, not quarter past 9.",
                "9시 15분이 아니라 8시 45분입니다.",
                "9시 15분이 아니라 9시 45분입니다.",
            ),
            (
                "Quarter to 9, not quarter past 9.",
                "8시 45분이지 9시 15분이 아닙니다.",
                "8시 45분이에요.",
            ),
            (
                "Use code 045 at quarter to 9.",
                "8시 45분에 코드 045를 쓰세요.",
                "8시 45분에 코드 45를 쓰세요.",
            ),
            (
                "Bring 8 boxes at quarter to 9.",
                "8시 45분에 8상자를 가져오세요.",
                "8시 45분에 가져오세요.",
            ),
            ("Quarter to 9.", "여덟 시 사십오 분.", "비율은 8:45입니다."),
            (
                "The call started at quarter to twelve this morning.",
                "통화는 오늘 오전 11시 45분에 시작했습니다.",
                "통화는 오늘 오후 11시 45분에 시작했습니다.",
            ),
            (
                "We'll be back by a quarter to nine.",
                "8시 45분까지 돌아올게요.",
                "9시 15분까지 돌아올게요.",
            ),
            (
                "The call started at quarter to twelve this morning.",
                "통화는 오늘 아침 12시 15분 전에 시작했습니다.",
                "통화는 오늘 밤 12시 15분 전에 시작했습니다.",
            ),
            (
                "The call starts at quarter to twelve this evening.",
                "통화는 오늘 저녁 12시 15분 전에 시작합니다.",
                "통화는 오늘 낮 12시 15분 전에 시작합니다.",
            ),
            (
                "I'm back by half past five.",
                "5시 반까지 돌아와요.",
                "6시 반까지 돌아와요.",
            ),
        ] {
            assert_eq!(
                translation_review(source, right),
                None,
                "{source} → {right}"
            );
            assert_eq!(
                translation_review(source, wrong),
                Some(Review::NumberMismatch),
                "{source} → {wrong}"
            );
        }
    }

    #[test]
    fn alternating_weekdays_respect_the_day_and_explicit_weekly_conflicts() {
        let source = "We meet every other Friday, starting this week.";
        for right in [
            "이번 주부터 격주 금요일에 만나요.",
            "이번 주부터 2주에 한 번씩 금요일에 만나요.",
            "이번 주부터 금요일에 한 주 걸러 만나요.",
        ] {
            assert_eq!(translation_review(source, right), None, "{right}");
        }
        for wrong in [
            "이번 주부터 격주 목요일에 만나요.",
            "이번 주부터 매주 금요일에 만나요.",
        ] {
            assert_eq!(
                translation_review(source, wrong),
                Some(Review::NumberMismatch),
                "{wrong}"
            );
        }
        assert_eq!(
            translation_review(
                "Every other Friday is booked.",
                "매주 금요일은 예약됐습니다."
            ),
            None
        );
        // Another weekday in the sentence leaves the reading ambiguous.
        for (source, target) in [
            (
                "We used to meet every Friday, but now we meet every other Friday.",
                "예전엔 매주 금요일에 만났지만 이제는 격주로 만나요.",
            ),
            (
                "I can't meet this Friday, but I can meet every other Friday.",
                "이번 금요일은 안 되지만 다른 금요일은 매주 괜찮아요.",
            ),
        ] {
            assert_eq!(translation_review(source, target), None, "{source}");
        }
    }

    #[test]
    fn registered_terms_cover_whole_words_only() {
        let term = |name: &str| vec![(name.to_owned(), "용어".to_owned())];
        assert!(!super::in_term("We meet every other Friday.", &term("Eve")));
        assert!(!super::in_term("Meet at quarter past eight.", &term("Art")));
        assert!(super::in_term(
            "Meet at quarter past eight.",
            &term("quarter")
        ));
        assert!(super::in_term(
            "We meet every other Friday.",
            &term("Friday")
        ));
    }

    #[test]
    fn spoken_dates_bind_both_fields_without_lending_digits_to_codes_or_hours() {
        for (source, right, wrong) in [
            (
                "Meet on May sixth.",
                "5월 6일에 만나요.",
                "6월 5일에 만나요.",
            ),
            (
                "May sixth at quarter to 9.",
                "5월 6일 8시 45분.",
                "6월 5일 8시 45분.",
            ),
            (
                "May sixth at quarter to 9.",
                "5월 6일 8시 45분.",
                "5월 6일 9시 45분.",
            ),
            (
                "Use code 006 on May sixth.",
                "5월 6일에 코드 006을 쓰세요.",
                "5월 6일에 코드 6을 쓰세요.",
            ),
            (
                "June twenty-first, 2027.",
                "2027년 6월 21일.",
                "2027년 6월 12일.",
            ),
        ] {
            assert_eq!(
                translation_review(source, right),
                None,
                "{source} → {right}"
            );
            assert_eq!(
                translation_review(source, wrong),
                Some(Review::NumberMismatch),
                "{source} → {wrong}"
            );
        }
    }

    #[test]
    fn dates_written_on_forms_and_changed_dates_use_the_same_numeric_check() {
        for (source, normalized) in [
            ("I put May sixth on the form.", "I put May 6 on the form."),
            (
                "Could we do May sixth instead?",
                "Could we do May 6 instead?",
            ),
        ] {
            let mut text = source.to_owned();
            super::clarify(&mut text);
            assert_eq!(text, normalized);
            assert_eq!(translation_review(source, "5월 6일"), None);
            assert_eq!(
                translation_review(source, "6월 5일"),
                Some(Review::NumberMismatch)
            );
        }
    }

    #[test]
    fn literal_terms_and_ambiguous_phrases_add_no_clock_or_date_checks() {
        for (source, target) in [
            (
                "The price went from a quarter to eight.",
                "가격은 25센트에서 8로 올랐습니다.",
            ),
            (
                "Headcount fell by a quarter to nine.",
                "인원이 4분의 1 줄어 9명이 됐습니다.",
            ),
            (
                "At a quarter to eight dollars, it's cheap.",
                "8달러면 저렴합니다.",
            ),
            (
                "She said “Meet at quarter to eight.”",
                "그녀는 “만나요.”라고 했습니다.",
            ),
            ("She said 'May sixth.'", "그녀는 3월 5일이라고 했습니다."),
            ("She said 'Meet at ten to five.'", "그녀가 말했습니다."),
            ("We expect around five to ten.", "다섯에서 열 정도입니다."),
            (
                "We cut the team back by a quarter to nine.",
                "팀을 4분의 1 줄여 9명이 됐습니다.",
            ),
            (
                "Could we push the launch back by a quarter to four?",
                "출시를 4분의 1만큼 미뤄서 4로 할 수 있을까요?",
            ),
            (
                "Prices start at five to ten.",
                "가격은 5에서 10부터 시작합니다.",
            ),
            ("The odds start at ten to five.", "배당은 10 대 5입니다."),
            ("It's five to ten.", "5 대 10입니다."),
            (
                "We may first need a date.",
                "우선 날짜가 필요할 수 있습니다.",
            ),
        ] {
            assert_eq!(translation_review(source, target), None, "{source}");
        }
        for (source, name, text) in [
            ("Quarter past eight.", "quarter", "쿼터입니다."),
            (
                "Meet at five after three.",
                "Five After Three",
                "파이브 애프터 쓰리입니다.",
            ),
            ("May sixth.", "May sixth", "6월 5일입니다."),
        ] {
            for final_input in [false, true] {
                let (result, diagnostics) = translate_excluding(
                    source,
                    &[],
                    final_input,
                    Experiment::Default,
                    &[],
                    &[(name.into(), text.into())],
                    |original, _, pass| {
                        assert_eq!(original, source);
                        assert_eq!(pass, TranslationPass::Standard);
                        Ok(text.into())
                    },
                );
                assert_eq!(result.unwrap(), text);
                assert_eq!(diagnostics.review(source, text), None);
            }
        }
    }

    #[test]
    fn a_time_in_a_name_does_not_disable_price_normalization() {
        let source = "May sixth. The value is 2 and a half million USD.";
        let wrong = "메이 식스. 금액은 200만 달러입니다.";
        let right = "메이 식스. 금액은 250만 달러입니다.";
        let (result, diagnostics) = translate_excluding(
            source,
            &[],
            true,
            Experiment::Default,
            &[],
            &[("May sixth".into(), "메이 식스".into())],
            |_, _, pass| {
                Ok(if pass == TranslationPass::Standard {
                    wrong
                } else {
                    right
                }
                .into())
            },
        );
        assert_eq!(result.unwrap(), right);
        assert_eq!(diagnostics.retry_reason, Some(Review::NumberMismatch));
        assert_eq!(diagnostics.review(source, right), None);
    }

    #[test]
    fn review_retries_only_the_changed_clock_and_keeps_the_original_caption() {
        let source = "Meet Alice at quarter to 9.";
        for initial in [
            "8시 45분에 앨리스를 만나세요.",
            "9시 45분에 앨리스를 만나세요.",
        ] {
            let correct = "8시 45분에 앨리스를 만나세요.";
            let (result, diagnostics) = translate_excluding(
                source,
                &[],
                true,
                Experiment::Default,
                &[],
                &[("Alice".into(), "앨리스".into())],
                |original, _, pass| {
                    assert_eq!(original, source);
                    Ok(if pass == TranslationPass::Standard {
                        initial
                    } else {
                        correct
                    }
                    .into())
                },
            );
            assert_eq!(result.unwrap(), correct);
            assert_eq!(
                diagnostics.retry_reason,
                (initial != correct).then_some(Review::NumberMismatch)
            );
            assert_eq!(diagnostics.review(source, correct), None);
        }
    }
}
