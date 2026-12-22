//! Offline evaluation only, selected by an explicit local model directory.
//! One CPU transducer owns both channels' independent native streams.
use super::{
    DECODE_ERROR, INPUT_ERROR, LOAD_ERROR, MAX_SAMPLES, RATE, Recognizer, Result, STREAM_ERROR,
    Transcript,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs::{self, File},
    io::{self, Read},
    path::Path,
    rc::Rc,
};

// Official multilingual int8 exports, 2026-06-11. See tools/nemotron/prepare.py.
// File names or directory labels alone cannot select the decoder stride.
const ENCODER: &str = "encoder.int8.onnx";
const ENCODERS: &[(u64, &str, usize)] = &[
    (
        657_601_518,
        "e1b39e5e16bef578a54ed2fba5f031438e000cc36c3ea2ca49d55699d5baebd4",
        RATE * 160 / 1000,
    ),
    (
        657_601_403,
        "012e9321373af99021415e0b0eb3ec827b4be3153be6f30d9b448fe65e896e68",
        RATE * 560 / 1000,
    ),
];
const SHARED: [(&str, u64, &str); 3] = [
    (
        "decoder.int8.onnx",
        14_978_075,
        "19f9c98fc6d0a2c33a65a43b36fdb2e914c26c0aa9764be3aebc502a1e982fb0",
    ),
    (
        "joiner.int8.onnx",
        9_504_438,
        "4101c7c679a0bc30483794b27a059e34e79232aa2068d78d51231a22c8b0d7ce",
    ),
    (
        "tokens.txt",
        131_440,
        "729cc103155bafa785f9cd45746cd41cabe97eab7182fc04d594129587958f8a",
    ),
];

fn size(path: &Path) -> Option<u64> {
    let metadata = fs::symlink_metadata(path).ok()?;
    metadata.is_file().then_some(metadata.len())
}

/// Cheap probe only. The worker checks every byte before calling native code.
pub(crate) fn is_nemotron(root: &Path) -> bool {
    root.is_absolute()
        && !root.is_symlink()
        && size(&root.join(ENCODER)).is_some_and(|len| ENCODERS.iter().any(|e| e.0 == len))
        && !root.join("config.json").exists()
        && !root.join("model.bin").exists()
        && SHARED
            .iter()
            .all(|(name, bytes, _)| size(&root.join(name)) == Some(*bytes))
}

fn digest(path: &Path, bytes: u64) -> Result<String> {
    if size(path) != Some(bytes) {
        return Err(LOAD_ERROR);
    }
    let file = File::open(path).map_err(|_| LOAD_ERROR)?;
    let mut sha = Sha256::new();
    let count = io::copy(&mut file.take(bytes + 1), &mut sha).map_err(|_| LOAD_ERROR)?;
    if count != bytes {
        return Err(LOAD_ERROR);
    }
    Ok(format!("{:x}", sha.finalize()))
}

fn verified_stride(root: &Path) -> Result<usize> {
    for (name, bytes, hash) in SHARED {
        if digest(&root.join(name), bytes)? != hash {
            return Err(LOAD_ERROR);
        }
    }
    let encoder = root.join(ENCODER);
    let bytes = size(&encoder).ok_or(LOAD_ERROR)?;
    let &(_, hash, stride) = ENCODERS.iter().find(|e| e.0 == bytes).ok_or(LOAD_ERROR)?;
    (digest(&encoder, bytes)? == hash)
        .then_some(stride)
        .ok_or(LOAD_ERROR)
}

// The C layouts and signatures below target sherpa-onnx v2.0.4 exclusively.
// https://github.com/k2-fsa/sherpa-onnx/blob/v2.0.4/sherpa-onnx/c-api/c-api.h
// Homogeneous nested structs are represented as contiguous arrays.
type Str = *const c_char;
type Raw = *const c_void;

#[derive(Default)]
#[repr(C)]
struct OnlineModelConfig {
    transducer: [Str; 3],
    paraformer: [Str; 2],
    zipformer2_ctc: Str,
    tokens: Str,
    num_threads: i32,
    provider: Str,
    debug: i32,
    model_type: Str,
    modeling_unit: Str,
    bpe_vocab: Str,
    tokens_buf: Str,
    tokens_buf_size: i32,
    nemo_ctc: Str,
    t_one_ctc: Str,
    kaldi: Str,
}

#[derive(Default)]
#[repr(C)]
struct OnlineRecognizerConfig {
    feat_config: [i32; 2],
    model_config: OnlineModelConfig,
    decoding_method: Str,
    max_active_paths: i32,
    enable_endpoint: i32,
    rules: [f32; 3],
    hotwords_file: Str,
    hotwords_score: f32,
    ctc_graph: Str,
    ctc_max_active: i32,
    rule_fsts: Str,
    rule_fars: Str,
    blank_penalty: f32,
    hotwords_buf: Str,
    hotwords_buf_size: i32,
    hr: [Str; 3],
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<OnlineModelConfig>() == 144);
    assert!(offset_of!(OnlineModelConfig, tokens) == 48);
    assert!(offset_of!(OnlineModelConfig, provider) == 64);
    assert!(offset_of!(OnlineModelConfig, kaldi) == 136);
    assert!(size_of::<OnlineRecognizerConfig>() == 280);
    assert!(offset_of!(OnlineRecognizerConfig, model_config) == 8);
    assert!(offset_of!(OnlineRecognizerConfig, decoding_method) == 152);
    assert!(offset_of!(OnlineRecognizerConfig, ctc_graph) == 200);
    assert!(offset_of!(OnlineRecognizerConfig, hr) == 256);
};

struct Api {
    create: unsafe extern "C" fn(*const OnlineRecognizerConfig) -> Raw,
    destroy: unsafe extern "C" fn(Raw),
    stream: unsafe extern "C" fn(Raw) -> Raw,
    release: unsafe extern "C" fn(Raw),
    option: unsafe extern "C" fn(Raw, Str, Str),
    accept: unsafe extern "C" fn(Raw, i32, *const f32, i32),
    finish: unsafe extern "C" fn(Raw),
    ready: unsafe extern "C" fn(Raw, Raw) -> i32,
    decode: unsafe extern "C" fn(Raw, Raw),
    result: unsafe extern "C" fn(Raw, Raw) -> Str,
    free_result: unsafe extern "C" fn(Str),
    _library: libloading::Library,
}

impl Api {
    fn load() -> Result<Self> {
        let stem = if cfg!(windows) {
            "sherpa-onnx-c-api"
        } else {
            "libsherpa-onnx-c-api"
        };
        let lib = crate::runtime_process::native_library(stem).map_err(|_| LOAD_ERROR)?;
        macro_rules! symbol {
            ($name:literal) => {
                *lib.get(concat!("SherpaOnnx", $name, "\0").as_bytes())
                    .map_err(|_| LOAD_ERROR)?
            };
        }
        // SAFETY: Check the static version string before using the pinned ABI.
        // Model and stream owners retain the library for every native call.
        unsafe {
            let version: unsafe extern "C" fn() -> Str = symbol!("GetVersionStr");
            let version = version();
            if version.is_null()
                || !matches!(CStr::from_ptr(version).to_bytes(), b"2.0.4" | b"v2.0.4")
            {
                return Err(LOAD_ERROR);
            }
            Ok(Self {
                create: symbol!("CreateOnlineRecognizer"),
                destroy: symbol!("DestroyOnlineRecognizer"),
                stream: symbol!("CreateOnlineStream"),
                release: symbol!("DestroyOnlineStream"),
                option: symbol!("OnlineStreamSetOption"),
                accept: symbol!("OnlineStreamAcceptWaveform"),
                finish: symbol!("OnlineStreamInputFinished"),
                ready: symbol!("IsOnlineStreamReady"),
                decode: symbol!("DecodeOnlineStream"),
                result: symbol!("GetOnlineStreamResultAsJson"),
                free_result: symbol!("DestroyOnlineStreamResultJson"),
                _library: lib,
            })
        }
    }
}

pub(super) fn available() -> bool {
    Api::load().is_ok()
}

struct Model {
    api: Api,
    recognizer: Raw,
    language: &'static CStr,
    stride: usize,
}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: Each stream retains this model until after its own release.
        unsafe { (self.api.destroy)(self.recognizer) }
    }
}

struct Stream {
    model: Rc<Model>,
    handle: Raw,
    total: usize,
    pending: usize,
    text: String,
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: The unique native stream is freed while its model is live.
        unsafe { (self.model.api.release)(self.handle) }
    }
}

struct Nemotron {
    model: Rc<Model>,
    lanes: [Option<Stream>; 2],
}

pub(super) fn open(root: &Path, automatic: bool) -> Result<Box<dyn Recognizer>> {
    let stride = verified_stride(root)?;
    let path = |name: &str| {
        CString::new(root.join(name).to_str().ok_or(LOAD_ERROR)?).map_err(|_| LOAD_ERROR)
    };
    let encoder = path(ENCODER)?;
    let [decoder, joiner, tokens] = SHARED.map(|(name, _, _)| path(name));
    let (decoder, joiner, tokens) = (decoder?, joiner?, tokens?);
    let config = OnlineRecognizerConfig {
        feat_config: [RATE as i32, 80],
        model_config: OnlineModelConfig {
            transducer: [encoder.as_ptr(), decoder.as_ptr(), joiner.as_ptr()],
            tokens: tokens.as_ptr(),
            num_threads: 1,
            provider: c"cpu".as_ptr(),
            ..Default::default()
        },
        decoding_method: c"greedy_search".as_ptr(),
        ..Default::default()
    };
    let api = Api::load()?;
    // SAFETY: All C strings outlive the synchronous, copying constructor.
    let recognizer = unsafe { (api.create)(&config) };
    if recognizer.is_null() {
        return Err(LOAD_ERROR);
    }
    let language = if automatic {
        c"auto"
    } else if super::fixed_korean() {
        c"ko"
    } else {
        c"en"
    };
    let model = Rc::new(Model {
        api,
        recognizer,
        language,
        stride,
    });
    Ok(Box::new(Nemotron {
        model,
        lanes: [None, None],
    }))
}

// Both pinned encoders use nine 10 ms frames of left context in addition to
// the stride. Seed the cache with silence, never with a preceding utterance.
const LEFT: usize = RATE * 90 / 1000;
// Match sherpa-onnx's file decoder: InputFinished alone does not make a
// partial encoder window ready. Padding never contributes to audio time.
static SILENCE: [f32; RATE * 8 / 10] = [0.; RATE * 8 / 10];

impl Stream {
    fn new(model: &Rc<Model>) -> Result<Self> {
        let api = &model.api;
        // SAFETY: One new handle per turn. Synchronous option and input
        // calls borrow static strings and a contiguous, bounded audio slice.
        let handle = unsafe {
            let handle = (api.stream)(model.recognizer);
            if handle.is_null() {
                return Err(DECODE_ERROR);
            }
            (api.option)(handle, c"language".as_ptr(), model.language.as_ptr());
            (api.accept)(handle, RATE as i32, SILENCE.as_ptr(), LEFT as i32);
            handle
        };
        Ok(Self {
            model: Rc::clone(model),
            handle,
            total: 0,
            pending: 0,
            text: String::new(),
        })
    }

    fn snapshot(&self) -> Result<String> {
        #[derive(serde::Deserialize)]
        struct Snapshot {
            text: String,
        }
        let api = &self.model.api;
        // SAFETY: A result is a NUL-terminated, owned snapshot. Copy its text
        // and release it exactly once, including on malformed JSON.
        let parsed = unsafe {
            let ptr = (api.result)(self.model.recognizer, self.handle);
            if ptr.is_null() {
                return Err(DECODE_ERROR);
            }
            let parsed = serde_json::from_slice::<Snapshot>(CStr::from_ptr(ptr).to_bytes());
            (api.free_result)(ptr);
            parsed
        };
        Ok(parsed.map_err(|_| DECODE_ERROR)?.text.trim().to_owned())
    }

    fn push(&mut self, samples: &[f32], finish: bool) -> Result<Transcript> {
        if samples.len() > MAX_SAMPLES - self.total {
            return Err(INPUT_ERROR);
        }
        self.total += samples.len();
        self.pending += samples.len();
        if self.total == 0 {
            return Ok(Transcript {
                rejected: true,
                ..Default::default()
            });
        }
        let api = &self.model.api;
        let recognizer = self.model.recognizer;
        let mut chunks = 0;
        let mut available = self.pending;
        // SAFETY: The stream is exclusively borrowed and fed at most 30 s.
        // Each ready decoder step advances one verified stride. Bound the
        // loop even if the runtime unexpectedly keeps reporting ready.
        unsafe {
            if !samples.is_empty() {
                (api.accept)(
                    self.handle,
                    RATE as i32,
                    samples.as_ptr(),
                    samples.len() as i32,
                );
            }
            if finish {
                (api.accept)(
                    self.handle,
                    RATE as i32,
                    SILENCE.as_ptr(),
                    SILENCE.len() as i32,
                );
                (api.finish)(self.handle);
                available += SILENCE.len();
            }
            while (api.ready)(recognizer, self.handle) != 0 {
                available = available
                    .checked_sub(self.model.stride)
                    .ok_or(DECODE_ERROR)?;
                (api.decode)(recognizer, self.handle);
                chunks += 1;
            }
        }
        self.pending = self.pending.saturating_sub(chunks * self.model.stride);
        if self.pending >= RATE || (finish && self.pending != 0) {
            return Err(DECODE_ERROR);
        }
        if chunks > 0 {
            self.text = self.snapshot()?;
        }
        Ok(Transcript {
            rejected: finish && self.text.is_empty(),
            text: self.text.clone(),
            chunks,
            pending: self.pending,
            ..Default::default()
        })
    }
}

impl Recognizer for Nemotron {
    fn recognize(&mut self, samples: &[f32]) -> Result<String> {
        Ok(Stream::new(&self.model)?.push(samples, true)?.text)
    }

    fn start(&mut self, channel: usize, _: &str, _: bool) -> Result<()> {
        self.discard(channel);
        self.lanes[channel] = Some(Stream::new(&self.model)?);
        Ok(())
    }

    fn discard(&mut self, channel: usize) {
        self.lanes[channel] = None;
    }

    fn append(
        &mut self,
        channel: usize,
        samples: &[f32],
        finish: bool,
        _: bool,
    ) -> Result<Transcript> {
        let mut stream = self.lanes[channel].take().ok_or(STREAM_ERROR)?;
        let transcript = stream.push(samples, finish)?;
        if !finish {
            self.lanes[channel] = Some(stream);
        }
        Ok(transcript)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_input_must_be_regular_and_match_the_exact_length() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tokens.txt");
        assert!(digest(dir.path(), 3).is_err());
        assert!(digest(&path, 3).is_err());
        fs::write(&path, b"abc").unwrap();
        assert!(digest(&path, 2).is_err());
        assert!(digest(&path, 4).is_err());
        assert_eq!(
            digest(&path, 3).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[cfg(unix)]
    #[test]
    fn sparse_placeholders_cannot_load_or_shadow_another_engine() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let sparse = |name: &str, bytes: u64| {
            File::create(root.join(name))
                .unwrap()
                .set_len(bytes)
                .unwrap();
        };
        sparse(ENCODER, ENCODERS[0].0);
        assert!(!is_nemotron(root));
        for (name, bytes, _) in SHARED {
            sparse(name, bytes);
        }
        assert!(is_nemotron(root));
        assert_eq!(verified_stride(root), Err(LOAD_ERROR));
        for marker in ["model.bin", "config.json"] {
            sparse(marker, 0);
            assert!(!is_nemotron(root));
            fs::remove_file(root.join(marker)).unwrap();
        }
        let link = root.join("alias");
        symlink(root, &link).unwrap();
        assert!(!is_nemotron(&link));
        fs::rename(root.join(ENCODER), root.join("other")).unwrap();
        symlink(root.join("other"), root.join(ENCODER)).unwrap();
        assert!(!is_nemotron(root));
    }
}
