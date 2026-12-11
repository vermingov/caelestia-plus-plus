//! The things a panel or a page is pressed, dragged and read through.
//!
//! One of each: one switch shape for a radio and a mode, one row for a
//! network and a paired device and an audio output, one bar for every
//! quantity. They were the popouts' alone until the settings wanted the same
//! ones, and a switch that looked different in the two would be two switches.

use gpui::{
    Background, Div, FontWeight, Hsla, IntoElement, SharedString, Styled, div, glass_background,
    prelude::*, px, relative, rgba,
};

use crate::theme;
use crate::ui::glyph::glyph;
use crate::ui::rsx;

/// Shared by switch and slider thumbs. The tint of the track shows through
/// the lower edge of the lens.
pub(super) fn thumb() -> Background {
    glass_background(theme::white(0.72), rgba(0xe4f0ff52).into(), 1.)
}

/// Leave the centre of a selection clear enough to see the surface below.
/// The glass shader supplies its rim, including on hover.
fn selection(hovered: bool) -> Background {
    let light = if hovered { 0.41 } else { 0.32 };
    glass_background(theme::accent_tint(light), theme::white(light * 0.34), 1.)
}

fn button_face(lit: bool, hovered: bool) -> Background {
    if lit {
        selection(hovered)
    } else if hovered {
        glass_background(theme::white(0.20), theme::white(0.09), 0.86)
    } else {
        theme::glass_tile()
    }
}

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
    rsx! {
        <div
            class="flex flex-none items-center h-[24px] px-[10px] rounded-full font-medium cursor-pointer"
            text_size={px(11.5)}
            bg={button_face(lit, false)}
            text_color={if lit { theme::text() } else { theme::text_dim() }}
            hover={move |style| style.bg(button_face(lit, true)).text_color(theme::text())}
        >
            {label.into()}
        </div>
    }
}

/// A choice in a shared recessed track. Only the selection is raised.
pub(super) fn segment(label: impl Into<SharedString>, selected: bool, live: bool) -> Div {
    rsx! {
        <div
            class="flex flex-none items-center justify-center h-[28px] px-[11px] rounded-full font-medium"
            when={(live, |cell| cell.cursor_pointer())}
            text_size={px(12.)}
            text_color={if selected { theme::text() } else { theme::text_dim() }}
            when={(selected, |cell| cell.bg(selection(false)).shadow(theme::thumb_shadow()))}
            when={(live && selected, |cell| cell.hover(|style| style.bg(selection(true))))}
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
            rounded={px(10.)}
            text_size={px(13.)}
            text_color={if current { theme::text() } else { theme::text_dim() }}
            when={(current, |entry| entry.bg(theme::highlight()))}
            when={(!current, |entry| entry.hover(|style| style.bg(theme::white(0.055)).text_color(theme::text())))}
        >
            {glyph(symbol, px(16.)).when(current, |icon| icon.text_color(theme::accent()))}
            <div class="flex-1 min-w-[0px] truncate">{label.into()}</div>
        </div>
    }
}

/// What goes at the far end of an entry when it is words: a strength, a state.
pub fn trailing(text: impl Into<SharedString>) -> Div {
    rsx! { <div class="flex-none" text_size={px(11.5)} text_color={theme::text_faint()}>{text.into()}</div> }
}

/// A full-width action, for the one thing a panel does rather than shows.
pub fn wide(symbol: &'static str, label: impl Into<SharedString>) -> Div {
    rsx! {
        <div
            class="flex flex-none items-center justify-center gap-[8px] h-[30px] rounded-full cursor-pointer"
            text_size={px(12.5)}
            bg={theme::glass_tile()}
            text_color={theme::text_dim()}
            hover={|style| style.bg(button_face(false, true)).text_color(theme::text())}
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
            bg={button_face(lit, false)}
            text_color={if lit { theme::text() } else { theme::text_dim() }}
            hover={move |style| style.bg(button_face(lit, true)).text_color(theme::text())}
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

/// A short glass lens slides to the active end of the coloured track.
/// Keep the check and cross so the state is readable without colour.
pub fn switch(on: bool) -> impl IntoElement {
    let track = if on {
        glass_background(theme::accent_tint(0.87), theme::accent_tint(0.57), 0.88)
    } else {
        glass_background(theme::white(0.13), theme::white(0.04), 0.66)
    };
    rsx! {
        <div class="relative flex-none w-[52px] h-[28px] rounded-full" bg={track}>
            <div
                class="absolute flex items-center justify-center w-[30px] h-[24px] rounded-full"
                top={px(2.)}
                left={px(if on { 20. } else { 2. })}
                bg={thumb()}
                shadow={theme::thumb_shadow()}
                text_color={theme::black(if on { 0.84 } else { 0.70 })}
            >
                {glyph(if on { "check" } else { "close" }, px(14.))}
            </div>
        </div>
    }
}
