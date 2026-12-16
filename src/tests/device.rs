use super::*;
use serde_json::json;
fn machine() -> Device {
    Device {
        cpu_only: false,
        cpu: "test".into(),
        cores: 12,
        total: 24 * GIB,
        available: 14 * GIB,
        pressure: 1,
        load: 0.2,
        hot: false,
        gpu: "test".into(),
        budget: 16 * GIB,
        bandwidth: 70.,
        cpu_ns: 1500000,
    }
}
fn profiles() -> Vec<Value> {
    ["light", "balanced", "efficient", "accurate"]
        .into_iter()
        .enumerate()
        .map(|(i, id)| json!({"id":id,"available":true,"suitability":"estimated_good","required_bytes":i+2}))
        .collect()
}
#[test]
fn profile_estimates_follow_headroom_and_load() {
    let mut d = machine();
    let grades = |d: &Device| {
        ["light", "balanced", "efficient", "accurate"].map(|id| d.suitability(id, &Value::Null).0)
    };
    let good = "estimated_good";
    let lag = "possible_lag";
    assert_eq!(grades(&d), [good; 4]);
    d.bandwidth = 12.;
    assert_eq!(grades(&d), [good, good, lag, lag]);
    d.total = 8 * GIB;
    d.available = 3 * GIB;
    assert_eq!(grades(&d), [good, lag, lag, lag]);
    d.hot = true;
    assert_eq!(grades(&d), [lag; 4]);
    d.hot = false;
    d.available = 0;
    assert_eq!(grades(&d), ["unknown"; 4]);
}

#[test]
fn measurements_override_estimates_but_missing_metal_is_inconclusive() {
    let mut d = machine();
    let fast = json!({"slow":false,"final_ms":230});
    let slow = json!({"slow":true,"final_ms":2500});
    assert_eq!(d.suitability("light", &slow).0, "possible_lag");
    assert_eq!(d.suitability("accurate", &fast).0, "measured_good");
    d.load = 0.95;
    assert_eq!(d.suitability("accurate", &fast).0, "possible_lag");
    assert_eq!(
        d.suitability("accurate", &json!({"slow":false})).0,
        "possible_lag"
    );
    d.gpu.clear();
    assert_eq!(d.suitability("light", &fast).0, "unknown");
    d.cpu = "Intel(R) Core".into();
    assert_eq!(d.suitability("light", &Value::Null).0, "unsupported");
}
#[test]
fn headroom_load_and_disk_change_recommendations() {
    let mut d = machine();
    let p = profiles();
    for (ram, id) in [
        (8, "light"),
        (16, "accurate"),
        (24, "accurate"),
        (32, "accurate"),
        (64, "accurate"),
    ] {
        d.total = ram * GIB;
        assert_eq!(d.recommend(&p, "", false, 10).0, id);
    }
    d.bandwidth = 12.;
    assert_eq!(d.recommend(&p, "", false, 10).0, "balanced");
    assert_eq!(d.recommend(&p, "", false, 2).0, "light");
    assert!(d.recommend(&p, "", false, 1).0.is_empty());
    d.load = 0.9;
    assert_eq!(d.recommend(&p, "", false, 10).0, "light");
    d.gpu.clear();
    assert!(d.recommend(&p, "", false, 10).0.is_empty());
}
#[test]
fn existing_setup_survives_and_measured_lag_changes_advice() {
    let mut p = profiles();
    p[3]["installed"] = json!(true);
    let mut d = machine();
    d.hot = true;
    assert_eq!(d.recommend(&p, "accurate", false, 0).0, "accurate");
    assert_eq!(d.recommend(&p, "accurate", true, 10).0, "balanced");
    p[1]["slow"] = json!(true);
    p[0]["slow"] = json!(false);
    p[0]["installed"] = json!(true);
    assert_eq!(d.recommend(&p, "accurate", true, 10).0, "light");
}

#[test]
fn measured_lag_with_no_lighter_option_gives_only_retest_advice() {
    let d = machine();
    let mut p = profiles();
    p[0]["installed"] = json!(true);
    p[0]["slow"] = json!(true);
    for active in ["light", "balanced"] {
        let (id, reason) = d.recommend(&p, active, true, 10);
        assert!(id.is_empty());
        assert!(reason.contains("다시 측정"));
    }
}

#[test]
fn estimates_skip_slow_profiles_even_after_deselection_or_removal() {
    let d = machine();
    let mut p = profiles();
    p[3]["slow"] = json!(true);
    for installed in [true, false] {
        p[3]["installed"] = json!(installed);
        assert_eq!(d.recommend(&p, "", false, 10).0, "efficient");
    }
    for profile in &mut p {
        profile["slow"] = json!(true);
    }
    assert!(d.recommend(&p, "", false, 10).0.is_empty());
}

#[test]
fn cpu_inference_uses_system_memory_and_samples_without_metal() {
    let mut d = Device::from_cpu_probe(
        br#"{"cpu":"Intel","cores":8,"total":17179869184,"available":10737418240,"load":0.2}"#,
    );
    let mut p = profiles();
    assert!(!d.summary().contains("Metal"));
    assert_eq!(d.suitability("balanced", &Value::Null).0, "estimated_good");
    assert_eq!(d.suitability("efficient", &Value::Null).0, "possible_lag");
    assert_eq!(d.recommend(&p, "", false, 10).0, "balanced");
    assert_eq!(d.recommend(&p, "", false, 2).0, "light");
    d.available = 8 * GIB;
    assert_eq!(d.recommend(&p, "", false, 10).0, "light");
    d.load = 0.9;
    assert_eq!(d.suitability("light", &Value::Null).0, "possible_lag");
    d.load = 0.4;
    d.available = 13 * GIB;
    let good = json!({"slow":false,"final_ms":320});
    assert_eq!(d.suitability("accurate", &good).0, "measured_good");
    p[3]["installed"] = json!(true);
    assert_eq!(d.recommend(&p, "accurate", false, 0).0, "accurate");
    p[0]["installed"] = json!(true);
    p[0]["slow"] = json!(false);
    assert_eq!(d.recommend(&p, "accurate", true, 10).0, "light");
}

#[test]
fn cpu_cannot_count_vram_as_ram() {
    let d = Device::from_cpu_probe(br#"{"cpu":"Intel","gpu":"NVIDIA","cores":12,"total":8589934592,"available":7516192768,"load":0.1}"#);
    assert_eq!(d.suitability("accurate", &Value::Null).0, "unsupported");
    assert_eq!(d.suitability("light", &Value::Null).0, "estimated_good");
}

#[test]
fn missing_cpu_probe_is_inconclusive() {
    let incomplete =
        Device::from_cpu_probe(br#"{"cores":8,"total":17179869184,"available":10737418240}"#);
    assert!(!incomplete.cpu_observed());
    let d = Device::from_cpu_probe(b"");
    assert_eq!(d.suitability("light", &Value::Null).0, "unknown");
    assert!(!d.summary().contains("0%"));
    assert_eq!(d.recommend(&profiles(), "", false, 10).0, "light");
}

fn full_catalog(d: &Device) -> Vec<Value> {
    let data = catalog::catalog().unwrap();
    let mut profiles = data["profiles"].as_array().unwrap().clone();
    for (index, p) in profiles.iter_mut().enumerate() {
        let id = p["id"].as_str().unwrap();
        assert_eq!(catalog::ids().nth(index), Some(id));
        p["suitability"] = json!(d.suitability(id, &Value::Null).0);
        p["available"] = json!(true);
        p["required_bytes"] = json!((index as u64 + 1) * GIB);
    }
    profiles
}

fn workstation(ram: u64) -> Device {
    Device {
        total: ram * GIB,
        available: (ram - 8) * GIB,
        budget: ram * 3 * GIB / 4,
        bandwidth: 185.,
        cores: 16,
        ..machine()
    }
}

#[test]
fn devices_get_four_sorted_choices_and_one_reachable_recommendation() {
    for (ram, expected, top) in [
        (16, "accurate", "accurate"),
        (24, "accurate", "accurate"),
        (32, "advanced", "advanced"),
        (48, "maximum", "maximum"),
        (64, "maximum", "maximum"),
    ] {
        let mut d = workstation(ram);
        let all = full_catalog(&d);
        let (id, _) = d.recommend(&all, "", false, 12 * GIB);
        assert_eq!(id, expected);
        assert_eq!(
            d.display_tiers(&id, "")[3],
            if ram < 32 { "advanced" } else { "maximum" }
        );
        d.hot = true;
        assert_eq!(d.recommend(&all, "", false, 12 * GIB).0, "light");
        assert_eq!(d.tiers()[3], top);
        d.hot = false;
        for bandwidth in [0., 18., 30., 86., 150.] {
            d.bandwidth = bandwidth;
            for load in [0.1, 0.6, 0.94] {
                d.load = load;
                let profiles = full_catalog(&d);
                for free in 0..=6 {
                    let (id, _) = d.recommend(&profiles, "", false, free * GIB);
                    let shown = d.display_tiers(&id, "");
                    assert_eq!(shown.len(), 4);
                    assert_eq!(shown[0], "light");
                    assert!(
                        shown
                            .windows(2)
                            .all(|pair| catalog::ids().position(|x| x == pair[0])
                                < catalog::ids().position(|x| x == pair[1]))
                    );
                    if free == 0 || bandwidth == 0. || load > 0.82 {
                        assert!(id.is_empty());
                    } else {
                        assert!(shown.contains(&id.as_str()));
                        let p = profiles.iter().find(|p| p["id"] == id).unwrap();
                        assert!(p["required_bytes"].as_u64().unwrap() <= free * GIB);
                        assert_eq!(p["suitability"], "estimated_good");
                    }
                }
            }
        }
    }
}

#[test]
fn spare_memory_bandwidth_and_thermal_pressure_limit_large_translators() {
    let mut d = workstation(64);
    let choose = |d: &Device| d.recommend(&full_catalog(d), "", false, 10 * GIB).0;
    d.available = 18 * GIB;
    assert_eq!(choose(&d), "advanced");
    d.available = 9 * GIB;
    assert_eq!(choose(&d), "accurate");
    d.available = 34 * GIB;
    d.bandwidth = 70.;
    assert_eq!(choose(&d), "accurate");
    d.bandwidth = 120.;
    assert_eq!(choose(&d), "advanced");
    d.pressure = 2;
    assert!(choose(&d).is_empty());
    d.pressure = 1;
    d.cpu_ns = 0;
    assert!(choose(&d).is_empty());
}

#[test]
fn a_slow_recognizer_affects_other_profiles_even_if_activation_was_declined() {
    let d = workstation(64);
    let mut profiles = full_catalog(&d);
    profiles[4]["slow"] = json!(true);
    profiles[4]["asr_ratio"] = json!(1.12);
    let mut annotated = profiles.clone();
    Device::annotate_related_profiles(&mut annotated);
    assert_eq!(annotated[5]["suitability"], "possible_lag");
    assert_eq!(annotated[3]["suitability"], "possible_lag");
    assert_eq!(annotated[1]["suitability"], "estimated_good");
    for active in ["", "advanced"] {
        let id = d
            .recommend(&profiles, active, !active.is_empty(), 12 * GIB)
            .0;
        assert_eq!(id, "balanced");
        assert!(d.display_tiers(&id, "").contains(&"balanced"));
    }
    profiles[4]["asr_ratio"] = json!(0.4);
    assert_eq!(d.recommend(&profiles, "", false, 12 * GIB).0, "accurate");
    profiles[4]["slow"] = json!(false);
    profiles[4]["suitability"] = json!("measured_good");
    profiles[3]["installed"] = json!(true);
    assert_eq!(
        d.recommend(&profiles, "accurate", false, 12 * GIB).0,
        "maximum"
    );
    assert_eq!(d.recommend(&profiles, "accurate", false, 0).0, "accurate");
}

#[test]
fn hardware_cache_ignores_transient_observations_but_detects_migration() {
    let mut d = machine();
    let key = d.hardware_key();
    d.load = 0.93;
    d.bandwidth = 0.;
    d.available = 2 * GIB;
    assert_eq!(d.hardware_key(), key);
    d.cpu = "new CPU".into();
    assert_ne!(d.hardware_key(), key);
    d.cpu_only = true;
    let cpu = d.hardware_key();
    d.gpu = "VRAM 4GB".into();
    assert_eq!(cpu, d.hardware_key());
    d.total = 8 * GIB;
    assert_eq!(
        d.suitability("accurate", &json!({"slow":false,"final_ms":400}))
            .0,
        "unsupported"
    );
}

#[test]
fn large_cpu_machines_require_a_successful_sample_before_promoting_7b() {
    let mut d = workstation(48);
    d.cpu_only = true;
    d.total -= GIB / 4;
    d.gpu.clear();
    assert_eq!(d.tiers()[3], "maximum");
    let mut profiles = full_catalog(&d);
    let id = d.recommend(&profiles, "", false, 14 * GIB).0;
    assert_eq!(id, "balanced");
    assert!(d.display_tiers(&id, "").contains(&"balanced"));
    profiles[1]["installed"] = json!(true);
    profiles[1]["slow"] = json!(false);
    assert_eq!(d.recommend(&profiles, "balanced", false, 0).0, "balanced");
    profiles[4]["installed"] = json!(true);
    profiles[4]["slow"] = json!(false);
    profiles[4]["suitability"] = json!("measured_good");
    assert_eq!(d.recommend(&profiles, "balanced", false, 0).0, "advanced");
    assert_eq!(d.recommend(&profiles, "advanced", false, 0).0, "advanced");
}

#[test]
fn tight_sample_margin_limits_only_untested_upgrades() {
    let d = workstation(64);
    for (key, value) in [
        ("asr_ratio", json!(0.81)),
        ("first_ms", json!(3600)),
        ("final_ms", json!(1610)),
    ] {
        let mut p = full_catalog(&d);
        p[3]["installed"] = json!(true);
        p[3]["slow"] = json!(false);
        p[3][key] = value;
        Device::annotate_related_profiles(&mut p);
        assert_eq!(p[4]["suitability"], "possible_lag");
        assert_eq!(d.recommend(&p, "accurate", false, 10 * GIB).0, "accurate");
        p[4]["installed"] = json!(true);
        p[4]["slow"] = json!(false);
        p[4]["suitability"] = json!("measured_good");
        assert_eq!(d.recommend(&p, "accurate", false, 10 * GIB).0, "advanced");
    }
}

#[test]
fn current_model_with_lag_is_not_a_recommendation() {
    let d = machine();
    let mut p = profiles();
    p[3]["installed"] = json!(true);
    p[3]["suitability"] = json!("possible_lag");
    p[2]["suitability"] = json!("unknown");
    p[1]["suitability"] = json!("estimated_good");
    assert_eq!(d.recommend(&p, "accurate", false, 10).0, "balanced");
    assert!(d.recommend(&p, "accurate", false, 0).0.is_empty());
}

#[test]
fn higher_quality_uses_the_best_tier_with_headroom() {
    let mut d = machine();
    for (gib, expected) in [(5, "balanced"), (6, "efficient"), (7, "accurate")] {
        d.available = gib * GIB;
        assert_eq!(
            d.recommend(&full_catalog(&d), "", false, 10 * GIB).0,
            expected
        );
    }
    d.available = 6 * GIB;
    d.load = 0.72;
    assert_eq!(
        d.recommend(&full_catalog(&d), "", false, 10 * GIB).0,
        "balanced"
    );
    let mut sample = json!({"slow":false, "first_ms":1150, "final_ms":550, "asr_ratio":0.3});
    assert_eq!(d.suitability("accurate", &sample).0, "measured_good");
    d.available = 4 * GIB;
    assert_eq!(d.suitability("accurate", &sample).0, "possible_lag");
    d.available = 6 * GIB;
    sample["final_ms"] = json!(1650);
    assert_eq!(d.suitability("accurate", &sample).0, "possible_lag");
}

#[test]
fn comparison_preserves_active_recommended_and_next_tiers() {
    let d = machine();
    assert_eq!(
        d.display_tiers("accurate", "accurate"),
        ["light", "balanced", "accurate", "advanced"]
    );
    assert_eq!(d.suitability("advanced", &Value::Null).0, "possible_lag");
    assert_eq!(d.display_tiers("", ""), d.tiers());
    let order = catalog::PRESETS.to_vec();
    for ram in [8, 16, 24, 32, 48, 64] {
        let device = workstation(ram);
        for (index, recommended) in order.iter().enumerate() {
            for active in &order {
                let shown = device.display_tiers(recommended, active);
                assert_eq!(shown.len(), 4);
                assert_eq!(shown[0], "light");
                assert!(shown.contains(active));
                let slot = shown.iter().position(|id| id == recommended).unwrap();
                assert_eq!(shown.get(slot + 1), order.get(index + 1));
            }
        }
    }
}

#[test]
fn direct_variants_require_a_local_measurement_and_do_not_reorder_presets() {
    let d = machine();
    let id = "turbo_hy18q8";
    assert!(catalog::is_profile(id));
    assert_eq!(d.suitability(id, &Value::Null).0, "unknown");
    assert_eq!(
        d.suitability(id, &json!({"slow":false,"final_ms":320})).0,
        "measured_good"
    );
    let shown = d.display_tiers("accurate", id);
    assert_eq!(shown.len(), 4);
    assert!(shown.contains(&id) && shown.contains(&"accurate"));
    assert!(!d.tiers().contains(&id));
}
