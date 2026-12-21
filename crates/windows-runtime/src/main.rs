use std::{env, path::Path, process::ExitCode};

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let (Some(base), None) = (args.next(), args.next()) else {
        eprintln!("Usage: cue-windows-runtime <bundle-root>");
        return ExitCode::FAILURE;
    };
    match cue_windows_runtime::bundle(Path::new(&base)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Cannot stage the Windows runtime: {error}");
            ExitCode::FAILURE
        }
    }
}
