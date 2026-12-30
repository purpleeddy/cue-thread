import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.model_lab import manifest, report, score, short_replies


def trial(case, text):
    item = {"text": text, "start_ms": 0, "end_ms": case["samples"] // 16}
    return score.asr(case, {"id": "clip", "elapsed_ms": 1, "results": [item] if text else []})[0]


class ShortReplies(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.output = self.root / "screen"
        self.models = {"wsmall": "q5", "wsmallq8": "q8"}
        self.audio = {}
        self.table = manifest.load(short_replies.FIXTURES / "short-replies.json")
        self.pins = self.root / "short-replies.json"
        hashes = set()
        # Retain the public IDs, offsets and references. Substitute deterministic PCM.
        for item in self.table["original"] + self.table["extended"]:
            name, video = item["fixture"] + ".json", item["video"]
            rows = manifest.load(short_replies.FIXTURES / name)
            (source,) = [row for row in rows if row.get("video", row["id"]) == video]
            self.assertEqual(source["split"], "development")
            audio = bytearray(source["duration_ms"] * 32)
            for reply in item["replies"]:
                self.assertTrue(manifest.valid_hash(reply["pcm_sha256"]))
                hashes.add(reply["pcm_sha256"])
                a, b = reply["start_ms"] * 32, reply["end_ms"] * 32
                self.assertLessEqual(b, len(audio))
                audio[a:b] = bytes([len(hashes)]) * (b - a)
                reply["pcm_sha256"] = hashlib.sha256(audio[a:b]).hexdigest()
            self.audio[video] = self.root / f"{video}.pcm"
            self.audio[video].write_bytes(audio)
            fake = self.root / name
            sources = manifest.load(fake) if fake.exists() else []
            sources.append(dict(source, pcm_sha256=hashlib.sha256(audio).hexdigest()))
            fake.write_text(json.dumps(sources), encoding="utf-8")
        self.assertEqual(len(hashes), 17)
        self.enterContext(patch.object(short_replies, "FIXTURES", self.root))

    def build(self, *, extended=False):
        self.pins.write_text(json.dumps(self.table), encoding="utf-8")
        group = self.table["extended" if extended else "original"]
        audio = {item["video"]: self.audio[item["video"]] for item in group}
        return short_replies.build(self.output, audio, self.models, extended=extended)

    def test_quick_asr_counts_wrong_and_missing_separately(self):
        data = manifest.load(self.build())
        cases = manifest.cases_for(data["cases"], self.output, "development", {"asr"})
        self.assertEqual([case["source"] for case in cases], ["en"] * 5 + ["ko"] * 4)
        self.assertTrue(all((case["recognition"], case["target"]) == ("auto", "en") for case in cases))

        replies = ["Yes.", "OK.", "True.", "Okay.", "Yes.", "MBC 뉴스입니다.", "네.", "예.", "Bye, bye."]
        trials = [trial(case, text) for case, text in zip(cases, replies, strict=True)]
        result = report.pooled({"asr": "wsmallq8"}, trials)
        self.assertEqual(result["checks"]["term/source_text"], {"hits": 6, "total": 9})
        self.assertEqual(result["counts"]["missing_reference_turns"], 0)
        self.assertEqual(trial(cases[5], "")["counts"]["missing_reference_turns"], 1)
        examples = [(2, "Sure.", True), (5, "네, 뉴스", False), (8, "네, 네.", True), (8, "네", False)]
        for case, text, expected in examples:
            self.assertEqual(trial(cases[case], text)["checks"]["term/source_text/0"], expected)
        with self.assertRaisesRegex(manifest.Invalid, "new directory"):
            self.build()

    def test_extended_set_scores_complete_replies_in_order(self):
        data = manifest.load(self.build(extended=True))
        cases = manifest.cases_for(data["cases"], self.output, "development", {"asr"})
        self.assertEqual([case["source"] for case in cases], ["en"] * 6 + ["ko"] * 2)
        replies = ["Yeah.", "O.K.", "THANK  YOU!", "Second.", "Yes.", "Sure.", "네.", "네"]
        trials = [trial(case, text) for case, text in zip(cases, replies, strict=True)]
        result = report.pooled({"asr": "wsmallq8"}, trials)
        self.assertEqual(result["checks"]["term/source_text"], {"hits": 8, "total": 8})
        for text in ["You thank.", "Thank.", "Thankyou", "Thanks", "Thank you all.", "Thank, you."]:
            self.assertFalse(trial(cases[2], text)["checks"]["term/source_text/0"], text)

    def test_changed_inputs_leave_no_output(self):
        first = self.table["original"][0]
        reply = first["replies"][0]
        for change in ({"end_ms": 99999}, {"start_ms": 13001}, {"pcm_sha256": "0" * 64}):
            with patch.dict(reply, change), self.assertRaises(manifest.Invalid):
                self.build()
            self.assertFalse(self.output.exists())
        self.audio[first["video"]].write_bytes(b"\0\0")
        with self.assertRaisesRegex(manifest.Invalid, "SHA-256"):
            self.build()
        self.assertFalse(self.output.exists())

    def test_other_splits_are_never_extracted(self):
        fixture = self.root / "meeting-committee.json"
        rows = manifest.load(fixture)
        rows[0]["split"] = "holdout"
        fixture.write_text(json.dumps(rows), encoding="utf-8")
        with self.assertRaisesRegex(manifest.Invalid, "development"):
            self.build()
        self.assertFalse(self.output.exists())
