use crate::Result;
use crate::weights::Weights;
use rayon::prelude::*;
use rten_gemm::{BiasVector, GemmExecutor, GemmInputA, GemmInputB, GemmOptions};
use rten_simd::SimdOp;
use rten_tensor::{Matrix, MatrixLayout};
use rten_vecmath::{Softmax, Sum, SumSquareSub};

fn product(a: Matrix, b: Matrix, scale: f32, bias: Option<&[f32]>) -> Result<Vec<f32>> {
    let mut output = vec![0.; a.rows() * b.cols()];
    GemmExecutor::<f32>::new().gemm(
        &mut output,
        GemmInputA::Unpacked(a),
        GemmInputB::Unpacked(b),
        GemmOptions {
            alpha: scale,
            bias: bias.map(BiasVector::Row),
            ..Default::default()
        },
    )?;
    Ok(output)
}

pub fn linear(
    input: &[f32],
    width: usize,
    weights: &[f32],
    bias: Option<&[f32]>,
) -> Result<Vec<f32>> {
    let x = Matrix::from_data([input.len() / width, width], input);
    let w = Matrix::from_data_with_strides([width, weights.len() / width], weights, [1, width])?;
    product(x, w, 1., bias)
}

mod projection;
pub(super) use projection::Projection;

pub fn add(x: &mut [f32], y: &[f32]) {
    for (a, b) in x.iter_mut().zip(y) {
        *a += b;
    }
}

pub struct Norm {
    weight: Vec<f32>,
    bias: Option<Vec<f32>>,
}

impl Norm {
    #[cfg(test)]
    pub fn synthetic(dim: usize) -> Self {
        Self {
            weight: vec![1.; dim],
            bias: None,
        }
    }

    pub fn load(w: &mut Weights, name: &str, dim: usize, with_bias: bool) -> Result<Self> {
        let weight = w.floats(&format!("{name}.weight"), &[dim])?;
        let bias = with_bias
            .then(|| w.floats(&format!("{name}.bias"), &[dim]))
            .transpose()?;
        Ok(Self { weight, bias })
    }

    pub fn apply(&self, x: &[f32]) -> Vec<f32> {
        let dim = self.weight.len();
        let mut result = x.to_vec();
        for row in result.chunks_exact_mut(dim) {
            // The audio encoder uses LayerNorm and the decoder uses RMSNorm.
            let (mean, eps) = if self.bias.is_some() {
                (Sum::new(row).dispatch() / dim as f32, 1e-5)
            } else {
                (0., 1e-6)
            };
            let scale = (SumSquareSub::new(row, mean).dispatch() / dim as f32 + eps)
                .sqrt()
                .recip();
            for (value, weight) in row.iter_mut().zip(&self.weight) {
                *value = (*value - mean) * scale * weight;
            }
            if let Some(bias) = &self.bias {
                add(row, bias);
            }
        }
        result
    }
}

/// Data is time-major. A group of query heads may share a key/value head.
/// The encoder calls this on each bidirectional window, the decoder on its
/// prompt or the next token with all preceding key/value pairs in the cache.
pub fn attention(
    q: &[f32],
    k: &[f32],
    v: &[f32],
    width: usize,
    dim: usize,
    causal: bool,
) -> Result<Vec<f32>> {
    let kv_width = if causal { width / 2 } else { width };
    let rows = q.len() / width;
    let cols = k.len() / kv_width;
    let mut heads = vec![0.; q.len()];
    heads
        .par_chunks_exact_mut(rows * dim)
        .enumerate()
        .try_for_each(|(head, output)| -> Result<()> {
            let kv = head / (width / kv_width);
            let query = Matrix::from_data_with_strides([rows, dim], &q[head * dim..], [width, 1])?;
            let key = Matrix::from_data_with_strides([dim, cols], &k[kv * dim..], [1, kv_width])?;
            let value = Matrix::from_data_with_strides([cols, dim], &v[kv * dim..], [kv_width, 1])?;
            let mut scores = product(query, key, (dim as f32).sqrt().recip(), None)?;
            for (i, row) in scores.chunks_exact_mut(cols).enumerate() {
                if causal {
                    row[cols - rows + i + 1..].fill(f32::NEG_INFINITY);
                }
                Softmax::new_mut(row).dispatch();
            }
            let p = Matrix::from_data([rows, cols], scores.as_slice());
            output.copy_from_slice(&product(p, value, 1., None)?);
            Ok(())
        })?;
    let mut result = vec![0.; q.len()];
    for (i, output) in result.chunks_exact_mut(width).enumerate() {
        for (head, slice) in output.chunks_exact_mut(dim).enumerate() {
            let base = (head * rows + i) * dim;
            slice.copy_from_slice(&heads[base..base + dim]);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_causal_attention_reuses_history() {
        let q = [0.; 8];
        let k = [0.; 4];
        let v = [1., 2., 3., 4.];
        let prompt = attention(&q, &k, &v, 4, 2, true).unwrap();
        assert_eq!(prompt, [1., 2., 1., 2., 2., 3., 2., 3.]);
        let next = attention(&q[4..], &k, &v, 4, 2, true).unwrap();
        assert_eq!(next, prompt[4..]);
    }

    #[test]
    fn encoder_attention_sees_both_directions() {
        let result = attention(&[0.; 4], &[0.; 4], &[1., 2., 3., 4.], 2, 2, false).unwrap();
        assert_eq!(result, [2., 3., 2., 3.]);
    }
}
