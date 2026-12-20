//! The three fixed functions in support/whisper/bridge.cpp are the sole ABI
//! boundary. The native library and context never leave the recognition worker.
use super::{DECODE_ERROR, INPUT_ERROR, LOAD_ERROR, MAX_SAMPLES, Result, windowed::Decoder};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    path::Path,
    ptr::NonNull,
};

type Load = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type Decode = unsafe extern "C" fn(
    *mut c_void,
    *const f32,
    c_int,
    *const c_char,
    *mut c_char,
    c_int,
) -> c_int;
type Free = unsafe extern "C" fn(*mut c_void);

struct Api {
    load: Load,
    decode: Decode,
    free: Free,
    _library: libloading::Library,
}

impl Api {
    fn open() -> Result<Self> {
        let lib = crate::runtime_process::native_library("ct_whisper").map_err(|_| LOAD_ERROR)?;
        // SAFETY: All signatures match the pinned C ABI. The owning handle
        // outlives every pointer and is never shared between workers.
        unsafe {
            Ok(Self {
                load: *lib.get::<Load>(b"ct_load\0").map_err(|_| LOAD_ERROR)?,
                decode: *lib.get::<Decode>(b"ct_decode\0").map_err(|_| LOAD_ERROR)?,
                free: *lib.get::<Free>(b"ct_free\0").map_err(|_| LOAD_ERROR)?,
                _library: lib,
            })
        }
    }
}

pub(super) fn available() -> bool {
    Api::open().is_ok()
}

pub(super) struct Whisper {
    api: Api,
    context: NonNull<c_void>,
    language: &'static CStr,
}
impl Whisper {
    pub(super) fn load(file: &Path, automatic: bool) -> Result<Self> {
        if !file.is_absolute() || file.is_symlink() || !file.is_file() {
            return Err(LOAD_ERROR);
        }
        let api = Api::open()?;
        let path = CString::new(file.to_str().ok_or(LOAD_ERROR)?).map_err(|_| LOAD_ERROR)?;
        // SAFETY: The path is NUL-terminated and remains valid through ct_load.
        let context = NonNull::new(unsafe { (api.load)(path.as_ptr()) }).ok_or(LOAD_ERROR)?;
        Ok(Self {
            api,
            context,
            language: if automatic {
                c"auto"
            } else if super::fixed_korean() {
                c"ko"
            } else {
                c"en"
            },
        })
    }
}

impl Drop for Whisper {
    fn drop(&mut self) {
        // SAFETY: Exclusive owner of this context, freed before unloading the library.
        unsafe { (self.api.free)(self.context.as_ptr()) };
    }
}

impl Decoder for Whisper {
    type State = ();

    fn decode(&mut self, audio: &[f32]) -> Result<String> {
        if audio.is_empty() || audio.len() > MAX_SAMPLES {
            return Err(INPUT_ERROR);
        }
        let mut out = [0u8; 16_001];
        // SAFETY: ct_decode is synchronous. Counts fit c_int and the native
        // bridge receives both buffer sizes, including the terminator byte.
        let code = unsafe {
            (self.api.decode)(
                self.context.as_ptr(),
                audio.as_ptr(),
                audio.len() as c_int,
                self.language.as_ptr(),
                out.as_mut_ptr().cast(),
                out.len() as c_int,
            )
        };
        if code != 0 {
            return Err(DECODE_ERROR);
        }
        CStr::from_bytes_until_nul(&out)
            .ok()
            .and_then(|s| s.to_str().ok())
            .map(|s| s.trim().to_owned())
            .ok_or(DECODE_ERROR)
    }
}
