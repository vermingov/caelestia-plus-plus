//! How hard the machine is working: the processor and the graphics card,
//! memory, the disks, the network and the battery.
//!
//! Read while this page is up and not otherwise. The bar already keeps the
//! loads and the memory; the temperatures, the disks and the traffic are
//! this page's own, and cost nothing when nobody is looking at them.

use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use cae_core::{config, machine};
use gpui::{
    AnyElement, AppContext, Bounds, Context, FontWeight, Hsla, IntoElement, PathBuilder, Pixels, Render, SharedString, Styled, Task, Window,
    canvas, div, point, prelude::*, px, relative,
};

use super::pane::Reach;
use crate::theme;
use crate::ui::dial::{Dial, dial};
use crate::ui::glyph::glyph;
use crate::ui::gpu;
use crate::ui::rsx;

/// How many readings of the network are kept: a minute of them, at the rate
/// they are usually taken.
const HISTORY: usize = 60;
/// How often the disks are looked at. They fill at the pace of a download,
/// not of a frame.
const DISKS_EVERY: Duration = Duration::from_secs(10);

/// Which of the page's parts the settings leave on it.
struct Shown {
    cpu: bool,
    gpu: bool,
    memory: bool,
    storage: bool,
    network: bool,
    battery: bool,
    fahrenheit: bool,
    every: Duration,
}

impl Shown {
    fn from_shell(shell: &serde_json::Value) -> Shown {
        let flag = |path, otherwise| config::flag(shell, path, otherwise);
        let every = config::lookup(shell, "dashboard.resourceUpdateInterval").and_then(serde_json::Value::as_u64).unwrap_or(1000);
        Shown {
            cpu: flag("dashboard.performance.showCpu", true),
            gpu: flag("dashboard.performance.showGpu", true),
            memory: flag("dashboard.performance.showMemory", true),
            storage: flag("dashboard.performance.showStorage", true),
            network: flag("dashboard.performance.showNetwork", true),
            battery: flag("dashboard.performance.showBattery", true),
            fahrenheit: flag("services.useFahrenheitPerformance", false),
            every: Duration::from_millis(every.clamp(250, 10_000)),
        }
    }
}

/// What is read on every tick.
#[derive(PartialEq)]
struct Reading {
    cpu_celsius: Option<f64>,
    traffic: machine::Traffic,
}

pub struct Performance {
    reach: Reach,
    shown: Shown,
    cpu_name: SharedString,
    reading: Option<Reading>,
    disks: Vec<machine::Disk>,
    /// Which disk the storage part is about, by where it is mounted.
    disk: String,
    history: Rc<VecDeque<[f64; 2]>>,
    sampling: Option<Task<()>>,
    storage_read: Option<Task<()>>,
    system: Option<gpui::Subscription>,
}

fn record(history: &mut VecDeque<[f64; 2]>, traffic: machine::Traffic) {
    if history.len() == HISTORY {
        history.pop_front();
    }
    history.push_back([traffic.down, traffic.up]);
}

impl Performance {
    pub fn new(reach: &Reach, cx: &mut Context<Self>) -> Performance {
        let shown = Shown::from_shell(reach.feeds.shell(cx));
        if shown.cpu {
            cx.spawn(async move |page, cx| {
                let name = cx.background_spawn(async { machine::cpu_name() }).await;
                let _ = page.update(cx, |page: &mut Performance, cx| {
                    page.cpu_name = name.into();
                    cx.notify();
                });
            })
            .detach();
        }

        let mut page = Performance {
            reach: reach.clone(),
            shown,
            cpu_name: SharedString::default(),
            reading: None,
            disks: Vec::new(),
            disk: String::new(),
            history: Rc::default(),
            sampling: None,
            storage_read: None,
            system: None,
        };
        page.set_visible(true, cx);
        page
    }

    pub(super) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if !visible {
            self.system = None;
            self.sampling = None;
            self.storage_read = None;
            return;
        }
        let shown = &self.shown;
        if shown.cpu || shown.gpu || shown.memory || shown.battery {
            self.system = Some(cx.observe(&self.reach.feeds.system, |_, _, cx| cx.notify()));
        }
        if shown.cpu || shown.network {
            self.sampling = Some(self.sample(cx));
        }
        if shown.storage {
            self.storage_read = Some(Self::read_disks(cx));
        }
    }

    fn sample(&self, cx: &mut Context<Self>) -> Task<()> {
        let (every, cpu, network) = (self.shown.every, self.shown.cpu, self.shown.network);
        cx.spawn(async move |page, cx| {
            // A fresh baseline on each visit keeps time on another tab out
            // of the first rate, and the initial /proc read off the UI thread.
            let mut meter = cx.background_spawn(async move { network.then(machine::TrafficMeter::new) }).await;
            loop {
                cx.background_executor().timer(every).await;
                let (reading, held) = cx
                    .background_spawn(async move {
                        let cpu_celsius = if cpu { machine::cpu_celsius() } else { None };
                        let traffic = meter.as_mut().map(machine::TrafficMeter::read).unwrap_or_default();
                        (Reading { cpu_celsius, traffic }, meter)
                    })
                    .await;
                meter = held;
                let landed = page.update(cx, |page: &mut Performance, cx| {
                    if network {
                        record(Rc::make_mut(&mut page.history), reading.traffic);
                    } else if page.reading.as_ref() == Some(&reading) {
                        return;
                    }
                    page.reading = Some(reading);
                    cx.notify();
                });
                if landed.is_err() {
                    break;
                }
            }
        })
    }

    fn read_disks(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |page, cx| {
            loop {
                let disks = cx.background_spawn(async { machine::disks() }).await;
                let landed = page.update(cx, |page: &mut Performance, cx| {
                    if disks == page.disks {
                        return;
                    }
                    if !disks.iter().any(|disk| disk.mount == page.disk) {
                        page.disk = disks.first().map(|disk| disk.mount.clone()).unwrap_or_default();
                    }
                    page.disks = disks;
                    cx.notify();
                });
                if landed.is_err() {
                    break;
                }
                cx.background_executor().timer(DISKS_EVERY).await;
            }
        })
    }

    fn degrees(&self, celsius: Option<f64>) -> String {
        match celsius {
            Some(celsius) if self.shown.fahrenheit => format!("{}°F", (celsius * 1.8 + 32.).round() as i64),
            Some(celsius) => format!("{}°C", celsius.round() as i64),
            None => "No sensor".to_string(),
        }
    }

    /// The processor, or the graphics card: what it is, how busy, how hot.
    fn worker(
        &self, symbol: &'static str, what: &'static str, name: SharedString, busy: Option<f64>,
        celsius: Option<f64>, vram: Option<(u64, u64)>,
    ) -> gpui::Div {
        // Hot is where a laptop starts to slow itself down to cool off.
        let hot = celsius.is_some_and(|celsius| celsius >= 90.);
        let warmth = (celsius.unwrap_or(0.) / 100.).clamp(0., 1.) as f32;
        rsx! {
            <div class="flex flex-1 items-center gap-[20px] min-w-[0px] px-[24px] py-[20px]">
                <div class="relative flex flex-none items-center justify-center size-[92px]">
                    <div class="absolute">{dial(busy.unwrap_or(0.), Dial::gauge(px(92.), px(6.)))}</div>
                    <div class="flex flex-col items-center">
                        <div text_size={px(20.)} font_weight={FontWeight::MEDIUM} font_features={theme::tabular()}>
                            {busy.map_or_else(|| "—".to_string(), |busy| format!("{}%", busy.round() as i64))}
                        </div>
                    </div>
                </div>
                <div class="flex flex-col flex-1 gap-[6px] min-w-[0px]">
                    <div class="flex items-center gap-[8px]" text_size={px(15.)} font_weight={FontWeight::MEDIUM}>
                        <div text_color={theme::text_dim()}>{glyph(symbol, px(18.))}</div>
                        {what}
                    </div>
                    <div class="truncate" text_size={px(12.)} text_color={theme::text_dim()}>{name}</div>
                    <div class="flex items-center gap-[8px] pt-[6px]" text_size={px(12.)} text_color={if hot { theme::alert() } else { theme::text_dim() }}>
                        {glyph(if hot { "thermometer_alert" } else { "thermometer" }, px(16.))}
                        <div font_features={theme::tabular()}>{self.degrees(celsius)}</div>
                        {...vram.map(|memory| rsx! {
                            <div class="flex-1 text-right" font_features={theme::tabular()} text_color={theme::text_dim()}>{gpu::vram(memory)}</div>
                        })}
                    </div>
                    <div class="flex-none h-[5px] rounded-full overflow-hidden" bg={theme::white(0.07)}>
                        <div class="h-full rounded-full" w={relative(warmth)} bg={if hot { theme::alert() } else { theme::white(0.45) }} />
                    </div>
                </div>
            </div>
        }
    }

    /// Align the gauges when storage has an extra row of disk buttons.
    fn gauge_bottom(&self) -> Pixels {
        px(if self.shown.storage && self.disks.len() > 1 { 52. } else { 16. })
    }

    fn memory(&self, cx: &Context<Self>) -> gpui::Div {
        let system = &self.reach.feeds.system.read(cx).value;
        rsx! {
            <div class="flex flex-col flex-1 items-center justify-center gap-[10px] min-w-[0px] pt-[16px]" pb={self.gauge_bottom()}>
                <div class="relative flex flex-none items-center justify-center size-[84px]">
                    <div class="absolute">{dial(system.memory, Dial::gauge(px(84.), px(6.)))}</div>
                    <div text_size={px(18.)} font_weight={FontWeight::MEDIUM} font_features={theme::tabular()}>
                        {format!("{}%", system.memory.round() as i64)}
                    </div>
                </div>
                <div class="flex items-center gap-[7px]" text_size={px(14.)} font_weight={FontWeight::MEDIUM}>
                    <div text_color={theme::text_dim()}>{glyph("memory_alt", px(16.))}</div>
                    {"Memory"}
                </div>
                <div text_size={px(12.)} text_color={theme::text_dim()} font_features={theme::tabular()}>
                    {format!("{:.1} of {:.1} GB", system.memory_used_gb, system.memory_total_gb)}
                </div>
            </div>
        }
    }

    fn storage(&self, cx: &mut Context<Self>) -> gpui::Div {
        let chosen = self.disks.iter().find(|disk| disk.mount == self.disk);
        let (percent, amount) = match chosen {
            Some(disk) => (disk.percent(), format!("{} of {}", machine::bytes(disk.used as f64), machine::bytes(disk.total as f64))),
            None => (0., "No disks".to_string()),
        };
        let others: Vec<AnyElement> = self
            .disks
            .iter()
            .filter(|_| self.disks.len() > 1)
            .enumerate()
            .map(|(index, disk)| {
                let (mount, is_chosen) = (disk.mount.clone(), disk.mount == self.disk);
                // The last part of where it is mounted is what it is called:
                // the whole path of a plugged-in disk is mostly its owner.
                let name = if disk.mount == "/" { "System".to_string() } else { disk.mount.rsplit('/').next().unwrap_or_default().to_string() };
                rsx! {
                    <div
                        id={("disk", index)}
                        class="flex flex-none items-center h-[26px] px-[9px] cursor-pointer max-w-[110px]"
                        rounded={px(7.)}
                        text_size={px(12.)}
                        bg={if is_chosen { theme::highlight() } else { theme::glass_tile() }}
                        text_color={if is_chosen { theme::accent() } else { theme::text_dim() }}
                        when={(!is_chosen, |button| button.hover(|style| style.bg(theme::white(0.08)).text_color(theme::text())))}
                        onClick={cx.listener(move |page, _, _, cx| {
                            page.disk = mount.clone();
                            cx.notify();
                        })}
                    >
                        <div class="truncate">{name}</div>
                    </div>
                }
                .into_any_element()
            })
            .collect();

        rsx! {
            <div class="flex flex-col flex-1 items-center justify-center gap-[10px] min-w-[0px] py-[16px]">
                <div class="relative flex flex-none items-center justify-center size-[84px]">
                    <div class="absolute">{dial(percent, Dial::gauge(px(84.), px(6.)))}</div>
                    <div text_size={px(18.)} font_weight={FontWeight::MEDIUM} font_features={theme::tabular()}>
                        {format!("{}%", percent.round() as i64)}
                    </div>
                </div>
                <div class="flex items-center gap-[7px]" text_size={px(14.)} font_weight={FontWeight::MEDIUM}>
                    <div text_color={theme::text_dim()}>{glyph("hard_drive", px(16.))}</div>
                    {"Storage"}
                </div>
                <div text_size={px(12.)} text_color={theme::text_dim()} font_features={theme::tabular()}>{amount}</div>
                {...(self.disks.len() > 1).then(|| rsx! { <div class="flex flex-wrap justify-center gap-[4px] px-[10px]">{...others}</div> })}
            </div>
        }
    }

    fn network(&self) -> gpui::Div {
        let traffic = self.reading.as_ref().map(|reading| reading.traffic).unwrap_or_default();
        let history = self.history.clone();
        let rate = |symbol: &'static str, name: &'static str, amount: String, colour: Hsla| {
            rsx! {
                <div class="flex items-center gap-[8px]" text_size={px(12.)}>
                    <div text_color={colour}>{glyph(symbol, px(15.))}</div>
                    <div class="flex-1" text_color={theme::text_dim()}>{name}</div>
                    <div text_color={theme::text()} font_features={theme::tabular()}>{amount}</div>
                </div>
            }
        };
        rsx! {
            <div class="flex flex-col flex-1 gap-[10px] min-w-[0px] px-[22px] py-[18px]">
                <div class="flex items-center gap-[7px]" text_size={px(14.)} font_weight={FontWeight::MEDIUM}>
                    <div text_color={theme::text_dim()}>{glyph("swap_vert", px(16.))}</div>
                    {"Network"}
                </div>
                <div class="relative flex flex-col flex-1 justify-between w-full min-h-[0px]">
                    {for _ in 0..4 {
                        <div class="flex-none h-[1px]" bg={theme::white(0.06)} />
                    }}
                    <canvas
                        class="absolute size-full"
                        prepaint={|_, _, _| ()}
                        paint={move |bounds, _, window, _| paint_traffic(bounds, &history, window)}
                    />
                </div>
                {rate("download", "Down", format!("{}/s", machine::bytes(traffic.down)), theme::accent())}
                {rate("upload", "Up", format!("{}/s", machine::bytes(traffic.up)), theme::white(0.6))}
                {rate("history", "Since startup", format!("{} down, {} up", machine::bytes(traffic.received as f64), machine::bytes(traffic.sent as f64)), theme::text_faint())}
            </div>
        }
    }

    fn battery(&self, cx: &Context<Self>) -> Option<gpui::Div> {
        let battery = self.reach.feeds.system.read(cx).value.battery.as_ref()?;
        let says = match (battery.charging, battery.on_mains, battery.minutes) {
            _ if battery.level >= 100 => "Full".to_string(),
            (true, _, Some(minutes)) if minutes > 0 => format!("Full in {}", hours(minutes)),
            (true, ..) => "Charging".to_string(),
            (false, true, _) => "Plugged in".to_string(),
            (false, false, Some(minutes)) => format!("{} left", hours(minutes)),
            (false, false, None) => "On battery".to_string(),
        };
        let low = battery.level <= 15 && !battery.on_mains;
        Some(rsx! {
            <div class="flex flex-col flex-none items-center justify-center gap-[10px] w-[150px] pt-[16px]" pb={self.gauge_bottom()}>
                <div class="relative flex flex-none items-center justify-center size-[84px]">
                    <div class="absolute">
                        {dial(battery.level as f64, Dial::gauge(px(84.), px(6.)).coloured(if low { theme::alert() } else { theme::accent() }))}
                    </div>
                    <div text_size={px(18.)} font_weight={FontWeight::MEDIUM} font_features={theme::tabular()}>{format!("{}%", battery.level)}</div>
                </div>
                <div class="flex items-center gap-[7px]" text_size={px(14.)} font_weight={FontWeight::MEDIUM}>
                    <div text_color={theme::text_dim()}>{glyph(if battery.charging { "battery_charging_full" } else { "battery_full" }, px(16.))}</div>
                    {"Battery"}
                </div>
                <div text_size={px(12.)} text_color={theme::text_dim()}>{says}</div>
            </div>
        })
    }
}

fn hours(minutes: i64) -> String {
    if minutes >= 60 { format!("{} h {} min", minutes / 60, minutes % 60) } else { format!("{minutes} min") }
}

/// The last minute of traffic as two lines, down over up, to the scale of
/// whichever was the busier.
fn paint_traffic(bounds: Bounds<Pixels>, readings: &VecDeque<[f64; 2]>, window: &mut Window) {
    // A floor under the scale, so that a quiet network is a flat line and
    // not its own noise blown up to fill the height.
    let most = readings.iter().flatten().copied().fold(64. * 1024., f64::max);
    let line = |channel: usize| {
        if readings.len() < 2 {
            return None;
        }
        let step = bounds.size.width / (HISTORY - 1) as f32;
        // Against the right-hand edge: what is newest is where the eye ends.
        let first = bounds.right() - step * (readings.len() - 1) as f32;
        let at = |index: usize, reading: f64| {
            let up = (reading / most).clamp(0., 1.) as f32;
            point(first + step * index as f32, bounds.bottom() - px(1.) - (bounds.size.height - px(2.)) * up)
        };
        let mut path = PathBuilder::stroke(px(1.5));
        path.move_to(at(0, readings[0][channel]));
        for (index, reading) in readings.iter().enumerate().skip(1) {
            path.line_to(at(index, reading[channel]));
        }
        path.build().ok()
    };
    if let Some(sent) = line(1) {
        window.paint_path(sent, theme::white(0.5));
    }
    if let Some(received) = line(0) {
        window.paint_path(received, theme::accent());
    }
}

fn separated<const N: usize>(parts: [Option<gpui::Div>; N]) -> Vec<AnyElement> {
    let count = parts.iter().flatten().count();
    let mut row = Vec::with_capacity((2 * count).saturating_sub(1));
    for part in parts.into_iter().flatten() {
        if !row.is_empty() {
            let rule = rsx! { <div class="flex-none w-[1px] h-full" bg={theme::white(0.06)} /> };
            row.push(rule.into_any_element());
        }
        row.push(part.into_any_element());
    }
    row
}

impl Render for Performance {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A storage or network-only page must not read the system feed.
        // GPUI would invalidate the whole window on every CPU tick.
        let workers = if self.shown.cpu || self.shown.gpu {
            let system = &self.reach.feeds.system.read(cx).value;
            let has_gpu = self.shown.gpu && gpu::visible(system);
            separated([
                self.shown.cpu.then(|| self.worker(
                    "memory", "Processor", self.cpu_name.clone(), Some(system.cpu), self.reading.as_ref().and_then(|reading| reading.cpu_celsius), None,
                )),
                has_gpu.then(|| self.worker(
                    "desktop_windows", "Graphics", gpu::monitored(system).into(), system.gpu, system.gpu_celsius, system.gpu_vram,
                )),
            ])
        } else {
            Vec::new()
        };

        let battery = self.shown.battery.then(|| self.battery(cx)).flatten();
        let lower = separated([
            self.shown.memory.then(|| self.memory(cx)),
            self.shown.storage.then(|| self.storage(cx)),
            self.shown.network.then(|| self.network()),
            battery,
        ]);

        if workers.is_empty() && lower.is_empty() {
            return rsx! {
                <div class="flex flex-col size-full items-center justify-center gap-[8px]" text_color={theme::text_dim()}>
                    {glyph("tune", px(26.))}
                    <div text_size={px(14.)} font_weight={FontWeight::MEDIUM}>{"Every part of this page is switched off in the settings"}</div>
                </div>
            };
        }
        rsx! {
            <div class="flex flex-col size-full">
                {...(!workers.is_empty()).then(|| rsx! { <div class="flex flex-none" bg={theme::glass_well()}>{...workers}</div> })}
                {...(!lower.is_empty()).then(|| rsx! { <div class="flex flex-1 min-h-[0px]">{...lower}</div> })}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_visible_parts_are_separated() {
        assert!(separated([None, None]).is_empty());
        assert_eq!(separated([None, Some(div()), None]).len(), 1);
        assert_eq!(separated([Some(div()), None, Some(div())]).len(), 3);
    }

    #[test]
    fn traffic_keeps_the_last_minute_of_paired_rates() {
        let mut history = VecDeque::new();
        for index in 0..HISTORY + 5 {
            record(&mut history, machine::Traffic { down: index as f64, up: 2. * index as f64, ..Default::default() });
        }
        assert_eq!(history.len(), HISTORY);
        for (index, sample) in history.iter().enumerate() {
            let down = (index + 5) as f64;
            assert_eq!(*sample, [down, down * 2.]);
        }
    }
}
