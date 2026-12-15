// SPDX-License-Identifier: MIT
//! Top header bar: path/search prompt, navigation history buttons, breadcrumbs, drag region,
//! and view/sort/inspector controls.

use crate::{
    FilesApp, FocusPath, GoBack, GoForward, fs_model,
    state::{Location, Overlay, PromptMode},
};
use crowbar_ui::{
    Icon, RADIUS_PREVIEW, TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, Titlebar, UiPalette, titlebar, window_controls,
};
use gpui::{Context, MouseButton, Window, div, prelude::*, px, rgb};

pub(crate) fn render_header(app: &FilesApp, window: &Window, p: UiPalette, cx: &mut Context<FilesApp>) -> Titlebar {
    let ctrl = &app.controller;
    let loc = ctrl.pane().location.clone();
    let can_back = !ctrl.pane().back.is_empty();
    let can_fwd = !ctrl.pane().forward.is_empty();
    let in_header_prompt = matches!(ctrl.prompt, Some(PromptMode::Path | PromptMode::Search));
    let view_open = matches!(ctrl.overlay, Some(Overlay::ViewMenu));
    let sort_open = matches!(ctrl.overlay, Some(Overlay::SortMenu));
    let hover_bg = crowbar_theme::mix(p.surface, p.text, 0.09);

    let header_btn = |id: &'static str, ic: Icon, active: bool| {
        div()
            .id(id)
            .size(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_PREVIEW))
            .cursor_pointer()
            .when(active, |d| d.bg(rgb(p.canvas)).border_1().border_color(rgb(p.line)))
            .hover(move |s| s.bg(rgb(hover_bg)))
            .child(p.icon(ic, if active { p.text } else { p.muted }, 15.))
    };

    let trailing = div()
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
            header_btn("btn-sort", Icon::Sort, sort_open).on_click(cx.listener(|this, _, _, cx| {
                this.toggle_simple_overlay(Overlay::SortMenu, cx);
            })),
        )
        .child(
            header_btn("btn-inspector", Icon::PanelRight, ctrl.saved.show_inspector).on_click(cx.listener(
                |this, _, _, cx| {
                    this.toggle_inspector(cx);
                },
            )),
        );

    let entity = cx.weak_entity();
    let controls = window_controls(p, window, move |w, cx| {
        let _ = entity.update(cx, |this, cx| {
            if this.request_window_close(cx) {
                w.remove_window();
            }
        });
    })
    .focus(&app.window_controls_focus);

    let bar = titlebar("", controls, p).trailing(trailing);

    if in_header_prompt {
        let is_path_prompt = matches!(ctrl.prompt, Some(PromptMode::Path));
        let prefix_icon = match ctrl.prompt {
            Some(PromptMode::Search) => Icon::Search,
            _ => Icon::Folder,
        };
        let prompt_box = div()
            .flex_1()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .px(px(10.))
            .rounded(px(RADIUS_PREVIEW))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.focus))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(p.icon(prefix_icon, p.muted, 13.5))
            .child(
                div()
                    .flex_1()
                    .text_size(if is_path_prompt {
                        p.mono.px(TEXT_SUPPORTING)
                    } else {
                        p.interface.px(TEXT_BODY)
                    })
                    .text_color(rgb(p.text))
                    .child(app.prompt_input.clone()),
            );
        return bar.title_content(prompt_box);
    }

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
                    .size(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_PREVIEW))
                    .when(can_back, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(rgb(hover_bg)))
                            .on_click(cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                this.on_go_back(&GoBack, w, cx);
                            }))
                    })
                    .child(p.icon(Icon::ArrowLeft, if can_back { p.muted } else { p.line }, 13.)),
            )
            .child(
                div()
                    .id("nav-fwd")
                    .size(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_PREVIEW))
                    .when(can_fwd, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(rgb(hover_bg)))
                            .on_click(cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                this.on_go_forward(&GoForward, w, cx);
                            }))
                    })
                    .child(p.icon(Icon::ArrowRight, if can_fwd { p.muted } else { p.line }, 13.)),
            );
    }

    match &loc {
        Location::Directory(dir) => {
            let parts = fs_model::breadcrumbs(dir, &ctrl.home);
            let total = parts.len();
            for (idx, (label, path)) in parts.into_iter().enumerate() {
                let label = if app.picker.is_some() && path == ctrl.home {
                    "Home".to_owned()
                } else {
                    label
                };
                let is_last = idx + 1 == total;
                if idx > 0 {
                    crumbs = crumbs.child(
                        div()
                            .font(p.mono.font())
                            .text_size(p.mono.px(TEXT_SUPPORTING))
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
                        .when(app.picker.is_none(), |d| d.font(p.mono.font()))
                        .when(app.picker.is_some() && is_last, |d| {
                            d.font_weight(p.interface.emphasis())
                        })
                        .text_size(if app.picker.is_some() {
                            p.interface.px(TEXT_LABEL)
                        } else {
                            p.mono.px(TEXT_SUPPORTING)
                        })
                        .text_color(rgb(if is_last { p.text } else { p.muted }))
                        .hover(move |s| s.bg(rgb(hover_bg)).text_color(rgb(p.text)))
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
                    .text_size(p.interface.px(TEXT_LABEL))
                    .font_weight(p.interface.emphasis())
                    .text_color(rgb(p.text))
                    .child("Recents"),
            );
        }
        Location::Trash => {
            crumbs = crumbs.child(
                div()
                    .px(px(6.))
                    .text_size(p.interface.px(TEXT_LABEL))
                    .font_weight(p.interface.emphasis())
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
                        .text_size(p.interface.px(TEXT_LABEL))
                        .font_weight(p.interface.emphasis())
                        .text_color(rgb(p.signal_fg()))
                        .child(format!("Search “{query}”")),
                )
                .child(
                    div()
                        .id("clear-search")
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(rgb(p.canvas))
                        .text_size(p.interface.px(TEXT_SUPPORTING))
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

    bar.leading(crumbs)
}
