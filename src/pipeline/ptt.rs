//! Microphone hardware lifetime and recognition lifetime are independent.
//! Each press gets an input epoch. Warm hardware has a different, longer epoch.
use super::*;
use crate::storage;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;

const MIC: InputSource = InputSource::Microphone;
const INDEX: usize = MIC.index();

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Off,
    Always,
    Hold,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Origin {
    Native,
    Window,
    Button,
}

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    Global,
    #[default]
    Window,
}

#[derive(Deserialize, Serialize)]
struct Preferences {
    key: String,
    fast: bool,
    hold: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            key: if cfg!(target_os = "macos") {
                "AltRight"
            } else {
                "F8"
            }
            .into(),
            fast: false,
            hold: false,
        }
    }
}

fn valid_key(key: &str) -> bool {
    if cfg!(target_os = "macos") && matches!(key, "AltRight" | "MetaRight" | "ControlRight") {
        return true;
    }
    let key = key.strip_prefix("Shift+").unwrap_or(key);
    key.strip_prefix('F')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| {
            (1..=20).contains(&n)
                && (cfg!(target_os = "macos") || n != 12)
                && key == format!("F{n}")
        })
}

struct Device {
    epoch: u64,
    ready: bool,
    start_ms: i64,
}

#[derive(Default)]
pub(crate) struct Controller {
    prefs: Preferences,
    directory: Option<PathBuf>,
    device: Option<Device>,
    owner: Option<Origin>,
    editing: bool,
    scope: Scope,
    label: String,
    reason: String,
    pub(super) notice: String,
}

impl Controller {
    pub(crate) fn load(&mut self, directory: Option<PathBuf>) {
        self.directory = directory;
        if let Some(path) = self.directory.as_ref().map(|d| d.join("microphone.json"))
            && let Ok(prefs) =
                serde_json::from_value::<Preferences>(crate::inventory::read_json(&path))
            && valid_key(&prefs.key)
        {
            self.prefs = prefs;
        }
    }

    fn save(&mut self) {
        let Some(dir) = &self.directory else { return };
        if storage::private_dir().recursive(true).create(dir).is_err()
            || crate::models::atomic_write(
                &dir.join("microphone.json"),
                json!(self.prefs).to_string().as_bytes(),
            )
            .is_err()
        {
            self.notice = "마이크 설정을 저장하지 못했습니다.".into();
        }
    }

    pub(crate) fn shortcut(&mut self, key: String, scope: Scope, label: String, reason: String) {
        if key == self.prefs.key && label.len() <= 128 && reason.len() <= 1000 {
            self.scope = scope;
            self.label = label;
            self.reason = reason;
        }
    }

    fn clear_binding(&mut self) {
        self.scope = Scope::Window;
        self.label.clear();
        self.reason.clear();
    }
}

impl Pipeline {
    pub(super) fn holding_input(&self, source: InputSource) -> bool {
        source == MIC && self.microphone_mode() == Mode::Hold
    }

    pub(crate) fn microphone_mode(&self) -> Mode {
        if !self.inputs[INDEX].enabled && self.inputs[INDEX].state != InputPhase::Error {
            Mode::Off
        } else if self.ptt.prefs.hold {
            Mode::Hold
        } else {
            Mode::Always
        }
    }

    pub(crate) fn ptt_view(&self) -> Value {
        let session = if !self.ptt.editing && matches!(self.phase, Phase::Starting | Phase::Live) {
            self.session
        } else {
            0
        };
        json!({
            "mode":self.microphone_mode(), "session":session,
            "key":self.ptt.prefs.key, "fast":self.ptt.prefs.fast,
            "held":self.ptt.owner.is_some(), "scope":self.ptt.scope,
            "label":self.ptt.label, "reason":self.ptt.reason, "notice":self.ptt.notice,
        })
    }

    // Unregister the old global binding while listening for a replacement key.
    pub(crate) fn edit_ptt(&mut self, editing: bool) {
        if editing && self.ptt.owner.is_some() {
            self.release_press();
        }
        self.ptt.editing = editing;
    }

    pub(crate) fn configure_ptt(&mut self, key: String, fast: bool) {
        if self.phase == Phase::Finishing
            || !valid_key(&key)
            || (self.ptt.prefs.fast == fast && self.ptt.prefs.key == key)
        {
            return;
        }
        let armed = self.microphone_mode() == Mode::Hold;
        if armed {
            self.disarm_ptt();
        }
        if self.ptt.prefs.key != key {
            self.ptt.clear_binding();
        }
        self.ptt.notice.clear();
        self.ptt.prefs.key = key;
        self.ptt.prefs.fast = fast;
        self.ptt.save();
        if armed {
            self.arm_ptt();
        }
    }

    pub(crate) fn set_microphone_mode(&mut self, mode: Mode, now: Instant) {
        if self.phase == Phase::Finishing || mode == self.microphone_mode() {
            return;
        }
        if self.microphone_mode() == Mode::Hold {
            self.disarm_ptt();
        } else if self.inputs[INDEX].enabled {
            self.stop_input(MIC, now);
        }
        self.ptt.notice.clear();
        self.inputs[INDEX] = InputLane::new(mode != Mode::Off);
        if mode != Mode::Off {
            self.ptt.prefs.hold = mode == Mode::Hold;
            self.ptt.save();
        }
        if mode == Mode::Hold {
            self.arm_ptt();
        } else if mode == Mode::Always && self.phase.session_active() {
            self.enable_input(MIC);
        }
        if self.phase == Phase::Live {
            self.update_input_status();
        } else if self.phase == Phase::Idle {
            self.status.clear();
        }
    }

    pub(super) fn toggle_mic(&mut self, now: Instant) {
        let mode = if self.microphone_mode() != Mode::Off {
            Mode::Off
        } else if self.ptt.prefs.hold {
            Mode::Hold
        } else {
            Mode::Always
        };
        self.set_microphone_mode(mode, now);
    }

    pub(super) fn arm_ptt(&mut self) {
        self.inputs[INDEX] = InputLane::new(true);
        if self.ptt.prefs.fast && matches!(self.phase, Phase::Starting | Phase::Live) {
            self.open_device();
        }
    }

    fn open_device(&mut self) {
        self.capture_epoch += 1;
        let epoch = self.capture_epoch;
        self.ptt.device = Some(Device {
            epoch,
            ready: false,
            start_ms: 0,
        });
        self.inputs[INDEX].state = InputPhase::Starting;
        if self.ptt.prefs.fast {
            if !self.capture.start_standby(self.session, epoch) {
                self.ptt.device = None;
                self.ptt_failure(
                    "빠른 시작을 지원하지 않습니다. 마이크 메뉴에서 빠른 시작을 꺼 주세요.".into(),
                    "",
                );
            }
        } else {
            self.capture.start_audio(self.session, MIC, epoch);
        }
    }

    fn close_device(&mut self) {
        if let Some(device) = self.ptt.device.take() {
            self.capture.stop_audio(self.session, MIC, device.epoch);
        }
    }

    pub(super) fn disarm_ptt(&mut self) {
        if self.ptt.owner.is_some() {
            self.release_press();
        }
        self.close_device();
        self.inputs[INDEX] = InputLane::new(true);
    }

    pub(crate) fn hold_mic(&mut self, session: u64, held: bool, origin: Origin, now: Instant) {
        if session != self.session
            || self.ptt.editing
            || !matches!(self.phase, Phase::Starting | Phase::Live)
            || self.microphone_mode() != Mode::Hold
        {
            return;
        }
        if !held {
            if self.ptt.owner == Some(origin) {
                self.release_press();
            }
        } else if self.ptt.owner.is_none() && self.inputs[INDEX].state != InputPhase::Error {
            if self.drains[INDEX].len() >= drain::MAX_DRAINS {
                self.ptt.notice =
                    "이전 음성을 처리 중입니다. 잠시 후 단축키나 마이크 버튼을 다시 누르세요."
                        .into();
                return;
            }
            self.ptt.notice.clear();
            self.ptt.owner = Some(origin);
            match &self.ptt.device {
                None => self.open_device(),
                Some(d) if d.ready => self.begin_press(now),
                _ => (),
            }
        }
        if self.phase == Phase::Live {
            self.update_input_status();
        }
    }

    fn begin_press(&mut self, now: Instant) {
        let Some(device) = self.ptt.device.as_mut() else {
            return;
        };
        if self.ptt.prefs.fast {
            let Some(start) = self.capture.set_gate(self.session, device.epoch, true) else {
                self.ptt_failure(
                    "마이크 입력을 시작하지 못했습니다. 마이크 버튼을 눌러 다시 연결하세요.".into(),
                    "",
                );
                return;
            };
            device.start_ms = start;
        }
        self.capture_epoch += 1;
        self.inputs[INDEX] = InputLane {
            epoch: self.capture_epoch,
            state: InputPhase::Active,
            feed: Some(Arc::new(AudioFeed::for_press())),
            offset_ms: self.elapsed(now) as i64,
            // Cold capture can buffer audio before Ready. A standby gate
            // opens here, so no earlier samples can belong to this press.
            #[cfg(feature = "private-cli")]
            consent: if self.ptt.prefs.fast {
                AudioConsent::Unrestricted
            } else {
                self.inputs[INDEX].consent
            },
            last_pcm: Some(now),
            ..InputLane::new(true)
        };
        if self.drains[INDEX].is_empty() {
            self.enable_recognition(MIC);
        }
    }

    #[cfg(feature = "private-cli")]
    pub(super) fn press_cutoff(&self, begin: bool) -> Option<i64> {
        let device = self.ptt.device.as_ref()?;
        let start = device.start_ms * 16;
        self.capture
            .consent_cutoff(self.session, MIC, device.epoch, begin)
            .filter(|&end| end >= start)
            .map(|end| end - start)
    }

    fn append_press(&self, end_ms: i64) -> bool {
        let (Some(device), Some(feed)) = (&self.ptt.device, &self.inputs[INDEX].feed) else {
            return true;
        };
        let mut cursor = device.start_ms + feed.end();
        if end_ms - cursor > crate::live::PCM_WINDOW_MS {
            return false;
        }
        while cursor < end_ms {
            let until = end_ms.min(cursor + 1000);
            let samples = self
                .capture
                .read_audio(self.session, MIC, device.epoch, cursor, until);
            if samples.len() as i64 != (until - cursor) * 16 {
                return false;
            }
            feed.append_press(samples);
            cursor = until;
        }
        if self.pcm_wakeups && self.drains[INDEX].is_empty() {
            feed.wake(&self.asr);
        }
        true
    }

    fn release_press(&mut self) {
        self.ptt.owner = None;
        let Some(device) = &self.ptt.device else {
            return;
        };
        if self.inputs[INDEX].state == InputPhase::Active {
            let end = if self.ptt.prefs.fast {
                self.capture.set_gate(self.session, device.epoch, false)
            } else {
                Some(self.capture.freeze_audio(self.session, MIC, device.epoch))
            };
            if !end.is_some_and(|end| self.append_press(end)) {
                self.ptt_failure(
                    "마지막 마이크 입력을 확인하지 못했습니다. 마이크 버튼을 눌러 다시 연결하세요."
                        .into(),
                    "",
                );
                return;
            }
            self.queue_press();
        }
        if !self.ptt.prefs.fast {
            self.close_device();
            self.inputs[INDEX] = InputLane::new(true);
        }
        if self.phase == Phase::Live {
            self.update_input_status();
        }
        self.changed = true;
    }

    fn queue_press(&mut self) {
        let lane = std::mem::replace(&mut self.inputs[INDEX], InputLane::new(true));
        if lane.state != InputPhase::Active {
            return;
        }
        self.queue_drain(MIC, lane);
    }

    pub(super) fn ptt_failure(&mut self, message: String, action: &'static str) {
        self.ptt.owner = None;
        self.close_device();
        self.queue_press();
        let lane = &mut self.inputs[INDEX];
        lane.enabled = false;
        lane.state = InputPhase::Error;
        lane.issue = Some((action, message));
        self.update_input_status();
    }

    pub(super) fn hold_audio(
        &mut self,
        epoch: u64,
        event: AudioEvent,
        now: Instant,
        meter: impl FnOnce(InputSource, u16),
    ) -> bool {
        let Some(device) = self.ptt.device.as_mut().filter(|d| d.epoch == epoch) else {
            return false;
        };
        match event {
            AudioEvent::Ready if !device.ready => {
                device.ready = true;
                if self.ptt.owner.is_some() {
                    self.begin_press(now);
                } else {
                    self.inputs[INDEX] = InputLane::new(true);
                }
                if self.phase == Phase::Live {
                    self.update_input_status();
                }
            }
            AudioEvent::Pcm { end_ms, peak }
                if self.ptt.owner.is_some() && device.ready && end_ms > device.start_ms =>
            {
                if !self.append_press(end_ms) {
                    self.ptt_failure(
                        "마이크 입력을 읽지 못했습니다. 마이크 버튼을 눌러 다시 연결하세요.".into(),
                        "",
                    );
                    return true;
                }
                if self.phase == Phase::Live && peak > 8 {
                    meter(MIC, peak);
                }
                let lane = &mut self.inputs[INDEX];
                lane.last_pcm = Some(now);
                if !matches!(lane.signal, InputSignal::Waiting | InputSignal::Stalled) {
                    return false;
                }
                lane.signal = InputSignal::Quiet;
            }
            AudioEvent::Error { action, message } => {
                self.ptt_failure(
                    message,
                    if action == "microphone_permissions" {
                        "microphone_permissions"
                    } else {
                        ""
                    },
                );
            }
            _ => return false,
        }
        true
    }

    pub(super) fn close_ptt(&mut self) {
        self.close_device();
        self.ptt.owner = None;
        self.ptt.editing = false;
    }
}

#[cfg(test)]
#[path = "../tests/ptt.rs"]
mod tests;
