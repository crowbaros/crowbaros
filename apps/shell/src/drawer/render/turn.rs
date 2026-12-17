// SPDX-License-Identifier: MIT
use super::super::selection::SelectionRenderCtx;
use super::markdown_view::{
    answer_blocks, answer_blocks_at, message_bubble, message_bubble_with, parse_bubble_blocks, quote_pictures,
    said_blocks,
};
use super::*;
use crowbar_protocol::lever::{ForkMessage, ForkPoint};

/// The fill of what the person said.
/// The amber YOLO mode and a root allowance show in: the theme's warning
/// colour, made to read against the canvas.
pub(crate) fn yolo_amber(p: Palette) -> u32 {
    crowbar_theme::ensure_contrast(p.warning(), p.canvas, 3.0)
}

pub(super) fn field_fill(p: Palette) -> u32 {
    if p.is_dark() {
        style::mix(p.canvas, p.surface, 0.6)
    } else {
        p.elevated()
    }
}

pub(crate) fn can_offer_send_again(reachable: bool, controller: &agent::AgentRenderSnapshot) -> bool {
    reachable
        && controller.state.can_send()
        && !controller.confirm_promotion
        && controller.pending_question.is_none()
        && controller.staged_quotes.is_empty()
        && controller.staged_images.is_empty()
        && controller.staged_documents.is_empty()
}

/// Whether a failed turn offers to send its message again: the thread's
/// newest turn, begun by the person, while a message can be sent and the
/// message box holds nothing the send would take the place of.
pub(crate) fn offers_send_again(turn: &agent::Turn, newest: bool, can_send: bool, draft: &str) -> bool {
    newest
        && can_send
        && matches!(turn.state, agent::TurnState::Failed(_))
        && !turn.from_harness
        && !turn.from_wait
        && !turn.from_task
        && turn.assignment.is_none()
        && !turn.message.trim().is_empty()
        && draft.trim().is_empty()
}

/// What the person answered each request with, by the act the request was
/// about, for the requests that no longer wait and whose act the thread
/// shows. Such a request is told in its act's row.
pub(crate) fn act_outcomes(turns: &[agent::Turn]) -> std::collections::HashMap<String, String> {
    let mut outcomes = std::collections::HashMap::new();
    for turn in turns {
        let shown = |act: &str| {
            turn.acts.iter().any(|a| a.id == act)
                || turn.subagents.iter().any(|sub| sub.acts.iter().any(|a| a.id == act))
        };
        for req in &turn.requests {
            let Some(act) = req.act.as_deref().filter(|act| shown(act)) else {
                continue;
            };
            let outcome = match agent::request_view(&turn.state, req) {
                agent::RequestView::Waiting => continue,
                agent::RequestView::Sending(name) => format!("Sending: {name}"),
                agent::RequestView::Answered(name) => name,
                agent::RequestView::Withdrawn => "Withdrawn".to_string(),
            };
            outcomes.insert(act.to_string(), outcome);
        }
    }
    outcomes
}

/// The list over the message box, unless the picker is up: one of the two
/// shows, and the picker is the one the person asked for last.
pub(crate) fn context_label(ctx: &agent::types::DesktopContext) -> String {
    if let Some(delta) = &ctx.delta {
        return match delta.change_count() {
            0 => "Desktop updated".to_string(),
            1 => "Desktop · 1 change".to_string(),
            n => format!("Desktop · {n} changes"),
        };
    }
    match ctx.windows.len() {
        0 => "Desktop · no windows".to_string(),
        1 => "Desktop · 1 window".to_string(),
        n => format!("Desktop · {n} windows"),
    }
}

/// All desktop context payloads pushed on this turn, in delivery order: the
/// turn's initial context (if any) followed by each steer's context.
pub(crate) fn turn_contexts(turn: &agent::Turn) -> Vec<(Option<usize>, &agent::types::DesktopContext)> {
    let mut out = Vec::new();
    if let Some(ctx) = turn.context.as_ref() {
        out.push((None, ctx));
    }
    for (idx, steer) in turn.steered.iter().enumerate() {
        if let Some(ctx) = steer.context.as_ref() {
            out.push((Some(idx + 1), ctx));
        }
    }
    out
}

/// Label for the turn work header's desktop context toggle across both initial
/// turn context and any steer context payloads.
pub(crate) fn turn_context_label(contexts: &[(Option<usize>, &agent::types::DesktopContext)]) -> Option<String> {
    match contexts {
        [] => None,
        [(_, ctx)] => Some(context_label(ctx)),
        many => {
            if many.iter().all(|(_, ctx)| ctx.delta.is_some()) {
                let total: usize = many
                    .iter()
                    .filter_map(|(_, ctx)| ctx.delta.as_deref())
                    .map(crowbar_protocol::lever::DesktopContextDelta::change_count)
                    .sum();
                Some(match total {
                    0 => "Desktop updated".to_string(),
                    1 => "Desktop · 1 change".to_string(),
                    n => format!("Desktop · {n} changes"),
                })
            } else {
                Some(format!("Desktop · {} updates", many.len()))
            }
        }
    }
}

/// All share audit metadata attached on this turn (initial send + steers).
pub(crate) fn turn_shares(turn: &agent::Turn) -> Vec<&agent::ShareAudit> {
    let mut out: Vec<&agent::ShareAudit> = turn.shares.iter().collect();
    for steer in &turn.steered {
        out.extend(steer.shares.iter());
    }
    out
}

/// Compact work-header toggle label for narrow drawer widths: reports share
/// counts (`Desktop · 3 windows · 3 shared`) so the pill stays right-aligned on
/// the status row without ellipsis while full details remain in the act rows.
pub(crate) fn turn_header_context_compact(
    contexts: &[(Option<usize>, &agent::types::DesktopContext)],
    shares: &[&agent::ShareAudit],
) -> Option<String> {
    let ctx = turn_context_label(contexts);
    let shared = match shares.len() {
        0 => None,
        n => Some(format!("{n} shared")),
    };
    match (ctx, shared) {
        (Some(c), Some(s)) => Some(format!("{c}  ·  {s}")),
        (Some(c), None) => Some(c),
        (None, Some(s)) => Some(s),
        (None, None) => None,
    }
}

/// Combined work-header toggle label for desktop context and attached Shares.
pub(crate) fn turn_header_context_label(
    contexts: &[(Option<usize>, &agent::types::DesktopContext)],
    shares: &[&agent::ShareAudit],
) -> Option<String> {
    let ctx = turn_context_label(contexts);
    let owned_shares: Vec<agent::ShareAudit> = shares.iter().copied().cloned().collect();
    let shared = agent::format_shares_summary(&owned_shares);
    match (ctx, shared) {
        (Some(c), Some(s)) => Some(format!("{c}  ·  {s}")),
        (Some(c), None) => Some(c),
        (None, Some(s)) => Some(s),
        (None, None) => None,
    }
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

/// A turn's acts past this many are folded but for the newest.
const ACTS_SHOWN: usize = 6;

/// How many of a turn's acts are folded away: the earliest, where there are
/// enough more than `ACTS_SHOWN` to be worth folding.
pub(crate) fn acts_folded(acts: usize, whole: bool) -> usize {
    if whole || acts <= ACTS_SHOWN + 2 {
        0
    } else {
        acts - ACTS_SHOWN
    }
}

/// The parts of a turn's work that show while its first `folded` acts are
/// folded away, each with its place in the work: every message the person
/// said into the turn, and all from the words before the first act that
/// shows.
pub(crate) fn work_shown<'a>(work: &[agent::WorkPart<'a>], folded: usize) -> Vec<(usize, agent::WorkPart<'a>)> {
    let mut first = if folded == 0 {
        0
    } else {
        work.iter()
            .enumerate()
            .filter(|(_, part)| matches!(part, agent::WorkPart::Act(_)))
            .nth(folded)
            .map_or(work.len(), |(ix, _)| ix)
    };
    if first > 0 && matches!(work[first - 1], agent::WorkPart::Said(_)) {
        first -= 1;
    }
    work.iter()
        .copied()
        .enumerate()
        .filter(|(ix, part)| *ix >= first || matches!(part, agent::WorkPart::Steered(_)))
        .collect()
}

/// A line with a dot that says how a turn stands while it is not done:
/// working, waiting for the person, or paused.
/// How one of a turn's subagents stands, as its row and the group's line
/// tell it.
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

/// The line under a group of subagents, as the counts it gives and how
/// each stands: what needs the person first, then what is still working,
/// what failed, and what ended.
pub(crate) fn subagents_line(stands: &[SubagentStands]) -> Vec<(String, SubagentStands)> {
    [
        (SubagentStands::Waiting, "waiting for you"),
        (SubagentStands::Working, "working"),
        (SubagentStands::Failed, "failed"),
        (SubagentStands::Ended, "done"),
    ]
    .into_iter()
    .filter_map(|(which, word)| {
        let count = stands.iter().filter(|s| **s == which).count();
        (count > 0).then(|| (format!("{count} {word}"), which))
    })
    .collect()
}

/// What a turn that has ended says on its status line: how it ended, how
/// long it took, and how many acts it took.
pub(crate) fn settled_status(state: &agent::TurnState, elapsed: Option<&str>, acts: Option<&str>) -> String {
    let (ended, bare) = match state {
        agent::TurnState::Stopped => ("Stopped after", "Stopped"),
        agent::TurnState::Failed(_) => ("Failed after", "Failed"),
        _ if acts.is_some() => ("Worked for", "Worked"),
        _ => ("Answered in", "Answered"),
    };
    match (elapsed, acts) {
        (Some(elapsed), Some(acts)) => format!("{ended} {elapsed}  ·  {acts}"),
        (Some(elapsed), None) => format!("{ended} {elapsed}"),
        (None, Some(acts)) => acts.to_string(),
        (None, None) => bare.to_string(),
    }
}

fn turn_status(label: String, color: u32, waiting: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(style::SMALL))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(if waiting {
            div().flex_none().child(icon("clock", color, 13.))
        } else {
            style::state_dot(color)
        })
        .child(label)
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
                        .text_size(px(style::UI))
                        .line_height(px(20.))
                        .text_color(rgb(p.text))
                        .child(content),
                )
                .when_some(action, gpui::ParentElement::child),
        )
}

/// Per-frame rendering parameters passed into [`AgentSurface::turn`].
pub(super) struct TurnView<'a> {
    pub(super) reading: &'a super::super::reading::Reading,
    pub(super) short: bool,
    pub(super) compact: bool,
    pub(super) now: i64,
    pub(super) palette: Palette,
    pub(super) sel: &'a SelectionRenderCtx<'a>,
}

pub(super) fn harness_heading(message: &str) -> &'static str {
    if message == "/compact" {
        "Background compaction"
    } else {
        "The Agent went on after a subagent reported"
    }
}

pub(super) fn result_heading(message: &str, p: Palette) -> Div {
    let label = crowbar_protocol::lever::task_result_heading(message);
    let (title, turn) = label
        .split_once(" for turn ")
        .map_or((label, None), |(name, n)| (name, Some(n)));
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(style::BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child(title.to_owned()),
        )
        .when_some(turn, |row, n| {
            row.child(
                div()
                    .text_size(px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(format!("·  From turn {n}")),
            )
        })
}

impl AgentSurface {
    pub(super) fn act_row(
        &self,
        controller: &AgentRenderSnapshot,
        turn_state: &agent::TurnState,
        act: &agent::Act,
        p: Palette,
        sel: &SelectionRenderCtx<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let display = agent::act_display_status(turn_state, act);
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
        let review = controller.state.task_parent().is_some();
        let running = review && display.tone == agent::ActTone::Active && !self.act_outcomes.contains_key(&act.id);
        let display_title = act.display_title();
        let mut row = div().w_full().flex().flex_col().gap(px(3.)).child(
            div()
                .id(SharedString::from(id.clone()))
                .relative()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.))
                .py(px(1.))
                .when(detail.is_some(), |r| {
                    r.cursor_pointer()
                        .child(tracked(&self.frame, id, true))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.action(toggle.clone(), w, cx);
                            w.focus(&this.input.focus_handle(cx), cx);
                        }))
                })
                .child(
                    div()
                        .flex_none()
                        .w(px(if review && act.display_kind_label().len() <= 5 {
                            48.
                        } else {
                            60.
                        }))
                        .text_size(px(if review { style::SMALL } else { style::META }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(act.display_kind_label()),
                )
                .child(
                    div()
                        .when(!running, gpui::Styled::flex_1)
                        .min_w_0()
                        .when(!(act.is_desktop_context() || act.is_share_read()), |d| {
                            d.font_family("IBM Plex Mono")
                        })
                        .text_size(px(if review { style::UI } else { style::SMALL }))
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
                                let room = if display.label == "Done" && !self.act_outcomes.contains_key(&act.id) {
                                    self.act_chars + 8
                                } else {
                                    self.act_chars
                                };
                                style::middle_ellipsis(&display_title, room)
                            },
                        ),
                )
                .children(
                    act_says(self.act_outcomes.get(&act.id).map(String::as_str), display.label)
                        .into_iter()
                        .map(|said| {
                            let (label, color, answered) = match said {
                                ActSays::Answered(outcome) => (outcome, p.muted, true),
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
                                .text_size(px(style::META))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(color))
                                .when(answered, |d| d.child(icon("check", color, 12.)))
                                .when(working, |d| d.child(style::state_dot(color)))
                                .when(!working, |d| d.child(label.to_string()))
                        }),
                ),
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
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::META))
                    .line_height(px(17.))
                    .text_color(rgb(p.muted))
                    .child(sel.selectable_plain(&detail_scope, detail_text, "")),
            );
            if long {
                row = row.child(self.toggle(
                    if whole {
                        "All of it".into()
                    } else {
                        "Show all of it".into()
                    },
                    whole,
                    ThreadAction::ActWhole(act.id.clone()),
                    p.muted,
                    p,
                    cx,
                ));
            }
        }
        row
    }

    /// A turn's subagents as one list: how many there are and how they
    /// stand, then a row for each that opens to what it was asked, did, and
    /// said.
    pub(super) fn subagents_group(
        &self,
        controller: &AgentRenderSnapshot,
        turn: &agent::Turn,
        view: &TurnView<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (now, p) = (view.now, view.palette);
        let waits_on_person = |sub: &agent::Subagent| {
            turn.requests.iter().any(|r| {
                r.subagent.as_deref() == Some(sub.id.as_str())
                    && matches!(
                        agent::request_view(&turn.state, r),
                        agent::RequestView::Waiting | agent::RequestView::Sending(_)
                    )
            })
        };
        let stands: Vec<SubagentStands> = turn
            .subagents
            .iter()
            .map(|sub| match &sub.state {
                _ if waits_on_person(sub) => SubagentStands::Waiting,
                agent::SubagentState::Working => SubagentStands::Working,
                agent::SubagentState::Failed(_) => SubagentStands::Failed,
                _ => SubagentStands::Ended,
            })
            .collect();
        let folded = controller.folded_subagent_groups.contains(&turn.turn);
        let mut group = div()
            .w_full()
            .rounded(px(style::RADIUS_M))
            .bg(rgb(style::block_fill(p)))
            .when(stands.contains(&SubagentStands::Waiting), |d| {
                d.border_1().border_color(rgb(p.warning()))
            })
            .overflow_hidden()
            .flex()
            .flex_col();
        let several = turn.subagents.len() > 1;
        if several {
            let line = subagents_line(&stands);
            let began = turn.subagents.iter().filter_map(|sub| sub.started).min();
            let ended = if stands
                .iter()
                .any(|s| matches!(s, SubagentStands::Working | SubagentStands::Waiting))
            {
                Some(now)
            } else {
                turn.subagents.iter().filter_map(|sub| sub.ended).max()
            };
            let took = began
                .zip(ended)
                .map(|(began, ended)| agent::format_elapsed(ended - began));
            let control = format!("subagents:{}", turn.turn);
            let action = ThreadAction::Subagents(turn.turn);
            group = group.child(
                div()
                    .id(SharedString::from(control.clone()))
                    .relative()
                    .w_full()
                    .px(px(12.))
                    .py(px(8.))
                    .bg(rgb(style::block_fill(p)))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    .child(disclosure_icon(!folded, p.muted))
                    .child(div().flex_none().child(icon("robot", p.muted, 16.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(style::UI))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.text))
                                    .child(format!("{} subagents", turn.subagents.len())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_x(px(6.))
                                    .text_size(px(style::META))
                                    .line_height(px(16.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .children(line.into_iter().enumerate().map(|(place, (count, stands))| {
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .when(place > 0, |d| d.child(div().text_color(rgb(p.muted)).child("·")))
                                            .child(div().text_color(rgb(stands.colour(p))).child(count))
                                    })),
                            ),
                    )
                    .when_some(took, |row, took| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(took),
                        )
                    })
                    .child(tracked(&self.frame, control, true))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.action(action.clone(), w, cx);
                        w.focus(&this.input.focus_handle(cx), cx);
                    })),
            );
        }
        if !(several && folded) {
            for (sub, stands) in turn.subagents.iter().zip(stands) {
                group = group.child(self.subagent_section(controller, sub, stands, view, cx));
            }
        }
        group
    }

    fn subagent_section(
        &self,
        controller: &AgentRenderSnapshot,
        sub: &agent::Subagent,
        stands: SubagentStands,
        view: &TurnView<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (now, p, sel) = (view.now, view.palette, view.sel);
        let open = controller.expanded_subagents.contains(&sub.id);
        let control = format!("subagent:{}", sub.id);
        let action = ThreadAction::Subagent(sub.id.clone());
        let status = match stands {
            SubagentStands::Waiting => "Waiting for you",
            SubagentStands::Working => "Working",
            _ => sub.state.label(),
        };
        let acts = match sub.acts.len() {
            0 => None,
            1 => Some("·  1 act".to_string()),
            n => Some(format!("·  {n} acts")),
        };
        let took = sub
            .started
            .zip(sub.ended.or(sub.state.is_working().then_some(now)))
            .map(|(began, ended)| agent::format_elapsed(ended - began));
        let mark = match stands {
            SubagentStands::Working | SubagentStands::Waiting => style::state_dot(stands.colour(p)).into_any_element(),
            SubagentStands::Failed => icon("alert", p.danger(), 14.).into_any_element(),
            SubagentStands::Ended => icon("check", p.muted, 14.).into_any_element(),
        };
        let mut section = div().w_full().flex().flex_col().child(
            div()
                .id(SharedString::from(control.clone()))
                .relative()
                .w_full()
                .px(px(12.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                .child(disclosure_icon(open, p.muted))
                .child(
                    div()
                        .flex_none()
                        .size(px(16.))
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
                        .child(
                            div()
                                .w_full()
                                .text_ellipsis()
                                .text_size(px(style::UI))
                                .line_height(px(18.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(p.text))
                                .child(sub.title.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(style::META))
                                .line_height(px(16.))
                                .text_color(rgb(p.muted))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(stands.colour(p)))
                                        .child(status),
                                )
                                .children(acts),
                        ),
                )
                .when_some(took, |row, took| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(px(style::SMALL))
                            .text_color(rgb(p.muted))
                            .child(took),
                    )
                })
                .child(tracked(&self.frame, control, true))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.action(action.clone(), w, cx);
                    w.focus(&this.input.focus_handle(cx), cx);
                })),
        );
        if open {
            let mut inner = div()
                .w_full()
                .px(px(12.))
                .py(px(10.))
                .bg(rgb(p.canvas))
                .flex()
                .flex_col()
                .gap(px(8.));
            let sub_turn_state = sub.state.as_turn_state();
            for (msg_ix, msg) in sub.messages.iter().filter(|m| m.role == "prompt").enumerate() {
                if !msg.text.trim().is_empty() {
                    inner = inner.child(
                        div()
                            .w_full()
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(style::RADIUS_S))
                            .bg(rgb(style::block_fill(p)))
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(style::META))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.muted))
                                    .child("Prompt"),
                            )
                            .child(
                                div()
                                    .text_size(px(style::SMALL))
                                    .line_height(px(18.))
                                    .text_color(rgb(p.muted))
                                    .child(sel.selectable_plain(
                                        &format!("sub-prompt-{}-{msg_ix}", sub.id),
                                        msg.text.clone(),
                                        "",
                                    )),
                            ),
                    );
                }
            }
            let parts = sub.parts();
            let mut fence = None;
            if !parts.work.is_empty() {
                let mut acts_col = div().w_full().flex().flex_col().gap(px(3.));
                for (part_ix, part) in parts.work.iter().enumerate() {
                    acts_col = acts_col.child(match part {
                        agent::WorkPart::Said(text) => said_blocks(
                            &format!("sub-said-{}-{part_ix}", sub.id),
                            markdown::answer_part(text, &mut fence),
                            p,
                            &self.code_view(cx),
                            sel,
                        ),
                        agent::WorkPart::Act(act) => self.act_row(controller, &sub_turn_state, act, p, sel, cx),
                        agent::WorkPart::Steered(steer) => message_bubble(
                            &format!("sub-steer-{}-{part_ix}", sub.id),
                            steer.text.clone(),
                            p,
                            &self.quote_sources(cx),
                            sel,
                        ),
                    });
                }
                inner = inner.child(acts_col);
            }
            for (idx, part) in parts.answer.iter().enumerate() {
                if let agent::AnswerPart::Text(text) = part {
                    inner = inner.child(answer_blocks_at(
                        &format!("sub-{}-{idx}", sub.id),
                        markdown::answer_part(text, &mut fence),
                        p,
                        style::UI,
                        20.,
                        &self.code_view(cx),
                        sel,
                    ));
                }
            }
            if let agent::SubagentState::Failed(err) = &sub.state {
                inner = inner.child(selectable_failure_card(
                    &format!("sub-err-{}", sub.id),
                    err.clone(),
                    None,
                    p,
                    sel,
                ));
            }
            if sub.messages.is_empty() && sub.acts.is_empty() && !matches!(sub.state, agent::SubagentState::Failed(_)) {
                inner = inner.child(div().text_size(px(style::SMALL)).text_color(rgb(p.muted)).child(
                    if sub.state.is_working() {
                        "Working…"
                    } else {
                        "No messages recorded."
                    },
                ));
            }
            section = section.child(inner);
        }
        section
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
            short,
            compact,
            now,
            palette: p,
            sel,
        } = *view;
        let branch = |row: Div, message: ForkMessage, window: &mut Window, cx: &mut Context<Self>| {
            let point = ForkPoint {
                turn: turn.turn,
                message,
            };
            reading.message(point, self.branch_message(controller, point, row, view, window, cx))
        };
        let steer_row = |scope: &str, steer: &agent::types::Steer, window: &mut Window, cx: &mut Context<Self>| {
            let row = self.steered_message_block(controller.state.thread(), scope, steer, p, sel, cx);
            let Some(index) = turn.steered.iter().position(|s| std::ptr::eq(s, steer)) else {
                return row;
            };
            branch(row, ForkMessage::Steer(index as u32), window, cx)
        };
        let working = matches!(turn.state, agent::TurnState::Working);
        let assignment = turn.assignment.as_ref().or_else(|| {
            controller
                .state
                .task_parent()
                .filter(|_| turn.turn == 1)
                .map(|link| &link.kind)
        });
        let short_brief = short && assignment.is_some();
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
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .text_size(px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(harness_heading(&turn.message)),
            );
        } else if turn.from_wait {
            // Wait-triggered turns are Lever system prompts, not user messages, so omit the user bubble.
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(div().flex_none().child(icon("clock", p.muted, 13.)))
                    .child(div().min_w_0().text_ellipsis().child(wait_came_line(&turn.message))),
            );
        } else if let Some(kind) = assignment {
            let title = format!("{} brief", kind.label());
            let warning = "You can’t recall the brief or files sent to a Model.";
            let brief = div()
                .w_full()
                .rounded(px(style::RADIUS_M))
                .bg(rgb(style::block_fill(p)))
                .px(px(12.))
                .py(px(if short { 6. } else { 10. }))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .id(("brief-title", turn.turn))
                        .role(Role::Heading)
                        .aria_label(title.clone())
                        .text_size(px(style::SMALL))
                        .line_height(px(17.))
                        .text_color(rgb(p.muted))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(sel.selectable_plain(&format!("assignment-{}", turn.turn), turn.message.clone(), ""));
            turn_col = turn_col.child(div().w_full().flex().flex_col().gap(px(4.)).child(brief).when(
                controller.opened_turns.contains(&turn.turn) || turn.acts.is_empty(),
                |brief| {
                    brief.child(
                        div()
                            .id(("brief-effect", turn.turn))
                            .role(Role::Label)
                            .aria_label(warning)
                            .text_size(px(style::SMALL))
                            .line_height(px(17.))
                            .text_color(rgb(p.muted))
                            .child(warning),
                    )
                },
            ));
        } else {
            let thread_id = controller.state.thread().map(str::to_string);
            let labels: Vec<Option<String>> = turn.images.iter().map(|image| image.label.clone()).collect();
            let (quoted, alone) = quote_pictures(&parse_bubble_blocks(&turn.message), &labels);
            if let Some(thumbs) = self.attachment_thumbnails(
                thread_id.as_deref(),
                &turn.images,
                alone..turn.images.len(),
                None,
                p,
                cx,
            ) {
                turn_col = turn_col.child(thumbs);
            }
            let in_quote = if compact { (96., 68.) } else { (160., 112.) };
            let in_quotes: Vec<Option<Div>> = quoted
                .into_iter()
                .map(|shown| {
                    self.attachment_thumbnails(thread_id.as_deref(), &turn.images, shown, Some(in_quote), p, cx)
                })
                .collect();
            if let Some(docs) = self.document_chips_row(&turn.documents, p, cx) {
                turn_col = turn_col.child(docs);
            }
            if !turn.message.trim().is_empty() || (turn.images.is_empty() && turn.documents.is_empty()) {
                let bubble = message_bubble_with(
                    &format!("turn-user-{}", turn.turn),
                    turn.message.clone(),
                    in_quotes,
                    !compact,
                    p,
                    &self.quote_sources(cx),
                    sel,
                );
                turn_col = turn_col.child(branch(bubble, ForkMessage::Message, window, cx));
            } else {
                turn_col = turn_col.child(branch(div(), ForkMessage::Message, window, cx));
            }
        }
        let elapsed = turn.elapsed(now).map(|seconds| match seconds {
            0 if !working => "under a second".to_string(),
            seconds => agent::format_elapsed(seconds),
        });
        let acts = match turn.acts.len() {
            0 => None,
            1 => Some("1 act".to_string()),
            n => Some(format!("{n} acts")),
        };
        let acts_open = working || controller.opened_turns.contains(&turn.turn);
        let parts = turn.parts();
        let contexts = turn_contexts(turn);
        let shares = turn_shares(turn);
        let has_context_or_shares = !contexts.is_empty() || !shares.is_empty();
        let context_open = has_context_or_shares && controller.expanded_context.contains(&turn.turn);
        let context_label = if compact || acts_open {
            turn_header_context_compact(&contexts, &shares)
        } else {
            turn_header_context_label(&contexts, &shares)
        };
        let context_toggle = context_label
            .map(|label| self.compact_toggle(label, context_open, ThreadAction::Context(turn.turn), p.muted, p, cx));
        let asks = turn
            .requests
            .iter()
            .any(|req| agent::request_view(&turn.state, req) == agent::RequestView::Waiting)
            || turn
                .share_requests
                .iter()
                .any(|req| agent::share_request_view(&turn.state, req) == agent::RequestView::Waiting);
        if working {
            let status = if !self.reachable {
                turn_status("Paused".into(), p.muted, false)
            } else if asks {
                turn_status("Waiting for you".into(), p.warning(), true)
            } else {
                turn_status(
                    match &elapsed {
                        Some(elapsed) => format!("Working for {elapsed}"),
                        None => "Working…".to_string(),
                    },
                    p.focus,
                    false,
                )
            };
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_x(px(12.))
                    .gap_y(px(4.))
                    .child(status)
                    .when_some(context_toggle, gpui::ParentElement::child),
            );
        } else if acts.is_some() || context_toggle.is_some() {
            let mut header = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x(px(12.))
                .gap_y(px(4.));
            if let Some(acts) = &acts {
                let label = settled_status(&turn.state, elapsed.as_deref(), Some(acts));
                header = header.child(div().flex_none().child(self.toggle(
                    label,
                    controller.opened_turns.contains(&turn.turn),
                    ThreadAction::Acts(turn.turn),
                    if matches!(turn.state, agent::TurnState::Failed(_)) {
                        p.danger()
                    } else {
                        p.muted
                    },
                    p,
                    cx,
                )));
            }
            if acts.is_none() {
                header = header.child(
                    div()
                        .flex_none()
                        .py(px(2.))
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child(settled_status(&turn.state, elapsed.as_deref(), None)),
                );
            }
            if let Some(ct) = context_toggle {
                header = header.child(ct);
            }
            turn_col = turn_col.child(header);
            if acts_open
                && let Some(summary) = turn.changes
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
                    .text_size(px(style::SMALL))
                    .child(icon("chevron-right", p.muted, 13.));
                turn_col = turn_col.child(div().flex().child(self.reveal_thread_button(button, window, cx)));
            }
        }
        for (note_ix, note) in turn.notes.iter().enumerate() {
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
                            .text_size(px(style::UI))
                            .line_height(px(20.))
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
            let multiple = contexts.len() > 1;
            let steer_count = turn.steered.len();
            for (entry_ix, (steer_num, ctx)) in contexts.iter().enumerate() {
                if multiple {
                    let heading = match steer_num {
                        None => "On send".to_string(),
                        Some(_) if steer_count <= 1 => "On steer".to_string(),
                        Some(n) => format!("Steer {n}"),
                    };
                    lines = lines.child(
                        div()
                            .when(entry_ix > 0, |d| d.pt(px(6.)))
                            .text_size(px(style::META))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.muted))
                            .child(heading),
                    );
                }
                for line in agent::format_context_summary(ctx) {
                    lines = lines.child(
                        div()
                            .font_family("IBM Plex Mono")
                            .text_size(px(style::META))
                            .line_height(px(17.))
                            .text_color(rgb(p.muted))
                            .child(line),
                    );
                }
            }
            if !shares.is_empty() {
                if !contexts.is_empty() {
                    lines = lines.child(
                        div()
                            .pt(px(6.))
                            .text_size(px(style::META))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.muted))
                            .child("Shared"),
                    );
                }
                for audit in &shares {
                    lines = lines.child(
                        div()
                            .font_family("IBM Plex Mono")
                            .text_size(px(style::META))
                            .line_height(px(17.))
                            .text_color(rgb(p.muted))
                            .child(agent::format_share_audit_line(audit)),
                    );
                }
            }
            turn_col = turn_col.child(lines);
        }
        let mut fence = None;
        if !turn.acts.is_empty() && acts_open {
            let mut list = div()
                .w_full()
                .when(controller.state.task_parent().is_none(), |list| list.pl(px(12.)))
                .flex()
                .flex_col()
                .gap(px(4.));
            let key = format!("turn-{}", turn.turn);
            let whole = controller.whole_acts.contains(&key);
            let folded = acts_folded(turn.acts.len(), whole);
            if folded > 0 || whole {
                list = list.child(self.toggle(
                    if whole {
                        format!("All {} acts", turn.acts.len())
                    } else {
                        format!("{folded} earlier acts")
                    },
                    whole,
                    ThreadAction::ActWhole(key),
                    p.muted,
                    p,
                    cx,
                ));
            }
            let visible = work_shown(&parts.work, folded);
            let first = visible
                .iter()
                .find(|(_, part)| !matches!(part, agent::WorkPart::Steered(_)))
                .map_or(parts.work.len(), |(ix, _)| *ix);
            for part in &parts.work[..first] {
                if let agent::WorkPart::Said(text) = part {
                    markdown::skip_part(text, &mut fence);
                }
            }
            for (part_ix, part) in visible {
                list = list.child(match part {
                    agent::WorkPart::Said(text) => {
                        let id = format!("said-{}-{part_ix}", turn.turn);
                        let blocks = markdown::answer_part(text, &mut fence);
                        if controller.state.task_parent().is_some() {
                            answer_blocks(&id, blocks, p, &self.code_view(cx), sel).py(px(4.))
                        } else {
                            said_blocks(&id, blocks, p, &self.code_view(cx), sel)
                        }
                    }
                    agent::WorkPart::Act(act) => self.act_row(controller, &turn.state, act, p, sel, cx),
                    agent::WorkPart::Steered(steer) => {
                        steer_row(&format!("turn-steer-{}-{part_ix}", turn.turn), steer, window, cx)
                    }
                });
            }
            turn_col = turn_col.child(list);
        } else {
            // Keep user-steered messages visible even when acts are folded.
            for (part_ix, part) in parts.work.iter().enumerate() {
                if let agent::WorkPart::Said(text) = part {
                    markdown::skip_part(text, &mut fence);
                } else if let agent::WorkPart::Steered(steer) = part {
                    turn_col = turn_col.child(steer_row(
                        &format!("turn-steer-{}-{part_ix}", turn.turn),
                        steer,
                        window,
                        cx,
                    ));
                }
            }
        }
        let subagent_working = turn.subagents.iter().any(|s| s.state.is_working());
        if !working && subagent_working {
            turn_col = turn_col.child(if self.reachable {
                turn_status("Subagent working…".into(), p.focus, false)
            } else {
                turn_status("Paused".into(), p.muted, false)
            });
        }
        if !turn.subagents.is_empty() {
            turn_col = turn_col.child(self.subagents_group(controller, turn, view, cx));
        }
        // Active requests dock above the composer; only unattached finished ones render inline here.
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
        for req in turn.requests.iter().filter(|req| !is_active_req(req)) {
            let folded = req.act.as_ref().is_some_and(|act| self.act_outcomes.contains_key(act));
            if !folded {
                let sub_title = req
                    .subagent
                    .as_deref()
                    .and_then(|sid| turn.subagents.iter().find(|s| s.id == sid).map(|s| s.title.as_str()));
                turn_col = turn_col.child(self.request_card(&turn.state, req, sub_title, p));
            }
        }
        for req in turn.share_requests.iter().filter(|req| !is_active_share(req)) {
            turn_col = turn_col.child(self.share_request_card(controller, &turn.state, req, p));
        }
        if !working && parts.has_answer_text() && (assignment.is_some() || controller.state.task_parent().is_some()) {
            let heading = match assignment {
                Some(kind) if kind.is_review() => "Reviewer’s answer",
                Some(_) => "Research answer",
                None => "Follow-up",
            };
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .mb(px(-6.))
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .child(format!("{heading} · Turn {}", turn.turn)),
            );
        }
        let completed_reply = matches!(turn.state, agent::TurnState::Done) && turn.ended.is_some();
        let last_text = parts
            .answer
            .iter()
            .rposition(|part| matches!(part, agent::AnswerPart::Text(_)));
        for (part_ix, part) in parts.answer.into_iter().enumerate() {
            turn_col = turn_col.child(match part {
                agent::AnswerPart::Text(text) => {
                    let prefix = if part_ix == 0 {
                        format!("md-{}", turn.turn)
                    } else {
                        format!("md-{}-{part_ix}", turn.turn)
                    };
                    let answer = answer_blocks(
                        &prefix,
                        markdown::answer_part(text, &mut fence),
                        p,
                        &self.code_view(cx),
                        sel,
                    );
                    if completed_reply && last_text == Some(part_ix) {
                        branch(answer, ForkMessage::Reply, window, cx)
                    } else {
                        answer
                    }
                }
                agent::AnswerPart::Steered(steer) => {
                    steer_row(&format!("turn-ans-steer-{}-{part_ix}", turn.turn), steer, window, cx)
                }
            });
        }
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
                            .text_size(px(style::SMALL))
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
        for group in turn.tasks.chunk_by(|a, b| a.group == b.group) {
            turn_col = turn_col.child(self.review_group(controller, group, p, now, cx));
        }
        let ended = match &turn.state {
            agent::TurnState::Stopped if acts.is_none() => Some("Stopped."),
            agent::TurnState::Interrupted => Some("Interrupted."),
            _ => None,
        };
        if let Some(ended) = ended {
            turn_col = turn_col.child(div().text_size(px(style::SMALL)).text_color(rgb(p.muted)).child(ended));
        }
        if let agent::TurnState::Failed(err) = &turn.state {
            let newest = controller
                .state
                .turns()
                .last()
                .is_some_and(|last| last.turn == turn.turn);
            let again = assignment.is_none()
                && offers_send_again(
                    turn,
                    newest,
                    can_offer_send_again(self.reachable, controller),
                    &controller.draft,
                );
            let action = again.then(|| {
                let message = turn.message.clone();
                let id = format!("send-again:{}", turn.turn);
                div()
                    .id(SharedString::from(id.clone()))
                    .role(Role::Button)
                    .aria_label("Send again")
                    .relative()
                    .flex_none()
                    .tab_index(0)
                    .h(px(style::CONTROL))
                    .px(px(12.))
                    .rounded(px(style::RADIUS_M))
                    .bg(rgb(p.elevated()))
                    .border_1()
                    .border_color(transparent_black())
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(style::UI))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .focus(move |s| s.border_color(rgb(p.focus)))
                    .hover(move |s| s.bg(rgb(style::mix(p.elevated(), p.focus, 0.12))))
                    .child("Send again")
                    .child(tracked(&self.frame, id, true))
                    .on_click({
                        let message = message.clone();
                        cx.listener(move |this, _, w, cx| this.send_again(message.clone(), w, cx))
                    })
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        this.send_again(message.clone(), w, cx);
                    }))
            });
            turn_col = turn_col.child(selectable_failure_card(
                &format!("turn-err-{}", turn.turn),
                err.clone(),
                action,
                p,
                sel,
            ));
        }
        for queued in &turn.queued {
            let waits = queued.state == crowbar_protocol::lever::QueuedState::Queued;
            let mut note = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(style::SMALL))
                .text_color(rgb(p.muted))
                .child(if waits {
                    "Waiting for the turn to end"
                } else if queued.state == crowbar_protocol::lever::QueuedState::Uncertain {
                    "Delivery uncertain. Lever won't resend this message."
                } else {
                    "Not sent: the turn was stopped"
                });
            if waits {
                note = note.child(self.button(
                    SharedString::from(format!("unqueue-{}", queued.id)),
                    "Take back",
                    ThreadAction::Unqueue(queued.id.clone()),
                    true,
                    p,
                    cx,
                ));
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
            && let Some(detail) = self.review_evidence(controller, short, p, cx)
        {
            turn_col = turn_col.child(detail);
        }
        turn_col
    }

    fn steered_message_block(
        &self,
        thread_id: Option<&str>,
        scope: &str,
        steer: &agent::types::Steer,
        p: Palette,
        sel: &SelectionRenderCtx<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut col = div().w_full().flex().flex_col().gap(px(6.));
        if let Some(thumbs) = self.attachment_thumbnails_row(thread_id, &steer.images, p, cx) {
            col = col.child(thumbs);
        }
        if let Some(docs) = self.document_chips_row(&steer.documents, p, cx) {
            col = col.child(docs);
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
        col.child(
            div()
                .w_full()
                .flex()
                .justify_end()
                .text_size(px(style::META))
                .text_color(rgb(p.muted))
                .child("Sent while the Agent worked"),
        )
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
                .and_then(|b64| self.cached_thumbnail_shaped(&format!("att-{}", att.id), b64, size, cx));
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
                        this.open_lightbox_attachments(tid, &images_for_lb, idx, w, cx);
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
                .h(px(28.))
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
                        .max_w(px(220.))
                        .text_ellipsis()
                        .text_size(px(style::SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.text))
                        .child(doc.name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(style::META))
                        .text_color(rgb(p.muted))
                        .child(size_text),
                );
            row = row.child(chip);
        }
        Some(row)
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
        let can_stay = !state.mode_locked()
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
        .text_size(px(style::SMALL))
        .line_height(px(18.))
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
