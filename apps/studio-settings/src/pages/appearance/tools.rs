// SPDX-License-Identifier: MIT

use crate::{Settings, layout, scroll, theme::Palette};
use crowbar_theme::typography::TextSize;
use crowbar_ui::{ButtonLabel, ButtonVariant, action_button, compact::focus_ring};
use gpui::{Context, Div, FocusHandle, Role, Stateful, StyleRefinement, Window, div, prelude::*, px, rgb};

pub(crate) fn short_window(window: &Window) -> bool {
    window.viewport_size().height < px(704.)
}

pub(crate) fn content_width(window: &Window, text: TextSize) -> f32 {
    let viewport = window.viewport_size();
    let limit = (756. + (f32::from(viewport.height) - 720.) * 1.35).clamp(756., 1056.);
    let layout = layout::Layout::fit(window);
    (f32::from(viewport.width) - layout.sidebar(text) - 2. * layout.inset(window)).clamp(1., limit)
}

pub(super) fn compact_height(footer: bool, window: &Window) -> f32 {
    use layout::Layout;
    Layout::height(window) - Layout::PAGE_BAR - if footer { Layout::ACTIONS } else { 0. }
}

pub(super) fn choice_hover(style: StyleRefinement) -> StyleRefinement {
    style.underline()
}

pub(super) struct Hint(pub(super) gpui::SharedString, pub(super) Palette);

impl gpui::Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .rounded(px(7.))
            .bg(rgb(self.1.surface_elevated))
            .text_color(rgb(self.1.text))
            .text_size(self.1.interface.px(13.))
            .max_w(self.1.grow(276.))
            .shadow_md()
            .child(self.0.clone())
    }
}

pub(super) struct Tools<'a, 'b> {
    pub(super) palette: Palette,
    pub(super) window: &'a Window,
    pub(super) cx: &'a Context<'b, Settings>,
}

impl Tools<'_, '_> {
    pub(super) fn width(&self) -> f32 {
        content_width(self.window, self.palette.text_size())
    }

    pub(super) fn status(&self, id: impl Into<gpui::ElementId>, text: impl Into<String>, color: u32) -> Stateful<Div> {
        let text = text.into();
        div()
            .id(id)
            .role(Role::Status)
            .aria_label(text.clone())
            .text_size(self.palette.interface.px(12.))
            .text_color(rgb(color))
            .min_w_0()
            .child(text)
    }

    pub(super) fn link(
        &self,
        id: &'static str,
        focus: &FocusHandle,
        title: impl Into<ButtonLabel>,
        enabled: bool,
        activate: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
    ) -> Stateful<Div> {
        let view = self.cx.weak_entity();
        let button = action_button(
            id,
            focus,
            title,
            self.palette,
            self.window,
            ButtonVariant::Ghost,
            enabled,
            move |window, cx| {
                let _ = view.update(cx, |this, cx| activate(this, window, cx));
            },
        );
        let focused = focus.is_focused(self.window);
        let button = layout::quiet(self.palette, button)
            .border_t_0()
            .border_b_0()
            .when(self.width() < 400., |b| layout::small(self.palette, b))
            .when(focused, |b| focus_ring(b, self.palette));
        scroll::target(button, focused)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hovered_choice_borders_stay_legible_on_light_canvas() {
        let hover = super::choice_hover(gpui::StyleRefinement::default());
        let opacity = f64::from(hover.opacity.unwrap_or(1.0));
        for theme in crowbar_theme::builtin_themes() {
            let c = theme.colors;
            let shown = crowbar_theme::mix(c.canvas, c.line, opacity);
            assert!(crowbar_theme::contrast_ratio(shown, c.canvas) >= 3., "{}", theme.id);
        }
    }
}
