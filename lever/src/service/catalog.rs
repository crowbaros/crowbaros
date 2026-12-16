//! Per-instance cached harness catalog state (Models, Modes, Efforts, Commands,
//! steering capability) and the peer requests that query or mutate them.

mod cache;
mod probes;
mod search;
mod selection;

pub(super) use search::Search;
pub(super) use selection::CatalogChoice;

use super::instance_resolve::{customized_models, offers_free_hosted_models};
use super::wire::{
    ACTIVITY, Broadcast, Effects, PeerReply, RequestOutcome, ThreadChange, commands_wire, default_cwd, efforts_reply,
    error_outcome, error_reply, models_event, models_reply, store_failed, thread_updated, unix_now,
};
use super::{HarnessKey, Service};
use crate::factory;
use crate::harness::{self, EffortOption, EffortSelector, EffortTarget, HarnessCommand, ModelCatalog};
use crate::log::Log;
use crate::store::{PendingMoveUpdate, SameSessionTarget, ThreadMeta};
use crowbar_protocol::lever::{
    AccessMode, CHOOSE_ACCESS, CONFIGURED_ACCESS, ErrorCode, Event as WireEvent, HarnessInstanceConfig, InstanceState,
    Reply as WireReply, STARTING_MODES, starting_mode,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A mode the person set between turns, sent to the thread's live session:
/// it is the thread's once the session takes it, so a turn the harness begins
/// meanwhile runs, and is recorded, in the mode the session is in.
struct PendingSetMode {
    /// Peer waiting for the reply, or `None` if it went away.
    peer_id: Option<u64>,
    thread_id: String,
    mode: String,
    /// The mode the thread had, which the session goes back to if the
    /// record cannot take the new one.
    previous: String,
    /// The session is going back to `mode`, the thread's still, after the
    /// record did not take another.
    reverting: bool,
}

/// A change of a thread's Model that waits on its harness.
pub(super) struct PendingSetModel {
    /// Peer waiting for the reply, or `None` if that peer disconnected while
    /// `session/set_config_option` was already in flight on the harness.
    pub(super) peer_id: Option<u64>,
    pub(super) instance_id: String,
    pub(super) thread_id: String,
    pub(super) model: String,
    /// The working directory whose Models the change waits for.
    dir: String,
    /// True when `session/set_config_option` is already in flight on an active
    /// session; false when waiting on the harness's Model catalogue probe.
    in_flight_on_session: bool,
    /// True when the client explicitly passed `instance` in `SetModel`.
    pub(super) requested_instance: bool,
    /// The Model the session goes back to if the change lands after the turn
    /// that asked for it was stopped.
    pub(super) revert_to: Option<String>,
    /// The change takes the session back to its thread's Model after a
    /// stopped change of Model.
    pub(super) reverting: bool,
}

type Efforts = HashMap<String, Vec<EffortOption>>;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum DirectoryOffers {
    Models(ModelCatalog),
    Efforts(Efforts),
}

impl DirectoryOffers {
    fn models(&self) -> Option<&ModelCatalog> {
        match self {
            Self::Models(catalog) => Some(catalog),
            Self::Efforts(_) => None,
        }
    }

    fn efforts(&self) -> &Efforts {
        match self {
            Self::Models(catalog) => &catalog.efforts,
            Self::Efforts(efforts) => efforts,
        }
    }

    fn carry_efforts<'a>(&self, cat: &'a mut ModelCatalog, added: impl Iterator<Item = &'a String>) {
        for model in cat.models.iter().map(|m| &m.id).chain(added) {
            if !cat.efforts.contains_key(model)
                && let Some(levels) = self.efforts().get(model)
            {
                cat.efforts.insert(model.clone(), levels.clone());
            }
        }
    }

    fn carry_default(&self, cat: &mut ModelCatalog) {
        if let Some(existing) = self.models()
            && existing
                .default_model
                .as_ref()
                .is_some_and(|id| cat.models.iter().any(|m| m.id == *id))
        {
            cat.default_model.clone_from(&existing.default_model);
        }
    }

    fn efforts_mut(&mut self) -> &mut Efforts {
        match self {
            Self::Models(catalog) => &mut catalog.efforts,
            Self::Efforts(efforts) => efforts,
        }
    }
}

/// Cached catalog state for one harness instance.
#[derive(Default)]
struct InstanceCatalog {
    fingerprint: Option<[u8; 32]>,
    suspended: Option<[u8; 32]>,
    probed_defaults: HashSet<String>,
    refreshed: HashSet<u64>,
    unverified: HashMap<String, ([u8; 32], Arc<DirectoryOffers>)>,
    /// The Models offered in each working directory Lever has read them for.
    offers: HashMap<String, Arc<DirectoryOffers>>,
    models_refresh_pending: BTreeSet<Option<String>>,
    /// Peers waiting for a `models` reply on this instance:
    /// `(peer_id, include_hidden, dir)`.
    pending_models: Vec<(u64, bool, String)>,
    lookups: HashMap<probes::Probe, HashMap<u64, bool>>,
    reading_keys: Option<probes::ReadingKeys>,
    /// The harness last started for this instance says it can take a message
    /// into a turn under way.
    steering: bool,
    /// Peers that wait for a Model's effort levels on this instance.
    pending_efforts: Vec<(u64, EffortTarget)>,
    /// Models whose effort levels are being probed in the background to
    /// reconcile a tentative effort held across a pending move.
    background_effort_probes: HashSet<EffortTarget>,
    /// The commands this instance's probe session last reported.
    commands: Option<Vec<HarnessCommand>>,
    /// Whether this instance's probe harness has already completed a probe for
    /// what it offers.
    commands_probed: bool,
    /// What this instance offers is to be read once its probe harness is initialized.
    probe_wanted: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct CatalogState {
    by_instance: HashMap<String, InstanceCatalog>,
    checking: Vec<cache::SavedQuery>,
    /// Commands each thread's own session last reported.
    thread_commands: HashMap<String, Vec<HarnessCommand>>,
    pending_set_models: Vec<PendingSetModel>,
    pending_set_modes: Vec<PendingSetMode>,
    /// Threads whose effort was saved via `set-effort` while idle and has not
    /// yet been applied to the harness session on the next turn.
    pending_effort_threads: HashSet<String>,
    tentative_efforts: HashMap<String, (String, EffortTarget, String)>,
    /// Threads whose session the harness is setting to a mode or effort with
    /// no turn waiting on it.
    modes_in_flight: Vec<(String, Instant)>,
}

impl CatalogState {
    fn instance(&self, instance_id: &str) -> Option<&InstanceCatalog> {
        self.by_instance.get(instance_id)
    }

    fn instance_mut(&mut self, instance_id: &str) -> &mut InstanceCatalog {
        self.by_instance.entry(instance_id.to_string()).or_default()
    }

    fn catalog(&self, instance_id: &str, dir: &str) -> Option<&ModelCatalog> {
        self.instance(instance_id)?.offers.get(dir)?.models()
    }

    pub(super) fn home_models_event(&self, instance: &HarnessInstanceConfig) -> Option<Broadcast> {
        let current = self.catalog(&instance.id, &default_cwd())?;
        let models = customized_models(Some(&instance.models), current, false);
        let free = offers_free_hosted_models(instance);
        let steering = self.steering(&instance.id);
        Some(Broadcast {
            thread_id: ACTIVITY.to_string(),
            message: models_event(Some(&instance.id), current, models, free, steering),
        })
    }

    fn clear_instance_catalog(&mut self, instance_id: &str) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.offers.clear();
            cat.unverified.clear();
            cat.lookups.clear();
            cat.reading_keys = None;
            cat.fingerprint = None;
            cat.suspended = None;
            cat.probed_defaults.clear();
            cat.refreshed.clear();
            cat.background_effort_probes.clear();
            cat.commands = None;
            cat.commands_probed = false;
            cat.probe_wanted.clear();
            cat.models_refresh_pending.clear();
        }
    }

    pub(super) fn remove_instance(&mut self, instance_id: &str) {
        self.by_instance.remove(instance_id);
        self.tentative_efforts.retain(|_, (inst, _, _)| inst != instance_id);
    }

    pub(super) fn has_active_work_for(&self, key: &HarnessKey) -> bool {
        match key {
            HarnessKey::Thread(tid) => {
                self.pending_set_models
                    .iter()
                    .any(|p| p.in_flight_on_session && p.thread_id == *tid)
                    || self.pending_set_modes.iter().any(|p| p.thread_id == *tid)
                    || self.has_mode_in_flight(tid)
            }
            HarnessKey::Probe(instance_id) => {
                self.by_instance.get(instance_id).is_some_and(|cat| {
                    !cat.lookups.is_empty()
                        || !cat.pending_models.is_empty()
                        || !cat.pending_efforts.is_empty()
                        || !cat.background_effort_probes.is_empty()
                        || !cat.probe_wanted.is_empty()
                }) || self
                    .pending_set_models
                    .iter()
                    .any(|p| !p.in_flight_on_session && p.instance_id == *instance_id)
            }
            HarnessKey::Title(_) => false,
        }
    }

    pub(super) fn clear_on_all_harnesses_stopped_for(&mut self, instance_id: &str) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.lookups.clear();
            cat.reading_keys = None;
            cat.background_effort_probes.clear();
            cat.commands = None;
            cat.commands_probed = false;
            cat.probe_wanted.clear();
            cat.models_refresh_pending.clear();
        }
    }

    pub(super) fn clear_thread_ephemeral_on_all_stopped(&mut self) {
        self.thread_commands.clear();
        self.pending_effort_threads.clear();
    }

    pub(super) fn on_peer_gone(&mut self, peer_id: u64) {
        self.stop_lookup(peer_id);
        self.checking.retain(|query| query.peer != peer_id);
        for pending in &mut self.pending_set_modes {
            if pending.peer_id == Some(peer_id) {
                pending.peer_id = None;
            }
        }
        for cat in self.by_instance.values_mut() {
            cat.pending_models.retain(|(id, _, _)| *id != peer_id);
            cat.pending_efforts.retain(|(id, _)| *id != peer_id);
        }
        self.pending_set_models.retain_mut(|p| {
            if p.peer_id == Some(peer_id) {
                if p.in_flight_on_session {
                    p.peer_id = None;
                    true
                } else {
                    false
                }
            } else {
                true
            }
        });
    }

    pub(super) fn fail_pending_probe(&mut self, instance_id: &str, message: &str, replies: &mut Vec<PeerReply>) {
        self.refuse_probe_waiters(instance_id, ErrorCode::HarnessError, message, replies);
    }

    /// Refuses each peer that waits on an instance's probe harness: for its
    /// Models, for a Model's effort levels, or to set a thread's Model once
    /// the Models are read.
    pub(super) fn refuse_probe_waiters(
        &mut self,
        instance_id: &str,
        code: ErrorCode,
        message: &str,
        replies: &mut Vec<PeerReply>,
    ) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.lookups.clear();
            cat.reading_keys = None;
            for (peer_id, _, _) in cat.pending_models.drain(..) {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply(code.clone(), message),
                    subscribe: None,
                });
            }
            for (peer_id, _) in cat.pending_efforts.drain(..) {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply(code.clone(), message),
                    subscribe: None,
                });
            }
        }
        self.refuse_set_models_waiting_on_models(instance_id, &code, message, replies);
    }

    /// Refuses each peer that waits for an instance's Models, or to set a
    /// thread's Model once they are read. A peer that waits for a Model's
    /// effort levels waits on.
    pub(super) fn refuse_models_waiters(
        &mut self,
        instance_id: &str,
        code: ErrorCode,
        message: &str,
        replies: &mut Vec<PeerReply>,
    ) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.lookups.retain(|probe, _| probe.model.is_some());
            for (peer_id, _, _) in cat.pending_models.drain(..) {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply(code.clone(), message),
                    subscribe: None,
                });
            }
        }
        self.refuse_set_models_waiting_on_models(instance_id, &code, message, replies);
    }

    fn refuse_set_models_waiting_on_models(
        &mut self,
        instance_id: &str,
        code: &ErrorCode,
        message: &str,
        replies: &mut Vec<PeerReply>,
    ) {
        let mut remaining = Vec::new();
        for item in std::mem::take(&mut self.pending_set_models) {
            if item.in_flight_on_session || item.instance_id != instance_id {
                remaining.push(item);
            } else if let Some(peer_id) = item.peer_id {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply(code.clone(), message),
                    subscribe: None,
                });
            }
        }
        self.pending_set_models = remaining;
    }

    /// Refuses each peer that waits for an instance's Models in `dir`, or to
    /// set a thread's Model once they are read.
    pub(super) fn refuse_models_waiters_in(
        &mut self,
        instance_id: &str,
        dir: &str,
        code: &ErrorCode,
        message: &str,
        replies: &mut Vec<PeerReply>,
    ) {
        let mut refused: Vec<u64> = self
            .take_models_waiters(instance_id, dir)
            .into_iter()
            .map(|(peer_id, _)| peer_id)
            .collect();
        let mut remaining = Vec::new();
        for item in std::mem::take(&mut self.pending_set_models) {
            if !item.in_flight_on_session && item.instance_id == instance_id && item.dir == dir {
                refused.extend(item.peer_id);
            } else {
                remaining.push(item);
            }
        }
        self.pending_set_models = remaining;
        replies.extend(refused.into_iter().map(|peer_id| PeerReply {
            peer_id,
            message: error_reply(code.clone(), message),
            subscribe: None,
        }));
    }

    pub(super) fn replace_refreshed_offers(&mut self, instance: &str, dir: &str) {
        let Some(cat) = self.by_instance.get_mut(instance) else {
            return;
        };
        for (probe, readers) in &cat.lookups {
            if probe.dir == dir && probe.model.is_none() && readers.values().any(|refresh| *refresh) {
                cat.refreshed
                    .extend(readers.iter().filter_map(|(&peer, &refresh)| refresh.then_some(peer)));
                cat.offers.remove(dir);
                cat.unverified.remove(dir);
                cat.probed_defaults.remove(dir);
            }
        }
    }

    /// Takes the peers that wait for an instance's Models in `dir`, each with
    /// whether it asked for the hidden ones too.
    pub(super) fn take_models_waiters(&mut self, instance_id: &str, dir: &str) -> Vec<(u64, bool)> {
        let Some(cat) = self.by_instance.get_mut(instance_id) else {
            return Vec::new();
        };
        cat.lookups.retain(|probe, _| probe.dir != dir || probe.model.is_some());
        let mut waiting = Vec::new();
        cat.pending_models.retain(|(peer_id, include_hidden, wanted)| {
            if wanted == dir {
                waiting.push((*peer_id, *include_hidden));
                false
            } else {
                true
            }
        });
        waiting
    }

    /// Takes each change of a thread's Model that waited for an instance's
    /// Models in `dir` to be read, in the order they were asked.
    pub(super) fn take_set_models_waiting_on_models(&mut self, instance_id: &str, dir: &str) -> Vec<PendingSetModel> {
        let mut waiting = Vec::new();
        let mut remaining = Vec::new();
        for item in std::mem::take(&mut self.pending_set_models) {
            if item.in_flight_on_session || item.instance_id != instance_id || item.dir != dir {
                remaining.push(item);
            } else {
                waiting.push(item);
            }
        }
        self.pending_set_models = remaining;
        waiting
    }

    /// Takes the change of Model that is on its way to a thread's session.
    pub(super) fn take_set_model_on_session(&mut self, thread_id: &str) -> Option<PendingSetModel> {
        let pos = self
            .pending_set_models
            .iter()
            .position(|p| p.in_flight_on_session && p.thread_id == thread_id)?;
        Some(self.pending_set_models.remove(pos))
    }

    /// Lets go of a change of Model on its way to a thread's session that
    /// no peer waits on, and gives it back.
    pub(super) fn forget_unwatched_set_model(&mut self, thread_id: &str) -> Option<PendingSetModel> {
        let pos = self
            .pending_set_models
            .iter()
            .position(|p| p.in_flight_on_session && p.peer_id.is_none() && p.thread_id == thread_id)?;
        Some(self.pending_set_models.remove(pos))
    }

    /// Keeps a thread held until its session, sent back to `model` after a
    /// stopped change of Model, answers.
    pub(super) fn hold_for_model_revert(&mut self, instance_id: String, thread_id: &str, model: String) {
        self.pending_set_models.push(PendingSetModel {
            peer_id: None,
            instance_id,
            thread_id: thread_id.to_string(),
            model,
            dir: String::new(),
            in_flight_on_session: true,
            requested_instance: false,
            revert_to: None,
            reverting: true,
        });
    }

    /// Keeps a thread held until its session answers a change of Model that
    /// no peer waits on. `revert_to` is the Model the session goes back to
    /// once it takes the change.
    pub(super) fn hold_for_set_model(
        &mut self,
        instance_id: String,
        thread_id: &str,
        model: String,
        revert_to: Option<String>,
    ) {
        self.pending_set_models.push(PendingSetModel {
            peer_id: None,
            instance_id,
            thread_id: thread_id.to_string(),
            model,
            dir: String::new(),
            in_flight_on_session: true,
            requested_instance: false,
            revert_to,
            reverting: false,
        });
    }

    /// What an instance's probe harness, now initialized, is to read: the
    /// working directories whose Models are wanted, and each Model whose
    /// effort levels a peer or background reconciliation waits for.
    pub(super) fn take_probe_wants(&mut self, instance_id: &str) -> (Vec<String>, Vec<EffortTarget>) {
        let mut dirs: Vec<String> = self
            .pending_set_models
            .iter()
            .filter(|p| !p.in_flight_on_session && p.instance_id == instance_id)
            .map(|p| p.dir.clone())
            .collect();
        let cat = self.instance_mut(instance_id);
        cat.reading_keys = None;
        dirs.extend(std::mem::take(&mut cat.probe_wanted));
        dirs.extend(cat.pending_models.iter().map(|(_, _, dir)| dir.clone()));
        dirs.extend(cat.lookups.keys().filter(|p| p.model.is_none()).map(|p| p.dir.clone()));
        let mut unique = Vec::new();
        for dir in dirs {
            if !unique.contains(&dir) {
                unique.push(dir);
            }
        }
        let mut models = Vec::new();
        let lookups = cat
            .lookups
            .keys()
            .filter_map(|p| Some(EffortTarget::new(&p.dir, p.model.as_ref()?)));
        for model in cat
            .pending_efforts
            .iter()
            .map(|(_, m)| m)
            .chain(&cat.background_effort_probes)
            .cloned()
            .chain(lookups)
        {
            if !models.contains(&model) {
                models.push(model);
            }
        }
        (unique, models)
    }

    /// Nothing waits to be read by an instance's probe harness, which is
    /// gone.
    pub(super) fn probe_harness_gone(&mut self, instance_id: &str) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.lookups.clear();
            cat.reading_keys = None;
            cat.probe_wanted.clear();
            cat.models_refresh_pending.clear();
            cat.background_effort_probes.clear();
        }
    }

    pub(super) fn set_tentative_effort(
        &mut self,
        thread_id: &str,
        instance_id: &str,
        target: &EffortTarget,
        effort: &str,
    ) {
        self.tentative_efforts.insert(
            thread_id.to_string(),
            (instance_id.to_string(), target.clone(), effort.to_string()),
        );
    }

    pub(super) fn clear_tentative_effort(&mut self, thread_id: &str) {
        self.tentative_efforts.remove(thread_id);
    }

    pub(super) fn forget_thread_commands(&mut self, thread_id: &str) {
        self.thread_commands.remove(thread_id);
    }

    pub(super) fn finish_background_effort_probe(&mut self, instance_id: &str, target: &EffortTarget) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.background_effort_probes.remove(target);
        }
    }

    pub(super) fn take_matching_tentative_efforts(
        &mut self,
        instance_id: &str,
        target: &EffortTarget,
    ) -> Vec<(String, String)> {
        let mut matched = Vec::new();
        self.tentative_efforts.retain(|tid, (inst, m, eff)| {
            if inst == instance_id && m == target {
                matched.push((tid.clone(), eff.clone()));
                false
            } else {
                true
            }
        });
        matched
    }

    /// Notes that an instance's probe harness has read what it offers.
    pub(super) fn note_offer_read(&mut self, instance_id: &str) {
        self.instance_mut(instance_id).commands_probed = true;
    }

    /// Whether the harness last started for an instance can take a message
    /// into a turn under way.
    pub(super) fn steering(&self, instance_id: &str) -> bool {
        self.instance(instance_id).is_some_and(|c| c.steering)
    }

    /// Keeps whether the harness last started for an instance can take a
    /// message into a turn under way.
    pub(super) fn note_steering(&mut self, instance_id: &str, steering: bool) {
        self.instance_mut(instance_id).steering = steering;
    }

    /// Takes the peers that wait for a Model's effort levels on an instance.
    pub(super) fn take_efforts_waiters(&mut self, instance_id: &str, target: &EffortTarget) -> Vec<u64> {
        self.by_instance.get_mut(instance_id).map_or_default(|cat| {
            cat.lookups
                .retain(|probe, _| probe.dir != target.cwd || probe.model.as_ref() != Some(&target.model));
            let w: Vec<u64> = cat
                .pending_efforts
                .iter()
                .filter(|(_, wanted)| wanted == target)
                .map(|(peer_id, _)| *peer_id)
                .collect();
            cat.pending_efforts.retain(|(_, wanted)| wanted != target);
            w
        })
    }

    pub(super) fn commands_for(&self, thread: &str) -> Option<&[HarnessCommand]> {
        self.thread_commands.get(thread).map(Vec::as_slice)
    }

    pub(super) fn is_thread_control(&self, thread: &str, text: &str) -> bool {
        use crowbar_protocol::lever::CommandKind;

        let Some(name) = text.split_whitespace().next().and_then(|word| word.strip_prefix('/')) else {
            return false;
        };
        self.thread_commands.get(thread).is_some_and(|commands| {
            commands.iter().any(|cmd| {
                if super::compaction::compact_command(cmd) {
                    super::compaction::is_compact(cmd.kind, text)
                } else {
                    !matches!(cmd.kind, CommandKind::Slash | CommandKind::Skill) && cmd.name == name
                }
            })
        })
    }

    /// Keeps the commands a thread's session reports, and gives them back
    /// when they are not the ones it held.
    pub(super) fn note_thread_commands(
        &mut self,
        thread_id: &str,
        commands: Vec<HarnessCommand>,
    ) -> Option<&[HarnessCommand]> {
        if self.thread_commands.get(thread_id) == Some(&commands) {
            return None;
        }
        self.thread_commands.insert(thread_id.to_string(), commands);
        self.thread_commands.get(thread_id).map(Vec::as_slice)
    }

    /// Keeps the commands an instance's probe session reports, and gives
    /// them back when they are not the ones it held.
    pub(super) fn note_instance_commands(
        &mut self,
        instance_id: &str,
        commands: Vec<HarnessCommand>,
    ) -> Option<&[HarnessCommand]> {
        let cat = self.instance_mut(instance_id);
        if cat.commands.as_ref() == Some(&commands) {
            return None;
        }
        cat.commands = Some(commands);
        cat.commands.as_deref()
    }

    /// Whether a thread's effort, saved while it was idle, has yet to reach
    /// its session.
    pub(super) fn has_pending_effort(&self, thread_id: &str) -> bool {
        self.pending_effort_threads.contains(thread_id)
    }

    /// A thread's saved effort no longer waits to reach its session.
    pub(super) fn forget_pending_effort(&mut self, thread_id: &str) {
        self.pending_effort_threads.remove(thread_id);
    }

    /// Notes that a thread's session was asked for a mode or effort with no
    /// turn waiting on it.
    pub(super) fn mode_asked(&mut self, thread_id: &str) {
        self.modes_in_flight.push((thread_id.to_string(), Instant::now()));
    }

    /// A thread's session is no longer being set to a mode or effort.
    pub(super) fn mode_settled(&mut self, thread_id: &str) {
        self.modes_in_flight.retain(|(t, _)| t != thread_id);
    }

    pub(super) fn fail_pending_for_thread(&mut self, thread_id: &str, message: &str, replies: &mut Vec<PeerReply>) {
        let mut remaining_set_models = Vec::new();
        for item in self.pending_set_models.drain(..) {
            if item.in_flight_on_session && item.thread_id == thread_id {
                if let Some(peer_id) = item.peer_id {
                    replies.push(PeerReply {
                        peer_id,
                        message: error_reply(ErrorCode::HarnessError, message),
                        subscribe: None,
                    });
                }
            } else {
                remaining_set_models.push(item);
            }
        }
        self.pending_set_models = remaining_set_models;

        let mut remaining_set_modes = Vec::new();
        for item in self.pending_set_modes.drain(..) {
            if item.thread_id == thread_id {
                if let Some(peer_id) = item.peer_id {
                    replies.push(PeerReply {
                        peer_id,
                        message: error_reply(ErrorCode::HarnessError, message),
                        subscribe: None,
                    });
                }
            } else {
                remaining_set_modes.push(item);
            }
        }
        self.pending_set_modes = remaining_set_modes;
    }

    pub(super) fn min_mode_wait(&self, stop_timeout: Duration) -> Option<Duration> {
        self.modes_in_flight
            .iter()
            .map(|(_, asked)| stop_timeout.saturating_sub(asked.elapsed()))
            .min()
    }

    pub(super) fn overdue_mode_threads(&self, stop_timeout: Duration) -> Vec<String> {
        let mut threads: Vec<String> = self
            .modes_in_flight
            .iter()
            .filter(|(_, asked)| asked.elapsed() >= stop_timeout)
            .map(|(tid, _)| tid.clone())
            .collect();
        threads.sort();
        threads.dedup();
        threads
    }

    pub(super) fn has_pending_set_model(&self, thread_id: &str) -> bool {
        self.pending_set_models.iter().any(|p| p.thread_id == thread_id)
    }

    pub(super) fn has_mode_in_flight(&self, thread_id: &str) -> bool {
        self.modes_in_flight.iter().any(|(t, _)| t == thread_id)
    }
}

impl Service {
    /// The working directory whose Models a thread in `cwd` on `instance_id`
    /// is offered: `cwd` itself when the instance's harness reads its Models
    /// per directory, and otherwise, or with none, the person's home.
    pub(super) fn models_dir(&self, instance_id: &str, cwd: Option<&str>) -> String {
        let follows = self
            .instance_config(instance_id)
            .is_some_and(|inst| factory::describe(inst.kind).models_follow_cwd);
        match cwd.filter(|c| follows && !c.is_empty()) {
            Some(cwd) => cwd.to_string(),
            None => default_cwd(),
        }
    }

    /// The working directory whose Models a thread is offered, on the
    /// instance its harness runs.
    pub(super) fn thread_models_dir(&self, thread_id: &str, instance_id: &str) -> String {
        let cwd = self.recorded().meta(thread_id).ok().flatten().map(|meta| meta.cwd);
        self.models_dir(instance_id, cwd.as_deref())
    }

    /// The Models an instance's harness offers in `dir`, when Lever has read
    /// them.
    pub(super) fn model_catalog(&self, instance_id: &str, dir: &str) -> Option<&ModelCatalog> {
        self.catalog.catalog(instance_id, dir)
    }

    pub(super) fn effort_levels(&self, instance: &str, dir: &str, model: &str) -> Option<&[EffortOption]> {
        self.catalog
            .instance(instance)?
            .offers
            .get(dir)?
            .efforts()
            .get(model)
            .map(Vec::as_slice)
    }

    pub(super) fn note_efforts(
        &mut self,
        instance: &str,
        dir: &str,
        model: &str,
        levels: Vec<EffortOption>,
        log: &mut Log,
    ) {
        if self.any_free_models_stale_for(instance) || self.effort_levels(instance, dir, model) == Some(&levels) {
            return;
        }
        let offers = self
            .catalog
            .instance_mut(instance)
            .offers
            .entry(dir.into())
            .or_insert_with(|| Arc::new(DirectoryOffers::Efforts(HashMap::new())));
        Arc::make_mut(offers).efforts_mut().insert(model.into(), levels);
        self.save_catalog(instance, dir, log);
    }

    /// The Models an instance's harness offers in the person's home.
    fn home_catalog(&self, instance_id: &str) -> Option<&ModelCatalog> {
        self.model_catalog(instance_id, &default_cwd())
    }

    pub(super) fn thread_control_requested(&self, thread: &str, text: &str) -> bool {
        self.catalog.is_thread_control(thread, text)
    }

    pub(super) fn configured_access(&self, instance: &str) -> bool {
        self.instance_config(instance)
            .is_some_and(|inst| inst.kind.configured_access())
    }

    pub(super) fn start_access(&self, instance: &str) -> String {
        let start = self.new_thread_start();
        if self.configured_access(instance) {
            return start.access_for(instance).unwrap_or(CONFIGURED_ACCESS).to_string();
        }
        start
            .mode
            .as_deref()
            .filter(|id| STARTING_MODES.contains(id))
            .filter(|id| self.instance_config(instance).is_none_or(|i| i.kind.permits_mode(id)))
            .unwrap_or(crate::harness::STARTING_MODE)
            .to_string()
    }

    pub(super) fn default_mode(&self) -> String {
        let Some(instance) = self.default_instance_id() else {
            return crate::harness::STARTING_MODE.into();
        };
        let start = self.start_access(&instance);
        if start == CONFIGURED_ACCESS
            && let Some(mode) = self.home_catalog(&instance).and_then(|c| c.modes.first())
        {
            return mode.clone();
        }
        start
    }

    /// Free hosted Models flag for the default/primary OpenCode instance (for
    /// `status` and backwards compatibility).
    pub(super) fn free_hosted_models(&self) -> bool {
        self.default_opencode_instance_id()
            .is_some_and(|id| self.free_hosted_models_for(&id))
    }

    /// Whether the person has at least one enabled harness instance ready with
    /// a Model source (free hosted Models enabled, signed in, an ACP command,
    /// or a harness known to offer Models), without starting an idle harness.
    pub(super) fn models_chosen(&self) -> bool {
        let settings = self.instances.settings();
        for inst in settings.enabled_instances() {
            if let Some(cat) = self.home_catalog(&inst.id) {
                if !cat.supported || !cat.models.is_empty() || !inst.models.added.is_empty() {
                    return true;
                }
                continue;
            }
            if offers_free_hosted_models(inst) {
                return true;
            }
            let st = self.instance_status(inst);
            match st.state {
                InstanceState::Ready | InstanceState::SignedIn => return true,
                InstanceState::NotSignedIn if self.instance_provider_models_seen(&inst.id) => return true,
                _ => {}
            }
        }
        false
    }

    pub(super) fn note_provider_models_seen(&mut self, instance_id: &str, seen: bool, log: &mut Log) {
        if self.free_hosted_models_for(instance_id) || self.instance_provider_models_seen(instance_id) == seen {
            return;
        }
        if let Err(err) = self.store.set_instance_provider_models_seen(instance_id, seen) {
            store_failed(log, &err);
        }
    }

    fn record_catalog_choice(&mut self, instance_id: &str, catalog: &ModelCatalog, log: &mut Log) {
        if !catalog.supported {
            return;
        }
        self.note_provider_models_seen(instance_id, !catalog.models.is_empty(), log);
    }

    fn update_model_catalog(
        &mut self,
        instance_id: &str,
        dir: &str,
        mut cat: ModelCatalog,
        update_default: bool,
    ) -> bool {
        if self.any_free_models_stale_for(instance_id) {
            return false;
        }
        let supports_modes = self.any_harness_supports_modes_for(instance_id);
        let added = self
            .instances
            .settings()
            .instance(instance_id)
            .into_iter()
            .flat_map(|inst| inst.models.added.iter().map(|m| &m.id));
        let slot = self.catalog.instance_mut(instance_id);
        let previous = slot.offers.get(dir);
        let existing = previous.and_then(|offers| offers.models());
        if update_default && slot.fingerprint.is_none() {
            slot.probed_defaults.insert(dir.to_owned());
        }
        if !update_default && let Some(previous) = previous {
            previous.carry_default(&mut cat);
        }
        if cat.modes.is_empty()
            && supports_modes
            && let Some(existing) = existing
        {
            cat.modes.clone_from(&existing.modes);
        }
        if let Some(previous) = previous {
            previous.carry_efforts(&mut cat, added);
        }
        if existing == Some(&cat) {
            return false;
        }
        slot.offers
            .insert(dir.to_string(), Arc::new(DirectoryOffers::Models(cat)));
        true
    }

    /// Keeps the Models an instance's harness offers in `dir`, and tells
    /// every peer when those of the person's home change.
    pub(super) fn apply_model_catalog(
        &mut self,
        instance_id: &str,
        dir: &str,
        cat: ModelCatalog,
        update_default: bool,
        log: &mut Log,
        effects: &mut Effects,
    ) {
        if dir == default_cwd() {
            self.record_catalog_choice(instance_id, &cat, log);
        }
        if !self.update_model_catalog(instance_id, dir, cat, update_default) {
            return;
        }
        self.save_catalog(instance_id, dir, log);
        if dir == default_cwd()
            && let Some(instance) = self.instance_config(instance_id)
        {
            effects.broadcasts.extend(self.catalog.home_models_event(instance));
        }
    }

    pub(super) fn handle_models(
        &mut self,
        peer_id: u64,
        requested_instance: Option<&str>,
        cwd: Option<&str>,
        refresh: bool,
        include_hidden: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        let inst = match self.resolve_query_instance(requested_instance) {
            Ok(inst) => inst,
            Err(outcome) => return outcome,
        };
        let instance_id = inst.id.clone();
        let dir = self.models_dir(&instance_id, cwd);

        if self.any_free_models_stale_for(&instance_id) {
            return error_outcome(
                ErrorCode::Working,
                "Lever is restarting the harness after its settings changed; try again when active turns finish.",
            );
        }
        if !refresh && self.defer_saved_query(peer_id, &instance_id, &dir, cache::Query::Models { include_hidden }) {
            return RequestOutcome::default();
        }
        let probe_key = HarnessKey::Probe(instance_id.clone());
        let empty_cached = self
            .model_catalog(&instance_id, &dir)
            .is_some_and(|c| c.supported && c.models.is_empty());
        let others_hold_models = self.catalog.instance(&instance_id).is_some_and(|c| {
            c.offers
                .iter()
                .any(|(other, offers)| *other != dir && offers.models().is_some_and(|cat| !cat.models.is_empty()))
        });
        let restart =
            refresh || (empty_cached && (!factory::describe(inst.kind).models_follow_cwd || !others_hold_models));
        if restart && !self.slot_has_active_work(&probe_key) {
            if self.probe_harness(&instance_id).is_some() {
                self.stop_harness_slot(&probe_key, "to refresh Models", log);
            }
        } else if refresh && self.probe_harness(&instance_id).is_some() {
            self.catalog
                .instance_mut(&instance_id)
                .models_refresh_pending
                .insert(cwd.map(|_| dir.clone()));
        }
        if refresh || empty_cached {
            let scope = (!refresh || cwd.is_some()).then_some(dir.as_str());
            self.forget_offers(&instance_id, scope, log);
        }
        if !refresh
            && !empty_cached
            && let Some(catalog) = self.model_catalog(&instance_id, &dir).cloned()
        {
            let models = self.customized_models_for(&instance_id, &catalog, include_hidden);
            let free = self.free_hosted_models_for(&instance_id);
            let steering = self.catalog.steering(&instance_id);
            return RequestOutcome {
                reply: Some(models_reply(Some(&instance_id), &catalog, models, free, steering)),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        if let Err(err) = self.ensure_harness(probe_key.clone(), &instance_id, log) {
            return error_outcome(ErrorCode::HarnessError, &err);
        }
        self.clear_idle_since(&probe_key);
        self.catalog
            .instance_mut(&instance_id)
            .pending_models
            .push((peer_id, include_hidden, dir.clone()));
        if let Some(harness) = self.probe_harness_mut(&instance_id)
            && harness.is_initialized()
        {
            harness.probe_models(&dir);
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Has the harness for `instance_id` say what it offers, starting its
    /// probe process if need be: its Models, its modes, and the commands that
    /// follow.
    pub(super) fn read_what_the_harness_offers(&mut self, instance_id: &str, dir: String, log: &mut Log) {
        let probe_key = HarnessKey::Probe(instance_id.to_string());
        if self.ensure_harness(probe_key.clone(), instance_id, log).is_err() {
            return;
        }
        self.clear_idle_since(&probe_key);
        match self.probe_harness_mut(instance_id) {
            Some(harness) if harness.is_initialized() => harness.probe_models(&dir),
            _ => {
                self.catalog.instance_mut(instance_id).probe_wanted.insert(dir);
            }
        }
    }

    pub(super) fn handle_commands(
        &mut self,
        thread_id: Option<&str>,
        requested_instance: Option<&str>,
        log: &mut Log,
    ) -> RequestOutcome {
        let (instance_id, use_thread_commands) = if let Some(tid) = thread_id {
            match self.recorded().meta(tid) {
                Ok(Some(meta)) => {
                    let Some(id) = self.resolve_thread_instance(&meta) else {
                        return error_outcome(ErrorCode::NoHarness, "No harness is available.");
                    };
                    if let Err(outcome) = self.resolve_runnable_instance(&id, true, meta.harness_name.as_deref()) {
                        return outcome;
                    }
                    let same_session = meta.session_instance.as_deref().is_none_or(|s| s == id);
                    (id, same_session)
                }
                Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {tid}.")),
                Err(err) => return error_outcome(ErrorCode::StorageError, &err),
            }
        } else {
            match self.resolve_query_instance(requested_instance) {
                Ok(inst) => (inst.id, false),
                Err(outcome) => return outcome,
            }
        };

        let known = thread_id
            .filter(|_| use_thread_commands)
            .and_then(|tid| self.catalog.thread_commands.get(tid))
            .or_else(|| self.catalog.instance(&instance_id).and_then(|c| c.commands.as_ref()));
        let reply = WireReply::Commands {
            thread: thread_id.map(str::to_string),
            instance: Some(instance_id.clone()),
            commands: match thread_id.filter(|_| use_thread_commands) {
                Some(thread) => self.commands_with_context(thread, known.map_or_default(Vec::as_slice)),
                None => commands_wire(known.map_or_default(Vec::as_slice)),
            },
            known: known.is_some(),
        }
        .into();
        let commands_probed = self.catalog.instance(&instance_id).is_some_and(|c| c.commands_probed);
        let probing = self
            .catalog
            .instance(&instance_id)
            .is_some_and(|c| !c.probe_wanted.is_empty())
            || self
                .probe_harness(&instance_id)
                .is_some_and(crate::harness::Harness::probing_models);
        if known.is_none() && !commands_probed && !probing && !self.any_free_models_stale_for(&instance_id) {
            self.read_what_the_harness_offers(&instance_id, default_cwd(), log);
        }
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(super) fn handle_efforts(
        &mut self,
        peer_id: u64,
        requested_instance: Option<&str>,
        cwd: Option<&str>,
        model: &str,
        log: &mut Log,
    ) -> RequestOutcome {
        let inst = match self.resolve_query_instance(requested_instance) {
            Ok(inst) => inst,
            Err(outcome) => return outcome,
        };
        let instance_id = inst.id.clone();

        if self.any_free_models_stale_for(&instance_id) {
            return error_outcome(
                ErrorCode::Working,
                "Lever is restarting the harness after its settings changed; try again when active turns finish.",
            );
        }
        let dir = self.models_dir(&instance_id, cwd);
        if self.defer_saved_query(
            peer_id,
            &instance_id,
            &dir,
            cache::Query::Efforts { model: model.into() },
        ) {
            return RequestOutcome::default();
        }
        if let Some(catalog) = self.model_catalog(&instance_id, &dir)
            && catalog.supported
            && !catalog.models.is_empty()
            && let Err(outcome) = self.check_model_offer(&instance_id, catalog, model)
        {
            return outcome;
        }
        if let Some(levels) = self.effort_levels(&instance_id, &dir, model) {
            return RequestOutcome {
                reply: Some(efforts_reply(Some(&instance_id), model, levels)),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        let probe_key = HarnessKey::Probe(instance_id.clone());
        if let Err(err) = self.ensure_harness(probe_key.clone(), &instance_id, log) {
            return error_outcome(ErrorCode::HarnessError, &err);
        }
        self.clear_idle_since(&probe_key);
        self.catalog
            .instance_mut(&instance_id)
            .pending_efforts
            .push((peer_id, EffortTarget::new(&dir, model)));
        if let Some(harness) = self.probe_harness_mut(&instance_id)
            && harness.is_initialized()
        {
            harness.probe_efforts(&dir, model);
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Whether `effort` is one a thread on `instance_id` + `model` can take.
    pub(super) fn check_effort(
        &self,
        instance_id: Option<&str>,
        cwd: &str,
        model: Option<&str>,
        effort: &str,
    ) -> Result<(), RequestOutcome> {
        let Some(id) = instance_id else {
            return Ok(());
        };
        let dir = self.models_dir(id, Some(cwd));
        let model = model.or_else(|| self.model_catalog(id, &dir)?.default_model.as_deref());
        if let Some(levels) = model.and_then(|m| self.effort_levels(id, &dir, m))
            && !levels.iter().any(|level| level.id == effort)
        {
            return Err(error_outcome(
                ErrorCode::InvalidEffort,
                &format!(
                    "This thread's Model does not offer the effort {effort}.{}",
                    selection::hint(levels.iter().map(|l| l.id.as_str()))
                ),
            ));
        }
        Ok(())
    }

    pub(super) fn handle_set_effort(&mut self, thread_id: &str, effort: Option<&str>, log: &mut Log) -> RequestOutcome {
        self.record().save_endings();
        let meta = match self.recorded().meta(thread_id) {
            Ok(Some(meta)) => {
                if meta.working_turn.is_some() || self.thread_busy(thread_id) {
                    return error_outcome(ErrorCode::Working, "This thread is already working on a turn.");
                }
                meta
            }
            Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let instance_id = self.resolve_thread_instance(&meta);
        if let Some(effort) = effort
            && let Err(outcome) = self.check_effort(instance_id.as_deref(), &meta.cwd, meta.model.as_deref(), effort)
        {
            return outcome;
        }
        if let Err(err) = self.store.set_thread_effort(thread_id, effort, unix_now()) {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        self.catalog.clear_tentative_effort(thread_id);
        self.catalog.pending_effort_threads.insert(thread_id.to_string());
        self.update_last_pick(instance_id.as_deref(), meta.model.as_deref(), Some(effort), log);
        RequestOutcome {
            reply: Some(
                WireReply::EffortSet {
                    thread: thread_id.to_string(),
                    effort: effort.map(str::to_string),
                }
                .into(),
            ),
            subscribe: None,
            broadcasts: vec![thread_updated(
                thread_id,
                ThreadChange {
                    effort: Some(effort.map(str::to_string)),
                    ..ThreadChange::default()
                },
            )],
        }
    }

    /// The event that tells who watches a thread its Model, when the record
    /// has another. Asked before the Model is saved.
    pub(super) fn model_changes(&self, thread_id: &str, model: &str) -> Option<Broadcast> {
        match self.recorded().meta(thread_id) {
            Ok(Some(meta)) if meta.model.as_deref() != Some(model) => Some(thread_updated(
                thread_id,
                ThreadChange {
                    model: Some(model.to_string()),
                    ..ThreadChange::default()
                },
            )),
            _ => None,
        }
    }

    /// Saves the Model a thread's session is at. Gives the change for who
    /// watches the thread, when the record had another, and whether the
    /// store took it.
    pub(super) fn save_model(&mut self, thread_id: &str, model: &str) -> (Option<Broadcast>, Result<(), String>) {
        let changes = self.model_changes(thread_id, model);
        (changes, self.store.set_thread_model(thread_id, model, unix_now()))
    }

    /// Saves a thread's effort where the record has another, and tells who
    /// watches the thread.
    pub(super) fn save_effort(&mut self, thread_id: &str, effort: Option<&str>, log: &mut Log) -> Vec<Broadcast> {
        match self.recorded().meta(thread_id) {
            Ok(Some(meta)) if meta.effort.as_deref() != effort => {}
            _ => return Vec::new(),
        }
        if let Err(err) = self.store.set_thread_effort(thread_id, effort, unix_now()) {
            self.record().could_not_save(thread_id, &err, log);
            return Vec::new();
        }
        vec![thread_updated(
            thread_id,
            ThreadChange {
                effort: Some(effort.map(str::to_string)),
                ..ThreadChange::default()
            },
        )]
    }

    /// Keeps the effort levels a thread's session offers for its Model, and
    /// returns the session's effort selector.
    pub(super) fn note_session_efforts(&mut self, thread_id: &str, log: &mut Log) -> Option<Option<EffortSelector>> {
        let harness = self.thread_harness(thread_id)?;
        let instance_id = self.slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))?;
        let session_id = harness.session_for_thread(thread_id)?;
        let selector = harness.session_effort(session_id).cloned();
        let model = harness.session_current_model(session_id).map(str::to_string);
        if let Some(model) = model
            && !self.slot_is_stale(&HarnessKey::Thread(thread_id.into()))
            && !self.recorded().holds_old_session(thread_id)
        {
            let dir = self.thread_models_dir(thread_id, &instance_id);
            self.note_efforts(
                &instance_id,
                &dir,
                &model,
                selector.as_ref().map_or_default(|s| s.options.clone()),
                log,
            );
        }
        Some(selector)
    }

    /// The Model a message goes to: the one it asks for, or its thread's,
    /// or the default the instance's harness has in the thread's working
    /// directory `cwd`.
    pub(super) fn model_for_message(
        &self,
        instance_id: &str,
        cwd: &str,
        asked: Option<&str>,
        of_thread: Option<String>,
    ) -> Option<String> {
        asked.map(str::to_string).or(of_thread).or_else(|| {
            self.model_catalog(instance_id, &self.models_dir(instance_id, Some(cwd)))
                .and_then(|c| c.default_model.clone())
        })
    }

    /// A Model a message takes without asking for it, or, when the Models
    /// read for `cwd` do not offer it, the default there.
    pub(super) fn inherited_model(&self, instance_id: &str, cwd: &str, model: Option<String>) -> Option<String> {
        let model = model?;
        let Some(catalog) = self.model_catalog(instance_id, &self.models_dir(instance_id, Some(cwd))) else {
            return Some(model);
        };
        let added = self
            .instance_config(instance_id)
            .is_some_and(|inst| inst.models.added.iter().any(|m| m.id == model));
        if !catalog.supported || catalog.models.is_empty() || added || catalog.models.iter().any(|m| m.id == model) {
            return Some(model);
        }
        catalog.default_model.clone()
    }

    pub(super) fn no_model_message(&self, instance_id: Option<&str>) -> String {
        let hint = crowbar_protocol::lever::model_setup_hint(instance_id.and_then(|id| self.instance_config(id)));
        format!("No Model is available. {hint}")
    }

    pub(super) fn no_model(&self, instance_id: &str) -> RequestOutcome {
        error_outcome(ErrorCode::NoModel, &self.no_model_message(Some(instance_id)))
    }

    /// Whether an instance's harness, for a thread in `cwd`, offers a choice
    /// of Model and has none to choose, the ones the person added counted.
    pub(super) fn offers_no_model(&self, instance_id: &str, cwd: &str) -> bool {
        self.model_catalog(instance_id, &self.models_dir(instance_id, Some(cwd)))
            .is_some_and(|c| {
                c.supported
                    && c.models.is_empty()
                    && self
                        .instance_config(instance_id)
                        .is_none_or(|i| i.models.added.is_empty())
            })
    }

    /// Keeps what the harness says of a thread's session: the effort levels
    /// of its Model, and the effort it is at.
    pub(super) fn mirror_effort(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        let Some(selector) = self.note_session_efforts(thread_id, log) else {
            return Vec::new();
        };
        let wanted = self.recorded().effort_asked(thread_id);
        let effort = match (&selector, wanted) {
            (Some(selector), Some(wanted)) if selector.offers(&wanted) => Some(wanted),
            (Some(selector), _) if !selector.current.is_empty() => Some(selector.current.clone()),
            _ => None,
        };
        self.save_effort(thread_id, effort.as_deref(), log)
    }

    pub(super) fn handle_set_free_models(
        &mut self,
        requested_instance: Option<&str>,
        enabled: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        let target_id = match requested_instance {
            Some(id) => match self.instance_config(id) {
                Some(inst) if factory::describe(inst.kind).supports_free_hosted_models => id.to_string(),
                Some(inst) => {
                    return error_outcome(
                        ErrorCode::Unsupported,
                        &format!("Harness '{}' does not have OpenCode free hosted Models.", inst.name),
                    );
                }
                None => return error_outcome(ErrorCode::NoInstance, &format!("There is no harness instance '{id}'.")),
            },
            None => {
                let Some(id) = self.default_opencode_instance_id() else {
                    // Fall back to the SQLite flag when no OpenCode instance exists for legacy single-stub tests.
                    if let Err(err) = self.store.set_free_hosted_models(enabled) {
                        store_failed(log, &err);
                        return error_outcome(ErrorCode::StorageError, &err);
                    }
                    let models_chosen = self.models_chosen();
                    return RequestOutcome {
                        reply: Some(
                            WireReply::FreeModels {
                                instance: None,
                                enabled,
                                models_chosen: Some(models_chosen),
                            }
                            .into(),
                        ),
                        subscribe: None,
                        broadcasts: Vec::new(),
                    };
                };
                id
            }
        };

        let prev = self.instances.settings().clone();
        let was_enabled = prev.instance(&target_id).is_some_and(|i| i.free_hosted_models);
        if target_id == crate::settings::OPENCODE_INSTANCE_ID
            && let Err(err) = self.store.set_free_hosted_models(enabled)
        {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        let mut broadcasts = Vec::new();
        if enabled != was_enabled {
            let mut next = prev.clone();
            if let Some(inst) = next.instance_mut(&target_id) {
                inst.free_hosted_models = enabled;
            }
            if let Err(err) = self.instances.save_settings(next) {
                return error_outcome(ErrorCode::StorageError, &err);
            }
            let verified = self
                .catalog
                .instance(&target_id)
                .is_some_and(|slot| slot.fingerprint.is_some());
            self.forget_catalogs(&target_id, log);
            if verified || !self.instances.checking() {
                let version = self.instances.probe_of(&target_id).and_then(|p| p.version.as_deref());
                if let Some(config) = self.instances.settings().instance(&target_id)
                    && let Err(err) = self.catalog.verify(&self.store, config, version)
                {
                    store_failed(log, &err);
                }
            }
            self.mark_instance_slots_free_models_stale(&target_id, log);
            let models_chosen = self.models_chosen();
            broadcasts.push(Broadcast {
                thread_id: ACTIVITY.to_string(),
                message: WireEvent::FreeModels {
                    instance: Some(target_id.clone()),
                    enabled,
                    models_chosen: Some(models_chosen),
                }
                .into(),
            });
            broadcasts.push(self.instances_broadcast());
        }
        let models_chosen = self.models_chosen();
        RequestOutcome {
            reply: Some(
                WireReply::FreeModels {
                    instance: Some(target_id),
                    enabled,
                    models_chosen: Some(models_chosen),
                }
                .into(),
            ),
            subscribe: None,
            broadcasts,
        }
    }

    /// Reconciles `base_mode` against `target_id`'s offered modes, tightening
    /// unsupported modes to `ask-first` and never loosening.
    pub(super) fn reconcile_mode_for_target(
        &self,
        base_mode: &str,
        target_id: &str,
        catalog_modes: Option<&[String]>,
    ) -> (String, bool) {
        if self.configured_access(target_id) {
            if AccessMode::parse(base_mode).is_some() {
                return (base_mode.to_owned(), false);
            }
            return (CHOOSE_ACCESS.into(), true);
        }
        if AccessMode::parse(base_mode).is_some() || matches!(base_mode, CONFIGURED_ACCESS | CHOOSE_ACCESS) {
            return (CHOOSE_ACCESS.into(), true);
        }
        if base_mode == crate::harness::STARTING_MODE {
            return (crate::harness::STARTING_MODE.to_string(), false);
        }
        let supported = match catalog_modes {
            Some(modes) => modes.iter().any(|m| m == base_mode),
            None => self.instance_known_modes(target_id).contains(&base_mode),
        };
        if supported {
            (base_mode.to_string(), false)
        } else {
            (crate::harness::STARTING_MODE.to_string(), true)
        }
    }

    /// Reconciles `candidate_effort` against cached efforts for `(target_id, model)`,
    /// keeping it when supported, clearing when known-unsupported, or holding
    /// tentatively while triggering a background probe when uncached.
    pub(super) fn reconcile_effort_for_target(
        &mut self,
        thread_id: &str,
        target_id: &str,
        model: Option<&str>,
        candidate_effort: Option<&str>,
        log: &mut Log,
    ) -> Option<String> {
        let Some(effort) = candidate_effort else {
            self.catalog.clear_tentative_effort(thread_id);
            return None;
        };
        let dir = self.thread_models_dir(thread_id, target_id);
        let resolved_model = model.map(str::to_string).or_else(|| {
            self.model_catalog(target_id, &dir)
                .and_then(|c| c.default_model.clone())
        });
        let Some(model_id) = resolved_model else {
            self.catalog.clear_tentative_effort(thread_id);
            return Some(effort.to_string());
        };
        if let Some(supported) = self
            .effort_levels(target_id, &dir, &model_id)
            .map(|levels| levels.iter().any(|l| l.id == effort))
        {
            self.catalog.clear_tentative_effort(thread_id);
            return supported.then(|| effort.to_string());
        }
        let target = EffortTarget::new(dir, model_id);
        self.catalog.set_tentative_effort(thread_id, target_id, &target, effort);
        self.trigger_background_effort_probe(target_id, &target, log);
        Some(effort.to_string())
    }

    fn trigger_background_effort_probe(&mut self, instance_id: &str, target: &EffortTarget, log: &mut Log) {
        if self.any_free_models_stale_for(instance_id) {
            return;
        }
        let already = self.catalog.instance(instance_id).is_some_and(|c| {
            c.background_effort_probes.contains(target) || c.pending_efforts.iter().any(|(_, m)| m == target)
        });
        let probe_key = HarnessKey::Probe(instance_id.to_string());
        if self.ensure_harness(probe_key.clone(), instance_id, log).is_err() {
            return;
        }
        self.clear_idle_since(&probe_key);
        self.catalog
            .instance_mut(instance_id)
            .background_effort_probes
            .insert(target.clone());
        if !already
            && let Some(harness) = self.probe_harness_mut(instance_id)
            && harness.is_initialized()
        {
            harness.probe_efforts(&target.cwd, &target.model);
        }
    }

    /// Reconciles threads holding a tentative effort for `(instance_id, model)`
    /// once its background effort probe completes.
    pub(super) fn reconcile_tentative_efforts(
        &mut self,
        instance_id: &str,
        target: &EffortTarget,
        levels: &[EffortOption],
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let EffortTarget { cwd: dir, model } = target;
        let mut broadcasts = Vec::new();
        for (tid, tentative) in self.catalog.take_matching_tentative_efforts(instance_id, target) {
            let Ok(Some(meta)) = self.recorded().meta(&tid) else {
                continue;
            };
            if meta.working_turn.is_some() || self.thread_busy(&tid) {
                continue;
            }
            if self.resolve_thread_instance(&meta).as_deref() != Some(instance_id)
                || self.models_dir(instance_id, Some(&meta.cwd)) != *dir
                || meta.model.as_deref() != Some(model)
                || meta.effort.as_deref() != Some(tentative.as_str())
            {
                continue;
            }
            if !levels.iter().any(|l| l.id == tentative) {
                self.catalog.forget_pending_effort(&tid);
                broadcasts.extend(self.save_effort(&tid, None, log));
                if self.last_pick().instance.as_deref() == Some(instance_id)
                    && self.last_pick().model.as_deref() == Some(model)
                    && self.last_pick().effort.as_deref() == Some(tentative.as_str())
                {
                    self.update_last_pick(Some(instance_id), Some(model), Some(None), log);
                }
            }
        }
        broadcasts
    }

    pub(super) fn handle_set_model(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        requested_instance: Option<&str>,
        model: &str,
        log: &mut Log,
    ) -> RequestOutcome {
        self.record().save_endings();
        let meta = match self.recorded().meta(thread_id) {
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let current_target_id = self.resolve_thread_instance(&meta);
        let Some(target_id) = requested_instance
            .map(str::to_string)
            .or_else(|| current_target_id.clone())
        else {
            return error_outcome(ErrorCode::NoHarness, "No harness is available.");
        };
        let session_inst = meta.session_instance.as_deref();
        let was_pending = meta.has_pending_move();
        let is_cross_instance = was_pending
            || session_inst.is_some_and(|s| s != target_id)
            || current_target_id.as_deref() != Some(target_id.as_str());
        if meta.working_turn.is_some()
            || self.thread_busy(thread_id)
            || (is_cross_instance && self.recorded().session_at_work(thread_id))
        {
            return error_outcome(ErrorCode::Working, "This thread is already working on a turn.");
        }
        let for_existing = requested_instance.is_none();
        let recorded_name = for_existing.then_some(meta.harness_name.as_deref()).flatten();
        let inst = match self.resolve_runnable_instance(&target_id, for_existing, recorded_name) {
            Ok(inst) => inst,
            Err(outcome) => return outcome,
        };
        if self.any_free_models_stale_for(&target_id) {
            return error_outcome(
                ErrorCode::Working,
                "Lever is restarting the harness after its settings changed; try again when active turns finish.",
            );
        }
        let dir = self.models_dir(&target_id, Some(&meta.cwd));

        if !is_cross_instance
            && !self.recorded().holds_old_session(thread_id)
            && self
                .slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))
                .as_deref()
                == Some(target_id.as_str())
            && self
                .thread_harness(thread_id)
                .is_some_and(crate::harness::Harness::is_initialized)
            && let Some(session_id) = self
                .thread_harness(thread_id)
                .and_then(|h| h.session_for_thread(thread_id))
                .map(str::to_string)
        {
            if let Err(outcome) = self.check_cached_model(&target_id, &meta.cwd, model) {
                return outcome;
            }
            let key = HarnessKey::Thread(thread_id.to_string());
            self.clear_idle_since(&key);
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.set_session_model(thread_id, None, &session_id, model);
            }
            self.catalog.pending_set_models.push(PendingSetModel {
                peer_id: Some(peer_id),
                instance_id: target_id,
                thread_id: thread_id.to_string(),
                model: model.to_string(),
                dir,
                in_flight_on_session: true,
                requested_instance: requested_instance.is_some(),
                revert_to: None,
                reverting: false,
            });
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }

        if let Some(catalog) = self.model_catalog(&target_id, &dir).cloned()
            && !(catalog.supported && catalog.models.is_empty() && inst.models.added.is_empty())
        {
            return self.finish_set_model_with_catalog(
                &target_id,
                thread_id,
                model,
                &catalog,
                requested_instance.is_some(),
                log,
            );
        }

        let probe_key = HarnessKey::Probe(target_id.clone());
        if let Err(err) = self.ensure_harness(probe_key.clone(), &target_id, log) {
            return error_outcome(ErrorCode::HarnessError, &err);
        }
        self.clear_idle_since(&probe_key);
        self.catalog.pending_set_models.push(PendingSetModel {
            peer_id: Some(peer_id),
            instance_id: target_id.clone(),
            thread_id: thread_id.to_string(),
            model: model.to_string(),
            dir: dir.clone(),
            in_flight_on_session: false,
            requested_instance: requested_instance.is_some(),
            revert_to: None,
            reverting: false,
        });
        if let Some(harness) = self.probe_harness_mut(&target_id)
            && harness.is_initialized()
        {
            harness.probe_models(&dir);
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }
}

pub(super) struct TargetTransition<'a> {
    pub(super) thread_id: &'a str,
    pub(super) meta: &'a ThreadMeta,
    pub(super) instance_id: &'a str,
    pub(super) target_name: &'a str,
    pub(super) model: Option<&'a str>,
    pub(super) requested_mode: Option<&'a str>,
    pub(super) requested_effort: Option<&'a str>,
    pub(super) known_modes: Option<&'a [String]>,
}

pub(super) struct TargetTransitionOutcome {
    pub(super) meta: ThreadMeta,
    pub(super) mode_changed: bool,
    pub(super) effective_mode: String,
    pub(super) effective_effort: Option<String>,
    pub(super) broadcast: Broadcast,
}

impl Service {
    /// Whether a thread in `cwd` on `instance_id` can take `model`, as far
    /// as Lever has read the Models offered there.
    pub(super) fn check_cached_model(&self, instance_id: &str, cwd: &str, model: &str) -> Result<(), RequestOutcome> {
        let Some(catalog) = self.model_catalog(instance_id, &self.models_dir(instance_id, Some(cwd))) else {
            return Ok(());
        };
        self.check_model_offer(instance_id, catalog, model)
    }

    pub(super) fn apply_target_instance_transition(
        &mut self,
        req: TargetTransition<'_>,
        log: &mut Log,
    ) -> Result<Option<TargetTransitionOutcome>, RequestOutcome> {
        let TargetTransition {
            thread_id,
            meta,
            instance_id,
            target_name,
            model,
            requested_mode,
            requested_effort,
            known_modes,
        } = req;
        let current_target_id = self.resolve_thread_instance(meta);
        let session_inst = meta.session_instance.as_deref();
        let was_pending = meta.has_pending_move();
        let changed_access_family = current_target_id
            .as_deref()
            .is_some_and(|id| id != instance_id && (self.configured_access(id) || self.configured_access(instance_id)));

        if was_pending && session_inst == Some(instance_id) {
            let cand_effort = requested_effort.or_else(|| meta.pending_move.as_ref().and_then(|p| p.effort.as_deref()));
            let reconciled_effort = self.reconcile_effort_for_target(thread_id, instance_id, model, cand_effort, log);
            let restored_mode = match self.record().cancel_pending_move(
                thread_id,
                target_name,
                model,
                requested_mode,
                reconciled_effort.as_deref(),
            ) {
                Ok(mode) => mode,
                Err(err) => {
                    store_failed(log, &err);
                    return Err(error_outcome(ErrorCode::StorageError, &err));
                }
            };
            if reconciled_effort.is_some() {
                self.catalog.pending_effort_threads.insert(thread_id.to_string());
            } else {
                self.catalog.forget_pending_effort(thread_id);
            }
            let mode_changed = restored_mode != meta.mode;
            let effort_changed = reconciled_effort != meta.effort;
            self.rearm_thread_for_runnable_instance(thread_id);
            let updated_meta = self
                .recorded()
                .meta(thread_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| meta.clone());
            let broadcast = thread_updated(
                thread_id,
                ThreadChange {
                    instance: Some(instance_id.to_string()),
                    harness_name: Some(target_name.to_string()),
                    model: model.map(str::to_string),
                    mode: mode_changed.then(|| restored_mode.clone()),
                    effort: effort_changed.then(|| reconciled_effort.clone()),
                    pending_move: Some(None),
                    ..ThreadChange::default()
                },
            );
            return Ok(Some(TargetTransitionOutcome {
                meta: updated_meta,
                mode_changed,
                effective_mode: restored_mode,
                effective_effort: reconciled_effort,
                broadcast,
            }));
        }

        let known_modes = known_modes.or_else(|| {
            let dir = self.models_dir(instance_id, Some(&meta.cwd));
            self.model_catalog(instance_id, &dir).map(|c| c.modes.as_slice())
        });
        if let Some(from_id) = session_inst
            && from_id != instance_id
        {
            let base_mode = meta
                .pending_move
                .as_ref()
                .filter(|p| p.mode_tightened)
                .and_then(|p| p.mode.as_deref())
                .unwrap_or(&meta.mode);
            let (new_mode, mode_tightened) = match requested_mode {
                Some(m) => (m.to_string(), false),
                None if changed_access_family => (CHOOSE_ACCESS.into(), true),
                None => self.reconcile_mode_for_target(base_mode, instance_id, known_modes),
            };
            let base_effort = if let Some(eff) = requested_effort {
                Some(eff)
            } else if current_target_id.as_deref() == Some(instance_id) {
                meta.effort.as_deref()
            } else {
                meta.effort
                    .as_deref()
                    .or_else(|| meta.pending_move.as_ref().and_then(|p| p.effort.as_deref()))
            };
            let reconciled_effort = self.reconcile_effort_for_target(thread_id, instance_id, model, base_effort, log);
            let from_cfg = self.instance_config(from_id).cloned();
            let from_name = self
                .resolve_thread_harness_name(Some(from_id), meta.harness_name.as_deref())
                .unwrap_or_else(|| from_id.to_string());
            let update = PendingMoveUpdate {
                target_instance: instance_id,
                target_harness_name: target_name,
                target_model: model,
                target_mode: &new_mode,
                target_effort: reconciled_effort.as_deref(),
                mode_tightened,
                task_handoff: self.recorded().needs_task_handoff(thread_id).map_err(|err| {
                    store_failed(log, &err);
                    error_outcome(ErrorCode::StorageError, &err)
                })?,
                pre_move_harness_name: Some(from_name.as_str()),
                pre_move_kind: from_cfg.as_ref().map(|c| c.kind),
                pre_move_accent: from_cfg.as_ref().map(|c| c.accent.as_str()).filter(|s| !s.is_empty()),
                pre_move_model: meta.model.as_deref(),
                pre_move_mode: Some(meta.mode.as_str()),
                pre_move_effort: meta.effort.as_deref(),
            };
            if let Err(err) = self.record().set_pending_move_target(thread_id, &update) {
                store_failed(log, &err);
                return Err(error_outcome(ErrorCode::StorageError, &err));
            }
            if reconciled_effort.is_some() {
                self.catalog.pending_effort_threads.insert(thread_id.to_string());
            } else {
                self.catalog.forget_pending_effort(thread_id);
            }
            let updated_meta = self
                .recorded()
                .meta(thread_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| meta.clone());
            let pending_wire = updated_meta.pending_move.as_ref().map(|snap| {
                self.pending_move_wire(
                    snap,
                    instance_id,
                    Some(target_name),
                    updated_meta.model.as_deref(),
                    &updated_meta.mode,
                )
            });
            let mode_changed = new_mode != meta.mode;
            let effort_changed = reconciled_effort != meta.effort;
            self.rearm_thread_for_runnable_instance(thread_id);
            let broadcast = thread_updated(
                thread_id,
                ThreadChange {
                    instance: Some(instance_id.to_string()),
                    harness_name: Some(target_name.to_string()),
                    model: updated_meta.model.clone(),
                    mode: mode_changed.then(|| new_mode.clone()),
                    effort: effort_changed.then(|| reconciled_effort.clone()),
                    pending_move: Some(pending_wire),
                    ..ThreadChange::default()
                },
            );
            return Ok(Some(TargetTransitionOutcome {
                meta: updated_meta,
                mode_changed,
                effective_mode: new_mode,
                effective_effort: reconciled_effort,
                broadcast,
            }));
        }

        if session_inst.is_none() && current_target_id.as_deref() != Some(instance_id) {
            let (new_mode, _) = match requested_mode {
                Some(m) => (m.to_string(), false),
                None if changed_access_family => (CHOOSE_ACCESS.into(), true),
                None => self.reconcile_mode_for_target(&meta.mode, instance_id, known_modes),
            };
            let reconciled_effort = self.reconcile_effort_for_target(
                thread_id,
                instance_id,
                model,
                requested_effort.or(meta.effort.as_deref()),
                log,
            );
            let target = SameSessionTarget {
                harness_instance: Some(instance_id),
                harness_name: Some(target_name),
                model,
                mode: Some(&new_mode),
                effort: reconciled_effort.as_deref(),
            };
            if let Err(err) = self.record().set_thread_target_same_session(thread_id, &target) {
                store_failed(log, &err);
                return Err(error_outcome(ErrorCode::StorageError, &err));
            }
            if reconciled_effort.is_some() {
                self.catalog.pending_effort_threads.insert(thread_id.to_string());
            } else {
                self.catalog.forget_pending_effort(thread_id);
            }
            let updated_meta = self
                .recorded()
                .meta(thread_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| meta.clone());
            let mode_changed = new_mode != meta.mode;
            let effort_changed = reconciled_effort != meta.effort;
            self.rearm_thread_for_runnable_instance(thread_id);
            let broadcast = thread_updated(
                thread_id,
                ThreadChange {
                    instance: Some(instance_id.to_string()),
                    harness_name: Some(target_name.to_string()),
                    model: updated_meta.model.clone(),
                    mode: mode_changed.then(|| new_mode.clone()),
                    effort: effort_changed.then(|| reconciled_effort.clone()),
                    ..ThreadChange::default()
                },
            );
            return Ok(Some(TargetTransitionOutcome {
                meta: updated_meta,
                mode_changed,
                effective_mode: new_mode,
                effective_effort: reconciled_effort,
                broadcast,
            }));
        }

        Ok(None)
    }

    pub(super) fn finish_set_model_with_catalog(
        &mut self,
        instance_id: &str,
        thread_id: &str,
        model: &str,
        catalog: &ModelCatalog,
        requested_instance: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        if let Err(outcome) = self.check_model_offer(instance_id, catalog, model) {
            return outcome;
        }
        let inst_cfg = self.instance_config(instance_id).cloned();
        let meta = match self.recorded().meta(thread_id) {
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let current_target_id = self.resolve_thread_instance(&meta);
        let session_inst = meta.session_instance.as_deref();
        let was_pending = meta.has_pending_move();
        let is_cross_instance = was_pending
            || session_inst.is_some_and(|s| s != instance_id)
            || current_target_id.as_deref() != Some(instance_id);
        if meta.working_turn.is_some()
            || self.thread_busy(thread_id)
            || (is_cross_instance && self.recorded().session_at_work(thread_id))
        {
            return error_outcome(ErrorCode::Working, "This thread is already working on a turn.");
        }

        let target_name = inst_cfg
            .as_ref()
            .map_or_else(|| instance_id.to_string(), |c| c.name.clone());

        match self.apply_target_instance_transition(
            TargetTransition {
                thread_id,
                meta: &meta,
                instance_id,
                target_name: &target_name,
                model: Some(model),
                requested_mode: None,
                requested_effort: None,
                known_modes: Some(&catalog.modes),
            },
            log,
        ) {
            Ok(Some(outcome)) => {
                self.update_last_pick(
                    Some(instance_id),
                    Some(model),
                    Some(outcome.effective_effort.as_deref()),
                    log,
                );
                return RequestOutcome {
                    reply: Some(
                        WireReply::ModelSet {
                            thread: thread_id.to_string(),
                            model: model.to_string(),
                            instance: Some(instance_id.to_string()),
                            harness_name: Some(target_name),
                            mode: outcome.mode_changed.then_some(outcome.effective_mode),
                        }
                        .into(),
                    ),
                    subscribe: None,
                    broadcasts: vec![outcome.broadcast],
                };
            }
            Ok(None) => {}
            Err(outcome) => return outcome,
        }

        let (changes, saved) = self.save_model(thread_id, model);
        let mut broadcasts: Vec<Broadcast> = changes.into_iter().collect();
        if let Err(err) = saved {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        self.flush_pending_session_reset(thread_id);
        if !broadcasts.is_empty() {
            self.catalog.forget_pending_effort(thread_id);
            self.catalog.clear_tentative_effort(thread_id);
            broadcasts.extend(self.save_effort(thread_id, None, log));
        }
        self.update_last_pick(Some(instance_id), Some(model), Some(None), log);
        self.rearm_thread_for_runnable_instance(thread_id);
        RequestOutcome {
            reply: Some(
                WireReply::ModelSet {
                    thread: thread_id.to_string(),
                    model: model.to_string(),
                    instance: requested_instance.then(|| instance_id.to_string()),
                    harness_name: requested_instance.then_some(target_name),
                    mode: None,
                }
                .into(),
            ),
            subscribe: None,
            broadcasts,
        }
    }

    /// Whether `mode` is one Lever offers for `instance_id`.
    pub(super) fn check_mode(
        &self,
        instance_id: Option<&str>,
        cwd: Option<&str>,
        mode: &str,
    ) -> Result<(), RequestOutcome> {
        if !harness::is_mode(mode) {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                &format!("There is no mode {mode}."),
            ));
        }
        if instance_id.is_some_and(|id| self.configured_access(id)) != AccessMode::parse(mode).is_some()
            || instance_id
                .and_then(|id| self.instance_config(id))
                .is_some_and(|i| !i.kind.permits_mode(mode))
        {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                "Choose a mode offered by this harness.",
            ));
        }
        if let Some(catalog) = instance_id.and_then(|id| self.model_catalog(id, &self.models_dir(id, cwd)))
            && !catalog.modes.is_empty()
            && !catalog.modes.iter().any(|m| m == mode)
        {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                &format!(
                    "The harness does not offer the mode {mode}.{}",
                    selection::hint(catalog.modes.iter().map(String::as_str))
                ),
            ));
        }
        Ok(())
    }

    /// Whether a change of Model the person asked for is on its way to the
    /// thread's session.
    pub(super) fn set_model_pending(&self, thread_id: &str) -> bool {
        self.catalog.has_pending_set_model(thread_id)
    }

    /// Forgets the commands a thread's harness offered.
    pub(super) fn forget_thread_commands(&mut self, thread_id: &str) {
        self.catalog.thread_commands.remove(thread_id);
    }

    /// Whether an instance's Models are to be read again once its probe
    /// harness is idle, after a sign-in.
    pub(super) fn models_refresh_pending(&self, instance_id: &str) -> bool {
        self.catalog
            .instance(instance_id)
            .is_some_and(|c| !c.models_refresh_pending.is_empty())
    }

    /// Stops an instance's idle probe harness and reads what the instance
    /// offers again, after a sign-in.
    pub(super) fn refresh_models_after_sign_in(&mut self, key: &HarnessKey, instance_id: &str, log: &mut Log) {
        let dirs = std::mem::take(&mut self.catalog.instance_mut(instance_id).models_refresh_pending);
        self.stop_harness_slot(key, "to refresh Models after sign-in", log);
        if dirs.contains(&None) {
            self.forget_offers(instance_id, None, log);
        } else {
            for dir in dirs.iter().flatten() {
                self.forget_offers(instance_id, Some(dir), log);
            }
        }
        let wanted: BTreeSet<_> = dirs.into_iter().map(|dir| dir.unwrap_or_else(default_cwd)).collect();
        for dir in wanted {
            self.read_what_the_harness_offers(instance_id, dir, log);
        }
    }

    /// Ends the harness of each thread that did not answer a change of mode
    /// within the time a harness has to.
    pub(super) fn kill_harnesses_overdue_to_change_mode(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        // Kill harnesses failing to answer a mode change within stop_timeout since the thread stays held and mode is unknown.
        let overdue_mode_threads = self.catalog.overdue_mode_threads(self.stop_timeout);
        for tid in overdue_mode_threads {
            if self.thread_harness(&tid).is_some() {
                let key = HarnessKey::Thread(tid);
                effects.extend(self.kill_harness_slot(&key, "it did not answer a change of mode", log));
            }
        }
        effects
    }

    pub(super) fn handle_set_mode(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        mode: &str,
        log: &mut Log,
    ) -> RequestOutcome {
        self.record().save_endings();
        let meta = match self.recorded().meta(thread_id) {
            Ok(Some(meta)) => {
                if meta.working_turn.is_some() || self.thread_busy(thread_id) {
                    return error_outcome(ErrorCode::Working, "This thread is already working on a turn.");
                }
                meta
            }
            Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let instance_id = self.resolve_thread_instance(&meta);
        if let Err(outcome) = self.check_mode(instance_id.as_deref(), Some(&meta.cwd), mode) {
            return outcome;
        }
        if meta.has_pending_move() {
            if let Err(err) = self.store.set_thread_mode(thread_id, mode, unix_now()) {
                store_failed(log, &err);
                return error_outcome(ErrorCode::StorageError, &err);
            }
            if let Err(err) = self.store.clear_pending_mode_tightened(thread_id) {
                store_failed(log, &err);
            }
            let pending_wire = self.recorded().meta(thread_id).ok().flatten().and_then(|m| {
                let target_id = self.resolve_thread_instance(&m)?;
                m.pending_move.as_ref().map(|snap| {
                    self.pending_move_wire(snap, &target_id, m.harness_name.as_deref(), m.model.as_deref(), mode)
                })
            });
            return RequestOutcome {
                reply: Some(
                    WireReply::ModeSet {
                        thread: thread_id.to_string(),
                        mode: mode.to_string(),
                    }
                    .into(),
                ),
                subscribe: None,
                broadcasts: vec![thread_updated(
                    thread_id,
                    ThreadChange {
                        mode: Some(mode.to_string()),
                        pending_move: pending_wire.map(Some),
                        ..ThreadChange::default()
                    },
                )],
            };
        }
        let previous = meta.mode;
        self.flush_pending_session_reset(thread_id);
        if let Some(harness) = self.thread_harness_mut(thread_id)
            && harness.capabilities().supports_modes
            && let Some(session_id) = harness.session_for_thread(thread_id).map(str::to_string)
            && harness.session_current_mode(&session_id) != Some(mode)
        {
            harness.set_session_mode(thread_id, None, &session_id, mode);
            self.catalog.mode_asked(thread_id);
            self.catalog.pending_set_modes.push(PendingSetMode {
                peer_id: Some(peer_id),
                thread_id: thread_id.to_string(),
                mode: mode.to_string(),
                previous,
                reverting: false,
            });
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        self.save_mode(thread_id, mode, log)
    }

    pub(super) fn finish_set_mode(&mut self, thread_id: &str, failed: Option<&str>, log: &mut Log) -> Effects {
        let Some(pos) = self
            .catalog
            .pending_set_modes
            .iter()
            .position(|p| p.thread_id == thread_id)
        else {
            return Effects::default();
        };
        let item = self.catalog.pending_set_modes.remove(pos);
        if item.reverting {
            return match failed {
                Some(_) => self.kill_harness_slot(
                    &HarnessKey::Thread(thread_id.to_string()),
                    "it did not take back a mode Lever could not save",
                    log,
                ),
                None => Effects::default(),
            };
        }
        let outcome = match failed {
            Some(message) => error_outcome(ErrorCode::HarnessError, message),
            None => self.save_mode(thread_id, &item.mode, log),
        };
        let unsaved = outcome
            .reply
            .as_ref()
            .is_some_and(|reply| reply.refusal_code() == Some(&ErrorCode::StorageError));
        if unsaved
            && let Some(harness) = self.thread_harness_mut(thread_id)
            && let Some(session_id) = harness.session_for_thread(thread_id).map(str::to_string)
        {
            harness.set_session_mode(thread_id, None, &session_id, &item.previous);
            self.catalog.mode_asked(thread_id);
            self.catalog.pending_set_modes.push(PendingSetMode {
                peer_id: None,
                thread_id: thread_id.to_string(),
                mode: item.previous.clone(),
                previous: item.previous.clone(),
                reverting: true,
            });
        }
        Effects {
            broadcasts: outcome.broadcasts,
            replies: item
                .peer_id
                .zip(outcome.reply)
                .map(|(peer_id, message)| PeerReply {
                    peer_id,
                    message,
                    subscribe: None,
                })
                .into_iter()
                .collect(),
        }
    }

    fn save_mode(&mut self, thread_id: &str, mode: &str, log: &mut Log) -> RequestOutcome {
        if let Err(err) = self.store.set_thread_mode(thread_id, mode, unix_now()) {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        RequestOutcome {
            reply: Some(
                WireReply::ModeSet {
                    thread: thread_id.to_string(),
                    mode: mode.to_string(),
                }
                .into(),
            ),
            subscribe: None,
            broadcasts: vec![thread_updated(
                thread_id,
                ThreadChange {
                    mode: Some(mode.to_string()),
                    ..ThreadChange::default()
                },
            )],
        }
    }

    pub(super) fn handle_set_default_mode(&mut self, mode: &str, log: &mut Log) -> RequestOutcome {
        if !starting_mode(mode) {
            return error_outcome(ErrorCode::InvalidMode, "Choose an available starting mode.");
        }
        let default_inst = self.default_instance_id();
        if let Err(outcome) = self.check_mode(default_inst.as_deref(), None, mode) {
            return outcome;
        }
        let mut next = self.instances.settings().clone();
        if AccessMode::parse(mode).is_some() {
            next.new_thread.instance = default_inst;
        }
        next.new_thread.mode = Some(mode.to_string());
        if let Err(err) = self.instances.save_settings(next) {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        if let Err(err) = self.store.set_default_mode(mode) {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        RequestOutcome {
            reply: Some(WireReply::DefaultMode { mode: mode.to_string() }.into()),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }
}
