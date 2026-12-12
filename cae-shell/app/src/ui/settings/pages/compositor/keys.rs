//! Custom shortcuts and their actions.

use std::time::Duration;

use cae_core::hyprmod;
use gpui::{AnyElement, Context, Entity, IntoElement, Render, Window, div, prelude::*, px};

use crate::ui::controls::chip;
use crate::ui::field::Field;
use crate::ui::rsx;
use crate::ui::settings::frame::{Commit, Reach};
use crate::ui::settings::store::Store;
use crate::ui::settings::rows::{Confirmation, button, group, nothing, page, press_twice, row, rule, section_title, typed};

/// What a keybind does, as the helper names the three kinds.
const KINDS: [(&str, &str, &str); 3] = [
    ("exec", "Command", "firefox"),
    ("global", "Shell action", "caelestia:launcher"),
    ("lua", "Lua", "hl.dsp.togglefloating()"),
];

pub struct CustomKeys {
    reach: Reach,
    binds: Vec<hyprmod::Bind>,
    keys: Entity<Field>,
    does: Entity<Field>,
    kind: usize,
    removing: Confirmation<(usize, hyprmod::Bind)>,
    reading: Option<gpui::Task<()>>,
}

impl CustomKeys {
    pub fn new(reach: &Reach, window: &mut Window, cx: &mut Context<Self>) -> CustomKeys {
        let field = |placeholder: &'static str, cx: &mut Context<Self>| {
            let field = cx.new(|cx| Field::new(placeholder, cx));
            cx.observe(&field, |_, _, cx| cx.notify()).detach();
            field
        };
        let mut page = CustomKeys {
            reach: reach.clone(),
            binds: Vec::new(),
            keys: field("SUPER + B", cx),
            does: field(KINDS[0].2, cx),
            kind: 0,
            removing: Confirmation::default(),
            reading: None,
        };
        Store::follow_saves(&reach.store, &mut page, window, cx, Self::look);
        page
    }

    fn look(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.reading = Some(crate::ui::read_after(cx, Duration::ZERO, || hyprmod::overrides().binds, |page, binds| {
            if page.binds == binds {
                return false;
            }
            page.binds = binds;
            true
        }));
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let (keys, does) = (self.keys.read(cx).text().trim().to_string(), self.does.read(cx).text().trim().to_string());
        if keys.is_empty() || does.is_empty() {
            return;
        }
        let kind = KINDS[self.kind].0;
        self.reach.store.update(cx, |store, _| store.action(move || hyprmod::add_bind(&keys, kind, &does)));
        self.keys.update(cx, |field, cx| field.set_text("", cx));
        self.does.update(cx, |field, cx| field.set_text("", cx));
        self.reading = None;
        cx.notify();
    }

    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(bind) = self.binds.get(index) else { return };
        let Some((index, expected)) = self.removing.press((index, bind.clone()), cx) else { return };
        self.binds.remove(index);
        self.reach.store.update(cx, |store, _| store.action(move || hyprmod::remove_bind(index, &expected)));
        self.reading = None;
    }
}

impl Render for CustomKeys {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = !self.keys.read(cx).text().trim().is_empty() && !self.does.read(cx).text().trim().is_empty();
        let selected = self.removing.target();
        let binds: Vec<AnyElement> = self
            .binds
            .iter()
            .enumerate()
            .map(|(index, bind)| {
                let removing = selected.is_some_and(|(i, target)| *i == index && target == bind);
                let does = KINDS.iter().find(|(kind, ..)| *kind == bind.kind).map_or("Lua", |(_, does, _)| does);
                rsx! {
                    <div class="flex flex-col flex-none">
                        {...(index > 0).then(rule)}
                        <div base={row(bind.combo.clone(), format!("{does}: {}", bind.value), true)}>
                            <div
                                base={press_twice("delete", removing, "Remove")}
                                id={("remove", index)}
                                onClick={cx.listener(move |page, _, _, cx| page.remove(index, cx))}
                            />
                        </div>
                    </div>
                }
                .into_any_element()
            })
            .collect();

        rsx! {
            <div base={page()} on_action={cx.listener(|page, _: &Commit, _, cx| page.add(cx))}>
                <div base={group()}>
                    {...binds}
                    {...self.binds.is_empty().then(|| nothing("keyboard", "No custom shortcuts yet"))}
                </div>

                {section_title("New shortcut", false)}
                <div base={group()}>
                    <div base={row("Keys", "Use Hyprland key names", true)}>{typed(&self.keys, self.keys.read(cx).is_focused())}</div>
                    {rule()}
                    <div base={row("Action", "", true)}>
                        <div class="flex flex-none items-center gap-[4px]">
                            {for (index, (_, label, _)) in KINDS.iter().enumerate() {
                                <div
                                    base={chip(*label, index == self.kind)}
                                    id={("kind", index)}
                                    onClick={cx.listener(move |page, _, _, cx| {
                                        page.kind = index;
                                        cx.notify();
                                    })}
                                />
                            }}
                        </div>
                    </div>
                    {rule()}
                    <div base={row("Target", KINDS[self.kind].2, true)}>{typed(&self.does, self.does.read(cx).is_focused())}</div>
                </div>
                <div class="flex flex-none justify-end pt-[12px]">
                    <div
                        base={button("add", "Add shortcut", true)}
                        id="add"
                        when={(!ready, |button| button.opacity(0.45))}
                        onClick={cx.listener(|page, _, _, cx| page.add(cx))}
                    />
                </div>
            </div>
        }
    }
}
