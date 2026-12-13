#!/usr/bin/env python3
"""Install CueThread's separate offline speaker model; never installs on open.

Run with native Apple Silicon CPython 3.12:
  /opt/homebrew/bin/python3.12 -I support/speaker_install.py
Existing translation/ASR runtimes are never changed. Requires macOS 14+.
"""

from __future__ import annotations

import argparse
import fcntl
import hashlib
import json
import os
import platform
import subprocess
import sys
import urllib.request
import uuid
from pathlib import Path

MODEL = "wespeaker_en_voxceleb_resnet34.onnx"
MODEL_BYTES = 26_534_404
MODEL_SHA = "6928c40c3b5c695352998c261cb6f2250c4e52a991e324c0f63c2e10fe7c31f8"
MODEL_URL = "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/" + MODEL


def default_root():
    return Path(
        os.environ.get(
            "CUETHREAD_SPEAKER_HOME",
            str(Path.home() / "Library/Application Support/CueThread/SpeakerModels"),
        )
    )


def run(command, timeout=180):
    result = subprocess.run(
        [str(x) for x in command],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        timeout=timeout,
        check=False,
    )
    if result.returncode:
        # Installation only: no meeting input is ever passed to these commands.
        raise RuntimeError(result.stdout[-3000:].decode("utf-8", errors="replace"))


def install(root: Path):
    if platform.system() != "Darwin" or platform.machine() != "arm64" or sys.version_info[:2] != (3, 12):
        raise RuntimeError(
            "Run with CPython 3.12 for Apple silicon using /opt/homebrew/bin/python3.12 -I support/speaker_install.py"
        )
    root = root.expanduser()
    if not root.is_absolute():
        raise ValueError("The speaker model path must be absolute.")
    root.mkdir(parents=True, exist_ok=True, mode=0o700)
    support = Path(__file__).resolve().parent
    with (root / ".install.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        name = "v1-" + uuid.uuid4().hex
        release = root / "releases" / name
        release.mkdir(parents=True, mode=0o700)
        print("Installing the dedicated speaker runtime and WeSpeaker model (26.5 MB)…", flush=True)
        run([sys.executable, "-I", "-m", "venv", release / "runtime"], timeout=90)
        python = release / "runtime/bin/python3"
        run(
            [
                python,
                "-I",
                "-m",
                "pip",
                "--isolated",
                "install",
                "--no-input",
                "--disable-pip-version-check",
                "--no-cache-dir",
                "--no-deps",
                "--require-hashes",
                "--only-binary=:all:",
                "-r",
                support / "speaker-requirements.txt",
            ],
            timeout=600,
        )
        destination = release / MODEL
        digest = hashlib.sha256()
        count = 0
        request = urllib.request.Request(
            MODEL_URL, headers={"User-Agent": "CueThread-Speaker-Installer/1"}
        )
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(request, timeout=45) as response, destination.open("xb") as output:
            if not response.geturl().startswith("https://"):
                raise RuntimeError("Unsafe speaker model download redirect")
            while chunk := response.read(1024 * 1024):
                count += len(chunk)
                if count > MODEL_BYTES:
                    raise RuntimeError("Speaker model exceeds the pinned size.")
                digest.update(chunk)
                output.write(chunk)
            output.flush()
            os.fsync(output.fileno())
        if count != MODEL_BYTES or digest.hexdigest() != MODEL_SHA:
            raise RuntimeError("Speaker model failed size or SHA-256 verification.")
        # Probe the shipped worker, not any code downloaded with the model.
        probe = subprocess.run(
            [str(python), "-I", "-u", str(support / "speaker_worker.py"), "--model", str(destination)],
            input=b"",
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=30,
            check=True,
        )
        hello = json.loads(probe.stdout)
        if (
            hello.get("ready") is not True
            or hello.get("dimension") != 256
            or hello.get("model_sha256") != MODEL_SHA
        ):
            raise RuntimeError("Speaker runtime verification failed.")
        manifest = {
            "schema": 1,
            "directory": name,
            "sherpa_version": "2.0.4",
            "model": MODEL,
            "model_bytes": MODEL_BYTES,
            "model_sha256": MODEL_SHA,
        }
        temporary = root / ("active." + uuid.uuid4().hex + ".json")
        with temporary.open("x", encoding="utf-8") as output:
            json.dump(manifest, output, indent=2)
            output.write("\n")
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, root / "active.json")
        print("Installation complete at " + str(root), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=default_root())
    args = parser.parse_args()
    try:
        install(args.root)
    except Exception as exc:
        print("Speaker model installation failed: " + str(exc), file=sys.stderr)
        raise SystemExit(1) from None
