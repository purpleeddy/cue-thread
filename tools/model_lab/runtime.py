"""Hash the local inference runtime without searching the workspace or PATH."""

import hashlib
import json
import platform
import re
import stat
from pathlib import Path

from . import manifest
from .manifest import require

_RUNTIME = "resources/runtime"
_SDK = f"{_RUNTIME}/cohere-sdk"
_LIBRARY = re.compile(r"[\w.+-]+\.(?:dll|dylib|metallib|so(?:\.\d+)*)", re.ASCII | re.IGNORECASE)


def _resource(key: str) -> bool:
    if key in ("resources/llama-server", "resources/llama-server.exe", "resources/silero_vad.onnx"):
        return True
    folder, sep, name = key.rpartition("/")
    if not _LIBRARY.fullmatch(name):
        return False
    return folder in ("resources", _RUNTIME, _SDK) if sep else name.lower().endswith(".dll")


def _regular(path: Path, *, directory=False, optional=False) -> bool:
    try:
        info = path.lstat()
    except FileNotFoundError:
        require(optional, "Missing executable or adjacent runtime resources")
        return False
    # A Windows junction can redirect a directory without being a symlink.
    require(
        (stat.S_ISDIR if directory else stat.S_ISREG)(info.st_mode)
        and not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT,
        "Expected real runtime directories and regular files without links",
    )
    return True


def snapshot(binary: Path) -> dict[str, str]:
    """Use the release layout in src/runtime_process.rs, including macOS bundles."""
    parent = binary.absolute().parent
    if platform.system() == "Darwin" and parent.name == "MacOS":
        _regular(parent.parent.parent, directory=True)
        _regular(parent.parent, directory=True)
        resources = parent.parent / "Resources"
    else:
        resources = parent / "resources"
    _regular(parent, directory=True)
    _regular(binary)
    # Require adjacent resources even for CPU builds. A debug binary could
    # otherwise silently load target/native-resources from its build tree.
    _regular(resources, directory=True)
    files = {"executable": manifest.digest(binary)}
    folders = {"": parent, "resources": resources}
    runtime = resources / "runtime"
    if _regular(runtime, directory=True, optional=True):
        folders[_RUNTIME] = runtime
        if _regular(runtime / "cohere-sdk", directory=True, optional=True):
            folders[_SDK] = runtime / "cohere-sdk"
    for prefix, folder in folders.items():
        for path in folder.iterdir():
            key = f"{prefix}/{path.name}" if prefix else path.name
            if _resource(key):
                _regular(path)
                files[key] = manifest.digest(path)
    return dict(sorted(files.items()))


def fingerprint(snapshot: dict[str, str]) -> str:
    """Validate an in-memory or recorded snapshot and hash its canonical JSON."""
    require(
        isinstance(snapshot, dict)
        and "executable" in snapshot
        and all(
            isinstance(key, str) and (key == "executable" or _resource(key)) and manifest.valid_hash(value)
            for key, value in snapshot.items()
        ),
        "Invalid runtime snapshot",
    )
    return hashlib.sha256(json.dumps(snapshot, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def verify_report(data: dict) -> str:
    require(isinstance(data, dict), "Expected a runtime report")
    files = data.get("runtime_files")
    digest = fingerprint(files)
    require(
        digest == data.get("runtime_sha256") and files["executable"] == data.get("binary_sha256"),
        "Runtime snapshot does not match the reported hashes",
    )
    return digest


def require_adapter(snapshot: dict[str, str], adapter: str, system: str | None = None) -> None:
    """Check for the target's engine files. The native probe still checks the ABI."""
    system = platform.system() if system is None else system
    ext = {"Darwin": "dylib", "Linux": "so", "Windows": "dll"}.get(system)
    require(ext and "executable" in snapshot, "Unsupported or incomplete runtime")
    if adapter in ("hy", "hy_mt3", "hyi1", "tri", "gaon"):
        server = "llama-server.exe" if system == "Windows" else "llama-server"
        require(f"resources/{server}" in snapshot, "Missing bundled translation server")
        return
    if adapter in ("qwen_cpu", "qwen"):
        # Portable Qwen is built in. Unclassified custom checkpoints can use
        # either implementation, depending on their architecture.
        return
    if adapter == "whisper":
        names = [f"ct_whisper.{ext}"]
    elif adapter in ("nemotron", "wespeaker"):
        prefix = "" if system == "Windows" else "lib"
        names = [f"{prefix}{stem}.{ext}" for stem in ("sherpa-onnx-c-api", "onnxruntime")]
        if system == "Windows":
            names.append("onnxruntime_providers_shared.dll")
    elif adapter == "qwen_mlx" and system == "Darwin":
        names = ["ct_mlx.dylib", "libmlx.dylib", "libjaccl.dylib", "mlx.metallib"]
    elif adapter == "cohere2nano" and system == "Darwin":
        names = ["ct_cohere_lab.dylib", "cohere-sdk/libsherpa-onnx-c-api.dylib", "cohere-sdk/libonnxruntime.dylib"]
    else:
        raise manifest.Invalid("Unsupported adapter for this runtime")
    require(all(f"{_RUNTIME}/{name}" in snapshot for name in names), "Missing bundled inference library")
