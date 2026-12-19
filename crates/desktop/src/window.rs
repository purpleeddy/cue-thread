use crate::{
    Audio, Input, Signal, Ui,
    bridge::{self, Action},
    native,
    preferences::{Frame, Preferences},
    shortcuts::Shortcuts,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

enum Command {
    Show(String),
    Settings(bool),
}

pub struct Desktop {
    pub audio: Audio,
    commands: Sender<Command>,
}

impl Desktop {
    pub fn show(&self, json: String) {
        let _ = self.commands.send(Command::Show(json));
    }
    pub fn settings(&self, microphone: bool) {
        let _ = self.commands.send(Command::Settings(microphone));
    }
}

pub struct Window {
    ui: Ui,
    commands: Receiver<Command>,
    shortcuts: RefCell<Shortcuts>,
    press: Cell<Option<(u64, &'static str)>>,
    choosing: Cell<bool>,
    ready: Cell<bool>,
    failed: Cell<bool>,
    check: bool,
    started: Instant,
    pub(crate) preferences: Preferences,
}

pub fn channel(
    check: bool,
    ui: impl Fn(Value) + Send + Sync + 'static,
    notify: impl Fn(u64, Input, u64, Signal) + Send + Sync + 'static,
) -> (Desktop, Window) {
    let ui: Ui = Arc::new(ui);
    let (commands, rx) = mpsc::channel();
    let desktop = Desktop {
        commands,
        audio: Audio::new(notify),
    };
    let window = Window {
        shortcuts: RefCell::new(Shortcuts::new(ui.clone())),
        ui,
        commands: rx,
        check,
        started: Instant::now(),
        ready: Cell::new(false),
        press: Cell::new(None),
        choosing: Cell::new(false),
        failed: Cell::new(false),
        preferences: Preferences::current(),
    };
    (desktop, window)
}

impl Window {
    pub fn run(self, html: &str) -> Result<(), &'static str> {
        let document = bridge::interface(html, &self.preferences.theme(), cfg!(windows));
        let window = Rc::new(self);
        let result = native::run(window.clone(), &document);
        window.release();
        window.shortcuts.borrow_mut().configure(&Value::Null);
        result?;
        if window.failed.get() {
            return Err("앱 화면과의 연결이 끊겼습니다. CueThread를 다시 실행하세요.");
        }
        window
            .ready
            .get()
            .then_some(())
            .ok_or("앱 화면을 초기화하지 못했습니다.")
    }

    pub(crate) fn renderer_failed(&self) {
        self.failed.set(true);
        self.release();
    }

    pub(crate) fn save_frame(&self, bounds: Frame) {
        if !self.check {
            let _ = self
                .preferences
                .save("window.json", &json!(bounds).to_string());
        }
    }

    pub(crate) fn release(&self) {
        self.shortcuts.borrow().release();
        if let Some((session, origin)) = self.press.take() {
            (self.ui)(json!({"type":"ptt_held","session":session,"origin":origin,"held":false}));
        }
    }

    pub(crate) fn post(&self, raw: &str) {
        let Some(action) = bridge::parse(raw) else {
            return;
        };
        if self.check {
            if matches!(action, Action::Request(ref data) if data["type"] == "ready") {
                self.ready.set(true);
            }
            return;
        }
        match action {
            Action::SetTheme(theme) => {
                let _ = self.preferences.save("theme", &theme);
            }
            Action::ChooseFolder => self.choosing.set(true),
            Action::RetryShortcut => self.shortcuts.borrow_mut().retry(),
            Action::Request(request) => {
                if request["type"] == "ready" {
                    self.ready.set(true);
                }
                if request["type"] == "ptt_held" {
                    let origin = if request["origin"] == "window" {
                        "window"
                    } else {
                        "button"
                    };
                    let key = (request["session"].as_u64().unwrap(), origin);
                    if request["held"] == true {
                        if self.press.get().is_some() {
                            return;
                        }
                        self.press.set(Some(key));
                    } else if self.press.get() == Some(key) {
                        self.press.set(None);
                    }
                }
                (self.ui)(request);
            }
        }
    }

    /// Pump outside WebView callbacks. WebView2 forbids a nested modal loop or
    /// teardown while its message callback is still on the stack.
    pub(crate) fn pump(
        &self,
        run_script: impl Fn(&str),
        choose_folder: impl FnOnce() -> Option<String>,
    ) -> bool {
        if self.failed.get()
            || self.check && self.ready.get()
            || !self.ready.get() && self.started.elapsed() >= Duration::from_secs(45)
        {
            return false;
        }
        if self.choosing.replace(false) {
            self.release();
            if let Some(path) = choose_folder() {
                (self.ui)(json!({"type":"choose_model_folder","parent":path}));
            }
        }
        for command in self.commands.try_iter().take(64) {
            match command {
                Command::Show(snapshot) => {
                    let Ok(value) = serde_json::from_str::<Value>(&snapshot) else {
                        continue;
                    };
                    self.shortcuts.borrow_mut().snapshot(&value);
                    run_script(&bridge::snapshot(&snapshot));
                }
                Command::Settings(microphone) => {
                    if !native::settings(microphone) {
                        run_script(&format!("window.cueSettingsUnavailable?.({microphone})"));
                    }
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(check: bool) -> (Desktop, Window, Receiver<Value>, tempfile::TempDir) {
        let (tx, rx) = mpsc::channel();
        let (desktop, mut window) = channel(
            check,
            move |data| {
                tx.send(data).unwrap();
            },
            |_, _, _, _| panic!(),
        );
        let root = tempfile::tempdir().unwrap();
        window.preferences = Preferences(Some(root.path().join("CueThread")));
        (desktop, window, rx, root)
    }

    #[test]
    fn preferences_persist_in_the_config_directory_but_launch_checks_never_write() {
        let (_desktop, window, _, _temp) = fixture(false);
        window.post(r#"{"type":"set_theme","theme":"light"}"#);
        window.post(r#"{"type":"set_theme","theme":"unknown"}"#);
        assert_eq!(window.preferences.theme(), "light");
        window.post(r#"{"type":"set_theme","theme":"black"}"#);
        assert_eq!(window.preferences.theme(), "black");
        let frame = [-1100, 80, 680, 740];
        window.save_frame(frame);
        assert_eq!(window.preferences.saved(), Some(frame));

        let (_desktop, check, rx, _temp) = fixture(true);
        check.post(r#"{"type":"set_theme","theme":"light"}"#);
        check.post(r#"{"type":"start"}"#);
        check.save_frame(frame);
        assert!(check.preferences.saved().is_none());
        assert!(check.preferences.theme().is_empty());
        assert!(check.pump(|_| panic!(), || panic!()));
        check.post(r#"{"type":"ready"}"#);
        assert!(!check.pump(|_| panic!(), || panic!()));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn folder_choice_is_native_deferred_and_cancelable() {
        let (_desktop, window, rx, _temp) = fixture(false);
        window.post(r#"{"type":"choose_model_folder","parent":"/untrusted"}"#);
        assert!(rx.try_recv().is_err());
        window.pump(|_| panic!(), || None);
        assert!(rx.try_recv().is_err());
        window.post(r#"{"type":"choose_model_folder"}"#);
        window.pump(|_| panic!(), || Some("/local/폴더".into()));
        assert_eq!(
            rx.try_recv().unwrap(),
            json!({"type":"choose_model_folder","parent":"/local/폴더"})
        );
    }

    #[test]
    fn focus_loss_releases_the_same_window_or_button_press_once() {
        let (_desktop, window, rx, _temp) = fixture(false);
        for origin in ["window", "button"] {
            let payload = json!({"type":"ptt_held","origin":origin,"session":9,"held":true});
            window.post(&payload.to_string());
            window.release();
            window.release();
            assert_eq!(rx.try_recv().unwrap(), payload);
            assert_eq!(
                rx.try_recv().unwrap(),
                json!({"type":"ptt_held","origin":origin,"session":9,"held":false})
            );
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn renderer_loss_releases_the_press_and_stops_the_pump() {
        let (_desktop, window, rx, _temp) = fixture(false);
        window.post(r#"{"type":"ptt_held","origin":"button","session":5,"held":true}"#);
        window.renderer_failed();
        assert!(!window.pump(|_| panic!(), || panic!()));
        assert_eq!(rx.try_recv().unwrap()["held"], true);
        assert_eq!(rx.try_recv().unwrap()["held"], false);
    }

    #[test]
    fn snapshots_and_meters_reach_the_document_in_order() {
        let (desktop, window, _rx, _temp) = fixture(false);
        let data = [
            r#"{"ptt":{"mode":"off","session":0}}"#,
            r#"{"meter":"system","peak":40}"#,
        ];
        for raw in data {
            desktop.show(raw.to_string());
        }
        let scripts = RefCell::new(Vec::new());
        window.pump(|s| scripts.borrow_mut().push(s.to_owned()), || panic!());
        assert_eq!(*scripts.borrow(), data.map(bridge::snapshot));
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    #[test]
    fn unavailable_settings_reports_the_requested_source() {
        let (desktop, window, _rx, _temp) = fixture(false);
        desktop.settings(false);
        desktop.settings(true);
        let scripts = RefCell::new(Vec::new());
        window.pump(|s| scripts.borrow_mut().push(s.to_owned()), || panic!());
        assert_eq!(
            *scripts.borrow(),
            [
                "window.cueSettingsUnavailable?.(false)",
                "window.cueSettingsUnavailable?.(true)"
            ]
        );
    }
}
