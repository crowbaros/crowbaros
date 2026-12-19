//! An act Lever made itself for a thread, as the thread's record takes it.

use crate::attachments::GeneratedImage;
use crowbar_protocol::lever::{ActState, GeneratedImageSource};

/// An act Lever made itself for a thread, such as an input or a wait, and
/// not one its harness reported.
pub(super) struct OwnAct<'a> {
    pub(super) call_id: &'a str,
    pub(super) kind: &'a str,
    pub(super) title: &'a str,
    pub(super) state: &'a ActState,
    pub(super) detail: Option<&'a str>,
}

#[derive(Clone)]
pub(super) struct ImageAct {
    pub(super) thread: String,
    pub(super) turn: u64,
    pub(super) subagent: Option<String>,
    pub(super) provider: String,
    pub(super) source: GeneratedImageSource,
    pub(super) model: String,
}

pub(super) struct ImageRecord {
    pub(super) act: ImageAct,
    pub(super) status: &'static str,
    pub(super) output: Option<GeneratedImage>,
}
