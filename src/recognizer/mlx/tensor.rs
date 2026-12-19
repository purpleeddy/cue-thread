//! Small RAII boundary over the app-bundled MLX stream. Array operations are
//! lazy, stay on one thread and return a checked, independently owned handle.
use super::ffi::{self, Api, BF16, EMPTY, F16, F32, Handle, I32, Optional, U32};
use crate::recognizer::{DECODE_ERROR, LOAD_ERROR, Result};
use cue_qwen_core::Dtype;
use std::{ffi::c_void, rc::Rc};

struct Stream {
    api: &'static Api,
    raw: Handle,
}
impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: The last owner frees this stream exactly once.
        unsafe { (self.api.stream_free)(self.raw) };
    }
}

#[derive(Clone)]
pub(super) struct Gpu(Rc<Stream>);

fn status(code: i32) -> Result<()> {
    if code == 0 { Ok(()) } else { Err(DECODE_ERROR) }
}

fn checked_size(shape: &[i32], width: usize) -> Option<usize> {
    shape
        .iter()
        .try_fold(width, |n, &d| n.checked_mul(usize::try_from(d).ok()?))
}

unsafe extern "C" fn release_weight(payload: *mut c_void) {
    // SAFETY: Only managed_weight passes this callback. The MLX storage
    // deleter runs once when the last reference (including GPU work) ends.
    unsafe { drop(Box::from_raw(payload.cast::<Vec<u8>>())) };
}

impl Gpu {
    pub(super) fn open() -> Result<Self> {
        let api = ffi::api()?;
        let mut available = false;
        let mut old = 0;
        // SAFETY: Both output pointers are initialized stack variables.
        let raw = unsafe {
            if (api.metal_is_available)(&mut available) != 0
                || !available
                || (api.set_cache_limit)(&mut old, 128 << 20) != 0
            {
                return Err(LOAD_ERROR);
            }
            (api.default_gpu_stream_new)()
        };
        if raw.0.is_null() {
            return Err(LOAD_ERROR);
        }
        Ok(Self(Rc::new(Stream { raw, api })))
    }

    fn owned(&self, raw: Handle) -> Result<Array> {
        if raw.0.is_null() {
            return Err(DECODE_ERROR);
        }
        Ok(Array {
            gpu: self.clone(),
            raw,
        })
    }

    fn upload<T>(&self, data: &[T], shape: &[i32], dtype: i32) -> Result<Array> {
        let width = match dtype {
            U32 | I32 | F32 => 4,
            F16 | BF16 => 2,
            _ => return Err(LOAD_ERROR),
        };
        if data.is_empty()
            || shape.len() > 4
            || checked_size(shape, width) != Some(std::mem::size_of_val(data))
            || !(data.as_ptr() as usize).is_multiple_of(width)
        {
            return Err(LOAD_ERROR);
        }
        // SAFETY: Internal callers provide only plain numeric data. Checked
        // rank, byte count and alignment. MLX copies it before returning.
        let raw = unsafe {
            (self.0.api.array_new_data)(
                data.as_ptr().cast::<c_void>(),
                shape.as_ptr(),
                shape.len() as i32,
                dtype,
            )
        };
        self.owned(raw)
    }
    // The packed embedding alone occupies hundreds of MiB. Let MLX use
    // the loader's allocation directly when it covers entire VM pages.
    fn managed_weight(&self, shape: &[i32], mut bytes: Vec<u8>) -> Result<Array> {
        if shape.len() != 2 || checked_size(shape, 4) != Some(bytes.len()) {
            return Err(LOAD_ERROR);
        }
        // SAFETY: sysconf reads a numeric page size and retains no references.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if page <= 0
            || !bytes.len().is_multiple_of(page as usize)
            || !(bytes.as_ptr() as usize).is_multiple_of(page as usize)
        {
            return self.upload(&bytes, shape, U32);
        }
        let data = bytes.as_mut_ptr().cast();
        let payload = Box::into_raw(Box::new(bytes)).cast();
        // SAFETY: The checked matrix is page aligned. Moving the Vec into
        // the box leaves its allocation in place. From here the callback is
        // the sole owner, even if MLX copies synchronously. A null handle
        // fails startup and exits this worker, without a second free.
        let raw = unsafe {
            (self.0.api.array_new_data_managed_payload)(
                data,
                shape.as_ptr(),
                2,
                U32,
                payload,
                release_weight,
            )
        };
        self.owned(raw)
    }

    pub(super) fn weight(&self, shape: &[i32], kind: Dtype, bytes: Vec<u8>) -> Result<Array> {
        const LARGE_MATRIX: usize = 64 << 20;
        if kind == Dtype::U32 && bytes.len() >= LARGE_MATRIX && shape.len() == 2 {
            return self.managed_weight(shape, bytes);
        }
        let kind = match kind {
            Dtype::U32 => U32,
            Dtype::BF16 => BF16,
            Dtype::F16 => F16,
            Dtype::F32 => F32,
            _ => return Err(LOAD_ERROR),
        };
        let data = self.upload(&bytes, shape, kind)?;
        if kind == U32 || kind == F16 {
            return Ok(data);
        }
        data.half()
    }

    pub(super) fn floats(&self, samples: &[f32], shape: &[i32]) -> Result<Array> {
        self.upload(samples, shape, F32)?.half()
    }
    pub(super) fn ids(&self, ids: &[i32]) -> Result<Array> {
        self.upload(ids, &[ids.len() as i32], I32)
    }
}

pub(super) struct Array {
    gpu: Gpu,
    raw: Handle,
}
impl Drop for Array {
    fn drop(&mut self) {
        // SAFETY: Only the Rust owner frees this wrapper. MLX retains any
        // referenced buffers for the lifetime of the computation graph.
        unsafe { (self.api().array_free)(self.raw) };
    }
}

// All operands are live MLX arrays, the last argument is their device
// stream. The only extra pointers are to borrowed slices and static C strings.
macro_rules! op{
    ($this:expr,$func:ident,$($arg:expr),+ $(,)?)=>{{
        let mut result=EMPTY;
        // SAFETY: MLX sets an initially null out-parameter. All shape slices
        // and scalar arguments remain valid for the duration of this call.
        let code=unsafe{($this.api().$func)(&mut result,$($arg,)+$this.gpu.0.raw)};
        status(code)?;
        $this.gpu.owned(result)
    }};
}

impl Array {
    fn api(&self) -> &'static Api {
        self.gpu.0.api
    }

    pub(super) fn share(&self) -> Result<Self> {
        let mut raw = EMPTY;
        // SAFETY: MLX creates a distinct reference to the existing array.
        status(unsafe { (self.api().array_set)(&mut raw, self.raw) })?;
        self.gpu.owned(raw)
    }
    pub(super) fn eval(&self) -> Result<()> {
        // SAFETY: This array and its stream outlive evaluation.
        status(unsafe { (self.api().array_eval)(self.raw) })
    }
    pub(super) fn token(&self) -> Result<usize> {
        self.eval()?;
        let mut id = 0;
        // SAFETY: MLX checks that the result is a single u32.
        status(unsafe { (self.api().array_item_uint32)(&mut id, self.raw) })?;
        Ok(id as usize)
    }

    fn with_vector<T>(items: &[&Array], f: impl FnOnce(&Array, Handle) -> Result<T>) -> Result<T> {
        let first = *items.first().ok_or(DECODE_ERROR)?;
        let values: Vec<_> = items.iter().map(|t| t.raw).collect();
        // SAFETY: All handles remain owned for this call. The temporary MLX
        // vector holds its own references and is freed after f on both paths.
        let vector = unsafe { (first.api().vector_array_new_data)(values.as_ptr(), values.len()) };
        if vector.0.is_null() {
            return Err(DECODE_ERROR);
        }
        let result = f(first, vector);
        // SAFETY: vector is the sole non-null owned result from the call above.
        unsafe { (first.api().vector_array_free)(vector) };
        result
    }

    pub(super) fn evaluate(items: &[&Array]) -> Result<()> {
        Self::with_vector(items, |a, v| {
            // SAFETY: The vector remains live until MLX finishes evaluation.
            status(unsafe { (a.api().eval)(v) })
        })
    }

    pub(super) fn submit(&self) -> Result<()> {
        Self::with_vector(&[self], |a, v| {
            // SAFETY: The MLX queue retains any objects used asynchronously.
            status(unsafe { (a.api().async_eval)(v) })
        })
    }

    pub(super) fn concat(items: &[&Array], axis: i32) -> Result<Self> {
        Self::with_vector(items, |a, v| op!(a, concatenate_axis, v, axis))
    }
    fn half(&self) -> Result<Self> {
        op!(self, astype, self.raw, F16)
    }
    pub(super) fn reshape(&self, dims: &[i32]) -> Result<Self> {
        op!(self, reshape, self.raw, dims.as_ptr(), dims.len())
    }
    pub(super) fn transpose(&self, axes: &[i32]) -> Result<Self> {
        op!(self, transpose_axes, self.raw, axes.as_ptr(), axes.len())
    }
    pub(super) fn slice<const N: usize>(&self, start: [i32; N], end: [i32; N]) -> Result<Self> {
        let steps = [1; N];
        op!(
            self,
            slice,
            self.raw,
            start.as_ptr(),
            N,
            end.as_ptr(),
            N,
            steps.as_ptr(),
            N
        )
    }
    pub(super) fn gather(&self, indices: &Self) -> Result<Self> {
        op!(self, take_axis, self.raw, indices.raw, 0)
    }
    pub(super) fn add(&self, rhs: &Self) -> Result<Self> {
        op!(self, add, self.raw, rhs.raw)
    }
    pub(super) fn mul(&self, rhs: &Self) -> Result<Self> {
        op!(self, multiply, self.raw, rhs.raw)
    }
    pub(super) fn erf(&self) -> Result<Self> {
        op!(self, erf, self.raw)
    }
    pub(super) fn silu(&self) -> Result<Self> {
        self.mul(&op!(self, sigmoid, self.raw)?)
    }
    pub(super) fn clip(&self, min: &Self, max: &Self) -> Result<Self> {
        op!(self, clip, self.raw, min.raw, max.raw)
    }
    pub(super) fn argmax(&self) -> Result<Self> {
        op!(self, argmax, self.raw, false)
    }
    pub(super) fn argmax_rows(&self) -> Result<Self> {
        op!(self, argmax_axis, self.raw, 1, false)
    }
    pub(super) fn conv(&self, w: &Self) -> Result<Self> {
        op!(self, conv2d, self.raw, w.raw, 2, 2, 1, 1, 1, 1, 1)
    }
    pub(super) fn matmul(&self, w: &Self) -> Result<Self> {
        op!(self, matmul, self.raw, w.raw)
    }
    pub(super) fn affine(&self, w: &Self, b: &Self) -> Result<Self> {
        op!(self, addmm, b.raw, self.raw, w.raw, 1., 1.)
    }
    pub(super) fn layer_norm(&self, w: &Self, b: &Self) -> Result<Self> {
        op!(self, fast_layer_norm, self.raw, w.raw, b.raw, 1e-5)
    }
    pub(super) fn rms(&self, w: &Self, eps: f32) -> Result<Self> {
        op!(self, fast_rms_norm, self.raw, w.raw, eps)
    }
    pub(super) fn rope(&self, offset: i32) -> Result<Self> {
        op!(
            self,
            fast_rope,
            self.raw,
            128,
            false,
            Optional::new(1_000_000.),
            1.,
            offset,
            EMPTY
        )
    }
    pub(super) fn attention(&self, k: &Self, v: &Self, head: i32, causal: bool) -> Result<Self> {
        let mode = if causal { c"causal" } else { c"" };
        let scale = 1. / (head as f32).sqrt();
        op!(
            self,
            fast_scaled_dot_product_attention,
            self.raw,
            k.raw,
            v.raw,
            scale,
            mode.as_ptr(),
            EMPTY,
            EMPTY
        )
    }
    pub(super) fn quantized(&self, w: &Self, scale: &Self, bias: &Self, bits: i32) -> Result<Self> {
        op!(
            self,
            quantized_matmul,
            self.raw,
            w.raw,
            scale.raw,
            bias.raw,
            true,
            Optional::new(64),
            Optional::new(bits),
            c"affine".as_ptr()
        )
    }
    pub(super) fn unpack(&self, scale: &Self, bias: &Self, bits: i32) -> Result<Self> {
        op!(
            self,
            dequantize,
            self.raw,
            scale.raw,
            bias.raw,
            Optional::new(64),
            Optional::new(bits),
            c"affine".as_ptr(),
            EMPTY,
            Optional::new(F16)
        )
    }
}
