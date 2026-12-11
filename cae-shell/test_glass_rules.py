"""Exercise the release migration in a temporary home without a compositor."""

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from glass_rules import FLOAT, GLASS, NOTIFS, OPAQUE, PANEL, changed

ROOT = Path(__file__).resolve().parents[1]
STEP = next(step for step in json.loads((ROOT / "release.json").read_text())["migrations"]
            if step["name"] == "glass-rules")
BAR = b'hl.layer_rule({ match = { namespace = "caelestia-bar" }, animation = "slide top" })'
STOCK = b"\r\n".join((FLOAT, OPAQUE, BAR, PANEL))


class GlassRules(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        config = Path(home.name) / ".config"
        self.env = dict(os.environ, HOME=home.name, XDG_CONFIG_HOME=str(config), SHELL_DIR=str(ROOT))
        self.path = config / "hypr/hyprland/rules.lua"
        self.path.parent.mkdir(parents=True)
        self.kept = self.path.with_name("rules.lua.before-cae-glass")

    def command(self, action, expected=0):
        command = 'python3 "$SHELL_DIR/cae-shell/glass_rules.py" --undo' if action == "undo" else STEP[action]
        result = subprocess.run(["bash", "-c", command], env=self.env, capture_output=True)
        self.assertEqual(result.returncode, expected, result.stderr)

    def test_round_trip(self):
        first = self.path.with_name("rules.lua.before-cae")
        first.write_bytes(b"previous backup")
        self.path.write_bytes(STOCK)
        self.path.chmod(0o640)
        self.command("done", 1)
        self.assertFalse(self.kept.exists())
        self.command("run")
        self.command("done")
        self.command("run")
        self.assertEqual(self.kept.read_bytes(), STOCK)
        self.assertEqual(self.path.stat().st_mode & 0o777, 0o640)
        self.assertEqual(self.path.read_bytes(), b"\r\n".join((FLOAT, GLASS, BAR, NOTIFS, PANEL)))
        self.command("undo")
        self.command("undo")
        self.assertEqual(self.path.read_bytes(), STOCK)
        self.assertEqual(first.read_bytes(), b"previous backup")

    def test_undo_preserves_later_edits(self):
        self.path.write_bytes(STOCK)
        self.command("run")
        edited = self.path.read_bytes() + b"\n-- personal settings\n"
        self.path.write_bytes(edited)
        self.command("undo", 1)
        self.assertEqual(self.path.read_bytes(), edited)
        self.assertEqual(self.kept.read_bytes(), STOCK)

    def test_missing_and_custom(self):
        self.command("done")
        self.command("run")
        self.assertFalse(self.path.exists())
        for namespace in (b"caelestia-notifs", b"caelestia-(notifs|panel)", b"^caelestia-.*$"):
            rule = b'hl.layer_rule({ match = { namespace = "' + namespace + b'" }, blur = false })'
            custom = b"\n".join((FLOAT, OPAQUE + b" -- keep opaque", PANEL, rule))
            self.assertEqual(changed(custom), custom)
        self.assertEqual(changed(OPAQUE + b"\n" + NOTIFS), GLASS + b"\n" + NOTIFS)
        self.assertEqual(changed(GLASS + b"\n" + PANEL), b"\n".join((GLASS, NOTIFS, PANEL)))

    def test_existing_backup_is_never_overwritten(self):
        self.path.write_bytes(STOCK)
        self.kept.write_bytes(b"earlier rules")
        self.command("run", 1)
        self.assertEqual(self.kept.read_bytes(), b"earlier rules")
        self.assertEqual(self.path.read_bytes(), STOCK)


if __name__ == "__main__":
    unittest.main()
