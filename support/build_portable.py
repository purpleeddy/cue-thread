"""Native Windows x64 / Ubuntu 24.04 release builder. No user models are accessed."""

import argparse
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import tomllib

ROOT = Path(__file__).resolve().parents[1]
SUPPORT = ROOT / "support"
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
REV = "1579b02545274244eb159d204218d8dfab37baf0"
QWEN = (
    "https://files.pythonhosted.org/packages/01/12/d3027a7e4dc2eea0b12a4bf8414a7109f055004e1771666e01d8859d3ca0/"
    "qwen_asr-0.0.6-py3-none-any.whl#sha256=b9c55a38413298f3a990a4475467399daec6e8f4172363053fc42e2166c2dfd3"
)


def run(*args):
    subprocess.run(args, check=True, cwd=ROOT)


def build_server(source, build, dest):
    if subprocess.check_output(["git", "-C", source, "rev-parse", "HEAD"], text=True).strip() != REV:
        raise SystemExit("Expected llama.cpp " + REV)
    run("git", "-C", source, "diff", "--quiet", "HEAD", "--")
    run(
        "cmake",
        "-S",
        source,
        "-B",
        build,
        "-DCMAKE_BUILD_TYPE=Release",
        "-DBUILD_SHARED_LIBS=OFF",
        "-DGGML_NATIVE=OFF",
        "-DGGML_METAL=OFF",
        "-DLLAMA_OPENSSL=OFF",
        "-DLLAMA_CURL=OFF",
        "-DLLAMA_USE_PREBUILT_UI=OFF",
        "-DLLAMA_BUILD_TESTS=OFF",
        "-DLLAMA_BUILD_SERVER=ON",
    )
    run("cmake", "--build", build, "--config", "Release", "--target", "llama-server", "-j4")
    (binary,) = (build / "bin").rglob(dest.name)
    shutil.copy2(binary, dest)
    version = subprocess.check_output([dest, "--version"], stderr=subprocess.STDOUT)
    if REV[:7].encode() not in version:
        raise SystemExit("Unexpected server build")


def configure(resources, source, windows):
    licenses = resources / "licenses"
    licenses.mkdir()
    shutil.copy2(source / "LICENSE", licenses / "llama.cpp.txt")
    shutil.copytree(source / "licenses", licenses / "llama.cpp")
    if not windows:
        runtime = resources / "runtime"
        (runtime / "bin").mkdir(parents=True, exist_ok=True)
        (runtime / "bin/python3").symlink_to("/usr/bin/python3.12")
        # Ubuntu ships the gi extension together with the WebKitGTK typelib.
        (runtime / "pyvenv.cfg").write_text(
            "home = /usr/bin\ninclude-system-site-packages = true\nversion = 3.12\n", encoding="ascii"
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("llama_checkout", type=Path)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    windows = sys.platform == "win32"
    arch = {"amd64": "x64", "x86_64": "x64", "aarch64": "arm64"}.get(platform.machine().lower())
    if (windows and arch != "x64") or not arch or sys.platform not in ("linux", "win32"):
        parser.error("Use Windows x64 or Ubuntu 24.04 x64/arm64")
    name = ("windows-" if windows else "linux-") + arch
    ext = ".exe" if windows else ""
    source = args.llama_checkout.resolve()
    output = (args.output or ROOT / "dist" / VERSION / name).resolve()
    if output.exists():
        parser.error("Choose an unused output folder")
    run("cargo", "build", "--locked", "--release")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        base = Path(tmp) / name
        res = base / "resources"
        res.mkdir(parents=True)
        shutil.copy2(ROOT / "LICENSE", res / "LICENSE")
        for asset in ("silero_vad.onnx", "Silero-LICENSE.txt"):
            shutil.copy2(SUPPORT / asset, res / asset)
        if windows:
            shutil.copy2(SUPPORT / "model_worker.py", res / "model_worker.py")
        build_server(source, Path(tmp) / "build", res / ("llama-server" + ext))
        shutil.copy2(ROOT / "target/release" / ("cue-thread" + ext), base / ("CueThread" + ext))
        runtime = res / "runtime"
        if windows:
            from windows_runtime import adapt_folder_dialog, bundle, remove_build_files

            py = Path(tmp) / "python"
            run("uv", "python", "install", "--no-registry", "--no-bin", "-i", py, "3.12.13")
            shutil.copytree(next(py.glob("cpython-3.12.*-windows-*")), runtime)
            bundle(base)
        configure(res, source, windows)
        interpreter = runtime / ("python.exe" if windows else "bin/python3")
        packages = runtime / ("Lib" if windows else "lib/python3.12") / "site-packages"
        pip = ["uv", "pip", "install", "--python", interpreter, "--target", packages]
        run(*pip, "-r", SUPPORT / "requirements-portable.txt")
        run(*pip, "--no-deps", QWEN)
        if windows:
            adapt_folder_dialog(res)
            remove_build_files(runtime)
        run(
            interpreter,
            "-I",
            "-B",
            "-c",
            "import webview, psutil, sherpa_onnx, send2trash, torch; from qwen_asr import Qwen3ASRModel",
        )
        base.rename(output)
    print(output)


if __name__ == "__main__":
    main()
