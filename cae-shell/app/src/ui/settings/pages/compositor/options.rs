//! Search and edit the options reported by Hyprland.

use std::collections::HashMap;

use cae_core::hyprmod::{self, HyprOption};
use gpui::{AnyElement, Context, Entity, Focusable, IntoElement, Render, SharedString, Window, div, prelude::*, px};
use serde_json::Value;

use crate::theme;
use crate::ui::controls::switch;
use crate::ui::field::{Field, FieldEvent};
use crate::ui::rsx;
use crate::ui::settings::frame::{Commit, Reach};
use crate::ui::settings::rows::{group, nothing, page, press, row, rule, searched, typed};
use crate::ui::settings::store::Store;

/// As many options as are shown at once: there are several hundred, and the
/// search is how any one of them is reached.
const MOST_SHOWN: usize = 40;

pub struct Options {
    reach: Reach,
    search: Entity<Field>,
    options: Vec<HyprOption>,
    shown: Vec<Shown>,
    overridden: serde_json::Map<String, Value>,
    // Schema indices stay stable as search and overrides reorder the rows.
    fields: HashMap<usize, (Entity<Field>, gpui::Subscription)>,
    // Empty and space-padded edits differ from the value sent to Hyprland.
    drafts: HashMap<usize, String>,
    looked: bool,
    reload: bool,
    reading: Option<gpui::Task<()>>,
}

/// Keep labels for the visible results across redraws of the focused editor.
struct Shown {
    source: usize,
    name: SharedString,
    note: SharedString,
}

fn shown(source: usize, option: &HyprOption) -> Shown {
    let note = match (option.min, option.max) {
        (Some(min), Some(max)) => format!("{} From {min} to {max}", option.description).into(),
        _ => option.description.as_str().into(),
    };
    Shown { source, name: option.name.as_str().into(), note }
}

/// Keep only the visible rows, with overridden options first. A late
/// override can still displace the last ordinary result.
fn matching(options: &[HyprOption], overridden: &serde_json::Map<String, Value>, query: &str) -> Vec<usize> {
    let mut changed = Vec::new();
    let mut others = Vec::new();
    for (index, option) in options.iter().enumerate() {
        let priority = overridden.contains_key(&option.name);
        if !priority && others.len() + changed.len() >= MOST_SHOWN {
            continue;
        }
        if query.is_empty() || option.name.contains(query) || option.description.to_lowercase().contains(query) {
            if priority {
                changed.push(index);
                if changed.len() == MOST_SHOWN {
                    break;
                }
            } else {
                others.push(index);
            }
        }
    }
    changed.extend(others.into_iter().take(MOST_SHOWN - changed.len()));
    changed
}

/// Keep the same editor (selection and IME included) for surviving rows.
/// A row can leave the list just before GPUI delivers its blur callback.
fn update_fields<T>(
    fields: &mut HashMap<usize, T>,
    options: &[HyprOption],
    shown: &[usize],
    focused: Option<usize>,
    mut create: impl FnMut(usize) -> T,
) {
    fields.retain(|source, _| Some(*source) == focused || shown.contains(source));
    for &source in shown {
        if !options[source].default.is_boolean() {
            fields.entry(source).or_insert_with(|| create(source));
        }
    }
}

fn value<'a>(option: &'a HyprOption, overridden: &'a serde_json::Map<String, Value>) -> &'a Value {
    overridden.get(&option.name).unwrap_or(if option.current.is_null() { &option.default } else { &option.current })
}

// Keep editor indices stable even if the compositor reorders its descriptions.
fn refresh_current(options: &mut [HyprOption], found: Vec<HyprOption>) {
    let mut latest: HashMap<_, _> = found.into_iter().map(|option| (option.name, option.current)).collect();
    for option in options {
        if let Some(current) = latest.remove(&option.name) {
            option.current = current;
        }
    }
}

/// Keep only drafts that would not survive a round trip through the saved value.
fn finish_edit(drafts: &mut HashMap<usize, String>, source: usize, text: &str, current: &Value) -> Option<Value> {
    let said = text.trim();
    if said.is_empty() || said != text {
        drafts.insert(source, text.to_owned());
    } else {
        drafts.remove(&source);
    }
    (!said.is_empty() && said != as_typed(current)).then(|| said.into())
}

impl Options {
    pub fn new(reach: &Reach, window: &mut Window, cx: &mut Context<Self>) -> Options {
        let search = cx.new(|cx| Field::new("Search Hyprland's options", cx));
        cx.subscribe_in(&search, window, |page: &mut Options, _, _: &FieldEvent, window, cx| page.make_fields(window, cx)).detach();
        window.focus(&search.focus_handle(cx), cx);

        let mut page = Options {
            reach: reach.clone(), search, options: Vec::new(), shown: Vec::new(),
            overridden: Default::default(), fields: HashMap::new(), drafts: HashMap::new(), looked: false,
            reload: true, reading: None,
        };
        Store::follow_saves(&reach.store, &mut page, window, cx, Self::look);
        page
    }

    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A reset can reveal a value from the user's own config. Neither
        // the old live value nor the built-in default tells us what it is.
        if !self.reload && self.reach.store.read(cx).failure.is_none() {
            return;
        }
        self.reload = true;
        self.reading = Some(cx.spawn_in(window, async move |page, cx| {
            let (options, overrides) = cx.background_spawn(async { (hyprmod::schema(), hyprmod::overrides().options) }).await;
            let _ = page.update_in(cx, |page: &mut Options, window, cx| {
                let editing = page.fields.iter().find_map(|(&i, (field, _))| {
                    let field = field.read(cx);
                    (field.is_focused() && field.text() != as_typed(value(&page.options[i], &page.overridden))).then_some(i)
                });
                page.overridden = overrides;
                if page.looked {
                    refresh_current(&mut page.options, options);
                    for (&source, (field, _)) in &page.fields {
                        if page.drafts.contains_key(&source) || editing == Some(source) {
                            continue;
                        }
                        let text = as_typed(value(&page.options[source], &page.overridden));
                        if field.read(cx).text() != text {
                            field.update(cx, |field, cx| field.set_text(text, cx));
                        }
                    }
                } else {
                    page.options = options;
                }
                page.looked = true;
                page.reload = false;
                page.make_fields(window, cx);
            });
        }));
    }

    fn make_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let selected = matching(&self.options, &self.overridden, &query);
        // Use the last painted focus, which is what the next blur event sees.
        let focused = self.fields.iter().find_map(|(&i, (field, _))| field.read(cx).is_focused().then_some(i));
        update_fields(&mut self.fields, &self.options, &selected, focused, |source| {
            let text = self.drafts.get(&source).cloned()
                .unwrap_or_else(|| as_typed(value(&self.options[source], &self.overridden)));
            let field = cx.new(|cx| Field::new("", cx));
            field.update(cx, |field, cx| field.set_text(text, cx));
            let blur = cx.on_blur(&field.focus_handle(cx), window, move |page: &mut Options, window, cx| page.commit(source, window, cx));
            (field, blur)
        });
        self.shown.clear();
        self.shown.extend(selected.into_iter().map(|source| shown(source, &self.options[source])));
        cx.notify();
    }

    fn commit(&mut self, source: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((field, _)) = self.fields.get(&source) else { return };
        let current = value(&self.options[source], &self.overridden);
        let changed = finish_edit(&mut self.drafts, source, field.read(cx).text(), current);
        if !self.shown.iter().any(|row| row.source == source) {
            self.fields.remove(&source);
        }
        if let Some(value) = changed {
            self.set(source, value, window, cx);
        }
    }

    fn set(&mut self, source: usize, value: Value, window: &mut Window, cx: &mut Context<Self>) {
        self.reading = None;
        let name = self.options[source].name.clone();
        let said = as_typed(&value);
        self.overridden.insert(name.clone(), value);
        self.reach.store.update(cx, |store, _| store.run(format!("option {name}"), move || hyprmod::set_option(&name, &said)));
        self.make_fields(window, cx);
    }

    fn reset(&mut self, source: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.reading = None;
        self.reload = true;
        let option = &self.options[source];
        let name = option.name.clone();
        self.overridden.remove(&name);
        self.drafts.remove(&source);
        if let Some((field, _)) = self.fields.get(&source) {
            let text = as_typed(value(option, &self.overridden));
            field.update(cx, |field, cx| field.set_text(text, cx));
        }
        self.reach.store.update(cx, |store, _| store.run(format!("option {name}"), move || hyprmod::unset_option(&name)));
        self.make_fields(window, cx);
    }
}

/// A value the way it is typed: a word without its quotes.
fn as_typed(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_string)
}

impl Render for Options {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (shown, all) = (&self.shown, self.options.len());
        let more = shown.len() == MOST_SHOWN && all > MOST_SHOWN;
        let rows: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let source = item.source;
                let option = &self.options[source];
                let changed = self.overridden.contains_key(&option.name);
                let control = match self.fields.get(&source) {
                    Some((field, _)) => typed(field, field.read(cx).is_focused()).w(px(170.)).into_any_element(),
                    None => {
                        let on = value(option, &self.overridden).as_bool().unwrap_or_default();
                        rsx! { <div id={("flip", index)} class="cursor-pointer" onClick={cx.listener(move |page, _, window, cx| page.set(source, (!on).into(), window, cx))}>{switch(on)}</div> }
                            .into_any_element()
                    }
                };
                rsx! {
                    <div class="flex flex-col flex-none">
                        {...(index > 0).then(rule)}
                        <div base={row(&item.name, &item.note, true)}>
                            {...changed.then(|| rsx! {
                                <div base={press("history", false)} id={("reset", index)} onClick={cx.listener(move |page, _, window, cx| page.reset(source, window, cx))} />
                            })}
                            {control}
                        </div>
                    </div>
                }
                .into_any_element()
            })
            .collect();
        let nothing_found = self.looked && rows.is_empty();

        rsx! {
            <div base={page()} on_action={cx.listener(|page, _: &Commit, window, cx| page.reach.nav.settle(window, cx))}>
                {searched(&self.search, self.search.read(cx).is_focused())}
                <div base={group()}>
                    {...rows}
                    {...nothing_found.then(|| nothing("search_off", "No matching options"))}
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

    #[test]
    fn visible_labels_only_append_complete_ranges() {
        let mut option = HyprOption {
            name: "input:sensitivity".into(), description: "Speed Δ".into(),
            default: 0.into(), current: 0.into(), min: Some(-0.25), max: Some(1.0),
        };
        let item = shown(7, &option);
        assert_eq!(item.source, 7);
        assert_eq!(item.name, "input:sensitivity");
        assert_eq!(item.note, "Speed Δ From -0.25 to 1");
        option.max = None;
        assert_eq!(shown(7, &option).note, "Speed Δ");
        option.description.clear();
        assert!(shown(7, &option).note.is_empty());
        option.max = Some(0.5);
        assert_eq!(shown(7, &option).note, " From -0.25 to 0.5");
    }

    #[test]
    fn reset_reveals_the_configured_value_without_reordering_editors() {
        let option = |name: &str, current: i32| HyprOption {
            name: name.into(), description: String::new(),
            default: 1.into(), current: current.into(), min: None, max: None,
        };
        let mut options = vec![option("border", 14), option("other", 7), option("absent", 12)];
        refresh_current(&mut options, vec![option("other", 8), option("border", 5)]);
        assert_eq!(options, [option("border", 5), option("other", 8), option("absent", 12)]);
    }

    #[test]
    fn search_keeps_visible_editors_and_only_the_pending_blur() {
        let options: Vec<_> = (0..MOST_SHOWN * 10).map(|i| HyprOption {
            name: format!("option-{i}"), description: String::new(),
            default: Value::Null, current: Value::Null, min: None, max: None,
        }).collect();
        let mut fields = HashMap::new();
        let first = (0..MOST_SHOWN).collect::<Vec<_>>();
        update_fields(&mut fields, &options, &first, None, |_| String::new());
        fields.get_mut(&1).unwrap().push_str("typing");
        update_fields(&mut fields, &options, &[2, 1], Some(1), |_| panic!("replaced a surviving field"));
        assert_eq!(fields[&1], "typing");

        for page in 1..10 {
            let start = page * MOST_SHOWN;
            let shown = (start..start + MOST_SHOWN).collect::<Vec<_>>();
            update_fields(&mut fields, &options, &shown, Some(1), |_| String::new());
            assert_eq!(fields.len(), MOST_SHOWN + 1);
            assert_eq!(fields[&1], "typing");
        }
        update_fields(&mut fields, &options, &[], None, |_| unreachable!());
        assert!(fields.is_empty());
    }

    #[test]
    fn restored_text_uses_the_latest_commit_or_unsaved_draft() {
        let option = HyprOption {
            name: "option".into(), description: String::new(),
            default: 1.into(), current: 2.into(), min: None, max: None,
        };
        let mut overrides = serde_json::Map::new();
        let mut drafts = HashMap::new();
        for (text, saved) in [("3", "3"), (" 4 ", "4"), ("", "4"), ("5", "5")] {
            if let Some(next) = finish_edit(&mut drafts, 0, text, value(&option, &overrides)) {
                overrides.insert(option.name.clone(), next);
            }
            assert_eq!(as_typed(value(&option, &overrides)), saved);
            assert_eq!(drafts.get(&0).cloned().unwrap_or_else(|| as_typed(value(&option, &overrides))), text);
        }
        assert!(drafts.is_empty());
    }

    #[test]
    fn late_overrides_precede_ordinary_options_even_when_the_first_page_is_full() {
        let options: Vec<_> = (0..MOST_SHOWN + 2).map(|i| HyprOption {
            name: format!("option-{i}"), description: "Test Value".into(),
            default: Value::Null, current: Value::Null, min: None, max: None,
        }).collect();
        let mut changed = serde_json::Map::new();
        changed.insert(options[MOST_SHOWN].name.clone(), Value::Bool(true));
        let shown = matching(&options, &changed, "value");
        assert_eq!(shown.len(), MOST_SHOWN);
        assert_eq!(&shown[..3], &[MOST_SHOWN, 0, 1]);
        assert_eq!(shown.last(), Some(&(MOST_SHOWN - 2)));
        assert!(matching(&options, &changed, "missing").is_empty());
    }
}
