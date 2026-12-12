//! App-specific favourites and visibility. Resolve only the selected entry
//! and keep its decoded icon for the lifetime of this page.

use std::path::PathBuf;

use cae_core::launcher::apps::{self, App};
use cae_core::launcher::config::matches_any;
use cae_core::launcher::icons::Icons;
use gpui::{AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, ObjectFit, Render, RetainAllImageCache, Window, div, img, prelude::*, px};
use serde_json::Value;

use crate::theme;
use crate::ui::controls::switch;
use crate::ui::rsx;
use crate::ui::settings::frame::Reach;
use crate::ui::settings::rows::{fact, group, page, pressable, row, rule, section_title};
use crate::ui::settings::store::{Source, shell};

/// One application: whether the launcher pins it or hides it, and what it
/// is on disk.
pub struct AppInfo {
    reach: Reach,
    id: String,
    app: Option<App>,
    icon: Option<PathBuf>,
    images: Entity<RetainAllImageCache>,
}

impl AppInfo {
    pub fn new(id: String, reach: &Reach, cx: &mut Context<Self>) -> AppInfo {
        crate::ui::redraw_on(cx, &reach.store);
        let wanted = id.clone();
        cx.spawn(async move |page, cx| {
            let found = cx
                .background_spawn(async move {
                    let app = apps::by_id(&wanted)?;
                    let icon = Icons::new().resolve(&app.icon).map(PathBuf::from);
                    Some((app, icon))
                })
                .await;
            let _ = page.update(cx, |page: &mut AppInfo, cx| {
                if let Some((app, icon)) = found {
                    (page.app, page.icon) = (Some(app), icon);
                }
                cx.notify();
            });
        })
        .detach();
        AppInfo { reach: reach.clone(), id, app: None, icon: None, images: RetainAllImageCache::new(cx) }
    }

    /// Adds this application to one of the launcher's lists, or takes it out.
    fn list_in(&mut self, at: Source, listed: bool, cx: &mut Context<Self>) {
        let id = self.id.clone();
        self.reach.store.update(cx, |store, cx| {
            let mut list = store.words(at).unwrap_or_default();
            list.retain(|entry| *entry != id);
            if listed {
                list.push(id);
            }
            store.set(at, list.into_iter().map(Value::from).collect::<Vec<_>>().into(), cx);
        });
    }

    /// One of the two switches. A list can hold patterns as well as names,
    /// and an application a pattern matches cannot be taken out by name: the
    /// switch says so rather than appearing to do nothing.
    fn listed(&self, label: &'static str, note: &'static str, id: &'static str, at: Source, cx: &mut Context<Self>) -> AnyElement {
        let list = self.reach.store.read(cx).words(at).unwrap_or_default();
        let on = matches_any(&list, &self.id);
        let by_pattern = on && !list.contains(&self.id);
        let note = if by_pattern { "Matched by a pattern in the config file, which is where to change it" } else { note };
        rsx! {
            <div
                base={if by_pattern { row(label, note, false) } else { pressable(row(label, note, true)) }}
                id={id}
                when={(!by_pattern, |row| row.on_click(cx.listener(move |page, _, _, cx| page.list_in(at, !on, cx))))}
            >
                {switch(on)}
            </div>
        }
        .into_any_element()
    }
}

impl Render for AppInfo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(app) = self.app.as_ref() else { return rsx! { <div base={page()} /> } };
        rsx! {
            <div base={page()} image_cache={self.images.clone()}>
                <div class="flex flex-none items-center gap-[16px] pt-[4px] pb-[14px]">
                    {...self.icon.clone().map(|icon| rsx! { <img src={icon} class="flex-none size-[44px]" object_fit={ObjectFit::Contain} /> })}
                    <div class="flex flex-col gap-[3px] min-w-[0px]">
                        <div class="truncate" text_size={px(17.)} font_weight={FontWeight::MEDIUM}>{app.name.clone()}</div>
                        {...(!app.comment.is_empty()).then(|| rsx! {
                            <div class="truncate" text_size={px(12.)} text_color={theme::text_faint()}>{app.comment.clone()}</div>
                        })}
                    </div>
                </div>

                {section_title("In the launcher", true)}
                <div base={group()}>
                    {self.listed("Favourite", "Pin near the top of search results", "favourite", shell("launcher.favouriteApps"), cx)}
                    {rule()}
                    {self.listed("Hidden", "Exclude from search results", "hidden", shell("launcher.hiddenApps"), cx)}
                </div>

                {section_title("On disk", false)}
                <div base={group()}>
                    {fact("Desktop entry", app.id.clone())}
                    {rule()}
                    {fact("Runs", app.exec.clone())}
                </div>
            </div>
        }
    }
}
