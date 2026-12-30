//! Session state is mutated only on the event loop. Workers return tagged results.
#[cfg(all(feature = "private-cli", target_os = "macos"))]
mod direct;
mod drain;
mod pacing;
pub(crate) use pacing::Usage;
pub(crate) mod ptt;

use crate::{
    Event, TranslationCommand,
    captions::{self, AudioEvent, Captions, PreviewPolicy, TranslationDispatch},
    capture::Capture,
    live::{self, AsrCommand, AsrEvent, AudioFeed, InputSource},
    sentences::{Piece, SentenceAssembler},
    speaker_engine, speakers,
};
use serde::Serialize;
use std::{
    collections::VecDeque,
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
const FINAL_TRANSLATION_GRACE: Duration = Duration::from_secs(5);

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

// Times are relative to each physical input, even before Ready provides
// its session offset. A pending device cutoff can only become more strict
// than the last PCM notification seen at opt-in.
#[cfg(feature = "private-cli")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AudioConsent {
    Unrestricted,
    Through(i64),
    Device { minimum_ms: i64 },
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
    #[cfg(feature = "private-cli")]
    #[serde(skip)]
    pub(super) consent: AudioConsent,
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
            #[cfg(feature = "private-cli")]
            consent: AudioConsent::Unrestricted,
            feed: None,
            speaker: SpeakerCursor::default(),
            awaiting_asr_drain: false,
            sentences: SentenceAssembler::default(),
            issue: None,
        }
    }
}

pub(super) struct Pipeline {
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    direct: Option<direct::Session>,
    #[cfg(all(feature = "private-cli", target_os = "macos"))]
    pub(super) direct_wake: Option<Sender<Event>>,
    pub(super) target: crate::recognition::Language,
    pub(super) fixed_korean: bool,
    pub(super) capture: Arc<dyn Capture>,
    pub(super) changed: bool,
    pub(super) phase: Phase,
    pub(super) status: String,
    pub(super) capture_issue: Option<(&'static str, String)>,
    translation_warm_error: Option<String>,
    pub(super) session: u64,
    pub(super) captions: Captions,
    pub(super) inputs: [InputLane; 2],
    pub(crate) ptt: ptt::Controller,
    pub(crate) drains: [VecDeque<InputLane>; 2],
    pub(crate) chooser: crate::chooser::Chooser,
    capture_epoch: u64,
    pub(super) active: Arc<AtomicU64>,
    pub(super) asr: Sender<AsrCommand>,
    pub(super) translator: Sender<TranslationCommand>,
    speaker_jobs: SyncSender<speakers::Command>,
    pub(super) speaker_enabled: bool,
    speaker_deadline: Option<Instant>,
    pub(super) speaker_notice: String,
    pub(super) speaker_timeline: bool,
    pub(super) speaker_corroboration: bool,
    coalesce_previews: bool,
    pub(super) preview_policy: PreviewPolicy,
    pcm_wakeups: bool,
    pacing: pacing::Pacing,
    pub(super) defer_translation_warmup: bool,
    pub(super) translation_warm: bool,
    pub(super) translating: Option<u64>,
    pub(super) started_at: Option<Instant>,
    stop_deadline: Option<Instant>,
    drain_progress: Option<drain::Progress>,
    final_translation_deadline: Option<Instant>,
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
            #[cfg(all(feature = "private-cli", target_os = "macos"))]
            direct: None,
            #[cfg(all(feature = "private-cli", target_os = "macos"))]
            direct_wake: None,
            capture,
            changed: false,
            phase: Phase::Idle,
            status: String::new(),
            capture_issue: None,
            translation_warm_error: None,
            session: 0,
            target: Default::default(),
            fixed_korean: false,
            captions: Captions::default(),
            inputs: [InputLane::new(true), InputLane::new(false)],
            ptt: ptt::Controller::default(),
            drains: Default::default(),
            chooser: crate::chooser::Chooser::default(),
            capture_epoch: 0,
            active,
            asr,
            translator,
            speaker_jobs,
            speaker_enabled: true,
            speaker_deadline: None,
            speaker_notice: String::new(),
            speaker_timeline: speaker_engine::timeline_models().is_some(),
            speaker_corroboration: crate::experiments::OPTIONS.speaker.as_deref()
                == Some("corroborate"),
            preview_policy: PreviewPolicy::Adaptive,
            coalesce_previews: crate::experiments::OPTIONS.previews.as_deref() != Some("immediate"),
            pcm_wakeups: live::pcm_wakeups_enabled(),
            pacing: pacing::Pacing::default(),
            defer_translation_warmup: false,
            translation_warm: false,
            translating: None,
            started_at: None,
            stop_deadline: None,
            drain_progress: None,
            final_translation_deadline: None,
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
                    AsrEvent::Warm { whisper } => {
                        self.captions.whisper_leads = whisper
                            && self.target == crate::recognition::Language::En
                            && self.phase != Phase::Finishing;
                        // The user can stop while the recognizer is still loading.
                        // Pending audio still needs a translator in Finishing.
                        if std::mem::take(&mut self.defer_translation_warmup) {
                            self.warm_translator(0);
                        }
                        if self.phase == Phase::Starting {
                            self.phase = Phase::Live;
                            self.update_input_status();
                        }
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
                    AsrEvent::PreviewPause { source, epoch, id }
                        if self.input_active(source, epoch) =>
                    {
                        let sentences = &self.inputs[source.index()].sentences;
                        if let Some(preview) = sentences.preview_id((epoch << 32) | id) {
                            self.captions.preview_pause(source, preview);
                        }
                    }
                    AsrEvent::Transcript {
                        source,
                        epoch,
                        id,
                        start_ms,
                        end_ms,
                        is_final,
                        text,
                    } if self.phase.processes_audio() => {
                        let english_target = self.target == crate::recognition::Language::En;
                        let check_lead = english_target
                            && (self.captions.whisper_leads || self.phase == Phase::Finishing);
                        let Some(lane) = self.transcript_lane(source, epoch) else {
                            return;
                        };
                        lane.sentences.english_target = english_target;
                        let piece = Piece {
                            id: (epoch << 32) | id,
                            start_ms: lane.offset_ms + start_ms,
                            end_ms: lane.offset_ms + end_ms,
                            finality: crate::sentences::Finality::from_asr(is_final),
                            text,
                        };
                        let pieces = lane.sentences.push(piece, now);
                        if pieces.is_empty() {
                            if let Some(id) = lane.sentences.invalidated_preview() {
                                let correction = check_lead.then(|| lane.sentences.pending_text());
                                self.changed |= self.captions.invalidate_preview(
                                    source,
                                    id,
                                    correction.as_deref().unwrap_or_default(),
                                );
                            }
                            return;
                        }
                        for piece in pieces {
                            self.add_caption(source, piece, now);
                        }
                    }
                    AsrEvent::Withdraw { source, epoch, id } if self.phase.processes_audio() => {
                        let Some(lane) = self.transcript_lane(source, epoch) else {
                            return;
                        };
                        let Some(withdrawal) = lane.sentences.withdraw((epoch << 32) | id) else {
                            return;
                        };
                        if !self.captions.withdraw(source, &withdrawal, now) {
                            return;
                        }
                        if let Some(piece) = withdrawal.replacement {
                            self.add_caption(source, piece, now);
                        }
                    }
                    AsrEvent::Drained { source, epoch, .. } if self.draining(source, epoch) => {
                        self.observe_drain(now, true);
                        self.complete_drain(source, now);
                    }
                    AsrEvent::Drained { source, epoch, .. }
                        if self.phase == Phase::Finishing && self.input_active(source, epoch) =>
                    {
                        if self.inputs[source.index()].awaiting_asr_drain {
                            self.observe_drain(now, true);
                        }
                        self.inputs[source.index()].awaiting_asr_drain = false;
                        self.flush_sentence(source, now);
                    }
                    AsrEvent::Error {
                        source: Some(source),
                        epoch,
                        message,
                    } if self.draining(source, epoch) => {
                        if source == InputSource::Microphone {
                            self.ptt.notice = message;
                        } else {
                            self.capture_issue = Some(("", message));
                        }
                        self.complete_drain(source, now);
                    }
                    AsrEvent::Error {
                        source: Some(source),
                        epoch,
                        message,
                    } if self.input_active(source, epoch) => {
                        if self.holding_input(source) {
                            self.flush_sentence(source, now);
                            self.inputs[source.index()] = InputLane::new(false);
                            self.ptt_failure(message, "");
                        } else {
                            self.fail_input(source, "", message, now);
                        }
                    }
                    AsrEvent::Error {
                        source: None,
                        message,
                        ..
                    } => self.fail("", message, now),
                    _ => return,
                }
            }
            Event::LocalFallback { session, profile }
                if session == self.session && self.phase.session_active() =>
            {
                self.chooser.fallback(&profile);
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
                    self.pacing.returned();
                    if self.captions.apply_translation(&work, result)
                        == captions::TranslationUpdate::Confirmed
                    {
                        self.completed_final(now);
                    }
                } else {
                    self.translation_warm = result.is_ok();
                    self.translation_warm_error = result.err();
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
                // The worker skips all remaining requests for this session.
                self.captions.cancel_pending_speakers();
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

    pub(super) fn choose_translation(
        &mut self,
        selection: crate::chooser::Selection,
        now: Instant,
    ) {
        // Include buffered audio from every closed input in the consent boundary.
        let boundary = if self.phase.session_active() {
            self.inputs
                .iter()
                .chain(self.drains.iter().flatten())
                .filter_map(|lane| lane.feed.as_ref().map(|f| lane.offset_ms + f.end()))
                .fold(self.elapsed(now) as i64, i64::max)
                .saturating_add(1)
        } else {
            0
        };
        #[cfg(feature = "private-cli")]
        if selection.automatic && self.phase.session_active() {
            if self.chooser.select(selection, boundary) {
                self.exclude_buffered_audio();
            }
            return;
        }
        self.chooser.select(selection, boundary);
    }

    #[cfg(feature = "private-cli")]
    fn exclude_buffered_audio(&mut self) {
        // PCM can already be in the native ring before Ready or between feed
        // notifications. Keep that prefix local even if Ready arrives much later.
        for source in InputSource::ALL {
            let lane = &self.inputs[source.index()];
            if !matches!(lane.state, InputPhase::Starting | InputPhase::Active) {
                continue;
            }
            let minimum_ms = lane.feed.as_ref().map_or(0, |feed| feed.end());
            self.inputs[source.index()].consent = match self.consent_ms(source, lane, true) {
                Some(ms) => AudioConsent::Through(minimum_ms.max(ms)),
                None => AudioConsent::Device { minimum_ms },
            };
        }
    }

    #[cfg(feature = "private-cli")]
    fn consent_ms(&self, source: InputSource, lane: &InputLane, begin: bool) -> Option<i64> {
        let cutoff = if self.holding_input(source) {
            self.press_cutoff(begin)
        } else {
            self.capture
                .consent_cutoff(self.session, source, lane.epoch, begin)
        };
        cutoff.filter(|&n| n >= 0).map(|n| n / 16)
    }

    #[cfg(feature = "private-cli")]
    fn local_through(&self, source: InputSource, lane: &InputLane) -> Option<i64> {
        match lane.consent {
            AudioConsent::Unrestricted => None,
            AudioConsent::Through(ms) => Some(ms),
            // No trustworthy timestamp yet, or a late device callback has
            // invalidated it. Keep the whole utterance on this device.
            AudioConsent::Device { minimum_ms } => Some(
                self.consent_ms(source, lane, false)
                    .map_or(i64::MAX, |ms| ms.max(minimum_ms)),
            ),
        }
    }

    pub(super) fn start(&mut self, now: Instant, bilingual: bool) {
        #[cfg(feature = "private-cli")]
        if self.phase != Phase::Idle {
            // A review in a stopped or failed meeting belongs only to that meeting.
            self.chooser.external.reset_session();
        }
        #[cfg(feature = "private-cli")]
        if self.target == crate::recognition::Language::En {
            self.chooser.external.reset_session();
        }
        self.chooser.start();
        self.pacing = pacing::Pacing::default();
        self.session += 1;
        self.active.store(self.session, Ordering::Release);
        self.captions = Captions::default();
        self.captions.english_target = self.target == crate::recognition::Language::En;
        self.elapsed_ms = 0;
        self.started_at = Some(self.capture.media_time(now));
        self.translation_warm = false;
        self.speaker_notice.clear();
        self.speaker_timeline = self.speaker_enabled && speaker_engine::timeline_models().is_some();
        self.translation_warm_error = None;
        self.capture_issue = None;
        self.phase = Phase::Starting;
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        if self.chooser.live_selected {
            self.defer_translation_warmup = false;
            self.started_at = None;
            self.speaker_timeline = false;
            self.status = "Codex Live에 연결하는 중입니다.".into();
            let source = if self.inputs[0].enabled {
                InputSource::System
            } else {
                InputSource::Microphone
            };
            let active = self.active.clone();
            let session = self.session;
            self.direct = Some(direct::Session::new(
                source,
                self.target,
                now,
                self.direct_wake.clone(),
                self.chooser.live_check.take(),
                move || active.load(Ordering::Acquire) != session,
            ));
            return;
        }
        self.status = "음성 인식 모델을 불러오는 중입니다.".into();
        let _ = self.asr.send(AsrCommand::Warm {
            fixed_korean: self.fixed_korean,
            english_captions: self.target == crate::recognition::Language::En,
            bilingual,
            session: self.session,
        });
        // Simultaneous Metal startup can stall Whisper for several seconds.
        // Capture starts immediately in either order.
        if !self.defer_translation_warmup {
            self.warm_translator(0);
        }
        for source in InputSource::ALL {
            if self.inputs[source.index()].enabled {
                self.enable_input(source);
            }
        }
    }

    fn warm_translator(&self, onset: i64) -> bool {
        self.translator
            .send(TranslationCommand::Run {
                english_target: self.target == crate::recognition::Language::En,
                session: self.session,
                profile: self.chooser.profile_at(onset),
                work: None,
            })
            .is_ok()
    }

    pub(crate) fn direct_active(&self) -> bool {
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        {
            self.direct.is_some()
        }
        #[cfg(not(all(feature = "private-cli", target_os = "macos")))]
        {
            false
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
        if self.holding_input(source) {
            return self.hold_audio(epoch, event, now, meter);
        }
        let direct = self.direct_active();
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
                if !direct && self.drains[source.index()].is_empty() {
                    self.enable_recognition(source);
                }
                if self.phase == Phase::Live {
                    self.update_input_status();
                }
            }
            AudioEvent::Pcm { end_ms, peak } => {
                if feed.advance(end_ms) {
                    if !direct && self.pcm_wakeups {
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
                if direct {
                    self.fail(action, message, now);
                } else {
                    self.fail_input(source, action, message, now);
                }
            }
            _ => return false,
        }
        true
    }

    fn input_active(&self, source: InputSource, epoch: u64) -> bool {
        let lane = &self.inputs[source.index()];
        lane.state == InputPhase::Active && lane.epoch == epoch
    }

    fn transcript_lane(&mut self, source: InputSource, epoch: u64) -> Option<&mut InputLane> {
        if self.draining(source, epoch) {
            self.drains[source.index()].front_mut()
        } else if self.input_active(source, epoch) {
            Some(&mut self.inputs[source.index()])
        } else {
            None
        }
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
        if source == InputSource::Microphone {
            self.toggle_mic(now);
            return;
        }
        let lane = &mut self.inputs[source.index()];
        if lane.enabled {
            self.stop_input(source, now);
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
        if self.holding_input(source) {
            self.arm_ptt();
            return;
        }
        if self.drains[source.index()].len() >= drain::MAX_DRAINS {
            let lane = &mut self.inputs[source.index()];
            *lane = InputLane::new(false);
            lane.state = InputPhase::Error;
            lane.issue = Some(("", "이전 음성을 처리 중입니다. 잠시 후 다시 켜세요.".into()));
            return;
        }
        self.capture_epoch += 1;
        let lane = &mut self.inputs[source.index()];
        *lane = InputLane {
            state: InputPhase::Starting,
            epoch: self.capture_epoch,
            feed: Some(Arc::new(AudioFeed::default())),
            ..InputLane::new(true)
        };
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        if self.chooser.live_selected {
            // The direct session is temporarily taken out while polling Ready.
            self.capture
                .start_streaming_audio(self.session, source, lane.epoch);
            return;
        }
        self.capture.start_audio(self.session, source, lane.epoch);
    }

    fn disable_input(&mut self, source: InputSource, flush_at: Option<Instant>) {
        let lane = &mut self.inputs[source.index()];
        if let Some(now) = flush_at
            && let Some(piece) = lane.sentences.flush()
        {
            self.add_caption(source, piece, now);
        }
        let virtual_press = self.holding_input(source);
        let lane = std::mem::replace(&mut self.inputs[source.index()], InputLane::new(false));
        if lane.feed.is_some() {
            if !virtual_press {
                self.capture.stop_audio(self.session, source, lane.epoch);
            }
            // A newer lane waiting for its turn has never owned the ASR stream.
            if !self.drains[source.index()].is_empty() {
                return;
            }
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
            [system, false]
                if self.holding_input(InputSource::Microphone)
                    && self.inputs[1].state == InputPhase::Ready =>
            {
                if system {
                    "시스템 소리를 듣고 있습니다. 마이크는 대기 중입니다."
                } else {
                    "마이크가 대기 중입니다. 단축키나 마이크 버튼을 누른 채 말하세요."
                }
            }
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

    pub(super) fn usage(&self, inputs: u8) -> Option<Usage> {
        if self.capture_issue.is_some() || !self.speaker_notice.is_empty() {
            return None;
        }
        self.pacing.usage(self.captions.translated_duration(inputs))
    }

    pub(super) fn lag_warning(&self) -> Option<&'static str> {
        self.pacing.warning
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
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        if self.direct.is_some() {
            self.pump_direct(now);
            return None;
        }
        if self.phase == Phase::Live {
            self.pacing
                .observe(now, self.input_lag_ms() > ASR_BACKLOG_MS, || {
                    self.captions.final_waiting()
                });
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
            let deadline = {
                self.observe_drain(now, false);
                self.drain_progress.map_or(deadline, |p| p.deadline)
            };
            let (translations, speakers) = self.captions.evaluation_pending();
            let translated = self.inputs.iter().all(|lane| !lane.awaiting_asr_drain)
                && !self.has_drains()
                && translations == 0
                && self.translating.is_none();
            let mut settled = translated && speakers == 0 && !self.speaker_timeline_pending();
            if translated && !settled {
                // The final caption is ready. A late label should not hold up saving.
                let until = self
                    .speaker_deadline
                    .get_or_insert(now + Duration::from_millis(500));
                if now >= (*until).min(deadline) {
                    settled = true;
                }
            }
            let expired = now >= deadline
                && !(self.final_translation_deadline.is_some_and(|end| now < end)
                    && self.captions.awaiting_final_translation());
            if settled || expired {
                self.finish(now, settled);
                return None;
            }
        }
        for source in InputSource::ALL {
            if let Some(piece) = self.drains[source.index()]
                .front_mut()
                .and_then(|lane| lane.sentences.flush_due(now))
            {
                self.add_caption(source, piece, now);
            }
            if let Some(piece) = self.inputs[source.index()].sentences.flush_due(now) {
                self.add_caption(source, piece, now);
            }
            if self.speaker_timeline && !self.holding_input(source) {
                self.pump_speaker_timeline(source);
            }
        }
        #[cfg(feature = "private-cli")]
        {
            self.changed |= self
                .chooser
                .external
                .route_local_work(&mut self.captions, now);
        }
        if !self.translation_warm || self.translating.is_some() {
            return None;
        }
        let previews = self.inputs.each_ref().map(|lane| {
            lane.state != InputPhase::Active
                || lane
                    .feed
                    .as_ref()
                    .is_none_or(|feed| feed.processing_lag_ms() <= ASR_BACKLOG_MS)
        });
        let (work, dispatched) = self.captions.next_for_inputs(
            now,
            previews,
            self.coalesce_previews,
            self.pacing.policy(self.preview_policy),
        )?;
        if let Err(error) = self.translator.send(TranslationCommand::Run {
            english_target: self.target == crate::recognition::Language::En,
            session: self.session,
            profile: self.chooser.profile_at(work.onset_ms),
            work: Some(work),
        }) {
            // Taking work reserves the caption. Release it even if the queue closed.
            if let TranslationCommand::Run {
                work: Some(work), ..
            } = error.0
            {
                let message = "번역 작업이 중단되었습니다. 기록을 저장한 뒤 앱을 다시 실행하세요.";
                self.captions.translated(&work, Err(message.into()));
                self.changed = true;
            }
            return None;
        }
        self.translating = Some(self.session);
        self.pacing.dispatched(now);
        self.changed = true;
        Some(dispatched)
    }

    pub(super) fn begin_finish(&mut self, now: Instant) {
        #[cfg(feature = "private-cli")]
        self.chooser.external.reset_session();
        self.stop_timed_out = false;
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        if self.direct.is_some() {
            self.stop_direct(now);
            return;
        }
        let waiting_for_asr = self.phase == Phase::Starting;
        if self.holding_input(InputSource::Microphone) {
            self.disarm_ptt();
        }
        if self
            .inputs
            .iter()
            .all(|lane| lane.state != InputPhase::Active)
            && !self.has_drains()
            && self.captions.evaluation_pending() == (0, 0)
            && self.translating.is_none()
        {
            self.finish(now, true);
            return;
        }
        self.phase = Phase::Finishing;
        self.captions.finish_leads();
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
                    if !self.drains[source.index()].is_empty() {
                        lane.awaiting_asr_drain = true;
                        lane.speaker.eof = true;
                        continue;
                    }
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
        if cfg!(target_os = "linux") && !waiting_for_asr {
            self.watch_drain(now);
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
        self.translation_warm_error = None;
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
        self.captions
            .ingest_piece(source, &piece, Vec::new(), false, now);
        // A slow recognizer can consume almost the entire stop budget.
        // Only finals received inside the original window can buy time.
        if piece.finality == crate::sentences::Finality::Confirmed
            && self.stop_deadline.is_some_and(|end| now < end)
        {
            self.final_translation_deadline = Some(now + FINAL_TRANSLATION_GRACE);
        }
        let length = piece.end_ms - piece.start_ms;
        let lane = self.drains[source.index()]
            .front()
            .filter(|lane| lane.epoch == piece.id >> 32)
            .unwrap_or(&self.inputs[source.index()]);
        #[cfg(feature = "private-cli")]
        if self
            .local_through(source, lane)
            .is_some_and(|through| piece.start_ms <= lane.offset_ms.saturating_add(through))
        {
            self.captions.exclude_automatic(piece.id);
        } else if self.target == crate::recognition::Language::Ko
            && piece.finality == crate::sentences::Finality::Confirmed
            && self.phase == Phase::Live
        {
            self.chooser.external.on_final(&mut self.captions, piece.id);
        }
        let timeline = self.speaker_timeline
            && !self.holding_input(source)
            && !self.draining(source, lane.epoch);
        if timeline && !self.speaker_corroboration {
            self.captions.apply_speaker_timeline(
                source,
                lane.offset_ms,
                piece.start_ms.saturating_sub(1),
                lane.speaker.committed_ms,
                &lane.speaker.spans,
            );
        } else if self.speaker_enabled
            && lane.state == InputPhase::Active
            && self.active.load(Ordering::Acquire) == self.session
            && self.speaker_notice.is_empty()
            && length >= speakers::minimum_utterance_ms()
            && (piece.finality.is_final() || length >= speakers::PREVIEW_UTTERANCE_MS)
        {
            let stage = if piece.finality.is_final() {
                speakers::Stage::Final
            } else {
                speakers::Stage::Preview
            };
            let yield_to_translation = self.pacing.limited
                || (stage == speakers::Stage::Preview && self.input_lag_ms() > ASR_BACKLOG_MS);
            self.captions.queue_speaker(piece.id, stage, || {
                if yield_to_translation {
                    return false;
                }
                let start = (piece.start_ms - lane.offset_ms).max(0);
                let end = piece.end_ms - lane.offset_ms;
                let read = || {
                    self.capture
                        .read_audio(self.session, source, lane.epoch, start, end)
                };
                let pcm = lane
                    .feed
                    .as_ref()
                    .map_or_else(read, |feed| feed.read(start, end, read));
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
        if timeline && self.speaker_corroboration && piece.finality.is_final() {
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
        #[cfg(all(feature = "private-cli", target_os = "macos"))]
        self.close_direct();
        self.stop_deadline = None;
        self.drain_progress = None;
        self.final_translation_deadline = None;
        self.speaker_deadline = None;
        self.close_ptt();
        self.chooser.reset_session();
        self.active.store(0, Ordering::Release);
        // A shared recognizer failure can interrupt either lane while a
        // confirmed phrase is waiting for its complement. The external
        // route has already been closed. Only a reset discards these words.
        let flush_at = matches!(phase, Phase::Stopped | Phase::Error).then_some(now);
        for source in InputSource::ALL {
            // Only the front of a queue has begun recognition. Preserve
            // its last words even if the final drain missed the deadline.
            if flush_at.is_some()
                && let Some(piece) = self.drains[source.index()]
                    .front_mut()
                    .and_then(|lane| lane.sentences.flush())
            {
                self.add_caption(source, piece, now);
            }
            self.drains[source.index()].clear();
            let enabled = self.inputs[source.index()].enabled;
            self.disable_input(source, flush_at);
            self.inputs[source.index()] = InputLane::new(enabled);
        }
        let _ = self.asr.send(AsrCommand::Release {
            session: self.session,
        });
        let _ = self.translator.send(TranslationCommand::Release);
        self.defer_translation_warmup = false;
        let _ = self.speaker_jobs.try_send(speakers::Command::Reset);
        self.translating = None;
        self.captions.cancel_pending_speakers();
        self.captions.stop();
        self.elapsed_ms = self.elapsed(now);
        self.started_at = None;
        self.phase = phase;
    }

    pub(super) fn reset(&mut self, now: Instant) {
        self.end(Phase::Idle, now);
        self.captions = Captions::default();
        self.captions.english_target = self.target == crate::recognition::Language::En;
        self.status.clear();
        self.capture_issue = None;
        self.translation_warm_error = None;
        self.speaker_notice.clear();
        self.elapsed_ms = 0;
    }

    pub(super) fn translation_error(&self) -> Option<&str> {
        if !self.phase.session_active() {
            return None;
        }
        self.translation_warm_error
            .as_deref()
            .or_else(|| self.captions.translation_error())
    }

    pub(super) fn retry_translations(&mut self) {
        // Refresh is also used to recheck permissions after the session ends.
        if !self.phase.session_active() {
            return;
        }
        if self.translation_warm_error.is_some() {
            if !self.warm_translator(i64::MAX) {
                return;
            }
            self.translation_warm_error = None;
        }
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
            self.capture
                .media_time(now)
                .duration_since(start)
                .as_millis() as u64
        })
    }
}
