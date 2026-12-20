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
        !request.english_target
            && request.context.is_empty()
            && request.terminology.is_empty()
            && !request.review
            && !request.script_review
            && !request.fidelity
            && crate::translation::reusable_reply(&request.text)
    }

    fn find(&self, source: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key == source)
            .map(|(_, reply)| reply.as_str())
    }

    fn remember(&mut self, source: &str, reply: &str) {
        let korean = |c| ('가'..='힣').contains(&c);
        if reply.len() > 64
            || !reply.chars().any(korean)
            || reply.chars().any(|c| !korean(c) && !" .,!…".contains(c))
        {
            return;
        }
        if self.0.len() == 16 {
            self.0.pop_front();
        }
        self.0.push_back((source.to_owned(), reply.to_owned()));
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
            self.replies.remember(&request.text, &text);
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
            cache.remember("Okay.", bad);
            assert!(cache.find("Okay.").is_none());
        }
        cache.remember("Okay.", "네.");
        assert_eq!(cache.find("Okay."), Some("네."));
        assert!(cache.find("okay.").is_none());
        assert!(cache.find("Okay!").is_none());
        for i in 0..16 {
            cache.remember(&format!("Uh{}", ".".repeat(i)), "어.");
        }
        assert_eq!(cache.0.len(), 16);
        assert!(cache.find("Okay.").is_none());
    }
}
