//! Wallpaper discovery shared by the shell, webviews and CLI. Callers
//! decide how to label, sort and filter the files after discovery.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const EXTENSIONS: [&str; 7] = ["jpg", "jpeg", "png", "webp", "tif", "tiff", "gif"];

pub fn supported(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| EXTENSIONS.iter().any(|known| ext.eq_ignore_ascii_case(known)))
}

/// Visit directories before enumerating them, including empty or missing
/// ones. The launcher watches these paths for subsequent changes.
pub fn walk(root: &Path, mut visit: impl FnMut(&Path), mut image: impl FnMut(PathBuf)) {
    collect(root, &mut Vec::new(), &mut visit, &mut image);
}

fn collect(dir: &Path, ancestors: &mut Vec<(u64, u64)>, visit: &mut impl FnMut(&Path), image: &mut impl FnMut(PathBuf)) {
    visit(dir);
    // A symlink to a parent would enumerate the same subtree repeatedly.
    // Track only this branch so deliberate aliases retain their categories.
    let Ok(info) = dir.metadata() else { return };
    let id = (info.dev(), info.ino());
    if ancestors.contains(&id) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    ancestors.push(id);
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        let kind = if kind.is_symlink() {
            let Ok(target) = path.metadata() else { continue };
            target.file_type()
        } else {
            kind
        };
        if kind.is_dir() {
            collect(&path, ancestors, visit, image);
        } else if kind.is_file() && supported(&path) {
            image(path);
        }
    }
    ancestors.pop();
}
