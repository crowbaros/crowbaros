// SPDX-License-Identifier: MIT
//! YOLO mode's switch in the bar, and the popover of how long to turn it on
//! for.

use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::{
    agent::{AgentIntent, YoloDuration},
    drawer,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    theme::Palette,
    ui::{BAR_HEIGHT, Close, icon, layer},
};

const MENU_WIDTH: f32 = 200.;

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

/// The person pressed the switch, at `x` from the bar's left.
pub(crate) fn press_switch(model: Entity<Model>, x: f32, cx: &mut App) {
    match press(model.read(cx).agent.state().yolo_mode()) {
        Press::TurnOff => {
            log::info!("SHELL yolo-switch off=true");
            ask(&model, AgentIntent::YoloModeOff, cx);
        }
        Press::ToggleMenu => toggle(model, x, cx),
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
    /// Where the switch's middle is, from the bar's left.
    x: f32,
}

impl YoloPopover {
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

impl Render for YoloPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let width: f32 = window.viewport_size().width.into();
        let left = (self.x - MENU_WIDTH / 2.).min(width - MENU_WIDTH - 8.).max(8.);
        let mut panel = div()
            .id("yolo-menu")
            .w(px(MENU_WIDTH))
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .rounded(px(10.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .text_color(rgb(p.text))
            .text_size(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(8.))
                    .pt(px(2.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .child("Turn YOLO mode on for"),
            );
        for (index, duration) in YoloDuration::ALL.into_iter().enumerate() {
            panel = panel.child(
                div()
                    .id(("yolo-duration", index))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .child(duration_label(duration))
                    .on_click(cx.listener(move |this, _, w, cx| this.take(MenuInput::Pick(duration), w, cx))),
            );
        }
        div()
            .id("yolo-menu-backdrop")
            .key_context("Yolo")
            .track_focus(&self.focus)
            .size_full()
            .pt(px(BAR_HEIGHT + 4.))
            .pl(px(left))
            .flex()
            .items_start()
            .font_family("Manrope")
            .on_action(cx.listener(|this, _: &Close, w, cx| this.take(MenuInput::Escape, w, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| this.take(MenuInput::PressOutside, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, w, cx| this.take(MenuInput::PressOutside, w, cx)),
            )
            .child(panel)
    }
}

/// Opens the popover under the switch, at `x` from the bar's left, or closes
/// the one that is open.
pub(crate) fn toggle(model: Entity<Model>, x: f32, cx: &mut App) {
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
                x,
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
