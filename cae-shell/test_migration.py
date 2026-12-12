"""Session migration uses a private home and a simulated service manager."""

import json
import os
from pathlib import Path
import shlex
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import standalone


class Migration(unittest.TestCase):
    def setUp(self):
        home = Path(self.enterContext(TemporaryDirectory()))
        self.enterContext(patch.dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / ".config")))
        self.lua = home / ".config/hypr/hyprland"
        self.lua.mkdir(parents=True)
        self.enterContext(patch.object(standalone, "HYPR", self.lua))
        self.enterContext(patch.object(standalone, "BIN", home / "bin"))
        self.enterContext(patch("builtins.print"))
        self.enabled = self.enterContext(patch.object(standalone, "unit_enabled", return_value=False))
        self.cli = self.enterContext(patch("shutil.which", return_value="/mock/caelestia"))
        self.legacy = self.enterContext(patch.object(standalone, "quickshell_to_fall_back_on", return_value=True))
        self.commands = self.enterContext(patch("subprocess.run", side_effect=self.run_command))
        self.build_exit = self.qs_exit = 0
        self.originals = {
            "execs.lua": (standalone.QUICKSHELL_EXEC + "\r\n").encode(),
            "keybinds.lua": b'hl.dsp.global("caelestia:launcher")\n',
            "rules.lua": b"-- my own rules\n",
        }
        for name, data in self.originals.items():
            (self.lua / name).write_bytes(data)

    def run_command(self, command, **kwargs):
        if command[0] == "bash":
            if self.build_exit == 0:
                standalone.BIN.mkdir(exist_ok=True)
                for name in ("cae-session", "cae-shell"):
                    (standalone.BIN / name).touch()
            return subprocess.CompletedProcess(command, self.build_exit)
        if command == ["qs", "--version"]:
            return subprocess.CompletedProcess(command, self.qs_exit)
        self.assertEqual(command, ["systemctl", "--user", "disable", standalone.UNIT])
        return subprocess.CompletedProcess(command, 0)

    def apply(self, mode="--apply"):
        with patch("sys.argv", ["standalone.py", mode]):
            standalone.main()

    def files(self):
        return {p.name: p.read_bytes() for p in self.lua.iterdir()}

    def half_moved(self):
        self.apply()
        self.commands.reset_mock()
        self.build_exit = 1

    def test_first_install_already_points_at_the_new_executables(self):
        standalone.BIN = standalone.BIN.with_name('my "local" bin')
        (self.lua / "keybinds.lua").write_text(
            'hl.dsp.global("caelestia:launcher")\nhl.dsp.global("caelestia:screenshot")\n')
        self.apply()

        def commands(file):
            return [shlex.split(json.loads(line.split("(", 1)[1][:-1]))
                    for line in (self.lua / file).read_text().splitlines() if line.startswith("hl.")]

        self.assertEqual(commands("execs.lua"), [[str(standalone.BIN / "cae-session")]])
        self.assertEqual(commands("keybinds.lua"), [
            [str(standalone.BIN / "cae-shell"), "launcher"], ["caelestia", "screenshot", "-r"]])
        self.enabled.return_value = True
        self.apply()
        self.commands.assert_called_once()

    def test_generated_shortcuts_follow_apply_and_undo_but_not_preview(self):
        helper = standalone.BIN / "caelestia-tools"
        helper.parent.mkdir()
        helper.touch()
        overrides = Path.home() / ".config/caelestia/hyprmod-overrides.lua"
        overrides.parent.mkdir()
        overrides.write_text("-- untouched by the migration script")
        observed = []
        def watch(command, **kwargs):
            if command == [helper, "hyprmod", "sync-binds"]:
                observed.append("-- cae starts from" in (self.lua / "execs.lua").read_text())
                return subprocess.CompletedProcess(command, 0)
            return self.run_command(command, **kwargs)

        self.commands.side_effect = watch
        with patch("sys.argv", ["standalone.py"]):
            standalone.main()
        self.assertEqual(observed, [])
        self.apply()
        self.apply("--undo")
        self.assertEqual(observed, [True, False])
        self.assertEqual(overrides.read_text(), "-- untouched by the migration script")

    def test_failed_install_keeps_user_edits_and_original_backups(self):
        self.half_moved()
        (self.lua / "rules.lua").write_text("-- more recent edit\n" + (self.lua / "rules.lua").read_text())
        previous = self.files()
        with self.assertRaisesRegex(SystemExit, "No safe automatic rollback"):
            self.apply()
        self.assertEqual(self.files(), previous)
        self.commands.assert_called_once()

    def test_bad_historical_copy_blocks_the_whole_automatic_restore(self):
        self.half_moved()
        (self.lua / ("rules.lua" + standalone.KEPT)).write_bytes(b"\xff")
        previous = self.files()
        with self.assertRaisesRegex(SystemExit, "No safe automatic rollback"):
            self.apply()
        self.assertEqual(self.files(), previous)
        self.commands.assert_called_once()

    def test_unavailable_fallback_never_disables_the_session(self):
        self.half_moved()
        previous = self.files()
        for cli, present, status in [(None, True, 0), ("cli", False, 0), ("cli", True, 1)]:
            self.cli.return_value = cli
            self.legacy.return_value = present
            self.qs_exit = status
            with self.assertRaisesRegex(SystemExit, "No safe automatic rollback"):
                self.apply()
            self.assertEqual(self.files(), previous)
        self.assertFalse(any(c.args[0][0] == "systemctl" for c in self.commands.call_args_list))

    def test_half_done_can_restore_an_unchanged_working_login(self):
        self.half_moved()
        with self.assertRaisesRegex(SystemExit, "Quickshell starts it again"):
            self.apply()
        self.assertEqual(self.files(), self.originals)
        self.assertEqual(self.commands.call_args.args[0][2], "disable")

    def test_partial_write_restores_exact_current_bytes_and_enabled_unit(self):
        self.enabled.return_value = True
        for name in self.originals:
            (self.lua / (name + standalone.KEPT)).write_bytes(b"stale copy")
        previous = self.files()
        write = Path.write_bytes

        def fail_second(path, data):
            if path.name == "keybinds.lua" and data != self.originals[path.name]:
                write(path, b"partial")
                raise OSError("interrupted write")
            return write(path, data)

        with patch.object(Path, "write_bytes", fail_second), self.assertRaisesRegex(SystemExit, "interrupted"):
            self.apply()
        self.assertEqual(self.files(), previous)
        self.commands.assert_called_once()

    def test_change_during_build_leaves_every_config_alone(self):
        def changed(command, **kwargs):
            if command[0] == "bash":
                (self.lua / "rules.lua").write_bytes(b"concurrent edit")
            return self.run_command(command, **kwargs)

        self.commands.side_effect = changed
        self.legacy.return_value = False
        with self.assertRaisesRegex(SystemExit, "changed during installation"):
            self.apply()
        self.assertEqual(self.files(), {**self.originals, "rules.lua": b"concurrent edit"})
        self.commands.assert_called_once()

    def test_missing_required_config_prevents_partial_undo(self):
        self.half_moved()
        (self.lua / "rules.lua").unlink()
        previous = self.files()
        with self.assertRaisesRegex(SystemExit, "not there"):
            self.apply("--undo")
        self.assertEqual(self.files(), previous)
        self.commands.assert_not_called()

    def test_explicit_undo_still_restores_the_historical_copies(self):
        self.half_moved()
        (self.lua / "keybinds.lua").write_text("newer edit")
        self.legacy.return_value = False
        self.apply("--undo")
        self.assertEqual(self.files(), self.originals)

    def test_unsuitable_last_backup_prevents_install(self):
        (self.lua / ("rules.lua" + standalone.KEPT)).symlink_to("missing")
        with self.assertRaisesRegex(SystemExit, "cannot keep"):
            self.apply()
        self.commands.assert_not_called()


if __name__ == "__main__":
    unittest.main()
