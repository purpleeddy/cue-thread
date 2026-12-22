//! Fix an ambiguous service term in place. Rephrasing the input can change
//! other words, including the name of the service that failed.
use regex::Regex;
use std::sync::LazyLock;

const HOST: &str = concat!(
    r"(?:servers?|API|TCP|HTTP|kubernetes|clusters?|containers?|databases?|",
    r"proxies|proxy|load balancers?|gateways?|microservices?|message brokers?|",
    r"services?|metrics collectors?|monitoring agents?|recommendation engines?|image processors?)"
);

pub(super) fn korean(source: &str, text: &str) -> Option<String> {
    static PROBE: LazyLock<Regex> = LazyLock::new(|| {
        let action = r"(?:(?:should |must )?(?:run|runs|ran|pass|passed|fail|failed) (?:its |the |a |this )?)?";
        Regex::new(&format!(
            r"(?i)\b(?:{HOST} {action}health checks?|health checks? (?:for|on|of) (?:the )?(?:[a-z]+ )?{HOST})\b"
        )).unwrap()
    });
    static PERSON: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:my|your|his|her|their|doctor|nurse|patients?|employees?|staff|medical|clinic|hospital|annual)\b").unwrap()
    });
    static SOFTWARE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r"(?i)\b(?:{HOST}|deploy|deployment|rollback)\b")).unwrap()
    });
    static PRODUCTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:in|to|from) production[.!?,]?$").unwrap());
    static INDUSTRY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:factory|manufacturing|assembly line|plant|movie|film)\b").unwrap()
    });
    let (old, new) = if text.contains("건강 체크") || text.contains("건강 검사") {
        if !PROBE.is_match(source) || PERSON.is_match(source) {
            return None;
        }
        (
            if text.contains("건강 체크") {
                "건강 체크"
            } else {
                "건강 검사"
            },
            "상태 검사",
        )
    } else if text.contains("유지보수 창구") {
        if !source.to_ascii_lowercase().contains("maintenance window") || !SOFTWARE.is_match(source)
        {
            return None;
        }
        ("유지보수 창구", "점검 시간대")
    } else if text.contains("생산 환경") || text.contains("프로덱스에서") {
        if !PRODUCTION.is_match(source.trim())
            || !SOFTWARE.is_match(source)
            || INDUSTRY.is_match(source)
        {
            return None;
        }
        if text.contains("생산 환경") {
            ("생산 환경", "운영 환경")
        } else {
            ("프로덱스에서", "프로덕션에서")
        }
    } else {
        return None;
    };
    if crate::models::quoted(source)
        || crate::models::quoted(text)
        || text.matches(old).count() != 1
    {
        return None;
    }
    Some(text.replacen(old, new, 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_only_the_incorrect_service_term() {
        for (source, text, expected) in [
            (
                "The deployment service failed its health check.",
                "배포 서비스가 건강 체크에 실패했습니다.",
                "배포 서비스가 상태 검사에 실패했습니다.",
            ),
            (
                "Run the health checks on the database.",
                "데이터베이스에서 건강 검사를 실행하세요.",
                "데이터베이스에서 상태 검사를 실행하세요.",
            ),
            (
                "The maintenance window for the public gateway is too long.",
                "공용 게이트웨이의 유지보수 창구가 너무 깁니다.",
                "공용 게이트웨이의 점검 시간대가 너무 깁니다.",
            ),
            (
                "Do not deploy directly to production.",
                "생산 환경에 직접 배포하지 마세요.",
                "운영 환경에 직접 배포하지 마세요.",
            ),
            (
                "Please roll back our deployment in production.",
                "프로덱스에서 배포를 되돌려 주세요.",
                "프로덕션에서 배포를 되돌려 주세요.",
            ),
        ] {
            assert_eq!(korean(source, text).as_deref(), Some(expected));
            assert!(korean(source, expected).is_none());
        }
    }

    #[test]
    fn software_can_store_personal_information() {
        for source in [
            "I booked a health check.",
            "My health check is stored on the server.",
            "The server sent the patient health check form.",
            "Upload the child's health check results to the server.",
            "The server went down. Did you book a health check?",
            "The API field is called “health check”.",
            "Do we have a health checklist for the server?",
            "The hospital service runs a health check.",
        ] {
            assert!(
                korean(source, "건강 검사 결과입니다.").is_none(),
                "{source}"
            );
        }
        assert!(
            korean(
                "The service failed a health check.",
                "건강 검사와 건강 검사"
            )
            .is_none()
        );
        assert!(
            korean(
                "Close the maintenance window on your screen.",
                "유지보수 창구를 닫으세요."
            )
            .is_none()
        );
        assert!(
            korean(
                "We are in production on a movie about a server.",
                "영화 생산 환경입니다."
            )
            .is_none()
        );
        assert!(
            korean(
                "The factory uses servers in production.",
                "공장에서는 생산 환경에 서버를 씁니다."
            )
            .is_none()
        );
    }
}
