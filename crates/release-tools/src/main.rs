//! Release gates, checksum-verified release notes and the macOS disk image
//! layout. Build separately from the app so CI doesn't need desktop SDKs.
mod github;
#[cfg(any(target_os = "macos", test))]
mod layout;
mod links;
mod prepare;

use std::{env, path::Path, process::ExitCode};

use anyhow::{Context, Result, bail, ensure};
use github::Gh;
use sha2::{Digest, Sha256};

const REPO: &str = "purpleeddy/cue-thread";
const BASE: &str = "https://github.com/purpleeddy/cue-thread";
const SUMS: &str = "SHA256SUMS.txt";
const BINARIES: [&str; 4] = [
    "CueThread-macos-arm64.dmg",
    "CueThread-windows-x64-Setup.exe",
    "CueThread-windows-x64-Portable.zip",
    "CueThread-linux-x64.deb",
];

fn asset_names() -> impl Iterator<Item = &'static str> {
    BINARIES.into_iter().chain([SUMS])
}

fn valid_tag(value: &str) -> bool {
    let Some(version) = value.strip_prefix('v') else {
        return false;
    };
    let mut fields = version.split('.');
    (0..3).all(|_| {
        fields
            .next()
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    }) && fields.next().is_none()
}

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

const USAGE: &str = "Usage: cue-release-tools check TAG | publish TAG | verify-build SHA | verify-tag-run TAG | sync-links TAG [--source SHA] [--apply] | layout MOUNT";

fn sync_options(args: &[String]) -> Result<(&str, bool)> {
    let mut source = None;
    let mut apply = false;
    let mut rest = args.iter();
    while let Some(option) = rest.next() {
        match option.as_str() {
            "--apply" if !apply => apply = true,
            "--source" if source.is_none() => {
                source = Some(rest.next().context("Missing --source value")?.as_str())
            }
            flag if source.is_none() && flag.starts_with("--source=") => {
                source = flag.strip_prefix("--source=");
            }
            _ => bail!("{USAGE}"),
        }
    }
    Ok((source.unwrap_or_default(), apply))
}

fn run(args: &[String]) -> Result<()> {
    if matches!(args, [help] if help == "--help" || help == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let [action, value, rest @ ..] = args else {
        bail!("{USAGE}")
    };
    let root = Path::new(".");
    let mut gh = Gh;
    match action.as_str() {
        "verify-tag-run" if rest.is_empty() => {
            let path = env::var_os("GITHUB_EVENT_PATH").context("Missing GitHub event")?;
            let sha = env::var("GITHUB_SHA").context("Missing signing commit")?;
            let event = serde_json::from_reader(std::fs::File::open(path)?)?;
            prepare::verify_tag_run(&event, value, &sha)
        }
        "sync-links" => {
            let (source, apply) = sync_options(rest)?;
            let (tag, source) = links::resolve_build(&mut gh, value, source)?;
            links::sync(&mut gh, &tag, &source, apply)
        }
        "layout" if rest.is_empty() => {
            #[cfg(target_os = "macos")]
            return layout::write(Path::new(value));
            #[cfg(not(target_os = "macos"))]
            bail!("Finder layout requires a mounted macOS disk image")
        }
        "check" | "publish" | "verify-build" => {
            ensure!(rest.is_empty(), "{USAGE}");
            let sha = env::var("GITHUB_SHA").context("GITHUB_SHA is required")?;
            if action == "verify-build" {
                return prepare::verify_build(root, value, &sha);
            }
            prepare::check_source(root, &mut gh, value, &sha)?;
            if action == "check" {
                prepare::release_body(root, value, &sha)?;
                prepare::pending_draft(root, &mut gh, value)?;
                return Ok(());
            }
            prepare::publish(root, &mut gh, value, &sha)
        }
        _ => bail!("{USAGE}"),
    }
}

fn main() -> ExitCode {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
