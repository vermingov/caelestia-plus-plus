//! What a notification is drawn with, wherever it is drawn: its face, its
//! body, its buttons, and how long ago it was. A toast, a row in the centre
//! and a group's heading are arrangements of these.

use std::cell::OnceCell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use cae_core::notifs::Notification;
use gpui::{
    AnyElement, App, Bounds, Div, FontStyle, FontWeight, HighlightStyle, ImageSource, InteractiveText, IntoElement, ObjectFit,
    PathBuilder, PathStyle, Pixels, Resource, SharedString, StrokeOptions, StyledImage, StyledText, Styled, UnderlineStyle,
    Window, canvas, div, img, point, prelude::*, px, rgba,
};
use lyon::tessellation::LineCap;

use super::markup;
use crate::theme;
use crate::ui::glyph::glyph;
use crate::ui::rsx;

pub const LOW: u8 = 0;
pub const CRITICAL: u8 = 2;

/// "now", "4m", "2h", "3d": how long ago something happened, as short as the
/// old shell said it.
pub fn ago(time: i64, now: i64) -> String {
    let minutes = (now - time).max(0) / 60_000;
    match (minutes / 1440, minutes / 60) {
        _ if minutes < 1 => "now".to_string(),
        (days, _) if days > 0 => format!("{days}d"),
        (_, hours) if hours > 0 => format!("{hours}h"),
        _ => format!("{minutes}m"),
    }
}

/// The glyph for a notification that brought no picture of its own, chosen
/// from what it says. The old shell's list, kept word for word: these are
/// the notifications this desktop sends itself, and they were the ones it
/// was written for.
fn fallback_glyph(summary: &str, urgency: u8) -> &'static str {
    const BY_WORD: [(&str, &str); 12] = [
        ("reboot", "restart_alt"),
        ("recording", "screen_record"),
        ("battery", "power"),
        ("screenshot", "screenshot_monitor"),
        ("welcome", "waving_hand"),
        ("time", "schedule"),
        ("a break", "schedule"),
        ("installed", "download"),
        ("update", "update"),
        ("unable to", "deployed_code_alert"),
        ("profile", "person"),
        ("file", "folder_copy"),
    ];
    let said = summary.to_lowercase();
    BY_WORD
        .iter()
        .find(|(word, _)| said.contains(word))
        .map_or(if urgency == CRITICAL { "release_alert" } else { "chat" }, |(_, glyph)| glyph)
}

fn icon_resource(path: &str) -> Resource {
    if path.contains("symbolic") && path.ends_with(".svg") {
        Resource::Embedded(format!("{}{path}", crate::assets::SYMBOLIC_PREFIX).into())
    } else {
        PathBuf::from(path).into()
    }
}

/// Keep exactly the resources requested by the avatar, including its fallback.
pub(super) fn pictures(image: &str, icon: &str) -> impl Iterator<Item = Resource> + use<> {
    let picture = (!image.is_empty()).then(|| Resource::from(PathBuf::from(image)));
    let badge = (!icon.is_empty()).then(|| icon_resource(icon));
    picture.into_iter().chain(badge)
}

fn icon(path: &str, size: Pixels, otherwise: impl Fn() -> AnyElement + 'static) -> AnyElement {
    let source = ImageSource::Resource(icon_resource(path));
    rsx! { <img src={source} class="flex-none" size={size} object_fit={ObjectFit::Contain} with_fallback={otherwise} /> }
        .into_any_element()
}

/// How far round a notification that reports progress has got, as a ring
/// outside its face.
fn ring(progress: i32, across: Pixels, colour: gpui::Hsla) -> impl IntoElement {
    let turn = (progress.clamp(0, 100) as f32 / 100.).min(0.9999);
    rsx! {
        <canvas
            class="absolute"
            top={px(-3.)}
            left={px(-3.)}
            size={across + px(6.)}
            prepaint={|_, _, _| ()}
            paint={move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                if turn <= 0.004 {
                    return;
                }
                let (centre, radius) = (bounds.center(), bounds.size.width / 2. - px(1.));
                let at = |turn: f32| {
                    let angle = (turn - 0.25) * std::f32::consts::TAU;
                    point(centre.x + radius * angle.cos(), centre.y + radius * angle.sin())
                };
                let round = StrokeOptions::default().with_line_width(2.).with_line_cap(LineCap::Round);
                let mut path = PathBuilder::stroke(px(2.)).with_style(PathStyle::Stroke(round));
                path.move_to(at(0.));
                // More than half a turn is two arcs: one cannot say which way
                // round it means.
                path.arc_to(point(radius, radius), px(0.), false, true, at(turn / 2.));
                path.arc_to(point(radius, radius), px(0.), false, true, at(turn));
                if let Ok(path) = path.build() {
                    window.paint_path(path, colour);
                }
            }}
        />
    }
}

/// A notification's face: the picture it brought, or its sender's icon, or a
/// glyph chosen from what it says. With a picture in the slot the sender's
/// icon rides on its corner, so that it is still clear who is speaking.
pub fn avatar(notif: &Notification, image: &str, app_icon: &str, urgency: u8, small: bool) -> impl IntoElement + use<> {
    let across = px(if small { 32. } else { 40. });
    let (ground, ink) = match urgency {
        CRITICAL => (rgba(0xff544929).into(), theme::alert()),
        LOW => (theme::white(0.045), theme::text_faint()),
        _ => (theme::accent_tint(0.13), theme::accent()),
    };
    let symbol = fallback_glyph(&notif.summary, urgency);
    let drawn = move || glyph(symbol, px(if small { 17. } else { 21. })).into_any_element();

    // A picture that will not load is treated as one that was never sent, so
    // the slot falls through to the next best thing rather than showing a
    // torn image.
    let face = if !image.is_empty() {
        let (behind, size) = (app_icon.to_string(), across * 0.6);
        rsx! {
            <img
                src={PathBuf::from(image)}
                class="size-full rounded-full"
                object_fit={ObjectFit::Cover}
                with_fallback={move || if behind.is_empty() { drawn() } else { icon(&behind, size, drawn) }}
            />
        }
        .into_any_element()
    } else if !app_icon.is_empty() {
        icon(app_icon, across * 0.6, drawn)
    } else {
        drawn()
    };

    rsx! {
        <div class="relative flex flex-none items-center justify-center rounded-full" size={across} bg={ground} text_color={ink}>
            {face}
            {...(!image.is_empty() && !app_icon.is_empty()).then(|| rsx! {
                <div
                    class="absolute flex items-center justify-center size-[17px] rounded-full"
                    right={px(-3.)}
                    bottom={px(-3.)}
                    bg={rgba(0x1b1b1fff)}
                    shadow={theme::ring(rgba(0x101013f2).into(), px(1.5))}
                >
                    {icon(app_icon, px(11.), || div().into_any_element())}
                </div>
            })}
            {...notif.progress.filter(|_| !small).map(|progress| ring(progress, across, ink))}
        </div>
    }
}

/// One of the sender's own buttons.
pub fn action(label: &str) -> Div {
    let label = if label.trim().is_empty() { "Open" } else { label.trim() };
    rsx! {
        <div
            class="flex flex-1 items-center justify-center min-w-[0px] h-[28px] px-[10px] cursor-pointer"
            rounded={px(8.)}
            bg={theme::glass_tile()}
            text_size={px(12.5)}
            text_color={theme::text()}
            hover={|style| style.bg(theme::white(0.13)).text_color(theme::text())}
        >
            <div class="min-w-[0px] truncate">{SharedString::from(label)}</div>
        </div>
    }
}

/// When something happened, in the corner of whatever it happened to.
pub fn time(when: i64, now: i64) -> Div {
    rsx! {
        <div class="flex-none" text_size={px(11.5)} font_features={theme::tabular()} text_color={theme::text_faint()}>
            {ago(when, now)}
        </div>
    }
}

/// The text of one displayed notification. The formatted body, folded
/// preview and copy button all use the same decoded text.
pub(super) struct Message {
    pub(super) summary: SharedString,
    whole: SharedString,
    preview: OnceCell<SharedString>,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    links: Vec<Range<usize>>,
    addresses: Vec<SharedString>,
}

impl Message {
    pub(super) fn new(notif: &Notification) -> Rc<Self> {
        let mut whole = String::new();
        let (mut styles, mut links, mut addresses) = (Vec::new(), Vec::new(), Vec::new());
        for run in markup::runs(&notif.body) {
            let start = whole.len();
            whole.push_str(&run.text);
            let range = start..whole.len();
            let linked = !run.href.is_empty();
            if linked {
                links.push(range.clone());
                addresses.push(run.href);
            }
            if run.bold || run.italic || run.underline || linked {
                styles.push((
                    range,
                    HighlightStyle {
                        color: (run.bold || linked).then(theme::text),
                        font_weight: run.bold.then_some(FontWeight::SEMIBOLD),
                        font_style: run.italic.then_some(FontStyle::Italic),
                        underline: (run.underline || linked).then(|| UnderlineStyle {
                            thickness: px(1.),
                            color: Some(theme::white(if linked { 0.3 } else { 0.56 })),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                ));
            }
        }
        Rc::new(Self {
            summary: SharedString::from(&notif.summary),
            whole: whole.into(),
            preview: OnceCell::new(),
            styles,
            links,
            addresses,
        })
    }

    pub(super) fn preview(&self) -> &SharedString {
        self.preview.get_or_init(|| {
            let line = markup::one_line(&self.whole);
            if line == self.whole { self.whole.clone() } else { line.into() }
        })
    }

    pub(super) fn body(self: &Rc<Self>, id: u32) -> impl IntoElement + use<> {
        let styled = StyledText::new(self.whole.clone()).with_highlights(self.styles.iter().cloned());
        let mut text = InteractiveText::new(("body", id as usize), styled);
        if !self.links.is_empty() {
            let message = Rc::clone(self);
            text = text.on_click(self.links.clone(), move |index, _, cx| open_link(message.addresses[index].clone(), cx));
        }
        rsx! {
            <div
                id={("body-scroll", id as usize)}
                class="pt-[5px] max-h-[220px] overflow-y-scroll"
                text_size={px(13.)}
                line_height={px(19.)}
                text_color={theme::text_dim()}
            >
                {text}
            </div>
        }
    }
}

/// Opens a link from a body in the browser.
///
/// The address was written by whoever sent the notification, so it is never
/// handed to a shell: only to `xdg-open`, as one argument, and only if it is
/// the kind of link a notification has any business containing. Started the
/// way an app is, away from the thread that draws: the browser it opens may
/// be starting for the first time.
fn open_link(address: SharedString, cx: &App) {
    if !markup::allowed(&address) {
        return;
    }
    cx.background_spawn(async move { cae_core::children::launch("xdg-open", &["xdg-open", &address]) }).detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_symbolic_badge_uses_the_tinted_resource() {
        let path = "/home/local/.icons/sample-symbolic.svg";
        assert_eq!(pictures(path, path).collect::<Vec<_>>(), [
            PathBuf::from(path).into(),
            Resource::Embedded(format!("{}{path}", crate::assets::SYMBOLIC_PREFIX).into()),
        ]);
        assert_eq!(pictures("", "/icons/sample.svg").collect::<Vec<_>>(), [
            Resource::from(PathBuf::from("/icons/sample.svg")),
        ]);
        assert!(pictures("", "").next().is_none());
    }

    #[test]
    fn message_keeps_decoded_link_offsets_and_flattens_only_when_asked() {
        let message = Message::new(&Notification {
            body: r#"Ü<br><a href="https://example.com">ø &amp; δ</a> &lt;i&gt;"#.into(),
            ..Default::default()
        });
        assert!(message.preview.get().is_none());
        assert_eq!(message.whole.as_str(), "Ü\nø & δ <i>");
        assert_eq!(message.addresses, ["https://example.com"]);
        assert_eq!(&message.whole[message.links[0].clone()], "ø & δ");
        assert_eq!(message.preview().as_str(), "Ü ø & δ <i>");
    }

    #[test]
    fn styled_link_fragments_share_the_destination_and_keep_their_click_ranges() {
        let message = Message::new(&Notification {
            body: r#"<a HREF=" HTTPS://example.com/long/path?a=1&amp;b=2 ">ø<b>β</b><a href='file:/tmp'>x</a>🙂</a>"#.into(),
            ..Default::default()
        });
        let linked: Vec<_> = message.links.iter().map(|range| &message.whole[range.clone()]).collect();
        assert_eq!(linked, ["ø", "β", "🙂"]);
        assert_eq!(message.addresses.len(), linked.len());
        let target = &message.addresses[0];
        assert_eq!(target.as_str(), "HTTPS://example.com/long/path?a=1&b=2");
        assert!(message.addresses.iter().all(|address| address.as_ptr() == target.as_ptr()));
    }

    #[test]
    fn how_long_ago_is_said_in_the_largest_unit_that_fits() {
        let minute = 60_000;
        assert_eq!(ago(0, 59_000), "now");
        assert_eq!(ago(0, 4 * minute), "4m");
        assert_eq!(ago(0, 125 * minute), "2h");
        assert_eq!(ago(0, 3 * 1440 * minute + 5), "3d");
        // A clock that went backwards is not a notification from the future.
        assert_eq!(ago(10 * minute, 0), "now");
    }

    #[test]
    fn a_notification_without_a_picture_gets_a_glyph_from_what_it_says() {
        assert_eq!(fallback_glyph("Screenshot taken", 1), "screenshot_monitor");
        assert_eq!(fallback_glyph("Battery low", CRITICAL), "power");
        assert_eq!(fallback_glyph("Something else", CRITICAL), "release_alert");
        assert_eq!(fallback_glyph("Hello", 1), "chat");
    }
}
