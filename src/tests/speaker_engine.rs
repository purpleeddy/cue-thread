use super::*;

fn fake(body: &str) -> Child {
    fake_with_speech(body, false)
}

fn fake_with_speech(body: &str, speech: bool) -> Child {
    let mut hello = json!({"ready":true,"dimension":DIMENSION,"model_sha256":MODEL_SHA});
    if speech {
        hello["speech_vad_ready"] = json!(true);
        hello["speech_vad_sha256"] = json!(SPEECH_VAD_SHA);
    }
    fake_worker(hello, body)
}

fn fake_worker(hello: Value, body: &str) -> Child {
    let script = format!(
        "import sys,json\nprint({:?},flush=True)\n{}",
        hello.to_string(),
        body
    );
    Command::new(crate::runtime_process::runtime_python())
        .args(["-I", "-u", "-c", &script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn default_path_keeps_legacy_requests_and_sends_no_speech_rpc() {
    let body = "for line in sys.stdin:\n r=json.loads(line)\n assert 'operation' not in r\n print(json.dumps({'id':r['id'],'embedding':[0.5]*256}),flush=True)";
    let mut engine = SpeakerEngine::connect(fake(body), Duration::from_secs(2), false).unwrap();
    let pcm = vec![10; 16_000];
    assert_eq!(engine.speech_present(&pcm), None);
    assert_eq!(engine.request_id, 0);
    assert_eq!(engine.embed(&pcm).unwrap().len(), DIMENSION);
    assert!(engine.healthy);
    assert_eq!(engine.request_id, 1);
}

#[test]
fn optional_speech_error_and_unsupported_length_keep_base_healthy() {
    let body = "for line in sys.stdin:\n r=json.loads(line)\n if r.get('operation')=='speech':\n  value={'id':r['id'],'speech':False} if r['id']==1 else {'id':r['id'],'speech_unavailable':True}\n else: value={'id':r['id'],'embedding':[0.5]*256}\n print(json.dumps(value),flush=True)";
    let mut engine =
        SpeakerEngine::connect(fake_with_speech(body, true), Duration::from_secs(2), false)
            .unwrap();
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
    let body = "import time\nfor line in sys.stdin: time.sleep(5)";
    let mut engine =
        SpeakerEngine::connect(fake_with_speech(body, true), Duration::from_secs(2), false)
            .unwrap();
    let pcm = vec![10; 16_000];
    let started = Instant::now();
    assert_eq!(engine.speech_present(&pcm), None);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!engine.speech_available);
    assert!(engine.restart_base);
    // An unavailable optional recovery produces no label for this clip,
    // rather than Event::SpeakerUnavailable or a permanent lane shutdown.
    assert!(engine.embed(&pcm).unwrap().is_empty());
    assert!(engine.restart_base);
}

#[test]
fn python_worker_default_fallback_reset_flush_and_pin_are_isolated() {
    let encoded = STANDARD.encode(WORKER.as_bytes());
    let body = r#"
import base64,io,json,sys,tempfile
from pathlib import Path
ns={'__name__':'speaker_worker_test'}
exec(base64.b64decode(ENCODED),ns)
ns['protect_process']=lambda:None
ns['load']=lambda model:(object(),object())
ns['embed']=lambda extractor,np,encoded:[0.5]*256
def main_output(optional):
 old_in,old_out,old_argv=sys.stdin,sys.stdout,sys.argv
 stream=io.StringIO()
 sys.stdin=io.TextIOWrapper(io.BytesIO(b'{"id":1,"pcm_s16le":"fake"}\n'))
 sys.stdout=stream
 sys.argv=['worker','--model','fixture.onnx']+(['--speech-vad-model','relative.onnx'] if optional else [])
 try:
  assert ns['main']()==0
  return [json.loads(line) for line in stream.getvalue().splitlines()]
 finally:sys.stdin,sys.stdout,sys.argv=old_in,old_out,old_argv
def unavailable(model):raise ValueError('optional unavailable')
ns['load_speech_vad']=unavailable
default=main_output(False)
assert set(default[0])=={'ready','dimension','model_sha256'}
assert len(default[1]['embedding'])==256
optional=main_output(True)
assert optional[0]['ready'] and optional[0]['speech_vad_ready'] is False
assert optional[1]==default[1]
class Segment:
 samples=[1]
class Vad:
 def __init__(self):self.resets=0;self.flushed=0;self.lengths=[];self.reset()
 def reset(self):self.resets+=1;self.active=False;self.queued=False;self.count=0
 def accept_waveform(self,samples):self.count+=len(samples);self.active=self.active or any(samples)
 def flush(self):self.flushed+=1;self.lengths.append(self.count);self.queued=self.active
 def empty(self):return not self.queued
 def pop(self):self.queued=False
 @property
 def front(self):return Segment()
ns['decode_pcm']=lambda np,encoded:encoded
vad=Vad()
assert ns['speech_present'](vad,None,[0]*15999+[1]) is True
assert ns['speech_present'](vad,None,[0]*16000) is False
assert vad.lengths==[16000,16000] and vad.flushed==2 and vad.resets==5
# Load original source again; a relative/missing/wrong-hash model is rejected
# before importing a native optional runtime.
original={'__name__':'speaker_worker_pin_test'}
exec(base64.b64decode(ENCODED),original)
with tempfile.TemporaryDirectory() as folder:
 bad=Path(folder)/'model.onnx'
 bad.write_bytes(b'0'*original['SPEECH_VAD_SIZE'])
 for path in [Path('relative.onnx'),Path(folder)/'missing.onnx',bad]:
  try:original['load_speech_vad'](path)
  except ValueError:pass
  else:raise AssertionError('unverified optional model loaded')
"#;
    let script = format!("ENCODED={encoded:?}\n{body}");
    let output = Command::new(crate::runtime_process::runtime_python())
        .args(["-I", "-B", "-c", &script])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
}

#[test]
fn ipc_validates_shape_order_and_reuses_after_clip_error() {
    let body = "for line in sys.stdin:\n r=json.loads(line)\n print(json.dumps({'id':r['id'],'rejected':True} if r['id']==1 else {'id':r['id'],'embedding':[0.5]*256}),flush=True)";
    let mut engine = SpeakerEngine::connect(fake(body), Duration::from_secs(2), false).unwrap();
    let pcm = vec![10; 16_000];
    assert!(engine.embed(&pcm).unwrap().is_empty());
    assert!(engine.healthy);
    assert_eq!(engine.embed(&pcm).unwrap().len(), DIMENSION);
    assert!(engine.embed(&[0; 100]).unwrap().is_empty());
    assert!(engine.healthy);
    for body in [
        "for line in sys.stdin: print(json.dumps({'id':999,'embedding':[0.5]*256}),flush=True)",
        "for line in sys.stdin: print(json.dumps({'id':json.loads(line)['id'],'embedding':[0.5]*255}),flush=True)",
        "for line in sys.stdin: print(json.dumps({'id':json.loads(line)['id'],'embedding':[0.0]*256}),flush=True)",
    ] {
        let mut invalid =
            SpeakerEngine::connect(fake(body), Duration::from_secs(2), false).unwrap();
        assert!(invalid.embed(&pcm).is_err());
        assert!(!invalid.healthy);
    }
}

#[test]
fn stalled_load_is_bounded_and_process_is_reaped() {
    let child = Command::new(crate::runtime_process::runtime_python())
        .args(["-I", "-c", "import time;time.sleep(60)"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    assert!(SpeakerEngine::connect(child, Duration::from_millis(80), false).is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn timeline_worker_needs_no_direct_embedding_model() {
    let hello = json!({"ready":true,"timeline_ready":true});
    let body = "for line in sys.stdin:\n r=json.loads(line)\n assert r['operation']=='timeline'\n print(json.dumps({'id':r['id'],'segments':[[0,1000,1]]}),flush=True)";
    let mut engine = SpeakerEngine::connect(
        fake_worker(hello.clone(), body),
        Duration::from_secs(2),
        true,
    )
    .unwrap();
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
    assert!(SpeakerEngine::connect(fake_worker(hello, ""), Duration::from_secs(2), false).is_err());
    assert!(SpeakerEngine::connect(fake(""), Duration::from_secs(2), true).is_err());
}

#[test]
#[ignore = "requires the separate installed speaker runtime"]
fn installed_runtime_round_trip_survives_rejected_clips() {
    let mut engine = SpeakerEngine::open().unwrap();
    assert!(engine.embed(&vec![0; 16_000]).unwrap().is_empty());
    assert!(engine.embed(&[0; 100]).unwrap().is_empty());
    // This is a transport/model smoke signal, not a voice-discrimination
    // test. speaker_check.py measures genuine/impostor public speech pairs.
    let signal: Vec<i16> = (0..32_000)
        .map(|i| {
            let t = i as f32 / 16_000.0;
            ((t * 220.0 * std::f32::consts::TAU).sin() * 4000.0) as i16
        })
        .collect();
    let vector = engine.embed(&signal).unwrap();
    assert_eq!(vector.len(), DIMENSION);
    assert!(vector.iter().all(|v| v.is_finite()));
    assert!(engine.healthy);
}
