//! Private bindings to the pinned sherpa-onnx v2.0.4 C ABI.
//! https://github.com/k2-fsa/sherpa-onnx/blob/v2.0.4/sherpa-onnx/c-api/c-api.h
//! The library, handles and all borrowing slices stay on the worker thread.
use libloading::Library;
use std::ffi::{CStr, c_char, c_void};

type Raw = *const c_void;
type Destroy<T> = unsafe extern "C" fn(*const T);

#[repr(C)]
struct EmbeddingConfig {
    model: *const c_char,
    threads: i32,
    debug: i32,
    provider: *const c_char,
}

impl EmbeddingConfig {
    fn new(path: &CStr) -> Self {
        Self {
            model: path.as_ptr(),
            threads: 1,
            debug: 0,
            provider: c"cpu".as_ptr(),
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct VadModel {
    model: *const c_char,
    threshold: f32,
    min_silence: f32,
    min_speech: f32,
    window: i32,
    max_speech: f32,
}

#[repr(C)]
struct VadConfig {
    silero: VadModel,
    rate: i32,
    threads: i32,
    provider: *const c_char,
    debug: i32,
    ten: VadModel,
}

#[repr(C)]
struct Speech {
    start: i64,
    samples: *const f32,
    n: i32,
}

#[repr(C)]
struct Pyannote {
    model: *const c_char,
    window_shift_ratio: f32,
}

#[repr(C)]
struct Segmentation {
    pyannote: Pyannote,
    threads: i32,
    debug: i32,
    provider: *const c_char,
}

#[repr(C)]
struct Clustering {
    num_clusters: i32,
    threshold: f32,
    compute_confidence: i32,
}

#[repr(C)]
struct DiarizationConfig {
    segmentation: Segmentation,
    embedding: EmbeddingConfig,
    clustering: Clustering,
    min_duration_on: f32,
    min_duration_off: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Segment {
    pub start: f32,
    pub end: f32,
    pub speaker: i32,
    confidence: f32,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<EmbeddingConfig>() == 24);
    assert!(size_of::<VadConfig>() == 88);
    assert!(size_of::<Speech>() == 24);
    assert!(size_of::<DiarizationConfig>() == 80);
    assert!(size_of::<Segment>() == 16);
};

macro_rules! bindings {
    ($($field:ident : $symbol:ident ($($arg:ty),*) $(-> $out:ty)?;)+) => {
        pub(super) struct Api {
            _library: Library,
            $($field: unsafe extern "C" fn($($arg),*) $(-> $out)?,)+
        }
        impl Api {
            pub fn load() -> Result<Self, ()> {
                let stem = if cfg!(windows) { "sherpa-onnx-c-api" } else { "libsherpa-onnx-c-api" };
                let lib = crate::runtime_process::native_library(stem).map_err(|_| ())?;
                // SAFETY: GetVersionStr returns a static, NUL-terminated string.
                // All function types below mirror the pinned header. The owned
                // library outlives the function pointers and all derived handles.
                unsafe {
                    let version = lib.get::<unsafe extern "C" fn() -> *const c_char>(
                        b"SherpaOnnxGetVersionStr\0"
                    ).map_err(|_| ())?();
                    if version.is_null() || !matches!(CStr::from_ptr(version).to_bytes(), b"2.0.4" | b"v2.0.4") {
                        return Err(());
                    }
                    Ok(Self {
                        $($field: *lib.get(concat!("SherpaOnnx", stringify!($symbol), "\0").as_bytes()).map_err(|_| ())?,)+
                        _library: lib,
                    })
                }
            }
        }
    };
}

bindings! {
    extractor: CreateSpeakerEmbeddingExtractor(*const EmbeddingConfig) -> Raw;
    release_extractor: DestroySpeakerEmbeddingExtractor(Raw);
    dimension: SpeakerEmbeddingExtractorDim(Raw) -> i32;
    stream: SpeakerEmbeddingExtractorCreateStream(Raw) -> Raw;
    release_stream: DestroyOnlineStream(Raw);
    waveform: OnlineStreamAcceptWaveform(Raw, i32, *const f32, i32);
    finish: OnlineStreamInputFinished(Raw);
    ready: SpeakerEmbeddingExtractorIsReady(Raw, Raw) -> i32;
    compute: SpeakerEmbeddingExtractorComputeEmbedding(Raw, Raw) -> *const f32;
    release_embedding: SpeakerEmbeddingExtractorDestroyEmbedding(*const f32);

    vad: CreateVoiceActivityDetector(*const VadConfig, f32) -> Raw;
    release_vad: DestroyVoiceActivityDetector(Raw);
    accept: VoiceActivityDetectorAcceptWaveform(Raw, *const f32, i32);
    empty: VoiceActivityDetectorEmpty(Raw) -> i32;
    detected: VoiceActivityDetectorDetected(Raw) -> i32;
    front: VoiceActivityDetectorFront(Raw) -> *const Speech;
    release_speech: DestroySpeechSegment(*const Speech);
    pop: VoiceActivityDetectorPop(Raw);
    reset: VoiceActivityDetectorReset(Raw);
    flush: VoiceActivityDetectorFlush(Raw);

    diarization: CreateOfflineSpeakerDiarization(*const DiarizationConfig) -> Raw;
    release_diarization: DestroyOfflineSpeakerDiarization(Raw);
    sample_rate: OfflineSpeakerDiarizationGetSampleRate(Raw) -> i32;
    process: OfflineSpeakerDiarizationProcess(Raw, *const f32, i32) -> Raw;
    release_result: OfflineSpeakerDiarizationDestroyResult(Raw);
    count: OfflineSpeakerDiarizationResultGetNumSegments(Raw) -> i32;
    segments: OfflineSpeakerDiarizationResultSortByStartTime(Raw) -> *const Segment;
    release_segments: OfflineSpeakerDiarizationDestroySegment(*const Segment);
}

struct Owned<'a, T = c_void> {
    api: &'a Api,
    ptr: *const T,
    destroy: Destroy<T>,
}

impl Api {
    // SAFETY: Call only with a fresh return value and its matching destructor.
    unsafe fn own<T>(&self, ptr: *const T, destroy: Destroy<T>) -> Result<Owned<'_, T>, ()> {
        if ptr.is_null() {
            Err(())
        } else {
            Ok(Owned {
                api: self,
                ptr,
                destroy,
            })
        }
    }
}

impl<T> Drop for Owned<'_, T> {
    fn drop(&mut self) {
        // SAFETY: The handle has a single owner and still borrows the library.
        unsafe { (self.destroy)(self.ptr) };
    }
}

pub(super) struct Extractor<'a> {
    handle: Owned<'a>,
    pub dim: usize,
}

impl<'a> Extractor<'a> {
    pub fn new(api: &'a Api, model: &CStr) -> Result<Self, ()> {
        let config = EmbeddingConfig::new(model);
        // SAFETY: The synchronous constructor copies the configuration.
        unsafe {
            let handle = api.own((api.extractor)(&config), api.release_extractor)?;
            let dim = (api.dimension)(handle.ptr);
            if !(1..=4096).contains(&dim) {
                return Err(());
            }
            Ok(Self {
                handle,
                dim: dim as usize,
            })
        }
    }

    pub fn vector(&self, samples: &[f32]) -> Result<Option<Vec<f32>>, ()> {
        let api = self.handle.api;
        let ex = self.handle.ptr;
        // SAFETY: A new stream borrows bounded, contiguous audio during the
        // call. ComputeEmbedding returns dimension() floats until destroyed.
        unsafe {
            let stream = api.own((api.stream)(ex), api.release_stream)?;
            (api.waveform)(stream.ptr, 16_000, samples.as_ptr(), samples.len() as i32);
            (api.finish)(stream.ptr);
            if (api.ready)(ex, stream.ptr) == 0 {
                return Ok(None);
            }
            let output = api.own((api.compute)(ex, stream.ptr), api.release_embedding)?;
            Ok(Some(
                std::slice::from_raw_parts(output.ptr, self.dim).to_vec(),
            ))
        }
    }
}

pub(super) struct Detector<'a>(Owned<'a>);

impl<'a> Detector<'a> {
    pub fn new(api: &'a Api, model: &CStr, live: bool) -> Result<Self, ()> {
        let config = VadConfig {
            silero: VadModel {
                model: model.as_ptr(),
                threshold: if live { 0.6 } else { 0.5 },
                min_silence: if live { 0.096 } else { 0.5 },
                min_speech: if live { 0.128 } else { 0.25 },
                window: 512,
                max_speech: 20.,
            },
            rate: 16_000,
            threads: 1,
            provider: c"cpu".as_ptr(),
            debug: 0,
            ten: VadModel::default(),
        };
        // SAFETY: The synchronous constructor copies all configuration values.
        unsafe { Ok(Self(api.own((api.vad)(&config, 30.), api.release_vad)?)) }
    }

    fn drain(&self) -> Result<bool, ()> {
        let (api, vad) = (self.0.api, self.0.ptr);
        let mut speech = false;
        // SAFETY: Front returns an owned snapshot of a nonempty queue.
        unsafe {
            while (api.empty)(vad) == 0 {
                let front = api.own((api.front)(vad), api.release_speech)?;
                speech |= (*front.ptr).n > 0;
                (api.pop)(vad);
            }
        }
        Ok(speech)
    }

    pub fn live(&mut self, samples: &[f32]) -> Result<bool, ()> {
        let (api, vad) = (self.0.api, self.0.ptr);
        // SAFETY: The live detector consumes one contiguous, bounded frame.
        unsafe {
            (api.accept)(vad, samples.as_ptr(), samples.len() as i32);
            let now = (api.detected)(vad) != 0;
            Ok(self.drain()? || now)
        }
    }

    pub fn isolated(&mut self, samples: &[f32]) -> Result<bool, ()> {
        let (api, vad) = (self.0.api, self.0.ptr);
        // SAFETY: Reset is exclusive. Flush the exact remaining samples, with
        // no padding or carry-over, and reset again on every exit path.
        unsafe {
            (api.reset)(vad);
            let result = (|| {
                let mut speech = false;
                for frame in samples.chunks(512) {
                    (api.accept)(vad, frame.as_ptr(), frame.len() as i32);
                    speech |= self.drain()?;
                }
                (api.flush)(vad);
                Ok(self.drain()? || speech)
            })();
            (api.reset)(vad);
            result
        }
    }
}

pub(super) struct Diarizer<'a>(Owned<'a>);

impl<'a> Diarizer<'a> {
    pub fn new(api: &'a Api, segment: &CStr, embedding: &CStr) -> Result<Self, ()> {
        let config = DiarizationConfig {
            segmentation: Segmentation {
                pyannote: Pyannote {
                    model: segment.as_ptr(),
                    window_shift_ratio: 0.35,
                },
                threads: 1,
                debug: 0,
                provider: c"cpu".as_ptr(),
            },
            embedding: EmbeddingConfig::new(embedding),
            clustering: Clustering {
                num_clusters: -1,
                threshold: 0.7,
                compute_confidence: 0,
            },
            min_duration_on: 0.20,
            min_duration_off: 0.28,
        };
        // SAFETY: Configuration and model paths live through the constructor.
        unsafe {
            let handle = api.own((api.diarization)(&config), api.release_diarization)?;
            if (api.sample_rate)(handle.ptr) != 16_000 {
                return Err(());
            }
            Ok(Self(handle))
        }
    }

    pub fn segments(&mut self, samples: &[f32]) -> Result<Vec<Segment>, ()> {
        let (api, sd) = (self.0.api, self.0.ptr);
        // SAFETY: Process is synchronous. The sorted array contains count()
        // entries and is copied before either the array or result is released.
        unsafe {
            let result = api.own(
                (api.process)(sd, samples.as_ptr(), samples.len() as i32),
                api.release_result,
            )?;
            let n = (api.count)(result.ptr);
            if n == 0 {
                return Ok(Vec::new());
            }
            if !(1..=1024).contains(&n) {
                return Err(());
            }
            let sorted = api.own((api.segments)(result.ptr), api.release_segments)?;
            Ok(std::slice::from_raw_parts(sorted.ptr, n as usize).to_vec())
        }
    }
}
