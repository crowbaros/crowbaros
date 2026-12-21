// SPDX-License-Identifier: MIT

use super::{
    Output,
    editor::{COLORS, Editor, TOOLS, Tool, color_for_key},
};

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
    pub(super) fn for_key(key: &str) -> Option<Self> {
        match key {
            "m" => Some(Self::Tools),
            "p" => Some(Self::Style),
            "o" => Some(Self::Finish),
            _ => None,
        }
    }

    pub(super) fn rows(self, editor: &Editor) -> Vec<Vec<Choice>> {
        match self {
            Self::Tools => {
                let mut rows: Vec<_> = TOOLS
                    .chunks(7)
                    .map(|tools| tools.iter().copied().map(Choice::Tool).collect())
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
                vec![Choice::Export(Output::Ask), Choice::Export(Output::Pin)],
                vec![Choice::Discard, Choice::Export(Output::Both)],
            ],
        }
    }

    pub(super) fn shortcut(self, key: &str) -> Option<Choice> {
        match self {
            Self::Tools if key == "0" => Some(Choice::Fit),
            Self::Tools => Tool::for_key(key).map(Choice::Tool),
            Self::Style => match key {
                "+" | "=" => Some(Choice::Size(true)),
                "-" => Some(Choice::Size(false)),
                _ => color_for_key(key).map(Choice::Color),
            },
            Self::Finish => None,
        }
    }

    pub(super) fn start(self, editor: &Editor) -> Option<Choice> {
        match self {
            Self::Tools => Some(Choice::Tool(editor.tool)),
            Self::Style => Some(Choice::Color(editor.current_color())),
            Self::Finish => None,
        }
    }
}

pub(super) fn navigate(rows: &[Vec<Choice>], cursor: Option<Choice>, key: &str, reverse: bool) -> Option<Choice> {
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
