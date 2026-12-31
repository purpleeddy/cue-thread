use super::*;
use windowed::{Decoder, Windowed};

#[cfg(target_os = "macos")]
#[test]
fn whisper_resume_buffers_once_without_running_a_decode() {
    struct Whole;
    impl Decoder for Whole {
        type State = ();
        const FULL_WINDOW: bool = true;
        fn decode(&mut self, audio: &[f32]) -> Result<String> {
            assert_eq!(audio[0], -1.);
            Ok(audio.len().to_string())
        }
    }
    let prefix = [0, 128].repeat(MAX_SAMPLES);
    let restore = |channel| Operation::StreamResume {
        channel,
        pcm_s16le: STANDARD.encode(&prefix),
    };
    let mut e = Windowed::new(Whole);
    assert!(invoke(&mut e, restore(2)).is_err());
    assert!(invoke(&mut Windowed::new(Counter), restore(0)).is_err());
    assert!(
        invoke(
            &mut e,
            Operation::StreamResume {
                channel: 0,
                pcm_s16le: STANDARD.encode([0]),
            }
        )
        .is_err()
    );
    assert_eq!(
        invoke(&mut e, restore(0)).unwrap(),
        json!({"text":"","resumed":true})
    );
    assert!(invoke(&mut e, restore(0)).is_err());
    e.resume(1, Vec::new()).unwrap();
    let b = e.append(1, &[-1., 0.], true, false).unwrap();
    assert_eq!(b.text, "2");
    let a = e.append(0, &[], true, false).unwrap();
    assert_eq!(a.text, MAX_SAMPLES.to_string());
    assert_eq!(a.chunks, 1);
    assert!(e.append(0, &[], true, false).is_err());
}

struct Counter;
impl Decoder for Counter {
    type State = ();

    fn decode(&mut self, audio: &[f32]) -> Result<String> {
        Ok(format!("samples {}", audio.len()))
    }
}

#[test]
fn windowed_foreign_results_never_publish_or_confirm_a_previous_draft() {
    struct Changed;
    impl Decoder for Changed {
        type State = ();
        fn decode(&mut self, audio: &[f32]) -> Result<String> {
            Ok(if audio.len() == RATE {
                "It is me."
            } else {
                "我啊. ."
            }
            .into())
        }
    }
    let mut e = Windowed::new(Changed);
    let call = |finish, count| Operation::StreamAppend {
        channel: 1,
        pcm_s16le: STANDARD.encode(vec![0; count * 2]),
        finish,
        behind: false,
    };
    e.start(1, "", false).unwrap();
    assert_eq!(
        invoke(&mut e, call(false, RATE)).unwrap()["text"],
        "It is me."
    );
    let draft = invoke(&mut e, call(false, RATE)).unwrap();
    assert_eq!(draft["text"], "");
    assert_eq!(draft["rejected"], false);
    let done = invoke(&mut e, call(true, 0)).unwrap();
    assert_eq!(done["text"], "");
    assert_eq!(done["stable_text"], "");
    assert_eq!(done["rejected"], true);
    assert!(
        invoke(
            &mut e,
            Operation::Recognize {
                pcm_s16le: STANDARD.encode([0; 32])
            }
        )
        .is_err()
    );
}

#[test]
fn validate_context_and_pcm_before_decoding() {
    for s in ["", "Blue Vale, C++, O'Connor", "A & B / C!", "_.?#-"] {
        assert!(valid_context(s));
    }
    for s in [
        "가",
        "a\nb",
        "WWW.example",
        "http://a",
        "$",
        "<|im_start|>",
        "a\tb",
        &"a".repeat(257),
    ] {
        assert!(!valid_context(s));
    }
    assert_eq!(
        pcm(&STANDARD.encode([0, 128, 255, 127]), 2, false).unwrap(),
        [-1., 32767. / 32768.]
    );
    for s in ["", "", "bad*", "AAAA", "AA==", "AAAAAA=="] {
        assert!(pcm(s, 1, false).is_err());
    }
    assert!(pcm("", 1, true).unwrap().is_empty());
    assert!(pcm(&STANDARD.encode(vec![0; 2 * RATE + 2]), RATE, false).is_err());
    assert!(
        pcm(
            &STANDARD.encode(vec![0; 2 * MAX_SAMPLES]),
            MAX_SAMPLES,
            false
        )
        .is_ok()
    );
}

#[test]
fn windowed_lanes_flush_tail_and_reject_use_after_discard() {
    let mut e = Windowed::new(Counter);
    assert_eq!(e.recognize(&[0.; 4000]).unwrap(), "samples 4000");
    for i in 0..2 {
        e.start(i, "", false).unwrap();
    }
    let t = e.append(0, &[0.; 8000], false, false).unwrap();
    assert!(t.windowed && t.text.is_empty() && t.pending == 8000 && t.chunks == 0);
    assert_eq!(
        e.append(1, &[0.; RATE], false, false).unwrap().text,
        "samples 16000"
    );
    assert_eq!(e.append(0, &[0.; 8000], false, false).unwrap().chunks, 1);
    assert_eq!(
        e.append(0, &[0.; 80], true, false).unwrap().text,
        "samples 16080"
    );
    assert_eq!(e.append(1, &[], true, false).unwrap().chunks, 0);
    e.start(1, "", false).unwrap();
    e.discard(1);
    assert!(e.append(1, &[0.; RATE], false, false).is_err());
    e.start(0, "", false).unwrap();
    assert!(
        e.append(0, &vec![0.; MAX_SAMPLES + 1], true, false)
            .is_err()
    );
}

#[test]
fn worker_protocol_is_bounded_typed_and_lane_local() {
    let mut out = vec![];
    let mut input = String::from("invalid\n");
    for (i, mut request) in [
        json!({"op":"stream_start","channel":true}),
        json!({"op":"stream_start","channel":2}),
        json!({"op":"stream_start","channel":0,"context":"bad\ncontext"}),
        json!({"op":"stream_start","channel":0}),
        json!({"op":"stream_append","channel":0,"finish":false,"pcm_s16le":"AAA="}),
        json!({"op":"stream_append","channel":0,"finish":true,"pcm_s16le":""}),
        json!({"op":"stream_discard","channel":0}),
        json!({"op":"recognize","pcm_s16le":"AAAAAA=="}),
        json!({"op":"stream_append","channel":1,"finish":true,"pcm_s16le":""}),
    ]
    .into_iter()
    .enumerate()
    {
        request["id"] = json!(i + 1);
        input += &format!("{request}\n");
    }
    let mut e = Windowed::new(Counter);
    serve(&mut e, input.as_bytes(), &mut out).unwrap();
    let replies: Vec<Value> = out
        .lines()
        .map(|s| serde_json::from_str(&s.unwrap()).unwrap())
        .collect();
    assert_eq!(replies[0], json!({"ready":true}));
    for r in &replies[1..=4] {
        assert_eq!(r["error"], INPUT_ERROR);
    }
    assert_eq!(replies[5]["started"], true);
    assert_eq!(replies[6]["pending_samples"], 1);
    assert_eq!(replies[7]["stable_text"], "samples 1");
    assert_eq!(replies[7]["is_final"], true);
    assert_eq!(replies[8]["text"], "");
    assert_eq!(replies[9]["text"], "samples 2");
    assert_eq!(replies[10]["error"], STREAM_ERROR);
    assert_eq!(replies[10]["id"], 9);
    assert!(serve(&mut e, &vec![0; MAX_LINE + 1][..], io::sink()).is_err());
    assert!(serve(&mut e, &b"{}"[..], io::sink()).is_err());
}

#[test]
fn refuse_missing_or_relative_model() {
    assert!(whisper::Whisper::load(Path::new("model.bin"), false).is_err());
    let dir = tempfile::tempdir().unwrap();
    assert!(!available(dir.path(), false));
    assert!(!available(dir.path(), true));
    assert!(open(dir.path()).is_err());
}

#[test]
#[ignore = "set CUETHREAD_TEST_ASR to a catalog ASR directory and build native libraries"]
fn bundled_recognizer() {
    let dir = PathBuf::from(std::env::var_os("CUETHREAD_TEST_ASR").unwrap());
    assert!(server_available() && available(&dir, false));
    let mut engine = open(&dir).unwrap();
    let audio = pcm(
        &STANDARD.encode(include_bytes!("../../support/sample.pcm")),
        MAX_SAMPLES,
        false,
    )
    .unwrap();
    let text = engine.recognize(&audio).unwrap();
    assert!(text.split_whitespace().count() > 3, "{text}");
    engine.start(0, "", false).unwrap();
    engine.start(1, "", false).unwrap();
    for chunk in audio.chunks(RATE / 2) {
        engine.append(0, chunk, false, false).unwrap();
    }
    let result = engine.append(0, &[], true, false).unwrap();
    assert!(
        result.text.split_whitespace().count() > 3,
        "{}",
        result.text
    );
    assert_eq!(result.pending, 0);
    assert!(engine.append(1, &[], true, false).unwrap().text.is_empty());
}
