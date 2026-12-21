//! Publish only a checked staging tree. Never merge a new runtime into an
//! older one, or assume ownership of extra files in a caller-supplied path.
use crate::SERVER;
use anyhow::{Context, Result, bail, ensure};
use std::{fs, io, path::Path};

pub(super) fn regular(path: &Path) -> Result<fs::Metadata> {
    let meta = path
        .symlink_metadata()
        .with_context(|| format!("Cannot inspect {}", path.display()))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "Unexpected reparse point {}",
            path.display()
        );
    }
    ensure!(
        meta.is_file() || meta.is_dir(),
        "Unexpected link or special file {}",
        path.display()
    );
    Ok(meta)
}

pub(super) fn copy(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<()> {
    let from = from.as_ref();
    let to = to.as_ref();
    let meta = regular(from)?;
    ensure!(
        meta.is_file() && meta.len() > 0,
        "Expected a non-empty file {}",
        from.display()
    );
    fs::create_dir_all(to.parent().context("Missing destination directory")?)?;
    ensure!(
        fs::copy(from, to)? == meta.len(),
        "Incomplete copy of {}",
        from.display()
    );
    #[cfg(unix)]
    {
        // Cache files may be owner-only. Packages must be readable by
        // ordinary users after a system-wide installation.
        use std::os::unix::fs::PermissionsExt;
        let mode = if meta.permissions().mode() & 0o111 == 0 {
            0o644
        } else {
            0o755
        };
        fs::set_permissions(to, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

fn dedicated(old: &Path, new: &Path) -> Result<()> {
    ensure!(
        regular(old)?.is_dir(),
        "Expected directory {}",
        old.display()
    );
    for entry in fs::read_dir(old)? {
        let entry = entry?;
        let previous = entry.path();
        let next = new.join(entry.file_name());
        if regular(&previous)?.is_dir() {
            ensure!(next.is_dir(), "Unrelated directory {}", previous.display());
            dedicated(&previous, &next)?;
        } else {
            ensure!(next.is_file(), "Unrelated file {}", previous.display());
        }
    }
    Ok(())
}

pub(super) fn check_output(output: &Path) -> Result<bool> {
    match output.symlink_metadata() {
        Ok(_) => {
            ensure!(regular(output)?.is_dir(), "Expected a resources directory");
            ensure!(
                fs::read_dir(output)?.next().is_none()
                    || (output.join(SERVER).is_file() && output.join("runtime").is_dir()),
                "Choose an empty or dedicated native resources directory"
            );
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn publish(stage: tempfile::TempDir, output: &Path) -> Result<()> {
    let next = stage.path().join("resources");
    let backup = stage.path().join("previous");
    if !check_output(output)? {
        return Ok(fs::rename(next, output)?);
    }
    dedicated(output, &next)?;
    fs::rename(output, &backup)?;
    let replace = dedicated(&backup, &next).and_then(|()| Ok(fs::rename(&next, output)?));
    if let Err(err) = replace {
        if fs::rename(&backup, output).is_err() {
            let recovery = stage.keep();
            bail!(
                "Cannot replace resources ({err}). Recover the previous directory from {}",
                recovery.join("previous").display()
            );
        }
        return Err(err);
    }
    Ok(())
}
