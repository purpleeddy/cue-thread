//! Disambiguate a small number of recurring model-service terms on the
//! translation copy only. The ASR text and user glossary remain authoritative.
use regex::Regex;
use std::sync::LazyLock;

type Terms = Vec<(&'static str, &'static str)>;

static ROUTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bopen router\b").unwrap());
static SERVICE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:LLMs?|GPT[- ]?\d|ChatGPT|Anthropic|OpenAI|Claude|AI models?|",
        r"(?:language|frontier|inference|other) models?|host (?:the |their )?models?|",
        r"(?:per (?:million |thousand )?|input |output |how many )tokens?|",
        r"model providers?|OpenRouter|open router (?:account|API))\b"
    ))
    .unwrap()
});
static EQUIPMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:wi[ -]?fi|router(?:'s|’s|s)? (?:settings?|admin|models?|addresses?|configuration|",
        r"ports?|firmware|login|logs?|pages?|menus?|panels?|console|interfaces?|cases?|boxes?|doors?)|",
        r"ethernet|networks?|gateway|IP addresses?|modem|packets?|firewalls?|NAT|LAN|WAN|passwords?|wireless|",
        r"antennas?|firmware|",
        r"(?:please|try to|how to|can you|could you|should I|must|then) open router)\b|",
        r"공유기|와이파이|(?:router|라우터)(?:의|에서)?\s*(?:설정|포트|관리|안테나|펌웨어|전원)"
    )).unwrap()
});
// These phrases alone provide no evidence of inference or hosting. Avoid
// importing a provider from an earlier turn, but allow explicit AI cues.
static GENERIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:router access|(?:authentication|access|session) tokens?)\b").unwrap()
});
// "An open router" names hardware even if a provider is mentioned in
// the same sentence. In "an OpenRouter account", the article belongs
// to the following noun instead.
static INDEFINITE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\ban open router\b").unwrap());
static PRODUCT_NOUN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^ (?:account|API|subscription|access token)\b").unwrap());
static API_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bAPI keys?\b").unwrap());
// Pricing a quantity of tokens is a billing context. Counting tokens on
// its own is weak evidence, especially in a discussion of authentication.
static PRICE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:how much|costs?|price|paid|pay|buy|purchase|charges?)\b").unwrap()
});
static TOKEN_COUNT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:[0-9]+|thousand|million|billion) tokens\b").unwrap());
static COMPANY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:(?:company|organization|frameworks?) (?:(?:called|named) )?open router|",
        r"open router(?:,? (?:is|as))? (?:[a-z]+ ){0,3}(?:company|organization))\b"
    ))
    .unwrap()
});
static BEDROCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(AWS|Amazon) bedrock\b").unwrap());
// A bare "bedrock" normally means rock or a foundation. Only preserve the
// short product name when it explicitly hosts models, without adding AWS.
static BEDROCK_HOST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\bbedrock (?:also )?(?:hosts|runs|serves|supports) ",
        r"(?:(?:the|their|these|those|our|your|other|many) )?",
        r"(?:(?:AI|foundation|language) )?(?:models?|LLMs?)\b"
    ))
    .unwrap()
});
static FRONTIER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bfrontier models?\b").unwrap());
static LITERAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:stochastic|production|efficiency|econometric|estimation|geograph\w*|",
        r"pioneers?|western|settlers?|historic\w*|borders?|toy|miniature|scale|nissan|pickup|trucks?)\b"
    ))
    .unwrap()
});

fn service_context<'a>(source: &'a str, context: impl DoubleEndedIterator<Item = &'a str>) -> bool {
    // A recent hardware question supersedes earlier provider discussion.
    for turn in std::iter::once(source).chain(context.rev().take(2)) {
        if EQUIPMENT.is_match(turn)
            || INDEFINITE
                .find_iter(turn)
                .any(|m| !PRODUCT_NOUN.is_match(&turn[m.end()..]))
        {
            return false;
        }
        if SERVICE.is_match(turn) || COMPANY.is_match(turn) {
            return true;
        }
        if GENERIC.is_match(turn) {
            return false;
        }
        if API_KEY.is_match(turn) || (PRICE.is_match(turn) && TOKEN_COUNT.is_match(turn)) {
            return true;
        }
    }
    false
}

const BEDROCK_NAMES: [&str; 2] = ["AWS Bedrock", "Amazon Bedrock"];

// A complete model-service name can legitimately remain in Latin script.
// Never accept a substring or a different provider's spelling.
pub(crate) fn literal_product(source: &str, translated: &str, context: &[String]) -> bool {
    (BEDROCK_NAMES.contains(&translated) && source.eq_ignore_ascii_case(translated))
        || (translated == "OpenRouter"
            && source.eq_ignore_ascii_case("open router")
            && service_context(source, context.iter().map(String::as_str)))
}

pub(super) fn names(source: &mut String, context: &[&str]) -> Terms {
    let mut terms = Vec::new();
    if super::quoted(source) {
        return terms;
    }
    if ROUTER.is_match(source) && service_context(source, context.iter().copied()) {
        *source = ROUTER
            .replace_all(source.as_str(), "OpenRouter")
            .into_owned();
        terms.push(("OpenRouter", "OpenRouter"));
    }
    if BEDROCK.is_match(source) {
        *source = BEDROCK
            .replace_all(source.as_str(), |m: &regex::Captures<'_>| {
                if m[1].eq_ignore_ascii_case("AWS") {
                    "AWS Bedrock"
                } else {
                    "Amazon Bedrock"
                }
            })
            .into_owned();
        for name in BEDROCK_NAMES {
            if source.contains(name) {
                terms.push((name, name));
            }
        }
    } else if BEDROCK_HOST.is_match(source) {
        terms.push(("Bedrock", "Bedrock"));
    }
    if let Some(name) = FRONTIER.find(source)
        && !LITERAL.is_match(source)
    {
        let key = if name.as_str().ends_with(['s', 'S']) {
            "frontier models"
        } else {
            "frontier model"
        };
        terms.push((key, "프론티어 모델"));
    }
    terms
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn correct_service_names_survive_recognizer_spacing_and_case() {
        for (s, context, key) in [
            (
                "We can run a language model on open router.",
                &[][..],
                "OpenRouter",
            ),
            ("Does Open Router host the models?", &[], "OpenRouter"),
            (
                "We could use open router.",
                &["Let's compare API keys and tokens."],
                "OpenRouter",
            ),
            ("Frameworks called Open Router.", &[], "OpenRouter"),
            ("Open Router is a software company.", &[], "OpenRouter"),
            ("It's Open Router for LLMs.", &[], "OpenRouter"),
            ("We’re using open router with OpenAI.", &[], "OpenRouter"),
            ("They have an AWS bedrock endpoint.", &[], "AWS Bedrock"),
            ("Does Amazon BEDROCK support it?", &[], "Amazon Bedrock"),
            ("Bedrock hosts the models.", &[], "Bedrock"),
            ("Bedrock also supports foundation models.", &[], "Bedrock"),
            (
                "The frontier models use more tokens.",
                &[],
                "frontier models",
            ),
        ] {
            let mut text = s.to_owned();
            assert_eq!(names(&mut text, context)[0].0, key);
            assert!(text.contains(key));
        }
    }

    #[test]
    fn physical_routers_and_authentication_tokens_do_not_name_a_provider() {
        for (input, history) in [
            (
                "An open router can expose a million authentication tokens.",
                &[][..],
            ),
            (
                "An open router can cost more and leak a million tokens.",
                &[],
            ),
            ("We counted a thousand tokens crossing an open router.", &[]),
            ("An open router can expose authentication tokens.", &[][..]),
            ("An open router can expose API keys.", &[]),
            ("An open router can leak your OpenAI API key.", &[]),
            ("An open router exposed our key for Claude.", &[]),
            (
                "An open router can leak access tokens.",
                &["We use OpenAI."],
            ),
            (
                "Our office has an open router with a broken antenna.",
                &["The API key expired."],
            ),
            (
                "우리 사무실의 open router 설정을 변경하세요.",
                &["Compare the API keys."],
            ),
            (
                "Open router의 펌웨어를 업데이트하세요.",
                &["Let's compare LLMs."],
            ),
            ("An open router.", &["Compare the API keys."]),
            (
                "The open router is leaking session tokens.",
                &["We use OpenAI."],
            ),
        ] {
            let mut source = input.to_owned();
            assert!(names(&mut source, history).is_empty(), "{input}");
            assert_eq!(source, input);
        }
    }

    #[test]
    fn router_names_and_whole_product_replies_follow_the_latest_topic() {
        for (history, product) in [
            (
                ["Let's compare API keys.", "Now check the office Wi-Fi."],
                false,
            ),
            (
                ["Let's check our LLMs.", "라우터 펌웨어를 업데이트하세요."],
                false,
            ),
            (
                ["Our AI models are slow.", "사무실 공유기가 고장 났어요."],
                false,
            ),
            (
                ["Let's compare API keys.", "Can we use an open router?"],
                false,
            ),
            (
                ["OpenAI uses tokens.", "Does the router have an antenna?"],
                false,
            ),
            (
                [
                    "Our Wi-Fi is back.",
                    "Which provider hosts the language models?",
                ],
                true,
            ),
            (["Which LLMs do we use?", "I'm checking."], true),
        ] {
            let mut source = "open router".to_owned();
            assert_eq!(
                !names(&mut source, &history).is_empty(),
                product,
                "{history:?}"
            );
            assert_eq!(source, if product { "OpenRouter" } else { "open router" });
            assert_eq!(
                literal_product("open router", "OpenRouter", &history.map(String::from)),
                product
            );
        }
        for input in [
            "We have an Open Router account for Claude.",
            "We need an open router API key.",
            "Open Router charges per million tokens.",
            "How much is a million tokens on open router?",
            "We paid open router for 3 million tokens.",
            "Can we buy 50,000 tokens on Open Router?",
            "How many output tokens are allowed on Open Router?",
            "We send authentication tokens to open router to run Claude.",
            "Use your Open Router access token for Claude.",
            "We run our LLMs via open router.",
        ] {
            let mut text = input.to_owned();
            assert_eq!(
                names(&mut text, &["Check the modem."]),
                [("OpenRouter", "OpenRouter")]
            );
            assert!(text.contains("OpenRouter"));
        }
    }

    #[test]
    fn plural_possessives_allow_terms_while_quotations_stay_literal() {
        for source in [
            "Compare our competitors' pricing for frontier models.",
            "We test our partners’ frontier models.",
            "We'll compare the customers' frontier models.",
        ] {
            let mut copy = source.to_owned();
            assert_eq!(
                names(&mut copy, &[]),
                [("frontier models", "프론티어 모델")]
            );
            assert_eq!(copy, source);
        }
        for source in [
            "He wrote 'frontier models' twice.",
            "The sellers’ guide says ‘frontier models’ here.",
            "We called them 'frontier models",
            "They wrote ‘frontier models",
            "They wrote \"frontier models\".",
        ] {
            let mut copy = source.to_owned();
            assert!(names(&mut copy, &[]).is_empty(), "{source}");
            assert_eq!(copy, source);
        }
    }

    #[test]
    fn equipment_unknown_acronyms_quotes_and_non_ai_domains_stay_literal() {
        for source in [
            "Open router settings on the network.",
            "An open router port is unsafe.",
            "Can you open router admin?",
            "Please open router logs.",
            "Open router's console.",
            "Try to open router diagnostics.",
            "The stochastic frontier model estimates efficiency.",
            "The Nissan Frontier model comes in two colors.",
            "We built a scale frontier model for the museum.",
            "The cloud costs more than ChatGPT.",
            "The sky is cloudy.",
            "She said “open router” in her reply.",
            "The LLM printed 'open router'.",
            "The LLM printed `open router`.",
            "Try to open routers.",
            "The bedrock of our business is trust.",
            "The bedrock hosts deposits of iron.",
            "Our models predict the depth of the bedrock.",
            "We use a different frontier modeling system.",
        ] {
            let mut text = source.to_owned();
            assert!(
                names(&mut text, &["Compare the API keys."]).is_empty(),
                "{source}"
            );
            assert_eq!(text, source);
        }
        for source in ["An open router.", "Our service requires an open router."] {
            assert!(names(&mut source.to_owned(), &[]).is_empty());
        }
    }
}
