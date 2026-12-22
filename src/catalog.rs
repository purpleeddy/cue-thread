//! Embedded profile order, display text and platform-specific file pins.
use serde_json::Value;
use std::{collections::HashSet, sync::LazyLock};

const BASE: &str = include_str!("../support/catalog.json");
#[cfg(any(not(target_os = "macos"), test))]
const PORTABLE: &str = include_str!("../support/portable_catalog.json");

static CURRENT: LazyLock<Result<Value, String>> = LazyLock::new(|| {
    #[cfg(target_os = "macos")]
    let overlay = None;
    #[cfg(not(target_os = "macos"))]
    let overlay = Some(PORTABLE);
    resolve(BASE, overlay).ok_or_else(|| "모델 목록을 읽지 못했습니다.".into())
});

fn resolve(base: &str, overlay: Option<&str>) -> Option<Value> {
    let mut data: Value = serde_json::from_str(base).ok()?;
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
        }
        let parts = data["components"].as_object_mut()?;
        for key in excluded {
            parts.remove(key.as_str()?);
        }
        for key in replacements.keys() {
            parts.remove(key)?;
        }
        parts.append(portable["components"].as_object_mut()?);
    }
    let mut seen = HashSet::new();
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
        for field in ["qwen", "hy"] {
            data["components"][profile[field].as_str()?]["files"]
                .as_array()?
                .first()?;
        }
    }
    Some(data)
}

pub(crate) fn catalog() -> Result<&'static Value, String> {
    CURRENT.as_ref().map_err(Clone::clone)
}

#[cfg(test)]
pub(crate) fn test_catalog(cpu_only: bool) -> Value {
    resolve(BASE, cpu_only.then_some(PORTABLE)).unwrap()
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

pub(crate) fn recognizer_kind(key: &str) -> &'static str {
    if catalog()
        .ok()
        .and_then(|data| data["components"][key]["files"].as_array())
        .is_some_and(|files| files.iter().any(|f| f["path"] == "model.bin"))
    {
        "whisper"
    } else {
        "qwen"
    }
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

// The CPU encoder expands to FP32, but the decoder retains BF16 projections
// and shares its embedding with the output head. Short ASR-only runs on an
// ARM64 Mac peaked within 200 MiB of the pinned sizes for both checkpoints.
// Allow 1 GiB for expansion, longer turns and temporary buffers provisionally.
// Download and disk accounting use file sizes alone.
pub(crate) fn runtime_reserve(asr: &str) -> u64 {
    match asr {
        "qwen06cpu" | "qwen17cpu" => 1 << 30,
        _ => 0,
    }
}

pub(crate) fn runtime_bytes(data: &Value, id: &str) -> Option<u64> {
    let p = data["profiles"]
        .as_array()?
        .iter()
        .find(|p| p["id"] == id)?;
    let asr = p["qwen"].as_str()?;
    let components = &data["components"];
    file_bytes(&components[asr])?
        .checked_add(runtime_reserve(asr))?
        .checked_add(file_bytes(&components[p["hy"].as_str()?])?)
}

pub(crate) fn footprint(id: &str) -> Option<u64> {
    runtime_bytes(catalog().ok()?, id)
}

pub(crate) fn is_removal_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn allows(action: &str, id: &str) -> bool {
    match action {
        "clear" | "clear_partials" => is_removal_token(id),
        "activate" | "benchmark" | "trial" | "download" | "remove_current" => is_profile(id),
        "install" | "resume" | "pause" | "cancel" | "remove" | "verify" => {
            id == "speaker" || is_profile(id)
        }
        _ => false,
    }
}

pub(crate) fn is_profile(id: &str) -> bool {
    ids().any(|key| key == id)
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
