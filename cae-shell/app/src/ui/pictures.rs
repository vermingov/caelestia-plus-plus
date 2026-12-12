//! Pictures kept decoded for as long as a view shows them.
//!
//! GPUI's `RetainAllImageCache` keeps everything it has drawn until the cache
//! itself goes, which for a view that lives as long as the shell is never:
//! every cover of every song played, decoded, megabytes each. This one lets a
//! picture go as soon as the view no longer has it to show.

use std::collections::HashSet;
use std::hash::Hash;
use std::path::PathBuf;

use gpui::{App, Entity, Resource, RetainAllImageCache, Window};

pub struct Pictures<T = PathBuf> {
    cache: Entity<RetainAllImageCache>,
    held: HashSet<T>,
}

impl<T: Eq + Hash + Clone + Into<Resource>> Pictures<T> {
    pub fn new(cx: &mut App) -> Self {
        Pictures { cache: RetainAllImageCache::new(cx), held: HashSet::new() }
    }

    /// What an `image_cache` attribute is given.
    pub fn cache(&self) -> Entity<RetainAllImageCache> {
        self.cache.clone()
    }

    /// Animated views often draw the same cover for hundreds of frames.
    /// Borrow the path until the image actually changes.
    pub fn keep_one(&mut self, shown: Option<&T>, window: &mut Window, cx: &mut App) {
        match shown {
            None if self.held.is_empty() => {},
            Some(image) if self.held.len() == 1 && self.held.contains(image) => {},
            _ => self.keep_only(shown.cloned(), window, cx),
        }
    }

    /// Lets go of every picture that is not among `shown`. Called while
    /// drawing, before the pictures that stay are asked for.
    pub fn keep_only(&mut self, shown: impl IntoIterator<Item = T>, window: &mut Window, cx: &mut App) {
        let shown: HashSet<T> = shown.into_iter().collect();
        let previous = std::mem::replace(&mut self.held, shown);
        let mut gone = previous.into_iter().filter(|image| !self.held.contains(image)).peekable();
        if gone.peek().is_some() {
            self.cache.update(cx, |cache, cx| {
                for resource in gone {
                    cache.remove(&resource.into(), window, cx);
                }
            });
        }
    }
}
