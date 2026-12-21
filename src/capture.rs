//! Session and recognition workers share one audio source and the same epoch checks.
use crate::{live::InputSource, platform};
use std::time::Instant;

pub(crate) trait Capture: Send + Sync {
    // Only compare these instants within one capture's media timeline.
    // Worker deadlines and replay pacing still use the event loop clock.
    fn media_time(&self, now: Instant) -> Instant {
        now
    }
    fn start_audio(&self, session: u64, source: InputSource, epoch: u64);
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    fn start_streaming_audio(&self, session: u64, source: InputSource, epoch: u64) {
        self.start_audio(session, source, epoch)
    }
    // Standby opens the hardware with the gate closed. Positions count only
    // committed microphone samples, even across multiple holds.
    fn start_standby(&self, _session: u64, _epoch: u64) -> bool {
        // A backend without a gate must never open a live microphone here.
        false
    }
    fn set_gate(&self, _session: u64, _epoch: u64, _open: bool) -> Option<i64> {
        None
    }
    // Begin marks a fresh opt-in. Some devices cannot give a safe sample
    // position until they deliver a timestamped post-consent buffer.
    #[cfg(feature = "private-cli")]
    fn consent_cutoff(
        &self,
        _session: u64,
        _source: InputSource,
        _epoch: u64,
        _begin: bool,
    ) -> Option<i64> {
        None
    }
    fn read_audio(
        &self,
        session: u64,
        source: InputSource,
        epoch: u64,
        start_ms: i64,
        end_ms: i64,
    ) -> Vec<i16>;

    // Only ASR advances the recognition cursor. Recording and speaker reads
    // may request the same range before or after the recognizer.
    fn read_asr(
        &self,
        session: u64,
        source: InputSource,
        epoch: u64,
        start: i64,
        end: i64,
    ) -> Vec<i16> {
        self.read_audio(session, source, epoch, start, end)
    }

    // Finite media sources signal EOF independently of the native stop handshake.
    fn stop_audio(&self, _session: u64, _source: InputSource, _epoch: u64) {}
    fn freeze_audio(&self, _session: u64, _source: InputSource, _epoch: u64) -> i64 {
        0
    }
}

pub(crate) struct Native;
impl Capture for Native {
    #[cfg(windows)]
    fn media_time(&self, now: Instant) -> Instant {
        use std::{sync::OnceLock, time::Duration};
        // WASAPI and the microphone emit no audio during suspend. A new
        // press, device, or automatic translation must use that same clock.
        static BASE: OnceLock<(Instant, Duration)> = OnceLock::new();
        let &(origin, awake) = BASE.get_or_init(|| (now, cue_desktop::awake_time()));
        origin + cue_desktop::awake_time().saturating_sub(awake)
    }
    fn start_standby(&self, session: u64, epoch: u64) -> bool {
        platform::start_standby(session, epoch);
        true
    }
    fn set_gate(&self, session: u64, epoch: u64, open: bool) -> Option<i64> {
        platform::set_gate(session, epoch, open)
    }
    #[cfg(feature = "private-cli")]
    fn consent_cutoff(
        &self,
        session: u64,
        source: InputSource,
        epoch: u64,
        begin: bool,
    ) -> Option<i64> {
        platform::consent_cutoff(session, source, epoch, begin)
    }
    fn start_audio(&self, session: u64, source: InputSource, epoch: u64) {
        platform::start_audio(session, source, epoch)
    }
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    fn start_streaming_audio(&self, session: u64, source: InputSource, epoch: u64) {
        platform::start_streaming_audio(session, source, epoch)
    }
    fn read_audio(
        &self,
        session: u64,
        source: InputSource,
        epoch: u64,
        start_ms: i64,
        end_ms: i64,
    ) -> Vec<i16> {
        platform::read_audio(session, source, epoch, start_ms, end_ms)
    }
    fn stop_audio(&self, session: u64, source: InputSource, epoch: u64) {
        platform::stop_audio(session, source, epoch)
    }
    fn freeze_audio(&self, session: u64, source: InputSource, epoch: u64) -> i64 {
        platform::freeze_audio(session, source, epoch)
    }
}

#[cfg(test)]
pub(super) struct Silent;
#[cfg(test)]
impl Capture for Silent {
    fn start_audio(&self, _session: u64, _source: InputSource, _epoch: u64) {}
    #[cfg(feature = "private-cli")]
    fn consent_cutoff(&self, _: u64, _: InputSource, _: u64, _: bool) -> Option<i64> {
        Some(0)
    }
    fn read_audio(
        &self,
        _session: u64,
        _source: InputSource,
        _epoch: u64,
        _start_ms: i64,
        _end_ms: i64,
    ) -> Vec<i16> {
        Vec::new()
    }
}
