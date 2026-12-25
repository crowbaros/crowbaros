// SPDX-License-Identifier: MIT
//! The row that stays in view above the page: its tabs or its name, and Undo.

use super::{
    state::AppearanceState,
    tools::{Tools, content_width},
};
use crate::{
    Settings,
    layout::Layout,
    pages::common::{fresh_click, tab_focus},
    theme::Palette,
};
use crowbar_ui::{
    ButtonLabel, Icon,
    compact::{focus_ring, signal},
};
use gpui::{Context, Div, FocusHandle, FontWeight, KeyDownEvent, Role, Stateful, Window, div, prelude::*, px, rgb};

const HEIGHT: f32 = 44.;
const COMPACT_HEIGHT: f32 = 30.;
pub(super) const BELOW: f32 = 8.;
const ROOM_FOR_FIXED_ROW: f32 = 300.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    Themes,
    Style,
}

impl Tab {
    const ALL: [Self; 2] = [Self::Themes, Self::Style];

    fn label(self) -> &'static str {
        match self {
            Self::Themes => "Themes",
            Self::Style => "Style & Text",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Themes => "themes-tab",
            Self::Style => "style-tab",
        }
    }
}

pub(super) struct Tabs {
    pub(super) current: Tab,
    focus: [FocusHandle; 2],
}

pub(in crate::pages) fn stays_in_view(window: &Window) -> bool {
    Layout::height(window) >= ROOM_FOR_FIXED_ROW
}

fn compact(p: Palette, window: &Window) -> bool {
    !stays_in_view(window) || content_width(window, p.text_size()) < 336.
}

fn height(p: Palette, window: &Window) -> f32 {
    p.grow(if compact(p, window) { COMPACT_HEIGHT } else { HEIGHT }).into()
}

pub(super) fn kept_in_view(p: Palette, window: &Window) -> f32 {
    if stays_in_view(window) { height(p, window) } else { 0. }
}

pub(super) fn scrolled_away(p: Palette, window: &Window) -> f32 {
    if stays_in_view(window) {
        0.
    } else {
        height(p, window) + BELOW
    }
}

impl Tabs {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            current: Tab::Themes,
            focus: [tab_focus(cx), cx.focus_handle()],
        }
    }

    pub(super) fn focus(&self) -> &FocusHandle {
        &self.focus[self.current as usize]
    }

    fn tab(&self, tab: Tab, compact: bool, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let Tools { palette: p, window, cx } = *tools;
        let selected = self.current == tab;
        let focus = self.focus[tab as usize].clone().tab_stop(selected);
        let focused = focus.is_focused(window);
        div()
            .id(tab.id())
            .role(Role::Tab)
            .aria_label(tab.label())
            .aria_selected(selected)
            .track_focus(&focus)
            .map(|d| crate::scroll::target(d, focused && !stays_in_view(window)))
            .relative()
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_size(p.interface.px(if compact { 13. } else { 14. }))
            .font_weight(if selected {
                FontWeight::BOLD
            } else {
                p.interface.emphasis()
            })
            .text_color(rgb(if selected { p.text } else { p.muted }))
            .when(!selected, |d| d.hover(move |s| s.text_color(rgb(p.text))))
            .child(
                div()
                    .px_1()
                    .rounded(px(5.))
                    .when(focused && window.last_input_was_keyboard(), |d| focus_ring(d, p))
                    .child(tab.label()),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(-1.))
                    .left_1()
                    .right_1()
                    .h(px(2.))
                    .rounded_full()
                    .when(selected, |d| d.bg(rgb(signal(p)))),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pages.wallpapers.appearance.open_tab(tab, window, cx);
            }))
    }

    pub(super) fn list(&self, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let compact = compact(tools.palette, tools.window);
        div()
            .id("appearance-tabs")
            .role(Role::TabList)
            .aria_label("Appearance")
            .ml(px(-4.))
            .h_full()
            .flex()
            .gap(px(if compact { 10. } else { 18. }))
            .on_key_down(tools.cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let tab = match event.keystroke.key.as_str() {
                    "left" => Tab::Themes,
                    "right" => Tab::Style,
                    _ => return,
                };
                cx.stop_propagation();
                this.pages.wallpapers.appearance.open_tab(tab, window, cx);
            }))
            .children(Tab::ALL.map(|tab| self.tab(tab, compact, tools)))
    }
}

pub(in crate::pages) fn page_name(name: &'static str, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let p = tools.palette;
    div()
        .id("page-name")
        .role(Role::Heading)
        .aria_label(name)
        .text_size(p.interface.px(if compact(p, tools.window) { 13. } else { 14. }))
        .font_weight(FontWeight::BOLD)
        .child(name)
}

pub(super) fn bar(state: &AppearanceState, undo: &FocusHandle, start: impl IntoElement, tools: &Tools<'_, '_>) -> Div {
    let Tools { palette: p, window, .. } = *tools;
    let reopen = state
        .apps_to_reopen()
        .filter(|_| tools.width() >= p.text_size().grow(560.));
    div()
        .flex_none()
        .flex()
        .items_center()
        .h(px(height(p, window)))
        .border_b_1()
        .border_color(gpui::rgba((p.text << 8) | 0x1c))
        .child(start)
        .child(div().flex_1())
        .when_some(reopen, |row, apps| {
            let text = format!("Reopen {apps} to see the change.");
            row.child(tools.status("reopen-apps", text, p.muted).mr_2())
        })
        .when(state.offers_undo(), |row| {
            row.child(
                tools
                    .fixed_link(
                        "undo-appearance",
                        undo,
                        ButtonLabel::leading(Icon::Undo, "Undo"),
                        true,
                        |this, window, cx| this.undo(&crate::Undo, window, cx),
                    )
                    .map(fresh_click)
                    .map(|b| crate::scroll::target(b, undo.is_focused(window) && !stays_in_view(window)))
                    .mr(px(-8.))
                    .bg(gpui::transparent_black())
                    .aria_label("Undo the last change")
                    .aria_description("Undo again to bring the change back. Ctrl Z")
                    .aria_keyshortcuts("Control+Z"),
            )
        })
}
