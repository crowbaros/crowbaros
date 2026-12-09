use std::time::{Duration, Instant};

/// The last change to the workspaces, and the layers that drew since.
pub(crate) struct WorkspacesChanged {
    pub(crate) at: Instant,
    pub(crate) drawn: Vec<(String, Duration)>,
}
