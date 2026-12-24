// SPDX-License-Identifier: MIT
use super::secret::button;
use super::*;
use crate::drawer::notes::{Seen, Shape};
use crate::drawer::render::notes::{Fields, fields, line};
use std::{cell::Cell, rc::Rc};

const READ_ON: &str = "Read the rest";
const FADE: f32 = 12.;
const PURPOSE: &str = "Later threads in this project can look it up. The Agent waits about 3 minutes for your answer.";

pub(in crate::drawer::render) fn look(seen: Rc<Cell<Seen>>, line: Pixels) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let shown = window.content_mask().bounds.intersect(&bounds);
            if shown.size.height <= px(0.) {
                return;
            }
            let faded = shown.bottom() + px(1.) < bounds.bottom() && shown.size.height >= px(4. * FADE);
            let bottom = shown.bottom() - bounds.top() - px(if faded { FADE } else { 0. });
            let shape = Shape {
                window: window.viewport_size(),
                width: bounds.size.width,
                line,
            };
            let now = seen
                .get()
                .look(shape, bounds.size.height, shown.top() - bounds.top(), bottom);
            if seen.replace(now).all() != now.all() {
                window.request_animation_frame();
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}

pub(in crate::drawer::render) fn read_on(
    surface: &AgentSurface,
    scope: &str,
    p: Palette,
    read: fn(&mut AgentSurface, &mut Window, &mut Context<AgentSurface>),
    cx: &Context<AgentSurface>,
) -> Stateful<Div> {
    let id = format!("{scope}-more");
    let more = button(id.clone(), READ_ON, false, true, p)
        .aria_description("The note can be kept once all of it and its source have been in view.")
        .tab_index(0)
        .child(surface.control(id, false))
        .child(READ_ON);
    activate_button(more, read, cx)
}

pub(super) fn panel(
    surface: &AgentSurface,
    panel: Stateful<Div>,
    available: Pixels,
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
    let parts = Fields {
        form,
        scope: "note-ask",
        fill,
        folders: surface.project_folders(None, cx),
        shortened: false,
        pick: AgentSurface::pick_suggested_kind,
    };
    let gap = px(if short { 6. } else { 12. });
    let body = div()
        .id("note-ask-scroll")
        .aria_description(PURPOSE)
        .w_full()
        .min_h_0()
        .overflow_y_scroll()
        .child(
            div()
                .relative()
                .w_full()
                .px(pad)
                .pb(px(4.))
                .flex()
                .flex_col()
                .gap(gap)
                .child(line(PURPOSE, p.muted, p))
                .children(fields(surface, parts, p, window, cx))
                .child(look(Rc::clone(&form.seen), p.interface.line(18.))),
        );
    let content = div()
        .w_full()
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_hidden()
        .when(needs_room(ask, available, p), |content| content.flex_grow(1.))
        .child(request_details(body, form.scroll.clone(), false, p, None));
    let read = form.seen.get().all();
    let ready = surface.reachable && read && form.draft(cx).checked().is_ok();
    let mut actions = div()
        .occlude()
        .w_full()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(6.))
        .px(pad)
        .py(px(if short { 4. } else { 8. }))
        .children((!read).then(|| read_on(surface, "note-ask", p, AgentSurface::read_suggested_note, cx)));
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
