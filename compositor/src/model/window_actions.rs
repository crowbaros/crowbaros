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
    thread_cgroups: Option<String>,
    /// Keys from the person's own keyboard that went to a window or a shell
    /// layer and are still down.
    typing_keys: Vec<u32>,
    /// When the last of those keys went down or up.
    last_typed: Option<Instant>,
    /// How long the person counts as typing after their last key.
    typing_quiet: Duration,
    /// Until when a window of the person's apps that maps while they type
    /// does not take their keyboard, after a thread said it was starting an
    /// app.
    starting_app_until: Option<Instant>,
    /// How long a thread's `starting_app` holds.
    starting_app_hold: Duration,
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

impl WindowActionsState {
    /// Says where Lever's threads' control groups are.
    pub(crate) fn set_thread_cgroups(&mut self, path: Option<String>) {
        self.thread_cgroups = path;
    }

    /// Where Lever's threads' control groups are.
    pub(crate) fn thread_cgroups(&self) -> Option<String> {
        self.thread_cgroups.clone()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_typing_quiet(&mut self, quiet: Duration) {
        self.typing_quiet = quiet;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_starting_app_hold(&mut self, hold: Duration) {
        self.starting_app_hold = hold;
    }

    /// Whether the person is typing now.
    pub(crate) fn person_is_typing(&self) -> bool {
        !self.typing_keys.is_empty() || self.last_typed.is_some_and(|at| at.elapsed() < self.typing_quiet)
    }

    /// The person's own key went down.
    pub(crate) fn note_typed(&mut self, key: u32) {
        if !self.typing_keys.contains(&key) {
            self.typing_keys.push(key);
        }
        self.last_typed = Some(Instant::now());
    }

    /// The person's own key went up. Only a key that counted going down
    /// counts going up.
    pub(crate) fn note_key_up(&mut self, key: u32) {
        if let Some(at) = self.typing_keys.iter().position(|held| *held == key) {
            self.typing_keys.remove(at);
            self.last_typed = Some(Instant::now());
        }
    }

    /// A thread said it is starting an app: the hold starts now.
    pub(crate) fn app_is_starting(&mut self) {
        self.starting_app_until = Some(Instant::now() + self.starting_app_hold);
    }

    /// Whether a thread said a little while ago that it was starting an
    /// app.
    pub(crate) fn an_app_is_starting(&self) -> bool {
        self.starting_app_until.is_some_and(|until| Instant::now() < until)
    }
}
