//! The compositor returns complete device and client records, including
//! display modes and process metadata. Keep only the fields used for layout.

use std::marker::PhantomData;

use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::request;

/// Derived structs also accept positional arrays. Hyprland's records
/// are objects, so an unrelated array must never become a display.
struct Record<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Record<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Object<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
            type Value = Record<T>;

            fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
                out.write_str("a compositor object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Record)
            }
        }

        input.deserialize_map(Object(PhantomData))
    }
}

/// A stray non-object should not hide other displays or windows. Only
/// malformed lists need to be decoded a second time.
fn records<T: serde::de::DeserializeOwned>(reply: &str) -> Option<Vec<T>> {
    if let Ok(rows) = serde_json::from_str::<Vec<Record<T>>>(reply) {
        return Some(rows.into_iter().map(|record| record.0).collect());
    }
    let raw: Vec<Value> = serde_json::from_str(reply).ok()?;
    Some(raw.into_iter().filter(Value::is_object).filter_map(|row| serde_json::from_value(row).ok()).collect())
}

pub(super) fn fullscreen(reply: &str) -> bool {
    #[derive(Deserialize)]
    struct Mode {
        fullscreen: Option<i64>,
    }
    let mode = match serde_json::from_str::<Record<Mode>>(reply) {
        Ok(record) => record.0.fullscreen,
        // Duplicate keys used to resolve to the last value.
        Err(_) => serde_json::from_str::<Value>(reply).ok().and_then(|row| row.get("fullscreen")?.as_i64()),
    };
    mode.is_some_and(|value| value > 1)
}

// Older compositors can omit fields or use a different type for one
// reading. Each consumer applies its own fallback for that field alone.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Output {
    pub name: Value,
    pub focused: Value,
    pub active_workspace: Value,
    pub special_workspace: Value,
    x: Value,
    y: Value,
    width: Value,
    height: Value,
    scale: Value,
}

pub(super) fn read() -> Option<Vec<Output>> {
    records(&request("j/monitors")?)
}

impl Output {
    pub fn workspaces(&self) -> [Option<i64>; 2] {
        let id = |space: &Value| space.get("id")?.as_i64();
        [id(&self.active_workspace), id(&self.special_workspace)]
    }

    fn geometry(self) -> Option<(String, i32, i32, i32, i32)> {
        let number = |value: Value| value.as_i64().unwrap_or(-1) as i32;
        let scale = self.scale.as_f64().filter(|scale| *scale > 0.0).unwrap_or(1.0);
        let logical = |value| (f64::from(number(value)) / scale).round() as i32;
        let Value::String(name) = self.name else { return None };
        Some((name, number(self.x), number(self.y), logical(self.width), logical(self.height)))
    }

    fn showing(self) -> Option<Showing> {
        let [active, special] = self.workspaces();
        let Value::String(name) = self.name else { return None };
        Some(Showing {
            name,
            x: self.x.as_i64().unwrap_or_default() as i32,
            y: self.y.as_i64().unwrap_or_default() as i32,
            workspace: special.filter(|id| *id != 0).or(active),
        })
    }
}

/// Read the current focus on demand without building mode and workspace lists.
pub fn focused_monitor() -> Option<String> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Focus {
        name: Value,
        focused: Value,
    }
    let monitors = records::<Focus>(&request("j/monitors")?)?;
    let found = monitors.into_iter().find(|monitor| monitor.focused.as_bool() == Some(true))?;
    if let Value::String(name) = found.name { Some(name) } else { None }
}

/// Hyprland reports physical dimensions. GDK matches each output using
/// its logical size, rounded after dividing by the fractional scale.
pub fn monitors() -> Vec<(String, i32, i32, i32, i32)> {
    read().unwrap_or_default().into_iter().filter_map(Output::geometry).collect()
}

/// Keep the output origin and active workspace from the same compositor reply.
pub struct Showing {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub workspace: Option<i64>,
}

pub fn showing() -> Vec<Showing> {
    read().unwrap_or_default().into_iter().filter_map(Output::showing).collect()
}

/// Where a window is, for anything that has to line up with one: the
/// screenshot picker snaps its selection to whatever is under the pointer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Window {
    /// In the compositor's own coordinates, which span every screen.
    pub at: (i32, i32),
    pub size: (i32, i32),
    pub workspace: i64,
    pub floating: bool,
    pub pinned: bool,
    pub fullscreen: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Client {
    mapped: Value,
    hidden: Value,
    floating: Value,
    pinned: Value,
    fullscreen: Value,
    at: Value,
    size: Value,
    workspace: Value,
}

impl Client {
    fn visible(self) -> Option<Window> {
        if self.mapped.as_bool() != Some(true) || self.hidden.as_bool() == Some(true) {
            return None;
        }
        let pair = |values: &Value| Some((values.get(0)?.as_i64()? as i32, values.get(1)?.as_i64()? as i32));
        let size = pair(&self.size)?;
        (size.0 > 0 && size.1 > 0).then_some(Window {
            at: pair(&self.at)?,
            size,
            workspace: self.workspace.get("id")?.as_i64()?,
            floating: self.floating.as_bool().unwrap_or_default(),
            pinned: self.pinned.as_bool().unwrap_or_default(),
            fullscreen: self.fullscreen.as_i64().unwrap_or_default() > 0,
        })
    }
}

/// Pinned windows come first, then fullscreen, then floating. Preserve
/// the compositor's order among windows in the same group.
pub fn windows() -> Vec<Window> {
    let Some(clients) = request("j/clients").and_then(|reply| records(&reply)) else { return Vec::new() };
    let mut windows: Vec<_> = clients.into_iter().filter_map(Client::visible).collect();
    windows.sort_by_key(|window| (!window.pinned, !window.fullscreen, !window.floating));
    windows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_object_fields_identify_windows_and_displays() {
        assert!(fullscreen(r#"{"fullscreen":0,"fullscreen":2}"#));
        assert!(!fullscreen("[2]"));
        let rows = records::<Output>(r#"[["fake", true], {"name":"DP-1"}]"#).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "DP-1");
    }

    #[test]
    fn picker_tracks_the_workspace_covering_each_output() {
        let output: Output = serde_json::from_str(
            r#"{"name":"DP-1","x":-1920,"y":32,"activeWorkspace":{"id":4},"specialWorkspace":{"id":-3}}"#,
        )
        .unwrap();
        let fallback = Output {
            name: output.name.clone(),
            active_workspace: output.active_workspace.clone(),
            special_workspace: serde_json::json!({"id":0}),
            ..Default::default()
        };
        let shown = output.showing().unwrap();
        assert_eq!((shown.x, shown.y, shown.workspace), (-1920, 32, Some(-3)));
        assert_eq!(fallback.showing().unwrap().workspace, Some(4));
    }

    #[test]
    fn geometry_converts_physical_size_without_scaling_the_origin() {
        let outputs = records::<Output>(r#"[null,{"name":"wide","width":3440,"height":1440,"x":-2580,"y":16,"scale":1.33333333},{"name":"next","width":800,"height":600,"scale":0}]"#).unwrap();
        let sizes: Vec<_> = outputs.into_iter().filter_map(Output::geometry).collect();
        assert_eq!(sizes, [("wide".into(), -2580, 16, 2580, 1080), ("next".into(), -1, -1, 800, 600)]);
    }
}
