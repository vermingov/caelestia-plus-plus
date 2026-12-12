//! Being told over D-Bus that something changed, rather than asking.
//!
//! The players and the tray's items all say when anything about them
//! changes. Asking them instead, on a tick, woke every one of them to answer
//! whether or not anything had — a browser every second, each tray
//! application every four — for the whole of a session.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::time::{Duration, Instant};

use zbus::blocking::Connection;

/// A late or restarted session bus needs a new subscription. Stay on
/// the existing worker. Back off even if the daemon accepts and drops
/// connections immediately, then retry quickly after a healthy session.
/// Only the first attempt may perform startup handover, even if it fails.
pub(crate) fn follow_session(mut subscribed: impl FnMut(Connection, bool)) {
    const FIRST: Duration = Duration::from_millis(250);
    let mut pause = FIRST;
    let mut initial = true;
    loop {
        if let Ok(bus) = Connection::session() {
            let since = Instant::now();
            subscribed(bus, initial);
            if since.elapsed() >= Duration::from_secs(4) {
                pause = FIRST;
            }
        }
        initial = false;
        std::thread::sleep(pause);
        pause = (pause * 4).min(Duration::from_secs(30));
    }
}

/// A channel that has something in it whenever a signal matching one of
/// `rules` arrives on `connection`, from a thread that listens for good; and
/// a sender into it, for waking the same waiter by hand.
pub fn listen(connection: &Connection, rules: &[&str], name: &str) -> Option<(SyncSender<()>, Receiver<()>)> {
    listen_if(connection, rules, name, |_| true)
}

/// Match rules narrow the headers. A consumer can also skip changes it
/// recognises in the body before they wake the worker or prolong a burst.
pub(crate) fn listen_if(
    connection: &Connection,
    rules: &[&str],
    name: &str,
    relevant: fn(zbus::Message) -> bool,
) -> Option<(SyncSender<()>, Receiver<()>)> {
    let bus = zbus::blocking::fdo::DBusProxy::new(connection).ok()?;
    for rule in rules {
        bus.add_match_rule(zbus::MatchRule::try_from(*rule).ok()?).ok()?;
    }
    let messages = zbus::blocking::MessageIterator::from(connection.clone());
    // One wakeup covers every change since the last read. Never block the
    // bus reader while a slow application is answering a property query.
    let (told, heard) = std::sync::mpsc::sync_channel(1);
    let telling = told.clone();
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            // The connection's replies to the asking come through here too;
            // only what is said unasked means anything changed.
            let said = messages.filter_map(Result::ok).filter(|message| message.message_type() == zbus::message::Type::Signal);
            for message in said {
                if relevant(message) && let Err(TrySendError::Disconnected(())) = telling.try_send(()) {
                    return;
                }
            }
            // Wake the watcher on a closed bus even if a manual sender
            // keeps the channel connected.
            let _ = telling.try_send(());
        })
        .ok()?;
    Some((told, heard))
}

/// Waits to be told something changed — for as long as `patience` at most,
/// after which it is time to look anyway — and then for the rest of what is
/// said with it, which is usually several signals at once. Without a
/// listener, it is the tick it replaced.
pub fn wait(heard: Option<&Receiver<()>>, patience: Duration, settle: Duration, tick: Duration) {
    let Some(heard) = heard else { return std::thread::sleep(tick) };
    match heard.recv_timeout(patience) {
        Ok(()) => settle_down(heard, settle),
        Err(RecvTimeoutError::Timeout) => {}
        Err(RecvTimeoutError::Disconnected) => std::thread::sleep(tick),
    }
}

/// Takes in the rest of a burst: until nothing has been said for `settle`,
/// but never for longer than a few of those in all. An application that
/// never stops talking — a tray icon that animates, say — is still looked
/// at, rather than waited on for as long as it goes on.
fn settle_down(heard: &Receiver<()>, settle: Duration) {
    let enough = Instant::now() + settle * 4;
    loop {
        let left = enough.saturating_duration_since(Instant::now());
        if left.is_zero() || heard.recv_timeout(settle.min(left)).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_is_taken_in_whole() {
        let (told, heard) = std::sync::mpsc::channel();
        for _ in 0..5 {
            told.send(()).unwrap();
        }
        settle_down(&heard, Duration::from_millis(20));
        assert!(heard.try_recv().is_err(), "all of it, in one");
    }

    #[test]
    fn a_voice_that_never_stops_is_still_answered() {
        let (told, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while told.send(()).is_ok() {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let started = Instant::now();
        settle_down(&heard, Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_millis(200), "waited {:?}", started.elapsed());
    }
}
