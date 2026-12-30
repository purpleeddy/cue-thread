//! A quick choice changes translation only. The installed profile still owns
//! recognition and installation checks. Its translator is a fallback only
//! while the default pair passes its own checks.
use crate::{inventory, models, storage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

#[cfg(feature = "private-cli")]
pub(crate) mod external;

#[cfg(all(feature = "private-cli", target_os = "macos"))]
pub(crate) const CODEX_LIVE: &str = "codex-live";

#[derive(Clone, Serialize)]
struct Choice {
    id: String,
    name: String,
    provider: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning_token: Option<String>,
    #[serde(skip)]
    profile: String,
    #[serde(skip)]
    test_first: bool,
    #[cfg(feature = "private-cli")]
    efforts: Vec<String>,
    #[cfg(feature = "private-cli")]
    #[serde(skip_serializing_if = "Option::is_none")]
    default_effort: Option<String>,
    #[cfg(feature = "private-cli")]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    has_persistent: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Selection {
    pub id: String,
    #[cfg(feature = "private-cli")]
    #[serde(default)]
    pub effort: String,
    #[cfg(feature = "private-cli")]
    #[serde(default)]
    pub automatic: bool,
    #[cfg(feature = "private-cli")]
    pub consent_version: Option<u64>,
    #[serde(default)]
    pub confirmed: bool,
    pub warning_token: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Preferences {
    favorites: Vec<String>,
    recent: Vec<String>,
    // A quick pick is valid only for the installation it came from.
    base: String,
    local: String,
}

// An earlier load failure must not undo a later choice of the same model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalProfile {
    pub id: String,
    pub base: String,
    pub allow_fallback: bool,
    generation: u64,
}

#[derive(Default)]
pub(crate) struct Chooser {
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    pub(crate) live_selected: bool,
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    pub(crate) live_check: Option<crate::private_providers::LiveCheck>,
    directory: Option<PathBuf>,
    prefs: Preferences,
    local: Vec<Choice>,
    default_id: String,
    // An utterance already in progress keeps its original local translator,
    // even if the recognizer reports it after the next choice.
    changes: Vec<(i64, Option<LocalProfile>)>,
    generation: u64,
    notice: String,
    #[cfg(feature = "private-cli")]
    pub(crate) external: external::External,
}

fn installed_profile(profile: &Value) -> bool {
    profile["qwen"].is_string()
        && profile["installed"] == true
        && profile["available"] != false
        && profile["suitability"] != "unsupported"
}

fn local_candidate(profile: &Value, base: &Value) -> bool {
    installed_profile(profile)
        && profile["qwen"] == base["qwen"]
        && profile["failed"] != true
        && profile["needs_review"] != true
        // A saved translator preference is not approval of a tested pair.
        && (profile["id"] == base["id"] || !crate::catalog::requires_activation(profile))
}

/// Resolve the same saved quick pick for the setup worker and the live chooser.
pub(crate) fn effective_profile<'a>(
    profiles: &'a [Value],
    active: &'a str,
    (base, hy): (&str, &str),
) -> &'a str {
    if active.is_empty() || active != base || hy.is_empty() {
        return active;
    }
    let Some(default) = profiles.iter().find(|p| p["id"] == active) else {
        return active;
    };
    if !installed_profile(default) {
        return active;
    }
    profiles
        .iter()
        .find(|p| p["hy"] == hy && local_candidate(p, default))
        .and_then(|p| p["id"].as_str())
        .unwrap_or(active)
}

impl Chooser {
    // The companion process can recover from a missing translator locally.
    // Only the desktop window owns the saved choice.
    pub(crate) fn read_only(directory: Option<PathBuf>) -> Self {
        let mut chooser = Self::default();
        chooser.load(directory);
        chooser.directory = None;
        chooser
    }

    pub(crate) fn load(&mut self, directory: Option<PathBuf>) {
        self.directory = directory;
        if let Some(path) = self.directory.as_ref().map(|d| d.join("translations.json"))
            && let Ok(mut prefs) =
                serde_json::from_value::<Preferences>(inventory::read_json(&path))
        {
            prefs.favorites.truncate(128);
            prefs.recent.truncate(5);
            self.prefs = prefs;
        }
    }

    fn save(&mut self) {
        let Some(dir) = &self.directory else { return };
        if storage::private_dir().recursive(true).create(dir).is_err()
            || models::atomic_write(
                &dir.join("translations.json"),
                json!(self.prefs).to_string().as_bytes(),
            )
            .is_err()
        {
            self.notice = "번역 모델 설정을 저장하지 못했습니다.".into();
        }
    }

    fn restore_default(&mut self, base: &str) {
        let had_binding = !self.prefs.base.is_empty();
        self.prefs.base = base.into();
        self.prefs.local.clone_from(&self.default_id);
        self.reset_session();
        // Reinstalling an earlier base must not resurrect a stale quick pick.
        if had_binding {
            self.save();
        }
    }

    pub(crate) fn preferred_pair(&self) -> (&str, &str) {
        (
            &self.prefs.base,
            self.prefs.local.strip_prefix("local:").unwrap_or_default(),
        )
    }

    pub(crate) fn inventory(&mut self, data: &Value) {
        let profiles = data["profiles"].as_array().map_or(&[][..], Vec::as_slice);
        self.local.clear();
        self.default_id.clear();
        // A read-only error scan cannot establish that the user removed the base.
        if data["selection_unreadable"] == true {
            return;
        }
        let active = profiles.iter().find(|p| p["id"] == data["active"]);
        // A temporary runtime probe failure disables new sessions. Keep the
        // preference for a retry and the translator of any live utterance.
        if self.prefs.base == data["active"]
            && active.is_some_and(|p| {
                p["installed"] == true
                    && p["available"] != false
                    && p["suitability"] == "unsupported"
                    && p["failure_stage"] == "runtime_startup"
            })
        {
            return;
        }
        let Some(active) = active.filter(|p| installed_profile(p)) else {
            self.restore_default("");
            return;
        };
        for p in profiles {
            if !local_candidate(p, active) {
                continue;
            }
            let (Some(profile), Some(hy), Some(name)) = (
                p["id"].as_str(),
                p["hy"].as_str(),
                p["translation"].as_str(),
            ) else {
                continue;
            };
            let id = format!("local:{hy}");
            if p["id"] == data["active"] {
                self.default_id.clone_from(&id);
            }
            if self.local.iter().any(|choice| choice.id == id) {
                continue;
            }
            self.local.push(Choice {
                id,
                name: name.to_owned(),
                provider: "local",
                // Display tiers change with device conditions, the name of a pair does not.
                preset: p["name"]
                    .as_str()
                    .filter(|_| crate::catalog::PRESETS.contains(&profile))
                    .map(str::to_owned),
                warning: p["load_warning"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        matches!(
                            p["suitability"].as_str(),
                            Some("possible_lag" | "content_warning")
                        )
                        .then(|| {
                            p["suitability_reason"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .unwrap_or("자막이 밀릴 수 있습니다.")
                        })
                    })
                    .map(str::to_owned),
                warning_token: p["warning_token"].as_str().map(str::to_owned),
                profile: profile.to_owned(),
                test_first: crate::catalog::requires_activation(p)
                    || p["test_first"] == true
                    || p["manual_test"] == true
                    || p["expired"] == true
                    || crate::device::Device::untested_deferred(p)
                    || p["id"] == data["trial"],
                #[cfg(feature = "private-cli")]
                efforts: Vec::new(),
                #[cfg(feature = "private-cli")]
                default_effort: None,
                #[cfg(feature = "private-cli")]
                has_persistent: false,
            });
        }
        // A failed sample applies to the tested pair. A working quick pick
        // may still use the installed recognizer without the base translator.
        if self.prefs.base == data["active"]
            && self
                .local
                .iter()
                .any(|choice| choice.id == self.prefs.local)
        {
            return;
        }
        if self.default_id.is_empty() {
            self.local.clear();
            self.restore_default("");
        } else {
            self.restore_default(data["active"].as_str().unwrap_or_default());
        }
    }

    pub(crate) fn session_profile(&self) -> Option<&str> {
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        if self.live_selected {
            return None;
        }
        #[cfg(feature = "private-cli")]
        if self.external.selected() {
            return None;
        }
        if self.changes.len() == 1 {
            self.local_profile()
        } else {
            None
        }
    }

    pub(crate) fn local_profile(&self) -> Option<&str> {
        if !self.default_id.is_empty() && self.prefs.local == self.default_id {
            return Some(&self.prefs.base);
        }
        self.local
            .iter()
            .find(|choice| choice.id == self.prefs.local)
            .map(|choice| choice.profile.as_str())
    }

    // A saved quick pick can differ from the installed default. Rebuild the
    // comparison only on inventory/selection changes, never per caption.
    pub(crate) fn sync_comparison(&self, models: &mut Value) {
        let Some(current) = self.local_profile() else {
            return;
        };
        let Some(defaults) = models["comparison_defaults"].as_array() else {
            return;
        };
        models["tiers"] = json!(crate::device::Device::comparison_tiers(
            defaults.iter().filter_map(Value::as_str),
            models["recommended"].as_str().unwrap_or_default(),
            current,
        ));
    }

    fn record_choice(&mut self, boundary: i64) {
        self.generation += 1;
        let profile = self
            .local_profile()
            .filter(|id| *id != self.prefs.base)
            .map(|id| LocalProfile {
                id: id.to_owned(),
                base: self.prefs.base.clone(),
                allow_fallback: !self.default_id.is_empty(),
                generation: self.generation,
            });
        self.changes.push((boundary, profile));
    }

    pub(crate) fn start(&mut self) {
        #[cfg(feature = "private-cli")]
        self.external.invalidate_confirmation();
        self.changes.clear();
        self.record_choice(0);
        self.notice.clear();
    }

    pub(crate) fn reset_session(&mut self) {
        self.changes.clear();
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        {
            self.live_selected = false;
            self.live_check = None;
        }
        #[cfg(feature = "private-cli")]
        self.external.reset_session();
    }

    pub(crate) fn profile_at(&self, onset: i64) -> Option<LocalProfile> {
        let index = self
            .changes
            .partition_point(|(time, _)| *time <= onset.max(0));
        let mut profile = self.changes[..index].last()?.1.clone()?;
        profile.allow_fallback = self.can_fallback(&profile);
        Some(profile)
    }

    fn can_fallback(&self, profile: &LocalProfile) -> bool {
        profile.allow_fallback && !self.default_id.is_empty() && profile.base == self.prefs.base
    }

    pub(crate) fn fallback(&mut self, profile: &LocalProfile) {
        if !self.can_fallback(profile) {
            return;
        }
        let Some((_, entry)) = self
            .changes
            .iter_mut()
            .find(|(_, entry)| entry.as_ref() == Some(profile))
        else {
            return;
        };
        *entry = None;
        if self.generation == profile.generation {
            self.prefs.local.clone_from(&self.default_id);
            self.notice = "선택한 번역 모델을 불러오지 못해 기본 구성으로 돌아왔습니다.".into();
            self.save();
        }
    }

    // Keep the saved pair and its fallback when a new context has no timing
    // data yet. Downloading another translator never authorizes a new switch.
    fn selectable(&self, choice: &Choice) -> bool {
        !choice.test_first || choice.id == self.default_id || choice.id == self.prefs.local
    }

    fn choices(&self) -> impl Iterator<Item = &Choice> {
        let choices = self.local.iter().filter(|c| self.selectable(c));
        #[cfg(feature = "private-cli")]
        let choices = choices.chain(self.external.choices());
        choices
    }

    pub(crate) fn pin(&mut self, id: String) {
        if !self.choices().any(|c| c.id == id) {
            return;
        }
        let favorites = &mut self.prefs.favorites;
        if let Some(index) = favorites.iter().position(|s| *s == id) {
            favorites.remove(index);
        } else if favorites.len() < 128 {
            favorites.push(id);
        }
        self.save();
    }

    pub(crate) fn changing_local(&self, request: &Selection) -> Option<&str> {
        self.local
            .iter()
            .find(|item| item.id == request.id && item.id != self.prefs.local)
            .map(|item| item.profile.as_str())
    }

    pub(crate) fn warn(&mut self, message: String) {
        self.notice = message;
    }

    pub(crate) fn select(&mut self, request: Selection, boundary_ms: i64) -> bool {
        if self.local_profile().is_none() {
            return false;
        }
        let boundary_ms = self
            .changes
            .last()
            .map_or(boundary_ms, |&(last, _)| last.max(boundary_ms));
        if let Some(choice) = self.local.iter().find(|choice| choice.id == request.id) {
            if !self.selectable(choice)
                || self.prefs.local != request.id
                    && (choice.warning_token != request.warning_token
                        || (choice.warning.is_some() || choice.warning_token.is_some())
                            && !request.confirmed)
            {
                return false;
            }
            #[cfg(feature = "private-cli")]
            self.external.return_local();
            if self.prefs.local != request.id {
                self.prefs.local.clone_from(&request.id);
                self.record_choice(boundary_ms);
            }
        } else {
            #[cfg(not(feature = "private-cli"))]
            return false;
            #[cfg(feature = "private-cli")]
            if !self.external.select(&request, boundary_ms) {
                return false;
            }
        }
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        {
            self.live_selected = false;
            self.live_check = None;
        }
        self.notice.clear();
        self.prefs.recent.retain(|id| *id != request.id);
        self.prefs.recent.insert(0, request.id);
        self.prefs.recent.truncate(5);
        self.save();
        true
    }

    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    pub(crate) fn select_live(&mut self, request: &Selection) {
        if self.local_profile().is_some() && self.external.approve_live(request) {
            self.live_selected = true;
            self.live_check = crate::private_providers::LiveCheck::begin();
            self.notice.clear();
        }
    }

    pub(crate) fn view(&self) -> Value {
        // The external model, local fallback and installed default can all differ.
        let local = self.local_profile();
        let mut view = json!({
            "selected": self.prefs.local, "local": self.prefs.local,
            "local_profile": local, "default_local": self.default_id,
            "items":self.choices().collect::<Vec<_>>(),
            "notice":self.notice, "local_notice":self.notice,
            "favorites":self.prefs.favorites, "recent":self.prefs.recent,
        });
        // Never advertise a model without a validated recognition/translation pair.
        if local.is_none() {
            view["selected"] = "".into();
        }
        #[cfg(feature = "private-cli")]
        if local.is_some() {
            self.external.annotate(&mut view);
            #[cfg(target_os = "macos")]
            if self.live_selected || self.external.live_available() {
                view["items"].as_array_mut().unwrap().push(json!({
                    "id":CODEX_LIVE, "name":"Codex Live", "provider":"codex",
                    "kind":"speech", "efforts":[]
                }));
                if self.live_selected {
                    view["selected"] = CODEX_LIVE.into();
                    view["automatic"] = true.into();
                }
            }
        }
        view
    }
}

#[cfg(test)]
#[path = "tests/chooser.rs"]
mod tests;
