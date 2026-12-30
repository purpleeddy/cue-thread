"""Offline tests only. No API calls, model files, credentials or runtime imports."""

import json
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import Mock, patch

from tools.model_lab import discovery as lab

OLD, NEW = "a" * 40, "b" * 40
SHA, OTHER = "c" * 64, "d" * 64
REPO = "org/name"
WATCH = {"models": {}, "families": {}, "releases": {}, "pool_files": {}}


def model(revision=OLD, sha=SHA):
    return {
        "id": REPO,
        "sha": revision,
        "gated": False,
        "cardData": {"license": "MIT"},
        "siblings": [
            {
                "rfilename": "model.bin",
                "size": 123,
                "lfs": {"sha256": sha},
                "blobId": OLD,
            }
        ],
    }


def run_scan(head, prior=None, watch=WATCH):
    source = lab.Source(REPO, OLD, expected={"license": "mit"})
    source.pin("model.bin", SHA, 123)

    def respond(host, path):
        if "/revision/" in path:
            if not prior:
                raise TimeoutError("private error")
            return prior
        return head

    return lab.scan(watch, {(REPO, OLD): source}, respond)


class Inventory(unittest.TestCase):
    def test_watch_only_pins_and_custom_terms_are_checked_without_access(self):
        item = {
            "revision": OLD,
            "license": "example-terms",
            "gated": "auto",
            "files": {"model.bin": {"size": 123, "sha256": SHA}},
        }
        watch = dict(WATCH, models={REPO: item})
        sources = lab.inventory(watch, catalog={}, pool={})
        head = model()
        head.update(gated="auto", cardData={"license": "other", "license_name": "example-terms"})
        current = lab.scan(watch, sources, lambda *_: head)["sources"][0]
        self.assertEqual(current["status"], "unchanged")
        head["cardData"]["license_name"] = "new-terms"
        head["siblings"][0]["lfs"]["sha256"] = OTHER
        current = lab.scan(watch, sources, lambda *_: head)["sources"][0]
        self.assertCountEqual(current["changes"], ["license", "binary_sha256:model.bin"])
        head["cardData"].pop("license_name")
        self.assertIn("license", lab.scan(watch, sources, lambda *_: head)["sources"][0]["unverified"])

    def test_checked_in_inventory_covers_catalog_and_pool(self):
        watch = lab.load(Path(lab.__file__).with_name("watch.json"))
        sources = lab.inventory(watch)
        labels = [name for source in sources.values() for name in source.ids if name != "watch"]
        self.assertCountEqual(labels, set(lab.CATALOG) | set(lab.RESEARCH))
        whisper = next(s for s in sources.values() if "turbo" in s.ids)
        self.assertIn("ggml-large-v3-turbo-q8_0.bin", whisper.files)
        self.assertNotIn("model.bin", whisper.files)
        for name in ("wsmallq8", "wmediumq5", "turboq5"):
            entry = lab.RESEARCH[name]
            repo, filename = entry["source"].rsplit("/", 1)
            source = sources[repo, entry["revision"]]
            self.assertIn(name, source.ids)
            file = lab.CATALOG[name]["files"][0]
            self.assertEqual(source.files[filename], {"sha256": file["sha256"], "size": file["size"]})
        conversions = next(s for s in sources.values() if "hy18i1q4" in s.ids)
        official = next(s for s in sources.values() if "hy18q4" in s.ids)
        self.assertNotEqual(official.repo, conversions.repo)
        self.assertEqual(len(conversions.files), 4)
        for key in conversions.ids:
            entry = lab.RESEARCH[key]
            self.assertEqual(conversions.files[Path(entry["path"]).name]["sha256"], entry["sha256"])
        release = sources[lab.SHERPA, "asr-models"]
        nano = lab.RESEARCH["cohere2nano"]
        self.assertEqual(release.files[nano["asset"]]["sha256"], nano["archive_sha256"])
        self.assertNotEqual(release.files[nano["asset"]]["size"], nano["size"])
        for size, digest in lab.ARCHIVES.values():
            self.assertIn({"sha256": digest, "size": size}, release.files.values())
        tri = next(s for s in sources.values() if "triq8" in s.ids)
        self.assertFalse(tri.files)
        self.assertIn("local_conversion", tri.notes)

    def test_shared_watch_and_pool_are_fetched_once(self):
        watch = {**WATCH, "models": {REPO: {"revision": OLD, "license": "mit"}}}
        pool = {
            "dual": {
                "source": REPO,
                "revision": OLD,
                "files": {"model.bin": SHA},
                "size": 999,
            }
        }
        sources = lab.inventory(watch, {}, pool)
        get = Mock(return_value=model())
        report = lab.scan(watch, sources, get)
        get.assert_called_once_with(lab.HF, "/api/models/org/name?blobs=true")
        self.assertEqual(report["sources"][0]["changes"], ["bundle_size:dual"])

    def test_head_lookups_take_priority_with_a_bounded_revision_budget(self):
        revisions = [f"{i:040x}" for i in range(4)]
        sources = {(REPO, r): lab.Source(REPO, r) for r in revisions}
        # The two pinned revisions can be requested in either worker order.
        responses = {f"/api/models/{REPO}?blobs=true": model(NEW)}
        for revision in revisions[:2]:
            responses[f"/api/models/{REPO}/revision/{revision}?blobs=true"] = model(revision)
        get = Mock(side_effect=lambda host, path: responses[path])
        with patch.object(lab, "MAX_LOOKUPS", 3):
            report = lab.scan(WATCH, sources, get)
        self.assertEqual(get.call_count, 3)
        self.assertEqual([e["code"] for e in report["errors"]], ["lookup_limit", "lookup_limit"])
        for row in report["sources"][2:]:
            self.assertEqual(row["revision"], NEW)
            self.assertIn("pinned_revision", row["unverified"])
            self.assertEqual(row["status"], "revision_unverified")

    def test_repository_filter_requires_a_known_source_and_a_separate_report(self):
        with patch.object(lab, "scan", return_value=run_scan(model())) as scan, redirect_stdout(StringIO()):
            for args in (["--repo", "not/registered"], ["--repo", lab.SHERPA, "--daily", "."]):
                with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                    lab.main(args)
            scan.assert_not_called()
            self.assertEqual(lab.main(["--repo", lab.SHERPA]), 0)
            watch, sources = scan.call_args.args
            self.assertFalse(watch["families"])
            self.assertCountEqual(sources, [(lab.SHERPA, tag) for tag in lab.TAGS])

    def test_invalid_pins_fail_locally(self):
        for repo in ("../unauthorized", "foo/repo?download=1", "https://example.com"):
            with self.assertRaises(ValueError):
                lab.inventory(WATCH, {}, {"id": {"source": repo, "revision": OLD}})
        with self.assertRaises(ValueError):
            lab.inventory({**WATCH, "families": {"org/": []}}, {}, {})
        with self.assertRaises(ValueError):
            lab.inventory(
                WATCH,
                {"id": {"files": [{"url": "https://not-huggingface.co/file"}]}},
                {},
            )


class Discovery(unittest.TestCase):
    def test_commit_alone_and_changed_binary_license_and_variant(self):
        head = model(NEW)
        head["siblings"].append({"rfilename": "README.md", "size": 120})
        self.assertEqual(run_scan(head, model())["summary"]["revision_only"], 1)
        head["siblings"][0]["lfs"]["sha256"] = OTHER
        head["siblings"].append({"rfilename": "other.gguf"})
        head["cardData"]["license"] = "other"
        report = run_scan(head, model())
        self.assertEqual(report["sources"][0]["changes"], ["license", "binary_sha256:model.bin"])
        self.assertEqual(report["added_variants"], [f"{REPO}@{NEW}/other.gguf"])

    def test_missing_file_and_partial_metadata(self):
        head = model()
        head["siblings"][0]["rfilename"] = "README.md"
        self.assertIn("missing:model.bin", run_scan(head)["sources"][0]["changes"])
        head = model(NEW, None)
        del head["cardData"]
        row = run_scan(head, model())["sources"][0]
        self.assertEqual(row["status"], "revision_unverified")
        self.assertCountEqual(row["unverified"], ["license", "sha256:model.bin"])
        self.assertIsNone(row["files"]["model.bin"]["sha256"])

    def test_unpinned_variant_and_non_lfs_sidecar_revision(self):
        head, old = model(NEW), model()
        for item in (old, head):
            item["siblings"].append({"rfilename": "variants.gguf", "size": 1})
        row = run_scan(head, old)["sources"][0]
        self.assertEqual(row["status"], "revision_unverified")
        self.assertIn("sha256:variants.gguf", row["unverified"])
        source = lab.Source(REPO, OLD)
        source.pin("config.json", SHA, 1)
        for item, blob in ((head, NEW), (old, OLD)):
            item["siblings"][-1] = {
                "rfilename": "config.json",
                "size": 1,
                "blobId": blob,
            }
        report = lab.scan(WATCH, {(REPO, OLD): source}, Mock(side_effect=[head, old]))
        self.assertEqual(report["sources"][0]["changes"], ["file_blob:config.json"])
        self.assertIn("sha256:config.json", report["sources"][0]["unverified"])

    def test_errors_are_sanitized_and_partial_results_survive(self):
        report = run_scan(model(NEW, OTHER))
        self.assertNotIn("private error", json.dumps(report))
        self.assertEqual(report["errors"][0]["code"], "network_error")
        self.assertIn("binary_sha256:model.bin", report["sources"][0]["changes"])
        self.assertEqual(run_scan({})["sources"][0]["status"], "error")
        self.assertEqual(
            run_scan({**model(), "id": "other/name"})["errors"][0]["code"],
            "wrong_model",
        )

    def test_releases_use_only_approved_tag_and_prefix(self):
        tag = lab.TAGS[1]
        rule = {
            "assets": {"cam.onnx": {"size": 100, "sha256": SHA}},
            "prefixes": ["cam"],
            "known": ["cam2.onnx"],
        }
        watch = {**WATCH, "releases": {tag: rule}}
        assets = [{"name": n, "size": 103} for n in ("cam.onnx", "cam2.onnx", "cam3.onnx", "unrelated.onnx")]
        get = Mock(return_value={"tag_name": tag, "assets": assets})
        report = lab.scan(watch, lab.inventory(watch, {}, {}), get)
        get.assert_called_once_with(lab.GH, f"/repos/{lab.SHERPA}/releases/tags/{tag}")
        row = report["sources"][0]
        self.assertEqual(row["changes"], ["binary_size:cam.onnx"])
        self.assertIn("sha256:cam.onnx", row["unverified"])
        self.assertEqual(report["added_variants"], [f"{lab.SHERPA}@{tag}/cam3.onnx"])

    def test_author_and_prefix_filter_does_not_follow_results(self):
        watch = {**WATCH, "families": {"org/Model-": ["old"]}}
        names = (
            "org/Model-old",
            "other/Model-12",
            "org/Model-new",
            "org/notModel-new",
            "org/Model-bad?x",
        )
        get = Mock(return_value=[{"id": name} for name in names])
        report = lab.scan(watch, {}, get)
        get.assert_called_once_with(lab.HF, "/api/models?author=org&search=Model-&limit=100")
        self.assertEqual(report["added_variants"], ["org/Model-new"])

    @patch.object(lab, "HTTPSConnection")
    def test_https_redirect_and_body_limits(self, connection):
        with self.assertRaises(lab.Invalid):
            lab.fetch("elsewhere.invalid", "/")
        connection.assert_not_called()
        client = connection.return_value
        response = client.getresponse.return_value
        response.status = 302
        with self.assertRaisesRegex(lab.Invalid, "http_302"):
            lab.fetch(lab.HF, "/api/models/org/name?blobs=true")
        response.read.assert_not_called()
        response.status = 200
        response.headers.get_content_type.return_value = "application/json"
        response.getheader.return_value = ""
        response.read.return_value = b"x" * (lab.LIMIT + 1)
        with self.assertRaisesRegex(lab.Invalid, "oversize"):
            lab.fetch(lab.HF, "/api/models/org/name?blobs=true")
        response.read.assert_called_once_with(lab.LIMIT + 1)
        self.assertEqual(client.close.call_count, 2)

    def test_cli_writes_partial_report_once(self):
        with (
            patch.object(lab, "scan", return_value=run_scan({})) as scan,
            tempfile.TemporaryDirectory() as temp,
        ):
            path = Path(temp) / "report.json"
            self.assertEqual(lab.main(["--output", str(path)]), 1)
            with redirect_stderr(StringIO()), self.assertRaises(SystemExit) as err:
                lab.main(["--output", str(path)])
            self.assertEqual(err.exception.code, 2)
            scan.assert_called_once()
            self.assertFalse(json.loads(path.read_text())["release"])

    def test_daily_report_reuses_even_a_partial_result_without_network_retries(self):
        with (
            patch.object(lab, "scan", return_value=run_scan({})) as scan,
            tempfile.TemporaryDirectory() as temp,
            redirect_stdout(StringIO()) as log,
        ):
            self.assertEqual(lab.main(["--daily", temp]), 1)
            self.assertEqual(lab.main(["--daily", temp]), 1)
            self.assertEqual(log.getvalue().splitlines()[0], log.getvalue().splitlines()[1])
            (path,) = Path(temp).glob("model-scan-*.json")
            path.write_text('{"release":true}')
            with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                lab.main(["--daily", temp])
            scan.assert_called_once()
