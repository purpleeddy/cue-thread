//! Korean-to-English captions. The existing history stores source and output
//! in the legacy `english` and `korean` fields, regardless of direction.
pub(super) mod numbers;
pub(super) mod technical;
use super::{
    ContextTurn, TranslationDiagnostics, TranslationPass, translation_punctuation,
    validation::leaked_prompt_heading,
};
use regex::Regex;
use std::sync::LazyLock;

pub(crate) const INVALID: &str = "번역 모델이 영어 문장을 반환하지 않았습니다.";

pub(crate) fn latin_only(text: &str) -> bool {
    static OTHER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{Alphabetic}&&\P{Latin}]").unwrap());
    !OTHER.is_match(text)
}

pub(super) fn valid(source: &str, text: &str) -> bool {
    // Incomplete clauses can cause an inline prompt label in place of
    // the missing object. Leave literal labels in the source alone.
    let lower = text.to_ascii_lowercase();
    latin_only(text)
        && !["[source text]", "[background information]"]
            .iter()
            .any(|label| lower.contains(label) && !source.to_ascii_lowercase().contains(label))
        && text.chars().any(|c| c.is_ascii_alphabetic())
        && !leaked_prompt_heading(source, text)
        && !lower.starts_with("translation:")
}

// Normalize only unambiguous spoken won amounts in the MT input. In
// particular, never convert plain nouns such as 사원 or part of a larger sum.
pub(super) fn spoken_won(source: &str) -> std::borrow::Cow<'_, str> {
    static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b([일이삼사오육칠팔구]?)(십|백|천)?(만|억) *원(\b|을|이|에|씩|으로|짜리|입니다|이에요|은|만|과|정도)").unwrap()
    });
    if !source.contains('원') {
        return source.into();
    }
    AMOUNT.replace_all(source, |m: &regex::Captures<'_>| {
        // 만원 can mean "full" (a bus or venue), unlike a separated 만 원.
        if m[0].starts_with("만원") {
            return m[0].to_owned();
        }
        let before = source[..m.get(0).unwrap().start()].trim_end();
        if before.split_whitespace().next_back().is_some_and(|word| {
            word.chars()
                .all(|c| c.is_ascii_digit() || "영공일이삼사오육칠팔구십백천만억조점,.".contains(c))
        }) {
            return m[0].to_owned();
        }
        let digit = "일이삼사오육칠팔구"
            .chars()
            .position(|c| m[1].starts_with(c))
            .map_or(1, |n| n + 1);
        let factor = match m.get(2).map(|s| s.as_str()) {
            Some("천") => 1000,
            Some("백") => 100,
            Some("십") => 10,
            _ => 1,
        };
        let scale = if &m[3] == "만" { 10_000 } else { 100_000_000 };
        format!("{} 원{}", digit as u64 * factor * scale, &m[4])
    })
}

// Compare a single explicit elapsed time. A different count and unit can
// express the same duration, and calendar labels can be dates.
fn duration_conflict(source: &str, output: &str) -> Option<super::Review> {
    use super::measurements::{Quantity, Unit, measurements, standalone_value};
    fn single(text: &str) -> Option<(u64, Unit)> {
        let start = text.find(|c: char| c.is_ascii_digit())?;
        let rest = text[start..].trim_start_matches(|c: char| c.is_ascii_digit());
        if !standalone_value(&text[..start], rest, &[]) {
            return None;
        }
        let mut values = measurements(text).into_iter();
        let (value, Some(unit)) = values.next()? else {
            return None;
        };
        let count = value.parse::<u64>().ok()?;
        (count > 0
            && values.next().is_none()
            && matches!(
                unit,
                Unit::Millisecond
                    | Unit::Quantity(Quantity::Second | Quantity::Minute | Quantity::Hour)
            ))
        .then_some((count, unit))
    }
    let (expected, unit) = single(source)?;
    let output = output.to_ascii_lowercase();
    let (actual, other) = single(&output)?;
    // Mixed spellings like "한 시간 30분" also have only one digit group.
    static MIXED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"[한두세네섯곱덟홉열일이삼사오육칠팔구십]\s*(?:시간|분)\s*[0-9]|",
            r"(?:시간|분|초)\s*(?:반|[일이삼사오육칠팔구십]+\s*(?:분|초))"
        ))
        .unwrap()
    });
    static EN_UNITS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:days?|hours?|minutes?|seconds?|milliseconds?|ms)\b").unwrap()
    });
    if MIXED.is_match(source) || EN_UNITS.find_iter(&output).nth(1).is_some() {
        return None;
    }
    match (expected == actual, unit == other) {
        (true, false) => Some(super::Review::UnitMismatch),
        (false, true) => Some(super::Review::NumberMismatch),
        _ => None,
    }
}

// Limit automated review to explicit cues. A literal number comparison is
// unsafe for clock conversions, spellings such as "five", and Korean scales.
pub(super) fn review(source: &str, output: &str) -> Option<super::Review> {
    use super::{
        Review,
        measurements::{Unit, measurements},
    };
    if latin_only(source) {
        return None;
    }
    if technical::mismatch(source, output) || numbers::version_mismatch(source, output) {
        return Some(Review::NumberMismatch);
    }
    static PROHIBITION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"지\s*(?:마세요|마십시오|말고|않(?:았|습니다|아요))|면\s*안\s*됩|[이가]\s*아니라",
        )
        .unwrap()
    });
    static NEGATIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:not|no|cannot|never|avoid|instead|rather|refrain|",
            r"prohibited|forbidden|failed|unable|unless)\b|n['’]t\b"
        ))
        .unwrap()
    });
    if PROHIBITION.is_match(source) && !NEGATIVE.is_match(output) {
        // "Without approval" can occur on either side of a prohibition.
        // "Stop" may itself be the action that must not be taken.
        let mut words = output.split(|c: char| !c.is_ascii_alphabetic());
        let without =
            !source.contains("없이") && words.clone().any(|w| w.eq_ignore_ascii_case("without"));
        let stop = !["중지", "중단", "멈추", "정지"]
            .iter()
            .any(|s| source.contains(s))
            && words.any(|w| w.eq_ignore_ascii_case("stop"));
        if !without && !stop {
            return Some(Review::MissingNegation);
        }
    }
    if source.contains('원') && output.chars().any(|c| c.is_ascii_digit()) {
        let amounts = |s: &str| {
            measurements(s)
                .into_iter()
                .filter_map(|(n, u)| (u == Some(Unit::Won)).then_some(n))
                .collect::<Vec<_>>()
        };
        // The shared scanner combines 억 and a numeric 만 group. Expand
        // the thousands notation only for the reverse-direction check.
        static THOUSANDS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(\d+억) *([1-9])천만 *원").unwrap());
        let normalized = super::amount::korean_in_sentence(source);
        let normalized = spoken_won(&normalized);
        let expected = amounts(&THOUSANDS.replace_all(&normalized, "${1} ${2}000만 원"));
        if !expected.is_empty() {
            let output = output.to_ascii_lowercase();
            let actual = amounts(&output);
            if expected.len() == 1 && actual.is_empty() {
                let foreign = |text: &str| {
                    measurements(text)
                        .into_iter()
                        .filter(|(_, unit)| {
                            unit.as_ref()
                                .is_some_and(|u| u.is_currency() && *u != Unit::Won)
                        })
                        .count()
                };
                if foreign(source) == 0 && foreign(&output) == 1 {
                    return Some(Review::UnitMismatch);
                }
            }
            if !actual.is_empty() && actual.len() == expected.len() && actual != expected {
                return Some(Review::NumberMismatch);
            }
        }
    }
    if source.contains('%') || source.contains("퍼센트") {
        let percentages = |s: &str| {
            measurements(s)
                .into_iter()
                .filter_map(|(n, u)| (u == Some(Unit::Percent)).then_some(n))
                .collect::<Vec<_>>()
        };
        let expected = percentages(&numbers::quantities(source));
        if !expected.is_empty() && output.chars().any(|c| c.is_ascii_digit()) {
            let actual = percentages(output);
            if actual.is_empty() {
                return Some(Review::MissingUnit);
            }
            if actual != expected {
                return Some(Review::NumberMismatch);
            }
        }
    }
    duration_conflict(source, output)
}

pub(super) fn direct(source: &str) -> Option<String> {
    if latin_only(source) {
        Some(source.to_owned())
    } else {
        numbers::spoken_number(source)
    }
}

pub(super) fn translate(
    source: &str,
    recent: &[ContextTurn],
    verify_final: bool,
    mut complete: impl FnMut(&[String], TranslationPass) -> Result<String, String>,
) -> (Result<String, String>, TranslationDiagnostics) {
    let mut trace = TranslationDiagnostics {
        english_target: true,
        ..Default::default()
    };
    if source.trim().is_empty() {
        return (Err(super::EMPTY_SOURCE.into()), trace);
    }
    if let Some(text) = direct(source) {
        return (Ok(text), trace);
    }
    // Restrict context to explicit references. Short acknowledgements in
    // particular can easily elicit a translation of the previous turn.
    let mut background = Vec::new();
    if [
        "그거", "그것", "그건", "그걸", "그분", "거기", "그때", "이거", "이건", "이걸",
    ]
    .iter()
    .any(|s| source.trim_start().starts_with(s))
        && let Some(previous) = recent.last()
        && previous.english.chars().any(|c| ('가'..='힣').contains(&c))
        && previous.english != source
    {
        background.push(previous.english.clone());
        trace.initial_context.push(previous.clone());
    }
    let mut run = |context: &[String], pass| {
        complete(context, pass).map(|text| super::align_output(source, &text, true).unwrap_or(text))
    };
    let result = (|| {
        let first = run(&background, TranslationPass::Standard)?;
        trace.echo_detected = trace.initial_context.iter().any(|turn| {
            !turn.korean.is_empty() && turn.korean.trim().eq_ignore_ascii_case(first.trim())
        });
        trace.script_detected = !latin_only(&first);
        trace.retry_reason = review(source, &first);
        let output =
            if !trace.echo_detected && valid(source, &first) && trace.retry_reason.is_none() {
                first
            } else {
                trace.no_context_retry_attempted = true;
                let retry = run(&[], TranslationPass::Review)?;
                if !valid(source, &retry) {
                    return Err(INVALID.to_owned());
                }
                if trace
                    .initial_context
                    .iter()
                    .any(|turn| turn.korean.trim().eq_ignore_ascii_case(retry.trim()))
                {
                    // Only the Korean pipeline reschedules rejected previews.
                    trace.unresolved_echo = verify_final;
                    return Err(super::CONTEXT_ECHO_REVIEW.into());
                }
                trace.no_context_correction_used = true;
                retry
            };
        Ok(translation_punctuation(source, output, verify_final))
    })();
    (result, trace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_prompt_label_requires_retry_unless_quoted_by_speaker() {
        let (result, trace) = translate(
            "를 제공하기 위해서 만든 모델입니다.",
            &[],
            true,
            |_, pass| {
                Ok(if matches!(pass, TranslationPass::Standard) {
                    "A model made to provide [Source Text]."
                } else {
                    "A model made to provide it."
                }
                .into())
            },
        );
        assert!(trace.no_context_retry_attempted);
        assert_eq!(result.unwrap(), "A model made to provide it.");
        assert!(valid("[Source Text]를 찾으세요.", "Find [Source Text]."));
        assert!(!valid("문맥", "See [background information] here."));
    }

    #[test]
    fn negation_must_cover_the_action() {
        for (source, wrong, correct) in [
            (
                "승인 없이는 배포하면 안 됩니다.",
                "Deploy without approval.",
                "Do not deploy without approval.",
            ),
            ("중지하지 마세요.", "Stop.", "Don't stop."),
            ("멈추지 마세요.", "Stop.", "Do not stop."),
        ] {
            assert_eq!(
                review(source, wrong),
                Some(super::super::Review::MissingNegation)
            );
            assert_eq!(review(source, correct), None);
        }
    }

    #[test]
    fn one_explicit_duration_can_change_units_only_with_a_new_count() {
        use super::super::Review;
        for (source, output, reason) in [
            (
                "저장 시간은 15분입니다.",
                "The save time is 15 seconds.",
                Review::UnitMismatch,
            ),
            (
                "15초 동안 기다리세요.",
                "Wait for 50 seconds.",
                Review::NumberMismatch,
            ),
            ("대기 시간 15분", "Wait 15 hours.", Review::UnitMismatch),
            (
                "응답은 150밀리초입니다.",
                "The response takes 150 seconds.",
                Review::UnitMismatch,
            ),
        ] {
            assert_eq!(review(source, output), Some(reason), "{source}");
        }
        for (source, output) in [
            ("저장 시간은 15분입니다.", "The save time is 15 minutes."),
            ("저장 시간은 15분입니다.", "The save time is 900 seconds."),
            ("응답은 1000밀리초입니다.", "The response takes 1 second."),
            ("한 시간 30분입니다.", "It takes 90 minutes."),
            ("90분입니다.", "It takes one hour and 30 minutes."),
            ("1시간 30분입니다.", "It takes 90 minutes."),
            ("0초입니다.", "It takes 0 minutes."),
            ("15분입니다.", "It takes fifteen minutes."),
            ("오후 3시 15분입니다.", "It is 15 minutes past three."),
            ("2025년이었어요.", "It was 1 year ago."),
            (
                "회의에 15분이 참석했습니다.",
                "15 people attended the meeting.",
            ),
        ] {
            assert_eq!(review(source, output), None, "{source}");
        }
    }

    #[test]
    fn spoken_prices_preserve_scales_and_compound_amounts() {
        assert_eq!(
            spoken_won("십만 원을 이십만 원으로 올려요."),
            "100000 원을 200000 원으로 올려요."
        );
        assert_eq!(
            spoken_won("예산은 삼억 원입니다."),
            "예산은 300000000 원입니다."
        );
        for input in [
            "영점 오억 원",
            "공점 삼만 원",
            "사원 모집",
            "버스가 만원입니다.",
            "객석은 만원이에요.",
            "3억 5천만 원",
            "십오만 원",
            "2천 만 원",
            "5만 원짜리",
            "이만 원인 분석을 끝내죠.",
        ] {
            assert_eq!(spoken_won(input), input);
        }
        assert_eq!(
            review("십만 원을 드려요.", "I will pay 10,000 won."),
            Some(super::super::Review::NumberMismatch)
        );
        assert_eq!(review("십만 원을 드려요.", "I will pay 100,000 won."), None);
    }

    #[test]
    fn preserves_english_and_translates_mixed_questions() {
        let source = "Renée, don’t wait 20 minutes.";
        let (result, trace) = translate(source, &[], true, |_, _| panic!());
        assert_eq!(result.unwrap(), source);
        assert!(trace.english_target);
        assert!(trace.review(source, source).is_none());
        let (result, _) = translate("API가 준비됐나요?", &[], true, |_, pass| {
            assert_eq!(pass, TranslationPass::Standard);
            Ok("Is the API ready.".into())
        });
        assert_eq!(result.unwrap(), "Is the API ready?");
    }

    #[test]
    fn english_review_rechecks_changes_in_meaning() {
        let mut calls = 0;
        let source = "삭제하지 마세요.";
        let (out, trace) = translate(source, &[], true, |_, _| {
            calls += 1;
            Ok(if calls == 1 {
                "Delete it."
            } else {
                "Don't delete it."
            }
            .into())
        });
        assert_eq!(calls, 2);
        assert!(trace.review(source, &out.unwrap()).is_none());
        assert!(review("비율이 30%입니다.", "The rate is 3%.").is_some());
        assert!(review("비율이 30%입니다.", "The rate is 30%.").is_none());
        let source = "본사는 100%, 지사는 74.3%를 달성했습니다.";
        assert!(review(source, "Headquarters reached 100% and the branch 74.3%.").is_none());
        assert_eq!(
            review(source, "The branch reached 74.3% and headquarters 100%."),
            Some(super::super::Review::NumberMismatch)
        );
    }

    #[test]
    fn numeric_utterances_need_no_completion() {
        for (source, expected) in [("십육.", "16"), ("영점 일점 일.", "0.1.1")] {
            let (out, trace) = translate(source, &[], true, |_, _| {
                panic!("unexpected translation call")
            });
            assert_eq!(out.unwrap(), expected);
            assert!(trace.review(source, expected).is_none());
        }
        assert!(review("구십구 점 구 퍼센트입니다.", "It is 9.9%.").is_some());
        assert!(review("구십구 점 구 퍼센트입니다.", "It is 99.9%.").is_none());
    }

    #[test]
    fn retries_invalid_output_once() {
        for invalid in [
            "영어 please",
            "こんにちは",
            "[Source Text]\nYes",
            "",
            "123",
            "中文 hello",
        ] {
            let mut attempts = 0;
            let (result, _) = translate("안녕하세요.", &[], true, |_, _| {
                attempts += 1;
                Ok(invalid.into())
            });
            assert_eq!(attempts, 2);
            assert_eq!(result.unwrap_err(), INVALID);
        }
    }

    #[test]
    fn repeated_echo_is_never_certified_or_requeued_as_a_preview() {
        let turn = ContextTurn {
            english: "시간을 확인해주세요.".into(),
            korean: "Check the time.".into(),
        };
        for final_input in [true, false] {
            let mut calls = 0;
            let (result, trace) = translate(
                "그건 언제죠?",
                std::slice::from_ref(&turn),
                final_input,
                |_, _| {
                    calls += 1;
                    Ok(turn.korean.clone())
                },
            );
            assert_eq!(calls, 2);
            assert_eq!(result.unwrap_err(), super::super::CONTEXT_ECHO_REVIEW);
            assert_eq!(trace.unresolved_echo, final_input);
            assert!(!trace.no_context_correction_used);
        }
    }

    #[test]
    fn retries_echo_without_background() {
        let turn = ContextTurn {
            english: "오늘 회의가 있어요.".into(),
            korean: "There's a meeting today.".into(),
        };
        let (result, trace) = translate(
            "그거 언제예요?",
            std::slice::from_ref(&turn),
            true,
            |ctx, pass| match pass {
                TranslationPass::Standard => {
                    assert_eq!(ctx, std::slice::from_ref(&turn.english));
                    Ok(turn.korean.clone())
                }
                TranslationPass::Review => {
                    assert!(ctx.is_empty());
                    Ok("When is it?".into())
                }
                _ => panic!(),
            },
        );
        assert_eq!(result.unwrap(), "When is it?");
        assert!(trace.echo_detected && trace.no_context_correction_used);
    }
}
