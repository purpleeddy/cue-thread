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


def build_recipe(ref):
    data = subprocess.check_output(["git", "show", f"{ref}:.github/workflows/build.yml"])
    return re.sub(rb"(?m)^    paths-ignore:\n(?:      - [^\n]+\n)+", b"", data, count=1)


def verify_build(source, target):
    """Allow only documentation, release tooling and build trigger changes."""
    if not all(re.fullmatch("[a-f0-9]{40}", ref) for ref in (source, target)):
        raise ValueError("Invalid build or release commit")
    subprocess.run(["git", "merge-base", "--is-ancestor", source, target], check=True)
    changes = (
        subprocess.check_output(
            ["git", "diff", "--name-only", "--no-renames", "-z", source, target, "--"]
        )
        .decode()
        .split("\0")
    )
    for path in filter(None, changes):
        if path.startswith(("docs/", ".github/release-notes/")) or path in {
            "README.md",
            ".gitignore",
            ".github/packaging/release.md",
            ".github/workflows/sign.yml",
            "support/prepare_release.py",
            "support/notarize-dmg.sh",
            "tests/test_prepare_release.py",
        }:
            continue
        if path == ".github/workflows/build.yml":
            # A trigger filter may change without changing the package recipe.
            if build_recipe(source) == build_recipe(target):
                continue
        raise ValueError(f"Build input changed: {path}. Run Desktop builds on main.")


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


def pending_draft(tag):
    releases = json.loads(api("releases?per_page=100", "--paginate", "--slurp"))
    matches = [item for page in releases for item in page if item["tag_name"] == tag]
    if not matches:
        return None
    item = matches[0]
    if (
        len(matches) != 1
        or item.get("draft") is not True
        or item.get("prerelease") is not False
        or item.get("assets") != []
        or item.get("name") != f"CueThread {tag[1:]}"
        or item.get("target_commitish") != "main"
        or item.get("body") != release_body(tag, tag)
    ):
        raise ValueError("Existing release or modified draft requires manual review")
    return item


def release_body(tag, sha):
    if not re.fullmatch(TAG, tag):
        raise ValueError("Invalid release tag")
    path = Path(".github/release-notes") / f"{tag}.md"
    notes = path.read_text(encoding="utf-8").strip()
    if not notes or "## 다운로드" in notes.splitlines():
        raise ValueError(f"Expected version changes without a download section in {path}")
    template = Path(".github/packaging/release.md").read_text(encoding="utf-8")
    return template.format(
        notes=notes, assets=f"{BASE}/releases/download/{tag}", docs=f"{BASE}/blob/{sha}/docs"
    )


def prepare(directory, tag, sha):
    body = release_body(tag, sha)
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
    return update_body(body, links, tag, sha), digests


def publish(tag, sha):
    existing = pending_draft(tag)
    directory = Path("packages")
    body, digests = prepare(directory, tag, sha)
    if existing:
        endpoint = f"releases/{int(existing['id'])}"
        draft = json.loads(api(endpoint))
        if any(
            draft.get(k) != existing[k]
            for k in ("draft", "prerelease", "assets", "name", "tag_name", "target_commitish", "body")
        ):
            raise ValueError("Release draft changed before upload")
    else:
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
        or current["body"] != (existing["body"] if existing else body)
        or current.get("prerelease") is not False
        or current.get("name") != f"CueThread {tag[1:]}"
        or len(current["assets"]) != len(expected)
        or actual != expected
    ):
        raise ValueError("Draft or uploaded package digests changed")
    check_source(tag, sha)
    api(
        endpoint,
        "-X",
        "PATCH",
        "--input",
        "-",
        data=json.dumps({"draft": False, "body": body, "target_commitish": sha}).encode(),
    )
    sync(tag, sha)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["check", "publish", "verify-build"])
    parser.add_argument("ref")
    args = parser.parse_args()
    commit = os.environ["GITHUB_SHA"]
    if args.action == "verify-build":
        verify_build(args.ref, commit)
        raise SystemExit(0)
    check_source(args.ref, commit)
    if args.action == "check":
        release_body(args.ref, commit)
        pending_draft(args.ref)
    else:
        publish(args.ref, commit)
