// SPDX-License-Identifier: MIT

use super::{Settings, Tools, change};
use crate::pages::{
    choices::{Field, Rows},
    common::{tab_focus, toggled},
};
use crowbar_theme::typography::{FontEdits, Interface, Monospace, Reset, Size, Typography, Weight};
use crowbar_ui::{compact::focus_ring, toggle_pill};
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, rgb};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Interface,
    Monospace,
}

pub(super) struct Fields {
    pub(super) kind: Kind,
    lock: FocusHandle,
    sample: FocusHandle,
    family: Field,
    size: Field,
    weight: Field,
    reset: FocusHandle,
}

impl Fields {
    pub(super) fn new(kind: Kind, cx: &mut Context<Settings>) -> Self {
        let (family, size, weight) = match kind {
            Kind::Interface => ("Interface family", "Interface size", "Interface weight"),
            Kind::Monospace => ("Monospace family", "Monospace size", "Monospace weight"),
        };
        Self {
            kind,
            lock: tab_focus(cx),
            sample: cx.focus_handle(),
            family: Field::new(family, cx).caption("Family"),
            size: Field::new(size, cx).caption("Size"),
            weight: Field::new(weight, cx).caption("Weight"),
            reset: tab_focus(cx),
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.lock.is_focused(window)
            || self.sample.is_focused(window)
            || self.family.is_focused(window)
            || self.size.is_focused(window)
            || self.weight.is_focused(window)
            || self.reset.is_focused(window)
    }

    pub(super) fn prepare(&self, adjusted: bool, w: &mut Window, cx: &mut Context<Settings>) {
        if !adjusted && self.reset.is_focused(w) {
            self.family.focus(w, cx);
        }
    }

    fn lock(&self, tools: &Tools<'_, '_>, on: bool, editable: bool) -> gpui::Stateful<Div> {
        let kind = self.kind;
        let (id, label) = match kind {
            Kind::Interface => ("lock-interface", "Lock interface font"),
            Kind::Monospace => ("lock-monospace", "Lock monospace font"),
        };
        tools
            .link(id, &self.lock, "Lock", editable, move |this, w, cx| {
                this.pages.appearance.inspector.choices.hide();
                let controls = &this.pages.appearance.inspector.typography;
                w.focus(&controls.fields(kind).lock, cx);
                let mut edit = FontEdits::default();
                match kind {
                    Kind::Interface => edit.lock_interface = Some(!on),
                    Kind::Monospace => edit.lock_monospace = Some(!on),
                }
                change(this, edit, cx);
            })
            .role(Role::Switch)
            .aria_label(label)
            .aria_description(
                "Keep the chosen family, size and weight across themes. Unlock to use this theme’s settings.",
            )
            .aria_toggled(toggled(on))
            .bg(gpui::transparent_black())
            .gap_2()
            .child(toggle_pill(on, tools.palette))
    }

    pub(super) fn header(&self, tools: &Tools<'_, '_>, fonts: Typography, editable: bool) -> Div {
        let p = tools.palette;
        let (title, locked) = match self.kind {
            Kind::Interface => ("Interface", fonts.locked.interface.is_some()),
            Kind::Monospace => ("Monospace", fonts.locked.monospace.is_some()),
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap_1()
            .pl_2()
            .child(
                div()
                    .text_size(p.interface.px(14.))
                    .font_weight(p.interface.emphasis())
                    .child(title),
            )
            .child(self.lock(tools, locked, editable))
    }

    pub(super) fn options(&self, tools: &Tools<'_, '_>, rows: &Rows<'_>, fonts: Typography, editable: bool) -> Div {
        let kind = self.kind;
        let local = fonts.adjustment;
        let (family, size, weight, modified) = match kind {
            Kind::Interface => {
                let value = local.interface.unwrap_or_default();
                let family = row(
                    rows,
                    &self.family,
                    value.family,
                    [
                        Interface::Manrope,
                        Interface::Inter,
                        Interface::IbmPlexSans,
                        Interface::SpaceGrotesk,
                        Interface::SourceSans3,
                    ],
                    |v| v.to_string(),
                    |e, v| e.interface_family = Some(v),
                );
                (family, value.size, value.weight, local.interface.is_some())
            }
            Kind::Monospace => {
                let value = local.monospace.unwrap_or_default();
                let family = row(
                    rows,
                    &self.family,
                    value.family,
                    [
                        Monospace::IbmPlexMono,
                        Monospace::JetBrainsMono,
                        Monospace::SpaceMono,
                        Monospace::SourceCodePro,
                    ],
                    |v| v.to_string(),
                    |e, v| e.monospace_family = Some(v),
                );
                (family, value.size, value.weight, local.monospace.is_some())
            }
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(family)
            .child(row(
                rows,
                &self.size,
                size,
                [Size::Small, Size::Medium, Size::Large],
                |s| format!("{s:?}"),
                move |e, v| match kind {
                    Kind::Interface => e.interface_size = Some(v),
                    Kind::Monospace => e.monospace_size = Some(v),
                },
            ))
            .child(row(
                rows,
                &self.weight,
                weight,
                [Weight::Regular, Weight::Semibold, Weight::Bold],
                |w| format!("{w:?}"),
                move |e, v| match kind {
                    Kind::Interface => e.interface_weight = Some(v),
                    Kind::Monospace => e.monospace_weight = Some(v),
                },
            ))
            .when(modified, |d| {
                let (reset, id, label) = match kind {
                    Kind::Interface => (Reset::Interface, "reset-interface", "Reset interface font"),
                    Kind::Monospace => (Reset::Monospace, "reset-monospace", "Reset monospace font"),
                };
                d.child(
                    div().flex().child(
                        tools
                            .link(id, &self.reset, "Use default", editable, move |this, w, cx| {
                                this.pages.appearance.inspector.choices.hide();
                                let controls = &this.pages.appearance.inspector.typography;
                                controls.fields(kind).family.focus(w, cx);
                                change(
                                    this,
                                    FontEdits {
                                        reset: Some(reset),
                                        ..FontEdits::default()
                                    },
                                    cx,
                                );
                            })
                            .aria_label(label)
                            .aria_description("Clear this theme’s family, size and weight. Keep any lock.")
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

fn row<T: Copy + Eq + 'static, const N: usize>(
    rows: &Rows<'_>,
    field: &Field,
    current: T,
    choices: [T; N],
    label: fn(T) -> String,
    assign: impl Fn(&mut FontEdits, T) + 'static,
) -> Div {
    rows.row(
        field,
        label(current),
        choices.map(|v| (label(v), v == current)),
        move |this, index, cx| {
            let mut edit = FontEdits::default();
            assign(&mut edit, choices[index]);
            change(this, edit, cx);
        },
    )
}
