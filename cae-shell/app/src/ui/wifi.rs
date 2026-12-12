//! NetworkManager state shared by the network popout and Settings.
//! Each view owns its reads. Dismissing it does not cancel a radio command.

use std::time::Duration;

use cae_core::{network, services};
use gpui::{AppContext, Context, Task};

#[derive(Default)]
pub(super) struct Connections {
    pub radio: Option<bool>,
    pub networks: Vec<services::Wifi>,
    pub wired: Vec<services::Ethernet>,
    pub scanning: bool,
    switching: bool,
    reading: Option<Task<()>>,
    _repeat: Option<Task<()>>,
}

impl Connections {
    /// Both views open on cached results. Settings asks for a full scan
    /// immediately and periodically. The popout just refreshes the list.
    pub fn new(every: Option<Duration>, cx: &mut Context<Self>) -> Self {
        let reading = cx.spawn(async move |panel, cx| {
            let cached = cx.background_spawn(async { network::connections(services::networks_at_hand) }).await;
            let _ = panel.update(cx, |panel, cx| {
                (panel.radio, panel.networks, panel.wired) = cached;
                panel.reading = None;
                if panel.radio == Some(true) {
                    if every.is_some() {
                        return panel.rescan(cx);
                    }
                    panel.reading = Some(super::read_after(cx, Duration::ZERO, services::networks, |panel, networks| {
                        panel.reading = None;
                        super::replace_if_changed(&mut panel.networks, networks)
                    }));
                }
                cx.notify();
            });
        });
        let repeat = every.map(|interval| cx.spawn(async move |panel, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                if panel.update(cx, |panel, cx| {
                    // A periodic scan must not supersede a user action.
                    if panel.reading.is_none() {
                        panel.rescan(cx);
                    }
                }).is_err() {
                    break;
                }
            }
        }));
        Self { reading: Some(reading), _repeat: repeat, ..Default::default() }
    }

    pub fn refresh(&mut self, after: Duration, cx: &mut Context<Self>) {
        if self.switching {
            return;
        }
        let read = || network::connections(services::networks);
        self.reading = Some(super::read_after(cx, after, read, |panel, found| {
            (panel.radio, panel.networks, panel.wired) = found;
            panel.scanning = false;
            panel.reading = None;
            true
        }));
    }

    fn can_scan(&self) -> bool {
        !self.scanning && !self.switching && self.radio == Some(true)
    }

    pub fn rescan(&mut self, cx: &mut Context<Self>) {
        if !self.can_scan() {
            return;
        }
        self.scanning = true;
        cx.notify();
        self.reading = Some(cx.spawn(async move |panel, cx| {
            cx.background_spawn(async { services::rescan() }).await;
            // nmcli returns before new access points appear.
            let _ = panel.update(cx, |panel, cx| panel.refresh(Duration::from_millis(2200), cx));
        }));
    }

    fn flip(&mut self) -> Option<bool> {
        if self.switching {
            return None;
        }
        let on = !self.radio?;
        self.reading = None;
        self.scanning = false;
        self.switching = true;
        self.radio = Some(on);
        if !on {
            self.networks.clear();
        }
        Some(on)
    }

    pub fn toggle_radio(&mut self, settle: Duration, cx: &mut Context<Self>) {
        let Some(on) = self.flip() else { return };
        cx.notify();
        cx.spawn(async move |panel, cx| {
            cx.background_spawn(async move { services::set_wifi(on) }).await;
            let _ = panel.update(cx, |panel, cx| {
                panel.switching = false;
                panel.refresh(settle, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_or_busy_radios_do_not_start_work() {
        let mut panel = Connections::default();
        assert!(!panel.can_scan());
        assert_eq!(panel.flip(), None);
        panel.radio = Some(false);
        assert!(!panel.can_scan());
        assert_eq!(panel.flip(), Some(true));
        assert_eq!(panel.flip(), None);
        assert!(!panel.can_scan());
        panel.switching = false;
        assert!(panel.can_scan());
        panel.scanning = true;
        assert!(!panel.can_scan());
    }

    #[test]
    fn turning_wifi_off_discards_the_scan_but_keeps_wired_devices() {
        let mut panel = Connections {
            radio: Some(true),
            scanning: true,
            reading: Some(Task::ready(())),
            networks: vec![services::Wifi::default()],
            wired: vec![services::Ethernet::default()],
            ..Default::default()
        };
        assert_eq!(panel.flip(), Some(false));
        assert!(!panel.scanning);
        assert!(panel.reading.is_none());
        assert!(panel.networks.is_empty());
        assert_eq!(panel.wired.len(), 1);
    }
}
