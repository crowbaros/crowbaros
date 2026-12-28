// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::lever::{Decision, DecisionTarget, TaskSummary};

fn context(decision: &Decision, controller: &AgentRenderSnapshot) -> String {
    format!(
        "{} · {} · {}",
        rows::decision_context(decision, &controller.project),
        rows::decision_origin(decision),
        decision.consequence(),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RequestLayout {
    InPanel,
    Compact,
    Full,
}

pub(super) fn visited_request(controller: &AgentRenderSnapshot) -> Option<&Decision> {
    let decision = controller.decision.as_ref()?;
    let ask = controller.pending_ask.as_ref()?;
    decision.link.matches_request(&ask.link).then_some(decision)
}

fn request_layout<'a>(
    controller: &'a AgentRenderSnapshot,
    window: &Window,
    p: Palette,
) -> Option<(&'a Decision, RequestLayout)> {
    let decision = visited_request(controller)?;
    let available = attachments::decision_area(controller, window, p);
    let layout = if available < p.grow(240.) {
        RequestLayout::InPanel
    } else if available < p.grow(376.) {
        RequestLayout::Compact
    } else {
        RequestLayout::Full
    };
    Some((decision, layout))
}

pub(super) fn request_space(controller: &AgentRenderSnapshot, window: &Window, p: Palette) -> Pixels {
    let lines = match request_layout(controller, window, p) {
        Some((_, RequestLayout::Full)) => 5.,
        Some((_, RequestLayout::Compact)) => 2.,
        _ => return px(0.),
    };
    p.interface.line(18.) * lines + px(6.)
}

pub(super) fn panel_context(controller: &AgentRenderSnapshot, window: &Window, p: Palette) -> Option<String> {
    let (decision, RequestLayout::InPanel) = request_layout(controller, window, p)? else {
        return None;
    };
    Some(format!(
        "{} · {}",
        decision.reason.label(),
        context(decision, controller)
    ))
}

pub(super) fn request_context(controller: &AgentRenderSnapshot, window: &Window, p: Palette) -> Option<Div> {
    let (decision, layout) = request_layout(controller, window, p)?;
    if layout == RequestLayout::InPanel {
        return None;
    }
    let project = rows::decision_context(decision, &controller.project);
    let source = format!("{} · {}", decision.reason.label(), rows::decision_origin(decision));
    let consequence = decision.consequence();
    let label = format!(
        "{} · {project} · {source} · {consequence}",
        decision.link.target.status()
    );
    let compact = layout == RequestLayout::Compact;
    let heading = if compact {
        format!("{source} · {project}")
    } else {
        source
    };
    Some(
        div()
            .flex_none()
            .px(px(style::GUTTER))
            .py(px(3.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .text_color(rgb(p.muted))
            .child(
                div()
                    .id("request-context")
                    .role(Role::Label)
                    .aria_label(label.clone())
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .when(!compact, |d| {
                        d.child(div().w_full().truncate().text_color(rgb(p.text)).child(project))
                    })
                    .child(div().w_full().truncate().child(heading))
                    .child(
                        div()
                            .w_full()
                            .when_else(compact, gpui::Styled::truncate, |line| {
                                line.whitespace_normal().line_clamp(3)
                            })
                            .child(consequence),
                    )
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new(label.clone(), p)).into()),
            ),
    )
}

impl AgentSurface {
    pub(super) fn task_decision(
        &self,
        rows: tasks::TaskRows<'_>,
        task: &TaskSummary,
        group: bool,
    ) -> Option<Stateful<Div>> {
        let decision = rows.controller.decision.as_ref()?;
        let link = &decision.link;
        if rows.parent.thread() != Some(&link.thread)
            || link.turn != task.turn
            || link.target.group() != Some(task.group.as_str())
            || group != link.target.held()
            || matches!(&link.target, DecisionTarget::Start { task: id, .. } if *id != task.id)
        {
            return None;
        }
        let p = rows.palette;
        let turn = link.turn.max(rows.parent.turns().first()?.turn);
        let (focus, anchor) = self.task_decision_anchor(turn);
        let title = rows::decision_title(decision);
        let context = context(decision, rows.controller);
        Some(
            div()
                .id("task-decision")
                .role(Role::Label)
                .aria_label(format!("{title}, {context}"))
                .when_some(focus, InteractiveElement::track_focus)
                .relative()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .p(px(6.))
                .gap(px(3.))
                .rounded(px(style::RADIUS_S))
                .border_1()
                .border_color(rgb(p.line))
                .focus(style::button_focus(p))
                .text_size(p.interface.px(style::SMALL))
                .line_height(p.interface.line(18.))
                .text_color(rgb(p.muted))
                .whitespace_normal()
                .child(
                    div()
                        .text_color(rgb(p.text))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(context)
                .child(anchor),
        )
    }
}
