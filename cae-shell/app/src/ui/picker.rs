//! Choosing a piece of the screen, which is how a screenshot of less than
//! all of it is taken.
//!
//! One surface over each screen, and a rectangle dragged out on it. With
//! nothing dragged yet the rectangle is whatever window is under the
//! pointer, so the common case — a shot of one window — is a single click.
//! What is chosen goes to `caelestia screenshot`, which crops it and opens
//! the editor: the same command the keybind would have run for a fullscreen
//! shot, so a shot always ends up in the same place.

mod frozen;

use std::sync::Arc;
use std::time::{Duration, Instant};

use cae_core::hypr;
use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Context, DisplayId, FocusHandle, Focusable, Global, IntoElement,
    KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Render, RenderImage, Size, Styled, Window,
    actions, div, img, layer_shell::KeyboardInteractivity, point, prelude::*, px,
};

use crate::theme;
use crate::ui::{pointer, rsx, screen, surface};

actions!(picker, [Cancel]);

/// The name the compositor knows it by, which is also what a rule for it
/// would be written against.
const NAMESPACE: &str = "caelestia-area-picker";

/// A selection smaller than this in either direction is a click that meant
/// to take the window under it, not a region.
const A_SPECK: f32 = 8.;

/// What the shot is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Want {
    /// Hold the screen still while it is chosen from.
    pub freeze: bool,
    /// To the clipboard rather than to the editor.
    pub clip: bool,
}

impl Want {
    pub fn from(words: &mut dyn Iterator<Item = &str>) -> Want {
        let mut want = Want { freeze: false, clip: false };
        for word in words {
            match word {
                "freeze" => want.freeze = true,
                "clip" => want.clip = true,
                _ => {}
            }
        }
        want
    }
}

/// Once, at startup: what the keys do while it is up.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Cancel, Some("Picker"))]);
}

/// The surfaces that are up, so that whichever screen is chosen on can take
/// the rest away with it.
#[derive(Default)]
struct Up {
    capturing: bool,
    windows: Vec<AnyWindowHandle>,
}

impl Global for Up {}

/// Opens it on every screen. Already open: nothing, since it has the
/// keyboard and a second one could not be reached anyway.
pub fn ask(want: Want, cx: &mut App) {
    let up = cx.default_global::<Up>();
    if up.capturing || !up.windows.is_empty() {
        return;
    }
    up.capturing = true;
    let outputs = screen::outputs(cx);
    // Finish capturing all screens before opening any overlays. The compositor
    // and the PNG decoder can both take time, particularly on a multihead desk.
    cx.spawn(async move |cx: &mut AsyncApp| {
        let screens = cx.background_spawn(async move { prepare(outputs, want) }).await;
        cx.update(|cx| {
            let mut up = Up::default();
            for (name, display, at) in screens {
                let options = surface::full_output(NAMESPACE, Some(display), KeyboardInteractivity::Exclusive, Some(px(-1.)));
                match cx.open_window(options, move |window, cx| cx.new(|cx| Picker::new(at, window, cx))) {
                    Ok(picker) => up.windows.push(picker.into()),
                    Err(error) => eprintln!("cae: cannot open the picker on {name}: {error}"),
                }
            }
            cx.set_global(up);
        });
    })
    .detach();
}

fn prepare(outputs: Vec<(String, DisplayId)>, want: Want) -> Vec<(String, DisplayId, Screen)> {
    let showing = hypr::showing();
    let windows = hypr::windows();
    let mut screens = Vec::with_capacity(outputs.len());
    for (name, display) in outputs {
        let (x, y, on_screen) = showing.iter().find(|monitor| monitor.name == name)
            .map_or((0, 0, None), |monitor| (monitor.x, monitor.y, monitor.workspace));
        // Only what is on the workspace this screen is showing, in the
        // screen's own coordinates.
        let here: Vec<Bounds<Pixels>> = windows
            .iter()
            .filter(|window| Some(window.workspace) == on_screen)
            .map(|window| {
                Bounds::new(
                    point(px((window.at.0 - x) as f32), px((window.at.1 - y) as f32)),
                    Size::new(px(window.size.0 as f32), px(window.size.1 as f32)),
                )
            })
            .collect();

        let still = if want.freeze { frozen::capture(&name) } else { None };
        screens.push((name, display, Screen { x, y, windows: here, still, want }));
    }
    screens
}

/// Takes them all away. `window` is the one whose press or key this is: a
/// window cannot be asked to do anything while it is already doing
/// something, so that one takes itself away instead of being told to.
fn done(window: &mut Window, cx: &mut App) {
    let here = window.window_handle();
    for picker in std::mem::take(&mut cx.default_global::<Up>().windows) {
        if picker != here {
            let _ = picker.update(cx, |_, window, _| window.remove_window());
        }
    }
    window.remove_window();
}

/// What one screen is, as far as the picker is concerned.
struct Screen {
    /// Where the screen is among the others, which is what turns a selection
    /// on it into one the compositor can crop.
    x: i32,
    y: i32,
    /// The windows on it, in the order they lie.
    windows: Vec<Bounds<Pixels>>,
    still: Option<Arc<RenderImage>>,
    want: Want,
}

pub struct Picker {
    at: Screen,
    /// Where the pointer went down, while it is still down.
    from: Option<gpui::Point<Pixels>>,
    /// What would be taken if it were let go of now.
    chosen: Option<Bounds<Pixels>>,
    focus: FocusHandle,
    /// When this surface came up.
    ///
    /// On a desk with three screens the picker opened and was gone in the
    /// same instant, having taken whatever was under the pointer. Something
    /// arrives at a surface that has only just been born and is read as a
    /// choice; which event it is has not been pinned down — it is not one
    /// the handlers here ever see logged — so this refuses to be finished by
    /// anything at all for a moment after opening. Nobody presses a key and
    /// picks a region a fifth of a second later, so nothing real is lost.
    born: Instant,
}

/// How long the picker ignores being told it is finished.
const SETTLING: Duration = Duration::from_millis(220);

impl Picker {
    fn new(at: Screen, window: &mut Window, cx: &mut Context<Self>) -> Picker {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Picker { at, from: None, chosen: None, focus, born: Instant::now() }
    }

    /// The window under `at`, if any: the topmost, since the list is in the
    /// order they lie.
    fn window_under(&self, at: gpui::Point<Pixels>) -> Option<Bounds<Pixels>> {
        self.at.windows.iter().find(|window| window.contains(&at)).copied()
    }

    fn moved(&mut self, to: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let chosen = match self.from {
            Some(from) => Some(between(from, to)),
            None => self.window_under(to),
        };
        if chosen != self.chosen {
            self.chosen = chosen;
            cx.notify();
        }
    }

    /// Lets go: what is chosen is taken, unless it is too small to have been
    /// meant, in which case it is the window under the pointer.
    fn taken(&mut self, at: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        log::debug!("picker: asked to finish at {at:?}, {:?} after opening", self.born.elapsed());
        if self.born.elapsed() < SETTLING {
            log::debug!("picker: finished {:?} after opening, ignored", self.born.elapsed());
            self.from = None;
            return;
        }
        // A release with no press before it is not a choice. A surface is
        // born believing the pointer is already inside it, and on a desk with
        // several screens one of the pickers is handed a release that belongs
        // to nothing — which was taken as a click, and a click with no drag
        // means "the window under the pointer". The picker appeared and shot
        // whatever was beneath the cursor in the same instant, which is the
        // freeze never being seen at all.
        let Some(from) = self.from.take() else {
            log::debug!("picker: release with no press, ignored");
            return;
        };
        let big_enough = |region: &Bounds<Pixels>| region.size.width > px(A_SPECK) && region.size.height > px(A_SPECK);
        log::debug!("picker: taken, from {from:?} to {at:?}");
        let Some(region) = Some(between(from, at)).filter(big_enough).or_else(|| self.window_under(at)) else {
            return done(window, cx);
        };
        let (x, y) = (self.at.x + f32::from(region.origin.x) as i32, self.at.y + f32::from(region.origin.y) as i32);
        let (width, height) = (f32::from(region.size.width) as i32, f32::from(region.size.height) as i32);
        let want = self.at.want;
        let still = self.at.still.clone();
        let viewport = window.viewport_size();
        // Off the drawing thread, and after the surfaces have gone: a shot
        // taken while they are up is a shot of them.
        done(window, cx);
        cx.defer(move |cx| {
            cx.background_spawn(async move {
                if !still.is_some_and(|still| frozen::save(still, region, viewport, want.clip)) {
                    take(x, y, width, height, want);
                }
            })
            .detach();
        });
    }
}

/// The rectangle between two corners, whichever way round they were given.
///
/// `Bounds::from_corners` takes the second from the first and no more, so a
/// drag up or to the left comes out with a negative width: too small to be
/// "big enough", drawn inside out, and a region `grim` would refuse. A
/// rectangle has no direction, and neither should the drag that makes one.
fn between(one: gpui::Point<Pixels>, other: gpui::Point<Pixels>) -> Bounds<Pixels> {
    Bounds::from_corners(
        point(one.x.min(other.x), one.y.min(other.y)),
        point(one.x.max(other.x), one.y.max(other.y)),
    )
}

/// Hands the region to the CLI, which crops it and does what the keybind
/// would have done with a whole screen.
fn take(x: i32, y: i32, width: i32, height: i32, want: Want) {
    let region = format!("{x},{y} {width}x{height}");
    let mut asking = std::process::Command::new("caelestia");
    asking.args(["screenshot", "-r", &region]);
    if want.clip {
        asking.arg("--clipboard");
    }
    let _ = asking.status();
}

impl Focusable for Picker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.chosen;

        rsx! {
            <div
                id="picker"
                class="relative size-full cursor-crosshair"
                key_context="Picker"
                track_focus={&self.focus}
                on_action={|_: &Cancel, window: &mut Window, cx: &mut App| done(window, cx)}
                onMouseDown={(MouseButton::Left, cx.listener(|picker: &mut Picker, event: &MouseDownEvent, _, cx| {
                    log::debug!("picker: press at {:?}, clicks {}", event.position, event.click_count);
                    picker.from = Some(event.position);
                    picker.moved(event.position, cx);
                }))}
                onMouseMove={cx.listener(|picker: &mut Picker, event: &MouseMoveEvent, _, cx| picker.moved(event.position, cx))}
                onMouseUp={(MouseButton::Left, cx.listener(|picker: &mut Picker, event: &MouseUpEvent, window, cx| {
                    log::debug!("picker: release at {:?}, pressed {:?}", event.position, picker.from);
                    picker.taken(event.position, window, cx)
                }))}
                // The other button is "never mind", as Escape is.
                onMouseUp={(MouseButton::Right, |_, window: &mut Window, cx: &mut App| done(window, cx))}
            >
                {...self.at.still.clone().map(|still| rsx! {
                    <img class="absolute size-full" src={still} object_fit={ObjectFit::Fill} />
                })}
                {...shade(chosen)}
                {...chosen.map(|region| rsx! {
                    <div
                        class="absolute"
                        left={region.origin.x}
                        top={region.origin.y}
                        w={region.size.width}
                        h={region.size.height}
                        border={px(2.)}
                        border_color={theme::accent()}
                    />
                })}
                {pointer::see_out()}
            </div>
        }
    }
}

/// The dark over everything that is not chosen: four pieces around it,
/// because a rectangle cannot have a hole in it.
fn shade(chosen: Option<Bounds<Pixels>>) -> Vec<gpui::Div> {
    const DARK: f32 = 0.35;
    let Some(region) = chosen else {
        return vec![rsx! { <div class="absolute size-full" bg={theme::black(DARK)} /> }];
    };
    let (left, top) = (region.origin.x, region.origin.y);
    let (right, bottom) = (left + region.size.width, top + region.size.height);
    let none = px(0.);
    vec![
        rsx! { <div class="absolute" left={none} right={none} top={none} h={top} bg={theme::black(DARK)} /> },
        rsx! { <div class="absolute" left={none} right={none} bottom={none} top={bottom} bg={theme::black(DARK)} /> },
        rsx! { <div class="absolute" left={none} top={top} w={left} h={region.size.height} bg={theme::black(DARK)} /> },
        rsx! { <div class="absolute" right={none} top={top} left={right} h={region.size.height} bg={theme::black(DARK)} /> },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_makes_the_same_rectangle_whichever_way_it_is_pulled() {
        let corner = |x: f32, y: f32| point(px(x), px(y));
        let down_right = between(corner(100., 100.), corner(300., 250.));
        for from_to in [
            (corner(300., 250.), corner(100., 100.)),
            (corner(300., 100.), corner(100., 250.)),
            (corner(100., 250.), corner(300., 100.)),
        ] {
            assert_eq!(between(from_to.0, from_to.1), down_right);
        }
        assert_eq!(down_right.origin, corner(100., 100.));
        assert_eq!(down_right.size.width, px(200.));
        assert_eq!(down_right.size.height, px(150.));
    }

    #[test]
    fn a_rectangle_pulled_backwards_is_still_big_enough_to_mean_it() {
        let corner = |x: f32, y: f32| point(px(x), px(y));
        let pulled_back = between(corner(400., 400.), corner(100., 100.));
        assert!(pulled_back.size.width > px(A_SPECK) && pulled_back.size.height > px(A_SPECK));
    }
}
