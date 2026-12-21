import AVFoundation
import CoreAudio
import Foundation

// Rust supplies a process-lifetime callback. Its JSON pointer is borrowed only during the call.
typealias CTAudioCallback = @convention(c) (UInt64, UInt32, UInt64, UnsafePointer<CChar>?) -> Void

// Serialize all hardware initialization and teardown across start/stop races.
private let ctHardwareQueue = DispatchQueue(label: "app.cuethread.hardware")
private let ctAudioRegistryLock = NSLock()
private var ctAudioCurrent: [UInt32: CTAudioSession] = [:]
// Keep the last identity even after stop: a late start must never resurrect it.
private struct CTAudioIdentity: Comparable {
  let session: UInt64
  let epoch: UInt64
  static func < (lhs: Self, rhs: Self) -> Bool {
    lhs.session == rhs.session ? lhs.epoch < rhs.epoch : lhs.session < rhs.session
  }
}
private var ctAudioWatermarks: [UInt32: CTAudioIdentity] = [:]

@_cdecl("ct_audio_start")
public func ctAudioStart(
  _ session: UInt64, _ source: UInt32, _ epoch: UInt64, _ streaming: Bool,
  _ cb: @escaping @convention(c) (UInt64, UInt32, UInt64, UnsafePointer<CChar>?) -> Void
) {
  ctRegisterAudio(session, source, epoch, standby: false, streaming: streaming, callback: cb)?.start()
}

@_cdecl("ct_audio_standby")
public func ctAudioStandby(
  _ session: UInt64, _ epoch: UInt64,
  _ cb: @escaping @convention(c) (UInt64, UInt32, UInt64, UnsafePointer<CChar>?) -> Void
) {
  ctRegisterAudio(session, 1, epoch, standby: true, callback: cb)?.start()
}

func ctRegisterAudio(
  _ session: UInt64, _ source: UInt32, _ epoch: UInt64, standby: Bool, streaming: Bool = false,
  callback: @escaping CTAudioCallback
) -> CTAudioSession? {
  guard source <= 1, !standby || source == 1 else { return nil }
  let identity = CTAudioIdentity(session: session, epoch: epoch)
  ctAudioRegistryLock.lock()
  defer { ctAudioRegistryLock.unlock() }
  if let watermark = ctAudioWatermarks[source], identity <= watermark {
    return nil
  }
  let next = CTAudioSession(
    id: session, source: source, epoch: epoch, standby: standby, streaming: streaming, callback: callback)
  let previous = ctAudioCurrent[source]
  ctAudioWatermarks[source] = identity
  ctAudioCurrent[source] = next
  // Queue the previous teardown before the next hardware initialization can be enqueued.
  previous?.stop()
  return next
}

@_cdecl("ct_audio_gate")
public func ctAudioGate(_ session: UInt64, _ epoch: UInt64, _ open: Bool) -> Int64 {
  ctAudioRegistryLock.lock()
  let current = ctAudioCurrent[1]
  ctAudioRegistryLock.unlock()
  // Never hold the registry while synchronizing with the converter queue.
  guard let current, current.id == session, current.epoch == epoch else { return -1 }
  return current.setGate(open: open)
}

@_cdecl("ct_audio_stop")
public func ctAudioStop(_ session: UInt64, _ source: UInt32, _ epoch: UInt64) {
  guard source <= 1 else { return }
  ctAudioRegistryLock.lock()
  defer { ctAudioRegistryLock.unlock() }
  let identity = CTAudioIdentity(session: session, epoch: epoch)
  if ctAudioWatermarks[source].map({ $0 < identity }) ?? true {
    ctAudioWatermarks[source] = identity
  }
  guard let current = ctAudioCurrent[source], current.id == session, current.epoch == epoch else {
    return
  }
  ctAudioCurrent[source] = nil
  current.stop()
}

@_cdecl("ct_audio_pcm")
public func ctAudioPcm(
  _ session: UInt64, _ source: UInt32, _ epoch: UInt64, _ startMs: Int64, _ endMs: Int64,
  _ out: UnsafeMutablePointer<Int16>?, _ cap: Int
) -> Int {
  ctAudioRegistryLock.lock()
  let current = ctAudioCurrent[source]
  ctAudioRegistryLock.unlock()
  // Keep a strong session reference while copying, without holding the
  // registry across a ring read or a concurrent hardware callback.
  guard let current, current.id == session, current.epoch == epoch else { return 0 }
  return current.ring.copy(startMs: startMs, endMs: endMs, out: out, capacity: cap)
}

@_cdecl("ct_audio_freeze")
public func ctAudioFreeze(_ session: UInt64, _ source: UInt32, _ epoch: UInt64) -> Int64 {
  ctAudioRegistryLock.lock()
  let current = ctAudioCurrent[source]
  ctAudioRegistryLock.unlock()
  guard let current, current.id == session, current.epoch == epoch else { return 0 }
  return current.finishCapture()
}

@_cdecl("ct_audio_consent_cutoff")
public func ctAudioConsentCutoff(
  _ session: UInt64, _ source: UInt32, _ epoch: UInt64, _ begin: Bool
) -> Int64 {
  ctAudioRegistryLock.lock()
  let current = ctAudioCurrent[source]
  ctAudioRegistryLock.unlock()
  guard let current, current.id == session, current.epoch == epoch else { return -1 }
  let cutoff = current.consentCutoff(begin: begin)
  // A replacement may have unregistered this input during the queue barrier.
  return ctAudioRegistryLock.withLock { ctAudioCurrent[source] === current ? cutoff : -1 }
}

// 60 seconds of *actual* captured, resampled mono PCM. Positions never wrap; storage does.
// The registry drops completed sessions. A nil out queries the complete size.
final class CTPcmRing {
  private let lock = NSLock()
  private var samples = [Int16](repeating: 0, count: 16_000 * 60)
  private(set) var total: Int64 = 0
  private var oldest: Int64 = 0

  func append(_ input: UnsafePointer<Float>, count: Int) -> (start: Int64, peak: UInt16) {
    lock.lock()
    defer { lock.unlock() }
    let start = total
    var position = Int(start % Int64(samples.count))
    var peak: UInt16 = 0
    var consumed = 0
    while consumed < count {
      let length = min(count - consumed, samples.count - position)
      for i in 0..<length {
        let value = input[consumed + i]
        let sample = value.isFinite ? max(-1, min(1, value)) : 0
        let scaled = sample < 0 ? sample * 32768 : sample * 32767
        let pcm = Int16(scaled)
        peak = max(peak, pcm.magnitude)
        samples[position + i] = pcm.littleEndian
      }
      consumed += length
      position = 0
    }
    total += Int64(count)
    oldest = max(oldest, total - Int64(samples.count))
    return (start, peak)
  }

  // Rust reads whole milliseconds. An uncommitted fraction of the previous
  // press must not become the beginning of the next one, even at ring wrap.
  func discardPartialMillisecond() {
    lock.lock()
    total -= total % 16
    lock.unlock()
  }

  func copy(startMs: Int64, endMs: Int64, out: UnsafeMutablePointer<Int16>?, capacity: Int) -> Int {
    guard startMs >= 0, endMs > startMs, capacity >= 0 else { return 0 }
    let (first, a) = startMs.multipliedReportingOverflow(by: 16)
    let (last, b) = endMs.multipliedReportingOverflow(by: 16)
    guard !a, !b else { return 0 }
    lock.lock()
    defer { lock.unlock() }
    guard first >= oldest, last <= total,
      last - first <= Int64(samples.count)
    else { return 0 }
    let length = Int(last - first)
    guard let out else { return length }
    guard capacity >= length else { return 0 }
    let position = Int(first % Int64(samples.count))
    let prefix = min(length, samples.count - position)
    samples.withUnsafeBufferPointer { storage in
      guard let base = storage.baseAddress else { return }
      out.update(from: base.advanced(by: position), count: prefix)
      if prefix < length {
        out.advanced(by: prefix).update(from: base, count: length - prefix)
      }
    }
    return length
  }
}

private struct CTAudioFailure: LocalizedError {
  let message: String
  let action: String
  var errorDescription: String? { message }
}

private func ctAddress(
  _ selector: AudioObjectPropertySelector,
  scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal
) -> AudioObjectPropertyAddress {
  AudioObjectPropertyAddress(
    mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
}

private func ctCheck(_ status: OSStatus, _ operation: String, permissions: Bool = false) throws {
  guard status != noErr else { return }
  let value = UInt32(bitPattern: status)
  let characters = (0..<4).map { UInt8((value >> (24 - $0 * 8)) & 0xff) }
  let fourCC =
    characters.allSatisfy { $0 >= 32 && $0 < 127 }
    ? " / " + String(bytes: characters, encoding: .ascii)! : ""
  // A failed tap can also mean an unavailable output device. Don't infer a TCC denial.
  if permissions {
    throw CTAudioFailure(
      message: "출력 장치와 시스템 설정의 ‘화면 및 시스템 오디오 녹음’에서 CueThread의 오디오 접근을 확인하세요.", action: "permissions"
    )
  }
  throw CTAudioFailure(message: "\(operation) 실패 (\(status)\(fourCC)). 중지 후 다시 시작하세요.", action: "")
}

final class CTAudioSession: @unchecked Sendable {
  let id: UInt64
  let source: UInt32
  let epoch: UInt64
  let ring = CTPcmRing()
  private let callback: CTAudioCallback
  private let stateLock = NSLock()
  private var stopped = false
  private let standby: Bool
  private let streaming: Bool
  private var meterEndMs: Int64 = 0
  // Protected by stateLock. A nil stamp is closed. The host timestamp also
  // identifies each press to reject a delayed tap copy after release/repress.
  private var openedAt: UInt64?
  private let ioQueue = DispatchQueue(label: "app.cuethread.audio-input", qos: .userInitiated)
  private let ioQueueKey = DispatchSpecificKey<Void>()
  // The following hardware members are owned by ctHardwareQueue, converters by ioQueue.
  private var tap: AudioObjectID = kAudioObjectUnknown
  private var aggregate: AudioObjectID = kAudioObjectUnknown
  private var ioProc: AudioDeviceIOProcID?
  private var microphoneEngine: AVAudioEngine?
  private var microphoneTapInstalled = false
  private var engineObserver: NSObjectProtocol?
  private var listeners:
    [(AudioObjectID, AudioObjectPropertyAddress, AudioObjectPropertyListenerBlock)] = []
  private var silenceTimer: DispatchSourceTimer?
  private var lastInput = Date()
  private var waitingMessageSent = false
  private var inputFormat: AVAudioFormat?
  private let ringFormat = AVAudioFormat(
    commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false)!
  private var ringConverter: AVAudioConverter?
  private var systemInputBuffer: AVAudioPCMBuffer?
  private var conversionBuffer: AVAudioPCMBuffer?
  // Only ioQueue accesses these counters. Time is the 16 kHz sample clock.
  private var capturedEndMs: Int64 = 0
  private var notifiedEndMs: Int64 = 0
  private var meterPeak: UInt16 = 0
  private var eventsEnabled = false
  // Owned by ioQueue. A nil cutoff keeps all audio local until a complete
  // post-consent buffer has passed through the resampler.
  private struct Consent {
    let markedAt: UInt64
    var cutoff: Int64?

    func accepts(_ hostTime: UInt64?) -> Bool {
      guard let hostTime else { return false }
      return hostTime > markedAt
    }
  }
  private var consent: Consent?

  init(
    id: UInt64, source: UInt32, epoch: UInt64, standby: Bool, streaming: Bool,
    callback: @escaping CTAudioCallback
  ) {
    self.id = id
    self.source = source
    self.epoch = epoch
    self.standby = standby
    self.streaming = streaming
    openedAt = standby ? nil : 0
    self.callback = callback
    ioQueue.setSpecific(key: ioQueueKey, value: ())
  }

  var isStopped: Bool {
    stateLock.lock()
    defer { stateLock.unlock() }
    return stopped
  }

  var activePress: UInt64? {
    stateLock.withLock { stopped ? nil : openedAt }
  }

  // PCM callbacks can query consent synchronously on the converter queue.
  private func onInputQueue<T>(_ body: () -> T) -> T {
    if DispatchQueue.getSpecific(key: ioQueueKey) != nil { return body() }
    return ioQueue.sync(execute: body)
  }

  func consentCutoff(begin: Bool) -> Int64 {
    onInputQueue {
      if begin {
        guard activePress != nil else { return -1 }
        consent = Consent(markedAt: mach_absolute_time())
      }
      // Rust drains final captions after freeze or gate close, while this
      // exact input is still registered. Reset only on the next press.
      return consent?.cutoff ?? -1
    }
  }

  func setGate(open: Bool) -> Int64 {
    guard standby else { return -1 }
    return onInputQueue {
      stateLock.lock()
      guard !stopped else {
        stateLock.unlock()
        return -1
      }
      guard open != (openedAt != nil) else {
        stateLock.unlock()
        return capturedEndMs
      }
      openedAt = open ? mach_absolute_time() : nil
      stateLock.unlock()
      if open { consent = nil }
      ringConverter?.reset()
      conversionBuffer = nil
      if !open { ring.discardPartialMillisecond() }
      notifiedEndMs = capturedEndMs
      meterEndMs = capturedEndMs
      meterPeak = 0
      lastInput = Date()
      waitingMessageSent = false
      return capturedEndMs
    }
  }

  private func emit(_ object: [String: Any]) {
    guard !isStopped, let data = try? JSONSerialization.data(withJSONObject: object),
      let json = String(data: data, encoding: .utf8)
    else { return }
    json.withCString { callback(id, source, epoch, $0) }
  }

  private func fail(_ error: Error) {
    guard !isStopped else { return }
    let failure = error as? CTAudioFailure
    emit([
      "type": "error",
      "message": failure?.message ?? "음성 처리 오류: \(error.localizedDescription). 중지 후 다시 시작하세요.",
      "action": failure?.action ?? "",
    ])
    ctAudioRegistryLock.lock()
    if ctAudioCurrent[source] === self { ctAudioCurrent[source] = nil }
    stop()
    ctAudioRegistryLock.unlock()
  }

  func start() {
    ctHardwareQueue.async { [self] in
      guard !isStopped else { return }
      if source == 1 {
        prepareMicrophone()
        return
      }
      beginCapture()
    }
  }

  // Permission completion is asynchronous so turning the mic off never waits
  // for a system dialog, and system audio can initialize independently.
  private func prepareMicrophone() {
    guard Bundle.main.object(forInfoDictionaryKey: "NSMicrophoneUsageDescription") != nil else {
      fail(
        CTAudioFailure(
          message: "앱 번들에 마이크 권한 설명이 없습니다. CueThread.app에서 실행하세요.", action: "microphone_permissions"
        ))
      return
    }
    switch AVCaptureDevice.authorizationStatus(for: .audio) {
    case .authorized: beginCapture()
    case .notDetermined:
      emit(["type": "progress", "message": "마이크 사용 권한을 기다리는 중…"])
      AVCaptureDevice.requestAccess(for: .audio) { [weak self] granted in
        ctHardwareQueue.async {
          guard let self, !self.isStopped else { return }
          if granted { self.beginCapture() } else { self.failMicrophonePermission() }
        }
      }
    case .denied, .restricted: failMicrophonePermission()
    @unknown default: failMicrophonePermission()
    }
  }

  private func failMicrophonePermission() {
    fail(
      CTAudioFailure(
        message: "시스템 설정의 ‘개인정보 보호 및 보안 → 마이크’에서 CueThread를 허용하세요.",
        action: "microphone_permissions"))
  }

  private func beginCapture() {
    guard !isStopped else { return }
    do {
      guard
        source == 1
          || Bundle.main.object(forInfoDictionaryKey: "NSAudioCaptureUsageDescription") != nil
      else {
        throw CTAudioFailure(
          message: "앱 번들에 시스템 오디오 녹음 권한 설명이 없습니다. CueThread.app에서 실행하세요.", action: "permissions")
      }
      emit(["type": "progress", "message": source == 0 ? "시스템 오디오 캡처를 준비하는 중…" : "마이크를 준비하는 중…"])
      if source == 0 { try setupHardware() } else { try setupMicrophone() }
      if isStopped {
        cleanupHardware()
        return
      }
      // Hardware may deliver PCM before start returns. Keep that PCM,
      // then publish ready before the first notification on the same queue.
      publishReady()
    } catch {
      if source == 1, AVCaptureDevice.authorizationStatus(for: .audio) != .authorized {
        failMicrophonePermission()
      } else {
        fail(error)
      }
      cleanupHardware()
    }
  }

  func publishReady() {
    ioQueue.async { [self] in
      guard !isStopped else { return }
      emit(["type": "ready"])
      eventsEnabled = true
      guard activePress != nil else { return }
      emit(["type": "progress", "message": source == 0 ? "기기 재생 음성을 기다리는 중…" : "마이크 음성을 기다리는 중…"])
      notifyPcmIfDue()
    }
  }

  func stop() {
    stateLock.lock()
    guard !stopped else {
      stateLock.unlock()
      return
    }
    stopped = true
    stateLock.unlock()
    ctHardwareQueue.async { [self] in cleanupHardware() }
  }

  func finishCapture() -> Int64 {
    // Keep the committed ring readable until Rust releases this input.
    stop()
    return onInputQueue { capturedEndMs }
  }

  private func notifyPcmIfDue() {
    // Live consumes 20 ms packets. A 16 ms callback that crosses a packet
    // boundary must not wait another 16 ms. Publish the real end, including
    // the partial next packet. The local recognizer keeps its 80 ms cadence.
    let due = streaming
      ? capturedEndMs / 20 > notifiedEndMs / 20
      : capturedEndMs - notifiedEndMs >= 80
    guard eventsEnabled, due, !isStopped else { return }
    // The ring has already committed [0, end_ms). Rust can copy the exact
    // interval after its previous end with ct_audio_pcm, starting at zero.
    notifiedEndMs = capturedEndMs
    // The Live sender consumes 20 ms packets. Keep the UI meter at
    // its original cadence even when PCM notifications are more frequent.
    let showPeak = capturedEndMs - meterEndMs >= 80
    emit(["type": "pcm", "end_ms": capturedEndMs, "peak": showPeak ? meterPeak : 0])
    if showPeak {
      meterEndMs = capturedEndMs
      meterPeak = 0
    }
  }

  private func setupHardware() throws {
    var ownProcess = AudioObjectID(kAudioObjectUnknown)
    var processAddress = ctAddress(kAudioHardwarePropertyTranslatePIDToProcessObject)
    var pid = getpid()
    var size = UInt32(MemoryLayout<AudioObjectID>.size)
    _ = AudioObjectGetPropertyData(
      AudioObjectID(kAudioObjectSystemObject), &processAddress, UInt32(MemoryLayout<pid_t>.size),
      &pid, &size, &ownProcess)
    let description = CATapDescription(
      monoGlobalTapButExcludeProcesses: ownProcess == kAudioObjectUnknown ? [] : [ownProcess])
    description.name = "CueThread system audio"
    description.isPrivate = true
    description.muteBehavior = .unmuted
    // Bundle exclusions also cover an app whose HAL process object has not appeared yet.
    if let bundle = Bundle.main.bundleIdentifier { description.bundleIDs = [bundle] }
    try ctCheck(AudioHardwareCreateProcessTap(description, &tap), "시스템 오디오 탭 생성", permissions: true)
    guard !isStopped else { return }
    var format = AudioStreamBasicDescription()
    var address = ctAddress(kAudioTapPropertyFormat)
    size = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
    try ctCheck(AudioObjectGetPropertyData(tap, &address, 0, nil, &size, &format), "오디오 형식 확인")
    guard let audioFormat = AVAudioFormat(streamDescription: &format), format.mBytesPerFrame > 0
    else {
      throw CTAudioFailure(
        message: "재생 장치의 PCM 형식을 변환할 수 없습니다. 다른 출력 장치를 선택한 뒤 다시 시작하세요.", action: "")
    }
    try configureInput(audioFormat)
    let composition: [String: Any] = [
      kAudioAggregateDeviceNameKey: "CueThread Capture",
      kAudioAggregateDeviceUIDKey: "app.cuethread.capture.\(UUID().uuidString)",
      kAudioAggregateDeviceIsPrivateKey: true,
      kAudioAggregateDeviceIsStackedKey: false,
      // Never wait synchronously for a playing application during AudioDeviceStart.
      kAudioAggregateDeviceTapAutoStartKey: false,
      kAudioAggregateDeviceTapListKey: [
        [kAudioSubTapUIDKey: description.uuid.uuidString, kAudioSubTapDriftCompensationKey: true]
      ],
    ]
    try ctCheck(
      AudioHardwareCreateAggregateDevice(composition as CFDictionary, &aggregate), "오디오 캡처 장치 생성")
    guard !isStopped else { return }
    try ctCheck(
      AudioDeviceCreateIOProcIDWithBlock(&ioProc, aggregate, ioQueue) {
        [weak self] _, inputData, inputTime, _, _ in
        self?.receiveSystem(inputData, at: inputTime.pointee)
      }, "오디오 콜백 생성")
    guard !isStopped else { return }
    try ctCheck(AudioDeviceStart(aggregate, ioProc), "시스템 오디오 시작", permissions: true)
    installChangeListener(
      object: AudioObjectID(kAudioObjectSystemObject),
      selector: kAudioHardwarePropertyDefaultOutputDevice)
    installChangeListener(object: tap, selector: kAudioTapPropertyFormat)
    var output = AudioObjectID(kAudioObjectUnknown)
    var outputAddress = ctAddress(kAudioHardwarePropertyDefaultOutputDevice)
    size = UInt32(MemoryLayout<AudioObjectID>.size)
    if AudioObjectGetPropertyData(
      AudioObjectID(kAudioObjectSystemObject), &outputAddress, 0, nil, &size, &output) == noErr,
      output != kAudioObjectUnknown
    {
      installChangeListener(object: output, selector: kAudioDevicePropertyDeviceIsAlive)
      installChangeListener(object: output, selector: kAudioDevicePropertyNominalSampleRate)
    }
    installSilenceTimer()
  }

  func configureInput(_ format: AVAudioFormat) throws {
    guard format.sampleRate > 0, format.channelCount > 0,
      let converter = AVAudioConverter(from: format, to: ringFormat)
    else {
      throw CTAudioFailure(
        message: source == 0
          ? "재생 장치의 PCM 형식을 변환할 수 없습니다. 다른 출력 장치를 선택한 뒤 다시 시작하세요."
          : "사용할 수 있는 마이크가 없습니다. 입력 장치를 연결한 뒤 마이크를 다시 켜세요.", action: "")
    }
    converter.primeMethod = .none
    onInputQueue {
      inputFormat = format
      ringConverter = converter
    }
  }

  func receiveMicrophone(_ buffer: AVAudioPCMBuffer, at time: AVAudioTime, format: AVAudioFormat) {
    guard let press = activePress, buffer.frameLength > 0 else { return }
    let hostTime =
      time.isHostTimeValid && time.hostTime <= mach_absolute_time() ? time.hostTime : nil
    // The first tap after opening can cover sound captured *before* the press.
    // Drop any untimeable buffer and never copy the closed part into app memory.
    var skip: AVAudioFrameCount = 0
    if standby {
      guard let hostTime else { return }
      if hostTime < press {
        let seconds = AVAudioTime.seconds(forHostTime: press - hostTime)
        let frames = ceil(seconds * format.sampleRate)
        guard frames < Double(buffer.frameLength) else { return }
        skip = AVAudioFrameCount(frames)
      }
    }
    do {
      guard buffer.format == format else {
        throw CTAudioFailure(message: "마이크 오디오 형식이 바뀌었습니다. 마이크를 다시 켜세요.", action: "")
      }
      // The engine owns the tap buffer only until this callback returns.
      let copied = try copyBuffer(
        buffer.audioBufferList, format: format, frames: buffer.frameLength - skip, skip: skip)
      ioQueue.async { [self] in
        guard activePress == press else { return }
        consumeCopied(copied, hostTime: hostTime)
      }
    } catch {
      ioQueue.async { [self] in fail(error) }
    }
  }

  private func setupMicrophone() throws {
    let engine = AVAudioEngine()
    microphoneEngine = engine
    let input = engine.inputNode
    let format = input.outputFormat(forBus: 0)
    try configureInput(format)
    guard !isStopped else { return }
    // About 21 ms at 48 kHz keeps the first 80 ms VAD frame responsive.
    input.installTap(onBus: 0, bufferSize: 1024, format: format) { [weak self] buffer, time in
      self?.receiveMicrophone(buffer, at: time, format: format)
    }
    microphoneTapInstalled = true
    guard !isStopped else { return }
    engine.prepare()
    try engine.start()
    engineObserver = NotificationCenter.default.addObserver(
      forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil
    ) { [weak self] _ in
      ctHardwareQueue.async { [weak self] in
        self?.fail(CTAudioFailure(message: "입력 장치 또는 마이크 오디오 형식이 바뀌었습니다. 마이크를 다시 켜세요.", action: ""))
      }
    }
    installChangeListener(
      object: AudioObjectID(kAudioObjectSystemObject),
      selector: kAudioHardwarePropertyDefaultInputDevice)
    var device = AudioObjectID(kAudioObjectUnknown)
    var address = ctAddress(kAudioHardwarePropertyDefaultInputDevice)
    var size = UInt32(MemoryLayout<AudioObjectID>.size)
    if AudioObjectGetPropertyData(
      AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &device) == noErr,
      device != kAudioObjectUnknown
    {
      installChangeListener(object: device, selector: kAudioDevicePropertyDeviceIsAlive)
      installChangeListener(object: device, selector: kAudioDevicePropertyNominalSampleRate)
    }
    installSilenceTimer()
  }

  private func installSilenceTimer() {
    let timer = DispatchSource.makeTimerSource(queue: ioQueue)
    timer.schedule(deadline: .now() + 4, repeating: 2)
    timer.setEventHandler { [weak self] in
      guard let self, self.activePress != nil else { return }
      if Date().timeIntervalSince(self.lastInput) > 3, !self.waitingMessageSent {
        self.waitingMessageSent = true
        self.emit([
          "type": "progress",
          "message": self.source == 0
            ? "재생 음성이 없습니다. 영상이나 통화를 재생하면 자막이 이어집니다. 계속 조용하면 시스템 오디오 녹음 권한을 확인하세요."
            : "마이크 음성이 없습니다. 입력 장치와 시스템 설정의 마이크 권한을 확인하세요.",
        ])
      }
    }
    silenceTimer = timer
    timer.resume()
  }

  private func installChangeListener(object: AudioObjectID, selector: AudioObjectPropertySelector) {
    var address = ctAddress(selector)
    let block: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
      guard let self else { return }
      self.fail(
        CTAudioFailure(
          message: self.source == 0
            ? "출력 장치 또는 오디오 형식이 바뀌었습니다. 시스템 소리를 다시 켜세요."
            : "입력 장치 또는 마이크 오디오 형식이 바뀌었습니다. 마이크를 다시 켜세요.", action: ""))
    }
    if AudioObjectAddPropertyListenerBlock(object, &address, ctHardwareQueue, block) == noErr {
      listeners.append((object, address, block))
    }
  }

  private func cleanupHardware() {
    silenceTimer?.cancel()
    silenceTimer = nil
    if let engineObserver { NotificationCenter.default.removeObserver(engineObserver) }
    engineObserver = nil
    if let engine = microphoneEngine {
      if microphoneTapInstalled { engine.inputNode.removeTap(onBus: 0) }
      microphoneTapInstalled = false
      engine.stop()
    }
    microphoneEngine = nil
    for (object, var address, block) in listeners {
      _ = AudioObjectRemovePropertyListenerBlock(object, &address, ctHardwareQueue, block)
    }
    listeners.removeAll()
    if aggregate != kAudioObjectUnknown {
      if let ioProc {
        _ = AudioDeviceStop(aggregate, ioProc)
        _ = AudioDeviceDestroyIOProcID(aggregate, ioProc)
      }
      ioProc = nil
      _ = AudioHardwareDestroyAggregateDevice(aggregate)
      aggregate = kAudioObjectUnknown
    }
    if tap != kAudioObjectUnknown {
      _ = AudioHardwareDestroyProcessTap(tap)
      tap = kAudioObjectUnknown
    }
  }

  private func convert(_ source: AVAudioPCMBuffer, with converter: AVAudioConverter) throws
    -> AVAudioPCMBuffer
  {
    let capacity = AVAudioFrameCount(
      ceil(Double(source.frameLength) * ringFormat.sampleRate / source.format.sampleRate) + 64)
    if conversionBuffer?.frameCapacity != capacity {
      conversionBuffer = AVAudioPCMBuffer(pcmFormat: ringFormat, frameCapacity: capacity)
    }
    guard let destination = conversionBuffer else {
      throw CTAudioFailure(message: "오디오 변환 메모리를 준비할 수 없습니다.", action: "")
    }
    destination.frameLength = 0
    var supplied = false
    var error: NSError?
    let status = converter.convert(to: destination, error: &error) { _, state in
      if supplied {
        state.pointee = .noDataNow
        return nil
      }
      supplied = true
      state.pointee = .haveData
      return source
    }
    if let error { throw error }
    guard status != .error else { throw CTAudioFailure(message: "실시간 PCM 변환에 실패했습니다.", action: "") }
    return destination
  }

  func receiveSystem(_ audio: UnsafePointer<AudioBufferList>, at time: AudioTimeStamp) {
    let hostTime =
      time.mFlags.contains(.hostTimeValid) && time.mHostTime <= mach_absolute_time()
      ? time.mHostTime : nil
    onInputQueue { consume(audio, hostTime: hostTime) }
  }

  private func consume(_ audio: UnsafePointer<AudioBufferList>, hostTime: UInt64?) {
    guard !isStopped, let format = inputFormat else { return }
    do {
      let buffers = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: audio))
      guard let first = buffers.first else { return }
      let bytesPerFrame = Int(format.streamDescription.pointee.mBytesPerFrame)
      guard bytesPerFrame > 0 else { return }
      let frames = AVAudioFrameCount(Int(first.mDataByteSize) / bytesPerFrame)
      guard frames > 0, frames < 1_000_000 else { return }
      let copied = try copyBuffer(audio, format: format, frames: frames, reusing: systemInputBuffer)
      systemInputBuffer = copied
      consumeCopied(copied, hostTime: hostTime)
    } catch { fail(error) }
  }

  private func copyBuffer(
    _ audio: UnsafePointer<AudioBufferList>, format: AVAudioFormat,
    frames: AVAudioFrameCount, skip: AVAudioFrameCount = 0,
    reusing reusable: AVAudioPCMBuffer? = nil
  ) throws -> AVAudioPCMBuffer {
    guard frames > 0, frames < 1_000_000,
      let copied =
        (reusable?.frameCapacity == frames
          ? reusable
          : AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames))
    else {
      throw CTAudioFailure(message: "캡처 버퍼를 준비할 수 없습니다. 해당 입력을 다시 켜세요.", action: "")
    }
    copied.frameLength = frames
    let buffers = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: audio))
    let destination = UnsafeMutableAudioBufferListPointer(copied.mutableAudioBufferList)
    guard buffers.count == destination.count else {
      throw CTAudioFailure(message: "캡처 채널 구성이 바뀌었습니다. 해당 입력을 다시 켜세요.", action: "")
    }
    let offset = Int(skip) * Int(format.streamDescription.pointee.mBytesPerFrame)
    for index in 0..<buffers.count {
      guard let target = destination[index].mData else { continue }
      let capacity = Int(destination[index].mDataByteSize)
      var copiedBytes = 0
      let available = Int(buffers[index].mDataByteSize) - offset
      if let source = buffers[index].mData, available > 0 {
        copiedBytes = min(available, capacity)
        memcpy(target, source.advanced(by: offset), copiedBytes)
      }
      // A missing/muted source is silence, never uninitialized memory.
      if copiedBytes < capacity {
        memset(target.advanced(by: copiedBytes), 0, capacity - copiedBytes)
      }
    }
    return copied
  }

  private func consumeCopied(_ copied: AVAudioPCMBuffer, hostTime: UInt64?) {
    guard !isStopped, let converter = ringConverter else { return }
    // Arrival order alone cannot prove when an input was captured. A delayed
    // or untimed block also invalidates a prior cutoff, even if the converter
    // buffers all of it and produces no frames yet.
    let clean = consent?.accepts(hostTime) == true
    if !clean { consent?.cutoff = nil }
    do {
      let pcm = try convert(copied, with: converter)
      guard pcm.frameLength > 0, let channel = pcm.floatChannelData?[0], !isStopped else { return }
      let (sampleStart, peak) = ring.append(channel, count: Int(pcm.frameLength))
      // Keep the first clean converted block local too, including fractional
      // milliseconds, to exclude carry from the previous converter input.
      if clean, consent?.cutoff == nil { consent?.cutoff = ring.total }
      meterPeak = max(meterPeak, peak)
      lastInput = Date()
      if waitingMessageSent {
        waitingMessageSent = false
        emit(["type": "progress", "message": source == 0 ? "기기 재생 음성을 듣는 중…" : "마이크 음성을 듣는 중…"])
      }
      capturedEndMs = (sampleStart + Int64(pcm.frameLength)) / 16
      notifyPcmIfDue()
    } catch { fail(error) }
  }
}
