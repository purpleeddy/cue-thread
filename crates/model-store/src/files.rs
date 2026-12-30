//! Model paths are single catalog names below a private root. Check the file
//! itself and opened handle before using it, especially before truncating it.
use std::{
    fmt::Write as _,
    fs::{self, DirBuilder, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem as win;

use ring::digest;
use serde_json::Value;

use super::{CHANGED, CHUNK, Error, INVALID, Result, catalog::Entry, check};

const BAD_PATH: &str = "모델 파일 경로를 확인하세요.";
const LINK: &str = "모델 경로에 심볼릭 링크가 있습니다.";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(super) struct Info {
    pub size: u64,
    pub device: u64,
    pub inode: u64,
    pub mtime_ns: i128,
}

fn linked(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    return metadata.file_attributes() & win::FILE_ATTRIBUTE_REPARSE_POINT != 0;
    #[cfg(unix)]
    metadata.is_symlink()
}

fn metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Count dangling links as present for recovery and deletion safeguards.
pub(super) fn present(path: &Path) -> Result<bool> {
    Ok(metadata(path)?.is_some())
}

pub(super) fn directory(path: &Path) -> Result<bool> {
    let Some(meta) = metadata(path)? else {
        return Ok(false);
    };
    check(!linked(&meta), LINK)?;
    check(meta.is_dir(), BAD_PATH)?;
    Ok(true)
}

pub(super) fn check_root(path: &Path) -> Result<()> {
    let valid = path.is_absolute()
        && path.to_str().is_some()
        && !path
            .components()
            .any(|c| c == std::path::Component::ParentDir);
    #[cfg(windows)]
    let valid = valid && {
        use std::path::{Component, Prefix};
        matches!(path.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    };
    check(
        valid && directory(path).is_ok(),
        "모델 보관 위치를 확인하세요.",
    )
}

fn private_directories() -> DirBuilder {
    #[cfg(unix)]
    {
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        builder
    }
    #[cfg(windows)]
    DirBuilder::new()
}

pub(super) fn mkdir(path: &Path) -> Result<()> {
    private_directories().recursive(true).create(path)?;
    check(directory(path)?, BAD_PATH)
}

pub(super) fn create_dir(path: &Path) -> Result<()> {
    private_directories().create(path)?;
    check(directory(path)?, BAD_PATH)
}

fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    options
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(windows)]
    options.custom_flags(win::FILE_FLAG_OPEN_REPARSE_POINT);
    options
}

#[cfg(unix)]
fn attributes(meta: Metadata) -> Result<Info> {
    check(!linked(&meta), LINK)?;
    check(meta.is_file() && meta.nlink() == 1, BAD_PATH)?;
    Ok(Info {
        size: meta.len(),
        device: meta.dev(),
        inode: meta.ino(),
        mtime_ns: i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec()),
    })
}

#[cfg(unix)]
fn handle_info(file: &File) -> Result<Info> {
    attributes(file.metadata()?)
}

#[cfg(windows)]
fn handle_info(file: &File) -> Result<Info> {
    let mut data = win::BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file is alive for the call and data points at writable storage.
    if unsafe { win::GetFileInformationByHandle(file.as_raw_handle(), &mut data) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    check(
        data.dwFileAttributes & win::FILE_ATTRIBUTE_REPARSE_POINT == 0,
        LINK,
    )?;
    check(
        file.metadata()?.is_file() && data.nNumberOfLinks == 1,
        BAD_PATH,
    )?;
    let pair = |high: u32, low: u32| (u64::from(high) << 32) | u64::from(low);
    let write = data.ftLastWriteTime;
    let ticks = pair(write.dwHighDateTime, write.dwLowDateTime);
    Ok(Info {
        size: pair(data.nFileSizeHigh, data.nFileSizeLow),
        device: u64::from(data.dwVolumeSerialNumber),
        inode: pair(data.nFileIndexHigh, data.nFileIndexLow),
        mtime_ns: (i128::from(ticks) - 116_444_736_000_000_000) * 100,
    })
}

pub(super) fn info(path: &Path) -> Result<Option<Info>> {
    let Some(meta) = metadata(path)? else {
        return Ok(None);
    };
    #[cfg(unix)]
    return attributes(meta).map(Some);
    #[cfg(windows)]
    {
        check(!linked(&meta), LINK)?;
        check(meta.is_file(), BAD_PATH)?;
        let file = options()
            .access_mode(win::FILE_READ_ATTRIBUTES)
            .open(path)?;
        handle_info(&file).map(Some)
    }
}

pub(super) fn size(path: &Path) -> Result<u64> {
    Ok(info(path)?.map_or(0, |meta| meta.size))
}

pub(super) fn reader(path: &Path) -> Result<File> {
    let file = options().read(true).open(path)?;
    handle_info(&file)?;
    Ok(file)
}

pub(super) fn writer(path: &Path, exclusive: bool) -> Result<File> {
    let file = options()
        .write(true)
        .create(true)
        .create_new(exclusive)
        .open(path)?;
    handle_info(&file)?;
    Ok(file)
}

pub(super) fn unlink(path: &Path) -> Result<()> {
    if info(path)?.is_some() {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub(super) struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(super) fn lock_file(path: &Path) -> Result<File> {
    let file = options().read(true).write(true).create(true).open(path)?;
    handle_info(&file)?;
    Ok(file)
}

pub(super) fn lock(root: &Path) -> Result<Lock> {
    let file = lock_file(&root.join(".models.lock"))?;
    file.try_lock()
        .map_err(|_| "다른 모델 작업이 진행 중입니다. 작업이 끝나면 다시 시도하세요.")?;
    Ok(Lock(file))
}

pub(super) fn read_json(path: &Path, limit: u64) -> Result<Option<Value>> {
    let Some(meta) = info(path)? else {
        return Ok(None);
    };
    check(meta.size < limit, INVALID)?;
    let mut bytes = Vec::new();
    reader(path)?.take(limit).read_to_end(&mut bytes)?;
    check((bytes.len() as u64) < limit, INVALID)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| INVALID.into())
}

pub(super) fn atomic_json(path: &Path, data: &Value) -> Result<()> {
    info(path)?;
    let parent = path.parent().ok_or(BAD_PATH)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(data.to_string().as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub(super) fn verify_file(path: &Path, entry: &Entry) -> Result<Info> {
    let before = info(path)?
        .filter(|info| info.size == entry.size)
        .ok_or(Error::Size)?;
    let mut file = reader(path)?;
    check(handle_info(&file)? == before, CHANGED)?;
    let mut block = vec![0; CHUNK];
    // Use rustls's existing accelerated SHA-256 implementation for the
    // multi-gigabyte payloads. Every verification still reads every byte.
    let mut sha = digest::Context::new(&digest::SHA256);
    loop {
        let n = match file.read(&mut block) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        sha.update(&block[..n]);
    }
    check(info(path)?.as_ref() == Some(&before), CHANGED)?;
    let mut actual = String::with_capacity(64);
    for byte in sha.finish().as_ref() {
        write!(actual, "{byte:02x}").expect("writing to a String cannot fail");
    }
    if actual != entry.sha256 {
        return Err(Error::Hash);
    }
    Ok(before)
}

pub(super) fn available_space(root: &Path) -> io::Result<u64> {
    // A first-run scan must work before the store itself exists.
    let mut volume = root;
    while !volume.try_exists()? {
        volume = volume.parent().ok_or(io::ErrorKind::NotFound)?;
    }
    space_on(volume)
}

#[cfg(unix)]
fn space_on(volume: &Path) -> io::Result<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let path = CString::new(volume.as_os_str().as_bytes())?;
    let mut info = MaybeUninit::uninit();
    // SAFETY: path is NUL-terminated. statvfs initializes info on success.
    if unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let info = unsafe { info.assume_init() };
    let bytes = u128::from(info.f_bavail) * u128::from(info.f_frsize);
    Ok(bytes.min(u128::from(u64::MAX)) as u64)
}

#[cfg(windows)]
fn space_on(volume: &Path) -> io::Result<u64> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    let path: Vec<u16> = volume.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: path is NUL-terminated, and only the requested output is non-null.
    if unsafe {
        win::GetDiskFreeSpaceExW(path.as_ptr(), &mut free, ptr::null_mut(), ptr::null_mut())
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(free)
}
