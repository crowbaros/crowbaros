use std::time::{Duration, Instant};

use crate::{
    event_loop::TimerId,
    model::{
        ids::{ClientId, SurfaceId},
        launches::Launches,
        window_placement::WindowPlacementConfig,
    },
};

/// How long after the person's last key they still count as typing.
pub(crate) const TYPING_QUIET: Duration = Duration::from_secs(5);

/// How long after a thread says it is starting an app a window of the
/// person's apps that maps while they type does not take their keyboard.
pub(crate) const STARTING_APP_HOLD: Duration = Duration::from_secs(20);

/// How long Fulcrum watches a window it asked to close before it answers
/// that the window is still open.
pub(crate) const CLOSE_WAIT: Duration = Duration::from_millis(1500);

/// A close whose answer waits on what becomes of the window.
#[derive(Debug)]
pub(crate) struct PendingClose {
    pub(crate) reply: Option<(ClientId, u32)>,
    pub(crate) window: SurfaceId,
    pub(crate) timer: TimerId,
}

/// What Fulcrum keeps for the actions on windows and workspaces.
pub(crate) struct WindowActionsState {
    /// The control group of Lever's threads, as `/proc/<pid>/cgroup` names
    /// it (on Base, `/crowbar-lever/threads`). A caller on the person's
    /// actions socket whose control group is under it is that thread, and one
    /// elsewhere in Lever's control group is held to a thread's rules.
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
    /// How long a close waits on its window before it answers still open.
    close_wait: Duration,
    /// Closes not yet answered, by their number.
    closes: Vec<(u64, PendingClose)>,
    next_close: u64,
    placement: WindowPlacementConfig,
    launches: Launches,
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
            close_wait: CLOSE_WAIT,
            closes: Vec::new(),
            next_close: 0,
            placement: WindowPlacementConfig::default(),
            launches: Launches::default(),
        }
    }
}

impl WindowActionsState {
    pub(crate) fn placement(&self) -> &WindowPlacementConfig {
        &self.placement
    }

    pub(crate) fn placement_mut(&mut self) -> &mut WindowPlacementConfig {
        &mut self.placement
    }

    pub(crate) fn launches(&self) -> &Launches {
        &self.launches
    }

    pub(crate) fn launches_mut(&mut self) -> &mut Launches {
        &mut self.launches
    }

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

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_close_wait(&mut self, wait: Duration) {
        self.close_wait = wait;
    }

    /// How long a close waits on its window.
    pub(crate) fn close_wait(&self) -> Duration {
        self.close_wait
    }

    /// The number the next close will have.
    pub(crate) fn next_close(&mut self) -> u64 {
        self.next_close += 1;
        self.next_close
    }

    /// Keeps a close until its window answers it.
    pub(crate) fn wait_on_close(&mut self, number: u64, close: PendingClose) {
        self.closes.push((number, close));
    }

    /// Takes the close with this number.
    pub(crate) fn take_close(&mut self, number: u64) -> Option<PendingClose> {
        let at = self.closes.iter().position(|(n, _)| *n == number)?;
        Some(self.closes.remove(at).1)
    }

    /// Takes every close waiting on `window`.
    pub(crate) fn take_closes_of(&mut self, window: SurfaceId) -> Vec<PendingClose> {
        self.take_closes_where(|close| close.window == window)
    }

    /// Takes the closes whose answer was to come on `client`'s `object`.
    pub(crate) fn take_closes_answered_on(&mut self, client: ClientId, object: u32) -> Vec<PendingClose> {
        self.take_closes_where(|close| close.reply == Some((client, object)))
    }

    fn take_closes_where(&mut self, taken: impl Fn(&PendingClose) -> bool) -> Vec<PendingClose> {
        let (taken, kept) = std::mem::take(&mut self.closes)
            .into_iter()
            .partition(|(_, close)| taken(close));
        self.closes = kept;
        taken.into_iter().map(|(_, close)| close).collect()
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
