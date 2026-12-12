"""Offline checks for the scripts called from desktop settings."""

import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent


class Helpers(unittest.TestCase):
    def test_refresh(self):
        def probe(data):
            return subprocess.check_output(
                [sys.executable, HERE / "systemcheck-refresh.py"], text=True, input=data,
            ).strip()

        panel = {"name": "DP-1", "height": 1080, "width": 1920, "refreshRate": 60,
                 "availableModes": ["1280x720@240Hz", "1920x1080@bad", "1920x1080@144Hz"]}
        almost = dict(panel, name="DP-2", refreshRate=143.95)
        self.assertEqual(probe(json.dumps([panel, almost])), "refresh|1|DP-1 60Hz (max 144Hz)")
        for data in ("", "bad JSON", "[]", json.dumps([almost])):
            self.assertEqual(probe(data), "refresh|0|")

    def test_entries(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "hidden.desktop").write_text("NoDisplay=true\nExec=missing\nbad entry")
            (root / "first.desktop").write_text("TryExec=echo\nExec=missing")
            (root / "broken.desktop").write_text("[Desktop Entry]\nExec=cae-test-missing %u")
            odd = root / "odd name's | file\n2.desktop"
            odd.write_text("Exec=cae-test-missing")
            result = subprocess.check_output(
                ["bash", HERE / "systemcheck-desktop.sh", root],
                env={"HOME": tmp, "PATH": os.defpath},
            )
            self.assertCountEqual(result.decode().split("\0"), [
                f"malformed|{root}/hidden.desktop", f"broken|{root}/broken.desktop",
                f"broken|{odd}", "",
            ])

    def test_entry_executables(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            program = root / "photo editor"
            exact = root / "photo=editor"
            for exe in (program, exact, root / "viewer"):
                exe.touch()
                exe.chmod(0o700)
            entries = {
                "env": "Exec=env MODE=dark LANG=C viewer %U",
                "crlf": "Exec=/usr/bin/env MODE=dark viewer\r\n\r",
                "quoted-value": r'Exec=/usr/bin/env "X=foo \"bar\" baz" viewer',
                "quoted-path": f'Exec=env MODE=dark "{exact}" %u',
                "env-value": 'Exec=env TITLE="Photo editor" viewer %U',
                "env-options": "Exec=env -u MODE viewer",
                "quoted": f'Exec="{program}" --mode=dark',
                "both": f'Exec=/usr/bin/env "TITLE=Photo editor" "{program}" %u',
                "try": f"TryExec={exact}\nTryExec=missing\nExec=missing",
                "first": "Exec=viewer\nExec=missing",
                "missing": "Exec=env MODE=dark missing %U\nExec=viewer",
                "missing-env": 'Exec=/usr/bin/env "TITLE=Photo editor" missing',
                "missing-quoted": f'Exec="{program} missing" %u',
                "missing-try": f"TryExec={exact}=gone\nTryExec=viewer\nExec=viewer",
            }
            for name, value in entries.items():
                (root / f"{name}.desktop").write_text(f"[Desktop Entry]\n{value}\n")
            result = subprocess.check_output(
                ["/bin/bash", HERE / "systemcheck-desktop.sh", root],
                env={"HOME": tmp, "PATH": tmp},
            )
            self.assertCountEqual(result.decode().split("\0"), [
                f"broken|{root}/missing.desktop", f"broken|{root}/missing-env.desktop",
                f"broken|{root}/missing-quoted.desktop", f"broken|{root}/missing-try.desktop", "",
            ])

    def test_autostart(self):
        startup = runpy.run_path(str(HERE / "startup-ctl.py"))
        with tempfile.TemporaryDirectory() as tmp:
            entry = Path(tmp) / "sample.desktop"
            other = "[Desktop Action Test]\nHidden=true\n"
            entry.write_text("[Desktop Entry]\nExec=echo\nHidden=false\n" + other)
            for enabled in (False, True):
                startup["cmd_set_enabled"](str(entry), enabled)
                self.assertEqual(startup["is_enabled"](startup["parse"](entry)), enabled)
                self.assertTrue(entry.read_text().endswith(other))

    def startup_paths(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        user, system = Path(tmp.name) / ".config/autostart", Path(tmp.name) / "system"
        system.mkdir()
        with patch.dict(os.environ, HOME=tmp.name, XDG_CONFIG_HOME=""):
            startup = runpy.run_path(str(HERE / "startup-ctl.py"))
        self.assertEqual(startup["USER_DIR"], user)
        startup["cmd_scan"].__globals__["SYSTEM_DIR"] = system
        return startup, system / "sample.desktop", user / "sample.desktop"

    def test_autostart_mask_follows_vendor_changes_and_survives_removal(self):
        startup, vendor, mask = self.startup_paths()
        toggle, remove = startup["cmd_set_enabled"], startup["cmd_remove"]
        vendor.write_text("[Desktop Entry]\nName=Old\nExec=old\n")
        toggle(str(vendor), False)
        data = b"[Desktop Entry]\nHidden=true\nX-Caelestia-Mask=true\n"
        self.assertEqual(mask.read_bytes(), data)
        remove(str(mask))
        remove(str(vendor))
        self.assertEqual(mask.read_bytes(), data)
        vendor.unlink()
        with patch("builtins.print") as output:
            startup["cmd_scan"]()
            output.assert_not_called()
        for key in (mask, vendor):
            with self.assertRaises(FileNotFoundError):
                toggle(str(key), True)
        self.assertEqual(mask.read_bytes(), data)

        updated = "[Desktop Entry]\nName=Updated\nExec=new\nIcon=icon\nOnlyShowIn=KDE;\n"
        vendor.write_text(updated)
        with patch("builtins.print") as output:
            startup["cmd_scan"]()
            output.assert_called_once_with(f"as|0|{vendor}|Updated|new|icon")
        toggle(str(mask), True)
        self.assertFalse(mask.exists())
        with self.assertRaises(FileNotFoundError):
            toggle(str(mask), True)
        toggle(str(vendor), False)
        toggle(str(vendor), True)
        self.assertFalse(mask.exists())
        self.assertEqual(vendor.read_text(), updated)
        with patch("builtins.print") as output:
            startup["cmd_scan"]()
            output.assert_called_once_with(f"as|1|{vendor}|Updated|new|icon")

    def test_autostart_enabling_vendor_disabled_entries_preserves_all_sections(self):
        startup, vendor, override = self.startup_paths()
        fields = "Name=Sample\nName[da]=Eksempel\nTryExec=sample\nExec=sample\nOnlyShowIn=KDE;\n"
        actions = "[Desktop Action Open]\nHidden=true\nExec=sample --open\n"
        for flag in ("Hidden=true", "X-GNOME-Autostart-enabled=false"):
            source = f"[Desktop Entry]\n{flag}\n{fields}{actions}"
            vendor.write_text(source)
            if flag == "Hidden=true":
                startup["cmd_remove"](str(vendor))
            startup["cmd_set_enabled"](str(vendor), True)
            self.assertTrue(startup["is_enabled"](startup["parse"](override)))
            self.assertIn(fields, override.read_text())
            self.assertTrue(override.read_text().endswith(actions))
            self.assertEqual(vendor.read_text(), source)
            override.unlink()

    def test_autostart_rejects_stale_system_keys_and_never_follows_user_links(self):
        startup, vendor, override = self.startup_paths()
        vendor.write_text("[Desktop Entry]\nExec=sample\n")
        override.parent.mkdir(parents=True)
        target = override.parent / "target"
        target.write_bytes(startup["MASK"])
        for kind in ("legacy", "edited", "link", "dangling"):
            if kind == "legacy":
                override.write_text("[Desktop Entry]\nType=Application\nName=Sample\nExec=sample\nIcon=\nHidden=true\n")
            elif kind == "edited":
                override.write_bytes(startup["MASK"] + b"# user change\n")
            else:
                override.symlink_to(target if kind == "link" else target.with_name("absent"))
                with self.assertRaises(OSError):
                    startup["cmd_set_enabled"](str(override), False)
            before = override.readlink() if override.is_symlink() else override.read_bytes()
            for enabled in (False, True):
                with self.assertRaises(FileExistsError):
                    startup["cmd_set_enabled"](str(vendor), enabled)
            with self.assertRaises(FileExistsError):
                startup["cmd_remove"](str(vendor))
            self.assertEqual(override.readlink() if override.is_symlink() else override.read_bytes(), before)
            self.assertEqual(target.read_bytes(), startup["MASK"])
            override.unlink()

        override.symlink_to(target.with_name("absent"))
        with patch("builtins.print") as output:
            startup["cmd_add"]("Sample", "sample")
            output.assert_called_once_with(str(override.with_name("sample-1.desktop")))
        self.assertTrue(override.is_symlink())
        self.assertFalse(override.exists())

    def test_broken_overrides_do_not_replace_either_file(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp):
            helper = runpy.run_path(str(HERE / "hyprmod-ctl.py"))
            state = Path(helper["STATE"])
            lua = Path(helper["GENERATED"])
            state.parent.mkdir(parents=True)
            self.assertEqual(helper["load_state"]()["binds"], [])
            lua.write_text("-- keep this\n")
            for bad in (b"{", b"\xff", b"[]", b'{"binds":{}}', b'{"options":false}'):
                state.write_bytes(bad)
                with self.assertRaises(SystemExit), patch("socket.socket", side_effect=AssertionError):
                    helper["cmd_set_option"]("general:gaps_in", "3")
                self.assertEqual(state.read_bytes(), bad)
                self.assertEqual(lua.read_text(), "-- keep this\n")

    def test_override_pair_survives_an_unusable_target_or_failed_publish(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp):
            helper = runpy.run_path(str(HERE / "hyprmod-ctl.py"))
            state = Path(helper["STATE"])
            lua = Path(helper["GENERATED"])
            state.parent.mkdir(parents=True)
            state.write_text("{}")
            data = helper["load_state"]()
            data["options"]["general:border_size"] = 3
            lua.mkdir()
            with self.assertRaises(OSError):
                helper["save_state"](data)
            self.assertEqual(state.read_text(), "{}")
            lua.rmdir()
            lua.write_text("-- keep")
            replace = Path.replace

            def reject_json(source, dest):
                if dest == state:
                    raise PermissionError("could not publish JSON")
                return replace(source, dest)

            with patch.object(Path, "replace", reject_json), self.assertRaises(PermissionError):
                helper["save_state"](data)
            self.assertEqual(state.read_text(), "{}")
            self.assertEqual(lua.read_text(), "-- keep")
            self.assertEqual(set(state.parent.iterdir()), {state, lua})

    def test_partial_writes_restore_hard_linked_overrides(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, HOME=tmp):
            helper = runpy.run_path(str(HERE / "hyprmod-ctl.py"))
            state = Path(helper["STATE"])
            lua = Path(helper["GENERATED"])
            state.parent.mkdir(parents=True)
            originals = {state: b'{"options":{}}' + b" " * 200, lua: b"-- " + b"x" * 200}
            for path, contents in originals.items():
                path.write_bytes(contents)
                path.with_suffix(".alias" + path.suffix).hardlink_to(path)
            data = helper["load_state"]()
            data["options"]["general:border_size"] = 3
            write = os.pwrite

            for target in originals:
                with self.subTest(target=target):
                    failed = False

                    def interrupt(fd, contents, offset):
                        nonlocal failed
                        if not failed and os.path.samestat(target.stat(), os.fstat(fd)):
                            failed = True
                            self.assertEqual(os.fstat(fd).st_size, len(originals[target]))
                            return write(fd, contents[:7], offset)
                        return write(fd, contents, offset)

                    with patch.object(os, "pwrite", interrupt), self.assertRaisesRegex(OSError, "short write"):
                        helper["save_state"](data)
                    for path, contents in originals.items():
                        self.assertEqual(path.read_bytes(), contents)
                        self.assertTrue(path.samefile(path.with_suffix(".alias" + path.suffix)))

            helper["save_state"](data)
            self.assertEqual(state.read_text(), json.dumps(data, indent=2))
            self.assertEqual(lua.read_text(), helper["generate_lua"](data))

    def test_only_migrated_caelestia_shortcuts_are_translated(self):
        helper = runpy.run_path(str(HERE / "hyprmod-ctl.py"))
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            folder = home / "my tools"
            folder.mkdir()
            (folder / "cae-shell").touch()
            startup = home / ".config/hypr/hyprland/execs.lua"
            startup.parent.mkdir(parents=True)
            with patch.dict(os.environ, HOME=tmp, XDG_BIN_HOME=str(folder)):
                self.assertEqual(helper["native_commands"](), {})
                startup.write_text('-- cae starts from cae-shell.service now: hl.exec_cmd("caelestia shell -d")')
                commands = helper["native_commands"]()
                render = helper["bind_action_lua"]
                action = {"kind": "global", "value": "caelestia:launcher"}
                self.assertEqual(render(action, commands), f'''hl.dsp.exec_cmd("'{folder}/cae-shell' launcher")''')
                self.assertEqual(render(action, {}), 'hl.dsp.global("caelestia:launcher")')
                for value in ["other:launcher", "caelestia:unknown"]:
                    self.assertEqual(render(dict(action, value=value), commands), f'hl.dsp.global("{value}")')
                self.assertEqual(render(dict(action, kind="lua"), commands), action["value"])

    def test_settings(self):
        parse = runpy.run_path(str(HERE / "hyprmod-ctl.py"))["parse_scalar"]
        self.assertEqual(list(map(parse, ["false", "-1", ".25", '"x"', "raw"])),
                         [False, -1, 0.25, "x", None])
        doctor = runpy.run_path(str(HERE / "config-doctor.py"))["Doctor"]
        checker = doctor({"bar": {"entries": "array"}}, ["clock"])
        cfg = {"bar": {"entries": [None, {"id": "clock"}, None, {"id": "zzz"}]}}
        checker.check(cfg)
        checker.apply()
        self.assertEqual(cfg["bar"]["entries"], [{"id": "clock"}])


if __name__ == "__main__":
    unittest.main()
