//! Input preparation for Chrome's built-in translator. The original speech,
//! direction checks and numeric validation are shared with the desktop app.
use super::{amount, english, korean_input, retry, with_english_input};
use crate::{amounts, hy::source, models::quoted, technology};
use regex::{Captures, Regex};
use std::sync::LazyLock;

// A standalone agenda heading has no surrounding words to disambiguate it.
// Use the app's translation only for headings with one clear meaning.
fn meeting_heading(source: &str) -> Option<String> {
    let line = source.strip_suffix('.').unwrap_or(source);
    let name = line.to_ascii_lowercase().replace('’', "'");
    let term = match name.as_str() {
        heading @ ("order of meeting" | "roll call vote" | "disclosure of members' interests") => {
            heading
        }
        "declaration of interests" | "declarations of interests" => "declaration of interests",
        _ => return None,
    };
    source::PROCEDURAL_TERMS
        .iter()
        .find_map(|(en, ko)| (*en == term).then(|| format!("{ko}{}", &source[line.len()..])))
}

pub(crate) fn input(source: &str, en: bool) -> (String, bool) {
    let direct = if en {
        english::direct(source)
    } else {
        retry::direct(source, false).or_else(|| meeting_heading(source))
    };
    if let Some(text) = direct {
        return (text, true);
    }
    let mut text = if en {
        with_english_input(source, str::to_owned)
    } else {
        let mut english = amounts::expand_review_amounts(
            &korean_input(source).unwrap_or_else(|| source.to_owned()),
        );
        technology::names(&mut english, &[]);
        english
    };
    if !quoted(source) {
        if en {
            prepare_korean(&mut text);
        } else {
            prepare_english(&mut text);
        }
        developer_terms(&mut text, en);
    }
    (text, false)
}

pub(crate) fn valid_script(source: &str, output: &str, en: bool) -> bool {
    if en {
        english::valid(source, output)
    } else {
        output.chars().any(|c| ('가'..='힣').contains(&c))
            || crate::models::literal_product(source, output, &[])
    }
}

fn prepare_korean(text: &mut String) {
    // 코 can also count stitches. Require a paired memory specification.
    if text.contains("메모리") && text.contains('코') {
        static CORES: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"\b([1-9][0-9]{0,2}) *코([에의와] +[1-9][0-9]* *(?:GB|기가(?:바이트)?) *메모리)",
            )
            .unwrap()
        });
        *text = CORES
            .replace_all(text, |m: &Captures<'_>| {
                if english::technical::whole_start(text, m.get(0).unwrap().start()) {
                    format!("{}코어{}", &m[1], &m[2])
                } else {
                    m[0].to_owned()
                }
            })
            .into_owned();
    }
    // Whisper sometimes joins the abbreviation for millimetres to
    // 초. Repair the unit only in a time measurement, never the value.
    if text.contains("mm초")
        && ["지연", "시간", "레이턴시", "응답 속도"]
            .iter()
            .any(|cue| text.contains(cue))
    {
        static MS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"([0-9]) *mm초(\b|에서|로|까지|마다|입니다|이다|였|가|를|는)").unwrap()
        });
        *text = MS.replace_all(text, "${1}밀리초${2}").into_owned();
    }
    if text.contains("이상") || text.contains("이하") {
        inclusive_limit(text);
    }

    // Whisper can spell out one separator and print the next. Only
    // disambiguate 이점 in a software action, then use the shared parser.
    if text.contains("버전") && text.contains('점') && text.contains('.') {
        static MIXED_VERSION: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"\b(버전 *[영공일이삼사오육칠팔구십백천0-9]+ *점 *[0-9]+)\.",
                r"([0-9]+(?:을|를|으로|로) +(?:설치|사용|업데이트|배포|업그레이드|변경))"
            ))
            .unwrap()
        });
        if let std::borrow::Cow::Owned(raw) = MIXED_VERSION.replace_all(text, "${1}점${2}")
            && let std::borrow::Cow::Owned(value) = english::numbers::quantities(&raw)
        {
            *text = value;
        }
    }

    // A bare 세대 also means a generation. Require a separate counter in
    // that case. The hardware noun keeps 열대 (tropics) out of ordinary text.
    if text.contains('대')
        && ["서버", "인스턴스", "컴퓨터", "노트북"]
            .iter()
            .any(|n| text.contains(n))
    {
        static DEVICES: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\b((?:서버|인스턴스|컴퓨터|노트북)(?:를|을|는|가|이|은)? +)([가-힣]{1,3})( *)대(를|가|는|로|에서|씩|만|까지|입니다)?\b").unwrap()
        });
        *text = DEVICES
            .replace_all(text, |m: &Captures<'_>| {
                if let Some(n) = english::numbers::native(&m[2])
                    && (n != 3 || !m[3].is_empty())
                {
                    let end = m.get(4).map_or("", |s| s.as_str());
                    format!("{}{n}대{end}", &m[1])
                } else {
                    m[0].to_owned()
                }
            })
            .into_owned();
    }

    // Whisper sometimes drops a full stop on the final pass. Keep a clear
    // transition between clauses even on short drafts, in the MT copy only.
    if text.contains("죠 ") || text.contains("고요 ") {
        static TRANSITION: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"([가-힣](?:죠|고요)) +",
                r"(그럼|그러면|그래서|그런데|하지만|이어서|다음으로|반면에?|대신|이제|여러|다양한)\b"
            ))
            .unwrap()
        });
        if let std::borrow::Cow::Owned(updated) = TRANSITION.replace_all(text, "$1. $2") {
            *text = updated;
        }
    }
    // A long run of unpunctuated speech can lose its second clause in Chrome.
    if text.len() >= 120 && text.split_whitespace().nth(9).is_some() {
        static END: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"([가-힣]니다|는데요|인데요|되고요|했고요|있고요|이고요|",
                r"했죠|였죠|었죠|시죠|거죠|었어요|았어요|거예요|거든요) +"
            ))
            .unwrap()
        });
        if let std::borrow::Cow::Owned(updated) = END.replace_all(text, "$1. ") {
            *text = updated;
        }
    }
}

// Chrome can render 이하 as "less than" or even "at least". Spell out
// inclusive limits before a single, complete measurement in the MT copy.
fn inclusive_limit(text: &mut String) {
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b([0-9]+(?:\.[0-9]+)? *(?:GB|기가바이트|ms|밀리초|초|분|시간|일|개월|명|개|대|%|퍼센트)) *",
            r"(이상|이하)(?:$|[.!?]| *(?:필요|걸립|걸려|있어야|입니다|이어야|여야|소요))"
        ))
        .unwrap()
    });
    let Some(m) = LIMIT.captures(text) else {
        return;
    };
    let value = m.get(1).unwrap();
    let bound = m.get(2).unwrap();
    let before = &text[..value.start()];
    if !english::technical::whole_start(text, value.start())
        || before.ends_with(['-', '+', '−', '~', '–', ',', '.'])
        || before.contains(char::is_numeric)
        || text[bound.end()..].contains(char::is_numeric)
        || [
            "최대",
            "최소",
            "적어도",
            "많아도",
            "약 ",
            "않",
            "아니",
            "없",
        ]
        .iter()
        .any(|word| text.contains(word))
    {
        return;
    }
    let prefix = if bound.as_str() == "이상" {
        "최소"
    } else {
        "최대"
    };
    let replacement = format!("{prefix} {}", value.as_str());
    let memory = before.trim() == "메모리간"
        && (value.as_str().ends_with("GB") || value.as_str().ends_with("기가바이트"))
        && text[bound.end()..].trim_start().starts_with("필요");
    text.replace_range(value.start()..bound.end(), &replacement);
    if memory {
        *text = text.replacen("메모리간", "메모리가", 1);
    }
}

// "More than" excludes the endpoint. Only fix the comparison when
// both sides name the same single value and unit.
fn strict_minimum(source: &str, target: &str) -> Option<String> {
    if !target.contains("이상") || quoted(source) || quoted(target) {
        return None;
    }
    static MORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:more than|(?:there (?:are|were)|ha(?:s|ve|d)|supports?|serves?) (?P<over>over)) +",
            r"(?P<value>[0-9]+(?:[.,][0-9]+)*|[a-z]+(?:[ -][a-z]+){0,4}?) *",
            r"(?P<unit>GB|gigabytes?|ms|milliseconds?|seconds?|minutes?|hours?|days?|percent|won|",
            r"(?P<person>users?|people|students?|participants?|attendees?|employees?|customers?|members?))\b"
        )).unwrap()
    });
    static NEGATIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:no|not|never|nothing|cannot|without|hardly|barely|little|less|almost|only)\b|n['’]t\b").unwrap()
    });
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b([0-9]+(?:[.,][0-9]+)*[만억조]?|[일이삼사오육칠팔구십백천만억조]+) *",
            r"(GB|기가바이트|밀리초|초|분|시간|일|명|%|퍼센트|원) *이상(의 |이 필요|이 |입니다|이다| 소요| 걸|$|[.!?,])"
        )).unwrap()
    });
    let a = MORE.captures(source)?;
    let b = LIMIT.captures(target)?;
    let only = |s: &str, span: regex::Match<'_>| {
        !s[..span.start()].contains(char::is_numeric) && !s[span.end()..].contains(char::is_numeric)
    };
    // "No more than" negates the comparison. "Do not allocate more
    // than" negates the action and still excludes the endpoint.
    let prohibition = source
        .split_at_checked("do not ".len())
        .is_some_and(|(start, rest)| {
            start.eq_ignore_ascii_case("do not ")
                && !NEGATIVE.is_match(rest)
                && rest
                    .split_whitespace()
                    .next()
                    .is_some_and(|verb| !verb.eq_ignore_ascii_case("more"))
                && (target.contains("지 마") || target.contains("지 말"))
        });
    if !only(source, a.name("value")?)
        || !only(target, b.get(1)?)
        || NEGATIVE.is_match(source) && !prohibition
        || target.contains("최소")
    {
        return None;
    }
    // "Over three days" can describe a period rather than a limit.
    let people = a.name("person").is_some();
    if !people && a.name("over").is_some() {
        return None;
    }
    let unit = a["unit"].to_ascii_lowercase();
    let name = match unit.as_str() {
        "ms" => "milliseconds",
        _ if people => "person",
        "gb" if &a["unit"] == "GB" => "GB",
        _ => &unit,
    };
    let expected = amount::english(&format!("{} {name}", &a["value"]))?;
    let phrase = &target[b.get(1)?.start()..b.get(2)?.end()];
    let actual = if phrase.is_ascii() {
        amount::english(phrase)?
    } else {
        amount::korean(phrase)?
    };
    if expected.ko != actual.ko {
        return None;
    }
    let consonant = matches!(&b[2], "분" | "시간" | "일" | "명" | "원");
    let end = b.get(3)?;
    let (suffix, through) = match (end.as_str(), consonant) {
        ("의 ", true) => ("이 넘는 ", end.end()),
        ("의 ", false) => ("가 넘는 ", end.end()),
        ("이 필요", _) => ("보다 더 필요", end.end()),
        ("입니다", true) => ("을 넘습니다", end.end()),
        ("입니다", false) => ("를 넘습니다", end.end()),
        ("이다", true) => ("을 넘는다", end.end()),
        ("이다", false) => ("를 넘는다", end.end()),
        ("이 ", _) if &b[2] == "명" => (" 넘게 ", end.end()),
        ("이 ", _) => return None,
        (" 소요" | " 걸", _) => (" 넘게", end.start()),
        _ => (" 초과", end.start()),
    };
    Some(format!(
        "{}{}{}",
        &target[..b.get(2)?.end()],
        suffix,
        &target[through..]
    ))
}

const MOTION_PAIR: &str = "a proposer and a supporter for the agenda";

pub(crate) fn revise_korean(source: &str, target: &str) -> Option<String> {
    let mut revised = strict_minimum(source, target);
    let attendance = source.contains("notices of absence") || source.contains("Notices of absence");
    let disclosure = source.contains("disclosure of relevant interests")
        || source.contains("disclosures of relevant interests");
    let motion = source.contains(MOTION_PAIR);
    if !(attendance || disclosure || motion) || quoted(source) || quoted(target) {
        return revised;
    }
    let mut correct = |phrases: &[&str], replacement: &str| {
        let text = revised.as_deref().unwrap_or(target);
        if let Some(phrase) = phrases.iter().find(|p| text.contains(**p)) {
            revised = Some(text.replacen(phrase, replacement, 1));
        }
    };
    if attendance {
        correct(&["결석 통지", "부재에 대한 통지", "부재 통보"], "불참 통보");
    }
    if disclosure {
        correct(
            &[
                "관련 이익의 공개",
                "관련 이해 관계의 공개",
                "관련 이해관계의 공개",
            ],
            "이해관계 신고",
        );
    }
    if motion {
        correct(&["제안자와 지지자"], "발의자와 재청자");
    }
    revised
}

// Chrome reads apologies as regret and interest as curiosity. Keep these
// readings limited to a meeting question or a formal notice.
fn agenda(text: &mut String) {
    static CUE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:apologies|interests?|minutes)\b").unwrap());
    if !CUE.is_match(text) {
        return;
    }
    static RULES: LazyLock<[(Regex, &str); 8]> = LazyLock::new(|| {
        [
            (
                r"((?:are there|do we have|have we received) any|received|no|the following) apologies for absence([.,?!]| from |$)",
                "$1 notices of absence$2",
            ),
            (
                r"((?:are there|do we have|have we received) any) apologies (for (?:the|this|today['’]s|tonight['’]s) meeting)\?",
                "$1 notices of absence $2?",
            ),
            (r"apologies for absence (were received|from )", "Notices of absence $1"),
            (
                r"(start with|agenda item is) (?:the )?apologies and declarations? of interests?([.,?!]|$)",
                "$1 notices of absence and disclosures of relevant interests$2",
            ),
            (
                r"(members? (?:wish|want)(?:ing)? to) declare (?:an|any) interests?\?",
                "$1 disclose any relevant interests?",
            ),
            (
                r"((?:no|any) members? (?:(?:have|has) )?)declared (?:an|any) interests?([.?!]|$)",
                "${1}reported any relevant interests$2",
            ),
            (
                r"((?:next|first) (?:agenda )?item is) declarations? of interests?([.]|$)",
                "$1 the disclosure of relevant interests$2",
            ),
            (
                r"take the (?:meeting )?minutes as (?:read|red)([?,.]|$)",
                "consider the meeting minutes to have been read$1",
            ),
        ].map(|(rule, replacement)| (Regex::new(&format!(r"(?i)\b{rule}")).unwrap(), replacement))
    });
    for (rule, replacement) in RULES.iter() {
        if let std::borrow::Cow::Owned(value) = rule.replace_all(text, *replacement) {
            *text = value;
        }
    }
}

fn prepare_english(text: &mut String) {
    agenda(text);
    // A single time-of-day marker can cover both hours. Make both explicit
    // so the normal number and direction checks still validate the change.
    if text.contains(" from ") && text.contains(" in the ") {
        static SCHEDULE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(?i)\b((?:meeting|appointment|session|interview|call|class|workshop|demo)",
                r"(?: time)? from )([a-z0-9]+) to ([a-z0-9]+) in the (morning|afternoon|evening)\b"
            ))
            .unwrap()
        });
        *text = SCHEDULE
            .replace_all(text, |m: &Captures<'_>| {
                let period = m[4].to_ascii_lowercase();
                let clock = |word| {
                    let hour = super::time::hour(word)?;
                    match period.as_str() {
                        "morning" if hour < 12 => Some(hour),
                        "afternoon" if hour <= 6 => Some(hour + 12),
                        "evening" if (5..=11).contains(&hour) => Some(hour + 12),
                        _ => None,
                    }
                };
                match (clock(&m[2]), clock(&m[3])) {
                    (Some(a), Some(b)) => format!("{}{:02}:00 to {:02}:00", &m[1], a, b),
                    _ => m[0].to_owned(),
                }
            })
            .into_owned();
    }
    if text.contains("ms") || text.contains("millisecond") {
        static LATENCY: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^lac(?:en[sc]e?y?|iancy) ((?:dropped|fell|rose|increased|decreased) (?:from|to|by) [0-9,.]+ *(?:ms|milliseconds?)\b)").unwrap()
        });
        *text = LATENCY.replace(text, "Latency $1").into_owned();
    }
    // "Motion carries" at a sentence boundary is a vote result. Preserve
    // other uses such as "the motion carries the load".
    if text.contains("carries") {
        static VOTE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(^|[.!?] +(?:- +)?)(?:the )?motion carries([.!]|$)").unwrap()
        });
        *text = VOTE
            .replace_all(text, "${1}The proposal was approved${2}")
            .into_owned();
    }
    // In a vote request, a draft may stop at "second" before the final
    // syllable of "seconder". Leave an ordinal followed by a noun alone.
    if text.contains("mover") {
        static SECOND: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\b((?:do|could|can|may) (?:we|I) (?:have|get) a mover and (?:a )?second)((?:,? please)?[?!.]?)$").unwrap()
        });
        if let std::borrow::Cow::Owned(updated) = SECOND.replace(text, "${1}er$2") {
            *text = updated;
        }
    }
    let (clarified, procedure) = source::clarify(text, &[]);
    *text = clarified;
    // Chrome reads "seconder" as an assistant and "second" as an ordinal.
    if procedure && text.contains("second") {
        *text = text
            .replace("a proposer of the motion and a seconder", MOTION_PAIR)
            .replace(
                "Is there a seconder?",
                "Is there anyone to formally support this proposal?",
            )
            .replace(
                "I will second the motion.",
                "I formally support the proposal.",
            );
    }
}

// Chrome translates the Korean loanword literally as "full request".
// Give it an unambiguous spelling only when the speaker is discussing code.
fn developer_terms(text: &mut String, en: bool) {
    if en
        && text.contains("리퀘스트")
        && [
            "빌드",
            "브랜치",
            "병합",
            "커밋",
            "머지",
            "코드 리뷰",
            "깃허브",
        ]
        .iter()
        .any(|term| text.contains(term))
    {
        static PULL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\b풀 ?리퀘스트(\b|를|가|는|로|에|의|도|입니다)").unwrap()
        });
        *text = PULL.replace_all(text, "pull request$1").into_owned();
    } else if !en && text.contains(['q', 'Q']) {
        static PULL: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)\bpull request(s?)\b").unwrap());
        static CODE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\b(merge|merged|merging|build|commit|branch|repository|github|gitlab|code review)\b").unwrap()
        });
        if PULL.is_match(text) && CODE.is_match(text) {
            *text = PULL
                .replace_all(
                    text,
                    |c: &Captures<'_>| {
                        if c[1].is_empty() { "PR" } else { "PRs" }
                    },
                )
                .into_owned();
        }
    }
}

// A rejected translation can have the right currency but the wrong scale.
// Protect one unambiguous amount. Never guess which of several values moved.
pub(crate) fn currency_retry(source: &str) -> Option<(String, String)> {
    static MONEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b([1-9][0-9]{0,2}(?:,[0-9]{3})+(?:\.[0-9]+)?) +(won|yen|euros?)\b")
            .unwrap()
    });
    if !source.contains(',') || source.contains(['[', ']']) || quoted(source) {
        return None;
    }
    let captures = MONEY.captures(source)?;
    let token = captures.get(0).unwrap();
    let before = &source[..token.start()];
    let after = &source[token.end()..];
    if before.ends_with([',', '.', '$', '€', '¥', '₩', '+', '-', '−'])
        || !after.is_empty() && !after.starts_with(['.', ',', '!', '?', ';', ':'])
        || before.contains(char::is_numeric)
        || after.contains(char::is_numeric)
    {
        return None;
    }
    let money = match captures[2].to_ascii_lowercase().as_str() {
        "won" => "₩[A1]",
        "yen" => "[A1] yen",
        "euro" => "[A1] euro",
        _ => "[A1] euros",
    };
    Some((format!("{before}{money}{after}"), captures[1].to_owned()))
}
