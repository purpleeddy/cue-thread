"""Network-free tests of local checkpoint staging."""

import hashlib
import io
from pathlib import Path
import tarfile
import tempfile
import unittest

if __package__:
    from . import prepare
else:
    import prepare


class StagingTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.dest = self.root / "checkpoint"
        self.dest.mkdir()
        self.archive = self.root / "fixture.tar.bz2"

    def stage(self, entries, digest=None):
        with tarfile.open(self.archive, "w:bz2") as tar:
            for name, kind in entries:
                member = tarfile.TarInfo(f"model/{name}")
                member.type = kind
                if kind == tarfile.REGTYPE:
                    member.size = 1
                else:
                    member.linkname = "../../outside"
                tar.addfile(member, io.BytesIO(b"x"))
        content = self.archive.read_bytes()
        prepare.extract(self.archive, self.dest, "model", len(content),
                        digest or hashlib.sha256(content).hexdigest())

    def test_pin_precedes_any_extraction(self):
        with self.assertRaises(ValueError):
            self.stage([(name, tarfile.REGTYPE) for name in prepare.FILES], "0" * 64)
        self.assertFalse(list(self.dest.iterdir()))

    def test_only_fixed_paths_are_written(self):
        self.stage([(name, tarfile.REGTYPE) for name in (*prepare.FILES, "../../outside", "README")])
        self.assertEqual(sorted(p.name for p in self.dest.iterdir()), sorted(prepare.FILES))
        self.assertFalse((self.root / "outside").exists())

    def test_reject_links_duplicate_and_missing(self):
        for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE):
            with self.assertRaisesRegex(ValueError, "Unexpected"):
                self.stage([("tokens.txt", kind)])
        with self.assertRaisesRegex(ValueError, "Missing"):
            self.stage([])
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            self.stage([("tokens.txt", tarfile.REGTYPE)] * 2)


if __name__ == "__main__":
    unittest.main()
