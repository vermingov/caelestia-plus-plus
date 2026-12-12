//! Applications: which ones the shell opens things with, and what the
//! launcher makes of each.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use cae_core::gpus::{self, Gpu};
use cae_core::launcher::apps::{self, App};
use cae_core::launcher::config::matches_any;
use cae_core::launcher::icons::Icons;
use gpui::{AnyElement, AppContext, Context, Entity, Focusable, IntoElement, ObjectFit, Render, SharedString, Window, div, img, prelude::*, px};
use serde_json::Value;

use super::super::Page;
use super::super::frame::Reach;
use super::super::rows::{chosen_mark, group, leads, nothing, page, pressable, rule, searched, section_title};
use super::super::store::{Source, shell};
use crate::theme;
use crate::ui::controls::chip;
use crate::ui::field::{Field, FieldEvent};
use crate::ui::glyph::glyph;
use crate::ui::pictures::Pictures;
use crate::ui::rsx;

mod details;
pub use details::AppInfo;

/// As many applications as a list shows at once. A machine has hundreds, and
/// each row is an icon to find and decode: the rest are a few letters away.
const MOST_SHOWN: usize = 40;

/// Something the shell opens with a program the person chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opens {
    Terminal,
    Audio,
    Playback,
    Files,
}

impl Opens {
    const ALL: [Opens; 4] = [Opens::Terminal, Opens::Audio, Opens::Playback, Opens::Files];

    pub fn title(self) -> &'static str {
        match self {
            Opens::Terminal => "Terminal",
            Opens::Audio => "Audio mixer",
            Opens::Playback => "Media player",
            Opens::Files => "File manager",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Opens::Terminal => "terminal",
            Opens::Audio => "volume_up",
            Opens::Playback => "play_circle",
            Opens::Files => "folder",
        }
    }

    /// Where it is kept, and the program it is when nothing is.
    fn kept(self) -> (Source, &'static str) {
        match self {
            Opens::Terminal => (shell("general.apps.terminal"), "foot"),
            Opens::Audio => (shell("general.apps.audio"), "pavucontrol"),
            Opens::Playback => (shell("general.apps.playback"), "mpv"),
            Opens::Files => (shell("general.apps.explorer"), "thunar"),
        }
    }
}

/// A desktop entry's command line as the words of it, which is how the
/// config keeps a command. Quotes keep what is between them together.
fn words(exec: &str) -> Vec<String> {
    let (mut words, mut word, mut quote, mut any) = (Vec::new(), String::new(), None, false);
    for character in exec.chars() {
        match (quote, character) {
            (None, '"' | '\'') => (quote, any) = (Some(character), true),
            (Some(open), close) if open == close => quote = None,
            (None, space) if space.is_whitespace() => {
                if any {
                    words.push(std::mem::take(&mut word));
                    any = false;
                }
            }
            (_, other) => {
                word.push(other);
                any = true;
            }
        }
    }
    if any {
        words.push(word);
    }
    words
}

pub struct Apps {
    reach: Reach,
    /// Offer the per-app picker only when there is a choice of cards.
    cards: usize,
}

impl Apps {
    pub fn new(reach: &Reach, cx: &mut Context<Self>) -> Apps {
        crate::ui::redraw_on(cx, &reach.store);
        cx.spawn(async move |page, cx| {
            let cards = cx.background_spawn(async { gpus::count() }).await;
            let _ = page.update(cx, |page: &mut Apps, cx| {
                page.cards = cards;
                cx.notify();
            });
        })
        .detach();
        Apps { reach: reach.clone(), cards: 0 }
    }
}

impl Render for Apps {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.reach.store.read(cx);
        let opened: Vec<AnyElement> = Opens::ALL
            .into_iter()
            .enumerate()
            .map(|(index, opens)| {
                let (at, otherwise) = opens.kept();
                let command = store.words(at).filter(|command| !command.is_empty()).map_or_else(|| otherwise.to_string(), |command| command.join(" "));
                let nav = self.reach.nav.clone();
                rsx! {
                    <div class="flex flex-col flex-none">
                        {...(index > 0).then(rule)}
                        <div
                            base={leads(opens.glyph(), opens.title(), command)}
                            id={("opens", index)}
                            onClick={move |_, window, cx| nav.go(Page::OpensWith(opens), window, cx)}
                        />
                    </div>
                }
                .into_any_element()
            })
            .collect();
        let (to_all, to_cards) = (self.reach.nav.clone(), self.reach.nav.clone());

        rsx! {
            <div base={page()}>
                {section_title("Default applications", true)}
                <div base={group()}>{...opened}</div>
                {section_title("App preferences", false)}
                <div base={group()}>
                    <div base={leads("apps", "All apps", "Choose favourite and hidden apps")} id="all" onClick={move |_, window, cx| to_all.go(Page::AllApps, window, cx)} />
                    {...(self.cards > 1).then(|| rsx! {
                        <div class="flex flex-col flex-none">
                            {rule()}
                            <div base={leads("memory", "Graphics cards", "Choose the GPU each app uses")} id="cards" onClick={move |_, window, cx| to_cards.go(Page::AppGpus, window, cx)} />
                        </div>
                    })}
                </div>
            </div>
        }
    }
}

/// What a list of applications is for.
#[derive(Clone, Copy, PartialEq)]
pub enum Purpose {
    /// Looking at one: a row leads to the page about it.
    Browse,
    /// Choosing the program something opens with.
    Choose(Opens),
    /// Giving each a graphics card.
    Cards,
}

/// The order is independent of the search text. Match each favourite
/// pattern once per app when the source changes, never during a redraw.
#[derive(Clone, Copy)]
struct Ranked {
    index: usize,
    favourite: bool,
    assigned: bool,
}

fn rank(apps: &[App], favourites: &[String], assigned: &BTreeMap<String, String>) -> Vec<Ranked> {
    let mut order: Vec<_> = apps.iter().enumerate().map(|(index, app)| Ranked {
        index,
        favourite: matches_any(favourites, &app.id),
        assigned: assigned.contains_key(&app.id),
    }).collect();
    order.sort_by_key(|row| (!row.favourite, !row.assigned));
    order
}

/// Prepare just the visible rows on search or settings changes. A redraw
/// can then reuse the labels and checkmarks without parsing command lines.
struct Shown {
    index: usize,
    favourite: bool,
    chosen: bool,
    name: SharedString,
    comment: SharedString,
}

fn matching(apps: &[App], order: &[Ranked], query: &str, chosen: &[String]) -> impl Iterator<Item = Shown> {
    order.iter()
        .filter(move |row| query.is_empty() || apps[row.index].haystack.contains(query))
        .take(MOST_SHOWN)
        .map(move |row| {
            let app = &apps[row.index];
            Shown {
                index: row.index,
                favourite: row.favourite,
                chosen: !chosen.is_empty() && words(&app.exec) == chosen,
                name: app.name.as_str().into(),
                comment: app.comment.as_str().into(),
            }
        })
}

pub struct AppList {
    reach: Reach,
    purpose: Purpose,
    search: Entity<Field>,
    apps: Vec<App>,
    order: Vec<Ranked>,
    shown: Vec<Shown>,
    /// Icon files by icon name, found for the rows that have been shown.
    icons: HashMap<String, Option<PathBuf>>,
    images: Pictures,
    icons_changed: bool,
    loading_icons: bool,
    cards: Vec<Gpu>,
    assigned: BTreeMap<String, String>,
    looked: bool,
}

impl AppList {
    pub fn new(purpose: Purpose, reach: &Reach, window: &mut Window, cx: &mut Context<Self>) -> AppList {
        let follow = cx.observe(&reach.store, |list: &mut AppList, _, cx| list.reorder(cx));
        cx.on_release(move |_, _| drop(follow)).detach();
        let search = cx.new(|cx| Field::new("Search the apps on this machine", cx));
        cx.subscribe(&search, |list: &mut AppList, _, _: &FieldEvent, cx| list.filter(cx)).detach();
        window.focus(&search.focus_handle(cx), cx);

        cx.spawn(async move |list, cx| {
            let found = cx
                .background_spawn(async move {
                    let cards = if purpose == Purpose::Cards { (gpus::list(), gpus::assignments()) } else { Default::default() };
                    (apps::load(), cards)
                })
                .await;
            let _ = list.update(cx, |list: &mut AppList, cx| {
                let (apps, (cards, assigned)) = found;
                (list.apps, list.cards, list.assigned, list.looked) = (apps, cards, assigned, true);
                list.reorder(cx);
            });
        })
        .detach();

        AppList {
            reach: reach.clone(),
            purpose,
            search,
            apps: Vec::new(),
            order: Vec::new(),
            shown: Vec::with_capacity(MOST_SHOWN),
            icons: HashMap::new(),
            images: Pictures::new(cx),
            icons_changed: false,
            loading_icons: false,
            cards: Vec::new(),
            assigned: Default::default(),
            looked: false,
        }
    }

    fn reorder(&mut self, cx: &mut Context<Self>) {
        let favourites = self.reach.store.read(cx).words(shell("launcher.favouriteApps")).unwrap_or_default();
        self.order = rank(&self.apps, &favourites, &self.assigned);
        self.filter(cx);
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let chosen = match self.purpose {
            Purpose::Choose(opens) => {
                let (at, otherwise) = opens.kept();
                self.reach.store.read(cx).words(at)
                    .filter(|command| !command.is_empty())
                    .unwrap_or_else(|| vec![otherwise.to_string()])
            }
            _ => Vec::new(),
        };
        self.shown.clear();
        self.shown.extend(matching(&self.apps, &self.order, &query, &chosen));
        self.icons_changed = true;
        cx.notify();

        self.resolve_icons(cx);
    }

    /// Keep a single batch in flight. Once it finishes, check the latest
    /// search so intermediate keystrokes cannot build a queue of disk walks.
    fn resolve_icons(&mut self, cx: &mut Context<Self>) {
        if self.loading_icons {
            return;
        }
        let mut wanted = Vec::new();
        for row in &self.shown {
            let icon = &self.apps[row.index].icon;
            if !self.icons.contains_key(icon) {
                self.icons.insert(icon.clone(), None);
                wanted.push(icon.clone());
            }
        }
        if wanted.is_empty() {
            return;
        }
        self.loading_icons = true;
        cx.spawn(async move |list, cx| {
            let found = cx
                .background_spawn(async move {
                    let icons = Icons::new();
                    wanted.into_iter().map(|icon| {
                        let found = icons.resolve(&icon).map(PathBuf::from);
                        (icon, found)
                    }).collect::<HashMap<_, _>>()
                })
                .await;
            let _ = list.update(cx, |list: &mut AppList, cx| {
                list.loading_icons = false;
                if list.shown.iter().any(|row| matches!(found.get(&list.apps[row.index].icon), Some(Some(_)))) {
                    list.icons_changed = true;
                    cx.notify();
                }
                list.icons.extend(found);
                list.resolve_icons(cx);
            });
        })
        .detach();
    }

    fn pressed(&mut self, source: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.apps.get(source) else { return };
        match self.purpose {
            Purpose::Browse => self.reach.nav.go(Page::App { id: app.id.clone(), name: app.name.clone() }, window, cx),
            Purpose::Choose(opens) => {
                let command: Vec<Value> = words(&app.exec).into_iter().map(Value::from).collect();
                self.reach.store.update(cx, |store, cx| store.set(opens.kept().0, command.into(), cx));
                self.reach.nav.back(window, cx);
            }
            Purpose::Cards => {}
        }
    }

    fn assign(&mut self, source: usize, card: Option<usize>, cx: &mut Context<Self>) {
        let id = self.apps[source].id.clone();
        let slot = card.map(|i| self.cards[i].slot.clone());
        match &slot {
            Some(slot) => self.assigned.insert(id.clone(), slot.clone()),
            None => self.assigned.remove(&id),
        };
        self.reach.store.update(cx, |store, _| store.run(format!("card {id}"), move || gpus::assign(&id, slot.as_deref())));
        self.reorder(cx);
    }

    fn icon(&self, app: &App) -> AnyElement {
        let file = self.icons.get(&app.icon).and_then(Clone::clone);
        match file {
            Some(file) => rsx! { <img src={file} class="flex-none size-[26px]" object_fit={ObjectFit::Contain} /> }.into_any_element(),
            None => rsx! { <div class="flex-none size-[26px]" /> }.into_any_element(),
        }
    }
}

impl Render for AppList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep all forty results through scrolling, but release decoded
        // pictures once the search has moved on to different apps.
        if self.icons_changed {
            let paths = self.shown.iter().filter_map(|row| self.icons.get(&self.apps[row.index].icon)?.clone());
            self.images.keep_only(paths, window, cx);
            self.icons_changed = false;
        }
        let (shown, all) = (&self.shown, self.apps.len());
        let more = self.looked && shown.len() == MOST_SHOWN && all > MOST_SHOWN;

        let rows: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let source = row.index;
                let app = &self.apps[source];
                let line = rsx! {
                    <div class="flex flex-none items-center gap-[13px] min-h-[48px] py-[7px]">
                        {self.icon(app)}
                        <div class="flex flex-col flex-1 gap-[2px] min-w-[0px]">
                            <div class="truncate" text_size={px(13.)}>{row.name.clone()}</div>
                            {...(!row.comment.is_empty()).then(|| rsx! {
                                <div class="truncate" text_size={px(12.5)} text_color={theme::text_dim()}>{row.comment.clone()}</div>
                            })}
                        </div>
                    </div>
                };
                let trailing: Vec<AnyElement> = match self.purpose {
                    Purpose::Cards => {
                        let given = self.assigned.get(&app.id);
                        let base = source * (self.cards.len() + 1);
                        let default = rsx! {
                            <div
                                base={chip("Default", given.is_none())}
                                id={("card", base)}
                                onClick={cx.listener(move |list, _, _, cx| list.assign(source, None, cx))}
                            />
                        };
                        let cards = self.cards.iter().enumerate().map(|(card, gpu)| {
                            rsx! {
                                <div
                                    base={chip(gpu.name.clone(), given == Some(&gpu.slot))}
                                    id={("card", base + card + 1)}
                                    onClick={cx.listener(move |list, _, _, cx| list.assign(source, Some(card), cx))}
                                />
                            }
                            .into_any_element()
                        });
                        std::iter::once(default.into_any_element()).chain(cards).collect()
                    }
                    _ => [
                        row.favourite.then(|| glyph("favorite", px(16.)).text_color(theme::accent()).into_any_element()),
                        row.chosen.then(|| chosen_mark().into_any_element()),
                        (self.purpose == Purpose::Browse).then(|| glyph("chevron_right", px(18.)).text_color(theme::text_faint()).into_any_element()),
                    ]
                    .into_iter()
                    .flatten()
                    .collect(),
                };
                rsx! {
                    <div class="flex flex-col flex-none">
                        {...(index > 0).then(rule)}
                        <div
                            base={if self.purpose == Purpose::Cards { line } else { pressable(line) }}
                            id={("app", source)}
                            onClick={cx.listener(move |list, _, window, cx| list.pressed(source, window, cx))}
                        >
                            <div class="flex flex-none items-center gap-[6px]">{...trailing}</div>
                        </div>
                    </div>
                }
                .into_any_element()
            })
            .collect();
        let nothing_found = self.looked && rows.is_empty();

        rsx! {
            <div base={page()} image_cache={self.images.cache()}>
                {searched(&self.search, self.search.read(cx).is_focused())}
                <div base={group()}>
                    {...rows}
                    {...nothing_found.then(|| nothing("search_off", "No matching apps"))}
                </div>
                {...more.then(|| rsx! {
                    <div class="pt-[12px]" text_size={px(12.)} text_color={theme::text_faint()}>
                        {format!("Showing the first {MOST_SHOWN} of {all}. Search to narrow the list.")}
                    </div>
                })}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, exec: &str) -> App {
        App {
            id: id.into(), name: id.into(), comment: String::new(), icon: String::new(),
            exec: exec.into(), terminal: false, haystack: id.into(),
            name_lower: id.into(), keywords: String::new(),
        }
    }

    #[test]
    fn favourites_win_then_gpu_preferences_then_the_original_order() {
        let apps = ["one", "two", "pin-one", "pin-two", "last"].map(|id| app(id, ""));
        let assigned = BTreeMap::from([("two".into(), "gpu".into()), ("pin-two".into(), "gpu".into())]);
        let order = rank(&apps, &["^pin-".into()], &assigned);
        assert_eq!(order.iter().map(|row| row.index).collect::<Vec<_>>(), [3, 2, 1, 0, 4]);
        assert_eq!(order.iter().filter(|row| row.favourite).count(), 2);
    }

    #[test]
    fn checkmarks_follow_the_command_across_search_and_default_changes() {
        let apps = [app("one", r#"open "a b" """#), app("two", "open 'a b' ''"), app("plain", "open a b")];
        let order = rank(&apps, &["two".into()], &BTreeMap::new());
        let marks = |query: &str, chosen: &[String]| matching(&apps, &order, query, chosen)
            .filter(|row| row.chosen).map(|row| row.index).collect::<Vec<_>>();
        let command = ["open".into(), "a b".into(), "".into()];
        assert_eq!(marks("", &command), [1, 0]);
        assert_eq!(marks("one", &command), [0]);
        assert_eq!(marks("", &words("open a b")), [2]);
        assert!(marks("", &[]).is_empty());
    }

    #[test]
    fn search_can_reach_an_app_beyond_the_visible_limit() {
        let mut apps = (0..MOST_SHOWN).map(|_| app("other", "x")).collect::<Vec<_>>();
        apps.push(app("last", "foot"));
        let order = rank(&apps, &[], &BTreeMap::new());
        let chosen = ["foot".into()];
        assert_eq!(matching(&apps, &order, "", &chosen).count(), MOST_SHOWN);
        let row = matching(&apps, &order, "last", &chosen).next().unwrap();
        assert_eq!(row.index, MOST_SHOWN);
        assert_eq!(row.name.as_ref(), "last");
        assert!(row.chosen);
    }

    #[test]
    fn a_command_line_is_split_where_a_shell_would_split_it() {
        assert_eq!(words("kitty"), ["kitty"]);
        assert_eq!(words("  foot   --server  "), ["foot", "--server"]);
        assert_eq!(words(r#"sh -c "echo two words""#), ["sh", "-c", "echo two words"]);
        assert_eq!(words("env NAME='a b' run"), ["env", "NAME=a b", "run"]);
        assert_eq!(words(r#"open """#), ["open", ""], "an empty argument is still one");
        assert!(words("").is_empty());
    }
}
