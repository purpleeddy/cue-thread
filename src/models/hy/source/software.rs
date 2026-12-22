//! Ambiguous words in a screen share or software discussion. Only the
//! translator's copy can change, and never when a user term or quote applies.
use super::{LazyLock, Pattern, Regex, recent, replace, replace_if};

pub(super) fn clarify(source: &mut String, context: &[&str]) {
    // "The tab with the slides in it" is one item, not two things to share.
    if rx!(i, r"\b(?:shar(?:e|ing)|click|browser|go back to|see)\b").is_match(source) {
        replace_if(
            source,
            rx!(
                i,
                concat!(
                    r"\btab with the (video|slides|chart|web page|recording|presentation|",
                    r"article|document|spreadsheet|dashboard)(?: in it)?\b"
                )
            ),
            rx!(r"^(?:[.?!]|\s*\z)"),
            "tab that displays the $1",
        );
        // Distinguish the contents of an app window from the people
        // receiving a share ("share the window with the team").
        replace_if(
            source,
            rx!(i, r"\b(shar(?:e|ing) the window) with "),
            rx!(
                i,
                concat!(
                    r"^(?:the|my|your|our|their) (?:notes|slides|presentation|email|",
                    r"spreadsheet|chat log|chart|document|dashboard|recording|video)",
                    r"(?: on screen)?(?:[.?!]|\s*\z)"
                )
            ),
            "$1 displaying ",
        );
    }

    if !rx!(i, r"\bpicture\b").is_match(source) {
        return;
    }
    let turns = recent(source, context);
    let call = rx!(
        i,
        r"\b(?:hear (?:you|me)|audio|voice|sound|unmute|video call|on the call|switched slides)\b"
    )
    .is_match(&turns);
    let camera = rx!(i, r"\b(?:camera|video)\b").is_match(&turns)
        && rx!(
            i,
            r"\b(?:freez(?:e[sd]?|ing)|froz(?:e|en)|coming through)\b"
        )
        .is_match(source);
    let other_picture = rx!(
        i,
        concat!(
            r"\b(?:photos?|paintings?|framed?|printed|profile|(?:still|big|bigger|whole) picture|",
            r"draw|attach|upload|gallery|walls?|pictures? of)\b"
        )
    )
    .is_match(&turns);
    if (call || camera) && !other_picture {
        replace_if(
            source,
            rx!(i, r"\bpicture\b"),
            rx!(
                i,
                concat!(
                    r"^(?:['’]s | (?:is |was |has |keeps )?)",
                    r"(?:freez(?:e[sd]?|ing)|froz(?:e|en)|caught up|blurry|coming through)\b",
                    r"|^ (?:is|was) (?:a second )?(?:behind|ahead of) (?:the|my|your) (?:voice|audio|sound)\b",
                    r"|^ is back(?: now| again)?(?:[.,!?]|\s*\z)"
                )
            ),
            "video",
        );
        // An AV offset is a duration, not the ordinal in "a second video".
        replace(
            source,
            rx!(
                i,
                r"\b(video (?:is|was)) a second (behind|ahead of) ((?:the|my|your) (?:audio|voice|sound))\b"
            ),
            "$1 1 second $2 $3",
        );
    }
}

pub(super) fn terms(text: &str, turns: &str, out: &mut Vec<(&'static str, &'static str)>) {
    // Speech recognition can drop the article after a modal. Bare
    // "we do release on schedule" still uses release as a verb.
    if rx!(
        i,
        concat!(
            r"\b(?:(?:cut|do) (?:a|the|our)|(?:should|could|can|will|must) (?:not )?do) ",
            r"release (?:on|in|before|after|by)\b"
        )
    )
    .is_match(text)
        && rx!(
            i,
            r"\b(?:schedule|build|software|version|deployment|patch)\b"
        )
        .is_match(text)
        && !rx!(
            i,
            r"\b(?:press|bail|custody|funds|prison|medical|legal|film|album|music)\b"
        )
        .is_match(turns)
    {
        out.push(("release", "릴리스"));
    }
    if rx!(i, r"\bforms? of estimation\b").is_match(text)
        && rx!(i, r"\bteams?\b").is_match(text)
        && !rx!(
            i,
            r"\b(?:budgets?|costs?|prices?|financ\w*|expenses?|revenue)\b"
        )
        .is_match(turns)
    {
        out.push(("estimation", "추정"));
    }
    // A non-deprecation warning is still a warning. Keep its qualifier
    // together so the model doesn't negate the notification itself.
    if rx!(i, r"\bdeprecation warnings?\b").is_match(text)
        && !rx!(i, r"\bself[ -]deprecation\b").is_match(text)
    {
        if rx!(i, r"\bnon[ -]deprecation warnings?\b").is_match(text) {
            out.push(("non-deprecation warning", "사용 중단 예고가 아닌 일반 경고"));
        } else {
            out.push(("deprecation warning", "사용 중단 예정 경고"));
        }
    }
    if rx!(i, r"\bbranch\b").is_match(text)
        && rx!(i, r"\b(?:Git|rebas(?:e|ed|ing)|commits|before you commit|repository|pull requests?|merge conflict)\b")
            .is_match(turns)
        && !rx!(i, r"\b(?:bank|trees?|limb|leaves|branch office|store|locations?|library|headquarters)\b")
            .is_match(text)
    {
        out.push(("branch", "브랜치"));
    }
    if rx!(i, r"\bwindow\b").is_match(text) && app_window(text, turns) {
        out.push(("window", "창"));
    }
    if rx!(i, r"\bpin (?:the|this|that|our|your|my|a) [a-z]+\b").is_match(text)
        && pin_message(text, turns)
    {
        out.push(("pin", "고정"));
    }
}

fn app_window(text: &str, turns: &str) -> bool {
    let computer = rx!(
        i,
        concat!(
            r"\b(?:desktop|browser|app|screen|spreadsheet|monitor|minimize|maximize|",
            r"click|download|(?:chart|graph) behind it)\b"
        )
    );
    let other = rx!(
        i,
        concat!(
            r"\b(?:glass|air|street|outside|curtains?|wind|room|house|kitchen|rain|",
            r"time window|maintenance window)\b"
        )
    );
    computer.is_match(turns) && !other.is_match(text)
}

fn pin_message(text: &str, turns: &str) -> bool {
    // "Pin a message" is distinct from saving it. Do not touch a PIN,
    // a location on a map, a physical fastener, or "pin down".
    let chat = rx!(i, r"\b(?:chats?|messages?|channels?)\b").is_match(text)
        || rx!(
            i,
            r"\b(?:sent|put|shared|posted)\b[^.!?]*\b(?:in|to) (?:the |our )?chat\b"
        )
        .is_match(turns);
    let other = rx!(
        i,
        concat!(
            r"\b(?:down|map|board|wall|button|badge|location|jacket|password|number|",
            r"code|to the top|on the|onto|blame|fault)\b"
        )
    );
    chat && !other.is_match(text) && !rx!(r"\bPIN\b").is_match(text)
}

#[cfg(test)]
mod tests {
    use super::super::{automatic_terms, hy_prompt, meeting_source};
    use crate::models::hy::Request;

    #[test]
    fn distinguish_screen_content_from_actions_and_photos() {
        for (text, expected) in [
            (
                "Please share only the browser tab with the slides in it.",
                "Please share only the browser tab that displays the slides.",
            ),
            (
                "Can I share the tab with the video?",
                "Can I share the tab that displays the video?",
            ),
            (
                "I hear you but the picture has frozen.",
                "I hear you but the video has frozen.",
            ),
            (
                "Your picture is a second behind your voice.",
                "Your video is 1 second behind your voice.",
            ),
            (
                "You're still sharing the window with your notes.",
                "You're still sharing the window displaying your notes.",
            ),
            (
                "Could you share the window with the chat log?",
                "Could you share the window displaying the chat log?",
            ),
        ] {
            assert_eq!(meeting_source(text, &[]).0, expected);
        }
        for text in [
            "Can you share the tab with the video editor?",
            "Share the tab with the rest of the team.",
            "Are you sharing the window with your team?",
            "Please share the window with the video editor.",
            "Share the window with my notes in your hand.",
            "She said “Can you share the window with the chart?”",
            "The picture is hanging on the wall.",
            "I hear you. The picture is back on the wall.",
            "The sound is back, but the picture is behind the sofa.",
            "The audio is blurry. The picture is mine.",
            "Your profile picture is blurry.",
            "Your voice is clear but the big picture is still blurry.",
            "The picture of the frozen lake is back.",
            "Is there a second picture?",
            "Is our picture frozen?",
        ] {
            assert_eq!(meeting_source(text, &[]).0, text);
        }
        assert_eq!(
            meeting_source("The picture froze.", &["Can you hear me?"]).0,
            "The video froze."
        );
    }

    #[test]
    fn team_estimation_does_not_imply_a_budget() {
        let pair = ("estimation", "추정");
        let text = "Some teams do lightweight forms of estimation.";
        assert!(automatic_terms(text, &[]).contains(&pair));
        for line in [
            "In my estimation, the team is ready.",
            "The finance team uses a form of estimation.",
            "The team uses a form of estimation for the budget.",
            "Our team does cost estimation.",
        ] {
            assert!(!automatic_terms(line, &[]).contains(&pair));
        }
    }

    #[test]
    fn apply_only_specific_software_senses() {
        for (text, history, pair) in [
            (
                "Please do not suppress the deprecation warnings.",
                "",
                ("deprecation warning", "사용 중단 예정 경고"),
            ),
            (
                "This is a non-deprecation warning.",
                "",
                ("non-deprecation warning", "사용 중단 예고가 아닌 일반 경고"),
            ),
            (
                "Which branch should I use?",
                "We are using Git.",
                ("branch", "브랜치"),
            ),
            (
                "Do not push to that branch in this repository.",
                "",
                ("branch", "브랜치"),
            ),
            (
                "Can you move that window?",
                "Do you see my screen?",
                ("window", "창"),
            ),
            (
                "Could you pin the date?",
                "I posted it in the chat.",
                ("pin", "고정"),
            ),
        ] {
            assert!(automatic_terms(text, &[history]).contains(&pair));
        }
        for (text, prior) in [
            ("The joke came with a self-deprecation warning.", ""),
            ("A depreciation warning for the vehicle.", ""),
            ("Our main branch is open.", ""),
            ("This branch is near the bank.", "Check the Git repository."),
            ("Open a window for some air.", "Can you see my screen?"),
            ("Can you pin that photo on the wall?", "Open the chat."),
            ("I need a PIN for the chat.", ""),
            ("Could you pin the blame on them?", "Send me a message."),
            ("The label says “pin the message”.", ""),
        ] {
            assert!(automatic_terms(text, &[prior]).is_empty(), "{text}");
        }
    }

    #[test]
    fn explicit_terms_and_quotes_disable_display_edits() {
        let original = "Your picture is frozen but I can hear you.";
        let req = Request {
            text: original.into(),
            terminology: vec![("picture".into(), "사진".into())],
            ..Default::default()
        };
        let (prompt, source) = hy_prompt(&req).unwrap();
        assert!(source.ends_with(original));
        assert!(prompt.contains("picture translates to 사진"));
        let quoted = format!("“{original}”");
        assert_eq!(meeting_source(&quoted, &[]).0, quoted);
    }
}
