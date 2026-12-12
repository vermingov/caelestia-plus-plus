//! Notifications: the toasts, and the centre they collect in.
//!
//! Two kinds of surface on each screen. A sliver in the top corner that is
//! always there, because reaching into that corner is how the centre is
//! opened; and the column down the right-hand edge, which exists only while
//! there is a toast on it or the centre is open. Between notifications this
//! is two pixels of surface and a list in memory.

mod centre;
mod column;
mod drag;
mod markup;
mod parts;
mod toast;

use std::collections::HashMap;

use cae_core::hypr;
use gpui::{
    AnyWindowHandle, App, AppContext, Context, DisplayId, Entity, Global, IntoElement, Render, Size, Styled,
    Window, WindowHandle, WindowOptions, div, layer_shell::Anchor, prelude::*, px,
};

use crate::feeds::Feeds;
use crate::ui::rsx;
use crate::ui::screen::{self, STRETCH, Screens};
use column::Column;

/// What the compositor's rules match on: the old surface's name, so that the
/// rules written for it still apply.
const NAMESPACE: &str = "caelestia-notifs";

/// The corner that opens the centre, as the edge of the old sidebar did. A
/// sliver, so that it costs the windows beneath it nothing but their
/// outermost pixels.
const CORNER: Size<gpui::Pixels> = Size { width: px(2.), height: px(140.) };

struct Screen {
    name: String,
    corner: AnyWindowHandle,
    column: Option<WindowHandle<Column>>,
}

pub struct Surfaces {
    feeds: Feeds,
    screens: HashMap<DisplayId, Screen>,
}

/// Keeps the notification surfaces on every output for the life of the shell.
pub fn keep_on_every_output(cx: &mut App, screens: &Entity<Screens>, feeds: &Feeds) {
    let surfaces = cx.new(|cx| {
        cx.observe(&feeds.notifs, |surfaces: &mut Surfaces, _, cx| surfaces.columns(cx)).detach();
        cx.observe(screens, |surfaces: &mut Surfaces, _, cx| surfaces.corners(cx)).detach();
        Surfaces { feeds: feeds.clone(), screens: HashMap::new() }
    });
    surfaces.update(cx, |surfaces, cx| surfaces.corners(cx));
    cx.set_global(Kept { _surfaces: surfaces });
}

/// What keeps the surfaces, and so what they observe, for the life of the
/// shell: held, never read. Without it they went the moment this returned,
/// and with them every toast and the hot corner.
struct Kept {
    _surfaces: Entity<Surfaces>,
}

impl Global for Kept {}

/// A layer surface down the right-hand edge of `display`, over everything:
/// whether a notification may appear over a fullscreen window is a setting,
/// and a surface underneath one could never honour "yes". It never takes the
/// keyboard, which would take it from whatever the notification interrupted.
fn surface(display: DisplayId, size: Size<gpui::Pixels>, anchor: Anchor) -> WindowOptions {
    crate::ui::surface::overlay(NAMESPACE, Some(display), size, anchor, None)
}

/// Keep a corner only while both its name and display ID match. When it
/// moves, the centre follows the name, including when two IDs swap. A
/// provisional name follows its display to its real name. An empty target
/// closes a disconnected centre so the server can show toasts again.
fn replacement<'a>(old: &str, display: DisplayId, outputs: &'a [(String, DisplayId)]) -> Option<&'a str> {
    if let Some((name, id)) = outputs.iter().find(|(name, _)| name == old) {
        return (*id != display).then_some(name);
    }
    if screen::provisional(old)
        && let Some((name, _)) = outputs.iter().find(|(_, id)| *id == display)
    {
        return Some(name);
    }
    Some("")
}

impl Surfaces {
    /// A corner on every output there is, and none on one that has gone.
    fn corners(&mut self, cx: &mut Context<Self>) {
        let outputs = screen::outputs(cx);
        self.screens.retain(|display, screen| {
            let Some(next) = replacement(&screen.name, *display, &outputs) else { return true };
            if next != screen.name {
                self.feeds.server.move_centre_if(&screen.name, next);
            }
            let _ = screen.corner.update(cx, |_, window, _| window.remove_window());
            if let Some(column) = screen.column.take() {
                let _ = column.update(cx, |_, window, _| window.remove_window());
            }
            false
        });

        for (name, display) in outputs {
            if self.screens.contains_key(&display) {
                continue;
            }
            let (feeds, output) = (self.feeds.clone(), name.clone());
            let options = surface(display, CORNER, Anchor::TOP | Anchor::RIGHT);
            let sliver = move |_: &mut Window, cx: &mut App| {
                cx.new(|_| Corner { output, feeds, checking: false })
            };
            match cx.open_window(options, sliver) {
                Ok(corner) => {
                    let screen = Screen { name, corner: corner.into(), column: None };
                    self.screens.insert(display, screen);
                }
                Err(error) => eprintln!("cae: cannot open the notification corner on {name}: {error}"),
            }
        }
        self.columns(cx);
    }

    /// A column wherever there is something to put in one. Each takes itself
    /// down when it has nothing left, so this only ever opens them.
    fn columns(&mut self, cx: &mut Context<Self>) {
        let feed = &self.feeds.notifs.read(cx).value;
        let popping = feed.list.iter().any(|notif| notif.popup);
        let centre = feed.centre.clone();

        let surfaces = cx.weak_entity();
        for (display, screen) in &mut self.screens {
            if screen.column.is_some() || !(popping || centre == screen.name) {
                continue;
            }
            let (feeds, output, display, surfaces) = (self.feeds.clone(), screen.name.clone(), *display, surfaces.clone());
            let options = surface(display, Size::new(column::SURFACE, STRETCH), Anchor::TOP | Anchor::RIGHT | Anchor::BOTTOM);
            match cx.open_window(options, move |_, cx| cx.new(|cx| Column::new(output, display, &feeds, surfaces, cx))) {
                Ok(column) => screen.column = Some(column),
                Err(error) => eprintln!("cae: cannot open the notification column on {}: {error}", screen.name),
            }
        }
    }

    /// A column has taken itself down.
    fn gone(&mut self, display: DisplayId) {
        if let Some(screen) = self.screens.get_mut(&display) {
            screen.column = None;
        }
    }
}

/// The sliver in the corner of one screen.
struct Corner {
    output: String,
    feeds: Feeds,
    checking: bool,
}

impl Corner {
    // The corner draws no content. Check whether it is open only on
    // movement and let one fullscreen check cover a burst of motion.
    fn reached(&mut self, cx: &mut Context<Self>) {
        if self.checking || self.feeds.notifs.read(cx).value.centre == self.output {
            return;
        }
        self.checking = true;
        cx.spawn(async move |corner, cx| {
            let covered = cx.background_spawn(async { hypr::fullscreen_focused() }).await;
            let _ = corner.update(cx, |corner, _| {
                corner.checking = false;
                if !covered {
                    corner.feeds.server.set_centre(&corner.output);
                }
            });
        }).detach();
    }
}

impl Render for Corner {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        rsx! {
            <div
                id="corner"
                class="size-full"
                // The initial pointer position can be inside this tiny
                // surface, so entering alone would miss the first motion.
                onMouseMove={cx.listener(|corner, _, _, cx| corner.reached(cx))}
            />
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reordering_keeps_both_corners_but_swapping_ids_rebuilds_both_by_name() {
        let (left, right) = (DisplayId::new(1), DisplayId::new(2));
        let reordered = [("DP-2".into(), right), ("DP-1".into(), left)];
        assert_eq!(replacement("DP-1", left, &reordered), None);
        assert_eq!(replacement("DP-2", right, &reordered), None);
        let swapped = [("DP-2".into(), left), ("DP-1".into(), right)];
        assert_eq!(replacement("DP-1", left, &swapped), Some("DP-1"));
        assert_eq!(replacement("DP-2", right, &swapped), Some("DP-2"));
    }

    #[test]
    fn only_a_provisional_name_follows_a_reused_id() {
        let id = DisplayId::new(9);
        let outputs = [("eDP-1".into(), id)];
        assert_eq!(replacement("screen-0", id, &outputs), Some("eDP-1"));
        assert_eq!(replacement("DP-3", id, &outputs), Some(""));
        assert_eq!(replacement("screen-custom", id, &outputs), Some(""));
        assert_eq!(replacement("eDP-1", id, &[]), Some(""));
    }
}
