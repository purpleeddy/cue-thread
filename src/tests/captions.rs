use super::*;
use crate::translation::translation_review;

#[test]
fn dispatch_timing_separates_the_current_candidate_from_debounce_and_backlog() {
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    let mut c = Captions::default();
    c.ingest(
        1,
        0,
        700,
        false,
        "Good morning everyone.",
        vec![],
        false,
        now,
    );
    assert!(c.next_translation(at(80)).is_none());
    let (work, times) = c
        .next_for_inputs(at(240), [true; 2], false, PreviewPolicy::Adaptive)
        .unwrap();
    assert_eq!(times.candidate_age, Duration::from_millis(240));
    assert_eq!(times.first_candidate_age, times.candidate_age);
    assert_eq!(times.eligible_wait, Duration::from_millis(80));
    assert!(c.translated(&work, Ok("여러분, 안녕하세요.".into())));

    c.ingest(
        1,
        0,
        1200,
        true,
        "Good evening everyone.",
        vec![],
        false,
        at(300),
    );
    let (_, times) = c
        .next_for_inputs(at(320), [false; 2], false, PreviewPolicy::Adaptive)
        .unwrap();
    assert_eq!(times.candidate_age, Duration::from_millis(20));
    assert_eq!(times.first_candidate_age, Duration::from_millis(320));
    assert_eq!(times.eligible_wait, times.candidate_age);
}

#[test]
fn withdraw_removes_only_the_matching_preview_without_dropping_history() {
    let now = Instant::now();
    let mut captions = Captions::default();
    captions.ingest(1, 0, 700, true, "A confirmed sentence.", vec![], false, now);
    captions.ingest(
        2,
        800,
        1800,
        false,
        "A discarded draft.",
        vec![],
        false,
        now,
    );
    captions.navigate(HistoryAction::Pause);
    let withdraw = |id| Withdrawal {
        id,
        replacement: None,
    };
    assert!(!captions.withdraw(InputSource::System, &withdraw(1), now));
    assert!(!captions.withdraw(InputSource::Microphone, &withdraw(2), now));
    assert_eq!(captions.page_anchor, Some(2));
    assert!(captions.withdraw(InputSource::System, &withdraw(2), now));
    assert_eq!(captions.page_anchor, Some(1));
    assert!(!captions.was_evicted(2));
    assert_eq!(captions.dropped, 0);
    assert!(!captions.speaker_identified(2, Stage::Preview, None));
    captions.stop();
    let rows = captions.archive();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].english, "A confirmed sentence.");
}

#[test]
fn withdraw_keeps_the_earlier_capacity_eviction_in_the_archive() {
    let now = Instant::now();
    let mut captions = Captions::default();
    captions.ingest(1, 0, 500, true, "First sentence.", vec![], false, now);
    let last = MAX_CAPTIONS as u64 + 1;
    // Fill the intervening slots directly to exercise just one real eviction.
    captions
        .entries
        .extend((2..last).map(|id| Caption::draft(InputSource::System, id, 600, 700, false, now)));
    captions.ingest(last, 800, 900, false, "Rejected.", vec![], false, now);
    assert!(captions.was_evicted(1));
    let withdrawal = Withdrawal {
        id: last,
        replacement: None,
    };
    assert!(captions.withdraw(InputSource::System, &withdrawal, now));
    assert_eq!(captions.evicted, 1);
    assert_eq!(captions.dropped, 1);
    assert!(!captions.was_evicted(last));
    assert_eq!(captions.evicted_archive[0].english, "First sentence.");
}

#[test]
fn draft_and_evicted_rows_never_archive_a_superseded_number() {
    let mut captions = Captions::default();
    let now = Instant::now();
    let ready = now + PREVIEW_INTERVAL;
    captions.ingest(1, 0, 1000, false, "It was 15.", vec![], false, now);
    let draft = captions.next_translation(ready).unwrap();
    assert!(captions.translated(&draft, Ok("15였습니다.".into())));
    assert!(captions.archive()[0].korean.is_empty());

    captions.ingest(1, 0, 1200, true, "It was 50.", vec![], false, ready);
    assert!(captions.views()[0].korean.is_empty());
    assert!(captions.views()[0].clear_translation);
    let last = MAX_CAPTIONS as u64 + 1;
    captions.entries.extend(
        (2..last).map(|id| Caption::draft(InputSource::System, id, 1300, 1500, false, ready)),
    );
    captions.ingest(last, 1600, 2000, false, "Next.", vec![], false, ready);
    assert!(captions.was_evicted(1));
    assert_eq!(captions.translation_omitted, 1);
    let rows = captions.archive();
    assert_eq!(rows[0].english, "It was 50.");
    assert!(rows[0].korean.is_empty());
    assert!(rows[0].status == CaptionStatus::Untranslated);
}

#[test]
fn withdraw_discards_preview_translation_and_late_results_on_prefix_restore() {
    let now = Instant::now();
    let mut captions = Captions::default();
    captions.ingest(1, 0, 2_500, false, "My name is Teresa.", vec![], false, now);
    captions.queue_speaker(1, Stage::Preview, || true);
    let preview = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
    assert!(captions.translated(&preview, Ok("제 이름은 테레사입니다.".into())));
    let row = |captions: &Captions| serde_json::json!(captions.history_page().0[0]);
    assert!(row(&captions).get("clear_translation").is_none());
    let replacement = crate::sentences::Piece {
        id: 1,
        start_ms: 0,
        end_ms: 700,
        finality: crate::sentences::Finality::Confirmed,
        text: "My name is.".into(),
    };
    let withdrawal = Withdrawal {
        id: 1,
        replacement: Some(replacement),
    };
    assert!(captions.withdraw(InputSource::System, &withdrawal, now));
    captions.ingest(1, 0, 700, true, "My name is.", vec![], false, now);
    assert!(!captions.speaker_identified(1, Stage::Preview, None));
    let current = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
    assert!(current.revision > preview.revision);
    assert!(!captions.translated(&preview, Ok("제 이름은 테레사입니다.".into())));
    assert!(captions.views()[0].korean.is_empty());
    assert_eq!(captions.evaluation_pending(), (1, 0));
    assert_eq!(row(&captions)["clear_translation"], true);
    assert!(captions.translated(&current, Err("연결 실패".into())));
    assert_eq!(row(&captions)["clear_translation"], true);
    captions.retry_failed_translations();
    let retry = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
    assert!(captions.translated(&retry, Ok("제 이름은.".into())));
    assert!(row(&captions).get("clear_translation").is_none());
    assert_eq!(row(&captions)["korean"], "제 이름은.");
    assert_eq!(captions.evaluation_pending(), (0, 0));
}

#[test]
fn a_live_caption_gets_a_provisional_profile_without_replacing_its_input() {
    let mut captions = Captions::default();
    let now = Instant::now();
    for source in InputSource::ALL {
        captions.ingest_from(
            source,
            source.index() as u64 + 1,
            0,
            4_000,
            false,
            "The train will leave from",
            Vec::new(),
            false,
            now,
        );
    }
    let profile = Profile {
        id: "one".into(),
        name: "첫 화자".into(),
        avatar: 0,
        color: 0,
    };
    let spans = [crate::speakers::SpeechSpan {
        start_ms: 100,
        end_ms: 1_300,
        profile,
    }];
    captions.apply_speaker_timeline(InputSource::System, 0, 0, 1_300, &spans);
    assert_eq!(
        captions.entries[0]
            .speaker
            .as_ref()
            .map(|profile| profile.id.as_str()),
        Some("one")
    );
    assert!(captions.entries[1].speaker.is_none());
    assert!(captions.archive().iter().all(|c| c.speaker.is_none()));
}

#[test]
fn a_burst_of_confirmed_utterances_keeps_every_translation() {
    let mut captions = Captions::default();
    let now = Instant::now();
    let count = MAX_PENDING * 3;
    for index in 0..count {
        let start = index as i64 * 600;
        captions.ingest(
            index as u64 + 1,
            start,
            start + 500,
            true,
            &format!("We confirmed a different case numbered {index}."),
            Vec::new(),
            false,
            now,
        );
    }
    for index in 0..count {
        let work = captions
            .next_translation(now + Duration::from_secs(1))
            .unwrap();
        assert_eq!(work.id, index as u64 + 1);
        assert!(captions.translated(&work, Ok(format!("사례 {index}를 확인했습니다."))));
    }
    assert!(
        captions
            .next_translation(now + Duration::from_secs(1))
            .is_none()
    );
    assert_eq!(captions.translation_omitted, 0);
}

#[test]
fn an_idle_translation_queue_resumes_for_new_delayed_and_retried_work() {
    let now = Instant::now();
    let mut captions = Captions::default();
    assert!(captions.next_translation(now).is_none());
    assert_eq!(captions.translation_start, captions.entries.len());

    let english = "Where is the file?";
    captions.ingest(1, 0, 2_000, false, english, vec![], false, now);
    let ready = now + PREVIEW_INTERVAL;
    assert!(captions.next_translation(now).is_none());
    assert!(
        captions
            .next_translation_with_previews(ready, false, false)
            .is_none()
    );
    let preview = captions.next_translation(ready).unwrap();
    captions.ingest(1, 0, 2_000, true, english, vec![], false, ready);
    assert!(captions.next_translation(ready).is_none());
    assert_eq!(captions.translation_start, captions.entries.len());

    assert!(captions.translated(&preview, Err("일시적인 오류".into())));
    let final_work = captions.next_translation(ready).unwrap();
    assert!(final_work.is_final);
    assert!(captions.translated(&final_work, Err("일시적인 오류".into())));
    assert!(captions.next_translation(ready).is_none());
    assert_eq!(captions.translation_start, captions.entries.len());
    captions.retry_failed_translations();
    assert!(captions.next_translation(ready).unwrap().is_final);
}

#[test]
fn speaker_backfill_requires_earlier_confirmed_matches() {
    let source = InputSource::System;
    let mut captions = Captions::default();
    let now = Instant::now();
    let profile = |id: &str| Profile {
        id: id.into(),
        name: id.into(),
        avatar: 0,
        color: 0,
    };
    let mut spans = Vec::new();
    for id in 1..=6 {
        let start = (id as i64 - 1) * 3_000;
        let end = start + 1_600;
        captions.ingest_from(
            source,
            id,
            start,
            end,
            true,
            "A complete sentence.",
            Vec::new(),
            false,
            now,
        );
        captions.queue_speaker(id, Stage::Final, || true);
        if id != 4 {
            let direct = match id {
                2 | 3 => Some(profile("first")),
                5 => Some(profile("other")),
                _ => None,
            };
            assert!(captions.speaker_identified(id, Stage::Final, direct));
        }
        spans.push(crate::speakers::SpeechSpan {
            start_ms: start,
            end_ms: end,
            profile: profile("track"),
        });
    }
    captions.fill_missing_speakers(source, 0, 20_000, &spans);
    assert!(captions.entries[3].speaker.is_none());
    assert!(captions.speaker_identified(4, Stage::Final, None));
    captions.fill_missing_speakers(source, 0, 20_000, &spans);
    let labels: Vec<_> = captions
        .entries
        .iter()
        .map(|entry| entry.speaker.as_ref().map(|profile| profile.id.as_str()))
        .collect();
    assert_eq!(
        labels,
        [
            None,
            Some("first"),
            Some("first"),
            Some("first"),
            Some("other"),
            None
        ]
    );
    assert!(captions.entries[3].speaker_filled);
}

#[test]
fn capture_backlog_defers_previews_without_discarding_them() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        1,
        0,
        800,
        false,
        "The blue train is ready, and",
        Vec::new(),
        false,
        now,
    );
    captions.ingest(
        2,
        1_000,
        2_000,
        true,
        "The guard closed the gate.",
        Vec::new(),
        false,
        now,
    );
    let time = now + Duration::from_secs(1);
    let final_work = captions
        .next_translation_with_previews(time, false, false)
        .unwrap();
    assert_eq!(final_work.id, 2);
    assert!(
        captions
            .next_translation_with_previews(time, false, false)
            .is_none()
    );
    assert_eq!(
        captions
            .next_translation_with_previews(time, true, false)
            .unwrap()
            .id,
        1
    );
}

#[test]
fn a_fluent_translation_with_a_changed_quantity_requires_review() {
    let english = "Show the 8 cards.";
    assert!(translation_review(english, "카드 7장을 보여 주세요.").is_some());
}

#[test]
fn older_history_keeps_its_anchor_while_live_captions_arrive() {
    let mut captions = Captions::default();
    let now = Instant::now();
    for id in 1..=360 {
        captions.ingest(
            id,
            id as i64 * 1000,
            id as i64 * 1000 + 700,
            true,
            "A spoken sentence.",
            vec![],
            false,
            now,
        );
    }
    let (latest, meta) = captions.history_page();
    assert_eq!(latest.first().unwrap().id, "241");
    assert_eq!(meta.older_count, 240);
    for _ in 0..4 {
        captions.navigate(HistoryAction::Older);
    }
    let (older, meta) = captions.history_page();
    assert_eq!(older.first().unwrap().id, "1");
    assert_eq!(meta.newer_count, 240);
    captions.ingest(
        361,
        361_000,
        361_700,
        true,
        "A spoken sentence.",
        vec![],
        false,
        now,
    );
    let (older, meta) = captions.history_page();
    assert_eq!(older.last().unwrap().id, "120");
    assert_eq!(meta.newer_count, 241);
    captions.navigate(HistoryAction::Newer);
    assert_eq!(captions.history_page().0.last().unwrap().id, "180");
    captions.navigate(HistoryAction::Latest);
    assert_eq!(captions.history_page().0.last().unwrap().id, "361");
    assert_eq!(captions.history_page().1.evicted, 0);
}

#[test]
fn history_pages_match_time_order_for_interleaved_inputs() {
    let mut captions = Captions::default();
    let now = Instant::now();
    for id in 1..=320 {
        let source = if id % 2 == 0 {
            InputSource::Microphone
        } else {
            InputSource::System
        };
        let at = ((id * 79) % 160) as i64 * 1000;
        captions.ingest_from(
            source,
            id,
            at,
            at + 750,
            true,
            "A complete statement.",
            Vec::new(),
            false,
            now,
        );
    }
    for action in [
        HistoryAction::Latest,
        HistoryAction::Pause,
        HistoryAction::Older,
        HistoryAction::Older,
        HistoryAction::Newer,
    ] {
        captions.navigate(action);
        let mut all: Vec<_> = captions.entries.iter().collect();
        all.sort_unstable_by_key(|row| (row.start_ms, row.id));
        let end = captions.page_anchor.map_or(all.len(), |id| {
            all.iter().position(|row| row.id == id).unwrap() + 1
        });
        let start = end.saturating_sub(HISTORY_PAGE);
        let expected: Vec<_> = all[start..end]
            .iter()
            .map(|caption| caption.id.to_string())
            .collect();
        let (actual, summary) = captions.history_page();
        assert_eq!(
            actual.into_iter().map(|row| row.id).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            (summary.older_count, summary.newer_count),
            (start, all.len() - end)
        );
    }
}

// These are synthetic state-machine events using the reported screenshot words.
// The screenshot gives a 00:24 label, not an ASR event log or reference audio.
const STORY: &str = "This is the story of a young woman who married an older man for security, but unexpectedly found true love";

#[test]
fn late_preview_cannot_label_a_caption_when_the_final_job_was_skipped() {
    let mut captions = Captions::default();
    captions.ingest(1, 0, 4000, false, STORY, vec![], false, Instant::now());
    captions.queue_speaker(1, Stage::Preview, || true);
    let profile = Profile {
        id: "1".into(),
        name: "푸른 고양이".into(),
        avatar: 0,
        color: 1,
    };
    assert!(captions.speaker_identified(1, Stage::Preview, Some(profile.clone())));
    assert!(captions.views()[0].speaker.is_some());
    assert!(captions.archive()[0].speaker.is_none());
    captions.queue_speaker(1, Stage::Final, || false);
    assert!(captions.views()[0].speaker.is_none());
    assert!(!captions.speaker_identified(1, Stage::Preview, Some(profile)));
}

#[test]
fn live_translation_selects_two_turns_from_six_candidates() {
    let now = Instant::now();
    let mut captions = Captions::default();
    let dialogue = [
        "This one is outside the six turn window.",
        "I plugged in the keyboard.",
        "Okay.",
        "One moment.",
        "The computer is ready.",
        "I see.",
        "All right.",
        "The mouse is missing.",
    ];
    for (i, text) in dialogue.iter().enumerate() {
        let start = i as i64 * 1500;
        captions.ingest(
            i as u64 + 1,
            start,
            start + 1200,
            true,
            text,
            vec![],
            false,
            now,
        );
    }
    let last = std::iter::from_fn(|| captions.next_translation(now))
        .find(|w| w.text == dialogue[7])
        .unwrap();
    assert_eq!(last.context.len(), 6);
    let selected = crate::translation::translation_context(
        &last.text,
        &last.context,
        true,
        crate::translation::Experiment::Default,
    );
    assert_eq!(
        selected
            .iter()
            .map(|x| x.english.as_str())
            .collect::<Vec<_>>(),
        [dialogue[1], dialogue[4]]
    );
}

#[test]
fn captions_keep_overlapping_inputs_and_translation_contexts_separate() {
    let mut captions = Captions::default();
    let now = Instant::now();
    let mut add = |source, id, start, end, is_final, text| {
        captions.ingest_from(source, id, start, end, is_final, text, vec![], false, now);
    };
    add(
        InputSource::System,
        1,
        0,
        2300,
        false,
        "It was a wonderful feeling",
    );
    add(InputSource::Microphone, 2, 2000, 2300, true, "feeling.");
    add(
        InputSource::System,
        1,
        0,
        2300,
        true,
        "It was a wonderful feeling.",
    );
    add(
        InputSource::System,
        4,
        2400,
        3600,
        true,
        "The discussion starts now.",
    );
    let views = captions.views();
    assert_eq!(views.len(), 3);
    assert_eq!(views[0].english, "It was a wonderful feeling.");
    assert_eq!(views[1].english, "feeling.");
    assert_eq!(views[1].source, InputSource::Microphone);
    let first = captions.next_translation(now).unwrap();
    assert_eq!(first.id, 1);
    let next = captions.next_translation(now).unwrap();
    assert_eq!(next.id, 4);
    assert_eq!(next.context.len(), 1);
    assert_eq!(next.context[0].english, "It was a wonderful feeling.");
}

#[test]
fn replay_screenshot_words_offer_a_clause_before_the_utterance_finishes() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(24, 24_000, 24_300, true, "feeling.", vec![], false, now);
    captions.ingest(25, 24_400, 30_000, false, STORY, vec![], false, now);
    let fragment = captions
        .next_translation(now + Duration::from_secs(1))
        .unwrap();
    assert_eq!(fragment.text, "feeling.");
    captions.translated(&fragment, Ok("느낌.".into()));
    let clause = captions
        .next_translation(now + Duration::from_secs(1))
        .unwrap();
    assert_eq!(
        clause.text,
        "This is the story of a young woman who married an older man for security,"
    );
    assert_eq!(captions.views().len(), 2);
}

#[test]
fn replay_growing_prefix_survives_repeated_model_round_trips() {
    let mut captions = Captions::default();
    let now = Instant::now();
    for (step, text) in [
        "This is the story of a young woman",
        "This is the story of a young woman who married",
    ]
    .into_iter()
    .enumerate()
    {
        captions.ingest(
            25,
            24_400,
            26_000 + step as i64 * 500,
            false,
            text,
            vec![],
            false,
            now,
        );
    }
    let first = captions
        .next_translation(now + Duration::from_secs(1))
        .unwrap();
    captions.translated(&first, Ok("이것은 한 젊은 여성의 이야기입니다.".into()));
    captions.ingest(
        25,
        24_400,
        27_500,
        false,
        "This is the story of a young woman who married an older man",
        vec![],
        false,
        now,
    );
    let second = captions
        .next_translation(now + Duration::from_secs(2))
        .unwrap();
    captions.ingest(25, 24_400, 30_000, false, STORY, vec![], false, now);
    assert!(captions.translated(
        &second,
        Ok("이것은 결혼한 한 젊은 여성의 이야기입니다.".into())
    ));
    assert_eq!(
        captions.views()[0].korean,
        "이것은 결혼한 한 젊은 여성의 이야기입니다."
    );
}

#[test]
fn replay_matching_final_suffix_preserves_the_same_utterances_prefix() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        24,
        22_000,
        24_300,
        false,
        "It was a wonderful feeling",
        vec![],
        false,
        now,
    );
    captions.ingest(24, 24_000, 24_300, true, "feeling.", vec![], false, now);
    assert_eq!(captions.views().len(), 1);
    assert_eq!(captions.views()[0].english, "It was a wonderful feeling.");
    assert!(captions.views()[0].reason.is_empty());
}

#[test]
fn isolated_fragment_has_a_bounded_wait_and_an_actionable_failure() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(24, 24_000, 24_300, true, "feeling.", vec![], false, now);
    assert!(
        captions
            .next_translation(now + FRAGMENT_GRACE - Duration::from_millis(1))
            .is_none()
    );
    let work = captions.next_translation(now + FRAGMENT_GRACE).unwrap();
    captions.translated(&work, Err("영한 언어팩이 필요합니다.".into()));
    let view = &captions.views()[0];
    assert_eq!(view.english, "feeling.");
    assert!(view.korean.is_empty());
    assert!(view.reason.contains("영한 언어팩"));
    assert!(view.status == CaptionStatus::Untranslated);
    assert!(
        captions
            .next_translation(now + Duration::from_secs(30))
            .is_none()
    );
    captions.retry_failed_translations();
    let retry = captions
        .next_translation(now + Duration::from_secs(30))
        .unwrap();
    captions.translated(&retry, Ok("느낌.".into()));
    assert_eq!(captions.views()[0].korean, "느낌.");
    assert!(captions.views()[0].reason.is_empty());
}

#[test]
fn final_suffix_requires_matching_characters_and_overlapping_audio() {
    for (start, end, fragment) in [(2400, 2700, "feeling."), (2000, 2300, "nothing.")] {
        let mut captions = Captions::default();
        let now = Instant::now();
        captions.ingest(
            1,
            0,
            2300,
            false,
            "It was a wonderful feeling",
            vec![],
            false,
            now,
        );
        captions.ingest(2, start, end, true, fragment, vec![], false, now);
        assert_eq!(captions.views().len(), 2);
        assert_eq!(captions.views()[0].english, "It was a wonderful feeling");
        assert_eq!(captions.views()[1].english, fragment);
    }
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        1,
        0,
        2300,
        false,
        "It was a wonderful feeling",
        vec![],
        false,
        now,
    );
    captions.ingest(2, 2000, 2300, true, "feeling.", vec![], false, now);
    assert_eq!(captions.views().len(), 1);
    assert_eq!(captions.views()[0].english, "It was a wonderful feeling.");
    // A later full-range final independently confirms the retained prefix.
    captions.ingest(
        2,
        0,
        2300,
        true,
        "It was a wonderful feeling.",
        vec![],
        false,
        now,
    );
    assert!(captions.views()[0].reason.is_empty());
}

#[test]
fn a_longer_translation_cannot_regress_to_an_older_prefix() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        1,
        0,
        2000,
        false,
        "The story begins here, as we listen",
        vec![],
        false,
        now,
    );
    let first = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
    captions.translated(&first, Ok("이야기는 여기서 시작합니다.".into()));
    captions.ingest(
        1,
        0,
        3000,
        true,
        "The story begins here, as we listen closely.",
        vec![],
        false,
        now,
    );
    let full = captions
        .next_translation(now + Duration::from_secs(2))
        .unwrap();
    assert_eq!(full.revision, first.revision);
    assert!(captions.source_has_work(&first));
    captions.translated(
        &full,
        Ok("우리가 귀를 기울이며 이야기가 여기서 시작됩니다.".into()),
    );
    assert!(!captions.source_has_work(&first));
    assert!(!captions.translated(&first, Ok("늦은 짧은 결과".into())));
    let mut padded_prefix = first.clone();
    padded_prefix.text.push_str(&"!".repeat(full.text.len()));
    assert!(!captions.source_has_work(&padded_prefix));
    assert!(!captions.translated(&padded_prefix, Ok("문장부호가 긴 짧은 결과".into())));
    assert_eq!(
        captions.views()[0].korean,
        "우리가 귀를 기울이며 이야기가 여기서 시작됩니다."
    );
}

#[test]
fn a_risky_stable_clause_is_checked_while_the_utterance_grows() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        1,
        0,
        1800,
        false,
        "Set the limit to 15, and keep watching",
        vec![],
        true,
        now,
    );
    let (check, _, _) = captions.next_check().unwrap();
    assert_eq!(check.text, "Set the limit to 15,");
    captions.ingest(
        1,
        0,
        2600,
        false,
        "Set the limit to 15, and keep watching for changes",
        vec![],
        true,
        now,
    );
    assert!(captions.checked(&check, Ok("Set the limit to 15, and keep watching".into())));
    assert_eq!(
        captions.views()[0].english,
        "Set the limit to 15, and keep watching for changes"
    );
    let (next, _, _) = captions.next_check().unwrap();
    captions.ingest(
        1,
        0,
        2800,
        true,
        "Set the limit to 50, and keep watching for changes.",
        vec![],
        true,
        now,
    );
    assert!(!captions.checked(&next, Ok("Set the limit to 15, and keep watching".into())));
    let (corrected, _, _) = captions.next_check().unwrap();
    assert!(corrected.text.contains("50"));
}

#[test]
fn withdrawing_failed_previews_reveals_only_unresolved_service_errors() {
    let mut captions = Captions::default();
    let now = Instant::now();
    let ready = now + PREVIEW_INTERVAL;
    for (id, message) in [(1, "첫 오류"), (2, "둘째 오류")] {
        captions.ingest(id, 0, 1000, false, "The file is ready.", vec![], false, now);
        let work = captions.next_translation(ready).unwrap();
        assert!(captions.translated(&work, Err(message.into())));
        assert!(captions.translation_error().unwrap().contains(message));
    }
    let withdrawal = |id| Withdrawal {
        id,
        replacement: None,
    };
    assert!(captions.withdraw(InputSource::System, &withdrawal(2), ready));
    assert!(captions.translation_error().unwrap().contains("첫 오류"));
    assert!(captions.withdraw(InputSource::System, &withdrawal(1), ready));
    assert!(captions.translation_error().is_none());
}

#[test]
fn a_pending_retry_keeps_korean_on_screen_but_excludes_it_from_context() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(1, 0, 1000, true, "It was 15.", vec![], false, now);
    let first = captions.next_translation(now).unwrap();
    assert!(captions.translated(&first, Ok("50이었습니다.".into())));
    assert!(captions.translation_error().is_none());
    captions.ingest(2, 1000, 2000, true, "Is that right?", vec![], false, now);
    captions.retry_failed_translations();
    let second = captions.next_translation(now).unwrap();
    assert_eq!(second.id, 2);
    assert_eq!(second.context[0].english, first.text);
    assert!(second.context[0].korean.is_empty());
    assert_eq!(captions.views()[0].korean, "50이었습니다.");
}

#[test]
fn prefix_growth_does_not_hide_a_translation_backend_failure() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        1,
        0,
        1000,
        false,
        "The story starts here, and continues",
        vec![],
        false,
        now,
    );
    let work = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
    captions.translated(&work, Err("번역 서비스 연결 실패".into()));
    captions.ingest(
        1,
        0,
        2000,
        false,
        "The story starts here, and continues with a young woman",
        vec![],
        false,
        now,
    );
    assert!(captions.views()[0].reason.contains("연결 실패"));
    assert!(
        captions
            .next_translation(now + Duration::from_secs(2))
            .is_none()
    );
    captions.retry_failed_translations();
    assert!(
        captions
            .next_translation(now + Duration::from_secs(2))
            .is_some()
    );
}

#[test]
fn stale_translation_cannot_replace_a_newer_final() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        4,
        100,
        1300,
        false,
        "Set the limit to 15.",
        vec![],
        true,
        now,
    );
    let preview = captions
        .next_translation(now + Duration::from_secs(1))
        .unwrap();
    captions.ingest(
        4,
        100,
        1900,
        true,
        "Set the limit to 50.",
        vec![],
        true,
        now,
    );
    assert!(!captions.translated(&preview, Ok("한도를 15로 설정하세요.".into())));
    let final_work = captions.next_translation(now).unwrap();
    assert!(captions.translated(&final_work, Ok("한도를 50으로 설정하세요.".into())));
    let (check, _, _) = captions.next_check().unwrap();
    assert!(captions.checked(&check, Ok("Set the limit to 15.".into())));
    assert!(captions.views()[0].status == CaptionStatus::Uncertain);
    assert_eq!(captions.views()[0].korean, "한도를 50으로 설정하세요.");
}

#[test]
fn a_scale_conflict_flags_the_source_but_keeps_the_final_translation() {
    let mut captions = Captions::default();
    let now = Instant::now();
    let draft = "Revenue rose to 2 billion 470 million";
    let confirmed = "Revenue rose to 2,470,000,000,000.";
    captions.ingest(1, 0, 3000, false, draft, vec![], false, now);
    captions.ingest(1, 0, 4160, true, confirmed, vec![], false, now);
    let work = captions.next_translation(now).unwrap();
    assert_eq!(work.text, confirmed);
    let translated = "수익은 2,470,000,000,000로 증가했습니다.";
    assert!(captions.translated(&work, Ok(translated.into())));
    let view = &captions.views()[0];
    assert_eq!(view.english, confirmed);
    assert_eq!(view.korean, translated);
    assert!(view.status == CaptionStatus::Uncertain);
    assert!(view.reason.contains("숫자와 단위"));
    let saved = &captions.archive()[0];
    assert_eq!(saved.reason, view.reason);
    assert_eq!(saved.korean, translated);
    assert!(captions.next_check().is_none());
    assert!(captions.next_translation(now).is_none());

    captions.ingest(
        1,
        0,
        4200,
        true,
        "Revenue rose to 2,470,000,000.",
        vec![],
        false,
        now,
    );
    let work = captions.next_translation(now).unwrap();
    assert!(captions.translated(&work, Ok("수익이 2,470,000,000으로 늘었습니다.".into())));
    assert!(captions.views()[0].reason.is_empty());
}

#[test]
fn sign_and_decimal_disagreements_are_visible() {
    assert_eq!(important_numbers("−15, +1,000.25%."), ["-15", "+1000.25"]);
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(1, 0, 800, true, "It was −15.", vec![], false, now);
    let work = captions.next_translation(now).unwrap();
    captions.translated(&work, Ok("15였습니다.".into()));
    assert!(captions.views()[0].status == CaptionStatus::Uncertain);
}

#[test]
fn final_caption_retries_a_failed_draft_once_in_either_order() {
    for arrives_after_final in [false, true] {
        for failure in [
            Err("일시적인 연결 실패".into()),
            Err(crate::translation::SCRIPT_REVIEW.into()),
            Ok("상한을 50으로 두세요.".into()),
        ] {
            let mut captions = Captions::default();
            let now = Instant::now();
            let english = "Keep the limit at 15.";
            captions.ingest(1, 0, 1900, false, english, vec![], false, now);
            let ready = now + PREVIEW_INTERVAL;
            let mut draft = captions.next_translation(ready).unwrap();
            draft.diagnostics.initial_context = crate::translation::translation_context(
                &draft.text,
                &draft.context,
                false,
                crate::translation::Experiment::Default,
            );
            assert!(!draft.is_final);
            if arrives_after_final {
                captions.ingest(1, 0, 2050, true, english, vec![], false, ready);
            }
            assert!(captions.translated(&draft, failure));
            if !arrives_after_final {
                captions.ingest(1, 0, 2050, true, english, vec![], false, ready);
            }
            let final_work = captions.next_translation(ready).unwrap();
            assert!(final_work.is_final);
            assert_eq!(final_work.text, draft.text);
            assert!(captions.translated(&final_work, Ok("상한을 15로 두세요.".into())));
            assert!(captions.views()[0].status == CaptionStatus::Final);
            assert_eq!(
                captions
                    .evaluation_snapshot()
                    .next()
                    .unwrap()
                    .translation_was_final,
                Some(true)
            );
            assert!(
                captions
                    .next_translation(ready + Duration::from_secs(3))
                    .is_none()
            );
        }
    }
}

#[test]
fn a_reused_draft_gains_the_final_question_mark_without_another_call() {
    for arrives_after_final in [false, true] {
        let mut captions = Captions::default();
        let now = Instant::now();
        let english = "Where is the file?";
        captions.ingest(1, 0, 1900, false, english, vec![], false, now);
        let ready = now + PREVIEW_INTERVAL;
        let draft = captions.next_translation(ready).unwrap();
        if arrives_after_final {
            captions.ingest(1, 0, 2050, true, english, vec![], false, ready);
        }
        assert!(captions.translated(&draft, Ok("파일이 어디에 있나요.".into())));
        if !arrives_after_final {
            captions.ingest(1, 0, 2050, true, english, vec![], false, ready);
        }
        assert_eq!(captions.views()[0].korean, "파일이 어디에 있나요?");
        assert_eq!(captions.archive()[0].korean, "파일이 어디에 있나요?");
        assert_eq!(
            captions
                .evaluation_snapshot()
                .next()
                .unwrap()
                .translation_was_final,
            Some(false)
        );
        assert!(
            captions
                .next_translation(ready + Duration::from_secs(3))
                .is_none()
        );
    }
}

#[test]
fn a_low_risk_first_statement_can_start_early_while_its_extensions_wait() {
    let now = Instant::now();
    for (source, ready) in [
        ("We can start today.", true),
        ("We can start.", false),
        ("Can we start today?", false),
        ("We cannot start at 5.", false),
        ("We cannot ship today.", false),
        ("We ship without approval.", false),
        ("We will not start.", false),
        ("We can meet Amanda.", false),
    ] {
        let mut c = Captions::default();
        c.ingest(1, 0, 1000, false, source, vec![], false, now);
        assert!(c.next_translation_with_previews(now, false, true).is_none());
        assert_eq!(
            c.next_translation_with_previews(now, true, true).is_some(),
            ready,
            "{source}"
        );
    }
    for (tail, delayed) in [
        ("We can start today after lunch.", true),
        ("We can start today. Payments are due.", false),
        ("We can start today at 5.", false),
        ("We can start today unless it rains.", false),
        ("We can start today without delay.", false),
        ("We can start today but cannot finish.", false),
        ("We can stop today.", false),
    ] {
        let mut c = Captions::default();
        c.ingest(1, 0, 1000, false, "We can start today.", vec![], false, now);
        let first = c.next_translation_with_previews(now, true, true).unwrap();
        c.translated(&first, Ok("오늘 시작할 수 있습니다.".into()));
        let later = now + PREVIEW_INTERVAL * 2;
        c.ingest(1, 0, 2000, false, tail, vec![], false, later);
        assert_eq!(
            c.next_translation_with_previews(later, true, true)
                .is_none(),
            delayed,
            "{tail}"
        );
        if delayed {
            let next = c
                .next_translation_with_previews(later + PREVIEW_INTERVAL, true, true)
                .unwrap();
            assert_eq!(next.text, tail);
        }
    }
}

#[test]
fn preview_coalescing_preserves_first_translation_and_bounds_small_updates() {
    for finalizes in [false, true] {
        let mut captions = Captions::default();
        let now = Instant::now();
        let first_ready = now + PREVIEW_INTERVAL;
        captions.ingest(
            1,
            0,
            1200,
            false,
            "Moving quickly matters here.",
            vec![],
            false,
            now,
        );
        let first = captions
            .next_translation_with_previews(first_ready, true, true)
            .unwrap();
        captions.translated(&first, Ok("여기서는 빨리 움직이는 것이 중요해요.".into()));
        let next_ready = first_ready + PREVIEW_INTERVAL;
        let next = "Moving quickly matters here. This helps,";
        captions.ingest(1, 0, 1800, false, next, vec![], false, next_ready);
        assert!(
            captions
                .next_translation_with_previews(next_ready, true, true)
                .is_none()
        );
        assert_eq!(
            captions.views()[0].korean,
            "여기서는 빨리 움직이는 것이 중요해요."
        );
        let later = if finalizes {
            captions.ingest(1, 0, 1850, true, next, vec![], false, next_ready);
            next_ready
        } else {
            next_ready + PREVIEW_INTERVAL
        };
        let work = captions
            .next_translation_with_previews(later, true, true)
            .unwrap();
        assert_eq!(work.text, next);
        assert_eq!(work.is_final, finalizes);
    }
}

#[test]
fn asr_corrections_keep_korean_through_failed_replacements_and_retries() {
    for failure in [Err("연결 실패".into()), Ok("  ".into())] {
        let mut captions = Captions::default();
        let now = Instant::now();
        captions.ingest(
            1,
            0,
            1500,
            true,
            "Select the blue folder.",
            vec![],
            false,
            now,
        );
        let first = captions.next_translation(now).unwrap();
        assert!(captions.translated(&first, Ok("파란색 폴더를 선택하세요.".into())));
        captions.ingest(
            1,
            0,
            1500,
            true,
            "Select the gray folder.",
            vec![],
            false,
            now,
        );
        assert_eq!(captions.views()[0].korean, "파란색 폴더를 선택하세요.");
        assert_eq!(captions.entries[0].translated_source, first.text);
        assert!(!captions.views()[0].revised);
        assert!(captions.views()[0].status == CaptionStatus::Translating);
        assert!(captions.archive()[0].korean.is_empty());
        assert!(!captions.translated(&first, Ok("오래된 결과".into())));

        let replacement = captions.next_translation(now).unwrap();
        assert_eq!(replacement.text.len(), first.text.len());
        assert!(captions.translated(&replacement, failure));
        assert_eq!(captions.views()[0].korean, "파란색 폴더를 선택하세요.");
        assert_eq!(captions.entries[0].translated_source, first.text);
        assert!(captions.views()[0].status == CaptionStatus::Untranslated);
        assert!(captions.archive()[0].korean.is_empty());

        captions.retry_failed_translations();
        assert_eq!(captions.views()[0].korean, "파란색 폴더를 선택하세요.");
        assert_eq!(captions.entries[0].translated_source, first.text);
        assert!(!captions.views()[0].revised);
        let retry = captions.next_translation(now).unwrap();
        assert!(!captions.translated(&replacement, Ok("늦게 온 교체 결과".into())));
        assert!(captions.translated(&retry, Ok("회색 폴더를 선택하세요.".into())));
        assert_eq!(captions.views()[0].korean, "회색 폴더를 선택하세요.");
        assert_eq!(captions.entries[0].translated_source, retry.text);
        assert!(captions.views()[0].status == CaptionStatus::Final);
        assert!(captions.views()[0].revised);
        assert_eq!(captions.archive()[0].korean, "회색 폴더를 선택하세요.");
    }
}

#[test]
fn a_corrected_shorter_prefix_can_replace_an_obsolete_longer_translation() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        1,
        0,
        2000,
        false,
        "The young woman married the older man, and felt secure",
        vec![],
        false,
        now,
    );
    let first = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
    captions.translated(
        &first,
        Ok("젊은 여성은 나이 든 남성과 결혼했습니다.".into()),
    );
    captions.ingest(
        1,
        0,
        2500,
        false,
        "The young woman chose another path, and felt hopeful",
        vec![],
        false,
        now,
    );
    assert_eq!(
        captions.views()[0].korean,
        "젊은 여성은 나이 든 남성과 결혼했습니다."
    );
    assert_eq!(captions.entries[0].translated_source, first.text);
    assert!(!captions.views()[0].revised);
    let replacement = captions
        .next_translation(now + PREVIEW_INTERVAL * 2)
        .unwrap();
    assert!(replacement.text.split_whitespace().count() < first.text.split_whitespace().count());
    assert!(captions.source_has_work(&replacement));
    assert!(captions.translated(
        &replacement,
        Ok("젊은 여성은 다른 길을 선택했습니다.".into())
    ));
    assert!(!captions.translated(&first, Ok("늦은 이전 결과".into())));
    assert_eq!(
        captions.views()[0].korean,
        "젊은 여성은 다른 길을 선택했습니다."
    );
    assert!(captions.views()[0].revised);
}

#[test]
fn discarded_shorter_preview_releases_a_restored_final_translation() {
    let mut captions = Captions::default();
    let now = Instant::now();
    let first = "We will review the full configuration, and then we can continue.";
    let shorter = "We will review the full configuration.";
    let restored = "We will review the full configuration, and then we can continue, if needed.";
    let korean = "전체 설정을 검토한 뒤 계속하겠습니다.";
    captions.ingest(1, 0, 2000, false, first, vec![], false, now);
    let initial = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
    assert!(captions.translated(&initial, Ok(korean.into())));

    captions.ingest(1, 0, 2200, false, shorter, vec![], false, now);
    let preview = captions
        .next_translation(now + PREVIEW_INTERVAL * 2)
        .unwrap();
    assert_eq!(preview.text, shorter);
    assert!(captions.source_has_work(&preview));
    captions.ingest(1, 0, 2500, true, restored, vec![], false, now);
    assert!(!captions.source_has_work(&preview));
    assert!(!captions.translated(&preview, Ok("전체 설정을 검토하겠습니다.".into())));
    assert_eq!(captions.views()[0].korean, korean);

    let final_work = captions
        .next_translation(now + PREVIEW_INTERVAL * 3)
        .unwrap();
    assert_eq!(final_work.text, restored);
    assert!(captions.translated(
        &final_work,
        Ok("전체 설정을 검토한 뒤 필요하면 계속하겠습니다.".into())
    ));
    assert_eq!(captions.evaluation_pending().0, 0);
}

#[test]
fn prefix_matching_preserves_signed_values_and_unicode_case() {
    let first = "Send ($20), to Kim at 3.5.";
    let next = "send $20 to kim at 3.5 now";
    assert!(source_prefix(first, next));
    assert!(!source_prefix(first, "send $21 to kim at 3.5 now"));
    assert!(!source_prefix("Use -20", "use 20"));
    assert_eq!(stable_prefix(first, next), "send $20 to kim at 3.5");
    assert_eq!(stable_prefix("say ΟΣ next", "SAY  ΟΣ\tbefore"), "SAY ΟΣ");
}

#[test]
fn canonical_source_corrections_do_not_block_a_shorter_spelling() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        1,
        0,
        1500,
        true,
        "We can start today!!!",
        vec![],
        false,
        now,
    );
    let first = captions.next_translation(now).unwrap();
    captions.translated(&first, Ok("오늘 시작할 수 있습니다.".into()));
    captions.ingest(1, 0, 1500, true, "We can start today.", vec![], false, now);
    assert_eq!(captions.views()[0].korean, "오늘 시작할 수 있습니다.");
    assert!(!captions.views()[0].revised);
    assert!(captions.views()[0].status == CaptionStatus::Translating);
    assert!(!captions.source_has_work(&first));
    let replacement = captions.next_translation(now).unwrap();
    assert!(replacement.text.len() < first.text.len());
    assert!(captions.source_has_work(&replacement));
    assert!(captions.translated(&replacement, Ok("  오늘 시작할 수 있습니다.  ".into())));
    assert_eq!(captions.entries[0].translated_source, replacement.text);
    assert!(!captions.views()[0].revised);
    assert!(captions.views()[0].status == CaptionStatus::Final);
    assert!(!captions.translated(&first, Ok("늦게 도착한 이전 표기의 결과".into())));
    assert_eq!(captions.views()[0].korean, "오늘 시작할 수 있습니다.");
}

#[test]
fn retrying_the_same_source_preserves_korean_and_reports_repeated_failure() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(1, 0, 1500, true, "It was 15.", vec![], true, now);
    let first = captions.next_translation(now).unwrap();
    let (check, _, _) = captions.next_check().unwrap();
    captions.translated(&first, Ok("50이었습니다.".into()));
    assert!(captions.views()[0].status == CaptionStatus::Uncertain);
    captions.retry_failed_translations();
    assert_eq!(captions.views()[0].korean, "50이었습니다.");
    assert!(!captions.views()[0].clear_translation);
    assert_eq!(captions.entries[0].translated_source, first.text);
    assert!(captions.views()[0].status == CaptionStatus::Checking);
    assert!(!captions.checked(&check, Ok("It was 15.".into())));
    let (check, _, _) = captions.next_check().unwrap();
    assert!(captions.checked(&check, Ok("It was 15.".into())));
    assert!(captions.views()[0].status == CaptionStatus::Translating);
    let retry = captions.next_translation(now).unwrap();
    assert_eq!(retry.text, first.text);
    assert!(captions.translated(&retry, Err("연결 실패".into())));
    assert_eq!(captions.views()[0].korean, "50이었습니다.");
    assert_eq!(captions.entries[0].translated_source, first.text);
    assert!(captions.views()[0].status == CaptionStatus::Untranslated);
    assert!(captions.views()[0].reason.contains("연결 실패"));

    captions.retry_failed_translations();
    let retry = captions.next_translation(now).unwrap();
    assert!(captions.translated(&retry, Ok("15였습니다.".into())));
    assert_eq!(captions.views()[0].korean, "15였습니다.");
    assert!(!captions.views()[0].clear_translation);
    assert!(captions.views()[0].status == CaptionStatus::Final);
    assert!(captions.views()[0].revised);
}

#[test]
fn script_failure_keeps_a_good_preview_and_never_retries_the_same_bad_draft() {
    use crate::translation::SCRIPT_REVIEW;
    let mut captions = Captions::default();
    let now = Instant::now();
    let first = "Enable remote monitoring.";
    let expanded = "Enable remote monitoring. Review telemetry.";
    let complete = "Enable remote monitoring. Review telemetry. Check the logs.";
    captions.ingest(1, 0, 1500, false, first, vec![], false, now);
    let draft = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
    let good = "원격 모니터링을 켜세요.";
    assert!(captions.translated(&draft, Ok(good.into())));
    for (index, source) in [expanded, complete].into_iter().enumerate() {
        let ready = now + Duration::from_secs(3 + index as u64 * 3);
        captions.ingest(
            1,
            0,
            2200 + index as i64 * 500,
            false,
            source,
            vec![],
            false,
            ready,
        );
        let work = captions.next_translation(ready).unwrap();
        assert_eq!(work.text, source);
        assert!(work.rejected_context.is_empty());
        assert!(captions.translated(&work, Err(SCRIPT_REVIEW.into())));
        assert_eq!(captions.views()[0].korean, good);
        assert!(
            captions
                .next_translation(ready + PREVIEW_INTERVAL)
                .is_none()
        );
    }
    let ready = now + Duration::from_secs(9);
    captions.ingest(1, 0, 3000, true, complete, vec![], false, ready);
    let final_work = captions.next_translation(ready).unwrap();
    assert!(final_work.is_final);
    assert!(captions.translated(&final_work, Err(SCRIPT_REVIEW.into())));
    assert_eq!(captions.entries[0].translated_source, first);
    assert_eq!(captions.views()[0].korean, good);
    assert!(captions.views()[0].status == CaptionStatus::Uncertain);
    assert_eq!(captions.views()[0].reason, SCRIPT_REVIEW);
    assert!(
        captions
            .next_translation(ready + Duration::from_secs(30))
            .is_none()
    );
    captions.retry_failed_translations();
    assert!(captions.next_translation(ready).unwrap().is_final);
}

#[test]
fn unresolved_echo_keeps_prior_korean_and_requires_an_explicit_retry() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        1,
        0,
        1500,
        true,
        "Inspect every box before dispatch.",
        vec![],
        false,
        now,
    );
    let first = captions.next_translation(now).unwrap();
    captions.translated(&first, Ok("발송 전에 모든 상자를 검사하세요.".into()));
    let expanded = "Inspect every box before dispatch tomorrow.";
    captions.ingest(1, 0, 2000, true, expanded, vec![], false, now);
    let next = captions.next_translation(now).unwrap();
    assert!(captions.translated(&next, Err(CONTEXT_ECHO_REVIEW.into())));
    assert_eq!(
        captions.views()[0].korean,
        "발송 전에 모든 상자를 검사하세요."
    );
    assert!(captions.views()[0].status == CaptionStatus::Uncertain);
    assert!(
        captions
            .next_translation(now + Duration::from_secs(30))
            .is_none()
    );
    captions.ingest(1, 0, 2000, true, expanded, vec![], false, now);
    assert!(
        captions
            .next_translation(now + Duration::from_secs(30))
            .is_none()
    );
    captions.retry_failed_translations();
    let retry = captions
        .next_translation(now + Duration::from_secs(30))
        .unwrap();
    assert!(retry.revision > next.revision);
    captions.translated(&retry, Ok("내일 발송 전에 모든 상자를 검사하세요.".into()));
    assert!(captions.views()[0].status == CaptionStatus::Final);
}

#[test]
fn a_preview_review_only_blocks_the_candidate_that_failed_validation() {
    for (source, invalid) in [
        ("It was 15.", "50이었습니다."),
        ("Do not share the security key.", "보안 키를 공개하세요."),
    ] {
        for late in [true, false] {
            let mut captions = Captions::default();
            let now = Instant::now();
            let ready = now + PREVIEW_INTERVAL;
            let later = ready + PREVIEW_INTERVAL;
            let expanded = format!("{source} More details follow.");
            captions.ingest(1, 0, 1000, false, source, vec![], false, now);
            let work = captions.next_translation(ready).unwrap();
            assert!(work.diagnostics.review(source, invalid).is_some());
            if late {
                captions.ingest(1, 0, 2000, false, &expanded, vec![], false, ready);
            }
            assert!(captions.translated(&work, Ok(invalid.into())));
            if late {
                assert!(captions.views()[0].korean.is_empty());
            } else {
                assert!(captions.views()[0].status == CaptionStatus::Uncertain);
                assert!(captions.next_translation(later).is_none());
                captions.ingest(1, 0, 2000, false, &expanded, vec![], false, later);
            }
            let next = captions.next_translation(later).unwrap();
            assert_eq!(next.text, expanded);
            assert!(!next.is_final);
            assert!(captions.views()[0].reason.is_empty());
        }
    }
}

#[test]
fn hidden_edit_cannot_certify_a_rejected_preview_on_reversion() {
    let mut captions = Captions::default();
    let now = Instant::now();
    let ready = now + PREVIEW_INTERVAL;
    let source = "It was 15.";
    captions.ingest(1, 0, 1000, false, source, vec![], false, now);
    let work = captions.next_translation(ready).unwrap();
    assert!(captions.translated(&work, Ok("50이었습니다.".into())));
    // A correction ending in "if" is withheld by the sentence assembler.
    captions.invalidate_preview(InputSource::System, 1, "");
    assert!(captions.next_translation(ready).is_none());
    captions.ingest(1, 0, 2200, true, source, vec![], false, ready);
    assert!(captions.views()[0].status == CaptionStatus::Translating);
    assert!(!captions.translated(&work, Ok("잘못된 이전 응답".into())));
    let retry = captions.next_translation(ready).unwrap();
    assert!(retry.is_final);
    assert_eq!(retry.text, source);
    assert!(captions.translated(&retry, Ok("15였습니다.".into())));
    assert!(captions.views()[0].status == CaptionStatus::Final);
}

#[test]
fn restoring_a_reviewed_preview_as_final_still_requires_translation() {
    let mut captions = Captions::default();
    let now = Instant::now();
    let ready = now + PREVIEW_INTERVAL;
    let source = "It was 15.";
    captions.ingest(1, 0, 1000, false, source, vec![], false, now);
    let work = captions.next_translation(ready).unwrap();
    assert!(captions.translated(&work, Ok("50이었습니다.".into())));
    captions.ingest(
        1,
        0,
        2000,
        false,
        "It was 15. More details follow.",
        vec![],
        false,
        ready,
    );
    captions.ingest(1, 0, 2200, true, source, vec![], false, ready);
    assert!(captions.views()[0].korean.is_empty());
    assert!(captions.views()[0].clear_translation);
    assert!(captions.views()[0].status == CaptionStatus::Translating);
    assert_eq!(captions.next_translation(ready).unwrap().text, source);
}

#[test]
fn stale_echo_preview_failure_does_not_block_a_newer_preview_or_final() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        1,
        0,
        1500,
        false,
        "Moving quickly matters here.",
        vec![],
        false,
        now,
    );
    let first = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
    let expanded = "Moving quickly matters here. A wider source is available.";
    captions.ingest(1, 0, 2200, false, expanded, vec![], false, now);
    captions.translated(&first, Err(CONTEXT_ECHO_REVIEW.into()));
    let next = captions
        .next_translation(now + Duration::from_secs(3))
        .unwrap();
    assert_eq!(next.text, expanded);
    captions.translated(&next, Err(CONTEXT_ECHO_REVIEW.into()));
    assert!(
        captions
            .next_translation(now + Duration::from_secs(4))
            .is_none()
    );
    let newer = "Moving quickly matters here. A wider source is available. More detail follows.";
    captions.ingest(1, 0, 2400, false, newer, vec![], false, now);
    let growing = captions
        .next_translation(now + Duration::from_secs(4))
        .unwrap();
    assert_eq!(growing.text, newer);
    captions.translated(&growing, Err(CONTEXT_ECHO_REVIEW.into()));
    captions.ingest(1, 0, 2600, true, newer, vec![], false, now);
    let final_work = captions
        .next_translation(now + Duration::from_secs(4))
        .unwrap();
    assert!(final_work.is_final);
    captions.translated(
        &final_work,
        Ok("여기서는 빠르게 움직이는 것이 중요합니다. 더 넓은 원문을 사용할 수 있습니다.".into()),
    );
    assert!(captions.views()[0].status == CaptionStatus::Final);
}

#[test]
fn stopping_a_pending_same_source_retry_does_not_mark_old_korean_final() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(1, 0, 1500, true, "It was 15.", vec![], false, now);
    let first = captions.next_translation(now).unwrap();
    captions.translated(&first, Ok("50이었습니다.".into()));
    captions.retry_failed_translations();
    assert!(captions.views()[0].status == CaptionStatus::Translating);
    captions.stop();
    assert_eq!(captions.views()[0].korean, "50이었습니다.");
    assert_eq!(captions.entries[0].translated_source, first.text);
    assert!(captions.views()[0].status == CaptionStatus::Untranslated);
}

#[test]
fn consensus_can_correct_the_original_and_queue_retranslation() {
    let mut captions = Captions::default();
    let now = Instant::now();
    captions.ingest(
        8,
        0,
        1750,
        true,
        "It was 15.",
        vec!["It was 50.".into()],
        true,
        now,
    );
    let first = captions.next_translation(now).unwrap();
    assert!(captions.translated(&first, Ok("15였습니다.".into())));
    let (check, _, _) = captions.next_check().unwrap();
    assert!(captions.checked(&check, Ok("It was 50.".into())));
    assert_eq!(captions.views()[0].english, "It was 50.");
    assert!(captions.views()[0].korean.is_empty());
    assert!(captions.views()[0].clear_translation);
    assert_eq!(captions.entries[0].translated_source, first.text);
    assert!(!captions.views()[0].revised);
    assert!(captions.views()[0].status == CaptionStatus::Translating);
    let replacement = captions.next_translation(now).unwrap();
    assert_eq!(replacement.text, "It was 50.");
    assert!(!captions.translated(&first, Ok("늦은 이전 결과".into())));
    assert!(captions.translated(&replacement, Ok("50이었습니다.".into())));
    assert_eq!(captions.views()[0].korean, "50이었습니다.");
    assert!(captions.views()[0].revised);
}

#[test]
fn recovered_speaker_only_fills_a_single_unassigned_final() {
    let mut captions = Captions::default();
    let profile = Profile {
        id: "one".into(),
        name: "A".into(),
        avatar: 0,
        color: 0,
    };
    captions.ingest(
        1,
        0,
        2000,
        true,
        "How are you?",
        vec![],
        false,
        Instant::now(),
    );
    captions.queue_speaker(1, Stage::Final, || true);
    captions.recover_speaker(1, &profile);
    assert!(captions.entries[0].speaker.is_none());
    assert!(captions.speaker_identified(1, Stage::Final, None));
    captions.entries[0].source_ids.push(2);
    captions.recover_speaker(1, &profile);
    assert!(captions.entries[0].speaker.is_none());
    captions.entries[0].source_ids.pop();
    captions.recover_speaker(1, &profile);
    let other = Profile {
        id: "two".into(),
        ..profile.clone()
    };
    captions.recover_speaker(1, &other);
    assert!(captions.entries[0].speaker.as_ref() == Some(&profile));
}

#[test]
fn only_contextual_previews_missing_a_duration_need_one_final_correction() {
    for arrives_after_final in [false, true] {
        for (contextual, korean, needs_retry) in [
            (true, "해결했습니다.", true),
            (true, "여섯 해 동안 해결했습니다.", false),
            (false, "해결했습니다.", false),
        ] {
            let mut captions = Captions::default();
            let now = Instant::now();
            if contextual {
                captions.ingest(1, 0, 1000, true, "We have a deadline.", vec![], false, now);
                let first = captions.next_translation(now).unwrap();
                captions.translated(&first, Ok("마감이 있습니다.".into()));
            }
            let english = "We worked on this for six years.";
            captions.ingest(2, 1200, 3800, false, english, vec![], false, now);
            let ready = now + PREVIEW_INTERVAL;
            let mut draft = captions.next_translation(ready).unwrap();
            draft.diagnostics.initial_context = crate::translation::translation_context(
                &draft.text,
                &draft.context,
                false,
                crate::translation::Experiment::Default,
            );
            assert!(!draft.is_final);
            if arrives_after_final {
                captions.ingest(2, 1200, 3900, true, english, vec![], false, ready);
            }
            assert!(captions.translated(&draft, Ok(korean.into())));
            if !arrives_after_final {
                assert!(
                    captions
                        .next_translation(ready + PREVIEW_INTERVAL)
                        .is_none()
                );
                captions.ingest(2, 1200, 3900, true, english, vec![], false, ready);
            }
            let retry = captions.next_translation(ready);
            assert_eq!(retry.is_some(), needs_retry);
            if let Some(retry) = retry {
                assert!(retry.is_final);
                assert_eq!(retry.duration_draft.as_deref(), Some(korean));
                assert!(captions.translated(&retry, Ok(korean.into())));
            }
            assert!(
                captions
                    .next_translation(ready + PREVIEW_INTERVAL)
                    .is_none()
            );
        }
    }
}

#[test]
fn translation_checks_bind_units_to_values_across_reordering() {
    for (source, target, valid) in [
        ("10 ms and 5%.", "5밀리초, 10%입니다.", false),
        ("10ms and 5 percent.", "5퍼센트, 10밀리초입니다.", true),
        ("20% growth.", "20 증가.", false),
        ("20% growth.", "20%p 증가.", false),
        ("−2.5 percentage points.", "-2.5퍼센트 포인트.", true),
        ("$1,200 and 25ms", "1200ms 및 25달러", false),
        ("$1,200 and 25ms", "25ms 및 1,200달러", true),
        ("2 members", "2명", true),
    ] {
        assert_eq!(
            translation_review(source, target).is_none(),
            valid,
            "{source}"
        );
    }
}

#[test]
fn corrected_source_can_use_context_rejected_by_a_different_draft() {
    let mut captions = Captions::default();
    let now = Instant::now();
    let prior = "Return the parcel to the front desk.";
    captions.ingest(1, 0, 1500, true, prior, vec![], false, now);
    let work = captions.next_translation(now).unwrap();
    captions.translated(&work, Ok("소포를 안내 데스크에 맡겨 주세요.".into()));
    captions.ingest(
        2,
        1600,
        3000,
        false,
        "Lunch starts after the inspection.",
        vec![],
        false,
        now,
    );
    let ready = now + PREVIEW_INTERVAL;
    let mut draft = captions.next_translation(ready).unwrap();
    draft.diagnostics.initial_context.clone_from(&draft.context);
    draft.diagnostics.unresolved_echo = true;
    assert!(captions.translated(&draft, Err(CONTEXT_ECHO_REVIEW.into())));
    captions.ingest(
        2,
        1600,
        3100,
        true,
        "She agreed to it.",
        vec![],
        false,
        ready,
    );
    let corrected = captions.next_translation(ready + FRAGMENT_GRACE).unwrap();
    assert!(corrected.rejected_context.is_empty());
    assert_eq!(corrected.context[0].english, prior);
}

#[test]
fn first_echo_recovers_latest_preview_once_and_only_for_that_caption() {
    for grows in [false, true] {
        let mut captions = Captions::default();
        let now = Instant::now();
        let prior = "Return the parcel to the front desk.";
        captions.ingest(1, 0, 1500, true, prior, vec![], false, now);
        let work = captions.next_translation(now).unwrap();
        captions.translated(&work, Ok("소포를 안내 데스크에 맡겨 주세요.".into()));
        let first = "Lunch starts after the inspection.";
        let expanded = "Lunch starts after the inspection. Dinner is later.";
        captions.ingest(2, 1600, 3000, false, first, vec![], false, now);
        let ready = now + PREVIEW_INTERVAL;
        let mut draft = captions.next_translation(ready).unwrap();
        draft.diagnostics.initial_context.clone_from(&draft.context);
        draft.diagnostics.unresolved_echo = true;
        if grows {
            captions.ingest(2, 1600, 4000, false, expanded, vec![], false, ready);
        }
        assert!(captions.translated(&draft, Err(CONTEXT_ECHO_REVIEW.into())));
        let mut recovery = captions.next_translation(ready).unwrap();
        assert_eq!(recovery.text, if grows { expanded } else { first });
        assert_eq!(recovery.rejected_context, [prior]);
        recovery.diagnostics.unresolved_echo = true;
        assert!(captions.translated(&recovery, Err(CONTEXT_ECHO_REVIEW.into())));
        assert!(captions.next_translation(ready + FRAGMENT_GRACE).is_none());
        captions.ingest(3, 4100, 5500, true, "Let us move on.", vec![], false, ready);
        assert!(
            captions
                .next_translation(ready)
                .unwrap()
                .rejected_context
                .is_empty()
        );
    }
}

#[test]
fn punctuated_replies_bypass_fragment_grace_only_after_confirmation() {
    let now = Instant::now();
    for (text, immediate) in [
        ("Yes.", true),
        ("Okay!", true),
        ("Thank you.", true),
        ("Uh huh.", true),
        ("Mm-hmm!", true),
        ("Hmm.", true),
        ("Uh.", true),
        ("Uh, no.", false),
        ("Oh...", false),
        ("Mm-hmm?", false),
        ("Hmm", false),
        ("Like.", false),
        ("Thanks", false),
        ("Okay?", false),
        ("Yes,", false),
        ("Miss Clark.", false),
        ("Five.", false),
    ] {
        let mut captions = Captions::default();
        captions.ingest(1, 0, 500, false, text, vec![], false, now);
        assert!(captions.next_translation(now).is_none());
        captions.ingest(1, 0, 500, true, text, vec![], false, now);
        assert_eq!(
            captions.next_translation(now).is_some(),
            immediate,
            "{text}"
        );
    }
}

#[test]
fn confirmed_short_lines_credit_only_continuous_low_risk_draft_time() {
    let now = Instant::now();
    let final_at = now + FRAGMENT_GRACE;
    for (draft, text, immediate) in [
        ("Free samples.", "Free samples.", true),
        ("Great!", "Great!", true),
        ("Free samples.", "New samples.", false),
        ("Five.", "Five.", false),
        ("Not yet.", "Not yet.", false),
        ("Miss Clark.", "Miss Clark.", false),
        ("Applause", "Applause", false),
    ] {
        let mut captions = Captions::default();
        captions.ingest(1, 0, 500, false, draft, vec![], false, now);
        assert!(captions.next_translation(final_at).is_none());
        captions.ingest(1, 0, 1000, true, text, vec![], false, final_at);
        assert_eq!(
            captions.next_translation(final_at).is_some(),
            immediate,
            "{text}"
        );
        if !immediate {
            assert!(
                captions
                    .next_translation(final_at + FRAGMENT_GRACE)
                    .is_some()
            );
        }
    }
}

#[test]
fn reverting_a_draft_restarts_fragment_grace() {
    let mut captions = Captions::default();
    let now = Instant::now();
    let half = FRAGMENT_GRACE / 2;
    for (i, text) in ["Free samples.", "Fresh samples.", "Free samples."]
        .iter()
        .enumerate()
    {
        captions.ingest(1, 0, 500, false, text, vec![], false, now + half * i as u32);
    }
    captions.ingest(
        1,
        0,
        1000,
        true,
        "Free samples.",
        vec![],
        false,
        now + half * 3,
    );
    assert!(captions.next_translation(now + half * 3).is_none());
    assert!(captions.next_translation(now + half * 4).is_some());
}

#[test]
fn a_new_line_beats_a_refresh_but_cannot_starve_it() {
    for overdue in [false, true] {
        let mut captions = Captions::default();
        let now = Instant::now();
        captions.ingest(1, 0, 1000, false, "Here is the plan.", vec![], false, now);
        let first = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
        assert!(captions.translated(&first, Ok("계획입니다.".into())));
        let later = now + PREVIEW_INTERVAL * if overdue { 4 } else { 3 };
        captions.ingest(
            1,
            0,
            3000,
            false,
            "Here is the plan. We should meet on Tuesday.",
            vec![],
            false,
            later,
        );
        captions.ingest(2, 3100, 3500, true, "Thank you.", vec![], false, later);
        let next = captions
            .next_translation_with_previews(later, true, true)
            .unwrap();
        assert_eq!(next.id, if overdue { 1 } else { 2 });
    }
}

#[test]
fn a_long_draft_does_not_defer_a_new_negation_or_quantity() {
    let now = Instant::now();
    for (tail, immediate) in [("Not yet.", true), ("Five days.", true), ("We can.", false)] {
        let mut c = Captions::default();
        let text = "We can send the updated files to the team.";
        c.ingest(1, 0, 4000, false, text, vec![], false, now);
        let first = c.next_translation(now + PREVIEW_INTERVAL).unwrap();
        c.translated(&first, Ok("팀에 수정한 파일을 보낼 수 있어요.".into()));
        let ready = now + PREVIEW_INTERVAL * 2;
        c.ingest(
            1,
            0,
            5000,
            false,
            &format!("{text} {tail}"),
            vec![],
            false,
            ready,
        );
        assert_eq!(
            c.next_translation_with_previews(ready, true, true)
                .is_some(),
            immediate
        );
        if !immediate {
            assert!(
                c.next_translation_with_previews(ready + UPDATE_INTERVAL, true, true)
                    .is_some()
            );
        }
    }
}

#[test]
#[ignore = "synthetic throughput probe, run with --release --ignored --nocapture"]
fn long_session_dispatch_and_render() {
    use std::hint::black_box;
    let now = Instant::now();
    let mut captions = filled_history(now);
    captions.ingest(
        MAX_CAPTIONS as u64,
        32_768_000,
        32_769_000,
        false,
        "Can you hear the speaker?",
        vec![],
        false,
        now,
    );
    assert!(captions.next_translation(now).is_none());
    assert_eq!(captions.history_page().0.len(), HISTORY_PAGE);
    const DISPATCHES: u32 = 4096;
    const PAGES: u32 = 512;
    for _ in 0..3 {
        let start = Instant::now();
        for _ in 0..DISPATCHES {
            assert!(
                black_box(&mut captions)
                    .next_translation(black_box(now))
                    .is_none()
            );
        }
        let dispatch = start.elapsed() / DISPATCHES;
        let start = Instant::now();
        for _ in 0..PAGES {
            black_box(black_box(&captions).history_page());
        }
        let render = start.elapsed() / PAGES;
        eprintln!("rows={MAX_CAPTIONS} dispatch={dispatch:?} history={render:?}");
    }
}

fn filled_history(now: Instant) -> Captions {
    let mut captions = Captions::default();
    for id in 1..MAX_CAPTIONS as u64 {
        let start = ((id * 37) % (MAX_CAPTIONS as u64 - 1)) as i64 * 4000;
        let mut row = Caption::draft(
            InputSource::ALL[id as usize % 2],
            id,
            start,
            start + 2300,
            false,
            now,
        );
        row.english = "Welcome back to the meeting.".to_owned();
        row.korean = "회의에 다시 오신 것을 환영합니다.".to_owned();
        row.translated_source.clone_from(&row.english);
        row.finality = Finality::Confirmed;
        row.translated_as_final = true;
        captions.entries.push(row);
    }
    captions
}

#[test]
fn a_delayed_tail_skips_settled_rows_and_old_retries_reenter_the_queue() {
    let now = Instant::now();
    let mut captions = filled_history(now);
    captions.entries[5].failed = true;
    assert!(captions.next_translation(now).is_none());
    let last = MAX_CAPTIONS as u64;
    captions.ingest(
        last,
        32_768_000,
        32_769_000,
        false,
        "Where is the microphone?",
        vec![],
        false,
        now,
    );
    let ready = now + PREVIEW_INTERVAL;
    for _ in 0..3 {
        assert!(captions.next_translation(now).is_none());
        assert!(
            captions
                .next_translation_with_previews(ready, false, false)
                .is_none()
        );
        assert_eq!(captions.translation_start, MAX_CAPTIONS - 1);
    }
    captions.retry_failed_translations();
    let retry = captions.next_translation(ready).unwrap();
    assert_eq!(retry.id, 6);
    assert!(captions.translated(&retry, Ok("다시 오신 것을 환영합니다.".into())));
    let tail = captions.next_translation(ready).unwrap();
    assert_eq!(tail.id, last);
    assert!(captions.next_translation(ready).is_none());
    // While the tail is in flight the oldest caption falls out of storage.
    captions.ingest(
        last + 1,
        32_770_000,
        32_771_000,
        true,
        "The next step is ready.",
        vec![],
        false,
        ready,
    );
    assert!(captions.translated(&tail, Ok("마이크는 어디에 있나요?".into())));
    assert_eq!(captions.next_translation(ready).unwrap().id, last + 1);
    assert!(captions.next_translation(ready).is_none());
    assert_eq!(captions.translation_start, MAX_CAPTIONS);
}

#[test]
fn cached_page_tracks_insertions_corrections_withdrawals_and_evictions() {
    fn compare(captions: &Captions) {
        let mut keys: Vec<_> = captions
            .entries
            .iter()
            .map(|row| (row.start_ms, row.id))
            .collect();
        keys.sort_unstable();
        let indices = captions.ordered_indices();
        let actual: Vec<_> = indices.iter().map(|&i| captions.order_key(i)).collect();
        assert_eq!(actual, keys);
        let (rows, page) = captions.history_page();
        assert!(page.following);
        for (row, key) in rows.iter().zip(&keys[page.older_count..]) {
            assert_eq!((row.at_ms, row.id.parse::<u64>().unwrap()), *key);
        }
    }
    let now = Instant::now();
    let mut captions = filled_history(now);
    compare(&captions);
    let id = MAX_CAPTIONS as u64;
    captions.ingest(
        id,
        2_000,
        3_500,
        false,
        "Where is my paper?",
        vec![],
        false,
        now,
    );
    compare(&captions);
    captions.ingest(
        id,
        32_768_000,
        32_769_000,
        false,
        "Where is my microphone?",
        vec![],
        false,
        now,
    );
    compare(&captions);
    assert_eq!(captions.history_page().0.last().unwrap().id, id.to_string());
    let work = captions.next_translation(now + PREVIEW_INTERVAL).unwrap();
    assert!(captions.translated(&work, Ok("제 마이크는 어디에 있나요?".into())));
    assert!(captions.history_order.get().is_some());
    assert_eq!(
        captions.history_page().0.last().unwrap().korean,
        "제 마이크는 어디에 있나요?"
    );
    assert!(captions.withdraw(
        InputSource::System,
        &Withdrawal {
            id,
            replacement: None
        },
        now
    ));
    compare(&captions);
    for id in [id + 1, id + 2] {
        captions.ingest(
            id,
            2_000,
            3_000,
            true,
            "Turn on the light.",
            vec![],
            false,
            now,
        );
        compare(&captions);
    }
    assert!(captions.was_evicted(1));
}

#[test]
fn pauses_refresh_only_the_matching_local_draft_at_the_normal_spacing() {
    let mut c = Captions::default();
    let now = Instant::now();
    let first = "We can send the updated files.";
    c.ingest(1, 0, 1500, false, first, vec![], false, now);
    let work = c.next_translation(now).unwrap();
    assert!(c.translated(&work, Ok("수정한 파일을 보내드릴 수 있습니다.".into())));
    let next = "We can send the updated files tomorrow.";
    c.ingest(1, 0, 2000, false, next, vec![], false, now);
    let ready = now + PREVIEW_INTERVAL;
    c.preview_pause(InputSource::Microphone, 1);
    c.preview_pause(InputSource::System, 2);
    assert!(
        c.next_translation_with_previews(ready, true, true)
            .is_none()
    );
    c.preview_pause(InputSource::System, 1);
    assert!(
        c.next_translation_with_previews(ready - Duration::from_millis(1), true, true)
            .is_none()
    );
    assert!(
        c.next_translation_with_previews(ready, false, true)
            .is_none()
    );
    let refresh = c.next_translation_with_previews(ready, true, true).unwrap();
    assert!(!refresh.is_final);
    assert_eq!(refresh.text, next);
    assert!(c.translated(&refresh, Ok("내일 수정한 파일을 보낼 수 있습니다.".into())));
    assert!(!c.entries[0].finality.is_final());
    let final_text = "We can send the updated files next week.";
    c.ingest(1, 0, 2200, true, final_text, vec![], false, ready);
    let corrected = c.next_translation_with_previews(ready, true, true).unwrap();
    assert!(corrected.is_final);
    assert_eq!(corrected.text, final_text);
}

#[test]
fn a_changed_or_incomplete_clause_does_not_inherit_a_pause() {
    let mut c = Captions::default();
    let now = Instant::now();
    c.ingest(
        1,
        0,
        1100,
        false,
        "We will visit the library.",
        vec![],
        false,
        now,
    );
    c.preview_pause(InputSource::System, 1);
    assert!(c.entries[0].pause_after_preview);
    c.ingest(
        1,
        0,
        1500,
        false,
        "We will visit the library later.",
        vec![],
        false,
        now,
    );
    assert!(!c.entries[0].pause_after_preview);
    c.ingest(
        1,
        0,
        1900,
        false,
        "We will visit the library later, if",
        vec![],
        false,
        now,
    );
    c.preview_pause(InputSource::System, 1);
    assert!(!c.entries[0].pause_after_preview);
}

#[test]
fn english_target_preserves_english_and_rejects_late_korean_work() {
    let now = Instant::now();
    let mut captions = Captions {
        english_target: true,
        ..Default::default()
    };
    captions.ingest(1, 0, 700, true, "준비됐나요?", vec![], false, now);
    let work = captions
        .next_translation(now + Duration::from_secs(2))
        .unwrap();
    captions.ingest(1, 0, 710, true, "Renée, don’t wait.", vec![], false, now);
    assert!(!captions.translated(&work, Ok("Ready?".into())));
    assert!(
        captions
            .next_translation(now + Duration::from_secs(3))
            .is_none()
    );
    let row = &captions.archive()[0];
    assert_eq!(row.korean, row.english);
    assert!(row.status == CaptionStatus::Final);
    assert!(captions.entries[0].translated_as_final);
    #[cfg(feature = "private-cli")]
    assert!(!captions.entries[0].can_review());
}

#[test]
fn english_target_withdraws_misrecognized_latin_draft_until_replaced() {
    let now = Instant::now();
    for error in [
        None,
        Some("번역 모델이 영어 문장을 반환하지 않았습니다."),
        Some("offline"),
    ] {
        let mut captions = Captions {
            english_target: true,
            ..Default::default()
        };
        captions.ingest(1, 0, 1676, false, "Yeah, yeah.", vec![], false, now);
        assert_eq!(captions.views()[0].korean, "Yeah, yeah.");
        captions.ingest(1, 0, 2198, false, "안녕하", vec![], false, now);
        let cleared = |captions: &Captions| {
            assert!(captions.entries[0].translated_source.is_empty());
            assert!(captions.views()[0].korean.is_empty());
            assert!(captions.views()[0].clear_translation);
        };
        cleared(&captions);
        captions.ingest(1, 0, 2600, true, "안녕하세요.", vec![], false, now);
        let work = captions
            .next_translation(now + Duration::from_secs(3))
            .unwrap();
        assert_eq!(work.text, "안녕하세요.");
        cleared(&captions);
        if let Some(message) = error {
            assert!(captions.translated(&work, Err(message.into())));
            cleared(&captions);
            assert!(captions.views()[0].reason.contains(message));
            assert!(captions.archive()[0].korean.is_empty());
        } else {
            assert!(captions.translated(&work, Ok("Hello.".into())));
            assert_eq!(captions.views()[0].korean, "Hello.");
            assert!(!captions.views()[0].clear_translation);
        }
    }
}

#[test]
fn english_target_preserves_passthrough_punctuation_and_valid_prefixes() {
    let now = Instant::now();
    let mut captions = Captions {
        english_target: true,
        ..Default::default()
    };
    for text in ["Yeah, yeah.", "Really?!", "“Really?”"] {
        captions.ingest(1, 0, 700, false, text, vec![], false, now);
        assert_eq!(captions.views()[0].korean, text);
        assert!(!captions.views()[0].clear_translation);
    }
    captions.ingest(1, 0, 900, false, "“Really?” 확인", vec![], false, now);
    assert_eq!(captions.views()[0].korean, "“Really?”");
    assert!(!captions.views()[0].clear_translation);
    captions.ingest(1, 0, 1000, true, "“Really?”", vec![], false, now);
    assert_eq!(captions.archive()[0].korean, "“Really?”");
    assert!(
        captions
            .next_translation(now + Duration::from_secs(3))
            .is_none()
    );
}

#[test]
fn english_refresh_budget_does_not_delay_final_corrections() {
    let now = Instant::now();
    let mut captions = Captions {
        english_target: true,
        ..Default::default()
    };
    captions.ingest(1, 0, 800, false, "안녕하세요.", vec![], false, now);
    // Supply a stable preview as it would be published at a pause.
    captions.entries[0].preview_text = "안녕하세요.".into();
    let first = now + Duration::from_millis(200);
    let work = captions.next_translation(first).unwrap();
    assert!(captions.translated(&work, Ok("Hello.".into())));
    captions.ingest(
        1,
        0,
        1200,
        false,
        "안녕하세요. 준비됐나요?",
        vec![],
        false,
        first,
    );
    captions.entries[0].preview_text = "안녕하세요. 준비됐나요?".into();
    let second = first + PREVIEW_INTERVAL;
    let work = captions.next_translation(second).unwrap();
    assert_eq!(captions.entries[0].next_preview, second + UPDATE_INTERVAL);
    assert!(captions.translated(&work, Ok("Hello. Ready?".into())));
    captions.ingest(
        1,
        0,
        1300,
        true,
        "안녕하세요. 모두 준비됐나요?",
        vec![],
        false,
        second,
    );
    let final_work = captions.next_translation(second).unwrap();
    assert!(final_work.is_final);
}

#[test]
fn short_korean_questions_are_ready_when_confirmed_in_english_mode() {
    let now = Instant::now();
    for (target, text, ready) in [
        (true, "언제쯤?", true),
        (false, "언제쯤?", false),
        (true, "일단은.", false),
    ] {
        let mut c = Captions {
            english_target: target,
            ..Default::default()
        };
        c.ingest(1, 0, 1200, true, text, vec![], false, now);
        assert_eq!(c.next_translation(now).is_some(), ready, "{text}");
    }
}

#[test]
fn short_korean_openings_require_an_earlier_anchor_and_safe_ending() {
    assert!(korean_opening("한마디로.", "한마디로 평상시."));
    assert!(!korean_opening("처음.", "한마디로 평상시."));
    assert!(!korean_opening("배포를.", "배포를 하지."));
    assert!(!korean_opening("배포를.", "배포를 한다면."));
    assert!(!korean_opening("데이터.", "데이터 10개."));
}

#[test]
fn english_numeric_answer_skips_translation_and_preserves_asr() {
    let now = Instant::now();
    let mut c = Captions {
        english_target: true,
        ..Default::default()
    };
    c.ingest(1, 0, 700, true, "십육.", vec![], false, now);
    assert!(c.next_translation(now + Duration::from_secs(3)).is_none());
    assert_eq!(c.views()[0].english, "16");
    assert_eq!(c.views()[0].korean, "16");
    let row = &c.archive()[0];
    assert_eq!(row.english, "십육.");
    assert_eq!(row.korean, "16");
    assert!(row.status == CaptionStatus::Final);
    c.ingest(1, 0, 900, true, "십육 코어입니다.", vec![], false, now);
    let work = c.next_translation(now + Duration::from_secs(3)).unwrap();
    assert_eq!(work.text, "십육 코어입니다.");
    assert_eq!(c.views()[0].english, "16코어입니다.");
}

#[test]
fn english_numeric_display_is_scoped_and_ignores_late_work() {
    let now = Instant::now();
    let mut c = Captions::default();
    c.ingest(1, 0, 700, true, "십육.", vec![], false, now);
    assert_eq!(c.views()[0].english, "십육.");
    let mut c = Captions {
        english_target: true,
        ..Default::default()
    };
    c.ingest(1, 0, 700, true, "준비됐나요?", vec![], false, now);
    let work = c.next_translation(now + Duration::from_secs(2)).unwrap();
    c.ingest(1, 0, 710, true, "십육.", vec![], false, now);
    assert!(!c.translated(&work, Ok("Ready?".into())));
    assert_eq!(c.views()[0].korean, "16");
    assert!(c.next_translation(now + Duration::from_secs(3)).is_none());
}

#[test]
fn numeric_utterances_keep_value_currency_and_original_in_both_directions() {
    let now = Instant::now();
    for (raw, display, output) in [
        ("일 억 오 천만 원.", "150,000,000원", "150,000,000 won"),
        ("삼백이십육만 칠천 오백이십일.", "3,267,521", "3,267,521"),
        ("어 십육점구는.", "16.9", "16.9"),
        ("십육 기가바이트.", "16GB", "16GB"),
    ] {
        let mut captions = Captions {
            english_target: true,
            ..Default::default()
        };
        captions.ingest(1, 0, 1100, true, raw, vec![], false, now);
        assert!(
            captions
                .next_translation(now + Duration::from_secs(3))
                .is_none()
        );
        assert_eq!(captions.views()[0].english, display);
        assert_eq!(captions.views()[0].korean, output);
        assert_eq!(captions.archive()[0].english, raw);
    }
    let mut captions = Captions::default();
    let raw = "One hundred and fifty million won.";
    captions.ingest(1, 0, 1100, true, raw, vec![], false, now);
    let work = captions
        .next_translation(now + Duration::from_secs(3))
        .unwrap();
    assert!(captions.translated(&work, Ok("150,000,000원".into())));
    assert_eq!(captions.views()[0].english, "150,000,000 won");
    assert_eq!(captions.archive()[0].english, raw);
}

#[test]
fn confirmed_polite_korean_replies_do_not_wait_for_a_fragment() {
    let now = Instant::now();
    for (text, immediate) in [
        ("안녕하세요.", true),
        ("고맙습니다!", true),
        ("네, 감사합니다.", true),
        ("알겠습니다.", true),
        ("반갑습니다.", true),
        ("좋습니다.", true),
        ("네.", false),
        ("예.", false),
        ("안녕하세요...", false),
        ("감사합니다만.", false),
        ("알겠습니다,", false),
        ("좋습니다만.", false),
    ] {
        for target in [true, false] {
            let mut c = Captions {
                english_target: target,
                ..Default::default()
            };
            c.ingest(1, 0, 500, false, text, vec![], false, now);
            assert!(c.next_translation(now).is_none(), "{text}");
            c.ingest(1, 0, 800, true, text, vec![], false, now);
            assert_eq!(
                c.next_translation(now).is_some(),
                target && immediate,
                "{text}"
            );
        }
    }
}

fn whisper_captions() -> Captions {
    Captions {
        english_target: true,
        whisper_leads: true,
        ..Default::default()
    }
}

fn draft(captions: &mut Captions, now: Instant, end: i64, text: &str) {
    captions.ingest(1, 0, end, false, text, vec![], false, now);
}

#[test]
fn whisper_translates_only_an_agreed_korean_lead_before_the_main_predicate() {
    let now = Instant::now();
    let later = now + UPDATE_INTERVAL;
    for lead in [
        "시스템이 크게 바뀌면서",
        "지난번에 직접 써보니까",
        "앞서 설명한 것처럼",
        "다른 인증 방식의 경우에도",
    ] {
        let draft = format!("{lead} 작업이");
        for whisper in [false, true] {
            let mut c = whisper_captions();
            c.whisper_leads = whisper;
            c.ingest(1, 0, 1000, false, lead, vec![], false, now);
            c.ingest(1, 0, 1000, false, &draft, vec![], false, later);
            assert!(c.next_translation(later).is_none());
            c.ingest(1, 0, 2000, false, &draft, vec![], false, later);
            if !whisper {
                assert!(c.next_translation(later).is_none());
                continue;
            }
            assert!(
                c.next_translation_with_previews(later, false, true)
                    .is_none()
            );
            let work = c.next_translation(later).unwrap();
            assert_eq!(work.text, format!("{lead}..."));
            assert!(!work.is_final);
            assert_eq!(c.views()[0].english, draft);
            assert!(c.translated(&work, Ok("As before...".into())));
            let longer = format!("{draft} 훨씬");
            c.ingest(1, 0, 3000, false, &longer, vec![], false, later);
            assert!(c.next_translation(later + UPDATE_INTERVAL).is_none());
            assert_eq!(c.views()[0].korean, "As before...");
            assert!(c.archive()[0].korean.is_empty());
            let final_text = format!("{longer} 쉬워졌습니다.");
            c.ingest(1, 0, 4000, true, &final_text, vec![], false, later);
            let done = c.next_translation(later + UPDATE_INTERVAL).unwrap();
            assert!(done.is_final);
            assert_eq!(done.text, final_text);
            assert!(c.translated(&done, Ok("The work got easier.".into())));
            assert_eq!(c.archive()[0].korean, "The work got easier.");
        }
    }
}

#[test]
fn korean_lead_requires_continuation_and_excludes_sensitive_drafts() {
    for text in [
        "설정이 바뀌면서 작업이",
        "기본 설정이 바뀌면서",
        "기본 설정이 바뀌면서 한",
        "기본 설정이 바뀌면서 아니 잠시",
        "기본 설정이 바뀌면서 아뇨 다시",
        "기본 설정이 바뀌면서 정정 다음",
        "오늘 한 가지만 말씀드리면",
        "지금 이 메시지만 골라서",
        "문을 열지 않으면서 자동으로",
        "저장하면 바로 바뀌는데 작업이",
        "사람이 두 명인데 설정을",
        "최대 10분이 걸리는데 지금은",
        "Alex 팀이 변경하면서 다음은",
        "앞서 말한 것처럼 취소하는",
        "지금 무엇을 보십니까 다음",
    ] {
        assert_eq!(agreed_korean_lead(text, text), None, "{text}");
    }
    assert_eq!(
        agreed_korean_lead("기본 설정이 바뀌면서도", "기본 설정이 바뀌면서 작업이"),
        None
    );
    assert_eq!(
        agreed_korean_lead("기본 설정이 바뀌면서 아뇨", "기본 설정이 바뀌면서 작업이"),
        None
    );
    assert_eq!(
        agreed_korean_lead("기본 설정이 바뀌면서", "기본 속도가 바뀌면서 작업이"),
        None
    );
    assert_eq!(
        agreed_korean_lead("기본 설정이 바뀌면서 설정을", "기본 설정이 바뀌면서 작업이"),
        None
    );
}

#[test]
fn a_correction_retracts_an_unchanged_lead_at_every_stage() {
    let now = Instant::now();
    let later = now + UPDATE_INTERVAL;
    let lead = "화면이 다시 켜지면서";
    let draft_text = format!("{lead} 설정이");
    for (started, visible) in [(false, false), (true, false), (true, true)] {
        for change in [
            "아니 잠시만",
            "정정 다음",
            "취소",
            "다시 말할게요",
            "아뇨",
            "꺼짐",
            "",
        ] {
            let mut c = whisper_captions();
            draft(&mut c, now, 1000, &draft_text);
            draft(&mut c, later, 2000, &draft_text);
            let work = started.then(|| c.next_translation(later).unwrap());
            let reply = "As the screen turns back on...";
            if visible {
                assert!(c.translated(work.as_ref().unwrap(), Ok(reply.into())));
            }
            match change {
                "" => {
                    c.invalidate_preview(InputSource::System, 1, "");
                }
                "꺼짐" => draft(&mut c, later, 3000, "화면이 다시 꺼지면서 설정이"),
                suffix => draft(&mut c, later, 3000, &format!("{lead} {suffix}")),
            }
            if !visible && let Some(work) = work {
                assert!(!c.translated(&work, Ok(reply.into())));
            }
            assert!(c.views()[0].korean.is_empty());
            assert!(c.next_translation(later + UPDATE_INTERVAL).is_none());
            let final_text = "화면이 다시 꺼지면서 설정이 사라졌어요.";
            c.ingest(1, 0, 4000, true, final_text, vec![], false, later);
            assert_eq!(
                c.next_translation(later + UPDATE_INTERVAL).unwrap().text,
                final_text
            );
        }
    }
}

#[test]
fn only_a_matching_demonstrative_can_contract_in_a_visible_lead() {
    let now = Instant::now();
    let later = now + UPDATE_INTERVAL;
    let mut c = whisper_captions();
    draft(&mut c, now, 1000, "저희가 그러한 자료를 보면서 이전에");
    draft(
        &mut c,
        later,
        2000,
        "저희가 그러한 자료를 보면서 이전에 김 선생님이",
    );
    let lead = c.next_translation(later).unwrap();
    assert_eq!(lead.text, "저희가 그러한 자료를 보면서...");
    let result = "As we look at those materials...";
    assert!(c.translated(&lead, Ok(result.into())));
    draft(
        &mut c,
        later,
        3000,
        "저희가 그런 자료를 보면서 이전에 김 선생님이 작업한",
    );
    assert_eq!(c.views()[0].korean, result);
    assert!(c.next_translation(later + UPDATE_INTERVAL).is_none());
    draft(
        &mut c,
        later,
        4000,
        "저희가 이런 자료를 보면서 이전에 김 선생님이 작업한",
    );
    assert!(c.views()[0].korean.is_empty());
    for (long, short) in [("이러한", "이런"), ("그러한", "그런"), ("저러한", "저런")]
    {
        let prefix = format!("{long} 말을 들으면서");
        let revised = format!("{short} 말을 들으면서");
        assert!(retains_lead(&prefix, &revised, true));
        assert!(retains_lead(&revised, &prefix, true));
        assert!(!retains_lead(&prefix, &revised, false));
        assert!(!retains_lead(
            &prefix,
            &format!("{revised} 아니 잠깐"),
            true
        ));
        assert!(!retains_lead(&prefix, &format!("{revised}도"), true));
        assert!(!retains_lead(&prefix, short, true));
    }
}

#[test]
fn stopping_skips_new_queued_and_in_flight_leads_but_keeps_final_work() {
    let now = Instant::now();
    let later = now + UPDATE_INTERVAL;
    let base = "설정이 다시 바뀌면서 자료가";
    let full = format!("{base} 사라졌습니다.");
    for stage in 0..4 {
        let mut c = whisper_captions();
        draft(&mut c, now, 1000, base);
        if stage == 0 {
            c.finish_leads();
        }
        draft(&mut c, later, 2000, &format!("{base} 모두"));
        let work = (stage >= 2).then(|| c.next_translation(later).unwrap());
        let reply = "As the settings change...";
        if stage == 3 {
            assert!(c.translated(work.as_ref().unwrap(), Ok(reply.into())));
        }
        c.finish_leads();
        assert!(c.next_translation(later).is_none());
        if stage == 2 {
            assert!(!c.translated(work.as_ref().unwrap(), Ok(reply.into())));
        }
        assert_eq!(c.views()[0].korean, if stage == 3 { reply } else { "" });
        c.ingest(1, 0, 3000, true, &full, vec![], false, later);
        assert_eq!(
            c.next_translation(later + UPDATE_INTERVAL).unwrap().text,
            full
        );
    }
}

#[test]
fn an_in_flight_lead_does_not_discard_the_first_full_sentence() {
    let now = Instant::now();
    let later = now + UPDATE_INTERVAL;
    let mut c = whisper_captions();
    draft(&mut c, now, 1000, "설정이 다시 바뀌면서 자료가");
    draft(&mut c, later, 2000, "설정이 다시 바뀌면서 자료가 모두");
    let lead = c.next_translation(later).unwrap();
    let full = "설정이 다시 바뀌면서 자료가 모두 사라집니다";
    draft(&mut c, later, 3000, full);
    draft(&mut c, later, 4000, full);
    assert!(c.translated(&lead, Ok("As the settings change...".into())));
    assert_eq!(
        c.next_translation(later + UPDATE_INTERVAL).unwrap().text,
        full
    );
}

#[test]
fn a_queued_lead_survives_growth_but_not_a_corrected_final() {
    let now = Instant::now();
    let later = now + UPDATE_INTERVAL;
    let mut c = whisper_captions();
    draft(&mut c, now, 1000, "화면이 다시 켜지면서 설정이");
    draft(&mut c, later, 2000, "화면이 다시 켜지면서 설정이 모두");
    assert!(
        c.next_translation_with_previews(later, false, true)
            .is_none()
    );
    draft(&mut c, later, 3000, "화면이 다시 켜지면서 설정이 모두 다시");
    let lead = c.next_translation(later).unwrap();
    assert_eq!(lead.text, "화면이 다시 켜지면서...");
    assert!(c.translated(&lead, Ok("As the screen turns back on...".into())));
    let first = "화면이 다시 켜지면서 설정이 모두 초기화됐어요.";
    c.ingest(1, 0, 4000, true, first, vec![], false, later);
    assert!(!c.views()[0].korean.is_empty());
    let pending = c.next_translation(later + UPDATE_INTERVAL).unwrap();
    let corrected = "화면이 다시 꺼지면서 설정이 모두 초기화됐어요.";
    c.ingest(1, 0, 4000, true, corrected, vec![], false, later);
    assert!(c.views()[0].clear_translation);
    assert!(c.views()[0].korean.is_empty());
    assert!(!c.translated(&pending, Ok("Obsolete.".into())));
    let current = c.next_translation(later + UPDATE_INTERVAL).unwrap();
    assert_eq!(current.text, corrected);
    c.translated(&current, Err("No translation".into()));
    assert!(c.views()[0].korean.is_empty());
    assert!(c.archive()[0].korean.is_empty());
}

#[test]
fn whisper_lead_yields_to_the_first_agreed_predicate() {
    let now = Instant::now();
    let mut c = whisper_captions();
    let mut assembler = crate::sentences::SentenceAssembler::default();
    assembler.english_target = true;
    let mut push = |c: &mut Captions, ms, text: &str| {
        let when = now + Duration::from_millis(ms);
        let piece = Piece {
            id: 1,
            start_ms: 0,
            end_ms: ms as i64,
            finality: Finality::Draft,
            text: text.to_string(),
        };
        for row in assembler.push(piece, when) {
            c.ingest_piece(InputSource::System, &row, vec![], false, when);
        }
        c.next_translation(when)
    };
    assert!(push(&mut c, 1000, "설정이 다시 바뀌면서 자료가").is_none());
    let lead = push(&mut c, 2000, "설정이 다시 바뀌면서 자료가 모두").unwrap();
    assert_eq!(lead.text, "설정이 다시 바뀌면서...");
    assert!(c.translated(&lead, Ok("As the settings change...".into())));
    let full = "설정이 다시 바뀌면서 자료가 모두 사라집니다";
    assert!(push(&mut c, 3000, full).is_none());
    assert_eq!(push(&mut c, 4000, full).unwrap().text, full);
}

#[test]
fn agreed_korean_predicate_previews_once_without_altering_the_transcript() {
    let now = Instant::now();
    let later = now + UPDATE_INTERVAL;
    let sentence = "이제 질문을 시작하겠습니다";
    for tail in ["", " 잠시 다음 자료를"] {
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        c.ingest(1, 0, 1000, false, sentence, vec![], false, now);
        assert!(c.next_translation(later).is_none());
        c.ingest(1, 0, 1000, false, sentence, vec![], false, later);
        assert!(c.next_translation(later).is_none());
        let draft = format!("{sentence}{tail}");
        c.ingest(1, 0, 2000, false, &draft, vec![], false, later);
        let (request, dispatch) = c
            .next_for_inputs(later, [true; 2], true, PreviewPolicy::Adaptive)
            .unwrap();
        assert!(!request.is_final);
        assert_eq!(request.text, sentence);
        assert!(dispatch.candidate_age.is_zero());
        assert_eq!(c.views()[0].english, draft);
        assert!(c.translated(&request, Ok("Let's start the questions.".into())));
        c.ingest(1, 0, 3000, false, &draft, vec![], false, later);
        assert!(c.next_translation(later + UPDATE_INTERVAL).is_none());
        let final_text = format!("{sentence}. 다음 화면을 보세요.");
        c.ingest(1, 0, 4000, true, &final_text, vec![], false, later);
        let confirmed = c.next_translation(later).unwrap();
        assert!(confirmed.is_final);
        assert_eq!(confirmed.text, final_text);
    }
}

#[test]
fn unpunctuated_korean_agreement_rejects_fragments_corrections_and_amounts() {
    for text in [
        "초안을 보겠습니다",
        "승인을 받기 전에 삭제하지",
        "승인하면 바로 배포합니다",
        "승인을 받기 전에 배포합니다",
        "보고서를 보내야 한다면",
        "우리는 그렇게 안 합니다",
        "지금은 계약을 못합니다",
        "지금은 계약할 수 없습니다",
        "그 자료가 아닙니다",
        "지금 서버를 끄지 마세요",
        "서버를 시작하지 않겠습니다",
        "가격은 총 300원입니다",
        "가격은 총 삼백만 원입니다",
        "작업자는 총 세 명입니다",
        "오늘 오후 두 시에 출발합니다",
        "Alex 팀에 전달하겠습니다",
        "김민수님께 바로 전달하겠습니다",
        "이제 자료를 보겠습니다 아니 다음에",
        "이제 자료를 보겠습니다 정정 다음에",
    ] {
        assert_eq!(agreed_korean_predicate(text, text), None, "{text}");
    }
    assert_eq!(
        agreed_korean_predicate("오늘 문서를 엽니다", "오늘 문서를 닫습니다"),
        None
    );
    for sentence in [
        "모티부터 질문을 이어 나가도록 하겠습니다",
        "모티프부터 질문을 이어 나가도록 하겠습니다",
    ] {
        assert_eq!(
            agreed_korean_predicate(sentence, &format!("{sentence} 먼저")),
            Some(sentence)
        );
    }
}

#[test]
fn korean_agreement_retracts_visible_and_pending_work() {
    let now = Instant::now();
    let later = now + UPDATE_INTERVAL;
    for visible in [false, true] {
        for corrected in [
            "지금 서버를 시작하지 않습니다",
            "지금 서버를 시작하겠습니다만",
            "지금 서버를 시작하겠습니다 아니 잠깐",
            "지금 서버를 시작하겠습니다 정정 잠깐",
        ] {
            let mut c = Captions {
                english_target: true,
                ..Default::default()
            };
            let sentence = "지금 서버를 시작하겠습니다";
            c.ingest(1, 0, 1200, false, sentence, vec![], false, now);
            c.ingest(1, 0, 2200, false, sentence, vec![], false, later);
            let work = c.next_translation(later).unwrap();
            if visible {
                assert!(c.translated(&work, Ok("I'll start the server.".into())));
            }
            c.ingest(1, 0, 3200, false, corrected, vec![], false, later);
            if !visible {
                assert!(!c.translated(&work, Ok("I'll start the server.".into())));
            }
            assert!(c.views()[0].korean.is_empty(), "{corrected}");
            assert!(c.next_translation(later + UPDATE_INTERVAL).is_none());
        }
    }
}

#[test]
fn hidden_korean_correction_cancels_work_and_requires_fresh_agreement() {
    let now = Instant::now();
    let sentence = "지금 서버를 시작하겠습니다";
    for visible in [false, true] {
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        let mut a = crate::sentences::SentenceAssembler::default();
        a.english_target = true;
        let mut update = |captions: &mut Captions, end_ms, text: &str| {
            let source = InputSource::System;
            let draft = Piece {
                id: 1,
                start_ms: 0,
                end_ms,
                text: text.into(),
                finality: Finality::Draft,
            };
            for piece in a.push(draft, now) {
                captions.ingest_piece(source, &piece, vec![], false, now);
            }
            if let Some(id) = a.invalidated_preview() {
                captions.invalidate_preview(source, id, &a.pending_text());
            }
        };
        let later = now + UPDATE_INTERVAL;
        update(&mut c, 1000, sentence);
        update(&mut c, 2000, sentence);
        let work = c.next_translation(later).unwrap();
        if visible {
            assert!(c.translated(&work, Ok("I'll start the server.".into())));
        }
        let growing = format!("{sentence} 잠시 다음");
        update(&mut c, 3000, &growing);
        assert!(c.next_translation(later + UPDATE_INTERVAL).is_none());
        update(&mut c, 4000, "지금 서버를 시작하지");
        assert_eq!(c.views()[0].english, growing);
        assert!(c.views()[0].korean.is_empty());
        if visible {
            assert!(c.views()[0].clear_translation);
        } else {
            assert!(!c.translated(&work, Ok("I'll start the server.".into())));
        }
        update(&mut c, 5000, sentence);
        assert!(c.next_translation(later + UPDATE_INTERVAL).is_none());
        update(&mut c, 6000, sentence);
        let retry = c.next_translation(later + UPDATE_INTERVAL).unwrap();
        assert_eq!(retry.text, sentence);
        assert_ne!(retry.revision, work.revision);
        assert!(!c.translated(&work, Ok("Obsolete.".into())));
    }
}

#[test]
fn deferred_korean_sentence_survives_a_longer_unfinished_tail() {
    let now = Instant::now();
    for tail in ["다음 안건으로 넘어가", "다음 안건으로 넘어가면, 우선"] {
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        let sentence = "먼저 자료를 읽으세요.";
        let draft = format!("{sentence} 다음 안건으로");
        c.ingest(1, 0, 1800, false, &draft, vec![], false, now);
        assert_eq!(c.entries[0].preview_text, sentence);
        assert!(c.next_translation_with_previews(now, false, true).is_none());

        let later = now + UPDATE_INTERVAL;
        let growing = format!("{sentence} {tail}");
        c.ingest(1, 0, 2400, false, &growing, vec![], false, later);
        assert_eq!(c.views()[0].english, growing);
        let work = c.next_translation_with_previews(later, true, true).unwrap();
        assert!(!work.is_final);
        assert_eq!(work.text, sentence);
        assert!(c.translated(&work, Ok("Read the materials first.".into())));
        assert!(c.next_translation(later).is_none());

        let full = format!("{sentence} 다음 안건으로 넘어가지 마세요.");
        c.ingest(1, 0, 3200, true, &full, vec![], false, later);
        let work = c
            .next_translation_with_previews(later, false, true)
            .unwrap();
        assert!(work.is_final);
        assert_eq!(work.text, full);
        let output = "Read the materials first. Do not move to the next item.";
        assert!(c.translated(&work, Ok(output.into())));
        assert!(c.next_translation(later + UPDATE_INTERVAL).is_none());
        assert_eq!(c.archive()[0].korean, output);
    }
}

#[test]
fn retracted_korean_boundary_cancels_queued_and_in_flight_previews() {
    let now = Instant::now();
    for dispatched in [false, true] {
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        let sentence = "먼저 자료를 읽으세요.";
        c.ingest(1, 0, 1500, false, sentence, vec![], false, now);
        let old = dispatched.then(|| c.next_translation(now).unwrap());
        let later = now + UPDATE_INTERVAL;
        let corrected = "먼저 자료를 읽으세요 다음";
        c.ingest(1, 0, 2100, false, corrected, vec![], false, later);
        if let Some(old) = old {
            assert!(!c.translated(&old, Ok("Read the materials first.".into())));
        }
        assert!(c.next_translation(later).is_none());
        assert!(c.views()[0].korean.is_empty());
        assert_eq!(c.views()[0].english, corrected);
    }
}

#[test]
fn korean_sentence_recovery_requires_a_safe_current_predicate() {
    let now = Instant::now();
    for (text, expected) in [
        ("다 같이 해요! 그리고, 다음", Some("다 같이 해요!")),
        (
            "모두 준비가 됐나요? 그리고, 다음",
            Some("모두 준비가 됐나요?"),
        ),
        ("승인을 받기 전에 배포하면. 그리고, 다음", None),
        ("이 파일을 삭제하지. 마세요, 다음", None),
        ("최소 할인율은 12. 그리고, 다음", None),
        ("이 파일은 사. 그리고, 다음", None),
        ("다음 회의는 다. 그리고, 다음", None),
        ("열두 시부터 시작하면, 다음", None),
    ] {
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        c.ingest(1, 0, 1600, false, text, vec![], false, now);
        let work = c.next_translation(now + UPDATE_INTERVAL);
        assert_eq!(work.as_ref().map(|w| w.text.as_str()), expected, "{text}");
    }
    let mut c = Captions {
        english_target: true,
        ..Default::default()
    };
    c.ingest(1, 0, 800, false, "자료 12", vec![], true, now);
    let correction = "먼저 자료를 읽으세요. 그리고, 다음";
    c.ingest(1, 0, 1600, false, correction, vec![], true, now);
    assert!(c.entries[0].risk_changed);
    assert!(c.next_translation(now + UPDATE_INTERVAL).is_none());
}

#[test]
fn a_clipped_korean_action_waits_for_the_prohibition_or_confirmation() {
    let now = Instant::now();
    let mut c = Captions {
        english_target: true,
        ..Default::default()
    };
    let clipped = "승인을 받기 전에는 배포암.";
    let full = "승인을 받기 전에는 배포하면 안 됩니다.";
    let second = now + Duration::from_secs(1);
    let third = second + Duration::from_secs(1);
    c.ingest(1, 0, 1000, false, "승인을 받기", vec![], false, now);
    assert!(c.next_translation(now + PREVIEW_INTERVAL).is_none());
    c.ingest(1, 0, 2000, false, clipped, vec![], false, second);
    assert!(c.next_translation(second + PREVIEW_INTERVAL).is_none());
    assert_eq!(c.views()[0].english, clipped);
    assert!(c.views()[0].status == CaptionStatus::Partial);
    c.ingest(1, 0, 3000, false, full, vec![], false, third);
    let work = c.next_translation_with_previews(third, true, true).unwrap();
    assert_eq!(work.text, full);
    assert!(!work.is_final);
    let output = "Do not deploy before approval.";
    assert!(c.translated(&work, Ok(output.into())));
    c.ingest(1, 0, 3600, true, full, vec![], false, third);
    assert!(c.next_translation(third).is_none());
    assert_eq!(c.archive()[0].korean, output);
    assert!(c.views()[0].status == CaptionStatus::Final);
}

#[test]
fn a_clipped_condition_keeps_the_earlier_sentence_and_reports_final_failures() {
    let now = Instant::now();
    let mut c = Captions {
        english_target: true,
        ..Default::default()
    };
    let prefix = "먼저 자료를 읽으세요.";
    let source = format!("{prefix} 회의가 끝나기 전에 제출.");
    c.ingest(1, 0, 2400, false, &source, vec![], false, now);
    let first = c.next_translation(now).unwrap();
    assert_eq!(first.text, prefix);
    let good = "Read the materials first.";
    assert!(c.translated(&first, Ok(good.into())));
    let later = now + UPDATE_INTERVAL;
    c.ingest(1, 0, 2600, false, &source, vec![], false, later);
    assert!(c.next_translation(later).is_none());
    assert_eq!(c.views()[0].korean, good);
    c.ingest(1, 0, 2800, true, &source, vec![], false, later);
    let work = c.next_translation(later).unwrap();
    assert!(work.is_final);
    assert_eq!(work.text, source);
    assert!(c.translated(&work, Err(crate::translation::INVALID_ENGLISH.into())));
    assert!(c.views()[0].status == CaptionStatus::Uncertain);
    assert_eq!(c.views()[0].korean, good);
    assert_eq!(c.views()[0].reason, crate::translation::INVALID_ENGLISH);
}

#[test]
fn ordinary_korean_predicates_keep_their_first_preview() {
    for clipped in [
        "회의가 끝나기 전에",
        "업무를 마치기 전에는 퇴근하면",
        "업무를 마치기 전에는 퇴근하면 안",
        "집에 가기 전에 연락하지 못",
    ] {
        assert!(pending_korean_before(clipped), "{clipped}");
    }
    for text in [
        "다 같이 해요.",
        "늦기 전에 와.",
        "집에 가기 전에 쉬자.",
        "시작하기 전에는 기다려요.",
        "회의가 끝나기 전에는 제출합니다.",
        "시작하기 전에 확인했나요?",
    ] {
        let now = Instant::now();
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        c.ingest(1, 0, 1500, false, text, vec![], false, now);
        let ready = if text.ends_with('?') {
            now + PREVIEW_INTERVAL
        } else {
            now
        };
        assert_eq!(c.next_translation(ready).unwrap().text, text);
    }
}

#[test]
fn clipped_topic_drafts_preserve_the_source_and_release_the_full_clause() {
    let now = Instant::now();
    for (anchor, draft, topic, full) in [
        (
            "이.",
            "이 파일은 사.",
            "이 파일은...",
            "이 파일은 삭제하지 마십시오.",
        ),
        (
            "다음.",
            "다음 회의는 화.",
            "다음 회의는...",
            "다음 회의는 화요일이 아니다.",
        ),
        (
            "최소.",
            "최소 할인율은 12.",
            "최소 할인율은...",
            "최소 할인율은 12.5퍼센트.",
        ),
    ] {
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        c.ingest(1, 0, 500, false, anchor, vec![], false, now);
        let first = now + Duration::from_millis(500);
        c.ingest(1, 0, 1000, false, draft, vec![], false, first);
        assert_eq!(c.entries[0].english, draft);
        let work = c.next_translation_with_previews(first, true, true).unwrap();
        assert_eq!(work.text, topic);
        assert!(c.translated(&work, Ok("Topic...".into())));
        let second = first + PREVIEW_INTERVAL;
        c.ingest(1, 0, 1500, false, full, vec![], false, second);
        let next = c
            .next_translation_with_previews(second, true, true)
            .unwrap();
        assert_eq!(next.text, full);
        c.ingest(1, 0, 2000, true, draft, vec![], false, second);
        assert!(!c.translated(&next, Ok("Old".into())));
        let confirmed = c.next_translation(second).unwrap();
        assert_eq!(confirmed.text, draft);
        assert!(confirmed.is_final);
    }
    for text in [
        "이 파일은 안.",
        "이 파일은 못.",
        "이 파일은 열림.",
        "이 파일은 사?",
        "이 파일은 3.5.",
        "이 파일은 3개.",
        "이 파일은 사",
        "이 파일은 잘 돼.",
    ] {
        assert_eq!(korean_topic("이.", text), None, "{text}");
    }
    assert_eq!(korean_topic("저.", "이 파일은 사."), None);
}

#[test]
fn a_forced_flush_is_not_a_confirmed_polite_reply() {
    let now = Instant::now();
    let mut c = Captions {
        english_target: true,
        ..Default::default()
    };
    let piece = Piece {
        id: 1,
        start_ms: 0,
        end_ms: 900,
        finality: Finality::LocalOnly,
        text: "감사합니다.".into(),
    };
    c.ingest_piece(InputSource::System, &piece, vec![], false, now);
    assert!(c.next_translation(now).is_none());
    assert!(c.next_translation(now + FRAGMENT_GRACE).is_some());
}

#[test]
fn a_retracted_topic_cannot_survive_a_failed_replacement() {
    let now = Instant::now();
    let mut c = Captions {
        english_target: true,
        ..Default::default()
    };
    c.ingest(1, 0, 500, false, "이.", vec![], false, now);
    c.ingest(1, 0, 1000, false, "이 파일은 사.", vec![], false, now);
    let first = c.next_translation(now + PREVIEW_INTERVAL).unwrap();
    assert!(c.translated(&first, Ok("This file is...".into())));
    let later = now + UPDATE_INTERVAL;
    c.ingest(
        1,
        0,
        1500,
        true,
        "이 비용은 십만 원입니다.",
        vec![],
        false,
        later,
    );
    assert!(c.views()[0].clear_translation);
    assert!(!c.translated(&first, Ok("This file is...".into())));
    let corrected = c.next_translation(later).unwrap();
    assert!(c.translated(&corrected, Err("실패".into())));
    assert!(c.views()[0].korean.is_empty());
    assert!(c.views()[0].clear_translation);
}

#[test]
fn a_pending_topic_cannot_replace_a_confirmed_count() {
    let now = Instant::now();
    let mut c = Captions {
        english_target: true,
        ..Default::default()
    };
    let text = "최소 할인율은 12.";
    c.ingest(1, 0, 500, false, "최소.", vec![], false, now);
    c.ingest(1, 0, 1000, false, text, vec![], false, now);
    let topic = c.next_translation(now + PREVIEW_INTERVAL).unwrap();
    assert_eq!(topic.text, "최소 할인율은...");
    let later = now + UPDATE_INTERVAL;
    c.ingest(1, 0, 1400, true, text, vec![], false, later);
    assert!(!c.translated(&topic, Ok("The minimum discount rate is...".into())));
    let work = c.next_translation(later).unwrap();
    assert!(work.is_final);
    assert_eq!(work.text, text);
    assert!(c.translated(&work, Ok("The minimum discount rate is 12.".into())));
    assert_eq!(c.archive()[0].korean, "The minimum discount rate is 12.");
}

#[test]
fn a_growing_amount_keeps_one_topic_until_the_count_is_clear() {
    let now = Instant::now();
    let mut c = Captions {
        english_target: true,
        ..Default::default()
    };
    c.ingest(1, 0, 500, false, "현재 예산.", vec![], false, now);
    let t = now + PREVIEW_INTERVAL;
    c.ingest(1, 0, 1000, false, "현재 예산은 이천.", vec![], false, t);
    let topic = c.next_translation(t).unwrap();
    assert_eq!(topic.text, "현재 예산은...");
    assert!(c.translated(&topic, Ok("The current budget is...".into())));
    let t = t + PREVIEW_INTERVAL;
    c.ingest(
        1,
        0,
        1500,
        false,
        "현재 예산은 이 천만 원이죠.",
        vec![],
        false,
        t,
    );
    assert!(c.next_translation(t).is_none());
    c.ingest(
        1,
        0,
        2000,
        false,
        "현재 예산은 2천만 원입니다.",
        vec![],
        false,
        t,
    );
    assert_eq!(
        c.next_translation_with_previews(t, true, true)
            .unwrap()
            .text,
        "현재 예산은 2천만 원입니다."
    );
}

#[test]
fn korean_predicate_refreshes_the_full_draft_at_normal_spacing() {
    for tail in ["있습니다.", "필요합니다.", "있어서", "있습니다만."] {
        let mut c = Captions {
            english_target: true,
            ..Default::default()
        };
        let now = Instant::now();
        let first = "이번 회의에서 검토할 새로운 계획이 있습니다.";
        let second = "이번 회의에서 검토할 새로운 계획이 있습니다. 먼저 자료 확인이 필요합니다.";
        c.ingest(1, 0, 1200, false, first, vec![], false, now);
        let work = c.next_translation(now + PREVIEW_INTERVAL).unwrap();
        assert!(c.translated(&work, Ok("To review at this meeting".into())));
        let later = now + PREVIEW_INTERVAL * 2 + UPDATE_INTERVAL;
        c.ingest(1, 0, 2800, false, second, vec![], false, later);
        let work = c.next_translation(later).unwrap();
        assert!(c.translated(&work, Ok("A new plan to review at this meeting".into())));
        let ready = later + UPDATE_INTERVAL;
        let draft = format!("{second} 별도 예산이 {tail}");
        c.ingest(1, 0, 3500, false, &draft, vec![], false, later);
        assert!(
            c.next_translation_with_previews(ready - Duration::from_millis(1), true, true)
                .is_none()
        );
        assert!(
            c.next_translation_with_previews(ready, false, true)
                .is_none()
        );
        let next = c.next_translation_with_previews(ready, true, true);
        if matches!(tail, "있어서" | "있습니다만.") {
            assert!(next.is_none());
            continue;
        }
        let next = next.unwrap();
        assert!(!next.is_final);
        assert_eq!(next.text, draft);
        let corrected = format!("{second} 별도 예산이 없습니다.");
        c.ingest(1, 0, 3900, true, &corrected, vec![], false, ready);
        assert!(!c.translated(&next, Ok("There is a plan.".into())));
        let final_work = c.next_translation(ready).unwrap();
        assert!(final_work.is_final);
        assert_eq!(final_work.text, corrected);
    }
}

#[test]
fn a_growing_scale_keeps_the_direction_until_the_unit_is_known() {
    let now = Instant::now();
    let mut c = Captions::default();
    let start = "Revenue rose to two billion.";
    c.ingest(1, 0, 1500, false, start, vec![], false, now);
    let work = c.next_translation(now + PREVIEW_INTERVAL).unwrap();
    assert_eq!(work.text, "Revenue rose...");
    assert!(c.translated(&work, Ok("수익이 증가했다...".into())));
    let mut later = now + UPDATE_INTERVAL;
    for tail in [
        "four hundred",
        "four hundred and seven",
        "four hundred and seventy million",
    ] {
        let text = format!("Revenue rose to two billion {tail}.");
        c.ingest(1, 0, 2500, false, &text, vec![], false, later);
        assert!(
            c.next_translation_with_previews(later, true, true)
                .is_none()
        );
        assert_eq!(c.views()[0].english, text);
        later += UPDATE_INTERVAL;
    }
    for text in [
        "Revenue rose to two billion won",
        "Revenue rose to two billion four",
        "Revenue rose to 2 billion 470.",
    ] {
        c.ingest(1, 0, 3000, false, text, vec![], false, later);
        assert!(
            c.next_translation_with_previews(later, true, true)
                .is_none()
        );
    }
    let full = "Revenue rose to two billion four hundred and seventy million won.";
    c.ingest(1, 0, 4300, false, full, vec![], false, later);
    assert_eq!(
        c.next_translation_with_previews(later, true, true)
            .unwrap()
            .text,
        full
    );
    let mut c = Captions::default();
    c.ingest(2, 0, 1500, false, start, vec![], false, now);
    c.ingest(2, 0, 1600, true, start, vec![], false, later);
    assert_eq!(c.next_translation(later).unwrap().text, start);
    for complete in [
        "Revenue fell to 2 million yen.",
        "It rose to two billion users.",
        "Costs fell to 3 percent.",
        "We agreed to two million.",
        "She said “Revenue rose to two million.”",
    ] {
        assert!(crate::translation::amount::pending_scale_direction(complete).is_none());
    }
}

#[test]
fn a_scale_retracts_an_earlier_amount_and_cancels_stale_work() {
    for shown in [true, false] {
        let mut c = Captions::default();
        let now = Instant::now();
        c.ingest(
            1,
            0,
            1000,
            false,
            "revenue rose to two.",
            vec![],
            false,
            now,
        );
        let amount = c.next_translation(now + PREVIEW_INTERVAL).unwrap();
        if shown {
            assert!(c.translated(&amount, Ok("수익이 2로 증가했다.".into())));
        }
        let later = now + UPDATE_INTERVAL;
        c.ingest(
            1,
            0,
            1500,
            false,
            "Revenue rose to two billion.",
            vec![],
            false,
            later,
        );
        assert!(!c.translated(&amount, Ok("수익이 2로 증가했다.".into())));
        assert!(c.views()[0].korean.is_empty());
        let draft = c.next_translation(later).unwrap();
        if shown {
            assert!(c.translated(&draft, Ok("수익이 증가했다...".into())));
        }
        let final_text = if shown {
            "Revenue fell to two billion won."
        } else {
            "Revenue rose to two billion won."
        };
        c.ingest(1, 0, 2000, true, final_text, vec![], false, later);
        assert!(!c.translated(&draft, Ok("수익이 증가했다...".into())));
        let final_work = c.next_translation(later).unwrap();
        assert!(c.translated(&final_work, Err("실패".into())));
        assert!(c.views()[0].korean.is_empty());
    }
}

#[test]
fn a_corrected_quantity_hides_the_old_translation_until_a_successful_retry() {
    for (english, original, prior, corrected, replacement) in [
        (
            false,
            "The margin was 32%.",
            "마진은 32%였습니다.",
            "The margin was 32.3%.",
            "마진은 32.3%였습니다.",
        ),
        (
            true,
            "저장 시간은 15초입니다.",
            "The save time is 15 seconds.",
            "저장 시간은 15분입니다.",
            "The save time is 15 minutes.",
        ),
        (
            false,
            "The save time is 15 seconds.",
            "저장 시간은 15초입니다.",
            "The save time is 15 minutes.",
            "저장 시간은 15분입니다.",
        ),
    ] {
        let mut c = Captions {
            english_target: english,
            ..Default::default()
        };
        let now = Instant::now();
        let next = |c: &mut Captions| {
            let mut work = c.next_translation(now).unwrap();
            work.diagnostics.english_target = english;
            work
        };
        c.ingest(1, 0, 1500, true, original, vec![], false, now);
        let first = next(&mut c);
        assert!(c.translated(&first, Ok(prior.into())));
        assert_eq!(c.views()[0].korean, prior);
        c.ingest(1, 0, 1700, true, corrected, vec![], false, now);
        let hidden = |c: &Captions| {
            let view = c.views();
            assert!(view[0].clear_translation && view[0].korean.is_empty());
            assert_eq!(view[0].english, corrected);
            let snapshot = c.recent(None).next().unwrap();
            assert!(snapshot.clear_translation && snapshot.target.is_empty());
            let eval = c.evaluation_snapshot().next().unwrap();
            assert!(eval.korean.is_empty() && eval.translation_was_final.is_none());
            assert_eq!(eval.json()["clear_translation"], true);
            assert!(c.archive()[0].korean.is_empty());
        };
        hidden(&c);
        let work = next(&mut c);
        assert_eq!(work.text, corrected);
        assert!(c.translated(&work, Err("failed".into())));
        hidden(&c);
        c.retry_failed_translations();
        hidden(&c);
        let repeated = next(&mut c);
        assert!(c.translated(&repeated, Ok(prior.into())));
        hidden(&c);
        assert!(c.views()[0].status == CaptionStatus::Uncertain);
        assert!(c.next_translation(now).is_none());
        c.retry_failed_translations();
        let retry = next(&mut c);
        assert!(!c.translated(&first, Ok(prior.into())));
        assert!(c.translated(&retry, Ok(replacement.into())));
        let row = c.views();
        assert_eq!(row[0].korean, replacement);
        assert!(row[0].revised && !row[0].clear_translation);
        assert!(row[0].status == CaptionStatus::Final);
        assert_eq!(c.archive()[0].korean, replacement);
    }
}

#[test]
fn a_new_scale_invalidates_a_numeric_prefix_even_before_its_result_arrives() {
    let mut c = Captions::default();
    let now = Instant::now();
    c.ingest(1, 0, 1600, false, "It was 2.", vec![], false, now);
    let ready = now + PREVIEW_INTERVAL;
    let early = c.next_translation(ready).unwrap();
    let corrected = "It was 2 million dollars.";
    c.ingest(1, 0, 2800, true, corrected, vec![], false, ready);
    assert!(!c.translated(&early, Ok("2였습니다.".into())));
    assert!(c.views()[0].korean.is_empty());
    assert_eq!(c.next_translation(ready).unwrap().text, corrected);
}

#[test]
fn a_wrong_numeric_replacement_cannot_republish_the_withdrawn_amount() {
    let mut c = Captions::default();
    let now = Instant::now();
    c.ingest(1, 0, 1500, true, "The margin was 32%.", vec![], false, now);
    let first = c.next_translation(now).unwrap();
    assert!(c.translated(&first, Ok("마진은 32%였습니다.".into())));
    c.ingest(
        1,
        0,
        1700,
        true,
        "The margin was 32.3%.",
        vec![],
        false,
        now,
    );
    let next = c.next_translation(now).unwrap();
    assert!(c.translated(&next, Ok("마진은 32%였습니다.".into())));
    let view = c.views();
    assert!(view[0].status == CaptionStatus::Uncertain);
    assert!(view[0].clear_translation && view[0].korean.is_empty());
    assert!(c.archive()[0].korean.is_empty());
    assert!(c.next_translation(now).is_none());
    c.retry_failed_translations();
    let retry = c.next_translation(now).unwrap();
    assert!(c.translated(&retry, Ok("마진은 32.3%였습니다.".into())));
    assert_eq!(c.views()[0].korean, "마진은 32.3%였습니다.");
}

#[test]
fn a_hidden_quantity_does_not_block_a_new_stable_prefix() {
    let mut c = Captions::default();
    let now = Instant::now();
    c.ingest(1, 0, 1500, false, "We plan to spend 5.", vec![], false, now);
    let first = c.next_translation(now + PREVIEW_INTERVAL).unwrap();
    assert!(c.translated(&first, Ok("5를 지출할 계획입니다.".into())));
    c.ingest(
        1,
        0,
        2800,
        false,
        "We plan to spend six",
        vec![],
        false,
        now,
    );
    c.ingest(
        1,
        0,
        3400,
        false,
        "We plan to spend 5 million dollars",
        vec![],
        false,
        now,
    );
    let later = now + Duration::from_secs(5);
    let prefix = c.next_translation(later).unwrap();
    assert_eq!(prefix.text, "We plan to spend");
    assert!(c.translated(&prefix, Ok("지출할 계획입니다.".into())));
    assert!(c.next_translation(later).is_none());
}

#[test]
fn a_later_numeric_revision_keeps_the_compatible_request_in_flight() {
    let mut c = Captions::default();
    let now = Instant::now();
    c.ingest(1, 0, 1500, false, "The rate is 32%.", vec![], false, now);
    let first = c.next_translation(now + PREVIEW_INTERVAL).unwrap();
    c.ingest(
        1,
        0,
        2100,
        false,
        "The rate is 32% and 50%.",
        vec![],
        false,
        now,
    );
    c.ingest(
        1,
        0,
        2400,
        false,
        "The rate is 32% and 51%.",
        vec![],
        false,
        now,
    );
    assert!(c.translated(&first, Ok("비율은 32%입니다.".into())));
    assert_eq!(c.views()[0].korean, "비율은 32%입니다.");
    assert!(!c.views()[0].clear_translation);
}
