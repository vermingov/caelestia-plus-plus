//! The system scan: what the shell needs from the machine, whether it is
//! there, and the offer to put it right.
//!
//! The findings are `cae_core::checkup`'s. What is here is the three states
//! a fix passes through and nothing else: described, confirmed, running.
//! Nothing runs until the exact commands have been on screen and somebody
//! has pressed the button under them.

mod running;

use running::Running;
use cae_core::checkup::{self, Fix, Report, Row, Status};
use gpui::{AppContext, ClipboardItem, Context, Div, FontWeight, IntoElement, Render, SharedString, Styled, Window, div, prelude::*, px};

use super::super::frame::Reach;
use super::super::rows::{button, group, nothing, page, rule, section_title};
use crate::theme;
use crate::ui::glyph::glyph;
use crate::ui::rsx;

/// A fix that has been described and is waiting for a yes.
struct Staged {
    what: SharedString,
    fix: Fix,
}

/// Limit the confirmation to items the startup prompt actually listed.
struct Offer {
    packages: Vec<String>,
    halves: Vec<String>,
}

impl Offer {
    fn remaining(mut self, report: &Report) -> Option<Staged> {
        self.packages.retain(|name| report.packages().any(|pkg| pkg == name));
        let outdated = report.outdated_halves();
        self.halves.retain(|dir| outdated.contains(dir));
        let fix = checkup::everything(&self.packages, &self.halves, &cae_core::about::checkout())?;
        Some(Staged { what: "Install and update what the machine is missing".into(), fix })
    }
}

pub struct Checkup {
    reach: Reach,
    /// None while the first scan is still out.
    report: Option<Report>,
    scanning: bool,
    at: SharedString,
    offer: Option<Offer>,
    staged: Option<Staged>,
    running: Option<Running>,
}

impl Checkup {
    pub fn new(reach: &Reach, cx: &mut Context<Self>) -> Checkup {
        let mut page = Checkup {
            reach: reach.clone(), report: None, scanning: false, at: SharedString::default(),
            offer: None, staged: None, running: None,
        };
        page.scan(cx);
        page
    }

    pub fn offer(&mut self, packages: Vec<String>, halves: Vec<String>, cx: &mut Context<Self>) {
        self.offer = Some(Offer { packages, halves });
        self.scan(cx);
    }

    fn busy(&self) -> bool {
        self.scanning || self.running.as_ref().is_some_and(|run| run.ended.is_none())
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.staged = None;
        self.scanning = true;
        cx.notify();
        cx.spawn(async move |page, cx| {
            // Opening the page schedules this task before the prompt hands
            // over its offer. Take it when the probe actually starts.
            let Ok(offer) = page.update(cx, |page: &mut Checkup, _| page.offer.take()) else { return };
            let report = cx.background_spawn(async { checkup::scan(checkup::Pace::Asked) }).await;
            let _ = page.update(cx, |page: &mut Checkup, cx| {
                page.scanning = false;
                // A later offer needs fresh results. Fold any requests that
                // arrived during this scan into one follow-up.
                if page.offer.is_some() {
                    page.scan(cx);
                    return;
                }
                page.at = crate::clock::now().1.into();
                page.staged = offer.and_then(|offer| offer.remaining(&report));
                page.report = Some(report);
                cx.notify();
            });
        })
        .detach();
    }

    fn stage_row(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(row) = self.report.as_ref().and_then(|report| report.row(id))
            && let Some(fix) = &row.fix
        {
            self.stage(row.name.clone(), fix.clone(), cx);
        }
    }

    fn stage_packages(&mut self, cx: &mut Context<Self>) {
        if let Some(report) = &self.report
            && let Some(fix) = checkup::install_all(&report.missing_packages())
        {
            self.stage("Install everything missing", fix, cx);
        }
    }

    /// Describes a fix and waits. Nothing has run yet at this point.
    fn stage(&mut self, what: impl Into<SharedString>, fix: Fix, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if fix.updates_the_shell {
            self.reach.store.update(cx, super::super::store::Store::request_compositor);
        }
        self.staged = Some(Staged { what: what.into(), fix });
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(staged) = self.staged.take() else { return };
        // The updater is a program of its own, with its own window: it is
        // not a line of shell to be streamed into a card.
        if staged.fix.updates_the_shell {
            cx.notify();
            return super::updates::launch(&self.reach, cx);
        }
        self.running = Some(Running::start(staged, cx));
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = &self.running {
            running.stop(cx);
        }
    }

    fn put_away(&mut self, cx: &mut Context<Self>) {
        if self.running.as_ref().is_some_and(|run| run.ended.is_none()) {
            return;
        }
        self.running = None;
        cx.notify();
    }

    fn copy_log(&mut self, cx: &mut Context<Self>) {
        let Some(running) = &self.running else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(running.text()));
    }
}

/// The colour and the mark a finding wears.
fn mark(status: Status) -> (&'static str, gpui::Hsla) {
    match status {
        Status::Fail => ("error", theme::alert()),
        Status::Warn => ("warning", theme::warn()),
        Status::Info => ("info", theme::text_dim()),
        Status::Ok => ("check_circle", theme::text_faint()),
    }
}

/// One finding: what it is, what it means, and the offer to mend it.
fn finding(row: &Row, mend: Option<impl IntoElement>) -> Div {
    let (symbol, colour) = mark(row.status);
    rsx! {
        <div class="flex flex-none items-start gap-[12px] py-[10px]">
            <div class="flex-none pt-[1px]" text_color={colour}>{glyph(symbol, px(17.))}</div>
            <div class="flex flex-col flex-1 gap-[3px] min-w-[0px]">
                <div class="font-medium" text_size={px(14.)} text_color={theme::text()}>{row.name.clone()}</div>
                <div text_size={px(12.5)} line_height={px(18.)} text_color={theme::text_dim()}>{row.detail.clone()}</div>
            </div>
            {...mend}
        </div>
    }
}

/// The block of commands a fix will run, as they are written.
fn commands(fix: &Fix) -> Div {
    rsx! {
        <div class="flex flex-col flex-none gap-[4px] p-[11px]" rounded={px(11.)} bg={theme::glass_well()}>
            {for command in fix.commands.iter().cloned() {
                <div text_size={px(12.5)} line_height={px(18.)} text_color={theme::text_dim()} font_features={theme::tabular()}>
                    {command}
                </div>
            }}
        </div>
    }
}

fn headline(issues: &[Row], notes: usize, passed: usize) -> SharedString {
    let problems = issues.len();
    let checks = problems + notes + passed;
    if matches!(issues, [issue] if issue.id == "probe") {
        "Scan incomplete".into()
    } else if problems > 0 {
        let needs = if problems == 1 { "needs" } else { "need" };
        format!("{problems} of {checks} checks {needs} attention").into()
    } else if notes > 0 {
        format!("{passed} checks passed · {notes} {}", if notes == 1 { "note" } else { "notes" }).into()
    } else {
        format!("All {checks} checks pass").into()
    }
}

impl Render for Checkup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let report = &self.report;
        let (issues, notes, passed) = report.as_ref().map(Report::sections).unwrap_or_default();
        let problems = issues.len();
        let missing = report.as_ref().map_or(0, |report| report.packages().count());
        let needs_agent = report.as_ref().is_some_and(Report::polkit_missing);
        let says = if self.scanning { "Scanning system…".into() } else { headline(issues, notes.len(), passed.len()) };
        let busy = self.busy();
        let sections = [("Needs attention", issues), ("Information", notes), ("Passed", passed)];

        rsx! {
            <div base={page()}>
                <div class="flex flex-none items-center gap-[14px] p-[18px] mb-[14px]" rounded={theme::RADIUS} bg={theme::glass_tile()}>
                    <div class="flex-none" text_color={if problems > 0 { theme::warn() } else { theme::text_dim() }}>
                        {glyph(if problems > 0 { "troubleshoot" } else { "health_and_safety" }, px(26.))}
                    </div>
                    <div class="flex flex-col flex-1 gap-[2px] min-w-[0px]">
                        <div class="font-medium" text_size={px(16.)}>{says}</div>
                        {...(!self.at.is_empty()).then(|| rsx! {
                            <div text_size={px(11.5)} text_color={theme::text_faint()}>{format!("Last scan at {}", self.at)}</div>
                        })}
                    </div>
                    {...(missing > 0).then(|| rsx! {
                        <div
                            base={button("download", format!("Install {missing} missing"), true)}
                            id="install-all"
                            when={(busy, |button| button.opacity(0.45))}
                            onClick={cx.listener(|page, _, _, cx| page.stage_packages(cx))}
                        />
                    })}
                    <div
                        base={button("refresh", "Scan again", false)}
                        id="scan"
                        when={(busy, |button| button.opacity(0.45))}
                        onClick={cx.listener(|page, _, _, cx| page.scan(cx))}
                    />
                </div>

                {...self.staged.as_ref().map(|staged| {
                    let fix = &staged.fix;
                    rsx! {
                        <div class="flex flex-col flex-none gap-[12px] p-[15px] mb-[10px]" rounded={theme::RADIUS} bg={theme::glass_tile()}>
                            <div text_size={px(13.5)} text_color={theme::text()}>{staged.what.clone()}</div>
                            <div text_size={px(12.5)} line_height={px(18.)} text_color={theme::text_dim()}>{staged.fix.summary.clone()}</div>
                            {...(!staged.fix.commands.is_empty()).then(|| commands(&staged.fix))}
                            {...(staged.fix.root && needs_agent).then(|| rsx! {
                                <div class="flex flex-none items-center gap-[8px]" text_size={px(12.5)} text_color={theme::alert()}>
                                    {glyph("lock", px(15.))}
                                    "Start a polkit agent before running this fix. Without one, the password prompt cannot appear and the fix will hang."
                                </div>
                            })}
                            <div class="flex flex-none items-center gap-[9px]">
                                <div
                                    base={button(if staged.fix.root { "key" } else { "play_arrow" }, if staged.fix.root { "Run as root" } else { "Run" }, true)}
                                    id="confirm"
                                    onClick={cx.listener(|page, _, _, cx| page.confirm(cx))}
                                />
                                <div
                                    base={button("close", "Cancel", false)}
                                    id="cancel-staged"
                                    onClick={cx.listener(|page, _, _, cx| { page.staged = None; cx.notify(); })}
                                />
                                {...fix.root.then(|| rsx! {
                                    <div class="flex-1 min-w-[0px]" text_size={px(11.)} text_color={theme::text_faint()}>
                                        "Asks for your password once"
                                    </div>
                                })}
                            </div>
                        </div>
                    }
                })}

                {...self.running.as_ref().map(|running| {
                    let (stopped, hidden, shown) = running.tail();
                    let (symbol, headline): (_, SharedString) = match (stopped, running.ended) {
                        (true, _) => ("block", format!("{} — stopped", running.what).into()),
                        (_, None) => ("pending", running.what.clone()),
                        (_, Some(0)) => ("task_alt", format!("{} — done", running.what).into()),
                        (_, Some(126 | 127)) => ("lock", "Cancelled at the password prompt, or nothing answered it".into()),
                        (_, Some(code)) => ("error", format!("Stopped at exit {code} — the log shows where").into()),
                    };
                    rsx! {
                        <div class="flex flex-col flex-none gap-[10px] p-[15px] mb-[10px]" rounded={theme::RADIUS} bg={theme::glass_tile()}>
                            <div class="flex flex-none items-center gap-[10px]">
                                <div class="flex-none" text_color={if running.ended == Some(0) { theme::accent() } else { theme::text_dim() }}>
                                    {glyph(symbol, px(18.))}
                                </div>
                                <div class="flex-1 min-w-[0px]" text_size={px(13.)}>{headline}</div>
                                {...(running.ended.is_none() && running.root).then(|| rsx! {
                                    <div class="flex-none" text_size={px(11.)} text_color={theme::text_faint()}>"Waiting on your password"</div>
                                })}
                            </div>
                            {...(hidden > 0).then(|| rsx! {
                                <div text_size={px(11.)} text_color={theme::text_faint()}>{format!("{hidden} earlier lines — copy for all of them")}</div>
                            })}
                            {...(!shown.is_empty()).then(|| rsx! {
                                <div class="flex flex-col flex-none gap-[2px] p-[11px]" rounded={px(11.)} bg={theme::glass_well()}>
                                    {for line in shown {
                                        <div text_size={px(12.)} line_height={px(17.)} text_color={theme::text_dim()} font_features={theme::tabular()}>
                                            {line}
                                        </div>
                                    }}
                                </div>
                            })}
                            <div class="flex flex-none items-center gap-[9px]">
                                {...(running.ended.is_none()).then(|| rsx! {
                                    <div base={button("stop", "Stop", false)} id="stop-fix" onClick={cx.listener(|page, _, _, cx| page.stop(cx))} />
                                })}
                                {...(running.ended.is_some()).then(|| rsx! {
                                    <div base={button("check", "Close", false)} id="close-fix" onClick={cx.listener(|page, _, _, cx| page.put_away(cx))} />
                                })}
                                <div base={button("content_copy", "Copy log", false)} id="copy-log" onClick={cx.listener(|page, _, _, cx| page.copy_log(cx))} />
                            </div>
                        </div>
                    }
                })}

                {for (section, (title, rows)) in sections.into_iter().filter(|(_, rows)| !rows.is_empty()).enumerate() {
                    <div class="flex flex-col flex-none" key={section}>
                        {section_title(title, section == 0)}
                        <div base={group()}>
                            {for (index, row) in rows.iter().enumerate() {
                                <div class="flex flex-col flex-none" key={index}>
                                    {...(index > 0).then(rule)}
                                    {finding(row, row.fix.as_ref().map(|fix| {
                                        let id = SharedString::from(&row.id);
                                        rsx! {
                                            <div
                                                base={button("build", fix.label.clone(), false)}
                                                id={id.clone()}
                                                when={(busy, |button| button.opacity(0.45))}
                                                onClick={cx.listener(move |page, _, _, cx| page.stage_row(&id, cx))}
                                            />
                                        }
                                    }))}
                                </div>
                            }}
                        </div>
                    </div>
                }}

                {...(report.is_none() && !self.scanning).then(|| nothing("troubleshoot", "No results yet"))}
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_probe_is_not_a_completed_check() {
        let issue = |id: &str| Row {
            id: id.into(), name: String::new(), detail: String::new(),
            status: Status::Fail, prompt: false, fix: None,
        };
        assert_eq!(headline(&[issue("probe")], 0, 0), SharedString::from("Scan incomplete"));
        assert_eq!(headline(&[issue("clipboard")], 0, 9), SharedString::from("1 of 10 checks needs attention"));
    }

    #[test]
    fn setup_only_offers_items_still_missing_from_the_original_list() {
        let offer = || Offer { packages: vec!["kept".into(), "fixed".into()], halves: vec!["updated".into()] };
        assert!(offer().remaining(&Report::default()).is_none());
        let mut report = Report::default();
        for name in ["kept", "new"] {
            let fix = checkup::install_all(&[name.into()]).unwrap().of_package(name);
            report.rows.push(Row {
                id: name.into(), name: name.into(), detail: String::new(),
                status: Status::Fail, prompt: true, fix: Some(fix),
            });
        }
        let staged = offer().remaining(&report).unwrap();
        assert_eq!(Some(staged.fix), checkup::everything(&["kept".into()], &[], &cae_core::about::checkout()));
    }
}
