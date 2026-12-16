"""Offline checks for Windows packaging that also run on non-Windows hosts."""

import hashlib
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from support import build_portable
from support import windows_runtime as runtime


class WindowsRuntimeTests(unittest.TestCase):
    def test_download_requires_matching_hash(self):
        with tempfile.TemporaryDirectory() as temp:
            source = Path(temp) / "source"
            source.write_bytes(b"sample")
            for algorithm in ("sha256", "sha512"):
                digest = hashlib.new(algorithm, source.read_bytes()).hexdigest()
                output = Path(temp) / "archive"
                runtime.download(source.as_uri(), output, algorithm, digest)
                self.assertEqual(source.read_bytes(), output.read_bytes())
                with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
                    runtime.download(source.as_uri(), output, algorithm, "0" * len(digest))

    def test_unrecognized_adapter_is_not_modified(self):
        with tempfile.TemporaryDirectory() as temp:
            module = Path(temp) / "runtime/Lib/site-packages/webview/platforms/winforms.py"
            module.parent.mkdir(parents=True)
            module.write_bytes(b"unrecognized")
            with self.assertRaisesRegex(ValueError, "pywebview"):
                runtime.adapt_folder_dialog(Path(temp))
            self.assertEqual(module.read_bytes(), b"unrecognized")

    def test_pruning_preserves_runtime_libraries_and_sources(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            torch = root / "Lib/site-packages/torch"
            keep = [torch / "lib/torch_cpu.dll", torch / "__init__.py", root / "python312.dll"]
            drop = [
                torch / "lib/torch_cpu.lib",
                torch / "include/torch.h",
                torch / "__pycache__/module.pyc",
                root / "include/Python.h",
                root / "libs/python312.lib",
            ]
            for file in keep + drop:
                file.parent.mkdir(parents=True, exist_ok=True)
                file.touch()
            build_portable.remove_build_files(root, torch.parent)
            self.assertTrue(all(file.exists() for file in keep))
            self.assertFalse(any(file.exists() for file in drop))

    def test_app_local_dll_placement(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            (base / "resources/runtime").mkdir(parents=True)
            redist = base / "VC/Redist/MSVC/14.40.12345/x64"
            for group, files in (
                ("CRT", ("vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll")),
                ("OpenMP", ("vcomp140.dll",)),
            ):
                library = redist / ("Microsoft.VC143." + group)
                library.mkdir(parents=True)
                for name in files:
                    (library / name).write_text(name)
            with (
                patch.dict("os.environ", {"ProgramFiles(x86)": temp}),
                patch("subprocess.check_output", return_value=temp),
            ):
                runtime.install_vc_runtime(base)
            self.assertTrue((base / "vcruntime140.dll").is_file())
            for folder in ("resources", "resources/runtime"):
                self.assertEqual(len(list((base / folder).glob("*.dll"))), 4)
