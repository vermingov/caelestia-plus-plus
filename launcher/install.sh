#!/usr/bin/env bash
# Remove an old standalone launcher with ./install.sh --uninstall.
set -euo pipefail

# The launcher moved into the bar.
#
# Its sources are still here, and still build, but installing them puts a
# second process on the socket the bar's launcher listens on — so this refuses
# rather than leaving two launchers racing for every keypress. Build and
# install from ../bar instead, which ships both binaries.
if [[ ${1:-} != --uninstall ]]; then
    echo "The launcher now runs inside caelestia-bar." >&2
    echo "Install it with:  ../bar/install.sh" >&2
    exit 1
fi

target="${XDG_BIN_HOME:-$HOME/.local/bin}/caelestia-launcher"
for pid in /proc/[0-9]*; do
    pid=${pid#/proc/}
    exe=$(readlink "/proc/$pid/exe" 2>/dev/null) || continue
    case "$exe" in "$target"|"$target (deleted)") kill "$pid" 2>/dev/null ;; esac
done
rm -f "$target"
echo "Removed $target"
