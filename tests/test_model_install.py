"""Isolated model inventory and transfer tests. Network requests are simulated."""

import copy
import hashlib
import importlib.util
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1] / "support"
spec = importlib.util.spec_from_file_location("model_install", HERE / "model_install.py")
installer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(installer)
CATALOG = json.loads((HERE / "catalog.json").read_text())


class Response(io.BytesIO):
    def __init__(self, body, content_range=None):
        super().__init__(body)
        self.status = 206 if content_range else 200
        self.headers = {"Content-Range": content_range}


def entry(path, data):
    return dict(
        path=path,
        size=len(data),
        sha256=hashlib.sha256(data).hexdigest(),
        url="https://example.invalid/" + path,
    )


class OfflineInstaller(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name) / "LocalModels"
        self.root.mkdir()
        self.catalog = copy.deepcopy(CATALOG)
        self.parts = self.catalog["components"]
        self.payload = {}
        for key, part in self.parts.items():
            filename = key + ".bin"
            data = key.encode()
            part["files"] = [entry(filename, data)]
            self.payload[filename] = data
        self.requests = []
        self.enterContext(patch.object(installer, "emit"))
        self.enterContext(patch.object(installer, "request", self.fake))
        self.enterContext(
            patch.dict(os.environ, {"CUETHREAD_SPEAKER_HOME": str(self.root.parent / "SpeakerModels")})
        )

    def fake(self, url, offset=0):
        self.requests.append((url, offset))
        body = self.payload[url.split("/")[-1].split("?")[0]]
        return Response(body[offset:], f"bytes {offset}-{len(body) - 1}/{len(body)}" if offset else None)

    def store(self):
        return installer.Store(self.root, copy.deepcopy(self.catalog))

    def test_cli_isolated_scan(self):
        result = subprocess.run(
            [
                sys.executable,
                "-I",
                "-B",
                "-c",
                (HERE / "model_install.py").read_text(),
                str(self.root),
                "scan",
                "",
            ],
            input=json.dumps(CATALOG) + "\n",
            capture_output=True,
            text=True,
            check=True,
        )
        scan = json.loads(result.stdout)
        self.assertFalse(list(self.root.iterdir()))
        self.assertEqual(scan["paths"], {})
        self.assertEqual(len(scan["profiles"]), 6)
        self.assertFalse(scan["speaker"]["installed"])
        self.assertEqual(scan["profiles"][0]["download_bytes"], 1_010_771_234 + 1_348_432_160)

    def test_unknown_or_ambiguous_profile_never_starts_a_transfer(self):
        with self.assertRaises(ValueError):
            self.store().run("install", "unknown", [])
        for ident in ("speaker", "balanced"):
            self.catalog["profiles"][0]["id"] = ident
            with self.assertRaises(ValueError):
                self.store()
        self.assertEqual(self.requests, [])
        self.assertFalse(list(self.root.iterdir()))

    def test_actionable_errors(self):
        for error, hint in [
            (TimeoutError(), "인터넷"),
            (installer.urllib.error.URLError(installer.ssl.SSLError()), "인증서"),
            (OSError(installer.errno.ENOSPC, "private"), "저장 공간"),
            (PermissionError(installer.errno.EACCES, "private"), "권한"),
        ]:
            self.assertIn(hint, installer.error_message(error))
            self.assertNotIn("private", installer.error_message(error))

    def test_resume_and_verify(self):
        partial = self.root / "partial/qwen17"
        partial.mkdir(parents=True)
        (partial / "qwen17.bin").write_bytes(b"qw")
        store = self.store()
        status = store.status("accurate")
        self.assertEqual(status["download_bytes"], status["installed_bytes"] - 2)
        store.run("install", "accurate", [])
        self.assertEqual(self.requests[0][1], 2)
        self.assertEqual(store.status("accurate")["required_bytes"], 0)
        self.requests.clear()
        store.run("verify", "accurate", [])
        paths = store.scan()["paths"]["accurate"]
        hy = Path(paths["hy"])
        hy.write_bytes(b"x" * hy.stat().st_size)
        with self.assertRaises(ValueError):
            store.run("verify", "accurate", [])
        self.assertNotIn("accurate", store.scan()["paths"])
        self.assertEqual(self.requests, [])
        store.install("accurate")
        self.assertEqual(len(self.requests), 1)
        self.assertEqual(hy.read_bytes(), b"hy18q8")

    def test_failed_repair_restores_original_and_resumes_without_network(self):
        store = self.store()
        store.install("accurate")
        target = self.root / "components/hy18q8"
        original = target / "hy18q8.bin"
        original.write_bytes(b"broken")
        with self.assertRaises(ValueError):
            store.run("verify", "accurate", [])
        partial = self.root / "partial/hy18q8"
        rename = Path.rename

        def fail_publication(source, destination):
            if source == partial:
                raise PermissionError
            return rename(source, destination)

        with patch.object(Path, "rename", fail_publication), self.assertRaises(PermissionError):
            store.install("accurate")
        self.assertEqual(original.read_bytes(), b"broken")
        self.assertEqual((partial / original.name).read_bytes(), b"hy18q8")
        self.assertFalse(store.status("accurate")["installed"])
        self.requests.clear()
        self.store().install("accurate")
        self.assertEqual(original.read_bytes(), b"hy18q8")
        self.assertTrue(store.status("accurate")["installed"])
        self.assertFalse(self.requests)

    def test_interrupted_repair_before_publish_recovers_on_cancel(self):
        store = self.store()
        store.install("speaker")
        target = self.root / "components/speaker"
        backup = target.rename(target.with_name(".speaker.previous"))
        partial = self.root / "partial/speaker"
        partial.mkdir()
        self.assertFalse(self.store().scan()["speaker"]["installed"])
        self.assertTrue(backup.exists())
        self.store().run("cancel", "speaker", [])
        self.assertTrue(store.status("speaker")["installed"])
        self.assertFalse(backup.exists())
        self.assertFalse(partial.exists())

    def test_interrupted_repair_after_publish_rechecks_before_clearing_marker(self):
        store = self.store()
        store.install("speaker")
        target = self.root / "components/speaker"
        backup = target.with_name(".speaker.previous")
        backup.mkdir()
        (backup / "speaker.bin").write_bytes(b"broken")
        marker = self.root / "speaker.invalid"
        marker.touch()
        (target / "speaker.bin").write_bytes(b"corrupt")
        self.requests.clear()
        with self.assertRaisesRegex(ValueError, "무결성"):
            self.store().install("speaker")
        self.assertTrue(marker.exists())
        self.assertEqual((target / "speaker.bin").read_bytes(), b"broken")
        self.assertFalse(self.requests)
        self.store().install("speaker")
        self.assertFalse(marker.exists())
        self.assertFalse(backup.exists())
        self.assertTrue(store.status("speaker")["installed"])

    def test_interrupted_cleanup_keeps_published_component(self):
        store = self.store()
        store.install("speaker")
        target = self.root / "components/speaker"
        backup = target.with_name(".speaker.previous")
        backup.mkdir()
        (backup / "speaker.bin").write_bytes(b"old")
        self.requests.clear()
        self.store().run("verify", "speaker", [])
        self.assertFalse(backup.exists())
        self.assertEqual((target / "speaker.bin").read_bytes(), b"speaker")
        self.assertFalse(self.requests)

    def test_recovery_rejects_symlink_backup(self):
        outside = self.root.parent / "unrelated"
        outside.mkdir()
        backup = self.root / "components/.speaker.previous"
        backup.parent.mkdir()
        backup.symlink_to(outside, target_is_directory=True)
        with self.assertRaises(ValueError):
            self.store().install("speaker")
        self.assertTrue(backup.is_symlink())
        self.assertTrue(outside.exists())
        self.assertFalse(self.requests)

    def test_ignored_or_invalid_range(self):
        target = self.root / "part"
        target.write_bytes(b"ab")
        data = entry("part", b"abc")
        with patch.object(installer, "request", return_value=Response(b"bc", "bytes 1-2/3")):
            with self.assertRaises(ValueError):
                installer.download(target, data, lambda _: None)
        self.assertEqual(target.read_bytes(), b"ab")
        with patch.object(installer, "request", return_value=Response(b"abc")):
            installer.download(target, data, lambda _: None)
        self.assertEqual(target.read_bytes(), b"abc")

    def test_interruption_and_cancel(self):
        self.payload["hy18q8.bin"] = b"hy"
        store = self.store()
        with self.assertRaises(ValueError):
            store.install("accurate")
        self.assertFalse(store.scan()["paths"])
        self.assertFalse((self.root / "components/qwen17").exists())
        self.assertEqual(store.status("accurate")["download_bytes"], 4)
        store.run("cancel", "accurate", [])
        self.assertFalse(list((self.root / "partial").iterdir()))

    def test_bad_hash_never_publishes(self):
        self.payload["hy18q8.bin"] = b"xxxxxx"
        with self.assertRaises(ValueError):
            self.store().install("accurate")
        self.assertFalse((self.root / "partial/hy18q8/hy18q8.bin").exists())
        self.assertFalse(self.store().scan()["paths"])

    def test_space_is_checked_before_opening_network(self):
        store = self.store()
        status = store.status("light")
        self.assertEqual(status["required_bytes"], status["download_bytes"] + installer.INSTALL_RESERVE)
        with patch.object(installer.shutil, "disk_usage") as usage:
            usage.return_value.free = status["required_bytes"] - 1
            with self.assertRaisesRegex(ValueError, "저장 공간"):
                store.install("light")
        self.assertEqual(self.requests, [])
        self.assertFalse((self.root / "partial").exists())

    def test_progress_keeps_resumed_bytes_but_excludes_installed_files(self):
        store = self.store()
        store.install("accurate")
        target = self.root / "partial/hy18q4"
        target.mkdir(parents=True)
        (target / "hy18q4.bin").write_bytes(b"hy")
        self.assertEqual(store.status("efficient")["partial_bytes"], 2)
        with patch.object(installer, "progress") as report:
            store.install("efficient")
        pairs = [a.args[2:4] for a in report.call_args_list if a.args[0] == "downloading"]
        self.assertEqual(pairs[0], (2, 6))
        self.assertEqual(pairs[-1], (6, 6))

    def test_same_size_legacy_corruption_keeps_original_and_repairs_separately(self):
        release = self.root / "releases/v1/qwen"
        release.mkdir(parents=True)
        entry = self.parts["qwen17"]["files"][0]
        original = release / entry["path"]
        original.write_bytes(b"x" * entry["size"])
        (self.root / "active.json").write_text(
            json.dumps(dict(directory="v1", qwen_sha256=entry["sha256"]))
        )
        store = self.store()
        with self.assertRaisesRegex(ValueError, "무결성"):
            store.install("accurate")
        self.assertEqual(self.requests, [])
        store.install("accurate")
        self.assertEqual(original.read_bytes(), b"x" * entry["size"])
        self.assertIn("components/qwen17", store.scan()["paths"]["accurate"]["qwen"])

    def test_protected_shared_component(self):
        store = self.store()
        store.install("accurate")
        store.install("efficient")
        with self.assertRaises(ValueError):
            store.run("remove", "efficient", ["accurate", "efficient"])
        store.run("remove", "efficient", ["accurate"])
        self.assertIn("accurate", store.scan()["paths"])
        self.assertNotIn("efficient", store.scan()["paths"])
        store.install("speaker")
        self.assertTrue(Path(store.scan()["paths"]["speaker"]["model"]).is_file())
        store.run("remove", "speaker", ["accurate"])
        self.assertFalse(store.scan()["speaker"]["installed"])

    def test_7b_removal_keeps_shared_asr_in_both_directions(self):
        portable = json.loads((HERE / "portable_catalog.json").read_bytes())
        for asr in ("qwen17", "qwen17cpu"):
            catalog = copy.deepcopy(self.catalog)
            if asr == "qwen17cpu":
                for profile in catalog["profiles"]:
                    profile.update(portable["recognizers"][profile["qwen"]])
                for key in ("qwen06", "qwen17"):
                    catalog["components"][key + "cpu"] = catalog["components"].pop(key)
            for removed, kept in (
                ("advanced", "maximum"),
                ("maximum", "advanced"),
                ("maximum", "accurate"),
                ("efficient", "advanced"),
            ):
                with self.subTest(asr=asr, removed=removed, kept=kept):
                    root = self.root / f"{asr}-{removed}-{kept}"
                    root.mkdir()
                    store = installer.Store(root, catalog)
                    store.install(removed)
                    store.install(kept)
                    for protected in ([removed, kept], [kept, removed]):
                        with self.assertRaises(ValueError):
                            store.run("remove", removed, protected)
                    store.run("remove", removed, [])
                    store.run("verify", kept, [])
                    self.assertFalse((root / "components" / store.keys(removed)[1]).exists())
                    self.assertTrue((root / "components" / asr).exists())
                    store.run("remove", kept, [])
                    self.assertFalse((root / "components" / asr).exists())

    def test_original_implicit_pairs_do_not_prevent_removal(self):
        store = self.store()
        store.install("accurate")
        store.install("light")
        self.assertTrue(store.status("efficient")["installed"])
        self.assertTrue(store.status("balanced")["installed"])
        store.run("remove", "accurate", ["light"])
        self.assertEqual(set(store.scan()["paths"]), {"light"})

    def test_legacy_read_only(self):
        release = self.root / "releases/v1"
        manifest = dict(directory="v1")
        for key, role in [("qwen17", "qwen"), ("hy18q8", "hy")]:
            (release / role).mkdir(parents=True)
            file = self.parts[key]["files"][0]
            (release / role / file["path"]).write_bytes(self.payload[file["path"]])
            manifest[role + "_sha256"] = file["sha256"]
        (self.root / "active.json").write_text(json.dumps(manifest))
        store = self.store()
        store.install("accurate")
        self.assertTrue(store.status("accurate")["legacy"])
        with self.assertRaises(ValueError):
            store.run("remove", "accurate", [])
        self.assertTrue(store.status("accurate")["installed"])
        self.assertFalse(self.requests)
        store.install("advanced")
        store.run("remove", "advanced", ["accurate"])
        store.run("verify", "accurate", [])
        self.assertTrue(store.status("accurate")["legacy"])
        self.assertFalse((self.root / "components/hy7q4").exists())

    def test_symlink_rejected(self):
        outside = self.root.parent / "unrelated"
        outside.mkdir()
        (self.root / "partial").mkdir()
        (self.root / "partial/qwen17").symlink_to(outside)
        with self.assertRaises(ValueError):
            self.store().run("cancel", "accurate", [])
        self.assertTrue(outside.exists())

    def test_qwen06_pins(self):
        files = CATALOG["components"]["qwen06"]["files"]
        expected = {f["path"] for f in CATALOG["components"]["qwen17"]["files"]}
        self.assertEqual(len(files), len(expected))
        self.assertEqual({f["path"] for f in files}, expected)
        self.assertEqual(sum(f["size"] for f in files), 1_010_771_234)
        revision = "89e96d92ba34aca20b3e29fb10cc284097d1219f"
        for f in files:
            self.assertEqual(
                f["url"],
                "https://huggingface.co/mlx-community/Qwen3-ASR-0.6B-8bit/"
                f"resolve/{revision}/{f['path']}?download=true",
            )
        weight = next(f for f in files if f["path"] == "model.safetensors")
        self.assertEqual(weight["size"], 1_006_229_426)
        self.assertEqual(
            weight["sha256"], "b5bfe4abc1b4c6e58b633096682ec2b6297298add1527119936107d211adf0e8"
        )

    def test_light_uses_only_catalog_files(self):
        store = self.store()
        with self.assertRaises(ValueError):
            store.run("verify", "light", [])
        self.assertFalse(self.requests)
        with patch.object(installer, "progress") as progress:
            store.install("light")
            stages = [call.args[0] for call in progress.call_args_list]
            self.assertEqual(stages.count("verifying"), 2)
        self.assertEqual(
            self.requests, [(self.parts[k]["files"][0]["url"], 0) for k in ("qwen06", "hy18q4")]
        )
        self.requests.clear()
        store = self.store()
        store.run("verify", "light", [])
        self.assertTrue(store.status("light")["installed"])
        self.assertFalse(self.requests)

    def test_invalid_pins_fail_before_download(self):
        for invalid in [{"path": "../bad"}, {"sha256": "bad"}, {"size": 0}, {"url": "http://bad"}]:
            with self.subTest(invalid=invalid):
                bad = copy.deepcopy(self.catalog)
                bad["components"]["qwen06"]["files"][0].update(invalid)
                with self.assertRaises(ValueError):
                    installer.Store(self.root, bad)
        self.assertFalse(self.requests)


if __name__ == "__main__":
    unittest.main()
