//! Keep checkpoint weights in BF16. For a single token, adjacent rows
//! share one load of each input vector. For a prompt, expand only a
//! bounded panel of output columns at a time.
use super::linear;
use crate::Result;
use crate::weights::{Weights, bf16, expand};
use rayon::prelude::*;
use rten_simd::SimdOp;

mod batch;
mod pair;
mod prompt;

pub(crate) struct Projection {
    data: Vec<u8>,
    width: usize,
}

impl Projection {
    pub(crate) fn load(w: &mut Weights, name: &str, input: usize, output: usize) -> Result<Self> {
        let data = w.bf16(&format!("{name}.weight"), &[output, input])?;
        Ok(Self { data, width: input })
    }

    pub(crate) fn row(&self, index: usize) -> Vec<f32> {
        let stride = self.width * 2;
        expand(&self.data[index * stride..(index + 1) * stride])
    }

    pub(crate) fn apply(&self, x: &[f32]) -> Result<Vec<f32>> {
        if x.len() != self.width {
            return prompt::tiled(self.data.as_chunks::<2>().0, self.width, x);
        }
        let stride = self.width * 2;
        // Both catalog models have even output counts and widths divisible
        // by 32. The portable path also defines the accumulation order.
        if cfg!(target_endian = "big")
            || !self.width.is_multiple_of(32)
            || !self.data.len().is_multiple_of(2 * stride)
        {
            return Ok(self.scalar(x));
        }
        const ROWS: usize = 64;
        let mut output = vec![0.; self.data.len() / stride];
        self.data
            .par_chunks(ROWS * stride)
            .zip_eq(output.par_chunks_mut(ROWS))
            .for_each(|(weights, output)| {
                pair::PairRows { weights, x, output }.dispatch();
            });
        Ok(output)
    }

    fn scalar(&self, x: &[f32]) -> Vec<f32> {
        self.data
            .chunks_exact(self.width * 2)
            .map(|row| {
                let mut sums = [0.; 16];
                for (i, (&weight, &value)) in row.as_chunks::<2>().0.iter().zip(x).enumerate() {
                    sums[i % 16] += bf16(weight) * value;
                }
                sums.into_iter().sum()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_match_unchanged_reference_bits_on_all_decoder_widths() {
        let mut seed = 0x43213214u32;
        let mut signed = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as i32 as f32) / (i32::MAX as f32)
        };
        for width in [32, 1024, 2048, 3072, 6144] {
            let x: Vec<_> = (0..width).map(|_| signed()).collect();
            let data = (0..width * 130)
                .flat_map(|_| {
                    let [_, _, lo, hi] = (signed() * 0.01).to_le_bytes();
                    [lo, hi]
                })
                .collect();
            let projection = Projection { data, width };
            let expected = projection.scalar(&x);
            let actual = projection.apply(&x).unwrap();
            assert_eq!(actual.len(), 130);
            for (a, b) in actual.iter().zip(expected) {
                assert_eq!(a.to_bits(), b.to_bits(), "width {width}");
            }
        }
    }

    #[test]
    fn rows_inputs_and_scalar_reduction_order_are_independent() {
        // Inputs within a lane have cancellation, signed zeros and subnormals.
        // Neighboring lanes have very different scales. A horizontal sum tree
        // or reassociating successive products would change the reference.
        let mut x = [0f32; 96];
        x[..7].copy_from_slice(&[1e20, -1e20, 1., 2., -0., f32::from_bits(3), -2.]);
        x[16..20].copy_from_slice(&[-1e20, 1e20, 3., -2.]);
        x[32..36].copy_from_slice(&[1., 2., -1., 2.]);
        let mut data = vec![];
        for scalar in [1f32, -1., 0., 7., 0.125, -0.25] {
            let [_, _, lo, hi] = scalar.to_le_bytes();
            data.extend([lo, hi].repeat(x.len()));
        }
        let projection = Projection {
            data,
            width: x.len(),
        };
        let a = projection.scalar(&x);
        let b = projection.apply(&x).unwrap();
        assert_eq!(a.len(), 6);
        assert_eq!(
            a.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            b.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn single_token_and_batch_projections_agree() {
        let projection = Projection {
            data: [0x80, 0x3f, 0, 0xc0].repeat(16),
            width: 16,
        };
        let one = projection.apply(&[1.; 16]).unwrap();
        assert_eq!(one, [-8., -8.]);
        assert_eq!(projection.apply(&[1.; 32]).unwrap(), one.repeat(2));
    }

    #[test]
    fn single_token_projection_preserves_the_scalar_accumulation_order() {
        for width in [1024, 2048, 3072, 6144] {
            let x: Vec<_> = (0..width).map(|i| ((i * 43) % 103) as f32 / 19.).collect();
            let projection = Projection {
                data: (0..width * 129)
                    .flat_map(|i| {
                        let value = ((i * 37) % 193) as f32 - 96.;
                        let [_, _, lo, hi] = (value / 17.).to_le_bytes();
                        [lo, hi]
                    })
                    .collect(),
                width,
            };
            let actual = projection.apply(&x).unwrap();
            assert_eq!(actual.len(), 129);
            for (row, result) in projection.data.chunks_exact(2 * width).zip(actual) {
                let mut sums = [0f32; 16];
                for (i, bytes) in row.as_chunks::<2>().0.iter().enumerate() {
                    let value = f32::from_le_bytes([0, 0, bytes[0], bytes[1]]);
                    sums[i % 16] += value * x[i];
                }
                assert_eq!(result.to_bits(), sums.into_iter().sum::<f32>().to_bits());
            }
        }
    }
}

#[cfg(test)]
impl Projection {
    pub fn sparse(width: usize, rows: usize, entries: &[(usize, usize, f32)]) -> Self {
        let mut data = vec![0; rows * width * 2];
        for &(row, col, value) in entries {
            let offset = (row * width + col) * 2;
            data[offset..offset + 2].copy_from_slice(&value.to_le_bytes()[2..]);
        }
        Self { data, width }
    }

    pub fn synthetic(width: usize, rows: usize, mut seed: u32) -> Self {
        let scale = (width as f32).sqrt().recip();
        let data = (0..width * rows)
            .flat_map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let [_, _, lo, hi] = ((seed as i32 as f32 / i32::MAX as f32) * scale).to_le_bytes();
                [lo, hi]
            })
            .collect();
        Self { width, data }
    }
}

#[test]
#[cfg(target_endian = "little")]
fn generic_and_available_architectures_match_identical_reference() {
    fn check<I: rten_simd::Isa>(isa: I, projection: &Projection, x: &[f32], expected: &[f32]) {
        let mut actual = vec![0.; expected.len()];
        pair::PairRows {
            weights: &projection.data,
            x,
            output: &mut actual,
        }
        .eval(isa);
        for (left, right) in actual.iter().zip(expected) {
            assert_eq!(left.to_bits(), right.to_bits());
        }
    }
    let weights = Projection::synthetic(1024, 8, 7293);
    let x: Vec<_> = (0..1024)
        .map(|i| ((i * 13) % 43) as f32 / 15. - 1.)
        .collect();
    let expected = weights.scalar(&x);
    check(rten_simd::isa::GenericIsa::new(), &weights, &x, &expected);
    #[cfg(target_arch = "x86_64")]
    {
        if let Some(isa) = rten_simd::isa::Avx2Isa::new() {
            check(isa, &weights, &x, &expected);
        }
        if let Some(isa) = rten_simd::isa::Avx512Isa::new() {
            check(isa, &weights, &x, &expected);
        }
    }
    #[cfg(target_arch = "aarch64")]
    if let Some(isa) = rten_simd::isa::ArmNeonIsa::new() {
        check(isa, &weights, &x, &expected);
    }
}
