//! The workspace row: one track with a travelling marker under the numbers,
//! rather than a filled box that jumps from one to the next. The thing that
//! moves should look like one thing moving.

use std::time::{Duration, Instant};

use cae_core::{hypr, logo};
use gpui::{
    App, FontWeight, IntoElement, ScrollWheelEvent, SharedString, Styled, Window, div,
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
    label: SharedString,
    occupied: bool,
    focused: bool,
    count: Option<SharedString>,
}

const SLOTS: usize = logo::BarConfig::MAX_SHOWN as usize;

/// One page per strip. The strip resets it on configuration changes.
/// Animation frames reuse the same labels and counts until the page changes.
#[derive(Default)]
pub(super) struct Page {
    pips: Vec<Pip>,
    focused: usize,
    windows: [i64; SLOTS],
}

impl Page {
    pub fn update(&mut self, workspaces: &[hypr::Workspace], output: &str, options: &logo::BarConfig) -> bool {
        // A shell-generated output name may match no monitor. In that case
        // keep the global workspace row, even with per-monitor paging on.
        let local = options.per_monitor && workspaces.iter().any(|w| w.monitor == output);
        let visible = workspaces.iter().filter(|w| !local || w.monitor == output);
        let focused = visible.clone().find(|w| w.focused).map_or(1, |w| w.id);
        let shown = options.shown.clamp(1, logo::BarConfig::MAX_SHOWN);
        let slot = focused.wrapping_sub(1).rem_euclid(shown) as usize;
        let first = focused.wrapping_sub(slot as i64);

        // Walk backwards so the first entry still wins for duplicate ids.
        let mut windows = [0; SLOTS];
        for workspace in visible.rev() {
            let index = workspace.id.wrapping_sub(first);
            if (0..shown).contains(&index) {
                windows[index as usize] = if options.show_windows {
                    workspace.windows.max(0)
                } else {
                    i64::from(workspace.windows > 0)
                };
            }
        }
        if self.focused == slot && self.windows == windows
            && self.pips.len() == shown as usize && self.pips[slot].id == focused
        {
            return false;
        }
        self.focused = slot;
        self.windows = windows;
        self.pips.clear();
        self.pips.extend(windows[..shown as usize].iter().enumerate().map(|(index, &n)| {
            let id = first.wrapping_add(index as i64);
            let focused = index == slot;
            let occupied = n > 0;
            let label = [
                (focused, &options.active_label),
                (occupied, &options.occupied_label),
                (true, &options.label),
            ]
            .into_iter()
            .find(|(applies, label)| *applies && !label.is_empty())
            .map_or_else(|| SharedString::from(id.to_string()), |(_, label)| SharedString::from(label));
            let count = (options.show_windows && occupied).then(|| SharedString::from(n.to_string()));
            Pip { id, label, occupied, focused, count }
        }));
        true
    }
}

pub fn row(page: &Page, options: &logo::BarConfig, marker: &mut Marker, window: &mut Window) -> impl IntoElement + use<> {
    let pips = &page.pips;
    let focused = page.focused;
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
                {number(pip)}
            }}
        </div>
    }
}

/// One workspace's number, and how many windows are on it when the config
/// asks for that.
fn number(pip: &Pip) -> impl IntoElement + use<> {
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
            {pip.label.clone()}
            {...pip.count.as_ref().map(|count| rsx! {
                <div
                    class="absolute"
                    right={px(1.)}
                    bottom={px(0.)}
                    text_size={px(8.)}
                    line_height={px(8.)}
                    opacity={0.65}
                >
                    {count.clone()}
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
        let options = logo::BarConfig { show_windows: true, occupied_label: "+".into(), active_label: "*".into(), ..Default::default() };
        let mut page = Page::default();
        let id = focused.id;
        assert!(page.update(&[occupied, focused], "", &options));
        let (shown, slot) = (&page.pips, page.focused);
        assert_eq!(shown.iter().map(|pip| pip.label.as_str()).collect::<Vec<_>>(), ["+", "7", "8", "*", "10"]);
        assert_eq!(shown[slot].id, id);
        assert!(shown[slot].focused);
        assert_eq!(shown[0].count.as_deref(), Some("2"));

        let mut marker = Marker::default();
        marker.step(slot, true, false, Instant::now());
        assert_eq!(marker.edges.0, INSET + 3. * PITCH);
        assert!(marker.flight.is_none());
    }

    #[test]
    fn other_screens_hidden_counts_and_off_page_changes_do_not_move_the_row() {
        let mut workspaces = [
            hypr::Workspace { id: 2, monitor: "left".into(), windows: 1, focused: true, ..Default::default() },
            hypr::Workspace { id: 8, monitor: "right".into(), windows: 2, focused: true, ..Default::default() },
            hypr::Workspace { id: 10, monitor: "right".into(), ..Default::default() },
        ];
        let options = logo::BarConfig { per_monitor: true, ..Default::default() };
        let mut page = Page::default();
        assert!(page.update(&workspaces, "right", &options));
        assert_eq!(page.pips[page.focused].id, 8);
        workspaces[0].windows = 0;
        workspaces[1].windows = 3;
        assert!(!page.update(&workspaces, "right", &options));
        workspaces[2].id = 11;
        workspaces[2].windows = 4;
        assert!(!page.update(&workspaces, "right", &options));
        workspaces[1].windows = 0;
        assert!(page.update(&workspaces, "right", &options));
        assert!(!page.pips[page.focused].occupied);
        assert!(page.update(&workspaces, "unknown", &options));
        assert_eq!(page.pips[page.focused].id, 2);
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
