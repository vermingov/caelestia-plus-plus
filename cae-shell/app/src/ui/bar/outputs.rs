//! A bar on every output, for as long as the output is there.
//!
//! Outputs come and go: a laptop is docked, a projector is plugged in. Each
//! needs a bar of its own, and a bar whose output has gone has to go with it.

use std::collections::{HashMap, hash_map::Entry};

use gpui::{AnyWindowHandle, App, DisplayId, Entity};

use crate::feeds::Feeds;
use crate::ui::screen::{self, Screens};

/// Brings the bars into line with the outputs: opens what is missing, closes
/// what has lost its screen.
fn sync(bars: &mut HashMap<(String, DisplayId), AnyWindowHandle>, feeds: &Feeds, preview: bool, cx: &mut App) {
    let wanted = screen::outputs(cx);

    // A provisional screen-0 can acquire its real output name without
    // changing display ID. Workspace and fullscreen state follow the name.
    bars.retain(|output, window| {
        let stays = wanted.contains(output);
        if !stays {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
        stays
    });

    for output in wanted {
        if let Entry::Vacant(slot) = bars.entry(output) {
            let (name, display) = slot.key();
            if let Some(window) = super::open(cx, *display, name, feeds, preview) {
                slot.insert(window);
            }
        }
    }
}

/// Keeps a bar on every output for the life of the shell, following the
/// list of outputs as it changes.
pub fn keep(cx: &mut App, screens: &Entity<Screens>, feeds: &Feeds, preview: bool) {
    let feeds = feeds.clone();
    let mut bars = HashMap::new();
    sync(&mut bars, &feeds, preview, cx);
    cx.observe(screens, move |_, cx| sync(&mut bars, &feeds, preview, cx)).detach();
}
