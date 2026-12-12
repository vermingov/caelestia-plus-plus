"""Offline regression checks. Run with python3 -B system/test_services.py."""

from io import StringIO
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from redguard import redguardd
from redwall import redwalld


class Services(unittest.TestCase):
    def test_foreign_packages_are_queried_once_in_repository_order(self):
        script = Path(__file__).parent / "repair/foreign.sh"
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "awk").symlink_to("/usr/bin/awk")
            tool = root / "pacman"
            tool.write_text("""#!/bin/sh
echo "$*" >> "$HOME/calls"
case "$1" in
    -Qmq) printf '%s\\n' sample cae-debug caelestia++-shell gone last ;;
    -Si) printf 'Repository : first\\nName : sample\\nRepository : second\\nName : sample\\nName : last\\n'; exit 1 ;;
esac
""")
            tool.chmod(0o700)
            env = {"HOME": tmp, "PATH": tmp}
            query = ["-Qmq", "-Si -- sample gone last"]
            for mode in ("--probe", "--switch"):
                (root / "calls").write_text("")
                result = subprocess.check_output(["/bin/bash", script, mode], env=env, text=True)
                calls = (root / "calls").read_text().splitlines()
                if mode == "--probe":
                    self.assertEqual(result, "foreignrepo|2|sample(first) last(second) \n")
                    self.assertEqual(calls, query)
                else:
                    self.assertEqual(calls, query + ["-S --noconfirm -- sample last"])

    def test_stdio(self):
        check = redguardd._stdio_on_network_socket
        with patch("os.readlink", side_effect=["/dev/null", "pipe:[3]", OSError()]), \
                patch.object(Path, "open") as read_table:
            self.assertFalse(check(123))
            read_table.assert_not_called()

        row = "header\n0: addr peer state tx timer retries uid timeout 42\n"
        with patch("os.readlink", side_effect=["socket:[9]", "pipe:[3]", "socket:[42]"]), \
                patch.object(Path, "open", side_effect=[StringIO(), OSError(), StringIO(row)]) as read_table:
            self.assertTrue(check(123))
            self.assertEqual(read_table.call_count, 3)

    def test_local_ports(self):
        row = "header\nbad row\n0: 0100007F:1F90 peer st tx timer retries uid timeout 42\n"
        with patch.object(Path, "open", side_effect=[OSError(), StringIO(row)]):
            self.assertEqual(redwalld._inode_by_local_port("tcp", 8080), 42)
        for version, offset, proto, name in [(0x46, 24, 6, "tcp"), (0x60, 40, 17, "udp")]:
            packet = bytearray(offset)
            packet[0] = version
            packet[9 if name == "tcp" else 6] = proto
            self.assertIsNone(redwalld.parse_packet(packet))
            packet.extend(bytes.fromhex("1f90 0050 deadbeef"))
            parsed = redwalld.parse_packet(packet)
            self.assertEqual((parsed[0], parsed[2], parsed[4]), (name, 8080, 80))

    @staticmethod
    def migrate(manifest):
        cae = Path(__file__).resolve().parents[1] / "cae"
        with TemporaryDirectory(prefix="cae fixture ") as tmp:
            root = Path(tmp)
            (root / ".git").mkdir()
            (root / "release.json").write_text(manifest)
            return subprocess.run(
                ["bash", cae, "migrate"], text=True, stdin=subprocess.DEVNULL, capture_output=True,
                env={"HOME": tmp, "CAELESTIA_SHELL_DIR": tmp, "PATH": os.defpath},
            )

    def test_migrations(self):
        result = self.migrate(json.dumps({"migrations": [
            {"name": "skip", "done": "true", "run": "echo unwanted"},
            {"name": "empty"},
            {"name": "go", "says": "first\nsecond", "done": "false",
             "run": "echo 'hello world'\necho again", "after": "finished"},
            {"name": "last", "run": "printf '<%s>' 'with spaces' 'a*b'"},
        ]}))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("skip already done", result.stdout)
        self.assertNotIn("unwanted", result.stdout)
        self.assertNotIn("empty", result.stdout)
        self.assertIn("first\n     second", result.stdout)
        self.assertIn("hello world\nagain", result.stdout)
        self.assertIn("finished", result.stdout)
        self.assertIn("<with spaces><a*b>", result.stdout)
        self.assertEqual(self.migrate("{}").returncode, 0)

    def test_invalid_migrations_fail_before_any_step_runs(self):
        first = {"run": "echo unexpected"}
        for manifest in ('{"migrations":[', '{"migrations":{}}',
                         json.dumps({"migrations": [first, None]}),
                         json.dumps({"migrations": [first, {"name": "bad\0name"}]})):
            with self.subTest(manifest=manifest):
                result = self.migrate(manifest)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("could not read migrations", result.stderr)
                self.assertNotIn("unexpected", result.stdout)


class InstallTargets(unittest.TestCase):
    """Build scripts with a private PATH and synthetic release artifacts."""

    def check_build(self, script, names, override):
        with TemporaryDirectory(prefix="cae build ") as tmp:
            root = Path(tmp)
            commands = root / "commands"
            commands.mkdir()
            for name in ("dirname", "env", "install", "mkdir", "mv"):
                (commands / name).symlink_to("/usr/bin/" + name)

            def stub(path, body):
                path.write_text("#!/bin/bash\nset -eu\n" + body)
                path.chmod(0o755)

            for name in ("npm", "pkg-config", "caelestia"):
                stub(commands / name, "exit 0")
            stub(commands / "runuser", '[[ "$1 $2 $3" == "-u builder --" ]] || exit 1; shift 3; exec "$@"')
            stub(commands / "cargo", """
                out=${CARGO_TARGET_DIR:-}
                while (( $# )); do
                    case $1 in
                        --target-dir) shift; out=$1 ;;
                        --offline) exit 1 ;; # exercise the retry
                    esac
                    shift
                done
                [[ "$out" -ef "$EXPECTED" ]] || exit 1
                for name in $BINARIES; do echo fresh > "$out/release/$name"; done
            """)

            source = (Path(__file__).resolve().parents[1] / script).read_text()
            if script == "bar/install.sh":
                # Never run the process cleanup at the end of the bar install.
                self.assertIn("\nstop_running\n", source)
                source = source.split("\nstop_running\n")[0]
            copy = root / script
            copy.parent.mkdir(parents=True)
            copy.write_text(source)
            daemon = script == "system/rust/build.sh"
            workspace = copy.parent / "src-tauri" if script == "bar/install.sh" else copy.parent
            default = workspace / "target"
            env = {
                "HOME": tmp, "PATH": str(commands), "XDG_BIN_HOME": str(root / "bin"),
                "XDG_RUNTIME_DIR": tmp, "CAE_CAN_MIGRATE": "1", "SUDO_USER": "builder",
                "BINARIES": " ".join(names),
            }
            if script == "cli/install.sh":
                # cae prepends the install destination, including on upgrade.
                env.update(PATH=f"{root / 'bin'}:{commands}", CAELESTIA_PYTHON_CLI="caelestia")
            expected = default
            if override:
                env["CARGO_TARGET_DIR"] = str(root / "custom") if override == "absolute" else "my cache"
                expected = (workspace if daemon else root) / env["CARGO_TARGET_DIR"]
            env["EXPECTED"] = str(expected)
            for directory in {default, expected}:
                (directory / "release").mkdir(parents=True)
                for name in names:
                    stub(directory / "release" / name, "stale")

            # Exercise the CLI upgrade with the first installation still on PATH.
            for _ in range(2 if script == "cli/install.sh" else 1):
                result = subprocess.run(["/bin/bash", copy, names[0]], cwd=root, env=env,
                                        capture_output=True, text=True, timeout=5)
                self.assertEqual(result.returncode, 0, result.stderr)
                if script == "cli/install.sh":
                    self.assertIn(f"falls back to: {commands / 'caelestia'}", result.stdout)
            for name in names:
                binary = expected / "release" / name if daemon else root / "bin" / name
                if daemon:
                    self.assertEqual(result.stdout.strip(), str(binary))
                self.assertEqual(binary.read_text().strip(), "fresh")

    def test_artifacts_match_the_cargo_output_directory(self):
        for script, names in [
            ("bar/install.sh", ["caelestia-bar", "caelestia-launcher"]),
            ("cli/install.sh", ["caelestia"]),
            ("tools/install.sh", ["caelestia-tools"]),
            ("system/rust/build.sh", ["redwalld"]),
            ("system/rust/build.sh", ["redguardd"]),
        ]:
            for override in (None, "absolute", "relative"):
                with self.subTest(script=script, names=names, override=override):
                    self.check_build(script, names, override)


if __name__ == "__main__":
    unittest.main()
