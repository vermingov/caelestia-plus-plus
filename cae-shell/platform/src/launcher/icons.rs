//! Launcher cache for the desktop entries in the current index.
//! Reuse both hits and misses across refreshes until the theme or apps change.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use crate::icons::Theme;

pub struct Icons {
    theme: Theme,
    cache: Mutex<HashMap<String, Option<String>>>,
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

    /// Replacing an index gives us exclusive access to both caches.
    /// Move the map in constant time instead of cloning every path.
    pub(super) fn take_cache(&mut self, old: &mut Icons) {
        if self.theme == old.theme {
            std::mem::swap(&mut self.cache, &mut old.cache);
        }
    }

    /// Drops everything resolved so far. Called when the desktop entries
    /// change: an install adds icon files too, and a name that resolved to
    /// nothing a moment ago is exactly the name that now has a file.
    pub fn forget(&self) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.clear();
        }
    }

    pub fn resolve(&self, name: &str) -> Option<String> {
        if name.is_empty() {
            return None;
        }
        // An absolute path in the entry is already the answer.
        if name.starts_with('/') {
            return real_file(Path::new(name));
        }
        if let Some(hit) = self.cache.lock().ok()?.get(name) {
            return hit.clone();
        }
        let found = self.theme.look_up(name);
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(name.to_string(), found.clone());
        }
        found
    }
}

/// The file itself rather than a link to it, which is what the webview has
/// to be given.
///
/// Icon themes alias one icon to another with relative symlinks —
/// `org.xfce.thunar.svg -> system-file-manager.svg` — and Flatpak exports
/// every icon as one. Tauri's asset scope reads such a link's target and
/// tests it as written, against the bar's working directory, where it never
/// exists; the bare name then matches no allowed pattern and the request is
/// refused without a word. Every aliased icon drew as a broken image: Steam
/// from Flatpak, and any app a theme files under another's name.
fn real_file(path: &Path) -> Option<String> {
    let real = std::fs::canonicalize(path).ok()?;
    real.is_file().then(|| real.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_icons_for_the_apps_on_this_machine() {
        let icons = Icons::new();
        let apps = crate::launcher::apps::load();
        let named: Vec<_> = apps.iter().filter(|a| !a.icon.is_empty()).collect();
        assert!(!named.is_empty(), "no app declares an icon");

        let found = named.iter().filter(|a| icons.resolve(&a.icon).is_some()).count();
        // Some entries name icons their theme genuinely does not ship; most
        // should resolve or the lookup is wrong.
        assert!(
            found * 2 > named.len(),
            "only {found} of {} icons resolved",
            named.len()
        );
    }

    #[test]
    fn a_settings_refresh_moves_the_cache_and_app_edits_clear_it() {
        let mut old = Icons::new();
        let mut fresh = Icons::new();
        old.cache.lock().unwrap().extend([
            ("known".into(), Some("cached.png".into())),
            ("missing".into(), None),
        ]);
        fresh.take_cache(&mut old);
        assert_eq!(fresh.resolve("known").as_deref(), Some("cached.png"));
        assert_eq!(fresh.cache.lock().unwrap().get("missing"), Some(&None));
        fresh.forget();
        assert!(fresh.cache.lock().unwrap().is_empty());
        assert!(old.cache.lock().unwrap().is_empty());
    }

    #[test]
    fn an_absolute_path_is_taken_as_given() {
        let icons = Icons::new();
        assert_eq!(icons.resolve("/definitely/not/here.png"), None);
        assert_eq!(icons.resolve(""), None);
    }
}
