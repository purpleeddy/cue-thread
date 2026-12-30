//! Immutable, platform-specific catalog shared by setup and the store worker.
mod adapter;
pub(crate) mod approved;
mod eligibility;

use adapter::Adapter;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::LazyLock};

const BASE: &str = include_str!("../support/catalog.json");
#[cfg(any(not(target_os = "macos"), test))]
const PORTABLE: &str = include_str!("../support/portable_catalog.json");

static CURRENT: LazyLock<Result<Value, String>> = LazyLock::new(|| {
    #[cfg(target_os = "macos")]
    let overlay = None;
    #[cfg(not(target_os = "macos"))]
    let overlay = Some(PORTABLE);
    resolve(BASE, overlay)
        .map(approved::load)
        .ok_or_else(|| "모델 목록을 읽지 못했습니다.".into())
});

fn resolve(base: &str, overlay: Option<&str>) -> Option<Value> {
    resolve_for(base, overlay, &eligibility::target(), eligibility::REVIEWED)
}

fn resolve_for(
    base: &str,
    overlay: Option<&str>,
    target: &str,
    reviewed: &[(&str, &str)],
) -> Option<Value> {
    let mut data: Value = serde_json::from_str(base).ok()?;
    eligibility::apply(&mut data, target, reviewed)?;
    if let Some(source) = overlay {
        let mut portable: Value = serde_json::from_str(source).ok()?;
        let replacements = portable["recognizers"].as_object()?;
        let excluded = portable["exclude_recognizers"].as_array()?.clone();
        data["profiles"]
            .as_array_mut()?
            .retain(|p| !excluded.contains(&p["qwen"]));
        for profile in data["profiles"].as_array_mut()? {
            let Some(replacement) = replacements.get(profile["qwen"].as_str()?) else {
                continue;
            };
            profile["qwen"] = replacement["qwen"].clone();
            profile["asr"] = replacement["asr"].clone();
            if !PRESETS.contains(&profile["id"].as_str()?) {
                let id = profile["qwen"].as_str()?;
                let variant = portable["components"][id]["info"]["variant"].as_str()?;
                let mt = profile["translation"].as_str()?.strip_prefix("Hy-MT3 ")?;
                profile["name"] = format!("Qwen {variant} · {mt}").into();
            }
        }
        let parts = data["components"].as_object_mut()?;
        for key in excluded {
            parts.remove(key.as_str()?);
        }
        for key in replacements.keys() {
            parts.remove(key)?;
        }
        parts.append(portable["components"].as_object_mut()?);
        // Windows and Linux use fixed English, even for shared Whisper files.
        for (id, part) in parts {
            if Adapter::read(part)?.recognizer().is_some() {
                let info = part["info"].as_object_mut()?;
                info.remove("benchmark");
                if let Some(score) = portable["asr_benchmarks"].get(id) {
                    info.insert("benchmark".into(), score.clone());
                }
            }
        }
    }
    validate(&data, overlay.is_some())?;
    for component in data["components"].as_object_mut()?.values_mut() {
        bind_benchmark(component, overlay.is_some());
    }
    Some(data)
}

// One upstream revision can contain several quantizations. Match every file,
// including the tokenizer, without reading any installed weights.
fn artifact_digest(component: &Value) -> Option<String> {
    let mut files = Vec::new();
    for file in component["files"].as_array()? {
        files.push((
            file["path"].as_str()?,
            file["size"].as_u64()?,
            file["sha256"].as_str()?,
        ));
    }
    files.sort_unstable();
    let identity = (&component["adapter"], &component["checkpoint"], files);
    let bytes = serde_json::to_vec(&identity).ok()?;
    Some(format!("{:x}", Sha256::digest(bytes)))
}

// The runtime identifies the published measurement, independent of the local installation.
fn valid_benchmark(score: &Value, adapter: Adapter, fixed_english: bool) -> bool {
    let (metric, reference, totals): (_, _, &[u64]) = match adapter {
        Adapter::HyMt3 => ("mt", "meeting-en-ko-v1", &[74, 56]),
        Adapter::WeSpeaker => return false,
        Adapter::Whisper | Adapter::QwenMlx | Adapter::QwenCpu => {
            if fixed_english {
                ("asr", "speech-en-fixed-v1", &[120])
            } else {
                ("asr", "speech-en-ko-v1", &[120, 60])
            }
        }
    };
    score["metric"] == metric
        && score["reference"] == reference
        && score["totals"] == serde_json::json!(totals)
        && score["environment"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        && score["runtime_sha256"].as_str().is_some_and(|hash| {
            hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
        && score["values"].as_array().is_some_and(|values| {
            values.len() == totals.len()
                && values.iter().zip(totals).all(|(value, total)| {
                    if metric == "mt" {
                        value.as_u64().is_some_and(|n| n <= *total)
                    } else {
                        value.as_f64().is_some_and(|n| n >= 0.0)
                    }
                })
        })
}

fn bind_benchmark(component: &mut Value, fixed_english: bool) {
    let Some(score) = component["info"].get("benchmark") else {
        return;
    };
    let valid = Adapter::read(component)
        .is_some_and(|adapter| valid_benchmark(score, adapter, fixed_english))
        && artifact_digest(component).is_some_and(|digest| score["artifact_sha256"] == digest);
    let info = component["info"].as_object_mut().unwrap();
    if valid {
        info["benchmark"]
            .as_object_mut()
            .unwrap()
            .remove("artifact_sha256");
    } else {
        info.remove("benchmark");
    }
}

pub(crate) use cue_model_store::{recommendable, requires_activation};

fn validate(data: &Value, portable: bool) -> Option<()> {
    adapter::validate(data, portable)?;
    let mut seen = HashSet::new();
    let mut pairs = HashSet::new();
    for profile in data["profiles"].as_array()? {
        let id = profile["id"].as_str()?;
        if id == "speaker"
            || !id.as_bytes().first()?.is_ascii_lowercase()
            || id.len() > 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
            || !seen.insert(id)
        {
            return None;
        }
        for field in ["name", "description", "detail", "asr", "translation"] {
            profile[field].as_str()?;
        }
        let asr = profile["qwen"].as_str()?;
        let mt = profile["hy"].as_str()?;
        if !pairs.insert((asr, mt)) {
            return None;
        }
        if let Some(access) = profile.get("access")
            && !matches!(access.as_str()?, "experimental" | "manual" | "eligible")
        {
            return None;
        }
        if let Some(variant) = cue_model_store::updates::Variant::get(asr) {
            let part = &data["components"][asr];
            if profile.get("access").is_none()
                || !matches!(mt, "hy18q4" | "hy18q8")
                || id != format!("{asr}_{mt}")
                || part["adapter"] != "whisper"
                || part["checkpoint"] != variant.checkpoint
                || part["info"]["precision"] != variant.precision
            {
                return None;
            }
        } else if profile["access"] == "eligible" {
            return None;
        }
    }
    Some(())
}

pub(crate) fn snapshot() -> Result<&'static str, String> {
    static ID: LazyLock<Result<String, String>> = LazyLock::new(|| {
        Ok(format!(
            "{:x}",
            Sha256::digest(catalog()?.to_string().as_bytes())
        ))
    });
    ID.as_deref().map_err(Clone::clone)
}

pub(crate) fn preview_version(data: &Value, key: &str) -> Option<&'static str> {
    let part = &data["components"][key];
    match Adapter::read(part)? {
        Adapter::Whisper if part["checkpoint"] == "small" => Some("windowed-preview-v5"),
        Adapter::Whisper => Some("windowed-preview-v4"),
        Adapter::QwenCpu => Some("windowed-preview-v2"),
        _ => None,
    }
}

pub(crate) fn catalog() -> Result<&'static Value, String> {
    CURRENT.as_ref().map_err(Clone::clone)
}

#[cfg(test)]
pub(crate) fn test_catalog(cpu_only: bool) -> Value {
    // Fixtures add their own platform reviews independently of the running build.
    resolve_for(
        BASE,
        cpu_only.then_some(PORTABLE),
        &eligibility::target(),
        &[],
    )
    .unwrap()
}

pub(crate) fn ids() -> impl DoubleEndedIterator<Item = &'static str> {
    CURRENT
        .as_ref()
        .ok()
        .and_then(|data| data["profiles"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|profile| profile["id"].as_str())
}

// Curated tiers are independent of catalog order and direct-selection variants.
pub(crate) const PRESETS: [&str; 6] = [
    "light",
    "balanced",
    "efficient",
    "accurate",
    "advanced",
    "maximum",
];

// Send descriptive fields once per component. The UI never receives download
// URLs or a second copy of every file pin for every possible pairing.
pub(crate) fn component_info() -> Result<Value, String> {
    let parts = catalog()?["components"]
        .as_object()
        .ok_or("모델 정보 오류")?;
    Ok(parts
        .iter()
        .map(|(id, part)| {
            let mut info = part["info"].clone();
            let f = &part["files"][0];
            info["revision"] = f["url"]
                .as_str()
                .and_then(|url| url.split_once("/resolve/")?.1.split('/').next())
                .map(Value::from)
                .unwrap_or_else(|| f["sha256"].clone());
            (id.clone(), info)
        })
        .collect())
}

pub(crate) fn component_bytes(key: &str) -> Option<u64> {
    file_bytes(&catalog().ok()?["components"][key])
}

fn file_bytes(component: &Value) -> Option<u64> {
    component["files"]
        .as_array()?
        .iter()
        .try_fold(0u64, |sum, f| sum.checked_add(f["size"].as_u64()?))
}

struct Footprint {
    adapter: Adapter,
    audio: u64,
    translation: u64,
    runtime: u64,
}

// The same profile IDs resolve to different files on Apple Silicon and CPU.
// Take sizes and reserves from the same snapshot.
fn sizes(data: &Value, p: &Value) -> Option<Footprint> {
    let parts = &data["components"];
    let asr = &parts[p["qwen"].as_str()?];
    let mt = &parts[p["hy"].as_str()?];
    let adapter = Adapter::read(asr)?;
    let (audio, translation) = (file_bytes(asr)?, file_bytes(mt)?);
    let runtime = audio
        .checked_add(translation)?
        .checked_add(adapter.reserve()?)?;
    Some(Footprint {
        adapter,
        audio,
        translation,
        runtime,
    })
}

pub(crate) fn annotate(data: &Value, p: &mut Value) -> Option<()> {
    let sizes = sizes(data, p)?;
    p["recognizer_kind"] = sizes.adapter.recognizer()?.into();
    p["asr_bytes"] = sizes.audio.into();
    p["mt_bytes"] = sizes.translation.into();
    p["runtime_bytes"] = sizes.runtime.into();
    Some(())
}

pub(crate) fn runtime_bytes(data: &Value, id: &str) -> Option<u64> {
    let p = data["profiles"]
        .as_array()?
        .iter()
        .find(|p| p["id"] == id)?;
    Some(sizes(data, p)?.runtime)
}

pub(crate) fn footprint(id: &str) -> Option<u64> {
    runtime_bytes(catalog().ok()?, id)
}

pub(crate) fn is_confirmation_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn allows(action: &str, id: &str) -> bool {
    match action {
        "clear" | "clear_partials" => is_confirmation_token(id),
        "remove_components" => {
            let mut previous = "";
            id.split(',').all(|key| {
                let valid = key > previous && component_bytes(key).is_some();
                previous = key;
                valid
            })
        }
        "activate" | "benchmark" | "trial" | "download" | "resume_test" | "remove_current" => {
            is_profile(id)
        }
        "install" | "resume" | "pause" | "cancel" | "remove" | "verify" => {
            id == "speaker" || is_profile(id)
        }
        _ => false,
    }
}

pub(crate) fn is_profile(id: &str) -> bool {
    profile(id).is_some()
}

pub(crate) fn profile(id: &str) -> Option<&'static Value> {
    catalog().ok()?["profiles"]
        .as_array()?
        .iter()
        .find(|p| p["id"] == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_portable_qwen_reserves_extra_ram_above_the_pinned_file_sizes() {
        for portable in [false, true] {
            let data = test_catalog(portable);
            for p in data["profiles"].as_array().unwrap() {
                let id = p["id"].as_str().unwrap();
                let bytes = |kind: &str| {
                    data["components"][p[kind].as_str().unwrap()]["files"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|file| file["size"].as_u64().unwrap())
                        .sum::<u64>()
                };
                let extra = match p["qwen"].as_str().unwrap() {
                    "qwen06cpu" | "qwen17cpu" => 1 << 30,
                    _ => 0,
                };
                assert_eq!(
                    runtime_bytes(&data, id),
                    Some(bytes("qwen") + extra + bytes("hy")),
                    "{id}"
                );
            }
        }
    }

    #[test]
    fn experimental_variants_require_explicit_access_and_known_translation_pairs() {
        for portable in [false, true] {
            let data = test_catalog(portable);
            let profiles = data["profiles"].as_array().unwrap();
            let trials = profiles
                .iter()
                .filter(|p| !recommendable(p))
                .collect::<Vec<_>>();
            assert_eq!(trials.len(), 6);
            assert_eq!(profiles.len(), if portable { 26 } else { 36 });
            for asr in ["wsmallq8", "wmediumq5", "turboq5"] {
                for mt in ["hy18q4", "hy18q8"] {
                    let id = format!("{asr}_{mt}");
                    assert!(
                        trials
                            .iter()
                            .any(|p| p["id"] == id && p["access"] == "experimental")
                    );
                }
            }
            for field in ["access", "id", "hy"] {
                let mut invalid = data.clone();
                let p = invalid["profiles"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|p| p["qwen"] == "wsmallq8")
                    .unwrap();
                match field {
                    "access" => {
                        p.as_object_mut().unwrap().remove("access");
                    }
                    "id" => p[field] = "different".into(),
                    _ => p[field] = "hy7q8".into(),
                }
                assert!(validate(&invalid, portable).is_none());
            }
        }
    }

    #[test]
    fn a_built_in_review_applies_to_one_whisper_pair_on_one_target() {
        let id = "wsmallq8_hy18q4";
        let reviews = [("windows-x86_64", id)];
        for target in [
            "windows-x86_64",
            "windows-aarch64",
            "linux-x86_64",
            "macos-aarch64",
        ] {
            let overlay = (target != "macos-aarch64").then_some(PORTABLE);
            let mut expected = resolve_for(BASE, overlay, target, &[]).unwrap();
            if target == "windows-x86_64" {
                let pair = expected["profiles"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|p| p["id"] == id)
                    .unwrap();
                assert_eq!(pair["access"], "experimental");
                pair["access"] = "eligible".into();
                assert!(recommendable(pair));
                assert!(requires_activation(pair));
            }
            assert_eq!(
                resolve_for(BASE, overlay, target, &reviews).unwrap(),
                expected,
                "{target}"
            );
        }
    }

    #[test]
    fn shared_access_cannot_promote_a_trial() {
        let mut data: Value = serde_json::from_str(BASE).unwrap();
        let pair = data["profiles"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p["id"] == "wsmallq8_hy18q4")
            .unwrap();
        pair["access"] = "eligible".into();
        for overlay in [None, Some(PORTABLE)] {
            assert!(resolve(&data.to_string(), overlay).is_none());
        }
    }

    #[test]
    fn portable_replaces_only_recognizers_in_catalog_order() {
        let base = resolve(BASE, None).unwrap();
        let cpu = resolve(BASE, Some(PORTABLE)).unwrap();
        assert_eq!(
            ids().take(6).collect::<Vec<_>>(),
            [
                "light",
                "balanced",
                "efficient",
                "accurate",
                "advanced",
                "maximum"
            ]
        );
        let mut expected = base.clone();
        expected["profiles"]
            .as_array_mut()
            .unwrap()
            .retain(|p| !p["qwen"].as_str().unwrap().ends_with("lite"));
        for profile in expected["profiles"].as_array_mut().unwrap() {
            if !profile["qwen"].as_str().unwrap().starts_with("qwen") {
                continue;
            }
            profile["qwen"] = json!(format!("{}cpu", profile["qwen"].as_str().unwrap()));
            profile["asr"] = json!(profile["asr"].as_str().unwrap().replace("8-bit", "(CPU)"));
            profile["name"] = json!(profile["name"].as_str().unwrap().replace("8-bit", "(CPU)"));
        }
        assert_eq!(expected["profiles"], cpu["profiles"]);
        for key in ["qwen06", "qwen17"] {
            assert!(cpu["components"][key].is_null());
        }
        for key in ["hy18q4", "hy18q8", "hy7q4", "hy7q8", "speaker"] {
            assert_eq!(base["components"][key], cpu["components"][key]);
        }
    }

    #[test]
    fn refuses_unknown_adapters_partial_shards_and_incompatible_pairs() {
        for (pointer, value) in [
            ("/components/turbo/adapter", "future"),
            ("/components/turbo/checkpoint", "tiny"),
            ("/components/wsmall/checkpoint", "medium"),
            ("/components/qwen06/adapter", "qwen_cpu"),
            ("/components/qwen17/info/precision", "5-bit"),
            ("/components/turbo/info/languages/1", "ja"),
            ("/profiles/0/qwen", "hy18q4"),
            ("/profiles/0/hy", "wsmall"),
            ("/profiles/0/qwen", "qwen17"),
        ] {
            let mut data = test_catalog(false);
            *data.pointer_mut(pointer).unwrap() = json!(value);
            assert!(resolve(&data.to_string(), None).is_none(), "{pointer}");
        }
        let mut cpu: Value = serde_json::from_str(PORTABLE).unwrap();
        cpu["components"]["qwen17cpu"]["files"]
            .as_array_mut()
            .unwrap()
            .retain(|f| f["path"] != "model-00001-of-00002.safetensors");
        assert!(resolve(BASE, Some(&cpu.to_string())).is_none());
        for id in ["future", "speaker"] {
            let mut pair = json!({"qwen": id, "hy": "hy18q4"});
            assert!(annotate(catalog().unwrap(), &mut pair).is_none());
        }
    }

    // Test validation even when a component has no publishable measurement.
    fn sample_component(key: &str) -> Value {
        let mut part = serde_json::from_str::<Value>(BASE).unwrap()["components"][key].clone();
        let mut score = if Adapter::read(&part) == Some(Adapter::HyMt3) {
            json!({"metric":"mt", "reference":"meeting-en-ko-v1", "values":[67,52], "totals":[74,56]})
        } else {
            json!({"metric":"asr", "reference":"speech-en-ko-v1", "values":[4.5,6.0], "totals":[120,60]})
        };
        score["environment"] = json!("Test host");
        score["runtime_sha256"] = json!("0123456789abcdef".repeat(4));
        score["artifact_sha256"] = json!(artifact_digest(&part).unwrap());
        part["info"]["benchmark"] = score;
        part
    }

    #[test]
    fn reference_scores_require_the_measured_files() {
        for (key, path) in [
            ("wsmall", "model.bin"),
            ("qwen06", "tokenizer_config.json"),
            ("hy18q4", "Hy-MT3-1.8B-Q4_K_M.gguf"),
        ] {
            let part = sample_component(key);
            let mut reordered = part.clone();
            reordered["files"].as_array_mut().unwrap().reverse();
            bind_benchmark(&mut reordered, false);
            assert!(reordered["info"]["benchmark"]["values"].is_array());
            assert!(
                reordered["info"]["benchmark"]
                    .get("artifact_sha256")
                    .is_none()
            );

            let mut changed = part.clone();
            let files = changed["files"].as_array_mut().unwrap();
            files.iter_mut().find(|f| f["path"] == path).unwrap()["sha256"] = json!("0".repeat(64));
            bind_benchmark(&mut changed, false);
            assert!(changed["info"].get("benchmark").is_none(), "{key}");
            assert_eq!(changed["info"]["variant"], part["info"]["variant"]);
        }
    }

    #[test]
    fn only_known_complete_samples_with_a_runtime_are_exposed() {
        let original = sample_component("wsmall");
        let mut valid = original.clone();
        bind_benchmark(&mut valid, false);
        assert_eq!(
            valid["info"]["benchmark"]["runtime_sha256"],
            original["info"]["benchmark"]["runtime_sha256"]
        );

        let mut wrong_role = original.clone();
        let score = &mut wrong_role["info"]["benchmark"];
        score["metric"] = json!("mt");
        score["reference"] = json!("meeting-en-ko-v1");
        score["totals"] = json!([74, 56]);
        score["values"] = json!([72, 52]);
        bind_benchmark(&mut wrong_role, false);
        assert!(wrong_role["info"].get("benchmark").is_none());

        let mut historical = original.clone();
        historical["info"]["benchmark"]
            .as_object_mut()
            .unwrap()
            .remove("runtime_sha256");
        bind_benchmark(&mut historical, false);
        assert!(historical["info"].get("benchmark").is_none());
        for (key, value) in [
            ("runtime_sha256", json!(null)),
            ("runtime_sha256", json!("a".repeat(63))),
            ("runtime_sha256", json!("b".repeat(65))),
            ("runtime_sha256", json!("A".repeat(64))),
            ("runtime_sha256", json!("g".repeat(64))),
            ("reference", json!("speech-en-ko-v2")),
            ("reference", json!("meeting-en-ko-v1")),
            ("metric", json!("mt")),
            ("totals", json!([120, 59])),
            ("values", json!([1.5, null])),
        ] {
            let mut bad = original.clone();
            bad["info"]["benchmark"][key] = value;
            bind_benchmark(&mut bad, false);
            assert!(bad["info"].get("benchmark").is_none(), "{key}");
            assert_eq!(bad["info"]["variant"], original["info"]["variant"]);
        }
    }

    #[test]
    fn portable_speech_scores_never_inherit_automatic_results() {
        let mut overlay: Value = serde_json::from_str(PORTABLE).unwrap();
        let mut base: Value = serde_json::from_str(BASE).unwrap();
        for id in ["wsmall", "turbo"] {
            base["components"][id] = sample_component(id);
        }
        let mut score = base["components"]["wsmall"]["info"]["benchmark"].clone();
        let base = base.to_string();
        overlay["asr_benchmarks"] = json!({"wsmall":score});
        let portable = resolve(&base, Some(&overlay.to_string())).unwrap();
        for id in ["turbo", "wsmall"] {
            assert!(
                portable["components"][id]["info"]
                    .get("benchmark")
                    .is_none()
            );
        }
        score["reference"] = "speech-en-fixed-v1".into();
        score["values"] = json!([3.5]);
        score["totals"] = json!([120]);
        overlay["asr_benchmarks"] = json!({"wsmall":score, "turbo":score});
        let portable = resolve(&base, Some(&overlay.to_string())).unwrap();
        let parts = &portable["components"];
        assert_eq!(parts["wsmall"]["info"]["benchmark"]["values"], json!([3.5]));
        assert!(parts["turbo"]["info"].get("benchmark").is_none());

        overlay["asr_benchmarks"]["wsmall"]["runtime_sha256"] = json!("bad");
        let portable = resolve(&base, Some(&overlay.to_string())).unwrap();
        assert!(
            portable["components"]["wsmall"]["info"]
                .get("benchmark")
                .is_none()
        );
    }

    #[test]
    fn model_details_are_bound_to_the_installed_artifact() {
        let info = component_info().unwrap();
        let base: Value = serde_json::from_str(BASE).unwrap();
        let portable: Value = serde_json::from_str(PORTABLE).unwrap();
        for (id, model) in info.as_object().unwrap() {
            assert!(matches!(model["revision"].as_str().unwrap().len(), 40 | 64));
            assert!(model.get("files").is_none());
            let fixed = !cfg!(target_os = "macos")
                && Adapter::read(&catalog().unwrap()["components"][id])
                    .unwrap()
                    .recognizer()
                    .is_some();
            let expected = if fixed {
                portable["asr_benchmarks"].get(id)
            } else {
                base["components"][id]["info"].get("benchmark")
            };
            assert_eq!(model.get("benchmark").is_some(), expected.is_some(), "{id}");
            let Some(bench) = model.get("benchmark") else {
                continue;
            };
            let mut published = expected.unwrap().clone();
            published.as_object_mut().unwrap().remove("artifact_sha256");
            assert_eq!(bench, &published, "{id}");
            assert_eq!(
                bench["values"].as_array().unwrap().len(),
                if fixed { 1 } else { 2 }
            );
            assert_eq!(
                bench["totals"],
                if fixed {
                    json!([120])
                } else if bench["metric"] == "asr" {
                    json!([120, 60])
                } else {
                    json!([74, 56])
                }
            );
        }
        assert_eq!(
            info["speaker"]["revision"],
            catalog().unwrap()["components"]["speaker"]["files"][0]["sha256"]
        );
    }

    #[test]
    fn rejects_unregistered_reserved_and_duplicate_ids() {
        for id in ["", "speaker", "unknown", "../light", "Light", "a.b"] {
            assert!(!is_profile(id));
        }
        for id in [
            "balanced",
            "speaker",
            "../light",
            "Light",
            "a.b",
            &"a".repeat(65),
        ] {
            let mut data = resolve(BASE, None).unwrap();
            data["profiles"][0]["id"] = json!(id);
            assert!(resolve(&data.to_string(), None).is_none());
        }
    }
}
