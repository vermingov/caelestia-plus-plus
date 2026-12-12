#!/usr/bin/env bash
# Put the fast CLI in front of the Python one.
#
# No root: ~/.local/bin comes before /usr/bin on PATH, so a binary there is
# what every keybind and every `Quickshell.execDetached(["caelestia", …])`
# finds. The packaged Python CLI stays exactly where it is, and this binary
# hands it everything it does not implement itself.
#
# Usage: ./install.sh            install (builds first)
#        ./install.sh --uninstall   remove, leaving the Python CLI in charge
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
target="${XDG_BIN_HOME:-$HOME/.local/bin}/caelestia"

if [[ ${1:-} == --uninstall ]]; then
    rm -f "$target"
    hash -r 2>/dev/null || true
    echo "Removed $target — $(command -v caelestia || echo 'no caelestia on PATH') is in charge again."
    exit 0
fi

command -v cargo >/dev/null || { echo "cargo not found: install rust first" >&2; exit 1; }

# cae puts the install directory first. Like hand_over, skip this binary
# during PATH lookup so upgrades still find the packaged CLI behind it.
python_cli=
while IFS= read -r candidate; do
    if [[ -x $candidate && -f $candidate && ! $candidate -ef $target ]]; then
        python_cli=$candidate
        break
    fi
done < <(type -aP -- "${CAELESTIA_PYTHON_CLI-/usr/bin/caelestia}")
if [[ -z $python_cli ]]; then
    echo "!! install caelestia-cli or point CAELESTIA_PYTHON_CLI at its executable" >&2
    exit 1
fi

echo ">> Building"
target_dir=${CARGO_TARGET_DIR:-$here/target}
cargo build --release --manifest-path "$here/Cargo.toml" --target-dir "$target_dir"

install -CDm755 "$target_dir/release/caelestia" "$target"

echo
echo "Installed $target"
echo "  falls back to: $python_cli"
echo "  undo with:     $here/install.sh --uninstall"

# A release can only reach a machine whose `cae` predates migrations through
# something it runs out of the new checkout, and this is one of the few: the
# updater builds the CLI from whatever it has just pulled. If that updater
# cannot offer migrations, it is about to finish and report the machine up to
# date while leaving the desktop on Quickshell, so say so where it will be
# seen — its own output is thrown away.
if [[ -z ${CAE_CAN_MIGRATE:-} ]] && command -v notify-send >/dev/null; then
    root=$(cd "$here/.." && pwd)
    if python3 - "$root" 2>/dev/null <<'PENDING'
import json, subprocess, sys, os
root = sys.argv[1]
steps = json.load(open(f"{root}/release.json")).get("migrations", [])
env = {**os.environ, "SHELL_DIR": root}
# Pending means at least one step whose own test says it is not done yet.
sys.exit(0 if any(
    step.get("done") and subprocess.run(["bash", "-c", step["done"]], env=env,
                                        capture_output=True).returncode != 0
    for step in steps) else 1)
PENDING
    then
        notify-send -u critical -a Caelestia++ "Caelestia++ has one step left" \
            "This release moves the desktop off Quickshell. Run 'cae' once more to finish it." || true
    fi
fi
