//! Window, commands and input handling shared by the two webview hosts.

use std::sync::Mutex;

use cae_platform::launcher::{Activation, Apps, Control, Launcher, Results, Sources};
pub use cae_platform::launcher::{already_running, send_control, socket_path};
use tauri::{AppHandle, Emitter, Manager, State};

#[tauri::command(async)]
pub fn search(query: String, state: State<'_, Mutex<Launcher>>) -> Results {
    let search = state.lock().expect("the launcher state is not poisoned").prepare(&query);
    search.finish().with_previews()
}

#[tauri::command]
pub fn activate(query: String, id: String, app: AppHandle, state: State<'_, Mutex<Launcher>>) -> String {
    let action = state.lock().expect("the launcher state is not poisoned").activate(&query, id);
    let next = match action {
        Activation::Next(text) => text,
        // Close this session now. A slow copy must never dismiss a later one.
        Activation::Copy { .. } => {
            drop(tauri::async_runtime::spawn_blocking(move || action.finish()));
            String::new()
        }
    };
    if next.is_empty() {
        hide(&app);
    }
    next
}

#[tauri::command]
pub fn open_in_calculator(expression: String, app: AppHandle, state: State<'_, Mutex<Launcher>>) {
    if state.lock().expect("the launcher state is not poisoned").open_in_calculator(&expression) {
        hide(&app);
    }
}

#[tauri::command]
pub fn dismiss(app: AppHandle) {
    hide(&app);
}

fn hide(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("launcher") {
        let _ = window.hide();
    }
    // The front end resets itself now rather than on the way back in, so that
    // opening shows the right list in its first painted frame instead of the
    // last session's list for a beat and then the right one.
    let _ = app.emit("launcher-closed", ());
    let _ = app.state::<Refresh>().0.try_send(app.clone());
}

struct Refresh(std::sync::mpsc::SyncSender<AppHandle>);

/// One worker and at most one pending check even when focus loss follows
/// dismissal. Keep the webview alive only while a request is outstanding.
fn refresh_on_close(mut sources: Sources) -> Refresh {
    let (sender, requests) = std::sync::mpsc::sync_channel::<AppHandle>(1);
    std::thread::spawn(move || {
        for app in requests {
            sources.refresh(&app.state::<Mutex<Launcher>>(), false);
        }
    });
    Refresh(sender)
}

/// Opens with the search box already filled, so a keybind can drop straight
/// into a mode — `>wallpaper ` for the picker, `>calc ` for the calculator.
fn show_with(app: &AppHandle, query: &str) {
    let Some(window) = app.get_webview_window("launcher") else { return };

    // Shown first, told second. The window is already drawn correctly — the
    // reset happened when it was last closed — so there is nothing to wait
    // for before putting it on screen, and a keybind should not be paying for
    // an IPC round trip it does not need.
    let _ = window.show();
    let _ = window.set_focus();

    // Fire-and-forget, and all it does is put the caret back in the field —
    // no searching, nothing the first frame has to wait for.
    let _ = app.emit("launcher-shown", ());

    // Only a keybind that asked for a mode has anything left to say.
    if !query.is_empty() {
        let _ = app.emit("launcher-opened", query.to_string());
    }
}

/// Closes the launcher if it is up; nothing otherwise.
///
/// For when the view goes somewhere else underneath it. Losing focus is what
/// normally closes it, but it holds the keyboard exclusively, so the
/// compositor never takes focus off it: switch workspace with it open and it
/// stays up over whatever is there — a game, fullscreen — still swallowing
/// every key.
pub fn close_if_open(app: &AppHandle) {
    let Some(window) = app.get_webview_window(WINDOW) else { return };
    if window.is_visible().unwrap_or(false) {
        hide(app);
    }
}

pub fn toggle_with(app: &AppHandle, query: &str) {
    let Some(window) = app.get_webview_window("launcher") else { return };
    if window.is_visible().unwrap_or(false) {
        hide(app);
    } else {
        show_with(app, query);
    }
}

/// Watches every directory the app list is built from and swaps in a fresh
/// list whenever one of them changes.
///
/// Nothing here can fail in a way worth surfacing: a launcher whose watcher
/// did not start is the launcher as it behaved before, not a broken one, so
/// the failure is a line on stderr and the bar carries on.
fn watch_applications(app: AppHandle) {
    std::thread::spawn(move || {
        let reload = || {
            // Read before the lock is taken, so a keystroke is never waiting
            // behind a directory walk.
            let fresh = Apps::load();
            let Some(state) = app.try_state::<Mutex<Launcher>>() else { return };
            let Ok(mut launcher) = state.lock() else { return };
            launcher.take_apps(fresh);
        };

        if let Err(e) = cae_platform::launcher::watch_applications(reload) {
            eprintln!("caelestia-launcher: not watching for new apps: {e}");
        }
    });
}

fn listen(app: AppHandle) {
    let result = cae_platform::launcher::listen(move |command| {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || match command {
            Control::Show(query) => show_with(&handle, &query),
            Control::Hide => hide(&handle),
            Control::Toggle(query) => toggle_with(&handle, &query),
        });
    });
    if let Err(error) = result {
        eprintln!("caelestia-launcher: cannot listen on {}: {error}", socket_path().display());
    }
}

/// Attach the shared launcher to the host's still-hidden webview.
pub fn setup(app: &AppHandle, window: tauri::WebviewWindow) {
    platform::place(&window);
    super::trim_webview(&window);

    let (index, sources) = Launcher::tracked();
    app.manage(Mutex::new(index));
    app.manage(refresh_on_close(sources));
    listen(app.clone());

    // From here on the app list follows the disk, so an app installed while
    // the launcher is idle is there on the next open.
    watch_applications(app.clone());

    // Clicking away dismisses it. A launcher that stays up after you have
    // looked somewhere else is a window, not a launcher.
    let handle = app.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::Focused(false) = event {
            hide(&handle);
        }
    });
}

/// The launcher window's label.
pub const WINDOW: &str = "launcher";


/// Everything that needs the window underneath Tauri.
mod platform {
    use tauri::WebviewWindow;

    /// A launcher belongs on the overlay layer with the keyboard to itself.
    /// With gtk-layer-shell that is exactly what it gets; without, it is an
    /// always-on-top window placed where the layer surface would have been,
    /// which every compositor can do.
    #[cfg(feature = "layer-shell")]
    pub fn place(window: &WebviewWindow) {
        use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

        let Ok(gtk_window) = window.gtk_window() else {
            eprintln!("caelestia-launcher: no GTK window; falling back to a plain one");
            return place_plain(window);
        };

        if !gtk_layer_shell::is_supported() {
            eprintln!("caelestia-launcher: the compositor has no layer-shell; using a plain window");
            return place_plain(window);
        }

        // gtk-layer-shell has to get at the window before GTK realises it.
        // The window is declared `visible: false`, so Tauri builds it without
        // ever showing it and GTK leaves it unrealised until the first
        // `show()` — which is after this runs.
        gtk_window.init_layer_shell();
        if !gtk_window.is_layer_window() {
            eprintln!("caelestia-launcher: could not make the window a layer surface");
            return place_plain(window);
        }
        gtk_window.set_layer(Layer::Overlay);
        // Exclusive, or what is typed goes to whatever had focus before.
        gtk_window.set_keyboard_mode(KeyboardMode::Exclusive);
        // What the compositor's blur rule matches on.
        gtk_window.set_namespace("caelestia-launcher");

        // Anchored to all four edges, so the surface is exactly the output and
        // never has to be resized. The pane is placed and sized inside it by
        // CSS: growing a result list then costs a repaint rather than a
        // surface resize, which is what used to make the whole thing jolt.
        // Everything outside the pane is fully transparent, and the layer
        // rule's `ignore_alpha` keeps the compositor's blur off it.
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            gtk_window.set_anchor(edge, true);
        }
        eprintln!(
            "caelestia-launcher: layer surface ready (protocol {})",
            gtk_layer_shell::protocol_version()
        );
    }

    #[cfg(not(feature = "layer-shell"))]
    pub fn place(window: &WebviewWindow) {
        place_plain(window);
    }

    fn place_plain(window: &WebviewWindow) {
        let _ = window.set_always_on_top(true);
        let _ = window.set_skip_taskbar(true);
        if let Err(e) = window.center() {
            eprintln!("caelestia-launcher: cannot centre the window: {e}");
        }
    }
}
