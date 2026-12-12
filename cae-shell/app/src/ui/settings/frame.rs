//! The window's frame: the pages down the side, and the one that is open.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyView, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, KeyBinding, MouseButton,
    Pixels, Render, ScrollAnchor, ScrollHandle, SharedString, Size, Styled, WeakEntity, Window, actions, canvas, div, fill, point, prelude::*, px,
};

use super::list::ListPage;
use super::store::{Source, Store};
use super::{Page, pages, schema};
use crate::ease::{Curve, Tween};
use crate::feeds::Feeds;
use crate::theme;
use crate::ui::controls::{ghost, warning};
use crate::ui::field::{Field, FieldEvent};
use crate::ui::glyph::glyph;
use crate::ui::{pointer, rsx};

actions!(settings, [Back, Commit, Find, PreviousMatch, NextMatch]);

/// What the keys do while the settings have the keyboard. Once, at startup.
pub fn bind_keys(cx: &mut App) {
    const CONTEXT: Option<&str> = Some("Settings");
    cx.bind_keys([
        KeyBinding::new("escape", Back, CONTEXT),
        KeyBinding::new("enter", Commit, CONTEXT),
        KeyBinding::new("ctrl-f", Find, CONTEXT),
        KeyBinding::new("up", PreviousMatch, Some("SettingsSearch")),
        KeyBinding::new("down", NextMatch, Some("SettingsSearch")),
    ]);
}

/// One of the pages down the side.
pub struct Root {
    pub page: Page,
    pub glyph: &'static str,
    /// What `cae-shell settings WORD` calls it.
    pub word: &'static str,
    /// What else somebody might type when looking for it.
    pub also: &'static str,
}

const fn root(page: Page, glyph: &'static str, word: &'static str, also: &'static str) -> Root {
    Root { page, glyph, word, also }
}

/// The pages down the side, in the groups they are drawn in.
pub const ROOTS: &[&[Root]] = &[
    &[
        root(Page::Look, "palette", "look", "wallpaper background colours colors scheme theme dark light transparency variant"),
        root(Page::Panels, "dock_to_bottom", "panels", "bar launcher dashboard sidebar workspaces tray clock"),
        root(Page::Compositor, "grid_view", "compositor", "hyprland blur gaps shadows gestures keybinds shortcuts monitors"),
    ],
    &[
        root(Page::Network, "wifi", "network", "wifi wireless ethernet wired internet ip address dns gateway"),
        root(Page::Bluetooth, "bluetooth", "bluetooth", "devices pair a new device headphones keyboard mouse discoverable"),
        root(Page::Audio, "volume_up", "audio", "sound volume microphone speakers output input device app"),
    ],
    &[
        root(Page::Apps, "apps", "apps", "default terminal file manager favourite hidden launcher graphics cards gpu"),
        root(Page::Services, "build", "services", "notifications toasts lyrics volume brightness gpu"),
        root(Page::Region, "schedule", "region", "celsius fahrenheit temperature clock 12 24 hour"),
        root(Page::Updates, "update", "updates", "release version upgrade"),
        root(Page::Checkup, "troubleshoot", "scan", "system check health diagnose repair fix missing packages broken"),
        root(Page::About, "info", "about", "version hostname kernel system"),
    ],
];

const GROUP_NAMES: [&str; ROOTS.len()] = ["Desktop", "Devices", "System"];

/// What every page is handed: the settings themselves, what the desktop is
/// doing, and the way to the other pages.
#[derive(Clone)]
pub struct Reach {
    pub store: Entity<Store>,
    pub feeds: Feeds,
    pub nav: Nav,
    /// The matching row can be nested inside a page and a section.
    pub target: Rc<Cell<Option<Source>>>,
    pub anchor: ScrollAnchor,
}

/// The way from one page to another, for a page to keep.
#[derive(Clone)]
pub struct Nav(WeakEntity<Frame>);

impl Nav {
    pub fn go(&self, page: Page, window: &mut Window, cx: &mut App) {
        let _ = self.0.update(cx, |frame, cx| frame.go(page, window, cx));
    }

    pub fn back(&self, window: &mut Window, cx: &mut App) {
        let _ = self.0.update(cx, |frame, cx| frame.back(window, cx));
    }

    /// Takes the keyboard back from whatever box has it, which is how a box
    /// is told that what is in it is meant.
    pub fn settle(&self, window: &mut Window, cx: &mut App) {
        let _ = self.0.update(cx, |frame, cx| window.focus(&frame.focus, cx));
    }
}

const FRAME: Pixels = px(12.);
const HEAD: Pixels = px(80.);
const ROOT_ROW: Pixels = px(40.);
const ROOT_GAP: Pixels = px(2.);
const GROUP_HEAD: Pixels = px(34.);
const GROUP_GAP: Pixels = px(6.);

fn sidebar(width: Pixels) -> Pixels {
    if width < px(900.) { px(202.) } else { px(246.) }
}

/// The header, content groups and previews share a leading edge.
fn inset(width: Pixels) -> Pixels {
    ((width - sidebar(width) - FRAME - super::rows::COLUMN) / 2.).max(px(20.))
}

pub(super) fn page_width(window: &Window) -> Pixels {
    let width = window.viewport_size().width;
    width - sidebar(width) - FRAME - inset(width) * 2.
}

const TRAVEL: Duration = Duration::from_millis(210);
const ARRIVE: Duration = Duration::from_millis(190);
/// How far a page slides as it arrives, and from which side: forward comes
/// from the right, back from the left.
const SLIDE: f32 = 8.;

pub struct Frame {
    reach: Reach,
    /// From a page down the side to the one that is open, which is last.
    trail: Vec<Page>,
    view: AnyView,
    search: Entity<Field>,
    found: Option<Vec<Found>>,
    selected: usize,
    results: ScrollHandle,
    navigation: ScrollHandle,
    navigation_height: Pixels,
    focus: FocusHandle,
    /// Where down the side the marker is, in pixels from the first row.
    marker: Tween,
    arriving: Tween,
    arrives_from: f32,
    scroll: ScrollHandle,
}

/// How far down the side a page's row is, and nothing for a page that is
/// not there.
fn root_offset(page: &Page) -> Option<f32> {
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
    pub fn new(start: Page, feeds: &Feeds, window: &mut Window, cx: &mut Context<Self>) -> Frame {
        let store = cx.new(|cx| Store::new(feeds, cx));
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| Field::new("Search", cx));
        // The schema only needs searching on edits. Focus, animation and
        // changes to the store all redraw the frame without changing hits.
        cx.subscribe(&search, |frame: &mut Frame, search, _: &FieldEvent, cx| {
            let query = search.read(cx).text();
            frame.found = (!query.trim().is_empty()).then(|| find(query));
            frame.selected = 0;
            frame.results.set_offset(gpui::point(px(0.), px(0.)));
            cx.notify();
        })
        .detach();
        let handle = search.focus_handle(cx);
        cx.on_focus(&handle, window, |_, _, cx| cx.notify()).detach();
        cx.on_blur(&handle, window, |_, _, cx| cx.notify()).detach();

        let scroll = ScrollHandle::new();
        let reach = Reach {
            store,
            feeds: feeds.clone(),
            nav: Nav(cx.weak_entity()),
            target: Rc::new(Cell::new(None)),
            anchor: ScrollAnchor::for_handle(scroll.clone()),
        };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // What a window list and a task switcher call it.
        window.set_window_title("Settings");

        let trail = start.trail();
        let view = build(trail.last().expect("a trail ends in its page"), &reach, window, cx);
        let marker = Tween::still(root_offset(&trail[0]).unwrap_or(0.));
        Frame {
            reach,
            trail,
            view,
            search,
            found: None,
            selected: 0,
            results: ScrollHandle::new(),
            navigation: ScrollHandle::new(),
            navigation_height: px(0.),
            focus,
            marker,
            arriving: Tween::still(1.),
            arrives_from: 1.,
            scroll,
        }
    }

    /// Opens `page` as somewhere new, reached from the side of the window.
    pub fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search.read(cx).text().is_empty() {
            self.search.update(cx, |search, cx| search.set_text("", cx));
            window.focus(&self.focus, cx);
        }
        self.replace(page.trail(), 1., window, cx);
    }

    /// Opens `page` as somewhere this page leads.
    fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let mut trail = self.trail.clone();
        trail.push(page);
        self.replace(trail, 1., window, cx);
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.trail.len() > 1 {
            let trail = self.trail[..self.trail.len() - 1].to_vec();
            self.replace(trail, -1., window, cx);
        }
    }

    /// Back as far as the page at `depth` along the trail.
    fn back_to(&mut self, depth: usize, window: &mut Window, cx: &mut Context<Self>) {
        if depth + 1 < self.trail.len() {
            self.replace(self.trail[..=depth].to_vec(), -1., window, cx);
        }
    }

    fn replace(&mut self, trail: Vec<Page>, from: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.reach.target.set(None);
        self.navigation_height = px(0.);
        if trail == self.trail {
            return;
        }
        // The box that was being typed into is about to go, and with it
        // anything that would have heard it being left.
        window.focus(&self.focus, cx);
        self.view = build(trail.last().expect("a trail ends in its page"), &self.reach, window, cx);
        if let Some(offset) = root_offset(&trail[0]) {
            self.marker.go(offset, TRAVEL, Curve::Settle);
        }
        self.trail = trail;
        self.arrives_from = from;
        self.arriving.jump(0.);
        self.arriving.go(1., ARRIVE, Curve::Arrive);
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
    }

    fn open_match(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.found.as_ref().and_then(|hits| hits.get(index)) else { return };
        let row = hit.row;
        self.show(hit.page.clone(), window, cx);
        if let Some(at) = row {
            self.reach.target.set(Some(at));
            self.reach.anchor.scroll_to(window, cx);
            // The anchor resolves after layout, even on a page already open.
            let frame = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                let _ = frame.update(cx, |_, cx| cx.notify());
            });
        }
        cx.notify();
    }

    fn move_match(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(matches) = self.found.as_ref().filter(|matches| !matches.is_empty()) {
            self.selected = (self.selected as isize + by).rem_euclid(matches.len() as isize) as usize;
            self.results.scroll_to_item(self.selected);
            cx.notify();
        }
    }

    fn side(&self, width: Pixels, focused: bool, cx: &Context<Self>) -> impl IntoElement {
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
    fn head(&self, left: Pixels, cx: &Context<Self>) -> impl IntoElement {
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

/// The view for a page: the one view for every page that is a list, and a
/// view of its own for each that is more.
fn build(page: &Page, reach: &Reach, window: &mut Window, cx: &mut Context<Frame>) -> AnyView {
    match page {
        Page::Look => cx.new(|cx| pages::look::Look::new(reach, window, cx)).into(),
        Page::Wallpapers => cx.new(|cx| pages::look::Wallpapers::new(String::new(), reach, cx)).into(),
        Page::WallpaperFolder(folder) => cx.new(|cx| pages::look::Wallpapers::new(folder.clone(), reach, cx)).into(),
        Page::Colours => cx.new(pages::look::Colours::new).into(),
        Page::Network => cx.new(|cx| pages::network::Network::new(reach, cx)).into(),
        Page::Ethernet { interface, connection } => {
            cx.new(|cx| pages::network::Ethernet::new(interface.clone(), connection.clone(), cx)).into()
        }
        Page::Bluetooth => cx.new(|cx| pages::bluetooth::Bluetooth::new(reach, cx)).into(),
        Page::Device { address, name } => cx.new(|cx| pages::bluetooth::Device::new(address.clone(), name.clone(), reach, cx)).into(),
        Page::Pairing => cx.new(|cx| pages::bluetooth::Pairing::new(reach, cx)).into(),
        Page::Audio => cx.new(|cx| pages::audio::Audio::new(reach, cx)).into(),
        Page::AppVolumes => cx.new(pages::audio::AppVolumes::new).into(),
        Page::Updates => cx.new(|cx| pages::updates::Updates::new(reach, cx)).into(),
        Page::Apps => cx.new(|cx| pages::apps::Apps::new(reach, cx)).into(),
        Page::OpensWith(opens) => cx.new(|cx| pages::apps::AppList::new(pages::apps::Purpose::Choose(*opens), reach, window, cx)).into(),
        Page::AllApps => cx.new(|cx| pages::apps::AppList::new(pages::apps::Purpose::Browse, reach, window, cx)).into(),
        Page::AppGpus => cx.new(|cx| pages::apps::AppList::new(pages::apps::Purpose::Cards, reach, window, cx)).into(),
        Page::App { id, .. } => cx.new(|cx| pages::apps::AppInfo::new(id.clone(), reach, cx)).into(),
        Page::CustomKeys => cx.new(|cx| pages::compositor::CustomKeys::new(reach, cx)).into(),
        Page::Monitors => cx.new(|cx| pages::compositor::Monitors::new(reach, cx)).into(),
        Page::AllOptions => cx.new(|cx| pages::compositor::Options::new(reach, window, cx)).into(),
        Page::Checkup => cx.new(pages::checkup::Checkup::new).into(),
        Page::About => cx.new(pages::about::About::new).into(),
        Page::Visualiser => cx.new(|cx| pages::bar::Visualiser::new(reach, window, cx)).into(),
        Page::Bar => cx.new(|cx| pages::bar::Bar::new(reach, window, cx)).into(),
        // A page with no sections is one nobody has written, which is a
        // mistake to find in a test and not a reason to take the bar down.
        listed => cx.new(|cx| ListPage::new(schema::sections(listed).unwrap_or_default(), reach, window, cx)).into(),
    }
}

/// Something the search found: what it is called, where it is, and the page
/// to open for it.
struct Found {
    /// A page's own glyph, for a page. A row has none.
    glyph: Option<&'static str>,
    label: SharedString,
    place: SharedString,
    page: Page,
    row: Option<Source>,
}

/// How many the side of the window has room to show.
const MOST_FOUND: usize = 14;

fn find(query: &str) -> Vec<Found> {
    let query = query.trim().to_lowercase().replace("visualizer", "visualiser");
    let says = |text: &str| text.to_lowercase().contains(&query);

    let pages = ROOTS.iter().flat_map(|group| group.iter()).filter(|root| says(&root.page.title()) || says(root.also));
    let pages = pages.map(|root| Found { glyph: Some(root.glyph), label: root.page.title(), place: "".into(), page: root.page.clone(), row: None });

    // Pairing and GPU assignment are reached through their parent pages,
    // where availability is checked before starting discovery or setup.
    let subpages = schema::destinations().chain([
        ("wallpaper", Page::Wallpapers),
        ("palette", Page::Colours),
        ("volume_up", Page::AppVolumes),
        ("apps", Page::AllApps),
    ]).filter(|(_, page)| {
        says(&page.title()) || (*page == Page::Visualiser && (says("audio spectrum") || says("visualiser mode")
            || cae_core::logo::VisualMode::ALL.iter().any(|mode| says(mode.name()))))
    }).map(|(symbol, page)| Found {
        glyph: Some(symbol),
        label: page.title(),
        place: page.parent().map(|p| p.title()).unwrap_or_default(),
        row: None,
        page,
    });

    let rows = schema::every_row().filter(|listed| says(listed.row.label) || says(listed.row.note) || says(listed.under));
    let rows = rows.map(|listed| {
        let mut way: Vec<String> = listed.page.clone().trail().iter().map(|page| page.title().to_string()).collect();
        if !listed.under.is_empty() {
            way.push(listed.under.to_string());
        }
        Found { glyph: None, label: listed.row.label.into(), place: way.join(" › ").into(), page: listed.page, row: Some(listed.row.at) }
    });

    let mut hits: Vec<_> = pages.chain(subpages).chain(rows).take(MOST_FOUND).collect();
    // An exact title should win over a page that merely lists it as a keyword.
    if let Some(i) = hits.iter().position(|hit| hit.label.to_lowercase() == query) {
        hits[..=i].rotate_right(1);
    }
    hits
}

/// Paint from the final scroll bounds, after layout. There is no timer,
/// extra layout or reserved space when the page fits.
fn scroll_indicator(scroll: ScrollHandle) -> impl IntoElement {
    rsx! {
        <canvas
            class="absolute w-[3px]"
            top={HEAD}
            bottom={FRAME}
            right={px(9.)}
            prepaint={|_, _, _| ()}
            paint={move |track: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                let max = scroll.max_offset().y;
                if max <= px(0.) { return; }
                let height = track.size.height;
                let thumb = (height * (height / (height + max))).max(px(26.)).min(height);
                let y = (height - thumb) * (-scroll.offset().y / max).clamp(0., 1.);
                let bounds = Bounds::new(point(track.origin.x, track.origin.y + y), Size::new(track.size.width, thumb));
                window.paint_quad(fill(bounds, theme::white(0.20)).corner_radii(px(1.5)));
            }}
        />
    }
}

impl Focusable for Frame {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !(self.marker.done() && self.arriving.done()) {
            window.request_animation_frame();
        }
        let focused = self.search.focus_handle(cx).is_focused(window);
        let Size { width, height } = window.viewport_size();
        // Keep the destination in sight on short screens, including when
        // entered from search. Wheel scrolling is free between navigations.
        if self.found.is_none() && self.navigation_height != height {
            self.navigation_height = height;
            let viewport = height - FRAME * 2. - px(56. + 36. + 5. + 10.);
            let top = px(root_offset(&self.trail[0]).unwrap_or_default());
            let start = (-self.navigation.offset().y).min(top).max(top + ROOT_ROW - viewport);
            self.navigation.set_offset(point(px(0.), -start));
        }
        let left = inset(width);
        let arrived = self.arriving.value();
        let failure = self.reach.store.read(cx).failure.clone();

        rsx! {
            <div
                id="settings"
                class="relative size-full flex"
                key_context="Settings"
                track_focus={&self.focus}
                font_family={theme::FONT}
                rounded={px(24.)}
                bg={theme::window()}
                text_color={theme::text()}
                on_action={cx.listener(|frame, _: &Back, window, cx| {
                    if frame.search.read(cx).text().is_empty() {
                        frame.back(window, cx);
                    } else {
                        frame.search.update(cx, |search, cx| search.set_text("", cx));
                    }
                })}
                on_action={cx.listener(|frame, _: &Find, window, cx| window.focus(&frame.search.focus_handle(cx), cx))}
            >
                {self.side(sidebar(width), focused, cx)}
                <div class="flex flex-col flex-1 min-w-[0px] h-full">
                    {self.head(left, cx)}
                    <div
                        id="page"
                        class="flex flex-col flex-1 min-h-[0px] overflow-y-scroll"
                        px={left}
                        mb={FRAME}
                        track_scroll={&self.scroll}
                        opacity={arrived}
                        ml={px(crate::ease::travel((1. - arrived) * SLIDE * self.arrives_from))}
                    >
                        {...failure.map(|failure| rsx! { <div class="flex-none pb-[14px]" max_w={super::rows::COLUMN}>{warning(failure)}</div> })}
                        {self.view.clone()}
                    </div>
                </div>
                {scroll_indicator(self.scroll.clone())}
                {pointer::see_out()}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_opens_nested_pages_by_their_displayed_titles() {
        for (_, page) in schema::destinations().chain([("wallpaper", Page::Wallpapers), ("palette", Page::Colours)]) {
            assert_eq!(find(&page.title()).first().map(|hit| &hit.page), Some(&page));
        }
        assert_eq!(find("visualizer")[0].page, Page::Visualiser);
        assert_eq!(find("visualiser mode")[0].page, Page::Visualiser);
        assert_eq!(find("ribbon")[0].page, Page::Visualiser);
        assert_eq!(find("  GlAss TiNt ")[0].page, Page::Look);
        assert!(find("unlikely missing setting").is_empty());
    }

    #[test]
    fn search_respects_device_availability_checks() {
        assert_eq!(find(&Page::Pairing.title())[0].page, Page::Bluetooth);
        assert_eq!(find(&Page::AppGpus.title())[0].page, Page::Apps);
    }

    #[test]
    fn sidebar_marker_accounts_for_all_group_headings_and_gaps() {
        assert_eq!(root_offset(&Page::Look), Some(34.));
        assert_eq!(root_offset(&Page::Network), Some(198.));
        assert_eq!(root_offset(&Page::About), Some(572.));
    }
}
