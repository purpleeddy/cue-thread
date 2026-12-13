//! Private pipes to the WebView and sound host. Never serve UI or audio over TCP.
use crate::{Event, Request, captions::AudioEvent, live::InputSource, models};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::Write,
    path::Path,
    process::Stdio,
    sync::{
        Condvar, Mutex, OnceLock,
        mpsc::{self, Sender},
    },
    thread,
    time::Duration,
};

static OUT: OnceLock<Sender<String>> = OnceLock::new();
const WINDOW: usize = 60_000 * 16;
#[derive(Default)]
struct Ring {
    key: (u64, u64),
    samples: VecDeque<i16>,
    end: i64,
    frozen: bool,
}
impl Ring {
    fn push(&mut self, start: i64, block: &[u8]) {
        if self.frozen
            || self.end != start
            || !block.len().is_multiple_of(32)
            || block.len() > 32000
        {
            return;
        }
        self.samples.extend(
            block
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]])),
        );
        self.end += (block.len() / 32) as i64;
        self.samples
            .drain(..self.samples.len().saturating_sub(WINDOW));
    }
    fn read(&self, start: i64, end: i64) -> Vec<i16> {
        let first = self.end - (self.samples.len() / 16) as i64;
        if start < first || start >= end || start >= self.end {
            return vec![];
        }
        self.samples
            .range(
                (start - first) as usize * 16
                    ..(end.min(self.end).min(start + 20000) - first) as usize * 16,
            )
            .copied()
            .collect()
    }
}
static AUDIO: Mutex<[Ring; 2]> = Mutex::new(
    [const {
        Ring {
            key: (0, 0),
            samples: VecDeque::new(),
            end: 0,
            frozen: false,
        }
    }; 2],
);
static FROZEN: Condvar = Condvar::new();

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Message {
    Ui {
        data: Request,
    },
    Audio {
        session: u64,
        source: u32,
        epoch: u64,
        data: AudioEvent,
    },
    Pcm {
        session: u64,
        source: u32,
        epoch: u64,
        start_ms: i64,
        pcm: String,
    },
    Frozen {
        session: u64,
        source: u32,
        epoch: u64,
    },
}
fn receive(message: Message, events: &Sender<Event>) {
    match message {
        Message::Ui { data } => {
            let _ = events.send(Event::Ui(data));
        }
        Message::Audio {
            session,
            source,
            epoch,
            data,
        } => {
            if let Some(source) = InputSource::from_raw(source) {
                let _ = events.send(Event::Audio {
                    session,
                    source,
                    epoch,
                    event: data,
                });
            }
        }
        Message::Pcm {
            session,
            source,
            epoch,
            start_ms,
            pcm,
        } => {
            if let Some(r) = AUDIO.lock().unwrap().get_mut(source as usize)
                && r.key == (session, epoch)
                && let Ok(bytes) = STANDARD.decode(pcm)
            {
                r.push(start_ms, &bytes);
            }
        }
        Message::Frozen {
            session,
            source,
            epoch,
        } => {
            if let Some(r) = AUDIO.lock().unwrap().get_mut(source as usize)
                && r.key == (session, epoch)
            {
                r.frozen = true;
                FROZEN.notify_all();
            }
        }
    }
}
fn send(message: Value) {
    if let Some(out) = OUT.get() {
        let _ = out.send(message.to_string());
    }
}

pub fn run(events: Sender<Event>) {
    let mut command = models::local_command(&models::runtime_python());
    command
        .args([
            "-I",
            "-X",
            "utf8",
            "-B",
            "-u",
            "-c",
            include_str!("../support/desktop.py"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            eprintln!("CueThread 창을 시작할 수 없습니다: {e}");
            return;
        }
    };
    let mut input = child.stdin.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    let html = crate::interface()
        .replace("이 Mac을", "이 기기를")
        .replace("이 Mac", "이 기기")
        .replace("Mac에서", "기기에서")
        .replace("macOS 앱", "앱")
        .replace("Finder에서 보기", "폴더 열기")
        .replace('⌘', "Ctrl")
        .replace("Meta+", "Control+");
    tx.send(json!({"op":"init","html":html}).to_string())
        .unwrap();
    OUT.set(tx).unwrap();
    thread::spawn(move || {
        for message in rx {
            if writeln!(input, "{message}").is_err() {
                break;
            }
        }
    });
    for line in models::line_channel(child.stdout.take().unwrap()) {
        let Ok(line) = line else { break };
        if let Ok(message) = serde_json::from_slice(&line) {
            receive(message, &events);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}
pub fn show(json: String) {
    if let Some(out) = OUT.get() {
        let _ = out.send(format!(r#"{{"op":"show","data":{json}}}"#));
    }
}
pub fn start_audio(session: u64, source: InputSource, epoch: u64) {
    if crate::eval_replay::start_audio(session, source, epoch) {
        return;
    }
    AUDIO.lock().unwrap()[source.index()] = Ring {
        key: (session, epoch),
        ..Default::default()
    };
    send(json!({"op":"start","session":session,"source":source.index(),"epoch":epoch}));
}
pub fn stop_audio(session: u64, source: InputSource, epoch: u64) {
    if crate::eval_replay::is_active() {
        return;
    }
    send(json!({"op":"stop","session":session,"source":source.index(),"epoch":epoch}));
    let r = &mut AUDIO.lock().unwrap()[source.index()];
    if r.key == (session, epoch) {
        *r = Ring::default();
    }
}
pub fn freeze_audio(session: u64, source: InputSource, epoch: u64) -> i64 {
    if crate::eval_replay::is_active() || cfg!(test) {
        return 0;
    }
    let index = source.index();
    send(json!({"op":"freeze","session":session,"source":index,"epoch":epoch}));
    let (mut rings, _) = FROZEN
        .wait_timeout_while(AUDIO.lock().unwrap(), Duration::from_secs(1), |a| {
            a[index].key == (session, epoch) && !a[index].frozen
        })
        .unwrap();
    let r = &mut rings[index];
    if r.key != (session, epoch) {
        return 0;
    }
    r.frozen = true;
    r.end
}
pub fn read_audio(session: u64, source: InputSource, epoch: u64, start: i64, end: i64) -> Vec<i16> {
    if let Some(v) = crate::eval_replay::read_audio(session, source, epoch, start, end) {
        return v;
    }
    let r = &AUDIO.lock().unwrap()[source.index()];
    if r.key != (session, epoch) {
        return vec![];
    }
    r.read(start, end)
}
pub fn open_permissions() {
    send(json!({"op":"permissions"}));
}
pub fn open_microphone_permissions() {
    send(json!({"op":"microphone"}));
}

pub fn session_timestamp(epoch_ms: u64) -> Option<String> {
    let result=models::local_command(&models::runtime_python()).args(["-I","-c",
    "import datetime,sys; print(datetime.datetime.fromtimestamp(int(sys.argv[1])//1000).strftime('%Y-%m-%d_%H-%M-%S'))"])
    .arg(epoch_ms.to_string()).output().ok()?;
    let stamp = String::from_utf8(result.stdout).ok()?.trim().to_string();
    (result.status.success() && stamp.len() == 19 && stamp.is_ascii()).then_some(stamp)
}
pub fn reveal_record(path: &Path) {
    let _ = std::process::Command::new(if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    })
    .arg(path)
    .status();
}
pub fn trash_record(path: &Path) -> bool {
    models::local_command(&models::runtime_python())
        .args([
            "-I",
            "-c",
            "import sys,send2trash; send2trash.send2trash(sys.argv[1])",
        ])
        .arg(path)
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_clock_is_bounded_and_freezes() {
        let mut r = Ring::default();
        for t in 0..61 {
            r.push(t * 1000, &vec![t as u8; 32000]);
        }
        assert!(r.read(0, 1).is_empty());
        assert_eq!(r.read(1000, 1001), vec![257; 16]);
        r.push(60000, &[0; 32]);
        r.frozen = true;
        r.push(61000, &[0; 32]);
        assert_eq!(r.end, 61000);
        assert_eq!(r.read(60999, 62000).len(), 16);
    }
}
