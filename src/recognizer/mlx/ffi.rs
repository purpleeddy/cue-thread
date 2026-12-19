//! Minimal MLX-C 0.6.0 ABI. The library is pinned and shipped with the app.
//! Handles represent one C++ wrapper each. Only tensor.rs owns raw handles.
use crate::recognizer::{LOAD_ERROR, Result};
use std::{
    ffi::{c_char, c_void},
    ptr,
    sync::OnceLock,
};

#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct Handle(pub *mut c_void);
pub(super) const EMPTY: Handle = Handle(ptr::null_mut());
#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct Optional<T> {
    value: T,
    present: bool,
}

impl<T> Optional<T> {
    pub(super) fn new(value: T) -> Self {
        Self {
            value,
            present: true,
        }
    }
}

// mlx_dtype (array.h)
pub(super) const U32: i32 = 3;
pub(super) const I32: i32 = 7;
pub(super) const F16: i32 = 9;
pub(super) const F32: i32 = 10;
pub(super) const BF16: i32 = 12;

type ErrorHandler = unsafe extern "C" fn(*const c_char, *mut c_void);
type Destructor = unsafe extern "C" fn(*mut c_void);
type Op = unsafe extern "C" fn(*mut Handle, Handle, Handle) -> i32;
type Binary = unsafe extern "C" fn(*mut Handle, Handle, Handle, Handle) -> i32;

// Keep the library loaded for the worker's lifetime. MLX owns asynchronous
// queues and process-global device state. Never unload it under either one.
macro_rules! bindings {
    ($($name:ident: $kind:ty),+ $(,)?) => {
        pub(super) struct Api {
            $(pub(super) $name:$kind,)+
            _library:libloading::Library,
        }
        impl Api {
            fn open()->Result<Self>{
                let library=crate::runtime_process::native_library("ct_mlx").map_err(|_|LOAD_ERROR)?;
                // SAFETY: Symbols use the exact C declarations in mlx/c/{array,
                // ops,fast,stream,vector,metal,memory,transforms,error}.h.
                let api=unsafe{Self{
                    $($name:*library.get::<$kind>(concat!("mlx_",stringify!($name),"\0").as_bytes())
                        .map_err(|_|LOAD_ERROR)?,)+
                    _library:library,
                }};
                // SAFETY: Callback is static and has no associated user data.
                unsafe{(api.set_error_handler)(on_error,ptr::null_mut(),None)};
                Ok(api)
            }
        }
    };
}

// MLX's default handler terminates the process. All operations here return
// status codes instead. Never log file paths, native errors or user input.
unsafe extern "C" fn on_error(_message: *const c_char, _data: *mut c_void) {}

bindings! {
    set_error_handler:unsafe extern "C" fn(ErrorHandler,*mut c_void,Option<Destructor>),
    metal_is_available:unsafe extern "C" fn(*mut bool)->i32,
    default_gpu_stream_new:unsafe extern "C" fn()->Handle,
    stream_free:unsafe extern "C" fn(Handle)->i32,
    set_cache_limit:unsafe extern "C" fn(*mut usize,usize)->i32,
    array_new_data:unsafe extern "C" fn(*const c_void,*const i32,i32,i32)->Handle,
    array_new_data_managed_payload:unsafe extern "C" fn(*mut c_void,*const i32,i32,i32,*mut c_void,Destructor)->Handle,
    array_free:unsafe extern "C" fn(Handle)->i32,
    array_set:unsafe extern "C" fn(*mut Handle,Handle)->i32,
    array_eval:unsafe extern "C" fn(Handle)->i32,
    array_item_uint32:unsafe extern "C" fn(*mut u32,Handle)->i32,
    vector_array_new_data:unsafe extern "C" fn(*const Handle,usize)->Handle,
    vector_array_free:unsafe extern "C" fn(Handle)->i32,
    eval:unsafe extern "C" fn(Handle)->i32,
    async_eval:unsafe extern "C" fn(Handle)->i32,
    astype:unsafe extern "C" fn(*mut Handle,Handle,i32,Handle)->i32,
    argmax:unsafe extern "C" fn(*mut Handle,Handle,bool,Handle)->i32,
    argmax_axis:unsafe extern "C" fn(*mut Handle,Handle,i32,bool,Handle)->i32,
    reshape:unsafe extern "C" fn(*mut Handle,Handle,*const i32,usize,Handle)->i32,
    transpose_axes:unsafe extern "C" fn(*mut Handle,Handle,*const i32,usize,Handle)->i32,
    slice:unsafe extern "C" fn(*mut Handle,Handle,*const i32,usize,*const i32,usize,*const i32,usize,Handle)->i32,
    take_axis:unsafe extern "C" fn(*mut Handle,Handle,Handle,i32,Handle)->i32,
    concatenate_axis:unsafe extern "C" fn(*mut Handle,Handle,i32,Handle)->i32,
    conv2d:unsafe extern "C" fn(*mut Handle,Handle,Handle,i32,i32,i32,i32,i32,i32,i32,Handle)->i32,
    add:Binary,
    multiply:Binary,
    matmul:Binary,
    addmm:unsafe extern "C" fn(*mut Handle,Handle,Handle,Handle,f32,f32,Handle)->i32,
    clip:unsafe extern "C" fn(*mut Handle,Handle,Handle,Handle,Handle)->i32,
    erf:Op,
    sigmoid:Op,
    fast_layer_norm:unsafe extern "C" fn(*mut Handle,Handle,Handle,Handle,f32,Handle)->i32,
    fast_rms_norm:unsafe extern "C" fn(*mut Handle,Handle,Handle,f32,Handle)->i32,
    fast_rope:unsafe extern "C" fn(*mut Handle,Handle,i32,bool,Optional<f32>,f32,i32,Handle,Handle)->i32,
    fast_scaled_dot_product_attention:unsafe extern "C" fn(*mut Handle,Handle,Handle,Handle,f32,*const c_char,Handle,Handle,Handle)->i32,
    dequantize:unsafe extern "C" fn(*mut Handle,Handle,Handle,Handle,Optional<i32>,Optional<i32>,*const c_char,Handle,Optional<i32>,Handle)->i32,
    quantized_matmul:unsafe extern "C" fn(*mut Handle,Handle,Handle,Handle,Handle,bool,Optional<i32>,Optional<i32>,*const c_char,Handle)->i32,
}

pub(super) fn api() -> Result<&'static Api> {
    static API: OnceLock<Result<Api>> = OnceLock::new();
    API.get_or_init(Api::open).as_ref().map_err(|e| *e)
}
