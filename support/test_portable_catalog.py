"""Offline tests for the CPU catalog. Keep existing MLX components separate."""

import json
import tempfile
import unittest
from pathlib import Path

if __package__:
    from .model_install import Store
else:
    from model_install import Store


class CatalogTests(unittest.TestCase):
    def test_catalog_matches_profiles_and_pins(self):
        folder = Path(__file__).parent
        base = json.loads((folder / "catalog.json").read_bytes())
        cpu = json.loads((folder / "portable_catalog.json").read_bytes())
        self.assertEqual([p["id"] for p in base["profiles"]], [p["id"] for p in cpu["profiles"]])
        self.assertTrue(cpu["components"].keys().isdisjoint(base["components"]))
        for key, size, shards in (("qwen06cpu", 1880560703, 1), ("qwen17cpu", 4703055333, 2)):
            files = cpu["components"][key]["files"]
            self.assertEqual(sum(f["size"] for f in files), size)
            self.assertEqual(sum(f["path"].endswith(".safetensors") for f in files), shards)
            for entry in files:
                self.assertRegex(entry["url"], r"^https://huggingface\.co/Qwen/")
                self.assertRegex(entry["url"], r"/resolve/[a-f0-9]{40}/")
        for key in ("hy18q4", "hy18q8", "speaker"):
            cpu["components"][key] = base["components"][key]
        with tempfile.TemporaryDirectory() as root:
            store = Store(Path(root), cpu)
            self.assertEqual(
                [p["download_bytes"] for p in store.scan()["profiles"]],
                [3228992863, 3789089151, 6051487493, 6611583781],
            )
