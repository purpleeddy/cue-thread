"""Run the PowerShell measurement kit against a tiny offline stand-in for the GUI executable."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "support" / "Measure-CueThread.ps1"
KEYS = ("wsmall", "wsmallq8", "wmediumq5", "turboq5")
MT = "hy18q4"
FILES = {k: "model.bin" for k in KEYS} | {MT: "Hy-MT3-1.8B-Q4_K_M.gguf"}
MOCK = r'''#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path
args = sys.argv[1:]
base = Path(os.environ["LOCALAPPDATA"])
store = Path(os.environ["CUETHREAD_MODEL_HOME"])
source = Path(os.environ["SOURCE_STORE"])
assert os.environ["CUETHREAD_SPEAKER_HOME"] == str(store / "NoSpeaker")
assert store == source or (store.parent == base and store.name.startswith("CueThread-Measure"))
with open(base / "called", "a") as log:
    print(json.dumps([store.name, *args]), file=log)
options = json.loads(os.environ["CASE"])
keys = ["wsmall","wsmallq8","wmediumq5","turboq5"]
def weight(k):
    return store / "components" / k / ("model.bin" if k in keys else "Hy-MT3-1.8B-Q4_K_M.gguf")
def row(k):
    installed = all(weight(i).is_file() and not (store / (i + ".invalid")).exists() for i in [k,"hy18q4"])
    r = dict(id=k+"_hy18q4", qwen=k, hy="hy18q4", installed=installed, asr_bytes=len(k),
             mt_bytes=6, test_blocked=False, test_deferred=False, manual_test=False, memory_bytes=3690000000,
             transcript="PRIVATE", path=str(store), failure_message="PRIVATE")
    if k != keys[0]:
        r["access"]="experimental"
    if (store / "performance.json").is_file() and store != source:
        r.update(failed=True, failure_stage="translation_load", failure_code="timeout")
        r.update(options.get("failure", {}))
    if options.get("defer_after_copy") and store != source and installed:
        r["test_deferred"]=True
    if options.get("defer_after_start") and (store / ".operation.lock").exists():
        r["test_deferred"]=True
    r.update(options.get("profiles",{}).get(k,{}))
    return r
if args == ["--model-report","--target","ko","--recognition","en","--inputs","1"]:
    if options.get("broken"): print("PRIVATE"); sys.exit()
    data = dict(context=dict(target="ko",recognition="en",inputs=1,speaker=False),
                profiles=[row(k) for k in keys if k != options.get("absent")],
                model_folder_available=True, active="personal" if store == source else "",
                available_memory=4000000000, free_bytes=4000000000, model_folder="PRIVATE")
    data.update(options.get("scan",{}))
    print(json.dumps(data))
    sys.exit()
assert args[0] == "--benchmark-installed" and args[2:] == ["--target","ko","--recognition","en"]
assert store != source and store.parent == base
profile = args[1]
key = profile.split("_")[0]
assert key in keys and profile == key+"_hy18q4" and not (store/"selection.json").exists()
(store/".operation.lock").touch()
(store/".models.lock").touch()
for part in (key, "hy18q4"):
    if weight(part).read_text() != part:
        (store/(part+".invalid")).write_text("true")
        sys.exit(2)
if options.get("foreign"):
    (store/"foreign.txt").write_text("preserve me")
if options.get("hang") or options.get("hang_key") == key:
    time.sleep(20)
if options.get("error") or options.get("defer_after_start"):
    print("PRIVATE " + str(store), file=sys.stderr)
    if options.get("error") == "fresh": (store / "performance.json").write_text("new")
    sys.exit(2)
(store / "performance.json").write_text("new")
sample = dict(scope="single_input",slow=False, limited=False, needs_review=False,content_warning=False,
              asr_ratio=.41, first_ms=1500,source_ms=1150,request_ms=1250,final_ms=700,warm_ms=3210,
              final_asr_ms=250,peak_final_asr_ms=300,final_request_ms=370,
              audio_ms=12080, clips=2, transcript="PRIVATE",path=str(store))
sample.update(options.get("sample",{}))
job = dict(id=profile, action="benchmark",stage="ready",measurement=sample,message="PRIVATE")
job.update(options.get("job",{}))
print(json.dumps(job))
'''


class ContractTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("powershell") or shutil.which("pwsh"), "requires PowerShell")
    def test_decimal_ratio_is_valid_but_nonfinite_and_nonnumeric_values_are_not(self):
        # Dot-source the production validator, stopping before app or store access.
        command = r"""
function Get-Process { 1 }
. $env:MEASURE_SCRIPT | Out-Null
$sample = [PSCustomObject]@{
    scope='single_input'; clips=2; audio_ms=12080; warm_ms=3050; source_ms=1040
    request_ms=1330; first_ms=1500; final_asr_ms=120; peak_final_asr_ms=270
    final_request_ms=350; final_ms=510; asr_ratio=$null
    slow=$false; limited=$false; needs_review=$false; content_warning=$false
}
$job = @{id='wsmall_hy18q4'; action='benchmark'; stage='ready'; measurement=$sample}
$checks = foreach ($ratio in @([decimal]0.41, [double]0.25, [int]1, [long]2, [decimal]0, [decimal](-1),
    [double]::PositiveInfinity, [double]::NegativeInfinity, [double]::NaN, '0.41', $true, $null)) {
    $sample.asr_ratio = $ratio
    try { (Get-CueSample $job $job.id).asr_ratio } catch { 'rejected' }
}
ConvertTo-Json -InputObject $checks
"""
        result = subprocess.run(
            [shutil.which("powershell") or shutil.which("pwsh"), "-NoProfile", "-NonInteractive", "-Command", command],
            env={**os.environ, "POWERSHELL_TELEMETRY_OPTOUT": "1", "POWERSHELL_UPDATECHECK": "Off",
                 "MEASURE_SCRIPT": str(SCRIPT)},
            check=True, capture_output=True, text=True, timeout=20)
        self.assertEqual(json.loads(result.stdout), [0.41, 0.25, 1, 2] + ["rejected"] * 8)

    def test_kit_uses_only_current_whisper_files_and_offline_commands(self):
        script = SCRIPT.read_text(encoding="ascii")
        catalog = json.loads((ROOT / "support" / "catalog.json").read_text())
        for key, name in FILES.items():
            self.assertEqual([f["path"] for f in catalog["components"][key]["files"]], [name])
            self.assertIn(name, script)
        for key in KEYS:
            pair = next(p for p in catalog["profiles"] if p["id"] == f"{key}_{MT}")
            self.assertEqual((pair["qwen"], pair["hy"]), (key, MT))
        for forbidden in ("--activate-installed", "--model-store", "Invoke-WebRequest", "Start-BitsTransfer",
                          "Remove-Item", "-Recurse", "HardLink", "SymbolicLink"):
            self.assertNotIn(forbidden.lower(), script.lower())


@unittest.skipUnless(os.name == "posix" and shutil.which("pwsh"), "requires pwsh and POSIX mock")
class MeasurementTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.home = Path(work.name).resolve() / "로컬 사용자"
        self.app = self.home / "Programs/CueThread/CueThread.exe"
        self.app.parent.mkdir(parents=True)
        self.app.write_text(MOCK)
        self.app.chmod(0o700)
        self.source = self.home / "CueThread/LocalModels"
        self.source.mkdir(parents=True)
        self.tester = self.home / "CueThread-Measure"
        self.weights(self.source)
        for name in ("selection.json", "performance.json", "settings.json"):
            (self.source / name).write_text("PRIVATE")

    def weights(self, store, keys=KEYS):
        for key in (*keys, MT):
            file = store / "components" / key / FILES[key]
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(key)

    def run_kit(self, flags="", *, running=False, model_home=None, **case):
        def fingerprint():
            return {p: (p.stat().st_mtime_ns, p.read_bytes()) for p in self.source.rglob("*") if p.is_file()}

        before = fingerprint()
        log = self.home / "called"
        log.unlink(missing_ok=True)
        env = {**os.environ, "POWERSHELL_TELEMETRY_OPTOUT": "1", "POWERSHELL_UPDATECHECK": "Off",
               "MEASURE_SCRIPT": str(SCRIPT), "LOCALAPPDATA": str(self.home), "CASE": json.dumps(case),
               "SOURCE_STORE": str(self.source), "CUETHREAD_SPEAKER_HOME": "PRIVATE", "APP_PATH": str(self.app)}
        env.pop("CUETHREAD_MODEL_HOME", None)
        if model_home is not None:
            env["CUETHREAD_MODEL_HOME"] = str(model_home)
        result = subprocess.run(
            ["pwsh", "-NoProfile", "-NonInteractive", "-Command",
             "function Get-Process { " + ("1" if running else "") + " }; & $env:MEASURE_SCRIPT " + flags],
            capture_output=True, text=True, timeout=20, env=env)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        self.assertEqual(fingerprint(), before)
        for secret in ("PRIVATE", str(self.home), "personal", "transcript", "failure_message", "로컬"):
            self.assertNotIn(secret, result.stdout)
        self.calls = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
        self.runs = [c[2] for c in self.calls if c[1] == "--benchmark-installed"]
        self.assertTrue(all(c[1] in ("--model-report", "--benchmark-installed") for c in self.calls))
        self.assertTrue(all(c[1] == "--model-report" for c in self.calls if c[0] == self.source.name))
        data = json.loads(result.stdout)
        if not case.get("foreign"):
            self.assertEqual(list(self.home.glob("CueThread-Measure-*")), [], data)
        return data

    def test_no_implicit_copy_or_write_to_real_store(self):
        data = self.run_kit()
        self.assertEqual(data["stage"], "tester_unavailable", data)
        self.assertEqual(self.calls, [])
        self.weights(self.tester)
        data = self.run_kit("-Exe $env:APP_PATH")
        self.assertEqual(data["stage"], "sample_ok", data)
        self.assertEqual(data["exe_sha256"], hashlib.sha256(self.app.read_bytes()).hexdigest())
        self.assertEqual(self.runs, ["wsmall_hy18q4"])
        self.assertEqual(data["profiles"][0]["sample"]["first_ms"], 1500)
        self.assertEqual((self.tester / "performance.json").read_text(), "new")
        self.assertFalse((self.tester / "selection.json").exists())

    def test_copy_and_opt_in_order_reuse_one_translator_then_clean_up(self):
        data = self.run_kit("-CopyInstalled -Compare")
        self.assertEqual(data["stage"], "sample_ok", data)
        self.assertEqual(self.runs, [f"{k}_{MT}" for k in KEYS])
        self.assertEqual([p["access"] for p in data["profiles"][1:]], ["experimental"] * 3)
        self.assertEqual(data["cleanup"], "removed")
        self.assertEqual(data["route"], dict(target="ko", recognition="en", inputs=1, speaker=False))
        self.assertFalse(self.tester.exists())

    def test_aborted_comparison_keeps_every_requested_row(self):
        self.weights(self.tester)
        for options, first in [(dict(broken=True), "model_scan_failed"),
                               (dict(sample=dict(first_ms=None)), "invalid_sample"),
                               (dict(hang=True), "timeout")]:
            data = self.run_kit("-Compare -TimeoutSeconds 1", **options)
            self.assertEqual(data["stage"], "incomplete")
            self.assertEqual([p["id"] for p in data["profiles"]], [f"{k}_{MT}" for k in KEYS])
            self.assertEqual([p["stage"] for p in data["profiles"]], [first] + ["baseline_required"] * 3)
            self.assertLessEqual(len(self.runs), 1)
        data = self.run_kit("-Compare -TimeoutSeconds 1", hang_key="wsmallq8")
        self.assertEqual([p["stage"] for p in data["profiles"]],
                         ["sample_ok", "timeout", "skipped_after_abort", "skipped_after_abort"])
        self.assertEqual(len(self.runs), 2)

    def test_model_home_override_has_precedence_and_must_be_local_and_absolute(self):
        location = self.source.parent / "model-location.json"
        location.write_text("broken")
        moved = self.home / "explicit model store"
        self.source.rename(moved)
        self.source = moved
        self.assertEqual(self.run_kit("-CopyInstalled", model_home=moved)["stage"], "sample_ok")
        for bad in ("relative", self.home / "redirected"):
            if isinstance(bad, Path):
                bad.symlink_to(moved)
            self.assertEqual(self.run_kit("-CopyInstalled", model_home=bad)["stage"], "source_unavailable")
            self.assertEqual(self.calls, [])

    def test_resource_and_file_gates_before_benchmark(self):
        self.weights(self.tester)
        for option, stage in [
            (dict(test_blocked=True), "test_blocked"), (dict(test_deferred=True), "test_deferred"),
            (dict(memory_bytes=5 << 30), "test_deferred"), (dict(manual_test=True), "test_deferred"),
            (dict(installed=False), "not_installed"),
        ]:
            data = self.run_kit(profiles={"wsmall": option})
            self.assertEqual(data["profiles"][0]["stage"], stage, data)
            self.assertEqual(self.runs, [])
        for case, expected in [(dict(defer_after_copy=True), "test_deferred"),
                               (dict(scan=dict(free_bytes=64000)), "insufficient_disk")]:
            data = self.run_kit("-CopyInstalled", **case)
            self.assertEqual(data["profiles"][0]["stage"], expected, data)
            self.assertEqual(self.runs, [])

    def test_profile_omission_and_warning_never_claim_clean_comparison(self):
        data = self.run_kit("-CopyInstalled -Compare", absent="wmediumq5",
                            sample=dict(content_warning=True, content_issue="recognition"))
        self.assertEqual(data["stage"], "incomplete", data)
        self.assertEqual([p["stage"] for p in data["profiles"]],
                         ["sample_warning", "sample_warning", "profile_unavailable", "sample_warning"])
        self.assertEqual(self.runs, ["wsmall_hy18q4", "wsmallq8_hy18q4", "turboq5_hy18q4"])
        (self.source / "wsmall.invalid").write_text("true")
        data = self.run_kit("-CopyInstalled -Compare")
        self.assertEqual(data["profiles"][0]["stage"], "not_installed", data)
        self.assertEqual(data["profiles"][1]["stage"], "baseline_required")
        self.assertEqual(self.runs, [])

    def test_same_size_corruption_and_timeout_clean_only_scratch(self):
        file = self.source / "components/wsmall/model.bin"
        file.write_text("broken")
        data = self.run_kit("-CopyInstalled")
        self.assertEqual(data["profiles"][0]["stage"], "verification_failed", data)
        self.assertEqual(data["profiles"][0]["failure_code"], "integrity")
        file.write_text("wsmall")
        data = self.run_kit("-CopyInstalled -TimeoutSeconds 1", hang=True)
        self.assertEqual(data["profiles"][0]["stage"], "timeout", data)
        self.assertEqual(data["cleanup"], "removed")

    def test_new_failure_only_and_unknown_codes_are_redacted(self):
        self.weights(self.tester)
        (self.tester / "performance.json").write_text("old")
        stale = self.run_kit(error="stale")["profiles"][0]
        self.assertEqual(stale["stage"], "benchmark_failed")
        self.assertNotIn("failure_stage", stale)
        fresh = self.run_kit("-CopyInstalled", error="fresh")["profiles"][0]
        self.assertEqual((fresh["failure_stage"], fresh["failure_code"]), ("translation_load", "timeout"))
        unknown = self.run_kit("-CopyInstalled", error="fresh",
                               failure=dict(failure_stage="PRIVATE", failure_code=["PRIVATE"]))["profiles"][0]
        self.assertEqual((unknown["failure_stage"], unknown["failure_code"]), ("unknown", "unknown"))
        deferred = self.run_kit("-CopyInstalled", defer_after_start=True)["profiles"][0]
        self.assertEqual(deferred["stage"], "test_deferred")

    def test_bad_scope_invalid_timing_and_warning(self):
        self.weights(self.tester)
        for case, stage in [(dict(broken=True), "model_scan_failed"),
                            (dict(scan=dict(context=dict(target="ko", recognition="auto", inputs=1))), "model_scan_failed"),
                            (dict(scan=dict(context=dict(target="ko", recognition="en", inputs="1"))), "model_scan_failed"),
                            (dict(job=dict(id="PRIVATE")), "invalid_sample"),
                            (dict(job=dict(reused_measurement=True)), "invalid_sample"),
                            (dict(sample=dict(first_ms="PRIVATE")), "invalid_sample"),
                            (dict(sample=dict(final_asr_ms=800)), "invalid_sample"),
                            (dict(sample=dict(slow=True, limited=True)), "sample_warning")]:
            data = self.run_kit(**case)
            self.assertEqual(data["profiles"][0]["stage"], stage, data)
            self.assertNotEqual(data["stage"], "sample_ok")

    def test_content_issue_requires_a_warning_and_a_known_category(self):
        self.weights(self.tester)
        for warning, issue in [(False, "recognition"), (True, "PRIVATE"), (True, ["translation"])]:
            data = self.run_kit("-Compare", sample=dict(content_warning=warning, content_issue=issue))
            self.assertEqual(data["stage"], "incomplete")
            self.assertEqual(data["profiles"][0]["stage"], "invalid_sample")
            self.assertNotIn("sample", data["profiles"][0])
            self.assertEqual(self.runs, ["wsmall_hy18q4"])
        for issue in (None, "recognition", "translation", "both"):
            data = self.run_kit(sample=dict(content_warning=True, content_issue=issue))
            self.assertEqual(data["stage"], "sample_warning")
            self.assertEqual(data["profiles"][0]["sample"].get("content_issue"), issue)

    def test_active_app_foreign_store_and_symlinks_are_not_written(self):
        self.assertEqual(self.run_kit(running=True)["stage"], "app_running")
        self.tester.symlink_to(self.source)
        self.assertEqual(self.run_kit()["stage"], "unsafe_store")
        self.tester.unlink()
        self.weights(self.tester)
        (self.tester / "selection.json").write_text("PRIVATE")
        self.assertEqual(self.run_kit()["stage"], "unsafe_store")
        model = self.source / "components/wsmall/model.bin"
        model.rename(model.with_suffix(".tmp"))
        model.symlink_to(model.with_suffix(".tmp"))
        data = self.run_kit("-CopyInstalled")
        self.assertEqual(data["profiles"][0]["stage"], "copy_failed", data)
        self.assertEqual(self.runs, [])

    def test_foreign_files_are_preserved_and_cleanup_incomplete_is_reported(self):
        data = self.run_kit("-CopyInstalled", foreign=True)
        self.assertEqual(data["cleanup"], "incomplete")
        self.assertEqual(data["stage"], "cleanup_incomplete")
        scratch, = self.home.glob("CueThread-Measure-*")
        self.assertEqual([p.name for p in scratch.rglob("*") if p.is_file()], ["foreign.txt"])

    def test_custom_store_requires_matching_marker(self):
        location = self.source.parent / "model-location.json"
        moved = self.home / "portable models"
        self.source.rename(moved)
        self.source = moved
        location.write_text(json.dumps({"root": str(moved), "id": "opaque"}))
        marker = moved / ".cuethread-store"
        marker.write_text('{"id": "wrong"}')
        self.assertEqual(self.run_kit("-CopyInstalled")["stage"], "source_unavailable")
        self.assertEqual(self.calls, [])
        marker.write_text('{"id": "opaque"}')
        data = self.run_kit("-CopyInstalled")
        self.assertEqual(data["stage"], "sample_ok", data)

    def test_does_not_read_linked_location_or_recover_backups(self):
        location = self.source.parent / "model-location.json"
        location.symlink_to(self.source / "settings.json")
        self.assertEqual(self.run_kit("-CopyInstalled")["stage"], "source_unavailable")
        self.assertEqual(self.calls, [])
        self.weights(self.tester)
        (self.tester / "components/.wsmall.previous").mkdir()
        self.assertEqual(self.run_kit()["stage"], "unsafe_store")
        self.assertEqual(self.calls, [])

    def test_malformed_or_missing_current_resources_defer_without_copy(self):
        for condition in (dict(resource_warning="PRIVATE"), dict(available_memory="PRIVATE")):
            result = self.run_kit("-CopyInstalled", scan=condition)
            self.assertEqual(result["profiles"][0]["stage"], "test_deferred")
            self.assertEqual(self.runs, [])
            self.assertEqual(result["cleanup"], "removed")


if __name__ == "__main__":
    unittest.main()
