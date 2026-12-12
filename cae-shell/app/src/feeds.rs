//! What the desktop is doing, kept current.
//!
//! The backend is threads that block: on Hyprland's event socket, on a pipe
//! of audio, on D-Bus. Each is handed a callback and calls it when there is
//! something new. GPUI's state lives on one thread, so the callback only puts
//! the value on a channel, and a task on that thread moves it into the entity
//! the views are watching. Nothing is polled from the drawing side.

mod delivery;

use std::sync::Arc;
use std::time::Duration;

use cae_core::{battery, config, guards, hypr, idling, logo, media, notifs, services, spectrum, system, tray};
pub(crate) use delivery::ordered;
use delivery::{deliver, latest, pump};
use futures::Stream;
use gpui::{App, AppContext, Entity, Global};

/// The latest value of one thing the shell shows.
pub struct Feed<T> {
    pub value: T,
}

/// Derive each component's settings from one snapshot on the settings worker.
pub struct Settings {
    pub files: Arc<config::Snapshot>,
    pub logo: logo::Logo,
    pub workspaces: logo::BarConfig,
    pub layout: logo::Layout,
    pub notifications: logo::NotifsConfig,
    pub battery: battery::Settings,
    pub idle: idling::Settings,
    pub background: crate::background::Settings,
}

impl Settings {
    pub fn read() -> Settings {
        Self::from_files(config::Snapshot::read())
    }

    fn from_files(files: config::Snapshot) -> Settings {
        let (logo, workspaces, layout) = logo::bar_from(&files.shell, &files.prefs);
        let notifications = logo::notifs_config_from(&files.shell);
        Settings {
            logo, workspaces, layout, notifications,
            battery: battery::Settings::said_by(&files.shell),
            idle: idling::Settings::said_by(&files.shell),
            background: crate::background::Settings::from_files(&files),
            files: Arc::new(files),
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
    pub tray: Entity<Feed<Arc<[tray::Item]>>>,
    pub media: Entity<Feed<Option<media::NowPlaying>>>,
    pub spectrum: Entity<Feed<Spectrum>>,
    pub settings: Entity<Feed<Settings>>,
    pub settings_changed: Sooner,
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

/// How often the shell looks for a newer release of itself. Rarely: it is a
/// fetch over the network, and a release is a thing that happens on a good
/// day, not on a good minute.
const UPDATE_CHECK: Duration = Duration::from_secs(3 * 60 * 60);

/// Subscribe before taking the snapshot. Changes after the read then
/// reach the UI even if they arrive while the other feeds are starting.
fn notification_feed(server: &notifs::Notifs) -> (notifs::Feed, impl Stream<Item = notifs::Feed> + Unpin + use<>) {
    let (publish, notifications) = latest();
    server.on_change(move |feed| publish(feed.clone()));
    (server.feed(), notifications)
}

impl Feeds {
    /// Settings for panels that read their options only when opening.
    pub fn shell<'a>(&self, cx: &'a App) -> &'a serde_json::Value {
        &self.settings.read(cx).value.files.shell
    }

    /// `serving` is whether this process is the desktop's notification
    /// server and tray watcher. A shell run beside the real one, to look at
    /// it, must not be: there is one bus name for each, and one socket, and
    /// taking any of them would take it from the shell that is actually in
    /// use.
    pub fn start(cx: &mut App, serving: bool) -> Feeds {
        let watcher = Arc::new(guards::Watcher::start());
        let server = if serving { notifs::start() } else { notifs::Notifs::new() };
        let (initial_notifications, notifications) = notification_feed(&server);
        let (sooner, asked) = std::sync::mpsc::sync_channel(1);
        let (settings_changed, saved) = std::sync::mpsc::sync_channel(1);

        let (initial_desktop, desktop_changes) = hypr::subscribe();

        // The tray, media and service workers all deliver an initial snapshot.
        // Querying D-Bus here as well would hold up the first frame.
        // Stamp before reading so a change during startup is picked up by
        // the first poll, even if the worker has not started yet.
        let initial_stamp = logo::stamp();
        let feeds = Feeds {
            hypr: cx.new(|_| Feed { value: initial_desktop }),
            system: cx.new(|_| Feed { value: system::Snapshot::default() }),
            services: cx.new(|_| Feed { value: services::Snapshot::default() }),
            tray: cx.new(|_| Feed { value: Arc::default() }),
            media: cx.new(|_| Feed { value: None }),
            spectrum: cx.new(|_| Feed { value: Spectrum::default() }),
            settings: cx.new(|_| Feed { value: Settings::read() }),
            settings_changed: Sooner(settings_changed),
            notifs: cx.new(|_| Feed { value: initial_notifications }),
            server,
            serving,
            guards: cx.new(|_| Feed { value: watcher.detail() }),
            watcher: watcher.clone(),
            // Not until a bar has said it is in view: a shell starting under
            // a fullscreen game has no reason to start recording.
            spectrum_wanted: spectrum::Wanted::new(false),
            sooner: Sooner(sooner),
        };

        pump(cx, &feeds.hypr, move |send| {
            for state in desktop_changes {
                if !send(state) {
                    break;
                }
            }
        });
        // Each tray update replaces the entire list, including its icons.
        let (icons, snapshots) = latest();
        deliver(cx, &feeds.tray, snapshots);
        std::thread::spawn(move || tray::watch(serving, icons));
        pump(cx, &feeds.media, |send| media::watch(|now| {
            send(now);
        }));
        let wanted = feeds.spectrum_wanted.clone();
        let (frame, frames) = latest();
        deliver(cx, &feeds.spectrum, frames);
        std::thread::spawn(move || spectrum::watch(&wanted, move |bars, live| frame(Spectrum { bars, live })));
        pump(cx, &feeds.system, |send| system::watch(|sample| send(sample.clone())));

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

        pump(cx, &feeds.services, move |send| {
            services::watch(&watcher, Some(asked), |state| send(state.clone()));
        });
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
        pump(cx, &feeds.settings, move |send| watch_settings(send, initial_stamp, saved));
        // Nothing draws this: it says so once, the way the shell it replaced
        // did, and the settings show what there is to know.
        if serving {
            std::thread::spawn(watch_for_a_release);
        }
        // Each update contains the full history and popup state. A burst of
        // progress updates needs only one pending snapshot on the UI thread.
        deliver(cx, &feeds.notifs, notifications);

        feeds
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
        let Ok(found) = cae_core::updates::summary() else { continue };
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

/// One publisher for both local and external edits. A delayed save
/// acknowledgement can only wake this reader, never replay older settings.
fn watch_settings(
    send: &mut dyn FnMut(Settings) -> bool,
    mut last: logo::Stamp,
    saved: std::sync::mpsc::Receiver<()>,
) {
    use std::sync::mpsc::RecvTimeoutError;
    loop {
        // A rejected write leaves the stamp unchanged. The editor still
        // needs the saved value to undo its optimistic update.
        let reconcile = match saved.recv_timeout(Duration::from_secs(2)) {
            Ok(()) => true,
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let now = logo::stamp();
        if !reconcile && now == last {
            continue;
        }
        let settings = Settings::read();
        // Even a wallpaper lookup may block. Leave the stamp pending
        // if the files changed during the read.
        if now != logo::stamp() {
            continue;
        }
        last = now;
        if !send(settings) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{FutureExt, StreamExt};

    #[test]
    fn the_desktop_uses_one_settings_snapshot() {
        let files = config::Snapshot {
            shell: serde_json::json!({
                "general": {
                    "logo": "caelestia",
                    "battery": {"criticalLevel": 7, "warnLevels": []},
                    "idle": {"timeouts": [], "lockBeforeSleep": false}
                },
                "background": {"enabled": false},
                "bar": {"workspaces": {"shown": 7}, "visualiser": {"mode": "ribbon"}},
                "services": {"visualiserBars": 98},
                "notifs": {"expire": false}
            }),
            prefs: serde_json::json!({"barLogoShow": false, "barShowRam": false}),
        };
        let settings = Settings::from_files(files);
        assert_eq!(settings.battery.critical, 7);
        assert!(settings.battery.levels.is_empty());
        assert!(!settings.idle.lock_before_sleep);
        assert!(settings.idle.timeouts.is_empty());
        assert!(!settings.logo.show);
        assert!(!settings.notifications.expire);
        assert_eq!(settings.workspaces.shown, 7);
        assert!(!settings.layout.stats.ram);
        assert_eq!(settings.layout.visualiser.mode, logo::VisualMode::Ribbon);
        assert_eq!(settings.layout.visualiser.density, 98);
    }

    #[test]
    fn changes_during_feed_startup_are_waiting_for_the_first_poll() {
        let server = notifs::Notifs::new();
        server.set_centre("first");
        let (initial, mut changes) = notification_feed(&server);
        server.set_centre("second");
        assert_eq!(initial.centre, "first");
        assert_eq!(changes.next().now_or_never().flatten().unwrap().centre, "second");
        assert!(changes.next().now_or_never().is_none());
    }

    #[test]
    fn stalled_tray_releases_superseded_icon_data() {
        let (publish, mut snapshots) = latest();
        let first = Arc::<[tray::Item]>::from([tray::Item { icon: "first".into(), ..Default::default() }]);
        let old = Arc::downgrade(&first);
        publish(first);
        let last = Arc::<[tray::Item]>::default();
        publish(last.clone());
        assert!(old.upgrade().is_none());
        let shown = snapshots.next().now_or_never().flatten().unwrap();
        assert!(Arc::ptr_eq(&shown, &last));
    }
}
