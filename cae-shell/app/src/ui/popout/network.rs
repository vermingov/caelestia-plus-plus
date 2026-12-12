//! The network: what is in range, what is plugged in, and the radio.

use std::time::Duration;

use cae_core::{services, system};
use gpui::{AppContext, Context, Entity, EventEmitter, IntoElement, Render, Window, prelude::*};

use super::pieces::{caption, column, detail, entry, headline, list, meter, row, toggle, trailing, wide};
use super::{Finished, Place, join};
use crate::feeds::Feeds;
use crate::theme;
use crate::ui::rsx;
use crate::ui::wifi::Connections;

#[derive(Clone, Copy, PartialEq)]
enum Link {
    Down,
    Wired,
    Wifi(i64),
}

impl Link {
    fn shown(link: &system::Network) -> Self {
        match link.kind.as_str() {
            "ethernet" => Self::Wired,
            "wifi" => Self::Wifi(link.strength),
            _ => Self::Down,
        }
    }
}

pub struct Network {
    link: Link,
    place: Place,
    links: Entity<Connections>,
    failure: String,
}

impl EventEmitter<Finished> for Network {}

impl Network {
    pub fn new(feeds: &Feeds, place: Place, cx: &mut Context<Self>) -> Network {
        let link = crate::ui::watch_value(cx, &feeds.system, |feed| Link::shown(&feed.value.network), |panel| &mut panel.link);
        Network {
            link,
            place,
            links: cx.new(|cx| Connections::new(None, cx)),
            failure: String::new(),
        }
    }

    /// A network joined before, or an open one, needs nothing from anybody.
    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(wifi) = self.links.read(cx).networks.get(index).filter(|wifi| !wifi.active) else { return };
        let ssid = wifi.ssid.clone();
        if wifi.secured && !wifi.known {
            // A popout cannot be typed into: it is on the screen because the
            // pointer is, and has never been given the keyboard. The question
            // is put by a window that has, in the place this one is.
            let Place { at, display } = self.place;
            cx.emit(Finished);
            return join::ask(ssid, at, display, cx);
        }
        self.failure.clear();
        cx.spawn(async move |network, cx| {
            let joined = cx.background_spawn(async move { services::join(&ssid, "") }).await;
            let _ = network.update(cx, |network, cx| {
                network.failure = joined.err().unwrap_or_default();
                network.links.update(cx, |links, cx| links.refresh(Duration::ZERO, cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_wired(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(device) = self.links.read(cx).wired.get(index) else { return };
        let (interface, connect) = (device.interface.clone(), !device.connected);
        cx.background_spawn(async move { services::set_ethernet(&interface, connect) }).detach();
        self.links.update(cx, |links, cx| links.refresh(Duration::from_millis(1200), cx));
    }
}

fn plural(count: usize, one: &str) -> String {
    format!("{count} {one}{} available", if count == 1 { "" } else { "s" })
}

impl Render for Network {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let links = self.links.read(cx);
        let wireless = links.radio == Some(true);
        let status = match links.radio {
            Some(true) => plural(links.networks.len(), "network"),
            Some(false) => "Wi-Fi is off".into(),
            None => "Wi-Fi unavailable".into(),
        };
        let (name, strength) = match self.link {
            Link::Wired => ("Wired", None),
            Link::Wifi(strength) => ("Wireless", Some(strength)),
            Link::Down => ("No connection", None),
        };

        rsx! {
            <div base={column()}>
                <div base={row()}>
                    {headline("Wi-Fi")}
                    {...links.radio.map(|on| rsx! {
                        <div
                            base={toggle(on)}
                            id="radio"
                            onClick={cx.listener(|network, _, _, cx| {
                                network.links.update(cx, |links, cx| links.toggle_radio(Duration::from_millis(900), cx));
                            })}
                        />
                    })}
                </div>
                <div base={row()}>
                    {detail(name)}
                    {caption(status)}
                </div>
                {...strength.filter(|_| wireless).map(|strength| meter(strength as f64))}
                {...wireless.then(|| rsx! {
                    <div base={list()} id="networks" class="overflow-y-scroll">
                        {for (index, wifi) in links.networks.iter().enumerate() {
                            <div
                                base={entry(if wifi.secured { "wifi_lock" } else { "wifi" }, wifi.ssid.clone(), wifi.active)}
                                id={("wifi", index)}
                                onClick={cx.listener(move |network, _, _, cx| network.choose(index, cx))}
                            >
                                {trailing(format!("{}%", wifi.strength))}
                            </div>
                        }}
                        {...links.networks.is_empty().then(|| detail("Nothing in range").px(gpui::px(8.)))}
                    </div>
                })}
                {...wireless.then(|| rsx! {
                    <div
                        base={wide("refresh", if links.scanning { "Scanning…" } else { "Rescan networks" })}
                        id="rescan"
                        when={(links.scanning, |button| button.opacity(0.7))}
                        onClick={cx.listener(|network, _, _, cx| network.links.update(cx, Connections::rescan))}
                    />
                })}
                // Wired devices, under the same roof: a dock or a USB adapter
                // is something connected and disconnected like anything else.
                {...(!links.wired.is_empty()).then(|| headline("Ethernet"))}
                {...(!links.wired.is_empty()).then(|| caption(plural(links.wired.len(), "device")))}
                {...(!links.wired.is_empty()).then(|| rsx! {
                    <div base={list()} id="wired" class="overflow-y-scroll">
                        {for (index, device) in links.wired.iter().enumerate() {
                            <div
                                base={entry(
                                    "lan",
                                    if device.connection.is_empty() { device.interface.clone() } else { device.connection.clone() },
                                    device.connected,
                                )}
                                id={("wired", index)}
                                onClick={cx.listener(move |network, _, _, cx| network.toggle_wired(index, cx))}
                            >
                                {trailing(if device.connected { "Connected" } else { "Off" })}
                            </div>
                        }}
                    </div>
                })}
                {...(!self.failure.is_empty()).then(|| detail(self.failure.clone()).text_color(theme::alert()))}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::replace_if_changed;

    #[test]
    fn unrelated_readings_leave_the_link_unchanged() {
        let mut sample = system::Snapshot::default();
        let mut link = Link::shown(&sample.network);
        sample.cpu = 65.;
        assert!(!replace_if_changed(&mut link, Link::shown(&sample.network)));
        sample.network.kind = "ethernet".into();
        assert!(replace_if_changed(&mut link, Link::shown(&sample.network)));
        sample.network.strength = 86;
        assert!(!replace_if_changed(&mut link, Link::shown(&sample.network)));
        sample.network.kind = "wifi".into();
        assert!(replace_if_changed(&mut link, Link::shown(&sample.network)));
        sample.network.strength = 74;
        assert!(replace_if_changed(&mut link, Link::shown(&sample.network)));
        assert!(matches!(link, Link::Wifi(74)));
    }
}
