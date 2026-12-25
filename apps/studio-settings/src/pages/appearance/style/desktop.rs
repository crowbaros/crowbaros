// SPDX-License-Identifier: MIT

use super::{
    Page, Settings, Tools, edit,
    parts::{Choose, Group, Item, Measures, reveal, row, section},
    sample,
};
use crate::pages::common::tab_focus;
use crowbar_theme::style::{Border, Corners, Density, Size, Style, StyleEdits, StyleField, StyleSettings};
use crowbar_ui::ButtonLabel;
use gpui::{Context, Div, FocusHandle, Window, div, prelude::*, px};
use std::rc::Rc;

pub(super) struct Controls {
    style: Group,
    density: Group,
    tuning: [Group; 3],
    expand: FocusHandle,
    expanded: bool,
}

const TUNING: [StyleField; 3] = [StyleField::Corners, StyleField::FrameBorder, StyleField::BarAndDock];

fn values<T, const N: usize>(options: [T; N], slot: fn(&mut StyleEdits) -> &mut Option<T>) -> Vec<StyleEdits> {
    options
        .into_iter()
        .map(|value| {
            let mut edit = StyleEdits::default();
            *slot(&mut edit) = Some(value);
            edit
        })
        .collect()
}

fn options(field: StyleField) -> Vec<StyleEdits> {
    match field {
        StyleField::Style => values([Style::Crowbar, Style::Sharp, Style::Soft, Style::Minimal], |e| {
            &mut e.style
        }),
        StyleField::Density => values([Density::Compact, Density::Comfortable, Density::Spacious], |e| {
            &mut e.density
        }),
        StyleField::Corners => values(
            [Corners::Inherit, Corners::Square, Corners::Rounded, Corners::Soft],
            |e| &mut e.corners,
        ),
        StyleField::FrameBorder => values([Border::Inherit, Border::None, Border::Thin, Border::Bold], |e| {
            &mut e.frame_border
        }),
        StyleField::BarAndDock => values([Size::Inherit, Size::Small, Size::Medium, Size::Large], |e| {
            &mut e.bar_and_dock
        }),
    }
}

fn choose(field: StyleField) -> Choose {
    let edits = options(field);
    Rc::new(move |this: &mut Settings, at, cx| {
        edit(this, cx, |preferences| edits[at].apply(&mut preferences.visuals));
    })
}

fn candidates(field: StyleField, settings: StyleSettings) -> Vec<(StyleSettings, bool)> {
    options(field)
        .into_iter()
        .map(|edit| {
            let mut candidate = settings;
            edit.apply(&mut candidate);
            (candidate, candidate == settings)
        })
        .collect()
}

fn word(field: StyleField, candidate: StyleSettings) -> &'static str {
    match (field, field.value(candidate)) {
        (StyleField::BarAndDock, "Inherit") => "By density",
        (_, "Inherit") => "By style",
        (_, value) => value,
    }
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            style: Group::new("Style", 4, cx),
            density: Group::new("Density", 3, cx),
            tuning: TUNING.map(|field| Group::new(field.label(), 4, cx)),
            expand: tab_focus(cx),
            expanded: false,
        }
    }

    pub(super) fn focus(&self, chosen: StyleSettings, window: &mut Window, cx: &mut Context<Settings>) {
        let styles = candidates(StyleField::Style, chosen);
        let at = styles.iter().position(|(_, selected)| *selected).unwrap_or(0);
        self.style.focus(at, window, cx);
    }

    pub(super) fn collapse(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let inside = self.tuning.iter().any(|group| group.focused(window)) || self.expand.is_focused(window);
        if !self.expanded || !inside {
            return false;
        }
        self.expanded = false;
        window.focus(&self.expand, cx);
        cx.notify();
        true
    }

    pub(super) fn render(&self, page: &Page<'_>, m: Measures, tools: &Tools<'_, '_>) -> Div {
        let p = tools.palette;
        let settings = page.state.preferences().visuals;
        let four = m.choices >= f32::from(p.grow(380.));
        let height = if m.choices >= 480. { 76. } else { 60. };
        let styles = candidates(StyleField::Style, settings)
            .into_iter()
            .map(|(candidate, selected)| {
                let plain = StyleSettings {
                    style: candidate.style,
                    density: candidate.density,
                    ..Default::default()
                };
                Item::new(
                    StyleField::Style.value(candidate),
                    selected,
                    sample::corner(p, p.surface_style(plain), height),
                )
            })
            .collect();
        let density = candidates(StyleField::Density, settings)
            .into_iter()
            .map(|(candidate, selected)| (StyleField::Density.value(candidate), selected));
        section("Style", p)
            .child(self.style.pictures(
                styles,
                if four { 4 } else { 2 },
                page.editable,
                choose(StyleField::Style),
                tools,
            ))
            .when(sample::high_contrast(p), |d| {
                let text = "High contrast themes use bold borders and no shadows.";
                d.child(tools.status("high-contrast-style", text, p.muted))
            })
            .child(row(
                "Density",
                self.density
                    .words(density, page.editable, choose(StyleField::Density), tools),
                m,
                p,
            ))
            .child(self.expander(page.editable, tools))
            .when(self.expanded, |d| {
                d.children(TUNING.into_iter().zip(&self.tuning).map(|(field, group)| {
                    let words = candidates(field, settings)
                        .into_iter()
                        .map(|(candidate, selected)| (word(field, candidate), selected));
                    row(
                        field.label(),
                        group.words(words, page.editable, choose(field), tools),
                        m,
                        p,
                    )
                }))
            })
    }

    fn expander(&self, enabled: bool, tools: &Tools<'_, '_>) -> Div {
        div().flex().my(px(-6.)).child(
            tools
                .link(
                    "fine-tune",
                    &self.expand,
                    ButtonLabel::from("Fine-tune"),
                    enabled,
                    |this, window, cx| {
                        let desktop = &mut super::controls(this).desktop;
                        desktop.expanded ^= true;
                        window.focus(&desktop.expand, cx);
                        this.navigation.reveal = true;
                        cx.notify();
                    },
                )
                .aria_description("Corners, window borders, and bar and dock size")
                .aria_expanded(self.expanded)
                .map(|button| reveal(button, self.expand.is_focused(tools.window), 0.))
                .ml(px(-10.))
                .gap(px(6.))
                .bg(gpui::transparent_black())
                .child(crowbar_ui::compact::disclosure(tools.palette, self.expanded)),
        )
    }
}
