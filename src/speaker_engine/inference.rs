//! Private, bounded request/reply protocol. No paths, PCM, or vendor errors
//! appear in failure replies. A rejected clip leaves the extractor reusable.
use super::native::{Api, Detector, Extractor};
use super::timeline::Timeline;
use super::{DIMENSION, MAX_RESULT, MODEL_BYTES, MODEL_NAME, MODEL_SHA, SPEECH_VAD_SHA};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ffi::{CString, OsString};
use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};

const MAX_LINE: usize = 520_000;
const VAD_BYTES: u64 = 643_854;
const SEGMENT_SHA: &str = "d582f4b4c6b48205de7e0643c57df0df5615a3c176189be3fc461e9d18827b5d";
const TIMELINE_SHA: &str = "c4947caf150b8502fdd75bbe4089b971ab1ec42e90ee3ba547faca2cde44d9ee";

fn verified(path: &Path, size: u64, hash: &str) -> Result<CString, ()> {
    if !path.is_absolute() || !path.is_file() {
        return Err(());
    }
    let file = File::open(path).map_err(|_| ())?;
    if file.metadata().map_err(|_| ())?.len() != size {
        return Err(());
    }
    let mut sha = Sha256::new();
    let count = io::copy(&mut file.take(size + 1), &mut sha).map_err(|_| ())?;
    if count != size || format!("{:x}", sha.finalize()) != hash {
        return Err(());
    }
    CString::new(path.to_str().ok_or(())?).map_err(|_| ())
}

fn detector<'a>(api: &'a Api, path: &Path, live: bool) -> Result<Detector<'a>, ()> {
    if path.extension().is_none_or(|ext| ext != "onnx") {
        return Err(());
    }
    Detector::new(api, &verified(path, VAD_BYTES, SPEECH_VAD_SHA)?, live)
}

fn timeline<'a>(api: &'a Api, segment: &Path, embedding: &Path) -> Result<Timeline<'a>, ()> {
    let segment = verified(segment, 1_540_506, SEGMENT_SHA)?;
    let embedding = verified(embedding, 26_485_264, TIMELINE_SHA)?;
    Timeline::new(api, &segment, &embedding)
}

fn samples(request: &Value, min: usize, max: usize) -> Result<Vec<f32>, ()> {
    let encoded = request["pcm_s16le"].as_str().ok_or(())?;
    if encoded.len() > (max * 2).div_ceil(3) * 4 {
        return Err(());
    }
    let raw = STANDARD.decode(encoded).map_err(|_| ())?;
    if !raw.len().is_multiple_of(2) || !(min..=max).contains(&(raw.len() / 2)) {
        return Err(());
    }
    Ok(raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.)
        .collect())
}

fn microphone(vad: &mut Detector<'_>, request: &Value) -> Result<bool, ()> {
    let isolated = request["isolated"] == true;
    let mut pcm = if isolated {
        samples(request, 1600, 24_000)?
    } else {
        samples(request, 1, 1280)?
    };
    // Only boost the detector copy. Estimate peak RMS from complete 20 ms
    // frames to avoid over-amplifying the onset of a short reply.
    let gain = if isolated {
        let peak = pcm
            .as_chunks::<320>()
            .0
            .iter()
            .map(|frame| (frame.iter().map(|x| x * x).sum::<f32>() / 320.).sqrt())
            .fold(0f32, f32::max);
        (3000. / (32768. * peak).max(1.)).clamp(4., 16.)
    } else {
        4.
    };
    for x in &mut pcm {
        *x = (*x * gain).tanh();
    }
    if isolated {
        vad.isolated(&pcm)
    } else {
        vad.live(&pcm)
    }
}

struct Speaker<'a> {
    extractor: Option<Extractor<'a>>,
    speech: Option<Detector<'a>>,
    timeline: Option<Timeline<'a>>,
}

impl<'a> Speaker<'a> {
    fn load(api: &'a Api, mut args: impl Iterator<Item = OsString>) -> Result<(Self, Value), ()> {
        let (mut model, mut vad, mut segment, mut embedding) = (None, None, None, None);
        let mut timeline_only = false;
        while let Some(arg) = args.next() {
            let target = match arg.to_str() {
                Some("--model") => &mut model,
                Some("--speech-vad-model") => &mut vad,
                Some("--segment-model") => &mut segment,
                Some("--timeline-embedding") => &mut embedding,
                Some("--timeline-only") if !timeline_only => {
                    timeline_only = true;
                    continue;
                }
                _ => return Err(()),
            };
            if target
                .replace(PathBuf::from(args.next().ok_or(())?))
                .is_some()
            {
                return Err(());
            }
        }
        let model = model.ok_or(())?;
        let mut speaker = Self {
            extractor: None,
            speech: None,
            timeline: None,
        };
        let mut hello = json!({"ready":true});
        if timeline_only {
            if vad.is_some() {
                return Err(());
            }
            speaker.timeline = Some(timeline(api, &segment.ok_or(())?, &embedding.ok_or(())?)?);
            hello["timeline_ready"] = json!(true);
        } else {
            if model.file_name().is_none_or(|name| name != MODEL_NAME) {
                return Err(());
            }
            let model = verified(&model, MODEL_BYTES, MODEL_SHA)?;
            let extractor = Extractor::new(api, &model)?;
            if extractor.dim != DIMENSION {
                return Err(());
            }
            speaker.extractor = Some(extractor);
            hello["dimension"] = json!(DIMENSION);
            hello["model_sha256"] = json!(MODEL_SHA);
            if let Some(path) = vad {
                speaker.speech = detector(api, &path, false).ok();
                hello["speech_vad_ready"] = json!(speaker.speech.is_some());
                if speaker.speech.is_some() {
                    hello["speech_vad_sha256"] = json!(SPEECH_VAD_SHA);
                }
            }
            if let Some((seg, emb)) = segment.zip(embedding) {
                speaker.timeline = timeline(api, &seg, &emb).ok();
                hello["timeline_ready"] = json!(speaker.timeline.is_some());
            }
        }
        Ok((speaker, hello))
    }

    fn reply(&mut self, id: u64, request: &Value) -> Result<Value, ()> {
        let operation = match request.get("operation") {
            None => "embed",
            Some(value) => value.as_str().ok_or(())?,
        };
        let clip = || samples(request, 14_400, 192_000);
        if operation == "speech" {
            let detected = self
                .speech
                .as_mut()
                .ok_or(())
                .and_then(|vad| vad.isolated(&clip()?));
            return Ok(match detected {
                Ok(speech) => json!({"id":id,"speech":speech}),
                Err(()) => {
                    self.speech = None;
                    json!({"id":id,"speech_unavailable":true})
                }
            });
        }
        let rejected = || json!({"id":id,"rejected":true});
        match operation {
            "embed" => {
                let extractor = self.extractor.as_ref().ok_or(())?;
                let Ok(pcm) = clip() else {
                    return Ok(rejected());
                };
                if pcm.iter().map(|x| x * x).sum::<f32>() < pcm.len() as f32 * 0.0005f32.powi(2) {
                    return Ok(rejected());
                }
                let Some(vector) = extractor.vector(&pcm)? else {
                    return Ok(rejected());
                };
                if !vector.iter().all(|x| x.is_finite())
                    || vector.iter().map(|x| x * x).sum::<f32>() < 1e-12
                {
                    return Err(());
                }
                Ok(json!({"id":id,"embedding":vector}))
            }
            "timeline" => {
                let timeline = self.timeline.as_mut().ok_or(())?;
                let Ok(pcm) = clip() else {
                    return Ok(rejected());
                };
                let segments = timeline.process(request, &pcm)?;
                Ok(json!({"id":id,"segments":segments}))
            }
            _ => Err(()),
        }
    }
}

fn send(out: &mut impl Write, value: &Value) -> Result<(), ()> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| ())?;
    bytes.push(b'\n');
    if bytes.len() > MAX_RESULT {
        return Err(());
    }
    out.write_all(&bytes)
        .and_then(|_| out.flush())
        .map_err(|_| ())
}

fn requests(
    mut input: impl BufRead,
    mut output: impl Write,
    mut reply: impl FnMut(u64, &Value) -> Result<Value, ()>,
) -> Result<(), ()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = input
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| ())?;
        if n == 0 {
            return Ok(());
        }
        if n > MAX_LINE || line.last() != Some(&b'\n') {
            return Err(());
        }
        let request: Value = serde_json::from_slice(&line).map_err(|_| ())?;
        let id = request["id"].as_u64().ok_or(())?;
        send(&mut output, &reply(id, &request)?)?;
    }
}

pub(crate) fn worker() -> i32 {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    #[cfg(unix)]
    if command.as_deref() == Some(std::ffi::OsStr::new("--speaker-worker")) {
        // SAFETY: Only lower the priority of this speaker worker.
        unsafe {
            libc::nice(10);
        }
    }
    let input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let Ok(api) = Api::load() else {
        let _ = send(
            &mut output,
            &json!({"ready":false,"error":"화자 인식 런타임을 열지 못했습니다."}),
        );
        return 1;
    };
    let result = match command.as_deref().and_then(|s| s.to_str()) {
        Some("--microphone-gate") => {
            let Some(mut vad) = args
                .next()
                .and_then(|path| detector(&api, Path::new(&path), true).ok())
            else {
                let _ = send(&mut output, &json!({"ready":false}));
                return 1;
            };
            if args.next().is_some() || send(&mut output, &json!({"ready":true})).is_err() {
                return 1;
            }
            requests(input, output, |id, request| {
                let speech = microphone(&mut vad, request)?;
                Ok(json!({"id":id,"speech":speech}))
            })
        }
        Some("--speaker-worker") => {
            let Ok((mut speaker, hello)) = Speaker::load(&api, args) else {
                let _ = send(
                    &mut output,
                    &json!({"ready":false,"error":"화자 인식 모델을 열지 못했습니다. 화자 모델 설치를 확인하세요."}),
                );
                return 1;
            };
            if send(&mut output, &hello).is_err() {
                return 1;
            }
            requests(input, output, |id, request| {
                Ok(speaker.reply(id, request).unwrap_or_else(
                    |_| json!({"id":id,"error":"이 구간의 화자를 분석하지 못했습니다."}),
                ))
            })
        }
        _ => Err(()),
    };
    i32::from(result.is_err())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the packaged native voice detector"]
    fn live_detector_rejects_click_hum_and_silence_and_flushes_isolated_replies() {
        let api = Api::load().unwrap();
        let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("support/silero_vad.onnx");
        let mut vad = detector(&api, &model, true).unwrap();
        let mut samples = vec![0i16; 64_000];
        samples[8_000] = 4_000;
        for (i, sample) in samples[32_000..].iter_mut().enumerate() {
            *sample = (100.0 * (std::f64::consts::TAU * 60. * i as f64 / 16_000.).sin()) as i16;
        }
        let process = |vad: &mut Detector<'_>, pcm: &[u8], isolated: bool| {
            microphone(
                vad,
                &json!({"pcm_s16le":STANDARD.encode(pcm), "isolated":isolated}),
            )
            .unwrap()
        };
        let raw: Vec<u8> = samples.iter().flat_map(|x| x.to_le_bytes()).collect();
        for frame in raw.as_chunks::<2560>().0 {
            assert!(!process(&mut vad, frame, false));
        }
        let clip = include_bytes!("../../support/sample.pcm");
        let detected = clip
            .as_chunks::<2560>()
            .0
            .iter()
            .filter(|&frame| process(&mut vad, frame, false))
            .count();
        assert!(
            (60..=75).contains(&detected),
            "unexpected number of speech frames: {detected}"
        );
        for _ in 0..2 {
            assert!(process(&mut vad, &clip[..48_000], true));
            assert!(!process(&mut vad, &[0; 3200], true));
        }
    }

    #[test]
    fn rejects_missing_relative_and_wrong_hash_models() {
        let temp = tempfile::tempdir().unwrap();
        let model = temp.path().join("bad.onnx");
        assert!(verified(Path::new("relative.onnx"), VAD_BYTES, SPEECH_VAD_SHA).is_err());
        assert!(verified(&model, VAD_BYTES, SPEECH_VAD_SHA).is_err());
        std::fs::write(&model, vec![0; VAD_BYTES as usize]).unwrap();
        assert!(verified(&model, VAD_BYTES, SPEECH_VAD_SHA).is_err());
        let bundled = Path::new(env!("CARGO_MANIFEST_DIR")).join("support/silero_vad.onnx");
        assert!(verified(&bundled, VAD_BYTES, SPEECH_VAD_SHA).is_ok());
    }

    #[test]
    fn pcm_validation_is_strict_and_preserves_exact_sample_count() {
        for bad in [
            json!(1),
            json!("!"),
            json!(STANDARD.encode(vec![0; 28801])),
            json!(STANDARD.encode(vec![0; 28798])),
            json!("a".repeat(512_001)),
        ] {
            assert!(samples(&json!({"pcm_s16le":bad}), 14_400, 192_000).is_err());
        }
        let input = json!({"pcm_s16le":STANDARD.encode([0,128].repeat(14_400))});
        assert_eq!(samples(&input, 14_400, 192_000).unwrap(), vec![-1.; 14_400]);
        assert!(samples(&input, 1, 1280).is_err());
    }

    #[test]
    fn wire_rejects_invalid_ids_and_incomplete_or_oversize_frames() {
        let mut out = Vec::new();
        for invalid in [
            b"{\"id\":true}\n".to_vec(),
            b"{\"id\":-1}\n".to_vec(),
            b"{\"id\":0}".to_vec(),
            vec![32; MAX_LINE + 1],
        ] {
            assert!(requests(&invalid[..], &mut out, |_, _| panic!()).is_err());
        }
        assert!(out.is_empty());
        requests(
            &b"{\"id\":18446744073709551615}\n"[..],
            &mut out,
            |id, _| Ok(json!({"id":id})),
        )
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&out).unwrap()["id"],
            u64::MAX
        );
    }
}
