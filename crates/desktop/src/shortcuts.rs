//! A validated session snapshot is the only way to arm a native shortcut.
//! Registration lives off the UI thread, including portal permission dialogs.
use crate::Ui;
use serde_json::{Value, json};
use std::{
    fmt,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime},
};

pub(crate) const CONFLICT: &str =
    "단축키를 등록하지 못했습니다. 다른 앱이나 시스템에서 쓰지 않는 기능 키를 선택하세요.";
#[cfg(any(target_os = "linux", test))]
pub(crate) const UNAVAILABLE: &str =
    "다른 앱에서는 단축키를 쓸 수 없습니다. CueThread 창에서 단축키나 마이크 버튼을 길게 누르세요.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub number: u8,
    pub shift: bool,
}

impl Key {
    pub fn parse(value: &str) -> Option<Self> {
        let shift = value.starts_with("Shift+");
        let function = value.strip_prefix("Shift+").unwrap_or(value);
        let number = function.strip_prefix('F')?.parse::<u8>().ok()?;
        let key = Self { number, shift };
        ((1..=20).contains(&number) && number != 12 && key.to_string() == value).then_some(key)
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}F{}",
            if self.shift { "Shift+" } else { "" },
            self.number
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    session: u64,
    key: Key,
}

impl Target {
    fn parse(ptt: &Value) -> Option<Self> {
        let session = ptt["session"].as_u64()?;
        if ptt["mode"] != "hold" || !(1..1 << 53).contains(&session) {
            return None;
        }
        let key = Key::parse(match ptt.get("key") {
            Some(value) => value.as_str()?,
            None => "F8",
        })?;
        Some(Self { session, key })
    }
}

pub(crate) struct Shortcuts {
    ui: Ui,
    binding: Option<Arc<Binding>>,
    worker: Arc<Mutex<()>>,
}

impl Shortcuts {
    pub fn new(ui: Ui) -> Self {
        Self {
            ui,
            binding: None,
            worker: Default::default(),
        }
    }

    pub fn snapshot(&mut self, value: &Value) {
        // A meter updates only the level. It has no binding or session data.
        if let Some(ptt) = value.get("ptt") {
            self.configure(ptt);
        }
    }

    pub fn configure(&mut self, ptt: &Value) {
        let target = Target::parse(ptt);
        if target != self.binding.as_ref().map(|b| b.target) {
            let stale = ptt["scope"] == "global"
                || ["label", "reason"]
                    .iter()
                    .any(|key| ptt[key].as_str().is_some_and(|s| !s.is_empty()));
            self.replace(target, stale);
        }
    }

    pub fn retry(&mut self) {
        if let Some(binding) = &self.binding {
            let stale = binding.state.lock().unwrap().status.is_some();
            self.replace(Some(binding.target), stale);
        }
    }

    pub fn release(&self) {
        if let Some(binding) = &self.binding {
            binding.edge(false);
        }
    }

    fn replace(&mut self, target: Option<Target>, stale: bool) {
        if let Some(previous) = self.binding.take() {
            previous.cancel();
        }
        let Some(target) = target else { return };
        let binding = Arc::new(Binding {
            ui: self.ui.clone(),
            target,
            state: Default::default(),
        });
        if stale {
            (self.ui)(json!({"type":"ptt_shortcut","key":target.key.to_string(),
                              "scope":"window","label":"","reason":""}));
        }
        self.binding = Some(binding.clone());
        let worker = self.worker.clone();
        // Serialize registrations. A new session can see the old grab as a
        // conflict until its worker has released it.
        thread::spawn(move || {
            let _guard = worker.lock().unwrap();
            if binding.active()
                && let Err(reason) = crate::native::shortcut(&binding)
            {
                binding.report("", reason);
            }
        });
    }
}

impl Drop for Shortcuts {
    fn drop(&mut self) {
        self.replace(None, false);
    }
}

#[derive(Default)]
struct State {
    stopped: bool,
    status: Option<Value>,
    held: bool,
}

pub(crate) struct Binding {
    ui: Ui,
    target: Target,
    state: Mutex<State>,
}

impl Binding {
    pub fn key(&self) -> Key {
        self.target.key
    }

    pub fn active(&self) -> bool {
        !self.state.lock().unwrap().stopped
    }

    fn set_held(&self, state: &mut State, held: bool) {
        if state.held != held {
            state.held = held;
            (self.ui)(
                json!({"type":"ptt_held","origin":"native","session":self.target.session,"held":held}),
            );
        }
    }

    pub fn edge(&self, held: bool) {
        let mut state = self.state.lock().unwrap();
        if !state.stopped
            && state
                .status
                .as_ref()
                .is_some_and(|s| s["scope"] == "global")
        {
            self.set_held(&mut state, held);
        }
    }

    pub fn report(&self, label: &str, reason: &str) {
        let key = self.key().to_string();
        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
        let label = if label.is_empty() || label.eq_ignore_ascii_case(&key) {
            &key
        } else {
            &label
        };
        let mut end = label.len().min(128);
        while !label.is_char_boundary(end) {
            end -= 1;
        }
        let status = json!({"type":"ptt_shortcut","key":key,
            "scope":if reason.is_empty() { "global" } else { "window" },
            "label":&label[..end],"reason":reason});
        let mut state = self.state.lock().unwrap();
        if !state.stopped && state.status.as_ref() != Some(&status) {
            self.set_held(&mut state, false);
            state.status = Some(status.clone());
            (self.ui)(status);
        }
    }

    fn cancel(&self) {
        let mut state = self.state.lock().unwrap();
        state.stopped = true;
        self.set_held(&mut state, false);
    }

    // A suspended process can miss key-up. Drop queued activations on the
    // first tick after resume, including a backwards wall-clock jump.
    pub fn tick(&self, last: &mut SystemTime) -> Option<bool> {
        thread::sleep(Duration::from_millis(12));
        if !self.active() {
            return None;
        }
        let now = SystemTime::now();
        let suspended = !now
            .duration_since(*last)
            .is_ok_and(|d| d < Duration::from_secs(1));
        *last = now;
        if suspended {
            self.edge(false)
        }
        Some(suspended)
    }
}

/// Only a registered press can begin a hold. Polling the physical keys can
/// end it but must never re-open it after a modifier change or suspend.
#[derive(Default)]
pub(crate) struct Physical {
    tracking: bool,
    held: bool,
}

impl Physical {
    pub fn polling(&self) -> bool {
        self.tracking
    }

    pub fn update(&mut self, pressed: bool, down: bool, allowed: bool) -> Option<bool> {
        let was_held = self.held;
        if pressed && !self.tracking {
            self.held = true;
            self.tracking = true;
        }
        self.tracking &= down;
        self.held &= self.tracking && allowed;
        (was_held != self.held).then_some(self.held)
    }
}

#[cfg(test)]
mod tests;
