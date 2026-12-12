//! The pane: the field, what it found, and which of those is chosen.

mod results;

use std::ops::Range;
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
    copy_when_ready: bool,
    activating: Option<Task<()>>,
    /// Nothing has been drawn yet, so whatever comes first arrives rather
    /// than resizes.
    arriving: bool,
    /// Keyboard navigation can jump across the whole list. Pointer motion
    /// leaves the scroll position alone.
    reveal: bool,
    pictures: Pictures,
    visible: Range<usize>,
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
        cx.subscribe_in(&field, window, |pane: &mut Pane, _, _: &FieldEvent, window, cx| pane.search(window, cx)).detach();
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
            copy_when_ready: false,
            activating: None,
            arriving: true,
            reveal: false,
            pictures: Pictures::new(cx),
            visible: 0..0,
            loading_preview: false,
            pictures_changed: false,
        };
        if query.is_empty() { pane.search(window, cx) } else { pane.fill(query, cx) }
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

    /// Ranking is immediate. Only a parsed calculator command can start
    /// an external evaluator. Editing cancels the previous reply and any
    /// pending Enter so an old result cannot replace the new field.
    fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.calculating = None;
        self.copy_when_ready = false;
        self.activating = None;
        let asked = self.query(cx);
        let search = self.index.lock().map(|index| index.prepare(&asked)).unwrap_or_else(|_| backend::Search::Ready(empty()));
        if let backend::Search::Ready(found) = search {
            return self.show(asked, found, cx);
        }

        self.calculating = Some(cx.spawn_in(window, async move |pane, cx| {
            cx.background_executor().timer(CALCULATOR_PAUSE).await;
            let found = cx.background_spawn(async move { search.finish() }).await;
            let _ = pane.update_in(cx, |pane, window, cx| {
                pane.calculating = None;
                if pane.field.read(cx).text() == asked {
                    pane.show(asked, found, cx);
                    if std::mem::take(&mut pane.copy_when_ready) {
                        pane.run(window, cx);
                    }
                }
            });
        }));
    }

    fn show(&mut self, asked: String, mut found: backend::Results, cx: &mut Context<Self>) {
        if self.found.mode == "wallpapers" && found.mode == "wallpapers" {
            results::carry_previews(&mut self.found.entries, &mut found.entries);
        }
        self.found = found;
        self.answered = asked;
        // A new list is read from the top. The old place means nothing in
        // it: every keystroke re-ranks, row three is a different thing now,
        // and the best match is the first.
        self.selected = 0;
        self.reveal = false;
        self.pictures_changed = true;
        self.highlight.jump(0.);
        self.list.set_offset(gpui::point(px(0.), px(0.)));

        let strip = self.found.mode == "wallpapers";
        self.field.update(cx, |field, _| field.arrows_navigate = strip);
        cx.notify();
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
            // Tiles draw their own selection. Only rows have a moving highlight.
            if self.found.mode != "wallpapers" {
                self.highlight.go(index as f32, TRAVEL, Curve::Settle);
            }
            cx.notify();
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_window();
        let _ = self.launchers.update(cx, |launchers, _| launchers.gone());
    }

    /// What Enter does to the chosen row.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.activating.is_some() {
            return;
        }
        if self.calculating.is_some() {
            self.copy_when_ready = true;
            return;
        }
        let query = self.query(cx);
        if self.answered != query {
            return;
        }
        let Some(id) = self.found.entries.get(self.selected).map(|entry| entry.id.clone()) else { return };

        let index = self.index.clone();
        self.activating = Some(cx.spawn_in(window, async move |pane, cx| {
            let next = cx
                .background_spawn(async move {
                    let action = index.lock().map(|mut index| index.activate(&query, id));
                    action.map(backend::Activation::finish).unwrap_or_default()
                })
                .await;
            let _ = pane.update_in(cx, |pane, window, cx| {
                pane.activating = None;
                if next.is_empty() {
                    pane.close(window, cx);
                } else if next != pane.answered {
                    pane.fill(next, cx);
                }
            });
        }));
    }

    /// A sum opened in a real calculator, which is the one thing a one-line
    /// answer cannot do. Anywhere else it is Enter.
    fn run_elsewhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.field.read(cx).text();
        let opened = self.index.lock().ok().and_then(|index| {
            index.calculator_expression(query).map(|expression| index.open_in_calculator(expression))
        });
        match opened {
            Some(true) => self.close(window, cx),
            Some(false) => {}
            None => self.run(window, cx),
        }
    }

    /// What Tab would put in the field: the chosen row rather than running
    /// it, which is how to say "this one, but let me keep typing".
    fn completion(&self, cx: &App) -> Option<&str> {
        let current = self.field.read(cx).text();
        if self.answered != current || self.found.mode == "calc" {
            return None;
        }
        let entry = self.found.entries.get(self.selected)?;
        let completion = if entry.completion.is_empty() { &entry.name } else { &entry.completion };
        (!completion.is_empty() && completion != current).then_some(completion.as_str())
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
        let height = self.height.value();

        let calculated = self.found.mode == "calc"
            && self.found.entries.get(self.selected).is_some_and(|entry| !entry.id.is_empty());

        let results = self.results(screen, window, cx);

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
                        {SharedString::from(&self.found.label)}
                    </div>
                })}
                // The scrolling elements have IDs, so the wrapper owns the cache.
                <div class="flex flex-col flex-none" image_cache={self.pictures.cache()}>
                    {results}
                </div>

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
                        let tally = if count == 1 {
                            SharedString::from("1 result")
                        } else {
                            format!("{count} results").into()
                        };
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
                            {SharedString::from(&self.found.action)}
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
                        pane.fill(completion.to_owned(), cx);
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
