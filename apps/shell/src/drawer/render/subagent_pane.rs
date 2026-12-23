// SPDX-License-Identifier: MIT
use super::markdown_view::{answer_blocks_at, message_bubble, said_blocks};
use super::turn::{ActRowScope, SubagentStands, selectable_failure_card, turn_harness_mark};
use super::videos::VideoView;
use super::viewed_images::ViewedRun;
use super::*;
use crate::agent::types::pictures_of_run;

pub(crate) fn subagent_owns_ask(turn: &agent::Turn, sub_id: &str, ask: &agent::PendingAskSnapshot) -> bool {
    match &ask.kind {
        agent::PendingAskKind::Request { request, .. } => request.subagent.as_deref() == Some(sub_id),
        agent::PendingAskKind::QuestionPrompt { .. } | agent::PendingAskKind::Question(_) => turn
            .requests
            .iter()
            .any(|r| r.id == ask.link.request && r.subagent.as_deref() == Some(sub_id)),
        agent::PendingAskKind::Share { .. } => false,
    }
}

pub(super) struct SubagentPane<'a> {
    pub(super) turn: &'a agent::Turn,
    pub(super) subagent: &'a agent::Subagent,
    pub(super) scroll: &'a ScrollHandle,
    pub(super) width: f32,
    pub(super) narrow: bool,
    pub(super) composer_focused: bool,
}

impl AgentSurface {
    pub(super) fn subagent_pane(
        &self,
        controller: &AgentRenderSnapshot,
        pane: SubagentPane<'_>,
        p: Palette,
        now: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let SubagentPane {
            turn,
            subagent: sub,
            scroll,
            width,
            narrow,
            composer_focused,
        } = pane;
        let column = style::column_width(width);
        let inset = style::column_inset(width);
        let room = style::message_room(width, window.viewport_size().height, p);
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
        let status = match stands {
            SubagentStands::Waiting => "Waiting for you".to_string(),
            SubagentStands::Working => sub.started.map_or_else(
                || "Working…".into(),
                |s| format!("Working · {}", agent::format_elapsed(now - s)),
            ),
            SubagentStands::Failed => "Failed".to_string(),
            SubagentStands::Ended => match &sub.state {
                agent::SubagentState::Done => sub
                    .ended
                    .and_then(|ended| agent::format_finished_time(ended, now, crowbar_ui::time_format::current(cx)))
                    .unwrap_or_else(|| "Done".into()),
                other => other.label().to_string(),
            },
        };
        let status_color = match stands {
            SubagentStands::Working => p.focus,
            SubagentStands::Waiting => p.warning(),
            SubagentStands::Failed => p.danger(),
            SubagentStands::Ended => p.muted,
        };
        let harness_icon = turn_harness_mark(&controller.state, controller.state.instances(), turn.turn).map_or_else(
            || icon("robot", p.muted, 15.).into_any_element(),
            |mark| thread_list::harness_icon(&mark, 15., p.canvas, p).into_any_element(),
        );

        let sel = self.selection_render_ctx(&controller.state, scroll, p, cx);
        let mut inner = div()
            .w(px(column))
            .mx_auto()
            .px(px(style::GUTTER))
            .pt(px(12.))
            .pb(px(24.))
            .flex()
            .flex_col()
            .gap(px(10.));

        let sub_turn_state = sub.state.as_turn_state();
        for (msg_ix, msg) in sub.messages.iter().filter(|m| m.role == "prompt").enumerate() {
            if !msg.text.trim().is_empty() {
                inner = inner.child(
                    div()
                        .w_full()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(style::RADIUS_M))
                        .bg(rgb(style::block_fill(p)))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(p.interface.px(style::META))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.muted))
                                .child("Prompt"),
                        )
                        .child(
                            div()
                                .text_size(p.interface.px(style::SMALL))
                                .line_height(p.interface.line(18.))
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
        let videos = VideoView {
            videos: sub.reply_videos(),
            thread: self.connected_thread(&controller.state),
            scroll,
        };
        if !parts.work.is_empty() {
            let mut acts_col = div().w_full().flex().flex_col().gap(px(4.));
            let mut run = Vec::new();
            for (part_ix, part) in parts.work.iter().enumerate() {
                acts_col = acts_col.child(match part {
                    agent::WorkPart::Said(text) => said_blocks(
                        &format!("sub-said-{}-{part_ix}", sub.id),
                        self.reply_part(text, &mut fence, &videos, p, window, cx),
                        p,
                        &self.code_view(cx),
                        &sel,
                    ),
                    agent::WorkPart::Act(act) => match &act.generated_image {
                        Some(card) => {
                            self.generated_image(self.connected_thread(&controller.state), card, scroll, p, window, cx)
                        }
                        None => self.act_row(
                            controller,
                            ActRowScope {
                                turn,
                                subagent: Some(&sub.id),
                                turn_state: &sub_turn_state,
                                focus_composer: !narrow,
                            },
                            act,
                            p,
                            &sel,
                            cx,
                        ),
                    },
                    agent::WorkPart::Steered(steer) => message_bubble(
                        &format!("sub-steer-{}-{part_ix}", sub.id),
                        steer.text.clone(),
                        p,
                        &self.quote_sources(cx),
                        &sel,
                    ),
                });
                if let agent::WorkPart::Act(act) = part {
                    run.push(*act);
                    if matches!(parts.work.get(part_ix + 1), Some(agent::WorkPart::Act(_))) {
                        continue;
                    }
                    let run = ViewedRun {
                        thread: controller.state.thread(),
                        place: format!("{}-{}", turn.turn, sub.id),
                        pictures: pictures_of_run(run.drain(..)),
                    };
                    acts_col = acts_col.children(self.viewed_images_row(&run, scroll, p, window, cx));
                }
            }
            inner = inner.child(acts_col);
        }

        for req in turn
            .requests
            .iter()
            .filter(|r| r.subagent.as_deref() == Some(sub.id.as_str()))
            .filter(|r| {
                !matches!(
                    agent::request_view(&turn.state, r),
                    agent::RequestView::Waiting | agent::RequestView::Sending(_)
                )
            })
        {
            if !super::turn::request_in_act(turn, req) {
                inner = inner.child(self.request_card(&turn.state, req, None, p));
            }
        }

        for (idx, part) in parts.answer.iter().enumerate() {
            if let agent::AnswerPart::Text(text) = part {
                inner = inner.child(answer_blocks_at(
                    &format!("sub-{}-{idx}", sub.id),
                    self.reply_part(text, &mut fence, &videos, p, window, cx),
                    p,
                    style::UI,
                    20.,
                    &self.code_view(cx),
                    &sel,
                ));
            }
        }

        if let agent::SubagentState::Failed(err) = &sub.state {
            inner = inner.child(selectable_failure_card(
                &format!("sub-err-{}", sub.id),
                err.clone(),
                None,
                p,
                &sel,
            ));
        }

        if sub.messages.is_empty() && sub.acts.is_empty() && !matches!(sub.state, agent::SubagentState::Failed(_)) {
            inner = inner.child(
                div()
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(if sub.state.is_working() {
                        "Working…"
                    } else {
                        "No messages recorded."
                    }),
            );
        }

        let make_close = |cx: &mut Context<Self>| {
            div()
                .id("subagent-close")
                .role(Role::Button)
                .aria_label(if narrow { "Back to thread" } else { "Close agent pane" })
                .relative()
                .flex_none()
                .tab_index(0)
                .h(p.grow(style::CONTROL))
                .px(px(if narrow { 8. } else { 6. }))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(transparent_black())
                .focus(style::button_focus(p))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.muted))
                .child(icon(if narrow { "chevron-left" } else { "close" }, p.muted, 14.))
                .when(narrow, |btn| btn.child("Back"))
                .child(self.control("subagent-close".into(), false))
                .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                .on_click(cx.listener(|this, _, w, cx| {
                    this.action(ThreadAction::CloseSubagent, w, cx);
                }))
                .on_action(cx.listener(|this, _: &SendMessage, w, cx| {
                    cx.stop_propagation();
                    this.action(ThreadAction::CloseSubagent, w, cx);
                }))
        };

        let waiting_ask = narrow
            .then_some(controller.pending_ask.as_ref())
            .flatten()
            .filter(|ask| subagent_owns_ask(turn, &sub.id, ask));
        let tiny_request =
            chrome::tiny_display(window, p) && waiting_ask.is_some_and(|ask| ask.private_request().is_some());
        let mut header = div()
            .w_full()
            .flex_none()
            .h(p.grow(if tiny_request { 32. } else { AGENT_HEADER_HEIGHT }))
            .pl(px(inset - if narrow { 8. } else { 0. }))
            .pr(px(inset - if narrow { 0. } else { 8. }))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(rgb(style::mix(p.canvas, p.line, 0.22)));
        if narrow {
            header = header.child(make_close(cx));
        }
        header = header.child(div().flex_none().child(harness_icon)).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("subagent-pane-title")
                        .role(Role::Heading)
                        .aria_label(sub.title.clone())
                        .text_ellipsis()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text))
                        .child(sub.title.clone()),
                )
                .when(!tiny_request, |heading| {
                    heading.child(
                        div()
                            .text_size(p.interface.px(style::META))
                            .text_color(rgb(status_color))
                            .text_ellipsis()
                            .child(status),
                    )
                }),
        );
        if !narrow {
            header = header.child(make_close(cx));
        }

        let fade_top = scroll.offset().y < px(-1.);
        div()
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .when(!narrow, |pane| {
                pane.border_l_1().border_color(rgb(style::mix(p.canvas, p.line, 0.28)))
            })
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("subagent-pane")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .child(inner),
                    )
                    .child(self.subagent_area_tracker())
                    .when(fade_top, |area| area.child(top_fade(p))),
            )
            .when(narrow, |pane| pane.children(self.link_notice(column, p, cx)))
            .when_some(waiting_ask, |pane, ask| {
                if matches!(ask.kind, agent::PendingAskKind::Question(_)) {
                    pane.child(self.composer_area(
                        controller,
                        chrome::ComposerView {
                            layout: chrome::ComposerLayout::Full,
                            column,
                            room,
                            focused: composer_focused,
                            waiting: None,
                            palette: p,
                        },
                        window,
                        cx,
                    ))
                } else {
                    pane.child(
                        div()
                            .w(px(column))
                            .mx_auto()
                            .when_else(
                                tiny_request,
                                |area| area.flex().flex_col().min_h_0().px(px(4.)).pb(px(1.)),
                                |area| area.flex_none().px(px(style::GUTTER)).pb(room.below),
                            )
                            .child(
                                self.pending_ask_panel(controller, ask, p, window, cx)
                                    .debug_selector(|| "subagent-request".into()),
                            ),
                    )
                }
            })
    }
}
