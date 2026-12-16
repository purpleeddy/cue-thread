"""Private WebView and audio host for CueThread. Only the parent owns session data."""

import base64
import json
import os
import re
import shutil
import subprocess
import sys
import threading
from pathlib import Path

WINDOWS = sys.platform == "win32"
THEMES = ("dark", "light", "system")
MODEL_ID = re.compile(r"[a-z][a-z0-9_-]{0,63}")
ACTIONS = {
    "ready",
    "start",
    "stop",
    "retry_system",
    "retry_microphone",
    "cancel_to_home",
    "toggle_system",
    "toggle_microphone",
    "load_older_captions",
    "load_newer_captions",
    "pause_caption_follow",
    "show_latest_captions",
    "analyze_device",
    "reveal_models",
    "restore_model_folder",
    "open_permissions",
    "open_microphone_permissions",
    "refresh",
    "prepare_session",
    "open_library",
    "reveal_session",
}
MODEL_ACTIONS = {
    "install_models",
    "download_models",
    "pause_install",
    "resume_install",
    "cancel_install",
    "verify_models",
    "benchmark_models",
    "activate_profile",
    "remove_profile",
    "remove_current_profile",
}


def theme_path():
    base = os.getenv("APPDATA" if WINDOWS else "XDG_CONFIG_HOME") or Path.home() / ".config"
    return Path(base) / "CueThread" / "theme"


def interface(html):
    try:
        theme = theme_path().read_text(encoding="ascii")
    except (OSError, UnicodeError):
        theme = "system"
    if theme not in THEMES:
        theme = "system"
    platform = "windows" if WINDOWS else "linux"
    html = html.replace('data-theme="system"', f'data-theme="{theme}" data-desktop="{platform}"', 1)
    # pywebview 6.2.1 generates its JS API functions using new Function.
    return html.replace("script-src 'unsafe-inline'", "script-src 'unsafe-inline' 'unsafe-eval'", 1)


class Bridge:
    """Expose just post() to the page. Match Window.swift's command allowlist."""

    def __init__(self, send):
        self._send = send
        self.ready_worker = None

    def post(self, payload: object) -> None:
        if not isinstance(payload, dict) or not isinstance(payload.get("type"), str):
            return
        action = payload["type"]
        request = {"type": action}
        if action == "choose_model_folder":
            import webview

            paths = webview.windows[0].create_file_dialog(webview.FileDialog.FOLDER)
            if paths:
                self._send(op="ui", data={"type": action, "parent": str(paths[0])})
            return
        if action == "set_theme":
            theme = payload.get("theme")
            if theme in THEMES:
                try:
                    path = theme_path()
                    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
                    path.write_text(theme, encoding="ascii")
                except OSError:
                    pass
            return
        if action in MODEL_ACTIONS:
            ident = payload.get("id")
            if not isinstance(ident, str) or not MODEL_ID.fullmatch(ident):
                return
            request["id"] = ident
        elif action == "clear_models":
            token = payload.get("token")
            if not isinstance(token, str) or not re.fullmatch("[0-9a-f]{64}", token):
                return
            request["token"] = token
        elif action == "save_vocabulary":
            value = payload.get("vocabulary")
            if not isinstance(value, dict) or type(value.get("enabled")) is not bool:
                return
            terms = value.get("terms")
            if (
                not isinstance(terms, list)
                or len(terms) > 8
                or any(
                    not isinstance(pair, list)
                    or len(pair) != 2
                    or any(not isinstance(word, str) or len(word) > 60 for word in pair)
                    for pair in terms
                )
            ):
                return
            request["vocabulary"] = {"enabled": False, "terms": terms}
        elif action in ("open_session", "trash_session", "save_session"):
            key, limit = ("title", 640) if action == "save_session" else ("id", 64)
            value = payload.get(key)
            try:
                if not isinstance(value, str) or len(value.encode()) > limit:
                    return
            except UnicodeError:
                return
            request[key] = value
        elif action not in ACTIONS:
            return
        if action == "ready":
            self.ready_worker = threading.current_thread()
        self._send(op="ui", data=request)


def window_frame(areas, saved, scale=1.0):
    # Restore only onto an attached monitor. Windows reports physical pixels.
    left, top, width, height = areas[0]
    w, h = round(720 * scale), round(840 * scale)
    x = y = None
    if isinstance(saved, list) and len(saved) == 4 and all(type(v) is int for v in saved):
        sx, sy, w, h = saved
        for ax, ay, aw, ah in areas:
            if ax <= sx < ax + aw and ay <= sy < ay + ah:
                left, top, width, height = ax, ay, aw, ah
                x, y = sx, sy
                break
    w = max(round(520 * scale), min(w, width))
    h = max(round(560 * scale), min(h, height))
    if x is None:
        x, y = left + (width - w) // 2, top + (height - h) // 2
    return max(left, min(x, left + width - w)), max(top, min(y, top + height - h)), w, h


def restore_window(window):
    path = theme_path().with_name("window.json")
    try:
        saved = json.loads(path.read_text(encoding="ascii"))
    except (ValueError, OSError):
        saved = None

    def save(frame):
        try:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps(frame), encoding="ascii")
        except OSError:
            pass

    host = window.native
    if WINDOWS:
        from System.Drawing import Rectangle
        from System.Windows.Forms import FormStartPosition, FormWindowState, Screen

        def bounds(rect):
            return rect.X, rect.Y, rect.Width, rect.Height

        def closing(sender, event):
            save(bounds(host.Bounds if host.WindowState == FormWindowState.Normal else host.RestoreBounds))

        screens = sorted(Screen.AllScreens, key=lambda screen: not screen.Primary)
        areas = [bounds(screen.WorkingArea) for screen in screens]
        host.StartPosition = FormStartPosition.Manual
        host.Bounds = Rectangle(*window_frame(areas, saved, host.DeviceDpi / 96))
        host.FormClosing += closing
    else:
        display = host.get_display()
        monitors = [display.get_monitor(i) for i in range(display.get_n_monitors())]
        monitors.sort(key=lambda monitor: monitor != display.get_primary_monitor())
        areas = [(r.x, r.y, r.width, r.height) for r in (m.get_workarea() for m in monitors)]
        if not areas:
            return
        x, y, w, h = window_frame(areas, saved)
        host.resize(w, h)
        if saved:
            host.move(x, y)

        def closing():
            if not host.is_maximized():
                save((*host.get_position(), *host.get_size()))

        window.events.closing += closing


def restrict_navigation(window):
    # before_show runs on the GUI thread, before the initial in-memory document.
    if window.gui.renderer != ("edgechromium" if WINDOWS else "gtkwebkit2"):
        return
    if WINDOWS:
        # NavigateToString reports the encoded document during NavigationStarting.
        # Allow only this exact in-memory document once, never arbitrary data URLs.
        initial = "data:text/html;charset=utf-8;base64," + base64.b64encode(window.html.encode()).decode(
            "ascii"
        )

        def starting(sender, event):
            nonlocal initial
            uri = str(event.Uri)
            if initial is not None and uri == initial:
                initial = None
            elif uri != "about:blank":
                event.Cancel = True

        window.native.webview.NavigationStarting += starting
        window.native.webview.AllowExternalDrop = False
    else:
        from gi.repository import WebKit2

        def decide(view, decision, kind):
            if isinstance(decision, WebKit2.NavigationPolicyDecision):
                uri = decision.get_navigation_action().get_request().get_uri()
                if uri != "about:blank":
                    decision.ignore()
                    return True
            return False

        window.gui.BrowserView.instances[window.uid].webview.connect("decide-policy", decide)


def settings(microphone):
    if WINDOWS:
        os.startfile("ms-settings:privacy-microphone" if microphone else "ms-settings:sound")
        return
    for command in (
        ["pavucontrol"],
        ["gnome-control-center", "sound"],
        ["systemsettings", "kcm_pulseaudio"],
    ):
        if shutil.which(command[0]):
            subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
            break


def endpoint(card, source):
    if source == 1:
        mic = card.default_microphone()
        if mic.isloopback or (not WINDOWS and mic.id.endswith(".monitor")):
            raise RuntimeError("Default input is an output monitor")
        return mic
    # Never use name matching, which can silently select a physical microphone.
    target = card.default_speaker().id
    if not WINDOWS:
        target += ".monitor"
    for device in card.all_microphones(include_loopback=True):
        if device.id == target and device.isloopback:
            return device
    raise RuntimeError("Output monitor unavailable")


def mono_pcm(frames):
    import numpy as np

    mono = frames.mean(axis=1)
    mono[~np.isfinite(mono)] = 0
    mono = np.clip(mono, -1, 1)
    return (mono * np.where(mono < 0, 32768, 32767)).astype("<i2").tobytes()


def record(source, publish, stopped):
    # SoundCard initializes COM only on its import thread. Each new WASAPI
    # recording thread must also initialize its own apartment.
    if WINDOWS:
        import ctypes

        ole = ctypes.windll.ole32
        if ole.CoInitializeEx(None, 0) < 0:
            raise RuntimeError("COM failed")
    try:
        import soundcard

        device = endpoint(soundcard, source)
        if stopped.is_set():
            return
        # Use all channels to avoid the WASAPI single-channel selection bug.
        # Both backends resample in shared mode. The clock counts actual frames.
        with device.recorder(samplerate=16000, blocksize=1280) as stream:
            publish(None)
            count = 0
            while not stopped.is_set():
                frames = stream.record(numframes=320)
                if len(frames) != 320:
                    raise RuntimeError("Incomplete audio block")
                publish(mono_pcm(frames))
                count += 1
                if count % 50 == 0 and endpoint(soundcard, source).id != device.id:
                    raise RuntimeError("Default audio device changed")
    finally:
        if WINDOWS:
            ole.CoUninitialize()


class Capture:
    def __init__(self, send, session, source, epoch):
        self.send = send
        self.key = dict(session=session, source=source, epoch=epoch)
        self.stopped = threading.Event()
        self.lock = threading.Lock()
        self.end_ms = 0
        self.peak = 0

    def event(self, kind, **fields):
        self.send(op="audio", **self.key, data=dict(type=kind, **fields))

    def publish(self, block):
        # Freeze and a paired PCM/notification commit cannot overtake each other.
        with self.lock:
            if self.stopped.is_set():
                return
            if block is None:
                self.event("ready")
                self.event(
                    "progress",
                    message="마이크 음성을 기다리는 중…"
                    if self.key["source"]
                    else "기기 재생 음성을 기다리는 중…",
                )
                return
            self.send(
                op="pcm", **self.key, start_ms=self.end_ms, pcm=base64.b64encode(block).decode("ascii")
            )
            self.peak = max(self.peak, max(map(abs, memoryview(block).cast("h")), default=0))
            self.end_ms += len(block) // 32
            if self.end_ms % 80 == 0:
                self.event("pcm", end_ms=self.end_ms, peak=self.peak)
                self.peak = 0

    def run(self, hardware):
        source = self.key["source"]
        # A stalled device read must not indefinitely queue the next session.
        if not hardware.acquire(timeout=2):
            if not self.stopped.is_set():
                self.event(
                    "error",
                    message="이전 오디오 연결이 응답하지 않습니다. 장치를 다시 연결하거나 앱을 다시 여세요.",
                )
            return
        try:
            with self.lock:
                if self.stopped.is_set():
                    return
                self.event(
                    "progress",
                    message="마이크를 준비하는 중…" if source else "시스템 오디오 캡처를 준비하는 중…",
                )
            try:
                record(source, self.publish, self.stopped)
            except Exception as error:
                with self.lock:
                    if self.stopped.is_set():
                        return
                    print("Audio input unavailable:", type(error).__name__, file=sys.stderr)
                    self.event(
                        "error",
                        message="마이크 권한과 기본 입력 장치를 확인한 뒤 다시 켜세요."
                        if source
                        else "기본 출력 장치와 시스템 오디오 설정을 확인한 뒤 다시 시작하세요.",
                        action="microphone_permissions" if source else "permissions",
                    )

        finally:
            hardware.release()

    def stop(self):
        with self.lock:
            self.stopped.set()
            return self.end_ms


class Audio:
    """Commands are serialized by the stdin reader. Each source has its own clock."""

    def __init__(self, send):
        self.send = send
        self.active = {}
        self.latest = {}
        self.hardware = [threading.Lock(), threading.Lock()]

    def command(self, op, session, source, epoch):
        if source not in (0, 1):
            return
        identity = session, epoch
        current = self.active.get(source)
        if op == "start":
            if source in self.latest and identity <= self.latest[source]:
                return
            self.latest[source] = identity
            if current:
                current.stop()
            capture = Capture(self.send, session, source, epoch)
            self.active[source] = capture
            threading.Thread(target=capture.run, args=(self.hardware[source],), daemon=True).start()
        else:
            self.latest[source] = max(self.latest.get(source, identity), identity)
            end = 0
            if current and current.key == dict(session=session, source=source, epoch=epoch):
                end = current.stop()
                if op == "stop":
                    del self.active[source]
            if op == "freeze":
                self.send(op="frozen", session=session, source=source, epoch=epoch, end_ms=end)


def commands(window, audio, lines, bridge):
    try:
        for line in lines:
            message = json.loads(line)
            op = message["op"]
            if op == "quit":
                # pywebview returns the JS promise on the worker that called post().
                # The launch check must not dispose WebView2 during that callback.
                if bridge.ready_worker is not None:
                    bridge.ready_worker.join(timeout=5)
                break
            if op == "show":
                # ASCII JS source also keeps WebKitGTK's byte length correct for Korean.
                snapshot = json.dumps(message["data"], ensure_ascii=True, allow_nan=False)
                window.run_js("window.cueReceive(JSON.parse(" + json.dumps(snapshot) + "))")
            elif op in ("permissions", "microphone"):
                try:
                    settings(op == "microphone")
                except OSError:
                    pass
            elif op in ("start", "stop", "freeze"):
                audio.command(**message)
    finally:
        for capture in audio.active.values():
            capture.stop()
        window.destroy()


def main():
    # Rust embeds this host via python -c. SoundCard uses argv[0] as the
    # PulseAudio client name and otherwise expects a second argument for -c.
    sys.argv[0] = "CueThread"
    # Reserve the original pipe for framed JSON. Native libraries may print to fd 1.
    pipe = os.fdopen(os.dup(1), "wb", buffering=0)
    with open(os.devnull, "wb") as sink:
        os.dup2(sink.fileno(), 1)
    lock = threading.Lock()

    def send(**message):
        with lock:
            pipe.write((json.dumps(message, ensure_ascii=True) + "\n").encode("ascii"))

    # A user may close the native window while the reader is waiting for Rust.
    # Keep that blocking read off the interpreter's shutdown-owned sys.stdin.
    lines = os.fdopen(os.dup(0), "rb")
    init = json.loads(lines.readline())
    if init["op"] != "init":
        raise ValueError("Expected init")
    resources = Path(sys.executable).parent.parent
    dotnet = resources / "dotnet"
    if WINDOWS and dotnet.is_dir():
        from pythonnet import load

        load("coreclr", dotnet_root=str(dotnet), runtime_config=str(dotnet / "ui.runtimeconfig.json"))
        import clr

        # These desktop types live in separate assemblies on modern .NET.
        for assembly in (
            "Microsoft.Win32.SystemEvents",
            "System.Drawing.Primitives",
            "System.Drawing.Common",
            "System.Windows.Forms.Primitives",
            "System.Windows.Forms",
        ):
            clr.AddReference(assembly)
    import webview

    webview.settings["ALLOW_FILE_URLS"] = False
    webview.settings["OPEN_EXTERNAL_LINKS_IN_BROWSER"] = False
    bridge = Bridge(send)
    window = webview.create_window(
        "CueThread",
        html=interface(init["html"]),
        js_api=bridge,
        width=720,
        height=840,
        min_size=(520, 560),
    )
    window.events.before_show += restrict_navigation
    window.events.before_show += restore_window

    audio = Audio(send)

    def listen():
        window.events.shown -= listen
        if window.gui.renderer != ("edgechromium" if WINDOWS else "gtkwebkit2"):
            print("CueThread requires WebView2 or WebKitGTK", file=sys.stderr)
            window.destroy()
            return
        threading.Thread(target=commands, args=(window, audio, lines, bridge), daemon=True).start()

    window.events.shown += listen
    webview.start(gui="edgechromium" if WINDOWS else "gtk", private_mode=True)
    for capture in list(audio.active.values()):
        capture.stop()


if __name__ == "__main__":
    main()
