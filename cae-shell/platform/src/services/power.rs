//! Power profile daemon and automatic profile selection.

use std::collections::HashMap;

use serde::Serialize;
use zbus::blocking::Proxy;
use zbus::zvariant::{OwnedValue, Value};

use super::{ModeFlag, state_dir, system_bus};

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Power {
    /// Whether the auto-switching daemon is driving the profile, and which one
    /// it has currently picked.
    pub dynamic: bool,
    pub dynamic_tier: String,
    /// "power-saver", "balanced" or "performance"; empty if the daemon is not
    /// there.
    pub profile: String,
    pub available: Vec<String>,
    /// Why the machine is not delivering the profile it is set to — thermal
    /// throttling, usually. Empty when it is.
    pub degraded: String,
}

/// The profile daemon's name on the system bus, and its interface's. The
/// older of the two it goes by, because every version answers to it.
const PROFILES: &str = "net.hadess.PowerProfiles";
const PROFILES_PATH: &str = "/net/hadess/PowerProfiles";

fn profile_daemon() -> Option<Proxy<'static>> {
    Proxy::new(&system_bus()?, PROFILES, PROFILES_PATH, "org.freedesktop.DBus.Properties").ok()
}

/// The names in the daemon's `Profiles`, which is a list of dicts.
///
/// Listed from the thriftiest up and shown from the fastest down: the order
/// `powerprofilesctl` prints, and the one the dials were laid out in.
fn profile_names(listed: OwnedValue) -> Vec<String> {
    Vec::<HashMap<String, OwnedValue>>::try_from(listed)
        .unwrap_or_default()
        .into_iter()
        .rev()
        .filter_map(|mut profile| String::try_from(profile.remove("Profile")?).ok())
        .collect()
}

/// Asked over the bus rather than through `powerprofilesctl`, which is a
/// Python script and only a client of this same interface. Two of them every
/// five seconds was a tenth of a second of CPU each: the most expensive thing
/// the bar did at rest.
pub(super) fn read() -> Power {
    let mut daemon: HashMap<String, OwnedValue> = profile_daemon()
        .and_then(|daemon| daemon.call("GetAll", &(PROFILES,)).ok())
        .unwrap_or_default();
    let available = daemon.remove("Profiles").map(profile_names).unwrap_or_default();
    let mut text = |key: &str| daemon.remove(key).and_then(|value| String::try_from(value).ok()).unwrap_or_default();

    Power {
        profile: text("ActiveProfile"),
        available,
        // The reason alone, and nothing at all when there is none.
        degraded: text("PerformanceDegraded"),
        dynamic: ModeFlag::Dynamic.enabled(),
        dynamic_tier: state_dir()
            .and_then(|dir| std::fs::read_to_string(dir.join("dynamic-tier")).ok())
            .map(|tier| tier.trim().to_string())
            .unwrap_or_default(),
    }
}

/// Hands the profile to the auto-switching daemon, or takes it back.
///
/// The daemon watches the state file through a systemd path unit, which is
/// also how the shell drives it — there is no service to call, only a byte to
/// write. Max-perf owns the plan when it is on, so the two are never both on.
pub fn set_dynamic(on: bool) {
    ModeFlag::Dynamic.set(on);
}

pub fn set_power_profile(profile: &str) {
    let Some(daemon) = profile_daemon() else { return };
    let _ = daemon.call::<_, _, ()>("Set", &(PROFILES, "ActiveProfile", Value::from(profile)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_shown_fastest_first() {
        let profile = |name: &'static str| {
            HashMap::from([("Profile", Value::from(name)), ("CpuDriver", Value::from("amd_pstate"))])
        };
        let listed = Value::from(vec![profile("power-saver"), profile("balanced"), profile("performance")]);
        let listed = OwnedValue::try_from(listed).expect("no file descriptors in it");

        assert_eq!(profile_names(listed), ["performance", "balanced", "power-saver"]);
    }

    #[test]
    fn a_profile_list_of_the_wrong_shape_is_an_empty_one() {
        let listed = OwnedValue::try_from(Value::from("balanced")).expect("a plain string");
        assert!(profile_names(listed).is_empty());
    }
}
