import json
import platform
import subprocess
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tools.model_lab import clips, manifest, reference, runtime


class ReferenceTests(unittest.TestCase):
    def test_reference_scores_are_pinned_to_files_and_fixtures(self):
        self.assertEqual([len(rows) for rows in reference.fixtures().values()], [74, 56])
        for name, part in manifest.CATALOG.items():
            if sample := part["info"].get("benchmark"):
                self.assertEqual(reference.artifact_digest(part), sample["artifact_sha256"], name)
        part = deepcopy(manifest.CATALOG["qwen06"])
        original = reference.artifact_digest(part)
        part["files"].reverse()
        part["files"][0]["url"] = "changed"
        self.assertEqual(reference.artifact_digest(part), original)
        part["files"][0]["sha256"] = "a" * 64
        self.assertNotEqual(reference.artifact_digest(part), original)
        with (
            patch.object(manifest, "load", return_value=[{"text": "another input", "expect": "word"}]),
            self.assertRaises(manifest.Invalid),
        ):
            reference.fixtures()

    def test_reference_audio_identity_and_incomplete_recognition(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            model = root / "model"
            model.mkdir()
            binary = root / "binary"
            binary.write_bytes(b"fixture")
            lib = root / "resources" / "runtime"
            lib.mkdir(parents=True)
            ext = {"Darwin": "dylib", "Linux": "so", "Windows": "dll"}[platform.system()]
            engine = lib / f"ct_whisper.{ext}"
            engine.write_bytes(b"one")
            weights = model / "model.bin"
            weights.write_bytes(b"test")
            pin = {"path": weights.name, "size": 4, "sha256": manifest.digest(weights)}
            spec = {"adapter": "whisper", "files": [pin]}
            source = root / "clips.jsonl"
            args = SimpleNamespace(component=model, name="wsmall", binary=binary, clips=source, environment="Test CPU")
            rows = []
            for i, (lang, text) in enumerate((("en", "turn left"), ("ko", "왼쪽"))):
                audio = root / (lang + ".pcm")
                audio.write_bytes(bytes([i]) * 8000)
                rows.append(
                    {"audio": audio.name, "pcm_sha256": manifest.digest(audio), "source": lang, "reference": text}
                )
            source.write_text("".join(json.dumps(r) + "\n" for r in rows))
            answers = {"en": "turn right", "ko": "왼쪽"}

            def probe(lang, _inputs):
                return [(answers[lang], 0.1)]

            def automatic(_binary, _model, lang, inputs, *, recognition, timeout_floor):
                self.assertEqual(recognition, "auto")
                self.assertEqual(timeout_floor, 0)
                return probe(lang, inputs)

            corpus = clips.summarize(clips.clips(source), probe)["corpus"]
            with (
                patch.dict(manifest.CATALOG, wsmall=spec),
                patch.object(clips, "native", side_effect=automatic),
                patch.object(reference, "SPEECH", corpus),
            ):
                result = reference.measure(args)
                self.assertEqual(result["benchmark"]["values"], [50, 0])
                self.assertEqual(result["benchmark"]["runtime_sha256"], runtime.verify_report(result))
                self.assertNotIn(answers["ko"], json.dumps(result, ensure_ascii=False))
                self.assertEqual(reference.repeat_status(result, reference.measure(args)), "verified")
                other = dict(result, runtime_sha256="a" * 64)
                self.assertEqual(reference.repeat_status(result, other), "setup_changed")
                other = dict(result, benchmark=dict(result["benchmark"], values=[0, 0]))
                self.assertEqual(reference.repeat_status(result, other), "score_changed")
                # An unchanged WER does not imply that the same words were recognized.
                answers["en"] = "turn back"
                repeat = reference.measure(args)
                self.assertEqual(result["benchmark"], repeat["benchmark"])
                self.assertNotEqual(result["scores"]["en"]["output_sha256"], repeat["scores"]["en"]["output_sha256"])
                self.assertEqual(result["scores"]["ko"]["output_sha256"], repeat["scores"]["ko"]["output_sha256"])
                self.assertEqual(reference.repeat_status(result, repeat), "output_changed")
                argv = ["wsmall", "folder", "--binary", "app", "--environment", "host", "--repeat"]
                for second, expected in ((result, 0), (repeat, 1)):
                    with (
                        patch.object(reference, "measure", side_effect=[result.copy(), second]),
                        patch("builtins.print") as output,
                    ):
                        self.assertEqual(reference.main(argv), expected)
                    saved = json.loads(output.call_args.args[0])
                    self.assertEqual("benchmark" in saved, expected == 0)
                    self.assertEqual(saved["repeat"]["status"], "verified" if expected == 0 else "output_changed")

                def replace_engine(*args, **kwargs):
                    engine.write_bytes(b"two")
                    return automatic(*args, **kwargs)

                with (
                    patch.object(clips, "native", side_effect=replace_engine),
                    self.assertRaisesRegex(manifest.Invalid, "Runtime changed"),
                ):
                    reference.measure(args)
                for invalid in ("", "왼쪽\ufffd"):
                    answers["ko"] = invalid
                    missing = reference.measure(args)
                    self.assertNotIn("benchmark", missing)
                    self.assertEqual(reference.repeat_status(result, missing), "incomplete")
                source.write_text("".join(json.dumps(r) + "\n" for r in reversed(rows)))
                with self.assertRaisesRegex(manifest.Invalid, "reference order"):
                    reference.measure(args)

    def test_fixed_english_repeats_only_the_ordered_english_clips(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = root / "app"
            binary.write_bytes(b"fixture")
            (root / "resources").mkdir()
            model = root / "model"
            model.mkdir()
            config = model / "config.json"
            config.write_bytes(b"{}")
            pin = {"path": config.name, "size": 2, "sha256": manifest.digest(config)}
            spec = {"adapter": "qwen_cpu", "files": [pin]}
            source = root / "clips.jsonl"
            rows = []
            for i, (lang, text) in enumerate((("en", "one"), ("en", "two"), ("ko", "셋"))):
                audio = root / f"{i}.pcm"
                audio.write_bytes(bytes([i]) * 3200)
                rows.append(
                    {"audio": audio.name, "pcm_sha256": manifest.digest(audio), "source": lang, "reference": text}
                )

            def write(cases):
                source.write_text("".join(json.dumps(r) + "\n" for r in cases))

            def corpus(cases):
                write(cases)
                return clips.corpus_digest(clips.clips(source))

            def response(*items):
                lines = [
                    json.dumps({"id": str(i), "elapsed_ms": 10, "results": [item]}) for i, item in enumerate(items)
                ]
                return SimpleNamespace(stdout="\n".join(lines))

            argv = [
                "qwen06cpu",
                str(model),
                "--binary",
                str(binary),
                "--environment",
                "host",
                "--clips",
                str(source),
                "--fixed-english",
                "--repeat",
            ]
            first, second = {"text": "left"}, {"text": "right"}
            good = response(first, second)
            with (
                patch.dict(manifest.CATALOG, qwen06cpu=spec),
                patch.object(reference, "SPEECH", corpus(rows)),
                patch.object(reference, "SPEECH_EN", corpus(rows[:2])),
            ):
                for cases, repeat, status in (
                    (rows, good, "verified"),
                    (rows[:2], good, "verified"),
                    (rows, response(second, first), "output_changed"),
                    (rows, response(first, {"text": ""}), "incomplete"),
                    (rows, response(first, dict(second, candidate_replacement_chars=1)), "incomplete"),
                ):
                    write(cases)
                    with patch("subprocess.run", side_effect=[good, repeat]) as run, patch("builtins.print") as output:
                        self.assertEqual(reference.main(argv), int(status != "verified"))
                    self.assertEqual(run.call_count, 2)
                    for call in run.call_args_list:
                        command = call.args[0]
                        self.assertEqual(command[command.index("--recognition") + 1], "en")
                        self.assertEqual(command[command.index("--target") + 1], "ko")
                        self.assertEqual(len(call.kwargs["input"].splitlines()), 2)
                        self.assertEqual(call.kwargs["timeout"], 180)
                    result = json.loads(output.call_args.args[0])
                    self.assertEqual(result["corpus"], reference.SPEECH_EN)
                    self.assertEqual(result["repeat"]["status"], status)
                    self.assertEqual(set(result["scores"]), {"en"})
                    self.assertEqual(set(result["repeat"]["scores"]), {"en"})
                    self.assertEqual(result["scores"]["en"]["output_sha256"], reference.digest(["left", "right"]))
                    if status == "verified":
                        self.assertEqual(result["benchmark"]["reference"], "speech-en-fixed-v1")
                        self.assertEqual(result["benchmark"]["values"], [100])
                        self.assertEqual(result["benchmark"]["totals"], [2])
                    else:
                        self.assertNotIn("benchmark", result)
                for invalid in (
                    rows[:1],
                    rows[1::-1],
                    [rows[0], rows[2], rows[1]],
                    [*rows[:2], dict(rows[2], split="holdout")],
                ):
                    write(invalid)
                    with patch("subprocess.run") as run, patch("builtins.print"):
                        self.assertEqual(reference.main(argv), 2)
                    run.assert_not_called()

    def test_failed_repeat_suppresses_the_first_score_and_private_worker_output(self):
        argv = ["wsmall", "model", "--binary", "app", "--environment", "host", "--clips", "clips", "--repeat"]
        for failure, message in (
            (subprocess.TimeoutExpired("private", 120, output="private"), "timed out after 120 seconds"),
            (subprocess.CalledProcessError(2, "private", stderr="private"), "exited with status 2"),
        ):
            with (
                self.subTest(message=message),
                patch.object(reference, "measure", side_effect=[{"benchmark": "private"}, failure]),
                patch("builtins.print") as output,
            ):
                self.assertEqual(reference.main(argv), 2)
            output.assert_called_once()
            self.assertIs(output.call_args.kwargs["file"], reference.sys.stderr)
            self.assertIn(message, output.call_args.args[0])
            self.assertNotIn("private", output.call_args.args[0])

    def test_fixed_english_is_asr_only(self):
        with patch.object(manifest, "model", return_value={"role": "mt"}), patch("builtins.print") as output:
            self.assertEqual(
                reference.main(["hy18q4", "mt.gguf", "--binary", "app", "--environment", "host", "--fixed-english"]),
                2,
            )
        self.assertIn("--fixed-english", str(output.call_args.args[0]))

    def test_translation_uses_opposite_target_and_counts_reviews_as_misses(self):
        fixtures = {
            "en": [{"text": "price", "expect": "가격", "reject": "추정"}],
            "ko": [{"text": "가격", "expect": "price"}],
        }

        def run(cmd, **kwargs):
            def value(flag):
                return cmd[cmd.index(flag) + 1]

            self.assertNotIn("CUETHREAD_EXPERIMENT_GATE", kwargs["env"])
            turn = json.loads(value("--eval-translate").read_text())
            en = value("--target") == "en"
            self.assertEqual(turn["text"], "가격" if en else "price")
            text = "price" if en else "가격"
            row = {
                "source_text": turn["text"],
                "target": value("--target"),
                "start_ms": 0,
                "end_ms": 3500,
                "target_text" if en else "korean": text,
                "error": None,
                "review": "uncertain" if en else None,
                "translation_ms": 11,
            }
            value("--out").write_text(json.dumps(row))
            return SimpleNamespace(returncode=0)

        with (
            patch.object(reference, "fixtures", return_value=fixtures),
            patch("subprocess.run", side_effect=run),
            patch.dict("os.environ", CUETHREAD_EXPERIMENT_GATE="test"),
        ):
            result, complete = reference.translation(Path("app"), "hy", {"path": "sample.gguf", "translator": "hy"})
            self.assertTrue(complete)
            self.assertEqual([result[k]["matches"] for k in ("en", "ko")], [1, 0])
            self.assertEqual(result["ko"]["reviews"], 1)
            self.assertEqual(result["ko"]["output_sha256"], reference.digest([["price", "uncertain"]]))
            self.assertFalse(reference.passed(fixtures["en"][0], {"target_text": "추정 가격", "status": "final"}))
