use super::*;
use std::io::{self, BufRead};

// Exercise the real pipes, backpressure, process cleanup and timeouts. The
// child runs this one test in the current binary with a fixed response policy.
#[test]
#[ignore = "subprocess fixture"]
fn protocol_child() {
    let Ok(mode) = std::env::var("CUETHREAD_TEST_SPEAKER_REPLY") else {
        return;
    };
    let mut out = io::stdout().lock();
    writeln!(out, "\n--speaker-fixture--").unwrap();
    out.flush().unwrap();
    if mode == "stall-load" {
        thread::sleep(Duration::from_secs(60));
        return;
    }
    let mut hello = json!({"ready":true,"dimension":DIMENSION,"model_sha256":MODEL_SHA});
    if mode == "timeline" {
        hello = json!({"ready":true,"timeline_ready":true});
    } else if mode.starts_with("speech") {
        hello["speech_vad_ready"] = json!(true);
        hello["speech_vad_sha256"] = json!(SPEECH_VAD_SHA);
    }
    writeln!(out, "{hello}").unwrap();
    out.flush().unwrap();
    for line in io::stdin().lock().lines() {
        let r: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = r["id"].as_u64().unwrap();
        let response = match mode.as_str() {
            "speech-stall" => {
                thread::sleep(Duration::from_secs(5));
                continue;
            }
            "speech" if r["operation"] == "speech" && id == 1 => json!({"id":id,"speech":false}),
            "speech" if r["operation"] == "speech" => json!({"id":id,"speech_unavailable":true}),
            "timeline" => {
                assert_eq!(r["operation"], "timeline");
                json!({"id":id, "segments":[[0,1000,1]]})
            }
            "reject" if id == 1 => json!({"id":id, "rejected":true}),
            "wrong-id" => json!({"id":999,"embedding":vec![0.5;DIMENSION]}),
            "short" => json!({"id":id,"embedding":vec![0.5;DIMENSION-1]}),
            "empty" => json!({"id":id,"embedding":vec![0.;DIMENSION]}),
            "too-long" => json!({"id":id,"embedding":vec![0.;MAX_RESULT]}),
            _ => {
                assert!(r.get("operation").is_none());
                json!({"id":id,"embedding":vec![0.5;DIMENSION]})
            }
        };
        writeln!(out, "{response}").unwrap();
        out.flush().unwrap();
    }
}

fn fake(mode: &str) -> Child {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "speaker_engine::tests::protocol_child",
            "--ignored",
            "--nocapture",
        ])
        .env("CUETHREAD_TEST_SPEAKER_REPLY", mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Discard only libtest's preamble, leaving the hello in the pipe.
    let stdout = child.stdout.as_mut().unwrap();
    let mut preamble = BufReader::with_capacity(1, stdout).take(4096);
    assert!(
        preamble
            .by_ref()
            .lines()
            .any(|line| line.unwrap() == "--speaker-fixture--")
    );
    child
}

#[test]
fn default_path_keeps_legacy_requests_and_sends_no_speech_rpc() {
    let mut engine =
        SpeakerEngine::connect(fake("default"), Duration::from_secs(2), false).unwrap();
    let pcm = vec![10; 16_000];
    assert_eq!(engine.speech_present(&pcm), None);
    assert_eq!(engine.request_id, 0);
    assert_eq!(engine.embed(&pcm).unwrap().len(), DIMENSION);
    assert!(engine.healthy);
    assert_eq!(engine.request_id, 1);
}

#[test]
fn optional_speech_error_and_unsupported_length_keep_base_healthy() {
    let mut engine = SpeakerEngine::connect(fake("speech"), Duration::from_secs(2), false).unwrap();
    assert_eq!(engine.speech_present(&vec![0; 192_001]), None);
    assert_eq!(engine.request_id, 0);
    assert!(engine.speech_available);
    let pcm = vec![10; 16_000];
    assert_eq!(engine.speech_present(&pcm), Some(false));
    assert_eq!(engine.embed(&pcm).unwrap().len(), DIMENSION);
    assert_eq!(engine.speech_present(&pcm), None);
    assert!(!engine.speech_available);
    assert!(engine.healthy);
    assert_eq!(engine.embed(&pcm).unwrap().len(), DIMENSION);
    assert!(engine.healthy);
}

#[test]
fn optional_speech_timeout_is_bounded_and_does_not_permanently_fail_lane() {
    let mut engine =
        SpeakerEngine::connect(fake("speech-stall"), Duration::from_secs(2), false).unwrap();
    let pcm = vec![10; 16_000];
    let started = Instant::now();
    assert_eq!(engine.speech_present(&pcm), None);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!engine.speech_available);
    assert!(engine.restart_base);
    assert!(engine.embed(&pcm).unwrap().is_empty());
    assert!(engine.restart_base);
}

#[test]
fn ipc_validates_shape_order_and_reuses_after_clip_error() {
    let mut engine = SpeakerEngine::connect(fake("reject"), Duration::from_secs(2), false).unwrap();
    let pcm = vec![10; 16_000];
    assert!(engine.embed(&pcm).unwrap().is_empty());
    assert!(engine.healthy);
    assert_eq!(engine.embed(&pcm).unwrap().len(), DIMENSION);
    assert!(engine.embed(&[0; 100]).unwrap().is_empty());
    assert!(engine.healthy);
    for mode in ["wrong-id", "short", "empty", "too-long"] {
        let mut invalid =
            SpeakerEngine::connect(fake(mode), Duration::from_secs(2), false).unwrap();
        assert!(invalid.embed(&pcm).is_err());
        assert!(!invalid.healthy);
    }
}

#[test]
fn stalled_load_is_bounded_and_process_is_reaped() {
    let child = fake("stall-load");
    let started = Instant::now();
    assert!(SpeakerEngine::connect(child, Duration::from_millis(80), false).is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn timeline_worker_needs_no_direct_embedding_model() {
    let mut engine =
        SpeakerEngine::connect(fake("timeline"), Duration::from_secs(2), true).unwrap();
    let work = TimelineWork {
        session: 1,
        source: crate::live::InputSource::System,
        epoch: 1,
        read_from_ms: 0,
        start_ms: 0,
        end_ms: 2_000,
        lane_offset_ms: 0,
        pcm: vec![100; 32_000],
    };
    assert_eq!(engine.timeline(&work).unwrap(), vec![(0, 1000, 1)]);
    assert!(SpeakerEngine::connect(fake("timeline"), Duration::from_secs(2), false).is_err());
    assert!(SpeakerEngine::connect(fake("default"), Duration::from_secs(2), true).is_err());
}

fn fixture() -> Vec<i16> {
    include_bytes!("../../support/sample.pcm")
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

#[test]
#[ignore = "requires the installed speaker model and packaged native worker"]
fn installed_runtime_round_trip_survives_rejected_clips() {
    let mut engine = SpeakerEngine::open().unwrap();
    let sample = fixture();
    let vector = engine.embed(&sample).unwrap();
    assert_eq!(vector.len(), DIMENSION);
    assert!(vector.iter().all(|v| v.is_finite()));
    assert!((vector.iter().map(|v| v * v).sum::<f32>().sqrt() - 4.787132).abs() < 0.005);
    assert!(engine.embed(&vec![0; 16_000]).unwrap().is_empty());
    assert!(engine.embed(&[0; 100]).unwrap().is_empty());
    let repeated = engine.embed(&sample).unwrap();
    assert!(
        vector
            .iter()
            .zip(repeated)
            .all(|(a, b)| (a - b).abs() < 1e-4)
    );
    assert!(engine.healthy);

    let model = engine.model.clone().unwrap();
    let vad = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("support/silero_vad.onnx");
    let mut combined = SpeakerEngine::launch(model.clone(), Some(vad), None).unwrap();
    for _ in 0..2 {
        assert_eq!(combined.speech_present(&sample), Some(true));
        assert_eq!(combined.speech_present(&vec![0; 16_000]), Some(false));
    }
    let mut fallback = SpeakerEngine::launch(model, Some("relative.onnx".into()), None).unwrap();
    assert!(!fallback.speech_available);
    assert_eq!(fallback.embed(&sample).unwrap().len(), DIMENSION);
}
