//! Closing an input releases the hardware immediately. Its recognizer
//! stays on the old epoch until it confirms or retracts the last draft.
use super::*;

pub(super) const MAX_DRAINS: usize = 8;

#[derive(Clone, Copy)]
pub(super) struct Progress {
    pub(super) deadline: Instant,
    started: Instant,
    pending: usize,
    lag_ms: i64,
}

impl Pipeline {
    fn frozen_audio(&self) -> (usize, i64) {
        self.inputs
            .iter()
            .filter(|lane| lane.awaiting_asr_drain)
            .chain(self.drains.iter().flatten())
            .filter_map(|lane| lane.feed.as_ref())
            .fold((0, 0), |(count, lag), feed| {
                (count + 1, lag.saturating_add(feed.processing_lag_ms()))
            })
    }

    pub(super) fn watch_drain(&mut self, now: Instant) {
        let (pending, lag_ms) = self.frozen_audio();
        self.drain_progress = (lag_ms > ASR_BACKLOG_MS).then_some(Progress {
            started: now,
            deadline: now + FINISH_TIMEOUT,
            pending,
            lag_ms,
        });
    }

    // If the recognizer drained late, a queued final may have spent most
    // of its grace interval behind the previous translation.
    pub(super) fn completed_final(&mut self, now: Instant) {
        if let Some(p) = &mut self.drain_progress
            && p.pending == 0
            && now < p.deadline
            && self.captions.awaiting_final_translation()
        {
            let limit = p.started + COLD_FINISH_TIMEOUT;
            p.deadline = p.deadline.max((now + FINAL_TRANSLATION_GRACE).min(limit));
        }
    }

    pub(super) fn observe_drain(&mut self, now: Instant, drained: bool) {
        let Some(mut p) = self.drain_progress else {
            return;
        };
        if p.pending == 0 || now >= p.deadline {
            return;
        }
        // Drained is sent after the worker commits its last cursor. Sample
        // before removing that zero-lag feed so the next epoch starts clean.
        let (pending, lag_ms) = self.frozen_audio();
        if drained && pending > 0 {
            // A completed input must keep its translation window even when
            // a different input fails before finishing its own drain.
            self.final_translation_deadline = Some(now + FINAL_TRANSLATION_GRACE);
        }
        let remaining = pending.saturating_sub(usize::from(drained));
        if remaining == 0 {
            let original = p.started + FINISH_TIMEOUT;
            p.deadline = original.max(self.final_translation_deadline.unwrap_or(original));
        } else if pending == p.pending && lag_ms < p.lag_ms {
            // Removing an input can lower the sum without consuming any audio.
            let limit = p.started + COLD_FINISH_TIMEOUT - FINAL_TRANSLATION_GRACE;
            p.deadline = (now + FINISH_TIMEOUT).min(limit);
        }
        p.pending = remaining;
        p.lag_ms = lag_ms;
        self.drain_progress = Some(p);
    }

    pub(super) fn draining(&self, source: InputSource, epoch: u64) -> bool {
        self.drains[source.index()]
            .front()
            .is_some_and(|lane| lane.epoch == epoch)
    }

    pub(super) fn has_drains(&self) -> bool {
        self.drains.iter().any(|queue| !queue.is_empty())
    }

    pub(super) fn enable_recognition(&self, source: InputSource) {
        let index = source.index();
        let lane = self.drains[index].front().unwrap_or(&self.inputs[index]);
        if let Some(feed) = &lane.feed {
            let _ = self.asr.send(AsrCommand::Enable {
                session: self.session,
                source,
                epoch: lane.epoch,
                feed: Arc::clone(feed),
            });
        }
    }

    pub(super) fn queue_drain(&mut self, source: InputSource, lane: InputLane) {
        // Freeze the old permission before a new press reuses the device.
        #[cfg(feature = "private-cli")]
        let lane = InputLane {
            consent: self
                .local_through(source, &lane)
                .map_or(AudioConsent::Unrestricted, AudioConsent::Through),
            ..lane
        };
        let queue = &mut self.drains[source.index()];
        if queue.is_empty() {
            let _ = self.asr.send(AsrCommand::Finish {
                session: self.session,
                source,
                epoch: lane.epoch,
            });
        }
        queue.push_back(lane);
    }

    pub(super) fn complete_drain(&mut self, source: InputSource, now: Instant) {
        let index = source.index();
        if let Some(piece) = self.drains[index]
            .front_mut()
            .and_then(|lane| lane.sentences.flush())
        {
            self.add_caption(source, piece, now);
        }
        self.drains[index].pop_front();
        if !self.drains[index].is_empty() || self.inputs[index].state == InputPhase::Active {
            self.enable_recognition(source);
            let lane = self.drains[index].front().unwrap_or(&self.inputs[index]);
            if !self.drains[index].is_empty() || self.phase == Phase::Finishing {
                let _ = self.asr.send(AsrCommand::Finish {
                    session: self.session,
                    source,
                    epoch: lane.epoch,
                });
            }
        }
        self.changed = true;
    }

    pub(super) fn stop_input(&mut self, source: InputSource, now: Instant) {
        let index = source.index();
        let lane = &self.inputs[index];
        if !self.phase.session_active() || lane.state != InputPhase::Active || lane.feed.is_none() {
            self.disable_input(source, Some(now));
            return;
        }
        let lane = std::mem::replace(&mut self.inputs[index], InputLane::new(false));
        let feed = lane.feed.as_ref().expect("active capture feed");
        feed.advance(self.capture.freeze_audio(self.session, source, lane.epoch));
        feed.retain_tail(|start, end| {
            self.capture
                .read_audio(self.session, source, lane.epoch, start, end)
        });
        let epoch = lane.epoch;
        self.queue_drain(source, lane);
        self.capture.stop_audio(self.session, source, epoch);
    }
}
