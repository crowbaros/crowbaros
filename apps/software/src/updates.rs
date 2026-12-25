// SPDX-License-Identifier: MIT

#[cfg(test)]
mod tests;
mod words;

use crate::{diagnostic, text};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::{Job, JobKind, JobState, JobWatcher, Jobs, Step, StepName, StepState};
use crowbar_actions::power::{self, PowerAct};
use crowbar_actions::root_helper;
use crowbar_actions::snapshots::{self, SnapshotInventory};
use crowbar_actions::software::updates::{
    self, FailedKind, NoSnapshot, NoSnapshotReason, NotUpdated, ReadyUpdates, RestartReason, UpdateOutcome,
    UpdateReport, UpdateResult, Updated, UpdatesFound,
};
use crowbar_actions::vendor_apps::VendorAppUpdateItem;
use crowbar_actions::watch::WatchHandle;
use crowbar_ui::{ButtonVariant, FocusPool, Icon, UiPalette, action_button, card, file_size, watch_component_theme};
use gpui::{
    AnyElement, Context, Div, EventEmitter, Role, ScrollHandle, Stateful, Task, Window, div, point, prelude::*, px,
    relative, rgb,
};
use std::time::Duration;
use words::{
    APPS_ALONE, SNAPSHOT_FIRST, capitalized, cleaned_up_words, day_and_time, from_to, how_far, no_snapshot_words,
    not_looked_up, not_updated_words, restart_words, result_words, shown_log, snapshot_words, step_words,
};

const LOG_EVERY: Duration = Duration::from_millis(500);
const RESTART_BACK: &str = "restart-back";
const SHOWN_STEPS: [StepName; 5] = [
    StepName::Snapshot,
    StepName::Download,
    StepName::System,
    StepName::Apps,
    StepName::CleanUp,
];

#[derive(Clone, Copy)]
pub(crate) struct Calls {
    check: fn(&Jobs) -> Result<UpdatesFound, ActionError>,
    start: fn(&Jobs, bool) -> Result<UpdateReport, ActionError>,
    cancel: fn(&Jobs, &str) -> Result<(), ActionError>,
    snapshots: fn() -> Result<SnapshotInventory, ActionError>,
    go_back: fn(&str) -> Result<(), ActionError>,
    restart: fn() -> Result<(), ActionError>,
}

impl Calls {
    const REAL: Self = Self {
        check: |jobs| updates::check(jobs, &crowbar_vendor_apps::Engine),
        start,
        cancel: |jobs, id| updates::cancel(jobs, &root_helper::default_socket_path(), id),
        snapshots: snapshots::list,
        go_back: |label| snapshots::restore(label).map(drop),
        restart: || power::run_act(PowerAct::Restart).map(drop),
    };
}

fn of_updates(there: SnapshotInventory) -> Vec<String> {
    let mut labels: Vec<String> = there
        .snapshots
        .into_iter()
        .map(|snapshot| snapshot.label)
        .filter(|label| snapshots::update_snapshot_time(label).is_some())
        .collect();
    labels.sort_by_key(|label| std::cmp::Reverse(snapshots::update_snapshot_time(label)));
    labels
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpdatesEvent {
    UpdateApp(String),
    SoftwareChanged,
}

pub(crate) struct Updates {
    palette: UiPalette,
    buttons: FocusPool<String>,
    calls: Calls,
    jobs: Option<Jobs>,
    watch: Option<WatchHandle>,
    report: UpdateReport,
    ready: ReadyUpdates,
    not_looked_up: Vec<String>,
    snapshots: Vec<String>,
    looking: bool,
    acting: bool,
    said: Option<String>,
    goes_back_to: Option<String>,
    details: bool,
    log: String,
    scroll: ScrollHandle,
    log_reader: Option<Task<()>>,
    snapshot_reader: Option<Task<()>>,
    drawn: Option<String>,
}

enum View<'a> {
    BeforeTheYes(&'static str),
    Running(&'a [Step]),
    Result(&'a UpdateResult),
    NoSnapshot(&'a NoSnapshot),
    Failed(&'a str),
    Interrupted,
    List,
}

impl<'a> View<'a> {
    fn of(report: &'a UpdateReport) -> Self {
        let Some(job) = &report.job else {
            return View::List;
        };
        match report.state {
            JobState::Looking => return View::BeforeTheYes("Looking for updates…"),
            JobState::Asking => return View::BeforeTheYes("Waiting for your yes…"),
            JobState::Running => return View::Running(&job.steps),
            JobState::Interrupted if !job.seen => return View::Interrupted,
            _ => {}
        }
        let Some(result) = job.result.as_ref().filter(|_| !job.seen) else {
            return View::List;
        };
        match (result.outcome, &result.no_snapshot) {
            (UpdateOutcome::NoSnapshot, Some(why)) => View::NoSnapshot(why),
            (UpdateOutcome::Updated, _) => View::Result(result),
            (UpdateOutcome::Failed | UpdateOutcome::NoSnapshot, _) => {
                View::Failed(result.message.as_deref().unwrap_or_default())
            }
            (UpdateOutcome::NothingToDo, _) if !result.failed.is_empty() || !result.restart.is_empty() => {
                View::Result(result)
            }
            _ => View::List,
        }
    }
}

impl Updates {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let (_, palette) = watch_component_theme(cx, |page: &mut Self, _, palette, cx| {
            page.palette = palette;
            cx.notify();
        });
        Self {
            palette,
            buttons: FocusPool::new(),
            calls: Calls::REAL,
            jobs: None,
            watch: None,
            report: UpdateReport::of(None),
            ready: ReadyUpdates::default(),
            not_looked_up: Vec::new(),
            snapshots: Vec::new(),
            looking: false,
            acting: false,
            said: None,
            goes_back_to: None,
            details: false,
            log: String::new(),
            scroll: ScrollHandle::new(),
            log_reader: None,
            snapshot_reader: None,
            drawn: None,
        }
    }

    fn view(&self) -> View<'_> {
        View::of(&self.report)
    }

    pub(crate) fn title(&self) -> &'static str {
        match self.view() {
            View::BeforeTheYes(_) | View::List => "Updates",
            View::Running(_) => "Updating",
            View::Result(result) if result.updated.is_empty() => "Nothing was updated",
            View::Result(_) => "Updated",
            View::NoSnapshot(_) => "Nothing was updated",
            View::Failed(_) => "The update failed",
            View::Interrupted => "The update stopped partway",
        }
    }

    fn snapshot(&self) -> Option<&str> {
        self.report.job.as_ref()?.update.as_ref()?.snapshot.as_deref()
    }

    fn changed_since(&self, label: &str) -> Option<Option<usize>> {
        let job = self.report.job.as_ref()?;
        let notes = job.update.as_ref()?;
        if notes.snapshot.as_deref() == Some(label) {
            return Some(job.result.as_ref().and_then(UpdateResult::changed));
        }
        notes
            .before
            .iter()
            .find(|past| past.snapshot == label)
            .map(|past| past.changed)
    }
}

impl Updates {
    pub(crate) fn open(&mut self, cx: &mut Context<Self>) {
        self.said = None;
        if let Err(error) = self.follow_updates(cx) {
            self.say(error.message);
        }
        if self.the_result_gives_way() {
            self.leave_the_result(cx);
        }
        if self.ready.is_old() && matches!(self.view(), View::List) {
            self.look_for_updates(cx);
        }
        self.read_snapshots(cx);
        cx.notify();
    }

    fn the_result_gives_way(&self) -> bool {
        let Some((job, result)) = self.report.job.as_ref().zip(self.report.result()) else {
            return false;
        };
        let went_well =
            matches!(result.outcome, UpdateOutcome::Updated | UpdateOutcome::NothingToDo) && result.failed.is_empty();
        let old_versions_run =
            !job.restart_on_offer().is_empty() || !(result.reopen.is_empty() || job.is_of_an_earlier_boot());
        let found_since = self.ready.count() > 0 && self.ready.checked_at > result.finished_at;
        found_since && went_well && !old_versions_run
    }

    fn follow_updates(&mut self, cx: &mut Context<Self>) -> Result<(), ActionError> {
        let jobs = match &self.jobs {
            Some(jobs) => jobs.clone(),
            None => self.jobs.insert(Jobs::for_user()?).clone(),
        };
        self.ready = ReadyUpdates::read(&jobs);
        if self.watch.is_some() {
            return Ok(());
        }
        let watcher: JobWatcher<UpdateResult> = JobWatcher::new(jobs, JobKind::Update)?;
        self.report = UpdateReport::of(watcher.current().cloned());
        let (tell, told) = async_channel::unbounded();
        self.watch = Some(watcher.spawn(move |read| tell.send_blocking(UpdateReport::of(read)).is_ok())?);
        cx.spawn(async move |this, cx| {
            while let Ok(report) = told.recv().await {
                if this.update(cx, |page, cx| page.update_moved(report, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        Ok(())
    }

    fn update_moved(&mut self, report: UpdateReport, cx: &mut Context<Self>) {
        let was_under_way = self.report.state.is_under_way();
        let had = self.report.job.as_ref().map(|job| job.id.clone());
        self.report = report;
        if self.report.job.as_ref().map(|job| &job.id) != had.as_ref() {
            self.log.clear();
            if self.details {
                self.read_log(cx);
            }
        }
        if was_under_way && !self.report.state.is_under_way() {
            if let Some(jobs) = &self.jobs {
                self.ready = ReadyUpdates::read(jobs);
            }
            self.read_log(cx);
            self.read_snapshots(cx);
            cx.emit(UpdatesEvent::SoftwareChanged);
        }
        cx.notify();
    }

    fn look_for_updates(&mut self, cx: &mut Context<Self>) {
        let Some(jobs) = self.jobs.clone().filter(|_| !self.looking) else {
            return;
        };
        self.looking = true;
        self.said = None;
        let check = self.calls.check;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (found, ready) = cx
                .background_executor()
                .spawn(async move {
                    let found = check(&jobs);
                    (found, ReadyUpdates::read(&jobs))
                })
                .await;
            let _ = this.update(cx, |page, cx| {
                page.looking = false;
                page.ready = ready;
                match found {
                    Ok(found) => page.not_looked_up = not_looked_up(&found),
                    Err(error) => page.say(error.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_snapshots(&mut self, cx: &mut Context<Self>) {
        let read = self.calls.snapshots;
        self.snapshot_reader = Some(cx.spawn(async move |this, cx| {
            let Ok(there) = cx.background_executor().spawn(async move { read() }).await else {
                return;
            };
            let _ = this.update(cx, |page, cx| {
                page.goes_back_to.clone_from(&there.pending);
                page.snapshots = of_updates(there);
                cx.notify();
            });
        }));
    }

    fn read_log(&mut self, cx: &mut Context<Self>) {
        let Some(jobs) = self.jobs.clone() else {
            return;
        };
        self.log_reader = Some(cx.spawn(async move |this, cx| {
            loop {
                let jobs = jobs.clone();
                let log = cx
                    .background_executor()
                    .spawn(async move { shown_log(&jobs.log(JobKind::Update)) })
                    .await;
                let goes_on = this.update(cx, |page, cx| {
                    if page.log != log {
                        page.log = log;
                        cx.notify();
                    }
                    page.details && page.report.state.is_under_way()
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(LOG_EVERY).await;
            }
        }));
    }

    fn say(&mut self, what: String) {
        self.said = Some(what);
        self.scroll_to_top();
    }

    fn scroll_to_top(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn act_on_updates(
        &mut self,
        w: &Window,
        cx: &mut Context<Self>,
        act: impl FnOnce() -> Result<(), ActionError> + Send + 'static,
        done: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.acting {
            return;
        }
        self.acting = true;
        self.said = None;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let answer = cx.background_executor().spawn(async move { act() }).await;
            let _ = this.update_in(cx, |page, w, cx| {
                page.acting = false;
                match answer {
                    Ok(()) => done(page, w, cx),
                    Err(error) if error.ask_refusal().is_some() => {}
                    Err(error) => page.say(error.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_again(&mut self, cx: &mut Context<Self>) {
        if let Some(Ok(report)) = self.jobs.as_ref().map(UpdateReport::read) {
            self.update_moved(report, cx);
        }
    }

    fn update_everything(&mut self, without_snapshot: bool, w: &Window, cx: &mut Context<Self>) {
        let Some(jobs) = self.jobs.clone() else {
            return;
        };
        let start = self.calls.start;
        self.act_on_updates(
            w,
            cx,
            move || start(&jobs, without_snapshot).map(drop),
            |page, _, cx| page.read_again(cx),
        );
    }

    fn cancel_the_update(&mut self, w: &Window, cx: &mut Context<Self>) {
        if let (Some(jobs), Some(job)) = (self.jobs.clone(), &self.report.job) {
            let (cancel, id) = (self.calls.cancel, job.id.clone());
            self.act_on_updates(w, cx, move || cancel(&jobs, &id), |page, _, cx| page.read_again(cx));
        }
    }

    pub(crate) fn apps_updated_since(&mut self, apps: Vec<VendorAppUpdateItem>, cx: &mut Context<Self>) {
        let Some(jobs) = self.jobs.clone().or_else(|| Jobs::for_user().ok()) else {
            return;
        };
        let id = self.report.job.as_ref().map(|job| job.id.clone());
        cx.spawn(async move |this, cx| {
            let noted = cx
                .background_executor()
                .spawn(async move {
                    for app in &apps {
                        updates::updated_since(&jobs, id.as_deref(), app)?;
                    }
                    Ok::<_, ActionError>(ReadyUpdates::read(&jobs))
                })
                .await;
            let _ = this.update(cx, |page, cx| {
                match noted {
                    Ok(ready) => page.ready = ready,
                    Err(error) => page.say(error.message),
                }
                page.read_again(cx);
            });
        })
        .detach();
    }

    pub(crate) fn label_of(&self, app: &str) -> Option<String> {
        let result = self.report.result()?;
        let failed = result.failed.iter().find(|failed| failed.name == app);
        let updated = result.updated.iter().find(|updated| updated.name == app);
        failed
            .map(NotUpdated::shown)
            .or_else(|| updated.map(Updated::shown))
            .map(str::to_string)
    }

    fn try_again(&mut self, kind: FailedKind, name: &str, w: &Window, cx: &mut Context<Self>) {
        match kind {
            FailedKind::App => cx.emit(UpdatesEvent::UpdateApp(name.to_string())),
            FailedKind::System | FailedKind::UncheckedVoid | FailedKind::UncheckedVendors => {
                self.update_everything(false, w, cx);
            }
        }
    }

    fn can_update_the_system(&self) -> bool {
        !self.acting && self.goes_back_to.is_none()
    }

    pub(crate) fn leave_the_result(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.ended_and_unseen().map(str::to_string) else {
            return;
        };
        if let Some(job) = &mut self.report.job {
            job.seen = true;
        }
        if let Some(jobs) = self.jobs.clone() {
            cx.background_executor()
                .spawn(async move {
                    let _ = jobs.seen(&id);
                })
                .detach();
        }
        cx.notify();
    }

    fn ended_and_unseen(&self) -> Option<&str> {
        let job = self.report.job.as_ref()?;
        (!job.seen && !self.report.state.is_under_way()).then_some(&job.id)
    }

    pub(crate) fn window_closed(&self) {
        if let (Some(id), Some(jobs)) = (self.ended_and_unseen(), &self.jobs)
            && self.drawn.as_deref() == Some(id)
        {
            let _ = jobs.seen(id);
        }
    }

    fn go_back(&mut self, label: String, w: &Window, cx: &mut Context<Self>) {
        let go_back = self.calls.go_back;
        let to = label.clone();
        self.act_on_updates(
            w,
            cx,
            move || go_back(&label),
            |page, w, cx| {
                page.snapshot_reader = None;
                page.goes_back_to = Some(to);
                page.scroll_to_top();
                page.buttons.handle(RESTART_BACK.into(), cx).focus(w, cx);
            },
        );
    }

    fn restart_now(&mut self, w: &Window, cx: &mut Context<Self>) {
        let restart = self.calls.restart;
        self.act_on_updates(w, cx, restart, |_, _, _| {});
    }

    fn plain_button(
        &mut self,
        id: String,
        label: &'static str,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        self.varied_button((id, label), ButtonVariant::Secondary, enabled, w, cx, act)
    }

    fn varied_button(
        &mut self,
        (id, label): (String, &'static str),
        variant: ButtonVariant,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let handle = enabled.then(|| self.buttons.handle(id.clone(), cx));
        let page = cx.weak_entity();
        action_button(
            gpui::SharedString::from(id),
            handle.as_ref(),
            label,
            self.palette,
            w,
            variant,
            enabled,
            move |w, cx| {
                let _ = page.update(cx, |page, cx| act(page, w, cx));
            },
        )
    }

    fn muted(&self, id: &'static str, role: Role, words: impl Into<gpui::SharedString>) -> Stateful<Div> {
        text(id, role, words)
            .text_size(self.palette.interface.px(14.))
            .text_color(rgb(self.palette.muted))
    }

    fn row(&self, id: String, title: String, under: String, right: Option<AnyElement>) -> Stateful<Div> {
        let p = self.palette;
        div()
            .id(gpui::SharedString::from(id))
            .role(Role::Group)
            .aria_label(format!("{title} · {under}"))
            .w_full()
            .min_h(p.grow(56.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(rgb(p.line))
            .child(
                div().flex_1().min_w_0().child(title).child(
                    div()
                        .text_size(p.interface.px(14.))
                        .text_color(rgb(p.muted))
                        .child(under),
                ),
            )
            .children(right)
    }

    fn body(&mut self, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let mut body = div().flex().flex_col().gap(px(12.)).pb(px(16.));
        if let Some(said) = &self.said {
            body = body.child(
                div()
                    .id("update-error")
                    .role(Role::Alert)
                    .aria_label(diagnostic(said, "It could not be done."))
                    .text_color(rgb(p.danger))
                    .child(said.clone()),
            );
        }
        if let Some(label) = self.goes_back_to.clone() {
            body = body.child(self.goes_back_card(&label, w, cx));
        }
        let shown = match self.view() {
            View::BeforeTheYes(words) => self.before_the_yes(words, w, cx),
            View::Running(steps) => {
                let steps = steps.to_vec();
                self.running(&steps, w, cx)
            }
            View::Result(result) => {
                let result = result.clone();
                self.result(&result, w, cx)
            }
            View::NoSnapshot(why) => {
                let is_said_above = self.goes_back_to.is_some() && why.reason == NoSnapshotReason::RestorePending;
                let words = (!is_said_above).then(|| no_snapshot_words(why));
                self.no_snapshot(words, w, cx)
            }
            View::Failed(why) => {
                let why = why.to_string();
                self.failed(&why, w, cx)
            }
            View::Interrupted => self.interrupted(w, cx),
            View::List => self.list(w, cx),
        };
        div()
            .id("updates")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .size_full()
            .on_key_down(cx.listener(|page, event, _, cx| {
                if crowbar_ui::scroll::page(&page.scroll, event) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(body.child(shown))
    }

    fn actions(&self) -> Div {
        div().flex().flex_wrap().gap(px(8.))
    }

    fn before_the_yes(&mut self, words: &'static str, w: &Window, cx: &mut Context<Self>) -> Div {
        let enabled = !self.acting;
        let cancel = self.plain_button("update-cancel".into(), "Cancel", enabled, w, cx, |page, w, cx| {
            page.cancel_the_update(w, cx);
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(text("update-state", Role::Status, words))
            .child(self.muted(
                "update-note",
                Role::Label,
                "Nothing has changed yet. The question stays if you close this window.",
            ))
            .child(self.actions().child(cancel))
    }

    fn running(&mut self, steps: &[Step], w: &Window, cx: &mut Context<Self>) -> Div {
        let shown = SHOWN_STEPS
            .iter()
            .filter_map(|name| steps.iter().find(|step| step.step == *name))
            .map(|step| self.step(step, cx))
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.muted(
                "update-note",
                Role::Label,
                "You can close this window or keep working. The update carries on.",
            ))
            .child(div().flex().flex_col().children(shown))
            .child(self.output_details(w, cx))
    }

    fn step(&self, step: &Step, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let words = step_words(step.step, step.state);
        let far = how_far(step, cx);
        let runs = step.state == StepState::Running;
        let mark = match step.state {
            StepState::Done => p.icon(Icon::Check, p.success, 14.).into_any_element(),
            StepState::Failed => p.icon(Icon::Info, p.danger, 14.).into_any_element(),
            _ => div()
                .size(px(9.))
                .rounded_full()
                .border_2()
                .border_color(rgb(if runs { p.accent } else { p.muted }))
                .when(runs, |dot| dot.bg(rgb(p.accent)))
                .into_any_element(),
        };
        let now = step.now.clone().filter(|_| runs);
        let label = [Some(words.to_string()), Some(far.clone()), now.clone()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let bar = step.done.zip(step.total).filter(|(_, total)| runs && *total > 0);
        div()
            .id(words)
            .role(if runs { Role::Status } else { Role::Group })
            .aria_label(label)
            .w_full()
            .py(px(10.))
            .flex()
            .gap(px(12.))
            .border_b_1()
            .border_color(rgb(p.line))
            .child(
                div()
                    .w(px(16.))
                    .h(p.grow(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(mark),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap(px(12.))
                            .when(step.state == StepState::Waiting, |row| row.text_color(rgb(p.muted)))
                            .child(words)
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(p.interface.px(14.))
                                    .text_color(rgb(p.muted))
                                    .child(far),
                            ),
                    )
                    .when_some(bar, |column, (done, total)| {
                        column.child(
                            div()
                                .id("update-progress")
                                .role(Role::ProgressIndicator)
                                .aria_label(words)
                                .aria_numeric_value(done as f64)
                                .aria_min_numeric_value(0.)
                                .aria_max_numeric_value(total as f64)
                                .w_full()
                                .h(px(6.))
                                .rounded_full()
                                .bg(rgb(p.line))
                                .child(
                                    div()
                                        .w(relative(done as f32 / total as f32))
                                        .h_full()
                                        .rounded_full()
                                        .bg(rgb(p.accent)),
                                ),
                        )
                    })
                    .when_some(now, |column, now| {
                        column.child(
                            div()
                                .truncate()
                                .font(p.mono.font())
                                .text_size(p.mono.px(12.))
                                .text_color(rgb(p.muted))
                                .child(now),
                        )
                    }),
            )
    }

    fn output_details(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let open = self.details;
        let toggle = self
            .varied_button(
                ("update-details".into(), "Details"),
                ButtonVariant::Ghost,
                true,
                w,
                cx,
                |page, _, cx| {
                    page.details = !page.details;
                    if page.details {
                        page.read_log(cx);
                    }
                    cx.notify();
                },
            )
            .aria_expanded(open)
            .ml(px(-10.))
            .px(px(10.))
            .gap(px(6.))
            .child(p.icon(if open { Icon::ChevronUp } else { Icon::ChevronDown }, p.text, 12.));
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .child(toggle)
            .when(open, |column| {
                column.child(
                    div()
                        .id("update-log")
                        .w_full()
                        .p(px(8.))
                        .bg(rgb(p.surface))
                        .font(p.mono.font())
                        .text_size(p.mono.px(12.))
                        .child(self.log.clone()),
                )
            })
    }

    fn result(&mut self, result: &UpdateResult, w: &Window, cx: &mut Context<Self>) -> Div {
        let page = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.muted("update-state", Role::Status, result_words(result, cx)))
            .children(self.restart_card(ButtonVariant::Primary, w, cx));
        let mut rows = div().flex().flex_col();
        for failed in &result.failed {
            let (title, label, why) = not_updated_words(failed);
            let enabled = match failed.kind {
                FailedKind::App => !self.acting,
                _ => self.can_update_the_system(),
            };
            let (kind, name) = (failed.kind, failed.name.clone());
            let again = self
                .plain_button(
                    format!("try-{}", failed.name),
                    "Try again",
                    enabled,
                    w,
                    cx,
                    move |page, w, cx| page.try_again(kind, &name, w, cx),
                )
                .aria_label(label);
            rows = rows.child(self.row(
                format!("failed-{}", failed.name),
                title,
                why,
                Some(again.into_any_element()),
            ));
        }
        for app in &result.reopen {
            rows = rows.child(self.row(
                format!("reopen-{app}"),
                format!("{app} is still running its old version"),
                "Close it and open it again to use the new one.".into(),
                None,
            ));
        }
        if let Some((title, what)) = result.cleaned.as_ref().and_then(cleaned_up_words) {
            rows = rows.child(self.row("cleaned-up".into(), title, what, None));
        }
        if let Some(row) = self.way_back("Something not right?", w, cx) {
            rows = rows.child(row);
        }
        page.child(rows).child(self.output_details(w, cx))
    }

    fn restart_on_offer(&self) -> &[RestartReason] {
        match &self.report.job {
            Some(job) if self.goes_back_to.is_none() => job.restart_on_offer(),
            _ => &[],
        }
    }

    fn restart_card(&mut self, variant: ButtonVariant, w: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let reasons = self.restart_on_offer();
        if reasons.is_empty() {
            return None;
        }
        let words = restart_words(reasons);
        let later = self.plain_button("restart-later".into(), "Later", true, w, cx, |page, _, cx| {
            page.leave_the_result(cx);
        });
        let restart = self.varied_button(
            ("restart-now".into(), "Restart now"),
            variant,
            !self.acting,
            w,
            cx,
            |page, w, cx| page.restart_now(w, cx),
        );
        Some(
            card(self.palette)
                .child(text("restart-title", Role::Heading, "Restart to finish"))
                .child(self.muted("restart-words", Role::Label, words))
                .child(self.actions().justify_end().child(later).child(restart)),
        )
    }

    fn goes_back_card(&mut self, label: &str, w: &Window, cx: &mut Context<Self>) -> Div {
        let to = match snapshots::update_snapshot_time(label) {
            Some(at) => format!("how it was {}", day_and_time(at, cx)),
            None => format!("the snapshot {label}"),
        };
        let restart = self.varied_button(
            (RESTART_BACK.into(), "Restart now"),
            ButtonVariant::Primary,
            !self.acting,
            w,
            cx,
            |page, w, cx| page.restart_now(w, cx),
        );
        card(self.palette)
            .child(text("back-title", Role::Heading, "Restart to go back"))
            .child(self.muted(
                "back-words",
                Role::Status,
                format!("Your system returns to {to} with the next restart. Save your work first."),
            ))
            .child(self.actions().justify_end().child(restart))
    }

    fn way_back(&mut self, title: &str, w: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let label = self.snapshot()?.to_string();
        let at = snapshots::update_snapshot_time(&label)?;
        let under = format!("Go back to how your system was {}.", day_and_time(at, cx));
        let button = self.go_back_button(label.clone(), w, cx);
        Some(self.row(format!("back-{label}"), title.to_string(), under, Some(button)))
    }

    fn go_back_button(&mut self, label: String, w: &Window, cx: &mut Context<Self>) -> AnyElement {
        let enabled = !self.acting && self.goes_back_to.is_none();
        let when = snapshots::update_snapshot_time(&label).map_or_else(|| label.clone(), |at| day_and_time(at, cx));
        self.plain_button(
            format!("go-back-{label}"),
            "Go back…",
            enabled,
            w,
            cx,
            move |page, w, cx| page.go_back(label.clone(), w, cx),
        )
        .aria_label(format!("Go back to {when}…"))
        .into_any_element()
    }

    fn no_snapshot(&mut self, why: Option<(&'static str, String)>, w: &Window, cx: &mut Context<Self>) -> Div {
        let enabled = !self.acting;
        let offers = self.goes_back_to.is_none();
        let without = self.plain_button(
            "update-without".into(),
            "Update without a snapshot",
            enabled,
            w,
            cx,
            |page, w, cx| page.update_everything(true, w, cx),
        );
        let again = self.varied_button(
            ("update-again".into(), "Try again"),
            ButtonVariant::Primary,
            enabled,
            w,
            cx,
            |page, w, cx| page.update_everything(false, w, cx),
        );
        let restart = self.restart_card(ButtonVariant::Secondary, w, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.muted(
                "update-note",
                Role::Label,
                "No snapshot could be taken first, so the update stopped before changing anything.",
            ))
            .children(why.map(|(title, words)| {
                card(self.palette)
                    .child(text("no-snapshot", Role::Heading, title))
                    .child(self.muted("no-snapshot-words", Role::Alert, words))
                    .when(offers, |card| {
                        card.child(self.actions().justify_end().child(without).child(again))
                    })
            }))
            .children(restart)
            .child(self.output_details(w, cx))
    }

    fn update_button(&mut self, w: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.goes_back_to.is_some() {
            return None;
        }
        Some(self.varied_button(
            ("update-everything".into(), "Update everything"),
            ButtonVariant::Primary,
            !self.acting,
            w,
            cx,
            |page, w, cx| page.update_everything(false, w, cx),
        ))
    }

    fn failed(&mut self, why: &str, w: &Window, cx: &mut Context<Self>) -> Div {
        let again = self.update_button(w, cx);
        let restart = self.restart_card(ButtonVariant::Secondary, w, cx);
        let back = self.way_back("Something not right?", w, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(text(
                "update-failed",
                Role::Alert,
                diagnostic(why, "Void and the vendors could not be reached. Check the network."),
            ))
            .child(self.actions().children(again))
            .children(restart)
            .children(back)
            .child(self.output_details(w, cx))
    }

    fn interrupted(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let was_cleaning_up = self.report.job.as_ref().is_some_and(Job::ended_cleaning_up);
        let again = self.update_button(w, cx);
        let restart = self.restart_card(ButtonVariant::Secondary, w, cx);
        let back = self.way_back("Something not right?", w, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(text(
                "update-interrupted",
                Role::Alert,
                if was_cleaning_up {
                    "What could be updated is updated. It stopped while it cleaned up, and the next update of the system cleans up the rest."
                } else {
                    "Some of it may be done. Update everything again to finish it."
                },
            ))
            .child(self.actions().children(again))
            .children(restart)
            .children(back)
            .child(self.output_details(w, cx))
    }

    fn list(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let ready = self.ready.clone();
        let count = ready.count();
        let checked = (ready.checked_at > 0).then(|| format!("Checked {}", day_and_time(ready.checked_at, cx)));
        let download = ready
            .packages
            .iter()
            .map(|package| package.download)
            .chain(ready.apps.iter().filter_map(|app| app.download))
            .fold(0, u64::saturating_add);
        let state = if self.looking {
            "Looking for updates…".to_string()
        } else {
            [
                (count > 0).then(|| format!("{count} ready")),
                (download > 0).then(|| format!("{} to download", file_size(download))),
                checked,
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
        };
        let looking = self.looking;
        let missed = self.not_looked_up.clone();
        let up_to_date = count == 0 && !looking && ready.checked_at > 0 && missed.is_empty();
        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(self.restart_card(
                if count > 0 {
                    ButtonVariant::Secondary
                } else {
                    ButtonVariant::Primary
                },
                w,
                cx,
            ))
            .child(self.muted("update-state", Role::Status, state));
        let mut actions = self.actions();
        if count > 0 {
            actions = actions.children(self.update_button(w, cx));
        }
        actions =
            actions.child(
                self.plain_button("update-look".into(), "Check again", !looking, w, cx, |page, _, cx| {
                    page.look_for_updates(cx);
                }),
            );
        page = page.child(actions);
        if up_to_date && self.said.is_none() {
            page = page.child(text("up-to-date", Role::Label, "Everything is up to date"));
        }
        if !missed.is_empty() {
            page = page.child(self.muted(
                "update-missed",
                Role::Alert,
                format!("Not checked: {}.", missed.join(", ")),
            ));
        }
        if !ready.apps.is_empty() {
            page = page
                .child(self.group_title("update-apps", "Apps"))
                .child(div().flex().flex_col().children(ready.apps.iter().map(|app| {
                    self.row(
                        format!("app-{}", app.name),
                        app.label.clone(),
                        from_to(app.version.as_deref(), app.release.as_deref()),
                        app.download.map(|bytes| self.size_words(bytes)),
                    )
                })));
        }
        if !ready.packages.is_empty() {
            page = page
                .child(self.group_title("update-system", "System"))
                .child(div().flex().flex_col().children(ready.packages.iter().map(|package| {
                    self.row(
                        format!("package-{}", package.name),
                        package.name.clone(),
                        from_to(package.from.as_deref(), package.to.as_deref()),
                        (package.download > 0).then(|| self.size_words(package.download)),
                    )
                })));
        }
        if count > 0 && self.goes_back_to.is_none() {
            page = page.child(self.muted(
                "update-snapshot",
                Role::Label,
                if ready.packages.is_empty() {
                    APPS_ALONE
                } else {
                    SNAPSHOT_FIRST
                },
            ));
        }
        page.children(self.snapshots(w, cx))
    }

    fn group_title(&self, id: &'static str, title: &'static str) -> Stateful<Div> {
        text(id, Role::Heading, title)
            .pt(px(8.))
            .font_weight(self.palette.interface.emphasis())
    }

    fn size_words(&self, bytes: u64) -> AnyElement {
        div()
            .flex_none()
            .text_size(self.palette.interface.px(14.))
            .text_color(rgb(self.palette.muted))
            .child(file_size(bytes))
            .into_any_element()
    }

    fn snapshots(&mut self, w: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let labels = self.snapshots.clone();
        if labels.is_empty() {
            return None;
        }
        let mut rows = div().flex().flex_col();
        for label in labels {
            let Some(at) = snapshots::update_snapshot_time(&label) else {
                continue;
            };
            let title = snapshot_words(self.changed_since(&label));
            let button = self.go_back_button(label.clone(), w, cx);
            rows = rows.child(self.row(
                format!("snapshot-{label}"),
                title,
                capitalized(&day_and_time(at, cx)),
                Some(button),
            ));
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(self.group_title("update-snapshots", "Snapshots"))
                .child(rows)
                .child(self.muted(
                    "snapshot-note",
                    Role::Label,
                    "Your system returns to that point after a restart. Your own files, and apps in your home folder, stay as they are.",
                )),
        )
    }
}

impl EventEmitter<UpdatesEvent> for Updates {}

impl Render for Updates {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn = self.ended_and_unseen().map(str::to_string);
        self.body(w, cx)
    }
}

fn start(jobs: &Jobs, without_snapshot: bool) -> Result<UpdateReport, ActionError> {
    updates::start_in_background(jobs, without_snapshot)
}

pub(crate) fn has_news(jobs: &Jobs) -> bool {
    UpdateReport::read(jobs).is_ok_and(|report| {
        !matches!(View::of(&report), View::List) || report.job.is_some_and(|job| !job.restart_on_offer().is_empty())
    })
}
