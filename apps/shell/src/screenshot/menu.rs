// SPDX-License-Identifier: MIT

use super::{
    Output, Overlay, Screen, Sheet,
    editor::{COLORS, Editor, TOOLS, Tool},
    input::Action,
};
use gpui::{prelude::*, *};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditMenu {
    Tools,
    Style,
    Finish,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Tool(Tool),
    Fit,
    Help,
    Color(u32),
    Size(bool),
    Export(Output),
    Discard,
}

impl EditMenu {
    pub(super) fn rows(self, editor: &Editor) -> Vec<Vec<Choice>> {
        match self {
            Self::Tools => {
                let mut rows: Vec<_> = TOOLS
                    .chunks(7)
                    .map(|tools| tools.iter().map(|&(tool, _, _)| Choice::Tool(tool)).collect())
                    .collect();
                rows.push(vec![Choice::Fit, Choice::Help]);
                rows
            }
            Self::Style => vec![
                COLORS[..4].iter().copied().map(Choice::Color).collect(),
                COLORS[4..]
                    .iter()
                    .copied()
                    .chain(editor.custom_color())
                    .map(Choice::Color)
                    .collect(),
                vec![Choice::Size(false), Choice::Size(true)],
            ],
            Self::Finish => vec![
                vec![Choice::Export(Output::Copy), Choice::Export(Output::Save)],
                vec![Choice::Discard, Choice::Export(Output::Both)],
            ],
        }
    }

    fn start(self, editor: &Editor) -> Option<Choice> {
        match self {
            Self::Tools => Some(Choice::Tool(editor.tool)),
            Self::Style => Some(Choice::Color(editor.current_color())),
            Self::Finish => None,
        }
    }
}

fn navigate(rows: &[Vec<Choice>], cursor: Option<Choice>, key: &str, reverse: bool) -> Option<Choice> {
    let prev = matches!(key, "left" | "up" | "end") || (key == "tab" && reverse);
    let first = *rows.first()?.first()?;
    let last = *rows.last()?.last()?;
    match key {
        "home" => return Some(first),
        "end" => return Some(last),
        "up" | "down" | "left" | "right" | "tab" => {}
        _ => return None,
    }
    let Some((row, col)) = rows
        .iter()
        .enumerate()
        .find_map(|(i, r)| r.iter().position(|&c| Some(c) == cursor).map(|j| (i, j)))
    else {
        return Some(if prev { last } else { first });
    };
    if matches!(key, "up" | "down") {
        let next = if prev {
            (row + rows.len() - 1) % rows.len()
        } else {
            (row + 1) % rows.len()
        };
        let targets = &rows[next];
        let x = (2 * col + 1) * targets.len() / (2 * rows[row].len());
        return targets.get(x).copied();
    }
    if prev {
        if col > 0 {
            Some(rows[row][col - 1])
        } else {
            rows[(row + rows.len() - 1) % rows.len()].last().copied()
        }
    } else {
        rows[row]
            .get(col + 1)
            .copied()
            .or_else(|| rows[(row + 1) % rows.len()].first().copied())
    }
}

impl Overlay {
    pub(super) fn close_sheet(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.sheet = None;
        if let Screen::Edit(editor) = &self.screen
            && let Some(label) = &editor.label
        {
            w.focus(&label.input.focus_handle(cx), cx);
        }
        cx.notify();
    }

    pub(super) fn edit_menu(&mut self, menu: EditMenu, w: &mut Window, cx: &mut Context<Self>) {
        let Screen::Edit(editor) = &self.screen else { return };
        if self.busy
            || self.sheet.is_some()
            || editor.dragging()
            || editor
                .label
                .as_ref()
                .is_some_and(|label| menu != EditMenu::Style || label.input.read(cx).is_composing())
        {
            return;
        }
        self.sheet = Some(Sheet::Edit(menu, menu.start(editor)));
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn edit_menu_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(Sheet::Edit(menu, cursor)), Screen::Edit(editor)) = (&mut self.sheet, &self.screen) else {
            return;
        };
        if crowbar_ui::is_activate_key(event) {
            if let Some(choice) = *cursor {
                self.use_choice(choice, w, cx);
            }
            return;
        }
        if let Some(next) = navigate(
            &menu.rows(editor),
            *cursor,
            &event.keystroke.key,
            event.keystroke.modifiers.shift,
        ) {
            *cursor = Some(next);
            cx.notify();
        }
    }

    pub(super) fn use_choice(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(Sheet::Edit(menu, cursor)), Screen::Edit(editor)) = (&mut self.sheet, &self.screen) else {
            return;
        };
        if self.busy || !menu.rows(editor).iter().any(|row| row.contains(&choice)) {
            return;
        }
        if *menu == EditMenu::Style {
            *cursor = Some(choice);
        } else {
            self.sheet = None;
        }
        match choice {
            Choice::Tool(tool) => self.action(Action::Choose(tool), w, cx),
            Choice::Fit => self.action(Action::Fit, w, cx),
            Choice::Help => self.shortcuts(cx),
            Choice::Color(color) => self.action(Action::Color(color), w, cx),
            Choice::Size(up) => self.action(Action::Size(up), w, cx),
            Choice::Export(output) => self.action(Action::Export(output), w, cx),
            Choice::Discard => self.discard(w, cx),
        }
    }
}
