//! The tray: whatever applications have put there.
//!
//! File icons and PNGs supplied as pixels both use this bar's image cache.
//! Removing an image from GPUI's global asset cache alone leaves a tile in
//! the window's atlas for every frame of an animated tray icon.

use std::path::PathBuf;

use cae_core::tray;
use gpui::{
    AnyElement, App, ImageSource, IntoElement, MouseButton, ObjectFit, Resource, SharedString, Styled, Window,
    img, prelude::*, px,
};

use super::pieces::{Tone, section, slot};
use crate::assets::PNG_PREFIX;
use crate::feeds::Feeds;
use crate::ui::glyph::glyph;
use crate::ui::pictures::Pictures;
use crate::ui::popout::{Hover, Kind};
use crate::ui::rsx;

struct Icon {
    key: SharedString,
    lit: bool,
    image: Option<Resource>,
}

impl From<&tray::Item> for Icon {
    fn from(item: &tray::Item) -> Self {
        let image = match item.icon.as_str() {
            uri if uri.starts_with(PNG_PREFIX) => Some(Resource::Embedded(uri.into())),
            path if path.is_empty() || path.starts_with("data:") => None,
            path => Some(PathBuf::from(path).into()),
        };
        Icon { key: item.key.as_str().into(), lit: item.status == "NeedsAttention", image }
    }
}

pub struct Icons {
    items: Vec<Icon>,
    pictures: Pictures<Resource>,
    dirty: bool,
}

impl Icons {
    pub fn new(cx: &mut App) -> Self {
        Self { items: Vec::new(), pictures: Pictures::new(cx), dirty: true }
    }

    pub fn changed(&mut self) {
        self.dirty = true;
    }

    /// Build the row's shared strings and paths only when the tray changes.
    /// A hidden tray also gives up its images.
    pub fn refresh(&mut self, feeds: &Feeds, window: &mut Window, cx: &mut App) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        self.items.clear();
        if feeds.settings.read(cx).value.layout.entries.iter().any(|entry| entry == "tray") {
            self.items.extend(feeds.tray.read(cx).value.iter().map(Icon::from));
        }
        self.pictures.keep_only(self.items.iter().filter_map(|item| item.image.clone()), window, cx);
    }

    pub fn row(&self, hover: &Hover) -> Option<impl IntoElement + use<>> {
        if self.items.is_empty() {
            return None;
        }
        Some(rsx! {
            <div base={section()} class="gap-[1px]" image_cache={self.pictures.cache()}>
                {for (index, item) in self.items.iter().enumerate() {
                    {button(index, item, hover)}
                }}
            </div>
        })
    }
}

fn picture(item: &Icon) -> AnyElement {
    let Some(resource) = &item.image else {
        return glyph("web_asset", px(17.)).into_any_element();
    };
    let source = ImageSource::Resource(resource.clone());
    rsx! { <img src={source} class="size-[16px]" object_fit={ObjectFit::Contain} /> }.into_any_element()
}

fn button(index: usize, item: &Icon, hover: &Hover) -> impl IntoElement + use<> {
    let (activate, secondary, used) = (item.key.clone(), item.key.clone(), hover.clone());
    let button = rsx! {
        <div
            base={slot(if item.lit { Tone::Lit } else { Tone::Plain })}
            id={("tray", index)}
            // Left click is whatever the application decided it is. The
            // coordinates are the pointer's, because an application may put a
            // menu of its own there. The menu this bar drew goes: the item
            // has been used, and it would be left hanging over what that did.
            onClick={move |event, _, cx| {
                let (key, at) = (activate.clone(), event.position());
                cx.background_spawn(async move { tray::activate(&key, f32::from(at.x) as i32, f32::from(at.y) as i32) })
                    .detach();
                used.dismiss(cx);
            }}
            onMouseDown={(MouseButton::Middle, move |event, _, cx| {
                let (key, at) = (secondary.clone(), event.position);
                cx.background_spawn(async move {
                    tray::secondary_activate(&key, f32::from(at.x) as i32, f32::from(at.y) as i32)
                })
                .detach();
            })}
        >
            {picture(item)}
        </div>
    };
    // Hovering opens the item's menu, and so does a right click: a tray icon
    // whose menu is the whole point of it should not need to be right-clicked
    // to admit that.
    hover.menu(Kind::Tray(item.key.clone()), button)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_and_files_both_use_scoped_resources() {
        let source = |icon: &str| Icon::from(&tray::Item { icon: icon.into(), ..Default::default() }).image;
        let uri = "data:image/png;base64,iVBORw0KGgo=";
        assert_eq!(source(uri), Some(Resource::Embedded(uri.into())));
        assert_eq!(source("/tmp/icon.png"), Some(PathBuf::from("/tmp/icon.png").into()));
        assert_eq!(source(""), None);
        assert_eq!(source("data:text/plain;base64,aGk="), None);
    }
}
