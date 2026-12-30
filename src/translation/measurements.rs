//! Literal number, currency and time comparisons for local translation review.

fn ones(word: &str) -> Option<usize> {
    [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ]
    .iter()
    .position(|name| word.eq_ignore_ascii_case(name))
    .map(|i| i + 1)
}

fn tens_and_ones(tens: &str, digit: &str) -> Option<usize> {
    let index = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ]
    .iter()
    .position(|name| tens.eq_ignore_ascii_case(name))?;
    Some((index + 2) * 10 + ones(digit)?)
}

// A complete hyphenated cardinal can be rendered without inference.
pub(super) fn standalone_cardinal(source: &str) -> Option<String> {
    let source = source.trim();
    let word = source.strip_suffix(['.', '!', '?']).unwrap_or(source);
    let (tens, digit) = word.split_once('-')?;
    let value = tens_and_ones(tens, digit)?;
    Some(format!("{value}{}", &source[word.len()..]))
}

// Only plain words may surround the amount. In particular, don't convert
// the tail of a range, signed value, year, fraction or larger price.
fn price_neighbor(word: &str) -> bool {
    (word.len() > 1 || matches!(word, "i" | "a"))
        && word.bytes().all(|b| b.is_ascii_alphabetic())
        && !super::cardinal(word)
        && !matches!(
            word,
            "trillion"
                | "point"
                | "minus"
                | "negative"
                | "plus"
                | "positive"
                | "from"
                | "between"
                | "through"
                | "to"
                | "or"
                | "and"
                | "half"
                | "quarter"
                | "quarters"
                | "dollar"
                | "dollars"
                | "cents"
        )
}

// Accept a terminal amount ("forty-seven dollars") or one modifying a
// single noun ("forty-seven dollar ticket"). Keep the original unit spelling.
fn spoken_dollars(source: &str) -> Option<String> {
    let text = source.trim_end();
    let body = text.strip_suffix(['.', '!', '?']).unwrap_or(text);
    let (head, last) = body.rsplit_once(' ')?;
    let (head, attributive) = if last.eq_ignore_ascii_case("dollars") {
        (head, false)
    } else {
        let (head, unit) = head.rsplit_once(' ')?;
        if !unit.eq_ignore_ascii_case("dollar") || !price_neighbor(&last.to_ascii_lowercase()) {
            return None;
        }
        (head, true)
    };
    let lower = head.to_ascii_lowercase();
    let words: Vec<_> = lower.split(' ').collect();
    let (prefix, (tens, digit)) = match words.as_slice() {
        [prefix @ .., pair] if pair.contains('-') => (prefix, pair.split_once('-')?),
        // "Twenty five dollar tickets" might mean twenty tickets at $5.
        [prefix @ .., tens, digit] if !attributive => (prefix, (*tens, *digit)),
        _ => return None,
    };
    let mut amount = tens_and_ones(tens, digit)?;
    let prefix = match prefix {
        [lead @ .., digit, "hundred"] | [lead @ .., digit, "hundred", "and"] => {
            amount += 100 * ones(digit)?;
            lead
        }
        _ => prefix,
    };
    if !prefix.iter().all(|word| price_neighbor(word)) {
        return None;
    }
    let start = prefix.iter().map(|word| word.len() + 1).sum::<usize>();
    Some(format!(
        "{}{amount}{}",
        &source[..start],
        &source[head.len()..]
    ))
}

// The glossary keys already matched complete terms in the original source.
// A registered name containing the number must not acquire a numeric obligation.
pub(super) fn spoken_price_in_term(source: &str, terms: &[(String, String)]) -> bool {
    if terms.is_empty() {
        return false;
    }
    let Some(price) = super::amount::compound_price(source).or_else(|| normalized_price(source))
    else {
        return false;
    };
    let normalized = price.to_ascii_lowercase();
    terms
        .iter()
        .any(|(term, _)| !normalized.contains(&term.to_ascii_lowercase()))
}

// Use the ISO code only on the model input. Review and glossary matching
// still need the original currency name.
pub(super) fn prompt_price(source: &str) -> Option<String> {
    use std::sync::LazyLock;
    static RAND: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)(?:^|\s)[0-9]{1,3}(?:(?:,[0-9]{3}){1,4}|",
            r"(?:\.[0-9]{1,3})? (?:thousand|million|billion)) (rand)(?:$|[\s.,!?;:])"
        ))
        .unwrap()
    });
    let price = normalized_price(source);
    let text = price.as_deref().unwrap_or(source);
    if let Some(currency) = RAND.captures(text).and_then(|c| c.get(1))
        && !crate::models::quoted(text)
    {
        let range = currency.range();
        let mut prompt = price.unwrap_or_else(|| source.to_owned());
        prompt.replace_range(range, "ZAR");
        return Some(prompt);
    }
    price
}

// Normalize only one unambiguous amount. Preserve the original caption.
pub(super) fn normalized_price(source: &str) -> Option<String> {
    if !source.bytes().any(|b| b.is_ascii_digit()) {
        let price = spoken_dollars(source);
        if price.is_some() || !source.contains('-') {
            return price;
        }
    }
    if source.contains(['/', '–', '—', '$', '£', '€']) || crate::models::quoted(source) {
        return None;
    }
    let lower = source.to_ascii_lowercase();
    fractional_price(source, &lower).or_else(|| negative_price(source, &lower))
}

// A mixed fraction belongs to the scale only when the currency follows it.
fn fractional_price(source: &str, lower: &str) -> Option<String> {
    let (left, tail) = lower.split_once(" and ")?;
    let whole = left.split_whitespace().next_back()?;
    let prefix = left.strip_suffix(whole)?;
    if prefix
        .split_whitespace()
        .next_back()
        .is_some_and(|word| !price_neighbor(word))
    {
        return None;
    }
    let digits = lower.bytes().filter(u8::is_ascii_digit).count();
    let value = if let Some((tens, digit)) = whole.split_once('-') {
        if digits != 0 || !prefix.split_whitespace().all(price_neighbor) {
            return None;
        }
        tens_and_ones(tens, digit)?
    } else if digits == whole.len()
        && digits <= 3
        && !whole.starts_with('0')
        && whole.bytes().all(|b| b.is_ascii_digit())
        && !prefix.split_whitespace().any(|word| {
            matches!(
                word,
                "between" | "from" | "point" | "minus" | "negative" | "or" | "to"
            )
        })
    {
        whole.parse().ok()?
    } else {
        return None;
    };
    let (fraction, decimal) = [
        ("a quarter ", ".25"),
        ("a half ", ".5"),
        ("three quarters ", ".75"),
    ]
    .into_iter()
    .find(|(form, _)| tail.starts_with(form))?;
    let scale = &tail[fraction.len()..];
    price_scale(scale)?;
    let start = source.len() - scale.len();
    let mut result = source.to_owned();
    result.replace_range(prefix.len()..start, &format!("{value}{decimal} "));
    Some(result)
}

fn price_scale(scale: &str) -> Option<&str> {
    let (magnitude, rest) = scale.split_once(' ')?;
    let currency = rest.split(|c: char| !c.is_ascii_alphabetic()).next()?;
    let suffix = &rest[currency.len()..];
    (matches!(magnitude, "thousand" | "million" | "billion")
        && matches!(
            currency,
            "dollar"
                | "dollars"
                | "euros"
                | "euro"
                | "pounds"
                | "yen"
                | "usd"
                | "eur"
                | "gbp"
                | "jpy"
                | "rand"
                | "zar"
                | "krw"
                | "won"
        )
        && (currency != "won" || won_currency(rest) || scaled_won_in_period(rest))
        && (suffix.is_empty() || suffix.starts_with([' ', '.', ',', '!', '?', ';', ':'])))
    .then_some(magnitude)
}

// A signed integer avoids asking the translator to retain a sign while
// converting between powers of a thousand and Korean powers of ten thousand.
fn negative_price(source: &str, lower: &str) -> Option<String> {
    let start = lower.find(|c: char| c.is_ascii_digit())?;
    let prefix = &lower[..start];
    let before = ["negative ", "minus ", "-", "−"]
        .into_iter()
        .find_map(|sign| prefix.strip_suffix(sign))?;
    if !before.is_empty()
        && (!before.ends_with(' ')
            || !matches!(
                before.split_whitespace().next_back()?,
                "of" | "is" | "was" | "at" | "reached" | "totaled"
            ))
    {
        return None;
    }
    let (literal, scale) = lower[start..].split_once(' ')?;
    let (whole, fraction) = literal.split_once('.').unwrap_or((literal, "0"));
    if whole.is_empty()
        || whole.len() > 3
        || (whole.len() > 1 && whole.starts_with('0'))
        || fraction.is_empty()
        || fraction.len() > 3
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
        || scale.bytes().any(|b| b.is_ascii_digit())
    {
        return None;
    }
    let magnitude = price_scale(scale)?;
    let (amount, unit) = measurement(literal.to_owned(), "", scale, BareScales::Off);
    if unit.is_none() || amount == "0" || amount == literal {
        return None;
    }
    let mut grouped = String::from("-");
    for (i, c) in amount.char_indices() {
        if i > 0 && (amount.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let mut result = source.to_owned();
    result.replace_range(
        before.len()..source.len() - scale.len() + magnitude.len(),
        &grouped,
    );
    Some(result)
}

pub(crate) fn important_numbers(text: &str) -> Vec<String> {
    measurements(text)
        .into_iter()
        .map(|(value, _)| value)
        .collect()
}

// Use the same spoken amounts that can become digits in the displayed text.
fn revision_amount(text: &str) -> Option<std::borrow::Cow<'_, str>> {
    if text.bytes().any(|c| c.is_ascii_digit()) {
        return Some(text.into());
    }
    let normalized = if text.is_ascii() {
        super::amount::english_in_sentence(text)
            .or_else(|| spoken_dollars(text))
            .or_else(|| super::amount::english(text).map(|amount| amount.en))
    } else {
        super::display_source(text)
    }?;
    normalized
        .bytes()
        .any(|c| c.is_ascii_digit())
        .then(|| normalized.into())
}

// A growing transcript may add quantities after the translated prefix.
// Values that were already shown must retain their order, sign and unit.
pub(crate) fn measurements_changed(translated: &str, current: &str) -> bool {
    use std::borrow::Cow;
    if translated.is_empty() || translated == current {
        return false;
    }
    let Some(prior) = revision_amount(translated) else {
        return false;
    };
    // A spoken price may only be identifiable at the end of a sentence.
    let revised = match (&prior, current.strip_prefix(translated)) {
        (Cow::Owned(amount), Some(suffix)) => Cow::Owned(format!("{amount}{suffix}")),
        _ => revision_amount(current).unwrap_or_default(),
    };
    let (translated, current) = (prior.as_ref(), revised.as_ref());
    let values = |text: &str| review_measurements(&text.to_ascii_lowercase(), BareScales::Revision);
    let previous = values(translated);
    let next = values(current);
    if !next.starts_with(&previous) {
        return true;
    }
    // A new subject can reuse the old number before correcting the original.
    fn subject(text: &str) -> impl Iterator<Item = char> {
        text.chars()
            .take_while(|c| !c.is_ascii_digit())
            .filter(|c| c.is_alphabetic())
            .map(|c| c.to_ascii_lowercase())
    }
    if next.len() > previous.len() && !subject(translated).eq(subject(current)) {
        return true;
    }
    // Folding case loses the distinction between MB/s and Mb/s.
    if let Some((_, scale, unit)) = data_rate(translated)
        && !current.starts_with(&translated[..unit.end()])
    {
        return data_rate(current).is_none_or(|(_, new_scale, new_unit)| {
            scale != new_scale || unit.as_str() != new_unit.as_str()
        });
    }
    false
}

// Review folds case, which would erase the difference between MB/s and Mb/s.
// Only fix a single, explicit rate when the value and SI prefix survived.
// A different value may be a legitimate conversion (1 MB/s = 8 Mbps).
pub(crate) fn preserve_rate(source: &str, target: &str) -> Option<String> {
    let (value, scale, unit) = data_rate(source)?;
    let (actual, prefix, translated) = data_rate(target)?;
    let bytes = |unit: &str| unit.starts_with('B') || matches!(unit, "byte" | "바이트");
    if value != actual || scale != prefix || bytes(unit.as_str()) == bytes(translated.as_str()) {
        return None;
    }
    let replacement = match translated.as_str() {
        "bit" => "byte",
        "byte" => "bit",
        "비트" => "바이트",
        "바이트" => "비트",
        "B" => "b",
        "b" => "B",
        "B/s" | "Bps" => "bps",
        "b/s" | "bps" => "B/s",
        _ => return None,
    };
    let mut result = target.to_owned();
    result.replace_range(translated.range(), replacement);
    Some(result)
}

fn data_rate(text: &str) -> Option<(&str, char, regex::Match<'_>)> {
    use std::sync::LazyLock;
    static RATE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?:([0-9]+(?:\.[0-9]+)?) *)?",
            r"(?:([kKMG])([bB](?:/s|ps)?)|",
            r"(kilo|mega|giga)(bit|byte)s? per second|",
            r"(킬로|메가|기가)(비트|바이트)(?<per_second>/초)?)",
            r"(?:에서|까지|부터|으로|입니다|였습니다|예요|였어요|[가이은는에로을를의와과도만])?\b"
        ))
        .unwrap()
    });
    if !["/s", "ps", "per second", "/초", "초당"]
        .iter()
        .any(|s| text.contains(s))
    {
        return None;
    }
    let mut rates = RATE.captures_iter(text);
    let rate = rates.next()?;
    let value = rate.get(1)?;
    let index = [2, 4, 6].into_iter().find(|&i| rate.get(i).is_some())?;
    let unit = rate.get(index + 1)?;
    // A capacity becomes a rate only immediately after a standalone 초당.
    // Check the boundary before that prefix to exclude e.g. 밀리초당.
    let needs_prefix = match unit.as_str() {
        "b" | "B" => true,
        "비트" | "바이트" => rate.name("per_second").is_none(),
        _ => false,
    };
    let before = &text[..value.start()];
    let before = if needs_prefix {
        before.trim_end().strip_suffix("초당")?
    } else {
        before
    };
    let after = &text[rate.get(0)?.end()..];
    if rates.next().is_some()
        || before.contains(char::is_numeric)
        || after.contains(char::is_numeric)
        || !standalone_value(before, after, &[])
        || !value.as_str().bytes().any(|c| matches!(c, b'1'..=b'9'))
        || crate::models::quoted(text)
    {
        return None;
    }
    let scale = match &rate[index] {
        "k" | "K" | "kilo" | "킬로" => 'k',
        "M" | "mega" | "메가" => 'M',
        "G" | "giga" | "기가" => 'G',
        _ => return None,
    };
    Some((value.as_str(), scale, unit))
}

#[derive(PartialEq)]
pub(super) enum Unit {
    Millisecond,
    Percent,
    PercentagePoint,
    BasisPoint,
    BitsPerSecond,
    Bps,
    Dollar,
    Pound,
    Euro,
    Won,
    Yen,
    Rand,
    Clock,
    BareScale,
    Quantity(Quantity),
}

impl Unit {
    pub(super) fn is_currency(&self) -> bool {
        matches!(
            self,
            Self::Dollar | Self::Pound | Self::Euro | Self::Won | Self::Yen | Self::Rand
        )
    }
}

#[derive(PartialEq)]
pub(super) enum Quantity {
    Second,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Year,
    Gram,
    Kilogram,
    Meter,
    Kilometer,
    Person,
    Event,
    Token,
}

impl Quantity {
    pub(super) fn duration(&self) -> Option<&'static str> {
        Some(match self {
            Self::Second => "초",
            Self::Minute => "분",
            Self::Hour => "시간",
            Self::Day => "일",
            Self::Week => "주",
            Self::Month => "개월",
            Self::Year => "년",
            _ => return None,
        })
    }
}

fn amount_boundary(rest: &str) -> bool {
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with(['.', ',', '?', '!', ':', ';', ')'])
}

// In "2 won the vote" and "1 million won't fit", won is not a currency.
// Require an amount boundary or a price qualifier after an unlabelled won.
fn won_currency(text: &str) -> bool {
    text.strip_prefix("won").is_some_and(|rest| {
        amount_boundary(rest)
            || ["per ", "each", "in ", "for ", "on "]
                .iter()
                .any(|s| rest.starts_with(' ') && rest.trim_start().starts_with(s))
    })
}

// Require both a scale and a complete reporting or billing period.
// "2 won last year" and "2 million won a year's subscription" use the verb.
fn scaled_won_in_period(text: &str) -> bool {
    let Some((when, period)) = text
        .strip_prefix("won ")
        .and_then(|rest| rest.trim_start().split_once(char::is_whitespace))
    else {
        return false;
    };
    let units: &[&str] = match when {
        "last" | "this" | "next" => &["week", "month", "quarter", "year"],
        "a" => &["day", "week", "month", "quarter", "year"],
        "an" => &["hour"],
        _ => return false,
    };
    let period = period.trim_start();
    units
        .iter()
        .any(|unit| period.strip_prefix(unit).is_some_and(amount_boundary))
}

fn korean_unit(text: &str, name: &str) -> bool {
    text.strip_prefix(name).is_some_and(|rest| {
        !rest.starts_with(char::is_alphanumeric)
            || rest.starts_with([
                '을', '를', '이', '가', '에', '간', '씩', '만', '로', '의', '과', '와', '은', '는',
            ])
            || ["으로", "입니다", "까지", "부터", "동안"]
                .iter()
                .any(|ending| rest.starts_with(ending))
    })
}

// A duration can take a particle or a time suffix, but must not be
// inferred from the first syllable of e.g. 주문, 해결 or 달러.
pub(super) fn korean_duration(text: &str, name: &str) -> bool {
    let unit = if name == "주" && text.starts_with("주일") {
        "주일"
    } else {
        name
    };
    korean_unit(text, unit)
        || text.strip_prefix(unit).is_some_and(|rest| {
            rest.starts_with(['도', '째', '쯤', '치'])
                || ["가량", "밖에", "마다", "짜리", "정도", "전", "후", "뒤"]
                    .iter()
                    .any(|suffix| rest.starts_with(suffix))
        })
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
        || tail
            .strip_prefix('%')
            .or_else(|| tail.strip_prefix("퍼센트"))
            .is_some_and(|s| s.trim_start().starts_with("포인트"))
    {
        Some(Unit::PercentagePoint)
    } else if tail.starts_with('%') || starts("percent") || tail.starts_with("퍼센트") {
        Some(Unit::Percent)
    } else if starts("bps") {
        // Both basis points and bits per second can be abbreviated bps.
        Some(Unit::Bps)
    } else if starts("bits per second")
        || starts("bit per second")
        || starts("bit/s")
        || tail.starts_with("비트/초")
        || (before.trim_end().ends_with("초당") && tail.starts_with("비트"))
    {
        Some(Unit::BitsPerSecond)
    } else if starts("bp")
        || tail.starts_with("basis point")
        || tail.starts_with("베이시스")
        || tail.starts_with("기준점")
    {
        Some(Unit::BasisPoint)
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
        || tail.starts_with("미국 달러")
    {
        Some(Unit::Dollar)
    } else if before.trim_end().ends_with('£') || starts("gbp") || tail.starts_with("파운드") {
        Some(Unit::Pound)
    } else if before.trim_end().ends_with('€')
        || starts("eur")
        || starts("euro")
        || starts("euros")
        || tail.starts_with("유로")
    {
        Some(Unit::Euro)
    } else if before.trim_end().ends_with('₩')
        || starts("krw")
        || starts("korean won")
        || starts("south korean won")
        || won_currency(tail)
        || tail.starts_with("원")
    {
        Some(Unit::Won)
    } else if starts("rand") || starts("zar") || korean_unit(tail, "랜드") {
        Some(Unit::Rand)
    } else if starts("yen")
        || starts("jpy")
        || (after != tail && korean_unit(tail, "엔"))
        // Bare attached 엔 can contract 에는. Require a distinct following
        // particle and a word boundary to disambiguate it from that contraction.
        || ["엔에", "엔으로", "엔에서", "엔을", "엔은", "엔이", "엔입니다"]
            .iter()
            .any(|suffix| after.strip_prefix(suffix).is_some_and(|rest| !rest.starts_with(char::is_alphanumeric)))
    {
        // The ¥ symbol is also used for yuan.
        Some(Unit::Yen)
    } else if korean_unit(tail, "주일") {
        Some(Unit::Quantity(Quantity::Week))
    } else if korean_unit(tail, "달") {
        // Check 달러 before the shorter word 달.
        Some(Unit::Quantity(Quantity::Month))
    } else {
        // Only compare explicit units. Short forms such as m can also mean minutes.
        let quantity = [
            ("second", "초", Quantity::Second),
            ("minute", "분", Quantity::Minute),
            ("hour", "시간", Quantity::Hour),
            ("day", "일", Quantity::Day),
            ("week", "주", Quantity::Week),
            ("month", "개월", Quantity::Month),
            ("year", "년", Quantity::Year),
            ("gram", "그램", Quantity::Gram),
            ("kilogram", "킬로그램", Quantity::Kilogram),
            ("meter", "미터", Quantity::Meter),
            ("kilometer", "킬로미터", Quantity::Kilometer),
        ];
        quantity.into_iter().find_map(|(name, korean, unit)| {
            let explicit = tail.strip_prefix(name).is_some_and(|suffix| {
                let rest = suffix.strip_prefix('s').unwrap_or(suffix);
                !rest.starts_with(|ch: char| ch.is_ascii_alphabetic())
            });
            (explicit || korean_unit(tail, korean)).then_some(Unit::Quantity(unit))
        })
    }
}

// A scale needs a classifier. Without one, 만 can be the Korean particle
// for "only". Keep plain values untyped so abbreviated counts still work.
fn scaled_unit(before: &str, rest: &str) -> Option<Unit> {
    let tail = rest.trim_start();
    if let Some(unit) = adjacent_unit(before, rest) {
        return (!matches!(
            unit,
            Unit::Percent | Unit::PercentagePoint | Unit::BasisPoint
        ))
        .then_some(unit);
    }
    // Permit a short modifier only before an explicit count noun, e.g.
    // "two million monthly active users". Never skip an arbitrary word.
    let mut words = tail.split_whitespace();
    let mut word = words.next()?;
    for _ in 0..2 {
        if !matches!(
            word,
            "active"
                | "daily"
                | "monthly"
                | "weekly"
                | "registered"
                | "paying"
                | "new"
                | "unique"
                | "활성"
                | "일간"
                | "월간"
                | "주간"
                | "신규"
                | "유료"
        ) {
            break;
        }
        word = words.next()?;
    }
    if ["사용자", "이용자", "구독자"]
        .iter()
        .any(|noun| korean_unit(word, noun))
    {
        return Some(Unit::Quantity(Quantity::Person));
    }
    let word = word.split(|c: char| !c.is_ascii_alphabetic()).next()?;
    let quantity = match word {
        "pound" | "pounds" | "lb" | "lbs" => return Some(Unit::Pound),
        "won" if scaled_won_in_period(tail) => return Some(Unit::Won),
        "users" | "customers" | "people" | "employees" | "subscribers" => Quantity::Person,
        "views" | "downloads" | "requests" | "orders" | "transactions" => Quantity::Event,
        "tokens" => Quantity::Token,
        _ if korean_unit(tail, "명") || korean_unit(tail, "사람") => Quantity::Person,
        _ if korean_unit(tail, "회") || korean_unit(tail, "건") => Quantity::Event,
        _ if korean_unit(tail, "토큰") => Quantity::Token,
        _ => return None,
    };
    Some(Unit::Quantity(quantity))
}

#[derive(Clone, Copy)]
pub(super) enum BareScales<'a> {
    Off,
    English,
    Revision,
    Korean(&'a [(String, Option<Unit>)]),
}

impl BareScales<'_> {
    fn accepts(self, scale: &str, rest: &str, value: &str) -> bool {
        match self {
            Self::Off => false,
            Self::English => !scale.is_empty() && scale.is_ascii() && amount_boundary(rest),
            // When comparing two source revisions a new scale alone makes
            // a previous draft unsafe. It need not name the item counted.
            Self::Revision => !scale.is_empty(),
            Self::Korean(original) => {
                // 만 can mean "only". Require the exact expanded source value,
                // even if another amount in the same caption uses a scale.
                let complete = amount_boundary(rest)
                    || ["입니다", "이에요", "이었습니다", "이다"]
                        .iter()
                        .any(|ending| rest.strip_prefix(ending).is_some_and(amount_boundary));
                complete
                    && original
                        .iter()
                        .any(|(n, u)| n == value && *u == Some(Unit::BareScale))
            }
        }
    }
}

// Compare powers of ten exactly. Floating point rounding can turn a changed
// amount into an apparent match. Never scale a bare Korean particle such as 만.
fn measurement(
    mut literal: String,
    before: &str,
    after: &str,
    bare: BareScales<'_>,
) -> (String, Option<Unit>) {
    let tail = after.trim_start();
    if !literal.starts_with(['+', '-'])
        && let Some(prefix) = before.trim_end().strip_suffix(['$', '£', '€', '₩'])
    {
        if let Some(sign @ ('-' | '−' | '+')) = prefix.chars().next_back()
            && !prefix[..prefix.len() - sign.len_utf8()].ends_with(|c: char| c.is_ascii_digit())
        {
            literal.insert(0, if sign == '+' { '+' } else { '-' });
        } else if prefix.ends_with(char::is_whitespace)
            && prefix
                .split_whitespace()
                .next_back()
                .is_some_and(|word| word.eq_ignore_ascii_case("positive"))
        {
            literal.insert(0, '+');
        }
    }
    for (scale, exponent) in [
        ("thousand", 3usize),
        ("million", 6),
        ("billion", 9),
        ("trillion", 12),
        ("만", 4),
        ("백만", 6),
        ("천만", 7),
        ("천", 3),
        ("억", 8),
        ("조", 12),
    ] {
        let Some(rest) = tail.strip_prefix(scale) else {
            continue;
        };
        if rest.starts_with(|ch: char| ch.is_ascii_alphabetic()) {
            continue;
        }
        let unit = scaled_unit(before, rest);
        if unit.is_none() && matches!(bare, BareScales::Off) {
            continue;
        }
        let fraction = literal.split_once('.').map_or(0, |(_, part)| part.len());
        if let Some(zeros) = exponent.checked_sub(fraction)
            && let Ok(digits) = literal
                .trim_start_matches(['+', '-'])
                .replace('.', "")
                .parse::<u128>()
            && let Some(amount) = digits.checked_mul(10_u128.pow(zeros as u32))
        {
            let sign = &literal[..usize::from(literal.starts_with(['+', '-']))];
            let value = format!("{sign}{amount}");
            if unit.is_some() {
                return (value, unit);
            }
            if bare.accepts(scale, rest, &value) {
                return (value, Some(Unit::BareScale));
            }
        }
    }
    // A full digit rendering also needs an explicit boundary. An unknown
    // suffix (including ambiguous attached 엔) is not evidence of a bare value.
    let unit = adjacent_unit(before, after)
        .or_else(|| bare.accepts("", after, &literal).then_some(Unit::BareScale));
    (literal, unit)
}

// Both ".5" and "09:30" also occur in codes and version strings. Only
// infer an omitted zero or a meridiem at a value boundary.
pub(super) fn standalone_value(before: &str, rest: &str, extra_labels: &[&str]) -> bool {
    if before.ends_with(|c: char| !c.is_whitespace() && !"([{\"'“‘=<>".contains(c))
        || rest.starts_with([':', '/', '_'])
        || rest
            .strip_prefix('.')
            .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
    {
        return false;
    }
    let split = |c: char| !c.is_alphanumeric();
    let label = |word: &str| {
        ["id", "code", "pin", "version", "코드", "버전", "식별자"]
            .iter()
            .chain(extra_labels)
            .any(|name| {
                word.eq_ignore_ascii_case(name) || (!name.is_ascii() && word.starts_with(name))
            })
    };
    !before
        .rsplit(split)
        .filter(|s| !s.is_empty())
        .take(2)
        .any(label)
        && !rest.trim_start().split(split).next().is_some_and(label)
}

fn meridiem_hour(hour: u8, pm: bool) -> Option<u8> {
    (1..=12)
        .contains(&hour)
        .then_some(hour % 12 + 12 * u8::from(pm))
}

// ASR can write "11.35 p.m.". The scanner keeps the point in the literal.
// Require exactly two minute digits and a complete AM/PM marker so prices,
// identifiers and higher-precision decimals keep their original values.
fn dotted_clock(before: &str, literal: &str, after: &str) -> Option<String> {
    let (hour, mm) = literal.split_once('.')?;
    if mm.len() != 2 || !hour.bytes().chain(mm.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let minute = mm.parse::<u8>().ok()?;
    if minute >= 60 {
        return None;
    }
    let marker = after
        .trim_start()
        .split(|c: char| !c.is_alphanumeric() && c != '.' && c != '_')
        .next()?
        .trim_end_matches('.');
    let pm = if marker.eq_ignore_ascii_case("pm") || marker.eq_ignore_ascii_case("p.m") {
        true
    } else if marker.eq_ignore_ascii_case("am") || marker.eq_ignore_ascii_case("a.m") {
        false
    } else {
        return None;
    };
    if before.trim_end().ends_with(['$', '£', '€', '₩', '¥'])
        || !standalone_value(before, after, &["ratio", "비율"])
    {
        return None;
    }
    let hour = meridiem_hour(hour.parse().ok()?, pm)?;
    Some(format!("{hour:02}:{minute:02}"))
}

// A zero-padded HH:MM can specify a morning time without an AM marker.
// An explicit meridiem takes precedence, including in "09:30 PM".
fn clock(before: &str, digits: &str, after: &str) -> Option<(String, usize)> {
    if matches!(digits.len(), 4 | 5) {
        return dotted_clock(before, digits, after).map(|time| (time, 0));
    }
    if digits.len() > 2 || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let hour = digits.parse::<u8>().ok()?;
    let tail = after.trim_start();
    let (minute, rest) = if let Some(rest) = tail.strip_prefix(':') {
        let (mm, rest) = rest.split_at_checked(2)?;
        if !mm.bytes().all(|b| b.is_ascii_digit()) || rest.starts_with(|c: char| c.is_ascii_digit())
        {
            return None;
        }
        (mm.parse::<u8>().ok()?, rest)
    } else if let Some(rest) = tail.strip_prefix('시') {
        if rest.starts_with(['간', '점']) {
            return None;
        }
        let rest = rest.trim_start();
        if let Some(end) = rest.strip_prefix('반') {
            (30, end)
        } else {
            let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
            if digits.is_empty() {
                (0, rest)
            } else {
                let end = rest[digits.len()..].trim_start().strip_prefix('분')?;
                (digits.parse::<u8>().ok()?, end)
            }
        }
    } else {
        (0, after)
    };
    if minute >= 60 {
        return None;
    }
    let marker = [
        ("a.m.", false),
        ("p.m.", true),
        ("am", false),
        ("pm", true),
        ("in the morning", false),
        ("in the afternoon", true),
        ("in the evening", true),
    ]
    .into_iter()
    .find_map(|(suffix, pm)| {
        let (marker, following) = rest.trim_start().split_at_checked(suffix.len())?;
        (marker.eq_ignore_ascii_case(suffix)
            && !following.starts_with(|c: char| c.is_ascii_alphabetic()))
        .then_some(pm)
    });
    let prefix = before.trim_end();
    let pm = match marker {
        Some(pm) => Some(pm),
        None if rest != after && ["오전", "새벽", "아침"].iter().any(|m| prefix.ends_with(m)) => {
            Some(false)
        }
        None if rest != after && ["오후", "저녁"].iter().any(|m| prefix.ends_with(m)) => {
            Some(true)
        }
        None if rest != after && prefix.ends_with("밤") => Some(hour != 12),
        None => None,
    };
    let hour = if let Some(pm) = pm {
        meridiem_hour(hour, pm)?
    } else if (rest != after && (hour == 0 || (13..=23).contains(&hour)))
        || (digits.len() == 2
            && digits.starts_with('0')
            && after.starts_with(':')
            && !rest.starts_with(|c: char| c.is_ascii_alphabetic())
            && standalone_value(before, rest, &["ratio", "비율"]))
    {
        hour
    } else {
        return None;
    };
    Some((format!("{hour:02}:{minute:02}"), after.len() - rest.len()))
}

// Limit shared scales to explicitly bounded ranges with a classifier.
fn shared_scale(before: &str, after: &str) -> Option<String> {
    if before
        .strip_suffix("between ")
        .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with(char::is_whitespace))
    {
        let end = after.strip_prefix(" and ")?;
        let (upper, scale) = end.split_once(' ')?;
        if !upper.is_empty() && upper.bytes().all(|b| b.is_ascii_digit()) {
            let (magnitude, unit) = scale.split_once(' ')?;
            if !matches!(magnitude, "thousand" | "million" | "billion" | "trillion") {
                return None;
            }
            scaled_unit("", unit)?;
            return Some(scale.to_owned());
        }
    }
    let (scale, rest) = ["천만", "만", "억"]
        .into_iter()
        .find_map(|scale| after.strip_prefix(scale).map(|rest| (scale, rest)))?;
    Some(format!("{scale}{}", range_unit(rest)?))
}

fn grouped_integer(text: &str) -> Option<u128> {
    let mut groups = text.split(',');
    let first = groups.next()?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(first)
        || (first.len() > 3 && text.contains(','))
        || !groups.all(|s| s.len() == 3 && digits(s))
    {
        return None;
    }
    text.replace(',', "").parse().ok()
}

// Require an explicitly scaled upper bound with an adjacent unit.
// A bare 만 elsewhere can mean "only".
fn range_unit(rest: &str) -> Option<&str> {
    let rest = rest.trim_start();
    let end = rest
        .strip_prefix('~')
        .or_else(|| rest.strip_prefix("에서"))?
        .trim_start();
    let split = end.find(|c: char| !c.is_ascii_digit() && c != ',')?;
    grouped_integer(&end[..split])?;
    let mut currency = &end[split..];
    if let Some(tail) = currency.strip_prefix('억') {
        currency = tail;
        if let Some((lower, suffix)) = tail.trim_start().split_once('만')
            && grouped_integer(lower).is_some_and(|n| n < 10_000)
        {
            currency = suffix;
        }
    } else {
        currency = currency
            .strip_prefix("천만")
            .or_else(|| currency.strip_prefix('만'))?;
    }
    scaled_unit("", currency).map(|_| currency)
}

// Combine adjacent Korean place values only when the lower group is smaller
// than one 억 and the expression ends in an explicit unit.
fn compound_value(value: &str, after: &str) -> Option<((String, Option<Unit>), usize)> {
    let rest = after.strip_prefix('억')?.trim_start();
    let (lower, currency) = rest.split_once('만')?;
    let lower = grouped_integer(lower)?;
    if lower >= 10_000 {
        return None;
    }
    let unit = scaled_unit("", currency).or_else(|| scaled_unit("", range_unit(currency)?))?;
    let whole = value.trim_start_matches(['-', '+']).parse::<u128>().ok()?;
    let amount = whole
        .checked_mul(10000)?
        .checked_add(lower)?
        .checked_mul(10000)?;
    let sign = &value[..usize::from(value.starts_with(['-', '+']))];
    Some((
        (format!("{sign}{amount}"), Some(unit)),
        after.len() - currency.len(),
    ))
}

// Treat a spoken sign as part of the number only in a value position.
// "20 minus 5", "profit minus 5" and "tested negative 5 days ago" are not -5.
fn spoken_negative(before: &str, amount: &str) -> bool {
    // The symbol can sit between a spoken sign and its amount. Keep it
    // in the original slice for unit detection and arithmetic expressions.
    let before = before
        .trim_end()
        .strip_suffix(['$', '£', '€', '₩'])
        .unwrap_or(before);
    let prefix = before.trim_end();
    if prefix.ends_with("영하")
        || prefix
            .strip_suffix("음수")
            .is_some_and(|left| left.is_empty() || !left.ends_with(char::is_alphanumeric))
    {
        return true;
    }
    if let Some(left) = prefix.strip_suffix("마이너스") {
        let left = left.trim_end();
        // 20달러 마이너스 5달러 is subtraction. 에서 introduces a change.
        return left.ends_with("에서")
            || !left
                .rsplit_once(|c: char| c.is_ascii_digit())
                .is_some_and(|(_, tail)| {
                    let unit = tail.trim_start();
                    unit.is_empty()
                        || (!unit.contains(char::is_whitespace)
                            && adjacent_unit("", unit).is_some())
                });
    }
    if prefix.len() == before.len() {
        return false;
    }
    let mut words = prefix.split_whitespace().rev();
    let Some(sign) = words.next() else {
        return false;
    };
    if !sign.eq_ignore_ascii_case("minus") && !sign.eq_ignore_ascii_case("negative") {
        return false;
    }
    if sign.eq_ignore_ascii_case("negative")
        && amount.split_whitespace().nth(2).is_some_and(|word| {
            word.trim_end_matches(['.', ',', '?', '!'])
                .eq_ignore_ascii_case("ago")
        })
    {
        return false;
    }
    words.next().is_none_or(|prior| {
        [
            "at", "from", "to", "of", "is", "was", "were", "are", "reached", "hit", "below",
            "above", "under", "over", "than", "around", "near",
        ]
        .iter()
        .any(|word| prior.eq_ignore_ascii_case(word))
    })
}

// A compact list such as "1,2,3" must never become one number. At each
// separator check the previous group and the next three ASCII digits.
fn thousands_separator(head: &str, tail: &str) -> bool {
    let integer = head.trim_start_matches(['+', '-', '−']);
    let group = integer.rsplit(',').next().unwrap_or_default();
    (1..=3).contains(&group.len())
        && group.bytes().all(|b| b.is_ascii_digit())
        && tail
            .as_bytes()
            .get(..3)
            .is_some_and(|bytes| bytes.iter().all(u8::is_ascii_digit))
        && !tail.as_bytes().get(3).is_some_and(u8::is_ascii_digit)
}

// The sign may be immediately before the point ($-.50), or outside the
// currency symbol (-$.50). Leave the latter for measurement's unit parser.
fn leading_fraction(before: &str, amount: &str) -> Option<(usize, &'static str)> {
    let signs = ['-', '−', '+'];
    let prefix = before.strip_suffix(signs).unwrap_or(before);
    let left = prefix
        .strip_suffix(['$', '£', '€', '₩'])
        .map_or(prefix, |s| s.strip_suffix(signs).unwrap_or(s));
    let rest = amount[1..].trim_start_matches(|c: char| c.is_ascii_digit());
    if !standalone_value(left, rest, &[]) {
        return None;
    }
    let start = match &before[prefix.len()..] {
        "+" => "+0.",
        "-" | "−" => "-0.",
        _ if spoken_negative(prefix, amount) => "-0.",
        _ => "0.",
    };
    Some((prefix.len(), start))
}

pub(super) fn measurements(text: &str) -> Vec<(String, Option<Unit>)> {
    review_measurements(text, BareScales::Off)
}

pub(super) fn review_measurements(text: &str, bare: BareScales<'_>) -> Vec<(String, Option<Unit>)> {
    // Attach signs and decimal points to the literal. Ignore thousands separators.
    let mut numbers = Vec::new();
    let mut literal = String::new();
    let mut start = 0;
    let mut skip_until = 0;
    for (index, ch) in text.char_indices() {
        if index < skip_until {
            continue;
        }
        if literal.is_empty() {
            start = index;
            if ch.is_ascii_digit() && spoken_negative(&text[..index], &text[index..]) {
                literal.push('-');
            }
        }
        let after = text[index + ch.len_utf8()..].chars().next();
        match ch {
            '0'..='9' => literal.push(ch),
            '-' | '−' | '+' if literal.is_empty() && after.is_some_and(|c| c.is_ascii_digit()) => {
                literal.push(if ch == '−' { '-' } else { ch });
            }
            '.' if literal.is_empty() && after.is_some_and(|c| c.is_ascii_digit()) => {
                if let Some((offset, prefix)) = leading_fraction(&text[..index], &text[index..]) {
                    start = offset;
                    literal.push_str(prefix);
                }
            }
            '.' if literal.chars().last().is_some_and(|c| c.is_ascii_digit())
                && after.is_some_and(|c| c.is_ascii_digit()) =>
            {
                literal.push(ch)
            }
            ',' if !literal.is_empty()
                && thousands_separator(&text[start..index], &text[index + 1..]) => {}
            _ if !literal.is_empty() => {
                let value = std::mem::take(&mut literal);
                let (before, after) = (&text[..start], &text[index..]);
                if let Some((time, consumed)) = clock(before, &value, after) {
                    numbers.push((time, Some(Unit::Clock)));
                    skip_until = index + consumed;
                } else if let Some((amount, consumed)) = compound_value(&value, after) {
                    numbers.push(amount);
                    skip_until = index + consumed;
                } else {
                    let scale = shared_scale(before, after);
                    numbers.push(measurement(
                        value,
                        before,
                        scale.as_deref().unwrap_or(after),
                        bare,
                    ));
                }
            }
            _ => {}
        }
    }
    if !literal.is_empty() {
        numbers.push(measurement(literal, &text[..start], "", bare));
    }
    numbers
}

#[cfg(test)]
mod tests {
    use super::{Unit, important_numbers, measurements, preserve_rate};
    use crate::translation::validation::{Review, translation_review};

    #[test]
    fn rates_preserve_bits_and_bytes_in_both_directions() {
        for (source, target, expected) in [
            (
                "Read at 60 MB/s.",
                "60 메가비트/초에 도달했습니다.",
                "60 메가바이트/초에 도달했습니다.",
            ),
            ("60 MB/s", "초당 60메가비트", "초당 60메가바이트"),
            ("60 Mbps", "초당 60메가바이트", "초당 60메가비트"),
            ("초당 60메가바이트", "60 Mbps", "60 MB/s"),
            ("초당 60메가비트", "60 MB/s", "60 Mbps"),
            (
                "The limit is 2.5 Gb/s.",
                "제한 속도는 초당 2.5 기가바이트입니다.",
                "제한 속도는 초당 2.5 기가비트입니다.",
            ),
            ("8 KB/s", "초당8Kb까지", "초당8KB까지"),
            (
                "초당 4 MB였어요.",
                "4 megabits per second.",
                "4 megabytes per second.",
            ),
            (
                "Limit the stream to 3.5 Mbps.",
                "3.5MB/s로 제한하세요.",
                "3.5Mbps로 제한하세요.",
            ),
            (
                "1 gigabyte per second",
                "1기가비트/초입니다.",
                "1기가바이트/초입니다.",
            ),
            (
                "업로드 속도가 80MB/s까지 나왔어요.",
                "It peaked at 80 Mbps.",
                "It peaked at 80 MB/s.",
            ),
            (
                "속도가 12킬로비트/초로 줄었어요.",
                "Down to 12 kilobytes per second.",
                "Down to 12 kilobits per second.",
            ),
            (
                "전송 속도는 1Gbps였습니다.",
                "1 gigabyte per second",
                "1 gigabit per second",
            ),
        ] {
            assert_eq!(
                preserve_rate(source, target).as_deref(),
                Some(expected),
                "{source}"
            );
            assert_eq!(preserve_rate(source, expected), None, "{source}");
        }
    }

    #[test]
    fn rates_need_one_complete_matching_measurement() {
        for (source, target) in [
            ("10 Mbps", "10 메가비트/초"),
            ("10 MB/s", "10 메가바이트/초"),
            ("10 MB/s", "80 Mbps"),
            ("10 MB/s", "10 기가비트/초"),
            ("0 MB/s", "0 Mbps"),
            ("10 MB", "10 메가비트/초"),
            ("10 MB/s", "10 메가비트"),
            ("10 MB/s", "초당 80메가비트"),
            ("10 MB/s", "밀리초당 10메가비트"),
            ("10 MB/s", "초당 최대 10메가비트"),
            ("10 MB/s", "초당 10메가비트의양"),
            ("10 MB/s", "초당 10메가비트 또는 Mbps"),
            ("10 MB/s", "초당 10메가비트 또는 초당 10메가바이트"),
            ("10 MB/s", "‘초당 10메가비트’"),
            ("10 MB/s", "초당 용량은 10Mb"),
            ("10 MB", "초당 10메가비트"),
            ("10 MB/s", "10 메가비트/초당량"),
            ("10 MB/site", "10 Mbps"),
            ("$10 MB/s", "10 Mbps"),
            ("10 boxes", "10개 상자"),
            ("10 mb/s", "10 Mbps"),
            ("-10 MB/s", "10 Mbps"),
            ("ID 10 MB/s", "10 Mbps"),
            ("10 MB/s and Mbps", "10 Mbps"),
            ("10 MB/s to 20 Mbps", "10 Mbps"),
            ("10 MB/s", "10 Mbps or 10 MB/s"),
            ("10 MB/s", "10 Mbps at 9"),
            ("'10 MB/s'", "10 Mbps"),
            ("10 MB/s", "“10 Mbps”"),
        ] {
            assert_eq!(preserve_rate(source, target), None, "{source} => {target}");
        }
    }

    #[test]
    fn attached_yen_requires_a_distinct_particle_or_copula() {
        for (source, target) in [
            (
                "The new total reached two million three hundred fifty thousand yen.",
                "새 총액은 2,350,000엔에 달했습니다.",
            ),
            (
                "The new total reached 2,350,000 yen.",
                "새 총액은 2,350,000엔에 달했습니다.",
            ),
            (
                "The balance fell to 2,350,000 yen.",
                "잔액은 2,350,000엔으로 떨어졌습니다.",
            ),
            (
                "The fund grew to 2,350,000 yen.",
                "기금은 2,350,000엔으로 증가했습니다.",
            ),
            ("2.35 million yen", "235만엔입니다."),
        ] {
            assert_eq!(translation_review(source, target), None, "{source}");
        }
        for target in [
            "58엔 부족합니다.",
            "58엔진",
            "58엔에프티",
            "58원에 달했습니다.",
        ] {
            assert_eq!(
                translation_review("58 yen", target),
                Some(Review::UnitMismatch),
                "{target}"
            );
        }
        assert_eq!(
            translation_review("58 yen", "59엔으로 증가했습니다."),
            Some(Review::NumberMismatch)
        );
    }

    #[test]
    fn spoken_signed_balances_preserve_both_endpoints() {
        let source = "The account went from negative $25 to positive $40.";
        let target = "계정은 -25달러에서 +40달러로 전환되었습니다.";
        assert_eq!(important_numbers(source), ["-25", "+40"]);
        assert_eq!(translation_review(source, "-25달러에서 40달러로"), None);
        assert_eq!(
            translation_review("The balance is +$40.", "잔액은 40달러입니다."),
            Some(Review::NumberMismatch)
        );
        assert_eq!(
            important_numbers("The test was positive 3 days ago."),
            ["3"]
        );
        assert_eq!(translation_review(source, target), None);
        for wrong in [
            "+25달러에서 +40달러로",
            "-25달러에서 -40달러로",
            "-25달러에서 +41달러로",
            "+40달러에서 -25달러로",
        ] {
            assert_eq!(
                translation_review(source, wrong),
                Some(Review::NumberMismatch),
                "{wrong}"
            );
        }
        assert_eq!(
            translation_review(source, "-25달러에서 +40유로로"),
            Some(Review::UnitMismatch)
        );
    }

    #[test]
    fn scaled_won_before_a_reporting_period_keeps_its_currency() {
        let source = "We cut costs by 3 million won last year.";
        let target = "우리는 지난해 비용을 300만 원 절감했습니다.";
        assert_eq!(important_numbers(source), ["3000000"]);
        assert_eq!(translation_review(source, target), None);
        assert_eq!(
            translation_review(source, "지난해 30만 원 절감했습니다."),
            Some(Review::NumberMismatch)
        );
        assert_eq!(
            translation_review(source, "지난해 300만 달러 절감했습니다."),
            Some(Review::UnitMismatch)
        );
        assert_eq!(
            translation_review("1.2 billion won this quarter", "이번 분기 12억 원"),
            None
        );
        for verb in [
            "2 won last year.",
            "2 million won last year's vote.",
            "2 million won't fit.",
        ] {
            assert!(
                matches!(measurements(verb).as_slice(), [(_, None)]),
                "{verb}"
            );
        }
    }

    #[test]
    fn scaled_won_rates_require_a_complete_billing_period() {
        for period in [
            "an hour",
            "a day",
            "a week",
            "a month",
            "a quarter",
            "a year",
        ] {
            let source = format!("The fee is 3 million won {period}.");
            assert_eq!(important_numbers(&source), ["3000000"], "{period}");
            assert_eq!(translation_review(&source, "요금은 300만 원입니다."), None);
            assert_eq!(
                translation_review(&source, "요금은 3원입니다."),
                Some(Review::NumberMismatch)
            );
            assert_eq!(
                translation_review(&source, "요금은 300만 달러입니다."),
                Some(Review::UnitMismatch)
            );
        }
        for verb in [
            "2 million won a prize.",
            "2 million won a month of free service.",
            "2 million won a year's subscription.",
            "2 million won a quarter-final.",
            "2 won a week.",
        ] {
            assert!(
                matches!(measurements(verb).as_slice(), [(n, None)] if n == "2"),
                "{verb}"
            );
        }
    }

    #[test]
    fn leading_decimal_points_keep_their_sign_scale_and_precision() {
        for (text, number) in [
            ("-.5%", "-0.5"),
            ("−.05%", "-0.05"),
            ("(+.50)", "+0.50"),
            ("0.00", "0.00"),
            ("-.0", "-0.0"),
            ("The margin is .05.", "0.05"),
            ("마이너스 .25퍼센트", "-0.25"),
            ("영하 .5도", "-0.5"),
            ("minus $.50", "-0.50"),
            ("-$.50", "-0.50"),
            ("$-.50", "-0.50"),
            ("-.5 million dollars", "-500000"),
            ("수익률은 −.05%입니다.", "-0.05"),
            ("비율은 -.5%입니다.", "-0.5"),
            ("The ratio was .45.", "0.45"),
        ] {
            assert_eq!(important_numbers(text), [number], "{text}");
        }
        for (source, right, wrong) in [
            (
                "The return was -.5%.",
                "수익률은 -0.5%였습니다.",
                "수익률은 5%였습니다.",
            ),
            (
                "The change is -0.5%.",
                "변동은 −.5%입니다.",
                "변동은 .5%입니다.",
            ),
            (
                "The loss was -.5 million USD.",
                "-50만 달러입니다.",
                "50만 달러입니다.",
            ),
            (
                "Growth was .05%.",
                "성장률은 0.05%였습니다.",
                "성장률은 0.5%였습니다.",
            ),
        ] {
            assert_eq!(translation_review(source, right), None, "{source}");
            assert_eq!(
                translation_review(source, wrong),
                Some(Review::NumberMismatch),
                "{source}"
            );
        }
    }

    #[test]
    fn leading_zero_clocks_preserve_morning_and_explicit_meridiem() {
        assert_eq!(important_numbers("09:30 PM"), ["21:30"]);
        assert_eq!(important_numbers("09:30 A.M."), ["09:30"]);
        assert_eq!(important_numbers("오후 09:30"), ["21:30"]);
        for (source, right, wrong) in [
            (
                "Let's meet at 9:30 AM.",
                "09:30에 만나요.",
                "21:30에 만나요.",
            ),
            (
                "Meet at 09:30.",
                "오전 9시 반에 만나요.",
                "오후 9시 반에 만나요.",
            ),
            ("09:30", "오전 9시 30분", "오전 9시 3분"),
            ("09:30 pm", "21:30", "09:30"),
            ("At 00:05.", "오전 12시 5분.", "오후 12시 5분."),
            ("1:05 a.m.", "01:05", "01:50"),
            (
                "On May 3 at 08:15.",
                "5월 3일 오전 8시 15분.",
                "5월 3일 오후 8시 15분.",
            ),
        ] {
            assert_eq!(translation_review(source, right), None, "{source}");
            assert_eq!(
                translation_review(source, wrong),
                Some(Review::NumberMismatch),
                "{source}"
            );
        }
    }

    #[test]
    fn dotted_clocks_require_an_explicit_meridiem_and_exact_minutes() {
        for (input, expected) in [
            ("11.35 p.m.", "23:35"),
            ("At 9.05am,", "09:05"),
            ("(09.05 P.M.)", "21:05"),
            ("12.00 AM!", "00:00"),
            ("12.00 p.m?", "12:00"),
            ("1.59 a.m. tomorrow", "01:59"),
        ] {
            assert_eq!(important_numbers(input), [expected], "{input}");
        }
        for input in [
            "11.35",
            "11.35 in the evening",
            "11.35 amps",
            "11.35 PM2.5",
            "11.35 p.m.test",
            "11.35 pm_mode",
            "$11.35 PM",
            "£ 11.35 AM",
            "v11.35 PM",
            "Version 11.35 PM",
            "-1.35 pm",
            "00.35 pm",
            "13.35 am",
            "1.60 pm",
            "1.5 pm",
            "1.500 pm",
            "1.35.2 pm",
        ] {
            assert!(
                !measurements(input)
                    .iter()
                    .any(|(_, unit)| *unit == Some(Unit::Clock)),
                "{input}"
            );
        }
        assert_eq!(important_numbers("11.350 PM"), ["11.350"]);
        assert!(measurements("$11.35 PM") == [("11.35".to_owned(), Some(Unit::Dollar))]);
    }

    #[test]
    fn punctuation_versions_dates_ratios_and_codes_stay_literal() {
        for (input, expected) in [
            ("v1.2.3", &["1.2.3"][..]),
            ("2025.04.05", &["2025.04.05"]),
            ("2025-04-05", &["2025", "04", "05"]),
            ("Part A.5", &["5"]),
            ("Version .5", &["5"]),
            ("인증 코드는 .05", &["05"]),
            ("Build v-.7", &["7"]),
            ("Wait...5", &["5"]),
            ("5. 8", &["5", "8"]),
            ("Release .5.2", &["5.2"]),
        ] {
            assert_eq!(important_numbers(input), expected, "{input}");
        }
        for input in [
            "9:30",
            "09시",
            "09:65",
            "09:300",
            "09:30:45",
            "09:30.5",
            "Ratio 09:30",
            "09:30 비율",
            "The ratio is 09:30.",
            "09:30 ratio",
            "비율은 09:30입니다.",
            "ID 09:30",
            "코드 09:30",
            "A09:30",
            "09:30B",
            "v09:30",
            "2025/09:30",
        ] {
            assert!(
                !measurements(input)
                    .iter()
                    .any(|(_, unit)| *unit == Some(Unit::Clock)),
                "{input}"
            );
        }
    }
}
