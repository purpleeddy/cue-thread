import copy
import unittest

import it_generalization as it


class GeneralizationTest(unittest.TestCase):
    def setUp(self):
        self.old = {"a": dict(profile={"asr": "A"}, failures=[], timing=[(950, 140)],
                             checks={"source_text/0": True, "target_text/0": False})}
        self.new = copy.deepcopy(self.old)
        self.budgets = {"p50": 100, "p95": 200}

    def compare(self):
        return it.compare(self.old, self.new, self.budgets)

    def test_distinct_sources_and_splits(self):
        dev, test = it.suite("development"), it.suite("holdout")
        self.assertEqual((len(dev), len(test)), (15, 5))
        self.assertFalse({c["id"] for c in dev} & {c["id"] for c in test})
        self.assertFalse(it.suite("other"))

    def test_new_round_does_not_reuse_existing_audio_or_source_videos(self):
        manifest = it.MANIFEST.with_name("it_round4.json")
        for field in ("id", "pcm_sha256"):
            previous = {c[field] for split in ("development", "holdout") for c in it.suite(split)}
            for split in ("development", "holdout"):
                for c in it.suite(split, manifest):
                    self.assertNotIn(c[field], previous)

    def test_improvement_cannot_cancel_another_regression(self):
        self.new["a"]["checks"] = {"source_text/0": False, "target_text/0": True}
        result = self.compare()
        self.assertFalse(result["passed"])
        self.assertEqual(result["gains"], ["a/target_text/0"])
        self.assertEqual(result["failures"], ["a/source_text/0"])

    def test_incompatible_runs_rejected(self):
        self.new["a"]["profile"]["asr"] = "B"
        with self.assertRaises(ValueError):
            self.compare()
        self.new.clear()
        with self.assertRaises(ValueError):
            self.compare()

    def test_latency_limit_and_coverage(self):
        self.new["a"]["timing"] = [(1050, 240)]
        self.assertTrue(self.compare()["passed"])
        self.new["a"]["timing"] = [(951, 140)] * 9 + [(1151, 340)]
        self.assertEqual(self.compare()["failures"], ["first/p95"])
        self.new["a"]["timing"] = []
        self.new["a"]["failures"] = ["missing_or_unfinished"]
        self.assertFalse(self.compare()["passed"])

    def test_revisions_withdrawals_and_speaker_only_updates(self):
        first = dict(event="caption", id="c", source_text="회의", target_text="Meeting",
                     end_ms=1300, final_input=True, status="final", wall_ms=1250)
        edit = dict(first, target_text="Conference", wall_ms=4500)
        speaker = dict(edit, speaker="B", wall_ms=4600)
        self.assertEqual(it.stable_final([first, edit, speaker])["c"][1] - 1300, 3200)
        gap = dict(edit, status="partial", wall_ms=4550)
        self.assertEqual(it.stable_final([first, edit, gap, speaker])["c"][1], 4600)
        removed = dict(event="caption_removed", withdrawn=True, id="c")
        self.assertFalse(it.stable_final([first, removed]))

    def test_independent_source_and_target(self):
        case = dict(checks=[["세 번", "three times|thrice"]])
        row = dict(source_text="책상 세 번 샀어요", target_text="I bought three desks.")
        self.assertEqual(it.checks(case, [row]), {"source_text/0": True, "target_text/0": False})
