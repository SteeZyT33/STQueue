"""Exercise both native cache backends with temporary packages. Run from this directory."""
import json
import os
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch
import zipfile

import local


class CacheTests(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.base = Path(root.name).resolve()
        base = patch.object(local, "BASE", self.base)
        base.start()
        self.addCleanup(base.stop)
        self.runner = "runner-win" if local.WINDOWS else "runner-1"
        self.folder = self.base / self.runner / "_work" / "_sm-host-pr" / "123"
        self.folder.mkdir(parents=True)
        self.name = f"pr-12-run-56-try-2-{local.PLATFORM}.zip"
        self.package("12")

    def package(self, pr):
        self.path = self.folder / self.name
        with zipfile.ZipFile(self.path, "w") as z:
            z.comment = b"sm-host-pr-v1"
            z.writestr("sm-host-windows-amd64.zip" if local.WINDOWS else "sm-host-linux-amd64.tar.gz", b"mock")
            z.writestr("SHA256SUMS" if local.WINDOWS else "SHA256SUMS.linux", b"mock")
            z.writestr("build.json", json.dumps(dict(platform=local.PLATFORM,repo="123",pr=pr,run="56",attempt="2",
                                                    ref="refs/heads/main" if pr is None else "refs/pull/12/merge")))

    def age(self):
        t = time.time() - 8 * 86400
        os.utime(self.path, (t,t))

    def target(self):
        [row] = local.scan("123")
        return [self.runner, self.name, row["stamp"]]

    def test_remove_one_old_file(self):
        self.age()
        neighbor = self.folder / "private.zip"
        neighbor.write_bytes(b"untouched")
        self.assertTrue(local.scan("123", self.target()))
        self.assertFalse(self.path.exists())
        self.assertEqual(neighbor.read_bytes(), b"untouched")

    def test_recent_or_changed(self):
        with self.assertRaises(ValueError):
            local.scan("123", self.target())
        self.age()
        selected = self.target()
        self.path.write_bytes(b"changed")
        self.age()
        with self.assertRaises(ValueError):
            local.scan("123", selected)
        self.assertTrue(self.path.exists())
        self.assertFalse(local.scan("123")[0]["verified"])

    def test_main_is_visible_and_protected_even_when_old(self):
        self.name = self.name.replace("pr-12-", "main-")
        self.package(None)
        self.age()
        row, = [i for i in local.scan("123") if i["branch"] == "main"]
        self.assertFalse(row["verified"])
        self.assertEqual(row["pr"], 0)
        self.assertEqual(row["bytes"], self.path.stat().st_size)
        with self.path.open("rb") as f:
            self.assertTrue(local.valid(f, "123", local.NAME.fullmatch(self.name)))
        with self.assertRaises(ValueError):
            local.scan("123", [self.runner, self.name, row["stamp"]])
        self.assertTrue(self.path.exists())

    def test_reject_alias_and_escape(self):
        self.age()
        pick = self.target()
        self.assertFalse(local.scan("123", [self.runner, "../" + self.name, pick[-1]]))
        with self.assertRaises(ValueError):
            local.scan("../123")
        os.link(self.path, self.folder / "second.zip")
        self.assertFalse(local.scan("123")[0]["verified"])
        with self.assertRaises(ValueError):
            local.scan("123", pick)
        self.assertTrue(self.path.exists())


if __name__ == "__main__":
    unittest.main()
