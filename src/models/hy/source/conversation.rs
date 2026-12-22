//! Narrow reading aids for dialogue. Rewrites apply to the translator's
//! copy only. Quoted speech and matching user terminology stay untouched.
use super::{LazyLock, Pattern, Regex, recent, replace, replace_if};

const WEEKDAY: &str = r"(?:Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday)";
const CLOCK_TIME: &str = concat!(
    r"(?:noon|midnight|(?:(?:half past )?",
    r"(?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve)|",
    r"(?:[01]?[0-9]|2[0-3]):[0-5][0-9]|[1-9]|1[0-2])",
    r"(?: ?[ap]\.?m\.?| o['’]clock)?)"
);

pub(super) fn clarify(source: &mut String, context: &[&str]) {
    // The model can attach "only" to an object instead of the condition
    // ("use only version 3"). Keep formal biconditionals and fragments intact.
    // "She asked Alex only if..." can introduce the content of a question.
    let ambiguous = rx!(
        i,
        concat!(
            r"\b(?:ask(?:s|ed|ing)?|wonder(?:s|ed|ing)?|inquir(?:e[ds]?|ing)|",
            r"(?:want(?:s|ed)?|need(?:s|ed)?) to know)(?: [\pL'’-]+){0,2} only if\b",
            r"|\bif\s+and\s+only\s+if\b"
        )
    );
    if !ambiguous.is_match(source) {
        replace_if(
            source,
            rx!(i, r" only if "),
            rx!(r"^\w"),
            " only in cases where ",
        );
    }
    partial_availability(source);
    scheduling(source, context);
    connection(source, context);
    controls(source);
    call_idioms(source, context);
    discussion(source, context);
    deadline(source, context);
}

// Someone unable to be here in person may still attend remotely.
// Require an immediately following request to record the absence.
pub(super) fn absence_notice() -> &'static Pattern {
    rx!(
        i,
        concat!(
            r"\b(can['’]t|cannot|won['’]t) be here",
            r"((?: today| tomorrow| tonight| this (?:morning|afternoon|evening))?[.,!] ",
            r"(?:so,? )?(?:please |just to )?(?:note|record) (?:his|her|their|my|our) apologies(?:[.!?]|\s*\z))"
        )
    )
}

fn scheduling(source: &mut String, context: &[&str]) {
    replace(source, absence_notice(), "$1 attend$2");
    // A bare imperative can become the speaker's promise to wait. Keep
    // its addressee and any following exception or deadline unchanged.
    if !source.ends_with('?') {
        replace_if(
            source,
            rx!(i, r"^hold off on "),
            rx!(i, r"^[a-z]+ing\b"),
            "Please hold off on ",
        );
    }
    if !rx!(i, r"\bmake the\b").is_match(source) {
        return;
    }
    // A proposed change of time or venue need not be about attendance.
    if rx!(i, r"\binstead\b").is_match(source)
        || rx!(i, r"\b(?:can|could) we make the (?:meeting|session|rehearsal|webinar) (?:at|on|before|after|today|tomorrow)\b").is_match(source)
    {
        return;
    }

    // "Make the meeting" can mean attend, create or modify. Require a
    // modal and a complete event name. Accept only a recognizable time
    // after a preposition, so "on the calendar private" stays literal.
    let intent = rx!(
        i,
        concat!(
            r"\b((?:(?:can|could)(?: you| we| I| they| not)?|can['’]t|couldn['’]t|cannot|able to) )",
            r"make the "
        )
    );
    let event = rx!(
        i,
        format!(
            concat!(
                r"^(?:meeting|rehearsal|webinar|(?:morning|afternoon|evening|training) session|",
                r"(?:first|second|last) (?:half|part|hour|(?:[0-9]+|five|ten|fifteen|twenty|thirty) minutes) ",
                r"of (?:the|this|our|today['’]s|tomorrow['’]s) (?:meeting|call|session|workshop|conference))",
                r"(?: (?:today|tomorrow|tonight|after all|on {}))?(?: (?:at|before|after) {})?",
                r"(?:[.,!?]|\s*\z| (?:if|unless)\b)"
            ),
            WEEKDAY, CLOCK_TIME
        )
    );
    replace_if(source, intent, event, "${1}attend the ");
    // A bare "first half" also needs evidence of a schedule. It may
    // otherwise describe the first half of a product being made.
    if rx!(i, r"\b(?:meeting|conference|webinar|workshop|rehearsal|session|have to (?:leave|pick up)|need to leave)\b")
        .is_match(&recent(source, context))
    {
        replace_if(
            source,
            intent,
            rx!(i, r"^(?:first|second|last) (?:half|part|hour)(?:[.!?]?\s*\z|, (?:but |then )?(?:I|we)\b)"),
            "${1}attend the ",
        );
    }
}

// "Not available in every country" can become a blanket ban in Korean.
// Move the quantifier outside the negated predicate. Only complete,
// declarative availability statements with an explicit subject qualify.
fn partial_availability(source: &mut String) {
    let pattern = rx!(
        i,
        concat!(
            r"^((?:the|this|that|these|those|our) [a-z-]+|it|they) ",
            r"((?:is|are)(?: not|n['’]t) (?:available|enabled|supported) (?:in|to|on|for)) ",
            r"(?:every|all) (country|countries|regions?|users?|accounts?|devices?|phones?|plans?|markets?)",
            r"([.!]?)\z"
        )
    );
    super::replace(source, pattern, |c: &regex::Captures<'_>| {
        let noun = c[3].to_ascii_lowercase();
        let plural = match noun.as_str() {
            "country" => "countries".to_owned(),
            _ if noun.ends_with('s') => noun,
            _ => format!("{noun}s"),
        };
        format!("{} {} some {plural}{}", &c[1], &c[2], &c[4])
    });
}

// Requests to join silently and to speak are opposite actions. "Unmute"
// can be rendered as 음소거 alone, so state the desired microphone state
// explicitly. Leave playback, other people's microphones and UI labels alone.
fn controls(source: &mut String) {
    let end = rx!(
        i,
        r"^(?:[.,!?]|\s*\z| (?:for|while|when|until|now|please|so)\b)"
    );
    replace_if(
        source,
        rx!(i, r"\b(you mind) going on mute\b"),
        end,
        "$1 muting your microphone",
    );
    replace_if(
        source,
        rx!(
            i,
            r"\b((?:can|could|would|will) you(?: please)?|please) go on mute\b"
        ),
        end,
        "$1 mute your microphone",
    );
    replace_if(
        source,
        rx!(i, r"\bunmute yourself\b"),
        end,
        "turn on your microphone",
    );
    // "Pop a link in chat" is a request to share a URL. Do not change
    // "click the link in chat", or removing a link from a message.
    replace_if(
        source,
        rx!(
            i,
            r"\b(?:pop|drop) ((?:a|the|this|that|your) (?:link|URL)) (?:in|into) ((?:the )?chat)\b"
        ),
        rx!(
            i,
            r"^(?:[.,!?]|\s*\z| (?:before|after|when|now|please|so)\b)"
        ),
        "post $1 in $2",
    );
}

// Keep measured distances, physical stops and an application's timeout
// distinct from a person's time constraint.
fn deadline(source: &mut String, context: &[&str]) {
    let stop = rx!(
        i,
        r"(^|[.!?,]\s+)(I|we)(?: really)?(?: have(?: got)?|['’]ve got) a hard stop at\b"
    );
    if !stop.is_match(source)
        || rx!(
            i,
            r"\b(?:motors?|machines?|brakes?|cars?|trains?|buses|vehicles?|robots?|sensors?|timers?|timeouts?|scripts?|servers?|limits?|jobs?|scheduler)\b"
        )
        .is_match(&recent(source, context))
    {
        return;
    }
    replace_if(
        source,
        stop,
        rx!(
            i,
            format!(
                r"^ {CLOCK_TIME}(?:[.!,](?:\s|\z)|\s*\z| (?:and (?:I|we|need|have|must)|so|because|today|tomorrow)\b)"
            )
        ),
        "$1$2 must finish by",
    );
}

// Require a person on the call, not a faulty generator or a request to
// cut something out of the recording.
fn connection(source: &mut String, context: &[&str]) {
    // In an audio check "fine" means reception is good, not that the
    // sound is faint. Limit the rewrite to a complete positive report.
    replace_if(
        source,
        rx!(
            i,
            r"\b((?:the|my|your) (?:audio|sound|voice))(?:['’]s| is) coming through fine\b"
        ),
        rx!(
            i,
            r"^(?: (?:on (?:my|our) end|now))?(?:[.,!?](?:\s|\z)|\s*\z| but\b)"
        ),
        "$1 is clear",
    );
    // A comma alone can follow an attribution such as "According to Alex,".
    replace_if(
        source,
        rx!(
            i,
            r"((?:^|[.!?]\s+)(?:(?:yes|yeah|yep),\s+)?)you(?:['’]re| are) coming through loud and clear\b"
        ),
        rx!(i, r"^(?: (?:now|again))?(?:[.,!?]|\s*\z)"),
        "${1}I can hear you clearly",
    );
    replace_if(
        source,
        rx!(i, r"\bdrop off and dial back in\b"),
        rx!(i, r"^(?: (?:now|again|later))?(?:[.,!?]|\s*\z)"),
        "disconnect and rejoin the call",
    );
    // A direct response can have a vocative. In questions and relative
    // clauses "the audio you cut out" can describe an edit.
    let cut = rx!(i, r"(^|[.!?,]\s+|^sorry\s+)you cut out\b");
    let interrupted = rx!(i, r"(^|[.!?,]\s+|^sorry\s+)you keep cutting out\b");
    let lost = rx!(i, r"\b(I|we) lost you\b");
    if !cut.is_match(source) && !interrupted.is_match(source) && !lost.is_match(source) {
        return;
    }
    let turns = recent(source, context);
    // "I lost you" can also mean a person or an argument was hard to
    // follow. A call alone doesn't establish an audio interruption.
    if lost.is_match(source)
        && rx!(
            i,
            r"\b(?:hear (?:me|you)|audio|microphone|mic|sound cut out)\b"
        )
        .is_match(&turns)
    {
        replace_if(
            source,
            lost,
            rx!(
                i,
                concat!(
                    r"^(?: for a (?:moment|second|few seconds))?",
                    r"(?: when (?:you (?:switched tabs|(?:muted|turned off) your (?:mic|microphone))|",
                    r"the audio switched)| at the end there)?(?:[.,!?]|\s*\z)"
                )
            ),
            "$1 couldn't hear you",
        );
    }
    let on_call = rx!(
        i,
        r"\b(?:hear (?:me|you)|voice|audio|microphone|connection|(?:video|phone|the|this|our) call)\b"
    ).is_match(&turns);
    let interval = rx!(
        i,
        r"^ (?:just (?:as|when) (?:I|we|you|they|he|she|the)\b|for a (?:moment|second)(?:[.,!?]|\s*\z))"
    );
    if on_call {
        let end = rx!(i, r"^(?: (?:there|again|on my end))?(?:[.,!?]|\s*\z)");
        replace_if(source, interrupted, end, "${1}your voice keeps cutting out");
        replace_if(source, cut, end, "${1}your audio cut out");
    }
    replace_if(source, cut, interval, "${1}your audio cut out");
}

fn discussion(source: &mut String, context: &[&str]) {
    let ice = rx!(i, r"\bbreak the ice\b");
    if ice.is_match(source) {
        let turns = recent(source, context);
        if rx!(i, r"\b(?:introduce (?:yourself|yourselves|ourselves)|introductions?|say your name|small talk|meet and greet)\b")
            .is_match(&turns)
            && !rx!(i, r"\b(?:frozen|lake|pond|river|snow|hammer|skating|fishing)\b").is_match(&turns)
        {
            replace_if(source, ice, rx!(r"^(?:[.!?,]|\s*\z)"), "ease the awkwardness");
        }
    }
    replace_if(
        source,
        rx!(
            i,
            r"\bpick up (?:right )?where (we|I|you|they|he|she) left off\b"
        ),
        rx!(
            i,
            format!(
                r"^(?:[.,!?]|\s*\z| (?:next time|today|yesterday|tomorrow|last (?:week|time)|after lunch|on {WEEKDAY})\b)"
            )
        ),
        "resume from the point where $1 stopped",
    );
    let revisit = rx!(
        i,
        r"\bback up and (explain|clarify|go over|review|talk about)\b"
    );
    let pause = rx!(i, r"\b(let['’]s|(?:can|could|should) we) put a pin in\b");
    if !revisit.is_match(source) && !pause.is_match(source) {
        return;
    }
    let turns = recent(source, context);
    // Leave vehicle maneuvers and file backups alone.
    if !rx!(i, r"\b(?:cars?|trucks?|drive|driving|park(?:ing)?|road|reverse|files?|backups?|disk|database|server)\b")
        .is_match(&turns)
    {
        replace_if(source, revisit, rx!(r"^\s+\w"), "go back a moment and $1");
    }
    // A literal pin on a map or board is still possible during a call.
    if rx!(i, r"\b(?:maps?|boards?|walls?|locations?|balloons?|posters?|fabric|clothes|jackets?|charts?|sleeves?)\b")
        .is_match(&turns)
    {
        return;
    }
    replace_if(
        source,
        pause,
        rx!(
            i,
            r"^ (?:(?:this|that|it)(?: for (?:now|today))?(?:[.?!,]|\s*\z)|the (?:issue|question|discussion)\b|(?:[a-z]+ ){1,4}and (?:come back|return|revisit)\b)"
        ),
        "$1 postpone discussing",
    );
}

// These idioms have literal meanings outside a call. Require local
// evidence and keep the user's quotes, relationships and hardware intact.
fn call_idioms(source: &mut String, context: &[&str]) {
    // "On mute" is a microphone state. Do not expand a control name such
    // as "click on mute" or a request to mute a different participant.
    replace_if(
        source,
        rx!(i, r"\byou(?:['’]re| are) on mute\b"),
        rx!(i, r"^(?: (?:again|now|right now))?(?:[.,!?]|\s*\z)"),
        "your microphone is muted",
    );
    // Disambiguate a postponement from a return phone call. A clock time,
    // "back to" or a deadline ("by noon") does not specify a duration.
    replace_if(
        source,
        rx!(
            i,
            r"\b(?:move|push) ((?:the|our|this) (?:conference call|call|meeting|demo|appointment)) (?:back|out)\b"
        ),
        rx!(
            i,
            concat!(
                r"^ (?:by )?(?:half an hour|an hour|a day|",
                r"(?:[1-9][0-9]*|one|two|three|four|five|ten|fifteen|twenty|thirty) (?:minutes?|hours?|days?))",
                r"(?:[.,!?]|\s*\z)"
            )
        ),
        "postpone $1",
    );
    let breakup = rx!(i, r"\byou(?:['’]re| are) breaking up\b");
    // Keep the subject in the match so a second, literal "take it offline"
    // elsewhere in the same utterance cannot inherit the first proposal.
    let offline = rx!(
        i,
        r"\b(let['’]s|(?:can|could|should) we|we (?:can|should)) take (it|this|that) offline\b"
    );
    if !breakup.is_match(source) && !offline.is_match(source) {
        return;
    }
    let turns = recent(source, context);
    let call = rx!(
        i,
        r"\b(?:call|meeting|conference|microphone|mic|audio|unmute|connection|calling in|on the phone|hard to hear|hear (?:me|you))\b"
    )
    .is_match(&turns);
    if breakup.is_match(source)
        && (call || rx!(i, r"^(?:(?:I['’]m|I am) )?sorry[,.!] +you(?:['’]re| are) breaking up\b").is_match(source))
        && !rx!(i, r"\b(?:relationship|dating|partner|couple|marriage|divorce|boyfriend|girlfriend|breakup)\b").is_match(&turns)
    {
        replace_if(
            source,
            breakup,
            rx!(i, r"^(?: (?:again|a (?:bit|little)|on (?:my|our) end))?(?:[.,!?]|\s*\z)"),
            "the sound is cutting out",
        );
    }
    // A connection or an API call alone is not a meeting. Keep the original
    // wording when the pronoun may refer to something being shut down.
    if offline.is_match(source)
        && rx!(
            i,
            r"\b(?:meeting|conference|(?:a|the|this|our|your|video|phone) call)\b"
        )
        .is_match(&turns)
        && !rx!(
            i,
            concat!(
                r"\b(?:apps?|applications?|servers?|devices?|databases?|networks?|(?:web)?sites?|services?|portals?|",
                r"(?:login |payment |web ?)pages?|laptops?|routers?|machines?|computers?|maintenance|",
                r"disconnect|power|download|infected|compromised|shut ?down)\b|",
                r"서버|노트북|공유기|네트워크|사이트|기기|앱|애플리케이션"
            )
        )
        .is_match(&turns)
    {
        replace_if(
            source,
            offline,
            rx!(
                i,
                r"^(?: after (?:the|this|our) (?:call|meeting)| later)?(?:[.?!]|\s*\z)"
            ),
            "$1 talk about $2 separately",
        );
    }
}

#[cfg(test)]
mod tests {
    fn translated_copy(text: &str, context: &[&str]) -> String {
        super::super::meeting_source(text, context).0
    }

    #[test]
    fn introductions_and_attendance_need_local_evidence() {
        let ice = "We need to break the ice.";
        assert_eq!(
            translated_copy(ice, &["Let's introduce ourselves."]),
            "We need to ease the awkwardness."
        );
        assert_eq!(
            translated_copy("She can't be here today. Please note her apologies.", &[]),
            "She can't attend today. Please note her apologies."
        );
        for (line, previous) in [
            (ice, ""),
            (ice, "Say your name before you step on the frozen lake."),
            (
                "Please break the ice with a hammer.",
                "Let's introduce ourselves.",
            ),
            ("He can't be here. He is still overseas.", ""),
            (
                "She can't be here. Please note her apologies for the delay.",
                "",
            ),
            (
                "She can't be here today, but she'll join remotely. Please note her apologies.",
                "",
            ),
            ("The sign says “break the ice.”", "Say your name."),
        ] {
            assert_eq!(translated_copy(line, &[previous]), line);
        }
    }

    #[test]
    fn scheduling_preserves_the_speaker_and_distinguishes_attendance_from_creation() {
        let request = "Hold off on signing until I call, but keep the offer open.";
        assert_eq!(
            translated_copy(request, &[]),
            format!("Please h{}", &request[1..])
        );
        for sentence in [
            "Can we make the meeting if it starts at six?",
            "Can you make the meeting on Monday at 3 PM?",
            "I can't make the rehearsal before noon.",
            "I can’t make the first half of tomorrow’s call.",
            "They won't be able to make the last ten minutes of our session.",
            "She could make the afternoon session after all.",
            "I can make the first hour, but I have to leave early.",
        ] {
            assert_eq!(
                translated_copy(sentence, &[]),
                sentence.replace("make", "attend")
            );
        }
        let partial = "I can make the second half.";
        assert_eq!(translated_copy(partial, &[]), partial);
        assert_eq!(
            translated_copy(partial, &["Can you join our webinar?"]),
            "I can attend the second half."
        );
        for sentence in [
            "I can make the meeting shorter.",
            "Can we make the meeting at three instead?",
            "Could we make the meeting on Zoom?",
            "Can you make the meeting on the calendar private?",
            "Could you make the meeting on Monday private?",
            "Can you make the webinar at noon shorter?",
            "Can you make the meeting notes public?",
            "Can you make the call?",
            "Who can make the appointment?",
            "I can make the first half of the prototype.",
            "Hold off on ordering?",
            "Please hold off on posting.",
            "She said “Hold off on hiring.”",
            "He wrote ‘Can you make the meeting?’",
        ] {
            assert_eq!(
                translated_copy(sentence, &["The meeting ran late."]),
                sentence
            );
        }
    }

    #[test]
    fn limited_availability_stays_distinct_from_total_unavailability() {
        for (input, expected) in [
            (
                "The app is not available in every country.",
                "The app is not available in some countries.",
            ),
            (
                "It isn't supported on all phones.",
                "It isn't supported on some phones.",
            ),
            (
                "These features aren’t enabled for every account.",
                "These features aren’t enabled for some accounts.",
            ),
        ] {
            assert_eq!(translated_copy(input, &[]), expected);
        }
        for input in [
            "The app is not available in any country.",
            "It is not available at all.",
            "The app is not available in all countries at once.",
            "If it isn't available to all users, wait.",
            "It isn't available in every country?",
            "It is not true that it isn't available in every country.",
            "She wrote: ‘It is not available in every country.’",
        ] {
            assert_eq!(translated_copy(input, &[]), input);
        }
    }

    #[test]
    fn control_requests_preserve_the_action_and_the_recipient() {
        for (source, expected) in [
            (
                "Would you mind going on mute?",
                "Would you mind muting your microphone?",
            ),
            (
                "Could you go on mute for a minute?",
                "Could you mute your microphone for a minute?",
            ),
            (
                "Could you please unmute yourself?",
                "Could you please turn on your microphone?",
            ),
            ("Don't unmute yourself yet.", "Don't unmute yourself yet."),
            (
                "Please don't unmute yourself.",
                "Please don't turn on your microphone.",
            ),
            (
                "Can you pop the link in the chat?",
                "Can you post the link in the chat?",
            ),
            (
                "Drop that URL into chat, please.",
                "post that URL in chat, please.",
            ),
            (
                "Can we push the meeting out by an hour?",
                "Can we postpone the meeting by an hour?",
            ),
        ] {
            assert_eq!(translated_copy(source, &[]), expected);
        }
        for source in [
            "Please unmute the speaker.",
            "Don't unmute yourself in the app settings.",
            "The label reads ‘unmute yourself’.",
            "Can you pop the link in the chat window?",
            "Can you open the link in the chat?",
            "Please drop the link from the chat.",
            "Please drop the link in the chat history from your reply.",
            "Could we push the meeting out of the calendar?",
            "We can push the meeting out to noon.",
        ] {
            assert_eq!(translated_copy(source, &[]), source);
        }
    }

    #[test]
    fn a_condition_limits_the_action_not_the_object() {
        for (source, expected) in [
            (
                "Use version 3 only if the driver is installed.",
                "Use version 3 only in cases where the driver is installed.",
            ),
            (
                "Please call only if you can't connect.",
                "Please call only in cases where you can't connect.",
            ),
        ] {
            assert_eq!(translated_copy(source, &[]), expected);
        }
        for source in [
            "Enable if and only if both tests pass.",
            "Only if you can.",
            "Only the host may enter.",
            "I only asked if it worked.",
            "I asked only if she was okay.",
            "He asked me only if they had arrived.",
            "I asked Alex only if she was free.",
            "She asked María O’Neil only if the call was recorded.",
            "They wondered only if the bus was late.",
            "I wanted to know only if it worked.",
            "If only we had known.",
            "Use it only if",
            "She said “call only if you need to”.",
        ] {
            assert_eq!(translated_copy(source, &[]), source);
        }
    }

    #[test]
    fn audio_quality_reports_do_not_change_unrelated_uses_of_fine_or_breaking_up() {
        for (text, expected) in [
            (
                "The sound's coming through fine, but the picture keeps freezing.",
                "The sound is clear, but the video keeps freezing.",
            ),
            (
                "Your voice is coming through fine on my end.",
                "Your voice is clear on my end.",
            ),
            (
                "My audio is coming through fine now.",
                "My audio is clear now.",
            ),
        ] {
            assert_eq!(translated_copy(text, &[]), expected);
        }
        for text in [
            "The sound is coming through fine-grained mesh.",
            "The picture is coming through fine.",
            "The sound isn't coming through fine.",
            "The sound was coming through fine last week.",
            "She said ‘The sound is coming through fine.’",
        ] {
            assert_eq!(translated_copy(text, &[]), text);
        }
        let cut = "You're breaking up.";
        assert_eq!(
            translated_copy(
                cut,
                &["I'm calling in from a bus, so tell me if it's hard to hear."]
            ),
            "the sound is cutting out."
        );
        assert_eq!(
            translated_copy(cut, &["You told your partner on the phone."]),
            cut
        );
    }

    #[test]
    fn phone_audio_has_a_person_as_its_subject() {
        for (source, expected) in [
            (
                "You're coming through loud and clear now.",
                "I can hear you clearly now.",
            ),
            (
                "Yes, you’re coming through loud and clear.",
                "Yes, I can hear you clearly.",
            ),
            (
                "Sorry, you cut out for a second.",
                "Sorry, your audio cut out for a second.",
            ),
            (
                "Could you drop off and dial back in?",
                "Could you disconnect and rejoin the call?",
            ),
            ("You keep cutting out.", "your voice keeps cutting out."),
        ] {
            assert_eq!(translated_copy(source, &["Can you hear me?"]), expected);
        }
        for source in [
            "We lost power when the generator cut out.",
            "Could you drop off the samples at reception?",
            "Can you cut out the first minute?",
            "Did you cut out just as many circles?",
            "What part of the audio did you cut out?",
            "We need the audio you cut out.",
            "The host says you're coming through loud and clear.",
            "According to Alex, you’re coming through loud and clear.",
            "You cut out for a second audition.",
            "Our message is coming through loud and clear.",
            "He said, \"You keep cutting out.\"",
        ] {
            assert_eq!(
                translated_copy(source, &["Please edit this audio."]),
                source
            );
        }
    }

    #[test]
    fn losing_the_connection_requires_audio_evidence() {
        let line = "I lost you for a second.";
        assert_eq!(
            translated_copy(line, &["Can you still hear me?"]),
            "I couldn't hear you for a second."
        );
        assert_eq!(
            translated_copy("We lost you when you muted your microphone.", &[]),
            "We couldn't hear you when you muted your microphone."
        );
        assert_eq!(translated_copy(line, &["During that call."]), line);
        for original in [
            "I lost you when you explained the proof.",
            "We lost you for a second in the crowd.",
            "I lost you at the station.",
            "I lost you for a second time.",
            "I lost your microphone.",
            "She said “I lost you for a second.”",
        ] {
            assert_eq!(translated_copy(original, &["Can you hear me?"]), original);
        }
    }

    #[test]
    fn a_hard_stop_at_a_time_is_a_deadline_for_the_speaker() {
        for (source, expected) in [
            ("I have a hard stop at 3 PM.", "I must finish by 3 PM."),
            (
                "We've got a hard stop at 11:30.",
                "We must finish by 11:30.",
            ),
            (
                "Sorry, I have a hard stop at noon.",
                "Sorry, I must finish by noon.",
            ),
            (
                "We have a hard stop at two and need to leave.",
                "We must finish by two and need to leave.",
            ),
        ] {
            assert_eq!(translated_copy(source, &[]), expected);
        }
        for source in [
            "Did we have a hard stop at noon?",
            "Do I have a hard stop at 2 PM tomorrow?",
            "We have a hard stop at noon?",
            "I have a hard stop at 3.5 inches.",
            "We have a hard stop at 15 seconds.",
            "We have a hard stop at two meters.",
            "We have a hard stop at two and a half inches.",
            "We have a hard stop at 2 and 3/4 inches.",
            "We have a hard stop at 30:90.",
            "The motor has a hard stop at 3.",
            "It says “We have a hard stop at noon.”",
            "We have a hard stop at",
        ] {
            assert_eq!(translated_copy(source, &[]), source);
        }
        let source = "We have a hard stop at 3.";
        assert_eq!(
            translated_copy(source, &["The motor runs every hour."]),
            source
        );
    }

    #[test]
    fn restarting_a_discussion_is_distinct_from_transport_or_a_backup() {
        for (text, expected) in [
            (
                "We'll pick up where we left off next time.",
                "We'll resume from the point where we stopped next time.",
            ),
            (
                "Please pick up right where you left off.",
                "Please resume from the point where you stopped.",
            ),
            (
                "We'll pick up where we left off on Monday.",
                "We'll resume from the point where we stopped on Monday.",
            ),
            (
                "Let me back up and explain that last step.",
                "Let me go back a moment and explain that last step.",
            ),
        ] {
            assert_eq!(translated_copy(text, &[]), expected);
        }
        for (text, context) in [
            ("Please back up and review the files.", ""),
            (
                "Can we back up and go over the bridge?",
                "Where is the car?",
            ),
            ("We can pick up where we left off the passengers.", ""),
            ("She said “Pick up where we left off.”", ""),
        ] {
            assert_eq!(translated_copy(text, &[context]), text);
        }
    }

    #[test]
    fn proposals_can_pause_a_topic_while_physical_pins_stay_literal() {
        for source in [
            "Can we put a pin in hiring and come back later?",
            "Let's put a pin in this for now.",
            "Could we put a pin in that?",
        ] {
            assert!(translated_copy(source, &[]).contains("postpone discussing"));
        }
        for source in [
            "Could we put a pin in this map?",
            "Please put a pin in this.",
            "Can we put a pin in that hole?",
            "Let’s put a pin in this jacket.",
        ] {
            assert_eq!(translated_copy(source, &[]), source);
        }
        let text = "Can we put a pin in that?";
        assert_eq!(translated_copy(text, &["Look at this map."]), text);
    }
}
