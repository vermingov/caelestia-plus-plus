//! Delivery from blocking desktop workers to the UI thread.

use std::sync::{Arc, Mutex};

use futures::channel::mpsc::{channel, unbounded};
use futures::executor::block_on;
use futures::{SinkExt, Stream, StreamExt};
use gpui::{App, Entity};

use super::Feed;

/// Land changes on the UI thread until the feed goes away.
pub(super) fn deliver<T: 'static>(
    cx: &mut App,
    entity: &Entity<Feed<T>>,
    mut values: impl Stream<Item = T> + Unpin + 'static,
) {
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

// Each ordered feed has one sender. A bounded futures channel reserves
// one slot for that sender in addition to the requested buffer.
const QUEUED: usize = 8;

/// Keep transitions in order. Only a dedicated producer can wait for room.
/// UI callbacks and shared listeners use latest() instead.
pub(crate) fn ordered<T: Send>() -> (impl FnMut(T) -> bool + Send, impl Stream<Item = T> + Unpin) {
    let (mut tx, rx) = channel(QUEUED - 1);
    let send = move |value| match tx.try_send(value) {
        Ok(()) => true,
        Err(error) if error.is_full() => block_on(tx.send(error.into_inner())).is_ok(),
        Err(_) => false,
    };
    (send, rx)
}

pub(super) fn pump<T: Send + 'static>(
    cx: &mut App,
    entity: &Entity<Feed<T>>,
    produce: impl FnOnce(&mut dyn FnMut(T) -> bool) + Send + 'static,
) {
    let (mut send, rx) = ordered();
    std::thread::spawn(move || produce(&mut send));
    deliver(cx, entity, rx);
}

/// For feeds that already skip intermediate frames, replace the pending
/// snapshot at the producer. Only the empty-to-full transition queues a
/// wakeup, so even a stalled UI holds at most one waiting frame.
pub(super) fn latest<T: Send>() -> (impl Fn(T) + Clone + Send, impl Stream<Item = T> + Unpin) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_paused_receiver_bounds_the_backlog_and_preserves_every_transition() {
        let (mut send, values) = ordered();
        let (progress, received) = mpsc::channel();
        let producer = std::thread::spawn(move || {
            for n in 0..1024 {
                assert!(send(n));
                progress.send(n).unwrap();
            }
        });
        for n in 0..QUEUED {
            assert_eq!(received.recv_timeout(Duration::from_secs(2)), Ok(n));
        }
        assert_eq!(received.recv_timeout(Duration::from_millis(20)), Err(mpsc::RecvTimeoutError::Timeout));
        assert_eq!(block_on(values.collect::<Vec<_>>()), (0..1024).collect::<Vec<_>>());
        producer.join().unwrap();
    }

    #[test]
    fn dropping_the_receiver_releases_a_waiting_worker() {
        let (mut send, values) = ordered();
        let (ready, full) = mpsc::channel();
        let producer = std::thread::spawn(move || {
            for n in 0..QUEUED {
                assert!(send(n));
            }
            ready.send(()).unwrap();
            send(QUEUED)
        });
        full.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(values);
        assert!(!producer.join().unwrap());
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
