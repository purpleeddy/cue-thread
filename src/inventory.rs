//! Resolve local files only from an offline scan of the verified catalog.
use crate::catalog::{self, is_profile};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) mod store;

pub(crate) fn read_json(path: &Path) -> Value {
    fs::metadata(path)
        .ok()
        .filter(|m| m.len() < 32000)
        .and_then(|_| fs::read(path).ok())
        .and_then(|s| serde_json::from_slice(&s).ok())
        .unwrap_or(Value::Null)
}
pub(crate) fn activation_record(id: &str, revision: &str) -> Result<Value, String> {
    let profile = catalog::profile(id).ok_or(crate::models::FILES_UNAVAILABLE)?;
    Ok(cue_model_store::activation_record(profile, revision))
}

fn selected_id<'a>(scan: &Value, state: &'a Value, key: &str) -> Option<&'a str> {
    let id = state[key]["id"].as_str()?;
    let profile = catalog::profile(id)?;
    let paths = &scan["paths"][id];
    if catalog::requires_activation(profile)
        && state[key] != cue_model_store::activation_record(profile, paths["revision"].as_str()?)
    {
        return None;
    }
    paths["qwen"].as_str().map(|_| id)
}

pub(crate) fn active_id<'a>(scan: &Value, state: &'a Value) -> &'a str {
    // An explicit deselection must also suppress the legacy fallback.
    if state["active"] == false {
        return "";
    }
    for key in ["active", "previous"] {
        if let Some(id) = selected_id(scan, state, key) {
            return id;
        }
    }
    if scan["profiles"].as_array().is_some_and(|profiles| {
        profiles
            .iter()
            .any(|p| p["id"] == "accurate" && p["installed"] == true && p["legacy"] == true)
    }) {
        "accurate"
    } else {
        ""
    }
}

pub(crate) fn active_paths(root: &Path) -> Option<Value> {
    if !root.join("selection.json").is_file() && !root.join("active.json").is_file() {
        return None;
    }
    let state = cue_model_store::read_selection(root).ok()?;
    let scan = store::run(root, "scan", "", || false, |_| {}).ok()?;
    let id = active_id(&scan, &state);
    scan["paths"].get(id).cloned()
}

/// Resolve the pair on the worker from a fresh offline inventory. UI messages
/// can only name a catalog entry, never a path or a different ASR model.
pub(crate) fn translation_paths(
    root: &Path,
    profile: &str,
    base: &str,
    cancelled: impl Fn() -> bool,
) -> Option<Value> {
    if !is_profile(profile) || !is_profile(base) || cancelled() {
        return None;
    }
    let scan = store::run(root, "scan", "", cancelled, |_| {}).ok()?;
    let state = cue_model_store::read_selection(root).ok()?;
    translation_pair(&scan, &state, profile, base).cloned()
}

fn translation_pair<'a>(
    scan: &'a Value,
    state: &Value,
    profile: &str,
    base: &str,
) -> Option<&'a Value> {
    // A second window can activate a different translator with the same ASR.
    if active_id(scan, state) != base
        || (profile != base && catalog::requires_activation(catalog::profile(profile)?))
    {
        return None;
    }
    let paths = &scan["paths"][profile];
    let asr = scan["paths"][base]["qwen"].as_str()?;
    (paths["qwen"] == asr && paths["hy"].is_string()).then_some(paths)
}

pub(crate) fn candidate_paths(root: &Path, paths: &Value) -> Option<(PathBuf, PathBuf)> {
    let qwen = PathBuf::from(paths["qwen"].as_str()?);
    let hy = PathBuf::from(paths["hy"].as_str()?);
    let canonical = root.canonicalize().ok()?;
    let whisper = qwen.join("model.bin");
    let is_whisper = paths["windowed"] == true;
    if whisper.is_symlink() || is_whisper != whisper.is_file() {
        return None;
    }
    if ![&qwen, &hy]
        .iter()
        .all(|p| p.is_absolute() && p.canonicalize().is_ok_and(|p| p.starts_with(&canonical)))
        || (!is_whisper
            && (!qwen.join("config.json").is_file()
                || !(qwen.join("model.safetensors").is_file()
                    || (cfg!(not(target_os = "macos"))
                        && qwen.join("model.safetensors.index.json").is_file()))))
        || !hy.is_file()
        || hy.extension()? != "gguf"
    {
        return None;
    }

    Some((qwen, hy))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quick_pick_and_fallback_require_the_original_active_pair() {
        let scan = json!({"paths":{
            "light":{"qwen":"q","hy":"small"},
            "balanced":{"qwen":"q","hy":"large"},
            "accurate":{"qwen":"other","hy":"large"}
        }});
        let start = json!({"active":{"id":"light"}});
        let changed = json!({"active":{"id":"balanced"}});
        for profile in ["balanced", "light"] {
            assert!(translation_pair(&scan, &start, profile, "light").is_some());
            assert!(translation_pair(&scan, &changed, profile, "light").is_none());
        }
        assert!(translation_pair(&scan, &start, "accurate", "light").is_none());
    }

    #[test]
    fn restored_trials_must_match_the_reviewed_files_and_translator() {
        let base = "wsmallq8_hy18q4";
        let other = "wsmallq8_hy18q8";
        let mut scan = json!({"paths":{
            base:{"qwen":"small","hy":"q4","revision":"old"},
            other:{"qwen":"small","hy":"q8","revision":"v2"},
            "light":{"qwen":"q","hy":"q4"}
        }});
        let mut state = json!({"active":{"id":base},"previous":{"id":"light"}});
        assert_eq!(active_id(&scan, &state), "light");
        state["active"] = activation_record(base, "old").unwrap();
        assert_eq!(active_id(&scan, &state), base);
        assert!(translation_pair(&scan, &state, base, base).is_some());
        assert!(translation_pair(&scan, &state, other, base).is_none());
        scan["paths"][base]["revision"] = json!("restored");
        assert_eq!(active_id(&scan, &state), "light");
        assert!(translation_pair(&scan, &state, base, base).is_none());
    }

    #[test]
    fn invalid_selection_cannot_override_validated_inventory() {
        let state = json!({"active":{"id":"balanced"},"previous":{"id":"accurate"}});
        let mut scan = json!({"paths":{"accurate":{"qwen":"q"}},"profiles":[{"id":"accurate","installed":true,"legacy":true}]});
        assert_eq!(active_id(&scan, &state), "accurate");
        assert_eq!(
            active_id(
                &scan,
                &json!({"active":false, "previous":{"id":"accurate"}})
            ),
            ""
        );
        assert_eq!(active_id(&scan, &json!({"measurements":{}})), "accurate");
        scan["profiles"][0]["legacy"] = json!(false);
        assert_eq!(active_id(&scan, &Value::Null), "");
        let unknown = json!({"active":{"id":"unknown"},"previous":{"id":"../private"}});
        scan["paths"]["unknown"] = json!({"qwen":"arbitrary"});
        assert_eq!(active_id(&scan, &unknown), "");
        assert!(selected_id(&scan, &unknown, "previous").is_none());
        scan["paths"] = json!({});
        assert_eq!(active_id(&scan, &state), "");
    }
}
