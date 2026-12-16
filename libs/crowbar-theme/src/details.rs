// SPDX-License-Identifier: MIT

use crate::personalization::present;
use crate::{ThemeColors, color::Rgb, contrast_ratio, mix};
use serde::{Deserialize, Serialize};

/// Optional author colors. An absent detail follows the current palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Details {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub hover: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub pressed: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub selection: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub keyword: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub comment: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub string: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub number: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub punctuation: Option<Rgb>,
}

impl Details {
    pub const LINKED: Self = Self {
        hover: None,
        pressed: None,
        selection: None,
        keyword: None,
        comment: None,
        string: None,
        number: None,
        punctuation: None,
    };

    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::LINKED
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    Plain,
    Comment,
    Keyword,
    Literal,
    Number,
    Punctuation,
}

impl Syntax {
    pub fn ink(self, c: &ThemeColors) -> (&'static str, u32) {
        match self {
            Self::Plain => ("Code", c.text),
            Self::Comment => ("Comment", c.details.comment.map_or(c.muted, Rgb::rgb)),
            Self::Keyword => ("Keyword", c.details.keyword.map_or(c.focus, Rgb::rgb)),
            Self::Literal => ("String", c.details.string.map_or(c.success, Rgb::rgb)),
            Self::Number => ("Number", c.details.number.map_or(c.warning, Rgb::rgb)),
            Self::Punctuation => ("Punctuation", c.details.punctuation.map_or(c.muted, Rgb::rgb)),
        }
    }
}

/// Interaction fills and Editor inks after resolving the linked roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inks {
    pub hover: u32,
    pub pressed: u32,
    pub selection: u32,
    pub keyword: u32,
    pub comment: u32,
    pub string: u32,
    pub number: u32,
    pub punctuation: u32,
}

impl ThemeColors {
    pub fn inks(&self) -> Inks {
        let d = self.details;
        let fill = |amount| {
            let target = if contrast_ratio(self.on_accent, 0) > contrast_ratio(self.on_accent, 0xffffff) {
                0
            } else {
                0xffffff
            };
            let color = mix(self.accent, target, amount);
            if self.readable_fill(color) { color } else { self.accent }
        };
        Inks {
            hover: d.hover.map_or_else(|| fill(0.12), Rgb::rgb),
            pressed: d.pressed.map_or_else(|| fill(0.26), Rgb::rgb),
            selection: self.selection_tint(),
            keyword: Syntax::Keyword.ink(self).1,
            comment: Syntax::Comment.ink(self).1,
            string: Syntax::Literal.ink(self).1,
            number: Syntax::Number.ink(self).1,
            punctuation: Syntax::Punctuation.ink(self).1,
        }
    }

    pub fn selection_tint(&self) -> u32 {
        self.details.selection.map_or(self.focus, Rgb::rgb)
    }

    pub(crate) fn readable_fill(&self, color: u32) -> bool {
        contrast_ratio(self.on_accent, color) >= 4.5
            && [self.canvas, self.surface, self.surface_elevated]
                .iter()
                .all(|&bg| contrast_ratio(color, bg) >= 3.)
    }
}
