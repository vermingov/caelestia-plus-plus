#!/usr/bin/env python3
"""Point the session at cae, or put it back the way it was.

The shell is cae's; what is still Quickshell's is the session that starts it
and the keys that reach it. Both are two files of the user's own Lua, so this
changes them by exact lines and refuses anything it does not recognise —
there is no pattern here loose enough to eat a line it was not meant to.

    standalone.py            say what would change, change nothing
    standalone.py --apply    change it, keeping a copy of each file first
    standalone.py --now      hand the running session over as well
    standalone.py --undo     put the copies back

`--apply` takes effect at the next login, which is on purpose: it is meant to
be read before it is lived in. `--now` does not wait — it stops the running
Quickshell and starts the unit in its place, and puts Quickshell back by
itself if cae does not come up.
"""

import argparse
import json
import os
import shlex
import shutil
import subprocess
import sys
import time
from pathlib import Path

from bar_ready import UNIT, drawing_pid

HERE = Path(__file__).resolve().parent

HYPR = Path.home() / ".config/hypr/hyprland"
KEPT = ".before-cae"

# Where our own binaries are installed. A keybind is run by the compositor,
# which was started by a display manager and inherited a PATH from a login
# shell that never read anybody's profile — so ~/.local/bin is routinely not
# on it, and a keybind saying `cae-shell launcher` does nothing at all, with
# nowhere for it to say so. The Quickshell globals these replace went over an
# IPC socket and never needed a PATH, which is why nothing warned of it.
BIN = Path(os.environ.get("XDG_BIN_HOME") or Path.home() / ".local/bin")


def spell(command, installing=False):
    """A command written so that any PATH can run it.

    Ours by absolute path; a packaged one — `caelestia` — left alone, since
    it lives where every PATH looks and hard-coding /usr/bin would break a
    machine that has it somewhere else.
    """
    name, _, rest = command.partition(" ")
    ours = BIN / name
    # The migration plans its edits before install.sh --standalone supplies
    # these two executables. The optional CLI can still be system-wide.
    if not (installing and name in (STARTS_NAME, "cae-shell")) and not ours.is_file():
        return command
    # Lua parses the double-quoted string first, the shell parses its
    # contents second. A custom bin directory can contain spaces or quotes.
    command = f"{shlex.quote(str(ours.absolute()))} {rest}".rstrip()
    return json.dumps(command, ensure_ascii=False)[1:-1]


# Each Quickshell global, and the command that reaches cae instead.
VERBS = json.loads((HERE.parent / "shared/shell-actions.json").read_text())

# The line that starts Quickshell. It is commented out rather than repointed:
# `cae-shell.service` is what starts cae, so that the shell has one owner,
# comes back if it falls over, and has a log of its own.
# Each line the session no longer wants, and why it is commented out.
STOPPED = [
    ('hl.exec_cmd("caelestia shell -d")', "cae starts from cae-shell.service now"),
    # cae answers `caelestia-launcher.sock` itself, so the Tauri launcher
    # starts, finds the socket taken and exits. A resident web view for
    # nothing.
    ('hl.exec_cmd("caelestia-launcher")', "cae draws the launcher now"),
]


# What the session runs in Quickshell's place. Only execs.lua gets it, and
# only if it has the line this replaces.
QUICKSHELL_EXEC = 'hl.exec_cmd("caelestia shell -d")'
STARTS_NAME = "cae-session"


# What cae's surfaces want from the compositor: blur behind the ones drawn as
# glass, and how each comes and goes. Hyprland keeps these in the user's own
# `rules.lua`, and nothing but this puts them there — a machine that came from
# the QML shell has that shell's rules and none of these, so the launcher and
# the panels came up as flat colour with no blur behind them and the bar
# appeared without sliding.
#
# Matched by the namespace, so a rule somebody has written themselves is left
# exactly as it is.
LAYER_RULES = [
    ("caelestia-launcher",
     'hl.layer_rule({ match = { namespace = "caelestia-launcher" }, animation = "popin 90%", blur = true, ignore_alpha = 0.6 })'),
    ("caelestia-panel",
     'hl.layer_rule({ match = { namespace = "caelestia-panel" }, blur = true, ignore_alpha = 0.6, animation = "fade" })'),
    ("caelestia-bar",
     'hl.layer_rule({ match = { namespace = "caelestia-bar" }, animation = "slide top" })'),
    # Blurred like the quick menu, because it is the same glass, but never
    # faded: it opens itself, and a compositor fade over the top of that
    # dissolves it in rather than letting it grow.
    ("caelestia-drawer",
     'hl.layer_rule({ match = { namespace = "caelestia-drawer" }, blur = true, ignore_alpha = 0.6, no_anim = true })'),
    ("caelestia-(features-menu",
     'hl.layer_rule({ match = { namespace = "caelestia-(features-menu|firewall-(panel|prompt)|security-center|protection-prompt|setup-prompt)" }, animation = "fade" })'),
]


def changed(text, name="", *, installing=False):
    """The file as it would be, and what was done to it, line by line."""
    out, notes = [], []
    started = spell(STARTS_NAME, installing)
    for number, line in enumerate(text.splitlines(keepends=True), 1):
        was = line
        for starts, why in STOPPED:
            if starts in line and not line.lstrip().startswith("--"):
                line = line.replace(starts, f"-- {why}: {starts}")
        for verb, command in VERBS.items():
            shortcut = f'hl.dsp.global("caelestia:{verb}")'
            if shortcut in line:
                line = line.replace(shortcut, f'hl.dsp.exec_cmd("{spell(command, installing)}")')
            # An earlier version wrote these by bare name, which the
            # compositor's PATH cannot find. Same keybind, spelled so it runs.
            elif f'"{command}"' in line:
                line = line.replace(f'"{command}"', f'"{spell(command, installing)}"')
        # The same for the line that starts the shell, which an earlier
        # version also wrote by bare name — and which, unlike a keybind,
        # fails at login where nobody is watching at all.
        if started != STARTS_NAME and f'"{STARTS_NAME}"' in line:
            line = line.replace(f'"{STARTS_NAME}"', f'"{started}"')
        if line != was:
            notes.append((number, was.rstrip(), line.rstrip()))
        out.append(line)

    # The compositor's own rules for cae's surfaces, appended rather than
    # matched into place: they are new lines, not changes to existing ones.
    if name == "rules.lua":
        missing = [rule for match, rule in LAYER_RULES if match not in text]
        if missing:
            if out and not out[-1].endswith("\n"):
                out[-1] += "\n"
            out.append("\n-- cae's own surfaces: blur behind the glass ones, and how each\n")
            out.append("-- comes and goes.\n")
            notes.append((len(out), "", "-- cae's own surfaces"))
            for rule in missing:
                out.append(f"{rule}\n")
                notes.append((len(out), "", rule))
        return "".join(out), notes

    # Stopping Quickshell is only half of it: something has to start cae. A
    # session run by uwsm activates graphical-session.target and the unit is
    # pulled in by it, but a Hyprland started from a display manager
    # activates nothing, and the unit sits enabled and never runs. This line
    # covers both, and goes in whether or not the Quickshell line above has
    # already been commented out — a machine left half moved by an earlier
    # version has nothing else to add it.
    at = next((i for i, line in enumerate(out) if QUICKSHELL_EXEC in line), None)
    starts = f'hl.exec_cmd("{started}")'
    if at is not None and not any(STARTS_NAME in line for line in out):
        indent = out[at][: len(out[at]) - len(out[at].lstrip())]
        if not out[at].endswith("\n"):
            out[at] += "\n"
        added = f"{indent}{starts}\n"
        out.insert(at + 1, added)
        notes.append((at + 2, "", added.rstrip()))

    return "".join(out), notes


def files():
    for name in ("execs.lua", "keybinds.lua", "rules.lua"):
        path = HYPR / name
        if not path.is_file():
            sys.exit(f"standalone: {path} is not there")
        yield path


def sync_custom_keys():
    # These are generated separately from the stock keybinds. Only the
    # helper can tell if the generated Lua still matches the user's JSON.
    helper = BIN / "caelestia-tools"
    if not helper.is_file() or not (Path.home() / ".config/caelestia/hyprmod-overrides.lua").is_file():
        return
    try:
        subprocess.run([helper, "hyprmod", "sync-binds"], check=True)
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"standalone: could not refresh custom shortcuts ({error})", file=sys.stderr)


QUICKSHELL = "qs -c caelestia -n -d"


def unit_enabled():
    """Whether systemd will start cae with the session.

    Asked separately from the files, because the two halves can come apart:
    a session that no longer starts Quickshell and no unit to start cae in
    its place is a desktop with nothing on it, and that is exactly the state
    worth noticing rather than calling finished.
    """
    done = subprocess.run(["systemctl", "--user", "is-enabled", UNIT], capture_output=True, check=False)
    return done.returncode == 0


def hand_over():
    """Stops Quickshell and starts the unit in its place, here and now.

    The two cannot overlap: cae is one process per session, and the one
    Quickshell started holds the lock until it goes. If the unit does not
    put a bar on the screen within a few seconds, Quickshell is started
    again — a desktop with nothing on it is not a thing to leave somebody.
    """
    found = subprocess.run(["pgrep", "-xf", QUICKSHELL], capture_output=True, text=True, check=False)
    for pid in found.stdout.split():
        subprocess.run(["kill", pid], check=False)
    for _ in range(40):
        if subprocess.run(["pgrep", "-x", "qs"], capture_output=True, check=False).returncode != 0:
            break
        time.sleep(0.25)

    started = subprocess.run(["systemctl", "--user", "start", UNIT], check=False)
    if started.returncode == 0 and drawing_pid(wait=True):
        print("\ncae is drawing the desktop. Quickshell is not running.")
        return

    subprocess.run(["systemctl", "--user", "stop", UNIT], check=False)
    if quickshell_to_fall_back_on():
        print("\ncae did not come up — putting Quickshell back.")
        subprocess.Popen(["setsid", "-f", "caelestia", "shell", "-d"])
        sys.exit("standalone: look at `journalctl --user -u cae-shell` before trying again")
    sys.exit("standalone: cae did not come up, and there is no Quickshell left to put back —\n"
             "           the QML went when cae replaced it. Look at\n"
             "           `journalctl --user -u cae-shell`; `cae revert` puts the machine\n"
             "           back on upstream caelestia, which brings its own shell.")


def quickshell_to_fall_back_on():
    """Whether there is still a Quickshell shell to put the session back to.

    There used to always be one: the QML lived in this checkout, so falling
    back was a matter of starting it. cae replaced all of it and the QML left
    the repository, so the only copy that can still answer `qs -c caelestia`
    is a packaged one, and most machines that have come this far no longer
    have that either.

    Worth asking before promising to put anything back. A fallback to
    something that is not there is worse than none, because it is believed.
    """
    if not shutil.which("qs"):
        return False
    config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    return any((where / "quickshell/caelestia/shell.qml").is_file()
               for where in (config, Path("/etc/xdg")))


def can_start_quickshell(execs):
    """Only fall back automatically to a login that can start Quickshell."""
    try:
        if not any(line.strip() == QUICKSHELL_EXEC for line in execs.read_text().splitlines()):
            return False
        if not shutil.which("caelestia") or not quickshell_to_fall_back_on():
            return False
        return subprocess.run(["qs", "--version"], capture_output=True, timeout=20).returncode == 0
    except (OSError, UnicodeError, subprocess.TimeoutExpired):
        return False


def put_back(automatic=False):
    """Restores the kept copies and disables the unit. Returns how many.

    The unit goes too, or the next session would start cae twice: once from
    systemd and once from the line just put back.
    """
    # Check every required path before consuming even the first backup.
    copies = {path: path.with_suffix(path.suffix + KEPT) for path in files()}
    if automatic:
        # A previous migration's copies may predate the user's edits.
        for path, kept in copies.items():
            if kept.is_symlink() or path.is_symlink() or (kept.exists() and not kept.is_file()):
                return 0
            if not kept.exists():
                continue
            try:
                original = kept.read_bytes().decode()
                if path.read_bytes() != changed(original, path.name)[0].encode():
                    return 0
            except (OSError, UnicodeError):
                return 0
        if not can_start_quickshell(copies[HYPR / "execs.lua"]):
            return 0

    restored = 0
    for path, kept in copies.items():
        if not kept.is_file():
            print(f"{path.name}: no copy kept, left alone")
            continue
        shutil.move(kept, path)
        print(f"{path.name}: put back")
        restored += 1
    subprocess.run(["systemctl", "--user", "disable", UNIT], capture_output=True, check=False)
    sync_custom_keys()
    print(f"{UNIT}: disabled")
    if not quickshell_to_fall_back_on():
        print("\nThe files are back as they were, but there is no Quickshell left for them")
        print("to start: the QML went when cae replaced it. `cae revert` puts the machine")
        print("back on upstream caelestia, which brings its own shell.")
    return restored


def preflight(planned):
    backups = []
    for path, _ in planned:
        if not os.access(path, os.W_OK):
            raise OSError(f"cannot write {path}")
        kept = path.with_suffix(path.suffix + KEPT)
        if kept.is_symlink() or (kept.exists() and not kept.is_file()):
            raise OSError(f"cannot keep a backup at {kept}")
        if not kept.exists():
            if not os.access(kept.parent, os.W_OK):
                raise OSError(f"cannot write to {kept.parent}")
            backups.append((path, kept))
    return backups


def main():
    asked = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    asked.add_argument("--apply", action="store_true", help="make the changes")
    asked.add_argument("--now", action="store_true", help="and hand the running session over")
    asked.add_argument("--undo", action="store_true", help="put the kept copies back")
    args = asked.parse_args()
    args.apply = args.apply or args.now

    if args.undo:
        put_back()
        print("\nReload Hyprland, or log in again, for it to take.")
        return

    if args.now and not shutil.which("hyprctl"):
        sys.exit("standalone: --now needs hyprctl to verify the running bar. The session was left alone.")

    # Worked out and shown before anything is written. What the session is
    # told to start has to be installed first — see below — so this pass only
    # reads.
    before = {path: path.read_bytes() for path in files()}
    planned, total = [], 0
    for path, original in before.items():
        after, notes = changed(original.decode(), path.name, installing=True)
        total += len(notes)
        print(f"\n{path.name}: {len(notes)} lines")
        for number, was, now in notes:
            if was:
                print(f"  {number:>4}  - {was.strip()}")
                print(f"        + {now.strip()}")
            else:
                print(f"  {number:>4}  + {now.strip()}")
        if notes:
            planned.append((path, after.encode()))

    # Switched-over files with no unit to start anything is the state an
    # earlier version could leave behind, and it is the one that costs a
    # login. Only an unchanged migration with a working fallback can safely
    # be undone automatically.
    enabled = unit_enabled() if not total or args.apply else False
    half_done = not total and not enabled
    if half_done:
        print(f"\nThe files are switched over but {UNIT} is not enabled — half done.")
        print("A desktop in this state comes up empty at the next login.")
        if not args.apply:
            print("`--apply` tries to finish installing the unit.")
            return
        total = -1  # nothing in the files to change, but the unit still wants installing

    if not total:
        print("\nNothing left to change: the session already points at cae.")
        if args.apply:
            sync_custom_keys()
        if args.now:
            hand_over()
        return
    if not args.apply:
        print(f"\n{total} lines would change, and cae-shell.service would be installed")
        print("and enabled. Nothing has been. `--apply` does it.")
        return

    # The unit and the commented-out line have to move together: either on
    # its own is a session with no shell in it, or two. So the unit goes
    # first and the files are only written once it is there — a shell that
    # will not build used to leave the session told not to start Quickshell
    # and nothing put in its place, which is a desktop that comes up empty at
    # the next login and says nothing about why.
    try:
        preflight(planned)
    except OSError as trouble:
        sys.exit(f"standalone: {trouble}. The session was left alone.")

    print("\ncae-shell.service:")
    started = subprocess.run(["bash", str(HERE / "install.sh"), "--standalone"], check=False)
    if started.returncode != 0:
        if not half_done:
            sys.exit("standalone: the unit could not be installed, so the session was left alone.\n"
                     "           Nothing needs putting back. Fix the build and run this again.")
        restored = put_back(automatic=True)
        if not restored:
            sys.exit("standalone: the unit could not be installed. No safe automatic rollback was available.\n"
                     "           Login files were left alone. Fix the build and run this again.")
        sys.exit(f"standalone: the unit could not be installed, and the session was already\n"
                 f"           half moved. Quickshell starts it again ({restored} file(s) put back).\n"
                 f"           Fix the build and run this again.")

    written = []
    try:
        # Building can take minutes. Recheck the whole plan before writing.
        backups = preflight(planned)
        for path, original in before.items():
            if path.read_bytes() != original:
                raise OSError(f"{path} changed during installation")
        for path, kept in backups:
            shutil.copy2(path, kept)
        for path, after in planned:
            # Include a write that fails after truncating its destination.
            written.append(path)
            path.write_bytes(after)
    except OSError as trouble:
        failed = []
        for path in reversed(written):
            try:
                path.write_bytes(before[path])
            except OSError:
                failed.append(str(path))
        if failed:
            sys.exit(f"standalone: {trouble}\n           Could not restore {', '.join(failed)}.")
        if not enabled and can_start_quickshell(HYPR / "execs.lua"):
            subprocess.run(["systemctl", "--user", "disable", UNIT], capture_output=True, check=False)
        sys.exit(f"standalone: {trouble}\n           No edits from this run were kept.")

    sync_custom_keys()
    if args.now:
        hand_over()

    if total < 0:
        print(f"\n{UNIT} installed and enabled; the files were already switched over.")
        return

    print(f"\nChanged {total} lines. A copy of each file is beside it as *{KEPT};")
    print("`standalone.py --undo` puts them back and disables the unit.")
    print("\nIt takes effect at the next login. Before then, worth doing:")
    print("  cae restart   — wakes every piece cae has taken over, with Quickshell")
    print("                  still running to fall back on if one of them is wrong")


if __name__ == "__main__":
    main()
