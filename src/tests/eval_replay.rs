use super::*;

#[test]
fn stopped_replay_waits_for_the_last_dirty_ui_tick() {
    // The translation stops the pipeline 1 ms after its source frame.
    let result_at = |elapsed| {
        let dirty = !crate::frame_wait(true, elapsed, false).is_zero();
        stopped_replay_result(true, false, dirty)
    };
    assert_eq!(result_at(Duration::from_millis(1)), None);
    assert_eq!(result_at(TICK - Duration::from_millis(1)), None);
    assert_eq!(result_at(TICK), Some(true));

    // An incomplete drain or expired stop cannot become a successful run.
    assert_eq!(stopped_replay_result(false, false, true), Some(false));
    assert_eq!(stopped_replay_result(true, true, true), Some(false));
}

#[test]
fn reference_input_binds_exact_utf8_without_recording_prompt_text() {
    let source = "공유 15";
    let input = reference_input(source, &TranslationDiagnostics::default());
    assert_eq!(
        input["source_sha256"],
        "dd3f607babc39e9d0aa0fb69d6e5acce358bb4b17abcc3a48143aef9c2970961"
    );
    assert_eq!(input["source_fingerprint"], fingerprint(source));
    assert!(!input.to_string().contains(source));
}

#[test]
fn translation_trace_distinguishes_initial_and_corrective_context() {
    let context = [ContextTurn {
        english: "Return the parcel to the front desk.".into(),
        korean: "소포를 안내 데스크에 맡겨 주세요.".into(),
    }];
    let source = "Lunch starts after the inspection.";
    let trace = TranslationDiagnostics {
        initial_context: context.to_vec(),
        echo_detected: true,
        no_context_retry_attempted: true,
        no_context_correction_used: true,
        ..Default::default()
    };
    let input = translation_input(source, &trace);
    assert_eq!(input["initial_context_turns"], 1);
    assert_eq!(input["selected_context_turns"], 0);
    assert_ne!(
        input["initial_context_fingerprint"],
        input["selected_context_fingerprint"]
    );
    let unresolved = translation_input(
        source,
        &TranslationDiagnostics {
            unresolved_echo: true,
            ..trace
        },
    );
    assert!(unresolved["selected_context_turns"].is_null());
    assert!(unresolved["selected_context_fingerprint"].is_null());
}

#[test]
fn journal_keeps_latest_state_when_a_caption_leaves_the_visible_list() {
    let directory = std::env::temp_dir().join(format!(
        "cuethread-journal-test-{}-{}",
        std::process::id(),
        unix_ms(),
    ));
    std::fs::create_dir(&directory).unwrap();
    let options = Options::parse(vec![
        "sample.wav".into(),
        "--out".into(),
        directory.to_str().unwrap().into(),
        "--start-ms".into(),
        "250".into(),
    ])
    .unwrap();
    let now = Instant::now();
    let mut journal = Journal::open(&options, now).unwrap();
    let mut captions = Captions::default();
    let id = 9_007_199_254_740_993;
    captions.ingest(
        id,
        0,
        900,
        true,
        "The proposal is ready.",
        vec![],
        false,
        now,
    );

    journal.captions(&captions, 900, false).unwrap();
    journal.captions(&captions, 900, false).unwrap();
    let work = captions.next_translation(now).unwrap();
    assert!(captions.translated(&work, Ok("제안이 준비됐습니다.".into())));
    journal.captions(&captions, 1000, false).unwrap();
    journal.captions(&Captions::default(), 1100, true).unwrap();
    journal.flush().unwrap();
    let saved = directory.join("captions.jsonl");
    journal.final_captions(&saved).unwrap();

    let events: Vec<Value> = std::fs::read_to_string(directory.join("events.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["id"], id.to_string());
    assert_eq!(events[1]["korean"], "제안이 준비됐습니다.");
    assert_eq!(events[2]["event"], "caption_removed");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(saved).unwrap()).unwrap();
    assert_eq!(saved["source_ids"], json!([id.to_string()]));
    assert_eq!(saved["source_start_ms"], 250);
    assert_eq!(saved["source_end_ms"], 1150);
    assert_eq!(saved["status"], "final");
    assert_eq!(saved["timing"], events[1]["timing"]);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn clock_is_derived_from_total_samples_without_per_frame_drift() {
    assert_eq!(sample_duration(1_280), Duration::from_millis(80));
    assert_eq!(
        sample_duration(16_000 * 65 * 60),
        Duration::from_secs(65 * 60)
    );
    assert_eq!(sample_duration(1), Duration::from_nanos(62_500));
}
#[test]
fn ring_preserves_ranges_and_reports_real_overwrite() {
    let mut ring = Ring::default();
    ring.append(&vec![7; RING_SAMPLES], Duration::ZERO);
    assert_eq!(ring.read(0, 80, false), vec![7; 1_280]);
    assert_eq!(ring.consumed, 0);
    assert_eq!(ring.read(0, 80, true), vec![7; 1_280]);
    ring.append(&vec![9; 1_280], Duration::ZERO);
    assert_eq!(ring.overwritten_unconsumed_samples, 0);
    ring.append(&vec![9; 1_280], Duration::ZERO);
    assert_eq!(ring.overwritten_unconsumed_samples, 1_280);
    assert!(ring.read(0, 80, true).is_empty());
    assert_eq!(ring.unavailable_reads, 1);
    assert_eq!(ring.read(60_000, 60_080, true), vec![9; 1_280]);
}
#[test]
fn clip_options_are_explicit_and_pacing_cannot_be_accelerated() {
    let options = Options::parse(
        [
            "input.mp4",
            "--out",
            "result",
            "--start-ms",
            "250",
            "--duration-ms",
            "1200",
            "--qwen-model",
            "/model/checkpoint",
            "--hy-model",
            "/model/translation.gguf",
        ]
        .map(String::from)
        .into(),
    )
    .unwrap();
    assert_eq!(options.start_ms, 250);
    assert_eq!(options.duration_ms, Some(1_200));
    assert_eq!(options.qwen_model, Some(PathBuf::from("/model/checkpoint")));
    assert_eq!(
        options.hy_model,
        Some(PathBuf::from("/model/translation.gguf"))
    );
    assert!(
        Options::parse(
            ["input.mp4", "--out", "result", "--speed", "2"]
                .map(String::from)
                .into()
        )
        .is_err()
    );
}

#[test]
fn audio_read_latency_counts_each_consumed_block_once() {
    let mut ring = Ring::default();
    ring.append(&[1; FRAME_SAMPLES], Duration::ZERO);
    ring.append(&[2; FRAME_SAMPLES], Duration::ZERO);
    ring.append(&[3; 16], Duration::ZERO);
    ring.read(0, 160, false);
    ring.read(0, 162, true);
    ring.read(0, 40, true);
    assert!(ring.asr_read_ms.is_empty());
    ring.read(40, 160, true);
    ring.read(80, 160, true);
    assert_eq!(ring.asr_read_ms.len(), 2);
    ring.read(160, 161, true);
    assert_eq!(ring.asr_read_ms.len(), 3);
    assert!(ring.pending_blocks.is_empty());
}
