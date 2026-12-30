//! Local worker lifetime, network isolation and bounded line protocol.
use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::mpsc,
    thread,
};
#[cfg(unix)]
use std::{os::unix::process::CommandExt, time::Duration};

const MAX_LINE: usize = 1_500_000;

#[cfg(unix)]
fn disable_core_dumps() -> std::io::Result<()> {
    let limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: The limit is initialized and lives through the call.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn run_worker(worker: fn() -> i32) -> ! {
    #[cfg(unix)]
    {
        if disable_core_dumps().is_err() {
            std::process::exit(1);
        }
        // A model may be inside a long native decode when its parent exits
        // and cannot observe stdin EOF. Windows uses a kill-on-close job.
        // SAFETY: getppid has no arguments or preconditions.
        let parent = unsafe { libc::getppid() };
        if parent <= 1 {
            std::process::exit(1);
        }
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(500));
                // SAFETY: Only read our own parent process identifier.
                if unsafe { libc::getppid() } != parent {
                    std::process::exit(1);
                }
            }
        });
    }
    std::process::exit(worker())
}

/// Every model process and its descendants share a dedicated group. Timeout,
/// normal stop, installer error, and Models::drop all reap owned children.
pub(crate) struct Process {
    pub(crate) child: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

impl Process {
    pub(crate) fn spawn(command: &mut Command) -> Result<Self, String> {
        // A pre_exec hook forces fork on macOS, where libSystem can abort in
        // the child of a multithreaded host. Inherit the limit via posix_spawn.
        #[cfg(target_os = "macos")]
        disable_core_dumps().map_err(|e| format!("코어 덤프를 비활성화할 수 없습니다: {e}"))?;
        #[cfg(unix)]
        command.process_group(0);
        let child = command
            .spawn()
            .map_err(|e| format!("로컬 런타임을 시작할 수 없습니다: {e}"))?;
        #[cfg(windows)]
        let mut child = child;
        #[cfg(windows)]
        let job = crate::job::attach(&mut child)?;
        Ok(Self {
            child,
            #[cfg(windows)]
            _job: job,
        })
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            let group = -(self.child.id() as i32);
            // Keep termination scoped to the process group created in spawn.
            // A completed scan normally has no group left at this point.
            // SAFETY: Signal numbers and the negative child PGID are valid.
            if unsafe { libc::kill(group, libc::SIGTERM) } == 0 {
                let until = std::time::Instant::now() + Duration::from_millis(100);
                loop {
                    let _ = self.child.try_wait();
                    // SAFETY: Signal zero tests for surviving descendants.
                    if unsafe { libc::kill(group, 0) } != 0 {
                        break;
                    }
                    if std::time::Instant::now() >= until {
                        // SAFETY: This is the same dedicated group.
                        unsafe { libc::kill(group, libc::SIGKILL) };
                        break;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn line_channel(
    reader: impl Read + Send + 'static,
) -> mpsc::Receiver<Result<Vec<u8>, String>> {
    line_channel_with_wake(reader, || {})
}

pub(crate) fn line_channel_with_wake(
    reader: impl Read + Send + 'static,
    wake: impl Fn() + Send + 'static,
) -> mpsc::Receiver<Result<Vec<u8>, String>> {
    let (tx, rx) = mpsc::sync_channel(4);
    thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        loop {
            let mut line = Vec::new();
            match reader
                .by_ref()
                .take(MAX_LINE as u64 + 1)
                .read_until(b'\n', &mut line)
            {
                Ok(0) => break,
                Ok(_) if line.len() > MAX_LINE => {
                    let _ = tx.send(Err("로컬 작업자 출력이 제한을 넘었습니다.".into()));
                    break;
                }
                Ok(_) => {
                    if tx.send(Ok(line)).is_err() {
                        break;
                    }
                    wake();
                }
                Err(_) => {
                    let _ = tx.send(Err("로컬 작업자 출력 연결이 끊겼습니다.".into()));
                    break;
                }
            }
        }
    });
    rx
}

// The installer is the only worker with an unrestricted network path.
// Apply the policy before loading any library so child processes inherit it.
#[cfg(target_os = "macos")]
const OFFLINE: &str = r#"(version 1)
(allow default)
(deny network*)
(deny mach-lookup (global-name "com.apple.dnssd.service"))"#;

#[cfg(target_os = "macos")]
const LOCAL_SOCKET: &str = r#"(version 1)
(allow default)
(deny network*)
(deny mach-lookup (global-name "com.apple.dnssd.service"))
(allow network* (local unix-socket) (remote unix-socket))"#;

pub(crate) fn local_command(executable: &Path) -> Command {
    inference_command(executable, false)
}

pub(crate) fn inference_command(executable: &Path, local_socket: bool) -> Command {
    #[cfg(target_os = "macos")]
    {
        // Never retry unsandboxed if the system refuses the policy.
        let mut command = Command::new("/usr/bin/sandbox-exec");
        command
            .args(["-p", if local_socket { LOCAL_SOCKET } else { OFFLINE }])
            .arg(executable);
        configure(command)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = local_socket;
        configure(Command::new(executable))
    }
}

pub(crate) fn download_command(executable: &Path) -> Command {
    configure(Command::new(executable))
}

// A terminal-launched app can inherit a provider login. The desktop host,
// local models and installer never need it, including for model downloads.
fn exclude_runtime_variable(key: &str) -> bool {
    let name = key.to_ascii_uppercase();
    [
        "PYTHON",
        "LLAMA_",
        "GGML_",
        "AIP_",
        "MLX_",
        "DYLD_",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "HF_",
        "HUGGING_FACE_",
        "CLAUDE_",
        "ANTHROPIC_",
        "CODEX_",
        "OPENAI_",
        "GEMINI_",
        "AGY_",
        "ANTIGRAVITY_",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
        || matches!(
            name.as_str(),
            "GOOGLE_API_KEY" | "GOOGLE_APPLICATION_CREDENTIALS"
        )
        || name.ends_with("_PROXY")
}

fn configure(mut command: Command) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    for (key, _) in std::env::vars_os() {
        if exclude_runtime_variable(&key.to_string_lossy()) {
            command.env_remove(&key);
        }
    }
    command
        .env("DO_NOT_TRACK", "1")
        .env("GGML_NO_BACKTRACE", "1");
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        #[cfg(target_os = "linux")]
        let owner = std::process::id();
        // SAFETY: The pre-exec closure runs only async-signal-safe system
        // calls. No allocation, locks, or access to the environment here.
        unsafe {
            command.pre_exec(move || {
                disable_core_dumps()?;
                #[cfg(target_os = "linux")]
                {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() as u32 != owner {
                        return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
                    }
                }
                Ok(())
            });
        }
    }
    command
}

/// Runtime code is only loaded next to the executable. Never use a model
/// directory, shell search path, or the working directory as a code source.
pub(crate) fn resources() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?;
    #[cfg(target_os = "macos")]
    if parent.file_name()? == "MacOS" {
        return Some(parent.parent()?.join("Resources"));
    }
    #[cfg(any(test, debug_assertions))]
    {
        let local = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/native-resources");
        if local.is_dir() && !parent.join("resources").exists() {
            return Some(local);
        }
    }
    Some(parent.join("resources"))
}

pub(crate) fn server_path() -> Option<PathBuf> {
    Some(resources()?.join(if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    }))
}

pub(crate) fn worker_path() -> Result<PathBuf, String> {
    #[cfg(test)]
    if let Some(exe) = std::env::var_os("CUETHREAD_TEST_EXECUTABLE") {
        let exe = PathBuf::from(exe);
        return (exe.is_absolute() && exe.is_file())
            .then_some(exe)
            .ok_or_else(|| "테스트할 실행 파일을 찾지 못했습니다.".to_owned());
    }
    std::env::current_exe().map_err(|_| "앱의 실행 파일을 찾지 못했습니다.".to_owned())
}

pub(crate) fn native_library(stem: &str) -> Result<libloading::Library, String> {
    let error = "앱에 포함된 음성 처리 라이브러리를 열지 못했습니다.";
    let allowed = matches!(
        stem,
        "ct_mlx" | "ct_whisper" | "libsherpa-onnx-c-api" | "sherpa-onnx-c-api"
    );
    #[cfg(all(feature = "model-lab", target_os = "macos", target_arch = "aarch64"))]
    let allowed = allowed || stem == "ct_cohere_lab";
    if !allowed {
        return Err(error.into());
    }
    let base = resources().ok_or(error)?;
    let directory = base.join("runtime");
    let file = directory
        .join(stem)
        .with_extension(std::env::consts::DLL_EXTENSION);
    if !file.is_absolute() || file.is_symlink() || directory.is_symlink() || !file.is_file() {
        return Err(error.into());
    }
    #[cfg(windows)]
    {
        // SAFETY: Restrict DLL resolution to the application's library directory
        // and System32. The import name is fixed and the path is absolute.
        use windows_sys::Win32::System::LibraryLoader::{
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
        };
        unsafe {
            libloading::os::windows::Library::load_with_flags(
                &file,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map(Into::into)
        .map_err(|_| error.to_owned())
    }
    #[cfg(not(windows))]
    {
        // SAFETY: Only load the application's native libraries. Their function
        // pointers remain local to the owning process and live library handle.
        unsafe { libloading::Library::new(file) }.map_err(|_| error.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_workers_start_without_fork_and_inherit_core_limits() {
        use std::process::Stdio;

        const CASE: &str =
            "runtime_process::tests::macos_workers_start_without_fork_and_inherit_core_limits";
        const ROLE: &str = "CUETHREAD_TEST_SPAWN_ROLE";
        let exe = std::env::current_exe().unwrap();
        let args = ["--exact", CASE, "--nocapture"];
        match std::env::var(ROLE).as_deref() {
            Ok("worker") => {
                let mut limit = libc::rlimit {
                    rlim_cur: 1,
                    rlim_max: 1,
                };
                // SAFETY: The output buffer is valid and the ID queries take no arguments.
                unsafe {
                    assert_eq!(libc::getrlimit(libc::RLIMIT_CORE, &mut limit), 0);
                    assert_eq!(libc::getpgrp(), libc::getpid());
                }
                assert_eq!((limit.rlim_cur, limit.rlim_max), (0, 0));
            }
            Ok("owner") => {
                // The hook has process scope. Only the disposable owner installs it.
                type Hook = Option<extern "C" fn()>;
                unsafe extern "C" {
                    fn pthread_atfork(prepare: Hook, parent: Hook, child: Hook) -> libc::c_int;
                }
                extern "C" fn reject_fork() {
                    // SAFETY: Fail before macOS runs the child-side atfork handlers.
                    unsafe { libc::_exit(77) }
                }
                // SAFETY: The callback has the system ABI and lives for the process lifetime.
                assert_eq!(unsafe { pthread_atfork(Some(reject_fork), None, None) }, 0);
                let temp = tempfile::tempdir().unwrap();
                for mut command in [
                    local_command(&exe),
                    inference_command(&exe, true),
                    download_command(&exe),
                ] {
                    command
                        .args(args)
                        .env(ROLE, "worker")
                        .current_dir(temp.path())
                        .stdin(Stdio::piped());
                    let mut process = Process::spawn(&mut command).unwrap();
                    assert!(process.child.wait().unwrap().success());
                }
            }
            _ => {
                let result = Command::new(exe)
                    .args(args)
                    .env(ROLE, "owner")
                    .output()
                    .unwrap();
                assert_ne!(result.status.code(), Some(77), "worker launch called fork");
                assert!(
                    result.status.success(),
                    "{}",
                    String::from_utf8_lossy(&result.stderr)
                );
                assert_eq!(
                    String::from_utf8_lossy(&result.stdout)
                        .matches("1 passed")
                        .count(),
                    4
                );
            }
        }
    }

    #[test]
    fn a_busy_worker_exits_if_its_owner_is_force_quit() {
        use std::{io::Write, process::Stdio, time::Duration};

        const CASE: &str = "runtime_process::tests::a_busy_worker_exits_if_its_owner_is_force_quit";
        const ROLE: &str = "CUETHREAD_TEST_OWNER_ROLE";
        let command = |role| {
            let mut c = Command::new(std::env::current_exe().unwrap());
            c.args(["--exact", CASE, "--nocapture"]).env(ROLE, role);
            c
        };
        match std::env::var(ROLE).as_deref() {
            Ok("worker") => run_worker(|| {
                // Simulate a native model call that cannot observe stdin EOF.
                let mut out = std::io::stdout().lock();
                writeln!(out, "worker-in-decode").unwrap();
                out.flush().unwrap();
                thread::sleep(Duration::from_secs(15));
                1
            }),
            Ok("owner") => {
                let mut worker = Process::spawn(&mut configure(command("worker"))).unwrap();
                let _ = worker.child.wait();
                return;
            }
            _ => {}
        }

        // Only our two subprocesses own the pipe's write end. EOF after killing
        // the owner proves that no decoders survived, without polling global PIDs.
        let mut owner = command("owner").stdout(Stdio::piped()).spawn().unwrap();
        let stdout = owner.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if line.unwrap().ends_with("worker-in-decode") {
                    let _ = tx.send(true);
                }
            }
            let _ = tx.send(false);
        });
        let started = rx.recv_timeout(Duration::from_secs(10));
        let _ = owner.kill();
        let _ = owner.wait();
        assert_eq!(started, Ok(true));
        assert_eq!(rx.recv_timeout(Duration::from_secs(4)), Ok(false));
    }

    #[test]
    fn ordinary_workers_do_not_inherit_provider_credentials_or_proxies() {
        for key in [
            "CLAUDE_CODE_OAUTH_TOKEN",
            "LLAMA_ARG_MODEL_URL",
            "AIP_MODE",
            "aip_http_port",
            "GGML_BACKEND_PATH",
            "DYLD_INSERT_LIBRARIES",
            "LD_PRELOAD",
            "Anthropic_Api_Key",
            "openai_api_key",
            "CODEX_HOME",
            "Gemini_Api_Key",
            "GOOGLE_API_KEY",
            "google_application_credentials",
            "AGY_AUTH_TOKEN",
            "Antigravity_Api_Key",
            "HF_TOKEN",
            "PYTHONPATH",
            "Https_Proxy",
        ] {
            assert!(exclude_runtime_variable(key));
        }
        for key in [
            "HOME",
            "PATH",
            "CUETHREAD_MODEL_HOME",
            "GOOGLE_CLOUD_PROJECT",
            "DISPLAY",
            "USERPROFILE",
        ] {
            assert!(!exclude_runtime_variable(key));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn inference_and_descendants_cannot_use_ip_even_on_loopback() {
        use std::{
            io::ErrorKind,
            net::{SocketAddr, TcpStream, UdpSocket},
        };
        const DEPTH: &str = "CUE_SANDBOX_TEST_DEPTH";
        const CASE: &str =
            "runtime_process::tests::inference_and_descendants_cannot_use_ip_even_on_loopback";
        let exe = std::env::current_exe().unwrap();
        let launch = |mut command: Command, depth: &str| {
            let output = command
                .args(["--exact", CASE, "--nocapture"])
                .env(DEPTH, depth)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        if let Ok(depth) = std::env::var(DEPTH) {
            for target in ["127.0.0.1:9", "[::1]:9"] {
                let addr: SocketAddr = target.parse().unwrap();
                let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(1)).unwrap_err();
                assert_eq!(tcp.kind(), ErrorKind::PermissionDenied);
                let udp = UdpSocket::bind(SocketAddr::new(addr.ip(), 0))
                    .and_then(|s| s.send_to(&[], addr))
                    .unwrap_err();
                assert_eq!(udp.kind(), ErrorKind::PermissionDenied);
            }
            if depth == "1" {
                launch(Command::new(exe), "2");
            }
            return;
        }
        for local_socket in [false, true] {
            launch(inference_command(&exe, local_socket), "1");
        }
    }
}
