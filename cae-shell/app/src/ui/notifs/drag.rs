//! Pointer gestures shared by notification toasts, groups and rows.

use cae_core::notifs::reason;
use gpui::{Context, Pixels, Point};

use super::column::{Column, FOLD, LEAVE};
use crate::ease::{Curve, Tween};

/// Something in the column that can be dragged: sideways to throw it away,
/// up or down to fold it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum What {
    Toast(u32),
    Row(u32),
    Group(gpui::SharedString),
}

/// A drag in progress.
pub(super) struct Drag {
    what: What,
    /// Where the pointer was at its first move rather than at the press, so
    /// that the first frame of a drag asks for exactly the place the thing
    /// already has.
    grab: Option<Point<Pixels>>,
    width: f32,
    pull: f32,
    folded: bool,
    /// A press that never travelled is a click.
    travelled: bool,
}

#[derive(Debug, PartialEq)]
enum Motion {
    Still,
    Slide,
    Fold(bool),
}

impl Drag {
    fn new(what: What, width: f32) -> Self {
        Self { what, width, grab: None, pull: 0., folded: false, travelled: false }
    }

    fn moved(&mut self, at: Point<Pixels>, fold_after: f32) -> Motion {
        let Some(grab) = self.grab else {
            self.grab = Some(at);
            return Motion::Still;
        };
        let (across, down) = (f32::from(at.x - grab.x), f32::from(at.y - grab.y));
        self.travelled |= across.abs() > 4. || down.abs() > 4.;
        if self.folded {
            return Motion::Still;
        }
        if down.abs() > fold_after && down.abs() > across.abs() * 1.5 {
            self.folded = true;
            self.pull = 0.;
            return Motion::Fold(down > 0.);
        }
        if across == self.pull {
            return Motion::Still;
        }
        self.pull = across;
        Motion::Slide
    }

    fn settle(&self, thrown: bool) -> Option<Tween> {
        // Clicks and vertical folds have no sideways distance to animate.
        if self.pull == 0. {
            return None;
        }
        let mut pull = Tween::still(self.pull);
        if thrown {
            pull.go(self.pull.signum() * self.width * 1.4, LEAVE, Curve::Leave);
        } else {
            pull.go(0., FOLD, Curve::Settle);
        }
        Some(pull)
    }
}

impl Column {
    /// How far sideways something is, from being dragged or from settling
    /// back after it.
    pub(super) fn pulled(&self, what: &What) -> f32 {
        match &self.drag {
            Some(drag) if drag.what == *what => drag.pull,
            _ => self.pulls.get(what).map_or(0., Tween::value),
        }
    }

    // Dragging. Followed on the window rather than on the thing, because for
    // most of a swipe the pointer is nowhere near it, and a release has to
    // end the drag wherever it lands.

    pub(super) fn press(&mut self, what: What, width: f32) {
        self.pulls.remove(&what);
        self.drag = Some(Drag::new(what, width));
    }

    pub(super) fn dragged(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        match drag.moved(at, self.config.expand_threshold as f32) {
            Motion::Still => return,
            Motion::Fold(open) => {
                let what = drag.what.clone();
                self.fold(&what, open);
            }
            Motion::Slide => {}
        }
        cx.notify();
    }

    pub(super) fn released(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        let thrown = drag.pull.abs() > drag.width * self.config.clear_threshold as f32;
        if thrown {
            self.throw(&drag.what, drag.pull < 0.);
        } else if !drag.travelled {
            self.clicked(&drag.what);
        }
        if let Some(pull) = drag.settle(thrown) {
            self.pulls.insert(drag.what, pull);
        }
        cx.notify();
    }

    fn fold(&mut self, what: &What, open: bool) {
        match what {
            What::Toast(id) => {
                if let Some(toast) = self.toasts.iter_mut().find(|toast| toast.notif.id == *id) {
                    toast.expanded = open;
                }
            }
            What::Group(app) => {
                if open {
                    self.centre.unfolded.insert(app.to_string());
                } else {
                    self.centre.unfolded.remove(app.as_str());
                }
            }
            What::Row(_) => {}
        }
    }

    fn throw(&mut self, what: &What, leftwards: bool) {
        let server = &self.feeds.server;
        match what {
            // Off the screen, and into the list: it has been seen, not dealt
            // with.
            What::Toast(id) => {
                if let Some(toast) = self.toasts.iter_mut().find(|toast| toast.notif.id == *id) {
                    toast.leftwards = leftwards;
                }
                server.dismiss_popup(*id);
            }
            What::Row(id) => server.close(*id, reason::DISMISSED),
            What::Group(app) => server.close_app(app),
        }
    }

    /// A press that went nowhere. On a toast with exactly one thing it could
    /// mean, and a config that says so, it means that.
    fn clicked(&mut self, what: &What) {
        let What::Toast(id) = what else { return };
        let Some(toast) = self.toasts.iter().find(|toast| toast.notif.id == *id) else { return };
        if let (true, [only]) = (self.config.action_on_click, toast.notif.actions.as_slice()) {
            self.feeds.server.invoke(*id, &only.identifier);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    #[test]
    fn clicks_and_vertical_folds_do_not_schedule_sideways_animation() {
        let mut drag = Drag::new(What::Toast(42), 400.);
        assert!(drag.settle(false).is_none());
        assert_eq!(drag.moved(point(px(10.), px(10.)), 20.), Motion::Still);
        assert_eq!(drag.moved(point(px(10.), px(20.)), 20.), Motion::Still);
        assert!(drag.travelled);
        assert_eq!(drag.moved(point(px(12.), px(33.)), 20.), Motion::Fold(true));
        assert_eq!(drag.moved(point(px(50.), px(10.)), 20.), Motion::Still);
        assert!(drag.settle(false).is_none());
    }

    #[test]
    fn sideways_swipes_settle_back_or_leave_in_the_direction_of_travel() {
        for side in [-1., 1.] {
            let mut drag = Drag::new(What::Row(42), 400.);
            drag.moved(point(px(0.), px(0.)), 20.);
            assert_eq!(drag.moved(point(px(side * 230.), px(25.)), 20.), Motion::Slide);
            assert_eq!(drag.moved(point(px(side * 230.), px(18.)), 20.), Motion::Still);
            assert_eq!(drag.settle(false).unwrap().target(), 0.);
            assert_eq!(drag.settle(true).unwrap().target(), side * 560.);
        }
    }
}
