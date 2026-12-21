//! Probe the delivered executable in an empty home, with no installed models.
//! All backends load through the application's own resource discovery code.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{Read, Seek, Write},
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

pub(crate) fn check(app: &Path, resources: &Path) -> Result<()> {
    ensure!(
        app.is_absolute() && resources.is_absolute(),
        "Expected absolute application paths"
    );
    let probe = tempfile::tempdir()?;
    let work = probe.path();
    let report = run(app, work, &["--model-report".as_ref()], &[])?;
    let report: Value = serde_json::from_slice(&report).context("Invalid model scan response")?;
    ensure!(
        report["profiles"].as_array().is_some_and(|v| !v.is_empty()),
        "No local model profiles"
    );

    // No weights or network requests. The probe selects the backend by its
    // expected file marker and also checks the pinned translation server.
    let mode = if cfg!(target_os = "macos") {
        "verify"
    } else {
        "probe"
    };
    for (engine, marker) in [("qwen", "config.json"), ("whisper", "model.bin")] {
        let directory = work.join(engine);
        fs::create_dir(&directory)?;
        fs::write(directory.join(marker), b"")?;
        let reply = run(
            app,
            work,
            &[
                "--recognizer".as_ref(),
                mode.as_ref(),
                directory.as_os_str(),
            ],
            &[],
        )?;
        let result: Value = serde_json::from_slice(&reply)
            .with_context(|| format!("Invalid {engine} probe response"))?;
        ensure!(
            result["hy"] == true && result["qwen"] == true,
            "Recognizer probe failed for {marker}: {result}"
        );
    }

    // Exercise real native ONNX inference on a tiny bundled speech fixture.
    // A subsequent silent request must be independent of the speech request.
    let vad = resources.join("silero_vad.onnx");
    let sample = include_bytes!("../../../support/sample.pcm");
    let mut requests = Vec::new();
    for (id, pcm) in [(1, &sample[..48_000]), (2, &[0; 3_200][..])] {
        writeln!(
            requests,
            "{}",
            json!({"id":id,"isolated":true,"pcm_s16le":STANDARD.encode(pcm)})
        )?;
    }
    let reply = run(
        app,
        work,
        &["--microphone-gate".as_ref(), vad.as_os_str()],
        &requests,
    )?;
    verify_speech(&reply)?;
    println!("Model scan, recognizers, translation server and speech detector passed");
    Ok(())
}

fn verify_speech(reply: &[u8]) -> Result<()> {
    let lines = std::str::from_utf8(reply)?
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(
        lines
            == [
                json!({"ready":true}),
                json!({"id":1,"speech":true}),
                json!({"id":2,"speech":false})
            ],
        "Speech detector failed to distinguish speech and silence"
    );
    Ok(())
}

// File-backed streams avoid pipe-buffer deadlock with large requests or a
// GUI-subsystem executable. Kill and reap a hung worker before removing its home.
fn run(app: &Path, home: &Path, args: &[&OsStr], input: &[u8]) -> Result<Vec<u8>> {
    let mut stdin = tempfile::tempfile_in(home)?;
    stdin.write_all(input)?;
    stdin.rewind()?;
    let mut output = tempfile::tempfile_in(home)?;
    let mut command = Command::new(app);
    command.env_clear();
    #[cfg(unix)]
    command.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    for key in [
        "SystemRoot",
        "SystemDrive",
        "WINDIR",
        "ProgramData",
        "LANG",
        "LC_ALL",
    ] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    for key in [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_RUNTIME_DIR",
        "CFFIXED_USER_HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "USERPROFILE",
        "TEMP",
        "TMP",
        "TMPDIR",
    ] {
        command.env(key, home);
    }
    let mut child = command
        .current_dir(home)
        .env("CUETHREAD_MODEL_HOME", home.join("models"))
        .env("CUETHREAD_SPEAKER_HOME", home.join("speaker"))
        .args(args)
        .stdin(stdin)
        .stdout(output.try_clone()?)
        .spawn()
        .with_context(|| format!("Cannot start {}", app.display()))?;
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "CueThread {args:?} failed with {status}");
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("CueThread {args:?} timed out");
        }
        thread::sleep(Duration::from_millis(25));
    }
    ensure!(
        output.metadata()?.len() <= 2_000_000,
        "Oversize probe response"
    );
    output.rewind()?;
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_check_requires_the_right_result_for_each_request() {
        let valid = "{\"ready\":true}\n{\"id\":1,\"speech\":true}\n{\"id\":2,\"speech\":false}\n";
        verify_speech(valid.as_bytes()).unwrap();
        for response in [
            valid.replace("true", "false"),
            valid.replace("false", "true"),
            valid.replace(":2,", ":1,"),
            valid.lines().take(2).collect::<Vec<_>>().join("\n"),
            format!("{valid}{{}}\n"),
        ] {
            assert!(verify_speech(response.as_bytes()).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn probe_uses_a_temporary_home_and_handles_more_than_a_pipe_buffer() {
        let temp = tempfile::tempdir().unwrap();
        let script = r#"test "$HOME/models" = "$CUETHREAD_MODEL_HOME" &&
            test "$HOME/speaker" = "$CUETHREAD_SPEAKER_HOME" &&
            test "$TMPDIR" = "$HOME" && cat"#;
        let input = vec![0x7f; 128 * 1024];
        let output = run(
            Path::new("/bin/sh"),
            temp.path(),
            &["-c".as_ref(), script.as_ref()],
            &input,
        )
        .unwrap();
        assert_eq!(input, output);
    }
}
