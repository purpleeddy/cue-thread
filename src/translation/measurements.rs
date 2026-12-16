//! Literal number, currency and time comparisons for local translation review.

// Normalize only one unambiguous amount. Preserve the original caption.
pub(super) fn normalized_price(source: &str) -> Option<String> {
    if !source.bytes().any(|b| b.is_ascii_digit())
        || source.contains(['"', '“', '”', '`', '/', '–', '—', '$', '£', '€'])
    {
        return None;
    }
    let lower = source.to_ascii_lowercase();
    fractional_price(source, &lower).or_else(|| negative_price(source, &lower))
}

// A mixed fraction belongs to the scale only when the currency follows it.
fn fractional_price(source: &str, lower: &str) -> Option<String> {
    let (left, tail) = lower.split_once(" and ")?;
    let whole = left.split_whitespace().next_back()?;
    if whole.len() > 3
        || whole.starts_with('0')
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || lower.bytes().filter(u8::is_ascii_digit).count() != whole.len()
        || left.split_whitespace().any(|word| {
            matches!(
                word,
                "between" | "from" | "point" | "minus" | "negative" | "or" | "to"
            )
        })
    {
        return None;
    }
    let (fraction, decimal) = [
        ("a quarter ", ".25"),
        ("a half ", ".5"),
        ("three quarters ", ".75"),
    ]
    .into_iter()
    .find(|(form, _)| tail.starts_with(form))?;
    let scale = &tail[fraction.len()..];
    price_scale(scale)?;
    let mut result = source.to_owned();
    result.replace_range(
        left.len()..source.len() - scale.len(),
        &format!("{decimal} "),
    );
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
        )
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
    let (amount, unit) = measurement(literal.to_owned(), "", scale);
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

#[derive(PartialEq)]
pub(super) enum Unit {
    Millisecond,
    Percent,
    PercentagePoint,
    Dollar,
    Pound,
    Euro,
    Won,
    Yen,
    Clock,
    Quantity(Quantity),
}

#[derive(PartialEq)]
pub(super) enum Quantity {
    Second,
    Minute,
    Hour,
    Gram,
    Kilogram,
    Meter,
    Kilometer,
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
        || tail.starts_with("미국 달러")
    {
        Some(Unit::Dollar)
    } else if before.trim_end().ends_with('£') || starts("gbp") || tail.starts_with("파운드") {
        Some(Unit::Pound)
    } else if before.trim_end().ends_with('€')
        || starts("eur")
        || starts("euros")
        || tail.starts_with("유로")
    {
        Some(Unit::Euro)
    } else if before.trim_end().ends_with('₩') || starts("krw") || tail.starts_with("원") {
        Some(Unit::Won)
    } else if starts("yen") || starts("jpy") || (after != tail && korean_unit(tail, "엔")) {
        // Attached 엔 can contract 에는. The ¥ symbol is also used for yuan.
        Some(Unit::Yen)
    } else {
        // Only compare explicit units. Short forms such as m can also mean minutes.
        let quantity = [
            ("second", "초", Quantity::Second),
            ("minute", "분", Quantity::Minute),
            ("hour", "시간", Quantity::Hour),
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

// Compare powers of ten exactly. Floating point rounding can turn a changed
// amount into an apparent match. Never scale a bare Korean particle such as 만.
fn measurement(mut literal: String, before: &str, after: &str) -> (String, Option<Unit>) {
    let tail = after.trim_start();
    if !literal.starts_with(['+', '-'])
        && let Some(prefix) = before.trim_end().strip_suffix(['$', '£', '€', '₩'])
        && let Some(sign @ ('-' | '−' | '+')) = prefix.chars().next_back()
        && !prefix[..prefix.len() - sign.len_utf8()].ends_with(|c: char| c.is_ascii_digit())
    {
        literal.insert(0, if sign == '+' { '+' } else { '-' });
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
        // Scaled pounds map to 파운드 for both money and weight. Leave bare
        // counts alone so that "5 pounds" can still be rendered as "5 lb".
        let unit = adjacent_unit(before, rest).or_else(|| {
            let word = rest
                .trim_start()
                .split(|c: char| !c.is_ascii_alphabetic())
                .next()?;
            matches!(word, "pound" | "pounds" | "lb" | "lbs").then_some(Unit::Pound)
        });
        if !matches!(
            unit,
            Some(Unit::Dollar | Unit::Pound | Unit::Euro | Unit::Won | Unit::Yen)
        ) {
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
            return (format!("{sign}{amount}"), unit);
        }
    }
    (literal, adjacent_unit(before, after))
}

// Canonicalize explicit clock times only. A bare number, ratio or version
// cannot supply the missing meridiem of a twelve-hour time.
fn clock(before: &str, digits: &str, after: &str) -> Option<(String, usize)> {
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
        rest.trim_start()
            .strip_prefix(suffix)
            .filter(|s| !s.starts_with(|c: char| c.is_ascii_alphabetic()))
            .map(|_| pm)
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
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour % 12 + 12 * u8::from(pm)
    } else if rest != after && (hour == 0 || (13..=23).contains(&hour)) {
        hour
    } else {
        return None;
    };
    Some((format!("{hour:02}:{minute:02}"), after.len() - rest.len()))
}

// Resolve a shared scale only inside a complete currency range. In particular,
// "between 2 and 5 million users" must not change the meaning of a bare 2.
fn shared_price_scale(before: &str, after: &str) -> Option<String> {
    if before
        .strip_suffix("between ")
        .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with(char::is_whitespace))
    {
        let end = after.strip_prefix(" and ")?;
        let (upper, scale) = end.split_once(' ')?;
        if !upper.is_empty() && upper.bytes().all(|b| b.is_ascii_digit()) {
            price_scale(scale)?;
            return Some(scale.to_owned());
        }
    }
    let (scale, rest) = ["천만", "만", "억"]
        .into_iter()
        .find_map(|scale| after.strip_prefix(scale).map(|rest| (scale, rest)))?;
    Some(format!("{scale}{}", range_currency(rest)?))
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

// Require an explicitly scaled upper bound with an adjacent currency.
// A bare 만 elsewhere can mean "only".
fn range_currency(rest: &str) -> Option<&str> {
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
    currency_unit(currency).then_some(currency)
}

fn currency_unit(text: &str) -> bool {
    matches!(
        adjacent_unit("", text),
        Some(Unit::Dollar | Unit::Euro | Unit::Pound | Unit::Won | Unit::Yen)
    )
}

// Combine adjacent Korean place values only when the lower group is smaller
// than one 억 and the expression ends in a currency.
fn compound_price(value: &str, after: &str) -> Option<((String, Option<Unit>), usize)> {
    let rest = after.strip_prefix('억')?.trim_start();
    let (lower, currency) = rest.split_once('만')?;
    let lower = grouped_integer(lower)?;
    if lower >= 10_000 {
        return None;
    }
    let unit = if currency_unit(currency) {
        currency
    } else {
        range_currency(currency)?
    };
    let whole = value.trim_start_matches(['-', '+']).parse::<u128>().ok()?;
    let amount = whole
        .checked_mul(10000)?
        .checked_add(lower)?
        .checked_mul(10000)?;
    let sign = &value[..usize::from(value.starts_with(['-', '+']))];
    Some((
        (format!("{sign}{amount}"), adjacent_unit("", unit)),
        after.len() - currency.len(),
    ))
}

pub(super) fn measurements(text: &str) -> Vec<(String, Option<Unit>)> {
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
            _ if !literal.is_empty() => {
                let value = std::mem::take(&mut literal);
                let (before, after) = (&text[..start], &text[index..]);
                if let Some((time, consumed)) = clock(before, &value, after) {
                    numbers.push((time, Some(Unit::Clock)));
                    skip_until = index + consumed;
                } else if let Some((amount, consumed)) = compound_price(&value, after) {
                    numbers.push(amount);
                    skip_until = index + consumed;
                } else {
                    let scale = shared_price_scale(before, after);
                    numbers.push(measurement(
                        value,
                        before,
                        scale.as_deref().unwrap_or(after),
                    ));
                }
            }
            _ => {}
        }
    }
    if !literal.is_empty() {
        numbers.push(measurement(literal, &text[..start], ""));
    }
    numbers
}
