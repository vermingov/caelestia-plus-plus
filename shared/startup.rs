//! XDG startup discovery and edits shared by the shell and tools.
//! User overrides shadow the same filename even when they hide the entry.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

#[path = "startup/edit.rs"]
mod edit;

pub use edit::Dirs;

const MASK: &[u8] = b"[Desktop Entry]\nHidden=true\nX-Caelestia-Mask=true\n";

fn managed_mask(path: &Path, bytes: &[u8]) -> bool {
    bytes == MASK && path.symlink_metadata().is_ok_and(|info| info.is_file())
}

pub const SYSTEM_DIR: &str = "/etc/xdg/autostart";

pub struct Entry {
    pub path: String,
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub enabled: bool,
}

pub fn scan(user: &Path, system: &Path, mut visit: impl FnMut(Entry)) {
    let mut seen = HashSet::new();
    for dir in [user, system] {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut files: Vec<_> = entries
            .flatten()
            .map(|entry| entry.file_name())
            .filter(|name| name.as_encoded_bytes().ends_with(b".desktop"))
            .collect();
        files.sort();
        for filename in files {
            let mut path = dir.join(&filename);
            if !seen.insert(filename) {
                continue;
            }
            let mut bytes = std::fs::read(&path).unwrap_or_default();
            let masked = dir == user && managed_mask(&path, &bytes);
            if masked {
                // A managed mask contains no executable or display name.
                // Keep showing the current system entry, even after upgrades.
                path = system.join(path.file_name().unwrap());
                let Ok(current) = std::fs::read(&path) else { continue };
                bytes = current;
            }
            let text = String::from_utf8_lossy(&bytes);
            let data = parse_entry(lines(&text));
            let field = |key| data.get(key).map_or("", String::as_str);
            if field("NoDisplay").eq_ignore_ascii_case("true") && field("Name").is_empty() {
                continue;
            }
            let name = match data.get("Name") {
                Some(name) => name.replace('|', "/"),
                None => path.file_stem().unwrap_or_default().to_string_lossy().replace('|', "/"),
            };
            visit(Entry {
                path: path.to_string_lossy().into_owned(),
                name,
                exec: field("Exec").replace('|', "/"),
                icon: field("Icon").replace('|', "/"),
                enabled: !masked && is_enabled(&data),
            });
        }
    }
}

/// Match splitlines in the standalone Python helper. A CRLF pair
/// represents one separator even when the file mixes line endings.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    const BREAKS: [char; 10] = ['\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}'];
    let mut after_cr = false;
    text.split_inclusive(BREAKS).filter_map(move |line| {
        let skip = after_cr && line == "\n";
        after_cr = line.ends_with('\r');
        (!skip).then(|| line.strip_suffix(BREAKS).unwrap_or(line))
    })
}

/// The [Desktop Entry] section only, last key wins.
fn parse_entry<'a>(lines: impl Iterator<Item = &'a str>) -> BTreeMap<String, String> {
    let mut data = BTreeMap::new();
    let mut in_entry = false;
    for raw in lines {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            data.insert(key.trim().to_string(), value.trim().to_string());
        }
    }
    data
}

fn is_enabled(entry: &BTreeMap<String, String>) -> bool {
    !entry.get("Hidden").is_some_and(|v| v.eq_ignore_ascii_case("true"))
        && !entry.get("X-GNOME-Autostart-enabled").is_some_and(|v| v.eq_ignore_ascii_case("false"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn hidden_user_masks_take_precedence_and_invalid_bytes_only_replace_the_damaged_text() {
        let root = std::env::temp_dir().join(format!("cae-startup-scan-{}", std::process::id()));
        let user = root.join("user");
        let system = root.join("system");
        fs::create_dir_all(&user).unwrap();
        fs::create_dir(&system).unwrap();
        fs::write(system.join("masked.desktop"), "[Desktop Entry]\nName=System\n").unwrap();
        fs::write(user.join("masked.desktop"), "[Desktop Entry]\nName=\nNoDisplay=True\n").unwrap();
        fs::write(user.join(".desktop"), b"[Desktop Entry]\rName=A\xff\rExec=a|b\rHidden=TRUE\r").unwrap();
        fs::write(system.join("other.desktop"), "[Desktop Entry]\nName=Other\n").unwrap();
        let mut rows = Vec::new();
        scan(&user, &system, |entry| rows.push((entry.name, entry.exec, entry.enabled)));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(rows, [("A�".into(), "a/b".into(), false), ("Other".into(), String::new(), true)]);
    }
}
