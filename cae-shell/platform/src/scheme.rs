//! The colour scheme that is set, and setting parts of it.
//!
//! The CLI owns schemes: it writes what is set to a state file and rewrites
//! every themed config when that changes. Reading the file says what is set
//! without starting anything; changing it is asked of the CLI, detached,
//! because regenerating a palette outlasts any window that asked for it.

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Current {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub flavour: String,
    /// `dark` or `light`.
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub variant: String,
}

impl Current {
    pub fn is_dark(&self) -> bool {
        self.mode != "light"
    }
}

fn state_file() -> Option<PathBuf> {
    crate::paths::state_dir().map(|dir| dir.join("scheme.json"))
}

/// Lets the shell check for a new palette without parsing the full scheme.
pub fn revision() -> Option<u64> {
    Some(crate::paths::file_key(&std::fs::metadata(state_file()?).ok()?))
}

fn read<T: serde::de::DeserializeOwned>() -> Option<T> {
    serde_json::from_slice(&std::fs::read(state_file()?).ok()?).ok()
}

pub fn current() -> Current {
    read().unwrap_or_default()
}

#[derive(Deserialize)]
struct Palette<T> {
    colours: T,
}

/// The first five roles are picker swatches. The shell also needs text
/// over the primary accent. Use the same slots when decoding and drawing.
const ROLES: [&str; 6] = ["primary", "secondary", "tertiary", "error", "surface", "onPrimary"];

#[inline]
pub fn role_index(name: &str) -> Option<usize> {
    ROLES.iter().position(|key| *key == name)
}

#[derive(Default)]
pub(crate) struct Swatches([Value; ROLES.len()]);

/// Require an object. Read just the displayed roles, preserving the last
/// occurrence of each key as a full JSON map would.
impl<'de> Deserialize<'de> for Swatches {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        use serde::de::{IgnoredAny, MapAccess, Visitor};

        #[derive(Deserialize)]
        struct Name<'a>(#[serde(borrow)] std::borrow::Cow<'a, str>);

        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = Swatches;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a colour object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Swatches, M::Error> {
                let mut result = Swatches::default();
                while let Some(Name(key)) = map.next_key()? {
                    if let Some(i) = role_index(&key) {
                        result.0[i] = map.next_value()?;
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(result)
            }
        }
        input.deserialize_map(Fields)
    }
}

impl Swatches {
    pub(crate) fn colours(self) -> Vec<String> {
        self.0.into_iter().take(5).filter_map(|value| match value {
            Value::String(hex) => Some(hex),
            _ => None,
        }).collect()
    }
}

pub fn swatches() -> Option<[Value; ROLES.len()]> {
    Some(read::<Palette<Swatches>>()?.colours.0)
}

/// Move the colour strings out of the parsed map. Skip individual non-string
/// entries so a partially edited palette can still supply usable colours.
pub fn colours() -> Vec<(String, String)> {
    let Some(set) = read::<Palette<serde_json::Map<String, Value>>>() else { return Vec::new() };
    set.colours
        .into_iter()
        .filter_map(|(name, value)| match value {
            Value::String(hex) => Some((name, hex)),
            _ => None,
        })
        .collect()
}

/// Reading the accent alone skips the other colour values.
pub fn primary() -> Option<String> {
    #[derive(Deserialize)]
    struct Accent {
        primary: String,
    }
    Some(read::<Palette<Accent>>()?.colours.primary)
}

pub fn set_dark(dark: bool) {
    let mode = if dark { "dark" } else { "light" };
    let _ = std::process::Command::new("setsid").args(["-f", "caelestia", "scheme", "set", "-m", mode]).status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swatches_only_accept_objects_and_keep_the_last_value() {
        let input = r##"{"surface":"111","primary":"a","secondary":"b","tertiary":"c",
            "primary":"d","onPrimary":"#fff","error":[1],"unrelated":{"primary":"x"},
            "seco\u006edary":null}"##;
        let values = serde_json::from_str::<Swatches>(input).unwrap();
        assert_eq!(values.0[role_index("onPrimary").unwrap()], "#fff");
        assert_eq!(values.colours(), ["d", "c", "111"]);
        assert!(serde_json::from_str::<Swatches>(r#"["ffff00","884400"]"#).is_err());
    }

    #[test]
    fn the_state_file_is_read_for_what_is_set_and_not_for_its_colours() {
        let set: Current =
            serde_json::from_str(r#"{"name": "red", "flavour": "default", "mode": "light", "variant": "vibrant", "colours": {"primary": "ff5449"}}"#)
                .unwrap();
        assert_eq!((set.name.as_str(), set.variant.as_str()), ("red", "vibrant"));
        assert!(!set.is_dark());
        assert!(Current::default().is_dark(), "a desktop that says nothing is a dark one");
    }
}
