"""Exercise the portable worker protocol without audio devices or model downloads."""

import base64
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

if __package__:
    from . import model_worker as worker
else:
    import model_worker as worker


class PCM(list):
    def astype(self, dtype):
        return self

    def __truediv__(self, value):
        return [sample / value for sample in self]


class PortableASR(unittest.TestCase):
    def setUp(self):
        self.session = Mock()
        self.session.transcribe.side_effect = lambda audio, language: [
            SimpleNamespace(text=f" samples {len(audio[0])} ")
        ]
        loader = Mock(return_value=self.session)
        numpy = SimpleNamespace(
            float32="float32",
            frombuffer=lambda pcm, dtype: PCM(n for (n,) in struct.iter_unpack("<h", pcm)),
            concatenate=lambda chunks: [n for chunk in chunks for n in chunk],
        )
        with (
            tempfile.TemporaryDirectory() as root,
            patch.dict(
                sys.modules,
                {
                    "numpy": numpy,
                    "torch": SimpleNamespace(float32="float32"),
                    "qwen_asr": SimpleNamespace(Qwen3ASRModel=SimpleNamespace(from_pretrained=loader)),
                },
            ),
        ):
            directory = Path(root).resolve() / "qwen"
            directory.mkdir()
            (directory / "config.json").touch()
            self.adapter = worker.PortableQwenRecognizer(directory.parent)
            loader.assert_called_once_with(
                str(directory),
                device_map="cpu",
                dtype="float32",
                local_files_only=True,
                trust_remote_code=False,
                max_inference_batch_size=1,
                max_new_tokens=768,
            )

    def call(self, op, channel=0, count=0, finish=False):
        return worker.handle_request(
            self.adapter,
            "qwen",
            {
                "op": op,
                "channel": channel,
                "finish": finish,
                "pcm_s16le": base64.b64encode(b"\x00\x80" * count).decode(),
            },
        )

    def test_offline_batch(self):
        self.assertEqual(self.call("recognize", count=4000)["text"], "samples 4000")
        self.session.transcribe.assert_called_once_with(audio=([-1.0] * 4000, 16000), language="English")
        with self.assertRaises(ValueError):
            worker.PortableQwenRecognizer(Path("relative"))

    def test_interleaved_streams_and_flush(self):
        self.call("stream_start")
        self.call("stream_start", 1)
        first = self.call("stream_append", count=8000)
        self.assertEqual((first["pending_samples"], first["decoded_chunks"]), (8000, 0))
        self.call("stream_append", 1, 500)
        draft = self.call("stream_append", count=8000)
        self.assertEqual((draft["text"], draft["stable_text"]), ("samples 16000", ""))
        tail = self.call("stream_append", 1, 200, True)
        self.assertEqual((tail["stable_text"], tail["pending_samples"]), ("samples 700", 0))
        self.assertEqual(self.call("stream_append", finish=True)["stable_text"], draft["text"])
        self.assertEqual(self.session.transcribe.call_count, 2)
        self.assertFalse(self.adapter.streams)

    def test_slow_preview_preserves_tail_and_other_lane(self):
        self.call("stream_start")
        self.call("stream_start", 1)
        with patch.object(worker.time, "monotonic", side_effect=[0, 2]):
            self.call("stream_append", count=16000)
        for i in range(1, 4):
            draft = self.call("stream_append", count=16000)
            self.assertEqual(draft["decoded_chunks"], 0)
            self.assertEqual(draft["pending_samples"], i * 16000)
        self.assertEqual(self.call("stream_append", 1, 16000)["decoded_chunks"], 1)
        tail = self.call("stream_append", count=300, finish=True)
        self.assertEqual(tail["text"], "samples 64300")
        self.assertEqual(tail["pending_samples"], 0)

    def test_invalid_channel_and_discard(self):
        with self.assertRaises(ValueError):
            self.call("stream_start", 2)
        self.call("stream_start")
        with self.assertRaises(ValueError):
            self.call("stream_append", count=16001)
        self.call("stream_append", count=10)
        self.call("stream_discard")
        with self.assertRaises(ValueError):
            self.call("stream_append", finish=True)
        self.call("stream_start")
        self.assertEqual(self.call("stream_append", finish=True)["text"], "")
        self.session.transcribe.assert_not_called()


if __name__ == "__main__":
    unittest.main()
