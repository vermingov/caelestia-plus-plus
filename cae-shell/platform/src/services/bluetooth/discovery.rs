//! A discovery session belongs to its caller. The manual switch and
//! Settings can scan independently, and neither can stop another client.

use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use zbus::blocking::{Connection, Proxy};

use super::objects;

pub struct Discovery(Session);

enum Session {
    Adapter(Proxy<'static>),
    Controller(Child),
}

impl Drop for Discovery {
    fn drop(&mut self) {
        match &mut self.0 {
            Session::Adapter(adapter) => {
                let _: zbus::Result<()> = adapter.call("StopDiscovery", &());
            }
            Session::Controller(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

/// BlueZ allows one session per client and adapter. Use a dedicated
/// connection for each request so closing the page cannot cancel the
/// popout's scan. Both opening and dropping belong on a worker.
pub fn discover() -> Option<Discovery> {
    if let Some(objects) = objects() {
        let mut adapters = objects.iter().filter(|(_, interfaces)| interfaces.contains_key("org.bluez.Adapter1"));
        if let Some((path, _)) = adapters.next()
            && adapters.next().is_none()
            && let Ok(bus) = Connection::system()
            && let Ok(adapter) = Proxy::new(&bus, "org.bluez", path.clone(), "org.bluez.Adapter1")
        {
            let started: zbus::Result<()> = adapter.call("StartDiscovery", &());
            if started.is_ok() {
                return Some(Discovery(Session::Adapter(adapter)));
            }
        }
    }

    // Let bluetoothctl choose the default controller on multi-adapter
    // systems. Retain the actual scanning child, never a detached wrapper.
    controller(Command::new("bluetoothctl").args(["scan", "on"]))
}

fn controller(command: &mut Command) -> Option<Discovery> {
    crate::children::bind_to_parent(command);
    let child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
    Some(Discovery(Session::Controller(child)))
}

static MANUAL: Mutex<Option<Discovery>> = Mutex::new(None);

/// A fallback can exit early, e.g. after unplugging an adapter. Reap
/// it at the next existing discovery poll without a dedicated timer.
pub fn reap_finished(scan: &mut Option<Discovery>) {
    if let Some(Discovery(Session::Controller(child))) = scan
        && let Ok(Some(_)) = child.try_wait()
    {
        *scan = None;
    }
}

/// The switch controls only this client's session. Adapter-wide discovery
/// can remain active on behalf of Settings or an unrelated application.
pub(super) fn manual_active() -> bool {
    let mut scan = MANUAL.lock().unwrap();
    reap_finished(&mut scan);
    scan.is_some()
}

/// The bar switch stays active even after its popout closes.
pub fn set_discovering(on: bool) {
    let mut scan = MANUAL.lock().unwrap();
    // A previous session may have ended when the adapter was powered off.
    *scan = None;
    if on {
        *scan = discover();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_controller_exit_is_reaped_on_the_next_poll() {
        let mut scan = controller(&mut Command::new("false"));
        assert!(scan.is_some());
        for _ in 0..100 {
            reap_finished(&mut scan);
            if scan.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("controller was not reaped");
    }

    #[test]
    fn closing_a_scan_reaps_its_own_controller_only() {
        let start = || controller(Command::new("sleep").arg("60")).unwrap();
        let first = start();
        let mut second = start();
        let Session::Controller(child) = &first.0 else { unreachable!() };
        let pid = child.id();
        drop(first);
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        let Session::Controller(child) = &mut second.0 else { unreachable!() };
        assert!(child.try_wait().unwrap().is_none());
    }
}
