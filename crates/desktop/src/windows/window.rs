use super::{Apartment, folder, webview};
use crate::{
    Window,
    preferences::{Frame, frame},
};
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
    time::{Duration, Instant},
};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC, ICoreWebView2Controller,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::COINIT_APARTMENTTHREADED, LibraryLoader::GetModuleHandleW},
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::{BOOL, HSTRING, PCWSTR, Result, w},
};

unsafe extern "system" fn monitor(display: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: EnumDisplayMonitors invokes this synchronously. Its LPARAM is
    // the exclusively borrowed Vec of work areas from create().
    if unsafe { GetMonitorInfoW(display, &mut info) }.as_bool() {
        let list = unsafe { &mut *(data.0 as *mut Vec<Frame>) };
        let r = info.rcWork;
        let area = [r.left, r.top, r.right - r.left, r.bottom - r.top];
        if info.dwFlags & MONITORINFOF_PRIMARY != 0 {
            list.insert(0, area)
        } else {
            list.push(area)
        }
    }
    BOOL(1)
}

struct State {
    host: Rc<Window>,
    controller: OnceCell<ICoreWebView2Controller>,
    closed: Cell<bool>,
}

impl State {
    fn layout(&self, hwnd: HWND) -> Result<()> {
        if let Some(controller) = self.controller.get() {
            let mut rect = RECT::default();
            // SAFETY: The owning thread handles all window and COM callbacks.
            unsafe {
                GetClientRect(hwnd, &mut rect)?;
                controller.SetBounds(rect)?;
                controller.SetIsVisible(!IsIconic(hwnd).as_bool())?;
            }
        }
        Ok(())
    }

    fn save(&self, hwnd: HWND) {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: WM_CLOSE runs before destruction. The OS fills placement.
        if unsafe { GetWindowPlacement(hwnd, &mut placement) }.is_ok() {
            let mut rect = placement.rcNormalPosition;
            // Normal placement uses workspace coordinates. For a visible
            // restored window, prefer screen coordinates on secondary monitors.
            if placement.showCmd == SW_SHOWNORMAL.0 as u32 {
                let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
            }
            self.host.save_frame([
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            ]);
        }
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: SetWindowLongPtrW installs a stable, boxed State on the owner
    // thread. The pointer is cleared before DestroyWindow and Box::drop.
    unsafe {
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        if let Some(state) = state.as_ref() {
            match message {
                WM_CLOSE => {
                    state.save(hwnd);
                    state.closed.set(true);
                    return LRESULT(0);
                }
                WM_DESTROY => state.closed.set(true),
                WM_ACTIVATE if (w.0 & 0xffff) as u32 == WA_INACTIVE => state.host.release(),
                WM_POWERBROADCAST if w.0 as u32 == PBT_APMSUSPEND => state.host.release(),
                WM_SIZE => {
                    if w.0 as u32 == SIZE_MINIMIZED {
                        state.host.release();
                    }
                    let _ = state.layout(hwnd);
                }
                WM_MOVE => {
                    if let Some(control) = state.controller.get() {
                        let _ = control.NotifyParentWindowPositionChanged();
                    }
                }
                WM_SETFOCUS => {
                    if let Some(control) = state.controller.get() {
                        let _ = control.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                    }
                }
                WM_GETMINMAXINFO => {
                    let info = &mut *(l.0 as *mut MINMAXINFO);
                    let dpi = GetDpiForWindow(hwnd) as i32;
                    info.ptMinTrackSize = POINT {
                        x: 520 * dpi / 96,
                        y: 560 * dpi / 96,
                    };
                    return LRESULT(0);
                }
                WM_DPICHANGED => {
                    let r = &*(l.0 as *const RECT);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, message, w, l)
    }
}

pub(super) struct FrameWindow {
    pub hwnd: HWND,
    state: Box<State>,
}

impl FrameWindow {
    fn create(host: Rc<Window>) -> Result<Self> {
        let mut areas: Vec<Frame> = Vec::new();
        // SAFETY: The Win32 class and title use static strings. Enumeration is
        // synchronous and all operations below happen on the STA.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let class = WNDCLASSW {
                hInstance: instance,
                lpfnWndProc: Some(procedure),
                lpszClassName: w!("CueThreadWindow"),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                // MAKEINTRESOURCEW(1), the executable's application icon.
                hIcon: LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1)))
                    .unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassW(&class);
            let _ =
                EnumDisplayMonitors(None, None, Some(monitor), LPARAM((&raw mut areas) as isize));
            let scale = GetDpiForSystem() as f64 / 96.;
            let [x, y, width, height] = frame(&areas, host.preferences.saved(), scale);
            let hwnd = CreateWindowExW(
                Default::default(),
                class.lpszClassName,
                w!("CueThread"),
                WS_OVERLAPPEDWINDOW,
                x,
                y,
                width,
                height,
                None,
                None,
                Some(instance),
                None,
            )?;
            let state = Box::new(State {
                host,
                controller: OnceCell::new(),
                closed: Cell::new(false),
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&*state as *const State) as isize);
            Ok(Self { hwnd, state })
        }
    }

    fn dispatch(&self) -> bool {
        // SAFETY: This STA owns the message queue. A finite wait lets both a
        // failed browser startup and Rust-side snapshots make progress.
        unsafe {
            MsgWaitForMultipleObjectsEx(None, 16, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            let mut msg = MSG::default();
            for _ in 0..128 {
                if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                if msg.message == WM_QUIT {
                    return false;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                if self.state.closed.get() {
                    return false;
                }
            }
        }
        !self.state.closed.get()
    }

    pub fn wait<T>(&self, pending: &Cell<Option<Result<T>>>, deadline: Instant) -> Result<T> {
        while Instant::now() < deadline && self.dispatch() {
            if let Some(result) = pending.take() {
                return result;
            }
        }
        Err(E_ABORT.into())
    }
}

impl Drop for FrameWindow {
    fn drop(&mut self) {
        // SAFETY: Stop callbacks while the state and the STA are still live.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            if let Some(controller) = self.state.controller.take() {
                let _ = controller.Close();
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn display(host: Rc<Window>, html: &str) -> Result<()> {
    let _apartment = Apartment::new(COINIT_APARTMENTTHREADED)?;
    let profile = tempfile::Builder::new()
        .prefix("CueThread-")
        .tempdir()
        .map_err(|_| E_FAIL)?;
    let frame = FrameWindow::create(host.clone())?;
    let deadline = Instant::now() + Duration::from_secs(45);
    let controller = webview::create(&frame, profile.path(), deadline)?;
    let view = webview::configure(&controller, host.clone(), html)?;
    frame.state.controller.set(controller).map_err(|_| E_FAIL)?;
    frame.state.layout(frame.hwnd)?;
    // SAFETY: Both the WebView and its owner are live on the current STA.
    unsafe {
        let _ = ShowWindow(frame.hwnd, SW_SHOW);
    }
    while frame.dispatch()
        && host.pump(
            |script| {
                // SAFETY: WebView2 copies the script during this call.
                let _ = unsafe { view.ExecuteScript(&HSTRING::from(script), None) };
            },
            || folder(frame.hwnd).ok(),
        )
    {}
    Ok(())
}

pub(crate) fn run(host: Rc<Window>, html: &str) -> std::result::Result<(), &'static str> {
    display(host, html).map_err(
        |_| "WebView2 화면을 초기화하지 못했습니다. Microsoft Edge WebView2 Runtime을 확인하세요.",
    )
}
