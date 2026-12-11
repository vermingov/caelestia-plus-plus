//! The two marks the bar can draw itself, and the tray icons sent as pixels.
//!
//! Compiled in rather than read off the disk: GPUI tints an SVG with the text
//! colour, which is how the mark wears the accent, and that only works for
//! assets it loads through here.

use std::borrow::Cow;

use gpui::{App, AssetSource, Result, SharedString};

/// Rubik, at the three weights the shell sets text in.
///
/// Carried rather than expected: the copy most systems have is a variable
/// font, and the text stack GPUI uses on Linux picks a face by weight without
/// driving a variable font's weight axis, so every weight came out regular.
/// These are static instances cut from that same font (SIL OFL 1.1; the
/// licence is beside them in assets/fonts).
pub fn install_fonts(cx: &App) {
    let fonts = vec![
        Cow::Borrowed(&include_bytes!("../assets/fonts/Rubik-400.ttf")[..]),
        Cow::Borrowed(&include_bytes!("../assets/fonts/Rubik-500.ttf")[..]),
        Cow::Borrowed(&include_bytes!("../assets/fonts/Rubik-600.ttf")[..]),
    ];
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("cae: could not load the bundled fonts: {error}");
    }
}

pub struct Assets;

pub const PNG_PREFIX: &str = "data:image/png;base64,";

const MARKS: [(&str, &[u8]); 2] = [
    ("marks/caelestia.svg", include_bytes!("../assets/logo.svg")),
    ("marks/cachyos.svg", include_bytes!("../assets/cachyos-rounded.svg")),
];

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        // Tray pixels are embedded resources so that GPUI decodes them on a
        // worker and the bar's image cache owns both the result and its tile.
        if let Some(png) = path.strip_prefix(PNG_PREFIX) {
            return Ok(base64(png).map(Cow::Owned));
        }
        Ok(MARKS.iter().find(|(name, _)| *name == path).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(MARKS.iter().filter(|(name, _)| name.starts_with(path)).map(|(name, _)| (*name).into()).collect())
    }
}

/// The reverse of the thirty lines in the backend that built the URI.
fn base64(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut buffer, mut bits) = (0_u32, 0_u32);
    for character in text.bytes() {
        let value = match character {
            b'A'..=b'Z' => character - b'A',
            b'a'..=b'z' => character - b'a' + 26,
            b'0'..=b'9' => character - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        buffer = buffer << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_pixels_reach_the_image_loader_as_png_bytes() {
        let bytes = Assets.load("data:image/png;base64,iVBORw0KGgo=").unwrap().unwrap();
        assert_eq!(&*bytes, b"\x89PNG\r\n\x1a\n");
        assert!(Assets.load("data:image/png;base64,!").unwrap().is_none());
        assert!(Assets.load("data:text/plain;base64,aGk=").unwrap().is_none());
        assert!(Assets.load("marks/caelestia.svg").unwrap().is_some());
    }

    #[test]
    fn base64_comes_back_as_what_went_in() {
        assert_eq!(base64("aGVsbG8=").as_deref(), Some(&b"hello"[..]));
        assert_eq!(base64("aGk=").as_deref(), Some(&b"hi"[..]));
        assert_eq!(base64("").as_deref(), Some(&b""[..]));
        assert_eq!(base64("not base64!"), None);
    }
}
