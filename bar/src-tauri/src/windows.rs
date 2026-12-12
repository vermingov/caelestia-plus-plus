//! WebKit process sharing, layer placement and display lifetimes.

use std::collections::HashMap;
#[cfg(feature = "layer-shell")]
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use cae_platform::hypr;
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::{Rect, launcher, notifs};
#[cfg(feature = "layer-shell")]
use crate::{ANY_WIDTH, HEIGHT, diagnosing, repaint};

#[path = "webview.rs"]
mod webview;

#[cfg(feature = "layer-shell")]
/// How tall the *surface* is. Popouts are drawn inside it, so it has to be
/// tall enough for the largest of them without their having to scroll. It is
/// not free: the whole thing is a transparent buffer the compositor repaints,
/// so it is as tall as the panels need and no taller.
/// 620 rather than something snugger: the webview renders nothing at all at
/// some heights — 38 and 440 both came out blank, 620 does not — and a
/// surface that draws is worth more than the buffer saved by one that does
/// not. See `place` for the rest of this window's sizing folklore.
const SURFACE: i32 = 620;

/// Builds the launcher window and everything behind it.
///
/// Called once from the bar's own setup. The window is built here rather than
/// declared in `tauri.conf.json` so that the layer-shell placement happens
/// between construction and the first `show()` — gtk-layer-shell has to get
/// at a window before GTK realises it.
fn open_launcher(app: &AppHandle) {
    let builder = tauri::WebviewWindowBuilder::new(app, launcher::WINDOW, tauri::WebviewUrl::App("launcher.html".into()))
        .title("caelestia-launcher")
        .inner_size(1040.0, 900.0)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .visible(false)
        .skip_taskbar(true)
        .focused(true);

    let window = match sharing_web_process(builder, app).build() {
        Ok(window) => window,
        Err(e) => {
            eprintln!("caelestia-bar: cannot open the launcher: {e}");
            return;
        }
    };

    launcher::setup(app, window);
}

pub(super) fn trim_webview(window: &WebviewWindow) {
    webview::configure(window, Some(true));
}

/// Puts a window that is about to be built in the first bar's web process.
///
/// WebKit gives every view a web process of its own unless it is told the
/// view is related to one it already has. The launcher and the panel are
/// hidden for nearly all of a session, and each was most of a hundred
/// megabytes of process kept alive to be hidden in.
///
/// Main thread only, which is where windows are built. The view is a GTK
/// object and cannot be handed between threads, so it is left in a slot on
/// this one — and `with_webview` only runs before it returns when it is called
/// from the thread it would otherwise have posted to.
pub(super) fn sharing_web_process<'a>(
    builder: tauri::WebviewWindowBuilder<'a, tauri::Wry, AppHandle>,
    app: &AppHandle,
) -> tauri::WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    thread_local! {
        static FIRST: std::cell::RefCell<Option<webkit2gtk::WebView>> =
            const { std::cell::RefCell::new(None) };
    }

    // The initial output can be unplugged. The resident launcher also
    // shares its process and stays alive across monitor changes.
    let Some(bar) = app.get_webview_window("bar").or_else(|| app.get_webview_window(launcher::WINDOW)) else {
        return builder;
    };
    let _ = bar.with_webview(|webview| FIRST.with(|first| *first.borrow_mut() = Some(webview.inner())));
    match FIRST.with(|first| first.borrow_mut().take()) {
        Some(view) => builder.with_related_view(view),
        None => builder,
    }
}

/// The bar and notification pages each read their output just once,
/// while loading. Never move a live label to another output.
#[derive(Default)]
pub(super) struct Outputs(pub(super) HashMap<String, String>, DisplayState);

#[derive(Default)]
struct DisplayState {
    origins: HashMap<String, Origin>,
    generation: u64,
    #[cfg(feature = "layer-shell")]
    pending: Vec<Geometry>,
}

struct Origin {
    point: (i32, i32),
    checked: Instant,
}

/// A pointer leaving the surface's input region produces no event. Both
/// pages poll the compositor instead, in their own surface coordinates.
pub(super) fn pointer(label: &str, outputs: &Mutex<Outputs>) -> Option<(i32, i32)> {
    let (x, y) = hypr::cursor()?;
    let (left, top) = cached_origin(label, outputs, |output, previous| {
        if notifs::window::output(label).is_some() {
            return hypr::layer_origin_on(output, notifs::window::NAMESPACE);
        }
        let point = if output.is_empty() || output.starts_with("output-") {
            hypr::layer_origin("caelestia-bar")
        } else {
            hypr::layer_origin_on(output, "caelestia-bar")
        };
        Some(point.or(previous).unwrap_or_default())
    })?;
    Some((x - left, y - top))
}

/// Listing every layer on each poll is expensive. Cache per surface until
/// the layout changes, without holding the registry across compositor I/O.
fn cached_origin(
    label: &str,
    outputs: &Mutex<Outputs>,
    lookup: impl FnOnce(&str, Option<(i32, i32)>) -> Option<(i32, i32)>,
) -> Option<(i32, i32)> {
    let (output, generation, previous) = {
        let outputs = outputs.lock().ok()?;
        let name = outputs.0.get(label)?;
        let previous = outputs.1.origins.get(label);
        if let Some(origin) = previous {
            if origin.checked.elapsed() < Duration::from_secs(5) {
                return Some(origin.point);
            }
        }
        (name.clone(), outputs.1.generation, previous.map(|origin| origin.point))
    };
    let point = lookup(&output, previous)?;
    let mut outputs = outputs.lock().ok()?;
    // Even the same output and label can refer to a replacement surface.
    if outputs.1.generation != generation || outputs.0.get(label) != Some(&output) {
        return None;
    }
    outputs.1.origins.insert(label.to_owned(), Origin { point, checked: Instant::now() });
    Some(point)
}

#[cfg(feature = "layer-shell")]
type Geometry = (String, i32, i32, i32, i32);

pub(super) fn open(app: &AppHandle) -> tauri::Result<Vec<String>> {
    #[cfg(feature = "layer-shell")]
    let names = {
        let outputs = hypr::monitors();
        reconcile(app, &outputs, true)?;
        // Hyprland may announce an output before GDK can place its windows.
        // Retry on that event only when a bar is still missing.
        if let Some(display) = gtk::gdk::Display::default() {
            let handle = app.clone();
            display.connect_monitor_removed(move |display, _| {
                if display.n_monitors() == 0 {
                    // GDK may briefly have no monitor while swapping outputs.
                    // Preserve a replacement already announced by Hyprland.
                    let state = handle.state::<Mutex<Outputs>>();
                    let pending = std::mem::take(&mut state.lock().unwrap().1.pending);
                    update(&handle, &[]);
                    state.lock().unwrap().1.pending = pending;
                }
            });
            let app = app.clone();
            display.connect_monitor_added(move |_, _| {
                let pending = std::mem::take(&mut app.state::<Mutex<Outputs>>().lock().unwrap().1.pending);
                if !pending.is_empty() {
                    update(&app, &pending);
                }
            });
        }
        outputs.into_iter().map(|(name, ..)| name).collect()
    };
    #[cfg(not(feature = "layer-shell"))]
    let names = {
        if let Some(window) = app.get_webview_window("bar") {
            app.state::<Mutex<Outputs>>().lock().unwrap().0.insert("bar".into(), String::new());
            show_pair(app, Some(window), None, None)?;
        }
        Vec::new()
    };
    open_launcher(app);
    Ok(names)
}

/// Called on the compositor worker. Reserve GTK's main thread for window work.
#[cfg(feature = "layer-shell")]
pub(super) fn refresh(app: &AppHandle) {
    let outputs = hypr::monitors();
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || update(&handle, &outputs));
}

#[cfg(feature = "layer-shell")]
fn update(app: &AppHandle, outputs: &[Geometry]) {
    if let Err(e) = reconcile(app, outputs, false) {
        eprintln!("caelestia-bar: could not update displays: {e}");
    }
}

#[cfg(not(feature = "layer-shell"))]
pub(super) fn refresh(_app: &AppHandle) {}

#[cfg(feature = "layer-shell")]
impl Outputs {
    fn retire(&mut self, live: &[Geometry]) -> (Vec<String>, HashSet<String>) {
        self.1.origins.clear();
        self.1.generation += 1;
        self.1.pending.clear();
        self.0.extract_if(|_, name| !live.iter().any(|(output, ..)| output == name)).unzip()
    }

    fn remember_missing(&mut self, live: &[Geometry]) {
        if live.iter().any(|(name, ..)| !self.0.values().any(|output| output == name)) {
            self.1.pending.extend_from_slice(live);
        }
    }

    fn labels(&self, name: &str, first: bool) -> (Option<String>, Option<String>) {
        let bar = if first || self.0.get("bar").is_some_and(|output| output == name) {
            String::from("bar")
        } else {
            format!("bar-{name}")
        };
        let missing = |label| (!self.0.contains_key(&label)).then_some(label);
        (missing(bar), missing(notifs::window::label(name)))
    }
}

#[cfg(feature = "layer-shell")]
fn reconcile(app: &AppHandle, live: &[Geometry], startup: bool) -> tauri::Result<()> {
    use gtk::prelude::*;

    let display = gtk::gdk::Display::default();
    let count = display.as_ref().map_or(1, |display| display.n_monitors());
    // An empty compositor reply while GDK still has monitors is not evidence
    // that every screen went away.
    let state = app.state::<Mutex<Outputs>>();
    if !startup && live.is_empty() && count > 0 {
        state.lock().unwrap().1.pending.clear();
        return Ok(());
    }

    let (stale, disconnected) = state.lock().unwrap().retire(live);
    // The server publishes back through this registry, so release its lock
    // first. An open centre on a vanished output suppresses toasts everywhere.
    for output in disconnected {
        app.state::<notifs::Notifs>().move_centre_if(&output, "");
    }
    for label in stale {
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.close();
        }
    }

    for index in 0..count.max(i32::from(startup)) {
        let monitor = display.as_ref().and_then(|display| display.monitor(index));
        let name = monitor.as_ref().and_then(|monitor| {
            let area = monitor.geometry();
            live.iter().find(|(_, x, y, width, height)| {
                (*x, *y, *width, *height) == (area.x(), area.y(), area.width(), area.height())
            }).map(|(name, ..)| name.clone())
        });
        let name = match name {
            Some(name) => name,
            None if startup => format!("output-{index}"),
            None => continue,
        };

        // Do not hold the map across any GTK or webview callbacks.
        let (bar, notifications) = state.lock().unwrap().labels(&name, startup && index == 0);
        let bar = if let Some(label) = bar {
            let window = match open_bar(app, &label) {
                Ok(window) => window,
                Err(e) => {
                    eprintln!("caelestia-bar: cannot open a bar for {name}: {e}");
                    continue;
                }
            };
            if diagnosing() {
                eprintln!("caelestia-bar[{label}]: output {name}, GDK monitor {index}");
            }
            state.lock().unwrap().0.insert(label, name.clone());
            Some(window)
        } else {
            None
        };
        let notifications = notifications.map(|label| (label, name));
        if let Err(error) = show_pair(app, bar, notifications, monitor.as_ref()) {
            if startup {
                return Err(error);
            }
            eprintln!("caelestia-bar: could not show an output: {error}");
        }
    }
    state.lock().unwrap().remember_missing(live);
    Ok(())
}

#[cfg(feature = "layer-shell")]
fn open_bar(app: &AppHandle, label: &str) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window(label) {
        return Ok(window);
    }
    let builder = tauri::WebviewWindowBuilder::new(
        app,
        label,
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title("caelestia-bar")
    .inner_size(1920.0, f64::from(SURFACE))
    // Not resizable, which is what the window in the config is.
    // A resizable one renders nothing at all here: the surface is
    // mapped, the page loads and runs, and no frame is ever
    // painted — so on a single-monitor machine, where this window
    // is the only one built by hand, the bug is invisible and on
    // a three-monitor desktop two screens have no bar.
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .visible(false)
    .skip_taskbar(true)
    .focused(false)
    .on_page_load(|window, payload| {
        if diagnosing() {
            eprintln!(
                "caelestia-bar[{}]: page {:?} {}",
                window.label(),
                payload.event(),
                payload.url()
            );
        }
    });
    sharing_web_process(builder, app).build()
}

/// A surviving bar may only need its notification surface repaired.
/// Without layer shell the host has a single ordinary bar window.
fn show_pair(
    app: &AppHandle,
    bar: Option<WebviewWindow>,
    notifications: Option<(String, String)>,
    monitor: Option<&notifs::window::Monitor>,
) -> tauri::Result<()> {
    let show = |window: &WebviewWindow| {
        trim_webview(window);
        window.show().inspect_err(|_| {
            app.state::<Mutex<Outputs>>().lock().unwrap().0.remove(window.label());
            let _ = window.close();
        })
    };
    if let Some(window) = bar {
        place(&window, monitor);
        show(&window)?;
        // Mapping a GTK window discards the input region set before realisation.
        set_reach(&window, None);
    }
    if let Some((label, name)) = notifications {
        if let Some(surface) = notifs::window::open(app, &name) {
            app.state::<Mutex<Outputs>>().lock().unwrap().0.insert(label, name);
            notifs::window::place(&surface, monitor);
            if let Err(error) = show(&surface) {
                eprintln!("caelestia-bar: cannot show notification surface: {error}");
            } else {
                notifs::window::set_reach(&surface, Vec::new());
            }
        }
    }
    Ok(())
}

#[cfg(feature = "layer-shell")]
fn place(window: &WebviewWindow, monitor: Option<&gtk::gdk::Monitor>) {
    use gtk::prelude::*;
    use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

    let Ok(gtk_window) = window.gtk_window() else {
        eprintln!("caelestia-bar: no GTK window to place");
        return;
    };

    // Before the window is ever realised, which is why it is declared
    // invisible in the config and shown from `setup`.
    gtk_window.init_layer_shell();
    if !gtk_window.is_layer_window() {
        eprintln!("caelestia-bar: could not make the window a layer surface");
        return;
    }
    gtk_window.set_layer(Layer::Top);
    // A bar is not a place to type: taking the keyboard would swallow every
    // shortcut the moment the pointer crossed it.
    gtk_window.set_keyboard_mode(KeyboardMode::None);
    gtk_window.set_namespace("caelestia-bar");

    // Across the top, both corners anchored so it spans whatever the output
    // is rather than a width guessed here.
    for edge in [Edge::Top, Edge::Left, Edge::Right] {
        gtk_window.set_anchor(edge, true);
    }
    gtk_window.set_anchor(Edge::Bottom, false);
    gtk_window.set_exclusive_zone(HEIGHT);

    // One output each. Without this every surface lands on whichever monitor
    // the compositor feels like, which on a multi-head desktop means two bars
    // stacked on one screen and none on the other.
    if let Some(monitor) = monitor {
        gtk_window.set_monitor(monitor);
    }

    // The surface is as tall as the popouts need; see SURFACE. The width is a
    // placeholder, because anchoring to both side edges overrides it.
    gtk_window.set_default_size(1920, SURFACE);
    clip_input(&gtk_window, None);
    repaint::begin(&gtk_window);
}

/// Limits the surface's input region to the top `height` pixels of it.
///
/// Without this the whole surface is clickable, and the part of it below the
/// bar is both invisible and in front of everything else.
#[cfg(feature = "layer-shell")]
fn clip_input(gtk_window: &gtk::ApplicationWindow, popout: Option<Rect>) {
    use gtk::cairo::{RectangleInt, Region};
    use gtk::prelude::*;

    let region = Region::create_rectangle(&RectangleInt::new(0, 0, ANY_WIDTH, HEIGHT));
    if let Some(rect) = popout {
        region.union_rectangle(&RectangleInt::new(
            rect.x.max(0),
            rect.y.max(0),
            rect.width.max(1),
            rect.height.max(1),
        )).ok();
    }
    gtk_window.input_shape_combine_region(Some(&region));
}

/// Re-clips the input region. GTK may only be touched from the thread its
/// main loop runs on, and a command handler is not it.
#[cfg(feature = "layer-shell")]
pub(super) fn set_reach(window: &tauri::WebviewWindow, popout: Option<Rect>) {
    let handle = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(gtk_window) = handle.gtk_window() {
            clip_input(&gtk_window, popout);
        }
    });
}

/// Without layer shell there is no input region to clip: the window is an
/// ordinary one and is already only as big as itself.
#[cfg(not(feature = "layer-shell"))]
pub(super) fn set_reach(_window: &tauri::WebviewWindow, _popout: Option<Rect>) {}

/// Tells the surface how much of itself a frame has to repaint, on the GTK
/// thread for the same reason as `set_reach`.
#[cfg(feature = "layer-shell")]
pub(super) fn set_overhang(window: &tauri::WebviewWindow, open: bool) {
    let handle = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(gtk_window) = handle.gtk_window() {
            repaint::follow(&gtk_window, open);
        }
    });
}

/// And nothing below the strip to leave unpainted either.
#[cfg(not(feature = "layer-shell"))]
pub(super) fn set_overhang(_window: &tauri::WebviewWindow, _open: bool) {}

#[cfg(not(feature = "layer-shell"))]
fn place(window: &WebviewWindow, _monitor: Option<&()>) {
    // No layer shell: an always-on-top strip is the closest thing available,
    // and it will not reserve space.
    let _ = window.set_always_on_top(true);
    let _ = window.set_decorations(false);
}

#[cfg(all(test, feature = "layer-shell"))]
mod tests {
    use super::*;

    fn geometry(names: &[&str]) -> Vec<Geometry> {
        names.iter().enumerate().map(|(i, name)| (name.to_string(), i as i32 * 1280, 0, 1280, 720)).collect()
    }

    fn attach(outputs: &mut Outputs, name: &str, first: bool) {
        let (bar, notification) = outputs.labels(name, first);
        for label in [bar, notification].into_iter().flatten() {
            assert!(outputs.0.insert(label, name.to_string()).is_none());
        }
    }

    #[test]
    fn hotplug_adds_both_surfaces_and_does_not_move_the_surviving_bar() {
        let mut outputs = Outputs::default();
        attach(&mut outputs, "A", true);
        let both = geometry(&["A", "B"]);
        assert_eq!(outputs.retire(&both), Default::default());
        assert_eq!(outputs.labels("A", false), (None, None));
        assert_eq!(outputs.labels("B", false), (Some("bar-B".into()), Some("notifs-B".into())));
        attach(&mut outputs, "B", false);
        assert_eq!(outputs.0.len(), 4);
        let (mut stale, disconnected) = outputs.retire(&geometry(&["B"]));
        assert_eq!(disconnected, HashSet::from(["A".into()]));
        stale.sort();
        assert_eq!(stale, ["bar", "notifs-A"]);
        assert_eq!(outputs.labels("B", false), (None, None));
        assert_eq!(outputs.0["bar-B"], "B");
        assert_eq!(outputs.0["notifs-B"], "B");
        assert_eq!(outputs.0.len(), 2);
    }

    #[test]
    fn a_replacement_waits_for_gdk_and_repairs_only_missing_windows() {
        let mut outputs = Outputs::default();
        attach(&mut outputs, "A", true);
        let live = geometry(&["C"]);
        assert_eq!(outputs.retire(&live).0.len(), 2);
        outputs.remember_missing(&live);
        assert_eq!(outputs.1.pending, live);
        let pending = std::mem::take(&mut outputs.1.pending);
        assert_eq!(outputs.retire(&pending), Default::default());
        attach(&mut outputs, "C", false);
        outputs.remember_missing(&pending);
        assert!(outputs.1.pending.is_empty());
        outputs.0.remove("notifs-C");
        assert_eq!(outputs.labels("C", false), (None, Some("notifs-C".into())));
        assert_eq!(outputs.retire(&live), Default::default());
        attach(&mut outputs, "C", false);
        let (stale, disconnected) = outputs.retire(&[]);
        assert_eq!(stale.len(), 2);
        assert_eq!(disconnected, HashSet::from(["C".into()]));
        assert!(outputs.0.is_empty());
    }

    #[test]
    fn pointer_cache_never_reuses_another_displays_origin() {
        let mut outputs = Outputs::default();
        attach(&mut outputs, "A", true);
        attach(&mut outputs, "B", false);
        let outputs = Mutex::new(outputs);
        let lookup = |output: &str, _| match output {
            "A" => Some((0, 0)),
            "B" => Some((-1280, 64)),
            _ => panic!("unknown output"),
        };
        assert_eq!(cached_origin("bar", &outputs, lookup), Some((0, 0)));
        assert_eq!(cached_origin("bar-B", &outputs, lookup), Some((-1280, 64)));
        assert_eq!(cached_origin("notifs-B", &outputs, |_, _| Some((-460, 64))), Some((-460, 64)));
        let miss = |_: &str, _| panic!("unexpected lookup");
        assert_eq!(cached_origin("bar-B", &outputs, miss), Some((-1280, 64)));
        assert_eq!(cached_origin("notifs-B", &outputs, miss), Some((-460, 64)));
        outputs.lock().unwrap().retire(&geometry(&["B"]));
        assert_eq!(cached_origin("bar", &outputs, miss), None);
        assert_eq!(cached_origin("notifs-B", &outputs, |_, _| None), None);
        assert_eq!(cached_origin("bar-B", &outputs, |_, _| Some((0, 0))), Some((0, 0)));
    }

    #[test]
    fn late_origin_cannot_repopulate_a_recreated_surface() {
        let outputs = Mutex::new(Outputs::default());
        attach(&mut outputs.lock().unwrap(), "A", true);
        let late = cached_origin("notifs-A", &outputs, |_, _| {
            let mut registry = outputs.try_lock().expect("lock held during compositor query");
            registry.retire(&[]);
            attach(&mut registry, "A", false);
            Some((900, 0))
        });
        assert_eq!(late, None);
        assert_eq!(cached_origin("notifs-A", &outputs, |_, _| Some((300, 0))), Some((300, 0)));
        outputs.lock().unwrap().retire(&[]);
        assert!(outputs.lock().unwrap().1.origins.is_empty());
    }
}
