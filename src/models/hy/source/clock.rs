//! Use numeric clock readings in the translation copy. A leading zero
//! could incorrectly imply that an unspecified time is in the morning.
use super::{Captures, LazyLock, Pattern, Regex, recent, replace_if};
use crate::translation::time;

pub(super) fn clarify(source: &mut String, context: &[&str]) {
    time::clarify(source);
    // An alternating schedule is easy to confuse with twice per period.
    // Keep "every other" literal for sets, e.g. every other week is booked.
    if rx!(i, r"\bevery other\b").is_match(source) {
        let unit = rx!(
            i,
            format!(r"({}every) other (day|week|month|year)\b", time::RECURRENCE)
        );
        replace_if(
            source,
            unit,
            rx!(
                i,
                r"^(?:[.!?,](?:\s|\z)|\s*\z| (?:instead|on|at|starting|until)\b)"
            ),
            "$1 two ${2}s",
        );
        replace_if(
            source,
            rx!(i, r"^every other (day|week|month|year)\b"),
            rx!(i, r"^ (?:would|could|might) work (?:better|well|for)\b"),
            "Every two ${1}s",
        );
    }
    if !rx!(i, r"\b(?:quarters?|half|back)\b").is_match(source) {
        return;
    }
    // Keep the unit explicit. "In a quarter of an hour" is a duration,
    // independent of the clock or the quarter of the year.
    replace_if(
        source,
        rx!(i, r"\b(a quarter|one quarter|three quarters) of an hour"),
        rx!(
            i,
            r"^(?:[.,!?;](?:\s|\z)|\s*\z| (?:ago|later|early|late|from now|before|after|left|long)\b)"
        ),
        |m: &Captures<'_>| {
            if m[1].eq_ignore_ascii_case("three quarters") {
                "45 minutes"
            } else {
                "15 minutes"
            }
        },
    );
    let end = rx!(
        i,
        r"^(?:[.,!?;](?:\s|\z)|\s*\z| (?:today|tomorrow|tonight)\b)"
    );
    // "To four" is the new time, not the time to subtract the delay from.
    // Leave adjustments to a physical clock and playback controls alone.
    let request = rx!(
        i,
        format!(
            concat!(
                r"\b((?:can|could|would|should) (?:we|you|I)|please|let['’]s) (?:move|push) ",
                r"(it|(?:the|our|this) (?:call|meeting|demo|appointment)) back (?:by )?",
                r"(half an hour|an hour|[1-9][0-9]? minutes?) to {}"
            ),
            time::TIME
        )
    );
    if !request.is_match(source)
        || rx!(
            i,
            r"\b(?:clocks?|watch|daylight savings?|rewind|playback|recording|video)\b"
        )
        .is_match(&recent(source, context))
    {
        return;
    }
    replace_if(source, request, end, |m: &Captures<'_>| {
        let Some(h) = time::hour(&m[4]) else {
            return m[0].to_owned();
        };
        let delay = if m[3].eq_ignore_ascii_case("half an hour") {
            "30 minutes"
        } else {
            &m[3]
        };
        let marker = m.get(5).map_or("", |s| s.as_str());
        format!("{} postpone {} by {delay}, to {h}:00{marker}", &m[1], &m[2])
    });
}

#[cfg(test)]
mod tests {
    use super::super::{Request, hy_prompt, meeting_source};

    #[test]
    fn cadence_is_not_the_complement_of_a_set() {
        for (text, expected) in [
            ("We meet every other week.", "We meet every two weeks."),
            (
                "We meet every other Friday, starting this week.",
                "We meet every other Friday, starting this week.",
            ),
            (
                "The call takes place every other Tuesday at ten past five.",
                "The call takes place every other Tuesday at 5:10.",
            ),
            (
                "Do we check in every other day instead?",
                "Do we check in every two days instead?",
            ),
            (
                "Rent is due every other month.",
                "Rent is due every two months.",
            ),
            (
                "Every other week would work better for me.",
                "Every two weeks would work better for me.",
            ),
        ] {
            assert_eq!(meeting_source(text, &[]).0, expected);
        }
        for text in [
            "Every other week is booked.",
            "Every other week of the festival is sold out.",
            "We meet every other team.",
            "Every other year on the list is wrong.",
            "Every other Friday is booked.",
            "We meet every other Monday of the month.",
            "We meet every other Friday group.",
            "It says “We meet every other Friday.”",
            "It says “We meet every other week.”",
        ] {
            assert_eq!(meeting_source(text, &[]).0, text);
        }
    }

    #[test]
    fn keep_the_day_and_alternating_schedule_together_in_inferred_terms() {
        let mut turn = Request {
            text: "We meet every other Friday, starting this week.".to_owned(),
            ..Request::default()
        };
        assert!(
            hy_prompt(&turn)
                .unwrap()
                .0
                .contains("every other Friday = 격주 금요일")
        );
        // A start date does not make the cadence ambiguous.
        turn.text = "We meet every other Friday, starting this Friday.".to_owned();
        assert!(
            hy_prompt(&turn)
                .unwrap()
                .0
                .contains("every other Friday = 격주 금요일")
        );
        turn.text = "We meet every other Friday, starting this week.".to_owned();
        turn.terminology
            .push(("Friday".to_owned(), "프라이데이".to_owned()));
        assert!(!hy_prompt(&turn).unwrap().0.contains("격주"));
        for text in [
            "We meet every other Friday group.",
            "Every other Friday is booked.",
            "He said “We meet every other Friday.”",
            "I can't meet this Friday, but I can meet every other Friday.",
            "We used to meet every Friday, but now we meet every other Friday.",
        ] {
            turn.text = text.to_owned();
            turn.terminology.clear();
            assert!(!hy_prompt(&turn).unwrap().0.contains("격주"), "{text}");
        }
    }

    #[test]
    fn clock_readings_keep_the_correction_and_the_spoken_meridiem() {
        for (text, expected) in [
            (
                "Quarter past eight, not quarter to eight.",
                "8:15, not 7:45.",
            ),
            ("A quarter to one, not half past one.", "12:45, not 1:30."),
            ("Quarter to 9, not quarter past 9", "8:45, not 9:15"),
            (
                "At quarter to five, not quarter after five.",
                "At 4:45, not 5:15.",
            ),
            ("It's a quarter past 11 PM.", "It's 11:15 PM."),
            (
                "I have a hard stop at quarter past five.",
                "I must finish by 5:15.",
            ),
            (
                "Meet at half past seven in the morning.",
                "Meet at 7:30 in the morning.",
            ),
            ("Be here by quarter to 10 a.m.", "Be here by 9:45 a.m."),
            ("Quarter to twelve.", "11:45."),
            ("Half past twelve.", "12:30."),
            (
                "I can't make it until five after three this afternoon.",
                "I can't make it until 3:05 this afternoon.",
            ),
            (
                "The last tour of the day starts at ten to five in the afternoon.",
                "The last tour of the day starts at 4:50 in the afternoon.",
            ),
            ("It's five past one.", "It's 1:05."),
            ("Meet at twenty-five to one.", "Meet at 12:35."),
            ("Arrive by 10 minutes past 7 AM.", "Arrive by 7:10 AM."),
            (
                "It's twenty after twelve this morning.",
                "It's 12:20 this morning.",
            ),
            ("May sixth at quarter to 9.", "May 6 at 8:45."),
            ("On June twenty-first, 2027.", "On June 21, 2027."),
            ("January thirty first.", "January 31."),
            ("By February twenty-ninth.", "By February 29."),
        ] {
            assert_eq!(meeting_source(text, &[]).0, expected, "{text}");
        }
    }

    #[test]
    fn only_an_explicit_fraction_of_an_hour_is_a_duration() {
        for (text, expected) in [
            (
                "We'll meet in a quarter of an hour.",
                "We'll meet in 15 minutes.",
            ),
            ("Three quarters of an hour later.", "45 minutes later."),
            ("One quarter of an hour left.", "15 minutes left."),
            ("Within a quarter of an hour.", "Within 15 minutes."),
        ] {
            assert_eq!(meeting_source(text, &[]).0, expected, "{text}");
        }
    }

    #[test]
    fn a_delay_has_both_an_interval_and_a_destination() {
        for (text, expected) in [
            (
                "Could we move it back half an hour to four?",
                "Could we postpone it by 30 minutes, to 4:00?",
            ),
            (
                "Can you push our call back by 15 minutes to 11 AM?",
                "Can you postpone our call by 15 minutes, to 11:00 AM?",
            ),
            (
                "Let's move the meeting back an hour to ten.",
                "Let's postpone the meeting by an hour, to 10:00.",
            ),
        ] {
            assert_eq!(meeting_source(text, &[]).0, expected, "{text}");
        }
    }

    #[test]
    fn leave_uncertain_times_other_units_and_literal_terms_alone() {
        for text in [
            "Give a quarter to eight people.",
            "A quarter of an hourly salary.",
            "A quarter of an hour's pay.",
            "Three quarters of an hour-long recording.",
            "Three quarters of the year.",
            "The quarter after five months of losses.",
            "The price went from a quarter to eight.",
            "Headcount fell by a quarter to nine.",
            "The total grew by a quarter to five.",
            "We cut the team back by a quarter to nine.",
            "Production was scaled back by a quarter to five.",
            "Could we push the launch back by a quarter to four?",
            "Prices start at five to ten.",
            "At a quarter to eight dollars, it's cheap.",
            "Quarter to four hours.",
            "Quarter to 4.5.",
            "Meet at quarter past.",
            "Half past thirteen.",
            "Quarter to twelve p.m.",
            "Meet at ten to twelve p.m.",
            "Five to ten.",
            "It's five to ten.",
            "We expect around five to ten this afternoon.",
            "The ratio is five to ten.",
            "The odds start at five to ten.",
            "The score stands at ten to five.",
            "They won, ten to five.",
            "We meet at five to ten dollars per person.",
            "Ages range from five to ten.",
            "There are five minutes to play.",
            "They stopped at ten to five in the second quarter.",
            "The headcount starts at five to ten.",
            "Meet at ten to five on the calendar.",
            "Meet at ten after May fifth of next year.",
            "He said “Meet at five past seven.”",
            "Quarter to midnight.",
            "Quarter past noon.",
            "We may first need approval.",
            "February thirtieth.",
            "Meet in May.",
            "She said “May sixth.”",
            "She said “Meet at quarter to eight.”",
            "Could we move it back half an hour to May four?",
            "Could we move it back half an hour to four thirty?",
            "Could we move it back half an hour to four days?",
            "Could we move it back half an hour to",
            "Don't move it back half an hour to four.",
        ] {
            assert_eq!(meeting_source(text, &[]).0, text, "{text}");
        }
        let text = "Could we move it back half an hour to four?";
        assert_eq!(meeting_source(text, &["Check the clock."]).0, text);
        let (_, source) = hy_prompt(&Request {
            text: "Quarter past eight.".into(),
            terminology: vec![("quarter".into(), "쿼터".into())],
            ..Default::default()
        })
        .unwrap();
        assert_eq!(source, "[Source Text]\nQuarter past eight.");
    }
}
