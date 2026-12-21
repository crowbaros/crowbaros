// SPDX-License-Identifier: MIT
//! YOLO mode's switch in the bar, and the popover of how long to turn it on
//! for.

use crowbar_ui::{FocusPool, compact::signal, is_activate_key};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::{
    agent::{AgentIntent, YoloDuration},
    drawer,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    theme::Palette,
    ui::{Close, bar_strip, icon, layer},
};

const MENU_WIDTH: f32 = 224.;
const MENU_TITLE: &str = "YOLO mode for this machine";

/// What a press on the bar's YOLO switch does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    /// YOLO mode is off: the popover of durations opens, or closes.
    ToggleMenu,
    /// YOLO mode is on: it turns off at once.
    TurnOff,
}

pub(crate) fn press(on: bool) -> Press {
    if on { Press::TurnOff } else { Press::ToggleMenu }
}

/// What the person did in the popover. Each closes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuInput {
    Pick(YoloDuration),
    Escape,
    PressOutside,
}

/// What the popover asks of the Agent's controller for `input`, before it
/// closes: Fulcrum's ask for a duration picked, and nothing else.
pub(crate) fn asks(input: MenuInput) -> Option<AgentIntent> {
    match input {
        MenuInput::Pick(duration) => Some(AgentIntent::AskYoloMode(duration)),
        MenuInput::Escape | MenuInput::PressOutside => None,
    }
}

/// How the popover names a duration.
pub(crate) fn duration_label(duration: YoloDuration) -> &'static str {
    match duration {
        YoloDuration::FifteenMinutes => "15 minutes",
        YoloDuration::OneHour => "1 hour",
        YoloDuration::OneDay => "1 day",
        YoloDuration::UntilOff => "Until I turn it off",
    }
}

/// The switch: a shield, muted while YOLO mode is off and amber while it is
/// on, filled while its popover is open.
pub(crate) fn switch(on: bool, open: bool, p: Palette) -> Stateful<Div> {
    let amber = crowbar_theme::ensure_contrast(p.warning(), p.canvas, 3.0);
    div()
        .id("yolo-switch")
        .role(Role::Button)
        .aria_label(if on { "Turn off YOLO mode" } else { "YOLO mode" })
        .when(!on, |d| d.aria_expanded(open))
        .flex_none()
        .w(px(22.))
        .h(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .when(open, |d| d.bg(rgb(p.surface)))
        .hover(move |s| s.bg(rgb(p.surface)))
        .child(icon("shield", if on { amber } else { p.muted }, 13.5))
}

pub(crate) fn press_switch(model: Entity<Model>, shield_center: fn(&Model, Pixels) -> Pixels, cx: &mut App) {
    match press(model.read(cx).agent.state().yolo_mode()) {
        Press::TurnOff => {
            log::info!("SHELL yolo-switch off=true");
            ask(&model, AgentIntent::YoloModeOff, cx);
        }
        Press::ToggleMenu => toggle(model, shield_center, cx),
    }
}

fn ask(model: &Entity<Model>, intent: AgentIntent, cx: &mut App) {
    let effects = model.update(cx, |m, _| m.agent.handle_intent(intent));
    if drawer::apply_effects_from_app(model, effects, cx) {
        cx.refresh_windows();
    }
}

/// The popover of how long to turn YOLO mode on for, under the switch.
pub(crate) struct YoloPopover {
    model: Entity<Model>,
    focus: FocusHandle,
    choices: FocusPool<&'static str>,
    scroll: ScrollHandle,
    shield_center: fn(&Model, Pixels) -> Pixels,
}

impl YoloPopover {
    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if mods.alt || mods.control || mods.platform || mods.function || (mods.shift && key.key != "tab") {
            return;
        }
        match key.key.as_str() {
            "tab" if mods.shift => w.focus_prev(cx),
            "down" | "tab" => w.focus_next(cx),
            "up" => w.focus_prev(cx),
            "home" | "end" => {
                let choices = YoloDuration::ALL;
                let edge = if key.key == "home" {
                    choices[0]
                } else {
                    choices[choices.len() - 1]
                };
                w.focus(&self.choices.handle(edge.as_str(), cx), cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn take(&mut self, input: MenuInput, window: &mut Window, cx: &mut Context<Self>) {
        match input {
            MenuInput::Pick(duration) => log::info!("SHELL yolo-menu duration={}", duration.as_str()),
            MenuInput::Escape | MenuInput::PressOutside => log::info!("SHELL yolo-menu {input:?}"),
        }
        let model = self.model.clone();
        self.close(window, cx);
        if let Some(intent) = asks(input) {
            ask(&model, intent, cx);
        }
    }
}

impl Popover for YoloPopover {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).popover::<Self>().is_some() {
            log::info!("SHELL yolo-menu open=false");
        }
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        window.remove_window();
        cx.refresh_windows();
    }
}

fn picked(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(click) => {
            click.down.click_count == 1
                && click.up.click_count == 1
                && !click.down.modifiers.modified()
                && !click.up.modifiers.modified()
        }
        ClickEvent::Touch(tap) => tap.tap_count == 1 && !tap.long_press,
        ClickEvent::Keyboard(_) => false,
    }
}

impl Render for YoloPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let viewport = window.viewport_size();
        let width = (viewport.width - px(16.)).clamp(px(1.), p.grow(MENU_WIDTH));
        let shield = (self.shield_center)(self.model.read(cx), viewport.width);
        let left = (shield - width / 2.).min(viewport.width - width - px(8.)).max(px(8.));
        let top = px(bar_strip(p.text_size(), viewport.width.into()) + 4.);
        let panel = div()
            .id("yolo-menu")
            .role(Role::Menu)
            .aria_label("YOLO mode duration")
            .w(width)
            .max_h((viewport.height - top - px(8.)).max(px(40.)))
            .p(px(6.))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(crowbar_theme::mix(p.canvas, p.text, 0.21)))
            .text_color(rgb(p.text))
            .text_size(p.interface.px(13.))
            .line_height(p.interface.line(17.))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation());
        let mut rows = div()
            .id("yolo-durations")
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, _: &ScrollEvent, w, cx| {
                if this.scroll.max_offset().y > px(0.) {
                    w.focus(&this.focus, cx);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .px(px(9.))
                    .py(px(3.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("yolo-heading")
                            .role(Role::Heading)
                            .aria_label(MENU_TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(MENU_TITLE),
                    )
                    .child(
                        div()
                            .text_size(p.interface.px(12.))
                            .text_color(rgb(p.muted))
                            .child("You’ll be asked to confirm."),
                    ),
            );
        for (index, duration) in YoloDuration::ALL.into_iter().enumerate() {
            let handle = self.choices.handle(duration.as_str(), cx);
            let focused = handle.is_focused(window);
            if focused {
                self.scroll.scroll_to_item(index + 1);
            }
            let label = duration_label(duration);
            rows = rows.child(
                div()
                    .id(duration.as_str())
                    .role(Role::MenuItem)
                    .aria_label(label)
                    .track_focus(&handle)
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .h(p.grow(30.))
                    .min_h(px(22.))
                    .whitespace_nowrap()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(transparent_black())
                    .cursor_pointer()
                    .when(focused, |d| {
                        let accent = signal(p.ui);
                        d.bg(rgb(crowbar_theme::mix(p.canvas, accent, 0.12)))
                            .border_dashed()
                            .border_color(rgb(accent))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!focused, |d| d.hover(move |s| s.bg(rgb(p.surface))))
                    .child(label)
                    .on_any_mouse_down(|_, w, _| w.prevent_default())
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                        if is_activate_key(event) {
                            cx.stop_propagation();
                            this.take(MenuInput::Pick(duration), w, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                        if picked(event) {
                            this.take(MenuInput::Pick(duration), w, cx);
                        }
                    })),
            );
        }
        div()
            .id("yolo-menu-backdrop")
            .key_context("Yolo")
            .track_focus(&self.focus)
            .size_full()
            .pt(top)
            .pl(left)
            .flex()
            .items_start()
            .font_family(crowbar_ui::FONT_UI)
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|this, _: &Close, w, cx| this.take(MenuInput::Escape, w, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| this.take(MenuInput::PressOutside, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, w, cx| this.take(MenuInput::PressOutside, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, _, w, cx| this.take(MenuInput::PressOutside, w, cx)),
            )
            .child(panel.child(rows))
    }
}

fn toggle(model: Entity<Model>, shield_center: fn(&Model, Pixels) -> Pixels, cx: &mut App) {
    if model.read(cx).popover::<YoloPopover>().is_some() {
        close_active_popover(&model, cx);
        return;
    }
    close_active_popover(&model, cx);
    log::info!("SHELL yolo-menu open=true");
    let model2 = model.clone();
    let result = cx.open_window(
        layer(
            "yolo",
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            cx.new(|_| YoloPopover {
                model: model2,
                focus,
                choices: FocusPool::new(),
                scroll: ScrollHandle::new(),
                shield_center,
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| {
                m.active_popover = Some(ActivePopover::new(w));
            });
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening the YOLO menu: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{MenuInput, Press, asks, duration_label, press};
    use crate::agent::{AgentIntent, YoloDuration};

    #[test]
    fn a_press_while_off_opens_the_menu_and_a_press_while_on_turns_yolo_mode_off() {
        assert_eq!(press(false), Press::ToggleMenu);
        assert_eq!(press(true), Press::TurnOff);
    }

    #[test]
    fn each_pick_asks_for_its_duration_and_escape_or_a_press_outside_asks_nothing() {
        for duration in YoloDuration::ALL {
            assert!(matches!(
                asks(MenuInput::Pick(duration)),
                Some(AgentIntent::AskYoloMode(asked)) if asked == duration
            ));
        }
        assert!(asks(MenuInput::Escape).is_none());
        assert!(asks(MenuInput::PressOutside).is_none());
    }

    #[test]
    fn the_menu_offers_four_durations() {
        let labels: Vec<_> = YoloDuration::ALL.into_iter().map(duration_label).collect();
        assert_eq!(labels, ["15 minutes", "1 hour", "1 day", "Until I turn it off"]);
    }
}

#[cfg(test)]
mod interaction_tests;
