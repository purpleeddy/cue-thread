import io
import json
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory

import english_guard as guard


def write_jsonl(path, rows):
    path.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")


class EnglishGuardTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.baseline = root / "baseline.jsonl"
        self.candidate = root / "candidate.jsonl"
        self.old = root / "old"
        self.new = root / "new"
        self.rows = [
            dict(start_ms=i, end_ms=i + 1, korean="private output", error=None,
                 review="private review" if i == 1 else None, translation_ms=i,
                 input={"source_fingerprint": str(i), "diagnostics": {"retry": False}})
            for i in range(1, 21)
        ]
        for path in (self.baseline, self.candidate):
            write_jsonl(path, self.rows)
        for folder in (self.old, self.new):
            self.replay(folder)

    def replay(self, folder, *, meta=None, summary=None, caption=None, count=2, audio=None,
               timing=None, coverage=None):
        folder.mkdir(exist_ok=True)
        source = "/private/file.wav" if folder == self.old else "/private/dir/../file.wav"
        header = dict(event="metadata", speed=1, measurement="production_path_paced",
                      recognition="en", target="ko", asr="A", translation="B",
                      source_path=source, source_probe={"format": {"filename": source}},
                      session=folder.name, requested_duration_ms=None)
        header.update(meta or {})
        end = dict(event="summary", completed=True, asr_drained=True, asr_error=False,
                   decode_error=None, speaker_notice="", stop_timed_out=False, padding_samples=0,
                   caption_dropped=0, pending_translations=0, pending_speakers=0,
                   audio_samples=32000, audio_ms=2000, caption_count=count,
                   audio=dict(produced_samples=32000, consumed_samples=32000,
                              overwritten_unconsumed_samples=0, unavailable_reads=0))
        end.update(summary or {})
        end["audio"].update(audio or {})
        write_jsonl(folder / "events.jsonl", [header, end])
        latency = {name: dict(count=count, p50_ms=100, p95_ms=200)
                   for name in guard.REPLAY_TIMINGS}
        latency["coverage"] = dict(retained=count, final_input=count, pending=0,
                                   never_korean=0, untranslated=0, uncertain=0)
        latency["coverage"].update(coverage or {})
        for name, values in (timing or {}).items():
            latency[name].update(values)
        (folder / "summary.json").write_text(json.dumps(
            dict(end, recognition="en", caption_latency=latency)), encoding="utf-8")
        captions = [
            dict(start_ms=i * 1000, end_ms=i * 1000 + 1000, source_start_ms=i * 1000,
                 source_end_ms=i * 1000 + 1000, final_input=True, status="final",
                 english="private source", korean="private output", speaker=folder.name)
            for i in range(count)
        ]
        if captions:
            captions[-1].update(caption or {})
        write_jsonl(folder / "captions.jsonl", captions)

    def run_guard(self, code=0, p50=0, p95=0, expected=20):
        output = io.StringIO()
        with redirect_stdout(output):
            actual = guard.main([
                str(self.baseline), str(self.candidate), str(self.old), str(self.new),
                "--max-p50-increase-ms", str(p50), "--max-p95-increase-ms", str(p95),
                "--expected-rows", str(expected),
            ])
        self.assertEqual(actual, code, output.getvalue())
        self.assertNotIn("private", output.getvalue())
        result = json.loads(output.getvalue())
        self.assertEqual(result["passed"], code == 0)
        return result

    def test_post_run_wait_stats_do_not_mask_mismatched_audio_counters(self):
        for folder in (self.old, self.new):
            self.replay(folder, meta={"microphone_track": "mic.wav"},
                        summary={"microphone_samples": 32000, "microphone_audio": dict(
                            consumed_samples=32000, produced_samples=32000,
                            overwritten_unconsumed_samples=0, unavailable_reads=0)})
        path = self.new / "summary.json"
        data = json.loads(path.read_text())
        for track in ("audio", "microphone_audio"):
            data[track]["asr_read_wait"] = {"count": 17, "p95_ms": 5}
        path.write_text(json.dumps(data))
        self.run_guard()
        for track in ("audio", "microphone_audio"):
            data[track]["consumed_samples"] -= 1
            path.write_text(json.dumps(data))
            self.run_guard(code=2)
            data[track]["consumed_samples"] += 1

    def test_agreeing_events_cannot_hide_lost_microphone_input(self):
        for folder in (self.old, self.new):
            self.replay(folder, meta={"microphone_track": "mic.wav"},
                        summary={"microphone_samples": 32000, "microphone_audio": dict(
                            consumed_samples=0 if folder == self.new else 32000,
                            produced_samples=32000, overwritten_unconsumed_samples=0,
                            unavailable_reads=0)})
        self.run_guard(code=2)

    def test_legacy_metadata_must_unambiguously_identify_english(self):
        self.replay(self.new, meta={"bilingual": False})
        events = self.old / "events.jsonl"
        meta, end = guard.rows(events)
        del meta["target"], meta["recognition"]
        meta["bilingual"] = False
        write_jsonl(events, [meta, end])
        summary = self.old / "summary.json"
        data = json.loads(summary.read_text())
        del data["recognition"]
        summary.write_text(json.dumps(data))
        self.run_guard()
        write_jsonl(events, [dict(meta, bilingual=True), end])
        self.run_guard(code=2)

    def test_nearest_rank_and_inclusive_budgets(self):
        write_jsonl(self.candidate, [dict(row, translation_ms=row["translation_ms"] + 5)
                                     for row in self.rows])
        report = self.run_guard(p50=5, p95=5)
        self.assertEqual(report["baseline"]["reviews"], 1)
        self.assertEqual(report["baseline"]["translation"],
                         {"count": 20, "p50_ms": 10, "p95_ms": 19})
        self.assertEqual(self.run_guard(1, p50=4, p95=5)["failures"], ["translation.p50_ms"])
        self.assertEqual(self.run_guard(1, p50=5, p95=4)["failures"], ["translation.p95_ms"])
        self.run_guard(2, p50=-1)
        self.run_guard(2, p95="nan")

    def test_same_review_count_or_same_text_does_not_hide_changed_rows(self):
        for field, value in [
            ("review", "private changed"), ("error", "private error"), ("korean", "changed"),
            ("input", dict(self.rows[0]["input"], diagnostics={"retry": 0})), ("end_ms", 5),
        ]:
            with self.subTest(field=field):
                write_jsonl(self.candidate, [dict(self.rows[0], **{field: value}), *self.rows[1:]])
                self.assertEqual(self.run_guard(1)["changes"]["translation"][field], 1)

    def test_truncated_or_failed_translations_cannot_pass_even_if_identical(self):
        write_jsonl(self.candidate, self.rows[:-1])
        self.assertIn("translation.rows", self.run_guard(1)["failures"])
        write_jsonl(self.baseline, self.rows[:-1])
        self.assertIn("translation.rows", self.run_guard(1)["failures"])
        for path in (self.baseline, self.candidate):
            write_jsonl(path, [dict(self.rows[0], korean=None, error="private"), *self.rows[1:]])
        self.assertIn("translation.incomplete", self.run_guard(1)["failures"])

    def test_missing_or_malformed_results_fail_closed(self):
        for value in ([], [dict(self.rows[0], translation_ms=None)], [dict(self.rows[0], input={})]):
            write_jsonl(self.candidate, value)
            self.run_guard(2)
        self.candidate.write_text("private malformed data")
        self.run_guard(2)
        self.candidate.unlink()
        self.run_guard(2)

    def test_caption_changes_and_omissions(self):
        for field, value in (("start_ms", 990), ("source_end_ms", 1900),
                             ("english", "different"), ("korean", "different")):
            self.replay(self.new, caption={field: value})
            self.assertEqual(self.run_guard(1)["changes"]["replay"][field], 1)
        self.replay(self.new, count=1)
        self.assertIn("replay.captions", self.run_guard(1)["failures"])
        self.replay(self.new, caption={"status": "uncertain"})
        self.assertEqual(self.run_guard(1)["changes"]["replay"]["status"], 1)
        for caption in ({"final_input": False}, {"korean": " "}):
            self.replay(self.new, caption=caption)
            self.assertIn("replay.incomplete", self.run_guard(1)["failures"])

    def test_incompatible_or_lossy_replay(self):
        for change in (
            {"summary": {"completed": False}}, {"summary": {"caption_dropped": 1}},
            {"summary": {"pending_translations": 1}}, {"summary": {"caption_count": 1}},
            {"audio": {"unavailable_reads": 1}}, {"audio": {"consumed_samples": 31999}},
            {"coverage": {"never_korean": 1}}, {"meta": {"asr": "other"}},
            {"meta": {"source_path": "private other"}}, {"meta": {"target": "en"}},
        ):
            with self.subTest(change=change):
                self.replay(self.new, **change)
                self.run_guard(2)
        self.replay(self.new)
        events = self.new / "events.jsonl"
        events.write_text(events.read_text().splitlines()[0])
        self.run_guard(2)

    def test_replay_budgets_and_missing_samples(self):
        self.replay(self.new, timing={"first_korean": {"p50_ms": 120},
                                      "final_korean": {"p95_ms": 280}})
        self.run_guard(p50=20, p95=80)
        self.assertEqual(self.run_guard(1, p50=19, p95=79)["failures"],
                         ["first_korean.p50_ms", "final_korean.p95_ms"])
        self.replay(self.new, timing={"final_korean_from_last_voice": {"count": 1}})
        self.assertIn("final_korean_from_last_voice.count", self.run_guard(1)["failures"])
        self.replay(self.new, timing={"first_korean": {"p95_ms": None}})
        self.run_guard(2)
