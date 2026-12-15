// SPDX-License-Identifier: MIT

mod fields;

use super::{AppearanceState, Settings, Tools};
use crate::pages::choices::{Choices, Field};
use crowbar_theme::{
    personalization::{Resolved, Source},
    typography::{Font, FontEdits, Pairing, Typography},
};
use crowbar_ui::{FontBook, TEXT_BODY, TEXT_TECHNICAL, Typeface};
use fields::{Fields, Kind};
use gpui::{Context, Div, FocusHandle, Role, ScrollHandle, Window, div, prelude::*, px, rgb};

fn change(this: &mut Settings, edit: FontEdits, cx: &mut Context<Settings>) {
    let state = &mut this.pages.appearance.state;
    if state.in_flight() || state.load_error || this.close_guard.confirming_close {
        return;
    }
    state.edit_fonts(edit);
    this.navigation.reveal = true;
    state.mark_changed();
    state.log_preview();
    this.close_guard.keep_editing();
    cx.notify();
}

pub(super) struct Controls {
    pub(super) choices: Choices,
    pair: Field,
    interface: Fields,
    monospace: Fields,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            choices: Choices::default(),
            pair: Field::new("Font pair", cx),
            interface: Fields::new(Kind::Interface, cx),
            monospace: Fields::new(Kind::Monospace, cx),
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Settings>) {
        self.pair.focus(window, cx);
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.pair.is_focused(window) || self.interface.focused(window) || self.monospace.focused(window)
    }

    pub(super) fn prepare(&mut self, state: &AppearanceState, w: &mut Window, cx: &mut Context<Settings>) {
        self.choices.prepare(w);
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

    pub(super) fn render(
        &self,
        state: &AppearanceState,
        scroll: &ScrollHandle,
        reader: &FocusHandle,
        back: &FocusHandle,
        tools: Tools<'_, '_>,
    ) -> Div {
        let Tools { palette: p, window, cx } = tools;
        let editable = !state.in_flight() && !state.load_error;
        let fonts = state.typography();
        let resolved = FontBook::current(cx).resolve(fonts);
        let hint = match (fonts.locked.interface, fonts.locked.monospace) {
            (Some(_), Some(_)) => Some("Both fonts are locked. Unlock either to use this theme’s choice."),
            (Some(_), None) => Some("Unlock the interface font to use this theme’s choice."),
            (None, Some(_)) => Some("Unlock the monospace font to use this theme’s choice."),
            (None, None) => None,
        };
        let rows = self
            .choices
            .rows(
                |this| &mut this.pages.appearance.inspector.typography.choices,
                editable,
                p,
                window,
                cx,
            )
            .within(scroll, reader);
        let pairing = Typography {
            adjustment: fonts.adjustment,
            ..Typography::default()
        }
        .requested()
        .pairing();
        let stack = super::content_width(window) < 600.;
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
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .pl_2()
                                .text_size(p.interface.px(15.))
                                .font_weight(p.interface.emphasis())
                                .child("Typography"),
                        )
                        .child(
                            tools.link("typography-back", back, "‹ Theme details", true, |this, w, cx| {
                                this.pages.appearance.show_details(w, cx);
                                this.navigation.reveal = true;
                            }),
                        ),
                )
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
                .child(
                    div()
                        .when(stack, |d| d.flex().flex_col().gap_1())
                        .when(!stack, |d| d.grid().grid_cols(2).gap_x_3().gap_y_1())
                        .children(column(
                            stack,
                            1,
                            self.interface.header(&tools, fonts, editable),
                            preview(
                                &self.interface,
                                "Interface",
                                resolved.interface,
                                p.interface,
                                &tools,
                                stack,
                            ),
                            self.interface.options(&tools, &rows, fonts, editable),
                        ))
                        .children(column(
                            stack,
                            2,
                            self.monospace.header(&tools, fonts, editable),
                            preview(&self.monospace, "Monospace", resolved.monospace, p.mono, &tools, stack),
                            self.monospace.options(&tools, &rows, fonts, editable),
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
    let compact = super::content_width(tools.window) < 320. || crate::layout::Layout::short(tools.window);
    let (size, example) = match (fields.kind, compact) {
        (Kind::Interface, false) => (TEXT_BODY, "Search files and folders"),
        (Kind::Interface, true) => (TEXT_BODY, "Search files"),
        (Kind::Monospace, false) => (TEXT_TECHNICAL, "0O  1lI  { 42 }  ~/src"),
        (Kind::Monospace, true) => (TEXT_TECHNICAL, "0O 1lI {42} ~/src"),
    };
    let mut source = match font.choice_source {
        Source::Locked => format!(
            "{:?} · {:?} · {}",
            font.value.size,
            font.value.weight,
            font.choice_source.label()
        ),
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
                            .line_height(px(if compact { 20. } else { 30. }))
                            .child(face.family),
                    )
                    .child(
                        div()
                            .text_size(face.px(size))
                            .line_height(px(if compact { 19. } else { 22. }))
                            .child(example),
                    )
                    .when(compact && missing, |d| {
                        d.child(
                            div()
                                .font(p.interface.font())
                                .text_size(p.interface.px(11.).min(px(12.)))
                                .line_height(px(16.))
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
