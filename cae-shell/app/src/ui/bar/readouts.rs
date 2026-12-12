//! The right-hand side of the bar: dials, status glyphs, the clock, the
//! session button. Each is a function from what the feeds say to a pill.

use cae_core::volume::Volume;
use cae_core::{hypr, logo, notifs, services, system};
use gpui::{
    App, FontWeight, IntoElement, ScrollWheelEvent, SharedString, Styled, Window, div, prelude::*, px,
};

use super::pieces::{Tone, badge, pill, section, slot};
use crate::ui::glyph::glyph;
use crate::ui::dial::{Dial, dial};
use crate::ui::popout::{Hover, Kind};
use crate::ui::{gpu, rsx};
use crate::{actions, theme};

/// Entry selection stays fixed until the layout changes.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Sources {
    pub stats: bool,
    pub status: bool,
    pub firewall: bool,
    pub features: bool,
}

impl Sources {
    pub fn system(self) -> bool {
        self.stats || self.status
    }

    pub fn services(self) -> bool {
        self.firewall || self.features || self.status
    }
}

/// Only values visible on the bar can invalidate its cached strip. The
/// dashboard and popouts still receive the full, unrounded measurements.
#[derive(Default, PartialEq)]
pub(super) struct Readings {
    cpu: Option<i64>,
    ram: Option<i64>,
    show_gpu: bool,
    gpu: Option<i64>,
    battery: Option<(&'static str, Tone)>,
    bluetooth: Option<(&'static str, Tone)>,
    guards_connected: bool,
    pending: i64,
    enabled_modes: usize,
    network: Option<&'static str>,
    muted: Option<bool>,
    volume: Option<Volume>,
}

impl Readings {
    pub fn from_snapshot(
        sources: Sources,
        snapshot: &system::Snapshot,
        services: &services::Snapshot,
        layout: &logo::Layout,
    ) -> Self {
        let mut readings = Self::default();
        let percent = |n: f64| n.round() as i64;
        if sources.stats {
            readings.cpu = layout.stats.cpu.then(|| percent(snapshot.cpu));
            readings.ram = layout.stats.ram.then(|| percent(snapshot.memory));
            if layout.stats.gpu && gpu::visible(snapshot) {
                readings.show_gpu = true;
                readings.gpu = snapshot.gpu.map(percent);
            }
        }
        if sources.firewall {
            readings.guards_connected = services.guards.connected;
            readings.pending = services.guards.pending.max(0);
        }
        // The firewall entry includes the wrench unless it has its own slot.
        if sources.firewall || sources.features {
            readings.enabled_modes = services.features.iter().filter(|feature| feature.enabled).count();
        }
        if sources.status {
            let show = &layout.status;
            if show.show_microphone {
                readings.muted = snapshot.microphone.as_ref().map(|mic| mic.muted);
            }
            if show.show_audio {
                readings.volume = snapshot.volume.clone();
            }
            if show.show_battery {
                readings.battery = Some(battery(snapshot.battery.as_ref(), &services.power.profile));
            }
            if show.show_bluetooth {
                readings.bluetooth = Some(match (services.bluetooth.powered, services.bluetooth.connected) {
                    (false, _) => ("bluetooth_disabled", Tone::Dim),
                    (true, connected) if connected > 0 => ("bluetooth_connected", Tone::Lit),
                    (true, _) => ("bluetooth", Tone::Plain),
                });
            }
            if show.show_network {
                readings.network = Some(network_glyph(&snapshot.network));
            }
        }
        readings
    }
}

fn stat(name: &'static str, percent: Option<i64>, kind: Kind, hover: &Hover) -> impl IntoElement + use<> {
    let dial = rsx! {
        <div base={slot(Tone::Plain)} id={name} class="gap-[7px]">
            {dial(percent.unwrap_or_default() as f64, Dial::ring(px(18.), px(2.)))}
            <div class="font-medium" text_size={px(11.)}>{name}</div>
            // Wide enough for "100%" and never narrower: a reading that grows
            // a digit must not push everything to its right along the bar.
            <div
                class="min-w-[34px] font-medium"
                text_size={px(12.)}
                font_features={theme::tabular()}
                text_color={theme::text()}
            >
                {percent.map_or_else(|| "—".to_string(), |busy| format!("{busy}%"))}
            </div>
        </div>
    };
    hover.opens(kind, dial)
}

/// The two separators sit in the gaps beside the dials, outside the buttons.
pub fn stats(readings: &Readings, hover: &Hover) -> impl IntoElement {
    let visible = readings.cpu.is_some() || readings.ram.is_some() || readings.show_gpu;
    rsx! {
        <div base={section()} class="relative">
            {...visible.then(|| rsx! {
                <div class="absolute w-[1px] h-[14px]" left={-theme::GAP / 2.} top={px(6.)} bg={theme::white(0.14)} />
            })}
            {...readings.cpu.map(|cpu| stat("CPU", Some(cpu), Kind::Cpu, hover))}
            {...readings.ram.map(|ram| stat("RAM", Some(ram), Kind::Memory, hover))}
            {...readings.show_gpu.then(|| stat("GPU", readings.gpu, Kind::Gpu, hover))}
            {...visible.then(|| rsx! {
                <div class="absolute w-[1px] h-[14px]" right={-theme::GAP / 2.} top={px(6.)} bg={theme::white(0.14)} />
            })}
        </div>
    }
}

fn network_glyph(network: &system::Network) -> &'static str {
    match network.kind.as_str() {
        "ethernet" => "lan",
        "wifi" if network.strength > 70 => "network_wifi",
        "wifi" if network.strength > 45 => "network_wifi_3_bar",
        "wifi" if network.strength > 20 => "network_wifi_2_bar",
        "wifi" => "network_wifi_1_bar",
        _ => "wifi_off",
    }
}

/// The battery slot. With no battery it shows the power profile instead,
/// which is what the shell's own bar did on a desktop.
fn battery(battery: Option<&system::Battery>, profile: &str) -> (&'static str, Tone) {
    let Some(battery) = battery else {
        let glyph = match profile {
            "power-saver" => "energy_savings_leaf",
            "performance" => "rocket_launch",
            _ => "balance",
        };
        return (glyph, Tone::Plain);
    };
    if battery.charging {
        return ("battery_charging_full", Tone::Plain);
    }
    // Plugged in but not taking charge: the level still matters, but the plug
    // is the thing to say, because nothing is draining. And a low battery on
    // mains is not an emergency.
    if battery.on_mains {
        return ("power", Tone::Plain);
    }
    let glyph = match battery.level {
        level if level > 90 => "battery_full",
        level if level > 60 => "battery_5_bar",
        level if level > 40 => "battery_3_bar",
        level if level > 20 => "battery_2_bar",
        _ => "battery_alert",
    };
    // Flat, not charging, and nobody has noticed: the one state here that
    // has earned a colour.
    let tone = match battery.level {
        level if level <= 10 => Tone::Alert,
        level if level <= 25 => Tone::Warn,
        _ => Tone::Plain,
    };
    (glyph, tone)
}

/// Only the bell's visible state belongs to this bar. In particular,
/// replacing a progress notification can leave every pixel unchanged.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct Bell {
    open: bool,
    dnd: bool,
    unseen: usize,
}

impl Bell {
    pub fn on(feed: &notifs::Feed, output: &str) -> Self {
        let open = !feed.centre.is_empty() && feed.centre == output;
        Bell { open, dnd: feed.dnd, unseen: if open { 0 } else { feed.unseen.min(100) } }
    }
}

fn bell(summary: Bell, output: &str) -> impl IntoElement {
    let tone = if summary.open {
        Tone::Lit
    } else if summary.dnd {
        Tone::Dim
    } else {
        Tone::Plain
    };
    let screen = output.to_string();
    rsx! {
        <div base={slot(tone)} id="bell" onClick={move |_, _, cx| actions::toggle_centre(cx, screen.clone())}>
            {glyph(if summary.dnd { "notifications_off" } else { "notifications" }, px(17.))}
            {...(summary.unseen > 0).then(|| {
                badge(if summary.unseen > 99 { "99+".to_string() } else { summary.unseen.to_string() })
            })}
        </div>
    }
}

fn microphone(muted: bool, hover: &Hover) -> impl IntoElement + use<> {
    let slot = rsx! {
        <div
            base={slot(if muted { Tone::Lit } else { Tone::Plain })}
            id="microphone"
            onClick={|_, _, cx| actions::mute_microphone(cx)}
        >
            {glyph(if muted { "mic_off" } else { "mic" }, px(17.))}
        </div>
    };
    hover.opens(Kind::Microphone, slot)
}

fn volume(volume: &Volume, hover: &Hover) -> impl IntoElement + use<> {
    let name = match volume.level {
        _ if volume.muted => "volume_off",
        level if level > 55 => "volume_up",
        level if level > 0 => "volume_down",
        _ => "volume_mute",
    };
    let reading = if volume.muted { "—".to_string() } else { format!("{}%", volume.level) };

    let slot = rsx! {
        <div
            base={slot(Tone::Plain)}
            id="volume"
            onClick={|_, _, cx| actions::mute(cx)}
            onScrollWheel={|event: &ScrollWheelEvent, window: &mut Window, cx: &mut App| {
                actions::volume(cx, event.delta.pixel_delta(window.line_height()).y > px(0.));
                cx.stop_propagation();
            }}
        >
            {glyph(name, px(17.))}
            <div class="min-w-[34px]" text_size={px(12.)} font_features={theme::tabular()}>{reading}</div>
        </div>
    };
    hover.opens(Kind::Volume, slot)
}

/// The readouts, in the order the shell's own row has them.
pub fn status(readings: &Readings, summary: Bell, output: &str, hover: &Hover) -> impl IntoElement {
    rsx! {
        <div base={section()}>
            {bell(summary, output)}
            {...readings.muted.map(|muted| microphone(muted, hover))}
            {...readings.volume.as_ref().map(|level| volume(level, hover))}
            {...readings.network.map(|name| hover.opens(Kind::Network, rsx! {
                <div base={slot(Tone::Plain)} id="network">{glyph(name, px(17.))}</div>
            }))}
            {...readings.bluetooth.map(|(bluetooth_glyph, bluetooth_tone)| hover.opens(Kind::Bluetooth, rsx! {
                <div base={slot(bluetooth_tone)} id="bluetooth">{glyph(bluetooth_glyph, px(17.))}</div>
            }))}
            {...readings.battery.map(|(battery_glyph, battery_tone)| hover.opens(Kind::Battery, rsx! {
                <div base={slot(battery_tone)} id="battery">{glyph(battery_glyph, px(17.))}</div>
            }))}
        </div>
    }
}

/// The lock keys, which are not there at all until one is on. Not there,
/// rather than there and empty: an empty box in a row still has a gap on
/// each side of it, and the row would sit six pixels wider for nothing.
pub fn locks(keyboard: &hypr::Keyboard, show: &logo::Status) -> Option<impl IntoElement + use<>> {
    (show.show_lock_status && (keyboard.caps_lock || keyboard.num_lock)).then(|| {
        rsx! {
            <div class="flex flex-none items-center" text_color={theme::text_dim()}>
                {...keyboard.caps_lock.then(|| glyph("keyboard_capslock_badge", px(16.)).px(px(3.)))}
                {...keyboard.num_lock.then(|| glyph("looks_one", px(16.)).px(px(3.)))}
            </div>
        }
    })
}

/// The keyboard layout, when the config asks for it and there is one to name.
pub fn layout(keyboard: &hypr::Keyboard, show: &logo::Status) -> Option<impl IntoElement + use<>> {
    (show.show_kb_layout && !keyboard.layout.is_empty())
        .then(|| rsx! { <div base={pill(Tone::Plain)} class="px-[8px]">{keyboard.layout.to_uppercase()}</div> })
}

/// The shield: neither guard up is a struck one, up with nothing waiting is a
/// calm one, and something waiting is the one that asks to be looked at.
pub fn shield(readings: &Readings, hover: &Hover) -> impl IntoElement {
    let waiting = readings.pending > 0;
    let (name, tone) = match (readings.guards_connected, waiting) {
        (false, _) => ("gpp_bad", Tone::Dim),
        (true, true) => ("gpp_maybe", Tone::Lit),
        (true, false) => ("gpp_good", Tone::Plain),
    };
    let shield = rsx! {
        <div base={slot(tone)} id="shield" onClick={move |_, _, cx| actions::security(cx, waiting)}>
            {glyph(name, px(17.))}
            {...waiting.then(|| badge(readings.pending.to_string()))}
        </div>
    };
    hover.opens(Kind::Guards, shield)
}

/// The wrench, lit while any mode it reaches is on.
pub fn wrench(readings: &Readings, hover: &Hover) -> impl IntoElement {
    let active = readings.enabled_modes;
    let wrench = rsx! {
        <div
            base={slot(if active > 0 { Tone::Lit } else { Tone::Plain })}
            id="wrench"
            onClick={|_, _, cx| actions::features_menu(cx)}
        >
            {glyph("build", px(17.))}
            {...(active > 0).then(|| badge(active.to_string()))}
        </div>
    };
    hover.opens(Kind::Features, wrench)
}

/// The date and the time, which a hairline makes read as one thing said twice
/// rather than two readouts crowding each other.
///
/// The figures are asked for on the two texts and not on the section: a style
/// set there is inherited by the calendar glyph too, and a symbol font asked
/// for a second set of features is a second font loaded.
pub fn clock(date: &str, time: &str, hover: &Hover) -> impl IntoElement {
    let clock = rsx! {
        <div base={pill(Tone::Plain)} id="clock" class="gap-[8px] px-[11px]">
            {glyph("calendar_month", px(16.))}
            <div text_size={px(12.)} font_features={theme::tabular()} text_color={theme::text_dim()}>
                {SharedString::from(date)}
            </div>
            <div class="w-[1px] h-[12px]" bg={theme::white(0.14)} />
            <div class="font-semibold" text_size={px(12.5)} text_color={theme::text()} font_features={theme::tabular()}>
                {SharedString::from(time)}
            </div>
        </div>
    };
    hover.opens(Kind::Clock, clock)
}

/// The one control on the bar that ends the session, so it is the one thing
/// drawn in the alert colour and given no popout to linger over.
pub fn power() -> impl IntoElement {
    rsx! {
        <div
            base={pill(Tone::Alert)}
            id="power"
            class="px-[7px]"
            hover={|style| style.bg(theme::alert().opacity(0.14))}
            onClick={|_, _, cx| actions::session(cx)}
        >
            {glyph("power_settings_new", px(17.))}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bell_tracks_the_visible_count_on_each_output() {
        let mut feed = notifs::Feed { unseen: 99, ..Default::default() };
        let exact = Bell::on(&feed, "left");
        feed.unseen += 1;
        let capped = Bell::on(&feed, "left");
        assert_ne!(exact, capped);
        feed.unseen += 1;
        feed.centre = "right".into();
        assert_eq!(capped, Bell::on(&feed, "left"));
        let open = Bell::on(&feed, "right");
        assert!(open.open);
        feed.unseen = 0;
        assert_eq!(open, Bell::on(&feed, "right"));
        feed.dnd = true;
        assert_ne!(open, Bell::on(&feed, "right"));
    }

    #[test]
    fn service_indicators_follow_the_glyphs_and_badge_counts() {
        let layout = logo::layout_from(&serde_json::Value::Null, &serde_json::Value::Null);
        let mut services = services::Snapshot::default();
        let system = system::Snapshot::default();
        let shown = |sources, services: &services::Snapshot| Readings::from_snapshot(sources, &system, services, &layout);
        let firewall = Sources { firewall: true, ..Default::default() };
        let features = Sources { features: true, ..Default::default() };
        let initial = shown(firewall, &services);
        services.guards.rules = 200;
        services.bed_mode = Some(true);
        services.features.push(services::Feature::default());
        assert!(initial == shown(firewall, &services));
        services.guards.connected = true;
        assert!(initial != shown(firewall, &services));
        services.guards.pending = 7;
        assert_eq!(shown(firewall, &services).pending, 7);
        assert!(initial == shown(features, &services));
        services.features[0].enabled = true;
        let one = shown(firewall, &services);
        assert_eq!(one.enabled_modes, 1);
        assert_eq!(shown(features, &services).enabled_modes, 1);
        services.features[0].id = "other".into();
        assert!(one == shown(firewall, &services));
    }

    #[test]
    fn bluetooth_and_power_only_invalidate_visible_icons() {
        let mut layout = logo::layout_from(&serde_json::Value::Null, &serde_json::Value::Null);
        let mut system = system::Snapshot::default();
        let mut services = services::Snapshot::default();
        let sources = Sources { status: true, ..Default::default() };
        let shown = |system: &system::Snapshot, services: &services::Snapshot| {
            Readings::from_snapshot(sources, system, services, &layout)
        };
        let off = shown(&system, &services);
        services.bluetooth.discovering = true;
        assert!(off == shown(&system, &services));
        services.bluetooth.powered = true;
        assert!(off != shown(&system, &services));
        services.bluetooth.connected = 1;
        let connected = shown(&system, &services);
        assert!(connected.bluetooth == Some(("bluetooth_connected", Tone::Lit)));
        services.bluetooth.connected = 3;
        assert!(connected == shown(&system, &services));
        system.battery = Some(system::Battery::default());
        let cell = shown(&system, &services);
        services.power.profile = "performance".into();
        assert!(cell == shown(&system, &services));
        system.battery = None;
        assert!(shown(&system, &services).battery == Some(("rocket_launch", Tone::Plain)));
        layout.status.show_battery = false;
        layout.status.show_bluetooth = false;
        let hidden = Readings::from_snapshot(sources, &system, &services, &layout);
        assert!(hidden.battery.is_none() && hidden.bluetooth.is_none());
    }

    #[test]
    fn only_a_visible_change_invalidates_the_bar() {
        let mut layout = logo::Layout {
            entries: vec!["sysStats".into()],
            glass: logo::Glass::Balanced,
            reduce_motion: false,
            visualiser: logo::Visualiser::read(None, None),
            stats: logo::Stats::default(),
            status: logo::Status::default(),
        };
        let sources = Sources { stats: true, ..Default::default() };
        let services = services::Snapshot::default();
        let mut system = system::Snapshot { cpu: 4.1, ..Default::default() };
        let shown = Readings::from_snapshot(sources, &system, &services, &layout);
        system.cpu = 4.4;
        system.brightness = Some(60);
        system.gpu_celsius = Some(47.);
        assert!(shown == Readings::from_snapshot(sources, &system, &services, &layout));
        system.cpu = 4.6;
        assert!(shown != Readings::from_snapshot(sources, &system, &services, &layout));
        layout.stats.cpu = false;
        let hidden = Readings::from_snapshot(sources, &system, &services, &layout);
        system.cpu = 90.;
        assert!(hidden == Readings::from_snapshot(sources, &system, &services, &layout));
        system.gpu_type = "missing".into();
        assert!(hidden != Readings::from_snapshot(sources, &system, &services, &layout));
    }
}
