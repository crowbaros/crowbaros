// SPDX-License-Identifier: MIT
use super::super::selection::SelectionRenderCtx;
use super::markdown_view::{answer_blocks, message_bubble, message_bubble_with, parse_bubble_blocks, quote_pictures};
use super::question_record::{RecordPlace, Settled};
use super::videos::VideoView;
use super::viewed_images::ViewedRun;
use super::*;
use crate::agent::controller::{BriefPlace, RetryChoice};
use crate::drawer::focus::reveal_on_focus;
use crowbar_actions::time_format::TimeFormat;
use crowbar_protocol::lever::{
    CompactionState, ForkMessage, ForkPoint, RESULT_WAITS, RetryOffer, TurnFailure, message_link,
};

pub(crate) fn format_message_time(at: i64, now: i64, format: TimeFormat) -> Option<String> {
    agent::types::format_local_time(at, now, format)
}

/// The fill of what the person said.
/// The amber YOLO mode and a root allowance show in: the theme's warning
/// colour, made to read against the canvas.
pub(crate) fn yolo_amber(p: Palette) -> u32 {
    crowbar_theme::ensure_contrast(p.warning(), p.canvas, 3.0)
}

pub(super) use crate::tokens::field_fill;

fn unanswered_summary(turn: &agent::Turn, reset: Option<&str>, now: i64) -> String {
    let reason = turn
        .failure
        .as_ref()
        .and_then(|failure| failure.reason_with_reset(reset, now));
    let lead = if turn.answer.trim().is_empty() {
        "Not answered."
    } else {
        "Not finished."
    };
    match (reason, &turn.state) {
        (Some(reason), _) => format!("{lead} {reason}"),
        (None, agent::TurnState::Failed(error)) => failure_summary(error),
        (None, _) => format!("{lead} It was interrupted."),
    }
}

pub(crate) fn failure_summary(text: &str) -> String {
    const MAX: usize = 160;
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("The Agent could not complete this turn.");
    let compact = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = compact.to_ascii_lowercase();
    let technical = compact.len() > MAX
        || compact.contains("/home/")
        || compact.contains("/tmp/")
        || compact.contains("\\")
        || lower.contains("backtrace")
        || lower.contains("stack trace");
    if technical {
        if lower.contains("delegat") {
            return "The Agent could not start delegated work.".into();
        }
        if lower.contains("timed out") || lower.contains("timeout") {
            return "The turn timed out before it finished.".into();
        }
        return "The Agent could not complete this turn.".into();
    }
    compact
}

pub(super) fn act_outcome<'a>(
    turn: &'a agent::Turn,
    act: &str,
    subagent: Option<&str>,
) -> Option<(&'a agent::Request, String)> {
    turn.requests.iter().rev().find_map(|req| {
        if req.act.as_deref() != Some(act) || req.subagent.as_deref() != subagent {
            return None;
        }
        let label = match agent::request_view(&turn.state, req) {
            agent::RequestView::Waiting => return None,
            agent::RequestView::Sending(name) => format!("Sending: {name}"),
            agent::RequestView::Answered(_) if req.declined() => "Declined".into(),
            agent::RequestView::Answered(name) => name,
            agent::RequestView::Withdrawn => "Withdrawn".into(),
        };
        Some((req, label))
    })
}

pub(super) fn request_in_act(turn: &agent::Turn, req: &agent::Request) -> bool {
    let Some(act) = req.act.as_deref() else { return false };
    let acts = match req.subagent.as_deref() {
        None => &turn.acts,
        Some(id) => {
            let Some(sub) = turn.subagents.iter().find(|s| s.id == id) else {
                return false;
            };
            &sub.acts
        }
    };
    acts.iter().any(|a| a.id == act)
        && act_outcome(turn, act, req.subagent.as_deref()).is_some_and(|(shown, _)| shown.id == req.id)
}

/// All share audit metadata attached on this turn, including steers.
pub(crate) fn turn_shares(turn: &agent::Turn) -> Vec<&agent::ShareAudit> {
    let mut out: Vec<&agent::ShareAudit> = turn.shares.iter().collect();
    for steer in &turn.steered {
        out.extend(steer.shares.iter());
    }
    out
}

/// Whether a request's title says more than its path does. One that names
/// the file again does not.
pub(crate) fn title_adds_to_path(title: &str, path: Option<&str>) -> bool {
    let Some(path) = path else {
        return true;
    };
    let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or(path);
    name.is_empty() || !title.contains(name)
}

/// How one of a turn's subagents stands on its inline row and right-side pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubagentStands {
    Working,
    /// It asked the person something and waits for the answer.
    Waiting,
    Failed,
    /// Done, stopped, or interrupted.
    Ended,
}

impl SubagentStands {
    fn colour(self, p: Palette) -> u32 {
        match self {
            Self::Working => p.focus,
            Self::Waiting => p.warning(),
            Self::Failed => p.danger(),
            Self::Ended => p.muted,
        }
    }
}

pub(super) fn subagent_row(
    prefix: &str,
    turn: &agent::Turn,
    sub: &agent::Subagent,
    harness_mark: Option<rows::HarnessMark>,
    now: i64,
    p: Palette,
    cx: &App,
) -> (String, Stateful<Div>) {
    let waits_on_person = turn.requests.iter().any(|r| {
        r.subagent.as_deref() == Some(sub.id.as_str())
            && matches!(
                agent::request_view(&turn.state, r),
                agent::RequestView::Waiting | agent::RequestView::Sending(_)
            )
    });
    let stands = match &sub.state {
        _ if waits_on_person => SubagentStands::Waiting,
        agent::SubagentState::Working => SubagentStands::Working,
        agent::SubagentState::Failed(_) => SubagentStands::Failed,
        _ => SubagentStands::Ended,
    };
    let control = format!("{prefix}:{}", sub.id);
    let preview = sub.preview(turn);
    let is_active = matches!(stands, SubagentStands::Working | SubagentStands::Waiting);
    let right_text = match stands {
        SubagentStands::Working | SubagentStands::Waiting => sub.started.map_or_else(
            || "Working".into(),
            |began| agent::format_elapsed(now.saturating_sub(began)),
        ),
        SubagentStands::Failed => "Failed".into(),
        SubagentStands::Ended => match &sub.state {
            agent::SubagentState::Done => sub
                .ended
                .and_then(|ended| agent::format_finished_time(ended, now, crowbar_ui::time_format::current(cx)))
                .unwrap_or_else(|| "Done".into()),
            other => other.label().into(),
        },
    };
    let right_color = match stands {
        SubagentStands::Failed => p.danger(),
        _ => p.muted,
    };
    let harness_name = harness_mark.as_ref().map(|m| m.name.clone());
    let harness_icon = harness_mark.map_or_else(
        || icon("robot", p.muted, 14.).into_any_element(),
        |mark| thread_list::harness_icon(&mark, 14., p.canvas, p).into_any_element(),
    );
    let status_word = match stands {
        SubagentStands::Waiting => "Waiting for you",
        SubagentStands::Working => "Working",
        _ => sub.state.label(),
    };
    let mut aria = match &preview {
        Some(text) => format!("{} · {status_word} · {text} · {right_text}", sub.title),
        None => format!("{} · {status_word} · {right_text}", sub.title),
    };
    if let Some(name) = harness_name {
        aria.push_str(" · ");
        aria.push_str(&name);
    }
    let work = div()
        .flex_1()
        .min_w_0()
        .when(stands == SubagentStands::Waiting, |row| row.flex_basis(p.grow(168.)))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .debug_selector(|| "subagent-title".into())
                .flex_shrink(1.)
                .min_w(p.grow(48.))
                .max_w(p.grow(240.))
                .overflow_hidden()
                .text_ellipsis()
                .text_size(p.interface.px(style::UI))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(p.text))
                .child(sub.title.clone()),
        )
        .when(stands == SubagentStands::Waiting, |row| {
            row.child(
                div()
                    .id(SharedString::from(format!("{prefix}-waiting:{}", sub.id)))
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
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .text_color(rgb(p.muted))
                .children(preview),
        );
    let row = div()
        .id(SharedString::from(control.clone()))
        .role(Role::Button)
        .aria_label(aria)
        .relative()
        .w_full()
        .pl(px(4.))
        .pr(px(6.))
        .py(px(4.))
        .rounded(px(style::RADIUS_S))
        .border_1()
        .border_color(transparent_black())
        .flex()
        .items_start()
        .gap(px(8.))
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .child(
            div()
                .debug_selector(|| "subagent-harness".into())
                .flex_none()
                .h(p.interface.line(18.))
                .flex()
                .items_center()
                .child(harness_icon),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(8.))
                .child(work)
                .child(
                    div()
                        .id(SharedString::from(format!("{prefix}-status:{}", sub.id)))
                        .role(Role::Label)
                        .aria_label(right_text.clone())
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(CLOCK_DOT_GAP))
                        .when(is_active, |status| status.font(tabular_font(p.interface)))
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(right_color))
                        .child(right_text)
                        .when(is_active, |right| right.child(style::state_dot(stands.colour(p)))),
                ),
        );
    (control, row)
}

/// Inline single-line row for a context compaction event.
pub(super) fn compaction_row(state: &CompactionState, p: Palette) -> Div {
    let color = if *state == CompactionState::Failed {
        p.danger()
    } else {
        p.muted
    };
    let label = agent::compaction_state_label(state);
    div()
        .w_full()
        .py(px(2.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(color))
        .child(div().flex_none().child(icon("minimize", color, 14.)))
        .child(div().min_w_0().text_ellipsis().child(label))
}

pub(super) fn note_row(
    scope: &str,
    note: &agent::types::Note,
    p: Palette,
    sel: &SelectionRenderCtx<'_>,
) -> Stateful<Div> {
    let (name, role, glyph) = if note.progress {
        ("note-progress", Role::Status, "copy")
    } else {
        ("told-agent", Role::Label, "reply")
    };
    div()
        .id(SharedString::from(scope.to_owned()))
        .debug_selector(|| name.into())
        .role(role)
        .aria_label(note.text.clone())
        .w_full()
        .py(px(2.))
        .flex()
        .items_start()
        .gap(px(8.))
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(p.muted))
        .child(div().flex_none().pt(px(2.)).child(icon(glyph, p.muted, 14.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(sel.selectable_plain(&format!("{scope}-text"), note.text.clone(), "")),
        )
}

pub(super) fn live_compaction_row(
    frame: &Rc<std::cell::RefCell<ControlFrame>>,
    id: String,
    label: String,
    phase: Option<f32>,
    area: ShimmerArea,
    p: Palette,
) -> Stateful<Div> {
    let icon_color = shimmer::shimmer_icon_color(p, phase);
    div()
        .id(SharedString::from(id))
        .role(Role::Status)
        .aria_label(label.clone())
        .relative()
        .w_full()
        .py(px(2.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(p.muted))
        .child(div().flex_none().child(icon("minimize", icon_color, 14.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(shimmer::shimmer_text(label, p, phase)),
        )
        .when(phase.is_some(), |row| row.child(track_shimmer(frame, area)))
}

/// What went wrong, set apart from what the Agent said.
pub(super) fn failure_card(text: String, p: Palette) -> Div {
    failure_card_body(text.into_any_element(), None, p)
}

/// What went wrong inside a thread turn, with selectable text.
pub(super) fn selectable_failure_card(
    scope: &str,
    text: String,
    action: Option<Stateful<Div>>,
    p: Palette,
    sel: &SelectionRenderCtx<'_>,
) -> Div {
    failure_card_body(sel.selectable_plain(scope, text, ""), action, p)
}

fn failure_card_body(content: AnyElement, action: Option<Stateful<Div>>, p: Palette) -> Div {
    div()
        .w_full()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(style::RADIUS_M))
        .bg(rgb(style::mix(p.canvas, p.danger(), 0.1)))
        .flex()
        .items_start()
        .gap(px(8.))
        .child(div().flex_none().pt(px(2.)).child(icon("alert", p.danger(), 16.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(10.))
                .child(
                    div()
                        .w_full()
                        .text_size(p.interface.px(style::UI))
                        .line_height(p.interface.line(20.))
                        .text_color(rgb(p.text))
                        .child(content),
                )
                .when_some(action, gpui::ParentElement::child),
        )
}

/// Per-frame rendering parameters passed into [`AgentSurface::turn`].
pub(super) struct TurnView<'a> {
    pub(super) reading: &'a super::super::reading::Reading,
    pub(super) log_size: Size<Pixels>,
    pub(super) short: bool,
    pub(super) compact: bool,
    pub(super) now: i64,
    pub(super) palette: Palette,
    pub(super) sel: &'a SelectionRenderCtx<'a>,
    pub(super) shimmer_phase: Option<f32>,
}

fn live_rows(room: usize, shown: usize, p: Palette) -> Div {
    const GAP: f32 = 4.;
    const TOP: f32 = 6.;
    let rows = room as f32;
    let row = p.interface.line(18.) + px(6.);
    div()
        .w_full()
        .min_h(row * rows + px(GAP * (rows - 1.).max(0.) + TOP + 1.))
        .pt(px(TOP))
        .border_t_1()
        .border_color(if shown == 0 {
            transparent_black()
        } else {
            rgb(style::mix(p.canvas, p.line, 0.22)).into()
        })
        .flex()
        .flex_col()
        .gap(px(GAP))
}

pub(super) struct LiveProgress<'a> {
    pub(super) footer: agent::LiveFooter<'a>,
    pub(super) other_commands: Option<(&'a str, &'a [agent::WorkEntry<'a>])>,
    pub(super) replying: bool,
}

impl LiveProgress<'_> {
    pub(super) fn rows(&self) -> usize {
        self.footer.rows() + usize::from(self.other_commands.is_some())
    }
}

struct PersonMessageMeta<'a> {
    point: ForkPoint,
    scope: &'a str,
    text: &'a str,
    is_cut: bool,
    timestamp: Option<i64>,
    prefix: Option<&'static str>,
    group_id: SharedString,
}

const READ_AFTER_STEP: &str = "The Agent will read this when the current step ends";

struct SteerRow<'a> {
    point: Option<ForkPoint>,
    scope: &'a str,
    steer: &'a agent::types::Steer,
    unread: bool,
}

pub(super) fn harness_heading(message: &str) -> Option<&str> {
    match message.trim() {
        "/compact" => None,
        "" => Some("The Agent went on after a subagent reported"),
        heading => Some(heading),
    }
}

fn saved_passage(turn: u64, view: &TurnView<'_>, belongs: impl Fn(ForkMessage) -> bool) -> Option<(ForkPoint, Div)> {
    let p = view.palette;
    let (point, text) = view.sel.unmatched_passage(turn, belongs)?;
    let label = match point.message {
        ForkMessage::Reply => "Match in the saved reply",
        ForkMessage::Message => "Match in the saved message",
        ForkMessage::Steer(_) => "Match in the saved follow-up",
    };
    let block = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.))
        .rounded(px(style::RADIUS_M))
        .bg(rgb(style::block_fill(p)))
        .p(px(10.))
        .child(
            div()
                .id(("passage", turn))
                .role(Role::Label)
                .aria_label(label)
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.muted))
                .child(label),
        )
        .child(text);
    Some((point, block))
}

pub(super) fn result_heading(message: &str, p: Palette) -> Div {
    let label = crowbar_protocol::lever::task_result_heading(message);
    let (title, turn) = label
        .split_once(" for turn ")
        .map_or((label.as_str(), None), |(name, n)| (name, Some(n)));
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .text_size(p.interface.px(style::BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child(title.to_owned()),
        )
        .when_some(turn, |row, n| {
            row.child(
                div()
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(format!("·  From turn {n}")),
            )
        })
}

pub(super) fn turn_harness_mark(
    state: &agent::AgentState,
    instances: &[crowbar_protocol::lever::HarnessInstanceStatus],
    turn_number: u64,
) -> Option<rows::HarnessMark> {
    if let Some(later_move) = state
        .moves()
        .iter()
        .filter(|m| !m.failed && m.turn > turn_number)
        .min_by_key(|m| m.turn)
    {
        return Some(rows::move_endpoint_mark(
            &later_move.from_instance,
            &later_move.from_harness_name,
            later_move.from_kind,
            later_move.from_accent.as_deref(),
            instances,
        ));
    }
    if let Some(earlier_move) = state
        .moves()
        .iter()
        .filter(|m| !m.failed && m.turn <= turn_number)
        .max_by_key(|m| m.turn)
    {
        return Some(rows::move_endpoint_mark(
            &earlier_move.to_instance,
            &earlier_move.to_harness_name,
            earlier_move.to_kind,
            earlier_move.to_accent.as_deref(),
            instances,
        ));
    }
    if let Some(pending) = state.pending_move() {
        return Some(rows::move_endpoint_mark(
            &pending.from_instance,
            &pending.from_harness_name,
            pending.from_kind,
            pending.from_accent.as_deref(),
            instances,
        ));
    }
    let active = state.active_instance()?;
    if let Some(inst) = instances.iter().find(|i| i.config.id == active) {
        return Some(rows::instance_mark(inst, instances));
    }
    Some(rows::removed_mark(state.thread_harness_name().unwrap_or(active)))
}

#[derive(Clone, Copy)]
pub(super) struct WorkScope<'a> {
    pub(super) turn: &'a agent::Turn,
    pub(super) subagent: Option<&'a agent::Subagent>,
    pub(super) focus_composer: bool,
}

impl<'a> WorkScope<'a> {
    fn of_turn(turn: &'a agent::Turn) -> Self {
        Self {
            turn,
            subagent: None,
            focus_composer: true,
        }
    }

    fn subagent_id(&self) -> Option<&'a str> {
        self.subagent.map(|sub| sub.id.as_str())
    }

    fn place(&self) -> String {
        match self.subagent {
            None => self.turn.turn.to_string(),
            Some(sub) => format!("{}-{}", self.turn.turn, sub.id),
        }
    }

    fn shimmer_area(&self) -> ShimmerArea {
        match self.subagent {
            None => ShimmerArea::Thread,
            Some(_) => ShimmerArea::Subagent,
        }
    }
}

struct FoldRow {
    action: ThreadAction,
    glyph: &'static str,
    text: String,
    open: bool,
    running: bool,
    focus_composer: bool,
}

pub(super) struct Brief<'a> {
    pub(super) place: BriefPlace,
    pub(super) label: &'static str,
    pub(super) text: &'a str,
    pub(super) scope: String,
    pub(super) note: Option<&'static str>,
    pub(super) focus_composer: bool,
}

pub(super) fn search_receipt(id: &str, title: &str, detail: &str, p: Palette) -> Stateful<Div> {
    let text = format!("{title}. {detail}");
    div()
        .id(SharedString::from(format!("thread-search:{id}")))
        .role(Role::Label)
        .aria_label(text.clone())
        .w_full()
        .flex()
        .items_start()
        .gap(px(8.))
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(p.muted))
        .child(div().flex_none().pt(px(2.)).child(icon("search", p.muted, 14.)))
        .child(div().flex_1().min_w_0().child(text))
}

pub(super) fn work_end(timeline: &[agent::TimelineItem<'_>]) -> usize {
    timeline
        .iter()
        .rposition(|item| {
            matches!(
                item,
                agent::TimelineItem::Compaction(_)
                    | agent::TimelineItem::Thought(_)
                    | agent::TimelineItem::InspectViewer(..)
                    | agent::TimelineItem::Recording(..)
                    | agent::TimelineItem::GeneratedImage(_)
                    | agent::TimelineItem::ThreadSearch(..)
                    | agent::TimelineItem::WorkBurst { .. }
                    | agent::TimelineItem::Prompt { .. }
                    | agent::TimelineItem::Subagent(_)
            )
        })
        .map_or(0, |pos| pos + 1)
}

pub(super) fn has_prose(timeline: &[agent::TimelineItem<'_>]) -> bool {
    timeline
        .iter()
        .any(|item| matches!(item, agent::TimelineItem::Prose(text) if !text.trim().is_empty()))
}

impl AgentSurface {
    pub(super) fn sender_heading(
        &self,
        scope: &str,
        sender: &crowbar_protocol::lever::MessageSender,
        scroll: &ScrollHandle,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = format!("message-sender:{scope}");
        let label = sender.heading();
        let Some(enabled) = self.thread_link_enabled(&sender.thread, true, cx) else {
            return div()
                .id(SharedString::from(id))
                .role(Role::Label)
                .aria_label(label.clone())
                .min_w_0()
                .max_w_full()
                .self_end()
                .px(px(5.))
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.muted))
                .text_ellipsis()
                .child(label);
        };
        let link = forks::relation(&id, label, enabled, p).max_w_full().self_end();
        if !enabled {
            return link;
        }
        let target = sender.thread.clone();
        let point = ForkPoint {
            turn: sender.turn,
            message: ForkMessage::Message,
        };
        let link = reveal_on_focus(link.child(self.thread_control(id)), &[scroll], window, cx);
        activate_button(
            link,
            move |this, window, cx| {
                this.open_thread_link(target.clone(), Some(point), window, cx);
            },
            cx,
        )
    }

    pub(super) fn connected_thread<'a>(&self, record: &'a agent::AgentState) -> Option<&'a str> {
        record.thread().filter(|_| self.reachable)
    }

    fn failure_action(
        &self,
        action: ThreadAction,
        label: impl Into<SharedString>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = controls::control_id(&action);
        self.failure_button(id, label, move |this, w, cx| this.action(action.clone(), w, cx), p, cx)
    }

    fn failure_button(
        &self,
        id: String,
        label: impl Into<SharedString>,
        activate: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = label.into();
        div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label(label.clone())
            .relative()
            .tab_index(0)
            .flex_none()
            .max_w_full()
            .min_h(p.grow(style::CONTROL))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .bg(rgb(p.elevated()))
            .text_size(p.interface.px(style::SMALL))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(p.text))
            .cursor_pointer()
            .focus(style::button_focus(p))
            .hover(move |s| s.bg(rgb(style::mix(p.elevated(), p.focus, 0.12))))
            .child(
                div()
                    .min_w_0()
                    .whitespace_normal()
                    .text_center()
                    .line_clamp(2)
                    .child(label),
            )
            .child(self.thread_control(id))
            .map(|button| activate_button(button, activate, cx))
    }

    fn retry_question(&self, question: &str, window: &Window, p: Palette) -> Stateful<Div> {
        div()
            .id("retry-question")
            .role(Role::Status)
            .aria_label(question.to_owned())
            .when_some(self.retry_question_focus(), |row, focus| {
                row.track_focus(focus).when(focus.is_focused(window), |row| {
                    row.child(crate::drawer::focus::reveal_picker_row(&[self.thread_scroll()]))
                })
            })
            .relative()
            .w_full()
            .p(px(4.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .child(question.to_owned())
    }

    fn unanswered_turn(
        &self,
        controller: &AgentRenderSnapshot,
        turn: &agent::Turn,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (p, sel) = (view.palette, view.sel);
        let number = turn.turn;
        let error = match &turn.state {
            agent::TurnState::Failed(error) => error.trim(),
            _ => "",
        };
        let scope = format!("turn-err-{number}");
        let reset = turn
            .failure
            .as_ref()
            .and_then(|failure| failure.resets_at)
            .and_then(|at| format_message_time(at, view.now, crowbar_ui::time_format::current(cx)));
        let summary = unanswered_summary(turn, reset.as_deref(), view.now);
        let details = !error.is_empty() && summary != error;
        let again = controller.can_retry(number);
        let state = &controller.state;
        let question = controller
            .asking_retry
            .as_ref()
            .filter(|(asked, _)| again && *asked == number)
            .and_then(|(_, choice)| Some((turn.retry.as_ref()?.ask.clone()?, choice)));
        let thread = controller.state.thread().unwrap_or_default();
        let disclosure = window.use_keyed_state(format!("failure:{thread}:{number}"), cx, |_, _| false);
        let moving = controller.retry_move.as_ref().filter(|_| again);
        let expanded = details && question.is_none() && moving.is_none() && *disclosure.read(cx);
        let mut content = div().w_full().flex().flex_col().gap(px(8.)).child(
            div()
                .id(SharedString::from(scope.clone()))
                .role(Role::Label)
                .aria_label(summary.clone())
                .child(sel.selectable_plain(&scope, summary, "")),
        );
        if expanded {
            let key = format!("{scope}:details");
            content = content.child(
                div()
                    .id(SharedString::from(key.clone()))
                    .role(Role::Label)
                    .aria_label(error.to_owned())
                    .w_full()
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(style::RADIUS_S))
                    .bg(rgb(p.canvas))
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::META))
                    .line_height(p.mono.line(17.))
                    .text_color(rgb(p.text))
                    .child(sel.selectable_plain(&key, error.into(), "")),
            );
        }
        if again && let Some(says) = turn.retry.as_ref().and_then(RetryOffer::leaves_out) {
            content = content.child(
                div()
                    .id("retry-leaves-out")
                    .role(Role::Label)
                    .aria_label(says)
                    .text_color(rgb(p.muted))
                    .child(says),
            );
        }
        if controller.state.result_waits_behind(number) {
            content = content.child(
                div()
                    .id("result-waits")
                    .role(Role::Status)
                    .aria_label(RESULT_WAITS)
                    .text_color(rgb(p.muted))
                    .child(RESULT_WAITS),
            );
        }
        let mut actions = div()
            .id(SharedString::from(format!("failure-actions:{number}")))
            .w_full()
            .flex()
            .flex_wrap()
            .gap(px(6.));
        if let Some((question, choice)) = question {
            let confirm_label = match choice {
                RetryChoice::Now => Some("Retry anyway".to_owned()),
                RetryChoice::At(at) => reset
                    .filter(|_| state.retry_at(number, view.now) == Some(*at))
                    .map(|when| format!("Retry at {when}")),
                RetryChoice::Choose => (!state.retry_harnesses().is_empty()).then(|| "Choose a harness".to_owned()),
                RetryChoice::Move(target) => (state.retry_destination(&target.instance, Some(&target.model)).as_ref()
                    == Some(target))
                .then(|| "Review move".to_owned()),
            };
            let question = if confirm_label.is_some() {
                question
            } else {
                "That choice is no longer available. Cancel and choose again.".to_owned()
            };
            content = content.child(self.retry_question(&question, window, p));
            let confirm = ThreadAction::RetryTurn {
                turn: number,
                repeat: true,
            };
            actions = actions
                .when_some(confirm_label, |row, label| {
                    row.child(self.failure_action(confirm, label, p, cx).aria_description(question))
                })
                .when(controller.draft.trim().is_empty(), |row| {
                    row.child(self.failure_action(ThreadAction::ContinueTurn(number), "Continue instead", p, cx))
                })
                .child(self.failure_action(ThreadAction::CancelRetry, "Cancel", p, cx));
            return failure_card_body(content.into_any_element(), Some(actions), p);
        }
        if let Some(target) = moving {
            let available = state
                .retry_destination(&target.instance, Some(&target.model))
                .as_deref()
                == Some(target);
            let question = if available {
                let name = state
                    .instances()
                    .iter()
                    .find(|i| i.config.id == target.instance)
                    .map_or_else(
                        || target.instance.clone(),
                        |instance| rows::instance_name(instance, state.instances()),
                    );
                let model = state.model_label_for(Some(&target.instance), &target.model);
                let notice = crowbar_protocol::lever::retry_move_notice(&name);
                format!("Move this thread to {name} and retry with {model}? {notice}")
            } else {
                "The destination changed. Cancel and choose a harness again.".into()
            };
            content = content.child(self.retry_question(&question, window, p));
            if available {
                actions = actions.child(
                    self.failure_action(ThreadAction::ConfirmRetryMove(number), "Move and retry", p, cx)
                        .aria_description(question),
                );
            }
            actions = actions.child(self.failure_action(ThreadAction::CancelRetry, "Cancel", p, cx));
            return failure_card_body(content.into_any_element(), Some(actions), p);
        }
        let sign_in = turn
            .failure
            .as_ref()
            .and_then(TurnFailure::sign_in)
            .filter(|id| controller.state.connected() && controller.state.can_sign_in_to(id))
            .map(str::to_owned);
        if again && let Some(text) = state.limited_turn().and_then(|turn| state.retry_move_restriction(turn)) {
            content = content.child(
                div()
                    .id(format!("retry-parent:{number}"))
                    .role(Role::Label)
                    .aria_label(text)
                    .child(text),
            );
        }
        let any = sign_in.is_some() || again || details;
        if let Some(id) = sign_in {
            let control = format!("sign-in:{number}:{id}");
            let action = ThreadAction::SignIn(Some(id));
            actions = actions.child(self.failure_button(
                control,
                "Sign in",
                move |this, w, cx| this.action(action.clone(), w, cx),
                p,
                cx,
            ));
        }
        if again {
            let retry = ThreadAction::RetryTurn {
                turn: number,
                repeat: false,
            };
            actions = actions.child(self.failure_action(retry, "Retry", p, cx));
            if let Some(wait) = state.retry_wait(number) {
                let pending = match wait.held.as_deref() {
                    Some("stop") => agent::types::WaitWire::STOPPED_RETRY.to_owned(),
                    Some(_) => "This retry is on hold.".to_owned(),
                    None if wait.came => "The reset time passed. Waiting to retry.".to_owned(),
                    None => reset.as_ref().map_or_else(
                        || "Retry scheduled.".to_owned(),
                        |time| format!("Retry scheduled for {time}."),
                    ),
                };
                content = content.child(
                    div()
                        .id("scheduled-retry")
                        .role(Role::Status)
                        .aria_label(pending.clone())
                        .child(pending),
                );
                let wait = wait.wait.clone();
                actions = actions.child(self.failure_button(
                    format!("cancel-retry-at:{number}"),
                    "Cancel retry",
                    move |this, w, cx| this.action(ThreadAction::EndWait(wait.clone()), w, cx),
                    p,
                    cx,
                ));
            } else if let Some(hold) = state.limited_turn().and_then(|turn| turn.retry.as_ref()?.reset_hold) {
                content = content.child(
                    div()
                        .id("retry-goal-hold")
                        .role(Role::Label)
                        .aria_label(hold.reason())
                        .child(hold.reason()),
                );
            } else if let Some(at) = state.retry_at(number, view.now)
                && let Some(time) = reset
            {
                actions = actions.child(self.failure_action(
                    ThreadAction::RetryChoice(number, RetryChoice::At(at)),
                    format!("Continue at {time}"),
                    p,
                    cx,
                ));
            }
            if state.limited_turn().is_some() {
                let options = state.retry_harnesses();
                let choice = match options.as_slice() {
                    [] => None,
                    [one] => state.retry_destination(&one.config.id, None).map(|target| {
                        let name = rows::instance_name(one, state.instances());
                        (RetryChoice::Move(target), format!("Continue in {name}"))
                    }),
                    _ => Some((RetryChoice::Choose, "Continue in…".to_owned())),
                };
                if let Some((choice, label)) = choice {
                    actions =
                        actions.child(self.failure_action(ThreadAction::RetryChoice(number, choice), label, p, cx));
                }
            }
            if turn.delegate.is_none() && !state.settings_locked() {
                actions = actions.child(self.failure_button(
                    format!("choose-model:{number}"),
                    "Choose model",
                    Self::toggle_picker,
                    p,
                    cx,
                ));
            }
        }
        if details {
            let label = if expanded {
                "Hide technical details"
            } else {
                "Show technical details"
            };
            actions = actions.child(
                self.failure_button(
                    format!("failure-details:{number}"),
                    label,
                    move |_, _, cx| {
                        disclosure.update(cx, |open, _| *open = !*open);
                        cx.notify();
                    },
                    p,
                    cx,
                )
                .aria_expanded(expanded),
            );
        }
        failure_card_body(content.into_any_element(), any.then_some(actions), p)
    }

    fn turn_button(
        button: Stateful<Div>,
        action: ThreadAction,
        focus_composer: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        activate_with_source(
            button,
            move |this, by_keys, w, cx| {
                this.action(action.clone(), w, cx);
                if focus_composer && !by_keys {
                    this.focus_composer(w, cx);
                }
            },
            cx,
        )
    }

    fn row_button(
        button: Stateful<Div>,
        action: ThreadAction,
        focus_composer: bool,
        scroll: &ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let button = Self::turn_button(button, action, focus_composer, cx);
        reveal_on_focus(button, &[scroll], window, cx)
    }

    fn live_thought_row(
        &self,
        controller: &AgentRenderSnapshot,
        turn: u64,
        thought: &agent::Thought,
        phase: Option<f32>,
        view: &TurnView<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (p, sel) = (view.palette, view.sel);
        let thread = controller.state.thread();
        let open = controller.expanded_thoughts.contains(&thought.id);
        let headline = thought.live_headline();
        let control = format!("thought:{}", thought.id);
        let action = ThreadAction::Thought(thought.id.clone());
        let icon_color = shimmer::shimmer_icon_color(p, phase);
        let mut col = div().w_full().flex().flex_col().gap(px(4.)).child(
            div()
                .id(SharedString::from(control.clone()))
                .role(Role::Button)
                .aria_label(headline.clone())
                .aria_expanded(open)
                .relative()
                .w_full()
                .tab_index(0)
                .px(px(4.))
                .py(px(2.))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(transparent_black())
                .focus(style::button_focus(p))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(p.interface.px(style::SMALL))
                .line_height(p.interface.line(18.))
                .text_color(rgb(p.muted))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                .child(div().flex_none().child(icon("brain", icon_color, 14.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(shimmer::shimmer_text(headline, p, phase)),
                )
                .child(disclosure_icon(open, p.muted))
                .child(tracked(&self.frame, control, true))
                .when(phase.is_some(), |row| {
                    row.child(track_shimmer(&self.frame, ShimmerArea::Thread))
                })
                .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                .map(|button| Self::turn_button(button, action, true, cx)),
        );
        if open {
            let scope = format!("thought-body:{}", thought.id);
            col = col.child(
                div()
                    .w_full()
                    .pl(px(22.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .w_full()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(style::RADIUS_S))
                            .bg(rgb(style::block_fill(p)))
                            .text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(18.))
                            .text_color(rgb(p.muted))
                            .child(super::markdown_view::thought_text(&scope, &thought.text, p, sel)),
                    )
                    .when_some(
                        thought.next_offset().and_then(|_| thread.map(str::to_owned)),
                        |body, thread_id| {
                            body.child(div().flex().child(self.evidence_action(
                                ThreadAction::ReadThought {
                                    thread: thread_id,
                                    turn,
                                    thought: thought.id.clone(),
                                },
                                "Read more".into(),
                                controller.state.connected(),
                                p,
                                cx,
                            )))
                        },
                    ),
            );
        }
        col
    }

    fn live_act_row(
        &self,
        controller: &AgentRenderSnapshot,
        scope: WorkScope<'_>,
        (act, phase): (&agent::Act, Option<f32>),
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (p, sel, scroll) = (view.palette, view.sel, &view.reading.handle);
        let (turn, subagent, focus_composer) = (scope.turn, scope.subagent_id(), scope.focus_composer);
        let approval = turn.approval_label(act, subagent);
        let blocked = approval.is_some();
        let active = !blocked && turn.unconfirmed_command(act, subagent).is_none();
        let phase = phase.filter(|_| active);
        let label = approval.unwrap_or_else(|| act.live_label(turn, subagent));
        let detail = act.formatted_detail();
        let is_command = act.is_command();
        let expandable = detail.is_some() || (is_command && active);
        let open = expandable && controller.expanded_acts.contains(&act.id);
        let control = format!("act:{}", act.id);
        let action = ThreadAction::Act(act.id.clone());
        let (glyph, icon_color) = if blocked {
            ("clock", p.warning())
        } else {
            (act.live_icon(), shimmer::shimmer_icon_color(p, phase))
        };
        let mut header = div()
            .id(SharedString::from(control.clone()))
            .relative()
            .when(controller.goal_check.as_ref() == Some(&act.id), |header| {
                header.child(view.reading.check_anchor(turn.turn))
            })
            .w_full()
            .px(px(4.))
            .py(px(2.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .text_color(rgb(p.muted))
            .child(div().flex_none().child(icon(glyph, icon_color, 14.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(shimmer::shimmer_text(label.clone(), p, phase)),
            )
            .when(phase.is_some(), |row| {
                row.child(track_shimmer(&self.frame, scope.shimmer_area()))
            });
        if expandable {
            header = header
                .role(Role::Button)
                .aria_label(label)
                .aria_expanded(open)
                .tab_index(0)
                .focus(style::button_focus(p))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                .child(disclosure_icon(open, p.muted))
                .child(tracked(&self.frame, control, true))
                .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                .map(|button| Self::row_button(button, action, focus_composer, scroll, window, cx));
        } else {
            header = header.role(Role::Status).aria_label(label);
        }
        let mut col = div().w_full().flex().flex_col().gap(px(4.)).child(header);
        if open {
            let can_read_more =
                !act.is_share_read() && act.next_detail_offset().is_some() && controller.state.thread().is_some();
            if is_command {
                let tail_el = match detail {
                    Some(detail) => self.live_tail_box(
                        &controller.state,
                        (&format!("live-act:{}", act.id), &format!("act-detail:{}", act.id)),
                        view.log_size,
                        detail,
                        p,
                        cx,
                    ),
                    None => div()
                        .w_full()
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(style::block_fill(p)))
                        .font(literal_font(p.mono))
                        .text_size(p.mono.px(style::META))
                        .line_height(p.mono.line(17.))
                        .text_color(rgb(p.muted))
                        .child("Waiting for output…"),
                };
                let mut detail_col = div().w_full().pl(px(22.)).flex().flex_col().gap(px(4.)).child(tail_el);
                if can_read_more && let Some(thread) = controller.state.thread() {
                    detail_col = detail_col.child(div().flex().child(self.evidence_action(
                        ThreadAction::ReadAct {
                            thread: thread.to_owned(),
                            turn: turn.turn,
                            act: act.id.clone(),
                            subagent: subagent.map(str::to_owned),
                        },
                        "Read more".into(),
                        controller.state.connected(),
                        p,
                        cx,
                    )));
                }
                col = col.child(detail_col);
            } else if let Some(detail) = detail {
                let first = agent::format_act_detail(&detail);
                let long = first != detail;
                let whole = controller.whole_acts.contains(&act.id);
                let detail_text = if whole { detail } else { first };
                let detail_scope = format!("act-detail:{}", act.id);
                let mut detail_col = div().w_full().pl(px(22.)).flex().flex_col().gap(px(4.)).child(
                    div()
                        .w_full()
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(style::block_fill(p)))
                        .font(literal_font(p.mono))
                        .text_size(p.mono.px(style::META))
                        .line_height(p.mono.line(17.))
                        .text_color(rgb(p.muted))
                        .child(sel.selectable_plain(&detail_scope, detail_text, "")),
                );
                if long || can_read_more {
                    let mut actions = div().flex().items_center().gap(px(8.));
                    if long {
                        let action = ThreadAction::ActWhole(act.id.clone());
                        actions =
                            actions.child(self.whole_toggle((whole, action, focus_composer), scroll, p, window, cx));
                    }
                    if can_read_more && let Some(thread) = controller.state.thread() {
                        actions = actions.child(self.evidence_action(
                            ThreadAction::ReadAct {
                                thread: thread.to_owned(),
                                turn: turn.turn,
                                act: act.id.clone(),
                                subagent: subagent.map(str::to_owned),
                            },
                            "Read more".into(),
                            controller.state.connected(),
                            p,
                            cx,
                        ));
                    }
                    detail_col = detail_col.child(actions);
                }
                col = col.child(detail_col);
            }
        }
        col
    }

    fn expanded_turn_ask<'a>(
        &self,
        controller: &'a AgentRenderSnapshot,
        turn: &agent::Turn,
    ) -> Option<&'a agent::PendingAskKind> {
        let ask = self
            .docked_ask(controller)
            .filter(|ask| !ask.collapsed && ask.pending_count == 1)?;
        let belongs = match &ask.kind {
            agent::PendingAskKind::QuestionPrompt { .. } => false,
            agent::PendingAskKind::Request { request, .. } => {
                request.subagent.is_none() && turn.requests.contains(request)
            }
            agent::PendingAskKind::Share { request, .. } => turn.share_requests.contains(request),
            agent::PendingAskKind::Question(question) => turn
                .requests
                .iter()
                .any(|req| req.subagent.is_none() && req.id == question.request_id),
        };
        belongs.then_some(&ask.kind)
    }

    fn turn_status(&self, label: impl IntoElement, color: u32, waiting: bool, p: Palette) -> Div {
        let ink = crowbar_theme::ensure_contrast(color, style::hover_fill(p), 4.5);
        div()
            .relative()
            .ml(px(-5.))
            .px(px(4.))
            .py(px(2.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(p.interface.px(style::UI))
            .line_height(p.interface.line(20.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(ink))
            .when(self.reachable, |row| {
                row.child(
                    div()
                        .debug_selector(|| "turn-status-mark".into())
                        .flex_none()
                        .w(px(12.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if waiting {
                            icon("clock", ink, 14.).flex_none().into_any_element()
                        } else {
                            style::state_dot(ink).into_any_element()
                        }),
                )
            })
            .child(
                div()
                    .debug_selector(|| "turn-status-text".into())
                    .min_w_0()
                    .text_ellipsis()
                    .child(label),
            )
    }

    fn progress_row(
        &self,
        status: Stateful<Div>,
        turn: &agent::Turn,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(focus) = self.decision_focus().filter(|focus| {
            self.reachable
                && !view.short
                && focus.shown.link.turn == turn.turn
                && matches!(
                    focus.shown.kind,
                    agent::PendingAskKind::Request { sending: None, .. }
                        | agent::PendingAskKind::Share { sending: None, .. }
                )
        }) else {
            return status.into_any_element();
        };
        let p = view.palette;
        let ink = crowbar_theme::ensure_contrast(p.warning(), style::hover_fill(p), 4.5);
        let shown = focus.shown.clone();
        let heading = focus.heading.clone();
        let review = div()
            .id(ElementId::from(&focus.review))
            .debug_selector(|| "review-request".into())
            .role(Role::Button)
            .aria_label("Review request")
            .tab_index(0)
            .relative()
            .child(tracked(&self.frame, "review-request".into(), true))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(6.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(ink))
            .child("Review")
            .child(p.icon(crowbar_ui::Icon::ArrowDown, ink, 13.))
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Go to the request below", p)).into())
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default());
        let (review, keyboard) = crate::drawer::focus::track_picker_focus_with(review, Some(&focus.review), window, cx);
        let review = review.when(keyboard.reveal, |button| {
            button.child(crate::drawer::focus::reveal_picker_row(&[self.thread_scroll()]))
        });
        div()
            .w_full()
            .flex()
            .gap(px(4.))
            .child(status.flex_1().min_w_0())
            .child(activate_button(
                review,
                move |this, w, cx| {
                    if let Some(ask) = this.answering_ask(&shown.link.thread, cx)
                        && shown.same_request(&ask)
                        && this.decision_focus().is_some_and(|focus| focus.heading == heading)
                    {
                        if ask.collapsed {
                            this.dispatch_intent(AgentIntent::AskToggleCollapsed, w, cx);
                        }
                        w.focus(&heading, cx);
                    }
                },
                cx,
            ))
            .into_any_element()
    }

    pub(super) fn live_active_footer(
        &self,
        controller: &AgentRenderSnapshot,
        scope: WorkScope<'_>,
        (progress, room): (LiveProgress<'_>, usize),
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (now, p) = (view.now, view.palette);
        let (turn, subagent) = (scope.turn, scope.subagent_id());
        let stopping = controller.state.stopping(&controller.stopping);
        let shown = progress.rows();
        let footer = &progress.footer;
        let (asks, sending, elapsed, open, action) = match scope.subagent {
            None => (
                turn.has_waiting_ask(),
                turn.sending_answer(),
                turn.elapsed(now),
                !controller.collapsed_live_footers.contains(&turn.turn),
                ThreadAction::ToggleLiveFooter(turn.turn),
            ),
            Some(sub) => {
                let sends = |req: &agent::Request| req.sending.is_some();
                (
                    turn.open_requests_of(&sub.id).any(|req| !sends(req)),
                    turn.open_requests_of(&sub.id).any(sends),
                    sub.elapsed(now),
                    !controller.collapsed_subagent_footers.contains(&sub.id),
                    ThreadAction::ToggleSubagentFooter(sub.id.clone()),
                )
            }
        };
        let elapsed = elapsed.filter(|s| *s > 0);
        let assignment = controller
            .assignment(turn.turn)
            .filter(|task| subagent.is_none() && !turn.from_task && task.state.is_active());
        let held = assignment.is_some_and(crowbar_protocol::lever::TaskSummary::waits_to_retry);
        let attempt = assignment.and_then(crowbar_protocol::lever::TaskSummary::retry_status);
        let retry_reason = assignment
            .and_then(crowbar_protocol::lever::TaskSummary::retry_reason)
            .filter(|_| self.reachable && !stopping && !asks && !sending);
        let mut clock = None;
        let mut detail = None;
        let experiment = subagent.is_none() && turn.tasks.iter().any(|task| task.system_copy.is_some());
        let (phase, header_color) = if !self.reachable {
            ("Paused".to_string(), p.muted)
        } else if stopping {
            ("Stopping".to_string(), p.muted)
        } else if asks {
            ("Waiting for you".to_string(), p.warning())
        } else if sending {
            ("Sending decision…".into(), p.muted)
        } else if let Some(status) = attempt.clone().filter(|_| retry_reason.is_some()) {
            (status, p.muted)
        } else {
            let phase = if progress.replying
                && shown == 0
                && footer.waiting_commands.is_empty()
                && (subagent.is_some()
                    || turn.tasks.is_empty() && turn.subagents.is_empty() && turn.compactions.is_empty())
            {
                "Replying"
            } else if let Some(attempt) = attempt.as_deref().filter(|_| !held && !turn.has_agent_activity()) {
                attempt
            } else if subagent.is_none()
                && elapsed.is_some_and(|seconds| seconds >= 10)
                && !held
                && !turn.has_agent_activity()
            {
                "Waiting for first response"
            } else if experiment {
                "Parent working"
            } else {
                "Working"
            };
            clock = elapsed.map(agent::format_elapsed);
            if !open && let Some(act) = footer.act {
                let action = turn
                    .approval_label(act, subagent)
                    .unwrap_or_else(|| act.live_label(turn, subagent));
                if !action.trim().is_empty() {
                    detail = Some(action);
                }
            }
            (
                if clock.is_some() {
                    phase.to_owned()
                } else {
                    format!("{phase}…")
                },
                if experiment { p.muted } else { p.focus },
            )
        };
        let mut header_label = phase.clone();
        let caption = div()
            .min_w_0()
            .flex()
            .when(detail.is_none(), gpui::Styled::flex_wrap)
            .items_center()
            .gap_x(px(5.))
            .child(
                div()
                    .min_w_0()
                    .when(detail.is_some(), gpui::Styled::flex_none)
                    .text_ellipsis()
                    .child(phase),
            )
            .when_some(clock, |row, time| {
                header_label.push_str(" · ");
                header_label.push_str(&time);
                row.child(
                    div()
                        .debug_selector(|| "turn-elapsed".into())
                        .flex_none()
                        .font(tabular_font(p.interface))
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("· {time}")),
                )
            })
            .when_some(detail, |row, action| {
                header_label.push_str(" · ");
                header_label.push_str(&action);
                row.child(div().min_w_0().text_ellipsis().child(format!("· {action}")))
            });
        let control = controls::control_id(&action);
        let row_phase = view
            .shimmer_phase
            .filter(|_| self.reachable && !asks && !sending && !stopping && retry_reason.is_none());
        let mut header = self
            .turn_status(caption, header_color, asks, p)
            .id(SharedString::from(control.clone()))
            .aria_label(header_label);
        if room > 0 {
            header = header
                .role(Role::Button)
                .aria_expanded(open)
                .tab_index(0)
                .focus(style::button_focus(p))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                .child(disclosure_icon(open, header_color))
                .child(tracked(&self.frame, control, true))
                .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                .map(|button| Self::row_button(button, action, scope.focus_composer, &view.reading.handle, window, cx));
        } else {
            header = header.role(Role::Status);
        }
        let mut col = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(match scope.subagent {
                None => self.progress_row(header, turn, view, window, cx),
                Some(_) => header.into_any_element(),
            })
            .children(retry_reason.map(|reason| {
                div()
                    .id(SharedString::from(format!("retry-reason:{}", turn.turn)))
                    .role(Role::Label)
                    .aria_label(reason.clone())
                    .pl(px(18.))
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(18.))
                    .text_color(rgb(p.muted))
                    .child(reason)
            }));
        if open && room > 0 {
            let mut rows = live_rows(room, shown, p);
            if let Some(comp) = footer.compaction {
                rows = rows.child(live_compaction_row(
                    &self.frame,
                    format!("live-compaction:{}", scope.place()),
                    comp.label(now),
                    row_phase,
                    scope.shimmer_area(),
                    p,
                ));
            }
            if let Some(thought) = footer.thought {
                rows = rows.child(self.live_thought_row(controller, turn.turn, thought, row_phase, view, cx));
            }
            if let Some(commands) = progress.other_commands {
                rows = rows.child(self.work_burst_row(controller, scope, commands, view, window, cx));
            }
            if let Some(act) = footer.act {
                rows = rows.child(self.live_act_row(controller, scope, (act, row_phase), view, window, cx));
            }
            col = col.child(rows);
        }
        col
    }

    fn act_row(
        &self,
        controller: &AgentRenderSnapshot,
        scope: WorkScope<'_>,
        act: &agent::Act,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (p, sel, scroll) = (view.palette, view.sel, &view.reading.handle);
        let (turn, subagent, focus_composer) = (scope.turn, scope.subagent_id(), scope.focus_composer);
        let display = match scope.subagent {
            None => agent::act_display_status(&turn.state, act),
            Some(sub) => agent::act_display_status(&sub.state.as_turn_state(), act),
        };
        let state_color = match display.tone {
            agent::ActTone::Active => p.focus,
            agent::ActTone::Failed => p.danger(),
            agent::ActTone::Muted => p.muted,
        };
        let detail = act.formatted_detail();
        let detail = detail.as_deref();
        let open = controller.expanded_acts.contains(&act.id);
        let id = format!("act:{}", act.id);
        let toggle = ThreadAction::Act(act.id.clone());
        let is_child = controller.state.task_parent().is_some();
        let outcome = act_outcome(turn, &act.id, subagent);
        let approved = outcome
            .as_ref()
            .is_some_and(|(req, _)| req.state == agent::types::RequestState::Answered && !req.declined());
        let unconfirmed = turn.unconfirmed_command(act, subagent);
        let says = match &outcome {
            Some((_, label)) if !approved => vec![ActSays::Answered(label)],
            _ if unconfirmed.is_some() && display.tone == agent::ActTone::Active => Vec::new(),
            _ => act_says(outcome.as_ref().map(|(_, label)| label.as_str()), display.label),
        };
        let running = is_child && display.tone == agent::ActTone::Active && outcome.is_none() && unconfirmed.is_none();
        let display_title = unconfirmed.map_or_else(|| act.display_title(), str::to_owned);
        let title_face = if act.is_desktop_context() || act.is_share_read() {
            p.interface
        } else {
            p.mono
        };
        let mut act_aria = format!("{} · {}", act.display_kind_label(), display_title);
        if let Some((_, label)) = &outcome {
            act_aria.push_str(" · ");
            act_aria.push_str(label);
        }
        let mut row = div().w_full().flex().flex_col().gap(px(3.)).child(
            div()
                .id(SharedString::from(id.clone()))
                .relative()
                .when(controller.goal_check.as_ref() == Some(&act.id), |header| {
                    header.child(view.reading.check_anchor(turn.turn))
                })
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(4.))
                .py(px(1.))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(transparent_black())
                .when(detail.is_some(), |r| {
                    r.role(Role::Button)
                        .aria_label(act_aria)
                        .aria_expanded(open)
                        .tab_index(0)
                        .focus(style::button_focus(p))
                        .cursor_pointer()
                        .child(tracked(&self.frame, id, true))
                        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                        .map(|button| Self::row_button(button, toggle, focus_composer, scroll, window, cx))
                })
                .child(
                    div()
                        .flex_none()
                        .w(p.grow(if is_child && act.display_kind_label().len() <= 5 {
                            48.
                        } else {
                            60.
                        }))
                        .text_size(p.interface.px(if is_child { style::SMALL } else { style::META }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(act.display_kind_label()),
                )
                .child(
                    div()
                        .when(!running, gpui::Styled::flex_1)
                        .min_w_0()
                        .font(literal_font(title_face))
                        .text_size(title_face.px(if is_child { style::UI } else { style::SMALL }))
                        .text_color(rgb(p.text))
                        .text_ellipsis()
                        .child(
                            if act.is_desktop_context()
                                || act.is_share_read()
                                || matches!(act.kind.as_str(), "command" | "fetch" | "think" | "search")
                            {
                                display_title
                            } else {
                                // A row with nothing at its right has that room for its title.
                                let room = if display.label == "Done" && outcome.is_none() {
                                    self.act_chars + 8
                                } else {
                                    self.act_chars
                                };
                                style::middle_ellipsis(&display_title, room)
                            },
                        ),
                )
                .children(says.into_iter().map(|said| {
                    let (label, color, answered) = match said {
                        ActSays::Answered(outcome) => (outcome, p.muted, approved),
                        ActSays::Stands(label) if label == agent::types::ActState::Pending.label() => {
                            (label, p.warning(), false)
                        }
                        ActSays::Stands(label) => (label, state_color, false),
                    };
                    let working = !answered && label == agent::types::ActState::Working.label();
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(p.interface.px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color))
                        .when(answered, |d| d.child(icon("check", color, 12.)))
                        .when(working, |d| d.child(style::state_dot(color)))
                        .when(!working, |d| d.child(label.to_string()))
                })),
        );
        if let (Some(detail), true) = (detail, open) {
            let first = agent::format_act_detail(detail);
            let long = first != detail;
            let whole = controller.whole_acts.contains(&act.id);
            let detail_text = if whole { detail.to_string() } else { first };
            let detail_scope = format!("act-detail:{}", act.id);
            row = row.child(
                div()
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(style::RADIUS_S))
                    .bg(rgb(style::block_fill(p)))
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::META))
                    .line_height(p.mono.line(17.))
                    .text_color(rgb(p.muted))
                    .child(sel.selectable_plain(&detail_scope, detail_text, "")),
            );
            let can_read_more =
                !act.is_share_read() && act.next_detail_offset().is_some() && controller.state.thread().is_some();
            if long || can_read_more {
                let mut actions = div().flex().items_center().gap(px(8.));
                if long {
                    let action = ThreadAction::ActWhole(act.id.clone());
                    actions = actions.child(self.whole_toggle((whole, action, focus_composer), scroll, p, window, cx));
                }
                if can_read_more && let Some(thread) = controller.state.thread() {
                    actions = actions.child(self.evidence_action(
                        ThreadAction::ReadAct {
                            thread: thread.to_owned(),
                            turn: turn.turn,
                            act: act.id.clone(),
                            subagent: subagent.map(str::to_owned),
                        },
                        "Read more".into(),
                        controller.state.connected(),
                        p,
                        cx,
                    ));
                }
                row = row.child(actions);
            }
        }
        row
    }

    fn fold_row(
        &self,
        row: FoldRow,
        scroll: &ScrollHandle,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let FoldRow {
            action,
            glyph,
            text,
            open,
            running,
            focus_composer,
        } = row;
        let control = controls::control_id(&action);
        div()
            .id(SharedString::from(control.clone()))
            .role(Role::Button)
            .aria_label(text.clone())
            .aria_expanded(open)
            .relative()
            .w_full()
            .tab_index(0)
            .px(px(4.))
            .py(px(2.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .text_color(rgb(p.muted))
            .cursor_pointer()
            .hover(move |s| s.text_color(rgb(p.text)))
            .child(div().flex_none().child(icon(glyph, p.muted, 14.)))
            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().child(text))
            .when(running, |row| {
                row.child(div().flex_none().child(style::state_dot(p.focus)))
            })
            .child(disclosure_icon(open, p.muted))
            .child(tracked(&self.frame, control, true))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .map(|button| Self::row_button(button, action, focus_composer, scroll, window, cx))
    }

    pub(super) fn brief_row(
        &self,
        controller: &AgentRenderSnapshot,
        brief: Brief<'_>,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (p, sel, scroll) = (view.palette, view.sel, &view.reading.handle);
        let Brief {
            place,
            label,
            text,
            scope,
            note,
            focus_composer,
        } = brief;
        let whole = controller.open_briefs.get(&place).copied();
        let header = FoldRow {
            action: ThreadAction::Brief(place.clone()),
            glyph: "file",
            text: agent::single_line_excerpt(text, 120)
                .map_or_else(|| label.to_owned(), |excerpt| format!("{label} · {excerpt}")),
            open: whole.is_some(),
            running: false,
            focus_composer,
        };
        let col = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(self.fold_row(header, scroll, p, window, cx));
        let Some(whole) = whole else {
            return col;
        };
        let start = agent::brief_start(text);
        let shown = start.as_deref().filter(|_| !whole).unwrap_or(text);
        let fill = style::block_fill(p);
        let mut within = p;
        within.canvas = fill;
        within.surface = p.canvas;
        let blocks = markdown::answer_part(shown, &mut None);
        let body = div()
            .w_full()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(fill))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(answer_blocks(&scope, blocks, within, &self.code_view(cx), sel))
            .children(note.map(|note| {
                div()
                    .id(SharedString::from(format!("{scope}-note")))
                    .role(Role::Label)
                    .aria_label(note)
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(17.))
                    .text_color(rgb(p.muted))
                    .child(note)
            }));
        let toggle = start.is_some().then(|| {
            let action = ThreadAction::BriefWhole(place);
            div()
                .flex()
                .child(self.whole_toggle((whole, action, focus_composer), scroll, p, window, cx))
        });
        col.child(
            div()
                .w_full()
                .pl(px(22.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(body)
                .children(toggle),
        )
    }

    fn thought_row(
        &self,
        controller: &AgentRenderSnapshot,
        turn: u64,
        thought: &agent::Thought,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (p, sel) = (view.palette, view.sel);
        let thread = controller.state.thread();
        let open = controller.expanded_thoughts.contains(&thought.id);
        let header = FoldRow {
            action: ThreadAction::Thought(thought.id.clone()),
            glyph: "brain",
            text: thought.headline(),
            open,
            running: false,
            focus_composer: true,
        };
        let mut col = div().w_full().flex().flex_col().gap(px(4.)).child(self.fold_row(
            header,
            &view.reading.handle,
            p,
            window,
            cx,
        ));
        if open {
            let scope = format!("thought-body:{}", thought.id);
            col = col.child(
                div()
                    .w_full()
                    .pl(px(22.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .w_full()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(style::RADIUS_S))
                            .bg(rgb(style::block_fill(p)))
                            .text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(18.))
                            .text_color(rgb(p.muted))
                            .child(super::markdown_view::thought_text(&scope, &thought.text, p, sel)),
                    )
                    .when_some(
                        thought.next_offset().and_then(|_| thread.map(str::to_owned)),
                        |body, thread_id| {
                            body.child(div().flex().child(self.evidence_action(
                                ThreadAction::ReadThought {
                                    thread: thread_id,
                                    turn,
                                    thought: thought.id.clone(),
                                },
                                "Read more".into(),
                                controller.state.connected(),
                                p,
                                cx,
                            )))
                        },
                    ),
            );
        }
        col
    }

    fn work_burst_row(
        &self,
        controller: &AgentRenderSnapshot,
        scope: WorkScope<'_>,
        (key, entries): (&str, &[agent::WorkEntry<'_>]),
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = view.palette;
        let turn = scope.turn;
        let (burst_icon, summary, running) = turn.burst_summary(entries, scope.subagent_id());
        let open = if scope.subagent.is_none() && controller.opened_turns.contains(&turn.turn) {
            !controller.collapsed_bursts.contains(key)
        } else {
            controller.expanded_bursts.contains(key)
        };
        let header = FoldRow {
            action: ThreadAction::WorkBurst(key.to_owned()),
            glyph: burst_icon.asset(),
            text: summary,
            open,
            running,
            focus_composer: scope.focus_composer,
        };
        let mut col = div().w_full().flex().flex_col().gap(px(4.)).child(self.fold_row(
            header,
            &view.reading.handle,
            p,
            window,
            cx,
        ));
        if open {
            let mut list = div().w_full().pl(px(20.)).flex().flex_col().gap(px(4.));
            for entry in entries {
                list = list.child(match entry {
                    agent::WorkEntry::Thought(thought) => {
                        self.thought_row(controller, turn.turn, thought, view, window, cx)
                    }
                    agent::WorkEntry::Act(act) => self.act_row(controller, scope, act, view, window, cx),
                });
            }
            col = col.child(list);
        }
        let run = ViewedRun {
            thread: controller.state.thread(),
            place: scope.place(),
            pictures: turn.work_pictures(scope.subagent, entries.iter().filter_map(|entry| entry.act())),
        };
        col.children(self.viewed_images_row(&run, &view.reading.handle, p, window, cx))
    }

    pub(super) fn work_item(
        &self,
        controller: &AgentRenderSnapshot,
        scope: WorkScope<'_>,
        item: &agent::TimelineItem<'_>,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (p, scroll) = (view.palette, &view.reading.handle);
        Some(match item {
            agent::TimelineItem::Compaction(c) if c.state == CompactionState::InProgress => live_compaction_row(
                &self.frame,
                format!("compaction:{}", c.id),
                c.label(view.now),
                view.shimmer_phase,
                scope.shimmer_area(),
                p,
            )
            .into_any_element(),
            agent::TimelineItem::Compaction(c) => compaction_row(&c.state, p).into_any_element(),
            agent::TimelineItem::ThreadSearch(id, title, detail) => {
                search_receipt(id, title, detail, p).into_any_element()
            }
            agent::TimelineItem::InspectViewer(id, presentation) => self
                .viewer_offer(id, presentation.clone(), scroll, p, window, cx)
                .into_any_element(),
            agent::TimelineItem::Recording(id, recording) => self
                .recording_offer(id, recording, scroll, p, window, cx)
                .into_any_element(),
            agent::TimelineItem::GeneratedImage(card) => self
                .generated_image(self.connected_thread(&controller.state), card, scroll, p, window, cx)
                .into_any_element(),
            agent::TimelineItem::Thought(thought) => self
                .thought_row(controller, scope.turn.turn, thought, view, window, cx)
                .into_any_element(),
            agent::TimelineItem::WorkBurst { key, entries } => self
                .work_burst_row(controller, scope, (key, entries), view, window, cx)
                .into_any_element(),
            agent::TimelineItem::Prompt { .. }
            | agent::TimelineItem::Subagent(_)
            | agent::TimelineItem::TaskGroup(_)
            | agent::TimelineItem::Prose(_)
            | agent::TimelineItem::Steer(_)
            | agent::TimelineItem::Told(_) => return None,
        })
    }

    pub(super) fn inline_subagent_row(
        &self,
        controller: &AgentRenderSnapshot,
        turn: &agent::Turn,
        sub: &agent::Subagent,
        view: &TurnView<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (now, p) = (view.now, view.palette);
        let selected = controller.open_subagent.as_deref() == Some(sub.id.as_str());
        let action = ThreadAction::Subagent(sub.id.clone());
        let mark = turn_harness_mark(&controller.state, controller.state.instances(), turn.turn);
        let (control, row) = subagent_row("subagent", turn, sub, mark, now, p, cx);
        row.aria_expanded(selected)
            .tab_index(0)
            .focus(style::button_focus(p))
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
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .child(tracked(&self.frame, control, true))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .map(|button| Self::turn_button(button, action, false, cx))
    }

    /// One turn: what the person said, what the Agent did, and what it said.
    pub(super) fn turn(
        &self,
        controller: &AgentRenderSnapshot,
        turn: &agent::Turn,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let TurnView {
            reading,
            log_size: _,
            short,
            compact,
            now,
            palette: p,
            sel,
            shimmer_phase,
        } = *view;
        let branch = |row: Div, message: ForkMessage, window: &mut Window, cx: &mut Context<Self>| {
            self.branch_message(controller, (turn, message), row, view, window, cx)
        };
        let steer_row = |scope: &str, steer: &agent::types::Steer, window: &mut Window, cx: &mut Context<Self>| {
            let Some(index) = turn.steered.iter().position(|s| std::ptr::eq(s, steer)) else {
                return self.steered_message_block(
                    controller,
                    SteerRow {
                        point: None,
                        scope,
                        steer,
                        unread: turn.has_yet_to_read(steer),
                    },
                    view,
                    window,
                    cx,
                );
            };
            let point = ForkPoint {
                turn: turn.turn,
                message: ForkMessage::Steer(index as u32),
            };
            sel.mark_message(scope, controller.state.thread(), point);
            let row = self.steered_message_block(
                controller,
                SteerRow {
                    point: Some(point),
                    scope,
                    steer,
                    unread: turn.has_yet_to_read(steer),
                },
                view,
                window,
                cx,
            );
            branch(row, ForkMessage::Steer(index as u32), window, cx)
        };
        let work_scope = WorkScope::of_turn(turn);
        let working = matches!(turn.state, agent::TurnState::Working);
        let assignment = controller.state.is_assignment(turn);
        let is_brief = assignment && !(turn.from_task || turn.from_harness || turn.from_wait);
        let short_brief = short && assignment;
        let mut turn_col = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(if short_brief { 8. } else { 12. }));
        if turn.from_task {
            turn_col = turn_col
                .when(
                    controller.state.turns().first().is_some_and(|t| t.turn != turn.turn),
                    |d| d.mt(px(-10.)),
                )
                .child(result_heading(&turn.message, p));
        } else if turn.from_harness {
            if let Some(heading) = harness_heading(&turn.message) {
                turn_col = turn_col.child(
                    div()
                        .w_full()
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child(heading.to_owned()),
                );
            }
        } else if turn.from_wait {
            // Wait-triggered turns are Lever system prompts, not user messages, so omit the user bubble.
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(div().flex_none().child(icon("clock", p.muted, 13.)))
                    .child(wait_heading(turn, crowbar_ui::time_format::current(cx))),
            );
        } else if is_brief {
            let scope = format!("assignment-{}", turn.turn);
            let point = ForkPoint {
                turn: turn.turn,
                message: ForkMessage::Message,
            };
            sel.mark_message(&scope, controller.state.thread(), point);
            let brief = Brief {
                place: BriefPlace::Turn(turn.turn),
                label: "Brief",
                text: &turn.message,
                scope,
                note: Some("You can’t recall the brief or files sent to a Model."),
                focus_composer: true,
            };
            let open = controller.open_briefs.contains_key(&brief.place);
            let row = self.brief_row(controller, brief, view, window, cx);
            let passage = saved_passage(turn.turn, view, |message| open && message == ForkMessage::Message);
            turn_col = turn_col.child(reading.message(point, row.children(passage.map(|(_, block)| block.mt(px(8.))))));
        } else {
            let thread_id = controller.state.thread().map(str::to_string);
            let labels: Vec<Option<String>> = turn.images.iter().map(|image| image.label.clone()).collect();
            let (quoted, alone) = quote_pictures(&parse_bubble_blocks(&turn.message), &labels);
            let thumbs = self.attachment_thumbnails(
                thread_id.as_deref(),
                &turn.images,
                alone..turn.images.len(),
                None,
                p,
                cx,
            );
            let in_quote = if compact { (96., 68.) } else { (160., 112.) };
            let in_quotes: Vec<Option<Div>> = quoted
                .into_iter()
                .map(|shown| {
                    self.attachment_thumbnails(thread_id.as_deref(), &turn.images, shown, Some(in_quote), p, cx)
                })
                .collect();
            let docs = self.document_chips_row(&turn.documents, p, cx);
            let delegate = turn
                .delegate
                .as_ref()
                .map(|target| Self::delegate_chip_row(&format!("turn-delegate-{}", turn.turn), target, p));
            let point = ForkPoint {
                turn: turn.turn,
                message: ForkMessage::Message,
            };
            let group_id = SharedString::from(format!("person-msg-{}", turn.turn));
            let scope = format!("turn-user-{}", turn.turn);
            sel.mark_message(&scope, controller.state.thread(), point);
            let bubble = (!turn.message.trim().is_empty() || (turn.images.is_empty() && turn.documents.is_empty()))
                .then(|| {
                    message_bubble_with(
                        &scope,
                        turn.message.clone(),
                        in_quotes,
                        !compact,
                        p,
                        &self.quote_sources(cx),
                        sel,
                    )
                });
            let footer = self.person_message_footer(
                controller,
                PersonMessageMeta {
                    point,
                    scope: &scope,
                    text: &turn.message,
                    is_cut: turn.cut_message.is_some(),
                    timestamp: turn.started,
                    prefix: None,
                    group_id: group_id.clone(),
                },
                view,
                window,
                cx,
            );
            let msg_block = div()
                .w_full()
                .group(group_id)
                .flex()
                .flex_col()
                .gap(px(4.))
                .when_some(thumbs, gpui::ParentElement::child)
                .when_some(docs, gpui::ParentElement::child)
                .when_some(delegate, gpui::ParentElement::child)
                .when_some(turn.sender.as_ref(), |col, sender| {
                    col.child(self.sender_heading(&scope, sender, &reading.handle, p, window, cx))
                })
                .when_some(bubble, gpui::ParentElement::child)
                .when_some(footer, gpui::ParentElement::child);
            turn_col = turn_col.child(branch(msg_block, ForkMessage::Message, window, cx));
        }
        let elapsed = turn.elapsed(now).map(|seconds| match seconds {
            0 if !working => "under a second".to_string(),
            seconds => agent::format_elapsed(seconds),
        });
        let shares = turn_shares(turn);
        let has_context_or_shares = !shares.is_empty();
        let context_open = has_context_or_shares && controller.expanded_context.contains(&turn.turn);
        let context_label = if compact || working {
            match shares.len() {
                0 => None,
                n => Some(format!("{n} shared")),
            }
        } else {
            let owned: Vec<agent::ShareAudit> = shares.iter().copied().cloned().collect();
            agent::format_shares_summary(&owned)
        };
        let context_toggle = context_label
            .map(|label| self.compact_toggle(label, context_open, ThreadAction::Context(turn.turn), p.muted, p, cx));
        if let Some(ct) = context_toggle {
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .child(self.reveal_thread_button(ct, window, cx)),
            );
        }
        let warns = |note: &&agent::types::Note| note.told.is_none() && !note.progress;
        for (note_ix, note) in turn.notes.iter().filter(warns).enumerate() {
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(style::RADIUS_M))
                    .bg(rgb(style::mix(p.canvas, p.warning(), 0.09)))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().flex_none().pt(px(2.)).child(icon("alert", p.warning(), 16.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(p.interface.px(style::UI))
                            .line_height(p.interface.line(20.))
                            .text_color(rgb(p.text))
                            .child(sel.selectable_plain(
                                &format!("turn-note-{}-{note_ix}", turn.turn),
                                note.text.clone(),
                                "",
                            )),
                    ),
            );
        }
        if has_context_or_shares && context_open {
            let mut lines = div().w_full().pl(px(12.)).flex().flex_col();
            for audit in &shares {
                lines = lines.child(
                    div()
                        .font(literal_font(p.mono))
                        .text_size(p.mono.px(style::META))
                        .line_height(p.mono.line(17.))
                        .text_color(rgb(p.muted))
                        .child(agent::format_share_audit_line(audit)),
                );
            }
            turn_col = turn_col.child(lines);
        }

        let live_footer = {
            let rows = self.live_rows().borrow();
            turn.live_footer_without(|act| rows.holds(turn, None, act) && !controller.expanded_acts.contains(&act.id))
        };
        let ask = live_footer
            .as_ref()
            .and_then(|_| self.expanded_turn_ask(controller, turn));
        let requested = match ask {
            Some(agent::PendingAskKind::Request { request, .. }) => turn.act_in_request(request),
            _ => None,
        };
        let timeline = turn.timeline_settled(live_footer.as_ref(), requested);
        let latest = live_footer.as_ref().and_then(|footer| footer.act);
        let (timeline, other_commands) = turn.split_unconfirmed(&timeline, latest, None);
        if turn.is_background_compaction()
            && !timeline
                .iter()
                .any(|item| matches!(item, agent::TimelineItem::Compaction(_)))
        {
            if working {
                let label = elapsed
                    .as_deref()
                    .map_or_else(|| "Compacting…".into(), |e| format!("Compacting for {e}"));
                turn_col = turn_col.child(live_compaction_row(
                    &self.frame,
                    format!("bg-compaction:{}", turn.turn),
                    label,
                    shimmer_phase,
                    ShimmerArea::Thread,
                    p,
                ));
            } else {
                turn_col = turn_col.child(compaction_row(&agent::compaction_state_for_turn(&turn.state), p));
            }
        }

        let subagent_working = turn.subagents.iter().any(|s| s.state.is_working());
        let is_active_req = |req: &agent::Request| {
            matches!(
                agent::request_view(&turn.state, req),
                agent::RequestView::Waiting | agent::RequestView::Sending(_)
            )
        };
        let is_active_share = |req: &agent::ShareRequest| {
            matches!(
                agent::share_request_view(&turn.state, req),
                agent::RequestView::Waiting | agent::RequestView::Sending(_)
            )
        };
        let last_work_end = work_end(timeline);
        let has_trailing_answer = has_prose(&timeline[last_work_end..]);
        let completed_reply = matches!(turn.state, agent::TurnState::Done) && turn.ended.is_some();
        let last_prose = timeline
            .iter()
            .rposition(|item| matches!(item, agent::TimelineItem::Prose(_)));

        let mut fence = None;
        let videos = VideoView {
            videos: turn.reply_videos(),
            thread: self.connected_thread(&controller.state),
            scroll: &reading.handle,
        };
        let mut prose_idx = 0usize;
        let emit_requests_and_answer_heading = |mut col: Div, window: &mut Window, cx: &mut Context<Self>| -> Div {
            if !working && subagent_working {
                col = col.child(if self.reachable {
                    self.turn_status("Subagent working…", p.focus, false, p)
                } else {
                    self.turn_status("Paused", p.muted, false, p)
                });
            }
            let place = RecordPlace {
                controller,
                turn_state: &turn.state,
                scroll: &reading.handle,
                sel,
                focus_composer: work_scope.focus_composer,
                names_subagent: true,
                palette: p,
            };
            let mut settled = Settled::default();
            for req in turn.requests.iter().filter(|req| !is_active_req(req)) {
                if req.chooses_thread() {
                    settled.push(self.thread_choice_receipt(controller, turn, req, p, cx));
                    continue;
                }
                if req.suggests_note() {
                    settled.push(self.note_receipt(controller, turn, req, p));
                    continue;
                }
                let folded = request_in_act(turn, req);
                if !folded {
                    let sub_title = req
                        .subagent
                        .as_deref()
                        .and_then(|sid| turn.subagents.iter().find(|s| s.id == sid).map(|s| s.title.as_str()));
                    match self.question_record(req, sub_title, &place, window, cx) {
                        Some(record) => settled.record(record),
                        None => settled.push(self.request_card(&turn.state, req, sub_title, p)),
                    }
                }
            }
            col = col.children(settled.finish());
            for req in turn.share_requests.iter().filter(|req| !is_active_share(req)) {
                col = col.child(Self::share_request_card(turn, req, p));
            }
            if !working && has_trailing_answer && (assignment || controller.state.task_parent().is_some()) {
                let heading = controller.answer_name(turn);
                col = col.child(
                    div()
                        .w_full()
                        .mb(px(-6.))
                        .text_size(p.interface.px(style::SMALL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(format!("{heading} · Turn {}", turn.turn)),
                );
            }
            col
        };

        for (item_ix, item) in timeline.iter().enumerate() {
            if item_ix == last_work_end {
                turn_col = emit_requests_and_answer_heading(turn_col, window, cx);
            }
            let row = match item {
                agent::TimelineItem::Subagent(sub) => div()
                    .w_full()
                    .when(sub.parent.is_some(), |row| row.pl(px(16.)))
                    .child(self.inline_subagent_row(controller, turn, sub, view, cx))
                    .into_any_element(),
                agent::TimelineItem::TaskGroup(group) => self
                    .inline_task_group(
                        tasks::TaskRows {
                            controller,
                            parent: &controller.state,
                            palette: p,
                            now,
                        },
                        group,
                        window,
                        cx,
                    )
                    .into_any_element(),
                agent::TimelineItem::Prose(text) => {
                    let prefix = if prose_idx == 0 {
                        format!("md-{}", turn.turn)
                    } else {
                        format!("md-{}-{prose_idx}", turn.turn)
                    };
                    prose_idx += 1;
                    let point = ForkPoint {
                        turn: turn.turn,
                        message: ForkMessage::Reply,
                    };
                    sel.mark_message(&prefix, controller.state.thread(), point);
                    sel.mark_prose(&prefix, point, &turn.answer, text);
                    let part = self.reply_part(text, &mut fence, &videos, p, window, cx);
                    let answer = answer_blocks(&prefix, part, p, &self.code_view(cx), sel);
                    if completed_reply && last_prose == Some(item_ix) {
                        branch(answer, ForkMessage::Reply, window, cx).into_any_element()
                    } else {
                        answer.into_any_element()
                    }
                }
                agent::TimelineItem::Steer(steer) => {
                    steer_row(&format!("turn-steer-{}-{item_ix}", turn.turn), steer, window, cx).into_any_element()
                }
                agent::TimelineItem::Told(note) => {
                    note_row(&format!("turn-told-{}-{item_ix}", turn.turn), note, p, sel).into_any_element()
                }
                work => match self.work_item(controller, work_scope, work, view, window, cx) {
                    Some(row) => row,
                    None => continue,
                },
            };
            turn_col = turn_col.child(row);
        }
        if last_work_end == timeline.len() {
            turn_col = emit_requests_and_answer_heading(turn_col, window, cx);
        }

        let passage = saved_passage(turn.turn, view, |message| !is_brief || message != ForkMessage::Message);
        turn_col = turn_col.children(passage.map(|(point, block)| reading.message(point, block)));
        if turn.next_answer_offset().is_some()
            && controller.state.task_parent().is_some()
            && let Some(thread) = controller.state.thread()
        {
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(p.interface.px(style::SMALL))
                            .text_color(rgb(p.muted))
                            .child("Partial answer"),
                    )
                    .child(self.evidence_action(
                        ThreadAction::ReadAnswer {
                            thread: thread.into(),
                            turn: turn.turn,
                        },
                        "Read more".into(),
                        controller.state.connected(),
                        p,
                        cx,
                    )),
            );
        }
        if !working
            && let Some(summary) = turn.changes
            && summary.files > 0
            && let Some(thread) = controller.state.thread()
        {
            let action = ThreadAction::Changes {
                thread: thread.to_owned(),
                turn: turn.turn,
                file: None,
            };
            let button = self
                .button(
                    ("turn-files", turn.turn),
                    changes::label(summary),
                    action,
                    controller.state.connected(),
                    p,
                    cx,
                )
                .gap(px(6.))
                .px(px(6.))
                .text_size(p.interface.px(style::SMALL))
                .child(icon("chevron-right", p.muted, 13.));
            turn_col = turn_col.child(div().flex().child(self.reveal_thread_button(button, window, cx)));
        }
        let explained = turn.failure.is_some() || turn.retry.is_some();
        let ended = match &turn.state {
            agent::TurnState::Stopped if !turn.is_background_compaction() => Some("Stopped."),
            agent::TurnState::Interrupted if !turn.is_background_compaction() && !explained => Some("Interrupted."),
            _ => None,
        };
        if let Some(ended) = ended {
            turn_col = turn_col.child(
                div()
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(ended),
            );
        }
        if matches!(turn.state, agent::TurnState::Failed(_)) || turn.state == agent::TurnState::Interrupted && explained
        {
            turn_col = turn_col.child(self.unanswered_turn(controller, turn, view, window, cx));
        }
        for note in turn.notes.iter().filter(|note| note.progress) {
            turn_col = turn_col.child(note_row(&format!("turn-progress-{}", note.id), note, p, sel));
        }
        if let Some(mut footer) = live_footer {
            footer.act = footer
                .act
                .filter(|act| requested.is_none_or(|shown| shown.id != act.id));
            let progress = LiveProgress {
                replying: has_trailing_answer && footer.held.is_empty(),
                footer,
                other_commands,
            };
            let shown = progress.rows();
            let room = self.live_rows().borrow_mut().room(turn, None, shown, progress.replying);
            if ask.is_none() || shown > 0 {
                turn_col =
                    turn_col.child(self.live_active_footer(controller, work_scope, (progress, room), view, window, cx));
            } else if self.reachable
                && !short
                && turn.requests.iter().any(|req| {
                    req.kind == "command" && agent::request_view(&turn.state, req) == agent::RequestView::Waiting
                })
            {
                let label = "Waiting for permission";
                let status = self
                    .turn_status(label.to_owned(), p.warning(), true, p)
                    .id(("waiting-for-permission", turn.turn))
                    .role(Role::Status)
                    .aria_label(label);
                let open = !controller.collapsed_live_footers.contains(&turn.turn);
                turn_col = turn_col.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(self.progress_row(status, turn, view, window, cx))
                        .children((open && room > 0).then(|| live_rows(room, 0, p))),
                );
            }
        }
        for queued in &turn.queued {
            use crowbar_protocol::lever::QueuedState;
            let (status, ink) = match queued.state {
                QueuedState::Queued if controller.state.queue_waits_for_person() => (
                    if controller.state.retry_turn().is_some() {
                        "Waiting, because the last turn did not finish. Retry it or send another message."
                    } else {
                        "Waiting, because the last turn did not finish. Send another message to go on."
                    },
                    p.muted,
                ),
                QueuedState::Queued => ("Queued for a later turn", p.muted),
                QueuedState::Steering | QueuedState::Confirming => (READ_AFTER_STEP, p.muted),
                QueuedState::Going => ("Starting a new turn…", p.muted),
                QueuedState::Uncertain => ("Delivery uncertain. Lever won't resend this message.", p.warning()),
                QueuedState::Dropped => ("Not sent. The turn was stopped.", p.muted),
                QueuedState::Sent | QueuedState::Removed => continue,
                QueuedState::Other(_) => ("Delivery status unavailable", p.warning()),
            };
            let mut note = div().max_w_full().flex().items_center().gap(px(8.)).child(
                div()
                    .id(SharedString::from(format!("queued-status-{}", queued.id)))
                    .role(Role::Status)
                    .aria_label(status)
                    .min_w_0()
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(ink))
                    .text_align(TextAlign::Right)
                    .child(status),
            );
            if queued.state == QueuedState::Queued {
                let connected = controller.state.connected();
                let tip = if connected {
                    "Remove this message from the queue"
                } else {
                    "Waiting for the Agent to reconnect"
                };
                note = note.child(
                    self.button(
                        SharedString::from(format!("unqueue-{}", queued.id)),
                        "Take back",
                        ThreadAction::Unqueue(queued.id.clone()),
                        connected,
                        p,
                        cx,
                    )
                    .flex_none()
                    .aria_description(tip)
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into()),
                );
            }
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(6.))
                    .when_some(
                        self.attachment_thumbnails_row(controller.state.thread(), &queued.images, p, cx),
                        |col, thumbs| col.child(div().w_full().opacity(0.75).child(thumbs)),
                    )
                    .when_some(self.document_chips_row(&queued.documents, p, cx), |col, docs| {
                        col.child(div().w_full().opacity(0.75).child(docs))
                    })
                    .when_some(queued.delegate.as_ref(), |col, target| {
                        col.child(div().w_full().opacity(0.75).child(Self::delegate_chip_row(
                            &format!("turn-queued-delegate-{}", queued.id),
                            target,
                            p,
                        )))
                    })
                    .when_some(queued.sender.as_ref(), |col, sender| {
                        col.child(self.sender_heading(
                            &format!("turn-queued-{}", queued.id),
                            sender,
                            &reading.handle,
                            p,
                            window,
                            cx,
                        ))
                    })
                    .when(
                        !queued.text.trim().is_empty() || (queued.images.is_empty() && queued.documents.is_empty()),
                        |col| {
                            col.child(div().w_full().opacity(0.75).child(message_bubble(
                                &format!("turn-queued-{}", queued.id),
                                queued.text.clone(),
                                p,
                                &self.quote_sources(cx),
                                sel,
                            )))
                        },
                    )
                    .child(note),
            );
        }
        if !working
            && controller
                .state
                .turns()
                .last()
                .is_some_and(|last| last.turn == turn.turn)
            && let Some(detail) = self.task_evidence(controller, short, p, cx)
        {
            turn_col = turn_col.child(detail);
        }
        turn_col
    }

    fn person_message_footer(
        &self,
        controller: &AgentRenderSnapshot,
        meta: PersonMessageMeta<'_>,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let PersonMessageMeta {
            point,
            scope,
            text,
            is_cut,
            timestamp,
            prefix,
            group_id,
        } = meta;
        let p = view.palette;
        let state = &controller.state;
        let time_label =
            timestamp.and_then(|at| format_message_time(at, view.now, crowbar_ui::time_format::current(cx)));
        let has_text = !text.trim().is_empty();
        let source = forks::message_source(controller);
        let edit_enabled = source.is_some_and(|(_, enabled)| enabled);
        let copy_enabled = !is_cut || state.connected();
        let link_url = state.thread().and_then(|thread| message_link(thread, point));
        if prefix.is_none() && time_label.is_none() && source.is_none() && !has_text && link_url.is_none() {
            return None;
        }
        let point_key = match point.message {
            ForkMessage::Message => format!("{}", point.turn),
            ForkMessage::Steer(index) => format!("{}:steer-{index}", point.turn),
            ForkMessage::Reply => format!("{}:reply", point.turn),
        };
        let thread_tag = state.thread().unwrap_or("");
        let mut row = div().w_full().flex().items_center().justify_end().gap(px(2.));
        let selecting = view.sel.active.is_some_and(|s| s.scope == scope && !s.is_empty());
        let side = px(24.);
        let slot = |button: Stateful<Div>| {
            if selecting {
                div().flex_none().size(side).into_any_element()
            } else {
                button.into_any_element()
            }
        };
        let footer_button = |id: String,
                             glyph: &'static str,
                             label: &'static str,
                             enabled: bool,
                             pinned: bool,
                             glyph_color: u32,
                             group: SharedString| {
            let hover_opacity = if enabled { 1. } else { 0.35 };
            let base = div()
                .id(SharedString::from(id.clone()))
                .role(Role::Button)
                .aria_label(label)
                .aria_disabled(!enabled)
                .relative()
                .flex_none()
                .size(side)
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(transparent_black())
                .when(!pinned, |d| {
                    d.opacity(0.).group_hover(group, move |s| s.opacity(hover_opacity))
                })
                .when(enabled, |d| {
                    d.cursor_pointer().hover(move |s| s.bg(rgb(style::hover_fill(p))))
                })
                .child(icon(glyph, glyph_color, 14.))
                .child(self.thread_control(id))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            crate::ui::hint(base, label.to_string(), p)
        };
        if has_text && let Some((current, _)) = source {
            let id = format!("message-edit:{point_key}");
            let thread = current.thread.clone();
            let edit = footer_button(
                id,
                "pencil",
                if edit_enabled {
                    "Edit in fork"
                } else {
                    "Edit in fork unavailable right now"
                },
                edit_enabled,
                false,
                p.muted,
                group_id.clone(),
            )
            .on_click(cx.listener(move |this, _, w, cx| {
                if edit_enabled {
                    cx.stop_propagation();
                    this.action(
                        ThreadAction::EditMessage {
                            thread: thread.clone(),
                            point,
                        },
                        w,
                        cx,
                    );
                }
            }));
            row = row.child(slot(edit));
        }
        if has_text {
            let control_id = format!("message-copy:{point_key}");
            let feedback_id = format!("message-copy:{thread_tag}:{point_key}");
            let copied = self.is_copied(&feedback_id);
            let glyph_color = if copied {
                crowbar_theme::ensure_contrast(p.success(), p.canvas, 3.0)
            } else {
                p.muted
            };
            let thread_for_cut = state.thread().map(str::to_owned);
            let body = text.to_string();
            let copy = footer_button(
                control_id,
                if copied { "check" } else { "copy" },
                if copied { "Copied" } else { "Copy message" },
                copy_enabled,
                copied,
                glyph_color,
                group_id.clone(),
            )
            .on_click(cx.listener(move |this, _, w, cx| {
                if !copy_enabled {
                    return;
                }
                cx.stop_propagation();
                if is_cut && let Some(thread) = thread_for_cut.clone() {
                    this.action(ThreadAction::CopyMessage { thread, point }, w, cx);
                } else {
                    this.copy_code(feedback_id.clone(), body.clone(), cx);
                }
            }));
            row = row.child(slot(copy));
        }
        if let Some(url) = link_url {
            let control_id = format!("message-link:{point_key}");
            let feedback_id = format!("message-link:{thread_tag}:{point_key}");
            let copied = self.is_copied(&feedback_id);
            let glyph_color = if copied {
                crowbar_theme::ensure_contrast(p.success(), p.canvas, 3.0)
            } else {
                p.muted
            };
            let link = footer_button(
                control_id,
                if copied { "check" } else { "link" },
                if copied { "Link copied" } else { "Copy link" },
                true,
                copied,
                glyph_color,
                group_id,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.copy_code(feedback_id.clone(), url.clone(), cx);
            }));
            row = row.child(slot(link));
        }
        if let Some(source) = source {
            row = row.child(self.message_menu_button(source, point, view, window, cx));
        }
        let meta_text = match (prefix, time_label) {
            (Some(note), Some(time)) => Some(format!("{note} · {time}")),
            (Some(note), None) => Some(note.to_string()),
            (None, Some(time)) => Some(time),
            (None, None) => None,
        };
        if let Some(meta) = meta_text {
            row = row.child(
                div()
                    .debug_selector(move || format!("message-time-{point_key}"))
                    .min_w_0()
                    .text_align(TextAlign::Right)
                    .pl(px(4.))
                    .text_size(p.interface.px(style::META))
                    .line_height(p.interface.line(16.))
                    .text_color(rgb(p.muted))
                    .child(meta),
            );
        }
        Some(row)
    }

    fn steered_message_block(
        &self,
        controller: &AgentRenderSnapshot,
        item: SteerRow<'_>,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let SteerRow {
            point,
            scope,
            steer,
            unread,
        } = item;
        let when = if unread {
            "To be read after this step"
        } else {
            "Sent while the Agent worked"
        };
        let p = view.palette;
        let sel = view.sel;
        let thread_id = controller.state.thread();
        let group_id = SharedString::from(format!("person-steer-{scope}"));
        let mut col = div().w_full().group(group_id.clone()).flex().flex_col().gap(px(4.));
        if let Some(thumbs) = self.attachment_thumbnails_row(thread_id, &steer.images, p, cx) {
            col = col.child(thumbs);
        }
        if let Some(docs) = self.document_chips_row(&steer.documents, p, cx) {
            col = col.child(docs);
        }
        if let Some(sender) = &steer.sender {
            col = col.child(self.sender_heading(scope, sender, &view.reading.handle, p, window, cx));
        }
        if !steer.text.trim().is_empty() || (steer.images.is_empty() && steer.documents.is_empty()) {
            col = col.child(message_bubble(
                scope,
                steer.text.clone(),
                p,
                &self.quote_sources(cx),
                sel,
            ));
        }
        if let Some(point) = point
            && let Some(footer) = self.person_message_footer(
                controller,
                PersonMessageMeta {
                    point,
                    scope,
                    text: &steer.text,
                    is_cut: false,
                    timestamp: steer.created_at,
                    prefix: Some(when),
                    group_id,
                },
                view,
                window,
                cx,
            )
        {
            col = col.child(footer);
        } else {
            col = col.child(
                div()
                    .w_full()
                    .flex()
                    .justify_end()
                    .text_size(p.interface.px(style::META))
                    .text_color(rgb(p.muted))
                    .child(when),
            );
        }
        col
    }

    fn attachment_thumbnails_row(
        &self,
        thread_id: Option<&str>,
        images: &[agent::ImageAttachmentWire],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        self.attachment_thumbnails(thread_id, images, 0..images.len(), None, p, cx)
    }

    /// Some of a message's pictures in a row: the ones sent on their own
    /// over its bubble, or a quote's own inside it. Each opens full size
    /// among all the message's pictures.
    fn attachment_thumbnails(
        &self,
        thread_id: Option<&str>,
        images: &[agent::ImageAttachmentWire],
        shown: std::ops::Range<usize>,
        in_quote: Option<(f32, f32)>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if shown.is_empty() {
            return None;
        }
        let all_images = images.to_vec();
        let (size, radius) = match in_quote {
            Some(size) => (size, style::RADIUS_S),
            None => ((132., 92.), style::RADIUS_M),
        };
        let in_quote = in_quote.is_some();
        let mut row = div()
            .w_full()
            .flex()
            .flex_wrap()
            .gap(px(if in_quote { 6. } else { 8. }))
            .when(!in_quote, gpui::Styled::justify_end);
        for idx in shown {
            let att = &images[idx];
            let render = att
                .thumbnail_base64
                .as_deref()
                .and_then(|b64| self.cached_thumbnail_shaped(&format!("att-{}", att.id), b64, size));
            let images_for_lb = all_images.clone();
            let thread_clone = thread_id.map(str::to_string);
            let card = div()
                .id(SharedString::from(format!("turn-img-{}", att.id)))
                .relative()
                .flex_none()
                .w(px(size.0))
                .h(px(size.1))
                .rounded(px(radius))
                .bg(rgb(p.surface))
                .cursor_pointer()
                .hover(|s| s.opacity(0.9))
                .on_click(cx.listener(move |this, _, w, cx| {
                    if let Some(tid) = thread_clone.clone() {
                        this.open_lightbox_attachments(&tid, &images_for_lb, idx, w, cx);
                    }
                }))
                .when_some(render, |el, r| {
                    el.child(img(r).size_full().rounded(px(radius)).object_fit(ObjectFit::Fill))
                })
                .child(style::picture_edge(p, radius));
            row = row.child(card);
        }
        Some(row)
    }

    fn document_chips_row(
        &self,
        documents: &[agent::DocumentAttachmentWire],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if documents.is_empty() {
            return None;
        }
        let hover_bg = style::hover_fill(p);
        let mut row = div().w_full().flex().flex_wrap().justify_end().gap(px(6.));
        for doc in documents {
            let open_path = doc.path.clone();
            let size_text = crate::composer_attachments::format_byte_size(doc.size);
            let chip = div()
                .id(SharedString::from(format!("turn-doc-{}", doc.id)))
                .h(p.grow(28.))
                .px(px(10.))
                .rounded(px(style::RADIUS_S))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(transparent_black())
                .flex()
                .items_center()
                .gap(px(6.))
                .when(open_path.is_some(), |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.border_color(rgb(p.accent)).bg(rgb(hover_bg)))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if let Some(path) = open_path.clone() {
                                this.dispatch_intent(AgentIntent::OpenDocument(path), w, cx);
                            }
                        }))
                })
                .child(div().flex_none().child(icon("file", p.muted, 13.)))
                .child(
                    div()
                        .max_w(p.grow(220.))
                        .text_ellipsis()
                        .text_size(p.interface.px(style::SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.text))
                        .child(doc.name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(p.interface.px(style::META))
                        .text_color(rgb(p.muted))
                        .child(size_text),
                );
            row = row.child(chip);
        }
        Some(row)
    }

    fn delegate_chip_row(id: &str, delegate: &crowbar_protocol::lever::TurnDelegate, p: Palette) -> Div {
        let label = delegate.label();
        let description = delegate
            .saved
            .as_ref()
            .map_or_else(|| delegate.access.description().to_owned(), |choice| choice.details());
        let bg = style::mix(p.surface, p.focus, 0.12);
        let border = style::mix(p.line, p.focus, 0.45);
        div().w_full().flex().justify_end().child(
            div()
                .id(SharedString::from(id.to_owned()))
                .role(Role::Label)
                .aria_label(format!("Delegation target: {label}"))
                .aria_description(description.clone())
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(description.clone(), p)).into())
                .h(p.grow(26.))
                .px(px(10.))
                .rounded(px(style::RADIUS_S))
                .bg(rgb(bg))
                .border_1()
                .border_color(rgb(border))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().flex_none().child(icon("robot", p.focus, 13.)))
                .child(
                    div()
                        .flex_none()
                        .text_size(p.interface.px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.focus))
                        .child(if delegate.saved.is_some() { "Chosen" } else { "Delegate" }),
                )
                .child(
                    div()
                        .max_w(p.grow(280.))
                        .text_ellipsis()
                        .text_size(p.interface.px(style::SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.text))
                        .child(label),
                ),
        )
    }

    pub(super) fn move_divider_committed(
        &self,
        state: &agent::AgentState,
        moved: &agent::ThreadMoveWire,
        p: Palette,
    ) -> Stateful<Div> {
        let from_mark = rows::move_endpoint_mark(
            &moved.from_instance,
            &moved.from_harness_name,
            moved.from_kind,
            moved.from_accent.as_deref(),
            state.instances(),
        );
        let to_mark = rows::move_endpoint_mark(
            &moved.to_instance,
            &moved.to_harness_name,
            moved.to_kind,
            moved.to_accent.as_deref(),
            state.instances(),
        );
        let from_model = moved
            .from_model
            .as_deref()
            .filter(|m| !m.trim().is_empty())
            .map(|m| state.model_label_for(Some(&moved.from_instance), m));
        let to_model = moved
            .to_model
            .as_deref()
            .filter(|m| !m.trim().is_empty())
            .map(|m| state.model_label_for(Some(&moved.to_instance), m));
        let mode_label = moved
            .mode_changed_to
            .as_deref()
            .filter(|m| !m.trim().is_empty())
            .map(|m| agent::mode_name(m, state.modes()));
        let key = format!("turn-{}", moved.turn);
        move_divider(
            MoveDividerSpec {
                key,
                pending_note: None,
                failed: moved.failed,
                error: moved.error.as_deref(),
                from_mark,
                from_model,
                to_mark,
                to_model,
                mode_label,
            },
            p,
        )
    }

    pub(super) fn move_divider_pending(
        &self,
        state: &agent::AgentState,
        pending: &agent::PendingMoveWire,
        p: Palette,
    ) -> Stateful<Div> {
        let from_mark = rows::move_endpoint_mark(
            &pending.from_instance,
            &pending.from_harness_name,
            pending.from_kind,
            pending.from_accent.as_deref(),
            state.instances(),
        );
        let to_mark = rows::move_endpoint_mark(
            &pending.to_instance,
            &pending.to_harness_name,
            pending.to_kind,
            pending.to_accent.as_deref(),
            state.instances(),
        );
        let from_model = pending
            .from_model
            .as_deref()
            .filter(|m| !m.trim().is_empty())
            .map(|m| state.model_label_for(Some(&pending.from_instance), m));
        let to_model = pending
            .to_model
            .as_deref()
            .filter(|m| !m.trim().is_empty())
            .map(|m| state.model_label_for(Some(&pending.to_instance), m));
        let mode_label = pending
            .mode_changed_to
            .as_deref()
            .filter(|m| !m.trim().is_empty())
            .map(|m| agent::mode_name(m, state.modes()));
        let source = pending.from_instance.as_str();
        let can_stay = !state.settings_locked()
            && state.picker_offers(source)
            && state.offer_models(source).is_some_and(|models| !models.is_empty())
            && state
                .instances()
                .iter()
                .any(|inst| inst.config.id == source && picker::instance_trouble(inst, true).is_none());
        let mut note = String::from("Moves on the next turn.");
        if can_stay {
            use std::fmt::Write as _;
            let _ = write!(note, " Pick a Model on {} to stay.", from_mark.name);
        }
        move_divider(
            MoveDividerSpec {
                key: "pending".into(),
                pending_note: Some(note),
                failed: false,
                error: None,
                from_mark,
                from_model,
                to_mark,
                to_model,
                mode_label,
            },
            p,
        )
    }
}

struct MoveDividerSpec<'a> {
    key: String,
    pending_note: Option<String>,
    failed: bool,
    error: Option<&'a str>,
    from_mark: rows::HarnessMark,
    from_model: Option<String>,
    to_mark: rows::HarnessMark,
    to_model: Option<String>,
    mode_label: Option<String>,
}

/// Tooltip label for one endpoint of a timeline move divider:
/// `<InstanceName> · <ModelName>`, or `<InstanceName>` when no model is recorded.
pub(crate) fn move_endpoint_tip(instance_name: &str, model_label: Option<&str>) -> String {
    match model_label.filter(|m| !m.trim().is_empty()) {
        Some(model) => format!("{instance_name} · {model}"),
        None => instance_name.to_string(),
    }
}

fn move_mode(pending: bool, failed: bool) -> &'static str {
    if failed {
        "target mode"
    } else if pending {
        "mode will change to"
    } else {
        "mode changed to"
    }
}

/// Plain-language accessible label for a timeline move divider separator.
pub(crate) fn move_divider_aria_label(
    pending: bool,
    failed: bool,
    from: (&str, Option<&str>),
    to: (&str, Option<&str>),
    mode_label: Option<&str>,
    error: Option<&str>,
) -> String {
    use std::fmt::Write as _;

    let verb = if failed {
        "Move failed"
    } else if pending {
        "Move pending"
    } else {
        "Moved"
    };
    let endpoint = |(name, model): (&str, Option<&str>)| match model.filter(|m| !m.trim().is_empty()) {
        Some(m) => format!("{name} ({m})"),
        None => name.to_string(),
    };
    let mut label = format!("{verb} from {} to {}", endpoint(from), endpoint(to));
    if let Some(mode) = mode_label.filter(|m| !m.trim().is_empty()) {
        let _ = write!(label, ", {} {mode}", move_mode(pending, failed));
    }
    if failed && let Some(err) = error.filter(|e| !e.trim().is_empty()) {
        let _ = write!(label, ": {err}");
    }
    label
}

fn move_divider(spec: MoveDividerSpec<'_>, p: Palette) -> Stateful<Div> {
    let pending = spec.pending_note.is_some();
    let (verb, symbol, heading_color) = if spec.failed {
        ("Move failed", "alert", p.danger())
    } else if pending {
        ("Move pending", "clock", style::accent_ink(p))
    } else {
        ("Moved", "swap", p.muted)
    };
    let muted_color = if spec.failed { p.danger() } else { p.muted };
    let text_color = if spec.failed { p.danger() } else { p.text };
    let endpoint_label = |mark: &rows::HarnessMark, model: Option<&str>| {
        move_endpoint_tip(&mark.name, model.map(picker::short_model_name))
    };
    let from_label = endpoint_label(&spec.from_mark, spec.from_model.as_deref());
    let to_label = endpoint_label(&spec.to_mark, spec.to_model.as_deref());
    let from_tip = move_endpoint_tip(&spec.from_mark.name, spec.from_model.as_deref());
    let to_tip = move_endpoint_tip(&spec.to_mark.name, spec.to_model.as_deref());
    let aria = move_divider_aria_label(
        pending,
        spec.failed,
        (&spec.from_mark.name, spec.from_model.as_deref()),
        (&spec.to_mark.name, spec.to_model.as_deref()),
        spec.mode_label.as_deref(),
        spec.error,
    );
    let err_tip = spec
        .failed
        .then(|| spec.error.map(str::trim).filter(|e| !e.is_empty()).map(str::to_string))
        .flatten();
    let verb_el = div()
        .id(SharedString::from(format!("move-verb-{}", spec.key)))
        .flex_none()
        .font_weight(if pending || spec.failed {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(rgb(heading_color))
        .child(verb)
        .when_some(err_tip, |el, tip| {
            el.tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
        });
    let endpoint = |side: &str, mark: &rows::HarnessMark, label: String, tip: String| {
        div()
            .id(SharedString::from(format!("move-{side}-{}", spec.key)))
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .text_color(rgb(text_color))
            .child(thread_list::harness_icon(mark, 14., p.canvas, p))
            .child(div().min_w_0().truncate().text_ellipsis_middle().child(label))
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
    };
    let heading = div()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .text_color(rgb(muted_color))
        .child(icon(symbol, heading_color, 13.))
        .child(verb_el)
        .when_some(spec.mode_label, |d, mode| {
            let change = move_mode(pending, spec.failed);
            d.child("·")
                .child(div().min_w_0().truncate().child(format!("{change} {mode}")))
        });
    div()
        .id(SharedString::from(format!("move-divider-{}", spec.key)))
        .role(Role::Splitter)
        .aria_label(aria)
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.))
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .child(heading)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(endpoint("from", &spec.from_mark, from_label, from_tip))
                .child(div().flex_none().text_color(rgb(muted_color)).child("→"))
                .child(endpoint("to", &spec.to_mark, to_label, to_tip)),
        )
        .when_some(spec.pending_note, |d, note| {
            d.aria_description(note.clone())
                .child(div().w_full().text_center().text_color(rgb(p.muted)).child(note))
        })
}
