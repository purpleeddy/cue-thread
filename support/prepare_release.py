"""Publish only verified artifacts from the tagged main build."""

import argparse
import hashlib
import json
import os
import plistlib
import re
import subprocess
from pathlib import Path

import tomllib

from support.sync_release_links import BASE, BINARIES, REPO, SUMS, TAG, api, sync, update_body


def check_source(tag, sha):
    if not re.fullmatch(TAG, tag) or not re.fullmatch("[a-f0-9]{40}", sha):
        raise ValueError("Invalid release tag or commit")
    version = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
    mac_version = plistlib.loads(Path("support/Info.plist").read_bytes())["CFBundleShortVersionString"]
    if tag != f"v{version}" or mac_version != version:
        raise ValueError("Tag, Cargo and app versions must match")
    for ref in ("heads/main", f"tags/{tag}"):
        if json.loads(api(f"commits/{ref}"))["sha"] != sha:
            raise ValueError("Release requires the current main commit and its matching tag")


def ensure_unpublished(tag):
    releases = json.loads(api("releases?per_page=100", "--paginate", "--slurp"))
    if any(item["tag_name"] == tag for page in releases for item in page):
        raise ValueError("Release or draft already exists for this tag")


def prepare(directory, tag, sha):
    digests = {}
    for name in BINARIES:
        path = directory / name
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Invalid package: {name}")
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        if (directory / f"{name}.sha256").read_text().strip() != f"{digest}  {name}":
            raise ValueError(f"Checksum mismatch: {name}")
        digests[name] = digest

    manifest = "".join(f"{value}  {name}\n" for name, value in digests.items()).encode()
    with (directory / SUMS).open("xb") as output:
        output.write(manifest)
    digests[SUMS] = hashlib.sha256(manifest).hexdigest()
    assets = f"{BASE}/releases/download/{tag}"
    links = {name: f"{assets}/{name}?v={value[:12]}" for name, value in digests.items()}
    template = Path(".github/packaging/release.md").read_text(encoding="utf-8")
    body = template.format(assets=assets, docs=f"{BASE}/blob/{sha}/docs")
    return update_body(body, links, tag, sha), digests


def publish(tag, sha):
    ensure_unpublished(tag)
    directory = Path("packages")
    body, digests = prepare(directory, tag, sha)
    # Create a new draft only. Never replace files on a published release.
    draft = json.loads(
        api(
            "releases",
            "-X",
            "POST",
            "--input",
            "-",
            data=json.dumps(
                dict(
                    tag_name=tag,
                    target_commitish=sha,
                    name=f"CueThread {tag[1:]}",
                    body=body,
                    draft=True,
                )
            ).encode(),
        )
    )
    endpoint = f"releases/{int(draft['id'])}"
    subprocess.run(
        ["gh", "release", "upload", tag, "--repo", REPO, *(directory / name for name in digests)],
        check=True,
    )
    current = json.loads(api(endpoint))
    expected = {name: f"sha256:{digest}" for name, digest in digests.items()}
    actual = {item["name"]: item["digest"] for item in current["assets"] if item["state"] == "uploaded"}
    if (
        not current["draft"]
        or current["tag_name"] != tag
        or current["body"] != body
        or len(current["assets"]) != len(expected)
        or actual != expected
    ):
        raise ValueError("Draft or uploaded package digests changed")
    check_source(tag, sha)
    api(endpoint, "-X", "PATCH", "--input", "-", data=b'{"draft":false}')
    sync(tag, sha)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["check", "publish"])
    parser.add_argument("tag")
    args = parser.parse_args()
    commit = os.environ["GITHUB_SHA"]
    check_source(args.tag, commit)
    if args.action == "check":
        ensure_unpublished(args.tag)
    else:
        publish(args.tag, commit)
