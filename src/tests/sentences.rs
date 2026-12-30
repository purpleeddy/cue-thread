use super::*;

fn piece(id: u64, start: i64, end: i64, final_input: bool, text: &str) -> Piece {
    Piece {
        id,
        start_ms: start,
        end_ms: end,
        finality: Finality::from_asr(final_input),
        text: text.into(),
    }
}

#[test]
fn only_a_later_decode_can_confirm_an_unpunctuated_korean_draft_once() {
    let now = Instant::now();
    for (english, text, agrees) in [
        (true, "다음 질문을 시작하겠습니다", true),
        (false, "다음 질문을 시작하겠습니다", false),
        (true, "다음 질문을 시작하겠습니다.", false),
        (true, "We will begin the questions", false),
    ] {
        let mut a = SentenceAssembler {
            english_target: english,
            ..Default::default()
        };
        for (end, publish) in [(1000, true), (1000, false), (2000, agrees), (3000, false)] {
            let draft = piece(1, 0, end, false, text);
            let output = a.push(draft.clone(), now);
            assert_eq!(output.first(), publish.then_some(&draft), "{text} at {end}");
        }
        let final_line = a.push(piece(1, 0, 3500, true, text), now);
        assert_eq!(final_line[0].finality, Finality::Confirmed);
    }
}

#[test]
fn hidden_korean_retractions_invalidate_even_a_verbatim_prefix() {
    let now = Instant::now();
    let sentence = "지금 서버를 시작하겠습니다";
    for (tail, retracted) in [
        ("다음 문서를", false),
        ("아니 문서를", true),
        ("정정 문서를", true),
    ] {
        let mut a = SentenceAssembler {
            english_target: true,
            ..Default::default()
        };
        for end in [1000, 2000] {
            assert_eq!(a.push(piece(1, 0, end, false, sentence), now).len(), 1);
        }
        let growth = format!("{sentence} {tail}");
        assert!(a.push(piece(1, 0, 3000, false, &growth), now).is_empty());
        assert_eq!(a.invalidated_preview(), retracted.then_some(1), "{tail}");
    }
}

#[test]
fn pauses_apply_to_the_published_tail_only_even_after_a_join() {
    let now = Instant::now();
    let mut assembler = SentenceAssembler::default();
    assert!(
        assembler
            .push(piece(1, 0, 500, true, "My name is."), now)
            .is_empty()
    );
    assert_eq!(assembler.preview_id(1), None);
    assert_eq!(
        assembler.push(piece(2, 550, 900, false, "Teresa."), now)[0].id,
        1
    );
    assert_eq!(assembler.preview_id(1), None);
    assert_eq!(assembler.preview_id(2), Some(1));
    assert!(
        assembler
            .push(piece(2, 550, 1_100, false, "Teresa and."), now)
            .is_empty()
    );
    assert_eq!(assembler.preview_id(2), None);
    assembler.push(piece(2, 550, 1_400, true, "Teresa."), now);
    assert_eq!(assembler.preview_id(2), None);
}

#[test]
fn withdraw_only_cancels_the_current_draft_and_never_revives_it_on_flush() {
    let now = Instant::now();
    let mut assembler = SentenceAssembler::default();
    let confirmed = piece(1, 0, 500, true, "First sentence.");
    assert_eq!(assembler.push(confirmed.clone(), now), [confirmed]);
    let draft = piece(2, 600, 900, false, "Rejected draft.");
    assert_eq!(assembler.push(draft.clone(), now), [draft]);
    assert!(assembler.withdraw(1).is_none());
    assert!(assembler.withdraw(3).is_none());
    let withdrawn = assembler.withdraw(2).unwrap();
    assert_eq!(withdrawn.id, 2);
    assert!(withdrawn.replacement.is_none());
    assert!(assembler.withdraw(2).is_none());
    assert!(assembler.flush().is_none());
    assert_eq!(assembler.history.len(), 1);
    assert_eq!(assembler.history[0].id, 1);
}

#[test]
fn withdraw_restores_confirmed_prefix_without_committing_an_unconfirmed_prefix() {
    let now = Instant::now();
    for confirmed in [true, false] {
        let mut assembler = SentenceAssembler::default();
        let prefix = piece(1, 0, 500, confirmed, "My name is.");
        assert!(assembler.push(prefix.clone(), now).is_empty());
        if confirmed {
            assert!(assembler.withdraw(1).is_none());
        }
        assert_eq!(
            assembler.push(piece(2, 550, 900, false, "Teresa"), now),
            [piece(1, 0, 900, false, "My name is Teresa")]
        );
        let withdrawn = assembler.withdraw(2).unwrap();
        assert_eq!(withdrawn.id, 1);
        assert_eq!(withdrawn.replacement, confirmed.then_some(prefix));
        if !confirmed {
            assert!(assembler.withdraw(1).is_some());
        }
        assert!(assembler.flush().is_none());
    }
}

#[test]
fn slow_preview_waits_for_the_complete_transcript() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    assembler.push(piece(1, 0, 1000, false, "The train leaves."), now);
    let later = now + Duration::from_secs(5);
    assert!(assembler.flush_due(later).is_none());
    let final_piece = piece(1, 0, 3500, true, "The train leaves at eight.");
    assert_eq!(assembler.push(final_piece.clone(), later), [final_piece]);
    assert!(assembler.flush().is_none());
}

#[test]
fn unchanged_words_across_a_long_pause_do_not_commit_a_partial_voice_sample() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    let phrase = "I know the options.";
    assembler.push(piece(1, 0, 1500, false, phrase), now);
    assert!(
        assembler
            .push(
                piece(1, 0, 3000, false, phrase),
                now + Duration::from_millis(1500)
            )
            .is_empty()
    );
    assert!(assembler.flush_due(now + COMPLEMENT_WAIT).is_none());
    let update = piece(1, 0, 4000, false, "I know the options. Yes.");
    assert_eq!(
        assembler.push(update.clone(), now + Duration::from_millis(2500)),
        [update]
    );
    let final_turn = piece(1, 0, 4800, true, "I know the options. Yes, yes.");
    assert_eq!(
        assembler.push(final_turn.clone(), now + Duration::from_secs(3)),
        [final_turn]
    );
}

#[test]
fn my_name_is_waits_for_teresa_under_the_original_id() {
    // Synthetic ASR events using the user's reported words, not an audio replay.
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    assert!(
        assembler
            .push(piece(1, 33_000, 34_500, false, "My name is"), now)
            .is_empty()
    );
    assert!(
        assembler
            .push(piece(1, 33_000, 34_500, true, "My name is"), now)
            .is_empty()
    );
    let joined = assembler.push(
        piece(2, 35_000, 35_300, true, "Teresa"),
        now + Duration::from_millis(700),
    );
    assert_eq!(
        joined,
        [piece(1, 33_000, 35_300, true, "My name is Teresa.")]
    );
    assert!(assembler.flush_due(now + Duration::from_secs(10)).is_none());
}

#[test]
fn a_new_tail_id_updates_the_same_outer_sentence_until_final() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    assembler.push(piece(1, 0, 500, true, "My name is."), now);
    let partial = assembler.push(piece(2, 550, 700, false, "Ter"), now);
    assert_eq!(partial[0].id, 1);
    assert_eq!(partial[0].text, "My name is Ter");
    let complete = assembler.push(piece(2, 550, 900, true, "Teresa"), now);
    assert_eq!(complete, [piece(1, 0, 900, true, "My name is Teresa.")]);
    assert!(
        assembler
            .push(piece(2, 550, 950, false, "Ter"), now)
            .is_empty()
    );
    assert!(
        assembler
            .push(piece(2, 550, 900, true, "Teresa"), now)
            .is_empty()
    );
    assert!(
        assembler
            .push(piece(2, 550, 700, true, "Terri"), now)
            .is_empty()
    );
}

#[test]
fn unrelated_short_sentences_and_overlaps_do_not_join() {
    for independent in [
        "I agree.",
        "This is fine.",
        "Hello.",
        "Stop.",
        "Teresa arrived.",
        "The video ended.",
        "I'm fine.",
        "It’s fine.",
    ] {
        let mut assembler = SentenceAssembler::default();
        let now = Instant::now();
        assembler.push(piece(1, 0, 900, true, "My name is"), now);
        let output = assembler.push(piece(2, 850, 1200, true, independent), now);
        assert_eq!(output.len(), 2, "{independent}");
        assert_eq!(output[0].text, "My name is");
        assert_eq!(output[1].id, 2);
        assert_eq!(output[1].text, independent);
    }
}

#[test]
fn an_incomplete_final_has_a_deadline_and_delayed_names_stay_separate() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    assembler.push(piece(1, 0, 500, true, "My name is"), now);
    assert!(
        assembler
            .flush_due(now + COMPLEMENT_WAIT - Duration::from_millis(1))
            .is_none()
    );
    assert_eq!(
        assembler.flush_due(now + COMPLEMENT_WAIT).unwrap().text,
        "My name is"
    );
    assert!(assembler.flush_due(now + Duration::from_secs(5)).is_none());
    let later = assembler.push(
        piece(2, 700, 1000, true, "Teresa"),
        now + Duration::from_secs(2),
    );
    assert_eq!(later, [piece(2, 700, 1000, true, "Teresa.")]);
    assert!(
        assembler
            .push(piece(1, 0, 500, true, "My name is"), now)
            .is_empty()
    );
}

#[test]
fn timestamp_distance_is_required_even_before_the_wall_clock_deadline() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    assembler.push(piece(1, 0, 500, true, "My name is"), now);
    let output = assembler.push(piece(2, 5000, 5500, true, "Teresa"), now);
    assert_eq!(output.len(), 2);
    assert_eq!(output[1].id, 2);
}

#[test]
fn complete_clauses_keep_streaming_and_their_final_is_not_duplicated() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    let first = assembler.push(piece(7, 0, 500, false, "This is a story"), now);
    assert_eq!(first, [piece(7, 0, 500, false, "This is a story")]);
    let growing = assembler.push(piece(7, 0, 900, false, "This is a story about Teresa"), now);
    assert_eq!(growing[0].text, "This is a story about Teresa");
    let final_piece = piece(7, 0, 1100, true, "This is a story about Teresa.");
    assert_eq!(
        assembler.push(final_piece.clone(), now).as_slice(),
        std::slice::from_ref(&final_piece)
    );
    assert!(assembler.push(final_piece, now).is_empty());
    assert!(assembler.flush().is_none());
}

#[test]
fn opening_preview_is_reversible_and_never_changes_the_confirmed_text() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    assert_eq!(
        assembler.push(piece(9, 0, 1200, false, "Look at the map of the."), now),
        [piece(9, 0, 1200, false, "Look at the map")]
    );
    // Subsequent unfinished results must not trigger repeated draft translations.
    for confirmed in [false, true] {
        assert!(
            assembler
                .push(
                    piece(9, 0, 1700, confirmed, "Look at the map of the city and."),
                    now
                )
                .is_empty()
        );
    }
    let update = assembler.push(piece(10, 1750, 2200, true, "find the airport."), now);
    assert_eq!(
        update,
        [piece(
            9,
            0,
            2200,
            true,
            "Look at the map of the city and find the airport."
        )]
    );
    assert!(assembler.flush().is_none());

    assert_eq!(
        assembler.push(piece(11, 2250, 2850, false, "We're ready for"), now),
        [piece(11, 2250, 2850, false, "We're ready")]
    );
    assert!(assembler.withdraw(11).unwrap().replacement.is_none());
    assert!(assembler.flush().is_none());
}

#[test]
fn incomplete_names_amounts_and_qualifiers_are_not_opening_previews() {
    for text in [
        "My name is",
        "The amount due is",
        "We have a ton",
        "Look at",
        "It is more than",
        "Never ship without the",
        "We cannot proceed unless",
        "The meeting might",
        "The support team must",
        "I think we have a",
    ] {
        let mut assembler = SentenceAssembler::default();
        let now = Instant::now();
        assert!(
            assembler
                .push(piece(1, 0, 1000, false, text), now)
                .is_empty(),
            "{text}"
        );
        let mut local = piece(1, 0, 1000, true, text);
        local.finality = Finality::LocalOnly;
        assert_eq!(assembler.flush().unwrap(), local);
    }
}

#[test]
fn prepositions_and_conjunctions_wait_but_stopping_can_flush() {
    for text in [
        "I went to",
        "This is the",
        "I stayed because",
        "The author of",
        "A woman whose",
        "I agree but",
    ] {
        let mut assembler = SentenceAssembler::default();
        let now = Instant::now();
        assert!(
            assembler.push(piece(1, 0, 500, true, text), now).is_empty(),
            "{text}"
        );
        assert_eq!(assembler.flush().unwrap().text, text);
        assert!(assembler.flush().is_none());
    }
}

#[test]
fn finalized_direct_questions_get_a_question_mark() {
    for input in [
        "Where are you",
        "Where is the file.",
        "What is your name.",
        "What is the time.",
        "Why is the sky blue.",
        "How old are you.",
        "How many people are coming.",
        "Which model is better.",
        "Who knows the answer.",
        "What happened.",
        "What do you do.",
        "What can we do.",
        "Who are you talking to.",
        "Can you help me.",
        "Is it ready.",
        "Is the server online.",
        "Is Alice a doctor.",
        "Are the tests passing.",
        "Do the models work.",
        "Did Alice call.",
        "Have you seen the file.",
        "The tests passed, didn't they.",
        "It is ready isn't it.",
        "You can see it, right.",
        "I have a question. Where is the file.",
    ] {
        let mut assembler = SentenceAssembler::default();
        let output = assembler.push(piece(1, 0, 1000, true, input), Instant::now());
        assert_eq!(output.len(), 1, "{input}");
        assert_eq!(output[0].text, with_question_mark(input), "{input}");
    }
}

#[test]
fn declarations_commands_fragments_and_uncertain_tails_are_not_questions() {
    for input in [
        "What we want to search for is not quite agreed on.",
        "What we need is clear.",
        "What the model is doing is clear.",
        "What is needed is more time.",
        "I wonder when the meeting starts.",
        "We need to know if you",
        "Do not use this.",
        "Do not run the tests.",
        "Don't run and check the logs.",
        "Do the dishes tonight.",
        "Do the homework today.",
        "Do the work right.",
        "Have fun.",
        "Have the forms printed.",
        "Can you",
        "Could you tell me where",
        "Where did",
        "What did you",
        "Where are you t",
        "Who ready",
        "Is the new model",
        "Are you ready...",
        "Are you ready…",
        "Are you ready!",
        "The system works right.",
        "Right, right.",
        "You finished the work.",
        "Where are you? I am here.",
    ] {
        assert!(!direct_question(input), "{input}");
        let mut assembler = SentenceAssembler::default();
        let mut output = assembler.push(piece(1, 0, 1000, true, input), Instant::now());
        output.extend(assembler.flush());
        assert_eq!(output.len(), 1, "{input}");
        assert!(!has_question_ending(&output[0].text), "{input}");
    }
}

#[test]
fn inferred_question_punctuation_waits_for_final_input() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    let partial = assembler.push(piece(1, 0, 500, false, "Where is the file"), now);
    assert_eq!(partial, [piece(1, 0, 500, false, "Where is the file")]);
    let final_piece = assembler.push(piece(1, 0, 1000, true, "Where is the file."), now);
    assert_eq!(final_piece, [piece(1, 0, 1000, true, "Where is the file?")]);
    assert!(
        assembler
            .push(piece(1, 0, 1000, true, "Where is the file?"), now)
            .is_empty()
    );
}

#[test]
fn explicit_short_questions_are_complete_and_never_absorb_a_reply() {
    for input in ["Who?", "What?", "Why?", "How?", "Who?\"", "What?”"] {
        let mut assembler = SentenceAssembler::default();
        let now = Instant::now();
        assert_eq!(
            assembler.push(piece(1, 0, 500, true, input), now)[0].text,
            input
        );
        assert_eq!(
            assembler.push(piece(2, 600, 900, true, "Teresa."), now),
            [piece(2, 600, 900, true, "Teresa.")]
        );
    }
}

#[test]
fn final_punctuation_only_corrections_update_the_original_id() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    assembler.push(piece(4, 0, 1000, true, "You finished."), now);
    let corrected = assembler.push(piece(4, 0, 1000, true, "You finished?"), now);
    assert_eq!(corrected, [piece(4, 0, 1000, true, "You finished?")]);
    assert!(
        assembler
            .push(piece(4, 0, 1000, true, "You finished?"), now)
            .is_empty()
    );
    assert!(
        assembler
            .push(piece(4, 0, 1000, true, "You finished."), now)
            .is_empty()
    );
    assert!(
        assembler
            .push(piece(4, 0, 1000, false, "You finished."), now)
            .is_empty()
    );
}

#[test]
fn question_punctuation_stays_inside_closing_quotes_without_duplicates() {
    for (input, expected) in [
        ("\"Where are you.\"", "\"Where are you?\""),
        ("“Can you help me.”", "“Can you help me?”"),
        ("Where are you?\"", "Where are you?\""),
        ("Really?!”", "Really?!”"),
        ("괜찮나요。”", "괜찮나요?”"),
        ("괜찮나요!”", "괜찮나요!?”"),
        ("괜찮나요…", "괜찮나요…?"),
    ] {
        assert_eq!(with_question_mark(input), expected);
    }
    let mut assembler = SentenceAssembler::default();
    assert_eq!(
        assembler.push(
            piece(1, 0, 1000, true, "\"Where are you.\""),
            Instant::now()
        )[0]
        .text,
        "\"Where are you?\""
    );
    assert_eq!(
        assembler.push(
            piece(2, 1100, 2000, true, "“This is ready.”"),
            Instant::now()
        )[0]
        .text,
        "“This is ready.”"
    );
}

#[test]
fn long_multi_sentence_turn_cannot_absorb_another_window() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    let first = piece(1, 0, 10500, true, "We have discussed this. My name is");
    assert!(assembler.push(first, now).is_empty());
    let next = piece(2, 10500, 12600, true, "Teresa.");
    let output = assembler.push(next, now);
    assert_eq!(output.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 2]);
    assert!(output.iter().all(|p| p.finality.is_final()));
}

#[test]
fn a_long_chain_closes_at_a_confirmed_conjunction_without_losing_words() {
    let now = Instant::now();
    let mut assembler = SentenceAssembler::default();
    assert!(
        assembler
            .push(piece(1, 0, 6_000, true, "Today we discussed the."), now)
            .is_empty()
    );
    let mut continuation = piece(2, 6_100, 12_000, false, "new schedule and.");
    assert_eq!(
        assembler.push(continuation.clone(), now),
        [piece(
            1,
            0,
            12_000,
            false,
            "Today we discussed the new schedule"
        )]
    );
    continuation.finality = Finality::Confirmed;
    let first = assembler.push(continuation.clone(), now);
    assert_eq!(
        first,
        [piece(
            1,
            0,
            12_000,
            true,
            "Today we discussed the new schedule and."
        )]
    );
    assert!(assembler.push(continuation, now).is_empty());
    let next = piece(3, 12_000, 14_000, true, "the launch budget.");
    assert_eq!(assembler.push(next.clone(), now), [next]);
    assert!(assembler.flush().is_none());
}

#[test]
fn short_chains_and_required_complements_still_join() {
    for (end, middle, last) in [
        (11_999, "schedule and.", "budget."),
        (12_300, "schedule for.", "tomorrow."),
        (14_000, "schedule without.", "approval."),
    ] {
        let now = Instant::now();
        let mut assembler = SentenceAssembler::default();
        assert!(
            assembler
                .push(piece(1, 0, 6_000, true, "Review the."), now)
                .is_empty()
        );
        assert!(
            assembler
                .push(piece(2, 6_000, end, true, middle), now)
                .is_empty()
        );
        let result = assembler.push(piece(3, end, end + 1_000, true, last), now);
        let text = format!("Review the {} {last}", middle.trim_end_matches('.'));
        assert_eq!(result, [piece(1, 0, end + 1_000, true, &text)]);
    }
}

#[test]
fn quantity_fragments_only_wait_for_a_matching_continuation() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    assembler.push(piece(1, 0, 1200, true, "We have a ton."), now);
    let mut updates = assembler.push(piece(2, 1250, 1900, true, "Of questions."), now);
    updates.extend(assembler.flush());
    assert_eq!(
        updates.last().unwrap().text.to_lowercase(),
        "we have a ton of questions."
    );
    assert!(!needs_complement("It weighs a ton."));
    assert!(turn_restart("We have a ton.", "Next topic.", 100));
    assert!(turn_restart("We have items to get to.", "Ah.", 120));
}

#[test]
fn repeated_condition_can_take_an_adjacent_noun_phrase_but_not_a_reply() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    let first = "No matter where you work, and no matter.";
    assert!(
        assembler
            .push(piece(1, 0, 2900, true, first), now)
            .is_empty()
    );
    assembler.push(piece(2, 2900, 3300, false, "Your."), now);
    let output = assembler.push(piece(2, 2900, 4100, true, "Your schedule."), now);
    assert_eq!(output.len(), 1);
    assert_eq!(output[0].id, 1);
    assert_eq!(
        output[0].text.to_lowercase(),
        "no matter where you work, and no matter your schedule."
    );
    assert!(!needs_complement("No matter."));
    assert!(!needs_complement("It is of no matter."));
    assert!(turn_restart(first, "Okay.", 0));
    assert!(turn_restart(first, "Your turn.", 500));
}

#[test]
fn a_paused_reply_has_its_own_id_even_if_the_draft_changes() {
    let mut assembler = SentenceAssembler::default();
    let now = Instant::now();
    assembler.push(piece(1, 0, 1200, true, "We planned to finish, but."), now);
    assembler.push(piece(2, 1500, 1840, false, "Yeah."), now);
    let reply = piece(2, 1500, 2900, true, "I had two questions.");
    let mut updates = assembler.push(reply.clone(), now);
    updates.extend(assembler.flush());
    assert_eq!(updates.last(), Some(&reply));
    assert!(!turn_restart(
        "We planned to finish, but.",
        "I paused.",
        100
    ));
    assert!(!turn_restart("My name is.", "Kim.", 750));
}

#[test]
fn identical_audio_gap_can_straddle_the_complement_deadline() {
    let now = Instant::now();
    for (delay_ms, expected_ids) in [(1788, vec![1]), (1802, vec![1, 2])] {
        let mut assembler = SentenceAssembler::default();
        assembler.push(piece(1, 0, 4720, true, "We need a"), now);
        let mut emitted = assembler.push(
            piece(2, 6000, 7500, true, "new plan."),
            now + Duration::from_millis(delay_ms),
        );
        emitted.extend(assembler.flush());
        let ids: Vec<_> = emitted
            .iter()
            .filter(|p| p.finality.is_final())
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, expected_ids);
    }
}

#[test]
fn english_target_waits_for_korean_negative_auxiliary_only_within_the_window() {
    let mut assembler = SentenceAssembler {
        english_target: true,
        ..Default::default()
    };
    let now = Instant::now();
    assert!(
        assembler
            .push(piece(1, 0, 1250, true, "오늘 배포하지."), now)
            .is_empty()
    );
    let output = assembler.push(piece(2, 1350, 2000, true, "마세요."), now);
    assert_eq!(output[0].text, "오늘 배포하지 마세요.");
    assert_eq!(output[0].id, 1);
    assert!(
        assembler
            .push(piece(3, 2010, 2480, true, "준비가 되지"), now)
            .is_empty()
    );
    assert!(assembler.flush_due(now + COMPLEMENT_WAIT).is_some());
}

#[test]
fn english_target_keeps_a_new_korean_turn_separate_after_a_casual_ending() {
    let mut assembler = SentenceAssembler {
        english_target: true,
        ..Default::default()
    };
    let now = Instant::now();
    assembler.push(piece(1, 0, 1250, true, "오늘 배포하지."), now);
    let mut output = assembler.push(piece(2, 1350, 2000, true, "네, 알겠습니다."), now);
    output.extend(assembler.flush());
    assert_eq!(
        output
            .iter()
            .filter(|p| p.finality.is_final())
            .map(|p| p.id)
            .collect::<Vec<_>>(),
        [1, 2]
    );
}

#[test]
fn korean_topic_and_list_keep_one_id_through_drafts() {
    let mut assembler = SentenceAssembler {
        english_target: true,
        ..Default::default()
    };
    let now = Instant::now();
    for (i, text) in ["우리 팀은.", "개발자 및", "기획자와."]
        .into_iter()
        .enumerate()
    {
        let start = i as i64 * 2000;
        let time = now + Duration::from_millis(start as u64);
        let draft = assembler.push(piece(i as u64 + 1, start, start + 500, false, text), time);
        assert!(
            draft
                .iter()
                .all(|p| p.id == 1 && p.finality == Finality::Draft)
        );
        assert!(
            assembler
                .push(
                    piece(i as u64 + 1, start, start + 2000, true, text),
                    time + Duration::from_millis(1500)
                )
                .is_empty()
        );
    }
    let result = assembler.push(
        piece(4, 6000, 7200, true, "일정을 정했습니다."),
        now + Duration::from_millis(6700),
    );
    assert_eq!(
        result,
        [piece(
            1,
            0,
            7200,
            true,
            "우리 팀은 개발자 및 기획자와 일정을 정했습니다."
        )]
    );
}

#[test]
fn korean_particles_do_not_cross_turns_or_affect_legacy() {
    let now = Instant::now();
    for (gap, next) in [
        (0, "네, 맞습니다."),
        (0, "Let's begin."),
        (800, "시작합니다."),
    ] {
        let mut assembler = SentenceAssembler {
            english_target: true,
            ..Default::default()
        };
        assert!(
            assembler
                .push(piece(1, 0, 1000, true, "이번 회의는."), now)
                .is_empty()
        );
        let result = assembler.push(piece(2, 1000 + gap, 2200, true, next), now);
        assert_eq!(result.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 2]);
    }
    for (english_target, text) in [
        (false, "이번 회의는."),
        (true, "이번 회의는?"),
        (true, "빨리 나와."),
        (true, "좋은 결과."),
        (true, "맞습니다. 다음 주제는."),
    ] {
        let mut assembler = SentenceAssembler {
            english_target,
            ..Default::default()
        };
        assert_eq!(assembler.push(piece(1, 0, 1000, true, text), now).len(), 1);
    }
}

#[test]
fn causal_preview_keeps_the_pending_clause_and_waits_for_its_effect() {
    let now = Instant::now();
    let mut s = SentenceAssembler {
        english_target: true,
        ..Default::default()
    };
    let cause = "개발자들이 환경에 익숙했기 때문에.";
    let draft = s.push(piece(1, 0, 1500, false, cause), now);
    assert_eq!(draft.len(), 1);
    assert_eq!(draft[0].finality, Finality::Draft);
    assert!(s.push(piece(1, 0, 1750, true, cause), now).is_empty());
    let full = s.push(piece(2, 1800, 2600, true, "전환했습니다."), now);
    assert_eq!(full[0].id, 1);
    assert_eq!(
        full[0].text,
        "개발자들이 환경에 익숙했기 때문에 전환했습니다."
    );
    assert_eq!(full[0].finality, Finality::Confirmed);
    for text in ["이번 배포를 취소하지.", "서비스가 다시 시작된다면."] {
        let mut s = SentenceAssembler {
            english_target: true,
            ..Default::default()
        };
        assert!(s.push(piece(1, 0, 1600, false, text), now).is_empty());
    }
}

#[test]
fn ambiguous_korean_draft_may_grow_into_a_different_turn() {
    let now = Instant::now();
    for text in [
        "마지막으로 말씀드립니다.",
        "마케팅을 논의합니다.",
        "말씀하세요.",
        "마세요.",
    ] {
        let mut s = SentenceAssembler {
            english_target: true,
            ..Default::default()
        };
        assert!(s.push(piece(1, 0, 1200, true, "배포하지."), now).is_empty());
        assert!(s.push(piece(2, 1300, 1500, false, "마."), now).is_empty());
        let out = s.push(piece(2, 1300, 1930, true, text), now);
        if text == "마세요." {
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].text, "배포하지 마세요.");
        } else {
            assert_eq!(out.len(), 2);
            assert_eq!(out[1].id, 2);
            assert_eq!(out[1].text, text);
        }
    }
}
