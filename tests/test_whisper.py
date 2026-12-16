"""Offline Whisper selection, decoder ABI and optional native smoke test."""

import base64
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from support import build_whisper
from support import model_worker as worker


class WhisperTest(unittest.TestCase):
    def test_reject_invalid_source(self):
        with tempfile.TemporaryDirectory() as root:
            cache = Path(root)
            (cache / f"whisper-{build_whisper.VERSION}.tar.gz").write_bytes(b"bad archive")
            with self.assertRaisesRegex(ValueError, "Invalid cached"):
                build_whisper.source_tree(cache)

    def test_missing_weights_do_not_switch_recognizer(self):
        with (
            tempfile.TemporaryDirectory() as root,
            patch.object(worker, "QwenRecognizer") as mac,
            patch.object(worker, "PortableQwenRecognizer") as other,
        ):
            release = Path(root)
            model = release / "model"
            model.mkdir()
            (model / "config.json").touch()
            selected = worker.recognizer_for(release, model)
            self.assertIs(selected, (mac if sys.platform == "darwin" else other).return_value)
            with self.assertRaises(ValueError):
                worker.WhisperRecognizer(Path("model.bin"))

    def test_native_load_language_and_release(self):
        class Samples(list):
            ctypes = SimpleNamespace(data=123)

        def decode(session, data, count, language, output, capacity):
            self.assertEqual((session, data, count, capacity), (789, 123, 8000, 16001))
            output.value = "  안녕하세요  ".encode()
            return 0

        library = Mock()
        library.ct_load.return_value = 789
        library.ct_decode.side_effect = decode
        numpy = Mock()
        numpy.ascontiguousarray.return_value = Samples([0] * 8000)
        with (
            tempfile.TemporaryDirectory() as root,
            patch.object(worker, "whisper_library", return_value=library),
            patch.dict(sys.modules, {"numpy": numpy}),
            patch.dict(os.environ, CUETHREAD_BILINGUAL="1"),
        ):
            model = Path(root).resolve() / "인식"
            model.mkdir()
            weights = model / "model.bin"
            weights.touch()
            adapter = worker.recognizer_for(model.parent, model)
            library.ct_load.assert_called_once_with(str(weights).encode())
            self.assertEqual(adapter.transcribe([]), "안녕하세요")
            self.assertEqual(library.ct_decode.call_args.args[3], b"auto")
            os.environ["CUETHREAD_BILINGUAL"] = "0"
            adapter.transcribe([])
            self.assertEqual(library.ct_decode.call_args.args[3], b"en")
            library.ct_decode.side_effect = None
            library.ct_decode.return_value = -1
            with self.assertRaises(RuntimeError):
                adapter.transcribe([])
            adapter.close()
            adapter.close()
            library.ct_free.assert_called_once_with(789)
            library.ct_load.return_value = None
            with self.assertRaises(RuntimeError):
                worker.recognizer_for(model.parent, model)

    @unittest.skipUnless(os.getenv("CUETHREAD_TEST_WHISPER"), "requires a local GGML checkpoint")
    def test_bundled_decoder(self):
        resources = Path(os.getenv("CUETHREAD_TEST_RESOURCES", "target/runtime-resources")).resolve()
        model = Path(os.environ["CUETHREAD_TEST_WHISPER"]).resolve()
        executable = resources / "runtime" / ("python.exe" if sys.platform == "win32" else "bin/python3")
        command = [
            executable,
            "-IB",
            "support/model_worker.py",
            "--release",
            resources,
            "--eval-qwen-model",
            model,
            "--mode",
        ]
        probe = json.loads(subprocess.check_output([*command, "probe"], timeout=30))
        self.assertTrue(probe["qwen"])
        audio = Path("support/sample.pcm").read_bytes()
        packets = [audio[i : i + 32000] for i in range(0, len(audio), 32000)]
        requests = [
            {"op": "recognize", "pcm_s16le": base64.b64encode(audio).decode()},
            {"op": "stream_start"},
            *[
                {"op": "stream_append", "pcm_s16le": base64.b64encode(packet).decode()}
                for packet in packets
            ],
            {"op": "stream_append", "finish": True},
        ]
        payload = "".join(json.dumps(dict(r, id=i)) + "\n" for i, r in enumerate(requests))
        output = subprocess.check_output([*command, "qwen"], input=payload.encode(), timeout=180)
        result = [json.loads(line) for line in output.splitlines()]
        self.assertEqual(result[0], {"ready": True})
        self.assertTrue(all("error" not in response for response in result))
        self.assertGreater(len(result[1]["text"].split()), 3)
        self.assertTrue(result[-1]["is_final"])
        self.assertGreater(len(result[-1]["stable_text"].split()), 3)


if __name__ == "__main__":
    unittest.main()
