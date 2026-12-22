//! Each dedicated worker owns one shared detector. ONNX Runtime Web
//! extracts embeddings asynchronously in that worker.
#![allow(dead_code)]
mod experiments;
#[path = "input_source.rs"]
mod live;
mod speakers;

mod speaker_engine {
    use kaldi_fbank::{FbankOptions, OnlineFbank};

    const BINS: usize = 80;
    const DIMENSION: usize = 256;
    #[link(wasm_import_module = "voice")]
    unsafe extern "C" {
        fn embed(features: *const f32, frames: usize, embedding: *mut f32) -> i32;
    }

    pub struct SpeakerEngine(FbankOptions);

    impl SpeakerEngine {
        pub fn open() -> Result<Self, String> {
            // Match sherpa-onnx's WeSpeaker frontend for unscaled PCM16 input.
            let mut options = FbankOptions::default();
            options.frame_opts.dither = 0.0;
            options.frame_opts.snip_edges = false;
            options.mel_opts.num_bins = BINS as i32;
            options.mel_opts.high_freq = -400.0;
            Ok(Self(options))
        }

        pub fn speech_present(&mut self, _: &[i16]) -> Option<bool> {
            None
        }

        pub fn embed(&mut self, pcm: &[i16]) -> Result<Vec<f32>, String> {
            let samples: Vec<_> = pcm.iter().map(|&s| f32::from(s)).collect();
            if samples.iter().map(|x| x * x).sum::<f32>()
                < samples.len() as f32 * (32768.0 * 0.0005f32).powi(2)
            {
                return Ok(Vec::new());
            }
            let mut bank = OnlineFbank::new(self.0.clone());
            bank.accept_waveform(16000., &samples);
            bank.input_finished();
            let frames = bank.num_frames_ready();
            if frames == 0 {
                return Ok(Vec::new());
            }
            let mut features = Vec::with_capacity(frames as usize * BINS);
            let mut mean = [0f32; BINS];
            for i in 0..frames {
                let row = bank.get_frame(i);
                features.extend_from_slice(row);
                for (sum, x) in mean.iter_mut().zip(row) {
                    *sum += *x;
                }
            }
            for sum in &mut mean {
                *sum /= frames as f32;
            }
            for row in features.chunks_exact_mut(BINS) {
                for (x, m) in row.iter_mut().zip(&mean) {
                    *x -= *m;
                }
            }
            let mut vector = vec![0.0; DIMENSION];
            // SAFETY: JS copies the features and writes exactly DIMENSION values
            // before resuming this frame. No other call enters the suspended module.
            if unsafe { embed(features.as_ptr(), frames as usize, vector.as_mut_ptr()) } != 1 {
                return Err("Speaker inference failed".into());
            }
            Ok(vector)
        }
    }
}

use speakers::{Detector, Stage, Work};
use std::cell::RefCell;

thread_local! {
    static DETECTOR: RefCell<Detector> = RefCell::new(Detector::open().unwrap());
    static AUDIO: RefCell<Vec<i16>> = const { RefCell::new(Vec::new()) };
    static RESPONSE: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[unsafe(no_mangle)]
pub extern "C" fn minimum_ms() -> u32 {
    speakers::minimum_utterance_ms() as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn preview_ms() -> u32 {
    DETECTOR.with_borrow(|detector| detector.preview_after_ms() as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn audio(samples: usize) -> *mut i16 {
    if samples == 0 || samples > 16 * 12500 {
        return std::ptr::null_mut();
    }
    AUDIO.with_borrow_mut(|pcm| {
        pcm.resize(samples, 0);
        pcm.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn identify(id: u32, end: u32, confirmed: bool) -> usize {
    let work = Work {
        session: 1,
        epoch: 1,
        source: live::InputSource::System,
        stage: if confirmed {
            Stage::Final
        } else {
            Stage::Preview
        },
        id: id.into(),
        end_ms: end.into(),
        pcm: AUDIO.take(),
    };
    let result = DETECTOR.with_borrow_mut(|d| d.analyze(&work));
    let Ok(reply) = result else { return 0 };
    RESPONSE.with_borrow_mut(|buffer| {
        buffer.clear();
        serde_json::to_writer(&mut *buffer, &reply).unwrap();
        buffer.len()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn response() -> *const u8 {
    RESPONSE.with_borrow(|buffer| buffer.as_ptr())
}
