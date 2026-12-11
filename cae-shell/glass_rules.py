#!/usr/bin/env python3
"""Migrate stock Hyprland rules separately from the session handover."""

import argparse
import os
import re
import shutil
import sys
import tempfile
from pathlib import Path

FLOAT = b'hl.window_rule({ match = { class = "caelestia-settings" }, tag = "+float" })'
OPAQUE = b'hl.window_rule({ match = { class = "caelestia-settings" }, tag = "+opaque_app" })'
# Match the 24px circular corners in Frame. Otherwise the compositor can
# blur pixels outside the window on desktops with smaller radii.
GLASS = (b'hl.window_rule({ match = { class = "caelestia-settings" }, '
         b'opacity = "1.0 override", rounding = 24, rounding_power = 2 })')
PANEL = b'hl.layer_rule({ match = { namespace = "caelestia-panel" }, blur = true, ignore_alpha = 0.6, animation = "fade" })'
NOTIFS = b'hl.layer_rule({ match = { namespace = "caelestia-notifs" }, blur = true, ignore_alpha = 0.6 })'


def changed(source):
    """Keep unknown lines, comments and line endings byte for byte."""
    lines = source.splitlines(keepends=True)
    rules = [line.rstrip(b"\r\n") for line in lines]
    settings = [rule for rule in rules if b"caelestia-settings" in rule]
    if settings.count(OPAQUE) == 1 and all(rule in (FLOAT, OPAQUE) for rule in settings):
        i = rules.index(OPAQUE)
        lines[i] = GLASS + lines[i][len(OPAQUE):]

    # A custom or grouped namespace may already cover notifications.
    # Leave wildcard configurations alone rather than guessing their scope.
    wildcard = re.search(rb"""namespace\s*=\s*["'][^"']*\.[*+]""", source)
    if PANEL in rules and b"notifs" not in source and not wildcard:
        newline = b"\r\n" if b"\r\n" in source else b"\n"
        lines.insert(rules.index(PANEL), NOTIFS + newline)
    return b"".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="exit 0 if no migration is needed")
    mode.add_argument("--apply", action="store_true")
    mode.add_argument("--undo", action="store_true")
    args = parser.parse_args()

    config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    path = config / "hypr/hyprland/rules.lua"
    kept = path.with_name("rules.lua.before-cae-glass")
    if not path.is_file() or path.is_symlink() or kept.is_symlink():
        return
    before = path.read_bytes()
    if args.undo:
        if not kept.is_file():
            return
        original = kept.read_bytes()
        if before == original:
            return
        if before != changed(original):
            sys.exit(f"{path} changed since migration. Left it intact. Original kept at {kept}")
        kept.replace(path)
        print(f"Restored {path}")
        return

    after = changed(before)
    if after == before:
        return
    if args.check:
        sys.exit(1)

    # Install both rules together. Keep standalone.py's .before-cae intact.
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        new = Path(tmp) / path.name
        new.write_bytes(after)
        shutil.copymode(path, new)
        if not kept.exists():
            shutil.copy2(path, kept)
        if kept.read_bytes() != before or path.read_bytes() != before:
            sys.exit(f"Conflicting changes. Left {path} and {kept} intact.")
        new.replace(path)
    print(f"Updated {path}. Original kept at {kept}")


if __name__ == "__main__":
    try:
        main()
    except OSError as error:
        sys.exit(f"glass rules: {error}")
