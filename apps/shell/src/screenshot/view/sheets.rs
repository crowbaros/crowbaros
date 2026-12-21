// SPDX-License-Identifier: MIT

use super::{Overlay, Palette, Pt, Screen, Sheet, button, menu_item, panel};
use crate::{
    screenshot::{
        SHORTCUT_HEIGHT,
        editor::EditorLayout,
        menu::{Choice, EditMenu},
        picker::Mode,
    },
    ui::palette_keycap,
};
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

impl Overlay {
    pub(super) fn sheet_view(&self, sheet: &Sheet, size: Pt, p: Palette, cx: &mut Context<Self>) -> Div {
        let narrow = size.x < f32::from(p.grow(340.));
        let compact = size.y < f32::from(p.grow(260.)) || narrow;
        let (name, close, width) = match sheet {
            Sheet::Shortcuts(_) => ("Shortcuts", "Hide shortcuts", p.grow(360.)),
            Sheet::Modes(_) => ("Capture mode", "Close modes", p.grow(252.)),
            Sheet::Recents(_) => ("Recent screenshots", "Close recents", px(516.)),
            Sheet::Edit { menu, .. } => {
                let (name, close, width) = menu.heading();
                (name, close, p.grow(width))
            }
        };
        let padding = if compact { 5. } else { 9. };
        let button_size = if compact { 24. } else { 30. };
        let heading = f32::from(p.grow(button_size));
        let row = f32::from(p.grow(SHORTCUT_HEIGHT));
        let margin = if compact { 12. } else { (size.y * 0.2).min(184.) };
        let available = size.y - margin - 2. * (padding + 1.) - heading - 4.;
        let count = (available / row).floor().max(1.) as usize;
        let (content, scrollable) = match sheet {
            Sheet::Shortcuts(scroll) => {
                let rows = shortcut_rows(&self.screen, size, narrow, p);
                (shortcuts(rows, scroll, count, narrow, p), count < rows.len())
            }
            Sheet::Modes(highlighted) => (self.modes(*highlighted, compact, p, cx), false),
            Sheet::Recents(index) => (self.thumbnails(Some(*index), available.clamp(24., 68.), p, cx), false),
            Sheet::Edit { menu, cursor, .. } => (self.menu_choices(*menu, *cursor, size, p, cx), false),
        };
        let tool = match sheet {
            Sheet::Edit {
                menu: EditMenu::Tools,
                cursor,
                hover,
            } if !super::menus::show_names(size, p) => hover.or(match cursor {
                Some(Choice::Tool(tool)) => Some(*tool),
                _ => None,
            }),
            _ => None,
        };
        let header = div()
            .w_full()
            .h(px(heading))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .pl(px(5.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if tool.is_some() { "Tools" } else { name }),
            )
            .when_some(tool, |el, tool| {
                let (name, key) = tool.details();
                let help = format!("{name} · {}", key.to_uppercase());
                el.child(
                    div()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .debug_selector(|| help.clone())
                        .child(help),
                )
            })
            .when(scrollable, |el| {
                el.child(
                    div()
                        .text_size(p.interface.px(11.5))
                        .text_color(rgb(p.muted))
                        .child("↑↓ Scroll"),
                )
            })
            .child(
                button("close-sheet", close, p, false)
                    .size(px(button_size))
                    .px_0()
                    .aria_keyshortcuts("Escape")
                    .child(p.icon(Icon::Close, p.muted, 14.))
                    .on_click(cx.listener(|s, event, w, cx| {
                        if super::controls::fresh(event) {
                            s.close_sheet(w, cx);
                        }
                    })),
            );
        let body = panel(p)
            .id("screenshot-sheet")
            .role(Role::Dialog)
            .aria_label(name)
            .flex_col()
            .justify_start()
            .w(px((size.x - 12.).clamp(1., width.into())))
            .max_h(px((size.y - 12.).max(1.)))
            .p(px(padding))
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
            .on_any_mouse_down(cx.listener(|s, _, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
                s.close_sheet(w, cx);
            }))
            .child(body)
    }

    fn modes(&self, highlighted: Mode, compact: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("screenshot-modes")
            .role(Role::Menu)
            .aria_label("Capture mode")
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(Mode::ALL.chunks(2).map(|pair| {
                div().flex().gap(px(4.)).children(pair.iter().map(|&mode| {
                    let active = matches!(&self.screen, Screen::Pick(picker, _) if picker.mode == mode);
                    button(mode.name(), mode.name(), p, active)
                        .role(Role::MenuItemRadio)
                        .aria_toggled(active.into())
                        .flex_1()
                        .min_w_0()
                        .px(px(4.))
                        .h(p.grow(if compact { 28. } else { 32. }))
                        .map(|tile| menu_item(tile, (mode == highlighted).then_some(&self.focus), active, p))
                        .when(active, |d| {
                            d.gap_1().child(p.icon(Icon::Check, p.on_accent, 13.).flex_none())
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

type Shortcut = (&'static str, &'static str);

fn shortcut_rows(screen: &Screen, size: Pt, narrow: bool, p: Palette) -> &'static [Shortcut] {
    if matches!(screen, Screen::Edit(_)) {
        const EDITOR: &[Shortcut] = &[
            ("Top bar", "Drawing tools"),
            ("Below tools", "Variants, ink and size"),
            ("M · P", "Tools and style"),
            ("O", "Finish"),
            ("V", "Select and move"),
            ("A · L", "Arrow and line"),
            ("F · H", "Pen and highlight"),
            ("C · T", "Number and text"),
            ("R · E", "Rectangle and ellipse"),
            ("S · D", "Spotlight and redact"),
            ("Redact", "Solid, Mosaic, Blur"),
            ("K · I", "Crop and sample"),
            ("X", "Cut a strip"),
            ("Ctrl+X", "Insert a strip"),
            ("1–8", "Choose color"),
            ("Repeat tool", "Cycle tool style"),
            ("Tab · Shift+Tab", "Cycle variants"),
            ("Shift", "Constrain shape"),
            ("Alt", "Draw from center"),
            ("Alt+D", "Duplicate mark"),
            ("Delete", "Remove mark"),
            ("Ctrl+Z · Ctrl+Y", "Undo and redo"),
            ("+ · − · 0", "Zoom and fit"),
            ("Ctrl+P", "Pin or update pin"),
            ("Ctrl+C", "Copy"),
            ("Ctrl+S", "Save"),
            ("Ctrl+Shift+A", "Ask Agent"),
            ("Enter", "Finish or edit text"),
            ("Esc in a pin", "Apply edits"),
        ];
        if EditorLayout::new(size, p.text_size()).inline {
            EDITOR
        } else {
            &EDITOR[2..]
        }
    } else if narrow {
        &[
            ("Drag", "Select a region"),
            ("Space", "Move controls"),
            ("M", "Capture mode"),
            ("Click", "Window or display"),
            ("Space + drag", "Slide region"),
            ("Alt · Z", "Hold or toggle loupe"),
            ("Wheel", "Loupe 4×–16×"),
            ("Arrows", "Aim by 1 px"),
            ("Shift + arrows", "Aim by 10 px"),
            ("C", "Copy hex color"),
            ("H", "Recent screenshots"),
            ("Shift+Print", "Edit last"),
            ("Super+Shift+E", "Edit last"),
            ("E · A", "Edit first"),
            ("Tab", "Change ratio"),
            ("R", "Recall region"),
            ("W", "Choose window"),
            ("D", "Select display"),
            ("Ctrl+A", "Capture display"),
            ("Enter twice", "Set corners"),
            ("Enter", "Capture selection"),
            ("Ctrl+Shift+A", "Ask Agent"),
            ("Esc", "Cancel"),
        ]
    } else {
        &[
            ("Drag", "Select a region"),
            ("Space", "Move controls to the other edge"),
            ("M", "Choose a capture mode"),
            ("Click", "Capture window or display"),
            ("Space + drag", "Slide the whole region"),
            ("Hold Alt · Z", "Show or toggle the loupe"),
            ("Wheel", "Zoom 4×–16× or hide below 4×"),
            ("Arrows", "Nudge 1 pixel and show loupe"),
            ("Shift + arrows", "Nudge 10 pixels"),
            ("C", "Copy hex color and close"),
            ("H", "Edit a recent screenshot"),
            ("Shift+Print", "Edit the last screenshot"),
            ("Super+Shift+E", "Edit the last screenshot"),
            ("E · A", "Edit before saving"),
            ("Tab", "Cycle aspect ratio"),
            ("R", "Restore region or draw one"),
            ("W", "Choose window with arrows"),
            ("D", "Select the display"),
            ("Ctrl+A", "Capture the display"),
            ("Enter twice", "Set both corners in Region"),
            ("Enter", "Capture the selection"),
            ("Ctrl+Shift+A", "Ask Agent"),
            ("Esc", "Cancel"),
        ]
    }
}

fn shortcuts(
    rows: &'static [Shortcut],
    scroll: &ScrollHandle,
    count: usize,
    narrow: bool,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id("shortcut-list")
        .debug_selector(|| "Shortcut rows".to_owned())
        .w_full()
        .h(p.grow(SHORTCUT_HEIGHT) * count.min(rows.len()) as f32)
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .children(rows.iter().enumerate().map(|(index, &(key, text))| {
            div()
                .id(("shortcut", index))
                .debug_selector(move || key.to_owned())
                .role(Role::ListItem)
                .aria_label(format!("{key}, {text}"))
                .h(p.grow(SHORTCUT_HEIGHT))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(7.))
                .px(px(5.))
                .py(px(3.))
                .text_size(p.interface.px(if narrow { 12. } else { 13. }))
                .child(palette_keycap(key, p).flex_none())
                .child(div().min_w_0().truncate().child(text))
        }))
}
