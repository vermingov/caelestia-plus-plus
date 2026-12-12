//! The bar: what it carries.
//!
//! Most of a bar's settings are keys like any other and are listed like any
//! other. What it carries is not: it is one list in the config, in the order
//! the bar is drawn in, and switching something off is editing that list.

use cae_core::logo::{self, VisualMode};
use gpui::{Context, Entity, FontWeight, IntoElement, Render, Window, div, prelude::*, px};

use super::super::frame::{Reach, page_width};
use super::super::Page;
use super::super::list::ListPage;
use super::super::rows::{group, page, pressable, row, rule, section_title};
use super::super::schema;
use super::super::store::shell;
use crate::theme;
use crate::ui::bar::visualiser::preview;
use crate::ui::controls::switch;
use crate::ui::glyph::glyph;
use crate::ui::rsx;

/// The entries that can be switched, by what the config calls them, in the
/// order they sit on the bar. The mark, the window title and the monitor are
/// not here: those are switched by preferences of their own, below.
pub const ENTRIES: [(&str, &str, &str); 10] = [
    ("workspaces", "Workspaces", ""),
    ("specials", "Special workspaces", "Show active special workspaces"),
    ("media", "Now playing", "Show the current track during playback"),
    ("visualiser", "Sound visualiser", "Style, colour and refresh rate"),
    ("firewall", "Security", "Show the security shield and pending requests"),
    ("features", "Features", "Show the tools menu and active modes"),
    ("tray", "Tray", ""),
    ("statusIcons", "Status icons", ""),
    ("clock", "Clock", ""),
    ("power", "Power", ""),
];

pub struct Bar {
    reach: Reach,
    rest: Entity<ListPage>,
}

impl Bar {
    pub fn new(reach: &Reach, window: &mut Window, cx: &mut Context<Self>) -> Bar {
        crate::ui::redraw_on(cx, &reach.store);
        let rest = cx.new(|cx| ListPage::new(schema::BAR, reach, window, cx));
        Bar { reach: reach.clone(), rest }
    }
}

fn carry(reach: &Reach, id: &str, carried: bool, cx: &mut gpui::App) {
    reach.store.update(cx, |store, cx| {
        let entries = logo::entries_with(store.get(shell("bar.entries")), id, carried);
        store.set(shell("bar.entries"), entries, cx);
    });
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let listed = logo::entries_of(self.reach.store.read(cx).get(shell("bar.entries")));
        let carried = |id: &str| listed.iter().any(|(entry, enabled)| entry == id && *enabled);

        rsx! {
            <div base={page()} class="pb-[0px]">
                {section_title("Bar items", true)}
                <div base={group()}>
                    {for (index, (id, label, note)) in ENTRIES.into_iter().enumerate() {
                        <div class="flex flex-col" key={index}>
                            {...(index > 0).then(rule)}
                            {if id == "visualiser" {
                                let nav = self.reach.nav.clone();
                                let on = carried(id);
                                rsx! {
                                    <div class="flex items-center gap-[20px]">
                                        <div
                                            base={pressable(row(label, note, true))}
                                            class="flex-1"
                                            id="sound-style"
                                            onClick={move |_, window, cx| nav.go(Page::Visualiser, window, cx)}
                                        >
                                            {glyph("chevron_right", px(18.)).text_color(theme::text_dim())}
                                        </div>
                                        <div
                                            class="flex items-center h-[44px] cursor-pointer"
                                            id="sound-switch"
                                            onClick={cx.listener(move |bar, _, _, cx| carry(&bar.reach, id, !on, cx))}
                                        >
                                            {switch(on)}
                                        </div>
                                    </div>
                                }.into_any_element()
                            } else {
                                let on = carried(id);
                                rsx! {
                                    <div
                                        base={pressable(row(label, note, true))}
                                        id={("carries", index)}
                                        onClick={cx.listener(move |bar, _, _, cx| carry(&bar.reach, id, !on, cx))}
                                    >
                                        {switch(on)}
                                    </div>
                                }.into_any_element()
                            }}
                        </div>
                    }}
                </div>
                <div class="flex-none h-[26px]" />
                {self.rest.clone()}
            </div>
        }
    }
}

/// The gallery draws the same chord in each style. The top bar remains
/// the live preview, so opening the gallery never requests audio.
pub struct Visualiser {
    reach: Reach,
    rest: Entity<ListPage>,
}

impl Visualiser {
    pub fn new(reach: &Reach, window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::ui::redraw_on(cx, &reach.store);
        let rest = cx.new(|cx| ListPage::new(schema::VISUALISER, reach, window, cx));
        Self { reach: reach.clone(), rest }
    }
}

impl Render for Visualiser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.reach.store.read(cx);
        let enabled = logo::entries_of(store.get(shell("bar.entries"))).iter().any(|(id, on)| id == "visualiser" && *on);
        let style = logo::Visualiser::read(store.get(shell("bar")), store.get(shell("services.visualiserBars")));
        let width = page_width(window);
        let columns = if width >= px(570.) { 3. } else { 2. };
        let tile = (width - px(12.) * (columns - 1.)) / columns;

        let tiles = VisualMode::ALL.into_iter().enumerate().map(|(i, mode)| {
            let selected = mode == style.mode;
            rsx! {
                <div
                    id={("sound-style", i)}
                    class="flex flex-none flex-col justify-between px-[14px] py-[9px] h-[92px] cursor-pointer"
                    w={tile}
                    rounded={px(14.)}
                    bg={theme::settings_group()}
                    when={(selected, |v| v.bg(theme::accent_tint(0.13)).shadow(theme::edge_in(theme::accent_tint(0.7))))}
                    when={(!selected, |v| v.hover(|s| s.bg(theme::white(0.095))))}
                    onClick={cx.listener(move |view, _, _, cx| {
                        view.reach.store.update(cx, |store, cx| {
                            store.set(shell("bar.visualiser.mode"), mode.name().to_ascii_lowercase().into(), cx);
                        });
                    })}
                >
                    <div class="flex flex-none w-full h-[44px]">
                        {preview(logo::Visualiser { mode, ..style })}
                    </div>
                    <div class="flex items-center justify-between" text_size={px(13.5)} font_weight={FontWeight::MEDIUM}>
                        {mode.name()}
                        {...selected.then(|| rsx! {
                            <div class="flex items-center justify-center size-[18px] rounded-full" bg={theme::accent()} text_color={theme::on_accent()}>
                                {glyph("check", px(14.))}
                            </div>
                        })}
                    </div>
                </div>
            }
        });

        rsx! {
            <div base={page()} class="pb-[0px]">
                <div base={group()}>
                    <div
                        base={pressable(row("Show on bar", "Follows desktop audio and fades out in silence", true))}
                        id="show-spectrum"
                        onClick={cx.listener(move |view, _, _, cx| carry(&view.reach, "visualiser", !enabled, cx))}
                    >
                        {switch(enabled)}
                    </div>
                </div>
                <div class="flex flex-none flex-wrap gap-[12px] py-[14px]">
                    {...tiles}
                </div>
                {self.rest.clone()}
            </div>
        }
    }
}
