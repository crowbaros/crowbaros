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
        .gap(px(4.))
        .px(px(8.))
        .flex_none()
        .child(
            div()
                .id("confirmation-text")
                .max_h(p.grow(if width < 350. { 48. } else { 80. }))
                .overflow_y_scroll()
                .child(message),
        )
        .child(
            div()
                .flex()
                .when(width < 350., Styled::flex_col)
                .justify_end()
                .gap(px(4.))
                .child(cancel)
                .child(confirm),
        )
}

impl Studio {
    fn decision_bar(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let Some(decision) = &self.decision else { return div() };
        let p = self.palette;
        let narrow = w.viewport_size().width < px(620.);
        let short = w.viewport_size().height < px(260.);
        let apply = matches!(
            decision.back,
            Control::ApplyDraft | Control::CheckArtwork | Control::Install
        );
        let title = decision.question.clone();
        let detail = decision.detail.clone();
        let label = decision.label;
        let cancel = self
            .control(
                ControlSpec::new(
                    "cancel-decision",
                    Control::CancelDecision,
                    "Cancel",
                    Action::CancelDecision,
                ),
                w,
                cx,
            )
            .px(px(8.));
        let confirm = self
            .control(
                ControlSpec::new(
                    "confirm-decision",
                    Control::ConfirmDecision,
                    label,
                    Action::ConfirmDecision,
                )
                .primary(apply),
                w,
                cx,
            )
            .px(px(8.));
        let text = div()
            .id("decision-text")
            .min_w_0()
            .when(!narrow, Styled::flex_1)
            .max_h(p.grow(if short { 80. } else { 112. }))
            .overflow_y_scroll()
            .track_scroll(&self.decision_scroll)
            .line_height(p.interface.line(20.))
            .child(div().font_weight(p.interface.emphasis()).child(title.clone()))
            .when(!detail.is_empty(), |d| {
                d.child(
                    div()
                        .id("decision-detail")
                        .role(Role::Status)
                        .aria_label(detail.clone())
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .child(detail),
                )
            });
        div().flex_none().child(
            div()
                .id("decision")
                .role(Role::Group)
                .aria_label(title)
                .flex_none()
                .flex()
                .gap(px(4.))
                .px(px(8.))
                .when(narrow, Styled::flex_col)
                .when(!narrow, |d| d.items_center().gap(px(12.)).px(px(20.)))
                .child(text)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(4.))
                        .justify_end()
                        .child(cancel)
                        .child(confirm),
                ),
        )
    }

    pub(super) fn footer(&mut self, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let width = f32::from(w.viewport_size().width);
        let narrow = width < 550.;
        let small = width < 340.;
        let short = w.viewport_size().height < px(260.);
        let question = "Discard unsaved changes?";
        let prompt = "New theme name";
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
                Some(Start::Blank | Start::LocalWallpaper) => "Discard & start",
                Some(Start::Import) => "Discard & import",
                Some(Start::Open(_)) => "Discard & open",
                Some(Start::Duplicate(_)) => "Discard & duplicate",
                None => "Discard & close",
            };
            let discard = self.control(
                ControlSpec::new("discard-close", Control::DiscardClose, title, Action::Discard),
                w,
                cx,
            );
            confirmation(question.to_owned(), p, width, keep, discard)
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
                .gap(px(4.))
                .px(px(8.))
                .when(self.error, |d| {
                    d.child(
                        div()
                            .id("theme-name-error")
                            .role(Role::Status)
                            .aria_label(self.message.clone())
                            .line_height(p.interface.line(20.))
                            .max_h(if short { p.interface.px(20.) * 2. } else { p.grow(96.) })
                            .overflow_y_scroll()
                            .text_color(rgb(p.danger))
                            .child(self.message.clone()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .when(narrow, Styled::flex_col)
                        .when(!narrow, |d| d.items_center().gap(px(12.)))
                        .when(!short || !self.error, |d| d.child(prompt))
                        .child(name)
                        .child(
                            div()
                                .flex()
                                .gap(px(4.))
                                .justify_end()
                                .child(cancel.px(px(8.)))
                                .child(save.px(px(8.))),
                        ),
                )
        } else if self.decision.is_some() {
            self.decision_bar(w, cx)
        } else {
            let has_draft = self.design.is_some() && !self.library.standalone();
            if !has_draft && (self.message.is_empty() || self.library.standalone() && short && !self.error) {
                return div().id("theme-footer");
            }
            let clean = !self.draft.is_dirty() && self.design.as_ref().and_then(Draft::id).is_some();
            let suggestion = clean && self.working_request().is_some();
            let stale = has_draft && self.superseded();
            let warning = stale || self.error;
            let compact_warning = has_draft && small && warning && w.viewport_size().height < px(180.);
            let status_line = if compact_warning { 17. } else { 18. };
            let stacked = small && warning && !compact_warning;
            let compact_artwork = has_draft && self.reviewing_artwork() && !stale && width < 300.;
            let hide_status = small && has_draft && clean && !warning && !compact_artwork;
            let message = if !self.message.is_empty() {
                self.message.clone()
            } else if stale {
                "Draft changed elsewhere.".into()
            } else if self.colors.picker.dragging() {
                "Theme Studio preview".into()
            } else if self.reviewing_artwork() && clean {
                "Review artwork · Keep saves a private draft.".into()
            } else if suggestion {
                "Temporary suggestion".into()
            } else if self.desktop.showing() {
                "Desktop preview · Save the draft, then Apply to keep it.".into()
            } else if clean {
                "Saved draft".into()
            } else if self.draft.is_dirty() {
                "Unsaved changes".into()
            } else {
                "Choose an accent and name your draft.".into()
            };
            let visible = if compact_warning {
                self.brief_notice
                    .as_ref()
                    .filter(|(full, _)| *full == message)
                    .map_or(if stale { "Draft changed." } else { &message }, |(_, brief)| *brief)
                    .to_owned()
            } else {
                message.clone()
            };
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .when(narrow, |d| d.px(px(8.)).gap(px(4.)))
                .when(!narrow, |d| d.px(px(20.)).gap(px(12.)))
                .when(stacked, Styled::flex_col)
                .child(
                    div()
                        .id("draft-status")
                        .role(Role::Status)
                        .aria_label(message)
                        .when(!stacked && !hide_status, Styled::flex_1)
                        .when(hide_status, |d| d.w(px(0.)))
                        .when(stacked, Styled::w_full)
                        .line_height(p.interface.line(status_line))
                        .max_h(if short {
                            p.interface.px(status_line) * 2.
                        } else {
                            p.grow(96.)
                        })
                        .overflow_y_scroll()
                        .min_w_0()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(if warning { p.danger } else { p.muted }))
                        .when(!small || !has_draft || warning, |d| {
                            d.child(div().debug_selector(|| "Draft message".into()).child(visible))
                        })
                        .when(compact_artwork && clean && !warning, |d| d.child("Trial"))
                        .when(small && has_draft && !clean && !warning, |d| {
                            d.child(if self.colors.picker.dragging() {
                                "Local"
                            } else if self.desktop.showing() {
                                "Live"
                            } else if self.draft.is_dirty() {
                                "Unsaved"
                            } else {
                                "New"
                            })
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
                            .when(compact_warning, |d| d.px(px(4.)))
                            .tooltip(|w, cx| {
                                Tooltip::new(
                                    "Keep your edits in a new draft or reopen the saved draft from the library.",
                                )
                                .build(w, cx)
                            }),
                        )
                    } else if self.reviewing_artwork() {
                        d.child(
                            self.control(
                                ControlSpec::new(
                                    "discard-artwork",
                                    Control::DiscardArtwork,
                                    if compact_artwork {
                                        ButtonLabel::icon(Icon::Trash, "Discard artwork…")
                                    } else {
                                        "Discard…".into()
                                    },
                                    Action::DiscardArtwork,
                                ),
                                w,
                                cx,
                            )
                            .aria_label("Discard artwork…")
                            .when(small, |d| d.px(px(4.)))
                            .when(compact_artwork, |b| b.px_0().w(px(32.)))
                            .tooltip(|w, cx| Tooltip::new("Discard artwork after review").build(w, cx)),
                        )
                        .child(
                            self.control(
                                ControlSpec::new(
                                    "keep-artwork",
                                    Control::DraftAction,
                                    if compact_artwork { "Keep" } else { "Keep draft" },
                                    Action::Save,
                                )
                                .primary(true),
                                w,
                                cx,
                            )
                            .aria_label("Keep draft")
                            .aria_keyshortcuts("Control+S")
                            .when(small, |d| d.px(px(4.)))
                            .when(compact_artwork, |b| b.w(px(62.)))
                            .tooltip(|w, cx| {
                                Tooltip::new("Save this private draft and your edits · Ctrl+S").build(w, cx)
                            }),
                        )
                    } else if clean {
                        let icons = width < 520.;
                        let (icon, title, action, shortcut, tooltip) = if suggestion {
                            (
                                Icon::Pin,
                                "Keep draft",
                                Action::Save,
                                "Control+S",
                                "Keep this draft when dismissing the set · Ctrl+S",
                            )
                        } else {
                            (
                                Icon::Palette,
                                "Save as new theme…",
                                Action::NameTheme,
                                "Control+Shift+S",
                                "Create a personal theme · Ctrl+Shift+S",
                            )
                        };
                        let label = if icons {
                            ButtonLabel::icon(icon, title)
                        } else {
                            title.into()
                        };
                        let taken = self.theme_name_taken();
                        let command = ExportCommand::Open;
                        let label_export = if icons {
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
                            .when(icons, |b| b.px_0().w(px(30.)))
                            .tooltip(|w, cx| Tooltip::new("Export a portable theme · Ctrl+Shift+E").build(w, cx)),
                        )
                        .child(
                            self.control(
                                ControlSpec::new("name-theme", Control::DraftAction, label, action),
                                w,
                                cx,
                            )
                            .when(icons, |b| b.px_0().w(px(30.)))
                            .aria_keyshortcuts(shortcut)
                            .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx)),
                        )
                        .child(
                            self.control(
                                ControlSpec::new(
                                    "apply-draft",
                                    Control::ApplyDraft,
                                    if compact_warning {
                                        ButtonLabel::icon(Icon::Check, "Apply draft…")
                                    } else {
                                        "Apply…".into()
                                    },
                                    Action::ReviewDraft,
                                )
                                .enabled(!taken)
                                .primary(!taken),
                                w,
                                cx,
                            )
                            .aria_label("Apply draft…")
                            .aria_keyshortcuts("Control+Shift+A")
                            .when(small && !compact_warning, |b| b.px(px(4.)).flex_1())
                            .when(compact_warning, |b| b.px_0().w(px(30.)))
                            .tooltip(move |w, cx| {
                                Tooltip::new(if taken {
                                    "Rename and save this draft to add another theme"
                                } else {
                                    "Review and apply this draft · Ctrl+Shift+A"
                                })
                                .build(w, cx)
                            }),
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
                            .when(compact_warning, |b| b.px(px(4.)).aria_label("Save draft"))
                            .tooltip(|w, cx| Tooltip::new("Save without applying · Ctrl+S").build(w, cx)),
                        )
                    }
                })
        };
        footer
            .id("theme-footer")
            .when(self.draft.confirming_close, |d| {
                d.role(Role::AlertDialog).aria_label(question)
            })
            .when(self.naming_theme, |d| d.role(Role::Dialog).aria_label(prompt))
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
