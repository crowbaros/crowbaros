// SPDX-License-Identifier: MIT
use super::shares::trusted_share_request_label;
use super::*;
use crowbar_protocol::lever::{SHARE_KIND_DISPLAY, SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW};

struct QuestionDismiss {
    thread: String,
    request: String,
    interactive: bool,
}

struct DockedAskHeader {
    toggle_id: String,
    lead: Option<AnyElement>,
    label: String,
    collapsed: bool,
    collapsed_summary: Option<String>,
    badges: Vec<String>,
    dismiss: Option<QuestionDismiss>,
}

struct DockedChoiceRow<'a> {
    element_id: String,
    tracked_id: String,
    label: String,
    answer_key: &'a str,
    index: usize,
    waiting: bool,
    target: DockedChoiceTarget,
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
        SHARE_KIND_WINDOW => "application",
        SHARE_KIND_DISPLAY => "display",
        SHARE_KIND_USE_WINDOW | SHARE_KIND_USE_DISPLAY => "pointer",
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
    if matches!(
        req.kind.as_str(),
        SHARE_KIND_WINDOW | SHARE_KIND_DISPLAY | SHARE_KIND_USE_WINDOW | SHARE_KIND_USE_DISPLAY
    ) && let Some(lbl) = display_label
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
    pub(super) fn request_card(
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
        use crowbar_protocol::lever::{TOOL_DELEGATE, names_tool};
        let title = req.title.trim().to_ascii_lowercase();
        if title == TOOL_DELEGATE || names_tool(&title, TOOL_DELEGATE) {
            container = container.child(
                div()
                    .id(SharedString::from(format!("delegation-effect-{}", req.id)))
                    .role(Role::Label)
                    .aria_label("A Model can receive the brief and files it reads. You can’t recall them.")
                    .flex_none()
                    .w_full()
                    .text_size(px(style::UI))
                    .line_height(px(19.))
                    .text_color(rgb(p.warning()))
                    .child("A Model can receive the brief and files it reads. You can’t recall them."),
            );
        }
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

    fn docked_ask_header(&self, header: DockedAskHeader, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let DockedAskHeader {
            toggle_id,
            lead,
            label,
            collapsed,
            collapsed_summary,
            badges,
            dismiss,
        } = header;
        let toggle = if collapsed { "Expand" } else { "Collapse" };
        let mut left = div()
            .id(SharedString::from(toggle_id))
            .role(Role::Button)
            .aria_label(format!("{toggle} {label}"))
            .aria_expanded(!collapsed)
            .tab_index(0)
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(move |s| s.border_color(rgb(p.focus)))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::mix(style::block_fill(p), p.text, 0.06))))
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(toggle, p)).into())
            .on_click(cx.listener(|this, _, w, cx| {
                this.cancel_question_auto_advance();
                this.dispatch_intent(AgentIntent::AskToggleCollapsed, w, cx);
            }))
            .on_action(cx.listener(|this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                this.cancel_question_auto_advance();
                this.dispatch_intent(AgentIntent::AskToggleCollapsed, w, cx);
            }))
            .min_h(px(26.))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_none().child(icon(
                if collapsed { "chevron-right" } else { "chevron-down" },
                p.muted,
                14.,
            )))
            .when_some(lead, gpui::ParentElement::child)
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .flex_shrink(1.0)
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
        if let Some(QuestionDismiss {
            thread,
            request,
            interactive,
        }) = dismiss
        {
            let id = format!("pending-question-dismiss:{request}");
            let decline = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                if interactive && this.reachable && this.answering_thread(&thread, cx) {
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
            let click = decline.clone();
            right = right.child(
                div()
                    .id(SharedString::from(id))
                    .flex_none()
                    .h(px(24.))
                    .px(px(6.))
                    .text_color(rgb(p.muted))
                    .text_size(px(style::SMALL))
                    .role(Role::Button)
                    .aria_label("Decline to answer")
                    .aria_disabled(!interactive)
                    .rounded(px(style::RADIUS_S))
                    .border_1()
                    .border_color(transparent_black())
                    .focus(move |s| s.border_color(rgb(p.focus)))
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
                    .child("Decline to answer")
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Send no answer to this request", p)).into())
                    .on_click(cx.listener(move |this, _, w, cx| click(this, w, cx)))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        decline(this, w, cx);
                    })),
            );
        }

        div()
            .id("docked-ask-header")
            .w_full()
            .px(px(12.))
            .py(px(7.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(left)
            .child(right)
    }

    fn docked_choice_row(&self, row: DockedChoiceRow<'_>, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let DockedChoiceRow {
            element_id,
            tracked_id,
            label,
            answer_key,
            index,
            waiting,
            target,
        } = row;
        let answerable = waiting && self.reachable;
        let primary = index == 0;
        let reject = matches!(answer_key, "no" | "never");
        let target_click = target.clone();
        let target_enter = target;

        let mut row_btn = div()
            .id(SharedString::from(element_id))
            .relative()
            .tab_index(0)
            .w_full()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(rgb(style::hairline(p)))
            .when(primary && answerable, |b| {
                b.bg(rgb(style::mix(style::block_fill(p), p.accent, 0.22)))
                    .border_color(rgb(style::accent_ink(p)))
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
                this.cancel_question_auto_advance();
                this.dispatch_intent(target_click.to_intent(), w, cx);
                this.focus_composer(w, cx);
            }))
            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                cx.stop_propagation();
                if !this.reachable || !waiting {
                    return;
                }
                this.cancel_question_auto_advance();
                this.dispatch_intent(target_enter.to_intent(), w, cx);
                this.focus_composer(w, cx);
            }))
    }

    pub(super) fn pending_ask_panel(
        &self,
        controller: &AgentRenderSnapshot,
        ask: &agent::PendingAskSnapshot,
        room: Pixels,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        match &ask.kind {
            agent::PendingAskKind::Question(pq) => {
                let alert = controller.state.error().is_some()
                    || controller.state.missing_model().is_some()
                    || !controller.state.connected();
                let reserved = if alert { 362. } else { 304. };
                let limit = (room - px(reserved)).clamp(px(72.), px(280.));
                self.pending_question_panel(pq, ask.pending_count, limit, p, cx)
            }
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
                        DockedAskHeader {
                            toggle_id: format!("pending-ask-toggle:{}", request.id),
                            lead: Some(lead),
                            label,
                            collapsed: ask.collapsed,
                            collapsed_summary: summary,
                            badges,
                            dismiss: None,
                        },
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
                    let mut choices_col = div().w_full().flex().flex_col().gap(px(6.));
                    for (i, choice) in request.answers.iter().enumerate() {
                        let id = format!("answer:{}:{}", request.id, choice.answer);
                        choices_col = choices_col.child(self.docked_choice_row(
                            DockedChoiceRow {
                                element_id: id.clone(),
                                tracked_id: id,
                                label: choice.label(),
                                answer_key: &choice.answer,
                                index: i,
                                waiting,
                                target: DockedChoiceTarget::Request {
                                    request: request.id.clone(),
                                    answer: choice.answer.clone(),
                                },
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
                        DockedAskHeader {
                            toggle_id: format!("pending-ask-toggle:{}", request.id),
                            lead: Some(lead),
                            label: heading,
                            collapsed: ask.collapsed,
                            collapsed_summary: summary,
                            badges,
                            dismiss: None,
                        },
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

                let mut choices_col = div().w_full().flex().flex_col().gap(px(6.));
                for (i, (answer_key, label)) in choices.iter().enumerate() {
                    let id = format!("share-answer:{}:{answer_key}", request.id);
                    choices_col = choices_col.child(self.docked_choice_row(
                        DockedChoiceRow {
                            element_id: id.clone(),
                            tracked_id: id,
                            label: (*label).to_string(),
                            answer_key,
                            index: i,
                            waiting,
                            target: DockedChoiceTarget::Share {
                                request: request.id.clone(),
                                answer: (*answer_key).to_string(),
                            },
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

    pub(super) fn answer_field(
        input: Entity<composer::Composer>,
        q: &agent::PendingQuestionSnapshot,
        focused: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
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
        div()
            .w_full()
            .p(px(12.))
            .pt(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(!q.active_question.options.is_empty(), |col| {
                col.child(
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
                        .text_size(px(style::UI))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(tone))
                        .child(question_indicator(entered, false, p))
                        .child(label)
                        .cursor_text()
                        .on_click(cx.listener(move |this, _, w, cx| focus_answer(this, w, cx)))
                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                            cx.stop_propagation();
                            focus_answer(this, w, cx);
                        })),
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
                    .min_h(px(36.))
                    .child(input),
            )
    }

    pub(super) fn pending_question_panel(
        &self,
        pq: &agent::PendingQuestionSnapshot,
        pending_count: usize,
        limit: Pixels,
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
            .map_or_else(
                || "Question".into(),
                |topic| {
                    if topic.eq_ignore_ascii_case("question") {
                        "Question".to_string()
                    } else {
                        format!("Question · {topic}")
                    }
                },
            );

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
            thread: pq.thread.clone(),
            request: pq.request_id.clone(),
            interactive,
        });

        let mut panel = div()
            .w_full()
            .rounded_t(px(style::RADIUS_L))
            .bg(rgb(style::block_fill(p)))
            .border_l_1()
            .border_r_1()
            .border_t_1()
            .border_color(transparent_black())
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(self.docked_ask_header(
                DockedAskHeader {
                    toggle_id: format!("pending-question-toggle:{}", pq.request_id),
                    lead: None,
                    label: header_label,
                    collapsed: pq.collapsed,
                    collapsed_summary: Some(q.prompt.clone()),
                    badges,
                    dismiss,
                },
                p,
                cx,
            ));

        if pq.collapsed {
            return panel;
        }

        let mut body = div()
            .id("pending-question-scroll")
            .w_full()
            .max_h(limit)
            .overflow_y_scroll()
            .px(px(12.))
            .pb(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .text_size(px(style::BODY))
                    .line_height(px(style::BODY_LINE))
                    .font_weight(FontWeight::SEMIBOLD)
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
                let owner = pq.thread.clone();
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
                    .line_height(px(18.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(style::UI))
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
                                .font_family("IBM Plex Mono")
                                .text_size(px(style::META))
                                .text_color(rgb(p.muted))
                                .child(format!("Alt+{}", opt_idx + 1)),
                        )
                    });
                let mut text_col = div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(title);
                if let Some(desc) = opt
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != opt.label.trim())
                {
                    text_col = text_col.child(
                        div()
                            .w_full()
                            .text_size(px(style::SMALL))
                            .line_height(px(17.))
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
                    .aria_label(opt.label.clone())
                    .aria_disabled(!interactive)
                    .aria_toggled(if is_selected { Toggled::True } else { Toggled::False })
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

                let select = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                    if !interactive || !this.answering_thread(&owner, cx) {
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
                        this.schedule_question_auto_advance(req_id.clone(), q_id.clone(), cx);
                    }
                    this.focus_composer(w, cx);
                };
                let click = select.clone();
                let row_btn = row_btn
                    .when(interactive, |b| b.tab_index(0))
                    .focus(move |s| s.bg(rgb(style::mix(style::block_fill(p), p.focus, 0.18))))
                    .on_click(cx.listener(move |this, _, w, cx| click(this, w, cx)))
                    .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                        cx.stop_propagation();
                        select(this, w, cx);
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

    pub(super) fn share_request_card(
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
}
