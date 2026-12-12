//! Project the compositor replies into one desktop snapshot. Large client
//! lists contain titles, process details and metadata that the bar never uses.

use serde::Deserialize;
use serde_json::Value;

use super::{Active, Special, State, View, Workspace, keyboard, outputs, request};

#[derive(Default, Deserialize)]
struct Location {
    id: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Client {
    workspace: Option<Location>,
    mapped: bool,
    hidden: bool,
    floating: bool,
    // Older versions can report a non-numeric mode.
    fullscreen: Value,
}

fn query<T: serde::de::DeserializeOwned>(command: &str) -> Option<T> {
    serde_json::from_str(&request(command)?).ok()
}

pub fn read_state() -> State {
    snapshot().0
}

/// A partial snapshot can still paint the shell. Do not rely on it as the
/// only source of state until an unrelated event happens to arrive.
pub(super) fn snapshot() -> (State, bool) {
    let spaces = query("j/workspaces");
    let focused = query::<Location>("j/activeworkspace").and_then(|workspace| workspace.id);
    let active = query("j/activewindow");
    let monitors = outputs::read();
    let clients = query::<Vec<Client>>("j/clients");
    let keyboard = keyboard::read();
    let complete = spaces.is_some()
        && focused.is_some()
        && active.is_some()
        && monitors.is_some()
        && clients.is_some()
        && keyboard.is_some();
    let mut state = State {
        active: active.unwrap_or_default(),
        keyboard: keyboard.unwrap_or_default(),
        view: View { workspace: focused.unwrap_or(1), special: String::new() },
        ..State::default()
    };
    state.classify_outputs(monitors.unwrap_or_default(), clients.as_deref().unwrap_or_default());
    state.set_workspaces(spaces.unwrap_or_default());
    (state, complete)
}

impl State {
    fn set_workspaces(&mut self, spaces: Vec<Workspace>) {
        for mut workspace in spaces {
            if workspace.id > 0 {
                workspace.focused = workspace.id == self.view.workspace;
                self.workspaces.push(workspace);
            } else if workspace.id < 0 && workspace.windows > 0 {
                let name = workspace.name.trim_start_matches("special:");
                self.specials.push(Special {
                    open: !name.is_empty() && name == self.view.special,
                    windows: workspace.windows,
                    name: name.into(),
                });
            }
        }
        self.workspaces.sort_by_key(|workspace| workspace.id);
    }

    /// A maximised client hides the desktop. Only the fullscreen bit also
    /// hides the bar. Evaluate both policies from the same visible clients.
    fn classify_outputs(&mut self, monitors: Vec<outputs::Output>, clients: &[Client]) {
        let mut covered = Vec::new();
        let mut fullscreen = Vec::new();
        for client in clients {
            if !client.mapped || client.hidden {
                continue;
            }
            let Some(id) = client.workspace.as_ref().and_then(|workspace| workspace.id) else { continue };
            let mode = client.fullscreen.as_i64().unwrap_or_default();
            if !client.floating || mode > 0 {
                covered.push(id);
            }
            if mode & 2 != 0 {
                fullscreen.push(id);
            }
        }
        for monitor in monitors {
            let focused = monitor.focused.as_bool() == Some(true);
            if focused && let Some(name) = monitor.special_workspace.get("name").and_then(Value::as_str) {
                self.view.special = name.trim_start_matches("special:").into();
            }
            let showing = monitor.workspaces();
            let Value::String(name) = monitor.name else { continue };
            let has = |ids: &[i64]| showing.iter().flatten().any(|workspace| ids.contains(workspace));
            if !has(&covered) {
                self.desktops.push(name.clone());
            }
            if has(&fullscreen) {
                self.fullscreen.push(name.clone());
                self.focused_fullscreen |= focused;
            }
            self.outputs.push(name);
        }
    }
}

/// Title events also carry the next opportunity to notice a keyboard lock
/// change. Skip the much larger workspace, client and monitor replies.
pub(super) fn refresh_title(last: &mut State) -> bool {
    let active: Active = query("j/activewindow").unwrap_or_default();
    let keyboard = keyboard::read().unwrap_or_default();
    if active == last.active && keyboard == last.keyboard {
        return false;
    }
    last.active = active;
    last.keyboard = keyboard;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop(monitors: &[Value], clients: &[Value]) -> State {
        let clients = clients.iter().map(|value| serde_json::from_value(value.clone()).unwrap()).collect::<Vec<_>>();
        let mut state = State::default();
        let monitors = monitors.iter().map(|value| serde_json::from_value(value.clone()).unwrap()).collect();
        state.classify_outputs(monitors, &clients);
        state
    }

    #[test]
    fn ordinary_and_special_workspaces_follow_the_same_focused_output() {
        let mut output = monitor("DP-1", 3, -95);
        output["focused"] = true.into();
        output["specialWorkspace"]["name"] = "special:music".into();
        let mut state = desktop(&[output], &[]);
        state.view.workspace = 3;
        let listing = r#"[{"id":3,"windows":1},{"id":1},{"id":-95,"name":"special:music","windows":2},{"id":-99,"windows":0},{"id":0}]"#;
        state.set_workspaces(serde_json::from_str(listing).unwrap());
        assert_eq!(state.outputs, ["DP-1"]);
        assert_eq!(state.workspaces.iter().map(|w| (w.id, w.focused)).collect::<Vec<_>>(), [(1, false), (3, true)]);
        assert_eq!(state.specials, [Special { name: "music".into(), open: true, windows: 2 }]);
    }

    fn monitor(name: &str, workspace: i64, special: i64) -> serde_json::Value {
        serde_json::json!({ "name": name, "activeWorkspace": { "id": workspace }, "specialWorkspace": { "id": special } })
    }

    fn window(workspace: i64, floating: bool, fullscreen: i64) -> serde_json::Value {
        serde_json::json!({ "workspace": { "id": workspace }, "floating": floating, "fullscreen": fullscreen, "mapped": true, "hidden": false })
    }

    #[test]
    fn fullscreen_on_another_output_does_not_take_the_launcher() {
        let mut monitors = [monitor("eDP-1", 1, 0), monitor("DP-2", 4, 0)];
        let clients = [window(4, false, 2)];
        monitors[0]["focused"] = true.into();
        assert!(!desktop(&monitors, &clients).focused_fullscreen);
        monitors[0]["focused"] = false.into();
        monitors[1]["focused"] = true.into();
        assert!(desktop(&monitors, &clients).focused_fullscreen);
        assert!(!desktop(&monitors, &[]).focused_fullscreen);
    }

    #[test]
    fn only_a_window_filling_the_screen_counts_as_taking_it() {
        let monitors = [monitor("eDP-1", 1, 0), monitor("DP-2", 4, 0)];
        assert_eq!(desktop(&monitors, &[]).fullscreen, [] as [&str; 0]);

        // The distinction the launcher turns on: a tiled window covers the
        // desktop but is not somebody asking for the screen.
        assert_eq!(desktop(&monitors, &[window(1, false, 0)]).fullscreen, [] as [&str; 0]);
        assert_eq!(desktop(&monitors, &[window(1, false, 2)]).fullscreen, ["eDP-1"]);
        // A fullscreen window is counted whether or not it floats.
        assert_eq!(desktop(&monitors, &[window(4, true, 2)]).fullscreen, ["DP-2"]);
        // A maximised one leaves the bar in view, and is not.
        assert_eq!(desktop(&monitors, &[window(4, false, 1)]).fullscreen, [] as [&str; 0]);
        assert_eq!(desktop(&monitors, &[window(4, false, 3)]).fullscreen, ["DP-2"]);
        // One screen taken says nothing about the other.
        assert_eq!(desktop(&monitors, &[window(4, false, 2)]).fullscreen, ["DP-2"]);

        // On a special workspace pulled up over the one in front.
        let pulled_up = [monitor("eDP-1", 1, -98)];
        assert_eq!(desktop(&pulled_up, &[window(-98, false, 2)]).fullscreen, ["eDP-1"]);

        // Not yet mapped, or hidden behind another: neither is on screen.
        let unmapped = serde_json::json!({ "workspace": { "id": 1 }, "floating": false, "fullscreen": 2, "mapped": false, "hidden": false });
        let hidden = serde_json::json!({ "workspace": { "id": 1 }, "floating": false, "fullscreen": 2, "mapped": true, "hidden": true });
        assert_eq!(desktop(&monitors, &[unmapped, hidden]).fullscreen, [] as [&str; 0]);
    }

    #[test]
    fn a_desktop_is_seen_until_something_is_tiled_or_fullscreen_on_it() {
        let monitors = [monitor("eDP-1", 1, 0), monitor("DP-2", 4, 0)];
        assert_eq!(desktop(&monitors, &[]).desktops, ["eDP-1", "DP-2"]);
        // A floating window leaves the desktop in view; a tiled one does not.
        assert_eq!(desktop(&monitors, &[window(1, true, 0), window(4, false, 0)]).desktops, ["eDP-1"]);
        // A floating window gone fullscreen covers it like any other.
        assert_eq!(desktop(&monitors, &[window(1, true, 2)]).desktops, ["DP-2"]);
        // What is on a workspace nobody is looking at covers nothing.
        assert_eq!(desktop(&monitors, &[window(7, false, 0)]).desktops, ["eDP-1", "DP-2"]);
    }

    #[test]
    fn a_special_workspace_pulled_up_lies_on_the_desktop_too() {
        let scratchpad = window(-98, false, 0);
        assert_eq!(desktop(&[monitor("eDP-1", 1, -98)], std::slice::from_ref(&scratchpad)).desktops, [] as [&str; 0]);
        assert_eq!(desktop(&[monitor("eDP-1", 1, 0)], &[scratchpad]).desktops, ["eDP-1"]);
    }

    #[test]
    fn a_window_that_is_not_on_screen_covers_nothing() {
        let mut unmapped = window(1, false, 0);
        unmapped["mapped"] = false.into();
        let mut hidden = window(1, false, 0);
        hidden["hidden"] = true.into();
        assert_eq!(desktop(&[monitor("eDP-1", 1, 0)], &[unmapped, hidden]).desktops, ["eDP-1"]);
    }
}
