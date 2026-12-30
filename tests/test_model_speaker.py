"""Synthetic checks for the offline speaker probe. No weights or SDK required."""

import hashlib
import json
import sys
import tempfile
import unittest
import wave
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tools.model_lab import speaker


def row(label, start, end):
    return {"speaker": label, "start_ms": start, "end_ms": end}


def sha(data):
    return hashlib.sha256(data).hexdigest()


class SpeakerProbe(unittest.TestCase):
    def test_single_longest_exclusive_window_per_turn(self):
        turns = [
            row("a", 0, 12000),
            row("b", 2000, 3800),
            row("c", 2200, 3900),
            row("b", 10000, 11000),
            row("d", 12000, 13300),
            row("e", 13300, 14599),
        ]
        self.assertEqual(list(speaker.windows(turns)), [("a", 3900, 7900), ("d", 12000, 13300)])
        self.assertEqual(list(speaker.windows([row("a", 0, 3000), row("b", 0, 3000)])), [])

    def test_unordered_pairs_and_inclusive_threshold(self):
        v = [1, 0]
        boundary = [0.55, (1 - 0.55**2) ** 0.5]
        counts = speaker.pairs([("a", v), ("a", boundary), ("b", v), ("b", [0, -1])])
        self.assertEqual((counts["false_rejects"], counts["same_pairs"]), (1, 2))
        self.assertEqual((counts["false_accepts"], counts["different_pairs"]), (2, 4))
        with self.assertRaises(speaker.Invalid):
            speaker.pairs([("a", v), ("b", v)])

    def test_manifest_reference_and_pcm_must_all_match(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            pcm = bytes(1300 * 32)
            ref = json.dumps(row("a", 0, 1300)).encode()
            case = {"id": "test", "pcm_sha256": sha(pcm), "ref_sha256": sha(ref)}
            data = json.dumps([case]).encode()
            manifest = root / "manifest.json"
            manifest.write_bytes(data)
            labels = root / "test.ref"
            labels.write_bytes(ref)
            with wave.open(str(root / "test.wav"), "wb") as wav:
                wav.setparams((1, 2, 16000, 0, "NONE", "NONE"))
                wav.writeframes(pcm)
            with self.assertRaises(speaker.Invalid):
                speaker.fixtures([root])
            with patch.object(speaker, "PUBLIC", {"test": sha(data)}):
                self.assertEqual(speaker.fixtures([root]), {"test": [("a", pcm)]})
                with self.assertRaises(speaker.Invalid):
                    speaker.fixtures([root, root])
                labels.write_bytes(b"[]")
                with self.assertRaises(speaker.Invalid):
                    speaker.fixtures([root])
                labels.write_bytes(ref)
                with (root / "test.wav").open("r+b") as f:
                    f.seek(-1, 2)
                    f.write(b"X")
                with self.assertRaises(speaker.Invalid):
                    speaker.fixtures([root])

    def test_no_override_of_published_weights(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / "model"
            path.write_bytes(b"abc")
            meta = {"size": 3, "sha256": sha(b"abc")}
            speaker.verify(path, meta, sha(b"abc"))
            path.write_bytes(b"xyz")
            for value in (sha(b"xyz"), sha(b"abc")):
                with self.assertRaises(speaker.Invalid):
                    speaker.verify(path, meta, value)
            (root / "checksum.txt").write_text(f"model\t{sha(b'xyz')}\n")
            with self.assertRaises(speaker.Invalid):
                speaker.checksums(root)

    def test_reader_windows_reuse_only_the_pinned_development_audio(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "readers.jsonl"
            pcm = b"ab" * 32000 + b"cd" * 32000 + b"ef" * 32000
            (path.parent / "clip.pcm").write_bytes(pcm)
            row = {"group": "ko", "speaker": "one", "audio": "clip.pcm", "pcm_sha256": sha(pcm), "split": "development"}
            path.write_text(json.dumps(row))
            groups = speaker.reader_windows(path)
            self.assertEqual(groups["ko_1500"], [("one", b"cd" * 24000)])
            self.assertEqual(groups["ko_4000"], [("one", pcm[32000:-32000])])
            for invalid in [dict(row, split="holdout"), dict(row, pcm_sha256="0" * 64), dict(row, speaker="two")]:
                path.write_text(json.dumps(row) + "\n" + json.dumps(invalid))
                with self.assertRaises(speaker.Invalid):
                    speaker.reader_windows(path)

    def test_separate_recordings_and_model_dimensions(self):
        control = speaker.CONTROL["path"]
        loaded = []

        def extractor(config):
            self.assertEqual((config.provider, config.num_threads), ("cpu", 1))
            loaded.append(config.model)
            return SimpleNamespace(dim=512 if config.model in speaker.CAM else 256)

        sdk = SimpleNamespace(
            __version__="2.0.4",
            SpeakerEmbeddingExtractorConfig=SimpleNamespace,
            SpeakerEmbeddingExtractor=extractor,
        )
        turns = [("a", [1, 0]), ("a", [1, 0]), ("b", [0, 1])]
        clips = dict.fromkeys(speaker.PUBLIC, turns)
        pins = dict.fromkeys([control, *speaker.WATCH], "0" * 64)
        with (
            patch.dict(sys.modules, sherpa_onnx=sdk),
            patch.object(speaker, "checksums", return_value=pins),
            patch.object(speaker, "fixtures", return_value=clips),
            patch.object(speaker, "verify") as verify,
            patch.object(speaker, "embedding", side_effect=lambda _, pcm: pcm),
        ):
            verify.side_effect = [None, None, speaker.Invalid("Bad last model")]
            with self.assertRaises(speaker.Invalid):
                speaker.evaluate(Path(control), Path("."), [])
            self.assertFalse(loaded)
            verify.side_effect = None
            result = speaker.evaluate(Path(control), Path("."), [], resnet=True)
        self.assertEqual(loaded, [control, *speaker.CAM, *speaker.RESNET])
        self.assertFalse(result["release"])
        self.assertEqual(len(result["excluded"]), 2)
        for name, item in result["measured"].items():
            self.assertEqual(item["dimension_matches"], name not in speaker.CAM)
            self.assertEqual(item["released"], name == control)
            for counts in item["recordings"].values():
                self.assertEqual((counts["same_pairs"], counts["different_pairs"]), (1, 2))


if __name__ == "__main__":
    unittest.main()
