//! A file selection can cross preset boundaries or refer to a component
//! without any complete preset. Keep its confirmation separate from v2.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{BAD_SELECTION, LEGACY_READ_ONLY, Plan, Result, View, catalog, files, token};
use crate::STALE;

#[derive(Serialize, Deserialize)]
pub(super) struct ComponentRemoval {
    revision: String,
    components: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
struct Item {
    key: String,
    bytes: u64,
    affected: Vec<String>,
    reason: String,
}

/// Preview a strictly ascending, nonempty list of component IDs from a
/// scan's `component_removal` object. No filesystem or network access.
pub fn preview_model_removal(inventory: &Value, keys: &[String]) -> Option<Value> {
    let plan = ComponentRemoval::deserialize(inventory).ok()?.plan(keys)?;
    Some(json!({
        "keys":plan.keys, "bytes":plan.bytes, "affected":plan.affected, "token":plan.token
    }))
}

impl ComponentRemoval {
    fn plan(&self, keys: &[String]) -> Option<Plan> {
        if !catalog::digest(&self.revision, 64)
            || keys.is_empty()
            || !keys.iter().is_sorted_by(|a, b| a < b)
        {
            return None;
        }
        let mut items = BTreeMap::new();
        for item in &self.components {
            if !catalog::name(&item.key) || items.insert(&item.key, item).is_some() {
                return None;
            }
        }
        let mut bytes = 0u64;
        let mut affected = BTreeSet::new();
        for key in keys {
            let item = items.get(key)?;
            if !item.reason.is_empty() || item.bytes == 0 {
                return None;
            }
            bytes = bytes.checked_add(item.bytes)?;
            for id in &item.affected {
                if !catalog::name(id) || id == "speaker" || key == "speaker" {
                    return None;
                }
                affected.insert(id.clone());
            }
        }
        Some(Plan {
            token: token(("remove_components", &self.revision, keys, bytes, &affected)).ok()?,
            keys: keys.to_vec(),
            bytes,
            affected: affected.into_iter().collect(),
            reason: "",
        })
    }
}

impl View<'_> {
    pub(crate) fn component_plan(&self, keys: &[String]) -> Result<Plan> {
        self.component_removal()?.plan(keys).ok_or(STALE.into())
    }

    pub(super) fn component_removal(&self) -> Result<ComponentRemoval> {
        // A bad receipt blocks only the components whose removal would
        // unlink it. Include identities, even if ownership did not change.
        let selection = self.selection.as_ref().map(|s| &s.state);
        let selection_file = files::info(&self.store.root.join("selection.json")).ok();
        let mut receipts = BTreeMap::new();
        for p in &self.store.catalog.profiles {
            if !p.speaker() && p.keys.iter().any(|k| self.location(k).is_some()) {
                receipts.insert(&p.id, files::info(&self.store.receipt(&p.id)).ok());
            }
        }
        let mut components = Vec::new();
        let mut stamp = Vec::new();
        for (&key, component) in &self.components {
            let Some(loc) = &component.location else {
                continue;
            };
            let part = &self.store.catalog.parts[key];
            let pins: Vec<_> = part.files.iter().map(|e| (&e.path, &e.sha256)).collect();
            stamp.push((key, loc, pins));
            let plan = self.plan(vec![key.to_owned()], Some("speaker"));
            let reason = if self.selected_for_removal(key == "speaker").is_none()
                || selection_file.is_none()
                || plan.affected.iter().any(|id| receipts[id].is_none())
            {
                BAD_SELECTION
            } else if !loc.deletable {
                LEGACY_READ_ONLY
            } else {
                component.issue
            };
            components.push(Item {
                key: key.to_owned(),
                bytes: plan.bytes,
                affected: plan.affected,
                reason: reason.into(),
            });
        }
        let revision = token((&components, stamp, selection, selection_file, receipts))?;
        Ok(ComponentRemoval {
            revision,
            components,
        })
    }
}
