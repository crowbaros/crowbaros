// SPDX-License-Identifier: MIT
use super::*;
use crowbar_protocol::lever::{
    PROMOTION_EXPLANATION, SideContext, TaskKind, TaskState, TaskSummary, ThreadState, ThreadSummary,
};
use std::fmt::Write as _;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Activity {
    Independent,
    Waiting,
    Working,
    Offline,
    Failed,
    Stopped,
    Refused,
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
        if active && task.independent {
            return Self::Independent;
        }
        if child.is_some_and(|c| c.waiting) {
            return Self::Waiting;
        }
        if active {
            return Self::Working;
        }
        if child.is_some_and(|c| c.state == ThreadState::Failed && c.unread) {
            return Self::Failed;
        }
        match task.state {
            TaskState::Refused => Self::Refused,
            _ if task.child.is_none() => Self::Unavailable,
            TaskState::Done => Self::Done,
            TaskState::Stopped => Self::Stopped,
            TaskState::Interrupted => Self::Interrupted,
            _ => Self::Failed,
        }
    }

    fn attention(self) -> bool {
        !matches!(
            self,
            Self::Done | Self::Working | Self::Offline | Self::Stopped | Self::Independent
        )
    }

    fn symbol(self, p: Palette) -> Div {
        let color = self.colour(p);
        let area = div()
            .flex_none()
            .w(px(12.))
            .h(px(16.))
            .flex()
            .items_center()
            .justify_center();
        match self {
            Self::Waiting => area.child(icon("clock", color, 13.)),
            Self::Working | Self::Independent => area.child(style::state_dot(color)),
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
            Self::Offline | Self::Stopped | Self::Unavailable | Self::Independent => p.muted,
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
    task.state == TaskState::Done && task.child.is_some()
}

fn duration(elapsed: String, p: Palette) -> Div {
    div()
        .flex_none()
        .text_size(px(style::SMALL))
        .line_height(px(18.))
        .text_color(rgb(p.muted))
        .child(elapsed)
}

pub(super) struct ReviewGroup {
    pub(super) purpose: String,
    pub(super) progress: String,
    pub(super) elapsed: String,
    pub(super) attention: bool,
    pub(super) incomplete: Option<String>,
    pub(super) open: bool,
    accents: Vec<(std::ops::Range<usize>, Activity)>,
}

impl ReviewGroup {
    pub(super) fn new(
        tasks: &[TaskSummary],
        threads: &[ThreadSummary],
        online: bool,
        choice: Option<bool>,
        now: i64,
    ) -> Self {
        let first = &tasks[0];
        let purpose = first.group_purpose.clone().unwrap_or_else(|| {
            if tasks.len() == 1 {
                first
                    .purpose
                    .clone()
                    .unwrap_or_else(|| format!("{} for turn {}", first.kind.label(), first.turn))
            } else {
                format!("Reviews for turn {}", first.turn)
            }
        });
        let states: Vec<_> = tasks
            .iter()
            .map(|t| Activity::of(t, linked(t, threads), online))
            .collect();
        let began = tasks.iter().map(|task| task.started).min().unwrap_or(now);
        let last = tasks.iter().map(|task| task.ended.unwrap_or(now)).max().unwrap_or(now);
        let elapsed = agent::format_elapsed(last.saturating_sub(began));
        let attention = states.iter().any(|s| s.attention())
            || tasks
                .iter()
                .any(|t| !t.state.is_active() && !matches!(t.state, TaskState::Done | TaskState::Stopped));
        let open = attention || choice.unwrap_or_else(|| states.iter().any(|s| *s != Activity::Done));
        let mut accents = Vec::new();
        let mut progress = String::new();
        for (state, word) in [
            (Activity::Waiting, "waiting for you"),
            (Activity::Working, "working"),
            (Activity::Independent, "independent"),
            (Activity::Offline, "offline"),
            (Activity::Failed, "failed"),
            (Activity::Refused, "refused"),
            (Activity::Interrupted, "interrupted"),
            (Activity::Stopped, "stopped"),
            (Activity::Unavailable, "unavailable"),
            (Activity::Done, "done"),
        ] {
            let count = states.iter().filter(|s| **s == state).count();
            if count > 0 {
                if !progress.is_empty() {
                    progress.push_str(" · ");
                }
                let start = progress.len();
                let _ = write!(progress, "{count} {word}");
                if state.attention() || !open || count == states.len() && state == Activity::Done {
                    accents.push((start..progress.len(), state));
                }
            }
        }
        if online
            && first.kind == TaskKind::Research
            && !first.independent
            && first.state.is_active()
            && let Some(parent) = linked(first, threads).and_then(|child| child.parent.as_deref())
            && parent.task == first.id
            && let Some(activity) = &parent.activity
        {
            progress.push_str(" · ");
            progress.push_str(activity.label());
        }
        let incomplete = (tasks.len() > 1
            && first.kind.is_review()
            && !tasks.iter().any(|t| t.state.is_active())
            && tasks.iter().any(|t| {
                matches!(
                    t.state,
                    TaskState::Failed | TaskState::Refused | TaskState::Interrupted | TaskState::Stopped
                )
            }))
        .then(|| {
            let available = tasks.iter().filter(|t| has_result(t)).count();
            if available == 0 {
                "No results available".to_owned()
            } else {
                format!("{available} of {} results available", tasks.len())
            }
        });
        Self {
            incomplete,
            purpose,
            progress,
            elapsed,
            attention,
            open,
            accents,
        }
    }
}

pub(super) fn task_status(task: &TaskSummary, waiting: bool, online: bool) -> &'static str {
    match task.state {
        TaskState::Refused => "Refused",
        _ if task.child.is_none() => "Child unavailable",
        TaskState::Starting | TaskState::Working if !online => "Offline",
        TaskState::Starting | TaskState::Working if waiting => "Waiting for you",
        TaskState::Starting => "Starting",
        TaskState::Working => "Working",
        TaskState::Done => "Done",
        TaskState::Failed => "Failed",
        TaskState::Interrupted => "Interrupted",
        TaskState::Stopped => "Stopped",
        TaskState::Other(_) => "Unknown",
    }
}

pub(super) enum ReviewLink<'a> {
    Task(&'a TaskSummary),
    Waiting(&'a str),
    Earlier(&'a str),
    Result(&'a TaskSummary),
}

impl AgentSurface {
    pub(super) fn related_identity(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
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
        let promote = state
            .thread()
            .filter(|_| state.task_parent().is_some_and(|parent| !parent.independent) && !controller.confirm_promotion);
        let stop = state.can_stop() && !state.in_side();
        let compact = column < 420.;
        let metadata = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(if compact { 4. } else { 7. }))
            .text_size(px(style::SMALL))
            .text_color(rgb(p.muted))
            .child(thread_list::harness_icon(&mark, 15., p.canvas, p))
            .child(
                div()
                    .id("review-model")
                    .role(Role::Label)
                    .aria_label(full.clone())
                    .flex_shrink(1.)
                    .min_w_0()
                    .text_ellipsis()
                    .child(identity)
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(full.clone(), p)).into()),
            )
            .when_some(
                if state.side_draft().is_some() || state.side().is_some_and(|s| s.context == SideContext::Checking) {
                    Some("Read-only required".into())
                } else if state.side().is_some() {
                    Some("Read-only".into())
                } else {
                    state.shown_mode().map(|mode| agent::mode_name(&mode, state.modes()))
                },
                |line, name| {
                    line.child(
                        div()
                            .id("review-access")
                            .role(Role::Label)
                            .aria_label(name.clone())
                            .aria_description("Access to this folder")
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .when(!compact, |d| d.px(px(4.)))
                            .h(px(22.))
                            .child(icon("shield", p.muted, 13.))
                            .child(name)
                            .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Access to this folder", p)).into()),
                    )
                },
            );
        div()
            .flex_none()
            .w(px(column))
            .mx_auto()
            .px(px(style::GUTTER))
            .pt(px(10.))
            .flex()
            .justify_between()
            .items_center()
            .gap(px(8.))
            .child(metadata)
            .children(self.change_view_button(controller, p, cx))
            .when(stop || promote.is_some(), |row| {
                row.child(
                    div()
                        .flex_none()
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
    }

    pub(super) fn review_ownership(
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
            .text_size(px(style::SMALL))
            .line_height(px(18.))
            .text_color(rgb(p.muted));
        if source.independent {
            let mut row = row.child("Independent");
            if state.visible_parent().is_none() {
                row = row.child("· Source unavailable");
            } else if !controller.review_details {
                row = row.child(self.evidence_action(
                    ThreadAction::ReviewSource {
                        child: thread.into(),
                        target: agent::ReviewTarget::Parent,
                    },
                    format!("Open source · turn {}", source.turn),
                    enabled,
                    p,
                    cx,
                ));
            }
            return Some(row);
        }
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
                    .text_size(px(style::UI))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .child("Make this thread independent?"),
            )
            .child(
                div()
                    .id("promotion-explanation")
                    .role(Role::Label)
                    .aria_label(PROMOTION_EXPLANATION)
                    .text_color(rgb(p.text))
                    .child(PROMOTION_EXPLANATION),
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
                        .aria_description(PROMOTION_EXPLANATION),
                    ),
            );
        Some(row.child(panel))
    }

    pub(super) fn waiting_reviews(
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
        for child in state.threads().iter().filter(|c| c.waiting && !c.archived) {
            let Some(link) = &child.parent else { continue };
            if link.independent || Some(link.thread.as_str()) != parent || Some(child.thread.as_str()) == state.thread()
            {
                continue;
            }
            let title = rows::row_title_or_untitled(&child.title);
            let label = format!("Waiting for you · {title}");
            let text = div()
                .pl(px(style::column_inset(width) - 1.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(style::SMALL))
                .line_height(px(18.))
                .child(Activity::Waiting.symbol(p))
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.warning()))
                        .child("Waiting for you"),
                )
                .child(div().min_w_0().text_ellipsis().child(title.clone()));
            links.push(
                self.task_link(ReviewLink::Waiting(&link.task), &child.thread, state, text, p, cx)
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
        link: ReviewLink<'_>,
        thread: &str,
        state: &agent::AgentState,
        body: Div,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let hover = if matches!(link, ReviewLink::Waiting(_)) {
            style::mix(p.canvas, p.warning(), 0.16)
        } else {
            style::hover_fill(p)
        };
        let (id, scrolls) = match link {
            ReviewLink::Task(task) => (format!("task:{}", task.id), true),
            ReviewLink::Earlier(task) => (format!("task:{task}"), true),
            ReviewLink::Result(task) => (format!("review-result:{}", task.id), true),
            ReviewLink::Waiting(task) => (format!("review-waiting:{task}"), false),
        };
        let jump = match link {
            ReviewLink::Task(task) | ReviewLink::Result(task) if task.ended.is_some() => task
                .child
                .as_ref()
                .filter(|c| c.turn > 1 || linked(task, state.threads()).is_none())
                .map(|c| c.turn),
            _ => None,
        };
        let selected = state.thread() == Some(thread) && jump.is_none();
        let enabled = state.connected() && !state.is_busy() && !selected;
        let target = match jump {
            Some(turn) => ThreadAction::OpenAssignment {
                thread: thread.to_owned(),
                turn,
            },
            None => ThreadAction::Open(thread.to_owned()),
        };
        let click = target.clone();
        div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .relative()
            .w_full()
            .aria_disabled(!enabled)
            .when(selected, |row| row.aria_description("Shown beside the parent"))
            .when(enabled, |row| row.tab_index(0))
            .border_1()
            .border_color(transparent_black())
            .focus(move |s| s.border_color(rgb(p.focus)))
            .flex()
            .items_center()
            .gap(px(8.))
            .pr(px(12.))
            .when(selected, |row| {
                row.bg(rgb(style::mix(p.canvas, p.focus, 0.09))).child(
                    div()
                        .absolute()
                        .left(px(3.))
                        .top(px(6.))
                        .bottom(px(6.))
                        .w(px(3.))
                        .rounded_full()
                        .bg(rgb(p.focus)),
                )
            })
            .when(enabled, |row| row.cursor_pointer().hover(move |s| s.bg(rgb(hover))))
            .child(body.flex_1().min_w_0())
            .when(enabled, |row| {
                row.child(
                    div()
                        .flex_none()
                        .when(matches!(link, ReviewLink::Task(_)), |arrow| {
                            arrow.self_start().pt(px(10.))
                        })
                        .child(icon("chevron-right", p.muted, 14.)),
                )
            })
            .when(selected, |row| row.child(div().flex_none().w(px(14.))))
            .child(self.control(id, scrolls))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(cx.listener(move |this, _, w, cx| {
                if enabled {
                    this.action(click.clone(), w, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if enabled {
                    this.action(target.clone(), w, cx);
                }
            }))
    }

    pub(super) fn earlier_review_links(
        &self,
        controller: &AgentRenderSnapshot,
        before: u64,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let state = &controller.state;
        let mut links = Vec::new();
        for child in state.threads().iter().filter(|c| !c.archived) {
            let Some(parent) = &child.parent else { continue };
            if parent.independent
                || Some(parent.thread.as_str()) != state.thread()
                || parent.turn >= before
                || state.earlier_tasks().iter().any(|t| t.id == parent.task)
            {
                continue;
            }
            let (status, colour) = if !state.connected() && (child.waiting || child.working) {
                ("Offline", p.muted)
            } else if child.waiting {
                ("Waiting for you", p.warning())
            } else if child.working {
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
                .child(div().text_size(px(style::UI)).text_ellipsis().child(title))
                .child(div().text_size(px(style::SMALL)).text_color(rgb(colour)).child(note));
            links.push(
                self.task_link(ReviewLink::Earlier(&parent.task), &child.thread, state, body, p, cx)
                    .rounded(px(style::RADIUS_M))
                    .aria_label(label),
            );
        }
        links
    }

    pub(super) fn review_group(
        &self,
        controller: &AgentRenderSnapshot,
        tasks: &[TaskSummary],
        p: Palette,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let id = &tasks[0].group;
        let choice = controller.review_groups.get(id).copied().or_else(|| {
            (state.task_parent().is_some_and(|link| link.group == *id)
                || tasks.iter().any(|task| {
                    !task.independent
                        && linked(task, state.threads()).is_some_and(|c| controller.draft_threads.contains(&c.thread))
                }))
            .then_some(true)
        });
        let summary = ReviewGroup::new(tasks, state.threads(), state.connected(), choice, now);
        let accents = summary
            .accents
            .into_iter()
            .map(|(range, state)| (range, HighlightStyle::color(rgb(state.colour(p)).into())));
        let mut group = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(rgb(style::block_fill(p)))
            .rounded(px(style::RADIUS_M))
            .overflow_hidden();
        let action = ThreadAction::ReviewGroup {
            group: id.clone(),
            open: !summary.open,
        };
        let control = controls::control_id(&action);
        let title = format!("{} · {} · {}", summary.purpose, summary.progress, summary.elapsed);
        let header = div()
            .relative()
            .w_full()
            .px(px(11.))
            .py(px(9.))
            .bg(rgb(style::block_fill(p)))
            .rounded_t(px(style::RADIUS_M))
            .when(!summary.open, |head| head.rounded_b(px(style::RADIUS_M)))
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(style::BODY))
                            .line_height(px(19.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child(summary.purpose),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px(10.))
                            .text_size(px(style::SMALL))
                            .line_height(px(16.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(p.muted))
                            .child(
                                div()
                                    .min_w_0()
                                    .child(StyledText::new(summary.progress).with_highlights(accents)),
                            )
                            .when(!summary.attention, |line| {
                                line.child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_color(rgb(evidence::link_ink(p)))
                                        .child(disclosure_icon(summary.open, evidence::link_ink(p)))
                                        .child(if summary.open { "Hide details" } else { "Show details" }),
                                )
                            }),
                    ),
            )
            .child(duration(summary.elapsed, p).self_start())
            .when(summary.open, |head| head.child(div().flex_none().w(px(14.))));
        group = if summary.attention {
            group.child(header)
        } else {
            let click = action.clone();
            group.child(
                header
                    .id(SharedString::from(control.clone()))
                    .role(Role::Button)
                    .aria_label(title)
                    .aria_expanded(summary.open)
                    .tab_index(0)
                    .cursor_pointer()
                    .focus(move |s| s.border_color(rgb(p.focus)))
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    .child(self.thread_control(control))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        this.action(action.clone(), w, cx);
                    })),
            )
        };
        if summary.open {
            for (index, task) in tasks.iter().enumerate() {
                group = group.child(self.task_row(
                    controller,
                    task,
                    index + 1 == tasks.len() && summary.incomplete.is_none(),
                    p,
                    now,
                    cx,
                ));
            }
            if let Some(note) = summary.incomplete {
                let footer = div()
                    .pl(px(12.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon("alert", p.warning(), 14.))
                    .child(div().flex_1().min_w_0().child(note));
                let mut finished = tasks.iter().filter(|t| has_result(t));
                let fill = style::mix(style::block_fill(p), p.text, 0.035);
                group = if let Some(task) = finished.next()
                    && let Some(child) = &task.child
                    && finished.next().is_none()
                    && state.connected()
                    && state.thread() != Some(&child.thread)
                {
                    let body = footer.child(
                        div()
                            .text_color(rgb(style::accent_ink(p)))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Read partial result"),
                    );
                    group.child(
                        self.task_link(ReviewLink::Result(task), &child.thread, state, body, p, cx)
                            .rounded_b(px(style::RADIUS_M))
                            .bg(rgb(fill))
                            .aria_label(format!(
                                "Read partial result · {}",
                                task.purpose.as_deref().unwrap_or("Completed review")
                            )),
                    )
                } else {
                    group.child(footer.pr(px(12.)).bg(rgb(fill)).rounded_b(px(style::RADIUS_M)))
                };
            }
        }
        group
    }

    fn task_row(
        &self,
        controller: &AgentRenderSnapshot,
        task: &TaskSummary,
        last: bool,
        p: Palette,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &controller.state;
        let mark = harness(task, state);
        let model = state.model_label_for(Some(&task.instance), &task.model);
        let mut identity = model.clone();
        if let Some(effort) = &task.effort {
            identity.push_str(" · ");
            identity.push_str(&state.effort_label(Some(&task.model), effort));
        }
        let child = linked(task, state.threads());
        if let Some(access) = child
            .and_then(|c| c.mode.as_deref())
            .and_then(crowbar_protocol::lever::access_label)
        {
            identity.push_str(" · ");
            identity.push_str(access);
        }
        let activity = Activity::of(task, child, state.connected());
        let status = task_status(
            task,
            !task.independent && child.is_some_and(|c| c.waiting),
            state.connected(),
        );
        let elapsed = agent::format_elapsed(task.ended.unwrap_or(now).saturating_sub(task.started));
        let mut info = vec![status.to_owned()];
        if task.independent {
            info.push("Independent".into());
        }
        let has_draft = !task.independent && child.is_some_and(|c| controller.draft_threads.contains(&c.thread));
        let stale = controller
            .review_evidence
            .as_ref()
            .is_some_and(|e| e.task == task.id && evidence::stale(e));
        if !task.state.is_active() {
            let follow = match activity {
                Activity::Waiting => Some("Waiting for you"),
                Activity::Working => Some("Follow-up working"),
                Activity::Offline => Some("Offline"),
                Activity::Failed if task.state == TaskState::Done => Some("Follow-up failed"),
                _ => None,
            };
            if let Some(label) = follow {
                info.insert(0, label.into());
            }
        }
        let title = task.purpose.clone().unwrap_or_else(|| {
            if task.kind.is_review() {
                format!("Review {}", task.position + 1)
            } else {
                task.kind.label().to_owned()
            }
        });
        let info = info.join(" · ");
        let turn = task.child.as_ref().map(|link| format!("Assigned turn {}", link.turn));
        let mut label = format!("{title} · {info} · {elapsed} · {} · {identity}", mark.name);
        if has_draft {
            label.push_str(" · Draft");
        }
        if stale {
            label.push_str(" · May be stale");
        }
        if let Some(turn) = &turn {
            label.push_str(" · ");
            label.push_str(turn);
        }
        let details = turn.as_ref().map_or_else(
            || format!("{} · {model}", mark.name),
            |turn| format!("{} · {model} · {turn}", mark.name),
        );
        let info = if activity == Activity::Waiting {
            info.replacen("Waiting for you", "Waiting", 1)
        } else {
            info
        };
        let identity = picker::short_model_name(&identity).to_owned();
        let failed = matches!(activity, Activity::Failed | Activity::Interrupted) && task.child.is_some();
        let body = div()
            .flex()
            .items_start()
            .pl(px(11.))
            .py(px(7.))
            .gap(px(9.))
            .text_size(px(style::SMALL))
            .line_height(px(16.))
            .child(
                div()
                    .id(SharedString::from(format!("review-harness:{}", task.id)))
                    .flex_none()
                    .pt(px(1.))
                    .child(thread_list::harness_icon(&mark, 15., p.canvas, p))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(details.clone(), p)).into()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(style::UI))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .when(has_draft, |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .text_color(rgb(evidence::link_ink(p)))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Draft"),
                                )
                            })
                            .child(duration(elapsed, p)),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .gap_x(px(12.))
                            .gap_y(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(4.))
                                    .min_w(px(66.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(activity.colour(p)))
                                    .child(activity.symbol(p))
                                    .child(div().min_w_0().child(info)),
                            )
                            .child(div().text_color(rgb(p.muted)).child(identity))
                            .when(stale, |row| row.child(evidence::stale_note(p)))
                            .when_some(turn.filter(|_| child.is_none_or(|t| t.turns > 1)), |row, turn| {
                                row.child(div().text_color(rgb(p.muted)).child(turn))
                            }),
                    )
                    .when_some(task.error.as_ref().filter(|s| !s.is_empty()), |row, error| {
                        row.child(div().pt(px(5.)).text_color(rgb(p.text)).child(error.clone()))
                    })
                    .when(
                        failed
                            && state.connected()
                            && task.child.as_ref().is_some_and(|c| state.thread() != Some(&c.thread)),
                        |row| {
                            row.child(
                                div()
                                    .pt(px(3.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(style::accent_ink(p)))
                                    .child(if task.kind.is_review() {
                                        "Open review to follow up"
                                    } else {
                                        "Open task to follow up"
                                    }),
                            )
                        },
                    ),
            );
        if let Some(link) = &task.child {
            self.task_link(ReviewLink::Task(task), &link.thread, state, body, p, cx)
                .when(failed, |row| row.mt(px(4.)))
                .when(last, |row| row.rounded_b(px(style::RADIUS_M)))
                .aria_label(label)
                .into_any_element()
        } else {
            body.pr(px(12.)).into_any_element()
        }
    }
}
