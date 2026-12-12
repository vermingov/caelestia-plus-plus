//! Monitor arrangement, scale, resolution and primary display.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use cae_core::hyprmod::{self, Overrides};
use cae_core::monitors::{self, Monitor};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, Render, SharedString, Window, canvas, div, prelude::*, px,
};
use serde_json::Value;

use crate::theme;
use crate::ui::controls::{switch, warning};
use crate::ui::rsx;
use crate::ui::settings::frame::Reach;
use crate::ui::settings::store::Store;
use crate::ui::settings::rows::{
    button, chosen_mark, figure, figure_text, group, page, pick, press, pressable, row, rule, section_title, step,
};

mod arrangement;
use arrangement::{Drag, Transform};

const CANVAS: Pixels = px(250.);
const CANVAS_PAD: f32 = 22.;

pub struct Monitors {
    reach: Reach,
    monitors: Vec<Monitor>,
    saved: Overrides,
    selected: String,
    drag: Option<Drag>,
    /// Fit only when the layout changes. Pointer events use the mapping
    /// that was actually painted, including the scroll offset.
    fit: Transform,
    view: Rc<Cell<Transform>>,
    modes_open: bool,
    reading: Option<gpui::Task<()>>,
    looked: bool,
}

impl Monitors {
    pub fn new(reach: &Reach, window: &mut Window, cx: &mut Context<Self>) -> Monitors {
        let mut page = Monitors {
            reach: reach.clone(),
            monitors: Vec::new(),
            saved: Overrides::default(),
            selected: String::new(),
            drag: None,
            fit: Transform::default(),
            view: Rc::default(),
            modes_open: false,
            reading: None,
            looked: false,
        };
        Store::follow_saves(&reach.store, &mut page, window, cx, Self::look);
        page
    }

    fn look(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        // A mode change may still be reaching the display after Hyprland
        // acknowledges it. Start that delay only once the writer has finished.
        let after = if self.looked { Duration::from_millis(500) } else { Duration::ZERO };
        let layout = || (monitors::list(), hyprmod::overrides());
        self.reading = Some(crate::ui::read_after(cx, after, layout, |page, found| {
            (page.monitors, page.saved) = found;
            page.fit = Transform::fit(&page.monitors);
            if let Some(drag) = &mut page.drag {
                drag.reload(&page.monitors);
            }
            page.looked = true;
            if !page.monitors.iter().any(|monitor| monitor.name == page.selected) {
                page.selected = page.monitors.first().map(|monitor| monitor.name.clone()).unwrap_or_default();
            }
            true
        }));
    }

    fn selected(&self) -> Option<&Monitor> {
        self.monitors.iter().find(|monitor| monitor.name == self.selected)
    }

    fn save(&mut self, name: &str, field: &str, value: Value, cx: &mut Context<Self>) {
        let Some(live) = self.monitors.iter().find(|monitor| monitor.name == name) else { return };
        let spec = live.edit(self.saved.monitors.remove(name), field, value);
        self.saved.monitors.insert(name.to_string(), spec.clone());
        let monitor = name.to_string();
        self.reach.store.update(cx, |store, _| store.run(format!("monitor {monitor}"), move || hyprmod::set_monitor(&monitor, &spec)));
        self.reading = None;
        cx.notify();
    }

    fn step_scale(&mut self, name: &str, direction: f64, cx: &mut Context<Self>) {
        let Some(monitor) = self.monitors.iter_mut().find(|monitor| monitor.name == name) else { return };
        // Apply each click to the preceding click, even while the helper is
        // catching up. The next layout read reconciles the actual scale.
        let scale = ((monitor.scale + direction * 0.25).clamp(0.5, 3.) * 4.).round() / 4.;
        monitor.scale = scale;
        self.fit = Transform::fit(&self.monitors);
        self.save(name, "scale", scale.into(), cx);
    }

    fn pressed(&mut self, name: String, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.selected = name.clone();
        self.modes_open = false;
        self.drag = Drag::begin(name, self.view.get().pointer(event.position), &self.monitors);
        cx.notify();
    }

    fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_mut().filter(|_| event.dragging()) else { return };
        if drag.move_to(self.view.get().pointer(event.position)) {
            cx.notify();
        }
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        if drag.now != drag.start {
            // Shown where it was let go at once: the compositor takes a
            // moment to agree, and until it does the picture would jump back.
            if let Some(monitor) = self.monitors.iter_mut().find(|monitor| monitor.name == drag.name) {
                (monitor.x, monitor.y) = drag.now;
                self.fit = Transform::fit(&self.monitors);
            }
            self.save(&drag.name, "position", format!("{}x{}", drag.now.0, drag.now.1).into(), cx);
        }
        cx.notify();
    }

    /// The picture of the screens: each where it is, to scale, and the one
    /// being dragged where the drag has it.
    fn picture(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fit = self.fit;
        let (scale, origin) = (fit.scale, fit.origin);
        let view = self.view.clone();
        let placed = self.monitors.iter().map(|monitor| {
            let mut place = monitor.placed();
            if let Some(drag) = self.drag.as_ref().filter(|drag| drag.name == monitor.name) {
                (place.x, place.y) = drag.now;
            }
            (monitor, place)
        });

        rsx! {
            <div
                id="screens"
                class="relative flex-none w-full overflow-hidden"
                h={CANVAS}
                rounded={px(10.)}
                bg={theme::white(0.03)}
                shadow={theme::edge(0.05)}
                onMouseMove={cx.listener(|page, event, _, cx| page.moved(event, cx))}
                onMouseUp={(MouseButton::Left, cx.listener(|page, _, _, cx| page.released(cx)))}
                onMouseUpOut={(MouseButton::Left, cx.listener(|page, _, _, cx| page.released(cx)))}
            >
                <canvas
                    class="absolute size-full"
                    prepaint={move |bounds, _, _| view.set(fit.on_canvas(bounds))}
                    paint={|_, _, _, _| ()}
                />
                {for (index, (monitor, place)) in placed.enumerate() {
                    <div
                        id={("screen", index)}
                        class="absolute flex flex-col items-center justify-center gap-[2px] overflow-hidden"
                        left={px(origin.0 + place.x as f32 * scale)}
                        top={px(origin.1 + place.y as f32 * scale)}
                        w={px(place.w as f32 * scale)}
                        h={px(place.h as f32 * scale)}
                        rounded={px(6.)}
                        bg={theme::white(if monitor.name == self.selected { 0.13 } else { 0.07 })}
                        shadow={if monitor.name == self.selected { theme::edge_in(theme::accent().opacity(0.8)) } else { theme::edge(0.1) }}
                        when={(monitor.disabled, |screen| screen.opacity(0.4))}
                        when={(!monitor.disabled, |screen| screen.cursor_grab())}
                        onMouseDown={(MouseButton::Left, cx.listener({
                            let name = monitor.name.clone();
                            move |page, event, _, cx| page.pressed(name.clone(), event, cx)
                        }))}
                    >
                        <div class="truncate" text_size={px(12.5)} font_weight={FontWeight::MEDIUM}>{monitor.name.clone()}</div>
                        <div class="truncate" text_size={px(11.)} text_color={theme::text_faint()} font_features={theme::tabular()}>
                            {monitor.mode()}
                        </div>
                    </div>
                }}
            </div>
        }
    }
}

impl Render for Monitors {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.looked && self.monitors.is_empty() {
            return rsx! { <div base={page()}>{warning("Hyprland is not saying what screens there are.")}</div> };
        }
        let Some(monitor) = self.selected() else { return rsx! { <div base={page()} /> } };
        let name = monitor.name.clone();
        let primary = self.saved.primary == name;
        let saved = self.saved.monitors.contains_key(&name);
        let several = self.monitors.len() > 1;

        let (lower, raise) = (monitor.scale > 0.5, monitor.scale < 3.);
        let (to_lower, to_raise, to_forget, to_primary) = (name.clone(), name.clone(), name.clone(), name.clone());

        let active_mode = monitor.mode();
        let modes = self.modes_open.then(|| {
            monitor
                .available_modes
                .iter()
                .enumerate()
                .map(|(index, listed)| {
                    let mode = monitors::mode_from(listed);
                    let (chosen, to) = (mode == active_mode, name.clone());
                    rsx! {
                        <div
                            base={pick("aspect_ratio", listed.trim_end_matches("Hz").replace('@', " at ") + " Hz", "", chosen)}
                            id={("mode", index)}
                            onClick={cx.listener(move |page, _, _, cx| {
                                page.modes_open = false;
                                page.save(&to, "mode", mode.clone().into(), cx);
                            })}
                        >
                            {...chosen.then(chosen_mark)}
                        </div>
                    }
                    .into_any_element()
                })
                .collect::<Vec<AnyElement>>()
        });

        rsx! {
            <div base={page()}>
                {self.picture(cx)}
                {...several.then(|| rsx! {
                    <div class="pt-[8px]" text_size={px(11.5)} text_color={theme::text_faint()}>
                        {"Drag a display to reposition it. Release to apply."}
                    </div>
                })}

                {section_title(SharedString::from(if monitor.description.is_empty() { name.clone() } else { format!("{name}, {}", monitor.description) }), false)}
                <div base={group()}>
                    <div
                        base={pressable(row("Resolution and refresh rate", "", true))}
                        id="modes"
                        onClick={cx.listener(|page, _, _, cx| {
                            page.modes_open = !page.modes_open;
                            cx.notify();
                        })}
                    >
                        <div class="flex flex-none items-center gap-[6px]" text_size={px(13.)} text_color={theme::text_dim()} font_features={theme::tabular()}>
                            {active_mode.replace('@', " at ") + " Hz"}
                            {press(if self.modes_open { "expand_less" } else { "expand_more" }, self.modes_open)}
                        </div>
                    </div>
                    {...modes.map(|modes| rsx! {
                        <div id="mode-list" class="flex flex-col flex-none max-h-[264px] overflow-y-scroll pl-[14px]">{...modes}</div>
                    })}
                    {rule()}
                    <div base={row("Scale", "Adjust the size of text and windows", true)}>
                        <div class="flex flex-none items-center gap-[2px]">
                            <div
                                base={step("remove", lower)}
                                id="scale-down"
                                when={(lower, |end| end.on_click(cx.listener(move |page, _, _, cx| page.step_scale(&to_lower, -1., cx))))}
                            />
                            {figure(figure_text(monitor.scale * 100., 1., "%"))}
                            <div
                                base={step("add", raise)}
                                id="scale-up"
                                when={(raise, |end| end.on_click(cx.listener(move |page, _, _, cx| page.step_scale(&to_raise, 1., cx))))}
                            />
                        </div>
                    </div>
                    {...several.then(|| rsx! {
                        <div class="flex flex-col flex-none">
                            {rule()}
                            <div
                                base={pressable(row("Primary", "Open workspace 1 on this display after restart", true))}
                                id="primary"
                                onClick={cx.listener(move |page, _, _, cx| {
                                    let name = if primary { String::new() } else { to_primary.clone() };
                                    page.saved.primary = name.clone();
                                    page.reading = None;
                                    page.reach.store.update(cx, |store, _| store.run("primary monitor", move || hyprmod::set_primary(&name)));
                                    cx.notify();
                                })}
                            >
                                {switch(primary)}
                            </div>
                        </div>
                    })}
                </div>
                {...saved.then(|| rsx! {
                    <div class="flex flex-none justify-end pt-[14px]">
                        <div
                            base={button("restart_alt", "Reset display settings", false)}
                            id="forget"
                            onClick={cx.listener(move |page, _, _, cx| {
                                let name = to_forget.clone();
                                page.saved.monitors.remove(&name);
                                page.reach.store.update(cx, |store, _| store.run(format!("monitor {name}"), move || hyprmod::forget_monitor(&name)));
                                page.reading = None;
                                cx.notify();
                            })}
                        />
                    </div>
                })}
            </div>
        }
    }
}
