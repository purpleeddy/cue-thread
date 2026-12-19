//! User-private locations. On Windows newly created files inherit the profile ACL.
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::{
    env,
    fs::{DirBuilder, OpenOptions},
    path::PathBuf,
};

#[cfg(target_os = "macos")]
pub(crate) const FILE_MANAGER: &str = "Finder";
#[cfg(windows)]
pub(crate) const FILE_MANAGER: &str = "파일 탐색기";
#[cfg(target_os = "linux")]
pub(crate) const FILE_MANAGER: &str = "파일 관리자";

pub fn data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let root = PathBuf::from(env::var_os("HOME")?).join("Library/Application Support");
    #[cfg(windows)]
    let root = PathBuf::from(env::var_os("LOCALAPPDATA")?);
    #[cfg(target_os = "linux")]
    let root = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".local/share")))?;
    root.is_absolute().then(|| root.join("CueThread"))
}

pub fn private_dir() -> DirBuilder {
    #[cfg(unix)]
    {
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        builder
    }
    #[cfg(windows)]
    DirBuilder::new()
}

pub fn private_file_options() -> OpenOptions {
    #[cfg(unix)]
    return OpenOptions::new().mode(0o600).clone();
    #[cfg(windows)]
    OpenOptions::new()
}
