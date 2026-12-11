//! Shared spacing, hover feedback and status colours for the bar.

use gpui::{Div, FontWeight, Hsla, IntoElement, SharedString, StyleRefinement, Styled, div, prelude::*, px};

use crate::theme;
use crate::ui::rsx;

/// What a pill is saying by its colour, when it is saying anything.
#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Plain,
    /// Something is switched on: a mode armed, the microphone muted.
    Lit,
    /// Nothing is answering, so it is drawn as unavailable rather than
    /// hidden: a slot that disappears is a slot you stop checking.
    Dim,
    Warn,
    Alert,
}

impl Tone {
    pub fn colour(self) -> Hsla {
        match self {
            Tone::Plain => theme::text_dim(),
            Tone::Lit => theme::accent(),
            Tone::Dim => theme::text_faint(),
            Tone::Warn => theme::warn(),
            Tone::Alert => theme::alert(),
        }
    }
}

/// Keep status colours visible on hover.
fn hovered(tone: Tone) -> impl Fn(StyleRefinement) -> StyleRefinement {
    move |style| {
        let style = style.bg(theme::glass_tile());
        if tone == Tone::Plain { style.text_color(theme::text()) } else { style }
    }
}

/// A pill on its own in the row.
pub fn pill(tone: Tone) -> Div {
    rsx! {
        <div
            class="relative flex flex-none items-center gap-[7px] h-[26px] px-[9px]"
            rounded={theme::PILL_RADIUS}
            text_size={px(12.)}
            text_color={tone.colour()}
            hover={hovered(tone)}
        />
    }
}

/// A compact control inside a group.
pub fn slot(tone: Tone) -> Div {
    rsx! { <div base={pill(tone)} class="h-[22px] px-[7px]" rounded={px(6.)} /> }
}

/// Group controls with space, keeping the bar visible between them.
pub fn section() -> Div {
    rsx! { <div class="flex flex-none items-center gap-[2px] h-[26px] px-[4px]" /> }
}

/// A count on the corner of a pill, where it cannot be missed and only while
/// there is one.
pub fn badge(count: impl Into<SharedString>) -> impl IntoElement {
    rsx! {
        <div
            class="absolute flex items-center justify-center min-w-[14px] h-[14px] px-[3px] rounded-full font-semibold"
            top={px(-1.)}
            right={px(-1.)}
            bg={theme::accent()}
            text_color={theme::on_accent()}
            text_size={px(9.5)}
            line_height={px(14.)}
        >
            {count.into()}
        </div>
    }
}
