//! Dashboard and Utilities both open from a narrow pointer strip. Wayland
//! can put a new surface under a stationary cursor, so wait for real motion.

use std::time::Duration;

use gpui::{
    App, AppContext, Bounds, Context, IntoElement, MouseMoveEvent, Pixels, Render, Styled, Task, Window, WindowHandle,
    canvas, div, prelude::*,
};

use super::{Ask, rsx};

/// Opening an already visible drawer must leave its state intact.
pub(super) fn answer<T: Render + 'static, Owner: 'static>(
    ask: Ask,
    open: Option<WindowHandle<T>>,
    cx: &mut Context<Owner>,
    show: impl FnOnce(&mut Context<Owner>) -> Option<WindowHandle<T>>,
    leave: fn(&mut T, &mut Window, &mut Context<T>),
) -> Option<WindowHandle<T>> {
    match (ask, open) {
        (Ask::Show, Some(_)) | (Ask::Hide, None) => open,
        (Ask::Show | Ask::Toggle, None) => show(cx),
        (Ask::Hide | Ask::Toggle, Some(pane)) => {
            let _ = pane.update(cx, leave);
            None
        }
    }
}

/// A drawer opened by a key starts following the pointer on first contact.
/// Dropping the task cancels a close when the pointer comes back.
pub(super) struct Hover {
    follows: bool,
    closing: Option<Task<()>>,
}

impl Hover {
    pub fn new(by_hover: bool) -> Self {
        Self { follows: by_hover, closing: None }
    }

    pub fn changed<T: 'static>(
        &mut self, hovered: bool, window: &mut Window, cx: &mut Context<T>,
        leave: fn(&mut T, &mut Window, &mut Context<T>),
    ) {
        if hovered {
            self.follows = true;
            self.closing = None;
        } else if self.follows {
            // Moving between controls briefly crosses empty space.
            self.close_after(Duration::from_millis(260), window, cx, leave);
        }
    }

    pub fn close_after<T: 'static>(
        &mut self, wait: Duration, window: &mut Window, cx: &mut Context<T>,
        leave: fn(&mut T, &mut Window, &mut Context<T>),
    ) {
        self.closing = Some(cx.spawn_in(window, async move |pane, cx| {
            cx.background_executor().timer(wait).await;
            let _ = pane.update_in(cx, leave);
        }));
    }
}

pub(super) struct Edge {
    input: Option<Bounds<Pixels>>,
    checking: bool,
    show: Box<dyn Fn(&mut App)>,
}

impl Edge {
    pub fn new(input: Option<Bounds<Pixels>>, show: impl Fn(&mut App) + 'static) -> Self {
        Self { input, checking: false, show: Box::new(show) }
    }

    fn moved(&mut self, _: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        // Many moves can arrive while the compositor replies. The answer
        // belongs only to this display's edge and only while it exists.
        if std::mem::replace(&mut self.checking, true) {
            return;
        }
        cx.spawn(async move |edge, cx| {
            let covered = cx.background_spawn(async { cae_core::hypr::fullscreen_focused() }).await;
            let _ = edge.update(cx, |edge, cx| {
                edge.checking = false;
                if !covered {
                    (edge.show)(cx);
                }
            });
        }).detach();
    }
}

impl Render for Edge {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        rsx! {
            <div id="edge" class="size-full" onMouseMove={cx.listener(Self::moved)}>
                {...self.input.map(|area| rsx! {
                    <canvas
                        class="absolute size-full"
                        prepaint={move |_, window: &mut Window, _: &mut App| window.set_input_region(Some(&[area]))}
                        paint={|_, _, _, _| ()}
                    />
                })}
            </div>
        }
    }
}
