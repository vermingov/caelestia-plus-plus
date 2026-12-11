//! What cae looks like, as numbers.
//!
//! Dark surfaces keep text legible over a wallpaper. Active controls,
//! selected rows and progress pick up the user's colours from scheme.json.

use std::cell::RefCell;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime};

use gpui::{Background, BoxShadow, FontFeatures, Hsla, Pixels, hsla, linear_color_stop, linear_gradient, px, rgba};

/// The pill's own height, and the gap above it. The bar's surface is exactly
/// the two together: popouts are windows of their own, so nothing taller has
/// to be reserved for them.
pub const PILL: Pixels = px(38.);
pub const FLOAT: Pixels = px(12.);

pub const PILL_RADIUS: Pixels = px(8.);
/// A panel's corners: rounder than a pill's, because it is a bigger thing.
pub const RADIUS: Pixels = px(16.);
pub const GAP: Pixels = px(6.);

pub const FONT: &str = "Rubik";
pub const SYMBOLS: &str = "Material Symbols Rounded";

/// Figures all one width, for anything that counts. Rubik's are their natural
/// widths unless asked, and a one is two thirds of a zero: a clock set in
/// them shuffles sideways every minute, and a percentage drags its
/// neighbours about.
pub fn tabular() -> FontFeatures {
    static TABULAR: LazyLock<FontFeatures> = LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".to_string(), 1)])));
    TABULAR.clone()
}

/// White at some strength, which is what nearly everything here is.
pub fn white(alpha: f32) -> Hsla {
    hsla(0., 0., 1., alpha)
}

/// Black at some strength, for the one thing that darkens rather than
/// lightens: what is not being chosen from.
pub fn black(alpha: f32) -> Hsla {
    hsla(0., 0., 0., alpha)
}

pub fn text() -> Hsla {
    white(0.96)
}

pub fn text_dim() -> Hsla {
    white(0.72)
}

pub fn text_faint() -> Hsla {
    white(0.55)
}

/// GPUI paints on the UI thread. Keep converted colours there and check
/// the timestamp at most once per 400ms of drawing.
fn coloured(key: &str, fallback: u32) -> Hsla {
    thread_local! {
        static KEPT: RefCell<Palette> = RefCell::new(Palette::read(cae_core::scheme::modified()));
    }
    KEPT.with_borrow_mut(|palette| {
        if palette.checked.elapsed() >= Duration::from_millis(400) {
            let modified = cae_core::scheme::modified();
            if palette.modified != modified || modified.is_none() || palette.values.is_empty() {
                *palette = Palette::read(modified);
            } else {
                palette.checked = Instant::now();
            }
        }
        palette.values.get(key).copied().unwrap_or_else(|| rgba(fallback).into())
    })
}

struct Palette {
    checked: Instant,
    modified: Option<SystemTime>,
    values: std::collections::HashMap<String, Hsla>,
}

impl Palette {
    fn read(modified: Option<SystemTime>) -> Palette {
        Palette {
            checked: Instant::now(),
            modified,
            values: cae_core::scheme::colours()
                .into_iter()
                .filter_map(|(name, hex)| {
                    let hex = hex.strip_prefix('#').unwrap_or(&hex);
                    u32::from_str_radix(hex, 16).ok().map(|rgb| (name, rgba(rgb << 8 | 0xff).into()))
                })
                .collect(),
        }
    }
}

pub fn accent_tint(alpha: f32) -> Hsla {
    accent().opacity(alpha)
}

/// The one colour, and it is the scheme's own. Used for the logo, the focused
/// workspace and the dials, so that when it appears it means something.
pub fn accent() -> Hsla {
    coloured("primary", 0xff5449ff)
}

/// Amber, and not the scheme's: a warning that turned the scheme's own
/// colour would stop reading as a warning on half of them.
pub fn warn() -> Hsla {
    rgba(0xf5a25dff).into()
}

pub fn alert() -> Hsla {
    coloured("tertiary", 0xff8a80ff)
}

/// The ink on the accent: the focused workspace's number.
pub fn on_accent() -> Hsla {
    coloured("onPrimary", 0x1a0d0cff)
}

/// The pill's surface. Denser than it would be over a compositor blur,
/// because there is none behind this surface: at this alpha it still takes
/// the colour of what is behind it without turning to soup over a busy
/// wallpaper.
pub fn face() -> Background {
    linear_gradient(180., linear_color_stop(rgba(0x21232bf2), 0.), linear_color_stop(rgba(0x181a21f2), 1.))
}

/// The bar ends at the pill's bottom edge. Only an inset fits there.
pub fn face_shadows() -> Vec<BoxShadow> {
    edge(0.08)
}

/// A panel's surface: the pill's own glass, lit from one corner.
pub fn panel() -> Background {
    linear_gradient(160., linear_color_stop(rgba(0x24262ff2), 0.), linear_color_stop(rgba(0x191b22f5), 1.))
}

/// GPUI draws the Gaussian out to three blur radii beyond the spread.
/// Even the notification column has room for these 20px beside the panel
/// and 4px above it. A wider shadow ends at a visible rectangular cut.
fn panel_shadow() -> BoxShadow {
    BoxShadow::new(px(0.), px(16.), black(0.5)).blur_radius(px(10.)).spread_radius(px(-10.))
}

/// One soft shadow and a single rim separate a panel from its backdrop.
pub fn panel_shadows() -> Vec<BoxShadow> {
    vec![panel_shadow(), rim()]
}

/// A hairline drawn just inside an edge, in white at some strength: what
/// marks a filled thing off from the glass it sits on.
pub fn edge(alpha: f32) -> Vec<BoxShadow> {
    edge_in(white(alpha))
}

pub fn edge_in(colour: Hsla) -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.), px(0.), colour).spread_radius(px(1.)).inset()]
}

/// What lifts a slider's thumb off its track.
pub fn thumb_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.5)).blur_radius(px(4.))]
}

/// The launcher's pane: the same glass as a panel's, thinner, because it is
/// over a blur the compositor makes for it and a panel is not.
pub fn pane() -> Background {
    linear_gradient(155., linear_color_stop(rgba(0x24262fe3), 0.), linear_color_stop(rgba(0x171920e8), 1.))
}

/// The short blend at the top of a drawer, over the glass and under the
/// contents.
///
/// A drawer is the same glass as the quick menu — the same colour, the same
/// blur behind it — because they are the same kind of thing and a darker one
/// hanging off the bar looked like neither. But that glass begins at its
/// light end, and the bar's has just finished at its dark one, so meeting it
/// straight puts a step across the join in the wrong direction.
///
/// So the first inch of the drawer is the colour the bar ended on, fading out
/// into the glass underneath. The join has nothing to see and the rest is the
/// quick menu's material.
pub fn join() -> Background {
    linear_gradient(180., linear_color_stop(rgba(0x181a21f2), 0.), linear_color_stop(rgba(0x181a2100), 1.))
}

/// How deep that blend runs.
pub const JOIN: Pixels = px(64.);

/// A drawer's shadow, and not one pixel of it above the drawer's own top edge.
///
/// This surface is an overlay and the bar is not, so it is drawn over the
/// bar. A shadow reaching upward would paint a dark band across the join.
///
/// Each is offset by its full reach so it falls entirely below the join.
/// The dashboard has 48px of room below it.
pub fn hanging_shadows() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(22.), black(0.5)).blur_radius(px(12.)).spread_radius(px(-14.)),
        BoxShadow::new(px(0.), px(6.), black(0.42)).blur_radius(px(4.)).spread_radius(px(-6.)),
    ]
}

/// A window's surface: the same glass again, and the densest of the three.
/// A window is read for minutes rather than glanced at, over whatever happens
/// to be behind it, and with no promise of a blur: the compositor turns that
/// off on battery.
pub fn window() -> Background {
    linear_gradient(160., linear_color_stop(rgba(0x1d1f27fa), 0.), linear_color_stop(rgba(0x15171dfc), 1.))
}

fn rim() -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), white(0.09)).spread_radius(px(1.)).inset()
}

/// The wide shadow has room to fade on a full-screen surface.
pub fn pane_shadows() -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.), px(12.), black(0.48)).blur_radius(px(22.)).spread_radius(px(-6.)), rim()]
}

/// The OSD, utilities and clock have their own close-fitting surfaces.
pub fn compact_pane_shadows() -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.), px(5.), black(0.5)).blur_radius(px(9.)).spread_radius(px(-4.)), rim()]
}

/// A flat selection moves inside the clipped list.
pub fn highlight() -> Background {
    accent_tint(0.15).into()
}

/// Keep the selection inside the thumbnail even at the ends of the strip.
pub fn tile_lifted() -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.), px(0.), accent()).spread_radius(px(2.)).inset()]
}

/// A ring of one colour drawn round something, outside its edge: what makes
/// a small thing sitting on a picture read as cut out of it rather than
/// stuck on top.
pub fn ring(colour: Hsla, width: Pixels) -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.), px(0.), colour).spread_radius(width)]
}

/// A panel's shadows for something that is raising its voice: the hairlines
/// in the alert colour, which is the one case a notification is given any.
pub fn critical_shadows() -> Vec<BoxShadow> {
    vec![
        panel_shadow(),
        BoxShadow::new(px(0.), px(0.), rgba(0xff544952).into()).spread_radius(px(1.)).inset(),
        BoxShadow::new(px(0.), px(1.), rgba(0xff8a802e).into()).inset(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadows_fade_before_their_surface_ends() {
        fn fits(shadows: Vec<BoxShadow>, side: f32, top: f32, bottom: f32) {
            for shadow in shadows.iter().filter(|s| !s.inset) {
                let reach = 3. * f32::from(shadow.blur_radius) + f32::from(shadow.spread_radius);
                assert!(reach + f32::from(shadow.offset.x).abs() <= side);
                assert!(reach - f32::from(shadow.offset.y) <= top);
                assert!(reach + f32::from(shadow.offset.y) <= bottom);
            }
        }

        assert!(face_shadows().iter().all(|s| s.inset));
        fits(compact_pane_shadows(), 28., 28., 28.); // clock, OSD (44), utilities (48)
        fits(hanging_shadows(), 48., 0., 48.); // dashboard
        fits(panel_shadows(), 28., 6., 52.); // tightest of notification column and popouts
        fits(critical_shadows(), 28., 6., 52.);
    }

    #[test]
    fn the_accent_is_the_scheme_s_and_not_the_one_it_was_written_with() {
        // 0xff5449 is what the stylesheet had, and it is also what the
        // scheme happened to be on the machine cae was written on — which is
        // exactly why nobody noticed it was frozen. The test that catches
        // that is the one that reads the file rather than the constant.
        let set: std::collections::HashMap<String, String> =
            cae_core::scheme::colours().into_iter().collect();
        let Some(primary) = set.get("primary") else {
            return; // no scheme on this machine; the fallback is all there is
        };
        let want: u32 = u32::from_str_radix(primary.strip_prefix('#').unwrap_or(primary), 16).unwrap();
        let expected: Hsla = rgba(want << 8 | 0xff).into();
        let got = accent();
        assert!(
            (got.h - expected.h).abs() < 0.001 && (got.s - expected.s).abs() < 0.001,
            "accent is {got:?}, the scheme says {expected:?}"
        );

        // On a machine whose scheme IS the old constant the check above
        // passes either way, which is how this went unnoticed. Asking for
        // the same colour under a fallback it could not have come from
        // proves the file was read.
        let read_not_assumed = coloured("primary", 0x00000000);
        assert_eq!(read_not_assumed, expected, "the scheme file was not read at all");
    }

    #[test]
    fn a_colour_the_scheme_does_not_set_keeps_the_one_it_was_written_with() {
        // Nothing in a Material You scheme is called this, so it can only
        // come back as the fallback.
        let fallback: Hsla = rgba(0x123456ff).into();
        assert_eq!(coloured("nothing-is-called-this", 0x123456ff), fallback);
    }
}
