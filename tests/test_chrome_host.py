"""Native Messaging registration tests, with no access to the real registry."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import MagicMock

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("chrome_host", ROOT / "support/chrome-host.py")
host = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(host)


class Registration(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.binary = self.home / "CueThread 테스트.exe"
        self.binary.write_bytes(b"test")
        self.binary.chmod(0o700)

    def test_unix_install_remove(self):
        for platform, env, directory in [
            ("darwin", {}, "Library/Application Support/Google/Chrome"),
            ("linux", {}, ".config/google-chrome"),
            ("linux", {"XDG_CONFIG_HOME": str(self.home / "custom")}, "custom/google-chrome"),
        ]:
            with self.subTest(platform=platform, env=env):
                path = host.location(platform, self.home, env)
                self.assertEqual(path, self.home / directory / "NativeMessagingHosts/com.cuethread.chrome.json")
                host.install(path, self.binary)
                host.install(path, self.binary)
                self.assertEqual(json.loads(path.read_text(encoding="utf-8")), {
                    "type": "stdio",
                    "name": "com.cuethread.chrome",
                    "description": host.DESCRIPTION,
                    "path": str(self.binary.resolve()),
                    "allowed_origins": ["chrome-extension://ifcfppaeopnddclfdijmnbediahgmoim/"],
                })
                host.remove(path)
                host.remove(path)
                self.assertFalse(path.exists())
                self.assertTrue(self.binary.exists())

    def windows(self):
        path = host.location("win32", self.home, {"LOCALAPPDATA": str(self.home)})
        self.assertEqual(path, self.home / "CueThread/NativeMessagingHosts/com.cuethread.chrome.json")
        registry = MagicMock()
        registry.OpenKey.side_effect = FileNotFoundError()
        return path, registry

    def test_windows_lifecycle(self):
        path, registry = self.windows()
        key = r"Software\Google\Chrome\NativeMessagingHosts\com.cuethread.chrome"
        host.install(path, self.binary, registry)
        self.assertTrue(path.exists())
        registry.CreateKey.assert_called_once_with(registry.HKEY_CURRENT_USER, key)
        registry.SetValueEx.assert_called_once_with(
            registry.CreateKey.return_value.__enter__.return_value, "", 0, registry.REG_SZ, str(path))
        registry.OpenKey.side_effect = None
        registry.QueryValueEx.return_value = (str(path), registry.REG_SZ)
        registry.QueryInfoKey.return_value = (0, 1, 0)
        host.install(path, self.binary, registry)
        self.assertEqual(registry.SetValueEx.call_count, 1)
        host.remove(path, registry)
        self.assertFalse(path.exists())
        registry.DeleteKey.assert_called_once_with(registry.HKEY_CURRENT_USER, key)
        registry.OpenKey.side_effect = FileNotFoundError()
        host.remove(path, registry)
        self.assertEqual(registry.DeleteKey.call_count, 1)

    def test_windows_conflict_and_failed_write(self):
        path, registry = self.windows()
        registry.OpenKey.side_effect = None
        registry.QueryValueEx.return_value = ("another app", registry.REG_SZ)
        with self.assertRaises(ValueError):
            host.install(path, self.binary, registry)
        with self.assertRaises(ValueError):
            host.remove(path, registry)
        registry.DeleteKey.assert_not_called()
        registry.SetValueEx.assert_not_called()
        registry.OpenKey.side_effect = FileNotFoundError()
        registry.SetValueEx.side_effect = PermissionError()
        registry.QueryInfoKey.return_value = (0, 0, 0)
        with self.assertRaises(PermissionError):
            host.install(path, self.binary, registry)
        self.assertFalse(path.exists())
        registry.DeleteKey.assert_called_once()

    def test_invalid_binary_and_foreign_manifest(self):
        path = self.home / "host.json"
        with self.assertRaises(FileNotFoundError):
            host.install(path, self.home / "missing")
        self.assertFalse(path.exists())
        foreign = host.manifest(self.binary)
        foreign["allowed_origins"].append("chrome-extension://another/")
        original = json.dumps(foreign)
        path.write_text(original, encoding="utf-8")
        with self.assertRaises(ValueError):
            host.install(path, self.binary)
        with self.assertRaises(ValueError):
            host.remove(path)
        self.assertEqual(path.read_text(encoding="utf-8"), original)


if __name__ == "__main__":
    unittest.main()
