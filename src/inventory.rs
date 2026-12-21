//! Resolve local files only from an offline scan of the embedded catalog.
use crate::catalog::is_profile;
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
pub(crate) fn selected_id<'a>(state: &'a Value, key: &str) -> Option<&'a str> {
    state[key]["id"].as_str().filter(|id| is_profile(id))
}

pub(crate) fn active_id<'a>(scan: &Value, state: &'a Value) -> &'a str {
    // An explicit deselection must also suppress the legacy fallback.
    if state["active"] == false {
        return "";
    }
    for key in ["active", "previous"] {
        if let Some(id) = selected_id(state, key)
            && scan["paths"][id]["qwen"].is_string()
        {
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
    cancelled: impl Fn() -> bool,
) -> Option<Value> {
    if !is_profile(profile) || cancelled() {
        return None;
    }
    let scan = store::run(root, "scan", "", cancelled, |_| {}).ok()?;
    let state = cue_model_store::read_selection(root).ok()?;
    let active = active_id(&scan, &state);
    let paths = &scan["paths"][profile];
    let asr = scan["paths"][active]["qwen"].as_str()?;
    (paths["qwen"] == asr && paths["hy"].is_string()).then(|| paths.clone())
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
        assert!(selected_id(&unknown, "previous").is_none());
        scan["paths"] = json!({});
        assert_eq!(active_id(&scan, &state), "");
    }
}
