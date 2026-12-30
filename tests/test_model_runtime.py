import hashlib
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.model_lab import manifest, runtime


class RuntimeTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.binary = self.write("bin/cue-thread")
        self.resources = self.binary.parent / "resources"
        self.resources.mkdir()

    def write(self, name, data=b"fixture"):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return path

    def test_runtime_changes_and_exclusions(self):
        files = {
            "resources/llama-server",
            "resources/runtime/ct_whisper.so",
            "resources/runtime/libonnxruntime.so.1.28.2",
            "resources/silero_vad.onnx",
        }
        for name in files:
            self.write("bin/" + name)
        for name in (
            "LICENSE",
            "licenses/shared.dll",
            "RuntimeLicenses/other.dylib",
            "runtime/model.bin",
            "runtime/weights.onnx",
            "model.gguf",
            "models/ct_whisper.so",
            "user/recording.wav",
        ):
            self.write("bin/resources/" + name)
        before = runtime.snapshot(self.binary)
        expected = hashlib.sha256(b"fixture").hexdigest()
        self.assertEqual(before, dict.fromkeys(files | {"executable"}, expected))
        for adapter in ("whisper", "hy"):
            runtime.require_adapter(before, adapter, "Linux")
        key = runtime.fingerprint(before)
        self.assertEqual(key, runtime.fingerprint(dict(reversed(before.items()))))
        for name in files:
            path = self.write("bin/" + name, b"changed")
            self.assertNotEqual(runtime.fingerprint(runtime.snapshot(self.binary)), key)
            path.write_bytes(b"fixture")
        self.binary.write_bytes(b"changed")
        self.assertNotEqual(runtime.fingerprint(runtime.snapshot(self.binary)), key)

    def test_macos_bundle_uses_sibling_resources(self):
        binary = self.write("CueThread.app/Contents/MacOS/CueThread")
        self.write(binary.parent / "resources/llama-server")
        names = ["ct_mlx.dylib", "libmlx.dylib", "libjaccl.dylib", "mlx.metallib"]
        for name in names:
            self.write(binary.parent.parent / "Resources/runtime" / name)
        with patch("platform.system", return_value="Darwin"):
            files = runtime.snapshot(binary)
            self.assertEqual(set(files), {"executable"} | {f"resources/runtime/{n}" for n in names})
            runtime.require_adapter(files, "qwen_mlx")
            for name in names:
                partial = files.copy()
                del partial[f"resources/runtime/{name}"]
                with self.assertRaises(manifest.Invalid):
                    runtime.require_adapter(partial, "qwen_mlx")

    def test_windows_dependencies_keep_their_locations(self):
        names = {
            "vcruntime140.dll",
            "resources/vcruntime140.dll",
            "resources/runtime/vcruntime140.dll",
            "resources/llama-server.exe",
            "resources/runtime/ct_whisper.dll",
            "resources/runtime/sherpa-onnx-c-api.dll",
            "resources/runtime/onnxruntime.dll",
            "resources/runtime/onnxruntime_providers_shared.dll",
        }
        for name in names:
            self.write("bin/" + name)
        files = runtime.snapshot(self.binary)
        self.assertEqual(set(files), names | {"executable"})
        for adapter in ("whisper", "nemotron", "wespeaker", "hy", "hy_mt3", "hyi1", "tri", "gaon"):
            runtime.require_adapter(files, adapter, system="Windows")
            with self.assertRaises(manifest.Invalid):
                runtime.require_adapter(files, adapter, system="Linux")
        for name in ("sherpa-onnx-c-api.dll", "onnxruntime.dll", "onnxruntime_providers_shared.dll"):
            partial = files.copy()
            del partial["resources/runtime/" + name]
            runtime.require_adapter(partial, "whisper", "Windows")
            for adapter in ("nemotron", "wespeaker"):
                with self.subTest(name=name, adapter=adapter), self.assertRaises(manifest.Invalid):
                    runtime.require_adapter(partial, adapter, "Windows")

    def test_cohere_uses_dedicated_sdk(self):
        self.write("bin/resources/runtime/ct_cohere_lab.dylib")
        libs = ("libsherpa-onnx-c-api.dylib", "libonnxruntime.dylib")
        for name in libs:
            self.write("bin/resources/runtime/" + name)
        files = runtime.snapshot(self.binary)
        runtime.require_adapter(files, "nemotron", "Darwin")
        with self.assertRaises(manifest.Invalid):
            runtime.require_adapter(files, "cohere2nano", "Darwin")
        for name in libs:
            self.write("bin/resources/runtime/cohere-sdk/" + name)
        files = runtime.snapshot(self.binary)
        runtime.require_adapter(files, "cohere2nano", "Darwin")
        with self.assertRaises(manifest.Invalid):
            runtime.require_adapter(files, "cohere2nano", "Linux")

    def test_no_workspace_fallback(self):
        files = runtime.snapshot(self.binary)
        self.assertEqual(files, {"executable": manifest.digest(self.binary)})
        runtime.require_adapter(files, "qwen_cpu", "Linux")
        with self.assertRaises(manifest.Invalid):
            runtime.require_adapter(files, "unknown", "Linux")
        self.resources.rmdir()
        self.write("target/native-resources/runtime/ct_whisper.so")
        with patch.object(manifest, "ROOT", self.root), self.assertRaises(manifest.Invalid):
            runtime.snapshot(self.binary)

    def test_rejects_linked_directories_files_and_dangling_links(self):
        self.write("bin/resources/llama-server")
        self.write("bin/resources/runtime/cohere-sdk/libonnxruntime.dylib")
        for name in (
            "bin",
            "bin/cue-thread",
            "bin/resources",
            "bin/resources/llama-server",
            "bin/resources/runtime",
            "bin/resources/runtime/cohere-sdk",
            "bin/resources/runtime/cohere-sdk/libonnxruntime.dylib",
        ):
            path = self.root / name
            target = path.rename(self.root / "other")
            try:
                path.symlink_to(target, target_is_directory=target.is_dir())
            except OSError:
                self.skipTest("Cannot create symbolic links")
            with self.subTest(name=name), self.assertRaises(manifest.Invalid):
                runtime.snapshot(self.binary)
            path.unlink()
            target.rename(path)
        (self.resources / "runtime/ct_whisper.so").symlink_to(self.root / "absent")
        with self.assertRaises(manifest.Invalid):
            runtime.snapshot(self.binary)

    def test_fingerprint_validates_recorded_data(self):
        sha = "a" * 64
        for invalid in (
            [],
            {},
            {"executable": "x"},
            {"executable": None},
            {"executable": sha, 42: sha},
            {"executable": sha, "/absolute.dll": sha},
            {"executable": sha, r"resources\data.dll": sha},
            {"executable": sha, "resources/../outside.dll": sha},
            {"executable": sha, "model.gguf": sha},
        ):
            with self.subTest(snapshot=invalid), self.assertRaises(manifest.Invalid):
                runtime.fingerprint(invalid)

    def test_report_binds_both_hashes(self):
        self.write("bin/resources/llama-server")
        files = runtime.snapshot(self.binary)
        digest = runtime.fingerprint(files)
        data = {"runtime_files": files, "runtime_sha256": digest, "binary_sha256": files["executable"]}
        self.assertEqual(runtime.verify_report(data), digest)
        for field in data:
            partial = data.copy()
            del partial[field]
            with self.assertRaises(manifest.Invalid):
                runtime.verify_report(partial)
            partial[field] = "0" * 64 if field != "runtime_files" else {"executable": files["executable"]}
            with self.assertRaises(manifest.Invalid):
                runtime.verify_report(partial)
