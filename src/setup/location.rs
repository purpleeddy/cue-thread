//! An interrupted copy leaves the active store untouched. Commit its locator last.
use super::*;
use crate::storage::FILE_MANAGER;
use std::path::PathBuf;

const MARKER: &str = ".cuethread-store";
const MODEL_FOLDER: &str = "CueThread Models";
const MISSING: &str = "모델 폴더를 확인할 수 없습니다. 저장 장치를 연결하거나 CueThread 설정에서 ‘기본 위치 복원’을 누르세요.";
const REVIEW: &str = "샘플 번역을 확인하지 못했습니다. 다시 검사해 주세요.";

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

// A failed source must be repaired in its own store. Only the destination
// gets a new sample during the move.
fn check_source(previous: &Value) -> Result<()> {
    if previous["needs_review"] == true {
        return Err(REVIEW.into());
    }
    if previous["failed"] == true {
        return Err(Failure::deserialize(previous)
            .map_or(
                "최근 실행 검사에 실패했습니다. 설치를 확인한 뒤 성능을 다시 측정하세요.",
                Failure::message,
            )
            .into());
    }
    Ok(())
}

fn measured(history: &History, active: &str, paths: &Value) -> bool {
    tested_before(
        history,
        "benchmark",
        active,
        &history.installed_sample(active, paths),
    )
}

fn check_resources(device: &Device, active: &str, tested: bool) -> Result<()> {
    // Moving an existing selection is explicit, so a slow throughput probe
    // alone must not prevent the move. Still require live load readings.
    let (required, blocked) = device.test_memory(active, tested);
    if blocked {
        return Err(Failure::BLOCKED.into());
    }
    if let Some(reason) = device.current_warning() {
        return Err(reason.into());
    }
    if !device.can_test_now(active, tested, true) {
        return Err(match device.available_memory().zip(required) {
            Some((free, floor)) if free < floor => "지금은 메모리 여유가 적어요.",
            Some(_) => "지금은 CPU 부하가 높아요.",
            None => "현재 메모리 여유나 CPU 부하를 확인할 수 없습니다.",
        }
        .into());
    }
    Ok(())
}

fn check_copy(
    device: &Device,
    active: &str,
    tested: bool,
    run: impl FnOnce() -> Result<benchmark::Sample>,
) -> Result<benchmark::Sample> {
    check_resources(device, active, tested)?;
    let sample = run()?;
    // Lag and missed facts are advisories for an already selected pair.
    if sample.needs_review || !sample.valid() {
        return Err(REVIEW.into());
    }
    Ok(sample)
}

pub(super) fn change(parent: &str, signal: &Arc<AtomicU64>, context: Context) -> Result<()> {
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
    let scan = if let Ok(ref src) = source {
        if src.join("pending.json").exists() {
            return Err("다운로드를 마치거나 취소한 뒤 위치를 변경하세요.".into());
        }
        _source_lock = lock_operation(src)?;
        let old = store::run(src, "scan", "", || false, |_| {})?;
        let saved = setup_selection(src)?;
        let active = active_id(&old, &saved);
        let first = speaker::eligible(src, &old, &saved, None)
            && (!target.join("selection.json").exists() || state["first_install"] == true);
        state = json!({"active":false,"previous":saved["previous"]});
        if first {
            state["first_install"] = true.into();
        } else if !active.is_empty() {
            let device = Device::measure();
            let history = History::load(src, device.hardware_key(), context);
            check_source(&history.installed_sample(active, &old["paths"][active]))?;
            // Avoid the extra scan unless the lower retest floor could help.
            if let Err(reason) = check_resources(&device, active, false) {
                check_resources(&device, active, true)?;
                let existing = store::run(&target, "scan", "", || false, |_| {})?;
                let history = History::load(&target, device.hardware_key(), context);
                if !measured(&history, active, &existing["paths"][active]) {
                    return Err(reason);
                }
            }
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
    // The source selected an approved pair. Copied files have new identities,
    // so bind them only after the destination passes verification and testing.
    let active = if source.is_ok() {
        state["active"]["id"].as_str().unwrap_or_default()
    } else {
        active_id(&scan, &state)
    };
    let mut checked = None;
    if !active.is_empty() {
        let verified = store::run(
            &target,
            "verify",
            active,
            || signal.load(Ordering::Acquire) != 0,
            |_| {},
        )?;
        let paths = &verified["paths"][active];
        // Copying and verification can take minutes. Only a measurement of
        // these destination files can relax the initial memory requirement.
        let device = Device::measure();
        let history = History::load(&target, device.hardware_key(), context);
        let revision = paths["revision"]
            .as_str()
            .ok_or(models::FILES_UNAVAILABLE)?;
        let sample = check_copy(&device, active, measured(&history, active, paths), || {
            let mut candidate = Models::for_candidate(&target, paths, signal)?;
            benchmark::run(&mut candidate, context).map_err(Into::into)
        })?;
        checked = Some((history, revision.to_owned(), sample));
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
    if let Ok(src) = &source {
        speaker::copy_setting(src, &target)?;
    }
    if let Some((mut history, revision, sample)) = checked {
        history.checked(&target, active, &revision, Ok(sample), false)?;
        if source.is_ok() {
            state["active"] = activation_record(active, &revision)?;
            if state["previous"].get("revision").is_some() {
                state["previous"] = Value::Null;
            }
        }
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

    fn cpu(total: u64, available: u64, load: f64) -> Device {
        Device::from_cpu_probe(
            json!({"cores":8, "total":total << 30, "available":available << 30, "load":load})
                .to_string()
                .as_bytes(),
        )
    }

    fn sample() -> benchmark::Sample {
        benchmark::Sample {
            asr_ratio: 0.4,
            source_ms: 750,
            request_ms: 900,
            first_ms: Some(1200),
            final_ms: 350,
            audio_ms: 12080,
            clips: 2,
            ..Default::default()
        }
    }

    #[test]
    fn copy_checks_headroom_before_loading_the_pair_and_rejects_unusable_output() {
        let id = "balanced";
        for (device, reason) in [
            (cpu(8, 8, 0.1), Failure::BLOCKED.message()),
            (cpu(16, 8, 0.1), "메모리 여유가 적어요"),
            (cpu(16, 0, 0.1), "확인할 수 없습니다"),
            (cpu(16, 9, 0.65), "CPU 부하가 높습니다"),
            (cpu(16, 9, -1.), "확인할 수 없습니다"),
        ] {
            let message =
                check_copy(&device, id, false, || panic!("loaded the model")).unwrap_err();
            assert!(message.contains(reason), "{message}");
        }
        check_copy(&cpu(16, 8, 0.1), id, true, || Ok(sample())).unwrap();
        let ready = cpu(16, 9, 0.1);
        let check = |result| check_copy(&ready, id, false, || result);
        assert_eq!(
            check(Err(Failure::NO_TRANSCRIPT.into())).unwrap_err(),
            Failure::NO_TRANSCRIPT.message()
        );
        assert_eq!(
            check(Ok(benchmark::Sample {
                needs_review: true,
                ..sample()
            }))
            .unwrap_err(),
            REVIEW
        );
        assert_eq!(check(Ok(benchmark::Sample::default())).unwrap_err(), REVIEW);
        check(Ok(benchmark::Sample {
            slow: true,
            content_warning: true,
            ..sample()
        }))
        .unwrap();
    }

    #[test]
    fn moving_an_existing_mac_selection_allows_a_slow_probe_but_not_pressure() {
        let mac = |load: f64, pressure: i32| -> Device {
            serde_json::from_value(json!({
                "cores":10, "total":32_u64 << 30, "available":14_u64 << 30,
                "budget":20_u64 << 30, "cpu_ns":1_500_000, "gpu":"Apple",
                "load":load, "pressure":pressure, "bandwidth":70.
            }))
            .unwrap()
        };
        let ready = mac(0.1, 1);
        assert!(!ready.can_test_now("advanced", false, false));
        check_copy(&ready, "advanced", false, || Ok(sample())).unwrap();
        for device in [mac(0.1, 2), mac(0.5, 1)] {
            assert!(check_copy(&device, "advanced", false, || panic!("loaded the model")).is_err());
        }
    }

    #[test]
    fn moving_cannot_clear_a_rejection_or_transfer_a_pass_to_new_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let device = cpu(16, 9, 0.1);
        let context = Context::default();
        let mut history = History::load(root, device.hardware_key(), context);
        let check = |revision| -> Result<bool> {
            let history = History::load(root, device.hardware_key(), context);
            let paths = json!({"revision":revision});
            check_source(&history.installed_sample("balanced", &paths))?;
            Ok(measured(&history, "balanced", &paths))
        };
        for result in [
            Err(Failure::NO_TRANSCRIPT),
            Ok(benchmark::Sample {
                needs_review: true,
                ..sample()
            }),
        ] {
            history
                .checked(root, "balanced", "v1", result, false)
                .unwrap();
            let before = fs::read(root.join("performance.json")).unwrap();
            assert!(check("v1").is_err());
            assert!(check("v2").is_err());
            assert_eq!(fs::read(root.join("performance.json")).unwrap(), before);
        }
        history
            .checked(root, "balanced", "v1", Ok(sample()), false)
            .unwrap();
        assert!(check("v1").unwrap());
        assert!(!check("v2").unwrap());
    }

    // Only the child sees the temporary account, even under parallel cargo test.
    fn isolated(test: &str, run: fn(&Path)) {
        if let Some(sandbox) = env::var_os("CT_LOCATION_TEST_HOME") {
            let sandbox = PathBuf::from(sandbox);
            let home = data().unwrap();
            assert!(home.starts_with(&sandbox) && !home.exists());
            run(&sandbox);
            fs::write(sandbox.join("done"), []).unwrap();
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let status = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "--include-ignored"])
            .arg(format!("setup::location::tests::{test}"))
            .env("CT_LOCATION_TEST_HOME", root.path())
            .env("HOME", root.path())
            .env("LOCALAPPDATA", root.path())
            .env("XDG_DATA_HOME", root.path())
            .env_remove("CUETHREAD_MODEL_HOME")
            .env_remove("CUETHREAD_SPEAKER_HOME")
            .status()
            .unwrap();
        assert!(status.success() && root.path().join("done").is_file());
    }

    #[test]
    #[ignore = "requires CUETHREAD_TEST_EXECUTABLE and local CUETHREAD_TEST_TRIAL_FIXTURES containing wsmall and hy18q4"]
    fn offline_move_checks_the_copied_pair_before_switching() {
        isolated(
            "offline_move_checks_the_copied_pair_before_switching",
            |sandbox| {
                let context = Context::default();
                let signal = Arc::new(AtomicU64::new(0));
                let source = configured().unwrap();
                let id = crate::setup::tests::copy_trial_models(&source);
                let scan = store::run(&source, "verify", id, || false, |_| {}).unwrap();
                let selection = json!({"active":{"id":id}});
                fs::write(source.join("selection.json"), selection.to_string()).unwrap();

                change(sandbox.to_str().unwrap(), &signal, context).unwrap();
                let moved = sandbox.join(MODEL_FOLDER);
                assert_eq!(configured().unwrap(), moved);
                assert_eq!(setup_selection(&moved).unwrap()["active"]["id"], id);
                assert_eq!(setup_selection(&source).unwrap(), selection);

                let revision = scan["paths"][id]["revision"].as_str().unwrap();
                let mut history = History::load(&source, Device::measure().hardware_key(), context);
                let rejected = benchmark::Sample {
                    needs_review: true,
                    ..sample()
                };
                history
                    .checked(&source, id, revision, Ok(rejected), false)
                    .unwrap();
                let missing = source.join("components/hy18q4");
                fs::rename(&missing, sandbox.join("backup")).unwrap();
                let rejected = fs::read(source.join("performance.json")).unwrap();
                signal.store(CANCEL, Ordering::Release);
                assert!(change("", &signal, context).is_err());
                assert_eq!(fs::read(source.join("performance.json")).unwrap(), rejected);
                assert!(!missing.exists());
                assert_eq!(configured().unwrap(), moved);
                assert_eq!(setup_selection(&moved).unwrap()["active"]["id"], id);
                assert_eq!(setup_selection(&source).unwrap(), selection);
                signal.store(0, Ordering::Release);
                change("", &signal, context).unwrap();
                assert_eq!(configured().unwrap(), source);
                let restored = store::run(&source, "verify", id, || false, |_| {}).unwrap();
                let history = History::load(&source, Device::measure().hardware_key(), context);
                assert!(complete_sample(
                    &history.installed_sample(id, &restored["paths"][id])
                ));
                assert_eq!(setup_selection(&source).unwrap()["active"]["id"], id);
            },
        );
    }

    #[test]
    fn first_run_switch_and_restore() {
        isolated("first_run_switch_and_restore", switch_and_restore);
    }

    fn switch_and_restore(sandbox: &Path) {
        let home = data().unwrap();
        let default = home.join("LocalModels");
        let parent = sandbox.join("외장 디스크");
        let store = parent.join("CueThread Models");
        let signal = Arc::new(AtomicU64::new(0));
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
        assert_eq!(setup_selection(&store).unwrap()["first_install"], true);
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
        let pending = default.join("pending.json");
        fs::write(&pending, b"{}").unwrap();
        let (tx, rx) = mpsc::channel();
        let mut manager = Manager::default();
        manager.launch("move", String::new(), None, tx, Models::default());
        let Event::SetupFinished(Err(message), _) =
            rx.recv_timeout(Duration::from_secs(10)).unwrap()
        else {
            panic!("expected a failed restore");
        };
        manager.shutdown();
        assert!(message.contains("진행 중인 다운로드"), "{message}");
        assert!(configured().is_err());
        fs::remove_file(pending).unwrap();
        fs::create_dir(&store).unwrap();
        fs::write(store.join(MARKER), br#"{"id":"other"}"#).unwrap();
        assert!(configured().is_err());
        change("", &signal, Context::default()).unwrap();
        assert_eq!(configured().unwrap(), default);
        assert_eq!(marker(&store).as_deref(), Some("other"));
        assert!(!store.join("selection.json").exists());
    }
}
