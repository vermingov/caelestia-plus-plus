//! Tauri commands and windows for the shared notification server.

pub mod commands;
pub mod window;

pub use cae_platform::notifs::{Feed, Notifs, Summary, reason, start};

/// Only the open centre displays history. Other surfaces share a single
/// snapshot of all popups, including those waiting behind visible toasts.
pub(super) fn surface_feed<'a>(feed: &'a Feed, output: &str, popups: &'a mut Option<Feed>) -> &'a Feed {
    if !feed.centre.is_empty() && feed.centre == output {
        return feed;
    }
    popups.get_or_insert_with(|| Feed {
        list: feed.list.iter().filter(|n| n.popup).cloned().collect(),
        ..feed.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cae_platform::notifs::Notification;
    use std::sync::Arc;

    #[test]
    fn history_follows_the_exact_output_and_all_waiting_toasts_survive() {
        let mut feed = Feed {
            list: (0..8)
                .map(|id| Arc::new(Notification { id, popup: id != 3, ..Default::default() }))
                .collect(),
            unseen: 6,
            ..Default::default()
        };
        let mut popups = None;
        let first = surface_feed(&feed, "", &mut popups);
        assert_eq!(first.list.iter().map(|n| n.id).collect::<Vec<_>>(), [0, 1, 2, 4, 5, 6, 7]);
        assert_eq!(first.unseen, 6);
        let list = first.list.clone();
        assert!(Arc::ptr_eq(&list, &surface_feed(&feed, "DP-1", &mut popups).list));

        feed.centre = "DP-1".into();
        let mut popups = None;
        assert!(Arc::ptr_eq(&feed.list, &surface_feed(&feed, "DP-1", &mut popups).list));
        assert_eq!(surface_feed(&feed, "DP-10", &mut popups).list.len(), 7);
        assert_eq!(window::output(&window::label("notifs-DP-1")), Some("notifs-DP-1"));
        assert_eq!(window::output("bar-notifs-DP-1"), None);
    }
}
