import hashlib
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import patch
import wave

import live_benchmark as bench


class LiveBenchmark(unittest.TestCase):
    def test_startup_partitions_connect_time_with_either_rpc_order(self):
        self.assertEqual(bench.startup_phases({"connect_ms": 80}), {})
        marks = dict(initialized=3, imports=8, account=10, thread=12, offer=13,
                     accepted=14, answer=40, remote=42, connected=70)
        for ack, answer in [(14, 40), (40, 14), (40, 40)]:
            phases = bench.startup_phases(dict(connect_ms=80, startup_ms=dict(
                marks, accepted=ack, answer=answer)))
            self.assertEqual(sum(phases.values()), 80)
            self.assertEqual(phases["wait_for_answer"], max(0, answer - ack))
            self.assertEqual(phases["wait_for_ack"], max(0, ack - answer))
            self.assertEqual(phases["account_wait"], 2)
        for change in [dict(account=7), dict(answer=43), dict(connected=81),
                       dict(thread=True), dict(extra="private"), dict(offer=None)]:
            with self.assertRaises(ValueError):
                bench.startup_phases(dict(connect_ms=80, startup_ms={**marks, **change}))

    def test_korean_cloudflare_check_accepts_brand_spelling_but_not_player(self):
        pattern = next(c["checks"]["Cloudflare"][0] for c in bench.CASES
                       if "Cloudflare" in c["checks"])
        for text in ("클라우드 플레어로", "저희가 Cloudflare도", "Cloud Flare로"):
            self.assertRegex(text, re.compile(pattern, re.I))
        for text in ("클라우드플레이어", "cloud player", "cloudflared"):
            self.assertNotRegex(text, re.compile(pattern, re.I))

    def test_active_active_requires_both_parts_across_scripts(self):
        src, dst = next(c["checks"]["active"] for c in bench.CASES if c["id"] == "k7lOahOMThrA")
        for term in ("액티브 액티브", "액티브-액티브로", "Active Active 상태", "active-active를"):
            self.assertRegex(term, re.compile(src, re.I))
        for pattern in (src, dst):
            self.assertRegex("Active‑Active.", re.compile(pattern, re.I))
            for term in ("액티브", "inactive-active", "Active", "active actively", "active-passive"):
                self.assertNotRegex(term, re.compile(pattern, re.I))

    def test_cue_latency_uses_persistent_unique_translation_after_correction(self):
        case = dict(checks={k: ("", k) for k in ("회의", "안건", "2월", "예산", "승인")})
        checks = dict.fromkeys(case["checks"], "same")
        checks["예산"] = "missing_source"
        checks["승인"] = "split"
        events = [
            '0 {"event":"ready"}',
            '0.2 {"event":"delta","role":"user","text":"회의"}',
            '0.4 {"event":"delta","role":"assistant","text":"회의 안"}',
            '0.6 {"event":"delta","role":"assistant","text":"건 2월"}',
            '0.9 {"event":"done","role":"assistant","text":"안건 2월"}',
            '1.0 {"event":"done","role":"assistant","text":"안건 2월"}',
            '1.1 {"event":"delta","role":"assistant","text":"회의 2월 예산"}',
            '1.4 {"event":"done","role":"assistant","text":"회의 2월 예산 승인"}',
        ]
        self.assertEqual(bench.retained_cues(case, checks, events),
                         {"회의": 1100, "안건": 600, "2월": None, "예산": None, "승인": 1400})

    def test_source_spacing_final_does_not_reset_number_but_correction_does(self):
        case = dict(checks={"minutes": (r"\d+\s*분", "minutes")})
        events = [
            '0.2 {"event":"delta","role":"user","text":"5분"}',
            '0.4 {"event":"delta","role":"assistant","text":"five minutes"}',
        ]
        for final, expected in (("5 분", 200), ("6 분", 900)):
            lines = events + ['0.9 {"event":"done","role":"user","text":"%s"}' % final]
            self.assertEqual(bench.retained_cues(case, {"minutes": "same"}, lines, role="user"),
                             {"minutes": expected})

    def test_cue_lag_counts_missing_and_compares_distinct_source_times(self):
        items = [
            dict(source_cues_ms=dict(a=300, b=100, c=300, d=500),
                 cue_lag_ms=dict(a=100, b=-100, c=300, d=None)),
            dict(source_cues_ms=dict(a=50, b=50), cue_lag_ms=dict(a=0, b=20)),
        ]
        result = bench.cue_summary(items)
        self.assertEqual((result["checks"], result["pairs"]), (6, 5))
        self.assertEqual(result["all_ms"], dict(median=20, p95=300, missing=1))
        self.assertEqual(result["first_ms"], dict(median=-100, p95=-100, missing=1))
        self.assertEqual(result["last_ms"], dict(median=200, p95=200, missing=1))
        self.assertEqual(result["last_minus_first_ms"], dict(median=300, p95=300, missing=1))

    def test_correct_numbers_cannot_hide_lost_technical_term(self):
        case = next(c for c in bench.CASES if c["id"] == "k6y_lR3yjg7k")
        record = dict(rows=[[0, 5, "12코어 128기가 난독화를 적용해도 15분",
                            "12 cores, 128GB and Nandoka applied, 15 minutes"]],
                      events=3, moved=0, first_ms=[200, 700], received_ms=[200, 700])
        checks = bench.score(case, record)["checks"]
        self.assertEqual(checks["obfuscation"], "missing_target")
        self.assertTrue(all(v == "same" for k, v in checks.items() if k.startswith("#")))
        record["rows"][0][-1] = "12 cores, 128GB with obfuscation, 15 minutes"
        self.assertEqual(bench.score(case, record)["checks"]["obfuscation"], "same")

    def test_public_manifest(self):
        cases = bench.CASES
        self.assertEqual(len(cases), len({c["id"] for c in cases}))
        self.assertEqual(len(cases), len({c["video"] for c in cases}))
        for lang in ("ko", "en"):
            self.assertGreaterEqual(sum(c["target"] == lang for c in cases), 10)
        for case in cases:
            self.assertRegex(case["sha256"], "^[a-f0-9]{64}$")
            self.assertGreaterEqual(len(case["checks"]), 2)
            for pair in case["checks"].values():
                self.assertEqual(len(pair), 2)
                for pattern in pair:
                    self.assertIsNone(re.search(pattern, "", re.I))

    def test_preflight_all_clips_before_any_upload(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            pcm = bytes(18 * 32000)
            cases = []
            for name in ("one", "two"):
                with wave.open(str(root / (name + ".wav")), "wb") as w:
                    w.setparams((1, 2, 16000, 0, "NONE", "NONE"))
                    w.writeframes(pcm)
                cases.append(dict(id=name, sha256=hashlib.sha256(pcm).hexdigest()))
            cases[1]["sha256"] = "a" * 64
            with patch.object(bench, "run_test") as run:
                with self.assertRaises(ValueError):
                    bench.capture(cases, root, root / "logs")
                run.assert_not_called()

    def test_missing_output_does_not_pass_or_distort_latency(self):
        case = dict(id="test", target="en", checks={
            "same": ["시작", "start"], "#time": ["3시", "3pm"],
            "repeat": ["서버", "server"], "lost": ["종료", "end"]})
        record = dict(rows=[[0, 5, "시작 3시 서버", "start server"],
                            [5, 9, "서버 종료", "3pm 왜?"]],
                      moved=0, events=7, first_ms=[250, 250], received_ms=[250, 2000])
        score = bench.score(case, record)
        self.assertEqual(score["checks"], dict(same="same", repeat="ambiguous",
                                               lost="missing_target", **{"#time": "split"}))
        self.assertTrue(score["script_review"])
        self.assertEqual(score["from_start_ms"], [None, None])
        measured = bench.score(case, dict(record, connect_ms=900))
        self.assertEqual(measured["from_start_ms"], [1150, 2900])
        mixture = bench.summarize([score, measured])
        self.assertEqual(mixture["from_start_target_ms"], dict(median=2900, p95=2900, missing=1))
        silent = bench.score(case, dict(record, rows=[[0, 5, "시작", ""]], first_ms=[10, None], received_ms=[10, None]))
        totals = bench.summarize([score, silent])
        self.assertEqual(totals["target_ms"], dict(median=2000, p95=2000, within_goal=1, missing=1))
        self.assertEqual(totals["first_caption_ms"]["median"], 250)
        self.assertEqual(totals["unpaired"], 1)
        self.assertEqual(totals["same"], 1)
        self.assertEqual(totals["number_pairs"], 1)
        self.assertEqual(totals["number_checks"], 2)

    def test_a_faster_translation_does_not_mask_an_alignment_loss(self):
        old = dict(received_ms=[50, 2500], checks={"#price": "same", "name": "split"})
        new = dict(received_ms=[50, 500], checks={"#price": "split", "name": "same"})
        self.assertEqual(bench.review_flags(old, new), ["#price/same_to_split"])
        self.assertEqual(bench.review_flags(new, new), [])
        partial = dict(old, received_ms=[50, None], unpaired=2)
        self.assertEqual(bench.review_flags(old, partial), ["missing_target", "more_unpaired_rows"])

    def test_compare_keeps_pairs_and_direction(self):
        def item(name, target, ms, status="same"):
            return dict(id=name, target=target, connect_ms=100, received_ms=[20, ms],
                        from_start_ms=[120, ms + 100 if ms is not None else None],
                        checks={"number": status})

        old = [item("a", "en", 1000), item("b", "ko", 2000),
               item("c", "en", 9000), item("d", "ko", 50)]
        new = [item("d", "ko", None), item("b", "ko", 500),
               item("a", "en", 3000, "split"), item("c", "en", 8500)]
        comparison = bench.compare(old, new)
        for sample in old + new:
            sample["target_cues_ms"] = {"number": sample["received_ms"][1]}
            sample["cue_lag_ms"] = {"number": sample["received_ms"][1]}
        timed = bench.compare(old, new)
        self.assertEqual(timed["ko"]["cue_lag"], comparison["ko"]["target"])
        self.assertEqual(timed["all"]["target_cues"], comparison["all"]["target"])
        self.assertEqual(comparison["all"]["target"], dict(
            pairs=3, excluded=1, baseline_ms=2000, candidate_ms=3000,
            median_delta_ms=-500, faster=2, slower=1, tied=0))
        self.assertEqual(comparison["ko"]["from_start_target"]["faster"], 1)
        self.assertEqual(comparison["all"]["connect"]["tied"], 4)
        self.assertEqual(comparison["en"]["changed_checks"],
                         [dict(id="a", check="number", baseline="same", candidate="split")])
        for mismatched in (new[:-1], new + [new[0]], [dict(x, target="en") for x in new]):
            with self.assertRaises(ValueError):
                bench.compare(old, mismatched)
