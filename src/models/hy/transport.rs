//! A single local llama-server is owned by each active translation lane.
//! No URL parsing, proxy, DNS lookup, redirect or transcript on a command line.
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use super::{Cancellation, Translator, check_cancellation};
use crate::runtime_process::{Process, inference_command};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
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

#[cfg(any(test, feature = "model-lab"))]
struct VerifiedI1 {
    info: std::fs::Metadata,
    sha256: String,
    elapsed: Duration,
    #[cfg(windows)]
    _read_lock: std::fs::File,
}

#[derive(Clone)]
pub(in crate::models) struct Weights {
    path: PathBuf,
    #[cfg(any(test, feature = "model-lab"))]
    i1: Option<std::sync::Arc<VerifiedI1>>,
}

impl Weights {
    pub(in crate::models) fn standard(path: PathBuf) -> Self {
        Self {
            path,
            #[cfg(any(test, feature = "model-lab"))]
            i1: None,
        }
    }

    pub(in crate::models) fn evaluation(
        path: &Path,
        translator: Translator,
    ) -> Result<Self, String> {
        if !path.is_absolute()
            || !path.is_file()
            || path.extension().is_none_or(|ext| ext != "gguf")
        {
            return Err("--hy-model requires an absolute path to a local .gguf file.".into());
        }
        match translator {
            Translator::Hy => {}
            #[cfg(any(test, feature = "model-lab"))]
            Translator::Tri | Translator::Gaon => {}
            #[cfg(any(test, feature = "model-lab"))]
            Translator::HyI1 => {
                let pool =
                    serde_json::from_str(Self::POOL).map_err(|_| "Invalid model lab pool.")?;
                return Self::verified_i1(path, &pool);
            }
        }
        Ok(Self::standard(path.to_owned()))
    }

    pub(in crate::models) fn path(&self) -> &Path {
        &self.path
    }

    fn model_args(&self, command: &mut Command) -> Result<(), String> {
        command.arg("--model").arg(&self.path);
        #[cfg(any(test, feature = "model-lab"))]
        if self.i1.is_some() {
            // A worker can start or restart long after selection. Reject a
            // replaced file without hashing gigabytes in the translation lane.
            self.check_i1_path()?;
            // These community exports advertise EOS 3 instead of 120020.
            command.args(["--override-kv", "tokenizer.ggml.eos_token_id=int:120020"]);
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "model-lab"))]
impl Weights {
    const POOL: &'static str = include_str!("../../../tools/model_lab/pool.json");
    const PIN_ERROR: &'static str =
        "--translator hyi1 requires a GGUF matching exactly one pinned model lab candidate.";

    pub(in crate::models) fn verification(&self) -> Option<(&str, Duration)> {
        self.i1
            .as_ref()
            .map(|pin| (pin.sha256.as_str(), pin.elapsed))
    }

    fn i1_hashes(pool: &Value, size: u64) -> impl Iterator<Item = &str> {
        pool["candidates"]
            .as_object()
            .into_iter()
            .flat_map(|entries| entries.values())
            .filter(move |entry| {
                entry["route"] == "mt"
                    && entry["translator"] == "hyi1"
                    && entry["size"].as_u64() == Some(size)
            })
            .filter_map(|entry| entry["sha256"].as_str())
    }

    fn unchanged(before: &std::fs::Metadata, after: &std::fs::Metadata) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if before.dev() != after.dev()
                || before.ino() != after.ino()
                || before.ctime() != after.ctime()
                || before.ctime_nsec() != after.ctime_nsec()
            {
                return false;
            }
        }
        after.is_file()
            && before.len() == after.len()
            && before
                .modified()
                .is_ok_and(|time| after.modified().ok() == Some(time))
    }

    fn check_i1_path(&self) -> Result<(), &'static str> {
        if let Some(verified) = &self.i1 {
            let current = self.path.symlink_metadata().map_err(|_| Self::PIN_ERROR)?;
            if !Self::unchanged(&verified.info, &current) {
                return Err(Self::PIN_ERROR);
            }
        }
        Ok(())
    }

    fn verified_i1(path: &Path, pool: &Value) -> Result<Self, String> {
        use sha2::{Digest, Sha256};
        let started = Instant::now();
        let info = path.symlink_metadata().map_err(|_| Self::PIN_ERROR)?;
        let size = info.len();
        let mut eligible = Self::i1_hashes(pool, size).peekable();
        if !info.is_file() || size == 0 || eligible.peek().is_none() {
            return Err(Self::PIN_ERROR.into());
        }
        let mut options = std::fs::File::options();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Allow llama-server to read the file. Keep writes and deletion
            // blocked until the last worker drops the verified handle.
            const FILE_SHARE_READ: u32 = 1;
            options.share_mode(FILE_SHARE_READ);
        }
        let file = options.read(true).open(path).map_err(|_| Self::PIN_ERROR)?;
        if !Self::unchanged(&info, &file.metadata().map_err(|_| Self::PIN_ERROR)?) {
            return Err(Self::PIN_ERROR.into());
        }
        let mut sha = Sha256::new();
        let bytes = io::copy(&mut (&file).take(size + 1), &mut sha).map_err(|_| Self::PIN_ERROR)?;
        let digest = format!("{:x}", sha.finalize());
        if bytes != size || eligible.filter(|&pin| pin == digest).count() != 1 {
            return Err(Self::PIN_ERROR.into());
        }
        let weights = Self {
            path: path.to_owned(),
            i1: Some(std::sync::Arc::new(VerifiedI1 {
                info,
                sha256: digest,
                elapsed: started.elapsed(),
                #[cfg(windows)]
                _read_lock: file,
            })),
        };
        // The file we hashed may have been replaced at its original path.
        weights.check_i1_path()?;
        Ok(weights)
    }
}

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
        weights: &Weights,
        cancellation: Option<&Cancellation>,
    ) -> Result<Self, String> {
        let model = weights.path();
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
        weights.model_args(&mut command)?;
        // The pinned server's managed mode exits on stdin EOF, even after a
        // force-quit. This pipe only signals lifetime. Text uses the socket.
        command
            .env("LLAMA_API_KEY", &key)
            .env("LLAMA_SERVER_ROUTER_PORT", "0")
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
        // the single translation slot.
        #[cfg(target_os = "macos")]
        command.args(["--threads", "1", "--threads-batch", "1"]);
        #[cfg(any(target_os = "linux", windows))]
        if let Some(threads) = cue_desktop::inference_limits().and_then(|l| l.threads) {
            let threads = threads.to_string();
            command.args(["--threads", &threads, "--threads-batch", &threads]);
        }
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
                return Err(crate::models::MT_LOAD_TIMEOUT_MESSAGE.into());
            }
            if server
                .call(None, Duration::from_secs(1), cancellation)
                .is_ok_and(|v| v["status"] == "ok")
            {
                // The server opens the GGUF by path after spawn. Discard it
                // if the verified file changed while the model was loading.
                #[cfg(any(test, feature = "model-lab"))]
                weights.check_i1_path()?;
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

    fn i1_fixture() -> Value {
        json!({"candidates":{"test":{
            "route":"mt","translator":"hyi1","size":3,
            "sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        }}})
    }

    #[test]
    fn hy_i1_pool_contains_the_confirmed_iq2_pin() {
        let pool: Value = serde_json::from_str(Weights::POOL).unwrap();
        let digest = "8949c22c19fc7483bcbec9ef1defdcafc865cb9f3911f2fedb70604c40584b2a";
        assert_eq!(pool["candidates"]["hy18i1iq2"]["sha256"], digest);
        assert_eq!(
            Weights::i1_hashes(&pool, 698_484_256)
                .filter(|&pin| pin == digest)
                .count(),
            1
        );
    }

    #[test]
    fn hy_i1_requires_one_matching_mt_pin_and_a_regular_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("model.gguf");
        std::fs::write(&path, b"abc").unwrap();
        assert!(Weights::evaluation(&path, Translator::HyI1).is_err());
        for (key, value) in [
            ("route", json!("asr")),
            ("translator", json!("hy")),
            ("size", json!(4)),
            ("sha256", json!("0".repeat(64))),
            ("sha256", Value::Null),
        ] {
            let mut pool = i1_fixture();
            pool["candidates"]["test"][key] = value;
            assert!(Weights::verified_i1(&path, &pool).is_err(), "{key}");
        }
        let mut pool = i1_fixture();
        pool["candidates"]["duplicate"] = pool["candidates"]["test"].clone();
        assert!(Weights::verified_i1(&path, &pool).is_err());
        #[cfg(unix)]
        {
            let link = tmp.path().join("link.gguf");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(Weights::verified_i1(&link, &i1_fixture()).is_err());
        }
    }

    #[test]
    fn hy_i1_eos_override_is_exclusive_to_verified_weights() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("model.gguf");
        std::fs::write(&path, b"abc").unwrap();
        let args = |weights: &Weights| {
            let mut command = Command::new("unused");
            weights.model_args(&mut command).unwrap();
            let mut args = command.get_args();
            assert_eq!(args.next().unwrap(), "--model");
            assert_eq!(args.next().unwrap(), path.as_os_str());
            args.map(|s| s.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        for translator in [Translator::Hy, Translator::Tri, Translator::Gaon] {
            assert!(args(&Weights::evaluation(&path, translator).unwrap()).is_empty());
        }
        let weights = Weights::verified_i1(&path, &i1_fixture()).unwrap();
        assert_eq!(
            args(&weights),
            ["--override-kv", "tokenizer.ggml.eos_token_id=int:120020"]
        );
        #[cfg(unix)]
        {
            std::fs::write(&path, b"changed").unwrap();
            assert!(weights.model_args(&mut Command::new("unused")).is_err());
        }
    }

    #[test]
    #[cfg(unix)]
    fn hy_i1_rejects_a_same_size_replacement_during_startup() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("model.gguf");
        std::fs::write(&path, b"abc").unwrap();
        let weights = Weights::verified_i1(&path, &i1_fixture()).unwrap();
        weights.model_args(&mut Command::new("unused")).unwrap();

        let replacement = tmp.path().join("next.gguf");
        std::fs::write(&replacement, b"xyz").unwrap();
        std::fs::rename(replacement, &path).unwrap();
        assert_eq!(weights.check_i1_path(), Err(Weights::PIN_ERROR));
    }

    #[test]
    fn hy_i1_reference_rows_and_meeting_metadata_share_verification() {
        use crate::models::Models;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("model.gguf");
        std::fs::write(&path, b"abc").unwrap();
        for translator in [Translator::Hy, Translator::Tri, Translator::Gaon] {
            let models = Models::new()
                .with_translation_evaluation_model(Some(&path), translator)
                .unwrap();
            let mut row = json!({});
            models.record_translation_verification(&mut row);
            assert_eq!(row, json!({}));
        }
        let pool = i1_fixture();
        let models = Models {
            translator: Translator::HyI1,
            eval_hy: Some(Weights::verified_i1(&path, &pool).unwrap()),
            ..Models::new()
        };
        let mut row = json!({});
        models.record_translation_verification(&mut row);
        assert_eq!(row["translator"], "hyi1");
        assert_eq!(
            row["translation_sha256"],
            pool["candidates"]["test"]["sha256"]
        );
        assert!(row["translation_verify_ms"].is_u64());
        let mut metadata = json!({"event":"metadata","translator":"hyi1"});
        models
            .worker_models()
            .record_translation_verification(&mut metadata);
        assert_eq!(
            metadata.as_object_mut().unwrap().remove("event"),
            Some(json!("metadata"))
        );
        assert_eq!(metadata, row);
    }

    #[cfg(windows)]
    #[test]
    fn hy_i1_windows_holds_a_read_share_until_all_workers_release_it() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("model.gguf");
        std::fs::write(&path, b"abc").unwrap();
        let weights = Weights::verified_i1(&path, &i1_fixture()).unwrap();
        let worker = weights.clone();
        drop(weights);
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        assert!(std::fs::File::options().write(true).open(&path).is_err());
        assert!(std::fs::remove_file(&path).is_err());
        worker.model_args(&mut Command::new("unused")).unwrap();
        drop(worker);
        std::fs::write(&path, b"changed").unwrap();
        std::fs::remove_file(&path).unwrap();
    }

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
        let mut server = Server::start(&executable, &Weights::standard(gguf), None).unwrap();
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
