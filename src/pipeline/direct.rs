//! One consented capture epoch and one live session. No local recognizer,
//! translator, speaker analysis or text-provider fallback runs on this route.
use super::{InputPhase, InputSignal, InputSource, Phase, Pipeline};
use crate::{
    captions::DirectRows,
    private_providers,
    recognition::Language,
    runtime_process::{Process, line_channel_with_wake},
};
use std::{
    io::Write,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

const SETUP: &str = "Codex Live 실행 환경을 확인하세요.";
const CONNECT: &str = "Codex Live에 연결할 수 없습니다. 네트워크와 Codex CLI를 확인하세요.";
const LOST: &str = "Codex Live 연결이 끊겼습니다. 받은 자막까지 남겼습니다.";
const LOGIN: &str = "Codex CLI에서 유료 ChatGPT 계정으로 로그인하세요.";

// Public benchmark only. Never forward arbitrary bridge metadata into a trace.
#[cfg(test)]
#[derive(serde::Deserialize, serde::Serialize)]
struct Startup {
    initialized: u32,
    imports: u32,
    account: u32,
    thread: u32,
    offer: u32,
    accepted: u32,
    answer: u32,
    remote: u32,
    connected: u32,
}

#[derive(serde::Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Message {
    Ready {
        #[cfg(test)]
        startup_ms: Option<Startup>,
    },
    Delta {
        role: Role,
        text: String,
    },
    Done {
        role: Role,
        text: String,
    },
    Error {
        code: String,
    },
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    User,
    Assistant,
}

struct Bridge {
    process: Process,
    _root: tempfile::TempDir,
    lines: Receiver<Result<Vec<u8>, String>>,
    audio: Option<SyncSender<Vec<i16>>>,
}

// A transcript can arrive between device callbacks or after capture stops.
// Wake the app only after queuing the line. Payloads stay on the bounded,
// session-owned channel, so a late wake cannot replay a prior session.
fn transcript_lines(
    reader: impl std::io::Read + Send + 'static,
    wake: Option<mpsc::Sender<crate::Event>>,
) -> Receiver<Result<Vec<u8>, String>> {
    line_channel_with_wake(reader, move || {
        if let Some(events) = &wake {
            let _ = events.send(crate::Event::LiveWake);
        }
    })
}

impl Bridge {
    fn connect(
        target: Language,
        wake: Option<mpsc::Sender<crate::Event>>,
        check: Option<private_providers::LiveCheck>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, &'static str> {
        let root = tempfile::Builder::new()
            .prefix("cuethread-")
            .tempdir()
            .map_err(|_| SETUP)?;
        let mut command = private_providers::live_command(target, root.path(), check, cancelled)
            .map_err(|_| SETUP)?;
        if cancelled() {
            return Err(SETUP);
        }
        let mut process = Process::spawn(&mut command).map_err(|_| SETUP)?;
        let lines = transcript_lines(process.child.stdout.take().ok_or(SETUP)?, wake);
        let mut pipe = process.child.stdin.take().ok_or(SETUP)?;
        // Never block capture on network or pipe backpressure.
        // Preserve the previous 32 × 80 ms headroom at a 20 ms cadence.
        let (tx, rx) = mpsc::sync_channel::<Vec<i16>>(128);
        thread::Builder::new()
            .spawn(move || {
                for samples in rx {
                    let bytes: Vec<u8> = samples.into_iter().flat_map(i16::to_le_bytes).collect();
                    if pipe.write_all(&bytes).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| SETUP)?;
        Ok(Self {
            process,
            _root: root,
            lines,
            audio: Some(tx),
        })
    }
}

pub(super) struct Session {
    source: InputSource,
    opening: Receiver<Result<Bridge, &'static str>>,
    bridge: Option<Bridge>,
    deadline: Instant,
    sent_ms: i64,
    audible_at: Option<Instant>,
    activity: Activity,
    rows: DirectRows,
    #[cfg(test)]
    startup: Option<Startup>,
    #[cfg(test)]
    trace: Option<(Instant, std::fs::File)>,
}

#[derive(Default)]
struct Activity {
    samples: usize,
    energy: i64,
}

impl Activity {
    fn audible(&mut self, mut pcm: &[i16]) -> bool {
        // Approximately -48 dBFS per 20 ms. Device callbacks can straddle
        // these windows. Carry only the sum of squares, never the audio.
        let mut speech = false;
        while !pcm.is_empty() {
            let n = (320 - self.samples).min(pcm.len());
            self.energy += pcm[..n].iter().map(|&x| i64::from(x).pow(2)).sum::<i64>();
            self.samples += n;
            pcm = &pcm[n..];
            if self.samples == 320 {
                speech |= self.energy >= 320 * 128 * 128;
                *self = Self::default();
            }
        }
        speech
    }
}

fn input_signal(
    now: Instant,
    last_pcm: Option<Instant>,
    audible_at: Option<Instant>,
) -> InputSignal {
    if last_pcm.is_some_and(|at| now.saturating_duration_since(at) >= super::PCM_TIMEOUT) {
        InputSignal::Stalled
    } else if audible_at
        .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(420))
    {
        InputSignal::Speech
    } else {
        InputSignal::Quiet
    }
}

impl Session {
    pub(super) fn new(
        source: InputSource,
        target: Language,
        now: Instant,
        wake: Option<mpsc::Sender<crate::Event>>,
        check: Option<private_providers::LiveCheck>,
        cancelled: impl Fn() -> bool + Send + 'static,
    ) -> Self {
        let (tx, opening) = mpsc::channel();
        let _ = thread::Builder::new().spawn(move || {
            let _ = tx.send(Bridge::connect(target, wake, check, &cancelled));
        });
        Self {
            source,
            opening,
            bridge: None,
            deadline: now + Duration::from_secs(45),
            sent_ms: 0,
            audible_at: None,
            activity: Activity::default(),
            rows: DirectRows::default(),
            #[cfg(test)]
            startup: None,
            #[cfg(test)]
            trace: None,
        }
    }

    fn send(&mut self, pipeline: &Pipeline, now: Instant) -> Result<(), &'static str> {
        let lane = &pipeline.inputs[self.source.index()];
        if lane.state != InputPhase::Active {
            return Ok(());
        }
        let end = lane.feed.as_ref().ok_or(LOST)?.end();
        if end <= self.sent_ms {
            return Ok(());
        }
        if end - self.sent_ms > 2000 {
            return Err(LOST);
        }
        let pcm = pipeline.capture.read_audio(
            pipeline.session,
            self.source,
            lane.epoch,
            self.sent_ms,
            end,
        );
        if pcm.len() != (end - self.sent_ms) as usize * 16 {
            return Err(LOST);
        }
        // Feedback only. Never gate, amplify or discard speech on this path.
        if self.activity.audible(&pcm) {
            self.audible_at = Some(now);
        }
        self.bridge
            .as_ref()
            .and_then(|b| b.audio.as_ref())
            .ok_or(LOST)?
            .try_send(pcm)
            .map_err(|_| LOST)?;
        self.sent_ms = end;
        Ok(())
    }

    fn poll(&mut self, pipeline: &mut Pipeline, now: Instant) -> Result<bool, &'static str> {
        if pipeline.phase == Phase::Starting && now >= self.deadline {
            return Err(CONNECT);
        }
        if self.bridge.is_none() {
            match self.opening.try_recv() {
                Ok(value) => self.bridge = Some(value?),
                Err(TryRecvError::Empty) => return Ok(false),
                Err(_) => return Err(SETUP),
            }
        }
        if pipeline.phase == Phase::Live {
            self.send(pipeline, now)?;
            let lane = &mut pipeline.inputs[self.source.index()];
            if lane.state == InputPhase::Active {
                let signal = input_signal(now, lane.last_pcm, self.audible_at);
                if signal != lane.signal {
                    lane.signal = signal;
                    pipeline.changed = true;
                }
            }
        }
        let bridge = self.bridge.as_mut().unwrap();
        for _ in 0..64 {
            let failure = if pipeline.phase == Phase::Starting {
                CONNECT
            } else {
                LOST
            };
            let line = match bridge.lines.try_recv() {
                Ok(line) => line.map_err(|_| failure)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if pipeline.phase != Phase::Finishing {
                        return Err(failure);
                    }
                    return match bridge.process.child.try_wait() {
                        Ok(Some(s)) if s.success() => Ok(true),
                        Ok(None) => Ok(false),
                        _ => Err(LOST),
                    };
                }
            };
            let message: Message = serde_json::from_slice(&line).map_err(|_| failure)?;
            let done = matches!(message, Message::Done { .. });
            match message {
                Message::Ready {
                    #[cfg(test)]
                    startup_ms,
                } if pipeline.phase == Phase::Starting => {
                    #[cfg(test)]
                    {
                        self.startup = startup_ms;
                    }
                    pipeline.phase = Phase::Live;
                    pipeline.started_at = Some(pipeline.capture.media_time(now));
                    pipeline.enable_input(self.source);
                    pipeline.update_input_status();
                }
                Message::Error { code } => {
                    return Err(if code == "auth" { LOGIN } else { failure });
                }
                Message::Delta { role, text } | Message::Done { role, text }
                    if self.sent_ms > 0 =>
                {
                    let ms = pipeline.elapsed(now) as i64;
                    #[cfg(test)]
                    if let Some((origin, trace)) = &mut self.trace {
                        // Media time freezes at stop. The first translation
                        // may still arrive later during the drain.
                        let mut event: serde_json::Value = serde_json::from_slice(&line).unwrap();
                        event["media_ms"] = ms.into();
                        writeln!(
                            trace,
                            "{} {event}",
                            now.duration_since(*origin).as_secs_f64()
                        )
                        .unwrap();
                    }
                    self.rows.push(
                        &mut pipeline.captions,
                        self.source,
                        ms,
                        matches!(role, Role::Assistant),
                        done,
                        &text,
                    );
                }
                _ => continue,
            }
            pipeline.changed = true;
        }
        Ok(false)
    }
}

impl Pipeline {
    pub(super) fn pump_direct(&mut self, now: Instant) {
        let mut session = self.direct.take().unwrap();
        let outcome = session.poll(self, now);
        self.direct = Some(session);
        match outcome {
            Ok(true) => self.finish(now, true),
            Err(message) => self.fail("", message.into(), now),
            Ok(false) if self.stop_deadline.is_some_and(|d| now >= d) => self.finish(now, false),
            _ => return,
        }
        self.changed = true;
    }

    pub(super) fn stop_direct(&mut self, now: Instant) {
        let mut session = self.direct.take().unwrap();
        let lane = &self.inputs[session.source.index()];
        if lane.state != InputPhase::Active {
            self.direct = Some(session);
            self.finish(now, true);
            return;
        }
        if let Some(feed) = &lane.feed {
            feed.advance(
                self.capture
                    .freeze_audio(self.session, session.source, lane.epoch),
            );
        }
        let sent = session.send(self, now);
        if let Some(bridge) = &mut session.bridge {
            bridge.audio.take();
        }
        self.direct = Some(session);
        if let Err(message) = sent {
            self.fail("", message.into(), now);
            return;
        }
        self.elapsed_ms = self.elapsed(now);
        self.started_at = None;
        self.phase = Phase::Finishing;
        self.status = "입력을 멈추고 마지막 문장을 정리하고 있어요…".into();
        // The bridge can drain a still-active translation for up to 30s.
        // Keep the shutdown allowance independent of the local model path.
        self.stop_deadline = Some(now + Duration::from_secs(33));
    }

    pub(super) fn close_direct(&mut self) {
        if let Some(mut session) = self.direct.take() {
            session.rows.finish(&mut self.captions);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{captions::AudioEvent, capture::Capture};
    use std::sync::Arc;

    #[test]
    fn live_transcripts_wake_the_app_with_the_line_already_available() {
        let (events, inbox) = mpsc::channel();
        let input = b"ready\ndelta\ndone\n";
        let lines = transcript_lines(input.as_slice(), Some(events));
        for expected in input.split_inclusive(|b| *b == b'\n') {
            assert!(matches!(
                inbox.recv_timeout(Duration::from_secs(2)),
                Ok(crate::Event::LiveWake)
            ));
            assert_eq!(lines.try_recv().unwrap().unwrap(), expected);
        }
    }

    #[test]
    fn live_input_feedback_does_not_wait_for_transcripts() {
        let mut activity = Activity::default();
        assert!(!activity.audible(&[0; 1280]));
        assert!(activity.audible(&[i16::MIN; 1280]));
        assert!(!activity.audible(&[0; 320]));
        // A 21 ms callback with speech in the last millisecond only.
        let mut block = [0; 336];
        block[320..].fill(1024);
        assert!(!activity.audible(&block));
        assert!(activity.audible(&[0; 304]));
        assert!(!activity.audible(&[0; 320]));
        let now = Instant::now();
        let signal = |ms| input_signal(now + Duration::from_millis(ms), Some(now), Some(now));
        assert!(signal(0) == InputSignal::Speech && signal(360) == InputSignal::Speech);
        assert!(signal(500) == InputSignal::Quiet);
        assert!(signal(3100) == InputSignal::Stalled);
    }

    struct Replay(Vec<i16>);
    impl Capture for Replay {
        fn start_audio(&self, _: u64, _: InputSource, _: u64) {
            panic!("Live replay must request streaming PCM");
        }
        fn start_streaming_audio(&self, _: u64, source: InputSource, _: u64) {
            assert_eq!(source, InputSource::System);
        }
        fn read_audio(&self, _: u64, source: InputSource, _: u64, from: i64, to: i64) -> Vec<i16> {
            assert_eq!(source, InputSource::System);
            self.0[from as usize * 16..to as usize * 16].to_vec()
        }
    }

    #[test]
    fn live_ready_requests_streaming_pcm_while_the_session_is_being_polled() {
        let mut p = Pipeline::new(
            Arc::default(),
            mpsc::channel().0,
            mpsc::channel().0,
            mpsc::sync_channel(1).0,
            Arc::new(Replay(Vec::new())),
        );
        p.chooser.live_selected = true;
        p.phase = Phase::Live;
        p.enable_input(InputSource::System);
        assert!(p.inputs[0].state == InputPhase::Starting);
    }

    #[test]
    #[ignore = "sends only the explicitly selected public PCM to Codex Live via ChatGPT login"]
    fn public_live_replay() {
        let path =
            std::env::var_os("CUETHREAD_PUBLIC_PCM").expect("set a public 16kHz s16le sample");
        let pcm: Vec<i16> = std::fs::read(path)
            .unwrap()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| i16::from_le_bytes([x[0], x[1]]))
            .collect();
        let duration = pcm.len() / 16;
        assert!((1000..=60000).contains(&duration));
        let (asr, asr_rx) = mpsc::channel();
        let (mt, mt_rx) = mpsc::channel();
        let mut p = Pipeline::new(
            Arc::default(),
            asr,
            mt,
            mpsc::sync_channel(1).0,
            Arc::new(Replay(pcm)),
        );
        p.chooser.live_selected = true;
        let korean = std::env::var("CUETHREAD_LIVE_TARGET").as_deref() == Ok("ko");
        p.target = if korean { Language::Ko } else { Language::En };
        let selection_ms = std::env::var("CUETHREAD_LIVE_SELECTION_MS").ok().map(|ms| {
            let delay = ms.parse::<u64>().unwrap();
            assert!(delay <= 15000);
            let selected = Instant::now();
            p.chooser.live_check = Some(private_providers::LiveCheck::begin().unwrap());
            thread::sleep(Duration::from_millis(delay));
            selected.elapsed().as_millis()
        });
        let start = Instant::now();
        p.start(start, true);
        while p.phase == Phase::Starting {
            p.pump(Instant::now());
            thread::sleep(Duration::from_millis(20));
        }
        assert!(p.phase == Phase::Live, "{}", p.status);
        assert!(asr_rx.try_recv().is_err() && mt_rx.try_recv().is_err());
        let epoch = p.inputs[0].epoch;
        let audio = |p: &mut Pipeline, event| {
            p.handle_audio(InputSource::System, epoch, event, Instant::now(), |_, _| {});
        };
        audio(&mut p, AudioEvent::Ready);
        let origin = Instant::now();
        if let Some(path) = std::env::var_os("CUETHREAD_PUBLIC_TRACE") {
            let mut trace = std::fs::File::create_new(path).unwrap();
            let ready = serde_json::json!({
                "event": "ready",
                "selection_ms": selection_ms,
                "startup_ms": p.direct.as_ref().unwrap().startup,
                "connect_ms": origin.duration_since(start).as_millis()
            });
            writeln!(trace, "0 {ready}").unwrap();
            p.direct.as_mut().unwrap().trace = Some((origin, trace));
        }
        eprintln!("connect_ms={}", start.elapsed().as_millis());
        let mut previous = [String::new(), String::new()];
        let mut times = [Vec::new(), Vec::new()];
        let mut sample = |p: &Pipeline| {
            let page = p.captions.history_page().0;
            let rows = serde_json::to_value(page).unwrap();
            for (i, field) in ["english", "korean"].iter().enumerate() {
                let text = rows
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| r[*field].as_str().unwrap())
                    .collect::<String>();
                if text != previous[i] {
                    let ms = origin.elapsed().as_millis();
                    eprintln!("change {ms} {i} {}", text.chars().count());
                    previous[i] = text;
                    times[i].push(ms);
                }
            }
        };
        // Pace the final partial block so the last phoneme reaches the bridge.
        for start in (0..duration).step_by(20) {
            let end = (start + 20).min(duration);
            thread::sleep(Duration::from_millis(end as u64).saturating_sub(origin.elapsed()));
            audio(
                &mut p,
                AudioEvent::Pcm {
                    end_ms: end as i64,
                    peak: 200,
                },
            );
            p.pump(Instant::now());
            sample(&p);
            assert!(p.phase == Phase::Live, "{}", p.status);
        }
        assert!(asr_rx.try_recv().is_err() && mt_rx.try_recv().is_err());
        p.begin_finish(Instant::now());
        while p.phase == Phase::Finishing {
            p.pump(Instant::now());
            sample(&p);
            thread::sleep(Duration::from_millis(40));
        }
        assert!(
            p.phase == Phase::Stopped && !p.chooser.live_selected && !p.stop_timed_out,
            "{}",
            p.status
        );
        for (role, updates) in ["original", "translation"].iter().zip(times) {
            let mut gaps = updates.windows(2).map(|v| v[1] - v[0]).collect::<Vec<_>>();
            gaps.sort_unstable();
            eprintln!(
                "{role}: first_ms={:?} changes={} p95_gap_ms={:?} max_gap_ms={:?} last_ms={:?}",
                updates.first(),
                updates.len(),
                gaps.get(gaps.len() * 95 / 100),
                gaps.last(),
                updates.last()
            );
        }
        let rows = p.captions.archive();
        for row in &rows {
            eprintln!("{:?} {:?}", row.english, row.korean);
        }
        assert!(rows.iter().any(|r| !r.english.is_empty()
            && r.korean.contains(|c: char| if korean {
                ('가'..='힣').contains(&c)
            } else {
                c.is_ascii_alphabetic()
            })));
    }
}
