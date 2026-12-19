//! A single local llama-server is owned by each active translation lane.
//! No URL parsing, proxy, DNS lookup, redirect or transcript on a command line.
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use super::{Cancellation, check_cancellation};
use crate::runtime_process::{Process, inference_command};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(windows)]
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream as Stream};
#[cfg(unix)]
use std::os::unix::{fs::PermissionsExt, net::UnixStream as Stream};

const MAX_HEADER: usize = 16 * 1024;
const MAX_BODY: usize = 128_000;
const WAKE: Duration = Duration::from_millis(50);

pub(in crate::models) struct Server {
    // Drop the process group before deleting the socket directory.
    process: Process,
    endpoint: Endpoint,
    key: String,
    failed: std::cell::Cell<bool>,
    pub(super) replies: super::Replies,
}

#[cfg(unix)]
struct Endpoint(tempfile::TempDir);

#[cfg(unix)]
impl Endpoint {
    fn prepare(command: &mut Command) -> io::Result<Self> {
        // sun_path is short on macOS. A standard temporary directory inside
        // ~/Library can already exceed it before a socket name is appended.
        let parent = if cfg!(target_os = "macos") {
            "/private/tmp"
        } else {
            "/tmp"
        };
        let path = tempfile::Builder::new()
            .prefix("cuethread-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)?;
        command
            .arg("--host")
            .arg(path.path().join("translate.sock"))
            .current_dir(path.path())
            .env("HOME", path.path())
            .env("TMPDIR", path.path());
        Ok(Self(path))
    }
    fn connect(&self) -> io::Result<Stream> {
        Stream::connect(self.0.path().join("translate.sock"))
    }
}

#[cfg(windows)]
struct Endpoint(SocketAddr);

#[cfg(windows)]
impl Endpoint {
    fn prepare(command: &mut Command) -> io::Result<Self> {
        let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let addr = reservation.local_addr()?;
        command
            .args(["--host", "127.0.0.1", "--port"])
            .arg(addr.port().to_string());
        Ok(Self(addr))
    }
    fn connect(&self) -> io::Result<Stream> {
        let stream = Stream::connect_timeout(&self.0, Duration::from_millis(225))?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }
}

impl Server {
    #[cfg(test)]
    pub(in crate::models) fn idle(process: Process) -> Self {
        let endpoint = Endpoint::prepare(&mut Command::new("unused")).unwrap();
        Self {
            process,
            endpoint,
            key: String::new(),
            failed: std::cell::Cell::new(false),
            replies: Default::default(),
        }
    }
    pub(in crate::models) fn start(
        executable: &Path,
        model: &Path,
        cancellation: Option<&Cancellation>,
    ) -> Result<Self, String> {
        if !executable.is_absolute()
            || !executable.is_file()
            || executable.is_symlink()
            || executable.parent().is_none_or(|path| path.is_symlink())
            || model.is_symlink()
            || !model.is_absolute()
            || !model.is_file()
            || model.extension().is_none_or(|ext| ext != "gguf")
        {
            return Err("번역 모델 또는 실행 파일을 찾을 수 없습니다.".into());
        }
        check_cancellation(cancellation)?;
        let mut entropy = [0u8; 32];
        getrandom::fill(&mut entropy).map_err(|_| "번역 연결을 보호할 수 없습니다.")?;
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let key = URL_SAFE_NO_PAD.encode(entropy);
        let mut command = inference_command(executable, true);
        let endpoint = Endpoint::prepare(&mut command)
            .map_err(|_| "기기에서 번역 연결을 준비하지 못했습니다.")?;
        // The pinned server's managed mode exits on stdin EOF, even after a
        // force-quit. This pipe only signals lifetime. Text uses the socket.
        command
            .env("LLAMA_API_KEY", &key)
            .env("LLAMA_SERVER_ROUTER_PORT", "0")
            .arg("--model")
            .arg(model)
            .args([
                "--offline",
                "--no-webui",
                "--jinja",
                "--no-mmproj",
                "--log-disable",
                "--ctx-size",
                "4096",
                "--parallel",
                "1",
                "--n-gpu-layers",
                if cfg!(target_os = "macos") { "99" } else { "0" },
                "--cache-ram",
                "0",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // The Apple Silicon build offloads the full model to Metal. Extra
        // host threads consume CPU alongside capture and ASR without helping
        // the single translation slot. Keep the CPU backend's own defaults.
        #[cfg(target_os = "macos")]
        command.args(["--threads", "1", "--threads-batch", "1"]);
        let mut server = Self {
            process: Process::spawn(&mut command)?,
            endpoint,
            key,
            failed: std::cell::Cell::new(false),
            replies: Default::default(),
        };
        let start = Instant::now();
        loop {
            check_cancellation(cancellation)?;
            if server
                .process
                .child
                .try_wait()
                .map_err(|_| "번역 엔진을 확인하지 못했습니다.")?
                .is_some()
            {
                return Err(
                    "번역 엔진을 시작할 수 없습니다. 모델 파일과 여유 메모리를 확인하세요.".into(),
                );
            }
            if start.elapsed() > Duration::from_secs(80) {
                return Err("번역 모델을 불러오는 시간이 초과되었습니다.".into());
            }
            if server
                .call(None, Duration::from_secs(1), cancellation)
                .is_ok_and(|v| v["status"] == "ok")
            {
                return Ok(server);
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn call(
        &self,
        body: Option<Value>,
        timeout: Duration,
        cancellation: Option<&Cancellation>,
    ) -> io::Result<Value> {
        let start = Instant::now();
        let mut stream = self.endpoint.connect()?;
        #[cfg(windows)]
        windows::verify_peer(&stream, &self.process.child)?;
        #[cfg(unix)]
        unix::verify_peer(&stream, self.process.child.id())?;
        stream.set_write_timeout(Some(timeout.min(Duration::from_secs(2))))?;
        let packet = if let Some(request) = body {
            let data = request.to_string();
            format!(
                "POST /v1/chat/completions HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                self.key,
                data.len()
            )
        } else {
            "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n".to_owned()
        };
        if cancellation.is_some_and(Cancellation::cancelled) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        stream.write_all(packet.as_bytes())?;
        let mut response = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            if cancellation.is_some_and(Cancellation::cancelled) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let left = timeout
                .checked_sub(start.elapsed())
                .filter(|t| !t.is_zero())
                .ok_or(io::ErrorKind::TimedOut)?;
            stream.set_read_timeout(Some(left.min(WAKE)))?;
            let n = match stream.read(&mut buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                other => other?,
            };
            if n == 0 {
                break;
            }
            if response.len() + n > MAX_BODY + MAX_HEADER + 4 {
                return Err(io::Error::other("oversized reply"));
            }
            response.extend_from_slice(&buf[..n]);
        }
        parse_reply(&response)
    }

    pub(in crate::models) fn failed(&self) -> bool {
        self.failed.get()
    }

    pub(super) fn complete(
        &self,
        prompt: &str,
        timeout: Duration,
        cancellation: Option<&Cancellation>,
    ) -> io::Result<String> {
        // Permit reuse of an identical prefix only in this server's one live
        // slot. --cache-ram 0 disables the separate prompt history store.
        let request = json!({"messages":[{"role":"user","content":prompt}],
            "stream":false,"temperature":0,"top_p":0.6,"top_k":20,"repeat_penalty":1.05,
            "max_tokens":768,"cache_prompt":true});
        let result = self
            .call(Some(request), timeout, cancellation)
            .inspect_err(|_| self.failed.set(true))?;
        let choice = &result["choices"][0];
        if choice["finish_reason"] != "stop" {
            return Err(io::Error::other("incomplete response"));
        }
        choice["message"]["content"]
            .as_str()
            .map(|s| s.trim().to_owned())
            .ok_or_else(|| io::Error::other("missing text"))
    }
}

fn parse_reply(response: &[u8]) -> io::Result<Value> {
    let invalid = || io::Error::other("invalid local response");
    let reply = std::str::from_utf8(response).map_err(|_| invalid())?;
    let (head, body) = reply.split_once("\r\n\r\n").ok_or_else(invalid)?;
    if !head.starts_with("HTTP/1.1 200 ") || head.len() > MAX_HEADER || body.len() > MAX_BODY {
        return Err(invalid());
    }
    let mut length = None;
    for line in head.lines().skip(1) {
        let (name, value) = line.split_once(':').ok_or_else(invalid)?;
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(invalid());
        }
        if name.eq_ignore_ascii_case("content-length") {
            let size = value.trim().parse::<usize>().map_err(|_| invalid())?;
            if length.replace(size).is_some() {
                return Err(invalid());
            }
        }
    }
    if length.is_some_and(|n| n != body.len()) {
        return Err(invalid());
    }
    Ok(serde_json::from_str(body)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_utf8_octets_and_refuses_redirection_partial_or_ambiguous_messages() {
        let body = r#"{"text":"한글"}"#;
        let ok = format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(parse_reply(ok.as_bytes()).unwrap()["text"], "한글");
        for reply in [
            ok.replace("200 OK", "301 Moved"),
            ok.replace("200 OK", "2000 OK"),
            ok.replace("한글", "한"),
            ok.replace("content-length", "Content-Length: 100\r\ncontent-length"),
            ok.replace(
                "content-length",
                "Transfer-Encoding: chunked\r\ncontent-length",
            ),
            ok.replace("한글", &"a".repeat(MAX_BODY)),
        ] {
            assert!(parse_reply(reply.as_bytes()).is_err());
        }
        assert!(parse_reply(&[0xff, 0xfe]).is_err());
    }

    #[test]
    #[ignore = "requires CUETHREAD_TEST_GGUF and the packaged local llama-server"]
    fn catalog_auth_glossary_and_parent_pipe() {
        let gguf = std::path::PathBuf::from(std::env::var_os("CUETHREAD_TEST_GGUF").unwrap());
        let executable = crate::runtime_process::server_path().unwrap();
        let mut server = Server::start(&executable, &gguf, None).unwrap();
        let mut stream = server.endpoint.connect().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream.write_all(b"POST /v1/chat/completions HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
        let mut response = Vec::new();
        stream.take(16_384).read_to_end(&mut response).unwrap();
        assert!(
            response.starts_with(b"HTTP/1.1 401 "),
            "unauthenticated completion was not rejected"
        );
        let requests: Vec<crate::models::hy::Request> =
            serde_json::from_str(include_str!("../../../tests/fixtures/glossary.json")).unwrap();
        let mut misses = Vec::new();
        let mut durations = Vec::new();
        for (i, request) in requests.iter().enumerate() {
            let started = Instant::now();
            let text = server.translate(request, None).unwrap();
            durations.push(started.elapsed().as_millis());
            if !request
                .terminology
                .iter()
                .all(|(_, spelling)| text.contains(spelling))
            {
                misses.push(i + 1);
            }
        }
        durations.sort_unstable();
        eprintln!(
            "Glossary spellings {}/{} · p50 {} ms · p95 {} ms",
            requests.len() - misses.len(),
            requests.len(),
            durations[durations.len() / 2],
            durations[(durations.len() * 95).div_ceil(100) - 1]
        );
        // A forced application exit closes the very same pipe on the OS side.
        drop(server.process.child.stdin.take().unwrap());
        let deadline = Instant::now() + Duration::from_secs(5);
        while server.process.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "server outlived its owner");
            thread::sleep(WAKE);
        }
        assert!(
            misses.is_empty(),
            "verify glossary entries on rows {misses:?}"
        );
    }
}
