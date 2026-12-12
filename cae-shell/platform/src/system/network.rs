//! Select the network link shown in the status row.

use std::fs;
use std::path::Path;

use serde::Serialize;

use super::sensor;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Network {
    /// "wifi", "ethernet" or "none".
    pub kind: String,
    /// 0–100 for wifi, 100 for a wired link that is up.
    pub strength: i64,
}

/// Wireless first: a laptop with both up is on wifi as far as the icon is
/// concerned, because that is the link the person is thinking about.
pub(super) fn read(root: &Path, wireless: &Path) -> Network {
    let Ok(entries) = fs::read_dir(root) else { return Network::default() };
    let mut ethernet = false;

    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        if name == "lo" {
            continue;
        }
        let path = entry.path();
        if !sensor::read(path.join("operstate"), |state| state == "up").unwrap_or(false) {
            continue;
        }
        if path.join("wireless").is_dir() {
            return Network { kind: "wifi".to_string(), strength: wifi_strength(&name.to_string_lossy(), wireless) };
        }
        ethernet = true;
    }
    if ethernet { Network { kind: "ethernet".to_string(), strength: 100 } } else { Network::default() }
}

/// The link quality column of /proc/net/wireless, which is out of 70 on every
/// driver that reports it.
fn wifi_strength(interface: &str, wireless: &Path) -> i64 {
    let Ok(table) = fs::read_to_string(wireless) else { return 100 };
    table
        .lines()
        .find_map(|line| line.trim_start().strip_prefix(interface)?.strip_prefix(':'))
        .and_then(|fields| fields.split_ascii_whitespace().nth(1))
        .and_then(|q| q.trim_end_matches('.').parse::<f64>().ok())
        .map(|q| ((q / 70.0) * 100.0).clamp(0.0, 100.0) as i64)
        .unwrap_or(100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_wireless_takes_priority_and_missing_quality_defaults_to_full() {
        let root = std::env::temp_dir().join(format!("cae-network-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let wireless = root.join("quality");
        let read = || read(&root, &wireless);
        let link = |name: &str, state: &str| {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("operstate"), state).unwrap();
            path
        };
        link("lo", "up");
        let wifi = link("wlan0", "down");
        fs::create_dir(wifi.join("wireless")).unwrap();
        assert_eq!(read(), Network::default());
        link("eth0", "up");
        link("eth1", "up");
        assert_eq!(read(), Network { kind: "ethernet".into(), strength: 100 });
        fs::write(wifi.join("operstate"), "up").unwrap();
        assert_eq!(read(), Network { kind: "wifi".into(), strength: 100 });
        // Do not take a longer interface's reading just because it comes first.
        fs::write(&wireless, " wlan01: 0000 7. -80.\n wlan0: 0000 35. -80.").unwrap();
        assert_eq!(read().strength, 50);
        fs::write(&wireless, " wlan0: 0000 90. -80.").unwrap();
        assert_eq!(read().strength, 100);
        fs::remove_dir_all(&root).unwrap();
    }
}
