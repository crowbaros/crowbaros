// SPDX-License-Identifier: MIT
//! GPUI rendering for [`AgentSurface`] from an [`AgentRenderSnapshot`].
//! Performs zero Lever IPC and zero `Model`/entity mutations during paint
//! (only clears the view-local scroll flag and publishes prepaint control
//! bounds to `agent_view`).

use gpui::{prelude::*, *};

use super::{
    AGENT_HEADER_HEIGHT, AgentSurface, ControlFrame, ProjectStep, code, controls_on_display, place, project_sources,
    rows, should_answer_with_alt_digit, should_take_composer_enter,
    style::{self, Layout},
    thread_list, tracked,
};
use crate::{
    agent::{
        self, AgentIntent, AgentRenderSnapshot, ClipboardShareMode, ShareMenuKind, ShareScope, ThreadAction,
        VisualShareMode, VisualShareTarget, display_folder_path, join_project_place, validate_project_form,
    },
    appearance::Palette,
    chrome, composer, markdown,
    slash::{Menu, MenuKind, Run},
    ui::{Next, Previous, SendMessage, icon},
};

/// The most rows of a list shown at once. A longer list moves with the keys.
const LIST_ROWS: usize = 10;

/// Single source of truth for whether the docked ask panel is currently visible
/// (used by both rendering and `Alt+digit` / bare-digit shortcut dispatch).
pub(crate) fn docked_ask_visible(picker_open: bool, share_menu_open: bool) -> bool {
    !picker_open && !share_menu_open
}

/// Background, border, and text colors for a drawer button across its default,
/// keyboard-focused, and hovered states. Primary buttons keep their accent fill
/// under focus and hover so `on_accent` text never loses contrast against a
/// dark surface background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ButtonColors {
    pub(crate) bg: Option<u32>,
    pub(crate) border: u32,
    pub(crate) text: u32,
    pub(crate) focus_bg: Option<u32>,
    pub(crate) focus_border: u32,
    pub(crate) hover_bg: Option<u32>,
    pub(crate) hover_opacity: Option<f32>,
}

pub(crate) fn button_colors(p: Palette, primary: bool) -> ButtonColors {
    if primary {
        ButtonColors {
            bg: Some(p.accent),
            border: p.accent,
            text: p.on_accent,
            focus_bg: Some(p.accent),
            focus_border: p.text,
            hover_bg: None,
            hover_opacity: Some(0.9),
        }
    } else {
        ButtonColors {
            bg: None,
            border: p.line,
            text: p.text,
            focus_bg: Some(p.surface),
            focus_border: p.focus,
            hover_bg: Some(p.surface),
            hover_opacity: None,
        }
    }
}

/// Picks the initial highlighted row when opening the Window/Display Share
/// popover:
/// 1. First pending `Requested` target not yet allowed,
/// 2. `controller.visual_picker_target` (the active window behind the drawer
///    per ADR 0044, or last selected target),
/// 3. First unshared capturable target,
/// 4. Row `0`.
pub(crate) fn initial_visual_share_row(controller: &AgentRenderSnapshot, targets: &[VisualShareTarget]) -> usize {
    let use_mode = controller.share_menu == Some(ShareMenuKind::Use);
    let allowances = if use_mode {
        &controller.use_allowances
    } else {
        &controller.visual_allowances
    };
    let requested = AgentSurface::waiting_visual_request_targets(controller, use_mode);
    let matches_requested = |t: &VisualShareTarget| match t {
        VisualShareTarget::Window(id) => requested.contains(&VisualShareTarget::Window(normalize_window_id(id))),
        other => requested.contains(other),
    };
    targets
        .iter()
        .position(|t| matches_requested(t) && !allowances.contains(t))
        .or_else(|| {
            controller
                .visual_picker_target
                .as_ref()
                .and_then(|t| targets.iter().position(|c| c == t))
        })
        .or_else(|| targets.iter().position(|t| !allowances.contains(t)))
        .unwrap_or(0)
}

/// Maps a keyboard-navigable target index in the Window/Display Share popover
/// to its direct child index inside `share-target-list` (accounting for the
/// `"This workspace"` and `"Displays"` section headings).
pub(crate) fn visual_share_scroll_child_index(active_window_count: usize, row: usize) -> usize {
    if active_window_count == 0 {
        // Child 0 is the "Displays" heading.
        1 + row
    } else if row < active_window_count {
        // Child 0 is "This workspace", followed directly by active windows.
        1 + row
    } else {
        // After active windows, one child is the "Displays" heading, then displays.
        2 + row
    }
}

/// The name of the control an action is behind, on the shell's control
/// socket.
fn control_id(action: &ThreadAction) -> String {
    match action {
        ThreadAction::New => "new-thread".to_string(),
        ThreadAction::List => "threads".into(),
        ThreadAction::Open(thread) => format!("thread:{thread}"),
        ThreadAction::Archive => "archive".into(),
        ThreadAction::AskMakeProject => "make-project".into(),
        ThreadAction::CancelMakeProject => "cancel-make-project".into(),
        ThreadAction::ConfirmMakeProject => "confirm-make-project".into(),
        ThreadAction::PickProjectPlace(place) => format!("project-place:{place}"),
        ThreadAction::ToggleProjectBrowse => "project-browse".into(),
        ThreadAction::BrowseProjectDir(dir) => format!("project-dir:{dir}"),
        ThreadAction::UseProjectFolder(path) => format!("project-use:{path}"),
        ThreadAction::AskDelete => "delete".into(),
        ThreadAction::Delete => "confirm-delete".into(),
        ThreadAction::CancelDelete => "cancel-delete".into(),
        ThreadAction::Rename { .. } => "thread-menu:rename".into(),
        ThreadAction::RegenerateTitle(_) => "thread-menu:regenerate-title".into(),
        ThreadAction::MarkUnread(_) => "thread-menu:mark-unread".into(),
        ThreadAction::ArchiveThread(_) => "thread-menu:archive".into(),
        ThreadAction::AskDeleteThread(_) => "thread-menu:delete".into(),
        ThreadAction::Copy { what, .. } => match what {
            agent::CopyWhat::Path => "thread-menu:copy-path".into(),
            agent::CopyWhat::Thread => "thread-menu:copy-thread".into(),
            agent::CopyWhat::Id => "thread-menu:copy-id".into(),
        },
        ThreadAction::ChooseFreeModels(true) => "choose-free-models".into(),
        ThreadAction::ChooseFreeModels(false) => "disable-free-models".into(),
        ThreadAction::SignIn => "sign-in".into(),
        ThreadAction::OpenSettings { .. } => "open-lever-settings".into(),
        ThreadAction::Act(id) => format!("act:{id}"),
        ThreadAction::ActWhole(id) => format!("act-whole:{id}"),
        ThreadAction::Context(turn) => format!("context:{turn}"),
        ThreadAction::Acts(turn) => format!("acts:{turn}"),
        ThreadAction::Subagent(id) => format!("subagent:{id}"),
        ThreadAction::Unqueue(id) => format!("unqueue:{id}"),
        ThreadAction::EndWait(id) => format!("end-wait:{id}"),
        ThreadAction::ToggleShareMenu => "share-clipboard".into(),
        ThreadAction::PickClipboardShare(ClipboardShareMode::Once) => "share-clipboard-once".into(),
        ThreadAction::PickClipboardShare(ClipboardShareMode::Allowance) => "share-clipboard-allowance".into(),
        ThreadAction::PickClipboardShare(ClipboardShareMode::Off) | ThreadAction::ClearClipboardShare => {
            "share-clipboard-off".into()
        }
        ThreadAction::ToggleVisualShareMenu => "share-window".into(),
        ThreadAction::SelectVisualTarget(VisualShareTarget::Window(id)) => format!("share-target:window:{id}"),
        ThreadAction::SelectVisualTarget(VisualShareTarget::Display(name)) => format!("share-target:display:{name}"),
        ThreadAction::PickVisualShare {
            scope: ShareScope::Once,
            ..
        } => "share-window-once".into(),
        ThreadAction::PickVisualShare {
            scope: ShareScope::Allowance,
            ..
        } => "share-window-allowance".into(),
        ThreadAction::ClearVisualShare => "share-window-off".into(),
        ThreadAction::RevokeVisualAllowance(VisualShareTarget::Window(id)) => {
            format!("share-revoke:window:{id}")
        }
        ThreadAction::RevokeVisualAllowance(VisualShareTarget::Display(name)) => {
            format!("share-revoke:display:{name}")
        }
        ThreadAction::ToggleUseShareMenu => "share-use".into(),
        ThreadAction::PickUseShare {
            scope: ShareScope::Once,
            ..
        } => "share-use-once".into(),
        ThreadAction::PickUseShare {
            scope: ShareScope::Allowance,
            ..
        } => "share-use-allowance".into(),
        ThreadAction::ClearUseShare => "share-use-off".into(),
        ThreadAction::RevokeUseShare(VisualShareTarget::Window(id)) => {
            format!("share-use-revoke:window:{id}")
        }
        ThreadAction::RevokeUseShare(VisualShareTarget::Display(name)) => {
            format!("share-use-revoke:display:{name}")
        }
    }
}

fn normalize_window_id(id: &str) -> String {
    let trimmed = id.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X"))
        && let Ok(num) = u64::from_str_radix(hex, 16)
    {
        return format!("0x{num:x}");
    }
    trimmed.to_string()
}

/// Resolves a trusted target label for an inline visual Share card from the
/// shell's own Fulcrum control snapshot, falling back to `None` (which lets
/// `ShareRequest::prompt_copy_with_label` fall back to Lever's label).
fn trusted_share_request_label(controller: &AgentRenderSnapshot, req: &agent::ShareRequest) -> Option<String> {
    let target = req.target.as_deref()?.trim();
    if target.is_empty() {
        return None;
    }
    match req.kind.as_str() {
        "window" | "use_window" => {
            let norm = normalize_window_id(target);
            let w = controller
                .shareable_windows
                .iter()
                .find(|w| normalize_window_id(&w.id) == norm)?;
            let short = w.short_label();
            if let Some(detail) = w.detail_label() {
                Some(format!("{short} — {detail}"))
            } else {
                Some(short)
            }
        }
        "display" | "use_display" => controller
            .shareable_displays
            .iter()
            .find(|d| d.as_str() == target)
            .cloned(),
        _ => None,
    }
}

#[derive(Clone)]
enum DockedDismissTarget {
    Question(String),
    Request(String),
    Share(String),
}

#[derive(Clone)]
enum DockedChoiceTarget {
    Request { request: String, answer: String },
    Share { request: String, answer: String },
}

impl DockedChoiceTarget {
    fn to_intent(&self) -> AgentIntent {
        match self {
            DockedChoiceTarget::Request { request, answer } => AgentIntent::AnswerRequest {
                request: request.clone(),
                answer: answer.clone(),
            },
            DockedChoiceTarget::Share { request, answer } => AgentIntent::AnswerShare {
                request: request.clone(),
                answer: answer.clone(),
            },
        }
    }
}

fn request_kind_label(kind: &str) -> &'static str {
    match kind {
        "command" => "Run a command",
        "edit" => "Edit a file",
        "delete" => "Delete a file",
        "move" => "Move a file",
        "fetch" => "Fetch",
        "read" => "Read a file",
        "question" => "Question",
        "plan" => "Plan",
        _ => "Act",
    }
}

fn request_card_heading(
    req: &agent::Request,
    subagent_title: Option<&str>,
    kind: &str,
    prefix_request: bool,
) -> String {
    match (req.subagent.as_deref(), subagent_title.filter(|s| !s.trim().is_empty())) {
        (Some(_), Some(sub)) => format!("Subagent · {sub} · {kind}"),
        (Some(_), None) => format!("Subagent · {kind}"),
        (None, _) if prefix_request => format!("Request · {kind}"),
        (None, _) => kind.to_string(),
    }
}

fn share_request_icon(kind: &str) -> &'static str {
    match kind {
        "window" => "application",
        "display" => "display",
        "use_window" | "use_display" => "pointer",
        _ => "clipboard",
    }
}

fn share_request_heading(req: &agent::ShareRequest) -> String {
    if req.is_use() {
        format!("Use {}?", req.kind_label().to_lowercase())
    } else {
        format!("Share {}?", req.kind_label().to_lowercase())
    }
}

fn share_request_choices(req: &agent::ShareRequest) -> [(&'static str, &'static str); 3] {
    if req.is_use() {
        [("once", "Use this turn"), ("allowance", "Allow use"), ("no", "Not now")]
    } else {
        [
            ("once", "Share once"),
            ("allowance", "Allow in thread"),
            ("no", "Not now"),
        ]
    }
}

fn render_share_prompt_body(controller: &AgentRenderSnapshot, req: &agent::ShareRequest, p: Palette) -> Div {
    let trusted_label = trusted_share_request_label(controller, req);
    let display_label = trusted_label.as_deref().or(req.label.as_deref());
    if matches!(req.kind.as_str(), "window" | "display" | "use_window" | "use_display")
        && let Some(lbl) = display_label
    {
        let (name, detail) = match lbl.split_once(" — ") {
            Some((n, d)) => (n.trim(), Some(d.trim())),
            None => (lbl.trim(), None),
        };
        let verb = if req.is_use() {
            "The Agent wants to use "
        } else {
            "The Agent wants to capture "
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .text_size(px(style::UI))
                    .line_height(px(20.))
                    .text_color(rgb(p.muted))
                    .child(verb)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child(name.to_string()),
                    ),
            )
            .when_some(detail.filter(|d| !d.is_empty()), |col, path| {
                col.child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child(path.to_string()),
                )
            })
    } else {
        div()
            .w_full()
            .text_size(px(style::UI))
            .line_height(px(20.))
            .text_color(rgb(p.text))
            .child(req.prompt_copy_with_label(trusted_label.as_deref()))
    }
}

/// A button for an act that cannot be undone: the danger colour, not filled,
/// so it never reads as the way forward.
pub(crate) fn danger_colors(p: Palette) -> ButtonColors {
    ButtonColors {
        bg: None,
        border: p.danger(),
        text: p.danger(),
        focus_bg: Some(style::mix(p.canvas, p.danger(), 0.14)),
        focus_border: p.text,
        hover_bg: Some(style::mix(p.canvas, p.danger(), 0.14)),
        hover_opacity: None,
    }
}

impl AgentSurface {
    fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: ThreadAction,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.button_styled(id, label, action, enabled, false, p, cx)
    }

    fn primary_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: ThreadAction,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.button_styled(id, label, action, enabled, true, p, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn button_styled(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: ThreadAction,
        enabled: bool,
        primary: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.button_with(id, label, action, enabled, button_colors(p, primary), primary, cx)
    }

    fn danger_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: ThreadAction,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.button_with(id, label, action, enabled, danger_colors(p), true, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn button_with(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: ThreadAction,
        enabled: bool,
        colors: ButtonColors,
        strong: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let click = action.clone();
        let control = control_id(&action);
        div()
            .id(id)
            .relative()
            .tab_index(0)
            .min_h(px(style::CONTROL))
            .px(px(12.))
            .py(px(3.))
            .flex()
            .items_center()
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(rgb(colors.border))
            .text_size(px(style::UI))
            .text_color(rgb(colors.text))
            .when_some(colors.bg, |s, bg| s.bg(rgb(bg)))
            .font_weight(if strong {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .focus(move |s| {
                let s = s.border_color(rgb(colors.focus_border));
                if let Some(bg) = colors.focus_bg {
                    s.bg(rgb(bg))
                } else {
                    s
                }
            })
            .when(!enabled, |s| s.opacity(0.5))
            .when(enabled, |s| {
                s.cursor_pointer().hover(move |s| {
                    let s = if let Some(bg) = colors.hover_bg {
                        s.bg(rgb(bg))
                    } else {
                        s
                    };
                    if let Some(op) = colors.hover_opacity {
                        s.opacity(op)
                    } else {
                        s
                    }
                })
            })
            .child(label.into())
            .child(tracked(&self.frame, control, true))
            .on_click(cx.listener(move |this, _, w, cx| {
                if enabled {
                    this.action(click.clone(), w, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if enabled {
                    this.action(action.clone(), w, cx);
                }
            }))
    }

    /// One folder in the project form's list of folders.
    #[allow(clippy::too_many_arguments)]
    fn folder_row(
        &self,
        id: SharedString,
        name: String,
        note: Option<&'static str>,
        action: ThreadAction,
        on: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let click = action.clone();
        let control = control_id(&action);
        let fill = p.surface;
        div()
            .id(id)
            .relative()
            .tab_index(0)
            .w_full()
            .h(px(style::CONTROL))
            .px(px(8.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .when(on, |r| {
                r.bg(rgb(fill)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(6.))
                        .bottom(px(6.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(rgb(p.focus)),
                )
            })
            .focus(move |s| s.border_color(rgb(p.focus)))
            .hover(move |s| s.bg(rgb(fill)))
            .child(icon("folder", p.muted, 14.))
            .child(
                div()
                    .flex_none()
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::SMALL))
                    .text_color(rgb(p.text))
                    .child(name),
            )
            .when_some(note, |row, note| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child(note),
                )
            })
            .child(tracked(&self.frame, control, true))
            .on_click(cx.listener(move |this, _, w, cx| this.action(click.clone(), w, cx)))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                this.action(action.clone(), w, cx);
            }))
    }

    fn toggle(
        &self,
        label: String,
        open: bool,
        action: ThreadAction,
        color: u32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.toggle_sized(label, open, action, color, true, p, cx)
    }

    fn compact_toggle(
        &self,
        label: String,
        open: bool,
        action: ThreadAction,
        color: u32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let control = control_id(&action);
        div()
            .id(SharedString::from(control.clone()))
            .relative()
            .max_w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(style::hover_fill(p)))
            .text_size(px(style::META))
            .text_color(rgb(color))
            .cursor_pointer()
            .hover(move |s| s.text_color(rgb(p.text)))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().child(label))
            .child(
                div()
                    .flex_none()
                    .child(icon(if open { "chevron-down" } else { "chevron-right" }, color, 12.)),
            )
            .child(tracked(&self.frame, control, true))
            .on_click(cx.listener(move |this, _, w, cx| {
                this.action(action.clone(), w, cx);
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn toggle_sized(
        &self,
        label: String,
        open: bool,
        action: ThreadAction,
        color: u32,
        stretch: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let control = control_id(&action);
        let text = if stretch {
            div().flex_1().min_w_0().text_ellipsis().child(label)
        } else {
            div().flex_none().child(label)
        };
        div()
            .id(SharedString::from(control.clone()))
            .relative()
            .when(!stretch, |d| d.flex_none())
            .flex()
            .items_center()
            .gap(px(4.))
            .py(px(2.))
            .text_size(px(style::SMALL))
            .text_color(rgb(color))
            .cursor_pointer()
            .hover(move |s| s.text_color(rgb(p.text)))
            .child(
                div()
                    .flex_none()
                    .child(icon(if open { "chevron-down" } else { "chevron-right" }, color, 14.)),
            )
            .child(text)
            .child(tracked(&self.frame, control, true))
            .on_click(cx.listener(move |this, _, w, cx| {
                this.action(action.clone(), w, cx);
                w.focus(&this.input.focus_handle(cx), cx);
            }))
    }

    fn request_card(
        &self,
        turn_state: &agent::TurnState,
        req: &agent::Request,
        subagent_title: Option<&str>,
        p: Palette,
    ) -> Div {
        let view = agent::request_view(turn_state, req);
        let (status, status_color) = match &view {
            agent::RequestView::Waiting if !self.reachable => ("Paused".to_string(), p.muted),
            agent::RequestView::Waiting => ("Waiting for you".to_string(), p.warning()),
            agent::RequestView::Sending(name) => (format!("Sending: {name}"), p.muted),
            agent::RequestView::Answered(name) => (format!("Answered: {name}"), p.muted),
            agent::RequestView::Withdrawn => ("Withdrawn".to_string(), p.muted),
        };
        let kind = request_kind_label(&req.kind);
        let header = request_card_heading(req, subagent_title, kind, true);
        let mut card = div()
            .w_full()
            .p(px(12.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(style::block_fill(p)))
            .border_1()
            .border_color(rgb(style::hairline(p)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(style::SMALL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.muted))
                            .text_ellipsis()
                            .child(header),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(style::SMALL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(status_color))
                            .child(status),
                    ),
            );
        card = self.append_request_meta_and_body(card, req, p);
        card
    }

    /// The card for a request for one of the OS actions, or none.
    fn action_request(&self, req: &agent::Request) -> Option<agent::ActionRequest> {
        agent::action_request(&req.title, &req.detail, |id| self.app_names.get(id).cloned())
    }

    fn append_request_meta_and_body<E: ParentElement>(&self, mut container: E, req: &agent::Request, p: Palette) -> E {
        if let Some(action) = self.action_request(req) {
            container = container.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(px(style::UI))
                    .line_height(px(19.))
                    .text_color(rgb(p.text))
                    .child(action.heading),
            );
            if !action.fields.is_empty() {
                container = container.child(Self::render_action_fields_box(&action.fields, p));
            } else if action.shows_detail
                && let Some(detail) = Self::render_request_detail_box(&req.kind, &req.detail, p)
            {
                container = container.child(detail);
            }
            return container;
        }
        let title = req.title.trim();
        let redundant_question_title = req.kind == "question"
            && !req.questions.is_empty()
            && (title.eq_ignore_ascii_case("question")
                || req
                    .questions
                    .first()
                    .is_some_and(|q| q.header.as_deref() == Some(title) || q.prompt.trim() == title));
        if !title.is_empty()
            && !redundant_question_title
            && title != req.detail.trim()
            && Some(title) != req.path.as_deref()
            && title_adds_to_path(title, req.path.as_deref())
        {
            container = container.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(px(style::UI))
                    .line_height(px(19.))
                    .text_color(rgb(p.text))
                    .child(title.to_string()),
            );
        }
        if let Some(path) = &req.path {
            container = container.child(
                div()
                    .w_full()
                    .min_w_0()
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::SMALL))
                    .line_height(px(18.))
                    .text_color(rgb(p.text))
                    .child(display_folder_path(path, self.home.as_deref())),
            );
        }
        let structured_question = req.kind == "question" && !req.questions.is_empty();
        if structured_question {
            container = container.child(Self::render_answered_question_summary(req, p));
        } else if req.kind == "plan" && !req.detail.trim().is_empty() {
            container = container.child(Self::render_plan_card_body(&req.detail, p));
        } else if let Some(detail) = Self::render_request_detail_box(&req.kind, &req.detail, p) {
            container = container.child(detail);
        }
        container
    }

    /// The fields of an action's input, each named, in the box a command
    /// is shown in.
    fn render_action_fields_box(fields: &[agent::ActionField], p: Palette) -> Div {
        let mut box_div = div()
            .w_full()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(style::hairline(p)))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(style::SMALL))
            .line_height(px(18.));
        for field in fields {
            let mut value = div().flex_1().min_w_0().flex().flex_col().text_color(rgb(p.text));
            for line in &field.lines {
                value = value.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .font_family("IBM Plex Mono")
                        .child(line.clone()),
                );
            }
            box_div = box_div.child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_none()
                            .w(px(88.))
                            .text_color(rgb(p.muted))
                            .child(field.label.clone()),
                    )
                    .child(value),
            );
        }
        box_div
    }

    fn render_request_detail_box(kind: &str, detail: &str, p: Palette) -> Option<Div> {
        let lines = agent::request_detail_lines(kind, detail);
        if lines.is_empty() {
            return None;
        }
        let mut box_div = div()
            .w_full()
            .py(px(6.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(style::hairline(p)))
            .overflow_hidden()
            .flex()
            .flex_col()
            .font_family("IBM Plex Mono")
            .text_size(px(style::SMALL))
            .line_height(px(18.));
        for (tone, line) in lines {
            let row = div()
                .w_full()
                .min_w_0()
                .px(px(10.))
                .child(if line.is_empty() { " ".to_string() } else { line });
            box_div = box_div.child(match tone {
                agent::DetailLine::Plain => row.text_color(rgb(p.text)),
                agent::DetailLine::Added => row
                    .bg(rgb(style::mix(p.canvas, p.success(), 0.14)))
                    .text_color(rgb(p.text)),
                agent::DetailLine::Removed => row
                    .bg(rgb(style::mix(p.canvas, p.danger(), 0.14)))
                    .text_color(rgb(p.text)),
            });
        }
        Some(box_div)
    }

    fn render_plan_card_body(detail: &str, p: Palette) -> Div {
        const MAX_LINES: usize = 402;
        let mut box_div = div()
            .w_full()
            .px(px(12.))
            .py(px(10.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(style::hairline(p)))
            .flex()
            .flex_col()
            .gap(px(4.));
        let raw_lines: Vec<&str> = detail.lines().collect();
        let shown = raw_lines.len().min(MAX_LINES);
        for line in &raw_lines[..shown] {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                box_div = box_div.child(div().h(px(4.)));
                continue;
            }
            if trimmed.starts_with('#') {
                let heading = trimmed.trim_start_matches('#').trim();
                if !heading.is_empty() {
                    box_div = box_div.child(
                        div()
                            .w_full()
                            .text_size(px(style::UI))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child(heading.to_string()),
                    );
                }
                continue;
            }
            box_div = box_div.child(
                div()
                    .w_full()
                    .text_size(px(style::UI))
                    .line_height(px(20.))
                    .text_color(rgb(p.text))
                    .child((*line).to_string()),
            );
        }
        if raw_lines.len() > MAX_LINES {
            box_div = box_div.child(
                div()
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child(format!("… ({} more lines)", raw_lines.len() - MAX_LINES)),
            );
        }
        box_div
    }

    fn render_answered_question_summary(req: &agent::Request, p: Palette) -> Div {
        let mut box_div = div()
            .w_full()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(style::hairline(p)))
            .flex()
            .flex_col()
            .gap(px(4.));
        for q in &req.questions {
            box_div = box_div.child(
                div()
                    .w_full()
                    .text_size(px(style::SMALL))
                    .line_height(px(18.))
                    .text_color(rgb(p.text))
                    .child(q.prompt.clone()),
            );
        }
        box_div
    }

    #[allow(clippy::too_many_arguments)]
    fn docked_ask_header(
        &self,
        toggle_id: String,
        lead: Option<AnyElement>,
        label: String,
        collapsed: bool,
        collapsed_summary: Option<String>,
        badges: Vec<String>,
        dismiss: Option<(String, DockedDismissTarget, bool)>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let has_summary = collapsed && collapsed_summary.as_ref().is_some_and(|s| !s.trim().is_empty());
        let mut left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .when_some(lead, |row, el| row.child(el))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .when(has_summary, |d| d.flex_shrink(1.0))
                    .when(!has_summary, |d| d.flex_1())
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .child(label),
            );
        if collapsed && let Some(summary) = collapsed_summary.filter(|s| !s.trim().is_empty()) {
            left = left
                .child(div().text_size(px(style::SMALL)).text_color(rgb(p.muted)).child("·"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.text))
                        .text_ellipsis()
                        .child(summary),
                );
        }

        let mut right = div().flex_none().flex().items_center().gap(px(6.));
        for badge in badges {
            right = right.child(
                div()
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child(badge),
            );
        }
        right = right.child(div().flex_none().child(icon(
            if collapsed { "chevron-right" } else { "chevron-down" },
            p.muted,
            13.,
        )));
        if let Some((dismiss_id, target, interactive)) = dismiss {
            right = right.child(
                div()
                    .id(SharedString::from(dismiss_id))
                    .flex_none()
                    .size(px(22.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(interactive, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(rgb(style::mix(style::block_fill(p), p.text, 0.08))))
                    })
                    .when(!interactive, |d| d.opacity(0.45))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Dismiss", p)).into())
                    .child(icon("close", p.muted, 12.))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        if !this.reachable || !interactive {
                            return;
                        }
                        this.question_advance_task = None;
                        let intent = match &target {
                            DockedDismissTarget::Question(id) => AgentIntent::QuestionDismiss { request: id.clone() },
                            DockedDismissTarget::Request(id) => AgentIntent::AnswerRequest {
                                request: id.clone(),
                                answer: "no".into(),
                            },
                            DockedDismissTarget::Share(id) => AgentIntent::AnswerShare {
                                request: id.clone(),
                                answer: "no".into(),
                            },
                        };
                        this.dispatch_intent(intent, w, cx);
                        w.focus(&this.input.focus_handle(cx), cx);
                    })),
            );
        }

        div()
            .id(SharedString::from(toggle_id))
            .w_full()
            .px(px(12.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::mix(style::block_fill(p), p.text, 0.04))))
            .on_click(cx.listener(|this, _, w, cx| {
                this.question_advance_task = None;
                this.dispatch_intent(AgentIntent::AskToggleCollapsed, w, cx);
            }))
            .child(left)
            .child(right)
    }

    #[allow(clippy::too_many_arguments)]
    fn docked_choice_row(
        &self,
        element_id: String,
        tracked_id: String,
        label: String,
        answer_key: &str,
        index: usize,
        waiting: bool,
        target: DockedChoiceTarget,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let answerable = waiting && self.reachable;
        let primary = index == 0;
        let reject = matches!(answer_key, "no" | "never");
        let target_click = target.clone();
        let target_enter = target;

        let indicator = div()
            .flex_none()
            .size(px(14.))
            .rounded(px(7.))
            .border_1()
            .border_color(rgb(if primary && answerable { p.accent } else { p.muted }))
            .flex()
            .items_center()
            .justify_center()
            .when(primary && answerable, |b| {
                b.child(div().size(px(6.)).rounded(px(3.)).bg(rgb(p.accent)))
            });

        let mut row_btn = div()
            .id(SharedString::from(element_id))
            .relative()
            .tab_index(0)
            .w_full()
            .px(px(8.))
            .py(px(6.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .when(primary && answerable, |b| {
                b.bg(rgb(style::mix(style::block_fill(p), p.accent, 0.14)))
            })
            .when(answerable, |b| {
                b.cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::mix(style::block_fill(p), p.text, 0.06))))
                    .focus(move |s| s.border_color(rgb(p.focus)))
            })
            .when(!answerable, |b| b.opacity(0.45))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(indicator)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if reject {
                        style::mix(p.muted, p.text, 0.72)
                    } else {
                        p.text
                    }))
                    .child(label),
            );

        if answerable && index < 9 {
            row_btn = row_btn.child(
                div()
                    .flex_none()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(p.line))
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child(format!("Alt+{}", index + 1)),
            );
        }

        row_btn
            .child(tracked(&self.frame, tracked_id, false))
            .on_click(cx.listener(move |this, _, w, cx| {
                if !this.reachable || !waiting {
                    return;
                }
                this.question_advance_task = None;
                this.dispatch_intent(target_click.to_intent(), w, cx);
                w.focus(&this.input.focus_handle(cx), cx);
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if !this.reachable || !waiting {
                    return;
                }
                this.question_advance_task = None;
                this.dispatch_intent(target_enter.to_intent(), w, cx);
                w.focus(&this.input.focus_handle(cx), cx);
            }))
    }

    fn pending_ask_panel(
        &self,
        controller: &AgentRenderSnapshot,
        ask: &agent::PendingAskSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        match &ask.kind {
            agent::PendingAskKind::Question(pq) => self.pending_question_panel(pq, ask.pending_count, p, cx),
            agent::PendingAskKind::Request {
                request,
                subagent_title,
                sending,
            } => {
                let waiting = sending.is_none();
                let interactive = self.reachable && waiting;
                let dot_color = if interactive { p.warning() } else { p.muted };
                let lead = div().size(px(6.)).rounded(px(3.)).bg(rgb(dot_color)).into_any_element();
                let label = request_card_heading(
                    request,
                    subagent_title.as_deref(),
                    request_kind_label(&request.kind),
                    false,
                );
                let summary = request
                    .path
                    .as_deref()
                    .map(|path| display_folder_path(path, self.home.as_deref()))
                    .or_else(|| self.action_request(request).map(|action| action.heading))
                    .or_else(|| (!request.title.trim().is_empty()).then(|| request.title.trim().to_string()))
                    .or_else(|| {
                        request
                            .detail
                            .lines()
                            .map(str::trim)
                            .find(|l| !l.is_empty())
                            .map(str::to_string)
                    });

                let mut badges = Vec::new();
                if !self.reachable {
                    badges.push("Paused".to_string());
                } else if let Some(status) = sending {
                    badges.push(format!("Sending: {status}…"));
                } else if ask.pending_count > 1 {
                    badges.push(format!("Ask 1/{}", ask.pending_count));
                }

                let dismiss = request.answers.iter().any(|a| a.answer == "no").then(|| {
                    (
                        format!("pending-ask-dismiss:{}", request.id),
                        DockedDismissTarget::Request(request.id.clone()),
                        interactive,
                    )
                });

                let mut panel = div()
                    .w_full()
                    .rounded(px(style::RADIUS_L))
                    .bg(rgb(style::block_fill(p)))
                    .border_1()
                    .border_color(rgb(p.line))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(self.docked_ask_header(
                        format!("pending-ask-toggle:{}", request.id),
                        Some(lead),
                        label,
                        ask.collapsed,
                        summary,
                        badges,
                        dismiss,
                        p,
                        cx,
                    ));

                if ask.collapsed {
                    return panel;
                }

                let mut body = div()
                    .id("pending-ask-scroll")
                    .w_full()
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .px(px(12.))
                    .pb(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(8.));
                body = self.append_request_meta_and_body(body, request, p);
                panel = panel.child(body);

                if !request.answers.is_empty() {
                    let mut choices_col = div().w_full().flex().flex_col().gap(px(2.));
                    for (i, choice) in request.answers.iter().enumerate() {
                        let id = format!("answer:{}:{}", request.id, choice.answer);
                        choices_col = choices_col.child(self.docked_choice_row(
                            id.clone(),
                            id,
                            choice.label(),
                            &choice.answer,
                            i,
                            waiting,
                            DockedChoiceTarget::Request {
                                request: request.id.clone(),
                                answer: choice.answer.clone(),
                            },
                            p,
                            cx,
                        ));
                    }
                    panel = panel.child(
                        div()
                            .w_full()
                            .px(px(12.))
                            .pt(px(6.))
                            .pb(px(10.))
                            .border_t_1()
                            .border_color(rgb(style::hairline(p)))
                            .child(choices_col),
                    );
                }
                panel
            }
            agent::PendingAskKind::Share { request, sending } => {
                let waiting = sending.is_none();
                let interactive = self.reachable && waiting;
                let card_icon = share_request_icon(&request.kind);
                let lead = icon(card_icon, if interactive { p.warning() } else { p.muted }, 13.).into_any_element();
                let heading = share_request_heading(request);
                let trusted_label = trusted_share_request_label(controller, request);
                let summary = Some(request.prompt_copy_with_label(trusted_label.as_deref()));

                let mut badges = Vec::new();
                if !self.reachable {
                    badges.push("Paused".to_string());
                } else if let Some(status) = sending {
                    badges.push(format!("Sharing: {status}…"));
                } else if ask.pending_count > 1 {
                    badges.push(format!("Ask 1/{}", ask.pending_count));
                }

                let dismiss = Some((
                    format!("pending-ask-dismiss:{}", request.id),
                    DockedDismissTarget::Share(request.id.clone()),
                    interactive,
                ));

                let mut panel = div()
                    .w_full()
                    .rounded(px(style::RADIUS_L))
                    .bg(rgb(style::block_fill(p)))
                    .border_1()
                    .border_color(rgb(p.line))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(self.docked_ask_header(
                        format!("pending-ask-toggle:{}", request.id),
                        Some(lead),
                        heading,
                        ask.collapsed,
                        summary,
                        badges,
                        dismiss,
                        p,
                        cx,
                    ));

                if ask.collapsed {
                    return panel;
                }

                let choices = share_request_choices(request);
                let mut body = div()
                    .id("pending-ask-scroll")
                    .w_full()
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .px(px(12.))
                    .pb(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(render_share_prompt_body(controller, request, p));

                if let Some(err) = request.error.as_deref() {
                    body = body.child(
                        div()
                            .w_full()
                            .text_size(px(style::SMALL))
                            .line_height(px(18.))
                            .text_color(rgb(p.danger()))
                            .child(err.to_string()),
                    );
                }
                panel = panel.child(body);

                let mut choices_col = div().w_full().flex().flex_col().gap(px(2.));
                for (i, (answer_key, label)) in choices.iter().enumerate() {
                    let id = format!("share-answer:{}:{answer_key}", request.id);
                    choices_col = choices_col.child(self.docked_choice_row(
                        id.clone(),
                        id,
                        (*label).to_string(),
                        answer_key,
                        i,
                        waiting,
                        DockedChoiceTarget::Share {
                            request: request.id.clone(),
                            answer: (*answer_key).to_string(),
                        },
                        p,
                        cx,
                    ));
                }
                panel = panel.child(
                    div()
                        .w_full()
                        .px(px(12.))
                        .pt(px(6.))
                        .pb(px(10.))
                        .border_t_1()
                        .border_color(rgb(style::hairline(p)))
                        .child(choices_col),
                );
                panel
            }
        }
    }

    fn pending_question_panel(
        &self,
        pq: &agent::PendingQuestionSnapshot,
        pending_count: usize,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let interactive = self.reachable && !pq.sending;
        let q = &pq.active_question;
        let header_label = q
            .header
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("Question {}", pq.question_index + 1));

        let mut badges = Vec::new();
        if !self.reachable {
            badges.push("Paused".to_string());
        } else if pending_count > 1 {
            badges.push(format!("Ask 1/{pending_count}"));
        }
        if pq.question_count > 1 {
            badges.push(format!("{}/{}", pq.question_index + 1, pq.question_count));
        }
        let dismiss = pq.dismissible.then(|| {
            (
                format!("pending-question-dismiss:{}", pq.request_id),
                DockedDismissTarget::Question(pq.request_id.clone()),
                interactive,
            )
        });

        let mut panel = div()
            .w_full()
            .rounded(px(style::RADIUS_L))
            .bg(rgb(style::block_fill(p)))
            .border_1()
            .border_color(rgb(p.line))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(self.docked_ask_header(
                format!("pending-question-toggle:{}", pq.request_id),
                None,
                header_label,
                pq.collapsed,
                Some(q.prompt.clone()),
                badges,
                dismiss,
                p,
                cx,
            ));

        if pq.collapsed {
            return panel;
        }

        let mut body = div()
            .id("pending-question-scroll")
            .w_full()
            .max_h(px(280.))
            .overflow_y_scroll()
            .px(px(12.))
            .pb(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .text_size(px(style::UI))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.text))
                    .child(q.prompt.clone()),
            );

        if q.multi_select {
            body = body.child(
                div()
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child("Choose one or more"),
            );
        }

        if !q.options.is_empty() {
            let mut opts_col = div().w_full().flex().flex_col().gap(px(2.));
            for (opt_idx, opt) in q.options.iter().enumerate() {
                let is_selected = pq.selected_options.iter().any(|s| s == &opt.label);
                let req_id = pq.request_id.clone();
                let q_id = q.id.clone();
                let opt_label = opt.label.clone();
                let multi = q.multi_select;

                let indicator = if multi {
                    div()
                        .flex_none()
                        .size(px(14.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(rgb(if is_selected { p.accent } else { p.muted }))
                        .when(is_selected, |b| b.bg(rgb(p.accent)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(is_selected, |b| b.child(icon("check", p.on_accent, 10.)))
                } else {
                    div()
                        .flex_none()
                        .size(px(14.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(rgb(if is_selected { p.accent } else { p.muted }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(is_selected, |b| {
                            b.child(div().size(px(6.)).rounded(px(3.)).bg(rgb(p.accent)))
                        })
                };

                let mut text_col = div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(
                    div()
                        .w_full()
                        .text_size(px(style::SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.text))
                        .child(opt.label.clone()),
                );
                if let Some(desc) = opt
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != opt.label.trim())
                {
                    text_col = text_col.child(
                        div()
                            .w_full()
                            .text_size(px(style::META))
                            .line_height(px(16.))
                            .text_color(rgb(p.muted))
                            .child(desc.to_string()),
                    );
                }

                let mut row_btn = div()
                    .id(SharedString::from(format!(
                        "pending-question-opt:{}:{}:{}",
                        pq.request_id, pq.question_index, opt_idx
                    )))
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(style::RADIUS_S))
                    .when(is_selected, |b| {
                        b.bg(rgb(style::mix(style::block_fill(p), p.accent, 0.14)))
                    })
                    .when(interactive, |b| {
                        b.cursor_pointer()
                            .hover(move |s| s.bg(rgb(style::mix(style::block_fill(p), p.text, 0.06))))
                    })
                    .when(!interactive, |b| b.opacity(0.55))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().h(px(18.)).flex().items_center().child(indicator))
                    .child(text_col);

                if opt_idx < 9 && !pq.sending {
                    row_btn = row_btn.child(
                        div().flex_none().h(px(18.)).flex().items_center().child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(rgb(p.canvas))
                                .border_1()
                                .border_color(rgb(p.line))
                                .font_family("IBM Plex Mono")
                                .text_size(px(style::META))
                                .text_color(rgb(p.muted))
                                .child(format!("{}", opt_idx + 1)),
                        ),
                    );
                }

                let row_btn = row_btn.on_click(cx.listener(move |this, _, w, cx| {
                    if !this.reachable {
                        return;
                    }
                    if multi {
                        this.question_advance_task = None;
                    }
                    this.dispatch_intent(
                        AgentIntent::QuestionToggleOption {
                            request: req_id.clone(),
                            question_id: q_id.clone(),
                            option_label: opt_label.clone(),
                        },
                        w,
                        cx,
                    );
                    if !multi {
                        this.schedule_question_auto_advance(req_id.clone(), q_id.clone(), cx);
                    }
                    w.focus(&this.input.focus_handle(cx), cx);
                }));

                let mut opt_block = div().w_full().flex().flex_col().child(row_btn);
                if let Some(preview) = opt.preview.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    opt_block = opt_block.child(
                        div().w_full().pl(px(30.)).pt(px(2.)).pb(px(4.)).child(
                            div()
                                .w_full()
                                .px(px(8.))
                                .py(px(6.))
                                .rounded(px(style::RADIUS_S))
                                .bg(rgb(p.canvas))
                                .border_1()
                                .border_color(rgb(style::hairline(p)))
                                .font_family("IBM Plex Mono")
                                .text_size(px(style::META))
                                .line_height(px(16.))
                                .text_color(rgb(p.muted))
                                .child(preview.to_string()),
                        ),
                    );
                }
                opts_col = opts_col.child(opt_block);
            }
            body = body.child(opts_col);
        }

        panel = panel.child(body);
        panel
    }

    fn share_request_card(
        &self,
        controller: &AgentRenderSnapshot,
        turn_state: &agent::TurnState,
        req: &agent::ShareRequest,
        p: Palette,
    ) -> Div {
        let view = agent::share_request_view(turn_state, req);
        let mut card = div()
            .w_full()
            .max_w(px(480.))
            .p(px(12.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(style::block_fill(p)))
            .border_1()
            .border_color(rgb(style::hairline(p)))
            .flex()
            .flex_col()
            .gap(px(8.));

        let card_icon = share_request_icon(&req.kind);
        let heading = share_request_heading(req);
        let status = match &view {
            agent::RequestView::Sending(name) => format!("Sharing: {name}…"),
            agent::RequestView::Answered(name) => name.clone(),
            agent::RequestView::Withdrawn => "Withdrawn".to_string(),
            agent::RequestView::Waiting => String::new(),
        };
        let header = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(card_icon, p.muted, 14.))
                    .child(
                        div()
                            .text_size(px(style::UI))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.muted))
                            .child(heading),
                    ),
            )
            .when(!status.is_empty(), |row| {
                row.child(
                    div()
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(status),
                )
            });
        let body = render_share_prompt_body(controller, req, p);
        card = card.child(header).child(body);
        if let Some(err) = req.error.as_deref() {
            card = card.child(
                div()
                    .w_full()
                    .text_size(px(style::SMALL))
                    .line_height(px(18.))
                    .text_color(rgb(p.danger()))
                    .child(err.to_string()),
            );
        }
        card
    }

    fn act_row(
        &self,
        controller: &AgentRenderSnapshot,
        turn_state: &agent::TurnState,
        act: &agent::Act,
        p: Palette,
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
                        .w(px(60.))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(act.display_kind_label()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!(act.is_desktop_context() || act.is_share_read()), |d| {
                            d.font_family("IBM Plex Mono")
                        })
                        .text_size(px(style::SMALL))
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
                                ActSays::Stands(label) => (label, state_color, false),
                            };
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_size(px(style::META))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(color))
                                .when(answered, |d| d.child(icon("check", color, 12.)))
                                .child(label.to_string())
                        }),
                ),
        );
        if let (Some(detail), true) = (detail, open) {
            let first = agent::format_act_detail(detail);
            let long = first != detail;
            let whole = controller.whole_acts.contains(&act.id);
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
                    .child(if whole { detail.to_string() } else { first }),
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

    fn subagent_section(
        &self,
        controller: &AgentRenderSnapshot,
        turn: &agent::Turn,
        sub: &agent::Subagent,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = controller.expanded_subagents.contains(&sub.id);
        let control = format!("subagent:{}", sub.id);
        let action = ThreadAction::Subagent(sub.id.clone());
        let has_waiting = turn.requests.iter().any(|r| {
            r.subagent.as_deref() == Some(sub.id.as_str())
                && matches!(
                    agent::request_view(&turn.state, r),
                    agent::RequestView::Waiting | agent::RequestView::Sending(_)
                )
        });
        let (status, status_color) = if has_waiting {
            ("Waiting for you", p.warning())
        } else {
            match &sub.state {
                agent::SubagentState::Working => ("Working…", p.focus),
                agent::SubagentState::Failed(_) => ("Failed", p.danger()),
                other => (other.label(), p.muted),
            }
        };
        let act_count = match sub.acts.len() {
            0 => None,
            1 => Some("1 act".to_string()),
            n => Some(format!("{n} acts")),
        };
        let edge = if has_waiting { p.warning() } else { style::hairline(p) };
        let mut section = div()
            .w_full()
            .rounded(px(style::RADIUS_M))
            .border_1()
            .border_color(rgb(edge))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(control.clone()))
                    .relative()
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .bg(rgb(style::block_fill(p)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    .child(div().flex_none().child(icon(
                        if open { "chevron-down" } else { "chevron-right" },
                        p.muted,
                        14.,
                    )))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(style::META))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.muted))
                            .child("Subagent"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(style::SMALL))
                            .font_weight(if open { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .text_color(rgb(p.text))
                            .text_ellipsis()
                            .child(sub.title.clone()),
                    )
                    .when_some(act_count, |row, count| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(px(style::META))
                                .text_color(rgb(p.muted))
                                .child(count),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(style::META))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(status_color))
                            .child(status),
                    )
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
                .border_t_1()
                .border_color(rgb(style::hairline(p)))
                .flex()
                .flex_col()
                .gap(px(8.));
            let sub_turn_state = sub.state.as_turn_state();
            for msg in sub.messages.iter().filter(|m| m.role == "prompt") {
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
                                    .child(msg.text.clone()),
                            ),
                    );
                }
            }
            // As in a turn: what the subagent said before an act shows
            // among its acts, small and muted, and what it said after its
            // last act is its answer.
            let parts = sub.parts();
            if !parts.work.is_empty() {
                let mut acts_col = div().w_full().flex().flex_col().gap(px(3.));
                for (part_ix, part) in parts.work.iter().enumerate() {
                    acts_col = acts_col.child(match part {
                        agent::WorkPart::Said(text) => {
                            said_blocks(&format!("sub-said-{}-{part_ix}", sub.id), text, p, &self.code_view(cx))
                        }
                        agent::WorkPart::Act(act) => self.act_row(controller, &sub_turn_state, act, p, cx),
                        agent::WorkPart::Steered(steer) => message_bubble(steer.text.clone(), p),
                    });
                }
                inner = inner.child(acts_col);
            }
            for (idx, part) in parts.answer.iter().enumerate() {
                if let agent::AnswerPart::Text(text) = part {
                    inner = inner.child(answer_blocks_at(
                        &format!("sub-{}-{idx}", sub.id),
                        text,
                        p,
                        style::UI,
                        20.,
                        &self.code_view(cx),
                    ));
                }
            }
            if let agent::SubagentState::Failed(err) = &sub.state {
                inner = inner.child(failure_card(err.clone(), p));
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

    fn list_panel(&self, controller: &AgentRenderSnapshot, menu: &Menu, p: Palette, cx: &mut Context<Self>) -> Div {
        let highlight = controller.highlight.min(menu.items.len().saturating_sub(1));
        let first = highlight
            .saturating_sub(LIST_ROWS - 1)
            .min(menu.items.len().saturating_sub(LIST_ROWS));
        let commands = menu.kind == MenuKind::Commands;
        let mut rows = div().flex_1().min_w_0().flex().flex_col();
        for (at, item) in menu.items.iter().enumerate().skip(first).take(LIST_ROWS) {
            let on = at == highlight;
            let refused = item.refusal.is_some();
            rows = rows.child(
                div()
                    .id(SharedString::from(item.id.clone()))
                    .relative()
                    .w_full()
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .when(on, |r| {
                        r.bg(rgb(p.surface)).child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(6.))
                                .bottom(px(6.))
                                .w(px(2.))
                                .rounded_full()
                                .bg(rgb(p.focus)),
                        )
                    })
                    .when(refused, |r| r.opacity(0.55))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_none()
                            .when(commands, |d| {
                                d.min_w(px(100.))
                                    .font_family("IBM Plex Mono")
                                    .text_size(px(style::SMALL))
                            })
                            .when(!commands, |d| d.text_size(px(style::UI)))
                            .text_color(rgb(p.text))
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(style::SMALL))
                            .text_color(rgb(p.muted))
                            .text_ellipsis()
                            .child(item.refusal.clone().unwrap_or_else(|| item.detail.clone())),
                    )
                    .when_some(item.tag.clone(), |r, tag| {
                        r.child(
                            div()
                                .flex_none()
                                .text_size(px(style::META))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.muted))
                                .child(tag),
                        )
                    })
                    // The value in use has a tick, here as in the picker.
                    .when(item.current, |r| {
                        r.child(div().flex_none().child(icon("check", p.focus, 14.)))
                    })
                    .child(tracked(&self.frame, item.id.clone(), false))
                    .on_mouse_move(cx.listener(move |this, _, w, cx| {
                        this.dispatch_intent(AgentIntent::HoverMenuRow(at), w, cx);
                    }))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.dispatch_intent(AgentIntent::ClickMenuRow(at), w, cx);
                    })),
            );
        }
        let hidden = menu.items.len().saturating_sub(first + LIST_ROWS);
        if first > 0 || hidden > 0 {
            rows = rows.child(
                div()
                    .px(px(10.))
                    .pt(px(2.))
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child(format!("{} of {}", highlight + 1, menu.items.len())),
            );
        }
        if let Some(note) = &menu.note {
            rows = rows.child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .text_size(px(style::SMALL))
                    .line_height(px(18.))
                    .text_color(rgb(p.muted))
                    .child(note.clone()),
            );
        }
        let mut body = div().w_full().flex().gap(px(6.));
        if !menu.rail.is_empty() {
            let mut rail = div()
                .flex_none()
                .w(px(108.))
                .pr(px(6.))
                .border_r_1()
                .border_color(rgb(p.line))
                .flex()
                .flex_col();
            for provider in &menu.rail {
                let on = Some(&provider.id) == menu.provider.as_ref();
                let id = format!("provider:{}", provider.id);
                let pick = provider.id.clone();
                rail = rail.child(
                    div()
                        .id(SharedString::from(id.clone()))
                        .relative()
                        .w_full()
                        .h(px(30.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_size(px(style::SMALL))
                        .when(on, |r| {
                            r.bg(rgb(p.surface))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.text))
                        })
                        .when(!on, |r| {
                            r.text_color(rgb(p.muted)).hover(move |s| s.text_color(rgb(p.text)))
                        })
                        .child(div().w_full().text_ellipsis().child(provider.name.clone()))
                        .child(tracked(&self.frame, id, false))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.dispatch_intent(AgentIntent::SelectProvider(pick.clone()), w, cx);
                        })),
                );
            }
            body = body.child(rail);
        }
        body = body.child(rows);

        let keys = match (menu.kind, menu.rail.is_empty()) {
            (MenuKind::Commands, _) => "↑↓ move   Enter pick   Esc close",
            (_, false) => "↑↓ move   ←→ provider   Enter pick   Esc close",
            _ => "↑↓ move   Enter pick   Esc close",
        };
        let free_on = controller.state.free_hosted_models;
        div()
            .w_full()
            .p(px(6.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .flex()
            .flex_col()
            .gap(px(4.))
            .when_some(menu.title.clone(), |d, title| {
                d.child(
                    div()
                        .px(px(8.))
                        .pt(px(2.))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(title),
                )
            })
            .child(body)
            .when(menu.kind == MenuKind::Models, |d| {
                let next_free = !free_on;
                let show_free = controller.state.show_free_models_switch();
                d.child(
                    div()
                        .w_full()
                        .px(px(2.))
                        .pt(px(4.))
                        .border_t_1()
                        .border_color(rgb(style::hairline(p)))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .when(show_free, |row| {
                            row.child(
                                free_models_switch("model-picker-free-models", free_on, p)
                                    .child(tracked(&self.frame, "toggle-free-models".into(), false))
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.dispatch_intent(AgentIntent::ModelPickerFreeModels(next_free), w, cx);
                                    })),
                            )
                        })
                        .child(div().flex_1())
                        .child(
                            settings_control("model-picker-settings", p)
                                .child(tracked(&self.frame, "picker-settings".into(), false))
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.dispatch_intent(AgentIntent::Pick(Run::Settings), w, cx);
                                })),
                        ),
                )
            })
            .child(
                div()
                    .mx(px(2.))
                    .px(px(6.))
                    .pt(px(6.))
                    .pb(px(1.))
                    .border_t_1()
                    .border_color(rgb(style::hairline(p)))
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child(keys),
            )
    }

    fn status_line(&self, state: &agent::AgentState, p: Palette) -> Div {
        let model = state.shown_model();
        let mut parts: Vec<String> = Vec::new();
        if !state.configured || !state.connected {
            parts.push("Not reachable".into());
        } else if state.no_harness {
            parts.push("No harness".into());
        } else {
            match &model {
                Some(model) => parts.push(state.model_label(model)),
                None => parts.extend(state.harnesses.first().cloned()),
            }
            if let Some(effort) = state.shown_effort().filter(|effort| effort != "default") {
                parts.push(state.effort_label(model.as_deref(), &effort));
            }
            if let Some(mode) = state.shown_mode() {
                parts.push(agent::mode_name(&mode, &state.modes));
            }
        }
        div()
            .flex_1()
            .min_w_0()
            .text_size(px(style::SMALL))
            .text_color(rgb(p.muted))
            .text_ellipsis()
            .child(parts.join("  ·  "))
    }

    /// What the thread runs on, in the message box: its Model and effort,
    /// and its mode, each a control that brings up the picker. Where the
    /// Agent cannot be reached there is nothing to pick, and it says so.
    fn settings(&self, state: &agent::AgentState, compact: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let live = match settings_line(state.configured, state.no_harness, state.connected) {
            SettingsLine::Nothing => return div().flex_1(),
            SettingsLine::Status => return self.status_line(state, p),
            SettingsLine::Controls { live } => live,
        };
        let model = state.shown_model();
        let mut runs_on = match &model {
            Some(model) => state.model_label(model),
            None => state.harnesses.first().cloned().unwrap_or_else(|| "Model".into()),
        };
        if let Some(effort) = state.shown_effort().filter(|effort| effort != "default") {
            let label = state.effort_label(model.as_deref(), &effort);
            let compact_label = if compact && runs_on.chars().count() > 14 {
                match label.as_str() {
                    "Medium" => "Med",
                    "Minimal" => "Min",
                    other => other,
                }
            } else {
                label.as_str()
            };
            runs_on.push_str(if compact { " · " } else { "  ·  " });
            runs_on.push_str(compact_label);
        }
        let mode = state.shown_mode();
        let full_access = mode.as_deref() == Some("full-access");
        let harness = state
            .active_instance()
            .and_then(|id| state.instances.iter().find(|inst| inst.config.id == id))
            .map(|inst| rows::instance_mark(inst, &state.instances));
        // Lifted off the box's own fill, so each reads as a control; cool blue-tinted in light.
        let fill = if p.is_dark() {
            style::mix(field_fill(p), p.text, 0.08)
        } else {
            p.surface
        };
        let chip = |id: &'static str, control: &'static str| {
            div()
                .id(id)
                .relative()
                .min_w_0()
                .h(px(24.))
                .px(px(6.))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(transparent_black())
                .flex()
                .items_center()
                .gap(px(4.))
                .tab_index(0)
                .cursor_pointer()
                .text_size(px(style::SMALL))
                .focus(move |s| s.border_color(rgb(p.focus)))
                .child(tracked(&self.frame, control.into(), false))
                .on_click(cx.listener(move |this, _, w, cx| {
                    if live {
                        this.toggle_picker(w, cx);
                    }
                }))
                .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                    cx.stop_propagation();
                    if live {
                        this.toggle_picker(w, cx);
                    }
                }))
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .when(!live, |row| row.opacity(0.6))
            .child(
                chip("agent-picker-model", "picker")
                    .bg(rgb(fill))
                    .text_color(rgb(p.muted))
                    .hover(move |s| s.text_color(rgb(p.text)))
                    .when(self.picker_open, |c| c.text_color(rgb(p.text)))
                    // The harness the thread runs on, before its Model.
                    .when_some(harness, |c, mark| {
                        c.child(thread_list::harness_icon(&mark, 14., fill, p))
                    })
                    .child(div().min_w_0().text_ellipsis().child(runs_on))
                    .child(div().flex_none().child(icon("chevron-down", p.muted, 12.))),
            )
            .when_some(mode, |row, mode| {
                let name = agent::mode_name(&mode, &state.modes);
                row.child(if full_access {
                    // A thread that asks nothing says so where the person types.
                    chip("agent-picker-mode", "mode")
                        .flex_none()
                        .bg(rgb(style::mix(p.canvas, p.warning(), 0.16)))
                        .text_color(rgb(p.warning()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(icon("shield-off", p.warning(), 13.))
                        .child(name)
                        .child(div().flex_none().child(icon("chevron-down", p.warning(), 12.)))
                } else {
                    chip("agent-picker-mode", "mode")
                        .flex_none()
                        .bg(rgb(fill))
                        .text_color(rgb(p.muted))
                        .hover(move |s| s.text_color(rgb(p.text)))
                        .child(name)
                        .child(div().flex_none().child(icon("chevron-down", p.muted, 12.)))
                })
            })
    }

    /// Concise display name for a visual share target (`Editor`, `Virtual-1`),
    /// without a redundant `Window:` / `Display:` prefix because the chip's icon
    /// already communicates the kind.
    fn visual_target_short_label(controller: &AgentRenderSnapshot, target: &VisualShareTarget) -> String {
        match target {
            VisualShareTarget::Window(id) => controller
                .shareable_windows
                .iter()
                .find(|w| w.id == *id)
                .map(|w| w.short_label())
                .unwrap_or_else(|| id.clone()),
            VisualShareTarget::Display(name) => name.clone(),
        }
    }

    /// Unified split-pill chip for an active Share (Clipboard, Window, or Display)
    /// rendered in the top strip of the composer. Left side opens the matching
    /// Share popover; right `×` segment revokes that exact Share in one click.
    #[allow(clippy::too_many_arguments)]
    fn active_share_chip(
        &self,
        chip_id: SharedString,
        clear_id: SharedString,
        kind_icon: &'static str,
        label: String,
        allowance: bool,
        menu_open: bool,
        live: bool,
        open_action: ThreadAction,
        clear_action: ThreadAction,
        open_control: String,
        clear_control: String,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        self.active_share_chip_scoped(
            chip_id,
            clear_id,
            kind_icon,
            label,
            allowance,
            if allowance { "Allowed" } else { "Once" },
            menu_open,
            live,
            open_action,
            clear_action,
            open_control,
            clear_control,
            p,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn active_share_chip_scoped(
        &self,
        chip_id: SharedString,
        clear_id: SharedString,
        kind_icon: &'static str,
        label: String,
        accent: bool,
        scope_text: &'static str,
        menu_open: bool,
        live: bool,
        open_action: ThreadAction,
        clear_action: ThreadAction,
        open_control: String,
        clear_control: String,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let ink = style::accent_ink(p);
        let _ = menu_open;
        let bg = if accent {
            style::mix(field_fill(p), ink, if p.is_dark() { 0.14 } else { 0.09 })
        } else {
            field_fill(p)
        };
        let border = if accent {
            style::mix(field_fill(p), ink, if p.is_dark() { 0.50 } else { 0.40 })
        } else {
            p.line
        };
        let divider = if accent {
            style::mix(bg, border, 0.45)
        } else {
            style::hairline(p)
        };
        let allowance = accent;
        let open_click = open_action.clone();
        let open_enter = open_action;
        let clear_click = clear_action.clone();
        let clear_enter = clear_action;

        div()
            .flex_none()
            .h(px(26.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(bg))
            .flex()
            .items_center()
            .child(
                div()
                    .id(chip_id)
                    .relative()
                    .h_full()
                    .pl(px(8.))
                    .pr(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .tab_index(0)
                    .when(live, |d| d.cursor_pointer())
                    .hover(|s| s.opacity(0.88))
                    .child(
                        div()
                            .flex_none()
                            .child(icon(kind_icon, if allowance { ink } else { p.muted }, 13.)),
                    )
                    .child(
                        div()
                            .max_w(px(140.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(style::SMALL))
                            .font_weight(if allowance {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(rgb(p.text))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(style::META))
                            .font_weight(if allowance {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if allowance { ink } else { p.muted }))
                            .child(format!("·  {scope_text}")),
                    )
                    .child(tracked(&self.frame, open_control, false))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if live {
                            this.close_picker(true, w, cx);
                            this.action(open_click.clone(), w, cx);
                        }
                    }))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        if live {
                            this.close_picker(true, w, cx);
                            this.action(open_enter.clone(), w, cx);
                        }
                    })),
            )
            .child(
                div()
                    .id(clear_id)
                    .relative()
                    .flex_none()
                    .w(px(26.))
                    .h_full()
                    .border_l_1()
                    .border_color(rgb(divider))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tab_index(0)
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    .child(icon("close", p.muted, 12.))
                    .child(tracked(&self.frame, clear_control, false))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.action(clear_click.clone(), w, cx);
                    }))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        this.action(clear_enter.clone(), w, cx);
                    })),
            )
    }

    /// Top strip inside the composer showing active Shares (only rendered when
    /// at least one Share is active, keeping the idle composer to a single row).
    fn active_shares_strip(&self, controller: &AgentRenderSnapshot, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let state = &controller.state;
        let live = match settings_line(state.configured, state.no_harness, state.connected) {
            SettingsLine::Controls { live } => live,
            SettingsLine::Nothing | SettingsLine::Status => return None,
        };
        let mut chips: Vec<Div> = Vec::new();

        // Active Clipboard Share
        match controller.clipboard_share {
            ClipboardShareMode::Off => {}
            ClipboardShareMode::Once | ClipboardShareMode::Allowance => {
                let allowance = controller.clipboard_share == ClipboardShareMode::Allowance;
                chips.push(self.active_share_chip(
                    "agent-share-clipboard-active".into(),
                    "agent-share-clipboard-clear".into(),
                    "clipboard",
                    "Clipboard".into(),
                    allowance,
                    controller.share_menu == Some(ShareMenuKind::Clipboard),
                    live,
                    ThreadAction::ToggleShareMenu,
                    ThreadAction::ClearClipboardShare,
                    "share-clipboard-active".into(),
                    "share-clipboard-off".into(),
                    p,
                    cx,
                ));
            }
        }

        // Active Visual Allowances: one chip per allowance up to 2; collapse at 3+.
        let visual_open = controller.share_menu == Some(ShareMenuKind::Visual);
        if controller.visual_allowances.len() >= 3 {
            let all_windows = controller
                .visual_allowances
                .iter()
                .all(|t| matches!(t, VisualShareTarget::Window(_)));
            let noun = if all_windows { "windows" } else { "screens" };
            chips.push(self.active_share_chip(
                "agent-share-window-active".into(),
                "agent-share-window-clear".into(),
                "application",
                format!("{} {noun}", controller.visual_allowances.len()),
                true,
                visual_open,
                live,
                ThreadAction::ToggleVisualShareMenu,
                ThreadAction::ClearVisualShare,
                "share-window-active".into(),
                "share-window-off".into(),
                p,
                cx,
            ));
        } else if !controller.visual_allowances.is_empty() {
            for (idx, target) in controller.visual_allowances.iter().enumerate() {
                let kind_icon = match target {
                    VisualShareTarget::Window(_) => "application",
                    VisualShareTarget::Display(_) => "display",
                };
                let label = Self::visual_target_short_label(controller, target);
                let revoke = ThreadAction::RevokeVisualAllowance(target.clone());
                let clear_control = if controller.visual_allowances.len() == 1 {
                    "share-window-off".to_string()
                } else {
                    control_id(&revoke)
                };
                chips.push(self.active_share_chip(
                    SharedString::from(format!("agent-share-window-active-{idx}")),
                    SharedString::from(format!("agent-share-window-clear-{idx}")),
                    kind_icon,
                    label,
                    true,
                    visual_open,
                    live,
                    ThreadAction::ToggleVisualShareMenu,
                    revoke,
                    if idx == 0 {
                        "share-window-active".into()
                    } else {
                        format!("share-window-active-{idx}")
                    },
                    clear_control,
                    p,
                    cx,
                ));
            }
        } else if let VisualShareMode::Once(target) | VisualShareMode::Allowance(target) = &controller.visual_share {
            let allowance = controller.visual_share.is_allowance();
            let kind_icon = match target {
                VisualShareTarget::Window(_) => "application",
                VisualShareTarget::Display(_) => "display",
            };
            let label = Self::visual_target_short_label(controller, target);
            chips.push(self.active_share_chip(
                "agent-share-window-active".into(),
                "agent-share-window-clear".into(),
                kind_icon,
                label,
                allowance,
                visual_open,
                live,
                ThreadAction::ToggleVisualShareMenu,
                ThreadAction::ClearVisualShare,
                "share-window-active".into(),
                "share-window-off".into(),
                p,
                cx,
            ));
        }

        // If a one-shot visual share is also staged while allowances exist, show it too.
        if !controller.visual_allowances.is_empty()
            && let VisualShareMode::Once(target) = &controller.visual_share
        {
            let kind_icon = match target {
                VisualShareTarget::Window(_) => "application",
                VisualShareTarget::Display(_) => "display",
            };
            let label = Self::visual_target_short_label(controller, target);
            chips.push(self.active_share_chip(
                "agent-share-window-once-active".into(),
                "agent-share-window-once-clear".into(),
                kind_icon,
                label,
                false,
                visual_open,
                live,
                ThreadAction::ToggleVisualShareMenu,
                ThreadAction::ClearVisualShare,
                "share-window-once-active".into(),
                "share-window-off".into(),
                p,
                cx,
            ));
        }

        // Active Use Shares: Allowances, live turn-uses, and staged once use share.
        let use_open = controller.share_menu == Some(ShareMenuKind::Use);
        let has_staged_once_use = controller
            .staged_once_use
            .as_ref()
            .is_some_and(|t| !controller.use_allowances.contains(t) && !controller.live_turn_uses.contains(t));
        if controller.use_allowances.len() >= 3 {
            let all_windows = controller
                .use_allowances
                .iter()
                .all(|t| matches!(t, VisualShareTarget::Window(_)));
            let noun = if all_windows { "windows" } else { "screens" };
            chips.push(self.active_share_chip(
                "agent-share-use-active".into(),
                "agent-share-use-clear".into(),
                "pointer",
                format!("Use {} {noun}", controller.use_allowances.len()),
                true,
                use_open,
                live,
                ThreadAction::ToggleUseShareMenu,
                ThreadAction::ClearUseShare,
                "share-use-active".into(),
                "share-use-off".into(),
                p,
                cx,
            ));
        } else if !controller.use_allowances.is_empty() {
            for (idx, target) in controller.use_allowances.iter().enumerate() {
                let label = format!("Use {}", Self::visual_target_short_label(controller, target));
                let revoke = ThreadAction::RevokeUseShare(target.clone());
                let clear_control = if controller.use_allowances.len() == 1
                    && controller.live_turn_uses.is_empty()
                    && !has_staged_once_use
                {
                    "share-use-off".to_string()
                } else {
                    control_id(&revoke)
                };
                chips.push(self.active_share_chip(
                    SharedString::from(format!("agent-share-use-active-{idx}")),
                    SharedString::from(format!("agent-share-use-clear-{idx}")),
                    "pointer",
                    label,
                    true,
                    use_open,
                    live,
                    ThreadAction::ToggleUseShareMenu,
                    revoke,
                    if idx == 0 {
                        "share-use-active".into()
                    } else {
                        format!("share-use-active-{idx}")
                    },
                    clear_control,
                    p,
                    cx,
                ));
            }
        }

        // Live turn-scoped (`once`) use shares confirmed in Fulcrum (switch off in one click).
        for (idx, target) in controller.live_turn_uses.iter().enumerate() {
            let label = format!("Use {}", Self::visual_target_short_label(controller, target));
            let revoke = ThreadAction::RevokeUseShare(target.clone());
            let clear_control =
                if controller.use_allowances.is_empty() && controller.live_turn_uses.len() == 1 && !has_staged_once_use
                {
                    "share-use-off".to_string()
                } else {
                    control_id(&revoke)
                };
            chips.push(self.active_share_chip_scoped(
                SharedString::from(format!("agent-share-use-turn-{idx}")),
                SharedString::from(format!("agent-share-use-turn-clear-{idx}")),
                "pointer",
                label,
                true,
                "This turn",
                use_open,
                live,
                ThreadAction::ToggleUseShareMenu,
                revoke,
                if controller.use_allowances.is_empty() && idx == 0 {
                    "share-use-active".into()
                } else {
                    format!("share-use-turn-{idx}")
                },
                clear_control,
                p,
                cx,
            ));
        }

        // Staged one-shot use share (for next message) not already shown as live turn-use or allowance.
        if let Some(target) = controller.staged_once_use.as_ref()
            && !controller.use_allowances.contains(target)
            && !controller.live_turn_uses.contains(target)
        {
            let label = format!("Use {}", Self::visual_target_short_label(controller, target));
            let clear_control = if controller.use_allowances.is_empty() && controller.live_turn_uses.is_empty() {
                "share-use-off".to_string()
            } else {
                "share-use-once-off".to_string()
            };
            chips.push(self.active_share_chip(
                "agent-share-use-once-active".into(),
                "agent-share-use-once-clear".into(),
                "pointer",
                label,
                false,
                use_open,
                live,
                ThreadAction::ToggleUseShareMenu,
                ThreadAction::RevokeUseShare(target.clone()),
                "share-use-once-active".into(),
                clear_control,
                p,
                cx,
            ));
        }

        if chips.is_empty() {
            return None;
        }
        Some(
            div()
                .w_full()
                .px(px(12.))
                .pt(px(8.))
                .pb(px(7.))
                .border_b_1()
                .border_color(rgb(style::hairline(p)))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.))
                .children(chips),
        )
    }

    /// Quiet icon-only Share triggers sitting inline on the composer's single
    /// bottom toolbar right beside Send/Stop (no stacked pill row when idle).
    fn share_trigger_buttons(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &controller.state;
        let live = match settings_line(state.configured, state.no_harness, state.connected) {
            SettingsLine::Controls { live } => live,
            SettingsLine::Nothing | SettingsLine::Status => return None,
        };
        let ink = style::accent_ink(p);
        let clip_open = controller.share_menu == Some(ShareMenuKind::Clipboard);
        let clip_active = controller.clipboard_share != ClipboardShareMode::Off;
        let clip_allowed = controller.clipboard_share == ClipboardShareMode::Allowance;

        let win_open = controller.share_menu == Some(ShareMenuKind::Visual);
        let win_active = controller.visual_share != VisualShareMode::Off || !controller.visual_allowances.is_empty();
        let win_allowed = controller.visual_share.is_allowance() || !controller.visual_allowances.is_empty();

        let use_open = controller.share_menu == Some(ShareMenuKind::Use);
        let use_active = controller.use_share != VisualShareMode::Off
            || controller.staged_once_use.is_some()
            || !controller.use_allowances.is_empty()
            || !controller.live_turn_uses.is_empty();
        let use_allowed = controller.use_share.is_allowance()
            || !controller.use_allowances.is_empty()
            || !controller.live_turn_uses.is_empty();

        let trigger = |id: &'static str,
                       icon_name: &'static str,
                       tip: &'static str,
                       control: &'static str,
                       open: bool,
                       active: bool,
                       allowed: bool,
                       action: ThreadAction,
                       cx: &mut Context<Self>| {
            let icon_color = if allowed {
                ink
            } else if open {
                p.text
            } else {
                p.muted
            };
            let bg = if allowed {
                Some(style::mix(field_fill(p), ink, if p.is_dark() { 0.14 } else { 0.09 }))
            } else if open {
                Some(if p.is_dark() {
                    style::mix(field_fill(p), p.text, 0.11)
                } else {
                    p.surface
                })
            } else if active {
                Some(if p.is_dark() {
                    style::mix(field_fill(p), p.text, 0.06)
                } else {
                    p.surface
                })
            } else {
                None
            };
            let border = if allowed {
                rgb(style::mix(field_fill(p), ink, if p.is_dark() { 0.35 } else { 0.28 })).into()
            } else if open {
                rgb(style::mix(p.line, p.text, 0.30)).into()
            } else if active {
                rgb(p.line).into()
            } else {
                transparent_black()
            };
            let action_click = action.clone();
            let action_enter = action;
            div()
                .id(id)
                .relative()
                .flex_none()
                .size(px(style::CONTROL))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(border)
                .when_some(bg, |d, c| d.bg(rgb(c)))
                .flex()
                .items_center()
                .justify_center()
                .tab_index(0)
                .when(live, |d| {
                    d.cursor_pointer().hover(move |s| s.bg(rgb(style::hover_fill(p))))
                })
                .when(!live, |d| d.opacity(0.5))
                .focus(move |s| s.border_color(rgb(p.focus)))
                .child(icon(icon_name, icon_color, 16.))
                .child(tracked(&self.frame, control.into(), false))
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into())
                .on_click(cx.listener(move |this, _, w, cx| {
                    if live {
                        this.close_picker(true, w, cx);
                        this.action(action_click.clone(), w, cx);
                    }
                }))
                .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                    cx.stop_propagation();
                    if live {
                        this.close_picker(true, w, cx);
                        this.action(action_enter.clone(), w, cx);
                    }
                }))
        };

        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(trigger(
                    "agent-share-clipboard",
                    "clipboard",
                    "Share clipboard",
                    "share-clipboard",
                    clip_open,
                    clip_active,
                    clip_allowed,
                    ThreadAction::ToggleShareMenu,
                    cx,
                ))
                .child(trigger(
                    "agent-share-window",
                    "display",
                    "Share window or display",
                    "share-window",
                    win_open,
                    win_active,
                    win_allowed,
                    ThreadAction::ToggleVisualShareMenu,
                    cx,
                ))
                .child(trigger(
                    "agent-share-use",
                    "pointer",
                    "Use window or display",
                    "share-use",
                    use_open,
                    use_active,
                    use_allowed,
                    ThreadAction::ToggleUseShareMenu,
                    cx,
                )),
        )
    }

    /// Capturable targets shown in the Window/Display Share popover in keyboard
    /// navigation order: windows on the active workspace first, then displays.
    fn visual_share_capturable_targets(controller: &AgentRenderSnapshot) -> Vec<VisualShareTarget> {
        let mut out: Vec<VisualShareTarget> = controller
            .shareable_windows
            .iter()
            .filter(|w| w.workspace == controller.active_workspace)
            .map(|w| VisualShareTarget::Window(w.id.clone()))
            .collect();
        out.extend(
            controller
                .shareable_displays
                .iter()
                .cloned()
                .map(VisualShareTarget::Display),
        );
        out
    }

    /// Footer key hint bar shared by both Share popovers, with clear weight and
    /// colour separation between keycaps and actions.
    fn share_menu_footer(hints: &[(&'static str, &'static str)], p: Palette) -> Div {
        let mut bar = div()
            .mx(px(2.))
            .mt(px(4.))
            .px(px(6.))
            .pt(px(9.))
            .pb(px(4.))
            .border_t_1()
            .border_color(rgb(style::hairline(p)))
            .flex()
            .items_center()
            .flex_wrap()
            .gap_x(px(10.))
            .gap_y(px(4.));
        for &(key, verb) in hints {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .px(px(4.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(rgb(style::mix(p.elevated(), p.line, 0.35)))
                            .font_family("IBM Plex Mono")
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(p.text))
                            .child(key),
                    )
                    .child(div().text_size(px(style::META)).text_color(rgb(p.muted)).child(verb)),
            );
        }
        bar
    }

    /// Compact 2-choice popover opened by the composer's Clipboard Share control.
    fn share_menu_panel(&self, controller: &AgentRenderSnapshot, p: Palette, cx: &mut Context<Self>) -> Div {
        let ink = style::accent_ink(p);
        let highlighted = self.share_menu_row.min(1);
        let active_mode = controller.clipboard_share;
        let border = style::mix(p.line, p.text, if p.is_dark() { 0.16 } else { 0.14 });

        let focus_fill = style::popover_row_focus(p);
        let focus_bar = style::mix(p.muted, p.text, 0.55);

        let row = |idx: usize,
                   id: &'static str,
                   label: &'static str,
                   detail: &'static str,
                   mode: ClipboardShareMode,
                   cx: &mut Context<Self>| {
            let is_highlighted = highlighted == idx;
            let is_active = active_mode == mode;
            let action_click = ThreadAction::PickClipboardShare(mode);
            let action_enter = ThreadAction::PickClipboardShare(mode);
            let control = control_id(&action_click);

            div()
                .id(id)
                .relative()
                .tab_index(0)
                .w_full()
                .pl(px(8.))
                .pr(px(8.))
                .py(px(7.))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(transparent_black())
                .when(is_highlighted, |d| d.bg(rgb(focus_fill)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(focus_fill)))
                .focus(move |s| s.border_color(rgb(p.focus)).bg(rgb(focus_fill)))
                .when(is_highlighted, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(1.))
                            .top(px(6.))
                            .bottom(px(6.))
                            .w(px(2.))
                            .rounded_full()
                            .bg(rgb(focus_bar)),
                    )
                })
                .child(
                    div()
                        .text_size(px(style::UI))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.text))
                        .child(label),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().text_size(px(style::SMALL)).text_color(rgb(p.muted)).child(detail))
                        .when(is_active, |d| d.child(icon("check", ink, 13.))),
                )
                .child(tracked(&self.frame, control, false))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.action(action_click.clone(), w, cx);
                }))
                .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                    cx.stop_propagation();
                    this.action(action_enter.clone(), w, cx);
                }))
        };

        div()
            .w_full()
            .p(px(6.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(border))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .px(px(8.))
                    .pt(px(3.))
                    .pb(px(5.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(style::UI))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.text))
                                    .child("Share clipboard"),
                            )
                            .when(active_mode != ClipboardShareMode::Off, |h| {
                                h.child(
                                    div()
                                        .id("share-clipboard-menu-stop")
                                        .relative()
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(style::RADIUS_S))
                                        .cursor_pointer()
                                        .text_size(px(style::META))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(p.muted))
                                        .hover(move |s| s.text_color(rgb(p.text)).bg(rgb(style::hover_fill(p))))
                                        .child("Stop sharing")
                                        .child(tracked(&self.frame, "share-clipboard-off".into(), false))
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.action(ThreadAction::ClearClipboardShare, w, cx);
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(style::META))
                            .text_color(rgb(p.muted))
                            .child("Includes your clipboard and highlighted selection"),
                    ),
            )
            .child(row(
                0,
                "share-menu-once",
                "Share once",
                "Next message only",
                ClipboardShareMode::Once,
                cx,
            ))
            .child(row(
                1,
                "share-menu-allowance",
                "Allow in thread",
                "Until switched off",
                ClipboardShareMode::Allowance,
                cx,
            ))
            .child(Self::share_menu_footer(
                &[("↑↓", "move"), ("Enter", "pick"), ("Esc", "close")],
                p,
            ))
    }

    /// Targets currently requested by a waiting inline Share card in this thread.
    fn waiting_visual_request_targets(controller: &AgentRenderSnapshot, use_mode: bool) -> Vec<VisualShareTarget> {
        let mut out = Vec::new();
        for turn in &controller.state.turns {
            for req in &turn.share_requests {
                if agent::share_request_view(&turn.state, req) != agent::RequestView::Waiting {
                    continue;
                }
                if let Some(target) = req.target.as_deref() {
                    match (use_mode, req.kind.as_str()) {
                        (false, "window") | (true, "use_window") => {
                            out.push(VisualShareTarget::Window(normalize_window_id(target)));
                        }
                        (false, "display") | (true, "use_display") => {
                            out.push(VisualShareTarget::Display(target.to_string()));
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }

    /// Unified single-list Window & Display Share popover (used for both capture
    /// shares when `use_mode == false` and use shares when `use_mode == true`).
    fn visual_share_menu_panel(
        &self,
        controller: &AgentRenderSnapshot,
        use_mode: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let ink = style::accent_ink(p);
        let border = style::mix(p.line, p.text, if p.is_dark() { 0.16 } else { 0.14 });
        let capturable_targets = Self::visual_share_capturable_targets(controller);
        let capturable_count = capturable_targets.len();
        let highlighted = if capturable_count == 0 {
            usize::MAX
        } else {
            self.share_menu_row.min(capturable_count - 1)
        };
        let active_allowances = if use_mode {
            &controller.use_allowances
        } else {
            &controller.visual_allowances
        };
        let highlighted_is_allowed = capturable_targets.get(highlighted).is_some_and(|t| {
            active_allowances.contains(t)
                || (use_mode
                    && (controller.live_turn_uses.contains(t) || controller.staged_once_use.as_ref() == Some(t)))
        });
        let requested_targets = Self::waiting_visual_request_targets(controller, use_mode);

        let active_windows: Vec<_> = controller
            .shareable_windows
            .iter()
            .filter(|w| w.workspace == controller.active_workspace)
            .collect();
        let other_windows: Vec<_> = controller
            .shareable_windows
            .iter()
            .filter(|w| w.workspace != controller.active_workspace)
            .collect();

        let title_text = if use_mode {
            "Use window or display"
        } else {
            "Share window or display"
        };
        let subtitle_text = if use_mode {
            "Once: this turn only  ·  Allow: until switched off or closed"
        } else {
            "Once: next message only  ·  Allow: until switched off or closed"
        };

        let mut panel = div()
            .w_full()
            .p(px(6.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(border))
            .shadow(style::popover_shadow(p))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .px(px(8.))
                    .pt(px(3.))
                    .pb(px(5.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(style::UI))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child(title_text),
                    )
                    .child(
                        div()
                            .text_size(px(style::META))
                            .text_color(rgb(p.muted))
                            .child(subtitle_text),
                    ),
            );

        if active_windows.is_empty() && controller.shareable_displays.is_empty() && other_windows.is_empty() {
            panel = panel.child(
                div()
                    .px(px(8.))
                    .py(px(8.))
                    .text_size(px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(if use_mode {
                        "No windows or displays available to use."
                    } else {
                        "No windows or displays available to capture."
                    }),
            );
            return panel.child(Self::share_menu_footer(&[("Esc", "close")], p));
        }

        let mut scroll_rows = div()
            .id(if use_mode {
                "share-use-target-list"
            } else {
                "share-target-list"
            })
            .max_h(px(380.))
            .overflow_y_scroll()
            .track_scroll(&self.share_menu_scroll)
            .flex()
            .flex_col()
            .gap(px(4.));

        let mut nav_idx = 0usize;

        let build_capturable_row = |nav_idx: usize,
                                    row_id: SharedString,
                                    kind_icon: &'static str,
                                    title: String,
                                    subtitle: Option<String>,
                                    target: VisualShareTarget,
                                    is_allowed: bool,
                                    is_turn_live: bool,
                                    is_once: bool,
                                    is_requested: bool,
                                    is_highlighted: bool,
                                    cx: &mut Context<Self>| {
            let select_click = ThreadAction::SelectVisualTarget(target.clone());
            let select_control = control_id(&select_click);
            let once_action = if use_mode {
                ThreadAction::PickUseShare {
                    target: target.clone(),
                    scope: ShareScope::Once,
                }
            } else {
                ThreadAction::PickVisualShare {
                    target: target.clone(),
                    scope: ShareScope::Once,
                }
            };
            let once_click = once_action.clone();
            let once_enter = once_action.clone();
            let once_control = control_id(&once_action);
            let allow_action = if use_mode {
                ThreadAction::PickUseShare {
                    target: target.clone(),
                    scope: ShareScope::Allowance,
                }
            } else {
                ThreadAction::PickVisualShare {
                    target: target.clone(),
                    scope: ShareScope::Allowance,
                }
            };
            let allow_upgrade = allow_action.clone();
            let allow_upgrade_enter = allow_action.clone();
            let allow_click = allow_action.clone();
            let allow_enter = allow_action.clone();
            let allow_control = control_id(&allow_action);
            let revoke_action = if use_mode {
                ThreadAction::RevokeUseShare(target.clone())
            } else {
                ThreadAction::RevokeVisualAllowance(target.clone())
            };
            let revoke_click = revoke_action.clone();
            let revoke_enter = revoke_action.clone();
            let revoke_control = control_id(&revoke_action);
            let clear_once_action = if use_mode {
                ThreadAction::RevokeUseShare(target.clone())
            } else {
                ThreadAction::ClearVisualShare
            };
            let clear_once_click = clear_once_action.clone();
            let clear_once_enter = clear_once_action;
            let clear_once_control = if use_mode {
                "share-use-popover-once-off".to_string()
            } else {
                "share-window-off".to_string()
            };
            let focus_fill = style::popover_row_focus(p);
            let focus_bar = style::mix(p.muted, p.text, 0.55);
            let is_live_granted = is_allowed || is_turn_live;
            let row_click_action = if is_live_granted { select_click } else { once_action };
            let row_bg = if is_highlighted {
                Some(focus_fill)
            } else if is_live_granted {
                Some(style::mix(p.elevated(), ink, if p.is_dark() { 0.10 } else { 0.08 }))
            } else {
                None
            };
            let row_border = transparent_black();

            div()
                .id(row_id.clone())
                .relative()
                .w_full()
                .px(px(8.))
                .py(px(6.))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(row_border)
                .when_some(row_bg, |d, c| d.bg(rgb(c)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(focus_fill)))
                .when(is_highlighted, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(1.))
                            .top(px(7.))
                            .bottom(px(7.))
                            .w(px(2.))
                            .rounded_full()
                            .bg(rgb(focus_bar)),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_none().child(icon(
                            kind_icon,
                            if is_live_granted { ink } else { p.muted },
                            15.,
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
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(style::UI))
                                                .font_weight(if is_live_granted {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(rgb(p.text))
                                                .child(title),
                                        )
                                        .when(is_requested && !is_live_granted, |row| {
                                            row.child(
                                                div()
                                                    .flex_none()
                                                    .px(px(5.))
                                                    .py(px(1.))
                                                    .rounded(px(4.))
                                                    .bg(rgb(style::mix(p.elevated(), p.warning(), 0.16)))
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(p.warning()))
                                                    .child("Requested"),
                                            )
                                        }),
                                )
                                .when_some(subtitle, |col, detail| {
                                    col.child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(px(style::SMALL))
                                            .text_color(rgb(p.muted))
                                            .child(detail),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(is_live_granted, |right| {
                            right
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(div().size(px(6.)).rounded_full().bg(rgb(ink)))
                                        .child(
                                            div()
                                                .text_size(px(style::META))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(ink))
                                                .child(if is_allowed { "Allowed" } else { "This turn" }),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{row_id}-revoke")))
                                        .relative()
                                        .tab_index(0)
                                        .size(px(style::CONTROL))
                                        .rounded(px(style::RADIUS_S))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(rgb(p.surface)))
                                        .focus(move |s| s.border_1().border_color(rgb(p.focus)))
                                        .child(icon("close", p.muted, 12.))
                                        .child(tracked(&self.frame, revoke_control.clone(), false))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.action(revoke_click.clone(), w, cx);
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            this.action(revoke_enter.clone(), w, cx);
                                        })),
                                )
                        })
                        .when(!is_live_granted && is_once, |right| {
                            right
                                .child(
                                    div()
                                        .text_size(px(style::META))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(p.muted))
                                        .child("Once"),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{row_id}-upgrade-allow")))
                                        .relative()
                                        .tab_index(0)
                                        .h(px(26.))
                                        .px(px(8.))
                                        .rounded(px(style::RADIUS_S))
                                        .border_1()
                                        .border_color(rgb(style::hairline(p)))
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .text_size(px(style::META))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(p.muted))
                                        .hover(move |s| s.text_color(rgb(p.text)).bg(rgb(p.surface)))
                                        .focus(move |s| s.border_color(rgb(p.focus)))
                                        .child("Allow")
                                        .child(tracked(&self.frame, allow_control.clone(), false))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.action(allow_upgrade.clone(), w, cx);
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            this.action(allow_upgrade_enter.clone(), w, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{row_id}-clear-once")))
                                        .relative()
                                        .tab_index(0)
                                        .size(px(style::CONTROL))
                                        .rounded(px(style::RADIUS_S))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(rgb(p.surface)))
                                        .focus(move |s| s.border_1().border_color(rgb(p.focus)))
                                        .child(icon("close", p.muted, 12.))
                                        .child(tracked(&self.frame, clear_once_control.clone(), false))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.action(clear_once_click.clone(), w, cx);
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            this.action(clear_once_enter.clone(), w, cx);
                                        })),
                                )
                        })
                        .when(!is_live_granted && !is_once, |right| {
                            right
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{row_id}-once-{nav_idx}")))
                                        .relative()
                                        .tab_index(0)
                                        .h(px(26.))
                                        .px(px(9.))
                                        .rounded(px(style::RADIUS_S))
                                        .bg(rgb(style::popover_primary_fill(p, is_highlighted)))
                                        .border_1()
                                        .border_color(rgb(style::popover_primary_border(p, is_highlighted)))
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .text_size(px(style::META))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(p.text))
                                        .hover(move |s| s.bg(rgb(p.surface)))
                                        .focus(move |s| s.border_color(rgb(p.focus)))
                                        .child("Once")
                                        .child(tracked(&self.frame, once_control.clone(), false))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.action(once_click.clone(), w, cx);
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            this.action(once_enter.clone(), w, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{row_id}-allow-{nav_idx}")))
                                        .relative()
                                        .tab_index(0)
                                        .h(px(26.))
                                        .px(px(8.))
                                        .rounded(px(style::RADIUS_S))
                                        .border_1()
                                        .border_color(rgb(p.line))
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .text_size(px(style::META))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(p.text))
                                        .hover(move |s| s.bg(rgb(p.surface)))
                                        .focus(move |s| s.border_color(rgb(p.focus)))
                                        .child("Allow")
                                        .child(tracked(&self.frame, allow_control.clone(), false))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.action(allow_click.clone(), w, cx);
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            this.action(allow_enter.clone(), w, cx);
                                        })),
                                )
                        }),
                )
                .child(tracked(&self.frame, select_control, false))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.share_menu_row = nav_idx;
                    this.action(row_click_action.clone(), w, cx);
                }))
        };

        if !active_windows.is_empty() {
            scroll_rows = scroll_rows.child(
                div()
                    .px(px(8.))
                    .pt(px(2.))
                    .pb(px(1.))
                    .text_size(px(style::META))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .child("This workspace"),
            );
            for (idx, w) in active_windows.iter().enumerate() {
                let target = VisualShareTarget::Window(w.id.clone());
                let is_allowed = active_allowances.contains(&target);
                let is_turn_live = use_mode && controller.live_turn_uses.contains(&target);
                let is_once = if use_mode {
                    controller.staged_once_use.as_ref() == Some(&target)
                } else {
                    matches!(&controller.visual_share, VisualShareMode::Once(t) if *t == target)
                };
                let is_active = controller.active_window_id.as_deref() == Some(w.id.as_str());
                let norm_target = VisualShareTarget::Window(normalize_window_id(&w.id));
                let is_requested = requested_targets.contains(&norm_target);
                let is_highlighted = highlighted == nav_idx;
                let detail = match (w.detail_label(), is_active && !is_allowed && !is_turn_live && !is_once) {
                    (Some(d), true) => Some(format!("{d} · Active")),
                    (Some(d), false) => Some(d),
                    (None, true) => Some("Active".into()),
                    (None, false) => None,
                };
                let row = build_capturable_row(
                    nav_idx,
                    SharedString::from(format!("share-target-win-{idx}")),
                    "application",
                    w.short_label(),
                    detail,
                    target,
                    is_allowed,
                    is_turn_live,
                    is_once,
                    is_requested,
                    is_highlighted,
                    cx,
                );
                scroll_rows = scroll_rows.child(row);
                nav_idx += 1;
            }
        }

        if !controller.shareable_displays.is_empty() {
            let mut displays_header = div()
                .px(px(8.))
                .pb(px(1.))
                .text_size(px(style::META))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.muted))
                .child("Displays");
            if !active_windows.is_empty() {
                displays_header = displays_header
                    .mt(px(4.))
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(rgb(style::hairline(p)));
            }
            scroll_rows = scroll_rows.child(displays_header);
            for (idx, display) in controller.shareable_displays.iter().enumerate() {
                let target = VisualShareTarget::Display(display.clone());
                let is_allowed = active_allowances.contains(&target);
                let is_turn_live = use_mode && controller.live_turn_uses.contains(&target);
                let is_once = if use_mode {
                    controller.staged_once_use.as_ref() == Some(&target)
                } else {
                    matches!(&controller.visual_share, VisualShareMode::Once(t) if *t == target)
                };
                let is_requested = requested_targets.contains(&target);
                let is_highlighted = highlighted == nav_idx;
                let row = build_capturable_row(
                    nav_idx,
                    SharedString::from(format!("share-target-disp-{idx}")),
                    "display",
                    display.clone(),
                    Some(if use_mode {
                        "App windows on this display".into()
                    } else {
                        "Whole display".into()
                    }),
                    target,
                    is_allowed,
                    is_turn_live,
                    is_once,
                    is_requested,
                    is_highlighted,
                    cx,
                );
                scroll_rows = scroll_rows.child(row);
                nav_idx += 1;
            }
        }

        if !other_windows.is_empty() {
            let caption_ink = style::mix(p.elevated(), p.muted, 0.72);
            let mut section = div()
                .mt(px(4.))
                .pt(px(6.))
                .border_t_1()
                .border_color(rgb(style::hairline(p)))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .px(px(8.))
                        .pb(px(1.))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child("Other workspaces"),
                );
            for (idx, w) in other_windows.iter().enumerate() {
                let target = VisualShareTarget::Window(w.id.clone());
                let is_allowed = active_allowances.contains(&target);
                let is_turn_live = use_mode && controller.live_turn_uses.contains(&target);
                let is_live_granted = is_allowed || is_turn_live;
                let revoke_action = if use_mode {
                    ThreadAction::RevokeUseShare(target)
                } else {
                    ThreadAction::RevokeVisualAllowance(target)
                };
                let revoke_click = revoke_action.clone();
                let revoke_enter = revoke_action.clone();
                let revoke_control = control_id(&revoke_action);
                let short = w.short_label();
                let detail = w.detail_label();
                let row_id = SharedString::from(format!("share-target-other-{idx}"));
                section = section.child(
                    div()
                        .id(row_id.clone())
                        .w_full()
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(transparent_black())
                        .when(is_live_granted, |d| {
                            d.bg(rgb(style::mix(
                                p.elevated(),
                                ink,
                                if p.is_dark() { 0.10 } else { 0.08 },
                            )))
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_none().child(icon(
                                    "application",
                                    if is_live_granted { ink } else { p.muted },
                                    15.,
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
                                                .w_full()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(style::UI))
                                                .font_weight(if is_live_granted {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(rgb(if is_live_granted { p.text } else { p.muted }))
                                                .child(short),
                                        )
                                        .when_some(detail, |col, title| {
                                            col.child(
                                                div()
                                                    .w_full()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .text_size(px(style::SMALL))
                                                    .text_color(rgb(if is_live_granted {
                                                        p.muted
                                                    } else {
                                                        caption_ink
                                                    }))
                                                    .child(title),
                                            )
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(style::META))
                                        .text_color(rgb(p.muted))
                                        .child(format!("Workspace {}", w.workspace)),
                                )
                                .when(is_live_granted, |right| {
                                    right
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.))
                                                .child(div().size(px(6.)).rounded_full().bg(rgb(ink)))
                                                .child(
                                                    div()
                                                        .text_size(px(style::META))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(ink))
                                                        .child(if is_allowed { "Allowed" } else { "This turn" }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("{row_id}-revoke")))
                                                .relative()
                                                .tab_index(0)
                                                .size(px(style::CONTROL))
                                                .rounded(px(style::RADIUS_S))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(rgb(p.surface)))
                                                .focus(move |s| s.border_1().border_color(rgb(p.focus)))
                                                .child(icon("close", p.muted, 12.))
                                                .child(tracked(&self.frame, revoke_control.clone(), false))
                                                .on_click(cx.listener(move |this, _, w, cx| {
                                                    cx.stop_propagation();
                                                    this.action(revoke_click.clone(), w, cx);
                                                }))
                                                .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                                    cx.stop_propagation();
                                                    this.action(revoke_enter.clone(), w, cx);
                                                })),
                                        )
                                }),
                        ),
                );
            }
            section = section.child(
                div()
                    .px(px(8.))
                    .pt(px(1.))
                    .pb(px(1.))
                    .text_size(px(style::META))
                    .text_color(rgb(caption_ink))
                    .child(if use_mode {
                        "Switch to that workspace to use its windows."
                    } else {
                        "Switch to that workspace to share its windows."
                    }),
            );
            scroll_rows = scroll_rows.child(section);
        }

        let footer_hints: &[(&str, &str)] = if highlighted_is_allowed {
            &[("↑↓", "move"), ("Enter", "once"), ("Del", "revoke"), ("Esc", "close")]
        } else {
            &[
                ("↑↓", "move"),
                ("Enter", "once"),
                ("Shift+Enter", "allow"),
                ("Esc", "close"),
            ]
        };

        panel = panel.child(scroll_rows);
        panel.child(Self::share_menu_footer(footer_hints, p))
    }

    /// The picker over the message box: the person's harnesses on a rail,
    /// the providers of the harness picked, the Models of the provider
    /// picked or of a search through every harness, the effort levels of
    /// the thread's Model, the thread's mode, and where Models come from.
    fn picker_panel(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let state = &controller.state;
        let locked = state.mode_locked();
        let current = state.shown_model();
        let query = self.picker_search.read(cx).text().trim().to_lowercase();
        let searching = !query.is_empty();
        let harnesses = state.picker_instances();
        // The harnesses whose Models can be picked: a thread's own alone.
        let offering: Vec<_> = harnesses
            .iter()
            .copied()
            .filter(|inst| state.picker_offers(&inst.config.id))
            .collect();
        let harness = state.picker_instance(self.picker_harness.as_deref());
        let harness_id = harness.map(|inst| inst.config.id.as_str());
        let active = state.active_instance();
        // The thread's Model is ticked only among the Models of its harness.
        let on_active = harness_id.is_none() || harness_id == active;
        // What the harness the rail is on offers, once Lever has said. With
        // no harness known, the picker lists what the drawer holds.
        let offered: Option<&[agent::types::ModelInfo]> = match harness_id {
            Some(id) => state.offer_models(id),
            None => Some(state.models.as_slice()),
        };
        let providers = agent::providers(offered.unwrap_or_default());
        let provider = self
            .picker_provider
            .clone()
            .filter(|id| providers.iter().any(|each| &each.id == id))
            .or_else(|| {
                let model = current.as_deref().filter(|_| on_active)?;
                offered?
                    .iter()
                    .find(|m| m.id == model)
                    .map(|m| m.provider.clone().unwrap_or_default())
            })
            .or_else(|| providers.first().map(|each| each.id.clone()))
            .unwrap_or_default();
        // A pick for a new thread names its harness where the person has
        // more than one to start it on.
        let names_harness = state.thread.is_none() && offering.len() > 1;
        let pick = |instance: Option<&str>, model: &str| match instance {
            Some(instance) if names_harness => Run::PickInstanceModel {
                instance: instance.to_string(),
                model: model.to_string(),
            },
            _ => Run::PickModel(model.to_string()),
        };
        let heading = |text: &'static str| {
            div()
                .px(px(8.))
                .pb(px(4.))
                .text_size(px(style::META))
                .line_height(px(PICKER_HEADING))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.muted))
                .child(text)
        };
        let note = |text: String| {
            div()
                .flex_none()
                .px(px(8.))
                .py(px(4.))
                .text_size(px(style::SMALL))
                .line_height(px(18.))
                .text_color(rgb(p.muted))
                .child(text)
        };
        // One row of a list in the picker, with a tick on the one in use
        // and, in a search, the Model's provider after its name.
        let row = |id: String,
                   control: String,
                   label: String,
                   detail: Option<String>,
                   on: bool,
                   run: Run,
                   cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(id))
                .relative()
                .flex_none()
                .w_full()
                .h(px(style::CONTROL))
                .px(px(8.))
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(style::UI))
                .text_color(rgb(p.text))
                .when(on, |r| r.bg(rgb(p.surface)).font_weight(FontWeight::SEMIBOLD))
                .when(!locked, |r| r.cursor_pointer().hover(move |s| s.bg(rgb(p.surface))))
                .tab_index(0)
                .border_1()
                .border_color(transparent_black())
                .focus(move |s| s.border_color(rgb(p.focus)))
                .child(div().flex_1().min_w_0().text_ellipsis().child(label))
                .when_some(detail, |r, detail| {
                    r.child(
                        div()
                            .flex_none()
                            .max_w(relative(0.4))
                            .text_ellipsis()
                            .text_size(px(style::SMALL))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(rgb(p.muted))
                            .child(detail),
                    )
                })
                .when(on, |r| r.child(div().flex_none().child(icon("check", p.focus, 14.))))
                .child(tracked(&self.frame, control, false))
                .on_click({
                    let run = run.clone();
                    cx.listener(move |this, _, w, cx| {
                        this.dispatch_intent(AgentIntent::Pick(run.clone()), w, cx);
                    })
                })
                .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                    cx.stop_propagation();
                    this.dispatch_intent(AgentIntent::Pick(run.clone()), w, cx);
                }))
        };

        // The room each list has under its heading, past which it scrolls.
        let lists_room = picker_lists_room(window.viewport_size().height.into());
        let list_room = picker_list_room(lists_room);
        // The harnesses, each as its icon: the picker starts here, since two
        // harnesses may each have Models of one provider.
        let mut harness_rail = div()
            .flex_none()
            .pr(px(6.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.))
            // Level with the first row of the lists beside it.
            .child(div().h(px(PICKER_HEADING + 4.)));
        // What a thread runs on, for the harnesses it cannot move to.
        let stays_on = state
            .thread_harness_name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "another harness".to_string());
        for inst in &harnesses {
            let id = inst.config.id.clone();
            let offers = state.picker_offers(&id);
            let on = !searching && Some(id.as_str()) == harness_id;
            let says = if !offers {
                format!("{}  ·  This thread is on {stays_on}", inst.config.name)
            } else if let Some(trouble) = instance_trouble(inst, state.offer_models(&id).is_some()) {
                format!("{}  ·  {trouble}", inst.config.name)
            } else {
                inst.config.name.clone()
            };
            let tip = says.clone();
            let pick = id.clone();
            harness_rail = harness_rail.child(
                div()
                    .id(SharedString::from(format!("picker-harness-{id}")))
                    .role(Role::Button)
                    .aria_label(says)
                    .relative()
                    .flex_none()
                    .size(px(style::CONTROL))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(transparent_black())
                    .when(on, |r| r.bg(rgb(p.surface)))
                    .when(offers, |r| {
                        r.cursor_pointer()
                            .tab_index(0)
                            .focus(move |s| s.border_color(rgb(p.focus)))
                    })
                    .when(offers && !on, |r| r.hover(move |s| s.bg(rgb(p.surface))))
                    // A harness the thread cannot move to is there to be seen.
                    .when(!offers, |r| r.opacity(0.38))
                    .child(thread_list::harness_icon(
                        &rows::instance_mark(inst, &state.instances),
                        18.,
                        if on { p.surface } else { p.elevated() },
                        p,
                    ))
                    .child(tracked(&self.frame, format!("picker-harness:{id}"), false))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into())
                    .on_click({
                        let pick = pick.clone();
                        cx.listener(move |this, _, _, cx| {
                            if offers {
                                this.pick_harness(pick.clone(), cx);
                            }
                        })
                    })
                    .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
                        cx.stop_propagation();
                        if offers {
                            this.pick_harness(pick.clone(), cx);
                        }
                    })),
            );
        }

        // The providers the harness has Models from. A harness that names
        // no provider has no column of them.
        let show_providers = !(providers.len() == 1 && providers[0].id.is_empty());
        let rail = div()
            .flex_none()
            .w(px(116.))
            .pr(px(6.))
            .when(!harnesses.is_empty(), |rail| rail.pl(px(6.)))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(heading("Provider"));
        let mut provider_list = div()
            .id("agent-picker-providers")
            .w_full()
            .max_h(px(list_room))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.));
        for each in &providers {
            let on = !searching && each.id == provider;
            let pick = each.id.clone();
            provider_list = provider_list.child(
                div()
                    .id(SharedString::from(format!("picker-provider-{}", each.id)))
                    .relative()
                    .flex_none()
                    .w_full()
                    .h(px(style::CONTROL))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(style::UI))
                    .when(on, |r| {
                        r.bg(rgb(p.surface))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                    })
                    .when(!on, |r| {
                        r.text_color(rgb(p.muted)).hover(move |s| s.text_color(rgb(p.text)))
                    })
                    .tab_index(0)
                    .border_1()
                    .border_color(transparent_black())
                    .focus(move |s| s.border_color(rgb(p.focus)))
                    .child(div().w_full().text_ellipsis().child(each.name.clone()))
                    .child(tracked(&self.frame, format!("picker-provider:{}", each.id), false))
                    .on_click({
                        let pick = pick.clone();
                        cx.listener(move |this, _, _, cx| this.pick_provider(pick.clone(), cx))
                    })
                    .on_action(cx.listener(move |this, _: &SendMessage, _, cx| {
                        cx.stop_propagation();
                        this.pick_provider(pick.clone(), cx);
                    })),
            );
        }
        let rail = rail.child(provider_list);

        let search_focused = self.picker_search.focus_handle(cx).is_focused(window);
        // The Models scroll under their heading, however many there are.
        let mut models = div()
            .id("agent-picker-models")
            .w_full()
            .max_h(px(list_room))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.));
        let search = div().w_full().px(px(8.)).pt(px(8.)).child(
            div()
                .w_full()
                .h(px(30.))
                .pl(px(8.))
                .pr(px(4.))
                .rounded(px(style::RADIUS_S))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(if search_focused {
                    rgb(p.focus).into()
                } else {
                    transparent_black()
                })
                .flex()
                .items_center()
                .gap(px(4.))
                .child(div().flex_none().child(icon("search", p.muted, 14.)))
                .child(div().flex_1().min_w_0().child(self.picker_search.clone())),
        );
        if searching {
            // A search looks through every harness on the rail, and says
            // which harness and provider each Model it finds is of.
            let groups: Vec<(
                Option<&crowbar_ipc::protocol::HarnessInstanceStatus>,
                &[agent::types::ModelInfo],
            )> = if offering.is_empty() {
                vec![(None, state.models.as_slice())]
            } else {
                offering
                    .iter()
                    .map(|inst| (Some(*inst), state.offer_models(&inst.config.id).unwrap_or_default()))
                    .collect()
            };
            let mut found = false;
            for (inst, offer) in groups {
                let of = inst.map(|inst| inst.config.id.as_str());
                let hits: Vec<_> = offer
                    .iter()
                    .filter(|m| model_matches(m, inst.map(|inst| inst.config.name.as_str()), &query))
                    .collect();
                if hits.is_empty() {
                    continue;
                }
                found = true;
                if let Some(inst) = inst.filter(|_| offering.len() > 1) {
                    models = models.child(
                        div()
                            .flex_none()
                            .px(px(8.))
                            .pt(px(6.))
                            .pb(px(2.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(thread_list::harness_icon(
                                &rows::instance_mark(inst, &state.instances),
                                14.,
                                p.elevated(),
                                p,
                            ))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_ellipsis()
                                    .text_size(px(style::META))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.muted))
                                    .child(inst.config.name.clone()),
                            ),
                    );
                }
                for model in hits {
                    // A Model of a harness the rail is not on is named with
                    // its harness, since two harnesses may offer one Model.
                    let (id, control) = match of.filter(|of| Some(*of) != harness_id) {
                        Some(of) => (
                            format!("picker-model-{of}-{}", model.id),
                            format!("picker-model:{of}:{}", model.id),
                        ),
                        None => (
                            format!("picker-model-{}", model.id),
                            format!("picker-model:{}", model.id),
                        ),
                    };
                    models = models.child(row(
                        id,
                        control,
                        model.label().to_string(),
                        model.provider_name.clone().filter(|name| !name.trim().is_empty()),
                        (of.is_none() || of == active) && current.as_deref() == Some(model.id.as_str()),
                        pick(of, &model.id),
                        cx,
                    ));
                }
            }
            if !found {
                models = models.child(note("No Model has that in its name.".to_string()));
            }
        } else {
            let of_provider: Vec<_> = offered
                .unwrap_or_default()
                .iter()
                .filter(|m| m.provider.as_deref().unwrap_or_default() == provider)
                .collect();
            for model in &of_provider {
                models = models.child(row(
                    format!("picker-model-{}", model.id),
                    format!("picker-model:{}", model.id),
                    model.label().to_string(),
                    None,
                    on_active && current.as_deref() == Some(model.id.as_str()),
                    pick(harness_id, &model.id),
                    cx,
                ));
            }
            if of_provider.is_empty() {
                let trouble = harness.and_then(|inst| instance_trouble(inst, offered.is_some()));
                models = models.child(note(
                    if let Some(error) = state.modes_error.clone().filter(|_| on_active) {
                        error
                    } else if let Some(trouble) = trouble {
                        trouble.to_string()
                    } else if offered.is_none() || (on_active && (state.modes_loading || !state.offer_known)) {
                        "Asking the harness for its Models…".to_string()
                    } else {
                        "No Models here. Set up a harness in Lever Settings.".to_string()
                    },
                ));
            }
        }

        // One of a few choices in a row: effort levels, and modes. The one in
        // use is filled and ticked; full access is in the warning colour.
        let choice =
            |id: String, control: String, label: String, on: bool, caution: bool, run: Run, cx: &mut Context<Self>| {
                let ink = if on && caution { p.warning() } else { p.text };
                div()
                    .id(SharedString::from(id))
                    .relative()
                    .flex_none()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(style::UI))
                    .when(on && caution, |c| {
                        c.bg(rgb(style::mix(p.canvas, p.warning(), 0.18)))
                            .child(icon("shield-off", p.warning(), 13.))
                    })
                    .when(on && !caution, |c| c.bg(rgb(p.surface)))
                    .when(on, |c| c.font_weight(FontWeight::SEMIBOLD).text_color(rgb(ink)))
                    .when(!on, |c| c.text_color(rgb(p.muted)))
                    .when(!locked, |c| {
                        c.cursor_pointer().hover(move |s| s.text_color(rgb(p.text)))
                    })
                    .tab_index(0)
                    .border_1()
                    .border_color(transparent_black())
                    .focus(move |s| s.border_color(rgb(p.focus)))
                    .child(label)
                    .when(on, |c| {
                        c.child(icon("check", if caution { p.warning() } else { p.focus }, 12.))
                    })
                    .child(tracked(&self.frame, control, false))
                    .on_click({
                        let run = run.clone();
                        cx.listener(move |this, _, w, cx| {
                            this.dispatch_intent(AgentIntent::Pick(run.clone()), w, cx);
                        })
                    })
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        this.dispatch_intent(AgentIntent::Pick(run.clone()), w, cx);
                    }))
            };

        let effort = state.shown_effort();
        let levels = current
            .as_deref()
            .and_then(|model| state.efforts.get(model))
            .cloned()
            .unwrap_or_default();
        let wide = column >= 600.;
        let mut efforts = div().flex().gap(px(2.));
        efforts = if wide {
            efforts
                .flex_none()
                .w(px(132.))
                .pl(px(6.))
                .flex_col()
                .items_start()
                .child(heading("Effort"))
        } else {
            efforts
                .w_full()
                .flex_wrap()
                .items_center()
                .child(heading("Effort").pb(px(0.)))
        };
        for level in &levels {
            let label = if level.name.trim().is_empty() {
                state.effort_label(current.as_deref(), &level.id)
            } else {
                level.name.clone()
            };
            efforts = efforts.child(choice(
                format!("picker-effort-{}", level.id),
                format!("picker-effort:{}", level.id),
                label,
                effort.as_deref() == Some(level.id.as_str()),
                false,
                Run::PickEffort(level.id.clone()),
                cx,
            ));
        }
        if levels.is_empty() {
            efforts = efforts.child(
                div()
                    .px(px(8.))
                    .text_size(px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child("This Model has one."),
            );
        }

        let mode = state.shown_mode();
        let offered: Vec<(String, String)> = if state.modes.is_empty() {
            agent::DEFAULT_MODES
                .iter()
                .map(|id| (id.to_string(), agent::mode_name(id, &state.modes)))
                .collect()
        } else {
            state
                .modes
                .iter()
                .map(|m| (m.id.clone(), agent::mode_name(&m.id, &state.modes)))
                .collect()
        };
        let mut modes = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(2.))
            .child(heading("Mode").pb(px(0.)));
        for (id, name) in offered {
            modes = modes.child(choice(
                format!("picker-mode-{id}"),
                format!("picker-mode:{id}"),
                name,
                mode.as_deref() == Some(id.as_str()),
                id == "full-access",
                Run::PickMode(id.clone()),
                cx,
            ));
        }

        let free = state.opencode_free_hosted_models();
        let show_free = state.show_free_models_switch();
        let sources = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(show_free, |row| {
                row.child(
                    free_models_switch("picker-free-models", free, p)
                        .child(tracked(&self.frame, "toggle-free-models".into(), false))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.dispatch_intent(AgentIntent::Pick(Run::SetFreeModels(!free)), w, cx);
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                settings_control("picker-settings", p)
                    .child(tracked(&self.frame, "picker-settings".into(), false))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.close_picker(false, w, cx);
                        this.dispatch_intent(AgentIntent::Pick(Run::Settings), w, cx);
                    })),
            );
        let rule = style::hairline(p);
        // Beside the Models where there is room, and under them where not.
        let (beside, below) = if wide {
            (Some(efforts), None)
        } else {
            (None, Some(efforts))
        };
        div()
            .id("agent-picker")
            .w_full()
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_md()
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, w, cx| this.close_picker(true, w, cx)))
            .child(search)
            .child(
                div()
                    .id("agent-picker-lists")
                    .w_full()
                    .max_h(px(lists_room))
                    .overflow_y_scroll()
                    .p(px(8.))
                    .flex()
                    .when(locked, |d| d.opacity(0.55))
                    .when(!harnesses.is_empty(), |d| {
                        d.child(harness_rail.border_r_1().border_color(rgb(rule)))
                    })
                    .when(show_providers, |d| d.child(rail.border_r_1().border_color(rgb(rule))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(6.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(heading("Model"))
                            .child(models),
                    )
                    .when_some(beside, |d, efforts| {
                        d.child(efforts.border_l_1().border_color(rgb(rule)))
                    }),
            )
            .when_some(below, |d, efforts| {
                d.child(
                    div()
                        .w_full()
                        .px(px(8.))
                        .py(px(6.))
                        .border_t_1()
                        .border_color(rgb(rule))
                        .when(locked, |d| d.opacity(0.55))
                        .child(efforts),
                )
            })
            .child(
                div()
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .border_t_1()
                    .border_color(rgb(rule))
                    .when(locked, |d| d.opacity(0.55))
                    .child(modes),
            )
            .when(locked, |d| {
                d.child(
                    div()
                        .w_full()
                        .px(px(16.))
                        .pb(px(6.))
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child("The Agent is working on this thread. These can change once it stops."),
                )
            })
            .child(
                div()
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .border_t_1()
                    .border_color(rgb(rule))
                    .child(sources),
            )
            .child(
                div()
                    .w_full()
                    .px(px(16.))
                    .py(px(6.))
                    .border_t_1()
                    .border_color(rgb(rule))
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child("Esc close   Type /model, /effort, /mode"),
            )
    }
}

fn styled(id: String, line: &markdown::Line, p: Palette, weight: FontWeight) -> AnyElement {
    if line.text.is_empty() {
        return div().into_any_element();
    }
    let plain = |weight: FontWeight| {
        let mut face = style::face();
        face.weight = weight;
        face
    };
    let run = |len: usize, look: Option<&markdown::Look>| -> TextRun {
        let Some(look) = look else {
            return TextRun {
                len,
                font: plain(weight),
                color: rgb(p.text).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
        };
        let face = if look.code {
            font("IBM Plex Mono")
        } else if look.strong {
            plain(FontWeight::BOLD)
        } else if look.emphasis {
            plain(FontWeight::SEMIBOLD)
        } else {
            plain(weight)
        };
        let color: Hsla = rgb(if look.link.is_some() { p.focus } else { p.text }).into();
        TextRun {
            len,
            font: face,
            color,
            background_color: look.code.then(|| rgb(style::block_fill(p)).into()),
            underline: look.link.is_some().then_some(UnderlineStyle {
                color: Some(color),
                thickness: px(1.),
                wavy: false,
            }),
            strikethrough: look.strike.then_some(StrikethroughStyle {
                color: Some(color),
                thickness: px(1.),
            }),
        }
    };
    let mut display = String::with_capacity(line.text.len());
    let mut runs = Vec::new();
    let mut link_ranges: Vec<std::ops::Range<usize>> = Vec::new();
    let mut link_urls: Vec<String> = Vec::new();
    let mut at = 0;
    for span in &line.spans {
        if span.range.start > at {
            let chunk = &line.text[at..span.range.start];
            display.push_str(chunk);
            runs.push(run(chunk.len(), None));
        }
        let start_in_display = display.len();
        let chunk = &line.text[span.range.clone()];
        display.push_str(chunk);
        runs.push(run(chunk.len(), Some(&span.look)));
        if let Some(url) = &span.look.link {
            if chunk != url.as_str() {
                let suffix = format!(" ({url})");
                display.push_str(&suffix);
                runs.push(TextRun {
                    len: suffix.len(),
                    font: plain(weight),
                    color: rgb(p.muted).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
            link_ranges.push(start_in_display..display.len());
            link_urls.push(url.clone());
        }
        at = span.range.end;
    }
    if at < line.text.len() {
        let chunk = &line.text[at..];
        display.push_str(chunk);
        runs.push(run(chunk.len(), None));
    }
    let text = StyledText::new(display).with_runs(runs);
    if link_ranges.is_empty() {
        text.into_any_element()
    } else {
        InteractiveText::new(SharedString::from(id), text)
            .on_click(link_ranges, move |ix, _, cx| {
                if let Some(url) = link_urls.get(ix) {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                }
            })
            .into_any_element()
    }
}

/// What a turn a wait started says of it, from the first line of the
/// message Lever wrote for it.
fn wait_came_line(message: &str) -> String {
    let first = message.lines().next().unwrap_or_default();
    match first
        .strip_prefix("[A wait you set came: ")
        .and_then(|rest| rest.strip_suffix(".]"))
    {
        Some(what) if !what.trim().is_empty() => format!("A wait came: {what}"),
        _ => "A wait the Agent set came".to_string(),
    }
}

/// The tallest the rows of the waits strip grow before they scroll: three
/// rows and a part of the fourth, so it shows there are more.
const WAITS_STRIP_MAX: f32 = 196.;

/// How a wait's line in the strip reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WaitTone {
    Held,
    Came,
    Quiet,
}

fn wait_icon(on: &str) -> &'static str {
    match on {
        "time" => "clock",
        "process_exited" => "terminal",
        _ => "application",
    }
}

/// When a wait on the clock next comes, in the person's own time.
fn wait_when(next: i64, today: chrono::NaiveDate) -> String {
    use chrono::TimeZone;
    let Some(at) = chrono::Local.timestamp_opt(next, 0).single() else {
        return String::new();
    };
    let date = at.date_naive();
    let clock = at.format("%H:%M");
    if date == today {
        format!("today at {clock}")
    } else if today.succ_opt() == Some(date) {
        format!("tomorrow at {clock}")
    } else {
        format!("on {} at {clock}", at.format("%a, %b %-d"))
    }
}

/// What a wait waits on, as the strip says it: a time for once in the
/// person's own time, and anything else as Lever says it.
fn wait_title(wait: &agent::types::WaitWire, today: chrono::NaiveDate) -> String {
    match (wait.on.as_str(), wait.repeat, wait.next) {
        ("time", false, Some(next)) => {
            let when = wait_when(next, today);
            let mut chars = when.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => wait.what.clone(),
            }
        }
        _ => wait.what.clone(),
    }
}

/// The line under a wait in the strip: why it is held, that it came, or when
/// it comes and how often.
fn wait_line(wait: &agent::types::WaitWire, today: chrono::NaiveDate) -> (String, WaitTone) {
    match wait.held.as_deref() {
        Some("too-often") => {
            return (
                "Held: it came too often. Your next message lifts it.".into(),
                WaitTone::Held,
            );
        }
        Some("passed") => {
            return ("Passed while it was held. It will not come.".into(), WaitTone::Quiet);
        }
        Some(_) => return ("Held until your next message".into(), WaitTone::Held),
        None => {}
    }
    if wait.came {
        return ("Came. Its turn starts when the thread is free.".into(), WaitTone::Came);
    }
    let mut parts = Vec::new();
    match (wait.on.as_str(), wait.repeat, wait.next) {
        ("time", true, Some(next)) => parts.push(format!("Next: {}", wait_when(next, today))),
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

/// The fill of what the person said.
/// The amber YOLO mode and a root allowance show in: the theme's warning
/// colour, made to read against the canvas.
pub(crate) fn yolo_amber(p: Palette) -> u32 {
    crowbar_theme::ensure_contrast(p.warning(), p.canvas, 3.0)
}

fn bubble_fill(p: Palette) -> u32 {
    if p.is_dark() {
        p.surface
    } else {
        style::mix(p.surface, p.line, 0.28)
    }
}

/// The fill of the message box.
fn field_fill(p: Palette) -> u32 {
    if p.is_dark() {
        style::mix(p.canvas, p.surface, 0.6)
    } else {
        p.elevated()
    }
}

/// A line of what the person typed, with what they put between backticks
/// as code. Nothing else they typed is taken for markup.
pub(crate) fn code_spans(source: &str) -> markdown::Line {
    let mut text = String::new();
    let mut spans = Vec::new();
    let mut rest = source;
    while let Some(open) = rest.find('`') {
        let after = &rest[open + 1..];
        match after.find('`') {
            None => break,
            // Two backticks with nothing between them are two backticks.
            Some(0) => {
                text.push_str(&rest[..open + 2]);
                rest = &after[1..];
            }
            Some(close) => {
                text.push_str(&rest[..open]);
                let start = text.len();
                text.push_str(&after[..close]);
                spans.push(markdown::Span {
                    range: start..text.len(),
                    look: markdown::Look {
                        code: true,
                        ..Default::default()
                    },
                });
                rest = &after[close + 1..];
            }
        }
    }
    text.push_str(rest);
    markdown::Line { text, spans }
}

fn message_bubble(text: String, p: Palette) -> Div {
    let mut said = div()
        .max_w(relative(0.86))
        .px(px(14.))
        .py(px(9.))
        .rounded(px(style::RADIUS_L))
        .bg(rgb(bubble_fill(p)))
        .flex()
        .flex_col()
        .text_size(px(style::BODY))
        .line_height(px(style::BODY_LINE))
        .text_color(rgb(p.text));
    // Code in the bubble sits on the canvas, not on the bubble's own fill.
    let mut within = p;
    within.canvas = bubble_fill(p);
    within.surface = style::mix(bubble_fill(p), p.text, 0.22);
    for (at, line) in text.split('\n').enumerate() {
        said = said.child(if line.is_empty() {
            div().h(px(style::BODY_LINE)).into_any_element()
        } else {
            styled(format!("said-{at}"), &code_spans(line), within, FontWeight::NORMAL)
        });
    }
    div().w_full().flex().justify_end().child(said)
}

/// Whether the drawer can currently offer "Send again" on a failed turn:
/// Lever is reachable, sending is allowed, and no structured question owns the composer.
pub(crate) fn can_offer_send_again(reachable: bool, controller: &agent::AgentRenderSnapshot) -> bool {
    reachable && controller.state.can_send() && controller.pending_question.is_none()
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
pub(crate) fn shown_list<T>(picker_open: bool, list: Option<T>) -> Option<T> {
    list.filter(|_| !picker_open)
}

/// One thing an act's row says after its title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActSays<'a> {
    /// What the person answered the act's request with.
    Answered(&'a str),
    /// How the act stands.
    Stands(&'a str),
}

/// What an act's row says after its title: what the person answered its
/// request with, and how the act stands unless it is done, which says
/// nothing. An act that was allowed and then failed says both, so the
/// answer never stands in for how the act ended.
pub(crate) fn act_says<'a>(outcome: Option<&'a str>, stands: &'a str) -> Vec<ActSays<'a>> {
    outcome
        .map(ActSays::Answered)
        .into_iter()
        .chain((stands != "Done").then_some(ActSays::Stands(stands)))
        .collect()
}

/// The rows of the project popup's folder list: the way up, then the
/// folders whose name has what the person typed. Each is its name, whether
/// it is the way up, and its path.
pub(crate) fn folder_rows(proj: &agent::controller::ProjectFormState, query: &str) -> Vec<(String, bool, String)> {
    // A path typed in full is somewhere to go, not a name to narrow by: it
    // reaches a folder the list leaves out, as a hidden one, or one past
    // the most Lever lists.
    if let Some(path) = typed_path(query, proj.browse_home.as_deref()) {
        return vec![(format!("Go to {}", query.trim()), false, path)];
    }
    let query = query.trim().to_lowercase();
    let up = proj
        .browse_parent
        .iter()
        .map(|parent| ("..".to_string(), true, parent.clone()));
    let entries = proj
        .browse_entries
        .iter()
        .filter(|entry| query.is_empty() || entry.name.to_lowercase().contains(&query))
        .map(|entry| (format!("{}/", entry.name), false, entry.path.clone()));
    up.chain(entries).collect()
}

/// The row the keys are on after a step up or down a list of `rows`, going
/// round at either end.
pub(crate) fn stepped_row(row: usize, rows: usize, up: bool) -> usize {
    if rows == 0 {
        return 0;
    }
    let step = if up { rows - 1 } else { 1 };
    (row.min(rows - 1) + step) % rows
}

/// A path the person typed in full in the folder list's field: one from
/// the root, or from home with `~`. Anything else is part of a name.
pub(crate) fn typed_path(query: &str, home: Option<&str>) -> Option<String> {
    let query = query.trim();
    if query.starts_with('/') {
        return Some(query.to_string());
    }
    let rest = query.strip_prefix('~')?;
    if !(rest.is_empty() || rest.starts_with('/')) {
        return None;
    }
    Some(format!("{}{rest}", home?.trim_end_matches('/')))
}

/// What the message box's line of settings shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsLine {
    /// Nothing: no Agent is set up.
    Nothing,
    /// Words that say why there is nothing to pick.
    Status,
    /// The thread's Model and mode. They open the picker only while `live`:
    /// with Lever out of reach they stay, dimmed, so the person still sees
    /// what the thread runs on.
    Controls { live: bool },
}

pub(crate) fn settings_line(configured: bool, no_harness: bool, connected: bool) -> SettingsLine {
    if !configured {
        SettingsLine::Nothing
    } else if no_harness {
        SettingsLine::Status
    } else {
        SettingsLine::Controls { live: connected }
    }
}

/// The most room the picker's lists take, on a surface this tall: what is
/// left once the header, the picker's other rows, and the message box have
/// theirs. Past it the lists scroll, so nothing of the picker is pushed off
/// a small window. Never less than three rows.
pub(crate) fn picker_lists_room(surface_height: f32) -> f32 {
    const AROUND: f32 = 390.;
    (surface_height - AROUND).clamp(3. * 30. + 16., 420.)
}

/// The height of a line of a heading over one of the picker's lists.
const PICKER_HEADING: f32 = 16.;

/// The room one of the picker's lists has under its heading, of the room
/// they have together. Past it that list scrolls, and its heading stays.
pub(crate) fn picker_list_room(lists_room: f32) -> f32 {
    // The space around the lists, and the heading with the gap under it.
    lists_room - 16. - (PICKER_HEADING + 4.)
}

/// Why a harness has no Models to pick, where its state says, as the
/// picker's rail and its list tell the person. `offer_known` is whether
/// Lever has said what the harness offers.
pub(crate) fn instance_trouble(
    inst: &crowbar_ipc::protocol::HarnessInstanceStatus,
    offer_known: bool,
) -> Option<&'static str> {
    use crowbar_ipc::protocol::{HarnessKind, InstanceState};
    let free_hosted = inst.config.kind == HarnessKind::OpenCode && inst.config.free_hosted_models;
    match inst.state {
        _ if !inst.config.enabled => Some("Off"),
        InstanceState::Off => Some("Off"),
        InstanceState::NotInstalled => Some("Not installed"),
        InstanceState::NotSignedIn if !free_hosted && !offer_known => Some("Not signed in"),
        InstanceState::Locked => Some("Locked"),
        InstanceState::UnsupportedVersion => Some("Unsupported version"),
        _ => None,
    }
}

/// Whether a search in the picker finds `model`: by its name, its ID, its
/// provider's name, or the name of its harness.
pub(crate) fn model_matches(model: &agent::types::ModelInfo, harness: Option<&str>, query: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(query);
    has(model.label()) || has(&model.id) || model.provider_name.as_deref().is_some_and(has) || harness.is_some_and(has)
}

/// The switch for free hosted Models, as the picker and the Model list both
/// show it: its knob is to the right while they are on.
fn free_models_switch(id: &'static str, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex_none()
        .h(px(26.))
        .px(px(8.))
        .rounded(px(style::RADIUS_S))
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .text_size(px(style::UI))
        .text_color(rgb(p.text))
        .hover(move |s| s.bg(rgb(p.surface)))
        .child("Free hosted Models")
        .child(
            div()
                .flex_none()
                .w(px(28.))
                .h(px(16.))
                .p(px(2.))
                .rounded_full()
                .bg(rgb(if on { p.accent } else { p.line }))
                .flex()
                .when(on, |s| s.justify_end())
                .child(
                    div()
                        .size(px(12.))
                        .rounded_full()
                        .bg(rgb(if on { p.on_accent } else { p.elevated() })),
                ),
        )
        .child(
            div()
                .text_size(px(style::SMALL))
                .text_color(rgb(p.muted))
                .child(if on { "On" } else { "Off" }),
        )
}

/// Quiet link at the foot of the Model picker that opens Lever Settings.
fn settings_control(id: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label("Lever Settings")
        .relative()
        .flex_none()
        .h(px(26.))
        .px(px(8.))
        .rounded(px(style::RADIUS_S))
        .flex()
        .items_center()
        .gap(px(5.))
        .cursor_pointer()
        .text_size(px(style::UI))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(p.muted))
        .hover(move |s| s.bg(rgb(p.surface)).text_color(rgb(p.text)))
        .child(icon("gear", p.muted, 13.))
        .child("Lever Settings")
}

/// What a folded desktop context says of itself in the turn's work header:
/// how many windows a baseline named, or how many changes a delta carried.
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
                    .map(|d| d.change_count())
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
fn turn_status(label: String, color: u32) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(style::SMALL))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(style::state_dot(color))
        .child(label)
}

/// What went wrong, set apart from what the Agent said.
fn failure_card(text: String, p: Palette) -> Div {
    failure_card_with(text, None, p)
}

/// What went wrong, with the control that sets it right under its words.
fn failure_card_with(text: String, action: Option<Stateful<Div>>, p: Palette) -> Div {
    div()
        .w_full()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(style::RADIUS_M))
        .bg(rgb(style::mix(p.canvas, p.danger(), 0.1)))
        .border_1()
        .border_color(rgb(style::mix(p.canvas, p.danger(), 0.4)))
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
                        .child(text),
                )
                .when_some(action, |d, action| d.child(action)),
        )
}

/// A table's rows as cells, and whether the first is its head. The row of
/// dashes under a head is left out.
pub(crate) fn table_cells(rows: &[String]) -> (bool, Vec<Vec<String>>) {
    let is_rule = |row: &str| {
        let row = row.trim();
        row.contains('-') && row.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
    };
    let headed = rows.get(1).is_some_and(|row| is_rule(row));
    let cells = rows
        .iter()
        .enumerate()
        .filter(|(at, _)| !(headed && *at == 1))
        .map(|(_, row)| {
            let row = row.trim();
            let row = row.strip_prefix('|').unwrap_or(row);
            // The pipe that ends the row, unless it is an escaped one of
            // the last cell's.
            let row = match row.strip_suffix('|') {
                Some(rest) if !rest.ends_with('\\') => rest,
                _ => row,
            };
            split_cells(row)
        })
        .collect();
    (headed, cells)
}

/// A table row's cells. A pipe after a backslash is part of its cell, and
/// stays escaped for the line's own reading to undo.
fn split_cells(row: &str) -> Vec<String> {
    let mut cells = vec![String::new()];
    let mut escaped = false;
    for c in row.chars() {
        if c == '|' && !escaped {
            cells.push(String::new());
        } else if let Some(cell) = cells.last_mut() {
            cell.push(c);
        }
        escaped = c == '\\' && !escaped;
    }
    cells.into_iter().map(|cell| cell.trim().to_string()).collect()
}

/// What a block of code needs of the drawer to draw its controls: who to
/// tell of a click, and how the person left each block.
pub(crate) struct CodeView<'a> {
    view: WeakEntity<AgentSurface>,
    unwrapped: &'a std::collections::HashSet<String>,
    copied: Option<&'a str>,
    frame: &'a std::rc::Rc<std::cell::RefCell<ControlFrame>>,
}

/// The colour of a kind of code, from the desktop theme's terminal colours.
fn code_colour(kind: code::Kind, p: Palette) -> u32 {
    match kind {
        code::Kind::Plain => p.text,
        code::Kind::Comment => p.muted,
        code::Kind::String => p.terminal(2),
        code::Kind::Constant => p.terminal(1),
        code::Kind::Keyword => p.terminal(5),
        code::Kind::Function => p.terminal(4),
        code::Kind::Type => p.terminal(6),
        code::Kind::Variable => p.terminal(3),
    }
}

/// A block of code: its language, a control that wraps its lines or lets
/// them run, a control that copies it as written, and the code in its
/// language's colours.
fn code_block(id: String, language: Option<&str>, text: String, p: Palette, view: &CodeView) -> Div {
    let wraps = !view.unwrapped.contains(&id);
    let copied = view.copied == Some(id.as_str());
    let mono = font("IBM Plex Mono");
    let mut lines = div().flex().flex_col().when(!wraps, |d| d.whitespace_nowrap());
    let coloured = code::lines(language, &text);
    if coloured.is_empty() {
        lines = lines.child(" ");
    }
    for parts in coloured.iter() {
        let shown: String = parts.iter().map(|(part, _)| part.as_str()).collect();
        lines = lines.child(if shown.is_empty() {
            div().child(" ").into_any_element()
        } else {
            let runs = parts
                .iter()
                .map(|(part, kind)| TextRun {
                    len: part.len(),
                    font: mono.clone(),
                    color: rgb(code_colour(*kind, p)).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                })
                .collect();
            StyledText::new(shown).with_runs(runs).into_any_element()
        });
    }
    let wrap = {
        let (surface, block) = (view.view.clone(), id.clone());
        style::icon_button(
            SharedString::from(format!("wrap-{id}")),
            "wrap",
            if wraps { "Let long lines run" } else { "Wrap long lines" },
            true,
            p,
        )
        .when(wraps, |b| b.bg(rgb(style::mix(style::block_fill(p), p.text, 0.1))))
        .child(tracked(view.frame, format!("wrap:{id}"), true))
        .on_click(move |_, _, cx| {
            let _ = surface.update(cx, |this, cx| this.toggle_code_wrap(block.clone(), cx));
        })
    };
    let copy = {
        let (surface, block, code) = (view.view.clone(), id.clone(), text.clone());
        style::icon_button(
            SharedString::from(format!("copy-{id}")),
            if copied { "check" } else { "copy" },
            if copied { "Copied" } else { "Copy" },
            true,
            p,
        )
        .child(tracked(view.frame, format!("copy:{id}"), true))
        .on_click(move |_, _, cx| {
            let _ = surface.update(cx, |this, cx| this.copy_code(block.clone(), code.clone(), cx));
        })
    };
    div()
        .w_full()
        .rounded(px(style::RADIUS_M))
        .bg(rgb(style::block_fill(p)))
        .border_1()
        .border_color(rgb(style::hairline(p)))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .h(px(32.))
                .pl(px(12.))
                .pr(px(2.))
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family("IBM Plex Mono")
                        .text_size(px(style::META))
                        .text_color(rgb(p.muted))
                        .text_ellipsis()
                        .child(code::language_label(language).unwrap_or_default()),
                )
                .child(wrap)
                .child(copy),
        )
        .child(
            div()
                .id(SharedString::from(format!("code-{id}")))
                .w_full()
                .px(px(12.))
                .pb(px(10.))
                .when(!wraps, |d| d.overflow_x_scroll())
                .font_family("IBM Plex Mono")
                .text_size(px(style::SMALL))
                .line_height(px(19.))
                .text_color(rgb(p.text))
                .child(lines),
        )
}

/// An answer's blocks with its paragraphs at the body's size.
fn answer_blocks(prefix: &str, text: &str, p: Palette, code: &CodeView) -> Div {
    answer_blocks_at(prefix, text, p, style::BODY, style::BODY_LINE, code)
}

/// What the Agent said between its acts, on the way to its answer: smaller
/// and quieter than the answer, so the two read apart.
fn said_blocks(prefix: &str, text: &str, p: Palette, code: &CodeView) -> Div {
    let mut quiet = p;
    quiet.text = p.muted;
    answer_blocks_at(prefix, text, quiet, style::SMALL, SAID_LINE, code).py(px(2.))
}

/// The line height of what the Agent said between its acts.
const SAID_LINE: f32 = 18.;

/// An answer's blocks with its paragraphs at a size and line height.
fn answer_blocks_at(prefix: &str, text: &str, p: Palette, size: f32, line: f32, code: &CodeView) -> Div {
    let mut out = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .text_size(px(size))
        .line_height(px(line))
        .text_color(rgb(p.text));
    for (block_ix, block) in markdown::blocks(text).into_iter().enumerate() {
        let id = format!("{prefix}-{block_ix}");
        out = out.child(match block {
            markdown::Block::Paragraph(line) => div().w_full().child(styled(id, &line, p, FontWeight::NORMAL)),
            markdown::Block::Heading { level, line } => {
                let size = match level {
                    1 => style::HEADING,
                    2 => style::TITLE,
                    _ => style::BODY,
                };
                div()
                    .w_full()
                    .pt(px(6.))
                    .text_size(px(size))
                    .line_height(px((size * 1.35).round()))
                    .child(styled(id, &line, p, FontWeight::SEMIBOLD))
            }
            markdown::Block::Code { language, text } => code_block(id, language.as_deref(), text, p, code),
            markdown::Block::List(items) => {
                let mut list = div().w_full().flex().flex_col().gap(px(4.));
                for (item_ix, item) in items.into_iter().enumerate() {
                    let item_id = format!("{id}-{item_ix}");
                    list = list.child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .pl(px(4. + item.depth as f32 * 16.))
                            .child(
                                div()
                                    .flex_none()
                                    .min_w(px(14.))
                                    .text_color(rgb(p.muted))
                                    .child(item.marker),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(styled(item_id, &item.line, p, FontWeight::NORMAL)),
                            ),
                    );
                }
                list
            }
            markdown::Block::Quote(line) => div()
                .w_full()
                .pl(px(12.))
                .border_l_2()
                .border_color(rgb(p.line))
                .text_color(rgb(p.muted))
                .child(styled(id, &line, p, FontWeight::NORMAL)),
            markdown::Block::Table(rows) => {
                let (headed, rows) = table_cells(&rows);
                let rule = style::hairline(p);
                let mut table = div()
                    .w_full()
                    .rounded(px(style::RADIUS_M))
                    .border_1()
                    .border_color(rgb(rule))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .text_size(px(style::UI))
                    .line_height(px(20.));
                for (row_ix, cells) in rows.into_iter().enumerate() {
                    let head = headed && row_ix == 0;
                    let mut row = div()
                        .w_full()
                        .flex()
                        .when(row_ix > 0, |r| r.border_t_1().border_color(rgb(rule)))
                        .when(head, |r| r.bg(rgb(style::block_fill(p))));
                    for (cell_ix, cell) in cells.into_iter().enumerate() {
                        let weight = if head { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
                        row = row.child(div().flex_1().min_w_0().px(px(12.)).py(px(6.)).child(styled(
                            format!("{id}-{row_ix}-{cell_ix}"),
                            &markdown::line(&cell),
                            p,
                            weight,
                        )));
                    }
                    table = table.child(row);
                }
                table
            }
            markdown::Block::Rule => div().w_full().h(px(1.)).bg(rgb(style::hairline(p))),
        });
    }
    out
}

/// What the drawer shows in its main part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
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
fn bar_offers_new_thread(view: View, layout: Layout) -> bool {
    matches!(view, View::List | View::Thread) && layout != Layout::Split
}

impl AgentSurface {
    /// Where the person types to narrow the list of threads.
    fn filter_field(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> Div {
        let focused = self.filter_input.focus_handle(cx).is_focused(window);
        div()
            .relative()
            .w_full()
            .h(px(30.))
            .pl(px(8.))
            .pr(px(4.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(field_fill(p)))
            .border_1()
            .border_color(rgb(if focused { p.focus } else { style::hairline(p) }))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(div().flex_none().child(icon("search", p.muted, 14.)))
            .child(div().flex_1().min_w_0().child(self.filter_input.clone()))
            .child(tracked(&self.frame, "filter".into(), false))
    }

    /// The control that starts a thread: in the header, and at the head of
    /// the list where it is beside a thread.
    fn new_thread_button(&self, enabled: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        style::icon_button("new-agent-thread", "new-thread", "New thread (Ctrl+N)", enabled, p)
            .child(tracked(&self.frame, "new-thread".into(), false))
            .on_click(cx.listener(move |this, _, w, cx| {
                if enabled {
                    this.action(ThreadAction::New, w, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if enabled {
                    this.action(ThreadAction::New, w, cx);
                }
            }))
    }

    /// The mark and a name, at the start of a bar.
    fn brand(&self, name: &'static str, state: &agent::AgentState, mark: ImageSource, p: Palette) -> Div {
        // The threads that wait for the person, as the list has them.
        let waiting = state.threads.iter().filter(|t| t.waiting && !t.archived).count();
        let trouble = if !state.configured || !state.connected {
            Some("Not reachable")
        } else if state.no_harness {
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
            .child(img(mark).flex_none().size(px(16.)).object_fit(ObjectFit::Contain))
            .child(
                div()
                    .flex_none()
                    .text_size(px(style::BODY))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .when(name == "Threads" && waiting > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(style::mix(p.canvas, p.warning(), 0.16)))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.warning()))
                        .child(format!("{waiting} waiting")),
                )
            })
            .when_some(trouble, |d, trouble| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(style::RADIUS_S))
                        .bg(rgb(style::hover_fill(p)))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(trouble),
                )
            })
    }

    /// The bar over the drawer's main part: where the person is, and the
    /// controls of the surface itself.
    #[allow(clippy::too_many_arguments)]
    fn header(
        &self,
        controller: &AgentRenderSnapshot,
        layout: Layout,
        view: View,
        mark: ImageSource,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let free = state.connected && !state.loading && !state.sending;
        let split = layout == Layout::Split;
        let titled = matches!(view, View::Thread | View::Form);
        // Beside the list, the title starts at the thread column's edge.
        let main_width = f32::from(window.viewport_size().width) - style::SIDEBAR_WIDTH;
        let title_inset = ((main_width - style::COLUMN_MAX) / 2.).max(0.) + style::GUTTER;
        let mut bar = div()
            .flex_none()
            .h(px(AGENT_HEADER_HEIGHT))
            .pl(px(if split {
                title_inset
            } else if titled {
                8.
            } else {
                style::GUTTER
            }))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(rgb(style::hairline(p)));
        if titled {
            if !split {
                let fill = style::hover_fill(p);
                bar = bar.child(
                    div()
                        .id("agent-thread-list")
                        .relative()
                        .flex_none()
                        .h(px(style::CONTROL))
                        .pl(px(2.))
                        .pr(px(8.))
                        .mr(px(4.))
                        .rounded(px(style::RADIUS_S))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .cursor_pointer()
                        .text_size(px(style::UI))
                        .text_color(rgb(p.muted))
                        .hover(move |s| s.bg(rgb(fill)).text_color(rgb(p.text)))
                        .child(icon("chevron-left", p.muted, 16.))
                        .child(if view == View::Form { "Back" } else { "Threads" })
                        .child(tracked(
                            &self.frame,
                            if view == View::Form {
                                "back".into()
                            } else {
                                "threads".into()
                            },
                            false,
                        ))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            let back = if view != View::Form {
                                ThreadAction::List
                            } else if this.model.read(cx).agent.confirm_delete() {
                                ThreadAction::CancelDelete
                            } else {
                                ThreadAction::CancelMakeProject
                            };
                            this.action(back, w, cx)
                        })),
                );
            }
            // A thread that is not a project works in the person's home,
            // which is no folder worth a line under its title.
            // The delete question may be about another thread than the one
            // in front: the bar then names that one.
            let asked = controller
                .delete_target
                .as_deref()
                .filter(|_| controller.confirm_delete)
                .and_then(|id| state.threads.iter().find(|t| t.thread == id));
            let (title, cwd) = match asked {
                Some(thread) => (rows::row_title_or_untitled(&thread.title), Some(thread.cwd.as_str())),
                None => (
                    state.title.clone().unwrap_or_else(|| "New thread".into()),
                    state.cwd.as_deref(),
                ),
            };
            let folder = cwd
                .filter(|cwd| !cwd.is_empty())
                .map(|cwd| display_folder_path(cwd, controller.project.browse_home.as_deref()))
                .filter(|folder| folder != "~");
            bar = bar.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .text_size(px(style::UI))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_ellipsis()
                            .child(title),
                    )
                    .when_some(folder, |d, folder| {
                        d.child(
                            div()
                                .w_full()
                                .font_family("IBM Plex Mono")
                                .text_size(px(style::META))
                                .text_color(rgb(p.muted))
                                .text_ellipsis()
                                .child(folder),
                        )
                    }),
            );
        } else if split {
            bar = bar.child(div().flex_1());
        } else {
            let name = if view == View::List { "Threads" } else { "Agent" };
            bar = bar.child(self.brand(name, state, mark, p));
        }
        if bar_offers_new_thread(view, layout) {
            bar = bar.child(self.new_thread_button(free, p, cx));
        }
        // A thread with a window has an Agent's workspace the person can go
        // to and watch.
        let workspace_thread = state
            .thread
            .clone()
            .filter(|_| view == View::Thread)
            .filter(|thread| crate::agent_workspaces::thread_has_windows(&self.model.read(cx).snapshot, thread));
        if let Some(thread) = workspace_thread {
            bar = bar.child(
                style::icon_button("agent-workspace", "display", "Go to the Agent's workspace", true, p)
                    .child(tracked(&self.frame, "agent-workspace".into(), false))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        log::info!("SHELL agent workspace show thread={thread}");
                        this.model.read(cx).compositor.show_agent_workspace(thread.clone());
                    })),
            );
        }
        if view == View::Thread && state.thread.is_some() {
            bar = bar.child(self.root_allowance_control(state, p, cx));
        }
        if view == View::Thread && state.thread.is_some() {
            let can_project = state.connected && !state.mode_locked();
            bar = bar.child(
                style::icon_button(
                    "agent-make-project",
                    "folder-plus",
                    "Make this a project",
                    can_project,
                    p,
                )
                .child(tracked(&self.frame, "make-project".into(), false))
                .on_click(cx.listener(move |this, _, w, cx| {
                    if can_project {
                        this.action(ThreadAction::AskMakeProject, w, cx);
                    }
                })),
            );
        }
        let popped = self.popped;
        // YOLO mode is for the whole machine: it sits apart from the thread's
        // controls, beside the surface's own.
        bar = bar
            .child(
                div()
                    .flex_none()
                    .mx(px(4.))
                    .w(px(1.))
                    .h(px(16.))
                    .bg(rgb(style::hairline(p))),
            )
            .child(self.yolo_switch(state, p, cx));
        bar.child(
            style::icon_button(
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
            .child(tracked(
                &self.frame,
                if popped { "dock".into() } else { "pop-out".into() },
                false,
            ))
            .on_click(cx.listener(move |this, _, w, cx| this.move_to(!popped, w, cx))),
        )
        .child(
            style::icon_button("close-agent-surface", "close", "Put away (Super+Space)", true, p)
                .child(tracked(&self.frame, "close".into(), false))
                .on_click(cx.listener(|this, _, w, cx| this.put_away(w, cx))),
        )
    }

    /// YOLO mode's switch, in the header of every view (ADR 0054). Off, a
    /// press asks Fulcrum for its ask; on, a press turns it off at once.
    fn yolo_switch(&self, state: &agent::AgentState, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = state.yolo_mode;
        let amber = yolo_amber(p);
        let fill = style::hover_fill(p);
        let (track, thumb) = if on {
            (amber, p.canvas)
        } else {
            (style::mix(p.canvas, p.muted, 0.35), p.canvas)
        };
        div()
            .id("agent-yolo-switch")
            .relative()
            .flex_none()
            .h(px(style::CONTROL))
            .px(px(6.))
            .rounded(px(style::RADIUS_S))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(fill)))
            .child(
                div()
                    .text_size(px(style::META))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if on { amber } else { p.muted }))
                    .child("YOLO"),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(28.))
                    .h(px(16.))
                    .px(px(2.))
                    .rounded_full()
                    .bg(rgb(track))
                    .flex()
                    .items_center()
                    .when(on, |d| d.justify_end())
                    .child(div().size(px(12.)).rounded_full().bg(rgb(thumb))),
            )
            .child(tracked(&self.frame, "yolo".into(), false))
            .tooltip(move |_, cx| {
                cx.new(|_| style::Tip {
                    label: if on {
                        "YOLO mode is on. Click to turn it off.".into()
                    } else {
                        "YOLO mode: nothing asks. Turning it on asks for your yes.".into()
                    },
                    palette: p,
                })
                .into()
            })
            .on_click(cx.listener(move |this, _, w, cx| {
                this.dispatch_intent(AgentIntent::SwitchYoloMode(!on), w, cx);
            }))
    }

    /// While YOLO mode is on: an amber strip under the header, in every view,
    /// that says so and turns it off.
    fn yolo_strip(&self, state: &agent::AgentState, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !state.yolo_mode {
            return None;
        }
        let amber = yolo_amber(p);
        let ground = style::mix(p.canvas, amber, 0.14);
        let hover = style::mix(p.canvas, amber, 0.28);
        Some(
            div()
                .flex_none()
                .px(px(style::GUTTER))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(8.))
                .bg(rgb(ground))
                .border_b_1()
                .border_color(rgb(amber))
                .child(icon("alert", amber, 14.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(style::SMALL))
                        .text_color(rgb(p.text))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("YOLO mode is on: nothing asks, on the whole machine."),
                        ),
                )
                .child(
                    div()
                        .id("agent-yolo-off")
                        .relative()
                        .flex_none()
                        .h(px(24.))
                        .px(px(10.))
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(rgb(amber))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(hover)))
                        .text_size(px(style::SMALL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text))
                        .child("Turn off")
                        .child(tracked(&self.frame, "yolo-off".into(), false))
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.dispatch_intent(AgentIntent::SwitchYoloMode(false), w, cx);
                        })),
                ),
        )
    }

    /// The thread's root allowance, in its header (ADR 0054). Off, a shield
    /// that asks Fulcrum for its ask; on, an amber `Root ✕` that turns it off
    /// at once.
    fn root_allowance_control(&self, state: &agent::AgentState, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        // The thread's ID, as Fulcrum's ask names it.
        let thread = state.thread.clone().unwrap_or_default();
        if state.thread_has_root_allowance() {
            let amber = yolo_amber(p);
            let ground = style::mix(p.canvas, amber, 0.16);
            let hover = style::mix(p.canvas, amber, 0.30);
            return div()
                .id("agent-root-allowance")
                .relative()
                .flex_none()
                .h(px(24.))
                .pl(px(8.))
                .pr(px(6.))
                .mr(px(2.))
                .rounded(px(style::RADIUS_S))
                .bg(rgb(ground))
                .border_1()
                .border_color(rgb(amber))
                .flex()
                .items_center()
                .gap(px(4.))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(hover)))
                .text_size(px(style::META))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(p.text))
                .child("Root")
                .child(icon("close", p.text, 12.))
                .child(tracked(&self.frame, "root-allowance".into(), false))
                .tooltip(move |_, cx| {
                    cx.new(|_| style::Tip {
                        label: format!("Thread {thread} acts as root. Click to end it.").into(),
                        palette: p,
                    })
                    .into()
                })
                .on_click(cx.listener(|this, _, w, cx| {
                    this.dispatch_intent(AgentIntent::SwitchRootAllowance(false), w, cx);
                }));
        }
        let can = state.connected;
        style::icon_button(
            "agent-root-allowance",
            "shield-root",
            format!("Let thread {thread} act as root with no ask"),
            can,
            p,
        )
        .child(tracked(&self.frame, "root-allowance".into(), false))
        .on_click(cx.listener(move |this, _, w, cx| {
            if can {
                this.dispatch_intent(AgentIntent::SwitchRootAllowance(true), w, cx);
            }
        }))
    }

    /// The list of threads beside the thread, when the drawer is wide.
    fn sidebar(
        &self,
        controller: &AgentRenderSnapshot,
        mark: ImageSource,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let free = state.connected && !state.loading && !state.sending && !state.needs_first_run_card();
        let fill = if p.is_dark() {
            style::mix(p.canvas, p.surface, 0.3)
        } else {
            style::mix(p.canvas, p.surface, 0.6)
        };
        let mut list = div()
            .id("agent-sidebar")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(6.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(24.));
        list = list.child(self.thread_rows(controller, false, p, cx));
        div()
            .flex_none()
            .w(px(style::SIDEBAR_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(fill))
            .border_r_1()
            .border_color(rgb(style::hairline(p)))
            .child(
                div()
                    .flex_none()
                    .h(px(AGENT_HEADER_HEIGHT))
                    .pl(px(style::GUTTER))
                    .pr(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .border_b_1()
                    .border_color(rgb(style::hairline(p)))
                    .child(self.brand("Threads", state, mark, p))
                    .child(self.new_thread_button(free, p, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(12.))
                    .pt(px(12.))
                    .child(self.filter_field(p, window, cx)),
            )
            .child(list)
            .child(self.thread_list_footer("sidebar-settings", p, cx))
    }

    /// Quiet footer at the foot of the thread list with a gear at its left to
    /// open Lever Settings.
    fn thread_list_footer(&self, id: &'static str, p: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .flex_none()
            .w_full()
            .h(px(40.))
            .px(px(8.))
            .border_t_1()
            .border_color(rgb(style::hairline(p)))
            .flex()
            .items_center()
            .child(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label("Lever Settings")
                    .relative()
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .text_size(px(style::UI))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)))
                    .child(icon("gear", p.muted, 14.))
                    .child("Lever Settings")
                    .child(tracked(&self.frame, id.to_string(), false))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.action(ThreadAction::OpenSettings { page: None }, w, cx);
                    })),
            )
    }

    /// The popup that makes the thread a project: the ways to do it, then
    /// the one taken. A new project is named and goes in ~/Projects; a local
    /// folder is looked for and used as it is.
    fn project_popup(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let proj = &controller.project;
        let home = proj.browse_home.as_deref();
        let step = self.project_step;
        let query = self.project_search.read(cx).text().trim().to_lowercase();
        let rule = style::hairline(p);
        let busy = state.loading;
        let label = |text: &'static str| {
            div()
                .text_size(px(style::SMALL))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.muted))
                .child(text)
        };
        // A field of the popup, with an edge that shows it has the keyboard.
        let field = |input: Entity<crowbar_ui::TextInput>, control: &'static str, glyph: Option<&'static str>| {
            let focused = input.focus_handle(cx).is_focused(window);
            div()
                .relative()
                .w_full()
                .h(px(34.))
                .pl(px(8.))
                .pr(px(4.))
                .rounded(px(style::RADIUS_M))
                .bg(rgb(field_fill(p)))
                .border_1()
                .border_color(rgb(if focused { p.focus } else { p.line }))
                .flex()
                .items_center()
                .gap(px(6.))
                .when_some(glyph, |d, glyph| {
                    d.child(div().flex_none().child(icon(glyph, p.muted, 14.)))
                })
                .child(div().flex_1().min_w_0().child(input))
                .child(tracked(&self.frame, control.into(), false))
        };
        let title = match step {
            ProjectStep::Sources => "Make this thread a project",
            ProjectStep::Name => "New project",
            ProjectStep::Folder => "Local folder",
        };
        let mut bar = div()
            .w_full()
            .h(px(44.))
            .pl(px(if step == ProjectStep::Sources { 14. } else { 6. }))
            .pr(px(6.))
            .flex()
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(rgb(rule));
        if step != ProjectStep::Sources {
            bar = bar.child(
                style::icon_button("agent-project-back", "chevron-left", "Back (Esc)", true, p)
                    .child(tracked(&self.frame, "project-back".into(), false))
                    .on_click(cx.listener(|this, _, w, cx| this.project_back(w, cx))),
            );
        }
        bar = bar
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(style::BODY))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .text_ellipsis()
                    .child(title),
            )
            .child(
                style::icon_button("agent-project-close", "close", "Close", true, p)
                    .child(tracked(&self.frame, "project-close".into(), false))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.action(ThreadAction::CancelMakeProject, w, cx);
                    })),
            );
        let mut card = div()
            .id("agent-project")
            .w(px((column - 2. * style::GUTTER).min(520.)))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_md()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, w, cx| {
                this.action(ThreadAction::CancelMakeProject, w, cx);
            }))
            .child(bar);

        match step {
            ProjectStep::Sources => {
                let sources = project_sources("");
                let on = self.project_row.min(sources.len().saturating_sub(1));
                let mut rows = div().w_full().p(px(6.)).flex().flex_col().gap(px(2.));
                for (at, (key, glyph, name, says)) in sources.into_iter().enumerate() {
                    rows = rows.child(
                        div()
                            .id(SharedString::from(format!("project-source-{key}")))
                            .relative()
                            .w_full()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(style::RADIUS_M))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .cursor_pointer()
                            .when(at == on, |r| {
                                r.bg(rgb(p.surface)).child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(10.))
                                        .bottom(px(10.))
                                        .w(px(2.))
                                        .rounded_full()
                                        .bg(rgb(p.focus)),
                                )
                            })
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .child(div().flex_none().child(icon(glyph, p.text, 18.)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(style::BODY))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(p.text))
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(style::SMALL))
                                            .text_color(rgb(p.muted))
                                            .text_ellipsis()
                                            .child(says),
                                    ),
                            )
                            .child(div().flex_none().child(icon("chevron-right", p.muted, 14.)))
                            .child(tracked(&self.frame, format!("project-source:{key}"), false))
                            .on_click(cx.listener(move |this, _, w, cx| this.project_pick(key, w, cx))),
                    );
                }
                card = card.child(rows);
            }
            ProjectStep::Name => {
                let name = proj.name.trim();
                let checked = validate_project_form(&proj.name, &proj.folder, proj.place.as_deref());
                let can_confirm = state.connected && !busy && !state.mode_locked() && checked.is_ok();
                let says = match (&checked, name.is_empty()) {
                    (_, true) => "The project's folder is made in ~/Projects.".to_string(),
                    (Ok(_), _) => "Will be made at".to_string(),
                    (Err(why), _) => why.clone(),
                };
                card = card.child(
                    div()
                        .w_full()
                        .p(px(12.))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(8.))
                        .child(label("Name"))
                        .child(field(self.project_name_input.clone(), "project-name", None))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(style::UI))
                                .line_height(px(20.))
                                .text_color(rgb(if checked.is_err() && !name.is_empty() {
                                    p.danger()
                                } else {
                                    p.muted
                                }))
                                .child(says)
                                .when(checked.is_ok() && !name.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .font_family("IBM Plex Mono")
                                            .text_size(px(style::SMALL))
                                            .text_color(rgb(p.text))
                                            .child(join_project_place("~/Projects", name)),
                                    )
                                }),
                        )
                        .child(div().pt(px(2.)).child(self.button_styled(
                            "confirm-make-project-btn",
                            if busy { "Making project…" } else { "Make project" },
                            ThreadAction::ConfirmMakeProject,
                            can_confirm,
                            true,
                            p,
                            cx,
                        ))),
                );
            }
            ProjectStep::Folder => {
                let shown_dir = proj.browse_dir.as_deref().map(|dir| display_folder_path(dir, home));
                card = card.child(div().w_full().px(px(12.)).pt(px(12.)).child(field(
                    self.project_search.clone(),
                    "project-search",
                    Some("search"),
                )));
                if let Some(dir) = proj.browse_dir.clone() {
                    let listed = folder_rows(proj, &query);
                    let on = self.project_row.min(listed.len().saturating_sub(1));
                    let mut rows = div()
                        .id("agent-project-folders")
                        .w_full()
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .track_scroll(&self.project_scroll)
                        .px(px(6.))
                        .flex()
                        .flex_col()
                        .gap(px(2.));
                    for (at, (name, up, path)) in listed.iter().enumerate() {
                        rows = rows.child(self.folder_row(
                            SharedString::from(format!("project-dir-{at}")),
                            name.clone(),
                            up.then_some("up one folder"),
                            ThreadAction::BrowseProjectDir(path.clone()),
                            at == on,
                            p,
                            cx,
                        ));
                    }
                    if listed.is_empty() {
                        rows = rows.child(
                            div()
                                .px(px(8.))
                                .py(px(4.))
                                .text_size(px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(if query.is_empty() {
                                    "No folders in here."
                                } else {
                                    "No folder here has that in its name."
                                }),
                        );
                    }
                    let can_use = state.connected && !busy && !state.mode_locked();
                    card = card
                        .child(
                            div()
                                .px(px(14.))
                                .pt(px(10.))
                                .pb(px(4.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(label("Folders in"))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family("IBM Plex Mono")
                                        .text_size(px(style::SMALL))
                                        .text_color(rgb(p.text))
                                        .text_ellipsis()
                                        .child(shown_dir.clone().unwrap_or_default()),
                                ),
                        )
                        .child(rows)
                        .child(
                            div()
                                .w_full()
                                .px(px(12.))
                                .py(px(10.))
                                .mt(px(6.))
                                .border_t_1()
                                .border_color(rgb(rule))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .id("project-use-folder")
                                        .relative()
                                        .flex_none()
                                        .tab_index(0)
                                        .h(px(style::CONTROL))
                                        .px(px(12.))
                                        .rounded(px(style::RADIUS_S))
                                        .bg(rgb(p.accent))
                                        .border_1()
                                        .border_color(rgb(p.accent))
                                        .flex()
                                        .items_center()
                                        .text_size(px(style::UI))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(p.on_accent))
                                        .focus(move |s| s.border_color(rgb(p.text)))
                                        .when(can_use, |b| b.cursor_pointer().hover(|s| s.opacity(0.9)))
                                        .when(!can_use, |b| b.opacity(0.5))
                                        .child(if busy { "Making project…" } else { "Use this folder" })
                                        .child(tracked(&self.frame, "project-use-folder".into(), false))
                                        .on_click({
                                            let dir = dir.clone();
                                            cx.listener(move |this, _, w, cx| {
                                                if can_use {
                                                    this.project_use_folder(dir.clone(), w, cx);
                                                }
                                            })
                                        })
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            cx.stop_propagation();
                                            if can_use {
                                                this.project_use_folder(dir.clone(), w, cx);
                                            }
                                        })),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family("IBM Plex Mono")
                                        .text_size(px(style::SMALL))
                                        .text_color(rgb(p.muted))
                                        .text_ellipsis()
                                        .child(shown_dir.unwrap_or_default()),
                                ),
                        );
                } else {
                    card = card.child(
                        div()
                            .px(px(14.))
                            .py(px(12.))
                            .text_size(px(style::UI))
                            .text_color(rgb(p.muted))
                            .child(if proj.browse_loading {
                                "Reading folders…".to_string()
                            } else if busy {
                                format!("Making {} a project…", display_folder_path(&proj.folder, home))
                            } else {
                                display_folder_path(&proj.folder, home)
                            }),
                    );
                }
            }
        }
        if let Some(err) = proj.error.clone().or_else(|| state.error.clone()) {
            card = card.child(div().w_full().px(px(12.)).pb(px(12.)).child(failure_card(err, p)));
        }
        card = card.child(
            div()
                .w_full()
                .px(px(14.))
                .py(px(8.))
                .border_t_1()
                .border_color(rgb(rule))
                .font_family("IBM Plex Mono")
                .text_size(px(style::META))
                .text_color(rgb(p.muted))
                .child(match step {
                    ProjectStep::Sources => "↑↓ move   Enter pick   Esc close",
                    ProjectStep::Name => "Enter make project   Esc back",
                    ProjectStep::Folder => "↑↓ move   Enter open   Ctrl+Enter use   Esc back",
                }),
        );
        // A veil over the thread, which stays where it was underneath.
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .bg(if p.is_dark() {
                rgba((p.canvas << 8) | 0xcc)
            } else {
                rgba((p.text << 8) | 0x47)
            })
            .flex()
            .justify_center()
            .items_start()
            .pt(px(AGENT_HEADER_HEIGHT + 24.))
            .child(card)
    }

    /// What a block of code needs to draw its controls.
    fn code_view(&self, cx: &Context<Self>) -> CodeView<'_> {
        CodeView {
            view: cx.entity().downgrade(),
            unwrapped: &self.unwrapped_code,
            copied: self.copied_code.as_deref(),
            frame: &self.frame,
        }
    }

    /// One turn: what the person said, what the Agent did, and what it said.
    fn turn(
        &self,
        controller: &AgentRenderSnapshot,
        turn: &agent::Turn,
        compact: bool,
        now: i64,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let working = matches!(turn.state, agent::TurnState::Working);
        let mut turn_col = div().w_full().flex().flex_col().gap(px(12.));
        if turn.from_harness {
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .text_size(px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child("The Agent went on after a subagent reported"),
            );
        } else if turn.from_wait {
            // Lever wrote this message, for a wait the thread set: it is
            // not the person's, so it is not in a bubble of theirs.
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
        } else {
            turn_col = turn_col.child(message_bubble(turn.message.clone(), p));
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
                turn_status("Paused".into(), p.muted)
            } else if asks {
                turn_status("Waiting for you".into(), p.warning())
            } else {
                turn_status(
                    match &elapsed {
                        Some(elapsed) => format!("Working for {elapsed}"),
                        None => "Working…".to_string(),
                    },
                    p.focus,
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
                    .when_some(context_toggle, |row, ct| row.child(ct)),
            );
        } else if acts.is_some() || context_toggle.is_some() {
            let mut header = div()
                .w_full()
                .pb(px(8.))
                .border_b_1()
                .border_color(rgb(style::hairline(p)))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x(px(12.))
                .gap_y(px(4.));
            if let Some(acts) = &acts {
                let label = match (&turn.state, &elapsed) {
                    (agent::TurnState::Stopped, Some(elapsed)) => {
                        format!("Stopped after {elapsed}  ·  {acts}")
                    }
                    (_, Some(elapsed)) => format!("Worked for {elapsed}  ·  {acts}"),
                    (_, None) => acts.clone(),
                };
                header = header.child(div().flex_none().child(self.toggle(
                    label,
                    controller.opened_turns.contains(&turn.turn),
                    ThreadAction::Acts(turn.turn),
                    p.muted,
                    p,
                    cx,
                )));
            }
            if let Some(ct) = context_toggle {
                header = header.child(ct);
            }
            turn_col = turn_col.child(header);
        }
        if has_context_or_shares && context_open {
            let mut lines = div()
                .w_full()
                .pl(px(12.))
                .border_l_2()
                .border_color(rgb(style::hairline(p)))
                .flex()
                .flex_col();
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
        if !turn.acts.is_empty() && acts_open {
            let mut list = div()
                .w_full()
                .pl(px(12.))
                .border_l_2()
                .border_color(rgb(style::hairline(p)))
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
            for (part_ix, part) in work_shown(&parts.work, folded) {
                list = list.child(match part {
                    agent::WorkPart::Said(text) => {
                        said_blocks(&format!("said-{}-{part_ix}", turn.turn), text, p, &self.code_view(cx))
                    }
                    agent::WorkPart::Act(act) => self.act_row(controller, &turn.state, act, p, cx),
                    agent::WorkPart::Steered(steer) => message_bubble(steer.text.clone(), p),
                });
            }
            turn_col = turn_col.child(list);
        } else {
            // What the person said into the turn never folds away with
            // the acts around it.
            for part in &parts.work {
                if let agent::WorkPart::Steered(steer) = part {
                    turn_col = turn_col.child(message_bubble(steer.text.clone(), p));
                }
            }
        }
        let subagent_working = turn.subagents.iter().any(|s| s.state.is_working());
        if !working && subagent_working {
            turn_col = turn_col.child(if self.reachable {
                turn_status("Subagent working…".into(), p.focus)
            } else {
                turn_status("Paused".into(), p.muted)
            });
        }
        for sub in &turn.subagents {
            turn_col = turn_col.child(self.subagent_section(controller, turn, sub, p, cx));
        }
        // Waiting / sending requests and Share requests dock directly above the
        // composer; completed or withdrawn ones that have no act row to fold
        // into keep a compact historical card in the turn.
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
        for note in &turn.notes {
            turn_col = turn_col.child(
                div()
                    .w_full()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(style::RADIUS_M))
                    .border_1()
                    .border_color(rgb(style::hairline(p)))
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
                            .child(note.text.clone()),
                    ),
            );
        }
        for (part_ix, part) in parts.answer.into_iter().enumerate() {
            turn_col = turn_col.child(match part {
                agent::AnswerPart::Text(text) if part_ix == 0 => {
                    answer_blocks(&format!("md-{}", turn.turn), text, p, &self.code_view(cx))
                }
                agent::AnswerPart::Text(text) => {
                    answer_blocks(&format!("md-{}-{part_ix}", turn.turn), text, p, &self.code_view(cx))
                }
                agent::AnswerPart::Steered(steer) => message_bubble(steer.text.clone(), p),
            });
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
            let newest = controller.state.turns.last().is_some_and(|last| last.turn == turn.turn);
            let again = offers_send_again(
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
                    .relative()
                    .flex_none()
                    .tab_index(0)
                    .h(px(style::CONTROL))
                    .px(px(12.))
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(rgb(p.line))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(style::UI))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .focus(move |s| s.border_color(rgb(p.focus)))
                    .hover(move |s| s.border_color(rgb(p.text)))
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
            turn_col = turn_col.child(failure_card_with(err.clone(), action, p));
        }
        for queued in &turn.queued {
            let waits = queued.state == "queued";
            let mut note = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(style::SMALL))
                .text_color(rgb(p.muted))
                .child(if waits {
                    "Waiting for the turn to end"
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
                    .child(
                        div()
                            .w_full()
                            .opacity(0.75)
                            .child(message_bubble(queued.text.clone(), p)),
                    )
                    .child(note),
            );
        }
        turn_col
    }

    /// The thread's waits that outlast their turn, just above the message box:
    /// what each waits on, how it stands, and End (ADR 0052, ADR 0058).
    fn waits_strip(&self, controller: &AgentRenderSnapshot, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let state = &controller.state;
        let waits = state.waits_of(state.thread.as_deref()?);
        if waits.is_empty() {
            return None;
        }
        let enabled = state.connected;
        let today = chrono::Local::now().date_naive();
        // More than the strip shows at once: the heading says how many.
        let heading = match waits.len() {
            n if n > 3 => format!("Waiting for · {n}"),
            _ => "Waiting for".to_string(),
        };
        let rows = waits.into_iter().map(|wait| {
            let (line, tone) = wait_line(wait, today);
            let title = wait_title(wait, today);
            let color = match tone {
                WaitTone::Held => p.warning(),
                WaitTone::Came => p.focus,
                WaitTone::Quiet => p.muted,
            };
            div()
                .w_full()
                .px(px(12.))
                .py(px(6.))
                .flex()
                .items_center()
                .gap(px(10.))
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
                        .child(
                            div()
                                .text_size(px(style::UI))
                                .text_color(rgb(p.text))
                                .text_ellipsis()
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(style::SMALL))
                                .text_color(rgb(color))
                                .text_ellipsis()
                                .child(line),
                        ),
                )
                .child(self.button(
                    SharedString::from(format!("end-wait-{}", wait.wait)),
                    "End",
                    ThreadAction::EndWait(wait.wait.clone()),
                    enabled,
                    p,
                    cx,
                ))
        });
        Some(
            div()
                .w_full()
                .rounded(px(style::RADIUS_L))
                .bg(rgb(field_fill(p)))
                .border_1()
                .border_color(rgb(p.line))
                .py(px(4.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(px(12.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .text_size(px(style::META))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.muted))
                        .child(heading),
                )
                // Up to eight waits: past three, the rows scroll, so the
                // message box stays in reach in the smallest window.
                .child(
                    div()
                        .id("agent-waits-rows")
                        .w_full()
                        .max_h(px(WAITS_STRIP_MAX))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(rows),
                ),
        )
    }

    /// The message box, with the list above it and what the thread runs on
    /// under what is typed.
    fn composer_area(
        &self,
        controller: &AgentRenderSnapshot,
        column: f32,
        focused: bool,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &controller.state;
        let show_stop = state.can_stop();
        // Enter takes a row of an open list, so the send control is quiet then.
        let can_send = state.can_send() && !controller.draft.trim().is_empty() && controller.menu.is_none();
        let stop_control = show_stop.then(|| {
            div()
                .id("stop-agent-turn")
                .relative()
                .flex_none()
                .size(px(style::CONTROL))
                .rounded_full()
                .bg(rgb(p.elevated()))
                .border_1()
                .border_color(rgb(p.line))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.border_color(rgb(p.text)))
                .child(div().size(px(10.)).rounded(px(2.)).bg(rgb(p.text)))
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Stop", p)).into())
                .child(tracked(&self.frame, "stop".into(), false))
                .on_click(cx.listener(|this, _, w, cx| {
                    this.dispatch_intent(AgentIntent::StopTurn, w, cx);
                    w.focus(&this.input.focus_handle(cx), cx);
                }))
        });
        let send = if let Some(ref pq) = controller.pending_question {
            let compact = column < 520.;
            let primary_label = if pq.sending {
                "Submitting…"
            } else if !pq.is_last_question {
                if compact { "Next" } else { "Next question" }
            } else if compact {
                "Submit"
            } else if pq.question_count > 1 {
                "Submit answers"
            } else {
                "Submit answer"
            };
            let ready = self.reachable
                && !pq.sending
                && if pq.is_last_question {
                    pq.is_complete
                } else {
                    pq.can_advance
                };
            let req_prev = pq.request_id.clone();
            let req_next = pq.request_id.clone();
            let mut actions = div().flex_none().flex().items_center().gap(px(6.));
            if pq.question_index > 0 {
                actions = actions.child(
                    div()
                        .id("pending-question-previous")
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(style::RADIUS_S))
                        .border_1()
                        .border_color(rgb(p.line))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(style::SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.text))
                        .when(!pq.sending && self.reachable, |b| b.cursor_pointer())
                        .when(pq.sending || !self.reachable, |b| b.opacity(0.45))
                        .child("Previous")
                        .when(!pq.sending && self.reachable, |b| {
                            b.on_click(cx.listener(move |this, _, w, cx| {
                                this.question_advance_task = None;
                                this.dispatch_intent(
                                    AgentIntent::QuestionPrevious {
                                        request: req_prev.clone(),
                                    },
                                    w,
                                    cx,
                                );
                                w.focus(&this.input.focus_handle(cx), cx);
                            }))
                        }),
                );
            }
            actions = actions.child(
                div()
                    .id("pending-question-advance")
                    .h(px(28.))
                    .px(px(12.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(ready, |b| {
                        b.cursor_pointer().bg(rgb(p.accent)).text_color(rgb(p.on_accent))
                    })
                    .when(!ready, |b| {
                        b.opacity(0.45)
                            .bg(rgb(style::mix(field_fill(p), p.line, 0.5)))
                            .text_color(rgb(p.muted))
                    })
                    .child(primary_label)
                    .when(ready, |b| {
                        b.on_click(cx.listener(move |this, _, w, cx| {
                            this.question_advance_task = None;
                            this.dispatch_intent(
                                AgentIntent::QuestionAdvance {
                                    request: req_next.clone(),
                                },
                                w,
                                cx,
                            );
                            w.focus(&this.input.focus_handle(cx), cx);
                        }))
                    }),
            );
            if let Some(stop_btn) = stop_control {
                actions = actions.child(stop_btn);
            }
            actions.into_any_element()
        } else if let Some(stop_btn) = stop_control {
            stop_btn.into_any_element()
        } else {
            div()
                .id("send-agent-message")
                .relative()
                .flex_none()
                .size(px(style::CONTROL))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .when(can_send, |btn| {
                    btn.bg(rgb(p.accent))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .child(icon("arrow-up", p.on_accent, 16.))
                })
                .when(!can_send, |btn| {
                    btn.bg(rgb(style::mix(field_fill(p), p.line, 0.5)))
                        .child(div().opacity(0.45).child(icon("arrow-up", p.muted, 16.)))
                })
                .child(tracked(&self.frame, "send".into(), false))
                .on_click(cx.listener(|this, _, w, cx| {
                    this.dispatch_intent(AgentIntent::Enter, w, cx);
                    w.focus(&this.input.focus_handle(cx), cx);
                }))
                .into_any_element()
        };
        div().flex_none().w_full().pt(px(4.)).pb(px(12.)).child(
            div()
                .w(px(column - 2. * style::GUTTER))
                .mx_auto()
                .flex()
                .flex_col()
                .gap(px(8.))
                .when(!self.reachable, |d| d.opacity(0.6))
                // The picker the person just opened shows over a list a
                // slash in the message box would bring up: the keys are in
                // the picker's search, so the picker must be what shows.
                .when_some(
                    shown_list(
                        self.picker_open || controller.share_menu.is_some(),
                        controller.menu.as_ref(),
                    ),
                    |d, menu| d.child(self.list_panel(controller, menu, p, cx)),
                )
                .when(self.picker_open, |d| {
                    d.child(self.picker_panel(controller, column, p, window, cx))
                })
                .when(
                    controller.share_menu == Some(ShareMenuKind::Clipboard) && !self.picker_open,
                    |d| d.child(self.share_menu_panel(controller, p, cx)),
                )
                .when(
                    controller.share_menu == Some(ShareMenuKind::Visual) && !self.picker_open,
                    |d| d.child(self.visual_share_menu_panel(controller, false, p, cx)),
                )
                .when(
                    controller.share_menu == Some(ShareMenuKind::Use) && !self.picker_open,
                    |d| d.child(self.visual_share_menu_panel(controller, true, p, cx)),
                )
                .when_some(self.waits_strip(controller, p, cx), |d, strip| d.child(strip))
                .when_some(
                    controller
                        .pending_ask
                        .as_ref()
                        .filter(|_| docked_ask_visible(self.picker_open, controller.share_menu.is_some())),
                    |d, ask| d.child(self.pending_ask_panel(controller, ask, p, cx)),
                )
                .child(
                    div()
                        .w_full()
                        .rounded(px(style::RADIUS_L))
                        .bg(rgb(field_fill(p)))
                        .border_1()
                        .border_color(rgb(
                            if focused
                                && self.reachable
                                && !state.waiting()
                                && !self.picker_open
                                && controller.share_menu.is_none()
                            {
                                style::mix(p.line, p.text, if p.is_dark() { 0.24 } else { 0.22 })
                            } else {
                                p.line
                            },
                        ))
                        .flex()
                        .flex_col()
                        .when_some(self.active_shares_strip(controller, p, cx), |box_div, strip| {
                            box_div.child(strip)
                        })
                        .child(
                            div()
                                .w_full()
                                .px(px(12.))
                                .pt(px(10.))
                                .pb(px(6.))
                                .min_h(px(40.))
                                .child(self.input.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .pl(px(12.))
                                .pr(px(8.))
                                .pb(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(self.settings(state, column < 520., p, cx))
                                .when_some(self.share_trigger_buttons(controller, p, cx), |row, btns| {
                                    row.child(btns).child(
                                        div()
                                            .flex_none()
                                            .w(px(1.))
                                            .h(px(14.))
                                            .mx(px(2.))
                                            .bg(rgb(style::hairline(p))),
                                    )
                                })
                                .child(send),
                        ),
                ),
        )
    }

    /// Moves the highlighted row in the open Share popover up or down, and
    /// scrolls the visual target list so the highlighted row stays in view.
    fn step_share_menu(&mut self, up: bool, cx: &mut Context<Self>) -> bool {
        if self.picker_open {
            return false;
        }
        let snap = self.model.read(cx).agent.render_snapshot();
        let rows = match snap.share_menu {
            Some(ShareMenuKind::Clipboard) => 2,
            Some(ShareMenuKind::Visual | ShareMenuKind::Use) => Self::visual_share_capturable_targets(&snap).len(),
            None => return false,
        };
        if rows > 0 {
            self.share_menu_row = stepped_row(self.share_menu_row, rows, up);
            if matches!(snap.share_menu, Some(ShareMenuKind::Visual | ShareMenuKind::Use)) {
                let active_windows = snap
                    .shareable_windows
                    .iter()
                    .filter(|w| w.workspace == snap.active_workspace)
                    .count();
                self.share_menu_scroll
                    .scroll_to_item(visual_share_scroll_child_index(active_windows, self.share_menu_row));
            }
            cx.notify();
        }
        true
    }

    /// Activates the highlighted row in the open Share popover (`Enter` = once,
    /// `Shift+Enter` = allow in thread). Never revokes on `Enter`; `Delete` /
    /// `Backspace` handles revocation explicitly.
    fn activate_share_menu_row(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.picker_open {
            return false;
        }
        let snap = self.model.read(cx).agent.render_snapshot();
        match snap.share_menu {
            Some(ShareMenuKind::Clipboard) => {
                let mode = if self.share_menu_row.min(1) == 0 {
                    ClipboardShareMode::Once
                } else {
                    ClipboardShareMode::Allowance
                };
                self.action(ThreadAction::PickClipboardShare(mode), window, cx);
                true
            }
            Some(ShareMenuKind::Visual) => {
                let targets = Self::visual_share_capturable_targets(&snap);
                if let Some(target) = targets.get(self.share_menu_row.min(targets.len().saturating_sub(1))) {
                    self.action(
                        ThreadAction::PickVisualShare {
                            target: target.clone(),
                            scope: if allow { ShareScope::Allowance } else { ShareScope::Once },
                        },
                        window,
                        cx,
                    );
                }
                true
            }
            Some(ShareMenuKind::Use) => {
                let targets = Self::visual_share_capturable_targets(&snap);
                if let Some(target) = targets.get(self.share_menu_row.min(targets.len().saturating_sub(1))) {
                    self.action(
                        ThreadAction::PickUseShare {
                            target: target.clone(),
                            scope: if allow { ShareScope::Allowance } else { ShareScope::Once },
                        },
                        window,
                        cx,
                    );
                }
                true
            }
            None => false,
        }
    }

    /// Revokes the highlighted Share in the open Share popover (`Delete` / `Backspace`).
    fn revoke_share_menu_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.picker_open {
            return false;
        }
        let snap = self.model.read(cx).agent.render_snapshot();
        match snap.share_menu {
            Some(ShareMenuKind::Clipboard) if snap.clipboard_share != ClipboardShareMode::Off => {
                self.action(ThreadAction::ClearClipboardShare, window, cx);
                true
            }
            Some(ShareMenuKind::Visual) => {
                let targets = Self::visual_share_capturable_targets(&snap);
                if let Some(target) = targets.get(self.share_menu_row.min(targets.len().saturating_sub(1))) {
                    if snap.visual_allowances.contains(target) {
                        self.action(ThreadAction::RevokeVisualAllowance(target.clone()), window, cx);
                        return true;
                    }
                    if matches!(&snap.visual_share, VisualShareMode::Once(t) if t == target) {
                        self.action(ThreadAction::ClearVisualShare, window, cx);
                        return true;
                    }
                }
                false
            }
            Some(ShareMenuKind::Use) => {
                let targets = Self::visual_share_capturable_targets(&snap);
                if let Some(target) = targets.get(self.share_menu_row.min(targets.len().saturating_sub(1)))
                    && (snap.use_allowances.contains(target)
                        || snap.live_turn_uses.contains(target)
                        || snap.staged_once_use.as_ref() == Some(target))
                {
                    self.action(ThreadAction::RevokeUseShare(target.clone()), window, cx);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    /// The edge the person drags to make the drawer wider or narrower.
    fn resize_handle(&self, recessed: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let grabbed = self.resize_grab.is_some();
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
                        .bg(rgb(if grabbed { p.accent } else { p.line }))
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
                        this.set_width(place::agent_surface_width(this.display_width), w, cx);
                        this.keep_width(cx);
                    } else {
                        this.resize_grab = Some((event.position.x, w.viewport_size().width.into()));
                    }
                    cx.notify();
                }),
            )
    }
}

impl Render for AgentSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.scroll_to_bottom {
            self.scroll_to_bottom = false;
            let scroll = self.scroll.clone();
            window.on_next_frame(move |window, _| {
                scroll.scroll_to_bottom();
                window.refresh();
            });
        }
        *self.frame.borrow_mut() = ControlFrame::default();
        let (p, mark_asset, controller, agent_view) = {
            let m = self.model.read(cx);
            (
                m.palette(),
                chrome::bar_mark_asset(&m.preferences),
                m.agent.render_snapshot(),
                m.agent_view.clone(),
            )
        };
        let mark = || ImageSource::Resource(Resource::Embedded(mark_asset.into()));
        let state = &controller.state;
        self.reachable = state.configured && state.connected;
        self.home = controller.project.browse_home.clone();
        self.act_outcomes = act_outcomes(&state.turns);
        self.app_names = {
            let apps = &self.model.read(cx).apps;
            state
                .turns
                .iter()
                .flat_map(|t| &t.requests)
                .filter_map(|r| {
                    let id = agent::action_request(&r.title, &r.detail, |_| None)?.app?;
                    let app = apps.iter().find(|a| a.id == id)?;
                    Some((id, app.name.clone()))
                })
                .collect()
        };
        // How the person left a thread's blocks of code is that thread's.
        if self.code_thread != state.thread {
            self.code_thread = state.thread.clone();
            self.unwrapped_code.clear();
            self.copied_code = None;
        }
        if self.share_menu_seen != controller.share_menu {
            self.share_menu_seen = controller.share_menu;
            self.share_menu_row = match controller.share_menu {
                Some(ShareMenuKind::Clipboard) if controller.clipboard_share == ClipboardShareMode::Allowance => 1,
                Some(ShareMenuKind::Visual | ShareMenuKind::Use) => {
                    let targets = Self::visual_share_capturable_targets(&controller);
                    let row = initial_visual_share_row(&controller, &targets);
                    if !targets.is_empty() {
                        let active_windows = controller
                            .shareable_windows
                            .iter()
                            .filter(|w| w.workspace == controller.active_workspace)
                            .count();
                        let child_ix = visual_share_scroll_child_index(active_windows, row);
                        let scroll = self.share_menu_scroll.clone();
                        window.on_next_frame(move |window, _| {
                            scroll.scroll_to_item(child_ix);
                            window.refresh();
                        });
                    }
                    row
                }
                _ => 0,
            };
        }
        let show_stop = state.can_stop();
        let needs_choice = state.needs_first_run_card();
        let draft = controller.draft.clone();
        let now = agent::unix_now();
        let layout = style::layout_for(window.viewport_size().width.into());
        let split = layout == Layout::Split;
        let showing_project_form = controller.project_form_open;
        let view = if controller.confirm_delete {
            View::Form
        } else if needs_choice {
            View::Choice
        } else if state.list_view {
            View::List
        } else {
            View::Thread
        };
        let in_thread = view == View::Thread;

        // The column's width is said outright: a share of a width that has a
        // most is not laid out as that most.
        let viewport_width: f32 = window.viewport_size().width.into();
        let main_width = if split {
            viewport_width - style::SIDEBAR_WIDTH
        } else {
            viewport_width
        };
        let column = main_width.min(style::COLUMN_MAX);
        // The act's row less its gutters, its rule, its kind, and its state.
        self.act_chars = ((column - 2. * style::GUTTER - 14. - 60. - 16. - 56.) / 7.25).max(12.) as usize;
        let mut body = div()
            .w(px(column))
            .mx_auto()
            .px(px(style::GUTTER))
            .pt(px(16.))
            .pb(px(24.))
            .flex()
            .flex_col()
            .gap(px(match view {
                View::Thread => 28.,
                View::List => 24.,
                _ => 16.,
            }));

        if controller.confirm_delete {
            // The thread asked about: the one in front, or the one whose row
            // the person took Delete from.
            let target = controller.delete_target.as_deref().or(state.thread.as_deref());
            let named = target
                .and_then(|id| state.threads.iter().find(|t| t.thread == id))
                .map(|t| rows::row_title_or_untitled(&t.title))
                .or_else(|| state.title.clone().filter(|_| controller.delete_target.is_none()));
            let in_front = controller.delete_target.is_none();
            body = body
                .child(
                    div()
                        .text_size(px(style::TITLE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Delete this thread?"),
                )
                .when_some(named, |body, title| {
                    body.child(
                        div()
                            .w_full()
                            .text_size(px(style::BODY))
                            .line_height(px(style::BODY_LINE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(p.text))
                            .child(title),
                    )
                })
                .child(
                    div()
                        .text_size(px(style::BODY))
                        .line_height(px(style::BODY_LINE))
                        .text_color(rgb(p.muted))
                        .child(
                            "Its messages, answers, and acts will be removed. Lever also asks the harness to delete its session. This cannot be undone.",
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(self.button(
                            "cancel-thread-delete",
                            "Cancel",
                            ThreadAction::CancelDelete,
                            true,
                            p,
                            cx,
                        ))
                        .child(self.danger_button(
                            "confirm-thread-delete",
                            "Delete thread",
                            ThreadAction::Delete,
                            state.connected && !(in_front && show_stop),
                            p,
                            cx,
                        )),
                );
        } else if needs_choice {
            let (title, says) = if state.no_harness {
                (
                    "No harness is on",
                    "Switch a harness on in Lever Settings to start a thread.",
                )
            } else {
                (
                    "No harness is ready",
                    "Set up a harness in Lever Settings to start a thread.",
                )
            };
            body = body.child(
                div().pt(px(16.)).w_full().child(
                    div()
                        .w_full()
                        .p(px(18.))
                        .rounded(px(style::RADIUS_L))
                        .bg(rgb(style::block_fill(p)))
                        .border_1()
                        .border_color(rgb(style::hairline(p)))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(style::HEADING))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.text))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(style::UI))
                                .line_height(px(20.))
                                .text_color(rgb(p.muted))
                                .child(says),
                        )
                        .child(
                            div()
                                .pt(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(self.primary_button(
                                    "agent-open-settings",
                                    "Open Lever Settings",
                                    ThreadAction::OpenSettings {
                                        page: Some("harnesses".into()),
                                    },
                                    true,
                                    p,
                                    cx,
                                )),
                        ),
                ),
            );
        } else if state.list_view {
            if split {
                let free = state.connected && !state.loading && !state.sending;
                body = body.child(
                    div()
                        .pt(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(style::TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("No thread in front"),
                        )
                        .child(
                            div()
                                .text_size(px(style::UI))
                                .line_height(px(20.))
                                .text_color(rgb(p.muted))
                                .child("Pick a thread from the list, or start a new one in your home folder."),
                        )
                        .child(div().pt(px(4.)).flex().child(self.primary_button(
                            "list-new-thread",
                            "New thread",
                            ThreadAction::New,
                            free,
                            p,
                            cx,
                        ))),
                );
            } else {
                body = body
                    .px(px(6.))
                    .gap(px(24.))
                    .child(div().px(px(10.)).child(self.filter_field(p, window, cx)));
                body = body.child(self.thread_rows(&controller, true, p, cx));
            }
        } else if state.loading && state.turns.is_empty() {
            body = body.child(
                div()
                    .text_size(px(style::UI))
                    .text_color(rgb(p.muted))
                    .child("Opening thread…"),
            );
        } else if !state.turns.is_empty() {
            for turn in &state.turns {
                body = body.child(self.turn(&controller, turn, layout == Layout::Single, now, p, cx));
            }
        } else {
            let (title, says): (&str, String) = if !state.configured || !state.connected {
                (
                    "Agent is not reachable",
                    "The Agent is not reachable right now. The drawer reconnects automatically once it is.".into(),
                )
            } else if state.no_harness {
                (
                    "No harness is on",
                    "Switch a harness on in Lever Settings to start a thread.".into(),
                )
            } else if let Some(reason) = state.missing_model.clone() {
                ("No Model available", reason)
            } else {
                (
                    "Start a thread",
                    "The Agent sees which windows are open when a thread starts or your desktop changes. It only reads your clipboard or captures a window or display when you share them.".into(),
                )
            };
            let hints = state.connected && !state.no_harness && state.missing_model.is_none();

            let show_model_actions =
                state.connected && !state.no_harness && (state.missing_model.is_some() || state.no_models_available());
            let hint = |key: &'static str, says: &'static str| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_none()
                            .w(px(64.))
                            .font_family("IBM Plex Mono")
                            .text_size(px(style::SMALL))
                            .text_color(rgb(p.text))
                            .child(key),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(style::UI))
                            .text_color(rgb(p.muted))
                            .child(says),
                    )
            };
            let icon_hint = |id: &'static str,
                             glyph: &'static str,
                             says: &'static str,
                             action: ThreadAction,
                             cx: &mut Context<Self>| {
                let click = action.clone();
                div()
                    .id(id)
                    .mx(px(-6.))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    .child(
                        div()
                            .flex_none()
                            .w(px(64.))
                            .flex()
                            .items_center()
                            .child(icon(glyph, p.text, 14.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(style::UI))
                            .text_color(rgb(p.muted))
                            .child(says),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.close_picker(true, w, cx);
                        this.action(click.clone(), w, cx);
                    }))
            };
            body = body.child(
                div()
                    .pt(px(if split { 88. } else { 12. }))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(style::TITLE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(style::UI))
                            .line_height(px(20.))
                            .text_color(rgb(p.muted))
                            .child(says),
                    )
                    .when(hints, |d| {
                        d.child(
                            div()
                                .pt(px(8.))
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(hint("/", "Every command"))
                                .child(hint("/model", "Pick the Model"))
                                .child(hint("/mode", "How much the Agent asks before it acts"))
                                .child(icon_hint(
                                    "empty-hint-clipboard",
                                    "clipboard",
                                    "Share clipboard",
                                    ThreadAction::ToggleShareMenu,
                                    cx,
                                ))
                                .child(icon_hint(
                                    "empty-hint-window",
                                    "display",
                                    "Share a window or display",
                                    ThreadAction::ToggleVisualShareMenu,
                                    cx,
                                )),
                        )
                    })
                    .when(state.connected && state.no_harness, |d| {
                        d.child(div().pt(px(6.)).flex().child(self.primary_button(
                            "empty-open-settings",
                            "Open Lever Settings",
                            ThreadAction::OpenSettings {
                                page: Some("harnesses".into()),
                            },
                            true,
                            p,
                            cx,
                        )))
                    })
                    .when(show_model_actions, |d| {
                        d.child(
                            div()
                                .pt(px(4.))
                                .flex()
                                .flex_wrap()
                                .gap(px(8.))
                                .child(self.primary_button(
                                    "empty-open-settings-models",
                                    "Open Lever Settings",
                                    ThreadAction::OpenSettings {
                                        page: Some("harnesses".into()),
                                    },
                                    true,
                                    p,
                                    cx,
                                )),
                        )
                    }),
            );
        }

        let show_newest = in_thread && !state.turns.is_empty() && !self.near_bottom();
        let error = if showing_project_form {
            None
        } else {
            state.error.clone().or_else(|| {
                if state.turns.is_empty() {
                    None
                } else if !state.configured || !state.connected {
                    Some("The Agent is not reachable. Reconnecting automatically.".into())
                } else if state.no_harness {
                    None
                } else {
                    state.missing_model.clone()
                }
            })
        };
        let composer_focused = self.input.focus_handle(cx).is_focused(window);
        let resizing = self.resize_grab.is_some();
        let this = cx.entity().downgrade();

        let main = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.header(&controller, layout, view, mark(), p, window, cx))
            .when_some(self.yolo_strip(&controller.state, p, cx), |d, strip| d.child(strip))
            .child({
                let frame = self.frame.clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("agent-thread")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .when(controller.share_menu.is_some() && !self.picker_open, |d| {
                                d.opacity(0.62)
                            })
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .child(body),
                    )
                    .child(
                        canvas(
                            move |bounds, _, _| frame.borrow_mut().thread_area = Some(bounds),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .when(self.scroll.offset().y < px(-1.), |area| {
                        area.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .w_full()
                                .h(px(60.))
                                .bg(linear_gradient(
                                    180.,
                                    linear_color_stop(rgb(p.canvas), 0.50),
                                    linear_color_stop(rgba(p.canvas << 8), 1.),
                                )),
                        )
                    })
                    .when(show_newest, |area| {
                        area.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .w_full()
                                .h(px(68.))
                                .bg(linear_gradient(
                                    180.,
                                    linear_color_stop(rgba(p.canvas << 8), 0.),
                                    linear_color_stop(rgb(p.canvas), 0.35),
                                )),
                        )
                        .child(
                            div()
                                .absolute()
                                .bottom(px(8.))
                                .left_0()
                                .w_full()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .id("agent-newest")
                                        .relative()
                                        .h(px(style::CONTROL))
                                        .pl(px(8.))
                                        .pr(px(12.))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .bg(rgb(p.elevated()))
                                        .border_1()
                                        .border_color(rgb(p.line))
                                        .shadow_md()
                                        .cursor_pointer()
                                        .text_size(px(style::SMALL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(p.text))
                                        .child(icon("chevron-down", p.text, 14.))
                                        .child("Newest")
                                        .child(tracked(&self.frame, "newest".into(), false))
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.scroll_to_bottom = true;
                                            w.focus(&this.input.focus_handle(cx), cx);
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
            })
            .when_some(error, |d, err| {
                d.child(
                    div().flex_none().w_full().pb(px(4.)).child(
                        div()
                            .w(px(column - 2. * style::GUTTER))
                            .mx_auto()
                            .px(px(12.))
                            .py(px(8.))
                            .rounded(px(style::RADIUS_M))
                            .bg(rgb(style::block_fill(p)))
                            .border_1()
                            .border_color(rgb(style::hairline(p)))
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(div().flex_none().pt(px(1.)).child(icon(
                                "alert",
                                if self.reachable { p.muted } else { p.warning() },
                                16.,
                            )))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(style::SMALL))
                                    .line_height(px(18.))
                                    .text_color(rgb(p.text))
                                    .child(err),
                            ),
                    ),
                )
            })
            .when(!split && view == View::List, |main| {
                main.child(self.thread_list_footer("list-settings", p, cx))
            })
            .when(in_thread, |main| {
                main.child(self.composer_area(&controller, column, composer_focused, p, window, cx))
            })
            .when(showing_project_form, |main| {
                main.child(self.project_popup(&controller, column, p, window, cx))
            });

        div()
            .size_full()
            .relative()
            .flex()
            .key_context("AgentSurface")
            .track_focus(&self.focus)
            // While a row's menu is up the keyboard stays with it: Tab moves
            // to nothing behind the menu.
            .on_action(cx.listener(|this, _: &Next, w, cx| {
                if this.thread_menu.is_none() {
                    w.focus_next(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Previous, w, cx| {
                if this.thread_menu.is_none() {
                    w.focus_prev(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &composer::Up, w, cx| {
                if !this.step_share_menu(true, cx) {
                    this.dispatch_intent(AgentIntent::StepMenu(-1), w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &composer::Down, w, cx| {
                if !this.step_share_menu(false, cx) {
                    this.dispatch_intent(AgentIntent::StepMenu(1), w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &composer::Left, w, cx| {
                this.dispatch_intent(AgentIntent::StepProvider(-1), w, cx);
            }))
            .on_action(cx.listener(|this, _: &composer::Right, w, cx| {
                this.dispatch_intent(AgentIntent::StepProvider(1), w, cx);
            }))
            .on_action(cx.listener(|this, _: &composer::Take, w, cx| {
                if !this.activate_share_menu_row(false, w, cx) {
                    this.dispatch_intent(AgentIntent::TakeMenuRow, w, cx);
                }
            }))
            // Enter is bound to an action here, which comes before the keys:
            // a row's menu and the field a title is named in take it first.
            .on_action(cx.listener(|this, _: &SendMessage, w, cx| {
                if this.thread_menu.is_some() {
                    this.thread_menu_key("enter", w, cx);
                } else if this.renaming.is_some() {
                    this.finish_rename(true, w, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &composer::Dismiss, w, cx| {
                this.dispatch_intent(AgentIntent::Dismiss, w, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                let key = event.keystroke.key.as_str();
                let modifiers = &event.keystroke.modifiers;
                // A row's menu takes the keys while it is up, and the field a
                // title is named in takes Enter and Escape.
                if this.thread_menu.is_some() {
                    if this.thread_menu_key(key, w, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.renaming.is_some() && matches!(key, "enter" | "escape") {
                    cx.stop_propagation();
                    this.finish_rename(key == "enter", w, cx);
                    return;
                }
                if modifiers.control && modifiers.alt && matches!(key, "left" | "right") {
                    cx.stop_propagation();
                    let step = if key == "left" { place::STEP } else { -place::STEP };
                    let width: f32 = w.viewport_size().width.into();
                    this.set_width(width + step, w, cx);
                    this.keep_width(cx);
                    return;
                }
                if modifiers.control && !modifiers.alt && !modifiers.shift && key == "o" {
                    cx.stop_propagation();
                    this.move_to(!this.popped, w, cx);
                    return;
                }
                let (needs_choice, form_open, list_view, confirm_delete) = {
                    let a = &this.model.read(cx).agent;
                    (
                        a.state().needs_first_run_card(),
                        a.project_form_open(),
                        a.state().list_view,
                        a.confirm_delete(),
                    )
                };
                if needs_choice {
                    return;
                }
                if form_open {
                    let plain = should_take_composer_enter(event.is_held, &event.keystroke.modifiers, true);
                    // A key the popup takes goes no further. Any other is
                    // the field's: a letter typed, or a move of its caret.
                    let mut taken = true;
                    match (this.project_step, key) {
                        // Escape is a step back, and out of the popup from its first.
                        (_, "escape") => this.project_back(w, cx),
                        (ProjectStep::Sources | ProjectStep::Folder, "up" | "down") => {
                            let rows = if this.project_step == ProjectStep::Sources {
                                project_sources("").len()
                            } else {
                                folder_rows(this.model.read(cx).agent.project(), this.project_search.read(cx).text())
                                    .len()
                            };
                            if rows > 0 {
                                this.project_row = stepped_row(this.project_row, rows, key == "up");
                                // The row the keys are on is always in view.
                                if this.project_step == ProjectStep::Folder {
                                    this.project_scroll.scroll_to_item(this.project_row);
                                }
                                cx.notify();
                            }
                        }
                        (ProjectStep::Folder, "enter") if event.keystroke.modifiers.control && !event.is_held => {
                            if let Some(dir) = this.model.read(cx).agent.project().browse_dir.clone() {
                                this.project_use_folder(dir, w, cx);
                            }
                        }
                        (ProjectStep::Folder, "enter") if plain => {
                            let rows =
                                folder_rows(this.model.read(cx).agent.project(), this.project_search.read(cx).text());
                            if let Some((_, _, path)) = rows.get(this.project_row.min(rows.len().saturating_sub(1))) {
                                let path = path.clone();
                                this.project_row = 0;
                                this.project_search.update(cx, |input, cx| input.set_text("", cx));
                                this.action(ThreadAction::BrowseProjectDir(path), w, cx);
                            }
                        }
                        (ProjectStep::Sources, "enter") if plain => {
                            let sources = project_sources("");
                            if let Some((source, ..)) =
                                sources.get(this.project_row.min(sources.len().saturating_sub(1)))
                            {
                                this.project_pick(source, w, cx);
                            }
                        }
                        (ProjectStep::Name, "enter") if plain => this.action(ThreadAction::ConfirmMakeProject, w, cx),
                        _ => taken = false,
                    }
                    if taken {
                        cx.stop_propagation();
                    }
                    return;
                }
                if key == "enter"
                    && event.keystroke.modifiers.shift
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                    && !event.is_held
                    && this.activate_share_menu_row(true, w, cx)
                {
                    cx.stop_propagation();
                } else if key == "enter"
                    && should_take_composer_enter(
                        false,
                        &event.keystroke.modifiers,
                        this.input.focus_handle(cx).is_focused(w),
                    )
                {
                    cx.stop_propagation();
                    if should_take_composer_enter(event.is_held, &event.keystroke.modifiers, true)
                        && !this.activate_share_menu_row(false, w, cx)
                    {
                        this.dispatch_intent(AgentIntent::Enter, w, cx);
                    }
                } else if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                    && ((matches!(key, "delete" | "backspace")
                        && !this.input.focus_handle(cx).is_focused(w)
                        && this.revoke_share_menu_row(w, cx))
                        || (matches!(key, "up" | "down") && this.step_share_menu(key == "up", cx)))
                {
                    cx.stop_propagation();
                } else if event.keystroke.modifiers.control {
                    match key {
                        "n" => {
                            cx.stop_propagation();
                            this.action(ThreadAction::New, w, cx);
                        }
                        "l" => {
                            cx.stop_propagation();
                            this.action(ThreadAction::List, w, cx);
                        }
                        _ => {}
                    }
                } else if !event.is_held
                    && !list_view
                    && !confirm_delete
                    && !form_open
                    && this.reachable
                    && let Some(digit) = key.chars().next().and_then(|c| c.to_digit(10)).filter(|d| *d >= 1)
                    && let (share_open, Some(ask)) = {
                        let agent = &this.model.read(cx).agent;
                        (agent.share_menu_open(), agent.pending_ask())
                    }
                    && docked_ask_visible(this.picker_open, share_open)
                {
                    let alt_shortcut = modifiers.alt && !modifiers.control && !modifiers.platform;
                    let bare_unfocused_digit = !modifiers.alt
                        && !modifiers.control
                        && !modifiers.shift
                        && !modifiers.platform
                        && !this.input.focus_handle(cx).is_focused(w);
                    match ask.kind {
                        agent::PendingAskKind::Question(pq)
                            if !ask.collapsed && !pq.sending && (alt_shortcut || bare_unfocused_digit) =>
                        {
                            if let Some(opt) = pq.active_question.options.get(digit as usize - 1) {
                                cx.stop_propagation();
                                let multi = pq.active_question.multi_select;
                                let req_id = pq.request_id.clone();
                                let q_id = pq.active_question.id.clone();
                                let opt_label = opt.label.clone();
                                if multi {
                                    this.question_advance_task = None;
                                }
                                this.dispatch_intent(
                                    AgentIntent::QuestionToggleOption {
                                        request: req_id.clone(),
                                        question_id: q_id.clone(),
                                        option_label: opt_label,
                                    },
                                    w,
                                    cx,
                                );
                                if !multi {
                                    this.schedule_question_auto_advance(req_id, q_id, cx);
                                }
                            }
                        }
                        agent::PendingAskKind::Request { .. } | agent::PendingAskKind::Share { .. }
                            if (alt_shortcut || (!ask.collapsed && bare_unfocused_digit))
                                && should_answer_with_alt_digit(
                                    event.is_held,
                                    list_view,
                                    confirm_delete || form_open,
                                )
                                && this.dispatch_intent(AgentIntent::AnswerWaiting(digit as usize - 1), w, cx) =>
                        {
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                } else if key == "escape" && this.picker_open {
                    cx.stop_propagation();
                    this.close_picker(false, w, cx);
                } else if key == "escape" && confirm_delete {
                    this.action(ThreadAction::CancelDelete, w, cx);
                }
            }))
            .font(style::face())
            .text_size(px(style::UI))
            .text_color(rgb(p.text))
            .bg(rgb(p.canvas))
            .when(!self.popped, |root| root.border_l_1().border_color(rgb(p.line)))
            .when(split, |root| {
                root.child(self.sidebar(&controller, mark(), p, window, cx))
            })
            .child(main)
            .children(self.thread_menu_layer(&controller, p, window, cx))
            .when(!self.popped, |root| {
                root.child(self.resize_handle(controller.share_menu.is_some() || self.picker_open, p, cx))
            })
            .when(resizing, |root| {
                // While the edge is held, the pointer is followed wherever it
                // goes on the display, not only over the edge.
                root.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let moved = this.clone();
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = moved.update(cx, |this, cx| {
                                        this.drag_width(event.position.x, event.pressed_button, window, cx)
                                    });
                                }
                            });
                            let released = this.clone();
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = released.update(cx, |this, cx| this.end_resize(cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_0(),
                )
            })
            .child({
                let frame = self.frame.clone();
                let left = self.left;
                let output = (!self.popped).then(|| self.output.clone());
                let popped = self.popped;
                let list = controller.list_snapshot.clone();
                canvas(
                    move |_, _, _| {
                        let controls = controls_on_display(&frame.borrow(), left);
                        if let Ok(mut view) = agent_view.lock() {
                            view.controls = controls;
                            view.drawer_output = output;
                            view.popped_out = popped;
                            view.list = list;
                            view.draft = draft;
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_0()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        View, WaitTone, act_outcomes, acts_folded, bar_offers_new_thread, code_spans, context_label, instance_trouble,
        model_matches, offers_send_again, table_cells, title_adds_to_path, wait_came_line, wait_icon, wait_line,
        wait_title, work_shown,
    };
    use crate::agent;
    use crate::agent::types::{Act, ActState, DesktopContext, Request, RequestAnswer, RequestState, Turn, TurnState};
    use crate::drawer::style::Layout;

    #[test]
    fn the_list_and_a_thread_offer_a_new_one_from_the_header_unless_the_list_is_beside_it() {
        assert!(bar_offers_new_thread(View::Thread, Layout::Single));
        assert!(bar_offers_new_thread(View::List, Layout::Single));
        assert!(!bar_offers_new_thread(View::Thread, Layout::Split));
        assert!(!bar_offers_new_thread(View::List, Layout::Split));
        assert!(!bar_offers_new_thread(View::Form, Layout::Single));
        assert!(!bar_offers_new_thread(View::Choice, Layout::Single));
    }

    #[test]
    fn the_picker_says_why_a_harness_has_no_models_to_pick() {
        let instance = |kind: &str, state: &str, free: bool, enabled: bool| {
            serde_json::from_value::<crowbar_ipc::protocol::HarnessInstanceStatus>(serde_json::json!({
                "id": "h", "kind": kind, "name": "H", "program": "h", "state": state,
                "free_hosted_models": free, "enabled": enabled,
            }))
            .unwrap()
        };
        let says = |kind: &str, state: &str, known: bool| instance_trouble(&instance(kind, state, false, true), known);
        assert_eq!(says("claude-code", "signed-in", true), None);
        assert_eq!(says("claude-code", "not-installed", false), Some("Not installed"));
        assert_eq!(says("claude-code", "locked", true), Some("Locked"));
        assert_eq!(
            says("claude-code", "unsupported-version", true),
            Some("Unsupported version")
        );
        assert_eq!(says("claude-code", "not-signed-in", false), Some("Not signed in"));
        // Lever listed its Models all the same: there is something to pick.
        assert_eq!(says("claude-code", "not-signed-in", true), None);
        // OpenCode's free hosted Models need no sign-in.
        assert_eq!(
            instance_trouble(&instance("opencode", "not-signed-in", true, true), false),
            None
        );
        // A thread's harness that was switched off, on the thread's rail.
        assert_eq!(
            instance_trouble(&instance("opencode", "signed-in", false, false), true),
            Some("Off")
        );
        assert_eq!(says("opencode", "off", true), Some("Off"));
    }

    #[test]
    fn a_search_finds_a_model_by_its_name_id_provider_or_harness() {
        let model = agent::types::ModelInfo {
            id: "anthropic/claude-opus-5-5".into(),
            name: "Opus 5.5".into(),
            provider: Some("anthropic".into()),
            provider_name: Some("Anthropic".into()),
            starred: false,
            added: false,
        };
        // The picker lowers what was typed before it looks.
        assert!(model_matches(&model, Some("Claude Work"), "opus"));
        assert!(model_matches(&model, Some("Claude Work"), "claude-opus"));
        assert!(model_matches(&model, Some("Claude Work"), "anthropic"));
        assert!(model_matches(&model, Some("Claude Work"), "work"));
        assert!(!model_matches(&model, Some("Claude Work"), "sonnet"));
        assert!(!model_matches(&model, None, "work"));
    }

    #[test]
    fn an_answered_request_is_told_in_its_acts_row_and_a_waiting_one_is_not() {
        let request = |id: &str, act: Option<&str>, state: RequestState| Request {
            id: id.into(),
            act: act.map(Into::into),
            subagent: None,
            kind: "command".into(),
            title: "ls".into(),
            detail: "ls".into(),
            path: None,
            answers: vec![RequestAnswer {
                answer: "once".into(),
                name: "Allow once".into(),
            }],
            questions: Vec::new(),
            state,
            answer: (state == RequestState::Answered).then(|| "once".into()),
            sending: None,
        };
        let turn = Turn {
            turn: 1,
            message: "List it".into(),
            context: None,
            shares: Vec::new(),
            acts: vec![Act {
                id: "a1".into(),
                kind: "command".into(),
                title: "ls".into(),
                state: ActState::Done,
                detail: None,
                at: None,
            }],
            notes: Vec::new(),
            requests: vec![
                request("r1", Some("a1"), RequestState::Answered),
                request("r2", Some("a1"), RequestState::Waiting),
                // No act the thread shows: it keeps its card.
                request("r3", Some("gone"), RequestState::Answered),
                request("r4", None, RequestState::Withdrawn),
            ],
            share_requests: Vec::new(),
            subagents: Vec::new(),
            mode: None,
            answer: String::new(),
            state: TurnState::Working,
            started: None,
            ended: None,
            from_harness: false,
            from_wait: false,
            steered: Vec::new(),
            queued: Vec::new(),
        };
        let outcomes = act_outcomes(&[turn]);
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes["a1"], "Allow once");
    }

    #[test]
    fn a_wait_says_what_it_waits_on_how_it_stands_and_a_turn_it_started_says_so() {
        use chrono::TimeZone;
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
        let at = |day: u32, h: u32| {
            chrono::Local
                .from_local_datetime(
                    &chrono::NaiveDate::from_ymd_opt(2026, 12, day)
                        .unwrap()
                        .and_hms_opt(h, 0, 0)
                        .unwrap(),
                )
                .single()
                .unwrap()
                .timestamp()
        };
        let wait = |on: &str, repeat: bool, held: Option<&str>, next: Option<i64>, turns: u64, came: bool| {
            agent::types::WaitWire {
                wait: "w-1".into(),
                thread: "t-1".into(),
                on: on.into(),
                what: if on == "time" && repeat {
                    "Every day".into()
                } else {
                    "A window opens (app foot)".into()
                },
                repeat,
                held: held.map(Into::into),
                next,
                set: 0,
                turns,
                came,
            }
        };
        let schedule = wait("time", true, None, Some(at(5, 7)), 3, false);
        assert_eq!(wait_title(&schedule, today), "Every day");
        assert_eq!(
            wait_line(&schedule, today),
            ("Next: tomorrow at 07:00 · started 3 turns".into(), WaitTone::Quiet)
        );
        let once = wait("time", false, None, Some(at(4, 18)), 0, false);
        assert_eq!(wait_title(&once, today), "Today at 18:00");
        assert_eq!(wait_line(&once, today).0, "Once");
        assert_eq!(
            wait_title(&wait("time", false, None, Some(at(9, 9)), 0, false), today),
            "On Wed, Dec 9 at 09:00"
        );
        assert_eq!(
            wait_line(&wait("window_opened", true, None, None, 1, false), today).0,
            "Each time · started 1 turn"
        );
        assert_eq!(
            wait_line(&wait("window_opened", true, Some("stop"), None, 1, false), today),
            ("Held until your next message".into(), WaitTone::Held)
        );
        assert_eq!(
            wait_line(&wait("window_opened", true, Some("too-often"), None, 12, false), today).1,
            WaitTone::Held
        );
        assert_eq!(
            wait_line(&wait("window_opened", false, None, None, 0, true), today).1,
            WaitTone::Came
        );
        assert_eq!(
            wait_line(&wait("time", false, Some("passed"), Some(at(4, 9)), 0, false), today),
            ("Passed while it was held. It will not come.".into(), WaitTone::Quiet)
        );
        assert_eq!(wait_icon("time"), "clock");
        assert_eq!(wait_icon("process_exited"), "terminal");
        assert_eq!(wait_icon("window_closed"), "application");

        assert_eq!(
            wait_came_line("[A wait you set came: Process 4182 (npm) ends.]\n{}\nThe wait w-1 has ended."),
            "A wait came: Process 4182 (npm) ends"
        );
        assert_eq!(wait_came_line("something else"), "A wait the Agent set came");
    }

    #[test]
    fn a_failed_newest_turn_offers_to_send_its_message_again() {
        let failed = Turn {
            turn: 3,
            message: "Find the backup".into(),
            context: None,
            shares: Vec::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: Vec::new(),
            subagents: Vec::new(),
            mode: None,
            answer: String::new(),
            state: TurnState::Failed("overloaded".into()),
            started: None,
            ended: None,
            from_harness: false,
            from_wait: false,
            steered: Vec::new(),
            queued: Vec::new(),
        };
        assert!(offers_send_again(&failed, true, true, ""));
        // Nor a turn a wait started: its message is Lever's, not the person's.
        let from_wait = Turn {
            from_wait: true,
            ..failed.clone()
        };
        assert!(!offers_send_again(&from_wait, true, true, ""));
        // Not an earlier turn, not while nothing can be sent, and not over
        // what the person has begun to type.
        assert!(!offers_send_again(&failed, false, true, ""));
        assert!(!offers_send_again(&failed, true, false, ""));
        assert!(!offers_send_again(&failed, true, true, "something else"));
        // Not a turn the harness began, or one that did not fail.
        let harness = Turn {
            from_harness: true,
            from_wait: false,
            ..failed.clone()
        };
        assert!(!offers_send_again(&harness, true, true, ""));
        let done = Turn {
            state: TurnState::Done,
            ..failed.clone()
        };
        assert!(!offers_send_again(&done, true, true, ""));
    }

    #[test]
    fn what_the_person_put_between_backticks_is_code_and_the_rest_is_as_typed() {
        let line = code_spans("Run `cargo build --release` in *this* folder");
        assert_eq!(line.text, "Run cargo build --release in *this* folder");
        assert_eq!(line.spans.len(), 1);
        assert_eq!(&line.text[line.spans[0].range.clone()], "cargo build --release");
        assert!(line.spans[0].look.code);

        // One backtick alone, and two with nothing between, stay as typed.
        assert_eq!(code_spans("a ` b").text, "a ` b");
        assert!(code_spans("a ` b").spans.is_empty());
        assert_eq!(code_spans("a `` b").text, "a `` b");
        let two = code_spans("`a` and `b`");
        assert_eq!(two.text, "a and b");
        assert_eq!(two.spans.len(), 2);
    }

    #[test]
    fn a_folded_desktop_context_says_how_many_windows_or_changes_it_named() {
        let mut ctx = DesktopContext {
            workspace: 1,
            active: None,
            locked: false,
            pointer_display: None,
            windows: Vec::new(),
            displays: Vec::new(),
            delta: None,
        };
        assert_eq!(context_label(&ctx), "Desktop · no windows");
        let window = crowbar_ipc::protocol::DesktopWindow {
            id: "0x1".into(),
            app_id: "foot".into(),
            title: "~".into(),
            workspace: 1,
            display: None,
            mode: None,
            rect: None,
            attention: false,
            thread: None,
        };
        ctx.windows.push(window.clone());
        assert_eq!(context_label(&ctx), "Desktop · 1 window");
        ctx.windows.push(window.clone());
        assert_eq!(context_label(&ctx), "Desktop · 2 windows");

        ctx.delta = Some(Box::new(crowbar_ipc::protocol::DesktopContextDelta {
            workspace_changed: Some((1, 2)),
            ..Default::default()
        }));
        assert_eq!(context_label(&ctx), "Desktop · 1 change");
        ctx.delta.as_mut().unwrap().opened.push(window);
        assert_eq!(context_label(&ctx), "Desktop · 2 changes");
    }

    #[test]
    fn desktop_context_mcp_act_renders_readable_kind_title_and_formatted_detail() {
        let detail = serde_json::json!({
            "workspace": 2,
            "active": {
                "id": "0x2",
                "app_id": "foot",
                "title": "~/Code/crowbaros",
                "workspace": 2,
                "display": "DP-1",
                "mode": "tiled",
                "rect": { "x": 0, "y": 24, "width": 960, "height": 1008 },
                "attention": false
            },
            "locked": false,
            "pointer_display": "DP-1",
            "windows": [
                {
                    "id": "0x2",
                    "app_id": "foot",
                    "title": "~/Code/crowbaros",
                    "workspace": 2,
                    "display": "DP-1",
                    "mode": "tiled",
                    "rect": { "x": 0, "y": 24, "width": 960, "height": 1008 },
                    "attention": false
                }
            ],
            "displays": [
                { "name": "DP-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 120 }
            ]
        })
        .to_string();

        let done_act = Act {
            id: "a-ctx".into(),
            kind: "other".into(),
            title: "crowbar_desktop_context".into(),
            state: ActState::Done,
            detail: Some(detail),
            at: None,
        };
        assert!(done_act.is_desktop_context());
        assert_eq!(done_act.display_kind_label(), "Desktop");
        assert_eq!(done_act.display_title(), "Checked desktop context");
        let formatted = done_act.formatted_detail().unwrap();
        assert!(formatted.contains("Workspace 2"), "{formatted}");
        assert!(formatted.contains("Pointer: DP-1"), "{formatted}");
        assert!(formatted.contains("tiled · DP-1 · 960x1008 at 0,24"), "{formatted}");
        assert!(formatted.contains("Displays: DP-1 1920x1080"), "{formatted}");

        let working_act = Act {
            id: "a-ctx-2".into(),
            kind: "other".into(),
            title: "desktop_context".into(),
            state: ActState::Working,
            detail: None,
            at: None,
        };
        assert_eq!(working_act.display_kind_label(), "Desktop");
        assert_eq!(working_act.display_title(), "Checking desktop context");

        // Non-MCP acts whose path or command happens to end with `desktop_context`
        // must not be rewritten.
        let file_read = Act {
            id: "a-read".into(),
            kind: "read".into(),
            title: "/home/crowbar/docs/desktop_context".into(),
            state: ActState::Done,
            detail: None,
            at: None,
        };
        assert!(!file_read.is_desktop_context());
        assert_eq!(file_read.display_kind_label(), "Read");
        assert_eq!(file_read.display_title(), "/home/crowbar/docs/desktop_context");

        let shell_cmd = Act {
            id: "a-cmd".into(),
            kind: "command".into(),
            title: "cat /tmp/desktop_context".into(),
            state: ActState::Done,
            detail: None,
            at: None,
        };
        assert!(!shell_cmd.is_desktop_context());
        assert_eq!(shell_cmd.display_kind_label(), "Command");

        // `kind == "read"` matches only `crowbar`-prefixed MCP names (not plain files),
        // and failed desktop_context acts avoid past-tense "Checked".
        let read_mcp = Act {
            id: "a-mcp-read".into(),
            kind: "read".into(),
            title: "crowbar_desktop_context".into(),
            state: ActState::Failed,
            detail: Some("Desktop context is not available right now.".into()),
            at: None,
        };
        assert!(read_mcp.is_desktop_context());
        assert_eq!(read_mcp.display_kind_label(), "Desktop");
        assert_eq!(read_mcp.display_title(), "Check desktop context");

        let plain_read = Act {
            id: "a-plain-read".into(),
            kind: "read".into(),
            title: "desktop_context".into(),
            state: ActState::Done,
            detail: None,
            at: None,
        };
        assert!(!plain_read.is_desktop_context());

        let repo_path_read = Act {
            id: "a-repo-read".into(),
            kind: "read".into(),
            title: "crowbaros/notes/desktop_context".into(),
            state: ActState::Done,
            detail: None,
            at: None,
        };
        assert!(!repo_path_read.is_desktop_context());
    }

    #[test]
    fn clipboard_and_selection_acts_format_audit_without_leaking_raw_text() {
        let clip_act = Act {
            id: "a-clip".into(),
            kind: "read".into(),
            title: "crowbar_read_clipboard".into(),
            state: ActState::Done,
            detail: Some(
                r#"{"kind":"clipboard","mime":"text/plain;charset=utf-8","bytes":2048,"truncated":true,"timestamp":1700000000}"#
                    .into(),
            ),
            at: None,
        };
        assert!(clip_act.is_read_clipboard());
        assert_eq!(clip_act.display_kind_label(), "Clipboard");
        assert_eq!(clip_act.display_title(), "Read clipboard");
        assert_eq!(
            clip_act.formatted_detail().as_deref(),
            Some("Clipboard · text/plain;charset=utf-8 · 2.0 KiB · truncated")
        );

        let sel_act = Act {
            id: "a-sel".into(),
            kind: "other".into(),
            title: "read_selection".into(),
            state: ActState::Working,
            detail: Some("raw text that is not valid ShareAudit json".into()),
            at: None,
        };
        assert!(sel_act.is_read_selection());
        assert_eq!(sel_act.display_kind_label(), "Selection");
        assert_eq!(sel_act.display_title(), "Reading primary selection");
        assert_eq!(sel_act.formatted_detail(), None);

        let audit = crate::agent::ShareAudit {
            kind: "clipboard".into(),
            target: None,
            mime: "image/png".into(),
            bytes: 4096,
            truncated: false,
            timestamp: 1700000000,
            ..Default::default()
        };
        assert_eq!(
            super::turn_header_context_label(&[], &[&audit]).as_deref(),
            Some("Shared: Clipboard")
        );

        let win_act = crate::agent::Act {
            id: "cap-w1".into(),
            kind: "read".into(),
            title: "crowbar_capture_window".into(),
            state: ActState::Done,
            detail: Some(
                r#"{"kind":"window","target":"0x2","title":"notes.md","app_id":"com.crowbaros.Editor","width":1280,"height":800,"scale":120,"mime":"image/png","bytes":84200,"truncated":false,"timestamp":1700000001}"#
                    .into(),
            ),
            at: None,
        };
        assert!(win_act.is_capture_window());
        assert!(win_act.is_share_read());
        assert_eq!(win_act.display_kind_label(), "Window");
        assert_eq!(win_act.display_title(), "Captured Editor");
        assert_eq!(
            win_act.formatted_detail().as_deref(),
            Some("Window · Editor — notes.md · 1280×800 · image/png · 82.2 KiB")
        );

        let disp_act = crate::agent::Act {
            id: "cap-d1".into(),
            kind: "read".into(),
            title: "crowbar_capture_display".into(),
            state: ActState::Done,
            detail: Some(
                r#"{"kind":"display","target":"Virtual-1","title":"Virtual-1","width":1920,"height":1080,"scale":120,"mime":"image/png","bytes":192400,"truncated":false,"timestamp":1700000002}"#
                    .into(),
            ),
            at: None,
        };
        assert!(disp_act.is_capture_display());
        assert!(disp_act.is_share_read());
        assert_eq!(disp_act.display_kind_label(), "Display");
        assert_eq!(disp_act.display_title(), "Captured Virtual-1");
        assert_eq!(
            disp_act.formatted_detail().as_deref(),
            Some("Display · Virtual-1 · 1920×1080 · image/png · 187.9 KiB")
        );

        let win_audit = crate::agent::ShareAudit {
            kind: "window".into(),
            target: Some("0x2".into()),
            title: Some("notes.md".into()),
            app_id: Some("com.crowbaros.Editor".into()),
            width: Some(1280),
            height: Some(800),
            scale: Some(120),
            mime: "image/png".into(),
            bytes: 84_200,
            timestamp: 1700000001,
            ..Default::default()
        };
        let disp_audit = crate::agent::ShareAudit {
            kind: "display".into(),
            target: Some("Virtual-1".into()),
            title: Some("Virtual-1".into()),
            width: Some(1920),
            height: Some(1080),
            scale: Some(120),
            mime: "image/png".into(),
            bytes: 192_400,
            timestamp: 1700000002,
            ..Default::default()
        };
        assert_eq!(
            super::turn_header_context_label(&[], &[&audit, &win_audit, &disp_audit]).as_deref(),
            Some("Shared: Clipboard, Window (Editor), Display (Virtual-1)")
        );
    }

    #[test]
    fn turn_contexts_include_steer_deltas_in_delivery_order() {
        let delta_ctx = DesktopContext {
            workspace: 2,
            active: None,
            locked: false,
            pointer_display: None,
            windows: Vec::new(),
            displays: Vec::new(),
            delta: Some(Box::new(crowbar_ipc::protocol::DesktopContextDelta {
                workspace_changed: Some((1, 2)),
                ..Default::default()
            })),
        };
        let mut turn = crate::agent::Turn {
            turn: 2,
            message: "continue".into(),
            context: None,
            shares: Vec::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: Vec::new(),
            subagents: Vec::new(),
            mode: Some("ask-first".into()),
            answer: "Working.".into(),
            state: TurnState::Done,
            started: Some(10),
            ended: Some(20),
            from_harness: false,
            from_wait: false,
            steered: vec![crate::agent::types::Steer {
                text: "look at ws 2".into(),
                at: 4,
                context: Some(delta_ctx.clone()),
                shares: Vec::new(),
            }],
            queued: Vec::new(),
        };
        let steer_only = super::turn_contexts(&turn);
        assert_eq!(steer_only.len(), 1);
        assert_eq!(steer_only[0].0, Some(1));
        assert_eq!(
            super::turn_context_label(&steer_only).as_deref(),
            Some("Desktop · 1 change")
        );

        // When both initial turn baseline and steer delta are present, both are listed in order.
        turn.context = Some(DesktopContext {
            workspace: 1,
            active: None,
            locked: false,
            pointer_display: None,
            windows: Vec::new(),
            displays: Vec::new(),
            delta: None,
        });
        let both = super::turn_contexts(&turn);
        assert_eq!(both.len(), 2);
        assert_eq!(both[0].0, None);
        assert_eq!(both[1].0, Some(1));
        assert_eq!(super::turn_context_label(&both).as_deref(), Some("Desktop · 2 updates"));
    }

    #[test]
    fn a_requests_title_shows_only_where_it_says_more_than_the_path() {
        assert!(!title_adds_to_path("Edit ~/.bashrc", Some("/home/crowbar/.bashrc")));
        assert!(title_adds_to_path("Shorten the prompt", Some("/home/crowbar/.bashrc")));
        assert!(title_adds_to_path("Run a command", None));
        assert!(title_adds_to_path("Edit", Some("/")));
    }

    #[test]
    fn a_long_run_of_acts_folds_but_for_the_newest() {
        assert_eq!(acts_folded(3, false), 0);
        assert_eq!(acts_folded(8, false), 0);
        assert_eq!(acts_folded(9, false), 3);
        assert_eq!(acts_folded(14, false), 8);
        assert_eq!(acts_folded(14, true), 0);
    }

    #[test]
    fn folded_acts_take_the_words_before_them_and_leave_what_the_person_said() {
        let act = |id: &str| Act {
            id: id.into(),
            kind: "read".into(),
            title: id.into(),
            state: ActState::Done,
            detail: None,
            at: None,
        };
        let acts = [act("a"), act("b"), act("c")];
        let steer = crate::agent::types::Steer {
            text: "Also the docs".into(),
            at: 0,
            context: None,
            shares: Vec::new(),
        };
        let work = [
            agent::WorkPart::Said("First."),
            agent::WorkPart::Act(&acts[0]),
            agent::WorkPart::Steered(&steer),
            agent::WorkPart::Act(&acts[1]),
            agent::WorkPart::Said("Third."),
            agent::WorkPart::Act(&acts[2]),
        ];
        let places =
            |folded: usize| -> Vec<usize> { work_shown(&work, folded).into_iter().map(|(ix, _)| ix).collect() };
        assert_eq!(places(0), vec![0, 1, 2, 3, 4, 5], "with none folded, all of it shows");
        // The words before a folded act fold with it; the person's message
        // stays, and so do the words before the first act that shows.
        assert_eq!(places(1), vec![2, 3, 4, 5]);
        assert_eq!(places(2), vec![2, 4, 5]);
        assert_eq!(places(3), vec![2]);
        // Each part keeps its place in the work, whatever is folded.
        assert_eq!(work_shown(&work, 2)[1], (4, agent::WorkPart::Said("Third.")));
    }

    #[test]
    fn a_table_shows_its_cells_and_not_the_row_of_dashes() {
        let rows: Vec<String> = ["| Step | Result |", "| --- | :---: |", "| cargo fmt | passed |"]
            .map(String::from)
            .to_vec();
        let (headed, cells) = table_cells(&rows);
        assert!(headed);
        assert_eq!(cells, [["Step", "Result"], ["cargo fmt", "passed"]]);

        let plain: Vec<String> = ["| a | b |", "| c | d |"].map(String::from).to_vec();
        let (headed, cells) = table_cells(&plain);
        assert!(!headed);
        assert_eq!(cells, [["a", "b"], ["c", "d"]]);
    }

    #[test]
    fn a_path_typed_in_full_reaches_a_folder_the_list_leaves_out() {
        use super::{folder_rows, typed_path};
        use crate::agent::{controller::ProjectFormState, types::DirEntry};
        let home = Some("/home/crowbar");
        assert_eq!(typed_path(" /srv/data ", home).as_deref(), Some("/srv/data"));
        assert_eq!(typed_path("~/.config", home).as_deref(), Some("/home/crowbar/.config"));
        assert_eq!(typed_path("~", home).as_deref(), Some("/home/crowbar"));
        // A name is a name: part of one, a `~` in one, and `~` with no home known.
        assert_eq!(typed_path("code", home), None);
        assert_eq!(typed_path("~backup", home), None);
        assert_eq!(typed_path("~/.config", None), None);

        let proj = ProjectFormState {
            browse_dir: Some("/home/crowbar".into()),
            browse_parent: Some("/home".into()),
            browse_home: Some("/home/crowbar".into()),
            browse_entries: vec![
                DirEntry {
                    name: "Code".into(),
                    path: "/home/crowbar/Code".into(),
                },
                DirEntry {
                    name: "Notes".into(),
                    path: "/home/crowbar/Notes".into(),
                },
            ],
            ..ProjectFormState::default()
        };
        // Words narrow the list; the way up stays.
        let narrowed = folder_rows(&proj, "co");
        assert_eq!(narrowed.len(), 2);
        assert_eq!(
            narrowed[1],
            ("Code/".to_string(), false, "/home/crowbar/Code".to_string())
        );
        // A hidden folder is not listed, and a path to it is one row that goes there.
        assert_eq!(
            folder_rows(&proj, "~/.config"),
            [(
                "Go to ~/.config".to_string(),
                false,
                "/home/crowbar/.config".to_string()
            )]
        );
    }

    #[test]
    fn the_message_box_keeps_its_settings_dimmed_while_lever_is_out_of_reach() {
        use super::{SettingsLine, settings_line};
        assert_eq!(settings_line(false, false, true), SettingsLine::Nothing);
        assert_eq!(settings_line(true, true, true), SettingsLine::Status);
        assert_eq!(settings_line(true, false, true), SettingsLine::Controls { live: true });
        // Out of reach, the Model and mode still show, and open nothing.
        assert_eq!(
            settings_line(true, false, false),
            SettingsLine::Controls { live: false }
        );
    }

    #[test]
    fn the_pickers_lists_fit_a_small_window_and_the_keys_go_round_a_list() {
        use super::{picker_list_room, picker_lists_room, stepped_row};
        // The least window the surface has, 480 tall: three rows, and the rest scrolls.
        assert_eq!(picker_lists_room(480.), 106.);
        assert!(picker_lists_room(760.) > picker_lists_room(480.));
        assert_eq!(picker_lists_room(4000.), 420.);
        // Each list scrolls under its own heading: a long provider's Models
        // are all there, twelve and more, in the room the picker has.
        assert_eq!(picker_list_room(picker_lists_room(480.)), 70.);
        assert_eq!(picker_list_room(picker_lists_room(4000.)), 384.);

        assert_eq!(stepped_row(0, 5, false), 1);
        assert_eq!(stepped_row(4, 5, false), 0);
        assert_eq!(stepped_row(0, 5, true), 4);
        // A row past the end, as after the list was narrowed, counts as the last.
        assert_eq!(stepped_row(9, 5, true), 3);
        assert_eq!(stepped_row(3, 0, false), 0);
    }

    #[test]
    fn the_picker_shows_over_a_list_the_message_box_would_bring_up() {
        use super::shown_list;
        assert_eq!(shown_list(false, Some("commands")), Some("commands"));
        assert_eq!(shown_list(true, Some("commands")), None);
        assert_eq!(shown_list(true, None::<&str>), None);
        assert_eq!(shown_list(false, None::<&str>), None);
    }

    #[test]
    fn an_escaped_pipe_is_part_of_its_cell() {
        let rows: Vec<String> = [r"| `a\|b` | matches either letter |", r"| a\\ | b |"]
            .map(String::from)
            .to_vec();
        let (_, cells) = table_cells(&rows);
        // The pipe stays escaped: the line's own reading shows it as a pipe.
        assert_eq!(cells[0], [r"`a\|b`", "matches either letter"]);
        // A backslash that is itself escaped does not escape the pipe after it.
        assert_eq!(cells[1], [r"a\\", "b"]);
        // An escaped pipe that ends the last cell is not the row's end.
        let (_, cells) = table_cells(&[r"| a | b\|".to_string()]);
        assert_eq!(cells[0], ["a", r"b\|"]);
    }

    #[test]
    fn an_act_that_was_allowed_and_then_failed_says_both() {
        use super::{ActSays, act_says};
        assert_eq!(act_says(None, "Done"), []);
        assert_eq!(act_says(Some("Allow once"), "Done"), [ActSays::Answered("Allow once")]);
        assert_eq!(act_says(None, "Failed"), [ActSays::Stands("Failed")]);
        for stands in ["Failed", "Working…", "Stopped", "Interrupted"] {
            assert_eq!(
                act_says(Some("Allow once"), stands),
                [ActSays::Answered("Allow once"), ActSays::Stands(stands)],
                "{stands} is hidden behind the answer"
            );
        }
    }

    #[test]
    fn visual_share_popover_prefers_requested_then_active_window_and_maps_scroll_indices() {
        use super::{initial_visual_share_row, visual_share_scroll_child_index};
        use crate::agent::{AgentController, ShareRequest, Turn, TurnState, VisualShareTarget};

        let w1 = VisualShareTarget::Window("0x1".into());
        let w2 = VisualShareTarget::Window("0x2".into());
        let d1 = VisualShareTarget::Display("Virtual-1".into());
        let targets = vec![w1.clone(), w2.clone(), d1.clone()];

        // ADR 0044: with multiple unshared windows and no pending request,
        // highlight the active window (`visual_picker_target`), not row 0.
        let mut snap = AgentController::new(true).render_snapshot();
        snap.visual_picker_target = Some(w2.clone());
        assert_eq!(initial_visual_share_row(&snap, &targets), 1);

        // A pending unshared Requested target takes precedence over the active window.
        snap.state.turns.push(Turn {
            turn: 1,
            message: "check display".into(),
            context: None,
            shares: Vec::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: vec![ShareRequest {
                id: "req-1".into(),
                kind: "display".into(),
                target: Some("Virtual-1".into()),
                label: Some("Virtual-1".into()),
                state: RequestState::Waiting,
                answer: None,
                sending: None,
                error: None,
            }],
            subagents: Vec::new(),
            mode: Some("ask-first".into()),
            answer: String::new(),
            state: TurnState::Working,
            started: Some(10),
            ended: None,
            from_harness: false,
            from_wait: false,
            steered: Vec::new(),
            queued: Vec::new(),
        });
        assert_eq!(initial_visual_share_row(&snap, &targets), 2);

        // Once the requested target is already allowed, fall back to the active window.
        snap.visual_allowances.push(d1);
        assert_eq!(initial_visual_share_row(&snap, &targets), 1);

        // Scroll child index skips section headings for both windows and displays.
        assert_eq!(visual_share_scroll_child_index(2, 0), 1);
        assert_eq!(visual_share_scroll_child_index(2, 1), 2);
        assert_eq!(visual_share_scroll_child_index(2, 2), 4);
        assert_eq!(visual_share_scroll_child_index(0, 0), 1);
    }

    #[test]
    fn docked_ask_hidden_when_picker_or_share_menu_open() {
        use super::docked_ask_visible;
        assert!(docked_ask_visible(false, false));
        assert!(!docked_ask_visible(true, false));
        assert!(!docked_ask_visible(false, true));
        assert!(!docked_ask_visible(true, true));
    }

    #[test]
    fn send_again_is_hidden_while_structured_question_is_pending() {
        use super::can_offer_send_again;
        use crate::agent::PendingQuestionSnapshot;
        use crowbar_ipc::protocol::{RequestQuestion, RequestQuestionOption};

        let mut snap = crate::agent::AgentController::new(true).render_snapshot();
        snap.state.thread = Some("t-1".into());
        snap.state.connected = true;
        snap.state.models_chosen = true;
        assert!(can_offer_send_again(true, &snap));

        snap.pending_question = Some(PendingQuestionSnapshot {
            request_id: "req-q".into(),
            question_index: 0,
            question_count: 1,
            active_question: RequestQuestion {
                id: "q-1".into(),
                header: Some("Choice".into()),
                prompt: "Pick one".into(),
                options: vec![RequestQuestionOption {
                    id: "opt-1".into(),
                    label: "A".into(),
                    description: None,
                    preview: None,
                }],
                multi_select: false,
            },
            selected_options: Vec::new(),
            custom_answer: String::new(),
            collapsed: false,
            can_advance: false,
            is_last_question: true,
            is_complete: false,
            sending: false,
            dismissible: true,
        });
        assert!(!can_offer_send_again(true, &snap));
    }
}
