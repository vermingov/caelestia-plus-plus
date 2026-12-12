//! The right-hand column of one screen: the toasts, or the centre they
//! collect in. A window that exists while either has something to show, and
//! accepts the pointer only where that something is; the rest of it is not
//! there as far as any window underneath is concerned.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cae_core::logo;
use cae_core::notifs::{Notification, PopupHold};
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, DispatchPhase, DisplayId, IntoElement, MouseMoveEvent,
    MouseUpEvent, Pixels, Render, Resource, Styled, Task, WeakEntity, Window, canvas, div,
    prelude::*, px,
};

use super::Surfaces;
use super::drag::{Drag, What};
use super::parts::{self, Message};
use crate::ease::{Curve, Tween};
use crate::feeds::Feeds;
use crate::theme;
use crate::ui::pictures::Pictures;
use crate::ui::{pointer, rsx};

/// More than this and the newest few are shown with a count of the rest: a
/// column of toasts the height of the screen is not being read by anybody.
const MOST_TOASTS: usize = 5;
/// A toast's width, and the centre's. The surface is wider than either, by
/// the room their shadows need to fall off in.
pub(super) const TOAST: Pixels = px(400.);
pub(super) const CENTRE: Pixels = px(420.);
pub const SURFACE: Pixels = px(460.);
pub(super) const GAP: f32 = 10.;
/// How far aside something goes to be off the screen: its own width, and
/// its shadow's.
pub(super) const ASIDE: f32 = 428.;

const GROW: Duration = Duration::from_millis(380);
pub(super) const FOLD: Duration = Duration::from_millis(320);
const ARRIVE: Duration = Duration::from_millis(420);
pub(super) const LEAVE: Duration = Duration::from_millis(260);
/// How long the centre outlasts a pointer that has been in it and gone. Long
/// enough to come back from an overshoot, short enough to feel like leaving.
const LINGER: Duration = Duration::from_millis(600);

pub(super) struct Toast {
    /// As last heard of. Kept after the notification has gone, because its
    /// toast is still on its way out and has to be drawn as it was.
    pub(super) notif: Arc<Notification>,
    pub(super) message: Rc<Message>,
    pub(super) expanded: bool,
    pub(super) leaving: bool,
    pub(super) hold: Option<PopupHold>,
    /// Off to the left rather than the right: the way it was thrown.
    pub(super) leftwards: bool,
    /// How tall its content would like to be, as last laid out.
    pub(super) natural: Rc<Cell<f32>>,
    pub(super) height: Tween,
    /// Nothing at rest, one when it is off the screen.
    pub(super) aside: Tween,
    pub(super) shown: Tween,
}

impl Toast {
    fn arriving(notif: &Arc<Notification>, expanded: bool) -> Toast {
        let (mut aside, mut shown) = (Tween::still(1.), Tween::still(0.));
        aside.go(0., ARRIVE, Curve::Arrive);
        shown.go(1., Duration::from_millis(220), Curve::Out);
        Toast {
            notif: notif.clone(),
            message: Message::new(notif),
            expanded,
            leaving: false,
            hold: None,
            leftwards: false,
            natural: Rc::default(),
            // Nothing until it has been laid out once and says how tall it
            // is: a frame in which it is there and takes no room.
            height: Tween::still(0.),
            aside,
            shown,
        }
    }

    /// Progress often changes with every feed update. Keep the text and
    /// pictures in place unless their contents change, even for an update
    /// that reuses both the ID and the timestamp.
    fn refresh(&mut self, notif: &Arc<Notification>) {
        if Arc::ptr_eq(&self.notif, notif) {
            return;
        }
        if self.notif.summary != notif.summary || self.notif.body != notif.body {
            self.message = Message::new(notif);
        }
        self.notif = notif.clone();
    }

    fn leave(&mut self) {
        if !std::mem::replace(&mut self.leaving, true) {
            // Eviction from the visible stack may skip the hover-out event.
            self.hold = None;
            self.aside.go(1., LEAVE, Curve::Leave);
            self.shown.go(0., Duration::from_millis(200), Curve::In);
            self.height.go(0., GROW, Curve::Settle);
        }
    }

    fn still_moving(&self) -> bool {
        !(self.height.done() && self.aside.done() && self.shown.done())
    }
}

#[derive(Default)]
pub(super) struct Centre {
    /// Asked for, which is not the same as drawn: it is drawn until it has
    /// finished leaving.
    pub(super) open: bool,
    pub(super) drawn: bool,
    pub(super) aside: Option<Tween>,
    pub(super) shown: Option<Tween>,
    /// Which groups are unfolded. Kept here rather than with each group, so
    /// that one redrawn because its notifications changed stays as it was.
    pub(super) unfolded: HashSet<String>,
    /// Computed once per feed change while the centre is visible.
    pub(super) groups: Vec<super::centre::Group>,
    /// The pointer has been in it. Opened from a key, the pointer may be the
    /// other side of the screen, and a centre that shut because the pointer
    /// was not already on it would never be seen.
    pub(super) entered: bool,
    pub(super) shutting: Option<Task<()>>,
}

pub struct Column {
    pub(super) output: String,
    pub(super) display: DisplayId,
    pub(super) feeds: Feeds,
    pub(super) surfaces: WeakEntity<Surfaces>,
    pub(super) config: logo::NotifsConfig,
    pub(super) toasts: Vec<Toast>,
    pub(super) waiting: usize,
    pub(super) centre: Centre,
    pub(super) drag: Option<Drag>,
    /// Things on their way back to where they were, or being carried off.
    pub(super) pulls: HashMap<What, Tween>,
    /// Which bodies were copied, and when: the button says so for a moment.
    pub(super) copied: HashMap<u32, Instant>,
    pub(super) now: i64,
    /// Where things are, for the compositor to be told where the pointer may
    /// land, and what it was last told.
    pub(super) boxes: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    pub(super) told: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// The pictures this column has drawn, which go when their notification
    /// does. Left to the application's own cache they would be kept, decoded,
    /// for as long as the shell runs: every avatar of every message of the day.
    pictures: Pictures<Resource>,
    pictures_changed: bool,
    _clock: Task<()>,
    _watch: [gpui::Subscription; 2],
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis() as i64)
}

impl Column {
    pub fn new(
        output: String,
        display: DisplayId,
        feeds: &Feeds,
        surfaces: WeakEntity<Surfaces>,
        cx: &mut Context<Self>,
    ) -> Column {
        let notifications = cx.observe(&feeds.notifs, |column, _, cx| column.hear(cx));
        let settings = cx.observe(&feeds.settings, |column, feed, cx| {
            column.config = feed.read(cx).value.notifications;
            cx.notify();
        });

        // One clock for every "4m" in the column. Nothing here is finer than
        // a minute, so one reading shared by all of them is all it takes.
        let clock = cx.spawn(async move |column, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(20)).await;
                let ticked = column.update(cx, |column, cx| {
                    column.now = now();
                    cx.notify();
                });
                if ticked.is_err() {
                    break;
                }
            }
        });

        let mut column = Column {
            output,
            display,
            pictures: Pictures::new(cx),
            pictures_changed: true,
            _clock: clock,
            _watch: [notifications, settings],
            feeds: feeds.clone(),
            surfaces,
            config: feeds.settings.read(cx).value.notifications,
            toasts: Vec::new(),
            waiting: 0,
            centre: Centre::default(),
            drag: None,
            pulls: HashMap::new(),
            copied: HashMap::new(),
            now: now(),
            boxes: Rc::default(),
            told: Rc::default(),
        };
        column.hear(cx);
        column
    }

    /// Brings what is drawn into line with what the server says there is.
    fn hear(&mut self, cx: &mut Context<Self>) {
        let feed = &self.feeds.notifs.read(cx).value;
        let here = !feed.centre.is_empty() && feed.centre == self.output;
        if (here || self.centre.drawn) && !super::centre::refresh(&mut self.centre.groups, &feed.list) {
            self.pictures_changed = true;
            self.centre.groups = super::centre::grouped(&feed.list, std::mem::take(&mut self.centre.groups));
        }
        self.centre.unfolded.retain(|app| feed.list.iter().any(|n| n.app_name == *app));
        self.pulls.retain(|what, _| match what {
            What::Toast(_) => true, // May still be animating out.
            What::Row(id) => feed.list.iter().any(|n| n.id == *id),
            What::Group(app) => feed.list.iter().any(|n| n.app_name == app.as_str()),
        });

        // Nothing pops up beside an open centre. The pane is glass, and
        // toasts leaving behind it would show through it.
        let candidates = if here { &[][..] } else { feed.list.as_ref() };
        let mut popups = candidates.iter().filter(|notif| notif.popup);
        let shown: [_; MOST_TOASTS] = std::array::from_fn(|_| popups.next());
        self.waiting = popups.count();

        for toast in &mut self.toasts {
            match shown.iter().flatten().find(|notif| notif.id == toast.notif.id) {
                Some(notif) if !toast.leaving => {
                    self.pictures_changed |= toast.notif.image != notif.image || toast.notif.app_icon != notif.app_icon;
                    toast.refresh(notif);
                }
                _ => toast.leave(),
            }
        }
        // Each newcomer goes where the server's order puts it among the ones
        // that are staying, which for the newest is the top.
        let mut place = 0;
        for notif in shown.into_iter().flatten() {
            match self.toasts.iter().position(|toast| toast.notif.id == notif.id && !toast.leaving) {
                Some(at) => place = at + 1,
                None => {
                    self.pictures_changed = true;
                    self.toasts.insert(place, Toast::arriving(notif, self.config.open_expanded));
                    place += 1;
                }
            }
        }

        if here != self.centre.open {
            self.centre.open = here;
            let (mut aside, mut fade) = (
                self.centre.aside.unwrap_or(Tween::still(1.)),
                self.centre.shown.unwrap_or(Tween::still(0.)),
            );
            if here {
                self.centre.drawn = true;
                self.centre.entered = false;
                aside.go(0., Duration::from_millis(400), Curve::Arrive);
                fade.go(1., Duration::from_millis(200), Curve::Out);
            } else {
                self.centre.shutting = None;
                aside.go(1., Duration::from_millis(240), Curve::Leave);
                fade.go(0., Duration::from_millis(180), Curve::In);
            }
            (self.centre.aside, self.centre.shown) = (Some(aside), Some(fade));
        }
        cx.notify();
    }

    /// Drops what has finished leaving, and says whether anything is left.
    fn sweep(&mut self) -> bool {
        let before = (self.toasts.len(), self.centre.drawn);
        self.toasts.retain(|toast| !(toast.leaving && !toast.still_moving()));
        if self.centre.drawn && !self.centre.open && self.centre.aside.is_some_and(|aside| aside.done()) {
            self.centre.drawn = false;
            self.centre.groups.clear();
        }
        self.pictures_changed |= before != (self.toasts.len(), self.centre.drawn);
        self.pulls.retain(|what, pull| {
            if let What::Toast(id) = what
                && !self.toasts.iter().any(|toast| toast.notif.id == *id)
            {
                return false;
            }
            !pull.done() || pull.target() != 0.
        });
        self.copied.retain(|_, when| when.elapsed() < Duration::from_secs(3));
        !self.toasts.is_empty() || self.centre.drawn
    }

    fn moving(&self) -> bool {
        self.toasts.iter().any(Toast::still_moving)
            || self.pulls.values().any(|pull| !pull.done())
            || self.centre.aside.is_some_and(|aside| !aside.done())
            || self.centre.shown.is_some_and(|shown| !shown.done())
    }

    pub(super) fn copy(&mut self, id: u32, text: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        self.copied.insert(id, Instant::now());
        cx.notify();

        // The button says it worked, and then stops saying so.
        cx.spawn(async move |column, cx| {
            cx.background_executor().timer(Duration::from_millis(3050)).await;
            let _ = column.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// The pointer is on the centre, or has left it.
    pub(super) fn centre_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            (self.centre.entered, self.centre.shutting) = (true, None);
        } else if self.centre.entered && self.centre.open {
            let server = self.feeds.server.clone();
            let output = self.output.clone();
            self.centre.shutting = Some(cx.spawn(async move |_, cx| {
                cx.background_executor().timer(LINGER).await;
                server.move_centre_if(&output, "");
            }));
        }
    }

    // What it is drawn with. The toasts and the centre are in files of
    // their own.

    /// A box the pointer may land in: noted as it is laid out, and told to
    /// the compositor once the frame's worth is in.
    pub(super) fn reachable(&self) -> impl IntoElement + use<> {
        let boxes = self.boxes.clone();
        rsx! {
            <canvas class="absolute size-full" prepaint={move |bounds, _, _| boxes.borrow_mut().push(bounds)} paint={|_, _, _, _| ()} />
        }
    }

}

impl Render for Column {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.sweep() {
            // Nothing left to draw and nothing on its way out. The window
            // takes itself down, because it is the one being updated and
            // cannot be reached into from outside while it is.
            window.remove_window();
            let display = self.display;
            let _ = self.surfaces.update(cx, |surfaces, _| surfaces.gone(display));
            return div().into_any_element();
        }

        // What each toast is given follows what it last asked for.
        for toast in self.toasts.iter_mut().filter(|toast| !toast.leaving) {
            let natural = toast.natural.get();
            if natural > 0. && (natural - toast.height.target()).abs() > 0.5 {
                let first = toast.height.target() == 0.;
                toast.height.go(natural, if first { GROW } else { FOLD }, Curve::Settle);
            }
        }
        if self.moving() {
            window.request_animation_frame();
        }

        self.boxes.borrow_mut().clear();
        let (boxes, told) = (self.boxes.clone(), self.told.clone());
        let column = cx.weak_entity();
        let (moved, let_go) = (column.clone(), column);

        // A centre shows one avatar per group. A closed centre should keep
        // none of the history decoded, even during a steady stream of toasts.
        let mut shown = self.pictures_changed.then(Vec::new);
        let centre = self.centre.drawn.then(|| self.centre(cx, shown.as_mut()));
        if let Some(mut shown) = shown {
            shown.extend(self.toasts.iter().flat_map(|toast| parts::pictures(&toast.notif.image, &toast.notif.app_icon)));
            self.pictures.keep_only(shown, window, cx);
            self.pictures_changed = false;
        }

        let toasts: Vec<AnyElement> = self.toasts.iter().map(|toast| self.toast(toast, cx)).collect();
        let waiting = self.waiting;

        rsx! {
            <div class="relative size-full" font_family={theme::FONT} image_cache={self.pictures.cache()}>
                <div class="absolute flex flex-col" top={px(6.)} right={px(12.)} w={TOAST}>
                    {...toasts}
                    {...(waiting > 0).then(|| rsx! {
                        <div class="flex flex-none justify-end">
                            <div
                                class="flex-none py-[4px] px-[11px] rounded-full"
                                bg={theme::panel()}
                                text_size={px(12.)}
                                text_color={theme::text_dim()}
                            >
                                {format!("{waiting} more waiting")}
                            </div>
                        </div>
                    })}
                </div>
                {...centre}
                {pointer::see_out()}
                // Last, so that everything above has said where it is.
                <canvas
                    class="absolute size-full"
                    prepaint={move |_, window: &mut Window, _: &mut App| {
                        let boxes = boxes.borrow();
                        if *boxes != *told.borrow() {
                            window.set_input_region(Some(&boxes));
                            told.borrow_mut().clone_from(&boxes);
                        }
                    }}
                    paint={move |_, _, window: &mut Window, _: &mut App| {
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble && event.dragging() {
                                let _ = moved.update(cx, |column, cx| column.dragged(event.position, cx));
                            }
                        });
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                let _ = let_go.update(cx, |column, cx| column.released(cx));
                            }
                        });
                    }}
                />
            </div>
        }
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cae_core::notifs::Action;

    #[test]
    fn progress_reuses_text_but_a_replacement_can_change_everything_at_once() {
        let mut notif = Notification {
            id: 7,
            time: 123,
            summary: "Downloading".into(),
            body: "<b>File</b>".into(),
            progress: Some(5),
            popup: true,
            ..Default::default()
        };
        let mut toast = Toast::arriving(&Arc::new(notif.clone()), true);
        let original = Rc::clone(&toast.message);
        notif.progress = Some(90);
        toast.refresh(&Arc::new(notif.clone()));
        assert!(Rc::ptr_eq(&original, &toast.message));
        assert_eq!(toast.notif.progress, Some(90));

        notif.summary = "Complete".into();
        notif.body = "Ready<br>to open".into();
        notif.progress = None;
        notif.actions.push(Action { identifier: "open".into(), text: "Open".into() });
        notif.image = "/tmp/photo".into();
        toast.refresh(&Arc::new(notif.clone()));
        assert!(toast.expanded);
        assert_eq!(toast.notif.progress, None);
        assert_eq!(toast.notif.image, notif.image);
        assert_eq!(toast.notif.actions, notif.actions);
        assert_eq!(toast.message.summary.as_str(), "Complete");
        assert_eq!(toast.message.preview().as_str(), "Ready to open");
        assert_eq!(original.preview().as_str(), "File");
    }
}
