use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
    sync::{OnceLock, mpsc::Sender},
};

use crate::{Event, Request, live::InputSource};

type UiCallback = extern "C" fn(*const c_char);
type AudioCallback = extern "C" fn(u64, u32, u64, *const c_char);

unsafe extern "C" {
    fn ct_prefers_korean() -> bool;
    fn ct_recording_default() -> bool;
    fn ct_save_recording_default(enabled: bool);
    fn ct_window_run(html: *const c_char, callback: UiCallback, companion: bool);
    fn ct_window_stop();
    fn ct_window_send(json: *const c_char);
    fn ct_open_audio_settings();
    fn ct_open_microphone_settings();
    fn ct_session_timestamp(epoch_ms: u64, buffer: *mut u8, capacity: usize) -> isize;
    fn ct_reveal_record(path: *const c_char);
    fn ct_trash_record(path: *const c_char) -> i32;
    fn ct_audio_start(
        session: u64,
        source: u32,
        epoch: u64,
        streaming: bool,
        callback: AudioCallback,
    );
    fn ct_audio_standby(session: u64, epoch: u64, callback: AudioCallback);
    fn ct_audio_gate(session: u64, epoch: u64, open: bool) -> i64;
    fn ct_audio_stop(session: u64, source: u32, epoch: u64);
    fn ct_audio_freeze(session: u64, source: u32, epoch: u64) -> i64;
    #[cfg(feature = "private-cli")]
    fn ct_audio_consent_cutoff(session: u64, source: u32, epoch: u64, begin: bool) -> i64;
    fn ct_audio_pcm(
        session: u64,
        source: u32,
        epoch: u64,
        start_ms: i64,
        end_ms: i64,
        output: *mut i16,
        capacity: usize,
    ) -> isize;
}

static EVENTS: OnceLock<Sender<Event>> = OnceLock::new();

pub fn run(events: Sender<Event>) {
    run_window(events, false);
}

pub fn run_companion(events: Sender<Event>) {
    run_window(events, true);
}

fn run_window(events: Sender<Event>, companion: bool) {
    EVENTS
        .set(events)
        .expect("The native window only runs once");
    let html = crate::interface();
    let html = CString::new(html).expect("The bundled page is text");
    // AppKit's event loop must run on the main thread.
    unsafe { ct_window_run(html.as_ptr(), ui_event, companion) };
}

pub fn stop_window() {
    // The native adapter schedules AppKit shutdown on the main thread.
    unsafe { ct_window_stop() };
}

pub fn show(json: String) {
    if let Ok(json) = CString::new(json) {
        // The native adapter copies the string before dispatching to AppKit.
        unsafe { ct_window_send(json.as_ptr()) };
    }
}

pub fn start_audio(session: u64, source: InputSource, epoch: u64) {
    // The function pointer is static. The callback copies its payload before returning.
    unsafe { ct_audio_start(session, source.index() as u32, epoch, false, audio_event) };
}

#[cfg(feature = "private-cli")]
pub fn start_streaming_audio(session: u64, source: InputSource, epoch: u64) {
    // Only the PCM notification cadence changes. The callback and lifetime are identical.
    unsafe { ct_audio_start(session, source.index() as u32, epoch, true, audio_event) };
}

pub fn start_standby(session: u64, epoch: u64) {
    // The callback and the session/epoch lifetime match ct_audio_start.
    unsafe { ct_audio_standby(session, epoch, audio_event) }
}

pub fn set_gate(session: u64, epoch: u64, open: bool) -> Option<i64> {
    // Swift serializes gate transitions with the microphone sample clock.
    let end = unsafe { ct_audio_gate(session, epoch, open) };
    (end >= 0).then_some(end)
}

pub fn stop_audio(session: u64, source: InputSource, epoch: u64) {
    unsafe { ct_audio_stop(session, source.index() as u32, epoch) };
}

pub fn freeze_audio(session: u64, source: InputSource, epoch: u64) -> i64 {
    unsafe { ct_audio_freeze(session, source.index() as u32, epoch) }
}

#[cfg(feature = "private-cli")]
pub fn consent_cutoff(session: u64, source: InputSource, epoch: u64, begin: bool) -> Option<i64> {
    let samples = unsafe { ct_audio_consent_cutoff(session, source.index() as u32, epoch, begin) };
    (samples >= 0).then_some(samples)
}

pub fn read_audio(
    session: u64,
    source: InputSource,
    epoch: u64,
    start_ms: i64,
    end_ms: i64,
) -> Vec<i16> {
    let count = end_ms.saturating_sub(start_ms).clamp(0, 20_000) as usize * 16;
    let mut samples = vec![0_i16; count];
    // Swift writes synchronously into at most count initialized i16 slots.
    let read = unsafe {
        ct_audio_pcm(
            session,
            source.index() as u32,
            epoch,
            start_ms,
            end_ms,
            samples.as_mut_ptr(),
            count,
        )
    };
    samples.truncate((read.max(0) as usize).min(count));
    samples
}

pub fn open_permissions() {
    unsafe { ct_open_audio_settings() };
}

pub fn open_microphone_permissions() {
    unsafe { ct_open_microphone_settings() };
}

pub fn session_timestamp(epoch_ms: u64) -> Option<String> {
    let mut stamp = [0_u8; 19];
    // The formatter borrows the byte buffer only for this synchronous call.
    let written = unsafe { ct_session_timestamp(epoch_ms, stamp.as_mut_ptr(), stamp.len()) };
    (written == stamp.len() as isize && stamp.is_ascii())
        .then(|| String::from_utf8(stamp.to_vec()).expect("The timestamp is ASCII"))
}

pub fn reveal_record(path: &Path) {
    if let Ok(path) = CString::new(path.as_os_str().as_encoded_bytes()) {
        // The bridge copies the path before dispatching to AppKit.
        unsafe { ct_reveal_record(path.as_ptr()) };
    }
}

pub fn trash_record(path: &Path) -> bool {
    // The bridge consumes the borrowed C string synchronously.
    CString::new(path.as_os_str().as_encoded_bytes())
        .is_ok_and(|path| unsafe { ct_trash_record(path.as_ptr()) == 1 })
}

fn message(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    // Each native callback keeps its NUL-terminated string alive for this call.
    unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned()
}

extern "C" fn ui_event(pointer: *const c_char) {
    if let Some(events) = EVENTS.get()
        && let Ok(request) = serde_json::from_str::<Request>(&message(pointer))
    {
        let _ = events.send(Event::Ui(request));
    }
}

extern "C" fn audio_event(session: u64, source: u32, epoch: u64, pointer: *const c_char) {
    if let Some(events) = EVENTS.get()
        && let Some(source) = InputSource::from_raw(source)
        && let Ok(event) = serde_json::from_str(&message(pointer))
    {
        let _ = events.send(Event::Audio {
            session,
            source,
            epoch,
            event,
        });
    }
}

pub fn prefers_korean() -> bool {
    unsafe { ct_prefers_korean() }
}

pub fn recording_default() -> bool {
    unsafe { ct_recording_default() }
}

pub fn save_recording_default(enabled: bool) {
    unsafe { ct_save_recording_default(enabled) }
}
