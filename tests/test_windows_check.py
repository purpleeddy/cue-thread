"""Exercise the Windows diagnostic without a Windows install or private model data."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "support" / "Check-CueThread.ps1"


@unittest.skipUnless(os.name == "posix" and shutil.which("pwsh"), "requires pwsh and POSIX mock")
class DiagnosticTests(unittest.TestCase):
    def probe(self, stage, *, active="light", window=0, model=0, error="", trial="",
              folder=True, malformed=False, tiers=None, recommended="", available=None, alternative="",
              memory_saver="", options="", arguments="", context=None, report=None,
              running=False, exe_name="CueThread.exe", linked=False, **profile):
        with tempfile.TemporaryDirectory() as root:
            exe = Path(root) / "Programs/CueThread" / exe_name
            exe.parent.mkdir(parents=True)
            exe.write_text("""#!/bin/sh
echo "$*" >> called
case "$1" in
--check-window) echo "$MESSAGE" >&2; exit "$WINDOW";;
--model-report) echo "$REPORT"; exit "$MODEL";;
*) exit 77;;
esac
""")
            exe.chmod(0o700)
            if linked:
                exe.symlink_to(exe.rename(exe.with_name("Other.exe")))
            row = dict(id="light", installed=True, slow=False, first_ms=1200, final_ms=400,
                       asr_ratio=0.23, suitability="measured_good", detail="private",
                       error="private", failure_message="private", transcript="private", path=root)
            row.update(profile)
            scan = dict(active=active, trial=trial, recommended=recommended, alternative=alternative,
                        available_memory=available, memory_saver=memory_saver,
                        model_folder="private", clear_token="private",
                        model_folder_available=folder, profiles=[row, {"id": "secret"},
                            {"id": "wsmall_hy18q4"}, {"id": "wsmall_hy18q8"}, {"id": "turbo_hy18q4"}])
            if tiers is not None:
                scan["tiers"] = tiers
            if context is not None:
                scan["context"] = context
            scan.update(report or {})
            result = subprocess.run(
                ["pwsh", "-NoProfile", "-NonInteractive", "-Command",
                 ("function Get-Process { 1 }; " if running else "function Get-Process { }; ")
                 + "& $env:CHECK_SCRIPT " + options],
                env={**os.environ, "CHECK_SCRIPT": str(SCRIPT), "LOCALAPPDATA": root, "POWERSHELL_TELEMETRY_OPTOUT": "1",
                     "POWERSHELL_UPDATECHECK": "Off", "WINDOW": str(window), "MODEL": str(model),
                     "REPORT": "broken" if malformed else json.dumps(scan), "MESSAGE": error},
                capture_output=True, text=True, timeout=20)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotIn(root, result.stderr)
            self.assertNotIn("private", result.stderr)
            self.assertEqual(json.loads(result.stdout)["stage"], stage)
            for key in ("private", "secret", root):
                self.assertNotIn(key, result.stdout)
            called = exe.parent / "called"
            if stage in ("exe_unavailable", "app_running"):
                self.assertFalse(called.exists())
                self.assertEqual(result.stderr, "")
            else:
                self.assertEqual(called.read_text().splitlines(),
                                 ["--check-window"] + ([] if window else ["--model-report" + arguments]))
            return json.loads(result.stdout)

    def test_preflight_redacts_paths_and_skips_both_probes(self):
        for stage, settings in [
            ("exe_unavailable", dict(exe_name="Other.exe")),
            ("exe_unavailable", dict(exe_name="Other.exe",
                                     options='-Exe "$env:LOCALAPPDATA/Programs/CueThread/Other.exe"')),
            ("exe_unavailable", dict(options='-Exe "$env:LOCALAPPDATA/private [missing]/CueThread.exe"')),
            ("exe_unavailable", dict(linked=True)),
            ("app_running", dict(running=True)),
        ]:
            with self.subTest(stage=stage, settings=settings):
                data = self.probe(stage, **settings)
                self.assertEqual(data["window"], {"status": "skipped"})
                self.assertEqual(data["models"], {"status": "skipped"})
                self.assertNotIn("failure_stage", data)

    def test_route_requires_the_requested_record_in_the_model_report(self):
        for options, target, mode in (("-Target EN", "en", "auto"), ("-Recognition Auto", "ko", "auto"),
                                      ("-Target en -Recognition ko", "en", "ko")):
            context = dict(target=target, recognition=mode, transcript="private")
            result = self.probe("check_live_input_and_latency", options=options, context=context,
                                arguments=f" --target {target} --recognition {mode}")
            self.assertEqual(result["models"]["route"], {"target": target, "recognition": mode, "inputs": None})
        for context in (None, {"target": "ko", "recognition": "private"}):
            data = self.probe("language_options_unavailable", context=context, options="-Target en",
                              arguments=" --target en --recognition auto", failed=True)
            self.assertNotIn("profiles", data["models"])

    def test_input_scope_and_speaker_setting_are_independent_of_installation(self):
        for count, options, arguments in [
            (1, "-Inputs 1", " --inputs 1"),
            (2, "-Target ko -Recognition en -Inputs 2", " --target ko --recognition en --inputs 2"),
        ]:
            context = dict(target="ko", recognition="en", inputs=count, speaker=False, transcript="private")
            data = self.probe("previous_sessions_delayed", options=options, arguments=arguments,
                              context=context, report=dict(speaker=True, speaker_enabled=False),
                              usage_warning="translation", sample_scope="single_input")["models"]
            self.assertEqual(data["route"], dict(target="ko", recognition="en", inputs=count))
            self.assertIs(data["summary"]["speaker"], True)
            self.assertIs(data["summary"]["speaker_enabled"], False)
            self.assertEqual(data["profiles"][0]["sample_scope"], "single_input")

    def test_cpu_features_are_diagnostic_only_and_accept_boolean_flags(self):
        flags = dict(avx=True, avx2=False, fma=False, f16c="private", bmi2=1, sse42=False, note="secret")
        for value in (flags, None, ["private"]):
            data = self.probe("check_live_input_and_latency", report=dict(x64=value))["models"]
            if value is flags:
                self.assertEqual(data["x64"], {"avx": True, "avx2": False, "fma": False, "sse42": False})
            else:
                self.assertNotIn("x64", data)
        failed = self.probe("previous_model_test_failed", failed=True, failure_stage="translation_load",
                            failure_code="timeout", report=dict(x64=dict(avx="false", sse42=0, bmi2=False, f16c=True)))
        self.assertEqual(failed["models"]["x64"], {"bmi2": False, "f16c": True})
        self.assertEqual((failed["failure_stage"], failed["failure_code"]), ("translation_load", "timeout"))

    def test_mismatched_or_unconfirmed_scope_stops_before_diagnosis(self):
        for count in (None, 1, "2", ["private"], {"error": "private"}):
            context = dict(target="ko", recognition="auto")
            if count is not None:
                context["inputs"] = count
            data = self.probe("input_count_unavailable", context=context, options="-Target ko -Inputs 2",
                              arguments=" --target ko --recognition auto --inputs 2", failed=True)
            self.assertNotIn("profiles", data["models"])
            self.assertNotIn("summary", data["models"])
            self.assertEqual(data["failure_stage"], "model_scan")
        self.probe("language_options_unavailable", context=dict(target="ko", recognition="en", inputs=2),
                   options="-Target ko -Inputs 2", arguments=" --target ko --recognition auto --inputs 2")
        self.probe("input_count_unavailable", options="-Inputs 1", arguments=" --inputs 1")
        self.probe("model_scan_failed", options="-Inputs 2", arguments=" --inputs 2", model=2)

    def test_saved_translator_is_diagnosed_instead_of_the_installed_default(self):
        base, saved = "wsmall_hy18q4", "wsmall_hy18q8"
        rows = [dict(id=base, installed=True, failed=True, failure_stage="translation_load", failure_code="timeout"),
                dict(id=saved, installed=True, usage_warning="translation")]
        report = dict(assessed=saved, profiles=rows)
        data = self.probe("previous_sessions_delayed", active=base, report=report)
        self.assertEqual(data["models"]["summary"]["active"], base)
        self.assertEqual(data["models"]["summary"]["assessed"], saved)
        self.assertIn(saved, [p["id"] for p in data["models"]["profiles"]])
        self.assertNotIn("failure_stage", data)
        rows[1].update(test_deferred=True, usage_warning=None, failure_stage="resources",
                       failure_code="insufficient_headroom")
        data = self.probe("check_current_resources", active=base, report=report)
        self.assertEqual((data["failure_stage"], data["failure_code"]), ("resources", "insufficient_headroom"))
        for invalid in ("private", ["private"], {"error": "private"}, ""):
            self.probe("model_scan_failed", report=dict(assessed=invalid))

    def test_inventory_error_hides_job_and_legacy_reports_still_use_active(self):
        for job in (dict(stage="error", message="private"), dict(stage="error", id="", message="private")):
            data = self.probe("model_scan_failed", active="", trial="wsmall_hy18q4", report=dict(job=job))
            self.assertNotIn("profiles", data["models"])
            self.assertNotIn("summary", data["models"])
            self.assertEqual((data["failure_stage"], data["failure_code"]), ("model_scan", "unknown"))
        old = self.probe("previous_model_test_slow", slow=True,
                         report=dict(job=dict(stage="error", id="light", message="private")))["models"]
        self.assertIsNone(old["summary"]["assessed"])
        self.assertIsNone(old["summary"]["speaker_enabled"])
        self.assertIsNone(old["route"]["inputs"])

    def test_compared_whisper_is_distinct_from_an_eligible_trial(self):
        small = "wsmall_hy18q4"
        for tiers, expected in [(None, None), (["light", "secret"], False), ([small, "light"], True)]:
            data = self.probe("no_active_install", active="", tiers=tiers, memory_saver=small if expected else "")["models"]
            self.assertEqual(data["summary"]["memory_saver"], small if expected else "")
            row = next(p for p in data["profiles"] if p["id"] == small)
            self.assertIs(row["in_comparison"], expected)
            self.assertEqual(data["summary"]["trial"], "")

    def test_compact_comparison_excludes_impossible_test(self):
        tiers = ["wsmall_hy18q4", "wsmall_hy18q8", "turbo_hy18q4"]
        data = self.probe("no_active_install", active="", tiers=tiers, test_first=True, test_blocked=True)["models"]
        self.assertEqual([p["id"] for p in data["profiles"] if p["in_comparison"]], tiers)
        self.assertIs(next(p for p in data["profiles"] if p["id"] == "light")["test_blocked"], True)

    def test_system_choice_and_memory_warning_are_independent(self):
        for memory in (2, 10):
            data = self.probe("no_active_install", active="", recommended="light",
                              available=memory << 30, memory_bytes=7 << 30, test_first=False)["models"]
            self.assertEqual(data["summary"]["recommended"], "light")
            self.assertEqual(data["summary"]["available_memory"], memory << 30)
            light = next(p for p in data["profiles"] if p["id"] == "light")
            self.assertEqual(light["memory_bytes"], 7 << 30)
            self.assertIs(light["test_first"], False)

    def test_an_alternative_does_not_override_the_active_diagnosis(self):
        data = self.probe("sample_content_warning", content_warning=True, content_issue="recognition",
                          alternative="turbo_hy18q4", test_deferred=False)["models"]
        self.assertEqual(data["summary"]["alternative"], "turbo_hy18q4")
        self.assertIn("turbo_hy18q4", [p["id"] for p in data["profiles"]])
        light = next(p for p in data["profiles"] if p["id"] == "light")
        self.assertEqual(light["content_issue"], "recognition")
        self.assertIs(light["test_deferred"], False)

    def test_failure_stage_and_privacy(self):
        for stage, cause, code, options in [
            ("check_webview2", "window_startup", "webview2", dict(window=1, error="WebView2 private")),
            ("window_failed", "window_startup", "unknown", dict(window=1, error="private")),
            ("model_scan_failed", "model_scan", "unknown", dict(model=2)),
            ("model_scan_failed", "model_scan", "unknown", dict(malformed=True)),
            ("model_folder_unavailable", "verification", "file_access", dict(folder=False)),
        ]:
            data = self.probe(stage, **options)
            self.assertEqual((data["failure_stage"], data["failure_code"]), (cause, code))
        self.probe("no_active_install", active="")
        self.probe("trial_available", active="", trial="wsmall_hy18q4")

    def test_active_failure_categories_are_allowlisted(self):
        for cause, code in [
            ("verification", "integrity"),
            ("runtime_startup", "recognition_unavailable"),
            ("recognition_load", "timeout"),
            ("recognition_inference", "no_transcript"),
            ("translation_load", "unknown"),
            ("translation_inference", "timeout"),
            ("private", "secret"),
            (["private"], {"error": "secret"}),
        ]:
            data = self.probe("previous_model_test_failed", failed=True, failure_stage=cause,
                              failure_code=code, recommended="wsmall_hy18q4")
            expected = ("unknown", "unknown") if not isinstance(cause, str) or cause == "private" else (cause, code)
            row = next(p for p in data["models"]["profiles"] if p["id"] == "light")
            for item in (data, row):
                self.assertEqual((item["failure_stage"], item["failure_code"]), expected)
        data = self.probe("model_files_changed", expired=True, failed=True,
                          failure_stage="translation_load", failure_code="timeout")
        self.assertEqual((data["failure_stage"], data["failure_code"]), ("verification", "files_changed"))

    def test_insufficient_headroom_is_not_a_failed_measurement(self):
        for flag, code in [("test_deferred", "insufficient_headroom"), ("test_blocked", "insufficient_memory")]:
            data = self.probe("check_current_resources", slow=None, failed=False, failure_stage="resources",
                              failure_code=code, **{flag: True})
            self.assertEqual((data["failure_stage"], data["failure_code"]), ("resources", code))
            self.assertIs(data["models"]["profiles"][0]["failed"], False)
        data = self.probe("trial_available", active="", trial="wsmall_hy18q4",
                          failed=True, failure_stage="translation_load", failure_code="timeout")
        self.assertNotIn("failure_stage", data)

    def test_old_and_current_measurements(self):
        self.probe("model_files_changed", expired=True, slow=True, content_warning=True)
        old = self.probe("previous_model_test_failed", failed=True, slow=True)
        self.assertNotIn("failure_stage", old)
        self.probe("sample_translation_unverified", needs_review=True, limited=True)
        self.probe("sample_content_warning", content_warning=True, slow=False)
        self.probe("previous_sessions_delayed", usage_warning="recognition", suitability="possible_lag")
        self.probe("previous_model_test_slow", slow=True, first_ms=None)
        self.probe("previous_model_test_limited", limited=True, first_ms=3650)
        self.probe("needs_builtin_test", first_ms=None)
        self.probe("check_current_resources", suitability="possible_lag")
        self.probe("check_live_input_and_latency")
