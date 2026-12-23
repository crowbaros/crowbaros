// SPDX-License-Identifier: MIT
use super::secret::button;
use super::*;
use crate::drawer::render::notes::{Fields, fields, line};

const PURPOSE: &str = "Later threads in this project can look it up.";

pub(super) fn panel(
    surface: &AgentSurface,
    panel: Stateful<Div>,
    available: Pixels,
    scroll: ScrollHandle,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Stateful<Div> {
    let Some(focus) = surface.decision_focus() else {
        return panel;
    };
    let ask = &focus.shown;
    let agent::PendingAskKind::Request { request, sending, .. } = &ask.kind else {
        return panel;
    };
    if ask.collapsed {
        return panel;
    }
    let short = chrome::short_display(window, p);
    let pad = px(if short { 6. } else { 12. });
    let (Some(form), None) = (&focus.note, sending) else {
        let message = if surface.reachable {
            "Waiting for Lever to confirm your answer."
        } else {
            "Reconnecting to Lever…"
        };
        return panel.child(
            line(message, p.muted, p)
                .id("note-ask-status")
                .role(Role::Status)
                .aria_label(message)
                .px(pad)
                .pb(px(8.)),
        );
    };
    let fill = style::block_fill(p);
    let threads = surface.model.read(cx).agent.state().threads().to_vec();
    let parts = Fields {
        form,
        scope: "note-ask",
        fill,
        scroll: &scroll,
        threads: &threads,
        shortened: false,
    };
    let body = div()
        .id("note-ask-scroll")
        .aria_description(PURPOSE)
        .w_full()
        .min_h_0()
        .overflow_y_scroll()
        .px(pad)
        .pb(px(4.))
        .flex()
        .flex_col()
        .gap(px(if short { 6. } else { 12. }))
        .child(line(PURPOSE, p.muted, p))
        .children(fields(surface, &parts, p, window, cx));
    let content = div()
        .w_full()
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_hidden()
        .when(needs_room(ask, available, p), |content| content.flex_grow(1.))
        .child(request_details(body, scroll, false, p, None));
    let ready = surface.reachable && form.draft(cx).checked().is_ok();
    let mut actions = div()
        .occlude()
        .w_full()
        .flex_none()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(6.))
        .px(pad)
        .py(px(if short { 4. } else { 8. }));
    for (label, keep, enabled) in [("Don’t keep", false, surface.reachable), ("Keep note", true, ready)] {
        let id = format!("note-{}:{}", if keep { "keep" } else { "refuse" }, request.id);
        let shown = Arc::clone(ask);
        let choice = button(id.clone(), label, keep, enabled, p)
            .child(surface.control(id, false))
            .child(label);
        let key = if keep {
            DecisionButton::Submit
        } else {
            DecisionButton::Decline
        };
        actions = actions.child(choice.when(enabled, |button| {
            activate_once(
                surface.decision_button(button, key, cx),
                move |this, w, cx| this.answer_suggested_note(&shown, keep, w, cx),
                cx,
            )
        }));
    }
    panel.min_h_0().child(content).child(actions)
}
