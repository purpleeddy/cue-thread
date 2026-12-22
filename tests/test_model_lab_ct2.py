"""Offline research adapter tests. No optional libraries or real weights required."""

import hashlib
import json
import os
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from tools.model_lab import ct2


def make_checkpoint(root):
    path = root / "opus-mt-tc-big-en-ko"
    path.mkdir()
    name = "Helsinki-NLP/" + path.name
    siblings, pins = [], []
    for filename in (
        "config.json",
        "generation_config.json",
        "special_tokens_map.json",
        "tokenizer_config.json",
        "vocab.json",
        "model.safetensors",
        "source.spm",
        "target.spm",
    ):
        blob = filename.encode()
        (path / filename).write_bytes(blob)
        key = hashlib.sha1(f"blob {len(blob)}\0".encode() + blob, usedforsecurity=False).hexdigest()
        item = {"rfilename": filename, "size": len(blob), "blobId": key}
        if not filename.endswith(".json"):
            key = hashlib.sha256(blob).hexdigest()
            item["lfs"] = {"sha256": key}
        siblings.append(item)
        pins.append((filename, len(blob), key))
    meta = {"id": name, "sha": "a" * 40, "siblings": siblings}
    path.with_suffix(".json").write_text(json.dumps(meta))
    identity = json.dumps([name, meta["sha"], sorted(pins)], separators=(",", ":")).encode()
    return path, {name: hashlib.sha256(identity).hexdigest()}


class ResearchTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.model, pins = make_checkpoint(self.root)
        self.enterContext(patch.dict(ct2.PINS, pins))
        self.tokenizer = Mock(model_max_length=512, unk_token_id=0, eos_token_id=2)
        self.tokenizer.spm_source.encode.return_value = [42]
        self.tokenizer.encode.return_value = [0, 2]
        self.tokenizer.convert_ids_to_tokens.side_effect = lambda ids: list(map(str, ids))
        self.tokenizer.get_lang_token.return_value = "__en__"
        self.tokenizer.decode.return_value = "Target"
        self.engine = Mock(compute_type="int8_float32")
        self.engine.translate_batch.side_effect = lambda rows, **kw: [
            SimpleNamespace(hypotheses=[["answer"]]) for _ in rows
        ]

    def test_source_file_and_metadata_tampering(self):
        self.assertEqual(ct2.verify_source(self.model)[1], "a" * 40)
        weights = self.model / "model.safetensors"
        weights.write_bytes(b"x" * weights.stat().st_size)
        with self.assertRaisesRegex(ct2.Invalid, "hash"):
            ct2.verify_source(self.model)
        sidecar = self.model.with_suffix(".json")
        sidecar.write_text(json.dumps(dict(ct2.load(sidecar), sha="b" * 40)))
        with self.assertRaisesRegex(ct2.Invalid, "revision"):
            ct2.verify_source(self.model)

    def test_source_indices_and_multilingual_prefix(self):
        for mode, expected_ids, unknown in (
            ("source-ids", ["42", "2"], 0),
            ("hf", ["0", "2"], 1),
            ("m2m100", ["0", "2"], 1),
        ):
            _, _, count = ct2.translate(self.tokenizer, self.engine, [{"text": "hello"}], "en", mode, 1)
            call = self.engine.translate_batch.call_args
            self.assertEqual(call.args[0], [expected_ids])
            self.assertEqual(call.kwargs["target_prefix"], [["__en__"]] if mode == "m2m100" else None)
            self.assertEqual(count, unknown)

    def test_conversion_and_development_results(self):
        def export(path, quantization):
            self.assertEqual(quantization, "int8")
            Path(path).mkdir()
            (Path(path) / "model.bin").write_bytes(b"int8")

        converter = Mock()
        converter.return_value.convert.side_effect = export
        bundle = self.root / "bundle"
        ct = Mock(__version__="4")
        ct.converters.TransformersConverter = converter
        ct.Translator.return_value = self.engine
        hf = Mock()
        hf.AutoTokenizer.from_pretrained.return_value = self.tokenizer
        self.enterContext(patch.dict("sys.modules", {"ctranslate2": ct, "transformers": hf}))
        self.enterContext(patch.dict(os.environ))
        self.enterContext(patch("builtins.print"))
        self.assertEqual(ct2.main(["convert", str(self.model), "--out", str(bundle)]), 0)
        self.assertEqual(os.environ["HF_HUB_OFFLINE"], "1")
        self.assertFalse(converter.call_args.kwargs["trust_remote_code"])
        turns = self.root / "turns.jsonl"
        turns.write_text('{"text":"Private","start_ms":1,"end_ms":20}\n' * 2)
        args = ["run", str(bundle), str(turns), "--target", "ko", "--out"]
        for n in (1, 2):
            out = self.root / str(n)
            self.assertEqual(ct2.main([*args, str(out), "--batch-size", str(n)]), 0)
            row, _ = ct2.lines(out / "results.jsonl")
            self.assertEqual(row["korean"], "Target")
            self.assertEqual(row["input"]["source_sha256"], hashlib.sha256(b"Private").hexdigest())
            self.assertNotIn("Private", str(row))
            self.assertEqual(row["translation_ms"] is None, n == 2)
            summary = ct2.load(out / "summary.json")
            self.assertNotIn("Private", str(summary))
            self.assertEqual(len(summary["calls_ms"]), 2 // n)
        self.assertTrue(hf.AutoTokenizer.from_pretrained.call_args.kwargs["local_files_only"])
        self.assertFalse(hf.AutoTokenizer.from_pretrained.call_args.kwargs["trust_remote_code"])
        turns.write_text('{"text":"Private","start_ms":1,"end_ms":20,"split":"holdout"}\n')
        self.assertEqual(ct2.main([*args, str(self.root / "rejected")]), 2)
        (bundle / "model/model.bin").write_bytes(b"corrupt")
        self.assertEqual(ct2.main([*args, str(self.root / "bad")]), 2)
        self.assertEqual(ct.Translator.call_count, 2)
