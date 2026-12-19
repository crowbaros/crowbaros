// SPDX-License-Identifier: MIT

mod custom;

use super::Tools;
use super::{AppearanceState, Palette, Settings, choice_hover, tab_focus, toggled};
use crowbar_theme::personalization::{Accent, Source};
use crowbar_ui::{
    compact::{SWATCHES, accent_caption, color_sample, focus_ring, signal},
    toggle_pill,
};
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Role, Window, div, prelude::*, px, rgb};

const CUSTOM: usize = SWATCHES.len() + 1;
const OPTIONS: usize = CUSTOM + 1;

fn swatches() -> impl Iterator<Item = (&'static str, Option<Accent>)> {
    std::iter::once(("Default", None)).chain(SWATCHES.into_iter().map(|(name, color)| (name, Some(color))))
}

fn sample(p: Palette, color: u32, inherited: bool) -> Div {
    color_sample(p, color)
        .size(px(19.))
        .rounded_full()
        .when(inherited, |d| {
            let center = crowbar_theme::ensure_contrast(p.surface, color, 3.);
            d.flex()
                .items_center()
                .justify_center()
                .child(div().size(px(9.)).rounded_full().bg(rgb(center)))
        })
}

pub(super) struct Controls {
    choices: [FocusHandle; OPTIONS],
    custom: custom::Custom,
    lock: FocusHandle,
}

#[derive(Clone, Copy)]
enum Edit {
    Choose(usize),
    ToggleLock,
}

impl Controls {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            choices: std::array::from_fn(|_| cx.focus_handle()),
            custom: custom::Custom::new(window, cx),
            lock: tab_focus(cx),
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.custom.focused(window) || self.choices.iter().chain([&self.lock]).any(|f| f.is_focused(window))
    }

    pub(super) fn custom_open(&self) -> bool {
        self.custom.expanded()
    }

    fn activate(this: &mut Settings, edit: Edit, window: &mut Window, cx: &mut Context<Settings>) {
        let page = &mut this.pages.appearance;
        let state = &mut page.state;
        if state.in_flight() || state.load_error || this.close_guard.confirming_close {
            return;
        }
        let controls = &mut page.inspector.accents;
        match edit {
            Edit::Choose(CUSTOM) => {
                window.focus(&controls.choices[CUSTOM], cx);
                controls.custom.open(state, cx);
                cx.notify();
                return;
            }
            Edit::Choose(index) => {
                let Some((_, value)) = swatches().nth(index) else {
                    return;
                };
                window.focus(&controls.choices[index], cx);
                state.set_theme_accent(value);
                controls.custom.close(state);
            }
            Edit::ToggleLock => {
                window.focus(&controls.lock, cx);
                let Some(current) = state.accent() else { return };
                let locked = state
                    .accents(state.chosen_design())
                    .locked
                    .is_none()
                    .then_some(current.choice);
                state.change_personalization(|prefs| prefs.locked_accent = locked);
                controls.custom.observe_local_edit(state);
            }
        }
        state.mark_changed();
        state.log_preview();
        this.close_guard.keep_editing();
        cx.notify();
    }

    pub(super) fn render(&self, state: &AppearanceState, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let Some(accent) = state.accent() else { return div() };
        let accents = state.working_accents(state.chosen_design());
        let editable = !state.in_flight() && !state.load_error;
        let studio = state.displayed().studio;
        let expanded = self.custom_open();
        let codes = if accent.choice != accent.value {
            format!("{} → {}", accent.choice, accent.value)
        } else if expanded {
            format!("On screen {}", accent.value)
        } else {
            accent.value.to_string()
        };
        let width = super::content_width(window);
        let available = if width < 568. { width - 16. } else { (width - 48.) * 0.5 };
        let swatch_width = 4. * f32::from(p.interface.px(12.)) + 2.;
        let columns = [7, 4, 3]
            .into_iter()
            .find(|&count| available >= f32::from(count) * swatch_width)
            .unwrap_or(2);
        let wrap = columns < 7;
        let mut choices = div()
            .id("theme-accents")
            .role(Role::RadioGroup)
            .aria_label("Accent for this theme")
            .grid()
            .grid_cols(columns)
            .w_full()
            .when(
                available >= f32::from(columns) * (swatch_width + 4.),
                gpui::Styled::gap_1,
            );
        let custom = self.custom.swatch(accents);
        let choice = if custom.is_some() {
            CUSTOM
        } else {
            swatches()
                .position(|(_, color)| color == accents.adjustment)
                .unwrap_or_default()
        };
        let default = state
            .chosen_design()
            .map(|design| design.colors.accent)
            .or_else(|| state.latest_revision().map(|r| r.choice().colors().accent))
            .unwrap_or(p.accent);
        let options = swatches().chain([("Custom", Some(custom.unwrap_or(accent.choice)))]);
        for (index, (name, swatch)) in options.enumerate() {
            let color = swatch.map_or(default, Accent::rgb);
            let selected = choice == index;
            let focus = self.choices[index].clone().tab_stop(selected);
            let focused = focus.is_focused(window);
            let button = div()
                .id(("accent", index))
                .role(Role::RadioButton)
                .aria_label(format!("Accent: {name}"))
                .aria_description(format!("#{color:06x} for this theme"))
                .when(index == CUSTOM, |b| {
                    b.aria_expanded(expanded).aria_value(format!("#{color:06x}"))
                })
                .aria_disabled(!editable)
                .aria_toggled(toggled(selected))
                .aria_position_in_set(index + 1)
                .aria_size_of_set(OPTIONS)
                .track_focus(&focus)
                .map(|b| crate::scroll::target(b, focused))
                .min_w_0()
                .flex()
                .items_center()
                .justify_center()
                .flex_col()
                .gap_1()
                .whitespace_nowrap()
                .h(px(54.))
                .text_size(p.interface.px(12.))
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
                            .child(sample(p, color, swatch.is_none())),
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
        let caption = if expanded && wrap {
            match accent.source {
                Source::Accessibility => "Adjusted",
                Source::Locked => "Locked",
                source => source.label(),
            }
            .to_owned()
        } else {
            accent_caption(accent)
        };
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
                    .when(!expanded, gpui::Styled::flex_wrap)
                    .items_center()
                    .gap_2()
                    .text_size(p.interface.px(13.))
                    .font_weight(p.interface.emphasis())
                    .text_color(rgb(p.text))
                    .child(div().text_size(p.interface.px(15.)).child("Accent"))
                    .child(
                        div()
                            .when(expanded, |d| d.flex_1().min_w_0().truncate())
                            .text_color(rgb(p.muted))
                            .child(caption),
                    )
                    .when(!expanded, |d| {
                        d.child(div().flex_1()).child(
                            div()
                                .text_size(p.interface.px(12.))
                                .font_weight(gpui::FontWeight::NORMAL)
                                .text_color(rgb(p.muted))
                                .child(codes.clone()),
                        )
                    }),
            )
            .child(choices)
            .when(expanded, |d| d.child(self.custom.panel(state, codes, &tools)))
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
                                d.child(
                                    div()
                                        .text_size(p.interface.px(12.))
                                        .text_color(rgb(p.muted))
                                        .child(if locked { "On" } else { "Off" }),
                                )
                            })
                            .child(toggle_pill(locked, p)),
                    )
                    .when(locked, |d| {
                        d.child(
                            div()
                                .id("theme-accent-source")
                                .role(Role::Status)
                                .aria_label(local.clone())
                                .text_size(p.interface.px(12.))
                                .text_color(rgb(p.muted))
                                .child(local),
                        )
                    }),
            )
    }
}
