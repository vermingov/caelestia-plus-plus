//! Which of GPUI's displays is which output, kept current for everything
//! that puts a surface on every screen.

use std::time::Duration;

use gpui::{App, AppContext, Context, DisplayId, Entity, Global, Task};
use uuid::Uuid;

use crate::feeds::Feeds;

/// Which GPUI display is the output Hyprland calls by this name.
///
/// GPUI keeps a Wayland output's name to itself, but the UUID it reports is
/// made from that name and nothing else, so making the same UUID from
/// Hyprland's name finds it. Better than pairing by geometry, which two
/// mirrored outputs share.
fn output_uuid(name: &str) -> Uuid {
    Uuid::new_v5(&Uuid::NAMESPACE_DNS, name.as_bytes())
}

fn display_named(cx: &App, output: &str) -> Option<DisplayId> {
    let wanted = output_uuid(output);
    cx.displays().into_iter().find(|display| display.uuid().ok() == Some(wanted)).map(|display| display.id())
}

/// Keep startup consumers on the same monitor snapshot. A display can
/// arrive between the first lookup and the next retry, so an empty result
/// gets a fresh look at GPUI without asking the compositor again.
pub fn outputs(cx: &App) -> Vec<(String, DisplayId)> {
    if let Some(kept) = cx.try_global::<Kept>() {
        let screens = kept.0.read(cx);
        if !screens.list.is_empty() {
            return screens.list.clone();
        }
        return look(cx, &screens.names, &[]);
    }
    let names = cae_core::hypr::monitors().into_iter().map(|(name, ..)| name).collect::<Vec<_>>();
    look(cx, &names, &[])
}

/// Match each name in the order reported by Hyprland. Compute each
/// display UUID once, even when several outputs arrive together.
fn look(cx: &App, names: &[String], previous: &[(String, DisplayId)]) -> Vec<(String, DisplayId)> {
    let displays = cx.displays().into_iter().map(|display| (display.id(), display.uuid().ok())).collect::<Vec<_>>();
    if names.is_empty() {
        unnamed(&displays, previous)
    } else {
        named(names, &displays)
    }
}

fn named(names: &[String], displays: &[(DisplayId, Option<Uuid>)]) -> Vec<(String, DisplayId)> {
    names.iter().filter_map(|name| {
        let wanted = output_uuid(name);
        let (display, _) = displays.iter().find(|(_, uuid)| *uuid == Some(wanted))?;
        Some((name.clone(), *display))
    }).collect()
}

pub(super) fn provisional(name: &str) -> bool {
    name.strip_prefix("screen-").is_some_and(|index| index.parse::<u32>().is_ok())
}

/// GPUI's display order can change on hotplug. Keep existing fallback
/// names on their displays and never give a removed screen's name to its
/// replacement in the same update.
fn unnamed(displays: &[(DisplayId, Option<Uuid>)], previous: &[(String, DisplayId)]) -> Vec<(String, DisplayId)> {
    // A transient empty Hyprland reply should not discard a real name
    // while the same Wayland output still confirms it.
    let mut list = previous.iter().filter(|(name, old)| {
        displays.iter().any(|(id, uuid)| id == old && (provisional(name) || *uuid == Some(output_uuid(name))))
    }).cloned().collect::<Vec<_>>();
    let mut next = 0;
    for &(display, _) in displays {
        if list.iter().any(|(_, id)| *id == display) {
            continue;
        }
        let name = loop {
            let name = format!("screen-{next}");
            next += 1;
            if !previous.iter().any(|(old, _)| *old == name) {
                break name;
            }
        };
        list.push((name, display));
    }
    list
}

pub struct Screens {
    list: Vec<(String, DisplayId)>,
    names: Vec<String>,
    pending: Option<Task<()>>,
}

struct Kept(Entity<Screens>);

impl Global for Kept {}

/// How long GPUI may take to hear of an output Hyprland has named, and how
/// often it is looked at meanwhile: at startup the displays arrive a few
/// milliseconds after the application does, and so does a monitor plugged in.
const CATCHING_UP: Duration = Duration::from_millis(25);
const PATIENCE: u32 = 200;

/// Where no compositor names its outputs, nothing says when one comes or
/// goes either, and the displays are looked at on this slow tick instead.
const UNNAMED_TICK: Duration = Duration::from_secs(5);

/// Seed the list from the monitor reply already read by Feeds. Replacing
/// the retry task on a name change also interrupts the slow unnamed poll.
pub fn keep(cx: &mut App, feeds: &Feeds) -> Entity<Screens> {
    let screens = cx.new(|cx| {
        cx.observe(&feeds.hypr, |screens: &mut Screens, hypr, cx| {
            let names = &hypr.read(cx).value.outputs;
            if screens.names != *names || (screens.pending.is_none() && screens.list.len() != names.len()) {
                screens.names.clone_from(names);
                screens.scan(cx);
                screens.schedule(cx);
            }
        }).detach();
        let names = feeds.hypr.read(cx).value.outputs.clone();
        let list = look(cx, &names, &[]);
        let mut screens = Screens { list, names, pending: None };
        screens.schedule(cx);
        screens
    });
    cx.set_global(Kept(screens.clone()));
    screens
}

impl Screens {
    fn scan(&mut self, cx: &mut Context<Self>) {
        let list = look(cx, &self.names, &self.list);
        if self.list != list {
            self.list = list;
            cx.notify();
        }
    }

    fn delay(&self, attempt: u32) -> Option<Duration> {
        let complete = !self.list.is_empty() && (self.names.is_empty() || self.list.len() == self.names.len());
        if !complete && attempt < PATIENCE {
            Some(CATCHING_UP)
        } else {
            self.names.is_empty().then_some(UNNAMED_TICK)
        }
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.pending = self.delay(1).map(|mut wait| cx.spawn(async move |screens, cx| {
            for attempt in 2.. {
                cx.background_executor().timer(wait).await;
                let Ok(Some(next)) = screens.update(cx, |screens, cx| {
                    screens.scan(cx);
                    let next = screens.delay(attempt);
                    if next.is_none() {
                        screens.pending = None;
                    }
                    next
                }) else {
                    return;
                };
                wait = next;
            }
        }));
    }
}

/// The display the person is looking at, which is where anything that opens
/// because a key was pressed belongs: a keybind does not say where it was
/// pressed. Nothing when the compositor is not one that says, and whatever
/// opens then goes wherever the compositor puts it.
pub fn focused_display(cx: &App) -> Option<DisplayId> {
    focused_output(cx).map(|(_, display)| display)
}

/// Take a single focus reading for both the policy and the window placement.
pub(super) fn focused_output(cx: &App) -> Option<(String, DisplayId)> {
    let name = cae_core::hypr::focused_monitor()?;
    let display = display_named(cx, &name)?;
    Some((name, display))
}

/// A key-opened panel needs a destination even without compositor focus.
/// Use the first known display without copying the whole monitor list.
pub fn focused_or_first(cx: &App) -> Option<DisplayId> {
    focused_display(cx).or_else(|| {
        if let Some(kept) = cx.try_global::<Kept>()
            && let Some((_, display)) = kept.0.read(cx).list.first()
        {
            return Some(*display);
        }
        outputs(cx).first().map(|(_, display)| *display)
    })
}

/// The size to ask for an axis a layer surface is anchored across: none.
///
/// Anchoring a surface to two opposite edges does not stretch it between
/// them. Asking for no size along that axis does, and any size that is asked
/// for is taken at its word: the surface is made that big and centred between
/// its anchors. A bar asked for at 1920 wide is the right width on the screen
/// it was written on and on no other.
pub const STRETCH: gpui::Pixels = gpui::px(0.);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_outputs_follow_hyprland_order_and_wait_for_missing_displays() {
        let (a, b) = (DisplayId::new(1), DisplayId::new(2));
        let names = ["DP-1".into(), "DP-2".into()];
        let both = [(b, Some(output_uuid("DP-2"))), (a, Some(output_uuid("DP-1")))];
        assert_eq!(named(&names, &both[..1]), [("DP-2".into(), b)]);
        assert_eq!(named(&names, &both), [("DP-1".into(), a), ("DP-2".into(), b)]);
    }

    #[test]
    fn empty_monitor_reply_only_keeps_a_real_name_if_wayland_confirms_it() {
        let id = DisplayId::new(1);
        let prior = [("DP-1".into(), id)];
        assert_eq!(unnamed(&[(id, Some(output_uuid("DP-1")))], &prior), prior);
        assert_eq!(unnamed(&[(id, Some(output_uuid("DP-2")))], &prior), [("screen-0".into(), id)]);
    }

    #[test]
    fn fallback_names_survive_reordering_and_do_not_jump_to_a_new_display() {
        let (a, b, c) = (DisplayId::new(1), DisplayId::new(2), DisplayId::new(3));
        let first = unnamed(&[(a, None), (b, None)], &[]);
        assert_eq!(first, [("screen-0".into(), a), ("screen-1".into(), b)]);
        assert_eq!(unnamed(&[(b, None), (a, None)], &first), first);
        let changed = unnamed(&[(c, None), (b, None)], &first);
        assert_eq!(changed, [("screen-1".into(), b), ("screen-2".into(), c)]);
        assert_eq!(unnamed(&[(c, None), (b, None)], &changed), changed);
    }

    #[test]
    fn only_unnamed_displays_keep_polling_once_settled() {
        let mut screens = Screens { list: Vec::new(), names: Vec::new(), pending: None };
        assert_eq!(screens.delay(1), Some(CATCHING_UP));
        assert_eq!(screens.delay(PATIENCE), Some(UNNAMED_TICK));
        screens.list.push(("screen-0".into(), DisplayId::new(1)));
        assert_eq!(screens.delay(1), Some(UNNAMED_TICK));
        screens.names = vec!["DP-1".into(), "DP-2".into()];
        screens.list[0].0 = "DP-1".into();
        assert_eq!(screens.delay(1), Some(CATCHING_UP));
        assert_eq!(screens.delay(PATIENCE), None);
        screens.list.push(("DP-2".into(), DisplayId::new(2)));
        assert_eq!(screens.delay(1), None);
    }
}
