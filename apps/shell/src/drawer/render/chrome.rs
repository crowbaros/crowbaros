// SPDX-License-Identifier: MIT
mod projects;

use super::turn::{failure_card, field_fill, yolo_amber};
use super::*;
use crate::agent::controller::child::RecheckState;
use crate::drawer::{
    WorkspaceTarget,
    waits::{job_label, note_label, wait_title, wait_when},
};
use crate::quote_card::preview_snippet;
use crowbar_actions::time_format::TimeFormat;
pub(super) use projects::action_notice;
use std::fmt::Write as _;

pub(super) fn wait_came_line(message: &str, started: Option<i64>, format: TimeFormat) -> (String, Option<String>) {
    use chrono::TimeZone;
    let (note, details) = message
        .rsplit_once("\n\n")
        .map_or((None, message), |(note, details)| (Some(note), details));
    let mut lines = details.lines();
    let Some(what) = lines
        .next()
        .and_then(|first| first.strip_prefix("[A wait you set came: "))
        .and_then(|rest| rest.strip_suffix(".]"))
        .filter(|what| !what.trim().is_empty())
    else {
        return ("A wait the Agent set came".into(), None);
    };
    if let Some(event) = lines
        .next()
        .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        && event["event"] == "time"
        && let Some(at) = event["at"]
            .as_i64()
            .and_then(|at| chrono::Local.timestamp_opt(at, 0).single())
    {
        let late = event["late_by_seconds"].as_i64().unwrap_or(0).max(0);
        let delivered = event["delivered_at"].as_i64().unwrap_or_else(|| {
            let inferred = at.timestamp().saturating_add(late);
            started.map_or(inferred, |start| start.min(inferred))
        });
        let arrived = chrono::Local.timestamp_opt(delivered, 0).single().unwrap_or(at);
        let title = if event.get("now").is_some_and(serde_json::Value::is_null) {
            if late < 60 {
                "A wait came".into()
            } else {
                format!("A wait came · {} late", style::ago(late, 0))
            }
        } else if late < 60 {
            let time = crowbar_actions::time_format::clock(format, &arrived);
            format!("A wait came at {time}")
        } else {
            let time = crowbar_actions::time_format::clock(format, &at);
            let date = if at.date_naive() == arrived.date_naive() {
                String::new()
            } else {
                at.format(" %b %-d").to_string()
            };
            format!("Due{date} at {time} · {} late", style::ago(late, 0))
        };
        return (title, note.map(|text| preview_snippet(text, 48)));
    }
    (format!("A wait came: {}", wait_summary(note, what)), None)
}

pub(super) fn wait_heading(turn: &agent::Turn, format: TimeFormat) -> Div {
    let (title, note) = wait_came_line(&turn.message, turn.started, format);
    let Some(note) = note else {
        return div().min_w_0().text_ellipsis().child(title);
    };
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .id(SharedString::from(format!("wait-time-{}", turn.turn)))
                .role(Role::Label)
                .aria_label(title.clone())
                .flex_none()
                .child(title),
        )
        .child(
            div()
                .debug_selector(|| "delivered-wait-note".into())
                .min_w_0()
                .text_ellipsis()
                .child(format!("· {note}")),
        )
}

fn wait_summary(note: Option<&str>, what: &str) -> String {
    match note {
        Some(note) => format!("{} · {what}", preview_snippet(note, 48)),
        None => what.to_owned(),
    }
}

const WAITS_DETAILS_MAX: f32 = 260.;

pub(super) fn short_display(window: &Window, p: Palette) -> bool {
    style::shorter_than(window, 448., p)
}

pub(super) fn tiny_display(window: &Window, p: Palette) -> bool {
    style::shorter_than(window, 240., p)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerLayout {
    Full,
    ToolsButton,
    Question,
    Decision,
    DecisionWithDraftButton,
}

impl ComposerLayout {
    pub(super) fn fit(
        controller: &AgentRenderSnapshot,
        ask: Option<&agent::PendingAskSnapshot>,
        window: &Window,
        p: Palette,
    ) -> Self {
        let available = attachments::decision_height(controller, window, p);
        if ask.is_some_and(|ask| asks::needs_room(ask, available, p)) {
            if available < p.grow(133.) && attachments::has_material(controller) {
                return Self::DecisionWithDraftButton;
            }
            return Self::Decision;
        }
        if controller.pending_question.is_some() {
            if ask.is_some() && asks::compact_question(available, p) {
                return Self::Question;
            }
        } else if tiny_display(window, p) {
            return Self::ToolsButton;
        }
        Self::Full
    }

    pub(super) fn decision(self) -> bool {
        matches!(self, Self::Decision | Self::DecisionWithDraftButton)
    }
}

fn header_height(window: &Window, p: Palette) -> Pixels {
    p.grow(if short_display(window, p) {
        36.
    } else {
        AGENT_HEADER_HEIGHT
    })
}

#[derive(Clone, Copy, Debug)]
pub(super) struct WaitingView {
    pub(super) shimmer_phase: Option<f32>,
    pub(super) now: i64,
    pub(super) log_size: Size<Pixels>,
}

#[derive(Clone, Copy)]
pub(super) struct ComposerView {
    pub(super) layout: ComposerLayout,
    pub(super) back_in_panel: bool,
    pub(super) column: f32,
    pub(super) room: style::MessageRoom,
    pub(super) focused: bool,
    pub(super) waiting: Option<WaitingView>,
    pub(super) palette: Palette,
}

fn checks_folder_on_send(controller: &AgentRenderSnapshot) -> bool {
    let state = &controller.state;
    controller.recheck.is_none()
        && !state.queues_follow_up()
        && !state.in_side()
        && state.destination_chosen()
        && !state.offer_known()
}

fn checks_access_before_send(controller: &AgentRenderSnapshot) -> bool {
    controller.conversation_draft && controller.state.shown_mode().is_none()
}

fn send_tip(
    controller: &AgentRenderSnapshot,
    blocked: Option<&'static str>,
    ordinary_message: bool,
    enter_sends: bool,
) -> SharedString {
    if let Some(reason) = blocked {
        return reason.into();
    }
    let state = &controller.state;
    let action = if ordinary_message && controller.recheck.is_some() {
        "Send recheck"
    } else if ordinary_message && state.queues_follow_up() {
        "Queue a follow-up"
    } else if ordinary_message && checks_folder_on_send(controller) {
        if checks_access_before_send(controller) {
            "Check folder and access"
        } else {
            "Check folder and send"
        }
    } else {
        "Send message"
    };
    let mut tip = action.to_owned();
    if ordinary_message {
        let quoted_images: usize = controller.staged_quotes.iter().map(|q| q.images.len()).sum();
        for (n, what) in [
            (controller.staged_quotes.len(), "quote"),
            (controller.staged_images.len() + quoted_images, "image"),
            (controller.staged_documents.len(), "document"),
            (controller.staged_secrets.len(), "secret"),
        ] {
            if n > 0 {
                let _ = write!(tip, " · {n} {what}{}", if n == 1 { "" } else { "s" });
            }
        }
    }
    if enter_sends {
        tip.push_str(" · Enter");
    }
    tip.into()
}

/// How a wait's line in the details view reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WaitTone {
    Held,
    Came,
    Quiet,
}

pub(super) fn wait_icon(on: &str) -> &'static str {
    match on {
        "time" => "clock",
        "process_exited" => "terminal",
        "file_changed" => "file",
        "window_opened" | "window_closed" | "window_drawn" => "application",
        "service_started" | "service_failed" => "wrench",
        "notification_arrived" => "alert",
        _ => "clock",
    }
}

struct HeaderFork {
    label: String,
    control: String,
    action: Option<ThreadAction>,
}

const COPIES_WIDTH: f32 = style::CONTROL + 4.;

pub(super) fn workspace_width(button: Option<&Stateful<Div>>, p: Palette) -> f32 {
    if button.is_some() {
        f32::from(p.grow(style::CONTROL)) + 4.
    } else {
        0.
    }
}

pub(super) fn header_shows_actions(
    controller: &AgentRenderSnapshot,
    layout: Layout,
    beside_parent: bool,
    width: f32,
) -> bool {
    let copies = if can_manage_copies(controller) {
        COPIES_WIDTH
    } else {
        0.
    };
    layout == Layout::Split && !beside_parent && width - copies >= 600.
}

fn can_manage_copies(controller: &AgentRenderSnapshot) -> bool {
    let state = &controller.state;
    state.connected()
        && state.thread_options_available()
        && !state.in_side()
        && !state.working()
        && state.open_thread_summary().is_some_and(|row| row.project.is_some())
}

/// Why one of the header's further actions cannot be taken now.
pub(super) fn header_action_off(connected: bool) -> &'static str {
    if connected {
        "Not while a turn is working"
    } else {
        "Lever is out of reach"
    }
}

/// The line under a wait in the strip: why it is held, that it came, or when
/// it comes and how often.
pub(super) fn wait_line(
    wait: &agent::types::WaitWire,
    today: chrono::NaiveDate,
    format: TimeFormat,
) -> (String, WaitTone) {
    match wait.held.as_deref() {
        Some("stop") if wait.retry_turn.is_some() => {
            return (agent::types::WaitWire::STOPPED_RETRY.into(), WaitTone::Held);
        }
        Some("too-often") => {
            return (
                "Held: it came too often. Your next message lifts it.".into(),
                WaitTone::Held,
            );
        }
        Some("assignment-changed") => {
            return (
                "The assignment changed. This reminder won’t be sent.".into(),
                WaitTone::Held,
            );
        }
        Some("passed") => {
            return ("Passed while it was held. It will not come.".into(), WaitTone::Quiet);
        }
        Some(held) => {
            return (
                crowbar_protocol::lever::goal_hold_reason(held)
                    .unwrap_or("Held until your next message")
                    .into(),
                WaitTone::Held,
            );
        }
        None => {}
    }
    if wait.came {
        return ("Came. Waiting to start a turn.".into(), WaitTone::Came);
    }
    let mut parts = Vec::new();
    match (wait.on.as_str(), wait.repeat, wait.next) {
        ("time", true, Some(next)) => parts.push(format!("Next: {}", wait_when(next, today, format))),
        ("session", _, Some(_)) => {}
        ("session", _, None) => parts.push("Scheduled by Claude Code".to_string()),
        (_, true, _) => parts.push("Each time".to_string()),
        _ => parts.push("Once".to_string()),
    }
    match wait.turns {
        0 => {}
        1 => parts.push("started 1 turn".into()),
        n => parts.push(format!("started {n} turns")),
    }
    (parts.join(" · "), WaitTone::Quiet)
}

pub(super) fn wait_countdown(wait: &agent::types::WaitWire, now: i64) -> Option<String> {
    if !matches!(wait.on.as_str(), "time" | "session") || wait.held.is_some() || wait.came {
        return None;
    }
    let next = wait.next?;
    if next > now {
        Some(format!("in {}", agent::format_elapsed(next - now)))
    } else {
        Some("due now".to_string())
    }
}

pub(super) fn wait_detail_line(
    wait: &agent::types::WaitWire,
    today: chrono::NaiveDate,
    now: i64,
    format: TimeFormat,
) -> (String, WaitTone) {
    let (mut line, tone) = wait_line(wait, today, format);
    if tone == WaitTone::Quiet
        && let Some(countdown) = wait_countdown(wait, now)
    {
        if !line.is_empty() {
            line.push_str(" · ");
        }
        line.push_str(&countdown);
    }
    (line, tone)
}

fn wait_is_held(wait: &agent::types::WaitWire) -> bool {
    matches!(wait.held.as_deref(), Some(reason) if reason != "passed")
}

fn wait_is_passed(wait: &agent::types::WaitWire) -> bool {
    wait.held.as_deref() == Some("passed")
}

fn wait_is_active(wait: &agent::types::WaitWire) -> bool {
    wait.held.is_none() && !wait.came
}

fn wait_stop_label(wait: &agent::types::WaitWire) -> &'static str {
    if wait.on == "session" {
        "Stop all Claude Code jobs in this thread"
    } else {
        "Stop wait"
    }
}

struct WaitStopSpec {
    el_id: String,
    control_id: String,
    aria: &'static str,
    action: ThreadAction,
    enabled: bool,
}

enum WaitingItem<'a> {
    Lever(&'a agent::types::WaitWire),
    Command {
        act: &'a agent::Act,
        child_thread: Option<String>,
        unconfirmed: Option<&'a str>,
    },
}

fn contains_identifier_token(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let before_ok = abs == 0 || !is_ident(bytes[abs - 1]);
        let end = abs + needle.len();
        let after_ok = end == bytes.len() || !is_ident(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        start = abs + haystack[abs..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn detail_named_child(detail: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(raw) = detail else {
        return (None, None);
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return (None, None);
    };
    let thread = val.get("thread").and_then(serde_json::Value::as_str).map(str::to_owned);
    let task = val.get("task").and_then(serde_json::Value::as_str).map(str::to_owned);
    (thread, task)
}

fn waiting_child_thread(state: &agent::AgentState, act: &agent::Act) -> Option<String> {
    if act.kind != "wait" {
        return None;
    }
    let active: Vec<(&crowbar_protocol::lever::TaskSummary, &str)> = state
        .active_tasks()
        .filter_map(|task| {
            let thread = task.child.as_ref()?.thread.as_str();
            (!thread.is_empty()).then_some((task, thread))
        })
        .collect();
    if active.is_empty() {
        return None;
    }
    let (json_thread, json_task) = detail_named_child(act.detail.as_deref());
    if let Some((_, thread)) = active.iter().find(|(task, thread)| {
        json_thread.as_deref() == Some(*thread) || json_task.as_deref() == Some(task.id.as_str())
    }) {
        return Some((*thread).to_owned());
    }
    let mentions_id = |needle: &str| {
        contains_identifier_token(&act.title, needle)
            || act
                .detail
                .as_deref()
                .is_some_and(|d| contains_identifier_token(d, needle))
    };
    active
        .iter()
        .find(|(task, thread)| mentions_id(thread) || mentions_id(&task.id))
        .map(|(_, thread)| (*thread).to_owned())
}

/// What the drawer shows in its main part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum View {
    /// Where Models come from, before the first thread.
    Choice,
    /// The list of threads.
    List,
    /// The thread in front, or a new one.
    Thread,
    /// A question about the thread in front: make it a project, or delete it.
    Form,
}

/// Whether the header carries the New thread button: over the list and over
/// a thread, unless the list is beside the thread, as a split layout has it,
/// and carries it at its own head.
pub(super) fn bar_offers_new_thread(view: View, layout: Layout) -> bool {
    matches!(view, View::List | View::Thread) && layout != Layout::Split
}

pub(super) struct HeaderContext {
    pub(super) beside: bool,
    pub(super) show_actions: bool,
    pub(super) workspace: Option<Stateful<Div>>,
    pub(super) width: f32,
    pub(super) layout: Layout,
    pub(super) view: View,
    pub(super) mark: ImageSource,
    pub(super) palette: Palette,
    pub(super) keys: Rc<HeaderMenuFocus>,
}

impl AgentSurface {
    /// Where the person types to narrow the list of threads.
    pub(super) fn filter_field(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> Div {
        let focused = self.filter_input.focus_handle(cx).is_focused(window);
        div()
            .debug_selector(|| "thread-filter".into())
            .relative()
            .w_full()
            .h(p.grow(30.))
            .pl(px(8.))
            .pr(px(4.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(field_fill(p)))
            .border_1()
            .border_color(rgb(if focused {
                p.focus
            } else {
                style::mix(p.canvas, p.line, 0.30)
            }))
            .flex()
            .items_center()
            .gap(px(4.))
            .child({
                let enabled = self.model.read(cx).agent.can_open_project_panel();
                let button = style::icon_button("paired-threads", "link", "Paired threads (Alt+T)", enabled, p)
                    .aria_keyshortcuts("Alt+T")
                    .aria_disabled(!enabled)
                    .tab_stop(enabled)
                    .child(tracked(&self.frame, "paired-threads".into(), false));
                button.when(enabled, |button| {
                    crate::drawer::focus::activate_button(
                        button,
                        |this, w, cx| this.action(ThreadAction::PairedThreads, w, cx),
                        cx,
                    )
                })
            })
            .child(crate::drawer::focus::activate_button(
                style::icon_button("open-search", "search", "Find work or a command (Ctrl+K)", true, p)
                    .aria_keyshortcuts("Control+K")
                    .child(tracked(&self.frame, "open-search".into(), false)),
                Self::open_commands,
                cx,
            ))
            .child(div().flex_1().min_w_0().child(self.filter_input.clone()))
            .child(tracked(&self.frame, "filter".into(), false))
    }

    pub(super) fn scope_bar(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let project = controller.project.get(controller.focused_project.as_deref()?)?;
        let name = rows::project_name(project, &controller.project.saved);
        Some(
            div()
                .w_full()
                .flex_none()
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    self.button(
                        "all-projects",
                        "",
                        ThreadAction::FocusProject(None),
                        controller.state.may_leave() && !controller.project.saving,
                        p,
                        cx,
                    )
                    .flex_none()
                    .px(px(5.))
                    .gap(px(4.))
                    .aria_label("All projects")
                    .child(icon("chevron-left", p.text, 12.))
                    .child("All projects"),
                )
                .child(
                    p.icon(crate::catalog::project_icon(&project.icon), p.text, 15.)
                        .flex_none(),
                )
                .child(
                    div()
                        .id("focused-project")
                        .role(Role::Label)
                        .aria_label(format!("Focused on {name}"))
                        .min_w_0()
                        .flex_1()
                        .text_ellipsis()
                        .text_size(p.interface.px(style::UI))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                ),
        )
    }

    /// The control that starts a thread: in the header, and at the head of
    /// the list where it is beside a thread.
    pub(super) fn new_thread_button(
        &self,
        enabled: bool,
        labeled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let agent = &self.model.read(cx).agent;
        let label = agent
            .focused_project()
            .and_then(|id| agent.project().get(id))
            .map_or_else(
                || "New thread (Ctrl+N)".to_owned(),
                |project| {
                    format!(
                        "New thread in {} (Ctrl+N)",
                        rows::project_name(project, &agent.project().saved)
                    )
                },
            );
        style::icon_button("new-agent-thread", "new-thread", label, enabled, p)
            .aria_keyshortcuts("Control+N")
            .when(labeled, |button| {
                button
                    .w_auto()
                    .px(px(9.))
                    .gap(px(6.))
                    .text_size(p.interface.px(style::SMALL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .bg(rgb(style::block_fill(p)))
                    .child("New thread")
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(tracked(&self.frame, "new-thread".into(), false))
            .when(enabled, |button| {
                activate_button(
                    button,
                    |this, w, cx| this.action(this.model.read(cx).agent.new_thread_action(), w, cx),
                    cx,
                )
            })
    }

    /// The mark and a name, at the start of a bar.
    fn brand(
        &self,
        name: &'static str,
        controller: &AgentRenderSnapshot,
        mark: ImageSource,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let trouble = if !state.configured() || !state.connected() {
            Some(if name == "Threads" { "Offline" } else { "Not reachable" })
        } else if state.no_harness() {
            Some("No harness")
        } else {
            None
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                if state.list_view() && controller.back_from_visit && self.navigation().visiting_search(state) {
                    self.thread_back_button(ThreadAction::BackFromVisit, false, p, cx)
                        .into_any_element()
                } else if controller.back_from_list {
                    self.thread_back_button(ThreadAction::BackFromList, false, p, cx)
                        .into_any_element()
                } else {
                    img(mark)
                        .flex_none()
                        .size(px(16.))
                        .object_fit(ObjectFit::Contain)
                        .into_any_element()
                },
            )
            .child(
                div()
                    .flex_none()
                    .text_size(p.interface.px(style::BODY))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .when_some(trouble, |d, trouble| {
                d.child(
                    div()
                        .id("thread-connection")
                        .role(Role::Status)
                        .aria_label(trouble)
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(style::hover_fill(p)))
                        .text_size(p.interface.px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(trouble),
                )
            })
    }

    pub(super) fn thread_back_button(
        &self,
        back: ThreadAction,
        show_label: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let fill = style::hover_fill(p);
        let (label, action, description) = match back {
            ThreadAction::List => ("Threads", "threads", "Threads"),
            ThreadAction::Open(_) => ("Back", "review-back", "Back to parent thread"),
            ThreadAction::BackFromSide => ("Back", "side-back", "Back to parent thread"),
            ThreadAction::BackFromVisit if self.navigation().visiting_search(self.model.read(cx).agent.state()) => {
                ("Back", "search-back", "Back to results")
            }
            ThreadAction::BackFromVisit => ("Back", "request-back", "Back to where you left off"),
            ThreadAction::BackFromList => ("Back", "list-back", "Back to where you left off"),
            _ => ("Back", "back", "Back"),
        };
        let shortcut = matches!(back, ThreadAction::BackFromVisit | ThreadAction::BackFromList);
        let enabled = action != "search-back" || self.model.read(cx).agent.can_open_from_launcher();
        div()
            .id(SharedString::from(format!("agent-thread-list:{action}")))
            .role(Role::Button)
            .aria_label(description)
            .aria_disabled(!enabled)
            .when(enabled && shortcut, |b| b.aria_keyshortcuts("Alt+ArrowLeft"))
            .when(enabled && (shortcut || !show_label), |b| {
                let tip = if action == "search-back" {
                    "Back to results (Alt+Left)"
                } else if shortcut {
                    "Back to where you left off (Alt+Left)"
                } else {
                    description
                };
                b.tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into())
            })
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .relative()
            .flex_none()
            .ml(px(-8.))
            .h(if show_label {
                p.grow(style::CONTROL)
            } else {
                px(style::CONTROL)
            })
            .pl(px(2.))
            .pr(px(6.))
            .rounded(px(style::RADIUS_S))
            .flex()
            .items_center()
            .gap(px(2.))
            .text_size(p.interface.px(style::UI))
            .text_color(rgb(p.muted))
            .when(enabled, |b| {
                b.tab_index(0)
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(fill)).text_color(rgb(p.text)))
            })
            .when(!enabled, |b| b.opacity(0.55))
            .child(icon("chevron-left", p.muted, 16.))
            .when(show_label, |b| b.child(label))
            .child(tracked(&self.frame, action.into(), false))
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .when(enabled, |button| {
                activate_button(button, move |this, w, cx| this.action(back.clone(), w, cx), cx)
            })
    }

    fn hide_child(
        &self,
        parent: &crowbar_protocol::lever::TaskParent,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let action = ThreadAction::Open(parent.thread.clone());
        let label = "Hide task";
        div()
            .id("hide-review")
            .relative()
            .flex_none()
            .role(Role::Button)
            .aria_label(label)
            .aria_disabled(!enabled)
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(if enabled { evidence::link_ink(p) } else { p.muted }))
            .h(p.grow(24.))
            .px(px(5.))
            .font_weight(FontWeight::SEMIBOLD)
            .flex()
            .items_center()
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .child(label)
            .child(self.control("review-hide".into(), false))
            .tooltip(move |_, cx| {
                cx.new(|_| style::Tip::new("Return to the parent without stopping work", p))
                    .into()
            })
            .when(enabled, |b| {
                b.tab_index(0)
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                    })
                    .map(|button| activate_button(button, move |this, w, cx| this.action(action.clone(), w, cx), cx))
            })
    }

    pub(super) fn workspace_button(
        &self,
        thread: &str,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let target = self.workspace_target(thread, window, cx)?;
        let visiting = self.desktop(cx).visiting.clone();
        let thread = thread.to_owned();
        let label = match target {
            WorkspaceTarget::Agent => "Go to the Agent's workspace".to_owned(),
            WorkspaceTarget::Personal(id) => format!("Return to workspace {id}"),
        };
        let mut tip = format!("{label} · Ctrl+Shift+W");
        let label = if target == WorkspaceTarget::Agent
            && let Some(hint) = self.workspace_return_hint(self.desktop(cx).workspace)
        {
            let _ = write!(tip, " · {hint}");
            format!("{label}. {hint}")
        } else {
            label
        };
        let tip = style::Tip::new(tip, p).live("workspace-tip", window, cx);
        let button = style::icon_control(
            ("agent-workspace", gpui::hash(&(&thread, target, &visiting))),
            label.into(),
            true,
            p,
        )
        .aria_keyshortcuts("Control+Shift+W")
        .tooltip(move |_, _| tip.clone().into())
        .on_mouse_down(MouseButton::Left, |_, w, cx| {
            w.prevent_default();
            cx.stop_propagation();
        })
        .child(tracked(&self.frame, "agent-workspace".into(), false));
        let button = match target {
            WorkspaceTarget::Agent => button.child(icon("display", p.muted, 16.)),
            WorkspaceTarget::Personal(id) => button
                .size(p.grow(style::CONTROL))
                .bg(rgb(p.surface))
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.text))
                .child(icon("chevron-left", p.text, 12.))
                .child(id.to_string()),
        };
        Some(activate_once(
            button,
            move |this, window, cx| {
                if this.desktop(cx).visiting == visiting && this.workspace_target(&thread, window, cx) == Some(target) {
                    this.switch_workspace(thread.clone(), target, cx);
                } else {
                    this.workspace_result(None, cx);
                }
            },
            cx,
        ))
    }

    /// The bar over the drawer's main part: where the person is, and the
    /// controls of the surface itself.
    pub(super) fn header(
        &self,
        controller: &AgentRenderSnapshot,
        meta: HeaderContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let HeaderContext {
            beside,
            show_actions,
            workspace,
            width,
            layout,
            view,
            mark,
            palette: p,
            keys,
        } = meta;
        let state = &controller.state;
        let free = state.may_leave() && !controller.project.saving;
        let back_to = state
            .beside_parent()
            .filter(|_| view == View::Thread)
            .map(str::to_owned);
        let beside_parent = back_to.is_some();
        let split = layout == Layout::Split && !beside_parent;
        let titled = matches!(view, View::Thread | View::Form);
        let popped = self.popped;
        let client_frame = matches!(window.window_decorations(), Decorations::Client { .. });
        let opening = state.loading()
            && state
                .open_thread_summary()
                .is_some_and(|row| row.parent.is_none() && row.side.is_none());
        let options = state
            .thread()
            .filter(|_| view == View::Thread && (state.thread_options_available() && !state.in_side() || opening));
        let root = state
            .thread()
            .filter(|_| view == View::Thread && state.thread_options_available() && state.thread_has_root_allowance());
        let workspace_width = workspace_width(workspace.as_ref(), p);
        let copies = show_actions && options.is_some() && can_manage_copies(controller);
        let copies_width = if copies { COPIES_WIDTH } else { 0. };
        let available = width - workspace_width - copies_width - if root.is_some() { 56. } else { 0. };
        let narrow_thread = view == View::Thread && available < 272.;
        let inset = style::column_inset(width);
        let mut bar = div()
            .flex_none()
            .h(header_height(window, p))
            .pl(px(inset))
            .pr(px(inset - 8.))
            .when(narrow_thread, |bar| bar.pl(px(12.)).pr(px(4.)))
            .flex()
            .items_center()
            .gap(px(if available < 304. { 0. } else { 4. }))
            .when(popped && client_frame, |d| {
                d.on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, _| {
                    if event.click_count >= 2 {
                        window.zoom_window();
                    } else {
                        window.start_window_move();
                    }
                })
            });
        if titled {
            if controller.back_from_visit && view == View::Thread {
                bar = bar.child(self.thread_back_button(ThreadAction::BackFromVisit, available >= 360., p, cx));
            } else if !split && !beside {
                let back_to_parent = back_to.is_some();
                let back = if back_to_parent && state.in_side() {
                    ThreadAction::BackFromSide
                } else if let Some(parent) = back_to {
                    ThreadAction::Open(parent)
                } else if view != View::Form {
                    ThreadAction::List
                } else if controller.confirm_delete {
                    ThreadAction::CancelDelete
                } else {
                    ThreadAction::CancelMakeProject
                };
                bar = bar.child(self.thread_back_button(
                    back,
                    available >= 400. || view == View::Form || back_to_parent,
                    p,
                    cx,
                ));
            }
            // Show the targeted thread when confirming deletion of a non-active thread.
            let asked = controller
                .delete_target
                .as_deref()
                .filter(|_| controller.confirm_delete)
                .and_then(|id| state.threads().iter().find(|t| t.thread == id));
            let (title, cwd) = match asked {
                Some(thread) => (rows::row_title_or_untitled(&thread.title), Some(thread.cwd.as_str())),
                None => (
                    state.title().filter(|s| !s.trim().is_empty()).map_or_else(
                        || {
                            if state.in_side() {
                                "Side".into()
                            } else if state.thread().is_some() {
                                rows::row_title_or_untitled(state.open_thread_summary().map_or("", |t| &t.title))
                            } else if controller.conversation_draft {
                                "Project conversation".into()
                            } else {
                                "New thread".into()
                            }
                        },
                        str::to_string,
                    ),
                    state.cwd(),
                ),
            };
            // Omit "~" subtitle because non-project threads run in home.
            let folder = cwd
                .filter(|cwd| !cwd.is_empty())
                .map(|cwd| display_folder_path(cwd, controller.project.browse_home.as_deref()))
                .filter(|_| state.draft_project().is_none() && state.open_thread_project().is_none())
                .filter(|folder| folder != "~");
            let origin = state.attached_parent().filter(|_| view == View::Thread);
            let title = SharedString::from(title);
            bar = bar.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("current-thread-title")
                            .role(Role::Heading)
                            .aria_label(title.clone())
                            .w_full()
                            .debug_selector(|| "current-thread-title".into())
                            .text_size(p.interface.px(style::UI))
                            .line_height(p.interface.line(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_ellipsis()
                            .when(!narrow_thread && origin.is_none() && folder.is_none(), |d| {
                                d.line_clamp(2)
                            })
                            .when(asked.is_some() || state.thread().is_some(), |d| {
                                let tip = style::Tip::new(title.clone(), p).live("thread-title-tip", window, cx);
                                d.tooltip(move |_, _| tip.clone().into())
                            })
                            .child(title),
                    )
                    .when_some(origin, |d, parent| {
                        let mut row = div()
                            .w_full()
                            .min_w_0()
                            .text_size(p.interface.px(style::SMALL))
                            .text_color(rgb(p.muted));
                        let turn = format!("Parent turn {}", parent.turn);
                        if beside {
                            row = row
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .mb(px(-3.))
                                .child(div().min_w_0().text_ellipsis().child(turn))
                                .child("·")
                                .child(self.hide_child(parent, state.connected() && !state.is_busy(), p, cx));
                        } else {
                            let name = state
                                .threads()
                                .iter()
                                .find(|t| t.thread == parent.thread)
                                .map_or_else(|| "Parent thread".into(), |t| rows::row_title_or_untitled(&t.title));
                            row = row.text_ellipsis().child(format!("{turn} · {name}"));
                        }
                        d.child(row)
                    })
                    .when_some(folder.filter(|_| origin.is_none()), |d, folder| {
                        let folder = SharedString::from(folder);
                        let tip = style::Tip::new(folder.clone(), p).live("thread-folder-tip", window, cx);
                        d.child(
                            div()
                                .id("current-thread-folder")
                                .debug_selector(|| "current-thread-folder".into())
                                .role(Role::Label)
                                .aria_label(folder.clone())
                                .tooltip(move |_, _| tip.clone().into())
                                .w_full()
                                .font(literal_font(p.mono))
                                .text_size(p.mono.px(style::META))
                                .text_color(rgb(p.muted))
                                .truncate()
                                .text_ellipsis_middle()
                                .child(folder),
                        )
                    }),
            );
        } else if split {
            bar = bar.child(div().flex_1());
        } else {
            let name = if view == View::List { "Threads" } else { "Agent" };
            bar = bar.child(self.brand(name, controller, mark, p, cx));
        }
        if let Some(thread) = options {
            let full_label_width = if show_actions { 720. } else { 520. };
            let (label, glyph) = if available >= f32::from(p.grow(full_label_width)) {
                ("Ask in Side", true)
            } else if available >= f32::from(p.grow(360.)) {
                ("Side", false)
            } else {
                ("", true)
            };
            bar = bar.child(
                self.evidence_action(
                    ThreadAction::Side {
                        thread: thread.to_owned(),
                        quote: None,
                    },
                    label.into(),
                    state.connected() && free,
                    p,
                    cx,
                )
                .flex_none()
                .flex_row_reverse()
                .h(if label.is_empty() {
                    px(style::CONTROL)
                } else {
                    p.grow(style::CONTROL)
                })
                .when(label.is_empty(), |b| {
                    b.w(px(style::CONTROL)).min_h(px(style::CONTROL)).gap_0().px_0()
                })
                .when(!label.is_empty(), |b| b.px(px(if glyph { 4. } else { 2. })))
                .text_color(rgb(p.muted))
                .justify_center()
                .when(glyph, |b| b.child(icon("ask-side", p.muted, 16.).flex_none()))
                .aria_label("Ask in Side")
                .aria_description("Ask or get something done alongside this conversation")
                .tooltip(move |_, cx| {
                    cx.new(|_| style::Tip::new("Ask or get something done in Side", p))
                        .into()
                }),
            );
        }
        if !beside
            && (view != View::Thread || state.beside_parent().is_none())
            && bar_offers_new_thread(view, layout)
            && !narrow_thread
            && (view != View::Thread || state.thread().is_some())
        {
            let labeled =
                view == View::List && (width >= 420. || (width >= 340. && state.connected() && !state.no_harness()));
            bar = bar.child(self.new_thread_button(free, labeled, p, cx));
        }
        let workspace_focus = window
            .use_keyed_state("agent-workspace-focus", cx, |_, cx| cx.focus_handle().tab_stop(true))
            .read(cx)
            .clone();
        if let Some(button) = workspace {
            bar = bar.child(button.track_focus(&workspace_focus));
        } else if workspace_focus.is_focused(window) {
            cx.defer_in(window, move |this, w, cx| {
                if workspace_focus.is_focused(w) {
                    this.focus_composer(w, cx);
                }
            });
        }
        let can_project = state.connected() && state.can_make_project();
        if let Some(thread) = root {
            bar = bar.child(self.end_root_button(thread, p, cx));
        }
        if options.is_some() && show_actions {
            let can_root = state.connected() && !opening;
            let why_not = if opening {
                "Opening thread…"
            } else {
                header_action_off(state.connected())
            };
            let labelled = move |id: &'static str,
                                 glyph: &'static str,
                                 text: &'static str,
                                 label: SharedString,
                                 enabled: bool,
                                 tip: Option<SharedString>| {
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(label)
                    .aria_disabled(!enabled)
                    .relative()
                    .flex_none()
                    .h(p.grow(style::CONTROL))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(p.interface.px(style::SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .focus(style::button_focus(p))
                    .when(enabled, |b| {
                        b.tab_index(0)
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
                    })
                    .when(!enabled, |b| b.opacity(0.55))
                    .when_some(tip, |b, tip| {
                        b.tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
                    })
                    .child(icon(glyph, p.muted, 15.))
                    .child(text)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            };
            if let Some((fork, enabled)) = self.header_fork(controller) {
                let label: SharedString = fork.label.into();
                let tip = if state.connected() {
                    label.clone()
                } else {
                    why_not.into()
                };
                bar = bar.child(activate_button(
                    labelled("agent-fork", "copy", "Fork", label, enabled, Some(tip))
                        .aria_keyshortcuts("Control+K")
                        .child(tracked(&self.frame, fork.control, false)),
                    move |this, w, cx| {
                        if enabled && let Some(action) = fork.action.clone() {
                            this.action(action, w, cx);
                        }
                    },
                    cx,
                ));
            }
            if !state.thread_has_root_allowance() {
                bar = bar.child(activate_button(
                    labelled(
                        "agent-root-allowance",
                        "shield-root",
                        "Act as root",
                        "Act as root".into(),
                        can_root,
                        (!can_root).then_some(why_not.into()),
                    )
                    .child(tracked(&self.frame, "root-allowance".into(), false)),
                    move |this, w, cx| {
                        if can_root {
                            this.dispatch_intent(AgentIntent::SwitchRootAllowance(true), w, cx);
                        }
                    },
                    cx,
                ));
            }
            bar = bar.child(activate_button(
                labelled(
                    "agent-make-project",
                    "folder-plus",
                    "Make a project",
                    "Make a project".into(),
                    can_project,
                    (!can_project).then_some(why_not.into()),
                )
                .child(tracked(&self.frame, "make-project".into(), false)),
                move |this, w, cx| {
                    if can_project {
                        this.action(ThreadAction::AskMakeProject, w, cx);
                    }
                },
                cx,
            ));
        }
        if copies {
            bar = bar.child(activate_button(
                style::icon_button("agent-project-copies", "folder", "Project copies", true, p)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(tracked(&self.frame, "manage-copies".into(), false)),
                |this, w, cx| {
                    this.action(ThreadAction::WorkFolder(agent::controller::FolderAction::Manage), w, cx);
                },
                cx,
            ));
        }
        if options.is_some() && !show_actions && opening {
            bar = bar.child(div().flex_none().size(px(style::CONTROL)));
        } else if options.is_some() && !show_actions {
            bar = bar.child(
                style::untipped_icon_button("agent-thread-more", "more", "More for this thread".into(), true, p)
                    .aria_expanded(controller.header_menu)
                    .track_focus(&keys.more)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(controller.header_menu, |b| b.bg(rgb(style::hover_fill(p))))
                    .when(!controller.header_menu, |b| {
                        b.tooltip(move |_, cx| cx.new(|_| style::Tip::new("More for this thread", p)).into())
                    })
                    .child(tracked(&self.frame, "thread-more".into(), false))
                    .map(|button| {
                        let keys = keys.clone();
                        activate_with_source(
                            button,
                            move |this, by_keys, w, cx| {
                                this.open_header_menu(&keys, by_keys, w, cx);
                            },
                            cx,
                        )
                    }),
            );
        }
        let dock_button = style::icon_button(
            "agent-pop-out",
            if popped { "dock-right" } else { "pop-out" },
            if popped {
                "Back to the drawer (Ctrl+O)"
            } else {
                "Pop out into a window (Ctrl+O)"
            },
            !controller.project_form_open,
            p,
        )
        .on_mouse_down(MouseButton::Left, |_, w, cx| {
            w.prevent_default();
            cx.stop_propagation();
        })
        .child(tracked(
            &self.frame,
            if popped { "dock".into() } else { "pop-out".into() },
            false,
        ))
        .on_click(cx.listener(move |this, _, w, cx| this.move_to(!popped, w, cx)));

        let dock_button = dock_button.when(!popped && state.task_parent().is_none() && !narrow_thread, |d| {
            d.ml(px(8.))
        });
        if !popped {
            let close = style::icon_button("close-agent-surface", "close", "Put away the drawer (Super+L)", true, p)
                .child(tracked(&self.frame, "close".into(), false))
                .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                .on_click(cx.listener(|this, _, w, cx| this.put_away(w, cx)));
            return bar.child(
                div()
                    .id("drawer-controls")
                    .role(Role::Group)
                    .aria_label("Drawer controls")
                    .flex_none()
                    .flex()
                    .gap(px(4.))
                    .when(beside, |d| {
                        d.items_center()
                            .pl(px(8.))
                            .text_size(p.interface.px(style::META))
                            .text_color(rgb(p.muted))
                            .child("Drawer")
                    })
                    .child(dock_button)
                    .child(close),
            );
        }

        if !client_frame {
            return bar.child(dock_button);
        }
        let controls_focus = window
            .use_keyed_state("agent-window-controls-focus", cx, |_, cx| {
                crowbar_ui::WindowControlFocus::new(cx)
            })
            .read(cx)
            .clone();
        let surface = cx.entity().downgrade();
        let controls = crowbar_ui::window_controls(p.to_ui_palette(), window, move |w, cx| {
            let _ = surface.update(cx, |this, cx| this.put_away(w, cx));
        })
        .id_prefix("agent-window")
        .focus(&controls_focus);

        bar.child(dock_button.mr(px(8.))).child(controls)
    }

    /// Fork for the thread in front, through its last completed reply, and
    /// whether it can be taken now.
    fn header_fork(&self, controller: &AgentRenderSnapshot) -> Option<(HeaderFork, bool)> {
        let state = &controller.state;
        let thread = state
            .threads()
            .iter()
            .find(|t| Some(t.thread.as_str()) == state.thread())?;
        let enabled = rows::fork_entry(thread, state.connected()).enabled && !state.is_busy() && !controller.forking;
        let action = thread.last_reply.map(|turn| ThreadAction::Fork {
            thread: thread.thread.clone(),
            point: crowbar_protocol::lever::ForkPoint {
                turn,
                message: crowbar_protocol::lever::ForkMessage::Reply,
            },
        });
        Some((
            HeaderFork {
                label: rows::fork_label(thread, thread.last_reply),
                control: format!("fork:{}:{}", thread.thread, thread.last_reply.unwrap_or_default()),
                action,
            },
            enabled,
        ))
    }

    fn header_menu_takes(&self, controller: &AgentRenderSnapshot) -> [bool; 4] {
        let state = &controller.state;
        [
            self.header_fork(controller).is_some_and(|(_, enabled)| enabled),
            !state.thread_has_root_allowance() && state.connected(),
            state.connected() && state.can_make_project(),
            can_manage_copies(controller),
        ]
    }

    /// Opens or closes the header menu from More, which takes the keys so
    /// that they reach the menu. Opened with the keys, it starts on its
    /// first item that can be taken.
    fn open_header_menu(&mut self, keys: &HeaderMenuFocus, by_keys: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_open {
            self.close_picker(false, window, cx);
        }
        self.action(ThreadAction::HeaderMenu, window, cx);
        keys.from_more.set(by_keys);
        window.focus(&keys.more, cx);
        if by_keys {
            self.step_header_menu(keys, true, window, cx);
        }
    }

    /// Moves the keyboard to the next or previous item of the open header
    /// menu. Says whether the menu is open.
    pub(super) fn step_header_menu(
        &mut self,
        keys: &HeaderMenuFocus,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let agent = &self.model.read(cx).agent;
        if !agent.header_menu_open() {
            return false;
        }
        let takes = self.header_menu_takes(&agent.render_snapshot());
        if let Some(item) = keys.step(takes, forward, window) {
            window.focus(&item, cx);
            cx.notify();
        }
        true
    }

    /// Closes the open header menu and returns the keyboard to More. Says
    /// whether the menu was open.
    fn close_header_menu(&mut self, keys: &HeaderMenuFocus, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.model.read(cx).agent.header_menu_open() {
            return false;
        }
        self.action(ThreadAction::HeaderMenu, window, cx);
        window.focus(&keys.more, cx);
        true
    }

    /// A key while the header menu is open. Says whether the menu took it.
    pub(super) fn header_menu_key(
        &mut self,
        keys: &HeaderMenuFocus,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "escape" => self.close_header_menu(keys, window, cx),
            "up" | "down" => self.step_header_menu(keys, key == "down", window, cx),
            _ => false,
        }
    }

    /// Returns the keyboard from the header menu as it goes: to More when
    /// the menu came up from it, or else to the composer.
    fn leave_header_menu(&mut self, keys: &HeaderMenuFocus, window: &mut Window, cx: &mut Context<Self>) {
        if keys.from_more.get() {
            window.focus(&keys.more, cx);
        } else {
            self.focus_composer(window, cx);
        }
    }

    /// Closes a header menu the header now shows as buttons of their own,
    /// with the keyboard on the composer if it was on More or in the menu.
    pub(super) fn fold_header_menu(&mut self, keys: &HeaderMenuFocus, window: &mut Window, cx: &mut Context<Self>) {
        let held = keys.holds_keyboard(window);
        if self.model.read(cx).agent.header_menu_open() {
            self.action(ThreadAction::HeaderMenu, window, cx);
        }
        if held {
            self.focus_composer(window, cx);
        }
    }

    pub(super) fn header_menu_layer(
        &self,
        controller: &AgentRenderSnapshot,
        keys: &Rc<HeaderMenuFocus>,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let state = &controller.state;
        if !controller.header_menu || state.thread().is_none() || !state.thread_options_available() {
            return None;
        }
        let [_, can_root, can_project, can_review] = self.header_menu_takes(controller);
        let why_not = header_action_off(state.connected());
        let viewport = window.viewport_size();
        let tiny = tiny_display(window, p);
        let focus = keys.items.clone();
        let item = move |index: usize,
                         id: &'static str,
                         glyph: &'static str,
                         label: String,
                         enabled: bool,
                         reason: &'static str| {
            div()
                .id(id)
                .role(Role::MenuItem)
                .aria_label(label.clone())
                .aria_disabled(!enabled)
                .border_1()
                .border_color(transparent_black())
                .when(enabled, |d| {
                    d.track_focus(&focus[index])
                        .tab_index(0)
                        .focus(move |s| style::button_focus(p)(s.bg(rgb(style::popover_row_focus(p)))))
                })
                .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                .relative()
                .flex_none()
                .w_full()
                .min_h(p.grow(if tiny { 28. } else { 32. }))
                .px(px(10.))
                .py(px(if tiny { 2. } else { 6. }))
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(p.interface.px(style::UI))
                .when(tiny, |d| d.line_height(p.interface.line(17.)))
                .text_color(rgb(if enabled { p.text } else { p.muted }))
                .when(enabled, |row| {
                    row.cursor_pointer()
                        .hover(move |s| s.bg(rgb(style::popover_row_focus(p))))
                })
                .child(div().flex_none().child(icon(glyph, p.muted, 15.)))
                .child(div().flex_1().min_w_0().flex().flex_col().child(label).when(
                    !enabled && !reason.is_empty(),
                    |col| {
                        col.child(
                            div()
                                .text_size(p.interface.px(style::META))
                                .line_height(p.interface.line(15.))
                                .text_color(rgb(p.muted))
                                .child(reason),
                        )
                    },
                ))
        };
        let mut menu = div()
            .id("agent-thread-menu")
            .w(p.grow(248.).min((viewport.width - px(8.)).max(px(0.))))
            .max_h((viewport.height - px(8.)).max(px(0.)))
            .overflow_y_scroll()
            .p(px(4.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if let Some((fork, enabled)) = self.header_fork(controller) {
            let leave = keys.clone();
            menu = menu.child(activate_button(
                item(
                    0,
                    "agent-fork",
                    "copy",
                    fork.label,
                    enabled,
                    if state.connected() { "" } else { why_not },
                )
                .aria_keyshortcuts("Control+K")
                .child(tracked(&self.frame, fork.control, false)),
                move |this, w, cx| {
                    if enabled && let Some(action) = fork.action.clone() {
                        this.leave_header_menu(&leave, w, cx);
                        this.action(action, w, cx);
                    }
                },
                cx,
            ));
        }
        if !state.thread_has_root_allowance() {
            let leave = keys.clone();
            menu = menu.child(activate_button(
                item(
                    1,
                    "agent-root-allowance",
                    "shield-root",
                    "Act as root".into(),
                    can_root,
                    why_not,
                )
                .child(tracked(&self.frame, "root-allowance".into(), false)),
                move |this, w, cx| {
                    if can_root {
                        this.leave_header_menu(&leave, w, cx);
                        this.action(ThreadAction::HeaderMenu, w, cx);
                        this.dispatch_intent(AgentIntent::SwitchRootAllowance(true), w, cx);
                    }
                },
                cx,
            ));
        }
        let leave = keys.clone();
        menu = menu.child(activate_button(
            item(
                2,
                "agent-make-project",
                "folder-plus",
                "Make a project".into(),
                can_project,
                why_not,
            )
            .child(tracked(&self.frame, "make-project".into(), false)),
            move |this, w, cx| {
                if can_project {
                    this.leave_header_menu(&leave, w, cx);
                    this.action(ThreadAction::AskMakeProject, w, cx);
                }
            },
            cx,
        ));
        if can_review {
            let leave = keys.clone();
            menu = menu.child(activate_button(
                item(3, "agent-project-copies", "folder", "Project copies".into(), true, "").child(tracked(
                    &self.frame,
                    "manage-copies".into(),
                    false,
                )),
                move |this, w, cx| {
                    this.leave_header_menu(&leave, w, cx);
                    this.action(ThreadAction::WorkFolder(agent::controller::FolderAction::Manage), w, cx);
                },
                cx,
            ));
        }
        let keys = keys.clone();
        Some(
            deferred(
                div()
                    .id("agent-thread-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            let in_menu = keys.item_focused(w);
                            this.action(ThreadAction::HeaderMenu, w, cx);
                            if in_menu {
                                this.leave_header_menu(&keys, w, cx);
                            }
                        }),
                    )
                    .child(self.takes_presses())
                    .child(
                        gpui::anchored()
                            .anchor(gpui::Anchor::TopRight)
                            .position(point(viewport.width - px(44.), header_height(window, p) - px(6.)))
                            .snap_to_window_with_margin(px(4.))
                            .child(menu),
                    ),
            )
            .with_priority(2),
        )
    }

    fn end_root_button(&self, thread: &str, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let amber = yolo_amber(p);
        let ground = style::mix(p.canvas, amber, 0.16);
        let hover = style::mix(p.canvas, amber, 0.30);
        let label = "End root access for this thread";
        let id = SharedString::from(format!("end-root-{thread}"));
        let thread = thread.to_owned();
        let end = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            let state = this.model.read(cx).agent.state();
            if state.thread() == Some(&thread) && state.thread_has_root_allowance() {
                this.dispatch_intent(AgentIntent::SwitchRootAllowance(false), w, cx);
                this.focus_composer(w, cx);
            }
        };
        let button = div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .relative()
            .flex_none()
            .h(p.grow(style::CONTROL))
            .px(px(4.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(ground))
            .border_1()
            .border_color(rgb(amber))
            .focus(style::button_focus(p))
            .flex()
            .items_center()
            .gap(px(4.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(hover)))
            .text_size(p.interface.px(style::META))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(p.text))
            .child("Root")
            .child(icon("close", p.text, 12.))
            .child(tracked(&self.frame, "root-allowance".into(), false))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(label, p)).into());
        activate_button(button, end, cx)
    }

    /// The list of threads beside the thread, when the drawer is wide.
    pub(super) fn sidebar(
        &mut self,
        controller: &AgentRenderSnapshot,
        mark: ImageSource,
        width: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let gutter = 12.;
        let state = &controller.state;
        let free = state.may_leave() && !controller.project.saving;
        let fill = if p.is_dark() {
            style::mix(p.canvas, p.surface, 0.3)
        } else {
            style::mix(p.canvas, p.surface, 0.6)
        };
        let mut list = div()
            .id("agent-sidebar")
            .track_scroll(&self.navigation().sidebar)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(6.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(24.));
        list = list.child(self.thread_rows(controller, Some(width), p, window, cx));
        let (above, below) = self.activity_strip(controller, gutter, p, window, cx);
        div()
            .track_focus(self.navigation_mut().sidebar_focus(cx))
            .flex_none()
            .w(px(width))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(fill))
            .child(
                div()
                    .flex_none()
                    .h(header_height(window, p))
                    .pl(px(style::GUTTER))
                    .pr(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(self.brand("Threads", controller, mark, p, cx))
                    .child(self.new_thread_button(
                        free,
                        width >= 300. && state.connected() && !state.no_harness(),
                        p,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(gutter))
                    .pt(px(12.))
                    .child(self.filter_field(p, window, cx)),
            )
            .children(self.scope_bar(controller, p, cx))
            .children(above)
            .child(list)
            .children(below)
            .child(self.thread_list_footer("sidebar-settings", p, cx))
    }

    /// Quiet footer at the foot of the thread list with a gear at its left to
    /// open Lever Settings.
    pub(super) fn thread_list_footer(&self, id: &'static str, p: Palette, cx: &mut Context<Self>) -> Div {
        let open = |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            this.action(ThreadAction::OpenSettings { page: None }, w, cx);
        };
        div()
            .flex_none()
            .w_full()
            .h(p.grow(40.))
            .px(px(8.))
            .flex()
            .items_center()
            .child(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label("Lever Settings")
                    .tab_index(0)
                    .relative()
                    .h(p.grow(30.))
                    .px(px(7.))
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(style::button_focus(p))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .text_size(p.interface.px(style::UI))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
                    .child(icon("gear", p.muted, 14.))
                    .child("Lever Settings")
                    .child(tracked(&self.frame, id.to_string(), false))
                    .map(|button| activate_button(button, open, cx)),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("show-activity")
                    .role(Role::Button)
                    .aria_label("Activity")
                    .tab_index(0)
                    .relative()
                    .h(p.grow(30.))
                    .px(px(7.))
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(style::button_focus(p))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(p.interface.px(style::UI))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
                    .child("Activity")
                    .child(tracked(&self.frame, "show-activity".into(), false))
                    .map(|button| activate_button(button, Self::show_machine_activity, cx)),
            )
    }

    fn waiting_stop_button(&self, spec: WaitStopSpec, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let WaitStopSpec {
            el_id,
            control_id,
            aria,
            action,
            enabled,
        } = spec;
        let focus = enabled.then(|| {
            let state = self.model.read(cx).agent.state();
            self.stop_focus()
                .button(state, state.threads(), &el_id, &control_id, cx)
        });
        div()
            .id(SharedString::from(el_id))
            .role(Role::Button)
            .aria_label(aria)
            .aria_disabled(!enabled)
            .relative()
            .flex_none()
            .h(p.grow(22.))
            .px(px(6.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .text_size(p.interface.px(style::SMALL))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(p.muted))
            .when(!enabled, |b| b.opacity(0.45))
            .when_some(focus, |b, focus| {
                b.track_focus(&focus)
                    .cursor_pointer()
                    .focus(style::button_focus(p))
                    .hover(move |s| {
                        s.bg(rgb(style::mix(p.canvas, p.danger(), 0.14)))
                            .text_color(rgb(p.danger()))
                    })
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .map(|button| {
                        activate_with_source(
                            button,
                            move |this, keyboard, w, cx| {
                                this.action(action.clone(), w, cx);
                                if !keyboard {
                                    this.focus_composer(w, cx);
                                }
                            },
                            cx,
                        )
                    })
            })
            .child("Stop")
            .child(self.visible_control(control_id))
    }

    /// Unified animated `Waiting` row above the message box, covering
    /// durable Lever waits and in-turn waiting/background commands with real-time
    /// expandable `Details` and scoped `Stop`.
    pub(super) fn waiting_bar(
        &self,
        controller: &AgentRenderSnapshot,
        view: WaitingView,
        move_stop: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let mut items: Vec<WaitingItem<'_>> = Vec::new();
        if let Some(thread) = state.thread() {
            for wait in state.waits_of(thread) {
                items.push(WaitingItem::Lever(wait));
            }
        }
        if let Some(turn) = state.working_turn() {
            for act in turn.waiting_commands() {
                items.push(WaitingItem::Command {
                    act,
                    child_thread: waiting_child_thread(state, act),
                    unconfirmed: turn.unconfirmed_command(act, None),
                });
            }
        }
        let waits = items.len();
        for (_, act) in state.background_commands() {
            items.push(WaitingItem::Command {
                act,
                child_thread: None,
                unconfirmed: None,
            });
        }
        if items.is_empty() {
            return None;
        }
        let connected = state.connected();
        let can_stop_turn = state.can_stop();
        let today = chrono::Local::now().date_naive();
        let format = crowbar_ui::time_format::current(cx);
        let folded = controller.waits_folded;
        let running = |act: &agent::Act| act.state == agent::types::ActState::Background;
        let total = items.len();
        let commands = total - waits;
        let held = items
            .iter()
            .filter(|item| matches!(item, WaitingItem::Lever(w) if wait_is_held(w)))
            .count();
        let any_active = items.iter().any(|item| match item {
            WaitingItem::Lever(w) => wait_is_active(w),
            WaitingItem::Command { unconfirmed, .. } => unconfirmed.is_none(),
        });
        let row_phase = any_active.then_some(view.shimmer_phase).flatten();
        let summary_icon = if total == 1 {
            match &items[0] {
                WaitingItem::Lever(w) => wait_icon(&w.on),
                WaitingItem::Command { act, .. } => {
                    if act.kind == "wait" {
                        "clock"
                    } else {
                        "terminal"
                    }
                }
            }
        } else if items.iter().any(|item| matches!(item, WaitingItem::Command { .. })) {
            "terminal"
        } else {
            let first = match &items[0] {
                WaitingItem::Lever(w) => wait_icon(&w.on),
                WaitingItem::Command { .. } => "terminal",
            };
            if items.iter().all(|item| match item {
                WaitingItem::Lever(w) => wait_icon(&w.on) == first,
                WaitingItem::Command { .. } => false,
            }) {
                first
            } else {
                "clock"
            }
        };
        let mut reminder = None;
        let mut session = false;
        let summary_text = if total == 1 {
            match &items[0] {
                WaitingItem::Lever(w) => {
                    let title = wait_title(w, today, format);
                    let state = if wait_is_held(w) {
                        Some("held".to_owned())
                    } else if wait_is_passed(w) {
                        Some("passed".to_owned())
                    } else if w.came {
                        Some("came".to_owned())
                    } else {
                        wait_countdown(w, view.now)
                    };
                    if w.on == "session" {
                        session = true;
                    } else if let Some(note) = w.note.as_deref() {
                        let mut status = state.clone().unwrap_or_else(|| "waiting".into());
                        if let Some(first) = status.get_mut(..1) {
                            first.make_ascii_uppercase();
                        }
                        reminder = Some((preview_snippet(note, 48), format!("{status} · {title}")));
                    }
                    if session {
                        let mut summary = title;
                        if let Some(state) = state {
                            let _ = write!(summary, " · {state}");
                        }
                        match w.turns {
                            0 => {}
                            1 => summary.push_str(" · 1 turn"),
                            n => {
                                let _ = write!(summary, " · {n} turns");
                            }
                        }
                        format!("{summary}\n{}", agent::types::WaitWire::JOB_NOTICE)
                    } else {
                        let summary = wait_summary(w.note.as_deref(), &title);
                        match state {
                            Some(state) => format!("Waiting · {summary} ({state})"),
                            None => format!("Waiting · {summary}"),
                        }
                    }
                }
                WaitingItem::Command {
                    unconfirmed: Some(command),
                    ..
                } => format!("Command · {command}"),
                WaitingItem::Command { act, .. } if running(act) => format!("Running · {}", act.display_title()),
                WaitingItem::Command { act, .. } => format!("Waiting · {}", act.display_title()),
            }
        } else if waits == 0 {
            format!("{commands} running")
        } else if commands > 0 {
            let held = if held > 0 {
                format!(" ({held} held)")
            } else {
                String::new()
            };
            format!("{commands} running · {waits} waiting{held}")
        } else if held > 0 {
            format!("Waiting · {total} waits ({held} held)")
        } else {
            format!("Waiting · {total} waits")
        };
        let icon_color = if held > 0 && held == total {
            p.warning()
        } else {
            shimmer::shimmer_icon_color(p, row_phase)
        };
        let details_button = div()
            .id("agent-waits-fold")
            .role(Role::Button)
            .aria_label(match (commands > 0, folded) {
                (true, true) => "Show work details",
                (true, false) => "Hide work details",
                (false, true) => "Show waiting details",
                (false, false) => "Hide waiting details",
            })
            .aria_expanded(!folded)
            .relative()
            .flex_none()
            .tab_index(0)
            .h(p.grow(22.))
            .px(px(6.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_size(p.interface.px(style::SMALL))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(if folded { p.muted } else { p.text }))
            .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
            .child("Details")
            .gap(px(4.))
            .child(disclosure_icon(!folded, p.muted))
            .child(self.visible_control("waits".into()))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .map(|button| {
                activate_with_source(
                    button,
                    |this, keyboard, w, cx| {
                        this.action(ThreadAction::Waits, w, cx);
                        if !keyboard {
                            this.focus_composer(w, cx);
                        }
                    },
                    cx,
                )
            });

        let stop_command = |act: &agent::Act, control_id: String| {
            let (action, control_id, aria) = if running(act) {
                let action = ThreadAction::StopRunning(act.id.clone());
                let id = super::controls::control_id(&action);
                (action, id, "Stop command")
            } else {
                (ThreadAction::StopWaitingTurn, control_id, "Stop waiting command")
            };
            WaitStopSpec {
                el_id: format!("stop-wait-act-{}", act.id),
                control_id,
                aria,
                action,
                enabled: can_stop_turn,
            }
        };
        let single_stop = if move_stop && total > 1 {
            Some(self.stop_button(
                state,
                Some("Stop all"),
                "Stop all work in this thread",
                AgentIntent::StopTurn,
                p,
                cx,
            ))
        } else {
            (total == 1).then(|| match &items[0] {
                WaitingItem::Lever(wait) => self.waiting_stop_button(
                    WaitStopSpec {
                        el_id: format!("end-wait-{}", wait.wait),
                        control_id: format!("end-wait:{}", wait.wait),
                        aria: wait_stop_label(wait),
                        action: ThreadAction::EndWait(wait.wait.clone()),
                        enabled: connected,
                    },
                    p,
                    cx,
                ),
                WaitingItem::Command {
                    act,
                    child_thread: Some(child),
                    ..
                } => self.waiting_stop_button(
                    WaitStopSpec {
                        el_id: format!("stop-wait-act-{}", act.id),
                        control_id: format!("stop-wait-child:{child}"),
                        aria: "Stop delegated task",
                        action: ThreadAction::StopWaitingChild(child.clone()),
                        enabled: connected,
                    },
                    p,
                    cx,
                ),
                WaitingItem::Command {
                    act,
                    child_thread: None,
                    ..
                } => self.waiting_stop_button(stop_command(act, "stop-wait-turn".into()), p, cx),
            })
        };

        let header = div()
            .relative()
            .w_full()
            .px(px(4.))
            .py(px(2.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_none().child(icon(summary_icon, icon_color, 14.)))
            .child(
                div()
                    .id("agent-waiting-summary")
                    .role(Role::Status)
                    .aria_label(summary_text.clone())
                    .flex_1()
                    .min_w_0()
                    .when(!session, |d| d.overflow_hidden().whitespace_nowrap().text_ellipsis())
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(18.))
                    .text_color(rgb(p.muted))
                    .map(|summary| match reminder {
                        Some((note, when)) => summary
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .debug_selector(|| "waiting-note-preview".into())
                                    .w_full()
                                    .truncate()
                                    .child(shimmer::shimmer_text(note, p, row_phase)),
                            )
                            .child(
                                div()
                                    .debug_selector(|| "waiting-condition".into())
                                    .w_full()
                                    .truncate()
                                    .child(when),
                            ),
                        None if session => summary.whitespace_normal().child(summary_text),
                        None => summary.child(shimmer::shimmer_text(summary_text, p, row_phase)),
                    }),
            )
            .child(details_button)
            .when_some(single_stop, gpui::ParentElement::child)
            .when(row_phase.is_some(), |row| {
                row.child(track_shimmer(&self.frame, ShimmerArea::Chrome))
            });

        let mut container = div().w_full().flex().flex_col().gap(px(6.)).child(header);
        if !folded {
            let log = |act: &agent::Act, tail, cx: &mut Context<Self>| {
                self.live_tail_box(
                    state,
                    (&format!("wait-act:{}", act.id), &format!("wait-detail:{}", act.id)),
                    view.log_size,
                    tail,
                    p,
                    cx,
                )
            };
            if let [WaitingItem::Command { act, .. }] = items.as_slice()
                && act.shows_live_tail()
                && let Some(tail) = act.formatted_detail()
            {
                return Some(container.child(log(act, tail, cx)));
            }
            let mut rows = div()
                .id("agent-waits-rows")
                .w_full()
                .max_h((view.log_size.height + px(78.)).min(px(WAITS_DETAILS_MAX)))
                .overflow_y_scroll()
                .rounded(px(style::RADIUS_M))
                .bg(rgb(style::block_fill(p)))
                .px(px(10.))
                .py(px(8.))
                .flex()
                .flex_col()
                .gap(px(8.));
            if let [WaitingItem::Lever(wait)] = items.as_slice()
                && !wait.jobs.is_empty()
            {
                return Some(
                    container.child(
                        rows.text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(18.))
                            .text_color(rgb(p.text))
                            .child(job_label(wait, today, format)),
                    ),
                );
            }
            let mut turn_stop_emitted = false;
            for (ix, item) in items.iter().enumerate() {
                match item {
                    WaitingItem::Lever(wait) => {
                        let (line, tone) = wait_detail_line(wait, today, view.now, format);
                        let title = wait_title(wait, today, format);
                        let color = match tone {
                            WaitTone::Held => p.warning(),
                            WaitTone::Came => p.focus,
                            WaitTone::Quiet => p.muted,
                        };
                        let stop = (total > 1).then(|| {
                            self.waiting_stop_button(
                                WaitStopSpec {
                                    el_id: format!("end-wait-{}", wait.wait),
                                    control_id: format!("end-wait:{}", wait.wait),
                                    aria: wait_stop_label(wait),
                                    action: ThreadAction::EndWait(wait.wait.clone()),
                                    enabled: connected,
                                },
                                p,
                                cx,
                            )
                        });
                        rows = rows.child(
                            div()
                                .w_full()
                                .flex_none()
                                .flex()
                                .when(wait.note.is_some(), Styled::items_start)
                                .when(wait.note.is_none(), Styled::items_center)
                                .gap(px(8.))
                                .child(div().flex_none().child(icon(
                                    wait_icon(&wait.on),
                                    if tone == WaitTone::Held { color } else { p.muted },
                                    14.,
                                )))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.))
                                        .text_size(p.interface.px(style::SMALL))
                                        .line_height(p.interface.line(18.))
                                        .text_color(rgb(p.text))
                                        .child(div().text_ellipsis().line_clamp(2).child(title))
                                        .child(
                                            div()
                                                .text_size(p.interface.px(style::META))
                                                .line_height(p.interface.line(16.))
                                                .text_color(rgb(color))
                                                .when(wait.retry_turn.is_none(), Styled::text_ellipsis)
                                                .child(line),
                                        )
                                        .children(note_label(wait, "agent", today, format)),
                                )
                                .when_some(stop, gpui::ParentElement::child),
                        );
                    }
                    WaitingItem::Command {
                        act,
                        child_thread,
                        unconfirmed,
                    } => {
                        let stop = (total > 1).then(|| match child_thread {
                            Some(child) => self.waiting_stop_button(
                                WaitStopSpec {
                                    el_id: format!("stop-wait-act-{}", act.id),
                                    control_id: format!("stop-wait-child:{child}"),
                                    aria: "Stop delegated task",
                                    action: ThreadAction::StopWaitingChild(child.clone()),
                                    enabled: connected,
                                },
                                p,
                                cx,
                            ),
                            None => {
                                let control = if turn_stop_emitted {
                                    format!("stop-wait-turn:{ix}")
                                } else {
                                    turn_stop_emitted = true;
                                    "stop-wait-turn".into()
                                };
                                self.waiting_stop_button(stop_command(act, control), p, cx)
                            }
                        });
                        let status = if running(act) {
                            "In the background"
                        } else if unconfirmed.is_some() {
                            "Command details"
                        } else if child_thread.is_some() {
                            "Waiting on delegated task"
                        } else {
                            "Running in this turn"
                        };
                        let mut block = div().w_full().flex().flex_col().gap(px(6.)).child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_none().child(icon(
                                    if act.kind == "wait" { "clock" } else { "terminal" },
                                    p.muted,
                                    14.,
                                )))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.))
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .font(literal_font(p.mono))
                                                .text_size(p.mono.px(style::SMALL))
                                                .line_height(p.mono.line(18.))
                                                .text_color(rgb(p.text))
                                                .text_ellipsis()
                                                .child(unconfirmed.map_or_else(|| act.display_title(), str::to_owned)),
                                        )
                                        .child(
                                            div()
                                                .text_size(p.interface.px(style::META))
                                                .line_height(p.interface.line(16.))
                                                .text_color(rgb(p.muted))
                                                .child(status),
                                        ),
                                )
                                .when_some(stop, gpui::ParentElement::child),
                        );
                        if act.shows_live_tail() {
                            if let Some(tail) = act.formatted_detail() {
                                block = block.child(log(act, tail, cx));
                            } else {
                                block = block.child(
                                    div()
                                        .text_size(p.interface.px(style::META))
                                        .text_color(rgb(p.muted))
                                        .child("Waiting for output…"),
                                );
                            }
                        }
                        rows = rows.child(block);
                    }
                }
            }
            container = container.child(rows);
        }
        Some(container)
    }

    pub(super) fn stop_control(
        &self,
        state: &agent::AgentState,
        narrow: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (label, tip) = match state.task_parent() {
            None => ("Stop", "Stop"),
            Some(task) if task.independent => ("Stop thread", "Stop this thread and the work it gave to other threads"),
            Some(_) => ("Stop task", "Stop this task and the work it gave to other threads"),
        };
        self.stop_button(
            state,
            Some(if narrow { "Stop" } else { label }),
            if state.attached_work() { tip } else { label },
            AgentIntent::StopTurn,
            p,
            cx,
        )
    }

    pub(super) fn stop_button(
        &self,
        state: &agent::AgentState,
        label: Option<&'static str>,
        tip: &'static str,
        intent: AgentIntent,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (id, element, in_thread): (String, String, bool) = match &intent {
            AgentIntent::StopParent { .. } => ("stop-parent".into(), "stop-review-parent".into(), false),
            AgentIntent::WithdrawTask { task, .. } => {
                (format!("withdraw-task:{task}"), format!("withdraw-task:{task}"), true)
            }
            AgentIntent::StopGroup { group, .. } => {
                (format!("stop-group:{group}"), format!("stop-group:{group}"), true)
            }
            _ => ("stop".into(), "stop-agent-turn".into(), false),
        };
        let focus = self
            .stop_focus()
            .button(state, self.model.read(cx).agent.state().threads(), &element, &id, cx);
        div()
            .id(SharedString::from(element))
            .relative()
            .flex_none()
            .role(Role::Button)
            .aria_label(tip)
            .track_focus(&focus)
            .focus(style::button_focus(p))
            .h(if label.is_none() {
                px(style::CONTROL)
            } else {
                p.grow(style::CONTROL)
            })
            .when(label.is_none(), |b| {
                b.w(px(style::CONTROL))
                    .rounded_full()
                    .bg(rgb(style::mix(field_fill(p), p.danger(), 0.13)))
            })
            .when(label.is_some(), |b| {
                b.px(px(9.))
                    .gap(px(6.))
                    .text_size(p.interface.px(style::SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .rounded(px(style::RADIUS_M))
                    .bg(rgb(style::stop_fill(p)))
            })
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| {
                s.bg(rgb(style::mix(p.canvas, p.danger(), 0.21)))
                    .text_color(rgb(p.danger()))
            })
            .child(div().size(px(9.)).rounded(px(2.)).bg(rgb(p.danger())))
            .children(label)
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into())
            .child(tracked(&self.frame, id, in_thread))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .map(|button| {
                activate_once(
                    button,
                    move |this, w, cx| {
                        this.dispatch_intent(intent.clone(), w, cx);
                        this.focus_composer(w, cx);
                    },
                    cx,
                )
            })
    }

    fn question_button(
        &self,
        question: &agent::PendingQuestionSnapshot,
        label: &'static str,
        advance: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ready = self.reachable
            && !question.sending
            && (!advance
                || if question.is_last_question {
                    question.is_complete
                } else {
                    question.can_advance
                });
        let request = question.request_id.clone();
        let intent = if advance {
            AgentIntent::QuestionAdvance { request }
        } else {
            AgentIntent::QuestionPrevious { request }
        };
        let activate = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            if this.answering_question(cx) {
                this.cancel_question_auto_advance();
                this.dispatch_intent(intent.clone(), w, cx);
                this.focus_composer(w, cx);
            }
        };
        let id = if advance { "submit-answer" } else { "previous-question" };
        let key = self.decision_focus().map_or_else(
            || ElementId::from(id),
            |focus| ElementId::from((ElementId::from(&focus.panel), id)),
        );
        div()
            .id(key)
            .role(Role::Button)
            .aria_label(label)
            .aria_disabled(!ready)
            .relative()
            .child(tracked(&self.frame, id.into(), false))
            .h(p.grow(28.))
            .px(px(if advance { 11. } else { 9. }))
            .rounded(px(style::RADIUS_M))
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .justify_center()
            .text_size(p.interface.px(style::SMALL))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(p.text))
            .when(advance, |b| {
                b.font_weight(FontWeight::SEMIBOLD)
                    .when(ready, |b| b.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
                    .when(!ready, |b| {
                        b.bg(rgb(style::mix(field_fill(p), p.line, 0.5)))
                            .text_color(rgb(p.muted))
                    })
            })
            .when(!ready, |b| b.opacity(0.45))
            .when(ready, |b| {
                let key = if advance {
                    DecisionButton::Submit
                } else {
                    DecisionButton::Previous
                };
                self.decision_button(b.tab_index(0), key, cx)
                    .cursor_pointer()
                    .focus(move |s| s.border_color(rgb(if advance { p.on_accent } else { p.focus })))
                    .hover(move |s| {
                        s.bg(rgb(if advance {
                            style::mix(p.accent, p.text, 0.08)
                        } else {
                            style::hover_fill(p)
                        }))
                    })
                    .map(|button| activate_once(button, activate, cx))
            })
            .child(label)
    }

    fn launch_notice(&self, controller: &AgentRenderSnapshot, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        use crate::agent::controller::LaunchNotice;

        let notice = controller.launch.as_ref()?;
        let enabled = controller.state.connected() && !controller.state.is_busy();
        let row = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(p.interface.px(style::SMALL));
        let status = |label: String, role| {
            div()
                .id("launch-status")
                .role(role)
                .aria_label(label.clone())
                .flex_1()
                .min_w_0()
                .max_h(p.grow(90.))
                .overflow_y_scroll()
                .text_color(rgb(p.muted))
                .child(label)
        };
        let (row, key) = match notice {
            LaunchNotice::Starting => return Some(row.child(status("Starting a thread…".into(), Role::Status))),
            LaunchNotice::Unconfirmed { key, reason } => {
                let label = match reason {
                    Some(reason) => format!("Launch unconfirmed. {reason}"),
                    None => "Launch unconfirmed.".into(),
                };
                (
                    row.child(status(label, Role::Alert)).child(
                        self.button(
                            "retry-launch",
                            "Retry launch",
                            ThreadAction::RetryLaunch(key.clone()),
                            enabled,
                            p,
                            cx,
                        )
                        .flex_none()
                        .aria_description("Start the thread if needed or recover the same link."),
                    ),
                    key,
                )
            }
            LaunchNotice::Started { thread, title } => {
                let id = format!("launched-thread:{thread}");
                let target = thread.clone();
                let link = forks::relation(&id, format!("Open thread · {title}"), enabled, p)
                    .flex_1()
                    .child(self.control(id, false))
                    .when(enabled, |button| {
                        activate_button(
                            button,
                            move |this, w, cx| {
                                this.action(ThreadAction::VisitActivity(target.clone()), w, cx);
                            },
                            cx,
                        )
                    });
                (row.child(link), thread)
            }
        };
        let dismiss = ThreadAction::DismissLaunch(key.clone());
        Some(
            row.child(
                self.button("dismiss-launch", "", dismiss, !controller.state.is_busy(), p, cx)
                    .aria_label("Dismiss launch notice")
                    .flex_none()
                    .px(px(6.))
                    .child(icon("close", p.muted, 14.)),
            ),
        )
    }

    fn message_check(&self, controller: &AgentRenderSnapshot, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let retry = controller.retryable_receipt.as_ref();
        let label = if retry.is_some() {
            if controller.receipt_elsewhere {
                "Another message’s delivery is unconfirmed."
            } else {
                "Delivery unconfirmed."
            }
        } else if controller.checking_receipt {
            if controller.receipt_elsewhere {
                "Checking delivery of another message…"
            } else if controller.state.thread().is_some() {
                "Checking whether Lever saved the goal message…"
            } else {
                "Checking whether Lever saved the first message…"
            }
        } else if controller.checking_commands {
            "Checking available commands…"
        } else if controller.checking_start {
            controller.start_check()
        } else {
            return None;
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .id("message-check")
                        .role(if retry.is_some() { Role::Alert } else { Role::Status })
                        .aria_label(label)
                        .min_w_0()
                        .flex_1()
                        .text_color(rgb(if retry.is_some() { p.text } else { p.muted }))
                        .text_size(p.interface.px(style::SMALL))
                        .child(label),
                )
                .when_some(retry, |row, key| {
                    row.child(
                        self.button(
                            "check-delivery",
                            "Check delivery",
                            ThreadAction::CheckDelivery(key.clone()),
                            true,
                            p,
                            cx,
                        )
                        .flex_none()
                        .aria_description("Check whether Lever saved the message without sending it again."),
                    )
                }),
        )
    }

    /// The message box, with the list above it and what the thread runs on
    /// under what is typed.
    pub(super) fn composer_area(
        &self,
        controller: &AgentRenderSnapshot,
        view: ComposerView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let ComposerView {
            layout,
            back_in_panel,
            column,
            room,
            focused,
            waiting,
            palette: p,
        } = view;
        let state = &controller.state;
        let is_child = state.task_parent().is_some();
        let has_message = !controller.draft.trim().is_empty()
            || !controller.staged_quotes.is_empty()
            || !controller.staged_images.is_empty()
            || !controller.staged_documents.is_empty()
            || !controller.staged_secrets.is_empty();
        let blocked = if let Some(reason) = self.quote_send_blocker(cx) {
            Some(reason)
        } else if controller.menu.as_ref().is_some_and(|menu| !menu.enter_sends) {
            Some("Choose an item or press Escape")
        } else if agent::slash::is_drawer_command(controller.draft.trim_end()) {
            Some("Press Enter to use this drawer command")
        } else {
            controller
                .send_blocker()
                .or((!has_message).then_some("Write a message first"))
        };
        let can_send = blocked.is_none();
        let available = attachments::decision_height(controller, window, p);
        let ask = self.docked_ask(controller);
        let answering = layout == ComposerLayout::Question;
        let minimal = layout.decision() || answering;
        let folded = layout == ComposerLayout::ToolsButton;
        let single_line = folded || layout.decision();
        let review_draft = layout == ComposerLayout::DecisionWithDraftButton;
        let tools = folded && self.composer_tools_open();
        let with_children = !is_child && state.attached_work() && controller.pending_question.is_none();
        let move_stop = waiting.is_some()
            && controller.waits_folded
            && !minimal
            && !tools
            && !is_child
            && state.can_stop()
            && state.only_multiple_background_commands();
        let stop_control = (state.can_stop() && !is_child && !move_stop).then(|| {
            let tip = if state.attached_work() {
                "Stop all work in this thread and its attached threads"
            } else if state.background_commands().next().is_some() {
                "Stop thread"
            } else {
                "Stop"
            };
            let label = with_children
                .then_some("Stop all")
                .or_else(|| (column < 580.).then_some("Stop"));
            self.stop_button(
                state,
                label.filter(|_| layout == ComposerLayout::Full),
                tip,
                AgentIntent::StopTurn,
                p,
                cx,
            )
        });
        let ordinary_message = !agent::slash::is_command(&controller.draft, state);
        let check_folder = can_send
            && ordinary_message
            && checks_folder_on_send(controller)
            && (state.draft_project().is_some() || state.error().is_some());
        let check_label = check_folder.then(|| {
            if checks_access_before_send(controller) {
                "Check access"
            } else {
                "Check & send"
            }
        });
        let show_quote_pill = can_send && ordinary_message && !controller.staged_quotes.is_empty() && column >= 520.;
        let quote_label = if state.queues_follow_up() { "Queue" } else { "Send" };
        let send_label = check_label.or(show_quote_pill.then_some(quote_label));
        let listed_stop = layout == ComposerLayout::Full
            && !is_child
            && controller
                .menu
                .as_ref()
                .is_some_and(|menu| menu.items.iter().any(|item| item.id == "command:stop"));
        let keep_stop_room = stop_control.is_some() || listed_stop;
        let stop_room = match (keep_stop_room, with_children) {
            (true, true) => 84.,
            (true, false) => 36.,
            (false, _) => 0.,
        };
        let quote_room = if show_quote_pill { 60. } else { 0. };
        let send = if let Some(ref pq) = controller.pending_question {
            let compact = column < 520.;
            let primary_label = if pq.sending {
                "Submitting…"
            } else if !pq.is_last_question {
                if compact { "Next" } else { "Next question" }
            } else if answering || (compact && (!is_child || pq.question_count > 1)) {
                "Submit"
            } else if pq.question_count > 1 {
                "Submit answers"
            } else {
                "Submit answer"
            };
            let mut actions = div().flex_none().ml_auto().flex().items_center().gap(px(6.));
            if pq.question_index > 0 {
                actions = actions.child(self.question_button(pq, "Previous", false, p, cx));
            }
            if let Some(stop_btn) = stop_control {
                actions = actions.child(stop_btn);
            }
            actions
                .child(self.question_button(pq, primary_label, true, p, cx))
                .into_any_element()
        } else {
            let send_message = |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                if this.quote_editing_id().is_some() {
                    this.confirm_quote_popover(w, cx);
                }
                this.dispatch_intent(AgentIntent::Enter, w, cx);
                this.focus_composer(w, cx);
            };
            let enter_sends = can_send && controller.share_menu.is_none() && !self.picker_open;
            let tip = send_tip(controller, blocked, ordinary_message, enter_sends);
            let tip_view = style::Tip::new(tip.clone(), p).live("send-message-tip", window, cx);
            let send_btn = div()
                .id("send-agent-message")
                .role(Role::Button)
                .aria_label(check_label.unwrap_or("Send message"))
                .aria_description(tip)
                .when(enter_sends, |b| b.aria_keyshortcuts("Enter"))
                .tooltip(move |_, _| tip_view.clone().into())
                .aria_disabled(!can_send)
                .border_1()
                .border_color(transparent_black())
                .relative()
                .flex_none()
                .h(if check_folder || send_label.is_some() {
                    p.grow(style::CONTROL)
                } else {
                    px(style::CONTROL)
                })
                .when(check_folder, |btn| btn.px(px(if column < 340. { 6. } else { 12. })))
                .when(!check_folder && send_label.is_some(), |btn| {
                    btn.pl(px(12.)).pr(px(10.)).gap(px(5.))
                })
                .when(send_label.is_none(), |btn| btn.w(px(style::CONTROL)))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .when(can_send, |btn| {
                    btn.bg(rgb(p.accent))
                        .tab_index(0)
                        .focus(move |s| s.border_color(rgb(style::primary_focus(p))))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .map(|button| activate_once(button, send_message, cx))
                        .when_some(send_label, |btn, label| {
                            btn.text_size(p.interface.px(style::SMALL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.on_accent))
                                .child(div().debug_selector(|| format!("send-label:{label}")).child(label))
                        })
                        .when(!check_folder, |btn| {
                            btn.child(icon(
                                "arrow-up",
                                p.on_accent,
                                if send_label.is_some() { 14. } else { 16. },
                            ))
                        })
                })
                .when(!can_send, |btn| {
                    style::keep_focus(btn)
                        .bg(rgb(style::mix(field_fill(p), p.line, 0.28)))
                        .child(icon(
                            if controller.intake_progress.is_some() {
                                "clock"
                            } else {
                                "arrow-up"
                            },
                            p.muted,
                            16.,
                        ))
                })
                .child(tracked(&self.frame, "send".into(), false));
            let send_btn = if let Some(shown) = ask.filter(|_| review_draft) {
                let shown = shown.clone();
                let button = style::icon_button("review-draft", "paperclip", "Review draft before sending", true, p)
                    .aria_keyshortcuts("Enter")
                    .child(tracked(&self.frame, "review-draft".into(), false));
                activate_once(button, move |this, w, cx| this.review_draft(&shown, w, cx), cx)
            } else {
                send_btn
            };
            if keep_stop_room {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(listed_stop, |row| row.min_h(p.grow(style::CONTROL)))
                    .children(stop_control)
                    .child(send_btn)
                    .into_any_element()
            } else {
                send_btn.into_any_element()
            }
        };
        let short = available < p.grow(560.);
        let tight = ask.is_some_and(|ask| !ask.collapsed && asks::is_tight(ask, available, p));
        let compact = tight || short_display(window, p);
        let lists_threads = ask.is_some_and(|ask| ask.needs_height());
        let limit_input = (short && ask.is_some_and(|a| !a.collapsed))
            || (lists_threads && available < p.grow(860.))
            || (controller.share_menu.is_some() && !self.picker_open && available < p.grow(640.))
            || (compact && !state.turns().is_empty() && attachments::has_material(controller));
        let stacked = check_folder || column < 606. + stop_room + quote_room || controller.pending_question.is_some();
        let compact_toolbar = is_child || state.side_draft().is_some() || state.fixed_harness_problem().is_some();
        let inline_actions = single_line || (tight && stacked && !compact_toolbar);
        let inline_settings = inline_actions && controller.pending_question.is_none();
        let settings = self.settings(
            state,
            view,
            inline_settings && !single_line,
            picker::ComposerModelTip(self.model.clone(), self.height()),
            cx,
        );
        let mut buttons = if (single_line && !tools) || answering {
            None
        } else {
            self.composer_action_buttons(controller, p, cx)
        };
        let mut beside_input = if inline_actions && !single_line {
            buttons.take()
        } else {
            None
        };
        let progress = controller
            .intake_progress
            .filter(|_| !inline_settings && self.private_entry().is_none())
            .map(|label| {
                div()
                    .id("intake-progress")
                    .role(Role::Status)
                    .aria_label(label)
                    .min_w_0()
                    .truncate()
                    .text_size(p.interface.px(style::META))
                    .text_color(rgb(p.muted))
                    .child(label)
            });
        let mut toolbar = div()
            .w_full()
            .pl(px(12.))
            .pr(px(8.))
            .when(check_folder && column < 360., |row| row.px(px(4.)))
            .pb(px(if compact { 4. } else { 8. }))
            .when(inline_actions, |row| row.px(px(6.)).pb(px(2.)))
            .flex();
        toolbar = if single_line {
            beside_input = Some(div().flex_none().child(send));
            toolbar.flex_col().gap(px(2.)).child(settings).children(buttons)
        } else if answering {
            toolbar.px(px(3.)).pt(px(2.)).pb(px(1.)).items_center().child(send)
        } else if is_child && let Some(q) = &controller.pending_question {
            toolbar
                .pr(px(12.))
                .items_center()
                .justify_between()
                .child(progress.unwrap_or_else(|| {
                    div()
                        .id("answer-hint")
                        .flex_1()
                        .min_w_0()
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .when(
                            !q.active_question.multi_select
                                && !q.active_question.options.is_empty()
                                && q.question_count == 1
                                && !q.collapsed,
                            |note| {
                                note.child(if q.custom_answer.trim().is_empty() {
                                    "Options submit immediately"
                                } else {
                                    "Enter to submit"
                                })
                            },
                        )
                }))
                .child(send)
        } else if compact_toolbar {
            let mode = is_child && state.mode_options_available();
            toolbar
                .items_center()
                .justify_between()
                .when(is_child, |row| row.gap(px(4.)))
                .when(mode, |row| row.child(settings))
                .child(buttons.unwrap_or_else(div).when(mode, |buttons| buttons.mr(px(8.))))
                .children(progress)
                .child(send)
        } else if stacked && !inline_settings {
            toolbar
                .flex_col()
                .gap(px(if compact {
                    2.
                } else if short {
                    6.
                } else {
                    8.
                }))
                .child(
                    div()
                        .debug_selector(|| "composer-settings-row".into())
                        .flex()
                        .child(settings),
                )
                .child(
                    div()
                        .debug_selector(|| "composer-actions-row".into())
                        .flex()
                        .items_center()
                        .justify_between()
                        .when(check_folder || controller.pending_question.is_some(), |row| {
                            row.flex_wrap().gap_y(px(4.))
                        })
                        .child(buttons.unwrap_or_else(div))
                        .children(progress)
                        .child(send),
                )
        } else {
            toolbar
                .items_center()
                .gap(px(4.))
                .child(settings)
                .when_some(buttons, |row, btns| row.child(btns.mr(px(8.))))
                .children(progress)
                .child(send)
        };
        let question = ask.and_then(|ask| match &ask.kind {
            agent::PendingAskKind::Question(pq) => Some(pq),
            _ => None,
        });
        let menu = shown_list(
            self.picker_open || controller.share_menu.is_some(),
            controller.menu.as_ref(),
        );
        let list_open = self.picker_open || controller.share_menu.is_some() || menu.is_some();
        let ask_with_warnings = ask.is_some_and(|ask| !ask.collapsed) && !controller.overlaps().is_empty();
        let area = div()
            .when_else(
                list_open || tight || ask_with_warnings,
                |d| d.flex().flex_col().min_h_0(),
                gpui::Styled::flex_none,
            )
            .when(minimal, Styled::flex_1)
            .w_full()
            .pt(px(if compact { 2. } else { 4. }))
            .pb(if compact { px(4.) } else { room.below })
            .when(single_line || answering, |area| area.py(px(1.)));
        let roomy = question.is_none() && !inline_actions && ask.is_none_or(|a| a.collapsed);
        let menu_width = |menu: Div| menu.max_w(p.grow(style::CARD_MAX));
        let share_menu = |menu| menu_width(menu).self_end().debug_selector(|| "share-menu".into());
        area.child(
            div()
                .min_h_0()
                .w(px(column - 2. * style::GUTTER))
                .when(single_line || answering, |d| d.w(px(column - 8.)))
                .when(minimal, Styled::flex_1)
                .mx_auto()
                .flex()
                .flex_col()
                .gap(px(8.))
                .when(!self.reachable, |d| d.opacity(0.6))
                .when_some(menu, |d, menu| {
                    d.child(menu_width(self.list_panel(controller, menu, column, p, window, cx)))
                })
                .when(self.picker_open, |d| {
                    d.child(menu_width(self.picker_panel(controller, column, p, window, cx)))
                })
                .when(
                    controller.share_menu == Some(ShareMenuKind::Clipboard) && !self.picker_open,
                    |d| d.child(share_menu(self.share_menu_panel(controller, short, p, cx))),
                )
                .when(
                    controller.share_menu == Some(ShareMenuKind::Visual) && !self.picker_open,
                    |d| {
                        d.child(share_menu(
                            self.visual_share_menu_panel(controller, false, short, p, cx),
                        ))
                    },
                )
                .when(
                    controller.share_menu == Some(ShareMenuKind::Use) && !self.picker_open,
                    |d| d.child(share_menu(self.visual_share_menu_panel(controller, true, short, p, cx))),
                )
                .when_some(
                    waiting
                        .filter(|_| !minimal && !tools)
                        .and_then(|w| self.waiting_bar(controller, w, move_stop, p, cx)),
                    gpui::ParentElement::child,
                )
                .when_some(self.message_check(controller, p, cx), gpui::ParentElement::child)
                .when(!minimal && !tools && !list_open && ask.is_none(), |area| {
                    area.when_some(self.launch_notice(controller, p, cx), gpui::ParentElement::child)
                        .children(self.work_place_note(controller, short, p, cx))
                        .children(action_notice(self, controller, p, cx))
                })
                .child(
                    div()
                        .w_full()
                        .when(list_open, gpui::Styled::flex_none)
                        .when(minimal, Styled::flex_1)
                        .flex()
                        .flex_col()
                        .gap(px(if question.is_some() {
                            0.
                        } else if minimal || folded {
                            3.
                        } else if tight {
                            4.
                        } else {
                            8.
                        }))
                        .when_some(ask.filter(|_| !tools), |d, ask| {
                            let alert =
                                state.error().is_some() || state.missing_model().is_some() || !state.connected();
                            let reserved = if alert {
                                210.
                            } else if short && !is_child {
                                match ask.kind {
                                    agent::PendingAskKind::Request { .. } => 144.,
                                    _ => 120.,
                                }
                            } else {
                                152.
                            };
                            let back = back_in_panel.then(|| {
                                self.thread_back_button(ThreadAction::BackFromVisit, false, p, cx)
                                    .when_some(self.decision_focus(), |button, focus| button.track_focus(&focus.back))
                                    .ml(px(0.))
                            });
                            d.min_h_0()
                                .when(!tight, |d| {
                                    let space = window.viewport_size().height - px(reserved - 12.) - room.below;
                                    d.max_h((space - tasks::overlap_space(controller, p)).max(px(270.)))
                                })
                                .child(
                                    self.pending_ask_panel(controller, ask, back, p, window, cx)
                                        .when_some(decisions::panel_context(controller, window, p), |panel, label| {
                                            panel
                                                .when(
                                                    !matches!(ask.kind, agent::PendingAskKind::QuestionPrompt { .. }),
                                                    |panel| panel.role(Role::Group).aria_label(label.clone()),
                                                )
                                                .tooltip(move |_, cx| {
                                                    cx.new(|_| style::Tip::new(label.clone(), p)).into()
                                                })
                                        })
                                        .when(minimal, |d| d.flex_1().min_h_0()),
                                )
                        })
                        .child(
                            div()
                                .w_full()
                                .flex_none()
                                .debug_selector(|| "composer-surround".into())
                                .when(roomy, |d| {
                                    d.min_h(if limit_input { px(0.) } else { room.height })
                                        .on_mouse_down(MouseButton::Left, cx.listener(Self::write_from))
                                })
                                .rounded_b(px(style::RADIUS_L))
                                .when(question.is_none(), |d| d.rounded_t(px(style::RADIUS_L)))
                                .bg(rgb(if state.instance_unusable().is_some() {
                                    style::mix(field_fill(p), p.canvas, 0.6)
                                } else {
                                    field_fill(p)
                                }))
                                .border_l_1()
                                .border_r_1()
                                .border_b_1()
                                .when(question.is_none(), gpui::Styled::border_t_1)
                                .when(state.instance_unusable().is_some(), gpui::Styled::border_dashed)
                                .border_color(rgb(
                                    if focused && self.reachable && !self.picker_open && controller.share_menu.is_none()
                                    {
                                        if state.task_parent().is_some() && !controller.draft.is_empty() {
                                            evidence::link_ink(p)
                                        } else {
                                            style::mix(field_fill(p), p.focus, 0.42)
                                        }
                                    } else {
                                        style::mix(p.canvas, p.line, 0.2)
                                    },
                                ))
                                .when_some(question, |d, q| {
                                    d.bg(rgb(style::block_fill(p)))
                                        .border_color(rgb(super::asks::ask_border(p, self.reachable && !q.sending)))
                                })
                                .flex()
                                .flex_col()
                                .when_some(self.active_shares_strip(controller, p, cx), |box_div, strip| {
                                    box_div.child(strip.when(tight, |d| d.py(px(2.))))
                                })
                                .when(question.is_none() && !review_draft, |b| {
                                    b.when_some(
                                        self.staged_material(
                                            controller,
                                            column - if single_line { 10. } else { 2. * style::GUTTER + 2. },
                                            list_open || ask.is_some_and(|a| !a.collapsed),
                                            p,
                                            window,
                                            cx,
                                        ),
                                        gpui::ParentElement::child,
                                    )
                                })
                                .when_some(controller.recheck.filter(|_| ask.is_none()), |b, recheck| {
                                    let Some(child) = state.thread() else {
                                        return b;
                                    };
                                    let label = match recheck {
                                        RecheckState::Unavailable => "Recheck · Assignment unavailable".into(),
                                        RecheckState::Busy => "Recheck · Task busy".into(),
                                        RecheckState::Ready => state.shown_model().map_or_else(
                                            || "Recheck draft".into(),
                                            |model| {
                                                format!(
                                                    "Recheck draft · {}",
                                                    super::picker::short_model_name(&state.model_label(&model))
                                                )
                                            },
                                        ),
                                    };
                                    let ink = if recheck == RecheckState::Unavailable {
                                        p.warning()
                                    } else {
                                        evidence::link_ink(p)
                                    };
                                    b.child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .px(px(12.))
                                            .pt(px(5.))
                                            .mb(px(-6.))
                                            .child(
                                                div()
                                                    .id("recheck-status")
                                                    .role(Role::Status)
                                                    .aria_label(label.clone())
                                                    .text_size(p.interface.px(style::SMALL))
                                                    .text_color(rgb(ink))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .min_w_0()
                                                    .text_ellipsis()
                                                    .child(label),
                                            )
                                            .when(controller.unedited_recheck && !state.sending(), |row| {
                                                row.child(
                                                    self.evidence_action(
                                                        ThreadAction::ClearRecheck(child.into()),
                                                        "Clear".into(),
                                                        true,
                                                        p,
                                                        cx,
                                                    )
                                                    .aria_label("Clear the prepared recheck draft"),
                                                )
                                            }),
                                    )
                                })
                                .child(if let Some(q) = question {
                                    self.answer_field(self.input.clone(), q, view, available, beside_input, cx)
                                } else if inline_actions {
                                    div()
                                        .w_full()
                                        .h(composer::box_height(1, p))
                                        .flex_none()
                                        .pl(px(10.))
                                        .pr(px(6.))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .when(folded, |row| {
                                            row.px(px(2.))
                                                .gap(px(2.))
                                                .child(self.composer_tools_button(tools, p, cx))
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .h_full()
                                                .flex()
                                                .flex_col()
                                                .child(self.input.clone()),
                                        )
                                        .children(beside_input)
                                } else {
                                    div()
                                        .w_full()
                                        .px(px(12.))
                                        .pt(px(10.))
                                        .pb(px(6.))
                                        .min_h(p.grow(40.))
                                        .when(roomy, |d| d.flex_grow(1.).flex().flex_col().cursor_text())
                                        .when(limit_input, |d| {
                                            d.flex()
                                                .flex_col()
                                                .py(px(5.))
                                                .max_h(px(10.) + composer::box_height(2, p))
                                        })
                                        .when(tight, |d| {
                                            let height = composer::box_height(1, p) + px(4.);
                                            d.py(px(2.)).min_h(height).max_h(height)
                                        })
                                        .child(self.input.clone())
                                })
                                .when(
                                    state.task_parent().is_some()
                                        && ask.is_none()
                                        && (!controller.draft.trim().is_empty()
                                            || !controller.staged_quotes.is_empty()),
                                    |b| {
                                        b.child(
                                            div()
                                                .id("review-send-effect")
                                                .role(Role::Label)
                                                .aria_label("Messages sent to a Model can’t be recalled.")
                                                .px(px(12.))
                                                .pb(px(4.))
                                                .text_size(p.interface.px(style::SMALL))
                                                .line_height(p.interface.line(17.))
                                                .text_color(rgb(p.muted))
                                                .child("Messages sent to a Model can’t be recalled."),
                                        )
                                    },
                                )
                                .when(!single_line || tools, |b| b.child(toolbar)),
                        ),
                ),
        )
    }

    fn write_from(&mut self, press: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !w.default_prevented() {
            w.prevent_default();
            self.focus_composer(w, cx);
            self.input.update(cx, |input, cx| input.press(press, cx));
        }
    }

    fn composer_tools_button(&self, expanded: bool, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let icon = if expanded { "chevron-up" } else { "more" };
        let button = style::icon_button("composer-tools", icon, "Message tools and model settings", true, p)
            .aria_expanded(expanded)
            .child(tracked(&self.frame, "composer-tools".into(), false));
        activate_once(button, Self::toggle_composer_tools, cx)
    }

    pub(super) fn review_draft(&mut self, shown: &agent::PendingAskSnapshot, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .answering_ask(&shown.link.thread, cx)
            .is_some_and(|ask| !ask.collapsed && shown.same_request(&ask))
        {
            self.dispatch_intent(AgentIntent::AskToggleCollapsed, w, cx);
            self.focus_composer(w, cx);
        }
    }

    fn fixed_harness_actions(
        &self,
        state: &agent::AgentState,
        problem: agent::InstanceUnusable,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = problem.chip_label();
        let hint = problem.fixed_harness_hint();
        let (id, label, glyph, action) = if let Some(harness) = state.active_needs_sign_in() {
            (
                "sign-in",
                "Sign in",
                "terminal",
                ThreadAction::SignIn(Some(harness.config.id.clone())),
            )
        } else if problem.fixable_in_settings() {
            (
                "composer-lever-settings",
                "Lever Settings",
                "gear",
                ThreadAction::OpenSettings {
                    page: Some("harnesses".into()),
                },
            )
        } else {
            ("composer-new-thread", "New thread", "new-thread", ThreadAction::New)
        };
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(p.interface.px(style::SMALL))
            .child(
                div()
                    .id("fixed-harness-status")
                    .role(Role::Status)
                    .aria_label(status.clone())
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_color(rgb(p.muted))
                    .child(status.clone())
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(status.clone(), p)).into()),
            )
            .when(
                !matches!(problem, agent::InstanceUnusable::CheckingSignIn { .. }),
                |row| {
                    row.child(
                        self.composer_link(id, glyph, label, action, p, cx)
                            .aria_description(hint)
                            .text_color(rgb(p.text)),
                    )
                },
            )
    }

    fn composer_action_buttons(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        if state.loading() {
            return None;
        }
        if controller.pending_question.is_none()
            && let Some(problem) = state.fixed_harness_problem()
        {
            return Some(self.fixed_harness_actions(state, problem, p, cx));
        }
        if state.takes_text_only() {
            return None;
        }
        let show_attach =
            state.configured() && !state.no_harness() && state.connected() && state.instance_unusable().is_none();
        let shares = self.share_trigger_buttons(controller, p, cx);
        if !show_attach && shares.is_none() {
            return None;
        }
        let mut row = div().flex_none().flex().items_center().gap(px(2.));
        if show_attach {
            let enabled = !self.model.read(cx).agent.file_picker_busy();
            let hover_bg = if p.is_dark() {
                style::mix(field_fill(p), p.text, 0.08)
            } else {
                p.surface
            };
            for (reference, id, tip, control) in [
                (false, "composer-attach-files", "Attach files", "attach-files"),
                (
                    true,
                    "composer-reference-files",
                    "Insert file paths only",
                    "reference-files",
                ),
            ] {
                if !reference && !self.model.read(cx).agent.accepts_files() {
                    continue;
                }
                row = row.child(
                    div()
                        .id(id)
                        .role(Role::Button)
                        .aria_label(tip)
                        .aria_disabled(!enabled)
                        .relative()
                        .flex_none()
                        .size(px(26.))
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(transparent_black())
                        .focus(style::button_focus(p))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(enabled, |b| {
                            b.tab_index(0)
                                .cursor_pointer()
                                .hover(move |s| s.bg(rgb(hover_bg)))
                                .map(|button| {
                                    activate_button(
                                        button,
                                        move |this, w, cx| this.open_file_picker(reference, w, cx),
                                        cx,
                                    )
                                })
                        })
                        .when(!enabled, |b| style::keep_focus(b.opacity(0.45)))
                        .when(enabled && self.attachment_tips_ready(), |b| {
                            b.tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into())
                        })
                        .when(reference, |b| {
                            b.text_color(rgb(p.muted)).text_size(p.interface.px(15.)).child("@")
                        })
                        .when(!reference, |b| b.child(icon("paperclip", p.muted, 15.)))
                        .child(tracked(&self.frame, control.into(), false)),
                );
                if !reference
                    && enabled
                    && self
                        .private_entry()
                        .is_none_or(|entry| matches!(entry.panel, crate::drawer::private_input::Panel::Menu(_)))
                {
                    row = row.child(self.attachment_options(p, cx));
                }
            }
        }
        if let Some(shares) = shares {
            row = row.child(shares.when(show_attach, |d| d.ml(px(6.))));
        }
        Some(row)
    }

    pub(super) fn column_handle(
        &self,
        edge: columns::Divider,
        parent_width: f32,
        subagent_beside: bool,
        state: &agent::AgentState,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use columns::{Column, Grab, STEP};
        let (id, label, value) = match edge.column {
            Column::Threads => ("resize-threads", "Thread list width", edge.width),
            Column::Review => (
                "resize-review",
                if subagent_beside {
                    "Thread width beside agent"
                } else if state.in_side() {
                    "Parent width beside Side"
                } else {
                    "Parent width beside task"
                },
                parent_width,
            ),
        };
        let grabbed = matches!(self.resize_grab, Some(Grab::Column { divider,.. }) if divider.column == edge.column);
        div()
            .id(id)
            .group(id)
            .role(Role::Splitter)
            .aria_label(label)
            .aria_orientation(Orientation::Vertical)
            .aria_numeric_value(f64::from(value))
            .aria_min_numeric_value(f64::from(edge.min))
            .aria_max_numeric_value(f64::from(edge.max))
            .aria_numeric_value_step(f64::from(STEP))
            .aria_description("Left and Right move the divider. Enter resets the width.")
            .tab_index(0)
            .absolute()
            .top_0()
            .left(px(edge.x - 5.))
            .h_full()
            .w(px(10.))
            .occlude()
            .cursor_col_resize()
            .flex()
            .justify_center()
            .focus_visible(move |s| {
                s.bg(rgb(p.focus))
                    .border_l_4()
                    .border_r_4()
                    .border_color(rgb(style::mix(p.canvas, p.focus, 0.10)))
            })
            .child(
                div()
                    .h_full()
                    .w(px(2.))
                    .when(grabbed, |line| line.bg(rgb(p.focus)))
                    .group_hover(id, move |line| line.bg(rgb(p.focus))),
            )
            .child(tracked(&self.frame, id.into(), false))
            .when(!grabbed, |handle| {
                handle.tooltip(move |_, cx| {
                    cx.new(|_| style::Tip::new(format!("{label} · Drag to resize · Double-click to reset"), p))
                        .into()
                })
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    if event.click_count >= 2 {
                        this.resize_grab = None;
                        this.keep_column(edge.column, None, cx);
                    } else {
                        this.resize_grab = Some(Grab::Column {
                            start: event.position.x,
                            divider: edge,
                            width: edge.width,
                        });
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
                cx.stop_propagation();
                this.keep_column(edge.column, None, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let mods = &event.keystroke.modifiers;
                if mods.control || mods.platform || mods.alt {
                    return;
                }
                let step = if mods.shift { 1. } else { STEP };
                let right = match event.keystroke.key.as_str() {
                    "left" => -step,
                    "right" => step,
                    "home" => -edge.max,
                    "end" => edge.max,
                    _ => return,
                };
                cx.stop_propagation();
                let width = edge.moved(right);
                if (width - edge.width).abs() >= 0.5 {
                    this.keep_column(edge.column, Some(width), cx);
                }
            }))
    }

    pub(super) fn resize_handle(&self, recessed: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let grabbed = matches!(self.resize_grab, Some(columns::Grab::Drawer { .. }));
        div()
            .id("agent-resize")
            .group("agent-resize")
            .absolute()
            .top_0()
            .left_0()
            .h_full()
            .w(px(8.))
            .cursor_col_resize()
            .flex()
            .items_center()
            .when(!recessed || grabbed, |handle| {
                handle.child(
                    div()
                        .w(px(3.))
                        .h(px(40.))
                        .rounded_full()
                        .bg(rgb(if grabbed {
                            p.accent
                        } else {
                            style::mix(p.canvas, p.line, 0.62)
                        }))
                        .group_hover("agent-resize", move |s| s.bg(rgb(p.accent))),
                )
            })
            .child(tracked(&self.frame, "resize".into(), false))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    if event.click_count >= 2 {
                        this.resize_grab = None;
                        this.reset_width(w, cx);
                    } else {
                        this.resize_grab = Some(columns::Grab::Drawer {
                            start: event.position.x,
                            width: w.viewport_size().width.into(),
                        });
                    }
                    cx.notify();
                }),
            )
    }
}
