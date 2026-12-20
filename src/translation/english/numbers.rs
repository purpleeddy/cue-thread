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
    if n.contains('점') {
        if n == "이점이" {
            return None;
        }
        return dotted(n);
    }
    // Two-syllable 백/천 compounds also include common nouns (백일, 천사).
    // Without a unit or more digits, leave those to the language model.
    if !n.contains(['십', '백', '천'])
        || n.chars().count() < 2
        || (n.starts_with(['백', '천']) && n.chars().count() == 2 && !n.ends_with(['십', '백']))
    {
        return None;
    }
    technical::count(n).map(|value| value.to_string())
}

static QUANTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b([영공일이삼사오육칠팔구십백천0-9]+(?: *점 *[영공일이삼사오육칠팔구십백천0-9]+){0,3})",
        r" *(버전|퍼센트|년)"
    ))
    .unwrap()
});

pub(in crate::translation) fn quantities(source: &str) -> Cow<'_, str> {
    if !source.contains("버전") && !source.contains("퍼센트") && !source.contains('년') {
        return Cow::Borrowed(source);
    }
    QUANTITY.replace_all(source, |m: &Captures<'_>| {
        let raw = &m[1];
        let unit = &m[2];
        let unchanged = || m[0].to_owned();
        if !technical::whole_start(source, m.get(0).unwrap().start()) {
            return unchanged();
        }
        let suffix = &source[m.get(0).unwrap().end()..];
        if suffix.starts_with(char::is_alphanumeric)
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
    })
}

// Compare whole version tokens. A substring check would accept 0.1.10 for 0.1.1.
pub(super) fn version_mismatch(source: &str, output: &str) -> bool {
    if !source.contains("버전") || !source.contains('점') {
        return false;
    }
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+(?:\.[0-9]+)+").unwrap());
    let prepared = quantities(source);
    VERSION.find_iter(&prepared).any(|expected| {
        prepared[expected.end()..].trim_start().starts_with("버전")
            && !VERSION
                .find_iter(output)
                .any(|actual| actual.as_str() == expected.as_str())
    })
}

pub(crate) fn display_source(source: &str) -> Option<String> {
    // Already-formatted speech (e.g. "16 GB") must stay byte-identical
    // to its passthrough target so the UI never renders a duplicate line.
    if !source.contains([
        '영', '공', '일', '이', '삼', '사', '오', '육', '칠', '팔', '구', '십', '백', '천', '점',
    ]) {
        return None;
    }
    if let Some(number) = spoken_number(source) {
        return Some(number);
    }
    let formatted = quantities(source);
    if let Cow::Owned(specs) = technical::hardware(&formatted) {
        return (specs != source).then_some(specs);
    }
    match formatted {
        Cow::Owned(text) if text != source => Some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_require_all_components() {
        let s = "영점 일점 일 버전입니다.";
        assert!(!version_mismatch(s, "Version 0.1.1."));
        assert!(version_mismatch(s, "Version 0.1.10."));
        assert!(version_mismatch(s, "Version 1.1."));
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
            ("영점 영오 퍼센트입니다.", "0.05%입니다."),
            ("구십구 점 구 퍼센트", "99.9%"),
            (
                "이천이십육년 십육 기가바이트 삼십이 코어",
                "2026년 16GB 32코어",
            ),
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
            "16 GB",
            "The RAM is 16 GB.",
            "천사.",
            "이점이.",
            "백일.",
            "이번 회의",
            "일 점 오 기가바이트",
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
