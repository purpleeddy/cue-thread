//! Session and recognition workers share one audio source and the same epoch checks.
use crate::{live::InputSource, platform};

pub(crate) trait Capture: Send + Sync {
    fn start_audio(&self, session: u64, source: InputSource, epoch: u64);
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
    fn start_audio(&self, session: u64, source: InputSource, epoch: u64) {
        platform::start_audio(session, source, epoch)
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
