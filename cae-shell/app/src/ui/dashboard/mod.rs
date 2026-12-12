//! The dashboard: what the day and the machine are doing, a reach up away.
//!
//! It comes down out of the middle of the bar, square where the two meet, so
//! that it reads as the bar opening rather than as a panel that happens to be
//! near it. The bar reserves its own height, so anchoring to the top puts
//! this immediately beneath it without either knowing the other's numbers.
//!
//! Like everything else here it is a window only while it is up. When enabled,
//! it keeps a strip two pixels tall under the bar, which is how
//! reaching for it is heard; between uses the dashboard is that strip and the
//! last forecast.

mod forecast;
mod home;
mod media;
mod pane;
mod performance;
mod weather;

use std::collections::HashMap;

use cae_core::{config, services};
use gpui::{
    AnyWindowHandle, App, AppContext, Context, DisplayId, Entity, Global, Size,
    WindowHandle, WindowOptions, layer_shell::Anchor, px,
    Bounds, point,
};

use crate::feeds::Feeds;
use crate::ours;
use crate::ui::screen::{self, Screens};
use crate::ui::{Ask, drawer::{self, Edge}, surface};
use forecast::Forecast;
use pane::Pane;

/// What Quickshell is asked about before any of this is drawn.
const PIECE: &str = "dashboard";

/// The drawer shares the bar's backdrop blur. Its separate namespace
/// disables compositor animations so the slide can run without a second fade.
const NAMESPACE: &str = "caelestia-drawer";

/// How far down the bar's own surface reaches. Both of this module's
/// surfaces step over it themselves rather than asking the compositor to
/// keep them clear of it: a layer surface that respects exclusive zones is
/// placed by the compositor, and the two that matter here do not agree about
/// where that puts a surface anchored on one edge only.
const BAR: gpui::Pixels = px(50.);

/// The strip under the middle of the bar that opens it: wide enough to be
/// reached for without aiming, and thin enough to cost the window below it
/// nothing but its top row of pixels. Its surface carries the bar's height
/// above that strip, which nothing is drawn in and which the input region hands back
/// to whatever is underneath.
const EDGE: Size<gpui::Pixels> = Size { width: px(420.), height: px(50. + 2.) };

/// Which of its pages the dashboard is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Home,
    Media,
    Performance,
    Weather,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::Home => "Dashboard",
            Tab::Media => "Media",
            Tab::Performance => "Performance",
            Tab::Weather => "Weather",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Tab::Home => "dashboard",
            Tab::Media => "queue_music",
            Tab::Performance => "speed",
            Tab::Weather => "cloud",
        }
    }

    /// The key in `shell.json` that takes this page away.
    fn shown_by(self) -> &'static str {
        match self {
            Tab::Home => "dashboard.showDashboard",
            Tab::Media => "dashboard.showMedia",
            Tab::Performance => "dashboard.showPerformance",
            Tab::Weather => "dashboard.showWeather",
        }
    }

    const ALL: [Tab; 4] = [Tab::Home, Tab::Media, Tab::Performance, Tab::Weather];
}

/// The edge and the key show the same tabs, but a key still works when
/// opening on hover is turned off.
fn tabs(shell: &serde_json::Value, by_hover: bool) -> impl Iterator<Item = Tab> {
    let enabled = config::flag(shell, "dashboard.enabled", true)
        && (!by_hover || config::flag(shell, "dashboard.showOnHover", true));
    Tab::ALL.into_iter().filter(move |tab| enabled && config::flag(shell, tab.shown_by(), true))
}

pub struct Dashboards {
    feeds: Feeds,
    forecast: Entity<Forecast>,
    open: Option<WindowHandle<Pane>>,
    edges: HashMap<DisplayId, AnyWindowHandle>,
    /// The page it was last on, which is the page it opens on.
    tab: Tab,
}

struct Shared(Entity<Dashboards>);

impl Global for Shared {}

/// Does what a key asked. Where the dashboard is still Quickshell's, the key
/// is passed along to it, so that the same words work on both sides of the
/// hand-over.
pub fn ask(ask: Ask, cx: &mut App) {
    let Some(dashboards) = cx.try_global::<Shared>().map(|shared| shared.0.clone()) else { return };
    ours::when_known(PIECE, cx, move |ours, cx| {
        if ours {
            return dashboards.update(cx, |dashboards, cx| dashboards.answer(ask, None, false, cx));
        }
        cx.background_spawn(async { drop(services::ipc("drawers", "toggle", &["dashboard"])) }).detach();
    });
}

/// Keeps the edge that opens it on every output for the life of the shell.
pub fn keep_on_every_output(cx: &mut App, screens: &Entity<Screens>, feeds: &Feeds) {
    let dashboards = cx.new(|cx| {
        Dashboards { feeds: feeds.clone(), forecast: cx.new(|_| Forecast::default()), open: None, edges: HashMap::new(), tab: Tab::Home }
    });
    surface::watch_edges(PIECE, screens, feeds, &dashboards, Dashboards::edges, cx);
    cx.set_global(Shared(dashboards));
}

fn surface(display: Option<DisplayId>, size: Size<gpui::Pixels>) -> WindowOptions {
    surface::overlay(NAMESPACE, display, size, Anchor::TOP, Some(px(-1.)))
}

impl Dashboards {
    fn edges(&mut self, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        // The dashboard steps over the bar. Let clicks through that band,
        // especially when a fullscreen application covers the bar.
        let input = Some(Bounds::new(point(px(0.), BAR), Size::new(EDGE.width, EDGE.height - BAR)));
        let enabled = tabs(self.feeds.shell(cx), true).next().is_some();
        surface::edges(&mut self.edges, enabled, cx, |display| {
            let owner = owner.clone();
            let edge = Edge::new(input, move |cx| {
                let _ = owner.update(cx, |owner, cx| owner.answer(Ask::Show, Some(display), true, cx));
            });
            (surface(Some(display), EDGE), edge)
        });
    }

    /// `display` is where the pointer reached for it, for an ask that came
    /// from an edge; a key does not say where it was pressed.
    fn answer(&mut self, ask: Ask, display: Option<DisplayId>, by_hover: bool, cx: &mut Context<Self>) {
        self.open = drawer::answer(ask, self.open.take(), cx, |cx| self.show(display, by_hover, cx), Pane::leave);
    }

    fn show(&mut self, display: Option<DisplayId>, by_hover: bool, cx: &mut Context<Self>) -> Option<WindowHandle<Pane>> {
        let tabs: Vec<_> = tabs(self.feeds.shell(cx), by_hover).collect();
        let first = *tabs.first()?;
        let tab = if tabs.contains(&self.tab) { self.tab } else { first };
        // Where the person is looking, or where no compositor says, the
        // first screen there is: never left to the compositor to choose.
        let display = display.or_else(|| screen::focused_or_first(cx));
        let (feeds, forecast, dashboards) = (self.feeds.clone(), self.forecast.clone(), cx.weak_entity());

        let opened = cx.open_window(surface(display, pane::SURFACE), move |window, cx| {
            cx.new(|cx| Pane::new(tabs, tab, by_hover, &feeds, forecast, dashboards, window, cx))
        });
        opened.map_err(|error| eprintln!("cae: cannot open the dashboard: {error}")).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn disabled_edges_leave_keyboard_navigation_intact() {
        let mut shell = json!({"dashboard": {"showOnHover": false, "showDashboard": false}});
        assert_eq!(tabs(&shell, true).next(), None);
        assert_eq!(tabs(&shell, false).next(), Some(Tab::Media));
        shell["dashboard"]["enabled"] = json!(false);
        assert_eq!(tabs(&shell, false).next(), None);
        shell = json!({});
        assert!(tabs(&shell, true).eq(Tab::ALL));
        for tab in Tab::ALL {
            config::put(&mut shell, tab.shown_by(), json!(false));
        }
        assert_eq!(tabs(&shell, true).next(), None);
        assert_eq!(tabs(&shell, false).next(), None);
    }
}
