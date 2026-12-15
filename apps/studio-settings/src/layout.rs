use gpui::{Div, Stateful, Window, prelude::*, px};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Sidebar,
    Compact,
    SingleRow,
}

impl Layout {
    pub(crate) const PAGE_BAR: f32 = 30.;
    pub(crate) const ACTIONS: f32 = 32.;

    pub(crate) fn has_titlebar(window: &Window) -> bool {
        !window.is_fullscreen() && window.window_decorations() != gpui::Decorations::Server
    }

    pub(crate) fn height(window: &Window) -> f32 {
        let title = if Self::has_titlebar(window) {
            crowbar_ui::TITLEBAR_HEIGHT
        } else {
            0.
        };
        f32::from(window.viewport_size().height) - title
    }

    pub(crate) fn fit(window: &Window) -> Self {
        let height = Self::height(window);
        if height < 88. {
            Self::SingleRow
        } else if window.viewport_size().width < px(704.) || height < 440. {
            Self::Compact
        } else {
            Self::Sidebar
        }
    }

    pub(crate) fn short(window: &Window) -> bool {
        Self::height(window) < Self::PAGE_BAR + Self::ACTIONS + 90.
    }

    pub(crate) fn inset(self, window: &Window) -> f32 {
        match self {
            Self::Sidebar => 24.,
            _ if window.viewport_size().width < px(356.) => 16.,
            _ => 18.,
        }
    }

    pub(crate) fn sidebar(self) -> f32 {
        if self == Self::Sidebar {
            crowbar_ui::SIDEBAR_WIDTH
        } else {
            0.
        }
    }
}

pub(crate) fn small(p: crate::theme::Palette, button: Stateful<Div>) -> Stateful<Div> {
    button
        .h(px(24.))
        .flex_none()
        .px(px(5.))
        .rounded(px(6.))
        .whitespace_nowrap()
        .text_size(p.interface.px(12.))
}

pub(crate) fn disclosure(expanded: bool) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let at = |x: f32, y: f32| bounds.origin + gpui::point(px(x), px(if expanded { 12. - y } else { y }));
            let mut chevron = gpui::PathBuilder::stroke(px(1.5));
            chevron.move_to(at(2., 4.));
            chevron.line_to(at(6., 8.));
            chevron.line_to(at(10., 4.));
            if let Ok(path) = chevron.build() {
                window.paint_path(path, window.text_style().color);
            }
        },
    )
    .size(px(12.))
}
