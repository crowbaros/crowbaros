//! The person's holds on the Agent's hands (ADR 0046): the app processes
//! the person has stepped in to with a key or a button, the quiet period
//! that follows their last one there, and the `hold` events that tell each
//! thread's socket of it.
//!
//! The Agent's input asks here before it acts in a window, and tells it of
//! each press it hears of. Nothing here calls the Agent's input.

use std::{collections::HashSet, time::Instant};

use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_ops_v1;

use crate::{
    State,
    event_loop::TimerKey,
    model::{
        human_holds::{HumanInput, ProcessKey},
        ids::{ClientId, SurfaceId, window_id},
        shares::UseAuthorization,
    },
};

impl State {
    pub(crate) fn process_key_for_client(&self, client_id: ClientId) -> ProcessKey {
        match self.client(client_id).and_then(|c| c.pid) {
            Some(pid) if pid > 0 && pid != std::process::id() => ProcessKey::Pid(pid),
            _ => ProcessKey::Client(client_id),
        }
    }

    /// Returns the process key for `surface` if it belongs to a non-Agent app window.
    pub(crate) fn app_surface_process_key(&self, surface: SurfaceId) -> Option<ProcessKey> {
        let root = self.root_of(surface);
        let toplevel = self.toplevel_of(root).unwrap_or(root);
        if !self
            .window_stack()
            .iter()
            .any(|w| w.surface == toplevel && !self.is_agent_window(w.surface))
        {
            return None;
        }
        let client_id = self.surface(toplevel).map(|s| s.client)?;
        Some(self.process_key_for_client(client_id))
    }

    /// Returns whether the person currently holds `pkey` via an active key/button
    /// or an unexpired quiet period.
    pub(crate) fn is_process_held_by_human(&mut self, pkey: ProcessKey) -> bool {
        let now = Instant::now();
        if self.human_holds.presses.values().any(|held| *held == pkey) {
            let deadline = now + self.human_holds.duration;
            self.human_holds.holds.insert(pkey, deadline);
            return true;
        }
        if let Some(&until) = self.human_holds.holds.get(&pkey) {
            if until > now {
                return true;
            }
            self.human_holds.holds.remove(&pkey);
        }
        false
    }

    /// Holds the app process of `surface` for the person's press there, and
    /// returns that process. A surface that is no app's window holds
    /// nothing, and `input` is no longer counted as held anywhere.
    pub(crate) fn hold_for_human_press(&mut self, surface: SurfaceId, input: Option<HumanInput>) -> Option<ProcessKey> {
        let deadline = Instant::now() + self.human_holds.duration;
        let Some(pkey) = self.app_surface_process_key(surface) else {
            if let Some(input) = input {
                self.human_holds.presses.remove(&input);
            }
            return None;
        };
        if let Some(input) = input {
            self.human_holds.presses.insert(input, pkey);
        }
        self.human_holds.holds.insert(pkey, deadline);
        Some(pkey)
    }

    /// Records the person letting go of a key or button: the quiet period
    /// starts again in the process the matching press went to, however long
    /// it was held, wherever focus is now. A release whose press went
    /// elsewhere (such as the Escape that put the Agent's drawer away) holds
    /// nothing.
    pub(crate) fn note_human_release(&mut self, input: HumanInput) {
        if let Some(pkey) = self.human_holds.presses.remove(&input) {
            let deadline = Instant::now() + self.human_holds.duration;
            self.human_holds.holds.insert(pkey, deadline);
            self.schedule_human_hold_timer();
        }
    }

    /// Forgets which processes the person's held buttons went to, when a move
    /// or resize takes them over, and reschedules the hold expiry timer so
    /// `hold(window, 0)` still fires promptly on an idle desktop.
    pub(crate) fn forget_human_button_presses(&mut self) {
        let before = self.human_holds.presses.len();
        self.human_holds
            .presses
            .retain(|input, _| !matches!(input, HumanInput::Button(_)));
        if self.human_holds.presses.len() < before {
            self.schedule_human_hold_timer();
        }
    }

    /// Lets go of the holds and presses of every process that has no client
    /// left once `client_id` is gone.
    pub(crate) fn forget_human_holds_without(&mut self, client_id: ClientId) {
        let live_pkeys: HashSet<ProcessKey> = self
            .connected_clients()
            .map(|(id, _)| *id)
            .filter(|&cid| cid != client_id)
            .map(|cid| self.process_key_for_client(cid))
            .collect();
        self.human_holds.holds.retain(|pk, _| live_pkeys.contains(pk));
        self.human_holds.presses.retain(|_, pk| live_pkeys.contains(pk));
    }

    /// Overrides the human-input hold quiet period (for tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_human_hold_duration(&mut self, duration: std::time::Duration) {
        self.human_holds.duration = duration;
    }

    /// Whether the single human-hold expiration timer is currently armed.
    #[cfg(any(test, feature = "test-support"))]
    pub fn has_human_hold_timer(&self) -> bool {
        self.agent_ops.has_hold_timer()
    }

    /// Schedules the single earliest human-hold expiration timer so bound
    /// clients receive `hold(window_id, 0)` promptly even on an idle desktop.
    pub(crate) fn schedule_human_hold_timer(&mut self) {
        if let Some(timer) = self.agent_ops.take_hold_timer() {
            self.cancel_timer(timer);
        }
        if self.agent_ops.nobody_hears_holds() {
            return;
        }
        if let Some(earliest) = self.human_holds.next_expiry() {
            let timer = self.set_timer(earliest, TimerKey::HumanHoldCheck);
            self.agent_ops.set_hold_timer(timer);
        }
    }

    /// Event-loop timer callback when the earliest human hold deadline arrives.
    pub(crate) fn human_hold_timer_expired(&mut self) {
        self.agent_ops.take_hold_timer();
        self.reconcile_agent_hold_events();
        self.schedule_human_hold_timer();
    }

    /// Synchronizes `crowbar_agent_ops_v1.hold(window_id, 1|0)` with currently
    /// active human step-in holds on windows concerning each bound thread.
    pub(crate) fn reconcile_agent_hold_events(&mut self) {
        if self.agent_ops.nobody_hears_holds() {
            return;
        }
        let now = Instant::now();
        let held_pkeys: HashSet<ProcessKey> = self.human_holds.active_keys(now);

        let mut desired: HashSet<(ClientId, u32, SurfaceId)> = HashSet::new();
        if !held_pkeys.is_empty() && self.agent_ops.has_ops_watchers() {
            let held_windows: Vec<SurfaceId> = self
                .window_stack()
                .iter()
                .filter(|w| {
                    !self.is_agent_window(w.surface)
                        && self
                            .app_surface_process_key(w.surface)
                            .is_some_and(|pk| held_pkeys.contains(&pk))
                })
                .map(|w| w.surface)
                .collect();
            let watchers = self.agent_ops.ops_watchers_with_threads();
            for (client_id, object_id, thread) in watchers {
                for &surface in &held_windows {
                    let owned = self.window_owner(surface).map(String::as_str) == Some(thread.as_str());
                    let authorized = !matches!(self.authorize_window_use(&thread, surface), UseAuthorization::Denied);
                    if owned || authorized {
                        desired.insert((client_id, object_id, surface));
                    }
                }
            }
        }

        let ended = self.agent_ops.holds_ended(&desired);
        for key @ (client_id, object_id, surface) in ended {
            self.agent_ops.hold_over(key);
            if self.agent_ops.watches_ops((client_id, object_id))
                && let Some(client) = self.client_mut(client_id)
            {
                client.send(
                    object_id,
                    crowbar_agent_ops_v1::Event::Hold {
                        window_id: window_id(surface),
                        active: 0,
                    },
                );
            }
        }

        let started = self.agent_ops.holds_started(&desired);
        let any_started = !started.is_empty();
        for key @ (client_id, object_id, surface) in started {
            self.agent_ops.hold_reported(key);
            if let Some(client) = self.client_mut(client_id) {
                client.send(
                    object_id,
                    crowbar_agent_ops_v1::Event::Hold {
                        window_id: window_id(surface),
                        active: 1,
                    },
                );
            }
        }
        if any_started && !self.agent_ops.has_hold_timer() {
            self.schedule_human_hold_timer();
        }
    }
}
