//! Pictures a notification carries, as files the webview is allowed to load.
//!
//! They arrive three ways — a theme name, a path to anywhere on the disk, or
//! raw pixels on the wire — and a webview can use none of them as they come.
//! A theme name means nothing to it; the asset protocol only serves a short
//! list of directories, which `/tmp/album-art-Xa3f.jpg` is not in; and pixels
//! are not a URL.
//!
//! So everything ends up as a file in one cache directory that *is* on that
//! list. A file rather than a data URI, because the feed is sent whole every
//! time it changes: three hundred notifications with their album art inline
//! would be megabytes per toast.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use zbus::zvariant::{OwnedValue, Value};

use super::{bus::string_hint, Notification};
use crate::paths;

/// The longest side a stored picture is allowed. The avatar is about forty
/// pixels across, so this is sharp at three times scale and still small.
const LONGEST_SIDE: usize = 128;

/// Nothing bigger than this is copied into the cache. A sender that points at
/// a forty-megabyte file does not get forty megabytes of this disk for it.
const LARGEST_COPY: u64 = 4 * 1024 * 1024;

/// System directories the asset protocol already serves; see
/// `tauri.conf.json`. A file under one of these is handed over as it is.
const SERVED: [&str; 4] = ["/usr/share/", "/usr/local/share/", "/opt/", "/var/lib/flatpak/exports/share/"];

/// Whether the webview can be given this path as it stands: it is under one
/// of the system directories, one of the user's own icon directories, or the
/// cache this module writes to.
fn is_served(path: &str) -> bool {
    if SERVED.iter().any(|root| path.starts_with(root)) {
        return true;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let in_home = path.strip_prefix(&home)
        .is_some_and(|tail| tail.starts_with("/.local/share/") || tail.starts_with("/.icons/"));
    in_home || cache_dir().is_some_and(|dir| Path::new(path).starts_with(dir))
}

pub(super) fn cache_dir() -> Option<PathBuf> {
    Some(paths::cache_dir(std::env::var_os("HOME")?).join("imagecache/notifs"))
}

fn picture(value: &str) -> Option<String> {
    if value.is_empty() {
        None
    } else if value.starts_with("file:") {
        servable(&paths::file_uri(value)?)
    } else if value.starts_with('/') {
        servable(Path::new(value))
    } else {
        crate::icons::lookup(value)
    }
}

/// The sender's own icon.
///
/// Usually a theme name, which goes through the same lookup the tray uses.
/// The `desktop-entry` hint is tried after it: that names the application
/// rather than an icon, but most applications name their icon after
/// themselves.
pub fn app_icon(app_icon: &str, desktop_entry: Option<&str>) -> String {
    picture(app_icon)
        .or_else(|| desktop_entry.filter(|name| !name.is_empty()).and_then(crate::icons::lookup))
        .unwrap_or_default()
}

/// The picture a notification carried.
///
/// Three hints can hold one, and the spec's order of preference is the order
/// they are tried here.
pub fn from_hints(hints: &HashMap<String, OwnedValue>) -> String {
    for key in ["image-data", "image_data"] {
        if let Some(path) = hints.get(key).and_then(raw_image) {
            return path;
        }
    }
    for key in ["image-path", "image_path"] {
        if let Some(found) = string_hint(hints, key).and_then(|value| picture(&value)) {
            return found;
        }
    }
    hints.get("icon_data").and_then(raw_image).unwrap_or_default()
}

/// A path the webview may load: the file itself if it is somewhere the asset
/// protocol serves, otherwise a copy of it in the cache.
///
/// The copy is also what keeps the history honest. Senders point at temporary
/// files and delete them; a notification from yesterday should still have its
/// picture.
fn servable(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if is_served(text) {
        return path.is_file().then(|| text.to_string());
    }

    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > LARGEST_COPY {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("png");
    store(&bytes, extension)
}

/// `(iiibiiay)`: width, height, rowstride, alpha, bits per sample, channels,
/// and the bytes. Senders really do vary every one of those, so none of them
/// can be assumed.
fn raw_image(value: &OwnedValue) -> Option<String> {
    let (rgba, width, height) = decode(value)?;
    let png = crate::tray::png_bytes(&rgba, width as u32, height as u32)?;
    store(&png, "png")
}

fn decode(value: &OwnedValue) -> Option<(Vec<u8>, usize, usize)> {
    let Value::Structure(structure) = &**value else { return None };
    let [
        Value::I32(width), Value::I32(height), Value::I32(stride), Value::Bool(alpha),
        Value::I32(8), Value::I32(channels), Value::Array(data),
    ] = structure.fields() else {
        return None;
    };
    thumbnail(
        data,
        usize::try_from(*width).ok()?,
        usize::try_from(*height).ok()?,
        usize::try_from(*stride).ok()?,
        usize::try_from(*channels).ok()?,
        *alpha,
    )
}

/// Average blocks straight from the borrowed D-Bus rows. Only the avatar
/// needs an allocation, even for a full-resolution screenshot.
fn thumbnail(
    data: &[Value<'_>], width: usize, height: usize, stride: usize, channels: usize, alpha: bool,
) -> Option<(Vec<u8>, usize, usize)> {
    if width == 0 || height == 0 || !matches!(channels, 3 | 4) {
        return None;
    }
    // Padding after the last row is optional. Validate all offsets before
    // using the sender's dimensions to size or index a buffer.
    let row = width.checked_mul(channels)?;
    if stride < row || (height - 1).checked_mul(stride)?.checked_add(row)? > data.len() {
        return None;
    }

    let factor = width.max(height).div_ceil(LONGEST_SIDE);
    let (small_width, small_height) = (width / factor, height / factor);
    if small_width == 0 || small_height == 0 {
        return None;
    }
    let count = (factor * factor) as u64;
    let mut small = Vec::with_capacity(small_width * small_height * 4);
    for y in 0..small_height {
        for x in 0..small_width {
            let mut sum = [0u64; 4];
            for dy in 0..factor {
                let start = (y * factor + dy) * stride + x * factor * channels;
                for pixel in data[start..start + factor * channels].chunks_exact(channels) {
                    for (total, sample) in sum.iter_mut().zip(pixel) {
                        let Value::U8(byte) = sample else { return None };
                        *total += u64::from(*byte);
                    }
                }
            }
            if channels == 3 || !alpha {
                sum[3] = 255 * count;
            }
            small.extend(sum.map(|total| (total / count) as u8));
        }
    }
    Some((small, small_width, small_height))
}

/// Writes bytes into the cache under a name made from their content, so the
/// same picture sent a hundred times is one file.
fn store(bytes: &[u8], extension: &str) -> Option<String> {
    let dir = cache_dir()?;

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let path = dir.join(format!("{:016x}.{extension}", hasher.finish()));

    if !path.metadata().is_ok_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64) {
        paths::write_atomic(&path, bytes).ok()?;
    }
    path.to_str().map(str::to_string)
}

/// Makes a notification restored from disk loadable.
///
/// The QML server stored what the sender sent: an icon *name*, which its own
/// image provider resolved at draw time, and sometimes an `image://` URL that
/// only Qt understands. A webview can load neither, so they are resolved once
/// here — after which the entry is saved in the new shape and never needs it
/// again.
pub fn normalise(notif: &mut super::Notification) -> bool {
    let mut changed = false;
    if notif.image.starts_with("image://") {
        notif.image.clear();
        changed = true;
    }
    if !notif.app_icon.is_empty() && !is_served(&notif.app_icon) {
        notif.app_icon = app_icon(&notif.app_icon, None);
        changed = true;
    }
    changed
}

/// Deletes every cached picture no notification points at any more.
///
/// Run once at startup against the history that was just loaded. The QML
/// server's cache was only ever added to; a year of album art is a lot of
/// files to keep for notifications that were dismissed the day they arrived.
pub fn prune(history: &[super::Notification]) {
    let Some(dir) = cache_dir() else { return };
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    let still_used: HashSet<_> = history.iter()
        .flat_map(|n| [n.image.as_str(), n.app_icon.as_str()])
        .filter(|value| !value.is_empty())
        .collect();
    for entry in entries.flatten() {
        let path = entry.path();
        let kept = path.to_str().is_some_and(|text| still_used.contains(text));
        if !kept && path.is_file() {
            let _ = std::fs::remove_file(path);
        }
    }
}

// History can release a picture while a native toast or an earlier feed
// still uses it. Keep weak readers and delay deletion for webview clients.
pub(super) struct Retention {
    dir: PathBuf,
    readers: Vec<Weak<Notification>>,
    candidates: HashMap<PathBuf, Option<Instant>>,
    changes: usize,
}

impl Retention {
    const BATCH: usize = 64;
    const MAX_CANDIDATES: usize = 4096;

    pub fn new(dir: PathBuf) -> Self {
        Self { dir, readers: Vec::new(), candidates: HashMap::new(), changes: 0 }
    }

    pub fn watch(&mut self, n: &Arc<Notification>) {
        let mut cached = false;
        for path in [&n.image, &n.app_icon] {
            let file = Path::new(path);
            if file.parent() != Some(&self.dir) {
                continue;
            }
            // Only our content-addressed names. Leave staging files and
            // legacy cache contents alone.
            let Some(name) = file.file_name().and_then(|s| s.to_str()) else { continue };
            let Some((hash, extension)) = name.split_once('.') else { continue };
            if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || extension.contains('.') {
                continue;
            }
            cached = true;
            // Under overload leave excess files for the existing startup
            // sweep instead of accumulating an unlimited list of names.
            if let Some(since) = self.candidates.get_mut(file) {
                *since = None;
            } else if self.candidates.len() < Self::MAX_CANDIDATES {
                self.candidates.insert(file.to_owned(), None);
            }
        }
        if cached {
            self.readers.push(Arc::downgrade(n));
            self.changes += 1;
            if self.changes.is_multiple_of(Self::BATCH) {
                self.readers.retain(|n| n.strong_count() > 0);
            }
        }
    }

    // A missing or unreadable history must not cause another disk read
    // on every subsequent notification.
    pub fn take_due(&mut self) -> bool {
        if self.changes < Self::BATCH {
            return false;
        }
        self.changes = 0;
        true
    }

    pub fn expired(&mut self, history: &[Notification], now: Instant) -> Vec<PathBuf> {
        let readers: Vec<_> = self.readers.iter().filter_map(Weak::upgrade).collect();
        let held: HashSet<_> = history.iter().chain(readers.iter().map(Arc::as_ref))
            .flat_map(|n| [Path::new(&n.image), Path::new(&n.app_icon)]).collect();
        let mut gone = Vec::new();
        self.candidates.retain(|path, since| {
            if held.contains(path.as_path()) {
                *since = None;
            } else if gone.len() < 2 * Self::BATCH
                && now.duration_since(*since.get_or_insert(now)) >= Duration::from_secs(30)
            {
                gone.push(path.clone());
                return false;
            }
            true
        });
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_cleanup_respects_disk_history_and_delayed_clients() {
        let mut images = Retention::new(PathBuf::from("cache"));
        let picture = "cache/1234567890abcdef.png";
        for image in [picture, "elsewhere/0123456789abcdef.png", "cache/unrelated.png", "cache/1234567890abcdef.1-9.part"] {
            images.watch(&Arc::new(Notification { image: image.into(), ..Default::default() }));
        }
        let now = Instant::now();
        let disk = [Notification { app_icon: picture.into(), ..Default::default() }];
        assert!(images.expired(&[], now).is_empty());
        assert!(images.expired(&disk, now + Duration::from_secs(31)).is_empty());
        assert!(images.expired(&[], now + Duration::from_secs(32)).is_empty());
        assert!(images.expired(&[], now + Duration::from_secs(61)).is_empty());
        assert_eq!(images.expired(&[], now + Duration::from_secs(62)), [PathBuf::from(picture)]);
    }

    #[test]
    fn bursts_bound_tracking_and_deletion_work() {
        let mut images = Retention::new(PathBuf::from("cache"));
        for i in 0..2 * Retention::MAX_CANDIDATES {
            let image = format!("cache/{i:016x}.png");
            images.watch(&Arc::new(Notification { image, ..Default::default() }));
        }
        assert!(images.take_due());
        assert!(!images.take_due());
        assert_eq!(images.candidates.len(), Retention::MAX_CANDIDATES);
        assert!(images.readers.len() <= Retention::BATCH);
        let now = Instant::now();
        assert!(images.expired(&[], now).is_empty());
        assert_eq!(images.expired(&[], now + Duration::from_secs(30)).len(), 2 * Retention::BATCH);
    }

    #[test]
    fn already_normalised_history_does_not_need_another_write() {
        let mut old = super::super::Notification {
            image: "image://provider/old".into(),
            app_icon: "/usr/share/icons/example.png".into(),
            ..Default::default()
        };
        assert!(normalise(&mut old));
        assert!(old.image.is_empty());
        assert!(!normalise(&mut old));
    }

    #[test]
    fn a_large_picture_is_shrunk_to_fit_and_keeps_its_colour() {
        // A flat orange square, so any averaging must give the same orange.
        let (width, height) = (512, 384);
        let rgba: Vec<_> = std::iter::repeat_n([0xff, 0x80, 0x10, 0xff], width * height)
            .flatten().map(Value::U8).collect();
        let (small, small_width, small_height) = thumbnail(&rgba, width, height, width * 4, 4, true).unwrap();
        assert!(small_width.max(small_height) <= LONGEST_SIDE);
        assert_eq!(small.len(), small_width * small_height * 4);
        assert_eq!(&small[..4], &[0xff, 0x80, 0x10, 0xff]);
        // The shape survives: four by three in, four by three out.
        assert_eq!(small_width * 3, small_height * 4);
    }

    #[test]
    fn a_small_picture_is_left_alone() {
        let rgba = [1, 2, 3, 4].repeat(64 * 64);
        let data: Vec<_> = rgba.iter().copied().map(Value::U8).collect();
        let (same, width, height) = thumbnail(&data, 64, 64, 64 * 4, 4, true).unwrap();
        assert_eq!((width, height), (64, 64));
        assert_eq!(same, rgba);
    }

    #[test]
    fn a_dbus_image_tuple_decodes_without_copying_the_array() {
        let value = OwnedValue::try_from(Value::from((1, 1, 3, false, 8, 3, vec![1u8, 2, 3]))).unwrap();
        assert_eq!(decode(&value), Some((vec![1, 2, 3, 255], 1, 1)));
    }

    #[test]
    fn padded_rgb_and_alpha_flags_are_respected() {
        let data = [1, 2, 3, 99, 4, 5, 6].map(Value::U8);
        let (pixels, _, _) = thumbnail(&data, 1, 2, 4, 3, false).unwrap();
        assert_eq!(pixels, [1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(thumbnail(&data, 1, 1, 4, 4, false).unwrap().0, [1, 2, 3, 255]);
        assert!(thumbnail(&data[..6], 1, 2, 4, 3, false).is_none());
        assert!(thumbnail(&data, 1, 2, 2, 3, false).is_none());
        assert!(thumbnail(&data, usize::MAX, usize::MAX, 4, 4, true).is_none());
    }

    #[test]
    fn downsampling_averages_each_channel_and_ignores_padding() {
        let mut data = vec![Value::U8(0); 2 * 1030];
        for (start, rgba) in [(0, [0, 5, 10, 20]), (4, [4, 7, 9, 40]),
                             (1030, [9, 5, 10, 60]), (1034, [3, 3, 11, 80])] {
            data[start..start + 4].clone_from_slice(&rgba.map(Value::U8));
        }
        let (pixels, width, height) = thumbnail(&data, 256, 2, 1030, 4, true).unwrap();
        assert_eq!((width, height), (128, 1));
        assert_eq!(&pixels[..4], &[4, 5, 10, 50]);
    }

    #[test]
    fn a_theme_name_never_reaches_the_webview_as_a_name() {
        // Whatever this machine has installed, the answer is a path or
        // nothing — a bare name is something a webview cannot load.
        let icon = app_icon("utilities-terminal", None);
        assert!(icon.is_empty() || icon.starts_with('/'), "got {icon:?}");
        assert_eq!(app_icon("", None), "");
        assert_eq!(app_icon("/nonexistent/icon.png", None), "");
    }
}
