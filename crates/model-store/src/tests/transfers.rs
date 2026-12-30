use super::*;

#[test]
fn light_uses_only_pinned_files_and_verify_is_offline() {
    let f = Fixture::new();
    assert!(f.run("verify", "light").is_err());
    assert!(f.calls.borrow().is_empty());
    f.install("light");
    assert_eq!(f.calls.take(), [("qwen06".into(), 0), ("hy18q4".into(), 0)]);
    assert_eq!(
        f.events
            .borrow()
            .iter()
            .filter(|v| v["stage"] == "verifying")
            .count(),
        2
    );
    assert_eq!(
        profile(&f.run("verify", "light").unwrap(), "light")["installed"],
        true
    );
    assert!(f.calls.borrow().is_empty());
}

#[test]
fn speaker_metadata_and_size_survive_resume() {
    let mut f = Fixture::new();
    f.data["components"]["speaker"]["model_name"] = "Fixture model".into();
    write(&f.partial("speaker"), b"spe");
    let status = f.status("speaker");
    assert_eq!(status["model_name"], "Fixture model");
    assert_eq!(status["installed_bytes"], 7);
    assert_eq!(status["download_bytes"], 4);
    let scan = f.install("speaker");
    let speaker = &scan["speaker"];
    assert_eq!(speaker["installed"], true);
    assert_eq!(speaker["model_name"], "Fixture model");
    assert_eq!(speaker["installed_bytes"], 7);
    assert_eq!(speaker["download_bytes"], 0);
    assert_eq!(speaker["removal_bytes"], 7);
    assert_eq!(f.calls.take(), [("speaker".into(), 3)]);
    f.data["components"]["speaker"]
        .as_object_mut()
        .unwrap()
        .remove("model_name");
    let speaker = f.status("speaker");
    assert_eq!(speaker["model_name"], "");
    assert_eq!(speaker["name"], "화자 구분");
}

#[test]
fn stage_never_publishes_or_changes_selection_and_download_reuses_bytes() {
    let f = Fixture::new();
    f.install("accurate");
    f.select(json!({"active":{"id":"accurate"}}));
    f.calls.take();
    f.events.take();
    let scan = f.run("stage", "turbo_hy18q8").unwrap();
    let status = profile(&scan, "turbo_hy18q8");
    assert_eq!(status["installed"], false);
    assert_eq!(status["download_bytes"], 0);
    assert_eq!(status["required_bytes"], RESERVE);
    assert_eq!(f.calls.borrow().len(), 1);
    assert!(f.events.borrow().iter().all(|v| v["stage"] != "verifying"));
    let scan = f.run("download", "turbo_hy18q8").unwrap();
    assert_eq!(f.calls.borrow().len(), 1);
    assert_eq!(profile(&scan, "turbo_hy18q8")["installed"], true);
    assert_eq!(f.state()["active"]["id"], "accurate");
}

#[test]
fn staged_payloads_are_untrusted_until_foreground_verification() {
    let f = Fixture::new();
    f.reply("speaker", b"corrupt", None);
    f.run("stage", "speaker").unwrap();
    assert!(f.partial("speaker").is_file() && !f.file("speaker").exists());
    assert!(matches!(f.run("install", "speaker"), Err(Error::Hash)));
    assert!(!f.partial("speaker").exists() && !f.file("speaker").exists());
    assert_eq!(f.calls.borrow().len(), 1);
}

#[test]
fn resumed_progress_excludes_installed_files_and_counts_bytes_once() {
    let f = Fixture::new();
    f.install("accurate");
    f.events.take();
    write(&f.partial("hy18q4"), b"hy");
    assert_eq!(f.status("efficient")["partial_bytes"], 2);
    f.install("efficient");
    let pairs: Vec<_> = f
        .events
        .take()
        .into_iter()
        .filter(|v| v["stage"] == "downloading")
        .map(|v| {
            (
                v["received"].as_u64().unwrap(),
                v["total"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(pairs.first(), Some(&(2, 6)));
    assert_eq!(pairs.last(), Some(&(6, 6)));
}

#[test]
fn invalid_range_preserves_partial_and_ignored_range_restarts() {
    let f = Fixture::new();
    let partial = f.partial("speaker");
    write(&partial, b"sp");
    f.reply("speaker", b"peaker", Some("bytes 1-6/7"));
    assert!(
        f.run("install", "speaker")
            .unwrap_err()
            .message()
            .contains("이어받기")
    );
    assert_eq!(fs::read(&partial).unwrap(), b"sp");
    f.reply("speaker", b"speaker", None);
    f.events.take();
    f.install("speaker");
    assert_eq!(fs::read(f.file("speaker")).unwrap(), b"speaker");
    let received: Vec<_> = f
        .events
        .take()
        .iter()
        .filter(|v| v["stage"] == "downloading")
        .map(|v| v["received"].as_u64().unwrap())
        .collect();
    assert_eq!(received, [2, 0, 7]);
}

#[test]
fn interrupted_pair_is_never_partially_published_and_cancel_clears_staging() {
    let f = Fixture::new();
    f.reply("hy18q8", b"hy", None);
    assert!(f.run("install", "accurate").is_err());
    assert_eq!(f.scan()["paths"], json!({}));
    assert!(!f.file("qwen17").exists());
    assert_eq!(f.status("accurate")["download_bytes"], 4);
    f.run("cancel", "accurate").unwrap();
    assert_eq!(fs::read_dir(f.root.join("partial")).unwrap().count(), 0);
}

#[test]
fn bad_hash_unexpected_files_and_oversized_responses_never_publish() {
    let f = Fixture::new();
    f.reply("hy18q8", b"xxxxxx", None);
    assert!(matches!(f.run("install", "accurate"), Err(Error::Hash)));
    assert!(!f.partial("hy18q8").exists());
    assert_eq!(f.scan()["paths"], json!({}));
    f.reply("hy18q8", b"hy18q8!", None);
    assert!(
        f.run("install", "accurate")
            .unwrap_err()
            .message()
            .contains("크기")
    );
    assert_eq!(files::size(&f.partial("hy18q8")).unwrap(), 0);
    write(&f.partial("hy18q8"), b"oversized");
    write(&f.root.join("partial/hy18q8/other"), b"unrelated");
    assert!(f.run("install", "accurate").is_err());
    assert_eq!(f.scan()["paths"], json!({}));
    assert_eq!(fs::read(f.partial("hy18q8")).unwrap(), b"hy18q8");
    assert_eq!(f.calls.borrow().last().unwrap().1, 0);
}

#[test]
fn space_checked_before_transfer_and_while_staging() {
    let f = Fixture::new();
    let status = f.status("light");
    let required = status["required_bytes"].as_u64().unwrap();
    assert_eq!(
        required,
        status["download_bytes"].as_u64().unwrap() + RESERVE
    );
    f.free.set(required - 1);
    assert!(
        f.run("install", "light")
            .unwrap_err()
            .message()
            .contains("저장 공간")
    );
    assert!(f.calls.borrow().is_empty() && !f.root.join("partial").exists());
    let stage_required = status["stage_required_bytes"].as_u64().unwrap();
    assert_eq!(stage_required, required - RESERVE + STAGE_RESERVE);
    f.free.set(stage_required - 1);
    assert!(
        f.run("stage", "light")
            .unwrap_err()
            .message()
            .contains("저장 공간")
    );
    assert!(f.calls.borrow().is_empty() && !f.root.join("partial").exists());

    // Space can disappear after the preflight and before the first write.
    f.free.set(stage_required);
    let error = f
        .execute(&f.root, f.request("stage", "light"), |_| {
            f.free.set(STAGE_RESERVE);
            Ok(())
        })
        .unwrap_err();
    assert!(error.message().contains("저장 공간"));
    assert_eq!(f.calls.take(), [("qwen06".into(), 0)]);
    assert_eq!(files::size(&f.partial("qwen06")).unwrap(), 0);
    assert!(!f.file("qwen06").exists());
}

#[test]
fn staging_only_reserves_extra_space_for_bytes_still_needed() {
    let f = Fixture::new();
    f.install("light");
    f.calls.take();
    write(&f.partial("hy18q8"), b"hy");
    let status = f.status("balanced");
    assert_eq!(status["download_bytes"], 4);
    assert_eq!(status["stage_required_bytes"], STAGE_RESERVE + 4);
    f.free.set(STAGE_RESERVE + 4);
    let scan = f.run("stage", "balanced").unwrap();
    assert_eq!(profile(&scan, "balanced")["stage_required_bytes"], RESERVE);
    f.free.set(RESERVE);
    f.run("stage", "balanced").unwrap();
    let scan = f.run("download", "balanced").unwrap();
    assert_eq!(profile(&scan, "balanced")["stage_required_bytes"], 0);
    assert_eq!(f.calls.take(), [("hy18q8".into(), 2)]);
}

#[test]
fn closed_progress_pipe_preserves_partial_and_releases_lock() {
    let f = Fixture::new();
    let result = f.execute(&f.root, f.request("install", "accurate"), |event| {
        if event["stage"] == "verifying" {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    });
    assert_eq!(result.unwrap_err().message(), "작업 중단");
    assert!(f.partial("qwen17").is_file() && !f.file("qwen17").exists());
    f.calls.take();
    f.install("accurate");
    assert_eq!(f.calls.take(), [("hy18q8".into(), 0)]);
}

#[test]
fn earlier_verified_file_cannot_be_replaced_while_another_downloads() {
    let f = Fixture::new();
    let count = Cell::new(0);
    let response = f.execute(&f.root, f.request("install", "accurate"), |event| {
        if event["stage"] == "verifying" {
            count.set(count.get() + 1);
            if count.get() == 2 {
                let replacement = f.root.join("unverified");
                write(&replacement, b"xxxxxx");
                fs::rename(replacement, f.partial("qwen17"))?;
            }
        }
        Ok(())
    });
    assert_eq!(response.unwrap_err().message(), CHANGED);
    assert!(!f.file("qwen17").exists() && !f.file("hy18q8").exists());
    assert!(!f.root.join(".accurate.installed").exists());
}

#[test]
fn multi_file_component_and_resume_across_two_range_restarts() {
    let mut f = Fixture::new();
    f.data["components"]["qwen17"]["files"] = json!([entry("shard1"), entry("shard2")]);
    for key in ["shard1", "shard2"] {
        write(&f.root.join(format!("partial/qwen17/{key}.bin")), b"sh");
        f.reply(key, key.as_bytes(), None);
    }
    let scan = f.install("accurate");
    assert_eq!(profile(&scan, "accurate")["installed_bytes"], 18);
    assert_eq!(
        f.calls.take(),
        [
            ("shard1".into(), 2),
            ("shard2".into(), 2),
            ("hy18q8".into(), 0)
        ]
    );
    assert!(
        f.events
            .borrow()
            .iter()
            .all(|v| v["received"].as_u64().unwrap() <= v["total"].as_u64().unwrap())
    );
    f.run("verify", "accurate").unwrap();
    assert!(f.calls.borrow().is_empty());
}

#[test]
fn verified_copy_is_repeatable_private_and_offline() {
    let f = Fixture::new();
    for id in ["accurate", "turbo_hy18q8", "speaker"] {
        f.install(id);
    }
    write(&f.root.join("private.txt"), b"private");
    f.calls.take();
    let dest = f.dir.path().join("다른 저장소");
    write(&dest.join(".cuethread-store"), b"{}");
    let stale = dest.join(format!(
        ".copy-turbo-{}",
        entry("turbo")["sha256"].as_str().unwrap()
    ));
    write(&stale.join("turbo.bin"), b"interrupted");
    let copy = || {
        f.execute(&dest, f.request("import", f.root.to_str().unwrap()), |_| {
            Ok(())
        })
    };
    copy().unwrap();
    let scan = copy().unwrap();
    assert!(!dest.join("private.txt").exists() && !stale.exists());
    for id in ["accurate", "turbo_hy18q8", "speaker"] {
        assert_eq!(f.status(id)["installed"], true);
        assert_eq!(profile(&scan, id)["installed"], true);
    }
    assert!(dest.join(".accurate.installed").is_file());
    assert!(dest.join(".turbo_hy18q8.installed").is_file());
    write(&dest.join("components/turbo/turbo.bin"), b"xxxxx");
    assert!(matches!(copy(), Err(Error::Hash)));
    assert_eq!(fs::read(f.file("turbo")).unwrap(), b"turbo");
    assert!(f.calls.borrow().is_empty());
}

#[test]
fn import_does_not_overwrite_partial_or_unverified_data() {
    let f = Fixture::new();
    f.install("speaker");
    let dest = f.dir.path().join("new");
    write(&dest.join(".cuethread-store"), b"{}");
    let copy = || {
        f.execute(&dest, f.request("import", f.root.to_str().unwrap()), |_| {
            Ok(())
        })
    };
    f.free.set(RESERVE);
    assert!(copy().unwrap_err().message().contains("여유 공간"));
    f.free.set(2 * RESERVE);
    let target = dest.join("components/speaker");
    fs::create_dir_all(&target).unwrap();
    assert!(copy().unwrap_err().message().contains("불완전"));
    fs::remove_dir(&target).unwrap();
    write(&f.file("speaker"), b"corrupt");
    assert!(matches!(copy(), Err(Error::Hash)));
    assert!(!target.exists());
    assert!(fs::read_dir(dest).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".copy-")
    }));
}

#[cfg(unix)]
#[test]
fn private_file_permissions_on_posix() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.install("accurate");
    for path in [
        &f.root,
        &f.file("qwen17"),
        &f.root.join(".models.lock"),
        &f.root.join(".accurate.installed"),
    ] {
        assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
    }
}

#[test]
fn bundled_trials_keep_their_pinned_download_when_review_expires() {
    let mut f = Fixture::new();
    let id = f.data["profiles"][0]["id"].as_str().unwrap().to_owned();
    f.data["profiles"][0]["access"] = "experimental".into();
    f.data["profiles"][0]["approved_from"] = 0.into();
    f.data["profiles"][0]["approved_until"] = u64::MAX.into();
    assert_eq!(profile(&f.scan(), &id)["access"], "manual");
    f.data["profiles"][0]["approved_until"] = 1.into();
    let scan = f.scan();
    assert_eq!(profile(&scan, &id)["access"], "experimental");
    assert_eq!(profile(&scan, &id)["available"], true);
    f.install(&id);
}

#[test]
fn an_expired_addition_is_offline_only_and_does_not_block_other_models() {
    let mut f = Fixture::new();
    f.data["profiles"][0]["approved_from"] = 0.into();
    f.data["profiles"][0]["approved_until"] = 1.into();
    let id = f.data["profiles"][0]["id"].as_str().unwrap().to_owned();
    for action in ["install", "trial", "download", "stage"] {
        assert!(f.run(action, &id).is_err());
    }
    assert!(f.calls.borrow().is_empty());
    assert_eq!(profile(&f.scan(), &id)["available"], false);
    f.data["profiles"][0]["approved_until"] = u64::MAX.into();
    f.data["profiles"][0]["approved_from"] = (u64::MAX - 1).into();
    assert!(f.run("stage", &id).is_err());
    assert!(f.calls.borrow().is_empty());
    f.data["profiles"][0]["approved_from"] = 0.into();
    f.install(&id);
    assert!(profile(&f.scan(), &id).get("offline_only").is_none());
    f.data["profiles"][0]["approved_until"] = 1.into();
    assert_eq!(profile(&f.scan(), &id)["available"], true);
    assert_eq!(profile(&f.scan(), &id)["offline_only"], true);
    assert_eq!(
        profile(&f.run("verify", &id).unwrap(), &id)["installed"],
        true
    );
}
