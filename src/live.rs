use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError},
};
use std::time::{Duration, Instant};

use crate::{
    Event,
    capture::Capture,
    models::{Models, StreamTranscript},
};

const CATCH_UP_MS: i64 = 3 * UPDATE_MS;
// The translator can refresh a complete clause while the speech gate
// continues to wait for the full endpoint.
const PREVIEW_PAUSE_MS: i64 = 320;
#[cfg(test)]
const PAUSE: Duration = Duration::from_millis(PAUSE_MS as u64);
const CAPTURE_POLL: Duration = Duration::from_millis(35);
// Match the native PCM ring. Temporary inference stalls must be allowed to
// catch up while the exact captured samples are still available.
pub(crate) const PCM_WINDOW_MS: i64 = 60_000;

include!("input_source.rs");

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
    Warm {
        whisper: bool,
    },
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
        filtered_tail: bool,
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
    fn whisper(&self) -> bool {
        false
    }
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
    fn forget_audio(&mut self, _source: InputSource) {}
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
    fn whisper(&self) -> bool {
        self.whisper_selected()
    }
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
    #[cfg(target_os = "macos")]
    fn forget_audio(&mut self, source: InputSource) {
        self.forget_stream_audio(source.index() as u32);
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
            if !emit(
                session,
                AsrEvent::Warm {
                    whisper: self.models.whisper(),
                },
            ) {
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
                        self.models.forget_audio(lane.source);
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
                    // Drop the local copy without an RPC that could fail the other input.
                    self.models.forget_audio(lane.source);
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
        let remaining_ms = end - frame_end;
        let final_tail = (self.finish_requested && remaining_ms < frame_ms)
            .then_some(remaining_ms as usize * SAMPLES_PER_MS);
        self.decoder
            .push(models, self.cursor, &frame, final_tail, emit)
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
        decoder.push(models, at_ms, frame, None, &emit)?;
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

enum Boundary {
    Pause,
    Noise,
    WindowLimit,
}

struct Decoder {
    behind: bool,
    windowed: bool,
    whisper_pauses: bool,
    boundary: Boundary,
    noise_gap: system_noise::NoiseGap,
    evidence: system_noise::Evidence,
    late_onset: system_noise::LateOnset,
    response_vad: std::cell::OnceCell<Option<crate::models::MicVad>>,
    source: InputSource,
    epoch: u64,
    gate: SpeechGate,
    next_id: u64,
    first_stream: bool,
    draft: SpeechDraft,
    recent: std::collections::VecDeque<(i64, String)>,
    speaking: bool,
    quiet_after_split_ms: i64,
    measure_decodes: bool,
    gap_check_time: Duration,
}

impl Decoder {
    fn new(source: InputSource, epoch: u64) -> Self {
        let settings = GateSettings::parse(&crate::experiments::OPTIONS.gate);
        Self {
            behind: false,
            windowed: false,
            whisper_pauses: false,
            boundary: Boundary::Pause,
            noise_gap: Default::default(),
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
            draft: SpeechDraft::default(),
            recent: Default::default(),
            speaking: false,
            quiet_after_split_ms: 0,
            measure_decodes: false,
            gap_check_time: Duration::ZERO,
        }
    }

    fn push(
        &mut self,
        models: &mut impl StreamingModel,
        at_ms: i64,
        frame: &[i16],
        final_tail: Option<usize>,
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
                    self.whisper_pauses = self.source == InputSource::System
                        && settings == GateSettings::default()
                        && models.english_captions()
                        && models.whisper();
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
            Frame::Continuing => {
                let end_ms = at_ms + settings.frame_ms;
                let ended = self.draft.ends_turn(
                    &self.gate,
                    end_ms,
                    models.english_captions(),
                    self.behind,
                );
                if ended || self.whisper_pauses && self.whisper_pause(end_ms, frame) {
                    let noise = !ended && self.gate.quiet_ms == 0;
                    self.quiet_after_split_ms = self.gate.quiet_ms;
                    self.finish(models, end_ms, false, emit)?;
                    if noise {
                        self.boundary = Boundary::Noise;
                    }
                    return Ok(());
                }
            }
        }
        let previous = self.draft.preview_through_ms;
        let end_ms = at_ms + settings.frame_ms;
        if self.gate.open && self.gate.pending.len() >= UPDATE_MS as usize * SAMPLES_PER_MS {
            // Finish is already queued and this was the last complete frame.
            // Let the final RPC include the tail instead of decoding twice.
            if self.windowed
                && final_tail
                    .is_some_and(|tail| self.gate.pending.len() + tail <= crate::recognizer::RATE)
            {
                return Ok(());
            }
            self.send_result(models, end_ms, false, emit)?;
        }
        // A windowed decoder can hold back seconds of unprocessed audio.
        // Require the decoded prefix to include at least half a frame of
        // this pause. Send at most once per draft during uninterrupted quiet.
        let quiet = self.gate.quiet_ms;
        if !self.behind
            && quiet >= PREVIEW_PAUSE_MS
            && (quiet == PREVIEW_PAUSE_MS || self.draft.preview_through_ms != previous)
            && self.draft.preview_through_ms >= end_ms - quiet + settings.frame_ms / 2
            && self.draft.hypothesis.trim_end().ends_with(['.', '?', '!'])
        {
            emit(AsrEvent::PreviewPause {
                source: self.source,
                epoch: self.epoch,
                id: self.next_id,
            });
        }
        Ok(())
    }

    fn whisper_pause(&mut self, end_ms: i64, frame: &[i16]) -> bool {
        let gate = &self.gate;
        let quiet = gate.quiet_ms > 0;
        let has_draft = !self.draft.hypothesis.is_empty();
        if self.behind || quiet != has_draft {
            self.noise_gap.reset();
            return false;
        }
        // A quiet gap can arrive between two expensive Whisper decodes.
        // An unfinished negative or quantity must stay with its complement.
        self.noise_gap.observe(gate, end_ms, frame, |clip| {
            if quiet
                && (self.draft.preview_through_ms + 2 * UPDATE_MS < end_ms - gate.quiet_ms
                    || !crate::sentences::korean_pause_candidate(&self.draft.hypothesis))
            {
                return None;
            }
            // Detector time belongs to this lane's next decode, including
            // the cost of starting the worker on its first use.
            let start = self.measure_decodes.then(Instant::now);
            let speech = detect_clip(&mut self.response_vad, clip);
            if let Some(start) = start {
                self.gap_check_time += start.elapsed();
            }
            speech
        })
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
        self.boundary = if at_ms - self.gate.start_ms >= MAX_UTTERANCE_MS {
            Boundary::WindowLimit
        } else {
            Boundary::Pause
        };
        self.draft = SpeechDraft::default();
        self.next_id += 1;
        self.evidence = Default::default();
        self.late_onset = Default::default();
        self.noise_gap.reset();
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
        let mut detect = |clip: &[i16]| detect_clip(&mut self.response_vad, clip);
        let pcm = &self.gate.pending[..sample_count];
        let candidate = if speech.text.is_empty() {
            &speech.stable_text
        } else {
            &speech.text
        };
        let tail = finish
            && self.whisper_pauses
            && !self.behind
            && self.draft.hypothesis.is_empty()
            && self.recent.back().is_some_and(|(end, text)| {
                *end == self.gate.start_ms && text.chars().any(|c| ('가'..='힣').contains(&c))
            })
            && self.evidence.unvoiced_tail(
                pcm,
                candidate,
                end_ms - self.gate.start_ms,
                matches!(self.boundary, Boundary::WindowLimit),
                &mut detect,
            );
        let allow = !tail
            && (self.source != InputSource::System
                || self.gate.settings.allow_noise
                || self.evidence.allows(pcm)
                || (finish
                    && (!speech.text.trim().is_empty() || !speech.stable_text.trim().is_empty())
                    && self
                        .evidence
                        .short_response()
                        .is_some_and(|clip| detect(clip).unwrap_or(false))));
        // The energy gate may immediately reopen on the same steady sound.
        // Wait for voice before showing a Latin draft. Keep every sample in
        // the decoder so the first real syllable retains its acoustic context.
        let short = end_ms - self.gate.start_ms <= 1500;
        let after_noise = matches!(self.boundary, Boundary::Noise) && !finish && short;
        // A forced language can turn a cough into a plausible English phrase.
        // Reuse the onset detector for an unresolved short final on either target.
        let uncertain = finish && short && speech.uncertain_language;
        if (after_noise || uncertain) && !candidate.trim().is_empty() {
            self.late_onset.require_voice();
        }
        let withheld = self.source == InputSource::System
            && (models.english_captions()
                || uncertain
                || (short && !speech.windowed && candidate.is_empty()))
            && !self.gate.settings.allow_noise
            && self.draft.hypothesis.is_empty()
            && !self.behind
            && !self.late_onset.allows(pcm, candidate.trim(), detect);
        let mut consumed = sample_count;
        let restart = withheld && !finish && !after_noise;
        if restart {
            // A later spoken word must not release the entire hallucinated
            // prefix. Restart only this lane, keeping 240 ms of onset audio.
            models.discard(self.source)?;
            models.start(self.source)?;
            consumed = sample_count.saturating_sub(240 * SAMPLES_PER_MS);
        }
        // A new or restarted stream must establish its own packet policy.
        self.windowed = speech.windowed && !finish && !restart;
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
                filtered_tail: tail,
                decoded_chunks: speech.decoded_chunks,
                elapsed: elapsed + std::mem::take(&mut self.gap_check_time),
            });
        }
        if speech.rejected {
            if !self.draft.hypothesis.is_empty() {
                self.draft.hypothesis.clear();
                self.draft.ending_repeats = 0;
                emit(AsrEvent::Withdraw {
                    source: self.source,
                    epoch: self.epoch,
                    id: self.next_id,
                });
            }
            return Ok(());
        }
        if withheld || !allow {
            return Ok(());
        }
        let Some(end_ms) = speech.decoded_end_ms(end_ms) else {
            return Ok(());
        };
        let best = if speech.text.is_empty() {
            speech.stable_text
        } else {
            speech.text
        };
        if !finish && models.english_captions() && best.trim().is_empty() {
            return Ok(());
        }
        self.draft.observe(
            best,
            end_ms,
            finish,
            models.english_captions(),
            self.source == InputSource::System,
        );
        if !self.draft.hypothesis.is_empty() {
            if finish {
                if crate::translation::topic_change(&self.draft.hypothesis).is_some() {
                    self.recent.clear();
                }
                if self.recent.len() >= 6 {
                    self.recent.pop_front();
                }
                self.recent
                    .push_back((end_ms, self.draft.hypothesis.clone()));
            }
            emit(AsrEvent::Transcript {
                source: self.source,
                epoch: self.epoch,
                id: self.next_id,
                start_ms: self.gate.start_ms,
                end_ms,
                is_final: finish || speech.is_final,
                text: if finish {
                    std::mem::take(&mut self.draft.hypothesis)
                } else {
                    self.draft.hypothesis.clone()
                },
            });
        }
        Ok(())
    }
}

fn detect_clip(
    vad: &mut std::cell::OnceCell<Option<crate::models::MicVad>>,
    clip: &[i16],
) -> Option<bool> {
    vad.get_or_init(crate::models::MicVad::bundled);
    let worker = vad.get_mut()?;
    let detected = worker.as_mut()?.detect_clip(clip);
    if detected.is_none() {
        // A late RPC reply must not be read as the next response.
        *worker = None;
    }
    detected
}

include!("speech_gate.rs");

#[cfg(test)]
#[path = "gate_probe.rs"]
mod gate_probe;

#[cfg(test)]
#[path = "tests/live.rs"]
mod tests;
