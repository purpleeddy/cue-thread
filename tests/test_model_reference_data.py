import hashlib
import io
import json
import tarfile
import tempfile
import unittest
from collections import Counter
from pathlib import Path
from unittest.mock import patch

from tools.model_lab import clips, manifest, reference
from tools.model_lab import reference_data as data


class ReferenceDataTests(unittest.TestCase):
    def test_pinned_origins(self):
        pins = manifest.load(data.PINS)
        order = pins["order"]
        self.assertEqual(len(set(map(tuple, order))), 180)
        self.assertEqual(
            Counter(group for group, _ in order[:120]),
            {"earnings22": 24, "libri-clean": 24, "libri-other": 24, "fleurs": 48},
        )
        self.assertEqual([group for group, _ in order[120:]], ["fleurs-ko"] * 60)
        for group, origin in order:
            if group.startswith("fleurs"):
                self.assertRegex(origin, r"^[0-9]+\.wav$")
            else:
                self.assertGreaterEqual(origin, 0)
        for name, pin in pins["sources"].items():
            self.assertEqual(name, Path(name).name)
            self.assertTrue(manifest.valid_hash(pin["sha256"]))
            self.assertRegex(pin["url"], r"^https://huggingface\.co/datasets/[^/]+/[^/]+/resolve/[0-9a-f]{40}/")

    def test_reconstruct_in_reference_order_or_leave_no_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = root / "ko.tar.gz"
            table = root / "ko_kr-test.tsv"
            table.write_text("1\ta.wav\t가\tx\tx\t1600\tx\n2\tb.wav\t나\tx\tx\t1600\tx\n", encoding="utf-8")
            digest = hashlib.sha256()
            with tarfile.open(archive, "w:gz") as stream:
                for label in ("a", "b"):
                    entry = tarfile.TarInfo(f"nested/{label}.wav")
                    entry.size = 3200
                    stream.addfile(entry, io.BytesIO(label.encode() * entry.size))
            for label, word in (("b", "나"), ("a", "가")):
                sha = hashlib.sha256(label.encode() * 3200).hexdigest()
                digest.update(json.dumps(["ko", sha, word]).encode())
            order = [["fleurs-ko", "b.wav"], ["fleurs-ko", "a.wav"]]
            sources = {p.name: {"sha256": manifest.digest(p)} for p in (archive, table)}
            output = root / "ready"
            other = root / "failed"
            with (
                patch.object(manifest, "load", return_value={"sources": sources, "order": order}),
                patch.object(reference, "SPEECH", digest.hexdigest()),
                patch.object(data, "decode", side_effect=lambda raw: raw) as decode,
            ):
                data.build(root, output)
                rows = list(clips.clips(output / "clips.jsonl"))
                self.assertEqual([r["reference"] for r in rows], ["나", "가"])
                self.assertEqual(manifest.read_pcm(rows[0]), b"b" * 3200)
                with self.assertRaisesRegex(manifest.Invalid, "new directory"):
                    data.build(root, output)
                order.reverse()
                with self.assertRaisesRegex(manifest.Invalid, "differ"):
                    data.build(root, other)
                self.assertFalse(other.exists())
                order[1] = order[0]
                with self.assertRaisesRegex(manifest.Invalid, "Duplicate"):
                    data.build(root, other)
                decode.reset_mock()
                table.write_bytes(b"changed")
                with self.assertRaisesRegex(manifest.Invalid, "changed"):
                    data.build(root, other)
                decode.assert_not_called()
                self.assertFalse(other.exists())

    def test_parquet_row_across_batches(self):
        try:
            import pyarrow as pa
            import pyarrow.parquet as pq
        except ImportError:
            self.skipTest("Optional pyarrow unavailable")
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "tiny.parquet"
            audio = [{"bytes": bytes([i])} for i in range(10)]
            pq.write_table(pa.table({"audio": audio, "transcription": list("abcdefghij")}), path)
            self.assertEqual(list(data.parquet(path, "earnings22", {8})), [(8, "i", b"\x08")])
