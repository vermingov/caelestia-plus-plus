//! Hyprland, as the bar needs it: which workspaces exist, which one is
//! focused, and what is in front on it.
//!
//! Two sockets, because Hyprland has two. `.socket.sock` answers questions
//! and takes dispatches; `.socket2.sock` is a line-per-event stream that
//! never answers anything. The stream is what makes the bar react at the
//! moment something happens rather than a tick later, and the request socket
//! is what fills in the detail the event line leaves out.

mod events;
mod keyboard;
mod outputs;
mod state;

pub use events::{subscribe, watch};
pub use outputs::{Showing, Window, focused_monitor, monitors, showing, windows};
pub use state::read_state;

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Workspace {
    pub id: i64,
    pub name: String,
    /// Windows on it. An empty workspace that is not focused is not drawn.
    pub windows: i64,
    pub focused: bool,
    pub monitor: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Active {
    pub title: String,
    pub class: String,
}

/// The keyboard, as the status row shows it: the layout in use and whichever
/// of the two locks are on.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Keyboard {
    pub layout: String,
    pub caps_lock: bool,
    pub num_lock: bool,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// Not drawn — the rows below carry their own flags — but watched.
    #[serde(skip)]
    pub view: View,
    pub workspaces: Vec<Workspace>,
    /// The named ones, which are reached by name rather than by walking the
    /// row: a scratchpad, a music workspace, a monitor. Only those with
    /// something on them are worth a pill.
    pub specials: Vec<Special>,
    pub active: Active,
    pub keyboard: Keyboard,
    /// The outputs whose desktop can be seen, by name. What moves on a
    /// desktop has no reason to while something is lying on it.
    pub desktops: Vec<String>,
    /// The outputs showing a window that has taken the whole screen, by name.
    ///
    /// Not the same question as whether the desktop can be seen: an ordinary
    /// tiled window covers the desktop too, and nothing minds appearing over
    /// one of those. Fullscreen is a person asking for the screen itself,
    /// and what the launcher reads to stay out of it.
    #[serde(skip)]
    pub fullscreen: Vec<String>,
    /// Fullscreen on the focused output at the time of this snapshot.
    #[serde(skip)]
    pub focused_fullscreen: bool,
    /// Every output there is, by name, as the compositor last said.
    #[serde(skip)]
    pub outputs: Vec<String>,
}

/// What is in front of the person: the focused workspace, and the special
/// one pulled up over it, if any.
///
/// Read from the compositor's own answer rather than worked out from the rows:
/// those leave out what the bar does not draw — a named workspace, a special
/// one with nothing on it — and the view can go to either.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    workspace: i64,
    special: String,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Special {
    /// Without the "special:" prefix, which is how a person names it and how
    /// the dispatcher wants it.
    pub name: String,
    pub windows: i64,
    /// Whether it is the one currently pulled up on the focused monitor.
    pub open: bool,
}

fn socket_dir() -> Option<PathBuf> {
    let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
    Some(PathBuf::from(runtime).join("hypr").join(signature))
}

/// Asks the request socket something and returns the raw reply.
fn request(message: &str) -> Option<String> {
    let mut socket = UnixStream::connect(socket_dir()?.join(".socket.sock")).ok()?;
    socket.write_all(message.as_bytes()).ok()?;
    let mut reply = String::new();
    socket.read_to_string(&mut reply).ok()?;
    Some(reply)
}

/// Where the pointer is, in screen coordinates.
///
/// Asked of the compositor rather than of the webview: a pointer that leaves
/// the surface's input region does not always produce an event in the page,
/// and the hover state the engine keeps is stale for exactly the same reason.
/// This is the one source that is never wrong.
pub fn cursor() -> Option<(i32, i32)> {
    let reply = request("cursorpos")?;
    let (x, y) = reply.trim().split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// Whether the window in front of the person is fullscreen.
///
/// Notifications ask this: a toast over a film or a game is an interruption
/// of a different order from one over a text editor, and the setting that
/// governs it is about exactly this case.
///
/// Hyprland reports 0 for a normal window, 1 for maximised and 2 for real
/// fullscreen. Maximised is still a window with a bar above it, so only 2 and
/// up count — which is the line the shell drew too.
pub fn fullscreen_focused() -> bool {
    request("j/activewindow").is_some_and(|reply| outputs::fullscreen(&reply))
}

/// Where a layer surface sits on one particular output. The plain
/// `layer_origin` takes the first it finds, which is only right for a surface
/// there is one of; the notification surfaces come one per output, all under
/// the same namespace.
pub fn layer_origin_on(output: &str, namespace: &str) -> Option<(i32, i32)> {
    let reply = request("j/layers")?;
    let outputs: serde_json::Value = serde_json::from_str(&reply).ok()?;
    let levels = outputs.get(output)?.get("levels")?.as_object()?;
    levels
        .values()
        .filter_map(serde_json::Value::as_array)
        .flatten()
        .find(|layer| layer.get("namespace").and_then(serde_json::Value::as_str) == Some(namespace))
        .and_then(|layer| {
            Some((
                layer.get("x").and_then(serde_json::Value::as_i64)? as i32,
                layer.get("y").and_then(serde_json::Value::as_i64)? as i32,
            ))
        })
}

/// Where a layer surface of ours sits on the screen, so a position inside the
/// page can be compared with one outside it.
pub fn layer_origin(namespace: &str) -> Option<(i32, i32)> {
    let reply = request("j/layers")?;
    let outputs: serde_json::Value = serde_json::from_str(&reply).ok()?;
    for (_, output) in outputs.as_object()? {
        for (_, layers) in output.get("levels")?.as_object()? {
            for layer in layers.as_array()? {
                if layer.get("namespace").and_then(serde_json::Value::as_str) == Some(namespace) {
                    return Some((
                        layer.get("x").and_then(serde_json::Value::as_i64)? as i32,
                        layer.get("y").and_then(serde_json::Value::as_i64)? as i32,
                    ));
                }
            }
        }
    }
    None
}

/// Pulls a special workspace up, or puts it away if it is already up.
pub fn toggle_special(name: &str) {
    dispatch(&format!("togglespecialworkspace {name}"));
}

pub fn dispatch(command: &str) {
    let _ = request(&format!("/dispatch {command}"));
}

/// Sets one of the compositor's options for as long as it is running. Nothing
/// is written to the config, so a reload puts back what it says.
pub fn keyword(name: &str, value: &str) {
    let _ = request(&format!("/keyword {name} {value}"));
}

/// Reads the config again, which undoes every keyword set above.
pub fn reload() {
    let _ = request("/reload");
}

/// A compositor option's value as a whole number, which is what the ones
/// that are switches are.
pub fn option(name: &str) -> Option<i64> {
    let reply = request(&format!("j/getoption {name}"))?;
    serde_json::from_str::<serde_json::Value>(&reply).ok()?.get("int")?.as_i64()
}
