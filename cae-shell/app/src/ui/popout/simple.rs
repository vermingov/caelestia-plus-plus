//! The panels that only say something: nothing in them is asked for, and
//! nothing in them can be pressed.

use std::sync::Arc;

use cae_core::{gpus::Gpu, guards, hypr, services};
use gpui::{Context, IntoElement, Render, Window, prelude::*};

use super::pieces::{column, detail, entry, headline, list, meter, trailing};
use crate::clock;
use crate::feeds::Feeds;
use crate::ui::{gpu, rsx};

/// Which of them.
#[derive(Clone, Copy)]
pub enum Says {
    Cpu,
    Memory,
    Gpu,
    Active,
    Guards,
    Features,
    Clock,
}

/// Keep only what the selected panel can draw. A CPU tick cannot
/// change the memory panel, or a title change the feature list.
#[derive(PartialEq)]
pub enum Simple {
    Cpu(f64),
    Memory { percent: f64, used: f64, total: f64 },
    Gpu { cards: Arc<[Gpu]>, selected: Option<usize>, busy: Option<f64>, vram: Option<(u64, u64)> },
    Active(hypr::Active),
    Guards(guards::Guards),
    Features(Vec<services::Feature>),
    Clock((i32, u32, u32)),
}

impl Simple {
    pub fn new(says: Says, feeds: &Feeds, cx: &mut Context<Self>) -> Simple {
        use crate::ui::watch_value;
        fn panel(value: &mut Simple) -> &mut Simple { value }
        match says {
            Says::Cpu => watch_value(cx, &feeds.system, |feed| Self::Cpu(feed.value.cpu), panel),
            Says::Memory => watch_value(cx, &feeds.system, |feed| {
                let s = &feed.value;
                Self::Memory { percent: s.memory, used: s.memory_used_gb, total: s.memory_total_gb }
            }, panel),
            Says::Gpu => watch_value(cx, &feeds.system, |feed| {
                let s = &feed.value;
                Self::Gpu { cards: s.gpus.clone(), selected: s.gpu_index, busy: s.gpu, vram: s.gpu_vram }
            }, panel),
            Says::Guards => watch_value(cx, &feeds.services, |feed| Self::Guards(feed.value.guards.clone()), panel),
            Says::Features => watch_value(cx, &feeds.services, |feed| Self::Features(feed.value.features.clone()), panel),
            Says::Active => watch_value(cx, &feeds.hypr, |feed| Self::Active(feed.value.active.clone()), panel),
            Says::Clock => watch_value(cx, &feeds.system, |_| Self::Clock(clock::today()), panel),
        }
    }
}

/// A name, how much of it is in use as a bar, and the same in words.
fn load(name: &'static str, percent: f64, words: String) -> gpui::Div {
    rsx! {
        <div base={column()}>
            {headline(name)}
            {meter(percent)}
            {detail(words)}
        </div>
    }
}

/// What a mode is called, where the bar only has room for a wrench.
pub fn feature_name(id: &str) -> &str {
    match id {
        "maxPerf" => "Maximum performance",
        "antiHeat" => "Anti-Heat",
        "lidStay" => "Stay awake on lid close",
        "caffeine" => "Caffeine",
        "gameMode" => "Game mode",
        "bedMode" => "Bed mode",
        other => other,
    }
}

impl Render for Simple {
    fn render(&mut self, _window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &*self {
            Self::Cpu(cpu) => load("Processor", *cpu, format!("{}% in use", cpu.round() as i64)),
            Self::Gpu { cards, selected, busy, vram } => rsx! {
                <div base={column()}>
                    {headline(gpu::monitored_card(cards, *selected))}
                    {...busy.map(meter)}
                    {detail(busy.map_or_else(|| "Usage unavailable".to_string(), |busy| format!("{}% in use", busy.round() as i64)))}
                    {...vram.map(|memory| detail(gpu::vram(memory)))}
                </div>
            },
            Self::Memory { percent, used, total } => load("Memory", *percent, format!("{used:.1} of {total:.1} GiB")),
            Self::Active(active) => {
                let name = if active.class.is_empty() { "Desktop" } else { active.class.as_str() };
                let title = if active.title.is_empty() { "Nothing focused" } else { active.title.as_str() };
                rsx! {
                    <div base={column()}>
                        {headline(name.to_string())}
                        {detail(title.to_string())}
                    </div>
                }
            }
            Self::Guards(guards) => {
                let state = match (guards.connected, guards.pending) {
                    (false, _) => "Neither daemon is answering".to_string(),
                    (true, pending) if pending > 0 => format!("{pending} waiting on you"),
                    (true, _) => format!("{} rules, nothing waiting", guards.rules),
                };
                rsx! {
                    <div base={column()}>
                        {headline(if guards.connected { "Protected" } else { "Guards offline" })}
                        {detail(state)}
                        {detail("Click to open the security centre")}
                    </div>
                }
            }
            Self::Features(features) => rsx! {
                <div base={column()}>
                    {headline("Feature modes")}
                    <div base={list()} id="modes" class="overflow-y-scroll">
                        {for feature in features.iter() {
                            <div base={entry("tune", feature_name(&feature.id).to_string(), feature.enabled)}>
                                {trailing(if feature.enabled { "On" } else { "Off" })}
                            </div>
                        }}
                    </div>
                    {detail("Click to open the menu")}
                </div>
            },
            // Spelled out in full here, because the bar itself only has room
            // for the short form.
            Self::Clock(_) => rsx! {
                <div base={column()}>
                    {headline(clock::long_date())}
                    {detail(format!("Week {}", clock::week()))}
                </div>
            },
        }
    }
}
