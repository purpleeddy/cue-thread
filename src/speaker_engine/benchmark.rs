//! Opt-in public WeSpeaker regression. The test client fetches only the pinned
//! public recordings into memory. The worker remains offline.
use super::*;
use sha2::{Digest, Sha256};

const SOURCE: &str =
    "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/";
const FIXTURES: [(&str, &str); 14] = [
    (
        "fangjun-sr-1.wav",
        "33c24061180224d2350143ee19e3af031446995c676bd25996325d34bb20a4d5",
    ),
    (
        "fangjun-sr-2.wav",
        "c9209ff0cc83cb3c30b3efb376cec6df93f33ceb0f3c1a8eb28fced7a8d08409",
    ),
    (
        "fangjun-sr-3.wav",
        "5a5f2fc98cb95cde4e457c31349dcbd5cf7ec2567528aac11487aa3884795bd8",
    ),
    (
        "leijun-sr-1.wav",
        "160a3d9bf5dd5038da8191b4430e1f3f751461613ae9489401b6b35a61b488ad",
    ),
    (
        "leijun-sr-2.wav",
        "37a759c036f2520d143708dfe46d45901b38a0a6e621b52d6f1aef2c000d7fe0",
    ),
    (
        "liudehua-sr-1.wav",
        "f39ebb7357d537009a9b7e59a6c9c0199f2204fcffb3c2d9d829a6961813eca1",
    ),
    (
        "liudehua-sr-2.wav",
        "0f0afddb99d381a23c899f464864f692dc21190cebbd4edf4ff695e10a107c9c",
    ),
    (
        "fangjun-test-sr-1.wav",
        "9175e523081bf6a630ce72a55b05f92148eaafaf58cbbbe743686cd81c50848e",
    ),
    (
        "fangjun-test-sr-2.wav",
        "c55912144a28817a67d5eac806e5952ffcd29b82db3925f46d33df4c5f038907",
    ),
    (
        "leijun-test-sr-1.wav",
        "36cda04ee4d10e38095de73b77c99e8e7c54347232967a9cde4cf54f7d496bab",
    ),
    (
        "leijun-test-sr-2.wav",
        "84b85e7413b5348303a95bd78813e4d669b4dc70fa5a99990b9860ca6fda91e8",
    ),
    (
        "leijun-test-sr-3.wav",
        "ef026f55e457780fc066b0f5d22d944e102690b2d77c7c0536e8d84f55a034a8",
    ),
    (
        "liudehua-test-sr-1.wav",
        "a855706ad8e8253e341e3f65892c66d7dfb4bdc83675bcf38b863f2f8d167553",
    ),
    (
        "liudehua-test-sr-2.wav",
        "2c9ba09e7fe9deca8bea0b67776c39665cad3a1036e7a8d3407d1e45e2ede23a",
    ),
];

fn clip(name: &str, digest: &str, seconds: f64) -> Vec<i16> {
    let response = Command::new("curl")
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--max-filesize",
            "1000000",
            "--max-time",
            "30",
            "--retry",
            "2",
        ])
        .arg(format!("{SOURCE}{name}"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let data = response.stdout;
    assert!(
        response.status.success() && data.len() <= 1_000_000,
        "{name}"
    );
    assert_eq!(format!("{:x}", Sha256::digest(&data)), digest, "{name}");
    // The fixtures are known RIFF files, but chunk padding and extra metadata
    // can vary. Check mono signed linear PCM and sample rate before extracting.
    assert_eq!(&data[..4], b"RIFF");
    assert_eq!(&data[8..12], b"WAVE");
    let mut wav = &data[12..];
    let mut format_ok = false;
    while wav.len() >= 8 {
        let len = u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize;
        let content = &wav[8..8 + len];
        match &wav[..4] {
            b"fmt " => {
                assert_eq!(&content[..4], &[1, 0, 1, 0]);
                assert_eq!(&content[4..8], 16000u32.to_le_bytes());
                assert_eq!(&content[14..16], &[16, 0]);
                format_ok = true;
            }
            b"data" => {
                assert!(format_ok && len.is_multiple_of(2));
                return content
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .take((seconds * 16000.) as usize)
                    .map(|x| i16::from_le_bytes([x[0], x[1]]))
                    .collect();
            }
            _ => {}
        }
        wav = &wav[8 + len + (len % 2)..];
    }
    panic!("No audio in {name}");
}

fn cosine(a: &[f32], b: &[f32]) -> f64 {
    let dot = |x: &[f32], y: &[f32]| {
        x.iter()
            .zip(y)
            .map(|(&u, &v)| u as f64 * v as f64)
            .sum::<f64>()
    };
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
}

#[test]
#[ignore = "downloads two public test clips, requires an installed speaker model and curl"]
fn public_handoff_within_one_caption() {
    let (a, b) = (FIXTURES[0], FIXTURES[3]);
    let first = clip(a.0, a.1, 3.5);
    let last = clip(b.0, b.1, 3.5);
    let mut detector = crate::speakers::Detector::open().unwrap();
    let left = detector.identify(&first).unwrap().unwrap();
    let right = detector.identify(&last).unwrap().unwrap();
    assert_ne!(left.id, right.id);

    // Both captions begin with the same recording. Only the mixed one
    // ends with a different established voice.
    let same = [first.as_slice(), first.as_slice()].concat();
    let mixed = [first.as_slice(), last.as_slice()].concat();
    assert_eq!(detector.identify(&mixed).unwrap(), None);
    assert_eq!(detector.identify(&same).unwrap(), Some(left));
    assert_eq!(detector.identify(&last).unwrap(), Some(right));
}

#[test]
#[ignore = "downloads 14 public test clips, requires an installed speaker model and curl"]
fn official_clips() {
    let seconds =
        std::env::var("CUETHREAD_SPEAKER_CHECK_SECONDS").map_or(12., |s| s.parse::<f64>().unwrap());
    assert!((0.9..=12.).contains(&seconds));
    let samples: Vec<_> = FIXTURES
        .iter()
        .map(|&(name, digest)| clip(name, digest, seconds))
        .collect();
    let start = Instant::now();
    let mut engine = SpeakerEngine::open().unwrap();
    let cold = start.elapsed().as_secs_f64();
    let mut times = Vec::new();
    let mut vectors = Vec::new();
    for pcm in &samples {
        let start = Instant::now();
        let vector = engine.embed(pcm).unwrap();
        times.push(start.elapsed().as_secs_f64());
        assert_eq!(vector.len(), DIMENSION);
        assert!(vector.iter().all(|x| x.is_finite()));
        vectors.push(vector);
    }
    times.sort_by(f64::total_cmp);
    let mut same = Vec::new();
    let mut different = Vec::new();
    let name = |i: usize| FIXTURES[i].0.split('-').next().unwrap();
    let test = |i: usize| FIXTURES[i].0.contains("-test-");
    let mut heldout = 0;
    let mut correct = 0;
    for (i, v) in vectors.iter().enumerate() {
        for (j, w) in vectors[..i].iter().enumerate() {
            let scores = if name(i) == name(j) {
                &mut same
            } else {
                &mut different
            };
            scores.push(cosine(v, w));
        }
        if test(i) {
            let nearest = (0..vectors.len())
                .filter(|&j| !test(j))
                .max_by(|&a, &b| cosine(v, &vectors[a]).total_cmp(&cosine(v, &vectors[b])))
                .unwrap();
            heldout += 1;
            correct += usize::from(name(i) == name(nearest));
        }
    }
    for invalid in [vec![0; 16_000], vec![0; 50]] {
        let response = engine.request_pcm(&invalid, None, EMBED_TIMEOUT).unwrap();
        assert_eq!(response["rejected"], true);
    }
    assert!(cosine(&engine.embed(&samples[0]).unwrap(), &vectors[0]) > 0.99999);
    let range = |mut scores: Vec<f64>| {
        scores.sort_by(f64::total_cmp);
        [scores[0], *scores.last().unwrap()]
    };
    let (same, different) = (range(same), range(different));
    let mid = times.len() / 2;
    println!(
        "{}",
        json!({
            "fixture_source":SOURCE,"speakers":3,"clips":samples.len(),"max_clip_seconds":seconds,
            "cold_load_seconds":cold, "median_embed_seconds":(times[mid-1]+times[mid])*0.5,
            "max_embed_seconds":times.last(),"same_cosine_range":same,"different_cosine_range":different,
            "heldout_correct":correct,"heldout_total":heldout,"runtime_survives_invalid_input":true
        })
    );
    assert!(
        same[0] > different[1],
        "Genuine and impostor scores overlap"
    );
    assert_eq!((correct, heldout), (7, 7));
}
