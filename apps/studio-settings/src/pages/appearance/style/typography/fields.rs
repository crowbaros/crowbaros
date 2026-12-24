// SPDX-License-Identifier: MIT

use super::{Field, Rows, Settings, Tools, change, controls, tab_focus};
use crowbar_theme::typography::{Family, Font, Typography, Weight};
use crowbar_ui::compact::focus_ring;
use gpui::{Context, Div, FocusHandle, Window, div, prelude::*, rgb};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Interface,
    Monospace,
}

pub(super) struct Fields {
    pub(super) kind: Kind,
    sample: FocusHandle,
    family: Field,
    weight: Field,
    reset: FocusHandle,
}

impl Fields {
    pub(super) fn new(kind: Kind, cx: &mut Context<Settings>) -> Self {
        let (family, weight) = match kind {
            Kind::Interface => ("Interface family", "Interface weight"),
            Kind::Monospace => ("Monospace family", "Monospace weight"),
        };
        Self {
            kind,
            sample: cx.focus_handle(),
            family: Field::new(family, cx).caption("Family"),
            weight: Field::new(weight, cx).caption("Weight"),
            reset: tab_focus(cx),
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.sample.is_focused(window)
            || self.family.is_focused(window)
            || self.weight.is_focused(window)
            || self.reset.is_focused(window)
    }

    pub(super) fn prepare(&self, bundled: bool, w: &mut Window, cx: &mut Context<Settings>) {
        if bundled && self.reset.is_focused(w) {
            self.family.focus(w, cx);
        }
    }

    pub(super) fn header(&self, tools: &Tools<'_, '_>) -> Div {
        let p = tools.palette;
        div()
            .pl_2()
            .text_size(p.interface.px(14.))
            .font_weight(p.interface.emphasis())
            .child(match self.kind {
                Kind::Interface => "Interface",
                Kind::Monospace => "Monospace",
            })
    }

    pub(super) fn options(&self, tools: &Tools<'_, '_>, rows: &Rows<'_>, fonts: Typography, editable: bool) -> Div {
        match self.kind {
            Kind::Interface => self.rows(tools, rows, fonts.interface, editable, |fonts| &mut fonts.interface),
            Kind::Monospace => self.rows(tools, rows, fonts.monospace, editable, |fonts| &mut fonts.monospace),
        }
    }

    fn rows<F: Family + std::fmt::Display>(
        &self,
        tools: &Tools<'_, '_>,
        rows: &Rows<'_>,
        font: Font<F>,
        editable: bool,
        slot: fn(&mut Typography) -> &mut Font<F>,
    ) -> Div {
        const WEIGHTS: [Weight; 3] = [Weight::Regular, Weight::Semibold, Weight::Bold];
        let kind = self.kind;
        let (id, label) = match kind {
            Kind::Interface => ("reset-interface", "Reset interface font"),
            Kind::Monospace => ("reset-monospace", "Reset monospace font"),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(rows.row(
                &self.family,
                font.family.to_string(),
                F::ALL.iter().map(|family| (family.to_string(), *family == font.family)),
                move |this, index, cx| change(this, cx, |fonts| slot(fonts).family = F::ALL[index]),
            ))
            .child(rows.row(
                &self.weight,
                format!("{:?}", font.weight),
                WEIGHTS.map(|weight| (format!("{weight:?}"), weight == font.weight)),
                move |this, index, cx| change(this, cx, |fonts| slot(fonts).weight = WEIGHTS[index]),
            ))
            .when(font != Font::default(), |d| {
                d.child(
                    div().flex().child(
                        tools
                            .link(id, &self.reset, "Use default", editable, move |this, w, cx| {
                                let controls = controls(this);
                                controls.choices.hide();
                                controls.typography.fields(kind).family.focus(w, cx);
                                change(this, cx, |fonts| *slot(fonts) = Font::default());
                            })
                            .aria_label(label)
                            .aria_description("Use the bundled family at Regular weight.")
                            .bg(gpui::transparent_black())
                            .text_color(rgb(tools.palette.muted)),
                    ),
                )
            })
    }

    pub(super) fn focus_sample(
        &self,
        sample: gpui::Stateful<Div>,
        tools: &Tools<'_, '_>,
        stack: bool,
    ) -> gpui::Stateful<Div> {
        let focused = self.sample.is_focused(tools.window);
        sample
            .track_focus(&self.sample.clone().tab_stop(stack))
            .map(|d| crate::scroll::target(d, focused))
            .when(focused, |d| focus_ring(d, tools.palette))
    }
}
