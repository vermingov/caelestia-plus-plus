//! How the desktop looks: the wallpaper, the colours taken from it, and what
//! is behind the windows when there is no wallpaper.

use std::path::{Path, PathBuf};
use std::time::Duration;

use cae_core::launcher::{variants, wallpapers};
use cae_core::{scheme, thumbs};
use gpui::{
    App, AppContext, Bounds, Context, Entity, FontWeight, IntoElement, ObjectFit, PathBuilder,
    Pixels, Render, SharedString, Task, Window, canvas, div, img, linear_color_stop, linear_gradient, point, prelude::*, px,
};

use super::super::Page;
use super::super::frame::{Reach, page_width};
use super::super::list::ListPage;
use super::super::rows::{page, pressable, rule};
use super::super::schema;
use crate::theme;
use crate::ui::controls::switch;
use crate::ui::glyph::glyph;
use crate::ui::pictures::Pictures;
use crate::ui::rsx;

mod colours;
mod gallery;
pub use colours::Colours;
pub use gallery::Wallpapers;

/// A scheme is a dozen files rewritten by another program.
const SETTLED: Duration = Duration::from_millis(1600);
fn file_name(path: &str) -> String {
    Path::new(path).file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Keep the CLI identifiers intact for selection and prettify only their labels.
fn scheme_name(name: &str, flavour: &str) -> String {
    if name.is_empty() {
        return "System default".into();
    }
    let flavour = if flavour == "default" { "" } else { flavour };
    let mut label = String::with_capacity(name.len() + flavour.len() + 1);
    for word in [name, flavour].into_iter().flat_map(|part| part.split(['-', '_', ' '])) {
        let mut letters = word.chars();
        let Some(first) = letters.next() else { continue };
        if !label.is_empty() {
            label.push(' ');
        }
        label.extend(first.to_uppercase());
        label.push_str(letters.as_str());
    }
    label
}

fn variant_name(id: &str) -> &str {
    variants::ALL.iter().find(|variant| variant.id == id).map_or(id, |variant| variant.name)
}

const ROUNDED: Pixels = px(14.);

/// A picture with its corners rounded, or the glass it would sit on while
/// there is no small copy of it yet. The picture rounds its own corners: a
/// box clips what is in it to its edges, and not to the curve of them.
fn picture(source: Option<&PathBuf>, width: Pixels, height: Pixels) -> gpui::Div {
    rsx! {
        <div class="relative flex flex-none items-center justify-center" w={width} h={height} rounded={ROUNDED} bg={theme::glass_well()}>
            {...source.map(|source| rsx! {
                <img src={source.clone()} class="flex-none" w={width} h={height} rounded={ROUNDED} object_fit={ObjectFit::Cover} />
            })}
        </div>
    }
}

/// A small landscape in the current scheme when there is no wallpaper.
/// Draw the hills at the preview size, with the same corners as a picture.
fn landscape() -> gpui::Div {
    let sky = linear_gradient(165., linear_color_stop(theme::accent_tint(0.14), 0.), linear_color_stop(theme::alert().opacity(0.82), 1.));
    rsx! {
        <div class="relative size-full" rounded={ROUNDED} bg={sky}>
            <div class="absolute flex items-center justify-center size-[54px] rounded-full" left={gpui::relative(0.64)} top={px(24.)} bg={theme::white(0.09)}>
                <div class="size-[38px] rounded-full" bg={theme::white(0.88)} />
            </div>
            {for (x, y, size) in [(0.12, 0.26, 2.), (0.25, 0.13, 3.), (0.46, 0.28, 2.), (0.58, 0.17, 1.5), (0.88, 0.34, 2.)] {
                <div class="absolute rounded-full" size={px(size)} left={gpui::relative(x)} top={gpui::relative(y)} bg={theme::white(0.64)} />
            }}
            <canvas
                class="absolute size-full"
                prepaint={|_, _, _| ()}
                paint={|bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                    let at = |x: f32, y: f32| point(bounds.origin.x + bounds.size.width * x, bounds.origin.y + bounds.size.height * y);
                    let (left, right) = (at(0., 1.), at(1., 1.));
                    for (start, high, low, end, colour) in [
                        (0.51, 0.02, 0.95, 0.42, theme::accent_tint(0.46)),
                        (0.54, 0.98, 0.13, 0.49, theme::black(0.26)),
                        (0.57, 0.30, 0.92, 0.62, theme::black(0.32)),
                        (0.72, 1.01, 0.30, 0.57, theme::black(0.40)),
                    ] {
                        let mut path = PathBuilder::fill();
                        path.move_to(at(0., start));
                        path.cubic_bezier_to(at(1., end), at(0.30, high), at(0.68, low));
                        path.line_to(point(right.x, right.y - ROUNDED));
                        path.curve_to(point(right.x - ROUNDED, right.y), right);
                        path.line_to(point(left.x + ROUNDED, left.y));
                        path.curve_to(point(left.x, left.y - ROUNDED), left);
                        path.close();
                        if let Ok(path) = path.build() {
                            window.paint_path(path, colour);
                        }
                    }
                }}
            />
        </div>
    }
}

pub struct Look {
    reach: Reach,
    rest: Entity<ListPage>,
    wallpaper: Option<String>,
    preview: Option<PathBuf>,
    set: scheme::Current,
    images: Pictures,
    refresh: Option<Task<()>>,
}

impl Look {
    pub fn new(reach: &Reach, window: &mut Window, cx: &mut Context<Self>) -> Look {
        crate::ui::redraw_on(cx, &reach.store);
        let rest = cx.new(|cx| ListPage::new(schema::LOOK, reach, window, cx));
        let mut look = Look {
            reach: reach.clone(),
            rest,
            wallpaper: None,
            preview: None,
            set: scheme::current(),
            images: Pictures::new(cx),
            refresh: None,
        };
        // The shared settings feed also watches the wallpaper path and scheme.
        let follow = cx.observe(&reach.feeds.settings, |look: &mut Look, _, cx| look.look(Duration::ZERO, cx));
        cx.on_release(move |_, _| drop(follow)).detach();
        look.look(Duration::ZERO, cx);
        look
    }

    fn look(&mut self, after: Duration, cx: &mut Context<Self>) {
        // Replacing the task cancels a stale result if another file changed.
        let appearance = || {
            let wallpaper = wallpapers::current();
            let preview = wallpaper.as_ref().and_then(|path| thumbs::thumbnail(Path::new(path)));
            (wallpaper, preview, scheme::current())
        };
        self.refresh = Some(crate::ui::read_after(cx, after, appearance, |look, (wallpaper, preview, scheme)| {
            if look.wallpaper == wallpaper && look.preview == preview && look.set == scheme {
                return false;
            }
            (look.wallpaper, look.preview, look.set) = (wallpaper, preview, scheme);
            true
        }));
    }

    fn set_dark(&mut self, dark: bool, cx: &mut Context<Self>) {
        self.set.mode = if dark { "dark" } else { "light" }.to_string();
        cx.background_spawn(async move { scheme::set_dark(dark) }).detach();
        self.look(SETTLED, cx);
        cx.notify();
    }
}

/// The same roles and order used by the scheme picker. The palette is
/// already loaded by the shell, so the preview never runs the scheme CLI.
fn active_colours() -> gpui::Div {
    let swatches = [
        theme::accent(),
        theme::coloured("secondary", 0xe7bab6ff),
        theme::alert(),
        theme::coloured("error", 0xff6879ff),
        theme::coloured("surface", 0x191415ff),
    ];
    rsx! {
        <div class="flex flex-none items-center h-[24px]">
            {for (index, colour) in swatches.into_iter().enumerate() {
                <div
                    class="flex-1 h-full"
                    when={(index == 0, |swatch| swatch.flex_none().w(gpui::relative(0.32)).rounded_l(px(8.)))}
                    when={(index == swatches.len() - 1, |swatch| swatch.rounded_r(px(8.)))}
                    bg={colour}
                />
            }}
        </div>
    }
}

impl Render for Look {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.reach.store.read(cx).flag(super::super::store::shell("background.wallpaperEnabled"), true);
        let name = match (&self.wallpaper, shown) {
            (_, false) => "Wallpaper off".to_string(),
            (Some(path), true) => file_name(path),
            (None, true) => "Choose a wallpaper".to_string(),
        };
        let preview = self.preview.as_ref().filter(|_| shown);
        self.images.keep_one(preview, window, cx);
        let (dark, nav) = (self.set.is_dark(), self.reach.nav.clone());
        let to_colours = nav.clone();
        let width = (page_width(window) - px(14.)) * 0.50;
        let height = px(194.);
        let shade = linear_gradient(180., linear_color_stop(theme::black(0.), 0.), linear_color_stop(theme::black(0.84), 1.));

        rsx! {
            <div base={page()} class="pb-[0px]" image_cache={self.images.cache()}>
                <div class="flex flex-none gap-[14px] pb-[14px]">
                    <div
                        base={picture(preview, width, height)}
                        id="wallpapers"
                        class="cursor-pointer"
                        onClick={move |_, window, cx| nav.go(Page::Wallpapers, window, cx)}
                    >
                        {...preview.is_none().then(landscape)}
                        <div
                            class="absolute flex flex-col justify-end w-full h-[112px] px-[16px] pb-[15px] gap-[4px]"
                            bottom={px(0.)}
                            rounded={ROUNDED}
                            bg={shade}
                            text_color={theme::white(1.)}
                        >
                            <div class="flex items-center gap-[7px]" text_size={px(13.)} text_color={theme::white(0.91)}>
                                {glyph("wallpaper", px(16.))}
                                {"Wallpaper"}
                            </div>
                            <div class="flex items-center gap-[6px]">
                                <div class="flex-1 min-w-[0px] truncate" text_size={px(18.)} font_weight={FontWeight::SEMIBOLD}>{name}</div>
                                {glyph("chevron_right", px(18.))}
                            </div>
                        </div>
                        <div class="absolute size-full" rounded={ROUNDED} shadow={theme::glass_rim()} hover={|style| style.bg(theme::white(0.06))} />
                    </div>
                    <div class="flex flex-col flex-1 min-w-[0px] px-[18px]" h={height} rounded={ROUNDED} bg={theme::settings_group()}>
                        <div
                            id="colours"
                            class="flex flex-col flex-1 justify-center gap-[9px] cursor-pointer mx-[-12px] px-[12px] my-[5px]"
                            rounded={px(10.)}
                            hover={|style| style.bg(theme::white(0.05))}
                            onClick={move |_, window, cx| to_colours.go(Page::Colours, window, cx)}
                        >
                            <div class="flex items-center gap-[7px]" text_size={px(13.)} text_color={theme::text_dim()}>
                                {glyph("palette", px(17.)).text_color(theme::accent_ink())}
                                <div class="flex-1">{"Colour scheme"}</div>
                                {glyph("chevron_right", px(18.))}
                            </div>
                            <div class="flex flex-col gap-[2px] min-w-[0px]">
                                <div class="truncate" text_size={px(18.)} font_weight={FontWeight::SEMIBOLD}>{scheme_name(&self.set.name, &self.set.flavour)}</div>
                                {...(!self.set.variant.is_empty()).then(|| rsx! {
                                    <div class="truncate" text_size={px(13.)} text_color={theme::text_dim()}>
                                        {SharedString::from(variant_name(&self.set.variant))}
                                    </div>
                                })}
                            </div>
                            {active_colours()}
                        </div>
                        {rule()}
                        <div
                            base={pressable(div())}
                            id="dark"
                            class="flex flex-none items-center gap-[8px] h-[44px] my-[5px]"
                            onClick={cx.listener(move |look, _, _, cx| look.set_dark(!dark, cx))}
                        >
                            {glyph(if dark { "dark_mode" } else { "light_mode" }, px(18.)).text_color(theme::accent_ink())}
                            <div class="flex-1" text_size={px(14.)}>{"Dark theme"}</div>
                            {switch(dark)}
                        </div>
                    </div>
                </div>
                {self.rest.clone()}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{scheme_name, variant_name};

    #[test]
    fn scheme_labels_keep_custom_names_and_handle_missing_state() {
        assert_eq!(scheme_name("catppuccin", "mocha"), "Catppuccin Mocha");
        assert_eq!(scheme_name("myPalette", "default"), "MyPalette");
        assert_eq!(scheme_name("dark-forest", "deep_blue"), "Dark Forest Deep Blue");
        assert_eq!(scheme_name("", ""), "System default");
        assert_eq!(variant_name("tonalspot"), "Tonal Spot");
        assert_eq!(variant_name("custom"), "custom");
    }
}
