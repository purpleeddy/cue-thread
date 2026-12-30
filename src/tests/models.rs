use super::*;

mod streaming_score;
#[cfg(target_os = "macos")]
mod whisper_replay;

#[test]
fn asr_context_modes_match_synthetic_benchmark() {
    let recent = [
        "We asked Mira about Blue Vale.".into(),
        "Please call Mira again.".into(),
    ];
    let terms = [
        ("Blue Vale".into(), "블루 베일".into()),
        ("Red Pine".into(), "".into()),
    ];
    for (mode, expected) in [
        ("A", ""),
        ("B", "Please call Mira again."),
        (
            "C",
            "We asked Mira about Blue Vale. Please call Mira again.",
        ),
        ("D", "Mira"),
        ("E", "Blue Vale"),
        ("F", "Please call Mira again. Blue Vale, Mira"),
        ("G", "Blue Vale, Red Pine"),
        ("invalid", ""),
    ] {
        assert_eq!(asr_context(mode, &recent, &terms), expected);
    }
    let sensitive = [
        "My ID is 123.".into(),
        "Contact a@b.com".into(),
        "Visit example.org".into(),
    ];
    for mode in ["B", "C", "D", "E", "F"] {
        assert_eq!(asr_context(mode, &sensitive, &terms), "");
    }
    assert_eq!(asr_context("D", &["Use Mira Mira".into()], &terms), "");
    let mut expired = recent.to_vec();
    expired.extend(vec!["Next.".into(); 6]);
    assert_eq!(asr_context("F", &expired, &terms), "Next.");
    let many: Vec<_> = (0..9).map(|n| (format!("Z{n}"), String::new())).collect();
    assert_eq!(asr_context("G", &[], &many).split(", ").count(), 8);
    let long: Vec<_> = many
        .iter()
        .map(|(k, _)| (k.repeat(30), String::new()))
        .collect();
    assert_eq!(asr_context("G", &[], &long).len(), 122);
}

#[test]
fn vocabulary_replaces_user_entries_and_keeps_asr_only_terms_out_of_translation() {
    let mut models = Models::new();
    assert!(!models.asr_glossary);
    models.glossary = vec![
        ("Rust".into(), "기존".into()),
        ("RTC".into(), "통신".into()),
    ];
    models.set_user_terms(&[
        ("Rust".into(), "러스트".into()),
        ("HTTP/3".into(), "".into()),
    ]);
    assert_eq!(models.merged_terms(false), models.glossary);
    models.set_asr_glossary(true);
    let child = models.worker_models();
    assert!(child.asr_glossary);
    assert_eq!(child.user_terms, models.user_terms);
    assert_eq!(
        asr_context("G", &[], &models.merged_terms(false)),
        "Rust, HTTP/3, RTC"
    );
    assert_eq!(
        matching_terms(&models.merged_terms(true), "Rust HTTP/3 RTC"),
        [("Rust", "러스트"), ("RTC", "통신")]
    );
    models.set_user_terms(&[]);
    assert_eq!(models.merged_terms(true), models.glossary);
}

#[test]
fn only_matched_kana_spellings_enter_the_translation_request() {
    let mut models = Models::new();
    models.glossary.clear();
    models.set_user_terms(&[
        ("Blue Vale".into(), "ブルーベール".into()),
        ("North Port".into(), "ノースポート".into()),
        ("Telemetry".into(), String::new()),
    ]);
    assert_eq!(
        models.translation_terms("Use Blue Vale for telemetry."),
        [("Blue Vale".to_owned(), "ブルーベール".to_owned())]
    );
    assert!(models.translation_terms("For telemetry.").is_empty());
}

#[test]
fn glossary_only_supplies_matching_complete_terms() {
    let dictionary = [
        ("shared library".into(), "공유 라이브러리".into()),
        ("library".into(), "라이브러리".into()),
        ("RASP".into(), "런타임 애플리케이션 자가 보호".into()),
    ];
    assert_eq!(
        matching_terms(&dictionary, "A Shared Library uses RASP."),
        [
            ("shared library", "공유 라이브러리"),
            ("RASP", "런타임 애플리케이션 자가 보호"),
        ]
    );
    assert!(matching_terms(&dictionary, "The noisy rasp blocks the sublibrary.").is_empty());
}

// Keep the fixture directory alive until all children started by this test
// have been dropped. Compilation is outside the cancellation timeouts.
fn worker_fixture() -> impl Fn(&str) -> Command {
    let dir = tempfile::tempdir().unwrap();
    let name = format!("worker{}", std::env::consts::EXE_SUFFIX);
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/native/model_worker.rs");
    let status = Command::new("rustc")
        .args(["--edition=2024", "--crate-name", "cue_test_worker"])
        .arg(source)
        .arg("-o")
        .arg(dir.path().join(&name))
        .status()
        .unwrap();
    assert!(status.success());
    move |mode| {
        let mut command = local_command(&dir.path().join(&name));
        command.arg(mode);
        command
    }
}

#[test]
fn stdio_preserves_unicode_quotes_and_request_ids() {
    let fake = worker_fixture();
    let command = fake("echo");
    let mut worker = Worker::spawn(command, None).unwrap();
    let input = "조건 ‘unless’와 $(touch /tmp/not-a-command), \"한글\"";
    assert_eq!(
        worker
            .request(
                7,
                json!({"id":7,"text":input}),
                Duration::from_secs(2),
                None
            )
            .unwrap(),
        input
    );
    assert_eq!(
        worker
            .request(
                8,
                json!({"id":8,"text":"다음"}),
                Duration::from_secs(2),
                None
            )
            .unwrap(),
        "다음"
    );
}

#[test]
fn streaming_protocol_allows_empty_partials_and_checks_finish_flags() {
    let fake = worker_fixture();
    let command = fake("stream");
    let mut worker = Worker::spawn(command, None).unwrap();
    let result = worker
        .rpc(
            1,
            &json!({"id":1,"op":"stream_append","finish":false}),
            Duration::from_secs(2),
            None,
        )
        .unwrap();
    let partial = parse_stream_result(&result, false).unwrap();
    assert!(partial.text.is_empty());
    assert!(!partial.is_final);
    assert!(response_text(&result, false).is_err());
    let result = worker
        .rpc(
            2,
            &json!({"id":2,"op":"stream_append","finish":true}),
            Duration::from_secs(2),
            None,
        )
        .unwrap();
    assert!(parse_stream_result(&result, true).unwrap().is_final);
    assert!(parse_stream_result(&result, false).is_err());
    let revised = parse_stream_result(
        &json!({"text":"new text", "stable_text":"old", "is_final":false}),
        false,
    )
    .unwrap();
    assert!(revised.stable_text.is_empty());
}

#[test]
fn only_an_explicit_empty_final_can_withdraw_a_draft() {
    let mut reply = json!({"text":"", "is_final":true});
    assert!(!parse_stream_result(&reply, true).unwrap().rejected);
    reply["rejected"] = json!(true);
    assert!(parse_stream_result(&reply, true).unwrap().rejected);
    reply["text"] = json!("keep");
    assert!(parse_stream_result(&reply, true).is_err());
    reply["text"] = json!("");
    reply["is_final"] = json!(false);
    assert!(parse_stream_result(&reply, false).is_err());
}

#[test]
fn a_loaded_worker_handles_requests_without_reading_the_installation() {
    let fake = worker_fixture();
    let command = fake("echo");
    let mut models = Models {
        root: Err("설치를 사용할 수 없습니다.".into()),
        qwen: Some(Worker::spawn(command, None).unwrap()),
        ..Models::new()
    };
    assert!(models.stream_discard_for(1).is_ok());
    models.stop();
    assert!(models.stream_start_for(1).is_err());
}

#[test]
#[cfg(target_os = "macos")]
fn replay_uses_the_supplied_recognizer_to_choose_warmup_order() {
    let folder = tempfile::tempdir().unwrap();
    let models = Models {
        root: Err("no installation".into()),
        eval_qwen_path: Some(folder.path().to_path_buf()),
        ..Models::new()
    };
    assert!(!models.whisper_selected());
    File::create(folder.path().join("model.bin")).unwrap();
    assert!(models.worker_models().whisper_selected());
}

#[test]
fn separate_workers_reuse_a_probed_release_until_the_manifest_changes() {
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("cuethread-probe-{}-{suffix}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let manifest = root.join("active.json");
    let file = File::create(&manifest).unwrap();
    let stamp = file.metadata().unwrap().modified().unwrap();
    let app_models = Models {
        root: Ok(root.clone()),
        capabilities: Arc::new(Mutex::new(CapabilityCache {
            stamp: Some(stamp),
            probed: Some((
                Installation {
                    recognizer: root.join("qwen"),
                    translator: root.join("hy.gguf"),
                    server: root.join("server"),
                },
                (true, true),
            )),
        })),
        ..Models::new()
    };
    let recognition = app_models.worker_models();
    let translation = app_models.worker_models();
    assert_eq!(recognition.capabilities(), (true, true));
    assert_eq!(translation.capabilities(), (true, true));

    file.set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(3)))
        .unwrap();
    assert_eq!(app_models.capabilities(), (false, false));
    assert_eq!(recognition.capabilities(), (false, false));
    assert_eq!(translation.capabilities(), (false, false));
    fs::remove_file(manifest).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
fn timeout_is_bounded_and_stale_id_is_rejected() {
    let fake = worker_fixture();
    let command = fake("decoding");
    let mut worker = Worker::spawn(command, None).unwrap();
    let started = Instant::now();
    assert!(
        worker
            .request(1, json!({"id":1}), Duration::from_millis(80), None)
            .is_err()
    );
    drop(worker);
    assert!(started.elapsed() < Duration::from_secs(2));
    let command = fake("stale");
    let mut worker = Worker::spawn(command, None).unwrap();
    assert!(
        worker
            .request(1, json!({"id":1}), Duration::from_secs(2), None)
            .is_err()
    );
}

#[test]
fn generation_change_cancels_cold_load_and_decoding() {
    let fake = worker_fixture();
    for cold_load in [true, false] {
        let generation = Arc::new(AtomicU64::new(5));
        let cancellation = Cancellation {
            generation: generation.clone(),
            expected: 5,
        };
        let mut decoding_worker = (!cold_load).then(|| {
            let command = fake("decoding");
            Worker::spawn(command, Some(&cancellation)).unwrap()
        });
        // Schedule the cancellation after readiness for the decoding case.
        // Slow process creation must not accidentally exercise cold loading twice.
        let started = Instant::now();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            generation.store(6, Ordering::Release);
        });
        if let Some(mut worker) = decoding_worker.take() {
            assert!(
                worker
                    .request(
                        1,
                        json!({"id":1}),
                        Duration::from_secs(30),
                        Some(&cancellation)
                    )
                    .is_err()
            );
            drop(worker);
        } else {
            assert!(Worker::spawn(fake("loading"), Some(&cancellation)).is_err());
        }
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}

#[test]
fn language_changes_invalidate_only_the_recognizer() {
    let fake = worker_fixture();
    let spawn = || Worker::spawn(fake("echo"), None).unwrap();
    let mut models = Models {
        qwen: Some(spawn()),
        hy: Some(hy::Server::idle(spawn()._process)),
        ..Models::new()
    };
    models.set_bilingual_recognition(false);
    assert!(models.qwen.is_some());
    models.set_bilingual_recognition(true);
    assert!(models.qwen.is_none() && models.hy.is_some());
    assert!(models.worker_models().bilingual);
}

#[test]
fn explicit_asr_mode_overrides_the_inherited_language() {
    for (mode, bilingual, expected) in [
        ("qwen", true, Some(Some("1"))),
        ("qwen", false, Some(Some("0"))),
        ("hy", true, None),
        ("probe", false, None),
    ] {
        let command = recognizer_command(Path::new(""), mode, bilingual).unwrap();
        let setting = command
            .get_envs()
            .find(|(key, _)| *key == "CUETHREAD_BILINGUAL")
            .map(|(_, value)| value.map(|v| v.to_str().unwrap()));
        assert_eq!(setting, expected);
    }
}

#[test]
fn buffered_text_is_not_new_evidence_in_the_installer_or_live_pipeline() {
    let mut row = json!({"text":"old text", "is_final":false, "pending_samples":8001,
                         "windowed":true, "decoded_chunks":0});
    let end = |r: &Value| {
        parse_stream_result(r, r["is_final"] == true)
            .unwrap()
            .decoded_end_ms(3000)
    };
    assert_eq!(end(&row), None);
    row["decoded_chunks"] = json!(1);
    assert_eq!(end(&row), Some(2499));
    row["decoded_chunks"] = json!(0);
    row["is_final"] = json!(true);
    row["pending_samples"] = json!(0);
    assert_eq!(end(&row), Some(3000));
}

#[test]
fn windowed_asr_buffers_previews_but_must_flush_every_sample() {
    let mut response =
        json!({"text":"", "is_final":false, "pending_samples":24000,"windowed":true});
    assert!(parse_stream_result(&response, false).is_ok());
    let limit = crate::recognizer::MAX_WINDOW_PENDING;
    response["pending_samples"] = json!(limit - 1);
    assert!(parse_stream_result(&response, false).is_ok());
    response["pending_samples"] = json!(limit);
    assert!(parse_stream_result(&response, false).is_err());
    response["windowed"] = false.into();
    response["pending_samples"] = json!(64_000);
    assert!(parse_stream_result(&response, false).is_err());
    response["windowed"] = true.into();
    response["pending_samples"] = json!(1);
    response["is_final"] = json!(true);
    assert!(parse_stream_result(&response, true).is_err());
}

#[test]
fn research_checkpoints_are_explicit_and_inherited_only_by_their_workers() {
    let tmp = tempfile::tempdir().unwrap();
    let gguf = tmp.path().join("translator.gguf");
    std::fs::write(&gguf, b"fixture").unwrap();
    std::fs::write(tmp.path().join("model.bin"), b"fixture").unwrap();
    assert!(
        Models::new()
            .with_translation_evaluation_model(None, Translator::Tri)
            .is_err()
    );
    assert!(
        Models::new()
            .with_translation_evaluation_model(Some(tmp.path()), Translator::Tri)
            .is_err()
    );
    let probe = Models::new()
        .with_asr_evaluation_model(Some(tmp.path()))
        .unwrap()
        .with_translation_evaluation_model(Some(&gguf), Translator::Tri)
        .unwrap();
    let worker = probe.worker_models();
    assert_eq!(worker.eval_hy.as_ref().unwrap().path(), gguf.as_path());
    assert_eq!(worker.eval_qwen_path.as_deref(), Some(tmp.path()));
    assert_eq!(worker.translator, Translator::Tri);
    let app = Models::new();
    assert!(app.eval_hy.is_none() && app.eval_qwen_path.is_none());
    assert_eq!(app.translator, Translator::Hy);
}
