"""Small synthetic sessions exercise screening. No test uses model weights."""

import io
import json
import tempfile
import unicodedata
import unittest
from collections import Counter
from contextlib import redirect_stderr
from copy import deepcopy
from functools import cache
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tools.model_lab import approval, manifest, report, runtime, score
from tools.model_lab.__main__ import benchmark, main

PLAN = {
    "stage": "meeting",
    "candidate": "experiment",
    "axes": ["mt"],
    "arms": [{"asr": "a", "mt": "x", "policy": "baseline"}, {"asr": "a", "mt": "y", "policy": "baseline"}],
}
DIRECTIONS = ("en-ko", "ko-en", "en-en", "ko-ko", "mixed-en", "mixed-ko")


def session(direction):
    source, target = direction.split("-")
    utterances = [
        ("en", "Send Mina 15 files", "Mina에게 파일 15개를 보내세요", "Send", "보내"),
        ("ko", "API 4를 저장하세요", "Save API 4", "저장", "Save"),
        ("mixed", "API를 deploy now", "지금 API를 배포하세요", "deploy", "배포")
        if target == "ko"
        else ("mixed", "API를 deploy now", "Deploy the API now", "를", "the API"),
    ]
    turns, checks, rows = [], [], []
    for language, text, translation, source_word, target_word in utterances:
        if source != "mixed" and source != language:
            continue
        i = len(turns)
        times = {"start_ms": 1000 * i, "end_ms": 1000 * i + 900}
        turns.append(dict(times, language=language, text=text))
        if language == "mixed":
            turns[-1]["expected"] = "translate"
        if language != target:
            checks.append({"kind": "term", "source": source_word, "target": target_word, "turn": i})
        rows.append(
            dict(times, status="final", source_text=text, target_text=text if language == target else translation)
        )
    case = {
        "id": direction,
        "group": "private-group",
        "source": source,
        "target": target,
        "recognition": "auto",
        "condition": "quiet",
        "turns": turns,
        "checks": checks,
        "split": "holdout",
    }
    return case, rows


def trial(case, rows, first_target=1000):
    samples_per_clip = case.get("samples", 16000 * 1800)
    counts = Counter(
        audio_samples=samples_per_clip,
        asr_decode_us=1000,
        verified_replays=1,
        backlog_trials=int(samples_per_clip >= 9600000),
        evaluator_windows_x86_64=1,
    )
    late_start = samples_per_clip / 16 - 300000
    if counts["backlog_trials"] and rows and rows[0]["start_ms"] < 300000 and rows[-1]["start_ms"] >= late_start:
        counts["timed_endpoint_trials"] = 1
    samples = {key: [first_target if key == "first_target" else 500] * len(rows) for key in report.TIMINGS}
    return score.result(case, "meeting", rows, counts, samples)


@cache
def recordings(direction):
    primary = direction in report.TRANSLATIONS
    clips = []
    for group in range(3 if primary else 1):
        case, rows = session(direction)
        case.update(group=f"private-{direction}-{group}", samples=16000 * (1800 if primary else 5))
        if primary:
            case["turns"], case["checks"], rows = [], [], []
            source, target = ("Send", "보내") if direction == "en-ko" else ("저장", "Save")
            for index in range(100):
                text = source + str(group * 100 + index)
                times = {"start_ms": index * 18000, "end_ms": index * 18000 + 1000}
                case["turns"].append(dict(times, text=text, language=case["source"], critical=group == 0))
                case["checks"].append({"kind": "term", "turn": index, "source": source, "target": target})
                rows.append(dict(times, source_text=text, target_text=target, status="final"))
        clips.append((case, rows, trial(case, rows)))
    return clips


def card(direction):
    clips = recordings(direction)
    cases = [case for case, _, _ in clips]
    pairs = [[observed, observed] for _, _, observed in clips for _ in range(4)]
    result = report.compare(PLAN, cases, pairs)
    result["paired"]["matching_source_pairs"] = len(pairs)
    result["sustained_recordings"] = sum(
        report.sustained_pair(case, [observed, observed]) for case, _, observed in clips
    )
    n = result["distinct_references"]
    result["direction_review"] = {
        "reviewed": n,
        "critical": sum(t.get("critical", False) for case in cases for t in case["turns"]),
        "comparisons": n,
        "wins": 0,
        "losses": 0,
        "ties": n,
        "new_critical_errors": 0,
    }
    return result


class LanguageEvidence(unittest.TestCase):
    def test_runaway_repetition_blocks_only_completed_model_outputs_even_when_terms_match(self):
        case, rows = session("en-ko")
        loop = dict(rows[0])
        loop["source_text"] += ". " + "Thank you. " * 73 + "Thank."
        loop["target_text"] += ". " + "감사합니다. " * 56
        for stage in ("asr", "mt", "meeting"):
            expected = {"source_repetition_rows", "target_repetition_rows"}
            if stage != "meeting":
                expected.remove("target_repetition_rows" if stage == "asr" else "source_repetition_rows")
            clean = score.result(case, stage, rows, Counter(), {})
            observed = score.result(case, stage, [loop], Counter(), {})
            self.assertTrue(all(observed["checks"].values()))
            comparison = report.compare(dict(PLAN, stage=stage), [case], [[clean, observed]])
            issues = report.blockers(comparison)
            self.assertNotIn("repetition_unmeasured", issues)
            self.assertEqual({k for k in issues if k.endswith("_repetition_rows")}, expected)
            self.assertNotIn("Thank", json.dumps(comparison))
            self.assertNotIn("감사", json.dumps(comparison, ensure_ascii=False))

        benign = "Thank you, thank you. " + "64 GiB, 3.5 kg, 2만원. " * 20
        case, rows = session("en-en")
        copy = dict(rows[0], source_text=benign, target_text=benign)
        measured = trial(case, [copy, dict(loop, status="pending")])
        self.assertEqual(measured["counts"]["exact_passthrough"], 1)
        self.assertEqual(measured["counts"]["source_repetition_rows"], 0)
        self.assertEqual(measured["counts"]["target_repetition_rows"], 0)
        repeated = trial(case, [dict(loop, target_text=loop["source_text"])])
        self.assertEqual(repeated["counts"]["source_repetition_rows"], 1)
        self.assertEqual(repeated["counts"]["target_repetition_rows"], 0)

    def test_equivalent_group_spellings_share_one_recording_and_split(self):
        name = "회의 녹음"
        variant = unicodedata.normalize("NFD", name)
        self.assertEqual(manifest.group_split(name), manifest.group_split(variant))
        first, _ = session("en-ko")
        first["group"] = name
        second = dict(first, id="other", group=variant, turns=[dict(first["turns"][0], text="Send more")])
        cases = manifest.cases_for([first, second], Path(), "holdout", {"mt"})
        self.assertEqual({c["group"] for c in cases}, {name})
        with self.assertRaisesRegex(manifest.Invalid, "crosses split"):
            manifest.cases_for([first, dict(second, split="development")], Path(), "holdout", {"mt"})
        # This spelling formerly defaulted to holdout. Require an explicit
        # assignment instead of silently including it in development.
        del second["split"]
        with self.assertRaisesRegex(manifest.Invalid, "original split"):
            manifest.cases_for([second], Path(), "development", {"mt"})

    def test_padding_cannot_turn_one_recording_into_distinct_sources(self):
        case = session("en-ko")[0]
        for group in (" group", "group ", "group\n", "\u2003group", ""):
            with self.subTest(group=group), self.assertRaisesRegex(manifest.Invalid, "recording group"):
                manifest.cases_for([dict(case, group=group)], Path(), "holdout", {"mt"})

    def test_legacy_source_and_mixed_labels(self):
        case, _ = session("mixed-ko")
        case.pop("source")
        case.pop("recognition")
        (prepared,) = manifest.cases_for([case], Path(), "holdout", {"mt"})
        self.assertEqual((prepared["source"], prepared["recognition"]), ("mixed", "auto"))
        for i, field, value in (
            (0, "language", "invalid"),
            (1, "language", None),
            (2, "expected", None),
            (0, "expected", "passthrough"),
            (1, "expected", "translate"),
        ):
            broken = deepcopy(case)
            if value is None:
                broken["turns"][i].pop(field)
            else:
                broken["turns"][i][field] = value
            with self.subTest(field=field, i=i), self.assertRaises(manifest.Invalid):
                manifest.cases_for([broken], Path(), "holdout", {"mt"})
        case["turns"] = [case["turns"][0]]
        case["turns"][0].pop("language")
        case["checks"] = []
        (legacy,) = manifest.cases_for([case], Path(), "holdout", {"mt"})
        self.assertEqual((legacy["source"], legacy["recognition"]), ("en", "en"))
        with self.assertRaisesRegex(manifest.Invalid, "turn language"):
            manifest.cases_for([dict(case, source="mixed")], Path(), "holdout", {"mt"})

    def test_same_pcm_can_change_target_only_with_matching_input(self):
        cases = [dict(session(d)[0], pcm_sha256="0" * 64, audio="private.wav") for d in ("mixed-en", "mixed-ko")]
        self.assertEqual(len(manifest.cases_for(cases, Path(), "holdout", {"mt"})), 2)
        changed = deepcopy(cases[0]["turns"])
        changed[0]["text"] = "Other"
        for mutation in ({"split": "development"}, {"target": "en"}, {"group": "other"}, {"turns": changed}):
            with self.subTest(mutation=mutation), self.assertRaisesRegex(manifest.Invalid, "PCM"):
                manifest.cases_for([cases[0], dict(cases[1], **mutation)], Path(), "holdout", {"mt"})

    def test_mixed_targets_score_both_turn_languages_and_code_switch(self):
        for direction in report.MIXED:
            case, rows = session(direction)
            measured = trial(case, rows)
            counts = measured["counts"]
            self.assertEqual(counts["verified_target_rows"], 2)
            self.assertEqual(counts["exact_passthrough"], 1)
            self.assertTrue(all(measured["checks"].values()))
            for unit in ("wer", "cer", "code_switch_cer"):
                self.assertGreater(counts[unit + "_units"], 0)
                self.assertEqual(counts[unit + "_edits"], 0)
            self.assertNotIn("Mina", json.dumps(measured))
            case["turns"][2]["expected"] = "passthrough"
            rows[2]["target_text"] = rows[2]["source_text"]
            counts = trial(case, rows)["counts"]
            self.assertEqual((counts["exact_passthrough"], counts["verified_target_rows"]), (2, 1))

    def test_copying_only_one_language_does_not_verify_a_mixed_turn(self):
        for direction, partial in (("mixed-ko", "배포하세요"), ("mixed-en", "deploy now")):
            case, rows = session(direction)
            case["turns"][2]["expected"] = "passthrough"
            rows[2]["source_text"] = rows[2]["target_text"] = partial
            counts = trial(case, rows)["counts"]
            self.assertEqual(counts["exact_passthrough"], 2)
            self.assertEqual(counts["unassessed_target_rows"], 1)
            other = "API" if direction == "mixed-ko" else "배포"
            rows.append(dict(rows[2], source_text=other, target_text=other))
            self.assertFalse(trial(case, rows)["counts"].get("unassessed_target_rows"))

    def test_wrong_or_unassessed_target_and_exact_passthrough(self):
        case, rows = session("mixed-ko")
        changed = deepcopy(rows)
        changed[1]["target_text"] = "Save API 4"
        changed[0]["target_text"] = changed[0]["source_text"]
        output = trial(case, changed)
        self.assertEqual(output["counts"]["target_check_failures"], 1)
        self.assertEqual(output["counts"]["exact_passthrough"], 0)
        comparison = report.compare(PLAN, [case], [[trial(case, rows), output]])
        self.assertTrue({"target_check_failures", "changed_passthrough"} <= set(report.blockers(comparison)))
        case["checks"] = [{"kind": "term", "source": x, "target": x, "turn": 0} for x in ("Mina", "15")]
        counts = trial(case, rows)["counts"]
        self.assertEqual(counts["unassessed_target_rows"], 2)
        self.assertNotIn("target_check_failures", counts)

    def test_target_already_in_recognized_source_cannot_verify_or_fail_a_translation(self):
        case, rows = session("en-ko")
        baseline = trial(case, rows)
        rows[0]["source_text"] += " 보내"
        observed = trial(case, rows)
        self.assertTrue(observed["checks"]["term/aligned/0"])
        self.assertEqual(observed["counts"]["unassessed_target_rows"], 1)
        self.assertNotIn("target_check_failures", observed["counts"])
        self.assertIn("unassessed_target_rows", report.blockers(report.compare(PLAN, [case], [[baseline, observed]])))

        case["checks"].append({"kind": "term", "source": "files", "target": "파일", "turn": 0})
        self.assertEqual(trial(case, rows)["counts"]["verified_target_rows"], 1)
        rows[0]["target_text"] = "보내"
        self.assertEqual(trial(case, rows)["counts"]["target_check_failures"], 1)

    def test_incomplete_source_is_observed_but_never_delivered(self):
        case, rows = session("en-ko")
        for status in ("uncertain", "pending", "untranslated", "final"):
            with self.subTest(status=status):
                held = dict(rows[0], status=status, end_ms=400)
                if status == "final":
                    held["target_text"] = ""
                final = dict(rows[0], start_ms=400)
                measured = trial(case, [held, dict(final, source_text="files")])
                self.assertEqual(measured["counts"]["term_source_incomplete"], 1)
                self.assertFalse(measured["checks"]["term/source_text/0"])
                self.assertFalse(measured["checks"]["term/aligned/0"])
                counts = trial(case, [held, final])["counts"]
                self.assertEqual(counts["term_final_aligned"], 1)
                self.assertNotIn("term_source_incomplete", counts)

    def test_source_on_another_turn_does_not_rescue_a_missing_term(self):
        case, rows = session("mixed-ko")
        rows[0]["source_text"] = "Mina 15 files"
        rows[1]["source_text"] += " Send"
        case["checks"].append({"kind": "term", "source": "Send", "target": "보내"})
        measured = trial(case, rows)
        self.assertFalse(measured["checks"]["term/source_text/0"])
        self.assertTrue(measured["checks"]["term/source_text/2"])
        self.assertEqual(measured["counts"]["term_source_missing"], 1)
        self.assertEqual(measured["counts"]["term_final_aligned"], 1)

    def test_another_verified_term_cannot_hide_a_missing_source_in_both_arms(self):
        case, rows = session("en-ko")
        case["checks"].append({"kind": "term", "source": "files", "target": "파일", "turn": 0})
        rows[0]["source_text"] = "Send Mina 15"
        measured = trial(case, rows)
        self.assertEqual(measured["counts"]["verified_target_rows"], 1)
        comparison = report.compare(PLAN, [case], [[measured, measured]])
        self.assertEqual(comparison["paired"]["check_losses"], 0)
        self.assertIn("term_source_missing", report.blockers(comparison))
        self.assertIn("invalid_baseline", report.blockers(comparison))

    def test_missing_merged_or_unattached_rows_cannot_certify_a_turn(self):
        case, rows = session("mixed-ko")
        merged = dict(rows[0], end_ms=rows[1]["end_ms"])
        outside = dict(rows[0], start_ms=3000, end_ms=4000)
        for sequence, failure, missing in (
            (rows[:1] + rows[2:], "missing_reference_turns", 1),
            ([merged, rows[2]], "ambiguous_caption_rows", 2),
            ([*rows, outside], "unmatched_caption_rows", 0),
        ):
            candidate = trial(case, sequence)
            self.assertEqual(candidate["counts"]["missing_reference_turns"], missing)
            self.assertIn(failure, report.blockers(report.compare(PLAN, [case], [[trial(case, rows), candidate]])))

    def test_source_and_target_hits_on_different_rows_are_insufficient(self):
        case, rows = session("mixed-ko")
        split = [
            dict(rows[0], source_text="Send", target_text="파일", end_ms=400),
            dict(rows[0], source_text="15 files", target_text="보내기", start_ms=400),
        ]
        measured = trial(case, split + rows[1:])
        self.assertFalse(measured["checks"]["term/aligned/0"])
        self.assertEqual(measured["counts"]["term_final_unaligned"], 1)
        self.assertEqual(measured["counts"]["term_final_aligned"], 1)
        self.assertEqual(measured["counts"]["target_check_failures"], 1)
        self.assertEqual(measured["counts"]["unassessed_target_rows"], 1)

    def test_exact_copy_of_a_wrong_language_asr_result_is_unassessed(self):
        case, rows = session("ko-ko")
        rows[0].update(source_text="API 4", target_text="API 4")
        measured = trial(case, rows)
        self.assertEqual(measured["counts"]["exact_passthrough"], 1)
        self.assertEqual(measured["counts"]["unassessed_target_rows"], 1)

    def test_blind_tasks_record_actual_direction_and_do_not_share_fixed_reviews(self):
        case, rows = session("mixed-en")
        blind = {}
        report.add_blind(blind, case, PLAN, [rows, rows])
        tasks = [task for task, key in blind.values()]
        self.assertEqual([t["direction"] for t in tasks], ["en-en", "ko-en", "mixed-en"])
        self.assertEqual([t["expected"] for t in tasks], ["passthrough", "translate", "translate"])
        self.assertNotEqual(report.task_digest(tasks[0]), report.task_digest(dict(tasks[0], expected="translate")))
        report.add_blind(blind, dict(case, recognition="en"), PLAN, [rows, rows])
        self.assertEqual(len(blind), 6)
        self.assertEqual({k["recognition"] for _, k in blind.values()}, {"auto", "en"})


class ExperimentReadiness(unittest.TestCase):
    def setUp(self):
        self.cards = [card(d) for d in DIRECTIONS]
        self.data = {
            "schema": 2,
            "split": "holdout",
            "input_tracks": 1,
            "scorecards": self.cards,
            "system": "test",
            "architecture": "mock",
            "cycles": 2,
            "promotion": "manual_only",
            "limits": report.LIMITS,
            "assignment_sha256": "a" * 64,
        }

    def result(self):
        report.screen(self.data)
        return self.data["experiment_readiness"]["experiment"]

    def test_older_scores_without_repetition_counts_are_unmeasured(self):
        for side in ("baseline", "candidate"):
            counts = self.cards[0][side]["counts"]
            for key in ("source_repetition_rows", "target_repetition_rows"):
                self.assertEqual(counts.pop(key), 0)
                self.assertIn("repetition_unmeasured", self.result()["blockers"])
                self.assertNotIn(key, counts)
                counts[key] = 0
        self.assertTrue(self.result()["ready_for_manual_review"])

    def test_complete_automatic_holdout_is_only_ready_for_manual_review(self):
        self.assertTrue(self.result()["ready_for_manual_review"])
        self.assertEqual(self.cards[2]["eligibility"]["blockers"], ["passthrough_only"])
        with tempfile.TemporaryDirectory() as tmp:
            report.write(Path(tmp), self.data)
            self.assertEqual(manifest.load(Path(tmp) / "report.json")["promotion"], "manual_only")
            text = (Path(tmp) / "report.md").read_text()
            self.assertIn("Experiment readiness", text)
            self.assertNotIn("Mina", text)
        self.data["split"] = "validation"
        self.assertIn("not_holdout", self.result()["blockers"])

    def test_single_direction_can_pass_card_but_never_experiment(self):
        self.cards[1:] = []
        result = self.result()
        self.assertTrue(self.cards[0]["eligibility"]["ready_for_manual_review"])
        self.assertFalse(result["ready_for_manual_review"])
        self.assertEqual(set(result["blockers"]), {"missing_" + d for d in DIRECTIONS[1:]})

    def test_mt_only_holdout_needs_all_source_pairs_even_with_equal_error_rates(self):
        paired = self.cards[0]["paired"]
        paired["matching_source_pairs"] -= 1
        self.assertIn("unpaired_mt_sources", self.result()["blockers"])
        self.assertFalse(self.cards[0]["eligibility"]["ready_for_manual_review"])
        del paired["matching_source_pairs"]
        self.assertIn("unpaired_mt_sources", self.result()["blockers"])
        # A recognizer comparison is expected to change the source text.
        data = self.whisper_evidence("wmediumq5")
        report.screen(data)
        self.assertTrue(data["experiment_readiness"]["experiment"]["ready_for_manual_review"])

    def whisper_evidence(self, name, system="Windows", architecture="AMD64"):
        def installed(model, role):
            return {
                "role": role,
                "sha256": sorted(f["sha256"] for f in manifest.CATALOG[model]["files"]),
                "translator": "hy" if role == "mt" else None,
            }

        data = deepcopy(self.data)
        if system in ("Windows", "Linux"):
            data["scorecards"].append(dict(deepcopy(data["scorecards"][0]), recognition="en"))
        target = {"Windows": "windows", "Linux": "linux", "Darwin": "macos"}[system]
        evaluator = "evaluator_" + manifest.EVALUATORS[target].replace("-", "_")
        for item in data["scorecards"]:
            item["axes"] = ["asr"]
            item["baseline"]["profile"] = {"asr": "wsmall", "mt": "hy18q4", "policy": "baseline"}
            item["candidate"]["profile"] = {"asr": name, "mt": "hy18q4", "policy": "baseline"}
            for side in ("baseline", "candidate"):
                counts = item[side]["counts"]
                counts[evaluator] = counts.pop("evaluator_windows_x86_64")
        ext = {"Windows": "dll", "Linux": "so", "Darwin": "dylib"}[system]
        files = {
            "executable": "a" * 64,
            ("resources/llama-server.exe" if system == "Windows" else "resources/llama-server"): "1" * 64,
            f"resources/runtime/ct_whisper.{ext}": "2" * 64,
        }
        data.update(
            order="ABBA",
            limits=report.LIMITS,
            system=system,
            architecture=architecture,
            binary_sha256=files["executable"],
            runtime_files=files,
            runtime_sha256=runtime.fingerprint(files),
            manifest_sha256="b" * 64,
            models={
                "wsmall": installed("wsmall", "asr"),
                "hy18q4": installed("hy18q4", "mt"),
                name: {"role": "asr", "sha256": [manifest.RESEARCH[name]["sha256"]]},
            },
        )
        return data

    def test_paired_holdout_audio_keeps_annotations_and_one_replay_per_mode(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        audio = root / "meeting.pcm"
        audio.write_bytes(bytes(32000))
        auto = dict(session("en-ko")[0], pcm_sha256=manifest.digest(audio), audio=audio.name)
        fixed = dict(auto, id="fixed", recognition="en")
        control = dict(auto, id="control", target="en", checks=[])

        def prepare(*cases):
            return manifest.cases_for(cases, root, "holdout", {"meeting"})

        for cases in ((auto, fixed, control), (control, fixed, auto)):
            self.assertEqual(len(prepare(*cases)), 3)
        for change in (
            {"recognition": "auto", "audio": "renamed.pcm"},
            {"recognition": "ko"},
            {"group": "other"},
            {"condition": "noise"},
            {"checks": []},
            {"turns": [dict(auto["turns"][0], critical=True)]},
            {"split": "development"},
        ):
            with self.subTest(change=change), self.assertRaisesRegex(manifest.Invalid, "PCM"):
                prepare(auto, dict(fixed, **change))
        for duplicate in (auto, fixed, control, dict(control, recognition="en")):
            with self.subTest(duplicate=duplicate), self.assertRaisesRegex(manifest.Invalid, "PCM"):
                prepare(auto, fixed, control, dict(duplicate, id="copy"))
        for split in ("development", "validation"):
            with self.subTest(split=split), self.assertRaisesRegex(manifest.Invalid, "PCM"):
                manifest.cases_for([dict(c, split=split) for c in (auto, fixed)], root, split, {"meeting"})

    def test_portable_approval_requires_both_modes_on_the_compiled_target(self):
        for system, arch, target in (
            ("Windows", "AMD64", "windows-x86_64"),
            ("Windows", "x86_64", "windows-x86_64"),
            ("Linux", "x86_64", "linux-x86_64"),
        ):
            data = self.whisper_evidence("wmediumq5", system, arch)
            with self.subTest(system=system, arch=arch):
                self.assertEqual(approval.entry(data, "experiment", "1" * 64)["platform"], target)
                result = data["experiment_readiness"]["experiment"]
                self.assertEqual(result["conditions"]["fixed_en-ko"], ["quiet"])
                for index, missing in ((0, "missing_en-ko"), (1, "missing_ko-en"), (-1, "fixed_en_missing_en-ko")):
                    incomplete = deepcopy(data)
                    del incomplete["scorecards"][index]
                    with self.assertRaises(manifest.Invalid):
                        approval.entry(incomplete, "experiment", "1" * 64)
                    blockers = incomplete["experiment_readiness"]["experiment"]["blockers"]
                    self.assertIn(missing, blockers)
                data["scorecards"][-1]["candidate"]["counts"]["evaluator_macos_aarch64"] = 1
                with self.assertRaisesRegex(manifest.Invalid, "build target"):
                    approval.entry(data, "experiment", "1" * 64)
        mac = self.whisper_evidence("wmediumq5", "Darwin", "arm64")
        self.assertEqual(approval.entry(mac, "experiment", "1" * 64)["platform"], "macos-aarch64")
        self.assertEqual(mac["experiment_readiness"]["experiment"]["recognition"], "auto")

    def test_fixed_english_checks_the_profile_conditions_and_independent_coverage(self):
        for blocker, change in (
            ("inconsistent_profiles", lambda c: c["candidate"]["profile"].update(asr="turbo")),
            ("fixed_en_condition_mismatch", lambda c: c.update(condition="noise")),
            ("fixed_en_missing_en-ko", lambda c: c.update(recognition="ko")),
            ("fixed_en_missing_en-ko", lambda c: c.update(experiment="other")),
            ("fixed_en_missing_en-ko", lambda c: c.update(stage="asr")),
            ("fixed_en_inconsistent_coverage", lambda c: c.update(recording_groups=2)),
            ("fixed_en_insufficient_sustained_recordings", lambda c: c.update(sustained_recordings=2)),
            ("fixed_en_insufficient_reviews", lambda c: c["direction_review"].update(reviewed=299)),
            ("fixed_en_insufficient_critical_reviews", lambda c: c["direction_review"].update(critical=99)),
            ("fixed_en_new_critical_errors", lambda c: c["direction_review"].update(new_critical_errors=1)),
            ("fixed_en_missing_turn_languages", lambda c: c["baseline"]["counts"].pop("language_labeled_turns")),
            ("fixed_en_dropped", lambda c: c["candidate"]["counts"].update(dropped=1)),
            ("fixed_en_term_source_missing", lambda c: c["candidate"]["counts"].update(term_source_missing=1)),
            ("fixed_en_invalid_baseline", lambda c: c["baseline"]["counts"].update(term_source_incomplete=1)),
            (
                "fixed_en_first_target_regression",
                lambda c: c["candidate"]["latency_ms"]["first_target"].update(p95_ms=1200),
            ),
        ):
            with self.subTest(blocker=blocker):
                data = self.whisper_evidence("wmediumq5")
                change(data["scorecards"][-1])
                with self.assertRaises(manifest.Invalid):
                    approval.entry(data, "experiment", "1" * 64)
                self.assertIn(blocker, data["experiment_readiness"]["experiment"]["blockers"])

    def test_failed_fixed_card_is_visible_only_in_the_portable_holdout_gate(self):
        data = self.whisper_evidence("wmediumq5")
        data["scorecards"][-1]["candidate"]["counts"]["dropped"] = 1
        with tempfile.TemporaryDirectory() as tmp:
            report.write(Path(tmp), data)
            summary = (Path(tmp) / "report.md").read_text(encoding="utf-8").split("## meeting")[0]
            self.assertIn("fixed_en_dropped", summary)
            self.assertIn("fixed-English", summary)
        data["split"] = "development"
        report.screen(data)
        self.assertEqual(data["experiment_readiness"]["experiment"]["blockers"], ["not_holdout"])

    def test_approval_requires_engines_for_the_reviewed_models_only(self):
        data = self.whisper_evidence("wmediumq5")
        expected = approval.entry(data, "experiment", "1" * 64)
        files = data["runtime_files"]
        for name in ("resources/llama-server.exe", "resources/runtime/ct_whisper.dll"):
            partial = files.copy()
            del partial[name]
            changed = dict(data, runtime_files=partial, runtime_sha256=runtime.fingerprint(partial))
            with self.subTest(name=name), self.assertRaisesRegex(manifest.Invalid, "Missing bundled"):
                approval.entry(changed, "experiment", "1" * 64)
        pin = manifest.CATALOG["speaker"]["files"][0]["sha256"]
        data["models"]["speaker"] = {"role": "speaker", "sha256": [pin]}
        with self.assertRaisesRegex(manifest.Invalid, "Missing bundled"):
            approval.entry(data, "experiment", "1" * 64)
        for name in ("sherpa-onnx-c-api.dll", "onnxruntime.dll", "onnxruntime_providers_shared.dll"):
            files["resources/runtime/" + name] = "f" * 64
        data["runtime_sha256"] = runtime.fingerprint(files)
        self.assertEqual(approval.entry(data, "experiment", "1" * 64), expected)
        data["models"]["speaker"]["role"] = "asr"
        with self.assertRaisesRegex(manifest.Invalid, "speaker"):
            approval.entry(data, "experiment", "1" * 64)

    def test_unsigned_entry_uses_checked_in_pins_and_the_actual_review(self):
        with tempfile.TemporaryDirectory() as tmp:
            for model in approval.WHISPER_VARIANTS:
                data = self.whisper_evidence(model)
                data.pop("assignment_sha256")
                blind = {}
                for item in data["scorecards"]:
                    item.pop("direction_review")
                    for case, rows, _ in recordings(item["direction"]):
                        report.add_blind(blind, dict(case, recognition=item["recognition"]), PLAN, [rows, rows])
                path = Path(tmp) / model
                path.mkdir()
                report.write(path, data, blind)
                self.assertFalse(data["experiment_readiness"]["experiment"]["ready_for_manual_review"])
                tasks = manifest.load(path / "blind.json")
                for task in tasks:
                    task.update(winner="tie", left_critical=False, right_critical=False)
                ratings = path / "ratings.json"
                ratings.write_text(json.dumps(tasks))
                out = path / "reviewed"
                self.assertEqual(main(["review", str(path), "--ratings", str(ratings), "--out", str(out)]), 0)
                reviewed = out / "report.json"
                row = approval.draft(path, ratings, reviewed, "experiment")
                self.assertEqual(row["platform"], "windows-x86_64")
                self.assertEqual(row["model"], model)
                file = manifest.CATALOG[model]["files"][0]
                self.assertEqual(row["sha256"], file["sha256"])
                self.assertEqual(row["size"], file["size"])
                self.assertEqual(row["revision"], file["url"].split("/resolve/")[1].split("/")[0])
                self.assertEqual(row["evidence_sha256"], manifest.digest(reviewed))
                with self.assertRaises(manifest.Invalid):
                    approval.draft(path, ratings, path / "report.json", "experiment")
                reviewed.write_text("{}")
                with self.assertRaises(manifest.Invalid):
                    approval.draft(path, ratings, reviewed, "experiment")

                # Even identical transcripts receive independent human marks.
                keys = manifest.load(path / "private-key.json")["items"]
                fixed = next(task for task in tasks if keys[task["id"]]["recognition"] == "en")
                fixed[keys[fixed["id"]]["candidate"] + "_critical"] = True
                ratings.write_text(json.dumps(tasks))
                altered = report.review(path, ratings)
                report.screen(altered)
                self.assertEqual(altered["scorecards"][0]["direction_review"]["new_critical_errors"], 0)
                self.assertEqual(
                    altered["experiment_readiness"]["experiment"]["blockers"], ["fixed_en_new_critical_errors"]
                )

    def test_approval_rejects_inconsistent_coverage(self):
        for field in (
            "cycles",
            "pairs",
            "trials",
            "recording_groups",
            "distinct_references",
            "timed_endpoint_trials",
            "backlog_trials",
            "audio_samples",
            "reference_turns",
            "en_reference_turns",
        ):
            data = self.whisper_evidence("wmediumq5")
            card = data["scorecards"][0]
            if field == "cycles":
                data[field] = 0
            elif field == "pairs":
                card["paired"][field] -= 1
            elif field == "trials":
                card["candidate"][field] -= 1
            elif field in ("recording_groups", "distinct_references"):
                card[field] = 1
            else:
                card["baseline"]["counts"][field] = 1
            with self.subTest(field=field), self.assertRaises(manifest.Invalid):
                approval.entry(data, "experiment", "1" * 64)
            self.assertIn("inconsistent_coverage", data["experiment_readiness"]["experiment"]["blockers"])

    def test_old_term_scoring_remains_readable_but_cannot_qualify(self):
        data = self.whisper_evidence("wmediumq5")
        data["limits"] = dict(report.LIMITS)
        del data["limits"]["term_attribution_version"]
        with tempfile.TemporaryDirectory() as tmp:
            report.write(Path(tmp), data)
            self.assertIn("outdated_limits", (Path(tmp) / "report.md").read_text(encoding="utf-8"))
        with self.assertRaises(manifest.Invalid):
            approval.entry(data, "experiment", "1" * 64)

    def test_term_outcomes_must_cover_all_turn_bound_checks_in_both_modes(self):
        for index, prefix in ((0, ""), (-1, "fixed_en_")):
            for field in ("turn_bound_terms", "baseline", "candidate", "both"):
                data = self.whisper_evidence("wmediumq5")
                item = data["scorecards"][index]
                if field == "turn_bound_terms":
                    del item[field]
                elif field == "both":
                    # Equal source misses in both arms do not show up as a paired regression.
                    for side in ("baseline", "candidate"):
                        item[side]["checks"]["term/source_text"]["hits"] -= 4
                        item[side]["checks"]["term/aligned"]["hits"] -= 4
                else:
                    del item[field]["counts"]["term_final_aligned"]
                with self.subTest(index=index, field=field), self.assertRaises(manifest.Invalid):
                    approval.entry(data, "experiment", "1" * 64)
                self.assertIn(prefix + "inconsistent_coverage", data["experiment_readiness"]["experiment"]["blockers"])

    def test_unbound_term_checks_do_not_require_turn_attribution(self):
        case, rows = session("en-ko")
        case["checks"].append({"kind": "term", "source": "missing", "target": "없음"})
        observed = trial(case, rows)
        item = report.compare(PLAN, [case], [[observed, observed]] * 4)
        self.assertEqual(item["turn_bound_terms"], 1)
        self.assertTrue(report.consistent_coverage([item], 2))

    def test_recording_and_reference_limits_span_conditions_in_one_direction(self):
        original = self.cards.pop(0)
        for case, _, observed in recordings("en-ko"):
            item = report.compare(PLAN, [case], [[observed, observed]] * 4)
            item["paired"]["matching_source_pairs"] = 4
            item["condition"] = f"condition-{len(self.cards)}"
            item["sustained_recordings"] = original["sustained_recordings"]
            item["direction_review"] = original["direction_review"]
            self.cards.append(item)
        self.assertTrue(self.result()["ready_for_manual_review"])
        self.cards[-1]["sustained_recordings"] += 1
        self.assertIn("inconsistent_coverage", self.result()["blockers"])

    def test_each_sustained_recording_must_cover_all_repeats(self):
        for field in ("backlog_trials", "timed_endpoint_trials"):
            data = self.whisper_evidence("wmediumq5")
            for side in ("baseline", "candidate"):
                data["scorecards"][0][side]["counts"][field] = 4
            with self.subTest(field=field), self.assertRaises(manifest.Invalid):
                approval.entry(data, "experiment", "1" * 64)
            self.assertIn("inconsistent_coverage", data["experiment_readiness"]["experiment"]["blockers"])

    def test_paired_latency_must_be_complete_finite_and_ordered(self):
        for key in ("median_deltas_ms", "p95_deltas_ms"):
            for field, value in (("missing", 1), ("count", 11), ("p50_ms", 650), ("p95_ms", float("inf"))):
                data = self.whisper_evidence("wmediumq5")
                item = data["scorecards"][0]
                item["paired"][key]["first_target"][field] = value
                with self.subTest(key=key, field=field), self.assertRaises(manifest.Invalid):
                    approval.entry(data, "experiment", "1" * 64)
                item["paired"][key]["first_target"] = {"count": 12, "missing": 0, "p50_ms": -30, "p95_ms": -15}
                self.assertTrue(report.consistent_replay(item, 2))

    def test_approval_recomputes_rates_and_requires_all_comparable_replays(self):
        for side in ("baseline", "candidate"):
            for field, value in (
                ("verified_replays", 0),
                ("wer_edits", 1000000),
                ("wer_units", 0),
                ("asr_decode_us", 0),
                ("audio_samples", 16000 * 1800 * 12 + 1),
                ("final", 0),
                ("comparisons", 1),
                ("p95_ms", -1),
                ("uncontrolled_experiments", 1),
            ):
                data = self.whisper_evidence("wmediumq5")
                item = data["scorecards"][0]
                if field == "comparisons":
                    item["paired"]["quality"]["wer"][field] = value
                elif field == "p95_ms":
                    item[side]["latency_ms"]["first_source"][field] = value
                else:
                    item[side]["counts"][field] = value
                with self.subTest(side=side, field=field), self.assertRaises(manifest.Invalid):
                    approval.entry(data, "experiment", "a" * 64)

    def test_mixed_evidence_cannot_omit_an_annotated_language(self):
        for metric in ("wer", "cer", "code_switch_cer"):
            item = card("mixed-ko")
            for side in ("baseline", "candidate"):
                arm = item[side]
                for key in ("_units", "_edits", "_trials"):
                    del arm["counts"][metric + key]
                arm["rates"] = report.pooled_rates(Counter(arm["counts"]))
            del item["paired"]["quality"][metric]
            self.assertFalse(report.consistent_replay(item, 2))

    def test_pooled_checks_must_agree_with_paired_counts(self):
        item = card("en-ko")
        self.assertTrue(report.consistent_replay(item, 2))
        for mutation in ("total", "hits", "check_gains", "check_comparisons", "wer_edits"):
            changed = deepcopy(item)
            arm = changed["candidate"]
            if mutation in ("total", "hits"):
                next(iter(arm["checks"].values()))[mutation] -= 1
            elif mutation == "wer_edits":
                arm["counts"]["wer_edits"] += 1
                arm["rates"] = report.pooled_rates(Counter(arm["counts"]))
            else:
                changed["paired"][mutation] += 1
            with self.subTest(mutation=mutation):
                self.assertFalse(report.consistent_replay(changed, 2))

    def test_review_assignments_and_sampling_are_bound_to_report(self):
        case, rows = session("en-ko")
        blind = {}
        report.add_blind(blind, case, PLAN, [rows, rows])
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            report.write(root, self.data, blind)
            tasks = manifest.load(root / "blind.json")
            tasks[0].update(winner="tie", left_critical=False, right_critical=False)
            ratings = root / "ratings.json"
            ratings.write_text(json.dumps(tasks))
            original = manifest.load(root / "private-key.json")
            for field, value in (
                ("sampling", "distinct_outputs"),
                ("experiment", "other"),
                ("critical", True),
                ("candidate", "swap"),
                ("recognition", "en"),
                ("stage", "mt"),
                ("direction", "ko-en"),
            ):
                key = deepcopy(original)
                answer = key["items"][tasks[0]["id"]]
                if field == "sampling":
                    key[field] = value
                elif field == "candidate":
                    answer[field] = "left" if answer[field] == "right" else "right"
                else:
                    answer[field] = value
                (root / "private-key.json").write_text(json.dumps(key))
                with self.subTest(field=field), self.assertRaisesRegex(manifest.Invalid, "assignments"):
                    report.review(root, ratings)
            # Even a self-consistent assignment digest cannot change the task's direction.
            key = deepcopy(original)
            key["items"][tasks[0]["id"]]["direction"] = "ko-en"
            self.data["assignment_sha256"] = report.assignment_digest(key)
            (root / "report.json").write_text(json.dumps(self.data))
            key["report_sha256"] = manifest.digest(root / "report.json")
            (root / "private-key.json").write_text(json.dumps(key))
            with self.assertRaisesRegex(manifest.Invalid, "cohort"):
                report.review(root, ratings)

    def test_a_stale_pass_cannot_qualify_a_different_build_or_incomplete_trial(self):
        sample = self.whisper_evidence("wsmallq8")
        report.screen(sample)
        for change in (
            {"split": "development"},
            {"system": "Darwin"},
            {"limits": {}},
            {"lab_adapters": {"extra": True}},
            {"scorecards": sample["scorecards"][:-1]},
        ):
            with self.assertRaises(manifest.Invalid):
                approval.entry({**sample, **change}, "experiment", "1" * 64)
        sample["models"]["wsmallq8"]["sha256"] = ["2" * 64]
        for trial in (sample, self.whisper_evidence("whispertiny")):
            with self.assertRaises(manifest.Invalid):
                approval.entry(trial, "experiment", "1" * 64)

    def test_fixed_recognition_other_experiment_or_isolated_stage_cannot_fill_gaps(self):
        self.cards[1]["recognition"] = "ko"
        self.cards[2]["experiment"] = "other"
        self.cards[4]["stage"] = "mt"
        self.assertTrue({"missing_ko-en", "missing_en-en", "missing_mixed-en"} <= set(self.result()["blockers"]))
        self.assertFalse(self.data["experiment_readiness"]["other"]["ready_for_manual_review"])

    def test_missing_mixed_or_legacy_labels_and_missing_ratings_block_qualification(self):
        self.cards[0]["candidate"]["counts"].pop("language_labeled_turns")
        self.cards[1].pop("direction_review")
        self.cards[4]["candidate"]["counts"].pop("code_switch_turns")
        self.cards[5]["candidate"]["counts"].pop("bilingual_trials")
        blockers = self.result()["blockers"]
        self.assertTrue(
            {
                "missing_turn_languages",
                "semantics_unassessed",
                "missing_code_switch_turns_mixed-en",
                "missing_bilingual_trials_mixed-ko",
            }
            <= set(blockers)
        )

    def test_all_conditions_are_checked_including_controls(self):
        self.cards[0]["direction_review"].update(reviewed=299, critical=99)
        self.cards[1]["sustained_recordings"] = 2
        self.cards[2]["candidate"]["counts"]["dropped"] = 1
        self.cards[3]["candidate"]["counts"]["backlog_increases"] = 1
        extra = card("mixed-ko")
        extra["condition"] = "noise"
        extra["candidate"]["counts"]["unassessed_target_rows"] = 1
        self.cards.append(extra)
        result = self.result()
        self.assertEqual(result["conditions"]["mixed-ko"], ["quiet", "noise"])
        self.assertTrue(
            {
                "insufficient_reviews",
                "insufficient_critical_reviews",
                "insufficient_sustained_recordings",
                "dropped",
                "backlog_increases",
                "unassessed_target_rows",
            }
            <= set(result["blockers"])
        )

    def test_incomplete_critical_ratings_backlog_or_profile_evidence_block_readiness(self):
        self.cards[0]["direction_review"].pop("new_critical_errors")
        self.cards[1]["baseline"]["counts"].pop("backlog_trials")
        self.cards[-1]["candidate"]["profile"] = dict(PLAN["arms"][1], asr="different")
        self.assertTrue(
            {"semantics_unassessed", "no_backlog_window", "inconsistent_profiles"} <= set(self.result()["blockers"])
        )

    def test_latency_within_limits_still_regresses_and_missing_baseline_is_unknown(self):
        for index, (metric, delay) in enumerate(
            (("first_target", 3599), ("first_source", 1500), ("stable_from_voice", 1599))
        ):
            self.cards[index]["candidate"]["latency_ms"][metric]["p95_ms"] = delay
        self.cards[-1]["baseline"]["latency_ms"]["first_target"]["missing"] = 1
        blockers = self.result()["blockers"]
        self.assertTrue(
            {
                "first_target_regression",
                "first_source_regression",
                "stable_from_voice_regression",
                "first_target_missing",
            }
            <= set(blockers)
        )
        self.assertNotIn("first_target", blockers)

    def test_per_pair_p95_regression_survives_equal_pooled_p95(self):
        case, rows = session("en-ko")
        slow, fast = trial(case, rows, 3599), trial(case, rows, 1000)
        compared = report.compare(PLAN, [case], [[slow, fast], [fast, slow]])
        self.assertEqual(compared["paired"]["p95_deltas_ms"]["first_target"]["p95_ms"], 2599)
        self.assertIn("first_target_regression", report.blockers(compared))

    def test_offsetting_recognition_and_speaker_errors_cannot_hide_regressions(self):
        metrics = (("wer", "en-ko"), ("cer", "ko-en"), ("code_switch_cer", "mixed-ko"), ("der", "en-ko"))
        for metric, direction in metrics:
            case, rows = session(direction)
            good = trial(case, rows)
            if metric == "der":
                good["counts"].update(reference_speaker_ms=900, missed_ms=0, confusion_ms=0, false_alarm_ms=0)
            bad = deepcopy(good)
            units, errors = report.QUALITY[metric]
            bad["counts"][errors[0]] += 1
            comparison = report.compare(PLAN, [case], [[good, bad], [bad, good]])
            self.assertEqual(comparison["baseline"]["rates"][metric], comparison["candidate"]["rates"][metric])
            self.assertEqual(
                comparison["paired"]["quality"][metric],
                {"comparisons": 2, "regressions": 1, "improvements": 1, "missing": 0},
            )
            self.assertIn(metric + "_regression", report.blockers(comparison))
            bad["counts"][units] += 1
            incomplete = report.compare(PLAN, [case], [[good, bad]])
            self.assertIn(metric + "_missing", report.blockers(incomplete))

    def test_old_partial_reviews_and_missing_paired_quality_are_diagnostic_only(self):
        case, rows = session("ko-en")
        blind = {}
        report.add_blind(blind, case, PLAN, [rows, rows])
        case["turns"][0].update(text="Upload 15", critical=True)
        report.add_blind(blind, case, PLAN, [rows, rows])
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            report.write(root, self.data, blind)
            tasks = manifest.load(root / "blind.json")
            for task in tasks:
                task.update(winner="tie", left_critical=False, right_critical=False)
            ratings = root / "ratings.json"
            ratings.write_text(json.dumps(tasks))
            reviewed = report.review(root, ratings)
            stats = reviewed["scorecards"][1]["direction_review"]
            self.assertEqual((stats["comparisons"], stats["reviewed"], stats["critical"]), (2, 1, 0))
            key = manifest.load(root / "private-key.json")
            self.data.pop("assignment_sha256")
            (root / "report.json").write_text(json.dumps(self.data))
            key["report_sha256"] = manifest.digest(root / "report.json")
            (root / "private-key.json").write_text(json.dumps(key))
            legacy = report.review(root, ratings)
            report.screen(legacy)
            self.assertIn("semantics_unassessed", legacy["scorecards"][1]["eligibility"]["blockers"])
            key["sampling"] = "distinct_outputs"
            (root / "private-key.json").write_text(json.dumps(key))
            legacy = report.review(root, ratings)
            card = legacy["scorecards"][1]
            card["paired"].pop("quality")
            report.screen(legacy)
            self.assertTrue({"cer_missing", "semantics_unassessed"} <= set(card["eligibility"]["blockers"]))

    def test_development_progress_locates_problem_clips_without_exposing_their_text(self):
        first, rows, observed = recordings("en-en")[0]
        other, other_rows, other_counts = recordings("ko-ko")[0]
        last = dict(first, group="private-group")
        flagged = deepcopy(observed)
        flagged["counts"].update(source_repetition_rows=1, target_han_only_rows=2)

        def substitute(binary, stage, case, models, arm, env, folder):
            if case is other:
                return other_counts, other_rows
            return (flagged if case is last and arm == PLAN["arms"][1] else observed), rows

        with tempfile.TemporaryDirectory() as tmp, patch("tools.model_lab.__main__.trial", substitute):
            root = Path(tmp)
            source = root / "stub"
            source.write_text("test")
            (root / "resources").mkdir()
            for split, blind in (("development", False), ("development", True), ("holdout", False)):
                args = SimpleNamespace(
                    binary=source,
                    manifest=source,
                    manifest_sha=manifest.digest(source),
                    split=split,
                    cycles=1,
                    blind=blind,
                    progress=True,
                    out=root / (split + str(blind)),
                )
                with redirect_stderr(io.StringIO()) as messages:
                    self.assertEqual(benchmark(args, [PLAN], {}, [first, other, last]), 0)
                expected = [{"stage": "meeting", "completed": n} for n in range(2, 13, 2)]
                if split == "development" and not blind:
                    # The third manifest case runs second after grouping. AB and BA must name the same arm.
                    for item in expected[2:4]:
                        item.update(
                            case=3, alerts={"candidate": {"source_repetition_rows": 1, "target_han_only_rows": 2}}
                        )
                self.assertEqual([json.loads(line) for line in messages.getvalue().splitlines()], expected)

    def test_run_and_review_count_real_groups_and_unique_references(self):
        # Only the model subprocess is replaced. Exercise the actual ABBA loop,
        # group counting, blind assignment, rating binding and report generation.
        cases, outputs = [], {}
        for direction in DIRECTIONS:
            for case, rows, observed in recordings(direction):
                cases.append(case)
                outputs[case["group"]] = observed, rows
        # The same recordings require separate trials and reviews in each mode.
        cases.extend(dict(case, recognition="en") for case, _, _ in recordings("en-ko"))

        def substitute(binary, stage, case, models, arm, env, folder):
            return outputs[case["group"]]

        with tempfile.TemporaryDirectory() as tmp, patch("tools.model_lab.__main__.trial", substitute):
            root = Path(tmp)
            source = root / "stub"
            source.write_text("test")
            (root / "resources").mkdir()
            args = SimpleNamespace(
                binary=source,
                manifest=source,
                manifest_sha=manifest.digest(source),
                split="holdout",
                cycles=1,
                blind=True,
                progress=True,
                out=root / "run",
            )
            with redirect_stderr(io.StringIO()) as progress:
                self.assertEqual(benchmark(args, [PLAN], {}, cases), 0)
            self.assertEqual(
                [json.loads(line) for line in progress.getvalue().splitlines()],
                [{"stage": "meeting", "completed": n} for n in range(2, len(cases) * 4 + 1, 2)],
            )
            initial = manifest.load(args.out / "report.json")
            self.assertIn("semantics_unassessed", initial["experiment_readiness"]["experiment"]["blockers"])
            tasks = manifest.load(args.out / "blind.json")
            for task in tasks:
                task.update(winner="tie", left_critical=False, right_critical=False)
            ratings = root / "ratings.json"
            ratings.write_text(json.dumps(tasks))
            out = root / "reviews"
            self.assertEqual(main(["review", str(args.out), "--ratings", str(ratings), "--out", str(out)]), 0)
            reviewed = manifest.load(out / "report.json")
            self.assertTrue(reviewed["experiment_readiness"]["experiment"]["ready_for_manual_review"])
            for entry in reviewed["scorecards"]:
                if entry["direction"] in report.TRANSLATIONS:
                    self.assertEqual(entry["sustained_recordings"], 3)
                    self.assertEqual(entry["direction_review"]["reviewed"], 300)
                    self.assertEqual(entry["direction_review"]["comparisons"], 300)
                    self.assertEqual(entry["direction_review"]["critical"], 100)
            for path in out.iterdir():
                for private in ("Mina", "Send0", "private-", "저장"):
                    self.assertNotIn(private, path.read_text())
