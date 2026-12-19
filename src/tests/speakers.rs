use super::*;
use std::collections::HashSet;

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
fn retry_requires_a_recent_new_unambiguous_voice_without_learning() {
    let mut voices = Voices::default();
    let first = voices.classify(vec![1., 0., 0.], Sample::Full).unwrap();
    let mut turn = Unassigned {
        id: 1,
        epoch: 1,
        end_ms: 3000,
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
