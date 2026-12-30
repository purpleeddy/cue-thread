use super::*;

impl Fixture {
    pub(super) fn legacy(&self, speaker: bool, recognized: bool) -> PathBuf {
        let root = if speaker {
            self.dir.path().join("SpeakerModels")
        } else {
            self.root.clone()
        };
        let directory = if recognized {
            format!("v1-{}", "a".repeat(32))
        } else {
            "v1".into()
        };
        let release = root.join("releases").join(&directory);
        let mut manifest = json!({"directory":directory, "schema":1});
        let entries: &[(&str, &str)] = if speaker {
            &[("speaker", "model")]
        } else {
            &[("qwen17", "qwen"), ("hy18q8", "hy")]
        };
        for &(key, role) in entries {
            let folder = if speaker {
                release.clone()
            } else {
                release.join(role)
            };
            let file = &self.data["components"][key]["files"][0];
            write(&folder.join(file["path"].as_str().unwrap()), key);
            manifest[format!("{role}_sha256")] = file["sha256"].clone();
            if speaker {
                manifest["model"] = file["path"].clone();
            }
        }
        fs::create_dir(release.join("runtime")).unwrap();
        write(&root.join("active.json"), manifest.to_string());
        release
    }
}

#[test]
fn legacy_removal_preserves_shared_translator_speaker_runtime_and_user_files() {
    let f = Fixture::new();
    let release = f.legacy(false, true);
    let speaker = f.legacy(true, true);
    let note = release.join("qwen/README.md");
    write(&note, b"keep");
    let scan = f.install("turbo_hy18q8");
    let current = profile(&scan, "accurate");
    assert!(current["legacy"] == true && current["removable"] == true);
    assert_eq!(current["removal_parts"], json!(["qwen17"]));
    assert_eq!(current["removal_bytes"], 6);
    assert_eq!(scan["clear_bytes"], 5);
    let scan = f.remove("remove_current", "accurate", &[]).unwrap();
    assert_eq!(f.state()["active"], false);
    assert_eq!(profile(&scan, "turbo_hy18q8")["installed"], true);
    assert_eq!(fs::read(note).unwrap(), b"keep");
    assert!(release.join("runtime").is_dir());
    assert_eq!(scan["speaker"]["removable"], true);
    f.remove("remove", "speaker", &[]).unwrap();
    assert_eq!(f.status("speaker")["installed"], false);
    assert!(speaker.join("runtime").is_dir());
}

#[test]
fn legacy_hash_mismatch_aborts_before_any_deletion_or_deselection() {
    let f = Fixture::new();
    let release = f.legacy(false, true);
    write(&release.join("hy/hy18q8.bin"), b"xxxxxx");
    assert!(matches!(
        f.remove("remove_current", "accurate", &[]),
        Err(Error::Hash)
    ));
    assert!(release.join("qwen/qwen17.bin").is_file());
    assert_eq!(f.state(), json!({}));
}

#[test]
fn unrecognized_legacy_layout_is_read_only_and_excluded_from_clear() {
    let f = Fixture::new();
    f.legacy(false, false);
    f.install("accurate");
    assert_eq!(f.status("accurate")["legacy"], true);
    assert!(f.remove("remove_current", "accurate", &[]).is_err());
    assert!(f.calls.borrow().is_empty());
    let scan = f.run("download", "advanced").unwrap();
    assert_eq!(profile(&scan, "accurate")["removable"], false);
    assert_eq!(profile(&scan, "advanced")["removable"], true);
    assert_eq!(profile(&scan, "advanced")["removal_bytes"], 5);
    f.remove("remove", "advanced", &["accurate"]).unwrap();
    f.run("verify", "accurate").unwrap();
    assert_eq!(f.status("accurate")["legacy"], true);
    assert!(!f.file("hy7q4").exists());
    let scan = f.install("advanced");
    assert_eq!(scan["clear_bytes"], 5);
    assert_eq!(scan["clear_profiles"], json!(["advanced"]));
    let cleared = f
        .run("clear", scan["clear_token"].as_str().unwrap())
        .unwrap();
    assert_eq!(cleared["paths"].as_object().unwrap().len(), 1);
    assert_eq!(profile(&cleared, "accurate")["legacy"], true);
    assert_eq!(cleared["clear_bytes"], 0);
}

#[test]
fn corrupted_legacy_weight_repaired_separately_and_original_untouched() {
    let f = Fixture::new();
    let release = f.legacy(false, false);
    let original = release.join("qwen/qwen17.bin");
    write(&original, b"xxxxxx");
    assert!(matches!(f.run("install", "accurate"), Err(Error::Hash)));
    assert!(f.calls.borrow().is_empty() && f.root.join("qwen17.legacy.invalid").exists());
    let scan = f.install("accurate");
    assert_eq!(fs::read(original).unwrap(), b"xxxxxx");
    assert_eq!(
        Path::new(scan["paths"]["accurate"]["qwen"].as_str().unwrap()),
        f.root.join("components/qwen17")
    );
}

#[test]
fn marked_external_stores_never_adopt_neighboring_legacy_files() {
    let f = Fixture::new();
    f.legacy(false, true);
    f.legacy(true, true);
    assert_eq!(f.scan()["paths"].as_object().unwrap().len(), 2);
    write(&f.root.join(".cuethread-store"), b"{}");
    assert_eq!(f.scan()["paths"], json!({}));
}

#[test]
fn equal_size_legacy_weights_use_first_catalog_entry() {
    let mut f = Fixture::new();
    f.data["components"]["qwen17"]["files"] = json!([entry("qwen17"), entry("second")]);
    let folder = f.legacy(false, true);
    write(&folder.join("qwen/second.bin"), b"second");
    assert_eq!(f.status("accurate")["legacy"], true);
}
