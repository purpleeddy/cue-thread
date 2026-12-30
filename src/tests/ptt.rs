// Exercise the real pipeline on the event-loop thread without opening devices or workers.
use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicI64},
    mpsc::{self, Receiver},
};

const SYSTEM: InputSource = InputSource::System;

#[derive(Debug, PartialEq, Eq)]
enum Call {
    Start(InputSource, u64),
    Standby(u64),
    Gate(u64, bool),
    #[cfg(feature = "private-cli")]
    Cursor(InputSource, u64),
    Read(u64, i64, i64),
    Freeze(InputSource, u64),
    Stop(InputSource, u64),
}
use Call::*;

#[derive(Default)]
struct FakeCapture {
    calls: Mutex<Vec<Call>>,
    suspended_ms: AtomicU64,
    #[cfg(feature = "private-cli")]
    wait_for_timestamps: AtomicBool,
    end_ms: AtomicI64,
    gate_failed: AtomicBool,
}

impl FakeCapture {
    fn take(&self) -> Vec<Call> {
        std::mem::take(&mut self.calls.lock().unwrap())
    }

    fn commit(&self, end_ms: i64) {
        self.end_ms.store(end_ms, Ordering::Relaxed);
    }
}

impl Capture for FakeCapture {
    fn media_time(&self, now: Instant) -> Instant {
        now - Duration::from_millis(self.suspended_ms.load(Ordering::Relaxed))
    }

    fn start_audio(&self, _: u64, source: InputSource, epoch: u64) {
        if source == MIC {
            self.commit(0);
        }
        self.calls.lock().unwrap().push(Start(source, epoch));
    }

    fn start_standby(&self, _: u64, epoch: u64) -> bool {
        self.commit(0);
        self.calls.lock().unwrap().push(Standby(epoch));
        true
    }

    fn set_gate(&self, _: u64, epoch: u64, open: bool) -> Option<i64> {
        self.calls.lock().unwrap().push(Gate(epoch, open));
        (!self.gate_failed.load(Ordering::Relaxed)).then(|| self.end_ms.load(Ordering::Relaxed))
    }

    #[cfg(feature = "private-cli")]
    fn consent_cutoff(
        &self,
        session: u64,
        source: InputSource,
        epoch: u64,
        begin: bool,
    ) -> Option<i64> {
        assert_eq!(session, 1);
        self.calls.lock().unwrap().push(Cursor(source, epoch));
        if begin && self.wait_for_timestamps.load(Ordering::Relaxed) {
            return None;
        }
        Some(self.end_ms.load(Ordering::Relaxed) * 16)
    }

    fn read_audio(
        &self,
        _: u64,
        source: InputSource,
        epoch: u64,
        start: i64,
        end: i64,
    ) -> Vec<i16> {
        let available = if source == MIC {
            self.end_ms.load(Ordering::Relaxed)
        } else {
            160
        };
        assert!(0 <= start && start < end && end <= available);
        self.calls.lock().unwrap().push(Read(epoch, start, end));
        // A different value per hardware epoch and ms exposes cross-press contamination.
        (start..end)
            .flat_map(|ms| [epoch as i16 * 512 + ms as i16; 16])
            .collect()
    }

    fn freeze_audio(&self, _: u64, source: InputSource, epoch: u64) -> i64 {
        self.calls.lock().unwrap().push(Freeze(source, epoch));
        if source == MIC {
            self.end_ms.load(Ordering::Relaxed)
        } else {
            160
        }
    }

    fn stop_audio(&self, _: u64, source: InputSource, epoch: u64) {
        self.calls.lock().unwrap().push(Stop(source, epoch));
    }
}

fn asr(p: &mut Pipeline, event: AsrEvent, now: Instant) {
    p.handle(
        Event::Asr {
            session: p.session,
            event,
        },
        now,
        |_, _| unreachable!(),
    );
}

fn live(fast: bool, system: bool) -> (Pipeline, Arc<FakeCapture>, Receiver<AsrCommand>, Instant) {
    let start = Instant::now();
    let capture = Arc::new(FakeCapture::default());
    let (commands, jobs) = mpsc::channel();
    let mut p = Pipeline::new(
        Arc::default(),
        commands,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        capture.clone(),
    );
    if !system {
        p.toggle_input(SYSTEM, start);
    }
    p.set_microphone_mode(Mode::Hold, start);
    p.configure_ptt("F8".into(), fast);
    assert_eq!(p.ptt_view()["session"], 0);
    assert!(capture.take().is_empty());
    p.start(start, false);
    p.speaker_timeline = false;
    p.pcm_wakeups = false;
    assert!(matches!(
        jobs.try_recv(),
        Ok(AsrCommand::Warm { session: 1, .. })
    ));
    asr(&mut p, AsrEvent::Warm { whisper: false }, start);
    (p, capture, jobs, start)
}

fn enabled(jobs: &Receiver<AsrCommand>, expected: InputSource) -> (u64, Arc<AudioFeed>) {
    let AsrCommand::Enable {
        session: 1,
        source,
        epoch,
        feed,
    } = jobs.try_recv().unwrap()
    else {
        panic!("expected recognition to begin");
    };
    assert_eq!(source, expected);
    (epoch, feed)
}

fn finishing(jobs: &Receiver<AsrCommand>, expected: InputSource, id: u64) {
    assert!(
        matches!(jobs.try_recv(), Ok(AsrCommand::Finish {session: 1, source, epoch})
        if source == expected && epoch == id)
    );
}

fn drained(p: &mut Pipeline, source: InputSource, epoch: u64, end_ms: i64, now: Instant) {
    asr(
        p,
        AsrEvent::Drained {
            source,
            epoch,
            end_ms,
        },
        now,
    );
}

fn ready(p: &mut Pipeline, now: Instant) -> u64 {
    let epoch = p.ptt.device.as_ref().unwrap().epoch;
    assert!(p.handle_audio(MIC, epoch, AudioEvent::Ready, now, |_, _| unreachable!()));
    epoch
}

fn pcm(p: &mut Pipeline, epoch: u64, end_ms: i64, now: Instant) -> Option<u16> {
    let mut peak = None;
    p.handle_audio(
        MIC,
        epoch,
        AudioEvent::Pcm { end_ms, peak: 1234 },
        now,
        |source, value| {
            assert_eq!(source, MIC);
            peak = Some(value);
        },
    );
    peak
}

#[test]
fn resume_keeps_new_inputs_and_presses_on_the_audio_timeline() {
    let (mut p, capture, _jobs, start) = live(false, true);
    capture.suspended_ms.store(90_000, Ordering::Relaxed);
    let resumed = start + Duration::from_millis(90_450);
    let epoch = p.inputs[SYSTEM.index()].epoch;
    assert!(p.handle_audio(
        SYSTEM,
        epoch,
        AudioEvent::Ready,
        resumed,
        |_, _| unreachable!()
    ));
    assert_eq!(p.inputs[SYSTEM.index()].offset_ms, 450);
    let press = resumed + Duration::from_millis(120);
    p.hold_mic(1, true, Origin::Button, press);
    ready(&mut p, press);
    assert_eq!(p.inputs[INDEX].offset_ms, 570);
    assert_eq!(p.elapsed(press), 570);
    p.begin_finish(press);
    assert_eq!(p.elapsed(press + Duration::from_secs(1)), 570);
}

#[test]
fn shared_recognizer_failure_keeps_last_words_in_live_and_draining_inputs() {
    for draining in [false, true] {
        let (mut p, _, jobs, now) = live(false, true);
        let epoch = p.inputs[SYSTEM.index()].epoch;
        assert!(p.handle_audio(SYSTEM, epoch, AudioEvent::Ready, now, |_, _| unreachable!()));
        assert_eq!(enabled(&jobs, SYSTEM).0, epoch);
        asr(
            &mut p,
            AsrEvent::Transcript {
                source: SYSTEM,
                epoch,
                id: 1,
                start_ms: 0,
                end_ms: 160,
                is_final: true,
                text: "My name is".into(),
            },
            now,
        );
        if draining {
            p.toggle_input(SYSTEM, now);
            finishing(&jobs, SYSTEM, epoch);
        }
        assert!(p.captions.views().is_empty());
        asr(
            &mut p,
            AsrEvent::Error {
                source: None,
                epoch: 0,
                message: "model unavailable".into(),
            },
            now,
        );
        assert!(p.phase == Phase::Error && !p.has_drains());
        let rows = json!(p.captions.views());
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["english"], "My name is");
        assert_eq!(rows[0]["status"], "untranslated");
        assert_eq!(p.captions.archive().len(), 1);
    }
}

#[test]
fn confirmed_prefix_in_detached_input_survives_a_slow_asr_drain() {
    for finish_early in [true, false] {
        let (mut p, _, jobs, now) = live(false, true);
        let epoch = p.inputs[SYSTEM.index()].epoch;
        assert!(p.handle_audio(SYSTEM, epoch, AudioEvent::Ready, now, |_, _| unreachable!()));
        assert_eq!(enabled(&jobs, SYSTEM).0, epoch);
        asr(
            &mut p,
            AsrEvent::Transcript {
                source: SYSTEM,
                epoch,
                id: 1,
                start_ms: 0,
                end_ms: 160,
                is_final: true,
                text: "My name is".into(),
            },
            now,
        );
        p.toggle_input(SYSTEM, now);
        finishing(&jobs, SYSTEM, epoch);
        assert!(p.captions.views().is_empty());
        if !finish_early {
            p.pump(now + Duration::from_secs(2));
            assert_eq!(p.captions.views().len(), 1);
        }
        p.begin_finish(now + Duration::from_secs(3));
        assert!(p.phase == Phase::Finishing);
        p.pump(now + Duration::from_secs(3) + FINISH_TIMEOUT);
        assert!(p.phase == Phase::Stopped && p.stop_timed_out);
        assert!(!p.has_drains());
        let rows = json!(p.captions.views());
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["english"], "My name is");
        assert_eq!(rows[0]["status"], "untranslated");
    }
}

#[test]
fn ordinary_input_switches_preserve_tail_audio_and_late_withdrawals_per_source() {
    let (mut p, capture, jobs, now) = live(false, true);
    p.set_microphone_mode(Mode::Always, now);
    let first = p.inputs.each_ref().map(|lane| lane.epoch);
    let partial = |source, epoch| AsrEvent::Transcript {
        source,
        epoch,
        id: 1,
        start_ms: 0,
        end_ms: 120,
        is_final: false,
        text: "Unverified draft.".into(),
    };
    capture.take();
    for source in [SYSTEM, MIC] {
        let epoch = first[source.index()];
        assert!(p.handle_audio(source, epoch, AudioEvent::Ready, now, |_, _| unreachable!()));
        let (active, feed) = enabled(&jobs, source);
        assert_eq!(epoch, active);
        asr(&mut p, partial(source, epoch), now);
        capture.commit(160);
        p.toggle_input(source, now);
        assert!(!p.inputs[source.index()].enabled);
        assert_eq!(
            capture.take(),
            [
                Freeze(source, epoch),
                Read(epoch, 0, 160),
                Stop(source, epoch)
            ]
        );
        finishing(&jobs, source, epoch);
        p.toggle_input(source, now);
        let next = p.inputs[source.index()].epoch;
        assert!(next > epoch);
        assert_eq!(capture.take(), [Start(source, next)]);
        assert!(p.handle_audio(source, next, AudioEvent::Ready, now, |_, _| unreachable!()));
        assert!(jobs.try_recv().is_err());
        assert_eq!(
            feed.read(159, 160, || unreachable!()),
            [epoch as i16 * 512 + 159; 16]
        );
    }
    assert_eq!(p.captions.views().len(), 2);
    asr(
        &mut p,
        AsrEvent::Withdraw {
            source: SYSTEM,
            epoch: first[0],
            id: 1,
        },
        now,
    );
    drained(&mut p, SYSTEM, first[0], 160, now);
    assert_eq!(enabled(&jobs, SYSTEM).0, p.inputs[0].epoch);
    asr(&mut p, partial(SYSTEM, first[0]), now);
    assert_eq!(p.captions.views().len(), 1);
    asr(
        &mut p,
        AsrEvent::Transcript {
            source: MIC,
            epoch: first[1],
            id: 1,
            start_ms: 0,
            end_ms: 160,
            is_final: true,
            text: "Corrected result.".into(),
        },
        now,
    );
    drained(&mut p, MIC, first[1], 160, now);
    assert_eq!(enabled(&jobs, MIC).0, p.inputs[1].epoch);
    assert!(!p.has_drains());
    let views = json!(p.captions.views());
    assert_eq!(views.as_array().unwrap().len(), 1);
    assert_eq!(views[0]["english"], "Corrected result.");
}

#[test]
fn a_backend_without_muted_standby_never_falls_back_to_live_audio() {
    let now = Instant::now();
    let mut pipeline = Pipeline::new(
        Arc::default(),
        mpsc::channel().0,
        mpsc::channel().0,
        mpsc::sync_channel(1).0,
        Arc::new(crate::capture::Silent),
    );
    pipeline.set_microphone_mode(Mode::Hold, now);
    pipeline.configure_ptt("F8".into(), true);
    pipeline.start(now, false);
    assert!(pipeline.ptt.device.is_none());
    assert!(pipeline.inputs[INDEX].state == InputPhase::Error);
    assert!(pipeline.inputs[INDEX].feed.is_none());
}

#[test]
fn editing_releases_and_suspends_both_native_and_window_edges() {
    let (mut p, capture, jobs, now) = live(false, false);
    p.hold_mic(1, true, Origin::Native, now);
    let epoch = ready(&mut p, now);
    let (lane, _) = enabled(&jobs, MIC);
    capture.take();
    capture.commit(125);
    p.edit_ptt(true);
    assert_eq!(p.ptt_view()["session"], 0);
    assert_eq!(p.ptt_view()["held"], false);
    assert_eq!(
        capture.take(),
        [Freeze(MIC, epoch), Read(epoch, 0, 125), Stop(MIC, epoch)]
    );
    finishing(&jobs, MIC, lane);
    for origin in [Origin::Native, Origin::Window, Origin::Button] {
        p.hold_mic(1, true, origin, now);
    }
    assert!(capture.take().is_empty());
    p.edit_ptt(false);
    p.hold_mic(1, true, Origin::Window, now);
    assert_eq!(p.ptt_view()["session"], 1);
    assert_eq!(p.ptt.owner, Some(Origin::Window));
}

#[test]
fn cold_release_before_ready_cannot_restart_or_steal_a_new_press() {
    let (mut p, capture, jobs, now) = live(false, false);
    p.hold_mic(0, true, Origin::Native, now);
    assert!(capture.take().is_empty());
    p.hold_mic(1, true, Origin::Native, now);
    let old = p.ptt.device.as_ref().unwrap().epoch;
    p.hold_mic(1, true, Origin::Native, now);
    p.hold_mic(1, true, Origin::Button, now);
    p.hold_mic(1, false, Origin::Button, now);
    p.hold_mic(2, false, Origin::Native, now);
    assert_eq!(p.ptt.owner, Some(Origin::Native));
    assert_eq!(capture.take(), [Start(MIC, old)]);
    p.hold_mic(1, false, Origin::Native, now);
    assert_eq!(capture.take(), [Stop(MIC, old)]);
    p.hold_mic(1, true, Origin::Window, now);
    p.handle(
        Event::Audio {
            session: 0,
            source: MIC,
            epoch: p.ptt.device.as_ref().unwrap().epoch,
            event: AudioEvent::Ready,
        },
        now,
        |_, _| unreachable!(),
    );
    assert!(!p.handle_audio(MIC, old, AudioEvent::Ready, now, |_, _| unreachable!()));
    assert_eq!(pcm(&mut p, old, 80, now), None);
    assert!(p.inputs[INDEX].feed.is_none());
    assert!(jobs.try_recv().is_err());
    let current = ready(&mut p, now);
    assert_ne!(current, old);
    assert_eq!(capture.take(), [Start(MIC, current)]);
    assert_ne!(enabled(&jobs, MIC).0, current);
}

#[test]
#[cfg(feature = "private-cli")]
fn consent_tracks_the_physical_press_through_drain_without_affecting_a_repress() {
    for (fast, wait) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut p, capture, jobs, now) = live(fast, false);
        capture.wait_for_timestamps.store(wait, Ordering::Relaxed);
        let previous = if fast {
            let device = ready(&mut p, now);
            p.hold_mic(1, true, Origin::Button, now);
            let (first, _) = enabled(&jobs, MIC);
            capture.commit(101);
            p.hold_mic(1, false, Origin::Button, now);
            finishing(&jobs, MIC, first);
            drained(&mut p, MIC, first, 101, now);
            assert_eq!(p.ptt.device.as_ref().unwrap().epoch, device);
            101
        } else {
            0
        };
        p.hold_mic(1, true, Origin::Button, now);
        let hardware = p.ptt.device.as_ref().unwrap().epoch;
        capture.take();
        capture.commit(previous + 67);
        p.exclude_buffered_audio();
        assert_eq!(capture.take(), [Cursor(MIC, hardware)]);
        if !fast {
            ready(&mut p, now + Duration::from_secs(2));
        }
        let (press, feed) = enabled(&jobs, MIC);
        assert_ne!(hardware, press);
        assert_eq!(feed.end(), 0);
        assert_eq!(
            p.inputs[INDEX].consent,
            if wait {
                AudioConsent::Device { minimum_ms: 0 }
            } else {
                AudioConsent::Through(67)
            }
        );
        capture.commit(previous + 210);
        p.hold_mic(1, false, Origin::Button, now);
        finishing(&jobs, MIC, press);
        assert_eq!(feed.end(), 210);
        let frozen = AudioConsent::Through(if wait { 210 } else { 67 });
        assert_eq!(p.drains[INDEX][0].consent, frozen);
        p.hold_mic(1, true, Origin::Button, now);
        if !fast {
            ready(&mut p, now);
        }
        assert_eq!(p.inputs[INDEX].consent, AudioConsent::Unrestricted);
        capture.commit(previous + 360);
        assert_eq!(p.drains[INDEX][0].consent, frozen);
        assert_ne!(p.inputs[INDEX].epoch, press);
    }
}

#[test]
fn audio_wakes_follow_each_press_across_a_pending_drain() {
    for fast in [false, true] {
        let (mut p, capture, jobs, now) = live(fast, false);
        p.pcm_wakeups = true;
        p.hold_mic(1, true, Origin::Button, now);
        let device = ready(&mut p, now);
        let (first, a) = enabled(&jobs, MIC);
        capture.commit(80);
        pcm(&mut p, device, 80, now);
        assert!(matches!(jobs.try_recv(), Ok(AsrCommand::AudioReady(f)) if Arc::ptr_eq(&a, &f)));
        p.hold_mic(1, false, Origin::Button, now);
        finishing(&jobs, MIC, first);

        p.hold_mic(1, true, Origin::Button, now);
        let second_device = if fast { device } else { ready(&mut p, now) };
        let offset = if fast { 80 } else { 0 };
        capture.commit(offset + 80);
        pcm(&mut p, second_device, offset + 80, now);
        assert!(jobs.try_recv().is_err());
        drained(&mut p, MIC, first, 80, now);
        let (second, b) = enabled(&jobs, MIC);
        assert_ne!(first, second);
        assert_eq!(b.end(), 80);
        capture.commit(offset + 160);
        pcm(&mut p, second_device, offset + 160, now);
        assert!(matches!(jobs.try_recv(), Ok(AsrCommand::AudioReady(f)) if Arc::ptr_eq(&b, &f)));
        assert_eq!(a.end(), 80);
        assert_eq!(b.end(), 160);
    }
}

#[test]
fn cold_repress_preserves_the_tail_and_drains_transcripts_in_order() {
    let (mut p, capture, jobs, start) = live(false, false);
    let at = |ms| start + Duration::from_millis(ms);
    p.hold_mic(1, true, Origin::Native, at(10));
    let first = ready(&mut p, at(20));
    let (a, feed) = enabled(&jobs, MIC);
    capture.commit(80);
    assert_eq!(pcm(&mut p, first, 80, at(100)), Some(1234));
    capture.commit(103);
    p.hold_mic(1, false, Origin::Native, at(123));
    finishing(&jobs, MIC, a);
    assert_eq!(
        capture.take(),
        [
            Start(MIC, first),
            Read(first, 0, 80),
            Freeze(MIC, first),
            Read(first, 80, 103),
            Stop(MIC, first),
        ]
    );

    p.hold_mic(1, true, Origin::Button, at(135));
    let second = ready(&mut p, at(150));
    let b = p.inputs[INDEX].epoch;
    capture.commit(91);
    p.hold_mic(1, false, Origin::Button, at(241));
    assert_eq!(p.drains[INDEX].len(), 2);
    assert!(jobs.try_recv().is_err());
    assert_eq!(feed.end(), 103);
    assert_eq!(
        feed.read(102, 103, || unreachable!()),
        [first as i16 * 512 + 102; 16]
    );
    assert_ne!(a, b);
    drained(&mut p, MIC, b, 91, at(242));
    assert!(jobs.try_recv().is_err());
    let sentence = |epoch, text: &str| AsrEvent::Transcript {
        source: MIC,
        epoch,
        id: 1,
        start_ms: 0,
        end_ms: 90,
        is_final: true,
        text: text.into(),
    };
    asr(&mut p, sentence(a, "The first choice is"), at(245));
    drained(&mut p, MIC, a, 103, at(246));
    let (next, feed) = enabled(&jobs, MIC);
    assert_eq!(next, b);
    assert_eq!(feed.end(), 91);
    assert_eq!(
        feed.read(0, 1, || unreachable!()),
        [second as i16 * 512; 16]
    );
    finishing(&jobs, MIC, b);
    asr(&mut p, sentence(a, "Ignore this stale result."), at(247));
    asr(&mut p, sentence(b, "The second choice is blue."), at(248));
    drained(&mut p, MIC, b, 91, at(249));
    let views = json!(p.captions.views());
    assert_eq!(views.as_array().unwrap().len(), 2);
    assert_eq!(views[0]["english"], "The first choice is");
    assert_eq!(views[0]["at_ms"], 20);
    assert_eq!(views[1]["at_ms"], 150);
    assert_eq!(views[1]["english"], "The second choice is blue.");
    assert!(jobs.try_recv().is_err() && p.drains[INDEX].is_empty());
}

#[test]
fn standby_never_collects_idle_audio_or_replays_the_previous_meter() {
    let (mut p, capture, jobs, now) = live(true, false);
    p.hold_mic(1, true, Origin::Button, now);
    p.hold_mic(1, false, Origin::Button, now);
    let device = ready(&mut p, now);
    assert_eq!(capture.take(), [Standby(device)]);
    assert_eq!(pcm(&mut p, device, 80, now), None);
    assert!(jobs.try_recv().is_err() && p.inputs[INDEX].feed.is_none());
    assert!(capture.take().is_empty());

    p.hold_mic(1, true, Origin::Window, now);
    let (first, feed) = enabled(&jobs, MIC);
    capture.commit(101);
    assert_eq!(pcm(&mut p, device, 80, now), Some(1234));
    p.hold_mic(1, false, Origin::Window, now);
    assert_eq!(feed.end(), 101);
    finishing(&jobs, MIC, first);
    assert_eq!(
        capture.take(),
        [
            Gate(device, true),
            Read(device, 0, 80),
            Gate(device, false),
            Read(device, 80, 101),
        ]
    );
    drained(&mut p, MIC, first, 101, now);
    assert_eq!(pcm(&mut p, device, 101, now), None);
    let later = now + PCM_TIMEOUT;
    p.pump(later);
    assert!(p.inputs[INDEX].last_pcm.is_none());
    assert!(capture.take().is_empty());

    p.hold_mic(1, true, Origin::Native, later);
    let (second, feed) = enabled(&jobs, MIC);
    assert_ne!(first, second);
    for end in [80, 101] {
        assert_eq!(
            pcm(&mut p, device, end, later + Duration::from_millis(5)),
            None
        );
    }
    assert_eq!(p.inputs[INDEX].last_pcm, Some(later));
    assert_eq!(capture.take(), [Gate(device, true)]);
    capture.commit(181);
    assert_eq!(
        pcm(&mut p, device, 181, later + Duration::from_millis(80)),
        Some(1234)
    );
    assert_eq!(capture.take(), [Read(device, 101, 181)]);
    assert_eq!(feed.end(), 80);
    assert_eq!(
        feed.read(0, 1, || unreachable!()),
        [device as i16 * 512 + 101; 16]
    );
}

#[test]
fn changing_the_binding_releases_the_owner_and_a_failed_gate_needs_explicit_retry() {
    let (mut p, capture, jobs, now) = live(true, false);
    let device = ready(&mut p, now);
    p.ptt
        .shortcut("F8".into(), Scope::Global, "F8".into(), String::new());
    p.hold_mic(1, true, Origin::Native, now);
    let (epoch, _) = enabled(&jobs, MIC);
    p.configure_ptt("F01".into(), false);
    p.configure_ptt("F8".into(), true);
    assert_eq!(p.ptt_view()["scope"], "global");
    assert_eq!(p.ptt.owner, Some(Origin::Native));
    p.configure_ptt("Shift+F8".into(), false);
    assert_eq!(
        capture.take(),
        [
            Standby(device),
            Gate(device, true),
            Gate(device, false),
            Stop(MIC, device)
        ]
    );
    finishing(&jobs, MIC, epoch);
    drained(&mut p, MIC, epoch, 0, now);
    p.ptt
        .shortcut("F8".into(), Scope::Global, "stale".into(), String::new());
    assert_eq!(p.ptt_view()["scope"], "window");
    assert_eq!(p.ptt_view()["label"], "");
    assert_eq!(p.ptt.owner, None);

    p.configure_ptt("Shift+F8".into(), true);
    let failed = ready(&mut p, now);
    capture.gate_failed.store(true, Ordering::Relaxed);
    p.hold_mic(1, true, Origin::Button, now);
    assert!(p.inputs[INDEX].state == InputPhase::Error);
    assert!(
        p.inputs[INDEX]
            .issue
            .as_ref()
            .unwrap()
            .1
            .contains("마이크 버튼")
    );
    assert_eq!(p.ptt.owner, None);
    p.hold_mic(1, true, Origin::Button, now);
    assert_eq!(
        capture.take(),
        [Standby(failed), Gate(failed, true), Stop(MIC, failed)]
    );
    capture.gate_failed.store(false, Ordering::Relaxed);
    p.retry_input(MIC);
    p.retry_input(MIC);
    let recovered = ready(&mut p, now);
    assert_ne!(recovered, failed);
    assert_eq!(capture.take(), [Standby(recovered)]);
    assert!(jobs.try_recv().is_err());
}

#[test]
fn always_on_waits_for_the_last_press_even_if_stop_arrives_during_handoff() {
    let (mut p, capture, jobs, now) = live(false, false);
    p.hold_mic(1, true, Origin::Window, now);
    let cold = ready(&mut p, now);
    let (press, _) = enabled(&jobs, MIC);
    capture.commit(55);
    p.set_microphone_mode(Mode::Always, now);
    finishing(&jobs, MIC, press);
    let continuous = p.inputs[INDEX].epoch;
    assert!(p.handle_audio(
        MIC,
        continuous,
        AudioEvent::Ready,
        now,
        |_, _| unreachable!()
    ));
    assert_eq!(p.microphone_mode(), Mode::Always);
    assert!(p.ptt.device.is_none() && p.ptt.owner.is_none());
    assert_ne!(cold, continuous);
    p.hold_mic(1, true, Origin::Native, now);
    assert_eq!(p.ptt.owner, None);
    p.begin_finish(now);
    assert!(jobs.try_recv().is_err());
    drained(&mut p, MIC, press, 55, now);
    assert_eq!(enabled(&jobs, MIC).0, continuous);
    finishing(&jobs, MIC, continuous);
    p.pump(now);
    assert!(p.phase == Phase::Finishing);
    drained(&mut p, MIC, continuous, 0, now);
    p.pump(now);
    assert!(p.phase == Phase::Stopped && !p.stop_timed_out);
}

#[test]
fn pending_press_limit_refuses_new_capture_until_the_oldest_finishes() {
    let (mut p, capture, jobs, now) = live(true, false);
    let device = ready(&mut p, now);
    for n in 1..=drain::MAX_DRAINS {
        p.hold_mic(1, true, Origin::Button, now);
        capture.commit(n as i64 * 80);
        p.hold_mic(1, false, Origin::Button, now);
    }
    let (first, _) = enabled(&jobs, MIC);
    finishing(&jobs, MIC, first);
    assert!(jobs.try_recv().is_err());
    capture.take();
    p.hold_mic(1, true, Origin::Button, now);
    assert!(capture.take().is_empty());
    assert!(p.ptt.owner.is_none() && p.ptt.notice.contains("단축키나 마이크 버튼"));
    drained(&mut p, MIC, first, 80, now);
    p.hold_mic(1, true, Origin::Button, now);
    assert_eq!(capture.take(), [Gate(device, true)]);
    assert!(p.ptt.notice.is_empty());
}

#[test]
fn a_late_final_gets_translation_time_but_drafts_and_retries_cannot_extend_it() {
    for (confirmed, completed) in [(false, false), (true, true), (true, false)] {
        let (mut p, _, jobs, now) = live(false, true);
        let epoch = p.inputs[SYSTEM.index()].epoch;
        assert!(p.handle_audio(SYSTEM, epoch, AudioEvent::Ready, now, |_, _| unreachable!()));
        enabled(&jobs, SYSTEM);
        p.begin_finish(now);
        finishing(&jobs, SYSTEM, epoch);
        let deadline = now + FINISH_TIMEOUT;
        let late = deadline - Duration::from_millis(500);
        let piece = |id, confirmed| Piece {
            id: (epoch << 32) | id,
            start_ms: 0,
            end_ms: 160,
            finality: crate::sentences::Finality::from_asr(confirmed),
            text: "The meeting is over.".into(),
        };
        p.add_caption(SYSTEM, piece(1, confirmed), late);
        if completed {
            // A stalled ASR drain must not inherit extra time from a finished line.
            let work = p.captions.next_translation(late).unwrap();
            p.captions
                .translated(&work, Ok("회의가 끝났습니다.".into()));
            assert_eq!(p.captions.evaluation_pending().0, 0);
        }
        p.pump(deadline);
        if confirmed && !completed {
            assert!(p.phase == Phase::Finishing);
            p.add_caption(SYSTEM, piece(2, true), deadline + Duration::from_secs(1));
            p.pump(late + FINAL_TRANSLATION_GRACE);
        }
        assert!(p.phase == Phase::Stopped && p.stop_timed_out);
        assert_eq!(p.final_translation_deadline, None);
    }
}

#[test]
fn finishing_waits_for_each_source_and_stops_each_physical_device_once() {
    let (mut p, capture, jobs, now) = live(true, true);
    let system = p.inputs[SYSTEM.index()].epoch;
    assert!(p.handle_audio(
        SYSTEM,
        system,
        AudioEvent::Ready,
        now,
        |_, _| unreachable!()
    ));
    let (source_epoch, system_feed) = enabled(&jobs, SYSTEM);
    assert_eq!(system, source_epoch);
    let device = ready(&mut p, now);
    p.hold_mic(1, true, Origin::Native, now);
    let (press, feed) = enabled(&jobs, MIC);
    assert_eq!(
        capture.take(),
        [Start(SYSTEM, system), Standby(device), Gate(device, true)]
    );
    p.handle_audio(
        SYSTEM,
        system,
        AudioEvent::Pcm {
            end_ms: 80,
            peak: 0,
        },
        now,
        |_, _| unreachable!(),
    );
    capture.commit(64);
    p.begin_finish(now);
    assert!(p.phase == Phase::Finishing);
    assert_eq!(p.ptt_view()["session"], 0);
    assert_eq!(feed.end(), 64);
    assert_eq!(system_feed.end(), 160);
    assert_eq!(
        capture.take(),
        [
            Gate(device, false),
            Read(device, 0, 64),
            Stop(MIC, device),
            Freeze(SYSTEM, system),
        ]
    );
    finishing(&jobs, MIC, press);
    finishing(&jobs, SYSTEM, system);
    p.hold_mic(1, true, Origin::Native, now);
    drained(&mut p, SYSTEM, system, 160, now);
    p.pump(now);
    assert!(p.phase == Phase::Finishing);
    drained(&mut p, MIC, press, 64, now);
    p.pump(now);
    assert!(p.phase == Phase::Stopped && !p.stop_timed_out);
    assert_eq!(capture.take(), [Stop(SYSTEM, system)]);
    assert_eq!(p.active.load(Ordering::Acquire), 0);
}

#[test]
fn cancelling_an_open_press_never_stops_a_logical_epoch_as_hardware() {
    for fast in [false, true] {
        let (mut p, capture, _, now) = live(fast, false);
        p.ptt
            .shortcut("F8".into(), Scope::Global, "F8".into(), String::new());
        p.hold_mic(1, true, Origin::Native, now);
        let physical = ready(&mut p, now);
        assert_ne!(physical, p.inputs[INDEX].epoch);
        capture.take();
        p.reset(now);
        assert_eq!(capture.take(), [Stop(MIC, physical)]);
        assert_eq!(p.ptt.owner, None);
        assert!(p.ptt.device.is_none() && p.drains[INDEX].is_empty());
        assert_eq!(p.ptt_view()["session"], 0);
        // The native host deduplicates identical shortcut reports across sessions.
        p.start(now, false);
        assert_eq!(p.ptt_view()["session"], 2);
        assert_eq!(p.ptt_view()["scope"], "global");
        p.hold_mic(1, true, Origin::Native, now);
        assert_eq!(p.ptt.owner, None);
    }
}

#[test]
fn only_platform_keys_and_preferences_survive_a_restart() {
    let mac = cfg!(target_os = "macos");
    assert_eq!(
        Preferences::default().key,
        if mac { "AltRight" } else { "F8" }
    );
    for key in ["AltRight", "MetaRight", "ControlRight"] {
        assert_eq!(valid_key(key), mac);
    }
    for n in 1..=20 {
        for prefix in ["", "Shift+"] {
            assert_eq!(valid_key(&format!("{prefix}F{n}")), mac || n != 12);
        }
    }
    for bad in [
        "",
        "F0",
        "F01",
        "F+1",
        "F21",
        "Shift+Shift+F8",
        "AltLeft",
        "A",
    ] {
        assert!(!valid_key(bad));
    }

    let root = std::env::temp_dir().join(format!(
        "cue-ptt-{}",
        crate::session_store::Draft::start().id
    ));
    let (mut p, _, _, now) = live(false, false);
    p.ptt.load(Some(root.clone()));
    p.configure_ptt("Shift+F8".into(), true);
    p.set_microphone_mode(Mode::Off, now);
    let file = root.join("microphone.json");
    assert_eq!(
        crate::inventory::read_json(&file),
        json!({"key":"Shift+F8","fast":true,"hold":true})
    );
    let mut restored = Controller::default();
    restored.load(Some(root.clone()));
    assert!(restored.prefs.fast && restored.prefs.hold);
    assert_eq!(restored.prefs.key, "Shift+F8");
    assert!(restored.device.is_none() && restored.owner.is_none());
    std::fs::write(&file, r#"{"key":"Space","fast":true,"hold":true}"#).unwrap();
    let mut invalid = Controller::default();
    invalid.load(Some(root.clone()));
    assert!(!invalid.prefs.fast && !invalid.prefs.hold);
    std::fs::remove_dir_all(root).unwrap();
}
