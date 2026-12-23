// SPDX-License-Identifier: MIT
use super::*;
use gpui::{Div, KeyDownEvent, MouseUpEvent, Role, ScrollEvent, Stateful};

use super::layout::{CAPTION, FOOT, GAP, STATUS, TOOLS, stage_size};

fn rect(x: f32, y: f32, width: f32, height: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(width)).h(px(height))
}

fn key(view: &mut Viewer, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Viewer>) {
    let Some(session) = &view.lightbox else { return };
    let m = event.keystroke.modifiers;
    let k = event.keystroke.key.as_str();
    if m.alt || m.platform || m.function {
        return;
    }
    let command = if m.control {
        match k {
            "q" => {
                if view.may_close(w, cx) {
                    w.remove_window();
                }
                return;
            }
            "s" if !event.is_held => {
                view.save_copy(w, cx);
                return;
            }
            "e" => Command::Redline(false),
            "l" if m.shift => Command::Redline(true),
            "a" if m.shift => Command::Ask,
            "p" if m.shift => Command::Theme,
            "w" if m.shift => Command::Pin,
            "d" if m.shift => Command::Close,
            "0" => Command::Fit,
            "=" | "+" => Command::Zoom(1.25, Point::default()),
            "-" => Command::Zoom(0.8, Point::default()),
            _ => return,
        }
    } else {
        match k {
            "f6" if matches!(session.mode, Mode::Swipe | Mode::Onion) => {
                if !event.is_held {
                    if view.slider_focus.is_focused(w) {
                        view.focus.focus(w, cx);
                    } else {
                        view.slider_focus.focus(w, cx);
                    }
                }
                cx.stop_propagation();
                return;
            }
            "escape" => Command::Close,
            "1" => Command::Mode(Mode::Side),
            "2" => Command::Mode(Mode::Swipe),
            "3" => Command::Mode(Mode::Onion),
            "4" => Command::Mode(Mode::Grid),
            "p" => Command::Pick,
            "x" => Command::Reject,
            "space" => Command::Blink,
            "left" if m.shift => Command::Pan(-32., 0.),
            "right" if m.shift => Command::Pan(32., 0.),
            "up" if m.shift => Command::Pan(0., -32.),
            "down" if m.shift => Command::Pan(0., 32.),
            "left" => Command::Select(session.selected + session.items.len() - 1),
            "right" => Command::Select(session.selected + 1),
            "up" | "]" => Command::Adjust(0.05),
            "down" | "[" => Command::Adjust(-0.05),
            _ => return,
        }
    };
    if !event.is_held
        || matches!(
            command,
            Command::Pan(..) | Command::Adjust(_) | Command::Zoom(..) | Command::Select(_)
        )
    {
        Lightbox::run(view, command, w, cx);
    }
    cx.stop_propagation();
}

fn release(view: &mut Viewer, e: &MouseUpEvent, w: &mut Window, cx: &mut Context<Viewer>) {
    if let Some(session) = &mut view.lightbox
        && session.drag.is_some()
    {
        session.motion(e.position, w.viewport_size(), view.palette);
        session.drag = None;
        cx.notify();
    }
}

impl Lightbox {
    fn picture(&self, index: usize, width: f32, height: f32, view: &Viewer, cx: &Context<Viewer>) -> Div {
        let raster = &self.items[index].raster;
        let (iw, ih) = self.picture_size(index, width, height);
        let offset = |size: f32, outer: f32, pan: Pixels| {
            let limit = ((size - outer) / 2.).max(0.);
            (outer - size) / 2. + f32::from(pan).clamp(-limit, limit)
        };
        rect(offset(iw, width, self.pan.x), offset(ih, height, self.pan.y), iw, ih)
            .child(view.picture_pixels(raster, cx))
    }

    fn caption(&self, index: usize, p: UiPalette, cx: &Context<Viewer>) -> Stateful<Div> {
        let label = self.label(index);
        let selected = index == self.selected;
        div()
            .id(("proof-caption", index))
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_selected(selected)
            .h(p.grow(CAPTION))
            .min_w_0()
            .flex_1()
            .px(px(8.))
            .flex()
            .items_center()
            .bg(rgb(if selected { p.surface_elevated } else { p.surface }))
            .border_b_2()
            .border_color(rgb(if selected { p.focus } else { p.line }))
            .cursor_pointer()
            .hover(move |d| d.bg(rgb(p.surface_elevated)))
            .child(div().min_w_0().truncate().child(label))
            .on_click(cx.listener(move |v, _, w, cx| Self::run(v, Command::Select(index), w, cx)))
    }

    fn slider(&self, width: f32, height: f32, view: &Viewer, w: &Window, cx: &Context<Viewer>) -> Stateful<Div> {
        let p = view.palette;
        let swipe = self.mode == Mode::Swipe;
        let fraction = self.fraction();
        let x = fraction * width;
        let left = if swipe {
            (x - 14.).clamp(0., (width - 28.).max(0.))
        } else {
            0.
        };
        let track = if swipe { 28. } else { width };
        let name = if swipe { "Swipe divider" } else { "Overlay opacity" };
        render::slider(
            rect(left, 0., track, height).id("proof-slider"),
            f64::from(fraction) * 100.,
            100.,
            5.,
            cx,
            |view, value, cx| {
                if !view.busy
                    && let Some(session) = &mut view.lightbox
                {
                    view.status.clear();
                    session.set_fraction((value / 100.) as f32);
                    cx.notify();
                }
            },
        )
        .track_focus(&view.slider_focus)
        .aria_label(name)
        .aria_keyshortcuts("F6 ArrowUp ArrowDown")
        .aria_value(format!("{:.0}%", fraction * 100.))
        .when(view.slider_focus.is_focused(w), |slider| {
            slider.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_2()
                    .border_dashed()
                    .border_color(rgb(p.focus)),
            )
        })
        .cursor(gpui::CursorStyle::ResizeLeftRight)
        .when(swipe, |d| d.child(rect(x - left - 1., 0., 2., height).bg(rgb(p.focus))))
        .when(!swipe, |d| {
            d.child(rect(0., height / 2. - 2., width, 4.).bg(rgb(p.line)))
                .child(rect(0., height / 2. - 2., x, 4.).bg(rgb(p.accent)))
        })
        .child(
            rect(
                (x - left - 8.).clamp(0., (track - 16.).max(0.)),
                height / 2. - 8.,
                16.,
                16.,
            )
            .rounded_full()
            .bg(rgb(p.accent))
            .border_2()
            .border_color(rgb(p.canvas)),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, e: &MouseDownEvent, w, cx| {
                if !view.busy
                    && let Some(session) = &mut view.lightbox
                {
                    view.status.clear();
                    view.slider_focus.focus(w, cx);
                    session.drag = Some(Drag::Slider { left: GAP, width });
                    session.motion(e.position, w.viewport_size(), view.palette);
                    cx.notify();
                }
                cx.stop_propagation();
            }),
        )
    }

    fn stage(&self, width: f32, height: f32, view: &Viewer, w: &Window, cx: &Context<Viewer>) -> Div {
        let p = view.palette;
        let (cols, iw, ih) = self.panes(w.viewport_size(), p);
        let caption = f32::from(p.grow(CAPTION));
        let cell = iw + GAP;
        let row = ih + GAP + caption;
        let count = if self.mode == Mode::Grid {
            self.items.len()
        } else {
            cols
        };
        let mut stage = div()
            .relative()
            .w(px(width))
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .on_scroll(cx.listener(move |v, e: &ScrollEvent, w, cx| {
                let delta = f32::from(e.delta.pixel_delta(px(1.)).y);
                let factor = quiet::wheel_factor(delta, e.delta.precise());
                let x = f32::from(e.position.x) - GAP;
                let top = f32::from(crowbar_ui::titlebar_height(p) + p.grow(TOOLS)) + GAP + caption;
                let y = f32::from(e.position.y) - top;
                if x < 0. || y < 0. || (y / row).floor() * cols as f32 + (x / cell).floor() >= count as f32 {
                    return;
                }
                let (x, y) = (x % cell, y % row);
                if x <= iw && y <= ih && (factor - 1.).abs() > f32::EPSILON {
                    let anchor = gpui::point(px(x - iw / 2.), px(y - ih / 2.));
                    Self::run(v, Command::Zoom(factor, anchor), w, cx);
                }
            }));
        let pair = [0, self.peer];
        if matches!(self.mode, Mode::Side | Mode::Grid) {
            let indices = if self.mode == Mode::Grid {
                (0..self.items.len()).collect::<Vec<_>>()
            } else {
                pair.to_vec()
            };
            for (n, index) in indices.into_iter().enumerate() {
                let tile = rect((n % cols) as f32 * cell, (n / cols) as f32 * row, iw, row - GAP)
                    .flex()
                    .flex_col()
                    .child(self.caption(index, p, cx).flex_none())
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(ih))
                            .overflow_hidden()
                            .id(("proof-image", index))
                            .role(Role::Image)
                            .aria_label(self.label(index))
                            .child(self.picture(index, iw, ih, view, cx))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |view, e: &MouseDownEvent, _, cx| {
                                    if !view.busy
                                        && let Some(session) = &mut view.lightbox
                                    {
                                        view.status.clear();
                                        session.select(index);
                                        session.drag = Some(Drag::Pan(e.position));
                                        cx.notify();
                                    }
                                }),
                            ),
                    );
                stage = stage.child(tile);
            }
            return stage;
        }
        let swipe = self.mode == Mode::Swipe;
        let h = ih;
        stage = stage.child(
            rect(0., 0., width, caption)
                .flex()
                .gap(px(8.))
                .children(pair.map(|i| self.caption(i, p, cx))),
        );
        let layer = |index| {
            self.picture(index, width, h, view, cx)
                .id(("proof-image", index))
                .role(Role::Image)
                .aria_label(self.label(index))
        };
        let mut stack = rect(0., caption, width, h).overflow_hidden().on_mouse_down(
            MouseButton::Left,
            cx.listener(|view, e: &MouseDownEvent, w, cx| {
                if !view.busy
                    && let Some(session) = &mut view.lightbox
                {
                    view.focus.focus(w, cx);
                    session.drag = Some(Drag::Pan(e.position));
                    cx.notify();
                }
            }),
        );
        if let Some(index) = self.blink {
            stack = stack.child(layer(index));
        } else if swipe {
            stack = stack
                .child(layer(self.peer))
                .child(
                    rect(0., 0., width * self.curtain, h)
                        .bg(rgb(p.canvas))
                        .overflow_hidden()
                        .child(layer(0)),
                )
                .child(self.slider(width, h, view, w, cx));
        } else {
            stack = stack.child(layer(0)).child(layer(self.peer).opacity(self.opacity));
        }
        stage.child(stack).when(!swipe, |d| {
            d.child(rect(0., caption + h, width, 32.).child(self.slider(width, 32., view, w, cx)))
        })
    }

    pub(crate) fn render(&self, view: &Viewer, w: &mut Window, cx: &mut Context<Viewer>) -> AnyElement {
        let p = view.palette;
        let weak = cx.weak_entity();
        w.set_window_title("Compare — Viewer");
        let (width, height) = stage_size(w.viewport_size(), p);
        let button = |label: &'static str, shortcut: &'static str, cmd: Command| {
            let enabled = !view.busy && (!matches!(cmd, Command::Pin) || view.wallpaper_source.is_some());
            let active = matches!(cmd, Command::Mode(mode) if mode == self.mode);
            let variant = if matches!(cmd, Command::Ask) {
                crowbar_ui::ButtonVariant::Primary
            } else {
                crowbar_ui::ButtonVariant::Ghost
            };
            crowbar_ui::button(label, None, label, p, w, variant, enabled)
                .h(p.grow(32.))
                .px(px(8.))
                .flex_none()
                .whitespace_nowrap()
                .aria_keyshortcuts(shortcut)
                .when(matches!(cmd, Command::Mode(_)), |d| d.aria_selected(active))
                .when(matches!(cmd, Command::Blink), |d| {
                    d.aria_toggled(self.blink.is_some().into())
                })
                .when(active, |d| d.border_color(rgb(p.focus)))
                .when(enabled, |d| {
                    d.on_click(cx.listener(move |v, _, w, cx| Self::run(v, cmd, w, cx)))
                })
        };
        let modes = div()
            .flex()
            .gap(px(4.))
            .child(button("Side by side", "1", Command::Mode(Mode::Side)))
            .child(button("Swipe", "2", Command::Mode(Mode::Swipe)))
            .child(button("Onion skin", "3", Command::Mode(Mode::Onion)))
            .child(button("Grid", "4", Command::Mode(Mode::Grid)));
        let row = || div().w_full().flex_none().flex().items_center().gap(px(4.)).px(px(8.));
        let status = if view.status.is_empty() {
            match self.mode {
                Mode::Swipe => format!("Divider {:.0}% · Drag the divider or press ↑ / ↓", self.curtain * 100.),
                Mode::Onion if self.blink.is_some() => "Blink · Space switches images · ↑ / ↓ resumes blending".into(),
                Mode::Onion => format!("Opacity {:.0}% · ↑ / ↓ to adjust · Space to blink", self.opacity * 100.),
                _ => "1–4 switch modes · ← / → select · Shift + arrows pan · P picks · X rejects".into(),
            }
        } else {
            view.status.clone()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .key_context("ViewerLightbox")
            .track_focus(&view.focus)
            .on_key_down(cx.listener(key))
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, w, cx| {
                if e.dragging()
                    && let Some(session) = &mut v.lightbox
                    && session.drag.is_some()
                {
                    session.motion(e.position, w.viewport_size(), v.palette);
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(release))
            .child(
                crowbar_ui::titlebar(
                    "Compare",
                    crowbar_ui::window_controls(p, w, move |w, cx| {
                        if weak.update(cx, |s, cx| s.may_close(w, cx)).unwrap_or(true) {
                            w.remove_window();
                        }
                    })
                    .focus(&view.window_controls_focus),
                    p,
                )
                .leading(button("Done", "Escape", Command::Close))
                .trailing(modes),
            )
            .child(
                row()
                    .h(p.grow(TOOLS))
                    .child(button(
                        "Previous",
                        "ArrowLeft",
                        Command::Select(self.selected + self.items.len() - 1),
                    ))
                    .child(button("Next", "ArrowRight", Command::Select(self.selected + 1)))
                    .child(div().flex_1().min_w_0().truncate().child(self.label(self.selected)))
                    .when(self.mode == Mode::Onion, |d| {
                        d.child(button("Blink", "Space", Command::Blink))
                    })
                    .child(button("−", "Control+-", Command::Zoom(0.8, Point::default())).aria_label("Zoom out"))
                    .child(button("Fit", "Control+0", Command::Fit))
                    .child(button("+", "Control+=", Command::Zoom(1.25, Point::default())).aria_label("Zoom in"))
                    .child(format!("{:.0}%", 100. * self.zoom)),
            )
            .child(div().p(px(GAP)).child(self.stage(width, height, view, w, cx)))
            .child(
                row()
                    .h(p.grow(FOOT))
                    .bg(rgb(p.surface))
                    .child(button(
                        if self.winner == Some(self.selected) {
                            "Unpick"
                        } else {
                            "Pick"
                        },
                        "P",
                        Command::Pick,
                    ))
                    .child(button(
                        if self.selected().rejected { "Restore" } else { "Reject" },
                        "X",
                        Command::Reject,
                    ))
                    .when(self.image_winner(), |d| {
                        d.child(button("Pin as wallpaper", "Control+Shift+W", Command::Pin))
                            .child(button("Theme Studio", "Control+Shift+P", Command::Theme))
                    })
                    .child(div().flex_1())
                    .child(button("Mark up", "Control+E", Command::Redline(false)))
                    .child(button("Select area", "Control+Shift+L", Command::Redline(true)))
                    .child(button("Ask Agent", "Control+Shift+A", Command::Ask)),
            )
            .child(
                row()
                    .h(p.grow(STATUS))
                    .bg(rgb(p.surface))
                    .text_color(rgb(p.muted))
                    .child(
                        div()
                            .id("proof-status")
                            .when(!view.status.is_empty(), |d| {
                                d.role(Role::Status).aria_label(status.clone())
                            })
                            .truncate()
                            .child(status),
                    ),
            )
            .into_any_element()
    }
}
