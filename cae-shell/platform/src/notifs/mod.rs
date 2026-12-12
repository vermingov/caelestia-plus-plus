//! Notification server, persistence, dismissal and expiry. The UI
//! subscribes to snapshots and sends actions back through `Notifs`.

mod bridge;
mod bus;
mod controls;
mod images;
mod store;

/// Where the bridge listens, for anything that wants to ask the server
/// something the way a keybind does.
pub use bridge::socket_path;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// How many are kept. The shell settled on this number after restoring a
/// thousand froze it for seconds on startup and every save rewrote hundreds
/// of kilobytes; nothing about moving the code changes that arithmetic.
const MAX_HISTORY: usize = 300;

/// Why a notification went away, as the spec numbers it. Senders watch this:
/// a mail client wants to know whether you dismissed its alert or it simply
/// timed out.
pub mod reason {
    pub const DISMISSED: u32 = 2;
    pub const CLOSED_BY_CALL: u32 = 3;
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    pub identifier: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Notification {
    pub id: u32,
    /// Milliseconds since the epoch. The front end does the "3m ago" wording,
    /// because that is a thing that changes while nothing else does.
    ///
    /// Read with `store::epoch_ms`, which also accepts the ISO-8601 string
    /// the QML server wrote — the history on disk was written by that server,
    /// and a bar that could not read it would throw away three hundred
    /// notifications the first time it started.
    #[serde(deserialize_with = "store::epoch_ms")]
    pub time: i64,
    pub app_name: String,
    /// A path or a data URI the webview can load; never a bare theme name,
    /// which it has no way to resolve.
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    /// The picture the notification carried, if it carried one — album art,
    /// a contact photo, a screenshot.
    pub image: String,
    /// 0 low, 1 normal, 2 critical.
    pub urgency: u8,
    /// The sender wants it to survive being acted on.
    pub resident: bool,
    /// The sender does not want it kept in the history at all.
    pub transient: bool,
    pub has_action_icons: bool,
    /// What the sender asked for, in milliseconds: -1 means "you decide",
    /// 0 means "never expire".
    pub expire_timeout: i32,
    pub actions: Vec<Action>,
    /// 0–100 from the `value` hint: a download, a copy, a volume change. Drawn
    /// as a ring around the icon.
    pub progress: Option<i32>,
    /// Whether it is on screen as a toast right now. False for everything
    /// restored from disk, and for anything that arrived while do not disturb
    /// was on.
    pub popup: bool,
}

impl Notification {
    fn can_expire(&self) -> bool {
        self.popup && self.urgency < 2 && self.expire_timeout != 0
    }
}

/// What the front end is given: the list, and the two switches that change
/// how the list behaves.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Feed {
    /// Readers share one immutable snapshot. Replacing a progress notification
    /// leaves the other entries, including their images and actions, in place.
    pub list: Arc<[Arc<Notification>]>,
    pub dnd: bool,
    /// The output the notification centre is open on; empty while it is shut.
    /// One of them at most: it follows the person, not the desktop.
    pub centre: String,
    /// How many have arrived since the centre was last open.
    pub unseen: usize,
}

/// What a bar needs for its bell, and no more.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// What the bell's badge says. Not the length of the history: that is
    /// three hundred on a machine that never clears it, and a badge that
    /// always says "99+" is a badge that says nothing.
    pub unseen: usize,
    pub dnd: bool,
    pub centre: String,
}

impl Summary {
    pub fn of(feed: &Feed) -> Summary {
        Summary { unseen: feed.unseen, dnd: feed.dnd, centre: feed.centre.clone() }
    }
}

/// Everything the server knows, behind one lock.
#[derive(Default)]
struct State {
    /// Newest first, which is the order both the toasts and the list want.
    list: Vec<Arc<Notification>>,
    images: Option<images::Retention>,
    dnd: bool,
    centre: String,
    /// Arrived since the centre was last open. Everything restored from disk
    /// counts as seen: it was there before this session began.
    unseen: HashSet<u32>,
    /// The last id handed out. The spec wants them non-zero and unique for
    /// the life of the server.
    last_id: u32,
    /// One deadline per timed popup. Replacing a progress notification
    /// overwrites its deadline, even when the previous one was hours away.
    clocks: HashMap<u32, Instant>,
    /// Native views holding each popup. Zero means the last view just
    /// released it and the timer worker needs to restart its interval.
    held: HashMap<u32, usize>,
}

fn hide_popup(notif: &mut Arc<Notification>, images: &mut Option<images::Retention>) {
    Arc::make_mut(notif).popup = false;
    // make_mut may have detached the weak reader of the previous snapshot.
    if let Some(images) = images {
        images.watch(notif);
    }
}

impl State {
    fn feed(&self) -> Feed {
        Feed {
            list: Arc::from(self.list.as_slice()),
            dnd: self.dnd,
            centre: self.centre.clone(),
            unseen: self.unseen.len(),
        }
    }
}

type Listener = Box<dyn Fn(&Feed) + Send + 'static>;

#[derive(Default)]
struct Delivery {
    listeners: Vec<Listener>,
    history: store::HistoryCache,
}

/// The server, as everything outside this module holds it.
#[derive(Clone)]
pub struct Notifs {
    inner: Arc<Shared>,
}

/// Owned by a hovered native toast until the pointer or the toast leaves.
pub struct PopupHold {
    server: Notifs,
    id: u32,
}

impl Drop for PopupHold {
    fn drop(&mut self) {
        let Ok(mut state) = self.server.inner.state.lock() else { return };
        let Some(count) = state.held.get_mut(&self.id) else { return };
        *count -= 1;
        if *count != 0 {
            return;
        }
        let Some(n) = state.list.iter().find(|n| n.id == self.id && n.can_expire()) else {
            state.held.remove(&self.id);
            return;
        };
        // A sender-specified timeout needs no settings or compositor query.
        // Leave only policy-dependent releases for the worker to resolve.
        if n.expire_timeout > 0 {
            let due = Instant::now() + Duration::from_millis(n.expire_timeout as u64);
            state.held.remove(&self.id);
            state.clocks.insert(self.id, due);
        }
        drop(state);
        self.server.wake_timer();
    }
}

struct Shared {
    state: Mutex<State>,
    store: store::Store,
    delivery: Mutex<Delivery>,
    /// The connection owns the bus interface, which holds a Notifs itself.
    bus: Mutex<Weak<zbus::blocking::Connection>>,
    /// Wakes the single timer when a new deadline might come first.
    timer: OnceLock<mpsc::SyncSender<()>>,
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or_default()
}

/// Sample fullscreen before taking the state lock, and only when it can
/// change whether a popup appears or how long it stays.
struct Moment {
    fullscreen: bool,
    config: crate::logo::NotifsConfig,
}

impl Moment {
    fn needs_fullscreen(notif: &Notification, config: &crate::logo::NotifsConfig) -> bool {
        !config.fullscreen || (notif.urgency < 2 && notif.expire_timeout < 0
            && config.default_expire_timeout != config.fullscreen_expire_timeout)
    }

    fn now(arriving: Option<&Notification>) -> Moment {
        let config = crate::logo::notifs_config();
        // On pointer release the notification is only available under the lock.
        let check = arriving.is_none_or(|n| Self::needs_fullscreen(n, &config));
        Moment { fullscreen: check && crate::hypr::fullscreen_focused(), config }
    }

    /// How long a toast stays on screen, or None if it should stay until it
    /// is dealt with.
    ///
    /// `expire_timeout` is the sender's wish in milliseconds: 0 means never,
    /// -1 means the server decides. A critical notification overrides both —
    /// the spec is explicit that those are not to be taken away on a timer.
    fn lifetime(&self, notif: &Notification) -> Option<Duration> {
        if !notif.can_expire() {
            return None;
        }
        let ms = match notif.expire_timeout {
            timeout if timeout > 0 => timeout as u64,
            _ if self.fullscreen => self.config.fullscreen_expire_timeout,
            _ => self.config.default_expire_timeout,
        };
        Some(Duration::from_millis(ms))
    }
}

impl Default for Notifs {
    fn default() -> Self {
        Self::new()
    }
}

impl Notifs {
    pub fn new() -> Notifs {
        Notifs::with_store(store::Store::xdg())
    }

    fn with_store(store: store::Store) -> Notifs {
        let stored = store.load().unwrap_or_default();
        Self::from_history(store, stored)
    }

    fn from_history(store: store::Store, stored: Vec<Notification>) -> Notifs {
        let state = State {
            // Ids restored from disk must not be handed out again to a live
            // notification, or closing the new one would close the old.
            last_id: stored.iter().map(|n| n.id).max().unwrap_or(0),
            dnd: store.load_dnd(),
            list: stored.into_iter().map(Arc::new).collect(),
            ..State::default()
        };
        Notifs {
            inner: Arc::new(Shared {
                state: Mutex::new(state),
                store,
                delivery: Mutex::default(),
                bus: Mutex::default(),
                timer: OnceLock::new(),
            }),
        }
    }

    /// Adds somewhere for change notifications to go.
    pub fn on_change(&self, listener: impl Fn(&Feed) + Send + 'static) {
        if let Ok(mut delivery) = self.inner.delivery.lock() {
            delivery.listeners.push(Box::new(listener));
        }
    }

    pub fn feed(&self) -> Feed {
        self.inner.state.lock().map(|state| state.feed()).unwrap_or_default()
    }

    /// Runs one change against the state and tells everybody about it.
    ///
    /// Serialize updates through delivery. A short timeout could otherwise
    /// arrive at the listeners before its own notification, or race it for
    /// the store's temporary file. Readers can still see the current state
    /// while the feed is being saved and sent.
    fn update(&self, change: impl FnOnce(&mut State) -> bool) {
        self.apply(true, change);
    }

    /// The centre and DND flags live outside the history. Switching them
    /// only needs a history write if a popup was actually dismissed.
    fn apply(&self, edit_history: bool, change: impl FnOnce(&mut State) -> bool) {
        let delivery = self.inner.delivery.lock();
        let (feed, save, dnd_changed) = {
            let Ok(mut state) = self.inner.state.lock() else { return };
            let dnd = state.dnd;
            let save = edit_history || state.list.iter().any(|n| n.popup);
            if !change(&mut state) {
                return;
            }
            (state.feed(), save, state.dnd != dnd)
        };
        // Persist in the same order as the state changes, outside its lock.
        if dnd_changed {
            self.inner.store.save_dnd(feed.dnd);
        }
        if let Ok(mut delivery) = delivery {
            if save {
                delivery.history.save(&self.inner.store, &feed.list);
            }
            for listener in &delivery.listeners {
                listener(&feed);
            }
        } else if save {
            store::HistoryCache::default().save(&self.inner.store, &feed.list);
        }
    }

    /// Takes one notification from the bus into the history.
    fn accept(&self, notif: Notification, replaces: u32) -> u32 {
        let moment = Moment::now(Some(&notif));
        self.accept_at(notif, replaces, &moment)
    }

    fn accept_at(&self, mut notif: Notification, replaces: u32, moment: &Moment) -> u32 {
        let mut id = 0;
        let mut wake = false;

        self.update(|state| {
            // Retire old transients and any replaced entry together. Progress
            // updates keep their id, including when the old entry was transient.
            let mut replaced = false;
            state.list.retain(|n| {
                if replaces != 0 && n.id == replaces {
                    replaced = true;
                    return false;
                }
                if n.transient {
                    state.unseen.remove(&n.id);
                    state.clocks.remove(&n.id);
                    return false;
                }
                true
            });
            id = if replaced {
                replaces
            } else {
                // Restored history can already contain the ids after wrap.
                loop {
                    state.last_id = state.last_id.wrapping_add(1).max(1);
                    if !state.list.iter().any(|n| n.id == state.last_id) {
                        break state.last_id;
                    }
                }
            };
            notif.id = id;
            notif.popup = !state.dnd
                && state.centre.is_empty()
                && (moment.config.fullscreen || !moment.fullscreen);
            // Replacing one that is already there is not a new arrival, and
            // nothing is unseen while the list is open in front of somebody.
            if replaces != id && state.centre.is_empty() {
                state.unseen.insert(id);
            }

            if state.list.len() == MAX_HISTORY && let Some(oldest) = state.list.pop() {
                state.unseen.remove(&oldest.id);
                state.clocks.remove(&oldest.id);
            }
            // Install the new deadline with the popup. Starting it after
            // notifying listeners could undo a hold or a replacement.
            if !state.held.contains_key(&id) && let Some(after) = moment.lifetime(&notif) {
                let due = Instant::now() + after;
                // The worker already wakes by the old deadline and rechecks
                // the map. Only a new or earlier deadline can need it sooner.
                wake = state.clocks.insert(id, due).is_none_or(|old| due < old);
            } else if replaced {
                state.clocks.remove(&id);
            }
            let notif = Arc::new(notif);
            if let Some(images) = &mut state.images {
                images.watch(&notif);
            }
            state.list.insert(0, notif);
            true
        });

        if wake {
            self.wake_timer();
        }
        id
    }

    // Called with exclusive access to image intake. The persisted history
    // can still point at an earlier image if a save failed.
    fn reclaim_images(&self, now: Instant) {
        let ready = self.inner.state.lock().is_ok_and(|mut state| {
            state.images.as_mut().is_some_and(images::Retention::take_due)
        });
        if !ready {
            return;
        }
        let Some(history) = self.inner.store.load() else { return };
        let gone = {
            let Ok(mut state) = self.inner.state.lock() else { return };
            let Some(images) = &mut state.images else { return };
            images.expired(&history, now)
        };
        for file in gone {
            if file.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    fn start_clock(&self, id: u32, moment: &Moment) {
        let Ok(mut state) = self.inner.state.lock() else { return };
        if state.held.contains_key(&id) {
            return;
        }
        let Some(after) = state.list.iter().find(|n| n.id == id).and_then(|n| moment.lifetime(n)) else {
            return;
        };
        state.clocks.insert(id, Instant::now() + after);
        drop(state);
        self.wake_timer();
    }

    /// The pointer can cross two copies of a toast in either event order.
    /// Keep a replacement with the same ID paused until every view lets go.
    pub fn hold_popup(&self, id: u32) -> Option<PopupHold> {
        let mut state = self.inner.state.lock().ok()?;
        if !state.list.iter().any(|n| n.id == id && n.popup) {
            return None;
        }
        *state.held.entry(id).or_default() += 1;
        state.clocks.remove(&id);
        Some(PopupHold { server: self.clone(), id })
    }

    fn resume_released(&self, moment: &Moment) {
        let Ok(mut state) = self.inner.state.lock() else { return };
        let State { held, list, clocks, .. } = &mut *state;
        held.retain(|id, count| {
            if *count != 0 {
                return true;
            }
            if let Some(after) = list.iter().find(|n| n.id == *id).and_then(|n| moment.lifetime(n)) {
                clocks.insert(*id, Instant::now() + after);
            }
            false
        });
    }

    fn wake_timer(&self) {
        // A single pending wakeup covers any number of changes. The worker
        // reads the current deadlines under the same lock as the list.
        let wake = self.inner.timer.get_or_init(|| {
            let (wake, changes) = mpsc::sync_channel(1);
            let server = Arc::downgrade(&self.inner);
            std::thread::spawn(move || Self::run_timer(server, changes));
            wake
        });
        let _ = wake.try_send(());
    }

    fn run_timer(server: Weak<Shared>, changes: mpsc::Receiver<()>) {
        while let Some(inner) = server.upgrade() {
            let Ok(state) = inner.state.lock() else { return };
            // Read the current fullscreen policy off the UI thread and
            // outside the state lock. Recheck holds after that read.
            if state.held.values().any(|count| *count == 0) {
                drop(state);
                Notifs { inner }.resume_released(&Moment::now(None));
                continue;
            }
            let next = state.clocks.values().min().copied();
            drop(state);
            let now = Instant::now();
            if next.is_some_and(|due| due <= now) {
                let dismiss = crate::logo::notifs_config().expire || crate::hypr::fullscreen_focused();
                Notifs { inner }.expire(now, dismiss);
                continue;
            }

            // Never keep the server alive while sleeping. Dropping its
            // last handle disconnects the channel and ends the worker.
            drop(inner);
            if let Some(deadline) = next {
                let _ = changes.recv_timeout(deadline.saturating_duration_since(Instant::now()));
            } else if changes.recv().is_err() {
                return;
            }
        }
    }

    /// Keep a toast under the pointer up until it is released.
    pub fn hold(&self, id: u32) {
        if let Ok(mut state) = self.inner.state.lock() {
            state.clocks.remove(&id);
        }
    }

    /// Starts it again from the top once the pointer has gone, which is what
    /// the shell's own did: a full interval, not whatever was left of one.
    pub fn release(&self, id: u32) {
        self.start_clock(id, &Moment::now(None));
    }

    /// Check the deadlines again under the lock. A toast may have been
    /// replaced or held while we were reading the fullscreen policy.
    fn expire(&self, now: Instant, dismiss: bool) {
        self.update(|state| {
            let mut changed = false;
            for notif in &mut state.list {
                if state.clocks.get(&notif.id).is_some_and(|&due| due <= now) {
                    state.clocks.remove(&notif.id);
                    if dismiss && notif.popup {
                        hide_popup(notif, &mut state.images);
                        changed = true;
                    }
                }
            }
            changed
        });
    }
}

/// Brings the server up: the bus name, and the socket the shell listens on.
///
/// Returns the handle immediately; the bus work happens on its own thread,
/// because taking the name can block on another daemon being asked to let go
/// of it.
pub fn start() -> Notifs {
    let store = store::Store::xdg();
    let history = store.restore();
    let notifs = Notifs::from_history(store, history);
    if let Some(dir) = images::cache_dir()
        && let Ok(mut state) = notifs.inner.state.lock()
    {
        let mut images = images::Retention::new(dir);
        for n in &state.list {
            images.watch(n);
        }
        state.images = Some(images);
    }
    bus::serve(notifs.clone());
    bridge::listen(notifs.clone());
    notifs
}

#[cfg(test)]
mod tests;
