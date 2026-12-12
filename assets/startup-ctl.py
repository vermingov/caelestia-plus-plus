#!/usr/bin/env python3
"""Startup-apps helper for the security center's Startup tab.

Manages XDG autostart entries (~/.config/autostart + /etc/xdg/autostart) with
the standard masking semantics: a user file shadows a system file of the same
name, and disabling a system entry writes a mask into the user directory.

Subcommands (all paths absolute):
    scan                         print one "as|enabled|path|name|exec|icon" line
                                 per autostart entry (user files shadow system)
    set-enabled <path> <0|1>     toggle an entry (masks system entries in ~)
    remove <path>                move a user entry to an autostart-backup dir
    add <name> <exec>            create a new user autostart entry

systemd --user units are handled directly by the shell (systemctl), not here.
"""
from __future__ import annotations

import os
import stat
import sys
from pathlib import Path

USER_DIR = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "autostart"
SYSTEM_DIR = Path("/etc/xdg/autostart")
BACKUP_DIR = USER_DIR / "disabled-backup"
MASK = b"[Desktop Entry]\nHidden=true\nX-Caelestia-Mask=true\n"


def is_mask(path: Path) -> bool:
    """Only our untouched user mask may be removed on a system toggle."""
    if path.parent != USER_DIR:
        return False
    try:
        info = path.lstat()
        return stat.S_ISREG(info.st_mode) and info.st_size == len(MASK) and path.read_bytes() == MASK
    except OSError:
        return False


def parse(path: Path) -> dict:
    return parse_lines(path.read_text(errors="replace").splitlines())


def parse_lines(lines: list[str]) -> dict:
    """Read [Desktop Entry] only, with the last value winning."""
    data, in_entry = {}, False
    for raw in lines:
        line = raw.strip()
        if line.startswith("[") and line.endswith("]"):
            in_entry = line == "[Desktop Entry]"
            continue
        if in_entry and "=" in line and not line.startswith("#"):
            k, v = line.split("=", 1)
            data[k.strip()] = v.strip()
    return data


def is_enabled(d: dict) -> bool:
    if d.get("Hidden", "").lower() == "true":
        return False
    if d.get("X-GNOME-Autostart-enabled", "").lower() == "false":
        return False
    return True


def with_key(lines: list[str], key: str, value: str) -> list[str]:
    """Set key=value in the [Desktop Entry] section, preserving the rest."""
    out, in_entry, done = [], False, False
    for raw in lines:
        s = raw.strip()
        if s.startswith("[") and s.endswith("]"):
            if in_entry and not done:
                out.append(f"{key}={value}")
                done = True
            in_entry = s == "[Desktop Entry]"
        elif in_entry and "=" in s and s.split("=", 1)[0].strip() == key:
            continue  # drop the old line; we re-add below
        out.append(raw)
    if not done:
        if not any(l.strip() == "[Desktop Entry]" for l in out):
            out.insert(0, "[Desktop Entry]")
        idx = next(i for i, l in enumerate(out) if l.strip() == "[Desktop Entry]")
        out.insert(idx + 1, f"{key}={value}")
    return out


def cmd_scan() -> None:
    seen = set()
    for d in (USER_DIR, SYSTEM_DIR):
        if not d.is_dir():
            continue
        for f in sorted(d.glob("*.desktop")):
            if f.name in seen:
                continue
            seen.add(f.name)
            masked = is_mask(f)
            if masked:
                f = SYSTEM_DIR / f.name
            try:
                e = parse(f)
            except OSError:
                if masked:
                    continue
                e = {}
            if e.get("NoDisplay", "").lower() == "true" and not e.get("Name"):
                continue
            name = e.get("Name", f.stem).replace("|", "/")
            exe = e.get("Exec", "").replace("|", "/")
            icon = e.get("Icon", "").replace("|", "/")
            print(f"as|{int(not masked and is_enabled(e))}|{f}|{name}|{exe}|{icon}")


def with_enabled(lines: list[str], enabled: bool) -> str:
    lines = with_key(lines, "Hidden", "false" if enabled else "true")
    lines = with_key(lines, "X-GNOME-Autostart-enabled", "true" if enabled else "false")
    return "\n".join(lines) + "\n"


def set_system_enabled(name: str, enabled: bool) -> None:
    vendor = SYSTEM_DIR / name
    if not vendor.is_file():
        raise FileNotFoundError(vendor)
    lines = vendor.read_text().splitlines()
    mask = USER_DIR / name
    managed = is_mask(mask)
    if not managed and (mask.exists() or mask.is_symlink()):
        raise FileExistsError(mask)
    if enabled:
        # Only a vendor entry disabled by default needs a full user override.
        if managed:
            mask.unlink()
        if is_enabled(parse_lines(lines)):
            return
        body = with_enabled(lines, True).encode()
    elif managed:
        return
    else:
        body = MASK
    USER_DIR.mkdir(parents=True, exist_ok=True)
    with mask.open("xb") as file:
        file.write(body)


def cmd_set_enabled(path: str, enabled: bool) -> None:
    p = Path(path)
    if p.parent == SYSTEM_DIR or is_mask(p):
        set_system_enabled(p.name, enabled)
        return
    if not stat.S_ISREG(p.lstat().st_mode):
        raise OSError(f"Expected a regular user entry: {p}")
    # Repeated clicks on a stale row must never create a blank shadow.
    with p.open("r+") as file:
        updated = with_enabled(file.read().splitlines(), enabled)
        file.seek(0)
        file.write(updated)
        file.truncate()


def cmd_remove(path: str) -> None:
    p = Path(path)
    if p.parent == SYSTEM_DIR or is_mask(p):
        set_system_enabled(p.name, False)
        return
    BACKUP_DIR.mkdir(parents=True, exist_ok=True)
    p.replace(BACKUP_DIR / p.name)


def cmd_add(name: str, exe: str) -> None:
    slug = "".join(c if c.isalnum() else "-" for c in name).strip("-").lower() or "startup-app"
    USER_DIR.mkdir(parents=True, exist_ok=True)
    n = 0
    while True:
        dest = USER_DIR / (f"{slug}-{n}.desktop" if n else f"{slug}.desktop")
        try:
            with dest.open("x") as file:
                file.write(f"[Desktop Entry]\nType=Application\nName={name}\nExec={exe}\n"
                           "X-GNOME-Autostart-enabled=true\n")
            print(str(dest))
            return
        except FileExistsError:
            n += 1


def main() -> None:
    args = sys.argv[1:]
    if not args:
        sys.exit("usage: startup-ctl.py scan|set-enabled|remove|add …")
    cmd = args[0]
    if cmd == "scan":
        cmd_scan()
    elif cmd == "set-enabled" and len(args) == 3:
        cmd_set_enabled(args[1], args[2] == "1")
    elif cmd == "remove" and len(args) == 2:
        cmd_remove(args[1])
    elif cmd == "add" and len(args) == 3:
        cmd_add(args[1], args[2])
    else:
        sys.exit(f"bad args: {args}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, UnicodeError) as error:
        sys.exit(f"startup-ctl.py: {error}")
