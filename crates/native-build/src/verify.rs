//! Probe only the staged resources, without loading any model.
use crate::{REV, SERVER};
use anyhow::{Context, Result, ensure};
use libloading::Library;
use std::{
    env,
    ffi::{CStr, c_char},
    path::Path,
    process::{Command, Stdio},
};

pub(super) fn resources(dir: &Path) -> Result<()> {
    let server = dir.join(SERVER);
    let runtime = dir.join("runtime");
    #[cfg(target_os = "macos")]
    {
        inspect(&server)?;
        for entry in std::fs::read_dir(&runtime)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "dylib") {
                inspect(&path)?;
            }
        }
    }
    let mut cmd = Command::new(&server);
    for (key, _) in env::vars_os() {
        if ["LLAMA_", "GGML_", "AIP_"].iter().any(|prefix| {
            key.to_string_lossy()
                .to_ascii_uppercase()
                .starts_with(prefix)
        }) {
            cmd.env_remove(key);
        }
    }
    let version = cmd
        .current_dir(dir)
        .arg("--version")
        .stdin(Stdio::null())
        .output()?;
    ensure!(
        version.status.success()
            && [&version.stdout, &version.stderr]
                .iter()
                .any(|s| s.windows(7).any(|w| w == &REV.as_bytes()[..7])),
        "Unexpected llama-server version"
    );

    let _whisper = probe(
        &runtime,
        "ct_whisper",
        &["ct_load", "ct_decode", "ct_preview", "ct_retry", "ct_free"],
    )?;
    #[cfg(target_os = "macos")]
    let _mlx = probe(
        &runtime,
        "ct_mlx",
        &[
            "mlx_set_error_handler",
            "mlx_metal_is_available",
            "mlx_fast_scaled_dot_product_attention",
        ],
    )?;
    let sherpa = probe(
        &runtime,
        if cfg!(windows) {
            "sherpa-onnx-c-api"
        } else {
            "libsherpa-onnx-c-api"
        },
        &[
            "SherpaOnnxCreateVoiceActivityDetector",
            "SherpaOnnxCreateSpeakerEmbeddingExtractor",
            "SherpaOnnxOfflineSpeakerDiarizationProcess",
        ],
    )?;
    // SAFETY: The pinned C API returns a static, NUL-terminated version.
    unsafe {
        let version =
            sherpa.get::<unsafe extern "C" fn() -> *const c_char>(b"SherpaOnnxGetVersionStr\0")?();
        ensure!(
            !version.is_null()
                && matches!(CStr::from_ptr(version).to_bytes(), b"2.0.4" | b"v2.0.4"),
            "Unexpected sherpa-onnx version"
        );
    }
    Ok(())
}

fn probe(runtime: &Path, stem: &str, names: &[&str]) -> Result<Library> {
    let path = runtime
        .join(stem)
        .with_extension(env::consts::DLL_EXTENSION);
    // SAFETY: Only load a newly staged, pinned or locally built library by
    // absolute path. These symbol addresses are checked without calling them.
    unsafe {
        #[cfg(windows)]
        let lib: Library = {
            use windows_sys::Win32::System::LibraryLoader::{
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            };
            libloading::os::windows::Library::load_with_flags(
                &path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )?
            .into()
        };
        #[cfg(not(windows))]
        let lib = Library::new(&path).with_context(|| format!("Cannot load {}", path.display()))?;
        for name in names {
            lib.get::<unsafe extern "C" fn()>(name.as_bytes())
                .with_context(|| format!("Missing {name} in {stem}"))?;
        }
        Ok(lib)
    }
}

#[cfg(target_os = "macos")]
fn inspect(file: &Path) -> Result<()> {
    // Xcode 26 treats all arguments following -verify_arch as architecture names.
    crate::run(
        Command::new("lipo")
            .arg(file)
            .args(["-verify_arch", "arm64"]),
    )?;
    let out = Command::new("otool").arg("-l").arg(file).output()?;
    ensure!(out.status.success(), "Cannot inspect {}", file.display());
    for line in std::str::from_utf8(&out.stdout)?.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("minos ") {
            let version = value
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()?;
            ensure!(
                version.as_slice() <= [26, 0, 0].as_slice(),
                "{} requires macOS {}",
                file.display(),
                value
            );
        }
        if let Some(path) = line
            .strip_prefix("name ")
            .or_else(|| line.strip_prefix("path "))
            .and_then(|s| s.split_once(" (offset ").map(|(p, _)| p))
        {
            ensure!(
                path.starts_with("/System/")
                    || path.starts_with("/usr/lib/")
                    || path == "@loader_path"
                    || path.strip_prefix("@rpath/").is_some_and(
                        |name| !name.contains('/') && file.with_file_name(name).is_file()
                    ),
                "Non-portable dependency {path} in {}",
                file.display()
            );
        }
    }
    Ok(())
}
