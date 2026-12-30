// SPDX-License-Identifier: MIT
use super::markdown_view::answer_blocks;
use super::question_record::{RecordPlace, Settled};
use super::turn::{
    Brief, LiveProgress, SubagentStands, TurnView, WorkScope, has_prose, selectable_failure_card, turn_harness_mark,
    work_end,
};
use super::videos::VideoView;
use super::*;
use crate::agent::controller::BriefPlace;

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
    pub(super) reading: &'a crate::drawer::reading::Reading,
    pub(super) shimmer_phase: Option<f32>,
    pub(super) width: f32,
    pub(super) narrow: bool,
    pub(super) composer_focused: bool,
}

impl AgentSurface {
    fn subagent_timeline(
        &self,
        controller: &AgentRenderSnapshot,
        scope: WorkScope<'_>,
        sub: &agent::Subagent,
        view: &TurnView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (turn, p, sel) = (scope.turn, view.palette, view.sel);
        let live = {
            let rows = self.live_rows().borrow();
            sub.live_footer_without(turn, |act| {
                rows.holds(turn, Some(&sub.id), act) && !controller.expanded_acts.contains(&act.id)
            })
        };
        let timeline = sub.timeline_settled(turn, live.as_ref());
        let latest = live.as_ref().and_then(|footer| footer.act);
        let (timeline, other_commands) = turn.split_unconfirmed(&timeline, latest, Some(&sub.id));
        let work_end = work_end(timeline);
        let videos = VideoView {
            videos: sub.reply_videos(),
            thread: self.connected_thread(&controller.state),
            scroll: &view.reading.handle,
        };
        let receipts = |window: &mut Window, cx: &mut Context<Self>| {
            let place = RecordPlace {
                controller,
                turn_state: &turn.state,
                scroll: &view.reading.handle,
                sel,
                focus_composer: scope.focus_composer,
                names_subagent: false,
                palette: p,
            };
            let mut settled = Settled::default();
            let own = turn.requests.iter().filter(|req| {
                req.subagent.as_deref() == Some(sub.id.as_str())
                    && !matches!(
                        agent::request_view(&turn.state, req),
                        agent::RequestView::Waiting | agent::RequestView::Sending(_)
                    )
                    && !super::turn::request_in_act(turn, req)
            });
            for req in own {
                match self.question_record(req, None, &place, window, cx) {
                    Some(record) => settled.record(record),
                    None => settled.push(self.request_card(&turn.state, req, None, p)),
                }
            }
            settled.finish()
        };
        let mut rows = Vec::new();
        let mut fence = None;
        let mut prose = 0;
        for (index, item) in timeline.iter().enumerate() {
            if index == work_end {
                rows.extend(receipts(window, cx));
            }
            match item {
                agent::TimelineItem::Prompt { message, text } => {
                    fence = None;
                    let brief = Brief {
                        place: BriefPlace::Prompt {
                            subagent: sub.id.clone(),
                            message: *message,
                        },
                        label: if sub.messages.get(*message).is_some_and(|msg| msg.role == "person") {
                            "You"
                        } else {
                            "Prompt"
                        },
                        text,
                        scope: format!("sub-prompt-{}-{message}", sub.id),
                        note: None,
                        focus_composer: scope.focus_composer,
                    };
                    rows.push(self.brief_row(controller, brief, view, window, cx).into_any_element());
                }
                agent::TimelineItem::Prose(text) => {
                    let part = self.reply_part(text, &mut fence, &videos, p, window, cx);
                    let name = format!("sub-{}-{prose}", sub.id);
                    prose += 1;
                    rows.push(answer_blocks(&name, part, p, &self.code_view(cx), sel).into_any_element());
                }
                work => rows.extend(self.work_item(controller, scope, work, view, window, cx)),
            }
        }
        if work_end == timeline.len() {
            rows.extend(receipts(window, cx));
        }
        if let agent::SubagentState::Failed(err) = &sub.state {
            let name = format!("sub-err-{}", sub.id);
            rows.push(selectable_failure_card(&name, err.clone(), None, p, sel).into_any_element());
        }
        if let Some(footer) = live {
            let progress = LiveProgress {
                replying: has_prose(&timeline[work_end..]) && footer.held.is_empty(),
                footer,
                other_commands,
            };
            let room = self
                .live_rows()
                .borrow_mut()
                .room(turn, Some(sub), progress.rows(), progress.replying);
            rows.push(
                self.live_active_footer(controller, scope, (progress, room), view, window, cx)
                    .into_any_element(),
            );
        }
        if rows.is_empty() {
            rows.push(
                div()
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child("No messages recorded.")
                    .into_any_element(),
            );
        }
        rows
    }

    fn subagent_controls(
        &self,
        controller: &AgentRenderSnapshot,
        sub: &agent::Subagent,
        column: f32,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !sub.state.is_working() {
            return None;
        }
        let target = sub.target(controller.state.thread()?);
        let draft = &controller.subagent_draft;
        let reachable = controller.state.configured() && controller.state.connected();
        let controls = sub.controls.as_ref();
        let reason = if !reachable {
            Some("The Agent is disconnected. Controls will return when it reconnects.")
        } else if controls.is_none() {
            Some("This harness hasn’t enabled Stop or messages for this subagent.")
        } else {
            controls.and_then(|c| c.reason.as_deref())
        };
        let mut area = div()
            .w(px(column))
            .mx_auto()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(style::GUTTER))
            .pt(px(10.))
            .pb(px(12.))
            .border_t_1()
            .border_color(rgb(style::mix(p.canvas, p.line, 0.45)));
        if let Some(error) = &draft.error {
            area = area.child(
                div()
                    .id("subagent-control-error")
                    .role(Role::Alert)
                    .aria_label(error.clone())
                    .whitespace_normal()
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.danger()))
                    .child(error.clone()),
            );
        }
        if let Some(reason) = reason {
            area = area.child(
                div()
                    .id("subagent-control-status")
                    .role(Role::Status)
                    .aria_label(reason.to_owned())
                    .whitespace_normal()
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.muted))
                    .child(reason.to_owned()),
            );
        }
        if let Some(input) = self.subagent_input() {
            let focused = input.field.focus_handle(cx).is_focused(window);
            area = area.child(
                div()
                    .relative()
                    .w_full()
                    .h(p.grow(36.))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_M))
                    .border_1()
                    .border_color(rgb(if focused { p.focus } else { p.line }))
                    .flex()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(input.field.clone()))
                    .child(self.control("subagent-message".into(), false)),
            );
        }
        let Some((target, controls)) = target.zip(controls).filter(|_| reachable) else {
            return Some(area);
        };
        if controls.stop || self.subagent_input().is_some() {
            let mut row = div().w_full().flex().items_center().gap(px(8.));
            if controls.stop {
                row = row.child(self.button(
                    "subagent-stop",
                    if draft.stopping { "Stopping…" } else { "Stop" },
                    ThreadAction::StopSubagent(target.clone()),
                    !draft.stopping,
                    p,
                    cx,
                ));
            }
            if self.subagent_input().is_some() {
                row = row.child(div().flex_1()).child(self.primary_button(
                    "subagent-send",
                    if draft.sending.is_some() { "Sending…" } else { "Send" },
                    ThreadAction::MessageSubagent(target),
                    !draft.stopping && draft.sending.is_none() && !draft.text.trim().is_empty(),
                    p,
                    cx,
                ));
            }
            area = area.child(row);
        }
        Some(area)
    }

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
            reading,
            shimmer_phase,
            width,
            narrow,
            composer_focused,
        } = pane;
        let column = style::column_width(width);
        let inset = style::column_inset(width);
        let room = style::message_room(width, window.viewport_size().height, p);
        let scroll = &reading.handle;
        let waits_on_person = turn.open_requests_of(&sub.id).next().is_some();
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
        let view = TurnView {
            reading,
            log_size: controls::log_size(column, window.viewport_size().height, p),
            short: false,
            compact: false,
            now,
            palette: p,
            sel: &sel,
            shimmer_phase,
        };
        let inner = div()
            .w(px(column))
            .mx_auto()
            .px(px(style::GUTTER))
            .pt(px(12.))
            .pb(px(24.))
            .flex()
            .flex_col()
            .child(
                reading.track(
                    turn.turn,
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .children(self.subagent_timeline(
                            controller,
                            WorkScope {
                                turn,
                                subagent: Some(sub),
                                focus_composer: !narrow,
                            },
                            sub,
                            &view,
                            window,
                            cx,
                        )),
                ),
            );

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
                    .children(reading.align())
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
                    .when(fade_top, |area| area.child(self.thread_fade(p, ThreadFade::Top))),
            )
            .when(narrow, |pane| pane.children(self.link_notice(column, p, cx)))
            .when(!tiny_request, |pane| {
                pane.children(self.subagent_controls(controller, sub, column, p, window, cx))
            })
            .when_some(waiting_ask, |pane, ask| {
                if matches!(ask.kind, agent::PendingAskKind::Question(_)) {
                    pane.child(self.composer_area(
                        controller,
                        chrome::ComposerView {
                            layout: chrome::ComposerLayout::Full,
                            back_in_panel: false,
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
                                self.pending_ask_panel(controller, ask, None, p, window, cx)
                                    .debug_selector(|| "subagent-request".into()),
                            ),
                    )
                }
            })
    }
}
