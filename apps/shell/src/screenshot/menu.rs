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
