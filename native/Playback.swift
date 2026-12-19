import AVFoundation

// One Rust playback worker owns each instance, including its teardown.
private final class LocalPlayer {
  let engine = AVAudioEngine()
  let node = AVAudioPlayerNode()
  let pitch = AVAudioUnitTimePitch()
  let format = AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1)!
  var scheduled: Int64 = 0

  init(rate: Float) throws {
    engine.attach(node)
    engine.attach(pitch)
    pitch.rate = rate
    engine.connect(node, to: pitch, format: format)
    engine.connect(pitch, to: engine.mainMixerNode, format: format)
    try engine.start()
  }

  func append(_ pcm: UnsafePointer<Int16>, count: Int) -> Bool {
    guard engine.isRunning,
      let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count)),
      let output = buffer.floatChannelData?[0]
    else { return false }
    buffer.frameLength = AVAudioFrameCount(count)
    for i in 0..<count { output[i] = Float(pcm[i]) / 32768 }
    node.scheduleBuffer(buffer)
    scheduled += Int64(count)
    if !node.isPlaying { node.play() }
    return true
  }
}

@_cdecl("ct_player_create")
public func ctPlayerCreate(_ rate: Float) -> UnsafeMutableRawPointer? {
  guard let player = try? LocalPlayer(rate: rate) else { return nil }
  return Unmanaged.passRetained(player).toOpaque()
}

@_cdecl("ct_player_append")
public func ctPlayerAppend(
  _ handle: UnsafeMutableRawPointer, _ pcm: UnsafePointer<Int16>, _ count: Int
) -> Bool {
  let player = Unmanaged<LocalPlayer>.fromOpaque(handle).takeUnretainedValue()
  return autoreleasepool { player.append(pcm, count: count) }
}

@_cdecl("ct_player_position")
public func ctPlayerPosition(_ handle: UnsafeMutableRawPointer) -> Int64 {
  let player = Unmanaged<LocalPlayer>.fromOpaque(handle).takeUnretainedValue()
  guard player.engine.isRunning else { return -1 }
  guard let time = player.node.lastRenderTime,
    let played = player.node.playerTime(forNodeTime: time)
  else { return 0 }
  return min(player.scheduled, max(0, played.sampleTime)) / 16
}

@_cdecl("ct_player_destroy")
public func ctPlayerDestroy(_ handle: UnsafeMutableRawPointer) {
  let player = Unmanaged<LocalPlayer>.fromOpaque(handle).takeRetainedValue()
  player.node.stop()
  player.engine.stop()
}
