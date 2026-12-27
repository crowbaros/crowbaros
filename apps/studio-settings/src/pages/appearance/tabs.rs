// SPDX-License-Identifier: MIT
//! The row that stays in view above the page: its tabs and Undo.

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
use crowbar_actions::appearance::WallpaperTarget;
use crowbar_ui::{
    ButtonLabel, Icon,
    compact::{TextTab, text_tab, text_tabs},
};
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Stateful, Window, div, prelude::*, px};

const HEIGHT: f32 = 44.;
const COMPACT_HEIGHT: f32 = 30.;
pub(super) const BELOW: f32 = 8.;
const ROOM_FOR_FIXED_ROW: f32 = 300.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    Themes,
    Style,
}

pub(in crate::pages) trait View: Copy + PartialEq + 'static {
    const ALL: [Self; 2];
    const LIST: (&'static str, &'static str);

    fn label(self) -> &'static str;
    fn id(self) -> &'static str;
    fn open(self, settings: &mut Settings, window: &mut Window, cx: &mut Context<Settings>);
}

impl View for Tab {
    const ALL: [Self; 2] = [Self::Themes, Self::Style];
    const LIST: (&'static str, &'static str) = ("appearance-tabs", "Appearance");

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

    fn open(self, settings: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
        settings.pages.wallpapers.appearance.open_tab(self, window, cx);
    }
}

impl View for WallpaperTarget {
    const ALL: [Self; 2] = [Self::Desktop, Self::Lock];
    const LIST: (&'static str, &'static str) = ("wallpaper-tabs", "Wallpapers");

    fn label(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::Lock => "Lock Screen",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Desktop => "desktop-tab",
            Self::Lock => "lock-screen-tab",
        }
    }

    fn open(self, settings: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
        settings.pages.wallpapers.open_tab(self, window, cx);
    }
}

pub(in crate::pages) struct Tabs<T> {
    pub(in crate::pages) current: T,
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

impl<T: View> Tabs<T> {
    pub(in crate::pages) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            current: T::ALL[0],
            focus: [tab_focus(cx), cx.focus_handle()],
        }
    }

    pub(in crate::pages) fn focus(&self) -> &FocusHandle {
        &self.focus[usize::from(self.current != T::ALL[0])]
    }

    fn tab(&self, index: usize, compact: bool, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let tab = T::ALL[index];
        let Tools { palette: p, window, cx } = *tools;
        let selected = self.current == tab;
        let focus = self.focus[index].clone().tab_stop(selected);
        let shown = TextTab {
            id: tab.id().into(),
            label: tab.label().into(),
            selected,
            focus: &focus,
        };
        let open = cx.listener(move |this: &mut Settings, _, window, cx| tab.open(this, window, cx));
        text_tab(shown, compact, p, window, open)
            .map(|d| crate::scroll::target(d, focus.is_focused(window) && !stays_in_view(window)))
    }

    pub(in crate::pages) fn list(&self, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let compact = compact(tools.palette, tools.window);
        let (id, name) = T::LIST;
        text_tabs(id, name, compact)
            .ml(px(-4.))
            .h_full()
            .on_key_down(
                tools
                    .cx
                    .listener(|this: &mut Settings, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.modifiers.modified() {
                            return;
                        }
                        let tab = match event.keystroke.key.as_str() {
                            "left" => T::ALL[0],
                            "right" => T::ALL[1],
                            _ => return,
                        };
                        cx.stop_propagation();
                        tab.open(this, window, cx);
                    }),
            )
            .children([0, 1].map(|index| self.tab(index, compact, tools)))
    }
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
