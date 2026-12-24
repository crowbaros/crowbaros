// SPDX-License-Identifier: MIT
use super::{Action, Command, Control, Ink, Page, Studio, WorkingTheme};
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
pub(super) struct Picker {
    width: u32,
    height: u32,
    x: u32,
    y: u32,
}

impl Picker {
    pub(super) fn new(theme: &WorkingTheme) -> Self {
        let (width, height) = picture(theme).map_or((COLUMNS as u32, Ink::ALL.len().div_ceil(COLUMNS) as u32), |p| {
            (p.width, p.height)
        });
        Self {
            width,
            height,
            x: width / 2,
            y: height / 2,
        }
    }

    fn index(self) -> usize {
        (self.y * self.width + self.x) as usize
    }

    fn role(self) -> Ink {
        Ink::ALL[self.index().min(Ink::ALL.len() - 1)]
    }

    pub(super) fn value(self, theme: &WorkingTheme, canvas: u32) -> u32 {
        if let Some(picture) = picture(theme) {
            let pixels = picture.rgba.as_chunks::<4>().0;
            let [r, g, b, a] = pixels[self.index()];
            mix(canvas, from_rgb(r, g, b), f64::from(a) / 255.)
        } else {
            self.role().rgb(&theme.colors())
        }
    }

    fn locate(&mut self, bounds: Bounds<Pixels>, at: Point<Pixels>) -> bool {
        if !bounds.contains(&at) || bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return false;
        }
        let offset = at - bounds.origin;
        let axis =
            |coordinate: Pixels, span: Pixels, count: u32| ((coordinate / span * count as f32) as u32).min(count - 1);
        self.x = axis(offset.x, bounds.size.width, self.width);
        self.y = axis(offset.y, bounds.size.height, self.height);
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
            "home" => {
                self.x = 0;
                self.y = 0;
            }
            "end" => {
                self.x = self.width - 1;
                self.y = self.height - 1;
            }
            _ => return false,
        }
        true
    }

    fn fitted(self, w: &Window, short: bool) -> Size<Pixels> {
        let viewport = w.viewport_size();
        let max_width = (f32::from(viewport.width) - 24.).clamp(1., 820.);
        let max_height = (f32::from(viewport.height) - if short { 82. } else { 176. }).max(1.);
        let ratio = self.width as f32 / self.height as f32;
        let width = max_width.min(max_height * ratio);
        size(px(width.max(1.)), px((width / ratio).max(1.)))
    }

    fn marker(self, area: Size<Pixels>) -> Div {
        let x = area.width * ((self.x as f32 + 0.5) / self.width as f32);
        let y = area.height * ((self.y as f32 + 0.5) / self.height as f32);
        div()
            .absolute()
            .left(x - px(8.))
            .top(y - px(8.))
            .size(px(16.))
            .rounded_full()
            .border_2()
            .border_color(rgb(0))
            .child(div().size_full().rounded_full().border_2().border_color(rgb(0xffffff)))
    }
}

fn palette(theme: &WorkingTheme) -> Div {
    let colors = theme.colors();
    div()
        .grid()
        .grid_cols(COLUMNS as u16)
        .grid_rows(Ink::ALL.len().div_ceil(COLUMNS) as u16)
        .size_full()
        .children(
            Ink::ALL
                .iter()
                .map(|&role| div().size_full().bg(rgb(role.rgb(&colors)))),
        )
}

impl super::Workspace {
    fn aim(&mut self, bounds: Bounds<Pixels>, at: Point<Pixels>, cx: &mut Context<Studio>) -> bool {
        let Page::Sample(picker) = &mut self.session.page else {
            return false;
        };
        let old = *picker;
        if !picker.locate(bounds, at) {
            return false;
        }
        if old != *picker {
            cx.notify();
        }
        true
    }
}
impl Picker {
    pub(super) fn view(
        self,
        editor: &mut super::Editor<'_>,
        theme: &WorkingTheme,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Div {
        let picker = self;
        let p = editor.palette;
        let short = w.viewport_size().height < px(280.) || w.viewport_size().width < px(440.);
        let area = picker.fitted(w, short);
        let color = picker.value(theme, p.canvas);
        let value = hex(color);
        let preview = theme.selected().and_then(|i| editor.previews.get(i)).cloned();
        let (label, position) = if preview.is_some() {
            ("Sample wallpaper", format!("({}, {})", picker.x + 1, picker.y + 1))
        } else {
            ("Sample palette", picker.role().label().to_owned())
        };
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let motion = bounds.clone();
        let click = bounds.clone();
        let h = editor.controls.handle(Control::Color(Command::UseSample), cx);
        let image = div()
            .id("sample-content")
            .role(Role::Button)
            .aria_label(label)
            .aria_value(format!("{value} · {position}"))
            .aria_description("Move with the arrows. Enter takes the color. Escape cancels.")
            .track_focus(&h)
            .w(area.width)
            .h(area.height)
            .relative()
            .cursor(CursorStyle::Crosshair)
            .bg(rgb(p.canvas))
            .child(if let Some(image) = preview {
                img(image).size_full().object_fit(ObjectFit::Fill).into_any_element()
            } else {
                palette(theme).into_any_element()
            })
            .child(picker.marker(area))
            .child(
                canvas(move |area, _, _| bounds.set(area), |_, (), _, _| ())
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                s.colors.aim(motion.get(), e.position, cx);
            }))
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                if !e.is_keyboard() && s.colors.aim(click.get(), e.position(), cx) {
                    s.execute(Action::Color(Command::UseSample), w, cx);
                }
            }))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if is_activate_key(e) {
                    cx.stop_propagation();
                    s.execute(Action::Color(Command::UseSample), w, cx);
                } else if let Page::Sample(picker) = &mut s.colors.session.page
                    && picker.step(&e.keystroke)
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        let hint = div()
            .id("sample-value")
            .role(Role::Status)
            .aria_label(format!("Sample {value}"))
            .flex()
            .items_center()
            .gap(px(8.))
            .when(!short, |d| d.child(editor.colors.role.label()))
            .child(compact::color_sample(p, color).size(px(18.)).rounded(px(4.)))
            .child(div().font(p.mono.font()).text_size(p.mono.px(13.)).child(value))
            .when(!short, |d| d.child(div().text_color(rgb(p.muted)).child(position)));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(if short { 4. } else { 12. }))
            .when(!short, |d| {
                d.child(
                    div()
                        .font_weight(p.interface.emphasis())
                        .text_size(p.interface.px(16.))
                        .child(label),
                )
            })
            .child(
                div()
                    .flex_none()
                    .p(px(3.))
                    .border_2()
                    .rounded(px(6.))
                    .border_color(if h.is_focused(w) {
                        rgb(p.focus).into()
                    } else {
                        transparent_black()
                    })
                    .when(h.is_focused(w), Styled::border_dashed)
                    .child(image),
            )
            .child(hint)
            .when(!short, |d| {
                d.child(
                    div()
                        .text_color(rgb(p.muted))
                        .child("Click to take a color, or move with the arrows and press Enter."),
                )
            })
    }
}
