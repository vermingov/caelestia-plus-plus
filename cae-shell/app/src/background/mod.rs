//! What is behind everything: the wallpaper, or where the settings ask for
//! none, the helix, in the scheme's colour or one of the user's own. Drawn by
//! the `easel`, and Quickshell's to draw until Quickshell says it has stopped,
//! like everything else taken from it.

mod clock;
mod easel;

use std::path::PathBuf;

use cae_core::launcher::wallpapers;
use cae_core::{config, scheme};
use futures::StreamExt;
use futures::channel::mpsc::{self, Sender};
use gpui::{App, AppContext, Context};

use crate::feeds::Feeds;
use crate::ours;
use crate::ui::lock;

const PIECE: &str = "background";

/// The mark's own red, which is what the helix was first drawn in.
const RED: [f32; 3] = [1., 0.329, 0.286];

/// What the settings ask to have behind everything, which may be nothing.
///
/// A wallpaper that is asked for and is not there is not a reason for a bare
/// desktop: the helix stands in for it, as it does for one that was never
/// asked for.
fn asked_for() -> Option<easel::Showing> {
    let files = config::Snapshot::read();
    let flag = |root: &serde_json::Value, path: &str, otherwise: bool| {
        config::lookup(root, path).and_then(serde_json::Value::as_bool).unwrap_or(otherwise)
    };
    if !flag(&files.shell, "background.enabled", true) {
        return None;
    }
    let wallpaper = wallpapers::current().map(PathBuf::from).filter(|picture| picture.is_file());
    if let Some(picture) = wallpaper.filter(|_| flag(&files.shell, "background.wallpaperEnabled", true)) {
        return Some(easel::Showing::Picture(picture));
    }
    if !flag(&files.prefs, "dnaEnabled", true) {
        return None;
    }
    let own = config::lookup(&files.prefs, "dnaCustomColor").and_then(serde_json::Value::as_str).and_then(rgb);
    let accent = if flag(&files.prefs, "dnaUseThemeColor", true) { scheme::primary().and_then(|hex| rgb(&hex)) } else { own };
    Some(easel::Showing::Helix(shades(accent.unwrap_or(RED))))
}

/// "#ff5449" or "ff5449", as red, green and blue from nought to one.
fn rgb(hex: &str) -> Option<[f32; 3]> {
    let digits = hex.trim_start_matches('#');
    if digits.len() != 6 {
        return None;
    }
    let part = |at: usize| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok().map(|value| f32::from(value) / 255.);
    Some([part(0)?, part(2)?, part(4)?])
}

fn hsv([red, green, blue]: [f32; 3]) -> [f32; 3] {
    let (most, least) = (red.max(green).max(blue), red.min(green).min(blue));
    let spread = most - least;
    let hue = if spread == 0. {
        0.
    } else if most == red {
        ((green - blue) / spread).rem_euclid(6.)
    } else if most == green {
        (blue - red) / spread + 2.
    } else {
        (red - green) / spread + 4.
    };
    [hue / 6., if most == 0. { 0. } else { spread / most }, most]
}

fn from_hsv([hue, saturation, value]: [f32; 3]) -> [f32; 3] {
    let sector = hue.rem_euclid(1.) * 6.;
    let chroma = value * saturation;
    let other = chroma * (1. - (sector % 2. - 1.).abs());
    let [red, green, blue] = match sector as u32 {
        0 => [chroma, other, 0.],
        1 => [other, chroma, 0.],
        2 => [0., chroma, other],
        3 => [0., other, chroma],
        4 => [other, 0., chroma],
        _ => [chroma, 0., other],
    };
    let lift = value - chroma;
    [red + lift, green + lift, blue + lift]
}

/// The accent, and a deep and a hot shade of it: whatever the hue, the
/// contrast of the red palette it was first drawn in (93000a, ff5449, ffc4b8),
/// which this gives back to within a shade.
fn shades(accent: [f32; 3]) -> easel::Colours {
    let [hue, saturation, value] = hsv(accent);
    easel::Colours {
        deep: from_hsv([hue, (saturation * 1.4).min(1.), value * 0.58]),
        primary: accent,
        hot: from_hsv([hue, saturation * 0.39, value]),
    }
}

struct Background {
    feeds: Feeds,
    asked_for: Option<easel::Showing>,
    easel: Option<easel::Easel>,
    wished: Option<easel::Wishes>,
    changed: Sender<()>,
    glass_visible: bool,
    /// Suspend reflections while locked or using opaque surfaces.
    hidden: Option<easel::Thumbnail>,
    /// The clock on top of it, which is off unless asked for.
    clocks: gpui::Entity<clock::Clocks>,
}

impl Background {
    fn remove_glass(&mut self, cx: &mut App) -> Option<easel::Thumbnail> {
        if std::mem::take(&mut self.glass_visible) {
            let previous = gpui::set_glass_backdrop(None);
            cx.refresh_windows();
            previous
        } else {
            self.hidden.take()
        }
    }

    fn show_glass(&mut self, image: easel::Thumbnail, cx: &mut App) {
        let _ = gpui::set_glass_backdrop(Some(image));
        self.glass_visible = true;
        cx.refresh_windows();
    }

    fn reflections_enabled(&self, cx: &App) -> bool {
        !lock::is_locked(cx) && self.feeds.settings.read(cx).value.layout.glass != cae_core::logo::Glass::Opaque
    }

    fn backdrop_changed(&mut self, cx: &mut Context<Self>) {
        let Some(update) = self.easel.as_ref().and_then(easel::Easel::take_backdrop) else { return };
        match update {
            easel::Backdrop::Clear => drop(self.remove_glass(cx)),
            easel::Backdrop::Picture(image) if !self.reflections_enabled(cx) => {
                drop(self.remove_glass(cx));
                self.hidden = Some(image);
            }
            easel::Backdrop::Picture(image) => self.show_glass(image, cx),
        }
    }

    /// Starts, stops or re-tells the easel, so that it shows what the
    /// settings and the desktop ask for now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let ours = ours::is_ours(PIECE, cx);
        self.clocks.update(cx, |clocks, cx| clocks.follow(ours, cx));
        let Some(showing) = self.asked_for.clone().filter(|_| ours) else {
            (self.easel, self.wished) = (None, None);
            drop(self.remove_glass(cx));
            return;
        };
        // Locked, nothing of the desktop is seen, whatever lies on it.
        let locked = lock::is_locked(cx);
        let reflect = self.reflections_enabled(cx);
        let changed = self.wished.as_ref().is_none_or(|old| old.showing != showing);
        if matches!(showing, easel::Showing::Helix(_)) || (changed && (!reflect || self.hidden.is_some())) {
            drop(self.remove_glass(cx));
        } else if !reflect && self.glass_visible {
            self.hidden = self.remove_glass(cx);
        } else if reflect && let Some(image) = self.hidden.take() {
            self.show_glass(image, cx);
        }
        let seen = if locked { Vec::new() } else { self.feeds.hypr.read(cx).value.desktops.clone() };
        let wishes = easel::Wishes { showing, seen };
        if self.wished.as_ref() == Some(&wishes) {
            return;
        }
        match &self.easel {
            Some(easel) => easel.wish(wishes.clone()),
            None => {
                self.easel = easel::Easel::start(wishes.clone(), self.changed.clone())
                    .map_err(|error| eprintln!("cae: cannot start the background: {error}"))
                    .ok();
            }
        }
        self.wished = Some(wishes);
    }
}

/// Keeps the desktop's background for the life of the shell.
pub fn keep(cx: &mut App, feeds: &Feeds) {
    let background = cx.new(|cx| {
        cx.observe(&feeds.hypr, |background: &mut Background, _, cx| background.follow(cx)).detach();
        cx.observe(&feeds.settings, |background: &mut Background, _, cx| {
            background.asked_for = asked_for();
            background.follow(cx);
        })
        .detach();
        let (changed, mut receive) = mpsc::channel(0);
        cx.spawn(async move |background, cx| {
            while receive.next().await.is_some() {
                if background.update(cx, Background::backdrop_changed).is_err() {
                    break;
                }
            }
        })
        .detach();
        Background {
            feeds: feeds.clone(),
            asked_for: asked_for(),
            easel: None,
            wished: None,
            changed,
            glass_visible: false,
            hidden: None,
            clocks: clock::keep(cx, feeds),
        }
    });

    background.update(cx, |background, cx| background.follow(cx));
    // Nothing above happens on a quiet desktop, so the first moment it is
    // known to be this shell's is a moment to look again.
    let later = background.downgrade();
    ours::once_ours(PIECE, cx, move |cx| drop(later.update(cx, |background, cx| background.follow(cx))));
    // Nor when the session is locked, which hides every desktop at once.
    let locking = background.downgrade();
    lock::observe(cx, move |cx| drop(locking.update(cx, |background, cx| background.follow(cx))));
    cx.set_global(Kept { _background: background });
}

/// What keeps the background for the life of the shell: held, never read.
struct Kept {
    _background: gpui::Entity<Background>,
}

impl gpui::Global for Kept {}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex([red, green, blue]: [f32; 3]) -> String {
        let byte = |part: f32| (part * 255.).round() as u8;
        format!("{:02x}{:02x}{:02x}", byte(red), byte(green), byte(blue))
    }

    #[test]
    fn a_colour_is_read_with_or_without_its_hash() {
        assert_eq!(rgb("#ff5449").map(hex).as_deref(), Some("ff5449"));
        assert_eq!(rgb("00ff80").map(hex).as_deref(), Some("00ff80"));
        assert_eq!(rgb("#fff"), None);
        assert_eq!(rgb("not one"), None);
    }

    #[test]
    fn the_first_red_gives_the_palette_it_always_had() {
        let shades = shades(rgb("ff5449").unwrap());
        assert_eq!(hex(shades.primary), "ff5449");
        assert_eq!(hex(shades.deep), "940900");
        assert_eq!(hex(shades.hot), "ffbcb8");
    }

    #[test]
    fn a_colour_survives_the_trip_through_hue_and_back() {
        for colour in ["ff5449", "3a7bd5", "00c853", "808080", "000000", "ffffff", "c000ff"] {
            assert_eq!(hex(from_hsv(hsv(rgb(colour).unwrap()))), colour);
        }
    }
}
