//! Everything that is drawn.
//!
//! Written as markup. `rsx!` is gpui-rsx's macro: it turns tags into the GPUI
//! builder calls they stand for while the shell is compiled, so none of it is
//! in the binary and a tag costs exactly what the calls would have. Layout
//! that never changes goes in `class`; anything that is a token of the theme
//! or is worked out while drawing is an attribute, which becomes the builder
//! call of the same name.

use std::ops::Range;

use gpui::{Pixels, px};

pub mod bar;
pub mod controls;
pub mod dashboard;
pub mod dial;
mod drawer;
pub mod eggs;
pub mod features;
pub mod field;
pub mod glyph;
mod gpu;
pub mod guard;
pub mod launcher;
pub mod lock;
pub mod notifs;
pub mod osd;
pub mod picker;
pub mod pictures;
pub mod pointer;
pub mod popout;
pub mod screen;
pub mod security;
pub mod session;
pub mod settings;
pub mod slider;
pub mod surface;
pub mod utilities;
mod wifi;

/// Fixed-height rows and fixed-width previews share the same scrolling
/// calculation. Keep one item on either side ready for the next frame.
pub(crate) fn visible_items(count: usize, stride: Pixels, viewport: Pixels, offset: Pixels, reveal: Option<usize>) -> (Pixels, Range<usize>) {
    let mut start = -offset;
    if let Some(index) = reveal {
        let item = stride * index as f32;
        start = start.min(item).max(item + stride - viewport);
    }
    start = start.min(stride * count as f32 - viewport).max(px(0.));
    let first = ((start / stride).floor() as usize).saturating_sub(1);
    let end = (((start + viewport) / stride).ceil() as usize + 1).min(count);
    (-start, first..end)
}

/// Short-lived views watch feeds that can stay quiet for the rest of the
/// session. Unsubscribe when the view goes away instead of leaving a weak
/// callback in the feed until its next change.
fn redraw_on<T: 'static, U: 'static>(cx: &mut gpui::Context<T>, feed: &gpui::Entity<U>) {
    let subscription = cx.observe(feed, |_, _, cx| cx.notify());
    cx.on_release(move |_, _| drop(subscription)).detach();
}

fn replace_if_changed<V: PartialEq>(current: &mut V, next: V) -> bool {
    if *current == next {
        return false;
    }
    *current = next;
    true
}

/// GPUI tracks every entity read during render. Keep the displayed value
/// on the view so an unrelated change to the source won't invalidate it.
fn watch_value<T: 'static, U: 'static, V: PartialEq + 'static>(
    cx: &mut gpui::Context<T>,
    source: &gpui::Entity<U>,
    visible: impl Fn(&U) -> V + 'static,
    field: fn(&mut T) -> &mut V,
) -> V {
    let initial = visible(source.read(cx));
    let subscription = cx.observe(source, move |view, source, cx| {
        if replace_if_changed(field(view), visible(source.read(cx))) {
            cx.notify();
        }
    });
    cx.on_release(move |_, _| drop(subscription)).detach();
    initial
}

/// Keep the task on the view to cancel delayed reads and discard stale
/// results when superseded. Return true from apply when the view changed.
/// Run commands with side effects separately so they survive cancellation.
pub(crate) fn read_after<T: 'static, R: Send + 'static>(
    cx: &mut gpui::Context<T>,
    after: std::time::Duration,
    read: impl FnOnce() -> R + Send + 'static,
    apply: impl FnOnce(&mut T, R) -> bool + 'static,
) -> gpui::Task<()> {
    use gpui::AppContext;

    cx.spawn(async move |panel, cx| {
        if !after.is_zero() {
            cx.background_executor().timer(after).await;
        }
        let result = cx.background_spawn(async move { read() }).await;
        let _ = panel.update(cx, |panel, cx| {
            if apply(panel, result) {
                cx.notify();
            }
        });
    })
}

/// What a key, or somebody at the door, asks of a panel that opens and
/// shuts. The launcher has one of its own: what it opens with is a query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Show,
    Hide,
    Toggle,
}

impl Ask {
    pub fn named(word: Option<&str>) -> Ask {
        match word {
            Some("show") => Ask::Show,
            Some("hide") => Ask::Hide,
            _ => Ask::Toggle,
        }
    }
}

/// The strict form, for the whole shell. The plain one drops a class it does
/// not know and the style is simply never applied; this one refuses to
/// compile it.
pub(crate) use gpui_rsx::rsx_strict as rsx;
