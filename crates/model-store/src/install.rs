//! Stage all missing components before publication. If a repair is interrupted,
//! only a writer holding the store lock may recover the previous directory.
use std::{fs, io, path::Path};

use serde_json::json;

use super::{
    BAD_SELECTION, CHANGED, Error, INVALID, PRE_RECEIPT, Profile, RESERVE, Result, Store, View,
    check, files, inventory::Location, transfer::Meter,
};

const INCOMPLETE: &str = "대상 위치에 불완전한 모델이 있습니다. 다른 폴더를 선택하세요.";
const OTHER_FILES: &str =
    "모델 폴더에 다른 파일이 있습니다. 모델과 무관한 파일을 다른 위치로 옮긴 뒤 다시 시도하세요.";

impl Store<'_> {
    pub(super) fn pin_selection(&self, trial: bool) -> Result<()> {
        self.pin_before_repair(&View::read(self)?, trial, |_| true)
    }

    // A missing selection can start resolving as soon as a shared component
    // appears, even if a different pair was requested. Pin the effective
    // choice under the store lock before that first visible change.
    fn pin_before_repair(
        &self,
        view: &View<'_>,
        trial: bool,
        restoring: impl Fn(&str) -> bool,
    ) -> Result<()> {
        let selection = view.selection.as_ref().ok_or(BAD_SELECTION)?;
        let state = &selection.state;
        if let Some(effective) = selection.fallback() {
            // A trial may neither rewrite selection metadata nor revive an
            // unavailable selection by repairing one of its shared components.
            check(!trial, "이전 모델 선택을 확인한 뒤 다시 시도하세요.")?;
            // Leave unrelated or incomplete repairs alone. Only a selection
            // ahead of the current fallback can take its place.
            let revives = ["active", "previous"]
                .into_iter()
                .filter_map(|field| state[field]["id"].as_str())
                .take_while(|id| *id != selection.active)
                .filter_map(|id| self.catalog.profile(id).ok())
                .any(|p| {
                    !p.speaker()
                        && p.keys
                            .iter()
                            .all(|k| view.location(k).is_some() || restoring(k))
                });
            if !revives {
                return Ok(());
            }
            let mut state = state.clone();
            state["active"] = effective;
            files::atomic_json(&self.root.join("selection.json"), &state)?;
        }
        Ok(())
    }

    fn verify_component(&self, key: &str, loc: &Location) -> Result<()> {
        self.verifying("모델 무결성 확인 중")?;
        for entry in &self.catalog.parts[key].files {
            if let Err(error) = files::verify_file(&loc.path.join(&entry.path), entry) {
                if matches!(error, Error::Size | Error::Hash) {
                    files::atomic_json(&self.marker(key, loc.legacy), &json!(true))?;
                }
                return Err(error);
            }
        }
        Ok(())
    }

    pub(super) fn verify_or_cancel(&self, profile: &Profile, cancel: bool) -> Result<()> {
        for key in &profile.keys {
            self.recover(key)?;
        }
        for key in &profile.keys {
            if cancel {
                let partial = self.partial(key);
                if files::directory(&partial)? {
                    self.cleanup(key, &partial)?;
                }
            } else {
                let loc = self
                    .location(key)?
                    .ok_or("모델 파일을 찾을 수 없습니다. 모델을 다시 설치하세요.")?;
                self.verify_component(key, &loc)?;
            }
        }
        Ok(())
    }

    fn check_managed(&self, key: &str, folder: &Path) -> Result<()> {
        check(self.has_expected_files(key, folder, false)?, OTHER_FILES)?;
        for entry in &self.catalog.parts[key].files {
            files::info(&folder.join(&entry.path))?;
        }
        Ok(())
    }

    fn cleanup(&self, key: &str, folder: &Path) -> Result<()> {
        self.check_managed(key, folder)?;
        for entry in &self.catalog.parts[key].files {
            files::unlink(&folder.join(&entry.path))?;
        }
        fs::remove_dir(folder)?;
        Ok(())
    }

    // Hashing a second, multi-gigabyte component leaves plenty of time for
    // an earlier file to change. Recheck identities before publishing any.
    fn check_verified(&self, key: &str, folder: &Path, verified: &[files::Info]) -> Result<()> {
        let entries = &self.catalog.parts[key].files;
        check(
            files::directory(folder)?
                && self.has_expected_files(key, folder, true)?
                && entries.len() == verified.len(),
            CHANGED,
        )?;
        for (entry, expected) in entries.iter().zip(verified) {
            check(
                files::info(&folder.join(&entry.path))?.as_ref() == Some(expected),
                CHANGED,
            )?;
        }
        Ok(())
    }

    fn recover(&self, key: &str) -> Result<()> {
        let backup = self.backup(key);
        if !files::directory(&backup)? {
            return Ok(());
        }
        let target = self.target(key);
        if files::directory(&target)? {
            if !files::present(&self.marker(key, false))? {
                // Publication committed, but backup cleanup was interrupted.
                return self.cleanup(key, &backup);
            }
            // Keep a replacement that has yet to commit for re-verification.
            let partial = self.partial(key);
            self.check_managed(key, &target)?;
            self.check_managed(key, &backup)?;
            if files::directory(&partial)? {
                // Older background jobs could stage a second copy here. Only
                // discard that cache if the replacement is still complete.
                files::info(&self.marker(key, false))?.ok_or(CHANGED)?;
                for entry in &self.catalog.parts[key].files {
                    check(
                        files::size(&target.join(&entry.path))? == entry.size,
                        CHANGED,
                    )?;
                }
                self.cleanup(key, &partial)?;
            }
            files::mkdir(&self.root.join("partial"))?;
            fs::rename(&target, partial)?;
        }
        // A verify or cancel can also restore a previously hidden model.
        if key != "speaker" && !files::present(&self.marker(key, false))? {
            self.pin_before_repair(&View::read(self)?, false, |k| k == key)?;
        }
        fs::rename(backup, target)?;
        Ok(())
    }

    fn publish(&self, key: &str) -> Result<()> {
        let target = self.target(key);
        let backup = self.backup(key);
        let partial = self.partial(key);
        let marker = self.marker(key, false);
        files::mkdir(&self.root.join("components"))?;
        check(
            files::directory(&partial)? && !files::present(&backup)?,
            INVALID,
        )?;
        if !files::directory(&target)? {
            files::unlink(&marker)?;
            fs::rename(partial, target)?;
            return Ok(());
        }
        self.check_managed(key, &target)?;
        fs::rename(&target, &backup)?;
        let result = fs::rename(partial, &target)
            .map_err(Error::from)
            .and_then(|_| files::unlink(&marker));
        if let Err(error) = result {
            self.recover(key)?;
            return Err(error);
        }
        self.cleanup(key, &backup)
    }

    pub(super) fn install(&self, profile: &Profile, stage: bool) -> Result<()> {
        for key in &profile.keys {
            if stage {
                // A foreground writer must move this replacement back to
                // partial. Do not occupy its path or change published files.
                check(
                    !(files::directory(&self.backup(key))?
                        && files::directory(&self.target(key))?
                        && files::present(&self.marker(key, false))?),
                    "모델 복구가 중단되었습니다. 앱에서 모델 설치를 다시 시작하세요.",
                )?;
            } else {
                self.recover(key)?;
            }
        }
        let view = View::read(self)?;
        let sizes = view.sizes(profile);
        check(
            (self.context.free)(self.root)? >= sizes.required(stage)?,
            "저장 공간이 부족합니다. 여유 공간을 확보한 뒤 설치를 다시 시도하세요.",
        )?;
        let mut meter = Meter::new(&sizes);
        let mut staged = Vec::new();
        for key in &profile.keys {
            if let Some(loc) = view.location(key) {
                if !stage {
                    self.verify_component(key, loc)?;
                }
                continue;
            }
            let partial = self.partial(key);
            files::mkdir(&partial)?;
            let mut verified = Vec::new();
            for entry in &self.catalog.parts[key].files {
                if let Some(info) = self.download(
                    &partial.join(&entry.path),
                    entry,
                    profile,
                    stage,
                    &mut meter,
                )? {
                    verified.push(info);
                }
            }
            check(self.has_expected_files(key, &partial, true)?, OTHER_FILES)?;
            staged.push((key, verified));
        }
        if stage {
            return Ok(());
        }
        let current = Store::open(self.root, self.catalog, self.context)?;
        for key in &profile.keys {
            check(
                current.location(key)?.as_ref() == view.location(key),
                CHANGED,
            )?;
        }
        for (key, verified) in &staged {
            self.check_verified(key, &self.partial(key), verified)?;
        }
        if !profile.speaker() {
            // The app can commit a new default only after checking the pair.
            // A paused transfer or failed verification has published nothing.
            if !staged.is_empty() {
                self.pin_before_repair(&view, false, |k| profile.keys.iter().any(|key| key == k))?;
            }
            self.preserve_ownership(&view, profile)?;
        }
        for (key, _) in staged {
            self.publish(key)?;
        }
        if !profile.speaker() {
            files::atomic_json(&self.receipt(&profile.id), &json!(true))?;
        }
        Ok(())
    }

    // A new receipt for a shared translator must not make an older, explicitly
    // installed pair look like a combination inferred from the remaining files.
    fn preserve_ownership(&self, view: &View<'_>, profile: &Profile) -> Result<()> {
        for old in PRE_RECEIPT {
            if old != profile.id
                && view.owned.contains(old)
                && self.catalog.profile(old)?.keys[1] == profile.keys[1]
                && !files::present(&self.receipt(old))?
            {
                files::atomic_json(&self.receipt(old), &json!(true))?;
            }
        }
        Ok(())
    }

    fn copy_component(
        &self,
        key: &str,
        origin: &Path,
        staged: &Path,
        check_selection: bool,
    ) -> Result<()> {
        let target = self.target(key);
        check(!files::present(&target)?, INCOMPLETE)?;
        let mut verified = Vec::new();
        for entry in &self.catalog.parts[key].files {
            let source = origin.join(&entry.path);
            check(files::size(&source)? == entry.size, INVALID)?;
            let copied = staged.join(&entry.path);
            let mut input = files::reader(&source)?;
            let mut output = files::writer(&copied, true)?;
            io::copy(&mut input, &mut output)?;
            output.sync_all()?;
            drop(output);
            verified.push(files::verify_file(&copied, entry)?);
        }
        self.check_verified(key, staged, &verified)?;
        check(!files::present(&target)?, INCOMPLETE)?;
        if check_selection {
            // A prior copy in this move may already supply half the pair.
            self.pin_before_repair(&View::read(self)?, false, |k| k == key)?;
        }
        files::unlink(&self.marker(key, false))?;
        fs::rename(staged, target)?;
        Ok(())
    }

    pub(super) fn import(&self, source: &Store<'_>) -> Result<()> {
        // Copy only pinned artifacts. A source may contain metadata, private
        // notes and a legacy runtime, all of which stay at the old location.
        let view = View::read(source)?;
        let destination = View::read(self)?;
        let mut jobs = Vec::new();
        let mut required = RESERVE;
        for (key, part) in &self.catalog.parts {
            if let Some(loc) = destination.location(key) {
                for entry in &part.files {
                    files::verify_file(&loc.path.join(&entry.path), entry)?;
                }
            } else if let Some(loc) = view.location(key) {
                let staged = self
                    .root
                    .join(format!(".copy-{key}-{}", part.files[0].sha256));
                check(!files::present(&self.target(key))?, INCOMPLETE)?;
                required += part.bytes();
                jobs.push((key, &loc.path, staged));
            }
        }
        for (key, _, staged) in &jobs {
            if files::directory(staged)? {
                self.cleanup(key, staged)?;
            }
        }
        check(
            (self.context.free)(self.root)? >= required,
            "대상 저장 장치의 여유 공간이 부족합니다.",
        )?;
        files::mkdir(&self.root.join("components"))?;
        let check_selection = destination
            .selection
            .as_ref()
            .ok_or(BAD_SELECTION)?
            .fallback()
            .is_some();
        for (key, origin, staged) in jobs {
            files::create_dir(&staged)?;
            if let Err(error) = self.copy_component(key, origin, &staged, check_selection) {
                if files::directory(&staged)? {
                    self.cleanup(key, &staged)?;
                }
                return Err(error);
            }
        }
        for id in view.owned {
            self.preserve_ownership(&destination, self.catalog.profile(id)?)?;
            files::atomic_json(&self.receipt(id), &json!(true))?;
        }
        Ok(())
    }
}
