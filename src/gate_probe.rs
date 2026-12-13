//! Offline signal-level checks. No ASR, translations or transcripts are recorded.
use super::*;

fn detector(options: &str, microphone: bool) -> SpeechGate {
    SpeechGate {
        settings: GateSettings::parse(&format!("floor36,{options}")),
        microphone,
        ..Default::default()
    }
}

#[test]
fn gain_is_speech_only_and_bounded() {
    for (setting, expected) in [("gain6", 200), ("gain12", 398)] {
        let mut gate = detector(setting, false);
        let voice = [100; 1280];
        gate.push(0, &[20; 1280]);
        gate.push(80, &voice);
        assert_eq!(
            &gate.pending[1280..],
            &voice,
            "energy fallback must never boost"
        );
        gate.pending.truncate(1280);
        gate.append_frame(&voice, 100.0, true);
        gate.push(160, &[20; 1280]);
        assert_eq!(&gate.pending[..1280], &[20; 1280]);
        assert_eq!(&gate.pending[1280..2560], &[expected; 1280]);
        assert_eq!(&gate.pending[2560..], &[20; 1280]);
        let mut peak = voice;
        peak[0] = i16::MIN;
        gate.append_frame(&peak, 921.0, true);
        assert_eq!(&gate.pending[3840..], &peak);
        peak[0] = 20_000;
        gate.append_frame(&peak, 568.0, true);
        assert_eq!(gate.pending[5120], 31_000);
    }
}

#[test]
fn mic_filter_state_is_local_and_system_path_is_exact() {
    for option in ["hp70", "hp100"] {
        let mut system = detector(option, false);
        let mut mic = detector(option, true);
        for t in [0, 80] {
            system.push(t, &[1000; 1280]);
            mic.push(t, &[1000; 1280]);
        }
        mic.append_tail(&[1000; 37]);
        assert_eq!(system.pending, [1000; 2560]);
        assert_eq!(&mic.pending[1280..], &[0; 1317]);
    }
}

#[test]
fn shorter_frames_keep_absolute_times_and_early_split_waits_for_quiet() {
    let mut gate = detector("frame40,system240,pause400,early", false);
    for t in (0..400).step_by(40) {
        gate.push(t, &[0; 640]);
    }
    gate.push(400, &[100; 640]);
    assert_eq!(gate.start_ms, 160);
    for t in (440..10_160).step_by(40) {
        assert_eq!(gate.push(t, &[100; 640]), Frame::Continuing);
    }
    for t in (10_160..10_280).step_by(40) {
        assert_eq!(gate.push(t, &[0; 640]), Frame::Continuing);
    }
    assert_eq!(gate.push(10_280, &[0; 640]), Frame::End);
    assert_eq!(gate.pending.len(), (10_320 - 160) * 16);
    assert_eq!(gate.pause(), Duration::from_millis(400));
}
