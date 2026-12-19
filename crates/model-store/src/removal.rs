//! Destructive actions are bound to a metadata preview. Recompute under
//! the writer lock, verify every hash, then recheck before deselection.
use std::fs;

use serde_json::json;

use super::{Profile, Result, STALE, Store, View, check, files, inventory::Plan};

impl Store<'_> {
    pub(super) fn remove(
        &self,
        profile: &Profile,
        current: bool,
        token: &str,
        protected: &[&str],
    ) -> Result<()> {
        let view = View::read(self)?;
        let plan = view.removal(profile, &[])?;
        check(!token.is_empty() && token == plan.token, STALE)?;
        let selection = view.selection.as_ref().ok_or(STALE)?;
        check(
            current == (profile.id == selection.active),
            "현재 모델이 변경되었습니다. 다시 확인하세요.",
        )?;
        check(
            view.removal(profile, protected)?.keys == plan.keys,
            "기존 설치 또는 사용 중인 공유 모델은 삭제할 수 없습니다.",
        )?;
        self.delete(&view, plan, Some(profile))
    }

    pub(super) fn clear(&self, token: &str) -> Result<()> {
        let view = View::read(self)?;
        let plan = view.clear_plan()?;
        check(!token.is_empty() && token == plan.token, STALE)?;
        self.delete(&view, plan, None)
    }

    fn delete(&self, view: &View<'_>, plan: Plan, individual: Option<&Profile>) -> Result<()> {
        self.verifying("삭제할 모델 파일 확인 중")?;
        for key in &plan.keys {
            let loc = view.location(key).ok_or(STALE)?;
            check(
                loc.deletable && (!loc.legacy || individual.is_some()),
                STALE,
            )?;
            for entry in &self.catalog.parts[key].files {
                files::verify_file(&loc.path.join(&entry.path), entry)?;
            }
        }
        // Reopen even the legacy manifests and parent directories. An exchange
        // of an equal-size file, change in sharing or new folder entry aborts.
        let store = Store::open(self.root, self.catalog, self.context)?;
        let now = View::read(&store)?;
        let confirmed = match individual {
            Some(profile) => now.removal(profile, &[])?,
            None => now.clear_plan()?,
        };
        check(plan.token == confirmed.token, STALE)?;
        for key in &plan.keys {
            check(now.location(key) == view.location(key), STALE)?;
        }
        let receipts = individual
            .map(|p| vec![p.id.clone()])
            .unwrap_or(plan.affected);
        for id in &receipts {
            files::info(&self.receipt(id))?;
        }
        let selection = now.selection.ok_or(STALE)?;
        let mut state = selection.state;
        let current = receipts.contains(&selection.active);
        let previous = selection
            .previous
            .as_ref()
            .is_some_and(|p| receipts.contains(p));
        if current || previous {
            if current {
                // Commit an explicit deselection first so an interruption
                // cannot silently switch to another installed profile.
                state["active"] = json!(false);
            }
            if previous {
                state.as_object_mut().ok_or(STALE)?.remove("previous");
            }
            files::atomic_json(&self.root.join("selection.json"), &state)?;
        }
        for key in &plan.keys {
            let loc = view.location(key).ok_or(STALE)?;
            check(store.location(key)?.as_ref() == Some(loc), STALE)?;
            for entry in &self.catalog.parts[key].files {
                fs::remove_file(loc.path.join(&entry.path))?;
            }
            if !loc.legacy {
                fs::remove_dir(&loc.path)?;
            }
        }
        for id in receipts {
            files::unlink(&self.receipt(&id))?;
        }
        Ok(())
    }
}
