//! Each hardware source owns one bounded clock. A press opens a new generation
//! of the microphone stream, so even a read spanning release/re-press is stale.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, TryLockError},
    thread,
    time::{Duration, Instant},
};

#[cfg(any(windows, test))]
pub(crate) mod loopback;

const BLOCK: usize = 320; // 20 ms of mono, 16 kHz signed PCM
const WINDOW: usize = 60 * 16_000;
type Identity = (u64, u64); // session and capture epoch
type Notify = Arc<dyn Fn(u64, Input, u64, Signal) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Input {
    System,
    Microphone,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    Ready,
    Progress(&'static str),
    Pcm {
        end_ms: i64,
        peak: u16,
    },
    Error {
        message: &'static str,
        action: &'static str,
    },
}

impl Input {
    fn error(self) -> Signal {
        match self {
            Self::System => Signal::Error {
                message: "소리 설정에서 기본 출력 장치를 확인하고 시스템 소리를 다시 연결하세요.",
                action: "permissions",
            },
            Self::Microphone => Signal::Error {
                message: if cfg!(windows) {
                    "Windows 설정에서 데스크톱 앱의 마이크 액세스와 기본 입력 장치를 확인하세요."
                } else {
                    "소리 설정에서 기본 입력 장치와 마이크 음소거 상태를 확인하세요."
                },
                action: "microphone_permissions",
            },
        }
    }
}

#[derive(Default)]
struct Lane {
    latest: Option<Identity>,
    active: Option<Arc<Capture>>,
    hardware: Arc<Mutex<()>>,
    closed: bool,
}

pub struct Audio {
    inputs: [Mutex<Lane>; 2],
    notify: Notify,
}

impl Audio {
    pub fn new(notify: impl Fn(u64, Input, u64, Signal) + Send + Sync + 'static) -> Self {
        Self {
            inputs: Default::default(),
            notify: Arc::new(notify),
        }
    }

    pub fn start(&self, session: u64, source: Input, epoch: u64, standby: bool) {
        let mut lane = self.inputs[source as usize].lock().unwrap();
        let Some(capture) = self.reserve(&mut lane, (session, epoch), source, standby) else {
            return;
        };
        let hardware = lane.hardware.clone();
        thread::spawn(move || capture.run(&hardware));
    }

    fn reserve(
        &self,
        lane: &mut Lane,
        id: Identity,
        source: Input,
        standby: bool,
    ) -> Option<Arc<Capture>> {
        if lane.closed
            || (standby && source != Input::Microphone)
            || lane.latest.is_some_and(|latest| latest >= id)
        {
            return None;
        }
        let capture = Arc::new(Capture {
            source,
            id,
            standby,
            notify: self.notify.clone(),
            buffer: Mutex::new(Buffer {
                open: !standby,
                ..Default::default()
            }),
        });
        if let Some(previous) = lane.active.replace(capture.clone()) {
            previous.freeze();
        }
        lane.latest = Some(id);
        Some(capture)
    }

    pub fn set_gate(&self, session: u64, epoch: u64, open: bool) -> Option<i64> {
        let lane = self.inputs[Input::Microphone as usize].lock().unwrap();
        let capture = lane
            .active
            .as_ref()
            .filter(|c| c.id == (session, epoch) && c.standby)?;
        let mut buffer = capture.buffer.lock().unwrap();
        if buffer.stopped {
            return None;
        }
        // The caller's synchronous return is the gate acknowledgement. No
        // device I/O is done under this lock or on the caller's thread.
        buffer.generation += 1;
        buffer.open = open;
        buffer.peak = 0;
        buffer.packet_end_samples = 0;
        Some(buffer.end_ms)
    }

    pub fn freeze(&self, session: u64, source: Input, epoch: u64) -> i64 {
        self.finish((session, epoch), source, false)
    }

    pub fn captured_samples(&self, session: u64, source: Input, epoch: u64) -> Option<i64> {
        let lane = self.inputs[source as usize].lock().unwrap();
        let capture = lane.active.as_ref().filter(|c| c.id == (session, epoch))?;
        let buffer = capture.buffer.lock().unwrap();
        let captured = (buffer.end_ms * 16).max(buffer.packet_end_samples);
        #[cfg(any(windows, test))]
        if !buffer.stopped && buffer.open {
            if let Some(bound) = &buffer.loopback {
                return Some(bound.consent_cursor(captured, loopback::awake_ticks()));
            }
            return Some(captured.saturating_add(buffer.mic_headroom));
        }
        Some(captured)
    }

    pub fn stop(&self, session: u64, source: Input, epoch: u64) {
        self.finish((session, epoch), source, true);
    }

    fn finish(&self, id: Identity, source: Input, remove: bool) -> i64 {
        let mut lane = self.inputs[source as usize].lock().unwrap();
        lane.latest = lane.latest.max(Some(id));
        let Some(capture) = lane.active.as_ref().filter(|c| c.id == id) else {
            return 0;
        };
        let end = capture.freeze();
        if remove {
            lane.active = None;
        }
        end
    }

    pub fn read(&self, session: u64, source: Input, epoch: u64, start: i64, end: i64) -> Vec<i16> {
        let lane = self.inputs[source as usize].lock().unwrap();
        let Some(capture) = lane.active.as_ref().filter(|c| c.id == (session, epoch)) else {
            return vec![];
        };
        let buffer = capture.buffer.lock().unwrap();
        buffer.read(start, end)
    }

    /// Stop hardware immediately on close, retaining the last samples until
    /// the session worker has drained each source and calls stop().
    pub fn shutdown(&self) {
        for input in &self.inputs {
            let mut lane = input.lock().unwrap();
            lane.closed = true;
            if let Some(active) = &lane.active {
                active.freeze();
            }
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Default)]
struct Buffer {
    samples: VecDeque<i16>,
    end_ms: i64,
    packet_end_samples: i64,
    #[cfg(any(windows, test))]
    loopback: Option<loopback::Bound>,
    #[cfg(any(windows, test))]
    mic_headroom: i64,
    peak: u16,
    generation: u64,
    open: bool,
    stopped: bool,
}

impl Buffer {
    fn read(&self, start: i64, end: i64) -> Vec<i16> {
        let first = self.end_ms - (self.samples.len() / 16) as i64;
        if start < first || start >= end || start >= self.end_ms {
            return vec![];
        }
        let end = end.min(self.end_ms).min(start + 20_000);
        self.samples
            .range((start - first) as usize * 16..(end - first) as usize * 16)
            .copied()
            .collect()
    }
}

pub(crate) struct Capture {
    pub source: Input,
    pub standby: bool,
    id: Identity,
    notify: Notify,
    buffer: Mutex<Buffer>,
}

impl Capture {
    #[cfg(any(windows, test))]
    pub(crate) fn start_loopback(&self, start: u64, capacity: u32) {
        assert_eq!(self.source, Input::System);
        self.buffer.lock().unwrap().loopback = Some(loopback::Bound::new(start, capacity));
    }

    #[cfg(any(windows, test))]
    pub(crate) fn start_microphone(&self, capacity: u32) {
        assert_eq!(self.source, Input::Microphone);
        // One packet may be in the worker while another buffer is queued.
        // A standby mic counts only open presses, never elapsed idle time.
        self.buffer.lock().unwrap().mic_headroom = 2 * i64::from(capacity);
    }

    fn send(&self, event: Signal) {
        (self.notify)(self.id.0, self.source, self.id.1, event);
    }

    fn freeze(&self) -> i64 {
        let mut buffer = self.buffer.lock().unwrap();
        buffer.stopped = true;
        buffer.end_ms
    }

    pub fn stopped(&self) -> bool {
        self.buffer.lock().unwrap().stopped
    }

    fn commit(&self, generation: u64, block: &[i16]) {
        debug_assert_eq!(block.len(), BLOCK);
        let mut buffer = self.buffer.lock().unwrap();
        if buffer.stopped || !buffer.open || buffer.generation != generation {
            return;
        }
        buffer.samples.extend(block);
        let drop_count = buffer.samples.len().saturating_sub(WINDOW);
        buffer.samples.drain(..drop_count);
        buffer.end_ms += 20;
        buffer.peak = buffer
            .peak
            .max(block.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0));
        if buffer.end_ms % 80 == 0 {
            self.send(Signal::Pcm {
                end_ms: buffer.end_ms,
                peak: std::mem::take(&mut buffer.peak),
            });
        }
    }

    fn fail(&self, error: Signal) {
        let mut buffer = self.buffer.lock().unwrap();
        if !buffer.stopped {
            buffer.stopped = true;
            self.send(error);
        }
    }

    fn run(&self, hardware: &Mutex<()>) {
        let deadline = Instant::now() + Duration::from_secs(2);
        let _exclusive = loop {
            if self.stopped() {
                return;
            }
            match hardware.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    self.fail(Signal::Error {
                        message: "이전 오디오 연결이 응답하지 않습니다. 장치를 다시 연결하거나 앱을 다시 여세요.",
                        action: "",
                    });
                    return;
                }
            }
        };
        {
            let buffer = self.buffer.lock().unwrap();
            if buffer.stopped {
                return;
            }
            self.send(Signal::Progress(match self.source {
                Input::System => "시스템 소리에 연결하는 중…",
                Input::Microphone => "마이크에 연결하는 중…",
            }));
        }
        if crate::native::record(self).is_err() {
            self.fail(self.source.error());
        }
    }

    pub fn listen(&self, stream: &mut impl Stream) -> Result<(), ()> {
        {
            let buffer = self.buffer.lock().unwrap();
            if buffer.stopped {
                return Ok(());
            }
            self.send(Signal::Ready);
            self.send(Signal::Progress(match self.source {
                Input::System => "시스템 소리를 기다리는 중…",
                Input::Microphone => "마이크 입력을 기다리는 중…",
            }));
        }
        let mut packets = Packets::default();
        let mut check_at = Instant::now() + Duration::from_secs(1);
        while !self.stopped() {
            if Instant::now() >= check_at {
                stream.check_device()?;
                check_at = Instant::now() + Duration::from_secs(1);
            }
            if !packets.read(self, stream)? {
                thread::sleep(Duration::from_millis(4));
            }
        }
        Ok(())
    }
}

/// One worker owns both the device and all in-flight reads. No raw device
/// buffers escape to the UI thread.
pub(crate) trait Stream {
    fn check_device(&mut self) -> Result<(), ()>;
    fn flush(&mut self) -> Result<(), ()>;
    fn packet(&mut self) -> Result<Option<Vec<i16>>, ()>;
}

#[derive(Default)]
struct Packets {
    generation: u64,
    discard_next: bool,
    tail: Vec<i16>,
}

impl Packets {
    fn read(&mut self, capture: &Capture, stream: &mut impl Stream) -> Result<bool, ()> {
        let (generation, open) = {
            let buffer = capture.buffer.lock().unwrap();
            if buffer.stopped {
                return Ok(false);
            }
            (buffer.generation, buffer.open)
        };
        if !open {
            self.tail.clear();
            return Ok(stream.packet()?.is_some());
        }
        if generation != self.generation {
            self.tail.clear();
            stream.flush()?;
            self.generation = generation;
            // The next device packet may span the press even after a flush.
            self.discard_next = true;
            return Ok(true);
        }
        let Some(packet) = stream.packet()? else {
            return Ok(false);
        };
        if std::mem::take(&mut self.discard_next) {
            return Ok(true);
        }
        // Include any partial block still held by this worker in a consent
        // snapshot. Only whole blocks are visible to the recognition feed.
        {
            let mut buffer = capture.buffer.lock().unwrap();
            if buffer.stopped || !buffer.open || buffer.generation != generation {
                return Ok(true);
            }
            buffer.packet_end_samples =
                buffer.end_ms * 16 + (self.tail.len() + packet.len()) as i64;
        }
        self.tail.extend(packet);
        let mut blocks = self.tail.chunks_exact(BLOCK);
        for block in &mut blocks {
            capture.commit(generation, block);
        }
        let consumed = self.tail.len() - blocks.remainder().len();
        self.tail.drain(..consumed);
        Ok(true)
    }
}

pub(crate) fn mono(frame: &[f32]) -> i16 {
    let mean = frame.iter().sum::<f32>() / frame.len() as f32;
    if !mean.is_finite() {
        return 0;
    }
    (mean.clamp(-1., 1.) * if mean < 0. { 32768. } else { 32767. }) as i16
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn matches_pulse_source(
    source: Input,
    default: &str,
    name: &str,
    monitor: bool,
    sink: Option<&str>,
) -> bool {
    match source {
        Input::System => {
            monitor && sink == Some(default) && name.strip_suffix(".monitor") == Some(default)
        }
        Input::Microphone => {
            !monitor && sink.is_none() && !name.ends_with(".monitor") && name == default
        }
    }
}

#[cfg(test)]
mod tests;
