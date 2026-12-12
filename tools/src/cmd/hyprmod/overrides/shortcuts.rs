//! Only Caelestia's own global shortcuts change when the session moves
//! between Quickshell and the native shell. Their saved values stay global.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::{generated_path, home, state_path, State, BIND_FLAGS};
use redcommon::json::{self, Json};

pub(super) fn native() -> io::Result<bool> {
    let execs = fs::read_to_string(home().join(".config/hypr/hyprland/execs.lua"))?;
    Ok(execs.lines().any(|line| {
        line.trim_start()
            .starts_with("-- cae starts from cae-shell.service now:")
    }))
}

fn installed(program: &str) -> PathBuf {
    if let Some(bin) = std::env::var_os("XDG_BIN_HOME").filter(|dir| !dir.is_empty()) {
        return PathBuf::from(bin).join(program);
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name(program);
        if sibling.is_file() {
            return sibling;
        }
    }
    home().join(".local/bin").join(program)
}

/// Match standalone.py's shell quoting. The renderer quotes the Lua string.
fn quote(path: &str) -> String {
    if path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b))
    {
        return path.to_string();
    }
    format!("'{}'", path.replace('\'', "'\"'\"'"))
}

pub(super) fn command(global: &str) -> Option<String> {
    static VERBS: OnceLock<Json> = OnceLock::new();
    let verb = global.strip_prefix("caelestia:")?;
    let verbs = VERBS
        .get_or_init(|| json::parse(include_str!("../../../../../shared/shell-actions.json")).expect("shell actions"));
    let command = verbs.str_field(verb)?;
    let (program, args) = command.split_once(' ')?;
    let path = installed(program);
    if !path.is_file() {
        return Some(command.to_string());
    }
    let path = std::path::absolute(path).ok()?;
    Some(format!("{} {args}", quote(path.to_str()?)))
}

/// Ordinary settings reads tolerate missing fields. A migration must prove
/// that it understands the entire saved state and the exact generated file.
fn replacement(data: &str, current: &[u8], native: bool) -> Option<String> {
    let parsed = json::parse(data)?;
    let state = State::from_json(&parsed);
    if state.binds.is_empty()
        || state.to_json() != parsed
        || state.binds.iter().any(|bind| {
            !matches!(bind.kind.as_str(), "exec" | "global" | "lua")
                || bind.flags.iter().any(|flag| !BIND_FLAGS.contains(&flag.as_str()))
        })
    {
        return None;
    }
    if state.lua(!native).as_bytes() != current {
        return None;
    }
    let next = state.lua(native);
    (next.as_bytes() != current).then_some(next)
}

fn regular(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.nlink() == 1 => Ok(Some(meta)),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// No compositor contact. A concurrent edit, a symlink, an unrecognized
/// schema or a hand-edited Lua file is left for its owner.
pub(in crate::cmd::hyprmod) fn sync() -> io::Result<()> {
    let (state, lua) = (state_path(), generated_path());
    let Some(_) = regular(&state)? else { return Ok(()) };
    let Some(_) = regular(&lua)? else { return Ok(()) };
    let native = match native() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    let data = fs::read(&state)?;
    let Ok(text) = std::str::from_utf8(&data) else {
        return Ok(());
    };
    let current = fs::read(&lua)?;
    let Some(next) = replacement(text, &current, native) else {
        return Ok(());
    };

    let pending = super::files::Pending::prepare(&lua, next.as_bytes())?;
    if regular(&state)?.is_none()
        || regular(&lua)?.is_none()
        || fs::read(&state)? != data
        || fs::read(&lua)? != current
    {
        return Ok(());
    }
    pending.publish()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: &str = r#"{
        "options":{},"monitors":{},"primary":"",
        "binds":[
            {"combo":"SUPER, L","kind":"global","value":"caelestia:launcher","flags":["release","locked"]},
            {"combo":"SUPER, F","kind":"global","value":"caelestia:unknown","flags":[]},
            {"combo":"SUPER, T","kind":"global","value":"other:launcher","flags":[]},
            {"combo":"SUPER, K","kind":"lua","value":"hl.dsp.global(\"caelestia:launcher\")","flags":[]},
            {"combo":"SUPER, E","kind":"exec","value":"caelestia:launcher","flags":[]}
        ]
    }"#;

    #[test]
    fn only_a_known_global_switches_and_undo_restores_the_original() {
        let state = State::from_json(&json::parse(SAVED).unwrap());
        let old = state.lua(false);
        let next = replacement(SAVED, old.as_bytes(), true).unwrap();
        let changed: Vec<_> = old.lines().zip(next.lines()).filter(|(a, b)| a != b).collect();
        assert_eq!(changed.len(), 1);
        assert!(changed[0].0.contains("hl.dsp.global(\"caelestia:launcher\")"));
        assert!(changed[0].1.contains("hl.dsp.exec_cmd("));
        assert!(changed[0].1.contains("cae-shell"));
        assert!(changed[0].1.ends_with("{ locked = true, release = true })"));
        assert!(replacement(SAVED, next.as_bytes(), true).is_none());
        assert_eq!(replacement(SAVED, next.as_bytes(), false), Some(old));
    }

    #[test]
    fn a_mismatch_or_unrecognized_schema_never_replaces_the_file() {
        let old = State::from_json(&json::parse(SAVED).unwrap()).lua(false);
        for bad in [
            "",
            "{}",
            "{invalid",
            &SAVED.replace("\"options\":{}", "\"options\":{},\"new\":true"),
            &SAVED.replace("\"lua\"", "\"another\""),
            &SAVED.replace("\"flags\":[]", "\"flags\":[\"future\"]"),
        ] {
            assert!(replacement(bad, old.as_bytes(), true).is_none());
        }
        assert!(replacement(SAVED, (old + "-- manual addition\n").as_bytes(), true).is_none());
    }

    #[test]
    fn executable_paths_are_quoted_before_lua_escaping() {
        assert_eq!(quote("/usr/bin/cae-shell"), "/usr/bin/cae-shell");
        assert_eq!(quote("/dir's $tools/cae-shell"), r#"'/dir'"'"'s $tools/cae-shell'"#);
    }
}
