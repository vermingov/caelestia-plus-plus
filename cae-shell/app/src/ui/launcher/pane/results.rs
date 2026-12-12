//! Visible launcher rows, wallpaper tiles and their decoded images.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use cae_core::launcher as backend;
use gpui::{AnyElement, AppContext, Context, Div, FontWeight, Pixels, Size, Window, div, prelude::*, px};

use super::{EMPTY, LIST_FOOT, Pane, ROW, pane_width, rows, tile_width};
use crate::theme;
use crate::ui::{rsx, visible_items};

const TILE_GAP: Pixels = px(10.);

impl Pane {
    pub(super) fn results(
        &mut self,
        screen: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = self.found.entries.len();
        let strip = self.found.mode == "wallpapers";
        let offset = self.list.offset();
        let width = tile_width(screen);
        let stride = width + TILE_GAP;
        let (step, viewport, at) = if strip {
            (stride, pane_width(screen, true) - px(24.) + TILE_GAP, offset.x)
        } else {
            (ROW, self.list_height(screen), offset.y)
        };
        let reveal = std::mem::take(&mut self.reveal).then_some(self.selected);
        let (scroll, visible) = visible_items(count, step, viewport.max(px(1.)), at, reveal);
        if scroll != at {
            self.list.set_offset(if strip { gpui::point(scroll, px(0.)) } else { gpui::point(px(0.), scroll) });
        }

        self.show_pictures(visible.clone(), window, cx);

        if count == 0 {
            rsx! {
                <div class="flex flex-col flex-none items-center justify-center gap-[4px]" h={EMPTY}>
                    <div class="font-medium" text_size={px(14.)} text_color={theme::text_dim()}>{"No results"}</div>
                    <div text_size={px(12.)} text_color={theme::text_faint()}>{"Try a different search"}</div>
                </div>
            }
            .into_any_element()
        } else if strip {
            rsx! {
                <div
                    id="wallpapers"
                    class="flex flex-none mx-[12px] pt-[4px] pb-[12px] overflow-x-scroll"
                    track_scroll={&self.list}
                >
                    <div
                        class="flex flex-none"
                        w={stride * count as f32 - TILE_GAP}
                        pl={stride * visible.start as f32}
                        gap={TILE_GAP}
                    >
                        {for index in visible.clone() {
                            {item("tile", index, rows::tile(&self.found.entries[index], width, index == self.selected), cx)}
                        }}
                    </div>
                </div>
            }
            .into_any_element()
        } else {
            let highlight = self.highlight.value();
            let travelling = rsx! {
                <div
                    class="absolute"
                    top={ROW * highlight}
                    left={px(10.)}
                    right={px(10.)}
                    h={ROW}
                    rounded={px(12.)}
                    bg={theme::highlight()}
                >
                    <div class="absolute w-[3px] h-[20px] rounded-full" top={(ROW - px(20.)) / 2.} left={px(0.)} bg={theme::accent()} />
                </div>
            };

            rsx! {
                <div
                    id="results"
                    class="relative flex flex-col flex-none px-[6px] overflow-y-scroll"
                    h={viewport}
                    mb={LIST_FOOT}
                    track_scroll={&self.list}
                >
                    {travelling}
                    <div class="flex-none" h={ROW * visible.start as f32} />
                    {for index in visible.clone() {
                        {item("row", index, rows::row(&self.found.entries[index], index == self.selected), cx)}
                    }}
                    <div class="flex-none" h={ROW * (count - visible.end) as f32} />
                </div>
            }
            .into_any_element()
        }
    }

    /// Keep decoded icons and wallpaper tiles only for the rows we draw.
    /// Search can replace every entry without changing the visible range.
    fn show_pictures(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let strip = self.found.mode == "wallpapers";
        if !std::mem::take(&mut self.pictures_changed) && self.visible == range {
            return;
        }
        self.visible = range;
        if strip && !self.loading_preview {
            self.load_preview(cx);
        }
        let paths = self.found.entries[self.visible.clone()]
            .iter()
            .map(|entry| if strip { &entry.preview } else { &entry.icon })
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        self.pictures.keep_only(paths, window, cx);
    }

    fn load_preview(&mut self, cx: &mut Context<Self>) {
        // Scrolling can replace the visible range while image::open runs.
        // Let that decode finish before picking another from the latest range.
        let Some(i) = self.visible.clone().find(|&i| self.found.entries[i].preview.is_empty()) else { return };
        self.loading_preview = true;
        let path = self.found.entries[i].id.clone();
        cx.spawn(async move |pane, cx| {
            let (path, preview) = cx
                .background_spawn(async move {
                    let preview = cae_core::thumbs::thumbnail(std::path::Path::new(&path))
                        .map(|small| small.to_string_lossy().into_owned())
                        .unwrap_or_else(|| backend::wallpapers::preview_for(&path));
                    (path, preview)
                })
                .await;
            let _ = pane.update(cx, |pane, cx| {
                pane.loading_preview = false;
                if pane.found.mode != "wallpapers" {
                    return;
                }
                apply_preview(&mut pane.found.entries, i, &path, preview);
                // Even when this path was filtered out, the new visible
                // range can have work waiting for the decoder.
                pane.pictures_changed = true;
                cx.notify();
            });
        })
        .detach();
    }
}

/// Only pointer movement selects an item. A search can move rows under
/// a stationary cursor without changing the keyboard selection.
fn item(kind: &'static str, index: usize, body: Div, cx: &Context<Pane>) -> impl IntoElement + use<> {
    rsx! {
        <div
            base={body}
            id={(kind, index)}
            onMouseMove={cx.listener(move |pane, _, _, cx| pane.select(index, cx))}
            onClick={cx.listener(move |pane, _, window, cx| {
                pane.select(index, cx);
                pane.run(window, cx);
            })}
        />
    }
}

/// Most replies still belong at the original index. Search by path only
/// if filtering or reordering happened while the thumbnail was decoding.
fn apply_preview(entries: &mut [backend::Entry], index: usize, path: &str, preview: String) {
    if entries.get(index).is_some_and(|entry| entry.id == path) {
        entries[index].preview = preview;
    } else if let Some(entry) = entries.iter_mut().find(|entry| entry.id == path) {
        entry.preview = preview;
    }
}

/// Filtering changes row positions. Keep the resolved thumbnail paths by
/// wallpaper, only for entries surviving this query. The image cache still
/// retains decoded pixels for the current viewport alone.
pub(super) fn carry_previews(previous: &mut [backend::Entry], next: &mut [backend::Entry]) {
    let mut resolved: HashMap<_, _> = previous.iter_mut()
        .filter(|entry| !entry.preview.is_empty())
        .map(|entry| (entry.id.as_str(), std::mem::take(&mut entry.preview)))
        .collect();
    for entry in next {
        if let Some(preview) = resolved.remove(entry.id.as_str()) {
            entry.preview = preview;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_preview_follows_the_path_when_the_query_changes() {
        let mut entries = ["first", "second"].map(|id| backend::Entry { id: id.into(), ..Default::default() });
        apply_preview(&mut entries, 0, "first", "a.png".into());
        apply_preview(&mut entries, 0, "second", "b.png".into());
        apply_preview(&mut entries, 8, "removed", "c.png".into());
        assert_eq!(entries[0].preview, "a.png");
        assert_eq!(entries[1].preview, "b.png");
    }

    #[test]
    fn filtering_wallpapers_reuses_only_matching_previews() {
        let entry = |path: &str, preview: &str| backend::Entry {
            id: path.into(), preview: preview.into(), ..Default::default()
        };
        let mut previous = [entry("first", "a.png"), entry("second", "b.png"), entry("third", "")];
        let mut next = [entry("second", ""), entry("third", ""), entry("fourth", "")];
        carry_previews(&mut previous, &mut next);
        assert_eq!(next[0].preview, "b.png");
        assert!(next[1].preview.is_empty() && next[2].preview.is_empty());
    }

    #[test]
    fn launcher_only_builds_nearby_rows_and_follows_keyboard_wrap() {
        let height = ROW * 8.;
        assert_eq!(visible_items(64, ROW, height, px(0.), None), (px(0.), 0..9));
        let (end, rows) = visible_items(64, ROW, height, px(0.), Some(63));
        assert_eq!((end, rows), (ROW * -56., 55..64));
        assert_eq!(visible_items(64, ROW, height, end, Some(0)), (px(0.), 0..9));
        assert_eq!(visible_items(2, ROW, height, end, None), (px(0.), 0..2));
        assert_eq!(visible_items(0, ROW, height, end, None), (px(0.), 0..0));
    }

    #[test]
    fn partial_tiles_stay_visible_and_keyboard_scrolls_only_as_needed() {
        let choose = |i| visible_items(30, px(200.), px(850.), px(-450.), Some(i));
        assert_eq!(choose(5), (px(-450.), 1..8));
        assert_eq!(choose(6), (px(-550.), 1..8));
        assert_eq!(choose(2), (px(-400.), 1..8));
    }
}
