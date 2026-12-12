//! The system tray, which is two DBus protocols in a trenchcoat.
//!
//! An application that wants a tray icon registers itself with the
//! StatusNotifierWatcher and then exposes `org.kde.StatusNotifierItem` on its
//! own bus name. A bar is a *host*: it registers its interest with the
//! watcher, reads the list of items, and asks each one what it looks like.
//! The menu behind a right click is a second protocol again —
//! `com.canonical.dbusmenu` — which is a tree the item hands over on request.
//!
//! Two things make this fiddlier than it sounds. The interface is named
//! `org.kde.*` by most implementations and `org.freedesktop.*` by a few, and
//! an icon arrives either as a theme name or as raw ARGB32 bytes that a
//! webview cannot display without being turned into an image first.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use zbus::blocking::{Connection, Proxy};
use zbus::names::InterfaceName;
use zbus::zvariant::{ObjectPath, OwnedValue};

mod menus;
pub use menus::{MenuEntry, click, menu};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";

/// The two names the same interface goes by. Tried in this order, because the
/// KDE one is what almost everything actually publishes.
const ITEM_INTERFACES: [&str; 2] =
    ["org.kde.StatusNotifierItem", "org.freedesktop.StatusNotifierItem"];

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// `service/path`, which is how the front end names one back to us.
    pub key: String,
    pub id: String,
    pub title: String,
    /// "Active", "Passive" or "NeedsAttention".
    pub status: String,
    /// An absolute file path, or a `data:` URI for an icon that arrived as
    /// pixels. Empty when the item gave us neither.
    pub icon: String,
    pub has_menu: bool,
}

fn connection() -> Option<Connection> {
    Connection::session().ok()
}

/// Splits the `service/path` key a front end hands back.
fn split_key(key: &str) -> Option<(&str, &str)> {
    Some(key.split_at(key.find('/')?))
}

/// The items the watcher knows about, as `:1.42/StatusNotifierItem` strings.
fn registered(connection: &Connection) -> Vec<String> {
    let Ok(proxy) = Proxy::new(connection, WATCHER, WATCHER_PATH, PROPERTIES)
    else {
        return Vec::new();
    };
    proxy
        .call::<_, _, OwnedValue>("Get", &(WATCHER, "RegisteredStatusNotifierItems"))
        .ok()
        .and_then(|value| Vec::<String>::try_from(value).ok())
        .unwrap_or_default()
}

/// Every property of one item, whichever interface name it answers to.
fn properties(connection: &Connection, service: &str, path: &str) -> Option<HashMap<String, OwnedValue>> {
    let proxy = Proxy::new(connection, service, path, PROPERTIES).ok()?;
    for interface in ITEM_INTERFACES {
        if let Ok(map) = proxy.call::<_, _, HashMap<String, OwnedValue>>("GetAll", &(interface,))
            && !map.is_empty()
        {
            return Some(map);
        }
    }
    None
}

fn string_of<'a>(properties: &'a HashMap<String, OwnedValue>, key: &str) -> &'a str {
    properties.get(key).and_then(|value| <&str>::try_from(value).ok()).unwrap_or_default()
}

/// Menu is usually an object path, but some items send a string.
fn path_of(value: &OwnedValue) -> &str {
    if let Ok(path) = <&ObjectPath>::try_from(value) {
        return path.as_str();
    }
    <&str>::try_from(value).unwrap_or_default()
}

/// The item's icon, as something a webview can load.
///
/// A theme name is resolved against the icon theme; failing that, the raw
/// pixmap the item handed over is turned into a PNG. An item that gave a name
/// we cannot find and no pixels gets nothing, and the bar draws a placeholder.
fn icon_for(properties: &mut HashMap<String, OwnedValue>) -> String {
    for (name_key, pixmap_key) in
        [("IconName", "IconPixmap"), ("AttentionIconName", "AttentionIconPixmap")]
    {
        let name = string_of(properties, name_key);
        if !name.is_empty() {
            if name.starts_with('/') {
                return name.to_string();
            }
            // Some items ship their own icons and say where: that directory
            // comes before the theme, because it is what they meant.
            let theme_path = string_of(properties, "IconThemePath");
            if !theme_path.is_empty()
                && let Some(found) = crate::icons::in_directory(theme_path, name)
            {
                return found;
            }
            if let Some(found) = crate::icons::lookup(name) {
                return found;
            }
        }
        if let Some(uri) = pixmap_uri(properties, pixmap_key) {
            return uri;
        }
    }
    String::new()
}

/// Turns the largest `a(iiay)` pixmap into a PNG data URI.
///
/// The bytes are ARGB32, most significant byte first, which is not what a PNG
/// wants: they have to be shuffled to RGBA before they mean anything.
fn pixmap_uri(properties: &mut HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    let pixmaps = Vec::<(i32, i32, Vec<u8>)>::try_from(properties.remove(key)?).ok()?;
    // The biggest one: a bar at any sane scale wants the sharpest available.
    let (width, height, mut argb) =
        pixmaps.into_iter().filter(|(w, h, _)| *w > 0 && *h > 0).max_by_key(|(w, _, _)| *w)?;

    let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    if argb.len() < expected {
        return None;
    }

    argb.truncate(expected);
    for pixel in argb.as_chunks_mut::<4>().0 {
        pixel.rotate_left(1);
    }
    png_data_uri(&argb, width as u32, height as u32)
}

/// RGBA bytes as a PNG file's worth of bytes.
///
/// Shared with the notification server, which receives pictures on the bus in
/// the same shape and writes them to its cache.
pub fn png_bytes(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    if rgba.len() < (width as usize).checked_mul(height as usize)?.checked_mul(4)? {
        return None;
    }
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut png), width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(png)
}

/// The same, as something an `<img src>` will take directly. Right for a
/// tray icon, which is tiny and sent once; wrong for anything sent often.
fn png_data_uri(rgba: &[u8], width: u32, height: u32) -> Option<String> {
    let png = png_bytes(rgba, width, height)?;
    let mut uri = String::from("data:image/png;base64,");
    append_base64(&mut uri, &png);
    Some(uri)
}

/// Base64, because pulling a crate in for thirty lines of table lookup is not
/// a dependency, it is a liability.
fn append_base64(out: &mut String, bytes: &[u8]) {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    out.reserve(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let triple = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(triple >> (18 - i * 6) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
}

fn read_items(connection: &Connection) -> Vec<Item> {
    registered(connection)
        .into_iter()
        .filter_map(|entry| {
            let (service, path) = split_key(&entry).unwrap_or((&entry, "/StatusNotifierItem"));
            let mut properties = properties(connection, service, path)?;
            let status = string_of(&properties, "Status");
            if status == "Passive" {
                return None;
            }

            let id = string_of(&properties, "Id");
            let title = string_of(&properties, "Title");
            Some(Item {
                key: format!("{service}{path}"),
                id: id.to_string(),
                title: if title.is_empty() { id } else { title }.to_string(),
                has_menu: properties.get("Menu").is_some_and(|value| !path_of(value).is_empty()),
                status: status.to_string(),
                icon: icon_for(&mut properties),
            })
        })
        .collect()
}

/// The current items, for a caller that has just started listening.
///
/// The watcher only emits when the list changes, and the first change happens
/// before the webview has subscribed — so without this the tray stays empty
/// until an application happens to add or remove an icon.
pub fn items() -> Vec<Item> {
    connection().map(|connection| read_items(&connection)).unwrap_or_default()
}

/// The desktop hosts the tray watcher on each new session bus. A preview
/// listens to the existing watcher without taking its name.
pub fn watch(serve: bool, mut on_change: impl FnMut(Arc<[Item]>)) {
    crate::signals::follow_session(|connection, _| {
        if serve {
            crate::watcher::serve();
        }
        follow(connection, &mut on_change);
    });
}

fn follow(connection: Connection, on_change: &mut impl FnMut(Arc<[Item]>)) {
    if let Ok(proxy) = Proxy::new(&connection, WATCHER, WATCHER_PATH, WATCHER) {
        let host = format!("org.kde.StatusNotifierHost-{}", std::process::id());
        let _ = connection.request_name(host.as_str());
        let _ = proxy.call::<_, _, ()>("RegisterStatusNotifierHost", &(host.as_str(),));
    }

    // Read again when the watcher says an item came or went, or an item says
    // it changed — rather than asking every item every four seconds, which
    // woke each of those applications to answer for as long as it ran.
    let heard = crate::signals::listen(&connection, &SAID, "tray").map(|(_, heard)| heard);
    let mut last: Option<Arc<[Item]>> = None;
    let diagnosing = std::env::var_os("CAELESTIA_BAR_DIAG").is_some();
    while !connection.is_closed() {
        let items = read_items(&connection);
        if connection.is_closed() {
            break;
        }
        if diagnosing && last.as_deref().map(<[Item]>::len) != Some(items.len()) {
            eprintln!("caelestia-bar[tray]: {} item(s)", items.len());
        }
        if last.as_deref() != Some(items.as_slice()) {
            // Keep one copy of potentially large, encoded icon strings.
            let snapshot: Arc<[Item]> = items.into();
            last = Some(snapshot.clone());
            on_change(snapshot);
        }
        crate::signals::wait(heard.as_ref(), LOOK_ANYWAY, SETTLE, Duration::from_secs(4));
    }
    if last.is_some_and(|items| !items.is_empty()) {
        on_change(Arc::default());
    }
}

/// What the watcher says when an item comes or goes, and what an item says
/// when anything about it changes, under either name the interface goes by.
const SAID: [&str; 4] = [
    // The session bus may be available before its external tray watcher.
    "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.kde.StatusNotifierWatcher'",
    "type='signal',interface='org.kde.StatusNotifierWatcher'",
    "type='signal',interface='org.kde.StatusNotifierItem'",
    "type='signal',interface='org.freedesktop.StatusNotifierItem'",
];

/// An application that has just started usually registers and then sets its
/// icon and title straight after: read once, when it has.
const SETTLE: Duration = Duration::from_millis(150);

/// How long the items are trusted to say what changed before they are
/// looked at anyway.
const LOOK_ANYWAY: Duration = Duration::from_secs(30);

/// A left click, which is whatever the application decided it is.
pub fn activate(key: &str, x: i32, y: i32) {
    call_item(key, "Activate", x, y);
}

pub fn secondary_activate(key: &str, x: i32, y: i32) {
    call_item(key, "SecondaryActivate", x, y);
}

fn call_item(key: &str, method: &str, x: i32, y: i32) {
    let Some((service, path)) = split_key(key) else { return };
    let Some(connection) = connection() else { return };
    for interface in ITEM_INTERFACES {
        let Ok(name) = InterfaceName::try_from(interface) else { continue };
        if let Ok(proxy) = Proxy::new(&connection, service, path, name)
            && proxy.call::<_, _, ()>(method, &(x, y)).is_ok()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        let base64 = |bytes: &[u8]| {
            let mut out = String::new();
            append_base64(&mut out, bytes);
            out
        };
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn pixmap_uses_the_largest_positive_width_and_converts_argb() {
        let value = |pixels: Vec<u8>| {
            let pixmaps = vec![(1, 1, vec![0u8; 4]), (2, 1, pixels), (3, 0, vec![])];
            OwnedValue::try_from(zbus::zvariant::Value::from(pixmaps)).unwrap()
        };
        let mut props = HashMap::from([("icon".into(), value(vec![1, 2, 3, 4, 5, 6, 7, 8, 9]))]);
        assert_eq!(pixmap_uri(&mut props, "icon"), png_data_uri(&[2, 3, 4, 1, 6, 7, 8, 5], 2, 1));
        assert!(props.is_empty());
        props.insert("icon".into(), value(vec![1, 2, 3]));
        assert!(pixmap_uri(&mut props, "icon").is_none());
    }

    #[test]
    fn menu_paths_support_object_paths_and_strings() {
        let path = ObjectPath::try_from("/Menu").unwrap();
        for value in [zbus::zvariant::Value::from(path), zbus::zvariant::Value::from("/Menu")] {
            assert_eq!(path_of(&OwnedValue::try_from(value).unwrap()), "/Menu");
        }
        assert!(path_of(&OwnedValue::from(false)).is_empty());
    }

    #[test]
    fn a_key_splits_into_a_name_and_a_path() {
        let (service, path) = split_key(":1.42/StatusNotifierItem").expect("a well formed key");
        assert_eq!(service, ":1.42");
        assert_eq!(path, "/StatusNotifierItem");
    }

    #[test]
    fn a_nested_path_keeps_its_slashes() {
        // Ayatana's items live several levels down, and splitting on the last
        // slash rather than the first loses the name.
        let (service, path) =
            split_key(":1.7/org/ayatana/NotificationItem/nm_applet").expect("a well formed key");
        assert_eq!(service, ":1.7");
        assert_eq!(path, "/org/ayatana/NotificationItem/nm_applet");
    }
}

#[cfg(test)]
mod probe {
    #[test]
    #[ignore = "diagnostic: prints each item's menu"]
    fn dump_menus() {
        for item in super::items() {
            let entries = super::menu(&item.key);
            println!("{} menu_path={} entries={}", item.id, item.has_menu, entries.len());
            for entry in entries.iter().take(4) {
                println!("   {:?} {:?} kids={}", entry.label, entry.kind, entry.children.len());
            }
        }
    }

    #[test]
    #[ignore = "diagnostic: prints what this session's tray actually exposes"]
    fn dump() {
        let connection = super::connection().expect("session bus");
        for entry in super::registered(&connection) {
            let (service, path) = match entry.split_once('/') {
                Some((s, p)) => (s.to_string(), format!("/{p}")),
                None => (entry.clone(), "/StatusNotifierItem".to_string()),
            };
            let props = super::properties(&connection, &service, &path);
            println!("{entry} -> {:?}", props.as_ref().map(|p| {
                let mut keys: Vec<_> = p.keys().cloned().collect();
                keys.sort();
                (keys, super::string_of(p, "Status"), super::string_of(p, "Id"))
            }));
        }
        for item in super::read_items(&connection) {
            let icon = &item.icon;
            println!(
                "{} icon={}",
                item.id,
                if icon.len() > 80 { format!("{}…", &icon[..80]) } else { icon.clone() }
            );
        }
    }
}
