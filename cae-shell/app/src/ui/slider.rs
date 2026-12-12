//! Shared drag handling for horizontal sliders and the vertical OSD bars.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    App, Bounds, DispatchPhase, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    Styled, Window, canvas, div, point, prelude::*, px, relative,
};

use crate::theme;
use crate::ui::rsx;

/// The thumb overhangs its track at the ends. Preserve the pointer travel
/// and vertical hit area independently of the width of the thumb.
const INSET: Pixels = px(6.);
const THUMB: Pixels = px(16.);

/// The same state survives a redraw and is shared by the three pointer
/// handlers. Each drag owns the wait for the real reading to catch up.
#[derive(Clone, Default)]
pub struct Slide(Rc<Drag>);

#[derive(Default)]
struct Drag {
    dragging: Cell<bool>,
    held: Cell<Option<i64>>,
    release: Cell<Option<gpui::Task<()>>>,
    writes: Arc<Mutex<Writes>>,
}

#[derive(Default)]
struct Writes {
    running: bool,
    pending: Option<Box<dyn FnOnce() + Send>>,
}

impl Drag {
    fn begin(&self) {
        // A quick second drag must not be cleared by the first release.
        self.release.take();
        self.dragging.set(true);
    }

    fn put(&self, fraction: f32, (lowest, highest): (i64, i64)) -> Option<i64> {
        let value = lowest + (fraction.clamp(0., 1.) * (highest - lowest) as f32).round() as i64;
        (self.held.replace(Some(value)) != Some(value)).then_some(value)
    }

    /// Only absolute values can supersede each other. Keep the destination
    /// with the value (notably the track ID when seeking). The worker owns
    /// the queue so closing the view cannot cancel the final write.
    fn schedule(&self, write: impl FnOnce() + Send + 'static) -> Option<impl FnOnce() + Send + 'static> {
        let mut writes = self.writes.lock().unwrap();
        if writes.running {
            writes.pending = Some(Box::new(write));
            return None;
        }
        writes.running = true;
        let queue = self.writes.clone();
        Some(move || {
            write();
            loop {
                let next = {
                    let mut writes = queue.lock().unwrap();
                    let Some(next) = writes.pending.take() else {
                        writes.running = false;
                        return;
                    };
                    next
                };
                next();
            }
        })
    }
}

impl Slide {
    /// The number and thumb must agree even while the machine catches up.
    pub fn showing(&self, reported: i64) -> i64 {
        self.0.held.get().unwrap_or(reported)
    }

    pub(super) fn dragging(&self) -> bool {
        self.0.dragging.get()
    }

    /// The caller supplies its hit area and direction. Track values are
    /// whole numbers, so pointer motion within a step needs no command.
    pub(super) fn listen(
        &self,
        window: &mut Window,
        target: Bounds<Pixels>,
        range: (i64, i64),
        fraction: impl Fn(Point<Pixels>) -> f32 + Copy + 'static,
        set: impl Fn(i64) + Clone + Send + 'static,
    ) {
        let put = move |drag: &Drag, position, window: &mut Window, cx: &mut App| {
            if let Some(value) = drag.put(fraction(position), range) {
                let set = set.clone();
                if let Some(run) = drag.schedule(move || set(value)) {
                    cx.background_spawn(async move { run() }).detach();
                }
                window.refresh();
            }
        };
        window.on_mouse_event({
            let (drag, put) = (self.0.clone(), put.clone());
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && target.contains(&event.position) {
                    drag.begin();
                    put(&drag, event.position, window, cx);
                }
            }
        });
        window.on_mouse_event({
            let drag = self.0.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && drag.dragging.get() && event.dragging() {
                    put(&drag, event.position, window, cx);
                }
            }
        });
        window.on_mouse_event({
            let drag = self.0.clone();
            move |_: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !drag.dragging.replace(false) {
                    return;
                }
                // A weak reference lets the pane drop this timer on close.
                let (waiting, handle) = (Rc::downgrade(&drag), window.window_handle());
                drag.release.set(Some(cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                    if let Some(drag) = waiting.upgrade() {
                        drag.held.set(None);
                        let _ = handle.update(cx, |_, window, _| window.refresh());
                    }
                })));
            }
        });
    }
}

/// A track from `lowest` to `highest`. The thumb follows every step while
/// the blocking setter catches up to the latest whole value.
pub fn slider(
    slide: &Slide,
    level: i64,
    (lowest, highest): (i64, i64),
    set: impl Fn(i64) + Clone + Send + 'static,
) -> impl IntoElement {
    let shown = slide.showing(level).clamp(lowest, highest);
    let along = (shown - lowest) as f32 / (highest - lowest).max(1) as f32;
    let slide = slide.clone();

    let listen = move |travel: Bounds<Pixels>, window: &mut Window| {
        // Include the ends of the thumb without reaching into adjacent rows.
        let target = Bounds::from_corners(
            point(travel.left() - THUMB / 2., travel.top() - INSET),
            point(travel.right() + THUMB / 2., travel.bottom() + INSET),
        );
        slide.listen(window, target, (lowest, highest),
            move |position| (position.x - travel.left()) / travel.size.width,
            set,
        );
    };

    rsx! {
        <div class="relative flex flex-none items-center h-[16px] cursor-pointer">
            <div class="flex-1 h-[5px] rounded-full" bg={theme::white(0.16)}>
                <div class="h-full rounded-full" w={relative(along)} bg={theme::accent()} />
            </div>
            <div class="absolute h-full" left={INSET} right={INSET}>
                <canvas
                    class="absolute size-full"
                    prepaint={|_, _, _| ()}
                    paint={move |travel, _, window, _| listen(travel, window)}
                />
                <div
                    class="absolute h-full rounded-full"
                    w={THUMB}
                    left={relative(along)}
                    ml={-THUMB / 2.}
                    bg={theme::text()}
                    shadow={theme::thumb_shadow()}
                />
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_setter_runs_the_final_write_even_after_close() {
        let drag = Drag::default();
        let (sent, received) = std::sync::mpsc::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        let first = sent.clone();
        let worker = drag.schedule(move || {
            first.send(0).unwrap();
            wait.recv().unwrap();
        }).unwrap();
        let thread = std::thread::spawn(worker);
        assert_eq!(received.recv().unwrap(), 0);
        for value in 1..=100 {
            let sent = sent.clone();
            assert!(drag.schedule(move || sent.send(value).unwrap()).is_none());
        }
        drop(drag);
        drop(sent);
        resume.send(()).unwrap();
        thread.join().unwrap();
        assert_eq!(received.into_iter().collect::<Vec<_>>(), [100]);
    }

    #[test]
    fn sliders_do_not_share_writes_and_idle_workers_can_restart() {
        let (a, b) = (Drag::default(), Drag::default());
        let run = a.schedule(|| {}).unwrap();
        b.schedule(|| {}).unwrap()();
        run();
        a.schedule(|| {}).unwrap()();
    }

    #[test]
    fn only_a_new_whole_value_sends_a_command() {
        let slide = Slide::default();
        let range = (10, 110);
        assert_eq!(slide.showing(50), 50);
        slide.0.begin();
        assert_eq!(slide.0.put(-0.2, range), Some(10));
        assert_eq!(slide.0.put(0.004, range), None);
        assert_eq!(slide.0.put(0.526, range), Some(63));
        assert_eq!(slide.showing(50), 63);
        assert_eq!(slide.0.put(1.2, range), Some(110));
    }

    #[test]
    fn another_drag_drops_the_previous_release_before_accepting_a_value() {
        let slide = Slide::default();
        let previous = slide.clone();
        previous.0.release.set(Some(gpui::Task::ready(())));
        slide.0.begin();
        assert!(previous.0.release.take().is_none());
        assert!(slide.dragging());
        assert_eq!(slide.0.put(0.8, (0, 100)), Some(80));
        assert_eq!(previous.showing(20), 80);
    }
}
