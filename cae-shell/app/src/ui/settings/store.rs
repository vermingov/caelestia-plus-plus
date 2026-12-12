//! What the settings window shows, and how any of it is changed.
//!
//! Three places hold a setting: the two files the shells share, and the
//! compositor's config, which a helper edits. A row does not care which. It
//! names a `Source`, reads it here, and sets it here; this shows the new
//! value at once and sees it written in the background, in order.

use std::collections::HashSet;
use std::sync::mpsc;
use std::time::Duration;

use cae_core::{config, hyprmod, logo};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{AppContext, Context, SharedString, Task};
use serde_json::Value;

use crate::feeds::{self, Feeds};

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
    /// A file the bar reads was written, so the bar's settings are read again
    /// rather than left to notice a couple of seconds later.
    rereads_bar: bool,
}

struct Done {
    count: usize,
    failure: Option<String>,
    bar: Option<feeds::Settings>,
    saved: Option<config::Snapshot>,
}

/// How often the files are checked for somebody else's changes: the QML
/// shell has switches of its own that write the same keys.
const LOOK: Duration = Duration::from_secs(2);

pub struct Store {
    files: config::Snapshot,
    /// Nothing until the helper has answered, and nothing for good on a
    /// machine whose Hyprland config the helper does not know.
    knobs: Value,
    knobs_asked: bool,
    /// What went wrong with the last change, for the window to say.
    pub failure: Option<SharedString>,
    jobs: mpsc::Sender<Job>,
    waiting: usize,
    // Cancel polling when Settings closes, even if the files never change.
    _watch: Task<()>,
}

impl Store {
    pub fn new(feeds: &Feeds, cx: &mut Context<Self>) -> Store {
        let (jobs, queued) = mpsc::channel::<Job>();
        let (finished, mut done) = unbounded::<Done>();
        std::thread::spawn(move || work_through(queued, finished));

        let feeds = feeds.clone();
        cx.spawn(async move |store, cx| {
            let mut latest = None;
            while let Some(done) = done.next().await {
                if done.saved.is_some() {
                    latest = done.saved;
                }
                // Closing Settings releases the store. Still deliver the last
                // saved layout to the bar and drain any remaining writes.
                let _ = store.update(cx, |store: &mut Store, cx| {
                    store.waiting -= done.count;
                    if let Some(failure) = done.failure {
                        store.failure = Some(failure.into());
                        cx.notify();
                    }
                    // Reconcile failed saves and external edits only after
                    // the last pending job, even if it was a shortcut.
                    if store.waiting == 0 && let Some(files) = latest.take() && files != store.files {
                        store.files = files;
                        cx.notify();
                    }
                });
                if let Some(bar) = done.bar {
                    let _ = feeds.settings.update(cx, |feed, cx| {
                        if feed.value != bar {
                            feed.value = bar;
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();

        cx.spawn(async move |store, cx| {
            let knobs = cx.background_spawn(async { hyprmod::knobs() }).await;
            let _ = store.update(cx, |store, cx| {
                (store.knobs, store.knobs_asked) = (knobs, true);
                cx.notify();
            });
        })
        .detach();

        let watch = cx.spawn(async move |store, cx| {
            let mut seen = logo::stamp();
            loop {
                cx.background_executor().timer(LOOK).await;
                let now = logo::stamp();
                if now == seen {
                    continue;
                }
                let files = cx.background_spawn(async { config::Snapshot::read() }).await;
                let looked = store.update(cx, |store, cx| {
                    // Not while a change of our own is on its way to the
                    // file: what is on disk is older than what is shown.
                    if store.waiting != 0 {
                        return;
                    }
                    seen = now;
                    if store.files != files {
                        store.files = files;
                        cx.notify();
                    }
                });
                if looked.is_err() {
                    break;
                }
            }
        });

        Store {
            files: config::Snapshot::read(),
            knobs: Value::Null,
            knobs_asked: false,
            failure: None,
            jobs,
            waiting: 0,
            _watch: watch,
        }
    }

    /// Whether the compositor's knobs can be shown: the helper has answered
    /// and had something to say.
    pub fn knows_compositor(&self) -> Option<bool> {
        self.knobs_asked.then(|| self.knobs.as_object().is_some_and(|knobs| !knobs.is_empty()))
    }

    pub fn get(&self, source: Source) -> Option<&Value> {
        match source {
            Source::File(key) => self.files.get(key),
            Source::Knob(name) => self.knobs.get(name),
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
        self.failure = None;
        match source {
            Source::File(key) => {
                self.files.set(key, value.clone());
                self.queue(Some(format!("{:?} {}", key.file, key.path)), true, move || config::write(key, value));
            }
            Source::Knob(name) => {
                config::put(&mut self.knobs, name, value.clone());
                // The helper takes a bare word, not JSON: `kitty`, not `"kitty"`.
                let said = value.as_str().map_or_else(|| value.to_string(), str::to_string);
                self.queue(Some(format!("knob {name}")), false, move || hyprmod::set(name, &said));
            }
        }
        cx.notify();
    }

    /// The latest value wins for a monitor, GPU preference or compositor option.
    pub fn run(&mut self, key: impl Into<String>, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.queue(Some(key.into()), false, work);
    }

    pub fn action(&mut self, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.queue(None, false, work);
    }

    fn queue(&mut self, key: Option<String>, rereads_bar: bool, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.waiting += 1;
        if self.jobs.send(Job { key, work: Box::new(work), rereads_bar }).is_err() {
            self.waiting -= 1;
            self.failure = Some("The settings could not be saved: nothing is writing them any more".into());
        }
    }
}

/// The sender closes with the window. Keep processing everything it sent,
/// even if the UI has already stopped listening for acknowledgements.
fn work_through(queued: mpsc::Receiver<Job>, finished: UnboundedSender<Done>) {
    while let Ok(first) = queued.recv() {
        let mut batch = vec![first];
        batch.extend(queued.try_iter());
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
        let mut changed = false;
        for job in batch {
            changed |= job.rereads_bar;
            if let Err(message) = (job.work)() {
                failure = Some(message);
            }
        }
        let saved = (changed || failure.is_some()).then(config::Snapshot::read);
        let bar = saved.as_ref().filter(|_| changed).map(feeds::Settings::from_files);
        let _ = finished.unbounded_send(Done { count, failure, bar, saved });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;
    use std::sync::{Arc, Mutex};

    #[test]
    fn closing_settings_does_not_cancel_pending_batches() {
        let (send, queued) = mpsc::channel::<Job>();
        let (finished, done) = unbounded();
        drop(done);
        // Enqueue the next change during the first write. The worker must
        // finish both even if nobody is waiting to redraw the window.
        let (wrote, seen) = mpsc::channel();
        let later = send.clone();
        send.send(Job {
            key: None,
            rereads_bar: false,
            work: Box::new(move || {
                later.send(Job {
                    key: None,
                    rereads_bar: false,
                    work: Box::new(move || { wrote.send(()).unwrap(); Ok(()) }),
                }).unwrap();
                Ok(())
            }),
        }).unwrap();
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
        let mut add = |key: Option<&str>, n| {
            let written = written.clone();
            count += 1;
            send.send(Job {
                key: key.map(String::from),
                rereads_bar: key.is_some(),
                work: Box::new(move || {
                    written.lock().unwrap().push(n);
                    if n == 4 { Err("save failed".into()) } else { Ok(()) }
                }),
            }).unwrap();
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
        let result = done.next().now_or_never().unwrap().unwrap();
        assert_eq!(result.count, count);
        assert_eq!(result.failure.as_deref(), Some("save failed"));
        assert!(result.bar.is_some());
        assert!(done.next().now_or_never().unwrap().is_none());
    }
}
