//! The first page: the time and the sky, the month, and the machine and what
//! it is playing at a glance.

use std::path::PathBuf;
use std::time::Duration;

use cae_core::{machine, weather};
use gpui::{AnyElement, AppContext, Context, FontWeight, IntoElement, ObjectFit, Render, ScrollWheelEvent, Window, div, img, prelude::*, px, relative};

use super::pane::Reach;
use crate::ui::glyph::glyph;
use crate::ui::rsx;
use crate::{actions, clock, theme};

pub struct Home {
    reach: Reach,
    /// The month the calendar is turned to.
    month: (i32, u32),
    disk: f64,
    uptime: Duration,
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
        crate::ui::redraw_on(cx, &reach.feeds.system);
        crate::ui::redraw_on(cx, &reach.feeds.media);
        crate::ui::redraw_on(cx, &reach.forecast);
        reach.forecast.update(cx, |forecast, cx| forecast.refresh(cx));

        // The minute turns while it is open.
        cx.spawn(async move |home, cx| {
            loop {
                cx.background_executor().timer(clock::until_next_minute()).await;
                if home.update(cx, |home: &mut Home, cx| {
                    home.uptime = machine::uptime();
                    cx.notify();
                }).is_err() {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |home, cx| {
            let disk = cx.background_spawn(async { machine::disks().first().map_or(0., machine::Disk::percent) }).await;
            let _ = home.update(cx, |home: &mut Home, cx| {
                home.disk = disk;
                cx.notify();
            });
        })
        .detach();

        let (year, month, _) = clock::today();
        let face = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".face")).filter(|face| face.is_file());
        Home { reach: reach.clone(), month: (year, month), disk: 0., uptime: machine::uptime(), face }
    }

    fn turn(&mut self, by: i32, cx: &mut Context<Self>) {
        self.month = clock::month_after(self.month.0, self.month.1, by);
        cx.notify();
    }

    fn now(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (hour, minute, half) = clock::hour_and_minute(self.reach.units.twelve_hour);
        let forecast = self.reach.forecast.read(cx).weather.as_ref();
        let sky = forecast.map(|weather| {
            let now = &weather.now;
            rsx! {
                <div class="flex flex-col gap-[6px]">
                    <div class="flex items-center gap-[12px]">
                        <div text_color={theme::accent()}>{glyph(weather::symbol(now.code, now.daylight), px(36.))}</div>
                        <div text_size={px(32.)} font_weight={FontWeight::MEDIUM} font_features={theme::tabular()}>
                            {self.reach.units.degrees(now.celsius)}
                        </div>
                    </div>
                    <div text_size={px(14.)}>{weather::condition(now.code)}</div>
                    <div class="truncate" text_size={px(13.)} text_color={theme::text_dim()}>{weather.place.city.clone()}</div>
                    {...weather.days.first().map(|day| rsx! {
                        <div class="flex items-center gap-[16px] pt-[6px]" text_size={px(13.)} text_color={theme::text_dim()} font_features={theme::tabular()}>
                            {format!("High {}", self.reach.units.degrees(day.high))}
                            {format!("Low {}", self.reach.units.degrees(day.low))}
                        </div>
                    })}
                </div>
            }
        });

        rsx! {
            <div class="flex flex-col flex-none justify-between w-[244px] h-full px-[24px] py-[36px]" rounded_bl={theme::RADIUS} bg={theme::glass_well()}>
                <div class="flex flex-col gap-[4px]">
                    <div class="flex items-baseline" text_size={px(if half.is_empty() { 62. } else { 51. })} line_height={px(68.)} font_weight={FontWeight::MEDIUM} font_features={theme::tabular()}>
                        {hour}
                        <div text_color={theme::accent()}>{":"}</div>
                        {minute}
                        {...(!half.is_empty()).then(|| rsx! {
                            <div class="pl-[6px]" text_size={px(16.)} font_weight={FontWeight::MEDIUM} text_color={theme::text_dim()}>{half}</div>
                        })}
                    </div>
                    <div text_size={px(13.5)} text_color={theme::text_dim()}>{clock::long_date()}</div>
                </div>
                {...sky}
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
                        rounded={px(12.)}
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
                        <div class="flex flex-none items-center justify-center size-[52px] rounded-full" bg={theme::glass_tile()} text_color={theme::text_dim()}>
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

    fn machine(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let system = &self.reach.feeds.system.read(cx).value;
        let reading = |symbol: &'static str, name: &'static str, percent: f64| {
            rsx! {
                <div class="flex items-center gap-[12px]" text_size={px(13.)}>
                    <div class="flex flex-none items-center gap-[9px] w-[86px]">
                        <div text_color={theme::text_dim()}>{glyph(symbol, px(18.))}</div>
                        {name}
                    </div>
                    <div class="flex-1 h-[5px] rounded-full overflow-hidden" bg={theme::white(0.09)}>
                        <div class="h-full rounded-full" w={relative((percent / 100.).clamp(0., 1.) as f32)} bg={theme::accent()} />
                    </div>
                    <div class="flex-none w-[40px] text-right" font_features={theme::tabular()} font_weight={FontWeight::MEDIUM}>
                        {format!("{}%", percent.round() as i64)}
                    </div>
                </div>
            }
        };
        rsx! {
            <div class="flex flex-col flex-1 justify-center gap-[20px]">
                {reading("memory", "CPU", system.cpu)}
                {reading("memory_alt", "Memory", system.memory)}
                {reading("hard_drive", "Disk", self.disk)}
            </div>
        }
    }

    fn playing(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let playing = self.reach.feeds.media.read(cx).value.as_ref();
        let (title, artist, is_playing) = match playing {
            Some(now) => (if now.title.is_empty() { now.identity.clone() } else { now.title.clone() }, now.artist.clone(), now.playing),
            None => ("Nothing is playing".to_string(), String::new(), false),
        };
        let there = playing.is_some();
        let press = |symbol: &'static str, id: &'static str, action: &'static str| {
            rsx! {
                <div
                    id={id}
                    class="flex flex-none items-center justify-center size-[32px] rounded-full"
                    text_color={if there { theme::text() } else { theme::text_faint() }}
                    when={(there && id == "play", |button| button.bg(theme::highlight()).text_color(theme::accent()))}
                    when={(there, |button| button.cursor_pointer().hover(|style| style.bg(theme::white(0.09)).text_color(theme::text())))}
                    onClick={move |_, _, cx| if there { actions::media(cx, action) }}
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
                <div class="flex flex-none items-center gap-[2px]">
                    {press("skip_previous", "previous", "Previous")}
                    {press(if is_playing { "pause" } else { "play_arrow" }, "play", "PlayPause")}
                    {press("skip_next", "next", "Next")}
                </div>
            </div>
        }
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
                    {self.machine(cx)}
                    <div class="flex-none h-[1px] w-full" bg={theme::white(0.08)} />
                    {self.playing(cx)}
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
