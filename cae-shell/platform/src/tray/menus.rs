//! Fetch a live dbusmenu layout and send clicks to its current owner.

use std::collections::HashMap;

use serde::Serialize;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedValue, Value};

use super::{ITEM_INTERFACES, PROPERTIES, connection, path_of, properties, split_key, string_of};

const MENU_INTERFACE: &str = "com.canonical.dbusmenu";
const FIELDS: &[&str] = &["label", "enabled", "visible", "type", "toggle-type", "toggle-state"];

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MenuEntry {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    /// "standard", "separator" or "checkmark".
    pub kind: String,
    pub checked: bool,
    /// Entries of a submenu, already fetched: the tree comes in one call.
    pub children: Vec<MenuEntry>,
}

/// The item's menu, as a tree.
///
/// `GetLayout` with a depth of -1 returns the whole thing in one call, which
/// is what a popout wants: opening a submenu should not be a round trip.
pub fn menu(key: &str) -> Vec<MenuEntry> {
    let Some(connection) = connection() else { return Vec::new() };
    let Some(proxy) = menu_proxy(&connection, key) else { return Vec::new() };

    // Asking the item to refresh before reading it: menus that change with
    // state (a "Pause" that becomes "Play") only update when prompted.
    let _ = proxy.call::<_, _, bool>("AboutToShow", &(0i32,));

    let layout = |fields: &[&str]| proxy.call::<_, _, (u32, MenuNode)>("GetLayout", &(0i32, -1i32, fields));
    let Ok((_revision, root)) = layout(FIELDS).or_else(|_| layout(&[])) else { return Vec::new() };
    root.entries()
}

/// Clicks one entry. The menu is the item's, so the click has to go back to
/// it rather than being acted on here.
pub fn click(key: &str, id: i32) {
    let Some(connection) = connection() else { return };
    let Some(proxy) = menu_proxy(&connection, key) else { return };
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0);
    let _ = proxy.call::<_, _, ()>("Event", &(id, "clicked", Value::from(0i32), timestamp));
}

/// Ask again on every open or click. An item can replace its menu or
/// change owners without changing the registered key. Fetching just Menu
/// avoids transferring and decoding all the icon pixmaps.
fn menu_proxy<'a>(connection: &Connection, key: &'a str) -> Option<Proxy<'a>> {
    let (service, path) = split_key(key)?;
    let proxy = Proxy::new(connection, service, path, PROPERTIES).ok()?;
    let menu = ITEM_INTERFACES
        .iter()
        .find_map(|interface| proxy.call::<_, _, OwnedValue>("Get", &(interface, "Menu")).ok())
        // Some implementations only support bulk property lookup.
        .or_else(|| properties(connection, service, path)?.remove("Menu"))?;
    Proxy::new(connection, service, path_of(&menu).to_string(), MENU_INTERFACE).ok()
}

/// One node of a dbusmenu layout.
///
/// The wire type is `(ia{sv}av)` — and it is *not* recursive, however much it
/// looks it: a child is a variant that happens to contain another node. Which
/// is just as well, because a type that contains itself has no constant
/// signature and cannot be derived at all.
#[derive(Debug, zbus::zvariant::Type, serde::Deserialize)]
struct MenuNode {
    // The root's own id and properties are never drawn — it is the menu, not
    // an entry in it — but both have to be here or the reply does not match
    // the signature and nothing deserialises at all.
    #[allow(dead_code)]
    id: i32,
    #[allow(dead_code)]
    properties: HashMap<String, OwnedValue>,
    children: Vec<OwnedValue>,
}

impl MenuNode {
    fn entries(self) -> Vec<MenuEntry> {
        self.children.into_iter().filter_map(entry_from_value).collect()
    }
}

/// Unwraps one child variant into an entry, and its own children with it.
fn entry_from_value(value: OwnedValue) -> Option<MenuEntry> {
    // A child arrives boxed in a variant; some implementations box it twice.
    let mut inner = Value::from(value);
    while let Value::Value(nested) = inner {
        inner = *nested;
    }
    let Value::Structure(structure) = inner else { return None };

    let fields = structure.into_fields();
    let mut fields = fields.into_iter();
    let id = i32::try_from(fields.next()?).ok()?;
    let properties: HashMap<String, OwnedValue> = HashMap::try_from(
        OwnedValue::try_from(fields.next()?).ok()?,
    )
    .ok()?;
    let children: Vec<OwnedValue> =
        Vec::try_from(OwnedValue::try_from(fields.next()?).ok()?).unwrap_or_default();

    Some(entry_from_parts(id, &properties, children))
}

fn entry_from_parts(
    id: i32,
    properties: &HashMap<String, OwnedValue>,
    children: Vec<OwnedValue>,
) -> MenuEntry {
    let text = |key: &str| string_of(properties, key);
    let flag = |key: &str, fallback: bool| -> bool {
        properties.get(key).and_then(|value| bool::try_from(value).ok()).unwrap_or(fallback)
    };

    let kind = match text("type") {
        "separator" => "separator",
        // A toggle says so through `toggle-type`, not through `type`.
        _ if !text("toggle-type").is_empty() => "checkmark",
        _ => "standard",
    };
    let checked = properties
        .get("toggle-state")
        .and_then(|value| i32::try_from(value).ok())
        .unwrap_or(0)
        == 1;

    MenuEntry {
        id,
        // Menus mark their access key with an underscore, which is not
        // something a pointer-driven popout has any use for.
        label: text("label").replace('_', ""),
        enabled: flag("enabled", true) && flag("visible", true),
        kind: kind.to_string(),
        checked,
        children: children.into_iter().filter_map(entry_from_value).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_labels_toggles_and_visibility_survive_nested_variants() {
        let text = |s: &str| OwnedValue::try_from(Value::from(s)).unwrap();
        let properties = HashMap::from([
            ("label", text("_Child")),
            ("toggle-type", text("checkmark")),
            ("toggle-state", OwnedValue::from(1i32)),
            ("visible", OwnedValue::from(false)),
        ]);
        let node = Value::from((2i32, properties, Vec::<OwnedValue>::new()));
        let child = OwnedValue::try_from(Value::Value(Box::new(node))).unwrap();
        let parent = entry_from_parts(1, &HashMap::new(), vec![child, false.into()]);
        assert!(parent.enabled);
        assert_eq!(parent.children, [MenuEntry {
            id: 2, label: "Child".into(), kind: "checkmark".into(), checked: true, ..Default::default()
        }]);
    }
}
