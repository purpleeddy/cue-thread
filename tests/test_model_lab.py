"""End-to-end local lab tests with tiny stand-ins for all private CLI outputs."""

import hashlib
import io
import json
import os
import platform
import tempfile
import unittest
import wave
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import patch

from tools.model_lab import clips, manifest, pool, quick, reference, report, runtime, score
from tools.model_lab.__main__ import main


def write_lines(path, items):
    path.write_text("".join(json.dumps(x) + "\n" for x in items))


def caption(target, source_text, target_text, wall, final=False):
    fields = (
        {"english": source_text, "korean": target_text}
        if target == "ko"
        else {"source_text": source_text, "target_text": target_text}
    )
    return dict(
        event="caption",
        id="1",
        source="system",
        start_ms=100,
        end_ms=900,
        wall_ms=wall,
        visibility="ui_tick",
        final_input=final,
        status="final" if final else "partial",
        speaker={"id": "7"},
        **fields,
    )


def meeting_metadata(folder, target, recognition, asr, mt):
    wav = str(folder.parent / "audio.wav")
    return {
        "event": "metadata",
        "evaluator": "macos-aarch64",
        "source_path": wav,
        "source_probe": {"format": {"filename": wav}},
        "model_start": "cold_process",
        "measurement": "production_path_paced",
        "sample_rate": 16000,
        "channels": 1,
        "sample_format": "s16le",
        "stop_at_eof": True,
        "speed": 1,
        "clip_start_ms": 0,
        "requested_duration_ms": None,
        "microphone_track": None,
        "microphone_looped": False,
        "speaker_labels_enabled": False,
        "speaker_timeline_enabled": False,
        "speaker_vad_requested": False,
        "audio_wake_experiment": "event",
        "asr_cadence_experiment": None,
        "speaker_experiment": None,
        "preview_experiment": None,
        "translation_experiment": None,
        "target": target,
        "recognition": recognition,
        "bilingual": recognition == "auto",
        "asr": "Whisper",
        "translation": "Hy-MT3",
        "policy": "baseline",
        "translator": "hy",
        "evaluation_qwen_model": str(asr),
        "evaluation_hy_model": str(mt),
    }


def meeting_summary(meta, samples, rows):
    padding = (16 - samples % 16) % 16
    audio = {
        "overwritten_unconsumed_samples": 0,
        "unavailable_reads": 0,
        "unavailable_requested_samples": 0,
        "produced_samples": samples + padding,
        "consumed_samples": samples + padding,
    }
    return {
        "audio": audio,
        "audio_samples": samples,
        "padding_samples": padding,
        "completed": True,
        "asr_drained": True,
        "caption_count": rows,
        "caption_dropped": 0,
        "pending_speakers": 0,
        "pending_translations": 0,
        "asr_error": False,
        "decode_error": None,
        "stop_timed_out": False,
        "speaker_notice": "",
        "recognition": meta["recognition"],
        "policy": meta["policy"],
        "translator": meta["translator"],
        "target": meta["target"],
    }


class LabTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.path = self.root / "private-manifest.json"
        self.out = self.root / "run"
        self.binary = self.root / "private-app"
        self.binary.write_bytes(b"test")
        folder = self.root / "resources"
        (folder / "runtime").mkdir(parents=True)
        ext = {"Darwin": "dylib", "Windows": "dll", "Linux": "so"}[platform.system()]
        self.server = folder / ("llama-server.exe" if ext == "dll" else "llama-server")
        self.server.touch()
        (folder / "runtime" / f"ct_whisper.{ext}").touch()
        for lib in ("sherpa-onnx-c-api", "onnxruntime"):
            (folder / "runtime" / f"{'' if ext == 'dll' else 'lib'}{lib}.{ext}").touch()
        if ext == "dll":
            (folder / "runtime" / "onnxruntime_providers_shared.dll").touch()
        self.audio = self.root / "private-recording.pcm"
        self.audio.write_bytes(b"\1\0" * 16000)
        self.turn = {"start_ms": 100, "end_ms": 900, "text": "Never share 15", "speaker": "Alice", "critical": True}
        self.case = {
            "id": "private-id",
            "group": "private-recording",
            "condition": "quiet",
            "target": "ko",
            "split": "development",
            "audio": self.audio.name,
            "pcm_sha256": manifest.digest(self.audio),
            "turns": [self.turn],
            "checks": [
                ["share", "공유"],
                {"kind": "negation", "source": "never", "target": "않", "turn": 0},
                {"kind": "number", "source": "15", "target": "15"},
            ],
        }
        models = {}
        for name in ("a", "b", "x", "y"):
            file = self.root / ("private-" + name)
            if name in ("a", "b"):
                file.mkdir()
                file /= "model.bin"
                path = file.parent
            else:
                path = file = file.with_suffix(".gguf")
            file.write_bytes(name.encode())
            models[name] = {"path": path.name, "sha256": manifest.digest(file)}
        models["y"]["translator"] = "tri"
        self.data = {
            "models": models,
            "baseline": {"asr": "a", "mt": "x"},
            "candidates": {"combo": {"asr": "b", "mt": "y", "policy": "responsive"}},
            "cases": [self.case],
        }
        self.calls = []

    def prepare(self, stage="all"):
        self.path.write_text(json.dumps(self.data))
        return manifest.prepare(self.path, stage, "development")

    def pin_speaker(self):
        path = self.root / "speaker.onnx"
        path.write_bytes(b"test speaker")
        pin = {"path": path.name, "sha256": manifest.digest(path)}
        self.enterContext(patch.dict(manifest.CATALOG, speaker={"files": [pin]}))
        self.data["models"]["speaker"] = path.name

    def test_guard_all_splits_before_selection(self):
        other = dict(self.case, id="holdout", split="holdout")
        self.data["cases"].append(other)
        with self.assertRaisesRegex(manifest.Invalid, "PCM"):
            self.prepare()
        other.update(audio="unavailable.wav", pcm_sha256="0" * 64)
        with self.assertRaisesRegex(manifest.Invalid, "split"):
            self.prepare()
        other["group"] = "unrelated"
        with self.assertRaisesRegex(manifest.Invalid, "split"):
            self.prepare()
        other["turns"] = []
        self.assertEqual(len(self.prepare()[2]), 1)
        self.assertEqual({manifest.group_split(str(i)) for i in range(80)}, set(manifest.SPLITS))

    def test_reference_offsets_cannot_hide_tokens_or_move_speaker_intervals(self):
        self.turn.update(source_start_ms=100, source_end_ms=900)
        self.prepare("meeting")
        for key in ("source_start_ms", "source_end_ms"):
            with self.subTest(key=key):
                self.turn[key] += 30000
                with self.assertRaisesRegex(manifest.Invalid, "clip-relative"):
                    self.prepare("meeting")
                self.turn[key] -= 30000

    def test_portable_asr_uses_the_complete_install_catalog(self):
        catalog = manifest.load(manifest.ROOT / "support" / "portable_catalog.json")["components"]
        local = self.data["models"]["a"]
        for name in ("qwen06cpu", "qwen17cpu"):
            with self.subTest(name=name):
                spec = manifest.model(name, local["path"], self.root)
                self.assertEqual(spec["role"], "asr")
                self.assertEqual(spec["files"], {f["path"]: f["sha256"] for f in catalog[name]["files"]})
                with self.assertRaisesRegex(manifest.Invalid, "catalog"):
                    manifest.model(name, local, self.root)

    def test_catalog_whisper_variants_share_one_pin_with_the_lab(self):
        names = {"wsmallq8", "wmediumq5", "turboq5"}
        self.assertEqual(manifest.WHISPER_VARIANTS.keys(), names)
        self.assertEqual(manifest.CATALOG.keys() & manifest.RESEARCH.keys(), names)
        for name in names:
            with self.subTest(name=name):
                entry = manifest.POOL["candidates"][name]
                self.assertEqual(entry, {"catalog": name, "path": f"assets/{name}"})
                component = manifest.CATALOG[name]
                (file,) = component["files"]
                model = manifest.RESEARCH[name]
                self.assertEqual((model["route"], model["adapter"]), ("asr", "whisper"))
                self.assertEqual(model["path"], entry["path"])
                self.assertEqual(manifest.asr_pins(model), {"model.bin": file["sha256"]})
                self.assertEqual(model["size"], file["size"])
                repo, filename = model["source"].rsplit("/", 1)
                url = f"https://huggingface.co/{repo}/resolve/{model['revision']}/{filename}"
                self.assertEqual(url, file["url"].removesuffix("?download=true"))
                for change in ({"catalog": "turbo"}, {"sha256": file["sha256"]}, {"route": "mt"}):
                    with self.assertRaises(manifest.Invalid):
                        manifest.research_candidate(name, dict(entry, **change))

    def test_whisper_catalog_must_match_the_release_variant_and_immutable_source(self):
        name = "wmediumq5"
        entry = manifest.POOL["candidates"][name]
        component = manifest.CATALOG[name]
        file = component["files"][0]
        for change in (
            {"checkpoint": "small"},
            {"adapter": "qwen_cpu"},
            {"info": dict(component["info"], precision="Q8_0")},
            {"files": [file, file]},
            {"files": [dict(file, path="other.bin")]},
            {"files": [dict(file, url=file["url"].replace("medium", "small"))]},
            {"files": [dict(file, url=file["url"].replace(manifest.RESEARCH[name]["revision"], "main"))]},
        ):
            with self.subTest(change=change), patch.dict(component, change), self.assertRaises(manifest.Invalid):
                manifest.research_candidate(name, entry)

    def test_staged_and_installed_whisper_use_only_catalog_bytes(self):
        name = "wmediumq5"
        entry = manifest.POOL["candidates"][name]
        folder = self.root / entry["path"]
        folder.mkdir(parents=True)
        weight = folder / "model.bin"
        weight.write_bytes(b"test")
        sha = manifest.digest(weight)
        file = manifest.CATALOG[name]["files"][0]
        self.enterContext(patch.dict(file, sha256=sha, size=4))
        self.enterContext(patch.dict(manifest.RESEARCH, {name: manifest.research_candidate(name, entry)}))
        pin = pool.verify(self.root, name)
        self.assertEqual(pin, {"path": entry["path"], "sha256": sha})
        self.data["candidates"] = {"medium": {"asr": name}}
        for spec in (pin["path"], pin, {"path": pin["path"], "files": {"model.bin": sha}}):
            self.data["models"][name] = spec
            self.assertEqual(self.prepare("asr")[1][name]["files"], {"model.bin": sha})
        for change in (
            {"sha256": "0" * 64},
            {"files": {"model.bin": sha}},
            {"translator": "tri"},
            {"lab_adapter": "cohere2nano"},
        ):
            with self.assertRaisesRegex(manifest.Invalid, "catalog"):
                manifest.model(name, dict(pin, **change), self.root)

        source = self.root / "clips.jsonl"
        write_lines(source, [dict(self.case, source="en", reference="hello")])
        argv = [name, str(source), "--binary", str(self.binary)]
        with (
            patch.object(clips, "native", return_value=[("hello", 0.1)]) as native,
            patch.object(reference, "SPEECH_EN", clips.corpus_digest(clips.clips(source))),
            patch("builtins.print") as output,
        ):
            for args in (["--root", str(self.root)], ["--component", str(folder)]):
                self.assertEqual(clips.main(argv + args), 0)
                self.assertEqual(native.call_args.args[1], folder)
            args = [name, str(folder), "--binary", str(self.binary), "--clips", str(source), "--environment", "CPU"]
            self.assertEqual(reference.main([*args, "--fixed-english", "--repeat"]), 0)
            result = json.loads(output.call_args.args[0])
            self.assertFalse(result["release"])
            self.assertEqual(result["benchmark"]["artifact_sha256"], reference.artifact_digest(manifest.CATALOG[name]))
        (folder / "extra.bin").touch()
        with self.assertRaisesRegex(manifest.Invalid, "unpinned"):
            pool.verify(self.root, name)
        (folder / "extra.bin").unlink()
        weight.write_bytes(b"fake")
        with self.assertRaisesRegex(manifest.Invalid, "SHA-256"):
            pool.verify(self.root, name)

    def test_translator_overrides_require_registered_weights_and_cannot_fall_back_to_hy(self):
        for name, adapter in (("gaonf16", "gaon"), ("hy18i1iq2", "hyi1")):
            pin = dict(self.data["models"]["x"], translator=adapter)
            with self.subTest(adapter=adapter):
                with self.assertRaisesRegex(manifest.Invalid, "registered checkpoint"):
                    manifest.model("unknown", pin, self.root)
                with self.assertRaisesRegex(manifest.Invalid, "pin mismatch"):
                    manifest.model(name, pin, self.root)
                with patch.dict(manifest.RESEARCH[name], sha256=pin["sha256"]):
                    self.assertEqual(manifest.model(name, pin, self.root)["translator"], adapter)
                    with self.assertRaisesRegex(manifest.Invalid, "research route"):
                        manifest.model("alias", dict(pin, translator="hy"), self.root)

    def test_pins_and_axis_deduplication(self):
        self.data["candidates"]["speech"] = {"asr": "b"}
        self.data["candidates"]["policy"] = {"policy": "conservative"}
        plans, _, _ = self.prepare()
        self.assertEqual([p["stage"] for p in plans], ["asr", "mt", "meeting", "meeting", "meeting"])
        self.assertEqual(plans[0]["candidate"], "speech")
        self.assertEqual(plans[-1]["axes"], ["asr", "mt", "policy"])
        new = self.root / "pins.json"
        new.write_text(json.dumps({"y": self.data["models"].pop("y")}))
        self.path.write_text(json.dumps(self.data))
        _, models, _ = manifest.prepare(self.path, "mt", "development", new)
        self.assertEqual(models["y"]["translator"], "tri")
        (self.root / "private-b/model.bin").write_bytes(b"wrong")
        with self.assertRaisesRegex(manifest.Invalid, "SHA-256"):
            self.prepare("asr")
        self.audio.write_bytes(b"\0\0")
        with self.assertRaisesRegex(manifest.Invalid, "PCM"):
            self.prepare("asr")

    def test_model_aliases_cannot_fake_an_axis_change(self):
        aliases = self.data["models"]
        aliases["b"] = aliases["a"]
        (self.root / "private-y.gguf").write_bytes(b"x")
        aliases["y"] = dict(aliases["x"], path="private-y.gguf")
        for stage in ("asr", "mt"):
            with self.assertRaisesRegex(manifest.Invalid, "same checkpoint"):
                self.prepare(stage)

    def fake_cli(self, args, **kwargs):
        self.assertNotIn("CUETHREAD_EXPERIMENT_SPEAKER", kwargs["env"])
        self.assertNotEqual(kwargs["env"]["CUETHREAD_MODEL_HOME"], "private-home")

        def opt(flag):
            return args[args.index(flag) + 1] if flag in args else None

        target = opt("--target")
        self.calls.append((args[1], opt("--qwen-model"), opt("--hy-model"), opt("--policy")))
        self.assertEqual(opt("--translator"), "tri" if opt("--hy-model") == self.root / "private-y.gguf" else None)
        if args[1] == "--probe-asr":
            request = json.loads(kwargs["input"])
            self.assertEqual(Path(request["pcm"]).read_bytes(), self.audio.read_bytes())
            self.assertNotIn("terms", request)
            data = {"id": "clip", "results": [self.turn], "elapsed_ms": 150}
            return type("Process", (), {"stdout": json.dumps(data).encode(), "returncode": 0})
        out = opt("--out")
        if args[1] == "--eval-translate":
            item = json.loads(args[2].read_bytes())
            self.assertEqual(set(item), {"start_ms", "end_ms", "text"})
            write_lines(
                out,
                [
                    {
                        "start_ms": 100,
                        "end_ms": 900,
                        "korean": "15를 공유하지 않음",
                        "input": {"source_sha256": hashlib.sha256(item["text"].encode()).hexdigest()},
                        "review": None,
                        "error": None,
                        "translation_ms": 140,
                    }
                ],
            )
        else:
            self.assertIn("--stop-at-eof", args)
            with wave.open(str(args[2])) as wav:
                self.assertEqual(wav.readframes(16000), self.audio.read_bytes())
            out.mkdir()
            meta = meeting_metadata(out, target, opt("--recognition"), opt("--qwen-model"), opt("--hy-model"))
            meta.update(policy=opt("--policy") or "baseline", speaker_labels_enabled="speaker" in self.data["models"])
            if opt("--translator") == "tri":
                meta.update(translator="tri", translation="Tri-1.8B-Translation")
            source = self.turn["text"]
            final = caption(target, source, "15를 공유하지 않음", 1300, True)
            events = [
                meta,
                caption(target, source, "50", 500),
                {
                    "event": "asr_decode",
                    "source": "system",
                    "trailing_quiet_ms": 200,
                    "source_end_ms": 900,
                    "decode_us": 50000,
                },
                caption(target, source, "50", 1000, True),
                final,
                dict(final, wall_ms=1600),
            ]
            write_lines(out / "events.jsonl", events)
            write_lines(out / "captions.jsonl", [final])
            summary = meeting_summary(meta, 16000, 1)
            (out / "summary.json").write_text(json.dumps(summary))
        return type("Process", (), {"returncode": 0})

    def run_lab(self, *extra):
        self.path.write_text(json.dumps(self.data))
        with (
            patch.dict(os.environ, CUETHREAD_MODEL_HOME="private-home", CUETHREAD_EXPERIMENT_SPEAKER="1"),
            patch("subprocess.run", side_effect=self.fake_cli),
            redirect_stdout(io.StringIO()),
        ):
            return main(["run", str(self.path), "--binary", str(self.binary), "--out", str(self.out), *extra])

    def run_quick(self, *extra, code=0):
        self.path.write_text(json.dumps(self.data))
        with (
            patch.dict(os.environ, CUETHREAD_MODEL_HOME="private-home", CUETHREAD_EXPERIMENT_SPEAKER="1"),
            patch("subprocess.run", side_effect=self.fake_cli),
            redirect_stdout(io.StringIO()) as output,
            redirect_stderr(io.StringIO()) as events,
        ):
            self.assertEqual(quick.main([str(self.path), *extra]), code, events.getvalue())
        for secret in ("private-", "Alice", "Never", "공유", str(self.root)):
            self.assertNotIn(secret, output.getvalue() + events.getvalue())
        self.assertFalse(self.out.exists())
        if code:
            self.assertEqual(output.getvalue(), "")
            return None
        return json.loads(output.getvalue())

    def test_quick_screen_reuses_baseline_and_never_writes_a_qualification_report(self):
        self.data["candidates"]["speech"] = {"asr": "b"}
        preview = self.run_quick("--stage", "meeting")
        self.assertEqual(self.calls, [])
        self.assertEqual((preview["processes"], preview["full_processes"], preview["paced_seconds"]), (3, 8, 3))
        result = self.run_quick("--stage", "meeting", "--binary", str(self.binary), "--case", "1", "--case", "1")
        self.assertEqual(len(self.calls), 3)
        self.assertEqual(result["mode"], "development_screen")
        self.assertNotIn("scorecards", result)
        self.assertEqual(set(result["results"]), {"baseline", "combo", "speech"})
        for row in result["results"].values():
            self.assertEqual(row["counts"]["verified_replays"], 1)
            self.assertEqual(row["latency_ms"]["first_target"]["p50_ms"], 400)

    def test_quick_screen_isolates_changed_stage_and_skips_unselected_weights(self):
        self.data["candidates"]["unused"] = {"asr": "unavailable"}
        for stage, command in [("asr", "--probe-asr"), ("mt", "--eval-translate")]:
            self.calls.clear()
            result = self.run_quick("--binary", str(self.binary), "--candidate", "combo", "--stage", stage)
            self.assertEqual([a[0] for a in self.calls], [command, command])
            self.assertEqual(result["paced_seconds"], 0)
            self.assertNotIn("latency_ms", result["results"]["baseline"])

    def test_quick_screen_preserves_each_direction_condition_and_recognition_mode(self):
        base = {"source": "en", "target": "ko", "condition": "meeting", "recognition": "auto", "samples": 100}
        cases = [
            base,
            dict(base, samples=50),
            dict(base, samples=50),
            dict(base, recognition="en"),
            dict(base, condition="noisy"),
            dict(base, source="ko", target="en"),
        ]
        self.assertEqual(quick.select(cases, None, False), [2, 4, 5, 6])
        self.assertEqual(quick.select(cases, None, True), list(range(1, 7)))
        self.assertEqual(quick.select(cases, [6, 1, 6], False), [6, 1])

    def test_quick_screen_rejects_unknown_cases_and_failed_trials(self):
        self.run_quick("--stage", "asr", "--row-times", "--binary", str(self.binary), code=2)
        for flag, value in [("--case", "0"), ("--case", "2"), ("--candidate", "missing")]:
            self.run_quick("--binary", str(self.binary), flag, value, code=2)
        self.assertFalse(self.calls)
        with patch("tools.model_lab.__main__.trial", return_value=({"counts": {"trial_errors": 1}, "checks": {}}, [])):
            self.run_quick("--binary", str(self.binary), code=2)
        self.case["split"] = "holdout"
        self.run_quick("--binary", str(self.binary), code=2)
        self.assertFalse(self.calls)

    def test_abba_cli_timing_and_redaction(self):
        self.assertEqual(self.run_lab(), 0)
        self.assertEqual(len(self.calls), 12)
        for i in range(0, 12, 4):
            a, b, c, d = self.calls[i : i + 4]
            self.assertEqual((a, b), (d, c))
            self.assertNotEqual(a, b)
        self.assertEqual([x[-1] for x in self.calls[-4:]], [None, "responsive", "responsive", None])
        self.assertEqual({p.name for p in self.out.iterdir()}, {"report.json", "report.md"})
        for path in self.out.iterdir():
            for secret in ("private-", "Alice", "Never", "공유", str(self.root)):
                self.assertNotIn(secret, path.read_text())
        a, m, live = manifest.load(self.out / "report.json")["scorecards"]
        self.assertEqual(a["candidate"]["rates"]["asr_rtf"], 0.15)
        self.assertEqual(m["candidate"]["latency_ms"]["translation"]["p95_ms"], 140)
        card = live["candidate"]
        self.assertEqual(card["counts"]["verified_replays"], 2)
        self.assertNotIn("uncontrolled_experiments", card["counts"])
        self.assertEqual(card["checks"]["negation/speaker"], {"hits": 2, "total": 2})
        self.assertEqual(card["latency_ms"]["first_target"]["p50_ms"], 400)
        self.assertEqual(card["latency_ms"]["stable_from_voice"]["p95_ms"], 600)
        self.assertEqual(card["counts"]["target_revised_ms"], 1600)
        self.assertEqual(card["counts"]["target_revisions"], 2)
        self.assertEqual(live["paired"]["median_deltas_ms"]["first_target"]["p50_ms"], 0)
        self.assertEqual(live["paired"]["matching_source_pairs"], 2)
        self.assertIn("insufficient_reviews", live["eligibility"]["blockers"])
        self.assertIn("missing_speaker_model", live["eligibility"]["blockers"])
        for isolated in (a, m):
            self.assertNotIn("missing_speaker_model", isolated["eligibility"]["blockers"])

    def test_runner_requires_only_the_engines_in_the_selected_stage(self):
        self.server.unlink()
        self.assertEqual(self.run_lab("--stage", "meeting"), 2)
        self.assertFalse(self.out.exists())
        self.assertFalse(self.calls)
        self.assertEqual(self.run_lab("--stage", "asr"), 0)

    def test_adaptive_is_a_meeting_only_policy(self):
        self.data["candidates"] = {"pressure": {"policy": "adaptive"}}
        self.assertEqual(self.run_lab(), 0)
        recorded = manifest.load(self.out / "report.json")
        self.assertEqual(runtime.verify_report(recorded), runtime.fingerprint(runtime.snapshot(self.binary)))
        self.assertEqual([x[-1] for x in self.calls], [None, "adaptive", "adaptive", None])
        self.assertEqual({c[0] for c in self.calls}, {"--eval-meeting"})

    def test_blind_reviews_deduplicate_and_bind_report(self):
        self.assertEqual(self.run_lab("--blind", "--stage", "meeting", "--cycles", "2"), 0)
        tasks = manifest.load(self.out / "blind.json")
        self.assertEqual(len(tasks), 1)
        self.assertNotIn("candidate", tasks[0])
        side = manifest.load(self.out / "private-key.json")["items"][tasks[0]["id"]]["candidate"]
        tasks[0].update(winner=side, left_critical=side == "left", right_critical=side == "right")
        ratings = self.root / "ratings.json"
        ratings.write_text(json.dumps(tasks))
        reviewed = self.root / "reviewed"
        self.assertEqual(main(["review", str(self.out), "--ratings", str(ratings), "--out", str(reviewed)]), 0)
        card = manifest.load(reviewed / "report.json")["scorecards"][0]
        self.assertEqual(card["direction_review"]["wins"], 1)
        self.assertIn("new_critical_errors", card["eligibility"]["blockers"])
        tasks[0]["left"][0]["target"] = "modified"
        ratings.write_text(json.dumps(tasks))
        with self.assertRaisesRegex(manifest.Invalid, "side assignment"):
            report.review(self.out, ratings)
        (self.out / "report.json").write_text("{}")
        with self.assertRaises(manifest.Invalid):
            report.review(self.out, ratings)

    def test_blind_distinct_output_pairs_do_not_inflate_reference_quotas(self):
        data, _ = self.held_out_card()
        plans, _, cases = self.prepare("meeting")
        case = cases[0]
        plan = plans[0]
        row = dict(self.turn, source_text=self.turn["text"], target_text="공유하지 않음")
        blind = {}
        report.add_blind(blind, case, plan, [[row], [row]])
        variant = dict(case, condition="noise", turns=[dict(self.turn, text="  NEVER  share 15 ")])
        report.add_blind(blind, variant, plan, [[row], [row]])
        self.assertEqual(len(blind), 1)
        report.add_blind(blind, variant, plan, [[row], [dict(row, target_text="공유")]])
        self.assertEqual(len(blind), 2)
        export = self.root / "blind-export"
        export.mkdir()
        report.write(export, data, blind)
        tasks = manifest.load(export / "blind.json")
        key = manifest.load(export / "private-key.json")
        for task in tasks:
            side = key["items"][task["id"]]["candidate"]
            other = "right" if side == "left" else "left"
            failed = task[side][0]["target"] == "공유"
            task.update(winner=other if failed else "tie", left_critical=False, right_critical=False)
            task[side + "_critical"] = failed
        ratings = self.root / "ratings.json"
        ratings.write_text(json.dumps(tasks[::-1]))
        reviewed = report.review(export, ratings)
        report.screen(reviewed)
        card = reviewed["scorecards"][0]
        stats = card["direction_review"]
        self.assertEqual((stats["comparisons"], stats["reviewed"], stats["critical"]), (2, 1, 1))
        self.assertEqual((stats["ties"], stats["losses"], stats["new_critical_errors"]), (1, 1, 1))
        self.assertIn("blind_review_regression", card["eligibility"]["blockers"])
        self.assertIn("new_critical_errors", card["eligibility"]["blockers"])
        self.assertNotIn("semantics_unassessed", card["eligibility"]["blockers"])
        key.pop("sampling")
        (export / "private-key.json").write_text(json.dumps(key))
        with self.assertRaisesRegex(manifest.Invalid, "fresh blind export"):
            report.review(export, ratings)

    def test_blind_includes_changed_output_on_reverse_pair(self):
        original = self.fake_cli

        def changed(args, **kwargs):
            result = original(args, **kwargs)
            if len(self.calls) == 3:
                path = args[args.index("--out") + 1]
                write_lines(path, [dict(row, korean="15를 공유") for row in score.lines(path)])
            return result

        self.fake_cli = changed
        self.assertEqual(self.run_lab("--stage", "mt", "--blind", "--cycles", "2"), 0)
        tasks = manifest.load(self.out / "blind.json")
        keys = manifest.load(self.out / "private-key.json")
        self.assertEqual(len(tasks), 2)
        self.assertEqual(
            {task[keys["items"][task["id"]]["candidate"]][0]["target"] for task in tasks},
            {"15를 공유하지 않음", "15를 공유"},
        )

    def test_reverse_direction_cer_and_passthrough(self):
        self.turn["text"] = "예정 없음"
        self.case.update(target="en", checks=[])
        self.assertEqual(self.run_lab("--stage", "meeting"), 0)
        card = manifest.load(self.out / "report.json")["scorecards"][0]
        self.assertEqual(card["direction"], "ko-en")
        self.assertEqual(card["candidate"]["counts"]["cer_units"], 8)
        self.assertEqual(card["candidate"]["latency_ms"]["first_target"]["p95_ms"], 400)
        case = self.prepare("asr")[2][0]
        result, _ = score.asr(case, {"id": "clip", "elapsed_ms": 1, "results": [dict(self.turn, text="예정있음")]})
        self.assertEqual(result["counts"]["cer_edits"], 1)
        case["source"] = "en"
        case["turns"] = [dict(self.turn, text="Same")]
        item = {
            "start_ms": 100,
            "end_ms": 900,
            "target": "en",
            "source_text": "Same",
            "target_text": "Same",
            "error": None,
            "review": None,
            "translation_ms": 2,
        }
        result, _ = score.mt(case, [item])
        self.assertEqual(result["counts"]["exact_passthrough"], 1)
        result, _ = score.mt(case, [dict(item, target_text=None, error="failure")])
        self.assertEqual(result["counts"]["untranslated"], 1)
        self.assertEqual(result["counts"]["translation_errors"], 1)

    def test_wrong_row_and_wrong_speaker_are_distinct(self):
        case = self.prepare()[2][0]
        case["turns"] = [dict(self.turn, end_ms=500), dict(self.turn, start_ms=500, speaker="Bob", text="other")]
        case["checks"] = [{"kind": "term", "source": "share", "target": "공유", "speaker": "Alice"}]
        row = {
            "start_ms": 100,
            "end_ms": 500,
            "status": "final",
            "source_text": "share",
            "target_text": "other",
            "speaker": {"id": "7"},
        }
        other = dict(row, start_ms=500, end_ms=900, source_text="other", target_text="공유", speaker={"id": "8"})
        checks = score.language_scores(case, "meeting", [row, other], score.Counter())
        self.assertTrue(checks["term/source_text/0"] and checks["term/target_text/0"])
        self.assertFalse(checks["term/aligned/0"])
        other["source_text"] = "share"
        checks = score.language_scores(case, "meeting", [row, other], score.Counter())
        self.assertTrue(checks["term/aligned/0"])
        self.assertFalse(checks["term/speaker/0"])
        row["target_text"] = "공유"
        checks = score.language_scores(case, "meeting", [row, other], score.Counter())
        self.assertTrue(checks["term/speaker/0"])

    def test_missing_timing_drain_rejected_drafts_and_drops(self):
        original = self.fake_cli

        def altered(args, **kwargs):
            response = original(args, **kwargs)
            out = args[args.index("--out") + 1]
            events = list(score.lines(out / "events.jsonl"))
            events[2]["trailing_quiet_ms"] = None
            events.insert(2, {"event": "caption_removed", "id": "1", "wall_ms": 600, "withdrawn": True})
            for event in events[4:]:
                event["visibility"] = "drain"
            write_lines(out / "events.jsonl", events)
            path = out / "summary.json"
            path.write_text(json.dumps(dict(manifest.load(path), caption_dropped=1)))
            return response

        self.fake_cli = altered
        self.assertEqual(self.run_lab("--stage", "meeting"), 0)
        live = manifest.load(self.out / "report.json")["scorecards"][0]
        for metric in ("first_source", "first_target", "stable_from_voice"):
            latency = live["candidate"]["latency_ms"][metric]
            self.assertEqual(latency["missing"], 2)
            self.assertIsNone(latency["p95_ms"])
        self.assertEqual(live["candidate"]["counts"]["withdrawn"], 2)
        self.assertIn("dropped", live["eligibility"]["blockers"])

    def test_failed_child_keeps_pairs_and_suppresses_diagnostics(self):
        def broken(*args, **kwargs):
            raise OSError("Sensitive path or transcript")

        self.fake_cli = broken
        self.assertEqual(self.run_lab("--stage", "asr"), 1)
        output = self.out / "report.json"
        self.assertNotIn("Sensitive", output.read_text())
        card = manifest.load(output)["scorecards"][0]
        self.assertEqual(card["candidate"]["counts"]["process_failed"], 2)
        self.assertIn("trial_errors", card["eligibility"]["blockers"])
        self.assertFalse(card["eligibility"]["ready_for_manual_review"])
        self.assertIsNone(card["paired"]["check_losses"])

    def test_bad_output_fails_only_its_trial(self):
        original = self.fake_cli

        def malformed(args, **kwargs):
            response = original(args, **kwargs)
            if len(self.calls) % 4 != 1:
                return response
            if args[1] == "--probe-asr":
                response.stdout = json.dumps(dict(json.loads(response.stdout), elapsed_ms=-1)).encode()
            elif args[1] == "--eval-translate":
                path = args[args.index("--out") + 1]
                write_lines(path, [dict(row, translation_ms="bad") for row in score.lines(path)])
            else:
                path = args[args.index("--out") + 1] / "events.jsonl"
                events = list(score.lines(path))
                events[0]["translator"] = "wrong"
                write_lines(path, events)
            return response

        self.fake_cli = malformed
        self.assertEqual(self.run_lab("--blind"), 1)
        # The reverse pair succeeded in both MT and meeting, the first pair failed.
        tasks = manifest.load(self.out / "blind.json")
        self.assertEqual(len(tasks), 2)
        self.assertTrue(all(t["left"] and t["right"] for t in tasks))
        for card in manifest.load(self.out / "report.json")["scorecards"]:
            self.assertEqual(card["baseline"]["counts"]["invalid_output"], 1)
            self.assertNotIn("trial_errors", card["candidate"]["counts"])
            self.assertIn("invalid_baseline", card["eligibility"]["blockers"])

    def replay(self, *, metadata=None, retained=None, speaker="7", adapter="whisper", translator="hy", extra=()):
        plans, models, cases = self.prepare("meeting")
        case, arm = cases[0], plans[0]["arms"][0]
        asr, mt = models[arm["asr"]], models[arm["mt"]]
        asr["adapter"], mt["translator"] = adapter, translator
        meta = meeting_metadata(self.root, case["target"], case["recognition"], asr["path"], mt["path"])
        meta.update(speaker_labels_enabled="speaker" in models, translator=translator)
        meta.update(metadata or {})
        final = dict(caption("ko", self.turn["text"], "15를 공유하지 않음", 1300, True), speaker=speaker)
        decode = {
            "event": "asr_decode",
            "source": "system",
            "source_end_ms": 900,
            "trailing_quiet_ms": 200,
            "decode_us": 50000,
        }
        write_lines(self.root / "events.jsonl", [meta, decode, final, *extra])
        write_lines(self.root / "captions.jsonl", [dict(final, **(retained or {}))])
        (self.root / "summary.json").write_text(json.dumps(meeting_summary(meta, case["samples"], 1)))
        return score.meeting(case, self.root, models, arm)[0]

    def test_replay_checks_wav_processing_and_actual_engines(self):
        for field, wrong in (
            ("source_path", "/different.wav"),
            ("source_probe", {"format": {"filename": "/different.wav"}}),
            ("sample_rate", 8000),
            ("sample_format", "f32le"),
            ("channels", 2),
            ("bilingual", True),
            ("microphone_looped", True),
            ("requested_duration_ms", 1000),
            ("model_start", "warm"),
            ("asr", "Qwen3-ASR"),
            ("translation", "Gaon-1.7B-v2-Translate"),
        ):
            with self.subTest(field=field), self.assertRaisesRegex(manifest.Invalid, "Replay profile"):
                self.replay(metadata={field: wrong})
        for adapter, name, os_name in (
            ("whisper", "Whisper", "linux"),
            ("qwen_cpu", "Qwen3-ASR", "windows"),
            ("qwen_cpu", "Qwen3-ASR CPU", "macos"),
            ("qwen_mlx", "Qwen3-ASR", "macos"),
            ("qwen", "Qwen3-ASR CPU", "macos"),
            ("nemotron", "Nemotron 3.5", "macos"),
            ("cohere2nano", "Cohere Transcribe 2.0 Nano", "macos"),
        ):
            with self.subTest(adapter=adapter, system=os_name):
                meta = {"evaluator": manifest.EVALUATORS[os_name], "asr": name}
                self.assertEqual(self.replay(adapter=adapter, metadata=meta)["counts"]["verified_replays"], 1)
        with self.assertRaisesRegex(manifest.Invalid, "Replay profile"):
            self.replay(adapter="qwen_cpu", metadata={"asr": "Qwen3-ASR"})
        gaon = self.replay(translator="gaon", metadata={"translation": "Gaon-1.7B-v2-Translate"})
        self.assertEqual(gaon["counts"]["verified_replays"], 1)
        pin = self.data["models"]["x"]["sha256"]
        info = {"translation": "Hy-MT3-i1", "translation_sha256": pin, "translation_verify_ms": 31}
        repaired = self.replay(translator="hyi1", metadata=info)
        self.assertEqual(repaired["counts"]["verified_replays"], 1)
        self.assertEqual(repaired["samples"]["translation_verify"], [31])
        with self.assertRaisesRegex(manifest.Invalid, "checkpoint"):
            self.replay(translator="hyi1", metadata=dict(info, translation_sha256="0" * 64))

    def test_replay_accepts_only_native_final_millisecond_padding(self):
        self.audio.write_bytes(b"\1\0" * 16001)
        self.case["pcm_sha256"] = manifest.digest(self.audio)
        counts = self.replay()["counts"]
        self.assertEqual((counts["incomplete_audio"], counts["audio_samples"]), (0, 16001))
        plans, models, cases = self.prepare("meeting")
        path = self.root / "summary.json"
        original = path.read_text()
        for field in ("padding_samples", "audio_samples", "produced_samples", "consumed_samples"):
            with self.subTest(field=field):
                summary = json.loads(original)
                (summary if field in summary else summary["audio"])[field] -= 1
                path.write_text(json.dumps(summary))
                measured, _ = score.meeting(cases[0], self.root, models, plans[0]["arms"][0])
                self.assertEqual(measured["counts"]["incomplete_audio"], 1)

    def test_replay_experiments_stay_diagnostic(self):
        legacy = self.replay(
            adapter="cohere2nano",
            metadata={
                "asr": "Cohere Transcribe 2.0 Nano",
                "evaluator": None,
                "asr_cadence_experiment": "cohere_steady",
            },
        )
        self.assertNotIn("verified_replays", legacy["counts"])
        self.assertEqual(legacy["counts"]["uncontrolled_experiments"], 1)
        for field, value in (
            ("asr_cadence_experiment", "slow"),
            ("gate_experiment", "custom"),
            ("translation_experiment", "context_baseline"),
            ("audio_wake_experiment", "poll"),
            ("speaker_timeline_enabled", True),
            ("speaker_vad_requested", True),
            ("speaker_labels_enabled", True),
        ):
            with self.subTest(field=field):
                measured = self.replay(metadata={field: value})
                self.assertEqual(measured["counts"]["uncontrolled_experiments"], 1)
                self.assertEqual(measured["samples"]["first_source"], [1200])

    def test_retained_rows_match_latest_event_including_corrected_onsets_and_evictions(self):
        for field, wrong in (
            ("start_ms", 600),
            ("source_start_ms", 600),
            ("source", "microphone"),
            ("speaker", "8"),
            ("status", "pending"),
            ("final_input", False),
        ):
            with self.subTest(field=field), self.assertRaises(manifest.Invalid):
                self.replay(retained={field: wrong})
        corrected = dict(caption("ko", self.turn["text"], "15를 공유하지 않음", 1500, True), start_ms=300, speaker="7")
        removed = {"event": "caption_removed", "id": "1", "withdrawn": False, "wall_ms": 1600}
        result = self.replay(retained={"start_ms": 300}, extra=[corrected, removed])
        self.assertEqual(result["samples"]["first_source"], [1000])
        self.assertEqual(result["samples"]["stable_from_voice"], [600])
        with self.assertRaisesRegex(manifest.Invalid, "event journal"):
            self.replay(extra=[dict(removed, withdrawn=True)])

    def test_pinned_speaker_needs_enabled_detector_and_output_even_without_references(self):
        self.pin_speaker()
        self.turn.pop("speaker")
        self.assertEqual(self.replay(speaker=None)["counts"]["missing_speaker_labels"], 1)
        disabled = self.replay(metadata={"speaker_labels_enabled": False})
        self.assertEqual(disabled["counts"]["speaker_failures"], 1)
        for failure in ("speaker_failures", "missing_speaker_labels"):
            self.assertNotIn(failure, self.replay()["counts"])

    def test_native_timings_differ_from_offline_batches(self):
        case = self.prepare("mt")[2][0]
        item = dict(self.turn, source_text=self.turn["text"], korean="공유\ufffd", error=None, review=None)
        for wait in (None, 0.5):
            row = dict(item, translation_ms=wait)
            result, _ = score.mt(case, [row])
            self.assertEqual(result["samples"]["translation"], [wait])
            self.assertEqual(result["counts"]["replacement_chars"], 1)
            with self.assertRaisesRegex(manifest.Invalid, "timing"):
                score.mt(case, [row], native=True)

    def test_native_mt_binds_exact_prompt_even_with_identical_turn_times(self):
        case = self.prepare("mt")[2][0]
        case["turns"] = [dict(self.turn, text=t) for t in ("공유 15", "공유  15")]
        rows = [
            {
                "start_ms": 100,
                "end_ms": 900,
                "korean": "공유",
                "review": None,
                "error": None,
                "translation_ms": 10,
                "input": {"source_sha256": hashlib.sha256(t["text"].encode()).hexdigest()},
            }
            for t in case["turns"]
        ]
        score.mt(case, rows, native=True)
        for changed in (rows[::-1], [dict(rows[0], input={}), rows[1]], [dict(rows[0], source_text="other"), rows[1]]):
            with self.assertRaisesRegex(manifest.Invalid, "Unpaired"):
                score.mt(case, changed, native=True)

    def test_i1_reports_the_verified_quantization_and_one_setup_cost(self):
        case = self.prepare("mt")[2][0]
        case["turns"] = [self.turn, self.turn]
        sha = manifest.RESEARCH["hy18i1q3"]["sha256"]
        model = {"translator": "hyi1", "files": {"model.gguf": sha}}
        row = dict(self.turn, source_text=self.turn["text"], korean="공유", error=None, review=None, translation_ms=5)
        verified = dict(row, translator="hyi1", translation_sha256=sha, translation_verify_ms=17)
        result, _ = score.mt(case, [verified, verified], native=True, model=model)
        self.assertEqual(result["samples"], {"translation": [5, 5], "translation_verify": [17]})
        for bad in (
            row,
            dict(verified, translator="hy"),
            dict(verified, translation_verify_ms=True),
            dict(verified, translation_verify_ms=18),
            dict(verified, translation_sha256=manifest.RESEARCH["hy18i1iq2"]["sha256"]),
        ):
            with self.assertRaises(manifest.Invalid):
                score.mt(case, [verified, bad], native=True, model=model)
        with self.assertRaisesRegex(manifest.Invalid, "adapter"):
            score.mt(case, [verified, verified], native=True, model={"translator": "hy"})

    def test_sustained_pair_excludes_incomplete_captions(self):
        case = {"samples": 30 * 60 * 16000}
        counts = {"rows": 2, "backlog_trials": 1, "timed_endpoint_trials": 1, "reference_turns": 2, "covered_turns": 2}
        complete = {"counts": counts}
        self.assertTrue(report.sustained_pair(case, [complete, complete]))
        without_reference = {"counts": {"rows": 1, "backlog_trials": 1}}
        self.assertFalse(report.sustained_pair(case, [complete, without_reference]))
        for failure in ("uncertain", "missing_reference_turns", "unreferenced_trials"):
            other = {"counts": {**complete["counts"], failure: 1}}
            self.assertFalse(report.sustained_pair(case, [complete, other]))

    def held_out_card(self):
        self.pin_speaker()
        self.assertEqual(self.run_lab("--stage", "meeting", "--blind"), 0)
        data = manifest.load(self.out / "report.json")
        card = data["scorecards"][0]
        card["direction_review"] = {
            "reviewed": 300,
            "critical": 100,
            "comparisons": 300,
            "wins": 150,
            "losses": 150,
            "ties": 0,
            "new_critical_errors": 0,
        }
        card["candidate"]["counts"].update(backlog_trials=2)
        card["sustained_recordings"] = 3
        data["split"] = "holdout"
        return data, card

    def test_corrupt_speaker_pin_rejected_before_meeting_only(self):
        self.pin_speaker()
        (self.root / "speaker.onnx").write_bytes(b"wrong")
        self.assertNotIn("speaker", self.prepare("asr")[1])
        with self.assertRaisesRegex(manifest.Invalid, "SHA-256"):
            self.prepare("meeting")

    def test_equal_der_with_no_speaker_evidence_blocks_review(self):
        original = self.fake_cli

        def unlabeled(args, **kwargs):
            response = original(args, **kwargs)
            for name in ("captions.jsonl", "events.jsonl"):
                path = args[args.index("--out") + 1] / name
                write_lines(path, [dict(row, speaker=None) if "speaker" in row else row for row in score.lines(path)])
            return response

        self.fake_cli = unlabeled
        data, card = self.held_out_card()
        report.screen(data)
        for side in ("baseline", "candidate"):
            self.assertEqual(card[side]["rates"]["der"], 1)
        self.assertEqual(card["eligibility"]["blockers"], ["missing_speaker_labels", "invalid_baseline"])
        for value in (" ", None, False):
            with self.assertRaisesRegex(manifest.Invalid, "speaker"):
                score.speaker_id({"speaker": {"id": value}})

    def test_speaker_failures_block_labeled_or_pinned_meetings(self):
        self.pin_speaker()
        original = self.fake_cli

        def failed(args, **kwargs):
            response = original(args, **kwargs)
            out = args[args.index("--out") + 1]
            if "--policy" in args:
                path = out / "summary.json"
                path.write_text(json.dumps(dict(manifest.load(path), speaker_notice="failed")))
            else:
                path = out / "events.jsonl"
                write_lines(path, [*score.lines(path), {"event": "error", "component": "speaker"}])
            return response

        self.fake_cli = failed
        for labeled, pinned in ((True, True), (False, True), (True, False), (False, False)):
            self.out = self.root / f"run-{labeled}-{pinned}"
            if labeled:
                self.turn["speaker"] = "Alice"
            else:
                self.turn.pop("speaker")
            if not pinned:
                self.data["models"].pop("speaker", None)
            self.assertEqual(self.run_lab("--stage", "meeting"), 0)
            card = manifest.load(self.out / "report.json")["scorecards"][0]
            self.assertEqual(card["candidate"]["counts"]["speaker_notices"], 2)
            for blocker in ("speaker_failures", "invalid_baseline"):
                self.assertEqual(blocker in card["eligibility"]["blockers"], labeled or pinned)

    def test_sustained_recordings_count_groups_per_experiment_and_direction(self):
        self.data["candidates"]["other"] = {"policy": "adaptive"}
        case = self.prepare("meeting")[2][0]
        long = dict(case, samples=1800 * 16000)
        reverse = dict(long, source="ko", target="en", recognition="ko")
        cases = [
            long,
            dict(long, condition="noise"),
            dict(long, group="second"),
            dict(long, group="third"),
            dict(long, group="incomplete"),
            dict(long, group="missing", condition="noise", turns=[]),
            reverse,
            dict(reverse, group="short", samples=1800 * 16000 - 1),
            dict(reverse, group="failed"),
        ]

        incomplete = set()

        def trial(binary, stage, item, models, arm, env, folder):
            counts = {
                "rows": 1,
                "backlog_trials": int(arm["policy"] != "adaptive"),
                "timed_endpoint_trials": 1,
                "reference_turns": len(item["turns"]),
                "covered_turns": len(item["turns"]),
            }
            if item["group"] == "failed":
                counts["incomplete_audio"] = 1
            if item["group"] == "incomplete" and arm["policy"] not in incomplete:
                incomplete.add(arm["policy"])
                counts["timed_endpoint_trials"] = 0
            return {"counts": counts, "samples": {}, "checks": {}}, []

        with patch.object(manifest, "cases_for", return_value=cases), patch("tools.model_lab.__main__.trial", trial):
            self.assertEqual(self.run_lab("--stage", "meeting", "--cycles", "2"), 0)
        cards = manifest.load(self.out / "report.json")["scorecards"]
        self.assertEqual(len(cards), 6)
        for card in cards:
            expected = 0 if card["experiment"] == "other" else 3 if card["direction"] == "en-ko" else 1
            self.assertEqual(card["sustained_recordings"], expected)
            self.assertEqual("insufficient_sustained_recordings" in card["eligibility"]["blockers"], expected < 3)
        for path in self.out.iterdir():
            self.assertNotIn("private-recording", path.read_text())

    def test_blind_losses_alone_block_manual_review(self):
        data, card = self.held_out_card()
        card["direction_review"].update(wins=0, losses=300)
        report.screen(data)
        self.assertEqual(
            card["eligibility"], {"blockers": ["blind_review_regression"], "ready_for_manual_review": False}
        )

    def test_missing_reference_turns_gate_independently_of_word_error(self):
        data, card = self.held_out_card()
        case = self.prepare("meeting")[2][0]
        case["turns"] = [
            {"text": "Never share", "start_ms": 100, "end_ms": 400},
            {"text": "15", "start_ms": 600, "end_ms": 900},
        ]
        row = {
            "source_text": "Never share 15",
            "target_text": "15를 공유하지 않음",
            "status": "final",
            "start_ms": 100,
            "end_ms": 400,
            "speaker": None,
        }
        sample = score.result(case, "meeting", [row], score.Counter(), {})
        measured = report.pooled({}, [sample])
        self.assertEqual(measured["rates"]["wer"], 0)
        self.assertEqual(measured["counts"]["missing_reference_turns"], 1)
        card["candidate"]["rates"]["turn_coverage"] = measured["rates"]["turn_coverage"]
        report.screen(data)
        self.assertEqual(card["eligibility"]["blockers"], ["missing_reference_turns", "turn_coverage_regression"])
        card["baseline"]["rates"]["turn_coverage"] = 0.5
        report.screen(data)
        self.assertEqual(card["eligibility"]["blockers"], ["missing_reference_turns"])

    def test_no_checks_or_reviews_never_read_as_passed(self):
        self.case["checks"] = []
        data, card = self.held_out_card()
        self.assertEqual(card["paired"]["check_comparisons"], 0)
        self.assertIsNone(card["paired"]["check_losses"])
        self.assertIsNone(card["paired"]["check_gains"])
        markdown = (self.out / "report.md").read_text()
        self.assertIn("No checks.", markdown)
        self.assertNotIn("Checks lost 0", markdown)
        report.screen(data)
        self.assertEqual(card["eligibility"]["blockers"], ["no_checks"])

    def test_missing_reviews_and_passthrough_cannot_qualify(self):
        data, card = self.held_out_card()
        reviews = card.pop("direction_review")
        report.screen(data)
        self.assertIn("semantics_unassessed", card["eligibility"]["blockers"])
        self.assertFalse(card["eligibility"]["ready_for_manual_review"])
        card["direction_review"] = reviews
        card["direction"] = "en-en"
        card["candidate"]["counts"].update(passthrough=2, exact_passthrough=2)
        report.screen(data)
        self.assertEqual(card["eligibility"]["blockers"], ["passthrough_only"])

    def test_screen_boundaries_and_no_promotion(self):
        data, card = self.held_out_card()
        latency = card["candidate"]["latency_ms"]
        for key, limit in (("first_source", 1500), ("first_target", 3599), ("stable_from_voice", 1599)):
            card["baseline"]["latency_ms"][key]["p95_ms"] = limit
            latency[key]["p95_ms"] = limit
        report.screen(data)
        self.assertEqual(card["eligibility"], {"blockers": [], "ready_for_manual_review": True})
        self.assertFalse(data["experiment_readiness"]["combo"]["ready_for_manual_review"])
        for key in report.TIMINGS:
            latency[key]["p95_ms"] += 1
        card["candidate"]["counts"]["backlog_increases"] = 1
        card["sustained_recordings"] = 2
        card["direction_review"].update(reviewed=299, critical=99)
        report.screen(data)
        issues = card["eligibility"]["blockers"]
        self.assertTrue(
            {
                "first_source",
                "first_target",
                "stable_from_voice",
                "backlog_increases",
                "insufficient_sustained_recordings",
                "insufficient_reviews",
                "insufficient_critical_reviews",
            }
            <= set(issues)
        )

    def test_nemotron_requires_four_pins_and_no_extra_onnx(self):
        root = self.root / "nemotron"
        root.mkdir()
        files = {}
        for name in manifest.NEMOTRON:
            (root / name).write_bytes(name.encode())
            files[name] = manifest.digest(root / name)
        self.data["models"]["b"] = {"path": "nemotron", "files": files}
        self.assertEqual(self.prepare("asr")[1]["b"]["role"], "asr")
        (root / "extra.onnx").touch()
        with self.assertRaisesRegex(manifest.Invalid, "unpinned"):
            self.prepare("asr")
        (root / "extra.onnx").unlink()
        files.pop("joiner.int8.onnx")
        with self.assertRaisesRegex(manifest.Invalid, "incomplete"):
            self.prepare("asr")

    def test_drift_uses_actual_five_minute_endpoints(self):
        plans, models, cases = self.prepare("meeting")
        case = cases[0]
        arm = plans[0]["arms"][0]
        case["samples"] = 16000 * 600
        folder = self.root / "journal"
        folder.mkdir()
        meta = meeting_metadata(folder, "ko", "en", models[arm["asr"]]["path"], models[arm["mt"]]["path"])
        first = caption("ko", "share", "공유", 500, True)
        late = dict(first, id="2", start_ms=500000, end_ms=501000, wall_ms=501200)
        write_lines(
            folder / "events.jsonl",
            [
                meta,
                first,
                {"event": "health", "wall_ms": 1000, "pending_translations": 0},
                late,
                {"event": "health", "wall_ms": 502000, "pending_translations": 2},
            ],
        )
        write_lines(folder / "captions.jsonl", [first, late])
        summary = meeting_summary(meta, case["samples"], 2)
        (folder / "summary.json").write_text(json.dumps(summary))
        result, _ = score.meeting(case, folder, models, arm)
        self.assertEqual(result["samples"]["first_target_drift_p95"], [800])
        self.assertEqual(result["counts"]["backlog_increases"], 1)

    def test_sustained_replay_needs_timed_speech_in_both_windows(self):
        plans, models, cases = self.prepare("meeting")
        case, arm = cases[0], plans[0]["arms"][0]
        case["samples"] = 16000 * 1800
        first = caption("ko", self.turn["text"], "15를 공유하지 않음", 1300, True)
        late = dict(first, id="2", start_ms=1700000, end_ms=1700900, wall_ms=1701300)
        meta = meeting_metadata(self.root, "ko", "en", models[arm["asr"]]["path"], models[arm["mt"]]["path"])
        for end, tail, expected in ((False, 200, False), (True, None, False), (True, 200, True)):
            rows = [first, late] if end else [first]
            case["turns"] = [
                {"start_ms": r["start_ms"], "end_ms": r["end_ms"], "text": self.turn["text"]} for r in rows
            ]
            case["checks"] = []
            events = [meta, {"event": "health", "wall_ms": 0, "pending_translations": 0}]
            for row in rows:
                events.append(
                    {
                        "event": "asr_decode",
                        "source": "system",
                        "source_end_ms": row["end_ms"],
                        "trailing_quiet_ms": tail if row is late else 200,
                        "decode_us": 1000,
                    }
                )
                events.append(row)
            events.append({"event": "health", "wall_ms": 1750000, "pending_translations": 0})
            write_lines(self.root / "events.jsonl", events)
            write_lines(self.root / "captions.jsonl", rows)
            summary = meeting_summary(meta, case["samples"], len(rows))
            (self.root / "summary.json").write_text(json.dumps(summary))
            measured, _ = score.meeting(case, self.root, models, arm)
            self.assertEqual(measured["counts"]["backlog_trials"], 1)
            self.assertEqual(report.sustained_pair(case, [measured, measured]), expected)

    def test_research_pool_exports_relative_verified_pins_and_restricts_english(self):
        pin = self.data["models"]["b"]
        with patch.dict(manifest.RESEARCH["tinyen"], pin), patch("builtins.print"):
            self.assertEqual(pool.main(["--root", str(self.root), "--export", "pins.json", "tinyen"]), 0)
            exported = self.root / "pins.json"
            self.assertEqual(manifest.load(exported), {"tinyen": pin})
            self.assertNotIn(str(self.root), exported.read_text())
            self.data["candidates"] = {"small": {"asr": "tinyen"}}
            self.path.write_text(json.dumps(self.data))
            plans, _, _ = manifest.prepare(self.path, "asr", "development", exported)
            self.assertEqual(plans[0]["arms"][1]["asr"], "tinyen")
            # A manual alias for the same model must have the same restrictions.
            self.data["candidates"]["small"]["asr"] = "b"
            for source, recognition in (("ko", "ko"), ("en", "auto"), ("ko", "en")):
                self.case.update(source=source, recognition=recognition)
                with self.assertRaisesRegex(manifest.Invalid, "English-only"):
                    self.prepare("asr")
            (self.root / pin["path"] / "model.bin").write_bytes(b"wrong")
            with self.assertRaisesRegex(manifest.Invalid, "SHA-256"):
                pool.verify(self.root, "tinyen")

    def test_research_pin_must_identify_the_loaded_weight(self):
        pin = self.data["models"]["b"]
        files = {"model.bin": pin["sha256"], "unused.bin": manifest.RESEARCH["tinyen"]["sha256"]}
        for name in ("tinyen", "alias"):
            with self.assertRaisesRegex(manifest.Invalid, "active ASR"):
                manifest.model(name, {"path": pin["path"], "files": files}, self.root)
        files = manifest.asr_pins(manifest.RESEARCH["nemotron160"])
        files["tokens.txt"] = "0" * 64
        with self.assertRaisesRegex(manifest.Invalid, "active ASR"):
            manifest.model("alias", {"path": pin["path"], "files": files}, self.root)

    def test_disabled_or_offline_weights_never_become_native_pins(self):
        for name in ("hymt2_125", "hymt2_2"):
            with self.assertRaisesRegex(manifest.Invalid, "gguf_init"):
                pool.verify(self.root, name)
        for name in ("hymt2_125", "hymt2_2", "opus_en_ko", "opus_ko_en", "m2m100"):
            entry = dict(self.data["models"]["x"], sha256=manifest.RESEARCH[name]["sha256"])
            with self.assertRaisesRegex(manifest.Invalid, "unsupported research route"):
                manifest.model("alias", entry, self.root)
        with patch.object(pool, "verify", return_value=None), patch("builtins.print"):
            self.assertEqual(pool.main(["--root", str(self.root), "--export", "bad.json", "m2m100"]), 2)
            self.assertFalse((self.root / "bad.json").exists())

    def test_han_only_rows_are_counted_on_model_outputs_without_exporting_text(self):
        case = {"turns": [], "checks": [], "source": "ko", "target": "en"}
        pairs = [
            ("嗯。.", "Mm-hmm."),
            ("哎", "嗯。"),
            ("오늘 大韓民國", "Team 李"),
            ("15%", "…"),
            ("좋습니다.", "Okay."),
        ]
        rows = [{"source_text": a, "target_text": b, "status": "final"} for a, b in pairs]
        for stage in ("asr", "mt", "meeting"):
            sample = score.result(case, stage, rows, score.Counter(), {})
            self.assertEqual(sample["counts"].get("source_han_only_rows"), None if stage == "mt" else 2)
            self.assertEqual(sample["counts"].get("target_han_only_rows"), None if stage == "asr" else 1)
            self.assertEqual(sample["counts"]["final"], len(pairs))
            self.assertNotIn("嗯", json.dumps(sample, ensure_ascii=False))

    def test_raw_replacement_characters_gate_both_asr_passes_before_normalization(self):
        original = self.fake_cli

        def corrupted(args, **kwargs):
            response = original(args, **kwargs)
            if (self.root / "private-b") in args:
                output = json.loads(response.stdout)
                output["results"][0].update(
                    text=self.turn["text"] + "\ufffd", replacement_chars=3, candidate_replacement_chars=2
                )
                response.stdout = json.dumps(output).encode()
            return response

        self.fake_cli = corrupted
        self.assertEqual(self.run_lab("--stage", "asr"), 0)
        card = manifest.load(self.out / "report.json")["scorecards"][0]
        self.assertEqual(card["candidate"]["rates"]["wer"], 0)
        for key, count in (("replacement_chars", 6), ("candidate_replacement_chars", 4)):
            self.assertEqual(card["candidate"]["counts"][key], count)
            self.assertIn(key, card["eligibility"]["blockers"])
            self.assertIn(key, (self.out / "report.md").read_text())
        case = self.prepare("asr")[2][0]
        legacy = dict(self.turn, text="\ufffd", candidate="\ufffd\ufffd")
        result, _ = score.asr(case, {"id": "clip", "elapsed_ms": 1, "results": [legacy]})
        self.assertEqual(result["counts"]["replacement_chars"], 1)
        self.assertEqual(result["counts"]["candidate_replacement_chars"], 2)
        with self.assertRaisesRegex(manifest.Invalid, "replacement"):
            score.asr(case, {"id": "clip", "elapsed_ms": 1, "results": [dict(legacy, replacement_chars=-1)]})
