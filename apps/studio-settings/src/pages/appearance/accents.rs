// SPDX-License-Identifier: MIT

use super::Tools;
use super::{AppearanceState, Palette, Settings, choice_hover, tab_focus, toggled};
use crowbar_theme::personalization::Accent;
use crowbar_ui::{
    compact::{SWATCHES, accent_caption, focus_ring, signal},
    toggle_pill,
};
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Role, Window, div, prelude::*, px, rgb};

const OPTIONS: usize = SWATCHES.len() + 1;

fn swatches() -> impl Iterator<Item = (&'static str, Option<Accent>)> {
    std::iter::once(("Default", None)).chain(SWATCHES.into_iter().map(|(name, color)| (name, Some(color))))
}

pub(super) struct Controls {
    choices: [FocusHandle; OPTIONS],
    lock: FocusHandle,
}

#[derive(Clone, Copy)]
enum Edit {
    Choose(usize),
    ToggleLock,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            choices: std::array::from_fn(|_| cx.focus_handle()),
            lock: tab_focus(cx),
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.choices.iter().chain([&self.lock]).any(|f| f.is_focused(window))
    }

    fn activate(this: &mut Settings, edit: Edit, window: &mut Window, cx: &mut Context<Settings>) {
        let page = &mut this.pages.appearance;
        let state = &mut page.state;
        if state.in_flight() || state.load_error || this.close_guard.confirming_close {
            return;
        }
        let controls = &page.inspector.accents;
        match edit {
            Edit::Choose(index) => {
                let Some((_, value)) = swatches().nth(index) else {
                    return;
                };
                window.focus(&controls.choices[index], cx);
                state.set_theme_accent(value);
            }
            Edit::ToggleLock => {
                window.focus(&controls.lock, cx);
                let Some(current) = state.accent() else { return };
                let locked = state
                    .accents(state.chosen_design())
                    .locked
                    .is_none()
                    .then_some(current.choice);
                state.change_accents(|prefs| prefs.locked_accent = locked);
            }
        }
        state.mark_changed();
        state.log_preview();
        this.close_guard.keep_editing();
        cx.notify();
    }

    pub(super) fn render(&self, state: &AppearanceState, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let Some(accent) = state.accent() else { return div() };
        let accents = state.accents(state.chosen_design());
        let editable = !state.in_flight() && !state.load_error;
        let studio = state.displayed().studio;
        let codes = if accent.choice == accent.value {
            accent.value.to_string()
        } else {
            format!("{} → {}", accent.choice, accent.value)
        };
        let conflicts = state
            .external
            .as_ref()
            .zip(state.selection.personalization.as_ref())
            .map_or_default(|(latest, draft)| draft.conflicts(latest.choice(), state.chosen_design()));
        let wrap = super::content_width(window) < 324.;
        let mut choices = div()
            .id("theme-accents")
            .role(Role::RadioGroup)
            .aria_label("Accent for this theme")
            .flex()
            .when(wrap, gpui::Styled::flex_wrap)
            .when(!super::narrow_window(window), gpui::Styled::gap_1);
        let choice = swatches().position(|(_, color)| color == accents.adjustment);
        let default = state
            .chosen_design()
            .map(|design| design.colors.accent)
            .or_else(|| state.latest_revision().map(|r| r.choice().colors().accent))
            .unwrap_or(p.accent);
        for (index, (name, swatch)) in swatches().enumerate() {
            let color = swatch.map_or(default, Accent::rgb);
            let selected = choice == Some(index);
            let focus = self.choices[index].clone().tab_stop(index == choice.unwrap_or(0));
            let focused = focus.is_focused(window);
            let button = div()
                .id(("accent", index))
                .role(Role::RadioButton)
                .aria_label(format!("Accent: {name}"))
                .aria_description(format!("#{color:06x} for this theme"))
                .aria_disabled(!editable)
                .aria_toggled(toggled(selected))
                .aria_position_in_set(index + 1)
                .aria_size_of_set(OPTIONS)
                .track_focus(&focus)
                .map(|b| crate::scroll::target(b, focused, window))
                .flex_1()
                .when(wrap, |b| b.flex_none().w(gpui::relative(1. / 3.)))
                .min_w_0()
                .flex()
                .items_center()
                .justify_center()
                .flex_col()
                .gap_1()
                .whitespace_nowrap()
                .h(px(54.))
                .text_size(px(12.))
                .border_2()
                .rounded(px(7.))
                .border_color(gpui::transparent_black())
                .when(focused && window.last_input_was_keyboard(), |b| focus_ring(b, p))
                .bg(rgb(if selected { p.surface_elevated } else { p.surface }))
                .when(!studio, |b| {
                    b.child(
                        div()
                            .size(px(27.))
                            .rounded_full()
                            .border_2()
                            .border_color(gpui::transparent_black())
                            .when(selected, |d| d.border_color(rgb(signal(p))))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .size(px(19.))
                                    .rounded_full()
                                    .bg(rgb(color))
                                    .when(swatch.is_none(), |d| {
                                        d.flex()
                                            .items_center()
                                            .justify_center()
                                            .child(div().size(px(9.)).rounded_full().bg(rgb(p.surface)))
                                    }),
                            ),
                    )
                })
                .child(
                    div()
                        .when(selected, |d| d.font_weight(gpui::FontWeight::BOLD))
                        .child(name),
                )
                .when(editable, |b| b.cursor_pointer().hover(choice_hover))
                .on_click(cx.listener(move |this, _, w, cx| Self::activate(this, Edit::Choose(index), w, cx)))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                    if event.keystroke.modifiers.modified() {
                        return;
                    }
                    let count = OPTIONS;
                    let target = match event.keystroke.key.as_str() {
                        "left" | "up" => (index + count - 1) % count,
                        "right" | "down" => (index + 1) % count,
                        "home" => 0,
                        "end" => count - 1,
                        "enter" | "space" if !event.is_held => index,
                        _ => return,
                    };
                    cx.stop_propagation();
                    Self::activate(this, Edit::Choose(target), w, cx);
                }));
            choices = choices.child(button);
        }
        let tools = Tools { palette: p, window, cx };
        let local = Accent::adjustment_label(accents.adjustment);
        let locked = accents.locked.is_some();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("accent-source")
                    .role(Role::Status)
                    .aria_label(format!("Accent: {}", accent.explanation()))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .child(div().text_size(px(15.)).child("Accent"))
                    .child(div().text_color(rgb(p.muted)).child(accent_caption(accent)))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui::FontWeight::NORMAL)
                            .text_color(rgb(p.muted))
                            .child(codes),
                    ),
            )
            .children(conflicts.into_iter().enumerate().map(|(index, message)| {
                div()
                    .id(("accent-conflict", index))
                    .role(Role::Status)
                    .aria_label(message.clone())
                    .text_size(px(12.))
                    .text_color(rgb(signal(p)))
                    .child(message)
            }))
            .child(choices)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        tools
                            .link(
                                "lock-accent",
                                &self.lock,
                                "Lock across themes",
                                editable,
                                |this, w, cx| Self::activate(this, Edit::ToggleLock, w, cx),
                            )
                            .role(Role::Switch)
                            .aria_toggled(toggled(locked))
                            .aria_description("Keep this accent when the theme changes.")
                            .bg(gpui::transparent_black())
                            .px_0()
                            .gap_2()
                            .when(wrap, |d| d.gap_1().h(px(28.)))
                            .when(!wrap, |d| {
                                d.child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(if locked {
                                    "On"
                                } else {
                                    "Off"
                                }))
                            })
                            .child(toggle_pill(locked, p)),
                    )
                    .when(locked, |d| {
                        d.child(
                            div()
                                .id("theme-accent-source")
                                .role(Role::Status)
                                .aria_label(local.clone())
                                .text_size(px(12.))
                                .text_color(rgb(p.muted))
                                .child(local),
                        )
                    }),
            )
    }
}
