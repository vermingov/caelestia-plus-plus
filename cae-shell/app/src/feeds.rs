//! What the desktop is doing, kept current.
//!
//! The backend is threads that block: on Hyprland's event socket, on a pipe
//! of audio, on D-Bus. Each is handed a callback and calls it when there is
//! something new. GPUI's state lives on one thread, so the callback only puts
//! the value on a channel, and a task on that thread moves it into the entity
//! the views are watching. Nothing is polled from the drawing side.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cae_core::{config, guards, hypr, logo, media, notifs, services, spectrum, system, tray, volume};
use futures::{Stream, StreamExt};
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{App, AppContext, Entity, Global};

/// The latest value of one thing the shell shows.
pub struct Feed<T> {
    pub value: T,
}

/// All three parts of the bar use the same snapshot of the two files.
#[derive(Clone, PartialEq)]
pub struct Settings {
    pub logo: logo::Logo,
    pub workspaces: logo::BarConfig,
    pub layout: logo::Layout,
}

impl Settings {
    pub fn read() -> Settings {
        Self::from_files(&config::Snapshot::read())
    }

    pub fn from_files(files: &config::Snapshot) -> Settings {
        Settings {
            logo: logo::read_from(&files.shell, &files.prefs),
            workspaces: logo::bar_config_from(&files.shell),
            layout: logo::layout_from(&files.shell, &files.prefs),
        }
    }
}

/// One frame of the visualiser.
#[derive(Clone, Default)]
pub struct Spectrum {
    pub bars: spectrum::Bands,
    pub live: bool,
}

/// Every feed, as handles. Cloning is cloning handles: there is one of each.
#[derive(Clone)]
pub struct Feeds {
    pub hypr: Entity<Feed<hypr::State>>,
    pub system: Entity<Feed<system::Snapshot>>,
    pub services: Entity<Feed<services::Snapshot>>,
    pub tray: Entity<Feed<Vec<tray::Item>>>,
    pub media: Entity<Feed<Option<media::NowPlaying>>>,
    pub spectrum: Entity<Feed<Spectrum>>,
    pub settings: Entity<Feed<Settings>>,
    /// Every notification there is, newest first, and what state the centre
    /// and do-not-disturb are in. The bell reads a summary of it.
    pub notifs: Entity<Feed<notifs::Feed>>,
    /// The server itself, for whatever a notification is told to do. A shell
    /// that is only being looked at has one that serves nobody; see `start`.
    pub server: notifs::Notifs,
    /// Whether this shell is the desktop's notification server.
    pub serving: bool,
    /// What the two guard daemons are saying, in full: the counts are in
    /// `services`, and this is what the prompts and the security centre are
    /// drawn from. Its own feed because it changes when a daemon speaks
    /// rather than on a tick, and a frozen program is waiting.
    pub guards: Entity<Feed<Vec<guards::Detail>>>,
    /// The guards themselves, for saying a word back to one.
    pub watcher: Arc<guards::Watcher>,
    /// Whether any bar that could show the spectrum is in view, which is
    /// whether it is recorded at all. The bars say; see `ui::bar`.
    pub spectrum_wanted: spectrum::Wanted,
    /// Wakes the slow feed early.
    ///
    /// Everything on that feed is a question put to another program, asked
    /// at the rate a stale answer would be noticed at. That rate is far too
    /// slow for an answer the person has just changed themselves: a power
    /// profile picked by hand sat unchanged on the screen for up to five
    /// seconds, which reads as the click having missed.
    pub sooner: Sooner,
}

/// A nudge to a sampling thread, and the waiting half it sleeps on.
///
/// One sender kept in `Feeds`, so anything holding the feeds can ask for the
/// answers to be re-read now. A missed nudge costs a tick, never a hang.
#[derive(Clone)]
pub struct Sooner(std::sync::mpsc::SyncSender<()>);

impl Sooner {
    pub fn ask(&self) {
        let _ = self.0.try_send(());
    }
}

/// Does something that changes what the slow feed reports, off the thread
/// that draws, and has the feed look again the moment it is done.
///
/// Every such action goes through here rather than spawning for itself.
/// Spawning is the easy half and the half that gets remembered; asking the
/// feed to look again is the half that makes the switch move, and four
/// separate call sites were written without it before this existed — each
/// one a toggle that sat still for up to a tick and read as a dead click.
///
/// Taken from the global rather than a handle, so a view with no reason to
/// hold the feeds can still act without one being threaded to it.
pub fn act(cx: &mut App, work: impl FnOnce() + Send + 'static) {
    let sooner = cx.try_global::<Feeds>().map(|feeds| feeds.sooner.clone());
    cx.background_spawn(async move {
        work();
        if let Some(sooner) = sooner {
            sooner.ask();
        }
    })
    .detach();
}

/// Where anything that opens something of its own finds them: a window opened
/// from a button on a panel is not handed down a tree the way a bar is.
impl Global for Feeds {}

/// How often the readouts are re-read. A second is the rate at which a CPU
/// percentage means anything.
const TICK: Duration = Duration::from_secs(1);

/// The slow tick. Everything on it is a question put to somebody else, so it
/// runs at the rate a person would notice a stale answer at.
const SLOW_TICK: Duration = Duration::from_secs(5);

/// How often the shell looks for a newer release of itself. Rarely: it is a
/// fetch over the network, and a release is a thing that happens on a good
/// day, not on a good minute.
const UPDATE_CHECK: Duration = Duration::from_secs(3 * 60 * 60);

/// Land changes on the UI thread until the feed goes away.
fn deliver<T: 'static>(cx: &mut App, entity: &Entity<Feed<T>>, mut values: impl Stream<Item = T> + Unpin + 'static) {
    let entity = entity.downgrade();
    cx.spawn(async move |cx| {
        while let Some(value) = values.next().await {
            let landed = entity.update(cx, |feed, cx| {
                feed.value = value;
                cx.notify();
            });
            if landed.is_err() {
                break;
            }
        }
    })
    .detach();
}

/// Ordered feeds deliver every change, including intermediate transitions.
fn pump<T: Send + 'static>(
    cx: &mut App,
    entity: &Entity<Feed<T>>,
    produce: impl FnOnce(UnboundedSender<T>) + Send + 'static,
) {
    let (tx, rx) = unbounded();
    std::thread::spawn(move || produce(tx));
    deliver(cx, entity, rx);
}

/// For feeds that already skip intermediate frames, replace the pending
/// snapshot at the producer. Only the empty-to-full transition queues a
/// wakeup, so even a stalled UI holds at most one waiting frame.
fn latest<T: Send>() -> (impl Fn(T) + Clone + Send, impl Stream<Item = T> + Unpin) {
    let slot = Arc::new(Mutex::new(None));
    let pending = slot.clone();
    let (wake, changes) = unbounded::<()>();
    let send = move |value| {
        if slot.lock().unwrap().replace(value).is_none() {
            let _ = wake.unbounded_send(());
        }
    };
    let values = changes.map(move |()| pending.lock().unwrap().take().expect("a wakeup has a pending value"));
    (send, values)
}

impl Feeds {
    /// `serving` is whether this process is the desktop's notification
    /// server and tray watcher. A shell run beside the real one, to look at
    /// it, must not be: there is one bus name for each, and one socket, and
    /// taking any of them would take it from the shell that is actually in
    /// use.
    pub fn start(cx: &mut App, serving: bool) -> Feeds {
        let watcher = Arc::new(guards::Watcher::start());
        let server = if serving { notifs::start() } else { notifs::Notifs::new() };
        let (sooner, asked) = std::sync::mpsc::sync_channel(1);

        let feeds = Feeds {
            hypr: cx.new(|_| Feed { value: hypr::read_state() }),
            system: cx.new(|_| Feed { value: system::Snapshot::default() }),
            services: cx.new(|_| Feed { value: services::read(watcher.read()) }),
            tray: cx.new(|_| Feed { value: tray::items() }),
            media: cx.new(|_| Feed { value: media::now() }),
            spectrum: cx.new(|_| Feed { value: Spectrum::default() }),
            settings: cx.new(|_| Feed { value: Settings::read() }),
            notifs: cx.new(|_| Feed { value: server.feed() }),
            server: server.clone(),
            serving,
            guards: cx.new(|_| Feed { value: watcher.detail() }),
            watcher: watcher.clone(),
            // Not until a bar has said it is in view: a shell starting under
            // a fullscreen game has no reason to start recording.
            spectrum_wanted: spectrum::Wanted::new(false),
            sooner: Sooner(sooner),
        };

        pump(cx, &feeds.hypr, |tx| hypr::watch(move |state| drop(tx.unbounded_send(state))));
        pump(cx, &feeds.tray, move |tx| {
            if serving {
                cae_core::watcher::serve();
            }
            tray::watch(move |items| drop(tx.unbounded_send(items)))
        });
        pump(cx, &feeds.media, |tx| media::watch(move |now| drop(tx.unbounded_send(now))));
        let wanted = feeds.spectrum_wanted.clone();
        let (frame, frames) = latest();
        deliver(cx, &feeds.spectrum, frames);
        std::thread::spawn(move || spectrum::watch(&wanted, move |bars, live| frame(Spectrum { bars, live })));
        pump(cx, &feeds.system, sample_system);

        // The daemon threads own the callback. A parked thread and a strong
        // reference from the callback back to its watcher are unnecessary.
        let (changed, changes) = latest();
        deliver(cx, &feeds.guards, changes);
        let asking = Arc::downgrade(&watcher);
        let refresh = move || {
            if let Some(watcher) = asking.upgrade() {
                changed(watcher.detail());
            }
        };
        watcher.on_change(refresh.clone());
        // Catch changes between the initial read and registering the callback.
        refresh();

        pump(cx, &feeds.services, move |tx| sample_services(tx, watcher, asked));
        // A single subscription keeps already-open panels in sync, including
        // those with no other reason to listen to bar preferences.
        let layout = &feeds.settings.read(cx).value.layout;
        crate::theme::set_glass(layout.glass);
        crate::ease::set_reduced(layout.reduce_motion);
        cx.observe(&feeds.settings, |settings, cx| {
            let layout = &settings.read(cx).value.layout;
            let changed = crate::ease::set_reduced(layout.reduce_motion);
            if crate::theme::set_glass(layout.glass) || changed {
                cx.refresh_windows();
            }
        }).detach();
        pump(cx, &feeds.settings, watch_settings);
        // Nothing draws this: it says so once, the way the shell it replaced
        // did, and the settings show what there is to know.
        if serving {
            std::thread::spawn(watch_for_a_release);
        }
        // Each update contains the full history and popup state. A burst of
        // progress updates needs only one pending snapshot on the UI thread.
        let (publish, notifications) = latest();
        server.on_change(move |feed| publish(feed.clone()));
        deliver(cx, &feeds.notifs, notifications);

        feeds
    }
}

/// The readouts, once a second, and the volume the moment it moves.
fn sample_system(tx: UnboundedSender<system::Snapshot>) {
    let (moved, moves) = std::sync::mpsc::channel();
    std::thread::spawn(move || volume::watch(|levels| drop(moved.send(levels))));

    let mut sampler = system::Sampler::new();
    let mut levels = volume::Levels::default();
    let mut shown: Option<system::Snapshot> = None;
    let mut due = Instant::now() + TICK;
    loop {
        let snapshot = match moves.recv_timeout(due.saturating_duration_since(Instant::now())) {
            // Only the volume is new, and the rest stays as it was read: a
            // CPU percentage averaged over the moment since a volume key was
            // pressed is noise.
            Ok(now) => {
                levels = now;
                let Some(shown) = &shown else { continue };
                system::Snapshot {
                    volume: levels.volume.clone(),
                    microphone: levels.microphone.clone(),
                    ..shown.clone()
                }
            }
            Err(_) => {
                // A watcher that has gone lands here at once rather than on
                // time, and must not turn the tick into a spin.
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                due = Instant::now() + TICK;
                sampler.sample(&levels)
            }
        };
        // Nothing to draw differently, nothing to wake the bar for. At rest
        // this is most of the ticks.
        if shown.as_ref() == Some(&snapshot) {
            continue;
        }
        shown = Some(snapshot.clone());
        if tx.unbounded_send(snapshot).is_err() {
            return;
        }
    }
}

/// The slow feed: power profile, the two guards, feature modes, bluetooth.
fn sample_services(
    tx: UnboundedSender<services::Snapshot>,
    watcher: Arc<guards::Watcher>,
    asked: std::sync::mpsc::Receiver<()>,
) {
    let mut last = None;
    loop {
        let snapshot = services::read(watcher.read());
        if last.as_ref() != Some(&snapshot) {
            last = Some(snapshot.clone());
            if tx.unbounded_send(snapshot).is_err() {
                return;
            }
        }
        // A tick, or sooner if somebody changed one of these themselves. A
        // nudge that arrives while the answers are being read is not lost:
        // the channel holds it and the next wait returns at once.
        match asked.recv_timeout(SLOW_TICK) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Says once, when a release appears, that there is one. Only once for each:
/// a shell that mentioned it every three hours would be a nag.
fn watch_for_a_release() {
    let mut mentioned = String::new();
    loop {
        // Not at startup: the session has enough to do, and the checkout was
        // just as old a minute ago.
        std::thread::sleep(UPDATE_CHECK);
        let Ok(found) = cae_core::updates::check() else { continue };
        if found.behind == 0 || found.release == mentioned {
            continue;
        }
        mentioned = found.release.clone();
        let behind = found.behind;
        cae_core::tell::said(
            &format!("{} is out", found.release),
            &format!("{behind} change{} since this one. Settings, then Updates.", if behind == 1 { "" } else { "s" }),
            "upgrade",
        );
    }
}

/// Re-reads the settings when somebody changes them, so that turning the logo
/// off in Settings takes it off the bar without restarting anything.
fn watch_settings(tx: UnboundedSender<Settings>) {
    let mut last = logo::stamp();
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let now = logo::stamp();
        if now == last {
            continue;
        }
        last = now;
        if tx.unbounded_send(Settings::read()).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;

    #[test]
    fn one_snapshot_sets_every_part_of_the_bar() {
        let files = config::Snapshot {
            shell: serde_json::json!({
                "general": {"logo": "caelestia"},
                "bar": {"workspaces": {"shown": 7}, "visualiser": {"mode": "ribbon"}},
                "services": {"visualiserBars": 98}
            }),
            prefs: serde_json::json!({"barLogoShow": false, "barShowRam": false}),
        };
        let settings = Settings::from_files(&files);
        assert!(!settings.logo.show);
        assert_eq!(settings.workspaces.shown, 7);
        assert!(!settings.layout.stats.ram);
        assert_eq!(settings.layout.visualiser.mode, logo::VisualMode::Ribbon);
        assert_eq!(settings.layout.visualiser.density, 98);
    }

    #[test]
    fn an_unread_frame_is_replaced_without_queuing_another_wakeup() {
        let (send, mut values) = latest();
        for n in 0..10_000 {
            send(n);
        }
        assert_eq!(values.next().now_or_never(), Some(Some(9_999)));
        assert_eq!(values.next().now_or_never(), None);
        send(10_000);
        drop(send);
        assert_eq!(values.next().now_or_never(), Some(Some(10_000)));
        assert_eq!(values.next().now_or_never(), Some(None));
    }
}
