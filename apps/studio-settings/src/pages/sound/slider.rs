use super::{Controls, Target, device_label};
use crate::Settings;
use crate::pages::choices;
use crate::theme::Palette;
use crowbar_actions::sound::AudioEndpoint;
use crowbar_ui::compact::signal;
use gpui::{
    Bounds, Context, DispatchPhase, Div, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Role, Stateful, Window, canvas, fill, point, prelude::*, px, rgb, size,
};
use std::cell::Cell;
use std::rc::Rc;

pub(super) struct Drag {
    pub(super) target: Target,
    rail: Bounds<Pixels>,
    pub(super) level: u32,
}

impl Drag {
    fn at(&self, x: Pixels) -> u32 {
        (((x - self.rail.left()) / self.rail.size.width).clamp(0., 1.) * 100.).round() as u32
    }
}

pub(super) fn tracking(cx: &Context<Settings>) -> impl IntoElement {
    let preview = cx.listener(|this, event: &MouseMoveEvent, _, cx| {
        let page = &mut this.pages.sound;
        let Some(drag) = &mut page.drag else { return };
        if !event.dragging() {
            page.drag = None;
            cx.notify();
            return;
        }
        let next = drag.at(event.position.x);
        if next != drag.level {
            drag.level = next;
            cx.notify();
        }
        cx.stop_propagation();
    });
    let release = cx.listener(|this, event: &MouseUpEvent, _, cx| {
        let page = &mut this.pages.sound;
        if let Some(drag) = page.drag.take() {
            let level = drag.at(event.position.x);
            page.set_level(drag.target, level, cx);
            cx.stop_propagation();
            cx.notify();
        }
    });
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    preview(event, window, cx);
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    release(event, window, cx);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Controls {
    pub(super) fn slider(
        &self,
        endpoint: &AudioEndpoint,
        level: u32,
        enabled: bool,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Stateful<Div> {
        let bounds = Rc::new(Cell::new(None));
        let area = bounds.clone();
        let color = if endpoint.muted { p.muted } else { signal(p) };
        let settings = cx.weak_entity();
        let volume = self.volume.clone();
        let rail = canvas(
            move |bounds, window, cx| {
                let width = (bounds.size.width - px(14.)).max(px(1.));
                let rail = Bounds::new(
                    point(bounds.left() + px(7.), bounds.center().y - px(2.)),
                    size(width, px(4.)),
                );
                area.set(Some(rail));
                if volume.is_focused(window)
                    && let Some(settings) = settings.upgrade()
                    && settings
                        .read(cx)
                        .pages
                        .sound
                        .drag
                        .as_ref()
                        .is_some_and(|drag| drag.rail != rail)
                {
                    settings.update(cx, |settings, cx| {
                        settings.pages.sound.drag = None;
                        cx.notify();
                    });
                }
                rail
            },
            move |_, rail, window, _| {
                let distance = rail.size.width * (level.min(100) as f32 / 100.);
                window.paint_quad(fill(rail, rgb(p.line)).corner_radii(px(2.)));
                if distance > px(0.) {
                    let filled = Bounds::new(rail.origin, size(distance, rail.size.height));
                    window.paint_quad(fill(filled, rgb(color)).corner_radii(px(2.)));
                }
                let thumb = Bounds::new(
                    point(rail.left() + distance - px(7.), rail.center().y - px(7.)),
                    size(px(14.), px(14.)),
                );
                window.paint_quad(fill(thumb, rgb(color)).corner_radii(px(7.)));
            },
        )
        .size_full();
        let focus = self.volume.clone();
        let target = self.target.clone();
        let keyboard = target.clone();
        let value = if endpoint.muted {
            format!("{level}%, muted")
        } else {
            format!("{level}%")
        };
        choices::control(&self.volume, p, window, enabled)
            .role(Role::Slider)
            .aria_label(format!("{} volume", endpoint.name))
            .aria_description(device_label(target.kind, endpoint.is_default))
            .aria_value(value)
            .aria_numeric_value(f64::from(level))
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(f64::from(level.max(100)))
            .aria_numeric_value_step(5.)
            .flex_1()
            .min_h(px(26.))
            .h(px(26.))
            .p_0()
            .child(rail)
            .when(enabled, |slider| {
                slider.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                        let Some(rail) = bounds.get() else { return };
                        let mut drag = Drag {
                            target: target.clone(),
                            rail,
                            level,
                        };
                        drag.level = drag.at(event.position.x);
                        this.pages.sound.drag = Some(drag);
                        w.focus(&focus, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
            })
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let next = match event.keystroke.key.as_str() {
                    "left" | "down" => level.saturating_sub(5),
                    "right" | "up" => (level + 5).min(level.max(100)),
                    "home" => 0,
                    "end" => 100,
                    _ => return,
                };
                cx.stop_propagation();
                if enabled && this.pages.sound.drag.is_none() {
                    this.pages.sound.set_level(keyboard.clone(), next, cx);
                }
            }))
    }
}
