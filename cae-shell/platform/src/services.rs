//! Shared state for the status bar and settings. The background sampler
//! reads small state files and D-Bus. Device lists are requested on demand.

mod audio;
pub mod bluetooth;
mod network;
mod power;

pub use audio::{AudioNode, set_default_node, sinks, sources};
pub use bluetooth::{Bluetooth, Device, connect_device, devices, forget_device, set_bluetooth, set_discovering};
pub use network::{Ethernet, Wifi, ethernet, join, networks, networks_at_hand, rescan, set_ethernet, set_wifi, wifi_enabled};
pub use power::{Power, set_dynamic, set_power_profile};

use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::Serialize;
use zbus::blocking::Connection;

use crate::guards::{Guards, Watcher};
use crate::paths::state_dir;

/// The shell's own instance name, which is what `qs -c` wants.
const SHELL: &str = "caelestia";

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub power: Power,
    pub guards: Guards,
    pub features: Vec<Feature>,
    pub bluetooth: Bluetooth,
    /// The laptop fan-curve mode, which is a state file the shell owns rather
    /// than one of the feature hub's modes.
    pub bed_mode: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Feature {
    pub id: String,
    pub enabled: bool,
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Calls one of the shell's IPC handlers and returns what it said.
///
/// `qs` exits zero whether or not the handler exists, and says so on stdout
/// instead — so a missing target has to be read out of the reply rather than
/// out of the exit status, or every caller silently believes it succeeded.
pub fn ipc(target: &str, function: &str, args: &[&str]) -> Option<String> {
    let mut argv = vec!["-c", SHELL, "ipc", "call", target, function];
    argv.extend_from_slice(args);
    let reply = output("qs", &argv)?;
    if is_missing(&reply) {
        return None;
    }
    Some(reply)
}

/// Whether a reply is `qs` reporting that there was nobody to ask.
fn is_missing(reply: &str) -> bool {
    let reply = reply.trim();
    reply.starts_with("Target not found")
        || reply.starts_with("Function not found")
        || reply.starts_with("No such")
}

/// The system bus has one socket and reader thread shared by the services.
/// Keep healthy connections across polls and replace them after outages.
struct SystemBus {
    connection: Option<Connection>,
    retry_at: Option<Instant>,
}

impl SystemBus {
    fn get(&mut self, now: Instant, connect: impl FnOnce() -> Option<Connection>) -> Option<Connection> {
        if self.connection.as_ref().is_some_and(Connection::is_closed) {
            self.connection = None;
        }
        // Power, Bluetooth and a UI refresh can all ask in the same tick.
        // Reconnect on demand, at most once a second even on immediate EOF.
        if self.connection.is_none() && self.retry_at.is_none_or(|at| now >= at) {
            self.retry_at = Some(now + Duration::from_secs(1));
            self.connection = connect();
        }
        self.connection.clone()
    }
}

fn system_bus() -> Option<Connection> {
    static BUS: Mutex<SystemBus> = Mutex::new(SystemBus { connection: None, retry_at: None });
    BUS.lock().ok()?.get(Instant::now(), || Connection::system().ok())
}

/// Whether a one-byte state file says on.
fn flag_file(name: &str) -> Option<bool> {
    flag_in(state_dir().as_deref(), name)
}

fn flag_in(dir: Option<&Path>, name: &str) -> Option<bool> {
    let text = std::fs::read_to_string(dir?.join(name)).ok()?;
    Some(text.trim() == "1")
}

/// Switches watched by the systemd path units. The power panel and modes
/// menu must agree on which file owns each switch.
#[derive(Clone, Copy)]
pub enum ModeFlag {
    MaxPerf,
    AntiHeat,
    Dynamic,
}

impl ModeFlag {
    pub fn file(self) -> &'static str {
        match self {
            Self::MaxPerf => "max-perf",
            Self::AntiHeat => "anti-heat",
            Self::Dynamic => "dynamic",
        }
    }

    pub fn enabled(self) -> bool {
        flag_file(self.file()).unwrap_or(false)
    }

    pub fn set(self, on: bool) {
        let Some(dir) = state_dir() else { return };
        if let Err(error) = self.set_in(&dir, on) {
            eprintln!("cae: cannot update {}: {error}", self.file());
        }
    }

    fn set_in(self, dir: &Path, on: bool) -> std::io::Result<()> {
        // Clicks from different panels can run on separate workers. Keep
        // both sides of a profile change together.
        static WRITING: Mutex<()> = Mutex::new(());
        let _writing = WRITING.lock().unwrap_or_else(|error| error.into_inner());
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(self.file()), if on { "1\n" } else { "0\n" })?;
        match (self, on) {
            (Self::MaxPerf, true) => std::fs::write(dir.join(Self::Dynamic.file()), "0\n"),
            (Self::Dynamic, true) => std::fs::write(dir.join(Self::MaxPerf.file()), "0\n"),
            _ => Ok(()),
        }
    }
}

fn modes_in(dir: Option<&Path>) -> serde_json::Value {
    dir.and_then(|path| std::fs::read(path.join("features.json")).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn lid_stay() -> bool {
    modes_in(state_dir().as_deref())["lidStay"].as_bool().unwrap_or(false)
}

/// The feature modes, read from the files the shell writes rather than asked
/// for over its IPC.
///
/// `qs ipc call` boots a whole QML runtime for each question, which on a
/// three-second tick was the single largest thing this process did. The files
/// are the same source of truth the shell itself reloads from.
pub fn read_features() -> Vec<Feature> {
    features_in(state_dir().as_deref())
}

fn features_in(dir: Option<&Path>) -> Vec<Feature> {
    // Every feature the shell has, whether or not it has been used. A state
    // file only appears once something has been toggled, so reporting just
    // the ones with files hid the button on a machine that had never toggled
    // anything — and the button is how you toggle them, so it stayed hidden.
    // Off is the right answer for a feature with nothing written down.
    let modes = modes_in(dir);
    let flag = |id: &str, flag: ModeFlag| Feature {
        id: id.to_string(),
        enabled: flag_in(dir, flag.file()).unwrap_or(false),
    };
    let mode = |id: &str| Feature { id: id.to_string(), enabled: modes[id].as_bool().unwrap_or(false) };

    vec![
        flag("maxPerf", ModeFlag::MaxPerf),
        flag("antiHeat", ModeFlag::AntiHeat),
        // lidStay and caffeine share one JSON file.
        mode("lidStay"),
        mode("caffeine"),
    ]
}

/// Bed mode, from the state file the shell's service owns. Read rather than
/// asked for: it is one byte on disk, and a subprocess to learn it would cost
/// more than the whole rest of this tick.
fn read_bed_mode() -> Option<bool> {
    flag_file("bed-mode")
}

/// Flips it through the shell, so its toast fires and its own UI keeps up. If
/// the shell is not running there is nobody to tell, and the state file is
/// the thing the root-side path unit actually watches — so that is written
/// directly as the fallback.
pub fn toggle_bed_mode() {
    if ipc("bedMode", "toggle", &[]).is_some() {
        return;
    }
    let Some(current) = read_bed_mode() else { return };
    let Some(dir) = state_dir() else { return };
    let _ = std::fs::write(dir.join("bed-mode"), if current { "0\n" } else { "1\n" });
}

pub fn read(guards: Guards) -> Snapshot {
    Snapshot {
        power: power::read(),
        guards,
        features: read_features(),
        bluetooth: bluetooth::read(),
        bed_mode: read_bed_mode(),
    }
}

/// Read once on subscription and every five seconds afterwards. A request
/// made during a read stays queued so the next refresh runs immediately.
pub fn watch(watcher: &Watcher, requests: Option<Receiver<()>>, mut publish: impl FnMut(&Snapshot) -> bool) {
    const INTERVAL: Duration = Duration::from_secs(5);
    let mut last = None;
    loop {
        let snapshot = read(watcher.read());
        if last.as_ref() != Some(&snapshot) {
            if !publish(&snapshot) {
                return;
            }
            last = Some(snapshot);
        }
        if let Some(requests) = &requests {
            if let Err(RecvTimeoutError::Disconnected) = requests.recv_timeout(INTERVAL) {
                return;
            }
        } else {
            std::thread::sleep(INTERVAL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unavailable_bus_is_retried_on_demand_after_one_cooldown() {
        let mut bus = SystemBus { connection: None, retry_at: None };
        let start = Instant::now();
        let mut attempts = Vec::new();
        for millis in [0, 0, 1, 999, 1000, 1001, 1999, 5000] {
            let result = bus.get(start + Duration::from_millis(millis), || {
                attempts.push(millis);
                None
            });
            assert!(result.is_none());
        }
        assert_eq!(attempts, [0, 1000, 5000]);
    }

    #[test]
    fn features_have_stable_ids_and_independent_defaults() {
        let root = std::env::temp_dir().join(format!("cae-features-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let unset = features_in(None);
        assert_eq!(
            unset.iter().map(|feature| feature.id.as_str()).collect::<Vec<_>>(),
            ["maxPerf", "antiHeat", "lidStay", "caffeine"]
        );
        assert!(unset.iter().all(|feature| !feature.enabled));
        assert_eq!(features_in(Some(&root)), unset);

        let enabled = || features_in(Some(&root)).into_iter().map(|feature| feature.enabled).collect::<Vec<_>>();
        std::fs::write(root.join("max-perf"), "1\n").unwrap();
        std::fs::write(root.join("anti-heat"), "0\n").unwrap();
        std::fs::write(root.join("features.json"), r#"{"lidStay":"1","caffeine":true}"#).unwrap();
        assert_eq!(enabled(), [true, false, false, true]);
        std::fs::write(root.join("anti-heat"), "1").unwrap();
        std::fs::write(root.join("features.json"), "{").unwrap();
        assert_eq!(enabled(), [true, true, false, false]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn first_toggle_creates_state_and_profiles_exclude_each_other() {
        let parent = std::env::temp_dir().join(format!("cae-modes-{}", std::process::id()));
        std::fs::create_dir(&parent).unwrap();
        let root = parent.join("state");
        let read = |file| flag_in(Some(&root), file);
        ModeFlag::Dynamic.set_in(&root, true).unwrap();
        assert_eq!((read("dynamic"), read("max-perf")), (Some(true), Some(false)));
        ModeFlag::AntiHeat.set_in(&root, true).unwrap();
        ModeFlag::MaxPerf.set_in(&root, true).unwrap();
        assert_eq!((read("dynamic"), read("max-perf")), (Some(false), Some(true)));
        ModeFlag::Dynamic.set_in(&root, false).unwrap();
        assert_eq!((read("max-perf"), read("anti-heat")), (Some(true), Some(true)));
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn a_missing_handler_is_not_an_answer() {
        // `qs` exits zero and prints this, so a caller that only checked the
        // exit status would take it for the handler's reply.
        assert!(is_missing("Target not found."));
        assert!(is_missing("Function not found"));
        assert!(!is_missing("connected; 0 pending; 119 rules"));
        assert!(!is_missing("on"));
    }
}
