//! One background operation at a time. Only an explicit install can use the network.
//! The old active.json remains readable by CueThread 0.1.x.
use crate::{
    Event,
    device::Device,
    models::{self, Models},
};
use serde_json::{Value, json};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::Write,
    path::Path,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

const CATALOG: &str = include_str!("../support/catalog.json");
const INSTALLER: &str = include_str!("../support/model_install.py");
const SAMPLE: &[u8] = include_bytes!("../support/sample.pcm");
const PAUSE: u64 = 1;
const CANCEL: u64 = 2;
type Result<T> = std::result::Result<T, String>;

fn catalog() -> Result<Value> {
    let base: Value = serde_json::from_str(CATALOG).map_err(|_| "모델 목록을 읽지 못했습니다.")?;
    #[cfg(not(target_os = "macos"))]
    {
        let mut cpu: Value = serde_json::from_str(include_str!("../support/portable_catalog.json"))
            .map_err(|_| "CPU 모델 목록을 읽지 못했습니다.")?;
        for key in ["hy18q4", "hy18q8", "speaker"] {
            cpu["components"][key] = base["components"][key].clone();
        }
        Ok(cpu)
    }
    #[cfg(target_os = "macos")]
    Ok(base)
}
fn read_json(path: &Path) -> Value {
    fs::metadata(path)
        .ok()
        .filter(|m| m.len() < 32000)
        .and_then(|_| fs::read(path).ok())
        .and_then(|s| serde_json::from_slice(&s).ok())
        .unwrap_or(Value::Null)
}
fn selection(root: &Path) -> Value {
    read_json(&root.join("selection.json"))
}

// Bump when pacing, inference settings or latency thresholds change.
const BENCHMARK_REVISION: u32 = 1;

// This local cache key never substitutes for SHA-256 file verification.
fn measurement_key(catalog: &Value, id: &str, sample: &[u8], revision: u32) -> Option<String> {
    let profile = catalog["profiles"]
        .as_array()?
        .iter()
        .find(|p| p["id"] == id)?;
    let mut hash = DefaultHasher::new();
    (
        revision,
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

fn active_id<'a>(scan: &Value, state: &'a Value) -> &'a str {
    for key in ["active", "previous"] {
        if let Some(id) = state[key]["id"].as_str()
            && scan["paths"][id]["qwen"].is_string()
        {
            return id;
        }
    }
    if scan["profiles"].as_array().is_some_and(|profiles| {
        profiles
            .iter()
            .any(|p| p["id"] == "accurate" && p["installed"] == true && p["legacy"] == true)
    }) {
        "accurate"
    } else {
        ""
    }
}
#[derive(Default)]
pub struct Manager {
    task: Option<thread::JoinHandle<()>>,
    signal: Arc<AtomicU64>,
    pub busy: bool,
    current: String,
}
impl Manager {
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
            let result = models::model_root()
                .and_then(|root| task.run(&root, action, Some((&mut models, &mut ready))));
            let _ = events.send(Event::SetupFinished(result, ready));
        }));
    }
}
struct Task<'a> {
    signal: Arc<AtomicU64>,
    events: &'a Sender<Event>,
    id: &'a str,
}
impl Task<'_> {
    fn progress(&self, mut job: Value) {
        job["id"] = json!(self.id);
        let _ = self.events.send(Event::InstallUpdate(job));
    }
    fn script(&self, root: &Path, action: &str, state: &Value) -> Result<Value> {
        let python = models::runtime_python();
        let mut command = models::local_command(&python);
        command
            .args(["-I", "-B", "-u", "-c", INSTALLER])
            .arg(root)
            .args([action, self.id]);
        if action == "remove" {
            for key in ["active", "previous"] {
                if let Some(id) = state[key]["id"].as_str() {
                    command.arg(id);
                }
            }
            if root.join("active.json").is_file() {
                command.arg("accurate");
            }
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut process = models::Process::spawn(&mut command)?;
        let catalog = catalog()?;
        writeln!(process.child.stdin.take().unwrap(), "{catalog}")
            .map_err(|_| "설치기에 연결할 수 없습니다.")?;
        let lines = models::line_channel(process.child.stdout.take().unwrap());
        let start = Instant::now();
        let mut last = Instant::now() - Duration::from_secs(1);
        let mut stage = String::new();
        let mut result = None;
        loop {
            if action != "cancel" && action != "scan" && self.signal.load(Ordering::Acquire) != 0 {
                return Err("작업 중단".into());
            }
            if start.elapsed() > Duration::from_secs(if action == "scan" { 10 } else { 7200 }) {
                return Err("시간이 초과되었습니다. 이어받기를 선택하세요.".into());
            }
            match lines.recv_timeout(Duration::from_millis(80)) {
                Ok(line) => {
                    let value: Value = serde_json::from_slice(&line?)
                        .map_err(|_| "설치 상태를 읽지 못했습니다.")?;
                    if value["profiles"].is_array() {
                        result = Some(value);
                    } else if value["stage"] == "error" {
                        return Err(value["message"].as_str().unwrap_or("설치 오류").into());
                    } else if value["stage"] != stage
                        || value["received"] == value["total"]
                        || last.elapsed() >= Duration::from_millis(150)
                    {
                        stage = value["stage"].as_str().unwrap_or_default().to_owned();
                        self.progress(value);
                        last = Instant::now();
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            }
        }
        if process.child.wait().is_ok_and(|s| s.success())
            && let Some(scan) = result
        {
            return Ok(scan);
        }
        Err("앱의 실행 환경과 모델 폴더 접근 권한을 확인하세요.".into())
    }

    fn execute(&self, root: &Path, action: &str, state: &mut Value) -> Result<(Value, Value)> {
        let command = match action {
            "activate" | "benchmark" => "verify",
            other => other,
        };
        let scan = self.script(root, command, state)?;
        let mut job = json!({"id":self.id,"stage":"ready","message":"파일 검증이 완료되었습니다."});
        match action {
            "remove" | "cancel" => {
                job = json!({"stage":"idle"});
            }
            "scan" => {
                job = json!({"stage":"idle"});
                if let Some(id) = read_json(&root.join("pending.json"))["id"].as_str() {
                    job = json!({"id":id,"stage":"paused","message":"중단된 설치를 이어받을 수 있습니다."});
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
                    let key = measurement_key(&catalog()?, self.id, SAMPLE, BENCHMARK_REVISION)
                        .ok_or("모델 구성을 확인할 수 없습니다.")?;
                    stats["key"] = json!(key);
                    if self.signal.load(Ordering::Acquire) != 0 {
                        return Err("작업 중단".into());
                    }
                    let slow = stats["slow"] == true;
                    let before = active_id(&scan, state);
                    let keep =
                        slow && !before.is_empty() && before != self.id && action == "install";
                    if action != "benchmark" && !keep {
                        if before != self.id && !before.is_empty() {
                            state["previous"] = json!({"id":before});
                        }
                        state["active"] = json!({"id":self.id});
                    }
                    state["measurements"][self.id] = stats.clone();
                    models::atomic_write(
                        &root.join("selection.json"),
                        state.to_string().as_bytes(),
                    )?;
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
        let mut state = selection(root);
        if !state.is_object() {
            state = json!({});
        }
        retain_current_measurements(&mut state, &catalog()?);
        let pending = root.join("pending.json");
        if action == "install" {
            fs::create_dir_all(root).map_err(|_| "모델 폴더를 만들 수 없습니다.")?;
            models::atomic_write(&pending, json!({"id":self.id}).to_string().as_bytes())?;
        }
        let result = self.execute(root, action, &mut state);
        let (scan, mut job) = match (result, self.signal.load(Ordering::Acquire)) {
            (Ok(done), _) => done,
            (Err(_), CANCEL) if action == "install" => (
                self.script(root, "cancel", &state)?,
                json!({"stage":"idle"}),
            ),
            (Err(_), PAUSE) if action == "install" => (
                self.script(root, "scan", &state)?,
                json!({"id":self.id,"stage":"paused","message":"다운로드를 일시 정지했습니다."}),
            ),
            (Err(e), _) if action != "scan" => (
                self.script(root, "scan", &state)?,
                json!({"stage":"error","id":self.id,"message":e,"action":action}),
            ),
            (Err(e), _) => return Err(e),
        };
        if matches!(action, "install" | "cancel" | "activate")
            && read_json(&pending)["id"] == self.id
            && job["stage"] != "paused"
            && (job["stage"] != "error" || scan["paths"][self.id].is_object())
        {
            let _ = fs::remove_file(pending);
        }
        let active = active_id(&scan, &state);
        let device = Device::measure();
        let slow = state["measurements"][active]["slow"] == true;
        let mut list = scan["profiles"].as_array().ok_or("모델 목록 오류")?.clone();
        for p in &mut list {
            let id = p["id"].as_str().unwrap_or_default();
            let measured = &state["measurements"][id];
            let description = match id {
                "light" => "저장 공간과 메모리 사용을 줄입니다.",
                "balanced" => "작은 음성 인식 모델과 정밀한 번역 모델을 사용합니다.",
                "efficient" => "긴 발화 인식에 집중하고 번역 모델 크기를 줄입니다.",
                _ => "음성 인식과 번역 모두에 큰 모델을 사용합니다.",
            };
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
        }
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
            json!({"profiles":list,"speaker_profile":scan["speaker"],"speaker":scan["speaker"]["installed"],
            "active":active,"previous":state["previous"]["id"],"recommended":recommended,"reason":reason,
            "free_bytes":scan["free_bytes"],"device":device.summary(),"job":job}),
        )
    }
}
// Re-resolve paths from the embedded catalog, never from mutable selection data.
pub fn active_paths(root: &Path) -> Option<Value> {
    let (tx, _) = mpsc::channel();
    let state = selection(root);
    let scan = Task {
        events: &tx,
        signal: Arc::default(),
        id: "",
    }
    .script(root, "scan", &state)
    .ok()?;
    let id = active_id(&scan, &state);
    scan["paths"].get(id).cloned()
}

/// Explicit local-only diagnostic and activation. Never fetch missing components.
pub fn activate_installed(id: &str) -> Result<Value> {
    let (tx, _) = mpsc::channel();
    let result = Task {
        events: &tx,
        signal: Arc::default(),
        id,
    }
    .run(&models::model_root()?, "activate", None)?;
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
        let mut catalog = catalog().unwrap();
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
    fn invalid_selection_cannot_override_validated_inventory() {
        let state = json!({"active":{"id":"balanced"},"previous":{"id":"accurate"}});
        let mut scan = json!({"paths":{"accurate":{"qwen":"q"}},"profiles":[{"id":"accurate","installed":true,"legacy":true}]});
        assert_eq!(active_id(&scan, &state), "accurate");
        assert_eq!(active_id(&scan, &json!({"measurements":{}})), "accurate");
        scan["profiles"][0]["legacy"] = json!(false);
        assert_eq!(active_id(&scan, &Value::Null), "");
        scan["paths"] = json!({});
        assert_eq!(active_id(&scan, &state), "");
    }
    #[test]
    fn bundled_sample_has_voice_and_fits_stream() {
        let data = samples();
        assert_eq!(data.len(), 108800);
        assert!(data.iter().any(|s| s.unsigned_abs() > 1000));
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
        let scan = task.script(&root, "scan", &Value::Null).unwrap();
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
        task.script(&root, "cancel", &Value::Null).unwrap();
        assert!(!partial.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
