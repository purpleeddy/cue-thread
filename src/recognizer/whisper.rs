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
        self.decode_window(audio)?.ok_or(DECODE_ERROR)
    }

    fn preview(&mut self, audio: &[f32], _: &mut ()) -> Result<Option<String>> {
        self.decode_window(audio)
    }
}

impl Whisper {
    fn decode_window(&mut self, audio: &[f32]) -> Result<Option<String>> {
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
        window_text(&out)
    }
}

fn window_text(out: &[u8]) -> Result<Option<String>> {
    let result = CStr::from_bytes_until_nul(out).map_err(|_| DECODE_ERROR)?;
    match result.to_str() {
        Ok(text) => Ok(Some(text.trim().to_owned())),
        // A provisional token sequence can stop partway through a UTF-8
        // character. Its prefix can also contain a repetition loop. Wait
        // for the next full window instead of publishing a partial string.
        Err(error) if error.error_len().is_none() => Ok(None),
        Err(_) => {
            // Byte-token models can also emit an orphan inside otherwise
            // readable speech. Retain the visible replacement character
            // used by Qwen, but only for one isolated interior fragment.
            let text = result.to_string_lossy();
            let (before, after) = text
                .split_once(char::REPLACEMENT_CHARACTER)
                .ok_or(DECODE_ERROR)?;
            if after.contains(char::REPLACEMENT_CHARACTER)
                || !before.chars().any(char::is_alphanumeric)
                || !after.chars().any(char::is_alphanumeric)
            {
                return Err(DECODE_ERROR);
            }
            Ok(Some(text.trim().to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_incomplete_trailing_utf8_can_defer_a_preview() {
        assert_eq!(window_text(b" good \0").unwrap().as_deref(), Some("good"));
        assert_eq!(window_text(b"\0").unwrap().as_deref(), Some(""));
        assert_eq!(window_text(b" prefix\xe5\xa6\0"), Ok(None));
        assert_eq!(window_text(b" prefix\xe5\xa6!\0"), Err(DECODE_ERROR));
        assert_eq!(window_text(b"\xff\0"), Err(DECODE_ERROR));
        assert_eq!(window_text(b"no terminator"), Err(DECODE_ERROR));
    }

    #[test]
    fn one_interior_fragment_is_visible_but_corrupt_output_fails_closed() {
        let mut bytes = " 수면".as_bytes().to_vec();
        bytes.push(0xeb);
        bytes.extend_from_slice("期間 동안\0".as_bytes());
        assert_eq!(
            window_text(&bytes).unwrap().as_deref(),
            Some("수면\u{fffd}期間 동안")
        );
        assert_eq!(
            window_text(b"a\xe5\xa6b\0").unwrap().as_deref(),
            Some("a\u{fffd}b")
        );
        for invalid in [
            b"\xffhello\0".as_slice(),
            b"word\xff\0",
            b"a\xffb\xffc\0",
            b"!\xff?\0",
        ] {
            assert_eq!(window_text(invalid), Err(DECODE_ERROR));
        }
    }
}
