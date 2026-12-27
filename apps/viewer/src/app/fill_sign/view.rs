// SPDX-License-Identifier: MIT
use super::ui::Command;
use super::*;
use crowbar_ui::{ButtonVariant, action_button};
use gpui::{Div, Role, Stateful, relative};
use std::{cell::Cell, rc::Rc};

pub(super) enum Drag {
    Threshold(Bounds<Pixels>),
    Item {
        index: usize,
        area: Area,
        start: Point<Pixels>,
        size: Size<Pixels>,
        resize: bool,
    },
}

fn fraction(at: Pixels, origin: Pixels, length: Pixels) -> f32 {
    (f32::from(at - origin) / f32::from(length).max(1.)).clamp(0., 1.)
}

impl Viewer {
    pub(crate) fn fill_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.end_fill_drag();
            return;
        }
        match self.fill.drag {
            Some(Drag::Threshold(bounds)) => {
                let t = (fraction(event.position.x, bounds.left(), bounds.size.width) * 254.).round() as u8 + 1;
                if self.fill.threshold != t {
                    self.threshold(t, cx);
                }
            }
            Some(Drag::Item {
                index,
                area,
                start,
                size,
                resize,
            }) => {
                let dx = f32::from(event.position.x - start.x);
                let dy = f32::from(event.position.y - start.y);
                let (w, h) = (f32::from(size.width), f32::from(size.height));
                if let Some(item) = self.fill.items.get_mut(index) {
                    let next = if resize {
                        let (sx, sy) = (area.width * w, area.height * h);
                        area.scaled(1. + (dx * sx + dy * sy) / (sx * sx + sy * sy))
                    } else {
                        area.moved(area.x + dx / w, area.y + dy / h)
                    };
                    if next != item.area {
                        item.area = next;
                        self.fill.draft.changed();
                    }
                }
                cx.notify();
            }
            None => (),
        }
    }

    pub(crate) fn fill_layer(
        &self,
        page: usize,
        width: f32,
        height: f32,
        entity: Entity<Self>,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    ) -> Div {
        if !self.fill.active {
            return div();
        }
        let active = !self.busy && self.prompt.is_none() && self.fill.photo.is_none();
        let p = self.palette;
        let mut layer = div().absolute().inset_0();
        if active {
            let owner = entity.clone();
            layer = layer
                .cursor(CursorStyle::Crosshair)
                .on_mouse_down(MouseButton::Left, move |e, w, cx| {
                    let Some(b) = bounds.get() else {
                        return;
                    };
                    let x = fraction(e.position.x, b.left(), b.size.width);
                    let y = fraction(e.position.y, b.top(), b.size.height);
                    owner.update(cx, |s, cx| {
                        s.focus.focus(w, cx);
                        s.fill.selected = None;
                        s.fill.anchor = Some((page, x, y));
                        s.report(format!("Page {} · S Signature · T Text · D Date", page + 1), cx);
                        cx.notify();
                    });
                    cx.stop_propagation();
                });
            if let Some((index, x, y)) = self.fill.anchor
                && page == index
            {
                layer = layer.child(
                    div()
                        .absolute()
                        .left(px(x * width - 5.))
                        .top(px(y * height - 5.))
                        .size(px(10.))
                        .rounded_full()
                        .bg(rgb(p.accent))
                        .border_2()
                        .border_color(rgb(p.on_accent)),
                );
            }
        }
        for (index, item) in self.fill.items.iter().enumerate().filter(|(_, i)| i.page == page) {
            let area = item.area;
            let selected = active && self.fill.selected == Some(index);
            let (left, top, dw, dh) = (
                area.x * width,
                area.y * height,
                area.width * width,
                area.height * height,
            );
            let mut mark = div()
                .id(("placed", index))
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(dw))
                .h(px(dh));
            let label = match &item.mark {
                Mark::Ink(ink) => {
                    mark = mark.child(img(ink.preview.clone()).size_full());
                    "Signature".to_string()
                }
                Mark::Text(text) | Mark::Date(text) => {
                    mark = mark.child(
                        div()
                            .size_full()
                            .whitespace_nowrap()
                            .font_family(crowbar_ui::FONT_UI)
                            .line_height(px(dh))
                            .text_size(px(dh / 1.4))
                            .text_color(rgb(0))
                            .child(text.clone()),
                    );
                    format!(
                        "{} {text}",
                        if matches!(item.mark, Mark::Date(_)) {
                            "Date"
                        } else {
                            "Text"
                        }
                    )
                }
            };
            mark = mark
                .role(Role::Group)
                .aria_label(format!("{label}, page {}, item {}", page + 1, index + 1))
                .aria_selected(selected)
                .aria_disabled(!active);
            if active {
                let owner = entity.clone();
                mark = mark
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(MouseButton::Left, move |e, w, cx| {
                        owner.update(cx, |s, cx| {
                            s.focus.focus(w, cx);
                            s.fill.selected = Some(index);
                            s.fill.anchor = None;
                            if e.click_count == 2 {
                                s.fill_command(Command::Edit, w, cx);
                            } else {
                                s.fill.drag = Some(Drag::Item {
                                    index,
                                    area,
                                    start: e.position,
                                    size: size(px(width), px(height)),
                                    resize: false,
                                });
                            }
                            cx.notify();
                        });
                        cx.stop_propagation();
                    });
            }
            if selected {
                let owner = entity.clone();
                mark = mark
                    .child(div().absolute().inset(px(-2.)).border_1().border_color(rgb(p.focus)))
                    .child(
                        div()
                            .id(("resize", index))
                            .role(Role::Slider)
                            .aria_label(format!("Resize item {} on page {}", index + 1, page + 1))
                            .aria_numeric_value(f64::from(area.width) * 100.)
                            .aria_value(format!("{:.1}% wide", area.width * 100.))
                            .aria_min_numeric_value(f64::from(area.scaled(0.).width) * 100.)
                            .aria_max_numeric_value(f64::from(area.scaled(f32::MAX).width) * 100.)
                            .aria_keyshortcuts("Shift+ArrowLeft Shift+ArrowRight Shift+ArrowUp Shift+ArrowDown")
                            .absolute()
                            .right(px(-12.))
                            .bottom(px(-12.))
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::ResizeUpLeftDownRight)
                            .child(
                                div()
                                    .size(px(12.))
                                    .bg(rgb(p.focus))
                                    .border_2()
                                    .border_color(rgb(p.canvas)),
                            )
                            .on_mouse_down(MouseButton::Left, move |e, w, cx| {
                                owner.update(cx, |s, cx| {
                                    s.focus.focus(w, cx);
                                    s.fill.drag = Some(Drag::Item {
                                        index,
                                        area,
                                        start: e.position,
                                        size: size(px(width), px(height)),
                                        resize: true,
                                    });
                                });
                                cx.stop_propagation();
                            }),
                    );
            }
            layer = layer.child(mark);
        }
        layer
    }

    fn fill_button(
        &mut self,
        label: &'static str,
        cmd: Command,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let owner = cx.entity();
        let enabled = enabled && !self.busy && self.fill.processing.is_none() && self.prompt.is_none();
        let focus = enabled.then(|| self.fill.controls.handle(label, cx));
        let variant = if matches!(cmd, Command::Save | Command::Keep) {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Ghost
        };
        action_button(
            label,
            focus.as_ref(),
            label,
            self.palette,
            w,
            variant,
            enabled,
            move |w, cx| {
                owner.update(cx, |s, cx| s.fill_command(cmd, w, cx));
            },
        )
        .h(self.palette.grow(32.))
        .px(px(8.))
        .whitespace_nowrap()
        .flex_shrink_0()
    }

    pub(crate) fn fill_toolbar(&mut self, w: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let mut bar = div()
            .id("fill-toolbar")
            .role(Role::Toolbar)
            .aria_label(if self.fill.managing {
                "Signatures"
            } else {
                "Fill & Sign"
            })
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .h(p.grow(TOOLBAR_HEIGHT))
            .flex_shrink_0()
            .bg(rgb(p.surface))
            .border_b_1()
            .border_color(rgb(p.line));
        if !self.fill.managing {
            let has = !self.fill.items.is_empty();
            let edit = self.selected_item().is_some_and(|i| matches!(i.mark, Mark::Text(_)));
            return bar
                .child(
                    self.fill_button("Signature", Command::Signature, true, w, cx)
                        .aria_keyshortcuts("S"),
                )
                .child(self.fill_button("Library", Command::Manage, true, w, cx))
                .child(
                    self.fill_button("Text", Command::Text, true, w, cx)
                        .aria_keyshortcuts("T"),
                )
                .child(
                    self.fill_button("Date", Command::Date, true, w, cx)
                        .aria_keyshortcuts("D"),
                )
                .child(div().flex_1())
                .child(self.fill_button("Next item", Command::Cycle(false), has, w, cx))
                .child(self.fill_button("Edit", Command::Edit, edit, w, cx))
                .child(self.fill_button("Delete", Command::Delete, self.fill.selected.is_some(), w, cx))
                .child(
                    self.fill_button("Save copy…", Command::Save, has, w, cx)
                        .aria_keyshortcuts("Control+S"),
                )
                .child(self.fill_button("Done", Command::Done, true, w, cx));
        }
        let importing = self.fill.photo.is_some();
        let image = if importing {
            &self.fill.candidate
        } else {
            &self.fill.signature
        };
        let available = image.is_some();
        let total = self.fill.library.len();
        let preview = div()
            .w(px(112.))
            .h(px(36.))
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgb(p.line))
            .overflow_hidden()
            .rounded(px(4.))
            .when_some(image.as_ref(), |d, ink| {
                d.child(img(ink.preview.clone()).size_full().object_fit(ObjectFit::Contain))
            });
        if importing {
            bar = bar.child(preview);
            if self.fill.threshold > 0 {
                bar = bar.child(self.threshold_slider(w, cx));
            } else {
                bar = bar.child("Transparent PNG").child(div().flex_1());
            }
            bar = bar.child(self.fill_button("Keep and place", Command::Keep, available, w, cx));
        } else if self.fill.remove_pending {
            bar = bar
                .child(preview)
                .role(Role::AlertDialog)
                .aria_label("Remove this saved signature?")
                .child("Remove this saved signature?")
                .child(div().flex_1())
                .child(self.fill_button("Confirm removal", Command::Remove, true, w, cx));
        } else {
            bar = bar.child(self.fill_button("Import…", Command::Import, true, w, cx));
            if total > 0 {
                bar = bar
                    .child(
                        self.fill_button("Previous", Command::Browse(true), total > 1, w, cx)
                            .aria_label("Previous signature"),
                    )
                    .child(preview)
                    .child(format!("{} / {total}", self.fill.current + 1))
                    .child(
                        self.fill_button("Next", Command::Browse(false), total > 1, w, cx)
                            .aria_label("Next signature"),
                    )
                    .child(div().flex_1())
                    .child(self.fill_button("Remove", Command::Remove, true, w, cx))
                    .child(self.fill_button("Place", Command::Signature, available, w, cx));
            } else {
                bar = bar
                    .child(
                        div()
                            .id("empty-library")
                            .role(Role::Status)
                            .aria_label("No saved signatures")
                            .child("No saved signatures"),
                    )
                    .child(div().flex_1());
            }
        }
        bar.child(self.fill_button("Back", Command::Cancel, true, w, cx))
    }

    fn threshold_slider(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let focus = self.fill.controls.handle("Paper threshold", cx);
        let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let position = bounds.clone();
        let p = self.palette;
        let t = self.fill.threshold;
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .mx(px(12.))
            .flex_1()
            .min_w_0()
            .child(format!("Paper threshold {t}"))
            .child(
                div()
                    .id("paper-threshold")
                    .track_focus(&focus)
                    .role(Role::Slider)
                    .aria_label("Paper threshold")
                    .aria_numeric_value(f64::from(t))
                    .aria_min_numeric_value(1.)
                    .aria_max_numeric_value(255.)
                    .aria_numeric_value_step(5.)
                    .flex_1()
                    .h(px(28.))
                    .relative()
                    .cursor_pointer()
                    .when(focus.is_focused(w), |d| {
                        d.border_2().border_dashed().border_color(rgb(p.focus))
                    })
                    .child(div().absolute().top(px(12.)).h(px(4.)).w_full().bg(rgb(p.muted)))
                    .child(
                        div()
                            .absolute()
                            .top(px(6.))
                            .left(relative(f32::from(t - 1) / 254.))
                            .ml(px(-8.))
                            .size(px(16.))
                            .rounded_full()
                            .bg(rgb(p.accent)),
                    )
                    .child(
                        canvas(move |b, _, _| position.set(Some(b)), |_, (), _, _| ())
                            .absolute()
                            .inset_0(),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                            if let Some(b) = bounds.get() {
                                focus.focus(w, cx);
                                s.fill.drag = Some(Drag::Threshold(b));
                                s.threshold(
                                    (fraction(e.position.x, b.left(), b.size.width) * 254.).round() as u8 + 1,
                                    cx,
                                );
                            }
                        }),
                    ),
            )
    }
}
