//! The machine's modes, behind the wrench in the bar.
//!
//! Four switches, each of which changes how the machine behaves rather than
//! how it looks. Three of them have a privileged half that installs itself the
//! first time they are turned on, which is the one place in the shell that
//! ever asks for a password.

use std::sync::{Arc, Weak};

use cae_core::features::{self, Mode};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, Global, IntoElement, KeyBinding,
    MouseButton, Render, Styled, Window, WindowHandle, actions, div, layer_shell::KeyboardInteractivity, prelude::*, px,
};

use crate::ours;
use crate::theme;
use crate::ui::controls::switch;
use crate::ui::glyph::glyph;
use crate::ui::{pointer, rsx, screen, surface};

actions!(features, [Close]);

/// What Quickshell is asked about before this is drawn.
pub(super) const PIECE: &str = "features";

/// How often the switches are read again while the menu is open: turning one
/// on sets a file and sometimes runs an installer, and the answer arrives
/// when it arrives.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(900);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Close, Some("Features"))]);
}

struct Menus {
    opening: Option<gpui::Task<()>>,
    open: Option<WindowHandle<Menu>>,
}

struct Shared(Entity<Menus>);

impl Global for Shared {}

pub fn keep(cx: &mut App) {
    let menus = cx.new(|_| Menus { opening: None, open: None });
    cx.set_global(Shared(menus));
}

/// Shows the menu, or shuts it if it is up. While it is still Quickshell's,
/// Quickshell is asked instead.
pub fn toggle(cx: &mut App) {
    let Some(shared) = cx.try_global::<Shared>().map(|shared| shared.0.clone()) else { return };
    ours::when_known(PIECE, cx, move |ours, cx| {
        if !ours {
            return cx.background_spawn(async { drop(cae_core::services::ipc("features", "toggleMenu", &[])) }).detach();
        }
        shared.update(cx, |menus, cx| menus.toggle(cx));
    });
}

impl Menus {
    fn toggle(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.open.take() {
            let _ = open.update(cx, |menu, window, cx| menu.leave(window, cx));
            return;
        }
        // A second toggle cancels the pending open. Reading the modes runs
        // systemctl for each service, so even the initial read belongs off UI.
        if self.opening.take().is_some() {
            return;
        }
        let display = screen::focused_or_first(cx);
        self.opening = Some(cx.spawn(async move |menus, cx| {
            let modes = cx.background_spawn(async { features::modes() }).await;
            let _ = menus.update(cx, |this, cx| {
                this.opening = None;
                let options = surface::panel(display, KeyboardInteractivity::OnDemand);
                let menus = cx.weak_entity();
                let opened = cx.open_window(options, move |window, cx| cx.new(|cx| Menu::new(menus, modes, window, cx)));
                this.open = opened.map_err(|error| eprintln!("cae: cannot open the features menu: {error}")).ok();
            });
        }));
    }

    fn gone(&mut self) {
        self.open = None;
    }
}

/// The worker holds the only strong reference for the duration of setup.
/// A cancelled prompt and a worker that failed to start both release it.
#[derive(Clone)]
struct Setup {
    id: &'static str,
    worker: Weak<()>,
}

impl Setup {
    fn begin(id: &'static str, pending: &mut Vec<Self>) -> Arc<()> {
        let worker = Arc::new(());
        pending.push(Self { id, worker: Arc::downgrade(&worker) });
        worker
    }

    fn completed(pending: &[Self]) -> Option<Self> {
        pending.iter().find(|setup| setup.worker.strong_count() == 0).cloned()
    }

    fn remove(&self, pending: &mut Vec<Self>) -> bool {
        let Some(index) = pending.iter().position(|setup| setup.worker.ptr_eq(&self.worker)) else { return false };
        pending.swap_remove(index);
        true
    }
}

pub struct Menu {
    menus: gpui::WeakEntity<Menus>,
    modes: Vec<Mode>,
    installing: Vec<Setup>,
    focus: FocusHandle,
    _looking: gpui::Task<()>,
}

impl Menu {
    fn new(menus: gpui::WeakEntity<Menus>, modes: Vec<Mode>, window: &mut Window, cx: &mut Context<Self>) -> Menu {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // The last actual read is separate from the optimistic switches.
        let mut previous = modes.clone();
        let looking = cx.spawn(async move |menu, cx| {
            loop {
                cx.background_executor().timer(LOOK_AGAIN).await;
                let Ok(done) = menu.read_with(cx, |menu: &Menu, _| Setup::completed(&menu.installing)) else { return };
                let recheck = done.as_ref().map(|setup| setup.id);
                previous = cx.background_spawn(async move { features::refresh(&previous, recheck) }).await;
                let landed = menu.update(cx, |menu: &mut Menu, cx| {
                    // A later click can have replaced this request during
                    // the probe. Retire only the one that actually finished.
                    let finished = done.is_some_and(|setup| setup.remove(&mut menu.installing));
                    if finished || menu.modes != previous {
                        menu.modes.clone_from(&previous);
                        cx.notify();
                    }
                });
                if landed.is_err() {
                    return;
                }
            }
        });
        Menu { menus, modes, installing: Vec::new(), focus, _looking: looking }
    }

    fn set(&mut self, mode: &Mode, cx: &mut Context<Self>) {
        let (id, on) = (mode.id, !mode.enabled);
        self.installing.retain(|setup| setup.id != id);
        let token = (on && !mode.ready).then(|| Setup::begin(id, &mut self.installing));
        // Shown at once: the file is written in a moment, and an installer
        // may take as long as it takes to type a password.
        if let Some(shown) = self.modes.iter_mut().find(|known| known.id == id) {
            shown.enabled = on;
        }
        cx.notify();
        crate::feeds::act(cx, move || features::set_then(id, on, move || drop(token)));
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let menus = self.menus.clone();
        window.remove_window();
        cx.defer(move |cx| {
            let _ = menus.update(cx, |menus, _| menus.gone());
        });
    }
}

impl Focusable for Menu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Menu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.modes.iter().filter(|mode| mode.enabled).count();
        let rows: Vec<AnyElement> = self
            .modes
            .iter()
            .enumerate()
            .map(|(at, mode)| {
                let said = if self.installing.iter().any(|setup| setup.id == mode.id) {
                    "Finish authentication to set up this mode"
                } else if mode.enabled && !mode.ready {
                    "Setup incomplete. Switch off and on to retry."
                } else {
                    mode.said
                };
                rsx! {
                    <div
                        id={("mode", at)}
                        class="flex flex-none items-center gap-[14px] p-[13px] cursor-pointer"
                        rounded={px(13.)}
                        bg={theme::glass_tile()}
                        hover={|style| style.bg(theme::white(0.12))}
                        onClick={cx.listener({
                            let mode = mode.clone();
                            move |menu: &mut Menu, _, _, cx| menu.set(&mode, cx)
                        })}
                    >
                        <div
                            class="flex flex-none items-center justify-center size-[38px] rounded-full"
                            bg={if mode.enabled { theme::accent() } else { theme::white(0.08) }}
                            text_color={if mode.enabled { theme::on_accent() } else { theme::text_dim() }}
                        >
                            {glyph(mode.glyph, px(20.))}
                        </div>
                        <div class="flex flex-col flex-1 min-w-[0px] gap-[2px]">
                            <div class="flex-none" text_size={px(13.5)}>{mode.name}</div>
                            <div class="flex-none" text_size={px(11.5)} text_color={theme::text_dim()}>{said}</div>
                        </div>
                        {switch(mode.enabled)}
                    </div>
                }
                .into_any_element()
            })
            .collect();

        rsx! {
            <div
                id="features"
                class="relative size-full flex items-start justify-center"
                key_context="Features"
                track_focus={&self.focus}
                font_family={theme::FONT}
                bg={theme::black(0.35)}
                on_action={cx.listener(|menu: &mut Menu, _: &Close, window, cx| menu.leave(window, cx))}
                onMouseDown={(MouseButton::Left, cx.listener(|menu: &mut Menu, _, window, cx| menu.leave(window, cx)))}
            >
                <div
                    class="flex flex-col flex-none gap-[8px] p-[16px] w-[460px]"
                    mt={px(70.)}
                    rounded={px(20.)}
                    bg={theme::pane()}
                    shadow={theme::pane_shadows()}
                    text_color={theme::text()}
                    onMouseDown={(MouseButton::Left, |_, _: &mut Window, cx: &mut App| cx.stop_propagation())}
                >
                    <div class="flex flex-none items-baseline gap-[8px] px-[4px] pb-[4px]">
                        <div class="flex-1" text_size={px(15.)}>"Modes"</div>
                        <div text_size={px(11.5)} text_color={theme::text_faint()}>
                            {format!("{on} on")}
                        </div>
                    </div>
                    {...rows}
                </div>
                {pointer::see_out()}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_current_installer_requests_one_final_probe() {
        let mut pending = Vec::new();
        let old = Setup::begin("dynamic", &mut pending);
        assert!(Setup::completed(&pending).is_none());
        drop(old);
        let finished = Setup::completed(&pending).unwrap();
        pending.clear();
        let current = Setup::begin("dynamic", &mut pending);
        assert!(!finished.remove(&mut pending));
        assert!(Setup::completed(&pending).is_none());
        drop(current);
        assert!(Setup::completed(&pending).unwrap().remove(&mut pending));
        assert!(pending.is_empty());
    }

    #[test]
    fn setup_requests_for_different_modes_finish_independently() {
        let mut pending = Vec::new();
        let first = Setup::begin("dynamic", &mut pending);
        drop(Setup::begin("antiHeat", &mut pending));
        let done = Setup::completed(&pending).unwrap();
        assert_eq!(done.id, "antiHeat");
        assert!(done.remove(&mut pending));
        assert!(Setup::completed(&pending).is_none());
        drop(first);
        assert_eq!(Setup::completed(&pending).unwrap().id, "dynamic");
    }
}
