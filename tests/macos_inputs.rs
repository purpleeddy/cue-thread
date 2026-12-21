//! Exercise the native input bridge using synthetic taps, key states and audio
//! buffers. The Swift fixture never starts hardware or requests permissions.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::{
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn run(command: &mut Command, timeout: Duration) {
    let mut child = command
        .stdin(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap_or_else(|e| panic!("Cannot start {command:?}: {e}"));
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{command:?} exited with {status}");
            return;
        }
        if start.elapsed() >= timeout {
            // SAFETY: The child heads its own process group and has not been
            // reaped. Stop its compiler subprocesses before removing the tempdir.
            if unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) } != 0 {
                let _ = child.kill();
            }
            let _ = child.wait();
            panic!("{command:?} exceeded {timeout:?}");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn macos_inputs() {
    let version = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .unwrap();
    assert!(version.status.success());
    let version = String::from_utf8(version.stdout).unwrap();
    let major = version.trim().split('.').next().unwrap();
    if major.parse::<u32>().unwrap() < 26 {
        eprintln!("Skipping native input tests on macOS versions before 26");
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let program = temp.path().join("test_inputs");
    run(
        Command::new("/usr/bin/xcrun")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "swiftc",
                "-swift-version",
                "5",
                "-target",
                "arm64-apple-macosx26.0",
                "-parse-as-library",
                "native/Audio.swift",
                "native/Device.swift",
                "native/Shortcut.swift",
                "native/Window.swift",
                "tests/native/test_inputs.swift",
                "-module-cache-path",
            ])
            .arg(temp.path().join("swift-cache"))
            .arg("-o")
            .arg(&program),
        Duration::from_secs(120),
    );
    run(
        Command::new(program).current_dir(temp.path()),
        Duration::from_secs(30),
    );
}
