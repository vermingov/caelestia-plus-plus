//! The panels that only say something: nothing in them is asked for, and
//! nothing in them can be pressed.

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

pub struct Simple {
    says: Says,
    feeds: Feeds,
}

impl Simple {
    pub fn new(says: Says, feeds: &Feeds, cx: &mut Context<Self>) -> Simple {
        // A terminal title or volume adjustment should leave unrelated
        // panels alone. The calendar only changes at the next local date.
        match says {
            Says::Cpu | Says::Memory | Says::Gpu => crate::ui::redraw_on(cx, &feeds.system),
            Says::Guards | Says::Features => crate::ui::redraw_on(cx, &feeds.services),
            Says::Active => crate::ui::redraw_on(cx, &feeds.hypr),
            Says::Clock => crate::ui::redraw_when(cx, &feeds.system, |_| clock::today()),
        }
        Simple { says, feeds: feeds.clone() }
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.says {
            Says::Cpu => {
                let cpu = self.feeds.system.read(cx).value.cpu;
                load("Processor", cpu, format!("{}% in use", cpu.round() as i64))
            }
            Says::Gpu => {
                let system = &self.feeds.system.read(cx).value;
                rsx! {
                    <div base={column()}>
                        {headline(gpu::monitored(system))}
                        {...system.gpu.map(meter)}
                        {detail(system.gpu.map_or_else(|| "Usage unavailable".to_string(), |busy| format!("{}% in use", busy.round() as i64)))}
                        {...system.gpu_vram.map(|memory| detail(gpu::vram(memory)))}
                    </div>
                }
            }
            Says::Memory => {
                let system = &self.feeds.system.read(cx).value;
                load("Memory", system.memory, format!("{:.1} of {:.1} GiB", system.memory_used_gb, system.memory_total_gb))
            }
            Says::Active => {
                let active = &self.feeds.hypr.read(cx).value.active;
                let name = if active.class.is_empty() { "Desktop" } else { active.class.as_str() };
                let title = if active.title.is_empty() { "Nothing focused" } else { active.title.as_str() };
                rsx! {
                    <div base={column()}>
                        {headline(name.to_string())}
                        {detail(title.to_string())}
                    </div>
                }
            }
            Says::Guards => {
                let guards = &self.feeds.services.read(cx).value.guards;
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
            Says::Features => rsx! {
                <div base={column()}>
                    {headline("Feature modes")}
                    <div base={list()} id="modes" class="overflow-y-scroll">
                        {for feature in self.feeds.services.read(cx).value.features.iter() {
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
            Says::Clock => rsx! {
                <div base={column()}>
                    {headline(clock::long_date())}
                    {detail(format!("Week {}", clock::week()))}
                </div>
            },
        }
    }
}
