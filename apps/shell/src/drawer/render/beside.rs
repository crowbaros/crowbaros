// SPDX-License-Identifier: MIT
use super::*;

fn message(text: String, p: Palette) -> Div {
    div().w_full().flex().justify_end().child(
        div()
            .max_w(relative(0.86))
            .px(px(14.))
            .py(px(9.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(markdown_view::bubble_fill(p)))
            .child(text),
    )
}

fn answer(text: &str, p: Palette) -> Div {
    let mut body = div().w_full().min_w_0().flex().flex_col().gap(px(8.));
    for block in markdown::blocks(text) {
        let row = div().w_full();
        body = body.child(match block {
            markdown::Block::Paragraph(line) => row.child(line.text),
            markdown::Block::Heading { line, .. } => row.font_weight(FontWeight::SEMIBOLD).child(line.text),
            markdown::Block::Quote(line) => row.pl(px(12.)).text_color(rgb(p.muted)).child(line.text),
            markdown::Block::List(items) => row.flex().flex_col().children(items.into_iter().map(|item| {
                div()
                    .pl(px(12. * item.depth as f32))
                    .child(format!("{} {}", item.marker, item.line.text))
            })),
            markdown::Block::Rule => row.h(px(1.)).bg(rgb(style::hairline(p))),
            markdown::Block::Table(rows) => row
                .font_family("IBM Plex Mono")
                .text_size(px(style::SMALL))
                .child(rows.join("\n")),
            markdown::Block::Code { text, .. } => row
                .font_family("IBM Plex Mono")
                .text_size(px(style::SMALL))
                .px(px(12.))
                .py(px(8.))
                .bg(rgb(style::block_fill(p)))
                .rounded(px(style::RADIUS_M))
                .child(text),
        });
    }
    body
}

impl AgentSurface {
    pub(super) fn beside(
        &self,
        controller: &AgentRenderSnapshot,
        parent: &agent::AgentState,
        reading: &super::super::reading::Reading,
        p: Palette,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut body = div()
            .w_full()
            .px(px(style::GUTTER))
            .pt(px(16.))
            .pb(px(24.))
            .flex()
            .flex_col()
            .gap(px(28.))
            .text_size(px(style::BODY))
            .line_height(px(style::BODY_LINE));
        for group in parent.earlier_tasks().chunk_by(|a, b| a.group == b.group) {
            body = body.child(self.review_group(controller, group, p, now, cx));
        }
        for turn in parent.turns() {
            let mut record = div().w_full().flex().flex_col().gap(px(12.));
            let origin = if turn.from_task {
                Some(crowbar_protocol::lever::task_result_heading(&turn.message).to_owned())
            } else if turn.from_harness {
                Some("The Agent went on after a subagent reported".into())
            } else if turn.from_wait {
                Some(wait_came_line(&turn.message))
            } else {
                None
            };
            if let Some(origin) = origin {
                record = record.child(div().text_size(px(style::SMALL)).text_color(rgb(p.muted)).child(origin));
            } else if !turn.message.is_empty() {
                record = record.child(message(turn.message.clone(), p));
            }
            let activity = match &turn.state {
                agent::TurnState::Working
                    if turn
                        .requests
                        .iter()
                        .any(|r| agent::request_view(&turn.state, r) == agent::RequestView::Waiting)
                        || turn
                            .share_requests
                            .iter()
                            .any(|r| agent::share_request_view(&turn.state, r) == agent::RequestView::Waiting) =>
                {
                    Some(("Waiting for you", p.warning()))
                }
                agent::TurnState::Working => Some(("Working…", p.focus)),
                agent::TurnState::Failed(_) => Some(("Failed", p.danger())),
                agent::TurnState::Stopped => Some(("Stopped", p.muted)),
                agent::TurnState::Interrupted => Some(("Interrupted", p.danger())),
                agent::TurnState::Done => None,
            };
            if let Some((label, tone)) = activity {
                record = record.child(div().text_size(px(style::SMALL)).text_color(rgb(tone)).child(label));
            }
            for group in turn.tasks.chunk_by(|a, b| a.group == b.group) {
                record = record.child(self.review_group(controller, group, p, now, cx));
            }
            for part in turn.answer_parts() {
                record = record.child(match part {
                    agent::AnswerPart::Text(text) => answer(text, p),
                    agent::AnswerPart::Steered(steer) => message(steer.text.clone(), p),
                });
            }
            body = body.child(reading.track(turn.turn, record));
        }
        let title = parent
            .title()
            .filter(|s| !s.is_empty())
            .unwrap_or("Parent thread")
            .to_owned();
        let target = parent.thread().unwrap_or_default().to_owned();
        let label = if controller.draft_threads.contains(&target) {
            "Continue draft in parent"
        } else if parent.waiting() {
            "Answer in parent"
        } else {
            "Reply in parent"
        };
        let subtitle = controller.state.task_parent().map_or_else(
            || "Parent thread".to_owned(),
            |link| format!("Parent thread · Turn {}", link.turn),
        );
        let enabled = controller.state.connected() && !controller.state.is_busy();
        let reply = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            if enabled {
                this.action(ThreadAction::Open(target.clone()), w, cx);
                w.focus(&this.input.focus_handle(cx), cx);
            }
        };
        let click = reply.clone();
        div()
            .w(reading.width())
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(style::hairline(p)))
            .child(
                div()
                    .flex_none()
                    .h(px(AGENT_HEADER_HEIGHT))
                    .px(px(style::GUTTER))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(rgb(style::hairline(p)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_ellipsis()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(style::SMALL))
                                    .text_color(rgb(p.muted))
                                    .child(subtitle),
                            ),
                    ),
            )
            .children(self.waiting_reviews(&controller.state, parent.thread(), p, cx))
            .child(
                div()
                    .id("review-parent")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&reading.handle)
                    .child(body),
            )
            .child(
                div().mx(px(style::GUTTER)).mb(px(12.)).mt(px(4.)).flex_none().child(
                    div()
                        .id("review-parent-reply")
                        .relative()
                        .role(Role::Button)
                        .aria_label(format!("{label} · {title}"))
                        .aria_disabled(!enabled)
                        .tab_index(0)
                        .h(px(42.))
                        .rounded(px(style::RADIUS_L))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(style::UI))
                        .font_weight(FontWeight::MEDIUM)
                        .bg(rgb(style::block_fill(p)))
                        .border_1()
                        .border_color(rgb(style::mix(p.canvas, p.line, 0.58)))
                        .focus(move |s| s.border_color(rgb(p.focus)))
                        .when(enabled, |b| {
                            b.cursor_pointer()
                                .hover(move |h| h.bg(rgb(style::hover_fill(p))).border_color(rgb(p.muted)))
                        })
                        .child(icon("new-thread", p.muted, 16.))
                        .child(div().flex_1().child(label))
                        .child(icon("chevron-right", p.muted, 14.))
                        .child(self.control("review-back".into(), false))
                        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                        .on_click(cx.listener(move |this, _, w, cx| click(this, w, cx)))
                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                            cx.stop_propagation();
                            reply(this, w, cx);
                        })),
                ),
            )
    }
}
