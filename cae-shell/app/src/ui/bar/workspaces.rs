//! The workspace row: one track with a travelling marker under the numbers,
//! rather than a filled box that jumps from one to the next. The thing that
//! moves should look like one thing moving.

use std::time::{Duration, Instant};

use cae_core::{hypr, logo};
use gpui::{
    App, FontWeight, IntoElement, ScrollWheelEvent, Styled, Window, div,
    prelude::*, px,
};

use crate::ui::rsx;
use crate::{actions, ease, theme};

/// A pip's width, and the distance from one pip's left edge to the next.
/// Fixed rather than measured: a marker placed from a count of pips cannot
/// drift out of register, and two digits fit in a width meant for one.
const PIP: f32 = 22.;
const PITCH: f32 = 24.;
/// The track's own padding, which is where the first pip starts.
const INSET: f32 = 3.;

const TRAVEL: Duration = Duration::from_millis(210);

/// The marker can be stretched across several slots when another
/// workspace is requested. Start the next move at both visible edges.
#[derive(Default)]
pub struct Marker {
    slot: Option<usize>,
    edges: (f32, f32),
    flight: Option<Flight>,
}

struct Flight {
    start: Instant,
    from: (f32, f32),
}

impl Marker {
    fn step(&mut self, slot: usize, trail: bool, reduced: bool, now: Instant) {
        let target = INSET + slot as f32 * PITCH;
        if reduced || self.slot.is_none() {
            self.flight = None;
        } else if self.slot != Some(slot) {
            self.flight = Some(Flight { start: now, from: self.edges });
        }
        self.slot = Some(slot);
        if let Some(flight) = &self.flight {
            let time = now.saturating_duration_since(flight.start);
            if time < TRAVEL {
                let t = time.as_secs_f32() / TRAVEL.as_secs_f32();
                let (left, right) = flight.from;
                let settle = ease::settle();
                let front = settle((t * 1.3).min(1.));
                let back = if trail { settle(((t - 0.12) / 0.88).max(0.)) } else { front };
                // Move both sides together when contracting around an
                // intermediate slot, so the edges can never cross.
                let a = if target > right - PIP { back } else { front };
                let b = if target < left { back } else { front };
                self.edges = (left + (target - left) * a, right + (target + PIP - right) * b);
                return;
            }
        }
        self.flight = None;
        self.edges = (target, target + PIP);
    }
}

/// One pip, as drawn.
struct Pip {
    id: i64,
    label: String,
    occupied: bool,
    focused: bool,
    windows: i64,
}

/// The group of pips the focused workspace falls in: 1–5, then 6–10, and so
/// on. A fixed group that pages, rather than a row whose length changes under
/// the pointer every time a workspace empties.
fn pips(workspaces: &[&hypr::Workspace], options: &logo::BarConfig) -> (Vec<Pip>, usize) {
    let shown = options.shown.max(1);
    let focused = workspaces.iter().find(|w| w.focused).map_or(1, |w| w.id);
    let offset = (focused - 1).div_euclid(shown) * shown;

    let pips = (0..shown)
        .map(|index| {
            let id = offset + index + 1;
            let workspace = workspaces.iter().find(|w| w.id == id);
            let windows = workspace.map_or(0, |w| w.windows);
            let occupied = windows > 0;
            let is_focused = id == focused;

            // The config can put a character in place of the number: one for
            // every pip, and separate ones for the occupied and focused.
            let label = [
                (is_focused, &options.active_label),
                (occupied, &options.occupied_label),
                (true, &options.label),
            ]
            .into_iter()
            .find(|(applies, label)| *applies && !label.is_empty())
            .map_or_else(|| id.to_string(), |(_, label)| label.clone());

            Pip { id, label, occupied, focused: is_focused, windows }
        })
        .collect();

    (pips, (focused - 1 - offset).max(0) as usize)
}

pub fn row(workspaces: &[&hypr::Workspace], options: &logo::BarConfig, marker: &mut Marker, window: &mut Window) -> impl IntoElement + use<> {
    let (pips, focused) = pips(workspaces, options);
    marker.step(focused, options.active_trail, ease::reduced(), Instant::now());
    if marker.flight.is_some() {
        window.request_animation_frame();
    }
    let (left, right) = marker.edges;

    // The run of workspaces that have something on them: it says which part
    // of the row is in use without marking each one.
    let first = pips.iter().position(|pip| pip.occupied);
    let last = pips.iter().rposition(|pip| pip.occupied);
    let occupied_run = options.occupied_bg.then_some(first.zip(last)).flatten().map(|(first, last)| {
        rsx! {
            <div
                class="absolute h-[20px]"
                top={px(3.)}
                left={px(INSET + first as f32 * PITCH)}
                w={px((last - first + 1) as f32 * PITCH - 2.)}
                rounded={px(6.)}
                bg={theme::accent_tint(0.10)}
            />
        }
    });

    let show_windows = options.show_windows;

    rsx! {
        <div
            id="workspaces"
            class="relative flex flex-none items-center h-[26px]"
            gap={px(PITCH - PIP)}
            px={px(INSET)}
            // Scrolling the row walks the workspaces, and stops there: the
            // bar behind it would take the same scroll for the volume.
            onScrollWheel={|event: &ScrollWheelEvent, window: &mut Window, cx: &mut App| {
                let down = event.delta.pixel_delta(window.line_height()).y < px(0.);
                actions::cycle_workspace(cx, down);
                cx.stop_propagation();
            }}
        >
            {...occupied_run}
            <div class="absolute h-[20px]" top={px(3.)} left={px(left)} w={px(right - left)} rounded={px(6.)} bg={theme::accent()} />
            {for pip in pips {
                {number(pip, show_windows)}
            }}
        </div>
    }
}

/// One workspace's number, and how many windows are on it when the config
/// asks for that.
fn number(pip: Pip, show_windows: bool) -> impl IntoElement {
    let id = pip.id;
    let colour = match (pip.focused, pip.occupied) {
        (true, _) => theme::on_accent(),
        (false, true) => theme::text(),
        (false, false) => theme::text_dim(),
    };

    rsx! {
        <div
            id={("workspace", id as usize)}
            class="relative flex items-center justify-center h-[20px]"
            w={px(PIP)}
            rounded={px(6.)}
            text_size={px(12.)}
            font_features={theme::tabular()}
            text_color={colour}
            when={(pip.focused, |pip| pip.font_weight(FontWeight::SEMIBOLD))}
            when={(!pip.focused, |pip| pip.hover(|style| style.bg(theme::white(0.08)).text_color(theme::text())))}
            onClick={move |_, _, cx| actions::focus_workspace(cx, id)}
        >
            {pip.label}
            {...(show_windows && pip.windows > 0).then(|| rsx! {
                <div
                    class="absolute"
                    right={px(1.)}
                    bottom={px(0.)}
                    text_size={px(8.)}
                    line_height={px(8.)}
                    opacity={0.65}
                >
                    {pip.windows.to_string()}
                </div>
            })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_labels_and_marker_follow_the_same_page() {
        let occupied = hypr::Workspace { id: 6, windows: 2, ..Default::default() };
        let focused = hypr::Workspace { id: 9, windows: 1, focused: true, ..Default::default() };
        let options = logo::BarConfig { occupied_label: "+".into(), active_label: "*".into(), ..Default::default() };
        let (shown, slot) = pips(&[&occupied, &focused], &options);
        assert_eq!(shown.iter().map(|pip| pip.label.as_str()).collect::<Vec<_>>(), ["+", "7", "8", "*", "10"]);
        assert_eq!(shown[slot].id, focused.id);
        assert!(shown[slot].focused);
        assert_eq!(shown[0].windows, 2);

        let mut marker = Marker::default();
        marker.step(slot, true, false, Instant::now());
        assert_eq!(marker.edges.0, INSET + 3. * PITCH);
        assert!(marker.flight.is_none());
    }

    #[test]
    fn reversing_keeps_both_visible_edges_and_stops_at_the_new_slot() {
        let mut marker = Marker::default();
        let start = Instant::now();
        marker.step(0, true, false, start);
        marker.step(4, true, false, start);
        let turn = start + Duration::from_millis(47);
        marker.step(4, true, false, turn);
        let before = marker.edges;
        assert!(before.1 - before.0 > PIP);
        marker.step(0, true, false, turn);
        assert!((marker.edges.0 - before.0).abs() < 0.001);
        assert!((marker.edges.1 - before.1).abs() < 0.001);
        marker.step(0, true, false, turn + TRAVEL);
        assert!(marker.flight.is_none());
        assert_eq!(marker.edges, (INSET, INSET + PIP));
        marker.step(4, true, true, turn + TRAVEL);
        assert!(marker.flight.is_none());
        assert_eq!(marker.edges.0, INSET + 4. * PITCH);
    }
}
