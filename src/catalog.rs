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

pub(crate) fn component_bytes(key: &str) -> Option<u64> {
    catalog().ok()?["components"][key]["files"]
        .as_array()?
        .iter()
        .try_fold(0u64, |sum, f| sum.checked_add(f["size"].as_u64()?))
}

pub(crate) fn footprint(id: &str) -> Option<u64> {
    let p = catalog().ok()?["profiles"]
        .as_array()?
        .iter()
        .find(|p| p["id"] == id)?;
    component_bytes(p["qwen"].as_str()?)?.checked_add(component_bytes(p["hy"].as_str()?)?)
}

pub(crate) fn allows(action: &str, id: &str) -> bool {
    match action {
        "clear" => id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "activate" | "benchmark" | "download" | "remove_current" => is_profile(id),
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
