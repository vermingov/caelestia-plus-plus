//! Where Caelestia keeps things, mirroring `caelestia.utils.paths`.
//!
//! The Python CLI owns these paths and writes most of them; this front-end
//! only has to agree, or the two would disagree about where a screenshot or
//! the scheme lives.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

fn env_dir(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join(fallback),
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn config_dir() -> PathBuf {
    env_dir("XDG_CONFIG_HOME", ".config")
}

pub fn state_dir() -> PathBuf {
    env_dir("XDG_STATE_HOME", ".local/state")
}

pub fn cache_dir() -> PathBuf {
    env_dir("XDG_CACHE_HOME", ".cache")
}

pub fn pictures_dir() -> PathBuf {
    env_dir("XDG_PICTURES_DIR", "Pictures")
}

pub fn caelestia_config_dir() -> PathBuf {
    config_dir().join("caelestia")
}

pub fn caelestia_state_dir() -> PathBuf {
    state_dir().join("caelestia")
}

pub fn caelestia_cache_dir() -> PathBuf {
    cache_dir().join("caelestia")
}

/// The user's CLI config: toggles, recorder arguments.
pub fn user_config_path() -> PathBuf {
    caelestia_config_dir().join("cli.json")
}

pub fn screenshots_dir() -> PathBuf {
    match std::env::var_os("CAELESTIA_SCREENSHOTS_DIR") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => pictures_dir().join("Screenshots"),
    }
}

pub fn screenshots_cache_dir() -> PathBuf {
    caelestia_cache_dir().join("screenshots")
}

/// The installed Python package's directory. Its `data/` subtree holds the
/// emoji list and every built-in colour scheme, and those files belong to
/// whichever copy of the CLI is installed — so they are found by looking,
/// not by asking Python, which would cost more than the rest of this program.
fn python_package_dir() -> Option<&'static std::path::Path> {
    // One command can read dozens of schemes and templates from the same package.
    static PACKAGE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    PACKAGE.get_or_init(find_package).as_deref()
}

fn find_package() -> Option<PathBuf> {
    for root in ["/usr/lib", "/usr/local/lib"] {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        for entry in entries.flatten() {
            let candidate = entry.path().join("site-packages/caelestia");
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }
    None
}

/// The emoji and glyph list the picker reads.
pub fn emoji_data_path() -> Option<PathBuf> {
    let local = caelestia_state_dir().join("emojis.txt");
    if local.is_file() {
        return Some(local); // a user-refreshed copy wins
    }
    let packaged = python_package_dir()?.join("data/emojis.txt");
    packaged.is_file().then_some(packaged)
}

/// The built-in colour schemes: <package>/data/schemes/<name>/<flavour>/<mode>.txt
pub fn scheme_data_dir() -> Option<PathBuf> {
    let dir = python_package_dir()?.join("data/schemes");
    dir.is_dir().then_some(dir)
}

/// Which scheme is in use, colours and all.
pub fn scheme_state_path() -> PathBuf {
    caelestia_state_dir().join("scheme.json")
}

/// Generated palettes, keyed by the hash of the wallpaper thumbnail.
pub fn scheme_cache_dir() -> PathBuf {
    caelestia_cache_dir().join("schemes")
}

pub fn wallpaper_thumbnail_path() -> PathBuf {
    caelestia_state_dir().join("wallpaper/thumbnail.jpg")
}

pub fn data_dir() -> PathBuf {
    env_dir("XDG_DATA_HOME", ".local/share")
}

/// The templates the theme layer fills in: one per application it themes.
/// They belong to the installed CLI package, so a template fix reaches us the
/// moment the package updates.
pub fn templates_dir() -> Option<PathBuf> {
    let dir = python_package_dir()?.join("data/templates");
    dir.is_dir().then_some(dir)
}

/// Templates the user dropped in themselves, rendered alongside ours.
pub fn user_templates_dir() -> PathBuf {
    caelestia_config_dir().join("templates")
}

/// Where rendered user templates land.
pub fn theme_dir() -> PathBuf {
    caelestia_state_dir().join("theme")
}

/// Write-then-rename, so a reader never sees half a theme file.
pub fn atomic_write(path: &std::path::Path, content: &str) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or(std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("theme"),
        std::process::id()
    ));
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// A slow transfer can outlive a capture's name in either directory.
fn still_at(file: &File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(open), Ok(current)) = (file.metadata(), fs::symlink_metadata(path)) else { return false };
    open.dev() == current.dev() && open.ino() == current.ino()
}

/// Capture timestamps have one-second precision. Reserve a new name before
/// writing so overlapping screenshots or recordings cannot replace each other.
pub fn write_new(
    dir: &Path,
    stamp: &str,
    extension: &str,
    write: impl FnOnce(&mut File, &Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let mut path = dir.join(format!("{stamp}{extension}"));
    let mut suffix = 0;
    let mut file = loop {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                suffix += 1;
                path = dir.join(format!("{stamp}-{suffix}{extension}"));
            }
            Err(error) => return Err(error),
        }
    };
    if let Err(error) = write(&mut file, &path) {
        if still_at(&file, &path) {
            let _ = fs::remove_file(&path);
        }
        return Err(error);
    }
    Ok(path)
}

/// Keep the fast rename on one filesystem. Across devices the reserved
/// file receives the copy, and a failed write leaves the source in place.
pub fn move_new(source: &Path, dir: &Path, stamp: &str, extension: &str) -> io::Result<PathBuf> {
    write_new(dir, stamp, extension, |file, path| {
        match fs::rename(source, path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {}
            Err(error) => return Err(error),
        }
        let mut input = File::open(source)?;
        let metadata = input.metadata()?;
        file.set_permissions(metadata.permissions())?;
        let copied = io::copy(&mut input, file)?;
        file.sync_all()?;
        if copied != metadata.len() || input.metadata()?.modified()? != metadata.modified()? || !still_at(file, path) {
            return Err(io::Error::other("capture changed while copying"));
        }
        // A new recording can already be using the same staging path.
        if still_at(&input, source) {
            fs::remove_file(source)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_notifications_keep_the_right_images() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("cae-shots-{}", std::process::id()));
        fs::create_dir(&root)?;
        let capture = |bytes: &[u8]| write_new(&root, "123", "", |file, _| file.write_all(bytes));
        let save = |path: &Path| move_new(path, &root, "123", ".png");

        let first = capture(b"first")?;
        let second = capture(b"second")?;
        fs::write(root.join("123.png"), b"original")?;
        let kept = save(&first)?;
        assert_eq!(fs::read(kept)?, b"first");
        assert_eq!(fs::read(&second)?, b"second");
        assert_eq!(fs::read(save(&second)?)?, b"second");
        assert_eq!(fs::read(root.join("123.png"))?, b"original");
        assert!(save(&first).is_err());
        assert_eq!(fs::read_dir(&root)?.count(), 3);
        fs::remove_dir_all(root)
    }

    #[test]
    fn failed_write_leaves_a_concurrent_replacement_alone() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("cae-replaced-{}", std::process::id()));
        fs::create_dir(&root)?;
        let result = write_new(&root, "123", ".mp4", |_, path| {
            fs::remove_file(path)?;
            fs::write(path, b"other")?;
            Err(io::Error::other("interrupted copy"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read(root.join("123.mp4"))?, b"other");
        fs::remove_dir_all(root)
    }
}
