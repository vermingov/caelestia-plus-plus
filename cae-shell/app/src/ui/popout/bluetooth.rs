//! Bluetooth: the adapter, whether it is looking, and what it knows.

use std::time::Duration;

use cae_core::services;
use gpui::{Context, IntoElement, Render, Window, prelude::*};

use super::pieces::{caption, column, detail, entry, ghost, headline, list, row, toggle, wide};
use crate::feeds::{self, Feeds};
use crate::ui::rsx;

pub struct Bluetooth {
    adapter: services::Bluetooth,
    devices: Vec<services::Device>,
    reading: Option<gpui::Task<()>>,
}

impl Bluetooth {
    pub fn new(feeds: &Feeds, cx: &mut Context<Self>) -> Bluetooth {
        let adapter = crate::ui::watch_value(cx, &feeds.services, |feed| feed.value.bluetooth.clone(), |panel| &mut panel.adapter);
        let mut bluetooth = Bluetooth { adapter, devices: Vec::new(), reading: None };
        bluetooth.look(Duration::ZERO, cx);
        bluetooth
    }

    fn look(&mut self, after: Duration, cx: &mut Context<Self>) {
        self.reading = Some(super::read_after(cx, after, services::devices, |bluetooth, devices| {
            if bluetooth.devices == devices {
                return false;
            }
            bluetooth.devices = devices;
            true
        }));
    }

    /// Does something to the adapter or a device, and looks again once it
    /// has had time to take.
    fn ask(&mut self, wait: u64, work: impl FnOnce() + Send + 'static, cx: &mut Context<Self>) {
        feeds::act(cx, work);
        self.look(Duration::from_millis(wait), cx);
    }
}

impl Render for Bluetooth {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let adapter = &self.adapter;
        let (powered, discovering) = (adapter.powered, adapter.discovering);

        let count = self.devices.len();
        let mut found = format!("{count} device{} available", if count == 1 { "" } else { "s" });
        if adapter.connected > 0 {
            found.push_str(&format!(" ({} connected)", adapter.connected));
        }

        rsx! {
            <div base={column()}>
                <div base={row()}>
                    {headline("Bluetooth")}
                    <div
                        base={toggle(powered)}
                        id="power"
                        onClick={cx.listener(move |bluetooth, _, _, cx| {
                            bluetooth.ask(900, move || services::set_bluetooth(!powered), cx)
                        })}
                    />
                </div>
                <div base={row()}>
                    {detail("Discovering")}
                    <div
                        base={toggle(discovering)}
                        id="discover"
                        onClick={cx.listener(move |bluetooth, _, _, cx| {
                            bluetooth.ask(900, move || services::set_discovering(!discovering), cx)
                        })}
                    />
                </div>
                {caption(found)}
                <div base={list()} id="devices" class="overflow-y-scroll">
                    {for (index, device) in self.devices.iter().enumerate() {
                        <div
                            base={entry(
                                if device.connected { "bluetooth_connected" } else { "bluetooth" },
                                device.name.clone(),
                                device.connected,
                            )}
                            id={("device", index)}
                            onClick={cx.listener({
                                let (address, connect) = (device.address.clone(), !device.connected);
                                move |bluetooth, _, _, cx| {
                                    let address = address.clone();
                                    bluetooth.ask(900, move || services::connect_device(&address, connect), cx)
                                }
                            })}
                        >
                            // Forgetting is deliberate, so it is its own
                            // target rather than something the row does.
                            <div
                                base={ghost("close")}
                                id={("forget", index)}
                                onClick={cx.listener({
                                    let address = device.address.clone();
                                    move |bluetooth, _, _, cx| {
                                        cx.stop_propagation();
                                        let address = address.clone();
                                        bluetooth.ask(600, move || services::forget_device(&address), cx)
                                    }
                                })}
                            />
                        </div>
                    }}
                    {...self.devices.is_empty().then(|| detail("Nothing paired").px(gpui::px(8.)))}
                </div>
                <div base={wide("settings", "Open settings")} id="settings" onClick={|_, _, cx| super::open_settings("bluetooth", cx)} />
            </div>
        }
    }
}
