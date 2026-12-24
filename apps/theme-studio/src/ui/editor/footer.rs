// SPDX-License-Identifier: MIT

use super::{Action, Control, ControlSpec, ExportCommand, Start, Studio, WorkingTheme};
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
        let harmless = matches!(decision.back, Control::CheckArtwork | Control::Install);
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
                .primary(harmless),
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

    fn copy_button(&mut self, compact: bool, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        self.control(
            ControlSpec::new("edit-copy", Control::EditCopy, "Edit a copy", Action::Duplicate).primary(true),
            w,
            cx,
        )
        .when(compact, |d| d.px(px(4.)))
        .tooltip(|w, cx| {
            Tooltip::new("Keep your edits in a new theme, or open this one again from the library.").build(w, cx)
        })
    }

    fn export_button(&mut self, icon: bool, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let command = ExportCommand::Open;
        let label = if icon {
            ButtonLabel::icon(Icon::Package, "Export…")
        } else {
            "Export…".into()
        };
        self.control(
            ControlSpec::new("export-theme", Control::Export(command), label, Action::Export(command)),
            w,
            cx,
        )
        .aria_keyshortcuts("Control+Shift+E")
        .when(icon, |b| b.px_0().w(px(30.)))
        .tooltip(|w, cx| Tooltip::new("Export a portable theme · Ctrl+Shift+E").build(w, cx))
    }

    fn save_button(&mut self, compact: bool, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let dirty = self.guard.is_dirty();
        self.control(
            ControlSpec::new("save-theme", Control::Save, "Save", Action::Save)
                .enabled(dirty)
                .primary(compact),
            w,
            cx,
        )
        .when(compact, |b| b.px(px(4.)))
        .aria_keyshortcuts("Control+S")
        .tooltip(|w, cx| Tooltip::new("Save without changing the desktop · Ctrl+S").build(w, cx))
    }

    fn apply_button(&mut self, ready: bool, small: bool, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        self.control(
            ControlSpec::new("apply-theme", Control::Apply, "Apply", Action::Apply)
                .enabled(ready)
                .primary(true),
            w,
            cx,
        )
        .when(small, |b| b.px(px(8.)))
        .aria_keyshortcuts("Control+Shift+A")
        .tooltip(|w, cx| Tooltip::new("Save and show this theme on the desktop · Ctrl+Shift+A").build(w, cx))
    }

    pub(super) fn footer(&mut self, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let width = f32::from(w.viewport_size().width);
        let narrow = width < 550.;
        let small = width < 340.;
        let short = w.viewport_size().height < px(260.);
        let question = "Discard unsaved changes?";
        let footer = if self.guard.confirming_close {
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
                Some(Start::Import) => "Discard & import",
                Some(Start::Open(_)) => "Discard & open",
                None => "Discard & close",
            };
            let discard = self.control(
                ControlSpec::new("discard-close", Control::DiscardClose, title, Action::Discard),
                w,
                cx,
            );
            confirmation(question.to_owned(), p, width, keep, discard)
        } else if self.decision.is_some() {
            self.decision_bar(w, cx)
        } else {
            let shows_theme = self.design.is_some() && !self.library.standalone();
            if !shows_theme && (self.message.is_empty() || self.library.standalone() && short && !self.error) {
                return div().id("theme-footer");
            }
            let dirty = self.guard.is_dirty();
            let clean = !dirty && self.design.as_ref().and_then(WorkingTheme::id).is_some();
            let stale = shows_theme && self.superseded();
            let warning = stale || self.error;
            let compact_warning = shows_theme && small && warning && w.viewport_size().height < px(180.);
            let status_line = if compact_warning { 17. } else { 18. };
            let stacked = small && warning && !compact_warning;
            let hide_status = small && shows_theme && clean && !warning;
            let message = if !self.message.is_empty() {
                self.message.clone()
            } else if stale {
                "This theme changed elsewhere.".into()
            } else if self.colors.picker.dragging() {
                "Theme Studio preview".into()
            } else if self.desktop.showing() {
                "Desktop preview · Apply to keep it.".into()
            } else if clean {
                "No unsaved changes".into()
            } else if dirty {
                "Unsaved changes".into()
            } else {
                "Choose an accent and name your theme.".into()
            };
            let visible = if compact_warning {
                self.brief_notice
                    .as_ref()
                    .filter(|(full, _)| *full == message)
                    .map_or(if stale { "Theme changed." } else { &message }, |(_, brief)| *brief)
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
                        .id("theme-status")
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
                        .when(!small || !shows_theme || warning, |d| {
                            d.child(div().debug_selector(|| "Theme message".into()).child(visible))
                        })
                        .when(small && shows_theme && !clean && !warning, |d| {
                            d.child(if self.colors.picker.dragging() {
                                "Local"
                            } else if self.desktop.showing() {
                                "Live"
                            } else if dirty {
                                "Unsaved"
                            } else {
                                "New"
                            })
                        }),
                )
                .when(shows_theme && stale, |d| {
                    d.child(self.copy_button(compact_warning, w, cx))
                })
                .when(shows_theme && !stale, |d| {
                    d.when(clean && !compact_warning, |d| {
                        d.child(self.export_button(width < 520., w, cx))
                    })
                    .when(dirty || !small, |d| d.child(self.save_button(compact_warning, w, cx)))
                    .when(!dirty || !compact_warning, |d| {
                        d.child(self.apply_button(clean || dirty, small, w, cx))
                    })
                })
        };
        footer
            .id("theme-footer")
            .when(self.guard.confirming_close, |d| {
                d.role(Role::AlertDialog).aria_label(question)
            })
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
