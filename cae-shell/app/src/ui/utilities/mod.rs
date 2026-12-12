//! The utilities: the three things about the machine that are switched
//! rather than read.
//!
//! Keeping it awake, recording what is on it, and the handful of switches
//! that would otherwise be a panel each. It rises from the foot of the
//! screen at the right, where the QML shell's did, and is a window only
//! while it is up.

mod cards;
mod pane;

use std::collections::HashMap;

use gpui::{
    AnyWindowHandle, App, AppContext, Context, DisplayId, Entity, Global, Size,
    WindowHandle, WindowOptions, layer_shell::Anchor, px,
};

use crate::feeds::Feeds;
use crate::ours;
use crate::ui::screen::{self, Screens};
use crate::ui::{Ask, drawer::{self, Edge}, surface};
use pane::Pane;

/// What Quickshell is asked about before any of this is drawn.
const PIECE: &str = "utilities";

/// The name the compositor already blurs behind and fades in: a panel's.
const NAMESPACE: &str = "caelestia-panel";

/// The strip along the foot of the screen, at the right-hand end, that opens
/// it. The QML shell rose this panel when the corner was reached for, and a
/// panel nothing can reach for is a panel nobody opens.
const EDGE: Size<gpui::Pixels> = Size { width: px(420.), height: px(2.) };

pub struct Utilities {
    feeds: Feeds,
    open: Option<WindowHandle<Pane>>,
    /// One strip per screen, remade as screens come and go.
    edges: HashMap<DisplayId, AnyWindowHandle>,
}

struct Shared(Entity<Utilities>);

impl Global for Shared {}

/// Keeps it for the life of the shell: the strip that opens it on every
/// screen, and nothing else until it is asked for.
pub fn keep(cx: &mut App, screens: &Entity<Screens>, feeds: &Feeds) {
    let utilities = cx.new(|_| {
        Utilities { feeds: feeds.clone(), open: None, edges: HashMap::new() }
    });
    surface::watch_edges(PIECE, screens, feeds, &utilities, Utilities::edges, cx);
    cx.set_global(Shared(utilities));
}

/// What a key or the door asks for.
pub fn answer(ask: Ask, cx: &mut App) {
    let Some(shared) = cx.try_global::<Shared>().map(|shared| shared.0.clone()) else { return };
    // Asked afresh: the kept answer may be a no from before Quickshell had
    // stood its own down, and a key is somebody waiting.
    ours::when_known(PIECE, cx, move |ours, cx| {
        if !ours {
            // Still the old shell's, so it is the old shell that opens it.
            return cx.background_spawn(async { drop(cae_core::services::ipc("drawers", "toggle", &["utilities"])) }).detach();
        }
        shared.update(cx, |utilities, cx| utilities.answer(ask, None, false, cx));
    });
}

fn surface(display: Option<DisplayId>, size: Size<gpui::Pixels>) -> WindowOptions {
    surface::overlay(NAMESPACE, display, size, Anchor::BOTTOM | Anchor::RIGHT, None)
}

impl Utilities {
    fn edges(&mut self, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        let enabled = self.enabled(cx);
        surface::edges(&mut self.edges, enabled, cx, |display| {
            let owner = owner.clone();
            let edge = Edge::new(None, move |cx| {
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
        if !self.enabled(cx) {
            return None;
        }
        // Where the person is looking, or where no compositor says, the
        // first screen there is: never left to the compositor to choose.
        let display = display.or_else(|| screen::focused_or_first(cx));
        let (feeds, utilities) = (self.feeds.clone(), cx.weak_entity());
        let opened = cx.open_window(surface(display, pane::SURFACE), move |window, cx| {
            cx.new(|cx| Pane::new(by_hover, &feeds, utilities, window, cx))
        });
        opened.map_err(|error| eprintln!("cae: cannot open the utilities: {error}")).ok()
    }

    fn enabled(&self, cx: &App) -> bool {
        cae_core::config::flag(self.feeds.shell(cx), "utilities.enabled", true)
    }
}
