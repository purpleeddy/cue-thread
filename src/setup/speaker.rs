//! The speaker component is optional even when requested with a first installation.
use super::*;

const FILE: &str = "speaker-labels.json";
const ERROR: &str = "번역은 준비됐습니다. 화자 구분은 다시 설치해 주세요.";
const RETRY: &str = "화자 구분은 다시 설치해 주세요.";

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Labels {
    On,
    Off,
    FirstCheck,
    Retry,
    RetryOff,
}

impl Labels {
    fn load(root: &Path) -> Self {
        let path = root.join(FILE);
        // Existing installations used the speaker model whenever it was present.
        if matches!(path.try_exists(), Ok(false)) {
            return Self::On;
        }
        serde_json::from_value(read_json(&path)).unwrap_or(Self::Off)
    }

    fn save(self, root: &Path) -> Result<()> {
        models::atomic_write(&root.join(FILE), json!(self).to_string().as_bytes())
            .map_err(|_| "화자 구분 설정을 저장하지 못했습니다.".into())
    }

    fn needs_retry(self) -> bool {
        matches!(self, Self::FirstCheck | Self::Retry | Self::RetryOff)
    }

    fn check<T>(root: &Path, run: impl FnOnce() -> Result<T>) -> Result<T> {
        // The operation lock also covers toggles. Keep the preference through a
        // failed or interrupted check, including a retry after an app restart.
        let previous = Self::load(root);
        let first = previous == Self::On && !root.join(FILE).exists();
        let (pending, ready) = match previous {
            Self::Off | Self::RetryOff => (Self::RetryOff, Self::Off),
            Self::On if first => (Self::FirstCheck, Self::On),
            Self::FirstCheck => (Self::FirstCheck, Self::On),
            Self::On | Self::Retry => (Self::Retry, Self::On),
        };
        pending.save(root)?;
        let result = run();
        // The worker rejected the request before touching any component.
        if matches!(&result, Err(e) if e == store::SNAPSHOT_CHANGED) {
            if first {
                fs::remove_file(root.join(FILE)).map_err(|_| store::SNAPSHOT_CHANGED)?;
            } else {
                previous.save(root)?;
            }
            return result;
        }
        let scan = result?;
        ready.save(root)?;
        Ok(scan)
    }
}

pub(crate) fn labels_enabled(root: &Path) -> bool {
    Labels::load(root) == Labels::On
}

pub(super) fn eligible(root: &Path, scan: &Value, state: &Value, resume: Option<&str>) -> bool {
    if scan["speaker"]["installed"] != false || scan["speaker"]["available"] != true {
        return false;
    }
    // A paused installer may already have published its own ASR and MT files.
    let empty = scan["partials"].is_null()
        && scan["profiles"].as_array().is_some_and(|profiles| {
            !profiles.is_empty()
                && profiles
                    .iter()
                    .all(|p| p["asr_installed"] == false && p["mt_installed"] == false)
        });
    let moved_before_install = state["first_install"] == true && state["active"] == false;
    let absent = |name: &str| matches!(root.join(name).try_exists(), Ok(false));
    // The selection write can commit before the speaker handoff. Only the
    // original reservation may continue with this exact first selection.
    let committed = resume.is_some_and(|id| {
        state["active"]["id"] == id && scan["active"] == id && state["previous"].is_null()
    });
    // A separate benchmark may have recorded a sample after the user paused.
    (resume.is_some() || (empty && absent("performance.json")))
        && (moved_before_install || absent("selection.json") || committed)
        && absent("active.json")
        && absent(FILE)
}

pub(super) fn ready(job: &Value) -> bool {
    // A valid sample may require user confirmation before activation.
    job["stage"] == "ready" && complete_sample(&job["measurement"])
}

pub(super) fn annotate(root: &Path, profile: &mut Value) -> bool {
    let labels = Labels::load(root);
    let installed = profile["installed"] == true;
    profile["needs_retry"] = (installed && labels.needs_retry()).into();
    installed && labels == Labels::On
}

pub(super) fn set_enabled(root: &Path, scan: &Value, enabled: bool) -> Result<()> {
    if scan["speaker"]["installed"] != true || Labels::load(root).needs_retry() {
        return Err("화자 구분 실행을 확인할 수 없습니다.".into());
    }
    if enabled { Labels::On } else { Labels::Off }.save(root)
}

pub(super) fn copy_setting(source: &Path, target: &Path) -> Result<()> {
    if source.join(FILE).exists() {
        Labels::load(source).save(target)?;
    }
    Ok(())
}

pub(super) fn discard_unpublished(root: &Path, scan: &Value) {
    if scan["speaker"]["installed"] == false && Labels::load(root) == Labels::FirstCheck {
        let _ = fs::remove_file(root.join(FILE));
    }
}

impl Task<'_> {
    pub(super) fn check_speaker(&self, root: &Path, action: &str) -> Result<Value> {
        Labels::check(root, || {
            let scan = self.script(root, action)?;
            self.progress(json!({"stage":"testing","message":"내장 음성으로 화자 구분 모델을 확인하고 있습니다."}));
            let mut speaker = crate::speaker_engine::SpeakerEngine::open_at(root.to_owned())?;
            if speaker.embed(&benchmark::pcm(&SAMPLE[..64000]))?.is_empty() {
                return Err("화자 구분 실행을 확인할 수 없습니다.".into());
            }
            Ok(scan)
        })
    }

    pub(super) fn add_speaker(
        &self,
        root: &Path,
        state: &mut Value,
        history: &mut History,
        scan: &mut Value,
        job: &mut Value,
    ) {
        if !ready(job) || !job["speaker_error"].is_null() {
            return;
        }
        let error = if state["active"]["id"] == self.id {
            ERROR
        } else {
            RETRY
        };
        let speaker = Task {
            id: "speaker",
            ..self.clone()
        };
        speaker.progress(
            json!({"action":"install","stage":"downloading","message":"다운로드 준비 중"}),
        );
        // A pause belongs to the smaller transfer. Preserve the pair's result
        // and any warnings if the speaker step fails.
        match speaker.perform(root, "install", state, history, false, Device::measure) {
            Ok((updated, result)) => {
                *scan = updated;
                match result["stage"].as_str() {
                    Some("paused") => *job = result,
                    Some("error") => job["speaker_error"] = error.into(),
                    _ => (),
                }
            }
            Err(_) => job["speaker_error"] = error.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejected_catalog_keeps_the_previous_speaker_preference() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        for previous in [
            None,
            Some(Labels::On),
            Some(Labels::Off),
            Some(Labels::FirstCheck),
            Some(Labels::Retry),
            Some(Labels::RetryOff),
        ] {
            if let Some(setting) = previous {
                setting.save(root).unwrap();
            }
            let result = Labels::check(root, || Err::<(), _>(store::SNAPSHOT_CHANGED.into()));
            assert_eq!(result.unwrap_err(), store::SNAPSHOT_CHANGED);
            assert_eq!(root.join(FILE).exists(), previous.is_some());
            assert!(Labels::load(root) == previous.unwrap_or(Labels::On));
        }
    }

    #[test]
    fn optional_phase_accepts_controls_only_for_the_current_transfer() {
        let mut manager = Manager {
            current: "light".into(),
            busy: true,
            ..Manager::default()
        };
        manager.interrupt("speaker", true);
        assert_eq!(manager.signal.load(Ordering::Acquire), 0);
        manager.track_progress(&json!({"id":"speaker","stage":"downloading"}));
        manager.interrupt("light", true);
        assert_eq!(manager.signal.load(Ordering::Acquire), 0);
        manager.interrupt("speaker", false);
        assert_eq!(manager.signal.load(Ordering::Acquire), PAUSE);
        manager.interrupt("speaker", true);
        assert_eq!(manager.signal.load(Ordering::Acquire), CANCEL);
        manager.interrupt("speaker", false);
        manager.shutdown();
        assert_eq!(manager.signal.load(Ordering::Acquire), CANCEL);
    }

    #[test]
    fn first_install_requires_a_clean_store_and_explicit_transfer_intent() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let pending = root.join("pending.json");
        let (events, _) = mpsc::channel();
        let task = Task {
            id: "light",
            confirmation: None,
            context: Context::default(),
            events: &events,
            signal: Arc::new(AtomicU64::new(PAUSE)),
        };
        let first = task.run_on_test_pc(root, "scan").unwrap();
        assert_eq!(first["speaker_offer"], true);
        assert_eq!(first["speaker_enabled"], false);
        assert!(first["speaker_default"].is_boolean());
        assert!(!pending.exists());
        for action in ["install_with_speaker", "resume"] {
            let paused = task.run_on_test_pc(root, action).unwrap();
            assert_eq!(paused["job"]["stage"], "paused");
            assert_eq!(paused["speaker_offer"], false);
            assert_eq!(
                read_json(&pending),
                json!({"id":"light","action":"install","include_speaker":true})
            );
        }
        let history = root.join("performance.json");
        fs::write(&history, "{}").unwrap();
        task.run_on_test_pc(root, "resume").unwrap();
        assert_eq!(read_json(&pending)["include_speaker"], true);
        fs::remove_file(&pending).unwrap();
        assert_eq!(
            task.run_on_test_pc(root, "scan").unwrap()["speaker_offer"],
            false
        );
        fs::remove_file(history).unwrap();
        // A legacy install resume never adds a component, even if the view was stale.
        fs::write(&pending, br#"{"id":"light","include_speaker":true}"#).unwrap();
        task.run_on_test_pc(root, "resume").unwrap();
        assert!(read_json(&pending).get("include_speaker").is_none());
        fs::remove_file(&pending).unwrap();
        task.run_on_test_pc(root, "install").unwrap();
        assert!(read_json(&pending).get("include_speaker").is_none());
        fs::remove_file(&pending).unwrap();
        fs::write(root.join("selection.json"), br#"{"active":false}"#).unwrap();
        let reinstall = task.run_on_test_pc(root, "install_with_speaker").unwrap();
        assert_eq!(reinstall["speaker_offer"], false);
        assert!(read_json(&pending).get("include_speaker").is_none());
    }

    #[test]
    fn restart_after_selection_keeps_only_the_original_speaker_request() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (events, _) = mpsc::channel();
        let task = Task {
            id: "light",
            confirmation: None,
            context: Context::default(),
            events: &events,
            signal: Arc::default(),
        };
        {
            let _lock = lock_operation(root).unwrap();
            pending::Reservation::claim(root, task.id, "install", true).unwrap();
            let sample = json!({"final_ms":500,"first_ms":1200,"slow":false,"asr_ratio":0.5});
            let mut state = setup_selection(root).unwrap();
            let scan = json!({"paths":{"light":{"revision":"q4"}}});
            assert!(
                task.select_checked(root, "install", &mut state, &scan, &sample, false)
                    .unwrap()
            );
            // Crash after committing selection.json, before advancing pending.json.
        }
        let _lock = lock_operation(root).unwrap();
        let state = setup_selection(root).unwrap();
        let scan = json!({"active":"light","speaker":{"installed":false,"available":true}});
        assert!(pending::resume(root, task.id, "install").unwrap());
        assert!(eligible(root, &scan, &state, Some(task.id)));
        assert!(!eligible(root, &scan, &state, None));
        assert!(!eligible(root, &scan, &state, Some("balanced")));
        for stale in [
            json!({"active":false}),
            json!({"active":{"id":"balanced"}}),
            json!({"active":{"id":"light"},"previous":{"id":"balanced"}}),
        ] {
            assert!(!eligible(root, &scan, &stale, Some(task.id)));
        }
        let mut missing = scan.clone();
        missing["active"] = "".into();
        assert!(!eligible(root, &missing, &state, Some(task.id)));
        Labels::Off.save(root).unwrap();
        assert!(!eligible(root, &scan, &state, Some(task.id)));
    }

    #[test]
    fn stale_resume_test_cannot_start_a_partial_install() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let pending = root.join("pending.json");
        let (events, _) = mpsc::channel();
        let task = Task {
            id: "balanced",
            confirmation: None,
            context: Context::default(),
            events: &events,
            signal: Arc::new(AtomicU64::new(PAUSE)),
        };
        // Keep a noncanonical record so claiming the transfer would be observable.
        let saved = br#"{ "id":"balanced","action":"install","include_speaker":true }"#;
        fs::write(&pending, saved).unwrap();
        let scan = task.run(root, "resume_test", None).unwrap();
        assert_eq!(scan["job"]["stage"], "paused");
        assert_ne!(scan["job"]["awaiting_test"], true);
        assert_eq!(fs::read(&pending).unwrap(), saved);
        assert!(!root.join("selection.json").exists());
        assert!(!root.join("performance.json").exists());
    }

    #[test]
    #[ignore = "needs CUETHREAD_TEST_EXECUTABLE and verified accurate + speaker files in CUETHREAD_TEST_TRIAL_FIXTURES"]
    fn offline_first_install_resumes_pair_and_verifies_optional_labels() {
        let fixture = std::env::var_os("CUETHREAD_TEST_TRIAL_FIXTURES").unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (tx, rx) = mpsc::channel();
        let task = Task {
            context: Context::default(),
            id: "accurate",
            events: &tx,
            confirmation: None,
            signal: Arc::new(AtomicU64::new(PAUSE)),
        };
        let start = task.run(root, "install_with_speaker", None).unwrap();
        assert_eq!(start["job"]["stage"], "paused");
        assert_eq!(
            read_json(&root.join("pending.json"))["include_speaker"],
            true
        );
        let pair = start["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == task.id)
            .unwrap();
        let data = crate::catalog::catalog().unwrap();
        for key in [
            pair["qwen"].as_str().unwrap(),
            pair["hy"].as_str().unwrap(),
            "speaker",
        ] {
            let target = root.join("partial").join(key);
            fs::create_dir_all(&target).unwrap();
            for file in data["components"][key]["files"].as_array().unwrap() {
                let name = file["path"].as_str().unwrap();
                let copied =
                    fs::copy(Path::new(&fixture).join(key).join(name), target.join(name)).unwrap();
                assert_eq!(copied, file["size"].as_u64().unwrap());
            }
        }
        task.signal.store(0, Ordering::Release);
        // The transfer finishes with enough RAM but no CPU reading. A prior
        // reservation for labels must not grant a manual test or select a pair.
        {
            let _guard = lock_operation(root).unwrap();
            let mut state = setup_selection(root).unwrap();
            let mut history = History::load(root, Device::measure().hardware_key(), task.context);
            let busy = || {
                serde_json::from_value(json!({
                    "cores":8, "total":24_u64 << 30, "available":1_u64 << 30, "load":0.1
                }))
                .unwrap()
            };
            let unknown_load = || -> Device {
                serde_json::from_value(json!({
                    "cores":8, "total":24_u64 << 30, "available":16_u64 << 30
                }))
                .unwrap()
            };
            assert!(unknown_load().can_test_now(task.id, false, true));
            let (_, held) = task
                .perform(
                    root,
                    "install",
                    &mut state,
                    &mut history,
                    true,
                    unknown_load,
                )
                .unwrap();
            assert_eq!(held["stage"], "paused");
            assert_eq!(held["test_deferred"], true);
            assert!(held["measurement"].is_null());
            let (_, low_ram) = task
                .perform(root, "resume_test", &mut state, &mut history, true, busy)
                .unwrap();
            assert_eq!(low_ram["test_deferred"], true);
            let (_, refused) = task
                .perform(root, "activate", &mut state, &mut history, false, busy)
                .unwrap();
            assert_eq!(refused["test_deferred"], true);
            assert_eq!(pending::job(root)["include_speaker"], true);
            assert!(!root.join("performance.json").exists());
            assert!(!root.join("selection.json").exists());
        }
        let waiting = task.run(root, "scan", None).unwrap();
        assert_eq!(waiting["job"]["awaiting_test"], true);
        assert_eq!(waiting["job"]["include_speaker"], true);
        assert_eq!(waiting["speaker_enabled"], false);
        assert_eq!(waiting["active"], "");
        let result = task.run(root, "resume_test", None).unwrap();
        eprintln!("{}", result["job"]);
        assert_eq!(result["job"]["stage"], "ready");
        let sample = &result["job"]["measurement"];
        assert!(complete_sample(sample));
        if !Device::limited_sample(sample) && sample["content_warning"] != true {
            assert_eq!(result["active"], task.id);
        } else {
            assert_eq!(result["active"], "");
        }
        assert!(result["job"]["speaker_error"].is_null());
        assert_eq!(result["speaker_enabled"], true);
        assert_eq!(result["speaker_profile"]["needs_retry"], false);
        assert!(!root.join("pending.json").exists());
        let checked: Vec<_> = rx
            .try_iter()
            .filter_map(|e| match e {
                Event::InstallUpdate(job) if job["stage"] == "testing" => Some(job["id"].clone()),
                _ => None,
            })
            .collect();
        assert_eq!(checked, [task.id, "speaker"]);
        let before = read_json(&root.join("selection.json"));
        let settings = Task {
            id: "",
            ..task.clone()
        };
        let speaker = Task {
            id: "speaker",
            ..task
        };
        let disabled = settings.run(root, "speaker_off", None).unwrap();
        assert_eq!(disabled["speaker_enabled"], false);
        let verified = speaker.run(root, "verify", None).unwrap();
        assert_eq!(verified["job"]["stage"], "ready");
        assert_eq!(verified["speaker_enabled"], false);
        let enabled = settings.run(root, "speaker_on", None).unwrap();
        assert_eq!(enabled["speaker_enabled"], true);
        assert_eq!(read_json(&root.join("selection.json")), before);
    }

    #[test]
    fn optional_speaker_failure_pause_and_cancel_leave_the_pair_ready() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let pending = root.join("pending.json");
        let (events, _) = mpsc::channel();
        let task = Task {
            id: "light",
            confirmation: None,
            context: Context::default(),
            events: &events,
            signal: Arc::default(),
        };
        let selection = root.join("selection.json");
        let mut state = json!({"active":{"id":"light"}});
        fs::write(&selection, state.to_string()).unwrap();
        let mut history = History::load(root, "test".into(), task.context);
        let ready = json!({"id":"light","stage":"ready","measurement":{
            "final_ms":500,"first_ms":1200,"slow":false,"asr_ratio":0.5
        }});
        let mut scan = task.script(root, "scan").unwrap();
        // Fail before the worker can open a network connection.
        fs::create_dir(root.join(".models.lock")).unwrap();
        for signal in [0, PAUSE, CANCEL] {
            let mut job = ready.clone();
            task.signal.store(signal, Ordering::Release);
            task.add_speaker(root, &mut state, &mut history, &mut scan, &mut job);
            assert_eq!(read_json(&selection), json!({"active":{"id":"light"}}));
            assert!(!root.join(FILE).exists());
            if signal == PAUSE {
                assert_eq!(job["stage"], "paused");
                assert_eq!(job["id"], "speaker");
                assert_eq!(
                    read_json(&pending),
                    json!({"id":"speaker","action":"install"})
                );
                fs::remove_dir(root.join(".models.lock")).unwrap();
            } else {
                if signal == 0 {
                    assert_eq!(
                        job.as_object_mut().unwrap().remove("speaker_error"),
                        Some(json!(ERROR))
                    );
                }
                assert_eq!(job, ready);
                assert!(!pending.exists());
            }
        }
    }

    #[test]
    fn valid_warnings_allow_the_requested_speaker_step_without_activating_the_pair() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let (events, inbox) = mpsc::channel();
        let task = Task {
            id: "light",
            confirmation: None,
            context: Context::default(),
            events: &events,
            signal: Arc::default(),
        };
        let mut history = History::load(root, "test".into(), task.context);
        let mut state = json!({});
        let mut scan = task.script(root, "scan").unwrap();
        fs::create_dir(root.join(".models.lock")).unwrap();
        for (stage, flags, expected) in [
            ("ready", json!({"content_warning":true}), true),
            ("ready", json!({"slow":true}), true),
            ("ready", json!({"needs_review":true}), false),
            ("ready", json!({"failed":true}), false),
            ("ready", json!({"asr_ratio":null}), false),
            ("error", json!({"content_warning":true}), false),
        ] {
            let mut sample = json!({"final_ms":500,"first_ms":1200,"slow":false,"asr_ratio":0.5});
            sample
                .as_object_mut()
                .unwrap()
                .extend(flags.as_object().unwrap().clone());
            assert!(
                !task
                    .select_checked(root, "install", &mut state, &scan, &sample, false)
                    .unwrap()
            );
            let mut job =
                json!({"id":"light","stage":stage,"measurement":sample,"message":"warning"});
            let original = job.clone();
            task.add_speaker(root, &mut state, &mut history, &mut scan, &mut job);
            assert_eq!(
                inbox
                    .try_iter()
                    .any(|event| matches!(event, Event::InstallUpdate(j) if j["id"] == "speaker")),
                expected
            );
            if expected {
                assert_eq!(
                    job.as_object_mut().unwrap().remove("speaker_error"),
                    Some(json!(RETRY))
                );
            }
            assert_eq!(job, original);
            assert_eq!(state, json!({}));
            assert!(!root.join("selection.json").exists());
        }
    }

    #[test]
    fn speaker_publication_requires_a_durable_unverified_marker() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        fs::create_dir(root.join(FILE)).unwrap();
        assert!(Labels::check::<()>(root, || panic!("unmarked publication")).is_err());
        fs::remove_dir(root.join(FILE)).unwrap();
        let mut scan = json!({"speaker":{"installed":false,"available":true},
            "profiles":[{"asr_installed":false,"mt_installed":false}]});
        let state = json!({});
        assert!(Labels::check::<()>(root, || Err("cancelled".into())).is_err());
        discard_unpublished(root, &scan);
        assert!(eligible(root, &scan, &state, None));

        let result = Labels::check::<()>(root, || {
            assert!(root.join(FILE).is_file());
            scan["speaker"]["installed"] = true.into();
            assert!(!annotate(root, &mut scan["speaker"]));
            Err("interrupted after publication".into())
        });
        assert!(result.is_err());
        discard_unpublished(root, &scan);
        assert!(!annotate(root, &mut scan["speaker"]));
        assert_eq!(scan["speaker"]["needs_retry"], true);
        Labels::check(root, || Ok(())).unwrap();
        assert!(annotate(root, &mut scan["speaker"]));
    }

    #[test]
    fn speaker_verification_and_retry_preserve_explicit_label_settings() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let _lock = lock_operation(root).unwrap();
        let mut profile = json!({"installed":true});
        for (choice, enabled) in [(Labels::Off, false), (Labels::On, true)] {
            choice.save(root).unwrap();
            Labels::check(root, || Ok(())).unwrap();
            assert_eq!(annotate(root, &mut profile), enabled);
            for _ in 0..2 {
                assert!(Labels::check::<()>(root, || Err("failed".into())).is_err());
                assert!(!annotate(root, &mut profile));
                assert_eq!(profile["needs_retry"], true);
                assert!(set_enabled(root, &json!({"speaker":profile}), !enabled).is_err());
            }
            Labels::check(root, || Ok(())).unwrap();
            assert_eq!(annotate(root, &mut profile), enabled);
            assert_eq!(profile["needs_retry"], false);
        }
    }

    #[test]
    fn installed_labels_start_enabled_and_toggle_without_touching_selection() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let component = root.join("components/speaker");
        fs::create_dir_all(&component).unwrap();
        let entry = &crate::catalog::catalog().unwrap()["components"]["speaker"]["files"][0];
        fs::File::create(component.join(entry["path"].as_str().unwrap()))
            .unwrap()
            .set_len(entry["size"].as_u64().unwrap())
            .unwrap();
        let (events, _) = mpsc::channel();
        let task = Task {
            id: "",
            confirmation: None,
            context: Context::default(),
            events: &events,
            signal: Arc::default(),
        };
        for (action, enabled) in [
            ("scan", true),
            ("speaker_off", false),
            ("scan", false),
            ("speaker_on", true),
        ] {
            let details = task.run(root, action, None).unwrap();
            assert_eq!(details["speaker_profile"]["installed"], true);
            assert_eq!(details["speaker_offer"], false);
            assert_eq!(details["speaker_enabled"], enabled);
            assert_eq!(details["context"]["speaker"], enabled);
            assert!(!root.join("selection.json").exists());
        }
        Labels::Retry.save(root).unwrap();
        let retry = task.run(root, "speaker_on", None).unwrap();
        assert_eq!(retry["speaker_enabled"], false);
        assert_eq!(retry["speaker_profile"]["needs_retry"], true);
        assert_eq!(retry["job"]["stage"], "error");
    }
}
