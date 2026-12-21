use super::*;
use std::sync::mpsc;

type Event = (u64, Input, u64, Signal);

fn fixture() -> (Audio, mpsc::Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let audio = Audio::new(move |session, source, epoch, event| {
        tx.send((session, source, epoch, event)).unwrap()
    });
    (audio, rx)
}

fn reserve(audio: &Audio, id: Identity, source: Input, standby: bool) -> Option<Arc<Capture>> {
    let mut lane = audio.inputs[source as usize].lock().unwrap();
    audio.reserve(&mut lane, id, source, standby)
}

#[test]
fn system_capture_requires_the_exact_default_monitor_and_mic_rejects_it() {
    use Input::*;
    assert!(!matches_pulse_source(
        System,
        "device",
        "device.monitor",
        false,
        None
    ));
    assert!(!matches_pulse_source(
        System,
        "device",
        "other.monitor",
        true,
        Some("other")
    ));
    assert!(!matches_pulse_source(
        System,
        "device",
        "device.monitor",
        true,
        Some("other")
    ));
    assert!(matches_pulse_source(
        System,
        "device",
        "device.monitor",
        true,
        Some("device")
    ));
    assert!(!matches_pulse_source(
        Microphone,
        "device.monitor",
        "device.monitor",
        false,
        None
    ));
    assert!(!matches_pulse_source(
        Microphone,
        "device",
        "device",
        true,
        Some("output")
    ));
    assert!(matches_pulse_source(
        Microphone, "device", "device", false, None
    ));
}

#[test]
fn failure_routes_to_the_right_settings_target() {
    for source in [Input::System, Input::Microphone] {
        let Signal::Error { message, action } = source.error() else {
            panic!()
        };
        let mic = source == Input::Microphone;
        assert_eq!(
            action,
            if mic {
                "microphone_permissions"
            } else {
                "permissions"
            }
        );
        assert!(message.contains(if mic {
            "기본 입력 장치"
        } else {
            "기본 출력 장치"
        }));
        assert_eq!(message.contains("Windows"), mic && cfg!(windows));
    }
}

#[test]
fn multichannel_mix_clips_and_rejects_nonfinite_input() {
    assert_eq!(mono(&[1., -1.]), 0);
    assert_eq!(mono(&[1., 2.]), i16::MAX);
    assert_eq!(mono(&[-2., -2.]), i16::MIN);
    assert_eq!(mono(&[0.25, 0.75]), 16383);
    assert_eq!(mono(&[f32::NAN, 0.]), 0);
    assert_eq!(mono(&[f32::INFINITY, 0.]), 0);
}

#[test]
fn clocks_are_independent_and_frozen_tails_survive_late_callbacks() {
    let (audio, rx) = fixture();
    for (index, source) in [Input::System, Input::Microphone].into_iter().enumerate() {
        let capture = reserve(&audio, (3, 2), source, false).unwrap();
        assert_eq!(audio.captured_samples(3, source, 2), Some(0));
        for _ in 0..5 + index {
            capture.commit(0, &[1; BLOCK]);
        }
        assert_eq!(
            audio.captured_samples(3, source, 2),
            Some((BLOCK * (5 + index)) as i64)
        );
        assert_eq!(audio.captured_samples(2, source, 2), None);
        assert_eq!(audio.captured_samples(3, source, 1), None);
        audio.stop(3, source, 1);
        assert!(reserve(&audio, (3, 1), source, false).is_none());
        assert_eq!(audio.freeze(2, source, 2), 0);
        assert_eq!(audio.freeze(3, source, 2), 100 + index as i64 * 20);
        capture.commit(0, &[9; BLOCK]);
        assert_eq!(
            audio.read(3, source, 2, 0, 500),
            vec![1; BLOCK * (5 + index)]
        );
        assert!(audio.read(3, source, 3, 0, 500).is_empty());
        assert_eq!(
            rx.try_recv().unwrap(),
            (
                3,
                source,
                2,
                Signal::Pcm {
                    end_ms: 80,
                    peak: 1
                }
            )
        );
        assert!(rx.try_recv().is_err());
        audio.stop(3, source, 2);
        assert_eq!(audio.captured_samples(3, source, 2), None);
        assert!(reserve(&audio, (3, 2), source, false).is_none());
        assert!(audio.read(3, source, 2, 0, 500).is_empty());
    }
}

#[test]
fn ring_is_bounded_and_read_size_is_capped() {
    let (audio, _rx) = fixture();
    let source = Input::System;
    let capture = reserve(&audio, (1, 7), source, false).unwrap();
    for n in 0..3050 {
        capture.commit(0, &[n; BLOCK]);
    }
    assert_eq!(audio.freeze(1, source, 7), 61_000);
    assert!(audio.read(1, source, 7, 0, 50).is_empty());
    assert!(audio.read(1, source, 7, -1, 50).is_empty());
    assert_eq!(audio.read(1, source, 7, 1_000, 1_001), vec![50; 16]);
    assert_eq!(audio.read(1, source, 7, 1_000, 61_000).len(), 20_000 * 16);
    assert_eq!(audio.read(1, source, 7, 60_999, 62_000), vec![3049; 16]);
}

#[test]
fn standby_commits_only_current_press_and_reports_peak_of_that_press() {
    let (audio, rx) = fixture();
    let mic = Input::Microphone;
    assert!(reserve(&audio, (2, 4), Input::System, true).is_none());
    let capture = reserve(&audio, (2, 4), mic, true).unwrap();
    capture.commit(0, &[i16::MAX; BLOCK]);
    assert_eq!(audio.set_gate(1, 4, true), None);
    assert_eq!(audio.set_gate(2, 3, true), None);
    assert_eq!(audio.set_gate(2, 4, true), Some(0));
    capture.commit(1, &[i16::MAX; BLOCK]);
    assert_eq!(audio.set_gate(2, 4, false), Some(20));
    capture.commit(1, &[20; BLOCK]);
    capture.commit(2, &[20; BLOCK]);
    assert_eq!(audio.set_gate(2, 4, true), Some(20));
    capture.commit(1, &[20; BLOCK]);
    for _ in 0..3 {
        capture.commit(3, &[1; BLOCK]);
    }
    assert_eq!(audio.set_gate(2, 4, false), Some(80));
    assert_eq!(
        rx.try_recv().unwrap(),
        (
            2,
            mic,
            4,
            Signal::Pcm {
                end_ms: 80,
                peak: 1
            }
        )
    );
    assert_eq!(audio.freeze(2, mic, 4), 80);
    assert_eq!(audio.set_gate(2, 4, true), None);
    audio.stop(2, mic, 4);
    assert_eq!(audio.set_gate(2, 4, true), None);
    let live = reserve(&audio, (2, 5), mic, false).unwrap();
    assert_eq!(audio.set_gate(2, 5, true), None);
    for _ in 0..4 {
        live.commit(0, &[i16::MIN; BLOCK]);
    }
    assert_eq!(
        rx.try_recv().unwrap(),
        (
            2,
            mic,
            5,
            Signal::Pcm {
                end_ms: 80,
                peak: 32768
            }
        )
    );
}

struct Synthetic<'a> {
    audio: &'a Audio,
    flushes: u32,
    packets: u32,
}

impl Stream for Synthetic<'_> {
    fn check_device(&mut self) -> Result<(), ()> {
        Ok(())
    }
    fn flush(&mut self) -> Result<(), ()> {
        self.flushes += 1;
        Ok(())
    }
    fn packet(&mut self) -> Result<Option<Vec<i16>>, ()> {
        self.packets += 1;
        match self.packets {
            1 => {
                self.audio.set_gate(1, 2, true);
            } // Read began while closed.
            2 | 5 => {}                               // Packet straddles a press.
            3 => return Ok(Some(vec![4; BLOCK / 2])), // Uncommitted tail.
            4 => {
                assert_eq!(
                    self.audio.captured_samples(1, Input::Microphone, 2),
                    Some((BLOCK / 2) as i64)
                );
                self.audio.set_gate(1, 2, false);
                self.audio.set_gate(1, 2, true);
                assert_eq!(
                    self.audio.captured_samples(1, Input::Microphone, 2),
                    Some(0)
                );
            }
            6 | 7 => return Ok(Some(vec![7; BLOCK / 2])),
            _ => {
                self.audio.shutdown();
                return Ok(None);
            }
        }
        Ok(Some(vec![99; BLOCK]))
    }
}

#[test]
fn queue_flush_and_repress_clear_inflight_packets_and_half_blocks() {
    let (audio, rx) = fixture();
    let capture = reserve(&audio, (1, 2), Input::Microphone, true).unwrap();
    let mut stream = Synthetic {
        audio: &audio,
        flushes: 0,
        packets: 0,
    };
    capture.listen(&mut stream).unwrap();
    assert_eq!(stream.flushes, 2);
    assert_eq!(audio.read(1, Input::Microphone, 2, 0, 1000), vec![7; BLOCK]);
    assert_eq!(rx.try_recv().unwrap().3, Signal::Ready);
    assert!(matches!(rx.try_recv().unwrap().3, Signal::Progress(_)));
    assert!(rx.try_recv().is_err());
    assert_eq!(audio.set_gate(1, 2, true), None);
    assert!(reserve(&audio, (9, 8), Input::Microphone, true).is_none());
}

#[test]
fn replaced_device_cannot_publish_or_report_failure_for_new_epoch() {
    let (audio, rx) = fixture();
    let source = Input::Microphone;
    let old = reserve(&audio, (2, 8), source, false).unwrap();
    let current = reserve(&audio, (2, 9), source, false).unwrap();
    assert!(old.stopped());
    old.commit(0, &[16; BLOCK]);
    old.fail(source.error());
    assert!(rx.try_recv().is_err());
    current.fail(source.error());
    assert_eq!(rx.try_recv().unwrap(), (2, source, 9, source.error()));
    assert!(current.stopped());
}

#[test]
fn loopback_consent_includes_idle_prefix_and_packets_not_yet_returned() {
    let (audio, _rx) = fixture();
    let system = reserve(&audio, (1, 2), Input::System, false).unwrap();
    let mic = reserve(&audio, (1, 2), Input::Microphone, false).unwrap();
    let started = loopback::awake_ticks() - 10_000_000;
    system.start_loopback(started, 1280);
    for _ in 0..46 {
        system.commit(0, &[0; BLOCK]);
        mic.commit(0, &[1; BLOCK]);
    }
    // The device started 80 ms before Ready was processed. A packet at
    // 990 ms would pass the global 1001 ms barrier at its caption time.
    let ready = 80;
    let onset = ready + 990;
    assert!(onset > 1001);
    let through = audio.captured_samples(1, Input::System, 2).unwrap() / 16;
    assert!(through >= 1000 + 2 * 80);
    assert!(onset <= ready + through);
    assert_eq!(
        audio.captured_samples(1, Input::Microphone, 2),
        Some(920 * 16)
    );
    assert_eq!(audio.freeze(1, Input::System, 2), 920);
    assert_eq!(audio.captured_samples(1, Input::System, 2), Some(920 * 16));
}

#[test]
fn wasapi_live_and_cold_mic_consent_covers_pre_sleep_queue_and_partial_packet() {
    let (audio, _rx) = fixture();
    let mic = Input::Microphone;
    let capture = reserve(&audio, (1, 2), mic, false).unwrap();
    capture.start_microphone(1280);
    // A cold press can be awaiting Ready with the entire first buffer queued.
    assert_eq!(audio.captured_samples(1, mic, 2), Some(160 * 16));
    for _ in 0..46 {
        capture.commit(0, &[1; BLOCK]);
    }
    // At opt-in 920 ms is committed and the last 80 ms is still queued.
    // With Ready delayed 80 ms, speech at 960 ms appears at 1040 ms.
    let ready = 80;
    let onset = ready + 960;
    assert!(onset > 1001 && onset > ready + 920);
    let through = audio.captured_samples(1, mic, 2).unwrap() / 16;
    assert_eq!(through, 920 + 2 * 80);
    assert!(onset <= ready + through);
    capture.buffer.lock().unwrap().packet_end_samples = 930 * 16;
    assert_eq!(audio.captured_samples(1, mic, 2), Some((930 + 160) * 16));
    assert_eq!(audio.freeze(1, mic, 2), 920);
    assert_eq!(audio.captured_samples(1, mic, 2), Some(930 * 16));
    assert_eq!(audio.read(1, mic, 2, 0, 1200).len(), 920 * 16);
}

#[test]
fn wasapi_standby_headroom_applies_only_to_consent_during_an_open_press() {
    let (audio, _rx) = fixture();
    let mic = Input::Microphone;
    let capture = reserve(&audio, (1, 2), mic, true).unwrap();
    // Use a device capacity different from the requested 20 ms.
    capture.start_microphone(480);
    assert_eq!(audio.captured_samples(1, mic, 2), Some(0));
    assert_eq!(audio.set_gate(1, 2, true), Some(0));
    assert_eq!(audio.captured_samples(1, mic, 2), Some(2 * 480));
    capture.commit(1, &[7; BLOCK]);
    capture.buffer.lock().unwrap().packet_end_samples = 30 * 16;
    assert_eq!(audio.captured_samples(1, mic, 2), Some(30 * 16 + 2 * 480));
    assert_eq!(audio.set_gate(1, 2, false), Some(20));
    assert_eq!(audio.captured_samples(1, mic, 2), Some(20 * 16));
    assert_eq!(audio.set_gate(1, 2, true), Some(20));
    assert_eq!(audio.captured_samples(1, mic, 2), Some(20 * 16 + 2 * 480));
    assert_eq!(audio.freeze(1, mic, 2), 20);
    assert_eq!(audio.captured_samples(1, mic, 2), Some(20 * 16));
}
