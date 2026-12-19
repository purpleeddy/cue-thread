//! One metadata snapshot serves all recognizer/translator combinations. A
//! receipt records an explicit installation, unlike an implicit pairing that
//! simply happens to have both components present.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use super::{
    BAD_SELECTION, Legacy, PRE_RECEIPT, Profile, RESERVE, Result, Store, catalog, files,
    tokens::token,
};

#[derive(PartialEq, Eq)]
pub(super) struct Location {
    pub path: PathBuf,
    pub legacy: bool,
    pub deletable: bool,
    pub files: Vec<files::Info>,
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

    pub(super) fn partial_bytes(&self, key: &str) -> Result<u64> {
        let folder = self.partial(key);
        let mut bytes = 0;
        if files::directory(&folder)? {
            for entry in &self.catalog.parts[key].files {
                let size = files::size(&folder.join(&entry.path))?;
                if size <= entry.size {
                    bytes += size;
                }
            }
        }
        Ok(bytes)
    }

    pub(super) fn removal_issue(&self, key: &str) -> Result<&'static str> {
        Ok(if files::present(&self.backup(key))? {
            "모델 복구를 마친 뒤 다시 시도하세요."
        } else if !self.has_expected_files(key, &self.target(key), true)? {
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
        let previous = id("previous")
            .filter(|id| self.catalog.profile(id).is_ok())
            .map(str::to_owned);
        let active = if state["active"] == false {
            None
        } else {
            ["active", "previous"]
                .into_iter()
                .filter_map(id)
                .find(|id| installed.iter().any(|p| p.id == *id))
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
    partial: u64,
    issue: &'static str,
}

pub(super) struct Selection {
    pub state: Value,
    pub active: String,
    pub previous: Option<String>,
}

pub(super) struct View<'a> {
    store: &'a Store<'a>,
    components: BTreeMap<&'a str, Component>,
    installed: Vec<&'a Profile>,
    pub owned: BTreeSet<&'a str>,
    pub selection: Option<Selection>,
    inventory: String,
}

pub(super) struct Sizes {
    pub installed: u64,
    pub download: u64,
    pub partial: u64,
    pub required: u64,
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
            let partial = if location.is_none() {
                store.partial_bytes(key)?
            } else {
                0
            };
            let issue = if location.as_ref().is_some_and(|l| !l.legacy) {
                store.removal_issue(key)?
            } else {
                ""
            };
            components.insert(
                key.as_str(),
                Component {
                    location,
                    partial,
                    issue,
                },
            );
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
                partial += component.partial;
                download += size - component.partial;
            }
        }
        let required = if download + partial == 0 {
            0
        } else {
            download + RESERVE
        };
        Sizes {
            installed,
            download,
            partial,
            required,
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
        let Some((active, previous)) = self.selected() else {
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
                    "기존 버전에서 설치한 모델은 삭제할 수 없습니다."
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
        let Some(selected) = self.selected() else {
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
        let model = self
            .location(key)
            .ok_or(super::STALE)?
            .path
            .join(&self.store.catalog.parts[key].files[0].path);
        if profile.speaker() {
            return Ok(json!({"model":model}));
        }
        let asr = &profile.keys[0];
        let windowed = self.store.catalog.parts[asr]
            .files
            .iter()
            .any(|f| f.path == "model.bin");
        Ok(json!({
            "qwen":self.location(asr).ok_or(super::STALE)?.path,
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
            let installed = sizes.required == 0;
            let mut status = json!({
                "installed":installed,"available":true,"reason":"",
                "download_bytes":sizes.download,"installed_bytes":sizes.installed,
                "partial_bytes":sizes.partial,"required_bytes":sizes.required,
                "legacy":is_legacy(p, &self.components),
                "removable":!plan.keys.is_empty(), "removal_token":plan.token,
                "removal_parts":plan.keys, "removal_bytes":plan.bytes,
                "removal_affects":plan.affected, "removal_reason":plan.reason
            });
            let mut details = p.details.clone();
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
        Ok(json!({
            "profiles":profiles, "speaker":speaker, "paths":paths,
            "free_bytes":(self.store.context.free)(self.store.root)?,
            "clear_keys":clear.keys, "clear_bytes":clear.bytes,
            "clear_profiles":clear.affected, "clear_token":clear.token,
            "clear_reason":clear.reason
        }))
    }
}
