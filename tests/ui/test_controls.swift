import Carbon.HIToolbox
// Synthetic, in-memory host. No permissions, installed CLIs or recordings.
// xcrun swift tests/ui/test_controls.swift [--wheel] [snapshot-directory]
import Cocoa
import IOKit.hidsystem
import WebKit

let application = NSApplication.shared
var currentCase = "loading"
let arguments = CommandLine.arguments.dropFirst()
let destination = arguments.first { !$0.hasPrefix("--") }.map { URL(fileURLWithPath: $0) }
if let destination {
  try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
}

func source(_ name: String) throws -> String {
  try String(contentsOfFile: "ui/" + name, encoding: .utf8)
}

let checks = try String(contentsOfFile: "tests/ui/controls.js", encoding: .utf8)
let scripts = try [
  "locale.js", "shortcuts.js", "caption-models.js", "translation-picker.js", "welcome.js", "caption-render.js", "app.js",
].map(
  source
).joined(
  separator: "\n")
let mock = """
    window.sent = [];
    window.webkit = {messageHandlers:{cue:{postMessage: value => sent.push(value)}}};
    window.cueDesktop = {post: value => {sent.push(value)}};
  """
let page = try source("index.html")
  .replacingOccurrences(
    of: "</head>", with: "<style>* { transition: none !important; }</style></head>"
  )
  .replacingOccurrences(of: "/*__CUE_TOKENS__*/", with: source("tokens.css"))
  .replacingOccurrences(of: "/*__CUE_STYLE__*/", with: source("controls.css") + "\n" + source("welcome.css") + "\n" + source("caption-render.css") + "\n" + source("style.css"))
  .replacingOccurrences(of: "<!--__CUE_SPEAKER_AVATARS__-->", with: source("speaker-avatars.svg"))
  .replacingOccurrences(of: "/*__CUE_SCRIPT__*/", with: mock + "\n" + scripts + "\n" + checks)

@MainActor
final class ControlsTest: NSObject, WKNavigationDelegate {
  let view: WKWebView = {
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    // The layout matrix runs offscreen. Keep JavaScript and layout active between evaluations.
    if #available(macOS 14.0, *) { config.preferences.inactiveSchedulingPolicy = .none }
    return WKWebView(frame: NSRect(x: 0, y: 0, width: 520, height: 560), configuration: config)
  }()
  var platforms = ["macos", "windows", "linux"]
  var count = 0

  func load() {
    guard let platform = platforms.first else {
      print("Shortcut, model selection and consent checks passed, \(count) layouts")
      exit(0)
    }
    let html =
      platform == "macos"
      ? page
      : page.replacingOccurrences(
        of: "data-theme=\"system\"", with: "data-theme=\"system\" data-desktop=\"\(platform)\"")
    view.loadHTMLString(html, baseURL: nil)
  }

  // Use WebKit's own modifier mapping and scroll hit testing. Deliver events
  // directly to the test view, never to the system event queue.
  func checkNativeEvents() async throws {
    let frame = NSRect(x: 0, y: 0, width: 520, height: 560)
    let window = NSWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    window.ignoresMouseEvents = true
    window.alphaValue = 0.02
    window.contentView = view
    window.orderBack(nil)
    defer {
      window.orderOut(nil)
      window.contentView = nil
    }
    guard
      try await view.evaluateJavaScript("controlScreen('hold','dark',520)") as? String == "ok"
    else { fatalError("Could not open microphone test") }
    _ = try await view.evaluateJavaScript(
      """
      window.sent.length = 0;
      window.shortcutPaint = [];
      for (const event of ['keydown','keyup']) document.addEventListener(event, e => {
        if (e.code === 'AltRight') {
          const mic = document.getElementById('microphone-input');
          window.shortcutPaint.push([mic.dataset.holdState, mic.getAttribute('aria-pressed')].join('/'));
        }
      });
      """)
    for (key, side) in [
      (kVK_Option, NX_DEVICELALTKEYMASK), (kVK_RightOption, NX_DEVICERALTKEYMASK),
    ] {
      for down in [true, false] {
        let event = CGEvent(keyboardEventSource: nil, virtualKey: CGKeyCode(key), keyDown: down)!
        event.type = .flagsChanged
        event.flags = down ? CGEventFlags(rawValue: UInt64(NX_ALTERNATEMASK | side)) : []
        view.flagsChanged(with: NSEvent(cgEvent: event)!)
        try await Task.sleep(nanoseconds: 150_000_000)
      }
    }
    let presses = try await view.evaluateJavaScript(
      "window.sent.map(p=>[p.type,p.session,p.origin,p.held].join('/')).join(',')")
    let paint = try await view.evaluateJavaScript("window.shortcutPaint.join(',')")
    guard presses as? String == "ptt_held/3/window/true,ptt_held/3/window/false",
      paint as? String == "pressed/false,idle/false"
    else {
      print("Unexpected WebKit shortcut", presses ?? "none", paint ?? "no feedback")
      exit(1)
    }
    print("WebKit right Option press and release passed")
    guard
      try await view.evaluateJavaScript("controlScreen('catalog','dark',520)") as? String == "ok"
    else { fatalError("Could not open test catalog") }
    try await Task.sleep(nanoseconds: 150_000_000)
    let steps: [(String, CGScrollEventUnit, Int32)] = [
      (".translation-choice", .pixel, -80), ("#manage-connections", .pixel, -80),
      ("#translation-query", .pixel, -80), ("#captions-tab", .pixel, 80),
      ("#translation-filters", .line, -2), ("#labs-title", .line, 2),
    ]
    for (selector, unit, delta) in steps {
      let rect =
        try await view.evaluateJavaScript(
          """
          (() => {
            const b = document.querySelector('\(selector)').getBoundingClientRect();
            return [b.x + b.width/2, b.y + b.height/2, document.getElementById('translation-menu').scrollTop];
          })()
          """) as! [Double]
      let wheel = CGEvent(
        scrollWheelEvent2Source: nil, units: unit, wheelCount: 1, wheel1: delta, wheel2: 0,
        wheel3: 0)!
      // The generated NSEvent has no window, so its location is already view-local.
      wheel.location = CGPoint(
        x: rect[0], y: NSScreen.screens[0].frame.height - frame.height + rect[1])
      view.scrollWheel(with: NSEvent(cgEvent: wheel)!)
      try await Task.sleep(nanoseconds: 200_000_000)
      let after =
        try await view.evaluateJavaScript("document.getElementById('translation-menu').scrollTop")
        as! Double
      print("Wheel", selector, rect[2], "->", after)
      guard delta < 0 ? after > rect[2] : after < rect[2] else {
        print("Scroll blocked over", selector)
        exit(1)
      }
    }
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    Task {
      let platform = platforms.removeFirst()
      do {
        // Test native hit targets at the initial size before offscreen snapshots
        // resize the view and leave WebKit with a different scrolling tree.
        if platform == "macos", arguments.contains("--wheel") { try await checkNativeEvents() }
        for (width, height, theme) in [
          (520, 560, "light"), (720, 840, "light"), (960, 720, "dark"), (720, 840, "dark"),
        ] {
          view.setFrameSize(NSSize(width: width, height: height))
          for screen in [
            "local", "ready", "preset", "picker", "hold", "held", "micSpeech", "micStalled",
            "micConnecting", "pressed",
            "alwaysQuiet", "alwaysSpeech",
            "shortcut", "labs", "providers",
            "labsEmpty", "labsPaths", "labsInstalled", "labsChecking",
            "labsSingle", "labsFailed", "labsInvalid", "labsPartial", "labsMixed", "labsLogin",
            "labsPending", "linkedLogin",
            "antigravity", "consentAgy", "lostConnection", "lostCatalog",
            "autoLive", "autoWaiting", "autoPicker", "autoLocal", "autoFallback",
            "catalog", "claude", "catalogBottom", "fullCatalog", "favorites",
            "consent", "consentAuto", "consentOptions", "consentReview", "consentSwitch", "review",
            "reviewPicker",
            "connected", "connectedLabs", "connections", "singleProvider",
            "caution", "cautionConfirm",
            "accurate", "accurateMenu",
            "inlineAsr", "inlineMt", "inlineLive", "inlineInstall",
          ] {
            currentCase = "\(platform)-\(screen)-\(theme)-\(width)"
            let result =
              try await view.evaluateJavaScript(
                "controlScreen('\(screen)','\(theme)',\(width))") as? String
            guard result == "ok" else {
              print(platform, width, screen, result ?? "Script failed")
              exit(1)
            }
            count += 1
            if let destination {
              let image = try await view.takeSnapshot(configuration: nil)
              let bitmap = NSBitmapImageRep(data: image.tiffRepresentation!)!
              try bitmap.representation(using: .png, properties: [:])!.write(
                to: destination.appendingPathComponent(
                  "\(platform)-\(width)-\(theme)-\(screen).png"))
            }
          }
        }
        let result =
          try await view.callAsyncJavaScript(
            "return await controlActions()", arguments: [:], in: nil, contentWorld: .page)
          as? String
        guard result == "ok" else {
          print(platform, result ?? "Script failed")
          exit(1)
        }
        load()
      } catch {
        print(platform, (error as NSError).userInfo)
        exit(1)
      }
    }
  }
}
DispatchQueue.main.asyncAfter(deadline: .now() + 90) {
  print("WebKit timeout in controls at", currentCase)
  exit(1)
}
MainActor.assumeIsolated {
  let test = ControlsTest()
  test.view.navigationDelegate = test
  test.load()
  withExtendedLifetime(test) { application.run() }
}
