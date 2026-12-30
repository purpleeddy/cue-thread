// Compile with native/*.swift, using Swift 5 on arm64-apple-macosx26.0.
// Synthetic taps only. No hardware is started and no OS permissions are requested.
import AVFoundation
import AppKit
import Carbon.HIToolbox
import IOKit.hidsystem

private func testCPUReadings() {
  func reading(_ counters: [integer_t], cores: Int = 2) -> CTCPUTicks? {
    counters.withUnsafeBufferPointer { CTCPUTicks(counters: $0, cores: cores) }
  }
  // User, system, idle and nice ticks per core.
  let base = reading([10, 20, 30, 40, 0, 0, 0, 0])!
  precondition(reading([0, 1, 2, 3]) == nil)
  precondition(reading([], cores: 0) == nil)
  precondition(base.load(since: base) == nil)
  precondition(reading([10, 20, 60, 40], cores: 1)!.load(since: base) == nil)
  precondition(reading([10, 20, 29, 40, 4, 0, 0, 0])!.load(since: base) == nil)
  precondition(reading([10, 20, 45, 40, 0, 0, 5, 0])!.load(since: base) == 0)
  precondition(reading([11, 21, 30, 41, 2, 0, 15, 0])!.load(since: base) == 0.25)
  precondition(reading([11, 21, 30, 41, 2, 0, 0, 0])!.load(since: base) == 1)
  let high = reading([.max, 0, 0, 0], cores: 1)!
  precondition(reading([.min, 0, 1, 0], cores: 1)!.load(since: high) == 0.5)
}

private func testBridge() {
  let model = "antigravity:gemini-4-neon"
  let valid: [[String: Any]] = [
    ["type": "install_models", "id": "light", "include_speaker": true],
    ["type": "install_models", "id": "light", "include_speaker": false],
    ["type": "set_speaker_labels", "enabled": false],
    ["type": "set_speaker_labels", "enabled": true],
    ["type": "set_microphone_mode", "mode": "hold"],
    ["type": "set_ptt", "key": "Shift+F8", "fast": true],
    ["type": "select_translation", "id": "codex:abc-2.0_5/latest+beta", "confirmed": false],
    ["type": "select_translation", "id": "codex:abc", "confirmed": true, "consent_version": 0],
    ["type": "pin_translation", "id": String(repeating: "x", count: 160)],
    ["type": "pin_translation", "id": model],
    [
      "type": "select_translation", "id": model, "confirmed": true, "effort": "xhigh",
      "automatic": false, "consent_version": 2,
    ],
    [
      "type": "review_translation", "id": model, "caption": String(UInt64.max), "version": "2",
      "confirmed": true,
    ],
  ]
  for payload in valid {
    var input = payload
    input["path"] = "/ignored"
    guard case .request(let output) = CueMeetingCommand(input) else { fatalError("command") }
    precondition(NSDictionary(dictionary: output).isEqual(to: payload))
  }
  let invalid: [[String: Any]] = [
    ["type": "install_models", "id": "light", "include_speaker": 1],
    ["type": "install_models", "id": "light", "include_speaker": NSNull()],
    ["type": "set_speaker_labels"],
    ["type": "set_speaker_labels", "enabled": "true"],
    ["type": "set_speaker_labels", "enabled": 0],
    ["type": "ptt_shortcut", "key": "AltRight", "scope": "global"],
    ["type": "ptt_held", "origin": "native", "held": true, "session": 1],
    ["type": "ptt_held", "origin": "window", "held": 1, "session": 1],
    ["type": "ptt_held", "origin": "button", "held": true, "session": true],
    ["type": "ptt_held", "origin": "button", "held": true, "session": 1.5],
    ["type": "ptt_held", "origin": "window", "held": false, "session": 0],
    ["type": "set_ptt", "fast": false, "key": "AltLeft"],
    ["type": "set_ptt", "fast": 0, "key": "AltRight"],
    ["type": "set_microphone_mode", "mode": "toggle"],
    ["type": "select_translation", "id": "abc"],
    ["type": "select_translation", "id": "abc", "confirmed": true, "consent_version": true],
    ["type": "pin_translation", "id": "a b"],
    ["type": "pin_translation", "id": "a\n"],
    ["type": "pin_translation", "id": String(repeating: "x", count: 161)],
    ["type": "select_translation", "id": "a", "confirmed": true, "automatic": 1],
    ["type": "select_translation", "id": "a", "confirmed": true, "effort": "low\n"],
    ["type": "review_translation", "id": "a", "caption": "-1", "version": "1", "confirmed": true],
    ["type": "review_translation", "id": "a", "caption": "2", "version": "1", "confirmed": 1],
    ["type": "review_translation", "id": "a", "caption": "2", "confirmed": true],
    ["type": "review_translation", "id": "a", "caption": "2", "version": "４", "confirmed": true],
  ]
  for payload in invalid { precondition(CueMeetingCommand(payload) == nil) }
  guard case .permission = CueMeetingCommand(["type": "ptt_permission"]),
    case .hold(1, "button", true) = CueMeetingCommand([
      "type": "ptt_held", "session": 1, "origin": "button", "held": true,
    ])
  else { fatalError("local command") }
}

private func testTranslationProviders() {
  let action = "connect_translation"
  var valid: [[String: Any]] = [["type": "refresh_translation_providers"]]
  for provider in ["codex", "claude", "antigravity"] {
    for enabled in [true, false] {
      valid.append(["type": action, "provider": provider, "enabled": enabled])
    }
  }
  for expected in valid {
    let extra: [String: Any] = [
      "provider": "ignored", "enabled": 1, "path": "/ignored", "text": "x",
    ]
    let input = expected.merging(extra) { first, _ in first }
    guard case .request(let output) = CueMeetingCommand(input) else { fatalError("provider") }
    precondition(NSDictionary(dictionary: output).isEqual(to: expected))
  }
  let invalid: [Any] = [
    "gemini", "cursor", "agy", "Grok Bot", "Antigravity", "antigravity\n", "", NSNull(), 1,
  ]
  for provider in invalid {
    precondition(CueMeetingCommand(["type": action, "provider": provider, "enabled": true]) == nil)
  }
  let base = ["type": action, "provider": "antigravity"]
  precondition(CueMeetingCommand(base) == nil)
  precondition(CueMeetingCommand(["type": action, "enabled": true]) == nil)
  let malformed: [Any] = [0, 1, "true", "false", NSNull(), [true]]
  for enabled in malformed {
    precondition(
      CueMeetingCommand(["type": action, "provider": "antigravity", "enabled": enabled]) == nil)
  }
}

private func testModelActions() {
  let token = String(repeating: "0123456789abcdef", count: 4)
  let badTokens: [Any] = [
    NSNull(), 1, true, [token], "", String(token.dropLast()), token + "0", token + "\n",
    token.uppercased(), String(repeating: "x", count: 64),
  ]
  let keys = (0..<65).map { String(format: "model_%02d", $0) }
  let badKeys: [Any] = [
    NSNull(), "speaker", [], keys, ["a", 1], ["a", "a"], ["b", "a"], [""], ["1key"],
    ["A"], ["한글"], ["../file"], ["a", "b/file"], ["a\n"], [String(repeating: "x", count: 65)],
  ]
  for action in ["preview_model_removal", "remove_model_components"] {
    var expected: [String: Any] = ["type": action]
    if action == "remove_model_components" {
      precondition(CueMeetingCommand(["type": action, "keys": ["speaker"]]) == nil)
      for invalid in badTokens {
        precondition(CueMeetingCommand(["type": action, "keys": ["speaker"], "token": invalid]) == nil)
      }
      expected["token"] = token
    }
    precondition(CueMeetingCommand(expected) == nil)
    for invalid in badKeys {
      expected["keys"] = invalid
      precondition(CueMeetingCommand(expected) == nil)
    }
    for valid in [
      ["speaker"], ["a", "a-", "a0", "a_", "future_v2-3", String(repeating: "x", count: 64)],
      Array(keys.prefix(64)),
    ] {
      expected["keys"] = valid
      let extra = ["token": token, "id": "speaker", "path": "/ignored"]
      for input in [expected, expected.merging(extra) { $1 }] {
        guard case .request(let request) = CueMeetingCommand(input) else { fatalError(action) }
        precondition(NSDictionary(dictionary: request).isEqual(to: expected))
      }
    }
  }
  guard case .request(let quick) = CueMeetingCommand([
    "type": "select_translation", "id": "local:hy18q4", "confirmed": true, "warning_token": token,
  ]) else { fatalError("local switch") }
  precondition(quick["warning_token"] as? String == token)
  for invalid in badTokens {
    precondition(
      CueMeetingCommand([
        "type": "select_translation", "id": "local:hy18q4", "confirmed": true,
        "warning_token": invalid,
      ]) == nil)
    precondition(
      CueMeetingCommand(["type": "activate_profile", "id": "light", "warning_token": invalid]) == nil)
  }
  for action in ["activate_profile", "install_models", "benchmark_models", "trial_models"] {
    let input = ["type": action, "id": "light", "warning_token": token]
    guard case .request(let request) = CueMeetingCommand(input) else { fatalError(action) }
    precondition(request["warning_token"] as? String == (action == "activate_profile" ? token : nil))
  }
  for action in ["remove_profile", "remove_current_profile", "clear_models", "clear_partials", "dismiss_pending"] {
    let base = ["type": action, "id": "speaker"]
    precondition(CueMeetingCommand(base) == nil)
    for invalid in badTokens {
      precondition(CueMeetingCommand(["type": action, "id": "speaker", "token": invalid]) == nil)
    }
    var expected = ["type": action, "token": token]
    if action != "clear_models" && action != "clear_partials" && action != "dismiss_pending" {
      precondition(CueMeetingCommand(expected) == nil)
      let badIDs: [Any] = [
        NSNull(), 42, "", "../file", "speaker\n", String(repeating: "x", count: 65),
      ]
      for id in badIDs {
        precondition(CueMeetingCommand(["type": action, "id": id, "token": token]) == nil)
      }
      expected["id"] = "speaker"
    }
    let extra = ["type": action, "id": "speaker", "token": token, "path": "/ignored"]
    for input in [expected, extra] {
      guard case .request(let request) = CueMeetingCommand(input) else { fatalError(action) }
      precondition(request as? [String: String] == expected)
    }
  }
  for action in [
    "install_models", "download_models", "pause_install", "resume_install", "cancel_install",
    "resume_test", "verify_models", "trial_models", "benchmark_models", "activate_profile",
  ] {
    let expected = ["type": action, "id": "future_v2-3"]
    precondition(CueMeetingCommand(["type": action, "id": "../file"]) == nil)
    for input in [expected, expected.merging(["token": token]) { $1 }] {
      guard case .request(let request) = CueMeetingCommand(input) else { fatalError(action) }
      precondition(request as? [String: String] == expected)
    }
  }
}

private func testModifierDelay() {
  let delay = CueModifierDelay()
  var presses = 0
  delay.begin { presses += 1 }
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
  delay.cancel()
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.12))
  precondition(presses == 0)
  delay.begin { presses += 1 }
  delay.begin { presses += 1 }
  precondition(presses == 0)
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.12))
  precondition(presses == 1)
}

private func testModifierState() {
  let keys = [
    (
      "AltRight", kVK_RightOption, kVK_Option, CGEventFlags.maskAlternate, NX_DEVICERALTKEYMASK,
      NX_DEVICELALTKEYMASK
    ),
    (
      "ControlRight", kVK_RightControl, kVK_Control, .maskControl, NX_DEVICERCTLKEYMASK,
      NX_DEVICELCTLKEYMASK
    ),
    (
      "MetaRight", kVK_RightCommand, kVK_Command, .maskCommand, NX_DEVICERCMDKEYMASK,
      NX_DEVICELCMDKEYMASK
    ),
  ]
  for (name, code, otherCode, shared, rightBit, leftBit) in keys {
    let key = CueShortcutKey(name)!
    let right = CGEventFlags(rawValue: UInt64(rightBit))
    let left = CGEventFlags(rawValue: UInt64(leftBit))
    let down: CGEventFlags = [shared, right]
    precondition(key.isModifierPress(code: Int64(code), flags: down))
    precondition(key.isModifierPress(code: Int64(code), flags: shared))
    precondition(!key.isModifierPress(code: Int64(otherCode), flags: shared))

    // The delay and release watchdog sample fresh flags. A missing keyState
    // must allow a right press and then close it as soon as the flags clear.
    let samples: [CGEventFlags] = [down, down, [], [shared, left]]
    precondition(
      samples.map { key.isPressed(flags: $0, keyDown: false) } == [true, true, false, false])
    precondition(key.isPressed(flags: shared, keyDown: true))
    precondition(!key.isPressed(flags: shared, keyDown: false))
    let invalid: [CGEventFlags] = [
      [], right, [shared, left], [down, left], [down, .maskShift], [down, .maskSecondaryFn],
      [down, CGEventFlags(rawValue: UInt64(NX_DEVICERSHIFTKEYMASK))],
    ]
    for flags in invalid {
      precondition(!key.isModifierPress(code: Int64(code), flags: flags))
      precondition(!key.isPressed(flags: flags, keyDown: true))
    }
  }
  let function = CueShortcutKey("Shift+F8")!
  precondition(function.isPressed(flags: [.maskShift, .maskSecondaryFn], keyDown: true))
  precondition(!function.isPressed(flags: .maskShift, keyDown: false))
  precondition(!function.isPressed(flags: [], keyDown: true))
}

private func testShortcutPreview() {
  enum Edge: Equatable {
    case preview(UInt64, String, Bool)
    case held(Bool)
  }
  var edges = [Edge]()
  var down = true
  let press = CueShortcutPress(
    isPressed: { _ in down },
    preview: { edges.append(.preview($0, $1, $2)) },
    held: { edges.append(.held($0)) })
  let option = CueShortcutKey("AltRight")!
  press.begin(session: 0, key: option)
  precondition(edges.isEmpty)

  // A chord or early release cancels the preview before any capture request.
  press.begin(session: 1, key: option)
  press.begin(session: 1, key: option)
  precondition(edges == [.preview(1, "AltRight", true)])
  press.cancel()
  press.cancel()
  let tap: [Edge] = [.preview(1, "AltRight", true), .preview(1, "AltRight", false)]
  precondition(edges == tap)
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.14))
  precondition(edges == tap)

  // A missing release during the grace period must clear the visual too.
  edges.removeAll()
  down = false
  press.begin(session: 1, key: option)
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.14))
  precondition(edges == tap)

  edges.removeAll()
  down = true
  press.begin(session: 2, key: option)
  precondition(edges == [.preview(2, "AltRight", true)])
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.14))
  precondition(edges == [.preview(2, "AltRight", true), .held(true)])
  // No key-up arrives. The watchdog must release both states exactly once.
  down = false
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.18))
  press.cancel()
  precondition(
    edges == [
      .preview(2, "AltRight", true), .held(true), .preview(2, "AltRight", false), .held(false),
    ])

  edges.removeAll()
  down = true
  let function = CueShortcutKey("Shift+F8")!
  press.begin(session: 3, key: function)
  press.begin(session: 3, key: function)
  precondition(edges == [.preview(3, "Shift+F8", true), .held(true)])
  press.cancel()
  press.cancel()
  precondition(
    edges == [
      .preview(3, "Shift+F8", true), .held(true), .preview(3, "Shift+F8", false), .held(false),
    ])
}

private func testShortcut() {
  for number in 1...20 {
    precondition(CueShortcutKey("F\(number)")?.matches([]) == true)
    precondition(CueShortcutKey("Shift+F\(number)")?.matches(.maskShift) == true)
  }
  for invalid in ["F0", "F01", "F+1", "F21", "AltLeft", "Cmd+F5", "Shift+F2 "] {
    precondition(CueShortcutKey(invalid) == nil)
  }
  var events = [[String: Any]]()
  let shortcut = CueShortcut(
    canMonitor: { false },
    preview: { _, _, _ in fatalError("Local presses must not send global previews") },
    send: { events.append($0) })
  defer { shortcut.close() }
  // Use the same NSNumber bridging as the live snapshots in Window.swift.
  func snapshot(_ session: UInt64) -> [String: Any] {
    let json = #"{"session":\#(session),"mode":"hold","key":"AltRight","fast":false}"#
    return try! JSONSerialization.jsonObject(with: Data(json.utf8)) as! [String: Any]
  }
  shortcut.configure(snapshot(0))
  shortcut.webHeld(session: 0, origin: "window", down: true)
  var binding = snapshot(7)
  shortcut.configure(binding)
  shortcut.configure(binding)
  shortcut.webHeld(session: 6, origin: "window", down: true)
  shortcut.webHeld(session: 7, origin: "native", down: true)
  precondition(events.count == 1 && events[0]["scope"] as? String == "window")
  precondition(events[0]["label"] as? String == "오른쪽 Option")
  for _ in 0..<2 { shortcut.webHeld(session: 7, origin: "window", down: true) }
  shortcut.configure(snapshot(7))
  precondition(events.count == 2 && events.last?["held"] as? Bool == true)
  shortcut.releaseWindow()
  shortcut.webHeld(session: 7, origin: "window", down: false)
  precondition(events.compactMap { $0["held"] as? Bool } == [true, false])
  precondition(
    events.dropFirst().allSatisfy {
      $0["session"] as? UInt64 == 7 && $0["origin"] as? String == "window"
    })

  shortcut.webHeld(session: 7, origin: "button", down: true)
  binding["key"] = "ControlRight"
  shortcut.configure(binding)
  precondition(events[4]["held"] as? Bool == false && events[4]["origin"] as? String == "button")
  precondition(events.last?["key"] as? String == "ControlRight")

  shortcut.webHeld(session: 7, origin: "window", down: true)
  let center = NSWorkspace.shared.notificationCenter
  center.post(name: NSWorkspace.willSleepNotification, object: nil)
  shortcut.webHeld(session: 7, origin: "window", down: true)
  precondition(events.last?["held"] as? Bool == false)
  center.post(name: NSWorkspace.didWakeNotification, object: nil)
  shortcut.webHeld(session: 7, origin: "window", down: true)
  precondition(events.last?["held"] as? Bool == true)
  shortcut.configure(["mode": "off"])
  precondition(events.last?["held"] as? Bool == false)
}

// Each test synchronizes with the session's converter queue via ct_audio_gate
// before inspecting the messages delivered by its process-lifetime callback.
private var messages: [[String: Any]] = []

private func capture(_ source: AVAudioFormat, session: UInt64) throws -> CTAudioSession {
  let lane = ctRegisterAudio(session, 1, 4, standby: true) { _, _, _, text in
    let data = Data(String(cString: text!).utf8)
    messages.append(try! JSONSerialization.jsonObject(with: data) as! [String: Any])
  }!
  try lane.configureInput(source)
  lane.publishReady()
  precondition(ctAudioGate(session, 4, false) == 0)
  return lane
}

private func buffer(_ format: AVAudioFormat, count: Int, value: Float) -> AVAudioPCMBuffer {
  let frames = AVAudioFrameCount(count)
  let audio = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames)!
  audio.frameLength = frames
  audio.floatChannelData![0].update(repeating: value, count: count)
  return audio
}

private func testStandby() throws {
  let format = AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1)!
  let lane = try capture(format, session: 1)
  defer { ctAudioStop(1, 1, 4) }
  let loud = buffer(format, count: 1600, value: 1)
  lane.receiveMicrophone(loud, at: AVAudioTime(hostTime: mach_absolute_time()), format: format)
  precondition(ctAudioGate(1, 3, true) == -1)
  precondition(ctAudioGate(2, 4, true) == -1)
  precondition(ctAudioConsentCutoff(1, 1, 4, true) == -1)
  precondition(ctAudioGate(1, 4, true) == 0)
  let press = lane.activePress!
  lane.receiveMicrophone(loud, at: AVAudioTime(sampleTime: 0, atRate: 16_000), format: format)
  let old = AVAudioTime(hostTime: press - AVAudioTime.hostTime(forSeconds: 1))
  lane.receiveMicrophone(loud, at: old, format: format)
  precondition(ctAudioGate(1, 4, true) == 0 && lane.activePress == press)
  precondition(messages.compactMap { $0["type"] as? String } == ["ready"])

  // The loud prefix of this buffer predates the press.
  let mixed = buffer(format, count: 2407, value: 0.25)
  mixed.floatChannelData![0].update(repeating: 1, count: 800)
  let crossing = AVAudioTime(hostTime: press - AVAudioTime.hostTime(forSeconds: 0.05))
  precondition(ctAudioConsentCutoff(1, 1, 4, true) == -1)
  lane.receiveMicrophone(mixed, at: crossing, format: format)
  mixed.floatChannelData![0].update(repeating: 1, count: 2407)
  precondition(ctAudioConsentCutoff(1, 1, 4, false) == -1)
  precondition(lane.ring.total > 1600)
  precondition(ctAudioGate(1, 4, false) == 100)
  precondition(lane.ring.total == 1600)
  precondition(messages.last?["peak"] as? Int == 8191)
  lane.receiveMicrophone(loud, at: AVAudioTime(hostTime: mach_absolute_time()), format: format)
  precondition(ctAudioGate(1, 4, true) == 100)
  let silence = buffer(format, count: 1600, value: 0)
  lane.receiveMicrophone(silence, at: AVAudioTime(hostTime: mach_absolute_time()), format: format)
  precondition(ctAudioConsentCutoff(1, 1, 4, false) == -1)
  precondition(ctAudioConsentCutoff(1, 1, 4, true) == -1)
  lane.receiveMicrophone(silence, at: AVAudioTime(hostTime: mach_absolute_time()), format: format)
  precondition(ctAudioConsentCutoff(1, 1, 4, false) == 4800)
  precondition(ctAudioGate(1, 4, true) == 300)
  precondition(ctAudioConsentCutoff(1, 1, 4, false) == 4800)
  precondition(ctAudioGate(1, 4, false) == 300)
  precondition(ctAudioConsentCutoff(1, 1, 4, true) == -1)
  precondition(ctAudioConsentCutoff(1, 1, 4, false) == 4800)
  precondition(ctAudioGate(1, 4, true) == 300)
  precondition(ctAudioConsentCutoff(1, 1, 4, false) == -1)
  precondition(messages.compactMap { $0["end_ms"] as? Int } == [100, 200, 300])
  precondition(messages.last?["peak"] as? Int == 0)
  precondition(ctAudioFreeze(1, 1, 4) == 300)
  precondition(ctAudioGate(1, 4, true) == -1)
  var pcm = [Int16](repeating: 0, count: 4800)
  precondition(ctAudioPcm(1, 1, 4, 0, 300, &pcm, 4800) == 4800)
  precondition(pcm.prefix(1600).allSatisfy { $0 == 8191 })
  precondition(pcm.suffix(3200).allSatisfy { $0 == 0 })
}

private func testResampling() throws {
  let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1)!
  let lane = try capture(format, session: 2)
  defer { ctAudioStop(2, 1, 4) }
  let loud = buffer(format, count: 9600, value: 0.8)
  precondition(ctAudioGate(2, 4, true) == 0)
  lane.receiveMicrophone(loud, at: AVAudioTime(hostTime: lane.activePress!), format: format)
  let end = ctAudioGate(2, 4, false)
  precondition(end > 100)
  let silence = buffer(format, count: 9600, value: 0)
  precondition(ctAudioGate(2, 4, true) == end)
  lane.receiveMicrophone(silence, at: AVAudioTime(hostTime: lane.activePress!), format: format)
  let next = ctAudioGate(2, 4, false)
  precondition(next == end * 2)
  let count = Int(next - end) * 16
  var pcm = [Int16](repeating: -1, count: count)
  precondition(ctAudioPcm(2, 1, 4, end, next, &pcm, count) == count)
  precondition(pcm.allSatisfy { $0 == 0 })

  // A 48 kHz converter can carry sound from the previous buffer. Leave
  // its first post-mark output in the local prefix without resetting it.
  precondition(ctAudioGate(2, 4, true) == next)
  lane.receiveMicrophone(loud, at: AVAudioTime(hostTime: lane.activePress!), format: format)
  precondition(ctAudioConsentCutoff(2, 1, 4, true) == -1)
  let before = lane.ring.total
  lane.receiveMicrophone(silence, at: AVAudioTime(hostTime: mach_absolute_time()), format: format)
  let cutoff = ctAudioConsentCutoff(2, 1, 4, false)
  precondition(cutoff == lane.ring.total && cutoff > before)
  lane.receiveMicrophone(silence, at: AVAudioTime(hostTime: mach_absolute_time()), format: format)
  let finish = ctAudioGate(2, 4, false)
  precondition(ctAudioConsentCutoff(2, 1, 4, false) == cutoff)
  let start = (cutoff + 15) / 16
  let length = Int(finish - start) * 16
  precondition(length > 0)
  var tail = [Int16](repeating: -1, count: length)
  precondition(ctAudioPcm(2, 1, 4, start, finish, &tail, length) == length)
  precondition(tail.allSatisfy { $0 == 0 })
}

private let ordinaryPcm = DispatchSemaphore(value: 0)

private func testWrapAndStop() throws {
  let ring = CTPcmRing()
  let wrapped = [Float](repeating: 0.1, count: 960_009)
  _ = ring.append(wrapped, count: wrapped.count)
  ring.discardPartialMillisecond()
  precondition(ring.copy(startMs: 0, endMs: 1, out: nil, capacity: 0) == 0)
  precondition(ring.copy(startMs: 1, endMs: 2, out: nil, capacity: 0) == 16)

  let format = AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1)!
  let lane = ctRegisterAudio(3, 1, 5, standby: false) { _, _, _, text in
    let data = Data(String(cString: text!).utf8)
    let event = try! JSONSerialization.jsonObject(with: data) as! [String: Any]
    if event["type"] as? String == "pcm" {
      precondition(ctAudioConsentCutoff(3, 1, 5, false) == 1600)
      ordinaryPcm.signal()
    }
  }!
  try lane.configureInput(format)
  precondition(ctAudioGate(3, 5, false) == -1)
  let audio = buffer(format, count: 1600, value: -0.5)
  precondition(ctAudioConsentCutoff(3, 1, 5, true) == -1)
  lane.receiveMicrophone(audio, at: AVAudioTime(hostTime: mach_absolute_time()), format: format)
  precondition(ctAudioConsentCutoff(3, 1, 5, false) == 1600)
  precondition(lane.ring.total == 1600)
  precondition(ctAudioConsentCutoff(3, 0, 5, false) == -1)
  precondition(ctAudioConsentCutoff(2, 1, 5, true) == -1)
  lane.publishReady()
  precondition(ordinaryPcm.wait(timeout: .now() + 2) == .success)
  precondition(ctAudioPcm(3, 1, 5, 0, 100, nil, 0) == 1600)
  // Starting a replacement cannot strand an old callback or revive a stopped epoch.
  let next = ctRegisterAudio(3, 1, 6, standby: true) { _, _, _, _ in }!
  precondition(lane.isStopped && next.activePress == nil)
  precondition(ctAudioConsentCutoff(3, 1, 5, false) == -1)
  precondition(ctAudioConsentCutoff(3, 1, 6, false) == -1)
  precondition(next.ring.total == 0)
  ctAudioStop(3, 1, 5)
  precondition(ctAudioGate(3, 6, true) == 0)
  ctAudioStop(3, 1, 6)
  precondition(ctAudioGate(3, 6, true) == -1)
  precondition(ctRegisterAudio(3, 1, 6, standby: true) { _, _, _, _ in } == nil)
}

private func testConsentCutoff(source: UInt32) throws {
  let format = AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1)!
  let lane = ctRegisterAudio(4, source, 1, standby: false) { _, _, _, _ in }!
  defer { ctAudioStop(4, source, 1) }
  try lane.configureInput(format)
  let audio = buffer(format, count: 1607, value: 0.5)
  var total: Int64 = 0
  func cutoff(begin: Bool = false) -> Int64 {
    ctAudioConsentCutoff(4, source, 1, begin)
  }
  func feed(_ start: UInt64?, expect: Int64) {
    if source == 0 {
      var time = AudioTimeStamp()
      time.mHostTime = start ?? mach_absolute_time()
      if start != nil { time.mFlags = .hostTimeValid }
      lane.receiveSystem(audio.audioBufferList, at: time)
    } else {
      let time =
        start.map { AVAudioTime(hostTime: $0) }
        ?? AVAudioTime(sampleTime: 0, atRate: 16_000)
      lane.receiveMicrophone(audio, at: time, format: format)
    }
    total += 1607
    precondition(cutoff() == expect)
    precondition(lane.ring.total == total)
  }

  // No permission is implied by a valid timestamp or queue arrival order.
  feed(mach_absolute_time(), expect: -1)
  let crossing = mach_absolute_time() - AVAudioTime.hostTime(forSeconds: 0.01)
  precondition(cutoff(begin: true) == -1)
  feed(crossing - AVAudioTime.hostTime(forSeconds: 1), expect: -1)
  feed(crossing, expect: -1)
  feed(nil, expect: -1)
  feed(.max, expect: -1)
  let first = total + 1607
  feed(mach_absolute_time(), expect: first)
  feed(mach_absolute_time(), expect: first)
  // Even after resolution, a delayed or untimed callback must stay local.
  feed(crossing, expect: -1)
  feed(mach_absolute_time(), expect: total + 1607)
  feed(nil, expect: -1)
  feed(mach_absolute_time(), expect: total + 1607)
  let previous = mach_absolute_time()
  precondition(cutoff(begin: true) == -1)
  feed(previous, expect: -1)
  let last = total + 1607
  feed(mach_absolute_time(), expect: last)
  feed(mach_absolute_time(), expect: last)
  let end = ctAudioFreeze(4, source, 1)
  precondition(end == total / 16)
  precondition(cutoff(begin: true) == -1)
  precondition(cutoff() == last)
  var pcm = [Int16](repeating: 0, count: Int(end) * 16)
  let count = pcm.count
  precondition(ctAudioPcm(4, source, 1, 0, end, &pcm, count) == count)
  precondition(pcm.allSatisfy { $0 == 16383 })
}

// All callbacks below finish on the input queue before freeze returns.
private var pcmTicks: [Int] = []
private var meterTicks: [Int] = []

private func testPcmCadence(source: UInt32, streaming: Bool, blockMs: Int = 10) throws {
  let session = UInt64(blockMs * 2 + (streaming ? 1 : 0))
  let format = AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1)!
  pcmTicks = []
  meterTicks = []
  let lane = ctRegisterAudio(session, source, 1, standby: false, streaming: streaming) {
    _, _, _, text in
    let data = Data(String(cString: text!).utf8)
    let event = try! JSONSerialization.jsonObject(with: data) as! [String: Any]
    guard event["type"] as? String == "pcm" else { return }
    let end = event["end_ms"] as! Int
    pcmTicks.append(end)
    if event["peak"] as! Int > 0 { meterTicks.append(end) }
  }!
  defer { ctAudioStop(session, source, 1) }
  try lane.configureInput(format)
  lane.publishReady()
  let count = 160 / blockMs + 1
  for i in 0..<count {
    let audio = buffer(format, count: blockMs * 16, value: i * blockMs % 80 == 0 ? 0.5 : 0)
    if source == 0 {
      lane.receiveSystem(audio.audioBufferList, at: AudioTimeStamp())
    } else {
      lane.receiveMicrophone(audio, at: AVAudioTime(hostTime: mach_absolute_time()), format: format)
    }
    _ = ctAudioConsentCutoff(session, source, 1, false)
  }
  let end = count * blockMs
  precondition(ctAudioFreeze(session, source, 1) == Int64(end))
  let liveEnds = blockMs == 16 ? [32, 48, 64, 80, 112, 128, 144, 160]
    : Array(stride(from: 20, through: 160, by: 20))
  precondition(pcmTicks == (streaming ? liveEnds : [80, 160]))
  precondition(meterTicks == [80, 160])
  let size = end * 16
  var samples = [Int16](repeating: 0, count: size)
  precondition(ctAudioPcm(session, source, 1, 0, Int64(end), &samples, size) == size)
  for (i, sample) in samples.enumerated() {
    precondition(sample == (i / 16 % 80 < blockMs ? 16383 : 0))
  }
}

@main
enum TestInputs {
  static func main() throws {
    testCPUReadings()
    testBridge()
    testTranslationProviders()
    testModelActions()
    testModifierDelay()
    testModifierState()
    testShortcutPreview()
    testShortcut()
    try testStandby()
    try testResampling()
    try testWrapAndStop()
    try testConsentCutoff(source: 0)
    try testConsentCutoff(source: 1)
    for source: UInt32 in [0, 1] {
      try testPcmCadence(source: source, streaming: false)
      try testPcmCadence(source: source, streaming: true)
      try testPcmCadence(source: source, streaming: false, blockMs: 16)
      try testPcmCadence(source: source, streaming: true, blockMs: 16)
    }
    print("macOS input bridge, shortcuts, synthetic audio and consent cutoffs passed")
  }
}
