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
fn quick_switch_cannot_skip_testing_a_sibling_translator() {
    let resolve = |data: &Value| {
        effective_profile(
            data["profiles"].as_array().unwrap(),
            "small",
            ("small", "l"),
        )
        .to_owned()
    };
    for access in ["experimental", "manual", "eligible"] {
        let mut data = inventory();
        data["profiles"].as_array_mut().unwrap().truncate(2);
        for p in data["profiles"].as_array_mut().unwrap() {
            p["access"] = access.into();
        }
        data["profiles"][1]["test_first"] = true.into();
        let mut chooser = Chooser::default();
        chooser.inventory(&data);
        select(&mut chooser, "local:l", 10);
        assert_eq!(chooser.view()["selected"], "local:s");
        assert_eq!(resolve(&data), "small");
        let other = &mut data["profiles"][1];
        other["test_first"] = false.into();
        other["expired"] = false.into();
        other["first_ms"] = 700.into();
        other["final_ms"] = 1100.into();
        other["asr_ratio"] = 0.4.into();
        other["slow"] = false.into();
        for warning in [None, Some("content_warning"), Some("slow")] {
            if let Some(key) = warning {
                data["profiles"][1][key] = true.into();
            }
            // Restore a preference for a tested sibling after restart.
            chooser.prefs.base = "small".into();
            chooser.prefs.local = "local:l".into();
            assert_eq!(resolve(&data), "small");
            chooser.inventory(&data);
            assert_eq!(chooser.local_profile(), Some("small"));
            select(&mut chooser, "local:l", 20);
            assert_eq!(chooser.local_profile(), Some("small"));
            if let Some(key) = warning {
                data["profiles"][1][key] = false.into();
            }
        }
        data["profiles"][1]["expired"] = true.into();
        assert_eq!(resolve(&data), "small");
    }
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
        crate::inventory::translation_paths(
            std::path::Path::new("."),
            "../invalid",
            "light",
            || false
        )
        .is_none()
    );
    assert!(
        crate::inventory::translation_paths(std::path::Path::new("."), "accurate", "light", || {
            true
        })
        .is_none()
    );
}

#[test]
fn unavailable_and_failed_pairs_are_excluded_and_marginal_pairs_require_confirmation() {
    for (key, value) in [
        ("available", json!(false)),
        ("failed", json!(true)),
        ("test_first", json!(true)),
        ("test_deferred", json!(true)),
        ("expired", json!(true)),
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

#[test]
fn new_quick_choice_needs_the_exact_warning_reviewed() {
    let mut data = inventory();
    let mut chooser = Chooser::default();
    let token = "1".repeat(64);
    data["profiles"][1]["warning_token"] = token.clone().into();
    data["profiles"][1]["suitability"] = "possible_lag".into();
    chooser.inventory(&data);
    let request = |token: Value, confirmed| {
        serde_json::from_value(json!({"id":"local:l","confirmed":confirmed,"warning_token":token}))
            .unwrap()
    };
    for stale in [
        request(Value::Null, true),
        request(json!("0".repeat(64)), true),
        request(json!(&token), false),
    ] {
        assert_eq!(chooser.changing_local(&stale), Some("large"));
        assert!(!chooser.select(stale, 1));
    }
    assert_eq!(chooser.view()["items"][1]["warning_token"], token);
    assert!(chooser.select(request(json!(token), true), 1));
    assert_eq!(chooser.local_profile(), Some("large"));
}

#[test]
fn a_deferred_test_preserves_the_default_but_only_a_current_sample_allows_a_new_pick() {
    let mut data = inventory();
    data["profiles"].as_array_mut().unwrap().truncate(2);
    for profile in data["profiles"].as_array_mut().unwrap() {
        profile["test_deferred"] = true.into();
    }
    let mut chooser = Chooser::default();
    data["profiles"][1]["slow"] = false.into();
    data["profiles"][1]["expired"] = true.into();
    chooser.inventory(&data);
    select(&mut chooser, "local:l", 10);
    assert_eq!(chooser.local_profile(), Some("small"));
    data["profiles"][1]["expired"] = false.into();
    chooser.inventory(&data);
    select(&mut chooser, "local:l", 20);
    assert_eq!(chooser.local_profile(), Some("large"));
    data["profiles"][1]["expired"] = true.into();
    chooser.inventory(&data);
    assert_eq!(chooser.local_profile(), Some("large"));
    select(&mut chooser, "local:s", 30);
    assert_eq!(chooser.local_profile(), Some("small"));
    assert_eq!(chooser.view()["items"].as_array().unwrap().len(), 1);
}

#[test]
fn test_only_translators_preserve_the_saved_choice_but_cannot_be_reselected() {
    let mut chooser = Chooser::default();
    let mut data = inventory();
    data["profiles"].as_array_mut().unwrap().truncate(2);
    chooser.inventory(&data);
    select(&mut chooser, "local:l", 10);
    for p in data["profiles"].as_array_mut().unwrap() {
        p["test_first"] = true.into();
    }
    chooser.inventory(&data);
    assert_eq!(chooser.local_profile(), Some("large"));
    assert_eq!(chooser.view()["items"].as_array().unwrap().len(), 2);
    select(&mut chooser, "local:s", 20);
    assert_eq!(chooser.local_profile(), Some("small"));
    assert_eq!(chooser.view()["items"].as_array().unwrap().len(), 1);
    select(&mut chooser, "local:l", 30);
    assert_eq!(chooser.local_profile(), Some("small"));
    data["profiles"][1]["test_first"] = false.into();
    chooser.inventory(&data);
    select(&mut chooser, "local:l", 40);
    assert_eq!(chooser.local_profile(), Some("large"));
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
fn quick_switch_keeps_the_system_recommendation_and_the_base_unchanged() {
    let mut chooser = Chooser::default();
    let mut data = installed_catalog("efficient", "accurate");
    data["profiles"][3]["suitability"] = "measured_good".into();
    data["resource_warning"] = "지금은 메모리 여유가 적어요.".into();
    let original = json!(["light", "balanced", "efficient", "accurate"]);
    data["comparison_defaults"] = original.clone();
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
        assert_eq!(data["resource_warning"], "지금은 메모리 여유가 적어요.");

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
fn runtime_probe_timeout_keeps_the_desktop_quick_pick_for_a_retry() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("translations.json");
    let mut chooser = Chooser::default();
    chooser.load(Some(dir.path().into()));
    chooser.inventory(&inventory());
    select(&mut chooser, "local:l", 0);
    let prefs = std::fs::read(&file).unwrap();
    chooser.start();

    let mut data = inventory();
    let base = &mut data["profiles"][0];
    base["suitability"] = "unsupported".into();
    base["failure_stage"] = "runtime_startup".into();
    base["failure_code"] = "timeout".into();
    chooser.inventory(&data);
    assert!(chooser.local_profile().is_none());
    assert_eq!(chooser.profile_at(0).unwrap().id, "large");
    assert_eq!(std::fs::read(&file).unwrap(), prefs);

    chooser.inventory(&inventory());
    assert_eq!(chooser.local_profile(), Some("large"));
    assert_eq!(std::fs::read(&file).unwrap(), prefs);
    data["active"] = false.into();
    chooser.inventory(&data);
    assert!(chooser.local_profile().is_none());
    assert_ne!(std::fs::read(file).unwrap(), prefs);
}

#[test]
fn unreadable_selection_disables_choices_without_forgetting_the_quick_pick() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("translations.json");
    let mut chooser = Chooser::default();
    chooser.load(Some(dir.path().into()));
    chooser.inventory(&inventory());
    select(&mut chooser, "local:l", 0);
    let prefs = std::fs::read(&file).unwrap();

    let mut scan = inventory();
    scan["active"] = "".into();
    scan["selection_unreadable"] = true.into();
    chooser.inventory(&scan);
    assert!(chooser.local_profile().is_none());
    assert_eq!(chooser.view()["items"], json!([]));
    assert_eq!(std::fs::read(&file).unwrap(), prefs);
    chooser.inventory(&inventory());
    assert_eq!(chooser.local_profile(), Some("large"));

    scan["selection_unreadable"] = false.into();
    chooser.inventory(&scan);
    assert_ne!(std::fs::read(file).unwrap(), prefs);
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
fn a_stale_base_cannot_replace_a_new_choice_or_show_a_fallback_notice() {
    let mut chooser = Chooser::default();
    let mut data = inventory();
    chooser.inventory(&data);
    chooser.start();
    select(&mut chooser, "local:l", 10);
    let stale = chooser.profile_at(10).unwrap();
    data["active"] = "large".into();
    chooser.inventory(&data);
    assert!(chooser.profile_at(10).is_none());
    let current = chooser.view();
    chooser.fallback(&stale);
    assert_eq!(chooser.view(), current);
}

fn run_local_pick(profile: LocalProfile) -> std::sync::mpsc::Receiver<crate::Event> {
    use crate::{TranslationCommand, translation};
    use std::sync::{Arc, atomic::AtomicU64, mpsc};

    let now = Instant::now();
    let mut captions = Captions::default();
    captions.ingest(
        1,
        0,
        800,
        true,
        "Please send the schedule.",
        vec![],
        false,
        now,
    );
    let work = captions
        .next_translation(now + Duration::from_secs(2))
        .unwrap();
    let (tx, jobs) = mpsc::channel();
    let (events, replies) = mpsc::channel();
    tx.send(TranslationCommand::Run {
        session: 1,
        work: Some(work),
        english_target: false,
        profile: Some(profile),
    })
    .unwrap();
    drop(tx);
    translation::translate(
        models::Models::new(),
        jobs,
        events,
        Arc::new(AtomicU64::new(1)),
    );
    replies
}

#[test]
fn a_failed_replacement_does_not_commit_a_fallback() {
    use crate::Event;
    let mut chooser = Chooser::default();
    chooser.inventory(&inventory());
    chooser.start();
    select(&mut chooser, "local:l", 1);
    let profile = chooser.profile_at(1).unwrap();
    // Neither simulated ID exists in the real catalog. No files are opened.
    assert!(!crate::catalog::is_profile(&profile.id));
    assert!(!crate::catalog::is_profile(&profile.base));
    assert!(profile.allow_fallback);
    let rx = run_local_pick(profile);
    assert!(matches!(
        rx.recv().unwrap(),
        Event::Translation { result: Err(_), .. }
    ));
    assert!(rx.recv().is_err());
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
    assert_eq!(chooser.view()["local_notice"], chooser.view()["notice"]);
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

// Run the test binary next to a packaged runtime with an isolated model home.
// Benchmark each test-only pair for the same recognizer before switching.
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
    for choice in &chooser.local {
        assert!(
            chooser.selectable(choice),
            "Run --benchmark-installed {} --target ko --recognition en first",
            choice.profile
        );
    }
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

// Activate wsmall_hy18q4, then wsmall_hy18q8 in an isolated store without hy7q4.
#[test]
#[ignore = "Requires a packaged runtime and two installed bases with the same recognizer"]
fn packaged_worker_recovers_a_missing_quick_pick_only_on_its_original_base() {
    use crate::{Event, translation};

    let root = PathBuf::from(std::env::var_os("CUETHREAD_MODEL_HOME").unwrap());
    let selection = root.join("selection.json");
    let before = std::fs::read(&selection).unwrap();
    let scan = crate::inventory::store::run(&root, "scan", "", || false, |_| {}).unwrap();
    assert_eq!(scan["previous"], "wsmall_hy18q4");
    assert_eq!(scan["active"], "wsmall_hy18q8");
    assert!(scan["paths"]["wsmall_hy7q4"].is_null());

    for base in ["wsmall_hy18q4", "wsmall_hy18q8"] {
        assert!(scan["paths"][base]["hy"].is_string());
        // Only the queued choice predates the loss. The worker rescans the real store.
        let mut chooser = Chooser::default();
        chooser.inventory(&installed_catalog(base, ""));
        chooser.start();
        select(&mut chooser, "local:hy7q4", 0);
        let profile = chooser.profile_at(0).unwrap();
        assert_eq!(profile.id, "wsmall_hy7q4");
        assert_eq!(profile.base, base);
        assert!(profile.allow_fallback);

        let replies = run_local_pick(profile.clone());

        if scan["active"] == base {
            let Event::LocalFallback {
                session: 1,
                profile: failed,
            } = replies.recv().unwrap()
            else {
                panic!("expected recovery on the active base");
            };
            assert_eq!(failed, profile);
            chooser.fallback(&failed);
            assert_eq!(chooser.local_profile(), Some(base));
            assert!(chooser.profile_at(0).is_none());
            assert!(!chooser.notice.is_empty());
        }
        let Event::Translation {
            session: 1,
            work: Some(work),
            result,
        } = replies.recv().unwrap()
        else {
            panic!("unexpected fallback or missing caption for {base}");
        };
        assert_eq!(work.text, "Please send the schedule.");
        if scan["active"] == base {
            translation::korean(result).unwrap();
        } else {
            assert!(result.is_err());
        }
        assert!(replies.recv().is_err());
        assert_eq!(std::fs::read(&selection).unwrap(), before);
    }
}

#[test]
fn a_manual_memory_saver_survives_a_quick_pick_without_becoming_a_trial() {
    let mut chooser = Chooser::default();
    let mut data = installed_catalog("light", "");
    data["comparison_defaults"] = json!(["wsmall_hy18q4", "light", "balanced"]);
    data["tiers"] = data["comparison_defaults"].clone();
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
fn switching_back_restores_the_same_compact_comparison() {
    let mut chooser = Chooser::default();
    let mut data = installed_catalog("wsmall_hy18q4", "wsmall_hy18q4");
    let defaults = json!(["wsmall_hy18q4", "wsmall_hy18q8", "turbo_hy18q4"]);
    data["comparison_defaults"] = defaults.clone();
    data["tiers"] = defaults.clone();
    chooser.inventory(&data);
    for (step, hy) in ["hy18q8", "hy7q4", "hy18q4", "hy7iq2", "hy18q8"]
        .iter()
        .enumerate()
    {
        select(&mut chooser, &format!("local:{hy}"), step as i64);
        chooser.sync_comparison(&mut data);
        let mut expected = defaults.clone();
        if hy.starts_with("hy7") {
            expected
                .as_array_mut()
                .unwrap()
                .push(format!("wsmall_{hy}").into());
        }
        assert_eq!(chooser.view()["local_profile"], format!("wsmall_{hy}"));
        assert_eq!(data["tiers"], expected);
        assert_eq!(data["recommended"], "wsmall_hy18q4");
        assert_eq!(data["active"], "wsmall_hy18q4");
    }
}

#[test]
fn optional_trial_does_not_displace_a_hardware_tier_or_quick_pick() {
    let mut chooser = Chooser::default();
    let mut data = installed_catalog("efficient", "accurate");
    data["comparison_defaults"] = json!(["wsmall_hy18q4", "light", "efficient", "accurate"]);
    data["tiers"] = data["comparison_defaults"].clone();
    data["trial"] = json!("turbo_hy18q4");
    data["memory_saver"] = json!("wsmall_hy18q4");
    chooser.inventory(&data);
    select(&mut chooser, "local:hy7q8", 0);
    chooser.sync_comparison(&mut data);
    assert_eq!(
        data["tiers"],
        json!(["wsmall_hy18q4", "light", "accurate", "maximum"])
    );
    assert_eq!(data["active"], "efficient");
    assert_eq!(data["trial"], "turbo_hy18q4");
}
