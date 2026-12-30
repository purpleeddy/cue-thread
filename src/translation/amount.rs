//! Complete numeric utterances only. A parsed value is rendered twice, never
//! translated via floating point or inferred from a substring of a sentence.
use super::english::technical;

pub(crate) struct Amount {
    pub ko: String,
    pub en: String,
}

// Korean groups digits by four. English groups them by three.
const KO_SCALES: &[(char, u32)] = &[
    ('만', 4),
    ('억', 8),
    ('조', 12),
    ('경', 16),
    ('해', 20),
    ('자', 24),
    ('양', 28),
    ('간', 36),
];
const EN_SCALES: &[&str] = &[
    "thousand",
    "million",
    "billion",
    "trillion",
    "quadrillion",
    "quintillion",
    "sextillion",
    "septillion",
    "octillion",
    "nonillion",
    "decillion",
];

// Unit suffixes, with longer spellings before their suffixes. Keep case for
// symbols: MB (bytes) and Mb (bits) must never be conflated.
const UNITS: &[(&str, &str)] = &[
    ("퍼센트포인트", "percentage point"),
    ("퍼센트", "%"),
    ("베이시스 포인트", "basis point"),
    ("달러", "dollar"),
    ("유로", "euro"),
    ("파운드", "pound"),
    ("위안", "yuan"),
    ("엔", "yen"),
    ("원", "won"),
    ("페타바이트", "PB"),
    ("기가비피에스", "Gbps"),
    ("메가비피에스", "Mbps"),
    ("킬로비피에스", "Kbps"),
    ("테라바이트", "TB"),
    ("기가바이트", "GB"),
    ("메가바이트", "MB"),
    ("킬로바이트", "KB"),
    ("바이트", "byte"),
    ("기가비트", "Gb"),
    ("메가비트", "Mb"),
    ("킬로비트", "Kb"),
    ("비트", "bit"),
    ("기가헤르츠", "GHz"),
    ("메가헤르츠", "MHz"),
    ("킬로헤르츠", "kHz"),
    ("헤르츠", "Hz"),
    ("밀리초", "millisecond"),
    ("마이크로초", "microsecond"),
    ("나노초", "nanosecond"),
    ("초", "second"),
    ("분", "minute"),
    ("시간", "hour"),
    ("일", "day"),
    ("개월", "month"),
    ("주", "week"),
    ("년", "year"),
    ("밀리미터", "mm"),
    ("센티미터", "cm"),
    ("킬로미터", "km"),
    ("미터", "m"),
    ("킬로그램", "kg"),
    ("밀리그램", "mg"),
    ("그램", "g"),
    ("밀리리터", "mL"),
    ("리터", "L"),
    ("킬로와트", "kW"),
    ("와트", "W"),
    ("볼트", "V"),
    ("코어", "core"),
    ("토큰", "token"),
    ("명", "person"),
    ("개", "item"),
    ("회", "time"),
];

fn grouped(s: &str) -> String {
    let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
    let mut out = String::new();
    for (i, c) in whole.char_indices() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
    out
}

fn digits(s: &str) -> Option<String> {
    let mut groups = s.split(',');
    let head = groups.next()?;
    if head.is_empty()
        || !head.bytes().all(|c| c.is_ascii_digit())
        || (head.len() > 1 && head.starts_with('0'))
    {
        return None;
    }
    if s.contains(',')
        && (head.len() > 3
            || groups.any(|g| g.len() != 3 || !g.bytes().all(|c| c.is_ascii_digit())))
    {
        return None;
    }
    Some(s.replace(',', ""))
}

fn shift(decimal: &str, power: u32) -> Option<String> {
    let (whole, frac) = decimal.split_once('.')?;
    if frac.is_empty() || !frac.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let whole = digits(whole)?;
    let n = power as usize;
    let mut value = format!("{whole}{:0<n$}", &frac[..frac.len().min(n)]);
    let rest = frac.get(n..).unwrap_or("");
    let significant = value.trim_start_matches('0');
    value = if significant.is_empty() {
        "0".to_string()
    } else {
        significant.to_owned()
    };
    if !rest.is_empty() {
        value.push('.');
        value.push_str(rest);
    }
    Some(value)
}

fn ko_group(s: &str) -> Option<u32> {
    if s.bytes().any(|b| b.is_ascii_digit()) {
        if let Some(n) = digits(s) {
            return n.parse().ok();
        }
        let converted: String = s
            .chars()
            .map(|ch| match ch {
                '1'..='9' => "일이삼사오육칠팔구"
                    .chars()
                    .nth(ch as usize - '1' as usize)
                    .unwrap(),
                _ => ch,
            })
            .collect();
        return technical::count(&converted);
    }
    technical::count(s)
}

fn ko_integer(s: &str) -> Option<String> {
    if matches!(s, "영" | "공") {
        return Some("0".into());
    }
    if let Some(d) = digits(s) {
        return Some(d);
    }
    let mut sum = 0u128;
    let mut start = 0;
    let mut previous = 40;
    for (i, ch) in s.char_indices() {
        // 구 also means nine. Never infer 10^32 from it.
        let Some(&(_, power)) = KO_SCALES.iter().find(|(name, _)| *name == ch) else {
            continue;
        };
        if power >= previous {
            return None;
        }
        let part = &s[start..i];
        let group = if i == 0 && ch == '만' {
            1
        } else {
            ko_group(part)?
        };
        if group == 0 || (start > 0 && group >= 10000) {
            return None;
        }
        sum = sum.checked_add(u128::from(group).checked_mul(10u128.pow(power))?)?;
        previous = power;
        start = i + ch.len_utf8();
    }
    if start < s.len() {
        let tail = ko_group(&s[start..])?;
        if start > 0 && tail >= 10000 {
            return None;
        }
        sum = sum.checked_add(u128::from(tail))?;
    }
    (sum > 0).then(|| sum.to_string())
}

fn ko_value(s: &str) -> Option<String> {
    if s.contains(['점', '.']) {
        let (body, scale) = KO_SCALES
            .iter()
            .take(5)
            .find_map(|(suffix, n)| s.strip_suffix(*suffix).map(|body| (body, *n)))
            .unwrap_or((s, 0));
        let (whole, frac) = body.split_once(['점', '.'])?;
        let whole = match whole {
            "영" | "공" => "0".into(),
            _ => ko_integer(whole)?,
        };
        let frac = frac
            .chars()
            .map(|c| match c {
                '0'..='9' => Some(c),
                '공' => Some('0'),
                _ => "영일이삼사오육칠팔구"
                    .chars()
                    .position(|d| d == c)
                    .and_then(|i| char::from_digit(i as u32, 10)),
            })
            .collect::<Option<String>>()?;
        return shift(&format!("{whole}.{frac}"), scale);
    }
    ko_integer(s)
}

const SMALL: &[&str] = &[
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
const TENS: &[&str] = &[
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
fn small(s: &str) -> Option<u128> {
    SMALL.iter().position(|w| *w == s).map(|n| n as u128)
}
fn en_group(words: &[&str]) -> Option<u128> {
    let (hundreds, rest) = match words {
        [digit, "hundred", tail @ ..] => {
            let n = match *digit {
                "a" => 1,
                _ => small(digit)?,
            };
            if !(1..=9).contains(&n) {
                return None;
            }
            if tail.is_empty() {
                return Some(n * 100);
            }
            (n * 100, tail.strip_prefix(&["and"]).unwrap_or(tail))
        }
        _ => (0, words),
    };
    let tens = |word: &str| {
        TENS.iter()
            .position(|w| *w == word)
            .map(|i| 10 * (i as u128 + 2))
    };
    let ones = match rest {
        [word] => small(word).or_else(|| tens(word))?,
        [ten, digit] => tens(ten)? + small(digit).filter(|n| (1..=9).contains(n))?,
        _ => return None,
    };
    (ones > 0 || hundreds == 0).then_some(hundreds + ones)
}

fn en_integer(words: &[&str]) -> Option<String> {
    if let [only] = words
        && let Some(n) = digits(only)
    {
        return Some(n);
    }
    let mut sum = 0u128;
    let mut start = 0;
    let mut previous = 40;
    for (i, word) in words.iter().enumerate() {
        let Some(idx) = EN_SCALES.iter().position(|w| w == word) else {
            continue;
        };
        let power = (idx as u32 + 1) * 3;
        if power >= previous {
            return None;
        }
        let n = match &words[start..i] {
            ["a"] => 1,
            [raw] if raw.starts_with(|c: char| c.is_ascii_digit()) => {
                digits(raw)?.parse::<u128>().ok()?
            }
            group => en_group(group)?,
        };
        if n == 0 || (start > 0 && n >= 1000) {
            return None;
        }
        sum = sum.checked_add(n.checked_mul(10u128.pow(power))?)?;
        previous = power;
        start = i + 1;
    }
    if start < words.len() {
        let tail = &words[start..];
        let tail = if start > 0 {
            tail.strip_prefix(&["and"]).unwrap_or(tail)
        } else {
            tail
        };
        let n = en_group(tail)?;
        if start > 0 && n == 0 {
            return None;
        }
        sum = sum.checked_add(n)?;
    }
    (!words.is_empty()).then(|| sum.to_string())
}

fn en_value(s: &str) -> Option<String> {
    // Accept hyphens only inside "twenty-one" etc., never as ranges.
    for w in s.split_whitespace().filter(|w| w.contains('-')) {
        let (a, b) = w.split_once('-')?;
        if !TENS.contains(&a) || !(1..=9).contains(&small(b)?) {
            return None;
        }
    }
    let words: Vec<_> = s.split([' ', '-']).filter(|w| !w.is_empty()).collect();
    let (body, scale) = if let Some(idx) = EN_SCALES.iter().position(|w| Some(w) == words.last()) {
        (&words[..words.len() - 1], (idx as u32 + 1) * 3)
    } else {
        (words.as_slice(), 0)
    };
    if let [n] = body
        && n.contains('.')
    {
        return shift(n, scale);
    }
    if let Some(i) = body.iter().position(|w| *w == "point") {
        if body[..i].iter().any(|w| EN_SCALES.contains(w)) {
            return None;
        }
        let whole = en_integer(&body[..i])?;
        let frac = body[i + 1..]
            .iter()
            .map(|w| char::from_digit(small(w)? as u32, 10))
            .collect::<Option<String>>()?;
        return shift(&format!("{whole}.{frac}"), scale);
    }
    en_integer(&words)
}

fn symbol(en: &str) -> bool {
    en == "%" || en.len() <= 2 || en.chars().any(|c| c.is_ascii_uppercase())
}
fn plural(en: &str) -> String {
    match en {
        "person" => "people".into(),
        "won" | "yen" | "yuan" => en.into(),
        _ if symbol(en) => en.into(),
        _ => format!("{en}s"),
    }
}

fn unit_suffix(s: &str, ko: bool) -> (&str, &str, &str) {
    if ko && let Some(head) = s.strip_suffix("퍼센트 포인트") {
        return (head.trim_end(), "퍼센트포인트", "percentage point");
    }
    if !ko && let Some((head, word)) = s.rsplit_once(' ') {
        let unit = match word.strip_suffix('s').unwrap_or(word) {
            "petabyte" => "PB",
            "terabyte" => "TB",
            "gigabyte" => "GB",
            "megabyte" => "MB",
            "kilobyte" => "KB",
            "gigabit" => "Gb",
            "megabit" => "Mb",
            "kilobit" => "Kb",
            "gigahertz" => "GHz",
            "megahertz" => "MHz",
            "kilohertz" => "kHz",
            "hertz" => "Hz",
            "millimeter" => "mm",
            "centimeter" => "cm",
            "kilometer" => "km",
            "meter" => "m",
            "milligram" => "mg",
            "kilogram" => "kg",
            "gram" => "g",
            "liter" => "L",
            "milliliter" => "mL",
            "watt" => "W",
            "kilowatt" => "kW",
            "volt" => "V",
            "percent" => "%",
            _ => "",
        };
        if let Some(&(k, e)) = UNITS.iter().find(|(_, e)| *e == unit) {
            return (head.trim_end(), k, e);
        }
    }
    for &(k, e) in UNITS {
        if ko && let Some(head) = s.strip_suffix(k) {
            // 일 is also the final digit of 십일. Require a separated counter.
            if k == "일"
                && !head.ends_with(|c: char| c.is_ascii_digit())
                && (!head.ends_with(' ') || head.trim_end().ends_with(['십', '백', '천', '점']))
            {
                continue;
            }
            return (head.trim_end(), k, e);
        }
        if symbol(e)
            && let Some(head) = s.strip_suffix(e)
            && (head.ends_with(' ') || head.ends_with(|c: char| c.is_ascii_digit()))
        {
            return (head.trim_end(), k, e);
        }
        if !ko
            && !symbol(e)
            && let Some(head) = s.strip_suffix(e).or_else(|| s.strip_suffix(&plural(e)))
            && head.ends_with(' ')
        {
            return (head.trim_end(), k, e);
        }
    }

    (s, "", "")
}

fn sign(s: &str) -> (&str, &str) {
    for (prefix, sign) in [
        ("마이너스", "-"),
        ("플러스", "+"),
        ("minus ", "-"),
        ("negative ", "-"),
        ("plus ", "+"),
        ("−", "-"),
        ("-", "-"),
        ("+", "+"),
    ] {
        if let Some(n) = s.strip_prefix(prefix) {
            return (n.trim_start(), sign);
        }
    }
    (s, "")
}

fn render(value: &str, sign: &str, k: &str, e: &str) -> Amount {
    let digits = format!("{sign}{}", grouped(value));
    let unit = if value == "1" {
        e.to_string()
    } else {
        plural(e)
    };
    let ko_unit = if symbol(e) { e } else { k };
    let space = if symbol(e) { "" } else { " " };
    let ko = if k == "년" {
        format!("{sign}{value}년")
    } else {
        format!("{digits}{ko_unit}")
    };
    Amount {
        ko,
        en: format!("{digits}{space}{unit}"),
    }
}

pub(crate) fn korean(source: &str) -> Option<Amount> {
    let text = source.trim();
    let text = text.strip_suffix('.').unwrap_or(text).trim_end();
    if text.is_empty() || text.len() > 512 || !text.chars().any(|c| ('가'..='힣').contains(&c)) {
        return None;
    }
    if !text.starts_with(|c: char| {
        c.is_ascii_digit()
            || "어음마플+-−일이삼사오육칠팔구십백천만영공한두세네다여일아열스".contains(c)
    }) {
        return None;
    }
    let body = text
        .strip_prefix("어 ")
        .or_else(|| text.strip_prefix("음 "))
        .unwrap_or(text);
    let (body, sign) = sign(body);
    let (raw, k, e) = unit_suffix(body, true);
    let raw = if k.is_empty() && raw.contains('점') {
        raw.strip_suffix('는')
            .or_else(|| raw.strip_suffix('은'))
            .unwrap_or(raw)
    } else {
        raw
    };
    if raw.is_empty() || raw.contains("  ") {
        return None;
    }
    if raw.split_whitespace().count() > 1
        && raw
            .split_whitespace()
            .all(|w| w.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let compact = raw.replace(' ', "");
    let n = compact.as_str();
    if n.is_empty() || n == "이점이" || text.starts_with("만원") {
        return None;
    }
    // Ambiguous unitless words and ordinary particles are not quantities.
    if k.is_empty()
        && !n.contains('점')
        && (!n.contains(['십', '백', '천', '만', '억', '조', '경'])
            || n.chars().count() < 2
            || (n.starts_with(['백', '천'])
                && n.chars().count() == 2
                && !n.ends_with(['십', '백']))
            || (n.ends_with('만') && n.chars().count() == 2 && !n.starts_with(['십', '백', '천']))
            || matches!(n, "이경" | "조금"))
    {
        return None;
    }
    if !k.is_empty()
        && (matches!(
            text,
            "사원" | "이분" | "일주" | "구분" | "오명" | "일회" | "일본"
        ) || n == "이"
            || (k == "원"
                && n.chars().count() == 1
                && !n.contains(['십', '백', '천', '만', '억'])
                && !n.starts_with(|c: char| c.is_ascii_digit()))
            || (k == "년" && n.contains('만')))
    {
        return None;
    }
    if n.contains(['해', '자', '양', '간']) && !n.contains(['만', '억', '조', '경']) {
        return None;
    }
    let native = if matches!(k, "시간" | "개" | "명" | "개월" | "주" | "코어") {
        [
            "한", "두", "세", "네", "다섯", "여섯", "일곱", "여덟", "아홉", "열", "열한", "열두",
        ]
        .iter()
        .position(|word| *word == n)
        .map(|i| (i + 1).to_string())
    } else {
        None
    };
    let value = native.or_else(|| ko_value(n))?;
    Some(render(&value, sign, k, e))
}

pub(crate) fn english(source: &str) -> Option<Amount> {
    let s = source.trim();
    let s = s.strip_suffix('.').unwrap_or(s).trim_end();
    if s.is_empty() || s.len() > 512 || !s.is_ascii() {
        return None;
    }
    let first = s.split([' ', '-']).next()?;
    if !first.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-'))
        && !matches!(
            first.to_ascii_lowercase().as_str(),
            "a" | "minus" | "negative" | "plus" | ""
        )
        && !SMALL
            .iter()
            .chain(TENS)
            .any(|w| first.eq_ignore_ascii_case(w))
    {
        return None;
    }
    if s.bytes().all(|c| c.is_ascii_digit()) {
        return Some(Amount {
            ko: s.into(),
            en: s.into(),
        });
    }
    let folded = s.to_ascii_lowercase();
    let (raw, k, e) = unit_suffix(s, false);
    let (raw, k, e) = if k.is_empty() && folded != s && s.split_whitespace().next_back()?.len() > 4
    {
        unit_suffix(&folded, false)
    } else {
        (raw, k, e)
    };
    let (raw, sign) = sign(&folded[..raw.len()]);
    if raw.is_empty() || (e.is_empty() && matches!(raw, "one" | "a" | "zero")) {
        return None;
    }
    if raw.split([' ', '-']).next().is_some_and(|w| {
        small(w).is_none()
            && !TENS.contains(&w)
            && w != "a"
            && !w.starts_with(|c: char| c.is_ascii_digit())
    }) {
        return None;
    }
    if raw.matches(" point ").count() >= 2 && e.is_empty() && sign.is_empty() {
        let parts = raw
            .split(" point ")
            .map(en_value)
            .collect::<Option<Vec<_>>>()?;
        if parts.len() > 4 || parts.iter().any(|v| !v.bytes().all(|b| b.is_ascii_digit())) {
            return None;
        }
        let version = parts.join(".");
        return Some(Amount {
            ko: version.clone(),
            en: version,
        });
    }
    let value = en_value(raw)?;
    Some(render(&value, sign, k, e))
}

pub(crate) fn won_scale_predicate(tail: &str) -> bool {
    tail.split_once('원').is_some_and(|(scale, ending)| {
        matches!(
            scale.trim_end(),
            "십만" | "백만" | "천만" | "만" | "억" | "조"
        ) && matches!(ending, "입니다" | "이에요" | "이죠")
    })
}

// "이 천만 원" can be deictic. Repair only a space introduced after an
// explicit 2 in the immediately preceding ASR draft of this same utterance.
// Require the entire sentence (including scale, unit and ending) to agree.
pub(crate) fn restore_won_spacing(previous: &str, text: &mut String) {
    if !previous.contains('2') || !text.contains(" 이 ") {
        return;
    }
    let Some((subject, tail)) = text.rsplit_once(" 이 ") else {
        return;
    };
    if !subject.ends_with(['은', '는', '이', '가']) || crate::models::quoted(text) {
        return;
    }
    if !won_scale_predicate(tail.trim_end_matches('.')) {
        return;
    }
    let Some(old_tail) = previous
        .strip_prefix(subject)
        .and_then(|s| s.strip_prefix(" 2"))
    else {
        return;
    };
    if old_tail == tail {
        text.remove(subject.len() + " 이".len());
    }
}

// Only normalize a complete measurement in a sentence. Never parse a
// suffix of a range, date or digit sequence as a separate price.
pub(super) fn korean_in_sentence(source: &str) -> std::borrow::Cow<'_, str> {
    use regex::{Captures, Regex};
    use std::sync::LazyLock;
    if !source.contains(['억', '만', '조', '경', '십', '백', '천', '점']) {
        return source.into();
    }
    static PHRASE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"\b((?:마이너스 *|플러스 *)?(?:[영공일이삼사오육칠팔구십백천만억조경점0-9]+ *)+",
        r"(?:원|달러|엔|유로|위안|밀리초|초|분|시간|기가바이트|메가바이트|킬로그램|킬로미터|코어|토큰|명))",
        r"(\b|입니다|이에요|이고|으로|에서|까지|부터|짜리|정도|[을를은는에의씩과와])"
    )).unwrap()
    });
    PHRASE.replace_all(source, |m: &Captures<'_>| {
        let phrase = &m[1];
        let prefix = &source[..m.get(0).unwrap().start()];
        // Keep established digit-based model inputs such as 150만 원 intact.
        if !phrase.contains([
            '일', '이', '삼', '사', '오', '육', '칠', '팔', '구', '십', '백', '천', '점',
        ]) || !phrase.contains(['억', '만', '조', '경', '십', '백', '천', '점'])
            || prefix.ends_with(['.', ',', '/', '-', '~'])
            || !technical::whole_start(source, prefix.len())
            || phrase.starts_with("이 ")
            || phrase.starts_with(|c: char| c.is_ascii_digit())
        {
            return m[0].to_owned();
        }
        match korean(phrase) {
            Some(value) => format!("{}{}", value.ko, &m[2]),
            None => m[0].to_owned(),
        }
    })
}

// A single spoken "point" can introduce a decimal or a remark. Require
// the explicit version label and at least two complete separators.
fn version_in_sentence(source: &str) -> Option<String> {
    use regex::Regex;
    use std::sync::LazyLock;

    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bversion +").unwrap());
    if !source
        .split_ascii_whitespace()
        .any(|w| w.eq_ignore_ascii_case("point"))
        || crate::models::quoted(source)
    {
        return None;
    }
    let mut markers = VERSION.find_iter(source);
    let start = markers.next()?.end();
    if markers.next().is_some() {
        return None;
    }
    let words = source[start..].to_ascii_lowercase();
    let mut end = 0;
    for word in words.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
        if word.is_empty()
            || !(word == "point"
                || word == "hundred"
                || word.starts_with(|c: char| c.is_ascii_digit())
                || SMALL.contains(&word)
                || TENS.contains(&word.split('-').next()?))
        {
            break;
        }
        end += word.len();
        if !words[end..].starts_with(' ') {
            break;
        }
        end += 1;
    }
    let raw = words[..end].trim_end();
    let rest = &words[raw.len()..];
    if raw.matches(" point ").count() < 2
        || rest.trim_start().starts_with("point ")
        || (raw.ends_with("hundred") && rest.starts_with(" and "))
        || rest
            .strip_prefix('.')
            .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
    {
        return None;
    }
    let version = english(raw)?;
    let mut text = source.to_owned();
    text.replace_range(start..start + raw.len(), &version.en);
    Some(text)
}

pub(crate) fn english_in_sentence(source: &str) -> Option<String> {
    let version = version_in_sentence(source);
    let text = version.as_deref().unwrap_or(source);
    compound_price(text)
        .or_else(|| terminal_amount(text))
        .or(version)
}

fn is_direction(text: &str) -> bool {
    let mut words = text.split_whitespace().rev();
    matches!(
        words.next(),
        Some(
            "rose"
                | "fell"
                | "grew"
                | "increased"
                | "decreased"
                | "dropped"
                | "declined"
                | "climbed"
        )
    ) && words.next().is_some()
}

pub(crate) fn direction_preview(text: &str) -> bool {
    text.strip_suffix("...").is_some_and(is_direction)
}

// A growing amount can gain another scale or a currency on the next
// update. Keep the direction of change, not a guessed price or unit.
pub(crate) fn pending_scale_direction(source: &str) -> Option<&str> {
    let body = source.trim_end_matches('.');
    let (direction, tail) = body.rsplit_once(" to ")?;
    if tail.len() > 512 || !is_direction(direction) || crate::models::quoted(source) {
        return None;
    }
    let words: Vec<_> = tail.split_whitespace().collect();
    if !words.iter().any(|w| EN_SCALES.contains(w)) {
        return None;
    }
    let words = words.strip_suffix(&["and"]).unwrap_or(&words);
    // A mixed trailing group may still gain a scale ("2 billion 470").
    let groups = match words {
        [groups @ .., last] if last.bytes().all(|b| b.is_ascii_digit()) => groups,
        _ => words,
    };
    en_integer(groups).map(|_| direction)
}

// A spoken scale can turn into an extra group of zeros in the final
// transcript. Flag the disagreement without guessing which reading is right.
pub(crate) fn scale_conflict(draft: &str, confirmed: &str) -> bool {
    let body = confirmed.trim_end_matches('.');
    let tail = body.rsplit(' ').next().unwrap_or_default();
    if !tail.contains(',') || tail.len() > 512 {
        return false;
    }
    let Some(number) = digits(tail) else {
        return false;
    };
    let Some(phrase) = draft
        .trim_end_matches('.')
        .strip_prefix(&body[..body.len() - tail.len()])
    else {
        return false;
    };
    if phrase.len() > 512 {
        return false;
    }
    let previous = if phrase
        .split_whitespace()
        .next_back()
        .is_some_and(|w| EN_SCALES.contains(&w))
    {
        en_value(phrase)
    } else if KO_SCALES.iter().any(|(unit, _)| phrase.ends_with(*unit)) {
        ko_integer(&phrase.replace(' ', ""))
    } else {
        None
    };
    previous.is_some_and(|n| {
        matches!(n.len().abs_diff(number.len()), 3 | 4)
            && n.trim_end_matches('0') == number.trim_end_matches('0')
    })
}

// Normalize the complete signed amount, preserving the unit,
// punctuation and any earlier figures. Avoid treating separate endpoints,
// decimals, or the verb in "won the vote" as compound integer amounts.
pub(super) fn compound_price(source: &str) -> Option<String> {
    let body = source.trim_end().trim_end_matches(['.', '!', '?']);
    let (head, unit) = body.rsplit_once(' ')?;
    if !matches!(
        unit.to_ascii_lowercase().as_str(),
        "won" | "krw" | "yen" | "jpy" | "dollars" | "usd" | "euros" | "eur" | "gbp"
    ) {
        return None;
    }
    if crate::models::quoted(source) {
        return None;
    }
    let lower = head.to_ascii_lowercase();
    let start = [
        " to ",
        " is ",
        " was ",
        " reached ",
        " totals ",
        " cost ",
        " costs ",
    ]
    .iter()
    .filter_map(|sep| lower.rfind(sep).map(|i| i + sep.len()))
    .max()
    .unwrap_or(0);
    let phrase = &lower[start..];
    if phrase.len() > 512 {
        return None;
    }
    let (raw, prefix) = sign(phrase);
    let words: Vec<_> = raw.split_whitespace().collect();
    if !EN_SCALES.contains(words.last()?)
        || words
            .iter()
            .filter(|w| EN_SCALES.contains(w))
            .nth(1)
            .is_none()
    {
        return None;
    }
    let value = en_integer(&words)?;
    Some(format!(
        "{}{prefix}{}{}",
        &source[..start],
        grouped(&value),
        &source[head.len()..]
    ))
}

fn terminal_amount(source: &str) -> Option<String> {
    // A reporting verb fixes the beginning. Require a terminal quantity
    // and unit, so "won" in "won the vote" cannot change the meaning.
    let s = source.trim_end();
    let body = s.strip_suffix('.').unwrap_or(s);
    let (before, amount) = [
        " is ",
        " was ",
        " costs ",
        " cost ",
        " weighs ",
        " totals ",
        " reached ",
        " requires ",
        " uses ",
    ]
    .iter()
    .find_map(|sep| body.rsplit_once(sep))?;
    if before.is_empty() || amount.len() > 512 || !amount.contains(' ') || !amount.is_ascii() {
        return None;
    }
    let parsed = english(amount)?;
    if !parsed.en.ends_with(char::is_alphabetic) && !parsed.en.ends_with('%') {
        return None;
    }
    let mut result = source.to_owned();
    result.replace_range(body.len() - amount.len()..body.len(), &parsed.en);
    (result != source).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_checks_require_the_same_phrase_and_a_whole_group_difference() {
        for (draft, confirmed) in [
            (
                "Revenue rose to 2 billion 470 million",
                "Revenue rose to 2,470,000,000,000.",
            ),
            ("It was three million.", "It was 3,000."),
            ("매출은 24억 7천만", "매출은 24,700,000,000,000."),
            ("삼억", "300,000."),
        ] {
            assert!(scale_conflict(draft, confirmed), "{draft}");
        }
        for (draft, confirmed) in [
            (
                "Revenue rose to 2 billion 470 million",
                "Revenue rose to 2,470,000,000.",
            ),
            (
                "Revenue rose to 2 billion",
                "Revenue rose to 2,470,000,000.",
            ),
            ("Revenue rose to 2 billion", "Costs rose to 2,000,000."),
            ("Revenue rose to 2", "Revenue rose to 2,000."),
            ("It was 2 million", "It was 2,000 users."),
            ("It was 2 million", "It was 20,00."),
            ("2 million", "2,000.50"),
            ("24억 7천만", "2,470,000,000."),
            ("24억 7천만", "2,470,000,000,000원."),
            ("", "2,470,000,000,000."),
        ] {
            assert!(!scale_conflict(draft, confirmed), "{draft}");
        }
    }

    #[test]
    fn bidirectional_scale_and_unit_matrix() {
        for (ko, en, k, e) in [
            (
                "일 억 오 천만 원.",
                "One hundred and fifty million won.",
                "150,000,000원",
                "150,000,000 won",
            ),
            (
                "1억 5천만 엔",
                "150 million yen",
                "150,000,000엔",
                "150,000,000 yen",
            ),
            (
                "삼백이십육만 칠천 오백이십일.",
                "Three million two hundred sixty-seven thousand five hundred twenty-one.",
                "3,267,521",
                "3,267,521",
            ),
            ("어 십육점구는.", "Sixteen point nine.", "16.9", "16.9"),
            (
                "마이너스 영점 영오 퍼센트",
                "minus zero point zero five percent",
                "-0.05%",
                "-0.05%",
            ),
            (
                "일점오억 원",
                "150 million won",
                "150,000,000원",
                "150,000,000 won",
            ),
            (
                "일조 이천억 원",
                "1.2 trillion won",
                "1,200,000,000,000원",
                "1,200,000,000,000 won",
            ),
            (
                "이십억 달러",
                "two billion dollars",
                "2,000,000,000달러",
                "2,000,000,000 dollars",
            ),
            (
                "일경 원",
                "ten quadrillion won",
                "10,000,000,000,000,000원",
                "10,000,000,000,000,000 won",
            ),
            (
                "구십구점구 퍼센트",
                "ninety-nine point nine percent",
                "99.9%",
                "99.9%",
            ),
            (
                "이백오십 밀리초",
                "two hundred fifty milliseconds",
                "250밀리초",
                "250 milliseconds",
            ),
            ("삼십이 기가바이트", "Thirty-two gigabytes.", "32GB", "32GB"),
            ("팔 메가비트", "eight megabits", "8Mb", "8Mb"),
            ("팔 메가바이트", "eight megabytes", "8MB", "8MB"),
            (
                "오점오 킬로미터",
                "five point five kilometers",
                "5.5km",
                "5.5km",
            ),
            ("십육 코어", "sixteen cores", "16코어", "16 cores"),
        ] {
            for amount in [
                korean(ko).unwrap_or_else(|| panic!("{ko}")),
                english(en).unwrap_or_else(|| panic!("{en}")),
            ] {
                assert_eq!(
                    (amount.ko.as_str(), amount.en.as_str()),
                    (k, e),
                    "{ko} / {en}"
                );
            }
        }
    }

    #[test]
    fn a_spaced_two_needs_the_same_explicit_won_amount_in_the_last_draft() {
        for (scale, expected) in [
            ("만", "20,000"),
            ("십만", "200,000"),
            ("백만", "2,000,000"),
            ("천만", "20,000,000"),
            ("억", "200,000,000"),
            ("조", "2,000,000,000,000"),
        ] {
            let mut current = format!("예산은 이 {scale} 원입니다.");
            restore_won_spacing(&format!("예산은 2{scale} 원입니다."), &mut current);
            assert_eq!(current, format!("예산은 이{scale} 원입니다."));
            assert_eq!(
                korean_in_sentence(&current),
                format!("예산은 {expected}원입니다.")
            );
        }
        for previous in [
            "",
            "예산은 이천.",
            "예산은 2백만 원입니다.",
            "예산은 3천만 원입니다.",
            "비용은 2천만 원입니다.",
            "예산은 2천만 원이 아닙니다.",
            "예산은 12천만 원입니다.",
        ] {
            let mut text = String::from("예산은 이 천만 원입니다.");
            restore_won_spacing(previous, &mut text);
            assert_eq!(text, "예산은 이 천만 원입니다.");
        }
    }

    #[test]
    fn sentence_boundaries() {
        assert_eq!(
            korean_in_sentence("이번 예산은 일 억 오 천만 원입니다."),
            "이번 예산은 150,000,000원입니다."
        );
        assert_eq!(
            korean_in_sentence("이 서버는 십육 기가바이트입니다."),
            "이 서버는 16GB입니다."
        );
        assert_eq!(
            english_in_sentence("The budget is one hundred and fifty million won.").as_deref(),
            Some("The budget is 150,000,000 won.")
        );
        assert_eq!(
            english_in_sentence("The server requires sixteen gigabytes.").as_deref(),
            Some("The server requires 16GB.")
        );
        for s in [
            "The price is between ten and twenty dollars.",
            "The team won the game.",
            "Version 1.2.3.",
            "It was five to ten seconds.",
        ] {
            assert_eq!(english_in_sentence(s), None);
        }
        for s in [
            "원인 분석을 해 주세요.",
            "지난달 버스는 만원이었어요.",
            "일억 이억 원입니다.",
            "사원 모집",
            "이만 원인 분석을 끝내죠.",
        ] {
            assert_eq!(korean_in_sentence(s), s);
        }
    }

    #[test]
    fn versions_keep_separators() {
        assert_eq!(
            english("Zero point one point twelve.").unwrap().ko,
            "0.1.12"
        );
        assert_eq!(english("16.").unwrap().ko, "16");
        assert_eq!(korean("영점 일.").unwrap().en, "0.1");
        assert_eq!(korean("영 퍼센트.").unwrap().en, "0%");
        assert_eq!(korean("두 시간.").unwrap().en, "2 hours");
        assert_eq!(korean("십일.").unwrap().en, "11");
        assert_eq!(korean("십 일.").unwrap().en, "11");
        assert_eq!(english("Two days.").unwrap().ko, "2일");
        for (source, expected) in [
            ("Version eight point zero point five.", "Version 8.0.5."),
            (
                "Version two point seven point two requires sixteen gigabytes.",
                "Version 2.7.2 requires 16GB.",
            ),
            (
                "Use version one point twenty-two point three now.",
                "Use version 1.22.3 now.",
            ),
            (
                "Install version three point eleven point zero?",
                "Install version 3.11.0?",
            ),
        ] {
            assert_eq!(english_in_sentence(source).as_deref(), Some(expected));
        }
        for text in [
            "Use version control.",
            "Version 1.2.3.",
            "Version one point two.",
            "Version one point two point",
            "Version one point two point three point four point five.",
            "Version one point two point three.4",
            "Version one point two point three  point four.",
            "Version one point two point one hundred and two.",
            "Conversion one point two point three.",
            "He said \"version one point two point three\".",
        ] {
            assert_eq!(english_in_sentence(text), None, "{text}");
        }
    }

    #[test]
    fn every_unit_roundtrips() {
        for &(ko, en) in UNITS {
            let phrase = format!("십육 {ko}");
            let a = korean(&phrase).unwrap_or_else(|| panic!("{phrase}"));
            let b = english(&a.en).unwrap_or_else(|| panic!("{}", a.en));
            assert_eq!(a.ko, b.ko, "{ko}/{en}");
            assert_eq!(a.en, b.en, "{ko}/{en}");
        }
    }

    #[test]
    fn incomplete_and_ambiguous_phrases_fall_back() {
        for s in [
            "사원",
            "만원입니다.",
            "백일",
            "천사",
            "이 버전",
            "이해",
            "일억 이억 원",
            "십백 원",
            "이만 삼억",
            "삼천만 만 원",
            "삼점.",
            "일점이 버전",
            "이 코어",
            "한 가지",
            "이 분",
            "이십 대 일",
            "구분",
            "이십만 원인 분석",
            "이천이십육년 삼월",
            "일 억 또는 이 억 원",
        ] {
            assert!(korean(s).is_none(), "{s}");
        }
        for s in [
            "one won the game",
            "one two",
            "one million million won",
            "five to seven",
            "sixty-seven-eight",
            "four and a half",
            "v1.0.1",
            "one thousand two million",
            "one hundred and",
            "one hundred hundred",
            "one point",
            "one crore",
            "5-8 GB",
            "10,00 won",
            "1,2.3 GB",
            "-1-2",
        ] {
            assert!(english(s).is_none(), "{s}");
        }
    }
}
