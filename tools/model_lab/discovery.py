"""Read public model metadata into a fresh developer report. Never resolve weights."""

import argparse
import json
import re
import sys
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from datetime import UTC, datetime
from http.client import HTTPException, HTTPSConnection
from pathlib import Path

from tools.nemotron.prepare import ARCHIVES

from .manifest import CATALOG, RESEARCH, Invalid, load, parse, require, valid_hash

HF = "huggingface.co"
GH = "api.github.com"
MAX_LOOKUPS = 64
SHERPA = "k2-fsa/sherpa-onnx"
TAGS = ("asr-models", "speaker-recongition-models")
REPO = r"[A-Za-z0-9][A-Za-z0-9_.-]{0,127}/[A-Za-z0-9][A-Za-z0-9_.-]{0,127}"
REV = r"[0-9a-f]{40}"
BINARY = (
    ".gguf",
    ".bin",
    ".safetensors",
    ".onnx",
    ".model",
    ".tar.bz2",
    ".nemo",
    ".pt",
    ".h5",
)
LIMIT = 2 * 1024 * 1024


@dataclass
class Source:
    repo: str
    revision: str
    ids: set = field(default_factory=set)
    files: dict = field(default_factory=dict)
    bundles: dict = field(default_factory=dict)
    notes: set = field(default_factory=set)
    expected: dict = field(default_factory=dict)

    def pin(self, name, sha256=None, size=None):
        require(name and (sha256 is None or valid_hash(sha256)), "Invalid file pin")
        require(size is None or (type(size) is int and size > 0), "Invalid file size")
        file = self.files.setdefault(name, {})
        for key, value in (("sha256", sha256), ("size", size)):
            if value is not None:
                require(file.setdefault(key, value) == value, "Conflicting file pins")


def inventory(watch, catalog=CATALOG, pool=RESEARCH):
    sources = {}

    def add(repo, revision, label, license_id=None):
        valid = revision in TAGS if repo == SHERPA else re.fullmatch(REV, revision)
        require(valid and re.fullmatch(REPO, repo), "Invalid repository or revision")
        source = sources.setdefault((repo, revision), Source(repo, revision))
        source.ids.add(label)
        if license_id and repo != SHERPA:
            key = license_id.lower()
            require(
                source.expected.setdefault("license", key) == key,
                "Conflicting licenses",
            )
        return source

    for label, part in catalog.items():
        for file in part["files"]:
            url = file["url"]
            match = re.fullmatch(
                rf"https://huggingface\.co/({REPO})/resolve/({REV})/([^?#]+)(?:\?download=true)?",
                url,
            )
            if match:
                repo, revision, name = match.groups()
            else:
                match = re.fullmatch(
                    r"https://github\.com/k2-fsa/sherpa-onnx/releases/download/([^/]+)/([^/?#]+)",
                    url,
                )
                require(match, "Unsupported catalog URL")
                repo, (revision, name) = SHERPA, match.groups()
            add(repo, revision, label, part["info"]["license"]).pin(name, file["sha256"], file["size"])

    for label, part in pool.items():
        owner, name, *path = part["source"].split("/", 2)
        repo, revision = f"{owner}/{name}", part["revision"]
        if repo == SHERPA:
            if "stride_ms" in part:
                stride = str(part["stride_ms"])
                size, sha = ARCHIVES[stride]
                name = "sherpa-onnx-" + revision.replace("-int8-", f"-{stride}ms-int8-") + ".tar.bz2"
                source = add(repo, "asr-models", label)
                source.pin(name, sha, size)
            else:
                source = add(repo, revision, label)
                source.pin(part["asset"], part["archive_sha256"], part.get("archive_size"))
            source.notes.add("archive_members")
            continue
        source = add(repo, revision, label, part.get("license"))
        if "files" in part:
            for name, sha in part["files"].items():
                source.pin(name, sha)
            if "size" in part:
                source.bundles[label] = (list(part["files"]), part["size"])
        elif path or label in watch["pool_files"]:
            source.pin(
                path[0] if path else watch["pool_files"][label],
                part["sha256"],
                part.get("size"),
            )
        else:
            # The hash of a local conversion doesn't identify the upstream weights.
            source.notes.add("local_conversion")

    for repo, data in watch["models"].items():
        source = add(repo, data["revision"], "watch", data["license"])
        source.expected["gated"] = data.get("gated", False)
        for name, file in data.get("files", {}).items():
            source.pin(name, **file)
    for tag, data in watch["releases"].items():
        source = add(SHERPA, tag, "watch")
        for name, file in data["assets"].items():
            source.pin(name, **file)
    for family in watch["families"]:
        require(re.fullmatch(REPO, family) and family.endswith("-"), "Invalid family filter")
    return sources


def fetch(host, path):
    """No cookies, credentials, environment proxy, redirects or response-supplied URLs."""
    require(host in (HF, GH), "unsupported_host")
    connection = HTTPSConnection(host, timeout=8)
    try:
        connection.request(
            "GET",
            path,
            headers={"Accept": "application/json", "User-Agent": "CueThread-model-lab"},
        )
        response = connection.getresponse()
        require(response.status == 200, f"http_{response.status}")
        require(
            response.headers.get_content_type() == "application/json",
            "unexpected_content_type",
        )
        require('rel="next"' not in response.getheader("Link", ""), "truncated")
        raw = response.read(LIMIT + 1)
        require(len(raw) <= LIMIT, "oversize")
        return parse(raw)
    finally:
        connection.close()


def metadata(repo, revision, get):
    github = repo == SHERPA
    if github:
        obj = get(GH, f"/repos/{SHERPA}/releases/tags/{revision}")
        require(obj["tag_name"] == revision, "wrong_tag")
        items = obj["assets"]
        result = {"revision": revision}
    else:
        path = f"/api/models/{repo}" + (f"/revision/{revision}" if revision else "")
        obj = get(HF, path + "?blobs=true")
        require(obj["id"] == repo and re.fullmatch(REV, obj["sha"]), "wrong_model")
        require(not revision or obj["sha"] == revision, "wrong_revision")
        card = obj.get("cardData") or {}
        license_id = card.get("license")
        if not license_id:
            license_id = next((t[8:] for t in obj.get("tags", []) if t.startswith("license:")), None)
        if isinstance(license_id, list):
            license_id = ",".join(sorted(license_id))
        if license_id == "other":
            license_id = card.get("license_name") or "other"
        gated = obj.get("gated")
        require(gated in (None, False, True, "auto", "manual"), "invalid_gated")
        result = {
            "revision": obj["sha"],
            "license": license_id.lower() if license_id else None,
            "gated": gated,
        }
        items = obj["siblings"]

    require(isinstance(items, list) and 0 < len(items) <= 2048, "invalid_file_list")
    files = {}
    for item in items:
        name = item["name" if github else "rfilename"]
        require(
            isinstance(name, str) and name.isprintable() and 0 < len(name) <= 512 and name not in files,
            "invalid_file",
        )
        size = item.get("size")
        if github:
            digest = item.get("digest") or ""
            sha = digest[7:] if digest.startswith("sha256:") else None
        else:
            sha = (item.get("lfs") or {}).get("sha256")
        blob = item.get("blobId")
        files[name] = {
            "size": size if type(size) is int and size >= 0 else None,
            "sha256": sha if valid_hash(sha) else None,
            "blob": blob if blob and re.fullmatch(REV, blob) else None,
        }
    return {**result, "files": files}


def compare(source, current, previous, watch):
    """Keep upstream commit diffs separate from local SHA-256 verification."""
    changed, unknown, variants, files = [], sorted(source.notes), [], {}
    row = {
        "repo": source.repo,
        "pinned_revision": source.revision,
        "ids": sorted(source.ids),
        "changes": changed,
        "unverified": unknown,
        "files": files,
        "status": "error",
    }
    if not current:
        return row, variants
    head = current["files"]
    old = previous["files"] if previous else {}
    moved = current["revision"] != source.revision
    row.update({k: v for k, v in current.items() if k != "files"})
    uncertain = not previous
    if not previous:
        unknown.append("pinned_revision")
    names = set(source.files)
    if source.repo == SHERPA:
        unknown.append("model_license")
        rule = watch["releases"][source.revision]
        added = head.keys() - names - set(rule["known"])
        variants = [n for n in added if n.startswith(tuple(rule["prefixes"])) and n.endswith(BINARY)]
    else:
        if current["license"] == "other":
            unknown.append("license")
            uncertain = True
        for key in ("license", "gated"):
            expected = source.expected.get(key, (previous or {}).get(key))
            if expected is None or current[key] is None:
                unknown.append(key)
                uncertain = True
            elif current[key] != expected:
                changed.append(key)
                row["expected_" + key] = expected
        if previous:
            variants = [n for n in head.keys() - old.keys() if n.endswith(BINARY)]
        if not names or moved:
            names.update(n for n in (old or head) if n.endswith(BINARY))
        if not names:
            unknown.append("model_files")
            uncertain = True

    for name in sorted(names):
        if name not in head:
            changed.append("missing:" + name)
            continue
        item, prior = head[name], old.get(name, {})
        file = files[name] = {key: item[key] for key in ("size", "sha256")}
        # Git blob IDs are useful for revision diffs, never as SHA-256 pins.
        same_blob = bool(item["blob"] and prior.get("blob") == item["blob"])
        for key in ("size", "sha256"):
            expected = source.files.get(name, {}).get(key)
            if expected is None and moved:
                expected = prior.get(key)
            if item[key] is None:
                unknown.append(key + ":" + name)
            elif expected is None and moved:
                unknown.append("pinned_" + key + ":" + name)
            elif expected is None and name in source.files:
                unknown.append("unpinned_" + key + ":" + name)
            if moved and (item[key] is None or expected is None) and (name.endswith(BINARY) or not same_blob):
                uncertain = True
            if expected is not None and item[key] is not None and expected != item[key]:
                file["expected_" + key] = expected
                changed.append(("binary_" if name.endswith(BINARY) else "file_") + key + ":" + name)
        if moved and prior.get("blob") and item["blob"] and prior["blob"] != item["blob"] and not item["sha256"]:
            changed.append("file_blob:" + name)
    for label, (members, total) in source.bundles.items():
        sizes = [head.get(name, {}).get("size") for name in members]
        if None in sizes:
            unknown.append("bundle_size:" + label)
        elif sum(sizes) != total:
            changed.append("bundle_size:" + label)
    if changed or variants:
        row["status"] = "changed"
    elif moved:
        row["status"] = "revision_unverified" if uncertain else "revision_only"
    else:
        row["status"] = "unchanged"
    return row, [f"{source.repo}@{current['revision']}/{n}" for n in sorted(variants)]


def scan(watch, sources, get=fetch):
    errors, variants, rows = [], set(), []
    repos = {source.repo for source in sources.values()}

    def request(key):
        repo, revision = key
        try:
            if revision == "family":
                author, prefix = repo.split("/")
                items = get(HF, f"/api/models?author={author}&search={prefix}&limit=100")
                require(isinstance(items, list) and len(items) < 100, "truncated")
                known = {repo + suffix for suffix in watch["families"][repo]} | repos
                return {i["id"] for i in items if re.fullmatch(REPO, i["id"]) and i["id"].startswith(repo)} - known
            return metadata(repo, revision, get)
        except (OSError, HTTPException):
            code = "network_error"
        except Invalid as error:
            code = str(error)
        except (ValueError, AttributeError, KeyError, TypeError, RecursionError):
            code = "malformed_metadata"
        errors.append({"repo": repo, "revision": revision, "code": code})
        return None

    def latest(repo, revision):
        return (repo, revision if repo == SHERPA else "")

    with ThreadPoolExecutor(max_workers=4) as workers:
        keys = sorted({latest(*key) for key in sources} | {(name, "family") for name in watch["families"]})
        require(len(keys) <= MAX_LOOKUPS, "Too many repositories for a single scan. Select a registered --repo.")
        results = dict(zip(keys, workers.map(request, keys)))
        older = [key for key in sorted(sources) if (head := results[latest(*key)]) and head["revision"] != key[1]]
        # A new pin costs no extra lookup until the publisher moves the head.
        # Preserve current metadata even if a large batch of revisions changed.
        remaining = MAX_LOOKUPS - len(keys)
        pinned = older[:remaining]
        results.update(zip(pinned, workers.map(request, pinned)))
        for repo, revision in older[remaining:]:
            results[repo, revision] = None
            errors.append({"repo": repo, "revision": revision, "code": "lookup_limit"})
    for family in watch["families"]:
        variants.update(results[family, "family"] or ())
    for key in sorted(sources):
        head = results[latest(*key)]
        row, added = compare(sources[key], head, results.get(key, head), watch)
        rows.append(row)
        variants.update(added)
    summary = {
        "sources": len(rows),
        "changed": sum(r["status"] == "changed" for r in rows),
        "revision_only": sum(r["status"] == "revision_only" for r in rows),
        "added_variants": len(variants),
        "unverified": sum(bool(r["unverified"]) for r in rows),
        "errors": len(errors),
    }
    return {
        "schema": 1,
        "checked_at": datetime.now(UTC).isoformat(),
        "release": False,
        "summary": summary,
        "sources": rows,
        "added_variants": sorted(variants),
        "errors": sorted(errors, key=lambda e: (e["repo"], e["revision"])),
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", help="Only check a registered owner/name, skipping family searches")
    dest = parser.add_mutually_exclusive_group()
    dest.add_argument("--output", type=Path, help="New JSON file. Defaults to standard output.")
    dest.add_argument("--daily", type=Path, metavar="DIR", help="Reuse today's UTC report in DIR")
    args = parser.parse_args(argv)
    try:
        require(args.repo is None or not args.daily, "Use --output for a repository-specific report.")
        if args.daily:
            day = datetime.now(UTC).date().isoformat()
            args.output = args.daily / f"model-scan-{day}.json"
            require(not args.output.is_symlink(), "Unexpected report link")
            if args.output.exists():
                cached = load(args.output)
                require(
                    cached["schema"] == 1 and cached["release"] is False and cached["checked_at"].startswith(day + "T"),
                    "Unexpected daily report",
                )
                print(json.dumps(cached["summary"]))
                return int(bool(cached["errors"]))
        require(
            not args.output or not (args.output.exists() or args.output.is_symlink()),
            "Output exists",
        )
        watch = load(Path(__file__).with_name("watch.json"))
        sources = inventory(watch)
        if args.repo is not None:
            sources = {key: value for key, value in sources.items() if key[0] == args.repo}
            require(sources, "Choose a repository from the registered sources.")
            watch = dict(watch, families={})
        report = scan(watch, sources)
        text = json.dumps(report, indent=2) + "\n"
        if args.output:
            with args.output.open("x", encoding="utf-8") as file:
                file.write(text)
            if args.daily:
                print(json.dumps(report["summary"]))
        else:
            sys.stdout.write(text)
        return int(bool(report["errors"]))
    except Invalid as error:
        parser.error(str(error))
    except (OSError, KeyError, TypeError, ValueError, AttributeError):
        parser.error("Check the local pins and use a new report path in an existing directory.")


if __name__ == "__main__":
    raise SystemExit(main())
