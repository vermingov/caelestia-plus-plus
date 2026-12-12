//! Never edit the distribution's autostart directory. A disabled system
//! entry gets a recognisable, non-executable override in the user directory.

use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use super::{MASK, SYSTEM_DIR, is_enabled, lines, parse_entry};

pub struct Dirs {
    pub user: PathBuf,
    pub system: PathBuf,
}

impl Dirs {
    pub fn from_env() -> Self {
        let config = match std::env::var_os("XDG_CONFIG_HOME") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")).join(".config"),
        };
        Self { user: config.join("autostart"), system: PathBuf::from(SYSTEM_DIR) }
    }

    /// Older callers may still refer to a managed mask by its user path.
    fn system_entry(&self, path: &Path) -> bool {
        path.parent() == Some(&self.system)
            || (path.parent() == Some(&self.user) && is_mask(path))
    }

    pub fn set_enabled(&self, path: &Path, enabled: bool) -> io::Result<()> {
        if self.system_entry(path) {
            return self.set_system(path, enabled);
        }
        if !path.symlink_metadata()?.is_file() {
            return Err(io::Error::other("expected a regular user entry"));
        }
        let text = fs::read_to_string(path)?;
        fs::write(path, with_flags(&text, enabled))
    }

    fn set_system(&self, path: &Path, enabled: bool) -> io::Result<()> {
        let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
        let vendor = self.system.join(name);
        if !vendor.is_file() {
            return Err(ErrorKind::NotFound.into());
        }
        let mask = self.user.join(name);
        let managed = is_mask(&mask);
        // The panel may still have the system key when a real user
        // override has appeared. An old click cannot own the new file.
        if !managed && (mask.is_symlink() || mask.try_exists()?) {
            return Err(io::Error::new(ErrorKind::AlreadyExists, "a user override exists"));
        }
        if !enabled {
            if managed {
                return Ok(());
            }
            fs::create_dir_all(&self.user)?;
            return create(&mask, MASK);
        }

        let text = fs::read_to_string(vendor)?;
        if managed {
            fs::remove_file(&mask)?;
        }
        if is_enabled(&parse_entry(lines(&text))) {
            return Ok(());
        }
        // A disabled-by-default vendor entry needs an explicit override
        // to enable it. Preserve all conditions, actions and localisations.
        fs::create_dir_all(&self.user)?;
        create(&mask, with_flags(&text, true).as_bytes())
    }

    pub fn remove(&self, path: &Path) -> io::Result<()> {
        if self.system_entry(path) {
            return self.set_system(path, false);
        }
        let backup = self.user.join("disabled-backup");
        fs::create_dir_all(&backup)?;
        fs::rename(path, backup.join(path.file_name().ok_or(ErrorKind::InvalidInput)?))
    }

    pub fn add(&self, name: &str, exec: &str) -> io::Result<PathBuf> {
        let slug = slugify(name);
        let body = format!(
            "[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\nX-GNOME-Autostart-enabled=true\n"
        );
        fs::create_dir_all(&self.user)?;
        let mut dest = self.user.join(format!("{slug}.desktop"));
        let mut n = 1;
        loop {
            match create(&dest, body.as_bytes()) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    dest = self.user.join(format!("{slug}-{n}.desktop"));
                    n += 1;
                }
                result => return result.map(|()| dest),
            }
        }
    }
}

fn create(path: &Path, body: &[u8]) -> io::Result<()> {
    fs::OpenOptions::new().write(true).create_new(true).open(path)?.write_all(body)
}

fn is_mask(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|info| info.is_file() && info.len() == MASK.len() as u64)
        && fs::read(path).is_ok_and(|bytes| bytes == MASK)
}

fn with_flags(text: &str, enabled: bool) -> String {
    let hidden = apply_key(text, "Hidden", if enabled { "false" } else { "true" });
    apply_key(&hidden, "X-GNOME-Autostart-enabled", if enabled { "true" } else { "false" })
}

/// Set `key=value` inside [Desktop Entry], leaving every other line — and
/// every other section — exactly as it was.
fn apply_key(text: &str, key: &str, value: &str) -> String {
    let mut out = Vec::new();
    let replacement = format!("{key}={value}");
    let mut in_entry = false;
    let mut done = false;

    for raw in lines(text) {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            if in_entry && !done {
                out.push(replacement.as_str());
                done = true;
            }
            in_entry = line == "[Desktop Entry]";
        } else if in_entry && line.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            continue; // the old line goes; the new one is written above or below
        }
        out.push(raw);
    }

    if !done {
        let header = "[Desktop Entry]";
        if !out.iter().any(|l| l.trim() == header) {
            out.insert(0, header);
        }
        let at = out.iter().position(|l| l.trim() == header).unwrap_or(0);
        out.insert(at + 1, replacement.as_str());
    }

    let mut joined = out.join("\n");
    joined.push('\n');
    joined
}

/// A filename from a display name: letters and digits survive, everything
/// else becomes a dash.
fn slugify(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = mapped.trim_matches('-').to_lowercase();
    if trimmed.is_empty() {
        "startup-app".to_string()
    } else {
        trimmed
    }
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;
