//! Short phrase hints for meeting controls. These go in the local model's
//! terminology block, never in the transcript or the voice recognizer.
use super::{LazyLock, Pattern, Regex, quoted};

pub(super) fn terms<'a>(text: &'a str, out: &mut Vec<(&'a str, &'static str)>) {
    if quoted(text) {
        return;
    }
    if super::conversation::absence_notice().is_match(text) {
        out.push(("apologies", "불참 의사"));
    }
    if let Some(hint) = permission(text) {
        out.push(hint);
    }
    // Work schedules use "close" without an object for closing duties.
    // With an object it may refer to a deal, a door, or a window.
    if rx!(i, r"\b(?:work|take|cover) (?:the|my|your) (?:first|opening|morning|early|day) shift\b")
        .is_match(text)
        && rx!(i, r"\bif (?:you|he|she|they|I|we) can close(?: tonight| today| tomorrow| on [a-z]+day)?[.?!]?\z")
            .is_match(text)
    {
        out.extend([("close", "마감을 맡다"), ("shift", "근무")]);
    }
    if let Some(room) = rx!(i, r"\bbreakout rooms?\b").0.find(text)
        && !rx!(i, r"\b(?:escape|puzzle|game|prison|jail|clues?)\b").is_match(text)
    {
        out.push((room.as_str(), "소회의실"));
    }
    // A sender retracting a sent item. "Do you recall the email?" asks
    // about memory, as can an unqualified "Can you recall it?".
    if rx!(
        i,
        concat!(
            r"^only the (?:sender can recall the (?:email|message|form)|",
            r"person who sent the (?:email|message|form) can recall it)[.!]?\z",
            r"|\bhow (?:do I|can I|to) recall (?:a message|an email)[.!?]?\z",
            r"|\bcan (?:I|we) recall the (?:email|message) (?:I|we) sent by mistake[.!?]?\z"
        )
    )
    .is_match(text)
    {
        out.push(("recall", "회수"));
    }
    if let Some(term) = rx!(i, r"\bred team(?:ing)?\b").0.find(text)
        && rx!(
            i,
            concat!(
                r"\b(?:AI|LLMs?|vulnerabilit(?:y|ies)|cybersecurity|security|",
                r"test(?:s|ing)? (?:the|our) model|red teaming)\b"
            )
        )
        .is_match(text)
        && !rx!(
            i,
            r"\b(?:sports?|match|scores?|tournament|games?|jersey|wins?|goals?|teaming up)\b"
        )
        .is_match(text)
    {
        let phrase = term.as_str();
        let target = if phrase.eq_ignore_ascii_case("red teaming") {
            "레드팀 테스트"
        } else {
            "레드팀"
        };
        out.push((phrase, target));
    }
}

// Keep the Korean restrictive particle attached to the actor. Changing
// "only the admin can see X" to "the admin can see only X" changes access
// rights. Leave ambiguous job titles, other modals and quoted UI labels alone.
fn permission(text: &str) -> Option<(&str, &'static str)> {
    let m = rx!(i, r"(?:^|, but )(only the (team lead|[a-z]+)) can [a-z]+\b")
        .0
        .captures(text)?;
    let target = match m[2].to_ascii_lowercase().as_str() {
        "admin" | "administrator" | "manager" => "관리자만",
        "organizer" => "주최자만",
        "coordinator" => "코디네이터만",
        "supervisor" => "감독자만",
        "presenter" => "발표자만",
        "host" => "호스트만",
        "owner" => "소유자만",
        "author" => "작성자만",
        "editor" => "편집자만",
        "reviewer" => "검토자만",
        "team lead" => "팀장만",
        "developer" => "개발자만",
        "user" => "사용자만",
        "customer" => "고객만",
        "instructor" => "강사만",
        "teacher" => "교사만",
        "doctor" => "의사만",
        "nurse" => "간호사만",
        _ => return None,
    };
    Some((m.get(1)?.as_str(), target))
}

#[cfg(test)]
mod tests {
    use super::super::hy_prompt;
    use crate::models::hy::Request;

    fn prompt(source: &str) -> String {
        let (prompt, original) = hy_prompt(&Request {
            text: source.to_owned(),
            ..Default::default()
        })
        .unwrap();
        assert!(original.ends_with(source));
        prompt
    }

    #[test]
    fn restrictive_particle_stays_on_the_actor() {
        for (text, expected) in [
            (
                "Only the administrator can see your email address.",
                "Only the administrator = 관리자만",
            ),
            (
                "We can comment, but only the organizer can edit.",
                "only the organizer = 주최자만",
            ),
            (
                "Only the team lead can assign work.",
                "Only the team lead = 팀장만",
            ),
        ] {
            assert!(prompt(text).contains(expected));
        }
        for text in [
            "The admin can see only the name.",
            "If only the admin can see it, ask them.",
            "Not only the admin can see this.",
            "Only the admin can’t see it.",
            "Only the admin can",
            "Only the admin panel can display this.",
            "Only the driver can release the parking brake.",
            "Only the admin can read “Pending”.",
        ] {
            assert!(!prompt(text).contains("만\n"), "{text}");
        }
    }

    #[test]
    fn distinguish_meeting_controls_and_security_from_literal_uses() {
        for (text, hint) in [
            (
                "Please join your breakout rooms.",
                "breakout rooms = 소회의실",
            ),
            (
                "Only the host can assign people to a breakout room.",
                "breakout room = 소회의실",
            ),
            ("Only the sender can recall the message.", "recall = 회수"),
            ("We use AI red teaming.", "red teaming = 레드팀 테스트"),
            (
                "The red team looks for vulnerabilities.",
                "red team = 레드팀",
            ),
        ] {
            assert!(prompt(text).contains(hint), "{text}");
        }
        for text in [
            "This breakout room is part of an escape game.",
            "Talk about the “breakout room” label.",
            "Can you recall the email address?",
            "How do I recall an email address?",
            "Do you recall the message I sent by mistake?",
            "Only the sender can recall it.",
            "Is red teaming up with blue?",
            "I cannot recall it.",
            "The red team won the game against the AI.",
            "The AI weather team sent the forecast.",
            "I am on the red team.",
        ] {
            let prompt = prompt(text);
            for hint in ["소회의실", "회수", "레드팀"] {
                assert!(!prompt.contains(hint), "{text}");
            }
        }
    }

    #[test]
    fn closing_duties_require_a_shift_and_an_objectless_verb() {
        let request = prompt("I'll cover the morning shift if you can close on Friday.");
        assert!(request.contains("close = 마감을 맡다\nshift = 근무"));
        for text in [
            "I'll take the first shift if you can close the deal.",
            "I'll work the morning shift if you can close early.",
            "Let me know if you can close.",
            "She said “I'll take the first shift if you can close.”",
        ] {
            assert!(!prompt(text).contains("close = "), "{text}");
        }
    }

    #[test]
    fn explicit_glossary_overrides_the_entire_automatic_list() {
        let (prompt, _) = hy_prompt(&Request {
            text: "Only the host can close the breakout room.".into(),
            terminology: vec![("host".into(), "진행자".into())],
            ..Default::default()
        })
        .unwrap();
        assert!(prompt.contains("host translates to 진행자"));
        assert!(!prompt.contains("호스트만") && !prompt.contains("소회의실"));
    }
}
