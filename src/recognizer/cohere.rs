//! Apple Silicon lab worker for tools/model_lab/cohere_probe.c. The stock
//! sherpa library has the same version string but lacks this auto mode.
use super::{
    DECODE_ERROR, INPUT_ERROR, LOAD_ERROR, MAX_SAMPLES, Recognizer, Result,
    windowed::{Decoder, Windowed},
};
use crate::runtime_process;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    fs,
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const MODEL: [(&str, u64); 3] = [
    ("cohere-encoder.int8.onnx", 754_558_826),
    ("cohere-decoder.int8.onnx", 199_935_724),
    ("tokens.txt", 207_432),
];
const SDK: [&str; 2] = ["libsherpa-onnx-c-api.dylib", "libonnxruntime.dylib"];

// A mixed or incomplete directory must not fall through to another adapter.
pub(crate) fn candidate(root: &Path) -> bool {
    MODEL[..2]
        .iter()
        .any(|(name, _)| root.join(name).symlink_metadata().is_ok())
}

fn exact_directory(root: &Path, count: usize) -> bool {
    root.is_absolute()
        && root.canonicalize().is_ok_and(|p| p == root)
        && root
            .read_dir()
            .is_ok_and(|entries| entries.take(count + 1).count() == count)
}

fn regular(info: &fs::Metadata, size: u64) -> bool {
    info.is_file() && info.nlink() == 1 && info.len() == size
}

pub(super) fn checkpoint(root: &Path) -> bool {
    exact_directory(root, MODEL.len())
        && MODEL.iter().all(|&(name, size)| {
            root.join(name)
                .symlink_metadata()
                .is_ok_and(|m| regular(&m, size))
        })
}

fn verify(path: &Path, size: u64, pin: &Value) -> Result<()> {
    let expected = pin.as_str().ok_or(LOAD_ERROR)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| LOAD_ERROR)?;
    if !regular(&file.metadata().map_err(|_| LOAD_ERROR)?, size) {
        return Err(LOAD_ERROR);
    }
    let mut sha = Sha256::new();
    let count = io::copy(&mut file.take(size + 1), &mut sha).map_err(|_| LOAD_ERROR)?;
    if count != size || format!("{:x}", sha.finalize()) != expected {
        return Err(LOAD_ERROR);
    }
    Ok(())
}

type Raw = *const c_void;
type Str = *const c_char;
struct Api {
    create: unsafe extern "C" fn(Str, Str, Str, c_int) -> Raw,
    decode: unsafe extern "C" fn(Raw, *const f32, c_int, *mut c_char, usize) -> c_int,
    release: unsafe extern "C" fn(Raw),
    _library: libloading::Library,
}

impl Api {
    fn load() -> Result<Self> {
        let base = runtime_process::resources().ok_or(LOAD_ERROR)?;
        let sdk = base.join("runtime/cohere-sdk");
        if !exact_directory(&sdk, SDK.len()) {
            return Err(LOAD_ERROR);
        }
        let pins: Value =
            serde_json::from_str(include_str!("../../tools/model_lab/cohere_sdk.json"))
                .map_err(|_| LOAD_ERROR)?;
        for name in SDK {
            let entry = &pins["files"][name];
            verify(
                &sdk.join(name),
                entry["size"].as_u64().ok_or(LOAD_ERROR)?,
                &entry["sha256"],
            )?;
        }
        let lib = runtime_process::native_library("ct_cohere_lab").map_err(|_| LOAD_ERROR)?;
        // SAFETY: The three signatures match the packaged C shim. The owning
        // library stays live through the last call to probe_release.
        unsafe {
            Ok(Self {
                create: *lib.get(b"probe_create\0").map_err(|_| LOAD_ERROR)?,
                decode: *lib.get(b"probe_decode\0").map_err(|_| LOAD_ERROR)?,
                release: *lib.get(b"probe_release\0").map_err(|_| LOAD_ERROR)?,
                _library: lib,
            })
        }
    }
}

pub(super) fn available(root: &Path) -> bool {
    checkpoint(root) && Api::load().is_ok()
}

struct Model {
    api: Api,
    raw: Raw,
    _paths: [CString; 3],
}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: This model owns the single non-null handle from probe_create.
        unsafe { (self.api.release)(self.raw) }
    }
}

pub(super) fn open(root: &Path) -> Result<Box<dyn Recognizer>> {
    if !checkpoint(root) {
        return Err(LOAD_ERROR);
    }
    let pins: Value = serde_json::from_str(include_str!("../../tools/model_lab/pool.json"))
        .map_err(|_| LOAD_ERROR)?;
    let files = &pins["candidates"]["cohere2nano"]["files"];
    let mut paths = std::array::from_fn(|_| CString::default());
    for (dest, (name, size)) in paths.iter_mut().zip(MODEL) {
        let path = root.join(name);
        verify(&path, size, &files[name])?;
        *dest = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| LOAD_ERROR)?;
    }
    let api = Api::load()?;
    // SAFETY: The three verified paths remain NUL-terminated and live for
    // the lifetime of this recognizer. Match the two-thread offline screen.
    let raw = unsafe { (api.create)(paths[0].as_ptr(), paths[1].as_ptr(), paths[2].as_ptr(), 2) };
    if raw.is_null() {
        return Err(LOAD_ERROR);
    }
    Ok(Box::new(Windowed::new(Model {
        api,
        raw,
        _paths: paths,
    })))
}

impl Decoder for Model {
    type State = ();
    const FULL_WINDOW: bool = true;

    fn decode(&mut self, audio: &[f32]) -> Result<String> {
        if !(1..=MAX_SAMPLES).contains(&audio.len()) {
            return Err(INPUT_ERROR);
        }
        let mut out = vec![0xff; 16_001];
        // SAFETY: Synchronous call with a bounded mono input and an exclusive
        // output buffer. probe_decode checks capacity including the terminator.
        let status = unsafe {
            (self.api.decode)(
                self.raw,
                audio.as_ptr(),
                audio.len() as c_int,
                out.as_mut_ptr().cast(),
                out.len(),
            )
        };
        if status != 0 {
            return Err(DECODE_ERROR);
        }
        CStr::from_bytes_until_nul(&out)
            .ok()
            .and_then(|text| text.to_str().ok())
            .map(str::to_owned)
            .ok_or(DECODE_ERROR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn explicit_lab_checkpoint_cannot_shadow_normal_asr_or_force_a_language() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for (name, bytes) in MODEL {
            fs::File::create(root.join(name))
                .unwrap()
                .set_len(bytes)
                .unwrap();
        }
        assert!(crate::recognizer::is_checkpoint(&root));
        assert!(!crate::recognizer::available(&root, true));
        let mut models = crate::models::Models::new()
            .with_asr_evaluation_model(Some(&root))
            .unwrap();
        assert_eq!(models.asr_name(), "Cohere Transcribe 2.0 Nano");
        assert!(
            models
                .stream_start_for(0)
                .unwrap_err()
                .contains("--recognition auto")
        );
        models.set_bilingual_recognition(true);
        models.set_korean_recognition(true);
        assert!(
            models
                .stream_start_for(1)
                .unwrap_err()
                .contains("--recognition auto")
        );

        for extra in ["model.bin", "config.json", "extra"] {
            fs::write(root.join(extra), []).unwrap();
            assert!(!crate::recognizer::is_checkpoint(&root));
            fs::remove_file(root.join(extra)).unwrap();
        }
        fs::remove_file(root.join("tokens.txt")).unwrap();
        assert!(!crate::recognizer::is_checkpoint(&root));
    }

    #[test]
    fn pins_reject_wrong_length_same_size_substitution_and_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("file");
        let pin = Value::String(format!("{:x}", Sha256::digest(b"abc")));
        fs::write(&path, b"abz").unwrap();
        assert_eq!(verify(&path, 3, &pin), Err(LOAD_ERROR));
        fs::write(&path, b"abc").unwrap();
        assert!(verify(&path, 3, &pin).is_ok());
        assert!(verify(&path, 2, &pin).is_err());
        assert!(verify(&path, 4, &pin).is_err());
        let alias = root.join("alias");
        symlink(&path, &alias).unwrap();
        assert!(verify(&alias, 3, &pin).is_err());
        fs::remove_file(&alias).unwrap();
        fs::hard_link(&path, &alias).unwrap();
        assert!(verify(&path, 3, &pin).is_err());
        let link = root.join("redirect");
        symlink(&root, &link).unwrap();
        assert!(exact_directory(&root, 3));
        assert!(!exact_directory(&link, 3));
    }
}
