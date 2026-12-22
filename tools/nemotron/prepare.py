"""Prepare one optional Nemotron 3.5 ASR checkpoint in the local evaluation lab."""

import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile


REPO = Path(__file__).resolve().parents[2]
BASE = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models"
# https://api.github.com/repos/k2-fsa/sherpa-onnx/releases/tags/asr-models
ARCHIVES = {
    "160": (475273363, "a81909a1780d84cff16d73c15e13e67d9d81d8839faf14870d507d8499f7a61a"),
    "560": (475271763, "c6bf5e0df765f9d5b43bc9e0536d4b4b3e7d40bdf5ecf13e45f134c51c05ae3a"),
}
FILES = ("encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt")


def extract(archive, destination, name, size, digest):
    with archive.open("rb") as source:
        if (archive.stat().st_size != size
                or hashlib.file_digest(source, "sha256").hexdigest() != digest):
            raise ValueError("Archive size or SHA-256 mismatch")
        source.seek(0)
        # Copy only four regular members to fixed destinations. Never apply
        # archive-supplied links, mode bits, ownership or relative paths.
        expected = {f"{name}/{file}": destination / file for file in FILES}
        remaining = set(expected)
        with tarfile.open(fileobj=source, mode="r|bz2") as tar:
            for entry in tar:
                path = expected.get(entry.name)
                if path is None:
                    continue
                if entry.name not in remaining:
                    raise ValueError("Duplicate checkpoint member")
                remaining.remove(entry.name)
                if not entry.isfile() or not 0 < entry.size <= 700_000_000:
                    raise ValueError("Unexpected checkpoint member")
                with tar.extractfile(entry) as reader, path.open("xb") as writer:
                    shutil.copyfileobj(reader, writer, length=1024 * 1024)
        if remaining:
            raise ValueError("Missing checkpoint files")


def download(url, archive, size):
    # Retry partial transfers without truncating a successful prefix.
    for attempt in range(5):
        result = subprocess.run([
            "curl", "-q", "--fail", "--location", "--proto", "=https",
            "--proto-redir", "=https", "--connect-timeout", "20",
            "--speed-limit", "1024", "--speed-time", "60", "--continue-at", "-",
            "--max-filesize", str(size), "--output", str(archive), url,
        ])
        if result.returncode not in (18, 28, 55, 56) or attempt == 4:
            result.check_returncode()
            break


def prepare(milliseconds):
    root = REPO
    for part in (".local", "model-lab", "nemotron"):
        root /= part
        root.mkdir(exist_ok=True)
        if root.is_symlink() or (hasattr(root, "is_junction") and root.is_junction()):
            raise ValueError("Refusing a linked staging directory")
    output = root / f"{milliseconds}ms"
    if output.exists() or output.is_symlink():
        raise FileExistsError(f"Refusing to replace {output}")
    name = f"sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-{milliseconds}ms-int8-2026-06-11"
    size, digest = ARCHIVES[milliseconds]
    with tempfile.TemporaryDirectory(dir=root) as work:
        archive = root / f"{milliseconds}.tar.bz2"
        if archive.is_symlink() or (archive.exists() and not archive.is_file()):
            raise ValueError("Expected a regular archive")
        if not archive.exists():
            archive = Path(work) / "download.tar.bz2"
            download(f"{BASE}/{name}.tar.bz2", archive, size)
        staged = Path(work) / "checkpoint"
        staged.mkdir()
        extract(archive, staged, name, size, digest)
        staged.rename(output)
    print(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("milliseconds", choices=ARCHIVES)
    prepare(parser.parse_args().milliseconds)
