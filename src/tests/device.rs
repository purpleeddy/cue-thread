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
        .map(|(i, id)| json!({"id":id,"available":true,"required_bytes":i+2}))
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
    d.load = 0.95;
    assert_eq!(d.suitability("accurate", &fast).0, "measured_good");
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
