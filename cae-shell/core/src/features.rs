//! The machine's modes: the few switches that change how it behaves rather
//! than how it looks.
//!
//! Each power mode has a privileged half installed on first activation.
//! This module writes the watched files and requests setup when needed.
//! A `systemd-inhibit` process holds the lid switch while enabled.

use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use crate::services::{self, ModeFlag};
use crate::tell;

/// One switch: what it is called, what it does, and whether it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mode {
    pub id: &'static str,
    pub name: &'static str,
    pub said: &'static str,
    pub glyph: &'static str,
    pub enabled: bool,
    /// Whether its privileged half is in place. Nothing to install: true.
    pub ready: bool,
}

/// Whether a feature's privileged half is installed, by the unit it leaves
/// behind.
fn installed(mode: ModeFlag) -> bool {
    Command::new("systemctl")
        .args(["is-enabled", "--quiet", &format!("{}-sync.path", mode.file())])
        .status()
        .is_ok_and(|status| status.success())
}

/// Whether this is a machine with a lid to close.
pub fn is_laptop() -> bool {
    std::fs::read_dir("/sys/class/power_supply")
        .map(|supplies| {
            supplies.filter_map(Result::ok).any(|supply| {
                std::fs::read_to_string(supply.path().join("type")).is_ok_and(|kind| kind.trim() == "Battery")
            })
        })
        .unwrap_or(false)
}

/// Every mode there is, in the order the menu shows them.
pub fn modes() -> Vec<Mode> {
    refresh(&[], None)
}

/// Read flags on each tick. The service state is only needed on opening,
/// when a flag changes, or after a particular installer finishes.
pub fn refresh(previous: &[Mode], recheck: Option<&str>) -> Vec<Mode> {
    let mut modes = power_modes(previous, recheck, ModeFlag::enabled, installed);
    if is_laptop() {
        modes.push(Mode {
            id: "lidStay",
            name: "Stay awake on lid close",
            said: "Closing the lid neither suspends nor idles the machine",
            glyph: "laptop_windows",
            enabled: services::lid_stay(),
            ready: true,
        });
    }
    modes
}

fn power_modes(
    previous: &[Mode],
    recheck: Option<&str>,
    read: impl Fn(ModeFlag) -> bool,
    installed: impl Fn(ModeFlag) -> bool,
) -> Vec<Mode> {
    let mode = |flag, id, name, said, glyph| {
        let enabled = read(flag);
        let ready = previous
            .iter()
            .find(|old| old.id == id && old.enabled == enabled && Some(old.id) != recheck)
            .map_or_else(|| installed(flag), |old| old.ready);
        Mode { id, name, said, glyph, enabled, ready }
    };
    vec![
        mode(
            ModeFlag::MaxPerf, "maxPerf", "Maximum performance",
            "Pins the processor and the fans to their fastest", "bolt",
        ),
        mode(ModeFlag::AntiHeat, "antiHeat", "Anti-Heat", "Undervolts and lets the fans lead the heat", "ac_unit"),
        mode(
            ModeFlag::Dynamic, "dynamic", "Dynamic power",
            "Switches the power profile by what the machine is doing", "auto_mode",
        ),
    ]
}

/// Change the mode, leaving any password prompt to run independently.
pub fn set(id: &str, on: bool) {
    set_then(id, on, || {});
}

/// Signal completion even when the installer is missing, cancelled or
/// unsuccessful. Never tie the lifetime of the installer to its menu.
pub fn set_then(id: &str, on: bool, finished: impl FnOnce() + Send + 'static) {
    let mode = match id {
        "maxPerf" => {
            ModeFlag::MaxPerf.set(on);
            services::set_power_profile(if on { "performance" } else { "balanced" });
            crate::gamemode::set(on);
            Some(ModeFlag::MaxPerf)
        }
        "antiHeat" => {
            ModeFlag::AntiHeat.set(on);
            Some(ModeFlag::AntiHeat)
        }
        "dynamic" => {
            services::set_dynamic(on);
            Some(ModeFlag::Dynamic)
        }
        "lidStay" => {
            hold_the_lid(Some(on));
            None
        }
        _ => None,
    };
    let setup = mode.filter(|_| on).and_then(install);
    if id == "antiHeat" {
        tell::said(
            if on { "Anti-Heat on" } else { "Anti-Heat off" },
            if on { "Undervolted, and the fans lead the heat" } else { "Stock voltages and fan behaviour" },
            "ac_unit",
        );
    }
    if let Some(mut command) = setup {
        // Start the waiter first. If the OS cannot create it, no installer
        // is left behind, and the menu's completion token is released.
        let result = std::thread::Builder::new().spawn(move || {
            if let Err(error) = command.status() {
                eprintln!("cae: cannot start setup: {error}");
            }
            finished();
        });
        if let Err(error) = result {
            eprintln!("cae: cannot create setup worker: {error}");
        }
    } else {
        finished();
    }
}

/// Ask the shell's own installer for the privileged half once.
fn install(mode: ModeFlag) -> Option<Command> {
    // The menu might have been open while a service changed elsewhere.
    if installed(mode) {
        return None;
    }
    let feature = mode.file();
    let home = std::env::var_os("HOME")?;
    let script = std::path::PathBuf::from(home).join(format!(".config/quickshell/caelestia/system/{feature}/install.sh"));
    if !script.is_file() {
        eprintln!("cae: no installer for {feature} at {}", script.display());
        return None;
    }
    tell::said("Setting up", "The privileged half wants your password", "key");
    let mut command = Command::new("setsid");
    command.args(["-f", "--wait", "timeout", "600", "pkexec", "bash"]).arg(script);
    Some(command)
}

/// What holds the lid open: one `systemd-inhibit`, for as long as the switch
/// is on.
fn holder() -> &'static Mutex<Option<Child>> {
    static HOLDER: OnceLock<Mutex<Option<Child>>> = OnceLock::new();
    HOLDER.get_or_init(|| Mutex::new(None))
}

fn hold_the_lid(change: Option<bool>) {
    // Serialize the saved switch with its process, including startup resume.
    let Ok(mut held) = holder().lock() else { return };
    let on = match change {
        Some(on) => {
            let Some(dir) = crate::paths::state_dir() else { return };
            let file = dir.join("features.json");
            if let Err(error) = crate::config::write_at(&file, "lidStay", on.into()) {
                return eprintln!("cae: {error}");
            }
            on
        }
        None if services::lid_stay() && held.is_none() => true,
        None => return,
    };
    if let Some(mut holding) = held.take() {
        let _ = holding.kill();
        let _ = holding.wait();
    }
    if !on {
        return;
    }
    // Held for as long as `cat` has a pipe from this process to read, which
    // is for as long as this process lives, however it ends: the kernel
    // closes the pipe, `cat` reads the end of it, and the inhibitor goes.
    //
    // Not the parent-death signal it was. That follows the thread that
    // started the child, not the process, and this is started from a thread
    // that ends straight after — so at every startup the holder was killed
    // the moment it was made, and the switch said on while the lid was not
    // held at all.
    let started = Command::new("systemd-inhibit")
        .args(["--what=handle-lid-switch:sleep:idle", "--who=Caelestia", "--why=Stay awake on lid close", "cat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn();
    *held = started.map_err(|error| eprintln!("cae: cannot hold the lid open: {error}")).ok();
}

/// Takes up again whatever was on when the shell last ran: the lid holder is
/// a process, and processes do not survive a restart.
pub fn resume() {
    hold_the_lid(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn only_a_changed_or_completed_mode_needs_another_service_check() {
        let calls = RefCell::new(Vec::new());
        let probe = |flag: ModeFlag| {
            calls.borrow_mut().push(flag.file());
            true
        };
        let open = power_modes(&[], None, |_| false, probe);
        assert_eq!(calls.take(), ["max-perf", "anti-heat", "dynamic"]);
        assert_eq!(power_modes(&open, None, |_| false, probe), open);
        assert!(calls.take().is_empty());
        power_modes(&open, Some("dynamic"), |flag| matches!(flag, ModeFlag::AntiHeat), probe);
        assert_eq!(calls.take(), ["anti-heat", "dynamic"]);
    }
}
