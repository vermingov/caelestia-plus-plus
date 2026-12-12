# The fast half of the Caelestia CLI

`caelestia` is on the other end of thirteen keybinds — every special-workspace
toggle, Print, the clipboard and emoji pickers, the recorder — and the Python
implementation spends about **110 ms importing itself** before it can look at
its own arguments. That is the whole of the delay between pressing a key and
anything happening.

This is the same commands without the interpreter:

| command | Python | Rust |
| --- | --- | --- |
| `caelestia emoji` | 112 ms | 1.6 ms |
| `caelestia shell -s` | 141 ms | 30 ms (all of it `qs`) |
| anything not implemented here | 110 ms | 110 ms + ~1 ms |

## Command routing

The Rust CLI handles `shell`, `toggle`, `screenshot`, `record`, `clipboard`,
`emoji`, `scheme` and `wallpaper`. Unknown commands and unsupported arguments
go to the Python CLI unchanged through `exec`. This also applies when a
wallpaper needs a thumbnail or the scheme picker needs an uncached palette.

## Colour schemes

- `src/cmd/scheme.rs` handles command options and output.
- `src/scheme.rs` discovers palettes, reads the cache and persists selections.
- `src/material/` generates colours from the wallpaper thumbnail.
- `src/theme/render.rs` renders templates and terminal colours in memory.
- `src/theme.rs` writes theme files and notifies applications.

## Install

```sh
./install.sh              # builds, then installs to ~/.local/bin/caelestia
./install.sh --uninstall  # removes it; the Python CLI is in charge again
```

No root. `~/.local/bin` precedes `/usr/bin` on PATH, so the keybinds find this
one; the packaged CLI stays where pacman put it, which is also what this
binary falls back to.

## Working on it

```sh
cargo test
cargo clippy --all-targets
```

The tests cover the parts where being wrong is silent: which arguments belong
to this binary and which fall through, the window-matching rules the toggles
use (a class match is a *substring* — "discord" is meant to match
"discord-canary"), and the exact dispatch strings Hyprland is sent. That last
one matters because a Lua-configured Hyprland takes a line of Lua rather than
a dispatcher name, and it accepts a wrong one in silence.

Palette, JPEG and template fixtures check the rendered output against
reference implementations. Some tests also read installed palettes,
templates, cached state and the running compositor. The process tests
launch short-lived helper commands.
