//! Interrupted downloads belong to components, even when several pairs can resume them.
use std::{collections::BTreeMap, path::PathBuf};

use serde_json::{Value, json};

use super::{Result, STALE, Store, check, files, tokens::token};

#[derive(Default)]
pub(super) struct Partials {
    bytes: BTreeMap<String, u64>,
    files: Vec<(PathBuf, files::Info)>,
}

impl Partials {
    pub fn bytes(&self, key: &str) -> u64 {
        self.bytes.get(key).copied().unwrap_or_default()
    }

    fn token(&self) -> Result<String> {
        token(("partial", &self.files))
    }

    pub fn preview(&self) -> Result<Value> {
        if self.files.is_empty() {
            return Ok(Value::Null);
        }
        Ok(json!({
            "keys": self.bytes.keys().collect::<Vec<_>>(),
            "bytes": self.bytes.values().sum::<u64>(),
            "token": self.token()?,
        }))
    }
}

impl Store<'_> {
    pub(super) fn partials(&self) -> Result<Partials> {
        let mut plan = Partials::default();
        if !files::directory(&self.root.join("partial"))? {
            return Ok(plan);
        }
        for (key, part) in &self.catalog.parts {
            let folder = self.partial(key);
            if !files::directory(&folder)? {
                continue;
            }
            for entry in &part.files {
                let path = folder.join(&entry.path);
                if let Some(info) = files::info(&path)?
                    && (1..=entry.size).contains(&info.size)
                {
                    *plan.bytes.entry(key.clone()).or_default() += info.size;
                    plan.files.push((path, info));
                }
            }
        }
        Ok(plan)
    }

    pub(super) fn clear_partials(&self, token: &str) -> Result<()> {
        check(
            !files::present(&self.root.join("pending.json"))?,
            "기존 다운로드를 마치거나 취소하세요.",
        )?;
        let plan = self.partials()?;
        check(!plan.files.is_empty() && plan.token()? == token, STALE)?;
        for key in plan.bytes.keys() {
            check(
                !files::present(&self.backup(key))?,
                "모델 복구를 마친 뒤 다시 시도하세요.",
            )?;
        }
        // Leave unrelated files alone. Never touch an installed component or its receipt.
        for (path, before) in plan.files {
            check(files::info(&path)?.as_ref() == Some(&before), STALE)?;
            std::fs::remove_file(path)?;
        }
        Ok(())
    }
}
