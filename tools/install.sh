#!/usr/bin/env bash
# Install the shell's helper binary.
#
# No root: ~/.local/bin is on PATH, and the shell looks for the binary there.
# Native Settings uses these helpers for compositor and shortcut edits.
#
# Usage: ./install.sh            install (builds first)
#        ./install.sh --uninstall   remove the helper
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
target="${XDG_BIN_HOME:-$HOME/.local/bin}/caelestia-tools"

if [[ ${1:-} == --uninstall ]]; then
    rm -f "$target"
    echo "Removed $target. Some Settings actions require this helper."
    exit 0
fi

command -v cargo >/dev/null || { echo "cargo not found: install rust first" >&2; exit 1; }

echo ">> Building"
target_dir=${CARGO_TARGET_DIR:-$here/target}
cargo build --release --manifest-path "$here/Cargo.toml" --target-dir "$target_dir"
install -CDm755 "$target_dir/release/caelestia-tools" "$target"

echo "Installed $target"
echo "  undo with: $here/install.sh --uninstall"
