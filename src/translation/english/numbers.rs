//! Conservative display and model input for Korean speech. Never rewrite ASR history.
use super::technical;
use regex::{Captures, Regex};
use std::{borrow::Cow, sync::LazyLock};

fn component(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if s.contains(['십', '백', '천']) {
        return technical::count(s).map(|n| n.to_string());
    }
    s.chars()
        .map(|c| match c {
            '0'..='9' => Some(c),
            '공' => Some('0'),
            _ => "영일이삼사오육칠팔구"
                .chars()
                .position(|d| d == c)
                .and_then(|n| char::from_digit(n as u32, 10)),
        })
        .collect()
}

fn dotted(s: &str) -> Option<String> {
    if !(1..=3).contains(&s.matches('점').count()) {
        return None;
    }
    let parts = s.split('점').map(component).collect::<Option<Vec<_>>>()?;
    Some(parts.join("."))
}

// "일", "이", "사과", etc. are not enough evidence of a numeric answer.
// A final full stop is sentence punctuation, not part of the value.
pub(crate) fn spoken_number(source: &str) -> Option<String> {
    let s = source.trim();
    let n = s.strip_suffix('.').unwrap_or(s).trim_end();
    if n.matches('점').count() >= 2 {
        return dotted(n);
    }
    crate::translation::amount::korean(source).map(|amount| amount.en)
}

static QUANTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b([영공일이삼사오육칠팔구십백천0-9]+(?: *점 *[영공일이삼사오육칠팔구십백천0-9]+){0,3})",
        r" *(버전|퍼센트|년)"
    ))
    .unwrap()
});

// With 버전 first, 이점 on its own can mean "advantage". Require at
// least two separators, a complete last component and a real boundary.
fn version_first(source: &str) -> Cow<'_, str> {
    if !source.contains("버전") || !source.contains('점') {
        return Cow::Borrowed(source);
    }
    static VERSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b버전 *([영공일이삼사오육칠팔구십백천0-9]+",
            r"(?: *점 *[영공일이삼사오육칠팔구십백천0-9]+){2,3})",
            r"(입니다|이에요|이고|으로|에서|까지|부터|[은는을를가의에로과와도만])?\b",
        ))
        .unwrap()
    });
    VERSION.replace_all(source, |m: &Captures<'_>| {
        let tail = &source[m.get(0).unwrap().end()..];
        let suffix = m.get(2).map_or("", |s| s.as_str());
        // A subject particle can also be the digit 2. Only split after
        // a consonant-final ones digit, never inside 십이 (twelve).
        let (raw, suffix) = match m[1].strip_suffix('이') {
            Some(n)
                if suffix.is_empty()
                    && n.ends_with([
                        '영', '공', '일', '삼', '육', '칠', '팔', '0', '1', '3', '6', '7', '8',
                    ])
                    && tail.starts_with(' ')
                    && tail.trim_start().starts_with(char::is_alphabetic) =>
            {
                (n, "이")
            }
            _ => (&m[1], suffix),
        };
        // A mismatching particle can be part of an unrelated noun,
        // e.g. 사과. Do not consume it as a numeral and a particle.
        let closed = raw.ends_with(['영', '공', '일', '삼', '육', '칠', '팔', '십', '백', '천']);
        let open = raw.ends_with(['이', '사', '오', '구']);
        if tail.trim_start().starts_with('점')
            || (open && matches!(suffix, "은" | "을" | "과"))
            || (closed && matches!(suffix, "는" | "를" | "와" | "가"))
            || tail
                .strip_prefix('.')
                .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        {
            return m[0].to_owned();
        }
        dotted(raw)
            .map(|number| format!("버전 {number}{suffix}"))
            .unwrap_or_else(|| m[0].to_owned())
    })
}

// A week can be deictic ("이 주의 일정") or a count ("이 주 만에").
// Require the complete elapsed-time ending, even in a streaming draft.
fn elapsed_time(source: &str) -> Cow<'_, str> {
    if !source.contains("만에") || crate::models::quoted(source) {
        return Cow::Borrowed(source);
    }
    static ELAPSED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b([일이삼사오육칠팔구십백천]+) *(주일|주|개월|년|분|초) *만에\b").unwrap()
    });
    ELAPSED.replace_all(source, |m: &Captures<'_>| {
        let start = m.get(0).unwrap().start();
        // 분만 is also a noun (childbirth), as in 이 분만에 대비했다.
        if (&m[1] == "이" && m[0].ends_with(" 분만에"))
            || !technical::whole_start(source, start)
            || source[..start].ends_with(['.', ',', '/', '-', '~'])
        {
            return m[0].to_owned();
        }
        technical::count(&m[1])
            .map(|n| format!("{n}{} 만에", &m[2]))
            .unwrap_or_else(|| m[0].to_owned())
    })
}

pub(in crate::translation) fn native(word: &str) -> Option<usize> {
    [
        "한", "두", "세", "네", "다섯", "여섯", "일곱", "여덟", "아홉", "열", "열한", "열두",
    ]
    .iter()
    .position(|&w| w == word)
    .map(|n| n + 1)
}

// Require a counter on both sides, both temperature signs, or a decimal
// followed by a decimal percentage. A bare "이에서" can identify a server.
fn paired_quantities(source: &str) -> Cow<'_, str> {
    if !source.contains("에서") || crate::models::quoted(source) {
        return Cow::Borrowed(source);
    }
    static PAIR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b(?:",
            r"(?<a>[가-힣]{1,3}) +(?<unit>[번개명])에서 +(?<b>[가-힣]{1,3}) +(?<other>[번개명])",
            r"(?<ending>까지만|까지|씩|의|을|를|으로|로)?\b",
            r"|(?<from>영하|영상) *(?<start>[일이삼사오육칠팔구십백]+) *도에서 +",
            r"(?<to>영하|영상) *(?<end>[일이삼사오육칠팔구십백]+) *도(?<until>까지)?\b",
            r"|(?<decimal>(?:영|공|[일이삼사오육칠팔구십백]+) *점 *[영공일이삼사오육칠팔구]+)",
            r"(?<percent>에서 +[0-9]+\.[0-9]+%)",
            r")",
        ))
        .unwrap()
    });
    PAIR.replace_all(source, |m: &Captures<'_>| {
        let start = m.get(0).unwrap().start();
        let prefix = &source[..start];
        let previous = prefix.split_whitespace().next_back().unwrap_or("");
        if !technical::whole_start(source, start)
            || prefix.ends_with(['.', ',', '/', '-', '~'])
            || matches!(
                previous,
                "열" | "스물" | "서른" | "마흔" | "쉰" | "예순" | "일흔" | "여든" | "아흔"
            )
        {
            return m[0].to_owned();
        }
        if m.name("a").is_some()
            && m["unit"] == m["other"]
            && let (Some(a), Some(b)) = (native(&m["a"]), native(&m["b"]))
        {
            let unit = &m["unit"];
            let end = m.name("ending").map_or("", |s| s.as_str());
            return format!("{a}{unit}에서 {b}{unit}{end}");
        }
        if m.name("from").is_some()
            && let (Some(a), Some(b)) = (technical::count(&m["start"]), technical::count(&m["end"]))
        {
            let end = m.name("until").map_or("", |s| s.as_str());
            return format!("{} {a}도에서 {} {b}도{end}", &m["from"], &m["to"]);
        }
        if let Some(raw) = m.name("decimal")
            && let Some(n) = dotted(raw.as_str())
        {
            return format!("{n}{}", &m["percent"]);
        }
        m[0].to_owned()
    })
}

pub(in crate::translation) fn quantities(source: &str) -> Cow<'_, str> {
    let normalized = single_quantities(source);
    match paired_quantities(&normalized) {
        Cow::Owned(text) => Cow::Owned(text),
        _ => normalized,
    }
}

fn single_quantities(source: &str) -> Cow<'_, str> {
    if !source.contains("버전") && !source.contains("퍼센트") && !source.contains('년') {
        return elapsed_time(source);
    }
    let normalized = QUANTITY.replace_all(source, |m: &Captures<'_>| {
        let raw = &m[1];
        let unit = &m[2];
        let unchanged = || m[0].to_owned();
        if !technical::whole_start(source, m.get(0).unwrap().start()) {
            return unchanged();
        }
        let suffix = &source[m.get(0).unwrap().end()..];
        if suffix.starts_with(char::is_alphanumeric)
            && !suffix.starts_with("으로")
            && !suffix.starts_with([
                '은', '는', '이', '을', '를', '의', '에', '로', '과', '와', '인', '입', '도', '만',
                '씩', '까', '부', '간', '짜',
            ])
        {
            return unchanged();
        }
        match unit {
            "버전" if raw.contains('점') => dotted(raw).map(|n| format!("{n} 버전")),
            "년" if raw.contains('천') => technical::count(raw).map(|n| format!("{n}년")),
            "퍼센트" if raw.matches('점').count() == 1 => dotted(raw).map(|n| format!("{n}%")),
            "퍼센트" if raw != "이" && !raw.contains('점') => {
                technical::count(raw).map(|n| format!("{n}%"))
            }
            _ => None,
        }
        .unwrap_or_else(unchanged)
    });
    let normalized = match version_first(&normalized) {
        Cow::Owned(text) => Cow::Owned(text),
        _ => normalized,
    };
    match elapsed_time(&normalized) {
        Cow::Owned(text) => Cow::Owned(text),
        _ => normalized,
    }
}

// Compare whole version tokens. A substring check would accept 0.1.10 for 0.1.1.
pub(super) fn version_mismatch(source: &str, output: &str) -> bool {
    if !source.contains("버전") || !source.contains(['점', '.']) {
        return false;
    }
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+(?:\.[0-9]+)+").unwrap());
    let prepared = quantities(source);
    VERSION.find_iter(&prepared).any(|expected| {
        (prepared[expected.end()..].trim_start().starts_with("버전")
            || prepared[..expected.start()].trim_end().ends_with("버전"))
            && !VERSION
                .find_iter(output)
                .any(|actual| actual.as_str() == expected.as_str())
    })
}

pub(crate) fn display_source(source: &str) -> Option<String> {
    if let Some(amount) = crate::translation::amount::korean(source) {
        return Some(amount.ko);
    }
    // Already-formatted speech (e.g. "16 GB") must stay byte-identical
    // to its passthrough target so the UI never renders a duplicate line.
    if !source.contains("에서")
        && !source.contains([
            '영', '공', '일', '이', '삼', '사', '오', '육', '칠', '팔', '구', '십', '백', '천',
            '점',
        ])
    {
        return None;
    }
    if source.matches('점').count() >= 2
        && let Some(number) = spoken_number(source)
    {
        return Some(number);
    }
    let normalized = crate::translation::amount::korean_in_sentence(source);
    let formatted = quantities(&normalized);
    if let Cow::Owned(specs) = technical::hardware(&formatted) {
        return (specs != source).then_some(specs);
    }
    match formatted {
        Cow::Owned(text) if text != source => Some(text),
        _ => match normalized {
            Cow::Owned(text) if text != source => Some(text),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paired_quantities_preserve_direction_signs_and_endings() {
        for (raw, expected) in [
            ("한 번에서 세 번까지만 허용", "1번에서 3번까지만 허용"),
            (
                "다섯 번에서 두 번으로 줄이지 마세요.",
                "5번에서 2번으로 줄이지 마세요.",
            ),
            ("여섯 개에서 여덟 개씩", "6개에서 8개씩"),
            ("두 명에서 네 명까지", "2명에서 4명까지"),
            (
                "영하 오 도에서 영상 삼 도 사이입니다.",
                "영하 5도에서 영상 3도 사이입니다.",
            ),
            (
                "영상 십이 도에서 영하 이 도까지",
                "영상 12도에서 영하 2도까지",
            ),
            (
                "영점 오에서 일점 이 퍼센트 사이입니다.",
                "0.5에서 1.2% 사이입니다.",
            ),
            ("삼 점 영오에서 이 점 영 퍼센트로", "3.05에서 2.0%로"),
        ] {
            assert_eq!(quantities(raw), expected, "{raw}");
            assert_eq!(display_source(raw).as_deref(), Some(expected), "{raw}");
            assert_eq!(quantities(expected), expected);
        }
        for raw in [
            "일부터 세 개까지",
            "그 일부터 먼저 끝내고 서버 세 대를 재시작하세요.",
            "내일부터 세 명이 합류합니다.",
            "서버 이에서 세 개의 오류가 발생했어요.",
            "한 번만 더",
            "두 개에서 세 명까지",
            "한 번에서 세",
            "세 개에서 네 개월",
            "스물 한 개에서 서른 두 개",
            "열 한 개에서 세 개",
            "영하 오 도에서 삼 도",
            "영점 오에서 일점 이",
            "‘두 개에서 세 개’",
        ] {
            assert_eq!(quantities(raw), raw);
            assert_eq!(display_source(raw), None, "{raw}");
        }
    }

    #[test]
    fn elapsed_time_needs_a_complete_unit_and_ending() {
        for (raw, expected) in [
            ("겨우 이 주 만에 끝났다.", "겨우 2주 만에 끝났다."),
            ("삼주일만에", "3주일 만에"),
            ("이 분 만에 완료", "2분 만에 완료"),
            ("십이 개월 만에 출시했다.", "12개월 만에 출시했다."),
            ("육 년 만에 오 분 만에", "6년 만에 5분 만에"),
            (
                "버전 이점일점삼을 이 초 만에 설치",
                "버전 2.1.3을 2초 만에 설치",
            ),
        ] {
            assert_eq!(quantities(raw), expected);
            assert_eq!(display_source(raw).as_deref(), Some(expected));
            assert_eq!(quantities(expected), expected);
        }
        for raw in [
            "산모가 이 분만에 대비했습니다.",
            "이 주의 일정",
            "이 주 만",
            "이 주 만에도",
            "이주 정책",
            "이분만 예약",
            "이 주 만에러",
            "십 이 주 만에",
            "이 점 오 주 만에",
            "일이 주 만에",
            "삼십십 주 만에",
            "3.이 주 만에",
            "일주일 동안",
            "2주 만에",
            "지난주 만에",
        ] {
            assert_eq!(quantities(raw), raw, "{raw}");
        }
    }

    #[test]
    fn versions_require_all_components() {
        let s = "영점 일점 일 버전입니다.";
        assert!(!version_mismatch(s, "Version 0.1.1."));
        assert!(version_mismatch(s, "Version 0.1.10."));
        assert!(version_mismatch(s, "Version 1.1."));
        let s = "버전 이점일점삼을 사용하세요.";
        assert!(!version_mismatch(s, "Use version 2.1.3."));
        assert!(version_mismatch(s, "Use version 2.1.30."));
        assert!(version_mismatch(s, "Use the latest version."));
        assert!(version_mismatch("버전 2.1.3을 사용하세요.", "Use 2.1.30."));
        assert!(!version_mismatch("버전 2.1.3을 사용하세요.", "Use 2.1.3."));
    }

    #[test]
    fn spoken_quantities_are_contextual() {
        for (raw, expected) in [
            (
                "안녕하세요. 현재 정식 다운로드는 영점 일점 일 버전입니다.",
                "안녕하세요. 현재 정식 다운로드는 0.1.1 버전입니다.",
            ),
            ("영 점 일 점 이 버전", "0.1.2 버전"),
            ("이점 십점 삼 버전", "2.10.3 버전"),
            (
                "일점이점삼 버전으로 올려 주세요.",
                "1.2.3 버전으로 올려 주세요.",
            ),
            ("버전 이점일점삼을 사용하세요.", "버전 2.1.3을 사용하세요."),
            ("최신 버전 삼 점 십 점 사입니다.", "최신 버전 3.10.4입니다."),
            ("버전 영점 공점 구부터", "버전 0.0.9부터"),
            ("버전 삼점오점칠이 필요해요.", "버전 3.5.7이 필요해요."),
            ("버전 이점일점영이 필요합니다.", "버전 2.1.0이 필요합니다."),
            ("버전 2점1점3이 필요합니다.", "버전 2.1.3이 필요합니다."),
            ("버전 삼점오점십이", "버전 3.5.12"),
            ("버전 삼점오점일이", "버전 3.5.12"),
            ("영점 영오 퍼센트입니다.", "0.05%입니다."),
            ("구십구 점 구 퍼센트", "99.9%"),
            (
                "이천이십육년 십육 기가바이트 삼십이 코어",
                "2026년 16GB 32코어",
            ),
            ("일 점 오 기가바이트", "1.5GB"),
            ("십육.", "16"),
            ("백이십팔", "128"),
            ("영점 일점 일.", "0.1.1"),
        ] {
            assert_eq!(display_source(raw).as_deref(), Some(expected), "{raw}");
        }
        for raw in [
            "한 가지 문제가 있습니다.",
            "일",
            "이.",
            "사과",
            "십이삼.",
            "이 버전",
            "버전 관리의 이점이 있습니다.",
            "버전 이점이 많아요.",
            "버전 이점일점",
            "버전 이점일점삼 점",
            "버전 이점일점삼점사점오",
            "버전 이점일점삼.4",
            "버전 이점일점사과",
            "16 GB",
            "The RAM is 16 GB.",
            "천사.",
            "이점이.",
            "백일.",
            "이번 회의",
            "일만 이천년",
            "이천년대",
            "삼점",
            "0.1.1",
            "기준점 일 버전",
            "중요한 일입니다.",
        ] {
            assert_eq!(display_source(raw), None, "{raw}");
        }
    }
}
