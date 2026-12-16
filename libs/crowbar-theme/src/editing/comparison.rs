// SPDX-License-Identifier: MIT

use super::Role;
use crate::{
    ThemeColors,
    review::{Frame, SCENES, Sample, Scene, Status, Syntax},
};

/// A changed authored color and the first scene that demonstrates its use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Difference {
    pub role: Role,
    pub a: u32,
    pub b: u32,
    pub scene: usize,
}

/// Compare resolved links before applying display adjustments.
pub fn differences(a: &ThemeColors, b: &ThemeColors) -> impl Iterator<Item = Difference> {
    Role::ALL.iter().filter_map(move |&role| {
        let (a, b) = (role.rgb(a), role.rgb(b));
        if a == b {
            return None;
        }
        let scene = SCENES
            .iter()
            .position(|s| s.marks_title(role) || s.rows.iter().any(|row| row.marks(role)))?;
        Some(Difference { role, a, b, scene })
    })
}

impl Scene {
    /// Use the scene title to identify a change to the surrounding background.
    pub fn marks_title(&self, role: Role) -> bool {
        match self.frame {
            Frame::Shell => role == Role::Elevated,
            Frame::Active | Frame::Inactive => role == Role::Canvas,
        }
    }
}

impl Syntax {
    /// Whether to underline this token as an example of the given role.
    pub fn marks(self, text: &str, role: Role) -> bool {
        let ink = match self {
            Self::Plain => Role::Text,
            Self::Keyword => Role::Keyword,
            Self::Comment => Role::Comment,
            Self::Literal => Role::String,
            Self::Number => Role::Number,
            Self::Punctuation => Role::Punctuation,
        };
        role == ink && !text.trim().is_empty()
    }
}

impl Sample {
    /// A representative control for this color, independent of the sample text or RGB value.
    pub fn marks(self, role: Role) -> bool {
        match self {
            Self::Text(_) | Self::Terminal(_) => role == Role::Text,
            Self::Muted(_) | Self::Disabled(_) => role == Role::Muted,
            Self::Button(_) | Self::TerminalSelection(_) => role == Role::Line,
            Self::Primary(_) => matches!(role, Role::Accent | Role::OnAccent | Role::Hover | Role::Pressed),
            Self::Selected(_) => role == Role::Selection,
            Self::Focused(_) => role == Role::Focus,
            Self::Status(status, _) => matches!(
                (status, role),
                (Status::Danger, Role::Danger) | (Status::Warning, Role::Warning) | (Status::Success, Role::Success)
            ),
            Self::Code(tokens) | Self::ActiveCode(tokens) => {
                matches!(self, Self::ActiveCode(_)) && role == Role::Surface
                    || tokens.iter().any(|(syntax, text)| syntax.marks(text, role))
            }
            Self::Ansi => role.ansi_index().is_some(),
            Self::Meter(..) => matches!(role, Role::Line | Role::Focus),
            Self::Hover(_) | Self::LightPage(_) | Self::DarkPage(_) => false,
        }
    }
}
