//! Exercise the macOS signing gate and its real verifier in a blank environment.
//! Only the script prefix before the first credential check is ever executed.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink, path::Path, process::Command};

const REPO: &str = "purpleeddy/cue-thread";
const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TAG: &str = "v1.2.3";

fn gate(dir: &Path, event: &str) -> Command {
    let (guard, _) = include_str!("../../../support/sign-ci-macos.sh")
        .split_once("\n: \"${MACOS_CERTIFICATE_P12:?")
        .expect("Expected the certificate check after the event guard");
    let mut command = Command::new("/bin/bash");
    command
        .args(["-c", guard])
        .current_dir(dir)
        .env_clear()
        .env("PATH", "")
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_EVENT_NAME", event)
        .env("GITHUB_EVENT_PATH", dir.join("event.json"))
        .env("GITHUB_SHA", SHA)
        .env("GITHUB_REPOSITORY", REPO)
        .env("GITHUB_REF", "refs/heads/main")
        .env("GITHUB_REPOSITORY_OWNER", "purpleeddy")
        .env("GITHUB_ACTOR", "purpleeddy")
        .env("GITHUB_TRIGGERING_ACTOR", "purpleeddy");
    if event == "workflow_run" {
        command.env("CUETHREAD_RELEASE_TAG", TAG);
    }
    command
}

fn trusted() -> Value {
    json!({
        "action":"completed", "repository":{"full_name":REPO},
        "workflow":{"name":"Release tag", "path":".github/workflows/tag.yml", "id":123},
        "workflow_run":{
            "workflow_id":123,
            "name":"Release tag", "path":".github/workflows/tag.yml",
            "event":"push", "status":"completed", "conclusion":"success",
            "actor":{"login":"purpleeddy"}, "triggering_actor":{"login":"purpleeddy"},
            "head_repository":{"full_name":REPO}, "head_sha":SHA, "display_title":TAG
        }
    })
}

fn fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir_all(dir.join("target/debug")).unwrap();
    symlink(
        env!("CARGO_BIN_EXE_cue-release-tools"),
        dir.join("target/debug/cue-release-tools"),
    )
    .unwrap();
    fs::write(dir.join("event.json"), trusted().to_string()).unwrap();
    temp
}

fn rejects(cmd: &mut Command) -> bool {
    !cmd.output().unwrap().status.success()
}

#[test]
fn only_manual_and_verified_tag_runs_can_sign_on_main_as_owner() {
    let temp = fixture();
    let dir = temp.path();
    for event in ["workflow_dispatch", "workflow_run"] {
        let approved = gate(dir, event).output().unwrap();
        assert!(approved.status.success(), "{approved:?}");
        for (key, value) in [
            ("GITHUB_ACTIONS", "false"),
            ("GITHUB_REPOSITORY", "purpleeddy/another"),
            ("GITHUB_REF", "refs/heads/develop"),
            ("GITHUB_REPOSITORY_OWNER", "another"),
            ("GITHUB_ACTOR", "another"),
            ("GITHUB_TRIGGERING_ACTOR", "another"),
            ("CUETHREAD_RELEASE_TAG", "v2.0.0"),
        ] {
            assert!(rejects(gate(dir, event).env(key, value)), "{event} {key}");
        }
    }
    for event in ["", "push", "pull_request", "repository_dispatch"] {
        assert!(rejects(&mut gate(dir, event)), "{event}");
    }
}

#[test]
fn tag_run_name_must_match_the_approved_tag_and_workflow() {
    let temp = fixture();
    let file = temp.path().join("event.json");
    let mut event = trusted();
    event["workflow_run"]["name"] = json!(TAG);
    fs::write(&file, event.to_string()).unwrap();
    assert!(
        gate(temp.path(), "workflow_run")
            .status()
            .unwrap()
            .success()
    );
    event["workflow_run"]["workflow_id"] = json!(124);
    fs::write(&file, event.to_string()).unwrap();
    assert!(rejects(&mut gate(temp.path(), "workflow_run")));
    event["workflow_run"]
        .as_object_mut()
        .unwrap()
        .remove("workflow_id");
    event["workflow"].as_object_mut().unwrap().remove("id");
    fs::write(&file, event.to_string()).unwrap();
    assert!(rejects(&mut gate(temp.path(), "workflow_run")));
}

#[test]
fn automatic_signing_fails_closed_on_missing_or_untrusted_input() {
    let temp = fixture();
    let dir = temp.path();
    let file = dir.join("event.json");
    let automatic = || gate(dir, "workflow_run");
    for key in ["CUETHREAD_RELEASE_TAG", "GITHUB_EVENT_PATH", "GITHUB_SHA"] {
        assert!(rejects(automatic().env_remove(key)), "{key}");
    }
    for (key, value) in [
        ("/action", "requested"),
        ("/repository/full_name", "another/cue-thread"),
        ("/workflow/name", "Desktop builds"),
        ("/workflow/path", ".github/workflows/build.yml"),
        ("/workflow/id", "123"),
        ("/workflow_run/workflow_id", "456"),
        ("/workflow_run/name", "v1.2.4"),
        ("/workflow_run/name", "Desktop builds"),
        ("/workflow_run/path", ".github/workflows/build.yml"),
        ("/workflow_run/event", "workflow_dispatch"),
        ("/workflow_run/status", "in_progress"),
        ("/workflow_run/conclusion", "cancelled"),
        ("/workflow_run/actor/login", "another"),
        ("/workflow_run/triggering_actor/login", "another"),
        (
            "/workflow_run/head_repository/full_name",
            "another/cue-thread",
        ),
        (
            "/workflow_run/head_sha",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ),
        ("/workflow_run/display_title", "v1.2.4"),
    ] {
        let mut event = trusted();
        *event.pointer_mut(key).unwrap() = json!(value);
        fs::write(&file, event.to_string()).unwrap();
        assert!(rejects(&mut automatic()), "{key}");
    }
    let mut event = trusted();
    event["workflow_run"]["display_title"] = json!("latest");
    fs::write(&file, event.to_string()).unwrap();
    assert!(rejects(automatic().env("CUETHREAD_RELEASE_TAG", "latest")));
    let mut event = trusted();
    event["workflow_run"]["head_sha"] = json!("abc");
    fs::write(&file, event.to_string()).unwrap();
    assert!(rejects(automatic().env("GITHUB_SHA", "abc")));
    for invalid in ["{}", "{", "null"] {
        fs::write(&file, invalid).unwrap();
        assert!(rejects(&mut automatic()));
    }
}
