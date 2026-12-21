//! Closing an input releases the hardware immediately. Its recognizer
//! stays on the old epoch until it confirms or retracts the last draft.
use super::*;

pub(super) const MAX_DRAINS: usize = 8;

impl Pipeline {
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
