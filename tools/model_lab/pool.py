"""List pinned research candidates or verify selected local files and export native pins."""

import argparse
import hashlib
import json
import sys
from pathlib import Path

from tools.nemotron.prepare import ARCHIVES

from .manifest import (
    RESEARCH,
    ROOT,
    Invalid,
    asr_pins,
    digest,
    model,
    require,
    valid_hash,
    verify_models,
)


def verify_onnx(root, entry):
    """Check the entire offline bundle, including nested tokenizers, before import."""
    folder = root / entry["path"]
    files = entry["files"]
    require(entry["sha256"] in files.values(), "Missing primary ONNX pin")
    for parent in (folder, *folder.parents):
        require(not parent.is_symlink(), "Unexpected link in ONNX path")
        if parent == root:
            break
    seen = set()
    size = 0
    for path in folder.rglob("*"):
        require(not path.is_symlink(), "Unexpected link in ONNX bundle")
        if path.is_dir():
            continue
        name = path.relative_to(folder).as_posix()
        require(name in files and path.is_file(), "Unpinned ONNX file")
        size += path.stat().st_size
        require(
            size <= entry["size"] and valid_hash(files[name]) and digest(path) == files[name],
            "ONNX file SHA-256 mismatch",
        )
        seen.add(name)
    require(seen == files.keys() and size == entry["size"], "Incomplete ONNX bundle")


def verify(root, name, *, lab_cohere=False):
    require(name in RESEARCH, "Unknown candidate ID")
    entry = RESEARCH[name]
    require(entry["route"] != "disabled", entry.get("reason", "Disabled candidate"))
    if entry["route"] == "onnx":
        verify_onnx(root, entry)
        if name == "cohere2nano" and lab_cohere:
            pin = {"path": entry["path"], "lab_adapter": name, "files": entry["files"]}
            model(name, pin, root)
            return pin
        return None
    if entry["route"] == "ct2":
        from .ct2 import verify_bundle

        info = verify_bundle(root / entry["path"])
        content = json.dumps(info["files"], sort_keys=True, separators=(",", ":")).encode()
        require(
            info["id"] == entry["source"]
            and info["revision"] == entry["revision"]
            and info["files"]["model/model.bin"] == entry["sha256"]
            and hashlib.sha256(content).hexdigest() == entry["bundle_sha256"],
            "Unrecognized CT2 build or tokenizer",
        )
        return None

    pin = {"path": entry["path"]}
    if "stride_ms" in entry:
        stride = str(entry["stride_ms"])
        archive = root / "nemotron" / (stride + ".tar.bz2")
        if archive.exists():
            size, sha = ARCHIVES[stride]
            require(
                not archive.is_symlink()
                and archive.is_file()
                and archive.stat().st_size == size
                and digest(archive) == sha,
                "Nemotron archive mismatch",
            )
    if "stride_ms" in entry or "files" in entry:
        pin["files"] = asr_pins(entry)
    else:
        pin["sha256"] = entry["sha256"]
    if "translator" in entry:
        pin["translator"] = entry["translator"]
    verify_models({name: model(name, pin, root)})
    return pin


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ids", nargs="*")
    parser.add_argument("--root", type=Path, default=ROOT / ".local/model-lab")
    parser.add_argument("--lab-cohere", action="store_true", help="Cohere v2, Mac development build only")
    parser.add_argument("--export", metavar="FILENAME", help="New pins JSON under the staging root")
    args = parser.parse_args(argv)
    if not args.ids and not args.export:
        print(json.dumps({k: v["route"] for k, v in RESEARCH.items()}, indent=2))
        return 0
    try:
        require(
            args.ids and len(args.ids) == len(set(args.ids)),
            "Supply distinct candidate IDs",
        )
        pins = {name: verify(args.root, name, lab_cohere=args.lab_cohere) for name in args.ids}
        if args.export:
            require(
                all(pins.values()),
                "No native lab adapter selected for this CT2 or ONNX bundle",
            )
            require(
                Path(args.export).name == args.export and args.export.endswith(".json"),
                "Use a local JSON filename for --export",
            )
            with (args.root / args.export).open("x", encoding="utf-8") as stream:
                json.dump(pins, stream, indent=2)
                stream.write("\n")
        print(json.dumps({"verified": args.ids, "release": False}))
        return 0
    except Invalid as error:
        print(error, file=sys.stderr)
    except (OSError, ValueError, KeyError, TypeError):
        print(
            "Check local files, snapshot metadata and fresh output filename",
            file=sys.stderr,
        )
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
