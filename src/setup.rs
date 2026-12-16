//! One background operation at a time. Only an explicit install can use the network.
//! The old active.json remains readable by CueThread 0.1.x.
use crate::{
    Event,
    catalog::catalog,
    device::Device,
    inventory::{active_id, read_json, selection, store},
    models::{self, Models},
};
use serde_json::{Value, json};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) mod location;
mod transfer;

const SAMPLE: &[u8] = include_bytes!("../support/sample.pcm");
const PAUSE: u64 = 1;
const CANCEL: u64 = 2;
type Result<T> = std::result::Result<T, String>;

// Hold the same lock across the transfer, runtime check and selection commit.
// The installer subprocess has a separate, shorter lock around component writes.
fn lock_operation(root: &Path) -> Result<fs::File> {
    let path = root.join(".operation.lock");
    if root.is_symlink() || path.is_symlink() {
        return Err("모델 보관 위치를 확인하세요.".into());
    }
    crate::storage::private_dir()
        .recursive(true)
        .create(root)
        .map_err(|_| "모델 폴더를 만들 수 없습니다.")?;
    let file = crate::storage::private_file_options()
        .write(true)
        .create(true)
        .open(path)
        .map_err(|_| "모델 폴더의 쓰기 권한을 확인하세요.")?;
    file.try_lock()
        .map_err(|_| "다른 모델 작업이 진행 중입니다. 잠시 후 다시 시도하세요.")?;
    Ok(file)
}

// Bump when pacing, inference settings or latency thresholds change.
const BENCHMARK_REVISION: u32 = 2;

// This local cache key never substitutes for SHA-256 file verification.
fn measurement_key(catalog: &Value, id: &str, sample: &[u8], revision: u32) -> Option<String> {
    let profile = catalog["profiles"]
        .as_array()?
        .iter()
        .find(|p| p["id"] == id)?;
    let mut hash = DefaultHasher::new();
    (
        revision,
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        sample,
    )
        .hash(&mut hash);
    for kind in ["qwen", "hy"] {
        let key = profile[kind].as_str()?;
        key.hash(&mut hash);
        for file in catalog["components"][key]["files"].as_array()? {
            (file["path"].as_str()?, file["sha256"].as_str()?).hash(&mut hash);
        }
    }
    Some(format!("{:016x}", hash.finish()))
}

fn retain_current_measurements(state: &mut Value, catalog: &Value) {
    let Some(records) = state["measurements"].as_object_mut() else {
        state["measurements"] = json!({});
        return;
    };
    records.retain(|id, stats| {
        stats["slow"].is_boolean()
            && stats["final_ms"].is_u64()
            && measurement_key(catalog, id, SAMPLE, BENCHMARK_REVISION)
                .is_some_and(|key| stats["key"] == key)
    });
}

fn bind_measurements(state: &mut Value, device: &Device) {
    let key = device.hardware_key();
    if state["hardware"] != key {
        state["measurements"] = json!({});
        state["hardware"] = json!(key);
    }
}

#[derive(Default)]
pub struct Manager {
    task: Option<thread::JoinHandle<()>>,
    signal: Arc<AtomicU64>,
    pub busy: bool,
    current: String,
    transfer: transfer::State,
}
impl Manager {
    pub fn scanning(&self) -> bool {
        self.busy && self.current.is_empty()
    }
    pub fn interrupt(&self, id: &str, cancel: bool) {
        if self.busy && self.current == id {
            self.signal
                .store(if cancel { CANCEL } else { PAUSE }, Ordering::Release)
        }
    }
    pub fn shutdown(&mut self) {
        self.signal.store(PAUSE, Ordering::Release);
        if let Some(t) = self.task.take() {
            let _ = t.join();
        }
    }
    pub fn launch(
        &mut self,
        action: &'static str,
        id: String,
        events: Sender<Event>,
        mut models: Models,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.current = id.clone();
        self.signal = Arc::default();
        let signal = self.signal.clone();
        self.task = Some(thread::spawn(move || {
            let task = Task {
                signal,
                events: &events,
                id: &id,
            };

            let mut ready = (false, false);
            let result = if action == "move" {
                let change = location::change(&id, &task.signal);
                models.refresh_root();
                models::model_root().and_then(|root| {
                    let scan = Task { id:"", ..task };
                    let mut details = scan.run(&root, "scan",Some((&mut models, &mut ready)))?;
                    details["job"]=match change {
                        Ok(())=>json!({"stage":"done","action":"move","message":"저장 위치를 확인했습니다. 기존 파일은 유지됩니다."}),
                        Err(message)=>json!({"stage":"error","action":"move","message":message}),
                    };
                    Ok(details)
                })
            } else {
                models.refresh_root();
                models::model_root()
                    .and_then(|root| task.run(&root, action, Some((&mut models, &mut ready))))
            };
            let _ = events.send(Event::SetupFinished(result, ready));
        }));
    }
}
fn pending_action(saved: &Value) -> &'static str {
    if saved["action"] == "download" {
        "download"
    } else {
        // Older pending files predate download-only mode.
        "install"
    }
}

struct Task<'a> {
    signal: Arc<AtomicU64>,
    events: &'a Sender<Event>,
    id: &'a str,
}
impl Task<'_> {
    fn progress(&self, mut job: Value) {
        job["id"] = if job["action"] == "clear" {
            json!("")
        } else {
            json!(self.id)
        };
        let _ = self.events.send(Event::InstallUpdate(job));
    }
    fn script(&self, root: &Path, action: &str) -> Result<Value> {
        store::run(
            root,
            action,
            self.id,
            || self.signal.load(Ordering::Acquire) != 0,
            |mut job| {
                job["action"] = json!(action);
                self.progress(job)
            },
        )
    }

    fn execute(&self, root: &Path, action: &str, state: &mut Value) -> Result<(Value, Value)> {
        let command = match action {
            "activate" | "benchmark" => "verify",
            other => other,
        };
        let mut scan = self.script(root, command)?;
        let mut job = json!({"id":self.id,"stage":"ready","message":"파일 검증이 완료되었습니다."});
        match action {
            "remove" | "remove_current" | "clear" | "cancel" => {
                job = json!({"stage":"idle"});
            }
            "download" => {
                job["message"] = json!("모델 다운로드와 파일 확인을 마쳤습니다.");
            }
            "scan" => {
                job = json!({"stage":"idle"});
                let pending = read_json(&root.join("pending.json"));
                if let Some(id) = pending["id"].as_str() {
                    job = json!({"id":id,"action":pending_action(&pending),"stage":"paused","message":"중단된 설치를 이어받을 수 있습니다."});
                }
            }
            "install" | "activate" | "benchmark" => {
                self.progress(json!({"stage":"testing","message":"내장 음성으로 실제 번역 속도를 확인하고 있습니다."}));
                if self.id == "speaker" {
                    let mut speaker = crate::speaker_engine::SpeakerEngine::open()?;
                    if speaker.embed(&samples()[..32000])?.is_empty() {
                        return Err("화자 구분 실행을 확인할 수 없습니다.".into());
                    }
                    job["message"] = json!("화자 구분 준비를 마쳤습니다.");
                } else {
                    let paths = &scan["paths"][self.id];
                    let mut models = Models::for_candidate(root, paths)?;
                    models.set_cancellation(self.signal.clone(), 0);
                    let mut stats = benchmark(&mut models)?;
                    let key = measurement_key(catalog()?, self.id, SAMPLE, BENCHMARK_REVISION)
                        .ok_or("모델 구성을 확인할 수 없습니다.")?;
                    stats["key"] = json!(key);
                    if self.signal.load(Ordering::Acquire) != 0 {
                        return Err("작업 중단".into());
                    }
                    let slow = stats["slow"] == true;
                    let before = active_id(&scan, state).to_owned();
                    let keep =
                        slow && !before.is_empty() && before != self.id && action == "install";
                    if action != "benchmark" && !keep {
                        if before != self.id && !before.is_empty() {
                            state["previous"] = json!({"id":before});
                        } else if state["previous"]["id"] == self.id {
                            state["previous"] = Value::Null;
                        }
                        state["active"] = json!({"id":self.id});
                    }
                    state["measurements"][self.id] = stats.clone();
                    models::atomic_write(
                        &root.join("selection.json"),
                        state.to_string().as_bytes(),
                    )?;
                    if action != "benchmark" && !keep && before != self.id {
                        // Refresh removal previews with the new active and previous profiles.
                        scan = self.script(root, "scan")?;
                    }
                    let note = if keep {
                        "자막이 밀릴 수 있어 기존 구성을 유지했습니다."
                    } else if slow {
                        "자막이 밀릴 수 있습니다. 다른 앱을 닫거나 가벼운 구성을 비교하세요."
                    } else {
                        "샘플 번역을 마쳤습니다."
                    };
                    job["message"] = json!(format!(
                        "{} 인식 {:.2}배속 · 마지막 번역 {}ms",
                        note,
                        1.0 / stats["asr_ratio"].as_f64().unwrap_or(1.).max(0.001),
                        stats["final_ms"]
                    ));
                    if let Some(first) = stats["first_ms"].as_u64() {
                        job["message"] = json!(format!(
                            "{} · 첫 번역 {}ms",
                            job["message"].as_str().unwrap_or_default(),
                            first
                        ));
                    }
                    job["measurement"] = stats;
                }
            }
            _ => {}
        }
        Ok((scan, job))
    }

    fn run(
        &self,
        root: &Path,
        action: &str,
        probe: Option<(&mut Models, &mut (bool, bool))>,
    ) -> Result<Value> {
        if action != "scan" && !crate::catalog::allows(action, self.id) {
            return Err("등록되지 않은 모델입니다.".into());
        }
        let _operation = (action != "scan")
            .then(|| lock_operation(root))
            .transpose()?;
        let mut state = selection(root);
        if !state.is_object() {
            state = json!({});
        }
        let device = Device::measure();
        bind_measurements(&mut state, &device);
        retain_current_measurements(&mut state, catalog()?);
        let pending = root.join("pending.json");
        let action = if action == "resume" {
            let saved = read_json(&pending);
            if saved["id"] != self.id {
                return Err("이어받을 모델을 다시 확인하세요.".into());
            }
            pending_action(&saved)
        } else {
            action
        };
        let transfer = matches!(action, "install" | "download");
        if transfer {
            if pending.exists() && read_json(&pending)["id"] != self.id {
                return Err("기존 다운로드를 마치거나 취소하세요.".into());
            }
            models::atomic_write(
                &pending,
                json!({"id":self.id,"action":action}).to_string().as_bytes(),
            )?;
        }
        let result = self.execute(root, action, &mut state);
        let (scan, mut job) = match (result, self.signal.load(Ordering::Acquire)) {
            (Ok(done), _) => done,
            (Err(_), CANCEL) if transfer => (self.script(root, "cancel")?, json!({"stage":"idle"})),
            (Err(_), PAUSE) if transfer => (
                self.script(root, "scan")?,
                json!({"id":self.id,"stage":"paused","message":"다운로드를 일시 정지했습니다."}),
            ),
            (Err(e), _) if action != "scan" => (
                self.script(root, "scan")?,
                json!({"stage":"error","id":self.id,"message":e,"action":action}),
            ),
            (Err(e), _) => return Err(e),
        };
        if matches!(action, "remove" | "remove_current" | "clear" | "download") {
            // The installer owns deselection and download-only repair under its lock.
            let saved = selection(root);
            for key in ["active", "previous"] {
                state[key] = saved[key].clone();
            }
        }
        if action == "clear" {
            job["id"] = json!("");
        }
        if transfer || action == "clear" {
            job["action"] = json!(action);
        }
        if matches!(
            action,
            "install" | "download" | "cancel" | "activate" | "remove" | "remove_current"
        ) && read_json(&pending)["id"] == self.id
            && job["stage"] != "paused"
            && (job["stage"] != "error" || scan["paths"][self.id].is_object())
        {
            let _ = fs::remove_file(pending);
        }
        let active = active_id(&scan, &state);
        // Installation or benchmarking can take minutes. Refresh transient load.
        let device = if action == "scan" {
            device
        } else {
            Device::measure()
        };
        let slow = state["measurements"][active]["slow"] == true;
        let mut list = scan["profiles"].as_array().ok_or("모델 목록 오류")?.clone();
        for p in &mut list {
            let id = p["id"].as_str().unwrap_or_default();
            let measured = &state["measurements"][id];
            let description = p["detail"].as_str().ok_or("모델 목록 오류")?;
            let detail = if let Some(ms) = measured["final_ms"].as_u64() {
                format!(
                    "{} 샘플 최종 지연 {}ms{}",
                    description,
                    ms,
                    if measured["slow"] == true {
                        " · 지연 주의"
                    } else {
                        ""
                    }
                )
            } else {
                description.to_string()
            };
            let (suitability, why) = device.suitability(id, measured);
            p["suitability"] = json!(suitability);
            p["suitability_reason"] = json!(why);
            p["reason"] = json!(detail);
            p["slow"] = measured["slow"].clone();
            p["asr_ratio"] = measured["asr_ratio"].clone();
            p["final_ms"] = measured["final_ms"].clone();
            p["first_ms"] = measured["first_ms"].clone();
        }
        let mut stored = std::collections::HashSet::new();
        let mut unique_bytes = 0;
        for p in &mut list {
            for (field, size, installed) in [
                ("qwen", "asr_bytes", "asr_installed"),
                ("hy", "mt_bytes", "mt_installed"),
            ] {
                let key = p[field].as_str().ok_or("모델 구성 오류")?;
                let bytes = crate::catalog::component_bytes(key).ok_or("모델 크기 오류")?;
                if p[installed] == true && stored.insert(key.to_owned()) {
                    unique_bytes += bytes;
                }
                p[size] = json!(bytes);
            }
        }
        Device::annotate_related_profiles(&mut list);
        if job["stage"] == "paused" {
            let item = if job["id"] == "speaker" {
                Some(&scan["speaker"])
            } else {
                list.iter().find(|p| p["id"] == job["id"])
            };
            if let Some(p) = item {
                let done = p["partial_bytes"].as_u64().unwrap_or_default();
                job["received"] = json!(done);
                job["total"] = json!(done + p["download_bytes"].as_u64().unwrap_or_default());
            } else {
                job = json!({"stage":"idle"});
            }
        }
        let (mut recommended, mut reason) = device.recommend(
            &list,
            active,
            slow,
            scan["free_bytes"].as_u64().unwrap_or_default(),
        );
        if let Some((models, ready)) = probe {
            *ready = models.probe_inventory(&scan["paths"][active]);
            if !active.is_empty() && *ready != (true, true) {
                recommended.clear();
                reason = if !ready.1 {
                    "음성 인식 엔진을 시작하지 못했습니다. 다른 앱을 닫고 다시 분석하세요."
                } else {
                    "로컬 번역 서버를 시작할 수 없습니다. 연결 권한을 확인하고 다시 분석하세요."
                }
                .into();
                // An actual failed launch supersedes an earlier successful sample.
                if let Some(p) = list.iter_mut().find(|p| p["id"] == active) {
                    p["suitability"] = json!("unsupported");
                    p["suitability_reason"] = json!(reason);
                }
            }
        }
        Ok(
            json!({"custom_folder":root.join(".cuethread-store").is_file(),
                "model_folder":if root.join(".cuethread-store").is_file() {root.parent().and_then(Path::file_name).and_then(|s|s.to_str()).unwrap_or("사용자 지정")}else{"기본 위치"},
                "unique_bytes":unique_bytes,"tiers":device.display_tiers(&recommended, active),"profiles":list,"speaker_profile":scan["speaker"],"speaker":scan["speaker"]["installed"],
            "active":active,"previous":crate::inventory::selected_id(&state,"previous"),"recommended":recommended,"reason":reason,
            "clear_bytes":scan["clear_bytes"],"clear_profiles":scan["clear_profiles"],
            "clear_token":scan["clear_token"],"clear_reason":scan["clear_reason"],
            "model_folder_available":root.is_dir() && !root.is_symlink(),
            "free_bytes":scan["free_bytes"],"device":device.summary(),"job":job}),
        )
    }
}
/// Explicit local-only diagnostic and activation. Never fetch missing components.
pub fn check_installed(id: &str, activate: bool) -> Result<Value> {
    let action = if activate { "activate" } else { "benchmark" };
    let (tx, _) = mpsc::channel();
    let result = Task {
        events: &tx,
        signal: Arc::default(),
        id,
    }
    .run(&models::model_root()?, action, None)?;
    if result["job"]["stage"] == "error" {
        return Err(result["job"]["message"]
            .as_str()
            .unwrap_or("Model validation failed.")
            .into());
    }
    Ok(result["job"].clone())
}
pub fn report() -> Result<Value> {
    let (tx, _) = mpsc::channel();
    Task {
        events: &tx,
        signal: Arc::default(),
        id: "",
    }
    .run(&models::model_root()?, "scan", None)
}
fn samples() -> Vec<i16> {
    SAMPLE
        .chunks_exact(2)
        .map(|s| i16::from_le_bytes([s[0], s[1]]))
        .collect()
}
fn benchmark(models: &mut Models) -> Result<Value> {
    let pcm = samples();
    models.stream_start()?;
    crate::translation::korean(models.translate("Please start the meeting.", &[]))?;
    let mut compute = Duration::ZERO;
    let mut english = None;
    let mut first = None;
    let start = Instant::now();
    let mut text = String::new();
    for (i, chunk) in pcm.chunks(8000).enumerate() {
        let due = Duration::from_micros(((i * 8000 + chunk.len()) * 1_000_000 / 16000) as u64);
        thread::sleep(due.saturating_sub(start.elapsed()));
        let tick = Instant::now();
        let last = i * 8000 + chunk.len() == pcm.len();
        let update = models.stream_append(chunk, last)?;
        compute += tick.elapsed();
        if last && (!update.is_final || update.text.trim().is_empty()) {
            return Err("최종 음성 인식 결과가 없습니다. 모델을 재검사하세요.".into());
        }
        if !update.text.trim().is_empty() {
            english.get_or_insert(start.elapsed().as_millis());
            text = update.text;
            if first.is_none() && !last && text.split_whitespace().count() >= 3 {
                crate::translation::korean(models.translate(&text, &[]))?;
                first = Some(start.elapsed().as_millis());
            }
        }
    }
    if text.is_empty() {
        return Err("내장 음성을 인식하지 못했습니다. 모델을 재검사하세요.".into());
    }
    crate::translation::korean(models.translate(&text, &[]))?;
    let duration = pcm.len() as f64 / 16000.;
    let ratio = compute.as_secs_f64() / duration;
    let lag = (start.elapsed().as_secs_f64() - duration).max(0.);
    Ok(
        json!({"asr_ratio":ratio,"english_ms":english,"first_ms":first,"final_ms":(lag*1000.) as u64,"slow":ratio>=1. || lag>2. || first.is_none_or(|ms|ms>4500)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measurements_follow_sample_method_and_component_pins() {
        let mut catalog = catalog().unwrap().clone();
        let key = |id| measurement_key(&catalog, id, SAMPLE, BENCHMARK_REVISION).unwrap();
        let light = key("light");
        assert_ne!(
            measurement_key(&catalog, "light", b"new", BENCHMARK_REVISION).unwrap(),
            light
        );
        assert_ne!(
            measurement_key(&catalog, "light", SAMPLE, BENCHMARK_REVISION + 1).unwrap(),
            light
        );
        let mut state = json!({
            "active":{"id":"light"}, "previous":{"id":"accurate"},
            "measurements":{
                "light":{"key":light, "slow":true, "final_ms":2300},
                "accurate":{"key":key("accurate"), "slow":false, "final_ms":300},
                "balanced":{"slow":false, "final_ms":300},
                "efficient":{"key":key("efficient"), "slow":true}
            }
        });
        retain_current_measurements(&mut state, &catalog);
        assert_eq!(state["measurements"].as_object().unwrap().len(), 2);
        catalog["components"]["hy18q4"]["files"][0]["sha256"] = json!("changed");
        retain_current_measurements(&mut state, &catalog);
        assert!(state["measurements"]["light"].is_null());
        assert_eq!(state["measurements"]["accurate"]["final_ms"], 300);
        assert_eq!(state["active"]["id"], "light");
        assert_eq!(state["previous"]["id"], "accurate");
    }

    #[test]
    fn transferring_installations_requires_new_timings_but_keeps_both_selections() {
        let mut state = json!({
            "active":{"id":"accurate"}, "previous":{"id":"balanced"},
            "measurements":{"accurate":{"final_ms":800,"slow":false}}
        });
        let mut machine: Device = serde_json::from_value(json!({
            "cpu":"machine A", "cores":14, "total":25769803776u64, "gpu":"gpu"
        }))
        .unwrap();
        bind_measurements(&mut state, &machine);
        assert_eq!(state["measurements"], json!({}));
        state["measurements"]["accurate"] = json!({"final_ms":800,"slow":false});
        bind_measurements(&mut state, &machine);
        assert_eq!(state["measurements"]["accurate"]["final_ms"], 800);
        machine = serde_json::from_value(json!({
            "cpu":"machine B", "cores":14, "total":25769803776u64, "gpu":"gpu"
        }))
        .unwrap();
        bind_measurements(&mut state, &machine);
        assert_eq!(state["measurements"], json!({}));
        assert_eq!(state["active"]["id"], "accurate");
        assert_eq!(state["previous"]["id"], "balanced");
    }

    #[test]
    fn bundled_sample_has_voice_and_fits_stream() {
        let data = samples();
        assert_eq!(data.len(), 108800);
        assert!(data.iter().any(|s| s.unsigned_abs() > 1000));
    }
    #[test]
    fn competing_operations_leave_pending_selection_untouched() {
        let root = std::env::temp_dir().join(format!("ct-model-lock-{}", std::process::id()));
        let guard = lock_operation(&root).unwrap();
        let pending = root.join("pending.json");
        fs::write(&pending, br#"{"id":"light","action":"download"}"#).unwrap();
        let (tx, _) = mpsc::channel();
        let task = Task {
            events: &tx,
            id: "balanced",
            signal: Arc::default(),
        };
        for action in ["install", "download", "activate", "benchmark", "remove"] {
            assert!(
                task.run(&root, action, None)
                    .unwrap_err()
                    .contains("다른 모델 작업")
            );
        }
        assert_eq!(
            read_json(&pending),
            json!({"id":"light","action":"download"})
        );
        drop(guard);
        drop(lock_operation(&root).unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unknown_install_cannot_overwrite_pending_selection() {
        let root = std::env::temp_dir().join(format!("ct-unknown-install-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let pending = root.join("pending.json");
        fs::write(&pending, br#"{"id":"light"}"#).unwrap();
        let (tx, _) = mpsc::channel();
        for (id, action) in [
            ("unknown", "install"),
            ("speaker", "activate"),
            ("speaker", "benchmark"),
        ] {
            let task = Task {
                events: &tx,
                id,
                signal: Arc::default(),
            };
            assert!(task.run(&root, action, None).is_err());
            assert_eq!(read_json(&pending)["id"], "light");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fresh_inventory_and_interrupted_install_are_offline() {
        let root = std::env::temp_dir().join(format!("ct-inventory-{}", std::process::id()));
        let (tx, _) = mpsc::channel();
        let task = Task {
            events: &tx,
            id: "light",
            signal: Arc::default(),
        };
        let scan = task.script(&root, "scan").unwrap();
        assert!(scan["paths"].as_object().unwrap().is_empty());
        assert!(!root.exists());
        let catalog = catalog().unwrap();
        let partial = root
            .join("partial")
            .join(catalog["profiles"][0]["qwen"].as_str().unwrap());
        fs::create_dir_all(&partial).unwrap();
        models::atomic_write(&root.join("pending.json"), br#"{"id":"light"}"#).unwrap();
        let (_, job) = task.execute(&root, "scan", &mut Value::Null).unwrap();
        assert_eq!(job["stage"], "paused");
        assert_eq!(job["action"], "install");
        models::atomic_write(
            &root.join("pending.json"),
            br#"{"id":"light","action":"download"}"#,
        )
        .unwrap();
        let (_, job) = task.execute(&root, "scan", &mut Value::Null).unwrap();
        assert_eq!(job["stage"], "paused");
        assert_eq!(job["action"], "download");
        task.script(&root, "cancel").unwrap();
        assert!(!partial.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
