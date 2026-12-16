"""Offline release-note synchronization tests."""

import hashlib
import json
import unittest
from unittest.mock import patch

from support import sync_release_links as sync

TAG = "v0.1.0"
SOURCE = "a" * 40


def digest(data):
    return hashlib.sha256(data).hexdigest()


class ReleaseLinksTests(unittest.TestCase):
    def setUp(self):
        files = {name: name.encode() for name in sync.BINARIES}
        self.sums = "".join(f"{digest(data)}  {name}\n" for name, data in files.items()).encode()
        files[sync.SUMS] = self.sums
        assets = [
            dict(
                id=i,
                name=name,
                size=len(data),
                digest="sha256:" + digest(data),
                state="uploaded",
                browser_download_url=f"{sync.BASE}/releases/download/{TAG}/{name}",
            )
            for i, (name, data) in enumerate(files.items(), 1)
        ]
        body = "다운로드\r\n" + " · ".join(f"[file]({a['browser_download_url']})" for a in assets)
        body += "".join(f" [doc]({sync.BASE}/blob/{TAG}/docs/{doc}.md)" for doc in ("guide", "platform"))
        self.release = dict(
            id=7,
            tag_name=TAG,
            draft=False,
            prerelease=False,
            assets=assets,
            html_url=f"{sync.BASE}/releases/tag/{TAG}",
            body=body,
        )
        self.writes = []
        mock = patch.object(sync, "api", side_effect=self.api)
        mock.start()
        self.addCleanup(mock.stop)

    def api(self, path, *args, data=None):
        if path == f"commits/{SOURCE}":
            return json.dumps({"sha": SOURCE})
        if path == f"releases/tags/{TAG}":
            return json.dumps(self.release)
        if path == "releases/assets/5":
            return self.sums
        self.assertEqual(path, "releases/7")
        self.assertIn("PATCH", args)
        self.writes.append(json.loads(data))
        return data

    @patch("builtins.print")
    def test_preview_apply_and_repeat(self, output):
        sync.sync(TAG, SOURCE)
        output.assert_called_once()
        self.assertFalse(self.writes)
        sync.sync(TAG, SOURCE, True)
        expected = self.release["body"].replace(f"/blob/{TAG}/", f"/blob/{SOURCE}/")
        for asset in self.release["assets"]:
            url = asset["browser_download_url"]
            expected = expected.replace(url, url + "?v=" + asset["digest"][7:19])
        self.assertEqual(self.writes, [{"body": expected}])
        self.release["body"] = expected
        sync.sync(TAG, SOURCE, True)
        self.assertEqual(len(self.writes), 1)

    def test_recheck_keeps_the_build_commit_when_it_differs_from_the_tag(self):
        self.release["body"] = self.release["body"].replace(f"/blob/{TAG}/", f"/blob/{SOURCE}/")
        self.assertEqual(sync.resolve_build(TAG, ""), (TAG, SOURCE))
        with self.assertRaises(ValueError):
            sync.resolve_build("../tag", "")

    def test_fail_closed(self):
        asset = self.release["assets"][0]
        for target, key, value in [
            (self.release, "draft", True),
            (self.release, "tag_name", "v0.1.1"),
            (self.release, "assets", self.release["assets"][:-1]),
            (self.release, "body", self.release["body"] * 2),
            (asset, "browser_download_url", "https://example.com"),
            (asset, "digest", "sha256:" + SOURCE + "0" * 24),
        ]:
            with self.subTest(key=key), patch.dict(target, {key: value}), self.assertRaises(ValueError):
                sync.sync(TAG, SOURCE, True)
        self.sums = self.sums[::-1]
        with self.assertRaisesRegex(ValueError, "GitHub's digest"):
            sync.sync(TAG, SOURCE, True)
        self.assertFalse(self.writes)
