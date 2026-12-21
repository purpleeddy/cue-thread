mod audio;
mod shortcut;
mod webview;
mod window;

pub(crate) use audio::record;
pub(crate) use shortcut::shortcut;
pub(crate) use window::run;

use std::path::Path;
use webview2_com::CoTaskMemPWSTR;
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::*,
        UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, Result, w},
};

struct Apartment;

impl Apartment {
    fn new(mode: COINIT) -> Result<Self> {
        // SAFETY: No reserved pointer. Each successful call (including S_FALSE)
        // is balanced by one CoUninitialize on the same thread.
        unsafe { CoInitializeEx(None, mode).ok()? }
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: This guard is scoped to the thread that acquired it.
        unsafe { CoUninitialize() };
    }
}

fn settings_uri(microphone: bool) -> &'static str {
    if microphone {
        "ms-settings:privacy-microphone"
    } else {
        "ms-settings:sound"
    }
}

pub(crate) fn settings(microphone: bool) -> bool {
    let uri = HSTRING::from(settings_uri(microphone));
    // SAFETY: The URI and verb are NUL-terminated and live through the call.
    unsafe { ShellExecuteW(None, w!("open"), &uri, None, None, SW_SHOWNORMAL).0 as isize > 32 }
}

#[test]
fn settings_use_the_requested_device() {
    assert_eq!(settings_uri(false), "ms-settings:sound");
    assert_eq!(settings_uri(true), "ms-settings:privacy-microphone");
}

pub fn reveal_record(path: &Path) {
    if !path.is_absolute() || !path.is_dir() {
        return;
    }
    let Ok(_apartment) = Apartment::new(COINIT_APARTMENTTHREADED) else {
        return;
    };
    // SAFETY: The folder is a local directory. The HSTRING lives through the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(path),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn recycle(path: &Path) -> Result<bool> {
    let _apartment = Apartment::new(COINIT_APARTMENTTHREADED)?;
    // SAFETY: IShellItem, IFileOperation and the path stay alive until the
    // synchronous operation finishes, before COM is released.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        operation.SetOperationFlags(
            FOFX_RECYCLEONDELETE
                | FOF_ALLOWUNDO
                | FOF_WANTNUKEWARNING
                | FOF_NOCONFIRMATION
                | FOF_SILENT
                | FOF_NOERRORUI
                | FOFX_EARLYFAILURE,
        )?;
        operation.DeleteItem(&item, None)?;
        operation.PerformOperations()?;
        Ok(!operation.GetAnyOperationsAborted()?.as_bool() && !path.try_exists().unwrap_or(true))
    }
}

pub fn trash_record(path: &Path) -> bool {
    path.is_absolute() && recycle(path).unwrap_or(false)
}

fn folder(owner: HWND) -> Result<String> {
    // SAFETY: Run from the window's STA, outside any WebView2 callback.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
        dialog.SetOptions(
            dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_DONTADDTORECENT,
        )?;
        dialog.SetTitle(w!("모델 폴더 선택"))?;
        dialog.Show(Some(owner))?;
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        Ok(CoTaskMemPWSTR::from(path).to_string())
    }
}

pub fn webview_installed() -> bool {
    use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
    use windows::core::PWSTR;
    let mut version = PWSTR::null();
    // SAFETY: The WebView2 loader supplies an owned, NUL-terminated version.
    unsafe { GetAvailableCoreWebView2BrowserVersionString(None, &mut version) }.is_ok()
        && !version.is_null()
        && !CoTaskMemPWSTR::from(version).to_string().is_empty()
}
