//! What every window the shell opens has in common.
//!
//! GPUI is built for an editor, where a window nobody is typing into is a
//! window nobody is watching, and holding it to 30fps saves a laptop's
//! battery for the one in front. A shell inverts that: the bar, the OSD and
//! the notification column are watched constantly and focused never. They are
//! layer surfaces, and GPUI only ever marks a window active on a
//! `wl_keyboard::Enter` — which a surface that declines the keyboard cannot
//! receive — so `is_active()` is false for their whole life and the saving
//! throttle applies to every frame of every animation they play. A 260ms
//! marker gets eight frames instead of sixteen, and reads as a stutter.
//!
//! Nothing here idles in the sense the throttle is guarding against: a
//! surface asks for a frame only while something is moving, and asks for none
//! once it has settled. So the cap comes off and the compositor's frame
//! callback does the pacing, which is the refresh rate and nothing faster.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, DisplayId, Entity, Pixels, Render, Size, WeakEntity, Window, WindowHandle,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, layer_shell::*, point, px,
};

use super::screen::{self, STRETCH, Screens};
use crate::ease::{Curve, Tween};

/// The shell's window defaults. Stands in for `Default::default()` in every
/// `WindowOptions` the shell builds.
pub fn options() -> WindowOptions {
    WindowOptions { inactive_frame_interval: None, ..Default::default() }
}

/// A panel covering the full output, including the bar. Each caller chooses
/// its keyboard policy explicitly so a prompt can take exclusive focus.
pub fn panel(display: Option<DisplayId>, keyboard: KeyboardInteractivity) -> WindowOptions {
    full_output("caelestia-panel", display, keyboard, Some(px(-1.)))
}

/// Panels and pickers ignore reserved space. The launcher retains the
/// compositor default and each surface retains its own namespace.
pub(super) fn full_output(
    namespace: &str, display: Option<DisplayId>, keyboard: KeyboardInteractivity, exclusive_zone: Option<Pixels>,
) -> WindowOptions {
    WindowOptions {
        titlebar: None,
        display_id: display,
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), Size::new(STRETCH, STRETCH)))),
        app_id: Some(namespace.into()),
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: namespace.into(),
            layer: Layer::Overlay,
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            exclusive_zone,
            keyboard_interactivity: keyboard,
            ..Default::default()
        }),
        ..options()
    }
}

/// A pointer-only overlay. The dashboard ignores the exclusive zone
/// so it can place its input strip just below the top bar.
pub(super) fn overlay(
    namespace: &str,
    display: Option<DisplayId>,
    size: Size<Pixels>,
    anchor: Anchor,
    exclusive_zone: Option<Pixels>,
) -> WindowOptions {
    WindowOptions {
        titlebar: None,
        focus: false,
        display_id: display,
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size))),
        app_id: Some(namespace.into()),
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: namespace.into(),
            layer: Layer::Overlay,
            anchor,
            exclusive_zone,
            keyboard_interactivity: KeyboardInteractivity::None,
            ..Default::default()
        }),
        ..options()
    }
}

/// Subscribe after handover. A monitor change during the wait should not
/// start a second chain of ownership checks.
pub(super) fn watch_edges<T: 'static>(
    piece: &'static str,
    screens: &Entity<Screens>,
    feeds: &crate::feeds::Feeds,
    owner: &Entity<T>,
    sync: fn(&mut T, &mut Context<T>),
    cx: &mut App,
) {
    let (owner, screens) = (owner.downgrade(), screens.clone());
    let settings = feeds.settings.clone();
    crate::ours::once_ours(piece, cx, move |cx| {
        let _ = owner.update(cx, |owner, cx| {
            cx.observe(&screens, move |owner, _, cx| sync(owner, cx)).detach();
            cx.observe(&settings, move |owner, _, cx| sync(owner, cx)).detach();
            sync(owner, cx);
        });
    });
}

/// A disabled panel must give its strip back to the window underneath.
pub(super) fn edges<E: Render + 'static>(
    edges: &mut HashMap<DisplayId, AnyWindowHandle>,
    enabled: bool,
    cx: &mut App,
    build: impl Fn(DisplayId) -> (WindowOptions, E),
) {
    let outputs = if enabled { screen::outputs(cx) } else { Vec::new() };
    edges.retain(|display, edge| {
        let stays = outputs.iter().any(|(_, wanted)| wanted == display);
        if !stays {
            let _ = edge.update(cx, |_, window, _| window.remove_window());
        }
        stays
    });
    for (name, display) in outputs {
        if let std::collections::hash_map::Entry::Vacant(slot) = edges.entry(display) {
            let (options, view) = build(display);
            match cx.open_window(options, move |_, cx| cx.new(|_| view)) {
                Ok(edge) => { slot.insert(edge.into()); }
                Err(error) => eprintln!("cae: cannot open input strip on {name}: {error}"),
            }
        }
    }
}

/// A closing pane no longer owns the slot. Free it as soon as the current
/// update ends, so a request during the animation can open another pane.
/// Only the old window stays alive until its final frame.
pub(super) fn dismiss<T: 'static, Owner: 'static>(
    window: &mut Window,
    cx: &mut Context<T>,
    shown: &mut Tween,
    after: Duration,
    owner: &WeakEntity<Owner>,
    current: impl FnOnce(&mut Owner) -> &mut Option<WindowHandle<T>> + 'static,
) {
    if shown.target() == 0. {
        return;
    }
    shown.go(0., after, Curve::In);
    cx.notify();

    let owner = owner.clone();
    let closed = window.window_handle();
    // A key can ask for dismissal from inside owner.update().
    cx.defer(move |cx| {
        let _ = owner.update(cx, |owner, _| {
            let slot = current(owner);
            if slot.is_some_and(|handle| AnyWindowHandle::from(handle) == closed) {
                *slot = None;
            }
        });
    });
    cx.spawn_in(window, async move |_, cx| {
        cx.background_executor().timer(after).await;
        let _ = cx.update(|window, _| window.remove_window());
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_is_not_held_to_the_inactive_frame_rate() {
        assert!(
            options().inactive_frame_interval.is_none(),
            "a layer surface is never active, so a cap on inactive windows is a cap on everything"
        );
    }

    #[test]
    fn panels_keep_the_callers_keyboard_policy_and_cover_the_whole_output() {
        use KeyboardInteractivity::{Exclusive, OnDemand};
        let cover = Some(px(-1.));
        for (options, namespace, keyboard, zone) in [
            (panel(None, OnDemand), "caelestia-panel", OnDemand, cover),
            (panel(None, Exclusive), "caelestia-panel", Exclusive, cover),
            (full_output("caelestia-area-picker", None, Exclusive, cover), "caelestia-area-picker", Exclusive, cover),
            (full_output("caelestia-launcher", None, Exclusive, None), "caelestia-launcher", Exclusive, None),
        ] {
            let WindowKind::LayerShell(layer) = options.kind else { panic!("expected a layer surface") };
            assert_eq!(layer.namespace, namespace);
            assert_eq!(layer.keyboard_interactivity, keyboard);
            assert_eq!(layer.layer, Layer::Overlay);
            assert_eq!(layer.anchor, Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
            assert_eq!(layer.exclusive_zone, zone);
            assert_eq!(options.app_id.as_deref(), Some(layer.namespace.as_str()));
            assert!(options.inactive_frame_interval.is_none());
        }
    }

    #[test]
    fn pointer_layers_preserve_their_anchors_and_do_not_take_focus() {
        for (anchor, zone) in [
            (Anchor::TOP, Some(px(-1.))),
            (Anchor::RIGHT, None),
            (Anchor::BOTTOM | Anchor::RIGHT, None),
        ] {
            let options = overlay("caelestia-panel", None, Size::new(px(420.), px(2.)), anchor, zone);
            assert!(!options.focus);
            let WindowKind::LayerShell(layer) = options.kind else { panic!("expected a layer surface") };
            assert_eq!(layer.keyboard_interactivity, KeyboardInteractivity::None);
            assert_eq!(layer.anchor, anchor);
            assert_eq!(layer.exclusive_zone, zone);
            assert_eq!(options.app_id.as_deref(), Some(layer.namespace.as_str()));
        }
    }

    #[test]
    fn nothing_else_is_moved_off_gpuis_defaults() {
        let (ours, theirs) = (options(), WindowOptions::default());
        assert_eq!(ours.kind, theirs.kind);
        assert_eq!(ours.focus, theirs.focus);
        assert_eq!(ours.show, theirs.show);
        assert_eq!(ours.is_resizable, theirs.is_resizable);
    }
}
