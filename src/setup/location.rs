//! An interrupted copy leaves the active store untouched. Commit its locator last.
use super::*;
use crate::storage::FILE_MANAGER;
use std::path::PathBuf;

const MARKER: &str = ".cuethread-store";
const MODEL_FOLDER: &str = "CueThread Models";
const MISSING: &str = "모델 폴더를 확인할 수 없습니다. 저장 장치를 연결하거나 CueThread 설정에서 ‘기본 위치 복원’을 누르세요.";

fn data() -> Result<PathBuf> {
    crate::storage::data_dir().ok_or_else(|| "사용자 데이터 경로를 찾을 수 없습니다.".into())
}

fn marker(root: &Path) -> Option<String> {
    let path = root.join(MARKER);
    if root.is_symlink() || path.is_symlink() {
        return None;
    }
    read_json(&path)["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn configured() -> Result<PathBuf> {
    let home = data()?;
    let path = home.join("model-location.json");
    if !path.try_exists().map_err(|_| MISSING)? {
        return Ok(home.join("LocalModels"));
    }
    let state = read_json(&path);
    if state["default"] == true {
        return Ok(home.join("LocalModels"));
    }
    let root = PathBuf::from(state["root"].as_str().ok_or(MISSING)?);
    if !root.is_absolute() || marker(&root).as_deref() != Some(state["id"].as_str().ok_or(MISSING)?)
    {
        return Err(MISSING.into());
    }
    Ok(root)
}

fn destination(parent: &str, home: &Path) -> Result<(PathBuf, Value)> {
    if parent.is_empty() {
        return Ok((home.join("LocalModels"), json!({"default":true})));
    }
    let base = Path::new(parent);
    if !base.is_absolute() || !base.is_dir() || base.is_symlink() || parent.starts_with(r"\\") {
        return Err("로컬 디스크의 폴더를 선택하세요.".into());
    }
    let root = if base.file_name().is_some_and(|s| s == MODEL_FOLDER) {
        base.to_owned()
    } else {
        base.join(MODEL_FOLDER)
    };
    if !root.exists() {
        crate::storage::private_dir()
            .create(&root)
            .map_err(|_| "모델 폴더를 만들 수 없습니다.")?;
        let id = format!("{}-{:?}", std::process::id(), std::time::SystemTime::now());
        models::atomic_write(&root.join(MARKER), json!({"id":id}).to_string().as_bytes())?;
    }
    let id = marker(&root).ok_or_else(|| {
        format!("이 위치에 ‘{MODEL_FOLDER}’가 이미 있습니다. {FILE_MANAGER}에서 확인하거나 다른 위치를 선택하세요.")
    })?;
    Ok((root.clone(), json!({"root":root,"id":id})))
}

pub(super) fn change(parent: &str, signal: &AtomicU64, context: Context) -> Result<()> {
    if std::env::var_os("CUETHREAD_MODEL_HOME").is_some()
        || std::env::var_os("CUETHREAD_SPEAKER_HOME").is_some()
    {
        return Err("환경 변수로 지정한 모델 위치는 설정에서 변경할 수 없습니다.".into());
    }
    let home = data()?;
    let _location_lock = lock_operation(&home)?;
    let source = configured();
    if let Ok(src) = &source
        && !parent.is_empty()
        && Path::new(parent).starts_with(src)
        && Path::new(parent) != src
    {
        return Err("현재 모델 폴더 밖의 위치를 선택하세요.".into());
    }
    let (target, locator) = destination(parent, &home)?;
    if source.as_ref().ok() == Some(&target) {
        return Ok(());
    }
    let _target_lock = lock_operation(&target)?;
    let mut state = setup_selection(&target).map_err(|_| "대상 폴더의 모델 설정을 확인하세요.")?;
    if target.join("pending.json").exists() {
        return Err("대상 폴더에 진행 중인 다운로드가 있습니다.".into());
    }
    let _source_lock;
    let scan = if let Ok(src) = source {
        if src.join("pending.json").exists() {
            return Err("다운로드를 마치거나 취소한 뒤 위치를 변경하세요.".into());
        }
        _source_lock = lock_operation(&src)?;
        let old = store::run(&src, "scan", "", || false, |_| {})?;
        let saved = setup_selection(&src)?;
        let active = active_id(&old, &saved);
        state = json!({"active":false,"previous":saved["previous"]});
        if !active.is_empty() {
            state["active"] = json!({"id":active});
        }
        store::run(
            &target,
            "import",
            src.to_str().ok_or(MISSING)?,
            || signal.load(Ordering::Acquire) != 0,
            |_| {},
        )?
    } else {
        // Never create the missing mount path or adopt another machine's selection.
        if !parent.is_empty() {
            state = json!({"active":false});
        }
        store::run(&target, "scan", "", || false, |_| {})?
    };
    let active = active_id(&scan, &state);
    if !active.is_empty() {
        store::run(&target, "verify", active, || false, |_| {})?;
        let mut candidate = Models::for_candidate(&target, &scan["paths"][active])?;
        benchmark::run(&mut candidate, context)?;
    } else if state["active"].is_object() {
        return Err("사용 중인 모델을 복사할 수 없습니다.".into());
    }
    if scan["speaker"]["installed"] == true {
        store::run(&target, "verify", "speaker", || false, |_| {})?;
        crate::speaker_engine::SpeakerEngine::open_at(target.clone())?
            .embed(&benchmark::pcm(&SAMPLE[..64000]))?;
    }
    if signal.load(Ordering::Acquire) != 0
        || (!parent.is_empty() && marker(&target).as_deref() != locator["id"].as_str())
    {
        return Err(MISSING.into());
    }
    if state.is_object() {
        models::atomic_write(&target.join("selection.json"), state.to_string().as_bytes())?;
    }
    models::atomic_write(
        &home.join("model-location.json"),
        locator.to_string().as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, process};

    #[test]
    fn first_run_switch_and_restore() {
        // Only the child sees the temporary account, even under parallel cargo test.
        let Some(sandbox) = env::var_os("CT_LOCATION_TEST_HOME") else {
            let root = env::temp_dir().join(format!("ct-location-{}", process::id()));
            fs::create_dir(&root).unwrap();
            let status = process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "setup::location::tests::first_run_switch_and_restore",
                ])
                .env("CT_LOCATION_TEST_HOME", &root)
                .env("HOME", &root)
                .env("LOCALAPPDATA", &root)
                .env("XDG_DATA_HOME", &root)
                .env_remove("CUETHREAD_MODEL_HOME")
                .env_remove("CUETHREAD_SPEAKER_HOME")
                .status()
                .unwrap();
            let restored = root.join("detached").join(MARKER).is_file();
            fs::remove_dir_all(root).unwrap();
            assert!(status.success() && restored);
            return;
        };
        let sandbox = PathBuf::from(sandbox);
        let home = data().unwrap();
        assert!(home.starts_with(&sandbox) && !home.exists());
        let default = home.join("LocalModels");
        let parent = sandbox.join("외장 디스크");
        let store = parent.join("CueThread Models");
        let signal = AtomicU64::new(0);
        fs::create_dir(&parent).unwrap();
        assert_eq!(configured().unwrap(), default);
        assert!(!default.exists());

        // A same-named user directory must never be adopted or modified.
        fs::create_dir(&store).unwrap();
        let conflict = change(parent.to_str().unwrap(), &signal, Context::default()).unwrap_err();
        assert!(conflict.contains(FILE_MANAGER) && conflict.contains("CueThread Models"));
        fs::remove_dir(&store).unwrap();
        assert!(!home.join("model-location.json").exists());

        change(parent.to_str().unwrap(), &signal, Context::default()).unwrap();
        assert_eq!(configured().unwrap(), store);
        assert_eq!(setup_selection(&store).unwrap()["active"], false);
        let id = marker(&store).unwrap();
        let unrelated = store.join("notes.txt");
        fs::write(&unrelated, b"keep").unwrap();
        let pending = store.join("pending.json");
        fs::write(&pending, br#"{"id":"light","action":"download"}"#).unwrap();
        assert!(change("", &signal, Context::default()).is_err());
        assert_eq!(configured().unwrap(), store);
        assert_eq!(read_json(&pending)["id"], "light");
        fs::remove_file(pending).unwrap();

        change("", &signal, Context::default()).unwrap();
        assert_eq!(configured().unwrap(), default);
        assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
        assert!(!default.join("notes.txt").exists());
        change(store.to_str().unwrap(), &signal, Context::default()).unwrap();
        assert_eq!(configured().unwrap(), store);
        assert_eq!(marker(&store).unwrap(), id);

        // A replacement volume at the same path cannot impersonate the old store.
        fs::rename(&store, sandbox.join("detached")).unwrap();
        assert!(configured().unwrap_err().contains("기본 위치 복원"));
        fs::create_dir(&store).unwrap();
        fs::write(store.join(MARKER), br#"{"id":"other"}"#).unwrap();
        assert!(configured().is_err());
        change("", &signal, Context::default()).unwrap();
        assert_eq!(configured().unwrap(), default);
        assert_eq!(marker(&store).as_deref(), Some("other"));
        assert!(!store.join("selection.json").exists());
    }
}
