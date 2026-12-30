"""Build speech-en-ko-v1 from local public datasets. No downloads or model runs."""

import argparse
import hashlib
import json
import subprocess
import sys
import tarfile
from collections import defaultdict
from pathlib import Path
from tempfile import TemporaryDirectory

from . import clips, manifest, reference
from .__main__ import INVALID
from .manifest import require

PINS = Path(__file__).with_suffix(".json")


def fleurs(files, group, wanted):
    locale, archive = ("ko_kr", "ko.tar.gz") if group == "fleurs-ko" else ("en_us", "en_us-audio-test.tar.gz")
    lines = files[f"{locale}-test.tsv"].read_text(encoding="utf-8").splitlines()
    texts = {row[1]: row[2] for row in (line.split("\t") for line in lines) if len(row) == 7}
    with tarfile.open(files[archive], "r|gz") as stream:
        for entry in stream:
            name = Path(entry.name).name
            if entry.isfile() and name in wanted:
                yield name, texts[name], stream.extractfile(entry).read()


def parquet(path, group, wanted):
    import pyarrow.parquet as pq

    column = "transcription" if group == "earnings22" else "text"
    # Origins are zero-based rows across the entire pinned shard.
    offset = 0
    with pq.ParquetFile(path) as source:
        for batch in source.iter_batches(batch_size=8, columns=["audio", column], use_threads=False):
            for index in range(batch.num_rows):
                if offset + index in wanted:
                    yield (
                        offset + index,
                        batch.column(column)[index].as_py(),
                        batch.column("audio")[index].as_py()["bytes"],
                    )
            offset += batch.num_rows
            if not wanted:
                break


def decode(raw):
    return subprocess.run(
        [
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "pipe",
            "-threads",
            "1",
            "-i",
            "pipe:0",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-f",
            "s16le",
            "pipe:1",
        ],
        input=raw,
        capture_output=True,
        check=True,
        timeout=45,
    ).stdout


def build(source, output, ko_audio=None):
    require(not output.exists(), "Choose a new directory for the local reference clips")
    pins = manifest.load(PINS)
    files = {name: source / name for name in pins["sources"]}
    if ko_audio:
        files["ko.tar.gz"] = ko_audio
    for name, pin in pins["sources"].items():
        require(files[name].is_file() and manifest.digest(files[name]) == pin["sha256"], f"Missing or changed {name}")

    groups = defaultdict(dict)
    for index, (group, origin) in enumerate(pins["order"]):
        require(origin not in groups[group], "Duplicate reference origin")
        groups[group][origin] = index
    with TemporaryDirectory(dir=output.parent) as tmp:
        folder = Path(tmp) / "clips"
        folder.mkdir(mode=0o700)
        rows = [None] * len(pins["order"])
        for group, wanted in groups.items():
            if group in ("fleurs", "fleurs-ko"):
                data = fleurs(files, group, wanted)
            else:
                data = parquet(files[group + ".parquet"], group, wanted)
            for origin, text, raw in data:
                index = wanted.pop(origin)
                pcm = decode(raw)
                name = f"{index:03}.pcm"
                (folder / name).write_bytes(pcm)
                rows[index] = {
                    "source": "ko" if group == "fleurs-ko" else "en",
                    "reference": text,
                    "audio": name,
                    "pcm_sha256": hashlib.sha256(pcm).hexdigest(),
                }
            require(not wanted, "Reference recording missing from source")
        path = folder / "clips.jsonl"
        path.write_text("".join(json.dumps(row, ensure_ascii=False) + "\n" for row in rows), encoding="utf-8")

        require(
            clips.corpus_digest(clips.clips(path)) == reference.SPEECH, "Decoded inputs differ from speech-en-ko-v1"
        )
        folder.rename(output)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="Directory containing the files named in reference_data.json")
    parser.add_argument("output", type=Path, help="New local directory for clips.jsonl and PCM files")
    parser.add_argument("--ko-audio", type=Path, help="Alternate location of ko.tar.gz")
    args = parser.parse_args(argv)
    try:
        build(args.source, args.output, args.ko_audio)
    except manifest.Invalid as error:
        print(error, file=sys.stderr)
        return 2
    except (*INVALID, ImportError, tarfile.TarError, subprocess.SubprocessError):
        print("Check local sources, output directory, pyarrow and ffmpeg.", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
