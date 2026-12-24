// SPDX-License-Identifier: MIT
use super::{Command, Ink, Studio, WorkingTheme};
use crowbar_theme::{
    ThemeColors,
    editing::{Vision, measurements},
    hex,
    review::{self, Contrast},
};
use crowbar_ui::{ButtonLabel, Icon, UiPalette, compact};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

fn heading(p: UiPalette, title: impl Into<SharedString>) -> Div {
    div()
        .text_size(p.interface.px(15.))
        .font_weight(p.interface.emphasis())
        .child(title.into())
}

struct Example {
    colors: ThemeColors,
    role: Ink,
    vision: Vision,
    p: UiPalette,
}

impl Example {
    fn show(&self, ink: Ink) -> Rgba {
        rgb(self.vision.show(ink.rgb(&self.colors)))
    }

    fn word(&self, ink: Ink, text: impl Into<SharedString>) -> Div {
        div()
            .text_color(self.show(ink))
            .when(ink == self.role, Styled::underline)
            .child(text.into())
    }

    fn controls(&self, narrow: bool) -> Div {
        let color = &self.colors;
        let selected = self.vision.show(review::selection(color, color.surface));
        let text = if narrow {
            ["Go", "Over", "Hold"]
        } else {
            ["Save", "Hover", "Pressed"]
        };
        let fills = [Ink::Accent, Ink::Hover, Ink::Pressed]
            .into_iter()
            .zip(text)
            .map(|(ink, label)| {
                div()
                    .flex_1()
                    .min_w_0()
                    .rounded(px(5.))
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(self.show(ink))
                    .font_weight(self.p.interface.emphasis())
                    .when(self.role == ink, Styled::underline)
                    .child(self.word(Ink::OnAccent, label))
            });
        let row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .px(px(8.))
            .py(px(4.))
            .bg(rgb(selected))
            .border_2()
            .border_dashed()
            .border_color(self.show(Ink::Focus))
            .child(
                self.p
                    .icon(Icon::Check, self.vision.show(color.selection_tint()), 14.)
                    .flex_none(),
            )
            .child(self.word(Ink::Text, "Selected").when(
                matches!(self.role, Ink::Selection | Ink::Focus | Ink::Surface),
                Styled::underline,
            ))
            .when(!narrow, |d| {
                d.child(div().flex_1()).child(self.word(Ink::Muted, "3 items"))
            });
        let statuses = div()
            .flex()
            .gap(px(8.))
            .flex_wrap()
            .justify_between()
            .child(self.word(Ink::Success, "Ready"))
            .child(self.word(Ink::Warning, "Check"))
            .child(self.word(Ink::Danger, "Error"));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(8.))
            .rounded(px(8.))
            .bg(self.show(Ink::Elevated))
            .when(self.role == Ink::Elevated, Styled::underline)
            .child(div().flex().gap(px(4.)).children(fills))
            .child(div().bg(self.show(Ink::Surface)).rounded(px(6.)).child(row))
            .child(statuses)
    }

    fn code(&self, narrow: bool) -> Div {
        let code = div()
            .flex()
            .flex_wrap()
            .px(px(4.))
            .rounded(px(3.))
            .bg(self.show(Ink::Surface))
            .child(self.word(Ink::Keyword, "let "))
            .child(self.word(Ink::Text, "x = "))
            .child(self.word(Ink::String, "\"bay\""))
            .child(self.word(Ink::Punctuation, " + "))
            .child(self.word(Ink::Number, "7"))
            .child(self.word(Ink::Punctuation, ";"));
        let slots = self.colors.ansi.iter().enumerate().map(|(index, &value)| {
            div()
                .text_center()
                .text_color(rgb(self.vision.show(value)))
                .when(self.role.ansi_index() == Some(index), Styled::underline)
                .child(format!("{index:02}"))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(8.))
            .py(px(4.))
            .font(self.p.mono.font())
            .text_size(self.p.mono.px(12.))
            .child(self.word(Ink::Comment, "// Palette"))
            .child(code)
            .child(
                div()
                    .mt(px(4.))
                    .grid()
                    .grid_cols(if narrow { 4 } else { 8 })
                    .children(slots),
            )
    }

    fn view(&self, width: f32) -> Div {
        let narrow = width < self.p.text_size().grow(242.);
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .rounded(px(10.))
            .p(px(4.))
            .text_size(self.p.interface.px(if narrow { 11. } else { 12. }))
            .bg(self.show(Ink::Canvas))
            .border_1()
            .border_color(self.show(Ink::Line))
            .when(self.role == Ink::Line, Styled::border_2)
            .when(self.role == Ink::Canvas, Styled::underline)
            .child(self.controls(narrow))
            .child(self.code(narrow))
    }
}

impl super::Editor<'_> {
    pub(super) fn color_example(
        &mut self,
        theme: &WorkingTheme,
        width: f32,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Div {
        let p = self.palette;
        let vision = if self.colors.correcting() {
            Vision::Standard
        } else {
            self.colors.session.vision
        };
        let role = self.colors.role;
        let example = Example {
            colors: crate::ui::display(theme).colors,
            role,
            vision,
            p,
        };
        let label = if self.colors.correcting() {
            "After correction"
        } else {
            "Working preview"
        };
        let title = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(4.))
            .flex_wrap()
            .child(heading(p, label))
            .when(!self.colors.correcting(), |d| {
                d.child(
                    self.color_button(
                        Command::Vision,
                        ButtonLabel::leading(Icon::ChevronRight, format!("Vision · {}", vision.label())),
                        w,
                        cx,
                    )
                    .aria_description("Cycle through color vision simulations")
                    .px(px(4.))
                    .text_size(p.interface.px(12.))
                    .tooltip(|w, cx| Tooltip::new("Cycle through color vision simulations").build(w, cx)),
                )
            });
        div().w(px(width)).flex().flex_col().gap(px(8.)).child(title).child(
            div()
                .id("working-preview")
                .role(Role::Group)
                .aria_label(label)
                .aria_value(format!(
                    "{} · {} · {}",
                    theme.appearance.label(),
                    vision.label(),
                    role.label()
                ))
                .child(example.view(width)),
        )
    }
}

fn below(colors: &ThemeColors) -> usize {
    measurements(colors)
        .into_iter()
        .filter(|p| !p.contrast.passes())
        .count()
}

fn measurement(p: UiPalette, contrast: Contrast, index: usize, small: bool) -> Stateful<Div> {
    let pass = contrast.passes();
    let label = format!("{} on {}", contrast.role, contrast.ground);
    let ratio = (contrast.ratio() * 100.).floor() / 100.;
    let score = format!("{ratio:.2}:1 / {:.1}:1", contrast.minimum);
    let badge = if pass {
        p.icon(Icon::Check, compact::signal(p), 14.)
    } else {
        p.icon(Icon::Info, p.danger, 14.)
    };
    div()
        .id(("color-measurement", index))
        .role(Role::Status)
        .aria_label(contrast.to_string())
        .flex()
        .items_center()
        .gap(px(4.))
        .py(px(4.))
        .text_size(p.interface.px(12.))
        .child(badge.flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .gap(px(4.))
                .when(small, Styled::flex_col)
                .child(div().flex_1().min_w_0().child(label))
                .child(
                    div()
                        .font(p.mono.font())
                        .flex_none()
                        .text_size(p.mono.px(12.))
                        .text_color(rgb(if pass { p.muted } else { p.danger }))
                        .child(score),
                ),
        )
}

impl super::Editor<'_> {
    pub(super) fn color_checks(
        &mut self,
        theme: &WorkingTheme,
        width: f32,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Div {
        let p = self.palette;
        let role = self.colors.role;
        let correcting = self.colors.correcting();
        let vision = if correcting {
            Vision::Standard
        } else {
            self.colors.session.vision
        };
        let colors = theme.colors();
        let pairs = measurements(&colors);
        let count = pairs.len();
        let mut failures = 0;
        let mut visible = Vec::new();
        for pair in pairs {
            let contrast = pair.simulate(vision);
            if !contrast.passes() {
                failures += 1;
            } else if !pair.uses(role) {
                continue;
            }
            visible.push(contrast);
        }
        visible.sort_by(|a, b| (a.ratio() / a.minimum).total_cmp(&(b.ratio() / b.minimum)));
        let original = vision == Vision::Standard;
        let summary = if failures > 0 {
            format!("{failures} of {count} below target")
        } else {
            format!("All {count} pairs pass")
        };
        let title = if original { "Contrast" } else { "Simulated contrast" };
        let preview = original && !correcting && failures > 0;
        let repair = preview && theme.correction().is_some();
        let columns = width >= p.text_size().grow(650.);
        let small = width < p.text_size().grow(320.);
        let header = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .child(heading(p, title))
            .child(
                div()
                    .id("pairs-result")
                    .role(Role::Status)
                    .aria_label(summary.clone())
                    .text_color(rgb(if failures == 0 { p.muted } else { p.danger }))
                    .child(summary),
            )
            .when(repair, |d| {
                d.child(div().flex_1()).child(
                    self.color_button(Command::Correct, "Preview correction", w, cx)
                        .tooltip(|w, cx| Tooltip::new("Compare the corrected colors before using them").build(w, cx)),
                )
            });
        let hint = if preview && !repair {
            "No automatic correction available."
        } else if original {
            "Selected role and failing pairs · Measured / target"
        } else {
            "Simulated design colors · Return to Original to correct them."
        };
        let rows = visible
            .into_iter()
            .enumerate()
            .map(|(i, c)| measurement(p, c, i, small));
        div()
            .w(px(width))
            .flex()
            .flex_col()
            .gap(px(4.))
            .pb(px(8.))
            .child(header)
            .child(
                div()
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .child(hint),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(if columns { 2 } else { 1 })
                    .gap_x(px(20.))
                    .children(rows),
            )
    }

    pub(super) fn color_changes(&self, proposal: &WorkingTheme, width: f32) -> Div {
        let theme = &*self.theme;
        let p = self.palette;
        let old = theme.colors();
        let new = proposal.colors();
        let summary = format!("{} below target → {}", below(&old), below(&new));
        let pairs = Ink::ALL.iter().filter_map(|&role| {
            let from = role.rgb(&old);
            let to = role.rgb(&new);
            if from == to {
                return None;
            }
            let name = role.label();
            let link = proposal.plan.link(role).label();
            let chip = |v| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(compact::color_sample(p, v).size(px(15.)).rounded(px(4.)))
                    .child(hex(v))
            };
            let change = format!("{name} · {} → {} · {link}", hex(from), hex(to));
            Some(
                div()
                    .id(format!("repair-{role:?}"))
                    .role(Role::Status)
                    .aria_label(change)
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .py(px(4.))
                    .child(
                        div()
                            .font_weight(p.interface.emphasis())
                            .child(format!("{name} · {link}")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(4.))
                            .font(p.mono.font())
                            .text_size(p.mono.px(12.))
                            .child(chip(from))
                            .child("→")
                            .child(chip(to)),
                    ),
            )
        });
        div()
            .w(px(width))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(heading(p, "Correction preview"))
            .child(
                div()
                    .id("correction-summary")
                    .role(Role::Status)
                    .aria_label(summary.clone())
                    .child(summary),
            )
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .child("Undo restores all the changes together."),
            )
            .children(pairs)
    }
}
