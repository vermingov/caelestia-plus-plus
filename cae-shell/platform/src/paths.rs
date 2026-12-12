//! Local desktop paths, atomic writes and change tracking.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Legacy launcher lookups also work without HOME. Writers that require
/// a home directory use the checked functions below.
pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

pub fn state_dir_for(home: impl AsRef<Path>) -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME").map_or_else(|| home.as_ref().join(".local/state"), PathBuf::from);
    state.join("caelestia")
}

pub fn cache_dir(home: impl AsRef<Path>) -> PathBuf {
    let cache = std::env::var_os("XDG_CACHE_HOME").map_or_else(|| home.as_ref().join(".cache"), PathBuf::from);
    cache.join("caelestia")
}

pub(crate) fn shell_file_for(home: impl AsRef<Path>) -> PathBuf {
    let dir = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.as_ref().join(".config"), PathBuf::from);
    dir.join("caelestia/shell.json")
}

pub fn shell_file() -> Option<PathBuf> {
    Some(shell_file_for(std::env::var_os("HOME")?))
}

pub fn state_dir() -> Option<PathBuf> {
    Some(state_dir_for(std::env::var_os("HOME")?))
}

pub fn prefs_file() -> Option<PathBuf> {
    state_dir().map(|dir| dir.join("prefs.json"))
}

/// Players and notification senders can supply a percent-encoded local URI.
/// Ordinary filenames must never be decoded, even if they contain a '%'.
pub fn file_uri(uri: &str) -> Option<PathBuf> {
    uri.strip_prefix("file:/")?;
    url::Url::parse(uri).ok()?.to_file_path().ok()
}

/// Publish only a complete file. Readers keep the last good copy during
/// a download or encode. Separate writers never share a staging path.
pub fn replace_with(path: &Path, write: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("{}-{id}.part", std::process::id()));
    let result = write(&temp).and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub fn write_atomic(path: &Path, data: impl AsRef<[u8]>) -> io::Result<()> {
    replace_with(path, |temp| fs::write(temp, data))
}

/// Editors may keep the timestamp when swapping files. Include the inode
/// and change time so a replacement is visible on the next poll.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Revision {
    device: u64,
    inode: u64,
    changed: (i64, i64),
    size: u64,
}

pub(crate) fn revision(path: &Path) -> Option<Revision> {
    Some(revision_of(&std::fs::metadata(path).ok()?))
}

pub(crate) fn revision_of(file: &std::fs::Metadata) -> Revision {
    Revision {
        device: file.dev(),
        inode: file.ino(),
        changed: (file.ctime(), file.ctime_nsec()),
        size: file.len(),
    }
}

/// A thumbnail belongs to the underlying file even if several paths point
/// to it. The fixed-width fields avoid allocating a formatted path to hash.
pub fn file_key(file: &std::fs::Metadata) -> u64 {
    let Revision { device, inode, changed: (sec, nanos), size } = revision_of(file);
    fnv([device, inode, sec as u64, nanos as u64, size].into_iter().flat_map(u64::to_le_bytes))
}

/// The preferences, shell options, wallpaper and colour scheme.
#[derive(PartialEq, Eq)]
pub struct Stamp([Option<Revision>; 4]);

pub fn stamp() -> Stamp {
    let state = state_dir();
    let in_state = |name| revision(&state.as_ref()?.join(name));
    Stamp([
        in_state("prefs.json"),
        shell_file().as_deref().and_then(revision),
        in_state("wallpaper/path.txt"),
        in_state("scheme.json"),
    ])
}

/// FNV-1a keeps existing thumbnail and lyric cache names stable across builds.
pub fn cache_key(bytes: &[u8]) -> u64 {
    fnv(bytes.iter().copied())
}

fn fnv(bytes: impl Iterator<Item = u8>) -> u64 {
    bytes.fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_only_decode_local_paths_once() {
        assert_eq!(file_uri("file:///Music/a%20b%23c+%2520.jpg"), Some("/Music/a b#c+%20.jpg".into()));
        assert_eq!(file_uri("file://localhost/tmp/%C3%A5.png"), Some("/tmp/å.png".into()));
        for value in ["/tmp/%20", "file://elsewhere/tmp/art", "https://localhost/tmp/a", "file:relative"] {
            assert!(file_uri(value).is_none());
        }
    }

    #[test]
    fn concurrent_publications_do_not_share_partial_files() {
        let root = std::env::temp_dir().join(format!("cae-publish-{}", std::process::id()));
        let path = root.join("image.jpg");
        write_atomic(&path, "original").unwrap();
        let result = replace_with(&path, |temp| {
            fs::write(temp, "partial")?;
            assert_eq!(fs::read_to_string(&path)?, "original");
            write_atomic(&path, "complete")?;
            assert_eq!(fs::read_to_string(temp)?, "partial");
            Err(io::Error::other("interrupted download"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "complete");
        assert_eq!(root.read_dir().unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn published_fnv_vectors_keep_old_cache_names() {
        assert_eq!(cache_key(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(cache_key(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
