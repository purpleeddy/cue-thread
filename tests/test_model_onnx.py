"""Offline checks for CPU-only screening, without an inference dependency."""

import hashlib
import json
import sys
import tempfile
import unittest
from functools import partial
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tools.model_lab import clips, cohere_probe, manifest, onnx_asr, pool, sherpa


class OnnxScreen(unittest.TestCase):
    def setUp(self):
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.root = Path(holder.name)
        self.folder = self.root / "assets" / "mock"
        (self.folder / "tokenizer").mkdir(parents=True)
        files = {"decoder.onnx": b"abc", "tokenizer/tokens.txt": b"def"}
        for name, data in files.items():
            (self.folder / name).write_bytes(data)
        self.pins = {name: manifest.digest(self.folder / name) for name in files}
        self.spec = {
            "route": "onnx",
            "path": "assets/mock",
            "files": self.pins,
            "sha256": self.pins["decoder.onnx"],
            "size": 6,
        }

    def test_entire_bundle_must_match_and_cannot_be_exported(self):
        with patch.dict(pool.RESEARCH, {"mock": self.spec}):
            self.assertIsNone(pool.verify(self.root, "mock"))
            with patch("builtins.print"):
                self.assertEqual(pool.main(["mock", "--root", str(self.root), "--export", "p.json"]), 2)
            self.assertFalse((self.root / "p.json").exists())
            (self.folder / "decoder.onnx").write_bytes(b"xyz")
            with self.assertRaisesRegex(manifest.Invalid, "SHA-256"):
                pool.verify(self.root, "mock")
            with self.assertRaisesRegex(manifest.Invalid, "unsupported research route"):
                manifest.model("alias", {"path": "assets/mock", "sha256": self.spec["sha256"]}, self.root)

    def test_extra_or_missing_tokenizer_files_and_symlinks_fail(self):
        unexpected = self.folder / "weights.onnx.data"
        unexpected.write_bytes(b"")
        with self.assertRaises(manifest.Invalid):
            pool.verify_onnx(self.root, self.spec)
        unexpected.unlink()
        file = self.folder / "tokenizer/tokens.txt"
        file.unlink()
        with self.assertRaises(manifest.Invalid):
            pool.verify_onnx(self.root, self.spec)
        (self.root / "other.txt").write_bytes(b"def")
        try:
            file.symlink_to(self.root / "other.txt")
        except OSError:
            self.skipTest("Creating symlinks is not permitted")
        with self.assertRaises(manifest.Invalid):
            pool.verify_onnx(self.root, self.spec)

    def test_unknown_sdk_blocked_before_compile_or_load(self):
        sdk = self.root / "sdk"
        sdk.mkdir()
        for name in cohere_probe.FILES:
            (sdk / name).write_bytes(b"invalid")
        with patch("subprocess.run") as run, patch("ctypes.CDLL") as load:
            with self.assertRaisesRegex(manifest.Invalid, "hash"):
                cohere_probe.bridge(sdk, self.root)
            with (
                self.assertRaisesRegex(manifest.Invalid, "requires --cohere-sdk"),
                cohere_probe.probe(None, self.folder, 2),
            ):
                self.fail("Cannot load the stable runtime")
            run.assert_not_called()
            load.assert_not_called()

    def test_different_runtime_abis_need_separate_processes_in_either_order(self):
        with patch("ctypes.CDLL") as load, patch.dict(sys.modules), patch.object(sherpa, "_nightly_loaded", False):
            for name in ("sherpa_onnx", "onnxruntime"):
                sys.modules[name] = SimpleNamespace(__version__="2.0.4")
                with self.assertRaisesRegex(manifest.Invalid, "separate"):
                    sherpa.nightly("probe")
                del sys.modules[name]
            load.assert_not_called()
            sherpa.nightly("probe")
            load.assert_called_once()
            with self.assertRaisesRegex(manifest.Invalid, "separate"):
                sherpa.stable()

    def test_native_cohere_requires_explicit_opt_in_and_the_exact_host_and_pins(self):
        files = {"cohere-encoder.int8.onnx": b"foo", "cohere-decoder.int8.onnx": b"bar", "tokens.txt": b"baz"}
        folder = self.root / "cohere2nano"
        folder.mkdir()
        for name, data in files.items():
            (folder / name).write_bytes(data)
        pins = {name: manifest.digest(folder / name) for name in files}
        metadata = {
            "route": "onnx",
            "size": 9,
            "path": "cohere2nano",
            "files": pins,
            "sha256": pins["cohere-encoder.int8.onnx"],
        }
        with patch.dict(pool.RESEARCH, {"cohere2nano": metadata}):
            self.assertIsNone(pool.verify(self.root, "cohere2nano"))
            with patch("platform.system", return_value="Linux"), self.assertRaises(manifest.Invalid):
                pool.verify(self.root, "cohere2nano", lab_cohere=True)
            with patch("platform.system", return_value="Darwin"), patch("platform.machine", return_value="arm64"):
                pin = pool.verify(self.root, "cohere2nano", lab_cohere=True)
                self.assertEqual(pin["lab_adapter"], "cohere2nano")
                with self.assertRaises(manifest.Invalid):
                    manifest.model("x", pin, self.root)
                with self.assertRaises(manifest.Invalid):
                    manifest.model("cohere2nano", dict(pin, files={"model.bin": metadata["sha256"]}), self.root)

    def test_scratch_sdk_cannot_replace_an_app_or_follow_links(self):
        root = self.root.resolve()
        with patch.object(cohere_probe, "ROOT", root), patch.object(cohere_probe, "compile_probe") as compile_probe:
            for path in ("install", ".local/App.app/Contents/MacOS"):
                runtime = root / path / "resources/runtime"
                runtime.mkdir(parents=True)
                with self.assertRaisesRegex(manifest.Invalid, "scratch"):
                    cohere_probe.prepare(self.folder, runtime)
            runtime = root / ".local/trial/resources/runtime"
            runtime.mkdir(parents=True)
            cohere_probe.check_layout(runtime)
            (runtime / "ct_cohere_lab.dylib").touch()
            with self.assertRaisesRegex(manifest.Invalid, "fresh"):
                cohere_probe.prepare(self.folder, runtime)
            compile_probe.assert_not_called()
            try:
                (runtime / "cohere-sdk").symlink_to(self.folder, target_is_directory=True)
            except OSError:
                self.skipTest("Directory symlink unavailable")
            with self.assertRaisesRegex(manifest.Invalid, "linked"):
                cohere_probe.verify_runtime(runtime.parents[1] / "cue-thread")

    def clip(self, lang, reference):
        path = self.root / (lang + ".pcm")
        pcm = lang.encode("ascii") * 16000
        path.write_bytes(pcm)
        return {"source": lang, "audio": path, "reference": reference, "pcm_sha256": hashlib.sha256(pcm).hexdigest()}

    def test_missing_hypotheses_are_errors_and_output_is_text_free(self):
        en = self.clip("en", "Private words")
        ko = self.clip("ko", "비공개")
        with patch.object(onnx_asr, "decode", side_effect=[("Private word", 0.5), ("", 0.3)]):
            result = onnx_asr.screen(None, [en, ko])
        self.assertEqual(result["scores"]["ko"]["missing"], 1)
        self.assertEqual(result["scores"]["ko"]["errors"], 3)
        self.assertEqual(result["scores"]["en"]["error_percent"], 50)
        self.assertEqual(result["scores"]["en"]["rtf_p95"], 0.5)
        data = json.dumps(result, ensure_ascii=False)
        for text in ("Private", "비공개", str(self.root), en["pcm_sha256"]):
            self.assertNotIn(text, data)

    def test_renaming_audio_or_breaking_a_pin_cannot_increase_evidence(self):
        case = self.clip("en", "Yes")
        with patch.object(onnx_asr, "decode", return_value=("Yes", 0.2)):
            with self.assertRaisesRegex(manifest.Invalid, "Duplicate"):
                onnx_asr.screen(None, [case, case])
            case["audio"].write_bytes(b"test")
            with self.assertRaisesRegex(manifest.Invalid, "SHA-256"):
                onnx_asr.screen(None, [case])

    def test_preview_and_final_only_share_reference_units_and_corpus_identity(self):
        cases = [self.clip("ko", "내일 배포."), self.clip("en", "Don't deploy.")]
        results = [("내일", 0.2), ("Deploy!", 0.1)]
        with patch.object(onnx_asr, "decode", side_effect=results):
            cpu = onnx_asr.screen(None, cases)
        with patch("subprocess.run") as run:

            def probe(cmd, **options):
                source = "ko" if cmd[cmd.index("--target") + 1] == "en" else "en"
                pcm = Path(json.loads(options["input"])["pcm"])
                self.assertEqual(pcm.read_bytes(), cases[int(source == "en")]["audio"].read_bytes())
                text, seconds = results[int(source == "en")]
                return SimpleNamespace(
                    stdout=json.dumps({"id": "0", "elapsed_ms": int(seconds * 1000), "results": [{"text": text}]})
                )

            run.side_effect = probe
            native = clips.summarize(cases, lambda lang, batch: clips.native("app", "model", lang, batch), 8)
            self.assertEqual(run.call_count, 2)
            self.assertEqual(native, cpu)
            self.assertEqual(cpu["scores"]["ko"]["error_percent"], 50.0)
            self.assertEqual(cpu["scores"]["en"]["error_percent"], 50.0)

    def test_clean_word_scores_do_not_hide_bad_utf8_in_probes(self):
        case = self.clip("ko", "수면 기간")
        result = {"text": "수면�기간", "replacement_chars": 1, "candidate_replacement_chars": 2}
        row = {"id": "0", "results": [result], "elapsed_ms": 150}
        with patch("subprocess.run", return_value=SimpleNamespace(stdout=json.dumps(row))):
            native = clips.summarize([case], lambda lang, batch: clips.native("app", "model", lang, batch))
        cpu = clips.summarize([case], lambda *_: [("수면�기간", 0.15)])
        for data in (native, cpu):
            self.assertEqual(data["scores"]["ko"]["error_percent"], 0)
            self.assertEqual(data["scores"]["ko"]["replacement_chars"], 1)
            self.assertTrue(clips.incomplete(data))
        self.assertEqual(native["scores"]["ko"]["candidate_replacement_chars"], 2)
        self.assertFalse(clips.incomplete(clips.summarize([case], lambda *_: [("수면 기간", 0.15)])))

    def test_mixed_clip_separates_script_coverage_from_phrase_matches(self):
        case = dict(self.clip("mixed", "이번 주에는 test plan을 확인해 주세요."), english_phrase="test plan")
        fingerprints = set()
        for text, scripts, matches in [
            ("이번 주에는 Test Plan을 확인해 주세요", 1, 1),
            ("test plan", 0, 1),
            ("이번 test 새 plan을", 1, 0),
            ("다음 test planet까지", 1, 0),
            ("이번 주에는 테스트 계획을", 0, 0),
        ]:
            with patch.object(onnx_asr, "decode", return_value=(text, 0.1)):
                result = onnx_asr.screen(None, [case])
            fingerprints.add(result["corpus"])
            mixed = result["scores"]["mixed"]
            self.assertEqual(mixed["metric"], "code_switch_cer")
            self.assertEqual(mixed["both_scripts"], scripts)
            self.assertEqual((mixed["phrase_matches"], mixed["phrases"]), (matches, 1))
            self.assertNotIn("plan", json.dumps(result))
        self.assertEqual(len(fingerprints), 1)
        other = clips.summarize([dict(case, english_phrase="plan")], lambda *_: [("test", 0.1)])
        self.assertNotIn(other["corpus"], fingerprints)
        for invalid in [dict(case, reference="test plan"), dict(case, english_phrase="testing")]:
            with self.assertRaises(manifest.Invalid):
                clips.summarize([invalid], lambda *_: self.fail("invalid reference"))

    def test_mixed_native_probe_requires_an_explicit_target(self):
        case = self.clip("mixed", "안녕하세요 Jane")
        with self.assertRaises(manifest.Invalid):
            list(clips.native("app", "model", "mixed", []))
        row = {"id": "0", "results": [{"text": "안녕하세요 Jane"}], "elapsed_ms": 150}
        for target in ("ko", "en"):
            with patch("subprocess.run", return_value=SimpleNamespace(stdout=json.dumps(row))) as run:
                result = clips.summarize([case], partial(clips.native, "app", "model", target=target))
            command = run.call_args.args[0]
            self.assertEqual(command[command.index("--target") + 1], target)
            self.assertEqual(result["scores"]["mixed"]["error_percent"], 0)

    def test_target_comparison_separates_repeated_and_inconsistent_changes(self):
        case = self.clip("mixed", "안녕하세요 Jane")
        text = case["reference"]
        asr = ("draft", 0.2)
        variants = [
            ("identical", [(text, 0.2)] * 4),
            ("target_difference", [(text, 0.2), (text + ".", 0.3), (text + ".", 0.2), (text, 0.25)]),
            ("repeat_difference", [asr, (text, 0.1), asr, asr]),
            ("incomplete", [asr, asr, (text, 0.2, 0, 1), asr]),
            ("incomplete", [("", 0.3)] * 4),
        ]
        for expected, rows in variants:
            with (
                patch.object(clips, "clips", return_value=[case]),
                patch.object(clips, "native", side_effect=[[r] for r in rows]) as probe,
            ):
                result = clips.compare_targets("private", probe, 1)
            self.assertEqual([c.kwargs["target"] for c in probe.call_args_list], ["ko", "en", "en", "ko"])
            self.assertEqual(result["comparison"]["mixed"][expected], 1)
            self.assertEqual(sum(result["comparison"]["mixed"].values()), 1)
            self.assertEqual(clips.incomplete(result), expected == "incomplete")
            self.assertFalse(result["release"])
            self.assertNotIn("Jane", json.dumps(result))
            self.assertNotIn("private", json.dumps(result))

    def test_target_comparison_requires_an_unchanged_corpus(self):
        case = self.clip("en", "Private words")
        with (
            patch.object(clips, "clips", side_effect=[[case], [dict(case, reference="Different words")]]),
            self.assertRaisesRegex(manifest.Invalid, "Clips changed"),
        ):
            clips.compare_targets("private", lambda *a, **kw: [("Private words", 0.2)], 4)

    def test_clips_rejects_missing_or_reordered_results_and_holdout_data(self):
        case = self.clip("en", "Stop")
        with self.assertRaises(ValueError):
            clips.summarize([case], lambda *_: [])
        with self.assertRaises(manifest.Invalid):
            clips.summarize([dict(case, split="holdout")], lambda *_: self.fail("holdout"))
        with (
            patch("subprocess.run", return_value=SimpleNamespace(stdout='{"id":"1"}')),
            self.assertRaisesRegex(manifest.Invalid, "order"),
        ):
            clips.summarize([case], lambda lang, batch: clips.native("app", "model", lang, batch))


if __name__ == "__main__":
    unittest.main()
