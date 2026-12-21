use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError},
};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::{
    Event,
    capture::Capture,
    models::{Models, StreamTranscript},
};

const SAMPLES_PER_MS: usize = 16;
const FRAME_MS: i64 = 80;
const UPDATE_MS: i64 = 500;
const CATCH_UP_MS: i64 = 3 * UPDATE_MS;
const PAUSE_MS: i64 = 560;
// The translator can refresh a complete clause while the speech gate
// continues to wait for the full endpoint.
const PREVIEW_PAUSE_MS: i64 = 320;
#[cfg(test)]
const PAUSE: Duration = Duration::from_millis(PAUSE_MS as u64);
const CAPTURE_POLL: Duration = Duration::from_millis(35);
const MAX_UTTERANCE_MS: i64 = 12_000;
// Match the native PCM ring. Temporary inference stalls must be allowed to
// catch up while the exact captured samples are still available.
pub(crate) const PCM_WINDOW_MS: i64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSource {
    System,
    Microphone,
}

impl InputSource {
    pub const ALL: [Self; 2] = [Self::System, Self::Microphone];

    pub const fn index(self) -> usize {
        match self {
            Self::System => 0,
            Self::Microphone => 1,
        }
    }

    pub fn from_raw(raw: u32) -> Option<Self> {
        Self::ALL.get(raw as usize).copied()
    }
}

#[derive(Default)]
pub struct AudioFeed {
    available_ms: AtomicI64,
    processed_ms: AtomicI64,
    wake_queued: AtomicBool,
    // A released press must stay readable when a new hardware epoch starts.
    // Ordinary live inputs and replay keep reading their native ring directly.
    pressed: Option<Mutex<VecDeque<i16>>>,
    // A user may switch an ordinary input back on while its last decode
    // is still running. The new hardware epoch replaces the native ring.
    tail: OnceLock<(i64, Vec<i16>)>,
}

impl AudioFeed {
    pub(crate) fn for_press() -> Self {
        Self {
            pressed: Some(Mutex::default()),
            ..Self::default()
        }
    }

    pub(crate) fn append_press(&self, pcm: Vec<i16>) {
        let mut ring = self.pressed.as_ref().expect("press feed").lock().unwrap();
        let samples = pcm.len();
        ring.extend(pcm);
        let remove = ring
            .len()
            .saturating_sub(PCM_WINDOW_MS as usize * SAMPLES_PER_MS);
        ring.drain(..remove);
        self.available_ms
            .fetch_add((samples / SAMPLES_PER_MS) as i64, Ordering::Release);
    }

    /// Called on the event loop between freezing and releasing native capture.
    /// Keep unread audio and the current utterance for a final speaker check.
    pub(crate) fn retain_tail(&self, read: impl Fn(i64, i64) -> Vec<i16>) {
        let end = self.end();
        let processed = self.processed_ms.load(Ordering::Acquire);
        let mut first = (processed - MAX_UTTERANCE_MS)
            .max(end - PCM_WINDOW_MS)
            .max(0);
        let mut pcm = Vec::with_capacity((end - first) as usize * SAMPLES_PER_MS);
        let mut at = first;
        while at < end {
            // Both desktop capture bridges cap a read at 20 seconds.
            let until = at.saturating_add(20_000).min(end);
            let block = read(at, until);
            // Some capture devices can stop between whole milliseconds.
            // Retry only a missing boundary that ASR has already consumed.
            if block.is_empty() && at == first && first == end - PCM_WINDOW_MS && processed > first
            {
                first += 1;
                at = first;
                continue;
            }
            if block.len() != (until - at) as usize * SAMPLES_PER_MS {
                return;
            }
            pcm.extend(block);
            at = until;
        }
        let _ = self.tail.set((first, pcm));
    }

    pub(crate) fn read(&self, start: i64, end: i64, native: impl FnOnce() -> Vec<i16>) -> Vec<i16> {
        let Some(pressed) = &self.pressed else {
            // Capture can detach between checking the cache and reading
            // the old native ring. Retry an empty read against the snapshot.
            if self.tail.get().is_none() {
                let samples = native();
                if !samples.is_empty() {
                    return samples;
                }
            }
            let Some((first, pcm)) = self.tail.get() else {
                return Vec::new();
            };
            if start < *first || start >= end || end > self.end() {
                return Vec::new();
            }
            let position = |ms| (ms - first) as usize * SAMPLES_PER_MS;
            return pcm
                .get(position(start)..position(end))
                .unwrap_or_default()
                .to_vec();
        };
        let ring = pressed.lock().unwrap();
        let first = self.end() - (ring.len() / SAMPLES_PER_MS) as i64;
        if start < first || end > self.end() || end <= start {
            return Vec::new();
        }
        let position = |ms| (ms - first) as usize * SAMPLES_PER_MS;
        ring.range(position(start)..position(end))
            .copied()
            .collect()
    }

    pub fn advance(&self, end_ms: i64) -> bool {
        self.available_ms.fetch_max(end_ms, Ordering::Release) < end_ms
    }

    pub(crate) fn wake(self: &Arc<Self>, queue: &Sender<AsrCommand>) {
        if !self.wake_queued.swap(true, Ordering::AcqRel)
            && queue
                .send(AsrCommand::AudioReady(Arc::clone(self)))
                .is_err()
        {
            self.wake_queued.store(false, Ordering::Release);
        }
    }
    pub(crate) fn end(&self) -> i64 {
        self.available_ms.load(Ordering::Acquire)
    }

    pub(crate) fn processing_lag_ms(&self) -> i64 {
        self.end()
            .saturating_sub(self.processed_ms.load(Ordering::Acquire))
    }
}

pub enum AsrCommand {
    Vocabulary(crate::recognition::Vocabulary),
    AudioReady(Arc<AudioFeed>),
    Warm {
        session: u64,
        bilingual: bool,
        fixed_korean: bool,
        english_captions: bool,
    },
    Enable {
        session: u64,
        source: InputSource,
        epoch: u64,
        feed: Arc<AudioFeed>,
    },
    Disable {
        session: u64,
        source: InputSource,
        epoch: u64,
    },
    /// Consume the committed ring tail before finalizing.
    Finish {
        session: u64,
        source: InputSource,
        epoch: u64,
    },
    Release {
        session: u64,
    },
}

pub enum AsrEvent {
    Warm,
    Drained {
        source: InputSource,
        epoch: u64,
        end_ms: i64,
    },
    Activity {
        source: InputSource,
        epoch: u64,
        speaking: bool,
    },
    PreviewPause {
        source: InputSource,
        epoch: u64,
        id: u64,
    },
    /// The recognizer rejected its own draft after decoding without a hint.
    Withdraw {
        source: InputSource,
        epoch: u64,
        id: u64,
    },
    Transcript {
        source: InputSource,
        epoch: u64,
        id: u64,
        start_ms: i64,
        end_ms: i64,
        is_final: bool,
        text: String,
    },
    DecodeTiming {
        source: InputSource,
        epoch: u64,
        id: u64,
        end_ms: i64,
        samples: usize,
        trailing_quiet_ms: Option<i64>,
        finalizing: bool,
        decoded_chunks: u64,
        elapsed: Duration,
    },
    Error {
        source: Option<InputSource>,
        epoch: u64,
        message: String,
    },
}

pub fn run(
    models: Models,
    queue: Receiver<AsrCommand>,
    events: Sender<Event>,
    active: Arc<AtomicU64>,
    measure_decodes: bool,
    capture: &dyn Capture,
) {
    let mut worker = AsrWorker::new(models);
    worker.measure_decodes = measure_decodes;
    let pcm_wakeups = pcm_wakeups_enabled();
    let emit = |session, event| events.send(Event::Asr { session, event }).is_ok();
    loop {
        worker.synchronize(&active);
        // Bounded control work and one PCM frame per turn prevent either a
        // command burst or a busy input from starving the other input.
        for _ in 0..32 {
            match queue.try_recv() {
                Ok(command) => worker.command(command, &active, &emit),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    worker.release();
                    return;
                }
            }
        }
        if worker.step(
            &active,
            Instant::now(),
            &|session, source, epoch, start, end| {
                capture.read_asr(session, source, epoch, start, end)
            },
            &emit,
        ) {
            continue;
        }
        let command = match worker.wait_duration(Instant::now(), pcm_wakeups) {
            Some(wait) => queue.recv_timeout(wait),
            None => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match command {
            Ok(command) => worker.command(command, &active, &emit),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                worker.release();
                return;
            }
        }
    }
}

pub(crate) fn pcm_wakeups_enabled() -> bool {
    crate::experiments::OPTIONS.audio_wake.as_deref() != Some("poll")
}

// A shared model owns separate SDK stream states, addressed only by source.
// The small interface also lets scheduling tests use PCM without opening a mic.
trait StreamingModel {
    fn set_bilingual(&mut self, _enabled: bool) {}
    fn set_korean(&mut self, _enabled: bool) {}
    fn set_english_captions(&mut self, _enabled: bool) {}
    fn english_captions(&self) -> bool {
        false
    }
    fn configure(&mut self, _v: &crate::recognition::Vocabulary) {}
    fn start_with_history(
        &mut self,
        source: InputSource,
        _history: &[String],
    ) -> Result<(), String> {
        self.start(source)
    }
    fn set_session(&mut self, active: Arc<AtomicU64>, session: u64);
    fn start(&mut self, source: InputSource) -> Result<(), String>;
    fn discard(&mut self, source: InputSource) -> Result<(), String>;
    fn append(
        &mut self,
        source: InputSource,
        pcm: &[i16],
        finish: bool,
        behind: bool,
    ) -> Result<StreamTranscript, String>;
    fn stop(&mut self);
}

impl StreamingModel for Models {
    fn english_captions(&self) -> bool {
        self.english_captions
    }
    fn set_english_captions(&mut self, enabled: bool) {
        Models::set_english_captions(self, enabled);
    }
    fn set_korean(&mut self, enabled: bool) {
        self.set_korean_recognition(enabled);
    }
    fn set_bilingual(&mut self, enabled: bool) {
        self.set_bilingual_recognition(enabled);
    }
    fn configure(&mut self, v: &crate::recognition::Vocabulary) {
        self.set_user_terms(&v.terms);
        self.set_asr_glossary(v.enabled);
    }
    fn start_with_history(
        &mut self,
        source: InputSource,
        history: &[String],
    ) -> Result<(), String> {
        self.stream_start_with_context(source.index() as u32, history)
    }
    fn set_session(&mut self, active: Arc<AtomicU64>, session: u64) {
        self.set_cancellation(active, session);
    }
    fn start(&mut self, source: InputSource) -> Result<(), String> {
        self.stream_start_for(source.index() as u32)
    }
    fn discard(&mut self, source: InputSource) -> Result<(), String> {
        self.stream_discard_for(source.index() as u32)
    }
    fn append(
        &mut self,
        source: InputSource,
        pcm: &[i16],
        finish: bool,
        behind: bool,
    ) -> Result<StreamTranscript, String> {
        self.stream_append_for(source.index() as u32, pcm, finish, behind)
    }
    fn stop(&mut self) {
        Models::stop(self);
    }
}

struct AsrWorker<M> {
    models: M,
    session: Option<u64>,
    warmed: bool,
    lanes: [Option<Lane>; 2],
    epochs: [Option<u64>; 2],
    next_source: usize,
    measure_decodes: bool,
}

impl<M: StreamingModel> AsrWorker<M> {
    fn new(models: M) -> Self {
        Self {
            models,
            session: None,
            warmed: false,
            lanes: [None, None],
            epochs: [None, None],
            next_source: 0,
            measure_decodes: false,
        }
    }

    fn release(&mut self) {
        self.models.stop();
        self.session = None;
        self.warmed = false;
        self.lanes = [None, None];
        self.epochs = [None, None];
        self.next_source = 0;
    }

    fn synchronize(&mut self, active: &AtomicU64) {
        if self
            .session
            .is_some_and(|session| active.load(Ordering::Acquire) != session)
        {
            self.release();
        }
    }

    fn command(
        &mut self,
        command: AsrCommand,
        active: &Arc<AtomicU64>,
        emit: &impl Fn(u64, AsrEvent) -> bool,
    ) {
        self.synchronize(active);
        let session = match &command {
            AsrCommand::Vocabulary(v) => {
                self.models.configure(v);
                return;
            }
            AsrCommand::AudioReady(feed) => {
                // Release the notification before checking the latest PCM.
                feed.wake_queued.swap(false, Ordering::AcqRel);
                return;
            }
            AsrCommand::Warm { session, .. }
            | AsrCommand::Enable { session, .. }
            | AsrCommand::Disable { session, .. }
            | AsrCommand::Finish { session, .. }
            | AsrCommand::Release { session } => *session,
        };
        if matches!(command, AsrCommand::Release { .. }) {
            if self.session == Some(session) {
                self.release();
            }
            return;
        }
        if active.load(Ordering::Acquire) != session {
            return;
        }
        if self.session.is_none() {
            self.session = Some(session);
            if let AsrCommand::Warm {
                bilingual,
                fixed_korean,
                english_captions,
                ..
            } = command
            {
                self.models.set_bilingual(bilingual);
                self.models.set_korean(fixed_korean);
                self.models.set_english_captions(english_captions);
            }
            self.models.set_session(Arc::clone(active), session);
        }
        if let AsrCommand::Finish { source, epoch, .. } = command {
            if let Some(lane) = self.lanes[source.index()].as_mut()
                && lane.epoch == epoch
            {
                lane.finish_requested = true;
            }
            return;
        }
        if let AsrCommand::Disable { source, epoch, .. } = command {
            let previous = &mut self.epochs[source.index()];
            *previous = Some(previous.unwrap_or(epoch).max(epoch));
            if self.lanes[source.index()]
                .as_ref()
                .is_some_and(|lane| lane.epoch == epoch)
            {
                self.lanes[source.index()] = None;
                if let Err(message) = self.models.discard(source) {
                    self.model_failed(session, message, emit);
                }
            }
            return;
        }
        if let AsrCommand::Enable { source, epoch, .. } = &command {
            if self.epochs[source.index()].is_some_and(|previous| *epoch <= previous) {
                return;
            }
            self.epochs[source.index()] = Some(*epoch);
            self.lanes[source.index()] = None;
        }
        if !self.warmed {
            let result = self.models.start(InputSource::System);
            if active.load(Ordering::Acquire) != session {
                self.release();
                return;
            }
            if let Err(message) = result {
                self.model_failed(session, message, emit);
                return;
            }
            self.warmed = true;
            if !emit(session, AsrEvent::Warm) {
                self.release();
                return;
            }
        }
        if let AsrCommand::Enable {
            source,
            epoch,
            feed,
            ..
        } = command
        {
            let result = self.models.start(source);
            if active.load(Ordering::Acquire) != session {
                self.release();
                return;
            }
            if let Err(message) = result {
                self.model_failed(session, message, emit);
                return;
            }
            self.lanes[source.index()] = Some(Lane {
                source,
                epoch,
                feed,
                cursor: 0,
                decoder: Decoder {
                    measure_decodes: self.measure_decodes,
                    ..Decoder::new(source, epoch)
                },
                audio_arrived: Instant::now(),
                finish_requested: false,
                finished: false,
            });
        }
    }

    fn model_failed(
        &mut self,
        session: u64,
        message: String,
        emit: &impl Fn(u64, AsrEvent) -> bool,
    ) {
        // A failed RPC discards the shared recognition worker. Neither lane may use
        // the former SDK state after it is respawned.
        self.models.stop();
        self.warmed = false;
        self.lanes = [None, None];
        emit(
            session,
            AsrEvent::Error {
                source: None,
                epoch: 0,
                message,
            },
        );
    }

    fn step(
        &mut self,
        active: &AtomicU64,
        now: Instant,
        read: &impl Fn(u64, InputSource, u64, i64, i64) -> Vec<i16>,
        emit: &impl Fn(u64, AsrEvent) -> bool,
    ) -> bool {
        self.synchronize(active);
        let Some(session) = self.session else {
            return false;
        };
        for offset in 0..InputSource::ALL.len() {
            let index = (self.next_source + offset) % InputSource::ALL.len();
            let Some(mut lane) = self.lanes[index].take() else {
                continue;
            };
            let feed = Arc::clone(&lane.feed);
            let read_feed = |session, source, epoch, start, end| {
                feed.read(start, end, || read(session, source, epoch, start, end))
            };
            let result = lane.step(&mut self.models, session, now, &read_feed, &|event| {
                active.load(Ordering::Acquire) == session && emit(session, event)
            });
            if active.load(Ordering::Acquire) != session {
                self.release();
                return false;
            }
            match result {
                Ok(progress) => {
                    if lane.finished {
                        emit(
                            session,
                            AsrEvent::Drained {
                                source: lane.source,
                                epoch: lane.epoch,
                                end_ms: lane.cursor,
                            },
                        );
                    } else {
                        self.lanes[index] = Some(lane);
                    }
                    if !progress {
                        continue;
                    }
                }
                Err(LaneFailure::Input(message)) => {
                    emit(
                        session,
                        AsrEvent::Error {
                            source: Some(lane.source),
                            epoch: lane.epoch,
                            message,
                        },
                    );
                }
                Err(LaneFailure::Model(message)) => self.model_failed(session, message, emit),
            }
            self.next_source = (index + 1) % InputSource::ALL.len();
            return true;
        }
        false
    }

    fn wait_duration(&self, now: Instant, pcm_wakeups: bool) -> Option<Duration> {
        let mut lanes = self.lanes.iter().flatten();
        if !pcm_wakeups {
            return lanes.next().map(|_| CAPTURE_POLL);
        }
        lanes
            .filter(|lane| lane.decoder.gate.open || lane.decoder.speaking)
            .map(|lane| lane.remaining_pause(now, lane.feed.end()))
            .min()
    }
}

struct Lane {
    source: InputSource,
    epoch: u64,
    feed: Arc<AudioFeed>,
    cursor: i64,
    decoder: Decoder,
    audio_arrived: Instant,
    finish_requested: bool,
    finished: bool,
}

enum LaneFailure {
    Input(String),
    Model(String),
}

impl Lane {
    fn remaining_pause(&self, now: Instant, end: i64) -> Duration {
        let gate = &self.decoder.gate;
        // When capture stalls on a frame boundary, count trailing quiet
        // once. An unprocessed partial frame could contain new speech.
        let quiet_ms = if self.cursor != end {
            0
        } else if gate.open {
            gate.quiet_ms
        } else {
            self.decoder.quiet_after_split_ms
        };
        let wait = gate
            .pause()
            .saturating_sub(Duration::from_millis(quiet_ms as u64));
        // With one frame left, the silence timer races the very next
        // callback. Allow one old poll interval for delivery jitter only
        // on stalled input. A complete frame or Finish bypasses this timer.
        let frame = Duration::from_millis(gate.settings.frame_ms as u64);
        let wait = if !wait.is_zero() && wait <= frame {
            wait + CAPTURE_POLL
        } else {
            wait
        };
        (self.audio_arrived + wait).saturating_duration_since(now)
    }

    fn step(
        &mut self,
        models: &mut impl StreamingModel,
        session: u64,
        now: Instant,
        read: &impl Fn(u64, InputSource, u64, i64, i64) -> Vec<i16>,
        emit: &impl Fn(AsrEvent) -> bool,
    ) -> Result<bool, LaneFailure> {
        let end = self.feed.end();
        if end.saturating_sub(self.cursor) > PCM_WINDOW_MS {
            return Err(LaneFailure::Input("음성 인식 지연이 60초 오디오 보관 범위를 넘었습니다. 일부 음성을 복구할 수 없어 이 입력을 멈췄습니다. 다른 작업을 줄인 뒤 입력을 다시 켜세요.".into()));
        }
        // Measure each lane on its input clock. A paused microphone must not
        // slow the first updates of an unrelated system utterance.
        self.decoder.behind = end.saturating_sub(self.cursor) >= CATCH_UP_MS;
        let frame_ms = self.decoder.gate.settings.frame_ms;
        if end.saturating_sub(self.cursor) < frame_ms {
            if self.finish_requested {
                if end > self.cursor {
                    let tail = read(session, self.source, self.epoch, self.cursor, end);
                    if tail.len() != (end - self.cursor) as usize * SAMPLES_PER_MS {
                        return Err(LaneFailure::Input(
                            "오디오 버퍼의 마지막 부분을 읽지 못했습니다.".into(),
                        ));
                    }
                    if self.decoder.gate.open {
                        self.decoder.gate.append_tail(&tail);
                    } else if self.decoder.gate.push(self.cursor, &tail) == Frame::Opened {
                        self.decoder.activity(true, emit);
                        if self.decoder.first_stream {
                            self.decoder.first_stream = false;
                        } else {
                            models.start(self.source).map_err(LaneFailure::Model)?;
                        }
                    }
                }
                if self.decoder.gate.open {
                    self.decoder
                        .finish(models, end, true, emit)
                        .map_err(LaneFailure::Model)?;
                } else {
                    self.decoder.activity(false, emit);
                }
                self.cursor = end;
                self.feed.processed_ms.store(end, Ordering::Release);
                self.finished = true;
                return Ok(true);
            }
            // A paused Core Audio source can stop sending PCM entirely.
            if !self.remaining_pause(now, end).is_zero() {
                return Ok(false);
            }
            if !self.decoder.gate.open {
                if !self.decoder.speaking {
                    return Ok(false);
                }
                self.decoder.activity(false, emit);
                return Ok(true);
            }
            if end > self.cursor {
                let tail = read(session, self.source, self.epoch, self.cursor, end);
                if tail.len() != (end - self.cursor) as usize * SAMPLES_PER_MS {
                    return Err(LaneFailure::Input(
                        "오디오 버퍼를 읽지 못했습니다. 이 입력을 다시 켜세요.".into(),
                    ));
                }
                self.decoder.gate.append_tail(&tail);
            }
            self.decoder
                .finish(models, end, true, emit)
                .map_err(LaneFailure::Model)?;
            self.cursor = end;
            self.feed.processed_ms.store(end, Ordering::Release);
            return Ok(true);
        }
        // Read every captured frame in order. Pacing inference to wall time
        // would make any stall permanent; presentation can coalesce hypotheses
        // without slowing down the PCM consumer or losing speech.
        let frame_end = self.cursor + frame_ms;
        let frame = read(session, self.source, self.epoch, self.cursor, frame_end);
        if frame.len() != frame_ms as usize * SAMPLES_PER_MS {
            return Err(LaneFailure::Input(
                "오디오 버퍼를 읽지 못했습니다. 이 입력을 다시 켜세요.".into(),
            ));
        }
        self.audio_arrived = now;
        self.decoder
            .push(models, self.cursor, &frame, emit)
            .map_err(LaneFailure::Model)?;
        self.cursor = frame_end;
        self.feed.processed_ms.store(frame_end, Ordering::Release);
        Ok(true)
    }
}

pub fn replay_pcm(
    pcm: &[i16],
    models: &mut Models,
    emit: impl Fn(AsrEvent) -> bool,
) -> Result<(), String> {
    replay_input(pcm, models, InputSource::System, emit)
}

pub(crate) fn replay_input(
    pcm: &[i16],
    models: &mut Models,
    source: InputSource,
    emit: impl Fn(AsrEvent) -> bool,
) -> Result<(), String> {
    models.stream_start_for(source.index() as u32)?;
    let mut decoder = Decoder::new(source, 0);
    let mut at_ms = 0;
    let frame_ms = decoder.gate.settings.frame_ms;
    let mut frames = pcm.chunks_exact(frame_ms as usize * SAMPLES_PER_MS);
    for frame in &mut frames {
        decoder.push(models, at_ms, frame, &emit)?;
        at_ms += frame_ms;
    }
    if decoder.gate.open {
        decoder.gate.append_tail(frames.remainder());
        decoder.finish(models, (pcm.len() / SAMPLES_PER_MS) as i64, true, &emit)?;
    }
    decoder.activity(false, &emit);
    Ok(())
}

#[path = "system_noise.rs"]
mod system_noise;

struct Decoder {
    behind: bool,
    evidence: system_noise::Evidence,
    late_onset: system_noise::LateOnset,
    response_vad: std::cell::OnceCell<Option<crate::models::MicVad>>,
    source: InputSource,
    epoch: u64,
    gate: SpeechGate,
    next_id: u64,
    first_stream: bool,
    hypothesis: String,
    preview_through_ms: i64,
    ending_repeats: u8,
    technical_drafts: crate::translation::TechnicalDrafts,
    recent: std::collections::VecDeque<(i64, String)>,
    speaking: bool,
    quiet_after_split_ms: i64,
    measure_decodes: bool,
}

impl Decoder {
    fn new(source: InputSource, epoch: u64) -> Self {
        let settings = GateSettings::parse(&crate::experiments::OPTIONS.gate);
        Self {
            behind: false,
            evidence: Default::default(),
            late_onset: Default::default(),
            response_vad: Default::default(),
            source,
            epoch,
            gate: SpeechGate {
                settings,
                microphone: source == InputSource::Microphone,
                vad: (source == InputSource::Microphone || settings.system_vad)
                    .then(crate::models::MicVad::bundled)
                    .flatten(),
                ..Default::default()
            },
            next_id: 1,
            first_stream: true,
            hypothesis: String::new(),
            preview_through_ms: 0,
            ending_repeats: 0,
            technical_drafts: Default::default(),
            recent: Default::default(),
            speaking: false,
            quiet_after_split_ms: 0,
            measure_decodes: false,
        }
    }

    fn push(
        &mut self,
        models: &mut impl StreamingModel,
        at_ms: i64,
        frame: &[i16],
        emit: &impl Fn(AsrEvent) -> bool,
    ) -> Result<(), String> {
        let settings = self.gate.settings;
        match self.gate.push(at_ms, frame) {
            Frame::Silence => {
                // A model-window split does not end actual speech. If its next
                // frames are silent, finish activity after the ordinary pause.
                if self.speaking {
                    self.quiet_after_split_ms += settings.frame_ms;
                    if self.quiet_after_split_ms >= settings.pause_ms {
                        self.activity(false, emit);
                    }
                }
            }
            Frame::Opened => {
                self.quiet_after_split_ms = 0;
                self.activity(true, emit);
                if self.first_stream {
                    self.first_stream = false;
                } else {
                    self.recent
                        .retain(|(end, _)| self.gate.start_ms.saturating_sub(*end) <= 30_000);
                    let recent: Vec<_> = self.recent.iter().map(|(_, s)| s.clone()).collect();
                    models.start_with_history(self.source, &recent)?;
                }
            }
            Frame::End => {
                let speech_ended = self.gate.quiet_ms >= settings.pause_ms;
                self.quiet_after_split_ms = self.gate.quiet_ms;
                return self.finish(models, at_ms + settings.frame_ms, speech_ended, emit);
            }
            // Punctuation on an old window is not evidence about the
            // current speaker. Wait for the normal pause when ASR is behind.
            Frame::Continuing
                if self.preview_through_ms + UPDATE_MS
                    >= at_ms + settings.frame_ms - self.gate.quiet_ms
                    && self
                        .gate
                        .ends_clause(at_ms + settings.frame_ms, &self.hypothesis) =>
            {
                self.quiet_after_split_ms = self.gate.quiet_ms;
                return self.finish(models, at_ms + settings.frame_ms, false, emit);
            }
            Frame::Continuing
                if !self.behind
                    && (self.gate.soft_gap_ms >= 320 || self.ending_repeats > 0)
                    && models.english_captions()
                    && (self.gate.korean_sentence_pause(
                        at_ms + settings.frame_ms,
                        self.preview_through_ms,
                        &self.hypothesis,
                    ) || (self.ending_repeats > 0
                        && self.gate.formal_pause(
                            at_ms + settings.frame_ms,
                            self.preview_through_ms,
                            self.ending_repeats,
                        ))) =>
            {
                // Preserve the actual quiet duration for latency measurement.
                self.quiet_after_split_ms = self.gate.quiet_ms;
                return self.finish(models, at_ms + settings.frame_ms, false, emit);
            }
            Frame::Continuing => {}
        }
        let previous = self.preview_through_ms;
        let end_ms = at_ms + settings.frame_ms;
        if self.gate.open && self.gate.pending.len() >= UPDATE_MS as usize * SAMPLES_PER_MS {
            self.send_result(models, end_ms, false, emit)?;
        }
        // A windowed decoder can hold back seconds of unprocessed audio.
        // Require the decoded prefix to include at least half a frame of
        // this pause. Send at most once per draft during uninterrupted quiet.
        let quiet = self.gate.quiet_ms;
        if !self.behind
            && quiet >= PREVIEW_PAUSE_MS
            && (quiet == PREVIEW_PAUSE_MS || self.preview_through_ms != previous)
            && self.preview_through_ms >= end_ms - quiet + settings.frame_ms / 2
            && self.hypothesis.trim_end().ends_with(['.', '?', '!'])
        {
            emit(AsrEvent::PreviewPause {
                source: self.source,
                epoch: self.epoch,
                id: self.next_id,
            });
        }
        Ok(())
    }

    fn finish(
        &mut self,
        models: &mut impl StreamingModel,
        at_ms: i64,
        speech_ended: bool,
        emit: &impl Fn(AsrEvent) -> bool,
    ) -> Result<(), String> {
        // Report the VAD transition before waiting on the final model decode.
        if speech_ended {
            self.activity(false, emit);
        }
        self.send_result(models, at_ms, true, emit)?;
        self.preview_through_ms = 0;
        self.ending_repeats = 0;
        self.technical_drafts = Default::default();
        self.next_id += 1;
        self.evidence = Default::default();
        self.late_onset = Default::default();
        self.gate.reset();
        Ok(())
    }

    fn activity(&mut self, speaking: bool, emit: &impl Fn(AsrEvent) -> bool) {
        if self.speaking == speaking {
            return;
        }
        self.speaking = speaking;
        emit(AsrEvent::Activity {
            source: self.source,
            epoch: self.epoch,
            speaking,
        });
    }

    fn send_result(
        &mut self,
        models: &mut impl StreamingModel,
        end_ms: i64,
        finish: bool,
        emit: &impl Fn(AsrEvent) -> bool,
    ) -> Result<(), String> {
        let sample_count = if finish {
            self.gate.pending.len()
        } else {
            UPDATE_MS as usize * SAMPLES_PER_MS
        };
        let began = self.measure_decodes.then(Instant::now);
        let speech = models.append(
            self.source,
            &self.gate.pending[..sample_count],
            finish,
            self.behind,
        )?;
        let mut detect = |clip: &[i16]| {
            self.response_vad
                .get_or_init(crate::models::MicVad::bundled);
            let worker = self.response_vad.get_mut()?;
            let detected = worker.as_mut()?.detect_clip(clip);
            if detected.is_none() {
                // A late RPC reply must not be read as the next response.
                *worker = None;
            }
            detected
        };
        let pcm = &self.gate.pending[..sample_count];
        let candidate = if speech.text.is_empty() {
            &speech.stable_text
        } else {
            &speech.text
        };
        let allow = self.source != InputSource::System
            || self.gate.settings.allow_noise
            || self.evidence.allows(pcm)
            || (finish
                && (!speech.text.trim().is_empty() || !speech.stable_text.trim().is_empty())
                && self
                    .evidence
                    .short_response()
                    .is_some_and(|clip| detect(clip).unwrap_or(false)));
        let withheld = self.source == InputSource::System
            && models.english_captions()
            && !self.gate.settings.allow_noise
            && self.hypothesis.is_empty()
            && !self.behind
            && !self.late_onset.allows(pcm, candidate.trim(), detect);
        let mut consumed = sample_count;
        if withheld && !finish {
            // A later spoken word must not release the entire hallucinated
            // prefix. Restart only this lane, keeping 240 ms of onset audio.
            models.discard(self.source)?;
            models.start(self.source)?;
            consumed = sample_count.saturating_sub(240 * SAMPLES_PER_MS);
        }
        let elapsed = began.map(|started| started.elapsed());
        self.gate.pending.drain(..consumed);
        let end_ms = end_ms - (self.gate.pending.len() / SAMPLES_PER_MS) as i64;
        if let Some(elapsed) = elapsed {
            emit(AsrEvent::DecodeTiming {
                source: self.source,
                epoch: self.epoch,
                id: self.next_id,
                end_ms,
                samples: sample_count,
                trailing_quiet_ms: finish.then_some(self.gate.quiet_ms),
                finalizing: finish,
                decoded_chunks: speech.decoded_chunks,
                elapsed,
            });
        }
        if speech.rejected {
            if !self.hypothesis.is_empty() {
                self.hypothesis.clear();
                self.ending_repeats = 0;
                emit(AsrEvent::Withdraw {
                    source: self.source,
                    epoch: self.epoch,
                    id: self.next_id,
                });
            }
            return Ok(());
        }
        if withheld || !allow || (!finish && speech.decoded_chunks == 0) {
            return Ok(());
        }
        let end_ms = end_ms - speech.pending_samples.div_ceil(SAMPLES_PER_MS) as i64;
        let mut best = if speech.text.is_empty() {
            speech.stable_text
        } else {
            speech.text
        };
        if !best.trim().is_empty() {
            if models.english_captions() {
                self.technical_drafts.observe(&mut best);
                if finish {
                    crate::translation::amount::restore_won_spacing(&self.hypothesis, &mut best);
                }
            }
            // Repeated punctuation alone is not a boundary. Only a stable
            // formal Korean ending and a sustained level drop can split early.
            self.ending_repeats = if !finish
                && models.english_captions()
                && self.source == InputSource::System
                && best.ends_with("니다.")
                && best == self.hypothesis
            {
                self.ending_repeats.saturating_add(1)
            } else {
                0
            };
            self.hypothesis = best;
            if !finish {
                self.preview_through_ms = end_ms;
            }
        }
        if !self.hypothesis.is_empty() {
            if finish {
                if crate::translation::topic_change(&self.hypothesis).is_some() {
                    self.recent.clear();
                }
                if self.recent.len() >= 6 {
                    self.recent.pop_front();
                }
                self.recent.push_back((end_ms, self.hypothesis.clone()));
            }
            emit(AsrEvent::Transcript {
                source: self.source,
                epoch: self.epoch,
                id: self.next_id,
                start_ms: self.gate.start_ms,
                end_ms,
                is_final: finish || speech.is_final,
                text: if finish {
                    std::mem::take(&mut self.hypothesis)
                } else {
                    self.hypothesis.clone()
                },
            });
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq, Debug)]
enum Frame {
    Silence,
    Opened,
    Continuing,
    End,
}

// Opt-in comparisons. Parse once per input epoch so lane timing and the
// detector always agree, even when capture stalls or ends between frames.
#[derive(Clone, Copy)]
struct GateSettings {
    allow_noise: bool,
    system_floor: u8,
    normal_hold_ms: i64,
    frame_ms: i64,
    pause_ms: i64,
    system_ms: usize,
    mic_ms: usize,
    early: bool,
    clause_ms: i64,
    system_vad: bool,
    gain_db: u8,
    high_pass_hz: u8,
}

impl Default for GateSettings {
    fn default() -> Self {
        Self {
            allow_noise: false,
            system_floor: 8,
            normal_hold_ms: MAX_UTTERANCE_MS,
            frame_ms: FRAME_MS,
            pause_ms: PAUSE_MS,
            system_ms: 160,
            mic_ms: 320,
            early: false,
            clause_ms: 8_000,
            system_vad: false,
            gain_db: 0,
            high_pass_hz: 0,
        }
    }
}

impl GateSettings {
    fn parse(options: &str) -> Self {
        let mut settings = Self::default();
        for option in options.split(',') {
            match option.trim() {
                "allow_noise" => settings.allow_noise = true,
                "floor36" => settings.system_floor = 36,
                "floor16" => {
                    settings.system_floor = 16;
                    settings.normal_hold_ms = 0;
                }
                "floor8" => settings.normal_hold_ms = 0,
                "hold3" => settings.normal_hold_ms = 3_000,
                "frame40" => settings.frame_ms = 40,
                "system240" => settings.system_ms = 240,
                "system320" => settings.system_ms = 320,
                "mic480" => settings.mic_ms = 480,
                "pause400" => settings.pause_ms = 400,
                "pause720" => settings.pause_ms = 720,
                "early" => settings.early = true,
                "clause6" => settings.clause_ms = 6_000,
                "system_vad" => settings.system_vad = true,
                "gain6" => settings.gain_db = 6,
                "gain12" => settings.gain_db = 12,
                "hp70" => settings.high_pass_hz = 70,
                "hp100" => settings.high_pass_hz = 100,
                _ => {}
            }
        }
        settings
    }
}

#[derive(Default)]
struct SpeechGate {
    settings: GateSettings,
    microphone: bool,
    dc: f64,
    vad: Option<crate::models::MicVad>,
    open: bool,
    start_ms: i64,
    quiet_ms: i64,
    clean_gap_ms: i64,
    soft_gap_ms: i64,
    formal_gap_ms: i64,
    room_level: f64,
    recent_voice_level: f64,
    strong_until_ms: i64,
    silence_ms: i64,
    resume_ms: i64,
    lead_in: Vec<i16>,
    pending: Vec<i16>,
}

fn modulated(pcm: &[i16]) -> bool {
    let mut min = i64::MAX;
    let mut max = 0;
    for block in pcm.as_chunks::<320>().0 {
        let energy: i64 = block.iter().map(|&v| i64::from(v) * i64::from(v)).sum();
        min = min.min(energy);
        max = max.max(energy);
    }
    min != i64::MAX && max * 2 > min * 3
}

impl SpeechGate {
    fn pause(&self) -> Duration {
        Duration::from_millis(self.settings.pause_ms as u64)
    }

    fn filter<'a>(&mut self, pcm: &'a [i16]) -> std::borrow::Cow<'a, [i16]> {
        // Filter only the mic lane's private ASR copy. The ring, speaker
        // analysis and other lane continue to see the original samples.
        if self.microphone && self.settings.high_pass_hz != 0 {
            let alpha = 1.0
                - (-std::f64::consts::TAU * f64::from(self.settings.high_pass_hz) / 16_000.0).exp();
            let filtered = pcm
                .iter()
                .map(|&x| {
                    let x = f64::from(x);
                    self.dc += alpha * (x - self.dc);
                    (x - self.dc).round() as i16
                })
                .collect::<Vec<_>>();
            std::borrow::Cow::Owned(filtered)
        } else {
            std::borrow::Cow::Borrowed(pcm)
        }
    }

    fn append_tail(&mut self, pcm: &[i16]) {
        // The final partial frame bypasses the detector, so a preceding
        // quiet run is not evidence that this turn ended in silence.
        self.quiet_ms = 0;
        let filtered = self.filter(pcm);
        self.pending.extend_from_slice(&filtered);
    }

    fn push(&mut self, at_ms: i64, pcm: &[i16]) -> Frame {
        let filtered = self.filter(pcm);
        let pcm = filtered.as_ref();
        // A 40 or 80 ms frame of i16 samples has an exact integer sum of squares.
        // Accumulate as integers so the compiler can vectorize the frame reduction.
        let power = pcm
            .iter()
            .map(|&sample| {
                let sample = i32::from(sample);
                i64::from(sample * sample)
            })
            .sum::<i64>();
        let level = (power as f64 / pcm.len() as f64).sqrt();
        let margin = if self.open { 1.28 } else { 1.65 };
        // Once normal-volume speech is present, keep the original pause
        // threshold through short gaps. Expire across utterances on this
        // input clock so a quieter speaker can still open the next turn.
        if !self.microphone {
            // A quiet source can follow a loud source after a full pause.
            // Use the same RMS floor as the publication evidence check.
            if level >= 144.0 {
                self.strong_until_ms = at_ms + self.settings.normal_hold_ms;
                self.silence_ms = 0;
                self.resume_ms = 0;
            } else if at_ms < self.strong_until_ms {
                if self.silence_ms >= PAUSE_MS {
                    // One isolated frame after silence is often a click.
                    // The 160 ms lead-in retains both frames on confirmation.
                    self.resume_ms = if level >= 8.0 {
                        self.resume_ms + self.settings.frame_ms
                    } else {
                        0
                    };
                    if self.resume_ms >= 160 {
                        self.strong_until_ms = 0;
                    }
                } else if level < 2.0 {
                    self.silence_ms += self.settings.frame_ms;
                } else {
                    self.silence_ms = 0;
                }
            }
        }
        let cutoff = (self.room_level * margin)
            .max(self.recent_voice_level * 0.06)
            .max(if self.microphone || at_ms < self.strong_until_ms {
                36.0
            } else {
                f64::from(self.settings.system_floor)
            });
        // Never require a loud onset for a soft voice. If the optional worker
        // fails, revert to the energy gate for the rest of this input epoch.
        let speech = self.vad.as_mut().and_then(|vad| vad.detect(pcm));
        if speech.is_none() {
            self.vad = None;
        }
        // Require a changing envelope for quiet onsets. Once open, preserve
        // weak syllables and pauses.
        let audible = speech.unwrap_or_else(|| {
            level >= cutoff && (self.microphone || self.open || level >= 36.0 || modulated(pcm))
        });
        // Preserve the time constants when the frame duration changes.
        let short = self.settings.frame_ms == 40;
        self.recent_voice_level *= if short { 0.975_f64.sqrt() } else { 0.975 };
        if audible {
            self.recent_voice_level = self.recent_voice_level.max(level);
        }
        if !self.open {
            if !audible {
                self.room_level = if short {
                    let retain = 0.9_f64.sqrt();
                    retain * self.room_level + (1.0 - retain) * level
                } else {
                    0.9 * self.room_level + 0.1 * level
                };
                // Keep the onset while the detector accumulates speech evidence.
                let retained = SAMPLES_PER_MS
                    * if speech.is_some() && self.microphone {
                        self.settings.mic_ms
                    } else {
                        self.settings.system_ms
                    };
                self.lead_in.extend_from_slice(pcm);
                // Also trim a longer Silero history on a fallback to energy.
                let excess = self.lead_in.len().saturating_sub(retained);
                self.lead_in.drain(..excess);
                return Frame::Silence;
            }
            self.open = true;
            self.start_ms = at_ms - (self.lead_in.len() / SAMPLES_PER_MS) as i64;
            self.pending.append(&mut self.lead_in);
            self.append_frame(pcm, level, speech == Some(true));
            return Frame::Opened;
        }
        self.append_frame(pcm, level, speech == Some(true));
        let frame_ms = self.settings.frame_ms;
        self.quiet_ms = if audible { 0 } else { self.quiet_ms + frame_ms };
        let duration = at_ms + frame_ms - self.start_ms;
        // A distant microphone or music can keep RMS above the ordinary
        // silence floor. This weaker signal must never end a turn by itself.
        self.formal_gap_ms = if (self.recent_voice_level >= 1800.0
            || (duration >= 8_000 && self.recent_voice_level >= 1200.0))
            && level < self.recent_voice_level * 0.16
        {
            self.formal_gap_ms + frame_ms
        } else {
            0
        };
        self.soft_gap_ms = if self.recent_voice_level >= 1800.0
            && level < (self.recent_voice_level * 0.08).min(300.0)
        {
            self.soft_gap_ms + frame_ms
        } else {
            0
        };
        // A clean gap late in a long system turn is a safer boundary than
        // a forced split in the middle of the next speaker's sentence.
        self.clean_gap_ms = if !audible && level < 8.0 {
            self.clean_gap_ms + frame_ms
        } else {
            0
        };
        let handoff = !self.microphone
            && self.settings.pause_ms == PAUSE_MS
            && at_ms < self.strong_until_ms
            && duration >= 7_200
            && self.quiet_ms >= 400
            && self.clean_gap_ms >= 320;
        if handoff
            || self.quiet_ms >= self.settings.pause_ms
            || duration >= MAX_UTTERANCE_MS
            || (self.settings.early && duration >= MAX_UTTERANCE_MS - 2_000 && self.quiet_ms >= 160)
        {
            Frame::End
        } else {
            Frame::Continuing
        }
    }

    // A brief dip alone is not evidence of a handoff. Only cut a long,
    // loud clause if the recognizer also predicts a complete sentence.
    fn ends_clause(&self, end_ms: i64, text: &str) -> bool {
        !self.microphone
            && self.settings.pause_ms == PAUSE_MS
            && self.quiet_ms >= 160
            && end_ms - self.start_ms - self.quiet_ms >= self.settings.clause_ms
            && self.recent_voice_level >= 1_000.0
            && end_ms < self.strong_until_ms
            && crate::sentences::single_complete_sentence(text)
    }

    fn formal_pause(&self, end_ms: i64, through_ms: i64, repeats: u8) -> bool {
        // Only relax the level-drop window near the forced 12 s boundary,
        // after the same completed sentence has surfaced three times.
        let gap = if repeats >= 2 && end_ms - self.start_ms >= 8_000 {
            240
        } else {
            400
        };
        !self.microphone
            && self.formal_gap_ms >= gap
            && end_ms - self.start_ms >= 5_000
            && through_ms >= end_ms - self.formal_gap_ms
            && end_ms - through_ms <= UPDATE_MS
    }

    fn korean_sentence_pause(&self, end_ms: i64, through_ms: i64, text: &str) -> bool {
        if self.microphone
            || self.soft_gap_ms < 320
            || end_ms - self.start_ms < 4_000
            || through_ms < end_ms - self.soft_gap_ms
            || !text.ends_with(['.', '!', '?'])
        {
            return false;
        }
        // A rising Korean question followed by a dip often marks a speaker
        // handoff. Declaratives in continuous speech are too ambiguous.
        let body = text.trim_end_matches(['.', '!', '?']);
        [
            "나요",
            "까요",
            "습니까",
            "합니까",
            "인가요",
            "는지요",
            "신가요",
        ]
        .iter()
        .any(|ending| body.ends_with(ending))
    }

    fn append_frame(&mut self, pcm: &[i16], level: f64, confirmed: bool) {
        // Only boost Silero-confirmed speech. Leave lead-in, pauses, the noise
        // floor and already loud or near-clipped frames at unity gain.
        if self.settings.gain_db != 0 && confirmed && (36.0..1000.0).contains(&level) {
            let peak = pcm.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0);
            let gain = 10.0_f64
                .powf(f64::from(self.settings.gain_db) / 20.0)
                .min(1000.0 / level)
                .min(31_000.0 / f64::from(peak.max(1)));
            if gain > 1.0 {
                self.pending
                    .extend(pcm.iter().map(|&x| (f64::from(x) * gain).round() as i16));
                return;
            }
        }
        self.pending.extend_from_slice(pcm);
    }

    fn reset(&mut self) {
        self.open = false;
        self.quiet_ms = 0;
        self.clean_gap_ms = 0;
        self.soft_gap_ms = 0;
        self.formal_gap_ms = 0;
        self.recent_voice_level = 0.0;
        self.pending.clear();
        self.lead_in.clear();
    }
}

#[cfg(test)]
#[path = "gate_probe.rs"]
mod gate_probe;

#[cfg(test)]
#[path = "tests/live.rs"]
mod tests;
