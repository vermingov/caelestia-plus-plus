//! What the settings window shows, and how any of it is changed.
//!
//! Three places hold a setting: the two files the shells share, and the
//! compositor's config, which a helper edits. A row does not care which. It
//! names a `Source`, reads it here, and sets it here; this shows the new
//! value at once and sees it written in the background, in order.

use std::collections::HashSet;
use std::sync::mpsc;

use cae_core::{config, hyprmod};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{App, AppContext, Context, Entity, Global, SharedString, Subscription, WeakEntity, Window};
use serde_json::Value;

use crate::feeds::Feeds;

/// Where one setting is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    File(config::Key),
    /// One of the compositor's curated knobs, by the helper's name for it.
    Knob(&'static str),
}

pub const fn shell(path: &'static str) -> Source {
    Source::File(config::shell(path))
}

pub const fn prefs(path: &'static str) -> Source {
    Source::File(config::prefs(path))
}

pub const fn knob(name: &'static str) -> Source {
    Source::Knob(name)
}

/// One change waiting to be made outside this process.
struct Job {
    /// Jobs with the same key replace one another while they wait. A stepper
    /// pressed six times is six jobs, and only where it ended up matters.
    /// An action such as adding a shortcut has no replacement key.
    key: Option<String>,
    work: Box<dyn FnOnce() -> Result<(), String> + Send>,
    /// Which optimistic setting to reconcile. Other actions have no source.
    source: Option<Source>,
}

struct Done {
    count: usize,
    failure: Option<String>,
    rejected_knob: bool,
}

/// A reopened window can still find the writer of the preceding window.
/// The weak reference lets the worker stop after saving.
struct Current(WeakEntity<Store>);

impl Global for Current {}

/// Readers may reconcile with disk once the last queued action has finished,
/// including a failed action or a change that outlived its original window.
struct WritesFinished;

impl gpui::EventEmitter<WritesFinished> for Store {}

pub struct Store {
    files: config::Snapshot,
    /// Delay reading variables.lua until a page needs it. A missing helper
    /// answers with JSON null, so only a pending read has no value.
    knobs: Option<Value>,
    reading_knobs: bool,
    /// What went wrong with the last change, for the window to say.
    pub failure: Option<SharedString>,
    owner: WeakEntity<Store>,
    jobs: mpsc::Sender<(Entity<Store>, Job)>,
    waiting: usize,
    refresh_files: bool,
    _watch: Subscription,
}

impl Store {
    pub fn open(feeds: &Feeds, cx: &mut App) -> Entity<Self> {
        if let Some(store) = cx.try_global::<Current>().and_then(|current| current.0.upgrade()) {
            return store;
        }
        let store = cx.new(|cx| Store::new(feeds, cx));
        cx.set_global(Current(store.downgrade()));
        store
    }

    fn new(feeds: &Feeds, cx: &mut Context<Self>) -> Store {
        let (jobs, queued) = mpsc::channel();
        let (finished, mut done) = unbounded();
        std::thread::spawn(move || work_through(queued, finished));

        let settings_changed = feeds.settings_changed.clone();
        cx.spawn(async move |store, cx| {
            let mut reload_knobs = false;
            while let Some((_owner, done)) = done.next().await {
                reload_knobs |= done.rejected_knob;
                let _ = store.update(cx, |store: &mut Store, cx| {
                    store.waiting -= done.count;
                    if let Some(failure) = done.failure {
                        store.failure = Some(failure.into());
                        cx.notify();
                    }
                    // Reconcile failed saves and external edits only after
                    // the last pending job, even if it was a shortcut.
                    if store.waiting == 0 {
                        if std::mem::take(&mut store.refresh_files) {
                            settings_changed.ask();
                        }
                        if std::mem::take(&mut reload_knobs) {
                            // Return to the initial loading state. A newer
                            // edit must not race the read after a rejection.
                            store.knobs = None;
                            store.request_compositor(cx);
                            cx.notify();
                        }
                        cx.emit(WritesFinished);
                    }
                });
            }
        })
        .detach();

        let watch = cx.observe(&feeds.settings, |store: &mut Store, feed, cx| {
            // Preserve optimistic edits while an older read is in flight.
            // A change during an unrelated job must also reach this window.
            if store.waiting != 0 {
                store.refresh_files = true;
                return;
            }
            let files = &feed.read(cx).value.files;
            if store.files != **files {
                store.files.clone_from(files);
                cx.notify();
            }
        });

        Store {
            // A quick reopen may precede the previous window’s acknowledgement.
            files: config::Snapshot::read(),
            knobs: None,
            reading_knobs: false,
            failure: None,
            owner: cx.weak_entity(),
            jobs,
            waiting: 0,
            refresh_files: false,
            _watch: watch,
        }
    }

    /// Read initially and after a batch, never midway through a queued write.
    pub fn follow_saves<T: 'static>(
        store: &Entity<Self>,
        page: &mut T,
        window: &mut Window,
        cx: &mut Context<T>,
        read: fn(&mut T, &mut Window, &mut Context<T>),
    ) {
        let saved = cx.subscribe_in(store, window, move |page, _, _: &WritesFinished, window, cx| read(page, window, cx));
        cx.on_release(move |_, _| drop(saved)).detach();
        if store.read(cx).waiting == 0 {
            read(page, window, cx);
        }
    }

    pub fn request_compositor(&mut self, cx: &mut Context<Self>) {
        if self.reading_knobs || self.knobs.is_some() {
            return;
        }
        self.reading_knobs = true;
        cx.spawn(async move |store, cx| {
            let knobs = cx.background_spawn(async { hyprmod::knobs() }).await;
            let _ = store.update(cx, |store, cx| {
                store.reading_knobs = false;
                store.knobs = Some(knobs);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn knows_compositor(&self) -> Option<bool> {
        self.knobs.as_ref().map(|value| value.as_object().is_some_and(|knobs| !knobs.is_empty()))
    }

    pub fn get(&self, source: Source) -> Option<&Value> {
        match source {
            Source::File(key) => self.files.get(key),
            Source::Knob(name) => self.knobs.as_ref()?.get(name),
        }
    }

    pub fn flag(&self, source: Source, otherwise: bool) -> bool {
        self.get(source).and_then(Value::as_bool).unwrap_or(otherwise)
    }

    pub fn number(&self, source: Source, otherwise: f64) -> f64 {
        self.get(source).and_then(Value::as_f64).unwrap_or(otherwise)
    }

    pub fn text(&self, source: Source, otherwise: &str) -> String {
        self.get(source).and_then(Value::as_str).unwrap_or(otherwise).to_string()
    }

    /// A list of strings, as the file has it: a command and its arguments, a
    /// list of applications.
    pub fn words(&self, source: Source) -> Option<Vec<String>> {
        let list = self.get(source)?.as_array()?;
        Some(list.iter().filter_map(Value::as_str).map(str::to_string).collect())
    }

    /// The terminal the desktop uses, as a command: what the shell's config
    /// names, or what the compositor's keybind opens, or the one every
    /// machine with these dots has.
    pub fn terminal(&self) -> Vec<String> {
        let configured = self.words(shell("general.apps.terminal")).filter(|command| !command.is_empty());
        let bound = self.get(knob("terminal")).and_then(Value::as_str).filter(|name| !name.is_empty());
        configured.or_else(|| bound.map(|name| vec![name.to_string()])).unwrap_or_else(|| vec!["foot".to_string()])
    }

    pub fn set(&mut self, source: Source, value: Value, cx: &mut Context<Self>) {
        if self.get(source) == Some(&value) {
            return;
        }
        match source {
            Source::File(key) => {
                let saved = value.clone();
                if self.queue(Some(format!("{:?} {}", key.file, key.path)), Some(source), move || config::write(key, saved)) {
                    self.files.set(key, value);
                    self.refresh_files = true;
                }
            }
            Source::Knob(name) => {
                if self.knobs.is_none() {
                    return;
                }
                // The helper takes a bare word, not JSON: `kitty`, not `"kitty"`.
                let said = value.as_str().map_or_else(|| value.to_string(), str::to_string);
                if self.queue(Some(format!("knob {name}")), Some(source), move || hyprmod::set(name, &said))
                    && let Some(knobs) = self.knobs.as_mut()
                {
                    config::put(knobs, name, value);
                }
            }
        }
        cx.notify();
    }

    /// The latest value wins for a monitor, GPU preference or compositor option.
    pub fn run(&mut self, key: impl Into<String>, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.queue(Some(key.into()), None, work);
    }

    pub fn action(&mut self, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.queue(None, None, work);
    }

    fn queue(&mut self, key: Option<String>, source: Option<Source>, work: impl FnOnce() -> Result<(), String> + Send + 'static) -> bool {
        let Some(owner) = self.owner.upgrade() else { return false };
        let job = Job { key, work: Box::new(work), source };
        if self.jobs.send((owner, job)).is_err() {
            self.failure = Some("The settings could not be saved: nothing is writing them any more".into());
            return false;
        }
        self.failure = None;
        self.waiting += 1;
        true
    }
}

/// Each batch keeps its store alive through acknowledgement. A quick
/// reopen sees the current values and adds writes to the same queue.
fn work_through<T>(queued: mpsc::Receiver<(T, Job)>, finished: UnboundedSender<(T, Done)>) {
    while let Ok((owner, first)) = queued.recv() {
        let mut batch = vec![first];
        batch.extend(queued.try_iter().map(|(_, job)| job));
        let count = batch.len();
        if count > 1 {
            // Walk backwards so each value is kept at its last position.
            // An action can depend on all preceding values.
            let mut seen = HashSet::new();
            batch.reverse();
            batch.retain_mut(|job| match job.key.take() {
                Some(key) => seen.insert(key),
                None => {
                    seen.clear();
                    true
                }
            });
            batch.reverse();
        }

        let mut failure = None;
        let mut rejected_knob = false;
        for job in batch {
            if let Err(message) = (job.work)() {
                rejected_knob |= matches!(job.source, Some(Source::Knob(_)));
                failure = Some(message);
            }
        }
        let _ = finished.unbounded_send((owner, Done { count, failure, rejected_knob }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;
    use std::sync::{Arc, Mutex};

    #[test]
    fn reopening_reuses_the_queue_until_the_last_write_is_acknowledged() {
        struct Owner(mpsc::Sender<(Arc<Owner>, Job)>);
        let (send, queued) = mpsc::channel();
        let (finished, mut done) = unbounded();
        let window = Arc::new(Owner(send));
        let current = Arc::downgrade(&window);
        let (entered, busy) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let (writes, written) = mpsc::channel();
        let worker = std::thread::spawn(move || work_through(queued, finished));
        let first = writes.clone();
        window.0.send((window.clone(), Job {
            key: Some("height".into()), source: None,
            work: Box::new(move || {
                entered.send(()).unwrap();
                wait.recv().unwrap();
                first.send(6).unwrap();
                Ok(())
            }),
        })).unwrap();
        busy.recv().unwrap();
        drop(window);
        let reopened = current.upgrade().expect("pending save lost its owner");
        reopened.0.send((reopened.clone(), Job {
            key: Some("height".into()), source: None,
            work: Box::new(move || { writes.send(8).unwrap(); Ok(()) }),
        })).unwrap();
        drop(reopened);
        release.send(()).unwrap();
        for value in [6, 8] {
            let reply = futures::executor::block_on(done.next()).unwrap();
            assert_eq!(written.try_recv().unwrap(), value);
            assert!(current.upgrade().is_some());
            drop(reply);
        }
        assert!(current.upgrade().is_none());
        worker.join().unwrap();
    }

    #[test]
    fn only_a_rejected_knob_needs_a_fresh_compositor_read() {
        for (first, last, reload) in [(false, true, false), (true, false, true), (true, true, false)] {
            let (send, queued) = mpsc::channel();
            let (finished, mut done) = unbounded();
            for succeeds in [first, last] {
                send.send(((), Job {
                    key: Some("knob blurSize".into()),
                    source: Some(knob("blurSize")),
                    work: Box::new(move || if succeeds { Ok(()) } else { Err("rejected".into()) }),
                })).unwrap();
            }
            drop(send);
            work_through(queued, finished);
            let (_, result) = done.next().now_or_never().unwrap().unwrap();
            assert_eq!(result.rejected_knob, reload);
            assert_eq!(result.count, 2);
            assert_eq!(result.failure.is_some(), reload);
        }
    }

    #[test]
    fn closing_settings_does_not_cancel_pending_batches() {
        let (send, queued) = mpsc::channel::<((), Job)>();
        let (finished, done) = unbounded();
        drop(done);
        // Enqueue the next change during the first write. The worker must
        // finish both even if nobody is waiting to redraw the window.
        let (wrote, seen) = mpsc::channel();
        let later = send.clone();
        send.send(((), Job {
            key: None,
            source: None,
            work: Box::new(move || {
                later.send(((), Job {
                    key: None,
                    source: None,
                    work: Box::new(move || { wrote.send(()).unwrap(); Ok(()) }),
                })).unwrap();
                Ok(())
            }),
        })).unwrap();
        drop(send);
        work_through(queued, finished);
        assert!(seen.try_recv().is_ok());
    }

    #[test]
    fn a_burst_keeps_the_final_values_and_every_shortcut_in_order() {
        let (send, queued) = mpsc::channel();
        let (finished, mut done) = unbounded();
        let written = Arc::new(Mutex::new(Vec::new()));
        let mut count = 0;
        let mut add = |key: Option<&'static str>, n| {
            let written = written.clone();
            count += 1;
            send.send(((), Job {
                key: key.map(String::from),
                source: key.map(shell),
                work: Box::new(move || {
                    written.lock().unwrap().push(n);
                    if n == 4 { Err("save failed".into()) } else { Ok(()) }
                }),
            })).unwrap();
        };
        add(Some("height"), 1);
        add(Some("colour"), 2);
        add(Some("height"), 3);
        add(None, 4);
        add(None, 5);
        for n in 6..=1000 {
            add(Some("height"), n);
        }
        drop(send);
        work_through(queued, finished);
        assert_eq!(*written.lock().unwrap(), [2, 3, 4, 5, 1000]);
        let (_, result) = done.next().now_or_never().unwrap().unwrap();
        assert_eq!(result.count, count);
        assert_eq!(result.failure.as_deref(), Some("save failed"));
        assert!(!result.rejected_knob);
        assert!(done.next().now_or_never().unwrap().is_none());
    }
}
