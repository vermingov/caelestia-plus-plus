//! The three cards: keeping the machine awake, recording it, and the
//! switches that would otherwise be a panel each.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use cae_core::{gamemode, notifs, recorder, services, volume};
use gpui::{AnyElement, App, AppContext, Context, FontWeight, IntoElement, Render, SharedString, Styled, Window, div, prelude::*, px};

use crate::feeds::Feeds;
use crate::ui::controls::{chip, mix, round, switch as flip, transition};
use crate::ui::glyph::glyph;
use crate::ui::rsx;
use crate::{awake, clock, theme};

/// How often what the card shows is asked for again while it is up: a
/// recording's length, and whether one is still going.
const TICK: Duration = Duration::from_secs(1);

/// The shape every card has: a title, and what it is about under it.
fn card(children: Vec<AnyElement>) -> gpui::Div {
    rsx! {
        <div
            class="flex flex-col flex-none gap-[10px] p-[14px]"
            rounded={px(13.)}
            bg={theme::glass_tile()}
        >
            {...children}
        </div>
    }
}

/// The round mark a card leads with, lit while what it stands for is on.
fn mark(symbol: &'static str, lit: bool) -> gpui::Div {
    rsx! {
        <div
            class="flex flex-none items-center justify-center size-[38px] rounded-full"
            bg={theme::accent_tint(if lit { 0.23 } else { 0.10 })}
            text_color={theme::accent_ink()}
        >
            {glyph(symbol, px(20.))}
        </div>
    }
}

/// What a card says about itself: what it is, and what it is doing.
fn saying(what: &'static str, doing: impl Into<SharedString>) -> gpui::Div {
    rsx! {
        <div class="flex flex-col flex-1 min-w-[0px] gap-[1px]">
            <div class="flex-none font-medium" text_size={px(14.)}>{what}</div>
            <div class="flex-none" text_size={px(12.)} text_color={theme::text_dim()}>{doing.into()}</div>
        </div>
    }
}

/// Keeping the machine awake: one switch, and since when.
pub struct KeepAwake {
    _changes: gpui::Subscription,
}

impl KeepAwake {
    pub fn new(cx: &mut Context<Self>) -> KeepAwake {
        KeepAwake { _changes: awake::observe(cx) }
    }
}

impl Render for KeepAwake {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let since = awake::kept(cx);
        let on = since.is_some();
        let doing = match since {
            Some(since) => format!("Since {}", clock::at(since)),
            None => "Automatic sleep enabled".to_string(),
        };
        card(vec![
            rsx! {
                <div
                    id="keep-awake"
                    class="flex flex-none items-center gap-[12px] cursor-pointer"
                    onClick={|_, _, cx| awake::toggle(cx)}
                >
                    {mark("coffee", on)}
                    {saying("Keep awake", doing)}
                    {flip(on)}
                </div>
            }
            .into_any_element(),
        ])
    }
}

/// Recording the screen: what it is doing, how to start it, and what has
/// been made.
pub struct Recorder {
    now: Option<recorder::Recording>,
    made: Vec<recorder::Made>,
    listed: Option<(SystemTime, Instant)>,
    /// What the next recording will be of.
    region: bool,
    sound: bool,
    listing: bool,
    /// The one whose bin has been pressed once, which asks again before it
    /// goes.
    asking: Option<PathBuf>,
}

/// Only filenames and their count are displayed. Directory changes catch
/// adds, renames and removals. Periodically retry even on a coarse filesystem
/// or after a transient failure reading the directory.
fn recordings_due(last: Option<(SystemTime, Instant)>, modified: Option<SystemTime>, now: Instant) -> bool {
    match (last, modified) {
        (Some((before, read)), Some(current)) => current != before || now.duration_since(read) >= Duration::from_secs(30),
        _ => true,
    }
}

impl Recorder {
    pub fn new(cx: &mut Context<Self>) -> Recorder {
        let poll = cx.spawn(async move |card, cx| {
            loop {
                let Ok(last) = card.read_with(cx, |card: &Recorder, _| card.listed) else { return };
                let (now, updated) = cx.background_spawn(async move {
                    let modified = std::fs::metadata(recorder::folder()).and_then(|dir| dir.modified()).ok();
                    let at = Instant::now();
                    let updated = recordings_due(last, modified, at).then(|| (modified.map(|time| (time, at)), recorder::made()));
                    (recorder::now(), updated)
                }).await;
                let landed = card.update(cx, |card: &mut Recorder, cx| {
                    let mut changed = card.now.as_ref() != Some(&now);
                    card.now = Some(now);
                    if let Some((listed, made)) = updated {
                        card.listed = listed;
                        changed |= card.made != made;
                        card.made = made;
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if landed.is_err() {
                    return;
                }
                cx.background_executor().timer(TICK).await;
            }
        });
        // Never run pidof on the UI thread, or poll after this pane closes.
        cx.on_release(move |_, _| drop(poll)).detach();
        Recorder { now: None, made: Vec::new(), listed: None, region: false, sound: false, listing: false, asking: None }
    }

    fn start(&self, cx: &mut App) {
        let how: &[&str] = match (self.region, self.sound) {
            (true, true) => &["-sr"],
            (true, false) => &["-r"],
            (false, true) => &["-s"],
            (false, false) => &[],
        };
        cx.background_spawn(async move { recorder::start(how) }).detach();
    }

    /// One recording in the list: when it was made, and what can be done
    /// with it.
    fn row(&self, at: usize, made: &recorder::Made, cx: &mut Context<Self>) -> AnyElement {
        let asking = self.asking.as_deref() == Some(made.path.as_path());
        let playing = made.path.clone();
        let bin = made.path.clone();
        rsx! {
            <div class="flex flex-none items-center gap-[8px] h-[30px]">
                <div class="flex-1 min-w-[0px] truncate" text_size={px(12.)} text_color={theme::text_dim()}>
                    {clock::when_recorded(&made.name)}
                </div>
                <div
                    base={round("play_arrow", false)}
                    id={("play", at)}
                    onClick={move |_, _, cx: &mut App| {
                        let playing = playing.clone();
                        cx.background_spawn(async move { recorder::play(&playing) }).detach();
                    }}
                />
                <div
                    base={round(if asking { "delete_forever" } else { "delete" }, asking)}
                    id={("delete", at)}
                    onClick={cx.listener(move |card: &mut Recorder, _, _, cx| {
                        if card.asking.as_deref() == Some(bin.as_path()) {
                            let going = bin.clone();
                            cx.background_spawn(async move { recorder::delete(&going) }).detach();
                            card.made.retain(|made| made.path != bin);
                            card.listed = None;
                            card.asking = None;
                        } else {
                            card.asking = Some(bin.clone());
                        }
                        cx.notify();
                    })}
                />
            </div>
        }
        .into_any_element()
    }
}

impl Render for Recorder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.now.as_ref().is_some_and(|now| now.running);
        let doing = match &self.now {
            Some(now) if running => format!("Recording {}", clock::counted(now.elapsed)),
            Some(_) => "Ready".to_string(),
            None => "Checking…".to_string(),
        };
        let head = rsx! {
            <div class="flex flex-none items-center gap-[12px]">
                {mark("screen_record", running)}
                {saying("Screen recorder", doing)}
                {...(self.now.is_some() && !running).then(|| rsx! {
                    <div
                        base={chip("Record", true)}
                        id="record"
                        onClick={cx.listener(|card: &mut Recorder, _, _, cx| card.start(cx))}
                    />
                })}
                {...running.then(|| rsx! {
                    <div class="flex flex-none items-center gap-[6px]">
                        <div
                            base={round("pause", false)}
                            id="pause"
                            onClick={|_, _, cx: &mut App| cx.background_spawn(async { recorder::toggle_pause() }).detach()}
                        />
                        <div
                            base={round("stop", true)}
                            id="stop"
                            onClick={|_, _, cx: &mut App| cx.background_spawn(async { recorder::stop() }).detach()}
                        />
                    </div>
                })}
            </div>
        };

        let (region, sound, listing) = (self.region, self.sound, self.listing);
        let choices = rsx! {
            <div class="flex flex-none items-center gap-[8px]">
                <div
                    base={chip("Region", region)}
                    id="region"
                    onClick={cx.listener(|card: &mut Recorder, _, _, cx| {
                        card.region = !card.region;
                        cx.notify();
                    })}
                />
                <div
                    base={chip("Sound", sound)}
                    id="sound"
                    onClick={cx.listener(|card: &mut Recorder, _, _, cx| {
                        card.sound = !card.sound;
                        cx.notify();
                    })}
                />
                <div class="flex-1" />
                <div
                    class="flex flex-none items-center gap-[4px] cursor-pointer"
                    id="listing"
                    text_size={px(11.5)}
                    text_color={theme::text_dim()}
                    hover={|style| style.text_color(theme::text())}
                    onClick={cx.listener(|card: &mut Recorder, _, _, cx| {
                        card.listing = !card.listing;
                        card.asking = None;
                        cx.notify();
                    })}
                >
                    {format!("{} recording{}", self.made.len(), if self.made.len() == 1 { "" } else { "s" })}
                    {glyph(if listing { "unfold_less" } else { "unfold_more" }, px(15.))}
                </div>
            </div>
        };

        let mut parts = vec![head.into_any_element(), choices.into_any_element()];
        if listing && !self.made.is_empty() {
            parts.push(
                rsx! {
                    <div id="recordings" class="flex flex-col flex-none gap-[2px] overflow-y-scroll" max_h={px(132.)}>
                        {for (at, made) in self.made.iter().take(24).enumerate() {
                            {self.row(at, made, cx)}
                        }}
                    </div>
                }
                .into_any_element(),
            );
        }
        card(parts)
    }
}

/// The switches: the radios, the microphone, the modes.
pub struct Toggles {
    server: notifs::Notifs,
    muted: bool,
    bluetooth: bool,
    quiet: bool,
    wifi: Option<bool>,
    playing: bool,
    // Closing the pane or changing a radio again cancels a stale check.
    check: Option<gpui::Task<()>>,
}

impl Toggles {
    pub fn new(feeds: &Feeds, cx: &mut Context<Self>) -> Toggles {
        let muted = crate::ui::watch_value(cx, &feeds.system, |feed| {
            feed.value.microphone.as_ref().is_some_and(|mic| mic.muted)
        }, |card| &mut card.muted);
        let bluetooth = crate::ui::watch_value(cx, &feeds.services, |feed| feed.value.bluetooth.powered, |card| &mut card.bluetooth);
        let quiet = crate::ui::watch_value(cx, &feeds.notifs, |feed| feed.value.dnd, |card| &mut card.quiet);
        let mut toggles = Toggles { server: feeds.server.clone(), muted, bluetooth, quiet, wifi: None, playing: false, check: None };
        toggles.look(Duration::ZERO, cx);
        toggles
    }

    /// Ask immediately on open. After a press give the service a moment
    /// to apply the change before confirming the optimistic state.
    fn look(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let read = || (services::wifi_enabled(), gamemode::enabled());
        self.check = Some(crate::ui::read_after(cx, wait, read, |card, state| {
            if (card.wifi, card.playing) == state {
                return false;
            }
            (card.wifi, card.playing) = state;
            true
        }));
    }
}

impl Render for Toggles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, bluetooth, quiet) = (self.muted, self.bluetooth, self.quiet);
        let (wifi, playing) = (self.wifi, self.playing);
        let quietening = self.server.clone();

        let mut switches = vec![
            switch("wifi", "Wi-Fi", "wifi", wifi == Some(true), cx.listener(|card: &mut Toggles, _, _, cx| {
                let Some(wifi) = card.wifi else { return };
                cx.background_spawn(async move { services::set_wifi(!wifi) }).detach();
                // Shown at once, and asked about again in a moment: a radio
                // takes its time, and may refuse.
                card.wifi = Some(!wifi);
                card.look(Duration::from_millis(600), cx);
                cx.notify();
            })),
            switch("bluetooth", "Bluetooth", "bluetooth", bluetooth, move |_, _, cx: &mut App| {
                crate::feeds::act(cx, move || services::set_bluetooth(!bluetooth));
            }),
            switch("mic", "Microphone", if muted { "mic_off" } else { "mic" }, !muted, |_, _, cx: &mut App| {
                cx.background_spawn(async { volume::toggle_microphone() }).detach();
            }),
            switch("game", "Game mode", "sports_esports", playing, cx.listener(move |card: &mut Toggles, _, _, cx| {
                cx.background_spawn(async move { gamemode::set(!playing) }).detach();
                card.playing = !playing;
                card.look(Duration::from_millis(600), cx);
                cx.notify();
            })),
            switch("quiet", "Do not disturb", "notifications_off", quiet, move |_, _, _: &mut App| quietening.set_dnd(!quiet)),
            switch("settings", "Settings", "settings", false, |_, _, cx: &mut App| {
                cx.defer(|cx| crate::ui::settings::open(None, cx));
            }),
        ];
        let bottom = switches.split_off(3);
        rsx! {
            <div class="flex flex-col flex-none gap-[7px]">
                <div class="flex flex-none gap-[7px]">{...switches}</div>
                <div class="flex flex-none gap-[7px]">{...bottom}</div>
            </div>
        }
    }
}

/// Keep the entire cell clickable. A tick also marks enabled controls
/// when two scheme colours are hard to distinguish.
fn switch(
    id: &'static str,
    label: &'static str,
    symbol: &'static str,
    on: bool,
    pressed: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    rsx! {
        <div id={id} class="relative flex flex-1 min-w-[0px] cursor-pointer" onClick={pressed}>
            {Tile { label, symbol, on, link: id == "settings" }}
        </div>
    }
    .into_any_element()
}

#[derive(gpui::IntoElement)]
struct Tile {
    label: &'static str,
    symbol: &'static str,
    on: bool,
    link: bool,
}

impl gpui::RenderOnce for Tile {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Tile { label, symbol, on, link } = self;
        let amount = if link { 0. } else { transition("enabled", if on { 1. } else { 0. }, window, cx) };
        let face = mix(theme::white(0.065), theme::accent_tint(0.18), amount);
        let icon = mix(theme::text_dim(), theme::accent_ink(), amount);
        rsx! {
            <div
                id="surface"
                class="relative flex flex-1 flex-col items-center justify-center gap-[3px] h-[56px] min-w-[0px]"
                rounded={px(13.)}
                bg={face}
                text_color={theme::text()}
                hover={move |style| style.bg(if on { theme::accent_tint(0.26) } else { theme::white(0.125) })}
                active={|style| style.bg(theme::accent_tint(0.36))}
            >
                {glyph(symbol, px(20.)).text_color(icon)}
                <div class="font-medium" text_size={px(12.)} line_height={px(16.)}>{label}</div>
                {...(on || link).then(|| rsx! {
                    <div class="absolute" top={px(7.)} right={px(8.)} text_color={if on { theme::accent_ink() } else { theme::text_faint() }}>
                        {glyph(if link { "arrow_outward" } else { "check" }, px(14.))}
                    </div>
                })}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_listing_refreshes_on_directory_changes_and_retries() {
        let start = Instant::now();
        let stamp = SystemTime::UNIX_EPOCH;
        let last = Some((stamp, start));
        assert!(recordings_due(None, Some(stamp), start));
        assert!(!recordings_due(last, Some(stamp), start + TICK));
        assert!(recordings_due(last, Some(stamp + TICK), start + TICK));
        assert!(recordings_due(last, None, start + TICK));
        assert!(recordings_due(last, Some(stamp), start + Duration::from_secs(30)));
    }
}
