#!/usr/bin/env python3
"""Print the PID of the active shell service if it owns a visible bar."""

import argparse
import re
import subprocess
import time

UNIT = "cae-shell.service"


def _output(*command):
    done = subprocess.run(command, capture_output=True, text=True, timeout=2, check=False)
    return done.stdout if done.returncode == 0 else ""


def _snapshot():
    # Read both properties together. A restart can change the PID between polls.
    state = _output("systemctl", "--user", "show", "-p", "MainPID", "-p", "ActiveState", UNIT)
    properties = dict(line.split("=", 1) for line in state.splitlines() if "=" in line)
    pid = properties.get("MainPID", "")
    if properties.get("ActiveState") != "active" or not re.fullmatch(r"[1-9][0-9]*", pid):
        return None

    # A preview has its own namespace. An old shell can still own the real
    # namespace, so both fields must match on the same layer.
    for line in _output("hyprctl", "layers").splitlines():
        fields = [field.strip() for field in line.split(",")]
        if "namespace: caelestia-bar" in fields and f"pid: {pid}" in fields:
            return pid
    return None


def drawing_pid(wait=False):
    deadline = time.monotonic() + 10
    for attempt in range(40 if wait else 1):
        if attempt:
            time.sleep(0.25)
            if time.monotonic() >= deadline:
                break
        try:
            pid = _snapshot()
        except OSError:
            break
        except subprocess.TimeoutExpired:
            continue
        if pid:
            return pid
    return None


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--wait", action="store_true", help="poll during startup for up to ten seconds")
    pid = drawing_pid(parser.parse_args().wait)
    if not pid:
        raise SystemExit(1)
    print(pid)
