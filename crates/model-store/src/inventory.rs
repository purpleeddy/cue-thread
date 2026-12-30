//! One metadata snapshot serves all recognizer/translator combinations. A
//! receipt records an explicit installation, unlike an implicit pairing that
//! simply happens to have both components present.
mod components;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use super::{
    BAD_SELECTION, Legacy, PRE_RECEIPT, Profile, RESERVE, Result, STAGE_RESERVE, Store, catalog,
    files, tokens::token,
};
pub use components::preview_model_removal;

const LEGACY_READ_ONLY: &str = "기존 버전에서 설치한 모델은 삭제할 수 없습니다.";

/// Legacy pairs predate access levels. A local test cannot promote a pair.
pub fn recommendable(profile: &Value) -> bool {
    profile
        .get("access")
        .is_none_or(|access| access == "eligible")
}

/// Every pair with an access level needs explicit activation of the installed
/// files, even after promotion. Only legacy pairs allow an ID-only selection.
pub fn requires_activation(profile: &Value) -> bool {
    profile.get("access").is_some()
}

/// Keep activation independent of timing history, which the user can clear.
pub fn activation_record(profile: &Value, revision: &str) -> Value {
    if requires_activation(profile) {
        json!({"id":profile["id"],"revision":revision})
    } else {
        json!({"id":profile["id"]})
    }
}

#[derive(PartialEq, Eq, serde::Serialize)]
pub(super) struct Location {
    pub path: PathBuf,
    pub legacy: bool,
    pub deletable: bool,
    pub files: Vec<files::Info>,
}

impl Location {
    fn pair_revision(&self, translator: &Self) -> Result<String> {
        token((&self.files, &translator.files))
    }
}

/// Read the two installed components' metadata under the caller's model lock.
/// Never open a transfer, enumerate partial files or hash the model weights.
pub fn installed_revision(root: &Path, data: &Value, id: &str) -> Option<String> {
    let context = super::Context {
        speaker_home: None,
        downloader: None,
        free: &files::available_space,
        progress: &|_| Ok(()),
    };
    let catalog = super::Catalog::parse(data).ok()?;
    let [asr, mt] = catalog.profile(id).ok()?.keys.as_slice() else {
        return None;
    };
    let store = Store::open(root, &catalog, &context).ok()?;
    let first = store.location(asr).ok()??;
    first.pair_revision(&store.location(mt).ok()??).ok()
}

impl Store<'_> {
    pub(super) fn find_legacy(&mut self, root: &Path, roles: &[(&str, &str)]) {
        if files::check_root(root).is_err() {
            return;
        }
        let Ok(Some(manifest)) = files::read_json(&root.join("active.json"), 1_000_000) else {
            return;
        };
        let Some(directory) = manifest["directory"].as_str().filter(|s| catalog::name(s)) else {
            return;
        };
        let releases = root.join("releases");
        let release = releases.join(directory);
        if !matches!(files::directory(&releases), Ok(true))
            || !matches!(files::directory(&release), Ok(true))
        {
            return;
        }
        for &(key, role) in roles {
            let Some(part) = self.catalog.parts.get(key) else {
                continue;
            };
            let folder = if role == "model" {
                release.clone()
            } else {
                release.join(role)
            };
            let Some(weight) = part.files.iter().rev().max_by_key(|f| f.size) else {
                continue;
            };
            if !matches!(files::directory(&folder), Ok(true))
                || manifest[format!("{role}_sha256")] != weight.sha256
            {
                continue;
            }
            // Only recognized v1 releases are eligible for individual weight
            // removal. Never remove a legacy release directory or its runtime.
            let deletable = manifest["schema"] == 1
                && directory
                    .strip_prefix("v1-")
                    .is_some_and(|s| catalog::digest(s, 32))
                && (role != "model" || manifest["model"] == part.files[0].path);
            self.legacy.insert(
                key.to_owned(),
                Legacy {
                    path: folder,
                    deletable,
                },
            );
        }
    }

    pub(super) fn location(&self, key: &str) -> Result<Option<Location>> {
        let managed = self.target(key);
        let old = self.legacy.get(key);
        for (path, legacy, deletable) in std::iter::once((&managed, false, true))
            .chain(old.map(|item| (&item.path, true, item.deletable)))
        {
            if !files::directory(path)? || files::present(&self.marker(key, legacy))? {
                continue;
            }
            let entries = &self.catalog.parts[key].files;
            let mut stats = Vec::with_capacity(entries.len());
            for entry in entries {
                let Some(info) = files::info(&path.join(&entry.path))? else {
                    break;
                };
                if info.size != entry.size {
                    break;
                }
                stats.push(info);
            }
            if stats.len() == entries.len() {
                return Ok(Some(Location {
                    path: path.clone(),
                    legacy,
                    deletable,
                    files: stats,
                }));
            }
        }
        Ok(None)
    }

    fn removal_issue(&self, key: &str, legacy: bool) -> Result<&'static str> {
        Ok(if files::present(&self.backup(key))? {
            "모델 복구를 마친 뒤 다시 시도하세요."
        } else if !legacy && !self.has_expected_files(key, &self.target(key), true)? {
            "모델 폴더에 다른 파일이 있어 삭제할 수 없습니다."
        } else {
            ""
        })
    }

    pub(super) fn has_expected_files(
        &self,
        key: &str,
        folder: &Path,
        complete: bool,
    ) -> Result<bool> {
        let entries = &self.catalog.parts[key].files;
        let mut count = 0;
        for item in std::fs::read_dir(folder)? {
            let name = item?.file_name();
            if !entries.iter().any(|file| name == file.path.as_str()) {
                return Ok(false);
            }
            count += 1;
        }
        Ok(!complete || count == entries.len())
    }

    fn selection(
        &self,
        installed: &[&Profile],
        components: &BTreeMap<&str, Component>,
    ) -> Result<Selection> {
        let state = super::read_selection(self.root).map_err(|_| BAD_SELECTION)?;
        let id = |key: &str| state[key]["id"].as_str().filter(|id| *id != "speaker");
        // An older or offline catalog may lack one of the saved pairs. Keep
        // the working fallback usable, but don't guess which files it shares.
        let resolved = ["active", "previous"].into_iter().all(|key| {
            matches!(state[key], Value::Null | Value::Bool(false))
                || id(key).is_some_and(|id| self.catalog.profile(id).is_ok())
        });
        let previous = id("previous")
            .filter(|id| self.catalog.profile(id).is_ok())
            .map(str::to_owned);
        let restore = |key| {
            let id = id(key)?;
            let p = installed.iter().find(|p| p.id == id)?;
            if requires_activation(&p.details) {
                let [asr, mt] = p.keys.as_slice() else {
                    return None;
                };
                let location = |k: &String| components[k.as_str()].location.as_ref();
                let revision = location(asr)?.pair_revision(location(mt)?).ok()?;
                if state[key] != activation_record(&p.details, &revision) {
                    return None;
                }
            }
            Some(id)
        };
        let active = if state["active"] == false {
            None
        } else {
            ["active", "previous"]
                .into_iter()
                .find_map(restore)
                .or_else(|| {
                    installed
                        .iter()
                        .any(|p| p.id == "accurate" && is_legacy(p, components))
                        .then_some("accurate")
                })
        }
        .unwrap_or_default()
        .to_owned();
        Ok(Selection {
            state,
            active,
            previous,
            resolved,
        })
    }

    fn owned<'a>(&self, installed: &[&'a Profile]) -> Result<BTreeSet<&'a str>> {
        let mut owned = BTreeSet::new();
        let mut translators = BTreeSet::new();
        for p in installed {
            if !p.speaker() && files::present(&self.receipt(&p.id))? {
                owned.insert(p.id.as_str());
                translators.insert(&p.keys[1]);
            }
        }
        for p in installed {
            if PRE_RECEIPT.contains(&p.id.as_str()) && !translators.contains(&p.keys[1]) {
                owned.insert(p.id.as_str());
            }
        }
        Ok(owned)
    }
}

struct Component {
    location: Option<Location>,
    issue: &'static str,
}

pub(super) struct Selection {
    pub state: Value,
    pub active: String,
    pub previous: Option<String>,
    resolved: bool,
}

impl Selection {
    // A missing component can make the previous setup effective instead of
    // the saved one. Use the same check in the installer and the model picker.
    pub(super) fn fallback(&self) -> Option<Value> {
        if self.state["active"]["id"] == self.active
            || (!self.state["active"].is_object() && !self.state["previous"].is_object())
        {
            return None;
        }
        let effective = if self.active.is_empty() {
            Value::Bool(false)
        } else if self.state["previous"]["id"] == self.active {
            self.state["previous"].clone()
        } else {
            json!({"id":self.active})
        };
        (self.state["active"] != effective).then_some(effective)
    }
}

pub(super) struct View<'a> {
    store: &'a Store<'a>,
    components: BTreeMap<&'a str, Component>,
    partials: super::partials::Partials,
    installed: Vec<&'a Profile>,
    pub owned: BTreeSet<&'a str>,
    pub selection: Option<Selection>,
    inventory: String,
}

pub(super) struct Sizes {
    pub installed: u64,
    pub download: u64,
    pub partial: u64,
}

impl Sizes {
    pub fn required(&self, stage: bool) -> Result<u64> {
        // A complete staged transfer only needs foreground verification.
        if self.download == 0 {
            return Ok(if self.partial == 0 { 0 } else { RESERVE });
        }
        self.download
            .checked_add(if stage { STAGE_RESERVE } else { RESERVE })
            .ok_or(super::INVALID.into())
    }
}

#[derive(Default)]
pub(super) struct Plan {
    pub keys: Vec<String>,
    pub affected: Vec<String>,
    pub token: String,
    bytes: u64,
    reason: &'static str,
}

fn is_legacy(profile: &Profile, components: &BTreeMap<&str, Component>) -> bool {
    profile.keys.iter().all(|k| {
        components[k.as_str()]
            .location
            .as_ref()
            .is_some_and(|l| l.legacy)
    })
}

impl<'a> View<'a> {
    pub fn read(store: &'a Store<'a>) -> Result<Self> {
        let mut components = BTreeMap::new();
        for key in store.catalog.parts.keys() {
            let location = store.location(key)?;
            let issue = if let Some(loc) = &location {
                store.removal_issue(key, loc.legacy)?
            } else {
                ""
            };
            components.insert(key.as_str(), Component { location, issue });
        }
        let installed: Vec<_> = store
            .catalog
            .profiles
            .iter()
            .filter(|p| {
                p.keys
                    .iter()
                    .all(|k| components[k.as_str()].location.is_some())
            })
            .collect();
        // Damaged selection metadata must not hide an otherwise useful inventory.
        let selection = store.selection(&installed, &components).ok();
        let owned = store.owned(&installed)?;
        let mut view = Self {
            store,
            components,
            partials: store.partials()?,
            installed,
            owned,
            selection,
            inventory: String::new(),
        };
        view.inventory = view.inventory_token()?;
        Ok(view)
    }

    fn selected(&self) -> Option<(&str, Option<&str>)> {
        self.selection
            .as_ref()
            .map(|s| (s.active.as_str(), s.previous.as_deref()))
    }

    fn selected_for_removal(&self, speaker: bool) -> Option<(&str, Option<&str>)> {
        if !speaker && !self.selection.as_ref()?.resolved {
            return None;
        }
        self.selected()
    }

    fn inventory_token(&self) -> Result<String> {
        let keys: BTreeSet<_> = self.installed.iter().flat_map(|p| &p.keys).collect();
        let ids: BTreeSet<_> = self.installed.iter().map(|p| &p.id).collect();
        let mut stamp = Vec::new();
        for key in keys {
            let loc = self.location(key).ok_or(super::STALE)?;
            for (entry, info) in self.store.catalog.parts[key].files.iter().zip(&loc.files) {
                stamp.push((
                    key,
                    loc.path.join(&entry.path),
                    &entry.sha256,
                    info.device,
                    info.inode,
                    info.mtime_ns,
                ));
            }
        }
        token((stamp, ids, self.selected()))
    }

    pub fn location(&self, key: &str) -> Option<&Location> {
        self.components[key].location.as_ref()
    }

    pub fn sizes(&self, profile: &Profile) -> Sizes {
        let mut installed = 0;
        let mut download = 0;
        let mut partial = 0;
        for key in &profile.keys {
            let size = self.store.catalog.parts[key].bytes();
            let component = &self.components[key.as_str()];
            installed += size;
            if component.location.is_none() {
                let done = self.partials.bytes(key);
                partial += done;
                download += size - done;
            }
        }
        Sizes {
            installed,
            download,
            partial,
        }
    }

    fn plan(&self, keys: Vec<String>, exclude: Option<&str>) -> Plan {
        let bytes = keys
            .iter()
            .map(|key| self.store.catalog.parts[key].bytes())
            .sum();
        let affected = self
            .installed
            .iter()
            .filter(|p| Some(p.id.as_str()) != exclude && p.keys.iter().any(|k| keys.contains(k)))
            .map(|p| p.id.clone())
            .collect();
        Plan {
            keys,
            bytes,
            affected,
            ..Plan::default()
        }
    }

    pub fn removal(&self, profile: &Profile, protected: &[&str]) -> Result<Plan> {
        let id = profile.id.as_str();
        let blocked = |reason| {
            Ok(Plan {
                reason,
                ..Plan::default()
            })
        };
        if !self.installed.iter().any(|p| p.id == id) {
            return blocked("");
        }
        let Some((active, previous)) = self.selected_for_removal(profile.speaker()) else {
            return blocked(BAD_SELECTION);
        };
        let mut keep = BTreeSet::new();
        for other in &self.store.catalog.profiles {
            if protected.contains(&other.id.as_str()) {
                if other.id == id {
                    return blocked("");
                }
                keep.extend(&other.keys);
            }
            if other.id == id || other.speaker() || profile.speaker() {
                continue;
            }
            if active == other.id
                || previous == Some(&other.id)
                || self.owned.contains(other.id.as_str())
            {
                keep.extend(&other.keys);
            }
            if PRE_RECEIPT.contains(&id)
                && other.keys[0] == profile.keys[0]
                && self.installed.iter().any(|p| p.id == other.id)
            {
                keep.insert(&other.keys[0]);
            }
        }
        let mut keys = Vec::new();
        for key in &profile.keys {
            if keep.contains(key) || !self.location(key).is_some_and(|l| l.deletable) {
                continue;
            }
            let reason = self.components[key.as_str()].issue;
            if !reason.is_empty() {
                return blocked(reason);
            }
            keys.push(key.clone());
        }
        if keys.is_empty() {
            return blocked(
                if is_legacy(profile, &self.components)
                    && !profile
                        .keys
                        .iter()
                        .any(|key| self.location(key).is_some_and(|l| l.deletable))
                {
                    LEGACY_READ_ONLY
                } else {
                    "다른 모델이 모든 파일을 함께 사용하고 있습니다."
                },
            );
        }
        let mut plan = self.plan(keys, Some(id));
        plan.token = token((&self.inventory, id, &plan.keys, &plan.affected))?;
        Ok(plan)
    }

    pub fn clear_plan(&self) -> Result<Plan> {
        // Detached recognizers also count, even with no complete pairing.
        let Some(selected) = self.selected_for_removal(false) else {
            return Ok(Plan {
                reason: BAD_SELECTION,
                ..Plan::default()
            });
        };
        let keys: BTreeSet<_> = self
            .store
            .catalog
            .profiles
            .iter()
            .filter(|p| !p.speaker())
            .flat_map(|p| &p.keys)
            .collect();
        let mut managed = Vec::new();
        let mut stamp = Vec::new();
        for key in keys {
            let Some(loc) = self.location(key).filter(|l| !l.legacy) else {
                continue;
            };
            let reason = self.components[key.as_str()].issue;
            if !reason.is_empty() {
                return Ok(Plan {
                    reason,
                    ..Plan::default()
                });
            }
            managed.push(key.clone());
            for (entry, info) in self.store.catalog.parts[key].files.iter().zip(&loc.files) {
                stamp.push((key, &entry.sha256, info.inode, info.mtime_ns));
            }
        }
        let mut plan = self.plan(managed, None);
        if !plan.keys.is_empty() {
            plan.token = token((stamp, &plan.affected, selected))?;
        }
        Ok(plan)
    }

    fn paths(&self, profile: &Profile) -> Result<Value> {
        let key = profile.keys.last().ok_or(super::INVALID)?;
        let last = self.location(key).ok_or(super::STALE)?;
        let model = last.path.join(&self.store.catalog.parts[key].files[0].path);
        if profile.speaker() {
            return Ok(json!({"model":model}));
        }
        let asr = &profile.keys[0];
        let first = self.location(asr).ok_or(super::STALE)?;
        let windowed = self.store.catalog.parts[asr]
            .files
            .iter()
            .any(|f| f.path == "model.bin");
        Ok(json!({
            "qwen":first.path,
            "revision":first.pair_revision(last)?,
            "hy":model, "windowed":windowed
        }))
    }

    pub fn scan(&self) -> Result<Value> {
        let mut profiles = Vec::new();
        let mut paths = json!({});
        let mut speaker = Value::Null;
        for p in &self.store.catalog.profiles {
            let sizes = self.sizes(p);
            let plan = self.removal(p, &[])?;
            let required = sizes.required(false)?;
            let installed = required == 0;
            let approved = p.can_fetch();
            let mut status = json!({
                "installed":installed,"available":installed || approved,"reason":"",
                "download_bytes":sizes.download,"installed_bytes":sizes.installed,
                "partial_bytes":sizes.partial,"required_bytes":required,
                "stage_required_bytes":sizes.required(true)?,
                "legacy":is_legacy(p, &self.components),
                "removable":!plan.keys.is_empty(), "removal_token":plan.token,
                "removal_parts":plan.keys, "removal_bytes":plan.bytes,
                "removal_affects":plan.affected, "removal_reason":plan.reason
            });
            if !approved {
                status["offline_only"] = true.into();
            }
            let mut details = p.details.clone();
            if details["access"] == "experimental" && p.reviewed() {
                details["access"] = "manual".into();
            }
            details
                .as_object_mut()
                .ok_or(super::INVALID)?
                .append(status.as_object_mut().ok_or(super::INVALID)?);
            if installed {
                paths[&p.id] = self.paths(p)?;
            }
            if p.speaker() {
                speaker = details;
            } else {
                details["asr_installed"] = self.location(&p.keys[0]).is_some().into();
                details["mt_installed"] = self.location(&p.keys[1]).is_some().into();
                profiles.push(details);
            }
        }
        let clear = self.clear_plan()?;
        let (active, previous) = self.selected().unwrap_or_default();
        Ok(json!({
            "profiles":profiles, "speaker":speaker, "paths":paths,
            "active":active, "previous":previous,
            "selection_error":self.selection.is_none().then_some(super::UNREADABLE_SELECTION),
            "stale_selection":self.selection.as_ref().and_then(Selection::fallback).is_some(),
            "free_bytes":(self.store.context.free)(self.store.root)?,
            "partials":self.partials.preview()?,
            "component_removal":self.component_removal()?,
            "clear_keys":clear.keys, "clear_bytes":clear.bytes,
            "clear_profiles":clear.affected, "clear_token":clear.token,
            "clear_reason":clear.reason
        }))
    }
}
