//! Harness slot management, spawn/fallback, idle timeout calculation, and exit cleanup.

mod limits;
mod processes;

use super::command_process::{ProcessId, ReportOpening, ReportedProcess};

use super::compaction::{Candidate, LiveContext, shows_usage};
use super::instance_resolve::LaunchSecrets;
use super::turns::CommandScope;
use super::wire::PeerReply;
use super::{HarnessKey, HarnessPollFd, Service};
use crate::departing::Ending;
use crate::harness::{
    Departing, Failure, Harness, HarnessCommand, HarnessConfig, HarnessEvent, HarnessLaunchOptions, HarnessSpawnError,
    LimitedSession, OffProtocol, OffProtocolTail, protected_harness_pid,
};
use crate::log::{Event, Log};
use crowbar_protocol::lever::WaitWire;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

/// Maximum idle time for the short-lived probe harness used for non-thread
/// catalog (`models`, `efforts`, `commands`) and idle-thread `delete` calls.
const MAX_PROBE_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const EARLIER_PROJECT_BUSY: &str =
    "Work is still running in the earlier project. Wait for it to finish or stop it first.";
const MAX_PENDING_ORPHAN_ARCHIVES: usize = 64;
const MAX_ORPHAN_ARCHIVE_ATTEMPTS: u8 = 4;
const ORPHAN_ARCHIVE_RETRY_BACKOFF: Duration = Duration::from_millis(100);

struct PendingOrphanArchive {
    instance_id: String,
    store_identity: String,
    kind: Option<crowbar_protocol::lever::HarnessKind>,
    session_id: String,
    not_before: Option<Instant>,
}

struct OrphanArchiveAttempt {
    instance_id: String,
    store_identity: String,
    session_id: String,
    attempts: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForkDiscardCheck {
    Allowed,
    Deferred,
    Refused,
}

struct ManagedHarness {
    shared_mcp_servers: Vec<crate::mcp::McpServerSpec>,
    processes: processes::Processes,
    limited: Option<LimitedSession>,
    limited_store: Option<String>,
    instance_id: String,
    harness: Box<dyn Harness>,
    generation: u64,
    idle_since: Option<Instant>,
    attachment_quiet_since: Option<Instant>,
    context: LiveContext,
    given: Option<super::turns::Given>,
    skills: Option<(String, crate::agent_home::Skills)>,
    goals_omitted_for: Option<String>,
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

impl ManagedHarness {
    fn process_owners(&self) -> crate::cgroup::ProcessOwners {
        crate::cgroup::ProcessOwners {
            harness: self.harness.pid().zip(self.harness.start_time()),
            terminal: self.harness.terminal_helper(),
            first_prompt: self.processes.first_prompt(),
            commands: self.processes.command_owners(),
        }
    }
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

enum RetiredWork {
    None,
    Unverified,
    Commands,
    Recheck(Vec<(u32, u64)>),
}

struct RetiredStop {
    thread: String,
    next: Option<Instant>,
    delay: Duration,
}

pub(super) struct ProjectDrain {
    next: Instant,
    deadline: Option<Instant>,
}

impl ProjectDrain {
    fn waiting(&mut self, now: Instant, occupied: impl FnOnce() -> bool) -> bool {
        if now < self.next {
            return true;
        }
        let deadline = *self.deadline.get_or_insert(now + Duration::from_secs(1));
        if now >= deadline || !occupied() {
            return false;
        }
        self.next = (now + Duration::from_millis(50)).min(deadline);
        true
    }
}

pub(super) enum Held {
    /// Start a harness of the instance in the thread's slot.
    Start {
        instance_id: String,
        config: Option<HarnessConfig>,
        drain: Option<ProjectDrain>,
    },
    /// Open the thread's session for its turn, on the harness in its slot.
    Session,
    /// Wait for the slot's in-flight background archive to finish, or start
    /// a replacement harness of `instance_id` if it exits before answering.
    BackgroundArchive {
        instance_id: String,
        config: Option<HarnessConfig>,
    },
}

/// A stopped harness that has ended, and how.
pub(super) struct Departed {
    pub(super) key: HarnessKey,
    pub(super) instance_id: String,
    pub(super) pid: u32,
    pub(super) ending: Ending,
}

/// What a harness that exited left behind.
pub(super) struct Reaped {
    /// The harness instance it ran, when it held a slot.
    pub(super) instance: Option<String>,
    pub(super) off_protocol: Option<OffProtocol>,
    /// Whether it exited without Lever giving up on it first.
    pub(super) by_itself: bool,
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
    #[cfg(any(test, feature = "test-support"))]
    lost_connection_for_test: Option<HarnessKey>,
    session_clock: super::later::SessionClock,
    departures: Vec<Departure>,
    held_kills: Vec<crate::sys::HeldTree>,
    retired_stops: BTreeMap<(u32, u64), RetiredStop>,
    held: BTreeMap<String, Held>,
    disputed_sessions: HashSet<(String, String)>,
    pending_orphan_archives: Vec<PendingOrphanArchive>,
    orphan_archive_attempts: Vec<OrphanArchiveAttempt>,
}

impl HarnessSlots {
    fn keep_for_kill(&self, mut active: Vec<u32>, leader: u32) -> Vec<u32> {
        if self.departures.iter().any(|d| d.process.pid() == leader) {
            active.retain(|&pid| pid != leader);
        }
        active
    }

    pub(super) fn rechecking_stops(&self) -> bool {
        !self.retired_stops.is_empty()
    }

    /// The instance and the folder of a harness that runs a limited session.
    pub(super) fn limited_folder(&self, thread: &str) -> Option<(&str, &str)> {
        let slot = self.slots.get(&HarnessKey::Thread(thread.into()))?;
        Some((&slot.instance_id, &slot.limited.as_ref()?.cwd))
    }

    pub(super) fn context_mut(&mut self, key: &HarnessKey) -> Option<&mut LiveContext> {
        self.slots.get_mut(key).map(|slot| &mut slot.context)
    }

    pub(super) fn given_mut(&mut self, thread: &str) -> Option<&mut Option<super::turns::Given>> {
        self.slots
            .get_mut(&HarnessKey::Thread(thread.into()))
            .map(|slot| &mut slot.given)
    }

    pub(super) fn set_skills(&mut self, thread: &str, session: &str, skills: crate::agent_home::Skills) {
        if let Some(slot) = self.slots.get_mut(&HarnessKey::Thread(thread.into())) {
            slot.skills = (!skills.is_empty()).then(|| (session.into(), skills));
        }
    }

    pub(super) fn context(&self, key: &HarnessKey) -> Option<&LiveContext> {
        self.slots.get(key).map(|slot| &slot.context)
    }

    pub(super) fn compaction_waits(&self, now: Instant) -> impl Iterator<Item = (&HarnessKey, Duration)> {
        self.slots.iter().filter_map(move |(key, slot)| {
            if slot.harness.has_background_archive() {
                return None;
            }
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

    pub(super) fn session_wait(&self, key: &HarnessKey) -> Option<Arc<WaitWire>> {
        let thread = key.thread_id()?;
        self.harness(key)?.session_wait().filter(|wait| wait.thread == thread)
    }

    /// The harness in a slot, for the caller to send to or read from.
    pub(super) fn harness_mut(&mut self, key: &HarnessKey) -> Option<&mut Box<dyn Harness>> {
        self.slots.get_mut(key).map(|s| &mut s.harness)
    }

    /// The instance whose harness a slot holds.
    pub(super) fn instance_of(&self, key: &HarnessKey) -> Option<&str> {
        self.slots.get(key).map(|s| s.instance_id.as_str())
    }

    pub(super) fn current_harness(&self, key: &HarnessKey) -> Option<(&str, &dyn Harness)> {
        let slot = self.slots.get(key).filter(|s| s.limited.is_none() && !s.env_stale)?;
        Some((&slot.instance_id, slot.harness.as_ref()))
    }

    /// Whether a slot's harness started before a change of its settings, of
    /// the OS actions, or of Fulcrum's sockets, and is to be stopped once
    /// idle.
    pub(super) fn is_env_stale(&self, key: &HarnessKey) -> bool {
        self.slots.get(key).is_some_and(|s| s.env_stale)
    }

    pub(super) fn is_free_models_stale(&self, key: &HarnessKey) -> bool {
        self.slots.get(key).is_some_and(|s| s.free_models_stale)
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
            .any(|s| s.instance_id == instance_id && s.limited.is_none() && s.harness.capabilities().supports_modes)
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
                        && s.limited.is_none()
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

    pub(super) fn ends_its_own_turns(&self, thread_id: &str) -> bool {
        self.harness(&HarnessKey::Thread(thread_id.to_string()))
            .is_some_and(|h| h.capabilities().ends_its_own_turns)
    }

    /// How long each harness still has to end a turn of its own that Lever
    /// abandoned.
    pub(super) fn abandoned_turn_waits(&self, stop_timeout: Duration) -> impl Iterator<Item = (&HarnessKey, Duration)> {
        self.slots.iter().filter_map(move |(key, slot)| {
            let since = slot.harness.own_turn_abandoned()?;
            Some((key, stop_timeout.saturating_sub(since.elapsed())))
        })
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
                slot.attachment_quiet_since = None;
            }
        }
    }

    pub(super) fn hold_for_attachment(&mut self, key: &HarnessKey) {
        if let Some(slot) = self.slots.get_mut(key) {
            let idle = slot.idle_since.take();
            slot.attachment_quiet_since
                .get_or_insert_with(|| idle.unwrap_or_else(Instant::now));
        }
    }

    pub(super) fn quiet_for(&self, key: &HarnessKey) -> Option<Duration> {
        let slot = self.slots.get(key)?;
        Some(slot.attachment_quiet_since.or(slot.idle_since)?.elapsed())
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

    pub(super) fn held_starts(&self) -> impl Iterator<Item = (&str, Option<Instant>)> {
        self.held.iter().filter_map(|(tid, held)| {
            let Held::Start { drain, .. } = held else { return None };
            (!self.departing(tid)).then(|| (tid.as_str(), drain.as_ref().map(|d| d.next)))
        })
    }

    pub(super) fn take_released(
        &mut self,
        groups: &crate::cgroup::CgroupManager,
        ready: impl Fn(&str) -> bool,
    ) -> Vec<(String, Held)> {
        let now = Instant::now();
        let mut released = Vec::new();
        let mut still = BTreeMap::new();
        for (tid, mut held) in std::mem::take(&mut self.held) {
            let key = HarnessKey::Thread(tid.clone());
            let has_bg = self.harness(&key).is_some_and(Harness::has_background_archive);
            let is_departing = self.departing(&tid);
            match held {
                Held::BackgroundArchive { .. } => {
                    if !is_departing && !has_bg {
                        released.push((tid, held));
                    } else {
                        still.insert(tid, held);
                    }
                }
                Held::Session => {
                    if !is_departing && !has_bg && ready(&tid) {
                        released.push((tid, held));
                    } else if !is_departing && has_bg {
                        if let Some(instance_id) = self.instance_of(&key) {
                            still.insert(
                                tid,
                                Held::BackgroundArchive {
                                    instance_id: instance_id.to_string(),
                                    config: None,
                                },
                            );
                        } else {
                            still.insert(tid, held);
                        }
                    } else {
                        still.insert(tid, held);
                    }
                }
                Held::Start { ref mut drain, .. } => {
                    if is_departing
                        || drain
                            .as_mut()
                            .is_some_and(|d| d.waiting(now, || groups.group_draining(&tid)))
                    {
                        still.insert(tid, held);
                        continue;
                    }
                    if ready(&tid) {
                        released.push((tid, held));
                    } else {
                        still.insert(tid, held);
                    }
                }
            }
        }
        self.held = still;
        released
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
            .filter_map(|(_, s)| protected_harness_pid(s.harness.as_ref()))
            .chain(
                self.held_kills
                    .iter()
                    .filter(|tree| !crate::sys::identity_ended(tree.root, tree.started))
                    .map(|tree| tree.root),
            )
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
                ..
            }
            | Held::BackgroundArchive {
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
    pub(super) fn finish_stop_harvest(&mut self) {
        self.harnesses.retired_stops.retain(|_, stop| stop.next.is_some());
    }

    fn rechecking_groups(&self, thread: &str) -> impl Iterator<Item = (u32, u64)> {
        self.harnesses.retired_stops.iter().filter_map(move |(&group, stop)| {
            (stop.thread == thread && self.cgroups.tracks_fallback(thread, group)).then_some(group)
        })
    }

    pub(super) fn stopping_member(&self, thread: &str, member: crate::sys::GroupMember) -> bool {
        self.cgroups.ending_member(thread, member)
            || self
                .rechecking_groups(thread)
                .any(|group| self.cgroups.member_of(member, group).unwrap_or(false))
    }

    pub(super) fn wait_processes(
        &self,
        thread: &str,
        harness: Option<u32>,
        others: &[u32],
    ) -> (Vec<u32>, HashSet<u32>) {
        let mut stopping = HashSet::new();
        let pids = self
            .cgroups
            .thread_children(thread, harness, others, |pid, group, started| {
                if self
                    .harnesses
                    .retired_stops
                    .get(&(group, started))
                    .is_some_and(|stop| stop.thread == thread)
                    || self.cgroups.ending_group(thread, group, started)
                {
                    stopping.insert(pid);
                }
            });
        if self.harnesses.rechecking_stops() || self.cgroups.ending_processes() {
            for &pid in &pids {
                if !stopping.contains(&pid) && self.stopping_process(thread, pid) {
                    stopping.insert(pid);
                }
            }
        }
        (pids, stopping)
    }

    pub(super) fn stopping_process(&self, thread: &str, pid: u32) -> bool {
        if !self.harnesses.rechecking_stops() && !self.cgroups.ending_processes() {
            return false;
        }
        let mut next = crate::sys::LiveProcess::read(pid);
        if next.is_none() {
            if self
                .rechecking_groups(thread)
                .any(|group| self.cgroups.member_including_zombie(pid, group))
                || self.cgroups.ending_pid(thread, pid)
            {
                return true;
            }
            next = crate::sys::LiveProcess::verified_parent_of_exit(pid);
        }
        for _ in 0..64 {
            let Some(process) = next else {
                return false;
            };
            if self.stopping_member(thread, process.member()) {
                return true;
            }
            if process.parent <= 1 || process.parent == std::process::id() {
                return false;
            }
            next = process.verified_parent();
        }
        false
    }

    pub(super) fn set_session_clock(&mut self, clock: super::later::SessionClock) {
        self.harnesses.session_clock = clock;
    }

    pub(super) fn session_wait_event(&self, wait: &WaitWire, state: &str) -> super::wire::Broadcast {
        self.harnesses.session_clock.event(wait, state)
    }

    pub(super) fn end_session_wait(&mut self, thread: &str) {
        if let Some(wait) = self.session_wait(thread) {
            self.defer_broadcast(self.session_wait_event(&wait, "ended"));
        }
    }

    fn remove_harness_slot(&mut self, key: &HarnessKey, log: &mut Log) -> Option<ManagedHarness> {
        if let Some(thread) = key.thread_id() {
            self.end_session_wait(thread);
        }
        let mut slot = self.harnesses.slots.remove(key)?;
        if let Some(thread) = key.thread_id()
            && let Some(session) = slot.harness.scheduled_session()
            && let Err(error) = self.record().retire_scheduled_session(thread, session)
        {
            super::wire::store_failed(log, &error);
        }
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

    pub(super) fn ordinary_slot(&self, thread: &str) -> Option<&str> {
        let slot = self.harnesses.slots.get(&HarnessKey::Thread(thread.into()))?;
        (slot.limited.is_none() && !slot.env_stale && slot.kill_wanted.is_none()).then_some(slot.instance_id.as_str())
    }

    pub(super) fn personal_skill(&self, thread: &str, caller: &str, name: &str) -> Option<&crate::agent_home::Skill> {
        let slot = self.harnesses.slots.get(&HarnessKey::Thread(thread.into()))?;
        let (session, skills) = slot.skills.as_ref()?;
        if caller != session || slot.harness.session_for_thread(thread)? != caller {
            return None;
        }
        skills.get(name)
    }

    pub(super) fn first_goal_omission(&mut self, thread: &str, session: &str) -> bool {
        let Some(slot) = self.harnesses.slots.get_mut(&HarnessKey::Thread(thread.into())) else {
            return false;
        };
        if slot.goals_omitted_for.as_deref() == Some(session) {
            return false;
        }
        slot.goals_omitted_for = Some(session.to_owned());
        true
    }

    pub(super) fn offers_main_tools(&self, thread: &str) -> bool {
        self.ordinary_slot(thread)
            .and_then(|instance| self.instance_config(instance))
            .is_some_and(|config| config.enabled && crate::factory::describe(config.kind).identifies_task_caller)
            && self
                .thread_harness(thread)
                .is_some_and(|h| h.task_calls_ready() == std::task::Poll::Ready(true))
            && matches!(self.recorded().read_only_thread(thread), Ok(None))
    }

    pub(super) fn task_slot(&self, thread: &str) -> Option<&str> {
        self.ordinary_slot(thread).or_else(|| match self.limited_slot(thread)? {
            (instance, session, false)
                if session.delegates
                    && self.recorded().limited_session(thread, instance).ok()?.as_ref() == Some(session) =>
            {
                Some(instance)
            }
            _ => None,
        })
    }

    pub(super) fn mcp_servers_for_thread(&mut self, thread_id: &str) -> Vec<crate::mcp::McpServerSpec> {
        let permissions = match self.limited_slot(thread_id) {
            Some((_, session, false)) if !session.tools().is_empty() => Vec::new(),
            Some(_) => return Vec::new(),
            None => self.actions.permission_specs(),
        };
        let mut servers = self.mcp.servers_for_thread(thread_id, permissions);
        if !servers.is_empty()
            && let Some(slot) = self.harnesses.slots.get(&HarnessKey::Thread(thread_id.into()))
            && slot.limited.is_none()
        {
            servers.extend_from_slice(&slot.shared_mcp_servers);
        }
        servers
    }

    pub(super) fn limited_slot(&self, thread: &str) -> Option<(&str, &LimitedSession, bool)> {
        let slot = self.harnesses.slots.get(&HarnessKey::Thread(thread.into()))?;
        Some((
            &slot.instance_id,
            slot.limited.as_ref()?,
            slot.env_stale || slot.kill_wanted.is_some(),
        ))
    }

    pub(super) fn session_store_key(&self, key: &HarnessKey) -> Option<&str> {
        let slot = self.harnesses.slots.get(key)?;
        slot.harness
            .session_continuation_key()
            .or(slot.limited_store.as_deref())
    }

    pub(super) fn history_caller(
        &self,
        thread: &str,
        auth: &str,
        token: &str,
        session: &str,
        is_subagent: bool,
    ) -> Option<(u64, Option<String>)> {
        self.current_bridge_session(thread, auth, token, session, is_subagent)?;
        self.recorded().history_turn(thread, session, is_subagent)
    }

    pub(super) fn current_bridge_session(
        &self,
        thread: &str,
        auth: &str,
        token: &str,
        session: &str,
        is_subagent: bool,
    ) -> Option<()> {
        let key = HarnessKey::Thread(thread.into());
        let slot = self.harnesses.slots.get(&key)?;
        let harness = &slot.harness;
        if slot.limited.is_some()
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
        Some(())
    }

    pub(super) fn session_wait(&self, thread: &str) -> Option<Arc<WaitWire>> {
        self.harnesses.session_wait(&HarnessKey::Thread(thread.into()))
    }

    pub(super) fn session_waits(&self) -> impl Iterator<Item = Arc<WaitWire>> + '_ {
        self.harnesses
            .slots
            .keys()
            .filter_map(|key| self.harnesses.session_wait(key))
    }

    pub(super) fn thread_harness(&self, thread_id: &str) -> Option<&dyn Harness> {
        self.harnesses.harness(&HarnessKey::Thread(thread_id.to_string()))
    }

    pub(super) fn thread_harness_mut(&mut self, thread_id: &str) -> Option<&mut Box<dyn Harness>> {
        self.harnesses.harness_mut(&HarnessKey::Thread(thread_id.to_string()))
    }

    pub(super) fn invalidate_access_probe(&mut self, instance_id: &str, log: &mut Log) {
        let key = HarnessKey::Probe(instance_id.into());
        if self.slot_has_active_work(&key) {
            if let Some(slot) = self.harnesses.slots.get_mut(&key) {
                slot.env_stale = true;
            }
        } else if self.probe_harness(instance_id).is_some() {
            self.stop_harness_slot(&key, "to check access", log);
        }
    }

    pub(super) fn probe_harness(&self, instance_id: &str) -> Option<&dyn Harness> {
        self.harnesses.harness(&HarnessKey::Probe(instance_id.to_string()))
    }

    pub(super) fn probe_harness_mut(&mut self, instance_id: &str) -> Option<&mut Box<dyn Harness>> {
        self.harnesses.harness_mut(&HarnessKey::Probe(instance_id.to_string()))
    }

    /// Why Lever cannot tell this instance's main agent from its helpers, if it
    /// cannot. The thread's harness answers for itself once it has started, and the
    /// version until then.
    pub(super) fn callers_unknown(
        &self,
        thread: Option<&str>,
        instance: &crowbar_protocol::lever::HarnessInstanceConfig,
    ) -> Option<&'static str> {
        if !crate::factory::describe(instance.kind).identifies_task_caller {
            return Some("This thread’s harness cannot delegate tasks through Lever.");
        }
        let running = thread
            .filter(|thread| self.ordinary_slot(thread) == Some(instance.id.as_str()))
            .and_then(|thread| self.thread_harness(thread))
            .filter(|harness| harness.is_initialized());
        match running {
            Some(harness) => harness.callers_unknown(),
            None => crate::factory::callers_unknown(instance.kind, self.instance_status(instance).version.as_deref()),
        }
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
            || (self.slot_is_stale(key) && !self.slot_busy_or_checking(key))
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

    fn check_fork_discard_with_db(
        &self,
        key: &HarnessKey,
        session_id: &str,
        db_known: Option<&[String]>,
    ) -> ForkDiscardCheck {
        let Some(harness) = self.harnesses.harness(key) else {
            return ForkDiscardCheck::Refused;
        };
        let Some(db_known) = db_known else {
            return ForkDiscardCheck::Deferred;
        };
        let collides = db_known
            .iter()
            .map(String::as_str)
            .chain(self.harnesses.all_disputed_sessions())
            .any(|owned| harness.same_session_id(session_id, owned))
            || self
                .harnesses
                .own_session_ids_except(Some(key))
                .any(|owned| harness.same_session_id(session_id, &owned));
        if collides {
            ForkDiscardCheck::Refused
        } else {
            ForkDiscardCheck::Allowed
        }
    }

    fn check_fork_discard_for_slot(&self, key: &HarnessKey, session_id: &str) -> ForkDiscardCheck {
        if !self.harnesses.holds(key) {
            return ForkDiscardCheck::Refused;
        }
        if self.has_competing_unresolved_session_open(key) {
            return ForkDiscardCheck::Deferred;
        }
        let db_known = self
            .recorded()
            .all_known_sessions()
            .map(|set| set.into_iter().collect::<Vec<_>>());
        self.check_fork_discard_with_db(key, session_id, db_known.as_deref())
    }

    fn park_orphan_archive(&mut self, key: &HarnessKey, session_id: &str) {
        self.park_orphan_archive_with_backoff(key, session_id, None, None);
    }

    fn park_orphan_archive_with_backoff(
        &mut self,
        key: &HarnessKey,
        session_id: &str,
        backoff: Option<Duration>,
        log: Option<&mut Log>,
    ) {
        let Some(slot) = self.harnesses.slots.get(key) else {
            return;
        };
        if slot
            .limited_store
            .as_deref()
            .is_some_and(crate::factory::private_limited_store)
        {
            return;
        }
        let Some(store_identity) = slot.harness.store_identity().map(str::to_string) else {
            return;
        };
        let instance_id = slot.instance_id.clone();
        let pid = slot.harness.pid();
        let kind = self.slot_kind(key);
        let attempts = self
            .harnesses
            .orphan_archive_attempts
            .iter()
            .find(|entry| {
                entry.instance_id == instance_id
                    && entry.store_identity == store_identity
                    && slot.harness.same_session_id(&entry.session_id, session_id)
            })
            .map_or(0, |entry| entry.attempts);
        if attempts >= MAX_ORPHAN_ARCHIVE_ATTEMPTS {
            if let Some(log) = log {
                let _ = log.write(
                    Event::Harness,
                    &format!(
                        "giving up archiving orphan session {session_id} on {instance_id} after {attempts} attempts"
                    ),
                );
            }
            return;
        }
        let duplicate = self.harnesses.pending_orphan_archives.iter().any(|entry| {
            entry.instance_id == instance_id
                && entry.store_identity == store_identity
                && slot.harness.same_session_id(&entry.session_id, session_id)
        });
        if duplicate {
            return;
        }
        if self.harnesses.pending_orphan_archives.len() >= MAX_PENDING_ORPHAN_ARCHIVES {
            self.harnesses.pending_orphan_archives.remove(0);
        }
        let not_before = backoff
            .or((attempts > 0).then_some(ORPHAN_ARCHIVE_RETRY_BACKOFF))
            .map(|delay| Instant::now() + delay);
        self.harnesses.pending_orphan_archives.push(PendingOrphanArchive {
            instance_id: instance_id.clone(),
            store_identity,
            kind,
            session_id: session_id.to_string(),
            not_before,
        });
        if backoff.is_some()
            && let Some(log) = log
        {
            let who = self.harness_label(key, Some(&instance_id), pid);
            let _ = log.write(
                Event::Harness,
                &format!("{who} did not finish archiving orphan session {session_id}; scheduling retry"),
            );
        }
    }

    fn note_orphan_archive_attempt(
        &mut self,
        target_key: &HarnessKey,
        instance_id: &str,
        store_identity: &str,
        session_id: &str,
    ) {
        let existing = self.harnesses.harness(target_key).and_then(|harness| {
            self.harnesses.orphan_archive_attempts.iter().position(|entry| {
                entry.instance_id == instance_id
                    && entry.store_identity == store_identity
                    && harness.same_session_id(&entry.session_id, session_id)
            })
        });
        if let Some(index) = existing {
            self.harnesses.orphan_archive_attempts[index].attempts =
                self.harnesses.orphan_archive_attempts[index].attempts.saturating_add(1);
        } else {
            if self.harnesses.orphan_archive_attempts.len() >= MAX_PENDING_ORPHAN_ARCHIVES {
                self.harnesses.orphan_archive_attempts.remove(0);
            }
            self.harnesses.orphan_archive_attempts.push(OrphanArchiveAttempt {
                instance_id: instance_id.to_string(),
                store_identity: store_identity.to_string(),
                session_id: session_id.to_string(),
                attempts: 1,
            });
        }
    }

    pub(super) fn next_orphan_archive_wait(&self) -> Option<Duration> {
        let now = Instant::now();
        self.harnesses
            .pending_orphan_archives
            .iter()
            .filter_map(|entry| {
                let not_before = entry.not_before?;
                if self.has_unresolved_session_open_for_kind(None, entry.kind) {
                    return None;
                }
                if self
                    .orphan_archive_targets(&entry.instance_id, &entry.store_identity)
                    .is_empty()
                {
                    return None;
                }
                Some(not_before.saturating_duration_since(now))
            })
            .min()
    }

    pub(super) fn collect_abandoned_fork_archives(&mut self, log: &mut Log) {
        for key in self.harnesses.keys() {
            let abandoned = self
                .harnesses
                .harness_mut(&key)
                .map_or_default(|h| h.take_abandoned_fork_archives());
            if !abandoned.is_empty() {
                self.park_fork_discard_candidates(&key, abandoned, Some(ORPHAN_ARCHIVE_RETRY_BACKOFF), Some(log));
            }
        }
    }

    fn has_live_slot_for_store(&self, instance_id: &str, store_identity: &str) -> bool {
        self.harnesses.slots.iter().any(|(key, slot)| {
            matches!(key, HarnessKey::Thread(_))
                && slot.instance_id == instance_id
                && slot.kill_wanted.is_none()
                && slot.harness.store_identity() == Some(store_identity)
                && !slot
                    .limited_store
                    .as_deref()
                    .is_some_and(crate::factory::private_limited_store)
        })
    }

    fn orphan_archive_targets(&self, instance_id: &str, store_identity: &str) -> Vec<HarnessKey> {
        let eligible = |key: &HarnessKey, slot: &ManagedHarness| {
            matches!(key, HarnessKey::Thread(_))
                && slot.instance_id == instance_id
                && slot.kill_wanted.is_none()
                && slot.harness.is_initialized()
                && slot.harness.store_identity() == Some(store_identity)
                && !self.slot_has_active_work(key)
                && !slot.harness.wants_write()
                && !slot.harness.opening_session()
                && !slot.harness.probing_models()
                && !slot.harness.has_background_archive()
                && !slot
                    .limited_store
                    .as_deref()
                    .is_some_and(crate::factory::private_limited_store)
        };
        let mut keys = Vec::new();
        for (prefer_fresh, prefer_ordinary) in [(true, true), (true, false), (false, true), (false, false)] {
            keys.extend(
                self.harnesses
                    .slots
                    .iter()
                    .filter(|(key, slot)| {
                        eligible(key, slot)
                            && (!slot.env_stale == prefer_fresh)
                            && (slot.limited.is_none() == prefer_ordinary)
                    })
                    .map(|(key, _)| key.clone()),
            );
        }
        keys
    }

    pub(super) fn drain_pending_orphan_archives(&mut self) {
        self.drain_pending_orphan_archives_with(|service| service.known_sessions_for_fork_excluding(None));
    }

    fn drain_pending_orphan_archives_with(&mut self, load_known: impl FnOnce(&Self) -> Option<Vec<String>>) {
        if self.harnesses.pending_orphan_archives.is_empty() {
            return;
        }
        let now = Instant::now();
        let pending = std::mem::take(&mut self.harnesses.pending_orphan_archives);
        let mut remaining = Vec::with_capacity(pending.len());
        let mut ready: Vec<(PendingOrphanArchive, Vec<HarnessKey>)> = Vec::new();
        for mut entry in pending {
            if !self.has_live_slot_for_store(&entry.instance_id, &entry.store_identity)
                && self.continuation_key_for_instance(&entry.instance_id).as_deref()
                    != Some(entry.store_identity.as_str())
            {
                continue;
            }
            if entry.not_before.is_some_and(|at| now < at) {
                remaining.push(entry);
                continue;
            }
            entry.not_before = None;
            if self.has_unresolved_session_open_for_kind(None, entry.kind) {
                remaining.push(entry);
                continue;
            }
            let targets = self.orphan_archive_targets(&entry.instance_id, &entry.store_identity);
            if targets.is_empty() {
                remaining.push(entry);
                continue;
            }
            ready.push((entry, targets));
        }
        if !ready.is_empty() {
            if let Some(mut known) = load_known(self) {
                for (entry, targets) in ready {
                    let colliding = self.harnesses.harness(&targets[0]).is_none_or(|harness| {
                        known
                            .iter()
                            .any(|owned| harness.same_session_id(&entry.session_id, owned))
                    });
                    if colliding {
                        continue;
                    }
                    let dispatched_to = targets.iter().find(|target_key| {
                        self.harnesses
                            .harness_mut(target_key)
                            .is_some_and(|harness| harness.archive_orphan_session(&entry.session_id))
                    });
                    if let Some(target_key) = dispatched_to {
                        self.clear_idle_since(target_key);
                        self.note_orphan_archive_attempt(
                            target_key,
                            &entry.instance_id,
                            &entry.store_identity,
                            &entry.session_id,
                        );
                        known.push(entry.session_id);
                    } else {
                        remaining.push(entry);
                    }
                }
            } else {
                for (entry, _) in ready {
                    remaining.push(entry);
                }
            }
        }
        self.harnesses.pending_orphan_archives = remaining;
    }

    fn resolve_allowed_fork_discard(&mut self, key: &HarnessKey, session_id: &str) {
        let still_pending = if let Some(harness) = self.harnesses.harness_mut(key) {
            harness.resolve_fork_discard(session_id, true);
            harness.pending_fork_discard() == Some(session_id)
        } else {
            false
        };
        if still_pending {
            self.park_orphan_archive(key, session_id);
            if let Some(harness) = self.harnesses.harness_mut(key) {
                harness.resolve_fork_discard(session_id, false);
            }
        }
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
                self.resolve_allowed_fork_discard(key, session_id);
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
        self.recheck_deferred_fork_discards_with(|service| {
            service
                .recorded()
                .all_known_sessions()
                .map(|set| set.into_iter().collect())
        });
        self.drain_pending_orphan_archives();
    }

    fn recheck_deferred_fork_discards_with(&mut self, load_known: impl FnOnce(&Self) -> Option<Vec<String>>) {
        let mut eligible = Vec::new();
        for (key, session_id) in self.harnesses.deferred_fork_discards() {
            if self.harnesses.harness(&key).and_then(Harness::pending_fork_discard) != Some(session_id.as_str()) {
                self.harnesses.clear_deferred_fork_discard(&key);
                continue;
            }
            if self.has_competing_unresolved_session_open(&key) {
                continue;
            }
            eligible.push((key, session_id));
        }
        if eligible.is_empty() {
            return;
        }
        let db_known = load_known(self);
        for (key, session_id) in eligible {
            if self.harnesses.harness(&key).and_then(Harness::pending_fork_discard) != Some(session_id.as_str()) {
                self.harnesses.clear_deferred_fork_discard(&key);
                continue;
            }
            match self.check_fork_discard_with_db(&key, &session_id, db_known.as_deref()) {
                ForkDiscardCheck::Deferred => {}
                ForkDiscardCheck::Allowed => {
                    self.harnesses.clear_deferred_fork_discard(&key);
                    self.resolve_allowed_fork_discard(&key, &session_id);
                }
                ForkDiscardCheck::Refused => {
                    self.harnesses.clear_deferred_fork_discard(&key);
                    if let Some(harness) = self.harnesses.harness_mut(&key) {
                        harness.resolve_fork_discard(&session_id, false);
                    }
                }
            }
        }
    }

    fn resolve_pending_fork_discard_for_stop(&mut self, key: &HarnessKey) {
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
                    self.resolve_allowed_fork_discard(key, &session_id);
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

    pub(super) fn park_and_clear_pending_fork_discards(&mut self, key: &HarnessKey) {
        self.park_pending_fork_discard(key, None);
        if let Some(harness) = self.harnesses.harness_mut(key) {
            harness.clear_deferred_fork_discards();
        }
    }

    pub(super) fn park_pending_fork_discard(&mut self, key: &HarnessKey, mut log: Option<&mut Log>) {
        let abandoned = self
            .harnesses
            .harness_mut(key)
            .map_or_default(|h| h.take_abandoned_fork_archives());
        if !abandoned.is_empty() {
            self.park_fork_discard_candidates(key, abandoned, Some(ORPHAN_ARCHIVE_RETRY_BACKOFF), log.as_deref_mut());
        }
        let mut candidates = self
            .harnesses
            .harness(key)
            .map_or_default(Harness::pending_fork_discards);
        self.append_deferred_fork_discard(key, &mut candidates);
        self.park_fork_discard_candidates(key, candidates, None, log);
    }

    fn park_pending_fork_discard_on_stop(&mut self, key: &HarnessKey, log: Option<&mut Log>) {
        let mut candidates = self
            .harnesses
            .harness(key)
            .map_or_default(Harness::pending_fork_discards_on_stop);
        self.append_deferred_fork_discard(key, &mut candidates);
        self.park_fork_discard_candidates(key, candidates, None, log);
    }

    fn append_deferred_fork_discard(&mut self, key: &HarnessKey, candidates: &mut Vec<String>) {
        let deferred = self.harnesses.take_deferred_fork_discard(key);
        if let Some(sid) = deferred
            && let Some(harness) = self.harnesses.harness(key)
            && !candidates
                .iter()
                .any(|existing| harness.same_session_id(existing, &sid))
        {
            candidates.push(sid);
        }
    }

    fn park_fork_discard_candidates(
        &mut self,
        key: &HarnessKey,
        candidates: Vec<String>,
        backoff: Option<Duration>,
        mut log: Option<&mut Log>,
    ) {
        if candidates.is_empty() || !self.harnesses.holds(key) {
            return;
        }
        if self.has_competing_unresolved_session_open(key) {
            for session_id in candidates {
                self.park_orphan_archive_with_backoff(key, &session_id, backoff, log.as_deref_mut());
            }
            return;
        }
        let db_known = self
            .recorded()
            .all_known_sessions()
            .map(|set| set.into_iter().collect::<Vec<_>>());
        for session_id in candidates {
            if matches!(
                self.check_fork_discard_with_db(key, &session_id, db_known.as_deref()),
                ForkDiscardCheck::Allowed | ForkDiscardCheck::Deferred
            ) {
                self.park_orphan_archive_with_backoff(key, &session_id, backoff, log.as_deref_mut());
            }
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
            .map(|meta| meta.session_owner().to_owned())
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

    pub(super) fn pending_compactions(&self) -> impl Iterator<Item = (&str, u64)> {
        self.harnesses.slots.iter().filter_map(|(key, slot)| {
            let turn = slot.context.pending_turn()?;
            slot.idle_since?;
            Some((key.thread_id()?, turn))
        })
    }

    pub(super) fn prevent_idle_compaction(&mut self, thread: &str) {
        if let Some(context) = self.harnesses.context_mut(&HarnessKey::Thread(thread.to_owned())) {
            context.take_candidate();
        }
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
            && self.limited_slot(thread).is_none())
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
                if self
                    .harnesses
                    .harness(&key)
                    .is_some_and(Harness::has_background_archive)
                {
                    return None;
                }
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

    pub(super) fn harness_ends_its_own_turns(&self, thread_id: &str) -> bool {
        self.harnesses.ends_its_own_turns(thread_id)
    }

    pub(super) fn activity_can_confirm_prompt(&self, thread: &str) -> bool {
        self.recorded().private_prompt_pending(thread) && !self.harness_ends_its_own_turns(thread)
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

    fn thread_processes(&mut self, thread: &str) -> Option<&mut processes::Processes> {
        let slot = self.harnesses.slots.get_mut(&HarnessKey::Thread(thread.into()))?;
        slot.harness.pid()?;
        Some(&mut slot.processes)
    }

    pub(super) fn begin_process_tracking(&mut self, thread: &str, turn: u64) {
        if let Some(processes) = self.thread_processes(thread) {
            processes.begin(turn);
        }
    }

    pub(super) fn await_report_processes(&mut self, thread: &str) {
        if let Some(processes) = self.thread_processes(thread) {
            processes.await_report();
        }
    }

    pub(super) fn pending_report_command(&mut self, thread: &str) -> Option<ReportOpening> {
        self.thread_processes(thread)?.pending_command()
    }

    pub(super) fn start_report_process(&mut self, thread: &str, mut opening: ReportOpening) -> Option<ReportOpening> {
        self.thread_processes(thread)?.start_report_command(&mut opening);
        Some(opening)
    }

    pub(super) fn forget_report_processes(&mut self, thread: &str) {
        if let Some(processes) = self.thread_processes(thread) {
            processes.forget_report();
        }
    }

    pub(super) fn track_held_report(&mut self, thread: &str, turn: u64, recovered: bool) {
        if let Some(processes) = self.thread_processes(thread) {
            processes.track_report(turn, recovered);
        }
    }

    pub(super) fn observe_command(
        &mut self,
        thread: &str,
        turn: u64,
        helper: Option<&str>,
        call: &str,
        fields: super::shares::ShareActFields<'_>,
    ) {
        use crowbar_protocol::lever::ActState;

        let begins = fields.kind == Some("command")
            && self
                .recorded()
                .command_owner(thread, call)
                .is_none_or(|(_, sub)| sub.as_deref() != helper);
        let ends = matches!(
            fields.state,
            Some(ActState::Done | ActState::Failed | ActState::Stopped)
        );
        if !begins && !ends {
            return;
        }
        let key = HarnessKey::Thread(thread.into());
        let Some(slot) = self.harnesses.slots.get_mut(&key) else {
            return;
        };
        let Some(pid) = slot.harness.pid() else { return };
        if begins {
            slot.processes.command(turn, helper);
            if fields.state == Some(&ActState::Working)
                && let Some(line) = slot.harness.terminal_command(call, fields.title, fields.detail)
            {
                slot.processes.terminal(pid, turn, helper, call, line);
            }
        }
        if ends {
            slot.processes.terminal_ended(call, turn);
        }
    }

    pub(super) fn finish_foreground_commands(&mut self, thread: &str, turn: u64, helper: Option<&str>) {
        let background = self.recorded().moved_command_calls(thread);
        if let Some(processes) = self.thread_processes(thread) {
            processes.finish_foreground(turn, helper, &background);
        }
    }

    pub(super) fn check_thread_processes(&mut self, thread: &str) {
        if let Some(processes) = self.thread_processes(thread) {
            processes.check();
        }
    }

    pub(super) fn note_deferred_process(&mut self, thread: &str, id: ProcessId, opening: Option<ReportOpening>) {
        if let Some(processes) = self.thread_processes(thread) {
            processes.note_report(id, opening);
        }
    }

    pub(super) fn watch_command(&mut self, thread: &str, call: String, report: impl Into<ReportedProcess>) {
        if let Some((turn, helper)) = self.recorded().command_owner(thread, &call)
            && let Some(processes) = self.thread_processes(thread)
        {
            processes.reported(call, report, processes::Owner { turn, helper });
        }
    }

    fn unclassified_child(&self, key: &HarnessKey, slot: &ManagedHarness) -> bool {
        let (Some(thread), Some(pid)) = (key.thread_id(), slot.harness.pid()) else {
            return false;
        };
        let children = self
            .cgroups
            .session_child_pids(thread, pid, &self.active_harness_pids(Some(key)));
        slot.processes.could_own(children, slot.harness.terminal_helper())
    }

    fn slot_has_children(&self, key: &HarnessKey, slot: &ManagedHarness) -> bool {
        slot.processes.has_children() || self.unclassified_child(key, slot)
    }

    fn checking_children(&self, key: &HarnessKey, slot: &ManagedHarness) -> bool {
        slot.processes.checking() && self.slot_has_children(key, slot)
    }

    pub(super) fn processes_using_copy(&self, thread: &str) -> bool {
        let key = HarnessKey::Thread(thread.into());
        self.harnesses.departing(thread)
            || self.cgroups.ending_processes_for(thread)
            || self.rechecking_groups(thread).next().is_some()
            || self
                .harnesses
                .slots
                .get(&key)
                .is_some_and(|slot| self.slot_has_children(&key, slot))
            || self
                .cgroups
                .copy_in_use(thread, self.active_process(thread), &self.active_harness_pids(None))
            || !self
                .cgroups
                .groups_to_recheck(thread, &self.keep_for_retired_group(thread))
                .is_empty()
    }

    /// Configures per-thread control group management (called by `crowbar-lever`
    /// at startup).
    pub fn set_cgroups(&mut self, cgroups: crate::cgroup::CgroupManager) {
        self.cgroups = cgroups;
        self.apply_project_budgets();
    }

    pub(super) fn apply_project_budgets(&mut self) {
        if let Some(budgets) = self.project_budgets().cloned() {
            self.cgroups.apply_budgets(&budgets);
        }
    }

    pub(super) fn helper_group(&self, thread: &str) -> std::io::Result<Option<std::path::PathBuf>> {
        self.cgroups.helper_dir(thread)
    }

    pub(super) fn check_idle_groups(&mut self) {
        self.confirm_group_vacancies();
        for thread in self.cgroups.placed_threads() {
            self.check_idle_group(&thread);
        }
    }

    fn check_idle_group(&mut self, thread: &str) {
        if !self.cgroups.retired(thread) && self.thread_harness(thread).is_none() && self.cgroups.group_draining(thread)
        {
            self.cgroups.retire(thread, None);
        }
    }

    pub(super) fn prepare_work_group(&mut self, thread: &str) -> Result<Option<std::path::PathBuf>, String> {
        self.confirm_group_vacancies();
        self.check_idle_group(thread);
        let project = self.recorded().resource_project(thread)?;
        let budget = project
            .as_deref()
            .and_then(|id| self.project_budgets().map(|budgets| budgets.for_project(id)));
        let dir = self
            .cgroups
            .prepare_work(thread, project.as_deref(), budget)
            .map_err(|error| format!("Could not prepare this thread’s control group. {error}"))?;
        if dir.is_some() {
            self.record_group(thread)?;
        }
        if self.cgroups.retired(thread) && self.thread_harness(thread).is_none() {
            self.cgroups.retire(thread, None);
            return self
                .cgroups
                .separate_session(thread)
                .map_err(|error| format!("Could not separate this session from earlier work. {error}"));
        }
        Ok(dir)
    }

    pub(super) fn retirement(&self, thread: &str) -> crate::cgroup::EarlierWork<'_> {
        self.cgroups
            .retirement(thread, self.active_process(thread), &self.active_harness_pids(None))
    }

    fn active_process(&self, thread: &str) -> Option<(u32, u64)> {
        let harness = self.thread_harness(thread)?;
        harness.pid().zip(harness.start_time())
    }

    pub(super) fn activity_generation(&self, thread: &str) -> Option<u64> {
        self.harnesses
            .slots
            .get(&HarnessKey::Thread(thread.into()))
            .map(|slot| slot.generation)
    }

    pub(super) fn inspect_processes(&self) -> crate::cgroup::Inspection {
        let owners = self
            .harnesses
            .slots
            .iter()
            .filter_map(|(key, slot)| Some((key.thread_id()?.to_owned(), slot.process_owners())))
            .collect();
        crate::cgroup::Inspection {
            groups: self.cgroups.clone(),
            owners,
        }
    }

    pub(super) fn threads_with_shared_servers(&self) -> impl Iterator<Item = &str> {
        self.harnesses.slots.iter().filter_map(|(key, slot)| {
            let thread = key.thread_id()?;
            (!slot.shared_mcp_servers.is_empty()).then_some(thread)
        })
    }

    pub(super) fn threads_with_processes(&self) -> impl Iterator<Item = String> + '_ {
        let active = self.harnesses.slots.iter().filter_map(|(key, slot)| {
            let thread = key.thread_id()?;
            self.slot_has_children(key, slot).then(|| thread.to_string())
        });
        active.chain(
            self.cgroups
                .retired_threads()
                .filter(|thread| {
                    matches!(
                        self.retired_work(thread),
                        RetiredWork::Commands | RetiredWork::Recheck(_)
                    )
                })
                .cloned(),
        )
    }

    pub(super) fn processes_block_end_wait(&self, thread: &str) -> bool {
        let key = HarnessKey::Thread(thread.into());
        self.cgroups.session_has_other_work(thread)
            || !matches!(self.retired_work(thread), RetiredWork::None)
            || self
                .harnesses
                .slots
                .get(&key)
                .is_some_and(|slot| self.slot_has_children(&key, slot))
    }

    fn retired_work(&self, thread: &str) -> RetiredWork {
        use crate::cgroup::EarlierWork;

        let _pass = crate::sys::cleanup_pass();
        match self.retirement(thread) {
            EarlierWork::Unverified => return RetiredWork::Unverified,
            EarlierWork::Present(..) => return RetiredWork::Commands,
            EarlierWork::Empty if !self.cgroups.retired(thread) => return RetiredWork::None,
            EarlierWork::Empty => {}
        }
        let groups = self
            .cgroups
            .groups_to_recheck(thread, &self.keep_for_retired_group(thread));
        if groups.is_empty() {
            RetiredWork::None
        } else {
            RetiredWork::Recheck(groups)
        }
    }

    fn keep_for_retired_group(&self, thread: &str) -> Vec<u32> {
        let key = HarnessKey::Thread(thread.to_owned());
        let mut keep = self.active_harness_pids(Some(&key));
        keep.extend(self.thread_harness(thread).and_then(protected_harness_pid));
        keep
    }

    pub(super) fn session_processes_to_stop(&self, thread: &str) -> bool {
        let key = HarnessKey::Thread(thread.into());
        self.harnesses.slots.get(&key).is_some_and(|slot| {
            !slot.shared_mcp_servers.is_empty() || slot.processes.has_children() || self.unclassified_child(&key, slot)
        })
    }

    pub(super) fn stop_process_group(&mut self, thread: &str) -> bool {
        self.check_idle_group(thread);
        match self.retired_work(thread) {
            RetiredWork::Commands => return true,
            RetiredWork::Recheck(groups) => {
                let next = Instant::now() + Duration::from_millis(1);
                for group in groups {
                    self.harnesses
                        .retired_stops
                        .entry(group)
                        .or_insert_with(|| RetiredStop {
                            thread: thread.to_owned(),
                            next: Some(next),
                            delay: Duration::from_millis(10),
                        });
                }
            }
            RetiredWork::None | RetiredWork::Unverified => {}
        }
        let record = self.recorded();
        let commands = record.has_moved_command(thread);
        let working = record.works(thread);
        let pending = self.session_processes_to_stop(thread);
        self.thread_processes(thread)
            .is_some_and(|processes| processes.stop_group(commands, working, pending))
    }

    pub(super) fn ending_process_group(&self, thread: &str) -> bool {
        self.recorded().stop_stands(thread)
            && self
                .harnesses
                .slots
                .get(&HarnessKey::Thread(thread.into()))
                .is_some_and(|slot| slot.processes.ending_group())
    }

    pub(super) fn stop_process(&mut self, thread: &str, call: &str, scope: CommandScope) -> bool {
        self.thread_processes(thread).is_some_and(|p| match scope {
            CommandScope::Selected => p.stop_selected(call),
            CommandScope::Related => p.stop(call),
        })
    }

    pub(super) fn force_stop_process(&mut self, thread: &str, call: &str) -> bool {
        self.thread_processes(thread)
            .is_some_and(|processes| processes.force(call))
    }

    pub(super) fn stopped_command_groups(&self) -> Vec<String> {
        self.harnesses
            .slots
            .iter()
            .filter_map(|(key, slot)| {
                let thread = key.thread_id()?;
                (slot.processes.ending_group()
                    && self.recorded().stop_stands(thread)
                    && !self.slot_has_active_work(key))
                .then(|| thread.to_owned())
            })
            .collect()
    }

    pub(super) fn process_fds(&self) -> impl Iterator<Item = std::os::fd::RawFd> + '_ {
        self.harnesses.slots.values().flat_map(|slot| slot.processes.fds())
    }

    pub(super) fn next_process_check(&self) -> Option<Duration> {
        let now = Instant::now();
        self.harnesses
            .slots
            .values()
            .filter_map(|slot| slot.processes.wait(now))
            .chain(self.cgroups.next_budget_check(now))
            .min()
    }

    pub(super) fn process_changes(&mut self) -> Vec<(String, processes::ProcessChange)> {
        self.cgroups.retry_budgets();
        let mut changes = Vec::new();
        let mut checks = Vec::new();
        for (key, slot) in &mut self.harnesses.slots {
            let HarnessKey::Thread(thread) = key else { continue };
            changes.extend(
                slot.processes
                    .changes_for(&self.cgroups, thread)
                    .into_iter()
                    .map(|change| (thread.clone(), change)),
            );
            if slot.processes.wait(Instant::now()) == Some(Duration::ZERO)
                && let Some(pid) = slot.harness.pid()
            {
                checks.push((key.clone(), thread.clone(), pid));
            }
        }
        for (key, thread, pid) in checks {
            let others = self.active_harness_pids(Some(&key));
            if let Some(slot) = self.harnesses.slots.get_mut(&key) {
                slot.processes.start(
                    &self.cgroups,
                    thread,
                    pid,
                    others,
                    slot.harness.terminal_helper(),
                    slot.harness.keeps_model_connection(),
                );
            }
        }
        changes
    }

    pub(super) fn check_before_idle(&mut self, key: &HarnessKey) -> bool {
        self.harnesses.slots.get_mut(key).is_some_and(|slot| {
            slot.idle_since
                .is_some_and(|since| slot.processes.check_before_idle(since))
        })
    }

    fn resumable_idle_slot(&self, key: &HarnessKey, instance: &str, session: &str) -> Option<&ManagedHarness> {
        let thread = key.thread_id()?;
        let slot = self.harnesses.slots.get(key)?;
        let harness = &slot.harness;
        (slot.instance_id == instance
            && slot.limited.is_none()
            && slot.kill_wanted.is_none()
            && !session.is_empty()
            && harness.is_initialized()
            && harness.session_for_thread(thread) == Some(session)
            && harness.capabilities().supports_load_session
            && self.slot_idle_remaining(key).is_some()
            && self.slot_report_wait(key).is_none_or(|left| left.is_zero())
            && !harness.scheduling()
            && !harness.wants_write()
            && !slot.processes.has_children())
        .then_some(slot)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn advance_quiet_for_test(&mut self, thread: &str, elapsed: Duration) -> Option<()> {
        let key = HarnessKey::Thread(thread.into());
        let slot = self.harnesses.slots.get_mut(&key)?;
        let since = slot.attachment_quiet_since.as_mut().or(slot.idle_since.as_mut())?;
        *since = since.checked_sub(elapsed)?;
        Some(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn lose_idle_connection_for_test(&mut self, thread: &str, session: &str) -> bool {
        let key = HarnessKey::Thread(thread.into());
        self.harnesses.lost_connection_for_test = Some(key.clone());
        self.slot_instance_id(&key)
            .is_some_and(|instance| self.lost_idle_connection(&key, &instance, session))
    }

    pub(super) fn lost_idle_connection(&self, key: &HarnessKey, instance: &str, session: &str) -> bool {
        let Some(slot) = self.resumable_idle_slot(key, instance, session) else {
            return false;
        };
        #[cfg(any(test, feature = "test-support"))]
        if self.harnesses.lost_connection_for_test.as_ref() == Some(key) {
            return true;
        }
        let (Some(pid), Some(started)) = (slot.harness.pid(), slot.harness.start_time()) else {
            return false;
        };
        slot.processes.lost_connection(pid, started) && !self.unclassified_child(key, slot)
    }

    fn slot_idle_timeout(&self, key: &HarnessKey) -> Duration {
        match key {
            HarnessKey::Thread(thread) if self.drawer_shows(thread) => self.idle_timeout.saturating_mul(4),
            HarnessKey::Thread(_) => self.idle_timeout,
            HarnessKey::Probe(_) | HarnessKey::Title(_) | HarnessKey::ImageGen(_) => {
                self.idle_timeout.min(MAX_PROBE_IDLE_TIMEOUT)
            }
        }
    }

    /// How long `key` may still sit idle, when it is idle.
    pub(super) fn slot_idle_remaining(&self, key: &HarnessKey) -> Option<Duration> {
        let slot = self.harnesses.slots.get(key)?;
        let since = slot.idle_since?;
        if slot.processes.checking()
            || self.slot_has_active_work(key)
            || slot.harness.has_background_archive()
            || slot.harness.has_background_work()
        {
            return None;
        }
        let idle = self.slot_idle_timeout(key).saturating_sub(since.elapsed());
        let report = slot.env_stale.then(|| self.slot_report_wait(key)).flatten();
        Some(report.map_or(idle, |left| left.min(idle)))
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

    pub(super) fn resolve_launch_config(
        &mut self,
        id: &str,
        secrets: Option<LaunchSecrets>,
        log: &mut Log,
    ) -> Result<HarnessConfig, crate::keyring::KeyringError> {
        let (config, keys_changed) = self.read_launch_config(id, secrets)?;
        if keys_changed {
            self.forget_instance_offers(id, log);
            self.mark_instance_slots_stale(id, log);
            self.defer_broadcasts([self.instances_broadcast()]);
        }
        Ok(config)
    }

    pub(super) fn ensure_harness(&mut self, key: HarnessKey, instance_id: &str, log: &mut Log) -> Result<(), Failure> {
        self.ensure_harness_with_config(key, instance_id, None, log)
    }

    pub(super) fn ensure_harness_with_config(
        &mut self,
        key: HarnessKey,
        instance_id: &str,
        pre_resolved: Option<HarnessConfig>,
        log: &mut Log,
    ) -> Result<(), Failure> {
        self.try_harness_start(key, instance_id, pre_resolved, false, log)
    }

    pub(super) fn try_harness_start(
        &mut self,
        key: HarnessKey,
        instance_id: &str,
        pre_resolved: Option<HarnessConfig>,
        waited_for_group: bool,
        log: &mut Log,
    ) -> Result<(), Failure> {
        if self.harnesses.holds(&key) {
            if let Some(thread) = key.thread_id()
                && !self.recorded().being_deleted(thread)
                && self.recorded().working_turn_number(thread).is_none()
                && self
                    .cgroups
                    .needs_new_group(thread, self.recorded().resource_project(thread)?.as_deref(), || {
                        self.harnesses
                            .slots
                            .get(&key)
                            .map_or_default(ManagedHarness::process_owners)
                    })
            {
                if self.slot_has_active_work(&key) {
                    return Err(EARLIER_PROJECT_BUSY.into());
                }
                self.stop_harness_slot(&key, "after a project change", log);
                self.catalog.forget_thread_commands(thread);
            } else if self.harnesses.instance_of(&key) != Some(instance_id) {
                self.stop_harness_slot(&key, "to switch harness instance", log);
                if let Some(tid) = key.thread_id() {
                    self.catalog.forget_thread_commands(tid);
                }
            } else if self.slot_is_stale(&key) && !self.slot_busy_or_checking(&key) {
                self.stop_harness_slot(&key, "after harness settings changed", log);
            } else {
                if let Some(tid) = key.thread_id()
                    && self
                        .harnesses
                        .harness(&key)
                        .is_some_and(Harness::has_background_archive)
                {
                    match self.harnesses.held.entry(tid.to_string()) {
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            entry.insert(Held::BackgroundArchive {
                                instance_id: instance_id.to_string(),
                                config: pre_resolved,
                            });
                        }
                        std::collections::btree_map::Entry::Occupied(mut entry)
                            if matches!(entry.get(), Held::Session) =>
                        {
                            entry.insert(Held::BackgroundArchive {
                                instance_id: instance_id.to_string(),
                                config: pre_resolved,
                            });
                        }
                        std::collections::btree_map::Entry::Occupied(_) => {}
                    }
                }
                return Ok(());
            }
        }
        if let Some(thread) = key.thread_id()
            && self.cgroups.group_draining(thread)
            && self
                .cgroups
                .changed_project(thread, self.recorded().resource_project(thread)?.as_deref())
        {
            if waited_for_group {
                if !self.cgroups.retired(thread) {
                    self.cgroups.retire(thread, None);
                }
                return Err(EARLIER_PROJECT_BUSY.into());
            }
            self.harnesses
                .held
                .entry(thread.to_owned())
                .or_insert_with(|| Held::Start {
                    instance_id: instance_id.into(),
                    config: pre_resolved,
                    drain: Some(ProjectDrain {
                        next: Instant::now(),
                        deadline: None,
                    }),
                });
            return Ok(());
        }
        let limited = key
            .thread_id()
            .map(|tid| self.recorded().limited_session(tid, instance_id))
            .transpose()
            .map_err(|error| error.message().to_owned())?
            .flatten();
        let thread_id = key.thread_id().map(str::to_string);
        let session_continuation_key = thread_id
            .as_deref()
            .map(|tid| self.recorded().meta(tid))
            .transpose()?
            .flatten()
            .filter(|meta| meta.session_owner() == instance_id)
            .and_then(|meta| meta.session_continuation_key);
        let limited_store = if limited.is_some() {
            let current = self
                .continuation_key_for_instance(instance_id)
                .ok_or("This child’s harness is no longer configured.")?;
            let private = session_continuation_key
                .as_deref()
                .filter(|k| crate::factory::private_limited_store(k));
            if private != Some(current.as_str()).filter(|k| crate::factory::private_limited_store(k)) {
                return Err("The configured harness no longer matches this session’s store. Restore the original harness to continue.".into());
            }
            Some(session_continuation_key.clone().unwrap_or(current))
        } else {
            None
        };
        let pre_resolved = if limited_store
            .as_deref()
            .is_some_and(crate::factory::private_limited_store)
        {
            let instance = self
                .instance_config(instance_id)
                .ok_or("This child’s harness is no longer configured.")?;
            crate::factory::check_limited_program(instance)?;
            Some(crate::settings::to_harness_config(instance))
        } else {
            pre_resolved
        };
        let wayland_display = if let Some(tid) = key.thread_id() {
            let display = if self.harnesses.gather_departing_of(&key) {
                Poll::Pending
            } else if limited.is_some() {
                Poll::Ready(None)
            } else {
                self.poll_thread_display(tid, log)
            };
            let Poll::Ready(display) = display else {
                self.hold_start(tid, instance_id.into(), pre_resolved);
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
                .resolve_launch_config(instance_id, None, log)
                .map_err(|err| err.message().to_string())?,
        };
        if key.thread_id().is_some() {
            cfg.env.retain(|(name, _)| name != crate::sys::ENV_WAYLAND_DISPLAY);
        }
        let free_hosted_models = self.free_hosted_models_for(instance_id);
        let prompt_suggestions = thread_id.as_deref().is_some_and(|thread| {
            limited.is_none()
                && self
                    .instance_config(instance_id)
                    .is_some_and(|inst| inst.prompt_suggestions)
                && self
                    .recorded()
                    .task_parent(thread)
                    .is_ok_and(|parent| parent.is_none_or(|p| p.independent && !p.access.limited()))
        });
        let background_compaction = if thread_id.is_some() && limited.is_none() {
            self.background_compaction_for(instance_id)
        } else {
            None
        };
        self.refresh_actions();
        let cgroup_dir = thread_id
            .as_deref()
            .map(|tid| self.prepare_work_group(tid))
            .transpose()?
            .flatten();
        let wayland_display = wayland_display.filter(|_| limited.is_none());
        let mcp_server = if limited.is_none() {
            self.mcp.register_harness(&key, self.actions.permission_specs())
        } else {
            if limited.as_ref().is_some_and(|session| !session.tools().is_empty()) {
                self.mcp.register_harness(&key, Vec::new());
            }
            None
        };

        let limited_home = limited
            .as_ref()
            .and(thread_id.as_deref())
            .and_then(|id| self.recorded().limited_home(id));
        let sensitive_env = self
            .instance_config(instance_id)
            .map_or_else(Vec::new, |instance| instance.sensitive_env.clone());
        let shared_mcp_servers = mcp_server
            .as_ref()
            .map_or_else(Vec::new, |bridge| self.shared_mcp_servers(&bridge.command, instance_id));
        let spawn_opts = HarnessLaunchOptions {
            shared_mcp_servers: shared_mcp_servers.clone(),
            limited_home: limited_home.clone(),
            limited: limited.clone(),
            session_continuation_key: session_continuation_key.clone(),
            sensitive_env: sensitive_env.clone(),
            free_hosted_models,
            background_compaction,
            prompt_suggestions,
            mcp_server: mcp_server.clone(),
            thread_id: thread_id.clone(),
            cgroup_dir: cgroup_dir.clone(),
            wayland_display: wayland_display.clone(),
            unsaved: false,
            image_generation: None,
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
                        limited_home,
                        limited: limited.clone(),
                        session_continuation_key,
                        sensitive_env,
                        free_hosted_models,
                        background_compaction,
                        prompt_suggestions,
                        mcp_server,
                        shared_mcp_servers: shared_mcp_servers.clone(),
                        thread_id: thread_id.clone(),
                        cgroup_dir: None,
                        wayland_display,
                        unsaved: false,
                        image_generation: None,
                    },
                ) {
                    Ok(harness) => (harness, false),
                    Err(err) => {
                        self.mcp.remove_harness(&key);
                        return Err(err.into());
                    }
                }
            }
            Err(err) => {
                self.mcp.remove_harness(&key);
                if let Some(tid) = thread_id.as_deref() {
                    self.cgroups.release_session(tid);
                }
                return Err(err.into());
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
                shared_mcp_servers,
                processes: Default::default(),
                limited,
                limited_store,
                instance_id: instance_id.to_string(),
                harness,
                generation,
                idle_since: None,
                attachment_quiet_since: None,
                context: Default::default(),
                given: None,
                skills: None,
                goals_omitted_for: None,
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
        if let Some(thread) = key.thread_id() {
            let ended = self.record().end_moved_commands(thread, log);
            self.defer_broadcasts(ended);
        }
        self.resolve_pending_fork_discard_for_stop(key);
        if let Some(harness) = self.harnesses.harness_mut(key) {
            harness.prepare_stop();
        }
        self.park_pending_fork_discard_on_stop(key, Some(log));
        let keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        if let Some(slot) = self.remove_harness_slot(key, log) {
            if let Some(thread) = key.thread_id()
                && (slot.processes.has_children()
                    || self.checking_children(key, &slot)
                    || !slot.shared_mcp_servers.is_empty()
                    || self.cgroups.retired(thread)
                    || self.cgroups.group_may_remain(thread))
            {
                self.cgroups.retire(thread, slot.harness.pid());
            }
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
        self.cleanup_slot_ephemeral(key, stopped_instance.as_deref(), false);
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
            .into_iter()
            .chain(self.next_fallback_check())
            .min()
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    fn next_fallback_check(&self) -> Option<Instant> {
        self.harnesses
            .held_kills
            .iter()
            .map(|tree| tree.next)
            .chain(self.harnesses.retired_stops.values().filter_map(|stop| stop.next))
            .chain(self.cgroups.next_fallback_check())
            .min()
    }

    pub(super) fn kill_ephemeral_harness(&mut self, harness: Box<dyn Harness>) {
        let mut keep = self.active_harness_pids(None);
        self.kill_harness(harness, None, &mut keep);
    }

    pub(super) fn kill_harness(&mut self, harness: Box<dyn Harness>, placed: Option<&str>, keep: &mut Vec<u32>) {
        let Some((pid, started)) = harness.pid().zip(harness.start_time()) else {
            return harness.kill_tree(keep);
        };
        if self.cgroups.superseded((pid, started)) {
            return harness.finish_kill(keep);
        }
        let placed = placed.filter(|_| harness.is_in_cgroup());
        if let Some(mut tree) = crate::sys::HeldTree::begin(pid, started, keep, |child| match placed {
            Some(thread) => self.cgroups.stop_target(child, Some(thread)),
            None => self.cgroups.claim_fallback(child, (pid, started)),
        }) {
            if let Some(thread) = placed {
                self.cgroups.kill_placed_harness(thread, &mut tree);
            } else {
                self.harnesses
                    .held_kills
                    .extend(self.cgroups.kill_fallback_tree(tree, keep));
            }
            harness.finish_kill(keep);
        } else {
            harness.kill_tree(keep);
        }
        if placed.is_none() {
            keep.push(pid);
        }
    }

    fn kill_thread_group(&mut self, thread: &str, keep: &[u32]) {
        self.harnesses
            .held_kills
            .extend(self.cgroups.kill_thread_group(thread, keep));
    }

    fn recheck_retired_stops(&mut self, began: Instant) {
        for (group, mut stop) in std::mem::take(&mut self.harnesses.retired_stops) {
            if !self.cgroups.tracks_fallback(&stop.thread, group) {
                continue;
            }
            if stop.next.is_none_or(|at| at > began) {
                self.harnesses.retired_stops.insert(group, stop);
                continue;
            }
            let keep = self.keep_for_retired_group(&stop.thread);
            let (pgid, started) = group;
            if !crate::sys::original_group_remains(pgid, started, &keep) {
                continue;
            }
            let commands = crate::cgroup::has_commands(|| {
                let mut children = crate::sys::live_of_harness(pgid, started, &keep);
                children.retain(|&pid| pid != pgid);
                children
            });
            let uncertain = !commands && crate::sys::group_needs_recheck(pgid, started, &keep);
            if commands || (uncertain && stop.delay >= Duration::from_millis(100)) {
                self.harnesses
                    .held_kills
                    .extend(self.cgroups.stop_retired_group(&stop.thread, group, &keep));
                self.retired_child_exited(&stop.thread);
            } else {
                stop.next = uncertain.then_some(began + stop.delay);
                stop.delay *= 2;
                self.harnesses.retired_stops.insert(group, stop);
            }
        }
    }

    fn advance_fallback_kills(&mut self, began: Instant) {
        self.recheck_retired_stops(began);
        if self.cgroups.next_fallback_check().is_some_and(|at| at <= began) {
            let active = self.active_harness_pids(None);
            self.cgroups
                .retry_fallback_kills(|leader| self.harnesses.keep_for_kill(active.clone(), leader));
        }
        let mut i = 0;
        while i < self.harnesses.held_kills.len() {
            if self.harnesses.held_kills[i].next > began {
                i += 1;
                continue;
            }
            let tree = self.harnesses.held_kills.swap_remove(i);
            let keep = self.harnesses.keep_for_kill(self.active_harness_pids(None), tree.root);
            self.harnesses
                .held_kills
                .extend(self.cgroups.kill_fallback_tree(tree, &keep));
        }
    }

    /// Logs how each stopped harness that has now ended came to its end.
    pub(super) fn advance_departures(&mut self, log: &mut Log) {
        let cleanup = crate::sys::cleanup_pass();
        self.harnesses.gather_departing();
        let now = Instant::now();
        let departed = self.harnesses.advance_departures(now);
        self.advance_fallback_kills(cleanup.began);
        self.note_departed(departed, log);
    }

    /// Waits for the stopped harness of every slot to end.
    pub(super) fn finish_departures(&mut self, log: &mut Log) {
        self.harnesses.gather_departing();
        let departed = self.harnesses.finish_departures();
        self.note_departed(departed, log);
    }

    pub(super) fn finish_fallback_kills(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(1);
        while let Some(next) = self.next_fallback_check().filter(|at| *at <= deadline) {
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            let cleanup = crate::sys::cleanup_pass();
            if cleanup.began < next {
                break;
            }
            let keep = self.active_harness_pids(None);
            crate::sys::reap_orphans(&keep);
            self.advance_fallback_kills(cleanup.began);
        }
        for mut tree in self.harnesses.held_kills.drain(..) {
            tree.finish(|pid| self.cgroups.stop_target(pid, None));
        }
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

    pub(super) fn take_background_archive_hold(&mut self, thread_id: &str) -> Option<(String, Option<HarnessConfig>)> {
        if !matches!(self.harnesses.held.get(thread_id), Some(Held::BackgroundArchive { .. })) {
            return None;
        }
        match self.harnesses.held.remove(thread_id) {
            Some(Held::BackgroundArchive { instance_id, config }) => Some((instance_id, config)),
            _ => None,
        }
    }

    pub(super) fn hold_start(&mut self, thread_id: &str, instance_id: String, config: Option<HarnessConfig>) {
        self.harnesses.held.insert(
            thread_id.to_string(),
            Held::Start {
                instance_id,
                config,
                drain: None,
            },
        );
    }

    fn note_departed(&mut self, departed: Vec<Departed>, log: &mut Log) {
        let _cleanup = crate::sys::cleanup_pass();
        for d in departed {
            if !self.harnesses.holds(&d.key) {
                let keep = self.active_harness_pids(Some(&d.key));
                self.forget_thread_group_if_gone(&d.key, &keep);
            } else if let Some(thread) = d.key.thread_id() {
                if self.cgroups.retired(thread) {
                    self.retired_child_exited(thread);
                } else {
                    self.cgroups.prune_empty_fallback_groups(thread, &[]);
                }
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
            if !self.harnesses.holds(key) {
                self.cgroups.remove_if_empty(tid);
            }
            self.cgroups.prune_fallback_groups(tid, keep);
        }
    }

    pub(super) fn retired_child_exited(&mut self, thread: &str) {
        if self.cgroups.retired(thread) {
            let key = HarnessKey::Thread(thread.into());
            let keep = self.active_harness_pids(Some(&key));
            self.forget_thread_group_if_gone(&key, &keep);
            if self.thread_harness(thread).is_some() && matches!(self.retired_work(thread), RetiredWork::None) {
                self.cgroups.clear_unreserved_retirement(thread);
            }
        }
    }

    fn slot_busy_or_checking(&self, key: &HarnessKey) -> bool {
        self.slot_has_active_work(key)
            || self
                .harnesses
                .slots
                .get(key)
                .is_some_and(|slot| self.checking_children(key, slot))
    }

    /// Whether a settings change must wait for the harness in this slot.
    pub(super) fn slot_in_use(&self, key: &HarnessKey) -> bool {
        self.slot_busy_or_checking(key)
            || self.harnesses.harness(key).is_some_and(Harness::has_background_work)
            || self.slot_report_wait(key).is_some_and(|left| !left.is_zero())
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
            if !self.slot_in_use(&key) {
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
            if let Some(slot) = self.harnesses.slots.get_mut(&key) {
                slot.env_stale = true;
                slot.free_models_stale = true;
            }
            if !self.slot_in_use(&key) {
                let thread_id = key.thread_id().map(str::to_string);
                self.stop_harness_slot(&key, "after free hosted Models setting changed", log);
                if let Some(thread_id) = thread_id {
                    let broadcasts = self.recover_recorded_thread(&thread_id, log);
                    self.defer_broadcasts(broadcasts);
                }
            }
        }
    }

    /// Takes a harness out of its slot and ends every process under it. The
    /// harness instance it ran is returned, when the slot held one.
    pub(super) fn kill_slot(&mut self, key: &HarnessKey, why: &str, log: &mut Log) -> Option<String> {
        self.forget_hold(key);
        self.kill_departures_of(key, log);
        self.park_pending_fork_discard(key, Some(log));
        let mut keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        if let Some(slot) = self.remove_harness_slot(key, log) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            self.kill_harness(slot.harness, key.thread_id().filter(|_| slot.in_cgroup), &mut keep);
            if let Some(tid) = key.thread_id() {
                self.kill_thread_group(tid, &keep);
            }
            let who = self.harness_label(key, Some(&inst_id), pid);
            let _ = log.write(
                Event::Harness,
                &format!("stopped {who} and every process under it: {why}"),
            );
            stopped_instance = Some(inst_id);
        } else if let Some(tid) = key.thread_id() {
            self.kill_thread_group(tid, &keep);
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
        self.park_pending_fork_discard(&key, Some(log));
        let mut keep = self.active_harness_pids(Some(&key));
        let mut stopped_instance = None;
        if let Some(slot) = self.remove_harness_slot(&key, log) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            self.kill_harness(slot.harness, slot.in_cgroup.then_some(thread_id), &mut keep);
            let who = self.harness_label(&key, Some(&inst_id), pid);
            let _ = log.write(Event::Harness, &format!("stopped {who} {reason}"));
            stopped_instance = Some(inst_id);
        }
        self.cancel_thread_socket_request(thread_id);
        if let Some(Held::Start { instance_id, .. } | Held::BackgroundArchive { instance_id, .. }) =
            self.harnesses.held.remove(thread_id)
        {
            stopped_instance.get_or_insert(instance_id);
        }
        self.kill_thread_group(thread_id, &keep);
        if stopped_instance.is_none() {
            self.mcp.remove_harness(&key);
        }
        if stopped_instance.is_some() {
            self.recheck_deferred_fork_discards();
        }
        stopped_instance
    }

    /// Takes a harness that exited out of its slot and ends what is left
    /// under it.
    pub(super) fn reap_exited_slot(&mut self, key: &HarnessKey, log: &mut Log) -> Reaped {
        self.forget_hold(key);
        self.kill_departures_of(key, log);
        self.park_pending_fork_discard(key, Some(log));
        let mut keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        let mut off_protocol = None;
        let mut by_itself = false;
        if let Some(slot) = self.remove_harness_slot(key, log) {
            let pid = slot.harness.pid();
            let fault = slot.harness.fault().map(str::to_owned);
            by_itself = fault.is_none();
            let tail = slot.harness.off_protocol();
            let inst_id = slot.instance_id;
            self.kill_harness(slot.harness, key.thread_id().filter(|_| slot.in_cgroup), &mut keep);
            if let Some(tid) = key.thread_id() {
                self.kill_thread_group(tid, &keep);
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
            self.kill_thread_group(tid, &keep);
        }
        if stopped_instance.is_some() {
            self.recheck_deferred_fork_discards();
        }
        Reaped {
            instance: stopped_instance,
            off_protocol,
            by_itself,
        }
    }

    fn cleanup_slot_ephemeral(&mut self, key: &HarnessKey, instance_id: Option<&str>, preserve_history: bool) {
        self.mcp.remove_harness(key);
        self.discovery.lose_live_list_for(key);
        match key {
            HarnessKey::Thread(tid) => {
                self.record().harness_stopped(tid);
                self.catalog.forget_session_folder(tid);
                self.drop_thread_capture_sessions(tid);
                if !preserve_history {
                    self.discovery.clear_history_load_for(tid);
                }
            }
            HarnessKey::Probe(inst_id) => {
                self.catalog.probe_harness_gone(inst_id);
            }
            HarnessKey::Title(_) | HarnessKey::ImageGen(_) => {}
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
        self.cleanup_slot_ephemeral(key, instance_id, false);
        let replies = self.fail_pending_peer_requests_for(key, why);
        if let Some(tid) = key.thread_id() {
            self.catalog.mode_settled(tid);
        }
        replies
    }

    pub(super) fn forget_gone_slot_for_background_archive_recovery(
        &mut self,
        key: &HarnessKey,
        instance_id: Option<&str>,
        why: &str,
    ) -> Vec<PeerReply> {
        let preserve_history = key
            .thread_id()
            .is_some_and(|tid| self.discovery.has_undispatched_history_load(tid));
        let preserve_deletes = self.recorded().has_undispatched_delete_for(key);
        self.cleanup_slot_ephemeral(key, instance_id, preserve_history);
        let mut replies = Vec::new();
        if !preserve_deletes {
            self.record().deletes_failed(key, why, &mut replies);
        }
        if let Some(tid) = key.thread_id() {
            self.catalog.fail_pending_for_thread(tid, why, &mut replies);
            if !preserve_history {
                self.discovery.fail_pending_for_thread(tid, why, &mut replies);
            }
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
            HarnessKey::Title(_) | HarnessKey::ImageGen(_) => {}
        }
        replies
    }
}

#[cfg(test)]
mod tests {
    mod cleanup;

    use super::*;
    use crate::factory::ProductionHarnessFactory;
    use crate::harness::{EffortSelector, HarnessCapabilities, HarnessEvent, PromptAttachments};
    use crate::mcp::McpServerSpec;
    use crate::store::Store;
    use std::cell::Cell;
    use std::os::fd::RawFd;
    use std::sync::{Arc, Mutex};

    struct StubHarness {
        departing: Vec<Departing>,
        session: Option<String>,
        resumable: bool,
        scheduled: Option<Arc<WaitWire>>,
        scheduling: bool,
        background: bool,
        background_work_changed_at: Option<Instant>,
        pid: Option<u32>,
        started: Option<u64>,
        store: Option<String>,
        initialized: bool,
        probing: bool,
        wants_write: bool,
        opening: bool,
        unresolved_open: bool,
        background_archive: bool,
        accept_archive: bool,
        pending_discard: Option<String>,
        abandoned_discards: Vec<String>,
        unflushed_on_stop: Vec<String>,
        defer_on_resolve: bool,
        stop_flushes_resolved: bool,
        prepare_stop_called: Arc<Mutex<bool>>,
        archived: Arc<Mutex<Vec<String>>>,
        resolved_discards: Arc<Mutex<Vec<(String, bool)>>>,
        history_loads: Arc<Mutex<Vec<(String, String)>>>,
        deletes: Arc<Mutex<Vec<(String, String)>>>,
        ensure_sessions: Arc<Mutex<Vec<String>>>,
    }

    impl StubHarness {
        fn new(store: Option<&str>) -> (Self, Arc<Mutex<Vec<String>>>) {
            let archived = Arc::new(Mutex::new(Vec::new()));
            let resolved_discards = Arc::new(Mutex::new(Vec::new()));
            let history_loads = Arc::new(Mutex::new(Vec::new()));
            let deletes = Arc::new(Mutex::new(Vec::new()));
            let ensure_sessions = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    departing: Vec::new(),
                    session: None,
                    resumable: false,
                    scheduled: None,
                    scheduling: false,
                    background: false,
                    background_work_changed_at: None,
                    pid: None,
                    started: None,
                    store: store.map(str::to_string),
                    initialized: true,
                    probing: false,
                    wants_write: false,
                    opening: false,
                    unresolved_open: false,
                    background_archive: false,
                    accept_archive: true,
                    pending_discard: None,
                    abandoned_discards: Vec::new(),
                    unflushed_on_stop: Vec::new(),
                    defer_on_resolve: false,
                    stop_flushes_resolved: true,
                    prepare_stop_called: Arc::new(Mutex::new(false)),
                    archived: Arc::clone(&archived),
                    resolved_discards,
                    history_loads,
                    deletes,
                    ensure_sessions,
                },
                archived,
            )
        }
    }

    struct StubFactory {
        store: Arc<Mutex<Option<String>>>,
        history_loads: Arc<Mutex<Vec<(String, String)>>>,
        deletes: Arc<Mutex<Vec<(String, String)>>>,
        spawns: Arc<Mutex<usize>>,
    }

    impl crate::harness::HarnessFactory for StubFactory {
        fn spawn(
            &mut self,
            _config: &HarnessConfig,
            _options: HarnessLaunchOptions,
        ) -> Result<Box<dyn Harness>, HarnessSpawnError> {
            *self.spawns.lock().unwrap() += 1;
            let store = self.store.lock().unwrap().clone();
            let (mut stub, _) = StubHarness::new(store.as_deref());
            stub.history_loads = Arc::clone(&self.history_loads);
            stub.deletes = Arc::clone(&self.deletes);
            Ok(Box::new(stub))
        }
    }

    impl Harness for StubHarness {
        fn pid(&self) -> Option<u32> {
            self.pid
        }
        fn start_time(&self) -> Option<u64> {
            self.started
        }
        fn stdout_fd(&self) -> Option<RawFd> {
            None
        }
        fn stdin_fd(&self) -> Option<RawFd> {
            None
        }
        fn wants_write(&self) -> bool {
            self.wants_write
        }
        fn on_writable(&mut self) -> bool {
            true
        }
        fn on_readable(&mut self) -> Vec<HarnessEvent> {
            Vec::new()
        }
        fn fault(&self) -> Option<&'static str> {
            None
        }
        fn kill_tree(self: Box<Self>, keep: &[u32]) {
            if let Some((pid, started)) = self.pid.zip(self.started) {
                crate::sys::kill_all_of_harness(pid, started, keep);
            }
        }
        fn prepare_stop(&mut self) {
            *self.prepare_stop_called.lock().unwrap() = true;
            if self.stop_flushes_resolved {
                self.unflushed_on_stop.clear();
            }
        }
        fn stop(self: Box<Self>) -> Vec<Departing> {
            self.departing
        }
        fn is_initialized(&self) -> bool {
            self.initialized
        }
        fn capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                supports_load_session: self.resumable,
                ..Default::default()
            }
        }
        fn session_wait(&self) -> Option<Arc<WaitWire>> {
            self.scheduled.clone()
        }
        fn scheduling(&self) -> bool {
            self.scheduling
        }
        fn has_background_work(&self) -> bool {
            self.background
        }
        fn background_work_changed_at(&self) -> Option<Instant> {
            self.background_work_changed_at
        }
        fn session_for_thread(&self, _: &str) -> Option<&str> {
            self.session.as_deref()
        }
        fn thread_for_session(&self, _: &str) -> Option<&str> {
            None
        }
        fn is_subagent_session(&self, _: &str) -> bool {
            false
        }
        fn own_session_ids(&self) -> Vec<String> {
            self.pending_discard
                .iter()
                .chain(self.abandoned_discards.iter())
                .cloned()
                .collect()
        }
        fn launcher_of(&self, _: &str) -> Option<&str> {
            None
        }
        fn retired_turn_of(&self, _: &str) -> Option<u64> {
            None
        }
        fn session_current_model(&self, _: &str) -> Option<&str> {
            None
        }
        fn session_current_mode(&self, _: &str) -> Option<&str> {
            None
        }
        fn session_effort(&self, _: &str) -> Option<&EffortSelector> {
            None
        }
        fn store_identity(&self) -> Option<&str> {
            self.store.as_deref()
        }
        fn opening_session(&self) -> bool {
            self.opening
        }
        fn has_unresolved_session_open(&self) -> bool {
            self.unresolved_open
        }
        fn pending_fork_discard(&self) -> Option<&str> {
            self.pending_discard.as_deref()
        }
        fn pending_fork_discards(&self) -> Vec<String> {
            self.pending_discard
                .iter()
                .chain(self.unflushed_on_stop.iter())
                .chain(self.abandoned_discards.iter())
                .cloned()
                .collect()
        }
        fn pending_fork_discards_on_stop(&self) -> Vec<String> {
            self.pending_fork_discards()
        }
        fn clear_deferred_fork_discards(&mut self) {
            self.pending_discard = None;
            self.unflushed_on_stop.clear();
            self.abandoned_discards.clear();
        }
        fn take_abandoned_fork_archives(&mut self) -> Vec<String> {
            std::mem::take(&mut self.abandoned_discards)
        }
        fn resolve_fork_discard(&mut self, session_id: &str, allowed: bool) {
            if self.pending_discard.as_deref() == Some(session_id) {
                self.resolved_discards
                    .lock()
                    .unwrap()
                    .push((session_id.to_string(), allowed));
                if allowed && self.defer_on_resolve {
                    return;
                }
                self.pending_discard = None;
                if allowed {
                    self.unflushed_on_stop.push(session_id.to_string());
                }
            }
        }
        fn archive_orphan_session(&mut self, session_id: &str) -> bool {
            if !self.accept_archive {
                return false;
            }
            self.archived.lock().unwrap().push(session_id.to_string());
            self.background_archive = true;
            true
        }
        fn has_background_archive(&self) -> bool {
            self.background_archive
        }
        fn ensure_session(&mut self, tid: &str, _: u64, _: &str, _: Option<&str>, _: &[McpServerSpec]) {
            self.ensure_sessions.lock().unwrap().push(tid.to_string());
        }
        fn load_session_history(&mut self, tid: &str, sid: &str, _: &str, _: &[McpServerSpec]) -> bool {
            self.history_loads
                .lock()
                .unwrap()
                .push((tid.to_string(), sid.to_string()));
            true
        }
        fn delete_session(&mut self, tid: &str, sid: &str) -> bool {
            self.deletes.lock().unwrap().push((tid.to_string(), sid.to_string()));
            true
        }
        fn detach_session(&mut self, _: &str, _: Option<u64>) {}
        fn forget_session(&mut self, _: &str) {}
        fn send_prompt(&mut self, _: &str, _: u64, _: &str, _: Option<&str>, _: PromptAttachments<'_>, _: &str) {}
        fn steer(&mut self, _: &str, _: u64, _: &str, _: Option<&str>, _: PromptAttachments<'_>, _: &str) {}
        fn cancel_session(&mut self, _: &str) {}
        fn answer_permission(&mut self, _: u64, _: Option<&str>) -> bool {
            false
        }
        fn probing_models(&self) -> bool {
            self.probing
        }
        fn probe_models(&mut self, _: &str) {}
        fn probe_efforts(&mut self, _: &str, _: &str) {}
        fn take_new_probe_sessions(&mut self) -> Vec<String> {
            Vec::new()
        }
        fn set_session_model(&mut self, _: &str, _: Option<u64>, _: &str, _: &str) {}
        fn set_session_mode(&mut self, _: &str, _: Option<u64>, _: &str, _: &str) {}
        fn set_session_effort(&mut self, _: &str, _: u64, _: &str, _: &str) {}
        fn is_listing_sessions(&self) -> bool {
            false
        }
        fn abandon_list_sessions(&mut self) {}
        fn list_sessions(&mut self) -> bool {
            false
        }
        fn remember_tool_ids(&mut self, _: &str, _: Vec<String>) {}
        fn remember_subagents(&mut self, _: &str, _: std::collections::HashMap<String, Option<u64>>) {}
    }

    fn managed(instance_id: &str, harness: StubHarness, env_stale: bool, limited: bool) -> ManagedHarness {
        ManagedHarness {
            shared_mcp_servers: Vec::new(),
            processes: Default::default(),
            limited: limited.then(|| LimitedSession {
                system_copy: false,
                collaborate: false,
                delegates: false,
                access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
                cwd: "/tmp".into(),
                model: "m".into(),
                effort: "high".into(),
            }),
            limited_store: None,
            instance_id: instance_id.into(),
            harness: Box::new(harness),
            generation: 1,
            idle_since: None,
            attachment_quiet_since: None,
            context: LiveContext::default(),
            given: None,
            skills: None,
            goals_omitted_for: None,
            suggestion: None,
            env_stale,
            free_models_stale: false,
            kill_wanted: None,
            live_list_unanswered: false,
            in_cgroup: false,
            deferred_fork_discard: None,
        }
    }

    fn test_service(label: &str) -> (Service, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-slots-{label}-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("lever.sqlite"), 1).unwrap();
        let service = Service::new(
            store,
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        (service, dir)
    }

    #[test]
    fn one_cleanup_pass_shares_the_process_table_across_departures() {
        use crate::sys::{spawn_harness, start_time, take_process_scans_for_test};

        if !crate::sys::in_reaper_test() {
            return;
        }
        let (mut service, dir) = test_service("departures");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let mut background = Vec::new();
        for i in 0..10 {
            let (mut harness, _) = StubHarness::new(None);
            harness.pid = Some(u32::MAX - i);
            service.harnesses.slots.insert(
                HarnessKey::Thread(format!("active-{i}")),
                managed("instance", harness, false, false),
            );
            let thread = format!("ended-{i}");
            if i % 2 == 0 {
                let running = spawn_harness("cat", &[], &[], &[]).unwrap();
                let pid = running.id();
                service
                    .cgroups
                    .record_fallback_process(&thread, pid, start_time(pid).unwrap());
                background.push((thread.clone(), running));
            }
            let mut child = spawn_harness("cat", &[], &[], &[]).unwrap();
            let stdout = child.stdout.take().unwrap();
            let pid = child.id();
            let started = start_time(pid).unwrap();
            child.wait().unwrap();
            service.cgroups.record_fallback_process(&thread, pid, started);
            service.cgroups.retire(&thread, None);
            service.harnesses.depart(
                &HarnessKey::Thread(thread),
                "instance",
                vec![Departing::new(child, stdout)],
            );
        }
        take_process_scans_for_test();
        service.advance_departures(&mut log);
        let scans = take_process_scans_for_test();
        assert!(service.harnesses.departures.is_empty());
        assert_eq!(service.cgroups.retired_threads().count(), background.len());
        for (thread, mut running) in background {
            assert!(service.cgroups.retired(&thread));
            running.wait().unwrap();
            service.retired_child_exited(&thread);
            assert!(!service.cgroups.retired(&thread));
        }
        assert!(scans <= 1, "{scans} process table scans in one departure pass");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_cleanup_pass_revisits_a_late_fork_without_task_child_lists() {
        late_fork(LateFork::Stop);
    }

    #[test]
    fn one_cleanup_pass_revisits_a_late_fork_at_shutdown() {
        late_fork(LateFork::Shutdown);
    }

    #[test]
    fn one_cleanup_pass_keeps_a_late_fork_at_idle_exit_for_archive() {
        late_fork(LateFork::Archive);
    }

    #[test]
    fn one_cleanup_pass_follows_a_late_child_into_its_own_group() {
        late_fork(LateFork::NewGroup);
    }

    #[test]
    fn one_cleanup_pass_revisits_a_probe_after_unexpected_exit() {
        late_fork(LateFork::Probe);
    }

    #[test]
    fn one_cleanup_pass_revisits_a_title_or_image_harness() {
        late_fork(LateFork::Ephemeral);
    }

    #[test]
    fn one_cleanup_pass_retries_a_probe_worker_that_detached_before_stop() {
        late_fork(LateFork::DetachedProbe);
    }

    #[test]
    fn one_cleanup_pass_never_waits_again_for_a_child_that_cannot_stop() {
        late_fork(LateFork::RefusesSignals);
    }

    #[test]
    fn one_cleanup_pass_reaches_cgroup_kill_without_waiting_for_denied_signals() {
        late_fork(LateFork::RefusesInCgroup);
    }

    enum LateFork {
        RefusesInCgroup,
        RefusesSignals,
        Stop,
        Shutdown,
        Archive,
        NewGroup,
        Probe,
        Ephemeral,
        DetachedProbe,
    }

    fn late_fork(ending: LateFork) {
        use crate::harness::HarnessFactory;
        use crate::sys;

        if !sys::in_reaper_test() {
            return;
        }
        let refused = matches!(ending, LateFork::RefusesSignals | LateFork::RefusesInCgroup);
        let detached_probe = matches!(ending, LateFork::DetachedProbe);
        if !refused && !detached_probe {
            sys::disable_child_lists_for_test();
        }
        let (mut service, dir) = test_service("late-fork");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let start = dir.join("start");
        let record = dir.join("child");
        let script = match ending {
            LateFork::Archive => r#"sleep 30 & echo $! > "$CHILD"; while read line; do :; done"#,
            LateFork::NewGroup | LateFork::DetachedProbe => {
                r#"setsid sh -c 'echo $$ > "$CHILD"; exec sleep 30' & wait"#
            }
            LateFork::Probe => r#"printf partial; sleep 30 & echo $! > "$CHILD""#,
            _ => r#"sleep 30 & echo $! > "$CHILD"; wait"#,
        };
        let config = HarnessConfig {
            id: "instance".into(),
            name: "Fixture".into(),
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                format!(r#"while [ ! -e "$START" ]; do sleep 0.01; done; {script}"#),
            ],
            env: vec![
                ("START".into(), start.to_string_lossy().into_owned()),
                ("CHILD".into(), record.to_string_lossy().into_owned()),
            ],
            watch_paths: Vec::new(),
            kind: crowbar_protocol::lever::HarnessKind::Acp,
        };
        let mut slot = managed("instance", StubHarness::new(None).0, false, false);
        slot.harness = ProductionHarnessFactory
            .spawn(&config, HarnessLaunchOptions::default())
            .ok()
            .unwrap();
        let pid = slot.harness.pid().unwrap();
        let started = slot.harness.start_time().unwrap();
        let cgroup = matches!(ending, LateFork::RefusesInCgroup).then(|| {
            let root = dir.join("groups");
            std::fs::create_dir(&root).unwrap();
            std::fs::write(root.join("cgroup.procs"), "").unwrap();
            service.cgroups = crate::cgroup::CgroupManager::init(root, &mut log);
            let group = service.cgroups.prepare_work("thread", None, None).unwrap().unwrap();
            let file = group.join("cgroup.kill");
            std::fs::write(&file, "").unwrap();
            slot.in_cgroup = true;
            file
        });
        let key = if matches!(ending, LateFork::Probe | LateFork::Ephemeral | LateFork::DetachedProbe) {
            HarnessKey::Probe("instance".into())
        } else {
            if cgroup.is_none() {
                service.cgroups.record_fallback_process("thread", pid, started);
            }
            HarnessKey::Thread("thread".into())
        };
        service.harnesses.slots.insert(key.clone(), slot);
        let mut sibling = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        let mut other = StubHarness::new(None).0;
        other.pid = Some(sibling.id());
        service.harnesses.slots.insert(
            HarnessKey::Thread("other".into()),
            managed("instance", other, false, false),
        );
        sys::take_process_scans_for_test();
        let mut pass = sys::cleanup_pass();
        assert!(sys::has_live_in_process_group(pid, started, &[]));
        std::fs::write(start, "").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let child: u32 = loop {
            if let Some(pid) = std::fs::read_to_string(&record)
                .ok()
                .and_then(|s| s.trim().parse().ok())
            {
                break pid;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        };
        let group = if matches!(ending, LateFork::NewGroup | LateFork::DetachedProbe) {
            child
        } else {
            pid
        };
        assert_eq!(sys::process_group(child), Some(group));
        if let Some(file) = &cgroup {
            std::fs::write(file.with_file_name("cgroup.procs"), format!("{pid}\n{child}\n")).unwrap();
        }
        if refused || detached_probe {
            sys::REFUSE_SIGNALS_TO.set(Some(child));
        }
        let mut tail = None;
        if matches!(ending, LateFork::Probe) {
            while !service.harnesses.has_exited(&key) {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            service.harnesses.harness_mut(&key).unwrap().on_readable();
            tail = service
                .reap_exited_slot(&key, &mut log)
                .off_protocol
                .map(|said| said.tail);
        } else if matches!(ending, LateFork::Ephemeral | LateFork::DetachedProbe) {
            let run = service.harnesses.slots.remove(&key).unwrap();
            service.kill_ephemeral_harness(run.harness);
        } else if matches!(ending, LateFork::Archive) {
            service.stop_harness_slot(&key, "after idle timeout", &mut log);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !service.departing_pids_of(&key).is_empty() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
                service.advance_departures(&mut log);
            }
            drop(pass);
            assert_eq!(sys::take_process_scans_for_test(), 1);
            assert!(!sys::pid_is_dead(child));
            pass = sys::cleanup_pass();
            assert!(service.stop_process_group("thread"));
            service.end_thread_slot("thread", "on thread archive", &mut log);
        } else {
            service.end_thread_slot("thread", "on Stop", &mut log);
        }
        drop(pass);
        assert!(sys::take_process_scans_for_test() <= 1);
        let poll_timeout = service.poll_timeout_ms();
        let pending = service.harnesses.held_kills.len();
        if let Some(file) = &cgroup {
            assert_eq!(std::fs::read_to_string(file).unwrap(), "1\n");
        }
        let mut replacement = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        service
            .cgroups
            .record_fallback_process("thread", replacement.id(), sys::start_time(replacement.id()).unwrap());
        if matches!(ending, LateFork::Shutdown) {
            service.shutdown(&mut log).unwrap();
        } else {
            let deadline = Instant::now() + Duration::from_secs(5);
            while (service.next_departure_wait().is_some() || !refused && !sys::pid_is_dead(child))
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
                service.frames_on_wake(&mut log);
                assert!(sys::take_process_scans_for_test() <= 1);
                if detached_probe && service.harnesses.held_kills.is_empty() {
                    sys::REFUSE_SIGNALS_TO.set(None);
                    assert!(service.cgroups.thread_id_for_pid(child).is_none());
                    assert!(!service.cgroups.ending_processes_for("thread"));
                }
            }
            assert!(service.next_departure_wait().is_none());
        }
        let survived = !sys::pid_is_dead(child);
        sys::REFUSE_SIGNALS_TO.set(None);
        if survived {
            sys::signal_pid(child, libc::SIGKILL);
        }
        assert!(sibling.try_wait().unwrap().is_none());
        assert!(replacement.try_wait().unwrap().is_none());
        sibling.wait().unwrap();
        replacement.wait().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        if refused {
            assert!(survived);
            assert_eq!(sys::REFUSED_STOPS.get(), 1);
            assert_eq!(pending, usize::from(cgroup.is_none()));
        } else {
            assert!(!survived, "a child forked after the shared scan survived teardown");
        }
        if detached_probe {
            assert_eq!(sys::REFUSED_STOPS.get(), 1);
        }
        if matches!(ending, LateFork::Probe) {
            assert_eq!(tail.as_deref(), Some("partial"));
        }
        if !matches!(ending, LateFork::Archive | LateFork::RefusesInCgroup) {
            assert!((0..=1000).contains(&poll_timeout));
        }
    }

    #[test]
    fn one_cleanup_pass_excludes_a_project_action_from_retired_harness_work() {
        use crate::sys;

        if !sys::in_reaper_test() {
            return;
        }
        let (mut service, dir) = test_service("action");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let root = dir.join("groups");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("cgroup.procs"), "").unwrap();
        service.cgroups = crate::cgroup::CgroupManager::init(root, &mut log);
        let group = service.cgroups.prepare_work("thread", None, None).unwrap().unwrap();
        std::fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        let action = group.join("project-action");
        std::fs::create_dir(&action).unwrap();
        let mut running = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        std::fs::write(action.join("cgroup.procs"), running.id().to_string()).unwrap();
        service.cgroups.prune_fallback_groups("thread", &[]);
        assert!(service.retirement("thread").confirmed().is_none());
        assert!(service.threads_with_processes().next().is_none());
        assert!(!service.stop_process_group("thread"));
        std::fs::write(group.join("cgroup.procs"), running.id().to_string()).unwrap();
        std::fs::write(action.join("cgroup.procs"), "").unwrap();
        assert_eq!(service.retirement("thread").confirmed().unwrap().1, Some(1));
        assert!(service.stop_process_group("thread"));
        running.wait().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_cleanup_pass_rechecks_a_closing_bridge_before_stopping_a_new_harness() {
        use crate::sys;
        use std::io::{BufRead, BufReader};
        use std::os::fd::AsRawFd;

        if !sys::in_reaper_test() {
            return;
        }
        let (mut service, dir) = test_service("bridge");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let key = HarnessKey::Thread("thread".into());
        let mut harness = sys::spawn_harness(
            "sh",
            &[
                "-c".into(),
                "sh -c 'printf crowbar-lever > /proc/self/comm; echo $$; kill -STOP $$' &".into(),
            ],
            &[],
            &[],
        )
        .unwrap();
        let pid = harness.id();
        service
            .cgroups
            .record_fallback_process("thread", pid, sys::start_time(pid).unwrap());
        let mut stdout = harness.stdout.take().unwrap();
        let mut line = String::new();
        BufReader::new(&mut stdout).read_line(&mut line).unwrap();
        let bridge = line.trim().parse().unwrap();
        sys::set_nonblocking(stdout.as_raw_fd()).unwrap();
        assert_eq!(sys::process_command(bridge).as_deref(), Some("crowbar-lever"));
        harness.wait().unwrap();
        service
            .harnesses
            .depart(&key, "instance", vec![Departing::new(harness, stdout)]);
        service.advance_departures(&mut log);
        let while_closing = service.threads_with_processes().count();
        let preview = service.retirement("thread").confirmed().is_some();
        let mut replacement = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        let mut slot = StubHarness::new(None).0;
        slot.pid = Some(replacement.id());
        service
            .harnesses
            .slots
            .insert(key, managed("instance", slot, false, false));
        service
            .cgroups
            .record_fallback_process("thread", replacement.id(), sys::start_time(replacement.id()).unwrap());
        sys::signal_pid(bridge, libc::SIGKILL);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !sys::pid_is_dead(bridge) {
            assert!(Instant::now() < deadline);
            service.harvest_reaped_orphans();
            std::thread::yield_now();
        }
        assert!(!service.cgroups.retired("thread"));
        assert!(service.threads_with_processes().next().is_none());
        assert!(!service.stop_process_group("thread"));
        assert_eq!(
            service.classify_sender(cleanup::peer(replacement.id())),
            crate::service::RequestSender::Thread("thread".into())
        );
        assert!(replacement.try_wait().unwrap().is_none());
        replacement.wait().unwrap();
        assert_eq!(while_closing, 0);
        assert!(!preview);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_cleanup_pass_shares_the_process_table_across_unexpected_exits() {
        simultaneous_exits(false);
    }

    #[test]
    fn one_cleanup_pass_shares_the_process_table_across_harness_stdout_eofs() {
        simultaneous_exits(true);
    }

    fn simultaneous_exits(stdout_closed: bool) {
        use crate::harness::HarnessFactory;
        use crate::sys::take_process_scans_for_test;

        if !crate::sys::in_reaper_test() {
            return;
        }
        let (mut service, dir) = test_service("exits");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let records = dir.join("children");
        let config = HarnessConfig {
            id: "instance".into(),
            name: "Fixture".into(),
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                if stdout_closed {
                    r#"exec >/dev/null; sleep 30 & echo $! >> "$RECORDS""#
                } else {
                    r#"sleep 30 & echo $! >> "$RECORDS""#
                }
                .into(),
            ],
            env: vec![("RECORDS".into(), records.to_string_lossy().into_owned())],
            watch_paths: Vec::new(),
            kind: crowbar_protocol::lever::HarnessKind::Acp,
        };
        for i in 0..5 {
            let thread = format!("exited-{i}");
            let mut slot = managed("instance", StubHarness::new(None).0, false, false);
            slot.harness = ProductionHarnessFactory
                .spawn(&config, HarnessLaunchOptions::default())
                .ok()
                .unwrap();
            let pid = slot.harness.pid().unwrap();
            service
                .cgroups
                .record_fallback_process(&thread, pid, slot.harness.start_time().unwrap());
            let deadline = Instant::now() + Duration::from_secs(10);
            while !slot.harness.has_exited() {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            service.harnesses.slots.insert(HarnessKey::Thread(thread), slot);
        }
        let children: Vec<u32> = std::fs::read_to_string(records)
            .unwrap()
            .lines()
            .map(|line| line.parse().unwrap())
            .collect();
        assert_eq!(children.len(), 5);
        assert!(children.iter().all(|&child| !crate::sys::pid_is_dead(child)));
        take_process_scans_for_test();
        if stdout_closed {
            let harnesses = service.harness_poll_fds();
            let mut fds: Vec<_> = harnesses
                .iter()
                .map(|harness| libc::pollfd {
                    fd: harness.stdout_fd.unwrap(),
                    events: libc::POLLIN,
                    revents: 0,
                })
                .collect();
            let _pass = crate::server::poll_service(&mut fds, 0).unwrap();
            assert_eq!(fds.len(), children.len());
            assert!(fds.iter().all(|fd| fd.revents & libc::POLLHUP != 0));
            let stdout = harnesses.into_iter().enumerate().map(|(i, harness)| (harness.key, i));
            crate::server::read_harness_output(&mut service, &mut log, &fds, stdout, false);
            assert!(service.harnesses.slots.is_empty());
            service.frames_on_wake(&mut log);
        } else {
            service.reap_exited_harnesses(&mut log);
        }
        let scans = take_process_scans_for_test();
        assert!(service.harnesses.slots.is_empty());
        let deadline = Instant::now() + Duration::from_secs(5);
        while children.iter().any(|&child| !crate::sys::pid_is_dead(child)) {
            assert!(Instant::now() < deadline, "a child survived its harness");
            service.frames_on_wake(&mut log);
            assert!(take_process_scans_for_test() <= 1);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(scans <= 1, "{scans} process table scans in one exit pass");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_share_preserves_report_time_only_until_background_work_changes() {
        let (mut service, dir) = test_service("share-report");
        service.wake_quiet = crate::service::DEFAULT_WAKE_QUIET;
        let key = HarnessKey::Thread("thread".into());
        let before = Instant::now().checked_sub(Duration::from_secs(30)).unwrap();
        for last_change in [before, Instant::now()] {
            let (mut harness, _) = StubHarness::new(None);
            harness.background_work_changed_at = Some(last_change);
            let mut slot = managed("inst", harness, false, false);
            slot.idle_since = Some(before);
            service.harnesses.slots.insert(key.clone(), slot);
            service.harnesses.hold_for_attachment(&key);
            service.harnesses.hold_for_attachment(&key);
            assert!(service.slot_idle_remaining(&key).is_none());
            service.refresh_idle_timer(&key);
            assert_eq!(service.slot_report_wait(&key).unwrap().is_zero(), last_change == before);
            assert!(
                service.harnesses.slots[&key]
                    .idle_since
                    .is_some_and(|since| since > before)
            );
            service.harnesses.note_active(&key, true);
            assert!(service.harnesses.quiet_for(&key).is_none());
            service.harnesses.hold_for_attachment(&key);
            assert!(service.harnesses.quiet_for(&key).is_some());
            assert!(service.slot_idle_remaining(&key).is_none());
            assert!(!service.slot_report_wait(&key).unwrap().is_zero());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_lost_route_can_only_retire_the_matching_idle_session() {
        use crowbar_protocol::lever::ActState;

        let (mut service, dir) = test_service("reconnect");
        let thread = "t-idle";
        let key = HarnessKey::Thread(thread.into());
        let resumable = |service: &Service| service.resumable_idle_slot(&key, "inst", "session").is_some();
        let idle = || {
            let (mut harness, _) = StubHarness::new(None);
            harness.session = Some("session".into());
            harness.resumable = true;
            harness
        };
        let guards: &[fn(&mut StubHarness)] = &[
            |h| h.resumable = false,
            |h| h.initialized = false,
            |h| h.wants_write = true,
            |h| h.probing = true,
            |h| h.background_archive = true,
            |h| h.background = true,
            |h| h.background_work_changed_at = Some(Instant::now()),
            |h| h.scheduling = true,
            |h| {
                h.scheduled = Some(Arc::new(
                    serde_json::from_value(serde_json::json!({
                        "wait": "w-scheduled", "thread": "t-idle", "on": "session", "what": "Check the build"
                    }))
                    .unwrap(),
                ));
            },
        ];
        for guard in guards {
            let mut harness = idle();
            guard(&mut harness);
            let mut slot = managed("inst", harness, false, false);
            slot.idle_since = Some(Instant::now());
            service.harnesses.slots.insert(key.clone(), slot);
            assert!(!resumable(&service));
        }
        let mut limited = managed("inst", idle(), false, true);
        limited.idle_since = Some(Instant::now());
        service.harnesses.slots.insert(key.clone(), limited);
        assert!(!resumable(&service));
        let mut stopping = managed("inst", idle(), false, false);
        stopping.idle_since = Some(Instant::now());
        stopping.kill_wanted = Some("stopping");
        service.harnesses.slots.insert(key.clone(), stopping);
        assert!(!resumable(&service));
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("inst", idle(), false, false));
        assert!(!resumable(&service));
        service.refresh_idle_timers();
        assert!(resumable(&service));
        assert!(service.resumable_idle_slot(&key, "other", "session").is_none());
        assert!(service.resumable_idle_slot(&key, "inst", "other").is_none());
        assert!(!service.lost_idle_connection(&key, "inst", "session"));
        service
            .turns
            .note_moved_command(thread, 1, None, "shell", &ActState::Background);
        assert!(!resumable(&service));
        service
            .turns
            .note_moved_command(thread, 1, None, "shell", &ActState::Stopped);
        assert!(resumable(&service));
        let processes = &mut service.harnesses.slots.get_mut(&key).unwrap().processes;
        processes.begin(1);
        processes.check();
        assert!(!resumable(&service));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_turn_opened_under_stop_cannot_release_the_group_while_another_command_is_ending() {
        let (mut service, dir) = test_service("held");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let thread = "t-held";
        service
            .store
            .create_discovered_thread(thread, "Book", "/tmp", "inst", "OpenCode", "book", "ask-first", 1, 1)
            .unwrap();
        service.store.begin_harness_turn(thread, "", 1).unwrap();
        service
            .store
            .finish_turn(thread, 1, &crowbar_protocol::lever::TurnState::Done, None, 2)
            .unwrap();
        service.turns.note_subagent_thread(thread.into());
        let key = HarnessKey::Thread(thread.into());
        let (mut harness, _) = StubHarness::new(Some("store:a"));
        let mut leader = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        harness.pid = Some(leader.id());
        harness.session = Some("book".into());
        service
            .harnesses
            .slots
            .insert(key, managed("inst", harness, false, false));
        service.begin_process_tracking(thread, 1);
        for command in ["one", "two"] {
            service
                .turns
                .note_moved_command(thread, 1, None, command, &crowbar_protocol::lever::ActState::Background);
        }
        service.stop_turn(thread, None, true, &mut log);
        assert!(!service.stop_process_group(thread));
        assert!(service.ending_process_group(thread));
        service
            .turns
            .note_moved_command(thread, 1, None, "one", &crowbar_protocol::lever::ActState::Stopped);
        assert_eq!(
            service.turn_for_session_update(thread, true, &mut Vec::new(), &mut log),
            Some(2)
        );
        assert!(service.turns.take_working_turn(thread).unwrap().stop_asked.is_some());
        service
            .turns
            .note_moved_command(thread, 1, None, "two", &crowbar_protocol::lever::ActState::Stopped);
        let ending = service.stopped_command_groups();
        drop(leader.stdin.take());
        assert!(leader.wait().unwrap().success());
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(ending, [thread]);
    }

    #[test]
    fn a_held_report_stops_a_process_reported_before_the_turn_can_be_saved() {
        check_held_report_process(ProcessArrival::Deferred, Some(libc::SIGTERM));
    }

    #[test]
    fn a_held_report_stops_a_process_reported_after_the_turn_is_saved() {
        check_held_report_process(ProcessArrival::Recovered, Some(libc::SIGTERM));
    }

    #[test]
    fn a_held_report_stops_a_process_first_reported_after_its_stop_deadline() {
        check_held_report_process(ProcessArrival::Overdue, Some(libc::SIGKILL));
    }

    #[test]
    fn a_held_reports_shell_keeps_its_process_after_an_independent_command() {
        let openings = [&[][..], &["pending"], &["pending", "working"], &["working"]];
        check_report_cases(openings.map(ProcessArrival::AfterHelper), Some(libc::SIGTERM));
    }

    #[test]
    fn an_update_without_a_command_opening_cannot_take_the_helpers_process() {
        check_held_report_process(ProcessArrival::UpdateOnly, None);
    }

    #[test]
    fn an_update_cannot_take_the_helpers_process_through_another_commands_opening() {
        check_report_cases(
            [
                ProcessArrival::AnotherOpening(Recovery::AfterProcess, "pending"),
                ProcessArrival::AnotherOpening(Recovery::AfterProcess, "working"),
                ProcessArrival::AnotherOpening(Recovery::AfterScan, "pending"),
                ProcessArrival::AnotherOpening(Recovery::AfterScan, "working"),
            ],
            None,
        );
    }

    #[test]
    fn an_update_cannot_use_another_commands_opening_when_the_process_arrives_after_recovery() {
        check_report_cases(
            ["pending", "working"].map(|state| ProcessArrival::AnotherOpening(Recovery::BeforeProcess, state)),
            None,
        );
    }

    #[test]
    fn a_held_reports_process_precedes_a_helper_starting_in_the_same_tick() {
        check_report_cases(
            [false, true].map(|scanned| ProcessArrival::BeforeHelper { scanned }),
            Some(libc::SIGTERM),
        );
    }

    #[test]
    fn a_held_reports_late_opening_event_keeps_the_process_that_started_during_the_report() {
        check_held_report_process(ProcessArrival::LateOpening(Recovery::AfterProcess), Some(libc::SIGTERM));
    }

    #[test]
    fn a_late_opening_keeps_its_process_when_the_report_recovers_before_the_command_moves() {
        check_held_report_process(
            ProcessArrival::LateOpening(Recovery::BeforeBackground),
            Some(libc::SIGTERM),
        );
    }

    #[test]
    fn a_late_opening_keeps_its_process_when_the_report_recovers_before_the_process_is_reported() {
        check_held_report_process(
            ProcessArrival::LateOpening(Recovery::BeforeProcess),
            Some(libc::SIGTERM),
        );
    }

    #[test]
    fn a_reused_call_does_not_inherit_a_finished_commands_late_opening() {
        check_held_report_process(ProcessArrival::LateOpening(Recovery::BeforeReuse), None);
    }

    #[test]
    fn a_pending_command_cannot_take_an_independent_server_scanned_before_recovery() {
        check_held_report_process(ProcessArrival::PendingServer { scanned: true }, None);
    }

    #[test]
    fn a_pending_command_cannot_take_an_independent_server_first_scanned_after_recovery() {
        check_held_report_process(ProcessArrival::PendingServer { scanned: false }, None);
    }

    #[test]
    fn a_pending_report_command_before_an_independent_helper_keeps_its_pid_after_recovery() {
        check_held_report_process(ProcessArrival::PendingBeforeHelper, Some(libc::SIGTERM));
    }

    enum Recovery {
        BeforeBackground,
        BeforeProcess,
        BeforeReuse,
        AfterScan,
        AfterProcess,
    }

    enum ProcessArrival {
        LateOpening(Recovery),
        PendingServer { scanned: bool },
        PendingBeforeHelper,
        Deferred,
        Recovered,
        Overdue,
        AfterHelper(&'static [&'static str]),
        UpdateOnly,
        AnotherOpening(Recovery, &'static str),
        BeforeHelper { scanned: bool },
    }

    #[test]
    fn a_recovered_report_command_late_act_is_stopped() {
        if !crate::sys::in_reaper_test() {
            return;
        }
        use crate::service::TurnDispatch;
        use crate::service::turns::WorkingTurn;
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        use std::process::{Command, Stdio};

        let (mut service, dir) = test_service("recovered-report-command-late-act");
        service.stop_timeout = Duration::from_secs(30);
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let thread = "t-held";
        service
            .store
            .create_discovered_thread(thread, "Book", "/tmp", "inst", "OpenCode", "book", "ask-first", 1, 1)
            .unwrap();
        service.store.begin_turn(thread, None, "First", None, 1).unwrap();
        service
            .store
            .finish_turn(thread, 1, &crowbar_protocol::lever::TurnState::Stopped, None, 2)
            .unwrap();
        service.turns.note_subagent_thread(thread.into());
        let key = HarnessKey::Thread(thread.into());
        let (mut harness, _) = StubHarness::new(Some("store:a"));
        let cat = |group| {
            Command::new("cat")
                .stdin(Stdio::piped())
                .process_group(group)
                .spawn()
                .unwrap()
        };
        let mut leader = cat(0);
        let pid = leader.id();
        harness.pid = Some(pid);
        harness.session = Some("book".into());
        service
            .cgroups
            .record_fallback_process(thread, pid, crate::sys::start_time(pid).unwrap());
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("inst", harness, false, false));
        service.begin_process_tracking(thread, 1);
        service.turns.session_ran(thread, 1);
        service.stop_turn(thread, None, true, &mut log);
        let meta = service.recorded().meta(thread).unwrap().unwrap();
        service.turns.begin_working_turn(
            thread.into(),
            WorkingTurn::harness(2, meta, TurnDispatch::WaitingForSession),
        );
        service.turns.take_working_turn(thread);
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER fail_insert BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
        service.apply_harness_event(
            &key,
            HarnessEvent::TextChunk {
                thread_id: thread.into(),
                text: "Starting.".into(),
            },
            &mut log,
        );
        assert!(service.turns.has_unrecorded_report(thread));
        db.execute_batch("DROP TRIGGER fail_insert;").unwrap();
        service.apply_harness_event(
            &key,
            HarnessEvent::TextChunk {
                thread_id: thread.into(),
                text: "Recovered.".into(),
            },
            &mut log,
        );
        assert_eq!(service.turns.working_turn_number(thread), Some(2));
        let group = pid.try_into().unwrap();
        let mut child = cat(group);
        wait_for_later_process_tick(crate::sys::start_time(child.id()).unwrap());
        service.apply_harness_event(
            &key,
            HarnessEvent::Act {
                thread_id: thread.into(),
                harness_call_id: "check".into(),
                is_new: true,
                kind: Some("command".into()),
                title: None,
                state: Some("working".into()),
                detail: None,
            },
            &mut log,
        );
        service.apply_harness_event(
            &key,
            HarnessEvent::Act {
                thread_id: thread.into(),
                harness_call_id: "check".into(),
                is_new: false,
                kind: Some("command".into()),
                title: None,
                state: Some("background".into()),
                detail: None,
            },
            &mut log,
        );
        service.apply_harness_event(
            &key,
            HarnessEvent::CommandProcess {
                thread_id: thread.into(),
                harness_subagent_id: None,
                harness_call_id: "check".into(),
                pid: child.id(),
            },
            &mut log,
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut rejected = false;
        while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            rejected = service
                .process_changes()
                .iter()
                .any(|(_, change)| change.call == "check" && change.state == crowbar_protocol::lever::ActState::Failed);
            if rejected {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let exit = child.wait().unwrap();
        assert!(leader.wait().unwrap().success());
        std::fs::remove_dir_all(dir).unwrap();
        assert!(!rejected, "recovered report command was wrongly marked Failed");
        assert_eq!(exit.signal(), Some(libc::SIGTERM), "child received {:?}", exit.signal());
    }

    #[test]
    fn a_recovered_report_command_without_kind_is_stopped() {
        if !crate::sys::in_reaper_test() {
            return;
        }
        use crate::service::TurnDispatch;
        use crate::service::turns::WorkingTurn;
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        use std::process::{Command, Stdio};

        let (mut service, dir) = test_service("recovered-report-command-without-kind");
        service.stop_timeout = Duration::from_secs(30);
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let thread = "t-held";
        service
            .store
            .create_discovered_thread(thread, "Book", "/tmp", "inst", "OpenCode", "book", "ask-first", 1, 1)
            .unwrap();
        service.store.begin_turn(thread, None, "First", None, 1).unwrap();
        service
            .store
            .finish_turn(thread, 1, &crowbar_protocol::lever::TurnState::Stopped, None, 2)
            .unwrap();
        service.turns.note_subagent_thread(thread.into());
        let key = HarnessKey::Thread(thread.into());
        let (mut harness, _) = StubHarness::new(Some("store:a"));
        let cat = |group| {
            Command::new("cat")
                .stdin(Stdio::piped())
                .process_group(group)
                .spawn()
                .unwrap()
        };
        let mut leader = cat(0);
        let pid = leader.id();
        harness.pid = Some(pid);
        harness.session = Some("book".into());
        service
            .cgroups
            .record_fallback_process(thread, pid, crate::sys::start_time(pid).unwrap());
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("inst", harness, false, false));
        service.begin_process_tracking(thread, 1);
        service.turns.session_ran(thread, 1);
        service.stop_turn(thread, None, true, &mut log);
        let meta = service.recorded().meta(thread).unwrap().unwrap();
        service.turns.begin_working_turn(
            thread.into(),
            WorkingTurn::harness(2, meta, TurnDispatch::WaitingForSession),
        );
        service.turns.take_working_turn(thread);
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER fail_insert BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
        service.apply_harness_event(
            &key,
            HarnessEvent::TextChunk {
                thread_id: thread.into(),
                text: "Starting.".into(),
            },
            &mut log,
        );
        assert!(service.turns.has_unrecorded_report(thread));
        db.execute_batch("DROP TRIGGER fail_insert;").unwrap();
        service.apply_harness_event(
            &key,
            HarnessEvent::TextChunk {
                thread_id: thread.into(),
                text: "Recovered.".into(),
            },
            &mut log,
        );
        assert_eq!(service.turns.working_turn_number(thread), Some(2));
        service.apply_harness_event(
            &key,
            HarnessEvent::Act {
                thread_id: thread.into(),
                harness_call_id: "check".into(),
                is_new: true,
                kind: None,
                title: None,
                state: Some("background".into()),
                detail: None,
            },
            &mut log,
        );
        let group = pid.try_into().unwrap();
        let mut child = cat(group);
        service.apply_harness_event(
            &key,
            HarnessEvent::CommandProcess {
                thread_id: thread.into(),
                harness_subagent_id: None,
                harness_call_id: "check".into(),
                pid: child.id(),
            },
            &mut log,
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut rejected = false;
        while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            rejected = service
                .process_changes()
                .iter()
                .any(|(_, change)| change.call == "check" && change.state == crowbar_protocol::lever::ActState::Failed);
            if rejected {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let exit = child.wait().unwrap();
        assert!(leader.wait().unwrap().success());
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            !rejected,
            "recovered report command (kind: None) was wrongly marked Failed"
        );
        assert_eq!(exit.signal(), Some(libc::SIGTERM), "child received {:?}", exit.signal());
    }

    #[test]
    fn a_pending_report_command_survives_a_later_forgotten_report() {
        if !crate::sys::in_reaper_test() {
            return;
        }
        use crate::harness::TurnOutcome;
        use crate::service::TurnDispatch;
        use crate::service::turns::WorkingTurn;
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        use std::process::{Command, Stdio};

        let (mut service, dir) = test_service("pending-report-command-forgotten-report");
        service.stop_timeout = Duration::from_secs(30);
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let thread = "t-held";
        service
            .store
            .create_discovered_thread(thread, "Book", "/tmp", "inst", "OpenCode", "book", "ask-first", 1, 1)
            .unwrap();
        service.store.begin_turn(thread, None, "First", None, 1).unwrap();
        service
            .store
            .finish_turn(thread, 1, &crowbar_protocol::lever::TurnState::Stopped, None, 2)
            .unwrap();
        service.turns.note_subagent_thread(thread.into());
        let key = HarnessKey::Thread(thread.into());
        let (mut harness, _) = StubHarness::new(Some("store:a"));
        let cat = |group| {
            Command::new("cat")
                .stdin(Stdio::piped())
                .process_group(group)
                .spawn()
                .unwrap()
        };
        let mut leader = cat(0);
        let pid = leader.id();
        harness.pid = Some(pid);
        harness.session = Some("book".into());
        service
            .cgroups
            .record_fallback_process(thread, pid, crate::sys::start_time(pid).unwrap());
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("inst", harness, false, false));
        service.begin_process_tracking(thread, 1);
        service.turns.session_ran(thread, 1);
        service.stop_turn(thread, None, true, &mut log);
        let meta = service.recorded().meta(thread).unwrap().unwrap();
        service.turns.begin_working_turn(
            thread.into(),
            WorkingTurn::harness(2, meta, TurnDispatch::WaitingForSession),
        );
        service.turns.take_working_turn(thread);
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER fail_insert BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
        service.apply_harness_event(
            &key,
            HarnessEvent::Act {
                thread_id: thread.into(),
                harness_call_id: "check".into(),
                is_new: true,
                kind: Some("command".into()),
                title: None,
                state: Some("pending".into()),
                detail: None,
            },
            &mut log,
        );
        assert!(service.turns.has_unrecorded_report(thread));
        db.execute_batch("DROP TRIGGER fail_insert;").unwrap();
        service.apply_harness_event(
            &key,
            HarnessEvent::TextChunk {
                thread_id: thread.into(),
                text: "Report 1.".into(),
            },
            &mut log,
        );
        assert_eq!(service.turns.working_turn_number(thread), Some(2));
        service.apply_harness_event(
            &key,
            HarnessEvent::OwnTurnFinished {
                thread_id: thread.into(),
                outcome: TurnOutcome::Stopped,
            },
            &mut log,
        );
        assert_eq!(service.turns.working_turn_number(thread), None);
        db.execute_batch(
            "CREATE TRIGGER fail_insert BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
        service.apply_harness_event(
            &key,
            HarnessEvent::TextChunk {
                thread_id: thread.into(),
                text: "Report 2.".into(),
            },
            &mut log,
        );
        assert!(service.turns.has_unrecorded_report(thread));
        service.apply_harness_event(
            &key,
            HarnessEvent::Act {
                thread_id: thread.into(),
                harness_call_id: "check".into(),
                is_new: false,
                kind: None,
                title: None,
                state: Some("background".into()),
                detail: None,
            },
            &mut log,
        );
        service.apply_harness_event(
            &key,
            HarnessEvent::OwnTurnFinished {
                thread_id: thread.into(),
                outcome: TurnOutcome::Stopped,
            },
            &mut log,
        );
        let group = pid.try_into().unwrap();
        let mut child = cat(group);
        service.apply_harness_event(
            &key,
            HarnessEvent::CommandProcess {
                thread_id: thread.into(),
                harness_subagent_id: None,
                harness_call_id: "check".into(),
                pid: child.id(),
            },
            &mut log,
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut rejected = false;
        while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            rejected = service
                .process_changes()
                .iter()
                .any(|(_, change)| change.call == "check" && change.state == crowbar_protocol::lever::ActState::Failed);
            if rejected {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let exit = child.wait().unwrap();
        assert!(leader.wait().unwrap().success());
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            !rejected,
            "pending command lost its opening after later report was forgotten"
        );
        assert_eq!(exit.signal(), Some(libc::SIGTERM), "child received {:?}", exit.signal());
    }

    fn wait_for_later_process_tick(earlier: u64) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while crate::sys::boot_ticks() <= earlier {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn check_pending_server(
        service: &mut Service,
        log: &mut Log,
        thread: &str,
        group: i32,
        db: &rusqlite::Connection,
        scanned: bool,
    ) {
        use std::io::{BufRead, BufReader};
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        let mut server = Command::new("python3")
            .args([
                "-c",
                "import socket,sys\ns=socket.create_server(('127.0.0.1',0))\nprint('up',flush=True)\nsys.stdin.read()",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .process_group(group)
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(server.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "up");
        let id = (server.id(), crate::sys::start_time(server.id()).unwrap());
        let scan = |service: &mut Service, log: &mut Log| {
            service.thread_processes(thread).unwrap().check();
            let deadline = Instant::now() + Duration::from_secs(3);
            while service.thread_processes(thread).unwrap().checking() {
                assert!(Instant::now() < deadline);
                service.record_process_changes(log);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        if scanned {
            scan(service, log);
        }
        db.execute_batch("DROP TRIGGER fail_insert;").unwrap();
        assert_eq!(
            service.turn_for_session_update(thread, true, &mut Vec::new(), log),
            Some(3)
        );
        scan(service, log);
        let owners = service.thread_processes(thread).unwrap().command_owners();
        assert!(server.wait().unwrap().success());
        assert_eq!(owners.get(&id), Some(&(2, Some("independent".into()))));
    }

    fn check_held_report_process(arrival: ProcessArrival, signal: Option<i32>) {
        check_report_cases([arrival], signal);
    }

    fn check_report_cases(cases: impl IntoIterator<Item = ProcessArrival>, signal: Option<i32>) {
        if !crate::sys::in_reaper_test() {
            return;
        }
        for arrival in cases {
            run_held_report_case(arrival, signal);
        }
    }

    fn run_held_report_case(arrival: ProcessArrival, signal: Option<i32>) {
        use crate::service::TurnDispatch;
        use crate::service::turns::WorkingTurn;
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        use std::process::{Command, Stdio};

        let (mut service, dir) = test_service("held-process");
        service.stop_timeout = Duration::from_secs(30);
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let thread = "t-held";
        service
            .store
            .create_discovered_thread(thread, "Book", "/tmp", "inst", "OpenCode", "book", "ask-first", 1, 1)
            .unwrap();
        service.store.begin_turn(thread, None, "First", None, 1).unwrap();
        service
            .store
            .finish_turn(thread, 1, &crowbar_protocol::lever::TurnState::Stopped, None, 2)
            .unwrap();
        service.turns.note_subagent_thread(thread.into());
        let key = HarnessKey::Thread(thread.into());
        let (mut harness, _) = StubHarness::new(Some("store:a"));
        let cat = |group| {
            Command::new("cat")
                .stdin(Stdio::piped())
                .process_group(group)
                .spawn()
                .unwrap()
        };
        let mut leader = cat(0);
        let pid = leader.id();
        harness.pid = Some(pid);
        harness.session = Some("book".into());
        service
            .cgroups
            .record_fallback_process(thread, pid, crate::sys::start_time(pid).unwrap());
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("inst", harness, false, false));
        service.begin_process_tracking(thread, 1);
        service.turns.session_ran(thread, 1);
        service.stop_turn(thread, None, true, &mut log);
        let helper_turn = if matches!(arrival, ProcessArrival::PendingServer { .. }) {
            service.store.begin_turn(thread, None, "Second", None, 3).unwrap();
            service
                .store
                .finish_turn(thread, 2, &crowbar_protocol::lever::TurnState::Done, None, 4)
                .unwrap();
            service.begin_process_tracking(thread, 2);
            2
        } else {
            1
        };
        let meta = service.recorded().meta(thread).unwrap().unwrap();
        service.turns.begin_working_turn(
            thread.into(),
            WorkingTurn::harness(2, meta, TurnDispatch::WaitingForSession),
        );
        service.turns.take_working_turn(thread);
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER fail_insert BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
        let command = |call: &str, state: &str, is_new| HarnessEvent::Act {
            thread_id: thread.into(),
            harness_call_id: call.into(),
            is_new,
            kind: Some("command".into()),
            title: None,
            state: Some(state.into()),
            detail: None,
        };
        let shell = |state, is_new| command("check", state, is_new);
        let starts_earlier = matches!(
            arrival,
            ProcessArrival::LateOpening(_) | ProcessArrival::AnotherOpening(..) | ProcessArrival::PendingBeforeHelper
        );
        if starts_earlier
            || matches!(
                arrival,
                ProcessArrival::AfterHelper(_) | ProcessArrival::UpdateOnly | ProcessArrival::PendingServer { .. }
            )
        {
            assert_eq!(
                service.turn_for_session_update(thread, true, &mut Vec::new(), &mut log),
                None
            );
            if matches!(arrival, ProcessArrival::PendingBeforeHelper) {
                service.apply_harness_event(&key, shell("pending", true), &mut log);
            }
            service
                .thread_processes(thread)
                .unwrap()
                .command(helper_turn, Some("independent"));
        }
        let group = pid.try_into().unwrap();
        if let ProcessArrival::PendingServer { scanned } = arrival {
            wait_for_later_process_tick(crate::sys::boot_ticks());
            service.apply_harness_event(&key, shell("pending", true), &mut log);
            wait_for_later_process_tick(crate::sys::boot_ticks());
            assert!(service.turns.has_unrecorded_report(thread));
            assert!(service.turns.report_command(thread, None, "check").is_some());
            check_pending_server(&mut service, &mut log, thread, group, &db, scanned);
            assert!(leader.wait().unwrap().success());
            std::fs::remove_dir_all(dir).unwrap();
            return;
        }
        let earlier = starts_earlier.then(|| cat(group));
        if let Some(child) = &earlier
            && !matches!(arrival, ProcessArrival::AnotherOpening(..))
        {
            wait_for_later_process_tick(crate::sys::start_time(child.id()).unwrap());
        }
        let opens = match arrival {
            ProcessArrival::PendingBeforeHelper => false,
            ProcessArrival::LateOpening(ref recovery) => {
                let state = if matches!(recovery, Recovery::AfterProcess) {
                    "working"
                } else {
                    "pending"
                };
                service.apply_harness_event(&key, shell(state, true), &mut log);
                false
            }
            ProcessArrival::AfterHelper(opening) => {
                for (index, state) in opening.iter().enumerate() {
                    service.apply_harness_event(&key, shell(state, index == 0), &mut log);
                }
                opening.is_empty()
            }
            ProcessArrival::UpdateOnly | ProcessArrival::AnotherOpening(..) => {
                if let ProcessArrival::AnotherOpening(_, state) = arrival {
                    let started = crate::sys::start_time(earlier.as_ref().unwrap().id()).unwrap();
                    service.apply_harness_event(&key, command("other", state, true), &mut log);
                    service
                        .thread_processes(thread)
                        .unwrap()
                        .start_last_prompt_at_for_test(started);
                }
                service.apply_harness_event(&key, shell("working", false), &mut log);
                false
            }
            _ => true,
        };
        let recover = |service: &mut Service, log: &mut Log| {
            assert!(service.turns.has_unrecorded_report(thread));
            db.execute_batch("DROP TRIGGER fail_insert;").unwrap();
            service.apply_harness_event(
                &key,
                HarnessEvent::TextChunk {
                    thread_id: thread.into(),
                    text: "Result.".into(),
                },
                log,
            );
            assert_eq!(service.turns.working_turn_number(thread), Some(2));
        };
        let before_background = matches!(
            arrival,
            ProcessArrival::LateOpening(Recovery::BeforeBackground) | ProcessArrival::PendingBeforeHelper
        );
        if before_background {
            recover(&mut service, &mut log);
        }
        let mut background = shell("background", opens);
        if matches!(arrival, ProcessArrival::PendingBeforeHelper)
            && let HarnessEvent::Act { kind, .. } = &mut background
        {
            *kind = None;
        }
        service.apply_harness_event(&key, background, &mut log);
        let mut child = earlier.unwrap_or_else(|| cat(group));
        let event = HarnessEvent::CommandProcess {
            thread_id: thread.into(),
            harness_subagent_id: None,
            harness_call_id: "check".into(),
            pid: child.id(),
        };
        let deferred = !matches!(
            arrival,
            ProcessArrival::Recovered
                | ProcessArrival::PendingBeforeHelper
                | ProcessArrival::AnotherOpening(Recovery::BeforeProcess, _)
                | ProcessArrival::Overdue
                | ProcessArrival::LateOpening(
                    Recovery::BeforeBackground | Recovery::BeforeProcess | Recovery::BeforeReuse
                )
        );
        if deferred {
            service.apply_harness_event(&key, event.clone(), &mut log);
        }
        if let ProcessArrival::BeforeHelper { .. } = arrival {
            let processes = service.thread_processes(thread).unwrap();
            processes.command(1, Some("independent"));
            processes.start_last_prompt_at_for_test(crate::sys::start_time(child.id()).unwrap());
        }
        if matches!(
            arrival,
            ProcessArrival::BeforeHelper { scanned: true } | ProcessArrival::AnotherOpening(Recovery::AfterScan, _)
        ) {
            service.thread_processes(thread).unwrap().check();
            let deadline = Instant::now() + Duration::from_secs(3);
            while service.thread_processes(thread).unwrap().checking() {
                assert!(Instant::now() < deadline);
                service.process_changes();
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if !before_background {
            recover(&mut service, &mut log);
        }
        if matches!(arrival, ProcessArrival::LateOpening(Recovery::BeforeReuse)) {
            service.apply_harness_event(&key, shell("done", false), &mut log);
            assert!(service.turns.command_owner(thread, "check").is_none());
            service.apply_harness_event(&key, shell("working", true), &mut log);
            service.apply_harness_event(&key, shell("background", false), &mut log);
            assert_eq!(service.turns.command_owner(thread, "check"), Some((2, None)));
        }
        if matches!(arrival, ProcessArrival::Overdue) {
            assert_eq!(
                service.turns.overdue_commands(Duration::ZERO),
                [(thread.into(), Some("check".into()))]
            );
            service.escalate_command_stop(thread, "check", &mut log);
        }
        if !deferred {
            service.apply_harness_event(&key, event, &mut log);
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut rejected = false;
        while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            rejected = service
                .process_changes()
                .iter()
                .any(|(_, change)| change.call == "check" && change.state == crowbar_protocol::lever::ActState::Failed);
            if rejected {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let exit = child.wait().unwrap();
        assert!(leader.wait().unwrap().success());
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(rejected, signal.is_none());
        assert_eq!(exit.signal(), signal);
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum ReportProcessScenario {
        OrdinaryLate,
        RecoveredTimely,
        RecoveredLate,
        OpeningRecoversLate,
        WorkingHelperThenProcess,
        PendingHelperWorkingThenProcess,
        RecoveredCommandThenLateCommand,
        RecoveredCommandThenDirectBackground,
        OrdinaryCommandThenLateCommand,
        OrdinaryCommandThenDirectBackground,
    }

    fn run_report_process_scenario(case: ReportProcessScenario) {
        use crate::service::TurnDispatch;
        use crate::service::turns::WorkingTurn;
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        use std::process::{Command, Stdio};

        if !crate::sys::in_reaper_test() {
            return;
        }
        let tick = |earlier: u64| {
            while crate::sys::boot_ticks() <= earlier + 1 {
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let (mut service, dir) = test_service("report-process-scenario");
        service.stop_timeout = Duration::from_secs(30);
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let thread = "t-report-process";
        service
            .store
            .create_discovered_thread(thread, "Book", "/tmp", "inst", "OpenCode", "book", "ask-first", 1, 1)
            .unwrap();
        service.store.begin_turn(thread, None, "First", None, 1).unwrap();
        service
            .store
            .finish_turn(thread, 1, &crowbar_protocol::lever::TurnState::Stopped, None, 2)
            .unwrap();
        service.turns.note_subagent_thread(thread.into());
        let key = HarnessKey::Thread(thread.into());
        let (mut harness, _) = StubHarness::new(Some("store:a"));
        let cat = |group| {
            Command::new("cat")
                .stdin(Stdio::piped())
                .process_group(group)
                .spawn()
                .unwrap()
        };
        let mut leader = cat(0);
        let pid = leader.id();
        harness.pid = Some(pid);
        harness.session = Some("book".into());
        service
            .cgroups
            .record_fallback_process(thread, pid, crate::sys::start_time(pid).unwrap());
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("inst", harness, false, false));
        service.begin_process_tracking(thread, 1);
        service.turns.session_ran(thread, 1);
        service.stop_turn(thread, None, true, &mut log);
        let meta = service.recorded().meta(thread).unwrap().unwrap();
        service.turns.begin_working_turn(
            thread.into(),
            WorkingTurn::harness(2, meta, TurnDispatch::WaitingForSession),
        );
        service.turns.take_working_turn(thread);
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        let held = !matches!(
            case,
            ReportProcessScenario::OrdinaryLate
                | ReportProcessScenario::OrdinaryCommandThenLateCommand
                | ReportProcessScenario::OrdinaryCommandThenDirectBackground
        );
        if held {
            db.execute_batch(
                "CREATE TRIGGER fail_insert BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .unwrap();
        }
        let act = |state: &str, is_new: bool| HarnessEvent::Act {
            thread_id: thread.into(),
            harness_call_id: "check".into(),
            is_new,
            kind: Some("command".into()),
            title: None,
            state: Some(state.into()),
            detail: None,
        };
        tick(crate::sys::boot_ticks());
        let first = service.turn_for_session_update(thread, true, &mut Vec::new(), &mut log);
        assert_eq!(first, (!held).then_some(2));
        assert_eq!(service.turns.has_unrecorded_report(thread), held);
        tick(crate::sys::boot_ticks());
        let recover = |service: &mut Service, log: &mut Log| {
            db.execute_batch("DROP TRIGGER fail_insert;").unwrap();
            service.apply_harness_event(
                &key,
                HarnessEvent::TextChunk {
                    thread_id: thread.into(),
                    text: "Result.".into(),
                },
                log,
            );
            assert_eq!(service.turns.working_turn_number(thread), Some(2));
        };
        let group: i32 = pid.try_into().unwrap();
        let process = |child: &std::process::Child| HarnessEvent::CommandProcess {
            thread_id: thread.into(),
            harness_subagent_id: None,
            harness_call_id: "check".into(),
            pid: child.id(),
        };
        let mut child;
        match case {
            ReportProcessScenario::OrdinaryLate
            | ReportProcessScenario::RecoveredLate
            | ReportProcessScenario::OpeningRecoversLate => {
                match case {
                    ReportProcessScenario::RecoveredLate => recover(&mut service, &mut log),
                    ReportProcessScenario::OpeningRecoversLate => {
                        db.execute_batch("DROP TRIGGER fail_insert;").unwrap()
                    }
                    _ => {}
                }
                tick(crate::sys::boot_ticks());
                child = cat(group);
                tick(crate::sys::start_time(child.id()).unwrap());
                service.apply_harness_event(&key, act("pending", true), &mut log);
                service.apply_harness_event(&key, act("working", false), &mut log);
                assert_eq!(service.turns.working_turn_number(thread), Some(2));
                service.apply_harness_event(&key, act("background", false), &mut log);
                service.apply_harness_event(&key, process(&child), &mut log);
            }
            ReportProcessScenario::RecoveredCommandThenLateCommand
            | ReportProcessScenario::RecoveredCommandThenDirectBackground
            | ReportProcessScenario::OrdinaryCommandThenLateCommand
            | ReportProcessScenario::OrdinaryCommandThenDirectBackground => {
                let other = |state: &str, is_new: bool| HarnessEvent::Act {
                    thread_id: thread.into(),
                    harness_call_id: "other".into(),
                    is_new,
                    kind: Some("command".into()),
                    title: None,
                    state: Some(state.into()),
                    detail: None,
                };
                service
                    .thread_processes(thread)
                    .unwrap()
                    .command(1, Some("independent"));
                tick(crate::sys::boot_ticks());
                service.apply_harness_event(&key, other("pending", true), &mut log);
                service.apply_harness_event(&key, other("working", false), &mut log);
                tick(crate::sys::boot_ticks());
                if held {
                    recover(&mut service, &mut log);
                }
                if matches!(
                    case,
                    ReportProcessScenario::RecoveredCommandThenLateCommand
                        | ReportProcessScenario::OrdinaryCommandThenLateCommand
                ) {
                    child = cat(group);
                    tick(crate::sys::start_time(child.id()).unwrap());
                    service.apply_harness_event(&key, act("pending", true), &mut log);
                    service.apply_harness_event(&key, act("working", false), &mut log);
                    service.apply_harness_event(&key, act("background", false), &mut log);
                } else {
                    let mut direct = act("background", true);
                    if let HarnessEvent::Act { kind, .. } = &mut direct {
                        *kind = None;
                    }
                    service.apply_harness_event(&key, direct, &mut log);
                    tick(crate::sys::boot_ticks());
                    child = cat(group);
                }
                service.apply_harness_event(&key, process(&child), &mut log);
            }
            ReportProcessScenario::RecoveredTimely => {
                recover(&mut service, &mut log);
                service.apply_harness_event(&key, act("pending", true), &mut log);
                service.apply_harness_event(&key, act("working", false), &mut log);
                tick(crate::sys::boot_ticks());
                child = cat(group);
                service.apply_harness_event(&key, act("background", false), &mut log);
                service.apply_harness_event(&key, process(&child), &mut log);
            }
            _ => {
                service.apply_harness_event(&key, act("pending", true), &mut log);
                if case != ReportProcessScenario::PendingHelperWorkingThenProcess {
                    service.apply_harness_event(&key, act("working", false), &mut log);
                }
                tick(crate::sys::boot_ticks());
                service
                    .thread_processes(thread)
                    .unwrap()
                    .command(1, Some("independent"));
                tick(crate::sys::boot_ticks());
                if case == ReportProcessScenario::PendingHelperWorkingThenProcess {
                    service.apply_harness_event(&key, act("working", false), &mut log);
                    tick(crate::sys::boot_ticks());
                }
                child = cat(group);
                service.apply_harness_event(&key, act("background", false), &mut log);
                service.apply_harness_event(&key, process(&child), &mut log);
                recover(&mut service, &mut log);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut seen = Vec::new();
        while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            seen.extend(
                service
                    .process_changes()
                    .into_iter()
                    .filter(|(_, change)| change.call == "check")
                    .map(|(_, change)| (change.state, change.detail)),
            );
            if !seen.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let exit = child.wait().unwrap();
        assert!(leader.wait().unwrap().success());
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(
            exit.signal(),
            Some(libc::SIGTERM),
            "{case:?}: no Stop signal, changes {seen:?}"
        );
    }

    #[test]
    fn an_ordinary_late_command_is_stopped() {
        run_report_process_scenario(ReportProcessScenario::OrdinaryLate);
    }
    #[test]
    fn a_recovered_timely_command_is_stopped() {
        run_report_process_scenario(ReportProcessScenario::RecoveredTimely);
    }
    #[test]
    fn a_recovered_late_command_is_stopped() {
        run_report_process_scenario(ReportProcessScenario::RecoveredLate);
    }
    #[test]
    fn an_opening_that_recovers_late_is_stopped() {
        run_report_process_scenario(ReportProcessScenario::OpeningRecoversLate);
    }
    #[test]
    fn a_working_helper_then_process_is_stopped() {
        run_report_process_scenario(ReportProcessScenario::WorkingHelperThenProcess);
    }
    #[test]
    fn a_pending_helper_then_working_process_is_stopped() {
        run_report_process_scenario(ReportProcessScenario::PendingHelperWorkingThenProcess);
    }
    #[test]
    fn a_recovered_command_then_a_late_command_keeps_stop_ownership() {
        run_report_process_scenario(ReportProcessScenario::RecoveredCommandThenLateCommand);
    }
    #[test]
    fn a_recovered_command_then_a_direct_background_keeps_stop_ownership() {
        run_report_process_scenario(ReportProcessScenario::RecoveredCommandThenDirectBackground);
    }
    #[test]
    fn an_ordinary_command_then_a_late_command_keeps_stop_ownership() {
        run_report_process_scenario(ReportProcessScenario::OrdinaryCommandThenLateCommand);
    }
    #[test]
    fn an_ordinary_command_then_a_direct_background_keeps_stop_ownership() {
        run_report_process_scenario(ReportProcessScenario::OrdinaryCommandThenDirectBackground);
    }

    #[test]
    fn an_access_change_retires_an_idle_probe_and_marks_a_busy_one_for_replacement() {
        let (mut service, dir) = test_service("access-probe");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        for probing in [false, true] {
            let key = HarnessKey::Probe("inst".into());
            let (mut harness, _) = StubHarness::new(Some("store:a"));
            harness.probing = probing;
            service
                .harnesses
                .slots
                .insert(key.clone(), managed("inst", harness, false, false));
            service.invalidate_access_probe("inst", &mut log);
            assert_eq!(service.probe_harness("inst").is_some(), probing);
            assert_eq!(service.slot_is_stale(&key), probing);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_empty_scan_neither_stops_a_reusable_harness_nor_preserves_stale_settings() {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        for occupied in [false, true] {
            let (mut service, dir) = test_service("pending");
            let thread = "t-pending";
            let key = HarnessKey::Thread(thread.into());
            let (mut harness, _) = StubHarness::new(Some("store:a"));
            let cat = |group| {
                Command::new("cat")
                    .stdin(Stdio::piped())
                    .process_group(group)
                    .spawn()
                    .unwrap()
            };
            let mut leader = cat(0);
            let pid = leader.id();
            harness.pid = Some(pid);
            service
                .cgroups
                .record_fallback_process(thread, pid, crate::sys::start_time(pid).unwrap());
            let mut slot = managed("inst", harness, true, false);
            slot.processes.begin(1);
            let child = occupied.then(|| cat(pid.try_into().unwrap()));
            slot.processes.check();
            service.harnesses.slots.insert(key.clone(), slot);
            for started in [false, true] {
                if started {
                    assert!(service.process_changes().is_empty());
                }
                assert_eq!(service.harness_would_start(&key, "inst"), !occupied);
                assert_eq!(service.threads_with_processes().count(), usize::from(occupied));
                assert_eq!(service.stop_process_group(thread), occupied);
            }
            if let Some(mut child) = child {
                drop(child.stdin.take());
                assert!(child.wait().unwrap().success());
            }
            drop(leader.stdin.take());
            assert!(leader.wait().unwrap().success());
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn a_peer_whose_request_ends_with_the_thread_gets_a_complete_reason() {
        use crate::service::harness_gone::ProcessEnd;

        for (reason, expected) in [
            (ProcessEnd::Stop, "The harness was stopped."),
            (ProcessEnd::Archive, "This thread was archived."),
            (ProcessEnd::ArchiveProject, "This project was archived."),
            (ProcessEnd::Delete, "This thread was deleted."),
        ] {
            let (mut service, dir) = test_service("stopped");
            let mut log = Log::open(dir.join("lever.log")).unwrap();
            let key = HarnessKey::Thread("t-stopped".into());
            let (harness, _) = StubHarness::new(Some("store:a"));
            service
                .harnesses
                .slots
                .insert(key.clone(), managed("inst", harness, false, false));
            service.turns.push_pending_delete(super::super::turns::PendingDelete {
                peers: vec![1],
                thread: "t-stopped".into(),
                harness_key: key,
                remaining: Default::default(),
                in_flight: None,
                warning: None,
            });
            let ended = service.end_thread_processes("t-stopped", reason, &mut log);
            assert_eq!(ended.replies.len(), 1);
            assert_eq!(ended.replies[0].message.refusal_message(), Some(expected));
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn only_the_thread_in_each_open_drawer_gets_eight_minutes_from_its_last_work() {
        let (mut service, dir) = test_service("viewed");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        service.idle_timeout = crate::service::DEFAULT_IDLE_TIMEOUT;
        let first = HarnessKey::Thread("t-first".into());
        let second = HarnessKey::Thread("t-second".into());
        let since = Instant::now().checked_sub(Duration::from_secs(121)).unwrap();
        for key in [&first, &second] {
            let (harness, _) = StubHarness::new(Some("store:a"));
            let mut slot = managed("inst-1", harness, false, false);
            slot.idle_since = Some(since);
            service.harnesses.slots.insert(key.clone(), slot);
        }
        let show = |service: &mut Service, peer, thread: Option<&str>, log: &mut Log| {
            let frame = serde_json::json!({"op": "drawer-thread", "thread": thread});
            service.answer_request_as(peer, false, false, crate::service::RequestSender::Person, &frame, log);
        };
        let expired = |service: &Service, key| service.slot_idle_remaining(key) == Some(Duration::ZERO);
        assert_eq!(service.slot_idle_timeout(&first), Duration::from_secs(120));
        show(&mut service, 1, Some("t-first"), &mut log);
        assert_eq!(service.slot_idle_timeout(&first), Duration::from_secs(480));
        assert_eq!(
            service.slot_idle_timeout(&HarnessKey::Probe("t-first".into())),
            Duration::from_secs(30)
        );
        assert!(!expired(&service, &first) && expired(&service, &second));
        show(&mut service, 2, Some("t-first"), &mut log);
        show(&mut service, 1, Some("t-second"), &mut log);
        assert!(!expired(&service, &first) && !expired(&service, &second));
        service.on_peer_gone(2);
        assert!(expired(&service, &first) && !expired(&service, &second));
        show(&mut service, 1, Some("t-second"), &mut log);
        assert_eq!(service.harnesses.slots[&second].idle_since, Some(since));
        show(&mut service, 1, None, &mut log);
        assert!(expired(&service, &first) && expired(&service, &second));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn orphan_archive_requires_matching_store_skips_db_when_ineligible_and_orders_targets() {
        let (mut service, dir) = test_service("orphan-drain");

        let (no_store, _) = StubHarness::new(None);
        let key_none = HarnessKey::Thread("t-none".into());
        service
            .harnesses
            .slots
            .insert(key_none.clone(), managed("inst-1", no_store, false, false));
        service.park_orphan_archive(&key_none, "orphan-no-store");
        assert!(service.harnesses.pending_orphan_archives.is_empty());

        let (orig, _) = StubHarness::new(Some("store:a"));
        let key_orig = HarnessKey::Thread("t-orig".into());
        service
            .harnesses
            .slots
            .insert(key_orig.clone(), managed("inst-1", orig, false, false));
        service.park_orphan_archive(&key_orig, "orphan-1");
        assert_eq!(service.harnesses.pending_orphan_archives.len(), 1);
        service.harnesses.slots.remove(&key_orig);

        let (mut competing, _) = StubHarness::new(Some("store:b"));
        competing.unresolved_open = true;
        let key_other = HarnessKey::Thread("t-other".into());
        service
            .harnesses
            .slots
            .insert(key_other.clone(), managed("inst-2", competing, false, false));

        let (stale_ordinary, archived_stale) = StubHarness::new(Some("store:a"));
        let key_stale = HarnessKey::Thread("t-stale".into());
        service
            .harnesses
            .slots
            .insert(key_stale.clone(), managed("inst-1", stale_ordinary, true, false));

        let (fresh_limited, archived_limited) = StubHarness::new(Some("store:a"));
        let key_limited = HarnessKey::Thread("t-review".into());
        service
            .harnesses
            .slots
            .insert(key_limited.clone(), managed("inst-1", fresh_limited, false, true));

        let (mut busy_fresh, _) = StubHarness::new(Some("store:a"));
        busy_fresh.wants_write = true;
        let key_busy = HarnessKey::Thread("t-busy".into());
        service
            .harnesses
            .slots
            .insert(key_busy.clone(), managed("inst-1", busy_fresh, false, false));

        let (wrong_store, archived_wrong) = StubHarness::new(Some("store:replacement"));
        let key_wrong = HarnessKey::Thread("t-wrong".into());
        service
            .harnesses
            .slots
            .insert(key_wrong.clone(), managed("inst-1", wrong_store, false, false));

        let loads = Cell::new(0usize);
        service.drain_pending_orphan_archives_with(|_| {
            loads.set(loads.get() + 1);
            Some(Vec::new())
        });
        assert_eq!(loads.get(), 0);
        assert_eq!(service.harnesses.pending_orphan_archives.len(), 1);

        service.harnesses.slots.remove(&key_other);
        assert_eq!(
            service.orphan_archive_targets("inst-1", "store:a"),
            vec![key_limited.clone(), key_stale.clone()]
        );

        let (fresh_ordinary, archived_fresh) = StubHarness::new(Some("store:a"));
        let key_fresh = HarnessKey::Thread("t-fresh".into());
        service
            .harnesses
            .slots
            .insert(key_fresh.clone(), managed("inst-1", fresh_ordinary, false, false));
        assert_eq!(
            service.orphan_archive_targets("inst-1", "store:a"),
            vec![key_fresh.clone(), key_limited.clone(), key_stale.clone()]
        );

        service.drain_pending_orphan_archives_with(|_| {
            loads.set(loads.get() + 1);
            Some(Vec::new())
        });
        assert_eq!(loads.get(), 1);
        assert!(service.harnesses.pending_orphan_archives.is_empty());
        assert_eq!(*archived_fresh.lock().unwrap(), vec!["orphan-1"]);
        assert!(archived_limited.lock().unwrap().is_empty());
        assert!(archived_stale.lock().unwrap().is_empty());
        assert!(archived_wrong.lock().unwrap().is_empty());

        service.park_orphan_archive(&key_fresh, "orphan-dropped");
        assert_eq!(service.harnesses.pending_orphan_archives.len(), 1);
        service.harnesses.slots.remove(&key_fresh);
        service.harnesses.slots.remove(&key_limited);
        service.harnesses.slots.remove(&key_stale);
        service.harnesses.slots.remove(&key_busy);
        service.drain_pending_orphan_archives_with(|_| {
            loads.set(loads.get() + 1);
            Some(Vec::new())
        });
        assert_eq!(loads.get(), 1);
        assert!(service.harnesses.pending_orphan_archives.is_empty());
        assert!(archived_wrong.lock().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recheck_deferred_fork_discards_skips_db_while_competing_open_held_and_shares_snapshot() {
        let (mut service, dir) = test_service("deferred-recheck");

        let (mut slot_a, _) = StubHarness::new(Some("store:a"));
        slot_a.pending_discard = Some("orphan-a".into());
        let resolved_a = Arc::clone(&slot_a.resolved_discards);
        let key_a = HarnessKey::Thread("t-a".into());
        service
            .harnesses
            .slots
            .insert(key_a.clone(), managed("inst-1", slot_a, false, false));
        service.harnesses.defer_fork_discard(&key_a, "orphan-a");

        let (mut slot_b, _) = StubHarness::new(Some("store:a"));
        slot_b.pending_discard = Some("orphan-b".into());
        let resolved_b = Arc::clone(&slot_b.resolved_discards);
        let key_b = HarnessKey::Thread("t-b".into());
        service
            .harnesses
            .slots
            .insert(key_b.clone(), managed("inst-1", slot_b, false, false));
        service.harnesses.defer_fork_discard(&key_b, "orphan-b");

        let (mut slot_c, _) = StubHarness::new(Some("store:a"));
        slot_c.pending_discard = Some("owned-in-db".into());
        let resolved_c = Arc::clone(&slot_c.resolved_discards);
        let key_c = HarnessKey::Thread("t-c".into());
        service
            .harnesses
            .slots
            .insert(key_c.clone(), managed("inst-1", slot_c, false, false));
        service.harnesses.defer_fork_discard(&key_c, "owned-in-db");

        let (mut competing, _) = StubHarness::new(Some("store:b"));
        competing.unresolved_open = true;
        let key_competing = HarnessKey::Thread("t-competing".into());
        service
            .harnesses
            .slots
            .insert(key_competing.clone(), managed("inst-2", competing, false, false));

        let loads = Cell::new(0usize);
        service.recheck_deferred_fork_discards_with(|_| {
            loads.set(loads.get() + 1);
            Some(vec!["owned-in-db".into()])
        });
        assert_eq!(loads.get(), 0);
        assert!(resolved_a.lock().unwrap().is_empty());
        assert!(resolved_b.lock().unwrap().is_empty());
        assert!(resolved_c.lock().unwrap().is_empty());
        assert_eq!(service.harnesses.deferred_fork_discards().len(), 3);

        service.harnesses.slots.remove(&key_competing);
        service.recheck_deferred_fork_discards_with(|_| {
            loads.set(loads.get() + 1);
            Some(vec!["owned-in-db".into()])
        });
        assert_eq!(loads.get(), 1);
        assert_eq!(*resolved_a.lock().unwrap(), vec![("orphan-a".into(), true)]);
        assert_eq!(*resolved_b.lock().unwrap(), vec![("orphan-b".into(), true)]);
        assert_eq!(*resolved_c.lock().unwrap(), vec![("owned-in-db".into(), false)]);
        assert!(service.harnesses.deferred_fork_discards().is_empty());

        service.recheck_deferred_fork_discards_with(|_| {
            loads.set(loads.get() + 1);
            Some(Vec::new())
        });
        assert_eq!(loads.get(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn orphan_archive_targets_excludes_active_turn_and_background_archive_slots() {
        let (mut service, dir) = test_service("orphan-active-exclude");

        let (active_harness, _) = StubHarness::new(Some("store:a"));
        let key_active = HarnessKey::Thread("t-active".into());
        service
            .harnesses
            .slots
            .insert(key_active.clone(), managed("inst-1", active_harness, false, false));
        service
            .store
            .create_discovered_thread(
                "t-active",
                "Active",
                "/tmp",
                "inst-1",
                "OpenCode",
                "sess-active",
                "ask-first",
                1,
                1,
            )
            .unwrap();
        let meta = service.store.thread_meta("t-active").unwrap().unwrap();
        service.turns.begin_working_turn(
            "t-active".into(),
            super::super::turns::WorkingTurn::harness(
                1,
                meta,
                super::super::turns::TurnDispatch::PromptInFlight {
                    session_id: "sess-active".into(),
                },
            ),
        );

        let (mut bg_harness, _) = StubHarness::new(Some("store:a"));
        bg_harness.background_archive = true;
        let key_bg = HarnessKey::Thread("t-bg".into());
        service
            .harnesses
            .slots
            .insert(key_bg.clone(), managed("inst-1", bg_harness, false, false));

        let (idle_harness, _) = StubHarness::new(Some("store:a"));
        let key_idle = HarnessKey::Thread("t-idle".into());
        service
            .harnesses
            .slots
            .insert(key_idle.clone(), managed("inst-1", idle_harness, false, false));

        assert_eq!(
            service.orphan_archive_targets("inst-1", "store:a"),
            vec![key_idle.clone()]
        );

        let _ = service.turns.take_working_turn("t-active");
        assert_eq!(
            service.orphan_archive_targets("inst-1", "store:a"),
            vec![key_active, key_idle]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct StubServiceHarness {
        service: Service,
        dir: std::path::PathBuf,
        store_identity: String,
        history_loads: Arc<Mutex<Vec<(String, String)>>>,
        deletes: Arc<Mutex<Vec<(String, String)>>>,
        spawns: Arc<Mutex<usize>>,
    }

    fn test_service_with_stub_factory(label: &str) -> StubServiceHarness {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-slots-{label}-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("lever.sqlite"), 1).unwrap();
        let history_loads = Arc::new(Mutex::new(Vec::new()));
        let deletes = Arc::new(Mutex::new(Vec::new()));
        let spawns = Arc::new(Mutex::new(0));
        let cfg = HarnessConfig {
            id: "inst-1".into(),
            name: "Stub".into(),
            program: "/bin/true".into(),
            args: Vec::new(),
            env: vec![(
                crowbar_protocol::lever::CODEX_HOME_ENV.into(),
                dir.display().to_string(),
            )],
            watch_paths: Vec::new(),
            kind: crowbar_protocol::lever::HarnessKind::Codex,
        };
        let factory_store = Arc::new(Mutex::new(None));
        let service = Service::new(
            store,
            Some(cfg),
            Box::new(StubFactory {
                store: Arc::clone(&factory_store),
                history_loads: Arc::clone(&history_loads),
                deletes: Arc::clone(&deletes),
                spawns: Arc::clone(&spawns),
            }),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let store_identity = service.continuation_key_for_instance("inst-1").unwrap();
        *factory_store.lock().unwrap() = Some(store_identity.clone());
        StubServiceHarness {
            service,
            dir,
            store_identity,
            history_loads,
            deletes,
            spawns,
        }
    }

    #[test]
    fn project_budgets_hold_a_new_start_while_an_unmarked_child_is_being_checked() {
        use std::fs;
        use std::process::{Command, Stdio};
        let StubServiceHarness { mut service, dir, .. } = test_service_with_stub_factory("scan-move");
        let mut log = Log::open(dir.join("test.log")).unwrap();
        let thread = "t-scan";
        let key = HarnessKey::Thread(thread.into());
        service
            .store
            .create_discovered_thread(thread, "Index", "/tmp", "inst-1", "Stub", "book", "ask-first", 1, 1)
            .unwrap();
        fs::write(dir.join("cgroup.procs"), "").unwrap();
        service.set_cgroup_root_for_test(dir.clone(), &mut log);
        let group = service
            .cgroups
            .prepare_work(thread, Some("book"), None)
            .unwrap()
            .unwrap();
        let process = || Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let mut leader = process();
        let (mut harness, _) = StubHarness::new(None);
        harness.pid = Some(leader.id());
        let mut slot = managed("inst-1", harness, false, false);
        slot.processes.begin(1);
        let mut child = process();
        fs::write(group.join("cgroup.procs"), format!("{}\n{}\n", leader.id(), child.id())).unwrap();
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
        slot.processes
            .start(&service.cgroups, thread.into(), leader.id(), vec![], &[], false);
        assert!(service.checking_children(&key, &slot));
        service.harnesses.slots.insert(key.clone(), slot);
        assert!(!service.slot_has_active_work(&key));
        let result = service.ensure_harness(key, "inst-1", &mut log);
        assert!(result.is_ok(), "{result:?}");
        assert!(service.harnesses.held.contains_key(thread));
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        drop(leader.stdin.take());
        drop(child.stdin.take());
        leader.wait().unwrap();
        child.wait().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn project_budgets_bound_the_wait_after_the_old_harness_exits() {
        let mut drain = ProjectDrain {
            next: Instant::now(),
            deadline: None,
        };
        let exited = drain.next + Duration::from_secs(2);
        assert!(drain.waiting(exited, || true));
        assert!(drain.waiting(exited, || panic!("checked before the next wake")));
        assert!(drain.next > exited);
        let last = exited + Duration::from_millis(999);
        assert!(drain.waiting(last, || true));
        assert_eq!(drain.next, exited + Duration::from_secs(1));
        assert!(!drain.waiting(drain.next, || true));
    }

    #[test]
    fn project_budgets_forget_old_commands_when_the_project_and_instance_change_together() {
        let StubServiceHarness { mut service, dir, .. } = test_service_with_stub_factory("commands");
        let mut log = Log::open(dir.join("test.log")).unwrap();
        let thread = "t-book";
        let key = HarnessKey::Thread(thread.into());
        for id in [thread, "t-other"] {
            let (old, _) = StubHarness::new(None);
            service
                .harnesses
                .slots
                .insert(HarnessKey::Thread(id.into()), managed("old", old, false, false));
            service.catalog.note_thread_commands(id, Vec::new());
        }
        std::fs::write(dir.join("cgroup.procs"), "").unwrap();
        service.set_cgroup_root_for_test(dir.clone(), &mut log);
        service.cgroups.prepare_work(thread, Some("book"), None).unwrap();
        let _ = service.ensure_harness(key.clone(), "inst-1", &mut log);
        assert_ne!(service.harnesses.instance_of(&key), Some("old"));
        assert!(service.catalog.commands_for("t-other").is_some());
        assert!(service.catalog.commands_for(thread).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn machine_activity_stop_covers_mcp_work_while_the_old_harness_is_departing() {
        use super::super::turns::{TurnDispatch, WorkingTurn};
        use serde_json::json;
        use std::fs;
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        let StubServiceHarness { mut service, dir, .. } = test_service_with_stub_factory("depart");
        let mut log = Log::open(dir.join("test.log")).unwrap();
        let thread = "t-depart";
        let key = HarnessKey::Thread(thread.into());
        service
            .store
            .create_discovered_thread(thread, "Index", "/tmp", "inst-1", "Stub", "book", "ask-first", 1, 1)
            .unwrap();
        fs::write(dir.join("cgroup.procs"), "").unwrap();
        service.set_cgroup_root_for_test(dir.clone(), &mut log);
        let group = service
            .cgroups
            .prepare_work(thread, Some("book"), None)
            .unwrap()
            .unwrap();
        fs::write(dir.join("mcp-server"), "read line\n").unwrap();
        let mut helper = Command::new("/bin/sh")
            .arg0("crowbar-lever")
            .arg("mcp-server")
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut leader = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = leader.stdin.take();
        let stdout = leader.stdout.take().unwrap();
        crate::sys::set_nonblocking(stdout.as_raw_fd()).unwrap();
        fs::write(
            group.join("cgroup.procs"),
            format!("{}\n{}\n", leader.id(), helper.id()),
        )
        .unwrap();
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
        let (mut harness, _) = StubHarness::new(None);
        harness.pid = Some(leader.id());
        harness.departing.push(Departing::new(leader, stdout));
        let mut slot = managed("inst-1", harness, false, false);
        slot.shared_mcp_servers.push(McpServerSpec::crowbar(
            dir.join("fixture"),
            &dir.join("tool.sock"),
            "fixture",
            "fixture",
        ));
        assert!(!slot.processes.has_children() && !service.checking_children(&key, &slot));
        service.harnesses.slots.insert(key.clone(), slot);
        assert!(service.ensure_harness(key.clone(), "inst-1", &mut log).is_ok());
        assert!(service.harnesses.departing(thread));
        assert!(service.harnesses.held.contains_key(thread));
        let pid = service.harnesses.departing_pids_of(&key)[0];
        fs::write(group.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        assert!(!service.stop_process_group(thread));
        fs::write(group.join("cgroup.procs"), format!("{pid}\n{}\n", helper.id())).unwrap();
        assert!(service.stop_process_group(thread));
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        service.store.begin_harness_turn(thread, "Check the index", 2).unwrap();
        let meta = service.store.thread_meta(thread).unwrap().unwrap();
        service.turns.begin_working_turn(
            thread.into(),
            WorkingTurn::harness(1, meta, TurnDispatch::WaitingForInit),
        );
        let mut inspect = |query| {
            service
                .handle_request(
                    1,
                    true,
                    false,
                    &json!({"op":"inspect-activity","request":1,"query":query}),
                    &mut log,
                )
                .reply
                .unwrap()["report"]
                .clone()
        };
        let preview = inspect(json!({"action":"preview","thread":thread}));
        assert_eq!(preview["view"], "preview", "{preview}");
        let stop = inspect(json!({"action":"stop","thread":thread,"preview":preview["preview"]}));
        let killed = fs::read_to_string(group.join("cgroup.kill")).unwrap();
        drop(input);
        service.kill_departures_of(&key, &mut log);
        drop(helper.stdin.take());
        helper.wait().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(stop["view"], "stopped", "{stop}");
        assert_eq!(killed, "1\n", "{preview} {stop}");
        assert_eq!(preview["targets"][0]["background_processes"], 1);
        assert!(!service.harnesses.held.contains_key(thread));
    }

    #[test]
    fn machine_activity_can_preview_and_stop_a_retired_group_without_a_harness_slot() {
        preview_retired(RetiredWork::Idle);
    }

    #[test]
    fn machine_activity_keeps_a_survivor_separate_from_a_new_turn_and_its_processes() {
        preview_retired(RetiredWork::NewTurn);
    }

    #[test]
    fn machine_activity_a_replacement_worker_survives_until_the_next_turn() {
        preview_retired(RetiredWork::Replacement);
    }

    #[test]
    fn machine_activity_an_exited_survivor_allows_the_new_session_wait_to_end() {
        preview_retired(RetiredWork::SessionWait);
    }

    #[test]
    fn machine_activity_end_wait_protects_a_worker_replaced_during_harness_startup() {
        preview_retired(RetiredWork::StartupReplacement);
    }

    #[test]
    fn machine_activity_keeps_stop_for_a_worker_replaced_during_the_new_turn() {
        preview_retired(RetiredWork::TurnReplacement);
    }

    #[test]
    fn project_budgets_preserve_stop_for_a_lingering_mcp_helper_after_the_move_times_out() {
        preview_retired(RetiredWork::ProjectChange);
    }

    #[test]
    fn machine_activity_stop_sees_an_unreadable_job_beside_an_idle_session() {
        preview_retired(RetiredWork::Unreadable);
    }

    #[test]
    fn machine_activity_stop_all_waits_for_evidence_outside_the_current_session() {
        preview_retired(RetiredWork::UnreadableParent);
    }

    enum RetiredWork {
        UnreadableParent,
        Unreadable,
        ProjectChange,
        Idle,
        NewTurn,
        Replacement,
        SessionWait,
        StartupReplacement,
        TurnReplacement,
    }

    fn preview_retired(work: RetiredWork) {
        use serde_json::json;
        use std::fs;
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        let (mut service, dir) = test_service("retired");
        let mut log = Log::open(dir.join("test.log")).unwrap();
        let thread = "t-book";
        service
            .store
            .create_discovered_thread(thread, "Book", "/tmp", "inst", "OpenCode", "book", "ask-first", 1, 1)
            .unwrap();
        fs::write(dir.join("cgroup.procs"), "").unwrap();
        service.set_cgroup_root_for_test(dir.clone(), &mut log);
        let moving = matches!(work, RetiredWork::ProjectChange);
        let group = if moving {
            service
                .cgroups
                .prepare_work(thread, Some("earlier"), None)
                .unwrap()
                .unwrap()
        } else {
            service.prepare_work_group(thread).unwrap().unwrap()
        };
        fs::write(dir.join("mcp-server"), "read line\n").unwrap();
        let mut server = Command::new("/bin/sh")
            .arg0("crowbar-lever")
            .arg("mcp-server")
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        fs::write(group.join("cgroup.procs"), format!("{}\n", server.id())).unwrap();
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
        if moving {
            let key = HarnessKey::Thread(thread.into());
            let failure = service
                .try_harness_start(key, "inst", None, true, &mut log)
                .unwrap_err();
            assert_eq!(failure.message, EARLIER_PROJECT_BUSY);
            assert!(server.try_wait().unwrap().is_none());
            assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        } else {
            let mut restarted = crate::cgroup::CgroupManager::init(dir.clone(), &mut log);
            let owners = service.store.project_action_owners().unwrap();
            let saved = service.store.saved_groups().unwrap();
            assert_eq!(saved.len(), 1);
            assert!(restarted.recover_work(&owners, &saved).is_empty());
            service.set_cgroups(restarted);
        }
        assert!(service.cgroups.retired(thread));
        let process = || Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let mut children = Vec::new();
        let replace = |old: &mut std::process::Child| {
            let replacement = process();
            fs::write(
                group.join("cgroup.procs"),
                format!("{}\n{}\n", old.id(), replacement.id()),
            )
            .unwrap();
            drop(old.stdin.take());
            old.wait().unwrap();
            *old = replacement;
            fs::write(group.join("cgroup.procs"), format!("{}\n", old.id())).unwrap();
        };
        if matches!(work, RetiredWork::Replacement) {
            replace(&mut server);
        }
        let another_turn = !matches!(work, RetiredWork::Idle | RetiredWork::ProjectChange);
        let session = another_turn.then(|| service.prepare_work_group(thread).unwrap().unwrap());
        if let Some(session) = &session {
            assert_eq!(session.parent(), Some(group.as_path()));
            assert_eq!(service.helper_group(thread).unwrap().as_ref(), Some(session));
            let (mut harness, _) = StubHarness::new(None);
            let leader = process();
            harness.pid = Some(leader.id());
            harness.session = Some("book".into());
            let scheduled = matches!(work, RetiredWork::SessionWait | RetiredWork::StartupReplacement);
            fs::write(session.join("cgroup.procs"), format!("{}\n", leader.id())).unwrap();
            if matches!(work, RetiredWork::StartupReplacement) {
                replace(&mut server);
            }
            if scheduled {
                harness.scheduled = Some(Arc::new(
                    serde_json::from_value(json!({
                        "wait":"w-scheduled","thread":thread,"on":"session","what":"Check the index"
                    }))
                    .unwrap(),
                ));
            }
            service.harnesses.slots.insert(
                HarnessKey::Thread(thread.into()),
                managed("inst", harness, false, false),
            );
            assert_eq!(service.cgroups.thread_id_for_pid(leader.id()).as_deref(), Some(thread));
            assert!(service.cgroups.session_child_pids(thread, leader.id(), &[]).is_empty());
            if matches!(work, RetiredWork::UnreadableParent) {
                fs::write(session.join("cgroup.events"), "populated 1\n").unwrap();
                fs::remove_file(group.join("cgroup.procs")).unwrap();
                assert!(service.processes_using_copy(thread));
                assert!(matches!(
                    service.retirement(thread),
                    crate::cgroup::EarlierWork::Unverified
                ));
                assert!(!service.stop_process_group(thread));
                let all = service
                    .handle_request(1, true, false, &json!({"op":"stop-all"}), &mut log)
                    .reply
                    .unwrap();
                let sent = fs::read_to_string(group.join("cgroup.kill")).unwrap();
                fs::write(group.join("cgroup.procs"), format!("{}\n", server.id())).unwrap();
                let retry = service
                    .handle_request(1, true, false, &json!({"op":"stop-all"}), &mut log)
                    .reply
                    .unwrap();
                let delivered = fs::read_to_string(group.join("cgroup.kill")).unwrap();
                let mut leader = leader;
                leader.wait().unwrap();
                server.wait().unwrap();
                fs::remove_dir_all(dir).unwrap();
                assert!(sent.is_empty(), "{all} {sent:?}");
                assert_eq!(all["stopped"], json!([]), "{all} {sent:?}");
                assert_eq!(retry["stopped"], json!([thread]));
                assert_eq!(delivered, "1\n");
                return;
            }
            if matches!(work, RetiredWork::Unreadable) {
                fs::write(group.join("cgroup.procs"), "").unwrap();
                let job = group.join("job");
                fs::create_dir(&job).unwrap();
                fs::write(job.join("cgroup.events"), "populated 0\n").unwrap();
                fs::remove_file(session.join("cgroup.procs")).unwrap();
                assert!(service.retirement(thread).confirmed().is_none());
                assert!(service.processes_using_copy(thread));
                fs::write(session.join("cgroup.procs"), format!("{}\n", leader.id())).unwrap();
                fs::write(job.join("cgroup.events"), "populated 1\n").unwrap();
                let preview = service
                    .handle_request(
                        1,
                        true,
                        false,
                        &json!({"op":"inspect-activity","request":1,"query":{"action":"preview","thread":thread}}),
                        &mut log,
                    )
                    .reply
                    .unwrap();
                let mut leader = leader;
                let stops = service.stop_process_group(thread);
                let all = service
                    .handle_request(1, true, false, &json!({"op":"stop-all"}), &mut log)
                    .reply
                    .unwrap();
                let delivered = fs::read_to_string(group.join("cgroup.kill")).unwrap();
                leader.wait().unwrap();
                server.wait().unwrap();
                fs::remove_dir_all(dir).unwrap();
                assert_eq!(preview["report"]["view"], "preview", "{preview} {all} {delivered:?}");
                assert!(preview["report"]["targets"][0]["background_processes"].is_null());
                assert!(stops);
                assert_eq!(all["stopped"], json!([thread]));
                assert_eq!(delivered, "1\n");
                return;
            }
            if scheduled {
                let mut leader = leader;
                let end = |service: &mut Service, log: &mut Log| {
                    service
                        .handle_request(1, true, false, &json!({"op":"end-wait","wait":"w-scheduled"}), log)
                        .reply
                        .unwrap()
                };
                fs::remove_file(group.join("cgroup.procs")).unwrap();
                assert!(service.retirement(thread).confirmed().is_none());
                assert_eq!(end(&mut service, &mut log)["code"], "working");
                fs::write(group.join("cgroup.procs"), format!("{}\n", server.id())).unwrap();
                let preview = service
                    .handle_request(
                        1,
                        true,
                        false,
                        &json!({"op":"inspect-activity","request":1,"query":{"action":"preview","thread":thread}}),
                        &mut log,
                    )
                    .reply
                    .unwrap();
                let refused = end(&mut service, &mut log);
                let kill = fs::read_to_string(group.join("cgroup.kill")).unwrap();
                assert_eq!(refused["code"], "working", "{refused} {preview} kill {kill:?}");
                assert_eq!(preview["report"]["targets"][0]["background_processes"], 1);
                assert!(kill.is_empty());
                drop(server.stdin.take());
                server.wait().unwrap();
                fs::write(group.join("cgroup.procs"), "").unwrap();
                service.retired_child_exited(thread);
                assert_eq!(service.helper_group(thread).unwrap().as_ref(), Some(session));
                assert!(service.retirement(thread).confirmed().is_none());
                let ended = end(&mut service, &mut log);
                drop(leader.stdin.take());
                leader.wait().unwrap();
                assert_eq!(ended["reply"], "ok", "{ended}");
                fs::remove_dir_all(dir).unwrap();
                return;
            }
            service.turns.note_subagent_thread(thread.into());
            assert_eq!(
                service.turn_for_session_update(thread, true, &mut Vec::new(), &mut log),
                Some(1)
            );
            if matches!(work, RetiredWork::TurnReplacement) {
                replace(&mut server);
                service.turns.take_working_turn(thread).unwrap();
                service
                    .store
                    .finish_turn(thread, 1, &crowbar_protocol::lever::TurnState::Done, None, 2)
                    .unwrap();
            }
            children.push(leader);
        }
        let mut row: crowbar_protocol::lever::ActivityThread = serde_json::from_value(json!({
             "thread":thread,"title":"Book","outcome":"idle","working":false,"waiting":false,"queued":false,
             "assignments":0,"requests":[],"waits":0,"helpers":[],"processes":[]
        }))
        .unwrap();
        service.inspect_processes().measure(std::slice::from_mut(&mut row));
        assert!(row.retired && row.can_stop(), "{row:?}");
        assert!(row.processes.iter().any(|member| member.pid == server.id()));
        let mut inspect = |query| {
            service
                .handle_request(
                    1,
                    true,
                    false,
                    &json!({"op":"inspect-activity","request":1,"query":query}),
                    &mut log,
                )
                .reply
                .unwrap()["report"]
                .clone()
        };
        let preview = inspect(json!({"action":"preview","thread":thread}));
        assert_eq!(preview["view"], "preview", "{preview}");
        if matches!(work, RetiredWork::TurnReplacement) {
            assert!(preview["targets"][0]["turn"].is_null());
        } else if another_turn {
            assert_eq!(preview["targets"][0]["turn"], 1);
            children.push(process());
            fs::write(
                session.as_ref().unwrap().join("cgroup.procs"),
                format!("{}\n{}\n", children[0].id(), children[1].id()),
            )
            .unwrap();
        } else {
            children.push(process());
            fs::write(
                group.join("cgroup.procs"),
                format!("{}\n{}\n", server.id(), children[0].id()),
            )
            .unwrap();
        }
        let refreshed = inspect(json!({"action":"preview","thread":thread}));
        assert_eq!(refreshed["preview"], preview["preview"]);
        assert_eq!(
            refreshed["targets"][0]["background_processes"],
            if another_turn { 1 } else { 2 }
        );
        let stop = inspect(json!({"action":"stop","thread":thread,"preview":preview["preview"]}));
        drop(server.stdin.take());
        server.wait().unwrap();
        for mut child in children {
            drop(child.stdin.take());
            child.wait().unwrap();
        }
        assert_eq!(stop["view"], "stopped", "{stop} {preview}");
        assert_eq!(preview["targets"][0]["background_processes"], 1);
        assert_eq!(fs::read_to_string(group.join("cgroup.kill")).unwrap(), "1\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn orphan_archive_targets_excludes_probe_slots_and_refreshes_idle_timer() {
        let (mut service, dir) = test_service("orphan-probe-exclude");

        let (orig, _) = StubHarness::new(Some("store:a"));
        let key_orig = HarnessKey::Thread("t-orig".into());
        service
            .harnesses
            .slots
            .insert(key_orig.clone(), managed("inst-1", orig, false, false));
        service.park_orphan_archive(&key_orig, "orphan-probe-test");
        service.harnesses.slots.remove(&key_orig);

        let (probe, archived_probe) = StubHarness::new(Some("store:a"));
        let key_probe = HarnessKey::Probe("inst-1".into());
        service
            .harnesses
            .slots
            .insert(key_probe.clone(), managed("inst-1", probe, false, false));

        assert!(service.orphan_archive_targets("inst-1", "store:a").is_empty());

        let (idle_thread, archived_thread) = StubHarness::new(Some("store:a"));
        let key_thread = HarnessKey::Thread("t-idle".into());
        let mut slot_thread = managed("inst-1", idle_thread, false, false);
        slot_thread.idle_since = Instant::now().checked_sub(Duration::from_secs(5));
        service.harnesses.slots.insert(key_thread.clone(), slot_thread);
        assert_eq!(service.slot_idle_remaining(&key_thread), Some(Duration::ZERO));

        assert_eq!(
            service.orphan_archive_targets("inst-1", "store:a"),
            vec![key_thread.clone()]
        );

        service.drain_pending_orphan_archives_with(|_| Some(Vec::new()));
        assert!(archived_probe.lock().unwrap().is_empty());
        assert!(!service.harnesses.harness(&key_probe).unwrap().has_background_archive());
        assert_eq!(*archived_thread.lock().unwrap(), vec!["orphan-probe-test"]);
        assert!(service.harnesses.slots.get(&key_thread).unwrap().idle_since.is_none());
        assert!(service.slot_idle_remaining(&key_thread).is_none());

        service.refresh_idle_timers();
        assert!(service.harnesses.slots.get(&key_thread).unwrap().idle_since.is_none());
        assert!(service.slot_idle_remaining(&key_thread).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stalled_background_archive_exit_recovers_held_history_load() {
        let StubServiceHarness {
            mut service,
            dir,
            store_identity,
            history_loads,
            spawns,
            ..
        } = test_service_with_stub_factory("recover-history");
        let mut log = Log::open(dir.join("lever.log")).unwrap();

        service
            .store
            .create_discovered_thread(
                "t-hist",
                "History",
                "/tmp",
                "inst-1",
                "OpenCode",
                "sess-hist",
                "ask-first",
                1,
                1,
            )
            .unwrap();

        let (mut stalled, _) = StubHarness::new(Some(&store_identity));
        stalled.background_archive = true;
        stalled.abandoned_discards.push("orphan-hist".into());
        let key = HarnessKey::Thread("t-hist".into());
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("inst-1", stalled, false, false));

        service.discovery.hold_resume(42, "t-hist");
        service
            .ensure_history_load_on("t-hist", "sess-hist", "/tmp", "inst-1", None, &mut log)
            .unwrap();
        assert!(matches!(
            service.harnesses.held.get("t-hist"),
            Some(Held::BackgroundArchive { instance_id, .. }) if instance_id == "inst-1"
        ));
        assert!(service.can_recover_background_archive_hold("t-hist"));
        assert!(history_loads.lock().unwrap().is_empty());

        let exit_effects = service.on_harness_exited_for(&key, &mut log);
        assert!(exit_effects.replies.is_empty());
        assert!(service.discovery.is_loading_history("t-hist"));
        assert_eq!(service.harnesses.pending_orphan_archives.len(), 1);
        assert_eq!(service.harnesses.pending_orphan_archives[0].session_id, "orphan-hist");
        assert!(matches!(
            service.harnesses.held.get("t-hist"),
            Some(Held::Start { instance_id, .. }) if instance_id == "inst-1"
        ));

        let released_effects = service.release_held(&mut log);
        assert!(released_effects.replies.is_empty());
        assert_eq!(*spawns.lock().unwrap(), 1);
        assert_eq!(
            *history_loads.lock().unwrap(),
            vec![("t-hist".to_string(), "sess-hist".to_string())]
        );
        assert!(!service.can_recover_background_archive_hold("t-hist"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stalled_background_archive_exit_recovers_held_thread_delete() {
        let StubServiceHarness {
            mut service,
            dir,
            store_identity,
            deletes,
            spawns,
            ..
        } = test_service_with_stub_factory("recover-delete");
        let mut log = Log::open(dir.join("lever.log")).unwrap();

        service
            .store
            .create_discovered_thread(
                "t-del",
                "Delete",
                "/tmp",
                "inst-1",
                "OpenCode",
                "sess-del",
                "ask-first",
                1,
                1,
            )
            .unwrap();

        let (mut stalled, _) = StubHarness::new(Some(&store_identity));
        stalled.background_archive = true;
        stalled.abandoned_discards.push("orphan-del".into());
        let key = HarnessKey::Thread("t-del".into());
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("inst-1", stalled, false, false));

        service.ensure_harness(key.clone(), "inst-1", &mut log).unwrap();
        let mut remaining = std::collections::VecDeque::new();
        remaining.push_back(super::super::turns::DeleteTarget {
            instance_id: "inst-1".into(),
            session_id: "sess-del".into(),
            continuation_key: None,
            retired: false,
        });
        service.turns.push_pending_delete(super::super::turns::PendingDelete {
            peers: vec![99],
            thread: "t-del".into(),
            harness_key: key.clone(),
            remaining,
            in_flight: None,
            warning: None,
        });

        assert!(service.can_recover_background_archive_hold("t-del"));
        assert!(deletes.lock().unwrap().is_empty());

        let exit_effects = service.on_harness_exited_for(&key, &mut log);
        assert!(exit_effects.replies.is_empty());
        assert!(service.turns.pending_delete_position("t-del").is_some());
        assert_eq!(service.harnesses.pending_orphan_archives.len(), 1);
        assert_eq!(service.harnesses.pending_orphan_archives[0].session_id, "orphan-del");
        assert!(matches!(
            service.harnesses.held.get("t-del"),
            Some(Held::Start { instance_id, .. }) if instance_id == "inst-1"
        ));

        let released_effects = service.release_held(&mut log);
        assert!(released_effects.replies.is_empty());
        assert_eq!(*spawns.lock().unwrap(), 1);
        assert_eq!(
            *deletes.lock().unwrap(),
            vec![("t-del".to_string(), "sess-del".to_string())]
        );
        assert!(!service.can_recover_background_archive_hold("t-del"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn held_session_waits_for_background_archive_and_recovers_on_stall() {
        let (mut service, dir) = test_service("held-session-bg");
        let mut log = Log::open(dir.join("lever.log")).unwrap();

        let (mut harness, _) = StubHarness::new(Some("store:a"));
        harness.background_archive = true;
        let key = HarnessKey::Thread("t-sess".into());
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("inst-1", harness, false, false));
        service.harnesses.held.insert("t-sess".into(), Held::Session);

        assert!(service.harnesses.take_released(&service.cgroups, |_| true).is_empty());
        assert!(matches!(
            service.harnesses.held.get("t-sess"),
            Some(Held::BackgroundArchive { instance_id, .. }) if instance_id == "inst-1"
        ));

        service
            .store
            .create_discovered_thread(
                "t-sess",
                "Session",
                "/tmp",
                "inst-1",
                "OpenCode",
                "sess-1",
                "ask-first",
                1,
                1,
            )
            .unwrap();
        let meta = service.store.thread_meta("t-sess").unwrap().unwrap();
        service.turns.begin_working_turn(
            "t-sess".into(),
            super::super::turns::WorkingTurn::harness(1, meta, super::super::turns::TurnDispatch::WaitingForInit),
        );

        let effects = service.on_harness_exited_for(&key, &mut log);
        assert!(effects.broadcasts.is_empty());
        assert!(effects.replies.is_empty());
        assert!(matches!(
            service.harnesses.held.get("t-sess"),
            Some(Held::Start { instance_id, .. }) if instance_id == "inst-1"
        ));

        let (mut harness_2, _) = StubHarness::new(Some("store:a"));
        harness_2.background_archive = false;
        service
            .harnesses
            .slots
            .insert(key, managed("inst-1", harness_2, false, false));
        service.harnesses.held.insert("t-sess".into(), Held::Session);
        let released = service.harnesses.take_released(&service.cgroups, |_| true);
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].0, "t-sess");
        assert!(matches!(released[0].1, Held::Session));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dispatch_turn_parks_deferred_fork_discard_instead_of_attaching_background_archive() {
        let (mut service, dir) = test_service("dispatch-parks-deferred");
        let mut log = Log::open(dir.join("lever.log")).unwrap();

        service
            .store
            .create_discovered_thread("t-open", "Open", "/tmp", "inst-1", "OpenCode", "", "ask-first", 1, 1)
            .unwrap();
        let meta = service.store.thread_meta("t-open").unwrap().unwrap();
        service.turns.begin_working_turn(
            "t-open".into(),
            super::super::turns::WorkingTurn::harness(1, meta, super::super::turns::TurnDispatch::WaitingForInit),
        );

        let (mut opening_harness, _) = StubHarness::new(Some("store:a"));
        opening_harness.pending_discard = Some("orphan-before-open".into());
        let resolved_opening = Arc::clone(&opening_harness.resolved_discards);
        let ensure_sessions = Arc::clone(&opening_harness.ensure_sessions);
        let key_open = HarnessKey::Thread("t-open".into());
        service
            .harnesses
            .slots
            .insert(key_open.clone(), managed("inst-1", opening_harness, false, false));

        let (idle_harness, archived_idle) = StubHarness::new(Some("store:a"));
        let key_idle = HarnessKey::Thread("t-idle".into());
        service
            .harnesses
            .slots
            .insert(key_idle, managed("inst-1", idle_harness, false, false));

        let broadcasts = service.dispatch_turn("t-open", &mut log);
        assert!(broadcasts.is_empty());
        assert_eq!(*ensure_sessions.lock().unwrap(), vec!["t-open".to_string()]);
        assert!(resolved_opening.lock().unwrap().is_empty());
        assert!(!service.harnesses.harness(&key_open).unwrap().has_background_archive());
        assert!(
            service
                .harnesses
                .harness(&key_open)
                .unwrap()
                .pending_fork_discard()
                .is_none()
        );
        assert_eq!(service.harnesses.pending_orphan_archives.len(), 1);
        assert_eq!(
            service.harnesses.pending_orphan_archives[0].session_id,
            "orphan-before-open"
        );

        service.drain_pending_orphan_archives_with(|_| Some(Vec::new()));
        assert!(service.harnesses.pending_orphan_archives.is_empty());
        assert_eq!(*archived_idle.lock().unwrap(), vec!["orphan-before-open"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transient_db_error_defers_fork_discard_without_dropping_or_archiving() {
        let (mut service, dir) = test_service("transient-db-defer");

        let (mut slot_a, _) = StubHarness::new(Some("store:a"));
        slot_a.pending_discard = Some("orphan-db".into());
        let resolved_a = Arc::clone(&slot_a.resolved_discards);
        let key_a = HarnessKey::Thread("t-a".into());
        service
            .harnesses
            .slots
            .insert(key_a.clone(), managed("inst-1", slot_a, false, false));
        service.harnesses.defer_fork_discard(&key_a, "orphan-db");

        assert_eq!(
            service.check_fork_discard_with_db(&key_a, "orphan-db", None),
            ForkDiscardCheck::Deferred
        );

        service.recheck_deferred_fork_discards_with(|_| None);
        assert!(resolved_a.lock().unwrap().is_empty());
        assert_eq!(
            service.harnesses.deferred_fork_discards(),
            vec![(key_a.clone(), "orphan-db".to_string())]
        );

        service.recheck_deferred_fork_discards_with(|_| Some(Vec::new()));
        assert_eq!(*resolved_a.lock().unwrap(), vec![("orphan-db".into(), true)]);
        assert!(service.harnesses.deferred_fork_discards().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stop_harness_slot_runs_prepare_stop_before_parking_undelivered_discards() {
        let StubServiceHarness {
            mut service,
            dir,
            store_identity,
            ..
        } = test_service_with_stub_factory("stop-prepare-order");
        let mut log = Log::open(dir.join("lever.log")).unwrap();

        let (mut unflushed, _) = StubHarness::new(Some(&store_identity));
        unflushed.pending_discard = Some("orphan-unflushed".into());
        unflushed.stop_flushes_resolved = false;
        let prep_unflushed = Arc::clone(&unflushed.prepare_stop_called);
        let key_a = HarnessKey::Thread("t-unflushed".into());
        service
            .harnesses
            .slots
            .insert(key_a.clone(), managed("inst-1", unflushed, false, false));

        service.stop_harness_slot(&key_a, "test stop", &mut log);
        assert!(*prep_unflushed.lock().unwrap());
        assert_eq!(service.harnesses.pending_orphan_archives.len(), 1);
        assert_eq!(
            service.harnesses.pending_orphan_archives[0].session_id,
            "orphan-unflushed"
        );
        service.harnesses.pending_orphan_archives.clear();

        let (mut flushed, _) = StubHarness::new(Some(&store_identity));
        flushed.pending_discard = Some("orphan-flushed".into());
        flushed.stop_flushes_resolved = true;
        let prep_flushed = Arc::clone(&flushed.prepare_stop_called);
        let key_b = HarnessKey::Thread("t-flushed".into());
        service
            .harnesses
            .slots
            .insert(key_b.clone(), managed("inst-1", flushed, false, false));

        service.stop_harness_slot(&key_b, "test stop", &mut log);
        assert!(*prep_flushed.lock().unwrap());
        assert!(service.harnesses.pending_orphan_archives.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_fork_discard_parks_when_harness_defers_past_deadline() {
        let (mut service, dir) = test_service("resolve-defers");

        let (mut slot_a, _) = StubHarness::new(Some("store:a"));
        slot_a.pending_discard = Some("orphan-busy-expired".into());
        slot_a.defer_on_resolve = true;
        let resolved_a = Arc::clone(&slot_a.resolved_discards);
        let key_a = HarnessKey::Thread("t-a".into());
        service
            .harnesses
            .slots
            .insert(key_a.clone(), managed("inst-1", slot_a, false, false));

        service.resolve_fork_discard(&key_a, "t-a", "orphan-busy-expired");
        assert_eq!(
            *resolved_a.lock().unwrap(),
            vec![
                ("orphan-busy-expired".into(), true),
                ("orphan-busy-expired".into(), false),
            ]
        );
        assert!(
            service
                .harnesses
                .harness(&key_a)
                .unwrap()
                .pending_fork_discard()
                .is_none()
        );
        assert_eq!(service.harnesses.pending_orphan_archives.len(), 1);
        assert_eq!(
            service.harnesses.pending_orphan_archives[0].session_id,
            "orphan-busy-expired"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_abandoned_fork_archives_retries_with_backoff_and_caps_attempts() {
        let (mut service, dir) = test_service("abandoned-backoff-cap");
        let log_path = dir.join("lever.log");
        let mut log = Log::open(log_path.clone()).unwrap();

        let (mut slot_a, archived_a) = StubHarness::new(Some("store:a"));
        slot_a.abandoned_discards.push("orphan-flaky".into());
        let key_a = HarnessKey::Thread("t-a".into());
        service
            .harnesses
            .slots
            .insert(key_a.clone(), managed("inst-1", slot_a, false, false));

        for attempt in 1..=MAX_ORPHAN_ARCHIVE_ATTEMPTS {
            service.collect_abandoned_fork_archives(&mut log);
            assert_eq!(service.harnesses.pending_orphan_archives.len(), 1);
            assert!(service.harnesses.pending_orphan_archives[0].not_before.is_some());
            assert!(service.next_orphan_archive_wait().is_some());

            service.drain_pending_orphan_archives_with(|_| Some(Vec::new()));
            assert_eq!(archived_a.lock().unwrap().len(), usize::from(attempt - 1));
            assert_eq!(service.harnesses.pending_orphan_archives.len(), 1);

            service.harnesses.pending_orphan_archives[0].not_before =
                Instant::now().checked_sub(Duration::from_millis(1));
            service.drain_pending_orphan_archives_with(|_| Some(Vec::new()));
            assert_eq!(archived_a.lock().unwrap().len(), usize::from(attempt));
            assert!(service.harnesses.pending_orphan_archives.is_empty());

            let (mut replacement, archived_next) = StubHarness::new(Some("store:a"));
            replacement.abandoned_discards.push("orphan-flaky".into());
            replacement.archived = Arc::clone(&archived_a);
            let _ = archived_next;
            service
                .harnesses
                .slots
                .insert(key_a.clone(), managed("inst-1", replacement, false, false));
        }

        service.collect_abandoned_fork_archives(&mut log);
        assert!(service.harnesses.pending_orphan_archives.is_empty());
        assert!(service.next_orphan_archive_wait().is_none());
        let log_text = std::fs::read_to_string(&log_path).unwrap();
        assert!(
            log_text.contains("giving up archiving orphan session orphan-flaky"),
            "{log_text}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn due_compactions_defers_while_background_archive_is_active() {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-slots-compaction-bg-defer-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("lever.sqlite"), 1).unwrap();
        let cfg = HarnessConfig {
            id: "inst-1".into(),
            name: "Stub".into(),
            program: "/bin/true".into(),
            args: Vec::new(),
            env: Vec::new(),
            watch_paths: Vec::new(),
            kind: crowbar_protocol::lever::HarnessKind::ClaudeCode,
        };
        let mut service = Service::new(
            store,
            Some(cfg),
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let mut instance = service
            .handle_request(1, true, false, &serde_json::json!({"op":"instances"}), &mut log)
            .reply
            .unwrap()["instances"][0]
            .clone();
        instance["background_compaction"] = serde_json::json!(true);
        let reply = service
            .handle_request(
                1,
                true,
                false,
                &serde_json::json!({"op":"update-instance","instance":instance}),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(reply["reply"], "instance", "{reply}");

        let (mut harness, _) = StubHarness::new(Some("store:a"));
        harness.background_archive = true;
        let key = HarnessKey::Thread("t-compact".into());
        let mut slot = managed("inst-1", harness, false, false);
        slot.idle_since = Instant::now().checked_sub(Duration::from_secs(60));
        slot.context.advertised(
            Some("sess-1"),
            &[HarnessCommand {
                name: "/compact".into(),
                description: String::new(),
                hint: None,
                kind: crowbar_protocol::lever::CommandKind::Slash,
            }],
        );
        slot.context.prompt(
            "sess-1",
            1,
            "hello",
            false,
            Some(Candidate {
                session: "sess-1".into(),
                turn: 1,
                model: None,
            }),
        );
        slot.context.update(
            "sess-1",
            Some(crate::harness::ContextUsage {
                used: 950,
                window: 1000,
                compact_at: Some(800),
            }),
        );
        service.harnesses.slots.insert(key.clone(), slot);

        assert!(service.next_compaction_wait().is_none());
        assert!(service.due_compactions(Instant::now()).is_empty());

        let (mut ready_harness, _) = StubHarness::new(Some("store:a"));
        ready_harness.background_archive = false;
        service.harnesses.slots.get_mut(&key).unwrap().harness = Box::new(ready_harness);

        assert_eq!(service.next_compaction_wait(), Some(Duration::ZERO));
        let due = service.due_compactions(Instant::now());
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].0, key);
        assert_eq!(due[0].1.session, "sess-1");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_limited_claude_delegate_is_held_to_its_folder_for_pictures() {
        use crowbar_protocol::lever::HarnessKind;
        for kind in HarnessKind::ALL {
            let dir = std::env::temp_dir().join(format!("crowbar-slots-sight-{}", crate::sys::random_hex(6)));
            std::fs::create_dir_all(&dir).unwrap();
            let config = crate::harness::HarnessConfig {
                id: "one".into(),
                name: "One".into(),
                program: "one".into(),
                args: Vec::new(),
                env: Vec::new(),
                watch_paths: Vec::new(),
                kind,
            };
            let mut service = Service::new(
                Store::open(&dir.join("lever.sqlite"), 1).unwrap(),
                Some(config),
                Box::new(ProductionHarnessFactory),
                None,
                None,
                dir.join("tool.sock"),
                Duration::from_secs(1),
                Duration::from_secs(1),
                Duration::from_secs(1),
                Duration::from_secs(1),
            );
            for limited in [false, true] {
                let slot = managed("one", StubHarness::new(None).0, false, limited);
                service
                    .harnesses
                    .slots
                    .insert(HarnessKey::Thread("thread".into()), slot);
                let held = limited && kind == HarnessKind::ClaudeCode;
                assert_eq!(
                    service.sight("thread", 1).only_beneath,
                    held.then(|| "/tmp".into()),
                    "{kind:?}"
                );
            }
            service.harnesses.slots.clear();
            assert_eq!(service.sight("thread", 1).only_beneath, None, "{kind:?}");
            let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
            db.execute_batch(
                "PRAGMA foreign_keys=OFF;
                 INSERT INTO threads (id, harness_instance, harness_name, mode, title, cwd, created_at, updated_at) VALUES ('thread', 'opencode', 'OpenCode', 'ask-first', 'Review', '/work', 1, 1);
                 INSERT INTO task_groups (id, parent_thread, parent_turn, caller_key, request_hash, created_at, folder_id)
                 VALUES ('group', 'parent', 1, '', '', 1, '');
                 INSERT INTO tasks (id, group_id, position, instance, model, effort, cwd, access, limited_to, state,
                                    created_at, child_thread, child_turn, at, seq, person_chose)
                 VALUES ('task', 'group', 0, 'one', '', '', '/work', '', 'files-only', 'working', 1, 'thread', 1, 0, 1, 0);",
            )
            .unwrap();
            assert_eq!(
                service.sight("thread", 1).only_beneath,
                (kind == HarnessKind::ClaudeCode).then(|| "/work".into()),
                "after its harness ended, {kind:?}"
            );
            drop(service);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
