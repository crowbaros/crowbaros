// SPDX-License-Identifier: MIT

use super::{Overlay, Palette, Pt, Screen, Sheet, button, icon, panel};
use crate::{screenshot::picker::Mode, ui::palette_keycap};
use gpui::{prelude::*, *};

impl Overlay {
    pub(super) fn sheet_view(&self, sheet: &Sheet, size: Pt, p: Palette, cx: &mut Context<Self>) -> Div {
        let narrow = size.x < 340.;
        let compact = size.y < 260. || narrow;
        let (name, close, width) = match sheet {
            Sheet::Shortcuts(_) => ("Shortcuts", "Hide shortcuts", 360.),
            Sheet::Modes(_) => ("Capture mode", "Close modes", 252.),
        };
        let header = button("close-sheet", close, p, false)
            .w_full()
            .justify_between()
            .px(px(6.))
            .h(px(if compact { 24. } else { 30. }))
            .child(name)
            .child(icon("close", p.muted, 14.))
            .on_click(cx.listener(|s, _, _, cx| {
                s.sheet = None;
                cx.notify();
            }));
        let content = match sheet {
            Sheet::Shortcuts(scroll) => shortcuts(matches!(self.screen, Screen::Edit(_)), scroll, narrow, p),
            Sheet::Modes(highlighted) => self.modes(*highlighted, compact, p, cx),
        };
        let body = panel(p)
            .id("screenshot-sheet")
            .role(Role::Dialog)
            .aria_label(name)
            .flex_col()
            .justify_start()
            .w(px((size.x - 12.).clamp(1., width)))
            .max_h(px((size.y - 12.).max(1.)))
            .p(px(if compact { 5. } else { 9. }))
            .child(header)
            .child(content);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x080d1266))
            .on_any_mouse_down(cx.listener(|s, _, _, cx| {
                cx.stop_propagation();
                s.sheet = None;
                cx.notify();
            }))
            .child(body)
    }

    fn modes(&self, highlighted: Mode, compact: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("screenshot-modes")
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(Mode::ALL.chunks(2).map(|pair| {
                div().flex().gap(px(4.)).children(pair.iter().map(|&mode| {
                    let active = matches!(&self.screen, Screen::Pick(picker, _) if picker.mode == mode);
                    button(mode.name(), mode.name(), p, active)
                        .flex_1()
                        .min_w_0()
                        .px(px(4.))
                        .h(px(if compact { 28. } else { 32. }))
                        .border_2()
                        .border_color(if mode == highlighted {
                            rgb(p.text).into()
                        } else {
                            transparent_black()
                        })
                        .child(mode.name())
                        .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                            if !event.is_keyboard() && event.click_count() == 1 {
                                s.choose_mode(mode, cx);
                            }
                        }))
                }))
            }))
    }
}

fn shortcuts(edit: bool, scroll: &ScrollHandle, narrow: bool, p: Palette) -> Stateful<Div> {
    let rows: &[(&str, &str)] = if edit {
        &[
            ("V", "Select and move"),
            ("A · L", "Arrow and line"),
            ("F · H", "Pen and highlighter"),
            ("C · T", "Number and text"),
            ("R · E", "Rectangle and ellipse"),
            ("S · D", "Spotlight and redact"),
            ("K · I", "Crop and sample color"),
            ("X · Ctrl+X", "Cut or insert a strip"),
            ("1–8", "Choose color"),
            ("Repeat tool", "Cycle style or fill"),
            ("Shift · Alt", "Constrain or draw from center"),
            ("Alt+D", "Duplicate selected layer"),
            ("Delete", "Remove selected layer"),
            ("Ctrl+Z · Ctrl+Y", "Undo and redo"),
            ("+ · − · 0", "Zoom in, out, and fit"),
            ("Ctrl+C · Ctrl+S", "Copy or save"),
            ("Enter", "Copy and save or edit text"),
        ]
    } else {
        &[
            ("Drag", "Select a region"),
            ("Space", "Move controls to the other edge"),
            ("M", "Choose a capture mode"),
            ("Click", "Capture window or display"),
            ("E · A", "Edit before saving"),
            ("Tab", "Cycle aspect ratio"),
            ("R", "Restore region or draw one"),
            ("W", "Choose window with arrows"),
            ("D", "Select the display"),
            ("Ctrl+A", "Capture the display"),
            ("Enter", "Capture the selection"),
            ("Esc", "Cancel"),
        ]
    };
    div()
        .id("shortcut-list")
        .debug_selector(|| "Shortcut rows".to_owned())
        .w_full()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .children(rows.iter().enumerate().map(|(index, &(key, text))| {
            div()
                .id(("shortcut", index))
                .debug_selector(move || key.to_owned())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(7.))
                .px(px(5.))
                .py(px(3.))
                .text_size(px(if narrow { 12. } else { 13. }))
                .when(narrow && key.len() > 5, |el| el.flex_col().items_start().gap(px(2.)))
                .child(palette_keycap(key, p).flex_none())
                .child(div().min_w_0().child(text))
        }))
}
