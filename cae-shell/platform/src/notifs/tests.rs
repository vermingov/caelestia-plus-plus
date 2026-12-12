use super::*;

fn server() -> Notifs {
    Notifs::with_store(store::Store::nowhere())
}

fn sample(summary: &str) -> Notification {
    Notification {
        time: now_ms(),
        app_name: "test".into(),
        summary: summary.into(),
        expire_timeout: 0,
        ..Notification::default()
    }
}

#[test]
fn changing_one_picture_releases_orphans_but_keeps_snapshots_and_shared_icons() {
    let dir = std::env::temp_dir().join(format!("cae-notif-pictures-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let server = Notifs::with_store(store::Store::in_dir(dir.clone()));
    let cache = dir.join("pictures");
    server.inner.state.lock().unwrap().images = Some(images::Retention::new(cache.clone()));
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let path = |i: usize| cache.join(format!("{i:016x}.png"));
    let send = |i, id| {
        let file = path(i);
        crate::paths::write_atomic(&file, [0]).unwrap();
        let notif = Notification { image: file.to_string_lossy().into_owned(), ..sample("art") };
        server.accept_at(notif, id, &moment)
    };
    let id = send(1, 0);
    let held = server.feed();
    server.dismiss_popup(id);
    let hidden = server.feed();
    assert!(!Arc::ptr_eq(&held.list[0], &hidden.list[0]));
    send(2, id);
    let icon = Notification { app_icon: path(2).to_string_lossy().into_owned(), ..sample("shared") };
    server.accept_at(icon, 0, &moment);
    let start = Instant::now();
    for i in 3..=640 {
        assert_eq!(send(i, id), id);
        server.reclaim_images(start + Duration::from_secs(i as u64));
    }
    let count = std::fs::read_dir(&cache).unwrap().count();
    assert!(count <= 130, "{count} cached copies");
    assert!(path(1).is_file() && path(2).is_file() && path(640).is_file());
    assert!(!path(100).exists());
    assert_eq!(server.inner.store.load().unwrap().len(), 2);

    drop(held);
    for i in 641..=832 {
        send(i, id);
        server.reclaim_images(start + Duration::from_secs(i as u64));
    }
    assert!(path(1).is_file(), "the hidden snapshot lost its image");
    drop(hidden);
    for i in 833..=1024 {
        send(i, id);
        server.reclaim_images(start + Duration::from_secs(i as u64));
    }
    assert!(!path(1).exists());
    assert!(path(2).is_file() && path(1024).is_file());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshots_share_unchanged_entries_and_preserve_wire_format() {
    let notifs = server();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    notifs.accept_at(sample("old"), 0, &moment);
    let id = notifs.accept_at(sample("progress"), 0, &moment);
    let before = notifs.feed();
    notifs.accept_at(sample("complete"), id, &moment);
    let after = notifs.feed();
    assert!(Arc::ptr_eq(&before.list[1], &after.list[1]));
    assert!(!Arc::ptr_eq(&before.list[0], &after.list[0]));
    assert_eq!(before.list[0].summary, "progress");
    assert_eq!(serde_json::to_value(&after).unwrap()["list"][0]["summary"], "complete");
    notifs.set_centre("one");
    assert!(!notifs.feed().list[0].popup);
    assert!(after.list[0].popup);
}

#[test]
fn progress_saves_publish_before_delivery_and_release_cached_history() {
    let dir = std::env::temp_dir().join(format!("cae-progress-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("notifs.json");
    let history = (1..=32).map(|id| Notification { id, ..sample("old") }).collect();
    let notifs = Notifs::from_history(store::Store::in_dir(dir.clone()), history);
    notifs.on_change(move |feed| {
        assert_eq!(std::fs::read(&path).unwrap(), serde_json::to_vec(&feed.list).unwrap());
    });
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let old = notifs.feed().list[0].clone();
    let send = |id, progress, body| {
        notifs.accept_at(Notification { progress, body, ..sample("copy") }, id, &moment)
    };
    let id = send(0, Some(0), String::new());
    for stop in [Some(100), Some(101), None] {
        assert_eq!(send(id, Some(99), String::new()), id);
        assert_eq!(Arc::weak_count(&old), 1);
        send(id, stop, String::new());
        assert_eq!(Arc::weak_count(&old), 0);
    }
    send(id, Some(1), "x".repeat(256 * 1024));
    assert_eq!(Arc::weak_count(&old), 0);
    send(id, Some(2), String::new());
    notifs.close(32, reason::DISMISSED);
    assert_eq!(Arc::weak_count(&old), 1);
    notifs.close(31, reason::DISMISSED);
    assert_eq!(Arc::weak_count(&old), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_live_notification_skips_restored_ids_after_wrap() {
    let stored = [u32::MAX, 1].map(|id| Notification { id, ..sample("old") });
    let notifs = Notifs::from_history(store::Store::nowhere(), Vec::from(stored));
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    assert_eq!(notifs.accept_at(sample("new"), 0, &moment), 2);
}

#[test]
fn replacing_keeps_the_id_and_the_place() {
    let notifs = server();
    let first = notifs.accept(sample("first"), 0);
    let second = notifs.accept(sample("second"), 0);
    assert_ne!(first, second);

    let again = notifs.accept(sample("first, updated"), first);
    assert_eq!(again, first, "replacing handed out a new id");

    let list = notifs.feed().list;
    assert_eq!(list.len(), 2, "replacing stacked instead of replacing");
    assert_eq!(list[0].summary, "first, updated");
}

#[test]
fn a_transient_notification_is_not_kept() {
    let notifs = server();
    let mut passing = sample("passing");
    passing.transient = true;
    notifs.accept(passing, 0);
    notifs.accept(sample("kept"), 0);

    let list = notifs.feed().list;
    assert_eq!(list.len(), 1, "a transient notification stayed in the history");
    assert_eq!(list[0].summary, "kept");
}

#[test]
fn transient_replacements_stay_live_but_never_reach_disk() {
    let dir = std::env::temp_dir().join(format!("cae-transient-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let store = store::Store::in_dir(dir.clone());
    let history: Vec<_> = (1..=32).map(|id| Notification { id, ..sample("old") }).collect();
    let saved = serde_json::to_vec(&history).unwrap();
    let notifs = Notifs::from_history(store.clone(), history);
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let send = |id, transient, progress| {
        notifs.accept_at(Notification { transient, progress, ..sample("copy") }, id, &moment)
    };
    let id = send(0, true, None);
    assert!(notifs.feed().list[0].popup);
    let unchanged = || assert!(std::fs::read(dir.join("notifs.json")).unwrap() == saved);
    unchanged();
    assert_eq!(send(id, false, Some(40)), id);
    assert_eq!(store.load().unwrap()[0].id, id);
    assert_eq!(send(id, true, Some(50)), id);
    assert_eq!(notifs.feed().list[0].progress, Some(50));
    unchanged();
    notifs.dismiss_popup(id);
    unchanged();
    assert_eq!(Notifs::with_store(store).feed().list.len(), 32);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn transient_progress_reuses_only_an_intact_saved_history() {
    let dir = std::env::temp_dir().join(format!("cae-transient-progress-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("notifs.json");
    let store = store::Store::in_dir(dir.clone());
    let history = (1..=MAX_HISTORY as u32).map(|id| Notification { id, popup: id == 2, ..sample("old") }).collect();
    let notifs = Notifs::from_history(store.clone(), history);
    let moment = Moment { fullscreen: false, config: Default::default() };
    let (updates, received) = mpsc::channel();
    notifs.on_change(move |feed| updates.send(feed.list[0].progress).unwrap());
    let send = |id, progress| {
        let notif = Notification { transient: true, progress: Some(progress), ..sample("copy") };
        let id = notifs.accept_at(notif, id, &moment);
        assert_eq!(received.try_recv().unwrap(), Some(progress));
        id
    };

    // Fail the first write, which also evicts the oldest persistent row.
    std::fs::create_dir(&path).unwrap();
    let id = send(0, 0);
    std::fs::remove_dir(&path).unwrap();
    assert_eq!(send(id, 1), id);
    let saved = std::fs::read(&path).unwrap();
    assert_eq!(store.load().unwrap().len(), MAX_HISTORY - 1);
    let revision = crate::paths::revision(&path).unwrap();
    for progress in 2..=98 {
        assert_eq!(send(id, progress), id);
        assert!(crate::paths::revision(&path) == Some(revision));
    }

    crate::paths::write_atomic(&path, "[]").unwrap();
    send(id, 99);
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    // Replacing a different, persistent entry must still shrink the file.
    assert_eq!(send(1, 100), 1);
    let remaining = store.load().unwrap();
    assert_eq!(remaining.len(), MAX_HISTORY - 2);
    assert_eq!(remaining[0].id, 2);
    // The persistent rows can change in place without changing their count.
    assert!(notifs.feed().list[1].popup);
    notifs.dismiss_popup(2);
    let list = notifs.feed().list;
    assert!(!list[1].popup);
    assert_eq!(std::fs::read(&path).unwrap(), serde_json::to_vec(&list[1..]).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn do_not_disturb_takes_what_is_up_off_the_screen() {
    let notifs = server();
    notifs.accept(sample("hello"), 0);
    notifs.set_dnd(true);
    assert!(notifs.feed().list.iter().all(|n| !n.popup), "a toast survived do not disturb");

    // And nothing new gets to interrupt while it is on.
    notifs.accept(sample("quiet"), 0);
    assert!(notifs.feed().list.iter().all(|n| !n.popup));
}

#[test]
fn retargeting_the_centre_respects_a_newer_open_and_disconnect_restores_toasts() {
    let notifs = server();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    notifs.move_centre_if("", "DP-1");
    assert_eq!(notifs.feed().centre, "");
    notifs.set_centre("screen-0");
    notifs.move_centre_if("screen-0", "DP-1");
    assert_eq!(notifs.feed().centre, "DP-1");
    notifs.set_centre("DP-2");
    notifs.move_centre_if("DP-1", "");
    assert_eq!(notifs.feed().centre, "DP-2");
    notifs.accept_at(sample("during"), 0, &moment);
    assert!(!notifs.feed().list[0].popup);
    notifs.move_centre_if("DP-2", "");
    notifs.accept_at(sample("after"), 0, &moment);
    assert!(notifs.feed().list[0].popup);
    assert_eq!(notifs.feed().unseen, 1);
}

#[test]
fn an_open_centre_swallows_the_toasts() {
    let notifs = server();
    notifs.accept(sample("before"), 0);
    notifs.set_centre("eDP-1");
    assert!(notifs.feed().list.iter().all(|n| !n.popup), "opening the centre left a toast up");

    notifs.accept(sample("during"), 0);
    assert!(notifs.feed().list.iter().all(|n| !n.popup), "a toast appeared beside the open centre");

    notifs.set_centre("");
    let id = notifs.accept(sample("after"), 0);
    let list = notifs.feed().list;
    assert!(list.iter().find(|n| n.id == id).is_some_and(|n| n.popup));
}

#[test]
fn the_bell_counts_what_arrived_since_the_centre_was_last_open() {
    let notifs = server();
    let first = notifs.accept(sample("one"), 0);
    notifs.accept(sample("two"), 0);
    assert_eq!(notifs.feed().unseen, 2);

    // An update to one that is already there is not another arrival.
    notifs.accept(sample("one, again"), first);
    assert_eq!(notifs.feed().unseen, 2);

    notifs.set_centre("eDP-1");
    assert_eq!(notifs.feed().unseen, 0, "looking at them did not count as seeing them");

    notifs.accept(sample("while it is open"), 0);
    assert_eq!(notifs.feed().unseen, 0);

    notifs.set_centre("");
    notifs.accept(sample("after"), 0);
    assert_eq!(notifs.feed().unseen, 1);

    // And never more than exist.
    notifs.clear();
    assert_eq!(notifs.feed().unseen, 0);
}

#[test]
fn closing_new_entries_leaves_old_history_seen() {
    let notifs = server();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let old = notifs.accept_at(sample("old"), 0, &moment);
    notifs.set_centre("DP-1");
    notifs.set_centre("");
    let latest = notifs.accept_at(sample("latest"), 0, &moment);
    notifs.accept_at(sample("old updated"), old, &moment);
    assert_eq!(notifs.feed().unseen, 1);
    notifs.close(latest, reason::CLOSED_BY_CALL);
    assert_eq!(notifs.feed().unseen, 0);
    notifs.accept_at(Notification { transient: true, ..sample("brief") }, 0, &moment);
    notifs.accept_at(sample("next"), 0, &moment);
    assert_eq!(notifs.feed().unseen, 1);
    notifs.accept_at(Notification { app_name: "other".into(), ..sample("other") }, 0, &moment);
    notifs.close_app("test");
    assert_eq!(notifs.feed().unseen, 1);
    assert_eq!(notifs.feed().list.len(), 1);
}

#[test]
fn quiet_mode_only_reports_transitions() {
    let notifs = server();
    let (send, receive) = mpsc::channel();
    notifs.on_change(move |feed| send.send(feed.dnd).unwrap());
    for _ in 0..100 {
        notifs.set_dnd(true);
    }
    notifs.set_dnd(false);
    assert_eq!(receive.try_iter().collect::<Vec<_>>(), [true, false]);
}

#[test]
fn concurrent_toggles_publish_every_transition_in_order() {
    let notifs = server();
    let (send, receive) = mpsc::channel();
    notifs.on_change(move |feed| send.send((feed.dnd, !feed.centre.is_empty())).unwrap());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..50 {
                    notifs.toggle_dnd();
                    notifs.toggle_centre("DP-1");
                }
            });
        }
    });
    let changes: Vec<_> = receive.try_iter().collect();
    assert_eq!(changes.len(), 400);
    let mut previous = (false, false);
    for current in changes {
        assert!((previous.0 != current.0) ^ (previous.1 != current.1));
        previous = current;
    }
    assert_eq!(previous, (false, false));
}

#[test]
fn the_history_is_capped() {
    let notifs = server();
    for i in 0..MAX_HISTORY + 20 {
        notifs.accept(sample(&format!("notification {i}")), 0);
    }
    assert_eq!(notifs.feed().list.len(), MAX_HISTORY);
}

#[test]
fn closing_an_application_takes_all_of_its_notifications() {
    let notifs = server();
    notifs.accept(sample("one"), 0);
    notifs.accept(sample("two"), 0);
    let mut other = sample("theirs");
    other.app_name = "someone else".into();
    notifs.accept(other, 0);

    notifs.close_app("test");
    let list = notifs.feed().list;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].app_name, "someone else");
}

#[test]
fn explicit_timeouts_skip_the_compositor_unless_popup_visibility_depends_on_it() {
    let mut config = crate::logo::NotifsConfig::default();
    let mut notif = sample("progress");
    assert!(!Moment::needs_fullscreen(&notif, &config));
    notif.expire_timeout = 500;
    assert!(!Moment::needs_fullscreen(&notif, &config));
    notif.expire_timeout = -1;
    assert!(Moment::needs_fullscreen(&notif, &config));
    notif.urgency = 2;
    assert!(!Moment::needs_fullscreen(&notif, &config));
    notif.urgency = 1;
    config.fullscreen_expire_timeout = config.default_expire_timeout;
    assert!(!Moment::needs_fullscreen(&notif, &config));
    config.fullscreen = false;
    assert!(Moment::needs_fullscreen(&notif, &config));
}

#[test]
fn a_critical_notification_is_never_taken_away_on_a_timer() {
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };

    let mut critical = sample("the building is on fire");
    critical.urgency = 2;
    critical.popup = true;
    critical.expire_timeout = 1000;
    assert!(moment.lifetime(&critical).is_none());

    let mut ordinary = sample("a thing happened");
    ordinary.popup = true;
    ordinary.expire_timeout = 1000;
    assert_eq!(moment.lifetime(&ordinary), Some(Duration::from_millis(1000)));

    // Zero is the sender asking for it to stay until it is dealt with.
    let mut sticky = sample("waiting on you");
    sticky.popup = true;
    sticky.expire_timeout = 0;
    assert!(moment.lifetime(&sticky).is_none());

    // And when the sender leaves it to the server, fullscreen is shorter.
    let mut unspecified = sample("whenever");
    unspecified.popup = true;
    unspecified.expire_timeout = -1;
    let watching = Moment { fullscreen: true, config: crate::logo::NotifsConfig::default() };
    assert!(watching.lifetime(&unspecified) < moment.lifetime(&unspecified));
}

fn timed() -> Notification {
    Notification { expire_timeout: 3_600_000, ..sample("progress") }
}

#[test]
fn replacing_a_transient_keeps_its_id_and_drops_its_deadline() {
    let notifs = server();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let transient = Notification { transient: true, ..timed() };
    let id = notifs.accept_at(transient, 0, &moment);
    assert_eq!(notifs.accept_at(sample("done"), id, &moment), id);
    let state = notifs.inner.state.lock().unwrap();
    assert_eq!(state.list.len(), 1);
    assert_eq!(state.unseen.len(), 1);
    assert!(state.clocks.is_empty());
}

#[test]
fn progress_replacements_share_one_deadline_and_release_the_server() {
    let notifs = server();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let id = notifs.accept_at(timed(), 0, &moment);
    for _ in 0..1_000 {
        assert_eq!(notifs.accept_at(timed(), id, &moment), id);
    }
    assert_eq!(notifs.inner.state.lock().unwrap().clocks.len(), 1);
    assert_eq!(notifs.feed().list.len(), 1);

    // The listener must be dropped now, even with an hour still to go.
    let (sent, received) = mpsc::channel();
    notifs.on_change(move |_| {
        let _ = sent.send(());
    });
    drop(notifs);
    assert_eq!(received.recv_timeout(Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Disconnected));
}

#[test]
fn progress_only_wakes_the_timer_for_an_earlier_deadline() {
    let notifs = server();
    let (wake, changes) = mpsc::sync_channel(1);
    notifs.inner.timer.set(wake).unwrap();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let id = notifs.accept_at(Notification { expire_timeout: 120_000, ..timed() }, 0, &moment);
    changes.try_recv().unwrap();
    let first = notifs.inner.state.lock().unwrap().clocks[&id];

    // Drain after each update to model a worker waiting on the old
    // deadline. A full channel would otherwise hide redundant signals.
    let mut wakes = 0;
    for _ in 0..1_000 {
        notifs.accept_at(timed(), id, &moment);
        wakes += usize::from(changes.try_recv().is_ok());
    }
    assert_eq!(wakes, 0);
    notifs.expire(first, true);
    assert!(notifs.feed().list[0].popup);
    notifs.accept_at(Notification { expire_timeout: 60_000, ..timed() }, id, &moment);
    changes.try_recv().unwrap();
    let earlier = notifs.inner.state.lock().unwrap().clocks[&id];
    assert!(earlier < first);
    notifs.expire(earlier, true);
    assert!(!notifs.feed().list[0].popup);
}

#[test]
fn a_fixed_timeout_resumes_without_a_policy_read() {
    let notifs = server();
    let (wake, changes) = mpsc::sync_channel(1);
    notifs.inner.timer.set(wake).unwrap();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let id = notifs.accept_at(timed(), 0, &moment);
    changes.try_recv().unwrap();
    let hold = notifs.hold_popup(id).unwrap();
    drop(hold);
    changes.try_recv().unwrap();
    let state = notifs.inner.state.lock().unwrap();
    assert!(state.held.is_empty());
    assert!(state.clocks.contains_key(&id));
}

#[test]
fn eviction_restarts_a_held_popup_after_the_last_output_releases_it() {
    let notifs = server();
    // Drive the worker steps directly, including a reentry while the
    // worker is checking policy. No real clock or compositor is needed.
    let (wake, changes) = mpsc::sync_channel(1);
    notifs.inner.timer.set(wake).unwrap();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let policy = || Notification { expire_timeout: -1, ..timed() };
    let id = notifs.accept_at(policy(), 0, &moment);
    changes.try_recv().unwrap();
    let first = notifs.hold_popup(id).unwrap();
    let second = notifs.hold_popup(id).unwrap();
    notifs.accept_at(policy(), id, &moment);
    drop(first);
    assert!(changes.try_recv().is_err());
    assert!(notifs.inner.state.lock().unwrap().clocks.is_empty());
    drop(second);
    changes.try_recv().unwrap();

    let returned = notifs.hold_popup(id).unwrap();
    notifs.resume_released(&moment);
    assert!(notifs.inner.state.lock().unwrap().clocks.is_empty());
    drop(returned);
    changes.try_recv().unwrap();
    notifs.resume_released(&moment);
    let deadline = {
        let state = notifs.inner.state.lock().unwrap();
        assert!(state.held.is_empty());
        assert_eq!(state.clocks.len(), 1);
        state.clocks[&id]
    };
    notifs.expire(deadline, true);
    assert!(!notifs.feed().list[0].popup);
}

#[test]
fn releasing_a_dismissed_or_persistent_popup_does_not_arm_a_timer() {
    let notifs = server();
    let (wake, changes) = mpsc::sync_channel(1);
    notifs.inner.timer.set(wake).unwrap();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let id = notifs.accept_at(timed(), 0, &moment);
    changes.try_recv().unwrap();
    let hold = notifs.hold_popup(id).unwrap();
    notifs.dismiss_popup(id);
    drop(hold);
    assert!(notifs.hold_popup(id).is_none());
    let next = notifs.accept_at(timed(), 0, &moment);
    changes.try_recv().unwrap();
    let hold = notifs.hold_popup(next).unwrap();
    notifs.accept_at(sample("sticky"), next, &moment);
    drop(hold);
    assert!(changes.try_recv().is_err());
    let critical = Notification { urgency: 2, ..timed() };
    let id = notifs.accept_at(critical, 0, &moment);
    drop(notifs.hold_popup(id).unwrap());
    assert!(changes.try_recv().is_err());
    let state = notifs.inner.state.lock().unwrap();
    assert!(state.clocks.is_empty() && state.held.is_empty());
    assert!(state.list[0].popup);
}

#[test]
fn a_replaced_or_held_toast_ignores_its_old_deadline() {
    let notifs = server();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let soon = Notification { expire_timeout: 60_000, ..timed() };
    let id = notifs.accept_at(soon, 0, &moment);
    let first = notifs.inner.state.lock().unwrap().clocks[&id];

    notifs.accept_at(timed(), id, &moment);
    notifs.expire(first, true);
    assert!(notifs.feed().list[0].popup);
    let later = notifs.inner.state.lock().unwrap().clocks[&id];
    notifs.hold(id);
    notifs.expire(later, true);
    assert!(notifs.feed().list[0].popup);

    notifs.accept_at(timed(), id, &moment);
    notifs.accept_at(sample("sticky"), id, &moment);
    assert!(notifs.inner.state.lock().unwrap().clocks.is_empty());
    assert!(notifs.feed().list[0].popup);
}

#[test]
fn deadlines_belong_only_to_live_popups() {
    let notifs = server();
    let moment = Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() };
    let count = || notifs.inner.state.lock().unwrap().clocks.len();
    let transient = Notification { transient: true, ..timed() };
    notifs.accept_at(transient, 0, &moment);
    for _ in 0..MAX_HISTORY + 5 {
        notifs.accept_at(timed(), 0, &moment);
    }
    assert_eq!(count(), MAX_HISTORY);
    notifs.close_app("test");
    assert_eq!(count(), 0);

    notifs.accept_at(timed(), 0, &moment);
    notifs.set_centre("eDP-1");
    assert_eq!(count(), 0);
    notifs.set_centre("");
    notifs.accept_at(timed(), 0, &moment);
    notifs.set_dnd(true);
    assert_eq!(count(), 0);
    notifs.set_dnd(false);
    notifs.accept_at(timed(), 0, &moment);
    notifs.expire(Instant::now() + Duration::from_secs(3_601), false);
    assert_eq!(count(), 0);
    assert!(notifs.feed().list[0].popup, "expiry disabled");
}

#[test]
fn a_held_toast_outlives_its_timer() {
    let notifs = server();
    let mut brief = sample("brief");
    brief.expire_timeout = 60;
    let id = notifs.accept(brief, 0);
    // `accept` decides `popup` from the compositor, which a test machine
    // may not have; what is under test is the clock.
    notifs.update(|state| {
        state.list.iter_mut().for_each(|n| Arc::make_mut(n).popup = true);
        true
    });
    notifs.start_clock(id, &Moment { fullscreen: false, config: crate::logo::NotifsConfig::default() });

    notifs.hold(id);
    std::thread::sleep(Duration::from_millis(160));
    assert!(
        notifs.feed().list.iter().any(|n| n.id == id && n.popup),
        "a toast under the pointer was taken away"
    );

    notifs.release(id);
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        notifs.feed().list.iter().any(|n| n.id == id && !n.popup),
        "a released toast never left the screen"
    );
}
