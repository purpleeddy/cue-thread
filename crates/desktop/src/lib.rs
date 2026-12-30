//! Native portable desktop host. The WebView sees a validating UI bridge only.
//! PCM stays in Rust, in bounded per-device rings owned by the session.
#![cfg(any(target_os = "linux", windows, test))]

mod audio;
mod bridge;
mod device;
mod preferences;
mod shortcuts;
mod window;

#[cfg(target_os = "linux")]
#[path = "linux/mod.rs"]
mod native;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod native;
// Native macOS builds use Swift. Keeping the platform-independent tests
// runnable on a Mac avoids needing a physical desktop to test the bridge.
#[cfg(all(test, not(any(target_os = "linux", windows))))]
#[path = "tests/headless.rs"]
mod native;

pub use audio::{Audio, Input, Signal};
pub use device::{Device, InferenceLimits, inference_limits, measure};
#[cfg(windows)]
pub use native::webview_installed;
#[cfg(any(target_os = "linux", windows))]
pub use native::{reveal_record, trash_record};
pub use window::{Desktop, Window, channel};

type Ui = std::sync::Arc<dyn Fn(serde_json::Value) + Send + Sync>;

/// Time since boot excluding sleep and hibernation, on the capture clock.
#[cfg(windows)]
pub fn awake_time() -> std::time::Duration {
    std::time::Duration::from_nanos(audio::loopback::awake_ticks().saturating_mul(100))
}

pub fn session_timestamp(epoch_ms: u64) -> Option<String> {
    use chrono::{DateTime, Local};
    let date = DateTime::from_timestamp(i64::try_from(epoch_ms / 1000).ok()?, 0)?;
    let stamp = date
        .with_timezone(&Local)
        .format("%Y-%m-%d_%H-%M-%S")
        .to_string();
    (stamp.len() == 19 && stamp.is_ascii()).then_some(stamp)
}
