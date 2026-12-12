//! The two changing captions in the strip. Keep only the text and glyphs
//! the bar shows. Hover panels independently follow the full feeds.

use cae_core::{hypr, media};
use gpui::{
    AnyElement, App, IntoElement, MouseButton, ScrollWheelEvent, SharedString, Styled, Window,
    div, prelude::*, px,
};

use super::pieces::{Tone, pill};
use crate::ui::glyph::glyph;
use crate::ui::popout::{Hover, Kind};
use crate::ui::rsx;
use crate::{actions, theme};

fn set_text(current: &mut SharedString, next: &str) -> bool {
    if current.as_str() == next {
        return false;
    }
    *current = next.into();
    true
}

#[derive(Default)]
pub(super) struct WindowTitle {
    name: SharedString,
    title: SharedString,
}

impl WindowTitle {
    pub fn update(&mut self, active: &hypr::Active) -> bool {
        let name = if active.class.is_empty() { "Desktop" } else { active.class.as_str() };
        let title = if active.title == active.class { "" } else { active.title.as_str() };
        let renamed = set_text(&mut self.name, name);
        set_text(&mut self.title, title) || renamed
    }
}

#[derive(Default)]
pub(super) struct Track {
    label: SharedString,
    playing: bool,
}

impl Track {
    pub fn update(&mut self, now: Option<&media::NowPlaying>) -> bool {
        let label = now.map_or("", media::NowPlaying::display_title);
        let playing = !label.is_empty() && now.is_some_and(|p| p.playing);
        let changed = self.playing != playing;
        self.playing = playing;
        set_text(&mut self.label, label) || changed
    }
}

pub(super) fn active_window(active: &WindowTitle, hover: &Hover) -> AnyElement {
    let window = rsx! {
        <div
            id="active-window"
            class="flex flex-shrink-1 items-baseline gap-[8px] min-w-[0px] h-[26px] px-[4px]"
            rounded={theme::PILL_RADIUS}
            text_size={px(12.)}
            hover={|style| style.bg(theme::white(0.08))}
        >
            <div class="flex-none" text_color={theme::text()}>{active.name.clone()}</div>
            {...(!active.title.is_empty()).then(|| rsx! {
                <div
                    class="min-w-[0px] flex-shrink-1 truncate"
                    text_size={px(11.5)}
                    text_color={theme::text_dim()}
                >
                    {active.title.clone()}
                </div>
            })}
        </div>
    };
    hover.opens(Kind::Active, window).into_any_element()
}

pub(super) fn now_playing(playing: &Track, hover: &Hover) -> Option<AnyElement> {
    if playing.label.is_empty() {
        return None;
    }
    let pill = rsx! {
        <div
            base={pill(Tone::Plain)}
            id="media"
            class="flex-shrink-1 min-w-[0px] max-w-[260px] gap-[8px]"
            onClick={|_, _, cx| actions::media(cx, "PlayPause")}
            onMouseDown={(MouseButton::Middle, |_, _, cx| actions::media(cx, "Next"))}
            onScrollWheel={|event: &ScrollWheelEvent, window: &mut Window, cx: &mut App| {
                let down = event.delta.pixel_delta(window.line_height()).y < px(0.);
                actions::media(cx, if down { "Next" } else { "Previous" });
                cx.stop_propagation();
            }}
        >
            {glyph(if playing.playing { "graphic_eq" } else { "pause" }, px(16.))
                .text_color(if playing.playing { theme::accent() } else { theme::text_dim() })}
            <div class="min-w-[0px] truncate">{playing.label.clone()}</div>
        </div>
    };
    Some(hover.opens(Kind::Media, pill).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_only_displays_a_distinct_title() {
        let mut label = WindowTitle::default();
        let mut active = hypr::Active::default();
        assert!(label.update(&active));
        assert_eq!(label.name.as_str(), "Desktop");
        active.class = "Editor".into();
        assert!(label.update(&active));
        active.title = "Editor".into();
        assert!(!label.update(&active));
        assert!(label.title.is_empty());
        active.title = "README".into();
        assert!(label.update(&active));
        assert_eq!(label.title.as_str(), "README");
        active.class = "README".into();
        assert!(label.update(&active));
        assert!(label.title.is_empty());
    }

    #[test]
    fn metadata_only_changes_leave_the_bar_alone() {
        let mut label = Track::default();
        let mut now = media::NowPlaying { playing: true, ..Default::default() };
        assert!(!label.update(Some(&now)));
        now.identity = "Player".into();
        assert!(label.update(Some(&now)));
        assert_eq!(label.label.as_str(), "Player");
        now.title = "Song".into();
        assert!(label.update(Some(&now)));
        assert_eq!(label.label.as_str(), "Song");
        now.identity = "Other player".into();
        now.artist = "Performer".into();
        now.bus = "new".into();
        now.can_go_next = true;
        for i in 1..=100 {
            now.length = i;
            now.art = format!("art-{i}");
            assert!(!label.update(Some(&now)));
        }
        now.playing = false;
        assert!(label.update(Some(&now)));
        assert!(!label.playing);
        now.title.clear();
        assert!(label.update(Some(&now)));
        assert_eq!(label.label.as_str(), "Other player");
        assert!(label.update(None));
        assert!(!label.update(None));
    }
}
