// SPDX-License-Identifier: MIT
use crowbar_markup::Point as Pt;
use crowbar_theme::typography::TextSize;
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

use crate::{
    capture::PixelRect,
    capture_ui::{button, card, cramped, fresh, help_button, strip},
    picker::{Event, Host, Look, Mode, Picker, Switch, input::act},
    theme::Palette,
    ui::{hint, palette_keycap},
};

fn controls(p: Palette, small: bool) -> Div {
    card(p)
        .p(px(if small { 3. } else { 5. }))
        .gap(px(if small { 2. } else { 5. }))
        .rounded(px(if small { 9. } else { 11. }))
        .text_size(p.interface.px(if small { 12. } else { 13. }))
}

/// How the controls are laid out on a display.
struct Fit {
    width: Pixels,
    small: bool,
    /// The switches show no words.
    compact: bool,
    /// The switches have a row of their own.
    split: bool,
}

/// What a row takes beside its switches: the mode, Shortcuts, Cancel and the card's edge.
const BESIDE: f32 = 206.;
const BESIDE_SMALL: f32 = 128.;
const WHOLE: f32 = 436.;
const SMALL: f32 = 284.;

/// The button that opens the menu beside a switch.
const CHOICE: f32 = 20.;

/// `switches` are those there are, each with whether it has a menu beside it.
fn fit(switches: &[(&Switch, bool)], size: Pt, p: Palette) -> Fit {
    let taken = |small_ones: bool| -> f32 {
        let widths = switches.iter().filter_map(|(switch, menu)| match switch.look {
            Look::Check { width, small } => {
                let menu = if *menu { CHOICE } else { 0. };
                Some(menu + if small_ones { small + 2. } else { width + 5. })
            }
            Look::Button => None,
        });
        widths.sum()
    };
    let crowded = switches.len() > 2;
    let needs = |beside: f32, small: bool, least: f32| {
        if crowded {
            (beside + taken(small)).max(least)
        } else {
            least
        }
    };
    let (whole, less) = (needs(BESIDE, false, WHOLE), needs(BESIDE_SMALL, true, SMALL));
    let below = if whole > WHOLE { whole + 10. } else { 380. };
    let small = size.x < f32::from(p.grow(below)) || size.y < f32::from(p.grow(260.));
    let split = crowded && small && size.x < f32::from(p.grow(less + 10.));
    let width = if split {
        SMALL
    } else if small {
        less
    } else {
        whole
    };
    Fit {
        width: px((size.x - 10.).clamp(1., p.grow(width).into())),
        small,
        compact: size.x < f32::from(p.grow(258.)) && !split,
        split,
    }
}

fn pressed<H: Host>(
    cx: &Context<H>,
    run: impl Fn(&mut Picker) -> Option<Event> + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |host: &mut H, event, w, cx| {
        if fresh(event) {
            act(host, w, cx, |picker, _| run(picker));
        }
    })
}

impl Picker {
    fn fit(&self, size: Pt, p: Palette) -> Fit {
        let switches: Vec<_> = self
            .offered()
            .map(|(_, switch, offer)| (switch, Self::choice(switch, offer).is_some()))
            .collect();
        fit(&switches, size, p)
    }

    /// How much taller the controls are where the switches have a row of their own.
    pub(super) fn switch_row(&self, size: Pt, p: Palette) -> f32 {
        if self.fit(size, p).split {
            f32::from(p.grow(24.)) + 2.
        } else {
            0.
        }
    }

    pub(super) fn tools<H: Host>(&self, size: Pt, pixels: Option<PixelRect>, p: Palette, cx: &mut Context<H>) -> Div {
        let Fit {
            width,
            small,
            compact,
            split,
        } = self.fit(size, p);
        let side = px(if small { 24. } else { 28. });
        let height = p.grow(if small { 24. } else { 28. });
        let mode = button("capture-mode", self.setup.mode_name, p, false)
            .aria_description(self.mode().name())
            .aria_keyshortcuts("M")
            .w(p.grow(88.))
            .px(px(if small { 2. } else { 8. }))
            .when(small, |el| el.w(p.grow(70.)).whitespace_nowrap())
            .when(cramped(size, p), |el| el.flex_shrink_1().min_w_0())
            .gap(px(4.))
            .h(height)
            .child(div().min_w_0().truncate().child(self.mode().name()))
            .child(p.icon(Icon::ChevronDown, p.muted, 12.).flex_none())
            .on_click(pressed(cx, |picker| {
                picker.show_modes();
                None
            }));
        let switches = self.offered().map(|(index, switch, offer)| {
            let on = self.on[index];
            let control = match switch.look {
                Look::Check { width, small: narrow } => {
                    checkbox(switch, on, if small { narrow } else { width }, small, p)
                        .when(compact, |el| el.w(side).px_0())
                        .when(split, |el| el.w_auto().min_w_0())
                        .when(!compact, |el| el.child(if small { switch.short } else { switch.label }))
                }
                Look::Button => button(switch.id, switch.name, p, on)
                    .px(px(if small { 4. } else { 8. }))
                    .whitespace_nowrap()
                    .child(if small { switch.short } else { switch.label }),
            };
            let control = control
                .h(height)
                .aria_toggled(on.into())
                .aria_keyshortcuts(switch.keys)
                .on_click(pressed(cx, move |picker| picker.switch(index)));
            let control = hint(control, switch.hint.into(), p);
            let Some(choice) = Self::choice(switch, offer) else {
                return control.into_any_element();
            };
            let name = offer.names.get(offer.chosen).cloned().unwrap_or_default();
            let menu = button((switch.id, 1_usize), choice.name, p, false)
                .aria_description(name)
                .aria_keyshortcuts(choice.keys)
                .aria_expanded(false)
                .flex_none()
                .h(height)
                .w(p.grow(CHOICE))
                .px_0()
                .justify_center()
                .child(p.icon(Icon::ChevronDown, p.muted, 12.).flex_none())
                .on_click(pressed(cx, move |picker| {
                    picker.show_choice(index);
                    None
                }));
            div()
                .flex()
                .items_center()
                .child(control)
                .child(hint(menu, choice.hint.into(), p))
                .into_any_element()
        });
        let help = help_button(p).on_click(pressed(cx, |picker| {
            picker.toggle_shortcuts();
            None
        }));
        let cancel = button("capture-cancel", "Cancel", p, false)
            .aria_keyshortcuts("Escape")
            .h(height)
            .when(small, |el| el.w(side).px_0().child(p.icon(Icon::Close, p.text, 14.)))
            .when(!small, |el| el.child("Cancel"))
            .on_click(pressed(cx, |_| Some(Event::Cancelled)));
        let mut switches = Some(switches.collect::<Vec<_>>());
        let own_row = split.then(|| {
            div()
                .flex()
                .w_full()
                .items_center()
                .justify_around()
                .cursor_default()
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .children(switches.take().into_iter().flatten())
        });
        let main = div()
            .flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(if small { 2. } else { 5. }))
            .cursor_default()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(mode)
            .children(switches.into_iter().flatten())
            .child(hint(help.w(side).h(height).px_0(), "Shortcuts".into(), p))
            .child(cancel);
        let inset = px(4.);
        let at_top = self.tools_at_top();
        strip(at_top)
            .when(at_top, |el| el.top(inset))
            .when(!at_top, |el| el.bottom(inset))
            .child(
                controls(p, small)
                    .id("capture-controls")
                    .role(Role::Group)
                    .aria_label(self.setup.name)
                    .debug_selector(|| "Capture controls".into())
                    .w(width)
                    .flex_col()
                    .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    .on_any_mouse_down(cx.listener(|host: &mut H, event: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        if event.button == MouseButton::Left && event.click_count == 1 {
                            act(host, w, cx, |picker, w| picker.press_guide(event.position, w));
                        }
                    }))
                    .child(main)
                    .children(own_row)
                    .child(self.guide(pixels, small, p, cx)),
            )
    }

    fn prompt(&self, pixels: Option<PixelRect>, small: bool, p: Palette) -> SharedString {
        if let Some(prompt) = (self.setup.prompt)(self, small, p.text_size() > TextSize::DEFAULT) {
            return prompt.into();
        }
        match self.mode() {
            Mode::Smart => "Drag or click".into(),
            Mode::Region if pixels.is_none() && !small => "Drag or press Enter to set a corner".into(),
            Mode::Region if pixels.is_none() => "Drag a region".into(),
            Mode::Window if self.target().windows.is_empty() => "No windows here".into(),
            Mode::Window if pixels.is_none() => "Point at a window".into(),
            Mode::Window if !small => "Use ← or → to choose".into(),
            Mode::Region if small => SharedString::default(),
            _ => pixels.map_or_default(|b| format!("{} × {}", b.width, b.height)).into(),
        }
    }

    fn guide<H: Host>(&self, pixels: Option<PixelRect>, small: bool, p: Palette, cx: &mut Context<H>) -> Div {
        let height = p.grow(if small { 24. } else { 28. });
        let selection = self.aim.selection();
        let prompt = self.prompt(pixels, small, p);
        let confirm = (self.setup.confirm)(self);
        div()
            .flex()
            .w_full()
            .h(height)
            .items_center()
            .justify_between()
            .gap(px(4.))
            .when(!prompt.is_empty(), |el| {
                el.child(
                    div()
                        .id("capture-guide")
                        .role(Role::Status)
                        .aria_label(prompt.clone())
                        .mx(px(if small { 1. } else { 6. }))
                        .text_color(rgb(p.muted))
                        .min_w_0()
                        .truncate()
                        .child(prompt),
                )
            })
            .when(matches!(self.mode(), Mode::Smart | Mode::Region), |el| {
                let aspect = button("aspect", "Region aspect ratio", p, false)
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    .aria_description(self.aim.aspect.label())
                    .aria_keyshortcuts("Tab")
                    .px(px(if small { 4. } else { 6. }))
                    .h(height)
                    .bg(rgb(p.surface))
                    .when(!small, |el| el.child(palette_keycap("Tab", p)))
                    .child(self.aim.aspect.label())
                    .on_click(cx.listener(|host: &mut H, event: &ClickEvent, w, cx| {
                        if !event.is_keyboard() {
                            act(host, w, cx, |picker, _| {
                                picker.cycle_aspect(false);
                                None
                            });
                        }
                    }));
                el.child(hint(aspect, "Region aspect ratio · Tab".into(), p))
            })
            .when(self.mode() != Mode::Smart && pixels.is_some(), |el| {
                el.child(
                    button((confirm.id, self.mode() as usize), confirm.name, p, true)
                        .aria_description(confirm.description)
                        .h(height)
                        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                        .on_mouse_move(|_, _, cx| cx.stop_propagation())
                        .aria_keyshortcuts("Enter")
                        .child(confirm.label)
                        .on_click(pressed(cx, move |picker| {
                            if (picker.setup.confirm)(picker) == confirm && picker.aim.selection() == selection {
                                picker.enter()
                            } else {
                                None
                            }
                        })),
                )
            })
    }
}

fn checkbox(switch: &Switch, on: bool, width: f32, small: bool, p: Palette) -> Stateful<Div> {
    button(switch.id, switch.name, p, false)
        .role(Role::CheckBox)
        .w(p.grow(width))
        .gap(px(4.))
        .px(px(if small { 2. } else { 8. }))
        .when(small, Styled::whitespace_nowrap)
        .child(
            div()
                .size(px(if small { 13. } else { 15. }))
                .flex_none()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(if on { p.accent } else { p.muted }))
                .flex()
                .items_center()
                .justify_center()
                .when(on, |el| {
                    el.bg(rgb(p.accent)).child(p.icon(Icon::Check, p.on_accent, 12.))
                }),
        )
}
