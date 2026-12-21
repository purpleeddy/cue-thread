//! Each output column uses one contiguous checkpoint row. Never split
//! the inner product, so all additions remain inside RTen.
use super::linear;
use crate::{Result, weights::bf16};
use rayon::prelude::*;

// RTen uses a minimum of 128 columns per parallel block. An outer tile this
// wide requires only one internal column block regardless of thread count.
const TILE: usize = 128;
const MAX_GROUPS: usize = 8;

fn group_width(cols: usize, workers: usize) -> usize {
    TILE * cols.div_ceil(TILE).div_ceil(workers.min(MAX_GROUPS))
}

pub(super) fn tiled(words: &[[u8; 2]], width: usize, x: &[f32]) -> Result<Vec<f32>> {
    let steps = x.len() / width;
    let cols = words.len() / width;
    let group = group_width(cols, rayon::current_num_threads());
    let mut result = vec![0.; steps * cols];

    // Give each group disjoint, time-major destination slices. The number
    // of groups caps live expansion buffers even when a nested GEMM yields
    // to other Rayon work on this same pool.
    let mut destinations: Vec<_> = (0..cols.div_ceil(group))
        .map(|_| Vec::with_capacity(steps))
        .collect();
    for row in result.chunks_exact_mut(cols) {
        for (dest, subrow) in destinations.iter_mut().zip(row.chunks_mut(group)) {
            dest.push(subrow);
        }
    }
    words
        .par_chunks(group * width)
        .zip_eq(destinations)
        .try_for_each(|(weights, mut out)| -> Result<()> {
            let mut expanded = Vec::with_capacity(weights.len().min(TILE * width));
            for (index, panel) in weights.chunks(TILE * width).enumerate() {
                expanded.clear();
                expanded.extend(panel.iter().copied().map(bf16));
                let values = linear(x, width, &expanded, None)?;
                let n = panel.len() / width;
                let start = index * TILE;
                for (row, y) in out.iter_mut().zip(values.chunks_exact(n)) {
                    row[start..start + n].copy_from_slice(y);
                }
            }
            Ok(())
        })?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::{Projection, expand};
    use super::*;
    use rayon::ThreadPoolBuilder;

    #[test]
    fn tiled_prompt_matches_full_matrix_bitwise() {
        // Include tiny tails, a partial group, multiple depth blocks, row
        // counts across RTen's 64-row boundary and the catalog input widths.
        for jobs in [1, 2] {
            let pool = ThreadPoolBuilder::new().num_threads(jobs).build().unwrap();
            pool.install(|| {
                for (steps, width, cols) in [
                    (1, 32, 256),
                    (3, 32, 63),
                    (7, 128, 129),
                    (65, 96, 515),
                    (12, 1024, 1024),
                    (5, 2048, 384),
                    (3, 3072, 258),
                    (2, 6144, 256),
                ] {
                    let p = Projection::synthetic(width, cols, 723);
                    let x: Vec<_> = (0..steps * width)
                        .map(|i| ((i * 43) % 115) as f32 / 23. - 2.)
                        .collect();
                    let expected = linear(&x, width, &expand(&p.data), None).unwrap();
                    // Compare the prompt kernels directly. A one-token
                    // decoder step has its own 16-lane reduction order.
                    let actual = tiled(p.data.as_chunks::<2>().0, width, &x).unwrap();
                    assert_eq!(actual.len(), steps * cols);
                    for (index, (&a, &b)) in actual.iter().zip(&expected).enumerate() {
                        assert!(a.is_finite());
                        assert_eq!(
                            a.to_bits(),
                            b.to_bits(),
                            "threads={jobs} shape={steps}x{width}x{cols} index={index}"
                        );
                    }
                }
            });
        }
    }

    #[test]
    fn nested_parallelism_cannot_increase_the_panel_count() {
        for cols in [1, 127, 128, 129, 1024, 2048, 3072, 6144] {
            for workers in [1, 2, 3, 4, 6, 8, 16] {
                let group = group_width(cols, workers);
                assert!(group.is_multiple_of(TILE));
                assert!(cols.div_ceil(group) <= workers.min(MAX_GROUPS));
            }
        }
    }
}
