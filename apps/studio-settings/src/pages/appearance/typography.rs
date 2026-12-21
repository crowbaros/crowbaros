// SPDX-License-Identifier: MIT

mod fields;
mod size;

use super::{
    AppearanceState, Settings, Tools,
    editor::{self, Editor},
};
use crate::pages::choices::Field;
use crowbar_theme::{
    personalization::{Resolved, Source},
    typography::{Font, FontEdits, Pairing, Typography},
};
use crowbar_ui::{FontBook, TEXT_BODY, TEXT_TECHNICAL, Typeface};
use fields::{Fields, Kind};
use gpui::{Context, Div, Role, Window, div, prelude::*, px, rgb};

fn change(this: &mut Settings, edit: FontEdits, cx: &mut Context<Settings>) {
    editor::edit(this, cx, |state| state.edit_fonts(edit));
}

pub(super) struct Controls {
    pair: Field,
    size: size::Stepper,
    interface: Fields,
    monospace: Fields,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            pair: Field::new("Font pair", cx),
            size: size::Stepper::new(cx),
            interface: Fields::new(Kind::Interface, cx),
            monospace: Fields::new(Kind::Monospace, cx),
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Settings>) {
        self.pair.focus(window, cx);
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.pair.is_focused(window)
            || self.size.focused(window)
            || self.interface.focused(window)
            || self.monospace.focused(window)
    }

    pub(super) fn prepare(&mut self, state: &AppearanceState, w: &mut Window, cx: &mut Context<Settings>) {
        if self.focused(w) {
            let local = state.typography().adjustment;
            self.interface.prepare(local.interface.is_some(), w, cx);
            self.monospace.prepare(local.monospace.is_some(), w, cx);
        }
    }

    fn fields(&self, kind: Kind) -> &Fields {
        match kind {
            Kind::Interface => &self.interface,
            Kind::Monospace => &self.monospace,
        }
    }

    pub(super) fn render(&self, editor: &Editor<'_, '_>) -> Div {
        let Editor {
            state,
            reader,
            ref tools,
            ref rows,
            editable,
            ..
        } = *editor;
        let Tools { palette: p, cx, .. } = *tools;
        let fonts = state.typography();
        let resolved = FontBook::current(cx).resolve(fonts);
        let hint = match (fonts.locked.interface, fonts.locked.monospace) {
            (Some(_), Some(_)) => Some("Both fonts are locked. Unlock either to use this theme’s choice."),
            (Some(_), None) => Some("Unlock the interface font to use this theme’s choice."),
            (None, Some(_)) => Some("Unlock the monospace font to use this theme’s choice."),
            (None, None) => None,
        };
        let pairing = Typography {
            adjustment: fonts.adjustment,
            ..Typography::default()
        }
        .requested()
        .pairing();
        let stack = tools.width() < 600.;
        div().flex().flex_col().child(
            div()
                .id("typography-details")
                .role(Role::Group)
                .aria_label("Typography details")
                .track_focus(reader)
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .bg(rgb(p.surface))
                .rounded(px(10.))
                .when(stack, Styled::p_2)
                .child(editor.heading("Typography"))
                .child(rows.row(
                    &self.pair,
                    pairing.map_or_else(|| "Custom".into(), |pair| format!("{pair:?}")),
                    Pairing::ALL.map(|pair| (format!("{pair:?}"), pairing == Some(pair))),
                    |this, index, cx| {
                        change(
                            this,
                            FontEdits {
                                pairing: Some(Pairing::ALL[index]),
                                ..FontEdits::default()
                            },
                            cx,
                        );
                    },
                ))
                .when_some(hint, |d, hint| {
                    d.child(
                        div()
                            .id("font-lock-hint")
                            .role(Role::Status)
                            .aria_label(hint)
                            .px_2()
                            .text_size(p.interface.px(12.))
                            .text_color(rgb(p.muted))
                            .child(hint),
                    )
                })
                .child(self.size.render(state.displayed().text_size, editable, tools))
                .child(
                    div()
                        .when(stack, |d| d.flex().flex_col().gap_1())
                        .when(!stack, |d| d.grid().grid_cols(2).gap_x_3().gap_y_1())
                        .children(column(
                            stack,
                            1,
                            self.interface.header(tools, fonts, editable),
                            preview(
                                &self.interface,
                                "Interface",
                                resolved.interface,
                                p.interface,
                                tools,
                                stack,
                            ),
                            self.interface.options(tools, rows, fonts, editable),
                        ))
                        .children(column(
                            stack,
                            2,
                            self.monospace.header(tools, fonts, editable),
                            preview(&self.monospace, "Monospace", resolved.monospace, p.mono, tools, stack),
                            self.monospace.options(tools, rows, fonts, editable),
                        )),
                ),
        )
    }
}

fn column(stack: bool, index: i16, header: Div, preview: Div, options: Div) -> [Div; 2] {
    let sample = div().flex().flex_col().gap_1().min_w_0().child(header).child(preview);
    if stack {
        [sample.when(index == 2, Styled::mt_2), options]
    } else {
        [
            sample.col_start(index).row_start(1),
            options.min_w_0().col_start(index).row_start(2),
        ]
    }
}

fn preview<F: std::fmt::Display>(
    fields: &Fields,
    role: &'static str,
    font: Resolved<Font<F>>,
    face: Typeface,
    tools: &Tools<'_, '_>,
    stack: bool,
) -> Div {
    let p = tools.palette;
    let compact = tools.width() < 320. || crate::layout::Layout::short(tools.window);
    let (size, example) = match (fields.kind, compact) {
        (Kind::Interface, false) => (TEXT_BODY, "Search files and folders"),
        (Kind::Interface, true) => (TEXT_BODY, "Search files"),
        (Kind::Monospace, false) => (TEXT_TECHNICAL, "0O  1lI  { 42 }  ~/src"),
        (Kind::Monospace, true) => (TEXT_TECHNICAL, "0O 1lI {42} ~/src"),
    };
    let mut source = match font.choice_source {
        Source::Locked => format!("{:?} · {}", font.value.weight, font.choice_source.label()),
        source => source.label().to_owned(),
    };
    if let Some(note) = FontBook::current(tools.cx).weight_note(face.family) {
        source.push_str(" · ");
        source.push_str(note);
    }
    let missing = font.source == Source::Fallback;
    let detail = if missing {
        format!(
            "{} unavailable · Using {} · {source}",
            font.choice.family, font.value.family
        )
    } else {
        source.clone()
    };
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1()
        .child(
            fields.focus_sample(
                div()
                    .id((gpui::ElementId::from("font-sample"), role))
                    .debug_selector(move || role.into())
                    .role(Role::Group)
                    .aria_label(format!("{role} preview: {}", font.value))
                    .aria_description(detail.clone())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .when(compact, |d| d.gap_0().px_1().py(px(2.)))
                    .rounded(px(7.))
                    .bg(rgb(p.canvas))
                    .font(face.font())
                    .child(
                        div()
                            .text_size(face.px(if compact { 13. } else { 20. }))
                            .line_height(face.line(if compact { 20. } else { 30. }))
                            .child(face.family),
                    )
                    .child(
                        div()
                            .text_size(face.px(size))
                            .line_height(face.line(if compact { 19. } else { 22. }))
                            .child(example),
                    )
                    .when(compact && missing, |d| {
                        d.child(
                            div()
                                .font(p.interface.font())
                                .text_size(p.interface.px(11.))
                                .line_height(p.interface.line(16.))
                                .text_color(rgb(p.muted))
                                .child(format!("Missing {}", font.choice.family)),
                        )
                    }),
                tools,
                stack,
            ),
        )
        .child(
            div()
                .id((gpui::ElementId::from("font-source"), role))
                .role(Role::Status)
                .aria_label(format!("{role}: {detail}"))
                .text_size(p.interface.px(12.))
                .px_2()
                .text_color(rgb(p.muted))
                .child(if compact { source } else { detail }),
        )
}
