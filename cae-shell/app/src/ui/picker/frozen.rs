//! Capture once and crop the same pixels the picker draws. Only the chosen
//! region needs to cross a filesystem boundary for the screenshot CLI.

use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{Bounds, Pixels, RenderImage, Size};
use image::RgbaImage;

pub(super) fn capture(name: &str) -> Option<Arc<RenderImage>> {
    let output = Command::new("grim").args(["-l", "0", "-o", name, "-"]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let decoded = image::load_from_memory(&output.stdout).ok()?;
    drop(output);
    Some(Arc::new(pixels(decoded.into_rgba8())))
}

fn pixels(mut rgba: RgbaImage) -> RenderImage {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    RenderImage::new(vec![image::Frame::new(rgba)])
}

/// The frozen image fills the picker. Map both corners from logical
/// coordinates to the captured frame, including fractional output scales.
fn span(from: Pixels, length: Pixels, logical: Pixels, pixels: usize) -> Option<(usize, usize)> {
    let logical = f32::from(logical);
    if logical <= 0. {
        return None;
    }
    let scale = pixels as f32 / logical;
    let at = |p: Pixels| ((f32::from(p) * scale).round() as usize).min(pixels);
    let (start, end) = (at(from), at(from + length));
    (end > start).then_some((start, end))
}

fn cut(still: &RenderImage, region: Bounds<Pixels>, viewport: Size<Pixels>) -> Option<RgbaImage> {
    let size = still.size(0);
    let stride = size.width.0 as usize;
    let (left, right) = span(region.origin.x, region.size.width, viewport.width, stride)?;
    let (top, bottom) = span(region.origin.y, region.size.height, viewport.height, size.height.0 as usize)?;
    let pixels = still.as_bytes(0)?.as_chunks::<4>().0;
    let mut crop = RgbaImage::new((right - left) as u32, (bottom - top) as u32);
    // Convert BGRA directly into the destination instead of copying every
    // row into it and then reading it back to swap channels.
    for (row, out) in crop.as_chunks_mut::<4>().0.chunks_exact_mut(right - left).enumerate() {
        let start = (top + row) * stride;
        for (dest, &[b, g, r, a]) in out.iter_mut().zip(&pixels[start + left..start + right]) {
            *dest = [r, g, b, a];
        }
    }
    Some(crop)
}

fn cache() -> Option<PathBuf> {
    let root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    let dir = root.join("caelestia/picker");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

pub(super) fn save(still: Arc<RenderImage>, region: Bounds<Pixels>, viewport: Size<Pixels>, clip: bool) -> bool {
    let Some(crop) = cut(&still, region, viewport) else { return false };
    drop(still);
    let Some(dir) = cache() else { return false };
    let moment = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let path = dir.join(format!("cut-{}-{moment}.png", std::process::id()));
    let Ok(file) = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) else { return false };
    let mut file = BufWriter::new(file);
    let saved = crop.write_to(&mut file, image::ImageFormat::Png).is_ok() && file.flush().is_ok();
    drop(file);
    drop(crop);
    if saved {
        let mut command = Command::new("caelestia");
        command.args(["screenshot", "--from"]).arg(&path);
        if clip {
            command.arg("--clipboard");
        }
        let _ = command.status();
    }
    // The CLI usually unlinks the cut itself. Also clean up failed handoffs.
    let _ = std::fs::remove_file(path);
    saved
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    #[test]
    fn the_cut_reverses_gpui_channel_order_only_inside_the_selection() {
        let viewport = Size::new(px(200.), px(120.));
        let whole = RgbaImage::from_fn(200, 120, |x, y| image::Rgba([x as u8, y as u8, 205, 190]));
        let expected = image::imageops::crop_imm(&whole, 40, 30, 100, 40).to_image();
        let still = pixels(whole);
        assert_eq!(&still.as_bytes(0).unwrap()[..4], &[205, 0, 0, 190]);
        let region = Bounds::new(point(px(40.), px(30.)), Size::new(px(100.), px(40.)));
        assert_eq!(cut(&still, region, viewport).unwrap(), expected);
    }

    #[test]
    fn regions_are_clamped_and_empty_selections_are_rejected() {
        let viewport = Size::new(px(200.), px(120.));
        let still = pixels(RgbaImage::new(200, 120));
        let region = |x, y| Bounds::new(point(px(x), px(y)), Size::new(px(400.), px(400.)));
        assert_eq!(cut(&still, region(150., 100.), viewport).unwrap().dimensions(), (50, 20));
        assert!(cut(&still, region(210., 0.), viewport).is_none());
    }

    #[test]
    fn selections_match_the_displayed_pixels_across_scales() {
        let whole = RgbaImage::from_fn(200, 120, |x, y| image::Rgba([x as u8, 77, y as u8, 255]));
        let expected = image::imageops::crop_imm(&whole, 40, 30, 100, 40).to_image();
        let still = pixels(whole);
        for scale in [1., 1.25, 1.5, 2.] {
            let viewport = Size::new(px(200. / scale), px(120. / scale));
            let region = Bounds::new(point(px(40. / scale), px(30. / scale)), Size::new(px(100. / scale), px(40. / scale)));
            assert_eq!(cut(&still, region, viewport).unwrap(), expected);
        }
        assert_eq!(span(px(-10.), px(20.), px(100.), 200), Some((0, 20)));
        assert_eq!(span(px(10.), px(20.), px(0.), 200), None);
    }
}
