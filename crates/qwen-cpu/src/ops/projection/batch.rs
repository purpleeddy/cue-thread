//! One checkpoint row, B independently accumulated token inputs. All B
//! tokens reuse each BF16 load. Never send a speculative row to prompt GEMM.
use super::{
    Projection,
    pair::{expand_pair, reduce},
};
use crate::Result;
use rayon::prelude::*;
use rten_simd::{Isa, SimdOp, ops::NumOps};

impl Projection {
    pub(crate) fn batch(&self, x: &[f32]) -> Result<Vec<f32>> {
        if !x.len().is_multiple_of(self.width) {
            return Err("invalid decoder batch width".into());
        }
        match x.len() / self.width {
            2 => self.project::<2>(x),
            3 => self.project::<3>(x),
            4 => self.project::<4>(x),
            _ => Err("expected two to four verifier inputs".into()),
        }
    }

    fn project<const B: usize>(&self, x: &[f32]) -> Result<Vec<f32>> {
        let stride = self.width * 2;
        let rows = self.data.len() / stride;
        let mut result = Vec::with_capacity(B * rows);
        if cfg!(target_endian = "big") || !self.width.is_multiple_of(32) {
            for token in x.chunks_exact(self.width) {
                result.extend(self.apply(token)?);
            }
            return Ok(result);
        }
        // Transpose only the small results. The largest matrix is the output
        // head, for which each of these two arrays is at most 2.32 MiB.
        let mut scores = vec![[0.; B]; rows];
        self.data
            .par_chunks(64 * stride)
            .zip_eq(scores.par_chunks_mut(64))
            .for_each(|(weights, output)| BatchRows { weights, x, output }.dispatch());
        for t in 0..B {
            result.extend(scores.iter().map(|row| row[t]));
        }
        Ok(result)
    }
}

struct BatchRows<'a, const B: usize> {
    weights: &'a [u8],
    x: &'a [f32],
    output: &'a mut [[f32; B]],
}
impl<const B: usize> SimdOp for BatchRows<'_, B> {
    type Output = ();
    #[inline(always)]
    fn eval<I: Isa>(self, isa: I) {
        match isa.f32().len() {
            4 => self.rows::<I, 32, 16, 4>(isa),
            8 => self.rows::<I, 32, 16, 2>(isa),
            16 => self.rows::<I, 64, 32, 1>(isa),
            _ => unreachable!("unexpected SIMD width"),
        }
    }
}

impl<const B: usize> BatchRows<'_, B> {
    #[inline(always)]
    fn rows<I: Isa, const P: usize, const N: usize, const A: usize>(self, isa: I) {
        let f = isa.f32();
        let lanes = 16 / A;
        let width = self.x.len() / B;
        let inputs: [&[[f32; N]]; B] =
            std::array::from_fn(|t| self.x[t * width..(t + 1) * width].as_chunks::<N>().0);
        for (row, out) in self.weights.chunks_exact(width * 2).zip(self.output) {
            let mut sums = [[f.zero(); A]; B];
            for (block, bytes) in row.as_chunks::<P>().0.iter().enumerate() {
                for j in 0..N / (2 * lanes) {
                    let (w0, w1) = expand_pair(isa, &bytes[4 * lanes * j..]);
                    let lo = (2 * j) % A;
                    let hi = (2 * j + 1) % A;
                    for t in 0..B {
                        let x = &inputs[t][block];
                        let x0 = f.load(&x[2 * lanes * j..]);
                        let x1 = f.load(&x[2 * lanes * j + lanes..]);
                        // Exactly the same operations and order as PairRows.
                        // AVX-512 uses the same accumulator for both updates.
                        sums[t][lo] = f.add(sums[t][lo], f.mul(w0, x0));
                        sums[t][hi] = f.add(sums[t][hi], f.mul(w1, x1));
                    }
                }
            }
            for (dst, sum) in out.iter_mut().zip(sums) {
                *dst = reduce(isa, sum);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_endian = "little")]
    fn available_instruction_sets_match_scalar_batch() {
        fn check<I: Isa>(isa: I, p: &Projection, x: &[f32]) {
            let mut out = [[0.; 4]; 11];
            BatchRows {
                weights: &p.data,
                x,
                output: &mut out,
            }
            .eval(isa);
            for (t, row) in x.chunks_exact(p.width).enumerate() {
                for (expected, actual) in p.scalar(row).iter().zip(out) {
                    assert_eq!(expected.to_bits(), actual[t].to_bits());
                }
            }
        }
        let p = Projection::synthetic(1024, 11, 113);
        let x: Vec<_> = (0..4 * 1024)
            .map(|i| ((i * 79) % 131) as f32 / 43. - 1.)
            .collect();
        check(rten_simd::isa::GenericIsa::new(), &p, &x);
        #[cfg(target_arch = "x86_64")]
        {
            if let Some(isa) = rten_simd::isa::Avx2Isa::new() {
                check(isa, &p, &x);
            }
            if let Some(isa) = rten_simd::isa::Avx512Isa::new() {
                check(isa, &p, &x);
            }
        }
        #[cfg(target_arch = "aarch64")]
        if let Some(isa) = rten_simd::isa::ArmNeonIsa::new() {
            check(isa, &p, &x);
        }
    }

    #[test]
    fn all_batch_sizes_match_real_single_token_bits() {
        for width in [16, 32, 1024, 2048, 3072, 6144] {
            let p = Projection::synthetic(width, 66, 9021);
            let signals: Vec<_> = (0..width * 4)
                .map(|i| ((i * 79) % 131) as f32 / 43. - 1.)
                .collect();
            let expected: Vec<_> = signals
                .chunks_exact(width)
                .flat_map(|x| p.apply(x).unwrap())
                .collect();
            for b in 2..=4 {
                let actual = p.batch(&signals[..b * width]).unwrap();
                assert_eq!(actual.len(), b * 66);
                for (i, (a, b)) in expected.iter().zip(actual).enumerate() {
                    assert_eq!(a.to_bits(), b.to_bits(), "width {width}, index {i}");
                }
            }
            assert!(p.batch(&[]).is_err());
            assert!(p.batch(&signals[1..]).is_err());
            assert!(p.batch(&signals[..width]).is_err());
            assert!(p.batch(&vec![0.; width * 5]).is_err());
        }
    }
    #[test]
    fn neighboring_tokens_use_independent_16_lane_reductions() {
        let p = Projection {
            width: 96,
            data: [0x80, 0x3f].repeat(96 * 3),
        };
        let mut x = [0f32; 96 * 4];
        for (t, row) in x.as_chunks_mut::<96>().0.iter_mut().enumerate() {
            row[..4].copy_from_slice(&[1e20, -1e20, t as f32, 1.]);
            row[16..20].copy_from_slice(&[-1e20, 1e20, 1., -1.]);
            row[32..36].copy_from_slice(&[1., 2., -0., f32::from_bits(1)]);
        }
        for (row, got) in x
            .as_chunks::<96>()
            .0
            .iter()
            .zip(p.batch(&x).unwrap().as_chunks::<3>().0)
        {
            assert_eq!(&p.apply(row).unwrap(), got);
        }
    }
}
