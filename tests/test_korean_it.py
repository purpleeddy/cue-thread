import json
import unittest
from pathlib import Path
from unittest.mock import patch
from tempfile import TemporaryDirectory

import korean_it as it


class KoreanITTest(unittest.TestCase):
    def test_manifest_and_rules_cover_same_speech_clips(self):
        cases = json.loads(it.MANIFEST.read_text())
        self.assertEqual(len({x["video"] for x in cases}), 10)
        self.assertEqual({x["id"] for x in cases if x["reference"] == "manual"}, set(it.RULES))
        for case in cases:
            self.assertRegex(case["pcm_sha256"], "^[0-9a-f]{64}$")
            self.assertEqual(case["duration_ms"], 29500)
            self.assertEqual(len(case["checkpoints"]), 3 if case["id"] in it.RULES else 0)
            self.assertFalse(any(v for k, v in it.check_case(case, []).items()
                                 if k not in ("no-captions", "no-hangul")))

    def test_correct_source_wrong_numbers(self):
        case = {"id": "6y_lR3yjg7k", "reference": "manual"}
        row = dict(status="final", source_text="십이 코어 백이십팔기가 메모리 15분 아이들 상태",
                   target_text="Twenty-two cores and eighty-eight threads, 15 minutes.")
        flags = it.check_case(case, [row])
        for name in ("cores", "memory"):
            self.assertTrue(flags[name + "/source_text"])
            self.assertFalse(flags[name + "/target_text"])
        row["target_text"] = "12 cores and 128 GB of memory, 15 minutes idle."
        self.assertTrue(all(it.check_case(case, [row]).values()))

    def test_mixed_script_core_count_requires_a_whole_quantity_and_unit(self):
        case = {"id": "6y_lR3yjg7k", "reference": "manual"}
        for text, expected in [("12 core, 128GB memory을", True), ("십이 코어에", True),
                               ("112 cores", False), ("0.12 cores", False), ("12 coreless", False)]:
            row = dict(status="final", source_text=text, target_text="12 cores")
            self.assertEqual(it.check_case(case, [row])["cores/source_text"], expected)

    def test_lambda_alone_does_not_guarantee_correct_network_names(self):
        case = {"id": "7lOahOMThrA", "reference": "manual"}
        row = dict(status="final", source_text="람다와 클라우드 플라워",
                   target_text="Lambda and Cloud Flower")
        flags = it.check_case(case, [row])
        for field in ("source_text", "target_text"):
            self.assertTrue(flags["lambda/" + field])
            self.assertFalse(flags["cloudflare/" + field])

    def test_music_rejects_even_english_only_hallucinations(self):
        case = {"reference": "music"}
        self.assertTrue(it.check_case(case, [])["no-captions"])
        self.assertFalse(it.check_case(case, [{"target_text": "Hello."}])["no-captions"])

    def test_missing_audio_stops_before_replay(self):
        with TemporaryDirectory() as tmp, patch.object(it.subprocess, "run") as run:
            root = Path(tmp)
            with self.assertRaises(FileNotFoundError):
                it.score(root, root / "out", Path("CueThread"))
            run.assert_not_called()

    def test_transient_music_caption_is_an_error_even_when_removed_later(self):
        early = dict(event="caption", visibility="ui_tick", source_end_ms=14540,
                     target_text="Oh.", status="partial")
        self.assertTrue(it.music_preview([early], [(13240, 18440)]))
        self.assertFalse(it.music_preview([early], [(0, 5200)]))
        self.assertFalse(it.music_preview([dict(early, target_text="")], [(13240, 18440)]))
