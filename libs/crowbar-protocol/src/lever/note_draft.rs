// SPDX-License-Identifier: MIT
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteKind {
    #[default]
    Decision,
    Fact,
    Question,
    Reference,
}

impl NoteKind {
    pub const ALL: [Self; 4] = [Self::Decision, Self::Fact, Self::Question, Self::Reference];

    /// The kind as it is written in a request.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Decision => "decision",
            Self::Fact => "fact",
            Self::Question => "question",
            Self::Reference => "reference",
        }
    }

    /// The kind as the person reads it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Decision => "Decision",
            Self::Fact => "Fact",
            Self::Question => "Question",
            Self::Reference => "Reference",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == word)
    }
}

/// A note as the person or the Agent writes it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteDraft {
    pub kind: NoteKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}
