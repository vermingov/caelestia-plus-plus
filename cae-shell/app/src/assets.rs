//! The bar marks, tray pixels and tinted notification icons.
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
pub const SYMBOLIC_PREFIX: &str = "notification-symbolic:";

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
        if let Some(file) = path.strip_prefix(SYMBOLIC_PREFIX) {
            return Ok(symbolic(&std::fs::read_to_string(file)?).map(Cow::Owned));
        }
        Ok(MARKS.iter().find(|(name, _)| *name == path).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(MARKS.iter().filter(|(name, _)| name.starts_with(path)).map(|(name, _)| (*name).into()).collect())
    }
}

// External SVGs keep their source and atlas tiles for the life of the app.
// Render the original alpha mask once on the image worker so the notification
// window can release both the tinted pixels and the tile like any other image.
fn symbolic(svg: &str) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};

    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).ok()?;
    let size = tree.size();
    // Two samples per logical pixel in the 24 px toast slot. Larger
    // rasters skip edge samples when the image is reduced back to 24.
    let scale = 48. / size.width().max(size.height());
    let width = (size.width() * scale).round().max(1.) as u32;
    let height = (size.height() * scale).round().max(1.) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let mut rgba = pixmap.take();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel[..3].fill(255);
        pixel[3] = (pixel[3] as f32 * 0.85).round() as u8;
    }
    cae_core::tray::png_bytes(&rgba, width, height)
}

/// Decode tray pixels with one table lookup per character.
fn base64(text: &str) -> Option<Vec<u8>> {
    const VALUES: [u8; 256] = {
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut values = [u8::MAX; 256];
        let mut index = 0;
        while index < alphabet.len() {
            values[alphabet[index] as usize] = index as u8;
            index += 1;
        }
        values
    };
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut buffer, mut bits) = (0_u32, 0_u32);
    for character in text.bytes() {
        let value = VALUES[character as usize];
        if value == u8::MAX {
            if character == b'=' {
                break;
            }
            return None;
        }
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
    fn symbolic_icons_keep_their_mask_and_fit_the_notification_slot() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16">
            <path fill="red" d="M0 0h8v16H0z"/>
            <path fill-opacity=".5" d="M8 0h8v16H8z"/>
        </svg>"#;
        let icon = image::load_from_memory(&symbolic(svg).unwrap()).unwrap().into_rgba8();
        assert_eq!(icon.dimensions(), (48, 24));
        assert_eq!(icon.get_pixel(5, 5).0, [255, 255, 255, 217]);
        assert!((108..=109).contains(&icon.get_pixel(17, 5).0[3]));
        assert_eq!(icon.get_pixel(45, 5).0[3], 0);
        assert!(symbolic("bad").is_none());
    }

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
        assert_eq!(base64("+/8=").as_deref(), Some(&[251, 255][..]));
        assert_eq!(base64("YQ").as_deref(), Some(&b"a"[..]));
        assert_eq!(base64("").as_deref(), Some(&b""[..]));
        assert_eq!(base64("not base64!"), None);
    }
}
