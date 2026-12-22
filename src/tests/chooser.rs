use super::*;
use crate::{Request, captions::Captions, session_store::Draft};
use std::time::{Duration, Instant};

fn inventory() -> Value {
    json!({
        "active":"small",
        "profiles":[
            {"id":"small","qwen":"asr","hy":"s","translation":"Small","installed":true},
            {"id":"large","qwen":"asr","hy":"l","translation":"Large","installed":true},
            {"id":"also-large","qwen":"asr","hy":"l","translation":"Large","installed":true},
            {"id":"missing","qwen":"asr","hy":"m","translation":"Missing","installed":false},
            {"id":"other","qwen":"other","hy":"x","translation":"Other","installed":true}
        ]
    })
}

fn select(chooser: &mut Chooser, id: &str, boundary: i64) {
    let choice = serde_json::from_value(json!({"id":id, "confirmed":false})).unwrap();
    chooser.select(choice, boundary);
}

#[test]
fn quick_choices_are_installed_unique_and_share_the_active_recognizer() {
    let mut chooser = Chooser::default();
    let mut data = inventory();
    chooser.inventory(&data);
    let view = chooser.view();
    assert_eq!(view["items"].as_array().unwrap().len(), 2);
    assert_eq!(view["selected"], "local:s");
    assert_eq!(view["default_local"], "local:s");
    assert_eq!(view["local_profile"], "small");
    for invalid in ["local:x", "local:m", "large", "local:../l", "claude:sonnet"] {
        select(&mut chooser, invalid, 0);
        chooser.pin(invalid.into());
    }
    assert_eq!(chooser.view(), view);
    data["profiles"][0]["installed"] = false.into();
    chooser.inventory(&data);
    assert_eq!(chooser.view()["selected"], "");
    assert!(chooser.view()["local_profile"].is_null());
    assert_eq!(chooser.view()["default_local"], "");
    assert_eq!(chooser.view()["items"], json!([]));
    assert!(
        crate::inventory::translation_paths(std::path::Path::new("."), "../invalid", || false)
            .is_none()
    );
    assert!(
        crate::inventory::translation_paths(std::path::Path::new("."), "accurate", || true)
            .is_none()
    );
}

#[test]
fn unavailable_and_failed_pairs_are_excluded_and_marginal_pairs_require_confirmation() {
    for (key, value) in [
        ("available", json!(false)),
        ("failed", json!(true)),
        ("suitability", json!("unsupported")),
        ("suitability", json!("possible_lag")),
    ] {
        let mut chooser = Chooser::default();
        let mut data = inventory();
        data["profiles"].as_array_mut().unwrap().truncate(2);
        data["profiles"][1][key] = value;
        chooser.inventory(&data);
        select(&mut chooser, "local:l", 0);
        assert_eq!(chooser.view()["selected"], "local:s");
        let choose = serde_json::from_value(json!({"id":"local:l","confirmed":true})).unwrap();
        chooser.select(choose, 1);
        let view = chooser.view();
        if data["profiles"][1]["suitability"] == "possible_lag" {
            assert_eq!(view["selected"], "local:l");
            assert!(view["items"][1]["warning"].is_string());
        } else {
            assert_eq!(view["selected"], "local:s");
            assert_eq!(view["items"].as_array().unwrap().len(), 1);
        }
    }
}

fn installed_catalog(active: &str, recommended: &str) -> Value {
    let mut data = crate::catalog::catalog().unwrap().clone();
    data["active"] = active.into();
    data["recommended"] = recommended.into();
    for p in data["profiles"].as_array_mut().unwrap() {
        p["installed"] = true.into();
    }
    data
}

#[test]
fn quick_switch_keeps_the_measured_recommendation_third_and_the_base_unchanged() {
    let mut chooser = Chooser::default();
    let mut data = installed_catalog("efficient", "accurate");
    data["profiles"][3]["suitability"] = "measured_good".into();
    let original = json!(["light", "efficient", "accurate", "advanced"]);
    data["tiers"] = original.clone();
    chooser.inventory(&data);
    for (hy, profile) in [("hy7q8", "maximum"), ("hy7iq2", "qwen17_hy7iq2")] {
        select(&mut chooser, &format!("local:{hy}"), 0);
        chooser.sync_comparison(&mut data);
        assert_eq!(chooser.view()["local_profile"], profile);
        assert_eq!(
            data["tiers"],
            json!(["light", "balanced", "accurate", profile])
        );
        assert_eq!(data["active"], "efficient");
        assert_eq!(data["recommended"], "accurate");

        // A fresh scan starts from the installed default.
        data["tiers"] = original.clone();
        chooser.inventory(&data);
        chooser.sync_comparison(&mut data);
        assert_eq!(data["tiers"][3], profile);
        select(&mut chooser, "local:hy18q4", 1);
        chooser.sync_comparison(&mut data);
        assert_eq!(data["tiers"], original);
    }
}

#[test]
fn temporary_load_warning_requires_confirmation_only_while_present() {
    let mut chooser = Chooser::default();
    let mut data = installed_catalog("efficient", "accurate");
    let warning = "지금은 메모리 여유가 적어요.";
    assert_eq!(data["profiles"][3]["id"], "accurate");
    data["profiles"][3]["suitability"] = "measured_good".into();
    data["profiles"][3]["load_warning"] = warning.into();
    chooser.inventory(&data);
    let before = chooser.view();
    let item = before["items"]
        .as_array()
        .unwrap()
        .iter()
        .position(|item| item["id"] == "local:hy18q8")
        .unwrap();
    assert_eq!(before["items"][item]["warning"], warning);
    select(&mut chooser, "local:hy18q8", 10);
    assert_eq!(chooser.view(), before);
    let confirmed = serde_json::from_value(json!({"id":"local:hy18q8","confirmed":true})).unwrap();
    chooser.select(confirmed, 20);
    assert!(chooser.profile_at(19).is_none());
    assert_eq!(chooser.profile_at(20).unwrap().id, "accurate");
    assert_eq!(chooser.view()["default_local"], "local:hy18q4");

    data["profiles"][3]["load_warning"] = Value::Null;
    chooser.inventory(&data);
    assert!(chooser.view()["items"][item].get("warning").is_none());
    assert_eq!(chooser.view()["local_profile"], "accurate");
    select(&mut chooser, "local:hy18q4", 30);
    assert_eq!(chooser.view()["local_profile"], "efficient");
    select(&mut chooser, "local:hy18q8", 40);
    assert_eq!(chooser.view()["local_profile"], "accurate");
}

#[test]
fn preset_names_follow_the_actual_pair_even_when_the_recommendation_changes() {
    let mut chooser = Chooser::default();
    let mut data = installed_catalog("balanced", "balanced");
    chooser.inventory(&data);
    let check = |chooser: &Chooser, profile: &str, name: Option<&str>| {
        let view = chooser.view();
        let item = view["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == view["local"])
            .unwrap();
        assert_eq!(view["local_profile"], profile);
        assert_eq!(item["preset"].as_str(), name);
    };
    check(&chooser, "balanced", Some("균형 있게"));
    data["recommended"] = json!("accurate");
    chooser.inventory(&data);
    check(&chooser, "balanced", Some("균형 있게"));
    select(&mut chooser, "local:hy18q4", 50);
    check(&chooser, "light", Some("가볍게"));
    select(&mut chooser, "local:hy7q4", 100);
    check(&chooser, "qwen06_hy7q4", None);
    data["active"] = json!("accurate");
    chooser.inventory(&data);
    check(&chooser, "accurate", Some("정확도 우선"));
    select(&mut chooser, "local:hy7q4", 150);
    check(&chooser, "advanced", Some("번역 강화"));
}

#[test]
fn changing_or_losing_the_base_resets_the_quick_choice_but_keeps_pins() {
    let dir = std::env::temp_dir().join(format!("cue-chooser-{}", Draft::start().id));
    let mut chooser = Chooser::default();
    chooser.load(Some(dir.clone()));
    chooser.inventory(&inventory());
    chooser.pin("local:l".into());
    chooser.pin("local:s".into());
    chooser.pin("local:s".into());
    for id in ["local:l", "local:s", "local:l"] {
        select(&mut chooser, id, 0);
    }
    let mut restored = Chooser::default();
    restored.load(Some(dir.clone()));
    let mut data = inventory();
    restored.inventory(&data);
    let view = restored.view();
    assert_eq!(view["favorites"], json!(["local:l"]));
    assert_eq!(view["recent"], json!(["local:l", "local:s"]));
    assert_eq!(view["selected"], "local:l");
    assert_eq!(view["local_profile"], "large");
    assert_eq!(view["default_local"], "local:s");
    restored.start();
    assert_eq!(restored.profile_at(0).unwrap().id, "large");

    data["active"] = "other".into();
    restored.inventory(&data);
    assert_eq!(restored.view()["selected"], "local:x");
    assert_eq!(restored.view()["local_profile"], "other");
    assert_eq!(restored.view()["favorites"], view["favorites"]);
    data["active"] = "small".into();
    restored.inventory(&data);
    let mut restarted = Chooser::default();
    restarted.load(Some(dir.clone()));
    restarted.inventory(&data);
    assert_eq!(restarted.view()["selected"], "local:s");
    assert_eq!(restarted.view()["favorites"], view["favorites"]);
    select(&mut restored, "local:l", 0);
    data["profiles"].as_array_mut().unwrap().truncate(1);
    restored.inventory(&data);
    assert_eq!(restored.view()["selected"], "local:s");
    assert_eq!(restored.view()["local_profile"], "small");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_base_diagnostic_preserves_a_working_quick_pick_without_fallback() {
    for flag in ["failed", "needs_review"] {
        let dir = tempfile::tempdir().unwrap();
        let prefs = dir.path().join("translations.json");
        let mut chooser = Chooser::default();
        chooser.load(Some(dir.path().into()));
        let mut data = installed_catalog("light", "");
        chooser.inventory(&data);
        select(&mut chooser, "local:hy18q8", 0);
        chooser.start();
        let before = chooser.profile_at(0).unwrap();
        assert!(before.allow_fallback);
        let saved = std::fs::read(&prefs).unwrap();

        assert_eq!(data["profiles"][0]["id"], "light");
        data["profiles"][0][flag] = true.into();
        chooser.inventory(&data);
        assert!(!chooser.profile_at(0).unwrap().allow_fallback);
        chooser.fallback(&before);
        assert_eq!(chooser.local_profile(), Some("balanced"));
        assert_eq!(std::fs::read(&prefs).unwrap(), saved);

        let mut restored = Chooser::default();
        restored.load(Some(dir.path().into()));
        let profiles = data["profiles"].as_array().unwrap();
        assert_eq!(
            effective_profile(profiles, "light", restored.preferred_pair()),
            "balanced"
        );
        restored.inventory(&data);
        restored.start();
        let view = restored.view();
        assert_eq!(view["selected"], "local:hy18q8");
        assert_eq!(view["local_profile"], "balanced");
        assert_eq!(view["default_local"], "");
        assert_eq!(restored.session_profile(), Some("balanced"));
        let choice = restored.profile_at(0).unwrap();
        assert_eq!(choice.id, "balanced");
        assert!(!choice.allow_fallback);
        restored.fallback(&choice);
        select(&mut restored, "local:hy18q4", 1);
        assert_eq!(restored.view(), view);
        assert_eq!(std::fs::read(&prefs).unwrap(), saved);

        data["profiles"][0][flag] = false.into();
        restored.inventory(&data);
        restored.start();
        let choice = restored.profile_at(0).unwrap();
        assert!(choice.allow_fallback);
        restored.fallback(&choice);
        assert_eq!(restored.local_profile(), Some("light"));
    }
}

#[test]
fn a_saved_quick_pick_requires_an_installed_supported_base_and_a_valid_pair() {
    for (index, key, value) in [
        (0, "installed", json!(false)),
        (0, "available", json!(false)),
        (0, "suitability", json!("unsupported")),
        (1, "failed", json!(true)),
        (1, "needs_review", json!(true)),
        (1, "qwen", json!("different")),
    ] {
        let mut chooser = Chooser::default();
        let mut data = inventory();
        data["profiles"].as_array_mut().unwrap().truncate(2);
        chooser.inventory(&data);
        select(&mut chooser, "local:l", 0);
        data["profiles"][0]["failed"] = true.into();
        data["profiles"][index][key] = value;
        assert_eq!(
            effective_profile(
                data["profiles"].as_array().unwrap(),
                "small",
                chooser.preferred_pair()
            ),
            "small"
        );
        chooser.inventory(&data);
        assert_eq!(chooser.local_profile(), None);
        assert_eq!(chooser.view()["selected"], "");
        assert!(chooser.profile_at(0).is_none());
    }
}

#[test]
fn a_corrected_utterance_keeps_the_model_at_its_first_onset() {
    let mut chooser = Chooser::default();
    chooser.inventory(&inventory());
    chooser.start();
    select(&mut chooser, "local:l", 1_001);
    let now = Instant::now();
    let mut captions = Captions::default();
    captions.ingest(1, 900, 1_100, false, "It starts", vec![], false, now);
    captions.ingest(
        1,
        1_100,
        1_800,
        true,
        "Please start now.",
        vec![],
        false,
        now,
    );
    let work = captions
        .next_translation(now + Duration::from_secs(2))
        .unwrap();
    assert_eq!(work.onset_ms, 900);
    assert!(chooser.profile_at(work.onset_ms).is_none());
    assert_eq!(chooser.profile_at(1_001).unwrap().id, "large");
}

#[test]
fn an_old_failure_cannot_revert_a_fresh_choice_even_if_the_clock_moves_back() {
    let mut chooser = Chooser::default();
    chooser.inventory(&inventory());
    chooser.start();
    select(&mut chooser, "local:l", 100);
    let first = chooser.profile_at(100).unwrap();
    select(&mut chooser, "local:s", 300);
    select(&mut chooser, "local:l", 250);
    let latest = chooser.profile_at(300).unwrap();
    assert_ne!(first, latest);
    assert_eq!(chooser.profile_at(290), Some(first.clone()));
    chooser.fallback(&first);
    assert!(chooser.profile_at(290).is_none());
    assert_eq!(chooser.view()["selected"], "local:l");
    assert_eq!(chooser.view()["local_profile"], "large");
    chooser.fallback(&latest);
    assert_eq!(chooser.view()["selected"], "local:s");
    assert_eq!(chooser.view()["local_profile"], "small");
    assert!(!chooser.view()["notice"].as_str().unwrap().is_empty());
    chooser.reset_session();
    chooser.start();
    assert!(chooser.profile_at(0).is_none());
}

#[test]
fn only_the_private_mac_build_can_request_a_provider_refresh() {
    let request =
        serde_json::from_value::<Request>(json!({"type":"refresh_translation_providers"}));
    assert_eq!(
        request.is_ok(),
        cfg!(all(feature = "private-cli", target_os = "macos"))
    );
    #[cfg(not(all(feature = "private-cli", target_os = "macos")))]
    {
        let mut chooser = Chooser::default();
        chooser.inventory(&inventory());
        #[cfg(feature = "private-cli")]
        chooser.external.install(std::sync::mpsc::channel().0);
        let view = chooser.view();
        for key in ["providers", "provider_scan", "provider_issues"] {
            assert!(view.get(key).is_none());
        }
    }
}

#[test]
fn the_bridge_cannot_inject_a_model_path_or_an_external_transcript() {
    for request in [
        json!({"type":"select_translation","path":"override"}),
        json!({"type":"review_translation","id":"codex:m","caption":"5","english":"untrusted","confirmed":true}),
    ] {
        assert!(serde_json::from_value::<Request>(request).is_err());
    }
    #[cfg(not(feature = "private-cli"))]
    assert!(
        serde_json::from_value::<Request>(
            json!({"type":"connect_translation","provider":"codex","enabled":true})
        )
        .is_err()
    );
}

// Run a copy of the test binary next to the packaged runtime with an isolated
// CUETHREAD_MODEL_HOME containing multiple translations for one recognizer.
#[test]
#[ignore = "Requires a packaged runtime and multiple installed local models"]
fn packaged_worker_switches_installed_translators_without_activating_a_new_base() {
    use crate::{Event, TranslationCommand, translation};
    use std::sync::{Arc, atomic::AtomicU64, mpsc};
    let root = PathBuf::from(std::env::var_os("CUETHREAD_MODEL_HOME").unwrap());
    let selection = root.join("selection.json");
    let before = std::fs::read(&selection).unwrap();
    let mut chooser = Chooser::default();
    chooser.inventory(&crate::setup::report(Vec::new()).unwrap());
    assert!(chooser.local.len() > 1);
    let (commands, queue) = mpsc::channel();
    let (events, replies) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        translation::translate(
            models::Models::new(),
            queue,
            events,
            Arc::new(AtomicU64::new(1)),
        );
    });
    let mut choices = chooser.local.clone();
    choices.retain(|choice| choice.id != chooser.default_id);
    let ids = std::iter::once(chooser.default_id.clone())
        .chain(choices.into_iter().map(|choice| choice.id))
        .chain(std::iter::once(chooser.default_id.clone()));
    chooser.start();
    for (nth, id) in ids.enumerate() {
        let now = Instant::now();
        let mut captions = Captions::default();
        let at = nth as i64 * 1_000;
        select(&mut chooser, &id, at);
        assert_eq!(chooser.view()["selected"], id);
        captions.ingest(
            1,
            at,
            at + 800,
            true,
            "Please send the schedule.",
            vec![],
            false,
            now,
        );
        let work = captions
            .next_translation(now + Duration::from_secs(2))
            .unwrap();
        let profile = chooser.profile_at(work.onset_ms);
        assert_eq!(profile.is_none(), chooser.default_id == id);
        assert_eq!(
            chooser.view()["local_profile"],
            profile
                .as_ref()
                .map_or(chooser.prefs.base.as_str(), |p| p.id.as_str())
        );
        commands
            .send(TranslationCommand::Run {
                english_target: false,
                session: 1,
                profile,
                work: Some(work),
            })
            .unwrap();
        let response = replies.recv_timeout(Duration::from_secs(90)).unwrap();
        let Event::Translation {
            result,
            work: Some(_),
            ..
        } = response
        else {
            panic!("unexpected fallback for {id}");
        };
        println!("{id} {}", translation::korean(result).unwrap());
    }
    drop(commands);
    worker.join().unwrap();
    assert_eq!(std::fs::read(selection).unwrap(), before);
}

#[test]
fn a_manual_memory_saver_survives_a_quick_pick_without_becoming_a_trial() {
    let mut chooser = Chooser::default();
    let mut data = installed_catalog("light", "");
    data["tiers"] = json!(["wsmall_hy18q4", "light", "balanced"]);
    data["memory_saver"] = json!("wsmall_hy18q4");
    data["trial"] = json!("");
    chooser.inventory(&data);
    select(&mut chooser, "local:hy7iq2", 0);
    chooser.sync_comparison(&mut data);
    assert_eq!(
        data["tiers"],
        json!(["wsmall_hy18q4", "light", "balanced", "qwen06_hy7iq2"])
    );
    assert_eq!(data["trial"], "");
    assert_eq!(data["recommended"], "");
    assert_eq!(data["active"], "light");
}

#[test]
fn trial_stays_visible_when_a_quick_pick_changes_the_comparison() {
    let mut chooser = Chooser::default();
    let mut data = installed_catalog("efficient", "accurate");
    data["tiers"] = json!(["light", "efficient", "accurate", "turbo_hy18q4"]);
    data["trial"] = json!("turbo_hy18q4");
    data["memory_saver"] = json!("wsmall_hy18q4");
    chooser.inventory(&data);
    select(&mut chooser, "local:hy7q8", 0);
    chooser.sync_comparison(&mut data);
    assert_eq!(
        data["tiers"],
        json!(["light", "accurate", "maximum", "turbo_hy18q4"])
    );
    assert_eq!(data["active"], "efficient");
}
