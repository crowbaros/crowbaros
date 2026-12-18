//! Harness slot management, spawn/fallback, idle timeout calculation, and exit cleanup.

use super::compaction::{Candidate, LiveContext, shows_usage};
use super::wire::PeerReply;
use super::{HarnessKey, HarnessPollFd, Service};
use crate::departing::Ending;
use crate::harness::{
    Departing, Harness, HarnessCommand, HarnessConfig, HarnessEvent, HarnessLaunchOptions, HarnessSpawnError,
    OffProtocol, OffProtocolTail, ReviewSession,
};
use crate::log::{Event, Log};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::task::Poll;
use std::time::{Duration, Instant};

/// Maximum idle time for the short-lived probe harness used for non-thread
/// catalog (`models`, `efforts`, `commands`) and idle-thread `delete` calls.
const MAX_PROBE_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PENDING_ORPHAN_ARCHIVES: usize = 64;

struct PendingOrphanArchive {
    instance_id: String,
    kind: Option<crowbar_protocol::lever::HarnessKind>,
    session_id: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ForkDiscardCheck {
    Allowed,
    Deferred,
    Refused,
}

struct ManagedHarness {
    review: Option<ReviewSession>,
    review_store: Option<String>,
    instance_id: String,
    harness: Box<dyn Harness>,
    generation: u64,
    idle_since: Option<Instant>,
    context: LiveContext,
    suggestion: Option<super::suggestions::Suggestion>,
    /// True when launch settings, `free_hosted_models`, or OS action
    /// permissions changed while this harness was running, so it should be
    /// stopped once idle.
    env_stale: bool,
    /// True when `free_hosted_models` changed while this harness was running,
    /// holding new turns and catalog queries on this instance until active
    /// turns finish.
    free_models_stale: bool,
    /// Why this harness is to be stopped once the event in hand is applied.
    kill_wanted: Option<&'static str>,
    /// True once this harness left a live `session/list` unanswered.
    live_list_unanswered: bool,
    /// True when the slot was configured for per-thread cgroup placement.
    in_cgroup: bool,
    deferred_fork_discard: Option<String>,
}

/// What a harness sent since Lever last read it.
pub(super) struct HarnessBatch {
    pub(super) events: Vec<HarnessEvent>,
    /// The sessions the harness opened to probe what it offers.
    pub(super) probes: Vec<String>,
    /// Which start of the slot's harness sent it.
    pub(super) generation: u64,
    pub(super) instance_id: String,
}

/// A harness Lever stopped that has yet to end, and the slot it served.
struct Departure {
    key: HarnessKey,
    instance_id: String,
    process: Departing,
}

pub(super) enum Held {
    /// Start a harness of the instance in the thread's slot.
    Start {
        instance_id: String,
        config: Option<HarnessConfig>,
    },
    /// Open the thread's session for its turn, on the harness in its slot.
    Session,
}

/// A stopped harness that has ended, and how.
pub(super) struct Departed {
    pub(super) key: HarnessKey,
    pub(super) instance_id: String,
    pub(super) pid: u32,
    pub(super) ending: Ending,
}

/// Moves each stopped harness in `departures` on towards its end, and takes
/// out those that have ended.
fn advance(departures: &mut Vec<Departure>, now: Instant) -> Vec<Departed> {
    let mut departed = Vec::new();
    departures.retain_mut(|d| match d.process.advance(now) {
        Some(ending) => {
            departed.push(Departed {
                key: d.key.clone(),
                instance_id: d.instance_id.clone(),
                pid: d.process.pid(),
                ending,
            });
            false
        }
        None => true,
    });
    departed
}

/// The harness processes Lever has running, each in the slot of the thread
/// or the instance's probe it serves, those it stopped that have yet to end,
/// what threads hold until their stopped harness has ended, and the sessions
/// no harness may load for now.
#[derive(Default)]
pub(super) struct HarnessSlots {
    slots: BTreeMap<HarnessKey, ManagedHarness>,
    departures: Vec<Departure>,
    held: BTreeMap<String, Held>,
    disputed_sessions: HashSet<(String, String)>,
    pending_orphan_archives: Vec<PendingOrphanArchive>,
}

impl HarnessSlots {
    pub(super) fn context_mut(&mut self, key: &HarnessKey) -> Option<&mut LiveContext> {
        self.slots.get_mut(key).map(|slot| &mut slot.context)
    }

    pub(super) fn context(&self, key: &HarnessKey) -> Option<&LiveContext> {
        self.slots.get(key).map(|slot| &slot.context)
    }

    pub(super) fn compaction_waits(&self, now: Instant) -> impl Iterator<Item = (&HarnessKey, Duration)> {
        self.slots.iter().filter_map(move |(key, slot)| {
            Some((key, slot.context.wait(now.saturating_duration_since(slot.idle_since?))?))
        })
    }

    /// Whether a slot holds a harness.
    pub(super) fn holds(&self, key: &HarnessKey) -> bool {
        self.slots.contains_key(key)
    }

    /// The slots that hold a harness.
    pub(super) fn keys(&self) -> Vec<HarnessKey> {
        self.slots.keys().cloned().collect()
    }

    /// The harness in a slot.
    pub(super) fn harness(&self, key: &HarnessKey) -> Option<&dyn Harness> {
        self.slots.get(key).map(|s| s.harness.as_ref())
    }

    /// The harness in a slot, for the caller to send to or read from.
    pub(super) fn harness_mut(&mut self, key: &HarnessKey) -> Option<&mut Box<dyn Harness>> {
        self.slots.get_mut(key).map(|s| &mut s.harness)
    }

    /// The instance whose harness a slot holds.
    pub(super) fn instance_of(&self, key: &HarnessKey) -> Option<&str> {
        self.slots.get(key).map(|s| s.instance_id.as_str())
    }

    /// What a slot's harness says of itself: whether it can take a message
    /// into a turn under way, and who is signed in to it.
    pub(super) fn steering_and_sign_in(&self, key: &HarnessKey) -> Option<(bool, Option<String>)> {
        let slot = self.slots.get(key).filter(|s| s.review.is_none())?;
        let steering = slot.harness.capabilities().supports_steering;
        let who = slot.harness.signed_in_as().map(str::to_string);
        Some((steering, who))
    }

    /// Whether a slot's harness started before a change of its settings, of
    /// the OS actions, or of Fulcrum's sockets, and is to be stopped once
    /// idle.
    pub(super) fn is_env_stale(&self, key: &HarnessKey) -> bool {
        self.slots.get(key).is_some_and(|s| s.env_stale)
    }

    /// Whether a running harness of the instance started before free hosted
    /// Models were switched.
    fn any_free_models_stale_for(&self, instance_id: &str) -> bool {
        self.slots
            .values()
            .any(|s| s.instance_id == instance_id && s.free_models_stale)
    }

    /// Whether a running harness of the instance offers modes.
    fn any_supports_modes_for(&self, instance_id: &str) -> bool {
        self.slots
            .values()
            .any(|s| s.instance_id == instance_id && s.review.is_none() && s.harness.capabilities().supports_modes)
    }

    /// Whether `session_id` is currently owned or being loaded by any running
    /// harness in `peer_instances` for a thread other than `thread_id`.
    fn session_owned_or_loading_elsewhere(&self, peer_instances: &[String], thread_id: &str, session_id: &str) -> bool {
        self.slots.iter().any(|(key, slot)| {
            if !peer_instances.iter().any(|p| p == &slot.instance_id) || key.thread_id() == Some(thread_id) {
                return false;
            }
            slot.harness
                .thread_for_session(session_id)
                .is_some_and(|owner| owner != thread_id)
                || slot.harness.is_loading_session(session_id)
        })
    }

    /// Whether `session_id` is currently owned by any running harness in
    /// `peer_instances` for a thread other than `thread_id`.
    pub(super) fn session_owned_by_other(&self, peer_instances: &[String], thread_id: &str, session_id: &str) -> bool {
        self.slots.values().any(|slot| {
            peer_instances.iter().any(|p| p == &slot.instance_id)
                && slot
                    .harness
                    .thread_for_session(session_id)
                    .is_some_and(|owner| owner != thread_id)
        })
    }

    /// The sessions the running harnesses in `peer_instances` have as their own.
    pub(super) fn own_session_ids_of_peers<'a>(
        &'a self,
        peer_instances: &'a [String],
    ) -> impl Iterator<Item = String> + 'a {
        self.slots
            .values()
            .filter(move |s| peer_instances.iter().any(|p| p == &s.instance_id))
            .flat_map(|s| s.harness.own_session_ids())
    }

    pub(super) fn own_session_ids_except<'a>(
        &'a self,
        exclude: Option<&'a HarnessKey>,
    ) -> impl Iterator<Item = String> + 'a {
        self.slots
            .iter()
            .filter(move |(k, _)| exclude != Some(*k))
            .flat_map(|(_, s)| s.harness.own_session_ids())
    }

    pub(super) fn all_disputed_sessions(&self) -> impl Iterator<Item = &str> {
        self.disputed_sessions.iter().map(|(_, sid)| sid.as_str())
    }

    pub(super) fn defer_fork_discard(&mut self, key: &HarnessKey, session_id: &str) {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.deferred_fork_discard = Some(session_id.to_string());
        }
    }

    pub(super) fn clear_deferred_fork_discard(&mut self, key: &HarnessKey) {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.deferred_fork_discard = None;
        }
    }

    pub(super) fn take_deferred_fork_discard(&mut self, key: &HarnessKey) -> Option<String> {
        self.slots
            .get_mut(key)
            .and_then(|slot| slot.deferred_fork_discard.take())
    }

    pub(super) fn deferred_fork_discards(&self) -> Vec<(HarnessKey, String)> {
        self.slots
            .iter()
            .filter_map(|(k, s)| s.deferred_fork_discard.as_ref().map(|sid| (k.clone(), sid.clone())))
            .collect()
    }

    /// The slot to ask for an instance's sessions: its probe, or else any
    /// harness of the instance, that is not stale, lists sessions, and has
    /// left no listing unanswered.
    pub(super) fn live_list_candidate(&self, instance_id: &str) -> Option<HarnessKey> {
        let probe_key = HarnessKey::Probe(instance_id.to_string());
        self.slots
            .iter()
            .find(|(k, s)| {
                **k == probe_key
                    && !s.env_stale
                    && s.harness.capabilities().supports_list_sessions
                    && !s.live_list_unanswered
            })
            .or_else(|| {
                self.slots.iter().find(|(_, s)| {
                    s.instance_id == instance_id
                        && s.review.is_none()
                        && !s.env_stale
                        && s.harness.capabilities().supports_list_sessions
                        && !s.live_list_unanswered
                })
            })
            .map(|(k, _)| k.clone())
    }

    /// Gives up on a session listing a slot's harness left unanswered, and
    /// asks that harness for no other.
    pub(super) fn abandon_list_sessions(&mut self, key: &HarnessKey) {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.harness.abandon_list_sessions();
            slot.live_list_unanswered = true;
        }
    }

    /// Starts the idle clock of a harness nothing needs, where it does not
    /// run yet, and stops it for one something does.
    pub(super) fn note_active(&mut self, key: &HarnessKey, active: bool) {
        if let Some(slot) = self.slots.get_mut(key) {
            if !active {
                if slot.idle_since.is_none() {
                    slot.idle_since = Some(Instant::now());
                }
            } else {
                slot.idle_since = None;
            }
        }
    }

    /// Takes why a slot's harness is to be stopped once the event in hand
    /// is applied, when something asked for that.
    pub(super) fn take_kill_wanted(&mut self, key: &HarnessKey) -> Option<&'static str> {
        self.slots.get_mut(key).and_then(|s| s.kill_wanted.take())
    }

    /// Whether a slot still holds the harness started as `generation`.
    pub(super) fn is_generation(&self, key: &HarnessKey, generation: u64) -> bool {
        self.slots.get(key).is_some_and(|s| s.generation == generation)
    }

    /// Reads what a slot's harness sent.
    pub(super) fn read(&mut self, key: &HarnessKey) -> Option<HarnessBatch> {
        let slot = self.slots.get_mut(key)?;
        let events = slot.harness.on_readable();
        let probes = slot.harness.take_new_probe_sessions();
        let departing = slot.harness.take_departing();
        let instance_id = slot.instance_id.clone();
        let generation = slot.generation;
        self.depart(key, &instance_id, departing);
        Some(HarnessBatch {
            events,
            probes,
            generation,
            instance_id,
        })
    }

    /// Takes on stopped processes of a slot's harness, to see them to their end.
    fn depart(&mut self, key: &HarnessKey, instance_id: &str, departing: Vec<Departing>) {
        self.departures.extend(departing.into_iter().map(|process| Departure {
            key: key.clone(),
            instance_id: instance_id.to_string(),
            process,
        }));
    }

    /// Takes on the processes the running harnesses stopped on their own.
    pub(super) fn gather_departing(&mut self) {
        let found: Vec<_> = self
            .slots
            .iter_mut()
            .map(|(key, slot)| (key.clone(), slot.instance_id.clone(), slot.harness.take_departing()))
            .collect();
        for (key, instance_id, departing) in found {
            self.depart(&key, &instance_id, departing);
        }
    }

    /// The processes of `key`'s stopped harnesses that have yet to end.
    pub(super) fn departing_pids_of(&self, key: &HarnessKey) -> Vec<u32> {
        self.departures
            .iter()
            .filter(|d| d.key == *key)
            .map(|d| d.process.pid())
            .collect()
    }

    /// Takes out the stopped harnesses of `key` that have yet to end.
    fn take_departures_of(&mut self, key: &HarnessKey) -> Vec<Departure> {
        let (theirs, others) = std::mem::take(&mut self.departures)
            .into_iter()
            .partition(|d| d.key == *key);
        self.departures = others;
        theirs
    }

    /// When Lever next has to act on a stopped harness that has yet to end.
    pub(super) fn next_departure_deadline(&self) -> Option<Instant> {
        self.departures.iter().map(|d| d.process.deadline()).min()
    }

    /// Moves each stopped harness on towards its end, and returns those that
    /// have ended.
    pub(super) fn advance_departures(&mut self, now: Instant) -> Vec<Departed> {
        advance(&mut self.departures, now)
    }

    /// Takes on the processes the running harnesses stopped on their own, and
    /// says whether a stopped harness of `key` has yet to end.
    fn gather_departing_of(&mut self, key: &HarnessKey) -> bool {
        self.gather_departing();
        self.departures.iter().any(|d| d.key == *key)
    }

    fn departing(&self, tid: &str) -> bool {
        self.departures.iter().any(|d| d.key.thread_id() == Some(tid))
    }

    pub(super) fn held_starts(&self) -> impl Iterator<Item = &str> {
        self.held
            .iter()
            .filter(|(tid, held)| matches!(held, Held::Start { .. }) && !self.departing(tid))
            .map(|(tid, _)| tid.as_str())
    }

    pub(super) fn take_released(&mut self, ready: impl Fn(&str) -> bool) -> Vec<(String, Held)> {
        let (released, still): (BTreeMap<_, _>, _) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|(tid, _)| !self.departing(tid) && ready(tid));
        self.held = still;
        released.into_iter().collect()
    }

    /// Waits for the stopped harness of every slot to end, each on its own
    /// deadlines.
    pub(super) fn finish_departures(&mut self) -> Vec<Departed> {
        let mut waiting = std::mem::take(&mut self.departures);
        let mut departed = Vec::new();
        loop {
            let now = Instant::now();
            departed.extend(advance(&mut waiting, now));
            let Some(next) = waiting.iter().map(|d| d.process.deadline()).min() else {
                return departed;
            };
            std::thread::sleep(next.saturating_duration_since(now).min(Duration::from_millis(10)));
        }
    }

    /// Whether a slot's harness process has exited.
    pub(super) fn has_exited(&mut self, key: &HarnessKey) -> bool {
        self.slots.get_mut(key).is_some_and(|s| s.harness.has_exited())
    }

    /// The slots whose harness process has exited.
    pub(super) fn exited_keys(&mut self) -> Vec<HarnessKey> {
        self.slots
            .iter_mut()
            .filter_map(|(k, slot)| slot.harness.has_exited().then(|| k.clone()))
            .collect()
    }

    /// The slots whose harness has read what Lever has yet to apply.
    pub(super) fn keys_with_pending_events(&self) -> Vec<HarnessKey> {
        self.slots
            .iter()
            .filter(|(_, slot)| slot.harness.has_pending_events())
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Whether a harness has read what Lever has yet to apply.
    pub(super) fn any_pending_events(&self) -> bool {
        self.slots.values().any(|s| s.harness.has_pending_events())
    }

    pub(super) fn next_timeout(&self) -> Option<Duration> {
        self.slots.values().filter_map(|s| s.harness.next_timeout()).min()
    }

    /// Pollable descriptors for every running harness process.
    pub(super) fn poll_fds(&self) -> impl Iterator<Item = HarnessPollFd> + '_ {
        self.slots.iter().map(|(key, slot)| HarnessPollFd {
            key: key.clone(),
            stdout_fd: slot.harness.stdout_fd(),
            stdin_fd: slot.harness.wants_write().then(|| slot.harness.stdin_fd()).flatten(),
        })
    }

    /// The process of each running harness, and of each stopped one yet to
    /// end, but those of the slot `exclude`.
    pub(super) fn pids_except<'a>(&'a self, exclude: Option<&'a HarnessKey>) -> impl Iterator<Item = u32> + 'a {
        self.slots
            .iter()
            .filter(move |(k, _)| exclude != Some(*k))
            .filter_map(|(_, s)| s.harness.pid())
            .chain(
                self.departures
                    .iter()
                    .filter(move |d| exclude != Some(&d.key))
                    .map(|d| d.process.pid()),
            )
    }

    /// Marks every running harness to be stopped once idle.
    pub(super) fn mark_all_env_stale(&mut self) {
        for slot in self.slots.values_mut() {
            slot.env_stale = true;
        }
        self.forget_held_configs(None);
    }

    /// Has each held start of `instance_id`, or of every instance, read its
    /// settings again when it starts.
    fn forget_held_configs(&mut self, instance_id: Option<&str>) {
        for held in self.held.values_mut() {
            if let Held::Start {
                instance_id: id,
                config,
            } = held
                && instance_id.is_none_or(|wanted| wanted == id)
            {
                *config = None;
            }
        }
    }

    /// Marks every thread's running harness to be stopped once idle.
    pub(super) fn mark_thread_slots_env_stale(&mut self) {
        for (key, slot) in &mut self.slots {
            if matches!(key, HarnessKey::Thread(_)) {
                slot.env_stale = true;
            }
        }
        self.forget_held_configs(None);
    }
}

impl Service {
    fn remove_harness_slot(&mut self, key: &HarnessKey) -> Option<ManagedHarness> {
        let mut slot = self.harnesses.slots.remove(key)?;
        if let Some(thread) = key.thread_id()
            && let Some(suggestion) = &mut slot.suggestion
            && let Some(withdrawal) = suggestion.cancel(thread)
        {
            self.defer_broadcast(withdrawal);
        }
        Some(slot)
    }

    pub(super) fn cancel_suggestions(&mut self, thread: Option<&str>) -> Vec<super::wire::Broadcast> {
        self.harnesses
            .slots
            .iter_mut()
            .filter_map(|(key, slot)| {
                let id = key.thread_id()?;
                if thread.is_some_and(|thread| thread != id) {
                    return None;
                }
                let suggestion = slot.suggestion.as_mut()?;
                slot.harness.cancel_suggestion();
                suggestion.cancel(id)
            })
            .collect()
    }

    pub(super) fn slot_suggestion(&self, key: &HarnessKey) -> Option<&super::suggestions::Suggestion> {
        self.harnesses
            .slots
            .get(key)
            .filter(|slot| !slot.env_stale)?
            .suggestion
            .as_ref()
    }

    pub(super) fn slot_suggestion_mut(&mut self, key: &HarnessKey) -> Option<&mut super::suggestions::Suggestion> {
        self.harnesses
            .slots
            .get_mut(key)
            .filter(|slot| !slot.env_stale)?
            .suggestion
            .as_mut()
    }

    pub(super) fn review_parent_slot(&self, thread: &str) -> Option<&str> {
        let slot = self.harnesses.slots.get(&HarnessKey::Thread(thread.into()))?;
        (slot.review.is_none() && !slot.env_stale && slot.kill_wanted.is_none()).then_some(slot.instance_id.as_str())
    }

    pub(super) fn review_slot(&self, thread: &str) -> Option<(&str, &ReviewSession, bool)> {
        let slot = self.harnesses.slots.get(&HarnessKey::Thread(thread.into()))?;
        Some((&slot.instance_id, slot.review.as_ref()?, slot.env_stale))
    }

    pub(super) fn session_store_key(&self, key: &HarnessKey) -> Option<&str> {
        let slot = self.harnesses.slots.get(key)?;
        slot.harness.session_continuation_key().or(slot.review_store.as_deref())
    }

    pub(super) fn history_caller(
        &self,
        thread: &str,
        auth: &str,
        token: &str,
        session: &str,
        is_subagent: bool,
    ) -> Option<(u64, Option<String>)> {
        let key = HarnessKey::Thread(thread.into());
        let slot = self.harnesses.slots.get(&key)?;
        let harness = &slot.harness;
        if slot.review.is_some()
            || slot.env_stale
            || slot.kill_wanted.is_some()
            || !self.mcp.owns_bridge(&key, auth, token)
            || (token.is_empty() && harness.bridge_requires_confirmation().is_some())
            || harness.is_subagent_session(session) != is_subagent
            || (!is_subagent
                && (harness.session_for_thread(thread) != Some(session)
                    || harness.thread_for_session(session) != Some(thread)))
        {
            return None;
        }
        self.recorded().history_turn(thread, session, is_subagent)
    }

    pub(super) fn thread_harness(&self, thread_id: &str) -> Option<&dyn Harness> {
        self.harnesses.harness(&HarnessKey::Thread(thread_id.to_string()))
    }

    pub(super) fn thread_harness_mut(&mut self, thread_id: &str) -> Option<&mut Box<dyn Harness>> {
        self.harnesses.harness_mut(&HarnessKey::Thread(thread_id.to_string()))
    }

    pub(super) fn probe_harness(&self, instance_id: &str) -> Option<&dyn Harness> {
        self.harnesses.harness(&HarnessKey::Probe(instance_id.to_string()))
    }

    pub(super) fn probe_harness_mut(&mut self, instance_id: &str) -> Option<&mut Box<dyn Harness>> {
        self.harnesses.harness_mut(&HarnessKey::Probe(instance_id.to_string()))
    }

    pub(super) fn slot_instance_id(&self, key: &HarnessKey) -> Option<String> {
        self.harnesses
            .instance_of(key)
            .map(str::to_string)
            .or_else(|| key.probe_instance_id().map(str::to_string))
    }

    /// Whether any harness runs.
    pub(super) fn any_harness_runs(&self) -> bool {
        !self.harnesses.slots.is_empty()
    }

    /// Whether [`Self::ensure_harness`] would start a harness for `instance_id`
    /// in the slot `key`: it holds none, holds a different instance, or holds
    /// one that is stale and that nothing needs.
    pub(super) fn harness_would_start(&self, key: &HarnessKey, instance_id: &str) -> bool {
        !self.harnesses.holds(key)
            || self.harnesses.instance_of(key) != Some(instance_id)
            || (self.slot_is_stale(key) && !self.slot_has_active_work(key))
    }

    pub(super) fn slot_is_stale(&self, key: &HarnessKey) -> bool {
        self.harnesses.is_env_stale(key)
    }

    pub(super) fn any_free_models_stale_for(&self, instance_id: &str) -> bool {
        self.harnesses.any_free_models_stale_for(instance_id)
    }

    /// Whether a running harness of the instance offers modes.
    pub(super) fn any_harness_supports_modes_for(&self, instance_id: &str) -> bool {
        self.harnesses.any_supports_modes_for(instance_id)
    }

    /// Whether `session_id` is currently owned or being loaded by any running
    /// harness in `instance_id`'s continuation-key peer group for a thread
    /// other than `thread_id`.
    pub(super) fn session_owned_or_loading_elsewhere(
        &self,
        instance_id: &str,
        thread_id: &str,
        session_id: &str,
    ) -> bool {
        let (peers, _) = self.continuation_peers(instance_id);
        self.harnesses
            .session_owned_or_loading_elsewhere(&peers, thread_id, session_id)
    }

    /// Whether `session_id` was given to a thread in `instance_id`'s
    /// continuation-key peer group without the database taking its ownership.
    pub(super) fn session_disputed(&self, instance_id: &str, session_id: &str) -> bool {
        let (peers, _) = self.continuation_peers(instance_id);
        self.harnesses
            .disputed_sessions
            .iter()
            .any(|(inst, sid)| sid == session_id && peers.contains(inst))
    }

    /// Holds `session_id` back from every thread when the database did not
    /// take it as `thread_id`'s, unless the record already has it as that
    /// thread's.
    pub(super) fn dispute_session(&mut self, thread_id: &str, instance_id: &str, session_id: &str) {
        let own = self
            .recorded()
            .meta(thread_id)
            .ok()
            .flatten()
            .is_some_and(|meta| meta.harness_session_id.as_deref() == Some(session_id));
        if !own {
            self.harnesses
                .disputed_sessions
                .insert((instance_id.to_string(), session_id.to_string()));
        }
    }

    pub(super) fn settle_session(&mut self, instance_id: &str, session_id: &str) {
        let (peers, _) = self.continuation_peers(instance_id);
        self.harnesses
            .disputed_sessions
            .retain(|(inst, sid)| sid != session_id || !peers.contains(inst));
    }

    /// Whether `session_id` is currently owned by any running harness in
    /// `instance_id`'s continuation-key peer group for a thread other than
    /// `thread_id`.
    pub(super) fn session_owned_by_other(&self, instance_id: &str, thread_id: &str, session_id: &str) -> bool {
        let (peers, _) = self.continuation_peers(instance_id);
        self.harnesses.session_owned_by_other(&peers, thread_id, session_id)
    }

    fn slot_kind(&self, key: &HarnessKey) -> Option<crowbar_protocol::lever::HarnessKind> {
        self.harnesses
            .instance_of(key)
            .and_then(|id| self.instance_config(id))
            .map(|inst| inst.kind)
    }

    fn has_unresolved_session_open_for_kind(
        &self,
        exclude: Option<&HarnessKey>,
        kind: Option<crowbar_protocol::lever::HarnessKind>,
    ) -> bool {
        self.harnesses.slots.iter().any(|(key, slot)| {
            exclude != Some(key)
                && slot.harness.has_unresolved_session_open()
                && (kind.is_none()
                    || self
                        .instance_config(&slot.instance_id)
                        .is_none_or(|inst| Some(inst.kind) == kind))
        })
    }

    fn has_competing_unresolved_session_open(&self, exclude: &HarnessKey) -> bool {
        self.has_unresolved_session_open_for_kind(Some(exclude), self.slot_kind(exclude))
    }

    pub(super) fn known_sessions_for_fork_excluding(&self, exclude: Option<&HarnessKey>) -> Option<Vec<String>> {
        let mut known = self.recorded().all_known_sessions()?;
        known.extend(self.harnesses.own_session_ids_except(exclude));
        known.extend(self.harnesses.all_disputed_sessions().map(str::to_string));
        Some(known.into_iter().collect())
    }

    fn check_fork_discard_for_slot(&self, key: &HarnessKey, session_id: &str) -> ForkDiscardCheck {
        let Some(harness) = self.harnesses.harness(key) else {
            return ForkDiscardCheck::Refused;
        };
        let Some(known) = self.known_sessions_for_fork_excluding(Some(key)) else {
            return ForkDiscardCheck::Refused;
        };
        if known.iter().any(|owned| harness.same_session_id(session_id, owned)) {
            return ForkDiscardCheck::Refused;
        }
        if self.has_competing_unresolved_session_open(key) {
            return ForkDiscardCheck::Deferred;
        }
        ForkDiscardCheck::Allowed
    }

    fn park_orphan_archive(&mut self, key: &HarnessKey, session_id: &str) {
        let Some(slot) = self.harnesses.slots.get(key) else {
            return;
        };
        if slot
            .review_store
            .as_deref()
            .is_some_and(crate::factory::private_review_store)
        {
            return;
        }
        let instance_id = slot.instance_id.clone();
        let kind = self.slot_kind(key);
        let duplicate = self.harnesses.pending_orphan_archives.iter().any(|entry| {
            entry.instance_id == instance_id && slot.harness.same_session_id(&entry.session_id, session_id)
        });
        if duplicate {
            return;
        }
        if self.harnesses.pending_orphan_archives.len() >= MAX_PENDING_ORPHAN_ARCHIVES {
            self.harnesses.pending_orphan_archives.remove(0);
        }
        self.harnesses.pending_orphan_archives.push(PendingOrphanArchive {
            instance_id,
            kind,
            session_id: session_id.to_string(),
        });
    }

    fn orphan_archive_targets(&self, instance_id: &str) -> Vec<HarnessKey> {
        let eligible = |slot: &ManagedHarness| {
            slot.instance_id == instance_id
                && slot.kill_wanted.is_none()
                && slot.harness.is_initialized()
                && !slot
                    .review_store
                    .as_deref()
                    .is_some_and(crate::factory::private_review_store)
        };
        let mut keys: Vec<HarnessKey> = self
            .harnesses
            .slots
            .iter()
            .filter(|(_, slot)| eligible(slot) && slot.review.is_none())
            .map(|(key, _)| key.clone())
            .collect();
        keys.extend(
            self.harnesses
                .slots
                .iter()
                .filter(|(_, slot)| eligible(slot) && slot.review.is_some())
                .map(|(key, _)| key.clone()),
        );
        keys
    }

    fn drain_pending_orphan_archives(&mut self) {
        if self.harnesses.pending_orphan_archives.is_empty() {
            return;
        }
        let Some(mut known) = self.known_sessions_for_fork_excluding(None) else {
            return;
        };
        let pending = std::mem::take(&mut self.harnesses.pending_orphan_archives);
        let mut remaining = Vec::with_capacity(pending.len());
        for entry in pending {
            if self.has_unresolved_session_open_for_kind(None, entry.kind) {
                remaining.push(entry);
                continue;
            }
            let targets = self.orphan_archive_targets(&entry.instance_id);
            if targets.is_empty() {
                remaining.push(entry);
                continue;
            }
            let colliding = self.harnesses.harness(&targets[0]).is_none_or(|harness| {
                known
                    .iter()
                    .any(|owned| harness.same_session_id(&entry.session_id, owned))
            });
            if colliding {
                continue;
            }
            let archived = targets.iter().any(|target_key| {
                self.harnesses
                    .harness_mut(target_key)
                    .is_some_and(|harness| harness.archive_orphan_session(&entry.session_id))
            });
            if archived {
                known.push(entry.session_id);
            } else {
                remaining.push(entry);
            }
        }
        self.harnesses.pending_orphan_archives = remaining;
    }

    pub(super) fn resolve_fork_discard(&mut self, key: &HarnessKey, thread_id: &str, session_id: &str) {
        if key.thread_id() != Some(thread_id) {
            return;
        }
        match self.check_fork_discard_for_slot(key, session_id) {
            ForkDiscardCheck::Deferred => {
                self.harnesses.defer_fork_discard(key, session_id);
            }
            ForkDiscardCheck::Allowed => {
                self.harnesses.clear_deferred_fork_discard(key);
                if let Some(harness) = self.harnesses.harness_mut(key) {
                    harness.resolve_fork_discard(session_id, true);
                }
            }
            ForkDiscardCheck::Refused => {
                self.harnesses.clear_deferred_fork_discard(key);
                if let Some(harness) = self.harnesses.harness_mut(key) {
                    harness.resolve_fork_discard(session_id, false);
                }
            }
        }
    }

    pub(super) fn recheck_deferred_fork_discards(&mut self) {
        for (key, session_id) in self.harnesses.deferred_fork_discards() {
            if self.harnesses.harness(&key).and_then(Harness::pending_fork_discard) != Some(session_id.as_str()) {
                self.harnesses.clear_deferred_fork_discard(&key);
                continue;
            }
            match self.check_fork_discard_for_slot(&key, &session_id) {
                ForkDiscardCheck::Deferred => continue,
                ForkDiscardCheck::Allowed => {
                    self.harnesses.clear_deferred_fork_discard(&key);
                    if let Some(harness) = self.harnesses.harness_mut(&key) {
                        harness.resolve_fork_discard(&session_id, true);
                    }
                }
                ForkDiscardCheck::Refused => {
                    self.harnesses.clear_deferred_fork_discard(&key);
                    if let Some(harness) = self.harnesses.harness_mut(&key) {
                        harness.resolve_fork_discard(&session_id, false);
                    }
                }
            }
        }
        self.drain_pending_orphan_archives();
    }

    pub(super) fn resolve_pending_fork_discard(&mut self, key: &HarnessKey) {
        let deferred = self.harnesses.take_deferred_fork_discard(key);
        let pending = self
            .harnesses
            .harness(key)
            .and_then(Harness::pending_fork_discard)
            .map(str::to_string);
        let Some(session_id) = pending.as_deref().or(deferred.as_deref()).map(str::to_string) else {
            return;
        };
        match self.check_fork_discard_for_slot(key, &session_id) {
            ForkDiscardCheck::Allowed => {
                if pending.is_some() {
                    if let Some(harness) = self.harnesses.harness_mut(key) {
                        harness.resolve_fork_discard(&session_id, true);
                    }
                } else {
                    self.park_orphan_archive(key, &session_id);
                }
            }
            ForkDiscardCheck::Deferred => {
                self.park_orphan_archive(key, &session_id);
                if pending.is_some()
                    && let Some(harness) = self.harnesses.harness_mut(key)
                {
                    harness.resolve_fork_discard(&session_id, false);
                }
            }
            ForkDiscardCheck::Refused => {
                if pending.is_some()
                    && let Some(harness) = self.harnesses.harness_mut(key)
                {
                    harness.resolve_fork_discard(&session_id, false);
                }
            }
        }
    }

    pub(super) fn park_pending_fork_discard(&mut self, key: &HarnessKey) {
        let deferred = self.harnesses.take_deferred_fork_discard(key);
        let pending = self
            .harnesses
            .harness(key)
            .and_then(Harness::pending_fork_discard)
            .map(str::to_string);
        let Some(session_id) = pending.as_deref().or(deferred.as_deref()).map(str::to_string) else {
            return;
        };
        if matches!(
            self.check_fork_discard_for_slot(key, &session_id),
            ForkDiscardCheck::Allowed | ForkDiscardCheck::Deferred
        ) {
            self.park_orphan_archive(key, &session_id);
        }
    }

    /// Resolves the harness instance owning `thread_id`'s session from its live
    /// slot, falling back to the stored `session_instance` (or target).
    pub(super) fn live_thread_instance(&self, thread_id: &str) -> Option<String> {
        if let Some(id) = self.slot_instance_id(&HarnessKey::Thread(thread_id.to_string())) {
            return Some(id);
        }
        self.recorded()
            .meta(thread_id)
            .ok()
            .flatten()
            .and_then(|meta| self.resolve_session_instance(&meta))
    }

    /// All live child/subagent session IDs belonging to threads on `instance_id`
    /// or any sibling instance sharing its continuation key.
    pub(super) fn harness_children_for_instance(&self, instance_id: &str) -> Vec<String> {
        let (peers, _) = self.continuation_peers(instance_id);
        self.recorded().subagent_sessions_of(|tid| {
            self.live_thread_instance(tid)
                .is_some_and(|inst| peers.iter().any(|p| p == &inst))
        })
    }

    /// Whether `child_sid` is a live child/subagent session on `instance_id`
    /// or any sibling instance sharing its continuation key.
    pub(super) fn instance_has_harness_child(&self, instance_id: &str, child_sid: &str) -> bool {
        let (peers, _) = self.continuation_peers(instance_id);
        self.recorded().is_subagent_session_of(child_sid, |tid| {
            self.live_thread_instance(tid)
                .is_some_and(|inst| peers.iter().any(|p| p == &inst))
        })
    }

    /// Whether `child_sid` is currently owned by another thread on the same
    /// harness instance or continuation-key peer group as `thread_id`.
    pub(super) fn subagent_owned_by_other_in_instance(&self, thread_id: &str, child_sid: &str) -> bool {
        let Some(instance_id) = self.live_thread_instance(thread_id) else {
            return false;
        };
        let (peers, _) = self.continuation_peers(&instance_id);
        self.recorded()
            .subagent_session_is_anothers(thread_id, child_sid, |tid| {
                self.live_thread_instance(tid)
                    .is_some_and(|inst| peers.iter().any(|p| p == &inst))
            })
    }

    pub(super) fn commands_with_context(&self, thread: &str, commands: &[HarnessCommand]) -> Vec<HarnessCommand> {
        let mut commands = commands.to_vec();
        if let Some(usage) = self
            .harnesses
            .context(&HarnessKey::Thread(thread.into()))
            .and_then(LiveContext::usage)
        {
            for command in &mut commands {
                if shows_usage(command) {
                    command.description = if command.description.is_empty() {
                        usage.description()
                    } else {
                        format!("{} · {}", usage.description(), command.description)
                    };
                }
            }
        }
        commands
    }

    pub(super) fn cancel_compaction(&mut self, key: &HarnessKey) {
        if let Some(context) = self.harnesses.context_mut(key) {
            context.take_candidate();
            context.clear_active();
        }
    }

    fn idle_compaction_enabled(&self, key: &HarnessKey) -> bool {
        self.harnesses
            .instance_of(key)
            .and_then(|id| self.instance_config(id))
            .is_some_and(|inst| inst.enabled && inst.kind.idle_compaction() && inst.background_compaction == Some(true))
    }

    pub(super) fn compacting(&self, thread: &str, turn: u64) -> bool {
        self.harnesses
            .context(&HarnessKey::Thread(thread.into()))
            .is_some_and(|ctx| ctx.compacting(turn))
    }

    pub(super) fn context_prompt(
        &mut self,
        thread: &str,
        session: &str,
        turn: u64,
        text: &str,
        standalone: bool,
    ) -> bool {
        let key = HarnessKey::Thread(thread.into());
        let candidate = (self.idle_compaction_enabled(&key)
            && !text.trim_start().starts_with('/')
            && self.review_slot(thread).is_none())
        .then(|| Candidate {
            session: session.to_owned(),
            turn,
            model: self
                .thread_harness(thread)
                .and_then(|h| h.session_current_model(session))
                .map(str::to_owned),
        });
        self.harnesses
            .context_mut(&key)
            .is_some_and(|context| context.prompt(session, turn, text, standalone, candidate))
    }

    pub(super) fn cancel_idle_compactions(&mut self, instance: Option<&str>) {
        for slot in self.harnesses.slots.values_mut() {
            if instance.is_none_or(|id| id == slot.instance_id) {
                slot.context.take_candidate();
            }
        }
    }

    pub(super) fn next_compaction_wait(&self) -> Option<Duration> {
        self.harnesses
            .compaction_waits(Instant::now())
            .map(|(_, wait)| wait)
            .min()
    }

    pub(super) fn due_compactions(&mut self, now: Instant) -> Vec<(HarnessKey, Candidate)> {
        let due: Vec<_> = self
            .harnesses
            .compaction_waits(now)
            .filter(|(_, wait)| wait.is_zero())
            .map(|(key, _)| key.clone())
            .collect();
        due.into_iter()
            .filter_map(|key| {
                let candidate = self.harnesses.context_mut(&key)?.take_candidate()?;
                (self.idle_compaction_enabled(&key) && !self.slot_is_stale(&key)).then_some((key, candidate))
            })
            .collect()
    }

    pub(super) fn clear_idle_since(&mut self, key: &HarnessKey) {
        self.harnesses.note_active(key, true);
    }

    pub(super) fn request_kill_for_thread(&mut self, thread_id: &str, why: &'static str) {
        if let Some(slot) = self.harnesses.slots.get_mut(&HarnessKey::Thread(thread_id.to_string())) {
            slot.kill_wanted = Some(why);
        }
    }

    pub(super) fn holds_prompt_during_subagent_request(&self, thread_id: &str) -> bool {
        self.thread_harness(thread_id)
            .is_some_and(|h| h.capabilities().holds_prompt_during_subagent_request)
    }

    pub(super) fn subagent_request_holds_prompt(&self, thread_id: &str) -> bool {
        self.holds_prompt_during_subagent_request(thread_id) && self.recorded().subagent_request_waits(thread_id)
    }

    fn harness_label(&self, key: &HarnessKey, instance_id: Option<&str>, pid: Option<u32>) -> String {
        let name = instance_id
            .and_then(|id| self.instance_config(id))
            .map(|c| c.name.as_str())
            .or(instance_id)
            .unwrap_or("harness");
        match (pid, key.thread_id()) {
            (Some(pid), Some(tid)) => format!("{name} (process {pid}) for {tid}"),
            (Some(pid), None) => format!("{name} (process {pid})"),
            (None, Some(tid)) => format!("{name} for {tid}"),
            (None, None) => name.to_string(),
        }
    }

    fn slot_idle_timeout(&self, key: &HarnessKey) -> Duration {
        match key {
            HarnessKey::Thread(_) => self.idle_timeout,
            HarnessKey::Probe(_) | HarnessKey::Title(_) => self.idle_timeout.min(MAX_PROBE_IDLE_TIMEOUT),
        }
    }

    /// How long `key` may still sit idle, when it is idle.
    pub(super) fn slot_idle_remaining(&self, key: &HarnessKey) -> Option<Duration> {
        let slot = self.harnesses.slots.get(key)?;
        let since = slot.idle_since?;
        if self.slot_has_active_work(key) {
            return None;
        }
        Some(self.slot_idle_timeout(key).saturating_sub(since.elapsed()))
    }

    /// How long until the first idle harness has sat idle for its timeout.
    pub(super) fn next_idle_wait(&self) -> Option<Duration> {
        self.harnesses
            .slots
            .keys()
            .filter_map(|key| self.slot_idle_remaining(key))
            .min()
    }

    pub(super) fn next_harness_timeout(&self) -> Option<Duration> {
        self.harnesses.next_timeout()
    }

    pub(super) fn ensure_harness(&mut self, key: HarnessKey, instance_id: &str, log: &mut Log) -> Result<(), String> {
        self.ensure_harness_with_config(key, instance_id, None, log)
    }

    pub(super) fn ensure_harness_with_config(
        &mut self,
        key: HarnessKey,
        instance_id: &str,
        pre_resolved: Option<HarnessConfig>,
        log: &mut Log,
    ) -> Result<(), String> {
        if self.harnesses.holds(&key) {
            if self.harnesses.instance_of(&key) != Some(instance_id) {
                self.stop_harness_slot(&key, "to switch harness instance", log);
                if let Some(tid) = key.thread_id() {
                    self.catalog.forget_thread_commands(tid);
                }
            } else if self.slot_is_stale(&key) && !self.slot_has_active_work(&key) {
                self.stop_harness_slot(&key, "after harness settings changed", log);
            } else {
                return Ok(());
            }
        }
        let review = key
            .thread_id()
            .map(|tid| self.recorded().review_session(tid, instance_id))
            .transpose()?
            .flatten();
        let thread_id = key.thread_id().map(str::to_string);
        let session_continuation_key = thread_id
            .as_deref()
            .map(|tid| self.recorded().meta(tid))
            .transpose()?
            .flatten()
            .filter(|meta| self.resolve_session_instance(meta).as_deref() == Some(instance_id))
            .and_then(|meta| meta.session_continuation_key);
        let review_store = if review.is_some() {
            let current = self
                .continuation_key_for_instance(instance_id)
                .ok_or("This child’s harness is no longer configured.")?;
            let private = session_continuation_key
                .as_deref()
                .filter(|k| crate::factory::private_review_store(k));
            if private != Some(current.as_str()).filter(|k| crate::factory::private_review_store(k)) {
                return Err("The configured harness no longer matches the review store. Restore the original harness to continue.".into());
            }
            Some(session_continuation_key.clone().unwrap_or(current))
        } else {
            None
        };
        let pre_resolved = if review_store
            .as_deref()
            .is_some_and(crate::factory::private_review_store)
        {
            let instance = self
                .instance_config(instance_id)
                .ok_or("This child’s harness is no longer configured.")?;
            crate::factory::check_review_program(instance)?;
            Some(crate::settings::to_harness_config(instance))
        } else {
            pre_resolved
        };
        let wayland_display = if let Some(tid) = key.thread_id() {
            let display = if self.harnesses.gather_departing_of(&key) {
                Poll::Pending
            } else if review.is_some() {
                Poll::Ready(None)
            } else {
                self.poll_thread_display(tid, log)
            };
            let Poll::Ready(display) = display else {
                self.harnesses.held.insert(
                    tid.to_string(),
                    Held::Start {
                        instance_id: instance_id.to_string(),
                        config: pre_resolved,
                    },
                );
                return Ok(());
            };
            self.harnesses.held.remove(tid);
            display
        } else {
            None
        };
        let mut cfg = match pre_resolved {
            Some(cfg) => cfg,
            None => self
                .resolve_harness_config(instance_id)
                .map_err(|err| err.message().to_string())?,
        };
        if key.thread_id().is_some() {
            cfg.env.retain(|(name, _)| name != crate::sys::ENV_WAYLAND_DISPLAY);
        }
        let free_hosted_models = self.free_hosted_models_for(instance_id);
        let prompt_suggestions = thread_id.as_deref().is_some_and(|thread| {
            review.is_none()
                && self
                    .instance_config(instance_id)
                    .is_some_and(|inst| inst.prompt_suggestions)
                && matches!(self.recorded().read_only_thread(thread), Ok(None))
        });
        let background_compaction = if thread_id.is_some() && review.is_none() {
            self.background_compaction_for(instance_id)
        } else {
            None
        };
        self.refresh_actions();
        let cgroup_dir = thread_id
            .as_deref()
            .and_then(|tid| self.cgroups.prepare_thread_group(tid, log));
        let mcp_server = if review.is_none() {
            self.mcp.register_harness(&key, self.actions.permission_specs())
        } else {
            None
        };

        let review_home = review
            .as_ref()
            .and(thread_id.as_deref())
            .and_then(|id| self.recorded().review_home(id));
        let spawn_opts = HarnessLaunchOptions {
            review_home: review_home.clone(),
            review: review.clone(),
            session_continuation_key: session_continuation_key.clone(),
            free_hosted_models,
            background_compaction,
            prompt_suggestions,
            mcp_server: mcp_server.clone(),
            thread_id: thread_id.clone(),
            cgroup_dir: cgroup_dir.clone(),
            wayland_display: wayland_display.clone(),
            unsaved: false,
        };
        let (harness, in_cgroup) = match self.harness_factory.spawn(&cfg, spawn_opts) {
            Ok(harness) => (harness, cgroup_dir.is_some()),
            Err(HarnessSpawnError::Cgroup(io_err)) => {
                if let Some(tid) = thread_id.as_deref() {
                    self.cgroups.note_spawn_placement_failed(tid, &io_err, log);
                }
                match self.harness_factory.spawn(
                    &cfg,
                    HarnessLaunchOptions {
                        review_home,
                        review: review.clone(),
                        session_continuation_key,
                        free_hosted_models,
                        background_compaction,
                        prompt_suggestions,
                        mcp_server,
                        thread_id: thread_id.clone(),
                        cgroup_dir: None,
                        wayland_display,
                        unsaved: false,
                    },
                ) {
                    Ok(harness) => (harness, false),
                    Err(err) => {
                        self.mcp.remove_harness(&key);
                        return Err(err.to_string());
                    }
                }
            }
            Err(HarnessSpawnError::Harness(msg)) => {
                self.mcp.remove_harness(&key);
                if let Some(tid) = thread_id.as_deref() {
                    self.cgroups.remove_if_empty(tid);
                }
                return Err(msg);
            }
        };

        if !in_cgroup && let (Some(tid), Some(pid)) = (thread_id.as_deref(), harness.pid()) {
            self.cgroups
                .record_fallback_process(tid, pid, harness.start_time().unwrap_or(0));
        }

        let who = self.harness_label(&key, Some(instance_id), harness.pid());
        let _ = log.write(Event::Harness, &format!("started {who}"));

        self.next_harness_gen = self.next_harness_gen.wrapping_add(1);
        let generation = self.next_harness_gen;
        if let Some(tid) = thread_id.as_deref() {
            self.record().harness_started(tid);
        }
        let slot_in_cgroup = in_cgroup && harness.is_in_cgroup();
        self.harnesses.slots.insert(
            key,
            ManagedHarness {
                review,
                review_store,
                instance_id: instance_id.to_string(),
                harness,
                generation,
                idle_since: None,
                context: Default::default(),
                suggestion: prompt_suggestions.then(Default::default),
                env_stale: false,
                free_models_stale: false,
                kill_wanted: None,
                live_list_unanswered: false,
                in_cgroup: slot_in_cgroup,
                deferred_fork_discard: None,
            },
        );
        Ok(())
    }

    /// Records the harness child's fallback process group when the child
    /// spawns lazily after `ensure_harness` (for example in `ensure_session`)
    /// without cgroup placement.
    pub(super) fn sync_fallback_pid(&mut self, key: &HarnessKey) {
        let Some(tid) = key.thread_id() else {
            return;
        };
        let Some(slot) = self.harnesses.slots.get(key) else {
            return;
        };
        if let Some(pid) = slot.harness.pid()
            && (!slot.in_cgroup || !slot.harness.is_in_cgroup())
        {
            self.cgroups
                .record_fallback_process(tid, pid, slot.harness.start_time().unwrap_or(0));
        }
    }

    /// Stops any live slot for `thread_id` and invalidates all session-scoped
    /// ephemeral state (capture baselines, MCP tokens, thread commands) before
    /// committing a cross-harness move.
    pub(super) fn reset_thread_for_harness_move(&mut self, thread_id: &str, log: &mut Log) {
        let key = HarnessKey::Thread(thread_id.to_string());
        if self.harnesses.holds(&key) {
            self.stop_harness_slot(&key, "to move thread to another harness", log);
        } else {
            self.record().harness_stopped(thread_id);
            self.drop_thread_capture_sessions(thread_id);
            self.mcp.forget_thread(thread_id);
        }
        self.catalog.forget_thread_commands(thread_id);
    }

    pub(super) fn stop_harness_slot(&mut self, key: &HarnessKey, reason: &str, log: &mut Log) {
        self.forget_hold(key);
        self.resolve_pending_fork_discard(key);
        let keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        if let Some(slot) = self.remove_harness_slot(key) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            let departing = slot.harness.stop();
            let gone = departing.is_empty();
            self.harnesses.depart(key, &inst_id, departing);
            if gone {
                self.forget_thread_group_if_gone(key, &keep);
            }
            let who = self.harness_label(key, Some(&inst_id), pid);
            let _ = log.write(Event::Harness, &format!("stopped {who} {reason}"));
            stopped_instance = Some(inst_id);
        }
        self.cleanup_slot_ephemeral(key, stopped_instance.as_deref());
        if stopped_instance.is_some() {
            self.recheck_deferred_fork_discards();
        }
    }

    /// Stops every harness.
    pub(super) fn stop_harness_slots(&mut self, reason: &str, log: &mut Log) {
        for key in self.harnesses.keys() {
            self.stop_harness_slot(&key, reason, log);
        }
    }

    /// Takes on the processes the running harnesses stopped on their own.
    pub(super) fn gather_departing(&mut self) {
        self.harnesses.gather_departing();
    }

    /// The processes of `key`'s stopped harnesses that have yet to end.
    pub(super) fn departing_pids_of(&self, key: &HarnessKey) -> Vec<u32> {
        self.harnesses.departing_pids_of(key)
    }

    /// How long until Lever next has to act on a stopped harness.
    pub(super) fn next_departure_wait(&self) -> Option<Duration> {
        self.harnesses
            .next_departure_deadline()
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    /// Logs how each stopped harness that has now ended came to its end.
    pub(super) fn advance_departures(&mut self, log: &mut Log) {
        self.harnesses.gather_departing();
        let departed = self.harnesses.advance_departures(Instant::now());
        self.note_departed(departed, log);
    }

    /// Waits for the stopped harness of every slot to end.
    pub(super) fn finish_departures(&mut self, log: &mut Log) {
        self.harnesses.gather_departing();
        let departed = self.harnesses.finish_departures();
        self.note_departed(departed, log);
    }

    /// Holds a thread's turn from opening its session while a stopped
    /// harness of the thread has yet to end, and says whether it did.
    pub(super) fn hold_session_while_departing(&mut self, thread_id: &str) -> bool {
        let key = HarnessKey::Thread(thread_id.to_string());
        if !self.harnesses.gather_departing_of(&key) {
            return false;
        }
        self.harnesses.held.insert(thread_id.to_string(), Held::Session);
        true
    }

    /// Forgets what a thread held for a new harness, as its slot ends.
    pub(super) fn forget_hold(&mut self, key: &HarnessKey) {
        if let Some(tid) = key.thread_id() {
            self.harnesses.held.remove(tid);
            self.cancel_thread_socket_request(tid);
        }
    }

    fn note_departed(&mut self, departed: Vec<Departed>, log: &mut Log) {
        for d in departed {
            let keep = self.active_harness_pids(Some(&d.key));
            if !self.harnesses.holds(&d.key) {
                self.forget_thread_group_if_gone(&d.key, &keep);
            }
            let who = self.harness_label(&d.key, Some(&d.instance_id), Some(d.pid));
            let _ = log.write(Event::Harness, &format!("{who} {}", d.ending.describe()));
        }
    }

    /// Kills the stopped harnesses of `key` that have yet to end, as their
    /// slot is ended with every process under it.
    pub(super) fn kill_departures_of(&mut self, key: &HarnessKey, log: &mut Log) {
        self.harnesses.gather_departing();
        for d in self.harnesses.take_departures_of(key) {
            let who = self.harness_label(key, Some(&d.instance_id), Some(d.process.pid()));
            let how = d.process.kill().map_or("was killed with its slot", Ending::describe);
            let _ = log.write(Event::Harness, &format!("{who} {how}"));
        }
    }

    fn forget_thread_group_if_gone(&mut self, key: &HarnessKey, keep: &[u32]) {
        if let Some(tid) = key.thread_id() {
            self.cgroups.remove_if_empty(tid);
            self.cgroups.prune_fallback_groups(tid, keep);
        }
    }

    /// Stops any idle harness slots for `instance_id` and marks active ones
    /// `env_stale` so the next harness process reads updated settings/secrets
    /// without interrupting an active turn.
    pub(super) fn mark_instance_slots_stale(&mut self, instance_id: &str, log: &mut Log) {
        self.harnesses.forget_held_configs(Some(instance_id));
        for key in self.harnesses.keys() {
            let affects = self.harnesses.instance_of(&key) == Some(instance_id);
            if !affects {
                continue;
            }
            if !self.slot_has_active_work(&key) {
                let thread_id = key.thread_id().map(str::to_string);
                self.stop_harness_slot(&key, "after harness settings changed", log);
                if let Some(thread_id) = thread_id {
                    let broadcasts = self.recover_recorded_thread(&thread_id, log);
                    self.defer_broadcasts(broadcasts);
                }
            } else if let Some(slot) = self.harnesses.slots.get_mut(&key) {
                slot.env_stale = true;
            }
        }
    }

    /// Stops any idle harness slots for `instance_id` and marks active ones
    /// stale, and their free hosted Models with them, after that setting
    /// changed.
    pub(super) fn mark_instance_slots_free_models_stale(&mut self, instance_id: &str, log: &mut Log) {
        self.harnesses.forget_held_configs(Some(instance_id));
        for key in self.harnesses.keys() {
            let matches_inst = self.harnesses.instance_of(&key) == Some(instance_id);
            if !matches_inst {
                continue;
            }
            if !self.slot_has_active_work(&key) {
                let thread_id = key.thread_id().map(str::to_string);
                self.stop_harness_slot(&key, "after free hosted Models setting changed", log);
                if let Some(thread_id) = thread_id {
                    let broadcasts = self.recover_recorded_thread(&thread_id, log);
                    self.defer_broadcasts(broadcasts);
                }
            } else if let Some(slot) = self.harnesses.slots.get_mut(&key) {
                slot.env_stale = true;
                slot.free_models_stale = true;
            }
        }
    }

    /// Takes a harness out of its slot and ends every process under it. The
    /// harness instance it ran is returned, when the slot held one.
    pub(super) fn kill_slot(&mut self, key: &HarnessKey, why: &str, log: &mut Log) -> Option<String> {
        self.forget_hold(key);
        self.kill_departures_of(key, log);
        self.park_pending_fork_discard(key);
        let keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        if let Some(slot) = self.remove_harness_slot(key) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            slot.harness.kill_tree(&keep);
            if let Some(tid) = key.thread_id() {
                self.cgroups.kill_thread_group(tid, &keep);
            }
            let who = self.harness_label(key, Some(&inst_id), pid);
            let _ = log.write(
                Event::Harness,
                &format!("stopped {who} and every process under it: {why}"),
            );
            stopped_instance = Some(inst_id);
        } else if let Some(tid) = key.thread_id() {
            self.cgroups.kill_thread_group(tid, &keep);
        }
        if stopped_instance.is_some() {
            self.recheck_deferred_fork_discards();
        }
        stopped_instance
    }

    /// Ends a thread's harness, when it has one or holds one to start, and
    /// every process in the thread's group. The harness instance it ran or
    /// was to run is returned, when there was one.
    pub(super) fn end_thread_slot(&mut self, thread_id: &str, reason: &str, log: &mut Log) -> Option<String> {
        let key = HarnessKey::Thread(thread_id.to_string());
        self.kill_departures_of(&key, log);
        self.park_pending_fork_discard(&key);
        let keep = self.active_harness_pids(Some(&key));
        let mut stopped_instance = None;
        if let Some(slot) = self.remove_harness_slot(&key) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            slot.harness.kill_tree(&keep);
            let who = self.harness_label(&key, Some(&inst_id), pid);
            let _ = log.write(Event::Harness, &format!("stopped {who} {reason}"));
            stopped_instance = Some(inst_id);
        }
        self.cancel_thread_socket_request(thread_id);
        if let Some(Held::Start { instance_id, .. }) = self.harnesses.held.remove(thread_id) {
            stopped_instance.get_or_insert(instance_id);
        }
        self.cgroups.kill_thread_group(thread_id, &keep);
        if stopped_instance.is_none() {
            self.mcp.remove_harness(&key);
        }
        if stopped_instance.is_some() {
            self.recheck_deferred_fork_discards();
        }
        stopped_instance
    }

    /// Takes a harness that exited out of its slot and ends what is left
    /// under it. The harness instance it ran is returned, when the slot held
    /// one, with what the harness wrote outside its protocol.
    pub(super) fn reap_exited_slot(
        &mut self,
        key: &HarnessKey,
        log: &mut Log,
    ) -> (Option<String>, Option<OffProtocol>) {
        self.forget_hold(key);
        self.kill_departures_of(key, log);
        self.park_pending_fork_discard(key);
        let keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        let mut off_protocol = None;
        if let Some(slot) = self.remove_harness_slot(key) {
            let pid = slot.harness.pid();
            let fault = slot.harness.fault();
            let tail = slot.harness.off_protocol();
            let inst_id = slot.instance_id;
            slot.harness.kill_tree(&keep);
            if let Some(tid) = key.thread_id() {
                self.cgroups.kill_thread_group(tid, &keep);
            }
            off_protocol = tail.and_then(OffProtocolTail::collect);
            let who = self.harness_label(key, Some(&inst_id), pid);
            let mut what = match fault {
                Some(fault) => format!("{who} was stopped: it {fault}"),
                None => format!("{who} exited unexpectedly"),
            };
            if let Some(said) = &off_protocol {
                let _ = write!(what, ", having written {} bytes outside its protocol", said.bytes);
            }
            let _ = log.write(Event::Harness, &what);
            stopped_instance = Some(inst_id);
        } else if let Some(tid) = key.thread_id() {
            self.cgroups.kill_thread_group(tid, &keep);
        }
        if stopped_instance.is_some() {
            self.recheck_deferred_fork_discards();
        }
        (stopped_instance, off_protocol)
    }

    fn cleanup_slot_ephemeral(&mut self, key: &HarnessKey, instance_id: Option<&str>) {
        self.mcp.remove_harness(key);
        self.discovery.lose_live_list_for(key);
        match key {
            HarnessKey::Thread(tid) => {
                self.record().harness_stopped(tid);
                self.catalog.forget_session_folder(tid);
                self.drop_thread_capture_sessions(tid);
                self.discovery.clear_history_load_for(tid);
            }
            HarnessKey::Probe(inst_id) => {
                self.catalog.probe_harness_gone(inst_id);
            }
            HarnessKey::Title(_) => {}
        }
        if let Some(inst_id) = instance_id
            && !self.harnesses.slots.values().any(|s| s.instance_id == inst_id)
        {
            self.catalog.clear_on_all_harnesses_stopped_for(inst_id);
        }
        if self.harnesses.slots.is_empty() {
            self.catalog.clear_thread_ephemeral_on_all_stopped();
        }
    }

    /// Forgets what Lever kept of a harness that is gone, and fails each
    /// request that waited on its answer.
    pub(super) fn forget_gone_slot(
        &mut self,
        key: &HarnessKey,
        instance_id: Option<&str>,
        why: &str,
    ) -> Vec<PeerReply> {
        self.cleanup_slot_ephemeral(key, instance_id);
        let replies = self.fail_pending_peer_requests_for(key, why);
        if let Some(tid) = key.thread_id() {
            self.catalog.mode_settled(tid);
        }
        replies
    }

    pub(super) fn fail_pending_peer_requests_for(&mut self, key: &HarnessKey, message: &str) -> Vec<PeerReply> {
        let mut replies = Vec::new();
        self.record().deletes_failed(key, message, &mut replies);
        match key {
            HarnessKey::Thread(tid) => {
                self.catalog.fail_pending_for_thread(tid, message, &mut replies);
                self.discovery.fail_pending_for_thread(tid, message, &mut replies);
            }
            HarnessKey::Probe(inst_id) => {
                self.catalog.fail_pending_probe(inst_id, message, &mut replies);
            }
            HarnessKey::Title(_) => {}
        }
        replies
    }
}
