//! Process adjacent BF16 rows with one load of each shared input vector.
//! Preserve sixteen independent accumulators and their scalar reduction.
use rten_simd::{
    Isa, Simd, SimdOp,
    ops::{Extend, IntOps, NumOps},
};

pub(super) struct PairRows<'a> {
    pub weights: &'a [u8],
    pub x: &'a [f32],
    pub output: &'a mut [f32],
}

#[inline(always)]
pub(super) fn expand_pair<I: Isa>(isa: I, block: &[u8]) -> (I::F32, I::F32) {
    // BF16 occupies the top 16 bits of f32. The shift discards
    // the extended sign bits. No conversion to a narrower float.
    let packed = isa.u8().load(block).reinterpret_cast();
    let (a, b) = isa.i16().extend(packed);
    let expand = |x| isa.i32().shift_left::<16>(x).reinterpret_cast::<I::F32>();
    (expand(a), expand(b))
}

#[inline(always)]
pub(super) fn reduce<I: Isa, const A: usize>(isa: I, values: [I::F32; A]) -> f32 {
    let f = isa.f32();
    let lanes = 16 / A;
    let mut sums = [0f32; 16];
    for (v, chunk) in values.into_iter().zip(sums.chunks_exact_mut(lanes)) {
        f.store(v, chunk);
    }
    sums.into_iter().sum()
}

impl SimdOp for PairRows<'_> {
    type Output = ();

    #[inline(always)]
    fn eval<I: Isa>(self, isa: I) {
        // (BF16 bytes, f32 inputs, accumulator vectors) per iteration.
        match isa.f32().len() {
            4 => self.rows::<I, 32, 16, 4>(isa),
            8 => self.rows::<I, 32, 16, 2>(isa),
            16 => self.rows::<I, 64, 32, 1>(isa),
            _ => unreachable!("unexpected SIMD width"),
        }
    }
}

impl PairRows<'_> {
    #[inline(always)]
    fn rows<I: Isa, const B: usize, const N: usize, const A: usize>(self, isa: I) {
        let f = isa.f32();
        let lanes = 16 / A;
        let stride = self.x.len() * 2;
        let inputs = self.x.as_chunks::<N>().0;
        for (rows, out) in self
            .weights
            .chunks_exact(2 * stride)
            .zip(self.output.as_chunks_mut::<2>().0)
        {
            let (a, b) = rows.split_at(stride);
            let mut left = [f.zero(); A];
            let mut right = [f.zero(); A];
            for ((a, b), x) in a
                .as_chunks::<B>()
                .0
                .iter()
                .zip(b.as_chunks::<B>().0)
                .zip(inputs)
            {
                for i in 0..(N / (2 * lanes)) {
                    let x0 = f.load(&x[2 * lanes * i..]);
                    let x1 = f.load(&x[2 * lanes * i + lanes..]);
                    let (a0, a1) = expand_pair(isa, &a[4 * lanes * i..]);
                    let (b0, b1) = expand_pair(isa, &b[4 * lanes * i..]);
                    // AVX-512 processes two consecutive groups of 16. Both
                    // additions target accumulator zero, in their original order.
                    let lo = (2 * i) % A;
                    let hi = (2 * i + 1) % A;
                    left[lo] = f.add(left[lo], f.mul(a0, x0));
                    right[lo] = f.add(right[lo], f.mul(b0, x0));
                    left[hi] = f.add(left[hi], f.mul(a1, x1));
                    right[hi] = f.add(right[hi], f.mul(b1, x1));
                }
            }
            *out = [reduce(isa, left), reduce(isa, right)];
        }
    }
}
