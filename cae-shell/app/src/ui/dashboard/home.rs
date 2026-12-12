//! The first page: the time and the sky, the month, and the machine and what
//! it is playing at a glance.

use std::path::PathBuf;
use std::time::Duration;

use cae_core::{machine, weather};
use gpui::{App, Bounds, PathBuilder, Pixels, canvas, linear_color_stop, linear_gradient, point, AnyElement, AppContext, Context, FontWeight, IntoElement, ObjectFit, Render, ScrollWheelEvent, SharedString, Window, div, img, prelude::*, px, relative};

use super::pane::Reach;
use crate::ui::glyph::glyph;
use crate::ui::rsx;
use crate::{actions, clock, theme};

pub struct Home {
    reach: Reach,
    /// The month the calendar is turned to.
    month: (i32, u32),
    load: (i64, i64),
    song: Option<(SharedString, SharedString, bool)>,
    disk: i64,
    uptime: Duration,
    minute: Option<gpui::Task<()>>,
    face: Option<PathBuf>,
}

/// `3 h 12 min`, to the two largest units there are: nobody wants the
/// seconds of a machine that has been up a fortnight.
fn said(uptime: Duration) -> String {
    let minutes = uptime.as_secs() / 60;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} d {hours} h"),
    }
}

impl Home {
    pub fn new(reach: &Reach, cx: &mut Context<Self>) -> Home {
        // A microphone or network change cannot alter this page.
        let load = crate::ui::watch_value(cx, &reach.feeds.system, |feed| {
            (feed.value.cpu.round() as i64, feed.value.memory.round() as i64)
        }, |home| &mut home.load);
        let song = crate::ui::watch_value(cx, &reach.feeds.media, |feed| {
            feed.value.as_ref().map(|now| (now.display_title().into(), (&now.artist).into(), now.playing))
        }, |home| &mut home.song);
        crate::ui::redraw_on(cx, &reach.forecast);
        reach.forecast.update(cx, |forecast, cx| forecast.refresh(cx));

        cx.spawn(async move |home, cx| {
            let disk = cx.background_spawn(async { machine::disks().first().map_or(0., machine::Disk::percent) }).await;
            let _ = home.update(cx, |home: &mut Home, cx| {
                home.disk = disk.round() as i64;
                cx.notify();
            });
        })
        .detach();

        let (year, month, _) = clock::today();
        let face = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".face")).filter(|face| face.is_file());
        let mut home = Home { reach: reach.clone(), month: (year, month), load, song, disk: 0, uptime: Duration::ZERO, minute: None, face };
        home.set_visible(true, cx);
        home
    }

    pub(super) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if !visible {
            self.minute = None;
            return;
        }
        self.uptime = machine::uptime();
        self.minute = Some(cx.spawn(async move |home, cx| {
            loop {
                cx.background_executor().timer(clock::until_next_minute()).await;
                let uptime = cx.background_spawn(async { machine::uptime() }).await;
                if home.update(cx, |home: &mut Home, cx| {
                    home.uptime = uptime;
                    cx.notify();
                }).is_err() {
                    break;
                }
            }
        }));
    }

    fn turn(&mut self, by: i32, cx: &mut Context<Self>) {
        self.month = clock::month_after(self.month.0, self.month.1, by);
        cx.notify();
    }

    fn now(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (hour, minute, half) = clock::hour_and_minute(self.reach.units.twelve_hour);
        let forecast = self.reach.forecast.read(cx).weather.as_ref();
        // Without a forecast, use the local clock for the illustration.
        let day = forecast.map_or_else(|| {
            let (hour, _, _) = clock::hour_and_minute(false);
            (6..18).contains(&hour.parse::<u8>().unwrap_or_default())
        }, |weather| weather.now.daylight);
        let sky = forecast.map(|weather| {
            let now = &weather.now;
            rsx! {
                <div class="flex flex-col gap-[10px]">
                    <div class="flex items-center gap-[10px]">
                        {glyph(weather::symbol(now.code, now.daylight), px(29.)).text_color(theme::accent_ink())}
                        <div text_size={px(30.)} font_weight={FontWeight::MEDIUM} font_features={theme::tabular()}>
                            {self.reach.units.degrees(now.celsius)}
                        </div>
                    </div>
                    <div class="flex flex-col gap-[3px]">
                        <div text_size={px(14.)} font_weight={FontWeight::MEDIUM}>{weather::condition(now.code)}</div>
                        {...(!weather.place.city.is_empty()).then(|| rsx! {
                            <div class="truncate" text_size={px(13.)} text_color={theme::text_dim()}>{weather.place.city.clone()}</div>
                        })}
                    </div>
                    {...weather.days.first().map(|day| rsx! {
                        <div class="flex items-center gap-[14px]" text_size={px(12.5)} text_color={theme::text_dim()} font_features={theme::tabular()}>
                            <div class="flex items-center gap-[3px]">{glyph("arrow_upward", px(14.))}{self.reach.units.degrees(day.high)}</div>
                            <div class="flex items-center gap-[3px]">{glyph("arrow_downward", px(14.))}{self.reach.units.degrees(day.low)}</div>
                        </div>
                    })}
                </div>
            }
        });

        rsx! {
            <div class="relative flex flex-col flex-none justify-between w-[244px] h-full px-[24px] py-[30px]" rounded_bl={theme::RADIUS} bg={theme::glass_well()}>
                {horizon(day)}
                <div class="flex flex-col gap-[4px]">
                    <div class="flex items-baseline" text_size={px(if half.is_empty() { 62. } else { 51. })} line_height={px(68.)} font_weight={FontWeight::MEDIUM} font_features={theme::tabular()}>
                        {hour}
                        <div text_color={theme::accent_ink()}>{":"}</div>
                        {minute}
                        {...(!half.is_empty()).then(|| rsx! {
                            <div class="pl-[6px]" text_size={px(16.)} font_weight={FontWeight::MEDIUM} text_color={theme::text_dim()}>{half}</div>
                        })}
                    </div>
                    <div text_size={px(13.5)} text_color={theme::text_dim()}>{clock::long_date()}</div>
                </div>
                {...sky}
                {...forecast.is_none().then(|| rsx! {
                    <div class="flex items-center gap-[8px]" text_size={px(13.)} text_color={theme::text_dim()}>
                        {glyph("cloud_off", px(18.))}{"No forecast available"}
                    </div>
                })}
            </div>
        }
    }

    fn calendar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (year, month) = self.month;
        let today = clock::today();
        let monday_first = clock::week_starts_on_monday();
        let first = clock::weekday_of(year, month, 1);
        let lead = if monday_first { first } else { (first + 1) % 7 };
        let days = clock::days_in(year, month);
        let is_this_month = (year, month) == (today.0, today.1);

        let cells: Vec<AnyElement> = (0..42)
            .map(|cell| {
                let day = cell as i64 - lead as i64 + 1;
                if day < 1 || day > days as i64 {
                    return rsx! { <div class="flex-none size-[40px]" /> }.into_any_element();
                }
                let column = cell % 7;
                let weekend = if monday_first { column >= 5 } else { column == 0 || column == 6 };
                let is_today = is_this_month && day as u32 == today.2;
                rsx! {
                    <div
                        class="flex flex-none items-center justify-center size-[40px]"
                        rounded={px(20.)}
                        text_size={px(13.5)}
                        font_features={theme::tabular()}
                        text_color={if is_today { theme::on_accent() } else if weekend { theme::text_dim() } else { theme::text() }}
                        when={(is_today, |day| day.bg(theme::accent()).shadow(theme::glass_rim()).font_weight(FontWeight::SEMIBOLD))}
                    >
                        {day.to_string()}
                    </div>
                }
                .into_any_element()
            })
            .collect();

        let turner = |symbol: &'static str, id: &'static str, by: i32, cx: &mut Context<Self>| {
            rsx! {
                <div
                    id={id}
                    class="flex flex-none items-center justify-center size-[32px] rounded-full cursor-pointer"
                    text_color={theme::text_dim()}
                    hover={|style| style.bg(theme::white(0.08)).text_color(theme::text())}
                    onClick={cx.listener(move |home, _, _, cx| home.turn(by, cx))}
                >
                    {glyph(symbol, px(18.))}
                </div>
            }
        };

        rsx! {
            <div
                id="calendar"
                class="flex flex-col flex-none items-center w-[320px] h-full px-[20px] pt-[36px]"
                onScrollWheel={cx.listener(|home, event: &ScrollWheelEvent, _, cx| {
                    let down = f32::from(event.delta.pixel_delta(px(20.)).y) < 0.;
                    home.turn(if down { 1 } else { -1 }, cx);
                })}
            >
                <div class="flex flex-none items-center justify-between w-full pb-[18px]">
                    {turner("chevron_left", "earlier", -1, cx)}
                    <div
                        id="this-month"
                        class="flex-none px-[10px] py-[4px] cursor-pointer"
                        rounded={px(8.)}
                        text_size={px(16.)}
                        font_weight={FontWeight::MEDIUM}
                        hover={|style| style.bg(theme::white(0.06))}
                        onClick={cx.listener(|home, _, _, cx| {
                            let (year, month, _) = clock::today();
                            home.month = (year, month);
                            cx.notify();
                        })}
                    >
                        {format!("{} {year}", clock::month_name(month))}
                    </div>
                    {turner("chevron_right", "later", 1, cx)}
                </div>
                <div class="flex flex-none w-[280px]">
                    {for initial in clock::weekday_initials() {
                        <div class="flex flex-none items-center justify-center size-[40px]" text_size={px(12.)} font_weight={FontWeight::MEDIUM} text_color={theme::text_dim()}>
                            {initial}
                        </div>
                    }}
                </div>
                <div class="flex flex-wrap flex-none w-[280px]">{...cells}</div>
            </div>
        }
    }

    fn somebody(&self) -> impl IntoElement {
        let name = std::env::var("USER").unwrap_or_default();
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        rsx! {
            <div class="flex flex-none items-center gap-[14px]">
                {match &self.face {
                    Some(face) => rsx! { <img src={face.clone()} class="flex-none size-[52px]" rounded={px(26.)} object_fit={ObjectFit::Cover} /> }
                        .into_any_element(),
                    None => rsx! {
                        <div class="flex flex-none items-center justify-center size-[52px] rounded-full" bg={theme::accent_tint(0.13)} text_color={theme::accent_ink()}>
                            {glyph("person", px(26.))}
                        </div>
                    }
                    .into_any_element(),
                }}
                <div class="flex flex-col flex-1 gap-[3px] min-w-[0px]">
                    <div class="truncate" text_size={px(18.)} font_weight={FontWeight::MEDIUM}>{name}</div>
                    <div class="truncate" text_size={px(13.)} text_color={theme::text_dim()}>
                        {if desktop.is_empty() { format!("Up {}", said(self.uptime)) } else { format!("{desktop} · Up {}", said(self.uptime)) }}
                    </div>
                </div>
            </div>
        }
    }

    fn machine(&self) -> impl IntoElement {
        let (cpu, memory) = self.load;
        let reading = |symbol: &'static str, name: &'static str, percent: i64| {
            rsx! {
                <div class="flex items-center gap-[12px]" text_size={px(13.)}>
                    <div class="flex flex-none items-center gap-[9px] w-[86px]">
                        <div text_color={theme::text_dim()}>{glyph(symbol, px(18.))}</div>
                        {name}
                    </div>
                    <div class="flex-1 h-[6px] rounded-full overflow-hidden" bg={theme::white(0.10)}>
                        <div class="h-full rounded-full" w={relative(percent.clamp(0, 100) as f32 / 100.)} bg={theme::accent()} />
                    </div>
                    <div class="flex-none w-[40px] text-right" font_features={theme::tabular()} font_weight={FontWeight::MEDIUM}>
                        {format!("{percent}%")}
                    </div>
                </div>
            }
        };
        rsx! {
            <div class="flex flex-col flex-1 justify-center gap-[20px]">
                {reading("memory", "CPU", cpu)}
                {reading("memory_alt", "Memory", memory)}
                {reading("hard_drive", "Disk", self.disk)}
            </div>
        }
    }

    fn playing(&self) -> impl IntoElement {
        let (title, artist, is_playing) = self.song.clone()
            .unwrap_or_else(|| ("Nothing is playing".into(), SharedString::default(), false));
        let there = self.song.is_some();
        let press = |symbol: &'static str, id: &'static str, action: &'static str| {
            rsx! {
                <div
                    id={id}
                    class="flex flex-none items-center justify-center size-[32px] rounded-full cursor-pointer"
                    text_color={theme::text()}
                    when={(id == "play", |button| button.bg(theme::highlight()).text_color(theme::accent_ink()))}
                    hover={|style| style.bg(theme::white(0.09)).text_color(theme::text())}
                    onClick={move |_, _, cx| actions::media(cx, action)}
                >
                    {glyph(symbol, px(20.))}
                </div>
            }
        };
        rsx! {
            <div class="flex flex-none items-center gap-[10px] h-[92px]">
                <div class="flex-none" text_color={if there { theme::accent() } else { theme::text_dim() }}>{glyph("music_note", px(20.))}</div>
                <div class="flex flex-col flex-1 gap-[2px] min-w-[0px]">
                    <div class="truncate" text_size={px(13.)} text_color={if there { theme::text() } else { theme::text_dim() }}>{title}</div>
                    {...(!artist.is_empty()).then(|| rsx! {
                        <div class="truncate" text_size={px(13.)} text_color={theme::text_dim()}>{artist}</div>
                    })}
                </div>
                {...there.then(|| rsx! {
                    <div class="flex flex-none items-center gap-[2px]">
                        {press("skip_previous", "previous", "Previous")}
                        {press(if is_playing { "pause" } else { "play_arrow" }, "play", "PlayPause")}
                        {press("skip_next", "next", "Next")}
                    </div>
                })}
            </div>
        }
    }
}

/// A small landscape between time and forecast. Three paths at the
/// final size, no image decode, timer, wallpaper copy or additional feed.
fn horizon(day: bool) -> impl IntoElement {
    let light = if day { theme::alert() } else { theme::accent_ink() };
    let tint = linear_gradient(150., linear_color_stop(theme::accent_tint(0.04), 0.), linear_color_stop(light.opacity(0.23), 1.));
    rsx! {
        <div class="absolute size-full" left={px(0.)} top={px(0.)} rounded_bl={theme::RADIUS} bg={tint}>
            {...(!day).then(|| rsx! {
                <div class="absolute size-full">
                    {for (x, y, d) in [(25., 156., 2.), (62., 185., 1.5), (95., 143., 2.), (113., 175., 2.5), (155., 130., 1.5), (218., 151., 2.)] {
                        <div class="absolute rounded-full" left={px(x)} top={px(y)} size={px(d)} bg={theme::white(0.60)} />
                    }}
                </div>
            })}
            <div class="absolute flex items-center justify-center size-[58px] rounded-full" left={px(148.)} top={px(134.)} bg={light.opacity(0.10)}>
                <div class="flex items-center justify-center size-[44px] rounded-full" bg={light.opacity(0.14)}>
                    <div class="size-[30px] rounded-full" bg={if day { light } else { theme::white(0.88) }} />
                </div>
            </div>
            <canvas
                class="absolute size-full"
                prepaint={|_, _, _| ()}
                paint={|bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                    let at = |x: f32, y: f32| point(bounds.origin.x + bounds.size.width * x, bounds.origin.y + bounds.size.height * y);
                    let bottom = at(0., 1.);
                    for (left, high, low, right, shade) in [
                        (0.50, 0.63, 0.35, 0.45, theme::accent_tint(0.24)),
                        (0.44, 0.39, 0.70, 0.48, theme::black(0.23)),
                        (0.56, 0.63, 0.43, 0.55, theme::black(0.43)),
                    ] {
                        let mut ridge = PathBuilder::fill();
                        ridge.move_to(at(0., left));
                        ridge.cubic_bezier_to(at(1., right), at(0.36, high), at(0.72, low));
                        ridge.line_to(at(1., 1.));
                        ridge.line_to(point(bottom.x + theme::RADIUS, bottom.y));
                        ridge.curve_to(point(bottom.x, bottom.y - theme::RADIUS), bottom);
                        ridge.close();
                        if let Ok(path) = ridge.build() {
                            window.paint_path(path, shade);
                        }
                    }
                }}
            />
        </div>
    }
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        rsx! {
            <div class="flex size-full">
                {self.now(cx)}
                {self.calendar(cx)}
                <div class="flex-none w-[1px] my-[32px]" bg={theme::white(0.08)} />
                <div class="flex flex-col flex-1 min-w-[0px] h-full px-[24px] pt-[36px]">
                    {self.somebody()}
                    {self.machine()}
                    <div class="flex-none h-[1px] w-full" bg={theme::white(0.08)} />
                    {self.playing()}
                </div>
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_it_has_been_up_is_said_in_the_two_largest_units() {
        assert_eq!(said(Duration::from_secs(45 * 60)), "45 min");
        assert_eq!(said(Duration::from_secs(3 * 3600 + 12 * 60 + 40)), "3 h 12 min");
        assert_eq!(said(Duration::from_secs(16 * 86_400 + 5 * 3600 + 59 * 60)), "16 d 5 h");
    }
}
