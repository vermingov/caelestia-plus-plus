//! XDG autostart entries and enabled systemd user services. The tools
//! command shares the desktop entry reader and writer.

use std::path::Path;

use serde::Serialize;

#[path = "../../../shared/startup.rs"]
mod desktop;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// "autostart" or "systemd" — which half it came from, and so which way
    /// it is switched off.
    pub source: String,
    /// The desktop file's path, or the unit's name.
    pub key: String,
    pub name: String,
    /// The command it runs, for autostart entries.
    pub exec: String,
    pub icon: String,
    pub enabled: bool,
}

fn autostart(user: &Path, system: &Path) -> Vec<Entry> {
    let mut entries = Vec::new();
    desktop::scan(user, system, |item| entries.push(Entry {
        source: "autostart".to_owned(),
        name: if item.name.is_empty() { item.path.clone() } else { item.name },
        key: item.path,
        exec: item.exec,
        icon: item.icon,
        enabled: item.enabled,
    }));
    entries
}

fn systemd(line: &str) -> Option<Entry> {
    let unit = line.split_whitespace().next()?;
    Some(Entry {
        source: "systemd".to_string(),
        name: unit.trim_end_matches(".service").to_string(),
        key: unit.to_string(),
        exec: String::new(),
        icon: String::new(),
        enabled: true,
    })
}

fn entries(mut entries: Vec<Entry>, units: &[u8]) -> Vec<Entry> {
    entries.extend(String::from_utf8_lossy(units).lines().filter_map(systemd));
    // Compute the Unicode case conversion once per name. Stable ties keep
    // desktop entries before services with the same display name.
    entries.sort_by_cached_key(|entry| entry.name.to_lowercase());
    entries
}

pub fn scan() -> Vec<Entry> {
    let dirs = desktop::Dirs::from_env();
    let desktop = autostart(&dirs.user, &dirs.system);
    let units = std::process::Command::new("systemctl")
        .args(["--user", "list-unit-files", "--type=service", "--state=enabled", "--no-legend", "--plain"])
        .output()
        .map(|output| output.stdout)
        .unwrap_or_default();
    entries(desktop, &units)
}

pub fn set_enabled(entry_source: &str, key: &str, enabled: bool) {
    if entry_source == "systemd" {
        let verb = if enabled { "enable" } else { "disable" };
        let _ = std::process::Command::new("systemctl").args(["--user", verb, key]).status();
        return;
    }
    if let Err(error) = desktop::Dirs::from_env().set_enabled(Path::new(key), enabled) {
        eprintln!("cae: cannot update {key}: {error}");
    }
}

pub fn remove(entry_source: &str, key: &str) {
    if entry_source == "systemd" {
        set_enabled(entry_source, key, false);
        return;
    }
    if let Err(error) = desktop::Dirs::from_env().remove(Path::new(key)) {
        eprintln!("cae: cannot remove {key}: {error}");
    }
}

pub fn add(name: &str, exec: &str) {
    if name.is_empty() || exec.is_empty() {
        return;
    }
    if let Err(error) = desktop::Dirs::from_env().add(name, exec) {
        eprintln!("cae: cannot add startup entry {name}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_combines_sources_with_stable_unicode_order_and_optional_fields() {
        let root = std::env::temp_dir().join(format!("cae-autostart-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("fallback.desktop"), "[Desktop Entry]\nHidden=true\n").unwrap();
        std::fs::write(root.join("music|app.desktop"), "[Desktop Entry]\nName=Music\nExec=player --start\nIcon=sound\n").unwrap();
        let desktop = autostart(&root, &root.join("missing"));
        std::fs::remove_dir_all(&root).unwrap();
        let entries = entries(desktop, "music.service enabled\n  Backup.service enabled\n\n".as_bytes());
        assert_eq!(entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(), ["Backup", "fallback", "Music", "music"]);
        assert!(!entries[1].enabled);
        assert!(entries[1].exec.is_empty());
        assert_eq!(entries[2].source, "autostart");
        assert_eq!(entries[2].key, root.join("music|app.desktop").to_string_lossy());
        assert_eq!(entries[2].exec, "player --start");
        assert_eq!(entries[2].icon, "sound");
        assert_eq!(entries[3].source, "systemd");
        assert_eq!(entries[3].key, "music.service");
        assert!(entries[3].enabled);
        let desktop = Entry { name: "Özil".into(), ..Entry::default() };
        assert_eq!(super::entries(vec![desktop], "öster.service".as_bytes())[0].name, "öster");
    }

    #[test]
    fn either_source_can_be_missing_and_invalid_bytes_remain_lossy() {
        assert_eq!(entries(Vec::new(), b"one.service enabled")[0].name, "one");
        assert_eq!(entries(Vec::new(), b"title-\xff.service")[0].name, "title-�");
    }

    #[test]
    fn adding_nothing_does_nothing() {
        // The panel's form can be submitted empty, and an empty name would
        // otherwise write a desktop file nobody can find again.
        add("", "/usr/bin/true");
        add("Name", "");
    }
}
