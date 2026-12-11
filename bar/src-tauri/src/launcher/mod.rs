//! The application launcher, as a window of the bar.
//!
//! It was its own process until it moved in here. Nothing about the launcher
//! needed a process of its own — it shares no state with the bar and talks to
//! it only through the socket below — but a Tauri app is a GTK main loop, a
//! WebKit network process and a Rust binary before it draws anything, and
//! running a second one cost ninety megabytes to duplicate machinery the bar
//! already had. The window is still a layer surface of its own, still built
//! at startup and shown and hidden, and the socket still answers `--toggle`
//! from a keybind, so nothing outside this module can tell the difference.
//!
//! What it does not get back is a web process: WebKit gives every webview one
//! of those and ignores `set_process_model`, so the launcher's DOM still
//! costs what it always did.

mod actions;
pub mod apps;
mod calc;
pub mod config;
pub mod icons;
mod modes;
pub mod schemes;
mod search;
mod usage;
pub mod variants;
pub mod wallpapers;
mod watch;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

#[cfg(feature = "tauri-ui")]
use std::sync::Mutex;

use serde::Serialize;
#[cfg(feature = "tauri-ui")]
use tauri::{AppHandle, Emitter, Manager, State};

/// The files which determined a native launcher's last successful index.
/// Application edits have their own inotify watcher. Directory stamps also
/// cover paths that did not exist when the watcher started.
pub struct Sources {
    checked: Instant,
    settings: Vec<Option<SystemTime>>,
    files: Vec<(PathBuf, Option<SystemTime>)>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

impl Sources {
    fn remember(&mut self, path: &Path) {
        self.files.push((path.to_owned(), modified(path)));
    }

    /// The CLI also owns packaged schemes outside the user state directory.
    /// Recheck those periodically on close, without a timer while idle.
    pub fn changed(&self) -> bool {
        self.checked.elapsed() >= Duration::from_secs(60)
            || self.settings != crate::logo::stamp()
            || self.files.iter().any(|(path, was)| modified(path) != *was)
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn existing_and_missing_wallpaper_directories_are_tracked() {
        let mut sources = Sources { checked: Instant::now(), settings: crate::logo::stamp(), files: Vec::new() };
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
        let mut sources = Sources { checked: Instant::now(), settings: crate::logo::stamp(), files: Vec::new() };
        for dir in apps::application_dirs() {
            sources.remember(&dir);
        }
        let config_path = config::path();
        if let Some(dir) = config_path.parent().and_then(Path::parent) {
            sources.remember(&dir.join("dconf/user"));
        }
        let config = config::Config::load();
        let current_wallpaper = wallpapers::current().unwrap_or_default();
        if !current_wallpaper.is_empty() {
            sources.remember(Path::new(&current_wallpaper));
        }
        let (current_scheme, current_variant) = schemes::current();
        let index = Launcher {
            apps: apps::load(),
            usage: usage::Usage::load(),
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
    #[cfg_attr(feature = "tauri-ui", allow(dead_code))]
    pub fn warm(&self) {
        for app in &self.apps {
            let _ = self.icons.resolve(&app.icon);
        }
    }

    /// Keeps what the launcher this one replaces had found out about icons.
    #[cfg_attr(feature = "tauri-ui", allow(dead_code))]
    pub fn inherit_icons(&self, old: &Launcher) {
        self.icons.inherit(&old.icons);
    }

    /// A new app brings new icons with it, and a name that resolved to
    /// nothing before is exactly the name that has a file now, so the
    /// negative results cached against it have to go as well.
    pub fn take_apps(&mut self, fresh: Apps) {
        self.icons.forget();
        self.apps = fresh.0;
    }
}

/// Blocks, calling `changed` whenever a directory desktop entries live in
/// has changed and gone quiet again.
pub fn watch_applications(changed: impl FnMut()) -> Result<(), String> {
    watch::watch_dirs(apps::application_dirs(), changed)
}

/// One row, whatever mode produced it. The front end draws by `kind` — an
/// app has an icon file, a scheme has swatches, a glyph-based row has a
/// Material icon name — so one list component covers every mode.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// What activating this row acts on.
    pub id: String,
    pub name: String,
    pub comment: String,
    /// Absolute path to an icon file, for app rows.
    pub icon: String,
    /// A Material Symbols name, for rows without a file icon.
    pub glyph: String,
    /// `rrggbb` strip, for scheme rows.
    pub swatches: Vec<String>,
    /// The image to show, for wallpaper rows.
    pub preview: String,
    /// The label at the right end: the kind of thing this row is.
    pub trailing: String,
    /// Marked in the list: a favourite app, the scheme already in use.
    pub marked: bool,
    /// What Tab puts in the field. Empty means the name, which is right for
    /// an app; a row reached through a prefix completes to the prefixed form
    /// so that tabbing keeps you inside the mode you are in.
    pub completion: String,
}

impl Default for Entry {
    fn default() -> Entry {
        Entry {
            id: String::new(),
            completion: String::new(),
            name: String::new(),
            comment: String::new(),
            icon: String::new(),
            glyph: String::new(),
            swatches: Vec::new(),
            preview: String::new(),
            trailing: String::new(),
            marked: false,
        }
    }
}

/// Everything the front end needs to draw one keystroke's worth of launcher.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Results {
    /// The mode's own name, so the UI can lay wallpapers out as a grid.
    pub mode: String,
    /// How many rows to show before the list scrolls, from the shell's config.
    pub max_shown: usize,
    /// The heading over the list.
    pub label: String,
    /// What Enter will do.
    pub action: String,
    pub entries: Vec<Entry>,
}

/// Ranks whatever the current mode lists against the query.
///
/// Every mode goes through here on every keystroke: ranking a thousand apps
/// takes a few hundred microseconds, and a launcher that lags the keyboard is
/// the one thing it may not do.
impl Launcher {
    pub fn search(&self, query: &str) -> Results {
        let mut results = self.search_without_previews(query);
        if results.mode == "wallpapers" {
            for entry in &mut results.entries {
                entry.preview = wallpapers::preview_for(&entry.id);
            }
        }
        results
    }

    /// The native launcher requests only visible thumbnails in the background.
    /// Ranking wallpapers must not hash the entire result set on each key.
    pub fn search_without_previews(&self, query: &str) -> Results {
        let (mode, argument) = modes::parse(query, &self.config);

        let entries = match mode {
            modes::Mode::Apps => app_entries(self, argument),
            modes::Mode::Actions => action_entries(self, argument),
            modes::Mode::Calc => calc_entries(argument),
            modes::Mode::Scheme => scheme_entries(self, argument),
            modes::Mode::Variant => variant_entries(self, argument),
            modes::Mode::Wallpaper => wallpaper_entries(self, argument),
        };

        Results {
            max_shown: self.config.launcher.max_shown.clamp(3, 20),
            mode: mode.name().to_string(),
            label: mode.label().to_string(),
            action: mode.action().to_string(),
            entries,
        }
    }
}

#[cfg(feature = "tauri-ui")]
#[tauri::command]
pub fn search(query: String, state: State<'_, Mutex<Launcher>>) -> Results {
    state.lock().expect("the launcher state is not poisoned").search(&query)
}

fn app_entries(launcher: &Launcher, query: &str) -> Vec<Entry> {
    let hidden = &launcher.config.launcher.hidden_apps;
    let favourites = &launcher.config.launcher.favourite_apps;

    search::rank(&launcher.apps, query, &launcher.usage)
        .into_iter()
        .filter(|app| !config::matches_any(hidden, &app.id))
        // The list is capped before it is serialised: sending a thousand
        // entries per keystroke over the IPC bridge is what makes a launcher
        // feel slow, and nobody scrolls that far.
        .take(64)
        .map(|app| Entry {
            id: app.id.clone(),
            name: app.name.clone(),
            comment: app.comment.clone(),
            icon: launcher.icons.resolve(&app.icon).unwrap_or_default(),
            trailing: "Application".to_string(),
            marked: config::matches_any(favourites, &app.id),
            ..Entry::default()
        })
        .collect()
}

fn action_entries(launcher: &Launcher, query: &str) -> Vec<Entry> {
    let needle = query.trim().to_lowercase();
    let prefix = &launcher.config.launcher.action_prefix;
    launcher
        .config
        .usable_actions()
        .into_iter()
        .filter(|action| {
            needle.is_empty()
                || action.name.to_lowercase().contains(&needle)
                || action.description.to_lowercase().contains(&needle)
        })
        .map(|action| Entry {
            // An action that leads somewhere completes to where it leads, so
            // tabbing `>sch` puts you in `>scheme ` with the name still to
            // type; one that just runs completes to its own name.
            completion: match action.command.as_slice() {
                [verb, target, ..] if verb == "autocomplete" => format!("{prefix}{target} "),
                _ => format!("{prefix}{}", action.name),
            },
            id: action.name.clone(),
            name: action.name.clone(),
            comment: action.description.clone(),
            glyph: action.icon.clone(),
            trailing: if action.dangerous { "Dangerous".into() } else { "Command".into() },
            ..Entry::default()
        })
        .collect()
}

/// One row, which is the answer. Enter copies it; the row also offers opening
/// the expression in a real calculator.
fn calc_entries(expression: &str) -> Vec<Entry> {
    let (name, id) = match calc::evaluate(expression) {
        Some(answer) => answer,
        None => (
            if expression.trim().is_empty() {
                "Type an expression to calculate".to_string()
            } else {
                "Calculating…".to_string()
            },
            String::new(),
        ),
    };
    vec![Entry {
        id,
        marked: calc::is_error(&name),
        name,
        glyph: "function".to_string(),
        comment: expression.trim().to_string(),
        trailing: "Calculator".to_string(),
        ..Entry::default()
    }]
}

fn scheme_entries(launcher: &Launcher, query: &str) -> Vec<Entry> {
    let needle = query.trim().to_lowercase();
    let prefix = &launcher.config.launcher.action_prefix;
    launcher
        .schemes
        .iter()
        .filter(|scheme| needle.is_empty() || scheme.haystack.contains(&needle))
        .map(|scheme| {
            let full = format!("{} {}", scheme.name, scheme.flavour);
            Entry {
                completion: format!("{prefix}scheme {} {}", scheme.name, scheme.flavour),
                id: format!("{}/{}", scheme.name, scheme.flavour),
                name: capitalise(&scheme.name),
                comment: capitalise(&scheme.flavour),
                swatches: scheme.swatches.clone(),
                trailing: "Scheme".to_string(),
                marked: full == launcher.current_scheme,
                ..Entry::default()
            }
        })
        .collect()
}

fn variant_entries(launcher: &Launcher, query: &str) -> Vec<Entry> {
    let needle = query.trim().to_lowercase();
    let prefix = &launcher.config.launcher.action_prefix;
    variants::ALL
        .iter()
        .filter(|variant| {
            needle.is_empty()
                || variant.name.to_lowercase().contains(&needle)
                || variant.id.contains(&needle)
        })
        .map(|variant| Entry {
            completion: format!("{prefix}variant {}", variant.id),
            id: variant.id.to_string(),
            name: variant.name.to_string(),
            comment: variant.description.to_string(),
            glyph: variant.icon.to_string(),
            trailing: "Variant".to_string(),
            marked: variant.id == launcher.current_variant,
            ..Entry::default()
        })
        .collect()
}

fn wallpaper_entries(launcher: &Launcher, query: &str) -> Vec<Entry> {
    let needle = query.trim().to_lowercase();
    let prefix = &launcher.config.launcher.action_prefix;
    launcher
        .wallpapers
        .iter()
        .filter(|wallpaper| needle.is_empty() || wallpaper.haystack.contains(&needle))
        .take(64)
        .map(|wallpaper| Entry {
            completion: format!("{prefix}wallpaper {}", wallpaper.name),
            id: wallpaper.path.clone(),
            name: wallpaper.name.clone(),
            comment: wallpaper.category.clone(),
            trailing: "Wallpaper".to_string(),
            marked: wallpaper.path == launcher.current_wallpaper,
            ..Entry::default()
        })
        .collect()
}

/// Scheme and flavour names are stored lowercase; the list reads better with
/// them capitalised, and nothing downstream sees this form.
fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

impl Launcher {
    /// What Enter does, which depends on the mode the query is in.
    ///
    /// Returns the text the search box should now hold: empty means the
    /// launcher is done and closing, anything else means a command asked to
    /// lead the user somewhere (an `autocomplete` action, or the calculator
    /// handing off).
    pub fn activate(&mut self, query: &str, id: &str) -> String {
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
                    spawn_detached(id, &format!("{}{command}", crate::gpus::launch_prefix(id)));
                    self.usage.record(id);
                }
            }
            modes::Mode::Actions => {
                let config = self.config.clone();
                if let Some(action) = config.usable_actions().into_iter().find(|a| a.name == id) {
                    if let actions::Outcome::Autocomplete(text) = actions::run(action, &config) {
                        // Stays open: the point of the action was to get here.
                        return text;
                    }
                }
            }
            modes::Mode::Calc => {
                if id.is_empty() {
                    return query.to_string(); // nothing to copy yet
                }
                copy_to_clipboard(id);
            }
            modes::Mode::Scheme => {
                if let Some((name, flavour)) = id.split_once('/') {
                    schemes::apply(name, flavour);
                }
            }
            modes::Mode::Variant => schemes::apply_variant(id),
            modes::Mode::Wallpaper => wallpapers::set(id),
        }
        String::new()
    }

    /// Opens a calculation in a real calculator, which is the one thing a
    /// one-line answer cannot do. False when there was nothing to open.
    pub fn open_in_calculator(&self, expression: &str) -> bool {
        let expression = expression.trim();
        if expression.is_empty() {
            return false;
        }
        let terminal = self.config.terminal.join(" ");
        let quoted = expression.replace('\'', r"'\''");
        spawn_detached("qalc", &format!("{terminal} fish -C \"exec qalc -i '{quoted}'\""));
        true
    }
}

#[cfg(feature = "tauri-ui")]
#[tauri::command]
pub fn activate(query: String, id: String, app: AppHandle, state: State<'_, Mutex<Launcher>>) -> String {
    let next = state.lock().expect("the launcher state is not poisoned").activate(&query, &id);
    if next.is_empty() {
        hide(&app);
    }
    next
}

#[cfg(feature = "tauri-ui")]
#[tauri::command]
pub fn open_in_calculator(expression: String, app: AppHandle, state: State<'_, Mutex<Launcher>>) {
    if state.lock().expect("the launcher state is not poisoned").open_in_calculator(&expression) {
        hide(&app);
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

#[cfg(feature = "tauri-ui")]
#[tauri::command]
pub fn dismiss(app: AppHandle) {
    hide(&app);
}

#[cfg(feature = "tauri-ui")]
fn hide(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("launcher") {
        let _ = window.hide();
    }
    // The front end resets itself now rather than on the way back in, so that
    // opening shows the right list in its first painted frame instead of the
    // last session's list for a beat and then the right one.
    let _ = app.emit("launcher-closed", ());
    refresh_in_background(app);
}

#[cfg(feature = "tauri-ui")]
/// Re-reads everything that can go stale, off the main thread and after the
/// window is out of the way.
///
/// This used to run on show, which is exactly backwards: rereading every
/// desktop entry, shelling out to `caelestia scheme list` and hashing every
/// wallpaper is hundreds of milliseconds, and it was hundreds of milliseconds
/// between pressing the key and seeing anything. Doing it on hide costs
/// nothing anyone waits for, and leaves the data at most one open stale.
fn refresh_in_background(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        // Built before the lock is taken, so the main thread is never held
        // up behind a disk read.
        let fresh = Launcher::new();
        if let Ok(mut launcher) = app.state::<Mutex<Launcher>>().lock() {
            *launcher = fresh;
        }
    });
}

#[cfg(feature = "tauri-ui")]
/// Opens with the search box already filled, so a keybind can drop straight
/// into a mode — `>wallpaper ` for the picker, `>calc ` for the calculator.
fn show_with(app: &AppHandle, query: &str) {
    let Some(window) = app.get_webview_window("launcher") else { return };

    // Shown first, told second. The window is already drawn correctly — the
    // reset happened when it was last closed — so there is nothing to wait
    // for before putting it on screen, and a keybind should not be paying for
    // an IPC round trip it does not need.
    let _ = window.show();
    let _ = window.set_focus();

    // Fire-and-forget, and all it does is put the caret back in the field —
    // no searching, nothing the first frame has to wait for.
    let _ = app.emit("launcher-shown", ());

    // Only a keybind that asked for a mode has anything left to say.
    if !query.is_empty() {
        let _ = app.emit("launcher-opened", query.to_string());
    }
}

#[cfg(feature = "tauri-ui")]
/// Closes the launcher if it is up; nothing otherwise.
///
/// For when the view goes somewhere else underneath it. Losing focus is what
/// normally closes it, but it holds the keyboard exclusively, so the
/// compositor never takes focus off it: switch workspace with it open and it
/// stays up over whatever is there — a game, fullscreen — still swallowing
/// every key.
pub fn close_if_open(app: &AppHandle) {
    let Some(window) = app.get_webview_window(WINDOW) else { return };
    if window.is_visible().unwrap_or(false) {
        hide(app);
    }
}

#[cfg(feature = "tauri-ui")]
pub fn toggle_with(app: &AppHandle, query: &str) {
    let Some(window) = app.get_webview_window("launcher") else { return };
    if window.is_visible().unwrap_or(false) {
        hide(app);
    } else {
        show_with(app, query);
    }
}

/// The socket a second invocation talks to, so `--toggle` is a connect and a
/// byte rather than a program start.
mod control {
    #[cfg(feature = "tauri-ui")]
    use std::os::unix::net::UnixListener;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;

    #[cfg(feature = "tauri-ui")]
    use tauri::AppHandle;

    pub fn socket_path() -> PathBuf {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        runtime.join("caelestia-launcher.sock")
    }

    /// Asks a running launcher to toggle. False when there is nothing
    /// listening, which is how the caller knows it has to start one.
    /// One command, newline-terminated.
    ///
    /// The newline is what lets a client hold the connection open and send
    /// again — which the shell does, because spawning this binary to write
    /// eight bytes costs forty milliseconds of dynamic linking that the
    /// person pressing the key can feel.
    pub fn send(word: &str) -> bool {
        use std::io::Write;
        let Ok(mut stream) = UnixStream::connect(socket_path()) else { return false };
        stream.write_all(format!("{}\n", word.trim_end()).as_bytes()).is_ok()
    }

    /// True when a launcher is already listening. Only a socket nothing
    /// answers on is safe to clear: deleting a live one leaves two launchers
    /// running, each holding its own webview.
    pub fn already_running() -> bool {
        UnixStream::connect(socket_path()).is_ok()
    }

    #[cfg(feature = "tauri-ui")]
    pub fn listen(app: AppHandle) {
        let path = socket_path();
        // Stale, from a launcher that crashed without cleaning up.
        let _ = std::fs::remove_file(&path);
        let Ok(listener) = UnixListener::bind(&path) else {
            eprintln!("caelestia-launcher: cannot listen on {}", path.display());
            return;
        };

        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let app = app.clone();
                // One connection, any number of commands: a client that stays
                // connected pays for the socket once rather than once per
                // keypress. Each gets its own thread because the shell's
                // connection outlives every one of them.
                std::thread::spawn(move || {
                    use std::io::BufRead;
                    for line in std::io::BufReader::new(stream).lines().map_while(Result::ok) {
                        // "show" and "toggle" may carry a starting query after
                        // a space; everything up to the first space is the
                        // verb.
                        let (verb, query) = line.split_once(' ').unwrap_or((line.trim(), ""));
                        let (verb, query) = (verb.trim().to_string(), query.to_string());
                        let app = app.clone();
                        // Window calls have to happen on the main thread.
                        let _ = app.clone().run_on_main_thread(move || match verb.as_str() {
                            "show" => super::show_with(&app, &query),
                            "hide" => super::hide(&app),
                            _ => super::toggle_with(&app, &query),
                        });
                    }
                });
            }
        });
    }
}

pub use control::{already_running, send as send_control, socket_path};

#[cfg(feature = "tauri-ui")]
/// Builds the launcher window and everything behind it.
///
/// Called once from the bar's own setup. The window is built here rather than
/// declared in `tauri.conf.json` so that the layer-shell placement happens
/// between construction and the first `show()` — gtk-layer-shell has to get
/// at a window before GTK realises it.
pub fn setup(app: &AppHandle) {
    let builder = tauri::WebviewWindowBuilder::new(app, WINDOW, tauri::WebviewUrl::App("launcher.html".into()))
        .title("caelestia-launcher")
        .inner_size(1040.0, 900.0)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .visible(false)
        .skip_taskbar(true)
        .focused(true);

    let window = match super::sharing_web_process(builder, app).build() {
        Ok(window) => window,
        Err(e) => {
            eprintln!("caelestia-bar: cannot open the launcher: {e}");
            return;
        }
    };

    platform::place(&window);
    super::trim_webview(&window);

    app.manage(Mutex::new(Launcher::new()));
    control::listen(app.clone());

    // From here on the app list follows the disk, so an app installed while
    // the launcher is idle is there on the next open.
    watch::applications(app.clone());

    // Clicking away dismisses it. A launcher that stays up after you have
    // looked somewhere else is a window, not a launcher.
    let handle = app.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::Focused(false) = event {
            hide(&handle);
        }
    });
}

#[cfg(feature = "tauri-ui")]
/// The launcher window's label.
pub const WINDOW: &str = "launcher";


#[cfg(feature = "tauri-ui")]
/// Everything that needs the window underneath Tauri.
mod platform {
    use tauri::WebviewWindow;

    /// A launcher belongs on the overlay layer with the keyboard to itself.
    /// With gtk-layer-shell that is exactly what it gets; without, it is an
    /// always-on-top window placed where the layer surface would have been,
    /// which every compositor can do.
    #[cfg(feature = "layer-shell")]
    pub fn place(window: &WebviewWindow) {
        use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

        let Ok(gtk_window) = window.gtk_window() else {
            eprintln!("caelestia-launcher: no GTK window; falling back to a plain one");
            return place_plain(window);
        };

        if !gtk_layer_shell::is_supported() {
            eprintln!("caelestia-launcher: the compositor has no layer-shell; using a plain window");
            return place_plain(window);
        }

        // gtk-layer-shell has to get at the window before GTK realises it.
        // The window is declared `visible: false`, so Tauri builds it without
        // ever showing it and GTK leaves it unrealised until the first
        // `show()` — which is after this runs.
        gtk_window.init_layer_shell();
        if !gtk_window.is_layer_window() {
            eprintln!("caelestia-launcher: could not make the window a layer surface");
            return place_plain(window);
        }
        gtk_window.set_layer(Layer::Overlay);
        // Exclusive, or what is typed goes to whatever had focus before.
        gtk_window.set_keyboard_mode(KeyboardMode::Exclusive);
        // What the compositor's blur rule matches on.
        gtk_window.set_namespace("caelestia-launcher");

        // Anchored to all four edges, so the surface is exactly the output and
        // never has to be resized. The pane is placed and sized inside it by
        // CSS: growing a result list then costs a repaint rather than a
        // surface resize, which is what used to make the whole thing jolt.
        // Everything outside the pane is fully transparent, and the layer
        // rule's `ignore_alpha` keeps the compositor's blur off it.
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            gtk_window.set_anchor(edge, true);
        }
        eprintln!(
            "caelestia-launcher: layer surface ready (protocol {})",
            gtk_layer_shell::protocol_version()
        );
    }

    #[cfg(not(feature = "layer-shell"))]
    pub fn place(window: &WebviewWindow) {
        place_plain(window);
    }

    fn place_plain(window: &WebviewWindow) {
        let _ = window.set_always_on_top(true);
        let _ = window.set_skip_taskbar(true);
        if let Err(e) = window.center() {
            eprintln!("caelestia-launcher: cannot centre the window: {e}");
        }
    }
}
