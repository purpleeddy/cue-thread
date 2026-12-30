//! A transfer owns one fixed record. Its ID is only ever a catalog lookup key.
use super::*;

const OCCUPIED: &str = "기존 다운로드를 마치거나 취소하세요.";
const CHANGED: &str = "다운로드 기록이 바뀌었습니다. 다시 확인하세요.";
pub(super) const UNAVAILABLE: &str =
    "이 모델은 현재 이어받을 수 없습니다. 다운로드를 취소하고 다른 모델을 선택하세요.";

struct Record {
    data: Value,
    token: String,
    bytes: Vec<u8>,
}

impl Record {
    fn read(root: &Path) -> Result<Option<Self>> {
        let Some((bytes, token)) = cue_model_store::read_pending(root)? else {
            return Ok(None);
        };
        let data = if bytes.len() < 32_000 {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        Ok(Some(Self { data, token, bytes }))
    }

    fn intent(&self) -> Option<(&str, &'static str)> {
        let id = self.data["id"].as_str()?;
        let action = match self.data.get("action") {
            Some(a) if a == "trial" => "trial",
            Some(a) if a == "download" => "download",
            Some(a) if a == "install" => "install",
            None => "install", // Legacy records predate download-only mode.
            _ => return None,
        };
        (crate::catalog::allows(action, id)
            && self
                .data
                .get("include_speaker")
                .is_none_or(Value::is_boolean))
        .then_some((id, action))
    }

    fn includes_speaker(&self) -> bool {
        self.data["action"] == "install" && self.data["include_speaker"] == true
    }
}

pub(super) fn job(root: &Path) -> Value {
    match Record::read(root) {
        Ok(None) => json!({"stage":"idle"}),
        Ok(Some(record)) => match record.intent() {
            Some((id, action)) => json!({"id":id,"action":action,"stage":"paused",
                "include_speaker":record.includes_speaker(),
                "message":"중단된 설치를 이어받을 수 있습니다."}),
            None => json!({"stage":"paused","action":"orphan","dismiss_token":record.token,
                "message":"다운로드 정보를 확인할 수 없습니다. 기록을 지워도 설치한 모델과 이미 받은 파일은 유지됩니다."}),
        },
        Err(message) => json!({"stage":"error","message":message}),
    }
}

// All mutations below are made under the store operation lock.
fn remove(root: &Path) -> Result<()> {
    fs::remove_file(root.join("pending.json")).map_err(|_| "다운로드 상태를 확인하세요.".into())
}

pub(super) fn dismiss(root: &Path, token: &str) -> Result<()> {
    let record = Record::read(root)?.ok_or(CHANGED)?;
    if record.intent().is_some() || record.token != token {
        return Err(CHANGED.into());
    }
    remove(root)
}

pub(super) fn resume(root: &Path, id: &str, action: &str) -> Result<bool> {
    let record = Record::read(root)?;
    let Some(saved) = record.filter(|r| r.intent() == Some((id, action))) else {
        return Err("이어받을 모델을 다시 확인하세요.".into());
    };
    Ok(saved.includes_speaker())
}

pub(super) fn check_cancel(root: &Path, id: &str, staged: bool) -> Result<()> {
    if let Some(record) = Record::read(root)?
        && record
            .intent()
            .is_none_or(|(owner, action)| owner != id || (staged && action != "download"))
    {
        return Err(OCCUPIED.into());
    }
    Ok(())
}

pub(super) fn release(root: &Path, id: &str) -> Result<()> {
    if let Some(record) = Record::read(root)?
        && record.intent().is_some_and(|(owner, _)| owner == id)
    {
        remove(root)?;
    }
    Ok(())
}

pub(super) struct Reservation<'a> {
    root: &'a Path,
    previous: Option<Vec<u8>>,
    token: String,
}

impl<'a> Reservation<'a> {
    pub(super) fn claim(root: &'a Path, id: &str, action: &str, speaker: bool) -> Result<Self> {
        let prior = Record::read(root)?;
        if prior
            .as_ref()
            .is_some_and(|r| r.intent() != Some((id, action)) || r.includes_speaker() != speaker)
        {
            return Err(OCCUPIED.into());
        }
        if !cue_model_store::can_fetch(crate::catalog::catalog()?, id) {
            return Err(UNAVAILABLE.into());
        }
        let mut saved = json!({"id":id,"action":action});
        if speaker {
            saved["include_speaker"] = true.into();
        }
        let previous = prior.map(|record| record.bytes);
        let bytes = saved.to_string().into_bytes();
        if previous.as_ref() != Some(&bytes) {
            models::atomic_write(&root.join("pending.json"), &bytes)?;
        }
        let token = Record::read(root)?
            .filter(|r| r.bytes == bytes)
            .ok_or(CHANGED)?
            .token;
        Ok(Self {
            root,
            previous,
            token,
        })
    }

    // Replace the exact first-install reservation in one write. A restart
    // must see either the original pair (requiring its checks) or the speaker.
    pub(super) fn handoff_speaker(&self, id: &str) -> Result<()> {
        let current = Record::read(self.root)?.ok_or(CHANGED)?;
        if current.token != self.token
            || current.intent() != Some((id, "install"))
            || !current.includes_speaker()
        {
            return Err(CHANGED.into());
        }
        models::atomic_write(
            &self.root.join("pending.json"),
            json!({"id":"speaker","action":"install"})
                .to_string()
                .as_bytes(),
        )
    }

    // A worker that rejected the catalog snapshot never started a transfer.
    // Undo only this reservation before a recovery scan can fail the same way.
    pub(super) fn check<T>(&self, result: &Result<T>) -> Result<()> {
        if matches!(result, Err(e) if e == store::SNAPSHOT_CHANGED) {
            if let Some(current) = Record::read(self.root)?
                && current.token == self.token
            {
                match &self.previous {
                    Some(bytes) if *bytes != current.bytes => {
                        models::atomic_write(&self.root.join("pending.json"), bytes)?;
                    }
                    None => remove(self.root)?,
                    _ => (),
                }
            }
            return Err(store::SNAPSHOT_CHANGED.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Stop all test transfers before any network access.
    fn run(root: &Path, id: &str, action: &str, confirmation: Option<&str>) -> Result<Value> {
        let (events, _) = mpsc::channel();
        Task {
            id,
            confirmation,
            events: &events,
            context: Context::default(),
            signal: Arc::new(AtomicU64::new(PAUSE)),
        }
        .run_on_test_pc(root, action)
    }

    #[test]
    fn explicit_recovery_keeps_models_partial_files_and_selection() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join("pending.json");
        let speaker = &crate::catalog::catalog().unwrap()["components"]["speaker"]["files"][0];
        let files = ["components/speaker", "partial/speaker"].map(|folder| {
            let dir = root.join(folder);
            fs::create_dir_all(&dir).unwrap();
            let model = dir.join(speaker["path"].as_str().unwrap());
            fs::write(&model, b"retain").unwrap();
            model
        });
        let selection = root.join("selection.json");
        let state = br#"{"active":false,"legacy":true}"#;
        fs::write(&selection, state).unwrap();
        for damaged in [
            r#"{"action":"download","id":"retired_profile"}"#,
            r#"{"id":"../../selection.json"}"#,
            r#"{"id":"light","action":"invalid"}"#,
            "{",
            "",
        ] {
            fs::write(&path, damaged).unwrap();
            let job = run(root, "", "scan", None).unwrap()["job"].clone();
            assert_eq!(job["stage"], "paused");
            assert_eq!(job["action"], "orphan");
            assert!(job.get("id").is_none());
            let token = job["dismiss_token"].as_str().unwrap();
            assert!(crate::catalog::is_confirmation_token(token));
            assert!(run(root, "speaker", "cancel", None).is_err());
            assert!(run(root, "light", "install", None).is_err());
            assert!(run(root, "", "dismiss_pending", None).is_err());
            assert!(run(root, "../selection.json", "dismiss_pending", Some(token)).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
            let done = run(root, "", "dismiss_pending", Some(token)).unwrap();
            assert_eq!(done["job"]["stage"], "idle");
            assert!(!path.exists());
            assert_eq!(fs::read(&selection).unwrap(), state);
            for file in &files {
                assert_eq!(fs::read(file).unwrap(), b"retain");
            }
        }
        let installed = run(root, "light", "install", None).unwrap();
        assert_eq!(installed["job"]["stage"], "paused");
        assert_eq!(read_json(&path)["id"], "light");
        run(root, "light", "cancel", None).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn dismissal_rechecks_lock_identity_contents_and_known_intent() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join("pending.json");
        fs::write(&path, "bad").unwrap();
        let first = Record::read(root).unwrap().unwrap();
        let dismiss = |token: &str| run(root, "", "dismiss_pending", Some(token));
        let lock = lock_operation(root).unwrap();
        assert!(dismiss(&first.token).is_err());
        drop(lock);
        models::atomic_write(&path, b"bad").unwrap();
        assert!(dismiss(&first.token).is_err());
        let second = Record::read(root).unwrap().unwrap();
        fs::write(&path, "new").unwrap();
        assert!(dismiss(&second.token).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"new");
        for valid in [r#"{"id":"light"}"#, r#"{"id":"light","action":"trial"}"#] {
            fs::write(&path, valid).unwrap();
            let token = Record::read(root).unwrap().unwrap().token;
            assert!(dismiss(&token).is_err());
            assert!(job(root).get("dismiss_token").is_none());
            assert_eq!(fs::read_to_string(&path).unwrap(), valid);
            assert!(check_cancel(root, "light", true).is_err());
        }
    }

    #[test]
    fn directories_and_links_never_get_a_token_or_allow_writes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join("pending.json");
        let outside = root.join("outside");
        fs::write(&outside, "retain").unwrap();
        let check = || {
            assert!(job(root).get("dismiss_token").is_none());
            assert!(run(root, "", "dismiss_pending", Some(&"a".repeat(64))).is_err());
            assert!(Reservation::claim(root, "light", "download", false).is_err());
            assert_eq!(fs::read(&outside).unwrap(), b"retain");
            assert!(fs::symlink_metadata(&path).is_ok());
        };
        fs::create_dir(&path).unwrap();
        check();
        fs::remove_dir(&path).unwrap();
        fs::hard_link(&outside, &path).unwrap();
        check();
        #[cfg(unix)]
        {
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&outside, &path).unwrap();
            check();
            fs::remove_file(&outside).unwrap();
            assert!(Record::read(root).is_err());
        }
    }

    #[test]
    fn speaker_handoff_survives_restart_and_rejects_replaced_reservations() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let path = root.join("pending.json");
        {
            let _lock = lock_operation(root).unwrap();
            let claim = || Reservation::claim(root, "light", "install", true).unwrap();
            let original = claim();
            assert!(Reservation::claim(root, "light", "install", false).is_err());
            assert!(original.handoff_speaker("balanced").is_err());
            models::atomic_write(&path, &fs::read(&path).unwrap()).unwrap();
            assert!(original.handoff_speaker("light").is_err());
            assert!(resume(root, "light", "install").unwrap());
            claim().handoff_speaker("light").unwrap();
            // Crash before the speaker worker claims its transfer.
        }
        let job = run(root, "", "scan", None).unwrap()["job"].clone();
        assert_eq!(job["stage"], "paused");
        assert_eq!(job["id"], "speaker");
        assert_eq!(job["action"], "install");
        assert!(resume(root, "light", "install").is_err());
        assert!(!root.join("selection.json").exists());
        run(root, "speaker", "cancel", None).unwrap();
        assert!(!path.exists());
        assert!(!root.join("selection.json").exists());
    }

    #[test]
    fn mismatched_worker_rolls_back_only_its_own_reservation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let _lock = lock_operation(root).unwrap();
        let path = root.join("pending.json");
        let mismatch = Err::<(), String>(store::SNAPSHOT_CHANGED.into());
        for action in ["install", "trial", "download"] {
            let start = || Reservation::claim(root, "light", action, false).unwrap();
            assert_eq!(start().check(&mismatch), mismatch);
            assert!(!path.exists());
            let prior = format!(r#"{{"id":"light", "action":"{action}"}}"#);
            fs::write(&path, &prior).unwrap();
            assert_eq!(start().check(&mismatch), mismatch);
            assert_eq!(fs::read_to_string(&path).unwrap(), prior);
            let started = start();
            fs::write(&path, r#"{"id":"balanced"}"#).unwrap();
            assert_eq!(started.check(&mismatch), mismatch);
            assert_eq!(read_json(&path)["id"], "balanced");
            fs::remove_file(&path).unwrap();
        }
        let mut catalog = crate::catalog::catalog().unwrap().clone();
        let profile = &mut catalog["profiles"][0];
        let id = profile["id"].as_str().unwrap().to_owned();
        profile["approved_until"] = 0.into();
        assert!(!cue_model_store::can_fetch(&catalog, &id));
    }
}
