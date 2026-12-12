//! Wallpaper folders. Layout reserves the full scroll height while image
//! work and decoded resources follow only the visible rows and their neighbours.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use cae_core::{
    launcher::{config::Config, wallpapers},
    thumbs,
};
use gpui::{AnyElement, AppContext, Context, IntoElement, PathPromptOptions, Pixels, Render, Task, Window, div, prelude::*, px};

use super::{ROUNDED, picture};
use crate::theme;
use crate::ui::settings::{
    Page,
    frame::{Reach, page_width},
    rows::{button, nothing, page},
};
use crate::ui::{glyph::glyph, pictures::Pictures, rsx, visible_items};

const AT_ONCE: usize = 4;
const GAP: Pixels = px(12.);

struct Grid {
    width: Pixels,
    height: Pixels,
    columns: usize,
    count: usize,
}

impl Grid {
    fn new(width: Pixels, count: usize) -> Self {
        let columns = if width >= px(600.) { 3 } else { 2 };
        let width = ((width - GAP * (columns - 1) as f32) / columns as f32).max(px(1.));
        Self { width, height: width * 10. / 16., columns, count }
    }

    fn stride(&self) -> Pixels {
        // Picture, label gap, label and the space to the next row.
        self.height + px(7. + 20.) + GAP
    }

    fn total_height(&self) -> Pixels {
        (self.stride() * self.count.div_ceil(self.columns) as f32 - GAP).max(px(0.))
    }

    fn visible(&self, viewport: Pixels, offset: Pixels) -> Range<usize> {
        // The action buttons occupy the first 56 pixels of the scroll area.
        let rows = self.count.div_ceil(self.columns);
        let (_, visible) = visible_items(rows, self.stride(), viewport, offset + px(56.), None);
        visible.start * self.columns..(visible.end * self.columns).min(self.count)
    }
}

/// What a folder of wallpapers shows: the pictures loose in it, and a tile
/// for each folder under it.
enum Tile {
    Picture { name: String, path: String },
    Folder { name: String, holds: usize, cover: String },
}

pub struct Wallpapers {
    reach: Reach,
    /// The folder under the wallpaper directory this page is, which is
    /// nothing for the directory itself.
    folder: String,
    tiles: Vec<Tile>,
    current: Option<String>,
    looked: bool,
    _listing: Task<()>,
    /// A missing entry is unrequested. None records a failed decode.
    small: HashMap<usize, Option<PathBuf>>,
    shown: Option<Range<usize>>,
    loading: bool,
    images: Pictures,
}

impl Wallpapers {
    pub fn new(folder: String, reach: &Reach, cx: &mut Context<Self>) -> Wallpapers {
        let within = folder.clone();
        let listing = cx.spawn(async move |page, cx| {
            let (tiles, current) = cx.background_spawn(async move { (tiles_of(&within), wallpapers::current()) }).await;
            let _ = page.update(cx, |page: &mut Wallpapers, cx| {
                (page.tiles, page.current, page.looked) = (tiles, current, true);
                cx.notify();
            });
        });
        Wallpapers {
            reach: reach.clone(),
            folder,
            tiles: Vec::new(),
            current: None,
            looked: false,
            _listing: listing,
            small: HashMap::new(),
            shown: None,
            loading: false,
            images: Pictures::new(cx),
        }
    }

    /// Keep a single batch in flight. Once it finishes, render picks the
    /// next batch from the latest viewport, even after a long scroll.
    fn show(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.as_ref() == Some(&range) {
            return;
        }
        self.small.retain(|i, _| range.contains(i));
        self.images.keep_only(self.small.values().flatten().cloned(), window, cx);
        self.shown = Some(range.clone());
        if self.loading {
            return;
        }
        let batch: Vec<_> = range
            .filter(|i| !self.small.contains_key(i))
            .take(AT_ONCE)
            .map(|i| {
                let path = match &self.tiles[i] {
                    Tile::Picture { path, .. } => path.clone(),
                    Tile::Folder { cover, .. } => cover.clone(),
                };
                cx.background_spawn(async move { (i, thumbs::thumbnail(Path::new(&path))) })
            })
            .collect();
        if batch.is_empty() {
            return;
        }
        self.loading = true;
        cx.spawn(async move |page, cx| {
            let results = futures::future::join_all(batch).await;
            let _ = page.update(cx, |page, cx| {
                page.small.extend(results);
                page.loading = false;
                page.shown = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// A picture is put up; a folder is opened.
    fn press(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.tiles.get(index) {
            Some(Tile::Picture { path, .. }) => self.choose(path.clone(), cx),
            Some(Tile::Folder { name, .. }) => {
                let within = if self.folder.is_empty() { name.clone() } else { format!("{}/{name}", self.folder) };
                self.reach.nav.go(Page::WallpaperFolder(within), window, cx);
            }
            None => {}
        }
    }

    fn choose(&mut self, path: String, cx: &mut Context<Self>) {
        self.current = Some(path.clone());
        cx.background_spawn(async move { wallpapers::set(&path) }).detach();
        cx.notify();
    }

    fn random(&mut self, cx: &mut Context<Self>) {
        let pictures = self.tiles.iter().filter_map(|tile| match tile {
            Tile::Picture { path, .. } => Some(path),
            Tile::Folder { .. } => None,
        });
        // Prefer a different picture, falling back to the only one available.
        let mut others = pictures.clone().filter(|path| Some(*path) != self.current.as_ref());
        let count = others.clone().count();
        let chosen = if count == 0 {
            pictures.into_iter().next()
        } else {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.subsec_nanos());
            others.nth(nanos as usize % count)
        };
        if let Some(path) = chosen {
            self.choose(path.clone(), cx);
        }
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as wallpaper".into()),
        });
        cx.spawn(async move |page, cx| {
            let Ok(Ok(Some(paths))) = asked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = page.update(cx, |page: &mut Wallpapers, cx| page.choose(path.to_string_lossy().into_owned(), cx));
        })
        .detach();
    }
}

/// What is directly in `folder` under the wallpaper directory, folders
/// first.
fn tiles_of(folder: &str) -> Vec<Tile> {
    // The launcher gives us categories relative to the root we pass in.
    // Opening one folder never needs a walk of its siblings.
    let root = Config::load().wallpaper_dir.join(folder);
    group_tiles(wallpapers::load(&root))
}

fn group_tiles(wallpapers: Vec<wallpapers::Wallpaper>) -> Vec<Tile> {
    let mut folders: HashMap<String, (usize, usize, String)> = HashMap::new();
    let mut pictures = Vec::new();
    for (index, wallpaper) in wallpapers.into_iter().enumerate() {
        if wallpaper.category.is_empty() {
            pictures.push(Tile::Picture { name: wallpaper.name, path: wallpaper.path });
            continue;
        }
        let name = wallpaper.category.split('/').next().unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        // Keep the first cover and the original order for case-folded ties.
        match folders.get_mut(name) {
            Some((_, holds, _)) => *holds += 1,
            None => {
                folders.insert(name.to_string(), (index, 1, wallpaper.path));
            }
        }
    }
    let mut folders: Vec<_> = folders.into_iter().collect();
    folders.sort_by_cached_key(|(name, (index, ..))| (name.to_lowercase(), *index));
    let folders = folders.into_iter().map(|(name, (_, holds, cover))| Tile::Folder { name, holds, cover });
    folders.chain(pictures).collect()
}

impl Render for Wallpapers {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grid = Grid::new(page_width(window), self.tiles.len());
        let visible = grid.visible(window.viewport_size().height, self.reach.scroll.offset().y);
        self.show(visible.clone(), window, cx);
        let (width, height) = (grid.width, grid.height);
        let tiles: Vec<AnyElement> = visible.map(|index| {
                let tile = &self.tiles[index];
                let source = self.small.get(&index).and_then(Option::as_ref);
                let (name, note, current) = match tile {
                    Tile::Picture { name, path } => (name.clone(), String::new(), Some(path) == self.current.as_ref()),
                    Tile::Folder { name, holds, .. } => (name.clone(), format!("{holds} inside"), false),
                };
                rsx! {
                    <div
                        id={("tile", index)}
                        class="absolute flex flex-col flex-none gap-[7px] cursor-pointer"
                        w={width}
                        left={(width + GAP) * (index % grid.columns) as f32}
                        top={grid.stride() * (index / grid.columns) as f32}
                        onClick={cx.listener(move |page, _, window, cx| page.press(index, window, cx))}
                    >
                        {picture(source, width, height)}
                        <div
                            class="absolute"
                            w={width}
                            h={height}
                            rounded={ROUNDED}
                            shadow={if current { theme::tile_lifted() } else { theme::glass_rim() }}
                            hover={|style| style.bg(theme::white(0.07))}
                        />
                        <div class="flex flex-none items-center gap-[6px] px-[3px] h-[20px]" text_size={px(13.)}>
                            {...matches!(tile, Tile::Folder { .. }).then(|| glyph("folder", px(15.)).text_color(theme::text_faint()))}
                            <div class="flex-1 min-w-[0px] truncate" text_color={if current { theme::text() } else { theme::text_dim() }}>{name}</div>
                            <div class="flex-none" text_color={theme::text_faint()}>{note}</div>
                        </div>
                        {...current.then(|| rsx! {
                            <div
                                class="absolute flex items-center justify-center size-[22px] rounded-full"
                                top={px(7.)}
                                right={px(7.)}
                                bg={theme::accent()}
                                text_color={theme::on_accent()}
                            >
                                {glyph("check", px(15.))}
                            </div>
                        })}
                    </div>
                }
                .into_any_element()
            })
            .collect();

        rsx! {
            <div base={page()} image_cache={self.images.cache()}>
                <div class="flex flex-none items-center gap-[8px] pt-[2px] pb-[18px]">
                    <div base={button("shuffle", "Random", false)} id="random" onClick={cx.listener(|page, _, _, cx| page.random(cx))} />
                    <div base={button("folder_open", "Choose a file", true)} id="browse" onClick={cx.listener(|page, _, _, cx| page.browse(cx))} />
                </div>
                <div class="relative flex-none w-full" h={grid.total_height()}>{...tiles}</div>
                {...(self.looked && self.tiles.is_empty()).then(|| nothing("hide_image", "No pictures in the wallpaper folder"))}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nearby_rows_are_drawn_and_a_partial_last_row_stays_reachable() {
        for width in [340., 599., 600., 720.] {
            let grid = Grid::new(px(width), 10_001);
            for offset in [0., -2100., -80_000., -5_000_000.] {
                let shown = grid.visible(px(780.), px(offset));
                assert!(shown.start.is_multiple_of(grid.columns));
                assert!(shown.len() <= 24);
                assert!(shown.end <= grid.count);
            }
            assert_eq!(grid.visible(px(700.), px(0.)).start, 0);
            assert_eq!(grid.visible(px(700.), -grid.total_height()).end, grid.count);
            assert_eq!(Grid::new(px(width), 0).visible(px(780.), px(-900.)), 0..0);
            assert_eq!(Grid::new(px(width), 1).visible(px(780.), px(-900.)), 0..1);
        }
    }

    #[test]
    fn folders_keep_the_first_cover_count_nested_files_and_sort_before_pictures() {
        let photo = |category: &str, name: &str| wallpapers::Wallpaper {
            category: category.into(),
            name: name.into(),
            path: name.into(),
            preview: String::new(),
            haystack: String::new(),
        };
        let tiles = group_tiles(vec![
            photo("", "A"),
            photo("sea/night", "B"),
            photo("City", "C"),
            photo("city", "D"),
            photo("sea", "E"),
            photo("", "F"),
        ]);
        assert_eq!(tiles.len(), 5);
        assert!(matches!(&tiles[0], Tile::Folder { name, .. } if name == "City"));
        assert!(matches!(&tiles[1], Tile::Folder { name, .. } if name == "city"));
        assert!(matches!(&tiles[2], Tile::Folder { name, holds: 2, cover } if name == "sea" && cover == "B"));
        assert!(matches!(&tiles[3], Tile::Picture { name, .. } if name == "A"));
        assert!(matches!(&tiles[4], Tile::Picture { name, .. } if name == "F"));
    }
}
