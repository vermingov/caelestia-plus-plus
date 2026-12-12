# Caelestia++

Caelestia++ is a desktop shell for Hyprland, originally forked from [Caelestia](https://github.com/caelestia-dots/shell). The [native shell](cae-shell/README.md) uses Rust and GPUI. Updates come from releases in this repository.

See the [architecture and test guide](ARCHITECTURE.md) for the native app, Linux services, webviews, CLI and installers.

## Install (Arch)

```sh
bash <(curl -fsSL https://raw.githubusercontent.com/vermingov/caelestia-plus-plus/main/install.sh)
```

The installer sets up an AUR helper if needed, installs dependencies, installs the `caelestia++-shell` / `caelestia++-cli` packages from the latest release, and clones this repo to `~/.config/quickshell/caelestia`.

Run `cae status` to check which shell starts your session. On a Quickshell installation, `cae migrate` offers the native handover. Review the proposed changes before applying them. The native session uses `cae-shell.service` and the `cae-session` login helper.

## Updating

```sh
cae
```

One command, one password prompt, no reboot: it fast-forwards the checkout, installs any release package newer than what you have, upgrades the privileged halves you already use, and restarts the shell — verifying it comes back up and rolling the checkout back if it does not.

| | |
|---|---|
| `cae` | full update and restart |
| `cae status` | what is installed, what is behind |
| `cae restart` | restart the shell only |
| `cae doctor` | full diagnosis |
| `cae log` | follow the running shell's log |

The shell also checks this repo on its own; pending commits appear under Settings → Updates with a one-click "Update & restart".

### If `cae` cannot fast-forward

Older versions can print “up to date” after a failed update. To see the original Git error and retry the latest release, run

```sh
cd "${CAELESTIA_SHELL_DIR:-$HOME/.config/quickshell/caelestia}" &&
git fetch --tags origin main &&
tag=$(git tag --list 'v*' --sort=-v:refname | sed -n '1p') &&
test -n "$tag" &&
git merge --ff-only --no-autostash "$tag^{commit}" &&
./cae
```

If Git lists files that would be overwritten, inspect them with `git status --short`. To set local edits and untracked files aside, run `git stash push --include-untracked -m "before cae update"` in the checkout, then retry the commands above. The edits stay in `git stash list` for review. A lock, permissions error or diverged history needs a separate fix. Avoid a hard reset, which can discard local changes.

## Troubleshooting startup

Use `cae status`, `cae log` and `cae doctor` to check the session and its logs. For the native service, `cae restart` requests a restart through systemd.

### Older Quickshell installations

Quickshell links against Qt private API, so a Qt patch release can leave the
binary unable to start (`qs --version` fails with `undefined symbol ...
Qt_6_PRIVATE_API`). A running shell keeps working on the old libraries, so the
breakage only shows at the next login. Fix from a terminal:

```sh
sudo bash ~/.config/quickshell/caelestia/system/quickshell/install.sh
```

It builds quickshell against the installed Qt (a few minutes) and installs it
as `caelestia++-quickshell`. The shell's System check offers the same fix, and
the installer runs it automatically when needed.

## Notable differences from upstream

- Floating pill top bar with logo endcap, bar visualiser, workspace numbers
- On-demand native panels with shared desktop services
- Firewall and features modules, DNA shader background, power-aware blur
- Nexus settings: implemented Updates tab wired to this repo

## License

GPL-3.0, same as upstream — see [LICENSE](LICENSE).
