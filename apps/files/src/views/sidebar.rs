// SPDX-License-Identifier: MIT
//! Left navigation sidebar: Pinned folders, Home directories, Views (Recents/Trash), Drives,
//! and footer shortcuts/new-folder buttons.

use crate::{
    FilesApp, NewFolder,
    assets::{elide_end, icon},
    state::{Location, Overlay},
};
use crowbar_ui::{TEXT_BODY, TEXT_SUPPORTING, UiPalette};
use gpui::{Context, Div, div, prelude::*, px, rgb};

pub(crate) fn render_sidebar(app: &FilesApp, p: UiPalette, cx: &mut Context<FilesApp>) -> Div {
    let ctrl = &app.controller;
    let highlight = if app.picker.is_some() { p.canvas } else { p.surface };
    let active_loc = ctrl.pane().location.clone();

    let section_header = |label: &'static str, accent: bool| {
        div()
            .px(px(12.))
            .pt(px(14.))
            .pb(px(6.))
            .text_size(p.interface.px(TEXT_SUPPORTING))
            .font_weight(p.interface.emphasis())
            .text_color(rgb(if accent { p.signal_fg() } else { p.muted }))
            .child(label)
    };

    let mut list = div()
        .id("sidebar-scroll")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .pb(px(12.));

    if !ctrl.saved.pinned.is_empty() {
        list = list.child(section_header("Pinned", true));
        for (idx, pin_path) in ctrl.saved.pinned.iter().enumerate() {
            let label = pin_path
                .file_name()
                .and_then(|n| n.to_str())
                .map_or_else(|| pin_path.display().to_string(), String::from);
            let is_active = active_loc == Location::Directory(pin_path.clone());
            let target = pin_path.clone();
            list = list.child(
                div()
                    .id(("pin-item", idx))
                    .mx(px(6.))
                    .px(px(8.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(is_active, |d| d.bg(rgb(highlight)))
                    .hover(move |s| s.bg(rgb(highlight)))
                    .child(icon("pin", if is_active { p.signal_fg() } else { p.muted }, 13.5))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(p.interface.px(TEXT_BODY))
                            .when(is_active, |d| d.font_weight(p.interface.emphasis()))
                            .text_color(rgb(if is_active { p.text } else { p.muted }))
                            .child(label),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.navigate_active(Location::Directory(target.clone()), None, w, cx);
                    })),
            );
        }
    }

    let home_target = ctrl.home.clone();
    list = list.child(
        div()
            .id("sidebar-home-header")
            .px(px(12.))
            .pt(px(14.))
            .pb(px(6.))
            .cursor_pointer()
            .text_size(p.interface.px(TEXT_SUPPORTING))
            .font_weight(p.interface.emphasis())
            .text_color(rgb(p.signal_fg()))
            .hover(move |s| s.text_color(rgb(p.text)))
            .child("Home")
            .on_click(cx.listener(move |this, _, w, cx| {
                this.navigate_active(Location::Directory(home_target.clone()), None, w, cx);
            })),
    );

    for (idx, item) in ctrl.home_dirs.iter().enumerate() {
        let is_active = active_loc == Location::Directory(item.path.clone());
        let target = item.path.clone();
        list = list.child(
            div()
                .id(("home-dir", idx))
                .mx(px(6.))
                .px(px(8.))
                .h(px(28.))
                .flex()
                .items_center()
                .gap(px(9.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(is_active, |d| d.bg(rgb(highlight)))
                .hover(move |s| s.bg(rgb(highlight)))
                .child(icon(item.icon, if is_active { p.signal_fg() } else { p.muted }, 14.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(p.interface.px(TEXT_BODY))
                        .when(is_active, |d| d.font_weight(p.interface.emphasis()))
                        .text_color(rgb(if is_active { p.text } else { p.muted }))
                        .child(elide_end(&item.label, 17)),
                )
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.navigate_active(Location::Directory(target.clone()), None, w, cx);
                })),
        );
    }

    list = list.child(section_header("Views", false));
    let views: [(&'static str, &'static str, Location); 2] = [
        ("Recents", "clock", Location::Recents),
        ("Trash", "trash", Location::Trash),
    ];
    for (idx, (label, ic, target)) in views.into_iter().enumerate() {
        if app.picker.is_some() && target.is_trash() {
            continue;
        }
        let is_active = active_loc == target;
        list = list.child(
            div()
                .id(("view-item", idx))
                .mx(px(6.))
                .px(px(8.))
                .h(px(28.))
                .flex()
                .items_center()
                .gap(px(9.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(is_active, |d| d.bg(rgb(highlight)))
                .hover(move |s| s.bg(rgb(highlight)))
                .child(icon(ic, if is_active { p.signal_fg() } else { p.muted }, 14.))
                .child(
                    div()
                        .flex_1()
                        .text_size(p.interface.px(TEXT_BODY))
                        .when(is_active, |d| d.font_weight(p.interface.emphasis()))
                        .text_color(rgb(if is_active { p.text } else { p.muted }))
                        .child(label),
                )
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.navigate_active(target.clone(), None, w, cx);
                })),
        );
    }

    list = list.child(section_header("Drives", false));
    for (idx, drive) in ctrl.drives.iter().enumerate() {
        let is_active = active_loc == Location::Directory(drive.path.clone());
        let target = drive.path.clone();
        list = list.child(
            div()
                .id(("drive-item", idx))
                .mx(px(6.))
                .px(px(8.))
                .h(px(28.))
                .flex()
                .items_center()
                .gap(px(9.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(is_active, |d| d.bg(rgb(highlight)))
                .hover(move |s| s.bg(rgb(highlight)))
                .child(icon(drive.icon, if is_active { p.signal_fg() } else { p.muted }, 14.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(p.interface.px(TEXT_BODY))
                        .when(is_active, |d| d.font_weight(p.interface.emphasis()))
                        .text_color(rgb(if is_active { p.text } else { p.muted }))
                        .child(drive.label.clone()),
                )
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.navigate_active(Location::Directory(target.clone()), None, w, cx);
                })),
        );
    }

    let help_open = matches!(ctrl.overlay, Some(Overlay::Help));
    div()
        .w(px(if app.picker.is_some() { 172. } else { 204. }))
        .flex_shrink_0()
        .h_full()
        .flex()
        .flex_col()
        .when(app.picker.is_some(), |d| d.bg(rgb(p.surface)))
        .when(app.picker.is_none(), |d| {
            d.bg(rgb(p.canvas)).border_r_1().border_color(rgb(p.line))
        })
        .child(list)
        .when(app.picker.is_none(), |d| {
            d.child(
                div()
                    .h(px(36.))
                    .flex_shrink_0()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .child(
                        div()
                            .id("btn-help")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .when(help_open, |d| d.bg(rgb(p.surface)))
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .child(icon("help", if help_open { p.text } else { p.muted }, 15.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_simple_overlay(Overlay::Help, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("btn-new-folder")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(p.surface)))
                            .child(icon("folder-plus", p.muted, 14.5))
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.on_new_folder(&NewFolder, w, cx);
                            })),
                    ),
            )
        })
}
