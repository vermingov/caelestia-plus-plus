//! Turning an icon name into a file the webview can load.
//!
//! Shared with the launcher, which has the same problem from the other end: it
//! resolves desktop entries, the bar resolves whatever a tray item calls its
//! icon.
//!
//! The icon theme spec describes a full inheritance-and-size-matching walk.
//! This does the pragmatic version every launcher does: look through the
//! configured theme, then hicolor, then the flat legacy directories, at the
//! sizes that actually exist, and cache recent results.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::paths::{self, Revision};

/// Big enough that the webview never upscales a blurry one, small enough that
/// it is not decoding a 512px PNG for a 22px slot.
const PREFERRED_SIZES: [&str; 8] = ["64x64", "48x48", "96x96", "128x128", "32x32", "256x256", "scalable", "symbolic"];

// Tray and notification senders can supply a different name every time,
// including misses. Keep common theme names without saving arbitrary URIs.
const MAX_NAMES: usize = 2048;
const MAX_NAME_BYTES: usize = 255;

/// Search order shared by tray, notifications, settings and launcher.
/// Cache lifetime and absolute-path handling belong to each caller.
#[derive(PartialEq, Eq)]
pub struct Theme {
    roots: Vec<PathBuf>,
    themes: Vec<String>,
}

pub struct Icons {
    theme: Theme,
    cache: Mutex<HashMap<String, Option<String>>>,
}

fn icon_roots() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());

    let mut roots = vec![home.join(".icons"), data_home.join("icons")];
    for dir in data_dirs.split(':').filter(|d| !d.is_empty()) {
        let path = Path::new(dir).join("icons");
        if !roots.contains(&path) {
            roots.push(path);
        }
    }
    roots
}

/// The GTK icon theme, which is what the rest of the desktop is using. Read
/// from dconf so it follows the scheme the shell sets.
fn configured_theme() -> Option<String> {
    // Settings builds a fresh resolver for each batch of visible apps. On the
    // standard dconf profile a file stamp can spare each batch a subprocess.
    // Custom profiles can have different backing stores, so read them directly.
    let Some(revision) = profile_revision() else {
        return read_theme();
    };
    static LAST: Mutex<Option<(Revision, String)>> = Mutex::new(None);
    if let Ok(last) = LAST.lock()
        && let Some((stamp, theme)) = last.as_ref()
        && *stamp == revision
    {
        return Some(theme.clone());
    }
    let theme = read_theme()?;
    if let Ok(mut last) = LAST.lock() {
        *last = Some((revision, theme.clone()));
    }
    Some(theme)
}

fn profile_revision() -> Option<Revision> {
    if std::env::var_os("DCONF_PROFILE").is_some() {
        return None;
    }
    let shell = paths::shell_file()?;
    paths::revision(&shell.parent()?.parent()?.join("dconf/user"))
}

fn read_theme() -> Option<String> {
    let out = std::process::Command::new("dconf")
        .args(["read", "/org/gnome/desktop/interface/icon-theme"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&out.stdout);
    let value = value.trim().trim_matches('\'');
    (!value.is_empty()).then(|| value.to_string())
}

impl Theme {
    pub fn configured() -> Theme {
        let mut themes = Vec::new();
        if let Some(theme) = configured_theme() {
            // A Papirus-Dark install keeps most of its icons in the base
            // Papirus directory, so the un-suffixed name has to be searched
            // too or half the list comes back empty.
            let base = theme.rsplit_once('-').map(|(base, _)| base.to_owned());
            themes.push(theme);
            themes.extend(base);
        }
        if !themes.iter().any(|name| name == "hicolor") {
            themes.push("hicolor".to_owned());
        }
        Theme { roots: icon_roots(), themes }
    }

    /// Resolve a theme name. Absolute paths bypass theme lookup.
    pub fn look_up(&self, name: &str) -> Option<String> {
        let files = candidates(name)?;
        for root in &self.roots {
            for theme in &self.themes {
                let theme_dir = root.join(theme);
                if !theme_dir.is_dir() {
                    continue;
                }
                // Themes disagree about whether size or category comes first
                // (48x48/apps versus apps/48), so both layouts are tried.
                for size in PREFERRED_SIZES {
                    for dir in [theme_dir.join(size).join("apps"), theme_dir.join("apps").join(size)] {
                        if let Some(file) = first_match(&dir, &files) {
                            return Some(file);
                        }
                    }
                }
                if let Some(file) = deep_search(&theme_dir, &files) {
                    return Some(file);
                }
            }
            if let Some(file) = first_match(root, &files) {
                return Some(file);
            }
        }
        first_match(Path::new("/usr/share/pixmaps"), &files)
    }
}

impl Default for Icons {
    fn default() -> Self {
        Self::new()
    }
}

impl Icons {
    pub fn new() -> Icons {
        Icons { theme: Theme::configured(), cache: Mutex::default() }
    }

    pub fn resolve(&self, name: &str) -> Option<String> {
        if name.is_empty() {
            return None;
        }
        // An absolute path in the entry is already the answer.
        if name.starts_with('/') {
            return Path::new(name).is_file().then(|| name.to_string());
        }
        if name.len() > MAX_NAME_BYTES {
            return self.theme.look_up(name);
        }
        if let Some(hit) = self.cache.lock().ok()?.get(name) {
            return hit.clone();
        }
        let found = self.theme.look_up(name);
        if let Ok(mut cache) = self.cache.lock() {
            if cache.len() >= MAX_NAMES {
                cache.retain(|_, hit| hit.is_some());
                if cache.len() >= MAX_NAMES {
                    cache.clear();
                }
            }
            cache.insert(name.to_string(), found.clone());
        }
        found
    }
}

/// Build each basename once for the entire walk. Untrusted tray and
/// notification names can be much longer than Linux file components.
fn candidates(name: &str) -> Option<[String; 3]> {
    let basename = name.rsplit('/').next()?;
    if basename.len() + 4 > MAX_NAME_BYTES {
        return None;
    }
    Some(["png", "svg", "xpm"].map(|extension| format!("{name}.{extension}")))
}

fn first_match(dir: &Path, files: &[String; 3]) -> Option<String> {
    for file in files {
        let candidate = dir.join(file);
        if candidate.is_file() {
            // Resolved, not as written: icon themes are built out of symlinks
            // — Papirus files one icon and points a dozen names at it — and
            // the webview's asset protocol will not follow one.
            return Some(
                candidate
                    .canonicalize()
                    .unwrap_or(candidate)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    None
}

/// Theme directories contain thousands of files. Most filesystems give
/// us the type in readdir. Follow symlinks for themes that alias folders.
fn directories(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|entry| {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => Some(entry.path()),
            Ok(kind) if !kind.is_symlink() => None,
            _ => {
                let path = entry.path();
                path.is_dir().then_some(path)
            }
        }
    })
}

/// Last resort for themes that use unusual categories or size names.
fn deep_search(theme_dir: &Path, files: &[String; 3]) -> Option<String> {
    directories(theme_dir).find_map(|first| {
        first_match(&first, files).or_else(|| {
            directories(&first).find_map(|second| first_match(&second, files))
        })
    })
}

/// Tray and notification names outlive individual launcher indexes. Drop
/// stale hits and misses on demand so newly installed files and themes can
/// appear without restarting the shell. No timer runs on an idle desktop.
pub fn lookup(name: &str) -> Option<String> {
    static SHARED: Mutex<Option<(Instant, Arc<Icons>)>> = Mutex::new(None);
    let icons = {
        let mut shared = SHARED.lock().ok()?;
        match shared.as_ref() {
            Some((checked, icons)) if checked.elapsed() < Duration::from_secs(60) => Arc::clone(icons),
            _ => {
                let icons = Arc::new(Icons::new());
                *shared = Some((Instant::now(), Arc::clone(&icons)));
                icons
            }
        }
    };
    icons.resolve(name)
}

/// An icon from a directory the item named itself, which takes precedence
/// over the theme: an application that ships its own icons and says where
/// they are has told us exactly what it wants drawn.
pub fn in_directory(directory: &str, name: &str) -> Option<String> {
    let files = candidates(name)?;
    let root = Path::new(directory);
    first_match(root, &files).or_else(|| deep_search(root, &files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_priority_resolves_aliases_in_both_directory_layouts() {
        let root = std::env::temp_dir().join(format!("cae-theme-{}", std::process::id()));
        let preferred = root.join("custom/apps/64x64");
        let fallback = root.join("hicolor/64x64/apps");
        std::fs::create_dir_all(&preferred).unwrap();
        std::fs::create_dir_all(&fallback).unwrap();
        std::fs::write(preferred.join("actual.svg"), "").unwrap();
        std::os::unix::fs::symlink("actual.svg", preferred.join("alias.svg")).unwrap();
        std::fs::write(fallback.join("alias.png"), "").unwrap();
        let theme = Theme {
            roots: vec![root.clone()],
            themes: vec!["custom".into(), "hicolor".into()],
        };
        let resolve = || PathBuf::from(theme.look_up("alias").unwrap());
        assert_eq!(resolve(), preferred.join("actual.svg").canonicalize().unwrap());
        std::fs::remove_file(preferred.join("actual.svg")).unwrap();
        assert_eq!(resolve(), fallback.join("alias.png").canonicalize().unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fallback_follows_directory_links_and_keeps_extension_priority() {
        let root = std::env::temp_dir().join(format!("cae-tray-icons-{}", std::process::id()));
        let custom = root.join("custom");
        let target = root.join("original/status");
        fs::create_dir_all(&custom).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(custom.join("regular"), "").unwrap();
        std::os::unix::fs::symlink("../original", custom.join("linked")).unwrap();
        for extension in ["xpm", "svg", "png"] {
            fs::write(target.join(format!("org.example.tray.{extension}")), "").unwrap();
        }
        let resolve = || PathBuf::from(in_directory(custom.to_str().unwrap(), "org.example.tray").unwrap());
        assert_eq!(resolve(), target.join("org.example.tray.png").canonicalize().unwrap());
        fs::remove_file(target.join("org.example.tray.png")).unwrap();
        assert_eq!(resolve(), target.join("org.example.tray.svg").canonicalize().unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn component_limit_includes_the_extension_and_accepts_nested_paths() {
        let longest = "x".repeat(MAX_NAME_BYTES - 4);
        assert!(candidates(&longest).is_some());
        assert!(candidates(&format!("subdir/{longest}")).is_some());
        assert!(candidates(&format!("{longest}x")).is_none());
    }

    #[test]
    fn changing_icon_names_cannot_fill_the_cache_forever() {
        let theme = Theme { roots: vec![], themes: vec![] };
        let icons = Icons { theme, cache: Mutex::default() };
        for i in 0..=MAX_NAMES {
            icons.resolve(&format!("cae-unknown-{i}"));
        }
        let long = "x".repeat(MAX_NAME_BYTES + 1);
        icons.resolve(&long);
        let cache = icons.cache.lock().unwrap();
        assert!(cache.len() <= MAX_NAMES);
        assert!(!cache.contains_key(&long));
        assert!(cache.contains_key(&format!("cae-unknown-{MAX_NAMES}")));
    }

    /// The bar has no app list to test against — that is the launcher's half
    /// of this file — so it tests the lookup against icons every desktop has.
    #[test]
    fn resolves_icons_the_desktop_is_certain_to_have() {
        let icons = Icons::new();
        let found = ["folder", "text-x-generic", "audio-volume-high"]
            .iter()
            .filter(|name| icons.resolve(name).is_some())
            .count();
        assert!(found > 0, "no stock icon resolved; the theme walk is wrong");
    }

    #[test]
    fn an_absolute_path_is_taken_as_given() {
        let icons = Icons::new();
        assert_eq!(icons.resolve("/definitely/not/here.png"), None);
        assert_eq!(icons.resolve(""), None);
    }
}
