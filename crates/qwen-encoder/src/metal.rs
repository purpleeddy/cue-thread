//! Small MLX-C 0.6.0 interface for one affine quantization operation.
use super::Result;
use std::{
    ffi::{CStr, c_char, c_void},
    path::Path,
    ptr, slice,
};

#[repr(C)]
#[derive(Clone, Copy)]
struct Handle(*mut c_void);
const EMPTY: Handle = Handle(ptr::null_mut());
const U32: i32 = 3;
const BF16: i32 = 12;

#[repr(C)]
struct OptionalInt {
    value: i32,
    present: bool,
}

type Free = unsafe extern "C" fn(Handle) -> i32;
type Handler = unsafe extern "C" fn(*const c_char, *mut c_void);
type Destructor = unsafe extern "C" fn(*mut c_void);

// The default MLX-C error handler aborts. Check return codes instead so a
// failed conversion can close its files and discard its staging directory.
unsafe extern "C" fn on_error(_: *const c_char, _: *mut c_void) {}

macro_rules! bindings {
    ($($name:ident: $kind:ty),+ $(,)?) => {
        struct Api {
            $($name: $kind,)+
            _library: libloading::Library,
        }

        impl Api {
            fn open() -> Result<Self> {
                let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../target/native-resources/runtime");
                for file in ["ct_mlx.dylib", "libmlx.dylib", "mlx.metallib"] {
                    if root.is_symlink() || !root.join(file).symlink_metadata()
                        .is_ok_and(|metadata| metadata.is_file()) {
                        return Err("Stage the native MLX runtime in target/native-resources/runtime first".into());
                    }
                }
                // SAFETY: This command only loads the staged MLX-C library.
                // Signatures match mlx/c/{array,ops,error,metal,stream,version,
                // string,vector,transforms}.h. MLX retains global GPU queues,
                // so keep the library resident for the command's lifetime.
                unsafe {
                    let library = libloading::Library::new(root.join("ct_mlx.dylib"))?;
                    Ok(Self {
                        $($name: *library.get::<$kind>(
                            concat!("mlx_", stringify!($name), "\0").as_bytes())?,)+
                        _library: library,
                    })
                }
            }
        }
    }
}

bindings! {
    set_error_handler: unsafe extern "C" fn(Handler, *mut c_void, Option<Destructor>),
    metal_is_available: unsafe extern "C" fn(*mut bool) -> i32,
    default_gpu_stream_new: unsafe extern "C" fn() -> Handle,
    stream_free: Free,
    version: unsafe extern "C" fn(*mut Handle) -> i32,
    string_data: unsafe extern "C" fn(Handle) -> *const c_char,
    string_free: Free,
    array_new_data: unsafe extern "C" fn(*const c_void, *const i32, i32, i32) -> Handle,
    array_free: Free,
    array_dtype: unsafe extern "C" fn(Handle) -> i32,
    array_ndim: unsafe extern "C" fn(Handle) -> usize,
    array_dim: unsafe extern "C" fn(Handle, i32) -> i32,
    array_strides: unsafe extern "C" fn(Handle) -> *const usize,
    array_nbytes: unsafe extern "C" fn(Handle) -> usize,
    array_data_uint32: unsafe extern "C" fn(Handle) -> *const u32,
    array_data_bfloat16: unsafe extern "C" fn(Handle) -> *const u16,
    quantize: unsafe extern "C" fn(*mut Handle, Handle, OptionalInt, OptionalInt, *const c_char, Handle, Handle) -> i32,
    vector_array_size: unsafe extern "C" fn(Handle) -> usize,
    vector_array_get: unsafe extern "C" fn(*mut Handle, Handle, usize) -> i32,
    vector_array_free: Free,
    eval: unsafe extern "C" fn(Handle) -> i32,
}

struct Owned(Handle, Free);

impl Owned {
    fn checked(self, status: i32) -> Result<Self> {
        if status != 0 || self.0.0.is_null() {
            return Err("MLX operation failed".into());
        }
        Ok(self)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: Each Owned holds a distinct wrapper and the corresponding
            // destructor from the still-loaded library.
            unsafe { (self.1)(self.0) };
        }
    }
}

pub(super) struct Metal {
    api: &'static Api,
    stream: Owned,
    pub version: String,
}

impl Metal {
    pub fn open() -> Result<Self> {
        let api = Box::leak(Box::new(Api::open()?));
        // SAFETY: The error callback is static. All non-null handles are owned
        // until the stream and copied version string are no longer needed.
        unsafe {
            (api.set_error_handler)(on_error, ptr::null_mut(), None);
            let mut available = false;
            if (api.metal_is_available)(&mut available) != 0 || !available {
                return Err("MLX Metal is unavailable".into());
            }
            let stream = Owned((api.default_gpu_stream_new)(), api.stream_free).checked(0)?;
            let mut value = EMPTY;
            let status = (api.version)(&mut value);
            let value = Owned(value, api.string_free).checked(status)?;
            let data = (api.string_data)(value.0);
            if data.is_null() {
                return Err("Cannot read MLX version".into());
            }
            let version = CStr::from_ptr(data).to_str()?.to_owned();
            Ok(Self {
                api,
                stream,
                version,
            })
        }
    }

    pub fn quantize(&self, rows: usize, cols: usize, data: &[u8]) -> Result<[Vec<u8>; 3]> {
        let api = self.api;
        if rows == 0
            || cols == 0
            || !cols.is_multiple_of(64)
            || rows.checked_mul(cols).and_then(|n| n.checked_mul(2)) != Some(data.len())
        {
            return Err("Invalid BF16 acoustic matrix dimensions".into());
        }
        let shape = [i32::try_from(rows)?, i32::try_from(cols)?];
        let some = |value| OptionalInt {
            value,
            present: true,
        };
        // SAFETY: MLX copies the exact two-dimensional BF16 buffer. The stream,
        // input and vector remain alive through evaluation and the output copy.
        unsafe {
            let raw = (api.array_new_data)(data.as_ptr().cast(), shape.as_ptr(), 2, BF16);
            let input = Owned(raw, api.array_free).checked(0)?;
            let mut result = EMPTY;
            let status = (api.quantize)(
                &mut result,
                input.0,
                some(64),
                some(8),
                c"affine".as_ptr(),
                EMPTY,
                self.stream.0,
            );
            let result = Owned(result, api.vector_array_free).checked(status)?;
            if (api.vector_array_size)(result.0) != 3 || (api.eval)(result.0) != 0 {
                return Err("MLX failed to evaluate the affine weights".into());
            }
            Ok([
                self.copy(&result, 0, U32, rows, cols / 4)?,
                self.copy(&result, 1, BF16, rows, cols / 64)?,
                self.copy(&result, 2, BF16, rows, cols / 64)?,
            ])
        }
    }

    fn copy(
        &self,
        result: &Owned,
        index: usize,
        dtype: i32,
        rows: usize,
        cols: usize,
    ) -> Result<Vec<u8>> {
        let api = self.api;
        let length = rows * cols * if dtype == U32 { 4 } else { 2 };
        // SAFETY: The evaluated vector contains exactly three elements. Check
        // dtype, shape, strides and byte count before borrowing contiguous data.
        unsafe {
            let mut raw = EMPTY;
            let status = (api.vector_array_get)(&mut raw, result.0, index);
            let array = Owned(raw, api.array_free).checked(status)?;
            let raw = array.0;
            let strides = (api.array_strides)(raw);
            if (api.array_dtype)(raw) != dtype
                || (api.array_ndim)(raw) != 2
                || (api.array_dim)(raw, 0) != rows as i32
                || (api.array_dim)(raw, 1) != cols as i32
                || (api.array_nbytes)(raw) != length
                || strides.is_null()
                || slice::from_raw_parts(strides, 2) != [cols, 1]
            {
                return Err("Unexpected quantized tensor layout".into());
            }
            let data: *const u8 = if dtype == U32 {
                (api.array_data_uint32)(raw).cast()
            } else {
                (api.array_data_bfloat16)(raw).cast()
            };
            if data.is_null() {
                return Err("MLX returned an empty tensor".into());
            }
            Ok(slice::from_raw_parts(data, length).to_vec())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires the staged MLX runtime and Apple Silicon Metal"]
    fn affine_metal_round_trip() {
        let gpu = Metal::open().unwrap();
        let input: Vec<_> = (0..256).map(|i| (i as f32 - 128.) / 16.).collect();
        let bytes: Vec<_> = input
            .iter()
            .flat_map(|v| ((v.to_bits() >> 16) as u16).to_le_bytes())
            .collect();
        let [packed, scales, biases] = gpu.quantize(2, 128, &bytes).unwrap();
        let bf16 = |v: &[u8], i: usize| f32::from_le_bytes([0, 0, v[2 * i], v[2 * i + 1]]);
        for (i, value) in input.iter().enumerate() {
            let reconstructed = packed[i] as f32 * bf16(&scales, i / 64) + bf16(&biases, i / 64);
            assert!((reconstructed - value).abs() < 0.05);
        }
        assert!(gpu.quantize(4, 127, &bytes).is_err());
    }
}
