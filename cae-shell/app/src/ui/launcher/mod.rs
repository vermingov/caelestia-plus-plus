//! The launcher: one field, and whatever it finds.
//!
//! What it knows is kept for the life of the shell, because reading every
//! desktop entry, scheme and wallpaper is hundreds of milliseconds and a key
//! was just pressed. What it draws is not: the window exists while it is
//! open, and between opens the launcher is a list in memory and a socket.

mod pane;
mod rows;

use std::sync::{Arc, Mutex};

use cae_core::launcher::{self as backend, Control as Ask};
use futures::StreamExt;
use futures::channel::mpsc::{Sender, channel};
use gpui::{App, AppContext, Context, Entity, Global, WindowHandle, layer_shell::KeyboardInteractivity};

use crate::feeds::{Feeds, ordered};
use crate::ui::{screen, surface};
pub use pane::bind_keys;
use pane::Pane;

/// What the compositor's rules match on: the same name the old launcher had,
/// so the blur written for it is the blur this gets.
const NAMESPACE: &str = "caelestia-launcher";

/// What the launcher lists, shared between the thread that draws and the
/// threads that read disks on its behalf.
type Index = Arc<Mutex<backend::Launcher>>;

pub struct Launchers {
    index: Index,
    open: Option<WindowHandle<Pane>>,
    refresh: Sender<()>,
}

/// Where the rest of the shell finds it.
struct Shared(Entity<Launchers>);

impl Global for Shared {}

/// What a key or the door asks of it: shown with a query, hidden, or
/// toggled. False when this shell has no launcher, which is one started to
/// be looked at beside another.
pub fn ask(ask: Ask, cx: &mut App) -> bool {
    let Some(launchers) = cx.try_global::<Shared>().map(|shared| shared.0.clone()) else { return false };
    launchers.update(cx, |launchers, cx| launchers.answer(ask, cx));
    true
}

/// Toggles this shell's launcher. False when there is none, which is a shell
/// that was started to be looked at beside another one.
pub fn toggle(cx: &mut App) -> bool {
    ask(Ask::Toggle(String::new()), cx)
}

impl Launchers {
    /// Reads what there is to launch, and then starts answering for it.
    ///
    /// The reading is every desktop entry, every scheme and every wallpaper,
    /// with an icon found for each application: most of a second, so it
    /// happens away from the thread that draws and the bar does not wait for
    /// it. Until it is done there is no launcher to open, which is the first
    /// moments of the session.
    pub fn start(cx: &mut App, feeds: &Feeds) {
        let feeds = feeds.clone();
        cx.spawn(async move |cx| {
            let (index, sources) = cx
                .background_spawn(async {
                    let (launcher, sources) = backend::Launcher::tracked();
                    launcher.warm();
                    (Arc::new(Mutex::new(launcher)), sources)
                })
                .await;
            cx.update(|cx| Launchers::serve(index, sources, &feeds, cx));
        })
        .detach();
    }

    /// Starts answering the socket, unless something already is: there is
    /// one socket, and taking it would take the launcher key from the shell
    /// that is in use.
    fn serve(index: Index, sources: backend::Sources, feeds: &Feeds, cx: &mut App) {
        let refresh = refresh_on_close(index.clone(), sources, cx);
        let launchers = cx.new(|cx| {
            // Another workspace coming to the front is the person looking
            // away, and a launcher holding the keyboard cannot lose focus to
            // notice that for itself.
            let mut view = feeds.hypr.read(cx).value.view.clone();
            cx.observe(&feeds.hypr, move |launchers: &mut Launchers, hypr, cx| {
                let state = &hypr.read(cx).value;
                if state.view != view {
                    view.clone_from(&state.view);
                    launchers.answer(Ask::Hide, cx);
                } else if launchers.open.is_some() && state.focused_fullscreen {
                    launchers.answer(Ask::Hide, cx);
                }
            })
            .detach();
            Launchers { index: index.clone(), open: None, refresh }
        });
        cx.set_global(Shared(launchers.clone()));

        follow_installs(index);
        if backend::already_running() {
            eprintln!("cae: another launcher is answering the socket, which is left to it");
            return;
        }
        let (mut send, mut asked) = ordered();
        if let Err(error) = backend::listen(move |ask| {
            send(ask);
        }) {
            eprintln!("cae: cannot listen on {}: {error}", backend::socket_path().display());
            return;
        }
        cx.spawn(async move |cx| {
            while let Some(ask) = asked.next().await {
                launchers.update(cx, |launchers, cx| launchers.answer(ask, cx));
            }
        })
        .detach();
    }

    fn answer(&mut self, ask: Ask, cx: &mut Context<Self>) {
        match (ask, self.open.take()) {
            (Ask::Show(query), Some(window)) => {
                // Already up: a keybind for a mode still gets its mode.
                if !query.is_empty() {
                    let _ = window.update(cx, |pane, _, cx| pane.fill(query, cx));
                }
                self.open = Some(window);
            }
            (Ask::Show(query) | Ask::Toggle(query), None) => {
                self.open = self.show(query, cx);
            }
            (Ask::Hide | Ask::Toggle(_), Some(window)) => {
                let _ = window.update(cx, |_, window, _| window.remove_window());
                let _ = self.refresh.try_send(());
            }
            (Ask::Hide, None) => {}
        }
    }

    /// The pane has taken itself down: something was launched, or Escape. It
    /// does that itself because it is the one being updated at the time, and
    /// a window cannot be reached into from inside its own update.
    fn gone(&mut self) {
        self.open = None;
        let _ = self.refresh.try_send(());
    }

    fn show(&mut self, query: String, cx: &mut Context<Self>) -> Option<WindowHandle<Pane>> {
        // A shortcut can beat the next focus event. Ask once and keep
        // exclusive keyboard input off a fullscreen window on that output.
        let focused = screen::focused_output(cx);
        if let Some((name, _)) = &focused
            && cx.global::<Feeds>().hypr.read(cx).value.fullscreen.contains(name)
        {
            return None;
        }
        let display = focused.map(|(_, display)| display);
        let options = surface::full_output(NAMESPACE, display, KeyboardInteractivity::Exclusive, None);
        let (index, launchers) = (self.index.clone(), cx.weak_entity());
        match cx.open_window(options, move |window, cx| cx.new(|cx| Pane::new(index, launchers, query, window, cx))) {
            Ok(window) => Some(window),
            Err(error) => {
                eprintln!("cae: cannot open the launcher: {error}");
                None
            }
        }
    }
}

/// A single sender has one reserved slot. Closures during a slow refresh
/// queue at most one more check, and an older scan can never win the race.
fn refresh_on_close(index: Index, mut sources: backend::Sources, cx: &mut App) -> Sender<()> {
    let (refresh, mut requests) = channel(0);
    cx.background_spawn(async move {
        while requests.next().await.is_some() {
            sources.refresh(&index, true);
        }
    })
    .detach();
    refresh
}

/// Keeps the list of applications in step with the disk, so that something
/// installed while the launcher is idle is there the next time it opens.
fn follow_installs(index: Index) {
    std::thread::spawn(move || {
        let reload = move || {
            let fresh = backend::Apps::load();
            if let Ok(mut index) = index.lock() {
                index.take_apps(fresh);
            }
        };
        if let Err(error) = backend::watch_applications(reload) {
            eprintln!("cae: not watching for new applications: {error}");
        }
    });
}
