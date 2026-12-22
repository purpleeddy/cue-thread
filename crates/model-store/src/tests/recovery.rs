use super::*;

#[test]
fn installing_or_resuming_a_shared_component_cannot_revive_a_missing_default() {
    for id in ["balanced", "accurate"] {
        let f = Fixture::new();
        f.install("light");
        // Both pairs supply the translator missing from balanced.
        let stale = json!({"active":{"id":"balanced"},"previous":{"id":"light"},"other":1});
        f.select(stale.clone());
        if id == "accurate" {
            f.run("stage", id).unwrap();
            assert_eq!(f.state(), stale);
        }
        let scan = f.install(id);
        assert!(scan["paths"]["balanced"].is_object());
        assert_eq!(f.state()["active"]["id"], "light");
        assert_eq!(f.state()["previous"], stale["previous"]);
        assert_eq!(f.state()["other"], 1);
    }
}

#[test]
fn unrelated_and_cancelled_installs_leave_choices_untouched_until_publication() {
    let f = Fixture::new();
    let stale = json!({"active":{"id":"balanced"}});
    f.select(stale.clone());
    f.install("light"); // Only the shared recognizer is present.
    assert_eq!(f.state(), stale);
    f.run("stage", "balanced").unwrap();
    f.run("cancel", "balanced").unwrap();
    assert_eq!(f.state(), stale);
    f.reply("hy18q8", b"broken", None);
    assert!(matches!(f.run("install", "balanced"), Err(Error::Hash)));
    assert_eq!(f.state(), stale);
    f.install("balanced");
    assert_eq!(f.state()["active"], false);
}

#[test]
fn cancelling_an_interrupted_repair_keeps_the_working_fallback() {
    let f = Fixture::new();
    f.install("light");
    f.install("balanced");
    f.select(json!({"active":{"id":"balanced"},"previous":{"id":"light"}}));
    fs::rename(
        f.root.join("components/hy18q8"),
        f.root.join("components/.hy18q8.previous"),
    )
    .unwrap();
    assert_eq!(f.status("balanced")["installed"], false);
    let scan = f.run("cancel", "balanced").unwrap();
    assert!(scan["paths"]["balanced"].is_object());
    assert_eq!(f.state()["active"]["id"], "light");
}

#[test]
fn verify_only_checks_existing_files_then_repairs_only_bad_components() {
    let f = Fixture::new();
    write(&f.partial("qwen17"), b"qw");
    let status = f.status("accurate");
    assert_eq!(
        status["download_bytes"].as_u64().unwrap() + 2,
        status["installed_bytes"].as_u64().unwrap()
    );
    let scan = f.install("accurate");
    assert_eq!(f.calls.take()[0].1, 2);
    assert_eq!(profile(&scan, "accurate")["required_bytes"], 0);
    f.run("verify", "accurate").unwrap();
    write(&f.file("hy18q8"), b"xxxxxx");
    assert!(matches!(f.run("verify", "accurate"), Err(Error::Hash)));
    assert_eq!(f.scan()["paths"], json!({}));
    assert!(f.calls.borrow().is_empty());
    f.install("accurate");
    assert_eq!(f.calls.take(), [("hy18q8".into(), 0)]);
    assert_eq!(fs::read(f.file("hy18q8")).unwrap(), b"hy18q8");
}

#[test]
fn failed_repair_rolls_back_and_resumes_from_verified_partial() {
    let f = Fixture::new();
    f.install("accurate");
    let original = f.file("hy18q8");
    write(&original, b"broken");
    assert!(matches!(f.run("verify", "accurate"), Err(Error::Hash)));
    // Force the final marker removal to fail after the replacement rename.
    let marker = f.root.join("hy18q8.invalid");
    fs::remove_file(&marker).unwrap();
    fs::create_dir(&marker).unwrap();
    assert!(f.run("install", "accurate").is_err());
    assert_eq!(fs::read(&original).unwrap(), b"broken");
    assert_eq!(fs::read(f.partial("hy18q8")).unwrap(), b"hy18q8");
    assert_eq!(f.status("accurate")["installed"], false);
    fs::remove_dir(&marker).unwrap();
    write(&marker, b"true");
    f.calls.take();
    f.install("accurate");
    assert_eq!(fs::read(&original).unwrap(), b"hy18q8");
    assert!(f.calls.borrow().is_empty());
}

#[test]
fn interrupted_repair_before_publish_is_invisible_until_a_writer_recovers() {
    let f = Fixture::new();
    f.install("speaker");
    let target = f.root.join("components/speaker");
    let backup = f.root.join("components/.speaker.previous");
    fs::rename(target, &backup).unwrap();
    write(&f.partial("speaker"), b"p");
    assert_eq!(f.scan()["speaker"]["installed"], false);
    assert!(backup.is_dir());
    let scan = f.run("cancel", "speaker").unwrap();
    assert_eq!(scan["speaker"]["installed"], true);
    assert!(!backup.exists() && !f.partial("speaker").exists());
}

#[test]
fn cancel_preserves_unrecognized_partial_contents() {
    let f = Fixture::new();
    let partial = f.partial("speaker");
    let other = f.root.join("partial/speaker/notes/private.txt");
    write(&partial, b"spe");
    write(&other, b"keep");
    let error = f.run("cancel", "speaker").unwrap_err();
    assert!(error.message().contains("다른 파일"));
    assert_eq!(fs::read(&other).unwrap(), b"keep");
    assert_eq!(fs::read(&partial).unwrap(), b"spe");
    fs::remove_file(&other).unwrap();
    fs::remove_dir(other.parent().unwrap()).unwrap();
    f.run("cancel", "speaker").unwrap();
    assert!(!partial.parent().unwrap().exists() && f.calls.borrow().is_empty());
}

#[test]
fn stage_leaves_uncommitted_replacement_for_foreground_recovery() {
    let f = Fixture::new();
    let backup = f.root.join("components/.speaker.previous/speaker.bin");
    let marker = f.root.join("speaker.invalid");
    write(&backup, b"broken");
    write(&marker, b"true");
    write(&f.file("speaker"), b"speaker");
    assert!(
        f.run("stage", "speaker")
            .unwrap_err()
            .message()
            .contains("설치")
    );
    assert!(!f.partial("speaker").parent().unwrap().exists());
    assert_eq!(fs::read(&backup).unwrap(), b"broken");
    assert_eq!(fs::read(f.file("speaker")).unwrap(), b"speaker");
    assert!(marker.is_file() && f.events.borrow().is_empty());
    assert_eq!(f.install("speaker")["speaker"]["installed"], true);
    assert!(
        f.events
            .borrow()
            .iter()
            .any(|event| event["stage"] == "verifying")
    );
    assert!(!marker.exists() && !backup.exists() && f.calls.borrow().is_empty());
}

#[test]
fn interrupted_repair_with_a_second_partial_only_cleans_managed_files() {
    let f = Fixture::new();
    let backup = f.root.join("components/.speaker.previous/speaker.bin");
    let marker = f.root.join("speaker.invalid");
    let other = f.root.join("partial/speaker/private.txt");
    write(&backup, b"broken");
    write(&marker, b"true");
    write(&f.file("speaker"), b"speaker");
    write(&f.partial("speaker"), b"spe");
    write(&other, b"keep");
    assert!(f.run("download", "speaker").is_err());
    assert_eq!(fs::read(&other).unwrap(), b"keep");
    assert_eq!(fs::read(f.partial("speaker")).unwrap(), b"spe");
    assert_eq!(fs::read(&backup).unwrap(), b"broken");
    assert_eq!(fs::read(f.file("speaker")).unwrap(), b"speaker");
    fs::remove_file(other).unwrap();
    let scan = f.run("download", "speaker").unwrap();
    assert_eq!(scan["speaker"]["installed"], true);
    assert_eq!(fs::read(f.file("speaker")).unwrap(), b"speaker");
    assert!(!marker.exists() && !backup.exists() && !f.partial("speaker").exists());
    assert!(f.calls.borrow().is_empty());
}

#[test]
fn after_publish_recheck_before_clearing_invalid_marker() {
    let f = Fixture::new();
    f.install("speaker");
    let backup = f.root.join("components/.speaker.previous");
    write(&backup.join("speaker.bin"), b"broken");
    let marker = f.root.join("speaker.invalid");
    write(&marker, b"true");
    write(&f.file("speaker"), b"corrupt");
    f.calls.take();
    assert!(matches!(f.run("install", "speaker"), Err(Error::Hash)));
    assert!(marker.is_file());
    assert_eq!(fs::read(f.file("speaker")).unwrap(), b"broken");
    assert!(f.calls.borrow().is_empty());
    assert_eq!(f.install("speaker")["speaker"]["installed"], true);
    assert!(!marker.exists() && !backup.exists());
}

#[test]
fn interrupted_cleanup_retains_the_published_component() {
    let f = Fixture::new();
    f.install("speaker");
    let backup = f.root.join("components/.speaker.previous");
    write(&backup.join("speaker.bin"), b"old");
    f.calls.take();
    f.run("verify", "speaker").unwrap();
    assert!(!backup.exists());
    assert_eq!(fs::read(f.file("speaker")).unwrap(), b"speaker");
    assert!(f.calls.borrow().is_empty());
}

#[test]
fn repair_never_discards_unrecognized_files() {
    let f = Fixture::new();
    f.install("speaker");
    write(&f.file("speaker"), b"broken");
    let other = f.root.join("components/speaker/private.txt");
    write(&other, b"keep");
    assert!(f.run("install", "speaker").is_err());
    assert_eq!(fs::read(&other).unwrap(), b"keep");
    assert_eq!(fs::read(f.file("speaker")).unwrap(), b"broken");
    fs::remove_file(other).unwrap();
    f.install("speaker");
    let private = f.root.join("components/.speaker.previous/private.txt");
    write(&private, b"keep");
    assert!(f.run("verify", "speaker").is_err());
    assert_eq!(fs::read(&private).unwrap(), b"keep");
}

#[test]
fn hard_links_in_partials_and_published_weights_are_rejected() {
    let f = Fixture::new();
    let spare = f.dir.path().join("outside");
    write(&spare, b"speaker");
    fs::create_dir_all(f.partial("speaker").parent().unwrap()).unwrap();
    fs::hard_link(&spare, f.partial("speaker")).unwrap();
    assert!(f.run("install", "speaker").is_err());
    fs::remove_file(f.partial("speaker")).unwrap();
    fs::create_dir_all(f.file("speaker").parent().unwrap()).unwrap();
    fs::hard_link(&spare, f.file("speaker")).unwrap();
    assert!(f.run("scan", "").is_err());
    assert_eq!(fs::read(spare).unwrap(), b"speaker");
    assert!(f.calls.borrow().is_empty());
}

#[cfg(unix)]
#[test]
fn symlinked_lock_directories_backup_weights_and_source_are_rejected() {
    use std::os::unix::fs::symlink;
    for (name, action) in [
        ("", "scan"),
        ("partial", "cancel"),
        ("partial/speaker", "cancel"),
        ("components", "install"),
        ("components/.speaker.previous", "install"),
        ("components/speaker", "scan"),
        ("components/speaker/speaker.bin", "scan"),
        ("partial/speaker/speaker.bin", "install"),
        ("partial/speaker/speaker.bin", "cancel"),
        (".models.lock", "verify"),
    ] {
        let f = Fixture::new();
        let outside = f.dir.path().join("outside");
        let protected = outside.join("speaker.bin");
        write(&protected, b"speaker");
        let link = if name.is_empty() {
            f.root.clone()
        } else {
            f.root.join(name)
        };
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let source = if name.ends_with(".bin") || name.ends_with(".lock") {
            &protected
        } else {
            &outside
        };
        symlink(source, &link).unwrap();
        assert!(f.run(action, "speaker").is_err(), "{name}");
        assert!(link.is_symlink() && f.calls.borrow().is_empty());
        assert_eq!(fs::read(protected).unwrap(), b"speaker");
    }
    let f = Fixture::new();
    let target = f.dir.path().join("storage");
    fs::create_dir(&target).unwrap();
    symlink(target, &f.root).unwrap();
    let dest = f.dir.path().join("copy");
    assert!(
        f.execute(
            &dest,
            f.request("import", f.root.to_str().unwrap()),
            |_| Ok(())
        )
        .is_err()
    );
}

#[test]
fn single_writer_lock_precedes_verification_and_deletion_but_scans_are_lockless() {
    let f = Fixture::new();
    let scan = f.install("speaker");
    let token = scan["speaker"]["removal_token"].as_str().unwrap();
    let lock = files::lock(&f.root).unwrap();
    let error = f.confirmed("remove", "speaker", token, &[]).unwrap_err();
    assert!(error.message().contains("진행 중"));
    assert_eq!(f.scan()["speaker"]["installed"], true);
    drop(lock);
    for invalid in ["", &"f".repeat(64)] {
        let error = f.confirmed("remove", "speaker", invalid, &[]).unwrap_err();
        assert_eq!(error.message(), STALE);
        assert_eq!(f.scan()["speaker"]["installed"], true);
    }
    assert!(f.run("remove", "speaker").is_err());
    f.confirmed("remove", "speaker", token, &[]).unwrap();
    assert_eq!(f.scan()["speaker"]["installed"], false);
}
