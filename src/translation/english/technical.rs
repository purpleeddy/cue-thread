//! Prepare a copy for the English translator. Never edit the stored transcript.
use regex::{Captures, Regex};
use std::{borrow::Cow, sync::LazyLock};

// Read canonical Sino-Korean integers below 10,000. Reject digit strings,
// repeated scales, and partial parses rather than guessing at a quantity.
pub(in crate::translation) fn count(text: &str) -> Option<u32> {
    if let Ok(n) = text.parse::<u32>() {
        return (n > 0).then_some(n);
    }
    let (mut total, mut pending, mut previous) = (0, None, 10_000);
    for ch in text.chars() {
        let scale = match ch {
            '십' => 10,
            '백' => 100,
            '천' => 1000,
            _ => {
                let n = "일이삼사오육칠팔구".chars().position(|d| d == ch)? as u32 + 1;
                pending.replace(n).is_none().then_some(())?;
                continue;
            }
        };
        if scale >= previous {
            return None;
        }
        total += pending.take().unwrap_or(1) * scale;
        previous = scale;
    }
    let value = total + pending.unwrap_or(0);
    (value > 0).then_some(value)
}

/// Recover a technical spelling only when the same lane previously
/// produced it twice and the current turn discusses network routing.
#[derive(Default)]
pub(crate) struct TechnicalDrafts {
    cloudflare: u8,
    dilemma_prefix: bool,
    dr_candidate: bool,
    eu_prefix: Option<(String, u8)>,
    qa_prefix: Option<String>,
}

impl TechnicalDrafts {
    pub(crate) fn observe(&mut self, text: &mut String) {
        // EU and 이후 sound similar. Demand two earlier recognitions
        // at the same position and a subject, not a temporal expression.
        if let Some((prefix, _)) = text.split_once(" EU에서")
            && prefix.ends_with(['는', '은', '가', '이'])
        {
            match &mut self.eu_prefix {
                Some((prev, n)) if prev == prefix => *n = n.saturating_add(1),
                _ => self.eu_prefix = Some((prefix.to_owned(), 1)),
            }
        } else if let Some((prefix, rest)) = text.split_once(" 이후에서 ")
            && let Some((prev, n)) = &self.eu_prefix
            && *n >= 2
            && prev == prefix
        {
            *text = format!("{prefix} EU에서 {rest}");
        }
        if text.contains(" DR 데이터") || text.ends_with(" DRD.") {
            self.dr_candidate = true;
        }
        if self.dr_candidate && text.contains("클라우드") && text.contains("디아") {
            static DR: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"\b디아르? (데이터 ?센터)").unwrap());
            if let Cow::Owned(corrected) = DR.replace_all(text, "DR $1") {
                *text = corrected;
            }
        }
        if text.contains("피아를 열")
            && text.contains("커밋")
            && text.contains("파일")
            && text.contains("리뷰")
        {
            static PULL_REQUEST: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"\b피아를 열").unwrap());
            if let Cow::Owned(corrected) = PULL_REQUEST.replace_all(text, "PR을 열") {
                *text = corrected;
            }
        }
        if text.contains("진퇴양") {
            self.dilemma_prefix = true;
        } else if self.dilemma_prefix && text.contains("진태양난에 빠") {
            *text = text.replace("진태양난에 빠", "진퇴양난에 빠");
        }
        // An incomplete QA hypothesis alone is insufficient. Require the
        // same prefix, development lifecycle and an observed defect.
        if let Some(prefix) = text.trim_end_matches('.').strip_suffix(" QA") {
            self.qa_prefix = Some(prefix.to_owned());
        } else if let Some((prefix, suffix)) = text.split_once(" Q&A를 ")
            && self.qa_prefix.as_deref() == Some(prefix)
            && ["개발을 마무리", "개발을 완료", "배포 전", "출시 전"]
                .iter()
                .any(|cue| prefix.contains(cue))
            && ["버그", "오류가 발생", "렉이 발생", "뜨거워지", "발열"]
                .iter()
                .any(|cue| suffix.contains(cue))
            && !["질문", "답변", "발표", "세션", "강연", "행사", "질의"]
                .iter()
                .any(|cue| text.contains(cue))
        {
            *text = format!("{prefix} QA를 {suffix}");
        }
        if text.contains("클라우드 플레어") {
            self.cloudflare = self.cloudflare.saturating_add(1);
        }
        if self.cloudflare >= 2
            && text.contains("클라우드 플라워")
            && ["트래픽", "라우팅", "CDN", "DNS"]
                .iter()
                .any(|word| text.contains(word))
        {
            *text = text.replace("클라우드 플라워", "클라우드 플레어");
        }
        // 렉이 is normally pronounced 레기. Require both a UI noun
        // and an explicit event predicate, never a bare phonetic match.
        if text.contains("레기 발") {
            static LAG: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"\b(화면|게임|영상|앱)(에서|에|에는|에서도) 레기 발생").unwrap()
            });
            if let Cow::Owned(corrected) = LAG.replace_all(text, "${1}${2} 렉이 발생") {
                *text = corrected;
            }
        }
    }
}

static SPEC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b([일이삼사오육칠팔구십백천]+|[0-9]+) *",
        r"(코어|기가바이트|기가|GB)(?:\b|[의가를는로에와짜씩인]|입니다|이고)"
    ))
    .unwrap()
});

pub(in crate::translation) fn whole_start(source: &str, start: usize) -> bool {
    // A fragment of a decimal, grouped value, or spaced compound is unsafe.
    let prefix = &source[..start];
    let prev = prefix.split_whitespace().next_back().unwrap_or("");
    if prefix.ends_with(['.', ','])
        && prefix
            .chars()
            .rev()
            .nth(1)
            .is_some_and(|c| c.is_ascii_digit())
    {
        return false;
    }
    if !prev.is_empty()
        && prev
            .chars()
            .all(|c| "영공일이삼사오육칠팔구십백천만억조점0123456789.,".contains(c))
    {
        return false;
    }
    true
}

fn whole_count(source: &str, m: &Captures<'_>) -> Option<u32> {
    if !whole_start(source, m.get(0)?.start()) {
        return None;
    }
    count(&m[1])
}

fn spec(source: &str, m: &Captures<'_>) -> Option<(u32, &'static str)> {
    // 이 코어 can mean "this core". Leave that choice to the translator.
    if &m[1] == "이" && &m[2] == "코어" {
        return None;
    }
    let n = whole_count(source, m)?;
    let unit = match &m[2] {
        "코어" => "코어",
        "기가" => {
            let prefix = &source[..m.get(0)?.start()];
            let prev = prefix.split_whitespace().next_back().unwrap_or("");
            let after = &source[m.get(2)?.end()..];
            if !["메모리", "램", "디스크", "저장", "용량", "SSD", "RAM"]
                .iter()
                .any(|u| after.trim_start().starts_with(u) || prev.eq_ignore_ascii_case(u))
            {
                return None;
            }
            "GB"
        }
        _ => "GB",
    };
    Some((n, unit))
}

fn has_specs(s: &str) -> bool {
    s.contains("코어") || s.contains("기가") || s.contains("GB")
}

pub(super) fn hardware(source: &str) -> Cow<'_, str> {
    if has_specs(source) {
        SPEC.replace_all(source, |m: &Captures<'_>| {
            let Some((n, unit)) = spec(source, m) else {
                return m[0].to_owned();
            };
            let tail = &source[m.get(2).unwrap().end()..m.get(0).unwrap().end()];
            format!("{n}{unit}{tail}")
        })
    } else {
        Cow::Borrowed(source)
    }
}

pub(in crate::translation) fn prepare(source: &str) -> Cow<'_, str> {
    let mut result = hardware(source);
    // Normalize an entire spoken decade, never a clipped date or duration.
    if source.contains("년대") {
        static DECADE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\b([일이삼사오육칠팔구]?천[일이삼사오육칠팔구백십]*) ?년대").unwrap()
        });
        if let Cow::Owned(updated) =
            DECADE.replace_all(&result, |m: &Captures<'_>| match whole_count(&result, m) {
                Some(n) if n.is_multiple_of(10) => format!("{n}년대"),
                _ => m[0].to_owned(),
            })
        {
            result = Cow::Owned(updated);
        }
    }
    // A scale and a separate counter distinguish counts from phrases like
    // 이 개 (this dog), 개월 (months) and 개별 (individual).
    if source.contains(" 개") {
        static ITEMS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\b([일이삼사오육칠팔구십백천]+) 개(\b|의|가|를|씩|는|입니다)").unwrap()
        });
        if let Cow::Owned(updated) = ITEMS.replace_all(&result, |m: &Captures<'_>| {
            if m[1].contains(['십', '백', '천'])
                && let Some(n) = whole_count(&result, m)
            {
                return format!("{n}개{}", &m[2]);
            }
            m[0].to_owned()
        }) {
            result = Cow::Owned(updated);
        }
    }
    // Make the number of occasions explicit without inferring an item count.
    if source.contains("번 ") {
        static PURCHASES: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\b(두|세|네|다섯|여섯|일곱|여덟|아홉|열) 번 (샀|구매했|구입했)").unwrap()
        });
        if let Cow::Owned(updated) = PURCHASES.replace_all(&result, |m: &Captures<'_>| {
            let digits = [
                "두", "세", "네", "다섯", "여섯", "일곱", "여덟", "아홉", "열",
            ];
            // A separate tens prefix or a range changes the quantity.
            let before = result[..m.get(0).unwrap().start()].trim_end();
            let prior = before.split_whitespace().next_back().unwrap_or("");
            if digits.contains(&prior)
                || [
                    "한", "스무", "스물", "서른", "마흔", "쉰", "예순", "일흔", "여든", "아흔",
                    "백", "천", "만", "또는", "내지",
                ]
                .contains(&prior)
                || before.ends_with(['~', '–', '-', '/', ',', '∼'])
                || prior.chars().last().is_some_and(|c| c.is_ascii_digit())
            {
                return m[0].to_owned();
            }
            let n = digits.iter().position(|&word| word == &m[1]).unwrap() + 2;
            format!("on {n} separate occasions {}", &m[2])
        }) {
            result = Cow::Owned(updated);
        }
    }
    // Require domain evidence for homophones. Do not infer QA from Q&A,
    // Lambda from a person's name, or reverse a comparison on text alone.
    let has = |terms: &[&str]| terms.iter().any(|t| source.contains(t));
    let mut replace = |word: &str, term: &str| {
        if !result.contains(word) {
            return;
        }
        // Do not rewrite the suffix of a compound (e.g. 기하메트릭).
        let mut updated = String::new();
        let mut cursor = 0;
        for (i, _) in result.match_indices(word) {
            if result[..i].ends_with(char::is_alphanumeric) {
                continue;
            }
            updated.push_str(&result[cursor..i]);
            updated.push_str(term);
            cursor = i + word.len();
        }
        if cursor != 0 {
            updated.push_str(&result[cursor..]);
            result = Cow::Owned(updated);
        }
    };
    if source.contains("독자 AI")
        && has(&[
            "국산",
            "자체 기술",
            "모델 개발",
            "모델을 개발",
            "기술 주권",
            "파운데이션 모델",
        ])
        && !has(&["신문", "기사", "구독", "출판", "도서", "잡지"])
    {
        replace("독자 AI 모델", "독자적인 AI 모델");
        replace("독자 AI 파운데이션 모델", "독자적인 AI 파운데이션 모델");
    }
    if source.contains("손가락만 빨고 있")
        && has(&[
            "시스템 장애",
            "서버 장애",
            "서비스 장애",
            "진퇴양난",
            "복구할 수 없",
        ])
        && !has(&["아이", "아기", "아동", "유아", "엄지", "습관"])
    {
        replace("손가락만 빨고 있", "무력하게 지켜만 보고 있");
    }
    if source.contains("사전적 정의") && !has(&["정의역", "정의감"]) {
        replace("사전적 정의", "dictionary definition");
    }
    if has(&["상태 검사", "점검 시간", "운영 환경"])
        && !crate::models::quoted(source)
        && !has(&[
            "환자",
            "검진",
            "진료",
            "의사",
            "직원",
            "공장",
            "항공기",
            "차량",
        ])
    {
        static SERVICE: LazyLock<Regex> = LazyLock::new(|| {
            let host = r"(?:서버|클러스터|게이트웨이|프록시|로드 밸런서|데이터베이스|컨테이너|API|TCP|쿠버네티스|마이크로서비스|메시지 브로커)";
            Regex::new(&format!(
                r"{host}[의는은에가이를을]? (?:(?:정기|오늘|[0-9]+분마다) )?$|^(?:의 |에서(?:만)? |에 | 동안 | 전에 | 말고도 |를 통과하는 )(?:[가-힣A-Za-z]+ )?{host}"
            )).unwrap()
        });
        let linked = |phrase: &str| {
            source.split_once(phrase).is_some_and(|(before, after)| {
                !after.contains(phrase)
                    && (SERVICE.is_match(before)
                        || (matches!(before, "" | "이 " | "그 ") && SERVICE.is_match(after)))
            })
        };
        if linked("상태 검사") && !source.contains("상태 검사기") {
            replace("상태 검사", "health check");
        }
        if linked("점검 시간") && !source.contains("점검 시간표") {
            replace("점검 시간", "maintenance window");
        }
        static DEPLOY: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"운영 환경(?:에|으로|에서) (?:바로 |직접 )?(?:배포|롤백)").unwrap()
        });
        if (linked("운영 환경") || DEPLOY.is_match(source))
            && !has(&["개발 서버", "테스트 서버", "운영 체제"])
            && source.matches("운영 환경").count() == 1
        {
            replace("운영 환경", "production environment");
        }
    }
    if has(&["인프라", "트래픽", "트랙픽", "서버", "클러스터", "이중화"]) {
        replace("액티브 액티브", "Active-Active");
        replace("액티브-액티브", "Active-Active");
        replace("클라우드 플레어", "Cloudflare");
        replace("클라우드 프론트", "CloudFront");
        // A compressed pronunciation alone is weak evidence for a product.
        if has(&["라우팅", "트래픽", "트랙픽", "이중화"])
            && has(&["운영", "구성", "전환", "분산"])
            && !crate::models::quoted(source)
        {
            replace("트랙픽", "트래픽");
            replace("액티백티브", "Active-Active");
            replace("클라우드 플레오", "Cloudflare");
        }
    }
    if has(&["인프라", "네트워크", "쿠버네티스"]) {
        replace("서비스 매시", "service mesh");
        replace("서비스 메시 ", "service mesh ");
        if has(&["네트워크", "쿠버네티스"]) && !crate::models::quoted(source) {
            replace("서비스맷으로", "service mesh로");
        }
    }
    if has(&["모니터링", "오류", "트레이싱", "네트워크", "지표"])
        && !has(&[
            "행렬",
            "매트릭스",
            "메트릭스",
            "수학",
            "바이오메트릭",
            "파라메트릭",
        ])
    {
        replace("메트릭", "metrics");
        replace("매트릭", "metrics");
        if has(&["상관관계", "모니터링", "트레이싱"]) && !crate::models::quoted(source)
        {
            replace("매트리과", "metrics와");
            replace("메트리과", "metrics와");
        }
    }
    if has(&["빌드", "CPU", "서버", "스레드", "프로세서"]) {
        replace("아이들 상태", "idle 상태");
    }
    if has(&[
        "장애 대응 훈련",
        "장애 대응 모의훈련",
        "장애를 공지",
        "장애를 복구",
        "장애의 여파",
        "장애의 여판은",
        "서버 장애",
        "서비스 장애",
    ]) && !has(&[
        "장애인",
        "장애 학생",
        "발달",
        "신체",
        "정신",
        "청각",
        "시각",
        "지적 장애",
        "언어 장애",
        "수면 장애",
        "인지 장애",
    ]) {
        replace("장애 대응 훈련", "incident response training");
        replace("장애 대응 모의훈련", "incident response drill");
        replace("장애의 여파", "outage의 여파");
        if has(&["대응", "복구", "의사결정", "의사 결정", "운영"])
            && has(&["커지", "커질", "커집", "작아", "줄어"])
            && !crate::models::quoted(source)
        {
            replace("장애의 여판은", "outage의 여파는");
        }
        replace("장애를 공지", "outage를 공지");
        replace("장애를 복구", "outage를 복구");
        replace("서버 장애", "서버 outage");
        replace("서비스 장애", "서비스 outage");
    }
    result
}

pub(super) fn mismatch(source: &str, output: &str) -> bool {
    if !has_specs(source) {
        return false;
    }
    static EN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b([0-9]+(?:[,.][0-9]+)*)[ -]*(cores?|gb|gigabytes?)\b").unwrap()
    });
    let mut actual: Vec<_> = EN
        .captures_iter(output)
        .filter_map(|m| {
            let n = m[1].replace(',', "").parse::<u32>().ok()?;
            Some((
                n,
                if m[2].starts_with(['c', 'C']) {
                    "코어"
                } else {
                    "GB"
                },
            ))
        })
        .collect();
    for expected in SPEC.captures_iter(source).filter_map(|m| spec(source, &m)) {
        if let Some(i) = actual.iter().position(|pair| *pair == expected) {
            actual.swap_remove(i);
        } else if actual.iter().any(|(_, u)| *u == expected.1)
            || output.to_ascii_lowercase().contains("threads")
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meeting_counts_require_a_whole_number_and_an_item_counter() {
        assert_eq!(
            prepare("구십구 개 안건과 삼백이십육 개의 권고를 검토했습니다."),
            "99개 안건과 326개의 권고를 검토했습니다."
        );
        for s in [
            "이 개는 귀여워요.",
            "십 개월",
            "삼십 개별 항목",
            "일만 이천 개",
            "일 점 십오 개",
            "십이삼 개",
        ] {
            assert_eq!(prepare(s), s);
        }
    }

    #[test]
    fn decades_require_full_years() {
        assert_eq!(prepare("천구백팔십 년대까지"), "1980년대까지");
        assert_eq!(prepare("이천십년대에"), "2010년대에");
        assert_eq!(prepare("구십 년대 초"), "구십 년대 초");
        assert_eq!(prepare("천구백구십 년간"), "천구백구십 년간");
    }

    #[test]
    fn purchase_frequency_is_distinct_from_quantity_and_order() {
        assert_eq!(
            prepare("책상 세 번 샀고"),
            "책상 on 3 separate occasions 샀고"
        );
        assert_eq!(
            prepare("티켓을 두 번 구매했어요."),
            "티켓을 on 2 separate occasions 구매했어요."
        );
        for s in [
            "세 개 샀어요.",
            "열 두 번 샀어요.",
            "스물 세 번 구매했어요.",
            "두세 번 샀어요.",
            "두~세 번 샀어요.",
            "세 번째 구매했어요.",
            "한두 번 샀어요.",
            "세 번 눌렀어요.",
        ] {
            assert_eq!(prepare(s), s);
        }
    }

    #[test]
    fn meeting_phrases_preserve_literal_readings_outside_their_context() {
        assert_eq!(
            prepare("국산 칩과 독자 AI 파운데이션 모델을 연계합니다."),
            "국산 칩과 독자적인 AI 파운데이션 모델을 연계합니다."
        );
        assert_eq!(
            prepare("서버 장애로 손가락만 빨고 있었어요."),
            "서버 outage로 무력하게 지켜만 보고 있었어요."
        );
        assert_eq!(
            prepare("용어의 사전적 정의부터"),
            "용어의 dictionary definition부터"
        );
        for s in [
            "신문 독자 AI 모델을 개발합니다.",
            "독자 AI 설문을 진행합니다.",
            "국산 구독자 AI 모델입니다.",
            "아기가 손가락만 빨고 있어요.",
            "시스템 장애가 나자 아이는 손가락만 빨고 있었어요.",
            "함수의 사전적 정의역입니다.",
            "The reader's AI model.",
        ] {
            assert_eq!(prepare(s), s);
        }
    }

    #[test]
    fn draft_recovery_needs_prior_evidence_and_context() {
        let mut drafts = TechnicalDrafts::default();
        let mut name = "클라우드 플라워 트래픽".to_owned();
        drafts.observe(&mut name);
        assert_eq!(name, "클라우드 플라워 트래픽");
        for _ in 0..2 {
            drafts.observe(&mut "클라우드 플레어".to_owned());
        }
        drafts.observe(&mut name);
        assert_eq!(name, "클라우드 플레어 트래픽");
        let mut other = "클라우드 플라워에 쓰레기 발생".to_owned();
        drafts.observe(&mut other);
        assert_eq!(other, "클라우드 플라워에 쓰레기 발생");
        let mut lag = "게임에서 레기 발생해요".to_owned();
        drafts.observe(&mut lag);
        assert_eq!(lag, "게임에서 렉이 발생해요");
    }

    #[test]
    fn europe_needs_matching_subject_and_repeated_evidence() {
        let mut d = TechnicalDrafts::default();
        let mut observe = |s: &str| {
            let mut v = s.to_owned();
            d.observe(&mut v);
            v
        };
        observe("기업은 EU에서 판매");
        assert_eq!(observe("기업은 이후에서 판매"), "기업은 이후에서 판매");
        observe("기업은 EU에서 판매합니다.");
        assert_eq!(observe("기업은 이후에서 판매"), "기업은 EU에서 판매");
        assert_eq!(
            observe("다른 기업은 이후에서 판매"),
            "다른 기업은 이후에서 판매"
        );
        for _ in 0..2 {
            observe("올해 EU에서 적용");
        }
        assert_eq!(observe("올해 이후에서 적용"), "올해 이후에서 적용");
    }

    #[test]
    fn draft_repairs_require_independent_context() {
        let mut d = TechnicalDrafts::default();
        let mut observe = |value: &str| {
            let mut s = value.to_string();
            d.observe(&mut s);
            s
        };
        let question = "출시 전 Q&A를 하며 버그 질문을 받았습니다.";
        assert_eq!(
            observe("출시 전 Q&A를 하다 버그 발견"),
            "출시 전 Q&A를 하다 버그 발견"
        );
        observe("출시 전 QA");
        assert_eq!(observe(question), question);
        assert_eq!(
            observe("출시 전 Q&A를 하다 버그 발견"),
            "출시 전 QA를 하다 버그 발견"
        );
        assert_eq!(observe("진태양난에 빠진다"), "진태양난에 빠진다");
        observe("진퇴양");
        assert_eq!(observe("진태양난에 빠진다"), "진퇴양난에 빠진다");
        assert_eq!(
            observe("클라우드 디아 데이터 센터"),
            "클라우드 디아 데이터 센터"
        );
        observe("서비스 DR 데이터");
        assert_eq!(
            observe("클라우드 디아르 데이터센터"),
            "클라우드 DR 데이터센터"
        );
        assert_eq!(observe("디아 데이터 센터"), "디아 데이터 센터");
        assert_eq!(
            observe("피아를 열고 커밋 파일 리뷰"),
            "PR을 열고 커밋 파일 리뷰"
        );
        assert_eq!(observe("피아를 열고 파일 리뷰"), "피아를 열고 파일 리뷰");
        assert_eq!(prepare("청각 장애 대응 훈련"), "청각 장애 대응 훈련");
        assert_eq!(
            prepare("서버 장애 대응 훈련"),
            "서버 incident response training"
        );
    }

    #[test]
    fn hardware_counts_preserve_particles_and_avoid_fragments() {
        assert_eq!(
            prepare("십이 코어의 백이십팔기가 메모리"),
            "12코어의 128GB 메모리"
        );
        assert_eq!(
            prepare("서버는 삼십이 코어에 이백오십육기가바이트입니다."),
            "서버는 32코어에 256GB입니다."
        );
        for s in [
            "십이삼 코어",
            "일 점 오 기가바이트",
            "기가 막혀요",
            "일 기가 인터넷",
            "0.5 GB",
            "1,024 GB",
            "일만 이천 코어",
            "코어 운동",
            "이 코어를 사용합니다.",
            "이코어는 효율 코어입니다.",
        ] {
            assert_eq!(prepare(s), s);
        }
        assert!(!mismatch("1024 GB 메모리", "1,024 GB of memory"));
        assert!(mismatch(
            "십이 코어의 백이십팔기가 메모리",
            "22 cores and 88 threads"
        ));
        assert!(!mismatch(
            "십이 코어의 백이십팔기가 메모리",
            "128 GB and 12 cores"
        ));
    }
    #[test]
    fn ambiguous_technical_words_need_context() {
        for s in [
            "아이들 상태가 좋아요.",
            "매트릭스 오류",
            "네트워크 메트릭스 오류",
            "네트워크 기하메트릭 오류",
            "수면 장애의 여파",
            "장애인 서비스",
            "AWS에서 남자가 Q&A에 답합니다.",
            "네트워크 서비스 메시지",
        ] {
            assert_eq!(prepare(s), s);
        }
        assert_eq!(prepare("빌드 서버의 아이들 상태"), "빌드 서버의 idle 상태");
        assert_eq!(
            prepare("인프라 서비스 매시의 메트릭과 오류"),
            "인프라 service mesh의 metrics과 오류"
        );
    }
}
