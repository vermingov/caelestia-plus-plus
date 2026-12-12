//! Palette styles and installed schemes. Only selection changes on redraw.

use std::time::Duration;

use cae_core::{launcher::{schemes, variants}, scheme};
use gpui::{AnyElement, AppContext, Context, IntoElement, Render, Rgba, SharedString, Task, Window, div, prelude::*, px, rgb};

use super::{SETTLED, scheme_name};
use crate::theme;
use crate::ui::rsx;
use crate::ui::settings::{
    frame::Reach,
    rows::{chosen_mark, group, nothing, page, pick, rule, section_title},
};

struct Choice {
    name: String,
    flavour: String,
    label: SharedString,
    swatches: Vec<Rgba>,
}

impl From<schemes::Scheme> for Choice {
    fn from(scheme: schemes::Scheme) -> Self {
        let schemes::Scheme { name, flavour, swatches, .. } = scheme;
        let label = scheme_name(&name, &flavour).into();
        let swatches = swatches.iter()
            .map(|hex| rgb(u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0)))
            .collect();
        Self { name, flavour, label, swatches }
    }
}

/// The schemes there are and the variants of them, with the ones that are
/// set marked.
pub struct Colours {
    schemes: Vec<Choice>,
    set: scheme::Current,
    looked: bool,
    settling: Option<Task<()>>,
}

impl Colours {
    pub fn new(reach: &Reach, cx: &mut Context<Self>) -> Colours {
        // The CLI may still be applying an earlier scheme when we click.
        // Follow late writes and external edits on the existing settings feed.
        let follow = cx.observe(&reach.feeds.settings, |page: &mut Colours, _, cx| page.refresh(Duration::ZERO, cx));
        cx.on_release(move |_, _| drop(follow)).detach();
        cx.spawn(async move |page, cx| {
            // Slow: the CLI works the dynamic scheme's palette out to list it.
            let found = cx.background_spawn(async {
                schemes::load().into_iter().map(Choice::from).collect()
            }).await;
            let _ = page.update(cx, |page: &mut Colours, cx| {
                (page.schemes, page.looked) = (found, true);
                cx.notify();
            });
        })
        .detach();
        Colours { schemes: Vec::new(), set: scheme::current(), looked: false, settling: None }
    }

    fn refresh(&mut self, after: Duration, cx: &mut Context<Self>) {
        self.settling = Some(crate::ui::read_after(cx, after, scheme::current, |page, set| {
            if page.set == set {
                return false;
            }
            page.set = set;
            true
        }));
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let choice = &self.schemes[index];
        let (name, flavour) = (choice.name.clone(), choice.flavour.clone());
        self.set.name.clone_from(&name);
        self.set.flavour.clone_from(&flavour);
        cx.background_spawn(async move { schemes::apply(&name, &flavour) }).detach();
        self.refresh(SETTLED, cx);
        cx.notify();
    }

    fn vary(&mut self, variant: &'static str, cx: &mut Context<Self>) {
        self.set.variant = variant.to_string();
        cx.background_spawn(async move { schemes::apply_variant(variant) }).detach();
        self.refresh(SETTLED, cx);
        cx.notify();
    }
}

fn swatches(colours: &[Rgba]) -> gpui::Div {
    rsx! {
        <div class="flex flex-none items-center gap-[3px]">
            {for colour in colours {
                <div
                    class="flex-none size-[20px]"
                    rounded={px(6.)}
                    bg={*colour}
                    shadow={theme::edge(0.12)}
                />
            }}
        </div>
    }
}

impl Render for Colours {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let schemes: Vec<AnyElement> = self
            .schemes
            .iter()
            .enumerate()
            .map(|(index, scheme)| {
                let chosen = scheme.name == self.set.name && scheme.flavour == self.set.flavour;
                rsx! {
                    <div class="flex flex-col flex-none">
                        {...(index > 0).then(rule)}
                        <div
                            base={pick("palette", scheme.label.clone(), "", chosen)}
                            id={("scheme", index)}
                            onClick={cx.listener(move |page, _, _, cx| page.choose(index, cx))}
                        >
                            {swatches(&scheme.swatches)}
                            {...chosen.then(chosen_mark)}
                        </div>
                    </div>
                }
                .into_any_element()
            })
            .collect();

        rsx! {
            <div base={page()}>
                {section_title("Palette style", true)}
                <div base={group()}>
                    {for (index, variant) in variants::ALL.iter().enumerate() {
                        <div class="flex flex-col flex-none" key={index}>
                            {...(index > 0).then(rule)}
                            <div
                                base={pick(variant.icon, variant.name, variant.description, variant.id == self.set.variant)}
                                id={("variant", index)}
                                onClick={cx.listener(move |page, _, _, cx| page.vary(variant.id, cx))}
                            >
                                {...(variant.id == self.set.variant).then(chosen_mark)}
                            </div>
                        </div>
                    }}
                </div>

                {section_title("Colour schemes", false)}
                <div base={group()}>
                    {...schemes}
                    {...(!self.looked).then(|| nothing("palette", "Loading colour schemes…"))}
                    {...(self.looked && self.schemes.is_empty()).then(|| nothing("palette", "No colour schemes found"))}
                </div>
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preparing_a_row_retains_cli_identifiers_and_swatches_in_order() {
        let choice = Choice::from(schemes::Scheme {
            name: "test-scheme".into(),
            flavour: "deep_blue".into(),
            swatches: vec!["#abcdef".into(), "invalid".into(), "003399".into()],
            haystack: String::new(),
        });
        assert_eq!(choice.name, "test-scheme");
        assert_eq!(choice.flavour, "deep_blue");
        assert_eq!(choice.label.as_ref(), "Test Scheme Deep Blue");
        assert_eq!(choice.swatches, [rgb(0xabcdef), rgb(0), rgb(0x003399)]);
    }
}
