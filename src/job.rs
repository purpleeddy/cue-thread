//! Closing the last job handle reaps the worker or local inference server
//! and its descendants even on an abnormal app exit.
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::Child,
};
use windows_sys::Win32::System::JobObjects::*;

pub fn attach(child: &mut Child) -> Result<OwnedHandle, String> {
    new_job(child).map_err(|error| {
        let _ = child.kill();
        let _ = child.wait();
        format!("작업자 그룹을 시작하지 못했습니다: {error}")
    })
}

fn new_job(child: &Child) -> io::Result<OwnedHandle> {
    // SAFETY: CreateJobObjectW returns a new non-inheritable kernel handle.
    // Both handles and the fixed-size limit structure outlive the API calls.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(raw, child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(handle)
    }
}
