//! The window's frame: the pages down the side, and the one that is open.

use std::cell::{Cell, LazyCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyView, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, IntoElement, KeyBinding,
    Pixels, Render, ScrollAnchor, ScrollHandle, Size, Styled, WeakEntity, Window, actions, canvas, div, fill, point, prelude::*, px,
};

use super::list::ListPage;
use super::store::{Source, Store};
use super::search::{Found, Index};
use super::{Page, pages, schema};
use crate::ease::{Curve, Tween};
use crate::feeds::Feeds;
use crate::theme;
use crate::ui::controls::warning;
use crate::ui::field::{Field, FieldEvent};
use crate::ui::{pointer, rsx};

mod navigation;
use navigation::root_offset;

actions!(settings, [Back, Commit, Find, PreviousMatch, NextMatch]);

/// Deliver the setup prompt directly to the visible page, including when
/// it was already open. A failed window open leaves nothing for a later one.
pub fn hand_over(packages: Vec<String>, halves: Vec<String>, cx: &mut App) {
    super::open(Some("scan"), cx);
    let Some(window) = cx.default_global::<super::Open>().0 else { return };
    let _ = window.update(cx, |frame, _, cx| {
        if let Ok(page) = frame.view.clone().downcast::<pages::checkup::Checkup>() {
            frame.reach.scroll.set_offset(point(px(0.), px(0.)));
            page.update(cx, |page, cx| page.offer(packages, halves, cx));
        }
    });
}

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
    pub scroll: ScrollHandle,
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
}

impl Frame {
    pub fn new(start: Page, feeds: &Feeds, window: &mut Window, cx: &mut Context<Self>) -> Frame {
        let store = Store::open(feeds, cx);
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| Field::new("Search", cx));
        // The schema only needs searching on edits. Focus, animation and
        // changes to the store all redraw the frame without changing hits.
        let index = LazyCell::new(Index::new);
        cx.subscribe(&search, move |frame: &mut Frame, search, _: &FieldEvent, cx| {
            let query = search.read(cx).text();
            frame.found = (!query.trim().is_empty()).then(|| index.find(query));
            frame.selected = 0;
            frame.results.set_offset(point(px(0.), px(0.)));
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
            scroll,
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
        self.reach.scroll.set_offset(point(px(0.), px(0.)));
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
}

/// The view for a page: the one view for every page that is a list, and a
/// view of its own for each that is more.
fn build(page: &Page, reach: &Reach, window: &mut Window, cx: &mut Context<Frame>) -> AnyView {
    // The overview shows knob values. Updates uses the compositor's terminal
    // when the shell has none configured. Other consumers are actual rows.
    if matches!(page, Page::Compositor | Page::Updates) {
        reach.store.update(cx, Store::request_compositor);
    }
    match page {
        Page::Look => cx.new(|cx| pages::look::Look::new(reach, window, cx)).into(),
        Page::Wallpapers => cx.new(|cx| pages::look::Wallpapers::new(String::new(), reach, cx)).into(),
        Page::WallpaperFolder(folder) => cx.new(|cx| pages::look::Wallpapers::new(folder.clone(), reach, cx)).into(),
        Page::Colours => cx.new(|cx| pages::look::Colours::new(reach, cx)).into(),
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
        Page::CustomKeys => cx.new(|cx| pages::compositor::CustomKeys::new(reach, window, cx)).into(),
        Page::Monitors => cx.new(|cx| pages::compositor::Monitors::new(reach, window, cx)).into(),
        Page::AllOptions => cx.new(|cx| pages::compositor::Options::new(reach, window, cx)).into(),
        Page::Checkup => cx.new(|cx| pages::checkup::Checkup::new(reach, cx)).into(),
        Page::About => cx.new(pages::about::About::new).into(),
        Page::Visualiser => cx.new(|cx| pages::bar::Visualiser::new(reach, window, cx)).into(),
        Page::Bar => cx.new(|cx| pages::bar::Bar::new(reach, window, cx)).into(),
        // A page with no sections is one nobody has written, which is a
        // mistake to find in a test and not a reason to take the bar down.
        listed => cx.new(|cx| ListPage::new(schema::sections(listed).unwrap_or_default(), reach, window, cx)).into(),
    }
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
        self.reveal_root(height);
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
                        track_scroll={&self.reach.scroll}
                        opacity={arrived}
                        ml={px(crate::ease::travel((1. - arrived) * SLIDE * self.arrives_from))}
                    >
                        {...failure.map(|failure| rsx! { <div class="flex-none pb-[14px]" max_w={super::rows::COLUMN}>{warning(failure)}</div> })}
                        {self.view.clone()}
                    </div>
                </div>
                {scroll_indicator(self.reach.scroll.clone())}
                {pointer::see_out()}
            </div>
        }
    }
}
