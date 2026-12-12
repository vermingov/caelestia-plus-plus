//! Keep the editable state and its generated Lua together. Only edits go
//! through the live compositor. Reads and shortcut migration stay offline.

use std::collections::BTreeMap;
use std::path::PathBuf;
use redcommon::json::{self, Json};

use super::{home, nested_config, parse_cli_value, send, Value};
use crate::cmd::files;

pub(super) mod shortcuts;

const BIND_FLAGS: [&str; 5] = ["locked", "release", "repeat", "mouse", "non_consuming"];
const MONITOR_KEYS: [&str; 7] = ["mode", "position", "scale", "transform", "vrr", "disabled", "mirror"];

fn state_path() -> PathBuf {
    home().join(".config/caelestia/hyprmod-overrides.json")
}

fn generated_path() -> PathBuf {
    home().join(".config/caelestia/hyprmod-overrides.lua")
}

/// Everything the settings UI can change that is not a curated knob.
#[derive(Default)]
struct State {
    options: BTreeMap<String, Value>,
    binds: Vec<Bind>,
    monitors: BTreeMap<String, BTreeMap<String, Value>>,
    primary: String,
}

#[derive(Clone)]
struct Bind {
    combo: String,
    kind: String,
    value: String,
    flags: Vec<String>,
}

impl Bind {
    fn to_json(&self) -> Json {
        json::obj([
            ("combo", json::s(self.combo.clone())),
            ("kind", json::s(self.kind.clone())),
            ("value", json::s(self.value.clone())),
            ("flags", Json::Arr(self.flags.iter().map(|f| json::s(f.clone())).collect())),
        ])
    }
}

// Older files may omit fields that now have defaults. Refuse an edit if
// serializing the current state would remove or change anything supplied.
fn preserves(input: &Json, output: &Json) -> bool {
    match (input, output) {
        (Json::Obj(before), Json::Obj(after)) => before.iter().all(|(key, value)| {
            after.get(key).is_some_and(|kept| preserves(value, kept))
        }),
        (Json::Arr(before), Json::Arr(after)) => before.len() == after.len()
            && before.iter().zip(after).all(|(a, b)| preserves(a, b)),
        _ => input == output,
    }
}

impl State {
    fn read() -> Result<Json, String> {
        let path = state_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => json::parse(&text).ok_or_else(|| format!("invalid overrides in {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Json::Obj(BTreeMap::new())),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    fn load() -> Result<State, String> {
        Self::for_edit(&Self::read()?).ok_or_else(|| format!("unsupported overrides in {}", state_path().display()))
    }

    fn for_edit(parsed: &Json) -> Option<State> {
        let state = Self::from_json(parsed);
        preserves(parsed, &state.to_json()).then_some(state)
    }

    fn from_json(parsed: &Json) -> State {
        let mut state = State::default();
        if let Some(Json::Obj(options)) = parsed.get("options") {
            for (name, value) in options {
                if let Some(value) = Value::from_json(value) {
                    state.options.insert(name.clone(), value);
                }
            }
        }
        if let Some(Json::Arr(binds)) = parsed.get("binds") {
            for bind in binds {
                let (Some(combo), Some(kind), Some(value)) =
                    (bind.str_field("combo"), bind.str_field("kind"), bind.str_field("value"))
                else {
                    continue;
                };
                let flags = match bind.get("flags") {
                    Some(Json::Arr(flags)) => flags
                        .iter()
                        .filter_map(|f| match f {
                            Json::Str(s) => Some(s.clone()),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                state.binds.push(Bind {
                    combo: combo.to_string(),
                    kind: kind.to_string(),
                    value: value.to_string(),
                    flags,
                });
            }
        }
        if let Some(Json::Obj(monitors)) = parsed.get("monitors") {
            for (name, spec) in monitors {
                let mut fields = BTreeMap::new();
                for key in MONITOR_KEYS {
                    if let Some(value) = spec.get(key).and_then(Value::from_json) {
                        if value != Value::Str(String::new()) {
                            fields.insert(key.to_string(), value);
                        }
                    }
                }
                state.monitors.insert(name.clone(), fields);
            }
        }
        state.primary = parsed.str_field("primary").unwrap_or("").to_string();
        state
    }

    fn binds_json(&self) -> Json {
        Json::Arr(self.binds.iter().map(Bind::to_json).collect())
    }

    fn remove_bind(&mut self, index: usize, expected: Option<&str>) -> Result<(), String> {
        let current = self.binds.get(index).ok_or("bind index out of range")?;
        if expected.is_some_and(|text| json::parse(text) != Some(current.to_json())) {
            return Err("The shortcut list changed. Select the shortcut again.".into());
        }
        self.binds.remove(index);
        Ok(())
    }

    fn to_json(&self) -> Json {
        let options: BTreeMap<String, Json> =
            self.options.iter().map(|(k, v)| (k.clone(), v.to_json())).collect();
        let monitors: BTreeMap<String, Json> = self
            .monitors
            .iter()
            .map(|(name, spec)| {
                let fields: BTreeMap<String, Json> =
                    spec.iter().map(|(k, v)| (k.clone(), v.to_json())).collect();
                (name.clone(), Json::Obj(fields))
            })
            .collect();

        json::obj([
            ("options", Json::Obj(options)),
            ("binds", self.binds_json()),
            ("monitors", Json::Obj(monitors)),
            ("primary", json::s(self.primary.clone())),
        ])
    }

    fn apply(&self, command: &str) -> Result<(), String> {
        let path = state_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let native = self.binds.iter().any(|b| b.kind == "global" && b.value.starts_with("caelestia:"))
            && shortcuts::native().unwrap_or(false);
        files::save_overrides(&path, &self.to_json().dump(), &generated_path(), &self.lua(native))
            .map_err(|e| format!("cannot save Hyprland overrides: {e}"))?;
        send(command).map(|_| ())
    }

    /// The whole override set as one Lua file. Rewritten from scratch every
    /// time, so a removed override leaves nothing behind.
    fn lua(&self, native: bool) -> String {
        let mut lines =
            vec!["-- Generated by Caelestia++ settings; do not edit by hand."
                .to_string()];

        for (name, value) in &self.options {
            lines.push(format!("hl.config({})", nested_config(name, value)));
        }
        for (name, spec) in &self.monitors {
            lines.push(monitor_lua(name, spec));
        }
        if !self.primary.is_empty() {
            lines.push(format!(
                "hl.workspace_rule({{ workspace = \"1\", monitor = {}, default = true }})",
                Value::Str(self.primary.clone()).to_lua()
            ));
        }
        for bind in &self.binds {
            lines.push(bind_lua(bind, native));
        }

        lines.join("\n") + "\n"
    }
}

fn monitor_lua(name: &str, spec: &BTreeMap<String, Value>) -> String {
    let mut fields = vec![format!("output = {}", Value::Str(name.to_string()).to_lua())];
    // Written in the order Hyprland documents them, not alphabetically.
    for key in MONITOR_KEYS {
        if let Some(value) = spec.get(key) {
            fields.push(format!("{key} = {}", value.to_lua()));
        }
    }
    format!("hl.monitor({{ {} }})", fields.join(", "))
}

fn bind_lua(bind: &Bind, native: bool) -> String {
    let quoted = |text: &str| json::s(text.to_string()).dump();
    let exec = |command: &str| format!("hl.dsp.exec_cmd({})", quoted(command));
    let action = match bind.kind.as_str() {
        "exec" => exec(&bind.value),
        "global" => {
            let command = if native { shortcuts::command(&bind.value) } else { None };
            command.as_deref().map_or_else(|| format!("hl.dsp.global({})", quoted(&bind.value)), exec)
        }
        _ => bind.value.clone(), // raw Lua
    };
    let mut flags: Vec<&String> = bind.flags.iter().filter(|f| BIND_FLAGS.contains(&f.as_str())).collect();
    flags.sort();
    flags.dedup();
    if flags.is_empty() {
        return format!("hl.bind({}, {action})", quoted(&bind.combo));
    }
    let table: Vec<String> = flags.iter().map(|f| format!("{f} = true")).collect();
    format!("hl.bind({}, {action}, {{ {} }})", quoted(&bind.combo), table.join(", "))
}

pub(super) fn list(binds_only: bool) -> Result<(), String> {
    let state = State::from_json(&State::read()?);
    let data = if binds_only { state.binds_json() } else { state.to_json() };
    println!("{}", data.dump());
    Ok(())
}

pub(super) fn set_option(name: &str, raw: &str) -> Result<(), String> {
    let value = parse_cli_value(raw);
    let mut state = State::load()?;
    state.options.insert(name.to_string(), value);
    state.apply(&format!("eval hl.config({})", nested_config(name, &state.options[name])))
}

pub(super) fn unset_option(name: &str) -> Result<(), String> {
    let mut state = State::load()?;
    state.options.remove(name);
    state.apply("reload")
}

pub(super) fn set_monitor(name: &str, raw: &str) -> Result<(), String> {
    let parsed = json::parse(raw).ok_or("monitor spec must be JSON")?;
    let Json::Obj(spec) = &parsed else { return Err("monitor spec must be a JSON object".into()) };

    let mut fields = BTreeMap::new();
    for key in MONITOR_KEYS {
        if let Some(value) = spec.get(key).and_then(Value::from_json) {
            if value != Value::Str(String::new()) {
                fields.insert(key.to_string(), value);
            }
        }
    }
    let mut state = State::load()?;
    state.monitors.insert(name.to_string(), fields);
    state.apply(&format!("eval {}", monitor_lua(name, &state.monitors[name])))
}

pub(super) fn del_monitor(name: &str) -> Result<(), String> {
    let mut state = State::load()?;
    state.monitors.remove(name);
    state.apply("reload")
}

pub(super) fn set_primary(name: &str) -> Result<(), String> {
    let mut state = State::load()?;
    state.primary = name.to_string();
    state.apply("reload")
}

pub(super) fn add_bind(combo: &str, kind: &str, value: &str, flags: &str) -> Result<(), String> {
    if !["exec", "global", "lua"].contains(&kind) {
        return Err("kind must be exec, global or lua".into());
    }
    let mut state = State::load()?;
    state.binds.push(Bind {
        combo: combo.to_string(),
        kind: kind.to_string(),
        value: value.to_string(),
        flags: flags.split(',').filter(|f| !f.is_empty()).map(str::to_string).collect(),
    });
    state.apply("reload")
}

pub(super) fn del_bind(index: &str, expected: Option<&str>) -> Result<(), String> {
    let mut state = State::load()?;
    let index: usize = index.parse().map_err(|_| "bind index out of range".to_string())?;
    state.remove_bind(index, expected)?;
    state.apply("reload")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queued_removal_checks_the_same_row_that_will_be_written() {
        let item = r#"{"combo":"SUPER + L","kind":"exec","value":"lock","flags":["locked"]}"#;
        let mut state = State::from_json(&json::parse(&format!(r#"{{"binds":[{item},{item}]}}"#)).unwrap());
        for stale in ["{".into(), item.replace("locked", "release"), item.replace("SUPER", "ALT")] {
            assert!(state.remove_bind(0, Some(&stale)).is_err());
            assert_eq!(state.binds.len(), 2);
        }
        state.remove_bind(1, Some(item)).unwrap();
        assert!(state.remove_bind(1, Some(item)).is_err());
        state.remove_bind(0, None).unwrap();
        assert!(state.binds.is_empty());
    }

    #[test]
    fn edits_accept_missing_defaults_but_never_drop_saved_values() {
        let old = r#"{"binds":[{"combo":"SUPER, T","kind":"exec","value":"kitty"}]}"#;
        let state = State::for_edit(&json::parse(old).unwrap()).unwrap();
        assert_eq!(state.binds[0].value, "kitty");
        for bad in ["{", "[]", "null", r#"{"options":{"key":{}}}"#, r#"{"binds":[{}]}"#,
                    r#"{"monitors":{"A":{"unknown":true}}}"#, r#"{"unknown":"preserve"}"#] {
            assert!(json::parse(bad).as_ref().and_then(State::for_edit).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_bind_names_its_action_and_only_the_flags_hyprland_knows() {
        let exec = Bind {
            combo: "SUPER, T".into(),
            kind: "exec".into(),
            value: "kitty".into(),
            flags: vec!["repeat".into(), "nonsense".into(), "locked".into()],
        };
        assert_eq!(
            bind_lua(&exec, false),
            "hl.bind(\"SUPER, T\", hl.dsp.exec_cmd(\"kitty\"), { locked = true, repeat = true })"
        );

        let raw = Bind { combo: "SUPER, K".into(), kind: "lua".into(), value: "hl.dsp.killactive()".into(), flags: vec![] };
        assert_eq!(bind_lua(&raw, false), "hl.bind(\"SUPER, K\", hl.dsp.killactive())");
    }

    #[test]
    fn a_monitor_keeps_hyprlands_field_order() {
        let mut spec = BTreeMap::new();
        spec.insert("scale".to_string(), Value::Float(1.5));
        spec.insert("mode".to_string(), Value::Str("2560x1440@165".into()));
        spec.insert("position".to_string(), Value::Str("0x0".into()));
        assert_eq!(
            monitor_lua("DP-1", &spec),
            "hl.monitor({ output = \"DP-1\", mode = \"2560x1440@165\", position = \"0x0\", scale = 1.5 })"
        );
    }
}
