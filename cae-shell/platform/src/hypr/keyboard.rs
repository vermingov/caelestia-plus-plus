//! Keyboard state and keyboard layout labels.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

use super::{Keyboard, request};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Devices {
    keyboards: Vec<Keys>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Keys {
    main: bool,
    #[serde(rename = "active_keymap")]
    active_keymap: String,
    caps_lock: bool,
    num_lock: bool,
}

pub(super) fn read() -> Option<Keyboard> {
    parse(&request("j/devices")?)
}

fn parse(devices: &str) -> Option<Keyboard> {
    let devices = serde_json::from_str::<Devices>(devices).ok()?;
    let keyboards = &devices.keyboards;
    let Some(keys) = keyboards.iter().find(|k| k.main).or_else(|| keyboards.first()) else {
        return Some(Keyboard::default());
    };
    Some(Keyboard { layout: short_layout(&keys.active_keymap), caps_lock: keys.caps_lock, num_lock: keys.num_lock })
}

/// Turns what Hyprland calls the layout — "Danish", "English (US)" — into the
/// two-letter code the bar has room for.
///
/// X11 ships the mapping, so it is read rather than guessed at: a hard-coded
/// table would be wrong for exactly the layouts nobody testing it uses.
fn short_layout(keymap: &str) -> String {
    if keymap.is_empty() {
        return String::new();
    }
    match layout_codes().get(keymap) {
        Some(code) => code.to_uppercase(),
        None => keymap.chars().take(2).flat_map(char::to_uppercase).collect(),
    }
}

/// Description to code, from the xkb rules list. Built once.
fn layout_codes() -> &'static HashMap<String, String> {
    static CODES: OnceLock<HashMap<String, String>> = OnceLock::new();
    CODES.get_or_init(|| {
        let mut codes = HashMap::new();
        let Ok(list) = std::fs::read_to_string("/usr/share/X11/xkb/rules/base.lst") else {
            return codes;
        };

        // The file is sections headed by `! layout`, `! variant` and so on.
        // Only the first two say anything about what a keymap is called.
        let mut section = "";
        for line in list.lines() {
            if let Some(name) = line.strip_prefix("! ") {
                section = name.trim();
                continue;
            }
            let Some((code, description)) = line.trim().split_once(char::is_whitespace) else {
                continue;
            };
            let description = description.trim();
            match section {
                // "  dk    Danish"
                "layout" => {
                    codes.insert(description.to_string(), code.to_string());
                }
                // "  chr   us: Cherokee" — the variant is shown as its base
                // layout, which is what the key actually types as.
                "variant" => {
                    if let Some((base, variant)) = description.split_once(':') {
                        codes.entry(variant.trim().to_string()).or_insert_with(|| base.trim().to_string());
                    }
                }
                _ => {}
            }
        }
        codes
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_main_keyboard_supplies_locks_and_layout() {
        let reply = r#"{"mice":[{"name":"mouse"}],"keyboards":[{"capsLock":true},{"main":true,"active_keymap":"Klingon","numLock":true}]}"#;
        assert_eq!(parse(reply).unwrap(), Keyboard { layout: "KL".into(), caps_lock: false, num_lock: true });
        assert!(parse(r#"{"keyboards":[{"capsLock":true}]}"#).unwrap().caps_lock);
        assert_eq!(parse("invalid"), None);
    }

    #[test]
    fn a_known_layout_becomes_its_code() {
        // Read from the machine's own xkb list, so this only asserts what the
        // file actually says.
        if layout_codes().is_empty() {
            return; // no xkb data installed; nothing to assert against
        }
        assert_eq!(short_layout("Danish"), "DK");
        assert_eq!(short_layout("English (US)"), "US");
    }

    #[test]
    fn an_unknown_layout_falls_back_to_its_first_letters() {
        assert_eq!(short_layout("Klingon"), "KL");
    }

    #[test]
    fn no_keyboard_is_no_label() {
        assert_eq!(short_layout(""), "");
    }
}
