"""Build the local Whisper bridge. Only the first build needs the pinned source download."""

import hashlib
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

SUPPORT = Path(__file__).resolve().parent
VERSION = "1.8.3"
SHA256 = "870ba21409cdf66697dc4db15ebdb13bc67037d76c7cc63756c81471d8f1731a"
URL = f"https://codeload.github.com/ggml-org/whisper.cpp/tar.gz/refs/tags/v{VERSION}"


def source_tree(cache):
    archive = cache / f"whisper-{VERSION}.tar.gz"
    if not archive.exists():
        with tempfile.TemporaryDirectory(dir=cache) as tmp:
            download = Path(tmp) / archive.name
            subprocess.run(
                ["curl", "--fail", "--silent", "--show-error", "--retry", "3", "-o", download, URL],
                check=True,
            )
            if hashlib.sha256(download.read_bytes()).hexdigest() != SHA256:
                raise ValueError("Unexpected whisper.cpp archive")
            download.replace(archive)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != SHA256:
        raise ValueError(f"Invalid cached whisper.cpp source: {archive}")
    source = cache / f"whisper.cpp-{VERSION}"
    if not source.exists():
        with tempfile.TemporaryDirectory(dir=cache) as tmp:
            with tarfile.open(archive) as package:
                package.extractall(tmp, filter="data")
            (Path(tmp) / source.name).replace(source)
    return source


def build(resources):
    cache = SUPPORT.parent / "target/whisper"
    cache.mkdir(parents=True, exist_ok=True)
    source = source_tree(cache)
    output = cache / "build"
    cmake = os.environ.get("CMAKE", "cmake")
    subprocess.run(
        [
            cmake,
            "-S",
            SUPPORT / "whisper",
            "-B",
            output,
            f"-DWHISPER_SOURCE={source}",
            "-DCMAKE_BUILD_TYPE=Release",
        ],
        check=True,
    )
    subprocess.run(
        [cmake, "--build", output, "--config", "Release", "--target", "ct_whisper", "-j4"],
        check=True,
    )
    mac = sys.platform == "darwin"
    windows = sys.platform == "win32"
    name = "ct_whisper" + (".dll" if windows else ".dylib" if mac else ".so")
    library = (output / "Release" if windows and (output / "Release").is_dir() else output) / name
    dest = resources / "runtime" / name
    shutil.copy2(library, dest)
    licenses = resources / ("RuntimeLicenses" if mac else "licenses")
    shutil.copy2(source / "LICENSE", licenses / "whisper.cpp.txt")
    python = dest.parent / ("python.exe" if windows else "bin/python3")
    subprocess.run(
        [python, "-IB", "-c", "import ctypes,sys; ctypes.CDLL(sys.argv[1]).ct_decode", dest],
        check=True,
    )


if __name__ == "__main__":
    build(Path(sys.argv[1]).resolve())
