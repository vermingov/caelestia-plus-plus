//! The row of readouts on the pill, laid out from the config's entry list.
//!
//! What the bar is made of and in what order is the person's choice, not an
//! order chosen here: a config that moves the clock moves it in this bar.
//! Anything the config names that there is no component for is skipped rather
//! than guessed at.

use std::time::Duration;

use cae_core::{hypr, logo};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, Render, ScrollWheelEvent, Styled, Window, div, prelude::*,
    canvas, px, svg,
};

use super::pieces::{Tone, section, slot};
use super::visualiser::{Space, Visualiser};
use super::workspaces::Marker;
use super::{readouts, titles, tray, workspaces};
use crate::feeds::Feeds;
use crate::ui::glyph::glyph;
use crate::ui::popout::{Hover, Popouts};
use crate::ui::{lock, rsx};
use crate::{actions, clock, theme};

pub struct Strip {
    /// Which output this bar is on, for a config that wants each bar to show
    /// only its own screen's workspaces.
    output: String,
    preview: bool,
    feeds: Feeds,
    marker: Marker,
    space: Space,
    pub(super) visualiser: Option<Entity<Visualiser>>,
    readings: readouts::Readings,
    indicators: Indicators,
    track: titles::Track,
    bell: readouts::Bell,
    icons: tray::Icons,
    hover: Hover,
    date: String,
    time: String,
    clock: Option<gpui::Task<()>>,
    active: Active,
}

/// Which feeds can affect this output. Recompute on layout or visibility
/// changes instead of looking through the entry list on every callback.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Active {
    covered: bool,
    visible: bool,
    spectrum: bool,
    clock: bool,
    sources: readouts::Sources,
    media: bool,
    tray: bool,
}

impl Active {
    fn on(layout: &logo::Layout, covered: bool, preview: bool, locked: bool) -> Self {
        // A preview is an overlay above fullscreen windows. As before,
        // keep its controls visible but pause the spectrum on this output.
        let mut active = Self { covered, visible: !locked && (!covered || preview), ..Default::default() };
        if !active.visible {
            return active;
        }
        for entry in &layout.entries {
            match entry.as_str() {
                "clock" => active.clock = true,
                "visualiser" => active.spectrum = !covered,
                "media" => active.media = true,
                "tray" => active.tray = true,
                "sysStats" => active.sources.stats = true,
                "firewall" => active.sources.firewall = true,
                "features" => active.sources.features = true,
                "statusIcons" => active.sources.status = true,
                _ => {}
            }
        }
        active
    }
}

/// A terminal can retitle itself several times per second. Keep the last
/// workspace and keyboard data so those events cost no layout or paint when
/// the title is hidden. The feed itself always has the current title.
#[derive(Default)]
struct Indicators {
    workspaces: workspaces::Page,
    specials: Vec<hypr::Special>,
    keyboard: hypr::Keyboard,
    active: titles::WindowTitle,
}

impl Indicators {
    fn update(&mut self, state: &hypr::State, layout: &logo::Layout, options: &logo::BarConfig, output: &str) -> bool {
        fn update<T: Clone + PartialEq>(last: &mut T, next: &T) -> bool {
            if last == next {
                return false;
            }
            last.clone_from(next);
            true
        }
        let mut changed = false;
        for entry in &layout.entries {
            match entry.as_str() {
                "workspaces" => changed |= self.workspaces.update(&state.workspaces, output, options),
                "specials" => changed |= update(&mut self.specials, &state.specials),
                "activeWindow" => changed |= self.active.update(&state.active),
                "statusIcons" => {
                    if layout.status.show_kb_layout {
                        changed |= update(&mut self.keyboard.layout, &state.keyboard.layout);
                    }
                    if layout.status.show_lock_status {
                        changed |= update(&mut self.keyboard.caps_lock, &state.keyboard.caps_lock);
                        changed |= update(&mut self.keyboard.num_lock, &state.keyboard.num_lock);
                    }
                }
                _ => {}
            }
        }
        changed
    }
}

impl Strip {
    pub fn new(output: String, preview: bool, feeds: &Feeds, cx: &mut Context<Self>) -> Strip {
        let strip = cx.weak_entity();
        let lock_watch = lock::observe(cx, move |cx| {
            let _ = strip.update(cx, |strip, cx| {
                strip.refresh(cx);
                cx.notify();
            });
        });
        let hypr_watch = cx.observe(&feeds.hypr, |strip: &mut Strip, hypr, cx| {
            let state = &hypr.read(cx).value;
            if state.fullscreen.contains(&strip.output) != strip.active.covered {
                strip.refresh(cx);
                cx.notify();
            } else if strip.active.visible {
                let settings = &strip.feeds.settings.read(cx).value;
                if strip.indicators.update(state, &settings.layout, &settings.workspaces, &strip.output) {
                    cx.notify();
                }
            }
        });
        let system_watch = cx.observe(&feeds.system, |strip: &mut Strip, _, cx| {
            if strip.active.sources.system() {
                strip.update_readings(cx);
            }
        });
        let services_watch = cx.observe(&feeds.services, |strip: &mut Strip, _, cx| {
            if strip.active.sources.services() {
                strip.update_readings(cx);
            }
        });
        let tray_watch = cx.observe(&feeds.tray, |strip: &mut Strip, _, cx| {
            if strip.active.tray {
                strip.icons.changed();
                cx.notify();
            }
        });
        let media_watch = cx.observe(&feeds.media, |strip: &mut Strip, feed, cx| {
            if strip.active.media && strip.track.update(feed.read(cx).value.as_ref()) {
                cx.notify();
            }
        });
        let settings_watch = cx.observe(&feeds.settings, |strip: &mut Strip, _, cx| {
            if strip.active.visible {
                strip.refresh(cx);
                cx.notify();
            }
        });
        let notifs_watch = cx.observe(&feeds.notifs, |strip: &mut Strip, feed, cx| {
            if strip.active.sources.status {
                let next = readouts::Bell::on(&feed.read(cx).value, &strip.output);
                if strip.bell != next {
                    strip.bell = next;
                    cx.notify();
                }
            }
        });

        cx.on_release(move |strip, cx| {
            strip.hover.dismiss(cx);
            drop((lock_watch, hypr_watch, system_watch, services_watch, tray_watch, media_watch, settings_watch, notifs_watch));
        }).detach();

        let mut strip = Strip {
            output,
            preview,
            bell: Default::default(),
            feeds: feeds.clone(),
            marker: Marker::default(),
            space: Default::default(),
            visualiser: None,
            readings: Default::default(),
            indicators: Indicators::default(),
            track: titles::Track::default(),
            icons: tray::Icons::new(cx),
            hover: Hover::new(cx.new(|_| Popouts::new(feeds))),
            date: String::new(),
            time: String::new(),
            clock: None,
            active: Active::default(),
        };
        strip.refresh(cx);
        strip
    }

    pub(super) fn visible(&self) -> bool {
        self.active.visible
    }

    /// The settings and feeds may have changed any number of times while
    /// covered. Rebuild once from the latest values before the first frame.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = &self.feeds.hypr.read(cx).value;
        let settings = &self.feeds.settings.read(cx).value;
        self.active = Active::on(&settings.layout, state.fullscreen.contains(&self.output), self.preview, lock::is_locked(cx));
        if self.active.visible {
            self.indicators = Indicators::default();
            self.indicators.update(state, &settings.layout, &settings.workspaces, &self.output);
            if self.active.sources.system() || self.active.sources.services() {
                self.readings = self.visible_readings(cx);
            }
            if self.active.sources.status {
                self.bell = readouts::Bell::on(&self.feeds.notifs.read(cx).value, &self.output);
            }
            self.icons.changed();
        } else {
            self.hover.dismiss(cx);
        }

        if self.active.media {
            self.track.update(self.feeds.media.read(cx).value.as_ref());
        } else {
            self.track = titles::Track::default();
        }

        // Release the audio observer immediately. A covered window may
        // have to wait for the compositor before it paints another frame.
        if !self.active.spectrum {
            self.visualiser = None;
        } else if self.visualiser.is_none() {
            let strip = cx.entity();
            self.visualiser = Some(cx.new(|cx| Visualiser::new(&self.feeds, self.space.clone(), &strip, cx)));
        }

        self.refresh_clock(cx);
    }

    fn refresh_clock(&mut self, cx: &mut Context<Self>) {
        if !self.active.clock {
            self.clock = None;
            return;
        }
        (self.date, self.time) = clock::now();
        if self.clock.is_none() {
            self.clock = Some(cx.spawn(async move |strip, cx| loop {
                let wait = clock::until_next_minute() + Duration::from_millis(20);
                cx.background_executor().timer(wait).await;
                if strip.update(cx, |strip, cx| {
                    (strip.date, strip.time) = clock::now();
                    cx.notify();
                }).is_err() {
                    break;
                }
            }));
        }
    }

    fn visible_readings(&self, cx: &App) -> readouts::Readings {
        readouts::Readings::from_snapshot(
            self.active.sources,
            &self.feeds.system.read(cx).value,
            &self.feeds.services.read(cx).value,
            &self.feeds.settings.read(cx).value.layout,
        )
    }

    fn update_readings(&mut self, cx: &mut Context<Self>) {
        let next = self.visible_readings(cx);
        if crate::ui::replace_if_changed(&mut self.readings, next) {
            cx.notify();
        }
    }

    fn entry(&mut self, name: &str, window: &mut Window, cx: &App) -> Option<AnyElement> {
        // GPUI tracks every entity read during render. Reading the full
        // feed here would submit a frame even for a hidden window title.
        let hypr = &self.indicators;
        let settings = &self.feeds.settings.read(cx).value;

        Some(match name {
            "spacer" => {
                let space = self.space.clone();
                rsx! {
                    <div class="relative flex-1 min-w-[0px] h-full">
                        <canvas
                            class="absolute size-full"
                            prepaint={move |bounds, _, _| space.include(bounds)}
                            paint={|_, _, _, _| ()}
                        />
                    </div>
                }.into_any_element()
            }
            "logo" => logo(&settings.logo)?,
            "workspaces" => workspaces::row(&hypr.workspaces, &settings.workspaces, &mut self.marker, window).into_any_element(),
            "specials" => specials(&hypr.specials)?,
            "activeWindow" => titles::active_window(&hypr.active, &self.hover),
            "media" => titles::now_playing(&self.track, &self.hover)?,
            "sysStats" => readouts::stats(&self.readings, &self.hover).into_any_element(),
            // The shield carries the wrench with it unless the config gives
            // the wrench a place of its own.
            "firewall" => rsx! {
                <div base={section()} class="gap-[0px]">
                    {readouts::shield(&self.readings, &self.hover)}
                    {...(!self.active.sources.features)
                        .then(|| readouts::wrench(&self.readings, &self.hover))}
                </div>
            }
            .into_any_element(),
            "features" => rsx! {
                <div base={section()} class="gap-[0px]">{readouts::wrench(&self.readings, &self.hover)}</div>
            }
            .into_any_element(),
            "tray" => self.icons.row(&self.hover)?.into_any_element(),
            "statusIcons" => rsx! {
                <div class="flex flex-none items-center" gap={theme::GAP}>
                    {...readouts::locks(&hypr.keyboard, &settings.layout.status)}
                    {...readouts::layout(&hypr.keyboard, &settings.layout.status)}
                    {readouts::status(&self.readings, self.bell, &self.output, &self.hover)}
                </div>
            }
            .into_any_element(),
            "clock" => readouts::clock(&self.date, &self.time, &self.hover).into_any_element(),
            "power" => readouts::power().into_any_element(),
            _ => return None,
        })
    }
}

impl Render for Strip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.space.reset();
        self.icons.refresh(&self.feeds, window, cx);
        let entries = &self.feeds.settings.read(cx).value.layout.entries;
        let row = entries.iter().filter_map(|name| self.entry(name, window, cx));

        rsx! {
            <div
                id="strip"
                class="size-full flex items-center"
                gap={theme::GAP}
                // The right end needs a full pill radius of clearance or the
                // last control sits against the curve. The left starts with
                // the mark, which is round itself and sits happily much
                // closer to the edge.
                pl={px(8.)}
                pr={px(22.)}
                text_color={theme::text()}
                // Scrolling the bar itself: volume over the left half,
                // brightness over the right. Anything with a wheel of its own
                // stops the event before it gets here.
                onScrollWheel={|event: &ScrollWheelEvent, window: &mut Window, cx: &mut App| {
                    let up = event.delta.pixel_delta(window.line_height()).y > px(0.);
                    if event.position.x < window.viewport_size().width / 2. {
                        actions::volume(cx, up);
                    } else {
                        actions::brightness(cx, up);
                    }
                }}
            >
                {...row}
            </div>
        }
    }
}

/// The first thing in the row. It is a button because it is the one thing on
/// the bar everybody tries to click: it opens the launcher.
fn logo(logo: &cae_core::logo::Logo) -> Option<AnyElement> {
    if !logo.show {
        return None;
    }
    let mark = match logo.kind.as_str() {
        "cachyos" => "marks/cachyos.svg",
        _ => "marks/caelestia.svg",
    };
    Some(
        rsx! {
            <div
                id="logo"
                class="flex flex-none items-center justify-center w-[32px] h-[26px]"
                rounded={theme::PILL_RADIUS}
                hover={|style| style.bg(theme::accent_tint(0.12))}
                onClick={|_, _, cx| actions::toggle_launcher(cx)}
            >
                // The mark wears the accent, which is the one place a colour
                // is used for identity rather than for state.
                <svg src={mark} class="size-[19px]" text_color={theme::accent()} />
            </div>
        }
        .into_any_element(),
    )
}

fn special_symbol(name: &str) -> &'static str {
    match name {
        "sysmon" => "monitor_heart",
        "music" => "music_note",
        "communication" => "forum",
        "todo" => "checklist",
        _ => "layers",
    }
}

fn special(index: usize, special: &cae_core::hypr::Special) -> impl IntoElement + use<> {
    let name = special.name.clone();
    rsx! {
        <div
            base={slot(if special.open { Tone::Lit } else { Tone::Plain })}
            id={("special", index)}
            onClick={move |_, _, cx| actions::toggle_special(cx, name.clone())}
        >
            {glyph(special_symbol(&special.name), px(17.))}
        </div>
    }
}

/// Named workspaces, drawn only while something is on one: an empty
/// scratchpad is not a thing to navigate to, and a permanent row of dead
/// pills is how a bar fills up with noise.
fn specials(specials: &[cae_core::hypr::Special]) -> Option<AnyElement> {
    if specials.is_empty() {
        return None;
    }
    Some(
        rsx! {
            <div base={section()} class="gap-[0px] px-[3px]">
                {for (index, workspace) in specials.iter().enumerate() {
                    {special(index, workspace)}
                }}
            </div>
        }
        .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_pauses_only_the_covered_bar_and_preserves_preview_controls() {
        let mut layout = logo::layout_from(&serde_json::Value::Null, &serde_json::Value::Null);
        layout.entries = ["clock", "visualiser", "media", "tray", "statusIcons"].map(String::from).into();
        let hidden = Active::on(&layout, true, false, false);
        assert_eq!(hidden, Active { covered: true, ..Default::default() });
        let other = Active::on(&layout, false, false, false);
        assert!(other.visible && other.spectrum && other.clock && other.sources.system() && other.sources.services());
        assert!(other.media && other.tray && other.sources.status);
        let preview = Active::on(&layout, true, true, false);
        assert!(preview.visible && preview.clock && !preview.spectrum);
    }

    #[test]
    fn locking_pauses_every_bar_even_when_a_preview_would_cover_fullscreen() {
        let layout = logo::layout_from(&serde_json::Value::Null, &serde_json::Value::Null);
        for covered in [true, false] {
            for preview in [true, false] {
                assert_eq!(Active::on(&layout, covered, preview, true), Active { covered, ..Default::default() });
            }
        }
        assert!(Active::on(&layout, false, false, false).visible);
    }

    #[test]
    fn resuming_uses_the_current_layout_and_skips_disabled_work() {
        let mut layout = logo::layout_from(&serde_json::Value::Null, &serde_json::Value::Null);
        layout.entries = vec!["clock".into()];
        assert!(Active::on(&layout, false, false, false).clock);
        assert!(!Active::on(&layout, true, false, false).clock);
        layout.entries = vec!["workspaces".into()];
        assert_eq!(Active::on(&layout, false, false, false), Active { visible: true, ..Default::default() });
        layout.entries.push("visualiser".into());
        let next = Active::on(&layout, false, false, false);
        assert!(next.spectrum && !next.clock);
    }

    #[test]
    fn title_churn_leaves_workspace_and_keyboard_indicators_alone() {
        let mut layout = logo::layout_from(&serde_json::Value::Null, &serde_json::Value::Null);
        layout.entries = vec!["workspaces".into(), "specials".into(), "statusIcons".into()];
        layout.status.show_lock_status = true;
        let mut state = hypr::State::default();
        let mut indicators = Indicators::default();
        let options = logo::BarConfig::default();
        state.workspaces.push(hypr::Workspace { id: 1, focused: true, ..Default::default() });
        assert!(indicators.update(&state, &layout, &options, "main"));
        for n in 0..100 {
            state.active.title = format!("Building {n}%");
            assert!(!indicators.update(&state, &layout, &options, "main"));
        }
        state.keyboard.caps_lock = true;
        state.specials.push(hypr::Special::default());
        state.workspaces[0].windows = 2;
        assert!(indicators.update(&state, &layout, &options, "main"));
        assert!(!indicators.update(&state, &layout, &options, "main"));
        state.keyboard.caps_lock = false;
        assert!(indicators.update(&state, &layout, &options, "main"));
        state.specials.clear();
        assert!(indicators.update(&state, &layout, &options, "main"));

        layout.entries = vec!["activeWindow".into()];
        assert!(indicators.update(&state, &layout, &options, "main"));
        state.keyboard.num_lock = true;
        state.workspaces.clear();
        assert!(!indicators.update(&state, &layout, &options, "main"));
        state.active.title = "Complete".into();
        assert!(indicators.update(&state, &layout, &options, "main"));
        assert!(!indicators.update(&state, &layout, &options, "main"));
    }
}
