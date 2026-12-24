use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use crate::model::ids::ClientId;

/// How long Agent input stays held in a window (and its app process) after the
/// person's last key or pointer button there.
pub const HUMAN_HOLD_DURATION: Duration = Duration::from_secs(2);

/// Identifies an app process for the "person wins" human-input hold.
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
    holds: HashMap<ProcessKey, Instant>,
    /// The app process each key or button the person holds down went to, so
    /// its release starts the quiet period there however long it was held.
    presses: HashMap<HumanInput, ProcessKey>,
    /// When a thread's Agent last pressed a key or a button in each process.
    agent_presses: HashMap<ProcessKey, Instant>,
    /// Quiet period duration for human-input holds (defaults to [`HUMAN_HOLD_DURATION`]).
    duration: Duration,
}

impl Default for HumanHolds {
    fn default() -> Self {
        Self {
            holds: HashMap::new(),
            presses: HashMap::new(),
            agent_presses: HashMap::new(),
            duration: HUMAN_HOLD_DURATION,
        }
    }
}

impl HumanHolds {
    /// Whether the person holds `pkey` via an active key or button or an
    /// unexpired quiet period, refreshing or pruning its deadline.
    pub(crate) fn is_held(&mut self, pkey: ProcessKey, now: Instant) -> bool {
        if self.presses.values().any(|held| *held == pkey) {
            self.holds.insert(pkey, now + self.duration);
            return true;
        }
        if let Some(&until) = self.holds.get(&pkey) {
            if until > now {
                return true;
            }
            self.holds.remove(&pkey);
        }
        false
    }

    /// Holds `pkey` for the person's press, tracking `input` if given so its
    /// release restarts the quiet period there.
    pub(crate) fn press(&mut self, pkey: ProcessKey, input: Option<HumanInput>, now: Instant) {
        if let Some(input) = input {
            self.presses.insert(input, pkey);
        }
        self.holds.insert(pkey, now + self.duration);
    }

    /// An Agent pressed a key or a button in `pkey`.
    pub(crate) fn agent_pressed(&mut self, pkey: ProcessKey, now: Instant) {
        self.agent_presses.insert(pkey, now);
    }

    /// Whether an Agent pressed a key or a button in `pkey` within the quiet
    /// period.
    pub(crate) fn agent_pressed_lately(&self, pkey: ProcessKey, now: Instant) -> bool {
        self.agent_presses
            .get(&pkey)
            .is_some_and(|at| now.saturating_duration_since(*at) < self.duration)
    }

    /// Stops tracking `input` as held in any app process.
    pub(crate) fn forget_press(&mut self, input: HumanInput) {
        self.presses.remove(&input);
    }

    /// Releases `input` and restarts the quiet period on the process it was
    /// pressed in. Returns whether `input` was held in a process.
    pub(crate) fn release(&mut self, input: HumanInput, now: Instant) -> bool {
        if let Some(pkey) = self.presses.remove(&input) {
            self.holds.insert(pkey, now + self.duration);
            true
        } else {
            false
        }
    }

    /// Stops tracking held pointer buttons and returns whether any were
    /// forgotten.
    pub(crate) fn forget_button_presses(&mut self) -> bool {
        let before = self.presses.len();
        self.presses.retain(|input, _| !matches!(input, HumanInput::Button(_)));
        self.presses.len() < before
    }

    /// Drops holds and presses for every process not in `live`.
    pub(crate) fn retain_processes(&mut self, live: &HashSet<ProcessKey>) {
        self.holds.retain(|pk, _| live.contains(pk));
        self.presses.retain(|_, pk| live.contains(pk));
        self.agent_presses.retain(|pk, _| live.contains(pk));
    }

    /// Overrides the quiet period duration (for tests), for the holds that
    /// run now too: none lasts longer than `duration` from now.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_duration(&mut self, duration: Duration) {
        self.duration = duration;
        let latest = Instant::now() + duration;
        for until in self.holds.values_mut() {
            *until = (*until).min(latest);
        }
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agents_press_counts_in_its_own_process_until_the_quiet_period_ends() {
        let start = Instant::now();
        let mut holds = HumanHolds::default();
        holds.agent_pressed(ProcessKey::Pid(1), start);
        for tenth in 0..=2 * HUMAN_HOLD_DURATION.as_millis() / 100 {
            let after = Duration::from_millis(100 * tenth as u64);
            assert_eq!(
                holds.agent_pressed_lately(ProcessKey::Pid(1), start + after),
                after < HUMAN_HOLD_DURATION
            );
            assert!(!holds.agent_pressed_lately(ProcessKey::Pid(2), start + after));
        }
    }
}
