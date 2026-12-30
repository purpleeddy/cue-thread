//! The native library and context never leave the recognition worker.
mod recovery;
use recovery::looping_preview;

use super::{
    DECODE_ERROR, INPUT_ERROR, LOAD_ERROR, MAX_SAMPLES, Result,
    windowed::{Decoder, Preview},
};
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
type Retry = unsafe extern "C" fn(
    *mut c_void,
    *const f32,
    c_int,
    *const c_char,
    *mut c_char,
    c_int,
    c_int,
) -> c_int;
type Free = unsafe extern "C" fn(*mut c_void);

struct Api {
    load: Load,
    decode: Decode,
    preview: Decode,
    retry: Option<Retry>,
    free: Free,
    _library: libloading::Library,
}

impl Api {
    fn open() -> Result<Self> {
        let lib = crate::runtime_process::native_library("ct_whisper").map_err(|_| LOAD_ERROR)?;
        // SAFETY: All signatures match the pinned C ABI. The owning handle
        // outlives every pointer and is never shared between workers.
        unsafe {
            let decode = *lib.get::<Decode>(b"ct_decode\0").map_err(|_| LOAD_ERROR)?;
            Ok(Self {
                load: *lib.get::<Load>(b"ct_load\0").map_err(|_| LOAD_ERROR)?,
                decode,
                preview: lib.get::<Decode>(b"ct_preview\0").map_or(decode, |f| *f),
                retry: lib.get::<Retry>(b"ct_retry\0").ok().map(|f| *f),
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
    const FULL_WINDOW: bool = true;

    fn decode(&mut self, audio: &[f32]) -> Result<String> {
        match self.decode_window(audio, Pass::Final)? {
            Preview::Full(text) => Ok(text),
            _ => Err(DECODE_ERROR),
        }
    }

    fn preview(&mut self, audio: &[f32], _: &mut (), slow: bool) -> Result<Preview> {
        let draft = self.decode_window(audio, if slow { Pass::Compact } else { Pass::Draft })?;
        Ok(match draft {
            Preview::Full(text) if looping_preview(&text, audio.len()) => Preview::Deferred(text),
            Preview::Compact(text) if looping_preview(&text, audio.len()) => Preview::Pending,
            _ => draft,
        })
    }

    fn recover(&mut self, text: String, audio: &[f32]) -> String {
        // Draft uses the full encoder, rejects malformed text and never retries.
        recovery::retry(&text, audio, |adjusted| {
            self.decode_window(adjusted, Pass::Draft)
        })
        .unwrap_or(text)
    }
}

#[derive(Clone, Copy)]
enum Pass {
    Draft,
    Compact,
    Final,
}

impl Whisper {
    fn decode_window(&mut self, audio: &[f32], pass: Pass) -> Result<Preview> {
        if audio.is_empty() || audio.len() > MAX_SAMPLES {
            return Err(INPUT_ERROR);
        }
        // Older bridges also require a whole frame for reflective padding.
        if audio.len() < super::RATE / 10 {
            return Ok(Preview::Full(String::new()));
        }
        let mut out = [0u8; 16_001];
        let decode = if matches!(pass, Pass::Compact) {
            self.api.preview
        } else {
            self.api.decode
        };
        // SAFETY: Both functions are synchronous. Counts fit c_int and the native
        // bridge receives both buffer sizes, including the terminator byte.
        let code = unsafe {
            decode(
                self.context.as_ptr(),
                audio.as_ptr(),
                audio.len() as c_int,
                self.language.as_ptr(),
                out.as_mut_ptr().cast(),
                out.len() as c_int,
            )
        };
        let result = match code {
            0 => Preview::Full,
            1 if matches!(pass, Pass::Compact) => Preview::Compact,
            _ => return Err(DECODE_ERROR),
        };
        let Some(text) = window_text(&out, pass)? else {
            return Ok(Preview::Pending);
        };
        if !matches!(pass, Pass::Final) {
            return Ok(result(text));
        }
        if let Some(retry) = self.api.retry
            && let Some((before, after)) = repair_span(&text)
            && let Err(error) = std::str::from_utf8(&out)
        {
            // SAFETY: Same buffers and context as above, before any other decode.
            // The offset points into the previous result, including leading spaces.
            let code = unsafe {
                retry(
                    self.context.as_ptr(),
                    audio.as_ptr(),
                    audio.len() as c_int,
                    self.language.as_ptr(),
                    out.as_mut_ptr().cast(),
                    out.len() as c_int,
                    error.valid_up_to() as c_int,
                )
            };
            if code == 0
                && let Ok(Some(candidate)) = window_text(&out, Pass::Final)
                && local_repair(before, after, &candidate)
            {
                return Ok(result(candidate));
            }
            return Ok(result(text));
        }
        Ok(result(self.recover(text, audio)))
    }
}

fn hangul(c: char) -> bool {
    matches!(c, '가'..='힣')
}

// A stray Han token can follow a broken byte. Only retry between Hangul
// syllables so we cannot insert a magnitude next to a digit.
fn repair_span(text: &str) -> Option<(&str, &str)> {
    let (before, after) = text.split_once(char::REPLACEMENT_CHARACTER)?;
    let after = after
        .strip_prefix(|c| matches!(c, '\u{4e00}'..='\u{9fff}'))
        .unwrap_or(after);
    (before.ends_with(hangul) && after.starts_with(hangul)).then_some((before, after))
}

// Permit one syllable with an optional word boundary. Do not guess a
// spoken digit or magnitude, even when the whole amount is in Hangul.
fn local_repair(before: &str, after: &str, candidate: &str) -> bool {
    let Some(rest) = candidate.strip_prefix(before) else {
        return false;
    };
    let syllable = |c| hangul(c) && !"영공일이삼사오육칠팔구십백천만억조경점".contains(c);
    rest.strip_prefix(' ')
        .unwrap_or(rest)
        .strip_prefix(syllable)
        == Some(after)
}

fn window_text(out: &[u8], pass: Pass) -> Result<Option<String>> {
    let result = CStr::from_bytes_until_nul(out).map_err(|_| DECODE_ERROR)?;
    match result.to_str() {
        Ok(text) => Ok(Some(text.trim().to_owned())),
        // A provisional token sequence can break a character even before
        // punctuation. Keep all the audio for the next complete window.
        Err(_) if !matches!(pass, Pass::Final) => Ok(None),
        Err(error) if error.error_len().is_none() => Err(DECODE_ERROR),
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
    fn runaway_preview_requires_both_a_loop_and_excessive_text_for_the_audio() {
        let samples = 5 * super::super::RATE / 2;
        let draft = format!("Revenue rose to 2,406{}.", ",000".repeat(105));
        assert!(looping_preview(&draft, samples));
        assert!(!looping_preview(&draft, 10 * super::super::RATE));
        assert!(!looping_preview(
            "Revenue rose to 2,470,000,000 won.",
            samples
        ));
        assert!(!looping_preview(&"말".repeat(60), samples));
        let long = (0..100).map(|n| n.to_string()).collect::<String>();
        assert!(!looping_preview(&long, samples));
    }

    #[test]
    fn broken_byte_tokens_defer_only_terminated_previews() {
        for bytes in [
            b" API \xed\x95\0".as_slice(),
            b" API \xed\x95!\0",
            b"\xff\0",
            b"a\xffb\xffc\0",
        ] {
            assert_eq!(window_text(bytes, Pass::Draft), Ok(None));
            assert_eq!(window_text(bytes, Pass::Compact), Ok(None));
            assert_eq!(window_text(bytes, Pass::Final), Err(DECODE_ERROR));
        }
        for pass in [Pass::Draft, Pass::Compact, Pass::Final] {
            assert_eq!(window_text(b"no terminator", pass), Err(DECODE_ERROR));
        }
        assert_eq!(window_text(b"\0", Pass::Draft), Ok(Some(String::new())));
        assert_eq!(
            window_text(" API 확인!\0".as_bytes(), Pass::Final)
                .unwrap()
                .as_deref(),
            Some("API 확인!")
        );
    }

    #[test]
    fn a_retry_must_restore_one_syllable_without_revising_the_rest() {
        let (prefix, suffix) = repair_span("시�을 확인해요").unwrap();
        assert!(local_repair(prefix, suffix, "시간을 확인해요"));
        assert!(!local_repair("삼", "원", "삼억원"));
        assert!(!local_repair("삼십", "원", "삼십오원"));
        let (before, after) = repair_span("정상적인 수면�期간 동안 10분").unwrap();
        assert!(local_repair(before, after, "정상적인 수면 기간 동안 10분"));
        for changed in [
            "정상적인 수면비관 동안 10분",
            "정상적인 수면 기간 동안 11분",
            "정상적인 수면 시간은 10분",
            "정상적인 수면 기간 동안",
            "정상적인 수면 期間 동안 10분",
            "일반적인 수면 기간 동안 10분",
        ] {
            assert!(!local_repair(before, after, changed), "{changed}");
        }
    }

    #[test]
    fn a_retry_never_touches_digits_or_a_different_script_at_the_boundary() {
        for text in [
            "1�2",
            "3�원",
            "3�美元",
            "회의�3일",
            "회의�期3일",
            "a�b",
            "API �",
            "A�한",
            "한�A",
        ] {
            assert_eq!(repair_span(text), None, "{text}");
        }
    }

    #[test]
    fn one_interior_fragment_is_visible_but_corrupt_output_fails_closed() {
        let mut bytes = " 수면".as_bytes().to_vec();
        bytes.push(0xeb);
        bytes.extend_from_slice("期間 동안\0".as_bytes());
        assert_eq!(
            window_text(&bytes, Pass::Final).unwrap().as_deref(),
            Some("수면\u{fffd}期間 동안")
        );
        assert_eq!(
            window_text(b"a\xe5\xa6b\0", Pass::Final)
                .unwrap()
                .as_deref(),
            Some("a\u{fffd}b")
        );
        for invalid in [
            b"\xffhello\0".as_slice(),
            b"word\xff\0",
            b"a\xffb\xffc\0",
            b"!\xff?\0",
        ] {
            assert_eq!(window_text(invalid, Pass::Final), Err(DECODE_ERROR));
        }
    }
}
