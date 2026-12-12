#!/usr/bin/env python3
"""Bridge between the Caelestia++ settings UI and the HyprMod Hyprland customizer.

Curated knobs (variables.lua):
  dump                    scalar knobs as JSON
  set KEY VALUE           rewrite knob, apply live (eval or reload)

Full option surface (overrides on top of the lua config):
  schema                  hyprctl descriptions passthrough (all 341 options)
  overrides               current overrides state as JSON
  set-option NAME VALUE   override any option (name like decoration:blur:size)
  unset-option NAME       drop an override, reload to restore config value

Custom keybinds:
  add-bind COMBO KIND VALUE [FLAGS]   kind: exec | global | lua
  del-bind INDEX [EXPECTED_JSON]      optionally check the complete shortcut before removal
  binds                   custom binds as JSON

Monitor layout:
  set-monitor NAME JSON   save one monitor's config ({mode, position, scale,
                          transform?, vrr?, disabled?, mirror?}), apply live
  del-monitor NAME        forget a monitor (falls back to the default rule)
  set-primary NAME        pin workspace 1 to NAME ("" clears)

State lives in ~/.config/caelestia/hyprmod-overrides.json; every change
regenerates hyprmod-overrides.lua, which hyprland.lua loads last so
overrides win over the base config.
"""

from contextlib import contextmanager
import glob
import json
import os
from pathlib import Path
import re
import shlex
import socket
import subprocess
import sys
import tempfile

VARIABLES = os.path.expanduser("~/.config/hypr/variables.lua")
STATE = os.path.expanduser("~/.config/caelestia/hyprmod-overrides.json")
GENERATED = os.path.expanduser("~/.config/caelestia/hyprmod-overrides.lua")

KNOB_LINE = re.compile(r"^(\s*)(\w+)(\s*=\s*)(.+?)(,\s*)$")

EVAL_PATHS = {
    "blurEnabled": "decoration.blur.enabled",
    "blurXray": "decoration.blur.xray",
    "blurSpecialWs": "decoration.blur.special",
    "blurPopups": "decoration.blur.popups",
    "blurInputMethods": "decoration.blur.input_methods",
    "blurSize": "decoration.blur.size",
    "blurPasses": "decoration.blur.passes",
    "shadowEnabled": "decoration.shadow.enabled",
    "shadowRange": "decoration.shadow.range",
    "shadowRenderPower": "decoration.shadow.render_power",
    "windowRounding": "decoration.rounding",
    "workspaceGaps": "general.gaps_workspaces",
    "windowGapsIn": "general.gaps_in",
    "windowGapsOut": "general.gaps_out",
    "windowBorderSize": "general.border_size",
    "touchpadDisableTyping": "input.touchpad.disable_while_typing",
    "touchpadScrollFactor": "input.touchpad.scroll_factor",
}

BIND_FLAGS = {"locked", "release", "repeat", "mouse", "non_consuming"}


# ---- lua encoding ----

def to_lua(value) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return f"{value:g}"
    return json.dumps(str(value))  # double-quoted + escaped, lua-compatible


def nested_config(path_parts: list, value) -> str:
    table = to_lua(value)
    for part in reversed(path_parts):
        table = f"{{{part}={table}}}"
    return table


def parse_cli_value(raw: str):
    if raw == "true":
        return True
    if raw == "false":
        return False
    if re.fullmatch(r"-?\d+", raw):
        return int(raw)
    if re.fullmatch(r"-?\d*\.\d+", raw):
        return float(raw)
    return raw


# ---- variables.lua knobs ----

def parse_scalar(raw: str):
    value = parse_cli_value(raw)
    if not isinstance(value, str):
        return value
    m = re.fullmatch(r'"([^"]*)"', raw)
    return m.group(1) if m else None


def read_knobs() -> dict:
    knobs = {}
    for line in open(VARIABLES):
        m = KNOB_LINE.match(line.rstrip("\n"))
        if m:
            value = parse_scalar(m.group(4).strip())
            if value is not None:
                knobs[m.group(2)] = value
    return knobs


def write_knob(key: str, value) -> None:
    lines = open(VARIABLES).readlines()
    for i, line in enumerate(lines):
        m = KNOB_LINE.match(line.rstrip("\n"))
        if m and m.group(2) == key:
            lines[i] = f"{m.group(1)}{key}{m.group(3)}{to_lua(value)}{m.group(5)}\n"
            break
    else:
        sys.exit(f"unknown knob: {key}")
    with open(VARIABLES, "w") as f:
        f.writelines(lines)


# ---- overrides state ----

def load_state() -> dict:
    try:
        with open(STATE) as f:
            state = json.load(f)
    except FileNotFoundError:
        state = {}
    except (json.JSONDecodeError, UnicodeError) as error:
        sys.exit(f"invalid overrides in {STATE}: {error}")
    if not isinstance(state, dict):
        sys.exit(f"invalid overrides in {STATE}")
    for key, default in (("options", {}), ("binds", []), ("monitors", {}), ("primary", "")):
        if not isinstance(state.setdefault(key, default), type(default)):
            sys.exit(f"invalid {key} in {STATE}")
    return state


def publish_linked(path, meta, data):
    # Keep every link on the same inode. Only discard the old tail after
    # writing the complete replacement, so a failed write can be undone.
    with path.open("r+b", buffering=0) as file:
        fd = file.fileno()
        if not os.path.samestat(meta, os.fstat(fd)):
            raise OSError(f"{path} changed during save")
        old = file.read()

        def write(contents):
            if os.pwrite(fd, contents, 0) != len(contents):
                raise OSError(f"short write to {path}")
            os.ftruncate(fd, len(contents))

        try:
            write(data)
        except OSError:
            write(old)
            raise


@contextmanager
def staged(path: Path, data: bytes):
    # Never rename over a read-only target or detach another hard link.
    meta = None
    if path.exists():
        if not path.is_file():
            raise OSError(f"{path} is not a file")
        with path.open("r+b") as f:
            meta = os.fstat(f.fileno())
        if meta.st_nlink > 1:
            yield lambda: publish_linked(path, meta, data)
            return
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        ready = Path(tmp) / path.name
        ready.write_bytes(data)
        ready.chmod(meta.st_mode if meta else 0o600)
        yield lambda: ready.replace(path)


def save_state(state: dict) -> None:
    lua = generate_lua(state).encode()
    data = json.dumps(state, indent=2).encode()
    saved, generated = Path(STATE).resolve(), Path(GENERATED).resolve()
    saved.parent.mkdir(parents=True, exist_ok=True)
    if saved == generated or (saved.exists() and generated.exists() and saved.samefile(generated)):
        raise OSError("JSON and Lua refer to the same file")
    with staged(saved, data) as save_json, staged(generated, lua) as save_lua:
        old = generated.read_bytes() if generated.exists() else None
        save_lua()
        try:
            save_json()
        except OSError:
            if old is None:
                generated.unlink()
            else:
                with staged(generated, old) as restore:
                    restore()
            raise


def native_commands():
    startup = Path.home() / ".config/hypr/hyprland/execs.lua"
    try:
        active = any(line.lstrip().startswith("-- cae starts from cae-shell.service now:") for line in startup.read_text().splitlines())
        if active:
            return json.loads((Path(__file__).resolve().parents[1] / "shared/shell-actions.json").read_text())
    except (OSError, UnicodeError, json.JSONDecodeError):
        pass
    return {}


def bind_action_lua(bind: dict, commands=None) -> str:
    kind, value = bind["kind"], bind["value"]
    if kind == "exec":
        return f"hl.dsp.exec_cmd({json.dumps(value)})"
    if kind == "global":
        if commands and value.startswith("caelestia:") and (command := commands.get(value.removeprefix("caelestia:"))):
            name, _, args = command.partition(" ")
            local = Path(os.environ.get("XDG_BIN_HOME") or Path.home() / ".local/bin") / name
            if local.is_file():
                command = f"{shlex.quote(str(local.absolute()))} {args}".rstrip()
            return f"hl.dsp.exec_cmd({json.dumps(command, ensure_ascii=False)})"
        return f"hl.dsp.global({json.dumps(value)})"
    return value  # raw lua expression


MONITOR_KEYS = ("mode", "position", "scale", "transform", "vrr", "disabled", "mirror")


def monitor_lua(name: str, spec: dict) -> str:
    fields = [f"output = {to_lua(name)}"]
    fields += [f"{k} = {to_lua(spec[k])}" for k in MONITOR_KEYS if spec.get(k) not in (None, "")]
    return f"hl.monitor({{ {', '.join(fields)} }})"


def generate_lua(state: dict) -> str:
    lines = ["-- Generated by Caelestia++ settings; do not edit by hand."]

    for name, value in sorted(state["options"].items()):
        parts = re.split(r"[:.]", name)
        lines.append(f"hl.config({nested_config(parts, value)})")

    for name, spec in sorted(state["monitors"].items()):
        lines.append(monitor_lua(name, spec))

    if state["primary"]:
        lines.append(f"hl.workspace_rule({{ workspace = \"1\", monitor = {to_lua(state['primary'])}, default = true }})")

    commands = native_commands() if state["binds"] else {}
    for bind in state["binds"]:
        flags = {f for f in bind.get("flags", []) if f in BIND_FLAGS}
        action = bind_action_lua(bind, commands)
        if flags:
            flag_table = "{ " + ", ".join(f"{f} = true" for f in sorted(flags)) + " }"
            lines.append(f"hl.bind({json.dumps(bind['combo'])}, {action}, {flag_table})")
        else:
            lines.append(f"hl.bind({json.dumps(bind['combo'])}, {action})")

    return "\n".join(lines) + "\n"


# ---- compositor IPC ----

def hypr_socket() -> str:
    runtime = os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
    signature = os.environ.get("HYPRLAND_INSTANCE_SIGNATURE")
    if signature:
        return f"{runtime}/hypr/{signature}/.socket.sock"
    candidates = glob.glob(f"{runtime}/hypr/*/.socket.sock")
    if not candidates:
        sys.exit("no hyprland socket")
    return max(candidates, key=os.path.getmtime)


def send(command: str) -> str:
    with socket.socket(socket.AF_UNIX) as s:
        s.connect(hypr_socket())
        s.sendall(command.encode())
        return s.recv(8192).decode()


def apply_knob_live(key: str, value) -> None:
    if key in ("cursorTheme", "cursorSize"):
        knobs = read_knobs()
        subprocess.run(["hyprctl", "setcursor", str(knobs["cursorTheme"]), str(knobs["cursorSize"])])
        subprocess.run(["gsettings", "set", "org.gnome.desktop.interface", "cursor-theme", str(knobs["cursorTheme"])])
        subprocess.run(["gsettings", "set", "org.gnome.desktop.interface", "cursor-size", str(knobs["cursorSize"])])
        return
    path = EVAL_PATHS.get(key)
    if path:
        send(f"eval hl.config({nested_config(path.split('.'), value)})")
    else:
        send("reload")


# ---- commands ----

def cmd_set_knob(key: str, raw: str) -> None:
    current = read_knobs().get(key)
    if current is None:
        sys.exit(f"unknown or non-scalar knob: {key}")
    if isinstance(current, bool):
        value = raw == "true"
    elif isinstance(current, (int, float)):
        value = float(raw) if "." in raw else int(raw)
    else:
        value = raw
    write_knob(key, value)
    apply_knob_live(key, value)


def cmd_set_option(name: str, raw: str) -> None:
    value = parse_cli_value(raw)
    state = load_state()
    state["options"][name] = value
    save_state(state)
    send(f"eval hl.config({nested_config(re.split(r'[:.]', name), value)})")


def cmd_unset_option(name: str) -> None:
    state = load_state()
    state["options"].pop(name, None)
    save_state(state)
    send("reload")


def cmd_set_monitor(name: str, raw: str) -> None:
    spec = json.loads(raw)
    if not isinstance(spec, dict):
        sys.exit("monitor spec must be a JSON object")
    state = load_state()
    state["monitors"][name] = {k: spec[k] for k in MONITOR_KEYS if spec.get(k) not in (None, "")}
    save_state(state)
    send(f"eval {monitor_lua(name, state['monitors'][name])}")


def cmd_del_monitor(name: str) -> None:
    state = load_state()
    state["monitors"].pop(name, None)
    save_state(state)
    send("reload")


def cmd_set_primary(name: str) -> None:
    state = load_state()
    state["primary"] = name
    save_state(state)
    send("reload")


def cmd_add_bind(combo: str, kind: str, value: str, flags: str) -> None:
    if kind not in ("exec", "global", "lua"):
        sys.exit("kind must be exec, global or lua")
    state = load_state()
    state["binds"].append({
        "combo": combo,
        "kind": kind,
        "value": value,
        "flags": [f for f in flags.split(",") if f],
    })
    save_state(state)
    send("reload")


def cmd_del_bind(index: str, expected=None) -> None:
    state = load_state()
    i = int(index)
    if not 0 <= i < len(state["binds"]):
        sys.exit("bind index out of range")
    if expected is not None and json.loads(expected) != {"flags": [], **state["binds"][i]}:
        sys.exit("The shortcut list changed. Select the shortcut again.")
    state["binds"].pop(i)
    save_state(state)
    send("reload")


def main() -> None:
    args = sys.argv[1:]
    if args[:1] == ["dump"]:
        print(json.dumps(read_knobs()))
    elif args[:1] == ["set"] and len(args) == 3:
        cmd_set_knob(args[1], args[2])
    elif args[:1] == ["schema"]:
        print(subprocess.check_output(["hyprctl", "descriptions"], text=True))
    elif args[:1] == ["overrides"]:
        print(json.dumps(load_state()))
    elif args[:1] == ["set-option"] and len(args) == 3:
        cmd_set_option(args[1], args[2])
    elif args[:1] == ["unset-option"] and len(args) == 2:
        cmd_unset_option(args[1])
    elif args[:1] == ["binds"]:
        print(json.dumps(load_state()["binds"]))
    elif args[:1] == ["add-bind"] and len(args) in (4, 5):
        cmd_add_bind(args[1], args[2], args[3], args[4] if len(args) == 5 else "")
    elif args[:1] == ["del-bind"] and len(args) in (2, 3):
        cmd_del_bind(*args[1:])
    elif args[:1] == ["set-monitor"] and len(args) == 3:
        cmd_set_monitor(args[1], args[2])
    elif args[:1] == ["del-monitor"] and len(args) == 2:
        cmd_del_monitor(args[1])
    elif args[:1] == ["set-primary"] and len(args) == 2:
        cmd_set_primary(args[1])
    else:
        sys.exit(__doc__.strip())


if __name__ == "__main__":
    main()
