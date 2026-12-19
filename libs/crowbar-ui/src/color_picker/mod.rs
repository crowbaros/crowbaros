// SPDX-License-Identifier: MIT
//! A shared, keyboard-accessible OKLCH editor for single sRGB colors.

mod image;
mod state;

use self::{
    image::Images,
    state::{Drag, Part, Selection},
};
use crate::{Icon, UiPalette, scroll};
use crowbar_theme::{ThemeColors, editing::ContrastTargets, hex};
use gpui::{
    App, CursorStyle, DispatchPhase, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Role, Stateful, Window, canvas, div, prelude::*, px, rgb, transparent_black,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// Previews are local. Only a release or keyboard step commits a color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorPick {
    Preview(u32),
    Commit { rgb: u32, repeated: bool },
    Cancel,
}

type Listener = Rc<dyn Fn(&ColorPick, &mut Window, &mut App)>;

/// The color compared with the active surfaces in an expanded picker.
pub enum AccentGuide<'a> {
    Personal(&'a ThemeColors),
    Sample(&'a ThemeColors),
}

struct Controls {
    plane: FocusHandle,
    hue: FocusHandle,
    selection: Cell<Selection>,
    drag: Cell<Option<Drag>>,
    images: RefCell<Images>,
}

/// Persistent handles, cursor and last rendered backdrop for one editor.
#[derive(Clone)]
pub struct ColorPicker(Rc<Controls>);

impl ColorPicker {
    pub fn new(cx: &mut App) -> Self {
        Self(Rc::new(Controls {
            plane: cx.focus_handle().tab_stop(true),
            hue: cx.focus_handle().tab_stop(true),
            selection: Cell::default(),
            drag: Cell::default(),
            images: RefCell::default(),
        }))
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.0.plane.focus(window, cx);
    }

    pub fn focused(&self, window: &Window) -> bool {
        self.0.plane.is_focused(window) || self.0.hue.is_focused(window)
    }

    pub fn dragging(&self) -> bool {
        self.0.drag.get().is_some()
    }

    /// Restore the cursor when the host handles Escape or leaves the editing surface.
    pub fn cancel_drag(&self) -> bool {
        if let Some(drag) = self.0.drag.take() {
            self.0.selection.set(drag.start);
            return true;
        }
        false
    }

    /// Show both axes in the current column. Supply the current working color each frame.
    pub fn inline(
        &self,
        color: u32,
        targets: ContrastTargets,
        p: UiPalette,
        window: &Window,
        on_pick: impl Fn(&ColorPick, &mut Window, &mut App) + 'static,
    ) -> Div {
        self.controls(
            color,
            targets,
            Some(("Passes contrast", "Below target")),
            p,
            window,
            Rc::new(on_pick),
        )
    }

    /// Compare an accent or starting sample with the active surfaces. Pass None for an independent accent.
    pub fn expanded(
        &self,
        color: u32,
        guide: Option<AccentGuide<'_>>,
        p: UiPalette,
        window: &Window,
        on_pick: impl Fn(&ColorPick, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let (targets, labels) = match guide {
            Some(AccentGuide::Personal(colors)) => {
                (ContrastTargets::accent(colors), Some(("Meets 4.5:1", "Below 4.5:1")))
            }
            Some(AccentGuide::Sample(colors)) => (
                ContrastTargets::accent(colors),
                Some(("Sample meets 4.5:1", "Sample below 4.5:1")),
            ),
            None => (ContrastTargets::default(), None),
        };
        self.controls(color, targets, labels, p, window, Rc::new(on_pick))
            .id("custom-accent-picker")
            .role(Role::Group)
            .aria_label("Custom accent")
            .max_w(px(448.))
    }

    fn controls(
        &self,
        color: u32,
        targets: ContrastTargets,
        labels: Option<(&'static str, &'static str)>,
        p: UiPalette,
        window: &Window,
        listener: Listener,
    ) -> Div {
        if !self.dragging() {
            self.0.selection.set(self.0.selection.get().sync(color));
        }
        let selection = self.0.selection.get();
        let pass = targets.passes(selection.rgb);
        let status = labels.map(|(yes, no)| if pass { yes } else { no });
        let value = format!(
            "L {:.0}%  C {:.3}  H {:.0}°",
            selection.lightness * 100.,
            selection.chroma,
            selection.hue
        );
        let readout = div()
            .id("picker-readout")
            .role(Role::Status)
            .aria_label(status.map_or_else(|| value.clone(), |label| format!("{value} · {label}")))
            .flex()
            .flex_wrap()
            .gap_x_2()
            .items_center()
            .justify_between()
            .text_color(rgb(p.muted))
            .text_size(p.interface.px(12.))
            .child(div().font(p.mono.font()).text_size(p.mono.px(11.)).child(value))
            .when_some(status, |d, status| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(if pass {
                            p.icon(Icon::Check, p.text, 13.)
                        } else {
                            p.icon(Icon::Info, p.danger, 13.)
                        })
                        .child(status),
                )
            });
        div()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.slider(Part::Plane, targets, p, window, listener.clone()))
            .child(self.slider(Part::Hue, ContrastTargets::default(), p, window, listener))
            .child(readout)
    }

    fn slider(
        &self,
        part: Part,
        targets: ContrastTargets,
        p: UiPalette,
        window: &Window,
        listener: Listener,
    ) -> Stateful<Div> {
        let c = self.0.selection.get();
        let height = (f32::from(window.viewport_size().height) * 0.42).clamp(48., 168.);
        let (id, name, description, focus, height, value, range) = match part {
            Part::Plane => (
                "picker-plane",
                "Lightness and chroma",
                "Up and down change lightness. Left and right change chroma. Shift takes larger steps. Home selects gray, End the sRGB edge. A line, when present, marks the contrast target.",
                self.0.plane.clone(),
                height,
                format!(
                    "Lightness {:.0}%, chroma {:.3}, {}",
                    c.lightness * 100.,
                    c.chroma,
                    hex(c.rgb)
                ),
                (c.lightness * 100., 100.),
            ),
            Part::Hue => (
                "picker-hue",
                "Hue",
                "Arrows change hue by one degree, Shift by ten, Page Up and Page Down by thirty. Home and End reach the ends.",
                self.0.hue.clone(),
                32.,
                format!("{:.1}°", c.hue),
                (c.hue, 360.),
            ),
        };
        let focused = focus.is_focused(window);
        let bounds = Rc::new(Cell::new(None));
        let area = bounds.clone();
        let paint = self.clone();
        let on_drag = listener.clone();
        let surface = canvas(
            move |bounds, _, _| area.set(Some(bounds)),
            move |bounds, (), window, _| {
                paint
                    .0
                    .images
                    .borrow_mut()
                    .paint(part, c, targets, p.canvas, bounds, window);
                if part == Part::Plane {
                    paint.track_drag(on_drag, window);
                }
            },
        )
        .size_full();
        let mouse = self.clone();
        let press = listener.clone();
        let keyboard = self.clone();
        div()
            .id(id)
            .role(Role::Slider)
            .aria_label(name)
            .aria_description(description)
            .aria_value(value)
            .aria_numeric_value(range.0)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(range.1)
            .aria_numeric_value_step(1.)
            .track_focus(&focus)
            .map(|d| scroll::target(d, focused))
            .cursor(CursorStyle::Crosshair)
            .w_full()
            .h(px(height))
            .flex_none()
            .p(px(5.))
            .rounded(px(8.))
            .border_2()
            .border_color(transparent_black())
            .when(focused && window.last_input_was_keyboard(), |d| {
                d.border_dashed().border_color(rgb(p.focus))
            })
            .child(surface)
            .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, w, cx| {
                let Some(bounds) = bounds.get() else { return };
                let drag = Drag {
                    part,
                    bounds,
                    start: mouse.0.selection.get(),
                };
                let next = drag.at(event.position);
                mouse.0.drag.set(Some(drag));
                mouse.0.selection.set(next);
                focus.focus(w, cx);
                cx.stop_propagation();
                press(&ColorPick::Preview(next.rgb), w, cx);
            })
            .on_key_down(move |event: &KeyDownEvent, w, cx| {
                let key = &event.keystroke;
                if key.key == "escape" && keyboard.cancel_drag() {
                    cx.stop_propagation();
                    listener(&ColorPick::Cancel, w, cx);
                } else if !keyboard.dragging()
                    && let Some(next) = keyboard.0.selection.get().step(part, &key.key, key.modifiers)
                {
                    keyboard.0.selection.set(next);
                    cx.stop_propagation();
                    listener(
                        &ColorPick::Commit {
                            rgb: next.rgb,
                            repeated: event.is_held,
                        },
                        w,
                        cx,
                    );
                }
            })
    }

    fn track_drag(&self, listener: Listener, window: &mut Window) {
        let moving = self.clone();
        let preview = listener.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, w, cx| {
            if phase == DispatchPhase::Capture
                && let Some(drag) = moving.0.drag.get()
            {
                cx.stop_propagation();
                if event.dragging() {
                    let next = drag.at(event.position);
                    moving.0.selection.set(next);
                    preview(&ColorPick::Preview(next.rgb), w, cx);
                } else {
                    moving.cancel_drag();
                    preview(&ColorPick::Cancel, w, cx);
                }
            }
        });
        let release = self.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, w, cx| {
            if phase == DispatchPhase::Capture
                && event.button == MouseButton::Left
                && let Some(drag) = release.0.drag.take()
            {
                let next = drag.at(event.position);
                release.0.selection.set(next);
                cx.stop_propagation();
                listener(
                    &ColorPick::Commit {
                        rgb: next.rgb,
                        repeated: false,
                    },
                    w,
                    cx,
                );
            }
        });
    }
}

#[cfg(test)]
mod tests;
