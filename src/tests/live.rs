use std::cell::RefCell;

use super::*;

#[test]
fn detached_ring_preserves_exactly_sixty_seconds_and_retries_a_partial_edge() {
    for oldest in [0, 1] {
        let feed = AudioFeed::default();
        feed.advance(PCM_WINDOW_MS);
        feed.processed_ms.store(oldest * 80, Ordering::Release);
        feed.retain_tail(|start, end| {
            if start < oldest {
                Vec::new()
            } else {
                vec![42; (end - start) as usize * SAMPLES_PER_MS]
            }
        });
        let read = |start| feed.read(start, start + 1, || unreachable!());
        assert_eq!(read(oldest), [42; SAMPLES_PER_MS]);
        assert_eq!(read(PCM_WINDOW_MS - 1), [42; SAMPLES_PER_MS]);
        assert!(read(oldest - 1).is_empty());
    }
}

#[test]
fn detached_capture_keeps_unread_pcm_across_native_ring_replacement() {
    let feed = AudioFeed::default();
    feed.advance(86_000);
    feed.processed_ms.store(50_000, Ordering::Release);
    let reads = RefCell::new(Vec::new());
    // The registry was replaced during the ASR worker's first read.
    let samples = feed.read(50_000, 50_080, || {
        feed.retain_tail(|start, end| {
            reads.borrow_mut().push((start, end));
            vec![end as i16; (end - start) as usize * SAMPLES_PER_MS]
        });
        Vec::new()
    });
    assert_eq!(
        *reads.borrow(),
        [(38_000, 58_000), (58_000, 78_000), (78_000, 86_000)]
    );
    assert_eq!(samples, [58_000_i64 as i16; 80 * SAMPLES_PER_MS]);
    let saved = |start, end| feed.read(start, end, || panic!("read from the next epoch"));
    assert_eq!(saved(85_999, 86_000), [86_000_i64 as i16; SAMPLES_PER_MS]);
    assert!(saved(37_999, 38_001).is_empty());
    assert!(saved(86_000, 86_001).is_empty());
    assert!(saved(40_000, 39_990).is_empty());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires the packaged speaker runtime"]
fn isolated_speech_checks_reset_between_system_responses() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut vad = crate::models::MicVad::load(
        crate::runtime_process::worker_path().expect("local worker executable"),
        root.join("support/silero_vad.onnx"),
    )
    .expect("load local speech detector");
    let speech: Vec<_> = include_bytes!("../../support/sample.pcm")
        .as_chunks::<2>()
        .0
        .iter()
        .take(24_000)
        .map(|x| i16::from_le_bytes([x[0], x[1]]))
        .collect();
    for _ in 0..2 {
        assert_eq!(vad.detect_clip(&speech), Some(true));
        assert_eq!(vad.detect_clip(&[0; 1600]), Some(false));
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires the packaged speaker runtime"]
fn microphone_rejects_click_and_hum_then_accepts_speech() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let vad = crate::models::MicVad::load(
        crate::runtime_process::worker_path().expect("local worker executable"),
        root.join("support/silero_vad.onnx"),
    )
    .expect("load local speech detector");
    let mut gate = SpeechGate {
        microphone: true,
        vad: Some(vad),
        ..Default::default()
    };
    let mut noise = vec![0; 64000];
    noise[8000] = 4000;
    for (i, x) in noise[32000..].iter_mut().enumerate() {
        *x = (100.0 * (std::f64::consts::TAU * 60.0 * i as f64 / 16000.0).sin()) as i16;
    }
    let mut baseline = SpeechGate::default();
    for (i, frame) in noise.as_chunks::<1280>().0.iter().enumerate() {
        baseline.push(i as i64 * 80, frame);
        assert_eq!(gate.push(i as i64 * 80, frame), Frame::Silence);
    }
    assert!(baseline.open);
    let speech: Vec<_> = include_bytes!("../../support/sample.pcm")
        .as_chunks::<2>()
        .0
        .iter()
        .map(|x| i16::from_le_bytes([x[0], x[1]]))
        .collect();
    assert!(
        speech
            .as_chunks::<1280>()
            .0
            .iter()
            .enumerate()
            .any(|(i, f)| gate.push(4000 + i as i64 * 80, f) == Frame::Opened)
    );
    assert!(gate.vad.is_some());
    assert!(gate.pending.len() >= 5 * 1280);
}

#[derive(Default)]
struct MockModel {
    english: bool,
    languages: Vec<bool>,
    starts: Vec<InputSource>,
    pacing: Vec<(InputSource, bool)>,
    appends: Vec<(InputSource, Vec<i16>, bool)>,
    streams: [bool; 2],
    next_decode: Option<(u64, usize)>,
    reject_final: bool,
    stops: usize,
    fail_append: bool,
    cancel_on_start: bool,
    cancellation: Option<(Arc<AtomicU64>, u64)>,
}

impl StreamingModel for MockModel {
    fn english_captions(&self) -> bool {
        self.english
    }
    fn set_bilingual(&mut self, enabled: bool) {
        self.languages.push(enabled);
    }
    fn set_session(&mut self, active: Arc<AtomicU64>, session: u64) {
        self.cancellation = Some((active, session));
    }
    fn start(&mut self, source: InputSource) -> Result<(), String> {
        if self.cancel_on_start {
            self.cancel_on_start = false;
            let (active, session) = self.cancellation.as_ref().unwrap();
            active.store(session + 1, Ordering::Release);
            return Err("cancelled during load".into());
        }
        self.starts.push(source);
        self.streams[source.index()] = true;
        Ok(())
    }
    fn discard(&mut self, source: InputSource) -> Result<(), String> {
        self.streams[source.index()] = false;
        Ok(())
    }
    fn append(
        &mut self,
        source: InputSource,
        pcm: &[i16],
        finish: bool,
        behind: bool,
    ) -> Result<StreamTranscript, String> {
        assert!(
            self.streams[source.index()],
            "stream must be initialized after a worker reset"
        );
        if self.fail_append {
            self.fail_append = false;
            self.streams = [false, false];
            return Err("worker was discarded".into());
        }
        assert!(pcm.len() <= 16_000);
        self.pacing.push((source, behind));
        self.appends.push((source, pcm.to_vec(), finish));
        self.streams[source.index()] = !finish;
        let (decoded_chunks, pending_samples) = self.next_decode.take().unwrap_or((1, 0));
        let rejected = self.reject_final && finish;
        Ok(StreamTranscript {
            text: if rejected {
                String::new()
            } else {
                format!("{source:?}")
            },
            rejected,
            stable_text: String::new(),
            is_final: finish,
            decoded_chunks,
            pending_samples,
        })
    }
    fn stop(&mut self) {
        self.stops += 1;
        self.streams = [false, false];
    }
}

#[test]
fn extended_mic_preroll_survives_fallback_and_respects_decode_size() {
    let source = InputSource::Microphone;
    for frame_ms in [40, 80] {
        let mut model = MockModel::default();
        model.start(source).unwrap();
        let mut decoder = Decoder::new(source, 1);
        // Simulate Silero dropping out on the first audible frame.
        decoder.gate.vad = None;
        decoder.gate.settings = GateSettings::parse("mic480,gain12");
        decoder.gate.settings.frame_ms = frame_ms;
        decoder.gate.lead_in = vec![1; 480 * SAMPLES_PER_MS];
        let mut captured = decoder.gate.lead_in.clone();
        for at_ms in (480..1680).step_by(frame_ms as usize) {
            let frame = vec![100; frame_ms as usize * SAMPLES_PER_MS];
            captured.extend_from_slice(&frame);
            decoder.push(&mut model, at_ms, &frame, &|_| true).unwrap();
            assert!(decoder.gate.pending.len() < UPDATE_MS as usize * SAMPLES_PER_MS);
        }
        assert_eq!(decoder.gate.start_ms, 0);
        decoder.finish(&mut model, 1680, true, &|_| true).unwrap();
        let mut delivered = Vec::new();
        for (lane, pcm, finish) in model.appends {
            assert_eq!(lane, source);
            assert_eq!(pcm.len(), if finish { 180 } else { 500 } * SAMPLES_PER_MS);
            delivered.extend(pcm);
        }
        assert_eq!(captured, delivered);
    }
}

#[test]
fn buffered_audio_keeps_caption_times_tied_to_decoded_samples() {
    let source = InputSource::System;
    let mut model = MockModel::default();
    model.start(source).unwrap();
    let mut decoder = Decoder::new(source, 1);
    let published = RefCell::new(Vec::new());
    let emit = |event| {
        if let AsrEvent::Transcript {
            end_ms, is_final, ..
        } = event
        {
            published.borrow_mut().push((end_ms, is_final));
        }
        true
    };
    for (end, updates) in [(500, (1, 0)), (1000, (0, 8000)), (1500, (1, 4000))] {
        model.next_decode = Some(updates);
        decoder.gate.pending.resize(8000, 500);
        decoder.gate.pending[..3000].fill(1000);
        decoder.send_result(&mut model, end, false, &emit).unwrap();
    }
    model.next_decode = Some((0, 0));
    decoder.send_result(&mut model, 1500, true, &emit).unwrap();
    assert_eq!(
        published.into_inner(),
        [(500, false), (1250, false), (1500, true)]
    );
}

#[test]
fn rejected_final_withdraws_the_preview_without_feeding_the_next_turn() {
    let source = InputSource::Microphone;
    let mut model = MockModel {
        reject_final: true,
        ..Default::default()
    };
    model.start(source).unwrap();
    let mut decoder = Decoder::new(source, 3);
    let published = RefCell::new(Vec::new());
    let emit = |event| {
        published.borrow_mut().push(event);
        true
    };
    decoder.gate.pending.resize(8000, 500);
    decoder.send_result(&mut model, 500, false, &emit).unwrap();
    decoder.send_result(&mut model, 500, true, &emit).unwrap();
    assert!(matches!(
        &published.into_inner()[..],
        [
            AsrEvent::Transcript {
                is_final: false,
                id: 1,
                ..
            },
            AsrEvent::Withdraw {
                source: InputSource::Microphone,
                epoch: 3,
                id: 1
            }
        ]
    ));
    assert!(decoder.draft.hypothesis.is_empty());
    assert!(decoder.recent.is_empty());
}

fn enable(
    worker: &mut AsrWorker<MockModel>,
    active: &Arc<AtomicU64>,
    source: InputSource,
    epoch: u64,
    end_ms: i64,
) -> Arc<AudioFeed> {
    let feed = Arc::new(AudioFeed::default());
    feed.advance(end_ms);
    worker.command(
        AsrCommand::Enable {
            session: active.load(Ordering::Acquire),
            source,
            epoch,
            feed: Arc::clone(&feed),
        },
        active,
        &|_, _| true,
    );
    feed
}

fn source_pcm(_: u64, source: InputSource, _: u64, start: i64, end: i64) -> Vec<i16> {
    (start * 16..end * 16)
        .map(|i| match source {
            InputSource::System if i / 320 % 2 == 0 => 1500,
            InputSource::System => 3000,
            InputSource::Microphone => -2000,
        })
        .collect()
}

#[test]
fn pcm_wakes_are_coalesced_and_rearmed() {
    let active = Arc::new(AtomicU64::new(7));
    let feed = Arc::new(AudioFeed::default());
    let (sender, receiver) = std::sync::mpsc::channel();
    assert!(feed.advance(80));
    feed.wake(&sender);
    assert!(feed.advance(160));
    feed.wake(&sender);
    let wake = receiver.try_recv().unwrap();
    assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    let mut worker = AsrWorker::new(MockModel::default());
    worker.command(wake, &active, &|_, _| true);
    assert_eq!(feed.end(), 160);
    assert!(feed.advance(240));
    feed.wake(&sender);
    assert!(matches!(receiver.try_recv(), Ok(AsrCommand::AudioReady(_))));
}

#[test]
fn event_driven_worker_only_sets_a_timer_for_open_speech() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    let now = Instant::now();
    assert_eq!(worker.wait_duration(now, false), None);
    let system = enable(&mut worker, &active, InputSource::System, 1, 80);
    let microphone = enable(&mut worker, &active, InputSource::Microphone, 2, 0);
    assert_eq!(worker.wait_duration(now, false), Some(CAPTURE_POLL));
    assert_eq!(worker.wait_duration(now, true), None);
    assert!(worker.step(&active, now, &source_pcm, &|_, _| true));
    assert_eq!(worker.wait_duration(now, true), Some(PAUSE));
    microphone.advance(80);
    let later = now + Duration::from_millis(100);
    assert!(worker.step(&active, later, &source_pcm, &|_, _| true));
    assert_eq!(
        worker.wait_duration(later, true),
        Some(PAUSE - (later - now))
    );
    assert!(worker.step(&active, now + PAUSE, &source_pcm, &|_, _| true));
    assert_eq!(system.processing_lag_ms(), 0);
    assert_eq!(worker.wait_duration(now + PAUSE, true), Some(later - now));
}

#[test]
fn resumed_speech_beats_the_last_quiet_frame_timeout() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    let now = Instant::now();
    let feed = enable(&mut worker, &active, InputSource::System, 1, 560);
    let read = |session, source, epoch, start, end| {
        if (80..560).contains(&start) {
            vec![0; (end - start) as usize * SAMPLES_PER_MS]
        } else {
            source_pcm(session, source, epoch, start, end)
        }
    };
    for _ in 0..7 {
        assert!(worker.step(&active, now, &read, &|_, _| true));
    }
    let later = now + Duration::from_millis(85);
    assert!(!worker.step(&active, later, &read, &|_, _| true));
    assert!(feed.advance(640));
    assert!(worker.step(&active, later, &read, &|_, _| true));
    assert_eq!(worker.wait_duration(later, true), Some(PAUSE));
    assert_eq!(feed.processing_lag_ms(), 0);
}

#[test]
fn paused_capture_counts_only_quiet_frames_already_consumed() {
    for tail in [0, 17] {
        let active = Arc::new(AtomicU64::new(7));
        let mut worker = AsrWorker::new(MockModel::default());
        let now = Instant::now();
        let feed = enable(&mut worker, &active, InputSource::System, 1, 560 + tail);
        let read = |session, source, epoch, start, end| {
            if start == 0 || start >= 560 {
                source_pcm(session, source, epoch, start, end)
            } else {
                vec![0; (end - start) as usize * SAMPLES_PER_MS]
            }
        };
        let step = |worker: &mut AsrWorker<_>, t| worker.step(&active, t, &read, &|_, _| true);
        for _ in 0..7 {
            assert!(step(&mut worker, now));
        }
        let expected = if tail == 0 {
            Duration::from_millis(80) + CAPTURE_POLL
        } else {
            PAUSE
        };
        assert_eq!(worker.wait_duration(now, true), Some(expected));
        assert!(!step(
            &mut worker,
            now + expected - Duration::from_millis(1)
        ));
        assert!(step(&mut worker, now + expected));
        assert_eq!(feed.processing_lag_ms(), 0);
        assert_eq!(worker.wait_duration(now + expected, true), None);
    }
}

#[test]
fn two_inputs_take_one_frame_per_turn_and_never_mix_pcm() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    enable(&mut worker, &active, InputSource::System, 11, 1_600);
    enable(&mut worker, &active, InputSource::Microphone, 22, 1_600);
    let reads = RefCell::new(Vec::new());
    let events = RefCell::new(Vec::new());
    let started = Instant::now();
    for turn in 0..40 {
        let before = reads.borrow().len();
        assert!(worker.step(
            &active,
            started + Duration::from_millis(turn * 50),
            &|session, source, epoch, start, end| {
                reads.borrow_mut().push((source, epoch, start));
                source_pcm(session, source, epoch, start, end)
            },
            &|_, event| {
                events.borrow_mut().push(event);
                true
            }
        ));
        assert_eq!(reads.borrow().len(), before + 1);
    }
    for (index, (source, _, start)) in reads.borrow().iter().enumerate() {
        assert_eq!(*source, InputSource::ALL[index % 2]);
        assert_eq!(*start, (index / 2) as i64 * FRAME_MS);
    }
    assert_eq!(worker.models.appends.len(), 6);
    let mut starts = [0; 2];
    for (source, pcm, finish) in &worker.models.appends {
        assert!(!finish);
        assert_eq!(pcm.len(), UPDATE_MS as usize * SAMPLES_PER_MS);
        let start = &mut starts[source.index()];
        assert_eq!(*pcm, source_pcm(0, *source, 0, *start, *start + UPDATE_MS));
        *start += UPDATE_MS;
    }
    assert!(events.borrow().iter().all(|event| matches!(
        event,
        AsrEvent::Transcript {
            source: InputSource::System,
            epoch: 11,
            id: 1,
            ..
        } | AsrEvent::Transcript {
            source: InputSource::Microphone,
            epoch: 22,
            id: 1,
            ..
        } | AsrEvent::Activity { speaking: true, .. }
    )));
}

#[test]
fn evaluation_eof_finishes_every_backlogged_sample_and_short_tail() {
    for end_ms in [37, 593, 1_619] {
        let active = Arc::new(AtomicU64::new(7));
        let mut worker = AsrWorker::new(MockModel::default());
        enable(&mut worker, &active, InputSource::System, 1, end_ms);
        let events = RefCell::new(Vec::new());
        worker.command(
            AsrCommand::Finish {
                session: 7,
                source: InputSource::System,
                epoch: 1,
            },
            &active,
            &|_, _| true,
        );
        let now = Instant::now();
        while worker.step(&active, now, &source_pcm, &|_, event| {
            events.borrow_mut().push(event);
            true
        }) {}
        let delivered = worker
            .models
            .appends
            .iter()
            .flat_map(|(_, pcm, _)| pcm)
            .count();
        assert_eq!(delivered, end_ms as usize * SAMPLES_PER_MS);
        assert!(worker.models.appends.last().unwrap().2);
        assert!(worker.lanes[0].is_none());
        let events = events.borrow();
        assert!(matches!(events.last(),Some(AsrEvent::Drained { end_ms:end,.. }) if *end==end_ms));
        assert!(events.iter().any(|event| matches!(event,AsrEvent::Transcript { end_ms:end,is_final:true,.. } if *end==end_ms)));
    }
}

#[test]
fn evaluation_eof_on_silence_drains_without_inventing_transcripts() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    enable(&mut worker, &active, InputSource::System, 1, 37);
    worker.command(
        AsrCommand::Finish {
            session: 7,
            source: InputSource::System,
            epoch: 1,
        },
        &active,
        &|_, _| true,
    );
    let events = RefCell::new(Vec::new());
    let read = |_: u64, _: InputSource, _: u64, start: i64, end: i64| {
        vec![0; (end - start) as usize * SAMPLES_PER_MS]
    };
    assert!(worker.step(&active, Instant::now(), &read, &|_, event| {
        events.borrow_mut().push(event);
        true
    }));
    assert!(worker.models.appends.is_empty());
    assert!(matches!(
        events.borrow().as_slice(),
        [AsrEvent::Drained { end_ms: 37, .. }]
    ));
}

#[test]
fn catch_up_only_applies_to_a_lane_with_queued_audio() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    enable(&mut worker, &active, InputSource::System, 1, 3200);
    enable(&mut worker, &active, InputSource::Microphone, 2, 800);
    let now = Instant::now();
    while worker.step(&active, now, &source_pcm, &|_, _| true) {}
    let system: Vec<_> = worker
        .models
        .pacing
        .iter()
        .filter_map(|&(lane, behind)| (lane == InputSource::System).then_some(behind))
        .collect();
    assert_eq!(system, [true, true, true, false, false, false]);
    assert!(
        worker
            .models
            .pacing
            .contains(&(InputSource::Microphone, false))
    );
    assert!(
        !worker
            .models
            .pacing
            .contains(&(InputSource::Microphone, true))
    );
}

#[test]
fn backlogged_inputs_catch_up_without_wall_clock_pacing() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    enable(&mut worker, &active, InputSource::System, 1, 1_600);
    enable(&mut worker, &active, InputSource::Microphone, 2, 1_600);
    let started = Instant::now();
    for _ in 0..40 {
        assert!(worker.step(&active, started, &source_pcm, &|_, _| true));
    }
    assert!(!worker.step(&active, started, &source_pcm, &|_, _| true));
    assert_eq!(worker.models.appends.len(), 6);
    assert!(
        worker
            .lanes
            .iter()
            .flatten()
            .all(|lane| lane.cursor == 1_600)
    );
}

#[test]
fn a_transient_stall_over_eight_seconds_keeps_every_captured_frame() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    let speech_ms = 10_000;
    let end_ms = speech_ms + PAUSE_MS;
    enable(&mut worker, &active, InputSource::Microphone, 2, end_ms);
    let events = RefCell::new(Vec::new());
    let reads = RefCell::new(Vec::new());
    let now = Instant::now();
    let read = |_: u64, _: InputSource, _: u64, start: i64, end: i64| {
        reads.borrow_mut().push((start, end));
        (start * SAMPLES_PER_MS as i64..end * SAMPLES_PER_MS as i64)
            .map(|sample| {
                if sample < speech_ms * SAMPLES_PER_MS as i64 {
                    // Distinct, audible frames make skipped or duplicated PCM visible.
                    1000 + (sample % 2000) as i16
                } else {
                    0
                }
            })
            .collect::<Vec<_>>()
    };
    for _ in 0..end_ms / FRAME_MS {
        assert!(worker.step(&active, now, &read, &|_, event| {
            events.borrow_mut().push(event);
            true
        }));
    }
    assert!(!worker.step(&active, now, &read, &|_, _| true));
    assert!(worker.lanes[1].is_some());
    assert!(
        reads
            .borrow()
            .iter()
            .enumerate()
            .all(|(index, &(start, end))| {
                start == index as i64 * FRAME_MS && end == start + FRAME_MS
            })
    );
    let delivered = worker
        .models
        .appends
        .iter()
        .flat_map(|(_, pcm, _)| pcm)
        .copied()
        .collect::<Vec<_>>();
    let expected = (0..end_ms * SAMPLES_PER_MS as i64)
        .map(|sample| {
            if sample < speech_ms * SAMPLES_PER_MS as i64 {
                1000 + (sample % 2000) as i16
            } else {
                0
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(delivered, expected);
    assert!(worker.models.appends.last().unwrap().2);
    assert!(
        !events
            .borrow()
            .iter()
            .any(|event| matches!(event, AsrEvent::Error { .. }))
    );
}

#[test]
fn toggling_one_input_preserves_the_other_and_rejects_stale_epochs() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    enable(&mut worker, &active, InputSource::System, 1, 1_600);
    let old_mic = enable(&mut worker, &active, InputSource::Microphone, 2, 1_600);
    for _ in 0..14 {
        worker.step(&active, Instant::now(), &source_pcm, &|_, _| true);
    }
    let system_cursor = worker.lanes[0].as_ref().unwrap().cursor;
    let system_pending = worker.lanes[0].as_ref().unwrap().decoder.gate.pending.len();
    worker.command(
        AsrCommand::Disable {
            session: 7,
            source: InputSource::Microphone,
            epoch: 2,
        },
        &active,
        &|_, _| true,
    );
    assert_eq!(worker.models.streams, [true, false]);
    enable(&mut worker, &active, InputSource::Microphone, 3, 800);
    worker.command(
        AsrCommand::Disable {
            session: 7,
            source: InputSource::Microphone,
            epoch: 2,
        },
        &active,
        &|_, _| true,
    );
    worker.command(
        AsrCommand::Enable {
            session: 7,
            source: InputSource::Microphone,
            epoch: 2,
            feed: old_mic,
        },
        &active,
        &|_, _| true,
    );
    assert_eq!(worker.lanes[0].as_ref().unwrap().cursor, system_cursor);
    assert_eq!(
        worker.lanes[0].as_ref().unwrap().decoder.gate.pending.len(),
        system_pending
    );
    assert_eq!(worker.lanes[1].as_ref().unwrap().epoch, 3);
    assert_eq!(worker.models.streams, [true, true]);
    let reads = RefCell::new(Vec::new());
    let events = RefCell::new(Vec::new());
    for _ in 0..20 {
        worker.step(
            &active,
            Instant::now(),
            &|session, source, epoch, start, end| {
                reads.borrow_mut().push((source, epoch, start));
                source_pcm(session, source, epoch, start, end)
            },
            &|_, event| {
                events.borrow_mut().push(event);
                true
            },
        );
    }
    let reads = reads.borrow();
    assert_eq!(
        reads
            .iter()
            .find(|(source, _, _)| *source == InputSource::Microphone),
        Some(&(InputSource::Microphone, 3, 0))
    );
    assert!(
        reads
            .iter()
            .all(|(source, epoch, start)| *source != InputSource::System
                || (*epoch == 1 && *start >= system_cursor))
    );
    assert!(events.borrow().iter().any(|event| matches!(
        event,
        AsrEvent::Transcript {
            source: InputSource::Microphone,
            epoch: 3,
            id: 1,
            ..
        }
    )));
    assert_eq!(worker.models.stops, 0);
}

#[test]
fn a_late_input_fails_alone_while_the_other_keeps_decoding() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    enable(
        &mut worker,
        &active,
        InputSource::System,
        1,
        PCM_WINDOW_MS + 1,
    );
    enable(&mut worker, &active, InputSource::Microphone, 2, 800);
    let events = RefCell::new(Vec::new());
    for _ in 0..11 {
        worker.step(&active, Instant::now(), &source_pcm, &|_, event| {
            events.borrow_mut().push(event);
            true
        });
    }
    assert!(worker.lanes[0].is_none());
    assert!(worker.lanes[1].is_some());
    assert!(events.borrow().iter().any(|event| matches!(
        event,
        AsrEvent::Error {
            source: Some(InputSource::System),
            epoch: 1,
            ..
        }
    )));
    assert!(events.borrow().iter().any(|event| matches!(
        event,
        AsrEvent::Transcript {
            source: InputSource::Microphone,
            epoch: 2,
            ..
        }
    )));
    assert_eq!(worker.models.stops, 0);
}

#[test]
fn an_invalidated_native_ring_only_removes_its_input() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    enable(&mut worker, &active, InputSource::System, 1, 800);
    enable(&mut worker, &active, InputSource::Microphone, 2, 800);
    let events = RefCell::new(Vec::new());
    for _ in 0..11 {
        worker.step(
            &active,
            Instant::now(),
            &|session, source, epoch, start, end| {
                if source == InputSource::System {
                    Vec::new()
                } else {
                    source_pcm(session, source, epoch, start, end)
                }
            },
            &|_, event| {
                events.borrow_mut().push(event);
                true
            },
        );
    }
    assert!(worker.lanes[0].is_none());
    assert!(worker.lanes[1].is_some());
    assert!(events.borrow().iter().any(|event| matches!(
        event,
        AsrEvent::Error {
            source: Some(InputSource::System),
            epoch: 1,
            ..
        }
    )));
    assert!(events.borrow().iter().any(|event| matches!(
        event,
        AsrEvent::Transcript {
            source: InputSource::Microphone,
            epoch: 2,
            ..
        }
    )));
    assert_eq!(worker.models.stops, 0);
}

#[test]
fn session_change_during_a_read_suppresses_results_and_further_reads() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    enable(&mut worker, &active, InputSource::System, 1, 560);
    for _ in 0..6 {
        worker.step(&active, Instant::now(), &source_pcm, &|_, _| true);
    }
    let events = RefCell::new(Vec::new());
    worker.step(
        &active,
        Instant::now(),
        &|session, source, epoch, start, end| {
            active.store(8, Ordering::Release);
            source_pcm(session, source, epoch, start, end)
        },
        &|_, event| {
            events.borrow_mut().push(event);
            true
        },
    );
    assert!(events.borrow().is_empty());
    assert!(worker.session.is_none());
    assert!(!worker.step(
        &active,
        Instant::now(),
        &|_, _, _, _, _| panic!("old capture was read"),
        &|_, _| true
    ));
}

#[test]
fn a_shared_worker_failure_invalidates_both_sdk_streams() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    enable(&mut worker, &active, InputSource::System, 1, 560);
    enable(&mut worker, &active, InputSource::Microphone, 2, 560);
    worker.models.fail_append = true;
    let events = RefCell::new(Vec::new());
    for _ in 0..13 {
        worker.step(&active, Instant::now(), &source_pcm, &|_, event| {
            events.borrow_mut().push(event);
            true
        });
    }
    assert!(worker.lanes.iter().all(Option::is_none));
    assert!(!worker.warmed);
    assert!(
        events
            .borrow()
            .iter()
            .any(|event| matches!(event, AsrEvent::Error { source: None, .. }))
    );
    enable(&mut worker, &active, InputSource::Microphone, 3, 560);
    for _ in 0..7 {
        worker.step(&active, Instant::now(), &source_pcm, &|_, _| true);
    }
    assert_eq!(worker.models.appends.len(), 1);
    assert_eq!(worker.models.appends[0].0, InputSource::Microphone);
}

#[test]
fn stop_during_model_loading_and_stale_commands_cannot_revive_a_session() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel {
        cancel_on_start: true,
        ..MockModel::default()
    });
    let events = RefCell::new(Vec::new());
    let emit = |session, event| {
        events.borrow_mut().push((session, event));
        true
    };
    worker.command(
        AsrCommand::Warm {
            fixed_korean: false,
            english_captions: false,
            session: 7,
            bilingual: false,
        },
        &active,
        &emit,
    );
    assert!(events.borrow().is_empty());
    assert_eq!(worker.session, None);
    worker.command(
        AsrCommand::Warm {
            fixed_korean: false,
            english_captions: false,
            session: 7,
            bilingual: false,
        },
        &active,
        &emit,
    );
    assert!(worker.models.starts.is_empty());
    worker.command(
        AsrCommand::Warm {
            fixed_korean: false,
            english_captions: false,
            session: 8,
            bilingual: true,
        },
        &active,
        &emit,
    );
    worker.command(
        AsrCommand::Warm {
            fixed_korean: false,
            english_captions: false,
            session: 8,
            bilingual: false,
        },
        &active,
        &emit,
    );
    assert_eq!(worker.models.languages, [false, true]);
    worker.command(AsrCommand::Release { session: 7 }, &active, &emit);
    assert_eq!(worker.session, Some(8));
    assert_eq!(worker.models.starts, vec![InputSource::System]);
    assert!(matches!(events.borrow().as_slice(), [(8, AsrEvent::Warm)]));
    worker.command(
        AsrCommand::Disable {
            session: 8,
            source: InputSource::Microphone,
            epoch: 4,
        },
        &active,
        &emit,
    );
    enable(&mut worker, &active, InputSource::Microphone, 4, 800);
    assert!(worker.lanes[1].is_none());
}

#[test]
fn ordinary_pause_finishes_a_turn_and_lead_in_is_bounded() {
    let mut gate = SpeechGate::default();
    let quiet = vec![0; FRAME_MS as usize * SAMPLES_PER_MS];
    let speech = vec![3000; quiet.len()];
    for start in (0..320).step_by(FRAME_MS as usize) {
        assert_eq!(gate.push(start, &quiet), Frame::Silence);
    }
    assert_eq!(gate.push(320, &speech), Frame::Opened);
    assert_eq!(gate.start_ms, 160);
    for index in 0..6 {
        assert_eq!(gate.push(400 + 80 * index, &quiet), Frame::Continuing);
    }
    assert_eq!(gate.push(880, &quiet), Frame::End);
}

#[test]
fn only_long_clean_system_gaps_end_a_turn_early() {
    for (mic, speech_ms, noise, expected) in [
        (false, 7600, 1, Frame::End),
        (false, 4000, 1, Frame::Continuing),
        (false, 7600, 12, Frame::Continuing),
        (true, 7600, 1, Frame::Continuing),
    ] {
        let mut gate = SpeechGate {
            microphone: mic,
            ..Default::default()
        };
        let signal = vec![3000; FRAME_MS as usize * SAMPLES_PER_MS];
        for t in (0..speech_ms).step_by(FRAME_MS as usize) {
            assert_ne!(gate.push(t, &signal), Frame::End);
        }
        let gap = vec![noise; signal.len()];
        for t in (0..320).step_by(FRAME_MS as usize) {
            assert_eq!(gate.push(speech_ms + t, &gap), Frame::Continuing);
        }
        assert_eq!(gate.push(speech_ms + 320, &gap), expected);
        gate.reset();
        assert_eq!(gate.clean_gap_ms, 0);
    }
}

#[test]
fn continuous_speech_is_split_before_exceeding_the_model_window() {
    let mut gate = SpeechGate::default();
    let speech = vec![-3000; FRAME_MS as usize * SAMPLES_PER_MS];
    assert_eq!(gate.push(0, &speech), Frame::Opened);
    assert_eq!(gate.push(MAX_UTTERANCE_MS - FRAME_MS, &speech), Frame::End);
}

#[test]
fn ordinary_volume_preserves_pauses_then_quiet_mode_returns() {
    let mut gate = SpeechGate::default();
    let mut soft = [12i16; 1280];
    soft[..320].fill(25);
    assert_eq!(gate.push(0, &[230; 1280]), Frame::Opened);
    for t in (80..560).step_by(80) {
        assert_eq!(gate.push(t, &soft), Frame::Continuing);
    }
    assert_eq!(gate.push(560, &soft), Frame::End);
    gate.reset();
    assert_eq!(gate.push(640, &soft), Frame::Silence);
    assert_eq!(gate.push(3040, &soft), Frame::Silence);
    assert_eq!(gate.push(MAX_UTTERANCE_MS, &soft), Frame::Opened);
}

#[test]
fn full_near_silence_releases_the_previous_sources_level() {
    for frame_ms in [40, 80] {
        let mut gate = SpeechGate::default();
        gate.settings.frame_ms = frame_ms;
        let n = frame_ms as usize * SAMPLES_PER_MS;
        assert_eq!(gate.push(0, &vec![230; n]), Frame::Opened);
        for t in (frame_ms..PAUSE_MS).step_by(frame_ms as usize) {
            gate.push(t, &vec![1; n]);
            assert!(gate.strong_until_ms > t);
        }
        assert_eq!(gate.push(PAUSE_MS, &vec![1; n]), Frame::End);
        gate.reset();
        let mut soft = vec![10; n];
        soft[..320].fill(20);
        assert_eq!(gate.push(PAUSE_MS + frame_ms, &soft), Frame::Silence);
        assert_eq!(
            gate.push(PAUSE_MS + 2 * frame_ms, &vec![0; n]),
            Frame::Silence
        );
        let start = PAUSE_MS + 3 * frame_ms;
        for t in (0..160 - frame_ms).step_by(frame_ms as usize) {
            assert_eq!(gate.push(start + t, &soft), Frame::Silence);
        }
        assert_eq!(gate.push(start + 160 - frame_ms, &soft), Frame::Opened);
        assert!(gate.start_ms <= start);
    }
}

#[test]
fn weak_system_onset_requires_modulation_and_never_changes_the_mic_fallback() {
    let mut voice = vec![8i16; 1280];
    voice[320..640].fill(-22);
    let mut system = SpeechGate::default();
    let mut mic = SpeechGate {
        microphone: true,
        ..Default::default()
    };
    assert_eq!(system.push(0, &voice), Frame::Opened);
    assert_eq!(system.push(80, &[10; 1280]), Frame::Continuing);
    assert_eq!(mic.push(0, &voice), Frame::Silence);
}

#[test]
fn quiet_meeting_speech_remains_above_the_audio_floor() {
    let mut gate = SpeechGate::default();
    let background = vec![17; FRAME_MS as usize * SAMPLES_PER_MS];
    let quiet_speech = vec![95; background.len()];
    for at_ms in (0..800).step_by(FRAME_MS as usize) {
        assert_eq!(gate.push(at_ms, &background), Frame::Silence);
    }
    assert_eq!(gate.push(800, &quiet_speech), Frame::Opened);
    assert_eq!(gate.push(880, &quiet_speech), Frame::Continuing);
}

#[test]
fn soft_initial_microphone_speech_preserves_preroll_and_reports_activity_early() {
    let source = InputSource::Microphone;
    let mut models = MockModel::default();
    models.start(source).unwrap();
    let mut decoder = Decoder::new(source, 9);
    let events = RefCell::new(Vec::new());
    let mut captured = Vec::new();
    // Quiet first syllables precede the first frame that crosses the gate.
    let levels = [18, 32, 52, 80, 95, 60, 52, 0, 0, 0, 0, 0, 0, 0];
    for (index, level) in levels.into_iter().enumerate() {
        let frame = vec![level; FRAME_MS as usize * SAMPLES_PER_MS];
        captured.extend_from_slice(&frame);
        decoder
            .push(&mut models, index as i64 * FRAME_MS, &frame, &|event| {
                events.borrow_mut().push(event);
                true
            })
            .unwrap();
        if index == 2 {
            assert!(models.appends.is_empty());
            assert!(matches!(
                events.borrow().as_slice(),
                [AsrEvent::Activity {
                    source: InputSource::Microphone,
                    epoch: 9,
                    speaking: true
                }]
            ));
            assert_eq!(decoder.gate.start_ms, 0);
        }
    }
    let delivered = models
        .appends
        .iter()
        .flat_map(|(_, pcm, _)| pcm)
        .copied()
        .collect::<Vec<_>>();
    assert_eq!(delivered, captured);
    let events = events.borrow();
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, AsrEvent::Activity { speaking: true, .. }))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                AsrEvent::Activity {
                    speaking: false,
                    ..
                }
            ))
            .count(),
        1
    );
    let stopped = events
        .iter()
        .position(|event| {
            matches!(
                event,
                AsrEvent::Activity {
                    speaking: false,
                    ..
                }
            )
        })
        .unwrap();
    let finalized = events
        .iter()
        .position(|event| matches!(event, AsrEvent::Transcript { is_final: true, .. }))
        .unwrap();
    assert!(stopped < finalized);
}

#[test]
fn continuous_speech_keeps_activity_across_model_window_splits() {
    let source = InputSource::Microphone;
    let mut models = MockModel::default();
    models.start(source).unwrap();
    let mut decoder = Decoder::new(source, 9);
    let events = RefCell::new(Vec::new());
    let emit = |event| {
        events.borrow_mut().push(event);
        true
    };
    let speech = vec![3000; FRAME_MS as usize * SAMPLES_PER_MS];
    let quiet = vec![0; speech.len()];
    for at_ms in (0..MAX_UTTERANCE_MS + FRAME_MS).step_by(FRAME_MS as usize) {
        decoder.push(&mut models, at_ms, &speech, &emit).unwrap();
    }
    assert_eq!(models.starts.len(), 2);
    assert_eq!(
        events
            .borrow()
            .iter()
            .filter(|event| matches!(event, AsrEvent::Activity { speaking: true, .. }))
            .count(),
        1
    );
    assert!(!events.borrow().iter().any(|event| matches!(
        event,
        AsrEvent::Activity {
            speaking: false,
            ..
        }
    )));
    for quiet_ms in (0..PAUSE_MS).step_by(FRAME_MS as usize) {
        decoder
            .push(
                &mut models,
                MAX_UTTERANCE_MS + FRAME_MS + quiet_ms,
                &quiet,
                &emit,
            )
            .unwrap();
    }
    assert_eq!(
        events
            .borrow()
            .iter()
            .filter(|event| matches!(
                event,
                AsrEvent::Activity {
                    speaking: false,
                    ..
                }
            ))
            .count(),
        1
    );
}

#[test]
fn paused_capture_after_a_model_split_ends_activity_without_an_extra_decode() {
    let active = Arc::new(AtomicU64::new(7));
    let mut worker = AsrWorker::new(MockModel::default());
    enable(
        &mut worker,
        &active,
        InputSource::Microphone,
        2,
        MAX_UTTERANCE_MS,
    );
    let events = RefCell::new(Vec::new());
    let emit = |_, event| {
        events.borrow_mut().push(event);
        true
    };
    let now = Instant::now();
    for _ in 0..MAX_UTTERANCE_MS / FRAME_MS {
        assert!(worker.step(&active, now, &source_pcm, &emit));
    }
    assert!(!worker.step(&active, now, &source_pcm, &emit));
    let decodes = worker.models.appends.len();
    let after_pause = now + Duration::from_millis(PAUSE_MS as u64);
    assert!(worker.step(&active, after_pause, &source_pcm, &emit));
    assert!(!worker.step(&active, after_pause, &source_pcm, &emit));
    assert_eq!(worker.models.appends.len(), decodes);
    assert_eq!(
        events
            .borrow()
            .iter()
            .filter(|event| matches!(
                event,
                AsrEvent::Activity {
                    speaking: false,
                    ..
                }
            ))
            .count(),
        1
    );
}

#[test]
#[ignore = "requires a locally recorded mono 16 kHz S16LE fixture"]
fn recorded_playback_reaches_the_production_audio_gate() {
    let path = std::env::var_os("CUETHREAD_TEST_PCM").expect("Set CUETHREAD_TEST_PCM");
    let pcm = std::fs::read(path)
        .unwrap()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|sample| i16::from_le_bytes([sample[0], sample[1]]))
        .collect::<Vec<_>>();
    let mut gate = SpeechGate::default();
    let mut segments = Vec::new();
    let mut wall_ms = 0;
    for frame in pcm.as_chunks::<{ FRAME_MS as usize * SAMPLES_PER_MS }>().0 {
        if gate.push(wall_ms, frame) == Frame::End {
            segments.push((gate.start_ms, wall_ms + FRAME_MS));
            gate.reset();
        } else if gate.open && gate.pending.len() >= UPDATE_MS as usize * SAMPLES_PER_MS {
            gate.pending.clear();
        }
        wall_ms += FRAME_MS;
    }
    if gate.open {
        segments.push((gate.start_ms, wall_ms));
    }
    assert!(wall_ms >= 5_000 && !segments.is_empty());
    assert!(
        segments
            .iter()
            .all(|(start, end)| end - start <= MAX_UTTERANCE_MS)
    );
    eprintln!("recorded {wall_ms} ms; active segments = {segments:?}");
}

#[test]
fn short_dip_requires_strong_system_audio_and_a_complete_sentence() {
    for (microphone, level, expected) in [
        (false, 3000, true),
        (false, 400, false),
        (true, 3000, false),
    ] {
        let mut gate = SpeechGate {
            microphone,
            ..Default::default()
        };
        let frame = vec![level; FRAME_MS as usize * SAMPLES_PER_MS];
        for t in (0..8000).step_by(80) {
            assert_ne!(gate.push(t, &frame), Frame::End);
        }
        let gap = vec![20; frame.len()];
        assert_eq!(gate.push(8000, &gap), Frame::Continuing);
        assert!(!gate.ends_clause(8080, "We agree."));
        assert_eq!(gate.push(8080, &gap), Frame::Continuing);
        assert_eq!(gate.ends_clause(8160, "We agree."), expected);
        for text in [
            "",
            "We agree",
            "We agree. But simplifying this would.",
            "We agreed to.",
            "We agree. Any questions?",
        ] {
            assert!(!gate.ends_clause(8160, text));
        }
    }
}

#[test]
fn a_pause_only_nudges_a_current_draft_and_does_not_close_the_gate() {
    let source = InputSource::System;
    for (through, behind, text, hints) in [
        (1_040, false, "We agree on the date.", 1),
        (1_040, false, "We agree on the", 0),
        (1_040, true, "We agree on the date.", 0),
        (1_000, false, "We agree on the date.", 0),
        (500, false, "We agree on the date.", 0),
    ] {
        let mut model = MockModel::default();
        let mut decoder = Decoder::new(source, 7);
        decoder.gate.open = true;
        decoder.gate.vad = None;
        decoder.gate.settings = GateSettings::default();
        decoder.speaking = true;
        decoder.draft.hypothesis = text.into();
        decoder.draft.preview_through_ms = through;
        decoder.behind = behind;
        let events = RefCell::new(Vec::new());
        for i in 0..5 {
            decoder
                .push(&mut model, 1_000 + i * FRAME_MS, &[0; 1280], &|event| {
                    assert!(matches!(
                        event,
                        AsrEvent::PreviewPause {
                            source: InputSource::System,
                            epoch: 7,
                            id: 1
                        }
                    ));
                    events.borrow_mut().push(i);
                    true
                })
                .unwrap();
        }
        assert_eq!(events.borrow().len(), hints);
        if hints != 0 {
            assert_eq!((events.borrow()[0] + 1) * FRAME_MS, PREVIEW_PAUSE_MS);
        }
        assert!(decoder.gate.open && decoder.speaking && model.appends.is_empty());
    }
}

#[test]
fn punctuation_on_a_stale_decode_cannot_split_the_current_clause() {
    for (through, expected_close) in [(6_000, false), (7_500, true), (8_000, true)] {
        let source = InputSource::System;
        let mut model = MockModel::default();
        model.streams[source.index()] = true;
        let mut decoder = Decoder::new(source, 1);
        decoder.gate.settings = GateSettings::default();
        decoder.gate.vad = None;
        decoder.gate.open = true;
        decoder.gate.recent_voice_level = 3_000.;
        decoder.gate.strong_until_ms = 12_000;
        decoder.draft.hypothesis = "We agree.".into();
        decoder.draft.preview_through_ms = through;
        for time in [8_000, 8_080] {
            decoder
                .push(&mut model, time, &[0; 1280], &|_| true)
                .unwrap();
        }
        assert_eq!(!decoder.gate.open, expected_close);
        assert_eq!(model.appends.len(), usize::from(expected_close));
    }
}

#[test]
fn korean_soft_pause_requires_current_sentence_evidence_on_system_audio() {
    let mut gate = SpeechGate {
        soft_gap_ms: 320,
        ..Default::default()
    };
    assert!(gate.korean_sentence_pause(5000, 4800, "언제 출발하나요?"));
    assert!(!gate.korean_sentence_pause(5000, 4400, "언제 출발하나요?"));
    assert!(!gate.korean_sentence_pause(5000, 4800, "계획을."));
    assert!(!gate.korean_sentence_pause(5000, 4800, "계획했어요."));
    assert!(!gate.korean_sentence_pause(5000, 4800, "언제 출발하나요"));
    assert!(!gate.korean_sentence_pause(5000, 4800, "Are you ready?"));
    gate.microphone = true;
    assert!(!gate.korean_sentence_pause(5000, 4800, "언제 출발하나요?"));
}

#[test]
fn a_quiet_question_handoff_is_scoped_and_does_not_create_artificial_silence() {
    for (english, source, behind, split) in [
        (true, InputSource::System, false, true),
        (false, InputSource::System, false, false),
        (true, InputSource::System, true, false),
        (true, InputSource::Microphone, false, false),
    ] {
        let mut model = MockModel {
            english,
            ..Default::default()
        };
        model.streams[source.index()] = true;
        let mut decoder = Decoder::new(source, 1);
        decoder.behind = behind;
        decoder.measure_decodes = true;
        decoder.gate.settings = GateSettings::default();
        decoder.gate.vad = None;
        decoder.gate.open = true;
        decoder.gate.recent_voice_level = 2_000.;
        decoder.gate.strong_until_ms = 12_000;
        decoder.draft.hypothesis = "설명해 주실 수 있나요?".into();
        decoder.draft.preview_through_ms = 4200;
        let quiet = RefCell::new(None);
        for time in [4000, 4080, 4160, 4240] {
            decoder
                .push(&mut model, time, &[135; 1280], &|event| {
                    if let AsrEvent::DecodeTiming {
                        trailing_quiet_ms, ..
                    } = event
                    {
                        *quiet.borrow_mut() = trailing_quiet_ms;
                    }
                    true
                })
                .unwrap();
        }
        assert_eq!(!decoder.gate.open, split);
        assert_eq!(*quiet.borrow(), split.then_some(0));
    }
}

#[test]
fn formal_sentence_needs_a_sustained_pause_and_recent_audio() {
    let mut gate = SpeechGate {
        formal_gap_ms: 480,
        ..Default::default()
    };
    assert!(gate.formal_pause(7000, 6800, 1));
    assert!(!gate.formal_pause(7000, 6300, 1));
    assert!(!gate.formal_pause(3500, 3400, 1));
    gate.formal_gap_ms = 320;
    assert!(!gate.formal_pause(7000, 6800, 1));
    assert!(!gate.formal_pause(7000, 6800, 2));
    assert!(!gate.formal_pause(9500, 9300, 1));
    assert!(gate.formal_pause(9500, 9300, 2));
    assert!(!gate.formal_pause(9500, 9100, 2));
    gate.formal_gap_ms = 480;
    gate.microphone = true;
    assert!(!gate.formal_pause(7000, 6800, 1));
    gate.reset();
    assert_eq!(gate.formal_gap_ms, 0);
}
