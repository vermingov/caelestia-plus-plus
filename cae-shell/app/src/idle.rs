//! Noticing that nobody is there.
//!
//! The compositor knows how long it has been since anybody touched anything,
//! and says so through `ext_idle_notify_v1` — which GPUI does not speak, so
//! this is a connection of its own on a thread of its own, as the background
//! and the inhibitor are. What is done about it is not decided here: the
//! thread says only that a timeout has passed, or that somebody is back.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cae_core::{idling, logind};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::channel::oneshot;
use gpui::{App, AppContext, AsyncApp, Context, Entity};
use wayland_client::globals::{BindError, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::{ext_idle_notification_v1, ext_idle_notifier_v1};

use crate::feeds::Feeds;
use crate::ours;

/// One length of quiet worth being told about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct After {
    pub quiet: Duration,
    /// Version 1 of the protocol cannot distinguish these modes, so its
    /// notifications carry None and match either setting at this duration.
    pub respect_inhibitors: Option<bool>,
}

/// What the compositor said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    Quiet(After),
    Back(After),
}

impl Moment {
    /// A retained notification keeps counting while other rules come and go.
    /// Its old position may now name a different action, or none at all.
    fn action(self, watching: &[(usize, After)], timeouts: &[idling::Timeout]) -> Option<idling::Do> {
        let (after, going) = match self {
            Moment::Quiet(after) => (after, true),
            Moment::Back(after) => (after, false),
        };
        let (which, _) = watching.iter().find(|(_, active)| {
            after.quiet == active.quiet && (after.respect_inhibitors.is_none() || after.respect_inhibitors == active.respect_inhibitors)
        })?;
        let timeout = timeouts.get(*which)?;
        if going { timeout.idle.clone() } else { timeout.back.clone() }
    }
}

struct Told {
    watching: Vec<After>,
    stop: bool,
}

// Missing notifier support is permanent for this compositor. All other
// worker exits close the per-attempt channel and can be retried.
type Notice = Result<Moment, BindError>;

/// The compositor is watched for as long as this is kept.
struct Watch {
    told: Arc<Mutex<Told>>,
    wake: UnixStream,
}

impl Watch {
    /// Starts watching, and says what happens down `moments`.
    fn start(watching: Vec<After>, moments: UnboundedSender<Notice>) -> std::io::Result<Watch> {
        let (wake, woken) = UnixStream::pair()?;
        // The shared state holds the latest request. A full socket already
        // has a wakeup pending and must never block the UI during reconnect.
        wake.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        let told = Arc::new(Mutex::new(Told { watching, stop: false }));
        let heard = told.clone();
        std::thread::Builder::new().name("idle".to_string()).spawn(move || {
            if let Err(error) = run(&heard, woken, &moments) {
                eprintln!("cae: nothing is watching for idleness any more: {error}");
            }
        })?;
        Ok(Watch { told, wake })
    }

    /// Watches these lengths instead, which is how a rule that says not to
    /// count just now is applied: the length is simply not watched.
    fn watch(&self, watching: Vec<After>) {
        self.tell(|told| told.watching = watching);
    }

    fn tell(&self, change: impl FnOnce(&mut Told)) {
        change(&mut self.told.lock().unwrap_or_else(PoisonError::into_inner));
        let _ = (&self.wake).write(&[0]);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.tell(|told| told.stop = true);
    }
}

/// What the thread keeps: the notifications it has asked for, and what it
/// asked for them about.
#[derive(Default)]
struct Watching {
    asked: Vec<(After, ext_idle_notification_v1::ExtIdleNotificationV1)>,
    /// Filled as events arrive, and emptied by the loop below: a dispatch
    /// may not touch the channel the loop owns.
    heard: Vec<Moment>,
}

impl Watching {
    /// Asks for one notification per length, and lets go of the ones that are
    /// no longer wanted. A length that is already watched is left alone, so
    /// that a rule changing elsewhere does not restart its clock.
    fn follow(&mut self, wanted: &[After], notifier: &ext_idle_notifier_v1::ExtIdleNotifierV1, seat: &wl_seat::WlSeat, queue: &QueueHandle<Watching>) {
        self.asked.retain(|(after, notification)| {
            let stays = wanted.contains(after);
            if !stays {
                notification.destroy();
            }
            stays
        });
        for after in wanted {
            if self.asked.iter().any(|(known, _)| known == after) {
                continue;
            }
            let quiet = after.quiet.as_millis().min(u128::from(u32::MAX)) as u32;
            let notification = if after.respect_inhibitors == Some(false) {
                notifier.get_input_idle_notification(quiet, seat, queue, *after)
            } else {
                notifier.get_idle_notification(quiet, seat, queue, *after)
            };
            self.asked.push((*after, notification));
        }
    }
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, After> for Watching {
    fn event(
        watching: &mut Self,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        after: &After,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        watching.heard.push(match event {
            ext_idle_notification_v1::Event::Idled => Moment::Quiet(*after),
            ext_idle_notification_v1::Event::Resumed => Moment::Back(*after),
            _ => return,
        });
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Watching {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(Watching: ext_idle_notifier_v1::ExtIdleNotifierV1);
delegate_noop!(Watching: ignore wl_seat::WlSeat);

fn run(told: &Mutex<Told>, mut woken: UnixStream, moments: &UnboundedSender<Notice>) -> Result<(), String> {
    let connection = Connection::connect_to_env().map_err(|error| error.to_string())?;
    let (globals, mut events) = registry_queue_init::<Watching>(&connection).map_err(|error| error.to_string())?;
    let queue = events.handle();
    // Version 2 is what has the notification that ignores inhibitors; the
    // lengths that would have used it make do with one that does not.
    let notifier: ext_idle_notifier_v1::ExtIdleNotifierV1 = match globals.bind(&queue, 1..=2, ()) {
        Ok(notifier) => notifier,
        Err(error) => {
            let _ = moments.unbounded_send(Err(error));
            return Ok(());
        }
    };
    // A seat can appear later, even when the protocol is already available.
    let seat: wl_seat::WlSeat = globals.bind(&queue, 1..=9, ()).map_err(|error| format!("cannot bind seat: {error}"))?;
    let ignores_inhibitors = notifier.version() >= 2;

    let mut watching = Watching::default();
    let mut wanted = Vec::new();
    loop {
        events.dispatch_pending(&mut watching).map_err(|error| error.to_string())?;
        for moment in watching.heard.drain(..) {
            if moments.unbounded_send(Ok(moment)).is_err() {
                return Ok(());
            }
        }
        {
            let told = told.lock().unwrap_or_else(PoisonError::into_inner);
            if told.stop {
                return Ok(());
            }
            wanted.clone_from(&told.watching);
        }
        if !ignores_inhibitors {
            for after in &mut wanted {
                after.respect_inhibitors = None;
            }
        }
        watching.follow(&wanted, &notifier, &seat, &queue);
        wait(&connection, &events, &mut woken)?;
    }
}

/// Sleeps until the compositor says something or somebody writes to `woken`.
fn wait(connection: &Connection, events: &wayland_client::EventQueue<Watching>, woken: &mut UnixStream) -> Result<(), String> {
    connection.flush().map_err(|error| error.to_string())?;
    let Some(reading) = events.prepare_read() else { return Ok(()) };

    let listen = |fd: i32| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let mut heard = [listen(reading.connection_fd().as_raw_fd()), listen(woken.as_raw_fd())];
    // SAFETY: two descriptors that are open for as long as the call.
    let ready = unsafe { libc::poll(heard.as_mut_ptr(), heard.len() as libc::nfds_t, -1) };
    if ready < 0 {
        let error = std::io::Error::last_os_error();
        return if error.kind() == std::io::ErrorKind::Interrupted { Ok(()) } else { Err(error.to_string()) };
    }

    let [compositor, waker] = heard.map(|fd| fd.revents);
    if compositor & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
        return Err("the compositor has gone".to_string());
    }
    if compositor & libc::POLLIN != 0 {
        reading.read().map_err(|error| error.to_string())?;
    }
    if waker != 0 {
        let mut written = [0; 64];
        while woken.read(&mut written).is_ok_and(|read| read == written.len()) {}
    }
    Ok(())
}

/// What Quickshell is asked about before any of this is acted on: two
/// shells watching the same quiet would lock the machine twice.
const PIECE: &str = "idle";

/// What the login manager says, which is the same three things the idle
/// timeouts ask for: lock, unlock, and lock before the machine sleeps.
fn listen_to_logind(cx: &mut App, feeds: &Feeds) {
    let (told, heard) = unbounded();
    std::thread::Builder::new()
        .name("logind".to_string())
        .spawn(move || logind::watch(|said| drop(told.unbounded_send(said))))
        .ok();

    let feeds = feeds.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut heard = heard;
        while let Some(said) = heard.next().await {
            let feeds = feeds.clone();
            cx.update(|cx| match said {
                logind::Said::Lock => crate::ui::lock::lock(cx, &feeds),
                logind::Said::Unlock => crate::ui::lock::unlock(cx),
                logind::Said::Sleeping if idling::Settings::read().lock_before_sleep => {
                    crate::ui::lock::lock(cx, &feeds);
                }
                logind::Said::Sleeping => {}
            });
        }
    })
    .detach();
}

/// Watches for quiet and does what the settings say about it, for the life
/// of the shell.
///
/// The lengths that are watched are only the ones that count just now: one
/// that is not to run while something is playing is simply not asked for,
/// which is also how its clock is reset when the music stops.
pub fn keep(cx: &mut App, feeds: &Feeds) {
    // A preview can be the only shell answering without owning the session.
    if !feeds.serving {
        return;
    }
    listen_to_logind(cx, feeds);
    let feeds = feeds.clone();
    ours::once_ours(PIECE, cx, move |cx| supervise(cx, feeds));
}

const FIRST_RETRY: Duration = Duration::from_secs(5);

fn supervise(cx: &mut App, feeds: Feeds) {
    let policy: Entity<Policy> = cx.new(|cx| {
        cx.observe(&feeds.settings, |policy: &mut Policy, _, cx| policy.follow(cx)).detach();
        cx.observe(&feeds.media, |policy: &mut Policy, _, cx| policy.follow(cx)).detach();
        cx.observe(&feeds.system, |policy: &mut Policy, _, cx| policy.follow(cx)).detach();
        Policy { feeds, worker: Worker::Stopped, watching: Vec::new() }
    });
    policy.update(cx, |policy, cx| policy.follow(cx));
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut retry = FIRST_RETRY;
        loop {
            let (moments, heard) = unbounded();
            let paused = policy.update(cx, |policy, _| policy.worker.start(&policy.watching, moments));
            if let Some(resume) = paused {
                if resume.await.is_err() {
                    return;
                }
                retry = FIRST_RETRY;
                continue;
            }

            // Only this attempt owns a sender. A failed spawn, a failed
            // connection and a later disconnect all close the same stream.
            let result = receive(heard, retry, |moment| policy.update(cx, |policy, cx| policy.happened(moment, cx))).await;
            let lost = policy.update(cx, |policy, _| policy.worker.disconnected());
            match result {
                Err(error) => {
                    eprintln!("cae: idle notifications are unavailable: {error}");
                    return;
                }
                Ok(delay) if lost => {
                    cx.background_executor().timer(delay).await;
                    retry = (delay * 2).min(Duration::from_secs(60));
                }
                Ok(_) => retry = FIRST_RETRY,
            }
        }
    })
    .detach();
}

async fn receive(mut heard: UnboundedReceiver<Notice>, mut retry: Duration, mut handle: impl FnMut(Moment)) -> Result<Duration, BindError> {
    while let Some(notice) = heard.next().await {
        handle(notice?);
        retry = FIRST_RETRY;
    }
    Ok(retry)
}

struct Policy {
    feeds: Feeds,
    worker: Worker,
    /// Active lengths and their indices in the configured rules.
    watching: Vec<(usize, After)>,
}

/// Compare with the watched lengths in place. Most system and media updates
/// leave them unchanged and need neither a new buffer nor a wakeup.
fn refresh_timeouts(watching: &mut Vec<(usize, After)>, timeouts: &[idling::Timeout], playing: bool, charging: bool) -> bool {
    let wanted = timeouts
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule.enabled && !(rule.not_while_playing && playing) && !(rule.not_while_charging && charging))
        .map(|(at, rule)| (at, After { quiet: rule.after, respect_inhibitors: Some(rule.respect_inhibitors) }));
    if watching.iter().copied().eq(wanted.clone()) {
        return false;
    }
    watching.clear();
    watching.extend(wanted);
    true
}

enum Worker {
    Stopped,
    Paused(oneshot::Sender<()>),
    Running(Watch),
    Failed,
}

impl Worker {
    /// No worker or timer is needed while all rules are disabled or inhibited.
    fn start(&mut self, watching: &[(usize, After)], moments: UnboundedSender<Notice>) -> Option<oneshot::Receiver<()>> {
        if watching.is_empty() {
            let (resume, next) = oneshot::channel();
            *self = Self::Paused(resume);
            return Some(next);
        }
        let lengths = watching.iter().map(|(_, after)| *after).collect();
        *self = match Watch::start(lengths, moments) {
            Ok(watch) => Self::Running(watch),
            Err(error) => {
                eprintln!("cae: cannot watch for idleness: {error}");
                Self::Failed
            }
        };
        None
    }

    fn follow(&mut self, watching: &[(usize, After)]) {
        match self {
            Self::Paused(_) if !watching.is_empty() => {
                if let Self::Paused(resume) = std::mem::replace(self, Self::Stopped) {
                    let _ = resume.send(());
                }
            }
            Self::Running(_) | Self::Failed if watching.is_empty() => *self = Self::Stopped,
            Self::Running(watch) => watch.watch(watching.iter().map(|(_, after)| *after).collect()),
            _ => {}
        }
    }

    /// An intentional stop needs no delay, even if a rule was re-enabled
    /// before the old thread finished exiting.
    fn disconnected(&mut self) -> bool {
        matches!(std::mem::replace(self, Self::Stopped), Self::Running(_) | Self::Failed)
    }
}

impl Policy {
    /// Tells the watcher which lengths count just now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let playing = self.feeds.media.read(cx).value.as_ref().is_some_and(|now| now.playing);
        let charging = self.feeds.system.read(cx).value.battery.as_ref().is_none_or(|battery| battery.on_mains);
        let timeouts = &self.feeds.settings.read(cx).value.idle.timeouts;
        if refresh_timeouts(&mut self.watching, timeouts, playing, charging) {
            self.worker.follow(&self.watching);
        }
    }

    /// A length has passed, or somebody is back.
    fn happened(&mut self, moment: Moment, cx: &mut Context<Self>) {
        if !matches!(self.worker, Worker::Running(_)) {
            return;
        }
        let timeouts = &self.feeds.settings.read(cx).value.idle.timeouts;
        let Some(what) = moment.action(&self.watching, timeouts) else { return };
        // The lock handler checks ownership. An idle event is never
        // authorization to unlock the native session.
        if what == idling::Do::Lock {
            return crate::ui::lock::lock(cx, &self.feeds);
        }
        cx.background_spawn(async move { idling::run(&what) }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(seconds: u64) -> idling::Timeout {
        idling::Timeout {
            after: Duration::from_secs(seconds),
            idle: None,
            back: None,
            enabled: true,
            not_while_playing: false,
            not_while_charging: false,
            respect_inhibitors: true,
        }
    }

    #[test]
    fn connection_failure_and_disconnect_release_the_worker_and_retry() {
        let delay = Duration::from_secs(40);
        let after = After { quiet: rule(60).after, respect_inhibitors: Some(true) };
        for reached in [false, true] {
            let (wake, peer) = UnixStream::pair().unwrap();
            let told = Arc::new(Mutex::new(Told { watching: vec![after], stop: false }));
            let mut worker = Worker::Running(Watch { wake, told: told.clone() });
            let (sender, heard) = unbounded();
            if reached {
                sender.unbounded_send(Ok(Moment::Quiet(after))).unwrap();
            }
            drop((peer, sender));
            let mut received = Vec::new();
            let next = futures::executor::block_on(receive(heard, delay, |event| received.push(event))).unwrap();
            assert_eq!(next, if reached { FIRST_RETRY } else { delay });
            assert_eq!(received.len(), usize::from(reached));
            assert!(worker.disconnected());
            assert!(told.lock().unwrap().stop);
            assert!(matches!(worker, Worker::Stopped));
        }
        assert!(Worker::Failed.disconnected());
    }

    #[test]
    fn unavailable_protocol_ends_the_attempt_without_retrying() {
        for error in [BindError::NotPresent, BindError::UnsupportedVersion] {
            let (sender, heard) = unbounded();
            sender.unbounded_send(Err(error)).unwrap();
            drop(sender);
            assert!(futures::executor::block_on(receive(heard, FIRST_RETRY, |_| panic!("unexpected action"))).is_err());
        }
    }

    #[test]
    fn no_active_rules_wait_for_a_change_instead_of_starting_a_worker() {
        let (sender, _) = unbounded();
        let mut worker = Worker::Stopped;
        let mut resume = worker.start(&[], sender).unwrap();
        worker.follow(&[]);
        assert!(resume.try_recv().unwrap().is_none());
        let after = After { quiet: rule(60).after, respect_inhibitors: Some(true) };
        worker.follow(&[(0, after)]);
        assert_eq!(resume.try_recv().unwrap(), Some(()));
        assert!(matches!(worker, Worker::Stopped));

        let (wake, _peer) = UnixStream::pair().unwrap();
        let told = Arc::new(Mutex::new(Told { watching: vec![after], stop: false }));
        worker = Worker::Running(Watch { wake, told: told.clone() });
        worker.follow(&[]);
        assert!(told.lock().unwrap().stop);
        worker.follow(&[(0, after)]);
        assert!(!worker.disconnected(), "a deliberate stop must not delay resuming");
    }

    #[test]
    fn retained_timer_survives_an_earlier_rule_being_inhibited() {
        use idling::{Do, Timeout};
        let rules = [
            Timeout { not_while_playing: true, idle: Some(Do::Lock), ..rule(180) },
            Timeout { idle: Some(Do::Screens(false)), back: Some(Do::Screens(true)), ..rule(300) },
            Timeout { idle: Some(Do::Run(vec!["suspend".into()])), ..rule(600) },
        ];
        let mut watching = Vec::new();
        refresh_timeouts(&mut watching, &rules, false, false);
        let removed = watching[0].1;
        let retained = watching[1].1;

        assert!(refresh_timeouts(&mut watching, &rules, true, false));
        assert_eq!(watching[0].1, retained);
        assert_eq!(Moment::Quiet(retained).action(&watching, &rules), Some(Do::Screens(false)));
        assert_eq!(Moment::Back(retained).action(&watching, &rules), Some(Do::Screens(true)));
        assert_eq!(Moment::Quiet(removed).action(&watching, &rules), None);
        assert!(!refresh_timeouts(&mut watching, &rules, true, false));
    }

    #[test]
    fn equal_durations_keep_distinct_inhibitor_modes_where_supported() {
        use idling::{Do, Timeout};
        let rules = [
            Timeout { enabled: false, ..rule(30) },
            Timeout { idle: Some(Do::Screens(false)), not_while_charging: true, ..rule(30) },
            Timeout { idle: Some(Do::Lock), respect_inhibitors: false, ..rule(30) },
        ];
        let mut watching = Vec::new();
        refresh_timeouts(&mut watching, &rules, false, false);
        let legacy = Moment::Quiet(After { quiet: Duration::from_secs(30), respect_inhibitors: None });
        let normal = Moment::Quiet(watching[0].1);
        let uninhibited = Moment::Quiet(watching[1].1);
        assert_eq!(legacy.action(&watching, &rules), Some(Do::Screens(false)));
        assert_eq!(normal.action(&watching, &rules), Some(Do::Screens(false)));
        assert_eq!(uninhibited.action(&watching, &rules), Some(Do::Lock));
        assert!(refresh_timeouts(&mut watching, &rules, false, true));
        assert_eq!(legacy.action(&watching, &rules), Some(Do::Lock));
        assert_eq!(normal.action(&watching, &rules), None);
        assert_eq!(uninhibited.action(&watching, &rules), Some(Do::Lock));
    }
}
