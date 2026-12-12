//! BlueZ adapter status and device actions.

use std::collections::HashMap;

use serde::Serialize;
use zbus::blocking::Proxy;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use super::system_bus;

mod discovery;
pub use discovery::{discover, reap_finished, set_discovering};

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bluetooth {
    pub powered: bool,
    pub connected: i64,
    pub discovering: bool,
}

/// A bluetooth device, as the popout lists them.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub address: String,
    pub name: String,
    pub connected: bool,
}

/// Everything BlueZ has, adapters and devices alike: by object path, then by
/// interface, then by property.
type BluezObjects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

/// Whether an object's boolean property is there and set.
fn is_set(properties: &HashMap<String, OwnedValue>, name: &str) -> bool {
    properties.get(name).and_then(|value| bool::try_from(value).ok()).unwrap_or(false)
}

fn objects() -> Option<BluezObjects> {
    let bluez = Proxy::new(&system_bus()?, "org.bluez", "/", "org.freedesktop.DBus.ObjectManager").ok()?;
    bluez.call("GetManagedObjects", &()).ok()
}

pub(super) fn read() -> Bluetooth {
    let objects = objects().unwrap_or_default();

    // The lowest path is `hci0`, which is the one `bluetoothctl` calls the
    // default; a map has no first of its own.
    let adapter = objects
        .iter()
        .filter_map(|(path, interfaces)| Some((path.as_str(), interfaces.get("org.bluez.Adapter1")?)))
        .min_by_key(|(path, _)| *path)
        .map(|(_, adapter)| adapter);
    let flag = |name: &str| adapter.is_some_and(|adapter| is_set(adapter, name));

    let connected = objects
        .values()
        .filter_map(|interfaces| interfaces.get("org.bluez.Device1"))
        .filter(|device| is_set(device, "Connected"))
        .count() as i64;

    let manual = discovery::manual_active();
    Bluetooth { powered: flag("Powered"), connected, discovering: manual && flag("Discovering") }
}

pub fn forget_device(address: &str) {
    let _ = std::process::Command::new("bluetoothctl").args(["remove", address]).status();
}

pub fn set_bluetooth(on: bool) {
    if !on {
        set_discovering(false);
    }
    let _ = std::process::Command::new("bluetoothctl")
        .args(["power", if on { "on" } else { "off" }])
        .status();
}

pub fn devices() -> Vec<Device> {
    let connected = ask(&["devices", "Connected"]);
    let addresses: std::collections::HashSet<_> = devices_in(&connected).map(|(address, _)| address).collect();
    devices_in(&ask(&["devices", "Paired"]))
        .map(|(address, name)| Device { address: address.into(), name: name.into(), connected: addresses.contains(address) })
        .collect()
}

pub fn connect_device(address: &str, connect: bool) {
    let verb = if connect { "connect" } else { "disconnect" };
    let _ = std::process::Command::new("bluetoothctl").args([verb, address]).status();
}

fn ask(args: &[&str]) -> String {
    let output = std::process::Command::new("bluetoothctl").args(args).output();
    output.map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default()
}

fn tell(args: &[&str]) -> Result<(), String> {
    let output = std::process::Command::new("bluetoothctl").args(args).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stdout);
    Err(said.lines().last().unwrap_or("bluetoothctl refused").trim().to_string())
}

/// One device, as `bluetoothctl info` describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub address: String,
    pub name: String,
    /// BlueZ's word for what kind of thing it is: `audio-headset`.
    pub kind: String,
    pub paired: bool,
    pub connected: bool,
    pub trusted: bool,
    pub blocked: bool,
    pub wakes: bool,
    /// Per cent, from the devices that say.
    pub battery: Option<u8>,
}

fn parse_info(address: &str, listing: &str) -> Info {
    let mut info = Info { address: address.to_string(), ..Info::default() };
    for line in listing.lines() {
        let Some((key, value)) = line.trim().split_once(": ") else { continue };
        let yes = value == "yes";
        match key {
            "Alias" => info.name = value.to_string(),
            "Name" if info.name.is_empty() => info.name = value.to_string(),
            "Icon" => info.kind = value.to_string(),
            "Paired" => info.paired = yes,
            "Connected" => info.connected = yes,
            "Trusted" => info.trusted = yes,
            "Blocked" => info.blocked = yes,
            "WakeAllowed" => info.wakes = yes,
            // "0x50 (80)": the number a person reads is the one in brackets.
            "Battery Percentage" => {
                info.battery = value.split(['(', ')']).nth(1).and_then(|percent| percent.trim().parse().ok());
            }
            _ => {}
        }
    }
    info
}

pub fn info(address: &str) -> Info {
    parse_info(address, &ask(&["info", address]))
}

/// "Device AA:BB:CC:DD:EE:FF Some Headphones", one a line.
fn devices_in(listing: &str) -> impl Iterator<Item = (&str, &str)> {
    listing.lines().filter_map(|line| line.strip_prefix("Device ")?.split_once(' '))
}

/// A single BlueZ snapshot supplies all device details. When more than
/// one adapter is present, let bluetoothctl select its default controller.
fn inventory(objects: &BluezObjects, paired: bool) -> Option<(Vec<Info>, Adapter)> {
    let mut adapters = objects.values().filter_map(|interfaces| interfaces.get("org.bluez.Adapter1"));
    let properties = adapters.next()?;
    if adapters.next().is_some() {
        return None;
    }
    let adapter = Adapter {
        discoverable: is_set(properties, "Discoverable"),
        pairable: is_set(properties, "Pairable"),
    };
    let mut devices = Vec::new();
    for interfaces in objects.values() {
        let Some(device) = interfaces.get("org.bluez.Device1") else { continue };
        if is_set(device, "Paired") != paired {
            continue;
        }
        let text = |key| <&str>::try_from(device.get(key)?).ok().map(str::to_owned);
        let address = text("Address")?;
        let name = text("Alias").or_else(|| text("Name")).unwrap_or_else(|| address.replace(':', "-"));
        let battery = interfaces.get("org.bluez.Battery1")
            .and_then(|values| values.get("Percentage"))
            .and_then(|value| u8::try_from(value).ok());
        devices.push(Info {
            address, name, battery, paired,
            kind: text("Icon").unwrap_or_default(),
            connected: is_set(device, "Connected"),
            trusted: is_set(device, "Trusted"),
            blocked: is_set(device, "Blocked"),
            wakes: is_set(device, "WakeAllowed"),
        });
    }
    Some((devices, adapter))
}

pub fn paired() -> (Vec<Info>, Adapter) {
    let (mut devices, adapter) = objects().and_then(|all| inventory(&all, true)).unwrap_or_else(|| {
        let devices = devices_in(&ask(&["devices", "Paired"])).map(|(address, _)| info(address)).collect();
        (devices, adapter())
    });
    // The D-Bus object map has no stable order. Ties must not move rows
    // under the pointer between scans.
    devices.sort_by_cached_key(|device| (!device.connected, device.name.to_lowercase(), device.address.clone()));
    (devices, adapter)
}

/// Skip unnamed devices until the adapter receives a display name.
pub fn nearby() -> Vec<(String, String)> {
    let mut found: Vec<_> = if let Some((nearby, _)) = objects().and_then(|all| inventory(&all, false)) {
        nearby.into_iter().map(|device| (device.address, device.name)).collect()
    } else {
        let listing = ask(&["devices", "Paired"]);
        let paired: std::collections::HashSet<_> = devices_in(&listing).map(|(address, _)| address).collect();
        devices_in(&ask(&["devices"]))
            .filter(|(address, _)| !paired.contains(address))
            .map(|(address, name)| (address.to_string(), name.to_string()))
            .collect()
    };
    found.retain(|(address, name)| {
        !address.bytes().map(|b| if b == b':' { b'-' } else { b }).eq(name.bytes())
    });
    found.sort_by_cached_key(|(address, name)| (name.to_lowercase(), address.clone()));
    found
}

/// Pairs, and then does what pairing is for: trusts it, so that it may
/// connect by itself from now on, and connects it.
pub fn pair(address: &str) -> Result<(), String> {
    tell(&["pair", address])?;
    let _ = tell(&["trust", address]);
    tell(&["connect", address])
}

pub fn set_trusted(address: &str, trusted: bool) -> Result<(), String> {
    tell(&[if trusted { "trust" } else { "untrust" }, address])
}

pub fn set_blocked(address: &str, blocked: bool) -> Result<(), String> {
    tell(&[if blocked { "block" } else { "unblock" }, address])
}

pub fn set_wakes(address: &str, wakes: bool) -> Result<(), String> {
    tell(&["wake", address, if wakes { "on" } else { "off" }])
}

/// How the adapter shows itself to other devices.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Adapter {
    pub discoverable: bool,
    pub pairable: bool,
}

fn parse_adapter(listing: &str) -> Adapter {
    let mut adapter = Adapter::default();
    for line in listing.lines() {
        match line.trim() {
            "Discoverable: yes" => adapter.discoverable = true,
            "Pairable: yes" => adapter.pairable = true,
            _ => {}
        }
    }
    adapter
}

pub fn adapter() -> Adapter {
    parse_adapter(&ask(&["show"]))
}

pub fn set_discoverable(on: bool) -> Result<(), String> {
    tell(&["discoverable", if on { "on" } else { "off" }])
}

pub fn set_pairable(on: bool) -> Result<(), String> {
    tell(&["pairable", if on { "on" } else { "off" }])
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADSET: &str = "Device 14:3F:A6:00:11:22 (public)\n\tName: WH-1000XM4\n\tAlias: Headphones\n\tClass: 0x00240404 (2360324)\n\
        \tIcon: audio-headset\n\tPaired: yes\n\tBonded: yes\n\tTrusted: yes\n\tBlocked: no\n\tConnected: yes\n\tWakeAllowed: no\n\
        \tLegacyPairing: no\n\tBattery Percentage: 0x50 (80)\n";

    #[test]
    fn a_device_is_read_for_what_the_settings_show_of_it() {
        let info = parse_info("14:3F:A6:00:11:22", HEADSET);
        assert_eq!(info.name, "Headphones", "the alias is what the person called it");
        assert_eq!(info.kind, "audio-headset");
        assert!(info.paired && info.connected && info.trusted);
        assert!(!info.blocked && !info.wakes);
        assert_eq!(info.battery, Some(80), "the number in brackets, not the hexadecimal before it");
    }

    #[test]
    fn a_device_that_says_nothing_of_a_battery_has_none() {
        assert_eq!(parse_info("AA", "Device AA\n\tName: Mouse\n\tPaired: yes\n").battery, None);
        assert_eq!(parse_info("AA", "Device AA not available\n"), Info { address: "AA".into(), ..Info::default() });
    }

    #[test]
    fn devices_are_listed_by_address_and_name() {
        let listing = "Device 14:3F:A6:00:11:22 WH-1000XM4\nDevice 7C:96:D2:AA:BB:CC Keychron K2\n[CHG] noise\n";
        assert_eq!(
            devices_in(listing).collect::<Vec<_>>(),
            [("14:3F:A6:00:11:22", "WH-1000XM4"), ("7C:96:D2:AA:BB:CC", "Keychron K2")]
        );
    }

    #[test]
    fn the_adapter_says_how_it_shows_itself() {
        let adapter = parse_adapter("Controller 00:11 (public)\n\tPowered: yes\n\tDiscoverable: no\n\tPairable: yes\n");
        assert_eq!(adapter, Adapter { discoverable: false, pairable: true });
    }

    #[test]
    fn one_snapshot_agrees_with_the_command_line_and_respects_adapter_selection() {
        use zbus::zvariant::Value;
        let mut objects = BluezObjects::new();
        let path = |name: &'static str| OwnedObjectPath::try_from(name).unwrap();
        let controller = HashMap::from([("org.bluez.Adapter1".into(), HashMap::from([("Pairable".into(), true.into())]))]);
        objects.insert(path("/org/bluez/hci0"), controller.clone());
        let text = |s: &'static str| OwnedValue::try_from(Value::from(s)).unwrap();
        objects.insert(path("/org/bluez/hci0/dev_14_3F_A6_00_11_22"), HashMap::from([
            ("org.bluez.Device1".into(), HashMap::from([
                ("Address".into(), text("14:3F:A6:00:11:22")),
                ("Alias".into(), text("Headphones")),
                ("Name".into(), text("WH-1000XM4")),
                ("Icon".into(), text("audio-headset")),
                ("Paired".into(), true.into()),
                ("Connected".into(), true.into()),
                ("Trusted".into(), true.into()),
            ])),
            ("org.bluez.Battery1".into(), HashMap::from([("Percentage".into(), 80u8.into())])),
        ]));
        let (paired, adapter) = inventory(&objects, true).unwrap();
        assert_eq!(paired, [parse_info("14:3F:A6:00:11:22", HEADSET)]);
        assert!(adapter.pairable && !adapter.discoverable);
        assert!(inventory(&objects, false).unwrap().0.is_empty());
        objects.insert(path("/org/bluez/hci1"), controller);
        assert!(inventory(&objects, true).is_none());
    }
}
