//! Map between preview and compositor coordinates. Pass enabled neighbours
//! to the core snap calculation in their original order.

use cae_core::monitors::{self, Monitor, Placed};
use gpui::{Bounds, Pixels, Point};

use super::{CANVAS, CANVAS_PAD};
use crate::ui::settings::rows::COLUMN;

/// The fit depends on the monitor layout. Scrolling only moves the canvas.
#[derive(Clone, Copy, Default)]
pub(super) struct Transform {
    canvas: Point<Pixels>,
    pub scale: f32,
    pub origin: (f32, f32),
}

impl Transform {
    pub fn fit(monitors: &[Monitor]) -> Self {
        let (left, top, right, bottom) = monitors
            .iter()
            .map(Monitor::placed)
            .map(|p| (p.x, p.y, p.x + p.w, p.y + p.h))
            .reduce(|(l, t, r, b), (x1, y1, x2, y2)| (l.min(x1), t.min(y1), r.max(x2), b.max(y2)))
            .unwrap_or((0, 0, 1, 1));
        let (left, top) = (left as f32, top as f32);
        let (across, down) = (right as f32 - left, bottom as f32 - top);
        let (width, height) = (f32::from(COLUMN), f32::from(CANVAS));
        let scale = ((width - CANVAS_PAD * 2.) / across).min((height - CANVAS_PAD * 2.) / down).min(0.16);
        let origin = ((width - across * scale) / 2. - left * scale, (height - down * scale) / 2. - top * scale);
        Self { scale, origin, canvas: Point::default() }
    }

    pub fn on_canvas(self, bounds: Bounds<Pixels>) -> Self {
        Self { canvas: bounds.origin, ..self }
    }

    pub fn pointer(self, position: Point<Pixels>) -> (f32, f32) {
        let x = f32::from(position.x - self.canvas.x);
        let y = f32::from(position.y - self.canvas.y);
        ((x - self.origin.0) / self.scale, (y - self.origin.1) / self.scale)
    }
}

/// Keep where the pointer took hold across a display reload. Only the
/// current size and the other enabled displays affect the next snap.
pub(super) struct Drag {
    pub name: String,
    held_at: (f32, f32),
    pub start: (i64, i64),
    pub now: (i64, i64),
    panel: Option<Placed>,
    neighbours: Vec<Placed>,
}

impl Drag {
    pub fn begin(name: String, at: (f32, f32), monitors: &[Monitor]) -> Option<Self> {
        let monitor = monitors.iter().find(|monitor| monitor.name == name && !monitor.disabled)?;
        let start = (monitor.x, monitor.y);
        let mut drag = Self {
            name,
            held_at: (at.0 - start.0 as f32, at.1 - start.1 as f32),
            start,
            now: start,
            panel: None,
            neighbours: Vec::with_capacity(monitors.len() - 1),
        };
        drag.reload(monitors);
        Some(drag)
    }

    pub fn reload(&mut self, monitors: &[Monitor]) {
        self.panel = monitors.iter().find(|monitor| monitor.name == self.name).map(Monitor::placed);
        self.neighbours.clear();
        self.neighbours.extend(
            monitors.iter().filter(|monitor| monitor.name != self.name && !monitor.disabled).map(Monitor::placed),
        );
    }

    pub fn move_to(&mut self, at: (f32, f32)) -> bool {
        let Some(panel) = self.panel else { return false };
        let wanted = ((at.0 - self.held_at.0) as i64, (at.1 - self.held_at.1) as i64);
        let next = monitors::settle(panel, self.start, wanted, &self.neighbours);
        if next == self.now {
            return false;
        }
        self.now = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn panel(name: &str, x: i64) -> Monitor {
        Monitor { name: name.into(), x, width: 1920, height: 1080, scale: 1., ..Monitor::default() }
    }

    #[test]
    fn a_scrolled_preview_centres_the_full_scaled_and_rotated_layout() {
        let left = Monitor {
            y: -100, width: 1200, height: 1920, scale: 1.5, transform: 1, ..panel("left", -1280)
        };
        let right = Monitor { disabled: true, ..panel("right", 0) };
        let fit = Transform::fit(&[left, right]);
        let canvas = Bounds::new(point(px(84.), px(-22.)), size(COLUMN, CANVAS));
        let (x, y) = fit.on_canvas(canvas).pointer(canvas.center());
        // The layout spans -1280 to 1920 and -100 to 1080. The disabled
        // panel still has a tile in the preview.
        assert!((x - 320.).abs() < 0.001 && (y - 490.).abs() < 0.001);
        assert_eq!(fit.scale, 0.16);
    }

    #[test]
    fn every_drag_step_uses_the_same_snap_rules_and_skips_disabled_neighbours() {
        let screens = [
            panel("left", 0),
            panel("moving", 1920),
            Monitor { disabled: true, ..panel("off", 3840) },
            panel("right", 5760),
        ];
        assert!(Drag::begin("off".into(), (0., 0.), &screens).is_none());
        let mut drag = Drag::begin("moving".into(), (2020., 50.), &screens).unwrap();
        let others = [screens[0].placed(), screens[3].placed()];
        for x in (-1000..8500).step_by(7) {
            let at = (x as f32 + 100.75, 224.75);
            let wanted = ((at.0 - 100.) as i64, (at.1 - 50.) as i64);
            let expected = monitors::settle(screens[1].placed(), (1920, 0), wanted, &others);
            let changed = expected != drag.now;
            assert_eq!(drag.move_to(at), changed);
            assert_eq!(drag.now, expected);
        }
    }

    #[test]
    fn a_reload_updates_snap_geometry_without_losing_the_grab_offset() {
        let mut left = panel("left", 0);
        let mut moving = panel("moving", 1920);
        let mut drag = Drag::begin("moving".into(), (2020., 50.), &[left.clone(), moving.clone()]).unwrap();
        left.width = 1600;
        moving.width = 1440;
        moving.x = 1600;
        drag.reload(&[moving.clone(), left.clone()]);
        assert!(drag.move_to((1600., 251.)));
        assert_eq!(drag.now, (1600, 200));
        assert_eq!(drag.start, (1920, 0));
        assert_eq!(drag.panel, Some(moving.placed()));

        drag.reload(&[left]);
        assert!(!drag.move_to((0., 0.)));
        assert_eq!(drag.now, (1600, 200));
        drag.reload(&[moving]);
        assert!(drag.move_to((150., 80.)));
        assert_eq!(drag.now, (50, 30));
    }
}
