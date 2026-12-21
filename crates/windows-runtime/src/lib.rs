//! Stage the app-local x64 Visual C++ runtime from the release build tools.
//! The native WebView2 loader is statically linked on MSVC. Only the system
//! Evergreen browser and these native runtime libraries are needed at launch.
use std::{
    env, fs,
    io::{self, Error, ErrorKind, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
};

const CRT: [&str; 3] = ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll"];
const OPENMP: &str = "vcomp140.dll";

/// Install redistributables beside CueThread and its native workers in a
/// staging directory. The caller publishes the tree only after success.
pub fn bundle(base: &Path) -> io::Result<()> {
    let program_files = env::var_os("ProgramFiles(x86)")
        .ok_or_else(|| Error::other("MSVC x64 build tools are required"))?;
    let vswhere =
        PathBuf::from(program_files).join("Microsoft Visual Studio/Installer/vswhere.exe");
    let output = Command::new(&vswhere)
        .args([
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
            "-utf8",
        ])
        .output()
        .map_err(|e| Error::new(e.kind(), format!("Cannot run {}: {e}", vswhere.display())))?;
    if !output.status.success() {
        return Err(Error::other(format!(
            "vswhere failed with {}",
            output.status
        )));
    }
    let install = std::str::from_utf8(&output.stdout)
        .map_err(|e| Error::new(ErrorKind::InvalidData, e))?
        .trim_start_matches('\u{feff}')
        .trim();
    if !Path::new(install).is_absolute() {
        return Err(Error::other("MSVC x64 build tools are required"));
    }
    stage(base, &Path::new(install).join("VC/Redist/MSVC"))
}

fn version(text: &str) -> Option<Vec<u32>> {
    text.split('.')
        .map(|n| {
            if n.bytes().all(|b| b.is_ascii_digit()) {
                n.parse().ok()
            } else {
                None
            }
        })
        .collect()
}

fn redistributables(root: &Path) -> io::Result<[PathBuf; 4]> {
    let mut releases = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if let Some(numbers) = entry.file_name().to_str().and_then(version) {
            releases.push((numbers, entry.path().join("x64")));
        }
    }
    releases.sort_unstable();
    for (_, x64) in releases.into_iter().rev() {
        if !x64.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&x64)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(family) = name.to_str().and_then(|s| s.strip_suffix(".CRT")) else {
                continue;
            };
            if family
                .strip_prefix("Microsoft.VC")
                .and_then(version)
                .is_none()
            {
                continue;
            }
            // Never mix VC toolsets, even when a newer installation is partial.
            let [a, b, c] = CRT.map(|name| entry.path().join(name));
            let libraries = [a, b, c, x64.join(format!("{family}.OpenMP")).join(OPENMP)];
            if libraries.iter().all(|p| p.is_file()) {
                return Ok(libraries);
            }
        }
    }
    Err(Error::new(
        ErrorKind::NotFound,
        "Missing a complete MSVC CRT and OpenMP x64 redistributable set",
    ))
}

// The directory name alone does not distinguish an accidentally staged x86
// or ARM64 image. Check the PE signature, AMD64 machine, DLL flag and PE32+.
fn validate_x64_dll(path: &Path) -> io::Result<()> {
    let mut file = fs::File::open(path)?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..].try_into().unwrap());
    let mut pe = [0; 26];
    file.seek(SeekFrom::Start(offset.into()))?;
    file.read_exact(&mut pe)?;
    if dos[..2] != *b"MZ"
        || offset < 64
        || pe[..4] != *b"PE\0\0"
        || u16::from_le_bytes([pe[4], pe[5]]) != 0x8664
        || u16::from_le_bytes([pe[22], pe[23]]) & 0x2000 == 0
        || u16::from_le_bytes([pe[24], pe[25]]) != 0x20b
    {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "expected an AMD64 PE32+ DLL",
        ));
    }
    Ok(())
}

fn stage(base: &Path, root: &Path) -> io::Result<()> {
    let libraries = redistributables(root)?;
    let resources = base.join("resources");
    let runtime = resources.join("runtime");
    let mut folders = vec![base, resources.as_path()];
    if runtime.try_exists()? {
        folders.push(&runtime);
    }
    for folder in &folders {
        if !fs::symlink_metadata(folder)?.is_dir() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("Invalid bundle directory {}", folder.display()),
            ));
        }
    }
    for source in &libraries {
        validate_x64_dll(source)
            .map_err(|e| Error::new(e.kind(), format!("{}: {e}", source.display())))?;
    }
    for folder in folders {
        for source in &libraries {
            let target = folder.join(source.file_name().unwrap());
            // Never overwrite existing application files or follow a link
            // outside the staging directory.
            let mut output = fs::File::create_new(&target)
                .map_err(|e| Error::new(e.kind(), format!("{}: {e}", target.display())))?;
            let mut input = fs::File::open(source)?;
            if io::copy(&mut input, &mut output)? != input.metadata()?.len() {
                return Err(Error::other(format!(
                    "Incomplete copy of {}",
                    source.display()
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
