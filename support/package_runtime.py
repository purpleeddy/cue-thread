"""Build a self-contained arm64 worker runtime offline from pinned developer installs.

Run on the build Mac with Homebrew Python 3.12 and both legacy installs.
Override inputs with CUETHREAD_BUILD_ASR and CUETHREAD_BUILD_SPEAKER (release
directories). No executable or model from the user's machine is used at run time.
"""

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT / "target"
BREW = Path("/opt/homebrew/opt")
PY = BREW / "python@3.12/Frameworks/Python.framework/Versions/3.12"


def release(var, directory):
    if var in os.environ:
        return Path(os.environ[var]).resolve(strict=True)
    home = Path.home() / "Library/Application Support/CueThread" / directory
    return home / "releases" / json.loads((home / "active.json").read_text())["directory"]


def source_versions(asr, speaker):
    """Require exactly the pinned runtime distributions at packaging time."""
    expected_asr = dict(
        line.split("==")
        for line in (ROOT / "support/model-requirements.txt").read_text().splitlines()
        if "==" in line and not line.startswith("#")
    )
    expected_asr.pop("cmake")
    expected_asr = {k.lower().replace("_", "-"): v for k, v in expected_asr.items()}
    expected_speaker = {
        name.replace("_", "-"): version
        for name, version in re.findall(
            r"/([a-z_]+)-([0-9.]+)-(?:cp312|py3)-",
            (ROOT / "support/speaker-requirements.txt").read_text(),
        )
    }
    for src, expected in ((asr, expected_asr), (speaker, expected_speaker)):
        packages = src / "runtime/lib/python3.12/site-packages"
        found = {}
        for metadata in packages.glob("*.dist-info"):
            name, version = metadata.name.removesuffix(".dist-info").rsplit("-", 1)
            normalized = name.lower().replace("_", "-")
            if normalized not in ("pip", "cmake"):
                found[normalized] = version
        if expected != found:
            raise RuntimeError(
                f"Unexpected runtime packages: {set(expected.items()) ^ set(found.items())}"
            )
    return expected_asr, expected_speaker


def fingerprint(asr, speaker):
    versions = source_versions(asr, speaker)
    paths = [
        asr,
        speaker,
        PY.resolve(),
        *[(BREW / name).resolve() for name in ("openssl@3", "mpdecimal", "xz")],
    ]
    return hashlib.sha256(
        json.dumps([list(map(str, paths)), versions], sort_keys=True).encode()
    ).hexdigest()


def copy_packages(source, dest):
    packages = source / "runtime/lib/python3.12/site-packages"
    shutil.copytree(
        packages,
        dest,
        ignore=shutil.ignore_patterns(
            "__pycache__", "pip", "pip-*.dist-info", "cmake", "cmake-*.dist-info", "tests"
        ),
    )


def inspect_binary(binary):
    info = subprocess.check_output(["otool", "-l", binary], text=True)
    for version in re.findall(r"\bminos ([\d.]+)", info):
        if tuple(map(int, version.split("."))) > (26, 0, 0):
            raise RuntimeError(f"{binary} requires macOS {version}")
    paths = re.findall(r"\b(name|path) (.+) \(offset \d+\)", info)
    return [
        (kind, p)
        for kind, p in paths
        if p.startswith("/") and not p.startswith(("/System/", "/usr/lib/"))
    ]


def relocate(binary, runtime):
    edits = []
    for kind, old in inspect_binary(binary):
        if kind == "path":
            edits.extend(["-delete_rpath", old])
            continue
        target = runtime / "lib" / Path(old).name
        if not target.is_file():
            raise RuntimeError(f"unbundled dependency {old} in {binary}")
        if target == binary:
            edits.extend(["-id", f"@rpath/{target.name}"])
        else:
            edits.extend(["-change", old, "@loader_path/" + os.path.relpath(target, binary.parent)])
    if edits:
        subprocess.run(["install_name_tool", *edits, binary], check=True, stderr=subprocess.PIPE)
        if inspect_binary(binary):
            raise RuntimeError(f"unresolved native path in {binary}")
    subprocess.run(
        ["codesign", "--force", "--sign", "-", "--timestamp=none", binary],
        check=True,
        stderr=subprocess.PIPE,
    )


def stage(dest, asr, speaker, server):
    runtime = dest / "runtime"
    (runtime / "bin").mkdir(parents=True)
    shutil.copyfile(server, dest / "llama-server")
    (dest / "llama-server").chmod(0o755)
    shutil.copytree(
        PY / "lib/python3.12",
        runtime / "lib/python3.12",
        ignore=shutil.ignore_patterns(
            "site-packages",
            "sitecustomize.py",
            "test",
            "__pycache__",
            "config-3.12-darwin",
            "_sqlite3.*",
            "ensurepip",
            "idlelib",
        ),
    )
    shutil.copy2(PY / "Python", runtime / "lib/Python")
    licenses = dest / "RuntimeLicenses"
    licenses.mkdir()
    shutil.copy2(asr / "llama/LICENSE", licenses / "llama.cpp.txt")
    shutil.copytree(asr / "llama/licenses", licenses / "llama.cpp")
    for package, license_file, libs in [
        ("python@3.12", "LICENSE", []),
        ("openssl@3", "LICENSE.txt", ["libssl.3", "libcrypto.3"]),
        ("mpdecimal", "COPYRIGHT.txt", ["libmpdec.4"]),
        ("xz", "COPYING", ["liblzma.5"]),
    ]:
        shutil.copy2(BREW / package / license_file, licenses / (package + ".txt"))
        for lib in libs:
            shutil.copy2(BREW / package / "lib" / (lib + ".dylib"), runtime / "lib")
    copy_packages(asr, runtime / "packages")
    copy_packages(speaker, runtime / "speaker")
    launcher = runtime / "bin/python3"
    subprocess.run(
        [
            "clang",
            "-arch",
            "arm64",
            "-mmacosx-version-min=26.0",
            "-I",
            PY / "include/python3.12",
            ROOT / "support/runtime-main.c",
            PY / "Python",
            "-o",
            launcher,
        ],
        check=True,
    )
    shutil.copy2(launcher, runtime / "bin/speaker-python3")
    for binary in dest.rglob("*"):
        if binary.is_file() and (
            binary.suffix in (".so", ".dylib")
            or binary.name in ("Python", "python3", "speaker-python3", "llama-server")
        ):
            binary.chmod(0o755)
            relocate(binary, runtime)


def verify(dest):
    for name, modules, version in [
        (
            "python3",
            "ssl, certifi, mlx.core, importlib.metadata; assert importlib.metadata.version('mlx-qwen3-asr') == '0.4.4'",
            "2.2.6",
        ),
        ("speaker-python3", "sherpa_onnx", "2.4.6"),
    ]:
        subprocess.run(
            [
                dest / "runtime/bin" / name,
                "-I",
                "-c",
                f"import numpy, {modules}; assert numpy.__version__ == '{version}'",
            ],
            env={"PATH": "/usr/bin:/bin"},
            check=True,
        )
    version = subprocess.check_output([dest / "llama-server", "--version"], stderr=subprocess.STDOUT)
    if b"1579b02" not in version:
        raise RuntimeError("unexpected llama.cpp revision")


if __name__ == "__main__":
    CACHE.mkdir(exist_ok=True)
    output = CACHE / "runtime-resources"
    asr = release("CUETHREAD_BUILD_ASR", "LocalModels")
    speaker = release("CUETHREAD_BUILD_SPEAKER", "SpeakerModels")
    key = fingerprint(asr, speaker)
    stamp = CACHE / "runtime-key"
    if sys.argv[1:] == ["--check-cache"]:
        sys.exit(0 if stamp.is_file() and stamp.read_text() == key else 1)
    build = CACHE / "runtime-server"
    subprocess.run(["bash", ROOT / "support/build-server.sh", asr / "llama", build], check=True)
    with tempfile.TemporaryDirectory(dir=CACHE) as tmp:
        staged = Path(tmp) / "Resources"
        stage(staged, asr, speaker, build / "bin/llama-server")
        verify(staged)
        if output.exists():
            shutil.rmtree(output)
        staged.rename(output)
        stamp.write_text(key)
    print(output)
