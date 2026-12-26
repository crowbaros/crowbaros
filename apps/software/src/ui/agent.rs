// SPDX-License-Identifier: MIT

use super::parts::{actions, message, muted, panel, prose, stack, text};
use super::view::{MAIN, View};
use crowbar_ui::Icon;
use crowbaros_software::model::agent::{Found, offer};
use crowbaros_software::model::page::Look;
use gpui::{App, Div, Role, Stateful, Window, div, prelude::*, px};

const THREAD: &str = "open-the-thread";
const AGAIN: &str = "ask-again";
const WORDS_WIDTH: f32 = 230.;

pub(super) fn ask(view: &View<'_>, name: &str, or_else: Option<Stateful<Div>>, w: &Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let offer = offer(name, view.opened.asked.get(name), view.shelf);
    let button = if offer.button.look == Look::Primary {
        pen.marked_button(MAIN, Icon::Robot, &offer.button, w, cx)
    } else {
        pen.button(AGAIN, &offer.button, w, cx)
    };
    let said = offer.said.map(|(words, is_problem)| {
        let role = if is_problem { Role::Alert } else { Role::Status };
        prose(pen.p).child(muted("agent-said", role, words, pen.p))
    });
    stack(12.)
        .child(actions().child(button).children(or_else))
        .children(said)
}

pub(super) fn found(view: &View<'_>, found: Found, w: &Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let open = pen
        .link(THREAD, &found.open.label, found.open.name, found.open.act, w, cx)
        .self_start();
    let said = message(
        (Icon::Robot, pen.agent, 24.),
        text("found-title", Role::Heading, found.title),
        text("found-words", Role::Label, found.words),
        p,
    );
    let beside = div().flex().flex_wrap().justify_between().gap(px(12.));
    panel(p).child(
        beside
            .child(said.flex_1().min_w(p.grow(WORDS_WIDTH)))
            .child(open.flex_none()),
    )
}
