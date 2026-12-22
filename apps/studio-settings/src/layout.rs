use crowbar_theme::typography::TextSize;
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

    pub(crate) fn fullscreen_edge(window: &Window) -> f32 {
        if window.is_fullscreen() { 2. } else { 0. }
    }

    pub(crate) fn height(window: &Window) -> f32 {
        let title = if Self::has_titlebar(window) {
            crowbar_ui::TITLEBAR_HEIGHT
        } else {
            0.
        };
        f32::from(window.viewport_size().height) - title - 2. * Self::fullscreen_edge(window)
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

    pub(crate) const TAB: f32 = 34.;

    pub(crate) fn sidebar_has_room(tabs: usize, p: crate::theme::Palette, window: &Window) -> bool {
        const PADDING: f32 = 32.;
        const GAP: f32 = 4.;
        let tab = f32::from(p.grow(Self::TAB)) + GAP;
        let footer = f32::from(p.grow(20.)) + GAP;
        Self::height(window) >= PADDING + tab * tabs as f32 + footer
    }

    pub(crate) fn tight(window: &Window) -> bool {
        window.viewport_size().width < px(252.)
    }

    pub(crate) fn single_line_controls(window: &Window) -> bool {
        Self::height(window) < Self::PAGE_BAR + Self::ACTIONS + 66.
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

    pub(crate) fn sidebar(self, text: TextSize) -> f32 {
        if self == Self::Sidebar {
            text.grow(crowbar_ui::SIDEBAR_WIDTH)
        } else {
            0.
        }
    }
}

pub(crate) fn small(p: crate::theme::Palette, button: Stateful<Div>) -> Stateful<Div> {
    button
        .h(p.grow(24.))
        .flex_none()
        .px(px(5.))
        .rounded(px(6.))
        .whitespace_nowrap()
        .text_size(p.interface.px(12.))
}

pub(crate) fn quiet(p: crate::theme::Palette, button: Stateful<Div>) -> Stateful<Div> {
    crowbar_ui::compact::quiet_action(button, p).h(p.grow(32.))
}

pub(crate) fn disclosure(p: crate::theme::Palette, expanded: bool) -> impl IntoElement {
    let chevron = if expanded {
        crowbar_ui::Icon::ChevronUp
    } else {
        crowbar_ui::Icon::ChevronDown
    };
    p.icon(chevron, p.text, 12.).flex_none()
}
