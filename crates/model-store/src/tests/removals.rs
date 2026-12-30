use super::*;

#[test]
fn abandoned_downloads_are_counted_once_and_clear_only_confirmed_files() {
    let f = Fixture::new();
    f.install("accurate");
    f.reply("hy18q4", b"hy", None);
    assert!(f.run("install", "light").is_err());
    write(&f.partial("speaker"), b"sp");
    write(&f.root.join("partial/speaker/notes"), b"keep");
    let scan = f.scan();
    let parts = &scan["partials"];
    assert_eq!(profile(&scan, "light")["partial_bytes"], 8);
    assert_eq!(profile(&scan, "wsmall_hy18q4")["partial_bytes"], 2);
    assert_eq!(parts["bytes"], 10);
    assert_eq!(parts["keys"], json!(["hy18q4", "qwen06", "speaker"]));
    let token = parts["token"].as_str().unwrap();
    assert_eq!(token.len(), 64);
    assert!(f.run("clear_partials", "").is_err());
    assert!(f.run("clear", token).is_err());
    write(&f.root.join("pending.json"), br#"{"id":"light"}"#);
    assert!(f.run("clear_partials", token).is_err());
    fs::remove_file(f.root.join("pending.json")).unwrap();
    write(&f.partial("hy18q4"), b"hy1");
    assert!(f.run("clear_partials", token).is_err());
    assert_eq!(fs::read(f.partial("speaker")).unwrap(), b"sp");
    let replacement = f.scan();
    let token = replacement["partials"]["token"].as_str().unwrap();
    let result = f.run("clear_partials", token).unwrap();
    assert!(result["partials"].is_null());
    assert_eq!(profile(&result, "light")["partial_bytes"], 0);
    assert_eq!(
        fs::read(f.root.join("partial/speaker/notes")).unwrap(),
        b"keep"
    );
    f.run("verify", "accurate").unwrap();
}

#[test]
fn interrupted_repairs_are_not_discarded_as_downloads() {
    let f = Fixture::new();
    write(&f.partial("qwen06"), b"qwen06");
    write(&f.partial("hy18q4"), b"hy");
    let scan = f.scan();
    let token = scan["partials"]["token"].as_str().unwrap();
    write(
        &f.root.join("components/.qwen06.previous/qwen06.bin"),
        b"qwen06",
    );
    assert!(f.run("clear_partials", token).is_err());
    assert_eq!(fs::read(f.partial("hy18q4")).unwrap(), b"hy");
    assert_eq!(fs::read(f.partial("qwen06")).unwrap(), b"qwen06");
}

#[test]
fn new_pairs_reuse_downloads_and_keep_shared_files() {
    let f = Fixture::new();
    let scan = f.install("turbo_hy7iq2");
    let turbo = profile(&scan, "turbo_hy18q4");
    assert!(turbo["asr_installed"] == true && turbo["mt_installed"] == false);
    let small = profile(&scan, "wsmall_hy7iq2");
    assert!(small["mt_installed"] == true && small["asr_installed"] == false);
    f.install("wsmall_hy7iq2");
    f.install("turbo_hy18q4");
    assert_eq!(f.calls.borrow().len(), 4);
    assert!(f.remove("remove", "turbo_hy7iq2", &[]).is_err());
    f.remove("remove", "wsmall_hy7iq2", &[]).unwrap();
    f.run("verify", "turbo_hy7iq2").unwrap();
    f.run("verify", "turbo_hy18q4").unwrap();
}

#[test]
fn pre_receipt_7b_ownership_survives_a_new_explicit_pairing() {
    for (old, new) in [("advanced", "turbo_hy7q4"), ("maximum", "wsmall_hy7q8")] {
        let f = Fixture::new();
        f.install(old);
        let receipt = f.root.join(format!(".{old}.installed"));
        fs::remove_file(&receipt).unwrap();
        f.install("accurate");
        f.remove("remove", "accurate", &[]).unwrap();
        assert!(!receipt.exists());
        f.run("verify", old).unwrap();
        f.install(new);
        assert!(receipt.is_file());
        f.remove("remove", new, &[]).unwrap();
        f.run("verify", old).unwrap();
        f.remove("remove", old, &[]).unwrap();
    }
}

#[test]
fn importing_a_shared_translator_preserves_the_destinations_older_pair() {
    let source = Fixture::new();
    source.install("turbo_hy7q4");
    let dest = Fixture::new();
    dest.install("advanced");
    fs::remove_file(dest.root.join(".advanced.installed")).unwrap();

    dest.run("import", source.root.to_str().unwrap()).unwrap();
    dest.remove("remove", "turbo_hy7q4", &[]).unwrap();
    dest.run("verify", "advanced").unwrap();
    source.run("verify", "turbo_hy7q4").unwrap();
}

#[test]
fn implicit_pair_does_not_claim_7b_translator() {
    let f = Fixture::new();
    f.install("accurate");
    f.install("turbo_hy7q4");
    assert_eq!(f.status("advanced")["installed"], true);
    f.remove("remove", "turbo_hy7q4", &[]).unwrap();
    assert!(!f.file("hy7q4").exists());
    f.run("verify", "accurate").unwrap();
}

#[test]
fn protect_explicit_shared_profile_and_independent_speaker() {
    let f = Fixture::new();
    f.install("accurate");
    f.install("efficient");
    assert!(
        f.remove("remove", "efficient", &["accurate", "efficient"])
            .is_err()
    );
    let scan = f.remove("remove", "efficient", &["accurate"]).unwrap();
    assert!(scan["paths"]["accurate"].is_object() && scan["paths"]["efficient"].is_null());
    let scan = f.install("speaker");
    assert!(Path::new(scan["paths"]["speaker"]["model"].as_str().unwrap()).is_file());
    f.remove("remove", "speaker", &["accurate"]).unwrap();
    assert_eq!(f.status("speaker")["installed"], false);
}

#[test]
fn both_platforms_retain_shared_recognizers_in_both_directions() {
    for (data, asr) in [(base(), "qwen17"), (portable(), "qwen17cpu")] {
        for (removed, kept) in [
            ("advanced", "maximum"),
            ("maximum", "advanced"),
            ("maximum", "accurate"),
            ("efficient", "advanced"),
        ] {
            let f = Fixture::with_catalog(data.clone());
            f.install(removed);
            f.install(kept);
            for protected in [[removed, kept], [kept, removed]] {
                assert!(f.remove("remove", removed, &protected).is_err());
            }
            let status = f.status(removed);
            f.remove("remove", removed, &[]).unwrap();
            f.run("verify", kept).unwrap();
            assert!(!f.file(status["hy"].as_str().unwrap()).exists());
            assert!(f.file(asr).is_file());
            f.remove("remove", kept, &[]).unwrap();
            assert!(!f.file(asr).exists());
        }
    }
}

#[test]
fn implicit_pairs_do_not_prevent_removal() {
    let f = Fixture::new();
    f.install("accurate");
    let scan = f.install("light");
    assert_eq!(profile(&scan, "efficient")["installed"], true);
    assert_eq!(profile(&scan, "balanced")["installed"], true);
    let scan = f.remove("remove", "accurate", &["light"]).unwrap();
    assert_eq!(scan["paths"].as_object().unwrap().len(), 1);
    assert!(scan["paths"]["light"].is_object());
}

#[test]
fn reject_expanded_plan_after_sharing_changes() {
    let f = Fixture::new();
    f.install("light");
    f.install("balanced");
    let old = f.status("light");
    let token = old["removal_token"].as_str().unwrap();
    assert_eq!(old["removal_parts"], json!(["hy18q4"]));
    assert!(catalog::digest(token, 64));
    assert_eq!(f.status("light")["removal_token"], token);
    f.remove("remove", "balanced", &[]).unwrap();
    let new = f.status("light");
    assert_eq!(new["removal_parts"], json!(["qwen06", "hy18q4"]));
    assert_ne!(new["removal_token"], token);
    assert_eq!(
        f.confirmed("remove", "light", token, &[])
            .unwrap_err()
            .message(),
        STALE
    );
    assert!(f.root.join(".light.installed").exists());
    assert_eq!(f.status("light")["installed"], true);
    f.remove("remove", "light", &[]).unwrap();
    assert_eq!(f.status("light")["installed"], false);
}

#[test]
fn reject_receipt_change_even_when_component_paths_are_identical() {
    let f = Fixture::new();
    f.install("light");
    f.install("accurate");
    f.select(json!({"active":{"id":"light"}}));
    let old = f.status("light");
    let token = old["removal_token"].as_str().unwrap();
    assert_eq!(old["removal_parts"], json!(["qwen06", "hy18q4"]));
    let paths = f.scan()["paths"].clone();
    assert_eq!(f.install("balanced")["paths"], paths);
    assert_eq!(f.status("light")["removal_parts"], json!(["hy18q4"]));
    assert_eq!(
        f.confirmed("remove_current", "light", token, &[])
            .unwrap_err()
            .message(),
        STALE
    );
    assert_eq!(f.state(), json!({"active":{"id":"light"}}));
    f.remove("remove_current", "light", &[]).unwrap();
    assert_eq!(f.status("balanced")["installed"], true);
}

#[test]
fn reject_empty_mismatched_and_same_size_replacement_confirmations() {
    let f = Fixture::new();
    f.install("light");
    f.install("speaker");
    f.select(json!({"active":{"id":"light"}}));
    let scan = f.scan();
    let token = profile(&scan, "light")["removal_token"].as_str().unwrap();
    let speaker = scan["speaker"]["removal_token"].as_str().unwrap();
    assert_eq!(profile(&scan, "advanced")["removal_token"], "");
    for invalid in ["", &"0".repeat(64), speaker] {
        assert_eq!(
            f.confirmed("remove_current", "light", invalid, &[])
                .unwrap_err()
                .message(),
            STALE
        );
    }
    assert_eq!(
        f.confirmed("remove", "speaker", token, &[])
            .unwrap_err()
            .message(),
        STALE
    );
    let original = f.file("qwen06");
    let replacement = f.root.join("replacement.bin");
    write(&replacement, fs::read(&original).unwrap());
    fs::rename(replacement, original).unwrap();
    assert_eq!(
        f.confirmed("remove_current", "light", token, &[])
            .unwrap_err()
            .message(),
        STALE
    );
    assert_eq!(f.state(), json!({"active":{"id":"light"}}));
    assert_eq!(f.status("light")["installed"], true);
    assert_eq!(f.status("speaker")["installed"], true);
}

#[test]
fn recheck_selection_and_directory_entries_before_deselection() {
    for change_state in [true, false] {
        let f = Fixture::new();
        f.install("light");
        let initial = json!({"active":{"id":"light"}});
        let changed = json!({"active":{"id":"light"},"previous":{"id":"accurate"}});
        f.select(initial.clone());
        let extra = f.root.join("components/qwen06/notes.txt");
        let status = f.status("light");
        let request = Request {
            token: status["removal_token"].as_str(),
            ..f.request("remove_current", "light")
        };
        // The initial preview has already been accepted when hashing starts.
        let result = f.execute(&f.root, request, |event| {
            assert_eq!(event["stage"], "verifying");
            if change_state {
                f.select(changed.clone())
            } else {
                write(&extra, b"keep")
            }
            Ok(())
        });
        assert_eq!(result.unwrap_err().message(), STALE);
        assert_eq!(f.status("light")["installed"], true);
        assert!(f.root.join(".light.installed").exists());
        if change_state {
            assert_eq!(f.state(), changed);
        } else {
            assert_eq!(f.state(), initial);
            assert_eq!(fs::read(extra).unwrap(), b"keep");
        }
    }
}

#[test]
fn preflight_blocks_unknown_contents_and_repair_backups() {
    let f = Fixture::new();
    for id in ["light", "accurate", "speaker"] {
        f.install(id);
    }
    f.select(json!({"active":{"id":"light"}}));
    for (id, path, reason) in [
        ("light", "components/.qwen06.previous", "복구"),
        ("light", "components/hy18q4/notes.txt", "다른 파일"),
        ("speaker", "components/.speaker.previous", "복구"),
        ("speaker", "components/speaker/notes.txt", "다른 파일"),
    ] {
        let status = f.status(id);
        let token = status["removal_token"].as_str().unwrap();
        assert!(!token.is_empty());
        let extra = f.root.join(path);
        write(&extra, b"keep");
        let scan = f.scan();
        let status = profile(&scan, id);
        assert_eq!(status["installed"], true);
        assert_eq!(status["removable"], false);
        assert!(status["removal_reason"].as_str().unwrap().contains(reason));
        assert_eq!(status["removal_token"], "");
        assert_eq!(status["removal_parts"], json!([]));
        assert_eq!(status["removal_affects"], json!([]));
        assert_eq!(status["removal_bytes"], 0);
        if id == "light" {
            assert_eq!(scan["clear_bytes"], 0);
            assert_eq!(scan["clear_token"], "");
            assert!(scan["clear_reason"].as_str().unwrap().contains(reason));
        }
        let action = if id == "light" {
            "remove_current"
        } else {
            "remove"
        };
        assert_eq!(
            f.confirmed(action, id, token, &[]).unwrap_err().message(),
            STALE
        );
        assert!(f.root.join(".light.installed").is_file());
        assert_eq!(fs::read(&extra).unwrap(), b"keep");
        assert_eq!(f.state(), json!({"active":{"id":"light"}}));
        fs::remove_file(extra).unwrap();
    }
}

#[test]
fn preflight_ignores_shared_components_that_are_kept() {
    let f = Fixture::new();
    f.install("light");
    f.install("balanced");
    let backup = f.root.join("components/.qwen06.previous");
    fs::create_dir(&backup).unwrap();
    let scan = f.scan();
    assert!(scan["clear_reason"].as_str().unwrap().contains("복구"));
    let preview = profile(&scan, "light");
    assert_eq!(preview["removal_parts"], json!(["hy18q4"]));
    assert_eq!(preview["removal_reason"], "");
    f.remove("remove", "light", &[]).unwrap();
    assert_eq!(f.status("balanced")["installed"], true);
    assert!(backup.is_dir());
}

#[test]
fn clear_shared_pair_cycle_without_touching_speaker_partials_or_unmanaged_files() {
    let f = Fixture::new();
    for id in ["light", "accurate", "speaker"] {
        f.install(id);
    }
    f.select(json!({"active":{"id":"balanced"},"previous":{"id":"efficient"}}));
    write(&f.partial("hy7q4"), b"hy");
    let other = f.root.join("components/custom/notes.txt");
    write(&other, b"keep");
    let scan = f.scan();
    assert!(
        scan["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["removable"] == false)
    );
    assert_eq!(
        scan["clear_profiles"],
        json!(["light", "balanced", "efficient", "accurate"])
    );
    assert_eq!(scan["clear_bytes"], 24);
    let scan = f
        .run("clear", scan["clear_token"].as_str().unwrap())
        .unwrap();
    assert_eq!(f.state(), json!({"active":false}));
    assert_eq!(scan["paths"].as_object().unwrap().len(), 1);
    assert!(scan["paths"]["speaker"].is_object());
    assert_eq!(scan["clear_bytes"], 0);
    assert_eq!(fs::read(f.partial("hy7q4")).unwrap(), b"hy");
    assert_eq!(fs::read(other).unwrap(), b"keep");
    assert!(
        !f.root.join(".light.installed").exists() && !f.root.join(".accurate.installed").exists()
    );
}

#[test]
fn clear_counts_detached_recognizer() {
    let f = Fixture::new();
    f.install("light");
    f.install("advanced");
    f.remove("remove", "advanced", &[]).unwrap();
    let scan = f.remove("remove", "light", &[]).unwrap();
    assert_eq!(scan["clear_profiles"], json!([]));
    assert_eq!(scan["clear_bytes"], 6);
    f.run("clear", scan["clear_token"].as_str().unwrap())
        .unwrap();
    assert!(!f.file("qwen17").exists());
}

#[test]
fn clear_requires_fresh_confirmation_and_verified_hashes() {
    let f = Fixture::new();
    let old = f.install("light");
    let new = f.install("accurate");
    for token in ["", old["clear_token"].as_str().unwrap()] {
        assert_eq!(f.run("clear", token).unwrap_err().message(), STALE);
    }
    f.select(json!({"active":{"id":"accurate"}}));
    assert_eq!(
        f.run("clear", new["clear_token"].as_str().unwrap())
            .unwrap_err()
            .message(),
        STALE
    );
    write(&f.file("qwen17"), b"custom");
    assert!(matches!(
        f.run("clear", f.scan()["clear_token"].as_str().unwrap()),
        Err(Error::Hash)
    ));
    assert_eq!(f.state(), json!({"active":{"id":"accurate"}}));
    assert_eq!(fs::read(f.file("qwen17")).unwrap(), b"custom");
    assert_eq!(f.status("light")["installed"], true);
    assert_eq!(f.status("accurate")["installed"], true);
}

#[test]
fn damaged_selection_keeps_inventory_visible_but_disables_deletion() {
    let f = Fixture::new();
    f.install("accurate");
    for bytes in [b"[]".to_vec(), b"{".to_vec(), vec![b'x'; 32_000]] {
        write(&f.root.join("selection.json"), bytes);
        let scan = f.scan();
        assert_eq!(scan["selection_error"], UNREADABLE_SELECTION);
        assert_eq!(scan["clear_token"], "");
        assert_eq!(scan["clear_reason"], BAD_SELECTION);
        let p = profile(&scan, "accurate");
        assert_eq!(p["installed"], true);
        assert_eq!(p["removal_reason"], BAD_SELECTION);
        assert_eq!(p["removable"], false);
        assert!(f.run("download", "light").is_err());
    }
}

#[test]
fn first_download_and_removing_previous_preserve_the_selected_profile() {
    let f = Fixture::new();
    let scan = f.run("download", "light").unwrap();
    assert!(scan["paths"]["light"].is_object());
    assert!(!f.root.join("selection.json").exists());
    let state = json!({"active":{"id":"light"},"previous":{"id":"balanced"}});
    f.select(state.clone());
    f.run("download", "balanced").unwrap();
    assert_eq!(f.state(), state);
    f.calls.take();
    let scan = f.remove("remove", "balanced", &[]).unwrap();
    assert_eq!(f.state(), json!({"active":{"id":"light"}}));
    assert_eq!(scan["paths"].as_object().unwrap().len(), 1);
    assert!(scan["paths"]["light"].is_object() && f.calls.borrow().is_empty());
}

#[test]
fn explicit_current_removal_never_falls_back() {
    let f = Fixture::new();
    f.install("light");
    f.install("accurate");
    let state = json!({"active":{"id":"light"},"previous":{"id":"accurate"}});
    f.select(state.clone());
    let scan = f.scan();
    let light = profile(&scan, "light");
    assert_eq!(light["removal_affects"], json!(["balanced", "efficient"]));
    assert_eq!(light["removal_bytes"], light["installed_bytes"]);
    assert_eq!(profile(&scan, "balanced")["removable"], false);
    assert!(f.remove("remove", "light", &[]).is_err());
    assert!(f.remove("remove_current", "accurate", &[]).is_err());
    assert_eq!(f.state(), state);
    let scan = f.remove("remove_current", "light", &[]).unwrap();
    assert_eq!(
        f.state(),
        json!({"active":false,"previous":{"id":"accurate"}})
    );
    assert_eq!(scan["paths"].as_object().unwrap().len(), 1);
    assert!(scan["paths"]["accurate"].is_object());
    f.remove("remove", "accurate", &[]).unwrap();
    assert_eq!(f.state(), json!({"active":false}));
}

#[test]
fn download_pins_effective_profile_before_repairing_stale_active() {
    let f = Fixture::new();
    f.install("accurate");
    f.select(json!({"active":{"id":"light"},"previous":{"id":"accurate"}}));
    f.run("download", "light").unwrap();
    assert_eq!(f.state()["active"]["id"], "accurate");
}

#[test]
fn unselected_download_keeps_shared_translator_or_asr() {
    let f = Fixture::new();
    for id in ["light", "balanced", "accurate"] {
        f.run("download", id).unwrap();
    }
    assert!(f.remove("remove", "balanced", &[]).is_err());
    let scan = f.remove("remove", "light", &[]).unwrap();
    assert_eq!(scan["paths"].as_object().unwrap().len(), 2);
    assert!(scan["paths"]["balanced"].is_object() && scan["paths"]["accurate"].is_object());
    let scan = f.remove("remove", "accurate", &[]).unwrap();
    assert_eq!(scan["paths"].as_object().unwrap().len(), 1);
    assert!(scan["paths"]["balanced"].is_object());
}

#[test]
fn trial_publishes_verified_components_without_selecting_or_reviving_profiles() {
    let f = Fixture::new();
    let scan = f.run("trial", "light").unwrap();
    assert!(scan["paths"]["light"].is_object());
    assert!(!f.root.join("selection.json").exists());
    let selected = json!({"active":{"id":"light"},"previous":{"id":"balanced"}});
    f.select(selected.clone());
    f.run("trial", "balanced").unwrap();
    assert_eq!(f.state(), selected);
    let stale = json!({"active":{"id":"accurate"},"previous":{"id":"light"}});
    f.select(stale.clone());
    f.calls.take();
    assert!(f.run("trial", "accurate").is_err());
    assert!(f.calls.borrow().is_empty());
    assert_eq!(f.state(), stale);
}
