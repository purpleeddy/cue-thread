import AppKit
import Carbon.HIToolbox
import IOKit.hidsystem

struct CueShortcutKey: Equatable {
  let name: String
  let label: String
  let code: CGKeyCode
  let modifiers: CGEventFlags
  private let rightMask: UInt64?
  private static let sidedModifiers = UInt64(
    NX_DEVICELALTKEYMASK | NX_DEVICERALTKEYMASK | NX_DEVICELCTLKEYMASK | NX_DEVICERCTLKEYMASK
      | NX_DEVICELCMDKEYMASK | NX_DEVICERCMDKEYMASK | NX_DEVICELSHIFTKEYMASK
      | NX_DEVICERSHIFTKEYMASK)

  var needsMonitoring: Bool { rightMask != nil }

  init?(_ name: String) {
    guard name.utf8.count <= 12 else { return nil }
    self.name = name
    switch name {
    case "AltRight":
      label = "오른쪽 Option"
      code = CGKeyCode(kVK_RightOption)
      modifiers = .maskAlternate
      rightMask = UInt64(NX_DEVICERALTKEYMASK)
    case "ControlRight":
      label = "오른쪽 Control"
      code = CGKeyCode(kVK_RightControl)
      modifiers = .maskControl
      rightMask = UInt64(NX_DEVICERCTLKEYMASK)
    case "MetaRight":
      label = "오른쪽 Command"
      code = CGKeyCode(kVK_RightCommand)
      modifiers = .maskCommand
      rightMask = UInt64(NX_DEVICERCMDKEYMASK)
    default:
      let keys = [
        kVK_F1, kVK_F2, kVK_F3, kVK_F4, kVK_F5, kVK_F6, kVK_F7, kVK_F8, kVK_F9, kVK_F10,
        kVK_F11, kVK_F12, kVK_F13, kVK_F14, kVK_F15, kVK_F16, kVK_F17, kVK_F18, kVK_F19, kVK_F20,
      ]
      let shifted = name.hasPrefix("Shift+")
      let prefix = shifted ? "Shift+F" : "F"
      guard name.hasPrefix(prefix), let number = Int(name.dropFirst(prefix.count)),
        (1...keys.count).contains(number), name == prefix + String(number)
      else { return nil }
      code = CGKeyCode(keys[number - 1])
      label = name
      modifiers = shifted ? .maskShift : []
      rightMask = nil
    }
  }

  func matches(_ flags: CGEventFlags) -> Bool {
    guard flags.intersection([.maskAlternate, .maskCommand, .maskControl, .maskShift]) == modifiers
    else { return false }
    // A right modifier must be alone. Some keyboards omit all side bits,
    // in which case the event's key code distinguishes the two sides.
    guard let rightMask else { return true }
    let sides = flags.rawValue & Self.sidedModifiers
    return !flags.contains(.maskSecondaryFn) && (sides == 0 || sides == rightMask)
  }

  func isModifierPress(code: Int64, flags: CGEventFlags) -> Bool {
    needsMonitoring && code == Int64(self.code) && matches(flags)
  }

  func isPressed(flags: CGEventFlags, keyDown: @autoclosure () -> Bool) -> Bool {
    // A modifier can be present in the live flags even if keyState is false.
    // The shared Option/Control/Command flag alone never proves a right press.
    guard matches(flags) else { return false }
    if let rightMask, flags.rawValue & rightMask != 0 { return true }
    return keyDown()
  }

  var isPressed: Bool {
    isPressed(
      flags: CGEventSource.flagsState(.combinedSessionState),
      keyDown: CGEventSource.keyState(.combinedSessionState, key: code))
  }
}

// Give normal Option/Control/Command chords time to arrive before starting
// the microphone. A release or another key cancels even a pending press.
final class CueModifierDelay {
  private var timer: Timer?

  func begin(_ press: @escaping () -> Void) {
    guard timer == nil else { return }
    let timer = Timer(timeInterval: 0.08, repeats: false) { [weak self] _ in
      guard let self else { return }
      self.timer = nil
      press()
    }
    RunLoop.main.add(timer, forMode: .common)
    self.timer = timer
  }

  func cancel() {
    timer?.invalidate()
    timer = nil
  }
}

// A native key can light up the button before it qualifies as a microphone
// hold. Only the held callback reaches the capture pipeline.
final class CueShortcutPress {
  typealias Preview = (UInt64, String, Bool) -> Void

  private let preview: Preview
  private let held: (Bool) -> Void
  private let isPressed: (CueShortcutKey) -> Bool
  private let modifier = CueModifierDelay()
  private var active: (session: UInt64, key: CueShortcutKey)?
  private var releaseMonitor: Timer?

  init(
    isPressed: @escaping (CueShortcutKey) -> Bool = { $0.isPressed },
    preview: @escaping Preview, held: @escaping (Bool) -> Void
  ) {
    self.isPressed = isPressed
    self.preview = preview
    self.held = held
  }

  func begin(session: UInt64, key: CueShortcutKey) {
    guard session != 0, active == nil else { return }
    active = (session, key)
    preview(session, key.name, true)
    if key.needsMonitoring {
      modifier.begin { [weak self] in
        guard let self else { return }
        if self.isPressed(key) { self.hold(key) } else { self.cancel() }
      }
    } else {
      hold(key)
    }
  }

  private func hold(_ key: CueShortcutKey) {
    // A lost key-up (for example on entering Secure Input) must close
    // the microphone even if the tap never receives another event.
    let timer = Timer(timeInterval: 0.12, repeats: true) { [weak self] _ in
      if let self, !self.isPressed(key) { self.cancel() }
    }
    RunLoop.main.add(timer, forMode: .common)
    releaseMonitor = timer
    held(true)
  }

  func cancel() {
    guard let active else { return }
    self.active = nil
    modifier.cancel()
    let wasHeld = releaseMonitor != nil
    releaseMonitor?.invalidate()
    releaseMonitor = nil
    preview(active.session, active.key.name, false)
    if wasHeld { held(false) }
  }
}

// AppKit, the Carbon handler and the passive tap all run on the main thread.
// The window owns this instance until close() has removed both C callbacks.
final class CueShortcut: NSObject {
  private struct Binding: Equatable {
    let session: UInt64
    let key: CueShortcutKey
    let fast: Bool
  }

  private static let locks: [Notification.Name: Notification.Name] = [
    NSWorkspace.didWakeNotification: NSWorkspace.willSleepNotification,
    NSWorkspace.screensDidWakeNotification: NSWorkspace.screensDidSleepNotification,
    NSWorkspace.sessionDidBecomeActiveNotification: NSWorkspace.sessionDidResignActiveNotification,
    Notification.Name("com.apple.screenIsUnlocked"): Notification.Name("com.apple.screenIsLocked"),
  ]

  private let send: ([String: Any]) -> Void
  private let canMonitor: () -> Bool
  private let preview: CueShortcutPress.Preview
  private lazy var nativePress = CueShortcutPress(preview: preview) { [weak self] down in
    self?.setHeld(down, origin: "native")
  }
  private var binding: Binding?
  private var lastReport: [String: String]?
  private var suspended = Set<Notification.Name>()
  private var held = Set<String>()
  private var tap: CFMachPort?
  private var hotKey: EventHotKeyRef?
  private var handler: EventHandlerRef?
  private var hotKeyID = EventHotKeyID(signature: 0x4375_5054, id: 0)  // CuPT

  init(
    canMonitor: @escaping () -> Bool = CGPreflightListenEventAccess,
    preview: @escaping CueShortcutPress.Preview = { _, _, _ in },
    send: @escaping ([String: Any]) -> Void
  ) {
    self.canMonitor = canMonitor
    self.preview = preview
    self.send = send
    super.init()
    for (wake, sleep) in Self.locks {
      let center: NotificationCenter =
        sleep.rawValue.hasPrefix("com.apple.screen")
        ? DistributedNotificationCenter.default() : NSWorkspace.shared.notificationCenter
      for name in [wake, sleep] {
        center.addObserver(self, selector: #selector(powerChanged), name: name, object: nil)
      }
    }
  }

  func close() {
    NSWorkspace.shared.notificationCenter.removeObserver(self)
    DistributedNotificationCenter.default().removeObserver(self)
    unregister()
    binding = nil
  }

  func configure(_ ptt: [String: Any]) {
    var next: Binding?
    if ptt["mode"] as? String == "hold", let session = ptt["session"] as? UInt64,
      let name = ptt["key"] as? String, let key = CueShortcutKey(name),
      let fast = ptt["fast"] as? Bool
    {
      next = Binding(session: session, key: key, fast: fast)
    }
    guard binding != next else { return }
    unregister()
    binding = next
    if next == nil { lastReport = nil }
    register()
  }

  func requestPermission() {
    guard let binding else { return }
    if binding.key.needsMonitoring, !canMonitor(), !CGRequestListenEventAccess(),
      let url = URL(
        string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
    {
      NSWorkspace.shared.open(url)
    }
    refresh()
  }

  func refresh() {
    guard let binding,
      lastReport?["scope"] == "window"
        || (binding.key.needsMonitoring && !canMonitor())
        || tap.map({ !CGEvent.tapIsEnabled(tap: $0) }) == true
    else { return }
    unregister()
    register()
  }

  @objc private func powerChanged(_ event: Notification) {
    if let sleep = Self.locks[event.name] {
      if suspended.remove(sleep) != nil, suspended.isEmpty { register() }
    } else {
      suspended.insert(event.name)
      unregister()
    }
  }

  private func register() {
    guard let binding, suspended.isEmpty else { return }
    let key = binding.key
    // Preserve a registration conflict until a live attempt succeeds.
    if binding.session == 0, !key.needsMonitoring, lastReport?["key"] == key.name { return }
    var reason = ""
    // Before listening, only check existing consent. Never reserve a function
    // key or create a global event tap while no meeting is running.
    if key.needsMonitoring && !canMonitor() {
      reason = "다른 앱에서도 쓰려면 시스템 설정의 ‘개인정보 보호 및 보안 → 입력 모니터링’에서 CueThread를 허용하세요."
    } else if binding.session != 0 {
      if key.needsMonitoring {
        if !installTap() { reason = "전역 키를 감지할 수 없습니다. 입력 모니터링 권한을 확인하거나 기능 키를 선택하세요." }
      } else if !installHotKey(key) {
        reason = "단축키를 등록할 수 없습니다. 다른 앱이나 시스템과 겹치지 않는 기능 키를 선택하세요."
      }
    }
    let report = [
      "type": "ptt_shortcut", "key": key.name, "label": key.label,
      "scope": reason.isEmpty ? "global" : "window", "reason": reason,
    ]
    guard lastReport != report else { return }
    lastReport = report
    send(report)
  }

  private func unregister() {
    releaseAll()
    if let tap { CFMachPortInvalidate(tap) }
    tap = nil
    if let hotKey { UnregisterEventHotKey(hotKey) }
    hotKey = nil
    if let handler { RemoveEventHandler(handler) }
    handler = nil
  }

  private func installTap() -> Bool {
    let mask =
      (CGEventMask(1) << CGEventType.flagsChanged.rawValue)
      | (CGEventMask(1) << CGEventType.keyDown.rawValue)
    guard
      let port = CGEvent.tapCreate(
        tap: .cgSessionEventTap, place: .tailAppendEventTap, options: .listenOnly,
        eventsOfInterest: mask,
        callback: { _, type, event, context in
          if let context {
            Unmanaged<CueShortcut>.fromOpaque(context).takeUnretainedValue().handle(type, event)
          }
          return Unmanaged.passUnretained(event)
        }, userInfo: Unmanaged.passUnretained(self).toOpaque()),
      let source = CFMachPortCreateRunLoopSource(nil, port, 0)
    else { return false }
    CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
    CGEvent.tapEnable(tap: port, enable: true)
    guard CGEvent.tapIsEnabled(tap: port) else {
      CFMachPortInvalidate(port)
      return false
    }
    tap = port
    return true
  }

  private func handle(_ type: CGEventType, _ event: CGEvent) {
    guard let tap, let key = binding?.key else { return }
    switch type {
    case .flagsChanged:
      let code = event.getIntegerValueField(.keyboardEventKeycode)
      setNative(key.isModifierPress(code: code, flags: event.flags))
    case .keyDown:
      // Any other key turns the modifier into a chord. Never read its code,
      // characters or destination, and do not resume until a fresh press.
      nativePress.cancel()
    case .tapDisabledByTimeout, .tapDisabledByUserInput:
      nativePress.cancel()
      if canMonitor() { CGEvent.tapEnable(tap: tap, enable: true) }
      refresh()
    default:
      break
    }
  }

  private func installHotKey(_ key: CueShortcutKey) -> Bool {
    var events = [kEventHotKeyPressed, kEventHotKeyReleased].map {
      EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32($0))
    }
    let result = InstallEventHandler(
      GetApplicationEventTarget(),
      { _, event, context in
        guard let event, let context else { return OSStatus(eventNotHandledErr) }
        return Unmanaged<CueShortcut>.fromOpaque(context).takeUnretainedValue().handleHotKey(event)
      }, events.count, &events, Unmanaged.passUnretained(self).toOpaque(), &handler)
    guard result == noErr else { return false }
    hotKeyID.id &+= 1
    // Exclusive registration reports a conflict instead of silently losing
    // callbacks to another owner of this exact user-selected combination.
    let status = RegisterEventHotKey(
      UInt32(key.code), key.modifiers.contains(.maskShift) ? UInt32(shiftKey) : 0, hotKeyID,
      GetApplicationEventTarget(), OptionBits(kEventHotKeyExclusive), &hotKey)
    if status != noErr { unregister() }
    return status == noErr
  }

  private func handleHotKey(_ event: EventRef) -> OSStatus {
    var id = EventHotKeyID()
    guard hotKey != nil,
      GetEventParameter(
        event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID),
        nil, MemoryLayout<EventHotKeyID>.size, nil, &id) == noErr,
      id.signature == hotKeyID.signature, id.id == hotKeyID.id
    else { return OSStatus(eventNotHandledErr) }
    setNative(GetEventKind(event) == UInt32(kEventHotKeyPressed))
    return noErr
  }

  private func setNative(_ down: Bool) {
    if down, let binding, suspended.isEmpty {
      nativePress.begin(session: binding.session, key: binding.key)
    } else {
      nativePress.cancel()
    }
  }

  func webHeld(session: UInt64, origin: String, down: Bool) {
    guard session == binding?.session,
      origin == "button" || (origin == "window" && lastReport?["scope"] == "window")
    else { return }
    setHeld(down, origin: origin)
  }

  func releaseWindow() {
    setHeld(false, origin: "window")
    setHeld(false, origin: "button")
  }

  func releaseAll() {
    releaseWindow()
    nativePress.cancel()
  }

  private func setHeld(_ down: Bool, origin: String) {
    guard let binding, binding.session != 0, down != held.contains(origin) else { return }
    if down {
      guard suspended.isEmpty else { return }
      held.insert(origin)
    } else {
      held.remove(origin)
    }
    send(["type": "ptt_held", "session": binding.session, "held": down, "origin": origin])
  }
}
