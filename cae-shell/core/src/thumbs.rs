//! Small copies of large pictures.
//!
//! A page of wallpapers is a page of photographs several thousand pixels
//! wide, each drawn a couple of hundred wide. Decoded whole, thirty of them
//! are most of a gigabyte. So each is decoded once, off the thread that
//! draws, and a small copy kept under the cache directory; from then on the
//! page costs what thirty small pictures cost.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::paths;

/// Wide enough for a tile on a screen that doubles its pixels.
const WIDTH: u32 = 520;
const HEIGHT: u32 = 325;

/// Keep existing thumbnails when they are newer than the source. Their
/// old key alone missed same-size replacements made in the same second.
fn legacy(picture: &Path, file: &std::fs::Metadata, dir: &Path) -> PathBuf {
    let key = format!("{}\n{}\n{}", picture.display(), file.mtime(), file.len());
    dir.join(format!("{:016x}.jpg", paths::cache_key(key.as_bytes())))
}

/// The small copy of `picture`, made now if there is none. Slow the first
/// time, which is why it is never called from the thread that draws. Nothing
/// for a file that is not a picture this can read.
pub fn thumbnail(picture: &Path) -> Option<PathBuf> {
    let dir = paths::cache_dir(std::env::var_os("HOME")?).join("thumbs");
    thumbnail_in(picture, &dir)
}

fn thumbnail_in(picture: &Path, dir: &Path) -> Option<PathBuf> {
    let file = picture.metadata().ok()?;
    if !file.is_file() {
        return None;
    }
    let kept = dir.join(format!("{:016x}.jpg", paths::file_key(&file)));
    if kept.is_file() {
        return Some(kept);
    }
    let old = legacy(picture, &file, dir);
    if let Ok(saved) = old.metadata()
        && saved.is_file()
        && (saved.mtime(), saved.mtime_nsec()) > (file.ctime(), file.ctime_nsec())
    {
        return Some(old);
    }

    let small = image::open(picture).ok()?.thumbnail(WIDTH, HEIGHT).into_rgb8();
    paths::replace_with(&kept, |temp| {
        small.save_with_format(temp, image::ImageFormat::Jpeg).map_err(std::io::Error::other)
    }).ok()?;
    Some(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_size_replacements_get_new_thumbnails_and_aliases_share_them() {
        let dir = std::env::temp_dir().join(format!("cae-thumbs-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let picture = dir.join("wall.png");
        let alias = dir.join("alias.png");
        std::os::unix::fs::symlink(&picture, &alias).unwrap();
        let write = |path: &Path, colour| {
            image::RgbImage::from_pixel(8, 8, image::Rgb(colour)).save(path).unwrap();
            // PNG compression can vary with colour. Pad both past IEND.
            let file = std::fs::File::options().write(true).open(path).unwrap();
            assert!(file.metadata().unwrap().len() < 512);
            file.set_len(512).unwrap();
            file.set_modified(std::time::UNIX_EPOCH).unwrap();
        };
        write(&picture, [255, 0, 0]);
        let old = legacy(&picture, &picture.metadata().unwrap(), &dir);
        std::fs::write(&old, b"old thumbnail").unwrap();
        let saved = std::fs::File::open(&old).unwrap();
        saved.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60)).unwrap();
        assert_eq!(thumbnail_in(&picture, &dir).as_ref(), Some(&old));
        saved.set_modified(std::time::UNIX_EPOCH).unwrap();
        let first = thumbnail_in(&picture, &dir).unwrap();
        assert_ne!(first, old);
        assert_eq!(thumbnail_in(&alias, &dir).as_ref(), Some(&first));
        let next = dir.join("next.png");
        write(&next, [0, 0, 255]);
        assert_eq!(picture.metadata().unwrap().len(), next.metadata().unwrap().len());
        std::fs::rename(next, &picture).unwrap();
        let second = thumbnail_in(&picture, &dir).unwrap();
        assert_ne!(first, second);
        assert_ne!(std::fs::read(first).unwrap(), std::fs::read(second).unwrap());
        assert_eq!(thumbnail_in(&dir.join("missing.png"), &dir), None);
        assert_eq!(thumbnail_in(&dir, &dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
