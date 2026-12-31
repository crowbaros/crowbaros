// SPDX-License-Identifier: MIT
mod note;
mod secret;
mod thread_choice;

pub(super) use note::{look, read_on};

use super::shares::{requested_window, trusted_share_request_label};
use super::*;
use crowbar_protocol::lever::{
    SHARE_KIND_DISPLAY, SHARE_KIND_RECORD_DISPLAY, SHARE_KIND_RECORD_SOUND, SHARE_KIND_RECORD_WINDOW,
    SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW, share_kind_is_recording,
};
use std::sync::Arc;

struct QuestionPanel<'a> {
    back: Option<Stateful<Div>>,
    question: &'a agent::PendingQuestionSnapshot,
    pending_count: usize,
    available: Pixels,
}

struct QuestionDismiss {
    request: String,
    interactive: bool,
    short_label: bool,
}

const ASK_TOGGLE_HEIGHT: f32 = 26.;

struct DockedAskHeader {
    back: Option<Stateful<Div>>,
    toggle_id: String,
    lead: AnyElement,
    label: String,
    topic: Option<String>,
    collapsed: bool,
    collapsed_summary: Option<String>,
    badges: Vec<String>,
    dismiss: Option<QuestionDismiss>,
}

struct DockedChoiceRow<'a> {
    id: String,
    label: String,
    answer_key: &'a str,
    shown: &'a Arc<agent::PendingAskSnapshot>,
    index: usize,
    waiting: bool,
    narrow: bool,
    show_shortcuts: bool,
}

pub(super) fn compact_question(available: Pixels, p: Palette) -> bool {
    available < p.grow(320.)
}

pub(super) fn needs_room(ask: &agent::PendingAskSnapshot, available: Pixels, p: Palette) -> bool {
    !ask.collapsed
        && matches!(
            ask.kind,
            agent::PendingAskKind::Request { .. } | agent::PendingAskKind::Share { .. }
        )
        && available < p.grow(if ask.needs_height() { 408. } else { 300. })
}

pub(super) fn is_tight(ask: &agent::PendingAskSnapshot, available: Pixels, p: Palette) -> bool {
    available < p.grow(if ask.needs_height() { 600. } else { 448. })
}

fn brief_choice<'a>(key: &str, label: &'a str) -> &'a str {
    match (key, label) {
        ("once", "Allow once" | "Share once") => "Once",
        ("once", "In this folder") => "This folder",
        ("once" | "elsewhere", "In a project copy") => "Project copy",
        ("once", "Use this turn" | "Allow for this turn") => "This turn",
        ("once", "Allow for this session") => "This session",
        ("cancel", "Cancel turn") => "End turn",
        ("always", "Always allow" | "Allow always") => "Always",
        ("allowance", "Allow in thread") => "In thread",
        ("in-system-copy", "Allow in a system copy" | "In a system copy") => "System copy",
        ("elsewhere", "Allow in separate copies" | "In separate copies") => "In copies",
        ("elsewhere", "Allow in the project folder" | "In the project folder") => "In folder",
        ("elsewhere", "Allow in the shared copy" | "In the shared copy") => "Shared copy",
        ("never", "Never allow" | "Always reject") => "Never",
        _ => label,
    }
}

fn compact_choice<'a>(key: &str, label: &'a str, compact: bool) -> &'a str {
    match (key, label) {
        ("in-system-copy", "Allow in a system copy") if compact => "In a system copy",
        ("elsewhere", "Allow in separate copies") if compact => "In separate copies",
        ("elsewhere", "Allow in the project folder") if compact => "In the project folder",
        ("elsewhere", "Allow in the shared copy") if compact => "In the shared copy",
        _ => label,
    }
}

fn system_copy_option(req: &agent::Request) -> Option<&str> {
    if !req.gives_work() || !req.answers.iter().any(|answer| answer.answer == "in-system-copy") {
        return None;
    }
    req.detail
        .strip_suffix(crowbar_protocol::lever::TaskSystemCopy::PLACEMENT)?
        .strip_suffix("\n\n")
}

fn placement_choice<'a>(request: &agent::Request, key: &str, label: &'a str) -> &'a str {
    match (key, label) {
        ("once", "Allow once") => match request
            .answers
            .iter()
            .find(|a| a.answer == "elsewhere")
            .map(|a| a.name.as_str())
        {
            Some("Allow in separate copies") => "In this folder",
            Some("Allow in the project folder" | "Allow in the shared copy") => "In a project copy",
            _ => "As shown",
        },
        ("elsewhere", "Allow in separate copies") => "In a project copy",
        _ => compact_choice(key, label, true),
    }
}

fn placement_effect<'a>(key: &str, name: &'a str) -> &'a str {
    match (key, name) {
        ("once", "In this folder") => "Edit this folder",
        ("once" | "elsewhere", "In a project copy") => "Edit a project copy",
        ("elsewhere", "In the project folder") => "Edit project folder",
        ("elsewhere", "In the shared copy") => "Edit shared copy",
        ("in-system-copy", "In a system copy") => "Root in a system copy",
        _ => name,
    }
}

fn emphasize_start(text: &str, lead: &str, p: Palette) -> StyledText {
    let style = HighlightStyle {
        color: Some(rgb(p.text).into()),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let heading = (!lead.is_empty() && text.starts_with(lead)).then_some((0..lead.len(), style));
    StyledText::new(text.to_owned()).with_highlights(heading)
}

struct ChoiceColors {
    fill: u32,
    hover: u32,
    name: u32,
    warning: u32,
    note: u32,
    key: u32,
}

fn choice_colors(p: Palette, once: bool) -> ChoiceColors {
    let fill = style::mix(style::block_fill(p), p.text, if once { 0.15 } else { 0.055 });
    let hover = style::mix(fill, p.text, 0.07);
    let ink = |color| crowbar_theme::ensure_contrast(color, hover, 4.5);
    ChoiceColors {
        fill,
        hover,
        name: ink(p.text),
        warning: ink(p.warning()),
        note: ink(p.muted),
        key: crowbar_theme::ensure_contrast(p.muted, p.canvas, 4.5),
    }
}

fn request_kind_label(kind: &str) -> &'static str {
    match kind {
        crowbar_protocol::lever::CHOOSE_ACCESS => "Choose access",
        crowbar_protocol::lever::TOOL_LIST_THREADS => "Search",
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

pub(super) fn ask_border(p: Palette, interactive: bool) -> u32 {
    if interactive {
        style::mix(style::block_fill(p), p.warning(), 0.48)
    } else {
        p.line
    }
}

fn choice_warning(label: &str) -> Option<(&str, &str)> {
    let (choice, warning) = label.trim().split_once('\n')?;
    let (choice, warning) = (choice.trim(), warning.trim());
    (!choice.is_empty() && !warning.is_empty()).then_some((choice, warning))
}

fn warning_in_details(note: &str, compact: bool) -> bool {
    compact || note.contains('\n') || note.chars().count() > 64
}

fn long_choice_name(label: &str, compact: bool) -> bool {
    let name = label.lines().next().unwrap_or_default();
    name.chars().nth(if compact { 24 } else { 64 }).is_some()
}

fn choice_details(label: &str, compact: bool, shortcut: Option<usize>) -> Option<String> {
    if long_choice_name(label, compact) {
        return Some(shortcut.map_or_else(|| label.to_owned(), |key| format!("Alt+{key} · {label}")));
    }
    let (name, warning) = choice_warning(label)?;
    warning_in_details(warning, compact).then(|| format!("{name} — {warning}"))
}

fn permission_label(kind: &str, choice: &agent::types::RequestAnswer) -> String {
    let label = choice.label();
    if choice.answer != "always"
        || !(label.eq_ignore_ascii_case("Always allow") || label.eq_ignore_ascii_case("Allow always"))
    {
        return label;
    }
    let warning = match kind {
        "command" => "Future commands may run without asking.",
        "edit" => "Future edits may happen without asking.",
        _ => "The Agent may do this again without asking.",
    };
    format!("{label}\n{warning}")
}

fn repeated_command(controller: &AgentRenderSnapshot, request: &agent::Request) -> bool {
    if request.detail.trim().is_empty() {
        return false;
    }
    controller
        .state
        .turns()
        .iter()
        .rev()
        .find(|turn| turn.requests.contains(request))
        .is_some_and(|turn| {
            turn.requests.iter().any(|other| {
                other.state == agent::types::RequestState::Answered
                    && other.id != request.id
                    && other.kind == request.kind
                    && other.subagent == request.subagent
                    && other.path == request.path
                    && other.detail == request.detail
            })
        })
}

fn request_details(
    body: Stateful<Div>,
    scroll: ScrollHandle,
    fill: bool,
    p: Palette,
    focus: Option<&DecisionFocus>,
) -> Div {
    controls::scroll_panel(
        body.role(Role::Group)
            .aria_label("Request details")
            .when(fill, Styled::flex_1),
        scroll,
        p.interface.line(20.),
        p,
        focus.map(|focus| &focus.details),
    )
    .when(fill, |panel| panel.flex_1().min_h(p.interface.line(18.)))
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
        SHARE_KIND_WINDOW => "application",
        SHARE_KIND_DISPLAY => "display",
        SHARE_KIND_USE_WINDOW | SHARE_KIND_USE_DISPLAY => "pointer",
        kind if share_kind_is_recording(kind) => "video",
        _ => "clipboard",
    }
}

fn share_request_heading(req: &agent::ShareRequest) -> String {
    if req.is_use() {
        format!("Use {}?", req.kind_label().to_lowercase())
    } else if req.is_recording() {
        format!("Record {}?", req.kind_label().to_lowercase())
    } else {
        format!("Share {}?", req.kind_label().to_lowercase())
    }
}

fn share_request_choices(req: &agent::ShareRequest) -> [(&'static str, &'static str); 3] {
    let once = if req.is_use() {
        "Use this turn"
    } else if req.is_recording() {
        "Record once"
    } else {
        "Share once"
    };
    [("once", once), ("allowance", "Allow in thread"), ("no", "Not now")]
}

fn render_share_prompt_body(
    req: &agent::ShareRequest,
    trusted_label: Option<&str>,
    compact: bool,
    p: Palette,
) -> Stateful<Div> {
    let display_label = trusted_label.or(req.label.as_deref());
    let prompt = req.prompt_copy_with_label(trusted_label);
    let of_a_target = matches!(
        req.kind.as_str(),
        SHARE_KIND_WINDOW | SHARE_KIND_DISPLAY | SHARE_KIND_USE_WINDOW | SHARE_KIND_USE_DISPLAY
    );
    let body = if (of_a_target || req.is_recording())
        && let Some(lbl) = display_label
    {
        let (name, detail) = match lbl.split_once(" — ") {
            Some((n, d)) => (n.trim(), Some(d.trim())),
            None => (lbl.trim(), None),
        };
        let verb = if req.is_use() {
            "The Agent wants to use "
        } else if req.is_recording() {
            "The Agent wants to record "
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
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(20.))
                    .text_color(rgb(p.muted))
                    .when(!compact, |d| d.child(verb))
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child(name.to_string()),
                    ),
            )
            .when_some(detail.filter(|d| !d.is_empty()), |col, path| {
                col.child(
                    div()
                        .debug_selector(|| "window-share-detail".into())
                        .w_full()
                        .text_size(p.interface.px(style::SMALL))
                        .line_height(p.interface.line(18.))
                        .text_color(rgb(p.muted))
                        .child(path.to_string()),
                )
            })
    } else {
        div()
            .w_full()
            .text_size(p.interface.px(style::UI))
            .line_height(p.interface.line(20.))
            .text_color(rgb(p.text))
            .child(prompt.clone())
    };
    body.id(SharedString::from(format!("share-prompt:{}", req.id)))
        .role(Role::Label)
        .aria_label(prompt)
}

fn question_indicator(is_selected: bool, multi: bool, p: Palette) -> Div {
    if multi {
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
    }
}

impl AgentSurface {
    pub(super) fn note_receipt(
        &self,
        controller: &AgentRenderSnapshot,
        turn: &agent::Turn,
        request: &agent::Request,
        p: Palette,
    ) -> Stateful<Div> {
        let mut status = secret::status(request, &agent::request_view(&turn.state, request));
        if controller.project.note_drafts.kept_from(&request.id) {
            status.push_str(". Your version is in Notes.");
        }
        secret::receipt_saying(request, status, p)
    }

    pub(super) fn request_card(
        &self,
        turn_state: &agent::TurnState,
        req: &agent::Request,
        subagent_title: Option<&str>,
        p: Palette,
    ) -> Div {
        let view = agent::request_view(turn_state, req);
        if req.private() {
            return div().w_full().child(secret::receipt(req, &view, p));
        }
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
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_x(px(6.))
                    .gap_y(px(2.))
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        div()
                            .id(SharedString::from(format!("request-heading:{}", req.id)))
                            .role(Role::Label)
                            .aria_label(header.clone())
                            .flex_none()
                            .max_w_full()
                            .text_color(rgb(p.muted))
                            .child(header),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("request-status:{}", req.id)))
                            .role(Role::Label)
                            .aria_label(status.clone())
                            .flex_none()
                            .max_w_full()
                            .text_color(rgb(status_color))
                            .child(status),
                    ),
            );
        card = self.append_request_meta_and_body(card, req, kind, p);
        card
    }

    /// The card for a request for one of the OS actions, or none.
    fn action_request(&self, req: &agent::Request) -> Option<agent::ActionRequest> {
        req.action_card(|id| self.app_names.get(id).cloned())
    }

    fn append_request_meta_and_body<E: ParentElement>(
        &self,
        mut container: E,
        req: &agent::Request,
        heading: &str,
        p: Palette,
    ) -> E {
        let brief = system_copy_option(req);
        if req.gives_work() {
            let warning = if req.title == crowbar_protocol::lever::HANDOFF_TITLE {
                "A Model on the other machine can receive the brief and files it reads there. You can’t recall them."
            } else if brief.is_some() {
                "You can’t recall the brief or files sent to a Model."
            } else {
                "A Model can receive the brief and files it reads. You can’t recall them."
            };
            container = container.child(
                div()
                    .id(SharedString::from(format!("delegation-effect-{}", req.id)))
                    .role(Role::Label)
                    .aria_label(warning)
                    .flex_none()
                    .w_full()
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(19.))
                    .when(brief.is_some(), |d| {
                        d.text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(16.))
                    })
                    .text_color(rgb(p.warning()))
                    .child(warning),
            );
        }
        if let Some(action) = self.action_request(req) {
            container = container.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(19.))
                    .text_color(rgb(p.text))
                    .child(action.heading),
            );
            if !action.fields.is_empty() {
                container = container.child(Self::render_action_fields_box(&action.fields, p));
            } else if action.shows_detail
                && let Some(detail) = Self::render_request_detail_box(req, p)
            {
                container = container.child(detail);
            }
            return container;
        }
        let title = req.title.trim();
        if !title.is_empty()
            && title != heading
            && !title.eq_ignore_ascii_case(request_kind_label(&req.kind))
            && !(req.kind == "plan" && title.eq_ignore_ascii_case("Approve plan"))
            && title != req.detail.trim()
            && Some(title) != req.path.as_deref()
            && title_adds_to_path(title, req.path.as_deref())
        {
            container = container.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(19.))
                    .text_color(rgb(p.text))
                    .child(title.to_string()),
            );
        }
        if let Some(path) = &req.path {
            container = container.child(
                div()
                    .w_full()
                    .min_w_0()
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::SMALL))
                    .line_height(p.mono.line(18.))
                    .text_color(rgb(p.text))
                    .child(display_folder_path(path, self.home.as_deref())),
            );
        }
        if req.kind == "plan" && !req.detail.trim().is_empty() {
            container = container.child(Self::render_plan_card_body(&req.detail, p));
        } else if req.gives_work() || req.asks_to_search() {
            if brief.is_some() {
                let scope = crowbar_protocol::lever::TaskSystemCopy::PLACEMENT;
                container = container.child(
                    div()
                        .id(SharedString::from(format!("system-copy-option:{}", req.id)))
                        .debug_selector(|| "system-copy-option".into())
                        .role(Role::Label)
                        .aria_label(scope)
                        .flex_none()
                        .w_full()
                        .text_size(p.interface.px(style::SMALL))
                        .line_height(p.interface.line(16.))
                        .text_color(rgb(p.text))
                        .child(emphasize_start(scope, "In a system copy", p)),
                );
            }
            container = container.child(Self::render_request_text(req, brief, p));
        } else if let Some(detail) = Self::render_request_detail_box(req, p) {
            container = container.child(detail);
        }
        container
    }

    /// The fields of an action's input, each named, in the box a command
    /// is shown in.
    fn render_action_fields_box(fields: &[agent::ActionField], p: Palette) -> Div {
        let mut box_div = div()
            .flex_none()
            .w_full()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(p.canvas))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.));
        for field in fields {
            let mut value = div().flex_1().min_w_0().flex().flex_col().text_color(rgb(p.text));
            for line in &field.lines {
                value = value.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .font(literal_font(p.mono))
                        .text_size(p.mono.px(style::SMALL))
                        .line_height(p.mono.line(18.))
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
                            .w(p.grow(88.))
                            .text_color(rgb(p.muted))
                            .child(field.label.clone()),
                    )
                    .child(value),
            );
        }
        box_div
    }

    fn render_request_text(req: &agent::Request, brief: Option<&str>, p: Palette) -> Stateful<Div> {
        let detail = SharedString::from(brief.unwrap_or(&req.detail).to_owned());
        let (size, line) = if brief.is_some() {
            (style::SMALL, 16.)
        } else {
            (style::UI, 20.)
        };
        div()
            .id(SharedString::from(format!("request-detail:{}", req.id)))
            .debug_selector(|| "request-detail".into())
            .role(Role::Label)
            .aria_label(detail.clone())
            .flex_none()
            .w_full()
            .px(px(10.))
            .py(px(if brief.is_some() { 6. } else { 8. }))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(p.canvas))
            .text_size(p.interface.px(size))
            .line_height(p.interface.line(line))
            .text_color(rgb(p.text))
            .map(|body| {
                if let Some((start, rest)) = brief.and_then(|text| text.split_once("\n\n")) {
                    let heading = start.lines().next().unwrap_or_default();
                    body.flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .w_full()
                                .text_color(rgb(p.muted))
                                .child(emphasize_start(start, heading, p)),
                        )
                        .child(div().w_full().child(rest.to_owned()))
                } else {
                    body.child(detail)
                }
            })
    }

    fn render_request_detail_box(req: &agent::Request, p: Palette) -> Option<Stateful<Div>> {
        if req.detail.is_empty() {
            return None;
        }
        let container = div()
            .id(SharedString::from(format!("request-detail:{}", req.id)))
            .role(Role::Label)
            .flex_none()
            .w_full()
            .py(px(6.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(p.canvas))
            .overflow_hidden()
            .flex()
            .flex_col()
            .font(literal_font(p.mono))
            .text_size(p.mono.px(style::SMALL))
            .line_height(p.mono.line(18.));
        if req.kind == "command" && req.state == agent::types::RequestState::Waiting {
            return Some(
                container
                    .debug_selector(|| "requested-command".into())
                    .aria_label(req.detail.clone())
                    .px(px(10.))
                    .text_color(rgb(p.text))
                    .child(req.detail.clone()),
            );
        }
        let lines = agent::request_detail_lines(&req.kind, &req.detail);
        if lines.is_empty() {
            return None;
        }
        let mut box_div = container.aria_label(
            lines
                .iter()
                .map(|(_, line)| line.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        );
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
            .flex_none()
            .w_full()
            .px(px(12.))
            .py(px(10.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(p.canvas))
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
                            .text_size(p.interface.px(style::UI))
                            .line_height(p.interface.line(20.))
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
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(20.))
                    .text_color(rgb(p.text))
                    .child((*line).to_string()),
            );
        }
        if raw_lines.len() > MAX_LINES {
            box_div = box_div.child(
                div()
                    .text_size(p.interface.px(style::META))
                    .text_color(rgb(p.muted))
                    .child(format!("… ({} more lines)", raw_lines.len() - MAX_LINES)),
            );
        }
        box_div
    }

    fn docked_ask_header(&self, header: DockedAskHeader, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let DockedAskHeader {
            back,
            toggle_id,
            lead,
            label,
            topic,
            collapsed,
            collapsed_summary,
            badges,
            dismiss,
        } = header;
        let toggle = if collapsed { "Expand" } else { "Collapse" };
        let show_question = !collapsed && crowbar_protocol::lever::gives_work(&label);
        let mut description = format!("{toggle} {label}");
        if let Some(topic) = &topic {
            description.push_str(" · ");
            description.push_str(topic);
        }
        let mut left = div()
            .id(SharedString::from(toggle_id.clone()))
            .relative()
            .child(tracked(&self.frame, toggle_id, false))
            .role(Role::Button)
            .aria_label(description.clone())
            .aria_expanded(!collapsed)
            .tab_index(0)
            .when_some(self.decision_focus(), |d, focus| d.track_focus(&focus.heading))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::mix(style::block_fill(p), p.text, 0.06))))
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(description.clone(), p)).into())
            .map(|button| {
                activate_button(
                    button,
                    |this, w, cx| {
                        this.cancel_question_auto_advance();
                        this.dispatch_intent(AgentIntent::AskToggleCollapsed, w, cx);
                    },
                    cx,
                )
            })
            .min_h(p.grow(ASK_TOGGLE_HEIGHT))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .children(back.is_none().then_some(lead))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .when_else(
                        show_question,
                        |d| d.line_height(p.interface.line(17.)).line_clamp(2),
                        Styled::text_ellipsis,
                    )
                    .flex_shrink(1.0)
                    .text_size(p.interface.px(style::UI))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .child(topic.unwrap_or(label)),
            );
        if collapsed && let Some(summary) = collapsed_summary.filter(|s| !s.trim().is_empty()) {
            left = left
                .child(
                    div()
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child("·"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(p.text))
                        .text_ellipsis()
                        .child(summary),
                );
        }

        left = left.child(disclosure_icon(!collapsed, p.muted).flex_none().ml_auto());
        let mut right = div().flex_none().flex().items_center().gap(px(6.));
        for (index, badge) in badges.into_iter().enumerate() {
            right = right.child(
                div()
                    .id(("ask-badge", index))
                    .role(Role::Status)
                    .aria_label(badge.clone())
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::META))
                    .text_color(rgb(p.muted))
                    .child(badge),
            );
        }
        if let Some(QuestionDismiss {
            request,
            interactive,
            short_label,
        }) = dismiss
        {
            let id = format!("pending-question-dismiss:{request}");
            let decline = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                if this.reachable && this.answering_question(cx) {
                    this.cancel_question_auto_advance();
                    this.dispatch_intent(
                        AgentIntent::QuestionDismiss {
                            request: request.clone(),
                        },
                        w,
                        cx,
                    );
                    this.focus_composer(w, cx);
                }
            };
            right = right.child(
                div()
                    .id(SharedString::from(id))
                    .flex_none()
                    .h(p.grow(24.))
                    .px(px(6.))
                    .text_color(rgb(p.muted))
                    .text_size(p.interface.px(style::SMALL))
                    .role(Role::Button)
                    .aria_label("Decline to answer")
                    .aria_disabled(!interactive)
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(style::button_focus(p))
                    .bg(rgb(style::mix(style::block_fill(p), p.text, 0.045)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(interactive, |d| {
                        d.tab_index(0)
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(style::mix(style::block_fill(p), p.text, 0.08))))
                    })
                    .when(!interactive, |d| d.opacity(0.45))
                    .child(if short_label { "Decline" } else { "Decline to answer" })
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Send no answer to this request", p)).into())
                    .when(interactive, |button| {
                        activate_once(self.decision_button(button, DecisionButton::Decline, cx), decline, cx)
                    }),
            );
        }

        div()
            .id("docked-ask-header")
            .flex_none()
            .w_full()
            .px(px(12.))
            .py(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .children(back.map(|button| button.h(p.grow(ASK_TOGGLE_HEIGHT))))
            .child(left)
            .child(right)
    }

    pub(super) fn choice_ready(&self, index: usize) -> bool {
        self.decision_focus().is_some_and(DecisionFocus::ready) && self.frame.borrow().decision_choices.contains(&index)
    }

    fn docked_choice_row(
        &self,
        row: DockedChoiceRow<'_>,
        compact: bool,
        tight: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let DockedChoiceRow {
            id,
            label,
            answer_key,
            shown,
            index,
            waiting,
            narrow,
            show_shortcuts,
        } = row;
        let answerable = waiting && self.reachable;
        let once = answer_key == "once";
        let placement_request = match &shown.kind {
            agent::PendingAskKind::Request { request, .. } if system_copy_option(request).is_some() => Some(request),
            _ => None,
        };
        let placement = placement_request.is_some();
        let short = compact || placement;
        let shown_label = match placement_request {
            Some(request) => placement_choice(request, answer_key, &label),
            _ => compact_choice(answer_key, &label, short),
        };
        let (name, warning) =
            choice_warning(shown_label).map_or((shown_label, None), |(name, note)| (name, Some(note)));
        let accessible = match (placement, answer_key, label.as_str()) {
            (true, "once", "Allow once") => format!("Allow once · {name}"),
            (true, "elsewhere", "Allow in separate copies") => "Allow in a project copy".to_owned(),
            _ => label.clone(),
        };
        let effect = if placement {
            placement_effect(answer_key, name)
        } else {
            name
        };
        let name = if narrow || placement && compact {
            brief_choice(answer_key, name)
        } else {
            effect
        };
        let long = long_choice_name(shown_label, compact);
        let separate = long || warning.is_some_and(|note| warning_in_details(note, compact));
        let caption = long.then_some(match answer_key {
            "once" | "always" if narrow => "Allow",
            "no" | "never" if narrow => "Reject",
            "once" | "always" => "Allow as shown",
            "no" | "never" => "Reject as shown",
            _ => "Choose",
        });
        let colors = choice_colors(p, once && !placement);
        let quiet = placement && answer_key == "no";
        let shown = Arc::clone(shown);
        let answer = answer_key.to_owned();
        let choose = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            if !waiting || !this.reachable || !this.choice_ready(index) {
                return;
            }
            let Some(ask) = this.answering_ask(&shown.link.thread, cx) else {
                return;
            };
            if !shown.same_request(&ask) || ask.collapsed {
                return;
            }
            let request = ask.link.request;
            let answer = answer.clone();
            let intent = match ask.kind {
                agent::PendingAskKind::Request { sending: None, .. } => AgentIntent::AnswerRequest { request, answer },
                agent::PendingAskKind::Share { sending: None, .. } => AgentIntent::AnswerShare { request, answer },
                _ => return,
            };
            this.cancel_question_auto_advance();
            this.dispatch_intent(intent, w, cx);
            this.focus_composer(w, cx);
        };
        let mut row_btn = div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .when(placement && effect != accessible, |d| {
                d.aria_description(effect.to_owned())
            })
            .aria_label(accessible)
            .aria_disabled(!answerable)
            .relative()
            .when(answerable, |d| {
                self.decision_button(d.tab_index(0), DecisionButton::Choice(index), cx)
            })
            .when(!compact, |d| {
                d.w_full()
                    .min_h(if placement { px(36.) } else { p.grow(36.) })
                    .px(px(10.))
                    .gap(px(8.))
            })
            .when(compact, |d| d.flex_1().min_w_0().flex_col().px(px(4.)).gap(px(2.)))
            .py(px(if short { 4. } else { 6. }))
            .when(placement && !compact, |d| d.py(px(3.)))
            .when(tight, |d| d.p(px(2.)).gap_0())
            .when(narrow, |b| b.py_0().px(px(1.)))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .when(answerable, |b| {
                b.cursor_pointer()
                    .when(!quiet, |d| d.bg(rgb(colors.fill)))
                    .hover(move |s| s.bg(rgb(colors.hover)))
                    .focus(style::button_focus(p))
            })
            .when(!answerable, |b| b.opacity(0.45))
            .flex()
            .items_center()
            .child(
                div()
                    .when(!compact, gpui::Styled::flex_1)
                    .when(compact, Styled::text_center)
                    .when(
                        narrow && caption.unwrap_or(name).chars().count() <= 6,
                        Styled::whitespace_nowrap,
                    )
                    .line_height(p.interface.line(if short { 18. } else { 22. }))
                    .when_some(caption, |text, caption| {
                        text.debug_selector(move || format!("decision-caption:{caption}"))
                    })
                    .min_w_0()
                    .text_size(p.interface.px(if tight {
                        style::SMALL
                    } else if short {
                        style::UI
                    } else {
                        style::BODY
                    }))
                    .font_weight(if once && answerable && !placement {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(rgb(if separate { colors.warning } else { colors.name }))
                    .child(caption.unwrap_or(name).to_owned())
                    .when_some(warning.filter(|_| !separate), |d, note| {
                        d.child(
                            div()
                                .text_size(p.interface.px(style::SMALL))
                                .font_weight(FontWeight::MEDIUM)
                                .line_height(p.interface.line(18.))
                                .text_color(rgb(colors.note))
                                .child(note.to_owned()),
                        )
                    }),
            );

        if index < 9 && answerable {
            row_btn = row_btn.aria_keyshortcuts(format!("Alt+{}", index + 1));
        }
        if !show_shortcuts {
            row_btn = row_btn.min_h(p.grow(24.) + px(2.)).justify_center();
        } else if index < 9 {
            row_btn = row_btn.child(
                div()
                    .flex_none()
                    .when(!answerable, |d| d.opacity(0.))
                    .when(compact, Styled::mt_auto)
                    .whitespace_nowrap()
                    .line_height(p.interface.line(16.))
                    .px(px(5.))
                    .py(px(1.))
                    .when(narrow, |b| b.py_0().px(px(1.)))
                    .rounded(px(4.))
                    .bg(rgb(p.canvas))
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::META))
                    .text_color(rgb(colors.key))
                    .child(format!("Alt+{}", index + 1)),
            );
        }

        let frame = self.frame.clone();
        let visible = canvas(
            move |bounds, window, _| {
                let screen = Bounds::new(Point::default(), window.viewport_size());
                let mask = screen.intersect(&window.content_mask().bounds);
                if !bounds.is_empty() && bounds.is_contained_within(&mask) {
                    let mut frame = frame.borrow_mut();
                    frame.controls.push((id, bounds, false));
                    frame.decision_choices.push(index);
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0();
        activate_once(row_btn.child(visible), choose, cx)
    }

    fn show_window_button(
        &self,
        ask: &Arc<agent::PendingAskSnapshot>,
        target: &agent::controller::ShareableWindow,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = format!("show-window:{}", ask.link.request);
        let hint = "Show this window without sharing it. Press Super+L to return.";
        let button = div()
            .id(SharedString::from(id.clone()))
            .relative()
            .role(Role::Button)
            .aria_label("Show window")
            .aria_description(hint)
            .flex_none()
            .flex()
            .flex_col()
            .items_end()
            .justify_center()
            .min_h(px(style::CONTROL))
            .px(px(7.))
            .border_1()
            .border_color(transparent_black())
            .rounded(px(style::RADIUS_S))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(20.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(style::accent_ink(p)))
            .child("Show window")
            .child(
                div()
                    .debug_selector(|| "window-return-shortcut".into())
                    .text_size(p.interface.px(style::META))
                    .line_height(p.interface.line(18.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(p.muted))
                    .child("Super+L to return"),
            );
        if !self.reachable || !matches!(ask.kind, agent::PendingAskKind::Share { sending: None, .. }) {
            return button.aria_disabled(true).opacity(0.45);
        }
        let button = self
            .decision_button(button, DecisionButton::ShowWindow, cx)
            .tab_index(0)
            .focus(style::button_focus(p))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .child(tracked(&self.frame, id, false));
        let shown = Arc::clone(ask);
        let address = target.id.clone();
        let app_id = target.app_id.clone();
        activate_once(
            button,
            move |this, w, cx| {
                if this.reachable
                    && this
                        .answering_ask(&shown.link.thread, cx)
                        .is_some_and(|current| !current.collapsed && shown.same_request(&current))
                {
                    this.show_personal_window(&address, &app_id, w, cx);
                }
            },
            cx,
        )
    }

    pub(super) fn pending_ask_panel(
        &self,
        controller: &AgentRenderSnapshot,
        ask: &Arc<agent::PendingAskSnapshot>,
        back: Option<Stateful<Div>>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = self.decision_focus().map_or_else(
            || {
                let index = match &ask.kind {
                    agent::PendingAskKind::Question(pq) => pq.question_index,
                    _ => 0,
                };
                ElementId::from(format!("ask:{}:{index}", thread_list::request_control(&ask.link)))
            },
            |focus| ElementId::from(&focus.panel),
        );
        let scroll = window
            .use_keyed_state(key.clone(), cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let available = attachments::decision_height(controller, window, p);
        let minimal = needs_room(ask, available, p);
        let small = window.viewport_size().width < px(320.);
        let narrow = minimal && small;
        let show_shortcuts = available >= p.grow(133.);
        let compact = available < p.grow(620.);
        let tight = is_tight(ask, available, p);
        let (choice_gap, tray_bottom, detail_gap) = if tight {
            (4., 4., 2.)
        } else if compact {
            (6., 6., 4.)
        } else {
            (8., 10., 8.)
        };
        let decision = |interactive| {
            div()
                .id(key.clone())
                .when_some(self.decision_focus(), |d, focus| d.track_focus(&focus.panel))
                .w_full()
                .rounded(px(style::RADIUS_L))
                .border_1()
                .border_color(rgb(ask_border(p, interactive)))
                .bg(rgb(style::block_fill(p)))
                .overflow_hidden()
                .flex()
                .flex_col()
        };
        let choices = || {
            div()
                .w_full()
                .flex()
                .when(!compact, gpui::Styled::flex_col)
                .gap(px(choice_gap))
        };
        let tray = |buttons| {
            div()
                .w_full()
                .flex_none()
                .px(px(if tight { 6. } else { 12. }))
                .pt(px(if compact { 4. } else { 6. }))
                .pb(px(tray_bottom))
                .when(minimal, |d| d.p(px(2.)))
                .when(!show_shortcuts, |d| d.py(px(1.)))
                .child(buttons)
        };
        match &ask.kind {
            agent::PendingAskKind::QuestionPrompt { prompt } => {
                let shown = Arc::clone(ask);
                let ink = crowbar_theme::ensure_contrast(p.warning(), style::block_fill(p), 4.5);
                let name = if ask.pending_count == 1 {
                    "Answer".to_owned()
                } else {
                    format!("Answer 1/{}", ask.pending_count)
                };
                let button = div()
                    .id("answer-question")
                    .relative()
                    .role(Role::Button)
                    .aria_label("Answer question")
                    .aria_description(prompt.clone())
                    .aria_disabled(!self.reachable)
                    .when(self.reachable, |d| {
                        d.tab_index(0)
                            .when_some(self.decision_focus(), |d, focus| d.track_focus(&focus.heading))
                            .focus(style::button_focus(p))
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    })
                    .border_1()
                    .border_color(transparent_black())
                    .rounded(px(style::RADIUS_M))
                    .w_full()
                    .min_h(p.grow(32.))
                    .py(px(4.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(18.))
                    .text_color(rgb(p.text))
                    .child(tracked(&self.frame, "answer-question".into(), false))
                    .child(icon("clock", ink, 15.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when_else(compact, gpui::Styled::text_ellipsis, |d| d.line_clamp(2))
                            .child(crate::drawer::thread_list::one_line(prompt)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(ink))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(disclosure_icon(false, ink).flex_none())
                    .tooltip(move |_, cx| {
                        cx.new(|_| style::Tip::new("Keep this draft and answer the question", p))
                            .into()
                    });
                decision(self.reachable)
                    .p(px(3.))
                    .when(back.is_some(), |d| d.flex_row().items_center())
                    .children(back)
                    .child(activate_once(
                        button.min_w_0(),
                        move |this, w, cx| {
                            if this.reachable
                                && this
                                    .answering_ask(&shown.link.thread, cx)
                                    .is_some_and(|ask| shown.same_request(&ask))
                            {
                                this.dispatch_intent(AgentIntent::AskToggleCollapsed, w, cx);
                            }
                        },
                        cx,
                    ))
            }
            agent::PendingAskKind::Question(question) => self
                .pending_question_panel(
                    QuestionPanel {
                        back,
                        question,
                        pending_count: ask.pending_count,
                        available,
                    },
                    scroll,
                    window,
                    p,
                    cx,
                )
                .id(key)
                .when_some(self.decision_focus(), |d, focus| d.track_focus(&focus.panel)),
            agent::PendingAskKind::Request {
                request,
                subagent_title,
                sending,
            } => {
                let badges = match (self.reachable, sending) {
                    (false, _) => vec!["Paused".into()],
                    (_, Some(_)) if request.private() => vec!["Sending…".into()],
                    (_, Some(status)) => vec![format!("Sending: {status}…")],
                    (_, None) if ask.pending_count > 1 => vec![format!("Ask 1/{}", ask.pending_count)],
                    _ => Vec::new(),
                };
                if request.private() {
                    let label = request_card_heading(request, subagent_title.as_deref(), &request.title, false);
                    let header = self
                        .docked_ask_header(
                            DockedAskHeader {
                                back,
                                toggle_id: format!("pending-ask-toggle:{}", request.id),
                                lead: icon("clock", p.muted, 15.).into_any_element(),
                                label,
                                topic: None,
                                collapsed: ask.collapsed,
                                collapsed_summary: None,
                                badges,
                                dismiss: None,
                            },
                            p,
                            cx,
                        )
                        .when(tight, |d| d.py(px(3.)))
                        .when(chrome::tiny_display(window, p), gpui::Styled::py_0);
                    let panel = decision(false).child(header);
                    return self.private_panel(panel, compact || small, scroll, p, window, cx);
                }
                let waiting = sending.is_none();
                let interactive = self.reachable && waiting;
                if request.chooses_thread() || request.suggests_note() {
                    let ink = if interactive { p.warning() } else { p.muted };
                    let header = DockedAskHeader {
                        back,
                        toggle_id: format!("pending-ask-toggle:{}", request.id),
                        lead: icon("clock", ink, 15.).into_any_element(),
                        label: if request.suggests_note() {
                            request.title.clone()
                        } else {
                            "Read a thread?".into()
                        },
                        topic: None,
                        collapsed: ask.collapsed,
                        collapsed_summary: (!small && !request.suggests_note()).then(|| request.title.clone()),
                        badges,
                        dismiss: None,
                    };
                    let header = self
                        .docked_ask_header(header, p, cx)
                        .when(tight, |d| d.py(px(3.)))
                        .when(chrome::tiny_display(window, p), gpui::Styled::py_0);
                    let panel = decision(interactive).child(header);
                    if request.suggests_note() {
                        return note::panel(self, panel, available, p, window, cx);
                    }
                    return self.thread_choice_panel(panel, available, scroll, p, window, cx);
                }
                let glyph = if request.kind == "command" { "terminal" } else { "clock" };
                let lead = icon(glyph, if interactive { p.warning() } else { p.muted }, 15.).into_any_element();
                let question = match request.kind.as_str() {
                    _ if request.gives_work() || request.asks_to_search() => request.title.trim(),
                    "command" if repeated_command(controller, request) => "Allow the same command?",
                    "command" => "Allow this command?",
                    "edit" => "Allow this edit?",
                    "delete" => "Allow this deletion?",
                    "move" => "Allow this move?",
                    "read" => "Allow reading this file?",
                    "fetch" => "Allow this request?",
                    "plan" => "Approve this plan?",
                    "question" => "Question",
                    crowbar_protocol::lever::CHOOSE_ACCESS => "Choose access",
                    _ => "Allow this action?",
                };
                let label = request_card_heading(request, subagent_title.as_deref(), question, false);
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

                let placement = system_copy_option(request).is_some();
                let mut panel = decision(interactive).child(
                    self.docked_ask_header(
                        DockedAskHeader {
                            back,
                            toggle_id: format!("pending-ask-toggle:{}", request.id),
                            lead,
                            label,
                            topic: (placement && !ask.collapsed && request.subagent.is_none())
                                .then(|| "Delegate once?".to_owned()),
                            collapsed: ask.collapsed,
                            collapsed_summary: summary.filter(|_| !small),
                            badges,
                            dismiss: None,
                        },
                        p,
                        cx,
                    )
                    .when(tight, |d| d.py(px(3.)))
                    .when(minimal || (small && ask.collapsed), |d| d.py_0().px(px(6.)).gap_0()),
                );

                if ask.collapsed {
                    return panel;
                }

                let mut body = div()
                    .id("pending-ask-scroll")
                    .w_full()
                    .max_h(if placement {
                        available
                    } else if request.gives_work() || request.asks_to_search() {
                        px(220.).max(available * 0.5)
                    } else {
                        px(220.)
                    })
                    .overflow_y_scroll()
                    .px(px(12.))
                    .pb(px(if tight || placement { 0. } else { 8. }))
                    .flex()
                    .flex_col()
                    .gap(px(if placement {
                        f32::min(detail_gap, 6.)
                    } else {
                        detail_gap
                    }));
                body = self.append_request_meta_and_body(body, request, question, p);
                let labels = request
                    .answers
                    .iter()
                    .map(|choice| permission_label(&request.kind, choice))
                    .collect::<Vec<_>>();
                for (index, (choice, label)) in request.answers.iter().zip(&labels).enumerate() {
                    let shortcut = (interactive && index < 9).then_some(index + 1);
                    let label = compact_choice(&choice.answer, label, compact);
                    if let Some(details) = choice_details(label, compact, shortcut) {
                        body = body.child(
                            div()
                                .debug_selector(|| "permission-warning".into())
                                .w_full()
                                .flex_none()
                                .flex()
                                .items_start()
                                .gap(px(6.))
                                .child(div().flex_none().pt(px(2.)).child(icon("alert", p.warning(), 14.)))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(p.interface.px(style::SMALL))
                                        .line_height(p.interface.line(18.))
                                        .text_color(rgb(crowbar_theme::ensure_contrast(
                                            p.warning(),
                                            style::block_fill(p),
                                            4.5,
                                        )))
                                        .child(details),
                                ),
                        );
                    }
                }
                panel = panel.child(request_details(body, scroll, minimal, p, self.decision_focus()));

                if !request.answers.is_empty() {
                    let mut choices_col = choices().when(placement && !compact, |d| d.gap(px(6.)));
                    for (i, (choice, label)) in request.answers.iter().zip(labels).enumerate() {
                        let id = format!("answer:{}:{}", request.id, choice.answer);
                        choices_col = choices_col.child(self.docked_choice_row(
                            DockedChoiceRow {
                                id,
                                shown: ask,
                                label,
                                answer_key: &choice.answer,
                                index: i,
                                waiting,
                                narrow,
                                show_shortcuts,
                            },
                            compact,
                            tight,
                            p,
                            cx,
                        ));
                    }
                    panel = panel.child(tray(choices_col));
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
                    badges.push(status.clone());
                } else if ask.pending_count > 1 {
                    badges.push(format!("Ask 1/{}", ask.pending_count));
                }

                let mut panel = decision(interactive).child(
                    self.docked_ask_header(
                        DockedAskHeader {
                            back,
                            toggle_id: format!("pending-ask-toggle:{}", request.id),
                            lead,
                            label: heading,
                            topic: None,
                            collapsed: ask.collapsed,
                            collapsed_summary: summary.filter(|_| !small),
                            badges,
                            dismiss: None,
                        },
                        p,
                        cx,
                    )
                    .when(tight, |d| d.py(px(3.)))
                    .when(minimal || (small && ask.collapsed), |d| d.py_0().px(px(6.)).gap_0()),
                );

                if ask.collapsed {
                    return panel;
                }

                let target = requested_window(controller, request);
                let show = target.filter(|w| w.personal);
                let prompt = render_share_prompt_body(request, trusted_label.as_deref(), show.is_some(), p);
                let mut body = div()
                    .id("pending-ask-scroll")
                    .w_full()
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .px(px(12.))
                    .pb(px(if tight { 0. } else { 8. }))
                    .flex()
                    .flex_col()
                    .gap(px(detail_gap))
                    .child(
                        div()
                            .w_full()
                            .flex_none()
                            .flex()
                            .items_start()
                            .gap(px(6.))
                            .child(prompt.flex_1().min_w_0().min_h(p.grow(24.)))
                            .when_some(show, |row, w| row.child(self.show_window_button(ask, w, p, cx))),
                    );

                if request.is_use() {
                    let scope = if request.kind == SHARE_KIND_USE_DISPLAY {
                        "The Agent can see, click and type in every window on this display."
                    } else if target.is_some_and(agent::controller::ShareableWindow::is_terminal) {
                        "The Agent can read this terminal and run commands."
                    } else {
                        "The Agent can see, click and type in this window."
                    };
                    body = body.child(
                        div()
                            .id("share-use-scope")
                            .w_full()
                            .flex_none()
                            .role(Role::Label)
                            .aria_label(scope)
                            .text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(18.))
                            .text_color(rgb(p.muted))
                            .child(scope),
                    );
                }

                if request.is_recording() {
                    let sound = request.recorded_sound();
                    body = body.child(
                        div()
                            .id("share-recorded-sound")
                            .debug_selector(|| "share-recorded-sound".into())
                            .w_full()
                            .flex_none()
                            .role(Role::Label)
                            .aria_label(sound)
                            .text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(18.))
                            .text_color(rgb(if request.is_heard() { p.text } else { p.muted }))
                            .child(sound),
                    );
                }

                if let Some(err) = request.error.as_deref() {
                    body = body.child(
                        div()
                            .w_full()
                            .text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(18.))
                            .text_color(rgb(p.danger()))
                            .child(err.to_string()),
                    );
                }
                panel = panel.child(request_details(body, scroll, minimal, p, self.decision_focus()));

                let mut choices_col = choices();
                for (i, (answer_key, label)) in share_request_choices(request).iter().enumerate() {
                    let id = format!("share-answer:{}:{answer_key}", request.id);
                    choices_col = choices_col.child(
                        self.docked_choice_row(
                            DockedChoiceRow {
                                id,
                                shown: ask,
                                label: (*label).to_string(),
                                answer_key,
                                index: i,
                                waiting,
                                narrow,
                                show_shortcuts,
                            },
                            compact,
                            tight,
                            p,
                            cx,
                        )
                        .when(tight && !narrow && *answer_key == "allowance", |b| {
                            b.flex_basis(px(30.))
                        }),
                    );
                }
                panel = panel.child(tray(choices_col));
                panel
            }
        }
    }

    pub(super) fn answer_field(
        &self,
        input: Entity<composer::Composer>,
        q: &agent::PendingQuestionSnapshot,
        view: chrome::ComposerView,
        available: Pixels,
        actions: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = view.palette;
        let focused = view.focused && self.reachable;
        let tiny = view.layout == chrome::ComposerLayout::Question;
        let tight = actions.is_some() || available < p.grow(448.);
        let short = available < p.grow(560.);
        let entered = !q.custom_answer.trim().is_empty();
        let label = if entered {
            "Custom answer"
        } else {
            "Or write your own answer"
        };
        let focus_answer = |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            this.cancel_question_auto_advance();
            this.focus_composer(w, cx);
        };
        let tone = if entered { style::accent_ink(p) } else { p.muted };
        let mut other = (!q.active_question.options.is_empty()).then(|| {
            div()
                .id("custom-answer")
                .role(Role::RadioButton)
                .aria_label(label)
                .tab_index(0)
                .rounded(px(style::RADIUS_S))
                .focus(move |s| {
                    s.bg(rgb(style::mix(style::block_fill(p), p.focus, 0.18)))
                        .text_color(rgb(p.text))
                })
                .aria_toggled(if entered { Toggled::True } else { Toggled::False })
                .pl(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(p.interface.px(style::UI))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(tone))
                .child(question_indicator(entered, false, p))
                .when_else(
                    tiny,
                    |b| {
                        b.flex_none()
                            .size(px(26.))
                            .pl_0()
                            .justify_center()
                            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(label, p)).into())
                    },
                    |b| b.child(if tight { "Other answer" } else { label }),
                )
                .cursor_text()
                .map(|button| {
                    activate_button(
                        self.decision_button(button, DecisionButton::CustomAnswer, cx),
                        focus_answer,
                        cx,
                    )
                })
        });
        div()
            .w_full()
            .p(px(12.))
            .pt(px(10.))
            .when(short, |row| row.py(px(6.)))
            .flex()
            .flex_col()
            .gap(px(if short { 4. } else { 8. }))
            .when(tight, |row| row.py_0().px(px(6.)).gap(px(2.)))
            .when(!tiny && (tight || other.is_some()), |col| {
                col.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .children(other.take())
                        .children(actions),
                )
            })
            .when_some(q.input_notice.clone(), |field, notice| {
                field.child(
                    div()
                        .id("answer-input-notice")
                        .role(Role::Status)
                        .aria_label(notice.clone())
                        .text_size(p.interface.px(style::SMALL))
                        .line_height(p.interface.line(16.))
                        .text_color(rgb(p.text))
                        .w_full()
                        .truncate()
                        .child(notice.clone())
                        .tooltip(move |_, cx| cx.new(|_| style::Tip::new(notice.clone(), p)).into()),
                )
            })
            .child(
                div()
                    .w_full()
                    .rounded(px(style::RADIUS_M))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(if focused { p.focus } else { style::hairline(p) }))
                    .px(px(10.))
                    .py(px(6.))
                    .min_h(p.grow(36.))
                    .when(tight, |d| {
                        d.flex()
                            .flex_col()
                            .py_0()
                            .min_h(px(0.))
                            .h(composer::box_height(1, p) + px(2.))
                    })
                    .child(input)
                    .when(tiny, |input| {
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .children(other)
                            .child(input.flex_1().min_w_0().px(px(5.)))
                    }),
            )
    }

    fn pending_question_panel(
        &self,
        QuestionPanel {
            back,
            question: pq,
            pending_count,
            available,
        }: QuestionPanel<'_>,
        scroll: ScrollHandle,
        window: &mut Window,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let tight = available < p.grow(448.);
        let tiny = compact_question(available, p);
        let interactive = self.reachable && !pq.sending;
        let q = &pq.active_question;
        let topic = q
            .header
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("question"))
            .map(str::to_owned);

        let mut badges = Vec::new();
        if !self.reachable {
            badges.push("Paused".to_string());
        } else if pending_count > 1 {
            badges.push(format!("Ask 1/{pending_count}"));
        }
        if pq.question_count > 1 {
            badges.push(format!("{}/{}", pq.question_index + 1, pq.question_count));
        }
        let dismiss = pq.dismissible.then(|| QuestionDismiss {
            request: pq.request_id.clone(),
            interactive,
            short_label: window.viewport_size().width < p.grow(320.),
        });

        let mut panel = div()
            .w_full()
            .rounded_t(px(style::RADIUS_L))
            .bg(rgb(style::block_fill(p)))
            .border_l_1()
            .border_r_1()
            .border_t_1()
            .border_color(rgb(ask_border(p, interactive)))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                self.docked_ask_header(
                    DockedAskHeader {
                        back,
                        toggle_id: format!("pending-question-toggle:{}", pq.request_id),
                        lead: icon("clock", if interactive { p.warning() } else { p.muted }, 15.).into_any_element(),
                        label: "Question".to_string(),
                        topic,
                        collapsed: pq.collapsed,
                        collapsed_summary: pq.collapsed.then(|| crate::drawer::thread_list::one_line(&q.prompt)),
                        badges,
                        dismiss,
                    },
                    p,
                    cx,
                )
                .when(tight, |d| d.py(px(2.)))
                .when(tiny, |d| d.py_0().px(px(4.)).gap(px(4.))),
            );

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
            .gap(px(if tight { 2. } else { 8. }))
            .child(
                div()
                    .id(SharedString::from(format!("pending-question-text:{}", pq.request_id)))
                    .debug_selector(|| "pending-question-text".into())
                    .role(Role::Label)
                    .aria_label(q.prompt.clone())
                    .aria_value(q.prompt.clone())
                    .flex_none()
                    .w_full()
                    .text_size(p.interface.px(if tight { style::UI } else { style::BODY }))
                    .line_height(p.interface.line(if tight { 18. } else { style::BODY_LINE }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .child(q.prompt.clone()),
            );

        if q.multi_select {
            let summary = match pq.selected_options.as_slice() {
                [] => "Choose one or more".to_string(),
                [label] => format!("Selected · {label}"),
                labels => format!("{} selected · {}", labels.len(), labels.join(", ")),
            };
            body = body.child(
                div()
                    .id("question-selection")
                    .role(Role::Status)
                    .aria_label(summary.clone())
                    .flex_none()
                    .w_full()
                    .truncate()
                    .text_size(p.interface.px(style::META))
                    .line_height(p.interface.line(16.))
                    .text_color(rgb(p.muted))
                    .child(summary),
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

                let indicator = question_indicator(is_selected, multi, p);

                let title = div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .line_height(p.interface.line(18.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(p.interface.px(style::UI))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(p.text))
                            .child(opt.label.clone()),
                    )
                    .when(opt_idx < 9 && !pq.sending, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .px(px(4.))
                                .rounded(px(4.))
                                .bg(rgb(p.canvas))
                                .font(literal_font(p.mono))
                                .text_size(p.mono.px(style::META))
                                .text_color(rgb(p.muted))
                                .child(format!("Alt+{}", opt_idx + 1)),
                        )
                    });
                let mut text_col = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(if tiny { 0. } else { 2. }))
                    .child(title);
                if let Some(desc) = opt
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != opt.label.trim())
                {
                    text_col = text_col.child(
                        div()
                            .w_full()
                            .text_size(p.interface.px(style::SMALL))
                            .line_height(p.interface.line(17.))
                            .text_color(rgb(p.muted))
                            .child(desc.to_string()),
                    );
                }

                let row_btn = div()
                    .id(SharedString::from(format!(
                        "pending-question-opt:{}:{}:{}",
                        pq.request_id, pq.question_index, opt_idx
                    )))
                    .role(if multi { Role::CheckBox } else { Role::RadioButton })
                    .when(opt_idx == 0, |option| {
                        option.debug_selector(|| "first-question-option".into())
                    })
                    .aria_label(opt.label.clone())
                    .aria_disabled(!interactive)
                    .aria_toggled(if is_selected { Toggled::True } else { Toggled::False })
                    .w_full()
                    .px(px(8.))
                    .py(px(if tiny {
                        1.
                    } else if tight {
                        3.
                    } else {
                        6.
                    }))
                    .min_h(px(style::CONTROL))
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
                    .child(div().h(p.interface.line(18.)).flex().items_center().child(indicator))
                    .child(text_col);

                let select = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                    if !this.answering_question(cx) {
                        return;
                    }
                    if multi {
                        this.cancel_question_auto_advance();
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
                        this.schedule_question_auto_advance(cx);
                    }
                    this.focus_composer(w, cx);
                };
                let row_btn = row_btn
                    .focus(move |s| s.bg(rgb(style::mix(style::block_fill(p), p.focus, 0.18))))
                    .when(interactive, |b| activate_once(b.tab_index(0), select, cx));

                let row_btn = row_btn.when(interactive, |d| {
                    self.scrolling_decision_button(d.relative(), DecisionButton::Choice(opt_idx), &scroll, window, cx)
                });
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
                                .font(literal_font(p.mono))
                                .text_size(p.mono.px(style::META))
                                .line_height(p.mono.line(16.))
                                .text_color(rgb(p.muted))
                                .child(preview.to_string()),
                        ),
                    );
                }
                opts_col = opts_col.child(opt_block);
            }
            body = body.child(opts_col);
        }

        panel = panel.child(request_details(body, scroll, tiny, p, self.decision_focus()));
        panel
    }

    pub(super) fn share_request_card(turn: &agent::Turn, req: &agent::ShareRequest, p: Palette) -> Stateful<Div> {
        let view = agent::share_request_view(&turn.state, req);
        let heading = match req.kind.as_str() {
            SHARE_KIND_USE_WINDOW => "Window access",
            SHARE_KIND_USE_DISPLAY => "Display access",
            SHARE_KIND_WINDOW => "Window capture",
            SHARE_KIND_DISPLAY => "Display capture",
            SHARE_KIND_RECORD_SOUND => "Desktop sound recording",
            SHARE_KIND_RECORD_WINDOW => "Window recording",
            SHARE_KIND_RECORD_DISPLAY => "Display recording",
            _ => req.kind_label(),
        };
        let status = match view {
            agent::RequestView::Sending(name) | agent::RequestView::Answered(name) => name,
            agent::RequestView::Withdrawn => "Withdrawn".to_string(),
            agent::RequestView::Waiting => "Waiting".to_string(),
        };
        let target = req.recorded_target();
        let label = match &target {
            Some(name) => format!("{heading} · {name} · {status}"),
            None => format!("{heading} · {status}"),
        };
        let mut card = div()
            .id(SharedString::from(format!("share-result:{}:{}", turn.turn, req.id)))
            .role(Role::Group)
            .aria_label(label)
            .w_full()
            .max_w(px(480.))
            .p(px(12.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(style::block_fill(p)))
            .flex()
            .flex_col()
            .gap(px(8.));

        let card_icon = share_request_icon(&req.kind);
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
                            .text_size(p.interface.px(style::UI))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.muted))
                            .child(heading),
                    ),
            )
            .child(
                div()
                    .text_size(p.interface.px(style::META))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .child(status),
            );
        card = card.child(header).when_some(target, |card, name| {
            card.child(
                div()
                    .w_full()
                    .text_size(p.interface.px(style::UI))
                    .text_color(rgb(p.text))
                    .child(name),
            )
        });
        if let Some(err) = req.error.as_deref() {
            card = card.child(
                div()
                    .w_full()
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(18.))
                    .text_color(rgb(p.danger()))
                    .child(err.to_string()),
            );
        }
        card
    }
}

#[cfg(test)]
mod tests {
    use super::{brief_choice, choice_colors, compact_choice, long_choice_name, style};
    use crowbar_theme::contrast_ratio;

    #[test]
    fn each_answer_that_moves_the_work_has_a_name_for_every_width() {
        for label in [
            "Allow in separate copies",
            "Allow in the project folder",
            "Allow in the shared copy",
        ] {
            assert_eq!(compact_choice("elsewhere", label, false), label);
            let compact = compact_choice("elsewhere", label, true);
            assert!(
                label.ends_with(&compact[1..]) && !long_choice_name(compact, true),
                "{compact}"
            );
            for shown in [label, compact] {
                let brief = brief_choice("elsewhere", shown);
                assert!(brief.chars().count() < 12, "{brief}");
            }
        }
    }

    #[test]
    fn one_time_choices_have_a_stronger_neutral_fill_and_all_choices_remain_legible() {
        for (theme, p) in crate::theme::nullkeel_palettes() {
            let once = choice_colors(p, true);
            let other = choice_colors(p, false);
            let panel = style::block_fill(p);
            assert!(
                contrast_ratio(once.fill, panel) > contrast_ratio(other.fill, panel),
                "{theme}"
            );
            for colors in [once, other] {
                assert_ne!(colors.fill, p.accent);
                assert_ne!(colors.fill, p.focus);
                assert!(contrast_ratio(colors.key, p.canvas) >= 4.5, "{theme}");
                for background in [colors.fill, colors.hover] {
                    assert!(contrast_ratio(p.focus, background) >= 3., "{theme}");
                    for ink in [colors.name, colors.warning, colors.note] {
                        let ratio = contrast_ratio(ink, background);
                        assert!(ratio >= 4.5, "{theme} {ink:#08x} on {background:#08x} gives {ratio:.2}");
                    }
                }
            }
        }
    }
}
