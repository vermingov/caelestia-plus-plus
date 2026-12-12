# cae

The Caelestia++ shell, rebuilt in Rust on [GPUI](https://www.gpui.rs/) with
[gpui-rsx](https://github.com/wsafight/gpui-rsx) markup. The native process draws the desktop and shares Linux services with the legacy webviews.

See the [architecture and test guide](../ARCHITECTURE.md) for the workspace layout and build prerequisites.

| | |
|---|---|
| the bar | workspaces, media, tray, dials, clock, status icons, per output |
| its popouts | thirteen panels, the tray's own menus, the Wi-Fi password prompt |
| the launcher | apps, `>` commands, calculator, schemes, variants, wallpapers |
| notifications | toasts, the centre, do-not-disturb, the hot corner |
| the settings | an ordinary window: wallpaper and colours, network, Bluetooth, audio, the compositor, updates, panels, apps, services, units |
| the dashboard | rises from the foot of the screen at the left: the day, media with its words, performance, weather |
| the session menu | logging out and the ways of putting the machine down, with the screen and the keyboard to itself while it is up |
| the on-screen display | how loud and how bright, at the right-hand edge: up when either changes or the edge is reached for, and its bars can be dragged and scrolled |
| the background | the wallpaper, one fading into the next, or the helix that stands in where there is none — and the desktop clock over it, where the settings ask for one |
| the utilities | keeping the machine awake, the screen recorder and its recordings, and the switches: the radios, the microphone, game mode, quiet, the settings |
| the security centre | what the two guards are doing, what they remember, and what starts itself — and the prompt that answers a frozen program |
| the features menu | the machine's modes, behind the wrench |
| the picker | a piece of the screen, for a shot of less than all of it |
| the lock screen | a real session lock, with the password asked through PAM |
| idleness | what happens after a while: the lock, the screens off, the machine down |
| the system scan | what the shell needs from the machine and whether it is there — with a fix per finding that is read before it is run, and one word about it a minute after startup when something is actually missing |
| the battery | the warnings on the way down, and the hibernate before the charge runs out |
| the eggs | the desktop one, drawn in GPUI from the shapes its files were; and the five-act cinema, drawn on the card from a thread of its own like the background (see below) |

What is still Quickshell's: nothing that draws. What is left in `modules/`
is the debug console, which is Quickshell's own log and goes with it, and the
plumbing that makes QML singletons exist. The global shortcuts move to the
compositor's own binds (`STANDALONE.md`). The notification sidebar is gone:
cae's centre is the same list, out of the same edge.

The desktop clock keeps its settings — on, scale, position, the plate and its
opacity — but not `invertColors` or `background.blur`: cae has one palette
rather than Material You's two, and the blur behind the plate is the
compositor's, from the rule that already blurs every other panel.

The plate is on unless it is switched off, where upstream had it off unless
switched on. Upstream's clock shadowed the glyphs themselves, which kept it
readable over anything; GPUI has no shadow for glyphs, only for boxes, so
without a plate a bright wallpaper eats the type. `shadow.enabled` is the
depth under that plate, and draws nothing without one.

## Handing a piece over

For each piece there is a moment when both shells could draw it: the new cae
is installed, and the Quickshell that is running was started before it knew
to stand down. So cae asks first (`core/src/handover.rs`): `qs ipc call cae
stoodDown dashboard`. A Quickshell from before the question existed answers
"Target not found", which is a no, and cae leaves the piece alone and passes
its keys along. After `cae restart` the answer is yes. The installer's marker
files under `$XDG_STATE_HOME/caelestia/` (`bar-serves-notifs`, and
`bar-serves-dashboard`, `-session`, `-osd`, `-background`, `-utilities`) are
what Quickshell reads to know what to stand down. `ExternalBar.asked(piece,
"show"|"hide"|"toggle")` is how its keys and its IPC hand one over.

## The lock screen

A session lock, not a panel over the desktop: the compositor is asked to stop
showing everything else, and it goes on hiding it even if this process dies.
GPUI has no window kind for that protocol, so the shell builds against a copy
of GPUI with one added (`vendor.sh`, `patches/gpui-session-lock.patch`) —
about three hundred lines, mirroring the layer-shell branch it sits beside.
The one thing that is not a mirror: a session lock surface may not be
committed before it has a buffer, so the commit that kicks every other
window off is skipped for this one.

The password goes to PAM, which is how everything else on the machine asks:
the same rules, the same lockout, and no need for the shell to be
privileged. `loginctl lock-session` and `loginctl unlock-session` both reach
it, which is also the way back in if anything here ever goes wrong: from a
terminal or over ssh, `loginctl unlock-session`.

## The background

The background runs on its own thread and Wayland connection. It draws
directly to a Vulkan layer-shell surface for each display
(`app/src/background/easel`). When `background.wallpaperEnabled` is on,
the shell displays the picture last selected with `caelestia wallpaper`.
Without a picture, `dnaEnabled` turns on a double helix in the theme accent
or `dnaCustomColor`.

The model has ten and a half base pairs per turn and two continuous strands
that form a wide and a narrow groove. The CPU projects the visible geometry
through a perspective lens and sorts it by depth. A single instanced draw
shades both strands, their links and the drifting particles over a gradient.
The highlights and depth of field are calculated within each shape.

Each visible desktop follows its own compositor frame callbacks, including
on mixed-refresh displays. A tiled or fullscreen window pauses animation on
that workspace. It also pauses when the display sleeps or the session locks.
Commands are recorded once per image. The compositor gets a dma-buf where
supported and a swapchain otherwise (`CAE_BACKGROUND_SWAPCHAIN=1` forces
the swapchain).

A picture is cut to each screen's own pixels as it is
hung, drawn while it takes over from the last one, and not again.

What any of this needs is shared: the card, its frames, the swapchain and
the hand-over in `app/src/card/`, the Wayland connection and its layer
surfaces in `app/src/desk.rs`. The cinema is the other thing drawn that way
(`app/src/ui/eggs/cinema/`): one surface over everything on the screen
somebody is looking at, seen through and pressed through, for as long as its
track plays. Every frame is a buffer of marks — strokes of light, motes out
of focus, a flag of real cloth, eyes, a night sky with fireworks over a city
— that one shader works out a pixel at a time, and the portrait
(`portrait.svg`) is painted once with resvg as it starts. About four percent of a core at sixty
frames a second where the GPUI one took all of one, and nothing at all once
it is over.

## The utilities

`cae-shell utilities` opens it at the foot of the screen on the right: three
cards, and no edge to reach for — it is a key's panel, and it goes when the
pointer leaves it or never comes.

Keeping the machine awake is `zwp_idle_inhibit`, which GPUI does not speak
either: one transparent pixel of layer surface in the overlay with an
inhibitor on it (`app/src/awake.rs`), held for as long as the switch is on
and dropped with the connection when it is off. The recorder is
`caelestia record` — region and sound are two chips rather than a menu of
four — and how long it has been going is read from the file it is writing,
so it is right after a restart of the shell. The recordings are the `.mp4`s
in the recordings folder, newest first; the bin asks a second time before it
throws one away.

## The dashboard

Reaching for the foot of the screen at the left opens it (a strip two pixels
tall is all that is there otherwise), and it goes when the pointer does.
`cae-shell dashboard [show|hide|toggle]` is the key's way in; opened that way
it stays until it has been touched. The forecast is kept between openings and
fetched again when it is half an hour old; temperatures, disks, traffic, the
player's position and the words to the song are read only while their page
is up.

## The settings

`cae settings`, or `cae settings audio` for a page by name; the launcher's
`>settings`; "Open settings" on a panel. The QML shell's own ways in
(`WindowFactory.create()`, which the `nexus` IPC target and the utilities
card call) hand over to it while cae is the shell that is running.

Press **Ctrl+F** to search Settings. Use the arrow keys to select a result
and **Enter** to open it. Matching rows scroll into view.

In **Appearance**, select **Clear**, **Balanced** (the default) or **Dense**
under **Glass tint**. Switching off **Transparency** keeps the tint for next
time. Each panel has a translucent graphite tint. With compositor blur
enabled, Hyprland softens the desktop behind it, including animated
wallpapers such as the helix. The shell needs no copy of the wallpaper.

Turn on **Reduce motion** in **Appearance** to keep short fades while
panels, switches and workspace indicators move directly to their new
positions. This preference only applies to the shell. To position the
desktop clock, pick a spot on the nine-point grid in Settings.

On a stock Hyprland setup, `cae` offers to update the shell blur rules.
Run `cae migrate` to apply the change later. From this directory,
`python3 glass_rules.py --undo` restores the saved rules if they have
not been edited since the migration.

Open **Panels → Bar → Sound visualiser** or run `cae-shell settings visualiser`.
The gallery shows the same sample in each style. The bar follows the default
audio output and fades away in silence. Choose **Bars**, **Wave**, **Mirror**,
**Dots**, **Ribbon** or **Classic** and adjust colour, height and opacity.

**Free space** uses the widest open stretch between bar items. **Full bar**
places the spectrum behind the controls at half the selected opacity. The
shell also uses this quieter presentation when no spacer is wide enough.
**Visualiser bars** controls detail on each side, limited by available width.
The existing `services.visualiserBars` value still applies.

**Eco**, **Balanced** and **Smooth** target 8, 15 and 30 updates per second
during playback. The shell skips repeated frames and uses one audio stream
across displays. Turn off **Show on bar** to stop capture.

Choose **GPU to monitor** under **Services**, **Panels → Bar** or
**Panels → Dashboard**. The bar and dashboard share the choice.
**Auto** prefers an awake GPU with a usage counter. Select a model to
keep monitoring a specific PCI slot, even across reboots. The picker
shows the slot so you can distinguish identical cards. **Off** disables
monitoring. A dash means a reading is unavailable. The shell stops
polling sensors when both GPU readouts are hidden.

Most settings live in `shell.json` and `prefs.json`. Settings tracks external
changes to both files and finishes queued writes even if the window closes.
The compositor pages read saved overrides directly and ask
`caelestia-tools hyprmod` for the values in `variables.lua` on demand.
The helper handles all compositor edits. If it reports invalid overrides,
check `~/.config/caelestia/hyprmod-overrides.json` before retrying.
See the [architecture guide](../ARCHITECTURE.md) for the page registry,
shared components and build checks.

What the old settings had and these do not, because nothing in cae honours
it yet: the bar's auto-hide and drag threshold, scroll actions, the tray's
and the clock's options, and the logo's size and offsets. They come back
with the thing they configure.

On Hyprland the window wants one rule, or it tiles:

```lua
hl.window_rule({ match = { class = "caelestia-settings" }, float = true })
```

## How it runs

After migration, `cae-shell.service` starts the desktop. The `cae-session`
helper imports the compositor environment and starts the service for sessions
that do not activate the graphical session target. Older installations may
still use Quickshell to supervise the native process. Run `cae status` to
check ownership and `cae migrate` to review the handover.

The shell accepts commands through three local sockets. Shell and launcher
connections accept multiple lines of up to 128 KiB each. Both LF and CRLF
are accepted. Spaces in launcher queries are significant. For example,
`cae-shell launcher show '>calc '` opens the calculator directly.

- `$XDG_RUNTIME_DIR/caelestia-launcher.sock`: `show [query]`, `hide`, `toggle`
- `$XDG_RUNTIME_DIR/caelestia-notifs.sock`: the feed out, `centre`, `dnd`,
  `clear`, `close <id>` in. Keep command lines under 4 KiB. Read the initial
  snapshot and each update promptly. Clients that stop reading for two
  seconds during a write or fall more than 32 updates behind can reconnect
  to receive a fresh snapshot.
- `$XDG_RUNTIME_DIR/caelestia-shell.sock`: everything else it can be asked
  for: `settings [page]`, and `show`, `hide` or `toggle` for each of
  `dashboard`, `session`, `osd` and `utilities`. `cae-shell settings` is the
  same words from a command line

```
./install.sh                 build and install the native binary
./install.sh --standalone    also install and enable the user service
cae restart                  restart through the current session owner
cae preview                  build and open a preview alongside the desktop
```

## Layout

- `platform/` owns Linux desktop services shared by the shell, bar and
  launcher. It has no windowing or webview dependency. Keep system probes,
  D-Bus clients and process handling here. Check changes with
  `cargo test --workspace --profile fast` here and
  `cargo check --features layer-shell` in `../bar/src-tauri`.
- `core/` re-exports those services and implements native shell features
  such as settings, monitors, per-app volumes and thumbnails. The audio
  visualiser, launcher engine and notification server live in `platform/src`.
  Webview commands and window handling stay in the Tauri hosts.
- `app/`: the binary. `ui/bar`, `ui/popout`, `ui/launcher`, `ui/notifs`,
  `ui/settings`, `ui/dashboard`, `ui/utilities`, `ui/session.rs`, `ui/osd.rs`,
  `background/`, `ui/eggs/cinema` and `awake.rs` (which are not GPUI's, see
  above; the first two draw with `card/` and `desk.rs`), and what they share:
  the text field
  (`ui/field.rs`), the controls (`ui/controls.rs`), the slider, the dial.
- `rig/`: a desktop nobody is looking at, for trying the shell on. See below.

Run `./vendor.sh` before the first Cargo build or after changing the
patches. The installer and `cae preview` run this step automatically.
`cargo build --profile fast` uses optimised dependencies and incremental
builds for the workspace crates.

## Trying it without touching the desktop

`rig/rig` runs the shell under a headless sway, fetched from the
distribution's mirror into `~/.cache/cae-rig`, with a virtual pointer and
keyboard, and with `wpctl`, `nmcli`, `bluetoothctl` and the rest replaced by
shims that pass reads through and write down what they were asked to change.

```
rig/rig cae                       the shell, as a preview
rig/rig serve                     the shell for real, on a session bus of its
                                  own with a history that is not yours
rig/rig move 1675 31              hover the clock
rig/rig notify -a Mail "Hello"    a notification, to the shell `serve` started
rig/rig settings audio            the settings, on a page
rig/rig dashboard show            the dashboard
rig/rig session                   the session menu: its commands are shims too
rig/rig level speakers 42         a pretend volume, moved, which is what brings
                                  the on-screen display up; yours is not touched
rig/player                        a player that plays nothing, on the bus
                                  `rig serve` made, for the media page
rig/hyprland [window|bare]        a Hyprland with a fullscreen window in front
                                  (or a tiled one, or none), for a shell
                                  started with RIG_HYPRLAND=rig
rig/rig kept                      the shell.json the shell inside has written
rig/rig shot out.png "1440,0 480x300"
rig/rig asked                     what it tried to change, and did not
rig/rig down
```

The shell inside reads and writes a copy of the settings, made as it starts,
so a switch pressed in there changes nothing of yours. `hyprctl` is a shim
too, and says there are two monitors, which is what the page that arranges
them needs to be tried on.

Not shimmed, because they are D-Bus calls and not programs: the power-profile
dials, the media transport and a tray menu's entries. Those act on the real
machine from inside the rig.

## Legacy hosts

The Tauri bar and launcher remain in [bar](../bar/) and [launcher](../launcher/).
A Quickshell fallback requires an installed runtime and a separate copy of
the QML shell. The native checkout no longer contains that QML tree.
