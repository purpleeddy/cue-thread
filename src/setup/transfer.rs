//! Transfer-only jobs cannot publish files or change the running session.
use super::*;
use crate::pipeline::Pipeline;

const YIELD: u64 = 3;
#[derive(Default)]
pub(super) struct State {
    id: String,
    active: bool,
    waiting: bool,
    staged: bool,
    stable_since: Option<Instant>,
}

impl Manager {
    pub fn next_transfer(
        &mut self,
        pipeline: &Pipeline,
        now: Instant,
        events: &Sender<Event>,
    ) -> Option<String> {
        if !self.transfer.active && !self.transfer.staged && !self.transfer.waiting {
            return None;
        }
        let live = pipeline.phase.session_active();
        let lag = pipeline.input_lag_ms();
        if self.transfer.active && live && lag > 1000 {
            let _ = self
                .signal
                .compare_exchange(0, YIELD, Ordering::AcqRel, Ordering::Acquire);
        }
        if self.busy {
            return None;
        }
        if self.transfer.staged && !live {
            return Some(std::mem::take(&mut self.transfer).id);
        }
        if self.transfer.waiting {
            if live && lag >= 500 {
                self.transfer.stable_since = None;
            } else if !live
                || now.duration_since(*self.transfer.stable_since.get_or_insert(now))
                    >= Duration::from_secs(10)
            {
                let id = std::mem::take(&mut self.transfer).id;
                // Resume through the foreground installer only after the meeting.
                if !live {
                    return Some(id);
                }
                self.stage(id, events.clone());
            }
        }
        None
    }

    pub fn stage(&mut self, id: String, events: Sender<Event>) {
        self.transfer_job(id, events, false);
    }
    pub fn cancel_staged(&mut self, id: String, events: Sender<Event>) {
        self.transfer_job(id, events, true);
    }
    pub fn finish_transfer(&mut self, job: &Value) {
        self.busy = false;
        self.transfer = State {
            id: self.current.clone(),
            waiting: job["auto_pause"] == true,
            staged: job["staged"] == true,
            ..State::default()
        };
    }
    fn transfer_job(&mut self, id: String, events: Sender<Event>, cancel: bool) {
        self.busy = true;
        self.current = id.clone();
        self.signal = Arc::default();
        self.transfer = State {
            active: !cancel,
            ..State::default()
        };
        let signal = self.signal.clone();
        self.task = Some(thread::spawn(move || {
            let task = Task {
                context: Context::default(),
                signal,
                events: &events,
                id: &id,
                removal_token: None,
            };
            let mut job = task
                .transfer(cancel)
                .unwrap_or_else(|e| json!({"stage":"error","message":e}));
            job["id"] = json!(id);
            job["action"] = json!("download");
            // A failed transfer can leave resumable files. Refresh only disk
            // information, without probing engines or changing the live pair.
            let storage = if job["auto_pause"] == true || job["staged"] == true {
                None
            } else {
                models::model_root()
                    .and_then(|root| task.script(&root, "scan"))
                    .ok()
            };
            let _ = events.send(Event::TransferFinished(job, storage));
        }));
    }
}

impl Task<'_> {
    fn transfer(&self, cancel: bool) -> Result<Value> {
        let root = models::model_root()?;
        let _lock = lock_operation(&root)?;
        setup_selection(&root)?;
        let pending = root.join("pending.json");
        let saved = read_json(&pending);
        if pending.exists() && (saved["id"] != self.id || saved["action"] != "download") {
            return Err("기존 다운로드를 마치거나 취소하세요.".into());
        }
        if !cancel {
            models::atomic_write(
                &pending,
                json!({"id":self.id,"action":"download"})
                    .to_string()
                    .as_bytes(),
            )?;
            let transferred = store::run(
                &root,
                "stage",
                self.id,
                || self.signal.load(Ordering::Acquire) != 0,
                |mut job| {
                    job["action"] = json!("download");
                    self.progress(job);
                },
            );
            match self.signal.load(Ordering::Acquire) {
                YIELD => {
                    return Ok(
                        json!({"stage":"paused","auto_pause":true,"message":"자막이 원활해지면 자동으로 이어받습니다."}),
                    );
                }
                PAUSE => {
                    return Ok(json!({"stage":"paused","message":"다운로드를 일시 정지했습니다."}));
                }
                CANCEL => (),
                _ => {
                    if let Err(error) = transferred {
                        release_pending(&pending, self.id)?;
                        return Err(error);
                    }
                    return Ok(
                        json!({"stage":"paused","staged":true,"message":"번역을 마치면 파일을 확인합니다."}),
                    );
                }
            }
        }
        self.script(&root, "cancel")?;
        release_pending(&pending, self.id)?;
        Ok(json!({"stage":"idle"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{capture::Silent, pipeline::Phase};

    #[test]
    fn deferred_download_survives_scan_and_resumes_once_after_stop() {
        let mut pipeline = Pipeline::new(
            Arc::default(),
            mpsc::channel().0,
            mpsc::channel().0,
            mpsc::sync_channel(1).0,
            Arc::new(Silent),
        );
        let (events, _) = mpsc::channel();
        let now = Instant::now();
        let id = "turbo_hy18q4";
        for (job, expected) in [
            (json!({"stage":"paused","staged":true}), Some(id)),
            (json!({"stage":"paused","auto_pause":true}), Some(id)),
            (json!({"stage":"paused"}), None),
        ] {
            let mut manager = Manager {
                current: id.into(),
                busy: true,
                ..Manager::default()
            };
            assert!(!manager.scanning());
            manager.finish_transfer(&job);
            // A scan owns the foreground slot while the download awaits publication.
            manager.current.clear();
            manager.busy = true;
            assert!(manager.scanning());
            pipeline.phase = Phase::Idle;
            assert_eq!(manager.next_transfer(&pipeline, now, &events), None);
            manager.busy = false;
            for phase in [Phase::Live, Phase::Finishing] {
                pipeline.phase = phase;
                assert_eq!(manager.next_transfer(&pipeline, now, &events), None);
            }
            pipeline.phase = Phase::Stopped;
            assert_eq!(
                manager.next_transfer(&pipeline, now, &events).as_deref(),
                expected
            );
            assert_eq!(manager.next_transfer(&pipeline, now, &events), None);
        }
    }
}
