//! An act Lever made itself for a thread, as the thread's record takes it.

use crowbar_protocol::lever::ActState;

/// An act Lever made itself for a thread, such as an input or a wait, and
/// not one its harness reported.
pub(super) struct OwnAct<'a> {
    pub(super) call_id: &'a str,
    pub(super) kind: &'a str,
    pub(super) title: &'a str,
    pub(super) state: &'a ActState,
    pub(super) detail: Option<&'a str>,
}
