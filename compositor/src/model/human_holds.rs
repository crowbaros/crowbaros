use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use crate::model::ids::ClientId;

/// How long Agent input stays held in a window (and its app process) after the
/// person's last key or pointer button there (ADR 0046).
pub const HUMAN_HOLD_DURATION: Duration = Duration::from_secs(2);

/// Identifies an app process for the "person wins" human-input hold (ADR 0046).
/// External processes group by kernel PID so multiple Wayland connections from
/// one process share a hold; in-process test clients group by `ClientId`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ProcessKey {
    Pid(u32),
    Client(ClientId),
}

/// A key or pointer button the person pressed, by its evdev code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum HumanInput {
    Key(u32),
    Button(u32),
}

/// The app processes the person has stepped in to, where Agent input is
/// held until the quiet period after their last key or button there.
pub(crate) struct HumanHolds {
    /// Per-process quiet deadlines while the person stepped in with a key or click.
    pub(crate) holds: HashMap<ProcessKey, Instant>,
    /// The app process each key or button the person holds down went to, so
    /// its release starts the quiet period there however long it was held.
    pub(crate) presses: HashMap<HumanInput, ProcessKey>,
    /// Quiet period duration for human-input holds (defaults to [`HUMAN_HOLD_DURATION`]).
    pub(crate) duration: Duration,
}

impl Default for HumanHolds {
    fn default() -> Self {
        Self {
            holds: HashMap::new(),
            presses: HashMap::new(),
            duration: HUMAN_HOLD_DURATION,
        }
    }
}

impl HumanHolds {
    /// Prunes expired human holds and returns the set of process keys currently
    /// held by real human input.
    pub(crate) fn active_keys(&mut self, now: Instant) -> HashSet<ProcessKey> {
        let mut active: HashSet<ProcessKey> = self.presses.values().copied().collect();
        self.holds.retain(|pkey, until| active.contains(pkey) || *until > now);
        active.extend(self.holds.keys().copied());
        active
    }

    /// Earliest quiet-period expiry among processes that have no key or button
    /// currently held down. Processes with an active press stay held until the
    /// release arrives (which refreshes the deadline and reschedules the timer),
    /// so excluding them avoids re-arming a past deadline in a busy loop.
    pub(crate) fn next_expiry(&self) -> Option<Instant> {
        let pressed: HashSet<ProcessKey> = self.presses.values().copied().collect();
        self.holds
            .iter()
            .filter(|(pkey, _)| !pressed.contains(pkey))
            .map(|(_, until)| *until)
            .min()
    }
}
