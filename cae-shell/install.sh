#!/usr/bin/env bash
# Build and install cae: the shell that draws the bar, its popouts, the
# launcher and the notifications, in one process with no web engine in it.
#
# No root: the binary goes in ~/.local/bin. Quickshell runs it in place of the
# Tauri bar wherever it is installed, and goes back to that bar (or to its own
# QML one) where it is not.
#
# Usage: ./install.sh              install (builds first)
#        ./install.sh --standalone install, and have the graphical session
#                                  start it instead of Quickshell
#        ./install.sh --uninstall  remove
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
bindir="${XDG_BIN_HOME:-$HOME/.local/bin}"
target="$bindir/cae-shell"
# The bar this one takes over from. Left installed, and left running: it is
# what Quickshell falls back to where cae is not installed, and which of the
# two Quickshell runs is decided when Quickshell starts.
old_bar="$bindir/caelestia-bar"

# Says that the installed bar is one that serves notifications. Quickshell's
# own server only stands down for a bar that has said so.
state="${XDG_STATE_HOME:-$HOME/.local/state}/caelestia"
serves_notifs="$state/bar-serves-notifs"
# The same for the other pieces this draws, a file each: while one says so,
# Quickshell's own stays down and its keys are passed along to this one.
pieces=(dashboard session osd background utilities idle picker guard security features lock battery scan egg cinema)

was_running=false
# The updater restarts once, after migrations. Keep the files it might
# need back until it has verified a bar owned by the new process.
backup=
if [[ ${1:-} == --defer-restart ]]; then
    backup=${2:?missing rollback directory}
    [[ -d $backup ]] || exit 1
fi

save_previous() {
    [[ -n $backup && ( -f $1 || -L $1 ) ]] || return 0
    # A hard link costs no copy of the running executable. The unit may
    # live on another filesystem. Never publish an incomplete copy.
    ln -P -- "$1" "$backup/" 2>/dev/null && return 0
    cp -a -- "$1" "$backup/copy" && mv -T "$backup/copy" "$backup/${1##*/}"
}

# Ends a running cae, so that the one Quickshell starts in its place is the
# one just installed. Quickshell starts whatever exits again.
#
# By executable rather than by name, and knowing a replaced one by its
# "(deleted)": a running shell keeps the file it was started from. Never the
# Tauri bar: a Quickshell that is running that one would only start it again,
# and the screen would have blinked for nothing.
stop_running() {
    # Once the session is cae's own, systemd owns the process: killing it
    # from outside is a race against `Restart=`, and losing that race is a
    # desktop with nothing on it. Ask systemd instead — it stops the old one
    # and starts the new one, in that order, with no gap to fall into.
    if systemctl --user is-active --quiet cae-shell.service 2>/dev/null; then
        was_running=true
        systemctl --user restart cae-shell.service
        return
    fi
    local pid exe
    for pid in /proc/[0-9]*; do
        pid=${pid#/proc/}
        exe=$(readlink "/proc/$pid/exe" 2>/dev/null) || continue
        # Prefix matches inform the handover hint only. Stop exact paths below.
        [[ "$exe" == "$target"* ]] && was_running=true
        case "$exe" in
            "$target"|"$target (deleted)") kill "$pid" 2>/dev/null || true ;;
        esac
    done
}

units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
service="$units/cae-shell.service"

# Login may not inherit the installer's PATH or XDG_BIN_HOME. Keep the
# standard unit portable and render only a custom destination.
install_unit() {
    local source="$here/cae-shell.service"
    if [[ $bindir != "$HOME/.local/bin" ]]; then
        if [[ -n $backup ]]; then
            rendered="$backup/next.service"
        else
            rendered=$(mktemp)
            trap 'rm -f -- "$rendered"' EXIT
        fi
        python3 - "$source" "$target" > "$rendered" <<'PY'
import json, os, sys
from pathlib import Path

# env takes the path as an argument, where systemd permits quotes and
# backslashes. Disable variable substitution and quote literal specifiers.
exe = json.dumps(os.path.abspath(sys.argv[2]).replace("%", "%%"), ensure_ascii=False)
unit = Path(sys.argv[1]).read_text()
sys.stdout.write(unit.replace("ExecStart=%h/.local/bin/cae-shell", f"ExecStart=:/usr/bin/env {exe}"))
PY
        source=$rendered
    fi
    cmp -s "$source" "$service" && return 0
    mkdir -p "$units"
    save_previous "$service"
    install -m644 "$source" "$service"
    systemctl --user daemon-reload
}

# Starts cae with the graphical session, which is what takes Quickshell's
# last job away. Only ever on request: while Quickshell is the one starting
# it, a second one would find the lock taken and exit.
stand_alone() {
    # What the session runs to start it. On PATH rather than called from the
    # checkout, so that moving the checkout does not leave a line in
    # execs.lua pointing at nothing.
    install -m755 "$here/session.sh" "$bindir/cae-session"
    systemctl --user enable cae-shell.service
    echo
    echo "cae will start with the graphical session."
    if ! systemctl --user is-active --quiet graphical-session.target; then
        echo
        echo "  This session does not activate graphical-session.target — nothing"
        echo "  here speaks systemd, so the unit would never be pulled in. The line"
        echo "  standalone.py puts in execs.lua (cae-session) starts it instead, and"
        echo "  hands systemd the Wayland display it would otherwise not know."
    fi
}

if [[ ${1:-} == --uninstall ]]; then
    rm -f "$target"
    for piece in "${pieces[@]}"; do rm -f "$state/bar-serves-$piece"; done
    if [[ -f $service ]]; then
        systemctl --user disable --now cae-shell.service 2>/dev/null || true
        rm -f "$service"
        systemctl --user daemon-reload
    fi
    # The unit is gone by now, so this stops whatever is left by hand.
    stop_running
    echo "Removed $target"
    if [[ -x $old_bar ]]; then
        echo "The Tauri bar is back in charge, once the shell has been restarted: cae restart"
    else
        rm -f "$serves_notifs"
        echo "The shell's own bar, launcher and notifications are back in charge, once it has been restarted: cae restart"
    fi
    exit 0
fi

command -v cargo >/dev/null || { echo "cargo not found: install rust first" >&2; exit 1; }

# The copy of GPUI with the lock screen's window kind in it. A no-op once it
# is there.
"$here/vendor.sh"

echo ">> Building cae-shell"
target_dir=${CARGO_TARGET_DIR:-$here/target}
cargo build --release --manifest-path "$here/Cargo.toml" --bin cae-shell --target-dir "$target_dir"
built="$target_dir/release/cae-shell"

# An installed unit follows the checkout, so that an update carries what
# changed in how the shell is run, and before the restart that would use it.
if [[ -f $service || ${1:-} == --standalone ]]; then
    install_unit
fi

# Nothing to do, and so nothing to restart: a build that changed nothing is
# what most runs of this are.
if [[ -x $target ]] && cmp -s "$built" "$target"; then
    echo "cae-shell is already current"
    [[ ${1:-} == --standalone ]] && stand_alone
    exit 0
fi

mkdir -p "$bindir" "$state"
new=${backup:-$bindir}/cae-shell.new
install -m755 "$built" "$new"
save_previous "$target"
mv -fT "$new" "$target"
: > "$serves_notifs"
for piece in "${pieces[@]}"; do : > "$state/bar-serves-$piece"; done

[[ -z $backup ]] || exit 0

# Stopped only once the new binary is where the old one was. Quickshell starts
# the bar again six tenths of a second after it exits, and one stopped first
# would be started again from the file that was about to be replaced.
stop_running

if [[ ${1:-} == --standalone ]]; then
    stand_alone
fi

echo
echo "Installed $target"
if systemctl --user is-active --quiet cae-shell.service 2>/dev/null; then
    echo "  (restarted through cae-shell.service)"
elif ! pgrep -x qs >/dev/null 2>&1; then
    echo "  (the shell is not running: it will start cae when it does)"
elif ! $was_running; then
    # Which bar Quickshell runs is decided when it starts, and the one that
    # is running decided before this was installed.
    echo "  the running shell is still on its old bar: cae restart hands over"
fi
echo "  undo: $here/install.sh --uninstall"
