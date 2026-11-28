// SPDX-License-Identifier: MIT
//! Top header bar: path/search prompt, navigation history buttons, breadcrumbs, drag region,
//! and view/sort/inspector controls.

use crate::{
    FilesApp, FocusPath, GoBack, GoForward, PromptCancel, PromptSubmit,
    assets::icon,
    fs_model,
    state::{Location, Overlay, PromptMode},
    theme::{FONT_MONO, FONT_UI, Palette, TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING},
};
use gpui::{AnyElement, Context, Div, FontWeight, MouseButton, div, prelude::*, px, rgb};

pub fn render_header(app: &FilesApp, p: Palette, cx: &mut Context<FilesApp>) -> Div {
    let ctrl = &app.controller;
    let loc = ctrl.pane().location.clone();
    let can_back = !ctrl.pane().back.is_empty();
    let can_fwd = !ctrl.pane().forward.is_empty();
    let in_header_prompt = matches!(ctrl.prompt, Some(PromptMode::Path | PromptMode::Search));
    let view_open = matches!(ctrl.overlay, Some(Overlay::ViewMenu));
    let sort_open = matches!(ctrl.overlay, Some(Overlay::SortMenu));

    let left_area: AnyElement =
        if in_header_prompt {
            let is_path_prompt = matches!(ctrl.prompt, Some(PromptMode::Path));
            let prefix_icon = match ctrl.prompt {
                Some(PromptMode::Search) => "search",
                _ => "folder",
            };
            div()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .px(px(10.))
                .rounded(px(4.))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.focus))
                .key_context("FilesPrompt")
                .on_action(cx.listener(|this, _: &PromptSubmit, w, cx| this.submit_prompt(w, cx)))
                .on_action(cx.listener(|this, _: &PromptCancel, w, cx| this.close_prompt(w, cx)))
                .child(icon(prefix_icon, p.muted, 13.5))
                .child(
                    div()
                        .flex_1()
                        .font_family(if is_path_prompt { FONT_MONO } else { FONT_UI })
                        .text_size(px(if is_path_prompt { TEXT_SUPPORTING } else { TEXT_BODY }))
                        .text_color(rgb(p.text))
                        .child(app.prompt_input.clone()),
                )
                .into_any_element()
        } else {
            let mut crumbs = div()
                .id("breadcrumb-bar")
                .min_w(px(0.))
                .h_full()
                .flex()
                .items_center()
                .gap(px(4.))
                .overflow_hidden()
                .on_click(cx.listener(|this, _, w, cx| {
                    this.on_focus_path(&FocusPath, w, cx);
                }));

            if can_back || can_fwd {
                crumbs = crumbs
                    .child(
                        div()
                            .id("nav-back")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .when(can_back, |d| {
                                d.cursor_pointer()
                                    .hover(move |s| s.bg(rgb(p.surface)))
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        cx.stop_propagation();
                                        this.on_go_back(&GoBack, w, cx);
                                    }))
                            })
                            .child(icon("arrow-left", if can_back { p.muted } else { p.line }, 13.)),
                    )
                    .child(
                        div()
                            .id("nav-fwd")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .when(can_fwd, |d| {
                                d.cursor_pointer()
                                    .hover(move |s| s.bg(rgb(p.surface)))
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        cx.stop_propagation();
                                        this.on_go_forward(&GoForward, w, cx);
                                    }))
                            })
                            .child(icon("arrow-right", if can_fwd { p.muted } else { p.line }, 13.)),
                    );
            }

            match &loc {
                Location::Directory(dir) => {
                    let parts = fs_model::breadcrumbs(dir, &ctrl.home);
                    let total = parts.len();
                    for (idx, (label, path)) in parts.into_iter().enumerate() {
                        let is_last = idx + 1 == total;
                        if idx > 0 {
                            crumbs = crumbs.child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(TEXT_SUPPORTING))
                                    .text_color(rgb(p.muted))
                                    .child("/"),
                            );
                        }
                        crumbs = crumbs.child(
                            div()
                                .id(("crumb", idx))
                                .px(px(6.))
                                .py(px(3.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .font_family(FONT_MONO)
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(if is_last { p.text } else { p.muted }))
                                .hover(move |s| s.bg(rgb(p.surface)).text_color(rgb(p.text)))
                                .child(label)
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    this.navigate_active(Location::Directory(path.clone()), None, w, cx);
                                })),
                        );
                    }
                }
                Location::Recents => {
                    crumbs = crumbs.child(
                        div()
                            .px(px(6.))
                            .text_size(px(TEXT_LABEL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child("Recents"),
                    );
                }
                Location::Trash => {
                    crumbs = crumbs.child(
                        div()
                            .px(px(6.))
                            .text_size(px(TEXT_LABEL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child("Trash"),
                    );
                }
                Location::Search { query, root } => {
                    let root_clone = root.clone();
                    crumbs = crumbs
                        .child(
                            div()
                                .px(px(6.))
                                .text_size(px(TEXT_LABEL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.signal_fg()))
                                .child(format!("Search “{query}”")),
                        )
                        .child(
                            div()
                                .id("clear-search")
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(rgb(p.surface))
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(p.muted))
                                .cursor_pointer()
                                .child("Clear")
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    this.navigate_active(Location::Directory(root_clone.clone()), None, w, cx);
                                })),
                        );
                }
            }
            // The space after the path moves the window. It is the header's only drag area, so a
            // press on a button or a crumb reaches that control and nothing else.
            div()
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .flex()
                .items_center()
                .child(crumbs)
                .child(div().id("header-drag").flex_1().h_full().on_mouse_down(
                    MouseButton::Left,
                    |event, window, _| {
                        if event.click_count == 1 {
                            window.start_window_move();
                        }
                    },
                ))
                .into_any_element()
        };

    let header_btn = |id: &'static str, ic: &'static str, active: bool| {
        div()
            .id(id)
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .when(active, |d| d.bg(rgb(p.surface)).border_1().border_color(rgb(p.line)))
            .hover(move |s| s.bg(rgb(p.surface)))
            .child(icon(ic, if active { p.text } else { p.muted }, 15.))
    };

    div()
        .h(px(42.))
        .flex_shrink_0()
        .px(px(12.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .bg(rgb(p.canvas))
        .border_b_1()
        .border_color(rgb(p.line))
        .child(left_area)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    header_btn("btn-view-mode", ctrl.saved.view_mode.icon(), view_open).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.toggle_simple_overlay(Overlay::ViewMenu, cx);
                        },
                    )),
                )
                .child(
                    header_btn("btn-sort", "sort", sort_open).on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_simple_overlay(Overlay::SortMenu, cx);
                    })),
                )
                .child(
                    header_btn("btn-inspector", "panel-right", ctrl.saved.show_inspector).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.toggle_inspector(cx);
                        },
                    )),
                ),
        )
}
