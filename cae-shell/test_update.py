"""Run real updates in a private local Git repository with a fake desktop."""
import fcntl
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
from tempfile import TemporaryDirectory
import unittest


HERE = Path(__file__).resolve().parent


@unittest.skipIf(os.geteuid() == 0, "cae refuses to update as root")
class UpdateTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory(prefix="cae test ")
        self.addCleanup(tmp.cleanup)
        home = self.home = Path(tmp.name)
        repo = self.repo = home / "repo"
        self.bin = home / "bin"
        self.bin.mkdir()
        self.target = self.bin / "cae-shell"
        self.target.write_text("old")
        self.target.chmod(0o755)
        self.unit = home / ".config/systemd/user/cae-shell.service"
        self.unit.parent.mkdir(parents=True)
        self.unit.write_text("old unit")
        self.calls = home / "calls"
        self.calls.touch()
        self.env = {
            "HOME": str(home), "PATH": f"{self.bin}:{os.defpath}", "XDG_BIN_HOME": str(self.bin),
            "XDG_RUNTIME_DIR": str(home / "run"),
            "CAELESTIA_SHELL_DIR": str(repo), "GIT_CONFIG_NOSYSTEM": "1",
            "PYTHONPATH": str(home), "PYTHONDONTWRITEBYTECODE": "1",
        }
        # Keep the real polling loop and skip only its 250 ms sleep.
        (home / "sitecustomize.py").write_text("import time\ntime.sleep = lambda _: None\n")
        shell = repo / "cae-shell"
        (shell / "target/release").mkdir(parents=True)
        (shell / "target/release/cae-shell").write_text("new")
        shutil.copy(HERE.parent / "cae", repo)
        (repo / "assets").mkdir()
        shutil.copy(HERE.parent / "assets/root-versions.sh", repo / "assets")
        for name in ("update.sh", "install.sh"):
            shutil.copy(HERE / name, shell)
        shutil.copy(HERE / "cae-shell.service", shell)
        self.new_unit = (shell / "cae-shell.service").read_text().replace(
            "ExecStart=%h/.local/bin/cae-shell", f'ExecStart=:/usr/bin/env "{self.target}"')
        self.script(shell / "vendor.sh", "exit 0")
        (shell / "standalone.py").write_text("raise SystemExit('unexpected undo')")
        for tool in ("sudo", "pacman", "pgrep", "pkill", "setsid", "caelestia", "qs"):
            self.script(self.bin / tool, 'echo "unexpected $0" >> "$HOME/calls"; exit 1')
        self.script(self.bin / "curl", 'echo "{}"')
        self.script(self.bin / "cargo", 'exit "${BUILD_EXIT:-0}"')
        self.script(self.bin / "systemctl", """
            case "$2" in
                is-active|is-enabled) exit 0 ;;
                is-failed) test -n "$FAILED" ;;
                show) printf 'ActiveState=active\\nMainPID=421\\n' ;;
                restart) echo "restart $(cat "$XDG_BIN_HOME/cae-shell")" >> "$HOME/calls" ;;
                daemon-reload) echo reload >> "$HOME/calls" ;;
                *) echo "unexpected $*" >> "$HOME/calls"; exit 1 ;;
            esac
        """)
        self.script(self.bin / "journalctl", "exit 0")
        self.script(self.bin / "hyprctl", """
            case "${FAIL:-}" in
                always) pid=4219 ;;
                new) if grep -qx new "$XDG_BIN_HOME/cae-shell"; then pid=4219; else pid=421; fi ;;
                *) pid=421 ;;
            esac
            echo "namespace: caelestia-bar-preview, pid: 421"
            echo "namespace: caelestia-bar, pid: $pid"
        """)
        # No network remote. The tag is ahead of the checked out commit.
        self.git("init", "-b", "main")
        self.git("remote", "add", "origin", ".")
        self.commit("old")
        shutil.copy(HERE / "bar_ready.py", shell)
        (repo / "release.json").write_text(json.dumps({"migrations": [{"run": 'echo migrated >> "$HOME/calls"'}]}))
        self.commit("new")
        self.git("tag", "v2")

    @staticmethod
    def script(path, body):
        path.write_text("#!/bin/sh\n" + body)
        path.chmod(0o755)

    def git(self, *args):
        return subprocess.check_output(["git", *args], env=self.env, cwd=self.repo, text=True).strip()

    def commit(self, title):
        self.git("add", ".")
        self.git("-c", "user.name=Test", "-c", "user.email=test@localhost", "commit", "-qm", title)

    def update(self, expected, keep_backup=False, **env):
        result = subprocess.run(["bash", "cae"], env=self.env | env, cwd=self.repo, capture_output=True,
                                text=True, stdin=subprocess.DEVNULL, timeout=10)
        self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
        self.assertEqual(bool(list(self.bin.glob(".cae-update.*"))), keep_backup, result.stderr)
        return result.stdout + result.stderr

    def test_component_versions_are_read_without_running_installers(self):
        installer = self.home / "sample's install.sh"
        stamp = self.home / "sample.version"
        script = """
            set -euo pipefail
            source "$1"
            read_half_versions "$2" "$3"
            printf '%s|%s' "$repo_ver" "$inst_ver"
        """
        for declared, installed, expected in [
            ("root_half_version=3", "1", "3|1"),
            ("root_half_version=2\nroot_half_version=9", "", "2|"),
            ("# No stamp", "8", "|8"),
            ("root_half_version=broken", "bad", "|"),
        ]:
            installer.write_text("exit 10\n" + declared)
            stamp.write_text(installed)
            command = ["bash", "-c", script, "versions", self.repo / "assets/root-versions.sh", installer, stamp]
            self.assertEqual(subprocess.check_output(command, env=self.env, text=True), expected)

    def test_one_restart_after_migrations(self):
        self.git("switch", "-q", "--detach", "HEAD~")
        output = self.update(0)
        self.assertIn("starting again", output)
        self.assertIn("pid 421,", output)
        self.assertEqual(self.calls.read_text().splitlines(), ["reload", "migrated", "restart new"])
        self.assertEqual(self.unit.read_text(), self.new_unit)
        self.assertEqual(self.target.read_text(), "new")

    def test_only_complete_packages_are_cached_and_queued(self):
        name = "caelestia++-cli-2.0-1-any.pkg.tar.zst"
        cached = self.home / ".cache/caelestia/packages" / name
        url = "https://fixture.invalid/" + name.replace("++", "%2B%2b")
        asset = {"browser_download_url": url, "size": 8}
        release = self.home / "release.json"
        release.write_text(json.dumps({"assets": [asset]}))
        self.script(self.bin / "pacman", 'echo "$2 1.0-1"')
        self.script(self.bin / "vercmp", "echo 1")
        self.script(self.bin / "sudo", 'echo queued >> "$HOME/calls"')
        self.script(self.bin / "curl", """
            if [ "$1" = -fsSL ]; then
                echo query >> "$HOME/calls"
                cat "$HOME/release.json"
                exit
            fi
            echo transfer >> "$HOME/calls"
            printf %s "$PAYLOAD" > "$4"
            exit "${RESULT:-0}"
        """)
        self.assertIn("download failed", self.update(0, PAYLOAD="part", RESULT="18"))
        self.assertEqual(list(cached.parent.iterdir()), [])
        cached.write_text("part")  # Incomplete download from an earlier updater.
        self.assertIn("download failed", self.update(0, PAYLOAD="short"))
        self.assertNotIn("queued", self.calls.read_text())
        self.update(0, PAYLOAD="complete")
        self.assertEqual(cached.read_text(), "complete")
        self.update(0)
        del asset["size"]
        release.write_text(json.dumps({"assets": [asset]}))
        self.update(0)
        calls = self.calls.read_text().splitlines()
        self.assertEqual(calls.count("query"), 5)
        self.assertEqual(calls.count("transfer"), 3)
        self.assertEqual(calls.count("queued"), 3)
        self.assertEqual(list(cached.parent.iterdir()), [cached])

    def test_bad_release_restores_files_and_preserves_local_edits(self):
        self.git("switch", "-q", "--detach", "HEAD~")
        with (self.repo / "cae").open("a") as f:
            f.write("# local edit\n")
        output = self.update(1, FAIL="new")
        self.assertIn("previous shell is running", output)
        self.assertEqual(self.git("log", "-1", "--format=%s"), "old")
        self.assertIn("# local edit", (self.repo / "cae").read_text())
        self.assertEqual(self.unit.read_text(), "old unit")
        self.assertEqual(self.target.read_text(), "old")
        self.assertEqual(self.calls.read_text().splitlines(),
                         ["reload", "migrated", "restart new", "reload", "restart old"])

    def test_unchanged_checkout_still_recovers_installed_files(self):
        self.assertIn("previous shell is running", self.update(1, FAIL="new"))
        self.assertEqual(self.git("log", "-1", "--format=%s"), "new")
        self.assertEqual(self.unit.read_text(), "old unit")
        self.assertEqual(self.target.read_text(), "old")

    def test_no_fallback_leaves_session_enabled(self):
        output = self.update(1, FAIL="always")
        self.assertIn("could not confirm", output)
        self.assertNotIn("unexpected", output + self.calls.read_text())
        self.assertNotIn("Quickshell is running", output)

    def test_failure_before_restart_restores_files(self):
        (self.repo / "release.json").write_text("{")
        self.assertIn("could not read migrations", self.update(1))
        self.assertEqual(self.calls.read_text(), "reload\nreload\n")
        self.assertEqual(self.unit.read_text(), "old unit")
        self.assertEqual(self.target.read_text(), "old")

    def test_build_failure_leaves_old_shell_running(self):
        self.assertIn("failed to install", self.update(1, BUILD_EXIT="1"))
        self.assertEqual(self.calls.read_text(), "")
        self.assertEqual(self.target.read_text(), "old")

    def test_custom_build_directory_is_used_for_install_and_recovery(self):
        (self.repo / "cae-shell/target/release/cae-shell").write_text("stale")
        self.script(self.bin / "cargo", """
            while [ "$#" -gt 1 ] && [ "$1" != --target-dir ]; do shift; done
            test "$2" = "$CARGO_TARGET_DIR" || exit 1
            mkdir -p "$2/release" && echo new > "$2/release/cae-shell"
        """)
        output = self.update(1, CARGO_TARGET_DIR="custom builds", FAIL="new")
        self.assertIn("previous shell is running", output)
        self.assertIn("restart new", self.calls.read_text())
        self.assertEqual(self.target.read_text(), "old")

    def test_custom_shortcuts_only_refresh_after_a_verified_restart(self):
        overrides = self.home / ".config/caelestia/hyprmod-overrides.lua"
        overrides.parent.mkdir()
        overrides.touch()
        self.script(self.bin / "caelestia-tools", 'echo "$@" >> "$HOME/calls"')
        self.update(1, FAIL="new")
        self.assertNotIn("sync-binds", self.calls.read_text())
        self.update(0)
        self.assertTrue(self.calls.read_text().endswith("restart new\nhyprmod sync-binds\n"))

    def test_preview_uses_the_cargo_working_directory(self):
        shell = self.repo / "cae-shell"
        (shell / "Cargo.toml").touch()
        fast = shell / "custom builds/fast"
        fast.mkdir(parents=True)
        self.script(fast / "cae-shell", 'echo "$@"')
        result = subprocess.run(["bash", "cae", "preview", "extra"], cwd=self.repo, capture_output=True,
                                env=self.env | {"CARGO_TARGET_DIR": "custom builds"}, text=True, timeout=5)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--preview extra", result.stdout)

    def test_concurrent_update_does_not_touch_the_install(self):
        fd = os.open(self.repo, os.O_RDONLY)
        self.addCleanup(os.close, fd)
        fcntl.flock(fd, fcntl.LOCK_EX)
        self.assertIn("another update", self.update(1))
        self.assertEqual(self.calls.read_text(), "")

    def test_unchanged_files_need_no_replacement_or_unit_reload(self):
        self.target.write_text("new")
        self.unit.write_text(self.new_unit)
        inode = self.target.stat().st_ino
        self.update(0)
        self.assertEqual(self.target.stat().st_ino, inode)
        self.assertEqual(self.calls.read_text(), "migrated\nrestart new\n")

    def test_binary_only_recovery_preserves_relative_link(self):
        self.unit.write_text(self.new_unit)
        self.target.rename(self.bin / "previous")
        self.target.symlink_to("previous")
        self.assertIn("previous shell is running", self.update(1, FAIL="new"))
        self.assertEqual(os.readlink(self.target), "previous")
        self.assertEqual(self.target.read_text(), "old")

    def test_direct_install_still_restarts_the_running_service(self):
        script = self.repo / "cae-shell/install.sh"
        result = subprocess.run([script], cwd=self.repo, env=self.env, text=True, capture_output=True, timeout=5)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls.read_text(), "reload\nrestart new\n")

    def test_standalone_uses_the_installed_path_and_escapes_specifiers(self):
        custom = self.home / 'Apps %h \"local\" $SHELL'
        shell = self.repo / "cae-shell"
        shutil.copy(HERE / "session.sh", shell)
        self.unit.unlink()
        self.script(self.bin / "systemctl", "exit 0")
        for folder in (custom, self.home / ".local/bin"):
            env = self.env | {"XDG_BIN_HOME": str(folder)}
            subprocess.run([shell / "install.sh", "--standalone"], env=env, capture_output=True,
                           cwd=self.repo, check=True, timeout=5)
            unit = self.unit.read_text()
            if folder == custom:
                self.assertIn('ExecStart=:/usr/bin/env ' + json.dumps(str(custom / "cae-shell").replace("%", "%%")), unit)
                self.assertFalse((self.home / ".local/bin/cae-shell").exists())
            else:
                self.assertEqual(unit, (shell / "cae-shell.service").read_text())

    def test_concurrent_commit_is_not_rolled_back(self):
        self.git("switch", "-q", "--detach", "HEAD~")
        self.script(self.bin / "cargo", """
            git -C "$CAELESTIA_SHELL_DIR" -c user.name=Test -c user.email=test@localhost commit --allow-empty -qm local
        """)
        output = self.update(1, FAIL="new")
        self.assertIn("checkout changed", output)
        self.assertEqual(self.git("log", "-1", "--format=%s"), "local")
        self.assertEqual(self.target.read_text(), "old")

    def test_interrupted_migration_restores_even_if_its_child_succeeded(self):
        manifest = {"migrations": [{"run": "echo checkpoint; sleep 0.3"}]}
        (self.repo / "release.json").write_text(json.dumps(manifest))
        for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
            with self.subTest(signal=sig), subprocess.Popen(
                ["bash", "cae"], env=self.env, cwd=self.repo, text=True, start_new_session=True,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL,
            ) as update:
                for line in update.stdout:
                    if line.strip() == "checkpoint":
                        break
                self.assertEqual(self.target.read_text(), "new")
                update.send_signal(sig)
                _, errors = update.communicate(timeout=5)
                self.assertNotEqual(update.returncode, 0)
                self.assertEqual(self.target.read_text(), "old", errors)
                self.assertEqual(self.unit.read_text(), "old unit")
                self.assertFalse(list(self.bin.glob(".cae-update.*")))

    def test_relative_link_is_restored_even_when_missing_or_moved(self):
        self.target.rename(self.home / "cae-shell")
        for name in ("../cae-shell", "../absent"):
            self.target.symlink_to(name)
            (self.repo / "release.json").write_text("{")
            self.assertIn("could not read migrations", self.update(1))
            self.assertEqual(os.readlink(self.target), name)
            self.target.unlink()

    def test_external_unit_edit_is_preserved_with_backup(self):
        manifest = {"migrations": [{"run": 'echo edit > "$HOME/.config/systemd/user/cae-shell.service"'}]}
        (self.repo / "release.json").write_text(json.dumps(manifest))
        output = self.update(1, keep_backup=True, FAIL="new")
        self.assertIn("changed during the update", output)
        self.assertEqual(self.unit.read_text(), "edit\n")
        self.assertEqual(self.target.read_text(), "old")
        backup, = self.bin.glob(".cae-update.*")
        self.assertEqual((backup / self.unit.name).read_text(), "old unit")

    def test_temporary_fallback_preserves_current_login_files(self):
        qml = self.home / ".config/quickshell/caelestia/shell.qml"
        qml.parent.mkdir(parents=True)
        qml.touch()
        current = self.home / ".config/hypr/hyprland/execs.lua"
        current.parent.mkdir(parents=True)
        current.write_text("custom")
        current.with_suffix(".lua.before-cae").write_text("stale")
        self.script(self.bin / "qs", "exit 0")
        self.script(self.bin / "setsid", """
            logs="$XDG_RUNTIME_DIR/quickshell/by-id/1"
            mkdir -p "$logs"
            echo "Configuration Loaded" > "$logs/log.log"
        """)
        output = self.update(1, FAIL="always", FAILED="1")
        self.assertIn("Quickshell is running for this session", output)
        self.assertNotIn("unexpected", output + self.calls.read_text())
        self.assertEqual(current.read_text(), "custom")
