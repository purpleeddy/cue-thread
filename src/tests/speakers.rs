use super::*;

#[test]
fn optional_speech_gate_does_not_run_without_a_profile_or_change_learning() {
    assert!(speech_supported_label(None, || panic!("no assigned label")).is_none());
    let mut voices = Voices::default();
    let profile = voices
        .classify(vec![1.0, 0.0], Some(NEW_SPEAKER_THRESHOLD))
        .unwrap();
    let id = profile.id.clone();
    assert!(speech_supported_label(Some(profile), || Some(false)).is_none());
    assert_eq!(voices.profiles.len(), 1);
    let returning = voices.classify(vec![1.0, 0.0], None).unwrap();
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
    let profile = voices
        .classify(vec![1.0, 0.0, 0.0], Some(NEW_SPEAKER_THRESHOLD))
        .unwrap();
    voices
        .classify(vec![0.0, 1.0, 0.0], Some(NEW_SPEAKER_THRESHOLD))
        .unwrap();
    let centroids = voices
        .profiles
        .iter()
        .map(|(_, centroid)| centroid.clone())
        .collect::<Vec<_>>();
    let matched = voices
        .classify_with_adaptation(normalize(vec![1.0, 0.15, 0.0]).unwrap(), None, false)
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
            .classify_with_adaptation(vec![0.0, 0.0, 1.0], None, false)
            .is_none()
    );
    assert_eq!(voices.profiles.len(), 2);
}

#[test]
fn experimental_short_turn_keeps_confidence_and_ambiguity_gates() {
    let mut voices = Voices::default();
    voices
        .classify(vec![1.0, 0.0, 0.0], Some(NEW_SPEAKER_THRESHOLD))
        .unwrap();
    voices
        .classify(vec![0.0, 1.0, 0.0], Some(NEW_SPEAKER_THRESHOLD))
        .unwrap();
    assert!(
        voices
            .classify_with_adaptation(normalize(vec![1.0, 1.0, 0.0]).unwrap(), None, false)
            .is_none()
    );
    let weak = vec![0.54, 0.0, (1.0_f32 - 0.54_f32.powi(2)).sqrt()];
    assert!(voices.classify_with_adaptation(weak, None, false).is_none());
    assert_eq!(voices.profiles.len(), 2);
    let mut empty = Voices::default();
    assert!(
        empty
            .classify_with_adaptation(vec![1.0, 0.0], None, false)
            .is_none()
    );
    assert!(empty.profiles.is_empty());
}

#[test]
fn a_returning_speaker_keeps_their_profile() {
    let mut voices = Voices::default();
    let first = voices
        .classify(vec![1.0, 0.0], Some(NEW_SPEAKER_THRESHOLD))
        .unwrap();
    let second = voices
        .classify(vec![0.0, 1.0], Some(NEW_SPEAKER_THRESHOLD))
        .unwrap();
    let returning = voices
        .classify(normalize(vec![1.0, 0.15]).unwrap(), None)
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
fn similar_candidate_scores_do_not_receive_a_name() {
    let mut voices = Voices::default();
    voices
        .classify(vec![1.0, 0.0, 0.0], Some(NEW_SPEAKER_THRESHOLD))
        .unwrap();
    voices
        .classify(vec![0.0, 1.0, 0.0], Some(NEW_SPEAKER_THRESHOLD))
        .unwrap();
    assert!(
        voices
            .classify(
                normalize(vec![1.0, 1.0, 0.0]).unwrap(),
                Some(NEW_SPEAKER_THRESHOLD)
            )
            .is_none()
    );
    assert!(voices.classify(vec![0.0, 0.0, 1.0], None).is_none());
    assert_eq!(voices.profiles.len(), 2);
}
