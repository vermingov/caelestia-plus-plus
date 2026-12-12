//! Read-only scheme discovery for the CLI and the launcher picker.
//! A missing palette lets the picker fall back to the Python CLI.

use std::collections::BTreeMap;
use std::path::Path;

use redcommon::json::{self, Json};

use super::{current, Colours, DYNAMIC};
use crate::{paths, sha256};

const DYNAMIC_FLAVOURS: [&str; 2] = ["default", "hard"];
const DYNAMIC_MODES: [&str; 2] = ["dark", "light"];

/// Every scheme name, sorted, with the generated one last — the same shape
/// the Python CLI prints, which lists the data directory and appends it.
pub fn names() -> Vec<String> {
    let mut names = paths::scheme_data_dir()
        .as_deref()
        .map(subdirectories)
        .unwrap_or_default();
    names.push(DYNAMIC.to_string());
    names
}

pub fn flavours(name: &str) -> Vec<String> {
    if name == DYNAMIC {
        return DYNAMIC_FLAVOURS.map(String::from).into();
    }
    match paths::scheme_data_dir() {
        Some(dir) => subdirectories(&dir.join(name)),
        None => Vec::new(),
    }
}

pub fn modes(name: &str, flavour: &str) -> Vec<String> {
    if name == DYNAMIC {
        return DYNAMIC_MODES.map(String::from).into();
    }
    let Some(dir) = paths::scheme_data_dir() else {
        return Vec::new();
    };
    modes_in(&dir.join(name).join(flavour))
}

fn modes_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut modes: Vec<String> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter_map(|path| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    modes.sort();
    modes
}

fn subdirectories(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A shipped scheme's colours, in file order.
pub(super) fn file_colours_ordered(name: &str, flavour: &str, mode: &str) -> Option<Colours> {
    read_colours(&paths::scheme_data_dir()?.join(name).join(flavour), mode)
}

fn read_colours(dir: &Path, mode: &str) -> Option<Colours> {
    let text = std::fs::read_to_string(dir.join(format!("{mode}.txt"))).ok()?;
    let colours: Colours = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|line| line.split_once(' '))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    (!colours.is_empty()).then_some(colours)
}

fn file_colours(dir: &Path, mode: &str) -> Option<Json> {
    let colours = read_colours(dir, mode)?;
    Some(Json::Obj(
        colours
            .into_iter()
            .map(|(key, value)| (key, Json::Str(value)))
            .collect(),
    ))
}

fn cached_dynamic_colours(base: &Path, flavour: &str, mode: &str) -> Option<Json> {
    let path = base.join(flavour).join(format!("{mode}.json"));
    let text = std::fs::read_to_string(path).ok()?;
    match json::parse(&text) {
        Some(Json::Obj(map)) if !map.is_empty() => Some(Json::Obj(map)),
        _ => None,
    }
}

/// The picker needs a complete set. Check the generated palettes before
/// opening the installed schemes, then reuse the same data directory.
pub fn all_colours() -> Option<Json> {
    let current = current()?;
    let hash = sha256::file_hex(&paths::wallpaper_thumbnail_path())?;
    let cache = paths::scheme_cache_dir().join(hash).join(&current.variant);
    let mut generated = BTreeMap::new();
    let mode = if DYNAMIC_MODES.contains(&current.mode.as_str()) {
        &current.mode
    } else {
        DYNAMIC_MODES[0]
    };
    for flavour in DYNAMIC_FLAVOURS {
        generated.insert(
            flavour.to_owned(),
            cached_dynamic_colours(&cache, flavour, mode)?,
        );
    }
    let mut schemes = match paths::scheme_data_dir() {
        Some(dir) => installed_schemes(&dir, &current.mode)?,
        None => BTreeMap::new(),
    };
    schemes.insert(DYNAMIC.to_owned(), Json::Obj(generated));
    Some(Json::Obj(schemes))
}

fn installed_schemes(dir: &Path, preferred: &str) -> Option<BTreeMap<String, Json>> {
    let mut schemes = BTreeMap::new();
    for name in subdirectories(dir) {
        if name == DYNAMIC {
            continue;
        }
        let scheme = dir.join(&name);
        let mut per_flavour = BTreeMap::new();
        for flavour in subdirectories(&scheme) {
            let folder = scheme.join(&flavour);
            let modes = modes_in(&folder);
            let Some(first) = modes.first() else { continue };
            let mode = modes.iter().find(|m| *m == preferred).unwrap_or(first);
            per_flavour.insert(flavour, file_colours(&folder, mode)?);
        }
        if !per_flavour.is_empty() {
            schemes.insert(name, Json::Obj(per_flavour));
        }
    }
    Some(schemes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_prefers_the_current_mode_and_rejects_partial_results() {
        let root = std::env::temp_dir().join(format!("cae-picker-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let folder = root.join("demo/ink");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("light.txt"), "z abc\na def\n").unwrap();
        std::fs::write(folder.join("dark.txt"), "a 000\n").unwrap();
        let list = |mode| {
            installed_schemes(&root, mode)
                .map(Json::Obj)
                .map(|j| j.dump())
        };
        assert_eq!(
            list("light").unwrap(),
            r#"{"demo":{"ink":{"a":"def","z":"abc"}}}"#
        );
        assert_eq!(list("other").unwrap(), r#"{"demo":{"ink":{"a":"000"}}}"#);
        std::fs::write(folder.join("dark.txt"), "").unwrap();
        assert_eq!(list("dark"), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_generated_scheme_is_always_offered() {
        let names = names();
        assert_eq!(names.last().map(String::as_str), Some(DYNAMIC));
        assert_eq!(flavours(DYNAMIC), ["default", "hard"]);
        assert_eq!(modes(DYNAMIC, "default"), ["dark", "light"]);
    }

    #[test]
    fn reads_the_schemes_installed_on_this_machine() {
        let Some(dir) = paths::scheme_data_dir() else {
            return;
        };
        let names = names();
        assert!(names.len() > 1, "found only {names:?} in {}", dir.display());

        // Every shipped scheme must have at least one flavour and one mode,
        // and that mode's file must parse into colours.
        for name in names.iter().filter(|n| *n != DYNAMIC) {
            let flavours = flavours(name);
            assert!(!flavours.is_empty(), "{name} has no flavours");
            for flavour in &flavours {
                let modes = modes(name, flavour);
                assert!(!modes.is_empty(), "{name}/{flavour} has no modes");
                let colours = file_colours(&dir.join(name).join(flavour), &modes[0])
                    .unwrap_or_else(|| panic!("{name}/{flavour}/{} unreadable", modes[0]));
                let Json::Obj(map) = &colours else {
                    panic!("not an object")
                };
                assert!(
                    map.len() > 50,
                    "{name}/{flavour} has only {} colours",
                    map.len()
                );
                assert!(map.contains_key("background"));
            }
        }
    }
}
