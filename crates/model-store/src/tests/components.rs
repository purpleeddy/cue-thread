use super::*;

const REMOVE: &str = "remove_components";

fn preview(scan: &Value, id: &str) -> Option<Value> {
    let keys: Vec<_> = id.split(',').map(str::to_owned).collect();
    preview_model_removal(&scan["component_removal"], &keys)
}

impl Fixture {
    fn component_token(&self, id: &str) -> String {
        preview(&self.scan(), id).unwrap()["token"]
            .as_str()
            .unwrap()
            .into()
    }

    fn delete_components(&self, id: &str) -> Value {
        self.confirmed(REMOVE, id, &self.component_token(id), &[])
            .unwrap()
    }
}

#[test]
fn only_replacing_a_pairs_own_files_invalidates_its_performance_check() {
    let f = Fixture::new();
    f.install("light");
    let before = f.install("accurate")["paths"].clone();
    f.select(json!({"active":{"id":"accurate"}}));
    f.install("speaker");
    let scan = f.scan();
    for id in ["light", "balanced", "efficient", "accurate"] {
        assert!(catalog::digest(
            before[id]["revision"].as_str().unwrap(),
            64
        ));
        assert_eq!(before[id]["revision"], scan["paths"][id]["revision"]);
        assert_eq!(
            installed_revision(&f.root, &f.data, id).as_deref(),
            before[id]["revision"].as_str()
        );
    }
    f.delete_components("hy18q4");
    for id in ["speaker", "missing", "light", "efficient"] {
        assert!(installed_revision(&f.root, &f.data, id).is_none(), "{id}");
    }
    let after = f.install("light");
    for id in ["light", "efficient"] {
        assert_ne!(before[id]["revision"], after["paths"][id]["revision"]);
        assert_eq!(
            installed_revision(&f.root, &f.data, id).as_deref(),
            after["paths"][id]["revision"].as_str()
        );
    }
    for id in ["balanced", "accurate"] {
        assert_eq!(before[id]["revision"], after["paths"][id]["revision"]);
    }
}

#[test]
fn a_missing_catalog_pair_keeps_the_fallback_but_blocks_incomplete_deletion_previews() {
    let mut f = Fixture::new();
    let full = f.data.clone();
    f.data["components"]
        .as_object_mut()
        .unwrap()
        .remove("wmediumq5");
    f.data["profiles"]
        .as_array_mut()
        .unwrap()
        .retain(|p| p["qwen"] != "wmediumq5");
    f.install("light");
    f.install("speaker");
    f.select(json!({"active":{"id":"light"}}));
    let prior = f.scan();
    let token = f.component_token("hy18q4");

    let base = std::mem::replace(&mut f.data, full);
    let extra = "wmediumq5_hy18q4";
    f.install(extra);
    let full = std::mem::replace(&mut f.data, base);
    for (active, previous) in [(extra, "light"), ("light", extra)] {
        let state = json!({"active":{"id":active},"previous":{"id":previous}});
        f.select(state.clone());
        let scan = f.scan();
        assert_eq!(scan["active"], "light");
        assert!(scan["paths"]["light"].is_object());
        assert_eq!(scan["clear_reason"], BAD_SELECTION);
        assert_eq!(profile(&scan, "light")["removal_reason"], BAD_SELECTION);
        assert!(preview(&scan, "hy18q4").is_none());
        assert!(preview(&scan, "speaker").is_some());
        assert!(f.confirmed(REMOVE, "hy18q4", &token, &[]).is_err());
        assert!(
            f.run("clear", prior["clear_token"].as_str().unwrap())
                .is_err()
        );
        let old = profile(&prior, "light")["removal_token"].as_str().unwrap();
        assert!(f.confirmed("remove_current", "light", old, &[]).is_err());
        f.run("verify", "light").unwrap();
        assert_eq!(f.state(), state);
    }
    // A valid active pair remains usable while the previous ID is unknown.
    f.run("download", "balanced").unwrap();
    assert_eq!(f.scan()["active"], "light");
    f.data = full;
    let restored = f.run("verify", extra).unwrap();
    assert_eq!(restored["previous"], extra);
    assert!(
        preview(&restored, "hy18q4").unwrap()["affected"]
            .as_array()
            .unwrap()
            .contains(&json!(extra))
    );
}

#[test]
fn a_known_previous_pair_with_missing_files_does_not_block_removal_or_repair() {
    let f = Fixture::new();
    f.install("light");
    let state = json!({"active":{"id":"light"},"previous":{"id":"balanced"}});
    f.select(state.clone());
    let scan = f.scan();
    assert_eq!(scan["active"], "light");
    assert!(preview(&scan, "hy18q4").is_some());
    assert_eq!(profile(&scan, "light")["removal_parts"], json!(["hy18q4"]));
    f.run("download", "balanced").unwrap();
    f.run("verify", "balanced").unwrap();
    assert_eq!(f.state(), state);
}

#[test]
fn shared_components_preview_and_remove_exactly_the_selected_models() {
    let f = Fixture::new();
    for id in ["light", "accurate", "speaker"] {
        f.install(id);
    }
    f.select(json!({"active":{"id":"balanced"},"previous":{"id":"efficient"},"other":true}));
    write(&f.partial("speaker"), b"spe");
    write(&f.root.join("history.json"), b"keep");
    f.calls.take();
    let scan = f.scan();
    assert_eq!(scan["active"], "balanced");
    assert_eq!(scan["previous"], "efficient");
    let inventory = &scan["component_removal"];
    assert!(catalog::digest(inventory["revision"].as_str().unwrap(), 64));
    assert_eq!(*inventory, f.scan()["component_removal"]);
    assert_eq!(
        inventory["components"],
        json!([
            {"key":"hy18q4", "bytes":6, "affected":["light","efficient"], "reason":""},
            {"key":"hy18q8", "bytes":6, "affected":["balanced","accurate"], "reason":""},
            {"key":"qwen06", "bytes":6, "affected":["light","balanced"], "reason":""},
            {"key":"qwen17", "bytes":6, "affected":["efficient","accurate"], "reason":""},
            {"key":"speaker", "bytes":7, "affected":[], "reason":""}
        ])
    );
    let id = "hy18q4,qwen06,speaker";
    let plan = preview(&scan, id).unwrap();
    assert_eq!(plan["keys"], json!(["hy18q4", "qwen06", "speaker"]));
    assert_eq!(plan["bytes"], 19);
    assert_eq!(plan["affected"], json!(["balanced", "efficient", "light"]));
    let token = plan["token"].as_str().unwrap();
    assert!(catalog::digest(token, 64));
    for protected in ["light", "balanced", "efficient", "speaker"] {
        assert!(f.confirmed(REMOVE, id, token, &[protected]).is_err());
    }
    let result = f.confirmed(REMOVE, id, token, &["accurate"]).unwrap();
    assert_eq!(f.state(), json!({"active":false,"other":true}));
    assert_eq!(result["active"], "");
    assert!(result["previous"].is_null());
    assert_eq!(result["paths"].as_object().unwrap().len(), 1);
    assert!(result["paths"]["accurate"].is_object());
    assert!(!f.root.join(".light.installed").exists());
    assert!(f.root.join(".accurate.installed").is_file());
    assert_eq!(fs::read(f.partial("speaker")).unwrap(), b"spe");
    assert_eq!(fs::read(f.root.join("history.json")).unwrap(), b"keep");
    for key in id.split(',') {
        assert!(!f.file(key).parent().unwrap().exists());
    }
    assert!(f.calls.borrow().is_empty());
}

#[test]
fn unselected_previous_and_speaker_remain_without_fallback() {
    for data in [base(), portable()] {
        let f = Fixture::with_catalog(data);
        f.install("speaker");
        f.install("light");
        f.install("balanced");
        f.select(json!({"active":{"id":"light"},"previous":{"id":"balanced"}}));
        f.delete_components("hy18q4");
        assert_eq!(
            f.state(),
            json!({"active":false,"previous":{"id":"balanced"}})
        );
        f.run("verify", "balanced").unwrap();
        f.delete_components("hy18q8");
        assert_eq!(f.state(), json!({"active":false}));
        let asr = f.status("light")["qwen"].as_str().unwrap().to_owned();
        assert_eq!(preview(&f.scan(), &asr).unwrap()["affected"], json!([]));
        f.delete_components(&asr);
        assert!(!f.file(&asr).exists());
        f.run("verify", "speaker").unwrap();
    }
}

#[test]
fn malformed_mismatched_and_cross_action_confirmations_fail_closed() {
    let f = Fixture::new();
    let scan = f.install("light");
    assert!(preview_model_removal(&scan["component_removal"], &[]).is_none());
    let id = "hy18q4,qwen06";
    let token = f.component_token(id);
    for invalid in [
        "",
        ",",
        "hy18q4,",
        "hy18q4, qwen06",
        "hy18q4,hy18q4",
        "qwen06,hy18q4",
        "QWEN06",
        "light",
        "../qwen06",
        "speaker",
    ] {
        assert!(preview(&scan, invalid).is_none());
        assert!(f.confirmed(REMOVE, invalid, &token, &[]).is_err());
    }
    for invalid in [
        "",
        scan["clear_token"].as_str().unwrap(),
        profile(&scan, "light")["removal_token"].as_str().unwrap(),
        &f.component_token("qwen06"),
    ] {
        assert!(f.confirmed(REMOVE, id, invalid, &[]).is_err());
    }
    let mut tampered = scan.clone();
    tampered["component_removal"]["components"][0]["bytes"] = json!(1);
    let forged = preview(&tampered, id).unwrap();
    assert!(
        f.confirmed(REMOVE, id, forged["token"].as_str().unwrap(), &[])
            .is_err()
    );
    tampered["component_removal"]["components"][0]["bytes"] = json!(u64::MAX);
    assert!(preview(&tampered, id).is_none());
    tampered["component_removal"]["components"][0]["key"] = json!("qwen06");
    assert!(preview(&tampered, "qwen06").is_none());
    assert_eq!(f.scan()["component_removal"], scan["component_removal"]);
}

#[test]
fn stale_detached_identity_invalidates_the_whole_preview() {
    let f = Fixture::new();
    f.install("speaker");
    write(&f.file("hy18q4"), "hy18q4");
    let id = "hy18q4,speaker";
    let old = f.component_token(id);
    let replacement = f.root.join("replacement");
    write(&replacement, "hy18q4");
    fs::rename(replacement, f.file("hy18q4")).unwrap();
    assert_eq!(
        f.confirmed(REMOVE, id, &old, &[]).unwrap_err().message(),
        STALE
    );
    assert!(f.file("speaker").is_file() && f.file("hy18q4").is_file());
    let old = f.component_token(id);
    let receipt = f.root.join(".light.installed");
    write(&receipt, "true");
    assert!(f.confirmed(REMOVE, id, &old, &[]).is_err());
    let scan = f.delete_components(id);
    assert_eq!(scan["component_removal"]["components"], json!([]));
    assert!(receipt.is_file()); // No installed preset depended on the detached file.
}

#[test]
fn unsafe_receipt_blocks_its_files_and_corrupt_selection_blocks_everything() {
    let f = Fixture::new();
    f.install("light");
    f.install("speaker");
    let old = f.component_token("hy18q4,speaker");
    let receipt = f.root.join(".light.installed");
    fs::remove_file(&receipt).unwrap();
    fs::create_dir(&receipt).unwrap();
    let scan = f.scan();
    assert!(preview(&scan, "speaker").is_some());
    assert!(preview(&scan, "hy18q4").is_none());
    assert!(f.confirmed(REMOVE, "hy18q4,speaker", &old, &[]).is_err());
    assert!(receipt.is_dir() && f.file("speaker").is_file() && f.file("hy18q4").is_file());
    write(&f.root.join("selection.json"), b"{");
    let scan = f.scan();
    assert!(
        scan["component_removal"]["components"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["reason"] == BAD_SELECTION)
    );
    assert!(preview(&scan, "speaker").is_none());
}

#[test]
fn component_removal_respects_pending_downloads_through_verification() {
    let f = Fixture::new();
    f.install("light");
    f.select(json!({"active":{"id":"light"}}));
    let key = "hy18q4";
    let token = f.component_token(key);
    let pending = f.root.join("pending.json");
    let busy = "기존 다운로드를 마치거나 취소하세요.";
    let request = Request {
        token: Some(&token),
        ..f.request(REMOVE, key)
    };
    let blocked = f.execute(&f.root, request, |_| {
        write(&pending, br#"{"id":"balanced"}"#);
        Ok(())
    });
    assert_eq!(blocked.unwrap_err().message(), busy);
    assert_eq!(
        f.confirmed(REMOVE, key, &token, &[]).unwrap_err().message(),
        busy
    );
    #[cfg(unix)]
    {
        fs::remove_file(&pending).unwrap();
        std::os::unix::fs::symlink("missing", &pending).unwrap();
        assert_eq!(
            f.confirmed(REMOVE, key, &token, &[]).unwrap_err().message(),
            busy
        );
    }
    assert_eq!(f.state()["active"]["id"], "light");
    assert!(f.file(key).is_file());
}

#[test]
fn recheck_file_selection_and_receipt_identities_after_verification() {
    let f = Fixture::new();
    f.install("light");
    let state = json!({"active":{"id":"light"}});
    f.select(state.clone());
    let id = "hy18q4,qwen06";
    for path in [
        f.file("qwen06"),
        f.root.join("selection.json"),
        f.root.join(".light.installed"),
    ] {
        let token = f.component_token(id);
        let request = Request {
            token: Some(&token),
            ..f.request(REMOVE, id)
        };
        let result = f.execute(&f.root, request, |event| {
            assert_eq!(event["stage"], "verifying");
            let replacement = f.root.join("replacement");
            write(&replacement, fs::read(&path).unwrap());
            fs::rename(replacement, &path).unwrap();
            Ok(())
        });
        assert_eq!(result.unwrap_err().message(), STALE);
        assert_eq!(f.state(), state);
        assert!(f.root.join(".light.installed").is_file());
        f.run("verify", "light").unwrap();
    }
}

#[test]
fn one_unsafe_or_corrupt_model_blocks_the_entire_selection() {
    let f = Fixture::new();
    f.install("light");
    f.install("speaker");
    let state = json!({"active":{"id":"light"}});
    f.select(state.clone());
    let id = "hy18q4,speaker";
    let old = f.component_token(id);
    for path in ["components/speaker/notes", "components/.speaker.previous"] {
        let extra = f.root.join(path);
        write(&extra, b"keep");
        let scan = f.scan();
        assert!(preview(&scan, id).is_none());
        assert!(preview(&scan, "hy18q4").is_some());
        assert!(f.confirmed(REMOVE, id, &old, &[]).is_err());
        assert_eq!(fs::read(&extra).unwrap(), b"keep");
        fs::remove_file(extra).unwrap();
    }
    write(&f.file("speaker"), b"corrupt");
    assert!(matches!(
        f.confirmed(REMOVE, id, &f.component_token(id), &[]),
        Err(Error::Hash)
    ));
    assert_eq!(f.state(), state);
    assert_eq!(fs::read(f.file("speaker")).unwrap(), b"corrupt");
    assert!(f.root.join(".light.installed").is_file());
    f.run("verify", "light").unwrap();
}

#[test]
fn mixed_legacy_removal_keeps_unknown_layouts_and_unrelated_files() {
    let f = Fixture::new();
    let release = f.legacy(false, true);
    let speaker = f.legacy(true, false);
    let note = release.join("qwen/README.md");
    write(&note, b"keep");
    let scan = f.install("turbo_hy18q8");
    assert!(preview(&scan, "qwen17,speaker").is_none());
    let scan = f.delete_components("qwen17,turbo");
    assert_eq!(f.state(), json!({"active":false}));
    assert_eq!(scan["speaker"]["installed"], true);
    assert_eq!(fs::read(note).unwrap(), b"keep");
    assert!(speaker.join("speaker.bin").is_file());
    assert!(release.join("runtime").is_dir());
    assert!(release.join("hy/hy18q8.bin").is_file());
    assert!(!release.join("qwen/qwen17.bin").exists() && !f.file("turbo").exists());
}
