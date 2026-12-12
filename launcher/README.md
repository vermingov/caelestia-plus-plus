# caelestia-launcher

This standalone Tauri host is for development. The native shell and the
legacy bar each include the launcher. Running two hosts at once would
make them compete for the same socket.

## Why it is a separate process

It is resident. The window is built once at startup and then shown and hidden,
so opening it is a compositor commit rather than a program start — the same
reason the shell preloads its own launcher rather than instantiating it on
open. `--toggle` does not start anything: it connects to the running one over
a socket in `$XDG_RUNTIME_DIR` and asks it to show itself.

## The glass

The frost behind the window is the compositor's. Hyprland blurs whatever is
under a layer surface, and nothing inside a webview can see the desktop to
blur it — `backdrop-filter` only reaches page content. So the CSS draws the
*pane*: a smoky body, light gathering along the lit lip, a rim that is
brightest where it faces the light and almost gone where it does not, and one
specular streak. The selection row is the one place `backdrop-filter` earns
its cost, lensing the panel behind it the way glass on glass actually does.

Dark glass is mostly dark. The failure mode is edges bright enough to read as
a white outline.

## Layout

    src/                           standalone frontend entry point
    src-tauri/                     standalone Tauri window and CLI
    ../bar/src/launcher/           shared Vue components and styles
    ../bar/src-tauri/src/launcher/ Tauri commands and placement
    ../cae-shell/platform/         launcher engine and desktop services

## Building

From this directory inside a full checkout, run

    npm ci
    npm run build
    cargo build --locked --manifest-path src-tauri/Cargo.toml

Add `--features layer-shell` for overlay support. Building requires Cargo,
npm and WebKitGTK 4.1. The standalone host can build without the bar's
`node_modules` directory.

For the legacy bar with the launcher included, use `../bar/install.sh`.
Here `./install.sh --uninstall` only removes a previous standalone install.
