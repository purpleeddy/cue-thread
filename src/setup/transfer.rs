//! Transfer-only jobs cannot publish files or change the running session.
use super::*;
use crate::pipeline::Pipeline;
use std::{path::PathBuf, sync::OnceLock};

#[derive(Clone, Copy, PartialEq)]
enum Transfer {
    Start,
    Resume,
    Cancel,
}

impl Transfer {
    fn claim<'a>(self, root: &'a Path, id: &str) -> Result<pending::Reservation<'a>> {
        // Another window may have cancelled the job while this one yielded.
        if self == Self::Resume {
            pending::resume(root, id, "download")?;
        }
        pending::Reservation::claim(root, id, "download", false)
    }
}

#[derive(Default)]
pub(super) struct State {
    id: String,
    active: bool,
    waiting: bool,
    staged: bool,
    stable_since: Option<Instant>,
    guard: Arc<OnceLock<(PathBuf, OperationLock)>>,
}

impl Manager {
    // Staging only writes partial files. A local change in this window can
    // use the lock it already holds, including while the worker is exiting.
    pub(super) fn selection_lock(&self, root: &Path) -> Result<Option<OperationLock>> {
        if self
            .transfer
            .guard
            .get()
            .is_some_and(|(path, _)| path == root)
        {
            return Ok(None);
        }
        lock_operation(root).map(Some)
    }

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
                self.transfer_job(id, events.clone(), Transfer::Resume);
            }
        }
        None
    }

    pub fn stage(&mut self, id: String, events: Sender<Event>, resume: bool) {
        let intent = if resume {
            Transfer::Resume
        } else {
            Transfer::Start
        };
        self.transfer_job(id, events, intent);
    }
    pub fn cancel_staged(&mut self, id: String, events: Sender<Event>) {
        self.transfer_job(id, events, Transfer::Cancel);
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
    fn transfer_job(&mut self, id: String, events: Sender<Event>, intent: Transfer) {
        self.busy = true;
        self.current = id.clone();
        self.signal = Arc::default();
        self.transfer = State {
            active: intent != Transfer::Cancel,
            ..State::default()
        };
        let signal = self.signal.clone();
        let guard = self.transfer.guard.clone();
        self.task = Some(thread::spawn(move || {
            let task = Task {
                context: Context::default(),
                signal,
                events: &events,
                id: &id,
                confirmation: None,
            };
            let mut job = task
                .transfer(intent, &guard)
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
            // The receiver can start verification as soon as it releases its own guard.
            drop(guard);
            let _ = events.send(Event::TransferFinished(job, storage));
        }));
    }
}

impl Task<'_> {
    fn transfer(
        &self,
        intent: Transfer,
        guard: &OnceLock<(PathBuf, OperationLock)>,
    ) -> Result<Value> {
        let root = models::model_root()?;
        let lock = lock_operation(&root)?;
        guard
            .set((root.clone(), lock))
            .map_err(|_| "다른 모델 작업이 진행 중입니다. 잠시 후 다시 시도하세요.")?;
        setup_selection(&root)?;
        if intent == Transfer::Cancel {
            pending::check_cancel(&root, self.id, true)?;
        } else {
            let reservation = match intent.claim(&root, self.id) {
                Err(e) if e == pending::UNAVAILABLE && pending::job(&root)["id"] == self.id => {
                    return Ok(json!({"stage":"paused","resume_blocked":true,"message":e}));
                }
                result => result?,
            };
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
            reservation.check(&transferred)?;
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
                        pending::release(&root, self.id)?;
                        return Err(error);
                    }
                    return Ok(
                        json!({"stage":"paused","staged":true,"message":"번역을 마치면 파일을 확인합니다."}),
                    );
                }
            }
        }
        self.script(&root, "cancel")?;
        pending::release(&root, self.id)?;
        Ok(json!({"stage":"idle"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resume_never_recreates_a_cancelled_or_replaced_download() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let record = root.join("pending.json");
        let id = "light";
        Transfer::Start.claim(root, id).unwrap();
        Transfer::Resume.claim(root, id).unwrap();
        pending::release(root, id).unwrap();
        assert!(Transfer::Resume.claim(root, id).is_err());
        assert!(!record.exists());
        for (next, action) in [("light", "install"), ("balanced", "download")] {
            pending::Reservation::claim(root, next, action, false).unwrap();
            let before = fs::read(&record).unwrap();
            assert!(Transfer::Resume.claim(root, id).is_err());
            assert_eq!(fs::read(&record).unwrap(), before);
            pending::release(root, next).unwrap();
        }
    }
    use crate::{capture::Silent, pipeline::Phase};

    #[test]
    fn staging_allows_this_windows_switches_and_protects_against_other_writers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut manager = Manager::default();
        let lock = lock_operation(root).unwrap();
        assert!(manager.transfer.guard.set((root.to_owned(), lock)).is_ok());
        assert!(manager.selection_lock(root).unwrap().is_none());
        assert!(Manager::default().selection_lock(root).is_err());
        assert!(lock_operation(root).is_err());
        manager.finish_transfer(&json!({"staged":true}));
        assert!(manager.selection_lock(root).unwrap().is_some());
    }

    #[test]
    fn explicit_controls_override_a_pending_automatic_pause() {
        for (cancel, expected) in [(false, PAUSE), (true, CANCEL)] {
            let mut manager = Manager {
                current: "light".into(),
                busy: true,
                signal: Arc::new(AtomicU64::new(YIELD)),
                ..Manager::default()
            };
            manager.interrupt("light", cancel);
            assert_eq!(manager.signal.load(Ordering::Acquire), expected);
            manager.shutdown();
            assert_eq!(manager.signal.load(Ordering::Acquire), expected);
        }
    }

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
