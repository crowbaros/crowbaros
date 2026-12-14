// SPDX-License-Identifier: MIT

use super::Tools;
use super::{AppearanceState, Palette, Settings, choice_hover, tab_focus, toggled};
use crowbar_theme::personalization::Accent;
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Role, Window, div, prelude::*, px, rgb};

const SWATCHES: [(&str, Accent); 5] = [
    ("Blue", Accent::from_rgb(0x58, 0x7d, 0xfb)),
    ("Orange", Accent::from_rgb(0xff, 0x8c, 0x42)),
    ("Green", Accent::from_rgb(0x46, 0xc9, 0x92)),
    ("Violet", Accent::from_rgb(0xae, 0x8a, 0xff)),
    ("Rose", Accent::from_rgb(0xf4, 0x73, 0x96)),
];

pub(super) struct Controls {
    choices: [FocusHandle; SWATCHES.len()],
    inherit: FocusHandle,
    lock: FocusHandle,
}

#[derive(Clone, Copy)]
enum Edit {
    Choose(usize),
    Inherit,
    ToggleLock,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            choices: std::array::from_fn(|_| cx.focus_handle()),
            inherit: tab_focus(cx),
            lock: tab_focus(cx),
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.choices
            .iter()
            .chain([&self.inherit, &self.lock])
            .any(|f| f.is_focused(window))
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
                window.focus(&controls.choices[index], cx);
                state.set_theme_accent(Some(SWATCHES[index].1));
            }
            Edit::Inherit => {
                window.focus(&controls.inherit, cx);
                state.set_theme_accent(None);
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
        let label = format!("Accent: {}", accent.explanation());
        let conflicts = state
            .external
            .as_ref()
            .zip(state.selection.personalization.as_ref())
            .map_or_default(|(latest, draft)| draft.conflicts(latest.choice(), state.chosen_design()));
        let mut choices = div()
            .id("theme-accents")
            .role(Role::RadioGroup)
            .aria_label("Accent for this theme")
            .flex()
            .gap_1();
        let choice = SWATCHES
            .iter()
            .position(|(_, color)| Some(*color) == accents.adjustment);
        for (index, (name, color)) in SWATCHES.into_iter().enumerate() {
            let selected = choice == Some(index);
            let focus = self.choices[index].clone().tab_stop(index == choice.unwrap_or(0));
            let focused = focus.is_focused(window);
            let button = div()
                .id(("accent", index))
                .role(Role::RadioButton)
                .aria_label(format!("Accent: {name}"))
                .aria_description(format!("{color} for this theme"))
                .aria_disabled(!editable)
                .aria_toggled(toggled(selected))
                .aria_position_in_set(index + 1)
                .aria_size_of_set(SWATCHES.len())
                .track_focus(&focus)
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .justify_center()
                .flex_col()
                .gap_1()
                .h(px(58.))
                .text_size(px(12.))
                .border_2()
                .rounded(px(7.))
                .border_color(gpui::transparent_black())
                .when(focused && window.last_input_was_keyboard(), |b| {
                    b.border_color(rgb(p.focus)).border_dashed()
                })
                .bg(rgb(if selected { p.surface_elevated } else { p.surface }))
                .when(!studio, |b| {
                    b.child(
                        div()
                            .size(px(27.))
                            .rounded_full()
                            .border_2()
                            .border_color(gpui::transparent_black())
                            .when(selected, |d| d.border_color(rgb(p.focus)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(px(19.)).rounded_full().bg(rgb(color.rgb()))),
                    )
                })
                .child(div().when(selected, gpui::Styled::underline).child(name))
                .when(editable, |b| b.cursor_pointer().hover(choice_hover))
                .on_click(cx.listener(move |this, _, w, cx| Self::activate(this, Edit::Choose(index), w, cx)))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                    if event.keystroke.modifiers.modified() {
                        return;
                    }
                    let count = SWATCHES.len();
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
        let button = |id, focus, label, enabled, edit| {
            tools.link(id, focus, label, editable && enabled, move |this, w, cx| {
                Self::activate(this, edit, w, cx);
            })
        };
        let local = Accent::adjustment_label(accents.adjustment);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("accent-source")
                    .role(Role::Status)
                    .aria_label(label.clone())
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .child(label),
            )
            .children(conflicts.into_iter().enumerate().map(|(index, message)| {
                div()
                    .id(("accent-conflict", index))
                    .role(Role::Status)
                    .aria_label(message.clone())
                    .text_size(px(12.))
                    .text_color(rgb(p.focus))
                    .child(message)
            }))
            .child(choices)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        button(
                            "inherit-accent",
                            &self.inherit,
                            "Use inherited value",
                            accents.adjustment.is_some(),
                            Edit::Inherit,
                        )
                        .aria_description("Remove this theme's accent adjustment. Keep the cross-theme lock."),
                    )
                    .child(button(
                        "lock-accent",
                        &self.lock,
                        if accents.locked.is_some() {
                            "Unlock accent"
                        } else {
                            "Lock across themes"
                        },
                        true,
                        Edit::ToggleLock,
                    ))
                    .when(accents.locked.is_some(), |d| {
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
