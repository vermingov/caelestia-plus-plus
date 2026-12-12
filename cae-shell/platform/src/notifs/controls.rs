//! Changes made by the notification centre, toasts and key bindings.

use super::{Notifs, State, bus, hide_popup, reason};

impl State {
    fn hide_popups(&mut self) {
        for notification in self.list.iter_mut().filter(|n| n.popup) {
            hide_popup(notification, &mut self.images);
        }
        self.clocks.clear();
    }

    fn set_dnd(&mut self, on: bool) -> bool {
        if self.dnd == on {
            return false;
        }
        self.dnd = on;
        if on {
            self.hide_popups();
        }
        true
    }

    fn set_centre(&mut self, output: &str) -> bool {
        if self.centre == output {
            return false;
        }
        output.clone_into(&mut self.centre);
        if !output.is_empty() {
            self.hide_popups();
            self.unseen.clear();
        }
        true
    }
}

impl Notifs {
    pub fn set_dnd(&self, on: bool) {
        self.apply(false, |state| state.set_dnd(on));
    }

    pub fn toggle_dnd(&self) {
        self.apply(false, |state| state.set_dnd(!state.dnd));
    }

    /// Opening the centre on one display hides every toast and marks
    /// the history as seen. An empty output closes it.
    pub fn set_centre(&self, output: &str) {
        self.apply(false, |state| state.set_centre(output));
    }

    /// Follow a renamed output or close a disconnected one. Compare under
    /// the state lock so a concurrent user action on another screen wins.
    pub fn move_centre_if(&self, previous: &str, next: &str) {
        self.apply(false, |state| {
            if previous.is_empty() || previous == next || state.centre != previous {
                return false;
            }
            next.clone_into(&mut state.centre);
            true
        });
    }

    pub fn toggle_centre(&self, output: &str) {
        self.apply(false, |state| state.set_centre(if state.centre.is_empty() { output } else { "" }));
    }

    /// Takes one off the screen without taking it out of the history.
    pub fn dismiss_popup(&self, id: u32) {
        self.update(|state| {
            state.clocks.remove(&id);
            match state.list.iter_mut().find(|n| n.id == id && n.popup) {
                Some(notif) => {
                    hide_popup(notif, &mut state.images);
                    true
                }
                None => false,
            }
        });
    }

    /// Closes one for good, and tells whoever sent it.
    pub fn close(&self, id: u32, why: u32) {
        let mut closed = false;
        self.update(|state| {
            let before = state.list.len();
            state.list.retain(|n| n.id != id);
            state.clocks.remove(&id);
            state.unseen.remove(&id);
            closed = state.list.len() != before;
            closed
        });
        if closed {
            self.emit_closed(id, why);
        }
    }

    /// Closes everything one application sent — a swipe on its group.
    pub fn close_app(&self, app_name: &str) {
        let mut closed = Vec::new();
        self.update(|state| {
            state.list.retain(|n| {
                if n.app_name != app_name {
                    return true;
                }
                state.clocks.remove(&n.id);
                state.unseen.remove(&n.id);
                closed.push(n.id);
                false
            });
            !closed.is_empty()
        });
        for id in closed {
            self.emit_closed(id, reason::DISMISSED);
        }
    }

    pub fn clear(&self) {
        let mut closed = Vec::new();
        self.update(|state| {
            closed = state.list.drain(..).map(|n| n.id).collect();
            state.clocks.clear();
            state.unseen.clear();
            !closed.is_empty()
        });
        for id in closed {
            self.emit_closed(id, reason::DISMISSED);
        }
    }

    /// Tells the sender a button was pressed.
    ///
    /// A notification that is not `resident` is finished once it has been
    /// acted on — that is what the spec says the flag means — so it goes as
    /// well, and the sender is told why.
    pub fn invoke(&self, id: u32, action: &str) {
        let resident = self
            .inner
            .state
            .lock()
            .ok()
            .and_then(|s| s.list.iter().find(|n| n.id == id).map(|n| n.resident))
            .unwrap_or(false);

        self.emit("ActionInvoked", &(id, action));

        if resident {
            self.dismiss_popup(id);
        } else {
            self.close(id, reason::DISMISSED);
        }
    }

    fn emit_closed(&self, id: u32, why: u32) {
        self.emit("NotificationClosed", &(id, why));
    }

    fn emit<B>(&self, signal: &str, body: &B)
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        let connection = self.inner.bus.lock().unwrap_or_else(|e| e.into_inner()).upgrade();
        let Some(connection) = connection else { return };
        let _ = connection.emit_signal(None::<()>, bus::PATH, bus::NAME, signal, body);
    }
}
