"""Preview or apply verified CueThread release link changes with gh."""

import argparse
import difflib
import hashlib
import json
import re
import subprocess

REPO = "purpleeddy/cue-thread"
BASE = f"https://github.com/{REPO}"
TAG = r"v[0-9]+\.[0-9]+\.[0-9]+"
SUMS = "SHA256SUMS.txt"
BINARIES = (
    "CueThread-macos-arm64.dmg",
    "CueThread-windows-x64-Setup.exe",
    "CueThread-windows-x64-Portable.zip",
    "CueThread-linux-x64.deb",
)


def api(path, *args, data=None):
    return subprocess.check_output(
        ["gh", "api", "--hostname", "github.com", f"repos/{REPO}/{path}", *args], input=data
    )


def verified_links(release, tag):
    if (
        release["tag_name"] != tag
        or release["html_url"] != f"{BASE}/releases/tag/{tag}"
        or release["draft"] is not False
        or release["prerelease"] is not False
    ):
        raise ValueError("Expected a published stable release for the requested tag")
    assets = {item["name"]: item for item in release["assets"]}
    if len(release["assets"]) != 5 or set(assets) != {*BINARIES, SUMS}:
        raise ValueError("Expected exactly four packages and SHA256SUMS.txt")
    for name, asset in assets.items():
        if (
            asset["state"] != "uploaded"
            or asset["size"] <= 0
            or asset["browser_download_url"] != f"{BASE}/releases/download/{tag}/{name}"
            or not re.fullmatch(r"sha256:[0-9a-f]{64}", asset["digest"])
        ):
            raise ValueError(f"Invalid release metadata for {name}")

    manifest = assets[SUMS]
    raw = api(f"releases/assets/{int(manifest['id'])}", "-H", "Accept: application/octet-stream")
    if len(raw) != manifest["size"] or "sha256:" + hashlib.sha256(raw).hexdigest() != manifest["digest"]:
        raise ValueError("SHA256SUMS.txt does not match GitHub's digest or size")
    lines = raw.decode("ascii").splitlines()
    expected = [f"{assets[name]['digest'][7:]}  {name}" for name in BINARIES]
    if sorted(lines) != sorted(expected):
        raise ValueError("SHA256SUMS.txt does not match the four package digests")
    return {
        name: asset["browser_download_url"] + "?v=" + asset["digest"][7:19]
        for name, asset in assets.items()
    }


def update_body(body, links, tag, source):
    def replace_one(text, pattern, url):
        result, count = re.subn(r"(?<=\]\()" + pattern + r"(?=\))", url, text)
        if count != 1:
            raise ValueError(f"Expected exactly one Markdown link for {url}")
        return result

    root = re.escape(BASE)
    for name, url in links.items():
        path = re.escape(f"{BASE}/releases/download/{tag}/{name}")
        body = replace_one(body, path + r"(?:\?v=[a-f0-9]{12})?", url)
    for doc in ("guide.md", "platform.md"):
        pattern = rf"{root}/blob/(?:{re.escape(tag)}|[a-f0-9]{{40}})/docs/{re.escape(doc)}"
        body = replace_one(body, pattern, f"{BASE}/blob/{source}/docs/{doc}")
    return body


def resolve_build(tag, source):
    if tag == "latest":
        tag = json.loads(api("releases/latest"))["tag_name"]
    if not re.fullmatch(TAG, tag):
        raise ValueError("Unexpected release tag")
    if not source:
        # Keep the verified source for an existing build, even if its tag is older.
        body = json.loads(api(f"releases/tags/{tag}"))["body"]
        pinned = set(
            re.findall(re.escape(BASE) + r"/blob/([a-f0-9]{40})/docs/(?:guide|platform)\.md", body)
        )
        if len(pinned) > 1:
            raise ValueError("Conflicting build commits in release notes")
        source = pinned.pop() if pinned else json.loads(api(f"commits/{tag}"))["sha"]
    return tag, source


def sync(tag, source, apply=False):
    if not re.fullmatch(TAG, tag) or not re.fullmatch("[0-9a-f]{40}", source):
        raise ValueError("Expected a vX.Y.Z tag and a full lowercase source commit SHA")
    if json.loads(api(f"commits/{source}"))["sha"] != source:
        raise ValueError("Unexpected source commit")
    path = f"releases/tags/{tag}"
    release = json.loads(api(path))
    links = verified_links(release, tag)
    old = release["body"]
    new = update_body(old, links, tag, source)
    if old == new:
        print("Release links are up to date.")
        return
    print(
        "\n".join(difflib.unified_diff(old.splitlines(), new.splitlines(), tag, "proposed", lineterm=""))
    )
    if apply:
        current = json.loads(api(path))
        if any(current[k] != release[k] for k in ("id", "body", "tag_name", "draft", "prerelease")) or (
            verified_links(current, tag) != links
        ):
            raise ValueError("Release changed during verification. Run again.")
        result = api(
            f"releases/{int(release['id'])}",
            "-X",
            "PATCH",
            "--input",
            "-",
            data=json.dumps({"body": new}).encode(),
        )
        if json.loads(result)["body"] != new:
            raise ValueError("GitHub returned a different release body")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("--source", default="", help="Full commit SHA used to build the packages")
    parser.add_argument(
        "--apply", action="store_true", help="Write the proposed release notes to GitHub"
    )
    args = parser.parse_args()
    try:
        sync(*resolve_build(args.tag, args.source), apply=args.apply)
    except (ValueError, KeyError, TypeError, OSError, subprocess.CalledProcessError) as exc:
        parser.exit(1, f"Cannot sync release links: {exc}\n")


if __name__ == "__main__":
    main()
