//! The page that is only a list of settings, whichever list it is.

use std::sync::Arc;

use cae_core::{gpus::Gpu, system::Snapshot};
use gpui::{AnyElement, Context, Entity, Focusable, IntoElement, Render, Window, div, prelude::*, px};
use serde_json::Value;

use super::frame::{Commit, Reach};
use super::rows::{chosen_mark, figure, figure_text, group, leads, page, pick, press, pressable, row, rule, section_title, step, typed};
use super::schema::{CLOCK_POSITION, Control, Item, Row, Section};
use super::store::{Source, Store};
use crate::theme;
use crate::ui::controls::{segment, switch, transition, warning};
use crate::ui::field::Field;
use crate::ui::{gpu, rsx};

/// The clock picker has the same left-to-right, top-to-bottom order
/// as CLOCK_SPOTS. The visible label follows the stored choice.
fn position(index: usize) -> (f32, f32) {
    ((index % 3) as f32 * 42., (index / 3) as f32 * 24.)
}

#[derive(gpui::IntoElement)]
struct ClockMarker(usize);

impl gpui::RenderOnce for ClockMarker {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let (x, y) = position(self.0);
        let x = transition("clock-x", x, window, cx);
        let y = transition("clock-y", y, window, cx);
        rsx! {
            <div
                class="absolute w-[24px] h-[12px] rounded-full"
                left={px(13. + x)}
                top={px(10. + y)}
                bg={theme::accent()}
            />
        }
    }
}

/// Only the available cards and the sampler's selection affect the picker.
#[derive(Default)]
struct GpuChoices {
    cards: Arc<[Gpu]>,
    index: Option<usize>,
    preference: String,
}

impl GpuChoices {
    fn update(&mut self, system: &Snapshot) -> bool {
        if self.cards == system.gpus && self.index == system.gpu_index && self.preference == system.gpu_type {
            return false;
        }
        self.cards = system.gpus.clone();
        self.index = system.gpu_index;
        self.preference.clone_from(&system.gpu_type);
        true
    }

    fn current(&self, preference: &str) -> Option<&Gpu> {
        self.cards.get(self.index?).filter(|_| self.preference == preference)
    }
}

pub struct ListPage {
    reach: Reach,
    sections: &'static [Section],
    /// Whether every row here is one of the compositor's, which a machine
    /// without the helper cannot show at all.
    compositor: bool,
    /// The box for each row that is typed into, by where the row keeps its
    /// value. Made once: a field is somewhere a caret lives.
    fields: Vec<(Source, Entity<Field>)>,
    gpus: GpuChoices,
    gpu_open: bool,
    reveal_gpu: bool,
}

impl ListPage {
    pub fn new(sections: &'static [Section], reach: &Reach, window: &mut Window, cx: &mut Context<Self>) -> ListPage {
        let follow = cx.observe(&reach.store, |page: &mut ListPage, _, cx| {
            page.follow(cx);
            cx.notify();
        });
        cx.on_release(move |_, _| drop(follow)).detach();

        let typed_rows = sections.iter().flat_map(|section| section.items).filter_map(|item| match item {
            Item::Row(Row { at, control: Control::Text { placeholder }, .. }) => Some((*at, *placeholder)),
            _ => None,
        });
        let fields: Vec<_> = typed_rows
            .map(|(at, placeholder)| {
                let field = cx.new(|cx| Field::new(placeholder, cx));
                // Leaving a box is saying what is in it. While it is being
                // typed into it says nothing: half a keybind is not one.
                let blur = cx.on_blur(&field.focus_handle(cx), window, move |page: &mut ListPage, _, cx| page.commit(at, cx));
                cx.on_release(move |_, _| drop(blur)).detach();
                (at, field)
            })
            .collect();

        let compositor = sections
            .iter()
            .flat_map(|section| section.items)
            .any(|item| matches!(item, Item::Row(Row { at: Source::Knob(_), .. })));
        if compositor {
            reach.store.update(cx, Store::request_compositor);
        }
        let mut gpus = GpuChoices::default();
        if sections.iter().flat_map(|section| section.items).any(|item| matches!(item, Item::Row(Row { control: Control::Gpu, .. }))) {
            gpus.update(&reach.feeds.system.read(cx).value);
            let watch = cx.observe(&reach.feeds.system, |page: &mut ListPage, feed, cx| {
                if page.gpus.update(&feed.read(cx).value) {
                    cx.notify();
                }
            });
            cx.on_release(move |_, _| drop(watch)).detach();
        }
        let mut page = ListPage { reach: reach.clone(), sections, compositor, fields, gpus, gpu_open: false, reveal_gpu: false };
        page.follow(cx);
        page
    }

    /// Puts what the store says in every box that is not being typed into.
    /// The store learns things late: the compositor's values arrive after
    /// the page is up, and the other shell writes the same files.
    fn follow(&mut self, cx: &mut Context<Self>) {
        for (at, field) in &self.fields {
            let current = field.read(cx);
            let kept = self.reach.store.read(cx).get(*at).and_then(Value::as_str).unwrap_or_default();
            if !current.is_focused() && current.text() != kept {
                let kept = kept.to_string();
                field.update(cx, |field, cx| field.set_text(kept, cx));
            }
        }
    }

    fn commit(&mut self, at: Source, cx: &mut Context<Self>) {
        let Some((_, field)) = self.fields.iter().find(|(source, _)| *source == at) else { return };
        let said = field.read(cx).text().trim().to_string();
        self.reach.store.update(cx, |store, cx| store.set(at, said.into(), cx));
    }

    fn set(&mut self, at: Source, value: Value, cx: &mut Context<Self>) {
        self.reach.store.update(cx, |store, cx| store.set(at, value, cx));
    }

    fn item(&self, index: usize, item: &'static Item, cx: &mut Context<Self>) -> AnyElement {
        let store = self.reach.store.read(cx);
        match item {
            Item::Leads { glyph, to, says } => {
                let nav = self.reach.nav.clone();
                rsx! {
                    <div
                        base={leads(glyph, to().title(), says(store))}
                        id={("leads", index)}
                        onClick={move |_, window, cx| nav.go(to(), window, cx)}
                    />
                }
                .into_any_element()
            }
            Item::Row(setting) => {
                let live = setting.needs.is_none_or(|(switch, otherwise)| store.flag(switch, otherwise));
                // Keep the search anchor in the layout while waiting for the
                // real values. Defaults must never be clickable during a read.
                let line = if self.compositor && store.knows_compositor().is_none() {
                    row(setting.label, setting.note, false).child("…").into_any_element()
                } else {
                    self.setting(index, setting, live, cx)
                };
                if self.reach.target.get() == Some(setting.at) {
                    div()
                        .id("matched-setting")
                        .flex_none()
                        .w_full()
                        // The picker borrows the page anchor for its opening
                        // frame. Keep the search marker on the matched row.
                        .anchor_scroll((!self.reveal_gpu).then(|| self.reach.anchor.clone()))
                        .relative()
                        .child(
                            div()
                                .absolute()
                                .left(px(-11.))
                                .top(px(14.))
                                .bottom(px(14.))
                                .w(px(3.))
                                .rounded(px(1.5))
                                .bg(theme::accent()),
                        )
                        .child(line)
                        .into_any_element()
                } else {
                    line
                }
            }
        }
    }

    fn setting(&self, index: usize, setting: &'static Row, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let store = self.reach.store.read(cx);
        let at = setting.at;
        let line = row(setting.label, setting.note, live);

        match setting.control {
            Control::Switch { otherwise } => {
                let on = store.flag(at, otherwise);
                rsx! {
                    <div
                        base={if live { pressable(line) } else { line }}
                        id={("switch", index)}
                        when={(live, |row| row.on_click(cx.listener(move |page, _, _, cx| page.set(at, (!on).into(), cx))))}
                    >
                        {switch(on)}
                    </div>
                }
                .into_any_element()
            }
            Control::Stepper { otherwise, from, to, step: by, shown_times, unit } => {
                let shown = store.number(at, otherwise) * shown_times;
                // Kept as what it is, not as what it is shown as: a count
                // stays a whole number in the file, a fraction a fraction.
                let moved = move |towards: f64| {
                    let next = (shown + towards * by).clamp(from, to) / shown_times;
                    if shown_times == 1. && by.fract() == 0. { Value::from(next.round() as i64) } else { Value::from(next) }
                };
                let (lower, raise) = (live && shown > from, live && shown < to);
                rsx! {
                    <div base={line}>
                        <div class="flex flex-none items-center gap-[2px] p-[3px]" rounded={px(10.)} bg={theme::glass_well()}>
                            <div
                                base={step("remove", lower)}
                                id={("lower", index)}
                                when={(lower, |end| end.on_click(cx.listener(move |page, _, _, cx| page.set(at, moved(-1.), cx))))}
                            />
                            {figure(figure_text(shown, by, unit))}
                            <div
                                base={step("add", raise)}
                                id={("raise", index)}
                                when={(raise, |end| end.on_click(cx.listener(move |page, _, _, cx| page.set(at, moved(1.), cx))))}
                            />
                        </div>
                    </div>
                }
                .into_any_element()
            }
            Control::Choice { otherwise, options } => {
                let chosen = store.get(at).and_then(|value| options.iter().position(|(_, pick)| pick.matches(value))).unwrap_or(otherwise);
                if at == CLOCK_POSITION {
                    return rsx! {
                        <div base={row(setting.label, options[chosen].0, live)}>
                            <div
                                id="clock-position"
                                class="relative flex-none w-[134px] h-[80px]"
                                rounded={px(12.)}
                                bg={theme::glass_well()}
                                shadow={theme::edge(0.10)}
                            >
                                {for (option, (_, pick)) in options.iter().enumerate() {
                                    <div
                                        id={("choice", option)}
                                        class="absolute flex items-center justify-center w-[42px] h-[24px]"
                                        left={px(4. + position(option).0)}
                                        top={px(4. + position(option).1)}
                                        rounded={px(8.)}
                                        when={(live, |cell| cell.cursor_pointer().hover(|style| style.bg(theme::white(0.11)))
                                            .on_click(cx.listener(move |page, _, _, cx| page.set(at, pick.to_json(), cx))))}
                                    >
                                        <div class="size-[5px] rounded-full" bg={theme::white(0.48)} />
                                    </div>
                                }}
                                {ClockMarker(chosen)}
                            </div>
                        </div>
                    }.into_any_element();
                }
                rsx! {
                    <div base={line}>
                        <div
                            class="flex flex-wrap justify-end items-center gap-[3px] p-[3px] min-w-[0px]"
                            rounded={px(10.)}
                            bg={theme::glass_well()}
                        >
                            {for (option, (label, pick)) in options.iter().enumerate() {
                                <div
                                    base={segment(*label, option == chosen, live)}
                                    id={("choice", index * 16 + option)}
                                    when={(live, |chip| chip.on_click(cx.listener(move |page, _, _, cx| page.set(at, pick.to_json(), cx))))}
                                />
                            }}
                        </div>
                    </div>
                }
                .into_any_element()
            }
            Control::Gpu => {
                let cards = &self.gpus.cards;
                let preference = store.get(at).and_then(Value::as_str).unwrap_or(gpu::AUTO).trim();
                let (selected, label) = gpu::selection(preference, cards, self.gpus.current(preference));
                let option = |index: usize, value: &str, icon: &'static str, name: String| {
                    let chosen = value == selected;
                    let slot = if matches!(value, gpu::AUTO | gpu::OFF) { String::new() } else { value.to_owned() };
                    let value = value.to_string();
                    rsx! {
                        <div
                            base={pick(icon, name, slot, chosen)}
                            id={("gpu-option", index)}
                            onClick={cx.listener(move |page, _, _, cx| {
                                page.gpu_open = false;
                                page.set(at, value.clone().into(), cx);
                                cx.notify();
                            })}
                        >
                            {...chosen.then(chosen_mark)}
                        </div>
                    }
                };
                rsx! {
                    <div class="flex flex-col flex-none">
                        <div
                            base={pressable(line)}
                            id="gpu-to-monitor"
                            anchor_scroll={self.reveal_gpu.then(|| self.reach.anchor.clone())}
                            onClick={cx.listener(|page, _, _, cx| {
                                page.gpu_open = !page.gpu_open;
                                page.reveal_gpu = page.gpu_open;
                                cx.notify();
                            })}
                        >
                            <div class="flex items-center min-w-[0px] gap-[8px]" max_w={gpui::relative(0.60)} text_size={px(13.)} text_color={theme::text()}>
                                <div class="min-w-[0px] truncate">{label}</div>
                                {press(if self.gpu_open { "expand_less" } else { "expand_more" }, self.gpu_open)}
                            </div>
                        </div>
                        {...self.gpu_open.then(|| rsx! {
                            <div class="flex flex-col flex-none gap-[2px] pb-[8px]">
                                {option(0, gpu::AUTO, "auto_mode", "Auto".into())}
                                {for (i, card) in cards.iter().enumerate() {
                                    {option(i + 1, &card.slot, "memory", gpu::model(cards, card))}
                                }}
                                {option(cards.len() + 1, gpu::OFF, "visibility_off", "Off".into())}
                            </div>
                        })}
                    </div>
                }
                .into_any_element()
            }
            Control::Text { .. } => {
                let field = self.fields.iter().find(|(source, _)| *source == at).map(|(_, field)| field);
                let Some(field) = field else { return line.into_any_element() };
                let focused = field.read(cx).is_focused();
                rsx! { <div base={line}>{typed(field, focused)}</div> }.into_any_element()
            }
        }
    }
}

impl Render for ListPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.compositor && self.reach.store.read(cx).knows_compositor() == Some(false) {
            return rsx! {
                <div base={page()}>
                    {warning("These controls require the Caelestia++ Hyprland configuration.")}
                </div>
            };
        }

        let mut index = 0;
        let mut body = Vec::with_capacity(self.sections.len() * 2);
        for (position, section) in self.sections.iter().enumerate() {
            if !section.title.is_empty() {
                body.push(section_title(section.title, position == 0).into_any_element());
            } else if position > 0 {
                body.push(rsx! { <div class="flex-none h-[18px]" /> }.into_any_element());
            }
            let mut rows = group();
            for (place, item) in section.items.iter().enumerate() {
                if place > 0 {
                    rows = rows.child(rule());
                }
                rows = rows.child(self.item(index, item, cx));
                index += 1;
            }
            body.push(rows.into_any_element());
        }

        // The extra rows change the scroll limit. Queue the scroll from the
        // expanded layout and repaint once the anchor has resolved.
        if std::mem::take(&mut self.reveal_gpu) {
            self.reach.anchor.scroll_to(window, cx);
            let page = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                let _ = page.update(cx, |_, cx| cx.notify());
            });
        }

        rsx! {
            <div
                base={page()}
                // Enter says what is in the box being typed into, by
                // leaving it: the one way a box is ever committed.
                on_action={cx.listener(|page, _: &Commit, window, cx| page.reach.nav.settle(window, cx))}
            >
                {...body}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_choices_follow_hotplug_and_wait_for_the_selected_preference() {
        let card = |slot: &str| Gpu { slot: slot.into(), name: "Twin".into(), driver: "test".into() };
        let mut sample = Snapshot { gpus: Arc::from([card("A"), card("B")]), gpu_index: Some(1), ..Snapshot::default() };
        let mut choices = GpuChoices::default();
        assert!(choices.update(&sample));
        assert_eq!(choices.current(gpu::AUTO).unwrap().slot, "B");
        sample.gpu = Some(18.);
        sample.cpu = 34.;
        assert!(!choices.update(&sample));
        assert!(choices.current("A").is_none());
        sample.gpu_type = "A".into();
        sample.gpu_index = Some(0);
        assert!(choices.update(&sample));
        assert_eq!(choices.current("A").unwrap().slot, "A");
        sample.gpus = Arc::from([card("B")]);
        sample.gpu_index = None;
        assert!(choices.update(&sample));
        assert!(choices.current("A").is_none());
        assert_eq!(choices.cards.len(), 1);
    }

    #[test]
    fn clock_slots_fill_three_rows_of_three() {
        assert_eq!(position(0), (0., 0.));
        assert_eq!(position(4), (42., 24.));
        assert_eq!(position(8), (84., 48.));
        for n in 0..9 {
            let (x, y) = position(n);
            assert!(4. + x + 42. <= 134. && 4. + y + 24. <= 80.);
        }
    }
}
