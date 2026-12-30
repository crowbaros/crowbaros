// SPDX-License-Identifier: MIT

use crate::{
    FilesApp,
    fs_model::Entry,
    state::{ClipboardOp, ViewMode},
};
use crowbar_ui::{Icon, UiPalette};
use gpui::{Div, Role, Stateful, Window, div, prelude::*, px, rgb, rgba};
use std::{collections::HashSet, path::Path};

pub(super) struct Selection<'a> {
    keyboard: Option<usize>,
    cut: HashSet<(&'a Path, (u64, u64))>,
    grid: bool,
}

impl<'a> Selection<'a> {
    pub(super) fn new(app: &'a FilesApp, pane: usize, window: &Window) -> Self {
        let ctrl = &app.controller;
        let keyboard = if pane == ctrl.active_pane {
            app.keyboard_entry(window)
        } else {
            None
        };
        let cut = ctrl
            .visible_clipboard()
            .iter()
            .filter(|c| c.op == ClipboardOp::Cut)
            .filter_map(|c| Some((c.path.as_path(), c.identity?)))
            .collect();
        Self {
            keyboard,
            cut,
            grid: ctrl.saved.view_mode == ViewMode::Grid,
        }
    }

    pub(super) fn option(
        &self,
        item: Stateful<Div>,
        entry: &Entry,
        index: usize,
        selected: bool,
        p: UiPalette,
    ) -> Stateful<Div> {
        let name = if entry.name.trim().is_empty() {
            format!("{} with a blank name", entry.kind_label)
        } else {
            entry.name.clone()
        };
        item.role(Role::ListBoxOption)
            .aria_label(name)
            .aria_selected(selected)
            .relative()
            .cursor_pointer()
            .when(!selected, |d| d.hover(move |s| s.bg(rgb(p.surface))))
            .when(selected, |d| {
                d.bg(rgba(p.selection_bg())).child(
                    div()
                        .absolute()
                        .left(px(4.))
                        .top(gpui::relative(0.5))
                        .mt(px(-8.))
                        .w(px(3.))
                        .h(px(16.))
                        .rounded_full()
                        .bg(rgb(crowbar_ui::compact::signal(p))),
                )
            })
            .when(self.keyboard == Some(index), |d| {
                d.aria_active_descendant().child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(4.))
                        .border_2()
                        .border_dashed()
                        .border_color(rgb(p.focus)),
                )
            })
            .when(
                entry
                    .identity
                    .is_some_and(|id| self.cut.contains(&(entry.path.as_path(), id))),
                |d| {
                    let icon = p.icon(Icon::Cut, p.muted, 14.);
                    let item = d.aria_description("Cut");
                    if self.grid {
                        item.child(
                            div()
                                .absolute()
                                .top(px(5.))
                                .right(px(5.))
                                .bg(rgb(p.canvas))
                                .p(px(3.))
                                .rounded(px(4.))
                                .child(icon),
                        )
                    } else {
                        item.child(icon)
                    }
                },
            )
    }
}
