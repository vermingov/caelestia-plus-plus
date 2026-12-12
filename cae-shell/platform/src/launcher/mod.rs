//! Application index, search, actions and control socket for every launcher host.

mod actions;
pub mod apps;
mod calc;
pub mod config;
mod control;
pub mod icons;
mod modes;
mod results;
pub mod schemes;
mod search;
mod usage;
pub mod variants;
pub mod wallpapers;
mod watch;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::paths::{self, Revision, revision};

pub use control::{Control, already_running, listen, send_control, socket_path};
pub use results::{Entry, Results, Search};

const FULL_REFRESH: Duration = Duration::from_secs(60);

/// The files which determined the last successful index.
/// Application edits have their own inotify watcher. Directory stamps also
/// cover paths that did not exist when the watcher started.
pub struct Sources {
    checked: Instant,
    history: PathBuf,
    files: Vec<(PathBuf, Option<Revision>)>,
}

impl Sources {
    fn new(shell: &Path, state: &Path) -> Self {
        let mut sources = Self { checked: Instant::now(), history: state.join("launcher-usage.json"), files: Vec::new() };
        sources.remember(shell);
        sources.remember(&state.join("wallpaper/path.txt"));
        sources.remember(&state.join("scheme.json"));
        if let Some(dir) = shell.parent().and_then(Path::parent) {
            sources.remember(&dir.join("dconf/user"));
        }
        sources
    }

    fn remember(&mut self, path: &Path) {
        self.files.push((path.to_owned(), revision(path)));
    }

    /// The CLI also owns packaged schemes outside the user state directory.
    /// Recheck those periodically on close, without a timer while idle.
    fn changed(&self) -> bool {
        self.checked.elapsed() >= FULL_REFRESH || self.files.iter().any(|(path, was)| revision(path) != *was)
    }

    /// A second launcher can write history. Our own launches already updated
    /// the live scores and the stamp, so skip their reads too.
    fn updated_history(&self, current: Option<Revision>) -> Option<usage::Usage> {
        (current != revision(&self.history)).then(|| usage::Usage::load(&self.history))
    }

    /// Called by the close worker in each host. Build outside the lock and
    /// skip the swap if an install or launch changed the live index meanwhile.
    pub fn refresh(&mut self, shared: &Mutex<Launcher>, warm: bool) {
        let Ok((version, history)) = shared.lock().map(|index| (index.revision, index.usage.revision)) else { return };
        if !self.changed() {
            if let Some(fresh) = self.updated_history(history)
                && let Ok(mut index) = shared.lock()
                && index.revision == version
            {
                let old = std::mem::replace(&mut index.usage, fresh);
                drop(index);
                drop(old);
            }
            return;
        }
        let (mut fresh, mut next) = Launcher::tracked();
        let full = self.checked.elapsed() >= FULL_REFRESH;
        if full && warm {
            fresh.warm();
        }
        let Ok(mut index) = shared.lock() else { return };
        if index.revision != version {
            return;
        }
        if !full {
            // Config changes should neither discard cached files nor extend
            // the lifetime of a miss for a newly installed icon.
            next.checked = self.checked;
            fresh.icons.take_cache(&mut index.icons);
        }
        let old = std::mem::replace(&mut *index, fresh);
        drop(index);
        drop(old);
        *self = next;
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn bar_preferences_do_not_rebuild_the_index_but_launcher_settings_do() {
        let dir = std::env::temp_dir().join(format!("cae-settings-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let shell = dir.join("shell.json");
        let prefs = dir.join("prefs.json");
        let sources = Sources::new(&shell, &dir);
        std::fs::write(&prefs, r#"{"barLogoShow":false}"#).unwrap();
        assert!(!sources.changed());
        std::fs::write(&shell, r#"{"launcher":{"actionPrefix":"/"}}"#).unwrap();
        assert!(sources.changed());
        let next = Sources::new(&shell, &dir);
        assert!(!next.changed());
        std::fs::remove_file(shell).unwrap();
        assert!(next.changed());
        std::fs::remove_file(prefs).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn external_launches_refresh_only_history_and_our_own_writes_need_no_reload() {
        let dir = std::env::temp_dir().join(format!("cae-history-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let sources = Sources::new(&dir.join("shell.json"), &dir);
        let mut local = usage::Usage::load(&sources.history);
        assert!(sources.updated_history(local.revision).is_none());
        local.record("local");
        assert!(sources.updated_history(local.revision).is_none());
        let mut other = usage::Usage::load(&sources.history);
        other.record("other");
        assert!(!sources.changed());
        let reloaded = sources.updated_history(local.revision).unwrap();
        assert!(reloaded.score("local") > 0 && reloaded.score("other") > 0);
        assert!(sources.updated_history(reloaded.revision).is_none());
        std::fs::remove_file(&sources.history).unwrap();
        let cleared = sources.updated_history(reloaded.revision).unwrap();
        assert_eq!(cleared.score("other"), 0);
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn existing_and_missing_wallpaper_directories_are_tracked() {
        let mut sources = Sources { checked: Instant::now(), history: PathBuf::new(), files: Vec::new() };
        let dir = std::env::temp_dir().join(format!("cae-index-{}", std::process::id()));
        assert!(wallpapers::scan(&dir, &mut |path| sources.remember(path)).is_empty());
        assert!(!sources.changed());
        let child = dir.join("child");
        std::fs::create_dir_all(&child).unwrap();
        assert!(sources.changed());
        sources.files.clear();
        wallpapers::scan(&dir, &mut |path| sources.remember(path));
        assert_eq!(sources.files.len(), 2);
        assert!(!sources.changed());
        std::fs::remove_dir(&child).unwrap();
        assert!(sources.changed());
        std::fs::remove_dir(dir).unwrap();
    }
}

pub struct Launcher {
    revision: u64,
    apps: Vec<apps::App>,
    usage: usage::Usage,
    icons: icons::Icons,
    config: config::Config,
    schemes: Vec<schemes::Scheme>,
    wallpapers: Vec<wallpapers::Wallpaper>,
    /// What is set now, so the lists can mark it.
    current_scheme: String,
    current_variant: String,
    current_wallpaper: String,
}

impl Launcher {
    /// Reads everything the launcher lists: the desktop entries, the usage
    /// counts, the schemes, the wallpapers. Hundreds of milliseconds of disk
    /// and of other programs' output, so never on a thread that draws.
    pub fn new() -> Launcher {
        Self::tracked().0
    }

    pub fn tracked() -> (Launcher, Sources) {
        let mut sources = Sources::new(&config::path(), &paths::state_dir_for(paths::home()));
        for dir in apps::application_dirs() {
            sources.remember(&dir);
        }
        let config = config::Config::load();
        let current_wallpaper = wallpapers::current().unwrap_or_default();
        if !current_wallpaper.is_empty() {
            sources.remember(Path::new(&current_wallpaper));
        }
        let (current_scheme, current_variant) = schemes::current();
        let index = Launcher {
            revision: 0,
            apps: apps::load(),
            usage: usage::Usage::load(&sources.history),
            icons: icons::Icons::new(),
            schemes: schemes::load(),
            wallpapers: wallpapers::scan(&config.wallpaper_dir, &mut |dir| sources.remember(dir)),
            current_wallpaper,
            current_scheme,
            current_variant,
            config,
        };
        (index, sources)
    }
}

impl Default for Launcher {
    fn default() -> Launcher {
        Launcher::new()
    }
}

/// The desktop entries as just read from disk, on their way into a launcher.
///
/// Opaque, and its own step, so that the reading can be done by whoever
/// noticed the change and the launcher is only held for the swap: a keystroke
/// is never waiting behind a directory walk.
pub struct Apps(Vec<apps::App>);

impl Apps {
    pub fn load() -> Apps {
        Apps(apps::load())
    }
}

impl Launcher {
    /// Finds every application's icon now, so that no search has to.
    ///
    /// For whoever builds a launcher away from the thread that draws: there
    /// it is a fraction of a second nobody is waiting for, and left until the
    /// launcher opens it is the same fraction of a second between the key and
    /// the first frame.
    pub fn warm(&self) {
        for app in &self.apps {
            let _ = self.icons.resolve(&app.icon);
        }
    }

    /// A new app brings new icons with it, and a name that resolved to
    /// nothing before is exactly the name that has a file now, so the
    /// negative results cached against it have to go as well.
    pub fn take_apps(&mut self, fresh: Apps) {
        self.icons.forget();
        self.apps = fresh.0;
        self.revision = self.revision.wrapping_add(1);
    }
}

/// Blocks, calling `changed` whenever a directory desktop entries live in
/// has changed and gone quiet again.
pub fn watch_applications(changed: impl FnMut()) -> Result<(), String> {
    watch::watch_dirs(apps::application_dirs(), changed)
}

/// A calculator answer can outlive the index lock while wl-copy reads it.
#[must_use]
pub enum Activation {
    /// New search text, or empty to close.
    Next(String),
    Copy { request: u64, answer: String },
}

impl Activation {
    fn calculator(query: &str, answer: String) -> Self {
        if answer.is_empty() {
            Self::Next(query.to_owned())
        } else {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            Self::Copy { request: NEXT.fetch_add(1, Ordering::Relaxed), answer }
        }
    }

    /// Run on a worker after releasing the launcher lock.
    pub fn finish(self) -> String {
        match self {
            Self::Next(text) => text,
            Self::Copy { request, answer } => {
                write_in_order(request, || copy_to_clipboard(&answer));
                String::new()
            }
        }
    }
}

impl Launcher {
    /// What Enter does to the chosen row.
    pub fn activate(&mut self, query: &str, id: String) -> Activation {
        let (mode, _) = modes::parse(query, &self.config);

        match mode {
            modes::Mode::Apps => {
                if let Some(entry) = self.apps.iter().find(|a| a.id == id) {
                    let command = if entry.terminal {
                        format!("{} -e {}", self.config.terminal.join(" "), entry.exec)
                    } else {
                        entry.exec.clone()
                    };
                    // On the graphics card it was given, if it was given one.
                    spawn_detached(&id, &format!("{}{command}", crate::gpus::launch_prefix(&id)));
                    self.usage.record(&id);
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            modes::Mode::Actions => {
                let config = &self.config;
                if let Some(action) = config.usable_actions().into_iter().find(|a| a.name == id)
                    && let actions::Outcome::Autocomplete(text) = actions::run(action, config)
                {
                    return Activation::Next(text);
                }
            }
            modes::Mode::Calc => return Activation::calculator(query, id),
            modes::Mode::Scheme => {
                if let Some((name, flavour)) = id.split_once('/') {
                    schemes::apply(name, flavour);
                }
            }
            modes::Mode::Variant => schemes::apply_variant(&id),
            modes::Mode::Wallpaper => wallpapers::set(&id),
        }
        Activation::Next(String::new())
    }

    /// Opens a calculation in a real calculator, which is the one thing a
    /// one-line answer cannot do. False when there was nothing to open.
    pub fn open_in_calculator(&self, expression: &str) -> bool {
        let Some(argv) = calc::interactive(&self.config.terminal, expression) else { return false };
        crate::children::launch("qalc", &argv);
        true
    }
}

#[test]
fn calculator_defers_copy_and_keeps_unanswered_queries_open() {
    let query = "/calc 1/3";
    assert_eq!(Activation::calculator(query, String::new()).finish(), query);
    let earlier = Activation::calculator(query, "0.333…".to_owned());
    let later = Activation::calculator("/calc 2+2", "4".to_owned());
    let mut copied = Vec::new();
    for action in [later, earlier] {
        let Activation::Copy { request, answer } = action else { panic!("expected an answer") };
        write_in_order(request, || copied.push(answer));
    }
    assert_eq!(copied, ["4"]);
}

// Workers can start out of order. Serialize only writers and drop a stale
// request if a newer answer has already taken clipboard ownership.
fn write_in_order(request: u64, write: impl FnOnce()) {
    static LAST: Mutex<u64> = Mutex::new(0);
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if request > *last {
        *last = request;
        write();
    }
}

fn copy_to_clipboard(text: &str) {
    use std::io::Write;
    use std::process::Stdio;

    let Ok(mut child) = std::process::Command::new("wl-copy").stdin(Stdio::piped()).spawn() else {
        return;
    };
    if let Some(stdin) = child.stdin.as_mut() {
        let _ = stdin.write_all(text.as_bytes());
    }
    let _ = child.wait();
}

/// Out of this process's tree and out of its service: the launcher hides
/// immediately, and nothing it starts should die with it. `name` is what the
/// app is, for the scope it runs in.
fn spawn_detached(name: &str, command: &str) {
    crate::children::launch(name, &["sh", "-c", command]);
}
