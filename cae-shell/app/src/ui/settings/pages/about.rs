//! About: what this is, and what it is running on.

use cae_core::about::{self, Machine, Software};
use gpui::{AppContext, Context, FontWeight, IntoElement, Render, Window, div, prelude::*, px, svg};

use super::super::rows::{fact, group, page, rule, section_title};
use crate::theme;
use crate::ui::rsx;

pub struct About {
    machine: Machine,
    /// Nothing until the programs that are asked have answered.
    software: Option<Software>,
}

impl About {
    pub fn new(cx: &mut Context<Self>) -> About {
        cx.spawn(async move |page, cx| {
            let software = cx.background_spawn(async { about::software() }).await;
            let _ = page.update(cx, |page: &mut About, cx| {
                page.software = Some(software);
                cx.notify();
            });
        })
        .detach();
        About { machine: about::machine(), software: None }
    }
}

/// A fact that may not be in yet, or may never be: a machine with no
/// firmware to name, a program that is not installed.
fn known(value: &str) -> String {
    if value.is_empty() { "Unknown".to_string() } else { value.to_string() }
}

impl Render for About {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let machine = &self.machine;
        let loading = Software::default();
        let software = self.software.as_ref().unwrap_or(&loading);
        let version = match software.release.as_str() {
            "" => format!("{} at {}", env!("CARGO_PKG_VERSION"), known(&software.revision)),
            release => format!("{} ({release})", env!("CARGO_PKG_VERSION")),
        };

        rsx! {
            <div base={page()}>
                <div class="flex flex-none items-center gap-[18px] p-[22px]" rounded={theme::RADIUS} bg={theme::glass_tile()}>
                    <svg src="marks/caelestia.svg" class="flex-none size-[50px]" text_color={theme::accent()} />
                    <div class="flex flex-col gap-[3px]">
                        <div text_size={px(20.)} font_weight={FontWeight::MEDIUM}>{"Caelestia++"}</div>
                        <div text_size={px(13.)} text_color={theme::text_dim()}>{"Desktop shell for Hyprland"}</div>
                    </div>
                </div>

                {section_title("Device information", false)}
                <div base={group()}>
                    {fact("Hostname", known(&machine.hostname))}
                    {rule()}
                    {fact("Model", known(&machine.device))}
                    {rule()}
                    {fact("Operating system", known(&machine.distro))}
                    {rule()}
                    {fact("Kernel", known(&machine.kernel))}
                    {rule()}
                    {fact("Firmware", known(&machine.firmware))}
                </div>

                {section_title("Software", false)}
                <div base={group()}>
                    {fact("Shell", version)}
                    {rule()}
                    {fact("Compositor", if software.compositor.is_empty() { known("") } else { format!("Hyprland {}", software.compositor) })}
                    {rule()}
                    {fact("Caelestia CLI", known(&software.cli))}
                </div>
            </div>
        }
    }
}
