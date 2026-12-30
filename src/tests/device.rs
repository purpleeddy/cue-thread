use super::*;
use serde_json::json;
impl Device {
    fn display_tiers(&self, recommended: &str, current: &str) -> Vec<&'static str> {
        let profiles = if self.cpu_only {
            trial_profiles(self)
        } else {
            Vec::new()
        };
        Self::comparison_tiers(self.comparison_defaults(&profiles), recommended, current)
    }
}

fn machine() -> Device {
    Device {
        cpu_only: false,
        inference_limits: None,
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
    let mut profiles = full_catalog(&machine());
    profiles.truncate(4);
    for (index, p) in profiles.iter_mut().enumerate() {
        p["required_bytes"] = json!(index + 2);
    }
    profiles
}

fn observed(p: &mut Value, ratio: f64, first: u64, last: u64) {
    p["installed"] = true.into();
    if p["evidence"].is_null() {
        p["evidence"] = "sample".into();
    }
    p["slow"] = (ratio >= 1. || first > 4500 || last > 2000).into();
    p["asr_ratio"] = ratio.into();
    p["first_ms"] = first.into();
    p["final_ms"] = last.into();
}

fn grade(d: &Device, profiles: &mut [Value]) {
    for p in profiles.iter_mut() {
        d.assess_profile(p);
    }
    Device::annotate_related_profiles(profiles);
}

#[test]
fn rejected_checks_never_lower_the_ram_floor_for_retesting() {
    let mut d = machine();
    d.available = 13 * GIB / 2;
    let mut fast = json!({"id":"accurate","evidence":"sample"});
    observed(&mut fast, 0.3, 1000, 300);
    d.assess_profile(&mut fast);
    assert_eq!(fast["memory_bytes"], 6 * GIB);
    assert_eq!(fast["test_deferred"], false);
    for flag in ["needs_review", "failed"] {
        let mut rejected = fast.clone();
        rejected["evidence"] = "unknown".into();
        rejected[flag] = true.into();
        d.assess_profile(&mut rejected);
        assert_eq!(rejected["memory_bytes"], 7 * GIB);
        assert_eq!(rejected["test_deferred"], true);
    }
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
    assert!(d.recommend(&[], "", false, 0).1.contains("다시 분석"));
    d.cpu = "Intel(R) Core".into();
    assert_eq!(d.suitability("light", &Value::Null).0, "unsupported");
    assert_eq!(
        d.recommend(&[], "", false, 0).1,
        d.suitability("light", &fast).1
    );
    assert!(d.suitability("light", &fast).1.contains("Apple Silicon"));
}

#[test]
fn empty_device_probe_never_reports_zero_cores_or_load() {
    let d = Device::default();
    assert!(!d.overview().is_empty());
    assert!(d.summary().contains("다시 분석"));
    assert!(!d.summary().contains("0코어") && !d.summary().contains("0%"));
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
        d.available = (ram - 4).min(14) * GIB;
        assert_eq!(d.recommend(&p, "", false, 10).0, id);
    }
    d.bandwidth = 12.;
    assert_eq!(d.recommend(&p, "", false, 10).0, "balanced");
    assert_eq!(d.recommend(&p, "", false, 2).0, "light");
    assert!(d.recommend(&p, "", false, 1).0.is_empty());
    d.load = 0.9;
    assert!(d.recommend(&p, "", false, 10).0.is_empty());
    d.gpu.clear();
    assert!(d.recommend(&p, "", false, 10).0.is_empty());
}
#[test]
fn current_pressure_names_the_resource_even_if_the_last_test_was_fast() {
    let mut profiles = profiles();
    observed(&mut profiles[3], 0.31, 1160, 548);
    for (hot, pressure, load, cause) in [
        (false, 2, 0.09, "메모리 압력"),
        (false, 4, 0.09, "메모리 압력"),
        (true, 1, 0.11, "기기 온도"),
        (false, 1, 0.9, "CPU 부하"),
    ] {
        let d = Device {
            hot,
            pressure,
            load,
            available: 52 * GIB / 10,
            ..machine()
        };
        grade(&d, &mut profiles);
        let (id, reason) = d.recommend(&profiles, "accurate", false, 12 * GIB);
        assert!(id.is_empty());
        assert!(reason.contains(cause));
        assert!(d.summary().contains(cause));
        assert!(profiles[3]["load_warning"].is_null());
        for id in ["light", "accurate", "turbo_hy18q8"] {
            for saved in [&Value::Null, &profiles[3]] {
                assert_eq!(d.suitability(id, saved), ("possible_lag", reason.as_str()));
            }
        }
    }
}

#[test]
fn measured_accurate_keeps_its_slot_as_available_memory_fluctuates() {
    let mut d = machine();
    let mut untested = full_catalog(&d);
    untested[3]["installed"] = true.into();
    let mut tested = untested.clone();
    observed(&mut tested[3], 0.31, 1160, 548);
    for (tenths, fallback, warning) in [
        (52, "balanced", Some("지금은 메모리 여유가 적어요.")),
        (68, "efficient", None),
        (52, "balanced", Some("지금은 메모리 여유가 적어요.")),
    ] {
        d.available = tenths * GIB / 10;
        grade(&d, &mut untested);
        assert_eq!(
            d.recommend(&untested, "accurate", false, 12 * GIB).0,
            fallback
        );
        assert_eq!(untested[3]["suitability"], "possible_lag");
        assert!(untested[3]["load_warning"].is_null());

        grade(&d, &mut tested);
        let (id, reason) = d.recommend(&tested, "accurate", false, 12 * GIB);
        assert_eq!(id, "accurate");
        assert_eq!(
            reason,
            "샘플 음성이 끝나고 548 ms 뒤에 최종 번역이 나왔어요."
        );
        assert_eq!(tested[3]["suitability"], "measured_good");
        assert_eq!(tested[3]["load_warning"].as_str(), warning);
        assert_eq!(
            d.display_tiers(&id, "accurate"),
            ["light", "balanced", "efficient", "accurate"]
        );
    }
    d.available = 6 * GIB;
    d.load = 0.65;
    grade(&d, &mut tested);
    assert_eq!(tested[3]["load_warning"], "지금은 CPU 부하가 높아요.");
    assert_eq!(d.recommend(&tested, "accurate", false, 0).0, "accurate");
}

#[test]
fn measured_reserve_requires_a_capable_mac_with_normal_pressure_and_load() {
    let baseline = || Device {
        available: 5 * GIB,
        cores: 8,
        budget: 8 * GIB,
        ..machine()
    };
    let mut p = profiles();
    observed(&mut p[3], 0.31, 1160, 548);
    let initial = baseline();
    grade(&initial, &mut p);
    assert!(initial.measured_reserve("accurate", &p[3]));
    assert_eq!(initial.recommend(&p, "accurate", false, 0).0, "accurate");
    for d in [
        Device {
            available: 5 * GIB - 1,
            ..baseline()
        },
        Device {
            total: 23 * GIB,
            ..baseline()
        },
        Device {
            budget: 8 * GIB - 1,
            ..baseline()
        },
        Device {
            cores: 7,
            ..baseline()
        },
        Device {
            pressure: 0,
            ..baseline()
        },
        Device {
            load: 0.65,
            ..baseline()
        },
        Device {
            cpu_only: true,
            ..baseline()
        },
    ] {
        assert!(!d.measured_reserve("accurate", &p[3]), "{d:?}");
        // Recheck even if the previous scan's successful grade is still cached.
        assert_ne!(d.recommend(&p, "accurate", false, 12 * GIB).0, "accurate");
        let mut pair = p[3].clone();
        d.assess_profile(&mut pair);
        assert_eq!(pair["suitability"], "possible_lag", "{d:?}");
        assert!(pair["load_warning"].is_null());
    }
}

#[test]
fn measured_reserve_never_bypasses_sample_or_pair_checks() {
    let d = Device {
        available: 5 * GIB,
        ..machine()
    };
    let mut sample = json!({"id":"accurate","available":true});
    observed(&mut sample, 0.31, 1160, 548);
    d.assess_profile(&mut sample);
    assert!(sample["load_warning"].is_string());
    for (field, value) in [
        ("installed", json!(false)),
        ("failed", json!(true)),
        ("slow", json!(true)),
        ("slow", Value::Null),
        ("asr_ratio", Value::Null),
        ("asr_ratio", json!(0)),
        ("asr_ratio", json!(0.8)),
        ("first_ms", Value::Null),
        ("first_ms", json!(0)),
        ("first_ms", json!(3600)),
        ("final_ms", Value::Null),
        ("final_ms", json!(0)),
        ("final_ms", json!(1600)),
        ("id", json!("advanced")),
        ("id", json!("maximum")),
        ("id", json!("qwen17_hy7iq2")),
    ] {
        let mut p = sample.clone();
        p[field] = value;
        d.assess_profile(&mut p);
        assert_ne!(p["suitability"], "measured_good", "{p}");
        assert!(p["load_warning"].is_null(), "{p}");
        assert!(
            d.recommend(&[p], "", false, 12 * GIB).0.is_empty(),
            "{field}"
        );
    }
}

#[test]
fn tested_presets_outrank_larger_estimates_in_catalog_order() {
    let d = workstation(64);
    let mut p = full_catalog(&d);
    assert_eq!(d.recommend(&p, "", false, 12 * GIB).0, "maximum");
    for (i, id, ms) in [
        (1, "balanced", 330),
        (3, "accurate", 548),
        (4, "advanced", 900),
    ] {
        observed(&mut p[i], 0.31, 1160, ms);
        grade(&d, &mut p);
        assert_eq!(p[5]["suitability"], "estimated_good");
        let (pick, reason) = d.recommend(&p, "", false, 12 * GIB);
        assert_eq!(pick, id);
        assert!(reason.contains(&format!("{ms} ms")));
    }
}

#[test]
fn existing_setup_survives_and_measured_lag_changes_advice() {
    let mut p = profiles();
    p[3]["installed"] = json!(true);
    let mut d = machine();
    assert_eq!(d.recommend(&p, "accurate", false, 0).0, "accurate");
    d.hot = true;
    assert!(d.recommend(&p, "accurate", false, 0).0.is_empty());
    d.hot = false;
    observed(&mut p[3], 1.05, 1200, 2400);
    grade(&d, &mut p);
    assert_eq!(d.recommend(&p, "accurate", true, 10).0, "balanced");
    p[1]["slow"] = json!(true);
    observed(&mut p[0], 0.2, 1000, 300);
    grade(&d, &mut p);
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
    assert_eq!(d.overview(), "Intel · 메모리 16 GiB\n메모리 여유 10.0 GiB");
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
    observed(&mut p[3], 0.3, 1800, 320);
    grade(&d, &mut p);
    assert_eq!(d.recommend(&p, "accurate", false, 0).0, "accurate");
    observed(&mut p[0], 0.3, 1800, 300);
    grade(&d, &mut p);
    assert_eq!(d.recommend(&p, "accurate", true, 10).0, "light");
}

#[test]
fn cpu_cannot_count_vram_as_ram() {
    let d = Device::from_cpu_probe(br#"{"cpu":"Intel","gpu":"NVIDIA","budget":4294967296,"cores":12,"total":8589934592,"available":7516192768,"load":0.1}"#);
    assert!(d.summary().contains("NVIDIA"));
    assert!(!d.summary().contains("Metal") && !d.summary().contains("GPU 공유"));
    assert!(d.metal_issue().is_none());
    assert_eq!(d.suitability("accurate", &Value::Null).0, "unsupported");
    assert_eq!(d.suitability("light", &Value::Null).0, "estimated_good");
}

#[test]
fn portable_success_does_not_override_the_current_working_set_budget() {
    let mut d = Device {
        cpu_only: true,
        ..workstation(48)
    };
    let sample = json!({"slow":false, "asr_ratio":0.5, "first_ms":1800, "final_ms":710});
    for (id, free) in catalog::PRESETS.into_iter().zip([7, 8, 12, 13, 16, 21]) {
        let budget = CpuBudget::for_profile(id).unwrap();
        assert!(budget.minimum <= budget.measured && budget.measured <= budget.estimated);
        d.available = free * GIB - 1;
        assert_eq!(d.suitability(id, &sample).0, "possible_lag");
        d.available += 1;
        assert_eq!(d.suitability(id, &sample).0, "measured_good");
    }
    d.available = 6 * GIB;
    let mut p = full_catalog(&d);
    observed(&mut p[0], 0.5, 1800, 710);
    grade(&d, &mut p);
    assert_eq!(p[0]["suitability"], "possible_lag");
    assert!(d.recommend(&p, "light", false, 16 * GIB).0.is_empty());
}

#[test]
fn missing_cpu_probe_is_inconclusive() {
    let incomplete =
        Device::from_cpu_probe(br#"{"cores":8,"total":17179869184,"available":10737418240}"#);
    assert!(!incomplete.cpu_observed());
    let d = Device::from_cpu_probe(b"");
    assert_eq!(d.suitability("light", &Value::Null).0, "unknown");
    assert!(!d.summary().contains("0%"));
    assert!(d.recommend(&profiles(), "", false, 10).0.is_empty());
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
        assert_eq!(d.display_tiers(&id, ""), d.tiers());
        d.hot = true;
        assert!(d.recommend(&all, "", false, 12 * GIB).0.is_empty());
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
    d.inference_limits = Some((4, false));
    let quota = d.hardware_key();
    assert_ne!(cpu, quota);
    d.inference_limits = Some((4, true));
    let shared = d.hardware_key();
    assert_ne!(quota, shared);
    d.inference_limits = Some((0, true));
    assert_ne!(cpu, d.hardware_key());
    assert_ne!(shared, d.hardware_key());
    d.inference_limits = Some((2, false));
    assert_ne!(quota, d.hardware_key());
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
    observed(&mut profiles[1], 0.3, 1100, 520);
    grade(&d, &mut profiles);
    assert_eq!(d.recommend(&profiles, "balanced", false, 0).0, "balanced");
    observed(&mut profiles[4], 0.4, 2200, 1220);
    grade(&d, &mut profiles);
    assert_eq!(d.recommend(&profiles, "balanced", false, 0).0, "advanced");
    assert_eq!(d.recommend(&profiles, "advanced", false, 0).0, "advanced");
    d.load = 0.7;
    grade(&d, &mut profiles);
    assert_eq!(profiles[4]["suitability"], "possible_lag");
    assert!(
        d.recommend(&profiles, "advanced", false, 14 * GIB)
            .0
            .is_empty()
    );
}

#[test]
fn tight_sample_margin_blocks_upgrades_unless_they_pass_a_real_test() {
    let d = workstation(64);
    for (key, value) in [
        ("asr_ratio", json!(0.81)),
        ("first_ms", json!(3600)),
        ("final_ms", json!(1610)),
    ] {
        let mut p = full_catalog(&d);
        observed(&mut p[3], 0.2, 1100, 500);
        p[3][key] = value;
        grade(&d, &mut p);
        assert_eq!(p[3]["suitability"], "possible_lag");
        assert_eq!(p[4]["suitability"], "possible_lag");
        let fallback = if key == "asr_ratio" {
            "balanced"
        } else {
            "efficient"
        };
        assert_eq!(d.recommend(&p, "accurate", false, 10 * GIB).0, fallback);
        observed(&mut p[4], 0.4, 1900, 960);
        grade(&d, &mut p);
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
fn comparisons_keep_system_tiers_when_selection_or_recommendation_moves() {
    for (ram, expected) in [
        (16, ["light", "balanced", "efficient", "accurate"]),
        (32, ["light", "balanced", "accurate", "advanced"]),
        (48, ["light", "accurate", "advanced", "maximum"]),
    ] {
        let d = workstation(ram);
        for recommended in expected.into_iter().chain(["", "missing"]) {
            for current in expected.into_iter().chain(["", "missing"]) {
                assert_eq!(d.display_tiers(recommended, current), expected);
            }
        }
    }
}

#[test]
fn comparisons_preserve_catalog_order_and_both_known_choices() {
    let order = catalog::ids().collect::<Vec<_>>();
    let rank = |id: &str| order.iter().position(|&key| key == id);
    let choices = order
        .iter()
        .copied()
        .chain(["", "missing"])
        .collect::<Vec<_>>();
    for ram in [8, 16, 24, 32, 48, 64] {
        let device = workstation(ram);
        let defaults = device.tiers();
        assert_eq!(device.display_tiers("", ""), defaults);
        for &recommended in &choices {
            for &active in &choices {
                let shown = device.display_tiers(recommended, active);
                assert_eq!(shown.len(), 4);
                assert_eq!(shown[0], "light");
                let ranks = shown.iter().map(|id| rank(id).unwrap());
                assert!(ranks.is_sorted_by(|a, b| a < b));
                for id in [recommended, active] {
                    assert_eq!(shown.contains(&id), rank(id).is_some());
                }
                assert!(
                    shown
                        .iter()
                        .all(|id| *id == active || *id == recommended || defaults.contains(id))
                );
                if defaults.contains(&active) && defaults.contains(&recommended) {
                    assert_eq!(shown, defaults);
                }
            }
        }
    }
}

#[test]
fn quick_switch_replaces_the_previous_comparison_on_either_side() {
    let initial = json!(machine().display_tiers("accurate", "efficient"));
    let tiers = initial.as_array().unwrap().iter().filter_map(Value::as_str);
    let switched = Device::comparison_tiers(tiers, "accurate", "turbo_hy18q8");
    assert_eq!(switched, ["light", "balanced", "accurate", "turbo_hy18q8"]);
    assert_eq!(
        Device::comparison_tiers(switched, "accurate", "efficient"),
        ["light", "balanced", "efficient", "accurate"]
    );
    assert_eq!(
        Device::comparison_tiers(["missing", "light", "light", "turbo_hy18q8"], "", ""),
        ["turbo_hy18q8", "light"]
    );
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

#[test]
fn portable_qwen_pairs_keep_preset_headroom_as_translator_size_increases() {
    let mut d = Device {
        cpu_only: true,
        budget: 0,
        ..workstation(32)
    };
    let profiles = trial_profiles(&d);
    let mt = |p: &Value| p["mt_bytes"].as_u64().unwrap();
    for (asr, reference) in [("qwen06cpu", "balanced"), ("qwen17cpu", "accurate")] {
        let mut pairs: Vec<_> = profiles.iter().filter(|p| p["qwen"] == asr).collect();
        pairs.sort_by_key(|p| mt(p));
        let anchor = pairs.iter().find(|p| p["id"] == reference).unwrap();
        for tested in [false, true] {
            let mut previous = 0;
            for &p in &pairs {
                let id = p["id"].as_str().unwrap();
                let floor = d.memory_floor(id, tested).unwrap();
                assert!(floor > previous, "{id} tested={tested}");
                previous = floor;
                if catalog::PRESETS.contains(&id) {
                    continue;
                }
                let extra = mt(p) - mt(anchor);
                assert_eq!(floor, d.memory_floor(reference, tested).unwrap() + extra);
                let disk = p["asr_bytes"].as_u64().unwrap() + mt(p);
                assert_eq!(p["runtime_bytes"], disk + GIB);
                assert!(floor >= disk + 3 * GIB);

                let mut pair = p.clone();
                if tested {
                    observed(&mut pair, 0.3, 1400, 600);
                }
                for (free, ready) in [(floor - 1, false), (floor, true)] {
                    d.available = free;
                    d.assess_profile(&mut pair);
                    assert_eq!(pair["memory_bytes"], floor);
                    assert_eq!(pair["test_deferred"], !ready);
                    let healthy = if tested { "measured_good" } else { "unknown" };
                    assert_eq!(
                        pair["suitability"],
                        if ready { healthy } else { "possible_lag" }
                    );
                    assert_eq!(d.can_test_now(id, tested, true), ready);
                    assert_eq!(d.fits_system(id, &pair), tested);
                }
            }
        }
    }
}

#[test]
fn portable_qwen_recovery_trial_needs_the_full_initial_budget() {
    let mut d = Device {
        cpu_only: true,
        ..workstation(32)
    };
    let mut profiles = trial_profiles(&d);
    let active = profiles.iter_mut().find(|p| p["id"] == "advanced").unwrap();
    observed(active, 0.3, 1700, 1610);
    grade(&d, &mut profiles);
    let id = "qwen17_hy7iq2";
    let initial = d.memory_floor(id, false).unwrap();
    let measured = d.memory_floor(id, true).unwrap();
    let trial = |d: &Device| d.trial_candidate(&profiles, "advanced", "", 32 * GIB);
    d.available = initial;
    assert_eq!(trial(&d), Some((id, "translation")));
    d.available -= 1;
    assert_eq!(trial(&d), None);
    assert!(d.can_test_now(id, true, true));
    d.total = 12 * GIB;
    d.available = 11 * GIB;
    assert_eq!(d.test_memory(id, false), (Some(initial), true));
    assert_eq!(d.test_memory(id, true), (Some(measured), true));
}

#[test]
fn whisper_and_metal_direct_pairs_keep_their_original_reserves() {
    for cpu_only in [false, true] {
        let d = Device {
            cpu_only,
            ..machine()
        };
        for p in trial_profiles(&d) {
            let id = p["id"].as_str().unwrap();
            if catalog::PRESETS.contains(&id) || (cpu_only && p["recognizer_kind"] != "whisper") {
                continue;
            }
            let disk = p["asr_bytes"].as_u64().unwrap() + p["mt_bytes"].as_u64().unwrap();
            for tested in [false, true] {
                assert_eq!(d.memory_floor(id, tested), Some(disk + 2 * GIB), "{id}");
            }
        }
    }
}

#[test]
fn active_measured_direct_pair_precedes_estimates_only() {
    let active = "qwen06_hy7q4";
    for cpu_only in [false, true] {
        let mut d = Device {
            cpu_only,
            ..machine()
        };
        let mut pairs = full_catalog(&d);
        let index = pairs.iter().position(|p| p["id"] == active).unwrap();
        let predicted = if cpu_only { "balanced" } else { "accurate" };
        let free = 32 * GIB;
        grade(&d, &mut pairs);
        assert_eq!(d.recommend(&pairs, active, false, free).0, predicted);
        observed(&mut pairs[index], 0.4, 1200, 510);
        grade(&d, &mut pairs);
        let (id, reason) = d.recommend(&pairs, active, false, free);
        assert_eq!(id, active);
        assert!(reason.contains("510 ms"));
        assert!(d.display_tiers(&id, active).contains(&active));
        assert_eq!(d.recommend(&pairs, "", false, free).0, predicted);
        pairs[index]["installed"] = false.into();
        assert_eq!(d.recommend(&pairs, active, false, free).0, predicted);
        pairs[index]["installed"] = true.into();
        d.available = 3 * GIB;
        assert_ne!(d.recommend(&pairs, active, false, free).0, active);
        d.available = 14 * GIB;
        observed(&mut pairs[0], 0.4, 1400, 600);
        grade(&d, &mut pairs);
        assert_eq!(d.recommend(&pairs, active, false, free).0, "light");
    }
}

#[test]
fn comparison_slots_never_exclude_a_fitting_pair() {
    for ram in [16, 24, 32, 48, 64] {
        let mut d = workstation(ram);
        for (free, expected) in [(5, "balanced"), (6, "efficient"), (7, "accurate")] {
            d.available = free * GIB;
            let id = d.recommend(&full_catalog(&d), "", false, 12 * GIB).0;
            assert_eq!(id, expected, "{ram} GiB with {free} GiB free");
            assert!(d.display_tiers(&id, "").contains(&expected));
        }
    }
}

#[test]
fn the_smallest_pair_still_requires_runtime_headroom() {
    let mut d = machine();
    for spare in [21 * GIB / 10, 3 * GIB - 1, 3 * GIB] {
        for metal_limited in [false, true] {
            d.budget = if metal_limited { spare } else { 16 * GIB };
            d.available = if metal_limited { 10 * GIB } else { spare };
            let mut p = full_catalog(&d);
            for cached in [false, true] {
                if cached {
                    observed(&mut p[0], 0.21, 1200, 420);
                    grade(&d, &mut p);
                }
                let id = d.recommend(&p, "", false, 12 * GIB).0;
                assert_eq!(id, if spare >= 3 * GIB { "light" } else { "" });
            }
        }
    }
}

#[test]
fn recovery_prefers_tested_alternatives_even_outside_the_carousel() {
    let d = machine();
    let mut p = full_catalog(&d);
    observed(&mut p[2], 1.04, 2900, 2390);
    observed(&mut p[1], 0.27, 1200, 440);
    grade(&d, &mut p);
    assert_eq!(d.recommend(&p, "efficient", true, 0).0, "balanced");
    observed(&mut p[0], 1.04, 2900, 2390);
    let custom = "turbo_hy18q8";
    let item = p.iter_mut().find(|p| p["id"] == custom).unwrap();
    observed(item, 0.17, 1230, 370);
    grade(&d, &mut p);
    let id = d.recommend(&p, "light", true, 0).0;
    assert_eq!(id, custom);
    let shown = d.display_tiers(&id, "light");
    assert_eq!(shown.len(), 4);
    assert!(shown.contains(&custom) && shown.contains(&"light"));
}

#[test]
fn compact_pairs_with_nearly_equal_final_lag_favor_an_earlier_first_translation() {
    let d = Device {
        cpu_only: true,
        cores: 4,
        total: 8 * GIB,
        available: 5 * GIB,
        ..machine()
    };
    let tick = crate::TICK.as_millis() as u64;
    let fast_start = "turbo_hy18q4";
    let fast_end = "wsmall_hy18q4";
    let mut p = trial_profiles(&d);
    for (delay, expected) in [(0, fast_start), (tick - 1, fast_start), (tick, fast_end)] {
        for row in &mut p {
            if row["id"] == fast_start {
                observed(row, 0.35, 1400, 500 + delay);
            } else if row["id"] == fast_end {
                observed(row, 0.27, 3100, 500);
            }
        }
        grade(&d, &mut p);
        for _ in 0..2 {
            assert_eq!(d.system_recommendation(&p, "").0, expected);
            assert_eq!(d.recommend(&p, "", false, 0).0, expected);
            assert_eq!(d.system_recommendation(&p, fast_end).0, fast_end);
            p.reverse();
        }
    }
}

#[test]
fn recovery_requires_a_full_display_tick_to_displace_a_tested_preset() {
    let d = machine();
    let tick = crate::TICK.as_millis() as u64;
    let direct = "turbo_hy18q8";
    for evidence in ["sample", "usage"] {
        let mut p = full_catalog(&d);
        let i = p.iter().position(|row| row["id"] == direct).unwrap();
        p[i]["evidence"] = evidence.into();
        observed(&mut p[2], 1.04, 2900, 2390);
        observed(&mut p[1], 0.27, 1200, 440);
        for (lead, expected) in [
            (0, "balanced"),
            (1, "balanced"),
            (tick - 1, "balanced"),
            (tick, direct),
        ] {
            observed(&mut p[i], 0.17, 1200, 440 - lead);
            grade(&d, &mut p);
            assert_eq!(
                d.recommend(&p, "efficient", true, 0).0,
                expected,
                "{evidence} {lead}"
            );
        }
        for (delay, expected) in [(tick - 1, direct), (tick, "balanced"), (2200, "balanced")] {
            observed(&mut p[i], 0.17, 1200 + delay, 440 - tick);
            grade(&d, &mut p);
            assert_eq!(
                d.recommend(&p, "efficient", true, 0).0,
                expected,
                "{evidence} first translation +{delay}ms"
            );
        }
        // A rejected preset cannot impose a tie margin on the only alternative.
        p[1]["needs_review"] = true.into();
        observed(&mut p[i], 0.17, 1200, 441);
        grade(&d, &mut p);
        assert_eq!(d.recommend(&p, "efficient", true, 0).0, direct);
        observed(&mut p[i], 0.8, 1200, 441);
        grade(&d, &mut p);
        assert!(d.recommend(&p, "efficient", true, 0).0.is_empty());
    }
}

#[test]
fn equal_final_lag_prefers_the_earlier_first_translation_regardless_of_catalog_order() {
    let d = machine();
    let mut profiles = full_catalog(&d);
    observed(&mut profiles[0], 0.22, 1700, 440);
    observed(&mut profiles[1], 0.27, 1200, 440);
    observed(&mut profiles[2], 1.04, 2900, 2390);
    grade(&d, &mut profiles);
    for _ in 0..2 {
        assert_eq!(d.recommend(&profiles, "efficient", true, 0).0, "balanced");
        profiles.reverse();
    }
}

#[test]
fn past_direct_usage_only_displaces_an_active_sample_with_a_clear_speed_gain() {
    let d = machine();
    let mut p = full_catalog(&d);
    let active = "wsmall_hy18q4";
    let direct = "turbo_hy18q8";
    let current = p.iter().position(|row| row["id"] == active).unwrap();
    let other = p.iter().position(|row| row["id"] == direct).unwrap();
    observed(&mut p[current], 0.28, 1200, 440);
    observed(&mut p[other], 0.17, 1200, 439);
    p[other]["evidence"] = "usage".into();
    grade(&d, &mut p);
    assert_eq!(d.recommend(&p, active, false, 0).0, active);
    p[other]["final_ms"] = 370.into();
    assert_eq!(d.recommend(&p, active, false, 0).0, direct);
    p[other]["first_ms"] = 3400.into();
    assert_eq!(d.recommend(&p, active, false, 0).0, active);
    p[other]["first_ms"] = 1200.into();
    p[current]["evidence"] = "usage".into();
    assert_eq!(d.recommend(&p, active, false, 0).0, active);
}

#[test]
fn cpu_recovery_needs_evidence_before_upgrading_the_recognizer() {
    let d = Device {
        cpu_only: true,
        ..workstation(32)
    };
    let mut p = full_catalog(&d);
    let custom = "turbo_hy18q4";
    observed(
        p.iter_mut().find(|p| p["id"] == custom).unwrap(),
        0.18,
        2100,
        2900,
    );
    grade(&d, &mut p);
    // With the translator already at Q4, changing only the recognizer
    // would not address the measured translation delay.
    assert!(d.recommend(&p, custom, true, 12 * GIB).0.is_empty());
    observed(&mut p[0], 0.85, 3000, 1750);
    grade(&d, &mut p);
    assert_eq!(p[0]["suitability"], "possible_lag");
    assert_eq!(p[1]["suitability"], "possible_lag");
    assert!(d.recommend(&p, "light", false, 12 * GIB).0.is_empty());
    observed(&mut p[1], 0.4, 1800, 590);
    grade(&d, &mut p);
    assert_eq!(d.recommend(&p, "light", false, 0).0, "balanced");
}

#[test]
fn marginal_or_failed_tests_do_not_lead_to_heavier_unverified_pairs() {
    let d = workstation(64);
    for (index, id) in [(0, "light"), (2, "efficient"), (4, "advanced")] {
        for failure in [true, false] {
            let mut p = full_catalog(&d);
            if failure {
                p[index]["failed"] = true.into();
                p[index]["installed"] = true.into();
            } else {
                observed(&mut p[index], 0.4, 1900, 1630);
            }
            grade(&d, &mut p);
            assert_eq!(p[index + 1]["suitability"], "possible_lag");
            for active in [id, ""] {
                let pick = d.recommend(&p, active, false, 16 * GIB).0;
                assert!(!catalog::PRESETS[index..].contains(&pick.as_str()));
            }
        }
    }
}

#[test]
fn first_install_matrix_uses_the_target_catalog_and_never_promotes_an_unsafe_pair() {
    let mut scenarios = 0;
    for cpu_only in [false, true] {
        let catalog = catalog::test_catalog(cpu_only);
        let mut presets = catalog["profiles"].as_array().unwrap()[..6].to_vec();
        for (p, id) in presets.iter_mut().zip(catalog::PRESETS) {
            assert_eq!(p["id"], id);
            let files = |kind: &str| -> u64 {
                catalog["components"][p[kind].as_str().unwrap()]["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f["size"].as_u64().unwrap())
                    .sum()
            };
            let bytes = files("qwen") + files("hy");
            p["available"] = true.into();
            p["installed"] = false.into();
            p["required_bytes"] = (bytes + (64 << 20)).into();
        }
        for ram in [4, 8, 12, 16, 24, 32, 48, 64] {
            for cores in [2, 4, 6, 8, 12, 16] {
                for available in [2, 3, 4, 6, 7, 10, 14, 22, 32] {
                    if available >= ram {
                        continue;
                    }
                    for load in [0.2, 0.7, 0.95] {
                        let d = Device {
                            cpu_only,
                            cores,
                            available: available * GIB,
                            load,
                            total: ram * GIB,
                            budget: if cpu_only { 0 } else { ram * 3 * GIB / 4 },
                            bandwidth: 185.,
                            ..machine()
                        };
                        grade(&d, &mut presets);
                        let mut previous = 0;
                        for disk in [0, 3, 4, 6, 9, 16] {
                            scenarios += 1;
                            let (id, _) = d.recommend(&presets, "", false, disk * GIB);
                            let eligible = presets.iter().rfind(|p| {
                                p["suitability"] == "estimated_good"
                                    && p["required_bytes"].as_u64().unwrap() <= disk * GIB
                            });
                            assert_eq!(
                                id,
                                eligible.and_then(|p| p["id"].as_str()).unwrap_or(""),
                                "cpu={cpu_only}, ram={ram}, cores={cores}, available={available}, load={load}, disk={disk}"
                            );
                            if id.is_empty() {
                                assert_eq!(previous, 0);
                                continue;
                            }
                            let rank = catalog::PRESETS.iter().position(|v| *v == id).unwrap() + 1;
                            assert!(rank >= previous);
                            previous = rank;
                            assert!(available >= 3 && load < 0.82);
                            if cpu_only {
                                assert!(available >= 7 && cores >= 4 && rank <= 2 && load < 0.65);
                            }
                            let shown = d.display_tiers(&id, "");
                            assert!((3..=4).contains(&shown.len()));
                            assert!(shown.contains(&id.as_str()));
                        }
                    }
                }
            }
        }
    }
    println!("{scenarios} first-install device and disk combinations");
}

fn trial_profiles(d: &Device) -> Vec<Value> {
    let catalog = catalog::test_catalog(d.cpu_only);
    let mut list = catalog["profiles"].as_array().unwrap().clone();
    for p in &mut list {
        catalog::annotate(&catalog, p).unwrap();
        p["required_bytes"] =
            (p["asr_bytes"].as_u64().unwrap() + p["mt_bytes"].as_u64().unwrap()).into();
        p["available"] = true.into();
    }
    grade(d, &mut list);
    list
}

#[test]
fn a_computer_below_the_smallest_floor_gets_no_install_prompt() {
    let d = Device {
        cpu_only: true,
        cores: 4,
        total: 3 * GIB,
        available: 2 * GIB,
        ..machine()
    };
    let p = trial_profiles(&d);
    let (id, reason) = d.system_recommendation(&p, "");
    assert!(id.is_empty());
    assert!(reason.contains("전체 메모리"));
    assert!(d.comparison_defaults(&p).is_empty());
    assert!(d.comparison(&p, "", &id, 64 * GIB).trial.is_empty());
}

#[test]
fn slow_small_retest_on_a_compact_pc_prompts_recovery() {
    let d = Device {
        cpu_only: true,
        cores: 4,
        total: 8 * GIB,
        available: 5 * GIB,
        ..machine()
    };
    let small = "wsmall_hy18q4";
    let mut p = trial_profiles(&d);
    let (id, reason) = d.system_recommendation(&p, "");
    assert!(id.is_empty());
    assert!(reason.contains("메모리를 적게"));
    let i = p.iter().position(|row| row["id"] == small).unwrap();
    observed(&mut p[i], 0.4, 1500, 580);
    grade(&d, &mut p);
    assert_eq!(d.system_recommendation(&p, small).0, small);

    observed(&mut p[i], 1.2, 1500, 580);
    grade(&d, &mut p);
    let (id, reason) = d.system_recommendation(&p, small);
    assert!(id.is_empty());
    assert!(reason.contains("다시 측정"));
    let comparison = d.comparison(&p, small, &id, 32 * GIB);
    assert!(comparison.trial.is_empty());
    assert!(comparison.alternative.is_empty());
}

#[test]
fn small_stays_visible_on_low_end_pcs_when_a_trial_is_unsafe() {
    let small = "wsmall_hy18q4";
    let mut d = Device {
        cpu_only: true,
        total: 8 * GIB,
        budget: 0,
        ..machine()
    };
    for (available, cores, load, disk, expect_trial, expected) in [
        (4, 4, 0.2, 64, true, ""),
        (3, 4, 0.2, 64, false, ""),
        (4, 4, 0.65, 64, false, ""),
        (4, 4, -1., 64, false, ""),
        (4, 2, 0.2, 64, false, ""),
        (4, 4, 0.2, 1, false, ""),
        (7, 4, 0.2, 64, false, "light"),
    ] {
        d.available = available * GIB;
        d.cores = cores;
        d.load = load;
        let profiles = trial_profiles(&d);
        let (rec, reason) = d.recommend(&profiles, "", false, disk * GIB);
        if load < 0. {
            assert!(reason.contains("성능 정보"));
        } else if cores < 4 {
            assert!(reason.contains("코어"));
        } else if load >= 0.65 {
            assert!(reason.contains("CPU 부하"));
        }
        let trial = d.trial_candidate(&profiles, "", &rec, disk * GIB);
        assert_eq!(rec, expected);
        assert_eq!(trial, expect_trial.then_some((small, "memory")));
        let defaults = d.comparison_defaults(&profiles);
        assert_eq!(defaults, [small, "wsmall_hy18q8", "turbo_hy18q4"]);
        let tiers = Device::comparison_tiers(defaults, &rec, "");
        assert_eq!(tiers.first().copied(), Some(small));
        assert_eq!(tiers.contains(&"light"), !rec.is_empty());
        assert!(!tiers.contains(&"balanced"));
    }
    d.total = 16 * GIB;
    for cpu_only in [true, false] {
        d.cpu_only = cpu_only;
        for free in [3, 14] {
            d.available = free * GIB;
            assert_eq!(
                d.comparison_defaults(&trial_profiles(&d)).contains(&small),
                cpu_only
            );
        }
    }
}

#[test]
fn trial_is_optional_and_does_not_turn_small_into_an_estimate() {
    let mut d = Device {
        cpu_only: true,
        total: 8 * GIB,
        available: 3_686_001_295,
        cores: 4,
        budget: 0,
        ..machine()
    };
    let small = "wsmall_hy18q4";
    let disk = 1_538_517_647;
    let mut p = trial_profiles(&d);
    let trial = |d: &Device, p: &[Value], free| d.trial_candidate(p, "", "", free);
    assert_eq!(d.recommend(&p, "", false, 32 * GIB).0, "");
    assert_eq!(trial(&d, &p, disk), Some((small, "memory")));
    assert_eq!(trial(&d, &p, disk - 1), None);
    p[0]["installed"] = true.into();
    assert_eq!(
        d.trial_candidate(&p, "light", "", disk),
        Some((small, "memory"))
    );
    p[0]["installed"] = false.into();
    for invalid in [
        Device {
            available: d.available - 1,
            ..d.clone()
        },
        Device {
            available: 7 * GIB,
            ..d.clone()
        },
        Device {
            load: 0.65,
            ..d.clone()
        },
        Device {
            load: -1.,
            ..d.clone()
        },
        Device {
            cores: 3,
            ..d.clone()
        },
        Device {
            pressure: 2,
            ..d.clone()
        },
        Device {
            hot: true,
            ..d.clone()
        },
        Device {
            total: 0,
            ..d.clone()
        },
    ] {
        assert_eq!(trial(&invalid, &p, disk), None);
    }
    let ix = p.iter().position(|a| a["id"] == small).unwrap();
    p[ix]["available"] = false.into();
    assert_eq!(trial(&d, &p, disk), None);
    p[ix]["available"] = true.into();
    p[ix]["installed"] = true.into();
    assert_eq!(trial(&d, &p, 0), Some((small, "memory")));
    p[ix]["failed"] = true.into();
    assert_eq!(trial(&d, &p, disk), None);
    p[ix]["failed"] = false.into();
    observed(&mut p[ix], 0.81, 2200, 700);
    grade(&d, &mut p);
    assert!(trial(&d, &p, disk).is_none());
    assert!(d.recommend(&p, "", false, disk).0.is_empty());
    observed(&mut p[ix], 0.48, 1900, 630);
    grade(&d, &mut p);
    assert_eq!(d.recommend(&p, "", false, 0).0, small);
    d.available = 9 * GIB;
    d.total = 16 * GIB;
    grade(&d, &mut p);
    // Speed alone must not displace a safe preset when memory recovers.
    assert_eq!(d.recommend(&p, "", false, 32 * GIB).0, "light");
    assert_eq!(d.recommend(&p, small, false, 32 * GIB).0, small);
    d.available = 3 * GIB;
    assert_eq!(d.recommend(&p, "", false, 32 * GIB).0, "");
}

#[test]
fn additional_whisper_variants_can_only_suggest_testing_the_compact_recognizer() {
    let d = workstation(48);
    for id in ["wsmallq8", "wmediumq5", "turboq5"] {
        let mut p = trial_profiles(&d);
        let key = format!("{id}_hy18q4");
        let current = p.iter_mut().find(|v| v["id"] == key).unwrap();
        current["access"] = "eligible".into();
        observed(current, 0.92, 1700, 1700);
        grade(&d, &mut p);
        assert!(d.recommend(&p, &key, false, 32 * GIB).0.is_empty());
        assert_eq!(
            d.trial_candidate(&p, &key, "", 32 * GIB),
            Some(("wsmall_hy18q4", "recognition"))
        );
    }
}

fn compact_pc() -> Device {
    Device {
        cpu_only: true,
        cores: 4,
        total: 8 * GIB,
        available: 5 * GIB,
        ..machine()
    }
}

#[test]
fn eligible_pairs_need_complete_local_measurements_before_activation() {
    let d = compact_pc();
    let mut list = trial_profiles(&d);
    let pair = list
        .iter_mut()
        .find(|p| p["id"] == "wsmallq8_hy18q4")
        .unwrap();
    pair["access"] = "eligible".into();
    observed(pair, 0.4, 1200, 500);
    d.assess_profile(pair);
    assert_eq!(pair["test_first"], false);
    pair["first_ms"] = Value::Null;
    d.assess_profile(pair);
    assert_eq!(pair["test_first"], true);
}

#[test]
fn manual_pairs_need_a_complete_check_and_never_drive_device_advice() {
    for d in [compact_pc(), workstation(48)] {
        let mut list = trial_profiles(&d);
        let expected = d.system_recommendation(&list, "");
        let defaults = d.comparison_defaults(&list);
        let mut checked = 0;
        for p in list.iter_mut().filter(|p| p["access"] == "experimental") {
            checked += 1;
            assert_eq!(p["test_first"], true);
            assert!(!defaults.contains(&p["id"].as_str().unwrap()));
            observed(p, 0.2, 900, 250);
            p["evidence"] = "usage".into();
            for (key, value) in [
                ("installed", json!(false)),
                ("expired", json!(true)),
                ("failed", json!(true)),
                ("needs_review", json!(true)),
                ("asr_ratio", json!(0.)),
                ("first_ms", Value::Null),
                ("final_ms", Value::Null),
            ] {
                let mut partial = p.clone();
                partial[key] = value;
                d.assess_profile(&mut partial);
                assert_eq!(partial["test_first"], true, "{key}");
            }
        }
        assert_eq!(checked, 6);
        for access in ["experimental", "manual", "unknown"] {
            for p in list.iter_mut().filter(|p| p.get("access").is_some()) {
                p["access"] = access.into();
            }
            grade(&d, &mut list);
            for p in list.iter().filter(|p| p["access"] == access) {
                let id = p["id"].as_str().unwrap();
                assert_eq!(p["test_first"], false);
                assert!(!recommendation::reliable(p, &list));
                assert_eq!(d.system_recommendation(&list, id), expected);
                assert_eq!(d.recommend(&list, id, true, 32 * GIB).0, expected.0);
                let comparison = d.comparison(&list, id, &expected.0, 32 * GIB);
                assert_ne!(comparison.trial, id);
                assert!(comparison.alternative.is_empty());
                assert!(Device::comparison_tiers(defaults.clone(), &expected.0, id).contains(&id));
            }
            assert_eq!(d.comparison_defaults(&list), defaults);
        }
    }
}

#[test]
fn manual_warnings_cannot_suppress_an_eligible_neighbor_or_infer_a_bottleneck() {
    let d = compact_pc();
    let mut list = trial_profiles(&d);
    let manual = "wsmall_hy18q8";
    let p = list.iter_mut().find(|p| p["id"] == manual).unwrap();
    observed(p, 0.9, 2100, 1200);
    p["access"] = "manual".into();
    p["usage_warning"] = "recognition".into();
    p["content_warning"] = true.into();
    p["content_issue"] = "recognition".into();
    grade(&d, &mut list);
    let small = "wsmall_hy18q4";
    let p = list.iter().find(|p| p["id"] == small).unwrap();
    assert!(p["related_warning"].is_null());
    assert_eq!(d.memory_saver(&list, &d.comparison_defaults(&list)), small);
    assert_eq!(
        d.system_recommendation(&list, manual),
        d.system_recommendation(&list, "")
    );
    assert_eq!(
        d.trial_candidate(&list, manual, "", 32 * GIB),
        Some((small, "memory"))
    );
}

#[test]
fn qualified_whisper_upgrades_need_matching_local_timings_and_keep_stable_advice() {
    let d = compact_pc();
    let tick = crate::TICK.as_millis() as u64;
    for asr in ["wsmallq8", "wmediumq5", "turboq5"] {
        for mt in ["hy18q4", "hy18q8"] {
            let base = format!("wsmall_{mt}");
            let next = format!("{asr}_{mt}");
            let mut list = trial_profiles(&d);
            let i = list.iter().position(|p| p["id"] == base).unwrap();
            let j = list.iter().position(|p| p["id"] == next).unwrap();
            list[j]["access"] = "eligible".into();
            let defaults = d.comparison_defaults(&list);
            assert_eq!(defaults.len(), 3);
            assert_eq!(defaults.contains(&next.as_str()), mt == "hy18q4");
            assert_eq!(d.memory_saver(&list, &defaults), "wsmall_hy18q4");
            assert!(d.system_recommendation(&list, "").0.is_empty());
            observed(&mut list[i], 0.34, 1500, 500);
            grade(&d, &mut list);
            let rec = d.system_recommendation(&list, &base).0;
            assert_eq!(rec, base);
            let c = d.comparison(&list, &base, &rec, 32 * GIB);
            assert_eq!((c.trial, c.trial_reason), (next.as_str(), "upgrade"));
            assert!(d.comparison(&list, &base, &rec, 0).trial.is_empty());
            for (first, last) in [(tick, 0), (0, tick)] {
                observed(&mut list[j], 0.4, 1500 + first, 500 + last);
                grade(&d, &mut list);
                assert_eq!(d.system_recommendation(&list, &base).0, base);
            }
            observed(&mut list[j], 0.4, 1500 + tick - 1, 500 + tick - 1);
            for (available, load) in [(5, 0.2), (2, 0.2), (5, 0.85), (0, -1.)] {
                let pc = Device {
                    available: available * GIB,
                    load,
                    ..d.clone()
                };
                grade(&pc, &mut list);
                assert_eq!(pc.system_recommendation(&list, &base).0, next);
                assert_eq!(pc.comparison_defaults(&list), defaults);
                let ready = pc.recommend(&list, &base, false, 0).0;
                assert_eq!(
                    ready,
                    if available == 5 && load == 0.2 {
                        next.as_str()
                    } else {
                        ""
                    }
                );
            }
            list[i]["evidence"] = "usage".into();
            grade(&d, &mut list);
            assert_eq!(d.system_recommendation(&list, &base).0, base);
        }
    }
}

#[test]
fn a_qualified_whisper_comparison_keeps_the_other_stage_and_checks_each_pair() {
    let d = compact_pc();
    let mut list = trial_profiles(&d);
    let current = "wmediumq5_hy18q8";
    let translation = "wmediumq5_hy18q4";
    let recognition = "turboq5_hy18q8";
    let i = list.iter().position(|p| p["id"] == current).unwrap();
    let j = list.iter().position(|p| p["id"] == translation).unwrap();
    let k = list.iter().position(|p| p["id"] == recognition).unwrap();
    list[i]["access"] = "eligible".into();
    list[k]["access"] = "eligible".into();
    observed(&mut list[i], 0.3, 1300, 1800);
    let trial = |list: &[Value]| d.trial_candidate(list, current, "", 32 * GIB);
    grade(&d, &mut list);
    assert_eq!(trial(&list), None);
    list[j]["access"] = "eligible".into();
    assert_eq!(trial(&list), Some((translation, "translation")));
    observed(&mut list[i], 0.3, 1300, 500);
    list[i]["content_warning"] = true.into();
    list[i]["content_issue"] = "recognition".into();
    grade(&d, &mut list);
    assert_eq!(trial(&list), Some((recognition, "check_recognition")));
    list[k]["failed"] = true.into();
    assert_eq!(trial(&list), Some(("turbo_hy18q8", "check_recognition")));
}

#[test]
fn an_offline_only_pair_can_stay_installed_without_being_recommended() {
    let d = workstation(48);
    let mut p = trial_profiles(&d);
    observed(&mut p[0], 0.44, 1300, 590);
    grade(&d, &mut p);
    assert!(recommendation::reliable(&p[0], &p));
    p[0]["offline_only"] = true.into();
    assert!(!recommendation::reliable(&p[0], &p));
    assert_ne!(d.system_recommendation(&p, "light").0, "light");
}

#[test]
fn trial_changes_only_the_slow_stage_and_never_promotes_a_failed_pair() {
    let mut d = workstation(48);
    let mut p = trial_profiles(&d);
    let test = |d: &Device, p: &[Value], active| d.trial_candidate(p, active, "", 32 * GIB);
    observed(&mut p[2], 0.87, 3100, 1300);
    grade(&d, &mut p);
    assert_eq!(
        test(&d, &p, "efficient"),
        Some(("turbo_hy18q4", "recognition"))
    );
    let turbo = p.iter().position(|v| v["id"] == "turbo_hy18q4").unwrap();
    p[turbo]["failed"] = true.into();
    assert_eq!(
        test(&d, &p, "efficient"),
        Some(("wsmall_hy18q4", "recognition"))
    );
    observed(&mut p[2], 0.52, 1700, 1610);
    grade(&d, &mut p);
    assert_eq!(test(&d, &p, "efficient"), None);
    let mut p = trial_profiles(&d);
    observed(&mut p[4], 0.3, 1700, 1610);
    grade(&d, &mut p);
    assert_eq!(
        test(&d, &p, "advanced"),
        Some(("qwen17_hy7iq2", "translation"))
    );
    p[4]["failed"] = true.into();
    assert_eq!(test(&d, &p, "advanced"), None);
    d = machine();
    d.available = 6 * GIB;
    let p = trial_profiles(&d);
    // The fixture simulates Metal on every host, but trial_candidate also
    // checks the compiled catalog. Portable builds exclude the Lite encoder.
    let lite = "qwen17lite_hy18q4";
    assert!(p.iter().any(|profile| profile["id"] == lite));
    assert_eq!(catalog::is_profile(lite), cfg!(target_os = "macos"));
    assert_eq!(
        d.trial_candidate(&p, "", "efficient", 32 * GIB),
        cfg!(target_os = "macos").then_some((lite, "memory"))
    );
    assert!(d.trial_candidate(&p, "", "efficient", 0).is_none());
}

#[test]
fn trial_uses_current_resources_and_constrains_every_comparison() {
    let mut count = 0;
    for cpu_only in [true, false] {
        for total in [8, 12, 16, 24, 32, 48, 64] {
            for cores in [2, 4, 6, 8, 10, 12, 16] {
                let mut d = Device {
                    cpu_only,
                    cores,
                    ..workstation(total)
                };
                let mut p = trial_profiles(&d);
                for available in [2, 3, 4, 6, 7, 8, 9, 13, 15, 20, 26, 32] {
                    if available > total {
                        continue;
                    }
                    d.available = available * GIB;
                    grade(&d, &mut p);
                    let rec = d.recommend(&p, "", false, 32 * GIB).0;
                    let trial = d.trial_candidate(&p, "", &rec, 32 * GIB);
                    if let Some((id, _)) = trial {
                        let row = p.iter().find(|v| v["id"] == id).unwrap();
                        assert_ne!(rec, id);
                        assert_eq!(row["suitability"], "unknown");
                        assert_ne!(row["installed"], true);
                        assert!(d.trial_candidate(&p, "", &rec, 0).is_none());
                        assert!(cores >= 4);
                        assert!(!cpu_only || !id.contains("lite"));
                        for current in ["", "wsmall_hy18q8", "maximum"] {
                            let defaults = d.comparison_defaults(&p);
                            let rows =
                                Device::comparison_tiers(defaults.iter().copied(), &rec, current);
                            assert!((3..=4).contains(&rows.len()));
                            for must in [defaults[0], current, rec.as_str()] {
                                assert!(must.is_empty() || rows.contains(&must));
                            }
                            assert_eq!(
                                rows.iter().collect::<std::collections::HashSet<_>>().len(),
                                rows.len()
                            );
                        }
                    }
                    count += 1;
                }
            }
        }
    }
    assert!(count > 800);
}

#[test]
fn trial_is_not_displaced_by_an_unrelated_estimate() {
    let d = Device {
        cpu_only: true,
        ..workstation(32)
    };
    for (id, ratio, trial) in [
        ("advanced", 0.32, Some(("qwen17_hy7iq2", "translation"))),
        ("accurate", 0.32, Some(("efficient", "translation"))),
        ("balanced", 0.89, Some(("turbo_hy18q8", "recognition"))),
        ("wsmall_hy18q4", 0.89, None),
        ("light", 0.83, Some(("turbo_hy18q4", "recognition"))),
    ] {
        let mut p = trial_profiles(&d);
        let item = p.iter_mut().find(|p| p["id"] == id).unwrap();
        observed(item, ratio, 1700, 1700);
        grade(&d, &mut p);
        let rec = d.recommend(&p, id, false, 32 * GIB).0;
        assert!(rec.is_empty(), "{id} -> {rec}");
        assert_eq!(d.trial_candidate(&p, id, &rec, 32 * GIB), trial);
    }
    let d = Device {
        cores: 8,
        available: 14 * GIB,
        ..d
    };
    let p = trial_profiles(&d);
    let rec = d.recommend(&p, "", false, 32 * GIB).0;
    assert_eq!(rec, "balanced");
    assert_eq!(
        d.trial_candidate(&p, "", &rec, 32 * GIB),
        Some(("efficient", "upgrade"))
    );
}

#[test]
fn repeated_usage_beats_a_shorter_sample_but_never_overrides_current_limits() {
    let mut d = machine();
    let mut p = profiles();
    for profile in &mut p {
        observed(profile, 0.3, 1250, 480);
        profile["evidence"] = "sample".into();
    }
    p[1]["evidence"] = "usage".into();
    grade(&d, &mut p);
    assert_eq!(d.recommend(&p, "balanced", false, 0).0, "balanced");
    p[1]["usage_warning"] = "recognition".into();
    grade(&d, &mut p);
    assert_eq!(p[1]["suitability"], "possible_lag");
    assert_ne!(d.recommend(&p, "balanced", false, 0).0, "balanced");
    p[1]["usage_warning"] = Value::Null;
    p[1]["needs_review"] = true.into();
    grade(&d, &mut p);
    assert_ne!(d.recommend(&p, "balanced", false, 0).0, "balanced");
    d.hot = true;
    assert_eq!(d.recommend(&p, "balanced", false, 0).0, "");
}

#[test]
fn single_input_checks_cannot_unlock_relaxed_memory_thresholds_for_heavier_workloads() {
    let device = Device::from_cpu_probe(
        br#"{"cpu":"Intel","cores":8,"total":17179869184,"available":13958643712,"load":0.2}"#,
    );
    let mut p = profiles();
    observed(&mut p[3], 0.3, 1100, 500);
    p[3]["sample_scope"] = "single_input".into();
    p[3]["evidence"] = "estimated".into();
    grade(&device, &mut p);
    assert_ne!(p[3]["suitability"], "measured_good");
    assert_ne!(
        device.recommend(&p, "accurate", false, 12 * GIB).0,
        "accurate"
    );
    p[3]["evidence"] = "usage".into();
    grade(&device, &mut p);
    assert_eq!(
        device.recommend(&p, "accurate", false, 12 * GIB).0,
        "accurate"
    );
    p[3]["evidence"] = "estimated".into();
    observed(&mut p[3], 0.9, 1100, 500);
    grade(&device, &mut p);
    assert_eq!(p[3]["suitability"], "possible_lag");
}

#[test]
fn a_single_input_pass_does_not_override_recent_lag_on_two_inputs() {
    let d = Device {
        cores: 6,
        available: 9 * GIB,
        cpu_only: true,
        ..machine()
    };
    let mut p = trial_profiles(&d);
    for item in &mut p[..2] {
        observed(item, 0.3, 1100, 500);
        item["sample_scope"] = "single_input".into();
    }
    p[0]["evidence"] = "usage".into();
    p[0]["usage_warning"] = "recognition".into();
    p[1]["evidence"] = "estimated".into();
    grade(&d, &mut p);
    assert_eq!(p[1]["suitability"], "possible_lag");
    assert_ne!(d.recommend(&p, "balanced", false, 20 * GIB).0, "balanced");
    p[1]["evidence"] = "usage".into();
    grade(&d, &mut p);
    assert_eq!(d.recommend(&p, "balanced", false, 20 * GIB).0, "balanced");
}

#[test]
fn delayed_recognition_is_not_a_reason_to_downgrade_the_translator() {
    let d = machine();
    let mut p = trial_profiles(&d);
    observed(&mut p[3], 0.3, 3900, 320);
    p[3]["source_ms"] = 3800.into();
    p[3]["request_ms"] = 3800.into();
    grade(&d, &mut p);
    assert!(recommendation::tight_recognition(&p[3]));
    assert_ne!(d.recommend(&p, "accurate", false, 20 * GIB).0, "efficient");
    p[3]["source_ms"] = 800.into();
    grade(&d, &mut p);
    assert!(recommendation::delayed_input(&p[3]));
    assert_eq!(d.trial_candidate(&p, "accurate", "", 20 * GIB), None);
    assert_ne!(d.recommend(&p, "accurate", false, 20 * GIB).0, "efficient");
    p[3]["request_ms"] = 1000.into();
    assert!(!recommendation::delayed_input(&p[3]));
    observed(&mut p[3], 0.3, 1100, 1900);
    p[3]["final_request_ms"] = 1800.into();
    p[3]["final_asr_ms"] = 1800.into();
    grade(&d, &mut p);
    assert!(recommendation::tight_recognition(&p[3]));
    assert_ne!(d.recommend(&p, "accurate", false, 20 * GIB).0, "efficient");
    assert!(matches!(
        d.trial_candidate(&p, "accurate", "", 20 * GIB),
        Some((_, "recognition"))
    ));
    p[3]["final_asr_ms"] = 100.into();
    p[3]["first_ms"] = 7100.into();
    grade(&d, &mut p);
    assert!(!recommendation::tight_recognition(&p[3]));
    assert_eq!(d.recommend(&p, "accurate", false, 20 * GIB).0, "efficient");
}

#[test]
fn recovery_uses_the_selected_translation_model_and_retains_the_installation() {
    let d = workstation(64);
    let mut p = full_catalog(&d);
    for profile in &mut p {
        profile["installed"] = true.into();
    }
    let id = p.iter().position(|p| p["id"] == "maximum").unwrap();
    observed(&mut p[id], 0.4, 1250, 420);
    p[id]["usage_warning"] = "translation".into();
    grade(&d, &mut p);
    let base = "efficient";
    let current = crate::chooser::effective_profile(&p, base, (base, "hy7q8"));
    assert_eq!(current, "maximum");
    assert_eq!(d.recommend(&p, current, false, 0).0, "advanced");
    assert_eq!(
        crate::chooser::effective_profile(&p, base, ("light", "hy7q8")),
        base
    );
    p[id]["needs_review"] = true.into();
    assert_eq!(
        crate::chooser::effective_profile(&p, base, (base, "hy7q8")),
        base
    );
}

#[test]
fn a_fast_but_inaccurate_sample_does_not_become_a_speed_diagnosis() {
    let d = workstation(32);
    let mut p = full_catalog(&d);
    let id = p.iter().position(|p| p["id"] == "accurate").unwrap();
    observed(&mut p[id], 0.1, 900, 200);
    p[id]["content_warning"] = true.into();
    grade(&d, &mut p);
    assert_eq!(p[id]["suitability"], "content_warning");
    assert!(!Device::limited_sample(&p[id]));
    assert_ne!(d.recommend(&p, "", false, 20 * GIB).0, "accurate");
    assert_ne!(d.recommend(&p, "accurate", false, 20 * GIB).0, "accurate");
    p[id]["content_warning"] = false.into();
    grade(&d, &mut p);
    assert_eq!(d.recommend(&p, "", false, 20 * GIB).0, "accurate");
}

#[test]
fn system_recommendation_ignores_temporary_load_and_probe_variation() {
    let mut scenarios = 0;
    for (cpu_only, total, cores, expected) in [
        (false, 8, 8, "light"),
        (false, 12, 8, "balanced"),
        (false, 16, 8, "accurate"),
        (false, 24, 14, "accurate"),
        (false, 32, 12, "advanced"),
        (false, 48, 16, "maximum"),
        (true, 8, 4, ""),
        (true, 12, 4, "light"),
        (true, 16, 8, "balanced"),
        (true, 64, 16, "balanced"),
    ] {
        let mut d = Device {
            cpu_only,
            cores,
            ..workstation(total)
        };
        let mut list = trial_profiles(&d);
        let mut fixed = None;
        for available in [0, 1, 3, 4, 5, 6, 7, 8, 12, 32] {
            for load in [-1., 0., 0.49, 0.66, 0.85, 1.] {
                for pressure in [1, 2, 4] {
                    for (hot, bandwidth, cpu_ns) in [
                        (false, 0., 0),
                        (false, 10., 6_000_000),
                        (false, 185., 1_000_000),
                        (true, 190., 2_000_000),
                    ] {
                        d.available = available.min(total) * GIB;
                        d.load = load;
                        d.pressure = pressure;
                        d.hot = hot;
                        d.bandwidth = bandwidth;
                        d.cpu_ns = cpu_ns;
                        grade(&d, &mut list);
                        let (id, reason) = d.system_recommendation(&list, "");
                        assert_eq!(id, expected, "{d:?}");
                        let tiers = Device::comparison_tiers(d.comparison_defaults(&list), &id, "");
                        if total == 8 && cpu_only {
                            assert_eq!(tiers, ["wsmall_hy18q4", "wsmall_hy18q8", "turbo_hy18q4"]);
                        }
                        assert_eq!(d.speaker_default(), total >= 12);
                        let actions: Vec<_> = list
                            .iter()
                            .map(|p| p["test_first"].as_bool().unwrap())
                            .collect();
                        if total == 8 && cpu_only {
                            assert!(
                                list.iter().find(|p| p["id"] == "wsmall_hy18q4").unwrap()["test_first"]
                                    == true
                            );
                        }
                        let plan = (reason, tiers, actions);
                        assert_eq!(fixed.get_or_insert_with(|| plan.clone()), &plan);
                        scenarios += 1;
                    }
                }
            }
        }
    }
    println!("{scenarios} stable system recommendations across load, RAM, pressure and probes");
}

#[test]
fn verified_evidence_can_change_the_system_pick_but_a_load_warning_cannot() {
    let mut d = machine();
    let mut list = trial_profiles(&d);
    observed(&mut list[1], 0.3, 1350, 420);
    list[1]["evidence"] = "usage".into();
    for (available, load, pressure) in [(15, 0.1, 1), (2, 0.99, 4), (0, -1., 0)] {
        d.available = available * GIB;
        d.load = load;
        d.pressure = pressure;
        grade(&d, &mut list);
        assert_eq!(d.system_recommendation(&list, "balanced").0, "balanced");
        assert_eq!(
            d.recommend(&list, "balanced", false, 0).0,
            if available == 15 { "balanced" } else { "" }
        );
        for field in [
            "usage_warning",
            "needs_review",
            "content_warning",
            "failed",
            "slow",
        ] {
            let saved = list[1][field].clone();
            list[1][field] = if field == "usage_warning" {
                "recognition".into()
            } else {
                true.into()
            };
            assert_ne!(
                d.system_recommendation(&list, "balanced").0,
                "balanced",
                "{field}"
            );
            list[1][field] = saved;
        }
    }
    assert_eq!(Device::default().system_recommendation(&list, "").0, "");
    d.gpu.clear();
    assert_eq!(d.system_recommendation(&list, "").0, "");
}

#[test]
fn compact_header_keeps_the_processor_model_and_original_diagnostics() {
    let d = Device {
        cpu: "Intel(R) Core(TM) i5-10210U CPU @ 1.60GHz".into(),
        cpu_only: true,
        ..workstation(8)
    };
    assert_eq!(
        d.overview().lines().next(),
        Some("Intel Core i5-10210U · 메모리 8 GiB")
    );
    assert!(d.summary().starts_with(&d.cpu));
}

#[test]
fn free_memory_display_never_rounds_up_across_a_preset_threshold() {
    let mut d = workstation(24);
    for (free, expected) in [
        (1, "<0.1 GiB"),
        (7 * GIB - 1, "6.9 GiB"),
        (7 * GIB, "7.0 GiB"),
    ] {
        d.available = free;
        assert!(d.overview().ends_with(&format!("메모리 여유 {expected}")));
        assert!(
            d.summary()
                .contains(&format!("GPU 공유 여유 추정 {expected}"))
        );
    }
}

#[test]
fn missing_live_counters_preserve_the_machine_and_prevent_trials() {
    let mut d = Device {
        cpu_only: true,
        cpu: "Intel".into(),
        ..workstation(16)
    };
    let key = d.hardware_key();
    for (available, load) in [(0, -1.), (19, 0.1), (13, -1.)] {
        d.available = available * GIB;
        d.load = load;
        let profiles = trial_profiles(&d);
        assert!(d.overview().starts_with("Intel · 메모리 16 GiB"));
        assert!(d.summary().contains("Intel · CPU"));
        assert!(!d.summary().contains("19.0 GiB"));
        assert_eq!(key, d.hardware_key());
        assert!(d.current_warning().is_some());
        assert_eq!(d.system_recommendation(&profiles, "").0, "balanced");
        assert!(
            d.trial_candidate(&profiles, "", "balanced", 64 * GIB)
                .is_none()
        );
    }
}

#[test]
fn cpu_comparisons_allow_room_for_the_system_before_a_first_test() {
    let small = "wsmall_hy18q4";
    let compact = [small, "wsmall_hy18q8", "turbo_hy18q4"];
    let mut d = Device {
        cpu_only: true,
        cores: 4,
        ..workstation(12)
    };
    for (total, expected, defaults) in [
        (8 * GIB - GIB / 4, "", &compact[..]),
        (8 * GIB, "", &compact),
        (9 * GIB - 1, "", &compact),
        (9 * GIB, "light", &[small, "turbo_hy18q4", "light"]),
        (10 * GIB, "light", &[small, "turbo_hy18q4", "light"]),
        (11 * GIB, "light", &[small, "light", "balanced"]),
        (12 * GIB, "light", &[small, "light", "balanced"]),
        (13 * GIB, "light", &[small, "light", "balanced"]),
        (14 * GIB, "light", &[small, "light", "balanced"]),
        (
            15 * GIB,
            "light",
            &[small, "light", "balanced", "efficient"],
        ),
        (
            16 * GIB,
            "light",
            &[small, "light", "balanced", "efficient"],
        ),
        (
            17 * GIB,
            "light",
            &[small, "light", "balanced", "efficient"],
        ),
    ] {
        d.total = total;
        for (free, load) in [(4 * GIB, 0.1), (4 * GIB, 0.9), (0, 0.2), (0, -1.)] {
            d.available = free;
            d.load = load;
            let profiles = trial_profiles(&d);
            let (choice, _) = d.system_recommendation(&profiles, "");
            assert_eq!(choice, expected);
            let visible = Device::comparison_tiers(d.comparison_defaults(&profiles), &choice, "");
            assert_eq!(visible, defaults, "{d:?}");
            for id in &visible {
                let p = profiles.iter().find(|p| p["id"] == *id).unwrap();
                assert_ne!(p["test_blocked"], true);
                assert!(p["memory_bytes"].as_u64().unwrap() <= d.total);
                if !catalog::PRESETS.contains(id) {
                    assert_eq!(p["test_first"], true);
                }
            }
            assert_eq!(d.current_warning().is_none(), free > 0 && load < 0.65);
        }
    }
}

#[test]
fn cpu_comparison_distinguishes_a_ready_setup_from_an_optional_test() {
    let small = "wsmall_hy18q4";
    for (ram, cores, expected) in [
        (8, 4, ""),
        (12, 4, "light"),
        (16, 4, "light"),
        (16, 6, "balanced"),
    ] {
        let mut d = Device {
            cpu_only: true,
            cores,
            gpu: "NVIDIA GeForce MX250".into(),
            ..workstation(ram)
        };
        let mut fixed = None;
        for (available, load) in [
            (4, 0.1),
            (7, 0.1),
            (9, 0.1),
            (4, 0.65),
            (4, -1.),
            (0, 0.1),
            (3, 0.1),
        ] {
            d.available = available * GIB;
            d.load = load;
            let p = trial_profiles(&d);
            let rec = d.system_recommendation(&p, "").0;
            assert_eq!(rec, expected);
            let defaults = d.comparison_defaults(&p);
            let start = d.memory_saver(&p, &defaults);
            if cores == 4 {
                assert_eq!(start, small);
            }
            let tiers = Device::comparison_tiers(defaults, &rec, "");
            assert_eq!(fixed.get_or_insert((start, tiers.clone())), &(start, tiers));
            let choice = d.comparison(&p, "", &rec, 64 * GIB);
            if available == 4 && load == 0.1 {
                assert_eq!((choice.trial, choice.trial_reason), (small, "memory"));
                assert!(d.comparison(&p, "", &rec, GIB).trial.is_empty());
            } else {
                assert_eq!(choice.trial, "", "{d:?}");
            }
            let ready = if available == 7 && expected == "balanced" {
                "light"
            } else {
                ""
            };
            assert_eq!(choice.alternative, ready, "{d:?}");
        }
        d.available = 4 * GIB;
        let mut p = trial_profiles(&d);
        let pair = p.iter_mut().find(|p| p["id"] == small).unwrap();
        observed(pair, 0.45, 1700, 760);
        pair["evidence"] = "sample".into();
        grade(&d, &mut p);
        let rec = d.system_recommendation(&p, "").0;
        let choice = d.comparison(&p, "", &rec, 0);
        assert!(choice.trial.is_empty());
        assert_eq!(choice.alternative, if ram == 8 { "" } else { small });
        assert_eq!(rec, if ram == 8 { small } else { expected });
    }
}

#[test]
fn compact_first_test_excludes_known_risks_even_after_deselection() {
    let d = Device {
        cpu_only: true,
        cores: 4,
        total: 8 * GIB,
        available: 5 * GIB,
        ..machine()
    };
    let small = "wsmall_hy18q4";
    let initial = trial_profiles(&d);
    for (id, issue) in [
        (small, json!({"slow":true})),
        (small, json!({"failed":true})),
        (small, json!({"needs_review":true})),
        (small, json!({"asr_ratio":0.8})),
        (small, json!({"first_ms":3600})),
        (small, json!({"content_warning":true})),
        (small, json!({"usage_warning":"translation"})),
        ("wsmall_hy18q8", json!({"usage_warning":"recognition"})),
        (
            "wsmall_hy18q8",
            json!({"content_warning":true,"content_issue":"recognition"}),
        ),
    ] {
        let mut p = initial.clone();
        let item = p.iter_mut().find(|p| p["id"] == id).unwrap();
        item.as_object_mut()
            .unwrap()
            .extend(issue.as_object().unwrap().clone());
        grade(&d, &mut p);
        assert_eq!(
            d.memory_saver(&p, &d.comparison_defaults(&p)),
            "",
            "{issue}"
        );
        assert_eq!(d.system_recommendation(&p, "").0, "");
        assert_eq!(d.comparison(&p, "", "", 64 * GIB).trial, "", "{issue}");
    }
}

#[test]
fn a_fact_miss_can_offer_one_targeted_check_without_promoting_it() {
    let mut d = Device {
        cpu_only: true,
        cores: 4,
        total: 8 * GIB,
        available: 5 * GIB,
        ..machine()
    };
    let small = "wsmall_hy18q4";
    for (issue, id, reason) in [
        ("recognition", "turbo_hy18q4", "check_recognition"),
        ("translation", "wsmall_hy18q8", "check_translation"),
        ("both", "", ""),
        ("", "", ""),
    ] {
        let mut p = trial_profiles(&d);
        let i = p.iter().position(|p| p["id"] == small).unwrap();
        observed(&mut p[i], 0.4, 1500, 580);
        p[i]["content_warning"] = true.into();
        p[i]["content_issue"] = issue.into();
        p[i]["evidence"] = "unknown".into();
        p[i]["expired"] = true.into();
        grade(&d, &mut p);
        assert_eq!(p[i]["suitability"], "content_warning");
        let message = p[i]["suitability_reason"].as_str().unwrap();
        assert_eq!(
            message.contains("음성 인식"),
            matches!(issue, "recognition" | "both")
        );
        assert_eq!(
            message.contains("번역문"),
            matches!(issue, "translation" | "both")
        );
        for active in ["", small] {
            assert_eq!(d.comparison(&p, active, "", 32 * GIB).trial, "");
        }
        p[i]["expired"] = false.into();
        for (available, ready) in [
            (5 * GIB, ""),
            (7 * GIB - 1, ""),
            (7 * GIB, "light"),
            (7 * GIB + 1, "light"),
        ] {
            d.available = available;
            grade(&d, &mut p);
            for active in ["", small] {
                let rec = d.system_recommendation(&p, active).0;
                assert_eq!(rec, "");
                assert_eq!(d.recommend(&p, active, false, 32 * GIB).0, ready);
                let c = d.comparison(&p, active, &rec, 32 * GIB);
                assert_eq!((c.trial, c.trial_reason), (id, reason));
                assert!(c.alternative.is_empty());
                assert_eq!(d.comparison(&p, active, &rec, 0).trial, "");
                assert_eq!(
                    Device::comparison_tiers(d.comparison_defaults(&p), &rec, active),
                    [small, "wsmall_hy18q8", "turbo_hy18q4"]
                );
            }
        }
        for (cpu, cores, load, free_gib) in [
            ("", 4, 0.2, 5),
            ("", 4, 0.2, 7),
            ("test", 3, 0.2, 7),
            ("test", 4, -1., 7),
            ("test", 4, 0.65, 7),
        ] {
            let constrained = Device {
                cpu: cpu.into(),
                cores,
                load,
                available: free_gib * GIB,
                ..d.clone()
            };
            grade(&constrained, &mut p);
            assert_eq!(constrained.comparison(&p, "", "", 32 * GIB).trial, "");
        }
        grade(&d, &mut p);
        if let Some(floor) = d.memory_floor(id, false) {
            d.available = floor;
            assert_eq!(d.comparison(&p, "", "", 32 * GIB).trial, id);
            d.available -= 1;
            assert_eq!(d.comparison(&p, "", "", 32 * GIB).trial, "");
        }
        d.available = 5 * GIB;
        p[i]["usage_warning"] = "recognition".into();
        assert_eq!(d.comparison(&p, "", "", 32 * GIB).trial, "");
        p[i]["usage_warning"] = Value::Null;
        p[i]["first_ms"] = 3700.into();
        assert_eq!(d.comparison(&p, "", "", 32 * GIB).trial, "");
        p[i]["first_ms"] = 1500.into();
        if let Some(candidate) = p.iter_mut().find(|p| p["id"] == id) {
            candidate["failed"] = true.into();
            assert_eq!(d.comparison(&p, "", "", 32 * GIB).trial, "");
        }
    }
}

#[test]
fn mixed_content_and_timing_warnings_do_not_prompt_another_download() {
    let d = Device {
        cpu_only: true,
        ..workstation(32)
    };
    for (active, ratio, issue) in [
        ("balanced", 0.89, "translation"),
        ("accurate", 0.32, "recognition"),
        ("light", 0.83, "both"),
    ] {
        let mut profiles = trial_profiles(&d);
        let i = profiles.iter().position(|p| p["id"] == active).unwrap();
        observed(&mut profiles[i], ratio, 1700, 1700);
        grade(&d, &mut profiles);
        let compare = |profiles: &[Value]| {
            let (recommended, _) = d.system_recommendation(profiles, active);
            d.comparison(profiles, active, &recommended, 32 * GIB).trial
        };
        assert!(!compare(&profiles).is_empty(), "{active}");
        profiles[i]["content_warning"] = true.into();
        profiles[i]["content_issue"] = issue.into();
        grade(&d, &mut profiles);
        assert_eq!(compare(&profiles), "", "{active}");
    }
}

#[test]
fn a_recognition_stall_on_another_clip_blocks_a_translation_only_trial() {
    let d = Device {
        cpu_only: true,
        cores: 4,
        total: 8 * GIB,
        available: 5 * GIB,
        ..machine()
    };
    let active = "wsmall_hy18q8";
    let mut p = trial_profiles(&d);
    let i = p.iter().position(|p| p["id"] == active).unwrap();
    observed(&mut p[i], 0.4, 1500, 1970);
    p[i]["final_asr_ms"] = 100.into();
    grade(&d, &mut p);
    assert_eq!(
        d.comparison(&p, active, "", 32 * GIB).trial,
        "wsmall_hy18q4"
    );
    p[i]["peak_final_asr_ms"] = 1700.into();
    grade(&d, &mut p);
    assert_eq!(d.comparison(&p, active, "", 32 * GIB).trial, "");
}

#[test]
fn reinstalled_warning_never_unblocks_an_untested_pair() {
    let device = Device {
        cpu_only: true,
        cores: 4,
        total: 8 * GIB,
        available: 7 * GIB,
        ..machine()
    };
    for id in ["wsmall_hy18q8", "light"] {
        let mut p = json!({"id":id,"installed":true,"available":true,"content_warning":true,"expired":true});
        observed(&mut p, 0.4, 1100, 550);
        device.assess_profile(&mut p);
        assert_eq!(p["test_first"], true, "{id}");
        assert_eq!(p["test_deferred"], false, "{id}");
        assert_ne!(device.system_recommendation(&[p], "").0, id);
    }
}

#[test]
fn a_recommended_mac_defers_new_checks_without_discarding_an_installed_sample() {
    let id = "accurate";
    let ram = 7 * GIB;
    for (free, load, hot, pressure, automatic, manual) in [
        (ram, 0.2, false, 1, true, true),
        (ram - 1, 0.2, false, 1, false, false),
        (0, 0.2, false, 1, false, false),
        (ram, 0.83, false, 1, false, false),
        (ram, 0.2, true, 1, false, false),
        (ram, 0.2, false, 2, false, false),
        (ram, -1., false, 1, false, true),
        (ram, -1., true, 1, false, false),
    ] {
        let d = Device {
            total: 16 * GIB,
            available: free,
            load,
            hot,
            pressure,
            ..machine()
        };
        let mut profile = json!({"id":id, "installed":false, "available":true});
        d.assess_profile(&mut profile);
        assert_eq!(profile["test_first"], false);
        assert_eq!(profile["test_deferred"], !manual);
        assert_eq!(profile["manual_test"], manual && !automatic);
        assert_eq!(d.can_test_now(id, false, false), automatic);
        assert_eq!(d.can_test_now(id, false, true), manual);
        assert_eq!(Device::untested_deferred(&profile), !manual);
        observed(&mut profile, 0.31, 1160, 548);
        profile["installed"] = true.into();
        d.assess_profile(&mut profile);
        assert!(!Device::untested_deferred(&profile));
        assert_eq!(profile["memory_bytes"], 6 * GIB);
        assert_eq!(profile["test_deferred"], !d.can_test_now(id, true, true));
        assert_eq!(profile["first_ms"], 1160);
    }
}

#[test]
fn mac_busy_thresholds_defer_measurement_but_slow_probes_allow_a_manual_trial() {
    for (id, ram, limit, throughput) in [
        ("accurate", 24, 0.65, 30.),
        ("advanced", 32, 0.50, 85.),
        ("maximum", 48, 0.50, 150.),
    ] {
        let mut device = workstation(ram);
        let mut p = json!({"id":id, "available":true, "installed":false});
        let mut check = |d: &Device, automatic: bool, manual: bool| {
            d.assess_profile(&mut p);
            assert_eq!(d.system_recommendation(std::slice::from_ref(&p), "").0, id);
            assert_eq!(p["manual_test"], manual && !automatic);
            assert_eq!(p["test_deferred"], !manual);
            assert_eq!(d.can_test_now(id, false, false), automatic);
            assert_eq!(d.can_test_now(id, false, true), manual);
            assert_eq!(p["load_warning"].is_string(), !manual);
        };
        device.bandwidth = throughput;
        device.load = limit - 0.01;
        check(&device, true, true);
        device.bandwidth = throughput - 0.1;
        check(&device, false, true);
        device.load = limit;
        check(&device, false, false);
        observed(&mut p, 0.3, 1000, 500);
        device.assess_profile(&mut p);
        assert!(!Device::untested_deferred(&p));
        assert_eq!(p["test_deferred"], true);
        device.load = 0.1;
        assert!(device.can_test_now(id, true, false));
    }
}

#[test]
fn transfer_can_finish_after_test_headroom_disappears() {
    let mut d = Device {
        cpu_only: true,
        cores: 4,
        total: 8 * GIB,
        ..machine()
    };
    let id = "wsmall_hy18q4";
    let (floor, _) = d.test_memory(id, false);
    let n = floor.unwrap();
    for (free, load, ready) in [
        (n, 0.12, true),
        (n - 1, 0.12, false),
        (n, 0.65, false),
        (0, 0.05, false),
        (n, -1., false),
        (n, 0.12, true),
    ] {
        d.available = free;
        d.load = load;
        let mut candidate = json!({"id":id, "installed":true});
        d.assess_profile(&mut candidate);
        assert_eq!(candidate["test_first"], true);
        assert_eq!(candidate["test_blocked"], false);
        let manual = free >= n && load < 0.;
        assert_eq!(candidate["manual_test"], manual);
        assert_eq!(candidate["test_deferred"], !ready && !manual);
        assert_eq!(d.can_test_now(id, false, false), ready);
        assert_eq!(d.can_test_now(id, false, true), ready || manual);
    }
    d.cores = 0;
    assert!(d.can_test_now(id, false, true));
    assert!(!d.can_test_now(id, false, false));
    d.available = 0;
    assert!(!d.can_test_now(id, false, true));
}

#[test]
fn retained_warnings_do_not_waive_a_removed_pairs_first_test() {
    let d = Device {
        cpu_only: true,
        total: 8 * GIB,
        available: 4 * GIB,
        ..machine()
    };
    for (id, blocked) in [("balanced", true), ("wsmall_hy18q4", false)] {
        for slow in [true, false] {
            let mut p = json!({
                "id":id,"installed":false,"evidence":"sample","slow":slow,"content_warning":!slow,
                "first_ms":1900,"final_ms":450,"asr_ratio":0.4
            });
            d.assess_profile(&mut p);
            assert_eq!(p["test_first"], true);
            assert_eq!(p["test_blocked"], blocked);
            assert_eq!(p["slow"], slow);
            assert_eq!(p["content_warning"], !slow);
            if id == "balanced" {
                assert_eq!(p["memory_bytes"], 9 * GIB);
            }
        }
    }
}

#[test]
fn unavailable_tests_are_distinct_from_transient_pressure_and_existing_choices() {
    let mut d = Device {
        cpu_only: true,
        total: 8 * GIB,
        available: 4 * GIB,
        ..machine()
    };
    let mut p = trial_profiles(&d);
    let pair = "wsmall_hy18q4";
    for id in ["balanced", pair] {
        let profile = p.iter_mut().find(|p| p["id"] == id).unwrap();
        let floor = profile["memory_bytes"].as_u64().unwrap();
        for (total, blocked) in [
            (floor - 1, true),
            (floor, false),
            (floor + 1, false),
            (0, false),
        ] {
            d.total = total;
            d.assess_profile(profile);
            assert_eq!(profile["test_blocked"], blocked, "{id} {total}");
        }
    }
    d.total = 8 * GIB;
    grade(&d, &mut p);
    let pinned = Device::comparison_tiers(d.comparison_defaults(&p), "", "balanced");
    assert_eq!(pinned, [pair, "wsmall_hy18q8", "turbo_hy18q4", "balanced"]);
    p.iter_mut().find(|p| p["id"] == pair).unwrap()["failed"] = true.into();
    let defaults = d.comparison_defaults(&p);
    assert!(!defaults.contains(&pair));
    assert_eq!(defaults.len(), 3);
    assert!(!defaults.contains(&"balanced"));
}
