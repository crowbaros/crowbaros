// SPDX-License-Identifier: MIT
mod controls;
mod precision;

use crowbar_markup::{Point as Pt, Region};
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

use super::{
    Host, Mode, Picker, Sheet,
    input::{self, act},
};
use crate::{
    capture::Selection,
    capture_ui::{self, SheetRoom, button, fresh, menu_item, picture_edge, position, rect},
    theme::Palette,
};

const READOUT_LINE: f32 = 19.;
const TOOL_ROW: f32 = 28.;

/// How much taller the controls are than at the default text size.
pub(crate) fn taller_tools(p: Palette) -> f32 {
    2. * (f32::from(p.grow(TOOL_ROW)) - TOOL_ROW)
}

/// What the host draws with the picker.
pub(crate) struct Around {
    /// Something of the host's down the right edge. It hides with the controls.
    pub(crate) aside: Option<Aside>,
    pub(crate) status: Option<&'static str>,
    /// Whether the host covers the picker. It calls [`Picker::close_sheet`] and
    /// [`Picker::hold_loupe`] for what the picker misses meanwhile.
    pub(crate) covered: bool,
}

pub(crate) struct Aside {
    pub(crate) view: Div,
    /// The room it takes from the right edge.
    pub(crate) width: f32,
}

impl Picker {
    pub(crate) fn view<H: Host>(
        &self,
        around: Around,
        focus: &FocusHandle,
        p: Palette,
        size: Pt,
        cx: &mut Context<H>,
    ) -> Div {
        let drawn = self.sheet.is_some();
        let covered = drawn || around.covered;
        let choosing = matches!(self.sheet, Some(Sheet::Modes(_) | Sheet::Choice(..)));
        div()
            .size_full()
            .relative()
            .cursor(CursorStyle::Crosshair)
            .when(!around.covered && !choosing, |el| el.track_focus(focus))
            .on_key_down(cx.listener(input::key))
            .on_key_up(cx.listener(|host: &mut H, event: &KeyUpEvent, _, _| {
                if event.keystroke.key == "space"
                    && let Some(picker) = host.picker()
                {
                    picker.aim.space(false, &picker.frozen);
                }
            }))
            .on_modifiers_changed(cx.listener(|host: &mut H, event: &ModifiersChangedEvent, _, cx| {
                if let Some(picker) = host.picker() {
                    picker.hold_loupe(event.modifiers.alt);
                    cx.notify();
                }
            }))
            .capture_any_mouse_down(cx.listener(move |host: &mut H, event: &MouseDownEvent, _, cx| {
                if let Some(picker) = host.picker() {
                    let covered = picker.sheet.is_some();
                    if picker.fresh.refuses(event, covered != drawn, covered) {
                        cx.stop_propagation();
                    }
                }
            }))
            .on_any_mouse_down(cx.listener(|host: &mut H, event: &MouseDownEvent, w, cx| {
                if event.button == MouseButton::Left && event.click_count == 1 {
                    act(host, w, cx, |picker, w| picker.press(event.position, w));
                }
            }))
            .on_mouse_move(cx.listener(|host: &mut H, event: &MouseMoveEvent, w, cx| {
                act(host, w, cx, |picker, w| {
                    let at = input::coords(&picker.aim.target, event.position, w);
                    picker.aim.move_to(at);
                    None
                });
            }))
            .capture_any_mouse_up(cx.listener(release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(release))
            .on_scroll(cx.listener(|host: &mut H, event: &ScrollEvent, _, cx| {
                let lines = position(event.delta.pixel_delta(px(24.))).y / 24.;
                if host.ready()
                    && let Some(picker) = host.picker()
                    && !picker.has_sheet()
                    && picker.aim.loupe.scroll(lines)
                {
                    cx.notify();
                }
            }))
            .children(self.scene(around.aside, covered, p, size, cx))
            .when_some(around.status, |el, message| {
                el.child(capture_ui::status(message, size, p))
            })
            .when_some(self.sheet.as_ref(), |el, sheet| {
                el.child(self.sheet(sheet, focus, p, size, cx))
            })
    }

    fn scene<H: Host>(
        &self,
        aside: Option<Aside>,
        covered: bool,
        p: Palette,
        size: Pt,
        cx: &mut Context<H>,
    ) -> Vec<AnyElement> {
        let (aim, frozen) = (&self.aim, &self.frozen);
        let aside = aside.filter(|_| !aim.dragging());
        let selected = aim.selection();
        let (width, height) = (size.x, size.y);
        let view = aim.target.lasso_view(size);
        let (l, t, r, b) = match selected {
            Some(Selection::Display) => (0., 0., width, height),
            Some(
                Selection::Window {
                    top_left: start,
                    bottom_right: end,
                    ..
                }
                | Selection::Region { start, end },
            ) => view.bounds(Region { start, end }),
            None => (0., 0., 0., 0.),
        };
        let pixels = self.pixels();
        let corner = aim.crosshair();
        let pointer = view.screen(corner);
        let center = frozen.pixel_at(corner);
        let aiming = matches!(aim.mode, Mode::Smart | Mode::Region);
        let dimensions = pixels
            .filter(|_| aim.dragging() || matches!(selected, Some(Selection::Window { .. })))
            .map(|bounds| format!("{} × {} px", bounds.width, bounds.height));
        let label = dimensions
            .clone()
            .unwrap_or_else(|| format!("{}, {}", center.0, center.1));
        let right = width - aside.as_ref().map_or(4., |aside| aside.width);
        let tight = width < f32::from(p.grow(258.));
        let pad = if tight { 5. } else { 10. };
        let font_size = p.mono.px(if tight { 11. } else { 12. });
        let line = if tight { 18. } else { READOUT_LINE };
        let label_width = 2. * (pad + 1.) + label.chars().count() as f32 * f32::from(font_size) * 0.65;
        let label_x = if pointer.x + 16. + label_width < right {
            pointer.x + 16.
        } else {
            (pointer.x - 16. - label_width).clamp(4., (right - label_width).max(4.))
        };
        let pointer_y = pointer.y;
        let taller = f32::from(p.grow(line)) - line;
        let tools = taller_tools(p) + self.switch_row(size, p);
        let label_y = if aim.dragging() && matches!(selected, Some(Selection::Region { .. })) {
            if b + 44. + taller <= height && (pointer_y >= t.midpoint(b) || t < 44. + taller) {
                b + 8.
            } else if t >= 44. + taller {
                t - 40. - taller
            } else if pointer_y < height * 0.5 {
                (height - 36. - taller).max(4.)
            } else {
                4.
            }
        } else {
            let top = if aim.tools_at_top { 86. + tools } else { 4. };
            let bottom = (height - taller - if aim.tools_at_top { 38. } else { 120. + tools }).max(top);
            if pointer_y + 18. > bottom {
                (pointer_y - 44. - taller).clamp(top, bottom)
            } else {
                (pointer_y + 18.).max(top)
            }
        };
        let mut layers = vec![
            img(frozen.preview().clone())
                .absolute()
                .size_full()
                .object_fit(ObjectFit::Fill)
                .into_any_element(),
        ];
        layers.extend(
            [
                (0., 0., width, t),
                (0., b, width, height - b),
                (0., t, l, b - t),
                (r, t, width - r, b - t),
            ]
            .map(|(x, y, w, h)| rect(x, y, w, h).bg(rgba(0x080d127a)).into_any_element()),
        );
        if pixels.is_some() {
            layers.extend(
                picture_edge(Pt::from_xy(l, t), Pt::from_xy(r - l, b - t), p.accent, p.canvas, false)
                    .map(IntoElement::into_any_element),
            );
        }
        if covered {
            return layers;
        }
        if aiming {
            let unit = frozen.pixel_size();
            let sample = (f64::from(center.0) * unit.0, f64::from(center.1) * unit.1);
            layers.push(precision::guides(view.screen(sample)).into_any_element());
        }
        if aim.loupe.scale().is_none() && (aiming || dimensions.is_some()) {
            let name = if dimensions.is_some() {
                "Selection dimensions"
            } else {
                "Pointer coordinates"
            };
            layers.push(
                div()
                    .absolute()
                    .id("selection-dimensions")
                    .debug_selector(|| name.to_owned())
                    .role(Role::Status)
                    .aria_label(label.clone())
                    .truncate()
                    .left(px(label_x))
                    .top(px(label_y))
                    .max_w(px((right - label_x).max(1.)))
                    .px(px(pad))
                    .py(px(5.))
                    .rounded(px(6.))
                    .bg(rgb(p.canvas))
                    .text_color(rgb(p.text))
                    .border_1()
                    .border_color(rgb(p.line))
                    .font(p.mono.font())
                    .text_size(font_size)
                    .line_height(p.mono.line(line))
                    .child(label)
                    .into_any_element(),
            );
        }
        if !aim.dragging() {
            layers.push(self.tools(size, pixels, p, cx).into_any_element());
            layers.extend(aside.map(|aside| aside.view.into_any_element()));
        }
        if let Some(scale) = aim.loupe.scale() {
            layers.push(precision::loupe(frozen, pointer, size, center, dimensions, scale, p).into_any_element());
        }
        layers
    }

    fn sheet<H: Host>(&self, sheet: &Sheet, focus: &FocusHandle, p: Palette, size: Pt, cx: &mut Context<H>) -> Div {
        let room = SheetRoom::new(size, p);
        match sheet {
            Sheet::Shortcuts(shortcuts) => shortcuts.sheet((self.setup.shortcuts)(room.narrow), size, p),
            Sheet::Modes(highlighted) => capture_ui::Sheet::new(
                self.setup.mode_name,
                "Close modes",
                p.grow(252.),
                self.modes(*highlighted, focus, room.compact, p, cx),
            ),
            Sheet::Choice(index, highlighted) => {
                let name = self.setup.switches[*index].choice.map_or("", |choice| choice.name);
                capture_ui::Sheet::new(
                    name,
                    "Close",
                    p.grow(252.),
                    self.names(*index, *highlighted, name, focus, p, cx),
                )
            }
        }
        .view(size, p, close_sheet::<H>, cx)
    }

    fn names<H: Host>(
        &self,
        index: usize,
        highlighted: usize,
        title: &'static str,
        focus: &FocusHandle,
        p: Palette,
        cx: &mut Context<H>,
    ) -> Stateful<Div> {
        let offer = self.offers.get(index).and_then(Option::as_ref);
        let names = offer.into_iter().flat_map(|offer| {
            let named = offer.names.iter().cloned().enumerate();
            named.map(|(at, name)| (at, name, at == offer.chosen))
        });
        div()
            .id("capture-choice")
            .role(Role::Menu)
            .aria_label(title)
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(names.map(|(at, name, active)| {
                button(("capture-choice", at), name.clone(), p, active)
                    .role(Role::MenuItemRadio)
                    .aria_toggled(active.into())
                    .w_full()
                    .px(px(8.))
                    .h(p.grow(32.))
                    .map(|row| menu_item(row, (at == highlighted).then_some(focus), active, p))
                    .justify_between()
                    .gap(px(6.))
                    .child(div().min_w_0().truncate().child(name))
                    .when(active, |row| {
                        row.child(p.icon(Icon::Check, p.on_accent, 13.).flex_none())
                    })
                    .on_click(cx.listener(move |host: &mut H, event, _, cx| {
                        if fresh(event)
                            && let Some(picker) = host.picker()
                        {
                            picker.choose(index, at);
                            cx.notify();
                        }
                    }))
            }))
    }

    fn modes<H: Host>(
        &self,
        highlighted: Mode,
        focus: &FocusHandle,
        compact: bool,
        p: Palette,
        cx: &mut Context<H>,
    ) -> Stateful<Div> {
        div()
            .id("capture-modes")
            .role(Role::Menu)
            .aria_label(self.setup.mode_name)
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(input::mode_rows(self.setup.modes).into_iter().map(|row| {
                div().flex().gap(px(4.)).children(row.into_iter().map(|mode| {
                    let active = self.aim.mode == mode;
                    button(mode.name(), mode.name(), p, active)
                        .role(Role::MenuItemRadio)
                        .aria_toggled(active.into())
                        .flex_1()
                        .min_w_0()
                        .px(px(4.))
                        .h(p.grow(if compact { 28. } else { 32. }))
                        .map(|tile| menu_item(tile, (mode == highlighted).then_some(focus), active, p))
                        .when(active, |d| {
                            d.gap_1().child(p.icon(Icon::Check, p.on_accent, 13.).flex_none())
                        })
                        .child(mode.name())
                        .on_click(cx.listener(move |host: &mut H, event, _, cx| {
                            if fresh(event)
                                && let Some(picker) = host.picker()
                            {
                                picker.choose_mode(mode);
                                cx.notify();
                            }
                        }))
                }))
            }))
    }
}

fn release<H: Host>(host: &mut H, event: &MouseUpEvent, w: &mut Window, cx: &mut Context<H>) {
    if event.button == MouseButton::Left {
        act(host, w, cx, |picker, w| picker.release(event.position, w));
    }
}

fn close_sheet<H: Host>(host: &mut H, _: &mut Window, cx: &mut Context<H>) {
    if let Some(picker) = host.picker() {
        picker.close_sheet();
        cx.notify();
    }
}
