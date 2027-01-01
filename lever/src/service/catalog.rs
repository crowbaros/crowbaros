//! Per-instance cached harness catalog state (Models, Modes, Efforts, Commands,
//! steering capability) and the peer requests that query or mutate them.

mod cache;
mod commands;
mod copies;
mod launch;
mod probes;
mod search;
mod selection;
mod starts;

pub(super) use copies::ModelReads;
pub(super) use launch::{LaunchChoice, LaunchSelection};
use probes::{Probe, Reader};
pub(super) use probes::{ProbeAnswer, UnreadOffer};
pub(super) use search::Search;
pub(super) use selection::CatalogChoice;
pub(super) use starts::{FirstChoices, StartRequest};

use super::instance_resolve::{customized_models, offers_free_hosted_models};
use super::wire::{
    ACTIVITY, Broadcast, Effects, PeerReply, RequestOutcome, ThreadChange, commands_wire, default_cwd, efforts_reply,
    error_outcome, error_reply, mode_set, models_event, models_reply, store_failed, thread_updated, unix_now,
};
use super::{HarnessKey, SendClient, Service};
use crate::factory;
use crate::harness::{
    self, EffortOption, EffortSelector, EffortTarget, HarnessCommand, ModelCatalog, ModelOption, SwitchInfo, SwitchTo,
    Switches, TypedSwitch,
};
use crate::log::Log;
use crate::project::{Folder, FolderFingerprint, StartFolders};
use crate::store::{PendingMoveUpdate, SameSessionTarget, ThreadMeta};
use crowbar_protocol::lever::{
    AccessMode, CHOOSE_ACCESS, CONFIGURED_ACCESS, ErrorCode, Event as WireEvent, HarnessInstanceConfig, InstanceState,
    ProjectStart, Reply as WireReply, starting_mode,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) const PERSON_SWITCHES: &str = "Only the person can change a thread's switches.";

pub(super) fn turned_off(switches: &Switches) -> Switches {
    switches.keys().map(|id| (id.clone(), false)).collect()
}

fn switches_changed(thread_id: &str, switches: Switches) -> Broadcast {
    thread_updated(
        thread_id,
        ThreadChange {
            switches: Some(switches),
            ..ThreadChange::default()
        },
    )
}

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
    /// True when the client explicitly passed `instance` in `SetModel`.
    pub(super) requested_instance: bool,
    /// The Model the session goes back to if the change lands after the turn
    /// that asked for it was stopped.
    pub(super) revert_to: Option<String>,
    /// The change takes the session back to its thread's Model after a
    /// stopped change of Model.
    pub(super) reverting: bool,
    /// When Lever began to hold the thread for the answer.
    asked: Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ModelChange {
    pub(super) peer_id: u64,
    pub(super) thread_id: String,
    pub(super) model: String,
    pub(super) requested_instance: bool,
    asked: Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ModelQuery {
    pub(super) peer_id: u64,
    pub(super) include_hidden: bool,
    pub(super) project_start: ProjectStart,
}

#[derive(Default)]
pub(super) struct ModelReaders {
    pub(super) folder: Option<FolderFingerprint>,
    pub(super) queries: Vec<ModelQuery>,
    pub(super) changes: Vec<ModelChange>,
}

type Efforts = HashMap<String, Vec<EffortOption>>;

#[derive(Clone, Copy)]
pub(super) struct CatalogDirectory<'a> {
    pub(super) cwd: Option<&'a str>,
    pub(super) folders: Option<&'a StartFolders>,
}

impl<'a> CatalogDirectory<'a> {
    pub(super) fn projects(self) -> Option<&'a [Folder]> {
        self.folders.map(StartFolders::projects)
    }

    pub(super) fn session(self) -> Option<&'a [Folder]> {
        self.folders.map(|folders| folders.session.as_slice())
    }

    pub(super) fn fingerprint(self) -> Option<FolderFingerprint> {
        self.folders.map(StartFolders::fingerprint)
    }
}

pub(super) enum CatalogSource<'a> {
    Probe(&'a str, Option<FolderFingerprint>),
    Session(&'a str),
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct DirectoryOffers {
    folder: Option<FolderFingerprint>,
    data: Offers,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum Offers {
    Models(ModelCatalog),
    Efforts(Efforts),
}

impl DirectoryOffers {
    fn is_for(&self, folder: Option<FolderFingerprint>) -> bool {
        match (self.folder, folder) {
            (Some(saved), Some(folder)) => saved == folder,
            (saved, folder) => saved.is_none() && folder.is_none(),
        }
    }

    fn models(&self) -> Option<&ModelCatalog> {
        match &self.data {
            Offers::Models(catalog) => Some(catalog),
            Offers::Efforts(_) => None,
        }
    }

    fn efforts(&self) -> &Efforts {
        match &self.data {
            Offers::Models(catalog) => &catalog.efforts,
            Offers::Efforts(efforts) => efforts,
        }
    }

    fn carry_model_choices<'a>(&self, cat: &'a mut ModelCatalog, added: impl Iterator<Item = &'a String>) {
        for model in cat.models.iter().map(|m| &m.id).chain(added) {
            if !cat.efforts.contains_key(model)
                && let Some(levels) = self.efforts().get(model)
            {
                cat.efforts.insert(model.clone(), levels.clone());
            }
            if !cat.switches.contains_key(model)
                && let Some(switches) = self.models().and_then(|models| models.switches.get(model))
            {
                cat.switches.insert(model.clone(), switches.clone());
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
        match &mut self.data {
            Offers::Models(catalog) => &mut catalog.efforts,
            Offers::Efforts(efforts) => efforts,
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
    probes: Vec<probes::PendingProbe>,
    reading_keys: Option<probes::ReadingKeys>,
    /// The harness last started for this instance says it can take a message
    /// into a turn under way.
    steering: bool,
    /// The commands this instance's probe session last reported.
    commands: Option<Vec<HarnessCommand>>,
    commands_ready_at: Option<Instant>,
}

impl InstanceCatalog {
    fn expire_model_lookups(&mut self, now: Instant, replies: &mut Vec<PeerReply>) {
        let overdue = |reader: &Reader| matches!(reader, Reader::SetModel(change) if now.duration_since(change.asked) >= search::TIMEOUT);
        self.probes.retain_mut(|probe| {
            if !probe.readers.iter().any(overdue) {
                return true;
            }
            probe.timed_out = probe.waiting_on_harness();
            probe.forget(|reader| {
                if !overdue(reader) {
                    return false;
                }
                replies.extend(reader.refusal(
                    &ErrorCode::HarnessError,
                    "The harness did not list its Models in time. The thread kept its Model.",
                ));
                true
            })
        });
    }
}

#[derive(Default)]
pub(super) struct CatalogState {
    by_instance: HashMap<String, InstanceCatalog>,
    command_waits: commands::CommandWaits,
    session_folders: HashMap<String, FolderFingerprint>,
    next_folder_check: u64,
    folder_errors: HashMap<u64, &'static str>,
    checking: Vec<copies::WaitingRequest>,
    /// Commands each thread's own session last reported.
    thread_commands: HashMap<String, Vec<HarnessCommand>>,
    pending_set_models: Vec<PendingSetModel>,
    pending_set_modes: Vec<PendingSetMode>,
    /// Threads whose effort or switches were saved while idle and have not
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

    pub(super) fn catalog(&self, instance_id: &str, dir: &str) -> Option<&ModelCatalog> {
        self.instance(instance_id)?.offers.get(dir)?.models()
    }

    pub(super) fn known_models(&self, instance_id: &str, cwd: &str) -> Vec<ModelOption> {
        self.catalog(instance_id, cwd)
            .or_else(|| self.catalog(instance_id, &default_cwd()))
            .map_or_default(|catalog| catalog.models.clone())
    }

    pub(super) fn home_models_event(&self, instance: &HarnessInstanceConfig) -> Option<Broadcast> {
        let current = self.catalog(&instance.id, &default_cwd())?;
        let models = customized_models(Some((instance.kind, &instance.models)), current, false);
        let free = offers_free_hosted_models(instance);
        let steering = self.steering(&instance.id);
        Some(Broadcast {
            thread_id: ACTIVITY.to_string(),
            message: models_event(Some(&instance.id), current, models, free, steering),
        })
    }

    pub(super) fn forget_version(&mut self, instance_id: &str) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.fingerprint = None;
            cat.suspended = None;
        }
    }

    fn clear_instance_offers(&mut self, instance_id: &str) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.offers.clear();
            cat.unverified.clear();
            cat.forget_lookups();
            cat.probed_defaults.clear();
            cat.refreshed.clear();
            cat.commands = None;
            cat.commands_ready_at = None;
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
                self.pending_set_models.iter().any(|p| p.thread_id == *tid)
                    || self.pending_set_modes.iter().any(|p| p.thread_id == *tid)
                    || self.has_mode_in_flight(tid)
            }
            HarnessKey::Probe(instance_id) => self
                .instance(instance_id)
                .is_some_and(|cat| cat.probes.iter().any(|p| !p.readers.is_empty())),
            HarnessKey::Title(_) | HarnessKey::ImageGen(_) => false,
        }
    }

    pub(super) fn clear_on_all_harnesses_stopped_for(&mut self, instance_id: &str) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.forget_lookups();
            cat.commands = None;
            cat.commands_ready_at = None;
            cat.models_refresh_pending.clear();
        }
    }

    pub(super) fn clear_thread_ephemeral_on_all_stopped(&mut self) {
        self.thread_commands.clear();
        self.pending_effort_threads.clear();
    }

    pub(super) fn on_peer_gone(&mut self, peer_id: u64) {
        self.checking.retain(|waiting| waiting.client.peer_id != peer_id);
        for pending in &mut self.pending_set_modes {
            if pending.peer_id == Some(peer_id) {
                pending.peer_id = None;
            }
        }
        for pending in &mut self.pending_set_models {
            if pending.peer_id == Some(peer_id) {
                pending.peer_id = None;
            }
        }
        self.forget_readers(peer_id, |r| r.peer() == Some(peer_id));
    }

    fn forget_readers(&mut self, peer: u64, remove: impl Fn(&Reader) -> bool) {
        self.folder_errors.remove(&peer);
        for cat in self.by_instance.values_mut() {
            cat.refreshed.remove(&peer);
            cat.probes.retain_mut(|p| p.forget(&remove));
            if !cat.probes.iter().any(|p| p.readers.iter().any(Reader::waits_for_keys)) {
                cat.reading_keys = None;
            }
        }
    }

    pub(super) fn fail_pending_probe(&mut self, instance_id: &str, message: &str, replies: &mut Vec<PeerReply>) {
        self.refuse_probe_waiters(instance_id, ErrorCode::HarnessError, message, replies);
    }

    pub(super) fn refuse_probe_waiters(
        &mut self,
        instance: &str,
        code: ErrorCode,
        message: &str,
        replies: &mut Vec<PeerReply>,
    ) {
        if let Some(cat) = self.by_instance.get_mut(instance) {
            cat.reading_keys = None;
            for pending in std::mem::take(&mut cat.probes) {
                replies.extend(pending.readers.iter().filter_map(|r| r.refusal(&code, message)));
            }
        }
    }

    pub(super) fn refuse_models_waiters_in(
        &mut self,
        instance: &str,
        dir: &str,
        code: ErrorCode,
        message: &str,
        replies: &mut Vec<PeerReply>,
    ) {
        let readers = self.instance_mut(instance).take_readers(&Probe::models(dir.into()));
        replies.extend(readers.iter().filter_map(|r| r.refusal(&code, message)));
    }

    pub(super) fn take_models_waiters(&mut self, instance: &str, dir: &str) -> ModelReaders {
        let cat = self.instance_mut(instance);
        let mut replace = false;
        let probe = Probe::models(dir.into());
        let mut waiters = ModelReaders {
            folder: cat.probe(&probe).and_then(probes::PendingProbe::folder),
            ..Default::default()
        };
        for reader in cat.take_readers(&probe) {
            match reader {
                Reader::Models { query, refresh } => {
                    waiters.queries.push(query);
                    replace |= refresh;
                }
                Reader::Lookup { peer, refresh: true } => {
                    cat.refreshed.insert(peer);
                    replace = true;
                }
                Reader::SetModel(change) => waiters.changes.push(change),
                _ => {}
            }
        }
        if replace {
            cat.offers.remove(dir);
            cat.unverified.remove(dir);
            cat.probed_defaults.remove(dir);
        }
        waiters
    }

    /// Takes the change of Model that is on its way to a thread's session.
    pub(super) fn take_set_model_on_session(&mut self, thread_id: &str) -> Option<PendingSetModel> {
        let pos = self.pending_set_models.iter().position(|p| p.thread_id == thread_id)?;
        Some(self.pending_set_models.remove(pos))
    }

    /// Lets go of a change of Model on its way to a thread's session that
    /// no peer waits on, and gives it back.
    pub(super) fn forget_unwatched_set_model(&mut self, thread_id: &str) -> Option<PendingSetModel> {
        let pos = self
            .pending_set_models
            .iter()
            .position(|p| p.peer_id.is_none() && p.thread_id == thread_id)?;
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
            requested_instance: false,
            revert_to: None,
            reverting: true,
            asked: Instant::now(),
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
            requested_instance: false,
            revert_to,
            reverting: false,
            asked: Instant::now(),
        });
    }

    /// Nothing waits to be read by an instance's probe harness, which is
    /// gone.
    pub(super) fn probe_harness_gone(&mut self, instance_id: &str) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.forget_lookups();
            cat.models_refresh_pending.clear();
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
    pub(super) fn take_efforts_waiters(
        &mut self,
        instance: &str,
        target: &EffortTarget,
    ) -> (Option<FolderFingerprint>, Vec<u64>) {
        let cat = self.instance_mut(instance);
        let probe = Probe::efforts(target);
        let folder = cat.probe(&probe).and_then(probes::PendingProbe::folder);
        let waiting = cat
            .take_readers(&probe)
            .into_iter()
            .filter_map(|r| match r {
                Reader::Efforts(peer) => Some(peer),
                _ => None,
            })
            .collect();
        (folder, waiting)
    }

    pub(super) fn commands_for(&self, thread: &str) -> Option<&[HarnessCommand]> {
        self.thread_commands.get(thread).map(Vec::as_slice)
    }

    fn offered_commands(&self, thread: Option<&str>, instance: &str) -> Option<&[HarnessCommand]> {
        thread.and_then(|id| self.commands_for(id)).or_else(|| {
            let catalog = self.instance(instance)?;
            catalog.commands.as_deref().or_else(|| {
                catalog
                    .commands_ready_at
                    .is_some_and(|ready| Instant::now() >= ready)
                    .then_some(&[][..])
            })
        })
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
        self.command_waits.commands_received(instance_id);
        let cat = self.instance_mut(instance_id);
        if cat.commands.as_ref() == Some(&commands) {
            return None;
        }
        cat.commands = Some(commands);
        cat.commands.as_deref()
    }

    /// Whether a thread's effort or switches, saved while it was idle, have yet
    /// to reach its session.
    pub(super) fn has_pending_effort(&self, thread_id: &str) -> bool {
        self.pending_effort_threads.contains(thread_id)
    }

    /// A thread's saved effort and switches no longer wait to reach its session.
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
            if item.thread_id == thread_id {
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

    fn unanswered_changes(&self) -> impl Iterator<Item = (&str, Instant, &'static str)> {
        let modes = self
            .modes_in_flight
            .iter()
            .map(|(thread, asked)| (thread.as_str(), *asked, "it did not answer a change of mode"));
        let models = self
            .pending_set_models
            .iter()
            .map(|p| (p.thread_id.as_str(), p.asked, "it did not answer a change of Model"));
        modes.chain(models)
    }

    /// How long until a harness is overdue to answer a change of a thread's
    /// Model, mode, effort or switches.
    pub(super) fn min_change_wait(&self, stop_timeout: Duration) -> Option<Duration> {
        self.unanswered_changes()
            .map(|(_, asked, _)| stop_timeout.saturating_sub(asked.elapsed()))
            .chain(
                self.model_lookups()
                    .map(|change| search::TIMEOUT.saturating_sub(change.asked.elapsed())),
            )
            .min()
    }

    fn overdue_changes(&self, stop_timeout: Duration) -> BTreeMap<String, &'static str> {
        self.unanswered_changes()
            .filter(|(_, asked, _)| asked.elapsed() >= stop_timeout)
            .map(|(thread, _, why)| (thread.to_string(), why))
            .collect()
    }

    fn model_lookups(&self) -> impl Iterator<Item = &ModelChange> {
        self.by_instance
            .values()
            .flat_map(|c| &c.probes)
            .flat_map(|p| &p.readers)
            .filter_map(|r| match r {
                Reader::SetModel(change) => Some(change),
                _ => None,
            })
    }

    fn expire_model_lookups(&mut self, replies: &mut Vec<PeerReply>) -> Vec<HarnessKey> {
        let now = Instant::now();
        let mut affected = Vec::new();
        for (instance, catalog) in &mut self.by_instance {
            catalog.expire_model_lookups(now, replies);
            if catalog.probes.iter().any(|probe| probe.timed_out)
                && !catalog
                    .probes
                    .iter()
                    .flat_map(|p| &p.readers)
                    .any(|r| r.peer().is_some())
            {
                affected.push(HarnessKey::Probe(instance.clone()));
            }
        }
        affected
    }

    pub(super) fn has_pending_set_model(&self, thread_id: &str) -> bool {
        self.pending_set_models.iter().any(|p| p.thread_id == thread_id)
            || self.model_lookups().any(|change| change.thread_id == thread_id)
    }

    pub(super) fn has_mode_in_flight(&self, thread_id: &str) -> bool {
        self.modes_in_flight.iter().any(|(t, _)| t == thread_id)
    }
}

impl Service {
    pub(super) fn forbidden_modes(&self, instance: &str, cwd: &str) -> &[String] {
        self.model_catalog(instance, &self.models_dir(instance, Some(cwd)))
            .map_or(&[], |catalog| &catalog.forbidden)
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

    pub(super) fn matching_model_catalog(
        &self,
        instance: &str,
        dir: &str,
        folders: Option<&[Folder]>,
    ) -> Option<&ModelCatalog> {
        self.catalog.instance(instance)?.matching_offers(dir, folders)?.models()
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
        source: CatalogSource<'_>,
        model: &str,
        levels: Vec<EffortOption>,
        log: &mut Log,
    ) {
        let Some((dir, folder)) = self.catalog_source(instance, source) else {
            return;
        };
        let dir = dir.as_ref();
        if self.any_free_models_stale_for(instance) || self.effort_levels(instance, dir, model) == Some(&levels) {
            return;
        }
        let offers = self
            .catalog
            .instance_mut(instance)
            .offers
            .entry(dir.into())
            .or_insert_with(|| {
                Arc::new(DirectoryOffers {
                    folder,
                    data: Offers::Efforts(HashMap::new()),
                })
            });
        Arc::make_mut(offers).efforts_mut().insert(model.into(), levels);
        self.save_catalog(instance, dir, log);
    }

    /// The Models an instance's harness offers in the person's home.
    fn home_catalog(&self, instance_id: &str) -> Option<&ModelCatalog> {
        self.model_catalog(instance_id, &default_cwd())
    }

    pub(super) fn thread_control_requested(&self, thread: &str, instance: &str, text: &str) -> bool {
        self.catalog.is_thread_control(thread, text) || self.typed_switch(instance, text).is_some()
    }

    pub(super) fn has_harness_command(&self, session: Option<&str>, instance: &str, text: &str) -> bool {
        crowbar_protocol::lever::has_harness_command(text, self.catalog.offered_commands(session, instance))
    }

    pub(super) fn configured_access(&self, instance: &str) -> bool {
        self.instance_config(instance)
            .is_some_and(|inst| inst.kind.configured_access())
    }

    pub(super) fn start_access(&self, instance: &str) -> String {
        let Some(config) = self.instance_config(instance) else {
            return self.new_thread_start().start_mode(None).to_owned();
        };
        if let Some((mode, _)) = self.new_thread_start().chosen_mode(config) {
            return mode.to_owned();
        }
        if config.kind.configured_access() {
            return CONFIGURED_ACCESS.to_owned();
        }
        factory::describe(config.kind).default_mode.to_owned()
    }

    pub(super) fn default_mode(&self) -> String {
        let Some(instance) = self.default_instance_id() else {
            return self.new_thread_start().start_mode(None).into();
        };
        self.instance_start_mode(&instance)
    }

    pub(super) fn instance_start_mode(&self, instance: &str) -> String {
        let start = self.start_access(instance);
        if start == CONFIGURED_ACCESS {
            let Some(catalog) = self.home_catalog(instance) else {
                return start;
            };
            if catalog.requires_mode {
                return CHOOSE_ACCESS.into();
            }
            if catalog.access_source.is_some() {
                return catalog.initial_mode().cloned().unwrap_or(start);
            }
            return AccessMode::AUTO.id();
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
            match st.state.for_work(inst.kind) {
                InstanceState::Ready | InstanceState::SignedIn => return true,
                InstanceState::CheckingSignIn | InstanceState::NotSignedIn
                    if self.instance_provider_models_seen(&inst.id) =>
                {
                    return true;
                }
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
        folder: Option<FolderFingerprint>,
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
            && cat.forbidden.is_empty()
            && let Some(existing) = existing
        {
            cat.modes.clone_from(&existing.modes);
            cat.forbidden.clone_from(&existing.forbidden);
            cat.access_source = existing.access_source;
            cat.requires_mode = existing.requires_mode;
        }
        if let Some(previous) = previous {
            previous.carry_model_choices(&mut cat, added);
        }
        if existing == Some(&cat) {
            return false;
        }
        slot.offers.insert(
            dir.to_string(),
            Arc::new(DirectoryOffers {
                folder,
                data: Offers::Models(cat),
            }),
        );
        true
    }

    /// Keeps the Models an instance's harness offers in `dir`, and tells
    /// every peer when those of the person's home change.
    pub(super) fn apply_model_catalog(
        &mut self,
        instance_id: &str,
        source: CatalogSource<'_>,
        cat: ModelCatalog,
        update_default: bool,
        log: &mut Log,
        effects: &mut Effects,
    ) {
        let Some((dir, folder)) = self.catalog_source(instance_id, source) else {
            return;
        };
        let dir = dir.as_ref();
        if dir == default_cwd() {
            self.record_catalog_choice(instance_id, &cat, log);
        }
        if !self.update_model_catalog(instance_id, dir, cat, update_default, folder) {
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
        query: ModelQuery,
        requested_instance: Option<&str>,
        destination: CatalogDirectory<'_>,
        refresh: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        let instance_id = match self.query_instance_id(requested_instance.or(query.project_start.instance.as_deref())) {
            Ok(id) => id,
            Err(outcome) => return outcome,
        };
        let folders = destination.session();
        let cwd = destination.cwd;
        let dir = self.models_dir(&instance_id, cwd);
        let cached = self.matching_model_catalog(&instance_id, &dir, folders);
        let empty_cached = cached.is_some_and(|c| c.supported && c.models.is_empty());
        let saved = cached.filter(|_| !refresh && !empty_cached);
        let resolved = if saved.is_some() {
            self.resolve_saved_offer(&instance_id)
        } else {
            self.resolve_runnable_instance(&instance_id, false, None)
        };
        let inst = match resolved {
            Ok(inst) => inst,
            Err(outcome) => return outcome,
        };

        if self.any_free_models_stale_for(&instance_id) {
            return error_outcome(
                ErrorCode::Working,
                "Lever is restarting the harness after its settings changed; try again when active turns finish.",
            );
        }
        if let Some(catalog) = saved {
            let models = self.customized_models_for(&instance_id, catalog, query.include_hidden);
            let free = self.free_hosted_models_for(&instance_id);
            let steering = self.catalog.steering(&instance_id);
            return RequestOutcome {
                reply: Some(models_reply(
                    Some(&instance_id),
                    catalog,
                    models,
                    free,
                    steering,
                    query.project_start,
                )),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        let probe_key = HarnessKey::Probe(instance_id.clone());
        let others_hold_models = self.catalog.instance(&instance_id).is_some_and(|c| {
            c.offers
                .iter()
                .any(|(other, offers)| *other != dir && offers.models().is_some_and(|cat| !cat.models.is_empty()))
        });
        let restart =
            refresh || (empty_cached && (!factory::describe(inst.kind).models_follow_cwd || !others_hold_models));
        let checked = folders.is_some() && dir != default_cwd();
        if restart && !self.slot_has_active_work(&probe_key) {
            if self.probe_harness(&instance_id).is_some() {
                self.stop_harness_slot(&probe_key, "to refresh Models", log);
            }
        } else if refresh && checked {
            if !self
                .catalog
                .instance(&instance_id)
                .and_then(|c| c.probe(&Probe::models(dir.clone())))
                .is_some_and(probes::PendingProbe::refreshing)
            {
                return error_outcome(ErrorCode::Working, "The harness is busy. Try again shortly.");
            }
        } else if refresh && self.probe_harness(&instance_id).is_some() {
            self.catalog
                .instance_mut(&instance_id)
                .models_refresh_pending
                .insert(cwd.map(|_| dir.clone()));
        }
        if !checked && (refresh || empty_cached) {
            let scope = (!refresh || cwd.is_some()).then_some(dir.as_str());
            self.forget_offers(&instance_id, scope, log);
        }
        if let Err(err) = self.ensure_harness(probe_key.clone(), &instance_id, log) {
            return error_outcome(ErrorCode::HarnessError, &err.message);
        }
        self.clear_idle_since(&probe_key);
        self.request_probe(
            &instance_id,
            Probe::models(dir),
            folders,
            Reader::Models {
                query,
                refresh: checked && (refresh || empty_cached),
            },
        );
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
        let offer = UnreadOffer {
            instance: instance_id.to_owned(),
            target: Probe::models(dir),
            folders: None,
        };
        self.read_offer(offer, log);
    }

    pub(super) fn read_offer(&mut self, offer: UnreadOffer, log: &mut Log) {
        let UnreadOffer {
            instance,
            target,
            folders,
        } = offer;
        if self.open_probe_harness(&instance, log).is_err() {
            return;
        }
        self.request_probe(&instance, target, folders.as_deref(), Reader::Background(None));
    }

    pub(super) fn unread_offer(
        &self,
        instance_id: &str,
        directory: CatalogDirectory<'_>,
        model: &str,
    ) -> Option<UnreadOffer> {
        let instance = self.instance_config(instance_id)?;
        let answers = match self.instance_status(instance).state.for_work(instance.kind) {
            InstanceState::SignedIn | InstanceState::Ready => true,
            InstanceState::NotSignedIn => factory::describe(instance.kind).live_models_imply_signin,
            _ => false,
        };
        let dir = self.models_dir(instance_id, directory.cwd);
        let target = match self.matching_model_catalog(instance_id, &dir, directory.session()) {
            None => Probe::models(dir),
            Some(catalog)
                if catalog.models.iter().any(|offered| offered.id == model)
                    && self.effort_levels(instance_id, &dir, model).is_none() =>
            {
                Probe::efforts(&EffortTarget::new(dir, model))
            }
            Some(_) => return None,
        };
        answers.then(|| UnreadOffer {
            instance: instance_id.to_owned(),
            target,
            folders: directory.session().map(<[_]>::to_vec),
        })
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
                    let id = &meta.harness_instance;
                    if let Err(outcome) = self.resolve_runnable_instance(id, true, Some(&meta.harness_name)) {
                        return outcome;
                    }
                    let same_session = meta.session_owner() == id;
                    (meta.harness_instance, same_session)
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

        let session = thread_id.filter(|_| use_thread_commands);
        let reported = session.and_then(|thread| self.catalog.commands_for(thread));
        let known = self.catalog.offered_commands(session, &instance_id);
        let fallback = thread_id.is_some() && reported.is_none();
        let mut commands = match session {
            Some(thread) => self.commands_with_context(thread, known.unwrap_or_default()),
            None => commands_wire(known.unwrap_or_default()),
        };
        if fallback
            && let Some(command) = self
                .instance_config(&instance_id)
                .and_then(|c| factory::thread_command(c.kind))
        {
            commands.insert(0, command);
        }
        let answered = known.is_some() || !commands.is_empty();
        let reply = WireReply::Commands {
            thread: thread_id.map(str::to_string),
            instance: Some(instance_id.clone()),
            commands,
            known: answered,
            fallback: fallback && answered,
        }
        .into();
        if known.is_none() {
            if !answered {
                let ready = self.catalog.instance(&instance_id).and_then(|c| c.commands_ready_at);
                self.catalog.command_waits.wait_for_probe(&instance_id, ready);
            }
            if !self.probing_commands(&instance_id) && !self.any_free_models_stale_for(&instance_id) {
                self.read_what_the_harness_offers(&instance_id, default_cwd(), log);
            }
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
        destination: CatalogDirectory<'_>,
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
        let folders = destination.session();
        let cwd = destination.cwd;
        let dir = self.models_dir(&instance_id, cwd);
        let cached = self
            .catalog
            .instance(&instance_id)
            .and_then(|cat| cat.matching_offers(&dir, folders));
        if let Some(catalog) = cached.and_then(|offers| offers.models())
            && catalog.supported
            && !catalog.models.is_empty()
            && let Err(outcome) = self.check_model_offer(&instance_id, catalog, model)
        {
            return outcome;
        }
        if let Some(levels) = cached.and_then(|offers| offers.efforts().get(model)) {
            return RequestOutcome {
                reply: Some(efforts_reply(Some(&instance_id), model, levels)),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        let probe_key = HarnessKey::Probe(instance_id.clone());
        if let Err(err) = self.ensure_harness(probe_key.clone(), &instance_id, log) {
            return error_outcome(ErrorCode::HarnessError, &err.message);
        }
        self.clear_idle_since(&probe_key);
        self.request_probe(
            &instance_id,
            Probe {
                dir,
                model: Some(model.into()),
            },
            folders,
            Reader::Efforts(peer_id),
        );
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
        if let Some(effort) = effort
            && let Err(outcome) =
                self.check_effort(Some(&meta.harness_instance), &meta.cwd, meta.model.as_deref(), effort)
        {
            return outcome;
        }
        if let Err(err) = self.store.set_thread_effort(thread_id, effort, unix_now()) {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        self.catalog.clear_tentative_effort(thread_id);
        self.catalog.pending_effort_threads.insert(thread_id.to_string());
        self.update_last_pick(Some(&meta.harness_instance), meta.model.as_deref(), Some(effort), log);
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

    fn switch_offers(&self, instance: &str, cwd: &str, model: Option<&str>) -> Option<&[SwitchInfo]> {
        let read = self
            .model_catalog(instance, &self.models_dir(instance, Some(cwd)))
            .and_then(|catalog| catalog.switches.get(model.or(catalog.default_model.as_deref())?));
        let has_none = self.reads_switches(instance).is_none();
        read.map(Vec::as_slice).or(has_none.then_some(&[]))
    }

    pub(super) fn check_switches(
        &self,
        instance: Option<&str>,
        cwd: &str,
        model: Option<&str>,
        held: &Switches,
        switches: &Switches,
    ) -> Result<(), RequestOutcome> {
        let offers = instance.and_then(|id| self.switch_offers(id, cwd, model));
        let known = offers.is_some();
        let offers = offers.unwrap_or_default();
        for (id, on) in switches {
            if offers.iter().any(|offer| offer.id == *id) || (!on && held.contains_key(id)) {
                continue;
            }
            let message = if known {
                let ids: Vec<_> = offers.iter().map(|offer| offer.id.as_str()).collect();
                let others = if ids.is_empty() {
                    "It has none.".to_owned()
                } else {
                    format!("It has {}.", ids.join(" and "))
                };
                format!("This thread's Model does not offer the switch {id}. {others}")
            } else {
                format!(
                    "Lever has not read whether this Model offers the switch {id}. It reads that when it lists the harness's Models or runs a turn on this one."
                )
            };
            return Err(error_outcome(ErrorCode::InvalidSwitch, &message));
        }
        Ok(())
    }

    fn reads_switches(&self, instance: &str) -> Option<fn(&str) -> Option<TypedSwitch>> {
        factory::describe(self.instance_config(instance)?.kind).typed_switch
    }

    fn typed_switch(&self, instance: &str, text: &str) -> Option<TypedSwitch> {
        self.reads_switches(instance)?(text)
    }

    pub(super) fn turns_on_a_switch(&self, instance: &str, text: &str) -> bool {
        self.typed_switch(instance, text)
            .is_some_and(|typed| typed.to != SwitchTo::Off)
    }

    pub(super) fn switches_on(&self, meta: &ThreadMeta) -> Vec<String> {
        let offers = self.switch_offers(&meta.harness_instance, &meta.cwd, meta.model.as_deref());
        let named = |id: &String| {
            let offer = offers.into_iter().flatten().find(|offer| offer.id == *id);
            offer.map_or(id.as_str(), SwitchInfo::label).to_owned()
        };
        let on = meta.switches.iter().filter(|(_, on)| **on);
        on.map(|(id, _)| named(id)).collect()
    }

    pub(super) fn handle_set_switch(
        &mut self,
        thread_id: &str,
        switch: &str,
        on: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        self.record().save_endings();
        let meta = match self.recorded().meta(thread_id) {
            Ok(Some(meta)) if meta.working_turn.is_some() || self.thread_busy(thread_id) => {
                return error_outcome(ErrorCode::Working, "This thread is already working on a turn.");
            }
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let change = Switches::from([(switch.to_string(), on)]);
        if let Err(outcome) = self.check_switches(
            Some(&meta.harness_instance),
            &meta.cwd,
            meta.model.as_deref(),
            &meta.switches,
            &change,
        ) {
            return outcome;
        }
        let mut switches = meta.switches;
        switches.extend(change);
        if let Err(err) = self.store.set_thread_switches(thread_id, &switches, unix_now()) {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        self.catalog.pending_effort_threads.insert(thread_id.to_string());
        RequestOutcome {
            reply: Some(
                WireReply::SwitchesSet {
                    thread: thread_id.to_string(),
                    switches: switches.clone(),
                }
                .into(),
            ),
            subscribe: None,
            broadcasts: vec![switches_changed(thread_id, switches)],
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
    pub(super) fn save_model(
        &mut self,
        thread_id: &str,
        model: &str,
        session_ready: bool,
    ) -> (Option<Broadcast>, Result<(), String>) {
        let first = session_ready && matches!(self.recorded().meta(thread_id), Ok(Some(meta)) if meta.model.is_none());
        let changes = self.model_changes(thread_id, model);
        let saved = self.store.set_thread_model(thread_id, model, unix_now());
        if changes.is_some() && saved.is_ok() {
            self.invalidate_child_isolation(thread_id);
            if first {
                self.learn_private_model(thread_id, model);
            } else {
                self.change_secret_target(thread_id, "model_changed");
            }
        }
        (changes, saved)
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

    pub(super) fn save_switches(&mut self, thread_id: &str, switches: &Switches, log: &mut Log) -> Vec<Broadcast> {
        match self.recorded().meta(thread_id) {
            Ok(Some(meta)) if meta.switches != *switches => {}
            _ => return Vec::new(),
        }
        if let Err(err) = self.store.set_thread_switches(thread_id, switches, unix_now()) {
            self.record().could_not_save(thread_id, &err, log);
            return Vec::new();
        }
        vec![switches_changed(thread_id, switches.clone())]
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
            self.note_efforts(
                &instance_id,
                CatalogSource::Session(thread_id),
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
        let catalog = self.model_catalog(instance_id, &self.models_dir(instance_id, Some(cwd)));
        let choices = self.instance_config(instance_id).map(|instance| &instance.models);
        if choices.is_some_and(|settings| settings.hidden.contains(&model)) {
            return catalog.and_then(|c| c.default_model.clone());
        }
        let Some(catalog) = catalog else {
            return Some(model);
        };
        let added = choices.is_some_and(|settings| settings.added.iter().any(|m| m.id == model));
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

    pub(super) fn mirror_switches(&mut self, thread_id: &str, typed: bool, log: &mut Log) -> Vec<Broadcast> {
        let Some(harness) = self.thread_harness(thread_id) else {
            return Vec::new();
        };
        let Some(session_id) = harness.session_for_thread(thread_id) else {
            return Vec::new();
        };
        let Some(mut switches) = harness.session_switches(session_id) else {
            return Vec::new();
        };
        let Ok(Some(meta)) = self.recorded().meta(thread_id) else {
            return Vec::new();
        };
        if let Some(asked) = self.recorded().switches_asked(thread_id) {
            switches = harness::with_switches(switches, asked);
        }
        for (id, on) in &mut switches {
            *on &= typed || meta.switches.get(id) == Some(&true);
        }
        switches.retain(|id, on| *on || meta.switches.contains_key(id));
        self.save_switches(thread_id, &switches, log)
    }

    pub(super) fn turn_switches_off(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        let Ok(Some(meta)) = self.recorded().meta(thread_id) else {
            return Vec::new();
        };
        let off = meta.switches.into_keys().map(|id| (id, false)).collect();
        self.save_switches(thread_id, &off, log)
    }

    pub(super) fn mirror_choices(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = self.mirror_effort(thread_id, log);
        broadcasts.extend(self.mirror_switches(thread_id, false, log));
        broadcasts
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

    pub(super) fn reconcile_mode_for_target(
        &self,
        base_mode: &str,
        target_id: &str,
        catalog_modes: Option<&[String]>,
    ) -> (String, bool) {
        if factory::is_auto(base_mode) {
            let auto = self
                .instance_config(target_id)
                .and_then(|instance| factory::auto_mode(instance.kind));
            return match auto {
                Some(mode)
                    if catalog_modes.is_none_or(|modes| modes.is_empty() || modes.iter().any(|id| id == mode)) =>
                {
                    (mode.to_owned(), false)
                }
                _ => (CHOOSE_ACCESS.into(), true),
            };
        }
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
        self.trigger_background_effort_probe(thread_id, target_id, &target, log);
        Some(effort.to_string())
    }

    fn trigger_background_effort_probe(
        &mut self,
        thread: &str,
        instance_id: &str,
        target: &EffortTarget,
        log: &mut Log,
    ) {
        if self.any_free_models_stale_for(instance_id) {
            return;
        }
        let probe_key = HarnessKey::Probe(instance_id.to_string());
        if self.ensure_harness(probe_key.clone(), instance_id, log).is_err() {
            return;
        }
        self.clear_idle_since(&probe_key);
        self.request_probe(
            instance_id,
            Probe::efforts(target),
            None,
            Reader::Background(Some(thread.into())),
        );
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
            if meta.harness_instance != instance_id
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
        let target_id = requested_instance.unwrap_or(&meta.harness_instance).to_string();
        let session_inst = meta.session_instance.as_deref();
        let was_pending = meta.has_pending_move();
        let is_cross_instance =
            was_pending || session_inst.is_some_and(|s| s != target_id) || meta.harness_instance != target_id;
        if meta.working_turn.is_some()
            || self.thread_busy(thread_id)
            || (is_cross_instance && self.recorded().session_at_work(thread_id))
        {
            return error_outcome(ErrorCode::Working, "This thread is already working on a turn.");
        }
        let for_existing = requested_instance.is_none();
        let recorded_name = for_existing.then_some(meta.harness_name.as_str());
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
                requested_instance: requested_instance.is_some(),
                revert_to: None,
                reverting: false,
                asked: Instant::now(),
            });
            self.invalidate_held_isolation_checks();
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
            return error_outcome(ErrorCode::HarnessError, &err.message);
        }
        self.clear_idle_since(&probe_key);
        let change = ModelChange {
            peer_id,
            thread_id: thread_id.to_string(),
            model: model.to_string(),
            requested_instance: requested_instance.is_some(),
            asked: Instant::now(),
        };
        self.request_probe(&target_id, Probe::models(dir), None, Reader::SetModel(change));
        self.invalidate_held_isolation_checks();
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }
}

pub(super) struct TargetTransition<'a, 's> {
    pub(super) thread_id: &'a str,
    pub(super) meta: &'a ThreadMeta,
    pub(super) instance_id: &'a str,
    pub(super) target_name: &'a str,
    pub(super) model: Option<&'a str>,
    pub(super) requested_mode: Option<&'a str>,
    pub(super) expected_mode: Option<&'a str>,
    pub(super) private: Option<&'s super::decode::SendRequest>,
    pub(super) requested_effort: Option<&'a str>,
    pub(super) known_modes: Option<&'a [String]>,
}

pub(super) struct TargetTransitionOutcome<'s> {
    pub(super) message: Option<super::secrets::PrivateMessage<'s>>,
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

    fn moved_meta(&mut self, thread_id: &str, meta: &ThreadMeta, log: &mut Log) -> ThreadMeta {
        self.invalidate_child_isolation(thread_id);
        self.save_switches(thread_id, &turned_off(&meta.switches), log);
        self.recorded()
            .meta(thread_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| meta.clone())
    }

    pub(super) fn check_goal_move_source(
        &self,
        thread: &str,
        meta: &ThreadMeta,
        log: &mut Log,
    ) -> Result<bool, RequestOutcome> {
        let goals = self.recorded().has_open_goals(thread).map_err(|err| {
            store_failed(log, &err);
            error_outcome(ErrorCode::StorageError, &err)
        })?;
        let mode = meta
            .pending_move
            .as_ref()
            .and_then(|p| p.mode.as_deref())
            .unwrap_or(&meta.mode);
        if goals && self.access_now(thread, mode) != mode {
            return Err(error_outcome(
                ErrorCode::Refused,
                "Finish planning on the original harness before moving this project conversation.",
            ));
        }
        Ok(goals)
    }

    pub(super) fn apply_target_instance_transition<'s>(
        &mut self,
        req: TargetTransition<'_, 's>,
        log: &mut Log,
    ) -> Result<Option<TargetTransitionOutcome<'s>>, RequestOutcome> {
        let TargetTransition {
            thread_id,
            meta,
            instance_id,
            target_name,
            model,
            requested_mode,
            expected_mode,
            private,
            requested_effort,
            known_modes,
        } = req;
        let current_target_id = meta.harness_instance.as_str();
        if meta.session_owner() != instance_id && self.session_wait(thread_id).is_some() {
            return Err(error_outcome(
                ErrorCode::Working,
                crowbar_protocol::lever::WaitWire::SESSION_MOVE,
            ));
        }
        let prepare = |mode: &str| {
            if expected_mode.is_some_and(|shown| shown != mode) {
                return Err(error_outcome(
                    ErrorCode::InvalidMode,
                    "Choose access for this harness before sending.",
                ));
            }
            private
                .map(|request| self.prepare_private_message(thread_id, mode, request))
                .transpose()
        };
        let session_inst = meta.session_instance.as_deref();
        let changed_access_family = current_target_id != instance_id
            && (self.configured_access(current_target_id) || self.configured_access(instance_id));

        if let Some(pending) = &meta.pending_move
            && session_inst == Some(instance_id)
        {
            let message = prepare(requested_mode.or(pending.mode.as_deref()).unwrap_or(&meta.mode))?;
            let cand_effort = requested_effort.or(pending.effort.as_deref());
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
            let updated_meta = self.moved_meta(thread_id, meta, log);
            let broadcast = thread_updated(
                thread_id,
                ThreadChange {
                    instance: Some(instance_id.to_string()),
                    harness_name: Some(target_name.to_string()),
                    model: model.map(str::to_string),
                    mode: mode_changed.then(|| restored_mode.clone()),
                    effort: effort_changed.then(|| reconciled_effort.clone()),
                    switches: (updated_meta.switches != meta.switches).then(|| updated_meta.switches.clone()),
                    pending_move: Some(None),
                    ..ThreadChange::default()
                },
            );
            return Ok(Some(TargetTransitionOutcome {
                message,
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
        let carried_auto_unavailable =
            |mode: &str| factory::is_auto(mode) && self.auto_unavailable(instance_id, &meta.cwd, model).is_some();
        if let Some(from_id) = session_inst
            && from_id != instance_id
        {
            let goals = self.check_goal_move_source(thread_id, meta, log)?;
            let base_mode = meta.mode_for_move();
            let (new_mode, mode_tightened) = match requested_mode {
                Some(m) => (m.to_string(), false),
                None if carried_auto_unavailable(base_mode) => (CHOOSE_ACCESS.into(), true),
                None if changed_access_family && !factory::is_auto(base_mode) => (CHOOSE_ACCESS.into(), true),
                None => self.reconcile_mode_for_target(base_mode, instance_id, known_modes),
            };
            let message = prepare(&new_mode)?;
            let base_effort = if let Some(eff) = requested_effort {
                Some(eff)
            } else if current_target_id == instance_id {
                meta.effort.as_deref()
            } else {
                meta.effort
                    .as_deref()
                    .or_else(|| meta.pending_move.as_ref().and_then(|p| p.effort.as_deref()))
            };
            let reconciled_effort = self.reconcile_effort_for_target(thread_id, instance_id, model, base_effort, log);
            let from_cfg = self.instance_config(from_id).cloned();
            let from_name = self.resolve_thread_harness_name(from_id, Some(&meta.harness_name));
            let update = PendingMoveUpdate {
                target_instance: instance_id,
                target_harness_name: target_name,
                target_model: model,
                target_mode: &new_mode,
                target_effort: reconciled_effort.as_deref(),
                mode_tightened,
                mode_named: requested_mode.is_some() || factory::is_auto(&new_mode),
                task_handoff: goals
                    || self.recorded().needs_task_handoff(thread_id).map_err(|err| {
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
            let updated_meta = self.moved_meta(thread_id, meta, log);
            let pending_wire = updated_meta.pending_move.as_ref().map(|snap| {
                self.pending_move_wire(
                    snap,
                    instance_id,
                    target_name,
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
                    switches: (updated_meta.switches != meta.switches).then(|| updated_meta.switches.clone()),
                    pending_move: Some(pending_wire),
                    ..ThreadChange::default()
                },
            );
            return Ok(Some(TargetTransitionOutcome {
                message,
                meta: updated_meta,
                mode_changed,
                effective_mode: new_mode,
                effective_effort: reconciled_effort,
                broadcast,
            }));
        }

        if session_inst.is_none() && current_target_id != instance_id {
            let (new_mode, _) = match requested_mode {
                Some(m) => (m.to_string(), false),
                None if carried_auto_unavailable(&meta.mode) => (CHOOSE_ACCESS.into(), true),
                None if changed_access_family && !factory::is_auto(&meta.mode) => (CHOOSE_ACCESS.into(), true),
                None => self.reconcile_mode_for_target(&meta.mode, instance_id, known_modes),
            };
            let message = prepare(&new_mode)?;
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
                mode_named: requested_mode.is_some() || factory::is_auto(&new_mode),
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
            let updated_meta = self.moved_meta(thread_id, meta, log);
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
                    switches: (updated_meta.switches != meta.switches).then(|| updated_meta.switches.clone()),
                    ..ThreadChange::default()
                },
            );
            return Ok(Some(TargetTransitionOutcome {
                message,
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
        if let Err(message) = self.record().save_before_access_choice(thread_id) {
            return error_outcome(ErrorCode::StorageError, message);
        }
        if let Err(outcome) = self.check_model_offer(instance_id, catalog, model) {
            return outcome;
        }
        let inst_cfg = self.instance_config(instance_id).cloned();
        let meta = match self.recorded().meta(thread_id) {
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let session_inst = meta.session_instance.as_deref();
        let was_pending = meta.has_pending_move();
        let is_cross_instance =
            was_pending || session_inst.is_some_and(|s| s != instance_id) || meta.harness_instance != instance_id;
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
                expected_mode: None,
                private: None,
                requested_effort: None,
                known_modes: Some(&catalog.modes),
            },
            log,
        ) {
            Ok(Some(outcome)) => {
                self.invalidate_child_isolation(thread_id);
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

        let (changes, saved) = self.save_model(thread_id, model, false);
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
            broadcasts.extend(self.save_switches(thread_id, &turned_off(&meta.switches), log));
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

    pub(super) fn check_mode_kind(&self, instance_id: Option<&str>, mode: &str) -> Result<(), RequestOutcome> {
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
        Ok(())
    }

    /// Whether `mode` is one Lever offers for `instance_id`.
    pub(super) fn check_mode(
        &self,
        instance_id: Option<&str>,
        cwd: Option<&str>,
        mode: &str,
    ) -> Result<(), RequestOutcome> {
        self.check_mode_kind(instance_id, mode)?;
        if let Some(catalog) = instance_id.and_then(|id| self.model_catalog(id, &self.models_dir(id, cwd)))
            && !catalog.modes.is_empty()
            && !catalog.modes.iter().any(|m| m == mode)
        {
            if factory::is_auto(mode) {
                return Err(error_outcome(
                    ErrorCode::InvalidMode,
                    crowbar_protocol::lever::HARNESS_WITHOUT_AUTO,
                ));
            }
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

    pub(super) fn reading_models(&self, instance_id: &str, cwd: &str) -> bool {
        let dir = self.models_dir(instance_id, Some(cwd));
        self.models_refresh_pending(instance_id)
            || self
                .catalog
                .instance(instance_id)
                .is_some_and(|c| c.probes.iter().any(|probe| probe.target.dir == dir))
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

    #[cfg(any(test, feature = "test-support"))]
    pub fn age_model_lookup_for_test(&mut self, peer: u64, elapsed: Duration) {
        for reader in self
            .catalog
            .by_instance
            .values_mut()
            .flat_map(|c| &mut c.probes)
            .flat_map(|p| &mut p.readers)
        {
            if let Reader::SetModel(change) = reader
                && change.peer_id == peer
            {
                change.asked -= elapsed;
                return;
            }
        }
        panic!("missing model lookup for peer {peer}");
    }

    /// Ends the harness of each thread that did not answer a change of Model,
    /// mode, effort or switches within the time a harness has to. The thread
    /// is held until then, and what its session is on is not known.
    pub(super) fn kill_harnesses_overdue_to_change(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        for key in self.catalog.expire_model_lookups(&mut effects.replies) {
            if !self.slot_has_session_work(&key) {
                effects.extend(self.kill_harness_slot(&key, "it did not list its Models in time", log));
            }
        }
        for (thread, why) in self.catalog.overdue_changes(self.stop_timeout) {
            if self.thread_harness(&thread).is_some() {
                effects.extend(self.kill_harness_slot(&HarnessKey::Thread(thread), why, log));
            } else {
                self.catalog.mode_settled(&thread);
                self.catalog
                    .fail_pending_for_thread(&thread, "The harness was stopped.", &mut effects.replies);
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
        if let Err(message) = self.record().save_before_access_choice(thread_id) {
            return error_outcome(ErrorCode::StorageError, message);
        }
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
        if let Err(outcome) = self.check_mode(Some(&meta.harness_instance), Some(&meta.cwd), mode) {
            return outcome;
        }
        if crowbar_protocol::lever::is_auto_mode(mode)
            && let Some(reason) = self.auto_unavailable(&meta.harness_instance, &meta.cwd, meta.model.as_deref())
        {
            return error_outcome(ErrorCode::InvalidMode, reason);
        }
        if meta.has_pending_move() {
            if let Err(err) = self.store.choose_thread_mode(thread_id, mode, unix_now()) {
                store_failed(log, &err);
                return error_outcome(ErrorCode::StorageError, &err);
            }
            self.invalidate_child_isolation(thread_id);
            if let Err(err) = self.store.clear_pending_mode_tightened(thread_id) {
                store_failed(log, &err);
            }
            let pending_wire = self.recorded().meta(thread_id).ok().flatten().and_then(|m| {
                m.pending_move.as_ref().map(|snap| {
                    self.pending_move_wire(snap, &m.harness_instance, &m.harness_name, m.model.as_deref(), mode)
                })
            });
            let mut outcome = mode_set(thread_id, mode);
            outcome.broadcasts = vec![thread_updated(
                thread_id,
                ThreadChange {
                    mode: Some(mode.to_string()),
                    pending_move: pending_wire.map(Some),
                    ..ThreadChange::default()
                },
            )];
            return outcome;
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
            self.invalidate_held_isolation_checks();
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
        if let Err(err) = self.store.choose_thread_mode(thread_id, mode, unix_now()) {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        self.invalidate_child_isolation(thread_id);
        mode_set(thread_id, mode)
    }

    pub(super) fn handle_set_default_mode(&mut self, mode: &str, log: &mut Log) -> RequestOutcome {
        if !starting_mode(mode) {
            return error_outcome(ErrorCode::InvalidMode, "Choose an available starting mode.");
        }
        let mut next = self.instances.settings().clone();
        if AccessMode::parse(mode).is_some() {
            let default_inst = self.default_instance_id();
            if let Err(outcome) = self.check_mode(default_inst.as_deref(), None, mode) {
                return outcome;
            }
            next.new_thread.instance = default_inst;
        }
        next.new_thread.mode = Some(mode.to_string());
        if let Err(err) = self.instances.save_settings(next) {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        if let Err(err) = self.store.set_default_mode(Some(mode)) {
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
