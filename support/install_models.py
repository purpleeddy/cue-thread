#!/usr/bin/env python3
"""Explicit, one-time CueThread model installation; never called by inference.

Run: python3 support/install_models.py [--root /absolute/cache/directory]
Requires native Apple Silicon Python 3.10–3.13 and Xcode Command Line Tools.
Downloads public models and fixed Python packages, builds pinned llama.cpp, and
atomically publishes active.json only after all hashes and runtime probes pass.
"""

from __future__ import annotations

import argparse
import atexit
import hashlib
import json
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

HY_REV = "02969629feae5b30a9c084179517a5de188f8862"
HY_FILE = "Hy-MT3-1.8B-Q8_0.gguf"
HY_SHA = "03e246991a57d31fe01ac203331e032eabd327ffd0098e570411b811f6119af8"
HY_SIZE = 1_908_528_448
QWEN_REV = "a8379a2e2f9e313c9292cdf1af4055ab56d50d55"
QWEN_SHA = "bf304b009cc7eca79283056f787b44c952d24ac22cec787b39732bba3c23c13c"
QWEN_SIZE = 2_467_859_030
LLAMA_REV = "1579b02545274244eb159d204218d8dfab37baf0"
QWEN_FILES = {
    ".gitattributes",
    "README.md",
    "chat_template.json",
    "config.json",
    "generation_config.json",
    "merges.txt",
    "model.safetensors",
    "model.safetensors.index.json",
    "preprocessor_config.json",
    "tokenizer_config.json",
    "vocab.json",
}
MODEL_BYTES = HY_SIZE + QWEN_SIZE
CHILDREN = set()


def progress(message):
    print(message, flush=True)


def default_root():
    override = os.environ.get("CUETHREAD_MODEL_HOME")
    return (
        Path(override).expanduser()
        if override
        else Path.home() / "Library/Application Support/CueThread/LocalModels"
    )


def cleanup_children():
    for child in list(CHILDREN):
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait(timeout=2)


def watch_parent():
    parent = os.getppid()

    def watch():
        while True:
            time.sleep(0.5)
            if os.getppid() != parent:
                if os.getpgrp() == os.getpid():
                    os.killpg(os.getpgrp(), signal.SIGTERM)
                    time.sleep(0.75)
                    os.killpg(os.getpgrp(), signal.SIGKILL)
                else:
                    cleanup_children()
                    os._exit(1)
                return

    threading.Thread(target=watch, daemon=True, name="installer-parent-watchdog").start()


def run(command, *, cwd=None, timeout=600, env=None, capture=False):
    # No shell and no user-derived executable arguments. Keeping a temporary
    # runtime-build log avoids pipe deadlocks. It never contains meeting input.
    with tempfile.TemporaryFile() as log:
        child = subprocess.Popen(
            [str(arg) for arg in command],
            cwd=cwd,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=subprocess.STDOUT,
            env=env,
        )
        CHILDREN.add(child)
        try:
            child.wait(timeout=timeout)
            if child.returncode:
                raise RuntimeError(
                    f"{Path(str(command[0])).name} failed during installation (exit code {child.returncode}). "
                    "Check your Python version, Xcode Command Line Tools, and internet connection, then retry."
                )
            if capture:
                log.seek(0)
                return log.read(512_000).decode("utf-8", errors="replace")
        except subprocess.TimeoutExpired:
            child.terminate()
            try:
                child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait(timeout=2)
            raise RuntimeError(
                f"{Path(str(command[0])).name} timed out during installation. Check your internet connection and retry."
            ) from None
        finally:
            CHILDREN.discard(child)


def download(url, destination, size, expected_hash, algorithm="sha256"):
    if not url.startswith("https://"):
        raise ValueError("HTTPS downloads only")
    destination.parent.mkdir(parents=True, exist_ok=True)
    temporary = destination.with_name(destination.name + ".part")
    digest = hashlib.new(algorithm)
    if algorithm == "sha1":
        # Small Hub files use Git's content-addressed blob identity.
        digest.update(b"blob " + str(size).encode("ascii") + b"\0")
    count = 0
    next_report = 128 * 1024 * 1024
    request = urllib.request.Request(url, headers={"User-Agent": "CueThread-Installer/1"})
    # Ignore proxy settings; no Hub credentials or personal files are involved.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    started = time.monotonic()
    try:
        with opener.open(request, timeout=45) as response, temporary.open("xb") as output:
            if not response.geturl().startswith("https://"):
                raise RuntimeError("Unsafe download redirect")
            while True:
                if time.monotonic() - started > 45 * 60:
                    raise TimeoutError("Model download exceeded 45 minutes")
                chunk = response.read(1024 * 1024)
                if not chunk:
                    break
                count += len(chunk)
                if count > size:
                    raise RuntimeError("Model file exceeds the pinned size.")
                digest.update(chunk)
                output.write(chunk)
                if count >= next_report:
                    progress(f"{destination.name}: {count / 1_000_000:.0f} / {size / 1_000_000:.0f} MB")
                    next_report += 128 * 1024 * 1024
            output.flush()
            os.fsync(output.fileno())
        if count != size or digest.hexdigest() != expected_hash:
            raise RuntimeError(
                f"{destination.name} failed verification against the pinned size or hash. Reinstall the model."
            )
        os.replace(temporary, destination)
    finally:
        if temporary.exists():
            temporary.unlink()


def qwen_manifest():
    url = f"https://huggingface.co/api/models/mlx-community/Qwen3-ASR-1.7B-8bit/tree/{QWEN_REV}?recursive=true"
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(url, timeout=30) as response:
        payload = response.read(1_000_001)
    if len(payload) > 1_000_000:
        raise RuntimeError("Model metadata exceeds 1,000,000 bytes.")
    entries = json.loads(payload)
    if not isinstance(entries, list) or any(entry.get("type") != "file" for entry in entries):
        raise RuntimeError("Unexpected Qwen snapshot structure")
    if {entry.get("path") for entry in entries} != QWEN_FILES or len(entries) != 11:
        raise RuntimeError("The Qwen snapshot does not match the 11 pinned files.")
    if sum(entry.get("size", -1) for entry in entries) != QWEN_SIZE:
        raise RuntimeError("The total Qwen snapshot size differs from the pinned size.")
    result = []
    for entry in entries:
        lfs = entry.get("lfs")
        algorithm, digest = ("sha256", lfs["oid"]) if lfs else ("sha1", entry["oid"])
        if not re.fullmatch(r"[0-9a-f]{64}" if lfs else r"[0-9a-f]{40}", digest):
            raise RuntimeError("Invalid model integrity metadata")
        if entry["path"] == "model.safetensors" and digest != QWEN_SHA:
            raise RuntimeError("The SHA-256 hash of the Qwen weights differs from the pinned hash.")
        result.append(
            {"path": entry["path"], "size": entry["size"], "hash": digest, "algorithm": algorithm}
        )
    return result


def atomic_json(path, value):
    temporary = path.with_name(path.name + "." + uuid.uuid4().hex + ".tmp")
    try:
        with temporary.open("x", encoding="utf-8") as handle:
            json.dump(value, handle, ensure_ascii=False, indent=2)
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temporary, path)
        descriptor = os.open(path.parent, os.O_RDONLY)
        try:
            os.fsync(descriptor)
        finally:
            os.close(descriptor)
    finally:
        if temporary.exists():
            temporary.unlink()


def install(root: Path, support: Path):
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise RuntimeError(
            "Local model installation requires macOS on Apple silicon. Run arm64 Python without Rosetta."
        )
    if not (3, 10) <= sys.version_info[:2] <= (3, 13):
        raise RuntimeError(
            "Python 3.10–3.13 is required. Install the macOS universal2 build of Python 3.12 from python.org."
        )
    run(["/usr/bin/xcrun", "--find", "clang"], timeout=10)
    if not (support / "model_worker.py").is_file() or not (support / "model-requirements.txt").is_file():
        raise RuntimeError("Model support files are missing. Reinstall CueThread.")
    root = root.expanduser()
    if not root.is_absolute():
        raise ValueError("Model cache path must be absolute")
    root.mkdir(parents=True, exist_ok=True, mode=0o700)
    # flock is released automatically even after a crash; no stale lock files.
    import fcntl

    with (root / ".install.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("Another CueThread model installation is in progress.") from None
        if shutil.disk_usage(root).free < 8 * 1024**3:
            raise RuntimeError(
                "Free up 8 GiB for the models (4.38 GB), runtime, and temporary build files."
            )
        release_name = "v1-" + uuid.uuid4().hex
        release = root / "releases" / release_name
        release.mkdir(parents=True, mode=0o700)
        activated = False
        try:
            progress(
                "Installing local models (4.38 GB) and a separate runtime. Meeting content stays on this device."
            )
            # venv paths stay permanent. Only the small active pointer moves;
            # moving a completed venv would invalidate Python/pip shebangs.
            run([sys.executable, "-I", "-m", "venv", release / "runtime"], timeout=90)
            python = release / "runtime" / "bin" / "python3"
            progress("Installing pinned Python and MLX dependencies…")
            run(
                [
                    python,
                    "-I",
                    "-m",
                    "pip",
                    "--isolated",
                    "install",
                    "--disable-pip-version-check",
                    "--no-input",
                    "--only-binary=:all:",
                    "--report",
                    release / "pip-report.json",
                    "-r",
                    support / "model-requirements.txt",
                ],
                timeout=900,
            )
            frozen = run(
                [python, "-I", "-m", "pip", "--isolated", "freeze", "--all"], capture=True, timeout=30
            )
            (release / "installed-requirements.txt").write_text(frozen, encoding="utf-8")
            progress("Building the llama.cpp v1.1.1 Metal runtime…")
            source = release / "llama"
            git_env = dict(
                os.environ,
                GIT_TERMINAL_PROMPT="0",
                GIT_CONFIG_NOSYSTEM="1",
                GIT_CONFIG_GLOBAL="/dev/null",
            )
            git = [
                "/usr/bin/git",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "init.templateDir=",
                "-c",
                "credential.helper=",
                "-c",
                "protocol.file.allow=never",
            ]
            run(git + ["init", source], env=git_env, timeout=30)
            run(
                git
                + [
                    "-C",
                    source,
                    "fetch",
                    "--depth",
                    "1",
                    "https://github.com/ggml-org/llama.cpp.git",
                    LLAMA_REV,
                ],
                env=git_env,
                timeout=600,
            )
            run(git + ["-C", source, "checkout", "--detach", "FETCH_HEAD"], env=git_env, timeout=30)
            actual_commit = run(
                git + ["-C", source, "rev-parse", "HEAD"], env=git_env, capture=True, timeout=10
            ).strip()
            if actual_commit != LLAMA_REV:
                raise RuntimeError("The llama.cpp checkout differs from the pinned commit.")
            run(git + ["-C", source, "fsck", "--full"], env=git_env, timeout=60)
            cmake = release / "runtime" / "bin" / "cmake"
            run(
                [
                    cmake,
                    "-S",
                    source,
                    "-B",
                    source / "build",
                    "-DCMAKE_BUILD_TYPE=Release",
                    "-DGGML_METAL=ON",
                    "-DGGML_METAL_EMBED_LIBRARY=ON",
                    "-DLLAMA_CURL=OFF",
                    "-DLLAMA_BUILD_TESTS=OFF",
                    "-DLLAMA_BUILD_SERVER=ON",
                ],
                timeout=180,
            )
            run(
                [
                    cmake,
                    "--build",
                    source / "build",
                    "--config",
                    "Release",
                    "--target",
                    "llama-server",
                    "-j",
                    str(min(os.cpu_count() or 2, 6)),
                ],
                timeout=1200,
            )
            progress("Downloading Hy-MT3 Q8 weights and verifying their SHA-256 hash…")
            hy_url = f"https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF/resolve/{HY_REV}/{HY_FILE}?download=true"
            download(hy_url, release / "hy" / HY_FILE, HY_SIZE, HY_SHA)
            progress("Downloading the Qwen3-ASR 8-bit snapshot and verifying each file…")
            qwen = qwen_manifest()
            for entry in qwen:
                name = entry["path"]
                progress("Qwen: " + name)
                url = f"https://huggingface.co/mlx-community/Qwen3-ASR-1.7B-8bit/resolve/{QWEN_REV}/{urllib.parse.quote(name)}?download=true"
                download(url, release / "qwen" / name, entry["size"], entry["hash"], entry["algorithm"])
            # Copy only shipped application code, never import remote model code.
            worker = release / "model_worker.py"
            worker.write_bytes((support / "model_worker.py").read_bytes())
            check = json.loads(
                run(
                    [python, "-I", worker, "--release", release, "--mode", "probe"],
                    timeout=15,
                    capture=True,
                )
            )
            if not check.get("hy") or not check.get("qwen"):
                raise RuntimeError(
                    "Local runtime verification failed. Check arm64 Python, Metal support, and Xcode tools."
                )
            manifest = {
                "schema": 1,
                "directory": release_name,
                "hy_revision": HY_REV,
                "qwen_revision": QWEN_REV,
                "llama_commit": LLAMA_REV,
                "hy_sha256": HY_SHA,
                "qwen_sha256": QWEN_SHA,
                "model_bytes": MODEL_BYTES,
                "qwen_files": qwen,
                "worker_sha256": hashlib.sha256(worker.read_bytes()).hexdigest(),
                "python": sys.version.split()[0],
                "runtime_probe": check,
            }
            atomic_json(release / "manifest.json", manifest)
            atomic_json(root / "active.json", manifest)
            activated = True
            progress(
                "Installation complete. Both models are available offline. The first load may take longer."
            )
        finally:
            cleanup_children()
            if not activated:
                # Only this attempt's UUID directory; previous installation stays.
                shutil.rmtree(release, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=default_root())
    parser.add_argument("--support", type=Path, default=Path(__file__).resolve().parent)
    args = parser.parse_args()
    watch_parent()
    try:
        install(args.root, args.support)
    except (Exception, KeyboardInterrupt) as exc:
        cleanup_children()
        progress(f"Installation failed: {exc}")
        raise SystemExit(1) from None


atexit.register(cleanup_children)
if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    main()
