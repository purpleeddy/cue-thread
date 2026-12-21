//! Bounded corroboration of two rare Korean number ambiguities. Only the
//! disputed span may change. Never splice a whole forced-language decode.
use super::{Model, RATE};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Default)]
pub(in crate::recognizer::streaming) struct Evidence {
    percent: u8,
}

impl Evidence {
    pub(in crate::recognizer::streaming) fn observe(&mut self, text: &str) {
        if self.percent < 2
            && text.split_whitespace().any(|word| {
                word.trim_matches(|c: char| !c.is_alphanumeric())
                    .eq_ignore_ascii_case("backpro")
            })
        {
            self.percent += 1;
        }
    }

    pub(in crate::recognizer::streaming) fn recover<M: Model>(
        &self,
        model: &mut M,
        pcm: &[f32],
        text: &str,
        chunks: &mut usize,
    ) -> Option<String> {
        let mut read = |audio: &[f32]| {
            *chunks += 1;
            model
                .decode(&mut M::State::default(), audio, "", Some("Korean"), 72)
                .ok()
        };
        // A repeated phonetic percentage may turn into English immediately
        // before the language switch. Require a matching Korean anchor.
        if self.percent >= 2
            && let Some((left, right)) = text.split_once(" back to our ")
            && !left.is_empty()
            && left.is_ascii()
            && left.split_whitespace().count() <= 4
            && let Some(first) = right.split_whitespace().next()
            && first.chars().count() >= 2
            && first.chars().all(super::hangul)
        {
            let audio = pcm.get(..RATE * 16 / 5)?;
            let heard = read(audio)?;
            if confirms_percent(&heard, first) {
                return Some(format!("{left} 100% {right}"));
            }
        }
        // In a technology discussion, a lost syllable can move a decade
        // by centuries. Do not infer the missing digit from the topic.
        if pcm.len() < 5 * RATE
            || !text.contains("천백")
            || !text.contains("년대")
            || ![
                "컴퓨터",
                "인공지능",
                "머신러닝",
                "음성 인식",
                "인터넷",
                "반도체",
                "소프트웨어",
            ]
            .iter()
            .any(|s| text.contains(s))
        {
            return None;
        }
        static DATE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\b천백 ?([이삼사오육칠팔구]?십) ?년대").unwrap());
        let m = DATE.captures(text)?;
        if text.matches("년대").count() != 1 {
            return None;
        }
        let prefix = &text[..m.get(0)?.start()];
        let anchor = prefix.split_whitespace().next_back()?;
        let mut confirmed = None;
        for window in [
            &pcm[pcm.len() - 4 * RATE..pcm.len() - RATE],
            &pcm[pcm.len() - 5 * RATE..],
        ] {
            let heard = read(window)?;
            let (_, suffix) = heard.rsplit_once(&format!("{anchor} 천"))?;
            let (digits, _) = suffix.split_once("년대")?;
            let digits = digits.replace(' ', "");
            let hundreds = digits.strip_suffix(&m[1])?.strip_suffix('백')?;
            if hundreds.chars().count() != 1 || !"이삼사오육칠팔구".contains(hundreds) {
                return None;
            }
            if confirmed.as_ref().is_some_and(|prior| prior != &digits) {
                return None;
            }
            confirmed = Some(digits);
        }
        let mut corrected = text.to_owned();
        corrected.replace_range(m.get(0)?.range(), &format!("천{} 년대", confirmed?));
        Some(corrected)
    }
}

fn confirms_percent(heard: &str, anchor: &str) -> bool {
    let Some((prefix, rest)) = heard
        .split_once("백프로 ")
        .or_else(|| heard.split_once("백 프로 "))
    else {
        return false;
    };
    if !prefix.is_empty() && !prefix.ends_with(char::is_whitespace) {
        return false;
    }
    let prev = prefix.split_whitespace().next_back().unwrap_or("");
    !prev.ends_with(['점', '.', ',', '-', '~'])
        && !prev.chars().last().is_some_and(|c| c.is_ascii_digit())
        && (prev.is_empty()
            || !prev
                .chars()
                .all(|c| "영공일이삼사오육칠팔구십백천만억조".contains(c)))
        && rest.split_whitespace().next() == Some(anchor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recognizer::Result;
    use std::collections::VecDeque;

    struct Reader(VecDeque<&'static str>);

    impl Model for Reader {
        type State = ();
        fn decode(
            &mut self,
            _: &mut (),
            _: &[f32],
            _: &str,
            language: Option<&str>,
            _: usize,
        ) -> Result<String> {
            assert_eq!(language, Some("Korean"));
            Ok(self.0.pop_front().unwrap().to_owned())
        }
    }

    #[test]
    fn percent_requires_a_standalone_value_and_anchor() {
        for word in [
            "이백프로 완료",
            "삼백 프로 완료",
            "삼 백프로 완료",
            "100 백 프로 완료",
            "백프로 준비",
            "점 백프로 완료",
        ] {
            assert!(!confirms_percent(word, "완료"));
        }
        assert!(confirms_percent("아마 백 프로 완료", "완료"));
        let mut evidence = Evidence::default();
        let mut reader = Reader(["아마 백 프로 완료"].into());
        let pcm = vec![0.1; 4 * RATE];
        let original = "I think back to our 완료 했어요.";
        let mut chunks = 0;
        evidence.observe("I think backpro.");
        assert_eq!(
            evidence.recover(&mut reader, &pcm, original, &mut chunks),
            None
        );
        assert_eq!(chunks, 0);
        evidence.observe("I think Backpro");
        assert_eq!(
            evidence
                .recover(&mut reader, &pcm, original, &mut chunks)
                .unwrap(),
            "I think 100% 완료 했어요."
        );
        assert_eq!(chunks, 1);
    }

    #[test]
    fn decade_needs_two_concordant_readings_in_technical_context() {
        let pcm = vec![0.1; 6 * RATE];
        let text = "컴퓨터는 천백팔십 년대에 보급됐어요.";
        let good = "컴퓨터는 천구백팔십 년대에";
        for (other, expected) in [
            (good, Some("컴퓨터는 천구백팔십 년대에 보급됐어요.")),
            ("컴퓨터는 천팔백팔십 년대", None),
            ("시기는 천구백팔십 년대", None),
        ] {
            let mut model = Reader([good, other].into());
            let evidence = Evidence::default();
            let mut chunks = 0;
            assert_eq!(
                evidence.recover(&mut model, &pcm, "고려는 천백팔십 년대에", &mut chunks),
                None
            );
            assert_eq!(chunks, 0);
            assert_eq!(
                evidence
                    .recover(&mut model, &pcm, text, &mut chunks)
                    .as_deref(),
                expected
            );
            assert_eq!(chunks, 2);
        }
    }
}
