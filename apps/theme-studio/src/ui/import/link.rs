// SPDX-License-Identifier: MIT

use super::{Action, BUTTON, Command, Key, Studio, page, progress};
use crate::ui::controls::{Control, Look, quiet, text_field};
use crowbar_ui::scroll;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};

pub(super) const BACK: Key = Key::ImportStep(Command::Fetch);

pub(super) fn field(w: &mut Window, cx: &mut Context<Studio>) -> (Entity<InputState>, Subscription) {
    let address = cx.new(|cx| {
        InputState::new(w, cx)
            .placeholder("themes.omarchy.org/themes/…")
            .validate(|text, _| text.len() <= 320)
    });
    let typing = cx.subscribe_in(&address, w, |s, _, event, w, cx| match event {
        InputEvent::PressEnter { .. } => s.execute(Action::ImportStep(Command::Fetch), w, cx),
        InputEvent::Change => {
            s.quiet();
            cx.notify();
        }
        _ => (),
    });
    (address, typing)
}

pub(super) fn focus(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    if let Some(page) = page(s) {
        page.address.read(cx).focus_handle(cx).focus(w, cx);
    }
}

pub(super) fn view(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let Some(page) = page(s) else { return div() };
    let address = page.address.clone();
    let fetching = page.is_fetching();
    let focused = address.read(cx).focus_handle(cx).is_focused(w);
    let empty = address.read(cx).value().trim().is_empty();
    let import = Control::text(BACK, "Import", Action::ImportStep(Command::Fetch))
        .look(Look::Primary)
        .enabled(!empty && !fetching)
        .follow();
    let field = text_field(&address, p, w, cx)
        .aria_label("Link or theme name")
        .disabled(fetching);
    let help = |text| quiet(p, text);
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child("Link or theme name")
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(scroll::target(div().flex_1().min_w_0().child(field), focused))
                        .child(import.draw(&mut s.controls, p, w, cx).min_w(p.grow(BUTTON))),
                ),
        )
        .map(|d| match progress(s, 8., w, cx) {
            Some(progress) => d.child(progress.pt(px(8.))),
            None => d
                .child(help(
                    "Paste a page from themes.omarchy.org or a public GitHub repository, or type the name of a marketplace theme.",
                ))
                .child(help(
                    "Pages and names are looked up at themes.omarchy.org. The theme comes from GitHub into your library.",
                )),
        })
}
