//! The catalog specifies Whisper's 128-bin Slaney filter bank and 16 kHz PCM.
use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use std::sync::Arc;

const FFT: usize = 400;
const HOP: usize = 160;
pub const BINS: usize = 128;

pub struct Mel {
    fft: Arc<dyn Fft<f32>>,
    window: [f32; FFT],
    filters: Vec<Vec<(usize, f32)>>,
}

#[derive(Default)]
pub struct MelCache {
    // Retain only rows that no longer need a reflection at the right edge.
    // Each lane starts with a fresh cache for its new utterance.
    fixed: Vec<f32>,
    peak: Option<f32>,
}

impl Default for Mel {
    fn default() -> Self {
        Self::new()
    }
}

impl Mel {
    pub fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(FFT);
        let window = std::array::from_fn(|i| {
            (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / FFT as f64).cos()) as f32
        });
        // Uniform in mel, linear in Hz below 1 kHz and logarithmic above.
        let step = 6.4f64.ln() / 27.;
        let max_mel = 15. + 8f64.ln() / step;
        let hz = |i: usize| {
            let m = max_mel * i as f64 / (BINS + 1) as f64;
            if m < 15. {
                m * (1000. / 15.)
            } else {
                1000. * ((m - 15.) * step).exp()
            }
        };
        let filters = (0..BINS)
            .map(|i| {
                let (a, b, c) = (hz(i), hz(i + 1), hz(i + 2));
                (0..=FFT / 2)
                    .filter_map(|j| {
                        let freq = (j * 16_000 / FFT) as f64;
                        let weight = ((freq - a) / (b - a)).min((c - freq) / (c - b));
                        (weight > 0.).then_some((j, (2. * weight / (c - a)) as f32))
                    })
                    .collect()
            })
            .collect();
        Self {
            fft,
            window,
            filters,
        }
    }

    /// CPU windowed input has a minimum of half a second.
    pub fn features(&self, pcm: &[f32]) -> Vec<f32> {
        if pcm.len() < 8000 {
            let mut padded = [0.; 8000];
            padded[..pcm.len()].copy_from_slice(pcm);
            self.extend(&padded, &mut MelCache::default()).0
        } else {
            self.extend(pcm, &mut MelCache::default()).0
        }
    }

    /// Extend a prefix of the same 16 kHz utterance. Return time-major,
    /// log-normalized rows and the peak used for the global clipping floor.
    /// A louder sample later in the utterance can change *all* previous rows.
    pub fn extend(&self, pcm: &[f32], cache: &mut MelCache) -> (Vec<f32>, f32) {
        if pcm.len() <= FFT / 2 {
            let mut padded = [0.; FFT / 2 + 1];
            padded[..pcm.len()].copy_from_slice(pcm);
            return self.extend(&padded, &mut MelCache::default());
        }
        let frames = pcm.len() / HOP;
        if cache.fixed.len() > frames * BINS {
            *cache = MelCache::default();
        }
        let mut frame = [Complex32::default(); FFT];
        let mut scratch = vec![Complex32::default(); self.fft.get_inplace_scratch_len()];
        let mut tail = Vec::with_capacity(BINS);
        let mut power = [0.; FFT / 2 + 1];
        let mut peak = cache.peak.unwrap_or(f32::NEG_INFINITY);
        for t in cache.fixed.len() / BINS..frames {
            let center = t * HOP;
            for (j, sample) in frame.iter_mut().enumerate() {
                let mut i = (center + j).abs_diff(FFT / 2);
                if i >= pcm.len() {
                    i = 2 * (pcm.len() - 1) - i;
                }
                *sample = Complex32::new(pcm[i] * self.window[j], 0.);
            }
            self.fft.process_with_scratch(&mut frame, &mut scratch);
            for (dest, c) in power.iter_mut().zip(frame.iter()) {
                *dest = c.norm_sqr();
            }
            let fixed = center + FFT / 2 <= pcm.len();
            let out = if fixed { &mut cache.fixed } else { &mut tail };
            for filter in &self.filters {
                let energy: f32 = filter.iter().map(|&(k, w)| w * power[k]).sum();
                let value = energy.max(1e-10).log10();
                out.push(value);
                peak = peak.max(value);
            }
            if fixed {
                cache.peak = Some(peak);
            }
        }
        let mut result = Vec::with_capacity(BINS * frames);
        for row in [&cache.fixed, &tail] {
            result.extend(row.iter().map(|x| (x.max(peak - 8.) + 4.) * 0.25));
        }
        (result, peak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_silence_is_padded_to_half_a_second() {
        let features = Mel::new().features(&[0.; 12]);
        assert_eq!(features, vec![-1.5; 50 * BINS]);
    }

    #[test]
    fn one_second_at_one_khz() {
        let pcm: Vec<_> = (0..16000)
            .map(|i| (std::f32::consts::TAU * i as f32 / 16.).sin())
            .collect();
        let features = Mel::new().features(&pcm);
        assert_eq!(features.len(), 100 * BINS);
        let frame = &features[BINS * 50..BINS * 51];
        let peak = frame
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert_eq!(peak.0, 42);
        assert!(*peak.1 > 1.5);
    }

    #[test]
    fn streaming_misaligned_frames_and_gain_changes_match_full_audio() {
        let mel = Mel::new();
        let audio: Vec<_> = (0..192000)
            .map(|n| (n as f32 * 0.17).sin() * if n > 131000 { 1.0 } else { 0.05 })
            .collect();
        let mut cache = MelCache::default();
        for end in [
            1, 38, 200, 201, 301, 302, 701, 8701, 16686, 126701, 129413, 179487,
        ] {
            let incremental = mel.extend(&audio[..end], &mut cache);
            let fresh = mel.extend(&audio[..end], &mut MelCache::default());
            assert_eq!(incremental.1, fresh.1);
            assert!(incremental.0 == fresh.0);
        }
    }
}
