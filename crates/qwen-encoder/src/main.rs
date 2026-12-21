//! Offline developer tool for the pinned legacy Qwen3-ASR-1.7B-8bit release.
//! Stage the MLX runtime first, then pass RELEASE and a fresh OUTPUT folder.
use std::process::ExitCode;

#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
mod checkpoint;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod metal;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod prepare;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let help = matches!(args.as_slice(), [arg] if arg == "-h" || arg == "--help");
    if help || args.len() != 2 {
        eprintln!(
            "Usage: cue-qwen-encoder RELEASE OUTPUT\n\
            RELEASE must contain the pinned Qwen manifest.json and qwen/ directory.\n\
            OUTPUT must be a fresh directory outside RELEASE with an existing parent.\n\
            Requires Apple Silicon Metal and the staged target/native-resources/runtime."
        );
        return if help {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    match prepare::run(args[0].as_ref(), args[1].as_ref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Cannot derive Qwen acoustic checkpoint: {error}");
            ExitCode::FAILURE
        }
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        eprintln!("Acoustic conversion requires Apple Silicon macOS with Metal.");
        ExitCode::FAILURE
    }
}
