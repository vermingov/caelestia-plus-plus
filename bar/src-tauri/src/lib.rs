//! The Caelestia++ bar: a layer surface across the top of the screen, drawn
//! by a webview and fed by the kernel and Hyprland.
//!
//! The shape of the thing is the same as the shell's own bar — logo, then
//! workspaces, then what is focused, then a spacer, then the readouts and the
//! clock — because that layout is not what was wrong with it.

use cae_platform::{children, guards, hypr, logo, media, services, spectrum, system, tray, volume};

mod feeds;
pub mod launcher;
mod notifs;
mod panel;
#[cfg(feature = "layer-shell")]
mod repaint;
mod windows;

use windows::{Outputs, set_overhang, set_reach, sharing_web_process, trim_webview};

use std::sync::Mutex;
use tauri::{AppHandle, WebviewWindow};

/// The pill itself, and the gap between it and the top of the screen.
///
/// The bar floats rather than spanning the output edge to edge, so what gets
/// reserved is the gap plus the pill — and the gap matches Hyprland's own
/// `gaps_out`, so the pill lines up with the tiles beneath it instead of
/// sitting at some margin of its own.
#[cfg(feature = "layer-shell")]
const PILL: i32 = 38;
// Twelve, not eight: the mark is 62px on a 38px pill, so it needs (62-38)/2
// of clearance above the pill or the top of the C is cut off by the edge of
// the screen — which reads as the logo sitting too low rather than as it
// being clipped.
#[cfg(feature = "layer-shell")]
const FLOAT: i32 = 12;

/// What the compositor is asked to keep clear.
#[cfg(feature = "layer-shell")]
const HEIGHT: i32 = PILL + FLOAT;

/// Wider than any output. Regions built with it are intersected with the
/// surface, whose width is decided by the anchors rather than here.
#[cfg(feature = "layer-shell")]
const ANY_WIDTH: i32 = 10_000;

// Keep blocking calls to D-Bus, Hyprland and external commands off GTK's
// main loop. Window commands run on the thread that owns the webview.

/// The initial response and subsequent changes use the same snapshot.
#[tauri::command(async)]
fn bar_settings() -> (logo::Logo, logo::BarConfig, logo::Layout) {
    logo::bar_settings()
}

/// The pointer's position inside this window, in the page's own coordinates.
///
/// The front end uses it to decide whether a popout has been left, because
/// the events and the hover state that would normally answer that are both
/// unreliable once the pointer crosses out of the surface's input region.
/// Returns nothing when the compositor cannot be asked.
#[tauri::command(async)]
fn pointer(window: WebviewWindow, outputs: tauri::State<'_, Mutex<Outputs>>) -> Option<(i32, i32)> {
    windows::pointer(window.label(), &outputs)
}

/// The output this window is drawn on, so its workspace row can show that
/// screen's workspaces rather than the focused screen's.
#[tauri::command]
fn monitor(window: WebviewWindow, outputs: tauri::State<'_, Mutex<Outputs>>) -> String {
    outputs
        .lock()
        .ok()
        .and_then(|outputs| outputs.0.get(window.label()).cloned())
        .unwrap_or_default()
}

#[tauri::command(async)]
fn state() -> hypr::State {
    hypr::read_state()
}

/// The three pushed feeds, as they stand right now.
///
/// Each of them only emits on a change, and their first change happens while
/// the webview is still starting — so a front end that has just subscribed
/// asks once rather than waiting for the next one.
#[tauri::command(async)]
fn snapshot(
    watcher: tauri::State<'_, guards::Watcher>,
) -> (Vec<tray::Item>, services::Snapshot, Option<media::NowPlaying>) {
    (tray::items(), services::read(watcher.read()), media::now())
}

#[tauri::command(async)]
fn focus_workspace(id: i64) {
    hypr::dispatch(&format!("workspace {id}"));
}

#[tauri::command(async)]
fn toggle_special(name: String) {
    hypr::toggle_special(&name);
}

#[tauri::command(async)]
fn cycle_workspace(forward: bool) {
    hypr::dispatch(if forward { "workspace r+1" } else { "workspace r-1" });
}

/// The headroom this bar's wheel has always had, and its slider has not.
const WHEEL_LOUDEST: i64 = 150;

#[tauri::command(async)]
fn volume(delta: i64) {
    volume::nudge(delta, WHEEL_LOUDEST);
}

#[tauri::command(async)]
fn volume_to(level: i64) {
    volume::set(level, 100);
}

/// What of the surface accepts the pointer.
///
/// The bar is a strip at the top of a much taller surface, and everything
/// below the strip belongs to whatever window is under it — until a popout
/// opens, which needs the pointer to be able to reach it. Only the popout's
/// own box is added, not the whole width of the screen down to its bottom
/// edge: a panel two hundred pixels wide must not make the rest of the row
/// unclickable.
#[tauri::command]
fn reach(popout: Option<Rect>, window: tauri::WebviewWindow) {
    set_reach(&window, popout);
}

/// Whether the page is drawing anything below the strip: a popout, a tray
/// menu, either of them on its way in or out.
///
/// Not the same thing as `reach`, which ends when the pointer can no longer
/// use a popout. That is when it starts to leave, and it is still being drawn
/// for as long as leaving takes.
#[tauri::command]
fn overhang(open: bool, window: tauri::WebviewWindow) {
    set_overhang(&window, open);
}

/// A popout's box in surface coordinates, as the front end measured it.
#[derive(Clone, Copy, serde::Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[tauri::command(async)]
fn mute() {
    volume::toggle_mute();
}

#[tauri::command(async)]
fn mic_mute() {
    volume::toggle_microphone();
}

#[tauri::command(async)]
fn mic_to(level: i64) {
    volume::set_microphone(level);
}

#[tauri::command(async)]
fn media_control(action: String) {
    media::control(&action);
}

#[tauri::command(async)]
fn tray_activate(key: String, x: i32, y: i32) {
    tray::activate(&key, x, y);
}

#[tauri::command(async)]
fn tray_secondary(key: String, x: i32, y: i32) {
    tray::secondary_activate(&key, x, y);
}

#[tauri::command(async)]
fn tray_menu(key: String) -> Vec<tray::MenuEntry> {
    tray::menu(&key)
}

#[tauri::command(async)]
fn tray_click(key: String, id: i32) {
    tray::click(&key, id);
}

#[tauri::command(async)]
fn brightness(delta: i64) {
    system::nudge_brightness(delta);
}

#[tauri::command(async)]
fn brightness_to(level: i64) {
    system::set_brightness(level);
}

#[tauri::command(async)]
fn power_profile(profile: String) {
    services::set_power_profile(&profile);
}

#[tauri::command(async)]
fn dynamic_profile(on: bool) {
    services::set_dynamic(on);
}

/// Opens the shell's nexus, which is where its detached panels live — the
/// "open settings" the shell's own popouts offer.
#[tauri::command(async)]
fn open_settings() {
    services::ipc("nexus", "open", &[]);
}

/// The session menu is one of the shell's drawers, not a thing of ours.
#[tauri::command(async)]
fn session() {
    services::ipc("drawers", "toggle", &["session"]);
}

#[tauri::command(async)]
fn wifi_list() -> Vec<services::Wifi> {
    services::networks()
}

#[tauri::command(async)]
fn wifi_join(ssid: String, password: String) -> Result<(), String> {
    services::join(&ssid, &password)
}

#[tauri::command(async)]
fn wifi_enabled() -> Option<bool> {
    services::wifi_enabled()
}

#[tauri::command(async)]
fn wifi_radio(on: bool) {
    services::set_wifi(on);
}

#[tauri::command(async)]
fn wifi_rescan() {
    services::rescan();
}

#[tauri::command(async)]
fn ethernet_list() -> Vec<services::Ethernet> {
    services::ethernet()
}

#[tauri::command(async)]
fn ethernet_set(interface: String, connect: bool) {
    services::set_ethernet(&interface, connect);
}

#[tauri::command(async)]
fn bluetooth_discover(on: bool) {
    services::set_discovering(on);
}

#[tauri::command(async)]
fn bluetooth_forget(address: String) {
    services::forget_device(&address);
}

#[tauri::command(async)]
fn audio_nodes() -> (Vec<services::AudioNode>, Vec<services::AudioNode>) {
    (services::sinks(), services::sources())
}

#[tauri::command(async)]
fn audio_default(kind: String, name: String) {
    services::set_default_node(&kind, &name);
}

#[tauri::command(async)]
fn bed_mode() {
    services::toggle_bed_mode();
}

#[tauri::command(async)]
fn bluetooth_devices() -> Vec<services::Device> {
    services::devices()
}

#[tauri::command(async)]
fn bluetooth_radio(on: bool) {
    services::set_bluetooth(on);
}

#[tauri::command(async)]
fn bluetooth_connect(address: String, connect: bool) {
    services::connect_device(&address, connect);
}

/// Toggles the resident launcher window.
#[tauri::command]
fn toggle_launcher(app: AppHandle) {
    launcher::toggle_with(&app, "");
}

/// Whether to narrate what the windows are doing.
///
/// Off unless CAELESTIA_BAR_DIAG is set, so a release build pays for one
/// environment lookup per window at startup and nothing after.
fn diagnosing() -> bool {
    std::env::var_os("CAELESTIA_BAR_DIAG").is_some()
}

/// Somewhere for the front end to report what went wrong.
///
/// A webview that fails while starting up renders nothing and says nothing:
/// the window is transparent, so a broken one and an idle one look identical
/// from outside. Costs nothing unless something calls it, and what calls it
/// is error paths.
#[tauri::command]
fn diag(window: WebviewWindow, message: String) {
    if diagnosing() {
        eprintln!("caelestia-bar[{}]: {message}", window.label());
    }
}

#[tauri::command(async)]
fn run(command: String) {
    children::launch("caelestia-bar", &["sh", "-c", &command]);
}

pub fn start() {
    tauri::Builder::default()
        // The two guards push over their own sockets, so their state is
        // already current by the time anything asks for it.
        .manage(guards::Watcher::start())
        // Brought up before the windows: it owns a bus name, and a desktop
        // with no notification server for the first second of a session is a
        // desktop that silently loses whatever was sent in it.
        .manage(notifs::start())
        .manage(Mutex::new(Outputs::default()))
        // Which tab the panel was last asked for, so a window that has only
        // just loaded knows where it is meant to land.
        .manage(Mutex::new("firewall"))
        .invoke_handler(tauri::generate_handler![
            state,
            pointer,
            snapshot,
            bar_settings,
            monitor,
            focus_workspace,
            toggle_special,
            cycle_workspace,
            volume,
            volume_to,
            mute,
            mic_mute,
            mic_to,
            brightness,
            brightness_to,
            media_control,
            tray_activate,
            tray_secondary,
            tray_menu,
            tray_click,
            power_profile,
            dynamic_profile,
            open_settings,
            panel::security,
            panel::features_menu,
            panel::close_panel,
            panel::panel_tab,
            panel::startup_list,
            panel::startup_set,
            panel::startup_remove,
            panel::startup_add,
            notifs::commands::notifs,
            notifs::commands::notifs_config,
            notifs::commands::notifs_summary,
            notifs::commands::notif_dismiss,
            notifs::commands::notif_close,
            notifs::commands::notif_close_app,
            notifs::commands::notif_clear,
            notifs::commands::notif_action,
            notifs::commands::notif_dnd,
            notifs::commands::notif_hold,
            notifs::commands::notif_centre,
            notifs::commands::notifs_reach,
            notifs::commands::notifs_pointer,
            notifs::commands::notif_open_link,
            notifs::commands::notif_copy,
            notifs::commands::notifs_log,
            panel::guards_detail,
            panel::guards_verdict,
            panel::guards_set_rule,
            panel::guards_delete_rule,
            panel::guards_set_enabled,
            panel::feature_list,
            panel::feature_toggle,
            session,
            wifi_list,
            wifi_join,
            wifi_enabled,
            wifi_radio,
            wifi_rescan,
            ethernet_list,
            ethernet_set,
            bluetooth_discover,
            bluetooth_forget,
            audio_nodes,
            audio_default,
            bed_mode,
            bluetooth_devices,
            bluetooth_radio,
            bluetooth_connect,
            reach,
            overhang,
            toggle_launcher,
            run,
            diag,
            launcher::search,
            launcher::activate,
            launcher::open_in_calculator,
            launcher::dismiss
        ])
        .setup(|app| {
            let outputs = windows::open(app.handle())?;
            feeds::start(app.handle(), outputs);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("the bar could not start");
}
