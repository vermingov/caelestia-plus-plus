//! Process-wide feed workers. Monitor changes only replace the affected windows.

use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use cae_platform::{guards, hypr, logo, media, services, system, tray};
use tauri::{AppHandle, Emitter, Manager};

use crate::{Outputs, launcher, notifs, spectrum, windows};

pub(super) fn start(app: &AppHandle, outputs: Vec<String>) {
    watch_hyprland(app.clone(), outputs);
    sample_system(app.clone());
    sample_services(app.clone());
    watch_tray(app.clone());
    watch_config(app.clone());
    watch_media(app.clone());
    watch_notifs(app);
}

/// GDK can reorder its monitors without any output joining or leaving.
fn outputs_changed(previous: &[String], current: &[String]) -> bool {
    previous.len() != current.len() || (previous != current && current.iter().any(|name| !previous.contains(name)))
}

fn watch_hyprland(app: AppHandle, mut outputs: Vec<String>) {
    thread::spawn(move || {
        let mut view = None;
        hypr::watch(move |mut state| {
            if view.as_ref().is_some_and(|before| *before != state.view) {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || launcher::close_if_open(&handle));
            }
            // Both fields are skipped by the wire format.
            view = Some(std::mem::take(&mut state.view));
            if outputs_changed(&outputs, &state.outputs) {
                outputs = std::mem::take(&mut state.outputs);
                windows::refresh(&app);
            }
            let _ = app.emit("hypr", state);
        });
    });
}

/// The readouts, once a second, and the volume the moment it moves.
fn sample_system(app: AppHandle) {
    thread::spawn(move || {
        system::watch(|snapshot| {
            let _ = app.emit("system", snapshot);
            true
        });
    });
}

/// The visualiser, on its own thread because it blocks on a pipe of audio.
///
/// Frames are emitted as they come, but only while something is playing: the
/// analyser sends one flat frame when sound stops and then nothing at all, so
/// a quiet desktop repaints nothing.
fn watch_spectrum(app: AppHandle, wanted: spectrum::Wanted) {
    thread::spawn(move || {
        spectrum::watch(&wanted, |bars, live| {
            let _ = app.emit("spectrum", (bars, live));
        });
    });
}

/// What is playing, over MPRIS.
fn watch_media(app: AppHandle) {
    thread::spawn(move || {
        media::watch(|now_playing| {
            let _ = app.emit("media", now_playing);
        });
    });
}

/// Re-reads the settings when somebody changes them.
///
/// Everything the bar draws from config — the mark, the entry list, the bar's
/// own options — used to be read once at startup and never again, so turning
/// the logo off in Settings wrote the preference and changed nothing on
/// screen until the bar was restarted.
fn watch_config(app: AppHandle) {
    thread::spawn(move || {
        let mut last = logo::stamp();
        let wanted = spectrum::Wanted::new(false);
        let configure = |layout: &logo::Layout| {
            wanted.set_fps(layout.visualiser.fps);
            wanted.set(layout.entries.iter().any(|entry| entry == "visualiser"));
        };
        configure(&logo::layout());
        watch_spectrum(app.clone(), wanted.clone());
        loop {
            thread::sleep(Duration::from_secs(2));
            let now = logo::stamp();
            if now == last {
                continue;
            }
            last = now;
            let settings = logo::bar_settings();
            configure(&settings.2);
            let _ = app.emit("config", settings);
        }
    });
}

/// Send history to the centre, popups to the other pages and badges to bars.
/// Snapshot the registered labels without copying every webview handle
/// or retaining the display mutex while emitting into a page.
fn watch_notifs(app: &AppHandle) {
    let handle = app.clone();
    app.state::<notifs::Notifs>().on_change(move |feed| {
        let labels = handle.state::<Mutex<Outputs>>().lock()
            .map(|outputs| outputs.0.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        let summary = notifs::Summary::of(feed);
        let mut popups = None;
        for label in &labels {
            let _ = if let Some(output) = notifs::window::output(label) {
                let page = notifs::surface_feed(feed, output, &mut popups);
                handle.emit_to(label.as_str(), "notifs", page)
            } else {
                handle.emit_to(label.as_str(), "notifs-summary", &summary)
            };
        }
    });
}

/// The tray, on its own thread because it holds a DBus connection open.
/// This bar is always the desktop's, so it is always the tray's watcher too.
fn watch_tray(app: AppHandle) {
    thread::spawn(move || {
        tray::watch(true, |items| {
            let _ = app.emit("tray", items.as_ref());
        });
    });
}

fn sample_services(app: AppHandle) {
    thread::spawn(move || {
        services::watch(&app.state::<guards::Watcher>(), None, |snapshot| {
            let _ = app.emit("services", snapshot);
            true
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swapping_a_display_is_a_change_but_reordering_is_not() {
        let start = ["A".to_owned(), "B".to_owned()];
        assert!(!outputs_changed(&start, &start));
        assert!(!outputs_changed(&start, &["B".into(), "A".into()]));
        assert!(outputs_changed(&start, &["A".into(), "C".into()]));
        assert!(outputs_changed(&start, &["A".into()]));
        assert!(outputs_changed(&[], &start));
    }
}
