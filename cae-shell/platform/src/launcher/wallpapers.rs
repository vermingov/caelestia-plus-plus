//! The wallpapers on disk, and setting one.
//!
//! Browsing wallpapers is the one mode that is pictures rather than rows, so
//! the backend's job is to hand the webview a path it can actually load and
//! a name to show. Thumbnails the CLI has already cached are preferred: a
//! grid of full-size wallpapers would have the webview decoding tens of
//! megabytes to draw a few hundred pixels.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use crate::paths::{self, Revision, revision};

use serde::Serialize;

#[path = "../../../../shared/wallpaper_files.rs"]
mod files;

#[derive(Clone, Serialize)]
pub struct Wallpaper {
    pub path: String,
    pub name: String,
    /// The directory under the wallpaper root, which the shell shows as a
    /// category; empty for loose files.
    pub category: String,
    /// What to actually display: a cached thumbnail when there is one.
    pub preview: String,
    #[serde(skip)]
    pub haystack: String,
}

fn cache_dir() -> PathBuf {
    paths::cache_dir(paths::home()).join("wallpapers")
}

/// What to show for one wallpaper: the CLI's cached thumbnail if it has made
/// one, the original otherwise.
pub fn preview_for(path: &str) -> String {
    cached_thumbnail(Path::new(path), &cache_dir()).unwrap_or_else(|| path.to_string())
}

/// Remember only content hashes. The CLI can add or remove a thumbnail
/// while the original stays unchanged, so recheck the JPEG on every lookup.
fn cached_thumbnail(path: &Path, cache: &Path) -> Option<String> {
    if !cache.is_dir() {
        return None;
    }
    // Four full result sets. Never hold the lock while reading the file.
    const MAX_HASHES: usize = 256;
    static HASHES: LazyLock<Mutex<HashMap<Revision, String>>> = LazyLock::new(Mutex::default);
    let stamp = revision(path)?;
    let hit = HASHES.lock().ok()?.get(&stamp).cloned();
    let hash = match hit {
        Some(hash) => hash,
        None => {
            let hash = crate::sha256::file_hex(path)?;
            let mut hashes = HASHES.lock().ok()?;
            if hashes.len() >= MAX_HASHES {
                hashes.clear();
            }
            hashes.insert(stamp, hash.clone());
            hash
        }
    };
    let thumb = cache.join(hash).join("thumbnail.jpg");
    thumb.is_file().then(|| thumb.to_string_lossy().into_owned())
}

pub fn load(root: &Path) -> Vec<Wallpaper> {
    scan(root, &mut |_| {})
}

/// Record directories before reading their entries so a concurrent change
/// is visible on the next check. Empty and missing directories count too.
pub(super) fn scan(root: &Path, visit: &mut impl FnMut(&Path)) -> Vec<Wallpaper> {
    let mut found = Vec::new();
    files::walk(root, visit, |path| {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let category = path
            .parent()
            .and_then(|parent| parent.strip_prefix(root).ok())
            .map(|rest| rest.to_string_lossy().into_owned())
            .unwrap_or_default();
        let full = path.to_string_lossy().into_owned();
        found.push(Wallpaper {
            haystack: format!("{} {}", name.to_lowercase(), category.to_lowercase()),
            // Resolved on demand: finding a cached thumbnail means hashing
            // the file, which is minutes of IO across a large collection and
            // is only ever needed for the handful on screen.
            preview: String::new(),
            path: full,
            name,
            category,
        });
    });
    found.sort_by_cached_key(|wallpaper| wallpaper.name.to_lowercase());
    found
}

pub fn current() -> Option<String> {
    std::fs::read_to_string(paths::state_dir_for(paths::home()).join("wallpaper/path.txt"))
        .ok()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
}

/// Detached, like a scheme change: setting a wallpaper regenerates a palette
/// and rewrites every themed config, which outlasts the launcher's close.
pub fn set(path: &str) {
    crate::children::detached(std::process::Command::new("setsid").args(["-f", "caelestia", "wallpaper", "-f", path]));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_cycles_stop_but_named_aliases_remain_visible() {
        use std::{fs, os::unix::fs::symlink};
        let root = std::env::temp_dir().join(format!("cae-wall-links-{}", std::process::id()));
        fs::create_dir_all(root.join("actual")).unwrap();
        fs::write(root.join("actual/sky.jpg"), b"image").unwrap();
        symlink("..", root.join("actual/parent")).unwrap();
        symlink("actual", root.join("alias")).unwrap();
        symlink("missing", root.join("missing.jpg")).unwrap();
        let mut categories: Vec<_> = load(&root).into_iter().map(|w| w.category).collect();
        categories.sort();
        assert_eq!(categories, ["actual", "alias"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cached_hash_tracks_same_size_replacements_and_new_thumbnails() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("cae-wall-hash-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("scene.png");
        fs::write(&file, b"one").unwrap();
        assert!(cached_thumbnail(&file, &root).is_none());
        let dir = root.join(crate::sha256::file_hex(&file).unwrap());
        fs::create_dir(&dir).unwrap();
        let thumb = dir.join("thumbnail.jpg");
        fs::write(&thumb, b"thumb").unwrap();
        assert_eq!(cached_thumbnail(&file, &root).as_deref(), thumb.to_str());
        fs::remove_file(&thumb).unwrap();
        assert!(cached_thumbnail(&file, &root).is_none());
        fs::write(&thumb, b"thumb").unwrap();
        fs::write(root.join("next"), b"two").unwrap();
        fs::rename(root.join("next"), &file).unwrap();
        assert!(cached_thumbnail(&file, &root).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_images_are_wallpapers() {
        assert!(files::supported(Path::new("a/b/sky.jpg")));
        assert!(files::supported(Path::new("a/b/sky.WEBP")));
        assert!(!files::supported(Path::new("a/b/notes.txt")));
        assert!(!files::supported(Path::new("a/b/noextension")));
    }
}
