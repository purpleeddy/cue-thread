// Exercise both ends of the macOS host connection without a microphone or installed models.
import AppKit
import Foundation

struct Failure: Error {
  let message: String
  init(_ message: String) { self.message = message }
}

func wait(until done: () -> Bool) throws {
  let limit = Date(timeIntervalSinceNow: 10)
  while !done() {
    guard Date() < limit else { throw Failure("The host did not respond in time") }
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.02))
  }
}

func check(_ binary: URL, origin: String, stop: Bool, closeWindow: Bool) throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
  defer { try? FileManager.default.removeItem(at: directory) }
  let child = Process(), input = Pipe(), output = Pipe()
  child.executableURL = binary
  child.arguments = ["--chrome-host", origin]
  child.environment = ["HOME": directory.path, "CUETHREAD_MODEL_HOME": directory.path + "/models"]
  child.standardInput = input
  child.standardOutput = output
  try child.run()
  defer { if child.isRunning { child.terminate() } }

  func send(_ message: [String: Any]) throws {
    let bytes = try JSONSerialization.data(withJSONObject: message)
    var count = UInt32(bytes.count).littleEndian
    let prefix = withUnsafeBytes(of: &count) { Data($0) }
    try input.fileHandleForWriting.write(contentsOf: prefix + bytes)
  }

  try send(["type": "hello", "version": 1])
  try send(["type": "mirror", "target": "ko"])
  var expected = ["ready", "started"]
  if stop {
    try send(["type": "stop"])
    expected.append("stopped")
  }
  if closeWindow {
    let pid = child.processIdentifier
    try wait { NSRunningApplication(processIdentifier: pid)?.isFinishedLaunching == true }
    guard let app = NSRunningApplication(processIdentifier: pid),
          app.executableURL?.resolvingSymlinksInPath().path == binary.path,
          child.isRunning, app.terminate()
    else { throw Failure("Could not quit the test host") }
    expected.append("closed")
  } else {
    try input.fileHandleForWriting.close()
  }
  // Keep stdin open during a window close. The reader must not block app exit.
  try wait { !child.isRunning }
  guard child.terminationReason == .exit, child.terminationStatus == 0 else {
    throw Failure("Unexpected host exit status \(child.terminationStatus)")
  }
  var bytes = output.fileHandleForReading.readDataToEndOfFile()
  var replies = [String]()
  while bytes.count >= 4 {
    let size = Int(bytes.prefix(4).withUnsafeBytes { $0.loadUnaligned(as: UInt32.self).littleEndian })
    bytes.removeFirst(4)
    guard bytes.count >= size,
          let frame = try JSONSerialization.jsonObject(with: bytes.prefix(size)) as? [String: Any],
          let type = frame["type"] as? String
    else { throw Failure("Invalid host reply") }
    replies.append(type)
    bytes.removeFirst(size)
  }
  guard bytes.isEmpty && replies == expected else {
    throw Failure("Expected \(expected), received \(replies)")
  }
}

do {
  guard CommandLine.arguments.count == 3 else { throw Failure("Pass the host executable and extension origin") }
  let binary = URL(fileURLWithPath: CommandLine.arguments[1]).resolvingSymlinksInPath()
  for closeWindow in [false, true] {
    for stop in [false, true] {
      try check(binary, origin: CommandLine.arguments[2], stop: stop, closeWindow: closeWindow)
    }
  }
  print("Host disconnect and window close passed during and after a session.")
} catch {
  print(error)
  exit(1)
}
