// SPDX-License-Identifier: MIT

use super::super::{Action, Ink, Key, Studio, WorkingTheme, controls::quiet};
use crowbar_actions::appearance::BackgroundPreview;
use crowbar_theme::{from_rgb, hex, mix};
use crowbar_ui::{compact, is_activate_key};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

const COLUMNS: usize = 6;

fn picture(theme: &WorkingTheme) -> Option<&BackgroundPreview> {
    Some(theme.pictures().get(theme.selected()?)?.preview())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) struct Sampler {
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    source: Option<[u8; 32]>,
}

impl Sampler {
    pub(super) fn new(theme: &WorkingTheme) -> Self {
        let rows = Ink::ALL.len().div_ceil(COLUMNS) as u32;
        let (width, height) = picture(theme).map_or((COLUMNS as u32, rows), |shown| (shown.width, shown.height));
        Self {
            width,
            height,
            x: width / 2,
            y: height / 2,
            source: picture(theme).map(|shown| shown.digest),
        }
    }

    pub(super) fn follow(&mut self, theme: &WorkingTheme) {
        if self.source != picture(theme).map(|shown| shown.digest) {
            *self = Self::new(theme);
        }
    }

    fn index(self) -> usize {
        (self.y * self.width + self.x) as usize
    }

    fn role(self) -> Ink {
        Ink::ALL[self.index().min(Ink::ALL.len() - 1)]
    }

    pub(super) fn value(self, theme: &WorkingTheme, canvas: u32) -> u32 {
        match picture(theme) {
            Some(shown) => {
                let pixels = shown.rgba.as_chunks::<4>().0;
                let [r, g, b, a] = pixels[self.index().min(pixels.len() - 1)];
                mix(canvas, from_rgb(r, g, b), f64::from(a) / 255.)
            }
            None => self.role().rgb(&theme.colors()),
        }
    }

    fn aim(&mut self, area: Bounds<Pixels>, at: Point<Pixels>) -> bool {
        if !area.contains(&at) || area.is_empty() {
            return false;
        }
        let offset = at - area.origin;
        let axis = |along: Pixels, span: Pixels, count: u32| ((along / span * count as f32) as u32).min(count - 1);
        self.x = axis(offset.x, area.size.width, self.width);
        self.y = axis(offset.y, area.size.height, self.height);
        true
    }

    fn step(&mut self, key: &Keystroke) -> bool {
        let step = if key.modifiers == Modifiers::shift() {
            10
        } else if key.modifiers.modified() {
            return false;
        } else {
            1
        };
        match key.key.as_str() {
            "left" => self.x = self.x.saturating_sub(step),
            "right" => self.x = (self.x + step).min(self.width - 1),
            "up" => self.y = self.y.saturating_sub(step),
            "down" => self.y = (self.y + step).min(self.height - 1),
            "home" => (self.x, self.y) = (0, 0),
            "end" => (self.x, self.y) = (self.width - 1, self.height - 1),
            _ => return false,
        }
        true
    }

    fn mark(self, area: Size<Pixels>) -> Div {
        let x = area.width * ((self.x as f32 + 0.5) / self.width as f32);
        let y = area.height * ((self.y as f32 + 0.5) / self.height as f32);
        div()
            .absolute()
            .left(x - px(9.))
            .top(y - px(9.))
            .size(px(18.))
            .rounded_full()
            .border_2()
            .border_color(rgb(0))
            .child(div().size_full().rounded_full().border_2().border_color(rgb(0xffffff)))
    }

    pub(in crate::ui) fn view(
        self,
        s: &mut Studio,
        image: Option<std::sync::Arc<RenderImage>>,
        room: Size<Pixels>,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Div {
        let p = s.palette;
        let Some(theme) = s.theme() else { return div() };
        let color = self.value(theme, p.canvas);
        let colors = theme.colors();
        let (name, place) = if image.is_some() {
            ("Sample the wallpaper", format!("{}, {}", self.x + 1, self.y + 1))
        } else {
            ("Sample the palette", self.role().label().to_owned())
        };
        let ratio = self.width as f32 / self.height as f32;
        let width = room
            .width
            .min((room.height - px(64.)).max(px(24.)) * ratio)
            .max(px(24.));
        let area = size(width, width / ratio);
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let (moves, clicks) = (bounds.clone(), bounds.clone());
        let focus = s.controls.handle(Key::TakeSample, cx);
        let aim = |s: &mut Studio, area: Bounds<Pixels>, at: Point<Pixels>, cx: &mut Context<Studio>| {
            let Some(sampler) = &mut s.picker.sampler else {
                return false;
            };
            let before = *sampler;
            let hit = sampler.aim(area, at);
            if before != *sampler {
                cx.notify();
            }
            hit
        };
        let surface = div()
            .id("sampler")
            .role(Role::Button)
            .aria_label(name)
            .aria_value(format!("{} · {place}", hex(color)))
            .aria_description("Arrows move the target. Enter takes the color. Escape cancels.")
            .track_focus(&focus)
            .w(area.width)
            .h(area.height)
            .flex_none()
            .relative()
            .rounded(px(8.))
            .overflow_hidden()
            .cursor(CursorStyle::Crosshair)
            .map(|d| match image {
                Some(image) => d.child(img(image).size_full().rounded(px(8.)).object_fit(ObjectFit::Fill)),
                None => d.child(
                    div()
                        .grid()
                        .grid_cols(COLUMNS as u16)
                        .grid_rows(self.height as u16)
                        .size_full()
                        .children(Ink::ALL.iter().map(|role| div().size_full().bg(rgb(role.rgb(&colors))))),
                ),
            })
            .child(self.mark(area))
            .child(
                canvas(move |area, _, _| bounds.set(area), |_, (), _, _| ())
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_move(cx.listener(move |s, event: &MouseMoveEvent, _, cx| {
                aim(s, moves.get(), event.position, cx);
            }))
            .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                if !event.is_keyboard() && aim(s, clicks.get(), event.position(), cx) {
                    s.execute(Action::TakeSample, w, cx);
                }
            }))
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                if is_activate_key(event) {
                    cx.stop_propagation();
                    s.execute(Action::TakeSample, w, cx);
                } else if let Some(sampler) = &mut s.picker.sampler
                    && sampler.step(&event.keystroke)
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_none()
                    .rounded(px(10.))
                    .border_2()
                    .border_color(transparent_black())
                    .when(focus.is_focused(w) && w.last_input_was_keyboard(), |d| {
                        d.border_color(rgb(p.focus))
                    })
                    .child(surface),
            )
            .child(
                div()
                    .id("sampled")
                    .role(Role::Status)
                    .aria_label(format!("Color {}", hex(color)))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .child(compact::color_sample(p, color).size(px(24.)).rounded(px(6.)))
                    .child(div().font(p.mono.font()).text_size(p.mono.px(13.)).child(hex(color)))
                    .child(quiet(p, "Click to take this color · Esc cancels")),
            )
    }
}
