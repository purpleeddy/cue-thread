//! Exercise the real worker entry point, including its exit code and line
//! protocol. No model network requests, real model data or user home required.
use serde_json::Value;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
};

fn worker(root: &Path, args: &[&str], expected: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_cue-thread"))
        .arg("--model-store")
        .arg(root)
        .args(args)
        .env("CUETHREAD_MODEL_HOME", root)
        .env("CUETHREAD_SPEAKER_HOME", root.join("legacy"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(expected), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    lines.last().unwrap().clone()
}

#[test]
fn isolated_scan_is_read_only_and_uses_the_platform_catalog() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("모델 경로");
    let scan = worker(&root, &["scan"], 0);
    assert_eq!(scan["paths"], serde_json::json!({}));
    assert_eq!(scan["speaker"]["installed_bytes"], 26_534_404);
    let pairs = scan["profiles"].as_array().unwrap();
    assert_eq!(pairs.len(), if cfg!(target_os = "macos") { 36 } else { 26 });
    for asr in ["wsmallq8", "wmediumq5", "turboq5"] {
        let matches: Vec<_> = pairs.iter().filter(|p| p["qwen"] == asr).collect();
        assert_eq!(matches.len(), 2);
        for mt in ["hy18q4", "hy18q8"] {
            let pair = matches.iter().find(|p| p["hy"] == mt).unwrap();
            assert_eq!(pair["id"], format!("{asr}_{mt}"));
            assert_eq!(pair["access"], "experimental");
            assert_eq!(pair["available"], true);
            assert_eq!(pair["installed"], false);
        }
    }
    assert!(!root.exists());
}

fn synthetic_speaker(root: &Path) -> PathBuf {
    let base: Value = serde_json::from_str(include_str!("../support/catalog.json")).unwrap();
    let entry = &base["components"]["speaker"]["files"][0];
    let folder = root.join("components/speaker");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(entry["path"].as_str().unwrap());
    // A sparse, same-length fixture passes metadata-only scans but must
    // never pass the destructive operation's SHA-256 check.
    File::create(&path)
        .unwrap()
        .set_len(entry["size"].as_u64().unwrap())
        .unwrap();
    path
}

#[test]
fn component_removal_worker_rejects_malformed_requests_before_writing() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("absent");
    let token = "a".repeat(64);
    for args in [
        &["remove_components"][..],
        &["remove_components", "speaker"],
        &["remove_components", "speaker", &"A".repeat(64)],
        &["remove_components", "../speaker", &token],
        &["remove_components", "light", &token],
        &["remove_components", "speaker,", &token],
        &["remove_components", "speaker,speaker", &token],
        &["remove_components", "speaker,hy18q4", &token],
    ] {
        let rejected = worker(&root, args, 1);
        assert_eq!(rejected["stage"], "error");
        assert!(rejected["message"].as_str().unwrap().contains("다시 확인"));
        assert!(!root.exists(), "{args:?}");
    }
}

#[test]
fn component_removal_worker_verifies_the_file_after_matching_the_preview() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = synthetic_speaker(root);
    let scan = worker(root, &["scan"], 0);
    let preview =
        cue_model_store::preview_model_removal(&scan["component_removal"], &["speaker".into()])
            .unwrap();
    let token = preview["token"].as_str().unwrap();
    let profile_token = scan["speaker"]["removal_token"].as_str().unwrap();
    let stale = worker(root, &["remove_components", "speaker", profile_token], 1);
    assert!(stale["message"].as_str().unwrap().contains("다시 확인"));
    let rejected = worker(root, &["remove_components", "speaker", token], 1);
    assert_eq!(rejected["stage"], "error");
    assert!(rejected["message"].as_str().unwrap().contains("무결성"));
    assert_eq!(
        fs::metadata(path).unwrap().len(),
        preview["bytes"].as_u64().unwrap()
    );
    assert!(!root.join("selection.json").exists());
}

#[test]
fn a_removal_checks_lock_token_and_hash_in_that_order() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = synthetic_speaker(root);
    let scan = worker(root, &["scan"], 0);
    let token = scan["speaker"]["removal_token"].as_str().unwrap();
    assert_eq!(token.len(), 64);
    let lock = File::create(root.join(".models.lock")).unwrap();
    lock.try_lock().unwrap();
    let blocked = worker(root, &["remove", "speaker", token], 1);
    assert!(blocked["message"].as_str().unwrap().contains("진행 중"));
    lock.unlock().unwrap();
    for args in [
        &["remove", "speaker"][..],
        &["remove", "speaker", &"f".repeat(64)],
    ] {
        let rejected = worker(root, args, 1);
        assert_eq!(rejected["stage"], "error");
        assert!(rejected["message"].as_str().unwrap().contains("다시 확인"));
    }
    let rejected = worker(root, &["remove", "speaker", token], 1);
    assert!(rejected["message"].as_str().unwrap().contains("무결성"));
    assert!(path.is_file());
}

#[test]
fn worker_rejects_a_different_snapshot_before_opening_the_store() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("absent");
    for digest in ["", "../catalog", &"0".repeat(64)] {
        let result = worker(&root, &["--catalog-digest", digest, "scan"], 1);
        assert_eq!(result["stage"], "error");
        assert!(result["message"].as_str().unwrap().contains("목록"));
        assert!(!root.exists());
    }
}
