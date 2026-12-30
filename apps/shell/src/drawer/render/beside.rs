// SPDX-License-Identifier: MIT
use super::videos::VideoView;
use super::viewed_images::ViewedRun;
use super::*;
use crowbar_protocol::lever::{ForkMessage, ForkPoint, MessageSender};

pub(super) struct ParentPane<'a> {
    pub(super) parent: &'a std::sync::Arc<agent::AgentState>,
    pub(super) reading: &'a super::super::reading::Reading,
    pub(super) sidebar: bool,
    pub(super) below: Pixels,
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
            below,
        } = pane;
        let inset = style::column_inset(reading.width().into());
        let column = px(style::column_width(reading.width().into()));
        let body = {
            let controller = controller.clone();
            let parent = parent.clone();
            reading.rows(self, parent.turns().len(), window, cx, move |surface, range, w, cx| {
                let reading = &surface.scroll.beside;
                let sel = surface
                    .selection_render_ctx(&controller.state, &reading.handle, p, cx)
                    .in_thread(parent.thread(), parent.cwd());

                let message = |scope: &str,
                               text: &str,
                               sender: Option<&MessageSender>,
                               w: &mut Window,
                               cx: &mut Context<Self>| {
                    let bubble =
                        markdown_view::message_bubble(scope, text.to_owned(), p, &surface.quote_sources(cx), &sel);
                    match sender {
                        Some(sender) => div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(surface.sender_heading(scope, sender, &reading.handle, p, w, cx))
                            .child(bubble),
                        None => bubble,
                    }
                };
                let mut body = div()
                    .w(column)
                    .mx_auto()
                    .px(px(style::GUTTER))
                    .pt(px(if range.start == 0 { 4. } else { 28. }))
                    .when(range.end == parent.turns().len(), |body| body.pb(px(24.)))
                    .flex()
                    .flex_col()
                    .gap(px(28.))
                    .text_size(p.interface.px(style::BODY))
                    .line_height(p.interface.line(style::BODY_LINE));
                if range.start == 0 {
                    for group in parent.earlier_tasks().chunk_by(|a, b| a.group == b.group) {
                        body = body.child(surface.inline_task_group(
                            tasks::TaskRows {
                                controller: &controller,
                                parent: &parent,
                                palette: p,
                                now,
                            },
                            group,
                            w,
                            cx,
                        ));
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
                                    && controller.task_evidence.as_deref().is_some_and(|e| {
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
                                    .text_size(p.interface.px(style::SMALL))
                                    .text_color(rgb(p.muted))
                                    .child(heading.to_owned()),
                            );
                        }
                    } else if turn.from_wait {
                        record = record.child(
                            div()
                                .text_size(p.interface.px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(wait_heading(turn, crowbar_ui::time_format::current(cx))),
                        );
                    } else if !turn.message.is_empty() {
                        let scope = format!("parent-user-{}", turn.turn);
                        sel.mark_message(
                            &scope,
                            parent.thread(),
                            ForkPoint {
                                turn: turn.turn,
                                message: ForkMessage::Message,
                            },
                        );
                        record = record.child(message(&scope, &turn.message, turn.sender.as_ref(), w, cx));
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
                        record = record.child(
                            div()
                                .text_size(p.interface.px(style::SMALL))
                                .text_color(rgb(tone))
                                .child(label),
                        );
                    }
                    let timeline = turn.timeline();
                    if turn.is_background_compaction()
                        && !timeline
                            .iter()
                            .any(|item| matches!(item, agent::TimelineItem::Compaction(_)))
                    {
                        record = record.child(super::turn::compaction_row(
                            &agent::compaction_state_for_turn(&turn.state),
                            p,
                        ));
                    }
                    let mut fence = None;
                    let videos = VideoView {
                        videos: turn.reply_videos(),
                        thread: surface.connected_thread(&parent),
                        scroll: &reading.handle,
                    };
                    for (index, item) in timeline.into_iter().enumerate() {
                        match item {
                            agent::TimelineItem::Compaction(c) => {
                                record = record.child(super::turn::compaction_row(&c.state, p));
                            }
                            agent::TimelineItem::Prose(text) => {
                                let scope = format!("parent-md-{}-{index}", turn.turn);
                                sel.mark_message(
                                    &scope,
                                    parent.thread(),
                                    ForkPoint {
                                        turn: turn.turn,
                                        message: ForkMessage::Reply,
                                    },
                                );
                                let part = surface.reply_part(text, &mut fence, &videos, p, w, cx);
                                record = record.child(markdown_view::answer_blocks(
                                    &scope,
                                    part,
                                    p,
                                    &surface.code_view(cx),
                                    &sel,
                                ));
                            }
                            agent::TimelineItem::Told(note) => {
                                let scope = format!("parent-told-{}-{index}", turn.turn);
                                record = record.child(super::turn::note_row(&scope, note, p, &sel));
                            }
                            agent::TimelineItem::Steer(steer) => {
                                let scope = format!("parent-steer-{}-{index}", turn.turn);
                                if let Some(at) = turn.steered.iter().position(|s| std::ptr::eq(s, steer)) {
                                    sel.mark_message(
                                        &scope,
                                        parent.thread(),
                                        ForkPoint {
                                            turn: turn.turn,
                                            message: ForkMessage::Steer(at as u32),
                                        },
                                    );
                                }
                                record = record.child(message(&scope, &steer.text, steer.sender.as_ref(), w, cx));
                            }
                            agent::TimelineItem::TaskGroup(group) => {
                                record = record.child(surface.inline_task_group(
                                    tasks::TaskRows {
                                        controller: &controller,
                                        parent: &parent,
                                        palette: p,
                                        now,
                                    },
                                    group,
                                    w,
                                    cx,
                                ));
                            }
                            agent::TimelineItem::InspectViewer(id, presentation) => {
                                record =
                                    record.child(surface.viewer_offer(id, presentation, &reading.handle, p, w, cx));
                            }
                            agent::TimelineItem::Recording(id, recording) => {
                                record =
                                    record.child(surface.recording_offer(id, &recording, &reading.handle, p, w, cx));
                            }
                            agent::TimelineItem::ThreadSearch(id, title, detail) => {
                                record = record.child(super::turn::search_receipt(id, title, detail, p));
                            }
                            agent::TimelineItem::GeneratedImage(card) => {
                                record = record.child(surface.generated_image(
                                    surface.connected_thread(&parent),
                                    card,
                                    &reading.handle,
                                    p,
                                    w,
                                    cx,
                                ));
                            }
                            agent::TimelineItem::Thought(thought) => {
                                let headline = thought.headline();
                                record = record.child(
                                    div()
                                        .id(SharedString::from(format!("parent-thought:{}", thought.id)))
                                        .role(Role::Label)
                                        .aria_label(headline.clone())
                                        .w_full()
                                        .px(px(4.))
                                        .py(px(2.))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .text_size(p.interface.px(style::SMALL))
                                        .line_height(p.interface.line(18.))
                                        .text_color(rgb(p.muted))
                                        .child(div().flex_none().child(icon("brain", p.muted, 14.)))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(headline),
                                        ),
                                );
                            }
                            agent::TimelineItem::WorkBurst { key, entries } => {
                                let (burst_icon, summary, running) = turn.burst_summary(&entries, None);
                                let summary = div()
                                    .id(SharedString::from(format!("parent-{key}")))
                                    .role(Role::Label)
                                    .aria_label(summary.clone())
                                    .w_full()
                                    .px(px(4.))
                                    .py(px(2.))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .text_size(p.interface.px(style::SMALL))
                                    .line_height(p.interface.line(18.))
                                    .text_color(rgb(p.muted))
                                    .child(div().flex_none().child(icon(burst_icon.asset(), p.muted, 14.)))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(summary),
                                    )
                                    .when(running, |row| {
                                        row.child(div().flex_none().child(style::state_dot(p.focus)))
                                    });
                                let run = ViewedRun {
                                    thread: parent.thread(),
                                    place: format!("parent-{}", turn.turn),
                                    pictures: turn.work_pictures(None, entries.iter().filter_map(|entry| entry.act())),
                                };
                                let row = surface.viewed_images_row(&run, &reading.handle, p, w, cx);
                                record = record.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(summary)
                                        .children(row),
                                );
                            }
                            agent::TimelineItem::Prompt { .. } => {}
                            agent::TimelineItem::Subagent(sub) => {
                                let waits_on_person = turn.requests.iter().any(|r| {
                                    r.subagent.as_deref() == Some(sub.id.as_str())
                                        && matches!(
                                            agent::request_view(&turn.state, r),
                                            agent::RequestView::Waiting | agent::RequestView::Sending(_)
                                        )
                                });
                                let stands = match &sub.state {
                                    _ if waits_on_person => super::turn::SubagentStands::Waiting,
                                    agent::SubagentState::Working => super::turn::SubagentStands::Working,
                                    agent::SubagentState::Failed(_) => super::turn::SubagentStands::Failed,
                                    _ => super::turn::SubagentStands::Ended,
                                };
                                let preview = sub.preview(turn);
                                let is_active = matches!(
                                    stands,
                                    super::turn::SubagentStands::Working | super::turn::SubagentStands::Waiting
                                );
                                let right_text = match stands {
                                    super::turn::SubagentStands::Working | super::turn::SubagentStands::Waiting => {
                                        sub.started.map_or_else(
                                            || "Working".into(),
                                            |began| agent::format_elapsed(now.saturating_sub(began)),
                                        )
                                    }
                                    super::turn::SubagentStands::Failed => "Failed".into(),
                                    super::turn::SubagentStands::Ended => match &sub.state {
                                        agent::SubagentState::Done => sub
                                            .ended
                                            .and_then(|ended| {
                                                agent::format_finished_time(
                                                    ended,
                                                    now,
                                                    crowbar_ui::time_format::current(cx),
                                                )
                                            })
                                            .unwrap_or_else(|| "Done".into()),
                                        other => other.label().into(),
                                    },
                                };
                                let right_color = match stands {
                                    super::turn::SubagentStands::Failed => p.danger(),
                                    _ => p.muted,
                                };
                                let harness_mark =
                                    super::turn::turn_harness_mark(&parent, controller.state.instances(), turn.turn);
                                let harness_icon = harness_mark.as_ref().map_or_else(
                                    || icon("robot", p.muted, 14.).into_any_element(),
                                    |mark| thread_list::harness_icon(mark, 14., p.canvas, p).into_any_element(),
                                );
                                let status_word = match stands {
                                    super::turn::SubagentStands::Waiting => "Waiting for you",
                                    super::turn::SubagentStands::Working => "Working",
                                    _ => sub.state.label(),
                                };
                                let mut aria = match &preview {
                                    Some(text) => format!("{} · {status_word} · {text} · {right_text}", sub.title),
                                    None => format!("{} · {status_word} · {right_text}", sub.title),
                                };
                                if let Some(mark) = harness_mark.as_ref() {
                                    aria.push_str(" · ");
                                    aria.push_str(&mark.name);
                                }
                                let parent_thread = parent.thread().unwrap_or_default().to_owned();
                                let row_enabled = controller.state.connected()
                                    && !controller.state.is_busy()
                                    && !parent_thread.is_empty();
                                let action = ThreadAction::OpenParentSubagent {
                                    parent: parent_thread,
                                    subagent: sub.id.clone(),
                                };
                                let control = format!("parent-subagent:{}", sub.id);
                                let click = action.clone();
                                record = record.child(
                                    div()
                                        .id(SharedString::from(control.clone()))
                                        .role(Role::Button)
                                        .aria_label(aria)
                                        .aria_disabled(!row_enabled)
                                        .relative()
                                        .w_full()
                                        .when(row_enabled, |row| {
                                            row.tab_index(0)
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                                                .focus(style::button_focus(p))
                                        })
                                        .pl(px(4.))
                                        .pr(px(6.))
                                        .py(px(4.))
                                        .rounded(px(style::RADIUS_S))
                                        .border_1()
                                        .border_color(transparent_black())
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .text_size(p.interface.px(style::SMALL))
                                        .line_height(p.interface.line(18.))
                                        .child(div().flex_none().flex().items_center().child(harness_icon))
                                        .child(
                                            div()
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
                                        .when(stands == super::turn::SubagentStands::Waiting, |row| {
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "parent-subagent-waiting:{}",
                                                        sub.id
                                                    )))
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
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("parent-subagent-status:{}", sub.id)))
                                                .role(Role::Label)
                                                .aria_label(right_text.clone())
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .text_size(p.interface.px(style::SMALL))
                                                .text_color(rgb(right_color))
                                                .child(right_text)
                                                .when(is_active, |right| {
                                                    let dot = if stands == super::turn::SubagentStands::Waiting {
                                                        p.warning()
                                                    } else {
                                                        p.focus
                                                    };
                                                    right.child(style::state_dot(dot))
                                                }),
                                        )
                                        .child(tracked(&surface.frame, control, true))
                                        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            if row_enabled {
                                                this.action(click.clone(), w, cx);
                                            }
                                        }))
                                        .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                                            if row_enabled {
                                                cx.stop_propagation();
                                                this.action(action.clone(), w, cx);
                                            }
                                        })),
                                );
                            }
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
                    parent,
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
                    .h(p.grow(AGENT_HEADER_HEIGHT))
                    .pl(px(inset))
                    .pr(px(if sidebar { inset } else { inset - 8. }))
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
                                        .font(literal_font(p.mono))
                                        .text_size(p.mono.px(style::META))
                                        .text_color(rgb(p.muted))
                                        .text_ellipsis()
                                        .child(path),
                                )
                            }),
                    )
                    .when(!sidebar, |bar| bar.child(self.new_thread_button(enabled, false, p, cx))),
            )
            .children(self.waiting_tasks(&controller.state, parent.thread(), reading.width().into(), p, cx))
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
                    .when(reading.fade_top, |area| {
                        area.child(self.thread_fade(p, ThreadFade::Top))
                    })
                    .mt(px(12.)),
            )
            .child(
                div()
                    .id("review-parent-controls")
                    .role(Role::Group)
                    .aria_label("Parent thread actions")
                    .w(column - px(style::GUTTER * 2.))
                    .mx_auto()
                    .mb(below)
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
                            .h(p.grow(56.))
                            .rounded(px(style::RADIUS_L))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(p.interface.px(style::UI))
                            .font_weight(FontWeight::MEDIUM)
                            .border_1()
                            .border_color(transparent_black())
                            .focus(style::button_focus(p))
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
