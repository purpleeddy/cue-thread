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

    def test_background_transfer_never_publishes_or_changes_selection(self):
        store = self.store()
        store.install("accurate")
        installer.atomic_json(self.root / "selection.json", {"active": {"id": "accurate"}})
        self.requests.clear()
        store.run("stage", "turbo_hy18q8", [])
        self.assertFalse(store.status("turbo_hy18q8")["installed"])
        self.assertEqual(store.status("turbo_hy18q8")["download_bytes"], 0)
        self.assertEqual(len(self.requests), 1)
        store.run("download", "turbo_hy18q8", [])
        self.assertEqual(len(self.requests), 1)
        self.assertTrue(store.status("turbo_hy18q8")["installed"])
        self.assertEqual(store.selection()["active"]["id"], "accurate")

    def test_verified_copy_is_repeatable_and_does_not_copy_private_files(self):
        src = self.store()
        src.install("accurate")
        src.install("turbo_hy18q8")
        src.install("speaker")
        (self.root / "private.txt").write_text("private")
        dest = self.root.parent / "한글 테스트"
        dest.mkdir()
        (dest / ".cuethread-store").touch()
        target = installer.Store(dest, self.catalog)
        self.requests.clear()
        target.import_files(src)
        target.import_files(src)
        self.assertFalse((dest / "private.txt").exists())
        self.assertEqual(self.requests, [])
        for ident in ("accurate", "turbo_hy18q8", "speaker"):
            self.assertTrue(src.status(ident)["installed"])
            self.assertTrue(target.status(ident)["installed"])
        (dest / "components/turbo/turbo.bin").write_bytes(b"xxxxx")
        with self.assertRaises(ValueError):
            target.import_files(src)
        self.assertTrue(src.status("turbo_hy18q8")["installed"])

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
        self.assertEqual(len(scan["profiles"]), 30)
        self.assertFalse(scan["speaker"]["installed"])
        self.assertEqual(scan["profiles"][0]["download_bytes"], 1_010_771_234 + 1_348_432_160)

    def test_catalog_pins_and_combinations(self):
        profiles = CATALOG["profiles"]
        self.assertEqual(
            [p["id"] for p in profiles[:6]],
            ["light", "balanced", "efficient", "accurate", "advanced", "maximum"],
        )
        for p in profiles[6:]:
            self.assertEqual(p["id"], f"{p['qwen']}_{p['hy']}")
        self.assertCountEqual(
            [(p["qwen"], p["hy"]) for p in profiles],
            [
                (a, t)
                for a in ("qwen06", "qwen17", "qwen06lite", "qwen17lite", "turbo", "wsmall")
                for t in ("hy18q4", "hy18q8", "hy7iq2", "hy7q4", "hy7q8")
            ],
        )
        for key, size, filename in (
            ("turbo", 874_188_075, "ggml-large-v3-turbo-q8_0.bin"),
            ("wsmall", 190_085_487, "ggml-small-q5_1.bin"),
            ("hy7iq2", 3_868_365_664, "Hy-MT3-7B-IQ2.gguf"),
            ("qwen06lite", 712_778_752, "model.safetensors"),
            ("qwen17lite", 1_607_630_579, "model.safetensors"),
        ):
            files = CATALOG["components"][key]["files"]
            self.assertEqual(sum(f["size"] for f in files), size)
            weight = max(files, key=lambda f: f["size"])
            self.assertTrue(weight["url"].endswith(f"/{filename}?download=true"))
            self.assertEqual(weight["path"], "model.bin" if filename.endswith(".bin") else filename)
            for f in files:
                self.assertRegex(f["url"], r"/resolve/[a-f0-9]{40}/")

    def test_new_pairs_reuse_downloads_and_keep_shared_files(self):
        store = self.store()
        store.install("turbo_hy7iq2")
        self.assertTrue(store.status("turbo_hy18q4")["asr_installed"])
        self.assertFalse(store.status("turbo_hy18q4")["mt_installed"])
        self.assertTrue(store.status("wsmall_hy7iq2")["mt_installed"])
        self.assertFalse(store.status("wsmall_hy7iq2")["asr_installed"])
        store.install("wsmall_hy7iq2")
        store.install("turbo_hy18q4")
        self.assertEqual(len(self.requests), 4)
        with self.assertRaises(ValueError):
            store.run("remove", "turbo_hy7iq2", [])
        store.run("remove", "wsmall_hy7iq2", [])
        store.run("verify", "turbo_hy7iq2", [])
        store.run("verify", "turbo_hy18q4", [])

    def test_pre_receipt_7b_installation_survives_shared_removal(self):
        for old, new in (("advanced", "turbo_hy7q4"), ("maximum", "wsmall_hy7q8")):
            with self.subTest(old=old):
                store = self.store()
                store.install(old)
                store.receipt(old).unlink()
                store.install("accurate")
                store.run("remove", "accurate", [])
                self.assertFalse(store.receipt(old).exists())
                store.run("verify", old, [])
                store.install(new)
                store.run("remove", new, [])
                store.run("verify", old, [])
                store.run("remove", old, [])

    def test_new_implicit_7b_pair_does_not_claim_shared_files(self):
        store = self.store()
        store.install("accurate")
        store.install("turbo_hy7q4")
        self.assertTrue(store.status("advanced")["installed"])
        store.run("remove", "turbo_hy7q4", [])
        self.assertFalse((self.root / "components/hy7q4").exists())
        store.run("verify", "accurate", [])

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

    def test_clear_breaks_shared_pair_cycle_without_touching_other_data(self):
        store = self.store()
        for ident in ("light", "accurate", "speaker"):
            store.install(ident)
        selection = self.root / "selection.json"
        selection.write_text('{"active":{"id":"balanced"},"previous":{"id":"efficient"}}')
        partial = self.root / "partial/hy7q4/hy7q4.bin"
        partial.parent.mkdir(parents=True)
        partial.write_bytes(b"hy")
        extra = self.root / "components/custom"
        extra.mkdir()
        (extra / "notes.txt").write_text("keep")
        scan = store.scan()
        self.assertFalse(any(p["removable"] for p in scan["profiles"]))
        self.assertCountEqual(scan["clear_profiles"], ["light", "balanced", "efficient", "accurate"])
        self.assertEqual(scan["clear_bytes"], len(b"qwen06qwen17hy18q4hy18q8"))
        store.run("clear", scan["clear_token"], [])
        self.assertEqual(json.loads(selection.read_bytes()), {"active": False})
        self.assertEqual(set(store.scan()["paths"]), {"speaker"})
        self.assertEqual(store.scan()["clear_bytes"], 0)
        self.assertEqual(partial.read_bytes(), b"hy")
        self.assertEqual((extra / "notes.txt").read_text(), "keep")
        self.assertFalse(store.receipt("light").exists())
        self.assertFalse(store.receipt("accurate").exists())

    def test_clear_finds_a_detached_recognizer(self):
        store = self.store()
        store.install("light")
        store.install("advanced")
        store.run("remove", "advanced", [])
        store.run("remove", "light", [])
        scan = store.scan()
        self.assertEqual(scan["clear_profiles"], [])
        self.assertEqual(scan["clear_bytes"], len(b"qwen17"))
        store.run("clear", scan["clear_token"], [])
        self.assertFalse((self.root / "components/qwen17").exists())

    def test_clear_requires_fresh_confirmation_and_rechecks_content(self):
        store = self.store()
        store.install("light")
        stale = store.scan()["clear_token"]
        store.install("accurate")
        for token in ("", stale):
            with self.assertRaises(ValueError):
                store.run("clear", token, [])
        selection = self.root / "selection.json"
        stale = store.scan()["clear_token"]
        selection.write_text('{"active":{"id":"accurate"}}')
        with self.assertRaises(ValueError):
            store.run("clear", stale, [])
        foreign = self.root / "components/qwen17/qwen17.bin"
        foreign.write_bytes(b"custom")
        with self.assertRaisesRegex(ValueError, "무결성"):
            store.run("clear", store.scan()["clear_token"], [])
        self.assertEqual(json.loads(selection.read_bytes()), {"active": {"id": "accurate"}})
        self.assertEqual(foreign.read_bytes(), b"custom")
        self.assertTrue(store.status("light")["installed"])
        self.assertTrue(store.status("accurate")["installed"])

    def test_clear_is_blocked_by_repair_backup_or_unrecognized_contents(self):
        store = self.store()
        store.install("light")
        for path in ("components/.qwen06.previous", "components/hy18q4/notes"):
            other = self.root / path
            other.mkdir()
            scan = store.scan()
            self.assertEqual(scan["clear_bytes"], 0)
            self.assertTrue(scan["clear_reason"])
            self.assertEqual(scan["clear_token"], "")
            other.rmdir()

    def test_first_download_only_leaves_selection_empty(self):
        store = self.store()
        store.run("download", "accurate", [])
        self.assertFalse((self.root / "selection.json").exists())
        self.assertIn("accurate", store.scan()["paths"])
        self.assertEqual(store.selected(store.selection(), store.scan()["paths"]), "")

    def test_download_only_and_removing_previous_preserve_current(self):
        store = self.store()
        store.install("light")
        selection = self.root / "selection.json"
        state = {"active": {"id": "light"}, "previous": {"id": "balanced"}}
        selection.write_text(json.dumps(state))
        store.run("download", "balanced", [])
        self.assertEqual(json.loads(selection.read_bytes()), state)
        self.requests.clear()
        store.run("remove", "balanced", [])
        self.assertEqual(json.loads(selection.read_bytes()), {"active": {"id": "light"}})
        self.assertEqual(set(store.scan()["paths"]), {"light"})
        self.assertEqual(self.requests, [])

    def test_explicit_current_removal_never_falls_back(self):
        store = self.store()
        store.install("light")
        store.install("accurate")
        selection = self.root / "selection.json"
        state = {"active": {"id": "light"}, "previous": {"id": "accurate"}}
        selection.write_text(json.dumps(state))
        profiles = {p["id"]: p for p in store.scan()["profiles"]}
        self.assertCountEqual(profiles["light"]["removal_affects"], ["balanced", "efficient"])
        self.assertEqual(profiles["light"]["removal_bytes"], profiles["light"]["installed_bytes"])
        self.assertFalse(profiles["balanced"]["removable"])
        with self.assertRaises(ValueError):
            store.run("remove", "light", [])
        with self.assertRaises(ValueError):
            store.run("remove_current", "accurate", [])
        self.assertEqual(json.loads(selection.read_bytes()), state)
        store.run("remove_current", "light", [])
        self.assertEqual(
            json.loads(selection.read_bytes()), {"active": False, "previous": {"id": "accurate"}}
        )
        self.assertEqual(set(store.scan()["paths"]), {"accurate"})
        self.assertEqual(store.selected(store.selection(), store.scan()["paths"]), "")

    def test_download_does_not_restore_a_stale_active_selection(self):
        store = self.store()
        store.install("accurate")
        selection = self.root / "selection.json"
        selection.write_text('{"active":{"id":"light"},"previous":{"id":"accurate"}}')
        store.run("download", "light", [])
        self.assertEqual(store.selected(store.selection(), store.scan()["paths"]), "accurate")

    def test_unselected_download_keeps_shared_translator_or_asr(self):
        store = self.store()
        for ident in ("light", "balanced", "accurate"):
            store.run("download", ident, [])
        store = self.store()
        with self.assertRaises(ValueError):
            store.run("remove", "balanced", [])
        store.run("remove", "light", [])
        self.assertEqual(set(store.scan()["paths"]), {"balanced", "accurate"})
        store.run("remove", "accurate", [])
        self.assertEqual(set(store.scan()["paths"]), {"balanced"})

    def test_removal_preflight_protects_unrelated_files_and_selection(self):
        store = self.store()
        store.install("light")
        selection = self.root / "selection.json"
        selection.write_text('{"active":{"id":"light"}}')
        extra = self.root / "components/hy18q4/notes.txt"
        extra.write_text("keep")
        with self.assertRaises(ValueError):
            store.run("remove_current", "light", [])
        self.assertTrue(store.status("light")["installed"])
        self.assertEqual(extra.read_text(), "keep")
        self.assertEqual(json.loads(selection.read_bytes()), {"active": {"id": "light"}})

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
                for key in portable["exclude_recognizers"]:
                    del catalog["components"][key]
                catalog["profiles"] = [
                    p for p in catalog["profiles"] if p["qwen"] in catalog["components"]
                ]
                for profile in catalog["profiles"]:
                    profile.update(portable["recognizers"].get(profile["qwen"], {}))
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

    def legacy_release(self, speaker=False):
        root = self.root.parent / "SpeakerModels" if speaker else self.root
        manifest = dict(directory="v1-" + "a" * 32, schema=1)
        release = root / "releases" / manifest["directory"]
        entries = [("speaker", "model")] if speaker else [("qwen17", "qwen"), ("hy18q8", "hy")]
        for key, role in entries:
            folder = release if speaker else release / role
            folder.mkdir(parents=True)
            f = self.parts[key]["files"][0]
            (folder / f["path"]).write_bytes(self.payload[f["path"]])
            manifest[role + "_sha256"] = f["sha256"]
            if speaker:
                manifest["model"] = f["path"]
        (release / "runtime").mkdir()
        (root / "active.json").write_text(json.dumps(manifest))
        return release

    def test_legacy_removal_preserves_runtime_shared_translation_and_speaker(self):
        release = self.legacy_release()
        speaker = self.legacy_release(True)
        note = release / "qwen/README.md"
        note.write_text("keep")
        store = self.store()
        store.install("turbo_hy18q8")
        scan = store.scan()
        current = next(p for p in scan["profiles"] if p["id"] == "accurate")
        self.assertTrue(current["legacy"] and current["removable"])
        self.assertEqual(current["removal_parts"], ["qwen17"])
        self.assertEqual(current["removal_bytes"], len(b"qwen17"))
        self.assertEqual(scan["clear_bytes"], len(b"turbo"))
        store.run("remove_current", "accurate", [])
        self.assertFalse(store.selection()["active"])
        self.assertTrue(store.status("turbo_hy18q8")["installed"])
        self.assertEqual(note.read_text(), "keep")
        self.assertTrue((release / "runtime").is_dir())
        self.assertTrue(store.scan()["speaker"]["removable"])
        store.run("remove", "speaker", [])
        self.assertFalse(store.status("speaker")["installed"])
        self.assertTrue((speaker / "runtime").is_dir())

    def test_legacy_hash_mismatch_aborts_before_removing_any_file(self):
        release = self.legacy_release()
        store = self.store()
        (release / "hy/hy18q8.bin").write_bytes(b"xxxxxx")
        with self.assertRaisesRegex(ValueError, "무결성"):
            store.run("remove_current", "accurate", [])
        self.assertTrue((release / "qwen/qwen17.bin").is_file())
        self.assertEqual(store.selection(), {})

    def test_unrecognized_legacy_layout_is_read_only(self):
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
        store.run("download", "advanced", [])
        profiles = {p["id"]: p for p in store.scan()["profiles"]}
        self.assertFalse(profiles["accurate"]["removable"])
        self.assertTrue(profiles["advanced"]["removable"])
        self.assertEqual(profiles["advanced"]["removal_bytes"], len(b"hy7q4"))
        store.run("remove", "advanced", ["accurate"])
        store.run("verify", "accurate", [])
        self.assertTrue(store.status("accurate")["legacy"])
        self.assertFalse((self.root / "components/hy7q4").exists())
        store.install("advanced")
        scan = store.scan()
        self.assertEqual(scan["clear_bytes"], len(b"hy7q4"))
        self.assertEqual(scan["clear_profiles"], ["advanced"])
        store.run("clear", scan["clear_token"], [])
        self.assertEqual(set(store.scan()["paths"]), {"accurate"})
        self.assertTrue(store.status("accurate")["legacy"])
        self.assertEqual(store.scan()["clear_bytes"], 0)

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
