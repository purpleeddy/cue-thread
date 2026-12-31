use super::{
    CONTEXT_ECHO_REVIEW, SCRIPT_REVIEW, TranslationPass,
    context::{ContextTurn, Experiment, translation_context},
    korean, measurements, translation_punctuation,
    validation::{
        Review, echoes_previous_translation, leaked_prompt_heading, missing_duration,
        review_with_glossary,
    },
};

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct TranslationDiagnostics {
    // Capture the selected turns for preview checks and evaluation fingerprints.
    // Neither the source text nor a previous translation belongs in the trace.
    #[serde(skip)]
    pub initial_context: Vec<ContextTurn>,
    #[serde(skip)]
    pub withheld_context: Vec<ContextTurn>,
    #[serde(skip)]
    pub(crate) english_target: bool,
    #[serde(skip)]
    pub(crate) glossary_price: bool,
    #[serde(skip)]
    pub(crate) glossary_time: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_reason: Option<Review>,
    pub echo_detected: bool,
    pub script_detected: bool,
    pub no_context_retry_attempted: bool,
    pub no_context_correction_used: bool,
    pub unresolved_echo: bool,
    pub unresolved_duration: bool,
}

impl TranslationDiagnostics {
    fn mismatch(&self, source: &str, translated: &str) -> Option<Review> {
        review_with_glossary(source, translated, self.glossary_price, self.glossary_time)
    }

    pub fn review(&self, source: &str, translated: &str) -> Option<&'static str> {
        if self.english_target {
            return super::english::review(source, translated).map(Review::message);
        }
        self.mismatch(source, translated)
            .or_else(|| self.unresolved_duration.then_some(Review::MissingDuration))
            .map(Review::message)
    }

    pub(crate) fn context_omits_duration(&self, source: &str, translated: &str) -> bool {
        !self.english_target
            && (!self.initial_context.is_empty() || !self.withheld_context.is_empty())
            && missing_duration(source, translated).is_some()
    }
}

// Keep punctuation shared by Korean and Japanese (e.g. the middle dot)
// out of this check. Han characters and Latin product names are also valid.
fn kana(c: char) -> bool {
    matches!(
        c,
        '\u{3041}'..='\u{3096}'
            | '\u{3099}'..='\u{309f}'
            | '\u{30a1}'..='\u{30fa}'
            | '\u{30fc}'..='\u{30ff}'
            | '\u{31f0}'..='\u{31ff}'
            | '\u{ff66}'..='\u{ff9f}'
            | '\u{1aff0}'..='\u{1afff}'
            | '\u{1b000}'..='\u{1b16f}'
    )
}

fn unexpected_kana(source: &str, text: &str, terms: &[(String, String)]) -> bool {
    if !text.chars().any(kana) {
        return false;
    }
    // Only a complete matched glossary spelling grants an exception. A
    // matching character or a kana string in the background is insufficient.
    let mut remaining = std::borrow::Cow::Borrowed(text);
    for (_, target) in terms {
        if target.chars().any(kana) && remaining.contains(target.as_str()) {
            remaining = std::borrow::Cow::Owned(remaining.replace(target.as_str(), " "));
        }
    }
    let runs = |c: char| !kana(c);
    remaining
        .split(runs)
        .any(|run| !run.is_empty() && !source.split(runs).any(|original| original == run))
}

fn literal_term(source: &str, text: &str, terms: &[(String, String)], context: &[String]) -> bool {
    // A complete registered spelling can use any script. It cannot excuse
    // dropping the rest of a sentence or ignoring an explicit glossary.
    let punctuation = ['.', '?', '!', '。', '？', '！'];
    let source = source.trim().trim_end_matches(punctuation);
    let text = text.trim().trim_end_matches(punctuation);
    if terms.is_empty() {
        return crate::models::literal_product(source, text, context);
    }
    terms
        .iter()
        .any(|(key, value)| key.eq_ignore_ascii_case(source) && value == text)
}

// A subtitle containing only "The API." can correctly translate to "API.".
// Require the model to return the exact initials, without the article. Full
// English sentences and unchanged two-word passthroughs still need Hangul.
fn literal_initialism(source: &str, translated: &str) -> bool {
    fn without_period(s: &str) -> &str {
        let s = s.trim();
        s.strip_suffix('.').unwrap_or(s)
    }
    let mut words = without_period(source).split_whitespace();
    let (Some(article), Some(initials), None) = (words.next(), words.next(), words.next()) else {
        return false;
    };
    article.eq_ignore_ascii_case("the")
        && (2..=8).contains(&initials.len())
        && initials.bytes().all(|letter| letter.is_ascii_uppercase())
        && without_period(translated) == initials
}

// Only a complete spelling can be rendered without guessing a separator or
// trusting a model to reproduce each digit. "I" may be a pronoun.
fn spoken_identifier(source: &str) -> Option<String> {
    const DIGITS: [&str; 10] = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    let source = source.trim();
    let mut words = source
        .strip_suffix('.')
        .unwrap_or(source)
        .split_whitespace()
        .peekable();
    let mut code = String::new();
    while let Some(letter) = words
        .next_if(|word| word.len() == 1 && word.as_bytes()[0].is_ascii_uppercase() && *word != "I")
    {
        if code.len() == 5 {
            return None;
        }
        code.push_str(letter);
    }
    let initials = code.len();
    if initials < 2 {
        return None;
    }
    for word in words {
        if code.len() - initials == 8 {
            return None;
        }
        let digit = DIGITS
            .iter()
            .position(|name| word.eq_ignore_ascii_case(name))?;
        code.push(char::from(b'0' + digit as u8));
    }
    if code.len() - initials < 2 {
        return None;
    }
    if source.ends_with('.') {
        code.push('.');
    }
    Some(code)
}

#[cfg(test)]
pub(super) fn translate_checked_with(
    source: &str,
    recent: &[ContextTurn],
    verify_final: bool,
    experiment: Experiment,
    translate: impl FnMut(&str, &[String], TranslationPass) -> Result<String, String>,
) -> (Result<String, String>, TranslationDiagnostics) {
    translate_excluding(
        source,
        recent,
        verify_final,
        experiment,
        &[],
        &[],
        translate,
    )
}

// These abbreviations keep their spelling in Korean, even next to a particle.
// Preserve the translation path for glossary matches and model identifiers.
fn keep_korean(source: &str, has_terms: bool) -> bool {
    let hangul = |c| matches!(c, '가'..='힣');
    let identifier = |c: char| c.is_ascii_digit() || c == '_';
    source.chars().any(hangul)
        && source
            .split(|c: char| hangul(c) || !c.is_alphabetic())
            .all(|word| {
                word.is_empty()
                    || (!has_terms
                        && matches!(
                            word,
                            "AI" | "PDF" | "CSV" | "DOCX" | "XLSX" | "PPTX" | "PNG" | "JPEG"
                        ))
            })
        && source.match_indices("AI").all(|(at, word)| {
            !source[..at].ends_with(identifier)
                && !source[at + word.len()..].starts_with(identifier)
        })
}

pub(super) fn direct(source: &str, has_terms: bool) -> Option<String> {
    if keep_korean(source, has_terms) {
        return Some(source.to_owned());
    }
    if has_terms {
        return None;
    }
    spoken_identifier(source)
        .or_else(|| measurements::standalone_cardinal(source))
        .or_else(|| super::amount::english(source).map(|amount| amount.ko))
}

pub(super) fn translate_excluding(
    source: &str,
    recent: &[ContextTurn],
    verify_final: bool,
    experiment: Experiment,
    rejected: &[String],
    terms: &[(String, String)],
    mut translate: impl FnMut(&str, &[String], TranslationPass) -> Result<String, String>,
) -> (Result<String, String>, TranslationDiagnostics) {
    if let Some(text) = direct(source, !terms.is_empty()) {
        return (Ok(text), TranslationDiagnostics::default());
    }
    let context = translation_context(source, recent, verify_final, experiment);
    // Keep echo detection independent of the context sent to the model.
    let suppress = !rejected.is_empty() && context.iter().map(|turn| &turn.english).eq(rejected);
    let (context, withheld_context) = if suppress {
        (Vec::new(), context)
    } else {
        (context, Vec::new())
    };
    let english_context: Vec<_> = context.iter().map(|turn| turn.english.clone()).collect();
    let mut diagnostics = TranslationDiagnostics {
        initial_context: context,
        withheld_context,
        glossary_price: measurements::spoken_price_in_term(source, terms),
        glossary_time: super::time::in_term(source, terms),
        ..Default::default()
    };
    let mut run = |context: &[String], pass| -> Result<String, String> {
        let text = translate(source, context, pass)?;
        Ok(if terms.is_empty() {
            super::align_output(source, &text, false).unwrap_or(text)
        } else {
            text
        })
    };
    let result = (|| {
        let original = run(&english_context, TranslationPass::Standard)?;
        let expects_korean = source
            .split_whitespace()
            .filter(|word| word.starts_with(|c: char| c.is_ascii_alphabetic()))
            .count()
            >= 2;
        let literal = |text: &str| {
            literal_term(source, text, terms, &english_context)
                || (terms.is_empty() && literal_initialism(source, text))
        };
        let script_error = |text: &str| {
            if unexpected_kana(source, text, terms) {
                Some(SCRIPT_REVIEW)
            } else if super::foreign_script(text) && !literal(text) {
                Some(super::INVALID_KOREAN)
            } else {
                None
            }
        };
        let error = script_error(&original);
        let script = error.is_some();
        diagnostics.script_detected = script;
        if let Some(reason) = error
            && !verify_final
        {
            return Err(reason.into());
        }
        let context = if suppress {
            &diagnostics.withheld_context
        } else {
            &diagnostics.initial_context
        };
        let echoed = echoes_previous_translation(source, &original, context);
        diagnostics.echo_detected = echoed;
        // A copied English heading can be the entire response.
        let original = if expects_korean && !script && !echoed && !literal(&original) {
            korean(Ok(original))?
        } else {
            original
        };
        let review = if verify_final {
            diagnostics.mismatch(source, &original)
        } else {
            None
        };
        let omitted = verify_final && diagnostics.context_omits_duration(source, &original);
        if !script && !echoed && review.is_none() && !omitted {
            return Ok(translation_punctuation(source, original, verify_final));
        }
        // A changing draft must not double every preview's inference cost. Its final
        // source gets one normal attempt and at most one corrective request.
        if !script
            && echoed
            && (!verify_final || (suppress && !leaked_prompt_heading(source, &original)))
        {
            diagnostics.unresolved_echo = true;
            return Err(CONTEXT_ECHO_REVIEW.into());
        }
        // The first pass already ran without context. Repeating the same
        // request cannot restore a missing duration.
        if !script && !echoed && suppress && omitted && review.is_none() {
            diagnostics.unresolved_duration = true;
            return Ok(translation_punctuation(source, original, verify_final));
        }
        // A single request can address both a factual mismatch and copied context.
        diagnostics.retry_reason = if echoed {
            Some(Review::ContextEcho)
        } else if omitted {
            Some(Review::MissingDuration)
        } else {
            review
        };
        let retry_without_context = script || echoed || omitted;
        diagnostics.no_context_retry_attempted = retry_without_context;
        let candidate = run(
            if retry_without_context {
                &[]
            } else {
                &english_context
            },
            if script {
                TranslationPass::Script
            } else if review.is_some() || (echoed && english_context.is_empty()) {
                // Without history to remove, change the prompt on a heading leak.
                TranslationPass::Review
            } else {
                TranslationPass::Standard
            },
        );
        if let Ok(candidate) = candidate
            && !candidate.trim().is_empty()
            && script_error(&candidate).is_none()
            && ((!expects_korean && !script)
                || candidate.chars().any(|c| ('가'..='힣').contains(&c))
                || literal(&candidate))
            && diagnostics.mismatch(source, &candidate).is_none()
            && missing_duration(source, &candidate).is_none()
            && !echoes_previous_translation(source, &candidate, context)
        {
            diagnostics.no_context_correction_used = retry_without_context;
            return Ok(translation_punctuation(source, candidate, verify_final));
        }
        diagnostics.unresolved_duration = omitted;
        if let Some(reason) = error {
            Err(reason.into())
        } else if echoed {
            diagnostics.unresolved_echo = true;
            Err(CONTEXT_ECHO_REVIEW.into())
        } else {
            Ok(translation_punctuation(source, original, verify_final))
        }
    })();
    (result, diagnostics)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn korean_with_a_known_abbreviation_keeps_its_numbers_without_inference() {
        for source in [
            "PDF 12쪽을 열어 주세요.",
            "첨부한 CSV를  3개 받았어요.",
            "PPTX 파일을 PDF로 저장했어요.",
            "AI 연구는 기계가 지능적 행동을 요구하는",
            "AI로 3개를 찾았어요.",
        ] {
            for final_pass in [false, true] {
                let (output, trace) = translate_checked_with(
                    source,
                    &[],
                    final_pass,
                    Experiment::Default,
                    |_, _, _| panic!("unexpected translation"),
                );
                let text = output.unwrap();
                assert_eq!(text, source);
                assert_eq!(trace.review(source, &text), None);
            }
            assert_eq!(direct(source, true), None);
            assert_eq!(super::super::english::direct(source), None);
        }
        for mixed in [
            "Open the PDF 12쪽을 열어 주세요.",
            "PDF download가 필요합니다.",
            "STOP 지금 멈춰요.",
            "API가 준비됐나요?",
            "AI research를 검토합니다.",
            "AI_2를 선택하세요.",
            "AI2 모델을 씁니다.",
            "2AI 방식입니다.",
            "ai 연구입니다.",
            "AI研究를 살펴봅니다.",
            "AI 12",
            "PDF文件 12쪽을 봐요.",
            "PDF 12",
        ] {
            assert_eq!(direct(mixed, false), None, "{mixed}");
        }
    }

    #[test]
    fn data_rates_are_aligned_before_review_including_on_retry() {
        let source = "Read at 60 MB/s.";
        let wrong = "60 메가비트/초에 도달했습니다.";
        for retry in [false, true] {
            let (out, trace) =
                translate_checked_with(source, &[], true, Experiment::Default, |_, _, pass| {
                    Ok(if retry && pass == TranslationPass::Standard {
                        "속도는 20 MB/s입니다."
                    } else {
                        wrong
                    }
                    .into())
                });
            let text = out.unwrap();
            assert_eq!(text, "60 메가바이트/초에 도달했습니다.");
            assert_eq!(trace.retry_reason.is_some(), retry);
            assert!(trace.review(source, &text).is_none());
        }
        let (out, _) = translate_excluding(
            source,
            &[],
            true,
            Experiment::Default,
            &[],
            &[("Read".into(), "읽기".into())],
            |_, _, _| Ok(wrong.into()),
        );
        assert_eq!(out.unwrap(), wrong);

        let (out, trace) = super::super::english::translate(
            "업로드 속도가 80MB/s까지 나왔어요.",
            &[],
            true,
            |_, _| Ok("It peaked at 80 Mbps.".into()),
        );
        assert_eq!(out.unwrap(), "It peaked at 80 MB/s.");
        assert!(trace.retry_reason.is_none());
    }

    #[test]
    fn only_a_whole_matched_name_can_skip_the_hangul_check() {
        let terms = [("Blue Vale".into(), "BlueVale".into())];
        for final_input in [false, true] {
            let translate = |source, text: &str, glossary: &[(String, String)]| {
                translate_excluding(
                    source,
                    &[],
                    final_input,
                    Experiment::Default,
                    &[],
                    glossary,
                    |_, _, _| Ok(text.to_owned()),
                )
                .0
            };
            assert_eq!(
                translate("Blue Vale.", "BlueVale.", &terms).unwrap(),
                "BlueVale."
            );
            assert_eq!(
                translate("AWS bedrock.", "AWS Bedrock.", &[]).unwrap(),
                "AWS Bedrock."
            );
            assert!(translate("Blue Vale.", "BlueVale.", &[]).is_err());
            assert!(translate("Use Blue Vale.", "BlueVale.", &terms).is_err());
            assert!(translate("Blue Vale.", "Blue.", &terms).is_err());
            assert!(translate("AWS bedrock.", "Amazon Bedrock.", &[]).is_err());
            let override_name = [("AWS bedrock".into(), "베드록".into())];
            assert!(translate("AWS bedrock.", "AWS Bedrock.", &override_name).is_err());
        }
        assert!(literal_term(
            "Open Router.",
            "OpenRouter.",
            &[],
            &["We compared LLMs.".into()]
        ));
        assert!(!literal_term(
            "Open Router.",
            "OpenRouter.",
            &[],
            &["We fixed Wi-Fi.".into()]
        ));
    }
}
