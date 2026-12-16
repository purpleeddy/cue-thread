//! Shared local Python runtime, worker lifetime and bounded line protocol.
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

/// Every model process and its descendants share a dedicated group. Timeout,
/// normal stop, installer error, and Models::drop all reap owned children.
pub(crate) struct Process {
    pub(crate) child: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

impl Process {
    pub(crate) fn spawn(command: &mut Command) -> Result<Self, String> {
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
            unsafe extern "C" {
                fn kill(pid: i32, signal: i32) -> i32;
            }
            let group = -(self.child.id() as i32);
            // TERM first, then a bounded KILL even if Python has already exited:
            // a llama-server grandchild may still hold the group open.
            unsafe {
                kill(group, 15);
            }
            thread::sleep(Duration::from_millis(100));
            unsafe {
                kill(group, 9);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn line_channel(
    reader: impl Read + Send + 'static,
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
// Apply the policy before loading Python so native modules and children inherit it.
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

fn configure(mut command: Command) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
        command.args(["-X", "utf8"]);
    }
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.starts_with("PYTHON")
            || name.starts_with("LLAMA_")
            || name.starts_with("HF_")
            || name.starts_with("HUGGING_FACE_")
            || name.to_ascii_lowercase().ends_with("_proxy")
        {
            command.env_remove(&key);
        }
    }
    command
        .env("HF_HUB_OFFLINE", "1")
        .env("HF_HUB_DISABLE_TELEMETRY", "1")
        .env("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1")
        .env("TRANSFORMERS_OFFLINE", "1")
        .env("DO_NOT_TRACK", "1")
        .env("TOKENIZERS_PARALLELISM", "false");
    command
}

pub(crate) fn resources() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?;
    #[cfg(not(target_os = "macos"))]
    return Some(parent.join("resources"));
    #[cfg(target_os = "macos")]
    (parent.file_name()? == "MacOS").then(|| parent.parent().unwrap().join("Resources"))
}

pub(crate) fn runtime_python() -> PathBuf {
    if let Some(base) = resources() {
        let executable = base.join(if cfg!(windows) {
            "runtime/python.exe"
        } else {
            "runtime/bin/python3"
        });
        if cfg!(target_os = "macos") || base.join("runtime").is_dir() {
            return executable;
        }
    }
    std::env::var_os("CUETHREAD_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "python.exe"
            } else {
                "python3"
            }
            .into()
        })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn inference_and_descendants_cannot_use_ip_even_on_loopback() {
        // No user data, public destination, DNS, or Python audit hook is used.
        let checks = r#"
import errno, socket
for family, host in ((socket.AF_INET, "127.0.0.1"), (socket.AF_INET6, "::1")):
    for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM):
        try:
            with socket.socket(family, kind) as s:
                s.settimeout(1)
                if kind == socket.SOCK_STREAM:
                    s.connect((host, 9))
                else:
                    s.sendto(b"", (host, 9))
        except PermissionError as e:
            assert e.errno in (errno.EACCES, errno.EPERM)
        else:
            raise AssertionError("unexpected IP access")
"#;
        for local_socket in [false, true] {
            let result = inference_command(Path::new("/usr/bin/python3"), local_socket)
                .args(["-I", "-B", "-c", "import sys,subprocess; exec(sys.argv[1]); subprocess.run([sys.executable, '-I', '-B', '-c', sys.argv[1]], check=True)",checks])
                .output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
}
