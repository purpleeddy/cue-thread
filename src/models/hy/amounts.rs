//! Conservative amount rewrites for the model prompt and the review pass.

use super::quoted;
use regex::{Captures, Regex};
use std::{collections::HashSet, ops::Range, sync::LazyLock};

// The original tokenizer uses Unicode 15.0. Its \w excludes combining marks and joiners,
// \s includes the four ASCII information separators, and \d is decimal only.
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\pL\pN_&&\p{Age:15.0}]").unwrap());
static DECIMAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{Nd}&&\p{Age:15.0}]").unwrap());
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\pL\pN_&&\p{Age:15.0}]+|[^\s\x1c-\x1f]").unwrap());
// str.isnumeric() additionally recognizes the ideographs with a numeric value.
static NUMERIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"[[\pN&&\p{Age:15.0}]",
        "㐅㒃㠪㭍一七万三九二五亖亿什仟仨伍佰億兆兩八六十千卄卅卌叁参參叄四壱壹幺廾廿弌弍弎弐",
        "拾捌柒漆玖百肆萬貮貳贰阡陆陌陸零參拾兩零六陸什𠀁𠁤𠃢𠄡𠤪𠦃𠦌𠦜𠫪𠫽𠬙𢎐𢦘𣬛𦉭廾]",
    ))
    .unwrap()
});

fn word(c: char) -> bool {
    WORD.is_match(c.encode_utf8(&mut [0; 4]))
}

fn space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut result = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.char_indices() {
        if i != 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(digit);
    }
    result
}

const SMALL: [&str; 19] = [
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
const TENS: [&str; 8] = [
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const SIGNS: &str = "+-−–—‐‑‒﹣－~≈±/⁄÷×*%‰()[]{}=<>:|&";
static RISK: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    "zero oh nought nil point decimal dot negative minus plus positive half halves
     quarter quarters third thirds fourth fourths fifth fifths sixth sixths seventh
     sevenths eighth eighths ninth ninths tenth tenths hundredth hundredths fraction
     fractional double triple twice times over divided million millions
     billion billions trillion trillions hundreds thousands between from through
     range ranges ranging versus vs per cent paise cents
     trillionth thousandth thousandths hundredweight dozen dozens quadrillion"
        .split_ascii_whitespace()
        .collect()
});

fn small(s: &str) -> Option<u64> {
    SMALL.iter().position(|&x| x == s).map(|i| i as u64 + 1)
}

fn tens(s: &str) -> Option<u64> {
    TENS.iter()
        .position(|&x| x == s)
        .map(|i| (i as u64 + 2) * 10)
}

fn number_word(s: &str) -> bool {
    matches!(s, "hundred" | "thousand") || SMALL.contains(&s) || TENS.contains(&s)
}

fn risky(s: &str) -> bool {
    number_word(s) || RISK.contains(s) || SIGNS.contains(s) || NUMERIC.is_match(s)
}

fn below_hundred(words: &[&str]) -> Option<u64> {
    match words {
        [single] => small(single).or_else(|| tens(single)),
        [ten, one] => Some(tens(ten)? + small(one).filter(|&n| n < 10)?),
        _ => None,
    }
}

fn hundreds(words: &[&str], standalone: bool) -> Option<u64> {
    let [first, "hundred", rest @ ..] = words else {
        return below_hundred(words);
    };
    let high = small(first).filter(|&n| standalone || n < 10)? * 100;
    if rest.is_empty() {
        return Some(high);
    }
    Some(high + below_hundred(rest.strip_prefix(&["and"]).unwrap_or(rest))?)
}

fn spoken_integer(words: &[&str]) -> Option<u64> {
    let Some(i) = words.iter().position(|&s| s == "thousand") else {
        return hundreds(words, true);
    };
    let high = hundreds(&words[..i], false)? * 1000;
    let low = match &words[i + 1..] {
        [] => 0,
        ["and", rest @ ..] => below_hundred(rest)?,
        tail => hundreds(tail, false)?,
    };
    Some(high + low)
}

struct Token {
    span: Range<usize>,
    lower: String,
}

// Keep byte spans in the original text, even if Unicode lowercasing changes length.
fn tokenize(text: &str) -> Vec<Token> {
    const YEAR_TAIL: &str = "-on-year";
    // Legacy case-insensitive matching folds dotted and dotless I as well as long S. Parsing then
    // uses ordinary lowercasing, so keep the original spelling in each token.
    static TENS_ONES: LazyLock<Regex> = LazyLock::new(|| {
        let pattern = format!(r"\A(?:{})-(?:{})\z", TENS.join("|"), SMALL[..9].join("|"));
        Regex::new(&format!("(?i){}", pattern.replace('i', "[iİı]"))).unwrap()
    });
    let mut raw = TOKEN.find_iter(text).peekable();
    let mut tokens: Vec<Token> = Vec::new();
    while let Some(m) = raw.next() {
        let mut span = m.range();
        let mut lower = m.as_str().to_lowercase();
        if lower == "year"
            && let Some(tail) = text[span.end..].get(..YEAR_TAIL.len())
            && tail.eq_ignore_ascii_case(YEAR_TAIL)
            && !text[span.end + YEAR_TAIL.len()..]
                .chars()
                .next()
                .is_some_and(word)
        {
            // Consume the four remaining tokens ("-", "on", "-", "year").
            raw.nth(3);
            span.end += YEAR_TAIL.len();
            lower.push_str(YEAR_TAIL);
        } else if lower == "-"
            && let Some(left) = tokens.last()
            && left.span.end == span.start
            && let Some(right) = raw.peek()
            && right.start() == span.end
            && TENS_ONES.is_match(&text[left.span.start..right.end()])
        {
            // Ignore just the hyphen of a valid tens-ones pair.
            continue;
        }
        tokens.push(Token { span, lower });
    }
    tokens
}

fn sentence_amount(text: &str) -> Option<(Range<usize>, u64)> {
    let tokens = tokenize(text);
    let words: Vec<_> = tokens.iter().map(|t| t.lower.as_str()).collect();
    let mut units = words
        .iter()
        .enumerate()
        .filter_map(|(i, &s)| matches!(s, "crore" | "crores" | "lakh" | "lakhs").then_some(i));
    let end = units.next()?;
    if units.next().is_some() {
        return None;
    }
    // Parse the entire contiguous numeral. Never retry a shorter suffix.
    let mut start = end;
    while start > 0 && (words[start - 1] == "and" || number_word(words[start - 1])) {
        start -= 1;
    }
    if !(1..=11).contains(&(end - start)) {
        return None;
    }
    let value = spoken_integer(&words[start..end])?;
    let before = &words[..start];
    let after = &words[end + 1..];
    if value < 100
        || before.iter().any(|s| risky(s))
        || before.last().is_some_and(|&s| {
            matches!(s, "a" | "an" | "and" | "or" | "to")
                || !s.bytes().all(|b| b.is_ascii_alphabetic())
        })
        || matches!(after.first(), Some(&("to" | "or" | "and")))
    {
        return None;
    }
    for (i, &s) in after.iter().enumerate() {
        if s == "quarter"
            && i > 0
            && matches!(after[i - 1], "this" | "the" | "last" | "next" | "current")
        {
            continue;
        }
        if risky(s) {
            return None;
        }
    }
    Some((tokens[start].span.start..tokens[end - 1].span.end, value))
}

/// Rewrite one unambiguous integer per sentence, preserving the Indian unit.
pub(crate) fn normalize_indian_amounts(text: &str) -> String {
    static UNIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)crore|lakh").unwrap());
    if !UNIT.is_match(text) || quoted(text) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    for end in text
        .match_indices(['?', '!', '.'])
        .map(|(i, _)| i)
        .chain([text.len()])
    {
        if text.as_bytes().get(end) == Some(&b'.')
            && [
                text[..end].chars().next_back(),
                text[end + 1..].chars().next(),
            ]
            .into_iter()
            .flatten()
            .any(|c| DECIMAL.is_match(c.encode_utf8(&mut [0; 4])))
        {
            continue;
        }
        let sentence = &text[start..end];
        if let Some((span, value)) = sentence_amount(sentence) {
            out.push_str(&sentence[..span.start]);
            out.push_str(&grouped(value));
            out.push_str(&sentence[span.end..]);
        } else {
            out.push_str(sentence);
        }
        if end < text.len() {
            out.push(text.as_bytes()[end] as char);
            start = end + 1;
        }
    }
    out
}

// Keep the spelling of the classifier. Restrict case folding to ASCII for
// magnitude names, which must exactly match the exponent table.
const SCALED_UNIT: &str = concat!(
    r"((?-u:thousand|million|billion|trillion)) ",
    r"(dollars?|pounds?|euros?|yen|USD|GBP|EUR|JPY|KRW|ZAR|won|users|people|customers|",
    r"employees|subscribers|tokens|requests|transactions|orders|views|downloads)",
);
static SCALED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&[r"(?i)(0|[1-9][0-9]{0,2})(?:\.([0-9]{1,3}))? ", SCALED_UNIT].concat()).unwrap()
});
static INTERVAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        &[
            r"(?i)(between )([1-9][0-9]{0,2}) and ([1-9][0-9]{0,2}) ",
            SCALED_UNIT,
        ]
        .concat(),
    )
    .unwrap()
});

fn classifier_end(unit: &str, after: &str) -> bool {
    if unit.eq_ignore_ascii_case("won") {
        // The verb in "2 million won the vote" cannot be duplicated in a range.
        return after.is_empty() || after.starts_with(['.', ',', '!', '?', ';', ':']);
    }
    !after.chars().next().is_some_and(word)
}

fn expand_scaled(text: &str) -> String {
    SCALED
        .replace_all(text, |c: &Captures<'_>| {
            let m = c.get(0).unwrap();
            if text[..m.start()]
                .chars()
                .next_back()
                .is_some_and(|ch| word(ch) || ".,/".contains(ch))
                || !classifier_end(&c[4], &text[m.end()..])
            {
                return m.as_str().to_owned();
            }
            let places = match c[3].to_ascii_lowercase().as_str() {
                "thousand" => 3,
                "million" => 6,
                "billion" => 9,
                "trillion" => 12,
                _ => return m.as_str().to_owned(),
            };
            // At most fifteen decimal digits. Never round through a float.
            let fraction = c.get(2).map_or("", |m| m.as_str());
            let digits = format!("{}{fraction:0<places$}", &c[1]);
            format!("{} {}", grouped(digits.parse().unwrap()), &c[4])
        })
        .into_owned()
}

/// Give the review prompt a second, exact representation of a measured value.
pub(crate) fn expand_review_amounts(text: &str) -> String {
    if quoted(text) {
        return text.to_owned();
    }
    static CONNECTOR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:po[iİı]nt|between|or|and|through)[\s\x1c-\x1f]+[0-9]").unwrap()
    });
    static RANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)[0-9][\s\x1c-\x1f]*(?:[-–—/]|to)[\s\x1c-\x1f]*[0-9]").unwrap()
    });
    if let Some(c) = INTERVAL.captures_iter(text).find(|c| {
        let m = c.get(0).unwrap();
        text[..m.start()].chars().next_back().is_none_or(space)
            && classifier_end(&c[5], &text[m.end()..])
            && text[m.end()..]
                .chars()
                .next()
                .is_none_or(|ch| space(ch) || ".,!?;:".contains(ch))
    }) {
        let m = c.get(0).unwrap();
        let (before, after) = (&text[..m.start()], &text[m.end()..]);
        let (_, [prefix, low, high, scale, currency]) = c.extract();
        if low.parse::<u16>().unwrap() < high.parse::<u16>().unwrap()
            && !DECIMAL.is_match(before)
            && !DECIMAL.is_match(after)
        {
            let bounds = format!("{prefix}{low} {scale} {currency} and {high} {scale} {currency}");
            return format!("{before}{}{after}", expand_scaled(&bounds));
        }
    }
    if RANGE.is_match(text)
        || CONNECTOR
            .find_iter(text)
            .any(|m| !text[..m.start()].chars().next_back().is_some_and(word))
    {
        return text.to_owned();
    }
    expand_scaled(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_amounts_preserve_original_spans() {
        for (input, expected) in [
            (
                "İ got forty-two thousand  LAKHS this quarter.",
                "İ got 42,000  LAKHS this quarter.",
            ),
            (
                "It's sixteen hundred crore, year-on-year.",
                "It's 1,600 crore, year-on-year.",
            ),
            (
                "One thousand and five lakh! Two hundred crores?",
                "1,005 lakh! 200 crores?",
            ),
            (
                "Nine hundred and ninety-nine thousand nine hundred and ninety-nine crore",
                "999,999 crore",
            ),
            (
                "fıfty-fıve paid two hundred crore.",
                "fıfty-fıve paid 200 crore.",
            ),
            (
                "ſixty-ſix paid one hundred crore.",
                "ſixty-ſix paid 100 crore.",
            ),
        ] {
            let actual = normalize_indian_amounts(input);
            assert_eq!(actual, expected);
            assert_eq!(normalize_indian_amounts(&actual), actual);
        }
    }

    #[test]
    fn leave_ambiguous_or_quoted_numbers_alone() {
        for input in [
            "two thousand and one hundred crore",
            "three hundred and twenty--one lakh",
            "ninety-nine crore",
            "one hundred crore to two hundred crore",
            "one thousand crores or more",
            "two hundred crore, year-on-yearly",
            "one hundred crore. They said 'yes'.",
            "One hundred lakh. ‘Hello’",
            "２. five thousand crore",
            "二 reports mention five hundred crore",
            "⅓ of five hundred crore",
        ] {
            assert_eq!(normalize_indian_amounts(input), input);
        }
    }

    #[test]
    fn expand_exact_decimal_amounts_and_shared_currency() {
        for (input, expected) in [
            ("-9.07 billion USD.", "-9,070,000,000 USD."),
            ("39.5 billion ZAR", "39,500,000,000 ZAR"),
            ("0.001 thousand yen", "1 yen"),
            ("999.999 BILLION JPY", "999,999,000,000 JPY"),
            ("0.00 million euros", "0 euros"),
            ("1.2 billion won.", "1,200,000,000 won."),
            ("20.1 trillion KRW", "20,100,000,000,000 KRW"),
            ("2 million users", "2,000,000 users"),
            (
                "Between 7 and 8 million users",
                "Between 7,000,000 users and 8,000,000 users",
            ),
            (
                "Between 6 and 11 million USD.",
                "Between 6,000,000 USD and 11,000,000 USD.",
            ),
            (
                "\x1cBETWEEN 2 AND 9 THOUSAND Euros!",
                "\x1cBETWEEN 2,000 Euros and 9,000 Euros!",
            ),
            ("2 million USD\u{301}", "2,000,000 USD\u{301}"),
        ] {
            assert_eq!(expand_review_amounts(input), expected);
        }
    }

    #[test]
    fn skip_unsafe_ranges_and_unsupported_scales() {
        for input in [
            "1.2345 million USD",
            "5–7 million pounds",
            "1/2 million dollars",
            "1,250 million dollars",
            "20 million eurosceptics",
            "one poİnt 2 million USD",
            "Between 6 and 11 million USD/JPY.",
            "Between 12 and 11 million USD.",
            "In ２０１８ between 6 and 11 million euros.",
            "Between 1 and 2 thouſand USD.",
            "2 mİllion GBP.",
            "2 million won't attend.",
            "Between 7 and 8 million won the vote.",
            "10 million tokenstream records",
        ] {
            assert_eq!(expand_review_amounts(input), input);
        }
    }
}
