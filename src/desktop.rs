//! Portable host adapter. The UI pump and both hardware clocks live in Rust.
use crate::{Event, Request, captions::AudioEvent, live::InputSource};
use cue_desktop::{Desktop, Input, Signal};
pub use cue_desktop::{reveal_record, session_timestamp, trash_record};
use std::sync::{OnceLock, mpsc::Sender};

static DESKTOP: OnceLock<Desktop> = OnceLock::new();

fn input(source: InputSource) -> Input {
    match source {
        InputSource::System => Input::System,
        InputSource::Microphone => Input::Microphone,
    }
}

#[cfg(windows)]
pub fn check_bundle(interactive: bool) -> Result<(), &'static str> {
    use windows_sys::{Win32::UI::WindowsAndMessaging::*, w};
    if !cue_desktop::webview_installed() {
        if !interactive {
            return Err("Microsoft Edge WebView2 Runtime이 필요합니다.");
        }
        let base = crate::runtime_process::resources().ok_or("앱 폴더를 찾지 못했습니다.")?;
        let installer = base.join("MicrosoftEdgeWebview2Setup.exe");
        if !installer.is_file() {
            return Err("Microsoft Edge WebView2 Runtime을 설치한 후 다시 실행하세요.");
        }
        // SAFETY: No owner window exists yet. Both strings are static and NUL-terminated.
        let response = unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                w!(
                    "앱 화면을 표시하려면 Microsoft Edge WebView2가 필요합니다.\nMicrosoft에서 내려받아 설치할까요? 인터넷 연결이 필요합니다."
                ),
                w!("CueThread"),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
            )
        };
        if response != IDYES {
            std::process::exit(0);
        }
        let result = std::process::Command::new(installer)
            .arg("/install")
            .status();
        if !result.is_ok_and(|s| s.success()) || !cue_desktop::webview_installed() {
            return Err(
                "WebView2 설치를 완료하지 못했습니다. 인터넷 연결을 확인하거나 Microsoft Edge WebView2 Runtime을 설치한 후 다시 실행하세요.",
            );
        }
    }
    Ok(())
}

#[cfg(all(windows, not(debug_assertions)))]
pub fn launch_error(reason: &str) -> ! {
    show_error(reason);
    std::process::exit(1)
}

#[cfg(windows)]
fn show_error(reason: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let message: Vec<u16> = format!(
        "{reason}\n\n포터블은 ZIP 전체를 로컬 폴더에 풀고 resources 폴더 옆의 CueThread.exe를 실행하세요.\n설치형은 설치 파일을 다시 실행하세요.\0"
    )
    .encode_utf16()
    .collect();
    // SAFETY: Both strings are NUL-terminated and live until the dialog closes.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            windows_sys::w!("CueThread 오류"),
            MB_ICONERROR | MB_OK,
        );
    }
}

pub fn run(events: Sender<Event>) {
    if let Err(reason) = run_window(events, false) {
        #[cfg(windows)]
        show_error(reason);
        #[cfg(not(windows))]
        eprintln!("{reason}");
    }
}

pub fn run_window(events: Sender<Event>, check: bool) -> Result<(), &'static str> {
    let ui = events.clone();
    let (desktop, window) = cue_desktop::channel(
        check,
        move |data| {
            if let Ok(request) = serde_json::from_value::<Request>(data) {
                let _ = ui.send(Event::Ui(request));
            }
        },
        move |session, input, epoch, signal| {
            let Some(source) = InputSource::from_raw(input as u32) else {
                return;
            };
            let event = match signal {
                Signal::Ready => AudioEvent::Ready,
                Signal::Progress(message) => AudioEvent::Progress {
                    message: message.into(),
                },
                Signal::Pcm { end_ms, peak } => AudioEvent::Pcm { end_ms, peak },
                Signal::Error { message, action } => AudioEvent::Error {
                    message: message.into(),
                    action: action.into(),
                },
            };
            let _ = events.send(Event::Audio {
                session,
                source,
                epoch,
                event,
            });
        },
    );
    DESKTOP
        .set(desktop)
        .map_err(|_| "앱 화면이 이미 열려 있습니다.")?;
    let result = window.run(&crate::interface());
    if let Some(desktop) = DESKTOP.get() {
        desktop.audio.shutdown();
    }
    result
}

pub fn show(json: String) {
    if let Some(desktop) = DESKTOP.get() {
        desktop.show(json);
    }
}

pub fn start_audio(session: u64, source: InputSource, epoch: u64) {
    if let Some(desktop) = DESKTOP.get() {
        desktop.audio.start(session, input(source), epoch, false);
    }
}

pub fn start_standby(session: u64, epoch: u64) {
    if let Some(desktop) = DESKTOP.get() {
        desktop.audio.start(session, Input::Microphone, epoch, true);
    }
}

pub fn set_gate(session: u64, epoch: u64, open: bool) -> Option<i64> {
    DESKTOP.get()?.audio.set_gate(session, epoch, open)
}

pub fn stop_audio(session: u64, source: InputSource, epoch: u64) {
    if let Some(desktop) = DESKTOP.get() {
        desktop.audio.stop(session, input(source), epoch);
    }
}

pub fn freeze_audio(session: u64, source: InputSource, epoch: u64) -> i64 {
    DESKTOP.get().map_or(0, |desktop| {
        desktop.audio.freeze(session, input(source), epoch)
    })
}

#[cfg(feature = "private-cli")]
pub fn consent_cutoff(session: u64, source: InputSource, epoch: u64, _begin: bool) -> Option<i64> {
    DESKTOP
        .get()?
        .audio
        .captured_samples(session, input(source), epoch)
}

pub fn read_audio(session: u64, source: InputSource, epoch: u64, start: i64, end: i64) -> Vec<i16> {
    DESKTOP.get().map_or_else(Vec::new, |desktop| {
        desktop
            .audio
            .read(session, input(source), epoch, start, end)
    })
}

pub fn open_permissions() {
    if let Some(desktop) = DESKTOP.get() {
        desktop.settings(false);
    }
}

pub fn open_microphone_permissions() {
    if let Some(desktop) = DESKTOP.get() {
        desktop.settings(true);
    }
}
