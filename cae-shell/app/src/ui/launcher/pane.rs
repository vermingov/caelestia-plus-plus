//! The pane: the field, what it found, and which of those is chosen.

use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use cae_core::launcher as backend;
use gpui::{
    App, AppContext, Context, Entity, Focusable, FontWeight, IntoElement, KeyBinding,
    MouseButton, Pixels,
    Render, ScrollHandle, SharedString, Size, Styled, Task, WeakEntity, Window, actions, div, prelude::*, px,
};

use super::rows::{self, ROW};
use super::{Index, Launchers};
use crate::ui::field::{self, Field, FieldEvent};
use crate::ui::glyph::glyph;
use crate::ui::pictures::Pictures;
use crate::ui::{controls::key, pointer, rsx};
use crate::ease::{Curve, Tween};
use crate::theme;

actions!(launcher, [Dismiss, Next, Previous, Run, RunElsewhere, Complete]);

/// What the keys do while the launcher is open. Once, at startup.
pub fn bind_keys(cx: &mut App) {
    const CONTEXT: Option<&str> = Some("Launcher");
    cx.bind_keys([
        KeyBinding::new("escape", Dismiss, CONTEXT),
        KeyBinding::new("down", Next, CONTEXT),
        KeyBinding::new("up", Previous, CONTEXT),
        // The vim keys the old launcher answered to, so that muscle memory
        // carries over.
        KeyBinding::new("ctrl-j", Next, CONTEXT),
        KeyBinding::new("ctrl-n", Next, CONTEXT),
        KeyBinding::new("ctrl-k", Previous, CONTEXT),
        KeyBinding::new("ctrl-p", Previous, CONTEXT),
        KeyBinding::new("enter", Run, CONTEXT),
        KeyBinding::new("ctrl-enter", RunElsewhere, CONTEXT),
        KeyBinding::new("tab", Complete, CONTEXT),
    ]);
}

// The pane's parts are fixed heights, so that how tall it should be is
// arithmetic rather than something measured a frame late.
const SEARCH: Pixels = px(62.);
const RULE: Pixels = px(1.);
const SECTION: Pixels = px(36.);
const LIST_FOOT: Pixels = px(6.);
const EMPTY: Pixels = px(106.);
const FOOTER: Pixels = px(40.);
const PAD: Pixels = px(20.);
const TILE_GAP: Pixels = px(10.);

const RESIZE: Duration = Duration::from_millis(190);
const TRAVEL: Duration = Duration::from_millis(120);
/// The calculator is another program, so it waits for a pause in the typing
/// rather than being started once a character.
const CALCULATOR_PAUSE: Duration = Duration::from_millis(90);

pub struct Pane {
    index: Index,
    launchers: WeakEntity<Launchers>,
    field: Entity<Field>,
    found: backend::Results,
    /// The query `found` is the answer to, which is not always the one in the
    /// field: the calculator may still be on its way back.
    answered: String,
    selected: usize,
    /// The selection, as one pane that travels rather than a fill that swaps
    /// between rows: a highlight that moves reads as one thing sliding, where
    /// a background changing rows reads as two rows blinking.
    highlight: Tween,
    height: Tween,
    list: ScrollHandle,
    calculating: Option<Task<()>>,
    /// Nothing has been drawn yet, so whatever comes first arrives rather
    /// than resizes.
    arriving: bool,
    /// Keyboard navigation can jump across the whole list. Pointer motion
    /// leaves the scroll position alone.
    reveal: bool,
    wallpapers: Pictures,
    previews: Option<Range<usize>>,
    loading_preview: bool,
    pictures_changed: bool,
}

impl Pane {
    pub fn new(
        index: Index,
        launchers: WeakEntity<Launchers>,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        let field = cx.new(|cx| Field::new("Search for apps and commands…", cx));
        cx.subscribe(&field, |pane: &mut Pane, _, _: &FieldEvent, cx| pane.search(cx)).detach();
        window.focus(&field.focus_handle(cx), cx);

        let mut pane = Pane {
            index,
            launchers,
            field,
            found: empty(),
            answered: String::new(),
            selected: 0,
            highlight: Tween::still(0.),
            height: Tween::still(0.),
            list: ScrollHandle::new(),
            calculating: None,
            arriving: true,
            reveal: false,
            wallpapers: Pictures::new(cx),
            previews: None,
            loading_preview: false,
            pictures_changed: false,
        };
        if query.is_empty() { pane.search(cx) } else { pane.fill(query, cx) }
        pane
    }

    /// Puts text in the field as though it had been typed: a mode a keybind
    /// asked for, a completion, somewhere an action leads.
    pub fn fill(&mut self, text: String, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| field.set_text(text, cx));
    }

    fn query(&self, cx: &App) -> String {
        self.field.read(cx).text().to_string()
    }

    /// Ranks again, on every keystroke and at once: ranking is microseconds,
    /// and a launcher that lags the keyboard is the one thing it may not do.
    fn search(&mut self, cx: &mut Context<Self>) {
        let asked = self.query(cx);
        if !asked.contains("calc ") {
            self.calculating = None;
            let found = self.index.lock().map(|index| index.search_without_previews(&asked)).unwrap_or_else(|_| empty());
            return self.show(asked, found, cx);
        }

        let index = self.index.clone();
        self.calculating = Some(cx.spawn(async move |pane, cx| {
            cx.background_executor().timer(CALCULATOR_PAUSE).await;
            let (query, searching) = (asked.clone(), index.clone());
            let found = cx
                .background_spawn(async move { searching.lock().map(|index| index.search_without_previews(&query)).ok() })
                .await;
            let _ = pane.update(cx, |pane, cx| {
                // A slower answer to an earlier question is no answer.
                if let Some(found) = found.filter(|_| pane.query(cx) == asked) {
                    pane.show(asked, found, cx);
                }
            });
        }));
    }

    fn show(&mut self, asked: String, found: backend::Results, cx: &mut Context<Self>) {
        self.found = found;
        self.answered = asked;
        // A new list is read from the top. The old place means nothing in
        // it: every keystroke re-ranks, row three is a different thing now,
        // and the best match is the first.
        self.selected = 0;
        self.reveal = false;
        self.previews = None;
        self.highlight.jump(0.);
        self.list.set_offset(gpui::point(px(0.), px(0.)));

        let strip = self.found.mode == "wallpapers";
        self.field.update(cx, |field, _| field.arrows_navigate = strip);
        cx.notify();
    }

    /// Resolve only the previews near the viewport. One decode at a time
    /// keeps peak memory bounded on a folder of high-resolution pictures.
    fn show_previews(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.previews.as_ref() != Some(&range) {
            self.previews = Some(range.clone());
            self.pictures_changed = true;
        }
        // Scrolling can replace the visible range while image::open runs.
        // Let that decode finish before picking another from the latest range.
        if !self.loading_preview
            && let Some(i) = range.clone().find(|&i| self.found.entries[i].preview.is_empty())
        {
            self.loading_preview = true;
            let path = self.found.entries[i].id.clone();
            cx.spawn(async move |pane, cx| {
                let (path, preview) = cx
                    .background_spawn(async move {
                        let preview = cae_core::thumbs::thumbnail(std::path::Path::new(&path))
                            .map(|small| small.to_string_lossy().into_owned())
                            .unwrap_or_else(|| backend::wallpapers::preview_for(&path));
                        (path, preview)
                    })
                    .await;
                let _ = pane.update(cx, |pane, cx| {
                    pane.loading_preview = false;
                    if pane.found.mode == "wallpapers"
                        && let Some(entry) = pane.found.entries.iter_mut().find(|entry| entry.id == path)
                    {
                        entry.preview = preview;
                        pane.pictures_changed = true;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        if std::mem::take(&mut self.pictures_changed) {
            let paths = self.found.entries[range].iter().filter(|e| !e.preview.is_empty()).map(|e| PathBuf::from(&e.preview));
            self.wallpapers.keep_only(paths, window, cx);
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.found.entries.len() as isize;
        if count > 0 {
            // Wraps, so holding a key walks the whole list and comes round.
            self.select((self.selected as isize + by).rem_euclid(count) as usize, cx);
            self.reveal = true;
        }
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index != self.selected && index < self.found.entries.len() {
            self.selected = index;
            self.highlight.go(index as f32, TRAVEL, Curve::Settle);
            cx.notify();
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_window();
        let _ = self.launchers.update(cx, |launchers, _| launchers.gone());
    }

    /// What Enter does to the chosen row.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Enter can outrun the search it follows. Typed quickly, it arrives
        // while the list is still the answer to an earlier keystroke, and the
        // top of that list is not what was asked for.
        let query = self.query(cx);
        if self.answered != query {
            let found = self.index.lock().map(|index| index.search_without_previews(&query)).unwrap_or_else(|_| empty());
            self.show(query.clone(), found, cx);
        }
        let Some(id) = self.found.entries.get(self.selected).map(|entry| entry.id.clone()) else { return };

        // Off this thread: most of what a row does is start a program, but a
        // scheme or a wallpaper is another program run to its end.
        let index = self.index.clone();
        cx.spawn_in(window, async move |pane, cx| {
            let next = cx
                .background_spawn(async move { index.lock().map(|mut index| index.activate(&query, &id)).unwrap_or_default() })
                .await;
            let _ = pane.update_in(cx, |pane, window, cx| {
                // Empty is done. Anything else is where the row leads: an
                // action that completes, a sum with nothing to copy yet.
                if next.is_empty() { pane.close(window, cx) } else { pane.fill(next, cx) }
            });
        })
        .detach();
    }

    /// A sum opened in a real calculator, which is the one thing a one-line
    /// answer cannot do. Anywhere else it is Enter.
    fn run_elsewhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.found.mode != "calc" {
            return self.run(window, cx);
        }
        let sum = self.found.entries.get(self.selected).map(|entry| entry.comment.clone()).unwrap_or_default();
        if self.index.lock().is_ok_and(|index| index.open_in_calculator(&sum)) {
            self.close(window, cx);
        }
    }

    /// What Tab would put in the field: the chosen row rather than running
    /// it, which is how to say "this one, but let me keep typing".
    fn completion(&self, cx: &App) -> Option<String> {
        let entry = self.found.entries.get(self.selected).filter(|_| self.found.mode != "calc")?;
        let completion = if entry.completion.is_empty() { &entry.name } else { &entry.completion };
        (!completion.is_empty() && *completion != self.query(cx)).then(|| completion.clone())
    }

    /// How tall the pane should be for what it is showing.
    fn fitted(&self, screen: Size<Pixels>) -> Pixels {
        let body = if self.found.entries.is_empty() {
            EMPTY
        } else if self.found.mode == "wallpapers" {
            SECTION + px(16.) + rows::tile_height(tile_width(screen))
        } else {
            SECTION + self.list_height(screen) + LIST_FOOT
        };
        SEARCH + RULE + body + RULE + FOOTER
    }

    /// As many rows as the config allows, or as many as fit the screen,
    /// whichever is fewer. After that it scrolls.
    fn list_height(&self, screen: Size<Pixels>) -> Pixels {
        let rows = self.found.entries.len().min(self.found.max_shown) as f32;
        (ROW * rows).min(screen.height * 0.44)
    }
}

fn empty() -> backend::Results {
    backend::Results {
        mode: "apps".into(),
        max_shown: 8,
        label: "Applications".into(),
        action: "Open".into(),
        entries: Vec::new(),
    }
}

// Sized from the output rather than fixed. The short side rather than the
// width is what keeps the proportions on an ultrawide, where a share of the
// width would stretch the pane into a letterbox; the share of the width is
// only a guard for an output that is genuinely narrow.

fn pane_width(screen: Size<Pixels>, wide: bool) -> Pixels {
    let short = screen.width.min(screen.height);
    if wide { (short * 0.96).min(screen.width * 0.94) } else { (short * 0.70).min(px(700.)).min(screen.width * 0.92) }
}

/// A fifth of the way down, wherever the eye already is.
fn pane_top(screen: Size<Pixels>) -> Pixels {
    (screen.height * 0.2).clamp(px(56.), px(280.))
}

/// Tiles scale with the pane, so the strip shows about five of them whatever
/// the output is.
fn tile_width(screen: Size<Pixels>) -> Pixels {
    (screen.width.min(screen.height) * 0.18).clamp(px(150.), px(260.))
}

/// Fixed-height rows and fixed-width previews share the same scrolling
/// calculation. Keep one item on either side ready for the next frame.
fn visible_items(count: usize, stride: Pixels, viewport: Pixels, offset: Pixels, reveal: Option<usize>) -> (Pixels, Range<usize>) {
    let mut start = -offset;
    if let Some(index) = reveal {
        let item = stride * index as f32;
        start = start.min(item).max(item + stride - viewport);
    }
    start = start.min(stride * count as f32 - viewport).max(px(0.));
    let first = ((start / stride).floor() as usize).saturating_sub(1);
    let end = (((start + viewport) / stride).ceil() as usize + 1).min(count);
    (-start, first..end)
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let screen = window.viewport_size();
        let strip = self.found.mode == "wallpapers";
        let count = self.found.entries.len();

        // The pane's height is what moves, not the window's: a list that
        // grows by a row is a repaint, where a surface that grows by a row is
        // a round trip to the compositor and a frame at the wrong size.
        let fitted = f32::from(self.fitted(screen));
        if std::mem::take(&mut self.arriving) {
            self.height.jump(fitted);
        } else if fitted != self.height.target() {
            self.height.go(fitted, RESIZE, Curve::Settle);
        }
        if !(self.height.done() && self.highlight.done()) {
            window.request_animation_frame();
        }
        let (height, highlight) = (self.height.value(), self.highlight.value());

        let tally = if count == 1 { "1 result".to_string() } else { format!("{count} results") };
        let calculated = self.found.mode == "calc"
            && self.found.entries.get(self.selected).is_some_and(|entry| !entry.id.is_empty());

        let offset = self.list.offset();
        let width = tile_width(screen);
        let stride = width + TILE_GAP;
        let (step, viewport, at) = if strip {
            (stride, pane_width(screen, true) - px(24.) + TILE_GAP, offset.x)
        } else {
            (ROW, self.list_height(screen), offset.y)
        };
        let reveal = std::mem::take(&mut self.reveal).then_some(self.selected);
        let (scroll, visible) = visible_items(count, step, viewport.max(px(1.)), at, reveal);
        if scroll != at {
            self.list.set_offset(if strip { gpui::point(scroll, px(0.)) } else { gpui::point(px(0.), scroll) });
        }

        self.show_previews(if strip { visible.clone() } else { 0..0 }, window, cx);

        let results = if count == 0 {
            rsx! {
                <div class="flex flex-col flex-none items-center justify-center gap-[4px]" h={EMPTY}>
                    <div class="font-medium" text_size={px(14.)} text_color={theme::text_dim()}>{"No results"}</div>
                    <div text_size={px(12.)} text_color={theme::text_faint()}>{"Try a different search"}</div>
                </div>
            }
            .into_any_element()
        } else if strip {
            rsx! {
                // A box of its own for the cache: a box with an id cannot carry one.
                <div class="flex flex-col flex-none" image_cache={self.wallpapers.cache()}>
                    <div
                        id="wallpapers"
                        class="flex flex-none mx-[12px] pt-[4px] pb-[12px] overflow-x-scroll"
                        track_scroll={&self.list}
                    >
                        <div
                            class="flex flex-none"
                            w={stride * count as f32 - TILE_GAP}
                            pl={stride * visible.start as f32}
                            gap={TILE_GAP}
                        >
                            {for index in visible.clone() {
                                <div
                                    base={rows::tile(&self.found.entries[index], width, index == self.selected)}
                                    id={("tile", index)}
                                    onMouseMove={cx.listener(move |pane, _, _, cx| pane.select(index, cx))}
                                    onClick={cx.listener(move |pane, _, window, cx| {
                                        pane.select(index, cx);
                                        pane.run(window, cx);
                                    })}
                                />
                            }}
                        </div>
                    </div>
                </div>
            }
            .into_any_element()
        } else {
            let travelling = rsx! {
                <div
                    class="absolute"
                    top={ROW * highlight}
                    left={px(10.)}
                    right={px(10.)}
                    h={ROW}
                    rounded={px(12.)}
                    bg={theme::highlight()}
                >
                    <div class="absolute w-[3px] h-[20px] rounded-full" top={(ROW - px(20.)) / 2.} left={px(0.)} bg={theme::accent()} />
                </div>
            };

            rsx! {
                <div
                    id="results"
                    class="relative flex flex-col flex-none px-[6px] overflow-y-scroll"
                    h={self.list_height(screen)}
                    mb={LIST_FOOT}
                    track_scroll={&self.list}
                >
                    {travelling}
                    <div class="flex-none" h={ROW * visible.start as f32} />
                    {for index in visible.clone() {
                        <div
                            base={rows::row(&self.found.entries[index], index == self.selected)}
                            id={("row", index)}
                            // Only a pointer that moved chooses a row. One
                            // that is standing still while the list changes
                            // under it has not chosen anything.
                            onMouseMove={cx.listener(move |pane, _, _, cx| pane.select(index, cx))}
                            onClick={cx.listener(move |pane, _, window, cx| {
                                pane.select(index, cx);
                                pane.run(window, cx);
                            })}
                        />
                    }}
                    <div class="flex-none" h={ROW * (count - visible.end) as f32} />
                </div>
            }
            .into_any_element()
        };

        let glass = rsx! {
            <div
                id="glass"
                class="relative flex flex-col flex-none overflow-hidden"
                // Nothing under the pane hears the pointer, the stage
                // included: a click on the pane is not a click outside it.
                occlude
                w={pane_width(screen, strip)}
                h={px(height)}
                rounded={px(22.)}
                bg={theme::pane()}
                shadow={theme::pane_shadows()}
                text_color={theme::text()}
            >
                <div class="flex flex-none items-center gap-[12px]" rounded_t={px(22.)} bg={theme::black(0.12)} h={SEARCH} px={PAD} text_size={px(17.)}>
                    {glyph("search", px(22.)).text_color(theme::accent_ink())}
                    {self.field.clone()}
                    // What Tab would do, named rather than guessed at.
                    {...self.completion(cx).map(|_| rsx! {
                        <div class="flex flex-none items-center gap-[7px]" text_size={px(12.)} text_color={theme::text_faint()}>
                            {"Autocomplete"}
                            {key("Tab")}
                        </div>
                    })}
                </div>
                <div class="flex-none" h={RULE} bg={theme::white(0.06)} />

                {...(count > 0).then(|| rsx! {
                    <div class="flex flex-none items-center font-medium" h={SECTION} px={PAD} text_size={px(12.)} text_color={theme::text_dim()}>
                        {SharedString::from(self.found.label.clone())}
                    </div>
                })}
                {results}

                <div class="flex-none" h={RULE} bg={theme::white(0.06)} />
                <div class="flex flex-none items-center justify-between" h={FOOTER} px={PAD} text_size={px(12.)} text_color={theme::text_dim()}>
                    {if calculated {
                        rsx! {
                            <div class="flex items-center gap-[4px]">
                                {key("Ctrl")}
                                {key("↵")}
                                <div class="pl-[4px]">{"to open in a calculator"}</div>
                            </div>
                        }
                    } else {
                        rsx! { <div class="flex items-center">{tally}</div> }
                    }}
                    {...(count > 0).then(|| rsx! {
                        <div class="flex items-center gap-[7px]" text_color={theme::text_dim()}>
                            {...(count > 1 && !calculated && pane_width(screen, strip) >= px(480.)).then(|| rsx! {
                                <div class="flex items-center gap-[4px] pr-[10px]">
                                    {key("↑")}
                                    {key("↓")}
                                    <div class="pl-[3px]">{"Navigate"}</div>
                                </div>
                            })}
                            {key("↵")}
                            {SharedString::from(self.found.action.clone())}
                        </div>
                    })}
                </div>
            </div>
        };

        rsx! {
            <div
                id="stage"
                class="relative size-full flex flex-col items-center"
                key_context="Launcher"
                font_family={theme::FONT}
                pt={pane_top(screen)}
                // Anywhere outside the pane closes it. The surface covers the
                // screen so that the pane can change size without it, which
                // makes the empty space around the pane ours to answer for.
                onMouseDown={(MouseButton::Left, cx.listener(|pane, _, window, cx| pane.close(window, cx)))}
                on_action={cx.listener(|pane, _: &Dismiss, window, cx| pane.close(window, cx))}
                on_action={cx.listener(|pane, _: &Next, _, cx| pane.step(1, cx))}
                on_action={cx.listener(|pane, _: &Previous, _, cx| pane.step(-1, cx))}
                on_action={cx.listener(|pane, _: &Run, window, cx| pane.run(window, cx))}
                on_action={cx.listener(|pane, _: &RunElsewhere, window, cx| pane.run_elsewhere(window, cx))}
                on_action={cx.listener(|pane, _: &Complete, _, cx| {
                    if let Some(completion) = pane.completion(cx) {
                        pane.fill(completion, cx);
                    }
                })}
                // A strip of wallpapers is walked sideways, with the keys a
                // caret would otherwise have: the field passes them up.
                on_action={cx.listener(|pane, _: &field::Right, _, cx| pane.step(1, cx))}
                on_action={cx.listener(|pane, _: &field::Left, _, cx| pane.step(-1, cx))}
            >
                {glass}
                {pointer::see_out()}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_only_builds_nearby_rows_and_follows_keyboard_wrap() {
        let height = ROW * 8.;
        assert_eq!(visible_items(64, ROW, height, px(0.), None), (px(0.), 0..9));
        let (end, rows) = visible_items(64, ROW, height, px(0.), Some(63));
        assert_eq!((end, rows), (ROW * -56., 55..64));
        assert_eq!(visible_items(64, ROW, height, end, Some(0)), (px(0.), 0..9));
        assert_eq!(visible_items(2, ROW, height, end, None), (px(0.), 0..2));
        assert_eq!(visible_items(0, ROW, height, end, None), (px(0.), 0..0));
    }

    #[test]
    fn partial_tiles_stay_visible_and_keyboard_scrolls_only_as_needed() {
        let choose = |i| visible_items(30, px(200.), px(850.), px(-450.), Some(i));
        assert_eq!(choose(5), (px(-450.), 1..8));
        assert_eq!(choose(6), (px(-550.), 1..8));
        assert_eq!(choose(2), (px(-400.), 1..8));
    }
}
