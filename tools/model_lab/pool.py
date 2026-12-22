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
    verify_models,
)


def verify(root, name):
    require(name in RESEARCH, "Unknown candidate ID")
    entry = RESEARCH[name]
    require(entry["route"] != "disabled", entry.get("reason", "Disabled candidate"))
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
    parser.add_argument("--export", metavar="FILENAME", help="New pins JSON under the staging root")
    args = parser.parse_args(argv)
    if not args.ids and not args.export:
        print(json.dumps({k: v["route"] for k, v in RESEARCH.items()}, indent=2))
        return 0
    try:
        require(args.ids and len(args.ids) == len(set(args.ids)), "Supply distinct candidate IDs")
        pins = {name: verify(args.root, name) for name in args.ids}
        if args.export:
            require(all(pins.values()), "CT2 bundles run offline only and cannot use native --pins")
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
        print("Check local files, snapshot metadata and fresh output filename", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
