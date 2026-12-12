//! The pane: the glass, the pages along its top, and how it comes and goes.

use std::time::Duration;

use gpui::{
    AnyView, App, AppContext, Bounds, Context, Entity, FontWeight, IntoElement, Pixels, Render, ScrollWheelEvent, Size, Styled,
    WeakEntity, Window, canvas, div, point, prelude::*, px,
};

use super::forecast::Forecast;
use super::{Dashboards, Tab, home, media, performance, weather};
use crate::ease::{Curve, Tween};
use crate::feeds::Feeds;
use crate::theme;
use crate::ui::glyph::glyph;
use crate::ui::{drawer::Hover, pointer, rsx};

pub const WIDTH: Pixels = px(900.);
pub const HEIGHT: Pixels = px(448.);
/// Room for the shadow it casts: to both sides and below. Nothing above,
/// because its top edge is the bar's bottom edge. In numbers, because pixels
/// cannot be added up in a constant.
const SHADOW: f32 = 48.;
/// How far down the bar reaches, stepped over rather than asked about.
const BAR: f32 = 50.;
pub const SURFACE: Size<Pixels> = Size { width: px(48. + 900. + 48.), height: px(50. + 448. + 48.) };

const HEAD: Pixels = px(52.);
const TAB_MARKER: Size<Pixels> = Size { width: px(156.), height: px(34.) };

const ENTER: Duration = Duration::from_millis(260);
const LEAVE: Duration = Duration::from_millis(170);
const SLIDE: Duration = Duration::from_millis(180);
/// How long one that the pointer has not reached yet waits for it: it was
/// opened by reaching for the edge, and the hand may have moved on.
const UNCLAIMED: Duration = Duration::from_millis(1400);

/// How things are said here, as the settings have it when the pane opens.
#[derive(Clone, Copy, Default)]
pub struct Units {
    pub fahrenheit: bool,
    pub twelve_hour: bool,
}

impl Units {
    fn from_shell(shell: &serde_json::Value) -> Units {
        let flag = |path| cae_core::config::flag(shell, path, false);
        Units { fahrenheit: flag("services.useFahrenheit"), twelve_hour: flag("services.useTwelveHourClock") }
    }

    /// A temperature, which is kept in Celsius, without its unit: `14°`.
    pub fn degrees(self, celsius: f64) -> String {
        let shown = if self.fahrenheit { celsius * 1.8 + 32. } else { celsius };
        format!("{}°", shown.round() as i64)
    }
}

/// What every page is handed.
#[derive(Clone)]
pub struct Reach {
    pub feeds: Feeds,
    pub forecast: Entity<Forecast>,
    pub units: Units,
}

pub struct Pane {
    reach: Reach,
    dashboards: WeakEntity<Dashboards>,
    tabs: Vec<Tab>,
    tab: Tab,
    /// The pages that have been looked at since it opened, kept so that going
    /// back to one is going back to it as it was left.
    home: Option<Entity<home::Home>>,
    media: Option<Entity<media::Media>>,
    performance: Option<Entity<performance::Performance>>,
    weather: Option<Entity<weather::Weather>>,
    hover: Hover,
    shown: Tween,
    marker: Tween,
}

impl Pane {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tabs: Vec<Tab>,
        tab: Tab,
        by_hover: bool,
        feeds: &Feeds,
        forecast: Entity<Forecast>,
        dashboards: WeakEntity<Dashboards>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        let shown = Tween::arrive(ENTER);
        let at = tabs.iter().position(|known| *known == tab).unwrap_or(0) as f32;
        let mut pane = Pane {
            reach: Reach { feeds: feeds.clone(), forecast, units: Units::from_shell(feeds.shell(cx)) },
            dashboards,
            tabs,
            tab,
            home: None,
            media: None,
            performance: None,
            weather: None,
            hover: Hover::new(by_hover),
            shown,
            marker: Tween::still(at),
        };
        if by_hover {
            pane.hover.close_after(UNCLAIMED, window, cx, Self::leave);
        }
        pane
    }

    fn page(&mut self, cx: &mut Context<Self>) -> AnyView {
        let reach = &self.reach;
        match self.tab {
            Tab::Home => self.home.get_or_insert_with(|| cx.new(|cx| home::Home::new(reach, cx))).clone().into(),
            Tab::Media => self.media.get_or_insert_with(|| cx.new(|cx| media::Media::new(reach, cx))).clone().into(),
            Tab::Performance => self.performance.get_or_insert_with(|| cx.new(|cx| performance::Performance::new(reach, cx))).clone().into(),
            Tab::Weather => self.weather.get_or_insert_with(|| cx.new(|cx| weather::Weather::new(reach, cx))).clone().into(),
        }
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.iter().position(|known| *known == tab) else { return };
        if tab != self.tab {
            // Retain selections and graphs while another page is open, but
            // only run the selected page's timers.
            if let Some(home) = &self.home {
                home.update(cx, |page, cx| page.set_visible(tab == Tab::Home, cx));
            }
            if let Some(media) = &self.media {
                media.update(cx, |page, cx| page.set_visible(tab == Tab::Media, cx));
            }
            if let Some(performance) = &self.performance {
                performance.update(cx, |page, cx| page.set_visible(tab == Tab::Performance, cx));
            }
            self.tab = tab;
            self.marker.go(at as f32, SLIDE, Curve::Settle);
            cx.notify();
        }
    }

    fn turn_by(&mut self, by: isize, cx: &mut Context<Self>) {
        let at = self.tabs.iter().position(|known| *known == self.tab).unwrap_or(0) as isize;
        let to = (at + by).clamp(0, self.tabs.len() as isize - 1) as usize;
        self.turn_to(self.tabs[to], cx);
    }

    /// Plays the exit, and only then goes.
    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab;
        crate::ui::surface::dismiss(window, cx, &mut self.shown, LEAVE, &self.dashboards, move |dashboards| {
            dashboards.tab = tab;
            &mut dashboards.open
        });
    }
}

/// Tells the compositor which part of the surface is the pane: it, and the
/// gap between it and the two edges of the screen it stands off. With the
/// gap left out, a pointer resting on the edge it was opened from would be
/// on nothing, and the pane would close under it.
/// Only the pane takes the pointer; the shadow's room around it does not, or
/// the dashboard would hold a hover a hand's width away from itself.
fn reach(window: &Window) {
    let region = Bounds::new(point(px(SHADOW), px(BAR)), Size::new(WIDTH, HEIGHT));
    window.set_input_region(Some(&[region]));
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (shown, settled) = self.shown.sample();
        let (marker, selected) = self.marker.sample();
        if !settled || !selected {
            window.request_animation_frame();
        }
        let page = self.page(cx);
        let several = self.tabs.len() > 1;
        let tab_width = WIDTH / self.tabs.len().max(1) as f32;

        let head = rsx! {
            <div
                id="pages"
                class="relative flex flex-none items-center"
                h={HEAD}
                onScrollWheel={cx.listener(|pane, event: &ScrollWheelEvent, _, cx| {
                    let down = f32::from(event.delta.pixel_delta(px(20.)).y) < 0.;
                    pane.turn_by(if down { 1 } else { -1 }, cx);
                })}
            >
                {...several.then(|| rsx! {
                    <div
                        class="absolute rounded-full"
                        top={(HEAD - TAB_MARKER.height) / 2.}
                        left={tab_width * (marker + 0.5) - TAB_MARKER.width / 2.}
                        w={TAB_MARKER.width}
                        h={TAB_MARKER.height}
                        bg={theme::accent_tint(0.14)}
                    />
                })}
                {for (index, tab) in self.tabs.iter().copied().enumerate() {
                    <div
                        id={("page", index)}
                        class="relative flex flex-none items-center justify-center gap-[9px] h-full cursor-pointer"
                        w={tab_width}
                        text_size={px(13.5)}
                        font_weight={FontWeight::MEDIUM}
                        text_color={if tab == self.tab { theme::accent_ink() } else { theme::text_dim() }}
                        when={(tab != self.tab, |tab| tab.hover(|style| style.text_color(theme::text())))}
                        onClick={cx.listener(move |pane, _, _, cx| pane.turn_to(tab, cx))}
                    >
                        {glyph(tab.glyph(), px(18.))}
                        {tab.title()}
                    </div>
                }}
            </div>
        };

        rsx! {
            <div class="relative size-full" font_family={theme::FONT}>
                // The pane and the gap round it, as one thing to be on or off.
                <div
                    id="dashboard"
                    class="absolute flex"
                    left={px(SHADOW)}
                    top={px(BAR)}
                    w={WIDTH}
                    h={HEIGHT}
                    onHover={cx.listener(|pane, hovered: &bool, window, cx| pane.hover.changed(*hovered, window, cx, Self::leave))}
                >
                    <div
                        id="glass"
                        // Not occluding: a box that occludes takes the pointer
                        // from the one it is in, and the one it is in is what
                        // knows whether the pointer is here at all.
                        class="absolute overflow-hidden"
                        left={px(0.)}
                        // Up one pixel, over the hairline the bar draws inside
                        // its own bottom edge. That line is the bar saying
                        // where it ends, and this is meant to be where it does
                        // not.
                        top={px(-1.)}
                        w={WIDTH}
                        // It grows downward out of the bar rather than
                        // appearing and fading up: the height is the
                        // animation, and what is inside keeps its own so the
                        // contents are uncovered rather than squashed.
                        h={px(1.) + HEIGHT * if crate::ease::reduced() { 1. } else { shown }}
                        opacity={if crate::ease::reduced() { shown } else { 1. }}
                        // Square where it meets the bar, round where it ends:
                        // one shape continuing out of another, rather than a
                        // second shape parked under the first.
                        rounded_b={theme::RADIUS}
                        bg={theme::pane()}
                        shadow={theme::hanging_shadows()}
                        text_color={theme::text()}
                    >
                        // The bar's last colour, fading out into the glass:
                        // under the contents, so it darkens the material and
                        // not what is written on it.
                        <div class="absolute w-full" left={px(0.)} top={px(0.)} h={theme::JOIN} bg={theme::join()} />
                        <div class="absolute flex flex-col" left={px(0.)} top={px(1.)} w={WIDTH} h={HEIGHT}>
                            {head}
                            <div class="flex-none h-[1px]" bg={theme::white(0.06)} />
                            <div class="flex flex-1 min-h-[0px]">{page}</div>
                        </div>
                    </div>
                </div>
                <canvas class="absolute size-full" prepaint={|_, window: &mut Window, _: &mut App| reach(window)} paint={|_, _, _, _| ()} />
                {pointer::see_out()}
            </div>
        }
    }
}
