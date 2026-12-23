// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{ForkPoint, NoteDraft, NoteKind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NoteAction {
    Open(String),
    KeepText { text: String, source: Option<String> },
    KeepMessage { thread: String, point: ForkPoint },
    Write,
    Edit(String),
    Typed(NoteDraft),
    Save,
    Cancel,
    Search(String),
    Filter(Option<NoteKind>),
    Select(String),
    Step { up: bool },
    Forget(String),
    MissingFile(String),
    Undo,
}

impl NoteAction {
    pub(crate) fn opens(&self) -> bool {
        matches!(self, Self::Open(_) | Self::KeepText { .. } | Self::KeepMessage { .. })
    }
}
