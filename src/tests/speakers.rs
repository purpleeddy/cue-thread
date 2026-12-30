use super::*;
use std::collections::HashSet;

#[test]
fn brief_enrollment_requires_two_consistent_and_distinct_halves() {
    let mut voices = Voices::default();
    let voice = |x: f32| vec![x, (1.0 - x * x).sqrt()];
    voices.classify(voice(1.0), Sample::Full).unwrap();
    let pcm = vec![0; 3_600 * SAMPLES_PER_MS];
    let check = |a, b| {
        let mut halves = [a, b].into_iter();
        voices
            .distinct_halves(&voice(0.4), &pcm, |_| Ok(halves.next().unwrap()))
            .unwrap()
    };
    assert!(check(voice(0.41), voice(0.2)));
    assert!(!check(voice(0.41), voice(0.36)));
    assert!(!check(voice(0.6), voice(0.0)));
    assert!(!check(voice(0.25), vec![0.0, -1.0]));
    assert!(!check(voice(0.25), Vec::new()));
    let skip = |_: &[i16]| panic!("skip additional inference");
    assert!(!voices.distinct_halves(&voice(0.51), &pcm, skip).unwrap());
    assert!(
        !voices
            .distinct_halves(&voice(0.4), &pcm[..16_000], skip)
            .unwrap()
    );
    assert_eq!(voices.profiles.len(), 1);
}

#[test]
fn optional_speech_gate_does_not_run_without_a_profile_or_change_learning() {
    assert!(speech_supported_label(None, || panic!("no assigned label")).is_none());
    let mut voices = Voices::default();
    let profile = voices.classify(vec![1.0, 0.0], Sample::Full).unwrap();
    let id = profile.id.clone();
    assert!(speech_supported_label(Some(profile), || Some(false)).is_none());
    assert_eq!(voices.profiles.len(), 1);
    let returning = voices.classify(vec![1.0, 0.0], Sample::KnownOnly).unwrap();
    assert_eq!(returning.id, id);
    let kept = speech_supported_label(Some(returning), || None).unwrap();
    assert_eq!(kept.id, id);
    assert!(speech_supported_label(Some(kept), || Some(true)).is_some());
}

#[test]
fn short_experiment_respects_runtime_minimum_and_preserves_default() {
    assert_eq!(minimum_for_policy(false), 1_300);
    assert_eq!(minimum_for_policy(true), 900);
    assert_eq!(minimum_for_policy(true) as usize * SAMPLES_PER_MS, 14_400);
}

#[test]
fn experimental_short_turn_only_matches_known_voice_without_learning() {
    let mut voices = Voices::default();
    let profile = voices.classify(vec![1.0, 0.0, 0.0], Sample::Full).unwrap();
    voices.classify(vec![0.0, 1.0, 0.0], Sample::Full).unwrap();
    let centroids = voices
        .profiles
        .iter()
        .map(|(_, centroid)| centroid.clone())
        .collect::<Vec<_>>();
    let matched = voices
        .classify_with_adaptation(
            normalize(vec![1.0, 0.15, 0.0]).unwrap(),
            Sample::KnownOnly,
            false,
        )
        .unwrap();
    assert_eq!(matched.id, profile.id);
    assert_eq!(voices.profiles.len(), 2);
    assert_eq!(
        voices
            .profiles
            .iter()
            .map(|(_, centroid)| centroid.clone())
            .collect::<Vec<_>>(),
        centroids
    );
    assert!(
        voices
            .classify_with_adaptation(vec![0.0, 0.0, 1.0], Sample::KnownOnly, false)
            .is_none()
    );
    assert_eq!(voices.profiles.len(), 2);
}

#[test]
fn experimental_short_turn_keeps_confidence_and_ambiguity_gates() {
    let mut voices = Voices::default();
    voices.classify(vec![1.0, 0.0, 0.0], Sample::Full).unwrap();
    voices.classify(vec![0.0, 1.0, 0.0], Sample::Full).unwrap();
    assert!(
        voices
            .classify_with_adaptation(
                normalize(vec![1.0, 1.0, 0.0]).unwrap(),
                Sample::KnownOnly,
                false
            )
            .is_none()
    );
    let weak = vec![0.54, 0.0, (1.0_f32 - 0.54_f32.powi(2)).sqrt()];
    assert!(
        voices
            .classify_with_adaptation(weak, Sample::KnownOnly, false)
            .is_none()
    );
    assert_eq!(voices.profiles.len(), 2);
    let mut empty = Voices::default();
    assert!(
        empty
            .classify_with_adaptation(vec![1.0, 0.0], Sample::KnownOnly, false)
            .is_none()
    );
    assert!(empty.profiles.is_empty());
}

#[test]
fn a_returning_speaker_keeps_their_profile() {
    let mut voices = Voices::default();
    let first = voices.classify(vec![1.0, 0.0], Sample::Full).unwrap();
    let second = voices.classify(vec![0.0, 1.0], Sample::Full).unwrap();
    let returning = voices
        .classify(normalize(vec![1.0, 0.15]).unwrap(), Sample::KnownOnly)
        .unwrap();
    assert_ne!(first.name, second.name);
    assert_eq!(
        (first.id, first.name, first.avatar, first.color),
        (
            returning.id,
            returning.name,
            returning.avatar,
            returning.color
        )
    );
}

#[test]
fn nicknames_name_the_avatar_beside_them_and_never_repeat() {
    let mut voices = Voices::default();
    let profiles = (0..MAX_PROFILES)
        .map(|_| {
            let profile = voices.new_profile();
            let embedding = vec![voices.profiles.len() as f32];
            voices.profiles.push((profile.clone(), embedding));
            profile
        })
        .collect::<Vec<_>>();
    let names = profiles
        .iter()
        .map(|profile| profile.name.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(names.len(), MAX_PROFILES);
    for profile in &profiles {
        let (adjective, subject) = profile.name.split_once(' ').unwrap();
        assert!(ADJECTIVES.contains(&adjective), "{}", profile.name);
        assert_eq!(subject, SUBJECTS[usize::from(profile.avatar)]);
    }
    let avatars = profiles[..SUBJECTS.len()]
        .iter()
        .map(|profile| profile.avatar);
    assert_eq!(avatars.collect::<HashSet<_>>().len(), SUBJECTS.len());
}

#[test]
fn earlier_nicknames_read_in_todays_words_for_the_same_slot_and_avatar() {
    let profile = |name: String, avatar: usize| Profile {
        id: "1".into(),
        name,
        avatar: avatar as u8,
        color: 0,
    };
    let mut today = HashSet::new();
    for (slot, earlier) in EARLIER_ADJECTIVES.iter().enumerate() {
        for (avatar, subject) in EARLIER_SUBJECTS.iter().enumerate() {
            let mut shown = profile(format!("{earlier} {subject}"), avatar);
            shown.refresh_generated_name();
            assert_eq!(
                shown.name,
                format!("{} {}", ADJECTIVES[slot], SUBJECTS[avatar])
            );
            today.insert(shown.name.clone());
            // A name made today is left as it is.
            shown.refresh_generated_name();
            assert_eq!(
                shown.name,
                format!("{} {}", ADJECTIVES[slot], SUBJECTS[avatar])
            );
        }
    }
    assert_eq!(today.len(), ADJECTIVES.len() * SUBJECTS.len());
    // Names that do not match the earlier words for that avatar stay.
    for (name, avatar) in [
        ("은빛 고양이", 7),
        ("은빛 물고기", 12),
        ("은빛  물고기", 7),
        ("물고기", 7),
        ("김 팀장 물고기", 7),
        ("아주 은빛 물고기", 7),
    ] {
        let mut shown = profile(name.into(), avatar);
        shown.refresh_generated_name();
        assert_eq!(shown.name, name);
    }
}

#[test]
fn similar_candidate_scores_do_not_receive_a_name() {
    let mut voices = Voices::default();
    voices.classify(vec![1.0, 0.0, 0.0], Sample::Full).unwrap();
    voices.classify(vec![0.0, 1.0, 0.0], Sample::Full).unwrap();
    assert!(
        voices
            .classify(normalize(vec![1.0, 1.0, 0.0]).unwrap(), Sample::Full)
            .is_none()
    );
    assert!(
        voices
            .classify(vec![0.0, 0.0, 1.0], Sample::KnownOnly)
            .is_none()
    );
    assert_eq!(voices.profiles.len(), 2);
}

#[test]
fn short_followup_requires_a_recent_new_unambiguous_voice_without_learning() {
    let mut voices = Voices::default();
    let first = voices.classify(vec![1., 0., 0.], Sample::Full).unwrap();
    let mut turn = Unassigned {
        id: 1,
        epoch: 1,
        end_ms: 3000,
        preceding: None,
        known: 1,
        embedding: normalize(vec![0.33, 0.57, 0.75]).unwrap(),
    };
    let mut work = Work {
        session: 1,
        id: 2,
        stage: Stage::Final,
        source: InputSource::System,
        epoch: 1,
        end_ms: 13_000,
        pcm: vec![],
    };
    let second = voices.classify(vec![0., 1., 0.], Sample::Full).unwrap();
    assert!(turn.matches(&work, &second, &mut voices));
    assert_eq!(voices.profiles[1].1, vec![0., 1., 0.]);
    work.end_ms += 1;
    assert!(!turn.matches(&work, &second, &mut voices));
    work.end_ms = 8000;
    work.epoch = 2;
    assert!(!turn.matches(&work, &second, &mut voices));
    work.epoch = 1;
    turn.embedding = normalize(vec![1., 1., 0.]).unwrap();
    assert!(!turn.matches(&work, &second, &mut voices));
    turn.embedding = vec![1., 0., 0.];
    assert!(!turn.matches(&work, &first, &mut voices));
    assert_eq!(voices.profiles.len(), 2);
}

#[test]
fn full_followup_retries_a_known_voice_only_after_independent_confirmation() {
    let mut voices = Voices::default();
    let first = voices.classify(vec![1., 0., 0.], Sample::Full).unwrap();
    let second = voices.classify(vec![0., 1., 0.], Sample::Full).unwrap();
    let mut turn = Unassigned {
        id: 1,
        epoch: 1,
        end_ms: 3000,
        preceding: None,
        known: 2,
        embedding: normalize(vec![0.52, 0., 0.85]).unwrap(),
    };
    let mut work = Work {
        session: 1,
        id: 2,
        stage: Stage::Final,
        source: InputSource::System,
        epoch: 1,
        end_ms: 7000,
        pcm: vec![0; PROFILE_WINDOW],
    };
    assert!(!turn.matches(&work, &first, &mut voices));
    let followup = voices.classify(vec![0.8, 0., 0.6], Sample::Full).unwrap();
    assert_eq!(followup, first);
    let adapted = voices.profiles.clone();
    assert!(turn.matches(&work, &first, &mut voices));
    assert!(!turn.matches(&work, &second, &mut voices));
    work.pcm.pop();
    assert!(!turn.matches(&work, &first, &mut voices));
    work.pcm.push(0);
    work.end_ms -= 1;
    assert!(!turn.matches(&work, &first, &mut voices));
    work.end_ms += 1;
    turn.embedding = normalize(vec![1., 1., 0.]).unwrap();
    assert!(!turn.matches(&work, &first, &mut voices));
    assert_eq!(voices.profiles, adapted);
}

#[test]
fn borderline_match_requires_clear_separation_and_never_moves_the_profile() {
    let mut voices = Voices::default();
    let initial = vec![1., 0., 0.];
    let first = voices.classify(initial.clone(), Sample::Full).unwrap();
    voices.classify(vec![0., 1., 0.], Sample::Full).unwrap();
    let strong_lead = normalize(vec![0.52, 0.22, 0.825]).unwrap();
    assert!(
        voices
            .classify(strong_lead.clone(), Sample::KnownOnly)
            .is_none()
    );
    assert!(
        voices
            .classify(strong_lead.clone(), Sample::Brief)
            .is_none()
    );
    assert_eq!(
        voices.classify(strong_lead, Sample::Full).unwrap().id,
        first.id
    );
    assert_eq!(voices.profiles[0].1, initial);
    let weak_lead = normalize(vec![0.52, 0.42, 0.74]).unwrap();
    assert!(voices.classify(weak_lead, Sample::Full).is_none());
    assert_eq!(voices.profiles.len(), 2);
}

#[test]
fn a_handoff_requires_two_confident_voices_and_never_changes_profiles() {
    let mut voices = Voices::default();
    let first = vec![1., 0., 0.];
    let second = vec![0., 1., 0.];
    let ambiguous = normalize(vec![1., 1., 0.]).unwrap();
    let pcm = vec![0; 2 * MIN_BRIEF_MS * SAMPLES_PER_MS];
    let skip = |_: &[i16]| -> Result<Vec<f32>, String> { panic!("unnecessary extraction") };
    voices.classify(first.clone(), Sample::Full).unwrap();
    assert!(!voices.handoff(&first, &pcm, Stage::Final, skip).unwrap());
    voices.classify(second.clone(), Sample::Full).unwrap();
    let before = voices.profiles.clone();
    assert!(
        !voices
            .handoff(&first, &pcm[1..], Stage::Final, skip)
            .unwrap()
    );
    assert!(
        !voices
            .handoff(&ambiguous, &pcm, Stage::Final, skip)
            .unwrap()
    );
    assert!(
        voices
            .handoff(&first, &pcm, Stage::Final, |tail| {
                assert_eq!(tail.len(), pcm.len() / 2);
                Ok(vec![0.1, 1., 0.])
            })
            .unwrap()
    );
    for tail in [first.clone(), ambiguous, vec![0., 0., 1.], Vec::new()] {
        assert!(
            !voices
                .handoff(&first, &pcm, Stage::Final, |_| Ok(tail.clone()))
                .unwrap()
        );
    }
    assert!(
        voices
            .handoff(&first, &pcm, Stage::Final, |_| Err("worker".into()))
            .is_err()
    );
    assert_eq!(voices.profiles, before);
}

#[test]
fn a_competing_voice_at_the_end_can_withhold_a_preview() {
    let mut voices = Voices::default();
    let left = vec![1., 0.];
    let right = vec![0., 1.];
    let competing = normalize(vec![1., 0.6]).unwrap();
    let pcm = vec![0; PROFILE_WINDOW];
    let skip = |_: &[i16]| -> Result<Vec<f32>, String> { panic!("unnecessary preview extraction") };
    voices.classify(left.clone(), Sample::Full).unwrap();
    assert!(
        !voices
            .handoff(&competing, &pcm, Stage::Preview, skip)
            .unwrap()
    );
    voices.classify(right.clone(), Sample::Full).unwrap();
    assert!(!voices.handoff(&left, &pcm, Stage::Preview, skip).unwrap());
    assert!(
        !voices
            .handoff(&competing, &pcm[1..], Stage::Preview, skip)
            .unwrap()
    );
    let before = voices.profiles.clone();
    assert!(
        voices
            .handoff(&competing, &pcm, Stage::Preview, |tail| {
                assert_eq!(tail.len(), MIN_UTTERANCE_MS as usize * SAMPLES_PER_MS);
                Ok(right.clone())
            })
            .unwrap()
    );
    for tail in [left, vec![1., 1.], Vec::new()] {
        assert!(
            !voices
                .handoff(&competing, &pcm, Stage::Preview, |_| Ok(tail.clone()))
                .unwrap()
        );
    }
    assert_eq!(voices.profiles, before);
}

#[test]
fn disjoint_windows_catch_a_handoff_even_when_the_later_voice_dominates() {
    let mut voices = Voices::default();
    let a = vec![1., 0., 0.];
    let b = vec![0., 1., 0.];
    voices.classify(a.clone(), Sample::Full).unwrap();
    voices.classify(b.clone(), Sample::Full).unwrap();
    let before = voices.profiles.clone();
    let pcm = [1, 1, 1, 2, 2, 2];
    assert!(
        voices
            .disjoint_handoff(&b, &pcm, 3, Stage::Final, |samples| {
                Ok(if samples[0] == 1 {
                    a.clone()
                } else {
                    b.clone()
                })
            })
            .unwrap()
    );
    assert!(
        !voices
            .disjoint_handoff(&b, &pcm, 3, Stage::Final, |_| Ok(b.clone()))
            .unwrap()
    );
    let mut calls = 0;
    assert!(
        voices
            .disjoint_handoff(&b, &pcm, 3, Stage::Preview, |samples| {
                calls += 1;
                assert_eq!(samples, [2, 2, 2]);
                Ok(vec![0., 0., 1.])
            })
            .unwrap()
    );
    assert_eq!(calls, 1);
    assert_eq!(voices.profiles, before);
}

#[test]
fn preview_reuses_only_the_same_caption_and_audio_once_per_input() {
    let mut preview = PreviewCache::default();
    let mut work = Work {
        session: 1,
        id: 1,
        stage: Stage::Preview,
        source: InputSource::System,
        epoch: 1,
        end_ms: 4_000,
        pcm: vec![1; PROFILE_WINDOW],
    };
    let fresh = || Ok(vec![0., 1.]);
    let cached = || panic!("identical preview should avoid inference");
    for source in InputSource::ALL {
        work.source = source;
        preview
            .first(Some(&work), &work.pcm, || Ok(vec![2., 0.]))
            .unwrap();
    }
    work.stage = Stage::Final;
    for source in InputSource::ALL {
        work.source = source;
        assert_eq!(
            preview.first(Some(&work), &work.pcm, cached).unwrap(),
            Some(vec![1., 0.])
        );
        assert_eq!(
            preview.first(Some(&work), &work.pcm, fresh).unwrap(),
            Some(vec![0., 1.])
        );
    }
    for change in 0..4 {
        work.stage = Stage::Preview;
        preview
            .first(Some(&work), &work.pcm, || Ok(vec![1., 0.]))
            .unwrap();
        work.stage = Stage::Final;
        match change {
            0 => work.id += 1,
            1 => work.epoch += 1,
            2 => work.session += 1,
            _ => work.pcm[PROFILE_WINDOW - 1] += 1,
        }
        assert_eq!(
            preview.first(Some(&work), &work.pcm, fresh).unwrap(),
            Some(vec![0., 1.])
        );
    }
}

#[test]
fn similar_endpoints_with_conflicting_known_voices_never_label_or_learn() {
    let mut voices = Voices::default();
    voices.classify(vec![1., 0.], Sample::Full).unwrap();
    voices.classify(vec![0., 1.], Sample::Full).unwrap();
    let before = voices.profiles.clone();
    // The endpoints have cosine 0.80, yet their average strongly favors B.
    let a = vec![0.8, 0.6];
    let b = vec![0.28, 0.96];
    let pcm = vec![0; PROFILE_WINDOW * 3];
    for stage in [Stage::Preview, Stage::Final] {
        for samples in [PROFILE_WINDOW * 2, PROFILE_WINDOW * 3] {
            for (first, last) in [(&a, &b), (&b, &a)] {
                let result = voices
                    .classify_long(stage, &pcm[..samples], first.clone(), last.clone(), |_| {
                        panic!("a confirmed switch needs no middle inference")
                    })
                    .unwrap();
                assert!(result.is_none());
                assert_eq!(voices.profiles, before);
            }
        }
    }
}

#[test]
fn ambiguous_or_weak_endpoint_alone_does_not_establish_a_switch() {
    let pcm = vec![0; PROFILE_WINDOW * 3];
    let b = normalize(vec![0.28, 0.94, 0.2]).unwrap();
    // Both lean toward A, but one lacks the margin and the other the score.
    for uncertain in [vec![0.74, 0.68, 0.], vec![0.52, 0.32, 0.79]] {
        let a = normalize(uncertain).unwrap();
        for (first, last) in [(&a, &b), (&b, &a)] {
            let mut voices = Voices::default();
            voices.classify(vec![1., 0., 0.], Sample::Full).unwrap();
            let speaker = voices.classify(vec![0., 1., 0.], Sample::Full).unwrap();
            let result = voices
                .classify_long(Stage::Final, &pcm, first.clone(), last.clone(), |_| {
                    panic!("the endpoints do not confirm the same known voice")
                })
                .unwrap();
            assert_eq!(result, Some(speaker));
        }
    }
}

#[test]
fn long_caption_recovery_requires_three_known_matches_and_never_learns() {
    let mut voices = Voices::default();
    let a = vec![1., 0., 0.];
    let b = vec![0., 1., 0.];
    let first = vec![0.6, 0., 0.8];
    let last = vec![0.6, 0., -0.8];
    let pcm = vec![0; PROFILE_WINDOW * 3];
    let skip = |_: &[i16]| panic!("no middle inference needed");
    assert!(
        voices
            .classify_long(Stage::Final, &pcm, first.clone(), last.clone(), skip)
            .unwrap()
            .is_none()
    );
    assert!(voices.profiles.is_empty());
    let speaker = voices
        .classify_long(Stage::Final, &pcm, a.clone(), a.clone(), skip)
        .unwrap()
        .unwrap();
    voices.classify(b.clone(), Sample::Full).unwrap();
    let initial = voices.profiles.clone();
    assert!(
        voices
            .classify_long(Stage::Final, &pcm, first.clone(), b.clone(), skip)
            .unwrap()
            .is_none()
    );
    for middle in [b, vec![], vec![1., 1., 0.]] {
        assert!(
            voices
                .classify_long(Stage::Final, &pcm, first.clone(), last.clone(), |_| Ok(
                    middle
                ))
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(
        voices
            .classify_long(Stage::Final, &pcm, first, last, |_| Ok(a))
            .unwrap(),
        Some(speaker)
    );
    assert_eq!(voices.profiles, initial);
}

#[test]
fn long_caption_middle_requires_three_disjoint_windows() {
    let mut voices = Voices::default();
    let voice = vec![1., 0.];
    let speaker = voices.classify(voice.clone(), Sample::Full).unwrap();
    let first = vec![0.6, 0.8];
    let last = vec![0.6, -0.8];
    let mut pcm = vec![0; PROFILE_WINDOW * 3];
    pcm[PROFILE_WINDOW..2 * PROFILE_WINDOW].fill(1);
    assert!(
        voices
            .classify_long(
                Stage::Final,
                &pcm[..pcm.len() - 1],
                first.clone(),
                last.clone(),
                |_| {
                    panic!(
                        "a 12-second caption minus one sample cannot fit a disjoint middle window"
                    )
                }
            )
            .unwrap()
            .is_none()
    );
    let result = voices
        .classify_long(Stage::Final, &pcm, first, last, |middle| {
            assert_eq!(middle.len(), PROFILE_WINDOW);
            assert!(middle.iter().all(|sample| *sample == 1));
            Ok(voice)
        })
        .unwrap();
    assert_eq!(result, Some(speaker));
}

#[test]
fn returning_voice_withholds_only_confirmed_middle_switches_without_learning() {
    let pcm = vec![0; PROFILE_WINDOW * 3];
    let mut voices = Voices::default();
    let a = vec![1., 0., 0.];
    let b = vec![0., 1., 0.];
    let skip = |_: &[i16]| panic!("no possible middle check");
    let first = voices.classify(a.clone(), Sample::Full).unwrap();
    assert_eq!(
        voices
            .classify_long(Stage::Final, &pcm, a.clone(), a.clone(), skip)
            .unwrap(),
        Some(first.clone())
    );
    voices.classify(b.clone(), Sample::Full).unwrap();
    for (stage, samples) in [(Stage::Preview, pcm.len()), (Stage::Final, pcm.len() - 1)] {
        assert_eq!(
            voices
                .classify_long(stage, &pcm[..samples], a.clone(), a.clone(), skip)
                .unwrap(),
            Some(first.clone())
        );
    }
    let initial = voices.profiles.clone();
    let last = vec![0.8, 0., 0.6];
    assert!(
        voices
            .classify_long(Stage::Final, &pcm, a.clone(), last, |_| Ok(b))
            .unwrap()
            .is_none()
    );
    assert_eq!(voices.profiles, initial);
    for middle in [vec![], vec![1., 1., 0.], a.clone()] {
        assert_eq!(
            voices
                .classify_long(Stage::Final, &pcm, a.clone(), a.clone(), |_| Ok(middle))
                .unwrap(),
            Some(first.clone())
        );
    }
}

#[test]
fn clear_brief_match_requires_agreeing_full_turns_without_learning() {
    let mut voices = Voices::default();
    let first = voices.classify(vec![1., 0., 0.], Sample::Full).unwrap();
    let second = voices.classify(vec![0., 1., 0.], Sample::Full).unwrap();
    let profiles = voices.profiles.clone();
    let mut turn = Unassigned {
        id: 2,
        epoch: 1,
        end_ms: 7000,
        known: 2,
        preceding: Some(first.clone()),
        embedding: normalize(vec![0.52, 0.22, 0.825]).unwrap(),
    };
    let mut work = Work {
        session: 1,
        id: 3,
        stage: Stage::Final,
        source: InputSource::System,
        epoch: 1,
        end_ms: 11000,
        pcm: vec![0; PROFILE_WINDOW],
    };
    assert!(turn.matches(&work, &first, &mut voices));
    assert!(!turn.matches(&work, &second, &mut voices));
    work.id = 4;
    assert!(!turn.matches(&work, &first, &mut voices));
    work.id = 3;
    turn.preceding = Some(second);
    assert!(!turn.matches(&work, &first, &mut voices));
    turn.preceding = Some(first.clone());
    work.end_ms -= 1;
    assert!(!turn.matches(&work, &first, &mut voices));
    work.end_ms += 1;
    work.pcm.pop();
    assert!(!turn.matches(&work, &first, &mut voices));
    work.pcm.push(0);
    for v in [vec![0.52, 0.42, 0.74], vec![0., 0., 1.]] {
        turn.embedding = normalize(v).unwrap();
        assert!(!turn.matches(&work, &first, &mut voices));
    }
    assert_eq!(voices.profiles, profiles);
    let earlier = FullTurn {
        id: 1,
        epoch: 1,
        end_ms: 4000,
        profile: first,
    };
    work.pcm.resize(3000 * SAMPLES_PER_MS, 0);
    work.end_ms = 7000;
    assert!(!earlier.precedes(&work));
    work.id = 2;
    assert!(earlier.precedes(&work));
    work.end_ms -= 1;
    assert!(!earlier.precedes(&work));
    work.end_ms = 14001;
    assert!(!earlier.precedes(&work));
    work.end_ms = 7000;
    work.epoch += 1;
    assert!(!earlier.precedes(&work));
}
