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
              folder=True, malformed=False, tiers=None, **profile):
        with tempfile.TemporaryDirectory() as root:
            exe = Path(root) / "Programs/CueThread/CueThread.exe"
            exe.parent.mkdir(parents=True)
            exe.write_text("""#!/bin/sh
echo "$1" >> called
case "$1" in
--check-window) echo "$MESSAGE" >&2; exit "$WINDOW";;
--model-report) echo "$REPORT"; exit "$MODEL";;
*) exit 77;;
esac
""")
            exe.chmod(0o700)
            row = dict(id="light", installed=True, slow=False, first_ms=1200, final_ms=400,
                       asr_ratio=0.23, suitability="measured_good", detail="private")
            row.update(profile)
            scan = dict(active=active, trial=trial, model_folder="private", clear_token="private",
                        model_folder_available=folder, profiles=[row, {"id": "secret"},
                                                                {"id": "wsmall_hy18q4"}])
            if tiers is not None:
                scan["tiers"] = tiers
            result = subprocess.run(
                ["pwsh", "-NoProfile", "-NonInteractive", "-Command",
                 "function Get-Process { }; & $env:CHECK_SCRIPT"],
                env={**os.environ, "CHECK_SCRIPT": str(SCRIPT), "LOCALAPPDATA": root, "POWERSHELL_TELEMETRY_OPTOUT": "1",
                     "POWERSHELL_UPDATECHECK": "Off", "WINDOW": str(window), "MODEL": str(model),
                     "REPORT": "broken" if malformed else json.dumps(scan), "MESSAGE": error},
                capture_output=True, text=True, timeout=20)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)["stage"], stage)
            for key in ("private", "secret", root):
                self.assertNotIn(key, result.stdout)
            self.assertEqual((exe.parent / "called").read_text().splitlines(),
                             ["--check-window"] + ([] if window else ["--model-report"]))
            return json.loads(result.stdout)

    def test_compared_whisper_is_distinct_from_an_eligible_trial(self):
        small = "wsmall_hy18q4"
        for tiers, expected in [(None, None), (["light", "secret"], False), ([small, "light"], True)]:
            data = self.probe("no_active_install", active="", tiers=tiers)["models"]
            row = next(p for p in data["profiles"] if p["id"] == small)
            self.assertIs(row["in_comparison"], expected)
            self.assertEqual(data["summary"]["trial"], "")

    def test_failure_stage_and_privacy(self):
        self.probe("check_webview2", window=1, error="WebView2 private")
        self.probe("window_failed", window=1)
        self.probe("model_scan_failed", model=2)
        self.probe("model_scan_failed", malformed=True)
        self.probe("model_folder_unavailable", folder=False)
        self.probe("no_active_install", active="")
        self.probe("trial_available", active="", trial="wsmall_hy18q4")

    def test_old_and_current_measurements(self):
        self.probe("previous_model_test_failed", failed=True, slow=True)
        self.probe("sample_translation_unverified", needs_review=True, limited=True)
        self.probe("sample_content_warning", content_warning=True, slow=False)
        self.probe("previous_sessions_delayed", usage_warning="recognition", suitability="possible_lag")
        self.probe("previous_model_test_slow", slow=True, first_ms=None)
        self.probe("previous_model_test_limited", limited=True, first_ms=3650)
        self.probe("needs_builtin_test", first_ms=None)
        self.probe("check_current_resources", suitability="possible_lag")
        self.probe("check_live_input_and_latency")
