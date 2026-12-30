import io
import json
import sys
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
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

    def test_lab_export_uses_the_existing_audio_checks_and_no_inference(self):
        argv = ["bilingual_meeting.py", *meeting.SUITES, "--lab-cases", "5"]
        output = io.StringIO()
        with (patch.object(sys, "argv", argv), redirect_stdout(output),
              patch.object(meeting.it, "verify_audio") as verify,
              patch.object(meeting.subprocess, "run") as run):
            self.assertEqual(meeting.main(), 0)
            run.assert_not_called()
        rows = json.loads(output.getvalue())
        self.assertEqual(len(rows), 20)
        self.assertEqual(len({r["group"] for r in rows}), 20)
        self.assertEqual(verify.call_count, len(rows))
        for row, call in zip(rows, verify.call_args_list, strict=True):
            path, case = call.args
            self.assertEqual(row["audio"], str(path))
            self.assertEqual(row["id"], case["suite"] + "-" + case["id"])
            self.assertEqual(row["group"], case["video"])
            self.assertEqual(row["pcm_sha256"], case["pcm_sha256"])
            self.assertEqual(row["checks"], case["checks"])
            self.assertEqual(row["recognition"], "auto")
            self.assertEqual(row["split"], "development")
            self.assertEqual((row["source"], row["target"], row["condition"]),
                             ("en", "ko", "meeting") if case["target"] == "ko" else ("ko", "en", "technology"))
        for name in meeting.SUITES:
            expected = [c["id"] for c in meeting.suite("development") if c["suite"] == name][:5]
            self.assertEqual([r["id"] for r in rows if r["id"].startswith(name + "-")],
                             [name + "-" + key for key in expected])

    def test_lab_export_rejects_incomplete_groups_and_mixed_modes(self):
        for flags in (["0"], ["7"], ["1", "--split", "holdout"], ["1", "--results", "run"]):
            argv = ["bilingual_meeting.py", *meeting.SUITES, "--lab-cases", *flags]
            with (self.subTest(flags=flags), patch.object(sys, "argv", argv), redirect_stderr(io.StringIO()),
                  patch.object(meeting.it, "verify_audio") as verify, self.assertRaises(SystemExit)):
                meeting.main()
            verify.assert_not_called()

    def test_optional_committee_samples_do_not_pollute_holdout(self):
        cases = meeting.suite("all", committee=True)
        self.assertEqual(len(cases), 62)
        result = meeting.report(cases, SimpleNamespace(results=None))
        self.assertEqual(result["ko-en"]["videos"]["meeting"], 20)
        self.assertEqual(meeting.suite("holdout"), meeting.suite("holdout", committee=True))

    def test_cloud_name_must_survive_in_the_same_caption(self):
        case = next(c for c in meeting.suite("development") if c["id"] == "7ssJqq0hmBM")
        for source, target, expected in (
            ("애저를 써야", "use Azure", True),
            ("Azure", "Azure", True),
            ("애저에서 작업", "work in Azure", True),
            ("Azure는", "Azure", True),
            ("애절을 써야", "use Azure", False),
            ("애저", "Azureus", False),
            ("애저를 써야", "use Ajeol", False),
        ):
            with self.subTest(source=source, target=target):
                rows = [dict(source_text=source, target_text=target)]
                self.assertEqual(meeting.it.checks(case, rows)["aligned/2"], expected)
        split = [dict(source_text="애저를 써야", target_text="use it"),
                 dict(source_text="클라우드", target_text="Azure")]
        self.assertFalse(meeting.it.checks(case, split)["aligned/2"])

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

    def test_decade_accepts_grouped_years_but_not_substrings_of_a_different_number(self):
        case = next(c for c in meeting.suite("development") if c["id"] == "InsntOcybLU")
        for source, target, accepted in (
            ("1,990년대까지", "until the 1990s", True),
            ("천구백구십 년대", "the nineties", True),
            ("1990년대", "in the '90s", True),
            ("1990년대", "the 1,990s", True),
            ("1,090년대", "the 1990s", False),
            ("11990년대", "the 1990s", False),
            ("1990년대", "the 1090s", False),
            ("1990년대", "the 11990s", False),
            ("1990년대", "1,990,000", False),
        ):
            with self.subTest(source=source, target=target):
                checks = meeting.it.checks(case, [dict(source_text=source, target_text=target)])
                self.assertEqual(checks["aligned/1"], accepted)

    def test_missing_opening_or_tail_cannot_hide_behind_the_two_middle_terms(self):
        case = next(c for c in meeting.suite("development") if c["id"] == "InsntOcybLU")
        start = dict(source_text="모델을 이용한 방법이 나왔었는데.", target_text="Methods using a model.")
        middle = dict(source_text="음성 인식의 경우 1990년대까지", target_text="Speech recognition until the 1990s")
        tail = dict(source_text="성능 향상이 꾸준히 오다가.", target_text="Performance improved steadily.")
        for rows, expected in (
            ([middle], [True, True, False, False]),
            ([start, middle], [True, True, True, False]),
            ([start, middle, tail], [True] * 4),
            ([start, middle, dict(tail, target_text=""), dict(tail, source_text="다음")], [True, True, True, False]),
            ([start, middle, dict(tail, target_text="It kept rising steadily.")], [True, True, True, False]),
        ):
            checks = meeting.it.checks(case, rows)
            self.assertEqual([checks[f"aligned/{i}"] for i in range(4)], expected)

    def test_motion_can_be_adopted_under_different_names(self):
        case = next(c for c in meeting.suite("development") if (c["suite"], c["id"]) == ("public", "03"))
        for source, target, expected in (
            ("Motion carries.", "의결안은 통과되었습니다.", True),
            ("The motion carried.", "그 발의는 통과된 것으로 간주하겠습니다.", True),
            ("Motion carries.", "동의안이 가결됐습니다.", True),
            ("Motion carries.", "안건은 통과되지 않았습니다.", False),
            ("Motion carries.", "안건은 부결. 예산은 통과됐습니다.", False),
            ("A motion carrier.", "안건은 통과되었습니다.", False),
        ):
            with self.subTest(target=target):
                result = meeting.it.checks(case, [{"source_text": source, "target_text": target}])
                self.assertEqual(result["aligned/1"], expected)

    def test_budget_and_order_survive_on_both_sides_of_the_caption(self):
        rules = json.loads((Path(__file__).parent / "fixtures/meeting-anchors.json").read_text(encoding="utf-8"))
        budget, order = rules["budget"], rules["before_deploy"]
        mixed = "배포하기 전에, run the tests."
        for rule, language, output, source, target, expected in (
            (budget, "ko", "en", "예산은 3억 5천만 원입니다.", "The budget is 350 million won.", True),
            (budget, "ko", "en", "3억 5,000만원", "KRW 350,000,000", True),
            (budget, "en", "ko", "Three hundred and fifty million won.", "삼억 오천만 원입니다.", True),
            (budget, "en", "ko", "350 million won", "350,000,000원", True),
            (budget, "en", "ko", "The budget is $350 million.", "3억 5천만 원", False),
            (budget, "ko", "en", "3억 5000만 원", "350 million", False),
            (budget, "en", "ko", "1,350,000,000 won", "350,000,000원", False),
            (budget, "ko", "en", "3억 5000만 원", "₩350,000,000", True),
            (budget, "ko", "en", "3억 5000만 원", "350 million yen", False),
            (budget, "ko", "en", "13억 5천만 원", "350 million won", False),
            (order, "mixed", "en", mixed, "Before deploying, run the tests.", True),
            (order, "mixed", "en", mixed, "Run the tests before deployment.", True),
            (order, "mixed", "en", mixed, "Before distributing, run the tests.", False),
            (order, "mixed", "ko", mixed, "배포하기 전에, 테스트를 실행하십시오.", True),
            (order, "mixed", "en", "Run the tests.", "Run the tests before deployment.", False),
            (order, "mixed", "ko", "People are getting ready, run the tests.", "테스트를 실행하십시오.", False),
            (order, "mixed", "en", mixed, "Run the tests.", False),
            (order, "mixed", "ko", mixed, "배포 후 테스트를 실행하십시오.", False),
        ):
            with self.subTest(source=source, target=target):
                case = {"suite": "development", "checks": [[rule[language], rule[output]]]}
                result = meeting.it.checks(case, [{"source_text": source, "target_text": target}])
                self.assertEqual(result["aligned/0"], expected)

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
