//! Probe the delivered executable in an empty home, with no installed models.
//! All backends load through the application's own resource discovery code.
#[path = "../../../src/catalog/eligibility.rs"]
mod eligibility;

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
    verify_catalog(&report)?;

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

// A working backend does not guarantee that the shipped picker can reach it.
// Check the actual executable in a fresh home with no catalog updates.
fn verify_catalog(report: &Value) -> Result<()> {
    let mut bundled: Value = serde_json::from_str(include_str!("../../../support/catalog.json"))?;
    eligibility::apply(&mut bundled, &eligibility::target(), eligibility::REVIEWED)
        .context("Invalid built-in eligibility")?;
    verify_profiles(report, &bundled)
}

fn verify_profiles(report: &Value, bundled: &Value) -> Result<()> {
    let profiles = report["profiles"]
        .as_array()
        .context("No local model profiles")?;
    let portable: Value =
        serde_json::from_str(include_str!("../../../support/portable_catalog.json"))?;
    let excluded = portable["exclude_recognizers"]
        .as_array()
        .context("Missing platform exclusions")?;
    let mut expected = 0;
    for entry in bundled["profiles"]
        .as_array()
        .context("Missing bundled profiles")?
    {
        if !cfg!(target_os = "macos") && excluded.contains(&entry["qwen"]) {
            continue;
        }
        expected += 1;
        let id = &entry["id"];
        let pair = profiles
            .iter()
            .find(|p| &p["id"] == id)
            .with_context(|| format!("Missing bundled pair {id}"))?;
        let asr = entry["qwen"].as_str().context("Missing recognizer")?;
        let expected_asr = if cfg!(target_os = "macos") {
            asr
        } else {
            portable["recognizers"][asr]["qwen"].as_str().unwrap_or(asr)
        };
        let mt = entry["hy"].as_str().context("Missing translator")?;
        ensure!(
            pair["qwen"] == expected_asr
                && pair["hy"] == mt
                && pair["access"] == entry["access"]
                && [expected_asr, mt].iter().all(|key| {
                    let info = &report["component_info"][*key];
                    info["family"].is_string() && info["variant"].is_string()
                })
                && pair["available"] == true
                && pair["installed"] == false
                && pair["download_bytes"].as_u64().is_some_and(|n| n > 0),
            "Invalid fresh install state for {id}"
        );
        if entry["access"] == "eligible" {
            // A reviewed direct pair can enter the comparison list, but a
            // fresh home has no local measurements to recommend using it.
            ensure!(
                pair["test_first"] == true
                    && &report["recommended"] != id
                    && &report["alternative"] != id,
                "Untested recommendation for {id}"
            );
        } else if entry["access"] == "experimental" || entry["access"] == "manual" {
            ensure!(
                pair["test_first"] == true
                    && ["recommended", "alternative", "trial", "memory_saver"]
                        .iter()
                        .all(|k| &report[*k] != id)
                    && ["tiers", "comparison_defaults"]
                        .iter()
                        .all(|k| report[*k].as_array().is_some_and(|rows| !rows.contains(id))),
                "Unreviewed recommendation for {id}"
            );
        }
    }
    ensure!(
        expected > 0 && profiles.len() == expected,
        "Unexpected number of bundled pairs"
    );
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
    fn fresh_installs_only_offer_reviewed_trials_on_the_reviewed_target() {
        let id = "wsmallq8_hy18q4";
        let bundled = json!({"profiles":[{"id":id, "qwen":"wsmallq8", "hy":"hy18q4",
            "access":"experimental"}]});
        let mut report = json!({
            "profiles":[{"id":id,"qwen":"wsmallq8","hy":"hy18q4","access":"eligible",
                "test_first":true,"available":true,"installed":false,"download_bytes":1}],
            "component_info":{
                "wsmallq8":{"family":"Whisper","variant":"Small Q8"},
                "hy18q4":{"family":"Hy-MT3","variant":"1.8B Q4"}
            },
            "trial":id,"tiers":[id],"comparison_defaults":[id]
        });
        let reviews = [("windows-x86_64", id)];
        let mut windows = bundled.clone();
        eligibility::apply(&mut windows, "windows-x86_64", &reviews).unwrap();
        verify_profiles(&report, &windows).unwrap();
        let mut linux = bundled;
        eligibility::apply(&mut linux, "linux-x86_64", &reviews).unwrap();
        assert!(verify_profiles(&report, &linux).is_err());
        report["recommended"] = id.into();
        assert!(verify_profiles(&report, &windows).is_err());
    }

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
