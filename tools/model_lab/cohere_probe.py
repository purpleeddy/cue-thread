"""Isolated C API probe for a pinned macOS build with Cohere v2 auto detection."""

import argparse
import ctypes as c
import os
import platform
import shutil
import subprocess
import sys
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

from . import sherpa
from .manifest import ROOT, Invalid, digest, load, require

# The nightly's version string is also 2.0.4. Only these bytes support the
# prompt used here. Never search the app, standard library paths or PATH for it.
VERSION = "sherpa-onnx-nightly-20261224-macos-arm64-439759d2c25f"
FILES = load(Path(__file__).with_name("cohere_sdk.json"))["files"]


def compile_probe(sdk, build):
    headers = build / "cohere-sdk"
    headers.mkdir()
    for name, expected in FILES.items():
        src = sdk / name
        require(
            src.is_file() and not src.is_symlink() and src.stat().st_size <= 40_000_000,
            "Missing SDK file",
        )
        shutil.copyfile(src, headers / name)
        require(
            (headers / name).stat().st_size == expected["size"] and digest(headers / name) == expected["sha256"],
            "Cohere SDK hash mismatch",
        )
    path = build / "ct_cohere_lab.dylib"
    subprocess.run(
        [
            "/usr/bin/xcrun",
            "clang",
            "-dynamiclib",
            "-std=c11",
            "-O2",
            "-I",
            headers,
            "-L",
            headers,
            "-Wl,-rpath,@loader_path/cohere-sdk",
            "-lsherpa-onnx-c-api",
            Path(__file__).with_suffix(".c"),
            "-o",
            path,
        ],
        env={"PATH": "/usr/bin:/bin"},
        stderr=subprocess.DEVNULL,
        check=True,
        timeout=60,
    )
    (headers / "c-api.h").unlink()
    return path


def bridge(sdk, build):
    lib = sherpa.nightly(compile_probe(sdk, build))
    lib.probe_create.argtypes = [c.c_char_p] * 3 + [c.c_int]
    lib.probe_create.restype = c.c_void_p
    lib.probe_decode.argtypes = [
        c.c_void_p,
        c.c_void_p,
        c.c_int,
        c.c_char_p,
        c.c_size_t,
    ]
    lib.probe_release.argtypes = [c.c_void_p]
    lib.probe_release.restype = None
    return lib


@contextmanager
def probe(sdk, folder, threads):
    require(
        sdk is not None,
        "Cohere v2 requires --cohere-sdk. Bundled sherpa-onnx lacks auto detection.",
    )
    require(
        platform.system() == "Darwin" and platform.machine() == "arm64",
        "Requires an Apple Silicon lab host",
    )
    require(
        not any(k.startswith("DYLD_") for k in os.environ),
        "Unexpected library overrides",
    )
    with TemporaryDirectory() as tmp:
        lib = bridge(sdk, Path(tmp))
        names = ("cohere-encoder.int8.onnx", "cohere-decoder.int8.onnx", "tokens.txt")
        model = lib.probe_create(*(bytes(folder / name) for name in names), threads)
        require(model, "Could not load Cohere v2")

        def transcribe(samples):
            out = c.create_string_buffer(65536)
            require(
                lib.probe_decode(model, samples.ctypes.data, len(samples), out, len(out)) == 0,
                "Invalid Cohere output",
            )
            return out.value.decode()

        try:
            yield transcribe
        finally:
            lib.probe_release(model)


def check_layout(runtime):
    base = ROOT / ".local"
    require(
        runtime.absolute() == runtime.resolve(strict=True)
        and not base.is_symlink()
        and runtime.resolve().is_relative_to(base)
        and runtime.name == "runtime"
        and runtime.parent.name == "resources"
        and not any(part.endswith(".app") for part in runtime.parts),
        "Use a flat scratch build with resources/runtime under .local",
    )


def verify_runtime(binary):
    runtime = binary.parent / "resources" / "runtime"
    check_layout(runtime)
    sdk = runtime / "cohere-sdk"
    require(not sdk.is_symlink() and sdk.is_dir(), "Missing or linked SDK directory")
    adapter = runtime / "ct_cohere_lab.dylib"
    require(
        adapter.is_file() and not adapter.is_symlink() and adapter.stat().st_nlink == 1, "Missing compiled lab adapter"
    )
    for name, pin in FILES.items():
        if name.endswith(".dylib"):
            f = sdk / name
            require(
                f.is_file()
                and not f.is_symlink()
                and f.stat().st_nlink == 1
                and f.stat().st_size == pin["size"]
                and digest(f) == pin["sha256"],
                "Unverified Cohere runtime",
            )
    return digest(adapter)


def prepare(sdk, runtime):
    check_layout(runtime)
    for name in ("ct_cohere_lab.dylib", "cohere-sdk"):
        require(not os.path.lexists(runtime / name), "Use a fresh lab directory")
    with TemporaryDirectory(dir=runtime) as tmp:
        build = Path(tmp)
        output = compile_probe(sdk, build)
        (build / "cohere-sdk").rename(runtime / "cohere-sdk")
        output.rename(runtime / output.name)
    return digest(runtime / output.name)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", required=True, type=Path)
    parser.add_argument("--runtime", required=True, type=Path)
    args = parser.parse_args(argv)
    try:
        require(platform.system() == "Darwin" and platform.machine() == "arm64", "Requires Apple Silicon")
        print(prepare(args.sdk, args.runtime))
        return 0
    except Invalid as error:
        print(error, file=sys.stderr)
    except (OSError, ValueError, subprocess.SubprocessError):
        print("Check the scratch build, SDK files and compiler", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
