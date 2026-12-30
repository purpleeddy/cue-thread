//! The document has just one entry point. Build a new request from approved
//! fields so extra page data cannot become a path, native press, or permission.
use crate::shortcuts::Key;
use serde_json::{Value, json};

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    Request(Value),
    ChooseFolder,
    SetTheme(String),
    RetryShortcut,
}

pub(crate) fn theme(value: &str) -> Option<&str> {
    matches!(value, "dark" | "light" | "system").then_some(value)
}

fn model_id(id: &str) -> bool {
    id.len() <= 64
        && id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

fn confirmation_token(token: &str) -> bool {
    token.len() == 64
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn effort(value: &str) -> bool {
    value.is_empty()
        || (value.len() <= 32
            && value.as_bytes()[0].is_ascii_lowercase()
            && value.split(['-', '_']).all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            }))
}

fn decimal(value: &str) -> bool {
    value.len() <= 20 && value.bytes().all(|b| b.is_ascii_digit()) && value.parse::<u64>().is_ok()
}

pub(crate) fn parse(raw: &str) -> Option<Action> {
    if raw.len() > 64 * 1024 {
        return None;
    }
    let data: Value = serde_json::from_str(raw).ok()?;
    let action = data.get("type")?.as_str()?;
    let mut out = json!({ "type":action });
    let string = |key: &str| data.get(key)?.as_str();
    let boolean = |key: &str| data.get(key)?.as_bool();
    match action {
        "choose_model_folder" => return Some(Action::ChooseFolder),
        "set_theme" => return Some(Action::SetTheme(theme(string("theme")?)?.to_owned())),
        "ptt_permission" => return Some(Action::RetryShortcut),
        "set_microphone_mode" => {
            let mode = string("mode")?;
            if !matches!(mode, "off" | "always" | "hold") {
                return None;
            }
            out["mode"] = mode.into();
        }
        "edit_ptt" => out["editing"] = boolean("editing")?.into(),
        "set_speaker_labels" => out["enabled"] = boolean("enabled")?.into(),
        "set_ptt" => {
            let key = string("key")?;
            Key::parse(key)?;
            out["key"] = key.into();
            out["fast"] = boolean("fast")?.into();
        }
        "ptt_held" => {
            let session = data["session"].as_u64()?;
            let origin = string("origin")?;
            if !(1..1 << 53).contains(&session) || !matches!(origin, "window" | "button") {
                return None;
            }
            out["session"] = session.into();
            out["origin"] = origin.into();
            out["held"] = boolean("held")?.into();
        }
        "connect_translation" => {
            let provider = string("provider")?;
            if !matches!(provider, "codex" | "claude" | "antigravity") {
                return None;
            }
            out["provider"] = provider.into();
            out["enabled"] = boolean("enabled")?.into();
        }
        "select_translation" | "pin_translation" | "review_translation" => {
            let id = string("id")?;
            if !(1..=160).contains(&id.len())
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._:/+-".contains(&b))
            {
                return None;
            }
            out["id"] = id.into();
            if action != "pin_translation" {
                out["confirmed"] = boolean("confirmed")?.into();
            }
            if action == "select_translation" {
                if id.starts_with("local:") && data.get("warning_token").is_some() {
                    out["warning_token"] = string("warning_token")
                        .filter(|s| confirmation_token(s))?
                        .into();
                }
                if let Some(version) = data.get("consent_version") {
                    out["consent_version"] = version.as_u64().filter(|&n| n < 1 << 53)?.into();
                }
                if let Some(level) = data.get("effort") {
                    out["effort"] = level.as_str().filter(|s| effort(s))?.into();
                }
                if let Some(automatic) = data.get("automatic") {
                    out["automatic"] = automatic.as_bool()?.into();
                }
            } else if action == "review_translation" {
                for key in ["caption", "version"] {
                    out[key] = string(key).filter(|s| decimal(s))?.into();
                }
            }
        }
        "preview_model_removal" | "remove_model_components" => {
            let keys = data["keys"].as_array()?;
            if !(1..=64).contains(&keys.len()) {
                return None;
            }
            let mut previous = "";
            for key in keys {
                let key = key.as_str()?;
                if !model_id(key) || key <= previous {
                    return None;
                }
                previous = key;
            }
            out["keys"] = data["keys"].clone();
            if action == "remove_model_components" {
                out["token"] = string("token").filter(|s| confirmation_token(s))?.into();
            }
        }
        "dismiss_pending" => {
            out["token"] = string("token").filter(|s| confirmation_token(s))?.into();
        }
        "install_models"
        | "trial_models"
        | "download_models"
        | "pause_install"
        | "resume_install"
        | "resume_test"
        | "cancel_install"
        | "verify_models"
        | "benchmark_models"
        | "activate_profile"
        | "remove_profile"
        | "remove_current_profile"
        | "clear_models"
        | "clear_partials" => {
            if !matches!(action, "clear_models" | "clear_partials") {
                out["id"] = string("id").filter(|s| model_id(s))?.into();
            }
            if action == "activate_profile" && data.get("warning_token").is_some() {
                out["warning_token"] = string("warning_token")
                    .filter(|s| confirmation_token(s))?
                    .into();
            }
            if action == "install_models" && data.get("include_speaker").is_some() {
                out["include_speaker"] = boolean("include_speaker")?.into();
            }
            if matches!(
                action,
                "remove_profile" | "remove_current_profile" | "clear_models" | "clear_partials"
            ) {
                out["token"] = string("token").filter(|s| confirmation_token(s))?.into();
            }
        }
        "set_language" => {
            if string("target")? != "ko"
                || string("recognition")? != "en"
                || !matches!(string("locale")?, "en" | "ko" | "system")
            {
                return None;
            }
            out["target"] = "ko".into();
            out["recognition"] = "en".into();
            out["locale"] = string("locale")?.into();
            out["show_original"] = boolean("show_original")?.into();
        }
        "save_vocabulary" => {
            let vocabulary = &data["vocabulary"];
            vocabulary["enabled"].as_bool()?;
            let terms = vocabulary["terms"].as_array()?;
            if terms.len() > 8
                || !terms.iter().all(|pair| {
                    pair.as_array().is_some_and(|words| {
                        words.len() == 2
                            && words
                                .iter()
                                .all(|word| word.as_str().is_some_and(|s| s.chars().count() <= 60))
                    })
                })
            {
                return None;
            }
            // Portable recognition does not accept a custom ASR vocabulary.
            out["vocabulary"] = json!({"enabled":false,"terms":terms});
        }
        "open_session" | "trash_session" | "save_session" => {
            let (key, limit) = if action == "save_session" {
                ("title", 640)
            } else {
                ("id", 64)
            };
            out[key] = string(key).filter(|s| s.len() <= limit)?.into();
        }
        "ready"
        | "start"
        | "stop"
        | "share_chrome"
        | "retry_system"
        | "retry_microphone"
        | "cancel_to_home"
        | "toggle_system"
        | "toggle_microphone"
        | "load_older_captions"
        | "load_newer_captions"
        | "pause_caption_follow"
        | "show_latest_captions"
        | "analyze_device"
        | "refresh_model_catalog"
        | "clear_performance"
        | "reveal_models"
        | "restore_model_folder"
        | "open_permissions"
        | "open_microphone_permissions"
        | "refresh"
        | "refresh_translation_providers"
        | "prepare_session"
        | "open_library"
        | "reveal_session" => {}
        _ => return None,
    }
    Some(Action::Request(out))
}

pub(crate) fn interface(html: &str, preference: &str, windows: bool) -> String {
    // The black theme merged into dark, so a saved black choice opens as dark.
    let theme = if preference == "black" {
        "dark"
    } else {
        theme(preference).unwrap_or("system")
    };
    let (platform, port) = if windows {
        ("windows", "window.chrome.webview")
    } else {
        ("linux", "window.webkit.messageHandlers.cue")
    };
    html.replacen(
        "data-theme=\"system\"",
        &format!("data-theme=\"{theme}\" data-desktop=\"{platform}\""), 1,
    ).replacen(
        "<script>",
        &format!("<script>window.cueDesktop = Object.freeze({{post: value => {port}.postMessage(JSON.stringify(value))}});\n"),
        1,
    )
}

pub(crate) fn snapshot(json: &str) -> String {
    // Escaping the JSON string, then parsing it in the renderer, also avoids
    // interpreting a key named __proto__ as part of a JS object literal.
    let quoted = serde_json::to_string(json).expect("string serialization");
    format!("window.cueReceive(JSON.parse({quoted}))")
}

#[cfg(any(windows, test))]
pub(crate) fn allow_navigation(initial: &mut Option<String>, uri: &str) -> bool {
    if initial.as_deref() == Some(uri) {
        *initial = None;
        true
    } else {
        uri == "about:blank"
    }
}

#[cfg(test)]
mod tests;
