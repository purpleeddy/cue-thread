import AVFoundation
import AppKit
import CoreAudio
import IOKit
import WebKit

// Unknown lid or device state must never trigger a warning for external inputs.
private func builtInMicrophoneCovered() -> Bool {
  let root = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("IOPMrootDomain"))
  guard root != IO_OBJECT_NULL else { return false }
  defer { IOObjectRelease(root) }
  guard
    IORegistryEntryCreateCFProperty(
      root, "AppleClamshellState" as CFString, kCFAllocatorDefault, 0
    )?.takeRetainedValue() as? Bool == true
  else { return false }

  var address = AudioObjectPropertyAddress(
    mSelector: kAudioHardwarePropertyDefaultInputDevice, mScope: kAudioObjectPropertyScopeGlobal,
    mElement: kAudioObjectPropertyElementMain)
  var input = AudioDeviceID(kAudioObjectUnknown)
  var size = UInt32(MemoryLayout<AudioDeviceID>.size)
  guard
    AudioObjectGetPropertyData(
      AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &input
    ) == noErr, input != kAudioObjectUnknown
  else { return false }
  address.mSelector = kAudioDevicePropertyTransportType
  var transport: UInt32 = 0
  size = UInt32(MemoryLayout<UInt32>.size)
  return AudioObjectGetPropertyData(input, &address, 0, nil, &size, &transport) == noErr
    && transport == kAudioDeviceTransportTypeBuiltIn
}

private typealias CueCallback = @convention(c) (UnsafePointer<CChar>?) -> Void
private var cueWindowController: CueWindowController?

// Rebuild WebKit messages field by field. In particular, only the registered
// native shortcut may announce its scope or send a hold with origin "native".
enum CueMeetingCommand {
  case request([String: Any])
  case hold(UInt64, String, Bool)
  case permission

  init?(_ payload: [String: Any]) {
    func boolean(_ field: String) -> Bool? {
      // NSNumber also casts 0 and 1 to Bool. Require actual JSON booleans.
      guard let number = payload[field] as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID()
      else { return nil }
      return number.boolValue
    }
    func counter(_ field: String) -> UInt64? {
      guard let number = payload[field] as? NSNumber,
        CFGetTypeID(number) == CFNumberGetTypeID(),
        let value = number as? UInt64, value <= 9_007_199_254_740_991
      else { return nil }
      return value
    }
    func modelID(_ id: String) -> Bool {
      id.utf8.count <= 64
        && id.range(of: #"\A[a-z][a-z0-9_-]*\z"#, options: .regularExpression) != nil
    }
    func confirmationToken(_ field: String = "token") -> String? {
      guard let token = payload[field] as? String,
        token.range(of: #"\A[a-f0-9]{64}\z"#, options: .regularExpression) != nil
      else { return nil }
      return token
    }
    guard let type = payload["type"] as? String else { return nil }
    var request: [String: Any] = ["type": type]
    switch type {
    case "set_microphone_mode":
      guard let mode = payload["mode"] as? String, ["off", "always", "hold"].contains(mode)
      else { return nil }
      request["mode"] = mode
    case "edit_ptt":
      guard let editing = boolean("editing") else { return nil }
      request["editing"] = editing
    case "set_speaker_labels":
      guard let enabled = boolean("enabled") else { return nil }
      request["enabled"] = enabled
    case "set_ptt":
      guard let fast = boolean("fast"), let name = payload["key"] as? String,
        CueShortcutKey(name) != nil
      else { return nil }
      request["fast"] = fast
      request["key"] = name
    case "ptt_held":
      guard let session = counter("session"), session > 0,
        let held = boolean("held"), let origin = payload["origin"] as? String,
        ["window", "button"].contains(origin)
      else { return nil }
      self = .hold(session, origin, held)
      return
    case "ptt_permission":
      self = .permission
      return
    case "preview_model_removal", "remove_model_components":
      guard let keys = payload["keys"] as? [String], (1...64).contains(keys.count),
        keys.allSatisfy(modelID), zip(keys, keys.dropFirst()).allSatisfy({ $0 < $1 })
      else { return nil }
      request["keys"] = keys
      if type == "remove_model_components" {
        guard let token = confirmationToken() else { return nil }
        request["token"] = token
      }
    case "remove_profile", "remove_current_profile", "clear_models", "clear_partials", "dismiss_pending":
      guard let token = confirmationToken() else { return nil }
      request["token"] = token
      if type == "clear_models" || type == "clear_partials" || type == "dismiss_pending" { break }
      fallthrough
    case "install_models", "download_models", "pause_install", "resume_install", "cancel_install",
      "resume_test", "verify_models", "trial_models", "benchmark_models", "activate_profile":
      guard let id = payload["id"] as? String, modelID(id) else { return nil }
      request["id"] = id
      if type == "activate_profile", payload["warning_token"] != nil {
        guard let token = confirmationToken("warning_token") else { return nil }
        request["warning_token"] = token
      }
      if type == "install_models", payload["include_speaker"] != nil {
        guard let include = boolean("include_speaker") else { return nil }
        request["include_speaker"] = include
      }
    case "refresh_translation_providers":
      break
    case "connect_translation":
      guard let provider = payload["provider"] as? String,
        ["codex", "claude", "antigravity"].contains(provider),
        let enabled = boolean("enabled")
      else { return nil }
      request["provider"] = provider
      request["enabled"] = enabled
    case "select_translation", "pin_translation", "review_translation":
      guard let id = payload["id"] as? String, id.utf8.count <= 160,
        id.range(of: #"\A[A-Za-z0-9._:/+-]+\z"#, options: .regularExpression) != nil
      else { return nil }
      request["id"] = id
      if type != "pin_translation" {
        guard let confirmed = boolean("confirmed") else { return nil }
        request["confirmed"] = confirmed
      }
      if type == "select_translation" {
        if id.hasPrefix("local:"), payload["warning_token"] != nil {
          guard let token = confirmationToken("warning_token") else { return nil }
          request["warning_token"] = token
        }
        if payload["consent_version"] != nil {
          guard let version = counter("consent_version") else { return nil }
          request["consent_version"] = version
        }
        if payload["effort"] != nil {
          guard let effort = payload["effort"] as? String, effort.utf8.count <= 32,
            effort.isEmpty
              || effort.range(
                of: #"\A[a-z][a-z0-9]*(?:[-_][a-z0-9]+)*\z"#, options: .regularExpression) != nil
          else { return nil }
          request["effort"] = effort
        }
        if payload["automatic"] != nil {
          guard let automatic = boolean("automatic") else { return nil }
          request["automatic"] = automatic
        }
      }
      if type == "review_translation" {
        for key in ["caption", "version"] {
          guard let value = payload[key] as? String, value.utf8.count <= 20,
            value.utf8.allSatisfy({ (48...57).contains($0) }), UInt64(value) != nil
          else { return nil }
          request[key] = value
        }
      }
    default:
      return nil
    }
    self = .request(request)
  }
}

final class CueTitleDragView: NSView {
  private static let windowButtons: [NSWindow.ButtonType] = [
    .closeButton, .miniaturizeButton, .zoomButton,
  ]
  private var viewport = NSSize.zero
  private var headerBottom: CGFloat = 0
  private var settingsButton = NSRect.zero

  override var isFlipped: Bool { true }

  func update(_ body: Any) {
    headerBottom = 0
    guard let layout = body as? [String: CGFloat],
      let width = layout["width"], let height = layout["height"],
      let bottom = layout["bottom"], let x = layout["settingsX"],
      let y = layout["settingsY"], let w = layout["settingsWidth"],
      let h = layout["settingsHeight"],
      [width, height, bottom, x, y, w, h].allSatisfy(\.isFinite),
      width > 0, height > 0, bottom > 0, bottom <= height,
      x >= 0, y >= 0, w > 0, h > 0
    else { return }
    viewport = NSSize(width: width, height: height)
    headerBottom = bottom
    settingsButton = NSRect(x: x, y: y, width: w, height: h)
  }

  override func hitTest(_ point: NSPoint) -> NSView? {
    guard let window, window.isMovable, !window.styleMask.contains(.fullScreen),
      abs(viewport.width - bounds.width) <= 1,
      abs(viewport.height - bounds.height) <= 1
    else { return nil }
    let local = convert(point, from: superview)
    // Leave the window edge to AppKit for resizing.
    guard bounds.insetBy(dx: 4, dy: 4).contains(local), local.y < headerBottom,
      !settingsButton.contains(local)
    else { return nil }
    for kind in Self.windowButtons {
      if let button = window.standardWindowButton(kind), !button.isHidden,
        button.convert(button.bounds, to: self).contains(local)
      {
        return nil
      }
    }
    return self
  }

  override func mouseDown(with event: NSEvent) {
    window?.performDrag(with: event)
  }

  override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

private final class CueWindowController: NSObject, NSApplicationDelegate, NSWindowDelegate,
  WKScriptMessageHandler, WKNavigationDelegate, WKUIDelegate
{
  private let html: String
  private let companion: Bool
  private let callback: CueCallback
  private lazy var shortcut = CueShortcut(
    preview: { [weak self] session, key, down in
      guard let self, self.interfaceReady else { return }
      self.webView?.callAsyncJavaScript(
        "window.cueShortcutPreview?.(session, key, down);",
        arguments: ["session": session, "key": key, "down": down], in: nil, in: .page,
        completionHandler: nil)
    },
    send: { [weak self] in self?.post($0) })
  private var window: NSWindow?
  private var webView: WKWebView?
  private var interfaceReady = false
  private var titleDragView: CueTitleDragView?
  private let acceptedMessages: Set<String> = [
    "ready", "start", "stop", "share_chrome", "cancel_to_home", "toggle_system", "toggle_microphone",
    "load_older_captions", "load_newer_captions", "pause_caption_follow", "show_latest_captions",
    "analyze_device", "refresh_model_catalog", "clear_performance", "reveal_models", "set_theme",
    "choose_model_folder", "restore_model_folder",
    "open_permissions", "open_microphone_permissions", "refresh", "retry_system",
    "retry_microphone",
    "prepare_session", "open_library", "set_language", "set_bilingual", "save_vocabulary", "save_session",
    "open_session", "reveal_session", "trash_session",
    "set_recording", "set_recording_default", "set_audio_included", "trash_audio", "recover_audio",
    "play_audio", "pause_audio", "follow_audio",
  ]

  private var theme: String {
    let value = UserDefaults.standard.string(forKey: "CueThread.theme") ?? "system"
    // The black theme merged into dark, so a saved black choice opens as dark.
    if value == "black" { return "dark" }
    return ["light", "dark"].contains(value) ? value : "system"
  }

  private func applyTheme(_ value: String) {
    switch value {
    case "system": window?.appearance = nil
    case "light": window?.appearance = NSAppearance(named: .aqua)
    default: window?.appearance = NSAppearance(named: .darkAqua)
    }
    // Match --surface-canvas in ui/tokens.css so a resize never shows another color.
    // A chosen theme gets a fixed color; only the system theme follows the appearance.
    let light = NSColor(srgbRed: 0xf9 / 255.0, green: 0xf9 / 255.0, blue: 0xf9 / 255.0, alpha: 1)
    let dark = NSColor(srgbRed: 0x0c / 255.0, green: 0x0c / 255.0, blue: 0x0c / 255.0, alpha: 1)
    let canvas: NSColor
    switch value {
    case "dark": canvas = dark
    case "light": canvas = light
    default:
      canvas = NSColor(name: nil) { appearance in
        appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light
      }
    }
    window?.backgroundColor = canvas
    webView?.underPageBackgroundColor = canvas
  }

  private func loadInterface() {
    let source = html.replacingOccurrences(
      of: #"<html lang="ko" data-theme="system""#, with: "<html lang=\"ko\" data-theme=\"\(theme)\""
    )
    webView?.loadHTMLString(source, baseURL: nil)
  }

  init(html: String, callback: @escaping CueCallback, companion: Bool) {
    self.html = html
    self.callback = callback
    self.companion = companion
    super.init()
  }

  func applicationDidFinishLaunching(_ notification: Notification) {
    let configuration = WKWebViewConfiguration()
    configuration.userContentController.add(self, name: "cue")
    configuration.userContentController.add(self, name: "cueTitleBar")
    configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
    configuration.websiteDataStore = .nonPersistent()
    let view = WKWebView(frame: .zero, configuration: configuration)
    view.navigationDelegate = self
    view.uiDelegate = self
    view.allowsBackForwardNavigationGestures = false
    view.underPageBackgroundColor = NSColor.windowBackgroundColor
    view.autoresizingMask = [.width, .height]
    let minimum = NSSize(width: 520, height: 560)
    let available = NSScreen.main?.visibleFrame.size ?? NSSize(width: 720, height: 840)
    let initial = NSSize(
      width: max(minimum.width, min(720, available.width)),
      height: max(minimum.height, min(840, available.height)))
    let window = NSWindow(
      contentRect: NSRect(origin: .zero, size: initial),
      styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
      backing: .buffered, defer: false)
    window.title = "CueThread"
    window.titleVisibility = .hidden
    window.titlebarAppearsTransparent = true
    window.titlebarSeparatorStyle = .none
    window.minSize = minimum
    window.isReleasedWhenClosed = false
    window.backgroundColor = NSColor.windowBackgroundColor
    window.delegate = self
    let content = NSView(frame: window.contentView?.bounds ?? .zero)
    view.frame = content.bounds
    let titleDragView = CueTitleDragView(frame: content.bounds)
    titleDragView.autoresizingMask = [.width, .height]
    content.addSubview(view)
    content.addSubview(titleDragView)
    window.contentView = content
    window.center()
    window.setFrameAutosaveName("CueThread.MainWindow")
    self.window = window
    self.webView = view
    self.titleDragView = titleDragView
    makeMenu()
    applyTheme(theme)
    loadInterface()
    if companion {
      // Starting translation from a tab must leave the browser in front.
      window.orderBack(nil)
    } else {
      window.makeKeyAndOrderFront(nil)
      NSApp.activate(ignoringOtherApps: true)
    }
  }

  private var englishUI = false

  private func makeMenu() {
    func label(_ ko: String, _ en: String) -> String { englishUI ? en : ko }
    let menu = NSMenu()
    let appItem = NSMenuItem()
    let appMenu = NSMenu(title: "CueThread")
    appMenu.addItem(
      withTitle: label("CueThread에 관하여", "About CueThread"),
      action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
    appMenu.addItem(.separator())
    let settings = NSMenuItem(title: label("설정…", "Settings…"), action: #selector(openSettings), keyEquivalent: ",")
    settings.target = self
    appMenu.addItem(settings)
    appMenu.addItem(.separator())
    appMenu.addItem(
      withTitle: label("CueThread 가리기", "Hide CueThread"), action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
    let hideOthers = NSMenuItem(
      title: label("기타 가리기", "Hide Others"), action: #selector(NSApplication.hideOtherApplications(_:)),
      keyEquivalent: "h")
    hideOthers.keyEquivalentModifierMask = [.command, .option]
    appMenu.addItem(hideOthers)
    appMenu.addItem(
      withTitle: label("모두 보기", "Show All"), action: #selector(NSApplication.unhideAllApplications(_:)),
      keyEquivalent: "")
    appMenu.addItem(.separator())
    appMenu.addItem(
      withTitle: label("CueThread 종료", "Quit CueThread"), action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
    appItem.submenu = appMenu
    menu.addItem(appItem)
    let editItem = NSMenuItem()
    let editMenu = NSMenu(title: label("편집", "Edit"))
    editMenu.addItem(withTitle: label("복사", "Copy"), action: #selector(NSText.copy(_:)), keyEquivalent: "c")
    editMenu.addItem(
      withTitle: label("전체 선택", "Select All"), action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
    editItem.submenu = editMenu
    menu.addItem(editItem)
    let windowItem = NSMenuItem()
    let windowMenu = NSMenu(title: label("윈도우", "Window"))
    windowMenu.addItem(
      withTitle: label("최소화", "Minimize"), action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m")
    windowMenu.addItem(
      withTitle: label("확대/축소", "Zoom"), action: #selector(NSWindow.performZoom(_:)), keyEquivalent: "")
    windowItem.submenu = windowMenu
    menu.addItem(windowItem)
    NSApp.mainMenu = menu
    NSApp.windowsMenu = windowMenu
  }

  @objc private func openSettings() {
    webView?.evaluateJavaScript(
      "document.getElementById('settings-button').click()", completionHandler: nil)
  }

  func userContentController(
    _ userContentController: WKUserContentController, didReceive message: WKScriptMessage
  ) {
    guard message.frameInfo.isMainFrame else { return }
    if message.name == "cueTitleBar" {
      titleDragView?.update(message.body)
      return
    }
    guard message.name == "cue", let payload = message.body as? [String: Any],
      let type = payload["type"] as? String
    else { return }
    if let command = CueMeetingCommand(payload) {
      switch command {
      case .request(let request):
        post(request)
      case .hold(let session, let origin, let down):
        guard !down || (NSApp.isActive && window?.isKeyWindow == true) else { return }
        shortcut.webHeld(session: session, origin: origin, down: down)
      case .permission:
        guard NSApp.isActive, window?.isKeyWindow == true else { return }
        shortcut.requestPermission()
      }
      return
    }
    guard acceptedMessages.contains(type) else { return }
    if type == "ready" { interfaceReady = true }
    if type == "ready" || type == "refresh" { updateMicrophoneAccess() }
    var request: [String: Any] = ["type": type]
    switch type {
    case "choose_model_folder":
      let panel = NSOpenPanel()
      panel.canChooseFiles = false
      panel.canChooseDirectories = true
      panel.canCreateDirectories = true
      panel.prompt = englishUI ? "Choose" : "선택"
      panel.message = englishUI
        ? "CueThread will create a CueThread Models folder here. Existing files will be kept."
        : "선택한 위치에 CueThread Models 폴더를 만듭니다. 기존 파일은 유지됩니다."
      guard panel.runModal() == .OK, let url = panel.url,
        (try? url.resourceValues(forKeys: [.volumeIsLocalKey]).volumeIsLocal) == true
      else { return }
      request["parent"] = url.path
    case "set_theme":
      guard let value = payload["theme"] as? String, ["dark", "light", "system"].contains(value)
      else { return }
      UserDefaults.standard.set(value, forKey: "CueThread.theme")
      applyTheme(value)
      return
    case "open_session", "trash_session":
      guard let id = payload["id"] as? String, id.utf8.count <= 64 else { return }
      request["id"] = id
    case "recover_audio":
      guard let discard = payload["discard"] as? Bool else { return }
      request["discard"] = discard
    case "play_audio":
      guard let id = payload["caption_id"] as? String, id.utf8.count <= 64 else { return }
      for key in ["position_ms", "speed", "mask", "caption_id", "captions_only"] {
        request[key] = payload[key]
      }
    case "set_bilingual", "set_recording", "set_recording_default", "set_audio_included",
      "follow_audio":
      guard let enabled = payload["enabled"] as? Bool else { return }
      request["enabled"] = enabled
    case "set_language":
      guard let target = payload["target"] as? String, ["en", "ko"].contains(target),
        let recognition = payload["recognition"] as? String, ["auto", "en", "ko"].contains(recognition),
        let locale = payload["locale"] as? String, ["system", "en", "ko"].contains(locale),
        let original = payload["show_original"] as? Bool
      else { return }
      request["target"] = target
      request["recognition"] = recognition
      request["locale"] = locale
      request["show_original"] = original
    case "save_vocabulary":
      guard let value = payload["vocabulary"] as? [String: Any],
        let enabled = value["enabled"] as? Bool,
        let terms = value["terms"] as? [[String]], terms.count <= 8,
        terms.allSatisfy({ $0.count == 2 && $0.allSatisfy { $0.utf8.count <= 256 } })
      else { return }
      request["vocabulary"] = ["enabled": enabled, "terms": terms] as [String: Any]
    case "save_session":
      guard let title = payload["title"] as? String, title.utf8.count <= 640 else { return }
      request["title"] = title
    default:
      break
    }
    post(request)
  }

  private func post(_ request: [String: Any]) {
    guard let encoded = try? JSONSerialization.data(withJSONObject: request),
      let string = String(data: encoded, encoding: .utf8)
    else { return }
    string.withCString { callback($0) }
  }

  // Read-only. The capture lane alone requests access after explicit input selection.
  private var lastMicrophoneState: String?
  private var microphoneMonitor: Timer?
  private var lastCovered: Bool?

  private func monitorMicrophone(_ enabled: Bool) {
    if !enabled {
      microphoneMonitor?.invalidate()
      microphoneMonitor = nil
    } else if microphoneMonitor == nil {
      // Closing the lid with an external screen can leave the audio route unchanged.
      microphoneMonitor = Timer.scheduledTimer(withTimeInterval: 1.5, repeats: true) {
        [weak self] _ in
        self?.updateMicrophoneAccess(onlyIfChanged: true)
      }
      microphoneMonitor?.tolerance = 0.25
    }
  }

  private func updateMicrophoneAccess(onlyIfChanged: Bool = false) {
    let covered = builtInMicrophoneCovered()
    if onlyIfChanged && covered == lastCovered { return }
    lastCovered = covered
    let status: String
    switch AVCaptureDevice.authorizationStatus(for: .audio) {
    case .authorized: status = "authorized"
    case .denied: status = "denied"
    case .restricted: status = "restricted"
    case .notDetermined: status = "undetermined"
    @unknown default: status = "unknown"
    }
    webView?.callAsyncJavaScript(
      "window.cueMicrophoneAccess?.(status, covered);",
      arguments: ["status": status, "covered": covered], in: nil, in: .page, completionHandler: nil)
  }

  func applicationDidBecomeActive(_ notification: Notification) {
    updateMicrophoneAccess()
    shortcut.refresh()
  }

  func windowDidResignKey(_ notification: Notification) {
    shortcut.releaseWindow()
  }

  func applicationDidResignActive(_ notification: Notification) {
    shortcut.releaseWindow()
  }

  func send(_ json: String) {
    guard let data = json.data(using: .utf8),
      let object = try? JSONSerialization.jsonObject(with: data),
      let snapshot = object as? [String: Any]
    else { return }
    if let language = snapshot["language"] as? [String: Any],
      let locale = language["locale"] as? String
    {
      let english = locale == "en" || (locale == "system" && !ctPrefersKorean())
      if englishUI != english {
        englishUI = english
        makeMenu()
      }
    }
    if interfaceReady, let ptt = snapshot["ptt"] as? [String: Any] { shortcut.configure(ptt) }
    if let inputs = snapshot["inputs"] as? [String: Any],
      let mic = inputs["microphone"] as? [String: Any],
      let state = mic["state"] as? String, state != lastMicrophoneState
    {
      monitorMicrophone(mic["enabled"] as? Bool == true)
      lastMicrophoneState = state
      updateMicrophoneAccess()
    }
    // Arguments are passed as data, never interpolated into JavaScript source.
    webView?.callAsyncJavaScript(
      "if (typeof window.cueReceive === 'function') window.cueReceive(snapshot);",
      arguments: ["snapshot": snapshot], in: nil, in: .page, completionHandler: nil)
  }

  func webView(
    _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
    decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
  ) {
    if navigationAction.navigationType == .other,
      navigationAction.request.url?.absoluteString == "about:blank"
    {
      decisionHandler(.allow)
    } else {
      decisionHandler(.cancel)
    }
  }

  func webView(
    _ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
    for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures
  ) -> WKWebView? { nil }
  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    // Live snapshots can still arrive before the replacement page is ready.
    interfaceReady = false
    shortcut.configure([:])
    titleDragView?.update(NSNull())
    loadInterface()
  }
  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
  func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
    ctWindowStop()
    return .terminateCancel
  }
  func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool
  {
    if !flag { window?.makeKeyAndOrderFront(nil) }
    return true
  }

  func close() {
    shortcut.close()
    webView?.configuration.userContentController.removeScriptMessageHandler(forName: "cue")
    webView?.configuration.userContentController.removeScriptMessageHandler(forName: "cueTitleBar")
    webView?.navigationDelegate = nil
    webView?.uiDelegate = nil
    window?.delegate = nil
    window?.close()
    webView = nil
    titleDragView = nil
    window = nil
  }
}

@_cdecl("ct_window_run")
public func ctWindowRun(
  _ html: UnsafePointer<CChar>?,
  _ callback: @escaping @convention(c) (UnsafePointer<CChar>?) -> Void,
  _ companion: Bool
) {
  guard let html else { return }
  precondition(Thread.isMainThread, "ct_window_run must run on the main thread")
  let application = NSApplication.shared
  application.setActivationPolicy(.regular)
  let controller = CueWindowController(
    html: String(cString: html), callback: callback, companion: companion)
  cueWindowController = controller
  application.delegate = controller
  application.run()
  application.delegate = nil
  controller.close()
  cueWindowController = nil
}

// Both closing the window and disconnecting Chrome return through ctWindowRun.
@_cdecl("ct_window_stop")
public func ctWindowStop() {
  DispatchQueue.main.async {
    guard cueWindowController != nil else { return }
    NSApp.stop(nil)
    if let wake = NSEvent.otherEvent(
      with: .applicationDefined, location: .zero, modifierFlags: [],
      timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: 0, context: nil, subtype: 0,
      data1: 0, data2: 0)
    {
      NSApp.postEvent(wake, atStart: false)
    }
  }
}

@_cdecl("ct_window_send")
public func ctWindowSend(_ json: UnsafePointer<CChar>?) {
  guard let json else { return }
  let copy = String(cString: json)
  DispatchQueue.main.async { cueWindowController?.send(copy) }
}

@_cdecl("ct_open_audio_settings")
public func ctOpenAudioSettings() {
  DispatchQueue.main.async {
    let candidates = [
      "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture",
      "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
    ]
    for candidate in candidates {
      if let url = URL(string: candidate), NSWorkspace.shared.open(url) { break }
    }
  }
}

@_cdecl("ct_open_microphone_settings")
public func ctOpenMicrophoneSettings() {
  DispatchQueue.main.async {
    if let url = URL(
      string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
    {
      NSWorkspace.shared.open(url)
    }
  }
}

@_cdecl("ct_session_timestamp")
public func ctSessionTimestamp(
  _ epochMs: UInt64, _ output: UnsafeMutablePointer<CChar>?, _ capacity: Int
) -> Int {
  guard let output else { return 0 }
  let formatter = DateFormatter()
  formatter.locale = Locale(identifier: "en_US_POSIX")
  formatter.calendar = Calendar(identifier: .gregorian)
  formatter.dateFormat = "yyyy-MM-dd_HH-mm-ss"
  let bytes = Array(
    formatter.string(from: Date(timeIntervalSince1970: Double(epochMs) / 1000)).utf8)
  guard bytes.count == 19, capacity >= bytes.count else { return 0 }
  for (index, byte) in bytes.enumerated() { output[index] = CChar(bitPattern: byte) }
  return bytes.count
}

@_cdecl("ct_reveal_record")
public func ctRevealRecord(_ path: UnsafePointer<CChar>?) {
  guard let path else { return }
  let url = URL(fileURLWithPath: String(cString: path), isDirectory: true)
  DispatchQueue.main.async { NSWorkspace.shared.activateFileViewerSelecting([url]) }
}

@_cdecl("ct_trash_record")
public func ctTrashRecord(_ path: UnsafePointer<CChar>?) -> Int32 {
  guard let path else { return 0 }
  let url = URL(fileURLWithPath: String(cString: path), isDirectory: true)
  do {
    try FileManager.default.trashItem(at: url, resultingItemURL: nil)
    return 1
  } catch {
    return 0
  }
}

private let recordingPreference = "CueThread.recordByDefault"

@_cdecl("ct_prefers_korean")
public func ctPrefersKorean() -> Bool {
  Locale.preferredLanguages.first?.split(separator: "-").first == "ko"
}

@_cdecl("ct_recording_default")
public func ctRecordingDefault() -> Bool {
  UserDefaults.standard.object(forKey: recordingPreference) as? Bool ?? true
}

@_cdecl("ct_save_recording_default")
public func ctSaveRecordingDefault(_ enabled: Bool) {
  UserDefaults.standard.set(enabled, forKey: recordingPreference)
}
