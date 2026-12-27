/// How a turn ended, as the client's exit status says it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Ended {
    Done,
    /// The Agent gave no answer, the turn was interrupted, or no harness is available.
    Failed,
    ProjectChanged,
    /// The person stopped it.
    Stopped,
    /// This thread was still working on the turn before it.
    Refused,
}
