//! The things a panel or a page is pressed, dragged and read through.
//!
//! One of each: one switch shape for a radio and a mode, one row for a
//! network and a paired device and an audio output, one bar for every
//! quantity. They were the popouts' alone until the settings wanted the same
//! ones, and a switch that looked different in the two would be two switches.

use gpui::{Div, FontWeight, Hsla, IntoElement, SharedString, Styled, div, prelude::*, px, relative, rgba};

use crate::ease::{Curve, Tween};
use crate::theme;
use crate::ui::glyph::glyph;
use crate::ui::rsx;

/// One shape for every quantity a popout shows: signal, charge, load, memory.
pub fn meter(percent: f64) -> impl IntoElement {
    meter_in(percent, theme::accent())
}

pub fn meter_in(percent: f64, fill: Hsla) -> impl IntoElement {
    let filled = (percent.clamp(0., 100.) / 100.) as f32;
    rsx! {
        <div class="flex-none h-[4px] rounded-full overflow-hidden" bg={theme::white(0.12)}>
            <div class="h-full rounded-full" w={relative(filled)} bg={fill} />
        </div>
    }
}

/// A small pill that is pressed: filled when it is on, or when it is the
/// thing to press.
pub fn chip(label: impl Into<SharedString>, lit: bool) -> Div {
    let (fill, ink) = if lit { (theme::accent_tint(0.18), theme::accent_ink()) } else { (theme::white(0.07), theme::text_dim()) };
    rsx! {
        <div
            class="flex flex-none items-center h-[24px] px-[10px] font-medium cursor-pointer"
            rounded={px(8.)}
            text_size={px(11.5)}
            bg={fill}
            text_color={ink}
            hover={move |style| if lit { style.bg(theme::accent_tint(0.24)) } else { style.bg(theme::white(0.12)).text_color(theme::text()) }}
        >
            {label.into()}
        </div>
    }
}

/// Match the active switch colour so the selection reads on every tint.
pub(super) fn segment(label: impl Into<SharedString>, selected: bool, live: bool) -> Div {
    rsx! {
        <div
            class="flex flex-none items-center justify-center h-[28px] px-[11px] font-medium"
            when={(live, |cell| cell.cursor_pointer())}
            rounded={px(7.)}
            text_size={px(12.)}
            text_color={if selected { theme::on_accent() } else { theme::text_dim() }}
            when={(selected, |cell| cell.bg(theme::accent()))}
            when={(live && !selected, |cell| cell.hover(|style| style.bg(theme::white(0.08)).text_color(theme::text())))}
        >
            {label.into()}
        </div>
    }
}

/// One switch shape, for the wifi radio and the bluetooth adapter. It says
/// what it is rather than showing a knob, because there is a word for both
/// of its states and the word is shorter.
pub fn toggle(on: bool) -> Div {
    chip(if on { "On" } else { "Off" }, on)
}

/// One thing in a list: a glyph, what it is called, and whatever goes at the
/// far end. The one in use is filled; the rest answer to the pointer.
pub fn entry(symbol: &'static str, label: impl Into<SharedString>, current: bool) -> Div {
    rsx! {
        <div
            class="flex flex-none items-center gap-[10px] min-h-[30px] px-[8px] cursor-pointer"
            rounded={px(9.)}
            text_size={px(12.5)}
            text_color={if current { theme::text() } else { theme::text_dim() }}
            when={(current, |entry| entry.bg(theme::accent_tint(0.13)))}
            when={(!current, |entry| entry.hover(|style| style.bg(theme::white(0.055)).text_color(theme::text())))}
        >
            {glyph(symbol, px(16.)).when(current, |icon| icon.text_color(theme::accent()))}
            <div class="flex-1 min-w-[0px] truncate">{label.into()}</div>
        </div>
    }
}

/// What goes at the far end of an entry when it is words: a strength, a state.
pub fn trailing(text: impl Into<SharedString>) -> Div {
    rsx! { <div class="flex-none" text_size={px(11.)} text_color={theme::text_faint()}>{text.into()}</div> }
}

/// A full-width action, for the one thing a panel does rather than shows.
pub fn wide(symbol: &'static str, label: impl Into<SharedString>) -> Div {
    rsx! {
        <div
            class="flex flex-none items-center justify-center gap-[8px] h-[30px] cursor-pointer"
            rounded={px(9.)}
            text_size={px(12.)}
            bg={theme::white(0.07)}
            text_color={theme::text_dim()}
            hover={|style| style.bg(theme::white(0.12)).text_color(theme::text())}
        >
            {glyph(symbol, px(16.))}
            {label.into()}
        </div>
    }
}

/// A destructive action inside a row: present, but never the thing the eye
/// lands on first.
pub fn ghost(symbol: &'static str) -> Div {
    rsx! {
        <div
            class="flex flex-none items-center justify-center size-[20px] rounded-full cursor-pointer"
            text_color={theme::text_faint()}
            hover={|style| style.bg(rgba(0xff8a802e)).text_color(theme::alert())}
        >
            {glyph(symbol, px(14.))}
        </div>
    }
}

/// A round button with a glyph in it.
pub fn round(symbol: &'static str, lit: bool) -> Div {
    rsx! {
        <div
            class="flex flex-none items-center justify-center size-[28px] rounded-full cursor-pointer"
            bg={if lit { theme::accent_tint(0.18) } else { theme::white(0.07) }}
            text_color={if lit { theme::accent() } else { theme::text_dim() }}
            hover={move |style| if lit { style.bg(theme::accent_tint(0.24)) } else { style.bg(theme::white(0.13)).text_color(theme::text()) }}
        >
            {glyph(symbol, px(16.))}
        </div>
    }
}

/// The one thing in a popout that is allowed to be loud, because it is the
/// one thing the machine is telling you rather than showing you.
pub fn warning(text: impl Into<SharedString>) -> impl IntoElement {
    rsx! {
        <div
            class="flex flex-none items-center gap-[9px] py-[9px] px-[11px]"
            rounded={px(10.)}
            bg={rgba(0xff8a8026)}
            shadow={theme::edge_in(rgba(0xff8a8040).into())}
            text_color={theme::alert()}
            text_size={px(12.)}
            line_height={px(16.2)}
        >
            {glyph("warning", px(17.))}
            <div class="min-w-[0px]">{text.into()}</div>
        </div>
    }
}

/// A shared shape for keyboard hints in Settings and the launcher.
pub fn key(name: &'static str) -> impl IntoElement {
    rsx! {
        <div
            class="flex flex-none items-center justify-center min-w-[20px] h-[20px] px-[5px]"
            rounded={px(5.)}
            bg={theme::white(0.075)}
            text_size={px(11.)}
            text_color={theme::text_dim()}
        >
            {name}
        </div>
    }
}

/// Each control lives under its row's element ID. GPUI discards that
/// element's state when the row disappears, including on page changes.
pub(super) fn transition(
    key: impl Into<gpui::ElementId>, target: f32, window: &mut gpui::Window, cx: &mut gpui::App,
) -> f32 {
    let state = window.use_keyed_state(key, cx, |_, _| std::cell::Cell::new(Tween::still(target)));
    let state = state.read(cx);
    let mut slide = state.get();
    if slide.resting_at(target) {
        return target;
    }
    if crate::ease::reduced() {
        state.set(Tween::still(target));
        return target;
    }
    if slide.target() != target {
        slide.go(target, std::time::Duration::from_millis(150), Curve::Settle);
        state.set(slide);
    }
    let (value, done) = slide.sample();
    if done {
        // Forget the timer once, so later repaints need no elapsed time.
        state.set(Tween::still(target));
    } else {
        window.request_animation_frame();
    }
    value
}

/// Keep both endpoints exact, particularly the translucent off state.
pub(super) fn mix(off: Hsla, on: Hsla, at: f32) -> Hsla {
    if at <= 0. { return off; }
    if at >= 1. { return on; }
    let (a, b) = (gpui::Rgba::from(off), gpui::Rgba::from(on));
    let lerp = |a: f32, b: f32| a + (b - a) * at;
    gpui::Rgba { r: lerp(a.r, b.r), g: lerp(a.g, b.g), b: lerp(a.b, b.b), a: lerp(a.a, b.a) }.into()
}

#[derive(gpui::IntoElement)]
struct Switch(bool);

pub fn switch(on: bool) -> impl IntoElement {
    Switch(on)
}

impl gpui::RenderOnce for Switch {
    fn render(self, window: &mut gpui::Window, cx: &mut gpui::App) -> impl IntoElement {
        let at = transition("switch-thumb", if self.0 { 1. } else { 0. }, window, cx);
        let checked = at >= 0.5;
        let accent = theme::accent();
        rsx! {
            <div
                class="relative flex-none w-[42px] h-[24px] rounded-full"
                bg={mix(theme::white(0.19), accent, at)}
            >
                <div
                    class="absolute flex items-center justify-center size-[18px] rounded-full"
                    top={px(3.)}
                    left={px(3. + 18. * at)}
                    bg={if checked { theme::on_accent() } else { theme::white(0.86) }}
                    text_color={if checked { accent } else { rgba(0x15171dff).into() }}
                >
                    {glyph(if checked { "check" } else { "close" }, px(13.))}
                </div>
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_colour_keeps_exact_endpoints_and_blends_alpha() {
        let (off, on) = (theme::white(0.2), theme::black(1.));
        assert_eq!(mix(off, on, 0.), off);
        assert_eq!(mix(off, on, 1.), on);
        let middle = mix(off, on, 0.5);
        assert!((middle.a - 0.6).abs() < 0.0001);
        assert!((middle.l - 0.5).abs() < 0.0001);
    }
}
