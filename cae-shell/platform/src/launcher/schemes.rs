//! The colour schemes the CLI knows about, with their palettes.
//!
//! `caelestia scheme list` returns every scheme and flavour with all of its
//! colours, which is what lets a row show real swatches rather than a name.
//! The launcher refreshes the list on source changes or a full refresh.

use std::collections::BTreeMap;
use std::process::Command;

use serde::Serialize;
use serde_json::Value;

use crate::scheme::Swatches;

#[derive(Clone, Serialize)]
pub struct Scheme {
    pub name: String,
    pub flavour: String,
    /// The handful of colours a row shows as swatches, `rrggbb`.
    pub swatches: Vec<String>,
    #[serde(skip)]
    pub haystack: String,
}

pub fn load() -> Vec<Scheme> {
    let Ok(output) = Command::new("caelestia").args(["scheme", "list"]).output() else {
        return Vec::new();
    };
    parse(&output.stdout)
}

type List = BTreeMap<String, BTreeMap<String, Swatches>>;

fn palettes(bytes: &[u8]) -> Option<List> {
    if let Ok(list) = serde_json::from_slice(bytes) {
        return Some(list);
    }
    // A malformed custom scheme should not hide the rest of the picker.
    let Value::Object(mut list) = serde_json::from_slice(bytes).ok()? else { return None };
    list.retain(|_, entry| entry.is_object());
    for flavours in list.values_mut().filter_map(Value::as_object_mut) {
        for palette in flavours.values_mut().filter(|value| !value.is_object()) {
            *palette = Value::Object(Default::default());
        }
    }
    serde_json::from_value(Value::Object(list)).ok()
}

fn parse(bytes: &[u8]) -> Vec<Scheme> {
    let Some(by_name) = palettes(bytes) else { return Vec::new() };
    let mut schemes = Vec::with_capacity(by_name.len());
    for (name, flavours) in by_name {
        let lower = name.to_lowercase();
        for (flavour, swatches) in flavours {
            schemes.push(Scheme {
                haystack: format!("{lower} {}", flavour.to_lowercase()),
                name: name.clone(),
                flavour,
                swatches: swatches.colours(),
            });
        }
    }
    // Preserve the combined name+flavour ordering even for prefix names.
    schemes.sort_by(|a, b| {
        a.name.bytes().chain(a.flavour.bytes()).cmp(b.name.bytes().chain(b.flavour.bytes()))
    });
    schemes
}

/// Which scheme is set now, as `name flavour` and the variant, so the list
/// can mark it.
pub fn current() -> (String, String) {
    let state = crate::scheme::current();
    if !state.name.is_empty() && !state.flavour.is_empty() && !state.mode.is_empty() && !state.variant.is_empty() {
        return (format!("{} {}", state.name.trim(), state.flavour.trim()), state.variant.trim().to_owned());
    }
    // Older CLIs may keep the active selection elsewhere.
    let Ok(output) = Command::new("caelestia").args(["scheme", "get", "-nfv"]).output() else {
        return (String::new(), String::new());
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.trim().lines();
    let name = lines.next().unwrap_or("").trim();
    let flavour = lines.next().unwrap_or("").trim();
    let variant = lines.next().unwrap_or("").trim();
    (format!("{name} {flavour}"), variant.to_string())
}

pub fn apply(name: &str, flavour: &str) {
    spawn(&["scheme", "set", "-n", name, "-f", flavour]);
}

pub fn apply_variant(variant: &str) {
    spawn(&["scheme", "set", "-v", variant]);
}

/// Detached: applying a scheme rewrites a dozen config files and restarts
/// nothing, but it takes long enough that waiting would hold the launcher
/// open past its close animation.
fn spawn(args: &[&str]) {
    crate::children::detached(Command::new("setsid").args(["-f", "caelestia"]).args(args));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_keeps_combined_order_and_skips_unusable_roles() {
        let rows = parse(br#"{
            "a":{"z":{"surface":"55","blue":"unused","primary":"11","error":false,"tertiary":"33"}},
            "ab":{"c":{"secondary":"22","primary":"11"}}
        }"#);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].haystack, "ab c");
        assert_eq!(rows[0].swatches, ["11", "22"]);
        assert_eq!(rows[1].haystack, "a z");
        assert_eq!(rows[1].swatches, ["11", "33", "55"]);
        assert!(parse(b"invalid").is_empty());
    }

    #[test]
    fn malformed_custom_schemes_do_not_hide_valid_rows() {
        let rows = parse(br#"{"broken":0,"valid":{"a":{"primary":"11"},"b":null}}"#);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].swatches, ["11"]);
        assert!(rows[1].swatches.is_empty());
    }

    #[test]
    fn reads_the_schemes_installed_on_this_machine() {
        let schemes = load();
        assert!(schemes.len() > 5, "found only {} schemes", schemes.len());
        assert!(schemes.iter().any(|s| s.name == "catppuccin"));
        // Every scheme should carry swatches, or rows render blank.
        assert!(schemes.iter().all(|s| !s.swatches.is_empty()));
    }

    #[test]
    fn knows_what_is_set_now() {
        let (scheme, variant) = current();
        assert!(!scheme.trim().is_empty(), "no current scheme reported");
        assert!(!variant.is_empty());
    }
}
