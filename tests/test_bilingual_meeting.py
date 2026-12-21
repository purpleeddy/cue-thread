import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import bilingual_meeting as meeting


class BilingualMeetingTest(unittest.TestCase):
    def test_distinct_videos_and_splits(self):
        cases = meeting.suite("all")
        self.assertEqual(len(cases), 46)
        for field in ("video", "pcm_sha256"):
            self.assertEqual(len({case[field] for case in cases}), len(cases))
        self.assertCountEqual(cases, meeting.suite("development") + meeting.suite("holdout"))
        result = meeting.report(cases, SimpleNamespace(results=None))
        self.assertEqual(result["en-ko"]["videos"], {"meeting": 25})
        self.assertEqual(result["ko-en"]["videos"], {"meeting": 4, "panel": 11, "discussion": 6})

    def test_optional_committee_samples_do_not_pollute_holdout(self):
        cases = meeting.suite("all", committee=True)
        self.assertEqual(len(cases), 62)
        result = meeting.report(cases, SimpleNamespace(results=None))
        self.assertEqual(result["ko-en"]["videos"]["meeting"], 20)
        self.assertEqual(meeting.suite("holdout"), meeting.suite("holdout", committee=True))

    def test_meaning_checks(self):
        cases = {(case["suite"], case["id"]): case for case in meeting.suite("all")}
        for suite, key, source, correct, wrong in (
            ("public", "07", "January 31", "1월 31일", "11월 31일"),
            ("fresh", "10", "three dot three dot one", "버전 3.3.1", "버전 3.3.10"),
            ("public", "06", "I have no report", "보고할 게 없습니다", "보고할 게 있습니다"),
            ("public", "01", "2,400 meals", "식사 2,400끼", "식사 12,400끼"),
            ("it", "vntis4-7Oko", "성과가 나지 않으면", "no results", "excellent results"),
        ):
            with self.subTest(key=key):
                for text, expected in ((correct, True), (wrong, False)):
                    checks = meeting.it.checks(cases[suite, key], [dict(source_text=source, target_text=text)])
                    self.assertTrue(checks["source_text/0"])
                    self.assertEqual(checks["target_text/0"], expected)

    def test_independent_hits_cannot_hide_a_split_pair(self):
        case = dict(suite="committee", checks=[["회의", "meeting"]])
        rows = [dict(source_text="회의", target_text="Please wait."),
                dict(source_text="기다리세요", target_text="Meeting")]
        flags = meeting.it.checks(case, rows)
        self.assertTrue(flags["source_text/0"] and flags["target_text/0"])
        self.assertFalse(flags["aligned/0"])
        self.assertTrue(meeting.it.checks(case, [dict(rows[0], target_text="Meeting")])["aligned/0"])

    def test_paired_latency_and_accuracy_gated_by_direction(self):
        cases = [next(c for c in meeting.suite("development") if c["target"] == t)
                 for t in ("ko", "en")]
        args = SimpleNamespace(results=Path("new"), baseline=Path("old"), p50=100, p95=200)

        def inspect(case, folder, target):
            self.assertEqual(case["target"], target)
            changed = folder.parts[0] == "new" and target == "ko"
            return dict(checks={"source_text/0": changed, "target_text/0": not changed},
                        failures=[], timing=[(1201 if changed else 950, 450)], profile={})

        with patch.object(meeting.it, "inspect", side_effect=inspect):
            result = meeting.report(cases, args)
        self.assertFalse(result["ko-en"]["failures"])
        self.assertCountEqual(result["en-ko"]["failures"],
                              ["public/01/target_text/0", "first/p50", "first/p95"])
        self.assertEqual(result["en-ko"]["gains"], ["public/01/source_text/0"])

    def test_korean_output_checked_against_final_event(self):
        case = meeting.suite("development")[0]
        samples = case["duration_ms"] * 16
        summary = dict(completed=True, audio_ms=case["duration_ms"], asr_error=False,
                       decode_error=False, caption_dropped=0, stop_timed_out=False,
                       pending_translations=0, pending_speakers=0, speaker_notice=None,
                       audio=dict(overwritten_unconsumed_samples=0, unavailable_reads=0,
                                  produced_samples=samples, consumed_samples=samples),
                       target="ko", recognition="auto", asr_drained=True, padding_samples=0,
                       caption_count=1)
        meta = dict(measurement="production_path_paced", stop_at_eof=True, speed=1,
                    clip_start_ms=0, source_path="sample.wav")
        caption = dict(event="caption", id="a", final_input=True, status="final",
                       source_text="2,400 meals", target_text="식사 2,400끼", start_ms=50,
                       end_ms=900, wall_ms=1500, timing=dict(first_target_wall_ms=800))
        with TemporaryDirectory() as temp, patch.object(meeting.it, "verify_audio"):
            folder = Path(temp)

            def inspect(target, settings, header, event, retained=None):
                (folder / "summary.json").write_text(json.dumps(settings))
                (folder / "events.jsonl").write_text(json.dumps(header) + "\n" + json.dumps(event))
                (folder / "captions.jsonl").write_text(json.dumps(retained or event))
                return meeting.it.inspect(case, folder, target=target)

            run = inspect("ko", summary, meta, caption)
            self.assertEqual(run["failures"], [])
            self.assertEqual(run["timing"], [(750, 600)])
            case["review_target"] = ["지리"]
            suspect = inspect("ko", summary, meta, dict(caption, target_text="지리 식사 2,400끼"))
            self.assertTrue(suspect["checks"]["aligned/0"])
            self.assertEqual(suspect["failures"], ["review_target/0"])
            reviewed = inspect("ko", summary, meta, dict(caption, status="uncertain"))
            self.assertEqual(reviewed["failures"], ["needs_review"])
            self.assertEqual(reviewed["timing"], [])
            with self.assertRaises(ValueError):
                inspect("ko", summary, dict(meta, microphone_track="mic.wav"), caption)
            with self.assertRaises(ValueError):
                inspect("en", summary, meta, caption)
            with self.assertRaises(ValueError):
                inspect("ko", summary, meta, caption, dict(caption, target_text="식사 400끼"))

            # English output uses neutral field names in both the journal and final rows.
            reverse = dict(caption, source_text="식사 2,400끼", target_text="2,400 meals")
            english = inspect("en", dict(summary, target="en"), dict(meta, target="en"), reverse)
            self.assertEqual(english["failures"], [])
            self.assertEqual(english["timing"], run["timing"])

            # Korean output records the target only in metadata. First English
            # is a source timestamp and must not count towards translation latency.
            del summary["target"]
            meta.update(target="ko", recognition="auto")
            caption["english"] = caption.pop("source_text")
            caption["korean"] = caption.pop("target_text")
            caption["timing"] = dict(first_english_wall_ms=80, first_korean_wall_ms=800)
            self.assertEqual(inspect("ko", summary, meta, caption), run)
            with self.assertRaises(ValueError):
                inspect("en", summary, meta, caption)
            with self.assertRaises(ValueError):
                inspect("ko", summary, meta, caption, dict(caption, korean="식사 400끼"))
            for invalid in (dict(meta, recognition="en"), dict(meta, target="en"),
                            {k: v for k, v in meta.items() if k != "target"}):
                with self.assertRaises(ValueError):
                    inspect("ko", summary, invalid, caption)
            with self.assertRaises(ValueError):
                inspect("ko", dict(summary, target="en"), meta, caption)
