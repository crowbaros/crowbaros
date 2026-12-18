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

pub(super) struct ParentPane<'a> {
    pub(super) parent: &'a std::sync::Arc<agent::AgentState>,
    pub(super) reading: &'a super::super::reading::Reading,
    pub(super) sidebar: bool,
}

impl AgentSurface {
    pub(super) fn beside(
        &self,
        controller: &std::rc::Rc<AgentRenderSnapshot>,
        pane: ParentPane<'_>,
        p: Palette,
        now: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let ParentPane {
            parent,
            reading,
            sidebar,
        } = pane;
        let column = reading.width().min(px(style::COLUMN_MAX));
        let body = {
            let controller = controller.clone();
            let parent = parent.clone();
            reading.rows(self, parent.turns().len(), window, cx, move |surface, range, _, cx| {
                let reading = &surface.scroll.beside;
                let sel = surface.selection_render_ctx(&controller.state, &reading.handle, p, cx);

                let mut body = div()
                    .w(column)
                    .mx_auto()
                    .px(px(style::GUTTER))
                    .pt(px(if range.start == 0 { 4. } else { 28. }))
                    .when(range.end == parent.turns().len(), |body| body.pb(px(24.)))
                    .flex()
                    .flex_col()
                    .gap(px(28.))
                    .text_size(px(style::BODY))
                    .line_height(px(style::BODY_LINE));
                if range.start == 0 {
                    for group in parent.earlier_tasks().chunk_by(|a, b| a.group == b.group) {
                        body = body.child(surface.inline_task_group(&controller, group, p, now, cx));
                    }
                }
                for turn in &parent.turns()[range] {
                    let mut record = div().w_full().flex().flex_col().gap(px(12.));
                    if turn.from_task {
                        record = record
                            .when(parent.turns().first().is_some_and(|t| t.turn != turn.turn), |d| {
                                d.mt(px(-10.))
                            })
                            .child({
                                let mut heading = super::turn::result_heading(&turn.message, p);
                                if let Some(link) = controller.state.visible_parent()
                                    && controller.review_evidence.as_deref().is_some_and(|e| {
                                        e.task == link.task && e.return_turn == Some(turn.turn) && evidence::stale(e)
                                    })
                                {
                                    heading = heading.flex_wrap().child(evidence::stale_note(p));
                                }
                                heading
                            });
                    } else if turn.from_harness {
                        if let Some(heading) = super::turn::harness_heading(&turn.message) {
                            record = record.child(
                                div()
                                    .text_size(px(style::SMALL))
                                    .text_color(rgb(p.muted))
                                    .child(heading),
                            );
                        }
                    } else if turn.from_wait {
                        record = record.child(
                            div()
                                .text_size(px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(wait_came_line(&turn.message)),
                        );
                    } else if !turn.message.is_empty() {
                        record = record.child(message(turn.message.clone(), p));
                    }
                    let activity = match &turn.state {
                        agent::TurnState::Working
                            if turn
                                .requests
                                .iter()
                                .any(|r| agent::request_view(&turn.state, r) == agent::RequestView::Waiting)
                                || turn.share_requests.iter().any(|r| {
                                    agent::share_request_view(&turn.state, r) == agent::RequestView::Waiting
                                }) =>
                        {
                            Some(("Waiting for you", p.warning()))
                        }
                        agent::TurnState::Working if !turn.is_background_compaction() => Some(("Working…", p.focus)),
                        agent::TurnState::Failed(_) if !turn.is_background_compaction() => Some(("Failed", p.danger())),
                        agent::TurnState::Stopped if !turn.is_background_compaction() => Some(("Stopped", p.muted)),
                        agent::TurnState::Interrupted if !turn.is_background_compaction() => {
                            Some(("Interrupted", p.danger()))
                        }
                        _ => None,
                    };
                    if let Some((label, tone)) = activity {
                        record = record.child(div().text_size(px(style::SMALL)).text_color(rgb(tone)).child(label));
                    }
                    let timeline = turn.timeline();
                    if turn.is_background_compaction()
                        && !timeline.iter().any(|item| {
                            matches!(
                                item,
                                agent::TimelineItem::Compaction(_) | agent::TimelineItem::LegacyCompaction(_)
                            )
                        })
                    {
                        record = record.child(super::turn::compaction_row(
                            &agent::compaction_state_for_turn(&turn.state),
                            p,
                        ));
                    }
                    let mut fence = None;
                    for (index, item) in timeline.into_iter().enumerate() {
                        match item {
                            agent::TimelineItem::Compaction(c) => {
                                record = record.child(super::turn::compaction_row(&c.state, p));
                            }
                            agent::TimelineItem::LegacyCompaction(a) => {
                                record = record.child(super::turn::compaction_row(
                                    &agent::compaction_state_for_legacy_act(&turn.state, a),
                                    p,
                                ));
                            }
                            agent::TimelineItem::Prose(text) => {
                                record = record.child(markdown_view::answer_blocks(
                                    &format!("parent-md-{}-{index}", turn.turn),
                                    markdown::answer_part(text, &mut fence),
                                    p,
                                    &surface.code_view(cx),
                                    &sel,
                                ));
                            }
                            agent::TimelineItem::Steer(steer) => {
                                record = record.child(message(steer.text.clone(), p));
                            }
                            agent::TimelineItem::TaskGroup(group) => {
                                record = record.child(surface.inline_task_group(&controller, group, p, now, cx));
                            }
                            agent::TimelineItem::Thought(_)
                            | agent::TimelineItem::WorkBurst { .. }
                            | agent::TimelineItem::Subagent(_) => {}
                        }
                    }
                    body = body.child(reading.track(turn.turn, record));
                }
                body
            })
        };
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
        let folder = parent
            .cwd()
            .filter(|path| !path.is_empty())
            .map(|path| display_folder_path(path, controller.project.browse_home.as_deref()))
            .filter(|path| path != "~");
        let enabled = controller.state.connected() && !controller.state.is_busy();
        let stop = controller
            .state
            .thread()
            .or(controller.active_unsent.as_deref())
            .filter(|_| controller.state.can_stop_parent(parent))
            .map(|child| {
                self.stop_button(
                    Some("Stop all"),
                    "Stop all work in the parent and its attached threads",
                    AgentIntent::StopParent {
                        child: child.to_owned(),
                        parent: target.clone(),
                    },
                    p,
                    cx,
                )
            });
        let reply = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            if enabled {
                this.action(ThreadAction::Open(target.clone()), w, cx);
                this.focus_composer(w, cx);
            }
        };
        let reply_ink = if enabled { style::accent_ink(p) } else { p.muted };
        let click = reply.clone();
        div()
            .w(reading.width())
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(style::mix(p.canvas, p.line, 0.28)))
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .h(px(AGENT_HEADER_HEIGHT))
                    .pl(px(if sidebar {
                        style::column_inset(reading.width().into())
                    } else {
                        8.
                    }))
                    .pr(px(style::GUTTER))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .when(!sidebar, |bar| {
                        bar.child(self.thread_back_button(ThreadAction::List, reading.width() >= px(400.), p, cx))
                    })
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
                            .when_some(folder, |col, path| {
                                col.child(
                                    div()
                                        .font_family("IBM Plex Mono")
                                        .text_size(px(style::META))
                                        .text_color(rgb(p.muted))
                                        .text_ellipsis()
                                        .child(path),
                                )
                            }),
                    )
                    .when(!sidebar, |bar| bar.child(self.new_thread_button(enabled, p, cx))),
            )
            .children(self.waiting_reviews(&controller.state, parent.thread(), reading.width().into(), p, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .children(reading.align())
                    .child(
                        div()
                            .id("review-parent")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&reading.handle)
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .child(body),
                    )
                    .when(reading.fade_top, |area| area.child(top_fade(p)))
                    .mt(px(12.)),
            )
            .child(
                div()
                    .id("review-parent-controls")
                    .role(Role::Group)
                    .aria_label("Parent thread actions")
                    .w(column - px(style::GUTTER * 2.))
                    .mx_auto()
                    .mb(px(12.))
                    .rounded(px(style::RADIUS_L))
                    .bg(rgb(style::block_fill(p)))
                    .mt(px(4.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(stop.is_some(), |row| row.pr(px(8.)))
                    .child(
                        div()
                            .id("review-parent-reply")
                            .flex_1()
                            .min_w_0()
                            .relative()
                            .role(Role::Button)
                            .aria_label(format!("{label} · {title}"))
                            .aria_disabled(!enabled)
                            .when(enabled, |b| b.tab_index(0))
                            .h(px(56.))
                            .rounded(px(style::RADIUS_L))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(style::UI))
                            .font_weight(FontWeight::MEDIUM)
                            .border_1()
                            .border_color(transparent_black())
                            .focus(move |s| s.border_color(rgb(p.focus)))
                            .when(enabled, |b| b.cursor_pointer().hover(move |h| h.bg(rgb(p.elevated()))))
                            .text_color(rgb(reply_ink))
                            .child(icon("reply", reply_ink, 16.))
                            .child(div().min_w_0().text_ellipsis().child(label))
                            .child(self.control("review-back".into(), false))
                            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                            .on_click(cx.listener(move |this, _, w, cx| click(this, w, cx)))
                            .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                cx.stop_propagation();
                                reply(this, w, cx);
                            })),
                    )
                    .children(stop),
            )
    }
}
