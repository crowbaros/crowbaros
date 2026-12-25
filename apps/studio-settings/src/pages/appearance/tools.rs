// SPDX-License-Identifier: MIT

use crate::{Settings, layout, pages::common::toggled, scroll, theme::Palette};
use crowbar_theme::typography::TextSize;
use crowbar_ui::{ButtonLabel, ButtonVariant, action_button, compact::focus_ring};
use gpui::{Context, Div, FocusHandle, FontWeight, Role, Stateful, Window, div, prelude::*, px, rgb};

pub(crate) fn short_window(window: &Window) -> bool {
    window.viewport_size().height < px(704.)
}

pub(crate) fn content_width(window: &Window, text: TextSize) -> f32 {
    let layout = layout::Layout::fit(window);
    let width = f32::from(window.viewport_size().width);
    (width - layout.sidebar(text) - 2. * layout.inset(window)).max(1.)
}

pub(in crate::pages) struct Hint(pub(in crate::pages) gpui::SharedString, pub(in crate::pages) Palette);

impl gpui::Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        hint(self.0.clone(), self.1)
    }
}

fn hint(text: gpui::SharedString, p: Palette) -> Div {
    div()
        .px_3()
        .py_2()
        .rounded(px(7.))
        .bg(rgb(p.surface_elevated))
        .text_color(rgb(p.text))
        .font(p.interface.font())
        .text_size(p.interface.px(13.))
        .line_height(p.interface.line(18.))
        .max_w(p.grow(276.))
        .shadow_md()
        .child(text)
}

pub(in crate::pages) struct Tools<'a, 'b> {
    pub(in crate::pages) palette: Palette,
    pub(in crate::pages) window: &'a Window,
    pub(in crate::pages) cx: &'a Context<'b, Settings>,
}

impl Tools<'_, '_> {
    pub(in crate::pages) fn width(&self) -> f32 {
        content_width(self.window, self.palette.text_size())
    }

    pub(in crate::pages) fn lines(&self, text: &str, size: f32, weight: FontWeight, width: f32) -> usize {
        let text = gpui::SharedString::from(text.to_owned());
        let run = gpui::TextRun {
            len: text.len(),
            font: gpui::Font {
                weight,
                ..self.palette.interface.font()
            },
            ..Default::default()
        };
        let size = self.palette.interface.px(size);
        let shaped = self
            .window
            .text_system()
            .shape_text(text, size, &[run], Some(px(width)), None);
        shaped.map_or(1, |lines| {
            lines.iter().map(|line| line.wrap_boundaries().len() + 1).sum()
        })
    }

    pub(in crate::pages) fn status(
        &self,
        id: impl Into<gpui::ElementId>,
        text: impl Into<String>,
        color: u32,
    ) -> Stateful<Div> {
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

    pub(in crate::pages) fn chip(
        &self,
        id: &'static str,
        focus: &FocusHandle,
        (label, name): (&'static str, &'static str),
        chosen: bool,
        choose: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
    ) -> Stateful<Div> {
        let Tools { palette: p, window, cx } = *self;
        let focus = focus.clone().tab_stop(chosen);
        let focused = focus.is_focused(window);
        div()
            .id(id)
            .role(Role::RadioButton)
            .aria_label(name)
            .aria_toggled(toggled(chosen))
            .track_focus(&focus)
            .map(|d| scroll::target(d, focused))
            .h(p.grow(28.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(7.))
            .cursor_pointer()
            .text_size(p.interface.px(13.))
            .font_weight(p.interface.emphasis())
            .text_color(rgb(if chosen { p.text } else { p.muted }))
            .when(chosen, |d| d.bg(gpui::rgba((p.text << 8) | 0x1c)))
            .when(!chosen, |d| {
                d.hover(move |s| s.text_color(rgb(p.text)).bg(rgb(p.surface)))
            })
            .when(focused && window.last_input_was_keyboard(), |d| focus_ring(d, p))
            .on_click(cx.listener(move |this, _, window, cx| choose(this, window, cx)))
            .child(label)
    }

    pub(in crate::pages) fn action(
        &self,
        id: &'static str,
        focus: &FocusHandle,
        label: &'static str,
        variant: ButtonVariant,
        enabled: bool,
        activate: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
    ) -> Stateful<Div> {
        let view = self.cx.weak_entity();
        let button = action_button(
            id,
            focus,
            label,
            self.palette,
            self.window,
            variant,
            enabled,
            move |window, cx| {
                let _ = view.update(cx, |this, cx| activate(this, window, cx));
            },
        );
        let focused = focus.is_focused(self.window);
        scroll::target(button, focused).when(focused, |b| focus_ring(b, self.palette))
    }

    pub(in crate::pages) fn link(
        &self,
        id: impl Into<gpui::ElementId>,
        focus: &FocusHandle,
        title: impl Into<ButtonLabel>,
        enabled: bool,
        activate: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
    ) -> Stateful<Div> {
        scroll::target(
            self.fixed_link(id, focus, title, enabled, activate),
            focus.is_focused(self.window),
        )
    }

    pub(in crate::pages) fn fixed_link(
        &self,
        id: impl Into<gpui::ElementId>,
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
        layout::quiet(self.palette, button)
            .border_t_0()
            .border_b_0()
            .when(self.width() < 400., |b| layout::small(self.palette, b))
            .when(focused, |b| focus_ring(b, self.palette))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tooltip_uses_the_font_of_the_page() {
        let p = Palette::default();
        let family = hint("Nightwatch".into(), p).style().text.font_family.clone();
        assert_eq!(family, Some(p.interface.font().family));
    }
}
