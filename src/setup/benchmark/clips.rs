//! Public benchmark audio. References are checked after inference, never used
//! as recognition hints. A miss is a caution, not an engine failure.
use regex::RegexSet;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::LazyLock,
};

#[derive(Clone, Copy, Hash)]
pub(super) struct Clip {
    pub audio: &'static [u8],
    // English and Korean renderings of the same fact. Accept paraphrases.
    facts: &'static [(&'static str, &'static str)],
}

impl Clip {
    pub fn matches(&self, text: &str, english: bool) -> bool {
        if self.facts.is_empty() {
            return true;
        }
        let patterns = self
            .facts
            .iter()
            .map(|&(en, ko)| if english { en } else { ko });
        RegexSet::new(patterns).unwrap().matches(text).matched_all()
    }
}

pub(super) const EN: [Clip; 2] = [
    Clip {
        audio: super::super::SAMPLE,
        facts: &[],
    },
    Clip {
        audio: include_bytes!("../../../support/sample-en-2.pcm"),
        facts: &[
            (
                r"(?i)\b(?:three|3) (?:people|persons|occupants|of them)\b",
                r"(?:^|[^0-9가-힣])(?:세|3) *(?:사람|명|분)",
            ),
            (
                concat!(
                    r"(?i)\b(?:(?:none|no one|nobody|no)\b[^.?!]{0,32}\b(?:hurt|injur\w*)|",
                    r"(?:not|weren['’]t|wasn['’]t) (?:hurt|injured)|",
                    r"(?:were|was|all|escaped|emerged) (?:unharmed|unhurt))\b",
                ),
                concat!(
                    r"(?:다치|부상(?:을? *입|당하|하))지 *않|",
                    r"(?:다친 *(?:사람|분|이|곳)|부상자?)[은는이가도]? *(?:(?:한|1) *명도|전혀|아무도)? *없|",
                    r"무사(?:했|합|해|하[다고며셨]| *(?:[.!?]|$))",
                ),
            ),
        ],
    },
];

pub(super) const KO: [Clip; 2] = [
    Clip {
        audio: include_bytes!("../../../support/sample-ko-1.pcm"),
        facts: &[
            (
                r"(?i)\b(?:70|seventy) *(?:km|kilomet(?:er|re)s?)\b",
                r"(?:^|[^0-9가-힣]|약)(?:70|칠십) *(?:[kK][mM]|[킬키]로미터|㎞)",
            ),
            (
                r"(?i)\b(?:100|(?:one|a) hundred) *(?:km|kilomet(?:er|re)s?)\b",
                r"(?:^|[^0-9가-힣]|약)(?:100|일?백) *(?:[kK][mM]|[킬키]로미터|㎞)",
            ),
        ],
    },
    Clip {
        audio: include_bytes!("../../../support/sample-ko-2.pcm"),
        facts: &[
            (
                r"(?i)\b(?:no|not|isn't|aren't)\b[^.?!]{0,18}\b(?:farewell|good[ -]?bye)\b",
                r"(?:작별|이별|안녕)[^.?!]{0,10}(?:아니|아닙|않)",
            ),
            (
                r"(?i)\b(?:new|next|another) (?:chapter|page)\b",
                r"(?:새로운|새|다음) *(?:장|챕터|페이지)(?:[의를을이가]|\b)",
            ),
        ],
    },
];

pub(in crate::setup) static FINGERPRINT: LazyLock<u64> = LazyLock::new(|| {
    let mut hash = DefaultHasher::new();
    (&EN, &KO).hash(&mut hash);
    hash.finish()
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_polarity_must_survive_recognition_and_translation() {
        assert!(EN[0].matches("This open-ended sample only checks timing.", true));
        assert!(EN[1].matches("The three people inside were unhurt.", true));
        assert!(EN[1].matches("집 안의 3명 중 다친 사람은 없었습니다.", false));
        assert!(EN[1].matches("The three people weren’t injured.", true));
        assert!(EN[1].matches("세 명 모두 무사했습니다.", false));
        assert!(EN[1].matches("세 명 모두 부상을 입지 않았습니다.", false));
        assert!(EN[1].matches("세 사람 중 부상자는 한 명도 없었다.", false));
        assert!(!EN[1].matches("All three occupants were hurt.", true));
        assert!(!EN[1].matches("The three people were not unharmed.", true));
        assert!(!EN[1].matches("세 명 모두 무사하지 않았습니다.", false));
        assert!(!EN[1].matches("세 명이 무사 하지는 못했다.", false));
        assert!(!EN[1].matches("3명이 부상으로 일할 수 없었습니다.", false));
        assert!(!EN[1].matches("13명 모두 무사했습니다.", false));
        assert!(KO[0].matches("약 칠십 킬로미터, 먼 쪽이 약 백 킬로미터입니다.", false));
        assert!(KO[0].matches("About seventy kilometers and 100 km.", true));
        assert!(!KO[0].matches("170 km and 100 km.", true));
        assert!(!KO[0].matches("약 17km, 약 100km입니다.", false));
        assert!(KO[1].matches("It isn't goodbye. It's a new chapter.", true));
        assert!(KO[1].matches("작별 인사가 아닙니다. 새로운 장의 시작입니다.", false));
        assert!(!KO[1].matches("This is goodbye. A new chapter begins.", true));
        assert!(!KO[1].matches("작별인상은 아닙니다. 새로운 장애의 시작입니다.", false));
    }
}
