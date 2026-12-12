//! Sidebar, search results and breadcrumbs for the settings window.

use gpui::{
    App, Context, Focusable, FontWeight, IntoElement, MouseButton, Pixels, Styled, Window, div, point, prelude::*, px,
};

use super::{Commit, FRAME, Frame, HEAD, NextMatch, PreviousMatch};
use crate::theme;
use crate::ui::settings::{Page, ROOTS};
use crate::ui::{controls::ghost, glyph::glyph, rsx};

const GROUP_NAMES: [&str; ROOTS.len()] = ["Desktop", "Devices", "System"];
const ROOT_ROW: Pixels = px(40.);
const ROOT_GAP: Pixels = px(2.);
const GROUP_HEAD: Pixels = px(34.);
const GROUP_GAP: Pixels = px(6.);

/// How far down the side a page's row is, and nothing for a page that is
/// not there.
pub(super) fn root_offset(page: &Page) -> Option<f32> {
    let mut offset = 0.;
    for group in ROOTS {
        offset += f32::from(GROUP_HEAD);
        for root in *group {
            if root.page == *page {
                return Some(offset);
            }
            offset += f32::from(ROOT_ROW + ROOT_GAP);
        }
        // The gap after a group is in place of the one after a row, not as
        // well as it.
        offset += f32::from(GROUP_GAP - ROOT_GAP);
    }
    None
}

impl Frame {
    pub(super) fn reveal_root(&mut self, height: Pixels) {
        // Keep the destination in sight on short screens, including when
        // entered from search. Wheel scrolling is free between navigations.
        if self.found.is_none() && self.navigation_height != height {
            self.navigation_height = height;
            let viewport = height - FRAME * 2. - px(56. + 36. + 5. + 10.);
            let top = px(root_offset(&self.trail[0]).unwrap_or_default());
            let start = (-self.navigation.offset().y).min(top).max(top + ROOT_ROW - viewport);
            self.navigation.set_offset(point(px(0.), -start));
        }
    }

    pub(super) fn side(&self, width: Pixels, focused: bool, cx: &Context<Self>) -> impl IntoElement {
        let open = &self.trail[0];
        let pages = || rsx! {
            <div class="relative flex flex-col flex-none" gap={GROUP_GAP}>
                <div
                    class="absolute flex items-center w-full"
                    top={px(self.marker.value())}
                    h={ROOT_ROW}
                    rounded={px(10.)}
                    bg={theme::highlight()}
                >
                    <div class="w-[3px] h-[18px] rounded-full" bg={theme::accent()} />
                </div>
                {for (group, title) in ROOTS.iter().zip(GROUP_NAMES) {
                    <div class="flex flex-col flex-none">
                        <div
                            class="flex items-center pl-[11px] pt-[5px] font-medium"
                            h={GROUP_HEAD}
                            text_size={px(12.)}
                            text_color={theme::text_faint()}
                        >{title}</div>
                        <div class="flex flex-col" gap={ROOT_GAP}>
                            {for root in group.iter() {
                                <div
                                    id={root.word}
                                    class="relative flex flex-none items-center gap-[11px] px-[12px] cursor-pointer"
                                    h={ROOT_ROW}
                                    rounded={px(10.)}
                                    text_size={px(14.)}
                                    text_color={if root.page == *open { theme::text() } else { theme::white(0.82) }}
                                    when={(root.page == *open, |row| row.font_weight(FontWeight::MEDIUM))}
                                    when={(root.page != *open, |row| row.hover(|style| style.bg(theme::white(0.065)).text_color(theme::text())))}
                                    onClick={cx.listener(|frame, _, window, cx| frame.show(root.page.clone(), window, cx))}
                                >
                                    {glyph(root.glyph, px(19.)).text_color(if root.page == *open { theme::accent_ink() } else { theme::text_dim() })}
                                    <div class="min-w-[0px] truncate">{root.page.title()}</div>
                                </div>
                            }}
                        </div>
                    </div>
                }}
            </div>
        };

        rsx! {
            <div
                class="flex flex-col flex-none px-[16px] pb-[16px]"
                w={width + FRAME}
                pt={FRAME}
                rounded_tl={px(24.)}
                rounded_bl={px(24.)}
                bg={theme::sidebar()}
            >
                <div
                    class="flex flex-none items-center h-[56px] gap-[10px] px-[8px]"
                    text_size={px(20.)}
                    font_weight={FontWeight::SEMIBOLD}
                    onMouseDown={(MouseButton::Left, |_, window: &mut Window, _: &mut App| window.start_window_move())}
                >
                    {glyph("tune", px(22.)).text_color(theme::accent_ink())}
                    {"Settings"}
                </div>
                <div
                    id="search-settings"
                    key_context="SettingsSearch"
                    class="flex flex-none items-center w-full h-[36px] gap-[8px] px-[10px] mb-[5px]"
                    rounded={px(10.)}
                    bg={theme::black(0.16)}
                    shadow={if focused { theme::edge_in(theme::accent_ink()) } else { theme::edge(0.15) }}
                    text_size={px(13.5)}
                    onMouseDown={(MouseButton::Left, cx.listener(|frame, _, window, cx| window.focus(&frame.search.focus_handle(cx), cx)))}
                    on_action={cx.listener(|frame, _: &NextMatch, _, cx| frame.move_match(1, cx))}
                    on_action={cx.listener(|frame, _: &PreviousMatch, _, cx| frame.move_match(-1, cx))}
                    on_action={cx.listener(|frame, _: &Commit, window, cx| frame.open_match(frame.selected, window, cx))}
                >
                    {glyph("search", px(18.)).text_color(if focused { theme::accent() } else { theme::text_dim() })}
                    {self.search.clone()}
                    {...(!focused && self.found.is_none()).then(|| rsx! {
                        <div class="flex-none">{crate::ui::controls::key("Ctrl+F")}</div>
                    })}
                    {...self.found.is_some().then(|| rsx! {
                        <div
                            id="clear-settings-search"
                            base={ghost("close")}
                            onClick={cx.listener(|frame, _, _, cx| frame.search.update(cx, |field, cx| field.set_text("", cx)))}
                        />
                    })}
                </div>
                {match self.found.as_ref() {
                    None => rsx! {
                        <div id="side" class="flex flex-col flex-1 min-h-[0px] overflow-y-scroll" track_scroll={&self.navigation}>
                            {pages()}
                        </div>
                    }.into_any_element(),
                    Some(found) if found.is_empty() => rsx! {
                        <div class="flex items-center gap-[8px] px-[10px] pt-[20px]" text_size={px(13.)} text_color={theme::text_dim()}>
                            {glyph("search_off", px(18.))}{"No settings found"}
                        </div>
                    }.into_any_element(),
                    Some(found) => rsx! {
                        <div
                            id="settings-results"
                            class="flex flex-col flex-1 min-h-[0px] overflow-y-scroll"
                            gap={ROOT_GAP}
                            track_scroll={&self.results}
                        >
                            {for (index, hit) in found.iter().enumerate() {
                                <div
                                    id={("found", index)}
                                    class="flex flex-none items-center gap-[9px] px-[10px] py-[9px] cursor-pointer"
                                    min_h={ROOT_ROW}
                                    rounded={px(12.)}
                                    text_color={theme::text()}
                                    when={(index == self.selected, |result| result.bg(theme::highlight()))}
                                    hover={|style| style.bg(theme::white(0.10))}
                                    onClick={cx.listener(move |frame, _, window, cx| frame.open_match(index, window, cx))}
                                >
                                    {glyph(hit.glyph.unwrap_or("tune"), px(18.)).text_color(theme::accent_ink())}
                                    <div class="flex flex-col flex-1 gap-[3px] min-w-[0px]">
                                        <div class="truncate" text_size={px(13.5)}>{hit.label.clone()}</div>
                                        {...(!hit.place.is_empty()).then(|| rsx! {
                                            <div class="truncate" text_size={px(11.5)} text_color={theme::text_dim()}>{hit.place.clone()}</div>
                                        })}
                                    </div>
                                    {...(index == self.selected).then(|| glyph("keyboard_return", px(16.)).text_color(theme::accent_ink()))}
                                </div>
                            }}
                        </div>
                    }.into_any_element(),
                }}
            </div>
        }
    }

    /// Where this is, as the way here: every page on the way is a way back.
    pub(super) fn head(&self, left: Pixels, cx: &Context<Self>) -> impl IntoElement {
        let last = self.trail.len() - 1;
        rsx! {
            <div
                class="flex flex-none items-center gap-[8px] pr-[18px]"
                pl={left}
                h={HEAD}
                // The window has no title bar, so the top of it is one.
                onMouseDown={(MouseButton::Left, |_, window: &mut Window, _: &mut App| window.start_window_move())}
            >
                {...(last > 0).then(|| rsx! {
                    <div
                        id="back-page"
                        class="flex flex-none items-center justify-center size-[32px] rounded-full cursor-pointer"
                        bg={theme::glass_tile()}
                        hover={|style| style.bg(theme::white(0.15))}
                        onMouseDown={(MouseButton::Left, |_, _: &mut Window, cx: &mut App| cx.stop_propagation())}
                        onClick={cx.listener(|frame, _, window, cx| frame.back(window, cx))}
                    >
                        {glyph("arrow_back", px(18.))}
                    </div>
                })}
                {for (depth, page) in self.trail.iter().enumerate() {
                    <div class="flex items-center gap-[8px] min-w-[0px]" key={depth}>
                        {...(depth > 0).then(|| glyph("chevron_right", px(18.)).text_color(theme::text_faint()))}
                        <div
                            id={("crumb", depth)}
                            class="min-w-[0px] truncate"
                            text_size={px(if depth == last { 23. } else { 13. })}
                            font_weight={if depth == last { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM }}
                            text_color={if depth == last { theme::text() } else { theme::text_dim() }}
                            when={(depth != last, |crumb| crumb.cursor_pointer().hover(|style| style.text_color(theme::text())))}
                            // A press here is a way back, not the start of a
                            // drag: it goes no further up.
                            onMouseDown={(MouseButton::Left, |_, _: &mut Window, cx: &mut App| cx.stop_propagation())}
                            onClick={cx.listener(move |frame, _, window, cx| frame.back_to(depth, window, cx))}
                        >
                            {page.title()}
                        </div>
                    </div>
                }}
                <div class="flex-1" />
                <div
                    base={ghost("close")}
                    id="close"
                    class="size-[32px]"
                    onMouseDown={(MouseButton::Left, |_, _: &mut Window, cx: &mut App| cx.stop_propagation())}
                    onClick={|_, window, _| window.remove_window()}
                />
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_marker_accounts_for_all_group_headings_and_gaps() {
        assert_eq!(root_offset(&Page::Look), Some(34.));
        assert_eq!(root_offset(&Page::Network), Some(198.));
        assert_eq!(root_offset(&Page::About), Some(572.));
    }
}
