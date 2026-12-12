//! The history on disk.
//!
//! The same file the shell's server used, so that moving the server did not
//! throw away what was already there — which means reading what that server
//! wrote, and it wrote its times as ISO-8601 strings and its entries without
//! an id.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use serde::Deserialize;

use crate::paths;
use super::{Notification, MAX_HISTORY};

/// A directory the history lives in.
#[derive(Clone, Debug)]
pub struct Store {
    dir: Option<PathBuf>,
}

impl Store {
    /// The real one, under `$XDG_STATE_HOME/caelestia`.
    pub fn xdg() -> Store {
        Store { dir: crate::paths::state_dir() }
    }

    /// One that keeps nothing, for tests: a test that wrote to the real
    /// directory would replace the history of the machine it ran on.
    #[cfg(test)]
    pub fn nowhere() -> Store {
        Store { dir: None }
    }

    #[cfg(test)]
    pub fn in_dir(dir: PathBuf) -> Store {
        Store { dir: Some(dir) }
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join(name))
    }

    pub fn load(&self) -> Option<Vec<Notification>> {
        let text = std::fs::read_to_string(self.path("notifs.json")?).ok()?;
        parse(&text)
    }

    /// Only the serving process migrates legacy image references and removes
    /// orphaned files. Never overwrite unreadable history or prune its images.
    pub fn restore(&self) -> Vec<Notification> {
        let Some(mut history) = self.load() else { return Vec::new() };
        let mut changed = false;
        for notification in &mut history {
            changed |= super::images::normalise(notification);
        }
        if changed && let Some(path) = self.path("notifs.json") {
            write_history(&path, &history);
        }
        super::images::prune(&history);
        history
    }

    pub fn load_dnd(&self) -> bool {
        self.path("notifs-dnd").is_some_and(|p| p.exists())
    }

    pub fn save_dnd(&self, on: bool) {
        let Some(path) = self.path("notifs-dnd") else { return };
        if on {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, "");
        } else {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn write_history(path: &Path, list: &[impl serde::Serialize]) -> bool {
    serde_json::to_vec(list).is_ok_and(|data| paths::write_atomic(path, data).is_ok())
}

// Weak prevents address reuse without keeping notifications or their
// pictures alive. An edit through Arc::make_mut changes identity.
fn unchanged(saved: &[Weak<Notification>], current: &[Arc<Notification>]) -> bool {
    saved.len() == current.len()
        && saved.iter().zip(current).all(|(old, now)| old.as_ptr() == Arc::as_ptr(now))
}

#[derive(Default)]
pub(super) enum HistoryCache {
    #[default]
    Empty,
    Transient { saved: Vec<Weak<Notification>>, revision: paths::Revision },
    Progress(ProgressCache),
}

impl HistoryCache {
    pub(super) fn save(&mut self, store: &Store, list: &[Arc<Notification>]) {
        let Some(path) = store.path("notifs.json") else { return };
        // Each arrival retires the previous transient. Only the first
        // row can be live without belonging in the saved history.
        if let [first, rest @ ..] = list && first.transient {
            if let Self::Transient { saved, revision } = self
                && unchanged(saved, rest) && paths::revision(&path) == Some(*revision)
            {
                return;
            }
            *self = Self::Empty;
            if write_history(&path, rest) && let Some(revision) = paths::revision(&path) {
                *self = Self::Transient { saved: rest.iter().map(Arc::downgrade).collect(), revision };
            }
        } else if list.len() >= 32 && matches!(list[0].progress, Some(0..100)) {
            let mut cache = match std::mem::take(self) {
                Self::Progress(cache) => cache,
                _ => ProgressCache::default(),
            };
            if cache.encode(list).is_ok() {
                let _ = paths::write_atomic(&path, &cache.json);
            }
            if cache.json.capacity() <= 256 * 1024 {
                *self = Self::Progress(cache);
            }
        } else {
            *self = Self::Empty;
            write_history(&path, list);
        }
    }
}

/// Progress replaces the first entry. Reuse the serialized remainder only
/// while every immutable notification in it is still the same, in order.
#[derive(Default)]
pub(super) struct ProgressCache {
    tail: Vec<Weak<Notification>>,
    json: Vec<u8>,
    prefix_len: usize,
}

impl ProgressCache {
    fn encode(&mut self, list: &[Arc<Notification>]) -> serde_json::Result<()> {
        let mut data = Vec::with_capacity(512);
        data.push(b'[');
        serde_json::to_writer(&mut data, &list[0])?;
        let prefix_len = data.len();
        let tail = &list[1..];
        if unchanged(&self.tail, tail) {
            self.json.splice(..self.prefix_len, data);
        } else {
            serde_json::to_writer(&mut data, tail)?;
            // Join the nonempty suffix by replacing its opening '['.
            data[prefix_len] = b',';
            self.json = data;
            self.tail = tail.iter().map(Arc::downgrade).collect();
        }
        self.prefix_len = prefix_len;
        Ok(())
    }
}

/// Decode ordinary histories directly. Fall back to individual entries if
/// an older or malformed notification cannot be read with the others.
fn parse(text: &str) -> Option<Vec<Notification>> {
    let mut list = match serde_json::from_str::<Vec<Notification>>(text) {
        Ok(list) => list,
        Err(_) => {
            let entries: Vec<serde_json::Value> = serde_json::from_str(text).ok()?;
            let valid: Vec<_> = entries.into_iter().filter_map(|entry| serde_json::from_value(entry).ok()).collect();
            if valid.is_empty() {
                return None;
            }
            valid
        }
    };

    // Older versions saved transients. Drop them before applying the
    // history limit and restore the remaining entries without popups.
    list.retain_mut(|notif| {
        notif.popup = false;
        !notif.transient
    });
    list.sort_by_key(|n| std::cmp::Reverse(n.time));
    list.truncate(MAX_HISTORY);

    // Keep the newest copy of each ID. Legacy entries have none, and a
    // duplicate would make one close request dismiss several notifications.
    let mut used = std::collections::HashSet::with_capacity(list.len());
    let mut next = 0;
    for notif in &mut list {
        if used.insert(notif.id) {
            next = next.max(notif.id);
        } else {
            notif.id = 0;
        }
    }
    for notif in list.iter_mut().filter(|n| n.id == 0) {
        loop {
            next = next.wrapping_add(1).max(1);
            if used.insert(next) {
                notif.id = next;
                break;
            }
        }
    }
    Some(list)
}

/// A time from either server: milliseconds, or the ISO-8601 string the QML
/// one wrote.
pub fn epoch_ms<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Number(number) => Ok(number.as_f64().unwrap_or_default() as i64),
        serde_json::Value::String(text) => Ok(parse_iso8601(&text).unwrap_or_default()),
        _ => Ok(0),
    }
}

/// `2026-09-20T12:47:07.628Z`, and the same with a `+02:00` style offset.
///
/// Hand-written rather than pulled in: this is the only date this program
/// ever parses, and it is always one this desktop wrote itself.
fn parse_iso8601(text: &str) -> Option<i64> {
    let (date, rest) = text.split_once('T')?;
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;

    // Whatever follows the time is the zone. A negative offset cannot be
    // found by searching for `Z` or `+`, so it is looked for separately —
    // the time itself contains no minus sign, only the offset does.
    let (clock, zone_minutes) = match rest.find(['Z', '+']).or_else(|| rest.rfind('-')) {
        Some(at) if rest.as_bytes()[at] == b'Z' => (&rest[..at], 0),
        Some(at) => (&rest[..at], offset(&rest[at..])?),
        None => (rest, 0),
    };

    let mut clock = clock.split(':');
    let hour: i64 = clock.next()?.parse().ok()?;
    let minute: i64 = clock.next()?.parse().ok()?;
    let seconds: f64 = clock.next().unwrap_or("0").parse().ok()?;

    let days = days_from_civil(year, month, day);
    let ms = ((days * 86_400 + hour * 3600 + minute * 60) * 1000) as f64 + seconds * 1000.0;
    // The clock read is local to that zone, so getting back to UTC means
    // taking the offset off — both ways round.
    Some(ms as i64 - zone_minutes * 60_000)
}

/// `+02:00` or `-05:30` as minutes.
fn offset(text: &str) -> Option<i64> {
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let (hours, minutes) = text[1..].split_once(':')?;
    Some(sign * (hours.parse::<i64>().ok()? * 60 + minutes.parse::<i64>().ok()?))
}

/// Days from 1970-01-01, by Howard Hinnant's civil calendar algorithm. Shifts
/// the year to start in March so that the leap day is the last day of it and
/// the month lengths fall into a repeating pattern.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_output_tracks_changes_to_the_prefix_and_the_tail() {
        let mut list: Vec<_> = (1..=40).map(|id| Arc::new(Notification { id, ..Default::default() })).collect();
        let mut cache = ProgressCache::default();
        let mut check = |list: &[Arc<Notification>]| {
            cache.encode(list).unwrap();
            assert_eq!(cache.json, serde_json::to_vec(list).unwrap());
        };
        for progress in [0, 9, 10, 99] {
            let first = Arc::make_mut(&mut list[0]);
            first.progress = Some(progress);
            first.body = if progress == 10 { "写真 \"📷\"\n".repeat(256) } else { String::new() };
            check(&list);
        }
        assert_eq!(Arc::strong_count(&list[1]), 1);
        Arc::make_mut(&mut list[1]).popup = true;
        check(&list);
        list.swap(12, 13);
        check(&list);
        list.pop();
        check(&list);
    }

    /// The history this machine already had, written by the QML server.
    ///
    /// The shapes differ in two ways that both used to be fatal: `time` is an
    /// ISO-8601 string rather than a number, and there is no `id` at all.
    /// Parsing straight into the struct failed, `unwrap_or_default` turned
    /// that into an empty list, and the next save would have written the
    /// empty list over three hundred real notifications.
    #[test]
    fn the_history_the_qml_server_wrote_is_still_readable() {
        let list = parse(include_str!("../../tests/data/qml-history.json")).unwrap();

        assert_eq!(list.len(), 6, "entries the QML server wrote were dropped");
        assert!(list.iter().all(|n| n.time > 0), "an ISO-8601 time did not survive");
        assert!(list.iter().any(|n| !n.summary.is_empty()));
        assert!(list.windows(2).all(|pair| pair[0].time >= pair[1].time), "not newest first");
    }

    #[test]
    fn entries_with_no_id_are_given_one_each() {
        let list = parse(include_str!("../../tests/data/qml-history.json")).unwrap();
        let mut ids: Vec<u32> = list.iter().map(|n| n.id).collect();
        assert!(ids.iter().all(|id| *id > 0), "an entry kept the id zero");
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), list.len(), "two entries share an id");
    }

    #[test]
    fn one_unreadable_entry_does_not_cost_the_rest() {
        let text = r#"[{"summary": "fine", "time": 5}, "not an object", {"summary": "also fine", "time": 9}]"#;
        let list = parse(text).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].summary, "also fine");
    }

    #[test]
    fn legacy_transients_do_not_displace_saved_entries_or_claim_their_ids() {
        let mut history: Vec<_> = (1..=MAX_HISTORY as u32).map(|id| Notification { id, ..Default::default() }).collect();
        history.push(Notification { id: 1, transient: true, time: 1, ..Default::default() });
        let restored = parse(&serde_json::to_string(&history).unwrap()).unwrap();
        assert_eq!(restored.len(), MAX_HISTORY);
        assert!(restored.iter().zip(&history).all(|(n, old)| !n.transient && n.id == old.id));
    }

    #[test]
    fn legacy_ids_wrap_without_colliding_with_restored_entries() {
        let list = parse(r#"[{"id":4294967295},{"id":1},{},{}]"#).unwrap();
        assert_eq!(list.iter().map(|n| n.id).collect::<Vec<_>>(), [u32::MAX, 1, 2, 3]);
    }

    #[test]
    fn the_newest_owner_keeps_a_repeated_id_even_at_wraparound() {
        let list = parse(r#"[{"id":7,"time":1},{"id":7,"time":3},{"id":4294967295},{"id":1},{}]"#).unwrap();
        assert_eq!(list.iter().map(|n| n.id).collect::<Vec<_>>(), [7, 2, u32::MAX, 1, 3]);
    }

    #[test]
    fn unreadable_histories_are_distinct_from_an_empty_history() {
        assert!(parse("[").is_none());
        assert!(parse(r#"["bad"]"#).is_none());
        assert!(parse("[]").unwrap().is_empty());
    }

    #[test]
    fn iso8601_times_land_where_they_should() {
        // The epoch itself, and a day the calendar arithmetic has to get
        // right: 2000 is a leap year, 1900 was not.
        assert_eq!(parse_iso8601("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(parse_iso8601("2000-03-01T00:00:00Z"), Some(951_868_800_000));
        // Milliseconds are kept.
        assert_eq!(parse_iso8601("1970-01-01T00:00:00.250Z"), Some(250));
        // An offset is applied, not ignored: 01:00+01:00 is midnight UTC.
        assert_eq!(parse_iso8601("1970-01-01T01:00:00+01:00"), Some(0));
        assert_eq!(parse_iso8601("1969-12-31T23:00:00-01:00"), Some(0));
        // Nonsense is nothing, not a panic.
        assert_eq!(parse_iso8601("not a date"), None);
    }
}
