//! The centre: everything that has arrived and not been dealt with, under
//! the name of whoever sent it.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use cae_core::notifs::{Notification, reason};
use gpui::{
    AnyElement, App, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent, Resource, SharedString, Styled, Window, div,
    prelude::*, px,
};

use super::column::{ASIDE, CENTRE, Column};
use super::drag::What;
use super::parts::{self, CRITICAL, Message};
use crate::theme;
use crate::ui::controls::round;
use crate::ui::glyph::glyph;
use crate::ui::rsx;

struct Row {
    source: usize,
    notif: Arc<Notification>,
    message: OnceCell<Rc<Message>>,
}

impl Row {
    fn message(&self) -> &Rc<Message> {
        self.message.get_or_init(|| Message::new(&self.notif))
    }
}

fn same_text(old: &Notification, next: &Notification) -> bool {
    old.summary == next.summary && old.body == next.body
}

#[derive(Default)]
pub(super) struct Group {
    app: SharedString,
    rows: Vec<Row>,
    urgency: u8,
    image: Option<usize>,
    icon: Option<usize>,
}

/// Progress, popup expiry and DND changes usually leave every heading in
/// place. Keep the existing rows while their source positions and the
/// fields used by group headings still match.
pub(super) fn refresh(groups: &mut [Group], list: &[Arc<Notification>]) -> bool {
    let mut count = 0;
    for row in groups.iter_mut().flat_map(|group| &mut group.rows) {
        let Some(next) = list.get(row.source) else { return false };
        count += 1;
        if Arc::ptr_eq(&row.notif, next) {
            continue;
        }
        let old = &row.notif;
        if old.id != next.id || old.app_name != next.app_name || old.urgency != next.urgency
            || old.image != next.image || old.app_icon != next.app_icon
        {
            return false;
        }
        if !same_text(old, next) {
            row.message.take();
        }
        row.notif = next.clone();
    }
    count == list.len()
}

/// Newest first. Compute each heading once per regroup. Reuse formatted
/// text for unchanged rows, including replacements that only change progress.
pub(super) fn grouped(list: &[Arc<Notification>], mut previous: Vec<Group>) -> Vec<Group> {
    // Only rendered rows have text to carry over. Drain the rows so
    // their allocations can be reused even when the group order changes.
    let mut cached = HashMap::new();
    for group in &mut previous {
        for row in group.rows.drain(..) {
            if let Some(message) = row.message.into_inner() {
                cached.insert(row.notif.id, (row.notif, message));
            }
        }
    }
    let count = previous.len().min(list.len());
    let mut groups = Vec::<Group>::with_capacity(count);
    let mut positions = HashMap::with_capacity(count);
    let mut spare = previous.into_iter();
    for (source, notif) in list.iter().enumerate() {
        let index = if groups.last().is_some_and(|group| group.app.as_str() == notif.app_name) {
            groups.len() - 1
        } else {
            *positions.entry(notif.app_name.as_str()).or_insert_with(|| {
                let rows = spare.next().map(|g| g.rows).unwrap_or_else(|| Vec::with_capacity(1));
                groups.push(Group { app: notif.app_name.as_str().into(), rows, ..Group::default() });
                groups.len() - 1
            })
        };
        let group = &mut groups[index];
        group.urgency = group.urgency.max(notif.urgency);
        if group.image.is_none() && !notif.image.is_empty() {
            group.image = Some(group.rows.len());
        }
        if group.icon.is_none() && !notif.app_icon.is_empty() {
            group.icon = Some(group.rows.len());
        }
        let message = cached.remove(&notif.id)
            .filter(|(old, _)| Arc::ptr_eq(old, notif) || same_text(old, notif))
            .map(|(_, msg)| OnceCell::from(msg))
            .unwrap_or_default();
        group.rows.push(Row { source, notif: notif.clone(), message });
    }
    // A large group may have given its buffer to a much smaller one.
    if groups.capacity() > 2 * groups.len() {
        groups.shrink_to_fit();
    }
    for group in &mut groups {
        if group.rows.capacity() > 2 * group.rows.len() {
            group.rows.shrink_to_fit();
        }
    }
    groups
}

impl Column {
    fn row(&self, row: &Row, expanded: bool, cx: &Context<Self>) -> AnyElement {
        let notif = &row.notif;
        let id = notif.id;
        let message = row.message();
        let closing = self.feeds.server.clone();
        rsx! {
            <div
                id={("row", id as usize)}
                class="relative flex flex-col flex-none ml-[-8px]"
                left={px(self.pulled(&What::Row(id)))}
                rounded={px(10.)}
                when={(expanded, |row| row.mb(px(5.)).p(px(12.)).bg(theme::glass_well()))}
                when={(!expanded, |row| row.py(px(3.)).px(px(8.)))}
                onMouseDown={(MouseButton::Left, cx.listener(move |column, _, _, cx| {
                    column.press(What::Row(id), f32::from(CENTRE));
                    cx.notify();
                }))}
                onMouseDown={(MouseButton::Middle, move |_: &MouseDownEvent, _: &mut Window, _: &mut App| {
                    closing.close(id, reason::DISMISSED)
                })}
            >
                <div class="flex items-baseline gap-[8px] min-w-[0px]" text_size={px(13.)}>
                    <div
                        class="min-w-[0px]"
                        text_color={if notif.urgency == CRITICAL { theme::alert() } else { theme::text() }}
                        when={(expanded, |summary| summary.flex_1().font_weight(FontWeight::MEDIUM))}
                        when={(!expanded, |summary| summary.flex_none().max_w(gpui::relative(0.62)).truncate())}
                    >
                        {message.summary.clone()}
                    </div>
                    {...(!expanded && !message.preview().is_empty()).then(|| rsx! {
                        <div class="flex-1 min-w-[0px] truncate" text_color={theme::text_dim()}>
                            {message.preview().clone()}
                        </div>
                    })}
                    {...expanded.then(|| parts::time(notif.time, self.now))}
                </div>
                {...(expanded && !notif.body.is_empty()).then(|| message.body(id))}
                {...expanded.then(|| self.actions(notif, message, cx))}
            </div>
        }
        .into_any_element()
    }

    /// Everything one application sent, under its name. Newest first.
    fn group(
        &self, index: usize, group: &Group, cx: &Context<Self>,
        shown: Option<&mut Vec<Resource>>,
    ) -> AnyElement {
        let app = &group.app;
        let notifs = &group.rows;
        let newest = &notifs[0].notif;
        let expanded = self.centre.unfolded.contains(app.as_str());
        let listed = if expanded { notifs.len() } else { (self.config.group_preview_num.max(1) as usize).min(notifs.len()) };
        let image = group.image.map_or("", |i| notifs[i].notif.image.as_str());
        let app_icon = group.icon.map_or("", |i| notifs[i].notif.app_icon.as_str());
        if let Some(shown) = shown {
            shown.extend(parts::pictures(image, app_icon));
        }

        let name = if app.is_empty() { SharedString::from("Unknown") } else { app.clone() };
        let (pressed, flipped, toggled) = (app.clone(), app.clone(), app.clone());
        let closing = self.feeds.server.clone();
        let thrown = app.clone();
        let flip = |column: &mut Column, app: &str| {
            if !column.centre.unfolded.remove(app) {
                column.centre.unfolded.insert(app.to_string());
            }
        };

        rsx! {
            <div class="flex flex-col flex-none">
                <div
                    id={("group", index)}
                    class="relative flex items-center gap-[10px]"
                    left={px(self.pulled(&What::Group(app.clone())))}
                    // Swiping the heading throws away everything the
                    // application sent.
                    onMouseDown={(MouseButton::Left, cx.listener(move |column, _, _, cx| {
                        column.press(What::Group(pressed.clone()), f32::from(CENTRE));
                        cx.notify();
                    }))}
                    onMouseDown={(MouseButton::Middle, move |_: &MouseDownEvent, _: &mut Window, _: &mut App| {
                        closing.close_app(&thrown)
                    })}
                    onMouseDown={(MouseButton::Right, cx.listener(move |column, _, _, cx| {
                        flip(column, &flipped);
                        cx.notify();
                    }))}
                >
                    {parts::avatar(newest, image, app_icon, group.urgency, true)}
                    <div class="flex-1 min-w-[0px] truncate" text_size={px(14.)} font_weight={FontWeight::MEDIUM}>
                        {name}
                    </div>
                    {parts::time(newest.time, self.now)}
                    <div
                        id={("count", index)}
                        class="flex flex-none items-center gap-[2px] h-[26px] pl-[9px] pr-[4px] cursor-pointer"
                        rounded={px(8.)}
                        bg={if expanded { theme::highlight() } else { theme::glass_tile() }}
                        text_size={px(12.)}
                        font_features={theme::tabular()}
                        text_color={if expanded { theme::accent() } else { theme::text_dim() }}
                        hover={|style| style.bg(theme::white(0.13)).text_color(theme::text())}
                        onMouseDown={(MouseButton::Left, |_: &MouseDownEvent, _: &mut Window, cx: &mut App| cx.stop_propagation())}
                        onClick={cx.listener(move |column, _, _, cx| {
                            flip(column, &toggled);
                            cx.notify();
                        })}
                    >
                        {notifs.len().to_string()}
                        {glyph(if expanded { "expand_less" } else { "expand_more" }, px(18.))}
                    </div>
                </div>
                // Under the name rather than under the face, so that a group
                // reads as one thing with a face and the rows as what it said.
                <div class="flex flex-col gap-[2px] pt-[4px] pl-[42px]">
                    {for notif in &notifs[..listed] {
                        {self.row(notif, expanded, cx)}
                    }}
                </div>
            </div>
        }
        .into_any_element()
    }

    pub(super) fn centre(&self, cx: &Context<Self>, mut shown: Option<&mut Vec<Resource>>) -> AnyElement {
        let feed = &self.feeds.notifs.read(cx).value;
        let count = feed.list.len();
        let title = match count {
            0 => "Notifications".to_string(),
            1 => "1 notification".to_string(),
            many => format!("{many} notifications"),
        };

        let (dnd, quietening, clearing) = (feed.dnd, self.feeds.server.clone(), self.feeds.server.clone());
        let aside = self.centre.aside.map_or(0., |aside| aside.value()) * crate::ease::travel(ASIDE);
        rsx! {
            <div
                id="centre"
                class="absolute flex flex-col gap-[16px] pt-[18px] px-[18px] pb-[12px]"
                top={px(6.)}
                bottom={px(12.)}
                right={px(12. - aside)}
                w={CENTRE}
                opacity={self.centre.shown.map_or(1., |shown| shown.value())}
                rounded={theme::RADIUS}
                bg={theme::panel()}
                shadow={theme::panel_shadows()}
                text_color={theme::text()}
                onHover={cx.listener(|column, hovered: &bool, _, cx| column.centre_hovered(*hovered, cx))}
            >
                {self.reachable()}
                <div class="flex flex-none items-center gap-[6px] min-h-[28px]">
                    <div class="flex-1 min-w-[0px] font-medium" text_size={px(17.)}>{title}</div>
                    <div
                        base={round(if dnd { "do_not_disturb_on" } else { "do_not_disturb_off" }, dnd)}
                        id="dnd"
                        onClick={move |_, _, _| quietening.set_dnd(!dnd)}
                    />
                    {...(count > 0).then(|| rsx! {
                        <div base={round("clear_all", false)} id="clear" onClick={move |_, _, _| clearing.clear()} />
                    })}
                </div>
                {...dnd.then(|| rsx! {
                    <div class="flex-none" text_size={px(13.)} line_height={px(19.)} text_color={theme::text_dim()}>
                        {"Do not disturb is on. New notifications land here without popping up."}
                    </div>
                })}
                {if count == 0 {
                    rsx! {
                        <div class="flex flex-1 items-center justify-center" text_size={px(14.)} text_color={theme::text_dim()}>
                            {"All caught up"}
                        </div>
                    }
                    .into_any_element()
                } else {
                    rsx! {
                        // Room at the sides for a row to be pulled sideways
                        // without the scroller clipping it against the text.
                        <div id="groups" class="flex flex-col flex-1 gap-[20px] min-h-[0px] mx-[-8px] px-[8px] pt-[2px] pb-[8px] overflow-y-scroll">
                            {for (index, group) in self.centre.groups.iter().enumerate() {
                                {self.group(index, group, cx, shown.as_deref_mut())}
                            }}
                        </div>
                    }
                    .into_any_element()
                }}
            </div>
        }
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_tracks_interleaved_sources_and_invalidates_changed_messages() {
        let mut list = ["Files", "Chat", "Files"].into_iter().enumerate().map(|(i, app)| {
            Arc::new(Notification { id: i as u32, app_name: app.into(), body: "before".into(), ..Default::default() })
        }).collect::<Vec<_>>();
        let mut groups = grouped(&list, Vec::new());
        let formatted = groups[0].rows[1].message().clone();
        Arc::make_mut(&mut list[2]).progress = Some(83);
        assert!(refresh(&mut groups, &list));
        assert_eq!(groups[0].rows[1].notif.progress, Some(83));
        assert!(Rc::ptr_eq(&formatted, groups[0].rows[1].message()));

        Arc::make_mut(&mut list[2]).body = "after".into();
        assert!(refresh(&mut groups, &list));
        assert_eq!(groups[0].rows[1].message().preview().as_str(), "after");
        assert!(!refresh(&mut groups, &list[..2]));
        list.swap(0, 2);
        assert!(!refresh(&mut groups, &list));
        list.swap(0, 2);
        Arc::make_mut(&mut list[1]).image = "new.png".into();
        assert!(!refresh(&mut groups, &list));
        let mut rebuilt = grouped(&list, groups);
        assert_eq!(rebuilt[1].image, Some(0));
        list.push(Arc::new(Notification { id: 4, ..Default::default() }));
        assert!(!refresh(&mut rebuilt, &list));
    }

    #[test]
    fn large_group_buffers_retire_when_the_history_changes_shape() {
        let list = |apps: usize| (0..300).map(|id| Arc::new(Notification {
            id, app_name: (id as usize % apps).to_string(), ..Default::default()
        })).collect::<Vec<_>>();
        let mut groups = Vec::new();
        for apps in [1, 300, 12, 150, 1, 300] {
            groups = grouped(&list(apps), groups);
            assert_eq!(groups.len(), apps);
            assert!(groups.capacity() <= apps * 2);
            assert!(groups.iter().all(|g| g.rows.capacity() <= g.rows.len() * 2));
            assert_eq!(groups.iter().map(|g| g.rows.len()).sum::<usize>(), 300);
        }
    }

    #[test]
    fn headings_and_cached_rows_follow_replacements_and_removals() {
        let first = Notification {
            id: 1, app_name: "Files".into(), body: "<b>Copying</b>".into(), ..Default::default()
        };
        let older = Notification {
            id: 2, app_name: "Files".into(), image: "old.png".into(), urgency: CRITICAL, ..Default::default()
        };
        let groups = grouped(&[Arc::new(first.clone()), Arc::new(older)], Vec::new());
        assert_eq!(groups[0].image, Some(1));
        assert_eq!(groups[0].urgency, CRITICAL);
        let formatted = groups[0].rows[0].message().clone();
        assert!(groups[0].rows[1].message.get().is_none());

        let mut next = first;
        next.progress = Some(50);
        let groups = grouped(&[Arc::new(next.clone())], groups);
        assert!(Rc::ptr_eq(&formatted, groups[0].rows[0].message()));
        assert!(groups[0].image.is_none());
        next.body = "Complete".into();
        let groups = grouped(&[Arc::new(next)], groups);
        assert_eq!(groups[0].rows[0].message().preview().as_str(), "Complete");
        assert!(grouped(&[], groups).is_empty());
    }
}
