//! The app re-enters its own binary for each model operation. A stuck network
//! read or a long hash can be interrupted without leaving a writer running.
use crate::{catalog::catalog, runtime_process};
use cue_model_store::Request;
use serde_json::{Value, json};
use std::{
    env,
    io::{self, Write},
    path::Path,
    process::Stdio,
    sync::mpsc,
    time::{Duration, Instant},
};

pub(crate) const SNAPSHOT_CHANGED: &str = "모델 목록이 변경되었습니다. 앱을 다시 시작하세요.";
pub(crate) const TIMEOUT: &str = "모델 작업 시간이 초과되었습니다. 다시 시도하세요.";

// Older workers interpret --catalog-digest as the action and reject it before
// opening the store. The caller must undo its reservation just as for a mismatch.
fn digest_worker_error(request: &Request<'_>, message: &Value) -> String {
    match message.as_str() {
        Some("지원하지 않는 모델 작업입니다.")
            if request.transfers() || matches!(request.action, "scan" | "verify") =>
        {
            SNAPSHOT_CHANGED
        }
        Some(message) => message,
        None => "설치 오류",
    }
    .into()
}

fn emit(value: Value) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{value}")?;
    stdout.flush()
}

fn execute() -> Result<Value, String> {
    let mut args = env::args_os().skip(2);
    let root = args.next().ok_or("모델 보관 위치를 확인하세요.")?;
    let arguments = args
        .map(|s| s.into_string().map_err(|_| "모델 작업을 확인하세요."))
        .collect::<Result<Vec<_>, _>>()?;
    let arguments = if arguments.first().is_some_and(|a| a == "--catalog-digest") {
        if arguments.get(1).map(String::as_str) != Some(crate::catalog::snapshot()?) {
            return Err(SNAPSHOT_CHANGED.into());
        }
        &arguments[2..]
    } else {
        arguments.as_slice()
    };
    let action = arguments.first().ok_or("모델 작업을 확인하세요.")?.as_str();
    let id = arguments.get(1).map(String::as_str).unwrap_or_default();
    let token = arguments.get(2).map(String::as_str);
    let protected: Vec<_> = arguments.iter().skip(3).map(String::as_str).collect();
    let request = Request {
        action,
        id,
        token,
        protected: &protected,
    };
    // The worker accepts identifiers only. Arbitrary URLs, file pins and
    // catalog overrides cannot be supplied through the command line or stdin.
    cue_model_store::run(Path::new(&root), catalog()?, request, emit)
}

/// Hidden worker entry point. The normal application and UI never initialize.
pub(crate) fn worker() -> i32 {
    match execute() {
        Ok(scan) => i32::from(emit(scan).is_err()),
        Err(message) => {
            let _ = emit(json!({
                "stage":"error", "message":message,
                "received":0, "total":0, "speed":0, "eta":0
            }));
            1
        }
    }
}

pub(crate) fn run(
    root: &Path,
    action: &str,
    id: &str,
    interrupted: impl Fn() -> bool,
    progress: impl Fn(Value),
) -> Result<Value, String> {
    run_with_token(root, action, id, None, interrupted, progress)
}

pub(crate) fn run_with_token(
    root: &Path,
    action: &str,
    id: &str,
    removal_token: Option<&str>,
    interrupted: impl Fn() -> bool,
    progress: impl Fn(Value),
) -> Result<Value, String> {
    let request = Request {
        action,
        id,
        token: removal_token,
        protected: &[],
    };
    let cancelled = || {
        !matches!(
            action,
            "cancel"
                | "scan"
                | "remove"
                | "remove_current"
                | "remove_components"
                | "clear"
                | "clear_partials"
        ) && interrupted()
    };
    if cancelled() {
        return Err("작업 중단".into());
    }
    // The unit test executable runs libtest instead of the app's main.
    if cfg!(test) {
        return cue_model_store::run(root, catalog()?, request, |value| {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            progress(value);
            Ok(())
        });
    }
    let executable = env::current_exe().map_err(|_| "설치기를 찾을 수 없습니다.")?;
    let mut command = if request.transfers() {
        runtime_process::download_command(&executable)
    } else {
        runtime_process::local_command(&executable)
    };
    command.arg("--model-store").arg(root).args([
        "--catalog-digest",
        crate::catalog::snapshot()?,
        action,
        id,
    ]);
    if matches!(action, "remove" | "remove_current" | "remove_components") {
        command.arg(removal_token.ok_or("삭제할 파일을 다시 확인하세요.")?);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut process = runtime_process::Process::spawn(&mut command)?;
    let lines =
        runtime_process::line_channel(process.child.stdout.take().ok_or("설치기 출력 연결 실패")?);
    let (timeout, message) = if action == "scan" {
        (10, "모델 목록 확인 시간이 초과되었습니다. 다시 분석하세요.")
    } else {
        (7200, TIMEOUT)
    };
    let start = Instant::now();
    let mut last = Instant::now() - Duration::from_secs(1);
    let mut stage = String::new();
    let mut result = None;
    loop {
        if cancelled() {
            return Err("작업 중단".into());
        }
        if start.elapsed() > Duration::from_secs(timeout) {
            return Err(message.into());
        }
        match lines.recv_timeout(Duration::from_millis(80)) {
            Ok(line) => {
                let value: Value =
                    serde_json::from_slice(&line?).map_err(|_| "설치 상태를 읽지 못했습니다.")?;
                if value["profiles"].is_array() {
                    result = Some(value);
                } else if value["stage"] == "error" {
                    return Err(digest_worker_error(&request, &value["message"]));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_worker_rejection_maps_to_a_catalog_conflict_before_rollback() {
        let old = json!({"stage":"error","message":"지원하지 않는 모델 작업입니다.",
            "received":0,"total":0,"speed":0,"eta":0});
        let error = |action, message: &Value| {
            digest_worker_error(
                &Request {
                    action,
                    id: "light",
                    token: None,
                    protected: &[],
                },
                message,
            )
        };
        for action in ["install", "stage", "download", "trial", "verify", "scan"] {
            assert_eq!(error(action, &old["message"]), SNAPSHOT_CHANGED);
        }
        assert_eq!(
            error("unknown", &old["message"]),
            old["message"].as_str().unwrap()
        );
        for message in [
            SNAPSHOT_CHANGED,
            TIMEOUT,
            "모델 파일 크기가 다릅니다. 다시 설치하세요.",
        ] {
            assert_eq!(error("install", &json!(message)), message);
        }
        assert_eq!(error("install", &Value::Null), "설치 오류");
    }
}
