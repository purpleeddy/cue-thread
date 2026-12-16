"""Run with python -m unittest discover -s tests -p test_desktop.py."""

import base64
import json
import struct
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import MagicMock, Mock, patch

from support import desktop


class DesktopTests(unittest.TestCase):
    def test_window_uses_available_work_area(self):
        frame = desktop.window_frame
        screen = (0, 0, 1440, 900)
        self.assertEqual(frame([screen], None), (360, 30, 720, 840))
        self.assertEqual(frame([(0, 24, 1280, 680)], None), (280, 24, 720, 680))
        self.assertEqual(frame([screen], None, 1.5), (180, 0, 1080, 900))
        secondary = (-1200, 0, 1200, 900)
        saved = [-1100, 80, 680, 740]
        self.assertEqual(frame([screen, secondary], saved), tuple(saved))
        self.assertEqual(frame([screen], saved), (380, 80, 680, 740))
        self.assertEqual(frame([screen], [1400, 850, 80, 90]), (920, 340, 520, 560))

    def setUp(self):
        self.messages = []
        self.send = lambda **message: self.messages.append(message)

    @patch.object(desktop, "WINDOWS", True)
    def test_webview2_accepts_only_its_initial_document_once(self):
        window = MagicMock()
        window.html = "<!doctype html><title>번역</title>"
        window.gui.renderer = "edgechromium"
        navigation = window.native.webview.NavigationStarting
        desktop.restrict_navigation(window)
        callback = navigation.__iadd__.call_args.args[0]
        self.assertFalse(window.native.webview.AllowExternalDrop)
        encoded = base64.b64encode(window.html.encode()).decode("ascii")
        initial = "data:text/html;charset=utf-8;base64," + encoded
        for uri, blocked in [
            ("about:blank", False),
            ("https://example.invalid/", True),
            ("file:///example.html", True),
            ("data:text/html;base64,QQ==", True),
            (initial + "AAAA", True),
            (initial, False),
            (initial, True),
        ]:
            event = Mock(Uri=uri, Cancel=False)
            callback(None, event)
            self.assertEqual(event.Cancel, blocked)

    def test_allowlist_and_theme(self):
        api = desktop.Bridge(self.send)
        for payload in (
            None,
            {"type": []},
            {"type": "quit"},
            {"type": "start", "source": 1},
            {"type": "save_session", "title": "김" * 214},
            {"type": "trash_session", "id": "a" * 65},
            {"type": "install_models", "id": "../"},
            {"type": "install_models", "id": "speaker"},
        ):
            api.post(payload)
        self.assertEqual(
            self.messages,
            [
                {"op": "ui", "data": {"type": "start"}},
                {"op": "ui", "data": {"type": "install_models", "id": "speaker"}},
            ],
        )
        with (
            tempfile.TemporaryDirectory() as folder,
            patch.object(desktop, "theme_path", return_value=Path(folder) / "theme"),
        ):
            api.post({"type": "set_theme", "theme": "light"})
            api.post({"type": "set_theme", "theme": "invalid"})
            html = desktop.interface(
                (Path(__file__).resolve().parents[1] / "ui/index.html").read_text(encoding="utf-8")
            )
            self.assertIn('data-theme="light" data-desktop=', html)
            self.assertIn("connect-src 'none'", html)

    def test_bridge_checks_model_id_syntax_before_catalog_validation(self):
        api = desktop.Bridge(self.send)
        for ident in (None, [], "", "-file", "../file", "test/path", "A", "한글", "a\n", "x" * 65):
            api.post({"type": "install_models", "id": ident})
        self.assertEqual(self.messages, [])
        for ident in ("future_v2-3", "x" * 64):
            payload = {"type": "install_models", "id": ident}
            api.post({**payload, "path": "/ignored"})
            self.assertEqual(self.messages.pop(), {"op": "ui", "data": payload})

    def test_clear_models_requires_preview_token(self):
        api = desktop.Bridge(self.send)
        for token in (None, "", "a" * 65, "../", "x" * 64):
            api.post({"type": "clear_models", "token": token})
        self.assertEqual(self.messages, [])
        payload = {"type": "clear_models", "token": "a" * 64}
        api.post({**payload, "path": "/ignored"})
        self.assertEqual(self.messages, [{"op": "ui", "data": payload}])

    def test_model_actions_accept_all_portable_profiles(self):
        catalog = json.loads((Path(desktop.__file__).parent / "catalog.json").read_bytes())
        api = desktop.Bridge(self.send)
        for profile in catalog["profiles"]:
            for action in desktop.MODEL_ACTIONS:
                payload = {"type": action, "id": profile["id"]}
                api.post(payload)
                self.assertEqual(self.messages.pop(), {"op": "ui", "data": payload})

    def test_vocabulary_is_translation_only_on_portable(self):
        bridge = desktop.Bridge(self.send)
        for terms in ([["CueThread"]], [["a", 1]], [["a", "b"]] * 9, [["CueThread", "큐스레드"]]):
            bridge.post({"type": "save_vocabulary", "vocabulary": {"enabled": True, "terms": terms}})
        self.assertEqual(len(self.messages), 1)
        self.assertEqual(
            self.messages[0]["data"]["vocabulary"],
            {"enabled": False, "terms": [["CueThread", "큐스레드"]]},
        )

    def test_exact_device_and_no_mic_fallback(self):
        card = Mock()
        card.default_speaker.return_value.id = "device"
        for windows in (False, True):
            with patch.object(desktop, "WINDOWS", windows):
                device = Mock(id="device" if windows else "device.monitor", isloopback=False)
                card.all_microphones.return_value = [device]
                with self.assertRaises(RuntimeError):
                    desktop.endpoint(card, 0)
                device.isloopback = True
                self.assertIs(desktop.endpoint(card, 0), device)
                card.default_microphone.return_value = device
                with self.assertRaises(RuntimeError):
                    desktop.endpoint(card, 1)

    def test_pcm(self):
        try:
            import numpy
        except ImportError:
            self.skipTest("Install the desktop dependencies for the PCM test")
        frames = numpy.array(
            [[1, -1], [1, 2], [-2, -2], [0.25, 0.75], [float("nan"), 0]], dtype="float32"
        )
        self.assertEqual(desktop.mono_pcm(frames), struct.pack("<5h", 0, 32767, -32768, 16383, 0))

    def test_separate_clocks_and_freeze_tail(self):
        ready = [threading.Event(), threading.Event()]
        done = [threading.Event(), threading.Event()]
        block = b"\x01\x00" * 320

        def synth(source, publish, stopped):
            publish(None)
            for _ in range(5 + source):
                publish(block)
            ready[source].set()
            stopped.wait(3)
            publish(block)  # Simulate an in-flight callback after stop.
            done[source].set()

        audio = desktop.Audio(self.send)
        with patch.object(desktop, "record", synth):
            for source in (0, 1):
                audio.command("start", 3, source, 2)
            for signal in ready:
                self.assertTrue(signal.wait(3))
            audio.command("stop", 3, 0, 1)
            audio.command("start", 3, 0, 1)
            audio.command("freeze", 2, 0, 2)
            self.assertEqual(self.messages[-1]["end_ms"], 0)
            for source in (0, 1):
                audio.command("freeze", 3, source, 2)
                self.assertTrue(done[source].wait(3))
                audio.command("stop", 3, source, 2)
                audio.command("start", 3, source, 2)
                self.assertNotIn(source, audio.active)
                messages = [m for m in self.messages if m["source"] == source and m["session"] == 3]
                self.assertEqual(messages[-1]["op"], "frozen")
                self.assertEqual(messages[-1]["end_ms"], 100 + source * 20)
                events = [m["data"] for m in messages if m["op"] == "audio"]
                self.assertEqual([e["type"] for e in events], ["progress", "ready", "progress", "pcm"])
                self.assertEqual(events[-1]["end_ms"], 80)
                self.assertEqual(events[-1]["peak"], 1)
                pcm = [m for m in messages if m["op"] == "pcm"]
                self.assertEqual([m["start_ms"] for m in pcm], list(range(0, 100 + source * 20, 20)))
                self.assertTrue(all(base64.b64decode(m["pcm"]) == block for m in pcm))

    def test_launch_check_waits_for_the_ready_callback_before_disposal(self):
        window = Mock()
        bridge = desktop.Bridge(self.send)
        with patch("threading.current_thread") as current:
            bridge.post({"type": "ready"})
        worker = current.return_value
        window.destroy.side_effect = lambda: worker.join.assert_called_once_with(timeout=5)
        desktop.commands(window, desktop.Audio(self.send), ['{"op":"quit"}'], bridge)
        window.destroy.assert_called_once()

    def test_snapshot_data_and_eof(self):
        window = Mock()
        data = {"text": "한글'); window.close(); // \n🙂"}
        desktop.commands(
            window,
            desktop.Audio(self.send),
            [json.dumps({"op": "show", "data": data})],
            desktop.Bridge(self.send),
        )
        script = window.run_js.call_args.args[0]
        self.assertTrue(script.isascii())
        self.assertEqual(json.loads(json.loads(script[len("window.cueReceive(JSON.parse(") : -2])), data)
        window.destroy.assert_called_once()
