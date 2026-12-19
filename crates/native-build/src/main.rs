//! Stage version-pinned native libraries and the local translation server.
//! No current installation, user models, or credentials are needed.
mod assets;
mod cmake;
#[cfg(not(target_os = "macos"))]
mod portable;
mod smoke;
mod stage;
mod verify;

use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

const REV: &str = "1579b02545274244eb159d204218d8dfab37baf0";
const SERVER: &str = if cfg!(windows) {
    "llama-server.exe"
} else {
    "llama-server"
};
const USAGE: &str = if cfg!(target_os = "macos") {
    "cue-native-build resources [--llama CHECKOUT] [--output DIR]
cue-native-build verify-macos --output CueThread.app"
} else {
    "cue-native-build resources [--llama CHECKOUT] [--output DIR]
cue-native-build portable [--llama CHECKOUT] [--output DIR]
cue-native-build verify-portable --output DIR"
};

fn help() {
    println!("{USAGE}\n");
    println!("Build with Git, curl, CMake 3.20 or newer and a C++ toolchain.");
    println!(
        "Set CMAKE to the executable path and BUILD_JOBS to the parallel job count (default 4)."
    );
    println!("Use a clean llama.cpp checkout at {REV}.");
    println!("--llama overrides CUETHREAD_LLAMA_SOURCE, which defaults to target/asr/llama.");
    println!("Resources default to target/native-resources. Use an empty or dedicated directory.");
    #[cfg(not(target_os = "macos"))]
    println!("Portable packages default to dist/<version>/<platform> and require a new directory.");
    println!("CUETHREAD_NATIVE_CACHE selects a trusted build cache (default target/native-build).");
    println!(
        "CUETHREAD_BUILD_OFFLINE=1 requires cached downloads. CUETHREAD_REBUILD_RUNTIME=1 forces recompilation."
    );
}

pub(crate) fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
}

fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("Cannot start {command:?}"))?;
    ensure!(status.success(), "{command:?} failed ({status})");
    Ok(())
}

fn validate_checkout(source: &Path, revision: &str) -> Result<()> {
    let git = |args: &[&str]| -> Result<Vec<u8>> {
        let output = Command::new("git")
            .current_dir(source)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args(args)
            .output()
            .with_context(|| format!("Cannot read llama.cpp checkout {}", source.display()))?;
        ensure!(
            output.status.success(),
            "Expected a llama.cpp checkout at {}",
            source.display()
        );
        Ok(output.stdout)
    };
    ensure!(
        git(&["rev-parse", "--show-prefix"])?
            .trim_ascii()
            .is_empty()
            && git(&["rev-parse", "HEAD"])?.trim_ascii() == revision.as_bytes(),
        "Expected llama.cpp commit {revision} in {}",
        source.display()
    );
    ensure!(
        git(&["status", "--porcelain", "--untracked-files=all"])?.is_empty(),
        "Use an unmodified llama.cpp checkout at {revision}"
    );
    Ok(())
}

pub(crate) fn resources(llama: &Path, output: &Path) -> Result<()> {
    assets::supported_target()?;
    validate_checkout(llama, REV)?;
    stage::check_output(output)?;
    let cache = env::var_os("CUETHREAD_NATIVE_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root().join("target/native-build"));
    let cache = std::path::absolute(cache)?;
    let tools = cmake::Tools::new(&cache)?;
    fs::create_dir_all(&cache)?;
    let lock = File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(cache.join("build.lock"))?;
    lock.try_lock()
        .context("Another native build is using this cache")?;
    let parent = output
        .parent()
        .context("Choose a dedicated output directory")?;
    fs::create_dir_all(parent)?;
    let stage = tempfile::Builder::new()
        .prefix(".cue-res-")
        .tempdir_in(parent)?;
    let next = stage.path().join("resources");
    let runtime = next.join("runtime");
    let licenses = next.join(if cfg!(target_os = "macos") {
        "RuntimeLicenses"
    } else {
        "licenses"
    });
    fs::create_dir_all(&runtime)?;
    fs::create_dir_all(&licenses)?;

    stage::copy(root().join("LICENSE"), next.join("LICENSE"))?;
    for name in ["silero_vad.onnx", "Silero-LICENSE.txt"] {
        stage::copy(root().join("support").join(name), next.join(name))?;
    }
    ensure!(
        cmake::hash(&next.join("silero_vad.onnx"))?
            == "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
        "Unexpected Silero VAD model"
    );
    for (from, to) in [
        ("LICENSE", "llama.cpp.txt"),
        ("licenses/LICENSE-jsonhpp", "llama.cpp/LICENSE-jsonhpp"),
        ("vendor/cpp-httplib/LICENSE", "llama.cpp/cpp-httplib.txt"),
        ("vendor/hash/sha256/LICENSE", "llama.cpp/sha256.txt"),
        ("vendor/hash/xxhash/LICENSE", "llama.cpp/xxhash.txt"),
    ] {
        stage::copy(llama.join(from), licenses.join(to))?;
    }
    tools.server(llama, &next.join(SERVER))?;
    assets::install(&tools, &runtime, &licenses)?;
    verify::resources(&next)?;
    validate_checkout(llama, REV)?;
    stage::publish(stage, output)
}

fn dispatch(args: impl IntoIterator<Item = OsString>) -> Result<()> {
    let mut args = args.into_iter();
    let action = args.next().context(USAGE)?;
    if action == "--help" || action == "-h" {
        help();
        return Ok(());
    }
    let mut source = None;
    let mut output = None;
    while let Some(option) = args.next() {
        let value = args
            .next()
            .filter(|s| !s.is_empty() && !s.as_encoded_bytes().starts_with(b"--"))
            .context(USAGE)?;
        match option.to_str() {
            Some("--llama")
                if source.is_none() && (action == "resources" || action == "portable") =>
            {
                source = Some(PathBuf::from(value))
            }
            Some("--output") if output.is_none() => output = Some(PathBuf::from(value)),
            _ => bail!("{USAGE}"),
        }
    }
    let llama = std::path::absolute(
        source
            .or_else(|| env::var_os("CUETHREAD_LLAMA_SOURCE").map(PathBuf::from))
            .unwrap_or_else(|| root().join("target/asr/llama")),
    )?;
    let output = std::path::absolute(match output {
        Some(value) => value,
        None if action == "resources" => root().join("target/native-resources"),
        #[cfg(not(target_os = "macos"))]
        None if action == "portable" => portable::default_output()?,
        None => bail!("{USAGE}"),
    })?;
    match action.to_str() {
        Some("resources") => resources(&llama, &output)?,
        #[cfg(not(target_os = "macos"))]
        Some("portable") => portable::build(&llama, &output)?,
        #[cfg(not(target_os = "macos"))]
        Some("verify-portable") => portable::verify(&output)?,
        #[cfg(target_os = "macos")]
        Some("verify-macos") => {
            let resources = output.join("Contents/Resources");
            verify::resources(&resources)?;
            smoke::check(&output.join("Contents/MacOS/CueThread"), &resources)?;
        }
        _ => bail!("{USAGE}"),
    }
    println!("{}", output.display());
    Ok(())
}

fn main() -> ExitCode {
    match dispatch(env::args_os().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
