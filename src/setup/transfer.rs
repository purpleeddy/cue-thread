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
        let lag = pipeline
            .inputs
            .iter()
            .filter_map(|input| input.feed.as_ref())
            .map(|feed| feed.processing_lag_ms())
            .max()
            .unwrap_or(0);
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
                signal,
                events: &events,
                id: &id,
            };
            let mut job = task
                .transfer(cancel)
                .unwrap_or_else(|e| json!({"stage":"error","message":e}));
            job["id"] = json!(id);
            job["action"] = json!("download");
            let _ = events.send(Event::TransferFinished(job));
        }));
    }
}

impl Task<'_> {
    fn transfer(&self, cancel: bool) -> Result<Value> {
        let root = models::model_root()?;
        let _lock = lock_operation(&root)?;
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
                    transferred?;
                    return Ok(
                        json!({"stage":"paused","staged":true,"message":"번역을 마치면 파일을 확인합니다."}),
                    );
                }
            }
        }
        self.script(&root, "cancel")?;
        fs::remove_file(pending).map_err(|_| "다운로드 상태를 확인하세요.")?;
        Ok(json!({"stage":"idle"}))
    }
}
