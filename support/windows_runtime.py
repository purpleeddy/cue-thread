"""Assemble the verified Windows x64 desktop dependencies next to their consumers."""

import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import urllib.request
from pathlib import Path

WEBVIEW = "Microsoft.WebView2.FixedVersionRuntime.159.0.4402.55.x64"
WEBVIEW_URL = f"https://msedge.sf.dl.delivery.mp.microsoft.com/filestreamingservice/files/23187849-6448-4ddb-a795-f73e2e5381e5/{WEBVIEW}.cab"
WEBVIEW_SHA256 = "959cd7b6a485455e48c4434c8a91d41d35d2f46412ab4c9a75def82320be3fe4"
DOTNET = "10.0.16"
CORE_URL = (
    f"https://builds.dotnet.microsoft.com/dotnet/Runtime/{DOTNET}/dotnet-runtime-{DOTNET}-win-x64.zip"
)
CORE_SHA512 = (
    "49d59abed15d08c1369a9b8b4441dc472ef95a915d38c0c1090d0b2d6b5fa9e4"
    "30cf4e6a410629afeab54dac4b3b0d102ebcdc07ae3930f5954dcf8fe0c30858"
)
DESKTOP_URL = f"https://builds.dotnet.microsoft.com/dotnet/WindowsDesktop/{DOTNET}/windowsdesktop-runtime-{DOTNET}-win-x64.zip"
DESKTOP_SHA512 = (
    "081637c3a6da892d79d44b7590bbfb5d773788999b91b56dc3a944bc292f5c52"
    "a158861b3d71f685037702604aec89e48b2d938407d44b582eb80513de361a76"
)


def download(url, output, algorithm, expected):
    with urllib.request.urlopen(url, timeout=120) as response, output.open("wb") as target:
        shutil.copyfileobj(response, target)
    with output.open("rb") as source:
        if hashlib.file_digest(source, algorithm).hexdigest() != expected:
            raise ValueError(f"Checksum mismatch for {output.name}")


def install_vc_runtime(base):
    """Use the x64 redistributables from the same MSVC toolchain as the release build."""
    locator = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
    install = subprocess.check_output(
        [
            locator,
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
            "-utf8",
        ],
        encoding="utf-8",
    ).strip()
    if not install:
        raise RuntimeError("MSVC x64 build tools are required")
    root = Path(install) / "VC/Redist/MSVC"
    versions = sorted(
        (p for p in root.iterdir() if p.name.replace(".", "").isdigit()),
        key=lambda p: tuple(map(int, p.name.split("."))),
        reverse=True,
    )
    for version in versions:
        crt = next(version.glob("x64/Microsoft.VC*.CRT"), None)
        omp = next(version.glob("x64/Microsoft.VC*.OpenMP"), None)
        if crt and omp:
            break
    else:
        raise RuntimeError("Missing MSVC CRT or OpenMP x64 redistributables")
    resources = base / "resources"
    shutil.copy2(crt / "vcruntime140.dll", base)
    for folder in (resources, resources / "runtime"):
        for filename in ("msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"):
            shutil.copy2(crt / filename, folder)
        shutil.copy2(omp / "vcomp140.dll", folder)


def adapt_folder_dialog(resources):
    # pywebview 6.2.1 reflects over private .NET Framework types during import.
    # Use the public .NET Desktop folder picker in the Windows distribution.
    module = resources / "runtime/Lib/site-packages/webview/platforms/winforms.py"
    source = module.read_bytes()
    if (
        hashlib.sha256(source).hexdigest()
        != "e3962a59e74532d9266f08d1efb086519877b2d322ea83900036f59794db4b4d"
    ):
        raise ValueError("Review the pywebview Windows adapter before updating")
    text = source.decode("utf-8")
    start = text.index("class OpenFolderDialog:")
    end = text.index("_main_window_created = Event()", start)
    replacement = """# CueThread: use the .NET Desktop folder picker.
class OpenFolderDialog:
    @staticmethod
    def show(parent=None, initialDirectory=None, allow_multiple=False, title=None):
        dialog = WinForms.FolderBrowserDialog()
        try:
            dialog.InitialDirectory = initialDirectory or ''
            dialog.Description = title or ''
            dialog.Multiselect = allow_multiple
            if dialog.ShowDialog(parent) == WinForms.DialogResult.OK:
                return tuple(dialog.SelectedPaths)
        finally:
            dialog.Dispose()


"""
    module.write_bytes((text[:start] + replacement + text[end:]).encode("utf-8"))


def bundle(base):
    resources = base / "resources"
    install_vc_runtime(base)
    with tempfile.TemporaryDirectory() as temp:
        stage = Path(temp)
        core = stage / "core.zip"
        download(CORE_URL, core, "sha512", CORE_SHA512)
        shutil.unpack_archive(core, resources / "dotnet")
        archive = stage / "desktop.zip"
        download(DESKTOP_URL, archive, "sha512", DESKTOP_SHA512)
        dotnet = resources / "dotnet"
        shutil.unpack_archive(archive, dotnet)
        if not (dotnet / "host/fxr" / DOTNET / "hostfxr.dll").is_file():
            raise RuntimeError("Incomplete .NET Desktop Runtime")
        config = {"framework": {"name": "Microsoft.WindowsDesktop.App", "version": DOTNET}}
        (dotnet / "ui.runtimeconfig.json").write_text(
            json.dumps({"runtimeOptions": config}), encoding="ascii"
        )
        cab = stage / "browser.cab"
        download(WEBVIEW_URL, cab, "sha256", WEBVIEW_SHA256)
        subprocess.run(["expand.exe", cab, "-F:*", stage], check=True, stdout=subprocess.DEVNULL)
        browser = stage / WEBVIEW
        if not (browser / "msedgewebview2.exe").is_file():
            raise RuntimeError("Incomplete WebView2 Fixed Version Runtime")
        shutil.move(browser, resources / "webview2")
