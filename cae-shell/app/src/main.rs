//! cae: the Caelestia++ shell.
//!
//! One process and no web engine, and nothing of anybody else's shell under
//! it. The bar is a layer surface fifty pixels tall; everything else it shows
//! is a window of its own that exists only while it is on screen.

mod actions;
mod assets;
mod awake;
mod background;
mod card;
mod clock;
mod desk;
mod door;
mod ease;
mod battery;
mod feeds;
mod idle;
mod ours;
mod say;
mod setup;
mod theme;
mod ui;

use cae_core::commands;
use gpui::App;
use gpui_platform::application;

/// Has glibc give memory back when the shell is done with it.
///
/// It makes up to eight heap arenas per core and each keeps its own cache of
/// freed pages, so a process with a handful of busy threads on a sixteen-core
/// machine retains far more than it uses: two is plenty.
///
/// And it learns. Anything large is given pages of its own, which go back to
/// the kernel when it is freed; but free one such and glibc raises what it
/// counts as large, up to 32 MB, and the next picture opened is carved out of
/// the heap instead, which does not shrink again. A wallpaper opened up is
/// fifty megabytes for a quarter of a second, and the shell was that much
/// bigger for the rest of the day. Saying what large is stops it learning.
fn tame_the_heap() {
    const LARGE: libc::c_int = 256 * 1024;
    // SAFETY: `mallopt` is thread-safe and this runs before any thread is
    // started; a failed call changes nothing.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE);
    }
}

/// Puts the directory this was installed in at the front of the PATH that
/// everything it starts is given, when the session left it off.
///
/// The shell's own programs are installed beside it — `caelestia`,
/// `caelestia-tools` — and it runs them by name. A Hyprland started from a
/// display manager hands on a PATH without ~/.local/bin, and a systemd user
/// service is given systemd's, which never had it. So the easter-egg watcher
/// could not be found, the old script standing in for it could not find the
/// shell to knock on either, and typing the word did nothing at all. Where a
/// packaged `caelestia` is installed too, it was that one that ran, not the
/// one built with this shell. The QML shell looked in ~/.local/bin before
/// PATH for the same reason.
///
/// Only where it is missing altogether: a PATH that has it somewhere is the
/// user's, in the order they chose.
fn find_our_own_first() {
    let Some(home) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf)) else {
        return;
    };
    let Some(path) = with_first(std::env::var_os("PATH").as_deref(), &home) else { return };
    // SAFETY: called before any thread is started, so nothing can be reading
    // the environment while it changes.
    unsafe { std::env::set_var("PATH", path) };
}

/// `path` with `home` in front of it, or nothing when there is nothing to
/// change. An empty or missing PATH is left alone: the lookup falls back to
/// the system's own directories then, and a PATH of just `home` would lose
/// them.
fn with_first(path: Option<&std::ffi::OsStr>, home: &std::path::Path) -> Option<std::ffi::OsString> {
    let path = path.filter(|path| !path.is_empty())?;
    if std::env::split_paths(path).any(|entry| entry == home) {
        return None;
    }
    std::env::join_paths(std::iter::once(home.to_path_buf()).chain(std::env::split_paths(path))).ok()
}

/// Makes sure this is the only cae serving the desktop, and exits if not.
///
/// Two of them is two bars reserving two strips, and the second taking the
/// sockets the first is listening on: the launcher key and the notification
/// bridge would go to whichever started last, and the first would never know.
/// The lock is the kernel's, so it goes when the process does, however it
/// went, and there is never a stale one to clear.
///
/// The service skips retries for exit 3 only when another shell owns the
/// lock. Other errors still get the usual restart policy.
fn be_the_only_one() -> std::fs::File {
    let path = commands::path("cae-shell.lock");
    match commands::try_lock(&path) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            eprintln!("cae: another cae-shell is already this desktop's shell");
            std::process::exit(3);
        }
        Err(error) => {
            eprintln!("cae: cannot lock {}: {error}", path.display());
            std::process::exit(1);
        }
    }
}

fn main() {
    // Words for the shell that is running, rather than a shell to start.
    let words: Vec<String> = std::env::args().skip(1).collect();
    if door::is_knock(&words) {
        if door::knock(&words) {
            return;
        }
        eprintln!("cae: no shell is running to hear that");
        std::process::exit(1);
    }

    find_our_own_first();
    say::start();
    tame_the_heap();
    cae_core::children::die_with_the_shell();

    // `--preview` draws the bar under the one that is in use, over everything
    // and reserving nothing, and leaves the notification service alone: a way
    // to look at a build next to the shell that is actually running.
    let preview = words.iter().any(|arg| arg == "--preview");
    // Held for as long as the process lives. A preview is there to be run
    // beside the real one, so it neither asks nor holds.
    let _only = (!preview).then(be_the_only_one);

    application().with_assets(assets::Assets).run(move |cx: &mut App| {
        assets::install_fonts(cx);
        ui::field::bind_keys(cx);
        ui::launcher::bind_keys(cx);
        ui::popout::bind_keys(cx);
        ui::settings::bind_keys(cx);
        ui::session::bind_keys(cx);
        ui::picker::bind_keys(cx);
        ui::guard::bind_keys(cx);
        ui::security::bind_keys(cx);
        ui::features::bind_keys(cx);
        ui::lock::bind_keys(cx);
        setup::bind_keys(cx);

        let feeds = feeds::Feeds::start(cx, !preview);
        cx.set_global(feeds.clone());
        cx.set_global(actions::Desk { server: feeds.server.clone(), serving: feeds.serving });
        let screens = ui::screen::keep(cx, &feeds);
        ui::launcher::Launchers::start(cx, &feeds);
        let answers = door::open(cx);
        ui::bar::keep_on_every_output(cx, &screens, &feeds, preview);
        // A shell that is only being looked at has no notifications of its
        // own to show: they are the other one's, on the other one's surfaces.
        if !preview {
            ui::notifs::keep_on_every_output(cx, &screens, &feeds);
        }
        // What opens by itself, when an edge is reached for or a level
        // changes, belongs to the shell that answers for the desktop: one
        // started beside it to be looked at would open a second of each.
        if answers {
            ui::dashboard::keep_on_every_output(cx, &screens, &feeds);
            ui::osd::keep_on_every_output(cx, &screens, &feeds);
            ui::utilities::keep(cx, &screens, &feeds);
            background::keep(cx, &screens, &feeds);
            idle::keep(cx, &feeds);
            battery::keep(cx, &feeds);
            setup::keep(cx);
            ui::guard::keep(cx, &feeds);
            ui::security::keep(cx, &feeds);
            ui::features::keep(cx);
            // What was on when the shell last ran: the lid holder is a
            // process, and a process does not survive a restart.
            std::thread::spawn(cae_core::features::resume);
            // The watcher that knocks when somebody types the word for it.
            ui::eggs::watch();
        }
    });
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::Path;

    use super::*;

    const HOME: &str = "/home/someone/.local/bin";

    fn first(path: &str) -> Option<String> {
        with_first(Some(OsStr::new(path)), Path::new(HOME)).map(|path| path.to_string_lossy().into_owned())
    }

    #[test]
    fn only_a_held_lock_counts_as_another_shell() {
        let dir = std::env::temp_dir().join(format!("cae-shell-lock-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("test.lock");
        let owner = commands::try_lock(&path).unwrap().unwrap();
        assert!(commands::try_lock(&path).unwrap().is_none());
        drop(owner);
        assert!(commands::try_lock(&path).unwrap().is_some());
        assert!(commands::try_lock(&dir).is_err());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_session_without_it_is_given_it_first() {
        // What a systemd user service is handed on a display-manager session.
        assert_eq!(first("/usr/local/bin:/usr/bin").as_deref(), Some("/home/someone/.local/bin:/usr/local/bin:/usr/bin"));
    }

    #[test]
    fn a_path_that_has_it_anywhere_is_left_in_its_own_order() {
        assert_eq!(first("/home/someone/.local/bin:/usr/bin"), None);
        assert_eq!(first("/usr/bin:/home/someone/.local/bin"), None);
        assert_eq!(first("/usr/bin:/home/someone/.local/bin/"), None, "a trailing slash is the same directory");
    }

    #[test]
    fn no_path_is_not_made_into_a_path_of_one() {
        assert_eq!(first(""), None);
        assert_eq!(with_first(None, Path::new(HOME)), None);
    }
}
