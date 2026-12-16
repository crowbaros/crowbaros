// SPDX-License-Identifier: MIT
use super::{Action, Command, Control, Draft, Group, Link, Page, Studio, Workspace};
use crate::ui::{ControlSpec, editor::toggled};
use crowbar_theme::{
    editing::{ColorFormat, ramp},
    hex,
};
use crowbar_ui::{ButtonLabel, Icon, bind_activate, compact, scroll};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

impl Studio {
    pub(in crate::ui) fn color_button(
        &mut self,
        command: Command,
        label: impl Into<ButtonLabel>,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let history = &self.colors.session;
        let enabled = match command {
            Command::Undo => !history.undo.is_empty() || self.colors.pending(cx),
            Command::Redo => !history.redo.is_empty() && !self.colors.pending(cx),
            Command::Set => self.colors.pending(cx),
            Command::Correct => !self.colors.pending(cx),
            _ => true,
        };
        self.control(
            ControlSpec::new(
                format!("color-{command:?}"),
                Control::Color(command),
                label,
                Action::Color(command),
            )
            .enabled(enabled)
            .primary(matches!(command, Command::Set | Command::Accept) && enabled),
            w,
            cx,
        )
        .h(px(30.))
        .px_2()
    }

    pub(in crate::ui) fn color_toolbar(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let compact = w.viewport_size().width < px(560.);
        let cancel =
            self.colors.pending(cx) || self.colors.role_list(w) || self.colors.sampling() || self.colors.correcting();
        let text = if cancel { "Cancel" } else { "Back to draft" };
        let label = if compact {
            ButtonLabel::icon(Icon::ArrowLeft, text)
        } else {
            ButtonLabel::leading(Icon::ArrowLeft, text)
        };
        let mut bar = div().flex().gap_1().items_center().child(
            self.color_button(Command::Back, label, w, cx)
                .when(compact, |b| b.w(px(30.)).px_0())
                .tooltip(move |w, cx| Tooltip::new(format!("{text} · Esc")).build(w, cx)),
        );
        if self.colors.sampling() {
            return bar;
        }
        if self.colors.correcting() {
            let title = if w.viewport_size().width < px(320.) {
                "Use"
            } else {
                "Use correction"
            };
            return bar.child(
                self.color_button(Command::Accept, title, w, cx)
                    .aria_label("Use correction"),
            );
        }
        if let Some(draft) = &self.design
            && !self.colors.role_list(w)
        {
            let contrast = self.draft_display(&self.colors.preview(draft, cx)).contrast;
            if let Some(label) = contrast.notice().or(self.studio_mode.then_some("Studio Mode")) {
                let tiny = w.viewport_size().width < px(340.);
                let short = if tiny {
                    match label {
                        "Contrast adjusted" => "Safer\ncolors",
                        "High contrast" => "High\ncontrast",
                        _ => "Studio\nMode",
                    }
                } else {
                    label
                };
                let p = self.palette;
                bar = bar.child(
                    div()
                        .id("color-warning")
                        .role(Role::Status)
                        .aria_label(label)
                        .aria_description(
                            "The working preview follows display settings. Swatches and measurements use the design.",
                        )
                        .text_color(rgb(p.muted))
                        .text_size(p.interface.px(if tiny { 11. } else { 12. }))
                        .when(tiny, |d| d.line_height(px(14.)).text_center())
                        .child(short),
                );
            }
        }
        for (command, icon, name, how) in [
            (Command::Undo, Icon::Undo, "Undo", "Undo · Ctrl+Z"),
            (Command::Redo, Icon::Redo, "Redo", "Redo · Ctrl+Shift+Z"),
        ] {
            bar = bar.child(
                self.color_button(command, ButtonLabel::icon(icon, name), w, cx)
                    .w(px(30.))
                    .px_0()
                    .tooltip(move |w, cx| Tooltip::new(how).build(w, cx)),
            );
        }
        bar
    }

    fn color_roles(&mut self, draft: &Draft, w: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette;
        let colors = draft.colors();
        let mut rows = div().flex().flex_col().px_2().pb_3();
        for group in Group::ALL {
            rows = rows.child(
                div()
                    .mt_3()
                    .mb_1()
                    .px_2()
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .font_weight(p.interface.emphasis())
                    .child(group.label()),
            );
            for role in group.roles() {
                let active = self.colors.role == role;
                let command = Command::Select(role);
                let h = self.controls.handle(Control::Color(command), cx).tab_stop(active);
                let focused = h.is_focused(w);
                let color = role.rgb(&colors);
                let link = draft.plan.link(draft.variant, role);
                let tile = div()
                    .id(format!("ink-{role:?}"))
                    .role(Role::Button)
                    .aria_label(role.label())
                    .aria_value(format!("{} · {}", hex(color), link.label()))
                    .aria_description(role.usage())
                    .aria_toggled(toggled(active))
                    .track_focus(&h)
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(32.))
                    .rounded(px(7.))
                    .border_2()
                    .border_color(if focused {
                        rgb(p.focus).into()
                    } else {
                        transparent_black()
                    })
                    .when(focused, Styled::border_dashed)
                    .when(active, |d| {
                        d.bg(rgba(p.selection_bg())).font_weight(p.interface.emphasis())
                    })
                    .when(!active, |d| d.hover(move |d| d.bg(rgb(p.surface_elevated))))
                    .cursor_pointer()
                    .child(
                        compact::color_sample(p, color)
                            .size(px(17.))
                            .rounded(px(4.))
                            .flex_none(),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(role.label()))
                    .when(link == Link::Locked, |d| {
                        d.child(p.icon(Icon::Lock, p.text, 14.).flex_none())
                    })
                    .when(link == Link::Custom, |d| {
                        d.child(p.icon(Icon::Pencil, p.text, 13.).flex_none())
                    })
                    .when(active, |d| {
                        d.child(p.icon(Icon::Check, compact::signal(p), 14.).flex_none())
                    })
                    .map(|d| scroll::target(d, focused || active && !self.browsing));
                let target = cx.weak_entity();
                rows = rows.child(bind_activate(tile, true, move |w, cx| {
                    let _ = target.update(cx, |s, cx| s.execute(Action::Color(command), w, cx));
                }));
            }
        }
        let scroll = &self.colors.session.roles;
        scroll::follow(div().child(rows), scroll, !self.browsing, Some(&self.focus))
            .id("color-roles")
            .h_full()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .bg(rgb(p.surface))
            .when(Workspace::wide(w), |d| d.w(px(222.)).flex_none())
            .when(!Workspace::wide(w), Styled::flex_1)
            .on_scroll(cx.listener(|s, _, _, _| s.browsing = true))
    }

    fn color_ramp(&mut self, color: u32, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut row = div().flex().w_full().items_center();
        for (i, rgb_value) in ramp(color).into_iter().enumerate() {
            let command = Command::Tone(i);
            let h = self.controls.handle(Control::Color(command), cx);
            let focused = h.is_focused(w);
            let name = format!("Tone {} · {}", (i + 1) * 10, hex(rgb_value));
            let tone = div()
                .id(("tone", i))
                .role(Role::Button)
                .aria_label(name.clone())
                .track_focus(&h)
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .cursor_pointer()
                .border_2()
                .border_color(if focused {
                    rgb(p.focus).into()
                } else {
                    transparent_black()
                })
                .when(focused, Styled::border_dashed)
                .rounded(px(6.))
                .p(px(1.))
                .hover(move |h| h.bg(rgb(p.line)))
                .child(compact::color_sample(p, rgb_value).size_full().rounded(px(3.)))
                .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx))
                .map(|d| scroll::target(d, focused));
            let target = cx.weak_entity();
            row = row.child(bind_activate(tone, true, move |w, cx| {
                let _ = target.update(cx, |s, cx| s.execute(Action::Color(command), w, cx));
            }));
        }
        row
    }

    fn color_entry(&mut self, rgb_value: u32, width: f32, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let narrow = width < if p.interface.px(12.) > px(12.) { 266. } else { 232. };
        let mut formats = div().w_full().grid().grid_cols(if narrow { 2 } else { 4 }).gap_1();
        for (i, format) in ColorFormat::ALL.into_iter().enumerate() {
            let active = self.colors.format == format;
            formats = formats.child(
                self.color_button(Command::Format(format), format.label(), w, cx)
                    .aria_toggled(toggled(active))
                    .px_1()
                    .text_size(p.interface.px(12.))
                    .min_w_0()
                    .when(active, |d| {
                        d.bg(rgba(p.selection_bg()))
                            .child(p.icon(Icon::Check, compact::signal(p), 13.).ml_1())
                    })
                    .tooltip(move |w, cx| Tooltip::new(format!("{} · Ctrl+{}", format.hint(), i + 1)).build(w, cx)),
            );
        }
        let pending = self.colors.pending(cx);
        let focused = self.colors.field.read(cx).focus_handle(cx).is_focused(w);
        let input = crowbar_ui::component_input(&self.colors.field, w, cx);
        let set = if narrow {
            ButtonLabel::icon(Icon::Check, "Set color")
        } else {
            ButtonLabel::from("Set color")
        };
        let field = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().child(input))
            .child(
                self.color_button(Command::Pick, ButtonLabel::icon(Icon::Sample, "Eyedropper"), w, cx)
                    .w(px(30.))
                    .px_0()
                    .tooltip(|w, cx| Tooltip::new("Sample the draft wallpaper or palette").build(w, cx)),
            )
            .child(
                self.color_button(Command::Set, set, w, cx)
                    .when(narrow, |d| d.w(px(30.)).px_0())
                    .tooltip(|w, cx| Tooltip::new("Set this color · Enter").build(w, cx)),
            );
        let message = match self.colors.input(cx) {
            Err(error) => Some((error, p.danger)),
            Ok(swatch) if swatch.gamut_mapped || self.colors.session.mapped => {
                Some(("Chroma reduced to fit sRGB.", p.muted))
            }
            Ok(_) if pending => Some(("Enter to set · Esc to cancel", p.muted)),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(formats)
            .child(scroll::target(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(field)
                    .when_some(message, |d, (text, color)| {
                        d.child(
                            div()
                                .id("color-input-notice")
                                .role(Role::Status)
                                .aria_label(text)
                                .text_color(rgb(color))
                                .text_size(p.interface.px(12.))
                                .child(text),
                        )
                    }),
                focused,
            ))
            .child(self.color_ramp(rgb_value, w, cx))
    }

    fn color_detail(&mut self, draft: &Draft, width: f32, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let role = self.colors.role;
        let color = role.rgb(&draft.colors());
        let link = draft.plan.link(draft.variant, role);
        let locked = link == Link::Locked;
        let compact = width < 360.;
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                compact::color_sample(p, color)
                    .size(px(if compact { 34. } else { 48. }))
                    .rounded(px(9.))
                    .flex_none(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(p.interface.px(if compact { 15. } else { 20. }))
                            .font_weight(p.interface.emphasis())
                            .child(role.label()),
                    )
                    .child(
                        div()
                            .text_color(rgb(p.muted))
                            .font(p.mono.font())
                            .text_size(p.mono.px(12.))
                            .child(hex(color)),
                    ),
            )
            .when(!Workspace::wide(w), |d| {
                d.child(
                    self.color_button(
                        Command::Browse,
                        ButtonLabel::icon(Icon::ChevronDown, "Choose role"),
                        w,
                        cx,
                    )
                    .w(px(30.))
                    .px_0()
                    .tooltip(|w, cx| Tooltip::new("Choose role · Ctrl+G").build(w, cx)),
                )
            });
        let states = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .child(
                div()
                    .text_size(p.interface.px(12.))
                    .font_weight(p.interface.emphasis())
                    .text_color(rgb(compact::signal(p)))
                    .child(link.label()),
            )
            .child(div().flex_1())
            .when(link == Link::Custom, |d| {
                d.child(self.color_button(Command::Relink, "Relink", w, cx).px_1())
            })
            .child(
                self.color_button(Command::Lock, if locked { "Unlock" } else { "Lock" }, w, cx)
                    .px_1()
                    .tooltip(|w, cx| Tooltip::new("A lock holds this color in every tone.").build(w, cx)),
            );
        let companion = if let Some(other) = draft.plan.partner(draft.variant) {
            format!("View {}", other.label().to_lowercase())
        } else if draft.variant.is_dark() {
            "Generate light".into()
        } else {
            "Generate dark".into()
        };
        div()
            .flex()
            .flex_col()
            .w(px(width))
            .gap_2()
            .child(heading)
            .child(
                div()
                    .id("color-usage")
                    .role(Role::Status)
                    .aria_label(format!("{} · {}", role.label(), role.usage()))
                    .text_color(rgb(p.muted))
                    .child(role.usage()),
            )
            .child(states)
            .when(!locked, |d| d.child(self.color_entry(color, width, w, cx)))
            .when(locked, |d| {
                d.child(
                    div()
                        .text_color(rgb(p.muted))
                        .child("Held in every tone. Unlock to edit."),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_1()
                    .child(div().font_weight(p.interface.emphasis()).child(draft.variant.label()))
                    .child(
                        self.color_button(Command::Companion, companion, w, cx)
                            .px_1()
                            .tooltip(|w, cx| Tooltip::new("Open the linked companion tone · Ctrl+L").build(w, cx)),
                    ),
            )
    }

    pub(in crate::ui) fn color_workspace(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let Some(design) = &self.design else { return div() };
        let draft = self.colors.preview(design, cx);
        if let Page::Sample(picker) = self.colors.session.page {
            return self.eyedropper(&draft, picker, w, cx);
        }
        let correcting = self.colors.correcting();
        let wide = Workspace::wide(w) && !correcting;
        let list = self.colors.role_list(w);
        let mut body = div().flex_1().min_h_0().flex();
        if wide || list {
            body = body.child(self.color_roles(&draft, w, cx));
        }
        if !list {
            let room = f32::from(w.viewport_size().width) - if wide { 222. } else { 0. };
            let width = (room - if room > 440. { 40. } else { 16. }).min(940.);
            let split = width
                >= if self.palette.interface.px(12.) > px(12.) {
                    746.
                } else {
                    660.
                };
            let column = if split { (width - 24.) * 0.5 } else { width.min(560.) };
            let detail = if correcting {
                self.color_changes(&draft, column)
            } else {
                self.color_detail(&draft, column, w, cx)
            };
            let proof = self.color_example(&draft, column, w, cx);
            let checks = self.color_checks(&draft, if split { width } else { column }, w, cx);
            let panel = div()
                .flex()
                .when(!split, Styled::flex_col)
                .gap_6()
                .child(detail)
                .child(proof);
            let content = div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .py_3()
                .gap_4()
                .child(panel)
                .child(checks);
            let scroll = &self.colors.session.body;
            body = body.child(
                scroll::follow(div().child(content), scroll, !self.browsing, Some(&self.focus))
                    .id("color-inspector")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .on_scroll(cx.listener(|s, _, _, _| s.browsing = true)),
            );
        }
        body
    }
}
