"""Exercise release gates without accessing GitHub or signing credentials."""

import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from support import prepare_release as release


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)
        self.sha = "a" * 40
        self.tag = "v" + release.tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
        for name in release.BINARIES:
            data = name.encode()
            (self.directory / name).write_bytes(data)
            (self.directory / (name + ".sha256")).write_text(
                f"{hashlib.sha256(data).hexdigest()}  {name}\n"
            )

    @patch.object(release, "api")
    def test_source_requires_matching_tag_main_and_version(self, api):
        api.return_value = json.dumps({"sha": self.sha})
        release.check_source(self.tag, self.sha)
        for tag in ("main", "v0.0.0", self.tag + "-beta"):
            with self.assertRaises(ValueError):
                release.check_source(tag, self.sha)
        api.side_effect = [json.dumps({"sha": sha}) for sha in (self.sha, "b" * 40)]
        with self.assertRaises(ValueError):
            release.check_source(self.tag, self.sha)

    @patch.object(release, "api")
    def test_existing_release_or_draft_is_protected(self, api):
        for draft in (True, False):
            api.return_value = json.dumps([[], [{"tag_name": self.tag, "draft": draft}]])
            with self.assertRaises(ValueError):
                release.publish(self.tag, self.sha)
            self.assertEqual(api.call_args.args[0], "releases?per_page=100")

    def test_corruption_stops_manifest_creation(self):
        (self.directory / release.BINARIES[0]).write_bytes(b"changed")
        with self.assertRaises(ValueError):
            release.prepare(self.directory, self.tag, self.sha)
        self.assertFalse((self.directory / release.SUMS).exists())

    def test_missing_notes_stop_release_before_packaging(self):
        with self.assertRaises(FileNotFoundError):
            release.prepare(self.directory, "v999999.0.0", self.sha)
        self.assertFalse((self.directory / release.SUMS).exists())

    @patch.object(Path, "read_text")
    def test_invalid_notes(self, read):
        for notes in ("  ", "## 변경 사항\n\n## 다운로드"):
            read.return_value = notes
            with self.assertRaises(ValueError):
                release.release_body(self.tag, self.sha)

    def test_links_and_checksums(self):
        body, hashes = release.prepare(self.directory, self.tag, self.sha)
        notes = Path(f".github/release-notes/{self.tag}.md").read_text(encoding="utf-8").strip()
        self.assertTrue(body.startswith(notes + "\n\n## 다운로드"))
        self.assertEqual(body.count("## 다운로드"), 1)
        self.assertEqual(len(hashes), 5)
        for name, digest in hashes.items():
            self.assertIn(f"/{self.tag}/{name}?v={digest[:12]}", body)
        self.assertIn(f"/blob/{self.sha}/docs/guide.md", body)
        self.assertEqual(len((self.directory / release.SUMS).read_text().splitlines()), 4)

    @patch.object(release, "sync")
    @patch.object(release.subprocess, "run")
    @patch.object(release, "api")
    def test_publish_requires_matching_uploaded_files(self, api, upload, sync):
        body, digests = release.prepare(self.directory, self.tag, self.sha)
        assets = [
            {"name": name, "state": "uploaded", "digest": "sha256:" + digest}
            for name, digest in digests.items()
        ]
        draft = dict(
            draft=True,
            prerelease=False,
            name=f"CueThread {self.tag[1:]}",
            tag_name=self.tag,
            body=body,
            assets=assets,
        )
        with patch.object(release, "prepare", return_value=(body, digests)):
            api.side_effect = ["[]", '{"id":7}', json.dumps({**draft, "assets": assets[:-1]})]
            with self.assertRaises(ValueError):
                release.publish(self.tag, self.sha)
            sync.assert_not_called()
            self.assertFalse(any("PATCH" in call.args for call in api.call_args_list))
            commit = json.dumps({"sha": self.sha})
            api.side_effect = ["[]", '{"id":8}', json.dumps(draft), commit, commit, "{}"]
            release.publish(self.tag, self.sha)
            self.assertEqual(api.call_args.args[:3], ("releases/8", "-X", "PATCH"))
            sync.assert_called_once_with(self.tag, self.sha)
            self.assertNotIn("--clobber", upload.call_args.args[0])

    @patch.object(release, "sync")
    @patch.object(release.subprocess, "run")
    @patch.object(release, "api")
    def test_exact_empty_draft_can_be_completed_without_overwriting_edits(self, api, upload, sync):
        draft = dict(
            id=42,
            draft=True,
            prerelease=False,
            target_commitish="main",
            tag_name=self.tag,
            name=f"CueThread {self.tag[1:]}",
            body=release.release_body(self.tag, self.tag),
            assets=[],
        )
        for change in ({"assets": [{}]}, {"body": "edited"}, {"draft": False}, {"prerelease": True}):
            api.return_value = json.dumps([[{**draft, **change}]])
            with self.assertRaises(ValueError):
                release.publish(self.tag, self.sha)
        upload.assert_not_called()
        body, digests = release.prepare(self.directory, self.tag, self.sha)
        assets = [dict(name=k, digest="sha256:" + v, state="uploaded") for k, v in digests.items()]
        commit = json.dumps({"sha": self.sha})
        api.side_effect = [
            json.dumps([[draft]]),
            json.dumps(draft),
            json.dumps({**draft, "assets": assets}),
            commit,
            commit,
            "{}",
        ]
        with patch.object(release, "prepare", return_value=(body, digests)):
            release.publish(self.tag, self.sha)
        self.assertEqual(api.call_args.args[:3], ("releases/42", "-X", "PATCH"))
        self.assertEqual(json.loads(api.call_args.kwargs["data"])["body"], body)
        sync.assert_called_once_with(self.tag, self.sha)

    @patch.object(release.subprocess, "run")
    @patch.object(release.subprocess, "check_output")
    def test_reuse_requires_unchanged_build_inputs(self, output, run):
        old = b"on:\n  push:\n    branches: [main]\njobs: {}\n"
        new = old.replace(b"jobs:", b"    paths-ignore:\n      - 'docs/**'\njobs:")
        paths = b"docs/guide.md\0.github/workflows/build.yml\0support/prepare_release.py\0"
        output.side_effect = [paths, old, new]
        release.verify_build(self.sha, "b" * 40)
        run.assert_called_once_with(
            ["git", "merge-base", "--is-ancestor", self.sha, "b" * 40], check=True
        )
        for changes in (
            [paths, old, new + b"env: {}\n"],
            [b"docs/build.md\0ui/app.js\0"],
            [b"Cargo.lock\0"],
        ):
            output.side_effect = changes
            with self.assertRaises(ValueError):
                release.verify_build(self.sha, "b" * 40)
