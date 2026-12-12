//! The pages that are only a list of settings, written down as one.
//!
//! Most of what can be set is a switch, a number or a word, kept under a key.
//! Pages of those are data: what the row is called, where its value lives and
//! what it is when the file says nothing. One view draws all of them. A page
//! that does more than that (a network to join, a monitor to drag) is a view
//! of its own under `pages`.
//!
//! The default beside each key has to be the one whatever reads that key
//! falls back to, or a switch would show a state the desktop is not in. For
//! what the QML shell reads those are its plugin's; for what this shell reads
//! they are `cae_core`'s, and `tests` holds the two together.

mod compositor;
mod desktop;
mod services;

use gpui::SharedString;

pub use desktop::{BAR, LOOK, VISUALISER};

use super::Page;
use super::store::{Source, Store, knob, prefs, shell};

/// A value a choice can stand for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Flag(bool),
    Word(&'static str),
}

impl Pick {
    /// Compare the stored value without allocating each option as JSON.
    pub fn matches(self, value: &serde_json::Value) -> bool {
        match self {
            Pick::Flag(flag) => value.as_bool() == Some(flag),
            Pick::Word(word) => value.as_str() == Some(word),
        }
    }

    pub fn to_json(self) -> serde_json::Value {
        match self {
            Pick::Flag(flag) => flag.into(),
            Pick::Word(word) => word.into(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Control {
    Switch { otherwise: bool },
    /// A number between limits. What is kept and what is shown can differ by
    /// a factor: a volume step is kept as 0.1 and is ten per cent to a person.
    Stepper { otherwise: f64, from: f64, to: f64, step: f64, shown_times: f64, unit: &'static str },
    /// One of a few named values, all of them in view.
    Choice { otherwise: usize, options: &'static [(&'static str, Pick)] },
    /// Choices supplied by the system monitor, identified by PCI slot.
    Gpu,
    Text { placeholder: &'static str },
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub label: &'static str,
    pub note: &'static str,
    pub at: Source,
    pub control: Control,
    /// A switch this row means nothing without, and what that switch is when
    /// the file does not say.
    pub needs: Option<(Source, bool)>,
}

impl Row {
    const fn noted(mut self, note: &'static str) -> Row {
        self.note = note;
        self
    }

    const fn needs(mut self, switch: Source, otherwise: bool) -> Row {
        self.needs = Some((switch, otherwise));
        self
    }
}

const fn switch(label: &'static str, at: Source, otherwise: bool) -> Item {
    Item::Row(Row { label, note: "", at, control: Control::Switch { otherwise }, needs: None })
}

const fn stepper(label: &'static str, at: Source, otherwise: f64, (from, to, step): (f64, f64, f64), unit: &'static str) -> Item {
    let control = Control::Stepper { otherwise, from, to, step, shown_times: 1., unit };
    Item::Row(Row { label, note: "", at, control, needs: None })
}

/// A stepper whose kept value is the shown one divided by `shown_times`.
const fn scaled(
    label: &'static str,
    at: Source,
    otherwise: f64,
    (from, to, step): (f64, f64, f64),
    shown_times: f64,
    unit: &'static str,
) -> Item {
    let control = Control::Stepper { otherwise, from, to, step, shown_times, unit };
    Item::Row(Row { label, note: "", at, control, needs: None })
}

const fn choice(label: &'static str, at: Source, otherwise: usize, options: &'static [(&'static str, Pick)]) -> Item {
    Item::Row(Row { label, note: "", at, control: Control::Choice { otherwise, options }, needs: None })
}

const fn text(label: &'static str, at: Source, placeholder: &'static str) -> Item {
    Item::Row(Row { label, note: "", at, control: Control::Text { placeholder }, needs: None })
}

pub enum Item {
    Row(Row),
    /// A way through to another page, saying what will be found there. The
    /// page is made when it is wanted: some pages are named by something
    /// found while running, and a table written at compile time cannot hold
    /// a type that might.
    Leads { glyph: &'static str, to: fn() -> Page, says: fn(&Store) -> String },
}

impl Item {
    const fn noted(self, note: &'static str) -> Item {
        match self {
            Item::Row(row) => Item::Row(row.noted(note)),
            leads => leads,
        }
    }

    const fn needs(self, switch: Source, otherwise: bool) -> Item {
        match self {
            Item::Row(row) => Item::Row(row.needs(switch, otherwise)),
            leads => leads,
        }
    }
}

pub struct Section {
    /// Nothing, for a page that is one list and needs no heading over it.
    pub title: &'static str,
    pub items: &'static [Item],
}

fn on_or_off(store: &Store, at: Source, otherwise: bool) -> String {
    if store.flag(at, otherwise) { "On" } else { "Off" }.to_string()
}

const GPU_MONITOR: Item = Item::Row(Row {
    label: "GPU to monitor",
    note: "The bar and dashboard use the same graphics card",
    at: shell("services.gpuType"),
    control: Control::Gpu,
    needs: None,
});

pub(super) const CLOCK_POSITION: Source = shell("background.desktopClock.position");

/// Search and navigation share the same ordered list, including the
/// sections embedded in Appearance, Bar and Sound visualiser.
const PAGES: &[(Page, &[Section])] = &[
    (Page::Panels, desktop::PANELS),
    (Page::Look, LOOK),
    (Page::Bar, BAR),
    (Page::Dashboard, desktop::DASHBOARD),
    (Page::BarWorkspaces, desktop::BAR_WORKSPACES),
    (Page::BarStatus, desktop::BAR_STATUS),
    (Page::Visualiser, VISUALISER),
    (Page::Launcher, desktop::LAUNCHER),
    (Page::Sidebar, desktop::SIDEBAR),
    (Page::Services, services::SERVICES),
    (Page::Notifications, services::NOTIFICATIONS),
    (Page::Region, services::REGION),
    (Page::Compositor, compositor::COMPOSITOR),
    (Page::WindowLooks, compositor::WINDOW_LOOKS),
    (Page::Gaps, compositor::GAPS),
    (Page::Input, compositor::INPUT),
    (Page::LaunchedApps, compositor::LAUNCHED_APPS),
    (Page::Keys, compositor::KEYS),
];

pub fn sections(page: &Page) -> Option<&'static [Section]> {
    PAGES.iter().find_map(|(id, sections)| (id == page).then_some(*sections))
}

/// A row the search can find: the row, the page it is on, and the heading it
/// is under there, which is what tells one "Enabled" from another.
pub struct Listed {
    pub row: &'static Row,
    pub page: Page,
    pub under: &'static str,
    pub place: SharedString,
}

/// Destinations are the same links that appear on the list pages.
pub fn destinations() -> impl Iterator<Item = (&'static str, Page)> {
    PAGES.iter()
        .flat_map(|(_, sections)| sections.iter())
        .flat_map(|section| section.items)
        .filter_map(|item| match item {
            Item::Leads { glyph, to, .. } => Some((*glyph, to())),
            _ => None,
        })
}

pub fn every_row() -> impl Iterator<Item = Listed> {
    PAGES.iter().flat_map(|(page, sections)| {
        // The search index keeps the same breadcrumb for every row in a section.
        let path = page.clone().trail().iter().map(Page::title).collect::<Vec<_>>().join(" › ");
        sections.iter().flat_map(move |section| {
            let under = section.title;
            let place: SharedString = if under.is_empty() { path.as_str().into() } else { format!("{path} › {under}").into() };
            section.items.iter().filter_map(move |item| match item {
                Item::Row(row) => Some(Listed { row, page: page.clone(), under, place: place.clone() }),
                Item::Leads { .. } => None,
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use cae_core::launcher::config::Launcher;
    use cae_core::logo::{BarConfig, NotifsConfig, Status};

    use super::*;

    fn default_of(path: &'static str) -> Control {
        every_row().find(|listed| listed.row.at == shell(path)).unwrap_or_else(|| panic!("no row for {path}")).row.control
    }

    fn switch_default(path: &'static str) -> bool {
        match default_of(path) {
            Control::Switch { otherwise } => otherwise,
            other => panic!("{path} is {other:?}, not a switch"),
        }
    }

    fn stepper_default(path: &'static str) -> f64 {
        match default_of(path) {
            Control::Stepper { otherwise, .. } => otherwise,
            other => panic!("{path} is {other:?}, not a stepper"),
        }
    }

    /// A switch nobody has touched shows its default. If that is not the
    /// default the bar itself falls back to, the switch is lying.
    #[test]
    fn what_the_bar_reads_defaults_to_what_the_bar_falls_back_to() {
        let (bar, status) = (BarConfig::default(), Status::default());
        assert_eq!(stepper_default("bar.workspaces.shown"), bar.shown as f64);
        assert_eq!(switch_default("bar.workspaces.occupiedBg"), bar.occupied_bg);
        assert_eq!(switch_default("bar.workspaces.activeTrail"), bar.active_trail);
        assert_eq!(switch_default("bar.workspaces.showWindows"), bar.show_windows);
        assert_eq!(switch_default("bar.workspaces.perMonitorWorkspaces"), bar.per_monitor);

        assert_eq!(switch_default("bar.status.showNetwork"), status.show_network);
        assert_eq!(switch_default("bar.status.showBluetooth"), status.show_bluetooth);
        assert_eq!(switch_default("bar.status.showBattery"), status.show_battery);
        assert_eq!(switch_default("bar.status.showAudio"), status.show_audio);
        assert_eq!(switch_default("bar.status.showMicrophone"), status.show_microphone);
        assert_eq!(switch_default("bar.status.showKbLayout"), status.show_kb_layout);
        assert_eq!(switch_default("bar.status.showLockStatus"), status.show_lock_status);
    }

    #[test]
    fn spectrum_defaults_match_the_bar() {
        let options = cae_core::logo::Visualiser::read(None, None);
        assert_eq!(stepper_default("services.visualiserBars"), options.density as f64);
        assert_eq!(stepper_default("bar.visualiser.height"), f64::from(options.height));
        assert_eq!(stepper_default("bar.visualiser.opacity"), f64::from(options.opacity));
        assert_eq!(options.fps, 15);
    }

    #[test]
    fn transparency_is_on_by_default() {
        assert!(switch_default("appearance.transparency.enabled"));
    }

    #[test]
    fn both_gpu_visibility_switches_share_the_services_device_choice() {
        for (page, visibility) in [
            (Page::Bar, prefs("barShowGpu")),
            (Page::Dashboard, shell("dashboard.performance.showGpu")),
        ] {
            let mut rows = every_row().filter(|listed| listed.page == page);
            assert!(rows.any(|listed| listed.row.at == visibility));
            let choice = rows.next().unwrap().row;
            assert_eq!(choice.at, shell("services.gpuType"));
            assert!(matches!(choice.control, Control::Gpu));
        }
        assert!(every_row().any(|listed| listed.page == Page::Services && matches!(listed.row.control, Control::Gpu)));
    }

    #[test]
    fn what_the_notification_server_reads_defaults_the_same() {
        let notifs = NotifsConfig::default();
        assert_eq!(switch_default("notifs.expire"), notifs.expire);
        assert_eq!(stepper_default("notifs.defaultExpireTimeout"), notifs.default_expire_timeout as f64);
        assert_eq!(stepper_default("notifs.groupPreviewNum"), notifs.group_preview_num as f64);
        assert_eq!(switch_default("notifs.openExpanded"), notifs.open_expanded);
        assert_eq!(switch_default("notifs.actionOnClick"), notifs.action_on_click);
    }

    #[test]
    fn what_the_launcher_reads_defaults_the_same() {
        let launcher = Launcher::default();
        assert_eq!(stepper_default("launcher.maxShown"), launcher.max_shown as f64);
        assert_eq!(stepper_default("launcher.maxWallpapers"), launcher.max_wallpapers as f64);
        assert_eq!(switch_default("launcher.vimKeybinds"), launcher.vim_keybinds);
        assert_eq!(switch_default("launcher.enableDangerousActions"), launcher.enable_dangerous_actions);
    }

    #[test]
    fn every_stepper_starts_inside_its_own_limits() {
        for Listed { row, page, .. } in every_row() {
            if let Control::Stepper { otherwise, from, to, step, shown_times, .. } = row.control {
                let shown = otherwise * shown_times;
                assert!(from <= shown && shown <= to, "{page:?}: {} starts at {shown}, outside {from} to {to}", row.label);
                assert!(step > 0., "{page:?}: {} never moves", row.label);
            }
        }
    }

    #[test]
    fn every_choice_starts_on_one_of_its_options() {
        for Listed { row, page, .. } in every_row() {
            if let Control::Choice { otherwise, options } = row.control {
                assert!(otherwise < options.len(), "{page:?}: {} starts on an option it does not have", row.label);
            }
        }
    }

    #[test]
    fn choices_match_their_stored_values_without_coercion() {
        for Listed { row, .. } in every_row() {
            if let Control::Choice { options, .. } = row.control {
                for (_, pick) in options {
                    let stored = pick.to_json();
                    for (_, option) in options {
                        assert_eq!(option.matches(&stored), pick == option);
                    }
                }
            }
        }
        assert!(!Pick::Flag(false).matches(&"false".into()));
        assert!(!Pick::Word("true").matches(&true.into()));
    }

    #[test]
    fn each_page_is_registered_once_and_has_content() {
        for (index, (page, sections)) in PAGES.iter().enumerate() {
            assert!(!PAGES[..index].iter().any(|(prior, _)| prior == page), "{page:?} registered twice");
            assert!(sections.iter().any(|section| !section.items.is_empty()), "{page:?} is empty");
            if !matches!(page, Page::Panels | Page::Compositor) {
                assert!(every_row().any(|listed| listed.page == *page), "{page:?} has no searchable rows");
            }
        }
    }
}
