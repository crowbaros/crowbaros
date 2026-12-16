// SPDX-License-Identifier: MIT

use super::{
    AppearanceState, AppearanceToggle, Hint, Settings, Tools, content_width, short_window, tab_focus, toggled,
};
use crowbar_ui::{compact::focus_ring, toggle_pill};
use gpui::{Context, Div, FocusHandle, Role, Stateful, div, prelude::*, px, rgb};

struct ToggleRowSpec<'a> {
    id: &'static str,
    handle: &'a FocusHandle,
    name: &'static str,
    caption: &'static str,
    changed: bool,
    title: &'static str,
    description: &'static str,
}

pub(super) struct Controls {
    studio_handle: FocusHandle,
    reduced_motion_handle: FocusHandle,
    high_contrast_handle: FocusHandle,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            studio_handle: tab_focus(cx),
            reduced_motion_handle: tab_focus(cx),
            high_contrast_handle: tab_focus(cx),
        }
    }

    pub(super) fn render(&self, state: &AppearanceState, expanded: bool, tools: Tools<'_, '_>) -> Div {
        let window = tools.window;
        let descriptions = !short_window(window)
            || window.viewport_size().height >= px(620.)
                && !expanded
                && state.results.as_ref().is_some_and(|indices| indices.len() <= 3);
        div()
            .flex()
            .flex_shrink_0()
            .pt(px(if short_window(window) { 12. } else { 8. }))
            .gap(px(if content_width(window) < 695. { 10. } else { 16. }))
            .when(content_width(window) < 540., |d| d.flex_col().gap_2())
            .children(
                [
                    AppearanceToggle::Studio,
                    AppearanceToggle::ReducedMotion,
                    AppearanceToggle::HighContrast,
                ]
                .map(|toggle| self.toggle_row(toggle, state, descriptions, &tools)),
            )
    }

    fn toggle_row(
        &self,
        toggle: AppearanceToggle,
        state: &AppearanceState,
        descriptions: bool,
        tools: &Tools<'_, '_>,
    ) -> Stateful<Div> {
        let p = tools.palette;
        let window = tools.window;
        let cx = tools.cx;
        let displayed = state.displayed();
        let paused = displayed.high_contrast && !displayed.reduced_motion;
        let spec = match toggle {
            AppearanceToggle::Studio => ToggleRowSpec {
                id: "toggle-studio",
                handle: &self.studio_handle,
                name: "Studio Mode",
                title: "Studio Mode",
                caption: "Neutral colors",
                description: "Use neutral grays across the desktop.",
                changed: state.selection.studio,
            },
            AppearanceToggle::ReducedMotion => ToggleRowSpec {
                id: "toggle-reduced-motion",
                handle: &self.reduced_motion_handle,
                name: "Reduced motion",
                title: "Reduced motion preference",
                caption: if paused { "Fades paused" } else { "Skip wallpaper fades" },
                description: if paused {
                    "High contrast pauses wallpaper fades."
                } else {
                    "Skip the fade between wallpapers."
                },
                changed: state.selection.reduced_motion,
            },
            AppearanceToggle::HighContrast => ToggleRowSpec {
                id: "toggle-high-contrast",
                handle: &self.high_contrast_handle,
                name: "High contrast",
                title: "High contrast",
                caption: "Stronger colors",
                description: "Use stronger colors and opaque controls.",
                changed: state.selection.high_contrast,
            },
        };
        let focus_click = spec.handle.clone();
        let name = spec.name;
        let on = toggle.value(&displayed);
        let value = if on { "On" } else { "Off" };
        let scope = if spec.changed {
            "Unsaved global setting"
        } else {
            "Global setting"
        };
        div()
            .id(spec.id)
            .role(Role::Switch)
            .aria_label(spec.title)
            .aria_description(spec.description)
            .when(!descriptions, |d| {
                d.tooltip(move |_, cx| cx.new(|_| Hint(spec.description.into(), p)).into())
            })
            .aria_disabled(state.in_flight())
            .aria_toggled(toggled(on))
            .track_focus(spec.handle)
            .map(|d| crate::scroll::target(d, spec.handle.is_focused(window)))
            .flex()
            .items_center()
            .gap_2()
            .flex_1()
            .min_w_0()
            .py_2()
            .px_3()
            .when(content_width(window) < 695., |d| d.px_1().gap_1())
            .when(content_width(window) < 540., |d| d.flex_none().py_1())
            .bg(rgb(p.surface))
            .rounded(px(8.))
            .border_2()
            .border_color(gpui::transparent_black())
            .when(
                spec.handle.is_focused(window) && window.last_input_was_keyboard(),
                |d| focus_ring(d, p),
            )
            .cursor_pointer()
            .hover(|s| s.bg(rgb(p.surface_elevated)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(p.interface.px(if content_width(window) < 340. {
                                12.
                            } else if content_width(window) < 695. {
                                13.
                            } else {
                                14.
                            }))
                            .font_weight(p.interface.emphasis())
                            .child(name),
                    )
                    .when(descriptions, |d| {
                        d.child(
                            div()
                                .text_size(p.interface.px(12.))
                                .text_color(rgb(p.muted))
                                .child(spec.caption),
                        )
                    }),
            )
            .child(
                div()
                    .id((spec.id, 0_usize))
                    .role(Role::Status)
                    .aria_label(format!("{name}: {value} · {scope}"))
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(if spec.changed {
                        crowbar_ui::compact::signal(p)
                    } else {
                        p.muted
                    }))
                    .child(value),
            )
            .child(toggle_pill(on, p))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.pages.appearance.state.toggle(toggle) {
                    window.focus(&focus_click, cx);
                    this.close_guard.keep_editing();
                    this.pages.appearance.state.log_preview();
                    cx.notify();
                }
            }))
    }
}
