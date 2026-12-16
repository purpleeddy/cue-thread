//! Session state is mutated only on the event loop. Workers return tagged results.
use crate::{
    Event, TranslationCommand,
    captions::{AudioEvent, Captions},
    capture::Capture,
    live::{self, AsrCommand, AsrEvent, AudioFeed, InputSource},
    sentences::{Piece, SentenceAssembler},
    speaker_engine, speakers, translation,
};
use serde::Serialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{Sender, SyncSender},
    },
    time::{Duration, Instant},
};

pub(super) const PCM_TIMEOUT: Duration = Duration::from_secs(3);
const ASR_BACKLOG_MS: i64 = 2_000;
const FINISH_TIMEOUT: Duration =
    Duration::from_secs(if cfg!(target_os = "macos") { 5 } else { 15 });
const COLD_FINISH_TIMEOUT: Duration =
    Duration::from_secs(if cfg!(target_os = "macos") { 12 } else { 45 });

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Idle,
    Starting,
    Live,
    Finishing,
    Stopped,
    Error,
}

impl Phase {
    pub(super) fn session_active(self) -> bool {
        matches!(self, Self::Starting | Self::Live | Self::Finishing)
    }

    fn processes_audio(self) -> bool {
        matches!(self, Self::Live | Self::Finishing)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum InputPhase {
    Off,
    Ready,
    Starting,
    Active,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum InputSignal {
    Waiting,
    Quiet,
    Speech,
    Stalled,
}

#[derive(Serialize)]
pub(super) struct InputLane {
    pub(super) enabled: bool,
    pub(super) state: InputPhase,
    pub(super) signal: InputSignal,
    #[serde(skip)]
    pub(super) last_pcm: Option<Instant>,
    #[serde(skip)]
    pub(super) epoch: u64,
    #[serde(skip)]
    pub(super) offset_ms: i64,
    #[serde(skip)]
    pub(super) feed: Option<Arc<AudioFeed>>,
    #[serde(skip)]
    pub(super) speaker: SpeakerCursor,
    #[serde(skip)]
    pub(super) awaiting_asr_drain: bool,
    #[serde(skip)]
    pub(super) sentences: SentenceAssembler,
    #[serde(skip)]
    pub(super) issue: Option<(&'static str, String)>,
}

#[derive(Default)]
pub(super) struct SpeakerCursor {
    next_ms: i64,
    in_flight: bool,
    eof: bool,
    pub(super) committed_ms: i64,
    spans: Vec<speakers::SpeechSpan>,
}

impl InputLane {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            state: if enabled {
                InputPhase::Ready
            } else {
                InputPhase::Off
            },
            signal: InputSignal::Waiting,
            last_pcm: None,
            epoch: 0,
            offset_ms: 0,
            feed: None,
            speaker: SpeakerCursor::default(),
            awaiting_asr_drain: false,
            sentences: SentenceAssembler::default(),
            issue: None,
        }
    }
}

pub(super) struct TranslationDispatch {
    pub(super) id: u64,
    pub(super) revision: u64,
    pub(super) is_final: bool,
    pub(super) source_bytes: usize,
    pub(super) context_turns: usize,
}

pub(super) struct Pipeline {
    pub(super) capture: Arc<dyn Capture>,
    pub(super) changed: bool,
    pub(super) phase: Phase,
    pub(super) status: String,
    pub(super) capture_issue: Option<(&'static str, String)>,
    pub(super) translation_error: Option<String>,
    pub(super) session: u64,
    pub(super) captions: Captions,
    pub(super) inputs: [InputLane; 2],
    capture_epoch: u64,
    pub(super) active: Arc<AtomicU64>,
    pub(super) asr: Sender<AsrCommand>,
    pub(super) translator: Sender<TranslationCommand>,
    speaker_jobs: SyncSender<speakers::Command>,
    pub(super) speaker_notice: String,
    pub(super) speaker_timeline: bool,
    pub(super) speaker_corroboration: bool,
    coalesce_previews: bool,
    pcm_wakeups: bool,
    lag_started: Option<Instant>,
    pub(super) sustained_lag: bool,
    pub(super) translation_warm: bool,
    pub(super) translating: Option<u64>,
    pub(super) started_at: Option<Instant>,
    stop_deadline: Option<Instant>,
    pub(super) stop_timed_out: bool,
    pub(super) elapsed_ms: u64,
}

impl Pipeline {
    pub(super) fn new(
        active: Arc<AtomicU64>,
        asr: Sender<AsrCommand>,
        translator: Sender<TranslationCommand>,
        speaker_jobs: SyncSender<speakers::Command>,
        capture: Arc<dyn Capture>,
    ) -> Self {
        Self {
            capture,
            changed: false,
            phase: Phase::Idle,
            status: String::new(),
            capture_issue: None,
            translation_error: None,
            session: 0,
            captions: Captions::default(),
            inputs: [InputLane::new(true), InputLane::new(false)],
            capture_epoch: 0,
            active,
            asr,
            translator,
            speaker_jobs,
            speaker_notice: String::new(),
            speaker_timeline: speaker_engine::timeline_models().is_some(),
            speaker_corroboration: crate::experiments::OPTIONS.speaker.as_deref()
                == Some("corroborate"),
            coalesce_previews: crate::experiments::OPTIONS.previews.as_deref() != Some("immediate"),
            pcm_wakeups: live::pcm_wakeups_enabled(),
            lag_started: None,
            sustained_lag: false,
            translation_warm: false,
            translating: None,
            started_at: None,
            stop_deadline: None,
            stop_timed_out: false,
            elapsed_ms: 0,
        }
    }

    pub(super) fn handle(
        &mut self,
        event: Event,
        now: Instant,
        meter: impl FnOnce(InputSource, u16),
    ) {
        match event {
            Event::Audio {
                session,
                source,
                epoch,
                event,
            } if matches!(self.phase, Phase::Starting | Phase::Live) && session == self.session => {
                if !self.handle_audio(source, epoch, event, now, meter) {
                    return;
                }
            }
            Event::Asr { session, event }
                if session == self.session && self.phase.session_active() =>
            {
                match event {
                    AsrEvent::Warm if self.phase == Phase::Starting => {
                        self.phase = Phase::Live;
                        self.update_input_status();
                    }
                    AsrEvent::Activity {
                        source,
                        epoch,
                        speaking,
                    } if self.input_active(source, epoch) => {
                        let lane = &mut self.inputs[source.index()];
                        lane.signal = if speaking {
                            InputSignal::Speech
                        } else {
                            InputSignal::Quiet
                        };
                    }
                    AsrEvent::Transcript {
                        source,
                        epoch,
                        id,
                        start_ms,
                        end_ms,
                        is_final,
                        text,
                    } if self.phase.processes_audio() && self.input_active(source, epoch) => {
                        let lane = &mut self.inputs[source.index()];
                        let piece = Piece {
                            id: (epoch << 32) | id,
                            start_ms: lane.offset_ms + start_ms,
                            end_ms: lane.offset_ms + end_ms,
                            is_final,
                            text,
                        };
                        let pieces = lane.sentences.push(piece, now);
                        if pieces.is_empty() {
                            return;
                        }
                        for piece in pieces {
                            self.add_caption(source, piece, now);
                        }
                    }
                    AsrEvent::Drained { source, epoch, .. }
                        if self.phase == Phase::Finishing && self.input_active(source, epoch) =>
                    {
                        self.inputs[source.index()].awaiting_asr_drain = false;
                        self.flush_sentence(source, now);
                    }
                    AsrEvent::Error {
                        source: Some(source),
                        epoch,
                        message,
                    } if self.input_active(source, epoch) => {
                        self.fail_input(source, "", message, now);
                    }
                    AsrEvent::Error {
                        source: None,
                        message,
                        ..
                    } => self.fail("", message, now),
                    _ => return,
                }
            }
            Event::Translation {
                session,
                work,
                result,
            } => {
                if self.translating == Some(session) && work.is_some() {
                    self.translating = None;
                }
                if session != self.session || !self.phase.session_active() {
                    return;
                }
                if let Some(work) = work {
                    let error = result
                        .as_ref()
                        .err()
                        .filter(|error| !translation::is_caption_review(error))
                        .cloned();
                    if self.captions.translated(&work, result) {
                        self.translation_error = error;
                    }
                } else {
                    self.translation_warm = result.is_ok();
                    self.translation_error = result.err();
                }
            }
            Event::Speaker {
                session,
                id,
                stage,
                recovered,
                profile,
            } if self.phase.processes_audio() && session == self.session => {
                if let (Some(previous), Some(current)) = (recovered, &profile) {
                    self.captions.recover_speaker(previous, current);
                }
                if !self.captions.speaker_identified(id, stage, profile) {
                    return;
                }
                if self.speaker_timeline && self.speaker_corroboration {
                    for source in InputSource::ALL {
                        self.fill_missing_speakers(source);
                    }
                }
            }
            Event::SpeakerUnavailable { session, error }
                if self.phase.processes_audio() && session == self.session =>
            {
                self.speaker_notice = error;
            }
            Event::SpeakerTimeline {
                session,
                source,
                epoch,
                through_ms,
                spans,
            } if self.phase.processes_audio()
                && session == self.session
                && self.input_active(source, epoch) =>
            {
                let lane = &mut self.inputs[source.index()];
                lane.speaker.in_flight = false;
                if let Some(spans) = spans {
                    lane.speaker.spans.extend(spans);
                    lane.speaker
                        .spans
                        .retain(|span| span.end_ms > through_ms - 60_000);
                    let previous_ms = lane.speaker.committed_ms;
                    lane.speaker.committed_ms = through_ms;
                    let changed = if self.speaker_corroboration {
                        self.fill_missing_speakers(source)
                    } else {
                        self.captions.apply_speaker_timeline(
                            source,
                            lane.offset_ms,
                            previous_ms,
                            through_ms,
                            &lane.speaker.spans,
                        )
                    };
                    if !changed {
                        return;
                    }
                } else {
                    self.speaker_timeline = false;
                }
            }
            _ => return,
        }
        self.changed = true;
    }

    pub(super) fn start(&mut self, now: Instant, bilingual: bool) {
        self.lag_started = None;
        self.sustained_lag = false;
        self.session += 1;
        self.active.store(self.session, Ordering::Release);
        self.captions = Captions::default();
        self.elapsed_ms = 0;
        self.started_at = Some(now);
        self.translation_warm = false;
        self.speaker_notice.clear();
        self.speaker_timeline = speaker_engine::timeline_models().is_some();
        self.translation_error = None;
        self.capture_issue = None;
        self.phase = Phase::Starting;
        self.status = "음성 인식 모델을 불러오는 중입니다.".into();
        let _ = self.asr.send(AsrCommand::Warm {
            bilingual,
            session: self.session,
        });
        let _ = self.translator.send(TranslationCommand::Run {
            session: self.session,
            work: None,
        });
        for source in InputSource::ALL {
            if self.inputs[source.index()].enabled {
                self.enable_input(source);
            }
        }
    }

    pub(super) fn handle_audio(
        &mut self,
        source: InputSource,
        epoch: u64,
        event: AudioEvent,
        now: Instant,
        meter: impl FnOnce(InputSource, u16),
    ) -> bool {
        let offset_ms = self.elapsed(now) as i64;
        let lane = &mut self.inputs[source.index()];
        let Some(feed) = &lane.feed else {
            return false;
        };
        if lane.epoch != epoch {
            return false;
        }
        match event {
            AudioEvent::Ready if lane.state == InputPhase::Starting => {
                lane.offset_ms = offset_ms;
                lane.state = InputPhase::Active;
                lane.last_pcm = Some(now);
                let _ = self.asr.send(AsrCommand::Enable {
                    session: self.session,
                    source,
                    epoch,
                    feed: Arc::clone(feed),
                });
                if self.phase == Phase::Live {
                    self.update_input_status();
                }
            }
            AudioEvent::Pcm { end_ms, peak } => {
                if feed.advance(end_ms) {
                    if self.pcm_wakeups {
                        feed.wake(&self.asr);
                    }
                    // Keep meter updates independent of caption serialization and scrolling.
                    if self.phase == Phase::Live && peak > 8 {
                        meter(source, peak);
                    }
                }
                lane.last_pcm = Some(now);
                if !matches!(lane.signal, InputSignal::Waiting | InputSignal::Stalled) {
                    return false;
                }
                lane.signal = InputSignal::Quiet;
            }
            AudioEvent::Progress { message } if lane.state == InputPhase::Starting => {
                if self
                    .inputs
                    .iter()
                    .any(|lane| lane.state == InputPhase::Active)
                {
                    return false;
                }
                self.status = message;
            }
            AudioEvent::Error { message, action } => {
                let action = match action.as_str() {
                    "permissions" => "permissions",
                    "microphone_permissions" => "microphone_permissions",
                    _ => "",
                };
                self.fail_input(source, action, message, now);
            }
            _ => return false,
        }
        true
    }

    fn input_active(&self, source: InputSource, epoch: u64) -> bool {
        let lane = &self.inputs[source.index()];
        lane.state == InputPhase::Active && lane.epoch == epoch
    }

    // A delayed second click must never turn off an already recovered input.
    pub(super) fn retry_input(&mut self, source: InputSource) {
        if matches!(self.phase, Phase::Starting | Phase::Live)
            && self.inputs[source.index()].state == InputPhase::Error
        {
            self.enable_input(source);
            self.update_input_status();
        }
    }

    pub(super) fn toggle_input(&mut self, source: InputSource, now: Instant) {
        if self.phase == Phase::Finishing {
            return;
        }
        let lane = &mut self.inputs[source.index()];
        if lane.enabled {
            self.disable_input(source, Some(now));
        } else if matches!(self.phase, Phase::Starting | Phase::Live) {
            self.enable_input(source);
        } else {
            *lane = InputLane::new(true);
        }
        if self.phase == Phase::Live {
            self.update_input_status();
        } else if self.phase == Phase::Idle {
            self.status.clear();
        }
    }

    fn enable_input(&mut self, source: InputSource) {
        self.capture_epoch += 1;
        let lane = &mut self.inputs[source.index()];
        *lane = InputLane {
            state: InputPhase::Starting,
            epoch: self.capture_epoch,
            feed: Some(Arc::new(AudioFeed::default())),
            ..InputLane::new(true)
        };
        self.capture.start_audio(self.session, source, lane.epoch);
    }

    fn disable_input(&mut self, source: InputSource, flush_at: Option<Instant>) {
        let lane = &mut self.inputs[source.index()];
        if let Some(now) = flush_at
            && let Some(piece) = lane.sentences.flush()
        {
            self.add_caption(source, piece, now);
        }
        let lane = std::mem::replace(&mut self.inputs[source.index()], InputLane::new(false));
        if lane.feed.is_some() {
            self.capture.stop_audio(self.session, source, lane.epoch);
            let _ = self.asr.send(AsrCommand::Disable {
                session: self.session,
                source,
                epoch: lane.epoch,
            });
        }
    }

    fn fail_input(
        &mut self,
        source: InputSource,
        action: &'static str,
        message: String,
        now: Instant,
    ) {
        self.disable_input(source, Some(now));
        let lane = &mut self.inputs[source.index()];
        lane.state = InputPhase::Error;
        lane.issue = Some((action, message));
        self.update_input_status();
    }

    fn update_input_status(&mut self) {
        let active = self
            .inputs
            .each_ref()
            .map(|lane| lane.state == InputPhase::Active);
        self.status = match active {
            [true, true] => "시스템 소리와 마이크를 듣고 있습니다.",
            [true, false] => "시스템 소리를 듣고 있습니다.",
            [false, true] => "마이크를 듣고 있습니다.",
            [false, false]
                if self
                    .inputs
                    .iter()
                    .any(|lane| lane.state == InputPhase::Starting) =>
            {
                "오디오 입력을 연결하고 있습니다."
            }
            [false, false] => "입력이 꺼져 있습니다. 시스템 소리나 마이크를 켜세요.",
        }
        .into();
    }

    pub(super) fn input_lag_ms(&self) -> i64 {
        self.inputs
            .iter()
            .filter(|lane| lane.state == InputPhase::Active)
            .filter_map(|lane| lane.feed.as_ref())
            .map(|feed| feed.processing_lag_ms())
            .max()
            .unwrap_or(0)
    }

    pub(super) fn pump(&mut self, now: Instant) -> Option<TranslationDispatch> {
        if self.phase == Phase::Live && !self.sustained_lag {
            if self.input_lag_ms() > ASR_BACKLOG_MS {
                self.sustained_lag = now
                    .saturating_duration_since(*self.lag_started.get_or_insert(now))
                    >= Duration::from_secs(10);
            } else {
                self.lag_started = None;
            }
        }
        let microphone = &mut self.inputs[InputSource::Microphone.index()];
        if microphone.state == InputPhase::Active
            && microphone.signal != InputSignal::Stalled
            && microphone
                .last_pcm
                .is_some_and(|last| now.saturating_duration_since(last) >= PCM_TIMEOUT)
        {
            microphone.signal = InputSignal::Stalled;
            self.changed = true;
        }
        if !self.phase.processes_audio() {
            return None;
        }
        if let Some(deadline) = self.stop_deadline {
            let (translations, speakers) = self.captions.evaluation_pending();
            let settled = self.inputs.iter().all(|lane| !lane.awaiting_asr_drain)
                && translations == 0
                && self.translating.is_none()
                && speakers == 0
                && !self.speaker_timeline_pending();
            if settled || now >= deadline {
                self.finish(now, settled);
                return None;
            }
        }
        for source in InputSource::ALL {
            if let Some(piece) = self.inputs[source.index()].sentences.flush_due(now) {
                self.add_caption(source, piece, now);
            }
            if self.speaker_timeline {
                self.pump_speaker_timeline(source);
            }
        }
        if !self.translation_warm || self.translating.is_some() {
            return None;
        }
        let capture_catching_up = self.input_lag_ms() > ASR_BACKLOG_MS;
        let work = self.captions.next_translation_with_previews(
            now,
            !capture_catching_up,
            self.coalesce_previews,
        )?;
        let dispatched = TranslationDispatch {
            id: work.id,
            revision: work.revision,
            is_final: work.is_final,
            source_bytes: work.text.len(),
            context_turns: work.context.len(),
        };
        if let Err(error) = self.translator.send(TranslationCommand::Run {
            session: self.session,
            work: Some(work),
        }) {
            // Taking work reserves the caption. Release it even if the queue closed.
            if let TranslationCommand::Run {
                work: Some(work), ..
            } = error.0
            {
                let message = "번역 작업이 중단되었습니다. 기록을 저장한 뒤 앱을 다시 실행하세요.";
                self.captions.translated(&work, Err(message.into()));
                self.translation_error = Some(message.into());
                self.changed = true;
            }
            return None;
        }
        self.translating = Some(self.session);
        self.changed = true;
        Some(dispatched)
    }

    pub(super) fn begin_finish(&mut self, now: Instant) {
        self.stop_timed_out = false;
        let waiting_for_asr = self.phase == Phase::Starting;
        if self
            .inputs
            .iter()
            .all(|lane| lane.state != InputPhase::Active)
        {
            self.finish(now, true);
            return;
        }
        self.phase = Phase::Finishing;
        self.status = "입력을 멈추고 마지막 문장을 정리하고 있어요…".into();
        self.elapsed_ms = self.elapsed(now);
        self.started_at = None;
        self.stop_deadline = Some(
            now + if waiting_for_asr {
                COLD_FINISH_TIMEOUT
            } else {
                FINISH_TIMEOUT
            },
        );
        for source in InputSource::ALL {
            let lane = &mut self.inputs[source.index()];
            if let Some(feed) = &lane.feed {
                feed.advance(self.capture.freeze_audio(self.session, source, lane.epoch));
                if lane.state == InputPhase::Active {
                    lane.awaiting_asr_drain = self
                        .asr
                        .send(AsrCommand::Finish {
                            session: self.session,
                            source,
                            epoch: lane.epoch,
                        })
                        .is_ok();
                    lane.speaker.eof = true;
                }
            }
        }
    }

    fn finish(&mut self, now: Instant, settled: bool) {
        self.end(Phase::Stopped, now);
        self.stop_timed_out = !settled;
        self.status = if settled {
            "번역을 중지했습니다."
        } else {
            "마지막 자막 처리 시간이 지나 확인된 내용까지 남겼습니다."
        }
        .into();
        self.capture_issue = None;
        self.translation_error = None;
        self.changed = true;
    }

    pub(super) fn speaker_timeline_pending(&self) -> bool {
        self.speaker_timeline
            && self.inputs.iter().any(|lane| {
                lane.state == InputPhase::Active
                    && lane.feed.as_ref().is_some_and(|feed| {
                        lane.speaker.in_flight || lane.speaker.next_ms < feed.end()
                    })
            })
    }

    fn pump_speaker_timeline(&mut self, source: InputSource) {
        const STEP_MS: i64 = 2_000;
        const HISTORY_MS: i64 = 6_600;
        const LOOKAHEAD_MS: i64 = 1_400;

        let lane = &mut self.inputs[source.index()];
        let Some(feed) = lane
            .feed
            .as_ref()
            .filter(|_| lane.state == InputPhase::Active)
        else {
            return;
        };
        let cursor = &mut lane.speaker;
        if cursor.in_flight {
            return;
        }
        let captured_ms = feed.end();
        cursor.next_ms = cursor.next_ms.max(captured_ms - 53_000);
        let start_ms = cursor.next_ms;
        let end_ms = if cursor.eof {
            (start_ms + STEP_MS).min(captured_ms)
        } else {
            start_ms + STEP_MS
        };
        if end_ms <= start_ms || (!cursor.eof && captured_ms < end_ms + LOOKAHEAD_MS) {
            return;
        }
        let read_from_ms = (start_ms - HISTORY_MS).max(0);
        let right_ms = (end_ms + LOOKAHEAD_MS).min(captured_ms);
        let pcm = self
            .capture
            .read_audio(self.session, source, lane.epoch, read_from_ms, right_ms);
        if pcm.len() != (right_ms - read_from_ms) as usize * 16 {
            return;
        }
        let work = speakers::TimelineWork {
            session: self.session,
            source,
            epoch: lane.epoch,
            read_from_ms,
            start_ms,
            end_ms,
            lane_offset_ms: lane.offset_ms,
            pcm,
        };
        if self
            .speaker_jobs
            .try_send(speakers::Command::Timeline(work))
            .is_ok()
        {
            cursor.in_flight = true;
            cursor.next_ms = end_ms;
        }
    }

    pub(super) fn add_caption(&mut self, source: InputSource, piece: Piece, now: Instant) {
        self.captions.ingest_from(
            source,
            piece.id,
            piece.start_ms,
            piece.end_ms,
            piece.is_final,
            &piece.text,
            Vec::new(),
            false,
            now,
        );
        let length = piece.end_ms - piece.start_ms;
        let lane = &self.inputs[source.index()];
        if self.speaker_timeline && !self.speaker_corroboration {
            self.captions.apply_speaker_timeline(
                source,
                lane.offset_ms,
                piece.start_ms.saturating_sub(1),
                lane.speaker.committed_ms,
                &lane.speaker.spans,
            );
        } else if lane.state == InputPhase::Active
            && self.active.load(Ordering::Acquire) == self.session
            && self.speaker_notice.is_empty()
            && length >= speakers::minimum_utterance_ms()
            && (piece.is_final || length >= speakers::PREVIEW_UTTERANCE_MS)
        {
            let stage = if piece.is_final {
                speakers::Stage::Final
            } else {
                speakers::Stage::Preview
            };
            self.captions.queue_speaker(piece.id, stage, || {
                let pcm = self.capture.read_audio(
                    self.session,
                    source,
                    lane.epoch,
                    (piece.start_ms - lane.offset_ms).max(0),
                    piece.end_ms - lane.offset_ms,
                );
                if pcm.is_empty() {
                    return false;
                }
                let work = speakers::Work {
                    session: self.session,
                    id: piece.id,
                    source,
                    epoch: lane.epoch,
                    end_ms: piece.end_ms,
                    stage,
                    pcm,
                };
                self.speaker_jobs
                    .try_send(speakers::Command::Analyze(work))
                    .is_ok()
            });
        }
        if self.speaker_timeline && self.speaker_corroboration && piece.is_final {
            self.fill_missing_speakers(source);
        }
        self.changed = true;
    }

    fn fill_missing_speakers(&mut self, source: InputSource) -> bool {
        let lane = &self.inputs[source.index()];
        self.captions.fill_missing_speakers(
            source,
            lane.offset_ms,
            lane.speaker.committed_ms,
            &lane.speaker.spans,
        )
    }

    fn fail(&mut self, action: &'static str, message: String, now: Instant) {
        self.end(Phase::Error, now);
        self.status.clone_from(&message);
        self.capture_issue = Some((action, message));
    }

    pub(super) fn end(&mut self, phase: Phase, now: Instant) {
        self.stop_deadline = None;
        self.active.store(0, Ordering::Release);
        let flush_at = (phase == Phase::Stopped).then_some(now);
        for source in InputSource::ALL {
            let enabled = self.inputs[source.index()].enabled;
            self.disable_input(source, flush_at);
            self.inputs[source.index()] = InputLane::new(enabled);
        }
        let _ = self.asr.send(AsrCommand::Release {
            session: self.session,
        });
        let _ = self.translator.send(TranslationCommand::Release);
        let _ = self.speaker_jobs.try_send(speakers::Command::Reset);
        self.translating = None;
        self.captions.stop();
        self.elapsed_ms = self.elapsed(now);
        self.started_at = None;
        self.phase = phase;
    }

    pub(super) fn reset(&mut self, now: Instant) {
        self.end(Phase::Idle, now);
        self.captions = Captions::default();
        self.status.clear();
        self.capture_issue = None;
        self.translation_error = None;
        self.speaker_notice.clear();
        self.elapsed_ms = 0;
    }

    pub(super) fn retry_translations(&mut self) {
        if self.phase.session_active() && !self.translation_warm && self.translation_error.is_some()
        {
            let _ = self.translator.send(TranslationCommand::Run {
                session: self.session,
                work: None,
            });
        }
        self.translation_error = None;
        self.captions.retry_failed_translations();
    }

    pub(super) fn source_ended(&mut self, source: InputSource, drain: bool) {
        let lane = &mut self.inputs[source.index()];
        lane.speaker.eof = true;
        if drain {
            let _ = self.asr.send(AsrCommand::Finish {
                session: self.session,
                source,
                epoch: lane.epoch,
            });
        }
    }

    pub(super) fn flush_sentence(&mut self, source: InputSource, now: Instant) {
        if let Some(piece) = self.inputs[source.index()].sentences.flush() {
            self.add_caption(source, piece, now);
        }
    }

    pub(super) fn elapsed(&self, now: Instant) -> u64 {
        self.started_at.map_or(self.elapsed_ms, |start| {
            now.duration_since(start).as_millis() as u64
        })
    }
}
