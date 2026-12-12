//! The Caelestia++ application launcher.
//!
//! A resident process: the window is built once at startup and then shown and
//! hidden, so opening it is a compositor commit rather than a program start.
//! A second invocation with `--toggle` does not start anything — it connects
//! to the running one over a socket in the runtime directory and asks it to
//! show itself.
//!
//! The window is a layer surface (gtk-layer-shell), not a floating window: a
//! launcher needs the keyboard to itself, has to sit above everything, and
//! must not appear in the window list or be tiled by the compositor. Its
//! namespace is `caelestia-launcher`, which is what the Hyprland layer rule
//! matches to blur behind it.

use tauri::Manager;

// The standalone development host uses the same launcher as the bar and
// native shell. Only window creation belongs to this binary.
#[path = "../../../bar/src-tauri/src/launcher/mod.rs"]
pub mod launcher;
#[path = "../../../bar/src-tauri/src/webview.rs"]
mod webview;

pub use launcher::{already_running, send_control};

pub fn run() {
    if already_running() {
        eprintln!("caelestia-launcher: one is already running");
        return;
    }

    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            launcher::search,
            launcher::activate,
            launcher::open_in_calculator,
            launcher::dismiss
        ])
        .setup(|app| {
            let window = app.get_webview_window(launcher::WINDOW).expect("the launcher window exists");
            launcher::setup(app.handle(), window);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("the launcher could not start");
}

fn trim_webview(window: &tauri::WebviewWindow) {
    webview::configure(window, None);
}
