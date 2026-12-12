//! Battery and charger discovery share a single walk of the power supplies.
//! Only the paths are cached. Charge, status and power are read every tick.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::sensor;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Battery {
    /// 0–100.
    pub level: i64,
    /// Actually taking charge right now.
    pub charging: bool,
    /// A charger is plugged in, which is not the same question. A laptop
    /// held at a charge threshold, or fed by a USB-C supply too weak to
    /// charge it, sits at `Not charging` with the cable in — and calling that
    /// "on battery" is how the bar came to show a red low-battery alert on a
    /// machine that was plugged in.
    pub on_mains: bool,
    /// Minutes until full, or until empty when running on it. None while the
    /// draw is too small or too erratic to divide by.
    pub minutes: Option<i64>,
}

#[derive(Default)]
pub(super) struct Power {
    battery: Option<PathBuf>,
    online: Vec<PathBuf>,
}

impl Power {
    pub(super) fn discover(root: &Path) -> Self {
        let mut power = Self::default();
        let Ok(entries) = fs::read_dir(root) else { return power };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = fs::read_to_string(path.join("type")) else { continue };
            match kind.trim() {
                // Keep the first battery in path order, independent of read_dir order.
                "Battery" if power.battery.as_ref().is_none_or(|first| &path < first) => power.battery = Some(path),
                "Mains" | "USB" | "USB_PD" | "USB_PD_DRP" => power.online.push(path.join("online")),
                _ => {}
            }
        }
        power
    }

    pub(super) fn read(&self) -> Option<Battery> {
        let path = self.battery.as_ref()?;
        let level = sensor::number(path.join("capacity"))?;
        let charging = sensor::read(path.join("status"), |state| matches!(state, "Charging" | "Full")).unwrap_or(false);
        let on_mains = self.online.iter().any(|file| sensor::read(file, |value| value == "1").unwrap_or(false));
        Some(Battery { level, charging, on_mains, minutes: remaining(path, charging) })
    }
}

/// Minutes left, from the charge counters.
///
/// Kernels report either charge (µAh) with current (µA), or energy (µWh) with
/// power (µW). Either pair divides to hours; which pair is present depends on
/// the driver, so both are tried.
fn remaining(path: &Path, charging: bool) -> Option<i64> {
    let number = |name: &str| sensor::number::<f64>(path.join(name));

    let (now, full, rate) = if let Some(now) = number("charge_now")
        && let Some(rate) = number("current_now")
    {
        (now, number("charge_full")?, rate)
    } else {
        (number("energy_now")?, number("energy_full")?, number("power_now")?)
    };

    // A rate of zero is a battery sitting still: there is no answer, and
    // "infinite" is not one worth printing.
    if rate <= 0.0 {
        return None;
    }
    let delta = if charging { (full - now).max(0.0) } else { now };
    Some((delta / rate * 60.0).round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_choice_is_stable_and_charger_state_is_independent_of_charging() {
        let root = std::env::temp_dir().join(format!("cae-power-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        assert_eq!(Power::discover(&root).read(), None);
        let device = |name: &str, kind: &str| {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("type"), kind).unwrap();
            path
        };
        let other = device("BAT1", "Battery");
        fs::write(other.join("capacity"), "76").unwrap();
        let battery = device("BAT0", "Battery");
        let dock = device("dock", "USB_PD_DRP");
        let ac = device("AC", "Mains");
        fs::write(device("unknown", "Other").join("online"), "1").unwrap();
        let power = Power::discover(&root);
        assert_eq!(power.battery, Some(battery.clone()));
        let write = |key: &str, value: &str| fs::write(battery.join(key), value).unwrap();
        write("capacity", "43");
        write("status", "Not charging");
        write("energy_now", "40");
        write("energy_full", "100");
        write("power_now", "20");
        assert_eq!(power.read(), Some(Battery { level: 43, charging: false, on_mains: false, minutes: Some(120) }));

        fs::write(dock.join("online"), "1").unwrap();
        assert_eq!(power.read(), Some(Battery { level: 43, charging: false, on_mains: true, minutes: Some(120) }));
        fs::write(dock.join("online"), "0").unwrap();
        fs::write(ac.join("online"), "1").unwrap();
        write("status", "Charging");
        write("charge_now", "75");
        write("charge_full", "100");
        assert_eq!(power.read().unwrap().minutes, Some(180), "missing current falls back to energy");
        write("current_now", "50");
        assert_eq!(power.read(), Some(Battery { level: 43, charging: true, on_mains: true, minutes: Some(30) }));
        write("current_now", "0");
        assert_eq!(power.read().unwrap().minutes, None);
        fs::remove_dir_all(root).unwrap();
    }
}
