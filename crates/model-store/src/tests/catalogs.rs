use super::*;

#[test]
fn scan_embedded_catalog_without_creating_a_store() {
    let fixture = Fixture::new();
    let context = Context {
        speaker_home: None,
        downloader: None,
        free: &files::available_space,
        progress: &|_| panic!("unexpected progress"),
    };
    let scan = context
        .execute(&fixture.root, &base(), fixture.request("scan", ""))
        .unwrap();
    assert!(!fixture.root.exists());
    assert_eq!(scan["paths"], json!({}));
    assert_eq!(scan["profiles"].as_array().unwrap().len(), 36);
    assert_eq!(scan["profiles"][0]["download_bytes"], 2_359_203_394u64);
    let speaker = &scan["speaker"];
    assert_eq!(speaker["id"], "speaker");
    assert_eq!(speaker["name"], "화자 구분");
    assert_eq!(speaker["model_name"], "WeSpeaker ResNet34 (VoxCeleb)");
    assert_eq!(speaker["available"], true);
    assert_eq!(speaker["installed"], false);
    assert_eq!(speaker["installed_bytes"], 26_534_404);
    assert_eq!(speaker["download_bytes"], 26_534_404);
    assert!(scan["free_bytes"].is_u64());
}

fn pinned_revision(url: &str) -> bool {
    url.split_once("/resolve/")
        .and_then(|(_, rest)| rest.split_once('/'))
        .is_some_and(|(rev, _)| catalog::digest(rev, 40))
}

#[test]
fn catalog_pins_and_all_profile_combinations() {
    let catalog = Catalog::parse(&base()).unwrap();
    let ids: Vec<_> = catalog
        .profiles
        .iter()
        .take(6)
        .map(|p| p.id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "light",
            "balanced",
            "efficient",
            "accurate",
            "advanced",
            "maximum"
        ]
    );
    for p in catalog.profiles.iter().skip(6).filter(|p| !p.speaker()) {
        assert_eq!(p.id, p.keys.join("_"));
    }
    for asr in [
        "qwen06",
        "qwen17",
        "qwen06lite",
        "qwen17lite",
        "turbo",
        "wsmall",
    ] {
        for mt in ["hy18q4", "hy18q8", "hy7iq2", "hy7q4", "hy7q8"] {
            assert_eq!(
                catalog
                    .profiles
                    .iter()
                    .filter(|p| p.keys == [asr, mt])
                    .count(),
                1
            );
        }
    }
    let speaker = &catalog.parts["speaker"].files;
    assert_eq!(speaker.len(), 1);
    assert_eq!(speaker[0].path, "wespeaker_en_voxceleb_resnet34.onnx");
    assert_eq!(
        speaker[0].sha256,
        "6928c40c3b5c695352998c261cb6f2250c4e52a991e324c0f63c2e10fe7c31f8"
    );
    for (key, size, filename) in [
        ("turbo", 874_188_075, "ggml-large-v3-turbo-q8_0.bin"),
        ("wsmall", 190_085_487, "ggml-small-q5_1.bin"),
        ("wsmallq8", 264_464_607, "ggml-small-q8_0.bin"),
        ("wmediumq5", 539_212_467, "ggml-medium-q5_0.bin"),
        ("turboq5", 574_041_195, "ggml-large-v3-turbo-q5_0.bin"),
        ("hy7iq2", 3_868_365_664, "Hy-MT3-7B-IQ2.gguf"),
        ("qwen06lite", 712_778_752, "model.safetensors"),
        ("qwen17lite", 1_607_630_579, "model.safetensors"),
    ] {
        let part = &catalog.parts[key];
        assert_eq!(part.bytes(), size);
        let weight = part.files.iter().max_by_key(|f| f.size).unwrap();
        assert!(weight.url.ends_with(&format!("/{filename}?download=true")));
        assert_eq!(
            weight.path,
            if filename.ends_with(".bin") {
                "model.bin"
            } else {
                filename
            }
        );
        assert!(part.files.iter().all(|file| pinned_revision(&file.url)));
    }
}

#[test]
fn qwen_and_legacy_installer_pins() {
    let catalog = Catalog::parse(&base()).unwrap();
    let qwen = &catalog.parts["qwen06"];
    let qwen17 = &catalog.parts["qwen17"];
    assert_eq!(qwen.bytes(), 1_010_771_234);
    assert_eq!(qwen.files.len(), qwen17.files.len());
    for file in &qwen.files {
        assert!(qwen17.files.iter().any(|entry| file.path == entry.path));
        assert_eq!(
            file.url,
            format!(
                "https://huggingface.co/mlx-community/Qwen3-ASR-0.6B-8bit/resolve/89e96d92ba34aca20b3e29fb10cc284097d1219f/{}?download=true",
                file.path
            )
        );
    }
    let weight = qwen
        .files
        .iter()
        .find(|f| f.path == "model.safetensors")
        .unwrap();
    assert_eq!(weight.size, 1_006_229_426);
    assert_eq!(
        weight.sha256,
        "b5bfe4abc1b4c6e58b633096682ec2b6297298add1527119936107d211adf0e8"
    );
    let old = qwen17
        .files
        .iter()
        .find(|f| f.path == "model.safetensors")
        .unwrap();
    assert!(
        old.url
            .contains("/a8379a2e2f9e313c9292cdf1af4055ab56d50d55/")
    );
    assert_eq!(
        old.sha256,
        "bf304b009cc7eca79283056f787b44c952d24ac22cec787b39732bba3c23c13c"
    );
    let hy = &catalog.parts["hy18q8"].files[0];
    assert_eq!(hy.size, 1_908_528_448);
    assert!(
        hy.url
            .contains("/02969629feae5b30a9c084179517a5de188f8862/")
    );
    assert_eq!(
        hy.sha256,
        "03e246991a57d31fe01ac203331e032eabd327ffd0098e570411b811f6119af8"
    );
}

#[test]
fn portable_shards_revisions_and_first_six_transfer_sizes() {
    let data = portable();
    let catalog = Catalog::parse(&data).unwrap();
    assert_eq!(catalog.profiles.len(), 27); // Includes speaker.
    for (key, size, shards) in [
        ("qwen06cpu", 1_880_560_703, 1),
        ("qwen17cpu", 4_703_055_333, 2),
    ] {
        let part = &catalog.parts[key];
        assert_eq!(part.bytes(), size);
        assert_eq!(
            part.files
                .iter()
                .filter(|f| f.path.ends_with(".safetensors"))
                .count(),
            shards
        );
        for entry in &part.files {
            assert!(
                entry.url.starts_with("https://huggingface.co/Qwen/")
                    && pinned_revision(&entry.url)
            );
        }
    }
    let mut fixture = Fixture::new();
    fixture.data = data;
    let scan = fixture.scan();
    let sizes: Vec<_> = scan["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .take(6)
        .map(|p| p["download_bytes"].as_u64().unwrap())
        .collect();
    assert_eq!(
        sizes,
        [
            3_228_992_863,
            3_789_089_151,
            6_051_487_493,
            6_611_583_781,
            9_848_586_565,
            13_428_803_941
        ]
    );
}

#[test]
fn reject_unknown_profiles_duplicates_and_malformed_pins_before_writes() {
    let mut f = Fixture::new();
    assert!(f.run("install", "unknown").is_err());
    assert!(f.run("arbitrary", "speaker").is_err());
    for id in ["speaker", "balanced", "../x"] {
        f.data["profiles"][0]["id"] = id.into();
        assert!(f.run("install", id).is_err());
    }
    f.data["profiles"][0]["id"] = "light".into();
    for (key, value) in [
        ("path", json!("../bad")),
        ("sha256", json!("bad")),
        ("size", json!(0)),
        ("size", json!(1.5)),
        ("size", json!(true)),
        ("url", json!("http://bad")),
        ("url", json!("https://user@bad")),
        ("size", json!(u64::MAX)),
    ] {
        f.data["components"]["qwen06"]["files"][0][key] = value;
        assert!(f.run("install", "light").is_err());
        f.data["components"]["qwen06"]["files"][0] = entry("qwen06");
    }
    f.data["components"]["qwen06"]["files"] = json!([entry("a"), entry("A")]);
    assert!(f.run("install", "light").is_err());
    assert!(f.calls.borrow().is_empty() && !f.root.exists());
}

#[test]
fn token_encoding_includes_unicode_and_preserves_v2_previews() {
    let token = tokens::token((
        ("경로/😀", 1, 2, 3, 13),
        ["a", "b"],
        ("", Option::<String>::None),
    ))
    .unwrap();
    assert_eq!(
        token,
        "d908508e445cd84f6ada04686bfe2f7f3580bcaa690b276115cd5f0dd68047eb"
    );
}

#[test]
fn errors_are_actionable_and_redact_private_paths() {
    for (kind, hint) in [
        (io::ErrorKind::StorageFull, "저장 공간"),
        (io::ErrorKind::PermissionDenied, "권한"),
    ] {
        let message = Error::from(io::Error::new(kind, "private")).message();
        assert!(message.contains(hint) && !message.contains("private"));
    }
}

#[test]
fn only_explicit_transfer_jobs_can_construct_a_downloader() {
    let f = Fixture::new();
    for action in [
        "scan",
        "import",
        "verify",
        "clear",
        "clear_partials",
        "remove",
        "remove_current",
        "remove_components",
        "cancel",
        "unknown",
    ] {
        assert!(!f.request(action, "light").transfers());
    }
    for action in ["install", "stage", "download", "trial"] {
        assert!(f.request(action, "light").transfers());
    }
}
