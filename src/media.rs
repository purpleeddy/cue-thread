//! Recording is opt-in per session and never feeds compressed audio back into ASR.
use crate::{
    App, Event, InputSource, Pipeline, Request,
    captions::ArchivedCaption,
    playback::Player,
    recording,
    session_store::{self, Change, Draft},
    storage,
};
use serde_json::json;
use std::{
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

enum Job {
    Samples(usize, u64, Vec<i16>),
    Checkpoint(Vec<ArchivedCaption>),
}
struct Recorder {
    jobs: mpsc::SyncSender<Job>,
    thread: thread::JoinHandle<io::Result<bool>>,
    cursors: [(u64, i64); 2],
    checkpoint: Instant,
}

fn checkpoint(dir: &Path, rows: &[ArchivedCaption]) -> io::Result<()> {
    let temp = dir.join("captions.tmp");
    let mut out = io::BufWriter::new(
        storage::private_file_options()
            .create_new(true)
            .write(true)
            .open(&temp)?,
    );
    for row in rows {
        serde_json::to_writer(&mut out, row)?;
        writeln!(out)?;
    }
    out.flush()?;
    fs::rename(temp, dir.join("captions.jsonl"))
}

impl Recorder {
    fn start(path: PathBuf, mask: u8) -> Self {
        let (jobs, rx) = mpsc::sync_channel(256);
        let thread = thread::spawn(move || {
            // A meeting can end without a single push-to-talk press. Only
            // create the recording and recovery files once audio arrives.
            let mut samples = rx
                .into_iter()
                .skip_while(|job| matches!(job, Job::Checkpoint(_)))
                .peekable();
            if samples.peek().is_none() {
                return Ok(false);
            }
            let mut encoder = recording::Writer::new(&path.join("audio"), mask)?;
            let mut result = Ok(());
            for job in samples {
                result = match job {
                    Job::Samples(i, start, block) => encoder.push(i, start, &block),
                    Job::Checkpoint(rows) => checkpoint(&path, &rows),
                };
                if result.is_err() {
                    break;
                }
            }
            encoder.finish().and(result).map(|()| true)
        });
        Self {
            jobs,
            thread,
            cursors: [(0, 0); 2],
            checkpoint: Instant::now(),
        }
    }

    fn collect(&mut self, pipeline: &Pipeline, mask: u8) -> Result<(), ()> {
        if self.thread.is_finished() {
            return Err(());
        }
        for source in InputSource::ALL {
            let index = source.index();
            if mask & (1 << index) == 0 {
                continue;
            }
            for lane in pipeline.drains[index]
                .iter()
                .chain(std::iter::once(&pipeline.inputs[index]))
            {
                let Some(feed) = &lane.feed else { continue };
                let cursor = &mut self.cursors[index];
                if cursor.0 > lane.epoch {
                    continue;
                }
                if cursor.0 != lane.epoch {
                    *cursor = (lane.epoch, 0)
                }
                let end = feed.end();
                while cursor.1 < end {
                    let start = cursor.1;
                    let until = end.min(start + 1000);
                    let block = feed.read(start, until, || {
                        pipeline.capture.read_audio(
                            pipeline.session,
                            source,
                            lane.epoch,
                            start,
                            until,
                        )
                    });
                    if block.len() as i64 != (until - start) * 16 {
                        return Err(());
                    }
                    self.jobs
                        .try_send(Job::Samples(
                            index,
                            (lane.offset_ms + start).max(0) as u64,
                            block,
                        ))
                        .map_err(|_| ())?;
                    cursor.1 = until;
                }
            }
        }
        if self.checkpoint.elapsed() >= Duration::from_secs(10) {
            self.jobs
                .try_send(Job::Checkpoint(pipeline.captions.archive()))
                .map_err(|_| ())?;
            self.checkpoint = Instant::now();
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Audio {
    enabled: bool,
    pub included: bool,
    pub bytes: u64,
    mask: u8,
    duration: u64,
    path: Option<PathBuf>,
    error: String,
    recorder: Option<Recorder>,
    draft_lock: Option<fs::File>,
    player: Option<Player>,
    position: u64,
    follow: bool,
    last_tick: Option<Instant>,
}

impl Audio {
    pub fn prepare(&mut self, enabled: bool) {
        *self = Self {
            enabled,
            ..Self::default()
        };
    }

    pub fn view(&self, recovery: bool, recording_default: bool) -> serde_json::Value {
        json!({"supported":true,"recording_default":recording_default,"enabled":self.enabled,"mask":self.mask,"included":self.included,
            "bytes":self.bytes,"error":self.error,"duration_ms":self.duration,"playing":self.player.is_some(),
            "position_ms":self.position,"recovery":recovery})
    }

    fn load(&mut self, path: PathBuf) {
        match recording::info(&path) {
            Ok((mask, duration)) if duration > 0 => {
                self.follow = true;
                self.duration = duration;
                self.mask = mask;
                self.bytes = path
                    .join("recording.opus")
                    .metadata()
                    .map(|m| m.len())
                    .unwrap_or(0);
                self.included = self.bytes > 0;
                self.path = Some(path);
            }
            _ => self.error = "녹음 파일을 읽을 수 없습니다. 자막은 계속 볼 수 있어요.".into(),
        }
    }

    pub fn start(&mut self, draft: &Draft, pipeline: &Pipeline) {
        if !self.enabled {
            return;
        }
        self.start_in(session_store::draft_dir(&draft.id), pipeline);
    }

    pub(super) fn start_in(&mut self, directory: io::Result<PathBuf>, pipeline: &Pipeline) {
        self.mask = pipeline
            .inputs
            .iter()
            .enumerate()
            .fold(0, |mask, (i, lane)| mask | ((lane.enabled as u8) << i));
        let acquire = || -> io::Result<_> {
            let path = directory?;
            let lock = storage::private_file_options()
                .write(true)
                .create_new(true)
                .open(path.join(".active"))?;
            lock.try_lock()?;
            if pipeline.target == crate::recognition::Language::En {
                storage::private_file_options()
                    .write(true)
                    .create_new(true)
                    .open(path.join("target-en"))?;
            }
            Ok((path, lock))
        };
        match acquire() {
            Ok((path, lock)) => {
                self.draft_lock = Some(lock);
                self.path = Some(path.join("audio"));
                self.recorder = Some(Recorder::start(path, self.mask));
            }
            Err(_) => {
                self.enabled = false;
                self.error = "녹음을 시작할 수 없어 번역만 진행합니다.".into();
            }
        }
    }

    pub fn finish(&mut self, pipeline: &Pipeline) {
        let Some(mut recorder) = self.recorder.take() else {
            return;
        };
        self.enabled = false;
        let failed = recorder.collect(pipeline, self.mask).is_err();
        let _ = recorder
            .jobs
            .try_send(Job::Checkpoint(pipeline.captions.archive()));
        drop(recorder.jobs);
        let saved = recorder.thread.join();
        if !failed && matches!(saved, Ok(Ok(false))) {
            self.draft_lock.take();
            if let Some(path) = self.path.take()
                && let Some(root) = path.parent()
            {
                let _ = fs::remove_file(root.join(".active"));
                let _ = fs::remove_file(root.join("target-en"));
                let _ = fs::remove_dir(root);
            }
            self.mask = 0;
            return;
        }
        let saved = matches!(saved, Ok(Ok(true)));
        if let Some(path) = self.path.take() {
            if failed || !saved {
                let _ = recording::repair(&path);
            }
            self.load(path);
        }
        if failed || !saved {
            self.error = "녹음이 중단됐습니다. 저장된 구간만 들을 수 있어요.".into();
        }
    }

    pub fn has_draft(&self) -> bool {
        self.mask != 0
    }

    pub fn playing(&self) -> bool {
        self.player.is_some()
    }
}

fn recovered(draft: &Draft) -> io::Result<session_store::Save> {
    let dir = session_store::draft_dir(&draft.id)?;
    let audio = dir.join("audio");
    recording::repair(&audio)?;
    let (_, elapsed_ms) = recording::info(&audio)?;
    let file = dir.join("captions.jsonl");
    let captions = if file.symlink_metadata().is_ok_and(|f| f.is_file()) {
        io::BufReader::new(fs::File::open(file)?)
            .lines()
            .map_while(Result::ok)
            .filter_map(|s| serde_json::from_str(&s).ok())
            .collect()
    } else {
        vec![]
    };
    Ok(session_store::Save {
        target: if dir.join("target-en").is_file() {
            crate::recognition::Language::En
        } else {
            Default::default()
        },
        id: draft.id.clone(),
        title: String::new(),
        created_at_ms: draft.created_at_ms,
        elapsed_ms,
        captions,
        include_audio: true,
    })
}

impl App {
    pub(super) fn finish_recording_before_close(&mut self, now: Instant) {
        if self.library.audio.recorder.is_none() {
            return;
        }
        // A held input can have a tail shorter than one PCM notification.
        if matches!(
            self.pipeline.phase,
            crate::Phase::Starting | crate::Phase::Live
        ) {
            self.pipeline.begin_finish(now);
        }
        self.library.audio.finish(&self.pipeline);
    }

    pub fn media_tick(&mut self, now: Instant) {
        let audio = &mut self.library.audio;
        if let Some(recorder) = audio.recorder.as_mut()
            && (!self.pipeline.phase.session_active()
                || recorder.collect(&self.pipeline, audio.mask).is_err())
        {
            audio.finish(&self.pipeline);
            self.dirty = true;
        }
        if let Some(player) = &mut audio.player
            && audio
                .last_tick
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(90))
        {
            let (ms, done) = player.poll();
            audio.last_tick = Some(now);
            audio.position = ms;
            if audio.follow {
                if let Some(record) = &mut self.library.selected {
                    record.seek(ms)
                } else {
                    self.pipeline.captions.seek(ms)
                }
            }
            if let Some(ok) = done {
                audio.player = None;
                if !ok {
                    audio.error =
                        "녹음을 재생할 수 없습니다. 파일과 소리 출력을 확인하세요.".into();
                }
            }
            self.dirty = true;
        }
    }

    pub fn media_event(&mut self, event: &Event) -> bool {
        let pending = self.can_save();
        let audio = &mut self.library.audio;
        let active = self.pipeline.phase.session_active();
        let busy = self.library.busy;
        match event {
            Event::Ui(Request::SetRecordingDefault { enabled }) => {
                crate::platform::save_recording_default(*enabled);
                self.library.recording_default = *enabled;
                if !active && !pending && !self.library.show && self.library.selected.is_none() {
                    audio.enabled = *enabled;
                }
            }
            Event::Ui(Request::SetRecording { enabled })
                if !busy && !self.library.show && self.library.selected.is_none() =>
            {
                if active && !enabled {
                    audio.finish(&self.pipeline)
                } else if !active && audio.bytes == 0 {
                    audio.enabled = *enabled;
                    audio.error.clear();
                }
            }
            Event::Ui(Request::SetAudioIncluded { enabled })
                if !active && !busy && self.library.selected.is_none() =>
            {
                audio.included = *enabled && audio.bytes > 0;
            }
            Event::Ui(Request::PauseAudio) => {
                audio.player = None;
            }
            Event::Ui(Request::FollowAudio { enabled }) => audio.follow = *enabled,
            Event::Ui(Request::PlayAudio(play)) if !active && !busy && !self.library.show => {
                audio.player = None;
                if let Some(path) = audio.path.clone() {
                    let draft;
                    let rows = if let Some(record) = &self.library.selected {
                        record.captions()
                    } else {
                        draft = self.pipeline.captions.archive();
                        &draft
                    };
                    audio.error.clear();
                    audio.last_tick = None;
                    audio.player =
                        Player::start(path, play.clone(), rows, audio.mask, audio.duration);
                    if audio.player.is_none() {
                        audio.error = "선택한 구간에 재생할 녹음이 없습니다.".into();
                    }
                }
            }
            Event::Ui(Request::TrashAudio) if !active && !busy => {
                audio.player = None;
                if let Some(record) = &self.library.selected {
                    self.library_request(session_store::Command::TrashAudio(
                        record.meta.id.clone(),
                    ));
                }
            }
            Event::Ui(Request::RecoverAudio { discard })
                if self.library.show && !busy && !active && !pending =>
            {
                if let Some(draft) = self.library.recovery.last() {
                    if *discard {
                        if session_store::discard_draft(&draft.id).is_ok() {
                            self.library.recovery.pop();
                        } else {
                            self.library.message = "임시 녹음을 삭제할 수 없습니다.".into();
                        }
                    } else if let Ok(save) = recovered(draft) {
                        self.library_request(session_store::Command::Save(save));
                    } else {
                        self.library.message = "중단된 녹음을 복구하지 못했습니다.".into();
                    }
                }
            }
            Event::Ui(
                Request::SaveSession { .. }
                | Request::TrashSession { .. }
                | Request::OpenLibrary
                | Request::OpenSession { .. },
            ) => {
                audio.player = None;
                if matches!(event, Event::Ui(Request::OpenLibrary)) && !pending && !active && !busy
                {
                    *audio = Audio::default();
                }
                return false;
            }
            Event::Library(Change::Opened(Ok(record))) => {
                *audio = Audio::default();
                if record.meta.audio_bytes > 0 {
                    if let Some(path) = session_store::audio_dir(&record.meta.id) {
                        audio.load(path)
                    } else {
                        audio.error = "녹음 파일을 찾을 수 없습니다.".into();
                    }
                }
                return false;
            }
            Event::Library(Change::Trashed(Ok(id)))
                if self
                    .library
                    .selected
                    .as_ref()
                    .is_some_and(|r| r.meta.id == *id) =>
            {
                *audio = Audio::default();
                return false;
            }
            Event::Library(Change::AudioTrashed(Ok(_))) => {
                *audio = Audio::default();
                return false;
            }
            Event::Library(Change::Saved(Ok(meta))) => {
                self.library.recovery.retain(|r| r.id != meta.id);
                return false;
            }
            _ => return false,
        }
        self.dirty = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AsrEvent, AudioEvent,
        capture::Capture,
        live::AudioFeed,
        models::Models,
        pipeline::{
            InputPhase,
            ptt::{Mode, Origin},
        },
    };
    use std::sync::{
        Arc,
        atomic::{AtomicI64, AtomicU64, Ordering::Relaxed},
    };

    struct Synthetic;
    impl Capture for Synthetic {
        fn start_audio(&self, _: u64, _: InputSource, _: u64) {}
        fn read_audio(
            &self,
            _: u64,
            source: InputSource,
            _: u64,
            start: i64,
            end: i64,
        ) -> Vec<i16> {
            assert_eq!(
                source,
                InputSource::System,
                "a later enabled input must not be recorded"
            );
            (start * 16..end * 16)
                .map(|n| ((n as f32 * 0.17).sin() * 11000.) as i16)
                .collect()
        }
    }

    #[derive(Default)]
    struct PressCapture {
        device: AtomicU64,
        end: AtomicI64,
        hz: AtomicI64,
    }

    impl Capture for PressCapture {
        fn start_standby(&self, session: u64, epoch: u64) -> bool {
            self.start_audio(session, InputSource::Microphone, epoch);
            true
        }

        fn start_audio(&self, _: u64, source: InputSource, epoch: u64) {
            assert_eq!(source, InputSource::Microphone);
            self.device.store(epoch, Relaxed);
            self.end.store(0, Relaxed);
        }

        fn set_gate(&self, _: u64, epoch: u64, _: bool) -> Option<i64> {
            assert_eq!(epoch, self.device.load(Relaxed));
            Some(self.end.load(Relaxed))
        }

        fn freeze_audio(&self, _: u64, _: InputSource, epoch: u64) -> i64 {
            assert_eq!(epoch, self.device.load(Relaxed));
            self.end.load(Relaxed)
        }

        fn read_audio(
            &self,
            _: u64,
            source: InputSource,
            epoch: u64,
            start: i64,
            end: i64,
        ) -> Vec<i16> {
            assert_eq!(source, InputSource::Microphone);
            assert_eq!(epoch, self.device.load(Relaxed));
            assert!(0 <= start && start < end && end <= self.end.load(Relaxed));
            let step = std::f64::consts::TAU * self.hz.load(Relaxed) as f64 / 16_000.;
            (start * 16..end * 16)
                .map(|n| ((n as f64 * step).sin() * 11000.) as i16)
                .collect()
        }
    }

    #[test]
    fn closing_an_unused_hold_input_creates_no_recording_or_recovery_error() {
        let mut app = App::new(
            Arc::default(),
            mpsc::channel().0,
            mpsc::channel().0,
            mpsc::sync_channel(1).0,
            Arc::new(PressCapture::default()),
            Models::new(),
        );
        let now = Instant::now();
        app.pipeline.toggle_input(InputSource::System, now);
        app.pipeline.set_microphone_mode(Mode::Hold, now);
        app.pipeline.start(now, false);
        let root = std::env::temp_dir().join(format!("cue-empty-{}", Draft::start().id));
        storage::private_dir().create(&root).unwrap();
        app.library.audio.prepare(true);
        app.library.audio.start_in(Ok(root.clone()), &app.pipeline);
        app.finish_recording_before_close(now);
        assert!(!root.exists());
        let audio = &app.library.audio;
        assert!(audio.error.is_empty());
        assert!(!audio.has_draft());
        assert_eq!(audio.bytes, 0);
    }

    #[test]
    fn ptt_recording_preserves_both_draining_tails_and_the_silent_gap() {
        const MIC: InputSource = InputSource::Microphone;
        for fast in [false, true] {
            let capture = Arc::new(PressCapture::default());
            let (commands, _pending) = mpsc::channel();
            let mut pipeline = Pipeline::new(
                Arc::default(),
                commands,
                mpsc::channel().0,
                mpsc::sync_channel(1).0,
                capture.clone(),
            );
            let now = Instant::now();
            let at = |ms| now + Duration::from_millis(ms);
            pipeline.toggle_input(InputSource::System, now);
            pipeline.set_microphone_mode(Mode::Hold, now);
            pipeline.configure_ptt("F8".into(), fast);
            pipeline.start(now, false);
            pipeline.handle(
                Event::Asr {
                    session: 1,
                    event: AsrEvent::Warm { whisper: false },
                },
                now,
                |_, _| unreachable!(),
            );
            let root = std::env::temp_dir().join(format!("cue-ptt-{}", Draft::start().id));
            storage::private_dir().create(&root).unwrap();
            let mut audio = Audio::default();
            audio.prepare(true);
            audio.start_in(Ok(root.clone()), &pipeline);
            assert_eq!(audio.mask, 2);
            let recorder = audio.recorder.as_mut().unwrap();
            let ready = |p: &mut Pipeline, t| {
                assert!(p.handle_audio(
                    MIC,
                    capture.device.load(Relaxed),
                    AudioEvent::Ready,
                    t,
                    |_, _| unreachable!()
                ));
            };
            if fast {
                ready(&mut pipeline, now);
            }
            for (start, hz) in [(180, 400), (700, 800)] {
                capture.hz.store(hz, Relaxed);
                pipeline.hold_mic(1, true, Origin::Native, at(start));
                if !fast {
                    ready(&mut pipeline, at(start));
                }
                let base = capture.end.load(Relaxed);
                let end_ms = base + 240;
                capture.end.store(end_ms, Relaxed);
                pipeline.handle_audio(
                    MIC,
                    capture.device.load(Relaxed),
                    AudioEvent::Pcm { end_ms, peak: 0 },
                    at(start + 240),
                    |_, _| unreachable!(),
                );
                if start == 180 {
                    recorder.collect(&pipeline, audio.mask).unwrap();
                }
                // Release exposes another 79 ms before the next PCM notice.
                capture.end.store(base + 319, Relaxed);
                // In fast mode also exercise shutdown while the last key is down.
                if !fast || start == 180 {
                    pipeline.hold_mic(1, false, Origin::Native, at(start + 319));
                }
            }
            pipeline.begin_finish(at(1019));
            assert_eq!(pipeline.drains[InputSource::Microphone.index()].len(), 2);
            // Check both ticks before encoding, since the writer ignores overlapping samples.
            let (probe, pending) = mpsc::sync_channel(8);
            let writer = std::mem::replace(&mut recorder.jobs, probe);
            recorder.collect(&pipeline, audio.mask).unwrap();
            recorder.collect(&pipeline, audio.mask).unwrap();
            recorder.jobs = writer;
            let mut spans = Vec::new();
            for job in pending {
                if let Job::Samples(i, start, ref block) = job {
                    spans.push((i, start, block.len()));
                }
                recorder.jobs.send(job).unwrap();
            }
            assert_eq!(spans, [(1, 420, 79 * 16), (1, 700, 319 * 16)]);
            audio.finish(&pipeline);
            assert!(audio.error.is_empty(), "{}", audio.error);
            assert_eq!(audio.duration, 1019);
            let samples = recording::Reader::open(audio.path.as_ref().unwrap())
                .unwrap()
                .read(0, 1200, 2)
                .unwrap();
            drop(audio);
            fs::remove_dir_all(root).unwrap();
            assert_eq!(samples.len(), 1019 * 16);
            let segment = |a: usize, b: usize| &samples[a * 16..b * 16];
            for pause in [segment(0, 140), segment(570, 660)] {
                assert!(pause.iter().all(|x| x.unsigned_abs() < 100));
            }
            // Count rising zero crossings in the body and the unannounced tail of each tone.
            for (start, cycles) in [(180, 20), (700, 40)] {
                for offset in [50, 250] {
                    let tone = segment(start + offset, start + offset + 50);
                    assert!(tone.iter().any(|s| s.unsigned_abs() > 3000));
                    let rises = tone.windows(2).filter(|s| s[0] <= 0 && s[1] > 0).count();
                    assert!(
                        rises.abs_diff(cycles) <= 2,
                        "fast={fast}, {start}+{offset}: {rises}"
                    );
                }
            }
        }
    }

    #[test]
    fn one_session_override_expires_when_preparing_the_next_translation() {
        let mut app = App::new(
            Arc::new(AtomicU64::new(1)),
            mpsc::channel().0,
            mpsc::channel().0,
            mpsc::sync_channel(1).0,
            Arc::new(Synthetic),
            Models::new(),
        );
        let (events, _) = mpsc::channel();
        let now = Instant::now();
        app.library.show = true;
        for enabled in [true, false] {
            app.library.recording_default = enabled;
            app.handle(Event::Ui(Request::PrepareSession), &events, now);
            assert_eq!(app.library.audio.enabled, enabled);
            app.handle(
                Event::Ui(Request::SetRecording { enabled: !enabled }),
                &events,
                now,
            );
            assert_eq!(app.library.audio.enabled, !enabled);
            assert_eq!(app.library.recording_default, enabled);
            app.handle(Event::Ui(Request::OpenLibrary), &events, now);
            app.handle(Event::Ui(Request::PrepareSession), &events, now);
            assert_eq!(app.library.audio.enabled, enabled);
            app.handle(Event::Ui(Request::OpenLibrary), &events, now);
        }
    }

    #[test]
    fn opted_in_recording_and_recovery_follow_session_time() {
        // Restrict the test library override to a child process. Never touch the user's library.
        if std::env::var_os("CT_MEDIA_CHILD").is_none() {
            let root = std::env::temp_dir().join(format!("cue-media-{}", Draft::start().id));
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "media::tests::opted_in_recording_and_recovery_follow_session_time",
                ])
                .env("CT_MEDIA_CHILD", "1")
                .env("CUETHREAD_LIBRARY_DIR", &root)
                .status()
                .unwrap();
            let _ = fs::remove_dir_all(&root);
            assert!(status.success());
            return;
        }
        let mut app = App::new(
            Arc::new(AtomicU64::new(1)),
            mpsc::channel().0,
            mpsc::channel().0,
            mpsc::sync_channel(1).0,
            Arc::new(Synthetic),
            Models::new(),
        );
        let (events, results) = mpsc::channel();
        let (commands, worker) = session_store::start(events.clone());
        app.library.commands = Some(commands);
        let now = Instant::now();
        app.handle(results.recv().unwrap(), &events, now);
        app.model_view.hy = true;
        app.model_view.qwen = true;
        assert!(!app.library.audio.enabled);
        app.handle(
            Event::Ui(Request::SetRecording { enabled: true }),
            &events,
            now,
        );
        app.handle(Event::Ui(Request::Start), &events, now);
        assert_eq!(app.library.audio.mask, 1);
        for lane in &mut app.pipeline.inputs {
            lane.state = InputPhase::Active;
            lane.enabled = true;
            lane.feed = Some(Arc::new(AudioFeed::default()));
            lane.feed.as_ref().unwrap().advance(700);
        }
        app.media_tick(now);
        let lane = &mut app.pipeline.inputs[0];
        lane.epoch += 1;
        lane.offset_ms = 1500;
        lane.feed = Some(Arc::new(AudioFeed::default()));
        lane.feed.as_ref().unwrap().advance(1000);
        app.pipeline
            .captions
            .ingest(1, 1500, 2400, true, "Testing.", vec![], false, now);
        app.handle(
            Event::Ui(Request::SetRecording { enabled: false }),
            &events,
            now,
        );
        assert_eq!(app.library.audio.duration, 2500);
        assert_eq!(app.library.audio.mask, 1);
        let mut reader = recording::Reader::open(app.library.audio.path.as_ref().unwrap()).unwrap();
        assert!(
            reader
                .read(900, 1300, 1)
                .unwrap()
                .iter()
                .all(|v| v.unsigned_abs() < 100)
        );
        assert!(
            reader
                .read(1600, 2200, 1)
                .unwrap()
                .iter()
                .any(|v| v.unsigned_abs() > 1000)
        );
        drop(reader);
        assert!(session_store::recoverable().is_empty());
        drop(app.library.audio.draft_lock.take());
        let drafts = session_store::recoverable();
        assert_eq!(drafts.len(), 1);
        let recovered = recovered(&drafts[0]).unwrap();
        assert_eq!(recovered.captions.len(), 1);
        app.pipeline.phase = crate::Phase::Stopped;
        app.handle(
            Event::Ui(Request::SaveSession {
                title: "Test".into(),
            }),
            &events,
            now,
        );
        app.handle(
            results.recv_timeout(Duration::from_secs(5)).unwrap(),
            &events,
            now,
        );
        assert!(session_store::recoverable().is_empty());
        let meta = app.library.sessions.first().unwrap();
        assert!(meta.audio_bytes > 0);
        let id = meta.id.clone();
        app.handle(Event::Ui(Request::OpenSession { id }), &events, now);
        app.handle(
            results.recv_timeout(Duration::from_secs(5)).unwrap(),
            &events,
            now,
        );
        assert_eq!(app.library.audio.duration, 2500);
        assert!(app.library.selected.is_some());
        drop(app);
        worker.join().unwrap();
    }
}
