// SPDX-License-Identifier: MIT
//! Right-hand inspector panel: cached image/text preview stage, metadata rows, and primary CTA.

use crate::{FilesApp, fs_model};
use crowbar_ui::{Icon, TEXT_BODY, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL, UiPalette};
use gpui::{Context, Div, FontWeight, div, prelude::*, px, rgb};

pub(crate) fn render_inspector(app: &FilesApp, window: &gpui::Window, p: UiPalette, cx: &mut Context<FilesApp>) -> Div {
    let ctrl = &app.controller;
    let selected = ctrl.pane().selected_entry().cloned();
    let in_trash = ctrl.pane().location.is_trash();

    let mut panel = div()
        .w(px(crate::layout::INSPECTOR))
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
                .id("nothing-selected")
                .role(gpui::Role::Status)
                .aria_label("Nothing selected")
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(p.interface.px(TEXT_BODY))
                .text_color(rgb(p.muted))
                .child("Nothing selected"),
        );
    };

    let preview_stage = if let Some(image) = super::preview_image(ctrl, &entry, "Inspector picture", (244., 164.)) {
        div()
            .h(px(200.))
            .flex_shrink_0()
            .p(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .child(image)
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
                .font(p.mono.font())
                .text_size(p.mono.px(TEXT_TECHNICAL))
                .text_color(rgb(p.muted))
                .child(snippet.to_string()),
        )
    } else if ctrl.photo.is_loading(&entry.path) {
        div()
            .h(px(200.))
            .flex_shrink_0()
            .flex()
            .child(super::loading_preview(p).flex_1())
    } else {
        div()
            .h(px(200.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(entry.icon(p, p.muted, 54.))
    };

    let meta_row = |key: &'static str, value: String| {
        div()
            .id(key)
            .role(gpui::Role::Label)
            .aria_label(format!("{key} · {value}"))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .text_size(p.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(p.muted))
                    .child(key),
            )
            .child(
                div()
                    .font(p.mono.font())
                    .text_size(p.mono.px(TEXT_TECHNICAL))
                    .text_color(rgb(p.text))
                    .truncate()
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
                .text_size(p.interface.px(TEXT_SECTION))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(p.text))
                .child(entry.name.clone()),
        )
        .child(
            div()
                .text_size(p.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(p.muted))
                .child(entry.subtitle()),
        )
        .child(
            div()
                .mt(px(16.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(meta_row(
                    "Modified",
                    fs_model::format_inspector_date(entry.modified, crowbar_ui::time_format::current(cx)),
                ))
                .when(!entry.is_dir, |d| {
                    d.child(meta_row("Size", crowbar_ui::file_size(entry.size)))
                })
                .child(meta_row("Mode", fs_model::format_permissions(entry.mode)))
                .when_some(entry.symlink_target.clone(), |d, target| {
                    d.child(meta_row("Target", target.display().to_string()))
                })
                .when_some(entry.trash_original.clone(), |d, orig| {
                    d.child(meta_row("Original", fs_model::display_path(&orig, &ctrl.home)))
                }),
        );

    if entry.is_previewable_text() || entry.is_previewable_image() || entry.is_photo() {
        details = details.child(
            div()
                .mt(px(12.))
                .text_size(p.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(p.muted))
                .child("Space to preview"),
        );
    }

    if app.picker.is_some() {
        return panel.child(preview_stage).child(details);
    }
    if !in_trash && entry.is_previewable_image() {
        let action = |id: &'static str, label: &'static str, follow| {
            let job = ctrl.wallpaper_job(app.wallpaper, follow, false);
            crowbar_ui::button(
                id,
                None,
                label,
                p,
                window,
                crowbar_ui::ButtonVariant::Secondary,
                job.is_some(),
            )
            .h(p.grow(32.))
            .w_full()
            .when_some(job, |button, shown| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    let current = this
                        .controller
                        .wallpaper_job(this.wallpaper, follow, this.picker.is_some());
                    if current.as_ref() == Some(&shown) {
                        this.change_wallpaper(follow, cx);
                    }
                }))
            })
        };
        details = details.child(
            div()
                .mt(px(8.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_size(p.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(p.muted))
                .child(crowbar_ui::wallpaper_label(app.wallpaper))
                .child(action("pin-wallpaper", "Pin as wallpaper", false))
                .when(
                    app.wallpaper.is_some_and(crowbar_theme::wallpaper::Status::pinned),
                    |d| d.child(action("follow-wallpaper", "Follow theme wallpaper", true)),
                ),
        );
    }
    let cta_label = if in_trash {
        "Restore"
    } else if entry.is_dir {
        "Open folder"
    } else {
        "Open"
    };
    let entry_cta = entry.clone();

    panel = panel
        .child(preview_stage)
        .child(
            div()
                .id("inspector-details")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(details),
        )
        .child(
            div().p(px(16.)).flex_shrink_0().child(
                div()
                    .id("inspector-cta")
                    .role(gpui::Role::Button)
                    .aria_label(format!("{cta_label} {}", entry.name))
                    .aria_keyshortcuts("Enter")
                    .h(p.grow(36.))
                    .px(px(14.))
                    .rounded(px(4.))
                    .bg(rgb(p.accent))
                    .text_color(rgb(p.on_accent))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.88))
                    .text_size(p.interface.px(TEXT_LABEL))
                    .font_weight(p.interface.emphasis())
                    .child(cta_label)
                    .child(p.icon(Icon::OpenExternal, p.on_accent, 14.))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.open_entry(entry_cta.clone(), w, cx);
                    })),
            ),
        );
    panel
}
