//! The same renderer supplies a bar on every output and the static swatches
//! in Settings. It measures in logical pixels and never samples the desktop.

use std::cell::Cell;
use std::rc::Rc;

use cae_core::logo::{VisualColour, VisualMode, Visualiser as Style};
use cae_core::spectrum::{BARS, Bands};
use gpui::{
    App, Bounds, Context, Hsla, IntoElement, PathBuilder, Pixels, Render, Size, Styled, Window, canvas, fill,
    linear_color_stop, linear_gradient, point, px,
};

use crate::feeds::{Feed, Feeds, Spectrum};
use crate::theme;
use crate::ui::{lock, rsx};

/// Measure actual spacers during the strip's layout. The visualiser is
/// still a separate cached sibling, so a beat never lays out the strip.
#[derive(Clone, Default)]
pub(super) struct Space(Rc<Cell<Spans>>);

#[derive(Clone, Copy, Default)]
struct Spans {
    last: Option<Bounds<Pixels>>,
    widest: Option<Bounds<Pixels>>,
}

impl Space {
    pub fn reset(&self) {
        self.0.set(Spans::default());
    }

    pub fn include(&self, mut bounds: Bounds<Pixels>) {
        let mut spans = self.0.get();
        if let Some(last) = spans.last {
            let gap = bounds.origin.x - last.origin.x - last.size.width;
            if gap >= px(0.) && gap <= theme::GAP + px(1.) {
                bounds.origin.x = last.origin.x;
                bounds.size.width += last.size.width + gap;
            }
        }
        spans.last = Some(bounds);
        if spans.widest.is_none_or(|old| bounds.size.width > old.size.width) {
            spans.widest = Some(bounds);
        }
        self.0.set(spans);
    }

    fn available(&self) -> Option<Bounds<Pixels>> {
        self.0.get().widest.filter(|area| area.size.width >= px(80.))
    }
}

pub struct Visualiser {
    space: Space,
    spectrum: gpui::Entity<Feed<Spectrum>>,
    output: String,
    style: Style,
    /// Whether a fullscreen window has this bar's screen, and the bar with
    /// it: Hyprland goes on asking a hidden bar for frames, and every frame
    /// drawn there is drawn for nobody.
    covered: bool,
}

impl Visualiser {
    pub fn new(output: String, feeds: &Feeds, strip: &gpui::Entity<super::Strip>, cx: &mut Context<Self>) -> Visualiser {
        let space = strip.read(cx).space.clone();
        let layout = cx.observe(strip, |view: &mut Visualiser, _, cx| {
            if !view.style.full_width && !view.covered && view.spectrum.read(cx).value.live {
                cx.notify();
            }
        });
        let audio = cx.observe(&feeds.spectrum, |visualiser: &mut Visualiser, _, cx| {
            if !visualiser.covered {
                cx.notify();
            }
        });
        let coverage = cx.observe(&feeds.hypr, |visualiser: &mut Visualiser, hypr, cx| {
            let covered = hypr.read(cx).value.fullscreen.contains(&visualiser.output);
            if covered != visualiser.covered {
                visualiser.covered = covered;
                cx.notify();
            }
        });
        let covered = feeds.hypr.read(cx).value.fullscreen.contains(&output);
        let style = feeds.settings.read(cx).value.layout.visualiser;
        let watch = cx.observe(&feeds.settings, |view: &mut Visualiser, settings, cx| {
            let style = settings.read(cx).value.layout.visualiser;
            if view.style != style {
                view.style = style;
                cx.notify();
            }
        });
        cx.on_release(move |_, _| drop((audio, coverage, watch, layout))).detach();
        Visualiser { space, spectrum: feeds.spectrum.clone(), output, covered, style }
    }
}

/// Keeps the spectrum recorded only while some bar that shows it can be
/// seen: the entry is on, the session is not locked, and not every screen
/// has a fullscreen window over its bar.
pub fn keep_wanted(cx: &mut App, feeds: &Feeds) {
    fn follow(feeds: &Feeds, cx: &mut App) {
        let layout = &feeds.settings.read(cx).value.layout;
        feeds.spectrum_wanted.set_fps(layout.visualiser.fps);
        let shown = layout.entries.iter().any(|entry| entry == "visualiser");
        let hypr = &feeds.hypr.read(cx).value;
        // No names at all is a compositor that does not say, which is no
        // reason to think the bar hidden.
        let in_view = hypr.outputs.is_empty() || hypr.outputs.iter().any(|output| !hypr.fullscreen.contains(output));
        feeds.spectrum_wanted.set(shown && in_view && !lock::is_locked(cx));
    }

    follow(feeds, cx);
    let watched = feeds.clone();
    cx.observe(&feeds.settings, move |_, cx| follow(&watched, cx)).detach();
    let watched = feeds.clone();
    cx.observe(&feeds.hypr, move |_, cx| follow(&watched, cx)).detach();
    let watched = feeds.clone();
    lock::observe(cx, move |cx| follow(&watched, cx));
}

impl Render for Visualiser {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let spectrum = self.spectrum.clone();
        let space = self.space.clone();
        let style = self.style;
        let covered = self.covered;
        rsx! {
            <canvas
                class="size-full"
                prepaint={|_, _, _| ()}
                paint={move |bounds, _, window, cx| {
                    let frame = &spectrum.read(cx).value;
                    if frame.live && !covered {
                        if let Some(area) = space.available().filter(|_| !style.full_width) {
                            paint(&frame.bars, style, area, window);
                        } else {
                            // If no spacer fits, use the whole pill. Protect
                            // the contrast of labels sitting above the sound.
                            let dim = Style { opacity: style.opacity / 2, full_width: true, ..style };
                            paint(&frame.bars, dim, bounds, window);
                        }
                    }
                }}
            />
        }
    }
}

/// A fixed chord for comparison, even while capture is off. Only the bar
/// subscribes to audio, so Settings can stay open without following the beat.
pub(in crate::ui) fn preview(mut style: Style) -> impl IntoElement {
    const SAMPLE: Bands = [
        220, 244, 211, 165, 171, 106, 52, 33, 72, 152, 174, 143, 88, 44,
        46, 101, 172, 201, 140, 62, 47, 81, 102, 68, 34, 79, 58, 18,
    ];
    style.density = 18;
    style.height = 88;
    style.opacity = 94;
    rsx! {
        <canvas
            class="size-full"
            prepaint={|_, _, _| ()}
            paint={move |bounds, _, window, _| paint(&SAMPLE, style, bounds, window)}
        />
    }
}

/// Interpolate the measured spectrum from bass in the middle to treble on
/// both sides. Pool peaks when several bands share a column, so a narrow
/// layout never loses a note between samples.
fn level(bands: &Bands, index: usize, count: usize) -> f32 {
    if count < BARS {
        let start = index * BARS / count;
        let end = (index + 1) * BARS / count;
        return f32::from(*bands[start..end].iter().max().unwrap()) / 255.;
    }
    let position = (index * (BARS - 1)) as f32 / (count - 1) as f32;
    let left = position as usize;
    let a = f32::from(bands[left]);
    let b = f32::from(bands[(left + 1).min(BARS - 1)]);
    (a + (b - a) * (position - left as f32)) / 255.
}

fn colours(style: Style) -> (Hsla, Hsla) {
    match style.colour {
        VisualColour::White => (theme::white(1.), theme::white(1.)),
        VisualColour::Accent => (theme::accent_ink(), theme::accent()),
        VisualColour::Blend => {
            // Generated schemes can have almost identical primary and
            // tertiary colours. Use a neighbouring hue for a visible blend.
            let accent = theme::accent();
            let tip = Hsla { h: (accent.h + 0.84).fract(), s: accent.s.max(0.65), l: 0.76, a: 1. };
            (tip, accent)
        }
    }
}

fn paint(bands: &Bands, style: Style, bounds: Bounds<Pixels>, window: &mut Window) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width < 8. || height < 4. {
        return;
    }
    // Reserve the curved end caps. A small inset separates the display
    // from the bottom rim and keeps strokes inside the pill.
    let inset = (height * 0.5).min(width * 0.08);
    let width = width - 2. * inset;
    let x = bounds.origin.x + px(inset);
    let y = bounds.origin.y + px(height * 0.5);
    let max = (height - 4.) * f32::from(style.height) / 100.;
    let alpha = f32::from(style.opacity) / 100.;
    let (tip, base) = colours(style);
    let side = style.density.min((width / 5.) as usize).max(2);
    let count = side * 2 - 1;
    let at = |i: usize| {
        let distance = i.abs_diff(side - 1);
        let sample = level(bands, distance, side);
        // Soften the ends without discarding the outer treble bands.
        let edge = (side - distance) as f32 / (side as f32 * 0.10);
        sample * edge.min(1.)
    };

    let floor = if style.full_width { y + px(height * 0.5 - 2.) } else { y + px(max * 0.5) };
    if matches!(style.mode, VisualMode::Wave | VisualMode::Ribbon) {
        let ribbon = style.mode == VisualMode::Ribbon;
        let strength = f32::from(*bands.iter().max().unwrap()) / 255.;
        if strength * max < 0.5 {
            return;
        }
        let centre = if ribbon { y } else { floor };
        let scale = if ribbon { max * 0.5 } else { max };
        let step = width / (count - 1) as f32;
        // A quadratic through each pair of midpoints has continuous
        // tangents and cannot overshoot either neighbouring peak.
        let pos = |i: usize, sign: f32| point(x + px(step * i as f32), centre - px(at(i) * scale * sign));
        let trace = |path: &mut PathBuilder, sign: f32, reverse: bool| {
            let index = |i: usize| if reverse { count - 1 - i } else { i };
            let mut here = pos(index(0), sign);
            for i in 1..count {
                let next = pos(index(i), sign);
                path.curve_to(point((here.x + next.x) * 0.5, (here.y + next.y) * 0.5), here);
                here = next;
            }
            path.line_to(here);
        };
        let mut wash = PathBuilder::fill();
        wash.move_to(pos(0, 1.));
        trace(&mut wash, 1., false);
        if ribbon {
            wash.line_to(pos(count - 1, -1.));
            trace(&mut wash, -1., true);
        } else {
            wash.line_to(point(x + px(width), centre));
            wash.line_to(point(x, centre));
        }
        wash.close();
        if let Ok(path) = wash.build() {
            window.paint_path(path, linear_gradient(
                if ribbon { 90. } else { 180. },
                linear_color_stop(tip.opacity(alpha * 0.88), 0.),
                linear_color_stop(base.opacity(alpha * if ribbon { 0.78 } else { 0.13 }), 1.),
            ));
        }
        if !ribbon {
            let mut crest = PathBuilder::stroke(px(1.5));
            crest.move_to(pos(0, 1.));
            trace(&mut crest, 1., false);
            if let Ok(path) = crest.build() {
                window.paint_path(path, tip.opacity(alpha * (strength * 6.).min(1.)));
            }
        }
        return;
    }

    // One layer for all non-overlapping quads. This avoids a scene tree
    // search per column. The dot grid has at most five rows.
    window.paint_layer(bounds, |window| {
        let pitch = width / count as f32;
        let thick = (pitch * 0.62).min(12.);
        let gradient = linear_gradient(
            180.,
            linear_color_stop(tip.opacity(alpha), 0.),
            linear_color_stop(base.opacity(alpha * 0.38), 1.),
        );
        let rows = (max / 5.).round().clamp(1., 5.);
        let gap = max / rows;
        let dot = (gap * 0.74).min(pitch * 0.78);
        let dots = if style.mode == VisualMode::Dots {
            std::array::from_fn(|i| crate::ui::controls::mix(base, tip, (i as f32 + 1.) / rows))
        } else {
            [base; 5]
        };
        let quad = |window: &mut Window, mid, top, w: f32, h: f32| {
            let rect = Bounds::new(point(mid - px(w * 0.5), top), Size::new(px(w), px(h)));
            window.paint_quad(fill(rect, gradient).corner_radii(px(w.min(h) * 0.5)));
        };
        for i in 0..count {
            let mid = x + px((i as f32 + 0.5) * pitch);
            let tall = max * at(i);
            if tall < 0.5 {
                continue;
            }
            match style.mode {
                VisualMode::Bars => quad(window, mid, floor - px(tall), thick, tall),
                VisualMode::Mirror => {
                    let w = (pitch * 0.43).min(7.);
                    quad(window, mid, y - px(tall * 0.5), w, tall);
                }
                VisualMode::Dots => {
                    for (row, shade) in dots.iter().enumerate().take((tall / gap).ceil() as usize) {
                        let amount = (tall / gap - row as f32).min(1.);
                        let top = floor - px(row as f32 * gap + dot);
                        let rect = Bounds::new(point(mid - px(dot * 0.5), top), Size::new(px(dot), px(dot)));
                        window.paint_quad(fill(rect, shade.opacity(alpha * amount)).corner_radii(px(dot * 0.5)));
                    }
                }
                VisualMode::Classic => {
                    let w = 2_f32.min(pitch * 0.7);
                    let rect = Bounds::new(point(mid - px(w * 0.5), floor - px(tall)), Size::new(px(w), px(tall)));
                    let shade = if style.colour == VisualColour::Blend {
                        crate::ui::controls::mix(base, tip, tall / max)
                    } else { tip };
                    window.paint_quad(fill(rect, shade.opacity(alpha)));
                }
                VisualMode::Wave | VisualMode::Ribbon => unreachable!(),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_spacers_form_one_region_and_never_cross_a_control() {
        let space = Space::default();
        let rect = |x, w| Bounds::new(point(px(x), px(0.)), Size::new(px(w), px(38.)));
        space.include(rect(20., 60.));
        assert!(space.available().is_none());
        space.include(rect(86., 60.));
        space.include(rect(205., 110.));
        assert_eq!(space.available(), Some(rect(20., 126.)));
        space.reset();
        assert!(space.available().is_none());
    }

    #[test]
    fn narrow_displays_keep_every_peak() {
        for side in 2..BARS {
            for band in 0..BARS {
                let mut bands = [0; BARS];
                bands[band] = 255;
                assert!((0..side).any(|i| level(&bands, i, side) == 1.));
            }
        }
    }

    #[test]
    fn interpolated_levels_preserve_endpoints_and_stay_bounded() {
        let bands = std::array::from_fn(|i| if i % 2 == 0 { 0 } else { 255 });
        for count in BARS..=120 {
            assert_eq!(level(&bands, 0, count), 0.);
            assert_eq!(level(&bands, count - 1, count), 1.);
            assert!((0..count).all(|i| (0.0..=1.0).contains(&level(&bands, i, count))));
        }
    }
}
