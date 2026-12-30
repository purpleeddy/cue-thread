"""The lab matrix prints a bounded, platform-specific to-do list without running it."""

import io
import json
import math
import os
import tempfile
import unittest
from collections import Counter
from contextlib import redirect_stderr, redirect_stdout
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

from tools.model_lab import manifest, matrix, report, runtime, score

PC = ("windows", "x86_64", 8, 4)
MAC = ("macos", "arm64", 24, 14, 8)


def evidence(left=matrix.SMALL, right=matrix.TURBO, system="windows", *, drift=False):
    catalog = matrix.profiles(system)
    models, arms = {}, []
    for name in (left, right):
        asr, mt = catalog.get(name, (name, "hy18q4"))
        arms.append({"asr": asr, "mt": mt, "policy": "baseline"})
        for role, model in (("asr", asr), ("mt", mt)):
            files = manifest.CATALOG.get(model, {}).get("files")
            pins = sorted(f["sha256"] for f in files) if files else [manifest.RESEARCH[model]["sha256"]]
            models[model] = {"role": role, "sha256": pins, "translator": "hy" if role == "mt" else None}
    axis = "mt" if arms[0]["asr"] == arms[1]["asr"] else "asr"
    cases, pairs = [], []
    matching = 0
    for group, number in (("one", "15"), ("two", "16")):
        times = {"start_ms": 0, "end_ms": 1800}
        reference = f"Send Mina {number} files"
        case = {
            "group": group,
            "source": "en",
            "target": "ko",
            "recognition": "auto" if system == "macos" else "en",
            "condition": "quiet",
            "turns": [dict(times, text=reference, language="en")],
            "checks": [
                {"kind": "term", "turn": 0, "source": "Send", "target": "보내"},
                {"kind": "number", "turn": 0, "source": number, "target": number},
            ],
        }
        cases.append(case)
        pair, transcripts = [], []
        for slow in (False, True):
            source = reference if slow or axis == "mt" else reference.replace("Mina", "Nina")
            target = f"파일 {number}개를 보내세요" if slow or axis == "asr" else "파일을 보내세요"
            if drift:
                source = reference.replace("Mina", "Nina") if slow else "Send Mina 99 files"
                target = f"파일 {number}개를 보내세요"
            rows = [dict(times, source_text=source, target_text=target, status="final")]
            transcripts.append(rows)
            counts = Counter(audio_samples=32000, asr_decode_us=10000, verified_replays=1)
            counts["evaluator_" + manifest.EVALUATORS[system].replace("-", "_")] = 1
            samples = {metric: [1000] for metric in report.TIMINGS}
            if slow:
                samples["first_target"] = [3600]
            pair.append(score.result(case, "meeting", rows, counts, samples))
        matching += 2 * report.same_sources(*transcripts)
        pairs.extend([pair, pair])
    plan = {"stage": "meeting", "candidate": "test", "axes": [axis], "arms": arms}
    comparison = report.compare(plan, cases, pairs)
    comparison["paired"]["matching_source_pairs"] = matching
    ext = {"windows": "dll", "linux": "so", "macos": "dylib"}[system]
    server = "llama-server.exe" if system == "windows" else "llama-server"
    files = {
        "executable": "b" * 64,
        f"resources/{server}": "c" * 64,
        f"resources/runtime/ct_whisper.{ext}": "d" * 64,
    }
    if system == "macos":
        for library in ("ct_mlx.dylib", "libmlx.dylib", "libjaccl.dylib", "mlx.metallib"):
            files[f"resources/runtime/{library}"] = "e" * 64
    return {
        "schema": 2,
        "split": "development",
        "order": "ABBA",
        "cycles": 1,
        "input_tracks": 1,
        "binary_sha256": files["executable"],
        "runtime_files": files,
        "runtime_sha256": runtime.fingerprint(files),
        "system": matrix.TARGETS[system][0],
        "architecture": "AMD64" if system == "windows" else matrix.TARGETS[system][1],
        "models": models,
        "scorecards": [comparison],
    }


class Matrix(unittest.TestCase):
    def test_experimental_whisper_pairs_stay_out_of_native_plans(self):
        profiles = manifest.load(manifest.ROOT / "support/catalog.json")["profiles"]
        experimental = {p["id"]: (p["qwen"], p["hy"]) for p in profiles if p.get("access") == "experimental"}
        self.assertEqual(
            experimental,
            {
                f"{name}_{mt}": (name, mt)
                for name in ("wsmallq8", "wmediumq5", "turboq5")
                for mt in ("hy18q4", "hy18q8")
            },
        )
        for system in matrix.TARGETS:
            catalog = matrix.profiles(system)
            self.assertTrue(experimental.keys().isdisjoint(catalog))
            self.assertTrue(set(experimental.values()).isdisjoint(catalog.values()))

    def test_ten_planning_bands_are_attainable_and_hardware_limited(self):
        for system, (_, arch) in matrix.TARGETS.items():
            floors = matrix.METAL if system == "macos" else matrix.CPU
            self.assertEqual(len(floors), 10)
            for band, (ram, cores, metal) in enumerate(floors, 1):
                budget = max(1, metal) if system == "macos" else None
                result = matrix.plan(system, arch, max(1, ram), cores, budget)
                self.assertEqual(result["resource_band"], band)
                selected = {}
                catalog = matrix.profiles(system)
                for step in result["native"] + result["research_asr"]:
                    pair = step["asr"], step["mt"]
                    self.assertNotIn(pair, selected.values())
                    if step["profile"]:
                        self.assertEqual(pair, catalog[step["profile"]])
                    if step["against"]:
                        base = selected[step["against"]]
                        self.assertEqual(sum(a != b for a, b in zip(base, pair, strict=True)), 1)
                        self.assertEqual(step["runtime"], manifest.CATALOG[base[0]]["adapter"])
                    selected[step["profile"] or step["asr"]] = pair
                self.assertLess(len(selected), len(catalog))
        self.assertEqual(matrix.plan("linux", "x86_64", 64, 4)["resource_band"], 4)
        self.assertEqual(matrix.plan("macos", "arm64", 64, 14, 5)["resource_band"], 6)

    def test_bad_or_unknown_inputs_never_imply_a_fast_target(self):
        for target in (
            ("windows", "arm64", 8, 4),
            ("linux", "arm64", 8, 4),
            ("macos", "x86_64", 24, 8, 8),
            ("other", "x86_64", 8, 4),
            (*PC, 1),
            MAC[:-1],
            (*MAC[:-1], 25),
            *(("linux", "x86_64", x, 4) for x in (0, -1, math.inf, math.nan, True, 2**34)),
            *(("linux", "x86_64", 8, x) for x in (0, -1, 1.1, True, 2**32)),
        ):
            with self.subTest(target=target), self.assertRaises(manifest.Invalid):
                matrix.plan(*target)

    def test_low_spec_priority_and_isolated_routes(self):
        result = matrix.plan(*PC)
        self.assertEqual(
            [(s["asr"], s["mt"]) for s in result["native"]],
            [("wsmall", "hy18q4"), ("turbo", "hy18q4"), ("wsmall", "hy18q8")],
        )
        self.assertEqual([s["asr"] for s in result["research_asr"]], ["whispertiny"])
        self.assertEqual(result["research_mt"], [])
        self.assertEqual(set(result["isolated_onnx_cpu"]), {"sensevoiceint8", "qwen06int8", "cohere2nano"})
        self.assertEqual(
            set(result["isolated_gguf_mt"]), {k for k, v in manifest.RESEARCH.items() if v["route"] == "mt"}
        )
        self.assertEqual(matrix.profiles("linux")["light"], ("qwen06cpu", "hy18q4"))
        self.assertEqual(matrix.profiles("macos")["light"], ("qwen06", "hy18q4"))

    def test_mt_probes_only_follow_a_measured_gap_for_the_same_recognizer(self):
        small = evidence(matrix.SMALL, "wsmall_hy18q8")
        qwen = evidence("light", "balanced")
        low = matrix.plan(*PC, reports=[qwen, small, small])
        self.assertEqual(low["native"], matrix.plan(*PC)["native"])
        self.assertEqual(
            [(p["asr"], p["mt"], p["against"], p["axis"]) for p in low["research_mt"]],
            [("wsmall", "hy18i1q6", matrix.SMALL, "mt")],
        )
        larger = matrix.plan(*PC[:2], 32, 12, reports=[small, qwen, qwen])
        self.assertEqual([p["asr"] for p in larger["research_mt"]], ["wsmall", "qwen06cpu"])
        self.assertTrue(all(p["profile"] is None for p in larger["research_mt"]))
        changed = deepcopy(small)
        changed["scorecards"][0]["paired"]["quality"]["wer"]["improvements"] = 1
        self.assertEqual(matrix.plan(*PC, reports=[changed]), matrix.plan(*PC))
        with (
            patch.dict(manifest.RESEARCH["hy18i1q6"], translator="tri"),
            self.assertRaisesRegex(manifest.Invalid, "translation adapter"),
        ):
            matrix.plan(*PC, reports=[small])

    def test_equal_wer_is_not_proof_that_the_translator_saw_the_same_text(self):
        drift = evidence(matrix.SMALL, "wsmall_hy18q8", drift=True)
        card = drift["scorecards"][0]
        self.assertEqual(card["baseline"]["rates"]["wer"], card["candidate"]["rates"]["wer"])
        self.assertEqual(card["paired"]["matching_source_pairs"], 0)
        self.assertGreater(card["paired"]["check_gains"], 0)
        self.assertEqual(matrix.plan(*PC, reports=[drift]), matrix.plan(*PC))
        older = evidence(matrix.SMALL, "wsmall_hy18q8")
        older["scorecards"][0]["paired"].pop("matching_source_pairs")
        self.assertEqual(matrix.plan(*PC, reports=[older]), matrix.plan(*PC))
        row = {"start_ms": 0, "end_ms": 1000, "source_text": "hello"}
        self.assertFalse(report.same_sources([row], [dict(row, end_ms=999)]))
        self.assertFalse(report.same_sources([row], [row, row]))
        self.assertTrue(report.same_sources([row], [dict(row, target_text="안녕")]))

    def test_only_paired_observed_gaps_add_deduplicated_probes(self):
        data = evidence()
        extra = evidence("whispertiny", matrix.SMALL)
        result = matrix.plan(*PC, reports=[data, extra, data])
        self.assertEqual(result, matrix.plan(*PC, reports=[extra, data]))
        self.assertEqual(
            [s["asr"] for s in result["research_asr"]],
            ["whispertiny", "whisperbase", "wsmallq8", "wmediumq5", "turboq5"],
        )
        self.assertTrue(all(s["profile"] is None for s in result["research_asr"]))
        for changed in ("isolated", "automatic", "missing", "equal", "below_limit", "failed", "wrong_axis"):
            partial = deepcopy(data)
            card = partial["scorecards"][0]
            new = card["candidate"]
            if changed == "isolated":
                card["stage"] = "asr"
            elif changed == "automatic":
                card["recognition"] = "auto"
            elif changed == "equal":
                new["rates"]["wer"] = card["baseline"]["rates"]["wer"]
            elif changed == "failed":
                new["counts"]["trial_errors"] = 1
            elif changed == "wrong_axis":
                card["axes"] = ["mt"]
            else:
                new["latency_ms"]["first_target"]["p95_ms"] = 3599 if changed == "below_limit" else math.nan
            with self.subTest(changed=changed):
                self.assertEqual(matrix.plan(*PC, reports=[partial]), matrix.plan(*PC))

    def test_only_shipping_recognition_mode_opens_a_planning_gap(self):
        for target in (PC, ("linux", "x86_64", 8, 4), MAC):
            system = target[0]
            mode, directions = ("auto", ["en-ko", "ko-en"]) if system == "macos" else ("en", ["en-ko"])
            base = matrix.plan(*target)
            self.assertEqual(base["meeting"], {"recognition": mode, "directions": directions})
            data = evidence(system=system)
            self.assertNotEqual(matrix.plan(*target, reports=[data]), base)
            for other in ("auto", "en", "ko"):
                if other != mode:
                    data["scorecards"][0]["recognition"] = other
                    self.assertEqual(matrix.plan(*target, reports=[data]), base)
            if system != "macos":
                data["scorecards"][0].update(recognition="en", direction="ko-en")
                self.assertEqual(matrix.plan(*target, reports=[data]), base)

    def test_launcher_cannot_supply_missing_or_mismatched_build_identity(self):
        for side in ("baseline", "candidate"):
            data = evidence()
            counts = data["scorecards"][0][side]["counts"]
            for missing in (False, True):
                if missing:
                    counts.pop("evaluator_windows_x86_64")
                else:
                    counts["evaluator_windows_x86_64"] -= 1
                self.assertEqual(matrix.plan(*PC, reports=[data]), matrix.plan(*PC))
            counts["evaluator_linux_x86_64"] = 4
            self.assertEqual(matrix.plan(*PC, reports=[data]), matrix.plan(*PC))

    def test_matching_platform_and_pins_are_required_for_gap_reports(self):
        data = evidence()
        corrupt = deepcopy(data)
        corrupt["models"]["wsmall"]["sha256"] = ["0" * 64]
        for bad in (dict(data, split="holdout"), dict(data, architecture="arm64"), dict(data, system="Linux"), corrupt):
            with self.assertRaises(manifest.Invalid):
                matrix.plan(*PC, reports=[bad])
        other = evidence(matrix.SMALL, "light")
        self.assertEqual(matrix.plan(*PC[:2], 16, 8, reports=[other]), matrix.plan(*PC[:2], 16, 8))

    def test_matching_digest_cannot_replace_required_engines(self):
        for target, left, right, resource in (
            (PC, matrix.SMALL, matrix.TURBO, "runtime/ct_whisper.dll"),
            (("linux", "x86_64", 8, 4), matrix.SMALL, matrix.TURBO, "llama-server"),
            (MAC, "qwen06lite_hy18q4", "light", "runtime/mlx.metallib"),
        ):
            data = evidence(left, right, target[0])
            self.assertNotEqual(matrix.plan(*target, reports=[data]), matrix.plan(*target))
            del data["runtime_files"]["resources/" + resource]
            data["runtime_sha256"] = runtime.fingerprint(data["runtime_files"])
            with self.subTest(resource=resource), self.assertRaisesRegex(manifest.Invalid, "Missing bundled"):
                matrix.plan(*target, reports=[data])

    def test_cpu_gap_needs_only_its_engines_and_optional_speaker(self):
        target = ("linux", "x86_64", 16, 8)
        data = evidence("light", "balanced", "linux")
        files = data["runtime_files"]
        del files["resources/runtime/ct_whisper.so"]
        data["runtime_sha256"] = runtime.fingerprint(files)
        expected = matrix.plan(*target, reports=[data])
        self.assertTrue(expected["research_mt"])
        pin = manifest.CATALOG["speaker"]["files"][0]["sha256"]
        data["models"]["speaker"] = {"role": "speaker", "sha256": [pin]}
        with self.assertRaisesRegex(manifest.Invalid, "Missing bundled"):
            matrix.plan(*target, reports=[data])
        for name in ("libsherpa-onnx-c-api.so", "libonnxruntime.so"):
            files["resources/runtime/" + name] = "f" * 64
        data["runtime_sha256"] = runtime.fingerprint(files)
        self.assertEqual(matrix.plan(*target, reports=[data]), expected)
        data["models"]["speaker"]["sha256"] = ["0" * 64]
        with self.assertRaisesRegex(manifest.Invalid, "speaker"):
            matrix.plan(*target, reports=[data])

    def test_matching_executable_and_independent_verified_recordings_are_required(self):
        data = evidence()
        altered = {**data["runtime_files"], "resources/llama-server.exe": "a" * 64}
        with self.assertRaisesRegex(manifest.Invalid, "different inference runtimes"):
            matrix.plan(
                *PC, reports=[data, dict(data, runtime_files=altered, runtime_sha256=runtime.fingerprint(altered))]
            )
        for bad in (None, "", "x" * 64, "c" * 64):
            with self.subTest(digest=bad), self.assertRaises(manifest.Invalid):
                matrix.plan(*PC, reports=[data, dict(data, binary_sha256=bad)])
        for field in ("recording_groups", "distinct_references"):
            repeated = deepcopy(data)
            repeated["scorecards"][0][field] = 1
            self.assertEqual(matrix.plan(*PC, reports=[repeated]), matrix.plan(*PC))
        for field in ("language_labeled_turns", "en_reference_turns", "translation_turns", "verified_target_rows"):
            for arm in ("baseline", "candidate"):
                incomplete = deepcopy(data)
                incomplete["scorecards"][0][arm]["counts"][field] -= 1
                self.assertEqual(matrix.plan(*PC, reports=[incomplete]), matrix.plan(*PC))
        for field in ("quality", "recording_groups", "distinct_references"):
            old = deepcopy(data)
            card = old["scorecards"][0]
            (card["paired"] if field == "quality" else card).pop(field)
            self.assertEqual(matrix.plan(*PC, reports=[old]), matrix.plan(*PC))
        mixed = deepcopy(data)
        mixed["scorecards"][0]["paired"]["quality"]["wer"].update(regressions=1, improvements=3)
        self.assertEqual(matrix.plan(*PC, reports=[mixed]), matrix.plan(*PC))

    def test_same_card_must_establish_both_sides_of_the_tradeoff(self):
        fast, slow = evidence(), evidence()
        fast["scorecards"][0]["candidate"]["latency_ms"]["first_target"]["p95_ms"] = 1000
        slow["scorecards"][0]["baseline"]["latency_ms"]["first_target"]["p95_ms"] = 4000
        self.assertEqual(matrix.plan(*PC, reports=[fast, slow]), matrix.plan(*PC))
        reverse = evidence()
        card = reverse["scorecards"][0]
        card["baseline"], card["candidate"] = card["candidate"], card["baseline"]
        card["paired"]["quality"]["wer"].update(improvements=0, regressions=4)
        self.assertEqual(matrix.plan(*PC, reports=[reverse]), matrix.plan(*PC, reports=[evidence()]))

    def test_replay_or_rate_inconsistencies_cannot_expand_the_plan(self):
        for key in ("audio_samples", "asr_decode_us", "verified_replays", "wer_units", "wer_trials"):
            data = evidence()
            data["scorecards"][0]["candidate"]["counts"][key] = 0
            with self.subTest(key=key):
                self.assertEqual(matrix.plan(*PC, reports=[data]), matrix.plan(*PC))

    def test_candidate_name_never_selects_an_adapter(self):
        for key, entry in manifest.RESEARCH.items():
            if entry["route"] == "asr":
                self.assertEqual(
                    manifest.asr_adapter(manifest.asr_pins(entry), entry["adapter"]), entry["adapter"], key
                )
        for adapter in ("qwen_mlx", "unknown", None):
            with patch.dict(manifest.RESEARCH["whispertiny"], adapter=adapter), self.assertRaises(manifest.Invalid):
                matrix.plan(*PC)

    def test_mlx_and_translation_gaps_keep_exact_runtime_and_unchanged_component(self):
        data = evidence("qwen06lite_hy18q4", "light", "macos")
        with patch.dict(manifest.RESEARCH["qwen06mlx6"], route="disabled"):
            apple = matrix.plan(*MAC, reports=[data])
            models = [r["asr"] for r in apple["research_asr"]]
            self.assertIn("qwen06mlx5", models)
            self.assertNotIn("qwen06mlx6", models)
            self.assertNotIn("qwen06mlx5", json.dumps(matrix.plan(*PC[:2], 64, 16)))
        mt = evidence("accurate", "advanced")
        result = matrix.plan(*PC[:2], 32, 12, reports=[mt])
        self.assertEqual(result["native"][-1]["profile"], "qwen17_hy7iq2")
        self.assertEqual(result["native"][-1]["asr"], "qwen17cpu")
        delayed = deepcopy(mt)
        delayed["scorecards"][0]["candidate"]["rates"]["asr_compute_rtf"] = 0.8
        self.assertEqual(matrix.plan(*PC[:2], 32, 12, reports=[delayed]), matrix.plan(*PC[:2], 32, 12))
        different_asr = deepcopy(mt)
        different_asr["scorecards"][0]["paired"]["quality"]["wer"]["improvements"] = 1
        self.assertEqual(matrix.plan(*PC[:2], 32, 12, reports=[different_asr]), matrix.plan(*PC[:2], 32, 12))
        mt["scorecards"][0]["candidate"]["checks"] = {"term/source_text": {"hits": 2, "total": 2}}
        self.assertEqual(matrix.plan(*PC[:2], 32, 12, reports=[mt]), matrix.plan(*PC[:2], 32, 12))

    def test_cli_reads_only_the_supplied_report_and_tracked_configuration(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict(os.environ, CUETHREAD_MODEL_HOME=folder):
            path = Path(folder) / "private.json"
            path.write_text(json.dumps(evidence()))
            before = path.read_bytes()
            args = [
                "--system",
                "windows",
                "--arch",
                "x86_64",
                "--ram-gib",
                "8",
                "--cores",
                "4",
                "--same-pc-report",
                str(path),
            ]
            with (
                patch("subprocess.run", side_effect=AssertionError),
                patch("urllib.request.urlopen", side_effect=AssertionError),
            ):
                with redirect_stdout(io.StringIO()) as output:
                    self.assertEqual(matrix.main(args), 0)
                self.assertNotIn(folder, output.getvalue())
                self.assertEqual(json.loads(output.getvalue()), matrix.plan(*PC, reports=[evidence()]))
                self.assertEqual(list(Path(folder).iterdir()), [path])
                self.assertEqual(path.read_bytes(), before)
                with redirect_stderr(io.StringIO()):
                    self.assertEqual(matrix.main(args + ["--ram-gib", "nan"]), 2)
