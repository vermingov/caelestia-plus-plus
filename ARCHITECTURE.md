# Working on Caelestia++

The native desktop runs as `cae-shell`. The top-level `cae` script manages updates and the session. The old checkout path under `quickshell/` stays in use because installed tools and settings point there.

## Where a change belongs

| Area | Source | Responsibility |
| --- | --- | --- |
| Linux desktop | [cae-platform](cae-shell/platform/src/lib.rs) | Hyprland events, hardware sampling, D-Bus clients, desktop entries, launcher search, notifications, tray, shared file paths |
| Native features | [cae-core](cae-shell/core/src/lib.rs) | Shell configuration, checks, monitor layout, media controls, idle rules, recording and thumbnails |
| Desktop process | [cae-shell/app](cae-shell/app/src/main.rs) | GPUI lifetime, actions, IPC, input, windows, background rendering and delivery of service updates |
| Legacy webviews | [bar](bar/src-tauri/src/lib.rs) and [launcher](launcher/src-tauri/src/lib.rs) | Tauri commands, GTK surfaces, WebKit and Vue. Both hosts use the same launcher UI and platform backend |
| Commands | [cli](cli/src/main.rs) and [tools](tools/src/main.rs) | Keybinds, colours, configuration edits and desktop helpers. The packaged CLI and [asset scripts](assets/) cover remaining commands |
| Session and installation | [cae](cae), [release.json](release.json), [cae-shell](cae-shell/README.md) | Release selection, migrations, GPUI patches, installation and the user service |
| System components | [system](system/) | Optional services, installers and diagnostics. The Rust services share [redcommon](system/rust/redcommon/), which also supplies JSON support to the CLI and tools |

The native app depends on core, which re-exports platform. Both webview hosts depend directly on platform. Keep desktop queries and parsing independent of GPUI and Tauri.

## Code shared across binaries

| Change | Edit here | Callers to check |
| --- | --- | --- |
| Sound visualiser | [Frequency analysis and smoothing](cae-shell/platform/src/spectrum/analyser.rs) and [recorder and frame timing](cae-shell/platform/src/spectrum.rs) | Native core and legacy bar |
| Shell and launcher commands | [Socket framing and ownership](cae-shell/platform/src/commands.rs) and [launcher verbs](cae-shell/platform/src/launcher/control.rs) | Native shell and both launcher hosts |
| Capture files | [Destination names and cross-filesystem moves](cli/src/paths.rs) | Screenshots and recordings |
| Wallpaper hashes | [SHA-256](shared/sha256.rs) | CLI and platform |
| Wallpaper folders | [Image formats and directory traversal](shared/wallpaper_files.rs) | Random wallpaper selection in the CLI and browsing in Settings and the launcher |
| GPU assignment | [Render node discovery](shared/render_nodes.rs) | Tools and [per-app assignments](cae-shell/platform/src/gpus.rs). The [system sampler](cae-shell/platform/src/system/gpu_monitor.rs) selects the PCI slot shown on the bar and dashboard |
| Login applications | [Desktop entry parser](shared/startup.rs) and [edits](shared/startup/edit.rs) | Tools and [platform startup settings](cae-shell/platform/src/startup.rs) |
| Global shortcuts | [Action names and commands](shared/shell-actions.json) | [Standalone migration](cae-shell/standalone.py), [generated shortcuts](tools/src/cmd/hyprmod/overrides/shortcuts.rs) and [Python helper](assets/hyprmod-ctl.py) |

Rust embeds the shortcut table at build time. The Python scripts read it from the checkout. Include the table when packaging either script and rebuild the tools binary after changing it.

## Following an update through the shell

1. A platform service reads the desktop on its worker. [feeds.rs](cae-shell/app/src/feeds.rs) connects it to GPUI through [delivery.rs](cae-shell/app/src/feeds/delivery.rs). Ordered feeds keep up to eight snapshots before their worker waits for room. The tray, spectrum, security details and notification history keep only the latest pending snapshot. Shared callbacks never wait for the UI.
2. A view that uses part of a feed can use [watch_value](cae-shell/app/src/ui/mod.rs). Render the stored field. Reading the original entity while drawing also subscribes the window to unrelated changes.
3. Keep delayed reads with the view that requested them. [read_after](cae-shell/app/src/ui/mod.rs) allows a newer request or a closed view to discard the reply. A user action that should finish after dismissal runs separately. [feeds::act](cae-shell/app/src/feeds.rs) asks the slow sampler to refresh after a change.
4. [screen.rs](cae-shell/app/src/ui/screen.rs) tracks outputs. [surface.rs](cae-shell/app/src/ui/surface.rs) handles shared window options and edge lifetimes. The Tauri equivalent is [windows.rs](bar/src-tauri/src/windows.rs).

[Text fields](cae-shell/app/src/ui/field.rs) own the edit state and key bindings. [Input](cae-shell/app/src/ui/field/input.rs) maps platform UTF-16 ranges to UTF-8 bytes. [Rendering](cae-shell/app/src/ui/field/line.rs) positions the selection and blinking caret. A field can retain its edit when another window has the keyboard.

## Desktop state and controls

- [Hyprland events](cae-shell/platform/src/hypr/events.rs) subscribe before the first [desktop snapshot](cae-shell/platform/src/hypr/state.rs). The worker reuses that snapshot only if the connection and replies succeeded. [Output geometry](cae-shell/platform/src/hypr/outputs.rs) also supplies the screenshot picker and launcher focus checks.
- [System sampling](cae-shell/platform/src/system.rs) combines [network](cae-shell/platform/src/system/network.rs), [battery](cae-shell/platform/src/system/power.rs) and GPU readings. Cache sensor paths during discovery and read [attributes](cae-shell/platform/src/system/sensor.rs) on demand. The [NVIDIA reader](cae-shell/platform/src/system/gpu_monitor/nvidia.rs) owns its child process until the selected device changes or sampling stops.
- Each [slider](cae-shell/app/src/ui/slider.rs) serializes writes to one target. During a slow write, a newer absolute value can replace the pending value. Give a new track a fresh slider. Relative nudges and toggles need each action delivered.
- The [Modes menu](cae-shell/app/src/ui/features.rs) tracks each [installer](cae-shell/core/src/features.rs) independently. Finishing an installer triggers a final service check. A saved preference can stay enabled while setup is incomplete.

## Settings

Edit standard rows in [schema](cae-shell/app/src/ui/settings/schema/). [`PAGES`](cae-shell/app/src/ui/settings/schema.rs) supplies sections to the list and search. [`ROOTS`](cae-shell/app/src/ui/settings/mod.rs) defines sidebar groups and names for `cae-shell settings WORD`. The [frame](cae-shell/app/src/ui/settings/frame.rs) owns navigation. Custom pages live under [pages](cae-shell/app/src/ui/settings/pages/).

The [store](cae-shell/app/src/ui/settings/store.rs) serializes writes across window reopens. Queue repeatable values by key and use an ordered action for every addition or deletion. Use `Store::follow_saves` to read generated settings after the last queued change.

[Settings::from_files](cae-shell/app/src/feeds.rs) derives bar, notification, wallpaper, clock, battery and idle settings from the same file snapshot. The store wakes the file watcher after a save. Only that worker publishes desktop settings, so a delayed write acknowledgement cannot overwrite a newer external change. The [sleep hook](cae-shell/app/src/idle.rs) reads the lock preference at suspend time.

The [compositor client](cae-shell/core/src/hyprmod.rs) reads the saved overrides and queries Hyprland for its option descriptions. The [helper](tools/src/cmd/hyprmod.rs) owns edits. [Knobs](tools/src/cmd/hyprmod/knobs.rs) preserve the rest of `variables.lua`. [Overrides](tools/src/cmd/hyprmod/overrides.rs) generate the Lua for options, monitors and shortcuts. Refreshing existing shortcuts during migration requires the exact generated Lua to match the previous mode.

The [configuration writer](tools/src/cmd/files.rs) stages repairs and prepares both override files before publishing. The JSON and Lua replacements remain separate filesystem operations.

The native [popouts](cae-shell/app/src/ui/popout/) share [Wi-Fi controls](cae-shell/app/src/ui/wifi.rs) with Settings. For the legacy bar, [Popout.vue](bar/src/components/Popout.vue) owns panel size and transitions. [Device components](bar/src/components/popout/) own their data subscriptions while mounted.

## System Check

[Setup](cae-shell/app/src/setup.rs) calls [`checkup::scan`](cae-shell/core/src/checkup/mod.rs) with `Pace::Unasked` for the reduced `--startup` probe. [Settings](cae-shell/app/src/ui/settings/pages/checkup.rs) requests the full scan with `Pace::Asked` and confirms repairs before running them. Both [the probe](assets/systemcheck-probe.sh) and [the updater](cae) source [root-versions.sh](assets/root-versions.sh) to compare installer versions with installed stamps.

[`rows::all`](cae-shell/core/src/checkup/rows.rs) combines probe results with local checks. [files.rs](cae-shell/core/src/checkup/rows/files.rs) checks JSON, the wallpaper directory, `PATH` and dangling links. [health.rs](cae-shell/core/src/checkup/rows/health.rs) collects machine health findings. A failed or truncated probe reports one diagnostic. Starting a new scan clears unconfirmed fixes from the previous report.

For a confirmed repair, [running.rs](cae-shell/app/src/ui/settings/pages/checkup/running.rs) keeps the transcript and deadline together. Both pipes feed the same transcript. The UI shows the last 16 lines and can copy the full text. Shell updates instead open the configured terminal.

[desktop.rs](cae-shell/core/src/checkup/rows/desktop.rs) runs [systemcheck-desktop.sh](assets/systemcheck-desktop.sh) separately. Each `broken|path` or `malformed|path` record ends in NUL. Split at the first pipe so filenames retain pipes and newlines. A failed or incomplete scan offers no repair. Only entries directly in the user's applications folder can be shelved.

[packages.rs](cae-shell/core/src/checkup/rows/packages.rs) turns package findings into repair choices. The probe calls [foreign.sh](system/repair/foreign.sh) with `--probe`. The confirmed `--switch` operation checks the current package lists again before installing matching repository builds.

## Notifications and images

[`notifs::start`](cae-shell/platform/src/notifs/mod.rs) restores history and starts the D-Bus server and socket bridge. The server owns replacements and popup deadlines. [controls.rs](cae-shell/platform/src/notifs/controls.rs) handles Do Not Disturb, the notification centre and user actions. Dismissing a popup keeps its history entry. Closing it removes the entry and signals the sender.

For progress updates, [`ProgressCache`](cae-shell/platform/src/notifs/store.rs) can reuse the encoded history after the first entry while the remaining notifications retain their identity and order. The server still writes the complete history. [Server tests](cae-shell/platform/src/notifs/tests.rs) cover replacement, expiry and holds across outputs.

- Keep changing image resources in the view's [Pictures](cae-shell/app/src/ui/pictures.rs) cache. List the resources still displayed when the view changes. Include avatars that are fading out, image fallbacks and group headers. Use the same resource keys for rendering and eviction.
- The [launcher](cae-shell/app/src/ui/launcher/pane.rs) owns search and selection. Its [results](cae-shell/app/src/ui/launcher/pane/results.rs) retain icons and wallpaper tiles near the viewport. Recompute the set when a search replaces the results, even if the visible row numbers stay the same.
- [Notification avatars](cae-shell/app/src/ui/notifs/parts.rs) and tray icons use [Assets](cae-shell/app/src/assets.rs) to load tinted symbolic icons and encoded tray pixels on an image worker. The SVG path used for the fixed bar marks retains source bytes for the lifetime of the app.
- Only the serving process prunes [cached notification images](cae-shell/platform/src/notifs/images.rs) on disk. A native notification snapshot protects its pictures until the last reader releases it. Cleanup also checks saved history and gives webviews time to finish transitions.

## Wallpaper and colour

The native gallery uses [cached thumbnails](cae-shell/core/src/thumbs.rs). For the desktop, [`Work::hang`](cae-shell/app/src/background/easel/mod.rs) opens the source once and groups outputs by pixel size. Each group shares one crop and one [GPU upload](cae-shell/app/src/background/easel/paint.rs). Each canvas retains its previous picture until its transition ends.

[Card](cae-shell/app/src/card/mod.rs) selects the Vulkan device. [Resources](cae-shell/app/src/card/resources.rs) owns buffers, images and exported memory. [Render](cae-shell/app/src/card/render.rs) builds the pipeline. [Direct](cae-shell/app/src/card/direct.rs) submits frames and tracks buffer availability.

The CLI uses [`jpeg::decode`](cli/src/material/jpeg.rs) for [wallpaper mode and variant](cli/src/cmd/wallpaper.rs) and [palette seed selection](cli/src/material/score.rs). The decoder coordinates [Huffman decoding](cli/src/material/jpeg/entropy.rs), [the integer inverse transform](cli/src/material/jpeg/idct.rs) and [chroma upsampling and RGB conversion](cli/src/material/jpeg/output.rs). Check the [pixel vectors](cli/tests/jpeg-vectors.json) after changing rounding, since one channel value can change the selected colour.

On a cache miss the [Wu quantizer](cli/src/material/quantize/wu.rs) supplies starting colours to [weighted clustering](cli/src/material/quantize.rs). Compare both the selected colours and their population counts when changing clustering. The CLI's reference tests also check the resulting palette.

## Build and verification

Run these commands from the repository root. The first native build prepares the pinned GPUI checkout and applies the patches. The ignored `.cae-gpui` link points to that cache. Run the vendor step again after changing the pin, patches or cache location. To use a custom path, set `CAE_GPUI_FORK` to a dedicated cache directory.

```sh
(
    cd cae-shell &&
    ./vendor.sh &&
    cargo test --workspace --locked --profile fast &&
    cargo build --locked --profile fast --bin cae-shell
)
```

The [headless desktop rig](cae-shell/README.md#trying-it-without-touching-the-desktop) can exercise focus, keyboard input, overlays and panel lifetimes. It uses its own Wayland display. Several probes still read the host system.

Check both hosts after changing a shared service. With frontend dependencies installed in each host, run the web build before its Rust tests. The standalone launcher exercises its engine through the platform tests above.

```sh
for host in bar launcher
do
    (
        cd "$host" &&
        npm run build &&
        cd src-tauri &&
        cargo test --locked --features layer-shell --lib -- --test-threads=1
    ) || break
done
(cd bar && node --test src/*.test.mjs src/notifs/*.test.mjs)
```

The other components have independent test entry points.

```sh
(cd cli && cargo test --locked)
(cd tools && cargo test --locked)
(cd system/rust && cargo test --workspace --locked)
python3 -B -m unittest discover -s cae-shell -p 'test_*.py'
python3 -B assets/test_helpers.py
python3 -B system/test_services.py
```

Keep installation separate from testing. `cae` can change the checkout, install packages and restart the desktop. Privileged components have their own installed version stamps. Changing source alone leaves deployed copies in place.
