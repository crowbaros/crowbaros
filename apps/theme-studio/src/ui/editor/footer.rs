// SPDX-License-Identifier: MIT

use super::{Action, Control, ControlSpec, Draft, ExportCommand, Start, Studio};
use crowbar_ui::{ButtonLabel, Icon, UiPalette, confirm_bar};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

fn confirmation(message: String, p: UiPalette, width: f32, cancel: Stateful<Div>, confirm: Stateful<Div>) -> Div {
    if width >= 600. {
        return confirm_bar(message, p, cancel, confirm);
    }
    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .flex_none()
        .child(
            div()
                .id("confirmation-text")
                .max_h(px(if width < 350. { 48. } else { 80. }))
                .overflow_y_scroll()
                .child(message),
        )
        .child(
            div()
                .flex()
                .when(width < 350., Styled::flex_col)
                .justify_end()
                .gap_1()
                .child(cancel)
                .child(confirm),
        )
}

impl Studio {
    pub(super) fn footer(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let width = f32::from(w.viewport_size().width);
        let narrow = width < 550.;
        let small = width < 340.;
        let short = w.viewport_size().height < px(260.);
        let footer = if self.draft.confirming_close {
            let keep = self.control(
                ControlSpec::new(
                    "keep-editing",
                    Control::KeepEditing,
                    "Keep editing",
                    Action::KeepEditing,
                ),
                w,
                cx,
            );
            let title = match self.pending {
                Some(Start::Blank) => "Discard & start",
                Some(Start::Open(_)) => "Discard & open",
                Some(Start::Duplicate(_)) => "Discard & duplicate",
                None => "Discard & close",
            };
            let discard = self.control(
                ControlSpec::new("discard-close", Control::DiscardClose, title, Action::Discard),
                w,
                cx,
            );
            confirmation("Discard unsaved changes?".to_owned(), p, width, keep, discard)
        } else if self.naming_theme {
            let cancel = self.control(
                ControlSpec::new("cancel-theme", Control::CancelTheme, "Cancel", Action::CancelTheme),
                w,
                cx,
            );
            let save = self.control(
                ControlSpec::new("create-theme", Control::CreateTheme, "Save theme", Action::CreateTheme).primary(true),
                w,
                cx,
            );
            let name = div()
                .min_w_0()
                .when(!narrow, Styled::flex_1)
                .on_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                    if event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() {
                        cx.stop_propagation();
                        s.execute(Action::CreateTheme, w, cx);
                    }
                }))
                .child(crowbar_ui::component_input(&self.theme_name, w, cx).disabled(self.busy));
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap_1()
                .px_2()
                .when(self.error, |d| {
                    d.child(
                        div()
                            .id("theme-name-error")
                            .role(Role::Status)
                            .aria_label(self.message.clone())
                            .line_height(px(20.))
                            .max_h(px(if short { 40. } else { 96. }))
                            .overflow_y_scroll()
                            .text_color(rgb(p.danger))
                            .child(self.message.clone()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .when(narrow, Styled::flex_col)
                        .when(!narrow, |d| d.items_center().gap_3())
                        .when(!short || !self.error, |d| d.child("New theme name"))
                        .child(name)
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .justify_end()
                                .child(cancel.px_2())
                                .child(save.px_2()),
                        ),
                )
        } else if let Some(review) = &self.confirm_delete {
            let name = review.name();
            let question = if let Some(replacement) = review.replacement_name() {
                format!("Delete “{name}” and its wallpapers? The desktop will use {replacement}.")
            } else {
                format!("Delete “{name}” and its copied wallpapers?")
            };
            let cancel = self.control(
                ControlSpec::new("cancel-delete", Control::CancelDelete, "Cancel", Action::CancelDelete),
                w,
                cx,
            );
            let delete = self.control(
                ControlSpec::new(
                    "confirm-delete",
                    Control::ConfirmDelete,
                    "Delete theme",
                    Action::ConfirmDelete,
                ),
                w,
                cx,
            );
            div().flex_none().child(
                div()
                    .id("delete-question")
                    .role(Role::Group)
                    .aria_label(question.clone())
                    .child(confirmation(question, p, width, cancel, delete)),
            )
        } else {
            let has_draft = self.design.is_some() && !self.library.standalone();
            if !has_draft && (self.message.is_empty() || self.library.standalone() && short && !self.error) {
                return div();
            }
            let clean = !self.draft.is_dirty() && self.design.as_ref().and_then(Draft::id).is_some();
            let stale = has_draft && self.superseded();
            let warning = stale || self.error;
            let compact_warning = has_draft && small && warning && w.viewport_size().height < px(180.);
            let status_line = if compact_warning { 17. } else { 18. };
            let stacked = small && warning && !compact_warning;
            let hide_status = small && has_draft && clean && !warning;
            let message = if !self.message.is_empty() {
                self.message.clone()
            } else if stale {
                "Draft changed elsewhere.".into()
            } else if clean {
                "Saved draft".into()
            } else if self.draft.is_dirty() {
                "Unsaved changes".into()
            } else {
                "Choose an accent and name your draft.".into()
            };
            let visible = if compact_warning && stale {
                self.copy_notice.unwrap_or("Draft changed.").to_owned()
            } else {
                message.clone()
            };
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .when(narrow, |d| d.px_2().gap_1())
                .when(!narrow, |d| d.px_5().gap_3())
                .when(stacked, Styled::flex_col)
                .child(
                    div()
                        .id("draft-status")
                        .role(Role::Status)
                        .aria_label(message)
                        .when(!stacked && !hide_status, Styled::flex_1)
                        .when(hide_status, |d| d.w(px(0.)))
                        .when(stacked, Styled::w_full)
                        .line_height(px(status_line))
                        .max_h(px(if short { status_line * 2. } else { 96. }))
                        .overflow_y_scroll()
                        .min_w_0()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(if warning { p.danger } else { p.muted }))
                        .when(!small || !has_draft || warning, |d| {
                            d.child(div().debug_selector(|| "Draft message".into()).child(visible))
                        })
                        .when(small && has_draft && !clean && !warning, |d| {
                            d.child(if self.draft.is_dirty() { "Unsaved" } else { "New" })
                        }),
                )
                .when(has_draft, |d| {
                    if stale {
                        d.child(
                            self.control(
                                ControlSpec::new("edit-copy", Control::DraftAction, "Edit a copy", Action::EditCopy)
                                    .primary(true),
                                w,
                                cx,
                            )
                            .when(compact_warning, Styled::px_1)
                            .tooltip(|w, cx| {
                                Tooltip::new(
                                    "Keep your edits in a new draft or reopen the saved draft from the library.",
                                )
                                .build(w, cx)
                            }),
                        )
                    } else if clean {
                        let label = if compact_warning {
                            ButtonLabel::icon(Icon::Palette, "Save as new theme…")
                        } else if small {
                            "New theme…".into()
                        } else {
                            "Save as new theme…".into()
                        };
                        let command = ExportCommand::Open;
                        let label_export = if small {
                            ButtonLabel::icon(Icon::Package, "Export…")
                        } else {
                            "Export…".into()
                        };
                        d.child(
                            self.control(
                                ControlSpec::new(
                                    "export-theme",
                                    Control::Export(command),
                                    label_export,
                                    Action::Export(command),
                                ),
                                w,
                                cx,
                            )
                            .aria_keyshortcuts("Control+Shift+E")
                            .when(small, |b| b.px_0().w(px(30.)))
                            .tooltip(|w, cx| Tooltip::new("Export a portable theme · Ctrl+Shift+E").build(w, cx)),
                        )
                        .child(
                            self.control(
                                ControlSpec::new("name-theme", Control::DraftAction, label, Action::NameTheme)
                                    .primary(true),
                                w,
                                cx,
                            )
                            .when(small && !compact_warning, |b| b.px_1().flex_1())
                            .when(compact_warning, |b| b.px_0().w(px(30.)))
                            .when(small, |b| b.aria_label("Save as new theme…"))
                            .tooltip(|w, cx| Tooltip::new("Create a personal theme · Ctrl+Shift+S").build(w, cx)),
                        )
                    } else {
                        let label = if compact_warning { "Save" } else { "Save draft" };
                        d.child(
                            self.control(
                                ControlSpec::new("save-draft", Control::DraftAction, label, Action::Save)
                                    .enabled(self.draft.is_dirty())
                                    .primary(true),
                                w,
                                cx,
                            )
                            .when(compact_warning, |b| b.px_1().aria_label("Save draft"))
                            .tooltip(|w, cx| Tooltip::new("Save without applying · Ctrl+S").build(w, cx)),
                        )
                    }
                })
        };
        footer
            .py(px(if short {
                2.
            } else if narrow {
                6.
            } else {
                12.
            }))
            .border_t_0()
            .bg(rgb(p.surface))
    }
}
