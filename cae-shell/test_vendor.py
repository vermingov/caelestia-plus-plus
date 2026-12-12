"""Exercise the GPUI cache using a tiny local Cargo checkout and no network."""

import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import unittest


class Vendor(unittest.TestCase):
    def setUp(self):
        tree = TemporaryDirectory()
        self.addCleanup(tree.cleanup)
        self.root = Path(tree.name)
        self.shell = self.root / "some project" / "cae-shell"
        self.link = self.shell.parent / ".cae-gpui"
        self.cache = self.root / "cache" / "caelestia" / "zed-fork"
        self.env = dict(os.environ, XDG_CACHE_HOME=str(self.root / "cache"), CARGO_HOME=str(self.root / "cargo"))
        self.env.pop("CAE_GPUI_FORK", None)
        source = self.root / "cargo/git/checkouts/zed-test/ab12345"
        for name in ("gpui", "gpui_platform"):
            crate = source / "crates" / name
            crate.mkdir(parents=True)
            (crate / "Cargo.toml").write_text("before\n")
        (self.shell / "app").mkdir(parents=True)
        (self.shell / "app/Cargo.toml").write_text('gpui = { git = "test/zed", rev = "ab12345" }')
        (self.shell / "patches").mkdir()
        self.patch = self.shell / "patches/test.patch"
        self.patch.write_text("--- a/crates/gpui/Cargo.toml\n+++ b/crates/gpui/Cargo.toml\n@@ -1 +1 @@\n-before\n+after\n")
        self.vendor = self.shell / "vendor.sh"
        shutil.copy(Path(__file__).with_name("vendor.sh"), self.vendor)

    def build(self, **env):
        return subprocess.run([self.vendor], env={**self.env, **env}, capture_output=True, text=True, timeout=10)

    def test_build_relink_and_switch_cache(self):
        self.assertEqual(self.build().returncode, 0)
        self.assertTrue(self.link.samefile(self.cache))
        self.assertEqual((self.link / "crates/gpui/Cargo.toml").read_text(), "after\n")
        self.link.unlink()
        self.assertIn("already", self.build().stdout)
        self.assertTrue(self.link.samefile(self.cache))
        other = self.root / "separate cache"
        self.assertEqual(self.build(CAE_GPUI_FORK=str(other)).returncode, 0)
        self.assertTrue(self.link.samefile(other))

    def test_preserve_checkout_and_last_good_build(self):
        self.assertNotEqual(self.build(CAE_GPUI_FORK=str(self.shell)).returncode, 0)
        self.assertTrue(self.vendor.exists())
        self.assertEqual(self.build().returncode, 0)
        self.patch.write_text("invalid patch\n")
        self.assertNotEqual(self.build().returncode, 0)
        self.assertEqual((self.link / "crates/gpui/Cargo.toml").read_text(), "after\n")


if __name__ == "__main__":
    unittest.main()
