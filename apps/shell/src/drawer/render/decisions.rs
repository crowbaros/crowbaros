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

pub(super) fn request_context(controller: &AgentRenderSnapshot, available: Pixels, p: Palette) -> Option<Div> {
    let decision = controller.decision.as_ref()?;
    let ask = controller.pending_ask.as_ref()?;
    if !decision.link.matches_request(&ask.link) {
        return None;
    }
    let project = rows::decision_context(decision, &controller.project);
    let source = format!("{} · {}", decision.reason.label(), rows::decision_origin(decision));
    let consequence = decision.consequence();
    let label = format!(
        "{} · {project} · {source} · {consequence}",
        decision.link.target.status()
    );
    let compact = available < p.grow(320.);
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
                            .when_else(compact, gpui::Styled::truncate, gpui::Styled::whitespace_normal)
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
