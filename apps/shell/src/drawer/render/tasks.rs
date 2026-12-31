// SPDX-License-Identifier: MIT
mod button;
mod experiment;
mod workspace;

use super::places::WorksIn;
use super::*;
use crowbar_protocol::lever::{
    DelegateAccess, FleetTaskState, FleetTaskView, GroupAction, OverlapEvidence, PauseState, REPEAT_WARNING,
    RecoveryAction, RecoveryState, RetryState, TaskDelegates, TaskDiscussion, TaskState, TaskSummary, TaskSystemCopy,
    ThreadState, ThreadSummary, full_mode_name, mode_can_write, same_access,
};
use std::fmt::Write as _;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Activity {
    Independent,
    Queued,
    Waiting,
    Retrying,
    Working,
    Offline,
    Failed,
    Stopped,
    Refused,
    NotStarted,
    Interrupted,
    Unavailable,
    Done,
}

impl Activity {
    fn of(task: &TaskSummary, child: Option<&ThreadSummary>, online: bool) -> Self {
        let child = child.filter(|_| !task.independent);
        let active = task.state.is_active() || child.is_some_and(|c| c.working || c.waiting);
        if active && !online {
            return Self::Offline;
        }
        if task.active_and_attached()
            && task.group_paused()
            && task
                .pause
                .is_some_and(|p| matches!(p.state, PauseState::Paused | PauseState::Waiting))
        {
            return Self::Queued;
        }
        if let Some(status) = task.fleet.as_deref().and_then(FleetTaskView::status) {
            return match status {
                FleetTaskState::Working if task.independent => Self::Independent,
                FleetTaskState::Working => Self::Working,
                FleetTaskState::Question => Self::Waiting,
                FleetTaskState::LocalDecision => Self::Queued,
                FleetTaskState::Done => Self::Done,
                FleetTaskState::Failed | FleetTaskState::OutcomeUnknown => Self::Failed,
                FleetTaskState::Interrupted => Self::Interrupted,
                FleetTaskState::Refused => Self::Refused,
                FleetTaskState::Stopped => Self::Stopped,
                FleetTaskState::Stopping | FleetTaskState::Unsent | FleetTaskState::Unconfirmed => Self::Offline,
            };
        }
        if task.waits_to_start() {
            return Self::Queued;
        }
        if active && task.independent {
            return Self::Independent;
        }
        if !task.independent && (task.waiting || child.is_some_and(|c| c.waiting)) {
            return Self::Waiting;
        }
        if task.retry_reason().is_some() {
            return Self::Retrying;
        }
        if active {
            return Self::Working;
        }
        if child.is_some_and(|c| c.state == ThreadState::Failed && c.unread) {
            return Self::Failed;
        }
        match task.state {
            TaskState::Refused => Self::Refused,
            TaskState::Stopped if task.group_stopped || task.unstarted() => Self::Stopped,
            _ if task.never_started() => Self::NotStarted,
            _ if task.child.is_none() => Self::Unavailable,
            TaskState::Done => Self::Done,
            TaskState::Stopped => Self::Stopped,
            TaskState::Interrupted => Self::Interrupted,
            _ => Self::Failed,
        }
    }

    fn symbol(self, p: Palette) -> Div {
        let color = self.colour(p);
        let area = div()
            .flex_none()
            .w(px(12.))
            .h(p.grow(16.))
            .flex()
            .items_center()
            .justify_center();
        match self {
            Self::Waiting | Self::Queued => area.child(icon("clock", color, 13.)),
            Self::Working | Self::Retrying | Self::Independent => area.child(style::state_dot(color)),
            Self::Done => area.child(icon("check", color, 14.)),
            Self::Stopped => area.child(div().size(px(7.)).rounded(px(1.5)).bg(rgb(color))),
            _ => area.child(icon("alert", color, 13.)),
        }
    }

    fn colour(self, p: Palette) -> u32 {
        match self {
            Self::Waiting => p.warning(),
            Self::Working => style::accent_ink(p),
            Self::Done => p.success(),
            Self::Retrying | Self::Queued | Self::Offline | Self::Stopped | Self::Unavailable | Self::Independent => {
                p.muted
            }
            _ => p.danger(),
        }
    }
}

fn linked<'a>(task: &TaskSummary, threads: &'a [ThreadSummary]) -> Option<&'a ThreadSummary> {
    let link = task.child.as_ref()?;
    threads
        .iter()
        .find(|t| t.thread == link.thread && t.parent.as_deref().is_none_or(|parent| parent.task == task.id))
}

fn harness(task: &TaskSummary, state: &agent::AgentState) -> rows::HarnessMark {
    if matches!(task.fleet.as_deref(), Some(FleetTaskView::Outgoing { .. })) {
        return rows::HarnessMark {
            dimmed: None,
            ..rows::removed_mark(&task.instance)
        };
    }
    state
        .instances()
        .iter()
        .find(|i| i.config.id == task.instance)
        .map_or_else(
            || rows::removed_mark(&task.instance),
            |i| rows::instance_mark(i, state.instances()),
        )
}

fn has_result(task: &TaskSummary) -> bool {
    task.state == TaskState::Done
        && (task.child.is_some()
            || task.excerpt.is_some() && matches!(task.fleet.as_deref(), Some(FleetTaskView::Outgoing { .. })))
}

fn discussion(parent: &agent::AgentState, tasks: &[TaskSummary], p: Palette) -> Option<Div> {
    let first = tasks.first()?;
    let record = first.discussion.as_deref()?;
    if record.messages.is_empty() && !record.limited {
        return None;
    }
    let mut column = div()
        .w_full()
        .min_w_0()
        .pl(px(26.))
        .pr(px(6.))
        .py(px(6.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(p.muted));
    for message in &record.messages {
        let title = message.heading(parent.thread().unwrap_or_default(), tasks.iter());
        column = column.child(
            div()
                .id(SharedString::from(format!(
                    "task-message:{}:{}",
                    first.group, message.id
                )))
                .role(Role::Label)
                .aria_label(format!("{title}\n{}", message.text))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().w_full().font_weight(FontWeight::MEDIUM).child(title))
                .child(
                    div()
                        .w_full()
                        .text_size(p.interface.px(style::BODY))
                        .line_height(p.interface.line(21.))
                        .text_color(rgb(p.text))
                        .child(message.text.clone()),
                ),
        );
    }
    Some(column.when(record.limited, |d| {
        d.child(
            div()
                .id(SharedString::from(format!("task-message-limit:{}", first.group)))
                .role(Role::Label)
                .aria_label(TaskDiscussion::LIMIT_NOTICE)
                .text_color(rgb(p.warning()))
                .child(TaskDiscussion::LIMIT_NOTICE),
        )
    }))
}

pub(super) fn task_status(task: &TaskSummary, waiting: bool, online: bool) -> &'static str {
    if online && let Some(status) = task.pause_status() {
        return status;
    }
    if let Some(status) = task.fleet.as_deref().and_then(FleetTaskView::status) {
        return if !online && task.state.is_active() {
            "Offline"
        } else {
            status.label()
        };
    }
    match task.state {
        TaskState::Refused => "Refused",
        TaskState::Stopped if task.group_stopped || task.unstarted() => "Stopped",
        _ if task.never_started() => "Not started",
        _ if task.child.is_none() && task.state != TaskState::Starting && task.dispatch_warning().is_none() => {
            if task.system_copy.is_some() {
                "Thread unavailable"
            } else {
                "Child unavailable"
            }
        }
        TaskState::Starting | TaskState::Working if !online => "Offline",
        TaskState::Starting | TaskState::Working if waiting => "Waiting for you",
        _ if task.waits_to_start() => "Waiting to start",
        TaskState::Starting => "Starting",
        TaskState::Working => "Working",
        TaskState::Done => "Done",
        TaskState::Failed => "Failed",
        TaskState::Interrupted => "Interrupted",
        TaskState::Stopped => "Stopped",
        TaskState::Other(_) => "Unknown",
    }
}

fn task_error(task: &TaskSummary) -> Option<String> {
    task.error
        .as_deref()
        .and_then(|text| agent::single_line_excerpt(text, 240))
}

/// The line a task row adds when the assignment did not start at once.
pub(super) fn retry_line(task: &TaskSummary, child: Option<&ThreadSummary>, online: bool) -> Option<String> {
    if task.pause_status().is_some() {
        return None;
    }
    let retry = task.retry.as_ref()?;
    match Activity::of(task, child, online) {
        Activity::Retrying => task
            .retry_reason()
            .map(|reason| format!("Attempt {} of {} is next. {reason}", retry.attempt, retry.limit)),
        Activity::Working | Activity::Waiting if task.state.is_active() && !task.waits_to_retry() => {
            task.retry_status()
        }
        Activity::Failed | Activity::Stopped | Activity::Unavailable
            if retry.state == RetryState::Unsent && task.dispatch_warning().is_none() =>
        {
            task.retry_status()
        }
        _ => None,
    }
}

/// Single-line preview text shown inline on a delegated task row.
pub(super) fn task_preview(task: &TaskSummary, child: Option<&ThreadSummary>, online: bool) -> Option<String> {
    if let Some(notice) = task.fleet.as_deref().and_then(FleetTaskView::notice) {
        return Some(notice.text().into());
    }
    let last_progress = || {
        task.activity
            .as_deref()
            .and_then(|s| agent::single_line_excerpt(s, 160))
            .map(|s| format!("{} · {s}", task.last_progress_label()))
    };
    let error = || task_error(task);
    if task.dispatch_warning().is_some() {
        return last_progress().or_else(error);
    }
    let activity = Activity::of(task, child, online);
    match activity {
        Activity::Working | Activity::Independent if waits_for_delegates(task) => None,
        Activity::Working | Activity::Independent => task
            .activity
            .as_deref()
            .and_then(|s| agent::single_line_excerpt(s, 160))
            .or_else(|| {
                (!task.independent)
                    .then_some(child)
                    .flatten()
                    .and_then(|c| c.parent.as_deref())
                    .filter(|p| p.task == task.id)
                    .and_then(|p| p.activity.as_ref())
                    .map(|a| a.label().to_string())
            })
            .or_else(|| (!task.state.is_active()).then(|| "Follow-up working".to_string())),
        Activity::Retrying => None,
        Activity::Queued => task.wait_status().filter(|_| task.pause_status().is_none()),
        Activity::Waiting => task
            .activity
            .as_deref()
            .and_then(|s| agent::single_line_excerpt(s, 120)),
        Activity::Done => task.excerpt.as_deref().and_then(|s| agent::single_line_excerpt(s, 160)),
        Activity::Interrupted if task.excerpt.is_some() => task
            .excerpt
            .as_deref()
            .and_then(|s| agent::single_line_excerpt(s, 160))
            .map(|s| format!("Answer saved · {s}")),
        Activity::Interrupted if task.activity.is_some() => last_progress(),
        Activity::Failed | Activity::Refused | Activity::NotStarted | Activity::Interrupted => {
            error().or_else(|| (task.state == TaskState::Done).then(|| "Follow-up failed".to_string()))
        }
        Activity::Stopped | Activity::Offline | Activity::Unavailable => error(),
    }
}

fn waits_for_delegates(task: &TaskSummary) -> bool {
    task.state.is_active() && task.delegates.as_ref().is_some_and(|delegates| delegates.awaited)
}

fn delegates_line(task: &TaskSummary, activity: Activity) -> Option<String> {
    task.delegates_status().filter(|_| {
        matches!(activity, Activity::Working | Activity::Independent)
            || task.group_paused() && task.active_and_attached()
            || task.delegates.as_ref().is_some_and(TaskDelegates::has_paired_stop)
    })
}

struct AskingDelegate<'a> {
    task: &'a str,
    thread: &'a ThreadSummary,
    others: usize,
}

impl<'a> AskingDelegate<'a> {
    fn of(state: &'a agent::AgentState, parent: &str) -> Vec<Self> {
        let attachments = rows::Attachments::of(state.threads());
        let asking: Vec<_> = state
            .threads()
            .iter()
            .filter(|thread| thread.waiting && !thread.archived)
            .collect();
        state
            .threads()
            .iter()
            .filter(|child| {
                !child.archived && child.is_delegate_of(parent) && Some(child.thread.as_str()) != state.thread()
            })
            .filter_map(|child| {
                let task = &child.parent.as_ref()?.task;
                if state.tasks().any(|member| member.id == *task && member.group_paused()) {
                    return None;
                }
                let mut below = asking
                    .iter()
                    .filter(|thread| thread.thread == child.thread || attachments.is_under(thread, &child.thread));
                Some(Self {
                    task,
                    thread: below.next()?,
                    others: below.count(),
                })
            })
            .collect()
    }
}

fn purpose(task: &TaskSummary) -> String {
    task.purpose
        .clone()
        .unwrap_or_else(|| format!("Task {}", task.position + 1))
}

pub(super) fn task_title(task: &TaskSummary) -> String {
    let title = purpose(task);
    match task.fleet.as_deref() {
        Some(fleet) => format!("{} · {title}", fleet.location()),
        None => title,
    }
}

pub(super) fn stop_group_help(tasks: &[TaskSummary]) -> &'static str {
    for task in tasks.iter().filter(|task| task.active_and_attached()) {
        if let Some(FleetTaskView::Outgoing { handoff, .. }) = task.fleet.as_deref() {
            return if *handoff {
                "Cancel the report and request Stop. Keep handoffs open or use fleet sync. Only the assigned machine can confirm Stop."
            } else {
                "Cancel the report and request Stop. Use fleet sync for each paired task to send Stop and check the result. Independent threads keep working."
            };
        }
    }
    "Stop unfinished work in this group and cancel its report. Independent threads keep working."
}

pub(super) fn paired_task_note(task: &TaskSummary) -> Option<String> {
    let fleet = task.fleet.as_deref()?;
    let FleetTaskView::Outgoing {
        goal, handoff, child, ..
    } = fleet
    else {
        return None;
    };
    let mut label = fleet.location();
    let action = match fleet.status()? {
        FleetTaskState::Question => "Answer with fleet decide",
        FleetTaskState::Stopping if *handoff => "Keep handoffs open or use fleet sync",
        FleetTaskState::Stopping => "Send or check Stop with fleet sync",
        FleetTaskState::Unsent if goal.is_some() => "Open the goal to review this task",
        FleetTaskState::Unsent => "Start with fleet sync",
        FleetTaskState::Unconfirmed if goal.is_some() && child.is_none() => {
            "Check with fleet receipt · retrying may start work"
        }
        FleetTaskState::Unconfirmed if goal.is_some() => "Check with fleet receipt",
        FleetTaskState::Unconfirmed if *handoff && child.is_none() => {
            "Check the owner first · fleet sync can send the brief"
        }
        FleetTaskState::Unconfirmed => "Check with fleet sync",
        FleetTaskState::OutcomeUnknown => "Work may still be running there",
        FleetTaskState::Working if task.independent => "Independent",
        _ => return Some(label),
    };
    let _ = write!(label, " · {action}");
    Some(label)
}

pub(super) fn access_note(access: DelegateAccess, mode: &str, independent: bool, parent: Option<&str>) -> String {
    if access.limited() {
        return access.description().to_owned();
    }
    if !independent {
        let name = full_mode_name(mode);
        return if mode.is_empty() {
            "Its access isn’t known yet.".to_owned()
        } else if parent.is_some_and(|parent| same_access(parent, mode)) {
            format!("Has its parent’s access: {name}.")
        } else {
            format!("Access: {name}.")
        };
    }
    let can = if mode_can_write(mode) {
        "Can change files."
    } else {
        "Can’t change files."
    };
    format!("{can} The former parent no longer limits this thread.")
}

struct RowMark {
    id: String,
    selector: &'static str,
    glyph: &'static str,
    words: &'static str,
    tip: String,
}

impl RowMark {
    fn icon(&self, p: Palette) -> Stateful<Div> {
        let (tip, selector) = (self.tip.clone(), self.selector);
        div()
            .id(SharedString::from(self.id.clone()))
            .debug_selector(|| selector.into())
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .child(icon(self.glyph, p.muted, 11.))
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
    }

    fn words(&self, p: Palette) -> Div {
        let selector = self.selector;
        div()
            .debug_selector(move || format!("{selector}-words"))
            .flex_none()
            .ml(px(-4.))
            .whitespace_nowrap()
            .text_size(p.interface.px(style::META))
            .child(self.words)
    }
}

struct FileNote {
    text: String,
    sure: bool,
}

impl FileNote {
    fn all(task: &TaskSummary) -> Vec<Self> {
        task.changes
            .iter()
            .flat_map(|changes| [(changes.changed(), true), (changes.doubted(), false)])
            .filter_map(|(text, sure)| Some(Self { text: text?, sure }))
            .chain(task.overlaps.iter().map(|overlap| Self {
                text: overlap.warning(),
                sure: overlap.evidence == OverlapEvidence::Expected,
            }))
            .collect()
    }

    fn rows(notes: &[Self], task: &str, p: Palette) -> Vec<AnyElement> {
        const SHOWN: usize = 2;
        let (shown, more) = notes.split_at(notes.len().min(SHOWN));
        let hidden = more
            .iter()
            .map(|note| note.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        shown
            .iter()
            .map(|note| {
                div()
                    .text_color(rgb(if note.sure { p.muted } else { p.warning() }))
                    .child(note.text.clone())
                    .into_any_element()
            })
            .chain((!more.is_empty()).then(|| {
                div()
                    .id(SharedString::from(format!("task-files:{task}")))
                    .debug_selector(|| "task-more-files".into())
                    .child(format!("{} more like this", more.len()))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(hidden.clone(), p)).into())
                    .into_any_element()
            }))
            .collect()
    }
}

#[derive(Clone, Copy)]
pub(super) struct TaskRows<'a> {
    pub(super) controller: &'a AgentRenderSnapshot,
    pub(super) parent: &'a agent::AgentState,
    pub(super) palette: Palette,
    pub(super) now: i64,
}

pub(super) enum TaskLink<'a> {
    Task(&'a TaskSummary),
    Waiting { task: &'a str, in_front: bool },
    Earlier(&'a str),
    Result(&'a TaskSummary),
}

pub(super) fn overlap_space(controller: &AgentRenderSnapshot, p: Palette) -> Pixels {
    if controller.overlaps().is_empty() {
        return px(0.);
    }
    let lines = if controller.pending_ask.is_some() { 3. } else { 5. };
    p.interface.line(18.) * lines + px(18.)
}

impl AgentSurface {
    pub(super) fn related_identity(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let instance = state
            .active_instance()
            .and_then(|id| state.instances().iter().find(|i| i.config.id == id));
        let mark = instance.map_or_else(
            || {
                rows::removed_mark(
                    state
                        .thread_harness_name()
                        .or(state.active_instance())
                        .unwrap_or("Harness"),
                )
            },
            |instance| rows::instance_mark(instance, state.instances()),
        );
        let model = state.shown_model();
        let mut identity = model
            .as_ref()
            .map_or_else(|| mark.name.clone(), |m| state.model_label(m));
        let mut full = format!("{} · {identity}", mark.name);
        identity = picker::short_model_name(&identity).to_string();
        if let Some(effort) = state.shown_effort().filter(|e| e != "default") {
            let effort = state.effort_label(model.as_deref(), &effort);
            let _ = write!(identity, " · {effort}");
            let _ = write!(full, " · {effort}");
        }
        let promote = state.thread().filter(|_| {
            state
                .task_parent()
                .is_some_and(|parent| !parent.independent && parent.system_copy.is_none())
                && !controller.confirm_promotion
        });
        let stop = state.can_stop() && !state.in_side();
        let compact = column < 420.;
        let mode = state.shown_mode();
        let works_in = WorksIn::of_open_child(controller);
        let access = if state.side_draft().is_some() {
            Some("Parent’s access".to_owned())
        } else if matches!(works_in, Some(WorksIn::SystemCopy(copy)) if !copy.ended) {
            Some("Root in copy".into())
        } else if let Some(limit) = state
            .task_parent()
            .map(|task| task.access)
            .filter(|access| access.limited())
        {
            Some(limit.label().to_owned())
        } else {
            mode.as_deref().map(|mode| agent::mode_name(mode, state.modes()))
        };
        let description = state.task_parent().map_or_else(
            || "Access to this folder".to_owned(),
            |task| {
                let mode = mode.as_deref().unwrap_or_default();
                let note = access_note(task.access, mode, task.independent, state.mode_of(&task.thread));
                let writes = !task.access.limited() && mode_can_write(mode);
                match works_in {
                    Some(WorksIn::SystemCopy(copy)) if copy.ended => {
                        format!("{note}\n{}", crowbar_protocol::lever::TaskSystemCopy::FOLLOW_UP)
                    }
                    Some(WorksIn::SystemCopy(..)) => crowbar_protocol::lever::TaskSystemCopy::SCOPE.into(),
                    Some(WorksIn::Project(_)) if writes => format!("{note}\nWorks in the project folder."),
                    Some(place @ WorksIn::Project(_)) => format!("{note}\n{}", place.reads()),
                    _ => note,
                }
            },
        );
        let place = works_in.filter(|place| place.is_copy()).map(|place| {
            let mut details = place.details(controller.project.browse_home.as_deref());
            if let Some(facts) = &controller.own_copy_facts {
                let _ = write!(details, "\n{facts}");
            }
            (place, details)
        });
        let gap = px(if compact { 4. } else { 7. });
        let mut minimum = px(15.) + gap + p.grow(32.);
        let compact_access = access.as_ref().is_some_and(|name| name.chars().count() > 20);
        if let Some(name) = &access {
            let label = if compact_access {
                p.grow(60.)
            } else {
                let run = TextRun {
                    len: name.len(),
                    font: p.interface.font(),
                    ..Default::default()
                };
                window
                    .text_system()
                    .shape_line(name.clone().into(), p.interface.px(style::SMALL), &[run], None)
                    .width()
                    .ceil()
            };
            minimum += gap + px(if compact { 18. } else { 26. }) + label;
        }
        if place.is_some() {
            minimum += gap + px(13.);
        }
        let separate = matches!(works_in, Some(WorksIn::SystemCopy(..))) && !chrome::tiny_display(window, p);
        let metadata = div()
            .flex_1()
            .flex_basis(if separate { p.grow(80.) } else { minimum })
            .min_w_0()
            .flex()
            .items_center()
            .gap(gap)
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(p.muted))
            .child(thread_list::harness_icon(&mark, 15., p.canvas, p))
            .child(
                div()
                    .id("review-model")
                    .role(Role::Label)
                    .aria_label(full.clone())
                    .flex_shrink(1.)
                    .min_w_0()
                    .truncate()
                    .child(identity)
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(full.clone(), p)).into()),
            );
        let access = access.map(|name| {
            div()
                .id("review-access")
                .role(Role::Label)
                .aria_label(name.clone())
                .aria_description(description.clone())
                .when_else(compact_access, gpui::Styled::min_w_0, gpui::Styled::flex_none)
                .flex()
                .items_center()
                .gap(px(5.))
                .when(!compact, |d| d.px(px(4.)))
                .h(p.grow(22.))
                .child(div().flex_none().child(icon("shield", p.muted, 13.)))
                .child(div().min_w_0().text_ellipsis().child(name))
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(description.clone(), p)).into())
        });
        let place = place.map(|(place, details)| {
            div()
                .id("child-place")
                .debug_selector(|| "child-place".into())
                .role(Role::Label)
                .aria_label(place.label())
                .aria_description(details.clone())
                .when_else(separate, gpui::Styled::flex_none, |d| d.flex_shrink(1000.))
                .min_w(px(13.))
                .h(p.grow(22.))
                .overflow_hidden()
                .flex()
                .flex_wrap()
                .gap_x(px(5.))
                .child(
                    div()
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .child(icon(place.glyph(), p.muted, 13.)),
                )
                .child(
                    div()
                        .debug_selector(|| "child-place-words".into())
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .child(place.label()),
                )
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(details.clone(), p)).into())
        });
        let (metadata, scope) = if separate {
            let scope = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(12.))
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.muted))
                .children(place)
                .children(access);
            (metadata, Some(scope))
        } else {
            (metadata.children(access).children(place), None)
        };
        let row = div()
            .flex_none()
            .w(px(column))
            .mx_auto()
            .px(px(style::GUTTER))
            .pt(px(10.))
            .flex()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_x(px(8.))
            .gap_y(px(2.))
            .child(metadata)
            .children(self.change_view_button(controller, column, p, cx))
            .when(stop || promote.is_some(), |row| {
                row.child(
                    div()
                        .flex_none()
                        .ml_auto()
                        .flex()
                        .items_center()
                        .gap(px(if compact { 6. } else { 12. }))
                        .text_color(rgb(p.muted))
                        .when_some(promote, |actions, thread| {
                            actions.child(
                                self.evidence_action(
                                    ThreadAction::AskPromotion(thread.into()),
                                    "Detach".into(),
                                    state.connected() && !state.is_busy(),
                                    p,
                                    cx,
                                )
                                .aria_label("Detach from parent…")
                                .aria_description("Make this thread independent")
                                .tooltip(move |_, cx| {
                                    cx.new(|_| style::Tip::new("Make this thread independent", p)).into()
                                })
                                .font_weight(FontWeight::MEDIUM),
                            )
                        })
                        .when(stop, |actions| {
                            actions.child(self.stop_control(state, column < 390., p, cx))
                        }),
                )
            })
            .children(scope)
            .when_some(
                state.assignment_access_limit().filter(|_| {
                    !controller.task_details
                        && controller.pending_question.is_none()
                        && !chrome::tiny_display(window, p)
                }),
                |row, limit| {
                    row.when_some(works_in, |row, place| match place {
                        WorksIn::SystemCopy(copy) => {
                            row.children(experiment::child_approval(copy, chrome::short_display(window, p), p))
                        }
                        _ => row,
                    })
                    .child(
                        div()
                            .id("child-access-limit")
                            .debug_selector(|| "child-access-limit".into())
                            .role(Role::Label)
                            .aria_label(limit.clone())
                            .flex_none()
                            .w_full()
                            .text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(18.))
                            .text_color(rgb(p.muted))
                            .child(limit),
                    )
                },
            );
        let Some(fleet) = state.task_parent().and_then(|parent| parent.fleet.as_deref()) else {
            return row;
        };
        let details = fleet.details();
        let location = fleet.location();
        div().flex_none().flex().flex_col().child(row).child(
            div()
                .w(px(column))
                .mx_auto()
                .px(px(style::GUTTER))
                .text_size(p.interface.px(style::SMALL))
                .line_height(p.interface.line(18.))
                .text_color(rgb(p.muted))
                .child(
                    div()
                        .id("task-origin")
                        .role(Role::Label)
                        .aria_label(location.clone())
                        .aria_description(details.clone())
                        .w_full()
                        .truncate()
                        .child(location)
                        .tooltip(move |_, cx| cx.new(|_| style::Tip::new(details.clone(), p)).into()),
                ),
        )
    }

    pub(super) fn child_overlaps(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let overlaps = controller.overlaps();
        if overlaps.is_empty() {
            return None;
        }
        let state = window.use_state(cx, |_, cx| (ScrollHandle::new(), cx.focus_handle().tab_stop(true)));
        let (scroll, focus) = state.read(cx);
        self.track_transient_control(focus.clone());
        let line = p.interface.line(18.);
        let body = div()
            .id("child-overlaps")
            .role(Role::Group)
            .aria_label("Overlapping edits")
            .max_h(overlap_space(controller, p) - px(6.))
            .overflow_y_scroll()
            .bg(rgb(style::block_fill(p)))
            .px(px(10.))
            .py(px(6.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(line)
            .text_color(rgb(p.text))
            .children(overlaps.iter().map(|overlap| {
                let warning = overlap.warning();
                div()
                    .id(SharedString::from(format!(
                        "child-overlap-{}-{:?}",
                        overlap.thread, overlap.evidence
                    )))
                    .role(Role::Alert)
                    .aria_label(warning.clone())
                    .aria_value(warning.clone())
                    .a11y_synthetic_children(|tree| tree.parent_node().set_live(gpui::accesskit::Live::Polite))
                    .flex_none()
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .child(div().flex_none().pt(px(2.)).child(icon("alert", p.warning(), 14.)))
                    .child(div().flex_1().min_w_0().child(warning))
            }));
        Some(
            div()
                .flex_none()
                .w(px(column - 2. * style::GUTTER))
                .mx_auto()
                .pt(px(6.))
                .child(controls::scroll_panel(body, scroll.clone(), line, p, Some(focus))),
        )
    }

    pub(super) fn child_ownership(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let thread = state.thread()?;
        let source = state.task_parent()?;
        if !source.independent && !controller.confirm_promotion {
            return None;
        }
        let enabled = state.connected() && !state.is_busy();
        let row = div()
            .flex_none()
            .w(px(column))
            .mx_auto()
            .px(px(style::GUTTER))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .text_color(rgb(p.muted));
        if source.independent {
            let mut row = row.child("Independent");
            if state.visible_parent().is_none() {
                row = row.child("· Source unavailable");
            } else if !controller.task_details {
                row = row.child(self.evidence_action(
                    ThreadAction::TaskSource {
                        child: thread.into(),
                        target: agent::TaskPlace::Parent,
                    },
                    format!("Open source · turn {}", source.turn),
                    enabled,
                    p,
                    cx,
                ));
            }
            return Some(row);
        }
        let gave_work = state.threads().iter().any(|listed| listed.is_delegate_of(thread));
        let explanation = SharedString::from(source.promotion_explanation(gave_work));
        let panel = div()
            .w_full()
            .mt(px(6.))
            .p(px(10.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(style::block_fill(p)))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .id("promotion-title")
                    .role(Role::Heading)
                    .aria_label("Make this thread independent?")
                    .text_size(p.interface.px(style::UI))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .child("Make this thread independent?"),
            )
            .child(
                div()
                    .id("promotion-explanation")
                    .role(Role::Label)
                    .aria_label(explanation.clone())
                    .text_color(rgb(p.text))
                    .child(explanation.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(12.))
                    .child(self.evidence_action(ThreadAction::CancelPromotion, "Cancel".into(), true, p, cx))
                    .child(
                        self.evidence_action(
                            ThreadAction::ConfirmPromotion(thread.into()),
                            "Make independent".into(),
                            enabled,
                            p,
                            cx,
                        )
                        .aria_description(explanation),
                    ),
            );
        Some(row.child(panel))
    }

    pub(super) fn waiting_tasks(
        &self,
        state: &agent::AgentState,
        parent: Option<&str>,
        width: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let mut links = Vec::new();
        if !state.connected() {
            return links;
        }
        let Some(parent) = parent else { return links };
        let attachments = rows::Attachments::of(state.threads());
        for asking in AskingDelegate::of(state, parent) {
            let title = rows::attached_title(&attachments, parent, asking.thread);
            let others = (asking.others > 0).then(|| format!("{} more", asking.others));
            let mut label = format!("Waiting for you · {title}");
            if let Some(others) = &others {
                let _ = write!(label, " · {others}");
            }
            let text = div()
                .pl(px(style::column_inset(width) - 1.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(p.interface.px(style::SMALL))
                .line_height(p.interface.line(18.))
                .child(Activity::Waiting.symbol(p))
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.warning()))
                        .child("Waiting for you"),
                )
                .child(div().min_w_0().text_ellipsis().child(title.clone()))
                .children(others.map(|others| div().flex_none().text_color(rgb(p.muted)).child(others)));
            links.push(
                self.task_link(
                    TaskLink::Waiting {
                        task: asking.task,
                        in_front: state.thread() == Some(parent),
                    },
                    &asking.thread.thread,
                    state,
                    text,
                    p,
                    cx,
                )
                .flex_none()
                .pr(px(style::column_inset(width) - 4.))
                .bg(rgb(style::mix(
                    p.canvas,
                    p.warning(),
                    if p.is_dark() { 0.09 } else { 0.055 },
                )))
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(title.clone(), p)).into())
                .aria_label(label),
            );
        }
        links
    }

    pub(super) fn task_link(
        &self,
        link: TaskLink<'_>,
        thread: &str,
        state: &agent::AgentState,
        body: Div,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let hover = if matches!(link, TaskLink::Waiting { .. }) {
            style::mix(p.canvas, p.warning(), 0.16)
        } else {
            style::hover_fill(p)
        };
        let (id, scrolls) = match link {
            TaskLink::Task(task) => (format!("task:{}", task.id), true),
            TaskLink::Earlier(task) => (format!("task:{task}"), true),
            TaskLink::Result(task) => (format!("review-result:{}", task.id), true),
            TaskLink::Waiting { task, .. } => (format!("review-waiting:{task}"), false),
        };
        let jump = match link {
            TaskLink::Task(task) | TaskLink::Result(task) if task.ended.is_some() => task
                .child
                .as_ref()
                .filter(|c| c.turn > 1 || linked(task, state.threads()).is_none())
                .map(|c| c.turn),
            _ => None,
        };
        let in_front = match link {
            TaskLink::Task(task) | TaskLink::Result(task) => state.tasks().any(|given| given.id == task.id),
            TaskLink::Waiting { in_front, .. } => in_front,
            TaskLink::Earlier(_) => true,
        };
        let selected = state.thread() == Some(thread) && jump.is_none();
        let experiment = matches!(link, TaskLink::Task(task) if task.system_copy.is_some());
        let enabled = state.connected() && !state.is_busy() && !selected;
        let target = match jump {
            Some(turn) => ThreadAction::OpenAssignment {
                thread: thread.to_owned(),
                turn,
            },
            None => ThreadAction::Open(thread.to_owned()),
        };
        let saved = self.task_link_focus(&id, thread, state).filter(|_| enabled && in_front);
        let button = div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .relative()
            .w_full()
            .aria_disabled(!enabled)
            .when(selected, |row| row.aria_description("Shown beside the parent"))
            .when(enabled, |row| row.tab_index(0))
            .when_some(saved, InteractiveElement::track_focus)
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .flex()
            .items_center()
            .gap(px(6.))
            .pr(px(6.))
            .rounded(px(style::RADIUS_S))
            .when(experiment, |row| {
                row.pt(px(4.))
                    .pb(px(8.))
                    .rounded(px(style::RADIUS_M))
                    .bg(rgb(style::block_fill(p)))
            })
            .when(experiment && selected, |row| row.pl(px(8.)).pr(px(12.)))
            .when(experiment && enabled, |row| {
                row.aria_description("Open the assigned thread")
            })
            .when(selected, |row| {
                row.bg(rgb(style::mix(p.canvas, p.focus, 0.09))).child(
                    div()
                        .absolute()
                        .left(px(2.))
                        .top(px(4.))
                        .bottom(px(4.))
                        .w(px(3.))
                        .rounded_full()
                        .bg(rgb(p.focus)),
                )
            })
            .when(enabled, |row| row.cursor_pointer().hover(move |s| s.bg(rgb(hover))))
            .child(body.flex_1().min_w_0())
            .when(enabled && !matches!(link, TaskLink::Task(_)), |row| {
                row.child(div().flex_none().child(icon("chevron-right", p.muted, 14.)))
            })
            .child(self.control(id.clone(), scrolls))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default());
        let child = thread.to_owned();
        activate_with_source(
            button,
            move |this, keyboard, w, cx| {
                if enabled {
                    if keyboard && in_front {
                        this.remember_task_focus(&id, &child, w, cx);
                    }
                    this.action(target.clone(), w, cx);
                }
            },
            cx,
        )
    }

    pub(super) fn earlier_task_links(
        &self,
        controller: &AgentRenderSnapshot,
        before: u64,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let state = &controller.state;
        let mut links = Vec::new();
        let attachments = rows::Attachments::of(state.threads());
        for child in state.threads().iter().filter(|c| !c.archived) {
            let Some(parent) = &child.parent else { continue };
            if parent.independent
                || Some(parent.thread.as_str()) != state.thread()
                || parent.turn >= before
                || state.earlier_tasks().iter().any(|t| t.id == parent.task)
            {
                continue;
            }
            let branch = || {
                state.threads().iter().filter(|thread| {
                    !thread.archived && (thread.thread == child.thread || attachments.is_under(thread, &child.thread))
                })
            };
            let waiting = branch().any(|thread| thread.waiting);
            let working = branch().any(|thread| thread.working);
            let (status, colour) = if !state.connected() && (waiting || working) {
                ("Offline", p.muted)
            } else if waiting {
                ("Waiting for you", p.warning())
            } else if working {
                ("Working", p.focus)
            } else if child.unread && child.state == ThreadState::Failed {
                ("Failed", p.danger())
            } else if controller.draft_threads.contains(&child.thread) {
                ("Draft", p.muted)
            } else {
                continue;
            };
            let title = rows::row_title_or_untitled(&child.title);
            let note = format!("{status} · From turn {}", parent.turn);
            let label = format!("{title} · {note}");
            let body = div()
                .pl(px(12.))
                .py(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_size(p.interface.px(style::UI)).text_ellipsis().child(title))
                .child(
                    div()
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(colour))
                        .child(note),
                );
            links.push(
                self.task_link(TaskLink::Earlier(&parent.task), &child.thread, state, body, p, cx)
                    .rounded(px(style::RADIUS_M))
                    .aria_label(label),
            );
        }
        links
    }

    fn group_activity_button(
        &self,
        parent: &str,
        action: GroupAction,
        group: &str,
        label: &str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (name, tip) = match action {
            GroupAction::Pause => (
                "pause-group",
                "Hold new starts, requests and results. Running turns may finish.",
            ),
            GroupAction::Resume => (
                "resume-group",
                "Check access and let the group continue. Requests still need your answer.",
            ),
        };
        let intent = AgentIntent::GroupActivity {
            parent: parent.into(),
            group: group.into(),
            action,
        };
        let id = format!("{name}:{group}");
        let title = action.label();
        let button = controls::button_frame(
            SharedString::from(id.clone()).into(),
            title.into(),
            true,
            controls::button_colors(p, false),
            false,
            p,
        )
        .aria_label(format!("{title} {label}"))
        .aria_description(tip)
        .flex_none()
        .px(px(9.))
        .text_size(p.interface.px(style::SMALL))
        .hover(move |s| s.bg(rgb(style::hover_fill(p))))
        .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into())
        .child(self.control(id, true))
        .child(title);
        activate_once(
            button,
            move |this, w, cx| {
                this.dispatch_intent(intent.clone(), w, cx);
                this.focus_composer(w, cx);
            },
            cx,
        )
    }

    pub(super) fn inline_task_group(
        &self,
        rows: TaskRows<'_>,
        tasks: &[TaskSummary],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let TaskRows {
            controller,
            parent,
            palette: p,
            ..
        } = rows;
        let state = &controller.state;
        let first = &tasks[0];
        let name = first.group_purpose.as_deref().unwrap_or(&first.group);
        let label = first
            .group_purpose
            .as_ref()
            .map_or_else(|| first.group.clone(), |purpose| format!("{purpose} · {}", first.group));
        let status = TaskSummary::group_status(tasks);
        let paused = tasks.iter().any(TaskSummary::group_paused);
        let mut buttons = None;
        let mut heading = div()
            .w_full()
            .min_w_0()
            .px(px(6.))
            .py(px(4.))
            .flex()
            .when(paused, gpui::Styled::flex_wrap)
            .items_center()
            .gap(px(6.))
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(p.muted))
            .child(
                div()
                    .id(SharedString::from(format!("task-group:{}", first.group)))
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_ellipsis()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name.to_owned()),
                    )
                    .when(first.group_purpose.is_some(), |d| {
                        d.child(div().w_full().min_w_0().text_ellipsis().child(first.group.clone()))
                    })
                    .children(TaskSummary::report_choice(tasks).map(|text| {
                        div()
                            .id(SharedString::from(format!("task-group-report:{}", first.group)))
                            .role(Role::Label)
                            .aria_label(text)
                            .w_full()
                            .min_w_0()
                            .child(text)
                    }))
                    .tooltip({
                        let label = label.clone();
                        move |_, cx| cx.new(|_| style::Tip::new(label.clone(), p)).into()
                    }),
            )
            .children(status.map(|text| {
                div()
                    .id(SharedString::from(format!("task-group-status:{}", first.group)))
                    .debug_selector(|| "task-group-status".into())
                    .role(Role::Label)
                    .aria_label(text)
                    .flex_none()
                    .when(paused, |status| status.w_full().whitespace_normal())
                    .when(!paused, gpui::Styled::whitespace_nowrap)
                    .child(text)
            }));
        if state.connected()
            && state.configured()
            && !tasks.iter().any(|t| t.group_stopped)
            && tasks.iter().any(TaskSummary::can_stop_group)
            && let Some(thread) = parent.thread()
        {
            let stop = self
                .stop_button(
                    parent,
                    Some("Stop group"),
                    stop_group_help(tasks),
                    AgentIntent::StopGroup {
                        parent: thread.into(),
                        group: first.group.clone(),
                    },
                    p,
                    cx,
                )
                .aria_label(format!("Stop group {label}"));
            if let Some(action) = TaskSummary::group_action(tasks) {
                buttons = Some(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(self.group_activity_button(thread, action, &first.group, &label, p, cx))
                        .child(stop),
                );
            } else if paused {
                buttons = Some(div().flex().child(stop));
            } else {
                heading = heading.child(stop);
            }
        }
        let mut col = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(self.task_decision(rows, first, true))
            .child(heading)
            .children(buttons);
        if let Some(thread) = parent.thread().filter(|thread| Some(*thread) == state.thread())
            && first.alternative().is_some()
            && !state.in_side()
        {
            let action = crate::agent::controller::FolderAction::Compare {
                thread: thread.into(),
                group: first.group.clone(),
            };
            let chosen = tasks
                .iter()
                .filter(|task| task.alternative().is_some_and(|v| v.chosen.is_some()))
                .map(task_title)
                .collect::<Vec<_>>();
            let button = self
                .button(
                    SharedString::from(format!("compare-versions:{}", first.group)),
                    "Compare versions",
                    ThreadAction::WorkFolder(action),
                    state.connected(),
                    p,
                    cx,
                )
                .aria_label(format!("Compare versions for {label}"));
            col = col.child(div().flex().items_center().flex_wrap().gap(px(6.)).child(button).when(
                !chosen.is_empty(),
                |line| {
                    line.child(
                        div()
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(p.interface.px(style::SMALL))
                            .text_color(rgb(p.muted))
                            .child(format!("Saved choice · {}", chosen.join(", "))),
                    )
                },
            ));
        }
        if parent.thread() == state.thread()
            && !(first.alternative().is_some() && tasks.iter().any(|t| t.independent))
            && tasks.iter().any(|task| {
                task.copy
                    .as_deref()
                    .and_then(|copy| copy.made.as_ref())
                    .is_some_and(|copy| !copy.copy_removed)
            })
        {
            let target = crowbar_protocol::lever::ReviewCopies::Group {
                group: first.group.clone(),
            };
            let action = crate::agent::controller::FolderAction::Review(target);
            col = col.child(
                div().flex().child(
                    self.button(
                        SharedString::from(format!("review-group-copies:{}", first.group)),
                        "Review copies",
                        ThreadAction::WorkFolder(action),
                        state.connected(),
                        p,
                        cx,
                    )
                    .aria_label(format!("Review copies for {label}")),
                ),
            );
        }
        if tasks.iter().any(|t| t.recovery.is_some()) {
            return col
                .child(self.recovery_group(rows, tasks, window, cx))
                .children(discussion(parent, tasks, p));
        }
        for task in tasks {
            col = col
                .children(self.task_decision(rows, task, false))
                .child(self.inline_task_row(rows, task, window, cx));
        }
        let incomplete = tasks.len() > 1
            && !tasks.iter().any(|t| t.state.is_active())
            && tasks.iter().any(|t| {
                matches!(
                    t.state,
                    TaskState::Failed | TaskState::Refused | TaskState::Interrupted | TaskState::Stopped
                )
            });
        if incomplete {
            let available = tasks.iter().filter(|t| has_result(t)).count();
            let note = if available == 0 {
                "No results available".to_owned()
            } else {
                format!("{available} of {} results available", tasks.len())
            };
            let footer = div()
                .pl(px(6.))
                .py(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.muted))
                .child(icon("alert", p.warning(), 13.))
                .child(div().min_w_0().child(note));
            let mut finished = tasks.iter().filter(|t| has_result(t));
            if let Some(task) = finished.next()
                && let Some(child) = &task.child
                && finished.next().is_none()
                && state.connected()
                && state.thread() != Some(&child.thread)
            {
                let body = footer.child(
                    div()
                        .text_color(rgb(style::accent_ink(p)))
                        .font_weight(FontWeight::MEDIUM)
                        .child("Read partial result"),
                );
                col = col.child(
                    self.task_link(TaskLink::Result(task), &child.thread, state, body, p, cx)
                        .aria_label(format!("Read partial result · {}", task_title(task))),
                );
            } else {
                col = col.child(footer);
            }
        }
        col.children(discussion(parent, tasks, p))
    }

    fn recovery_group(
        &self,
        rows: TaskRows<'_>,
        tasks: &[TaskSummary],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let TaskRows {
            controller,
            parent,
            palette: p,
            ..
        } = rows;
        let state = &controller.state;
        let thread = parent.thread().unwrap_or_default();
        let stopped = tasks.iter().any(|t| t.group_stopped);
        let paused = tasks.iter().any(TaskSummary::group_paused);
        let first = &tasks[0];
        let checking = controller.recovering_group.as_ref() == Some(&first.group);
        let enabled = state.connected()
            && !state.is_busy()
            && parent.pending_move().is_none()
            && !controller.stopping.contains(thread)
            && controller.recovering_group.is_none();
        let repeat = controller.repeat_assignment.as_ref();
        let mut column = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .text_color(rgb(p.muted));
        let status = TaskSummary::group_recovery(tasks);
        for task in tasks {
            column = column
                .children(self.task_decision(rows, task, false))
                .child(self.inline_task_row(rows, task, window, cx));
            let Some(recovery) = task.recovery else { continue };
            if paused {
                continue;
            }
            let request = RecoveryAction::for_task(task)
                .and_then(|action| action.request(thread, tasks))
                .filter(|_| !stopped);
            if request.is_none()
                && let Some(state) = task
                    .own_recovery(status)
                    .filter(|state| !stopped || *state != RecoveryState::Suppressed)
            {
                let label = state.label();
                column = column.child(
                    div()
                        .id(SharedString::from(format!("task-report:{}", task.id)))
                        .role(Role::Label)
                        .aria_label(label.clone())
                        .pl(px(27.))
                        .pr(px(5.))
                        .child(label),
                );
            }
            if recovery.state == RecoveryState::Held && task.state == TaskState::Interrupted && task.child.is_some() {
                let reason = if task.independent {
                    "This child is independent."
                } else {
                    "This assignment can’t resume. Open the child to check its work."
                };
                column = column.child(div().pl(px(27.)).pr(px(5.)).child(reason));
            }
            let Some(request) = request else { continue };
            let unsure = recovery.state == RecoveryState::Uncertain;
            let confirming = repeat == Some(&request);
            let label = recovery.state.label();
            let title = task_title(task);
            let line = div()
                .w_full()
                .min_w_0()
                .pl(px(27.))
                .pr(px(5.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_color(rgb(if unsure { p.warning() } else { p.muted }))
                        .child(label),
                );
            if confirming {
                column = column.child(line).child(
                    div()
                        .ml(px(24.))
                        .mr(px(5.))
                        .p(px(10.))
                        .rounded(px(style::RADIUS_M))
                        .bg(rgb(style::block_fill(p)))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().text_color(rgb(p.text)).child(REPEAT_WARNING))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_end()
                                .gap(px(12.))
                                .child(self.evidence_action(ThreadAction::CancelRepeat, "Cancel".into(), true, p, cx))
                                .child(
                                    self.evidence_action(
                                        ThreadAction::RecoverTasks(request),
                                        "Send again".into(),
                                        enabled,
                                        p,
                                        cx,
                                    )
                                    .aria_description(REPEAT_WARNING),
                                ),
                        ),
                );
            } else {
                let (click, text) = if unsure {
                    (ThreadAction::AskRepeat(request), "Send again…")
                } else {
                    (ThreadAction::RecoverTasks(request), "Resume")
                };
                column = column.child(
                    line.child(
                        self.evidence_action(click, text.into(), enabled && repeat.is_none(), p, cx)
                            .aria_label(format!("{text} · {title}")),
                    ),
                );
            }
        }
        let states = || tasks.iter().filter_map(|t| t.recovery);
        let footer = div()
            .w_full()
            .min_w_0()
            .pl(px(6.))
            .pr(px(4.))
            .pt(px(4.))
            .flex()
            .flex_col()
            .gap(px(2.));
        let note = |text: &str| {
            div()
                .id(SharedString::from(format!("task-group-note:{}", first.group)))
                .role(Role::Label)
                .aria_label(text.to_owned())
                .child(text.to_owned())
        };
        if stopped {
            return column.child(footer.child("No report will be sent."));
        }
        if !states().any(|r| r.state.held()) {
            let said = status.filter(|_| TaskSummary::group_status(tasks).is_none());
            return column.children(said.map(|state| footer.child(note(&state.label()))));
        }
        if paused {
            let text = if tasks.iter().any(|task| task.pause.is_some_and(|p| p.inherited)) {
                "Resume the parent group to review saved results."
            } else {
                "Resume the group to review saved results."
            };
            return column.child(footer.child(note(text)));
        }
        if checking {
            return column.child(footer.child("Checking access and assignments…"));
        }
        if parent.pending_move().is_some() {
            return column.child(footer.child("Finish moving the parent before continuing these assignments."));
        }
        if !state.connected() {
            return column.child(footer.child("Offline. Reconnect to continue these assignments."));
        }
        let remaining = RecoveryAction::ResumeRemaining {};
        let count = tasks.iter().filter(|t| remaining.selects(t)).count();
        let report = RecoveryAction::ReturnResults {}.request(thread, tasks);
        let interrupted = tasks.iter().any(|t| t.state == TaskState::Interrupted);
        let queued = tasks.iter().any(TaskSummary::waits_to_start);
        let ends_queued = queued && report.is_some();
        let mut actions = div().flex().flex_wrap().items_center().gap(px(12.));
        if count > 1
            && let Some(request) = remaining.request(thread, tasks)
        {
            actions = actions.child(self.evidence_action(
                ThreadAction::RecoverTasks(request),
                format!("Resume {count} unsent"),
                enabled && repeat.is_none(),
                p,
                cx,
            ));
        }
        if let Some(request) = report {
            let label = if interrupted || queued {
                "Report and close group"
            } else {
                "Return saved results"
            };
            actions = actions.child(self.evidence_action(
                ThreadAction::RecoverTasks(request),
                label.into(),
                enabled && repeat.is_none(),
                p,
                cx,
            ));
        }
        let text = if let Some(reason) = TaskSummary::return_hold(tasks) {
            reason
        } else if states().any(|r| r.state == RecoveryState::Returning) {
            "The other results still return to the parent."
        } else if tasks.iter().any(|t| t.state.is_active() && !t.waits_to_start()) {
            "Report on hold while work continues."
        } else if queued && !ends_queued {
            "Report on hold until you write to this thread."
        } else if interrupted || queued {
            "You can return progress to the parent without repeating any work."
        } else {
            "The parent hasn’t received this report."
        };
        let text = if ends_queued {
            format!("{text} Closing the group ends tasks that haven’t started.")
        } else {
            text.to_owned()
        };
        column.child(footer.child(note(&text)).child(actions))
    }

    fn inline_task_row(
        &self,
        rows: TaskRows<'_>,
        task: &TaskSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let TaskRows {
            controller,
            parent,
            palette: p,
            now,
        } = rows;
        let parent = parent.thread().unwrap_or_default();
        let state = &controller.state;
        let mark = harness(task, state);
        let remote = task.fleet.as_deref().and_then(FleetTaskView::status);
        let model = if remote.is_some() {
            task.model.clone()
        } else {
            state.model_label_for(Some(&task.instance), &task.model)
        };
        let child = linked(task, state.threads());
        let activity = Activity::of(task, child, state.connected());
        let status = task_status(task, activity == Activity::Waiting, state.connected());
        let pause = task.pause_status().filter(|_| state.connected());
        let elapsed = agent::format_elapsed(task.ended.unwrap_or(now).saturating_sub(task.started));
        let has_draft = !task.independent && child.is_some_and(|c| controller.draft_threads.contains(&c.thread));
        let stale = controller
            .task_evidence
            .as_ref()
            .is_some_and(|e| e.task == task.id && evidence::stale(e));
        let title = task_title(task);
        let paired_note = paired_task_note(task);
        let warning = task.dispatch_warning().map(|text| {
            if task.child.is_none() && remote.is_none() {
                format!("Child unavailable. {text}")
            } else {
                text.to_owned()
            }
        });
        let preview = task_preview(task, child, state.connected());
        let reason = task_error(task).filter(|_| {
            warning.is_some()
                || matches!(
                    activity,
                    Activity::Failed | Activity::Refused | Activity::NotStarted | Activity::Interrupted
                )
        });
        let retry = retry_line(task, child, state.connected());
        let delegates = delegates_line(task, activity);
        let preview = preview.filter(|text| reason.as_ref() != Some(text));
        let right_text = match activity {
            _ if pause.is_some() => String::new(),
            Activity::Waiting if remote.is_some() => String::new(),
            _ if remote.is_some() && !matches!(activity, Activity::Independent | Activity::Waiting) => {
                status.to_owned()
            }
            Activity::Queued => String::new(),
            Activity::Waiting if task.ended.is_some() => String::new(),
            Activity::Independent => format!("Independent · {elapsed}"),
            Activity::Retrying => "Trying again".into(),
            Activity::Working | Activity::Waiting => {
                if task.ended.is_some() {
                    "Working".into()
                } else {
                    elapsed
                }
            }
            Activity::Done if task.recovery.is_some() => "Answer saved".into(),
            Activity::Done if stale || has_draft => "Done".into(),
            Activity::Done => task
                .ended
                .and_then(|ended| agent::format_finished_time(ended, now, crowbar_ui::time_format::current(cx)))
                .unwrap_or_else(|| "Done".into()),
            Activity::Failed if task.state == TaskState::Done => "Follow-up failed".into(),
            _ => status.to_owned(),
        };
        let right_color = match activity {
            Activity::Failed | Activity::Refused | Activity::NotStarted | Activity::Interrupted => p.danger(),
            _ => p.muted,
        };
        let is_active = matches!(
            activity,
            Activity::Working | Activity::Retrying | Activity::Waiting | Activity::Independent
        );
        let turn = task.child.as_ref().map(|link| format!("Assigned turn {}", link.turn));
        let mut details = turn.as_ref().map_or_else(
            || format!("{} · {model}", mark.name),
            |turn| format!("{} · {model} · {turn}", mark.name),
        );
        if let Some(effort) = &task.effort {
            let _ = write!(details, " · {effort}");
        }
        if let Some(role) = &task.role {
            let _ = write!(details, "\n{}", role.description());
        }
        if let Some(fleet) = task.fleet.as_deref() {
            let _ = write!(details, "\n{}", fleet.details());
        }
        let retried = task.retry_status().filter(|_| {
            pause.is_none()
                && activity != Activity::Offline
                && task.dispatch_warning().is_none()
                && (task.retry_reason().is_some() || !task.waits_to_retry())
        });
        if let Some(status) = &retried {
            let _ = write!(details, "\n{status}");
        }
        let given = task.state != TaskState::Refused && (!task.unstarted() || task.waits_to_start());
        let edits = !task.access.limited() && mode_can_write(&task.mode);
        let place = WorksIn::of_task(controller, task, parent).filter(|_| given && remote.is_none());
        let receipt = task.system_copy.as_deref().map(TaskSystemCopy::receipt);
        let lost_child = task.child.is_none() && task.system_copy.as_ref().is_some_and(|copy| copy.ended);
        let access = (given && !lost_child).then(|| {
            let note = access_note(task.access, &task.mode, task.independent, state.mode_of(parent));
            match place.filter(|_| !edits) {
                Some(WorksIn::SystemCopy(copy)) if copy.ended => {
                    format!("{note} {}", crowbar_protocol::lever::TaskSystemCopy::FOLLOW_UP)
                }
                Some(place @ WorksIn::SystemCopy(..)) => place.reads().into(),
                Some(place) => format!("{note} {}", place.reads()),
                None => note,
            }
        });
        let place = place.filter(|_| edits || task.system_copy.is_some());
        if let Some(access) = &access {
            let _ = write!(details, "\n{access}");
        }
        let place_details = place.map(|place| place.details(controller.project.browse_home.as_deref()));
        if let Some(place) = &place_details {
            let _ = write!(details, "\n{place}");
        }
        let why = task.why.clone().filter(|_| given);
        let files = FileNote::all(task);
        let only_in_its_copy = task.only_in_its_copy();
        let aria_status = match activity {
            _ if pause.is_some() => status,
            Activity::Waiting => "Waiting for you",
            Activity::Retrying => "Trying again",
            Activity::Working if task.state == TaskState::Done => "Working",
            Activity::Failed if task.state == TaskState::Done => "Follow-up failed",
            _ => status,
        };
        let mut label = format!("{title} · {aria_status}");
        if let Some(role) = &task.role {
            let _ = write!(label, " · {}", role.description());
        }
        if let Some(fleet) = task.fleet.as_deref() {
            let _ = write!(label, " · {}", fleet.details());
        }
        if let Some(note) = &paired_note {
            let _ = write!(label, " · {note}");
        }
        if let Some(delegates) = &delegates {
            let _ = write!(label, " · {delegates}");
        }
        for note in &files {
            let _ = write!(label, " · {}", note.text);
        }
        if let Some(note) = only_in_its_copy {
            let _ = write!(label, " · {note}");
        }
        if let Some(warning) = &warning {
            let _ = write!(label, " · {warning}");
        }
        if let Some(reason) = &reason {
            let _ = write!(label, " · {reason}");
        }
        if let Some(retry) = retry.as_ref().or(retried.as_ref()) {
            let _ = write!(label, " · {retry}");
        }
        if let Some(ref excerpt) = preview {
            let _ = write!(label, " · {excerpt}");
        }
        if !right_text.is_empty() && right_text != aria_status {
            let _ = write!(label, " · {right_text}");
        }
        let _ = write!(label, " · {} · {model}", mark.name);
        if let Some(effort) = &task.effort {
            let _ = write!(label, " · {effort}");
        }
        if let Some(access) = &access {
            let _ = write!(label, " · {access}");
        }
        if let Some(place) = place {
            let _ = write!(label, " · {}", place.label());
            if let WorksIn::OwnCopy { why: Some(why), .. } = place {
                let _ = write!(label, " · {why}");
            }
        }
        let owner_title = child
            .filter(|thread| {
                task.system_copy.as_ref().and_then(|copy| copy.owner.as_deref()) == Some(thread.thread.as_str())
            })
            .map(|thread| thread_list::one_line(&thread.title))
            .filter(|title| !title.is_empty());
        if let Some(copy) = &task.system_copy {
            let _ = write!(label, " · {}", copy.details().join("\n"));
            if let Some(title) = &owner_title {
                let _ = write!(label, "\nOwner thread · {title}");
            }
        }
        if let Some(why) = &why {
            let _ = write!(label, " · {why}");
        }
        if has_draft {
            label.push_str(" · Draft");
        }
        if stale {
            label.push_str(" · May be stale");
        }

        let access = access.map(|tip| {
            let (glyph, words, selector) = if task.system_copy.as_ref().is_some_and(|copy| !copy.ended) {
                ("shield", "Root in copy", "task-copy-root")
            } else if edits {
                ("pencil", "Can edit", "task-can-edit")
            } else {
                ("eye", "Read only", "task-read-only")
            };
            let id = format!("task-access:{}", task.id);
            RowMark {
                id,
                selector,
                glyph,
                words,
                tip,
            }
        });
        let place_mark = place.zip(place_details).map(|(place, tip)| RowMark {
            id: format!("task-place:{}", task.id),
            selector: "task-place",
            glyph: place.glyph(),
            words: place.label(),
            tip,
        });
        let never_clipped = activity != Activity::Waiting;
        let system = task.system_copy.is_some();
        let show_open = state.connected()
            && !state.is_busy()
            && task
                .child
                .as_ref()
                .is_some_and(|link| state.thread() != Some(link.thread.as_str()));
        let (whole_place, place_mark) = if never_clipped && !system {
            (place_mark, None)
        } else {
            (None, place_mark)
        };
        let marks: Vec<_> = place_mark.into_iter().chain(access).collect();
        let may_wrap = system || whole_place.is_some() || remote.is_some() || activity == Activity::Waiting;
        let independent = activity == Activity::Independent && !may_wrap;
        let gap = px(if independent { 4. } else { 8. });
        let title_width = p.grow(if independent { 30. } else { 32. });
        let keeps_a_mark = never_clipped && !may_wrap;

        let (inline, progress) = if remote.is_some()
            || warning.is_some()
            || activity == Activity::Queued
            || reason.is_some()
            || task.recovery.is_some()
                && matches!(activity, Activity::Working | Activity::Interrupted | Activity::Waiting)
        {
            (None, preview)
        } else {
            (preview, None)
        };
        let work = div()
            .flex_1()
            .min_w_0()
            .when(may_wrap, |work| {
                work.flex_basis(p.grow(if system { 114. } else { 160. }))
            })
            .when(independent, |work| work.min_w(title_width + gap + px(11.)))
            .flex()
            .items_center()
            .gap(gap)
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w(title_width)
                    .debug_selector(|| "task-title".into())
                    .max_w(p.grow(240.))
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_size(p.interface.px(style::UI))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.text))
                    .child(if paired_note.is_some() { purpose(task) } else { title }),
            )
            .when(activity == Activity::Waiting, |row| {
                row.child(
                    div()
                        .id(SharedString::from(format!("task-waiting:{}", task.id)))
                        .role(Role::Label)
                        .aria_label("Waiting for you")
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(style::mix(
                            p.canvas,
                            p.warning(),
                            if p.is_dark() { 0.18 } else { 0.12 },
                        )))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(p.interface.px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.warning()))
                        .child(icon("clock", p.warning(), 11.))
                        .child("Waiting for you"),
                )
            })
            .children(whole_place.map(|mark| {
                div()
                    .flex_none()
                    .h(p.interface.line(18.))
                    .flex()
                    .gap(px(8.))
                    .text_color(rgb(p.muted))
                    .child(mark.icon(p))
                    .child(mark.words(p))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(p.interface.line(18.))
                    .overflow_hidden()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(8.))
                    .debug_selector(|| "task-beside-title".into())
                    .text_color(rgb(p.muted))
                    .when(!system && !marks.is_empty(), |rest| {
                        rest.when(keeps_a_mark, |rest| rest.min_w(px(11.)))
                            .child(div().flex_none().h_full().mr(px(-8.)))
                    })
                    .children(
                        marks
                            .iter()
                            .filter(|_| !system)
                            .flat_map(|mark| [mark.icon(p).into_any_element(), mark.words(p).into_any_element()]),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .children(inline),
                    ),
            );
        let status = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(has_draft, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_size(p.interface.px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(evidence::link_ink(p)))
                        .child("Draft"),
                )
            })
            .when(stale, |row| row.child(evidence::stale_note(p)))
            .when(activity == Activity::Queued, |row| {
                row.child(div().debug_selector(|| "task-queued".into()).child(activity.symbol(p)))
            })
            .when(!right_text.is_empty() || is_active, |row| {
                row.child(
                    div()
                        .id(SharedString::from(format!("task-status:{}", task.id)))
                        .debug_selector(|| "task-status".into())
                        .when(!right_text.is_empty(), |status| {
                            status.role(Role::Label).aria_label(right_text.clone())
                        })
                        .flex_none()
                        .flex()
                        .items_center()
                        .when(!right_text.is_empty() && is_active, |status| {
                            status.gap(px(CLOCK_DOT_GAP))
                        })
                        .when(is_active, |status| status.font(tabular_font(p.interface)))
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(right_color))
                        .when(!right_text.is_empty(), |status| status.child(right_text))
                        .when(is_active, |right| right.child(style::state_dot(activity.colour(p)))),
                )
            });
        let body = div()
            .w_full()
            .flex()
            .items_center()
            .when(may_wrap || independent, gpui::Styled::items_start)
            .pl(px(if system { 8. } else { 4. }))
            .py(px(4.))
            .gap(px(8.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .child(
                div()
                    .id(SharedString::from(format!("review-harness:{}", task.id)))
                    .debug_selector(|| "task-harness".into())
                    .flex_none()
                    .when(may_wrap || independent, |mark| mark.h(p.interface.line(18.)))
                    .flex()
                    .items_center()
                    .child(thread_list::harness_icon(&mark, 14., p.canvas, p))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(details.clone(), p)).into()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(gap)
                    .child(work)
                    .child(status),
            );
        let body = if [&paired_note, &warning, &delegates, &why, &reason, &retry, &progress]
            .iter()
            .any(|line| line.is_some())
            || system
            || pause.is_some()
            || !files.is_empty()
            || only_in_its_copy.is_some()
        {
            div().w_full().min_w_0().flex().flex_col().child(body).child(
                div()
                    .pl(px(if system { 8. } else { 26. }))
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(if system { 17. } else { 18. }))
                    .text_color(rgb(p.muted))
                    .when(system, |row| {
                        row.child(
                            div()
                                .w_full()
                                .flex()
                                .flex_wrap()
                                .gap_x(px(12.))
                                .children(marks.iter().map(|mark| {
                                    div()
                                        .flex_none()
                                        .h(p.interface.line(18.))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(mark.icon(p))
                                        .child(mark.words(p))
                                }))
                                .when(show_open, |marks| marks.child(experiment::open_hint(p))),
                        )
                    })
                    .children(pause.map(|text| {
                        div()
                            .debug_selector(|| "task-pause".into())
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .child(text)
                    }))
                    .children(paired_note)
                    .children(warning.map(|text| div().text_color(rgb(p.warning())).child(text)))
                    .children(delegates.map(|text| div().debug_selector(|| "task-delegates".into()).child(text)))
                    .children(why)
                    .children(
                        task.system_copy
                            .as_deref()
                            .zip(receipt.as_ref())
                            .map(|(copy, receipt)| experiment::details(copy, receipt, owner_title, p)),
                    )
                    .children(FileNote::rows(&files, &task.id, p))
                    .children(
                        only_in_its_copy
                            .map(|text| div().debug_selector(|| "task-only-in-its-copy".into()).child(text)),
                    )
                    .children(reason)
                    .children(retry)
                    .children(progress.map(|text| {
                        div()
                            .when(activity == Activity::Queued, |line| {
                                line.debug_selector(|| "task-waits-for".into())
                            })
                            .child(text)
                    })),
            )
        } else {
            body
        };
        let row = if let Some(link) = &task.child {
            let row = self
                .task_link(TaskLink::Task(task), &link.thread, state, body, p, cx)
                .aria_label(label);
            match self.task_workspace(rows, task, window, cx) {
                Some(actions) => div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(row)
                    .child(actions)
                    .into_any_element(),
                None => row.into_any_element(),
            }
        } else {
            let row = body
                .when(system, |row| {
                    row.pt(px(4.))
                        .pb(px(8.))
                        .rounded(px(style::RADIUS_M))
                        .bg(rgb(style::block_fill(p)))
                })
                .pr(px(6.))
                .border_1()
                .border_color(transparent_black())
                .id(SharedString::from(if remote.is_some() {
                    format!("paired-task:{}", task.id)
                } else {
                    format!("unavailable-task:{}", task.id)
                }))
                .role(Role::Label)
                .aria_label(label);
            if task.waits_to_start()
                && !task.group_stopped
                && state.connected()
                && state.configured()
                && !parent.is_empty()
            {
                let stop = self
                    .stop_button(
                        state,
                        Some("Stop"),
                        "Stop this task before it starts. Tasks that need its result won’t start.",
                        AgentIntent::WithdrawTask {
                            parent: parent.into(),
                            task: task.id.clone(),
                        },
                        p,
                        cx,
                    )
                    .aria_label(format!("Stop “{}” before it starts", task_title(task)));
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(4.))
                    .child(div().min_w_0().flex_1().child(row))
                    .child(stop)
                    .into_any_element()
            } else {
                row.into_any_element()
            }
        };
        if let Some(receipt) = receipt.filter(|receipt| !receipt.commands.is_empty()) {
            return div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(row)
                .child(self.recovery_commands(&task.id, &receipt.commands, p, window, cx))
                .into_any_element();
        }
        row
    }
}
