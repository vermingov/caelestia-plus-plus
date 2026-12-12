"""Exercise handover and readiness without interacting with a real session."""

import io
import json
import os
from pathlib import Path
import shlex
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import bar_ready
import retire
import standalone


def result(stdout="", code=0):
    return subprocess.CompletedProcess([], code, stdout, "")


class Readiness(unittest.TestCase):
    active = "ActiveState=active\nMainPID=421\n"
    layer = "Layer 0x42: xywh: 0 0 1920 60, namespace: caelestia-bar, pid: 421"

    @patch("subprocess.run")
    def test_exact_owner_and_namespace_on_one_layer(self, run):
        for layers, expected in [
            (self.layer, "421"),
            (self.layer + "9", None),
            (self.layer.replace("421", "23"), None),
            (self.layer.replace("-bar", "-bar-preview"), None),
            ("namespace: caelestia-bar, pid: 23\nnamespace: other, pid: 421", None),
            ("namespace: other, pid: 876\n" + self.layer, "421"),
        ]:
            with self.subTest(layers=layers):
                run.side_effect = [result(self.active), result(layers)]
                self.assertEqual(bar_ready.drawing_pid(), expected)

    @patch("subprocess.run")
    def test_unavailable_or_inactive_service_never_claims_a_layer(self, run):
        for state in ["", "ActiveState=active", "MainPID=421", "MainPID=0\nActiveState=active",
                      "MainPID=421\nActiveState=failed", "MainPID=42x\nActiveState=active"]:
            run.side_effect = [result(state)]
            self.assertIsNone(bar_ready.drawing_pid())
        for failure in [FileNotFoundError(), subprocess.TimeoutExpired("hyprctl", 2), result(self.layer, 1)]:
            run.side_effect = [result(self.active), failure]
            self.assertIsNone(bar_ready.drawing_pid())
        run.side_effect = [result(self.active, 1)]
        self.assertIsNone(bar_ready.drawing_pid())

    @patch("time.sleep")
    @patch("subprocess.run")
    def test_wait_rechecks_the_service_after_a_restart(self, run, sleep):
        run.side_effect = [result(self.active), result(self.layer + "9"),
                           result(self.active.replace("421", "4219")), result(self.layer + "9")]
        self.assertEqual(bar_ready.drawing_pid(wait=True), "4219")
        sleep.assert_called_once_with(0.25)

    @patch("time.sleep")
    @patch("subprocess.run")
    def test_wait_for_missing_bar_is_bounded(self, run, sleep):
        run.return_value = result()
        self.assertIsNone(bar_ready.drawing_pid(wait=True))
        self.assertEqual(run.call_count, 40)
        self.assertEqual(sleep.call_count, 39)

    @patch("subprocess.run")
    def test_retirement_requires_an_enabled_unit_drawing_its_own_bar(self, run):
        run.side_effect = [result(code=1)]
        self.assertFalse(retire.cae_is_drawing()[0])
        run.side_effect = [result(), result(self.active), result(self.layer + "9")]
        self.assertFalse(retire.cae_is_drawing()[0])
        run.side_effect = [result(), result(self.active), result(self.layer)]
        self.assertTrue(retire.cae_is_drawing()[0])


class RetirementCache(unittest.TestCase):
    name = "caelestia++-quickshell"
    label = name + "-3.0-1-any.pkg.tar.zst"

    def setUp(self):
        root = Path(self.enterContext(TemporaryDirectory()))
        self.cache = root / "rollback"
        self.cache.mkdir()
        self.saved = self.cache / self.label
        self.enterContext(patch.object(retire, "PACKAGE_CACHE", self.cache))
        self.enterContext(patch.object(retire, "PACMAN_CACHE", root / "pacman"))
        self.enterContext(patch("builtins.print"))
        self.which = self.enterContext(patch("shutil.which", return_value=None))
        self.run = self.enterContext(patch("subprocess.run", side_effect=AssertionError("unexpected command")))
        asset = {"name": self.label, "size": 8, "browser_download_url": "https://fixture.invalid/pkg"}
        self.query = self.enterContext(patch("urllib.request.urlopen", side_effect=lambda *a, **k:
            io.BytesIO(json.dumps({"assets": [asset]}).encode())))
        self.transfer = self.enterContext(patch("urllib.request.urlretrieve"))

    def test_interrupted_and_short_transfers_do_not_count_on_retry(self):
        def interrupted(_, path):
            path.write_bytes(b"bad")
            raise OSError("interrupted")

        self.transfer.side_effect = interrupted
        self.assertEqual(retire.kept_for_a_way_back([self.name]), [self.name])
        self.assertEqual(list(self.cache.iterdir()), [])
        self.transfer.side_effect = lambda _, path: path.write_bytes(b"short")
        self.assertEqual(retire.kept_for_a_way_back([self.name]), [self.name])
        self.assertEqual(list(self.cache.iterdir()), [])
        self.transfer.side_effect = lambda _, path: path.write_bytes(b"complete")
        self.assertEqual(retire.kept_for_a_way_back([self.name]), [])
        self.assertEqual(retire.kept_for_a_way_back([self.name]), [])
        self.assertEqual(self.saved.read_bytes(), b"complete")
        self.assertEqual(self.transfer.call_count, 3)
        self.run.assert_not_called()

    def test_existing_copy_survives_transfer_and_validation_errors(self):
        self.saved.write_bytes(b"previous")
        self.which.return_value = "/mock/bsdtar"
        self.run.side_effect = lambda argv, **_: result(code=int(argv[-1].read_bytes() != b"complete"))
        self.transfer.side_effect = lambda _, path: path.write_bytes(b"damaged!")
        self.assertEqual(retire.kept_for_a_way_back([self.name]), [self.name])
        self.assertEqual(self.saved.read_bytes(), b"previous")
        self.transfer.side_effect = OSError("offline")
        self.assertEqual(retire.kept_for_a_way_back([self.name]), [self.name])
        self.assertEqual(self.saved.read_bytes(), b"previous")

    def test_revert_will_pick_the_checked_copy_even_if_its_source_was_older(self):
        self.saved.touch()
        os.utime(self.saved, (20, 20))
        retire.PACMAN_CACHE.mkdir()
        valid = retire.PACMAN_CACHE / (self.name + "-2.0-1-any.pkg.tar.zst")
        valid.write_bytes(b"complete")
        os.utime(valid, (10, 10))
        self.assertEqual(retire.kept_for_a_way_back([self.name]), [])
        latest = max(self.cache.iterdir(), key=lambda p: p.stat().st_mtime_ns)
        self.assertEqual(latest.read_bytes(), b"complete")
        self.assertEqual(self.saved.read_bytes(), b"")
        self.query.assert_not_called()

    def test_do_not_retire_when_revert_would_select_a_broken_future_dated_copy(self):
        broken = self.cache / (self.name + "-2.0-1-any.pkg.tar.zst")
        broken.touch()
        future = broken.stat().st_mtime + 3600
        os.utime(broken, (future, future))
        self.transfer.side_effect = lambda _, path: path.write_bytes(b"complete")
        self.assertEqual(retire.kept_for_a_way_back([self.name]), [self.name])
        self.assertEqual(list(self.cache.iterdir()), [broken])


class Handover(unittest.TestCase):
    @patch("sys.argv", ["standalone.py", "--apply", "--now"])
    @patch("shutil.which", return_value=None)
    @patch.object(standalone, "files")
    @patch("subprocess.run")
    def test_now_requires_hyprctl_before_installing_or_editing(self, run, files, _):
        with self.assertRaisesRegex(SystemExit, "hyprctl"):
            standalone.main()
        files.assert_not_called()
        run.assert_not_called()

    @patch.object(standalone, "quickshell_to_fall_back_on", return_value=False)
    @patch.object(standalone, "drawing_pid", return_value="421")
    @patch("subprocess.run")
    def test_failed_unit_start_cannot_succeed_on_an_existing_layer(self, run, drawing, _):
        run.side_effect = [result(code=1), result(code=1), result(code=1), result()]
        with self.assertRaisesRegex(SystemExit, "cae did not come up"):
            standalone.hand_over()
        drawing.assert_not_called()

    def test_only_resolves_relevant_commands(self):
        with patch.object(standalone, "spell", side_effect=lambda command, _: "/bin/" + command) as spell:
            source = '-- untouched\n' * 40 + 'hl.dsp.global("caelestia:launcher")\n'
            result, notes = standalone.changed(source)
            self.assertTrue(result.endswith('hl.dsp.exec_cmd("/bin/cae-shell launcher")\n'))
            self.assertEqual(len(notes), 1)
            self.assertEqual(spell.call_count, 2)

    @patch.object(standalone, "BIN", Path("/user's files/cae \"test\" $HOME"))
    @patch.object(Path, "is_file", return_value=True)
    def test_custom_path_survives_lua_and_shell_quoting(self, _):
        source = 'hl.dsp.global("caelestia:mediaNext")\n'
        result, _ = standalone.changed(source)
        command = json.loads(result.removeprefix('hl.dsp.exec_cmd(').removesuffix(')\n'))
        self.assertEqual(shlex.split(command), [str(standalone.BIN / "cae-shell"), "media", "next"])
        self.assertEqual(standalone.changed(result), (result, []))

    @patch("builtins.print")
    @patch("sys.argv", ["standalone.py", "--now"])
    @patch("shutil.which", return_value="/usr/bin/hyprctl")
    @patch.object(standalone, "files", return_value=[])
    @patch.object(standalone, "unit_enabled", return_value=False)
    @patch.object(standalone, "sync_custom_keys")
    @patch("subprocess.run")
    @patch.object(standalone, "hand_over")
    def test_half_done_switches_once(self, switch, installer, sync, *_):
        installer.return_value.returncode = 0
        standalone.main()
        installer.assert_called_once()
        sync.assert_called_once()
        switch.assert_called_once()


if __name__ == "__main__":
    unittest.main()
