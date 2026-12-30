"""Check synthetic development probes against reference rows, without any real models."""

import hashlib
import json
import tempfile
import unittest
from collections import Counter
from itertools import pairwise
from pathlib import Path

from tools.model_lab import challenges, manifest, score


def reference_row(case):
    turn = case["turns"][0]
    fields = {
        "korean": case["reference"],
        "input": {"source_sha256": hashlib.sha256(turn["text"].encode()).hexdigest()},
    }
    if case["target"] == "en":
        fields = {"target": "en", "target_text": case["reference"], "source_text": turn["text"]}
    return {
        "start_ms": turn["start_ms"],
        "end_ms": turn["end_ms"],
        "error": None,
        "review": None,
        "translation_ms": 5,
        **fields,
    }


class ChallengeTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.items = list(challenges.cases())

    def test_manifest_and_independent_batches(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "new"
            challenges.export(root)
            data = manifest.load(root / "cases.json")
            self.assertTrue(data["synthetic_regression"])
            self.assertEqual(data["cases"], self.items)
            selected = manifest.cases_for(self.items, root, "development", {"mt"})
            self.assertEqual(len(selected), len(self.items))
            self.assertEqual(len({" ".join(c["turns"][0]["text"].casefold().split()) for c in selected}), len(selected))
            for direction in challenges.DIRECTIONS:
                cases = challenges.route(selected, direction)
                turns = list(score.lines(root / f"{direction}.jsonl"))
                self.assertEqual(turns, [c["turns"][0] for c in cases])
                self.assertTrue(all(b["start_ms"] - a["end_ms"] > 15_000 for a, b in pairwise(turns)))
                counts = Counter(c["condition"] for c in cases)
                if direction in ("en-en", "ko-ko"):
                    self.assertEqual(counts, {"passthrough": 8})
                else:
                    for kind in ("term", "number"):
                        signatures = {tuple(r["target"] for r in c["checks"]) for c in cases if c["condition"] == kind}
                        self.assertGreaterEqual(len(signatures), 500)
                    for kind in ("deadline", "correction", "negation", "name"):
                        self.assertEqual(counts[kind], 8)

    def test_reference_rows_and_pairing(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "result.jsonl"

            def write(rows):
                output.write_text("".join(json.dumps(row) + "\n" for row in rows))

            for direction in challenges.DIRECTIONS:
                rows = [reference_row(c) for c in challenges.route(self.items, direction)]
                write(rows)
                groups = challenges.evaluate(direction, output)["conditions"]
                self.assertEqual(sum(g["matched"] for g in groups.values()), len(rows))
            # Exact same-language preservation, including case and punctuation.
            rows = [reference_row(c) for c in challenges.route(self.items, "ko-ko")]
            rows[0]["korean"] = rows[0]["korean"].rstrip("?")
            rows[1]["review"] = "uncertain"
            write(rows)
            self.assertEqual(challenges.evaluate("ko-ko", output)["conditions"]["passthrough"]["matched"], 6)
            for invalid in (rows[:-1], rows[::-1], [dict(rows[0], input={"initial_context_turns": 1}), *rows[1:]]):
                write(invalid)
                with self.assertRaises(ValueError):
                    challenges.evaluate("ko-ko", output)

    def test_each_arm_requires_its_own_i1_pin(self):
        with tempfile.TemporaryDirectory() as tmp:
            base, new = Path(tmp) / "base", Path(tmp) / "new"
            rows = [reference_row(c) for c in challenges.route(self.items, "ko-ko")]
            base.write_text("".join(json.dumps(row) + "\n" for row in rows))
            name, other = "hy18i1q4", "hy18i1q6"
            for row in rows:
                row.update(
                    translator="hyi1", translation_sha256=manifest.RESEARCH[name]["sha256"], translation_verify_ms=7
                )
            new.write_text("".join(json.dumps(row) + "\n" for row in rows))
            for output, baseline, options in (
                (new, base, {}),
                (new, base, {"i1": other}),
                (base, new, {"baseline_i1": other}),
                (base, new, {"i1": name}),
                (new, None, {"i1": name, "baseline_i1": name}),
            ):
                with self.subTest(options=options), self.assertRaises(manifest.Invalid):
                    challenges.evaluate("ko-ko", output, baseline, **options)
            self.assertEqual(challenges.evaluate("ko-ko", new, base, i1=name)["i1"], name)
            self.assertFalse(challenges.evaluate("ko-ko", base, new, baseline_i1=name)["regressions"])
            rows[-1]["translation_sha256"] = manifest.RESEARCH[other]["sha256"]
            new.write_text("".join(json.dumps(row) + "\n" for row in rows))
            with self.assertRaises(manifest.Invalid):
                challenges.evaluate("ko-ko", new, i1=name)

    def test_comparison_flags_individual_losses_even_with_equal_totals(self):
        with tempfile.TemporaryDirectory() as tmp:
            base, new = Path(tmp) / "base", Path(tmp) / "new"
            cases = challenges.route(self.items, "ko-ko")
            rows = [dict(reference_row(c), input={"source_fingerprint": c["id"]}) for c in cases]

            def save(path, *changes):
                path.write_text("".join(json.dumps(row) + "\n" for row in [*changes, *rows[len(changes) :]]))

            save(base, dict(rows[0], review="uncertain"))
            save(new, rows[0], dict(rows[1], korean="changed"))
            report = challenges.evaluate("ko-ko", new, base)
            counts = report["conditions"]["passthrough"]
            self.assertEqual(counts["matched"], counts["baseline_matched"])
            self.assertEqual((counts["improved"], counts["lost_matches"], counts["regressed"]), (1, 1, 1))
            self.assertEqual(report["regressions"], [cases[1]["id"]])
            # Adding a review to an already wrong sentence loses no additional full match.
            save(base, dict(rows[0], korean="changed"))
            save(new, dict(rows[0], korean="changed", review="uncertain"))
            counts = challenges.evaluate("ko-ko", new, base)["conditions"]["passthrough"]
            self.assertEqual((counts["improved"], counts["lost_matches"], counts["regressed"]), (0, 0, 1))
            save(new, dict(rows[0], input={"source_fingerprint": "other"}))
            with self.assertRaisesRegex(manifest.Invalid, "fingerprints"):
                challenges.evaluate("ko-ko", new, base)
            save(base)
            self.assertFalse(challenges.evaluate("ko-ko", base, base)["regressions"])
            with self.assertRaisesRegex(manifest.Invalid, "fingerprints"):
                challenges.evaluate("ko-ko", base)
            fresh = reference_row(cases[0])
            fresh["input"]["source_fingerprint"] = rows[0]["input"]["source_fingerprint"]
            save(new, fresh)
            self.assertFalse(challenges.evaluate("ko-ko", new, base)["regressions"])
            fresh["input"]["source_sha256"] = "f" * 64
            save(new, fresh)
            with self.assertRaisesRegex(manifest.Invalid, "digest"):
                challenges.evaluate("ko-ko", new, base)

    def check_variants(self, fragment, valid, invalid):
        case = next(c for c in self.items if fragment in c["reference"])
        field = "target_text" if case["target"] == "en" else "korean"
        for expected, variants in ((True, valid), (False, invalid)):
            for text in variants:
                with self.subTest(case=case["id"], text=text):
                    row = reference_row(case)
                    row[field] = text
                    result, _ = score.mt(case, [row])
                    self.assertEqual(all(result["checks"].values()), expected)

    def test_quantity_and_unit(self):
        self.check_variants("2,500 dollars", ["$2500"], ["$2,500,000", "$2500.50", "$2500k", "₩2500"])
        self.check_variants("50 ms", ["50 milliseconds"], ["150 ms", "0.50 ms", "−50 ms", "50 MS"])
        self.check_variants("100MB", ["100 메가바이트"], ["100 MB/s", "100 Mb", "100 mb", "100 MB per second"])
        self.check_variants(
            "40MB/s",
            ["40 메가바이트/초", "초당 40메가바이트"],
            ["40메가비트/초", "40 Mb/s", "40 Mbps", "40 MB", "초당 40메가비트", "밀리초당 40메가바이트"],
        )
        self.check_variants("20 Mbps", ["20 megabits per second"], ["20 MBps", "20 MB/s"])
        self.check_variants("0.2%", ["0.2퍼센트"], ["0.2%포인트", "0.2%p"])
        self.check_variants("1 percentage points", ["1 percentage point", "one percentage point"], ["1%", "1 percent"])
        self.check_variants("2 weeks", ["Two weeks"], ["twelve weeks", "twenty-two weeks", "point two weeks"])
        self.check_variants(
            "10상자 출고",
            ["10개 상자", "10 개의 박스", "상자 10개"],
            ["10개", "10개 파일", "110개 상자", "10.5개 상자", "상자 100개"],
        )

    def test_technical_terms_require_component_and_detail(self):
        self.check_variants("로드 밸런서 오류율", ["부하분산기 에러율"], ["로드 밸런서 오류 로그"])
        self.check_variants(
            "웹 서버 점검 시간", ["웹서버의 유지보수 창"], ["웹 서버의 유지보수 비용", "웹 서버의 유지보수 창구"]
        )
        self.check_variants(
            "rollback plan for the metrics collector", ["metric collector rollback plans"], ["metric collector plans"]
        )
        self.check_variants(
            "unit tests for the database proxy", ["unit testing for database proxies"], ["database proxy testing"]
        )
        self.check_variants(
            "alert threshold for the load balancer",
            ["load balancer notification threshold", "threshold for load balancer notifications"],
            ["load balancer threshold", "load balancer notifications", "threshold for server notifications"],
        )

    def test_negation_scope(self):
        self.check_variants("Do not send", ["Don't send the draft."], ["Send the draft.", "Do not resend the draft."])
        self.check_variants(
            "Nobody joined", ["No one participated in the call."], ["No one participated in the transaction."]
        )
        self.check_variants("cannot restore", ["The file can't be restored."], ["We can restore the file."])
        self.check_variants("isn't mandatory", ["The update is optional."], ["The update is not optional."])
        self.check_variants("필수가 아닙니다", ["필수 사항이 아닙니다."], ["업데이트는 필수입니다. 아시죠?"])
        self.check_variants(
            "No payment is required",
            ["There is no need to pay.", "Payment isn't necessary.", "You don't have to pay."],
            ["Payment is required.", "No payment has been received.", "Payment was not successful."],
        )
        self.check_variants(
            "결제할 필요가",
            ["지불은 필요하지 않습니다.", "결제가 필요 없어요.", "납부할 필요는 없습니다."],
            ["결제가 필요합니다.", "지불하지 않았습니다.", "결제할 수 없습니다."],
        )

    def test_corrections_names_and_deadlines(self):
        self.check_variants("13석", ["13석, 정정합니다, 30석"], ["30석, 아니, 13석"])
        self.check_variants(
            "50 tickets",
            ["50 tickets—no, 15 tickets", "50 tickets, I mean 15 tickets"],
            [
                "50 copies—no, 15 copies",
                "50 tickets, no, 15 copies",
                "50 tickets and no more than 15 tickets",
                "50 tickets, no, 15.5 tickets",
            ],
        )
        self.check_variants("42 dollars", ["$42, no, $24"], ["$24, no, $42", "42 dollars, no, 24 euros"])
        self.check_variants("10명, 아니", ["10명, 아니, 100명"], ["10대, 아니, 100대"])
        self.check_variants("엠마 씨", ["에마가", "엠마님이"], ["에마뉴엘", "엠마리"])
        self.check_variants("Alex found", ["Alex"], ["Alexander found the missing order."])
        self.check_variants("by March 14", ["by March 14th"], ["by March 15"])
        self.check_variants("until Monday", ["Wait until Monday."], ["Wait for release by Monday."])
        self.check_variants("오후 5시까지", ["17시까지"], ["오후 5시로", "오전 5시까지", "117시까지"])
