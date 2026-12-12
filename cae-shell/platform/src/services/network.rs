//! NetworkManager device and access point listings.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use serde::Serialize;

/// Keep the machine-readable status words stable on translated desktops.
fn nmcli(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("nmcli").env("LC_ALL", "C").args(args).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn radio_state(status: &str) -> Option<bool> {
    match status.trim() {
        "enabled" => Some(true),
        "disabled" => Some(false),
        _ => None,
    }
}

/// A wired connection and an unassociated Wi-Fi radio can both be active.
pub fn wifi_enabled() -> Option<bool> {
    radio_state(&nmcli(&["-t", "-f", "WIFI", "general", "status"])?)
}


/// One wireless network, as the popout lists them.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Wifi {
    pub ssid: String,
    pub strength: i64,
    pub active: bool,
    /// Whether joining it needs a password we do not already have.
    pub secured: bool,
    pub known: bool,
}

/// A wired device, as the popout lists them.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Ethernet {
    pub interface: String,
    pub connected: bool,
    /// The profile it is on, which is the name a person recognises.
    pub connection: String,
}

/// The networks in range, best signal first, one entry per name.
///
/// `nmcli -t` is the parseable form: colon-separated, with colons inside a
/// field escaped as `\:`.
pub fn networks() -> Vec<Wifi> {
    wifi_list(&[])
}

/// The networks NetworkManager already has in hand, without waiting on the
/// radio. `networks` lets it scan first when what it has is stale, and that
/// is several seconds of an empty list: this one answers at once, and is what
/// to show while the other is on its way.
///
/// cae's network panel opens with it. The Tauri bar never learnt to.
pub fn networks_at_hand() -> Vec<Wifi> {
    wifi_list(&["--rescan", "no"])
}

fn wifi_list(scanning: &[&str]) -> Vec<Wifi> {
    let names = nmcli(&["-t", "-f", "NAME", "connection", "show"]).unwrap_or_default();
    let known: HashSet<_> = names.lines().map(unescape).collect();

    let list = [&["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list"], scanning].concat();
    let mut found = parse_wifi(&nmcli(&list).unwrap_or_default());
    for wifi in &mut found {
        wifi.known = known.contains(wifi.ssid.as_str());
    }
    found
}

/// `nmcli`'s list of access points as a list of networks, the one in use
/// first and the rest by strength.
///
/// A network is usually several access points: a router on two bands, a
/// house with repeaters. They are one row here, and that row is the one in
/// use if any of them is. Keeping whichever came first lost that whenever a
/// stronger access point of the same network was listed above the one the
/// machine was actually on, which is the ordinary case, and then nothing in
/// the list was marked as connected.
fn parse_wifi(listing: &str) -> Vec<Wifi> {
    let mut found: Vec<Wifi> = Vec::new();
    let mut by_ssid = HashMap::<_, usize>::new();
    for line in listing.lines() {
        let Some([in_use, ssid, signal, security]) = split_escaped(line) else { continue };
        if ssid.is_empty() {
            continue; // a hidden network is not something to offer
        }
        let (active, strength) = (in_use.trim() == "*", signal.parse().unwrap_or(0));

        if let Some(&index) = by_ssid.get(&ssid) {
            // The strength that matters is the link's own, not the best one
            // in the building.
            if active {
                let same = &mut found[index];
                (same.active, same.strength) = (true, strength);
            }
            continue;
        }
        by_ssid.insert(ssid.clone(), found.len());
        found.push(Wifi {
            active,
            strength,
            secured: !security.is_empty() && security != "--",
            known: false,
            ssid: ssid.into_owned(),
        });
    }
    found.sort_by(|a, b| b.active.cmp(&a.active).then(b.strength.cmp(&a.strength)));
    found
}

fn unescape(field: &str) -> Cow<'_, str> {
    if !field.contains('\\') {
        return Cow::Borrowed(field);
    }
    let mut text = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let Some(literal) = chars.next() else { break };
            text.push(literal);
        } else {
            text.push(c);
        }
    }
    Cow::Owned(text)
}

/// Both nmcli queries return four columns. Borrow ordinary fields and only
/// allocate for escaped separators or backslashes.
fn split_escaped(line: &str) -> Option<[Cow<'_, str>; 4]> {
    let mut escaped = false;
    let mut fields = line.split(|c| {
        let separator = c == ':' && !escaped;
        escaped = c == '\\' && !escaped;
        separator
    }).map(unescape);
    let row = [fields.next()?, fields.next()?, fields.next()?, fields.next()?];
    fields.next().is_none().then_some(row)
}

/// Joins a network. An empty password means "use what is already stored",
/// which is the right thing for one that has been joined before.
pub fn join(ssid: &str, password: &str) -> Result<(), String> {
    let mut command = std::process::Command::new("nmcli");
    command.args(["device", "wifi", "connect", ssid]);
    if !password.is_empty() {
        command.args(["password", password]);
    }
    match command.output() {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(String::from_utf8_lossy(&output.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// Asks NetworkManager to look again. The list is re-read a moment later by
/// the popout; a scan takes a second or two and nmcli returns before it is
/// done.
pub fn rescan() {
    let _ = std::process::Command::new("nmcli").args(["device", "wifi", "rescan"]).status();
}

/// The wired devices, which the original popout lists alongside the wireless
/// ones — a dock or a USB adapter is a thing you connect and disconnect.
pub fn ethernet() -> Vec<Ethernet> {
    nmcli(&["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device"])
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let [device, kind, state, connection] = split_escaped(line)?;
            if kind != "ethernet" {
                return None;
            }
            Some(Ethernet {
                interface: device.into_owned(),
                connected: state == "connected",
                connection: connection.into_owned(),
            })
        })
        .collect()
}

pub fn set_ethernet(interface: &str, connect: bool) {
    let verb = if connect { "connect" } else { "disconnect" };
    let _ = std::process::Command::new("nmcli").args(["device", verb, interface]).status();
}

pub fn set_wifi(on: bool) {
    let _ = std::process::Command::new("nmcli")
        .args(["radio", "wifi", if on { "on" } else { "off" }])
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_radio_status_can_determine_the_switch() {
        assert_eq!(radio_state("enabled\n"), Some(true));
        assert_eq!(radio_state("disabled"), Some(false));
        for status in ["", "unknown", "ethernet", "connected", "none"] {
            assert_eq!(radio_state(status), None);
        }
    }

    /// What `nmcli` printed in a flat with repeaters: the network in use is
    /// the sixth row, under a stronger access point with the same name.
    const FLAT: &str = " :H158-381_08DD:79:WPA2\n ::65:WPA2\n :TP-Link_FB8C:64:WPA1 WPA2\n ::59:\n :H158-381_08DD_5G:57:WPA2\n*:H158-381_08DD:44:WPA2\n :Lars s:32:WPA2\n";

    #[test]
    fn the_network_in_use_is_marked_even_under_a_stronger_access_point() {
        let list = parse_wifi(FLAT);

        let current: Vec<&Wifi> = list.iter().filter(|w| w.active).collect();
        assert_eq!(current.len(), 1, "exactly one network is the one in use");
        assert_eq!(current[0].ssid, "H158-381_08DD");
        assert_eq!(current[0].strength, 44, "the strength shown is the link's own");
        assert_eq!(list[0].ssid, "H158-381_08DD", "and it comes first");
    }

    #[test]
    fn access_points_of_one_network_are_one_row_and_hidden_ones_none() {
        let list = parse_wifi(FLAT);
        let names: Vec<&str> = list.iter().map(|w| w.ssid.as_str()).collect();
        assert_eq!(names, ["H158-381_08DD", "TP-Link_FB8C", "H158-381_08DD_5G", "Lars s"]);
        assert!(list.iter().all(|w| w.secured));
    }

    #[test]
    fn an_nmcli_line_splits_on_unescaped_colons_only() {
        // An SSID with a colon in it is escaped by nmcli, and splitting on it
        // would shift every field after it by one.
        let fields = split_escaped(r"*:Cafe\: Wifi:72:WPA2").unwrap();
        assert_eq!(fields, ["*", "Cafe: Wifi", "72", "WPA2"]);
    }

    #[test]
    fn an_empty_field_is_still_a_field() {
        let fields = split_escaped(":Open Network:41:").unwrap();
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[3], "");
    }

    #[test]
    fn escaped_names_match_saved_profiles_and_ties_keep_scan_order() {
        let found = parse_wifi(" :Zed:41:--\n :Cafe\\:West\\\\5G:41:WPA2\n :Zed:38:--\n");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].ssid, "Zed");
        assert_eq!(found[1].ssid, r"Cafe:West\5G");
        assert_eq!(unescape(r"Cafe\:West\\5G"), found[1].ssid);
        assert!(split_escaped(":too:few").is_none());
        assert!(split_escaped(":too:many:fields:here").is_none());
    }
}
