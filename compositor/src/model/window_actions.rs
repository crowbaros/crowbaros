use std::time::{Duration, Instant};

/// How long after the person's last key they still count as typing.
pub(crate) const TYPING_QUIET: Duration = Duration::from_secs(5);

/// How long after a thread says it is starting an app a window of the
/// person's apps that maps while they type does not take their keyboard.
pub(crate) const STARTING_APP_HOLD: Duration = Duration::from_secs(20);

/// What Fulcrum keeps for the actions on windows and workspaces.
pub(crate) struct WindowActionsState {
    /// The control group of Lever's threads, as `/proc/<pid>/cgroup` names
    /// it (on Base, `/crowbar-lever/threads`). A caller on the person's
    /// actions socket whose control group is under it is that thread.
    pub(crate) thread_cgroups: Option<String>,
    /// Keys from the person's own keyboard that went to a window or a shell
    /// layer and are still down.
    pub(crate) typing_keys: Vec<u32>,
    /// When the last of those keys went down or up.
    pub(crate) last_typed: Option<Instant>,
    /// How long the person counts as typing after their last key.
    pub(crate) typing_quiet: Duration,
    /// Until when a window of the person's apps that maps while they type
    /// does not take their keyboard, after a thread said it was starting an
    /// app.
    pub(crate) starting_app_until: Option<Instant>,
    /// How long a thread's `starting_app` holds.
    pub(crate) starting_app_hold: Duration,
}

impl Default for WindowActionsState {
    fn default() -> Self {
        Self {
            thread_cgroups: None,
            typing_keys: Vec::new(),
            last_typed: None,
            typing_quiet: TYPING_QUIET,
            starting_app_until: None,
            starting_app_hold: STARTING_APP_HOLD,
        }
    }
}
