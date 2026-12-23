// SPDX-License-Identifier: MIT

use super::menu;
use crate::{
    FilesApp, NewFolder,
    controller::FilesController,
    focus::ControlFocus,
    state::{FolderChoices, FolderMenu, Location},
};
use crowbar_ui::{Icon, TEXT_SUPPORTING, UiPalette};
use gpui::{Context, Div, Stateful, div, prelude::*, px, rgb};

fn choices_row(
    choices: FolderChoices,
    value: &'static str,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    menu::control(choices.label(), choices.label(), focus, p, cx)
        .aria_value(value)
        .aria_expanded(false)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(p.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(p.muted))
                .child(value)
                .child(p.icon(Icon::ChevronRight, p.muted, 12.)),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.show_folder_choices(choices, cx)))
}

pub(super) fn render(
    ctrl: &FilesController,
    shown: FolderMenu,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let location = &ctrl.pane().location;
    let name = location.name(&ctrl.home);
    let mut card = menu::card("folder-actions", format!("Actions for {name}"), name, focus, p);
    if shown.in_folder {
        card = card.child(
            menu::row("folder-new", "New folder", "Ctrl+Shift+N", focus, p, cx)
                .on_click(cx.listener(|this, _, w, cx| this.on_new_folder(&NewFolder, w, cx))),
        );
        if shown.can_paste {
            card = card.child(
                menu::row("folder-paste", "Paste", "Ctrl+V", focus, p, cx).on_click(cx.listener(|this, _, _, cx| {
                    this.dismiss_overlay(cx);
                    this.paste_into_active(cx);
                })),
            );
        }
        card = card.child(menu::divider(focus, p));
    }
    let view = ctrl.saved.view_mode.label();
    card = card.child(choices_row(FolderChoices::View, view, focus, p, cx));
    if matches!(location, Location::Directory(_)) {
        let field = ctrl.sort_field.label();
        card = card.child(choices_row(FolderChoices::Sort, field, focus, p, cx));
    }
    if location.directory().is_some() {
        card = card.child(
            menu::hidden_switch("folder-hidden", "Show hidden files", ctrl, focus, p, cx)
                .aria_keyshortcuts("Control+H"),
        );
    }
    if shown.in_folder {
        let ask_hint = if ctrl.pane().selected_entries().is_empty() {
            "Ctrl+Shift+A"
        } else {
            ""
        };
        card = card
            .child(menu::divider(focus, p))
            .child(
                menu::row("folder-terminal", "Open terminal here", "Ctrl+Shift+T", focus, p, cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.dismiss_overlay(cx);
                        this.open_terminal_here(cx);
                    },
                )),
            )
            .child(
                menu::row("folder-ask-agent", "Ask Agent", ask_hint, focus, p, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.ask_agent_about_folder(cx))),
            );
    }
    card
}
