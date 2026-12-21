// SPDX-License-Identifier: MIT
use crowbar_markup::Point as Pt;
use gpui::{prelude::*, *};

use super::super::{
    Overlay, Sheet,
    editor::EditorLayout,
    menu::{Choice, EditMenu},
};
use crate::{
    capture_ui::{self, SheetRoom, Shortcut},
    theme::Palette,
};

impl Overlay {
    pub(super) fn sheet_view(&self, sheet: &Sheet, size: Pt, p: Palette, cx: &mut Context<Self>) -> Div {
        match sheet {
            Sheet::Shortcuts(shortcuts) => shortcuts.sheet(editor_keys(size, p), size, p),
            Sheet::Recents(index) => {
                let height = SheetRoom::new(size, p).available.clamp(24., 68.);
                let captures = self.thumbnails(Some(*index), height, p, cx);
                capture_ui::Sheet::new("Recent screenshots", "Close recents", px(516.), captures)
            }
            Sheet::Edit { menu, cursor, hover } => {
                let (name, close, width) = menu.heading();
                let choices = self.menu_choices(*menu, *cursor, size, p, cx);
                let mut sheet = capture_ui::Sheet::new(name, close, p.grow(width), choices);
                if *menu == EditMenu::Tools
                    && !super::menus::show_names(size, p)
                    && let Some(tool) = hover.or(match cursor {
                        Some(Choice::Tool(tool)) => Some(*tool),
                        _ => None,
                    })
                {
                    let (name, key) = tool.details();
                    sheet.title = "Tools";
                    sheet.help = Some(format!("{name} · {}", key.to_uppercase()));
                }
                sheet
            }
        }
        .view(size, p, Self::close_sheet, cx)
    }
}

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

fn editor_keys(size: Pt, p: Palette) -> &'static [Shortcut] {
    if EditorLayout::new(size, p.text_size()).inline {
        EDITOR
    } else {
        &EDITOR[2..]
    }
}
