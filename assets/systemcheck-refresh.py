"""Read hyprctl monitor JSON and report faster modes at the current resolution."""

import json
import sys


def slower_displays(monitors):
    low = []
    for monitor in monitors:
        current = monitor.get("refreshRate", 0)
        prefix = "%dx%d@" % (monitor.get("width", 0), monitor.get("height", 0))
        best = current
        for mode in monitor.get("availableModes", []):
            if mode.startswith(prefix):
                try:
                    best = max(best, float(mode[len(prefix):].removesuffix("Hz")))
                except ValueError:
                    continue
        if best - current > 1:
            low.append("%s %.0fHz (max %.0fHz)" % (monitor.get("name", "?"), current, best))
    return low


if __name__ == "__main__":
    try:
        low = slower_displays(json.load(sys.stdin))
    except (ValueError, TypeError, AttributeError):
        low = []
    print("refresh|%d|%s" % (len(low), ", ".join(low)))
