//! Hy-MT3 is supervised directly from the translation lane. Only the local
//! model server crosses a process boundary. Model paths never come from a caption.
mod amounts;
mod source;
mod style;
mod technology;
mod transport;

use super::{Cancellation, check_cancellation};
pub(crate) use technology::literal_product;
pub(super) use transport::Server;

// Protect quoted speech and literal spellings. A contraction ("we're")
// or plural possessive ("the customers' models") is not a quotation.
// A leading quote is always sufficient, even before a partial ASR cut.
pub(crate) fn quoted(text: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    text.char_indices().any(|(i, c)| match c {
        '\'' | '’' => {
            let before = &text[..i];
            let after = &text[i + c.len_utf8()..];
            if !before.ends_with(word) {
                return true;
            }
            if after.starts_with(word) {
                return false;
            }
            let possessive = before
                .strip_suffix(['s', 'S'])
                .is_some_and(|prefix| prefix.ends_with(|c: char| c.is_ascii_alphabetic()))
                && after.starts_with(' ')
                && after.trim_start().starts_with(char::is_alphabetic);
            !possessive
        }
        _ => "\"`“”‘«»‹›「」『』＂".contains(c),
    })
}

#[derive(Clone, Default)]
#[cfg_attr(test, derive(serde::Deserialize), serde(default))]
pub(super) struct Request {
    pub text: String,
    pub english_target: bool,
    pub context: Vec<String>,
    pub terminology: Vec<(String, String)>,
    pub review: bool,
    pub script_review: bool,
    pub fidelity: bool,
}

// No arbitrary conversation or persistent history. Each server owns a small
// set of context-free acknowledgments. A retry must always call the model.
#[derive(Default)]
struct Replies(std::collections::VecDeque<(String, String)>);

impl Replies {
    fn accepts(request: &Request) -> bool {
        request.context.is_empty()
            && request.terminology.is_empty()
            && !request.review
            && !request.script_review
            && !request.fidelity
            && if request.english_target {
                // Keep the two cache key sets disjoint. A bare 네 can
                // also be the start of a count, so require a full reply.
                crate::translation::korean_reply(&request.text)
                    || matches!(request.text.strip_suffix(['.', '!']), Some("네" | "예"))
            } else {
                crate::translation::reusable_reply(&request.text)
            }
    }

    fn find(&self, source: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key == source)
            .map(|(_, reply)| reply.as_str())
    }

    fn remember(&mut self, request: &Request, reply: &str) {
        let letter = |c: char| {
            if request.english_target {
                c.is_ascii_alphabetic()
            } else {
                ('가'..='힣').contains(&c)
            }
        };
        if reply.len() > 64
            || !reply.chars().any(letter)
            || reply.chars().any(|c| !letter(c) && !" .,!…".contains(c))
        {
            return;
        }
        if self.0.len() == 16 {
            self.0.pop_front();
        }
        self.0.push_back((request.text.clone(), reply.to_owned()));
    }
}

impl Server {
    pub(super) fn clear_replies(&mut self) {
        self.replies.0.clear();
    }

    pub(super) fn translate(
        &mut self,
        request: &Request,
        cancellation: Option<&Cancellation>,
    ) -> Result<String, String> {
        check_cancellation(cancellation)?;
        let remember = Replies::accepts(request);
        if remember && let Some(reply) = self.replies.find(&request.text) {
            return Ok(reply.to_owned());
        }
        let result = style::translate(request, |prompt, timeout| {
            check_cancellation(cancellation)?;
            self.complete(prompt, timeout, cancellation)
                .map_err(|_| "번역 모델의 응답을 받지 못했습니다.".to_owned())
        });
        check_cancellation(cancellation)?;
        let text = result?;
        if text.is_empty() || text.len() > 16_000 {
            return Err("번역 결과가 비어 있거나 너무 깁니다.".into());
        }
        if remember {
            self.replies.remember(request, &text);
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_context_free_acknowledgments_reuse_an_exact_response() {
        let request = |s: &str| Request {
            text: s.to_owned(),
            ..Default::default()
        };
        for s in ["Okay.", "Uh huh.", "Hmm.", "Thank you!", "Yeah."] {
            assert!(Replies::accepts(&request(s)));
        }
        for r in [
            Request {
                english_target: true,
                ..request("Okay.")
            },
            request("Okay?"),
            request("Yeah, don't."),
            request("Thanks, Jane."),
            request("No."),
            Request {
                context: vec!["Should we go?".into()],
                ..request("Okay.")
            },
            Request {
                terminology: vec![("Okay".into(), "오케이".into())],
                ..request("Okay.")
            },
            Request {
                review: true,
                ..request("Okay.")
            },
            Request {
                script_review: true,
                ..request("Okay.")
            },
            Request {
                fidelity: true,
                ..request("Okay.")
            },
        ] {
            assert!(!Replies::accepts(&r));
        }
        let mut cache = Replies::default();
        for bad in ["Okay.", "네 テレ.", "1. 네.", "", &"네".repeat(24)] {
            cache.remember(&request("Okay."), bad);
            assert!(cache.find("Okay.").is_none());
        }
        cache.remember(&request("Okay."), "네.");
        assert_eq!(cache.find("Okay."), Some("네."));
        assert!(cache.find("okay.").is_none());
        assert!(cache.find("Okay!").is_none());
        for i in 0..16 {
            cache.remember(&request(&format!("Uh{}", ".".repeat(i))), "어.");
        }
        assert_eq!(cache.0.len(), 16);
        assert!(cache.find("Okay.").is_none());
    }

    #[test]
    fn korean_replies_require_a_closed_turn_and_an_english_result() {
        let request = |s: &str| Request {
            text: s.to_owned(),
            english_target: true,
            ..Default::default()
        };
        for s in ["네.", "감사합니다!", "네, 알겠습니다."] {
            assert!(Replies::accepts(&request(s)));
            assert!(!Replies::accepts(&Request {
                english_target: false,
                ..request(s)
            }));
        }
        for s in ["네", "네?", "네 개.", "네, 기다리세요.", "아니요."] {
            assert!(!Replies::accepts(&request(s)));
        }
        assert!(!Replies::accepts(&Request {
            review: true,
            ..request("네.")
        }));
        assert!(!Replies::accepts(&Request {
            context: vec!["질문".into()],
            ..request("네.")
        }));
        let mut cache = Replies::default();
        for bad in ["네.", "Yes. 네.", "Yes 4", "Yes?"] {
            cache.remember(&request("네."), bad);
            assert!(cache.find("네.").is_none());
        }
        cache.remember(&request("네."), "Yes.");
        assert_eq!(cache.find("네."), Some("Yes."));
        assert!(cache.find("네!").is_none());
    }
}
