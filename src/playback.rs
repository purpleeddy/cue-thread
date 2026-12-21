//! The render clock, rather than wall time, determines which caption is current.
use crate::{captions::ArchivedCaption, recording::Reader};
use std::{
    ffi::c_void,
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn ct_player_create(rate: f32) -> *mut c_void;
    fn ct_player_destroy(player: *mut c_void);
    fn ct_player_position(player: *mut c_void) -> i64;
    fn ct_player_append(player: *mut c_void, pcm: *const i16, len: usize) -> bool;
}

struct Output(*mut c_void);
impl Drop for Output {
    fn drop(&mut self) {
        // The worker uniquely owns this retained Swift player.
        unsafe { ct_player_destroy(self.0) }
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Play {
    position_ms: u64,
    caption_id: String,
    mask: u8,
    speed: f32,
    captions_only: bool,
}

#[derive(Debug, PartialEq)]
struct Span {
    start: u64,
    end: u64,
}

impl Play {
    fn spans(&mut self, rows: &[ArchivedCaption], duration: u64) -> Vec<Span> {
        let single = !self.caption_id.is_empty();
        if !single && !self.captions_only {
            return if self.position_ms < duration {
                vec![Span {
                    start: self.position_ms,
                    end: duration,
                }]
            } else {
                vec![]
            };
        }
        let mut ranges: Vec<Span> = vec![];
        for (i, row) in rows.iter().enumerate() {
            if single && row.id != self.caption_id {
                continue;
            }
            let track = 1 << row.source.index();
            if self.mask & track == 0 {
                continue;
            }
            let mut start = (row.at_ms.saturating_sub(120)).max(0);
            let mut end = row.end_ms.saturating_add(200);
            if single {
                self.mask = track;
                if let Some(prev) = rows[..i].iter().rev().find(|r| r.source == row.source) {
                    start = start.max(prev.end_ms.min(row.at_ms));
                }
                if let Some(next) = rows[i + 1..].iter().find(|r| r.source == row.source) {
                    end = end.min(next.at_ms.max(row.end_ms));
                }
            }
            let start = (start.max(0) as u64).max(if single { 0 } else { self.position_ms });
            let end = (end.max(0) as u64).min(duration);
            if start >= end {
                continue;
            }
            if let Some(prior) = ranges.last_mut()
                && prior.end >= start
            {
                prior.end = prior.end.max(end);
            } else {
                ranges.push(Span { start, end });
            }
            if single {
                break;
            }
        }
        ranges
    }
}

pub struct Player {
    position: Arc<AtomicU64>,
    worker: Option<thread::JoinHandle<io::Result<()>>>,
}

const STOP: u64 = u64::MAX;
impl Player {
    pub fn start(
        dir: PathBuf,
        mut options: Play,
        rows: &[ArchivedCaption],
        mask: u8,
        duration: u64,
    ) -> Option<Self> {
        options.mask &= mask;
        if options.mask == 0 || !(0.75..=2.).contains(&options.speed) {
            return None;
        }
        let spans = options.spans(rows, duration);
        let position = Arc::new(AtomicU64::new(spans.first()?.start));
        let clock = position.clone();
        let worker = thread::spawn(move || {
            let mut reader = Reader::open(&dir)?;
            let ptr = unsafe { ct_player_create(options.speed) };
            if ptr.is_null() {
                return Err(io::Error::other("Audio output unavailable"));
            }
            let output = Output(ptr);
            let mut queued = 0;
            let mut cursor = spans[0].start;
            let mut schedule = 0;
            let mut current = 0;
            let mut base = 0;
            let mut last = 0;
            let mut progress = Instant::now();
            loop {
                if clock.load(Ordering::Acquire) == STOP {
                    return Ok(());
                }
                let rendered = unsafe { ct_player_position(output.0) };
                if rendered < 0 || progress.elapsed() > Duration::from_secs(5) {
                    return Err(io::Error::other("Audio output stopped"));
                }
                let rendered = rendered as u64;
                if rendered != last {
                    progress = Instant::now();
                    last = rendered
                }
                while current + 1 < spans.len()
                    && rendered >= base + spans[current].end - spans[current].start
                {
                    base += spans[current].end - spans[current].start;
                    current += 1;
                }
                let position = spans[current].start + rendered.saturating_sub(base);
                // try_update is unavailable on our minimum Rust version (1.89).
                #[allow(deprecated)]
                if clock
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |p| {
                        (p != STOP).then_some(position)
                    })
                    .is_err()
                {
                    return Ok(());
                }
                if schedule == spans.len() && rendered >= queued {
                    thread::sleep(Duration::from_millis(65));
                    return Ok(());
                }
                if schedule < spans.len() && queued < rendered + 2000 {
                    let end = (cursor + 1000).min(spans[schedule].end);
                    let block = reader.read(cursor, end, options.mask)?;
                    if block.len() as u64 != (end - cursor) * 16
                        || !unsafe { ct_player_append(output.0, block.as_ptr(), block.len()) }
                    {
                        return Err(io::Error::other("Incomplete playback buffer"));
                    }
                    queued += end - cursor;
                    cursor = end;
                    if cursor == spans[schedule].end {
                        schedule += 1;
                        if let Some(next) = spans.get(schedule) {
                            cursor = next.start
                        }
                    }
                } else {
                    thread::sleep(Duration::from_millis(15));
                }
            }
        });
        Some(Self {
            position,
            worker: Some(worker),
        })
    }

    pub fn poll(&mut self) -> (u64, Option<bool>) {
        let done = self.worker.as_ref().is_some_and(|w| w.is_finished());
        let success = if done {
            self.worker.take().map(|w| matches!(w.join(), Ok(Ok(()))))
        } else {
            None
        };
        (self.position.load(Ordering::Acquire), success)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.position.store(STOP, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InputSource, Request, captions::CaptionStatus, session_store::Draft};
    fn row(id: &str, start: i64, end: i64) -> ArchivedCaption {
        ArchivedCaption {
            id: id.to_owned(),
            at_ms: start,
            end_ms: end,
            source: InputSource::System,
            speaker: None,
            english: String::new(),
            korean: String::new(),
            status: CaptionStatus::Final,
            reason: String::new(),
        }
    }
    #[test]
    fn caption_boundaries_and_skipping_respect_adjacent_speech() {
        let rows = [
            row("1", 100, 940),
            row("2", 1000, 1800),
            row("3", 1900, 2400),
            row("4", 5000, 6000),
        ];
        let Request::PlayAudio(mut play)=serde_json::from_str(r#"{"type":"play_audio","position_ms":0,"mask":3,"speed":1,"caption_id":"2","captions_only":false}"#).unwrap() else {panic!()};
        assert_eq!(
            play.spans(&rows, 7000),
            [Span {
                start: 940,
                end: 1900
            }]
        );
        assert_eq!(play.mask, 1);
        play.captions_only = true;
        play.caption_id.clear();
        assert_eq!(
            play.spans(&rows, 6000),
            [
                Span {
                    start: 0,
                    end: 2600
                },
                Span {
                    start: 4880,
                    end: 6000
                }
            ]
        );
        play.mask = 2;
        assert!(play.spans(&rows, 6000).is_empty());
    }

    #[test]
    #[ignore = "requires a Mac audio output"]
    fn native_output_finishes_silent_recording() {
        let path = std::env::temp_dir().join(format!("cue-silent-{}", Draft::start().id));
        let mut writer = crate::recording::Writer::new(&path, 1).unwrap();
        writer.push(0, 0, &[0; 32000]).unwrap();
        writer.finish().unwrap();
        for speed in [1., 2., 0.75] {
            let opts = Play {
                position_ms: 0,
                mask: 1,
                speed,
                caption_id: String::new(),
                captions_only: false,
            };
            let mut player = Player::start(path.clone(), opts, &[], 1, 2000).unwrap();
            let start = Instant::now();
            loop {
                let (ms, done) = player.poll();
                if let Some(ok) = done {
                    assert!(ok);
                    assert_eq!(ms, 2000);
                    eprintln!("speed={speed} duration={:?}", start.elapsed());
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(8));
                thread::sleep(Duration::from_millis(20));
            }
        }
        std::fs::remove_dir_all(path).unwrap();
    }
}
