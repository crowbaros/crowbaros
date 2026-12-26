// SPDX-License-Identifier: MIT

#[cfg(any(test, feature = "gallery"))]
mod idle;
#[cfg(any(test, feature = "gallery"))]
mod pose;
#[cfg(test)]
mod tests;
mod words;

use super::layout::Layout;
use super::logo::{logo, sign, symbol};
use super::parts::{
    self, Lines, actions, fold, group_title, heading, held, lines, link, message, muted, numbers, panel, printed,
    progress, small, small_button, stack, text,
};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::{Job, JobKind, JobState, JobWatcher, Jobs, Step, StepName, StepState};
use crowbar_actions::power::{self, PowerAct};
use crowbar_actions::root_helper;
use crowbar_actions::snapshots::{self, SnapshotInventory};
use crowbar_actions::software::updates::{
    self, FailedKind, NoSnapshot, NoSnapshotReason, ReadyUpdates, RestartReason, UpdateOutcome, UpdateReport,
    UpdateResult, UpdatesFound,
};
use crowbar_actions::text::size as file_size;
use crowbar_actions::vendor_apps::VendorAppCheckItem;
use crowbar_actions::watch::WatchHandle;
use crowbar_ui::{ButtonVariant, FocusPool, Icon, UiPalette, action_button, bind_activate, watch_component_theme};
use crowbaros_software::model::failure::{printed as printed_log, said as in_words, why as diagnostic};
use crowbaros_software::model::item::{AppItem, ItemId};
use crowbaros_software::model::job::OPEN_IT_AGAIN;
use crowbaros_software::model::page::LOOK_OVER;
use crowbaros_software::model::shelf::Shelf;
use gpui::{
    AnyElement, App, Context, Div, EventEmitter, FocusHandle, Role, ScrollHandle, Stateful, Task, Window, div, point,
    prelude::*, px, rgb,
};
use std::time::Duration;
use words::{
    APPS_ALONE, SNAPSHOT_FIRST, SystemPart, alone_words, app_words, capitalized, cleaned_up_words, day_and_time,
    from_to, held_words, how_far, no_snapshot_words, not_looked_up, not_updated_words, restart_words, result_words,
    snapshot_words, step_words, system_parts, up_to_date_words,
};

const LOG_EVERY: Duration = Duration::from_millis(500);
const LIST: &str = "Updates";
const RESTART_BACK: &str = "restart-back";
const MAIN: &str = "update-everything";
const LOOK: &str = "update-look";
const DETAILS: &str = "update-details";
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
    snapshots: fn() -> Result<Option<SnapshotInventory>, ActionError>,
    go_back: fn(&str) -> Result<(), ActionError>,
    restart: fn() -> Result<(), ActionError>,
}

impl Calls {
    pub(crate) const REAL: Self = Self {
        check: |jobs| updates::check(jobs, &crowbar_vendor_apps::Engine),
        start,
        cancel: |jobs, id| updates::cancel(jobs, &root_helper::default_socket_path(), id),
        snapshots: snapshots::list_if_readable,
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
    ShowApp(String),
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
    waits_for: Option<String>,
    online: bool,
    turn: u64,
    goes_back_to: Option<String>,
    details: bool,
    every_package: bool,
    log: String,
    apps: Vec<AppItem>,
    scroll: ScrollHandle,
    seen: Option<FocusHandle>,
    log_reader: Option<Task<()>>,
    snapshot_reader: Option<Task<()>>,
    drawn: Option<String>,
}

struct Shown {
    line: AnyElement,
    action: Option<Stateful<Div>>,
    rest: Vec<AnyElement>,
}

enum Title {
    Words(String),
    Package(String),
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
            (UpdateOutcome::NoSnapshot, Some(why))
                if why.reason == NoSnapshotReason::RestorePending && job.is_of_an_earlier_boot() =>
            {
                View::List
            }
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
    pub(crate) fn new(calls: Calls, jobs: Option<Jobs>, cx: &mut Context<Self>) -> Self {
        let (_, palette) = watch_component_theme(cx, |page: &mut Self, _, palette, cx| {
            page.palette = palette;
            cx.notify();
        });
        Self {
            palette,
            buttons: FocusPool::new(),
            calls,
            jobs,
            watch: None,
            report: UpdateReport::of(None),
            ready: ReadyUpdates::default(),
            not_looked_up: Vec::new(),
            snapshots: Vec::new(),
            looking: false,
            acting: false,
            said: None,
            waits_for: None,
            online: true,
            turn: 0,
            goes_back_to: None,
            details: false,
            every_package: false,
            log: String::new(),
            apps: Vec::new(),
            scroll: ScrollHandle::new(),
            seen: None,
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
            View::BeforeTheYes(_) | View::List => LIST,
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
        self.look_when_old(cx);
        self.read_snapshots(cx);
        cx.notify();
    }

    fn the_result_gives_way(&self) -> bool {
        let Some((job, result)) = self.report.job.as_ref().zip(self.report.result()) else {
            return false;
        };
        let went_well = matches!(result.outcome, UpdateOutcome::Updated | UpdateOutcome::NothingToDo)
            && result.failed.iter().all(|failed| failed.kind == FailedKind::Held);
        let old_versions_run =
            !job.restart_on_offer().is_empty() || !(result.reopen.is_empty() || job.is_of_an_earlier_boot());
        let found_since = self.ready.count() > 0 && self.ready.checked_at > result.finished_at;
        found_since && went_well && !old_versions_run
    }

    pub(crate) fn look_when_old(&mut self, cx: &mut Context<Self>) {
        if self.online && self.ready.is_old() && matches!(self.view(), View::List) {
            self.look_for_updates(cx);
        }
    }

    pub(crate) fn found(&mut self, ready: ReadyUpdates, cx: &mut Context<Self>) {
        if self.ready.checked_at != ready.checked_at && !self.looking {
            self.not_looked_up.clear();
        }
        self.ready = ready;
        cx.notify();
    }

    pub(crate) const fn turn(&self) -> u64 {
        self.turn
    }

    pub(crate) fn resting_place(&mut self, cx: &mut Context<Self>) -> FocusHandle {
        let id = match self.view() {
            View::BeforeTheYes(_) => MAIN,
            View::List if self.goes_back_to.is_some() => RESTART_BACK,
            View::List if self.ready.count_of_everything() > 0 => MAIN,
            View::List => LOOK,
            _ => DETAILS,
        };
        self.buttons.handle(id.into(), cx)
    }

    pub(crate) fn know(&mut self, apps: Vec<AppItem>, cx: &mut Context<Self>) {
        self.apps = apps;
        cx.notify();
    }

    pub(crate) fn wait_for(&mut self, what: Option<String>, online: bool, cx: &mut Context<Self>) {
        if self.waits_for != what || self.online != online {
            self.waits_for = what;
            self.online = online;
            cx.notify();
        }
    }

    pub(crate) fn scroll_handle(&self) -> ScrollHandle {
        self.scroll.clone()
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

    pub(crate) const fn goes_back(&self) -> bool {
        self.goes_back_to.is_some()
    }

    pub(crate) fn read_snapshots(&mut self, cx: &mut Context<Self>) {
        let read = self.calls.snapshots;
        self.snapshot_reader = Some(cx.spawn(async move |this, cx| {
            let Ok(there) = cx.background_executor().spawn(async move { read() }).await else {
                return;
            };
            let _ = this.update(cx, |page, cx| {
                page.goes_back_to = there.as_ref().and_then(|there| there.pending.clone());
                page.snapshots = there.map_or_default(of_updates);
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
                    .spawn(async move { printed_log(&jobs.log(JobKind::Update)) })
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
        self.turn += 1;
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

    fn try_again(&mut self, kind: FailedKind, name: &str, w: &Window, cx: &mut Context<Self>) {
        match kind {
            FailedKind::App => cx.emit(UpdatesEvent::UpdateApp(name.to_string())),
            FailedKind::Held => cx.emit(UpdatesEvent::ShowApp(name.to_string())),
            FailedKind::System | FailedKind::UncheckedVoid | FailedKind::UncheckedVendors => {
                self.update_everything(false, w, cx);
            }
        }
    }

    const fn can_begin(&self) -> bool {
        !self.acting && self.online && self.waits_for.is_none()
    }

    fn can_update_the_system(&self) -> bool {
        self.can_begin() && self.goes_back_to.is_none()
    }

    fn can_update_app(&self, name: &str, shelf: &Shelf) -> bool {
        self.can_begin() && !shelf.is_undone_by_the_restart(&ItemId::App(name.to_owned()))
    }

    fn offers_an_update(&self) -> bool {
        match self.view() {
            View::BeforeTheYes(_) | View::Running(_) => false,
            View::Result(result) => {
                !result.alone.is_empty() || result.failed.iter().any(|failed| failed.kind != FailedKind::Held)
            }
            View::NoSnapshot(_) | View::Failed(_) | View::Interrupted => self.goes_back_to.is_none(),
            View::List => self.ready.count() > 0 && self.goes_back_to.is_none(),
        }
    }

    pub(crate) fn leave_the_result(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.ended_and_unseen().map(str::to_string) else {
            return;
        };
        self.turn += 1;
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

    pub(crate) fn news(&self, cx: &App) -> Task<bool> {
        let jobs = self.jobs.clone();
        cx.background_executor()
            .spawn(async move { jobs.map_or_else(Jobs::for_user, Ok).is_ok_and(|jobs| has_news(&jobs)) })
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
        let handle = held(self.buttons.handle(id.clone(), cx), enabled, w);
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

    fn small_button(
        &mut self,
        id: String,
        label: &'static str,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let p = self.palette;
        let is_focused = self.buttons.handle(id.clone(), cx).is_focused(w);
        small_button(self.plain_button(id, label, enabled, w, cx, act), is_focused, p)
    }

    fn text_button(
        &mut self,
        (id, words): (&'static str, &'static str),
        name: String,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let focus = self.buttons.handle(id.into(), cx).tab_stop(enabled);
        let page = cx.weak_entity();
        let link = link(id, &focus, words, name, enabled, self.palette, w);
        bind_activate(link, enabled, move |w, cx| {
            let _ = page.update(cx, |page, cx| act(page, w, cx));
        })
    }

    fn row(
        &self,
        mark: Option<AnyElement>,
        id: String,
        title: String,
        under: String,
        right: Option<AnyElement>,
    ) -> Stateful<Div> {
        let content = self.content(mark, Title::Words(title.clone()), self.under(under.clone()), right);
        self.group_of(id, format!("{title} · {under}"), content)
    }

    fn package_row(
        &self,
        mark: Option<AnyElement>,
        name: &str,
        under: String,
        right: Option<AnyElement>,
    ) -> Stateful<Div> {
        let content = self.content(mark, Title::Package(name.to_owned()), self.under(under.clone()), right);
        self.group_of(format!("package-{name}"), format!("{name} · {under}"), content)
    }

    fn group_of(&self, id: String, name: String, content: impl IntoElement) -> Stateful<Div> {
        div()
            .id(gpui::SharedString::from(id))
            .role(Role::Group)
            .aria_label(name)
            .w_full()
            .min_h(self.palette.grow(56.))
            .py(px(8.))
            .flex()
            .items_center()
            .child(content)
    }

    fn under(&self, words: String) -> Div {
        numbers(div())
            .text_size(self.palette.interface.px(12.))
            .text_color(rgb(self.palette.muted))
            .child(words)
    }

    fn content(
        &self,
        mark: Option<AnyElement>,
        title: Title,
        under: impl IntoElement,
        right: Option<AnyElement>,
    ) -> Div {
        let p = self.palette;
        let title = match title {
            Title::Words(words) => div().child(words),
            Title::Package(name) => div().font(p.mono.font()).text_size(p.mono.px(12.)).child(name),
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(12.))
            .children(mark)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(title.font_weight(p.interface.emphasis()))
                    .child(under),
            )
            .children(right)
    }

    fn body(&mut self, layout: Layout, shelf: &Shelf, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let shown = match self.view() {
            View::BeforeTheYes(words) => self.before_the_yes(words, w, cx),
            View::Running(steps) => {
                let steps = steps.to_vec();
                self.running(&steps, w, cx)
            }
            View::Result(result) => {
                let result = result.clone();
                self.result(&result, shelf, w, cx)
            }
            View::NoSnapshot(why) => {
                let why = why.clone();
                self.no_snapshot(&why, w, cx)
            }
            View::Failed(why) => {
                let why = why.to_string();
                self.failed(&why, w, cx)
            }
            View::Interrupted => self.interrupted(w, cx),
            View::List => self.list(shelf, w, cx),
        };
        let title = self.title();
        let is_compact = layout == Layout::Compact;
        let is_quiet = matches!(self.view(), View::List | View::Result(_));
        let who = stack(if is_quiet { 4. } else { 12. })
            .children((!is_compact || title != LIST).then(|| heading("page-title", title, p)))
            .child(shown.line);
        let top = if is_compact {
            stack(20.)
                .child(who)
                .children(shown.action.map(|action| div().flex().flex_col().child(action)))
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(20.))
                .child(who.flex_1())
                .children(shown.action)
        };
        let said = self.said.as_deref().map(|said| {
            text("update-error", Role::Alert, in_words(said, "It couldn't be done.")).text_color(rgb(p.danger))
        });
        let goes_back = self
            .goes_back_to
            .clone()
            .map(|label| self.goes_back_card(&label, w, cx));
        let waits = self.waits_for.clone().filter(|_| self.offers_an_update());
        parts::page()
            .child(top)
            .children(said)
            .children(waits.map(|why| small("update-waits", Role::Status, why, p)))
            .children(goes_back)
            .children(shown.rest)
    }

    fn before_the_yes(&mut self, words: &'static str, w: &Window, cx: &mut Context<Self>) -> Shown {
        let enabled = !self.acting;
        let cancel = self.plain_button(MAIN.into(), "Cancel", enabled, w, cx, |page, w, cx| {
            page.cancel_the_update(w, cx);
        });
        let note = muted(
            "update-note",
            Role::Label,
            "Nothing has changed yet. The question stays if you close this window.",
            self.palette,
        );
        Shown {
            line: text("update-state", Role::Status, words).into_any_element(),
            action: Some(cancel),
            rest: vec![note.into_any_element()],
        }
    }

    fn running(&mut self, steps: &[Step], w: &Window, cx: &mut Context<Self>) -> Shown {
        let shown = SHOWN_STEPS
            .iter()
            .filter_map(|name| steps.iter().find(|step| step.step == *name))
            .map(|step| self.step(step, cx))
            .collect::<Vec<_>>();
        let line = muted(
            "update-note",
            Role::Label,
            "You can close this window or keep working. The update carries on.",
            self.palette,
        );
        Shown {
            line: line.into_any_element(),
            action: None,
            rest: vec![
                lines(self.palette).children(shown).into_any_element(),
                self.output_details(w, cx).into_any_element(),
            ],
        }
    }

    fn step(&self, step: &Step, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let words = step_words(step.step, step.state);
        let far = how_far(step, cx);
        let runs = step.state == StepState::Running;
        let mark = match step.state {
            StepState::Done => p.icon(Icon::Check, p.success, 18.).into_any_element(),
            StepState::Failed => p.icon(Icon::Info, p.danger, 18.).into_any_element(),
            _ => div()
                .size(px(10.))
                .rounded_full()
                .border_2()
                .border_color(rgb(if runs { p.focus } else { p.line }))
                .when(runs, |dot| dot.bg(rgb(p.focus)))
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
        let is_to_come = step.state == StepState::Waiting;
        div()
            .id(words)
            .role(if runs { Role::Status } else { Role::Group })
            .aria_label(label)
            .w_full()
            .py(px(12.))
            .flex()
            .gap(px(12.))
            .child(
                div()
                    .w(px(24.))
                    .h(p.grow(20.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .pl(px(if matches!(step.state, StepState::Done | StepState::Failed) {
                        0.
                    } else {
                        4.
                    }))
                    .child(mark),
            )
            .child(
                stack(4.)
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .map(|name| {
                                        if is_to_come {
                                            name.text_color(rgb(p.muted))
                                        } else {
                                            name.font_weight(p.interface.emphasis())
                                        }
                                    })
                                    .child(words),
                            )
                            .child(
                                numbers(div())
                                    .flex_none()
                                    .text_size(p.interface.px(12.))
                                    .text_color(rgb(p.muted))
                                    .child(far),
                            ),
                    )
                    .when_some(bar, |column, (done, total)| {
                        column.child(progress("update-progress", words, done as f64, total as f64, p))
                    })
                    .when_some(now, |column, now| {
                        column.child(
                            div()
                                .truncate()
                                .font(p.mono.font())
                                .text_size(p.mono.px(11.))
                                .text_color(rgb(p.muted))
                                .child(now),
                        )
                    }),
            )
    }

    fn output_details(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let open = self.details;
        let focus = self.buttons.handle(DETAILS.into(), cx);
        let page = cx.weak_entity();
        let toggle = fold(DETAILS, &focus, "Details", open, p, w);
        let toggle = bind_activate(toggle, true, move |_, cx| {
            let _ = page.update(cx, |page, cx| {
                page.details = !page.details;
                if page.details {
                    page.read_log(cx);
                }
                cx.notify();
            });
        });
        stack(10.).child(toggle).when(open, |column| {
            column.child(printed("update-log", p).child(self.log.clone()))
        })
    }

    fn known(&self, name: &str) -> Option<&AppItem> {
        let by_id = |app: &&AppItem| matches!(&app.id, ItemId::App(id) if id == name);
        let by_label = |app: &&AppItem| app.label() == name;
        self.apps.iter().find(by_id).or_else(|| self.apps.iter().find(by_label))
    }

    fn app_mark(&self, name: &str, edge: f32, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        match self.known(name).map(|app| app.icon.clone()) {
            Some(icon) => logo(&icon, edge, p, w, cx),
            None => symbol(Icon::Application, edge, p),
        }
        .into_any_element()
    }

    fn result(&mut self, result: &UpdateResult, shelf: &Shelf, w: &mut Window, cx: &mut Context<Self>) -> Shown {
        let p = self.palette;
        let mut rows = lines(p);
        for failed in &result.failed {
            let (title, label, why) = not_updated_words(failed);
            let enabled = match failed.kind {
                FailedKind::App => self.can_update_app(&failed.name, shelf),
                FailedKind::Held => true,
                _ => self.can_update_the_system(),
            };
            let (kind, name) = (failed.kind, failed.name.clone());
            let again = self
                .small_button(
                    format!("try-{}", failed.name),
                    if failed.kind == FailedKind::Held {
                        LOOK_OVER
                    } else {
                        "Try again"
                    },
                    enabled,
                    w,
                    cx,
                    move |page, w, cx| page.try_again(kind, &name, w, cx),
                )
                .aria_label(label);
            rows = rows.child(self.row(
                Some(sign(Icon::Info, p.danger, p).into_any_element()),
                format!("failed-{}", failed.name),
                title,
                why,
                Some(again.into_any_element()),
            ));
        }
        for app in &result.alone {
            rows = rows.child(self.row_with_its_update(app, 28., shelf, w, cx));
        }
        for app in &result.reopen {
            let mark = self.app_mark(app, 28., w, cx);
            rows = rows.child(self.row(
                Some(mark),
                format!("reopen-{app}"),
                format!("{app} is still running its old version"),
                OPEN_IT_AGAIN.into(),
                None,
            ));
        }
        if let Some((title, what)) = result.cleaned.as_ref().and_then(cleaned_up_words) {
            let mark = sign(Icon::Trash, p.text, p).into_any_element();
            rows = rows.child(self.row(Some(mark), "cleaned-up".into(), title, what, None));
        }
        if let Some(row) = self.way_back("Something not right?", w, cx) {
            rows = rows.child(row);
        }
        let restart = self.restart_card(ButtonVariant::Primary, w, cx);
        Shown {
            line: numbers(muted("update-state", Role::Status, result_words(result, cx), p)).into_any_element(),
            action: None,
            rest: restart
                .map(IntoElement::into_any_element)
                .into_iter()
                .chain([rows.into_any_element(), self.output_details(w, cx).into_any_element()])
                .collect(),
        }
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
        let p = self.palette;
        Some(
            panel(p)
                .child(message(
                    (Icon::Reboot, p.text, 18.),
                    text("restart-title", Role::Heading, "Restart to finish"),
                    text("restart-words", Role::Label, words),
                    p,
                ))
                .child(actions().justify_end().child(later).child(restart)),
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
        let p = self.palette;
        let words = format!("Your system returns to {to} with the next restart. Save your work first.");
        panel(p)
            .child(message(
                (Icon::Undo, p.text, 18.),
                text("back-title", Role::Heading, "Restart to go back"),
                text("back-words", Role::Status, words),
                p,
            ))
            .child(actions().justify_end().child(restart))
    }

    fn way_back(&mut self, title: &str, w: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let label = self.snapshot()?.to_string();
        let at = snapshots::update_snapshot_time(&label)?;
        let under = format!("Go back to how your system was {}.", day_and_time(at, cx));
        let button = self.go_back_button(label.clone(), w, cx);
        let p = self.palette;
        let mark = sign(Icon::Undo, p.text, p).into_any_element();
        Some(self.row(
            Some(mark),
            format!("back-{label}"),
            title.to_string(),
            under,
            Some(button),
        ))
    }

    fn go_back_button(&mut self, label: String, w: &Window, cx: &mut Context<Self>) -> AnyElement {
        let enabled = !self.acting && self.goes_back_to.is_none();
        let when = snapshots::update_snapshot_time(&label).map_or_else(|| label.clone(), |at| day_and_time(at, cx));
        self.small_button(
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

    fn no_snapshot(&mut self, why: &NoSnapshot, w: &Window, cx: &mut Context<Self>) -> Shown {
        let enabled = self.can_begin();
        let offers = self.goes_back_to.is_none();
        let waited_for_a_restore = why.reason == NoSnapshotReason::RestorePending;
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
        let p = self.palette;
        let line = if waited_for_a_restore {
            "The update stopped before changing anything."
        } else {
            "No snapshot could be taken first, so the update stopped before changing anything."
        };
        let line = muted("update-note", Role::Label, line, p);
        let is_said_already = waited_for_a_restore && !offers;
        let why = (!is_said_already).then(|| {
            let (title, words) = no_snapshot_words(why);
            panel(p)
                .child(message(
                    (Icon::Info, p.warning, 24.),
                    text("no-snapshot", Role::Heading, title),
                    text("no-snapshot-words", Role::Alert, words),
                    p,
                ))
                .when(offers, |card| {
                    let without = (!waited_for_a_restore).then_some(without);
                    card.child(actions().justify_end().children(without).child(again))
                })
                .into_any_element()
        });
        Shown {
            line: line.into_any_element(),
            action: None,
            rest: why
                .into_iter()
                .chain(restart.map(IntoElement::into_any_element))
                .chain([self.output_details(w, cx).into_any_element()])
                .collect(),
        }
    }

    fn update_button(&mut self, w: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.goes_back_to.is_some() {
            return None;
        }
        Some(self.varied_button(
            (MAIN.into(), "Update everything"),
            ButtonVariant::Primary,
            self.can_begin(),
            w,
            cx,
            |page, w, cx| page.update_everything(false, w, cx),
        ))
    }

    fn failed(&mut self, why: &str, w: &Window, cx: &mut Context<Self>) -> Shown {
        let words = diagnostic(why, "Void and the vendors could not be reached. Check the network.");
        self.cut_off(text("update-failed", Role::Alert, words), w, cx)
    }

    fn interrupted(&mut self, w: &Window, cx: &mut Context<Self>) -> Shown {
        let words = if self.report.job.as_ref().is_some_and(Job::ended_cleaning_up) {
            "What could be updated is updated. It stopped while it cleaned up, and the next update of the system cleans up the rest."
        } else {
            "Some of it may be done. Update everything again to finish it."
        };
        self.cut_off(text("update-interrupted", Role::Alert, words), w, cx)
    }

    fn cut_off(&mut self, why: Stateful<Div>, w: &Window, cx: &mut Context<Self>) -> Shown {
        let action = self.update_button(w, cx);
        let restart = self.restart_card(ButtonVariant::Secondary, w, cx);
        let back = self.way_back("Something not right?", w, cx);
        let details = self.output_details(w, cx);
        Shown {
            line: why.into_any_element(),
            action,
            rest: restart
                .map(IntoElement::into_any_element)
                .into_iter()
                .chain(back.map(IntoElement::into_any_element))
                .chain([details.into_any_element()])
                .collect(),
        }
    }

    fn list(&mut self, shelf: &Shelf, w: &mut Window, cx: &mut Context<Self>) -> Shown {
        let p = self.palette;
        let ready = self.ready.clone();
        let count = ready.count();
        let has_updates_for_everything = ready.count_of_everything() > 0;
        let (alone, apps): (Vec<_>, Vec<_>) = ready.apps.iter().partition(|app| app.is_updated_alone());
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
        let can_look = !looking && self.online;
        let missed = self.not_looked_up.clone();
        let is_up_to_date = ready.is_up_to_date() && !looking && missed.is_empty() && self.said.is_none();
        let look = "Check again";
        let state = numbers(muted("update-state", Role::Status, state, p)).max_w_full();
        let (line, action) = if has_updates_for_everything {
            let again = self
                .text_button((LOOK, look), look.into(), can_look, w, cx, |page, _, cx| {
                    page.look_for_updates(cx);
                })
                .min_h(px(18.));
            let line = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(10.))
                .child(state)
                .child(again);
            (line.into_any_element(), self.update_button(w, cx))
        } else {
            let again = self.plain_button(LOOK.into(), look, can_look, w, cx, |page, _, cx| {
                page.look_for_updates(cx);
            });
            (state.into_any_element(), Some(again))
        };
        let variant = if has_updates_for_everything {
            ButtonVariant::Secondary
        } else {
            ButtonVariant::Primary
        };
        let mut rest: Vec<AnyElement> = Vec::new();
        rest.extend(self.restart_card(variant, w, cx).map(IntoElement::into_any_element));
        let has_lines_of_their_own = !(alone.is_empty() && ready.held.is_empty());
        if has_lines_of_their_own {
            let mut rows = lines(p);
            for app in alone {
                rows = rows.child(self.row_with_its_update(app, 36., shelf, w, cx));
            }
            for app in &ready.held {
                rows = rows.child(self.held_row(app, w, cx));
            }
            rest.push(rows.into_any_element());
        }
        if is_up_to_date {
            let title = if has_lines_of_their_own {
                "Everything else is up to date"
            } else {
                "Everything is up to date"
            };
            let last = self.report.result().map(|result| result.finished_at);
            let words = up_to_date_words(last.filter(|_| self.has_updated()), cx);
            rest.push(
                div()
                    .max_w(p.grow(490.))
                    .pt(px(24.))
                    .pb(px(8.))
                    .child(message(
                        (Icon::Check, p.success, 24.),
                        text("up-to-date", Role::Label, title),
                        text("up-to-date-words", Role::Label, words),
                        p,
                    ))
                    .into_any_element(),
            );
        }
        if !missed.is_empty() {
            let words = format!("Not checked: {}.", missed.join(", "));
            rest.push(muted("update-missed", Role::Alert, words, p).into_any_element());
        }
        if !apps.is_empty() {
            let mut rows = lines(p);
            for app in apps {
                let mark = self.app_mark(&app.name, 36., w, cx);
                let size = app.download.map(|bytes| self.size_words(bytes));
                rows = rows.child(self.app_row(app, mark, size, w, cx));
            }
            rest.push(self.group("update-apps", "Apps", rows));
        }
        if !ready.packages.is_empty() {
            let rows = self.system_rows(&ready, w, cx);
            rest.push(self.group("update-system", "System", rows));
        }
        if has_updates_for_everything && self.goes_back_to.is_none() {
            let words = if ready.packages.is_empty() {
                APPS_ALONE
            } else {
                SNAPSHOT_FIRST
            };
            rest.push(small("update-snapshot", Role::Label, words, p).into_any_element());
        }
        rest.extend(self.snapshots(w, cx).map(IntoElement::into_any_element));
        Shown { line, action, rest }
    }

    fn has_updated(&self) -> bool {
        let result = self.report.result();
        result.is_some_and(|result| result.outcome == UpdateOutcome::Updated && !result.updated.is_empty())
    }

    fn held_row(&mut self, app: &VendorAppCheckItem, w: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let mark = self.app_mark(&app.name, 36., w, cx);
        let name = app.name.clone();
        let look_over = self
            .small_button(format!("held-{name}"), LOOK_OVER, true, w, cx, move |page, w, cx| {
                page.try_again(FailedKind::Held, &name, w, cx);
            })
            .aria_label(format!("{LOOK_OVER} {}", app.label));
        self.row(
            Some(mark),
            format!("app-{}", app.name),
            app.label.clone(),
            held_words(app),
            Some(look_over.into_any_element()),
        )
    }

    fn row_with_its_update(
        &mut self,
        app: &VendorAppCheckItem,
        edge: f32,
        shelf: &Shelf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mark = self.app_mark(&app.name, edge, w, cx);
        let (enabled, name) = (self.can_update_app(&app.name, shelf), app.name.clone());
        let id = format!("alone-{name}");
        let update = self
            .small_button(id.clone(), "Update", enabled, w, cx, move |page, w, cx| {
                page.try_again(FailedKind::App, &name, w, cx);
            })
            .aria_label(format!("Update {}", app.label));
        self.row(
            Some(mark),
            format!("app-{}", app.name),
            app.label.clone(),
            alone_words(app),
            Some(update.into_any_element()),
        )
    }

    fn app_row(
        &mut self,
        app: &VendorAppCheckItem,
        mark: AnyElement,
        size: Option<AnyElement>,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let under = app_words(app);
        let (id, spoken) = (format!("app-{}", app.name), format!("{} · {under}", app.label));
        let title = Title::Words(app.label.clone());
        if self.known(&app.name).is_none() {
            let content = self.content(Some(mark), title, self.under(under), size);
            return self.group_of(id, spoken, content);
        }
        let under = numbers(small("versions", Role::Label, under, self.palette));
        let content = self.content(Some(mark), title, under, size);
        let focus = self.buttons.handle(format!("page-{}", app.name), cx);
        let (page, name) = (cx.weak_entity(), app.name.clone());
        let open = move |_: &mut Window, cx: &mut App| {
            let _ = page.update(cx, |_, cx| cx.emit(UpdatesEvent::ShowApp(name.clone())));
        };
        let link = content
            .id("open")
            .role(Role::Link)
            .aria_label(app.label.clone())
            .track_focus(&focus)
            .rounded(px(crowbar_ui::RADIUS_CONTROL))
            .cursor_pointer();
        let link = parts::marked(link, &focus, self.palette, w);
        self.group_of(id, spoken, bind_activate(link, true, open))
    }

    fn system_rows(&mut self, ready: &ReadyUpdates, w: &Window, cx: &mut Context<Self>) -> Lines {
        let p = self.palette;
        let mut rows = lines(p);
        for part in system_parts(&ready.packages) {
            match part {
                SystemPart::Package {
                    icon,
                    title,
                    under,
                    package,
                } => {
                    let size = (package.download > 0).then(|| self.size_words(package.download));
                    let mark = Some(symbol(icon, 36., p).into_any_element());
                    rows = rows.child(match title {
                        Some(title) => self.row(mark, format!("package-{}", package.name), title.into(), under, size),
                        None => self.package_row(mark, &package.name, under, size),
                    });
                }
                SystemPart::Rest { title, under, packages } => {
                    let is_open = self.every_package;
                    let (words, name) = if is_open {
                        ("Hide", format!("Hide the {title}"))
                    } else {
                        ("Show", format!("Show the {title}"))
                    };
                    let toggle = self
                        .text_button(("update-packages", words), name, true, w, cx, |page, _, cx| {
                            page.every_package = !page.every_package;
                            cx.notify();
                        })
                        .aria_expanded(is_open);
                    let download = packages.iter().map(|package| package.download).sum();
                    let end = div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(toggle)
                        .child(self.size_words(download));
                    let mark = symbol(Icon::Package, 36., p).into_any_element();
                    rows = rows.child(self.row(
                        Some(mark),
                        "package-rest".into(),
                        title,
                        under,
                        Some(end.into_any_element()),
                    ));
                    for package in packages.into_iter().filter(|_| is_open) {
                        let size = (package.download > 0).then(|| self.size_words(package.download));
                        rows = rows.child(
                            self.package_row(
                                None,
                                &package.name,
                                from_to(package.from.as_deref(), package.to.as_deref()),
                                size,
                            )
                            .pl(px(48.)),
                        );
                    }
                }
            }
        }
        rows
    }

    fn group(&self, id: &'static str, title: &'static str, rows: Lines) -> AnyElement {
        stack(8.)
            .child(group_title(id, title, self.palette))
            .child(rows)
            .into_any_element()
    }

    fn size_words(&self, bytes: u64) -> AnyElement {
        numbers(div())
            .flex_none()
            .text_size(self.palette.interface.px(12.))
            .text_color(rgb(self.palette.muted))
            .child(file_size(bytes))
            .into_any_element()
    }

    fn snapshots(&mut self, w: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let labels = self.snapshots.clone();
        if labels.is_empty() {
            return None;
        }
        let p = self.palette;
        let mut rows = lines(p);
        for label in labels {
            let Some(at) = snapshots::update_snapshot_time(&label) else {
                continue;
            };
            let title = snapshot_words(self.changed_since(&label));
            let button = self.go_back_button(label.clone(), w, cx);
            rows = rows.child(self.row(
                None,
                format!("snapshot-{label}"),
                title,
                capitalized(&day_and_time(at, cx)),
                Some(button),
            ));
        }
        Some(
            stack(8.)
                .child(group_title("update-snapshots", "Snapshots", p))
                .child(rows)
                .child(small(
                    "snapshot-note",
                    Role::Label,
                    "Your system returns to that point after a restart. Your own files, and apps in your home folder, stay as they are.",
                    p,
                )),
        )
    }
}

impl EventEmitter<UpdatesEvent> for Updates {}

impl Updates {
    pub(crate) fn page(
        &mut self,
        above: Vec<AnyElement>,
        shelf: &Shelf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.drawn = self.ended_and_unseen().map(str::to_string);
        let p = self.palette;
        let layout = Layout::fit(p, w);
        let is_revealing = parts::reveals(&mut self.seen, w, cx);
        let body = self.body(layout, shelf, w, cx);
        parts::scrolled("updates", &self.scroll, above, body, is_revealing, layout, p)
    }
}

fn start(jobs: &Jobs, without_snapshot: bool) -> Result<UpdateReport, ActionError> {
    updates::start_in_background(jobs, without_snapshot)
}

fn has_news(jobs: &Jobs) -> bool {
    UpdateReport::read(jobs).is_ok_and(|report| {
        !matches!(View::of(&report), View::List) || report.job.is_some_and(|job| !job.restart_on_offer().is_empty())
    })
}
