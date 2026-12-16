//! Client for the installer protocol. A scan never creates files or accesses the network.
use crate::{catalog::catalog, runtime_process};
use serde_json::Value;
use std::{
    io::Write,
    path::Path,
    process::Stdio,
    sync::mpsc,
    time::{Duration, Instant},
};

const INSTALLER: &str = include_str!("../../support/model_install.py");

pub(crate) fn run(
    root: &Path,
    action: &str,
    id: &str,
    state: &Value,
    interrupted: impl Fn() -> bool,
    progress: impl Fn(Value),
) -> Result<Value, String> {
    let python = runtime_process::runtime_python();
    let mut command = if action == "install" {
        runtime_process::download_command(&python)
    } else {
        runtime_process::local_command(&python)
    };
    command
        .args(["-I", "-B", "-u", "-c", INSTALLER])
        .arg(root)
        .args([action, id]);
    if action == "remove" {
        for key in ["active", "previous"] {
            if let Some(id) = super::selected_id(state, key) {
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
    let mut process = runtime_process::Process::spawn(&mut command)?;
    let catalog = catalog()?;
    writeln!(
        process.child.stdin.take().ok_or("설치기 입력 연결 실패")?,
        "{catalog}"
    )
    .map_err(|_| "설치기에 연결할 수 없습니다.")?;
    let lines =
        runtime_process::line_channel(process.child.stdout.take().ok_or("설치기 출력 연결 실패")?);
    let start = Instant::now();
    let mut last = Instant::now() - Duration::from_secs(1);
    let mut stage = String::new();
    let mut result = None;
    loop {
        if action != "cancel" && action != "scan" && interrupted() {
            return Err("작업 중단".into());
        }
        if start.elapsed() > Duration::from_secs(if action == "scan" { 10 } else { 7200 }) {
            return Err("시간이 초과되었습니다. 이어받기를 선택하세요.".into());
        }
        match lines.recv_timeout(Duration::from_millis(80)) {
            Ok(line) => {
                let value: Value =
                    serde_json::from_slice(&line?).map_err(|_| "설치 상태를 읽지 못했습니다.")?;
                if value["profiles"].is_array() {
                    result = Some(value);
                } else if value["stage"] == "error" {
                    return Err(value["message"].as_str().unwrap_or("설치 오류").into());
                } else if value["stage"] != stage
                    || value["received"] == value["total"]
                    || last.elapsed() >= Duration::from_millis(150)
                {
                    stage = value["stage"].as_str().unwrap_or_default().to_owned();
                    progress(value);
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
