// SPDX-License-Identifier: MIT
//! Right-hand inspector panel: cached image/text preview stage, metadata rows, and primary CTA.

use crate::{
    FilesApp,
    assets::icon,
    fs_model,
    theme::{FONT_MONO, Palette, TEXT_BODY, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL},
};
use gpui::{Context, Div, FontWeight, ObjectFit, div, img, prelude::*, px, rgb};

pub fn render_inspector(app: &FilesApp, p: Palette, cx: &mut Context<FilesApp>) -> Div {
    let ctrl = &app.controller;
    let selected = ctrl.pane().selected_entry().cloned();
    let in_trash = ctrl.pane().location.is_trash();

    let mut panel = div()
        .w(px(280.))
        .flex_shrink_0()
        .h_full()
        .flex()
        .flex_col()
        .bg(rgb(p.canvas))
        .border_l_1()
        .border_color(rgb(p.line));

    let Some(entry) = selected else {
        return panel.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(TEXT_BODY))
                .text_color(rgb(p.muted))
                .child("Nothing selected"),
        );
    };

    // Preview stage (top center) — reads strictly from cached image probe / text preview state.
    let preview_stage = if ctrl.can_preview_image(&entry) {
        div()
            .h(px(200.))
            .flex_shrink_0()
            .p(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                img(entry.path.clone())
                    .max_w(px(244.))
                    .max_h(px(164.))
                    .object_fit(ObjectFit::Contain)
                    .rounded(px(4.)),
            )
    } else if let Some(snippet) = ctrl.inspector_preview.text_for(&entry.path) {
        div().h(px(200.)).flex_shrink_0().p(px(16.)).flex().child(
            div()
                .size_full()
                .p(px(10.))
                .rounded(px(4.))
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.line))
                .overflow_hidden()
                .font_family(FONT_MONO)
                .text_size(px(TEXT_TECHNICAL))
                .text_color(rgb(p.muted))
                .child(snippet.to_string()),
        )
    } else {
        div()
            .h(px(200.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(icon(
                entry.icon_name(),
                if entry.is_dir { p.signal_fg() } else { p.muted },
                54.,
            ))
    };

    let meta_row = |key: &'static str, value: String| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(div().text_size(px(TEXT_SUPPORTING)).text_color(rgb(p.muted)).child(key))
            .child(
                div()
                    .font_family(FONT_MONO)
                    .text_size(px(TEXT_TECHNICAL))
                    .text_color(rgb(p.text))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(value),
            )
    };

    let mut details = div()
        .flex_1()
        .min_h(px(0.))
        .px(px(20.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(TEXT_SECTION))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(p.text))
                .child(entry.name.clone()),
        )
        .child(
            div()
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(p.muted))
                .child(entry.subtitle()),
        )
        .child(
            div()
                .mt(px(16.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(meta_row("Modified", fs_model::format_inspector_date(entry.modified)))
                .when(!entry.is_dir, |d| {
                    d.child(meta_row("Size", fs_model::format_size(entry.size)))
                })
                .child(meta_row("Mode", fs_model::format_permissions(entry.mode)))
                .when_some(entry.symlink_target.clone(), |d, target| {
                    d.child(meta_row("Target", target.display().to_string()))
                })
                .when_some(entry.trash_original.clone(), |d, orig| {
                    d.child(meta_row("Original", fs_model::display_path(&orig, &ctrl.home)))
                }),
        );

    if entry.is_previewable_text() || entry.is_previewable_image() {
        details = details.child(
            div()
                .mt(px(12.))
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(p.muted))
                .child("Space to preview"),
        );
    }

    // Bottom primary action button
    let cta_label = if in_trash {
        "Restore"
    } else if entry.is_dir {
        "Open folder"
    } else {
        "Open"
    };
    let entry_cta = entry.clone();

    panel = panel.child(preview_stage).child(details).child(
        div().p(px(16.)).flex_shrink_0().child(
            div()
                .id("inspector-cta")
                .h(px(36.))
                .px(px(14.))
                .rounded(px(4.))
                .bg(rgb(p.accent))
                .text_color(rgb(p.on_accent))
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .hover(|s| s.opacity(0.88))
                .text_size(px(TEXT_LABEL))
                .font_weight(FontWeight::SEMIBOLD)
                .child(cta_label)
                .child(icon("open-external", p.on_accent, 14.))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.open_entry(entry_cta.clone(), w, cx);
                })),
        ),
    );
    panel
}
