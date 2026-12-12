//! The bar's on-demand panel and the commands used by its four tabs.

use std::sync::Mutex;

use cae_platform::{guards, services, startup};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use crate::windows::sharing_web_process;

const PANEL: &str = "panel";

fn open_panel(app: &AppHandle, tab: &'static str) {
    if let Ok(mut current) = app.state::<Mutex<&'static str>>().lock() {
        *current = tab;
    }

    let panel = if let Some(panel) = app.get_webview_window(PANEL) {
        // A second press toggles the panel off. A tab event would also
        // ask the hidden page to refresh that tab's data.
        if panel.is_visible().unwrap_or(false) {
            let _ = panel.hide();
            return;
        }
        let _ = app.emit_to(PANEL, "panel-tab", tab);
        panel
    } else {
        match build(app) {
            Ok(panel) => panel,
            Err(e) => return eprintln!("caelestia-bar: cannot open the panel: {e}"),
        }
    };
    let _ = panel.show();
    let _ = panel.set_focus();
}

/// Keep the webview out of sessions that never open the panel.
fn build(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let builder = tauri::WebviewWindowBuilder::new(app, PANEL, tauri::WebviewUrl::App("panel.html".into()))
        .title("caelestia-panel")
        .inner_size(1920.0, 1080.0)
        .resizable(true)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .visible(false)
        .skip_taskbar(true);
    let panel = sharing_web_process(builder, app).build()?;
    place_panel(&panel);
    Ok(panel)
}

/// The panel is a full-screen overlay: it takes the keyboard, dims nothing,
/// and closes when you click past it.
#[cfg(feature = "layer-shell")]
fn place_panel(window: &WebviewWindow) {
    use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

    let Ok(gtk_window) = window.gtk_window() else { return };
    gtk_window.init_layer_shell();
    if !gtk_window.is_layer_window() {
        return;
    }
    gtk_window.set_layer(Layer::Overlay);
    // Unlike the bar, this one is read and typed into.
    gtk_window.set_keyboard_mode(KeyboardMode::Exclusive);
    gtk_window.set_namespace("caelestia-panel");
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        gtk_window.set_anchor(edge, true);
    }
}

#[cfg(not(feature = "layer-shell"))]
fn place_panel(window: &WebviewWindow) {
    let _ = window.set_always_on_top(true);
    let _ = window.set_decorations(false);
}

#[tauri::command]
pub fn security(tab: String, app: AppHandle) {
    open_panel(&app, if tab == "protection" { "protection" } else { "firewall" });
}

#[tauri::command]
pub fn close_panel(app: AppHandle) {
    if let Some(panel) = app.get_webview_window(PANEL) {
        let _ = panel.hide();
    }
}

/// Which tab the panel should land on, for a window that has just loaded.
#[tauri::command]
pub fn panel_tab(tab: tauri::State<'_, Mutex<&'static str>>) -> &'static str {
    tab.lock().map(|tab| *tab).unwrap_or_default()
}

#[tauri::command(async)]
pub fn startup_list() -> Vec<startup::Entry> {
    startup::scan()
}

#[tauri::command(async)]
pub fn startup_set(source: String, key: String, enabled: bool) {
    startup::set_enabled(&source, &key, enabled);
}

#[tauri::command(async)]
pub fn startup_remove(source: String, key: String) {
    startup::remove(&source, &key);
}

#[tauri::command(async)]
pub fn startup_add(name: String, exec: String) {
    startup::add(&name, &exec);
}

#[tauri::command(async)]
pub fn guards_detail(watcher: tauri::State<'_, guards::Watcher>) -> Vec<guards::Detail> {
    watcher.detail()
}

#[tauri::command(async)]
pub fn guards_verdict(
    which: String,
    id: i64,
    action: String,
    remember: bool,
    watcher: tauri::State<'_, guards::Watcher>,
) {
    watcher.verdict(&which, id, &action, remember);
}

#[tauri::command(async)]
pub fn guards_set_rule(
    which: String,
    exe: String,
    action: String,
    name: String,
    watcher: tauri::State<'_, guards::Watcher>,
) {
    watcher.set_rule(&which, &exe, &action, &name);
}

#[tauri::command(async)]
pub fn guards_delete_rule(which: String, exe: String, watcher: tauri::State<'_, guards::Watcher>) {
    watcher.delete_rule(&which, &exe);
}

#[tauri::command(async)]
pub fn guards_set_enabled(which: String, enabled: bool, watcher: tauri::State<'_, guards::Watcher>) {
    watcher.set_enabled(&which, enabled);
}

#[tauri::command(async)]
pub fn feature_list() -> Vec<services::Feature> {
    services::read_features()
}

/// Flips one feature mode by id, through the shell's own hub — the modes it
/// owns persist to disk and some install a privileged half on first use, none
/// of which belongs in a bar.
#[tauri::command(async)]
pub fn feature_toggle(id: String) {
    services::ipc("features", "toggle", &[&id]);
}

#[tauri::command]
pub fn features_menu(app: AppHandle) {
    open_panel(&app, "features");
}
