//! Assemble one native desktop release. Run the same offline checks before
//! publishing the staging directory and after extracting the final package.
use crate::{cmake::hash, stage};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const MANIFEST: &str = "CueThread.files.json";
const APP: &str = if cfg!(windows) {
    "CueThread.exe"
} else {
    "CueThread"
};

fn cargo() -> Command {
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command.current_dir(crate::root());
    command
}

fn package_version(package: &str) -> Result<&str> {
    let (_, version) = package
        .trim()
        .rsplit_once(['@', '#'])
        .context("Missing package version")?;
    ensure!(
        version.split('.').count() == 3
            && version
                .split('.')
                .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())),
        "Invalid CueThread version"
    );
    Ok(version)
}

pub(crate) fn default_output() -> Result<PathBuf> {
    crate::assets::supported_target()?;
    let package = cargo()
        .args(["pkgid", "--locked", "--package", "cue-thread"])
        .output()?;
    ensure!(
        package.status.success(),
        "Cannot read the CueThread package version"
    );
    let version = package_version(std::str::from_utf8(&package.stdout)?)?;
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    Ok(crate::root()
        .join("dist")
        .join(version)
        .join(format!("{}-{arch}", env::consts::OS)))
}

pub(crate) fn build(llama: &Path, output: &Path) -> Result<()> {
    crate::assets::supported_target()?;
    ensure!(
        !output.try_exists()? && !output.is_symlink(),
        "Choose an unused output directory"
    );
    let parent = output.parent().context("Missing parent directory")?;
    fs::create_dir_all(parent)?;
    let stage = tempfile::Builder::new()
        .prefix(".cue-build-")
        .tempdir_in(parent)?;
    let base = stage.path().join("CueThread");
    fs::create_dir(&base)?;
    let app = base.join(APP);
    stage::copy(release_executable()?, &app)?;
    #[cfg(target_os = "linux")]
    ensure!(
        Command::new("strip")
            .arg("--strip-unneeded")
            .arg(&app)
            .status()?
            .success(),
        "Cannot strip CueThread"
    );
    crate::resources(llama, &base.join("resources"))?;
    #[cfg(windows)]
    {
        cue_windows_runtime::bundle(&base)?;
        stage::copy(
            crate::root().join("support/CueThread.ico"),
            base.join("CueThread.ico"),
        )?;
    }
    fs::write(
        base.join(MANIFEST),
        serde_json::to_vec_pretty(&manifest(&base)?)?,
    )?;
    verify(&base)?;
    fs::rename(&base, output).with_context(|| format!("Cannot publish {}", output.display()))
}

fn release_executable() -> Result<PathBuf> {
    // Read Cargo's actual artifact path, including custom target directories.
    let output = cargo()
        .args([
            "build",
            "--locked",
            "--release",
            "--package",
            "cue-thread",
            "--bin",
            "cue-thread",
            "--message-format=json-render-diagnostics",
        ])
        .stderr(Stdio::inherit())
        .output()?;
    ensure!(output.status.success(), "CueThread release build failed");
    for line in output.stdout.split(|&b| b == b'\n').rev() {
        if let Ok(value) = serde_json::from_slice::<Value>(line)
            && value["reason"] == "compiler-artifact"
            && value["target"]["name"] == "cue-thread"
            && let Some(exe) = value["executable"].as_str()
        {
            return Ok(PathBuf::from(exe));
        }
    }
    bail!("Cargo did not report a CueThread executable")
}

fn outside_manifest(relative: &str) -> bool {
    if relative == MANIFEST {
        return true;
    }
    // The Windows packager verifies the Microsoft signature separately. Inno
    // also adds an uninstaller to an installed copy, outside the portable tree.
    cfg!(windows)
        && (relative == "resources/MicrosoftEdgeWebview2Setup.exe"
            || matches!(relative, "unins000.dat" | "unins000.exe"))
}

fn hashes(base: &Path, directory: &Path, files: &mut BTreeMap<String, String>) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if stage::regular(&path)?.is_dir() {
            hashes(base, &path, files)?;
            continue;
        }
        let relative = path
            .strip_prefix(base)?
            .to_str()
            .context("Invalid package path")?
            .replace('\\', "/");
        if !outside_manifest(&relative) {
            ensure!(
                files.insert(relative, hash(&path)?).is_none(),
                "Duplicate package path"
            );
        }
    }
    Ok(())
}

fn manifest(base: &Path) -> Result<Value> {
    ensure!(
        stage::regular(base)?.is_dir(),
        "Expected a package directory"
    );
    let mut files = BTreeMap::new();
    hashes(base, base, &mut files)?;
    Ok(json!({"schema":1,"os":env::consts::OS,"arch":env::consts::ARCH,"sha256":files}))
}

fn check_manifest(base: &Path) -> Result<()> {
    let actual = manifest(base)?;
    let expected: Value = serde_json::from_slice(&fs::read(base.join(MANIFEST))?)?;
    ensure!(
        actual == expected,
        "The package file list or a file hash has changed"
    );
    Ok(())
}

pub(crate) fn verify(base: &Path) -> Result<()> {
    check_manifest(base)?;
    crate::smoke::check(&base.join(APP), &base.join("resources"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_directory_uses_the_application_version_in_either_cargo_id_format() {
        for id in [
            "path+file:///src/cue-thread#1.2.3\n",
            "path+file:///src/root#cue-thread@1.2.3\r\n",
        ] {
            assert_eq!(package_version(id).unwrap(), "1.2.3");
        }
        for id in [
            "no-version",
            "cue-thread#../",
            "cue-thread#1.2",
            "cue-thread#1.2.3/bad",
        ] {
            assert!(package_version(id).is_err());
        }
    }

    #[test]
    fn manifest_detects_modified_missing_and_added_files() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let runtime = base.join("resources/runtime");
        fs::create_dir_all(&runtime).unwrap();
        let binary = runtime.join("lib 파일");
        fs::write(&binary, b"native").unwrap();
        fs::write(
            base.join(MANIFEST),
            serde_json::to_vec(&manifest(base).unwrap()).unwrap(),
        )
        .unwrap();
        check_manifest(base).unwrap();
        fs::write(&binary, b"changed").unwrap();
        assert!(check_manifest(base).is_err());
        fs::remove_file(&binary).unwrap();
        assert!(check_manifest(base).is_err());
        fs::write(&binary, b"native").unwrap();
        fs::write(runtime.join("extra"), b"extra").unwrap();
        assert!(check_manifest(base).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_before_probing() {
        let temp = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/not/a/package/file", temp.path().join("lib")).unwrap();
        assert!(manifest(temp.path()).is_err());
    }

    #[test]
    fn never_replaces_an_existing_package() {
        let temp = tempfile::tempdir().unwrap();
        let existing = temp.path().join("existing");
        fs::write(&existing, b"preserve").unwrap();
        assert!(build(temp.path(), &existing).is_err());
        assert_eq!(fs::read(existing).unwrap(), b"preserve");
    }
}
