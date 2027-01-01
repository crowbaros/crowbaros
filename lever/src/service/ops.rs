//! Peer request routing (`status`, `list`, `resume`, `watch`, `send`) and
//! decomposed turn-initiation flow.

mod access_choice;
mod conversation;
mod launch;
mod private_input;
mod reminders;

use super::catalog::CatalogSource;
use super::catalog::{FirstChoices, ModelQuery, PERSON_SWITCHES, StartRequest, turned_off};
use super::decode::SendRequest;
use super::delegation::{
    DelegateCheck, DelegatePlans, DelegateRequester, NoRecovery, NoStart, PlannedStart, TaskDelivery,
};
use super::instance_resolve::InstanceUse;
use super::instances::{
    AssignmentAccess, AssignmentCheck, AutomaticCopy, AutomaticStart, DirectoryRequest, FolderRules, ProjectCheck,
    ProjectResult, RecoveryCheck, StartCheck, StartCopy,
};
use super::journal::UNSAVED_RETRY;
use super::later::LaterTurn;
use super::record_parts::{PART_BYTES, Part, TURNS_READ_AT_ONCE, can_change, slice_from};
use super::reminder::{Check, Effect, Event, Facts, Reminder, ReminderHandoff, State, decide};
use super::secrets::PrivateMessage;
use super::shares::AttachedSharePayload;
use super::thread_access::ThreadPermit;
use super::turns::WaitCheck;
use super::turns::{
    LaunchStart, PendingMoveCommit, RecoveryBinding, TaskContext, ThreadDelivery, TurnDispatch, Wanted, WorkingTurn,
};
use super::wire::{
    ACTIVITY, Broadcast, DRAWER_LIST_SUBSCRIPTION, Effects, EventFrame, PeerReply, RecordPart, ReplyFrame,
    RequestOutcome, THREAD_LIST_SUBSCRIPTION, ThreadChange, default_cwd, error_outcome, error_reply, initial_title,
    queued_event, resumed_thread, side_title, store_failed, thread_summary_wire, thread_updated, turn_wire, unix_now,
};
use super::{HarnessKey, SendCaller, SendClient, Service};
use crate::attachments::{self, PreparedDocument, PreparedImage};
use crate::handoff;
use crate::harness::LIMITED_ACCESS;
use crate::harness::{HarnessConfig, ModelCatalog, SessionHistory, Switches};
use crate::log::Log;
use crate::mcp::Delivery;
use crate::project::copies::CopyLimits;
use crate::project::{Folder, FolderFingerprint, ProjectError, StartFolders};
use crate::store::ReminderTarget;
use crate::store::{
    Admission, CheckedFolder, DelegatePlan, GoalTurn, HandoffKind, NewThread, NoteInput, QueuedFolder, QueuedRecord,
    SavedAccess, TaskEvidence, TaskReturn, ThreadMeta, ThreadRecord, WaitRecord,
};
use crate::sys;
use crate::version::LEVER_VERSION;
use crowbar_protocol::lever::{
    AccessMode, CHOOSE_ACCESS, CONFIGURED_ACCESS, ClientRequest, DelegateAccess, DocumentAttachmentWire, ErrorCode,
    Event as WireEvent, HarnessInstanceConfig, ImageAttachmentWire, QueuedState, Reply as WireReply, RequestLink,
    ResumedWire, SendDelegate, SendShare, SubagentState, TextName, TextSliceWire, ThreadSummary, TurnDelegate,
    TurnOrigin, TurnState, TurnsWire, WaitMessage,
};
use std::collections::{BTreeMap, HashSet};

const ALLOWS_LESS: &str = "The harness now allows less than the access this work was given. Nothing was sent.";
const CHOOSE_FIRST: &str = "Choose access in the drawer or pass --mode before continuing this thread.";
pub(super) struct CheckedStart {
    pub(super) start: AutomaticStart,
    pub(super) result: ProjectResult,
}

type CheckedStarts = [CheckedStart];

pub(super) enum AutomaticWork<'a> {
    Queued(&'a str),
    Results(Option<&'a str>),
    Wait(Option<FolderFingerprint>),
    Reminder(Check, Option<&'a str>),
    Delivery { steering: bool },
}

pub(super) enum StartFolder {
    Ready(Option<FolderFingerprint>),
    Checking,
    Retry,
    Changed,
    Denied,
}

pub(super) enum Drain<'a> {
    Automatic(&'a CheckedStarts),
    Person(Option<&'a StartFolders>),
    Delegate {
        queued_id: &'a str,
        person_retry: bool,
        folders: &'a FolderRules,
        result: &'a ProjectResult,
    },
}

fn instance_unavailable(reply: Option<&ReplyFrame>) -> bool {
    matches!(
        reply.and_then(ReplyFrame::refusal_code),
        Some(ErrorCode::Locked | ErrorCode::InstanceOff | ErrorCode::NotInstalled | ErrorCode::UnsupportedVersion)
    )
}

static NO_SWITCHES: Switches = Switches::new();

fn selection(request: &ClientRequest) -> Option<(&str, Option<&str>, Option<&str>)> {
    match request {
        ClientRequest::SetMode { thread, mode } => Some((thread, None, Some(mode))),
        ClientRequest::SetModel { thread, instance, .. } => Some((thread, instance.as_deref(), None)),
        ClientRequest::SetEffort { thread, .. } | ClientRequest::SetSwitch { thread, .. } => Some((thread, None, None)),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum SendOrigin<'a> {
    Client(SendClient),
    Action {
        permit: &'a ThreadPermit,
        peer: Option<u64>,
    },
    Side,
    Queued {
        from_surface: bool,
        from_person: bool,
        person_retry: bool,
    },
    PrivateInput {
        source: u64,
        request: &'a str,
    },
    Wait(&'a WaitRecord),
    TaskResult(&'a TaskReturn, &'a [NoteInput]),
    Assignment(DelegateAccess),
    Launch {
        record: &'a crate::store::LaunchRecord<'a>,
        revision: u64,
    },
}

impl SendOrigin<'_> {
    fn uses_surface(self) -> bool {
        match self {
            Self::Client(client) => client.from_surface,
            Self::Side => false,
            Self::Queued { from_surface, .. } => from_surface,
            Self::Launch { .. }
            | Self::Action { .. }
            | Self::PrivateInput { .. }
            | Self::Wait(_)
            | Self::TaskResult(..)
            | Self::Assignment(_) => false,
        }
    }

    fn is_person_message(self) -> bool {
        match self {
            Self::Client(client) => client.caller == SendCaller::Person,
            Self::Side => true,
            Self::Queued { from_person, .. } => from_person,
            Self::Launch { record, .. } => record.source.is_none(),
            Self::Action { .. }
            | Self::PrivateInput { .. }
            | Self::Wait(_)
            | Self::TaskResult(..)
            | Self::Assignment(_) => false,
        }
    }

    fn can_choose_access(self) -> bool {
        matches!(
            self,
            Self::Launch { .. }
                | Self::Client(SendClient {
                    caller: SendCaller::Person,
                    ..
                })
                | Self::Queued {
                    from_person: true,
                    person_retry: true,
                    ..
                }
        )
    }
}

/// A message that waited on the captures it carries, once each of them
/// came or one of them failed.
pub(super) struct CapturedSend {
    pub(super) client: SendClient,
    pub(super) request: SendRequest,
    pub(super) thread_id: String,
    pub(super) attached: AttachedSharePayload,
    /// What to answer in place of sending, when a capture failed.
    pub(super) refused: Option<RequestOutcome>,
}

pub(super) struct PendingTurnInput<'a> {
    pub(super) request: &'a SendRequest,
    pub(super) catalog_folder: Option<QueuedFolder>,
    pub(super) thread_id: &'a str,
    pub(super) meta: &'a ThreadMeta,
    pub(super) text: &'a str,
    pub(super) shares: &'a [SendShare],
    pub(super) pre_attached: Option<AttachedSharePayload>,
    pub(super) wanted: Wanted<'a>,
}

/// Validated fields from a `send` request.
struct ParsedSend<'a> {
    text: &'a str,
    requested_thread: Option<&'a str>,
    requested_cwd: Option<&'a str>,
    requested_instance: Option<&'a str>,
    requested_model: Option<&'a str>,
    requested_mode: Option<&'a str>,
    expected_mode: Option<&'a str>,
    private: Option<&'a SendRequest>,
    requested_effort: Option<&'a str>,
    requested_switches: &'a Switches,
    shares: Vec<SendShare>,
}

impl<'a> ParsedSend<'a> {
    fn of(request: &'a SendRequest) -> Self {
        Self {
            text: &request.text,
            requested_thread: request.thread.as_deref(),
            requested_cwd: request.cwd.as_deref(),
            requested_instance: request.instance.as_deref(),
            requested_model: request.model.as_deref(),
            requested_mode: request.mode.as_deref(),
            expected_mode: if request.retry.as_ref().is_some_and(|retry| retry.move_to.is_some()) {
                request.mode.as_deref()
            } else {
                request.expected_mode.as_deref()
            },
            private: (!request.secrets.is_empty()).then_some(request),
            requested_effort: request.effort.as_deref(),
            requested_switches: request.switches.as_ref().unwrap_or(&NO_SWITCHES),
            shares: request.shares.clone(),
        }
    }
}

struct ExistingSendPlan {
    thread_id: String,
    instance_id: String,
    inst: HarnessInstanceConfig,
    desired_model: Option<String>,
    meta: ThreadMeta,
    requested_different_target: bool,
    shared_continuation_key: bool,
    old_ck: Option<String>,
    had_needs_history: bool,
    woken: Option<u64>,
}

enum SendPlan {
    New(Box<SendTarget>),
    Existing(Box<ExistingSendPlan>),
}

impl SendPlan {
    fn thread_id(&self) -> &str {
        match self {
            Self::New(target) => &target.thread_id,
            Self::Existing(plan) => &plan.thread_id,
        }
    }

    fn instance_id(&self) -> &str {
        match self {
            Self::New(target) => &target.instance_id,
            Self::Existing(plan) => &plan.instance_id,
        }
    }

    fn cwd(&self) -> &str {
        match self {
            Self::New(target) => &target.cwd,
            Self::Existing(plan) => &plan.meta.cwd,
        }
    }

    fn desired_model(&self) -> Option<&str> {
        match self {
            Self::New(target) => target.desired_model.as_deref(),
            Self::Existing(plan) => plan.desired_model.as_deref(),
        }
    }

    fn new_thread(&self) -> bool {
        matches!(self, Self::New(_))
    }
}

/// Resolved target thread state ready to begin a new turn.
struct SendTarget {
    recovery: Option<Box<RecoveryBinding>>,
    thread_id: String,
    instance_id: String,
    harness_name: String,
    cwd: String,
    existing_session_id: Option<String>,
    desired_model: Option<String>,
    desired_effort: Option<String>,
    effort_required: bool,
    switches: Switches,
    mode: String,
    project_baseline: Option<String>,
    new_thread: bool,
    mode_changed: bool,
    effort_changed: bool,
    needs_handoff: bool,
    handoff_kind: Option<HandoffKind>,
    handoff_from_harness: Option<String>,
    move_commit: Option<PendingMoveCommit>,
    pre_turn_broadcasts: Vec<Broadcast>,
    woken: Option<u64>,
    /// The Model the thread took without asking gave way to its directory's
    /// default, which is no pick of the person's.
    model_gave_way: bool,
}

impl SendTarget {
    fn beside(thread_id: String, instance: &str, harness_name: String, cwd: &str, model: &str, effort: &str) -> Self {
        let chosen = |value: &str| (!value.is_empty()).then(|| value.to_owned());
        Self {
            desired_model: chosen(model),
            desired_effort: chosen(effort),
            effort_required: !effort.is_empty(),
            needs_handoff: true,
            handoff_kind: Some(HandoffKind::Side),
            ..Self::read_only(thread_id, instance, harness_name, cwd, model, effort)
        }
    }

    fn read_only(
        thread_id: String,
        instance: &str,
        harness_name: String,
        cwd: &str,
        model: &str,
        effort: &str,
    ) -> Self {
        Self {
            recovery: None,
            thread_id,
            instance_id: instance.into(),
            harness_name,
            cwd: cwd.into(),
            existing_session_id: None,
            desired_model: Some(model.into()),
            desired_effort: Some(effort.into()),
            effort_required: false,
            switches: Switches::new(),
            mode: LIMITED_ACCESS.id(),
            project_baseline: None,
            new_thread: false,
            mode_changed: false,
            effort_changed: false,
            needs_handoff: false,
            handoff_kind: None,
            handoff_from_harness: None,
            move_commit: None,
            pre_turn_broadcasts: Vec::new(),
            woken: None,
            model_gave_way: false,
        }
    }
}

struct PreparedTurn<'a> {
    message: PrivateMessage<'a>,
    launch: Option<Box<LaunchStart>>,
    origin: SendOrigin<'a>,
    parked_assignment: Option<u64>,
    reminder: Option<Box<Reminder>>,
    reminder_handoff: Option<Box<ReminderHandoff>>,
    request: &'a SendRequest,
    target: SendTarget,
    attached: AttachedSharePayload,
    access: Option<String>,
    begun: Option<SavedAccess>,
    reconnect: bool,
    pre_resolved_cfg: Option<HarnessConfig>,
    images: Vec<PreparedImage>,
    documents: Vec<PreparedDocument>,
    started_at: i64,
}

struct Work<'a> {
    cwd: &'a str,
    choice: &'a crowbar_protocol::lever::Assignment,
    prompt: &'a str,
    catalog_folder: Option<FolderFingerprint>,
}

struct AssignmentLaunch {
    target: SendTarget,
    message: SendRequest,
    given: DelegateAccess,
}

struct RecordedTurn<'a> {
    prepared: PreparedTurn<'a>,
    files: TurnFiles,
    turn: u64,
}

impl<'a> RecordedTurn<'a> {
    fn ready(origin: SendOrigin<'a>, request: &'a SendRequest, target: SendTarget, turn: u64, started_at: i64) -> Self {
        Self {
            prepared: PreparedTurn {
                message: PrivateMessage::plain(&request.text),
                launch: None,
                origin,
                parked_assignment: None,
                reminder: None,
                reminder_handoff: None,
                request,
                access: Some(target.mode.clone()),
                begun: None,
                reconnect: target.existing_session_id.is_some()
                    && matches!(origin, SendOrigin::Assignment(DelegateAccess::Parent)),
                target,
                attached: AttachedSharePayload::default(),
                pre_resolved_cfg: None,
                images: Vec::new(),
                documents: Vec::new(),
                started_at,
            },
            files: TurnFiles {
                images: Vec::new(),
                documents: Vec::new(),
            },
            turn,
        }
    }
}

struct TurnFiles {
    images: Vec<ImageAttachmentWire>,
    documents: Vec<DocumentAttachmentWire>,
}

impl TurnFiles {
    fn save(dir: Option<&std::path::Path>, turn: &PreparedTurn<'_>) -> Result<Self, String> {
        let PreparedTurn {
            request,
            images,
            documents,
            ..
        } = turn;
        let turn_images = if images.is_empty() {
            request.pre_saved_images.clone()
        } else {
            if let Some(dir) = dir {
                attachments::save_attachments(dir, images)?;
            }
            images.iter().map(PreparedImage::to_wire).collect()
        };
        let turn_documents = if documents.is_empty() {
            request.pre_saved_documents.clone()
        } else if let Some(dir) = dir {
            attachments::save_document_attachments(dir, documents).inspect_err(|_| {
                if !images.is_empty() {
                    attachments::remove_attachments(dir, &turn_images);
                }
            })?
        } else {
            documents.iter().map(|doc| doc.to_wire(None)).collect()
        };
        Ok(Self {
            images: turn_images,
            documents: turn_documents,
        })
    }

    fn remove_fresh(&self, dir: &std::path::Path, turn: &PreparedTurn<'_>) {
        if !turn.images.is_empty() {
            attachments::remove_attachments(dir, &self.images);
        }
        if !turn.documents.is_empty() {
            attachments::remove_document_attachments(dir, &self.documents);
        }
    }

    fn title(&self, text: &str) -> String {
        if !text.trim().is_empty() {
            return initial_title(text);
        }
        let label = self
            .images
            .first()
            .and_then(|img| img.label.as_deref())
            .or_else(|| self.documents.first().map(|doc| doc.name.as_str()));
        label.map_or_else(|| "Quoted image".to_string(), initial_title)
    }
}

impl Service {
    /// Handles a `set-model` request, pre-loading unloaded thread history
    /// across non-shared continuation keys before delegating to catalog state.
    fn handle_set_model_request(
        &mut self,
        client: SendClient,
        thread_id: &str,
        requested_instance: Option<&str>,
        model: &str,
        folder: Option<FolderFingerprint>,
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
        let is_cross_instance = meta.has_pending_move()
            || session_inst.is_some_and(|s| s != target_id)
            || meta.harness_instance != target_id;
        if meta.working_turn.is_some()
            || self.thread_busy(thread_id)
            || (is_cross_instance && self.recorded().session_at_work(thread_id))
        {
            return error_outcome(ErrorCode::Working, "This thread is already working on a turn.");
        }
        let for_existing = requested_instance.is_none();
        let recorded_name = for_existing.then_some(meta.harness_name.as_str());
        if let Err(outcome) = self.resolve_runnable_instance(&target_id, for_existing, recorded_name) {
            return outcome;
        }
        if self.any_free_models_stale_for(&target_id) {
            return error_outcome(
                ErrorCode::Working,
                "Lever is restarting the harness after its settings changed; try again when active turns finish.",
            );
        }
        let old_id = meta.session_owner();
        if meta.needs_history && old_id != target_id {
            let old_ck = self.effective_session_continuation_key(&meta);
            let new_ck = self.continuation_key_for_instance(&target_id);
            let shared_key = old_ck.is_some() && old_ck == new_ck;
            if !shared_key {
                let old_recorded_name = meta
                    .pending_move
                    .as_ref()
                    .and_then(|p| p.harness_name.as_deref())
                    .or(Some(&meta.harness_name));
                let old_runnable = self.resolve_session_instance(old_id, old_recorded_name).is_ok();
                if old_runnable && let Some(session_id) = meta.harness_session_id.as_deref().filter(|s| !s.is_empty()) {
                    if let Err((code, msg)) =
                        self.ensure_history_load_on(thread_id, session_id, &meta.cwd, old_id, folder, log)
                    {
                        return error_outcome(code, &msg);
                    }
                    self.hold_history_set_model(client, thread_id, requested_instance, model);
                    return RequestOutcome {
                        reply: None,
                        subscribe: None,
                        broadcasts: Vec::new(),
                    };
                }
                let old_name = self.resolve_thread_harness_name(old_id, old_recorded_name);
                return error_outcome(
                    ErrorCode::NeedsHistory,
                    &format!("Turn {old_name} back on to load this thread's history before moving it."),
                );
            }
        }
        self.handle_set_model(client.peer_id, thread_id, requested_instance, model, log)
    }

    /// Renders a `<thread-history>` block for `thread_id` before `turn` using
    /// the wording appropriate to `kind`.
    pub(super) fn render_handoff_for_turn(
        &self,
        thread_id: &str,
        turn: u64,
        cwd: &str,
        to_harness: &str,
        kind: HandoffKind,
        from_harness: Option<&str>,
    ) -> Option<String> {
        let reason = match kind {
            HandoffKind::Paired => handoff::HandoffReason::Paired,
            HandoffKind::Fork => handoff::HandoffReason::Fork,
            HandoffKind::Tasks => return None,
            HandoffKind::Side => return self.side_handoff(thread_id, turn),
            HandoffKind::Project => handoff::HandoffReason::Project { new_cwd: cwd },
            HandoffKind::Harness => handoff::HandoffReason::Harness {
                from_harness: from_harness.unwrap_or("the previous harness"),
                to_harness,
            },
            HandoffKind::ProjectAndHarness => handoff::HandoffReason::ProjectAndHarness {
                new_cwd: cwd,
                from_harness: from_harness.unwrap_or("the previous harness"),
                to_harness,
            },
        };
        self.handoff_history(thread_id, turn, reason).ok().flatten()
    }

    pub(super) fn handoff_history(
        &self,
        thread_id: &str,
        turn: u64,
        reason: handoff::HandoffReason<'_>,
    ) -> Result<Option<String>, String> {
        if self.recorded().has_open_goals(thread_id)? {
            return Ok(None);
        }
        let Some(rec) = self.recorded().history_for_handoff(thread_id)? else {
            return Ok(None);
        };
        let att_dir = self.recorded().attachments_dir(thread_id);
        Ok(handoff::render_thread_handoff_for_reason(
            &rec,
            reason,
            Some(turn),
            handoff::MAX_HANDOFF_BYTES,
            att_dir.as_deref(),
        ))
    }

    pub(super) fn queue_drain_next_timeout(&self) -> Option<std::time::Duration> {
        self.turns
            .threads_wanting_drain()
            .filter_map(|(tid, delay)| {
                if self.turns.is_drain_stuck(tid)
                    || self.checking_automatic_start(tid)
                    || self.recorded().queue_paused(tid) == Ok(true)
                    || self.turns.capturing_changes(tid)
                    || self.turns.has_working_turn(tid)
                    || self.session_change_pending(tid)
                    || self.turns.has_pending_steer(tid)
                    || self.turns.has_waiting_subagent_request(tid)
                {
                    return None;
                }
                let wait = self.own_turn_wait(tid)?.max(*delay);
                if !wait.is_zero() {
                    return Some(wait);
                }
                if let Some(delivery) = self.turns.checking_delivery(tid) {
                    return delivery.check.wait(self);
                }
                match self.recorded().archived(tid) {
                    Ok(false) if self.is_thread_instance_runnable(tid) => Some(*delay),
                    Err(_) => Some(UNSAVED_RETRY),
                    _ => None,
                }
            })
            .min()
    }

    /// Sends the next message that waits on each thread that may go on, as
    /// its own turn: one whose turn ended done or failed, or to which the
    /// person sent another message, once nothing of the thread holds it. One
    /// Lever cannot begin now is tried again at the next pass.
    pub(super) fn drain_queues(&mut self, checked: &CheckedStarts, log: &mut Log) -> Vec<Broadcast> {
        self.drain_queues_after(checked, false, log)
    }

    pub(super) fn drain_queues_after(
        &mut self,
        checked: &CheckedStarts,
        delegate_drains_ran: bool,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        let wanted: Vec<String> = self
            .turns
            .threads_wanting_drain()
            .filter(|(tid, delay)| {
                (checked.is_empty() && !delegate_drains_ran)
                    || delay.is_zero() && !self.turns.is_drain_stuck(tid)
                    || checked
                        .iter()
                        .any(|item| item.start.thread == **tid && item.start.queued.is_some())
            })
            .map(|(tid, _)| tid.clone())
            .collect();
        for thread_id in wanted {
            self.drain_queue(&thread_id, Drain::Automatic(checked), &mut broadcasts, log);
        }
        broadcasts
    }

    fn uses_limited_access(&self, thread: &str, instance: &str, cwd: &str, mode: &str) -> Result<bool, String> {
        Ok(mode == LIMITED_ACCESS.id()
            && self
                .recorded()
                .limited_session(thread, instance)
                .map_err(|error| error.message().to_owned())?
                .is_some_and(|review| review.cwd == cwd))
    }

    fn needs_access_choice(&self, thread: &str, meta: &ThreadMeta, instance: &str) -> Result<bool, String> {
        Ok(self.configured_access(instance)
            && (meta.session_instance.as_deref() != Some(instance)
                || !self.recorded().source_access(thread, &meta.cwd)?)
            && !self.uses_limited_access(thread, instance, &meta.cwd, &meta.mode)?)
    }

    fn queue_needs_person(&self, thread: &str) -> Result<bool, String> {
        let record = self.recorded();
        let Some(meta) = record.meta(thread)? else {
            return Ok(false);
        };
        if meta.has_pending_move() && record.needs_parent_handoff(thread)? {
            return Ok(true);
        }
        self.needs_access_choice(thread, &meta, &meta.harness_instance)
    }

    fn outside_projects(&self, folders: &[Folder]) -> Result<bool, ProjectError> {
        self.recorded().outside_projects(folders)
    }

    fn retry_in_folder(&self, queued: &str, folders: Option<&StartFolders>) -> bool {
        match self.recorded().queued_folder(queued) {
            Ok(None) => true,
            Ok(Some(QueuedFolder::Checked(saved))) => folders.is_some_and(|checked| saved == checked.fingerprint()),
            Ok(Some(QueuedFolder::Unchecked)) => match folders {
                Some(checked) => self.outside_projects(checked.projects()).unwrap_or(false),
                None => self
                    .recorded()
                    .reserved_project_folders()
                    .is_ok_and(|roots| roots.is_empty()),
            },
            Err(_) => false,
        }
    }

    fn checked_automatic_folder(
        &self,
        thread: &str,
        instance: &str,
        cwd: &str,
        expected: Option<QueuedFolder>,
        result: &ProjectResult,
    ) -> StartFolder {
        let copy = result.checked_copy.as_ref();
        let checked = match &result.destination {
            Some(Ok(folders)) => folders,
            None | Some(Err(ProjectError::Storage(_))) => return StartFolder::Retry,
            Some(Err(_)) => return StartFolder::Changed,
        };
        let folders = checked.projects();
        match self.recorded().check_catalog_folder(thread, folders) {
            Ok(true) => {}
            Ok(false) => return StartFolder::Changed,
            Err(ProjectError::Storage(_)) => return StartFolder::Retry,
            Err(_) => return StartFolder::Changed,
        }
        match self.recorded().copy_for_thread(thread) {
            Ok(current) if current.as_ref() == copy => {}
            Ok(_) => return StartFolder::Changed,
            Err(ProjectError::Storage(_)) => return StartFolder::Retry,
            Err(_) => return StartFolder::Changed,
        }
        match self
            .recorded()
            .checked_copy_folder_matches(cwd, folders, copy.is_some())
        {
            Ok(true) => {}
            Ok(false) => return StartFolder::Changed,
            Err(ProjectError::Storage(_)) => return StartFolder::Retry,
            Err(_) => return StartFolder::Changed,
        }
        let folder = checked.fingerprint();
        let expected = match expected {
            Some(QueuedFolder::Checked(saved)) => Some(saved),
            Some(QueuedFolder::Unchecked) => match self.outside_projects(folders) {
                Ok(true) => return StartFolder::Ready(Some(folder)),
                Ok(false) => return StartFolder::Changed,
                Err(_) => return StartFolder::Retry,
            },
            None => None,
        };
        if self.automatic_folder_matches(thread, instance, cwd, folder, expected) {
            StartFolder::Ready(Some(folder))
        } else {
            StartFolder::Changed
        }
    }

    pub(super) fn automatic_folder(
        &mut self,
        thread: &str,
        work: AutomaticWork<'_>,
        checked: &CheckedStarts,
    ) -> StartFolder {
        if self.checking_automatic_start(thread) {
            return StartFolder::Checking;
        }
        let Ok(Some(meta)) = self.recorded().meta(thread) else {
            return StartFolder::Retry;
        };
        let copy = if matches!(work, AutomaticWork::Delivery { .. } | AutomaticWork::Results(_)) {
            match self.automatic_copy(thread, &meta.cwd) {
                Ok(None) if matches!(work, AutomaticWork::Delivery { steering: true }) => {
                    return StartFolder::Ready(None);
                }
                Ok(copy) => copy,
                Err(_) => return StartFolder::Retry,
            }
        } else {
            None
        };
        let check_limits = copy == Some(AutomaticCopy::CheckLimits);
        if check_limits && !self.settings_file_unchanged() {
            return StartFolder::Checking;
        }
        let (queued, recovery_group, expected) = match work {
            AutomaticWork::Queued(id) => {
                let Ok(folder) = self.recorded().queued_folder(id) else {
                    return StartFolder::Retry;
                };
                (Some(id), None, folder)
            }
            AutomaticWork::Results(group) => (None, group, None),
            AutomaticWork::Delivery { .. } | AutomaticWork::Reminder(..) => (None, None, None),
            AutomaticWork::Wait(folder) => (None, None, folder.map(QueuedFolder::Checked)),
        };
        let (reminder, handoff_folder) = match work {
            AutomaticWork::Reminder(check, folder) => (Some(check), folder),
            _ => (None, None),
        };
        let home = copy.is_none()
            && expected.is_none()
            && handoff_folder.is_none()
            && meta.cwd == default_cwd()
            && !self.has_project_capabilities();
        if home && recovery_group.is_none() {
            return StartFolder::Ready(None);
        }
        let start = AutomaticStart {
            reminder,
            thread: thread.to_owned(),
            instance: meta.harness_instance.clone(),
            cwd: meta.cwd.clone(),
            queued: queued.map(str::to_owned),
            recovery_group: recovery_group.map(str::to_owned),
            copy,
        };
        let result = checked.iter().find(|item| item.start == start).map(|item| &item.result);
        if let Some(result) = result {
            if result.unanswered
                || check_limits
                    && (result.matches().is_none() || result.checked_folders().is_none())
                    && !result.copy_rules_current(self)
            {
                return StartFolder::Retry;
            }
            if copy.is_some() && (result.checked_copy.is_none() || result.matches().is_none()) {
                return StartFolder::Changed;
            }
            if let Some(identity) = handoff_folder
                && let Some(Ok(checked)) = &result.destination
                && !checked
                    .session
                    .first()
                    .is_some_and(|folder| folder.is(&start.cwd, identity))
            {
                return StartFolder::Changed;
            }
            let folder = (recovery_group.is_none() || result.destination.is_some())
                .then(|| self.checked_automatic_folder(thread, &start.instance, &start.cwd, expected, result));
            if check_limits && matches!(folder, Some(StartFolder::Ready(_))) {
                match self.checked_copy_access(result, &start.instance) {
                    Ok(true) => {}
                    Ok(false) => return StartFolder::Denied,
                    Err(_) => return StartFolder::Retry,
                }
            }
            if recovery_group.is_some() && !self.recovery_store_matches(thread, &meta, result) {
                return StartFolder::Changed;
            }
            if let Some(status) = folder {
                return status;
            }
        }
        let reserved = if home {
            None
        } else {
            let Ok(roots) = self.recorded().reserved_project_folders() else {
                return StartFolder::Retry;
            };
            (copy.is_some()
                || handoff_folder.is_some()
                || !roots.is_empty()
                || self.has_project_capabilities()
                || matches!(expected, Some(QueuedFolder::Checked(_))))
            .then_some(roots)
        };
        if reserved.is_none() && (recovery_group.is_none() || result.is_some()) {
            return StartFolder::Ready(None);
        }
        let outcome = self.start_project_check(None, ProjectCheck::Automatic { start, reserved });
        match outcome.reply.as_ref().and_then(ReplyFrame::refusal_code) {
            None => StartFolder::Checking,
            Some(ErrorCode::InvalidRequest | ErrorCode::ProjectError) => StartFolder::Changed,
            Some(_) => StartFolder::Retry,
        }
    }

    fn notice_folder_ready(&mut self, thread: &str, turn: u64, checked: &CheckedStarts) -> bool {
        match self.automatic_folder(thread, AutomaticWork::Delivery { steering: true }, checked) {
            StartFolder::Ready(_) => true,
            StartFolder::Checking | StartFolder::Retry => false,
            StartFolder::Changed | StartFolder::Denied => {
                self.set_notices(thread, turn, super::notices::Notices::Declined);
                false
            }
        }
    }

    fn retry_delivery(&mut self, id: &str, delivery: Option<Box<ThreadDelivery>>) {
        if let Some(mut delivery) = delivery {
            delivery.check = Default::default();
            self.turns.keep_delivery(id.to_owned(), delivery);
        }
    }

    fn drop_thread_send(
        &mut self,
        thread_id: &str,
        behind: u64,
        mut queued: QueuedRecord,
        sender: Option<(String, u64)>,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) {
        match self.record().settle_steer(thread_id, &queued, &QueuedState::Dropped) {
            Ok(true) => {
                self.secret_files().discard_queued(&queued.id);
                queued.state = QueuedState::Dropped;
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: queued_event(thread_id, behind, &queued),
                });
                broadcasts.extend(self.tell_side(sender, log));
            }
            Ok(false) => {}
            Err(err) => {
                store_failed(log, &err);
                self.turns.retry_drain(thread_id, UNSAVED_RETRY);
            }
        }
    }

    fn retry_delegate_drain(&mut self, thread_id: &str, person_retry: bool) {
        if person_retry {
            self.turns.want_drain(thread_id.to_owned());
        }
        self.turns.retry_drain(thread_id, UNSAVED_RETRY);
    }

    pub(super) fn drain_queue(
        &mut self,
        thread_id: &str,
        drain: Drain<'_>,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) {
        if self.turns.has_working_turn(thread_id) {
            self.turns.drain_done(thread_id);
            return;
        }
        if self.recorded().queue_paused(thread_id) != Ok(false)
            || self.turns.capturing_changes(thread_id)
            || self.ending_process_group(thread_id)
            || self.starting_own_turn(thread_id)
            || self.session_change_pending(thread_id)
            || self.turns.has_pending_steer(thread_id)
            || self.turns.has_waiting_subagent_request(thread_id)
        {
            return;
        }
        let Ok(archived) = self.recorded().archived(thread_id) else {
            self.turns.retry_drain(thread_id, UNSAVED_RETRY);
            return;
        };
        if archived || !self.is_thread_instance_runnable(thread_id) {
            self.turns.drain_done(thread_id);
            return;
        }
        let next = match self.recorded().next_queued(thread_id) {
            Ok(next) => next,
            Err(err) => {
                self.turns.retry_drain(thread_id, UNSAVED_RETRY);
                store_failed(log, &err);
                return;
            }
        };
        let Some((behind, queued)) = next else {
            self.turns.drain_done(thread_id);
            return;
        };
        if !self.turns.secrets().queued_ready(thread_id, &queued.id, &queued.text) {
            self.drop_thread_send(thread_id, behind, queued, None, broadcasts, log);
            let note = super::secrets::REENTER;
            broadcasts.extend(self.record().note(thread_id, behind, note, note, true, log));
            return;
        }
        match self.recorded().queued_goal_access_changed(thread_id, &queued.id) {
            Ok(false) => {}
            Ok(true) => {
                self.drop_thread_send(thread_id, behind, queued, None, broadcasts, log);
                let note = "The harness or access changed. Check the goal before sending the queued message again.";
                broadcasts.extend(self.record().note(thread_id, behind, note, note, true, log));
                return;
            }
            Err(err) => {
                self.turns.retry_drain(thread_id, UNSAVED_RETRY);
                store_failed(log, &err);
                return;
            }
        }
        let person_retry = matches!(drain, Drain::Person(_) | Drain::Delegate { person_retry: true, .. });
        if !person_retry || !queued.from_person {
            match self.queue_needs_person(thread_id) {
                Ok(false) => {}
                Ok(true) => {
                    self.turns.drain_done(thread_id);
                    return;
                }
                Err(err) => {
                    self.turns.retry_drain(thread_id, UNSAVED_RETRY);
                    store_failed(log, &err);
                    return;
                }
            }
        }
        let mut permission = None;
        let mut sender = None;
        if queued.requires_caller {
            if let Some(mut delivery) = self.turns.take_delivery(&queued.id) {
                sender = delivery.permit.side_to_tell(self);
                if let Ok(Some(meta)) = self.recorded().meta(thread_id)
                    && delivery.permit.accepts_queue(self, &meta, &queued)
                {
                    match delivery.check.poll(self, &mut delivery.permit) {
                        std::task::Poll::Pending => {
                            self.turns.keep_delivery(queued.id.clone(), delivery);
                            return;
                        }
                        std::task::Poll::Ready(Ok(())) => permission = Some(delivery),
                        std::task::Poll::Ready(Err(_)) => {}
                    }
                } else {
                    delivery.check.cancel(self);
                }
            }
            if permission.is_none() {
                self.drop_thread_send(thread_id, behind, queued, sender, broadcasts, log);
                return;
            }
        }
        let (folder, resolved_delegate) = if let Some(delegate) = &queued.delegate {
            let exact = delegate.request();
            let (folder, check_cwd, folders, result) = match drain {
                Drain::Delegate {
                    queued_id,
                    folders,
                    result,
                    ..
                } if queued_id == queued.id => {
                    if self.delegation_settings().is_some() && !self.project_settings_current(folders.revision) {
                        self.retry_delegate_drain(thread_id, person_retry);
                        return;
                    }
                    let Ok(Some(meta)) = self.recorded().meta(thread_id) else {
                        self.retry_delegate_drain(thread_id, person_retry);
                        return;
                    };
                    let folder = if person_retry {
                        if matches!(result.destination, Some(Err(ProjectError::Storage(_)))) {
                            self.retry_delegate_drain(thread_id, person_retry);
                            return;
                        }
                        let checked_folders = result.checked_folders();
                        if !self.retry_in_folder(&queued.id, checked_folders) {
                            self.turns.drain_done(thread_id);
                            return;
                        }
                        checked_folders.map(StartFolders::fingerprint)
                    } else {
                        let Ok(expected) = self.recorded().queued_folder(&queued.id) else {
                            self.retry_delegate_drain(thread_id, person_retry);
                            return;
                        };
                        if expected.is_none() && meta.cwd == default_cwd() && !self.has_project_capabilities() {
                            None
                        } else if result.destination.is_some() {
                            match self.checked_automatic_folder(
                                thread_id,
                                &meta.harness_instance,
                                &meta.cwd,
                                expected,
                                result,
                            ) {
                                StartFolder::Ready(folder) => folder,
                                StartFolder::Retry => {
                                    self.retry_delegate_drain(thread_id, person_retry);
                                    return;
                                }
                                StartFolder::Changed | StartFolder::Denied | StartFolder::Checking => {
                                    self.turns.drain_done(thread_id);
                                    return;
                                }
                            }
                        } else if matches!(expected, Some(QueuedFolder::Checked(_))) {
                            self.turns.drain_done(thread_id);
                            return;
                        } else {
                            None
                        }
                    };
                    (folder, meta.cwd, Some(folders), Some(result))
                }
                _ => {
                    if self.checking_automatic_start(thread_id) {
                        return;
                    }
                    let (query_cwd, needs_check) = match self.check_send_delegate_preflight(Some(thread_id), None) {
                        Ok(checked) => checked,
                        Err(outcome) => {
                            if outcome.reply.as_ref().and_then(ReplyFrame::refusal_code)
                                == Some(&ErrorCode::StorageError)
                            {
                                self.retry_delegate_drain(thread_id, person_retry);
                                return;
                            }
                            let reason = outcome
                                .reply
                                .as_ref()
                                .and_then(ReplyFrame::refusal_message)
                                .unwrap_or("The requested delegate is no longer available.")
                                .to_owned();
                            self.drop_thread_send(thread_id, behind, queued, None, broadcasts, log);
                            let note = format!("Queued message dropped: {reason}");
                            broadcasts.extend(self.record().note(thread_id, behind, &note, &note, true, log));
                            return;
                        }
                    };
                    let needs_checked_folder = match self.recorded().queued_folder(&queued.id) {
                        Ok(Some(QueuedFolder::Checked(_))) => true,
                        Ok(Some(QueuedFolder::Unchecked)) => delegate.instances().any(|instance| {
                            let dir = self.models_dir(instance, Some(&query_cwd));
                            !self.uses_unscoped_catalog(instance, &dir)
                        }),
                        Ok(None) => false,
                        Err(_) => {
                            self.retry_delegate_drain(thread_id, person_retry);
                            return;
                        }
                    };
                    if needs_check || needs_checked_folder || delegate.saved.is_some() {
                        let outcome = self.start_project_check(
                            None,
                            ProjectCheck::DrainDelegate {
                                thread: thread_id.to_owned(),
                                queued_id: queued.id.clone(),
                                person_retry,
                                needs_checked_folder,
                                saved: delegate.saved.is_some(),
                                folders: self.folder_rules(query_cwd),
                            },
                        );
                        if outcome.reply.is_some() {
                            self.retry_delegate_drain(thread_id, person_retry);
                        }
                        return;
                    }
                    if person_retry && !self.retry_in_folder(&queued.id, None) {
                        self.turns.drain_done(thread_id);
                        return;
                    }
                    (None, query_cwd, None, None)
                }
            };
            match self.resolve_send_delegate(&DelegateCheck {
                thread: Some(thread_id),
                project: None,
                cwd: &check_cwd,
                parent_instance: None,
                parent_mode: None,
                delegate: &exact,
                folders,
                result,
            }) {
                Ok(resolved) => (folder, Some(resolved)),
                Err(outcome) => {
                    if outcome.reply.as_ref().and_then(ReplyFrame::refusal_code) == Some(&ErrorCode::StorageError) {
                        self.retry_delegate_drain(thread_id, person_retry);
                        return;
                    }
                    let reason = outcome
                        .reply
                        .as_ref()
                        .and_then(ReplyFrame::refusal_message)
                        .unwrap_or("The requested delegate is no longer available.")
                        .to_owned();
                    self.drop_thread_send(thread_id, behind, queued, None, broadcasts, log);
                    let note = format!("Queued message dropped: {reason}");
                    broadcasts.extend(self.record().note(thread_id, behind, &note, &note, true, log));
                    return;
                }
            }
        } else {
            let folder = match (&permission, drain) {
                (Some(delivery), _) => delivery.permit.folder(self),
                (None, Drain::Person(folders)) => {
                    if !self.retry_in_folder(&queued.id, folders) {
                        self.turns.drain_done(thread_id);
                        return;
                    }
                    folders.map(StartFolders::fingerprint)
                }
                (None, Drain::Automatic(checked)) => {
                    match self.automatic_folder(thread_id, AutomaticWork::Queued(&queued.id), checked) {
                        StartFolder::Ready(folder) => folder,
                        StartFolder::Checking => return,
                        StartFolder::Retry => {
                            self.turns.retry_drain(thread_id, UNSAVED_RETRY);
                            return;
                        }
                        StartFolder::Changed | StartFolder::Denied => {
                            self.turns.drain_done(thread_id);
                            return;
                        }
                    }
                }
                (None, Drain::Delegate { .. }) => return,
            };
            (folder, None)
        };
        let origin = match &permission {
            Some(delivery) => SendOrigin::Action {
                permit: &delivery.permit,
                peer: None,
            },
            None => SendOrigin::Queued {
                from_surface: queued.from_surface,
                from_person: queued.from_person,
                person_retry,
            },
        };
        let queued_share = self.turns.shares_mut().take_queued_share(&queued.id);
        let effective_share = match queued_share.clone() {
            Some(share) => Some(share),
            None if queued.had_shares => Some(AttachedSharePayload {
                thread_id: thread_id.to_owned(),
                prompt: Some(
                    "[Note: the share attached when this message was queued was cleared when Lever restarted and was not delivered. Ask the person or use a share tool if you still need it.]"
                        .to_string(),
                ),
                images: Vec::new(),
                audits: Vec::new(),
                pending_alias: None,
            }),
            None => None,
        };
        let outcome = match SendRequest::to_thread_with_attachments(
            thread_id,
            &queued.text,
            queued.images.clone(),
            queued.documents.clone(),
        ) {
            Ok(mut request) => {
                request.queued_id = Some(queued.id.clone());
                request.has_quotes = queued.has_quotes;
                request.catalog_folder = folder;
                request.resolved_delegate = resolved_delegate;
                request.mode = queued
                    .mode
                    .clone()
                    .filter(|_| queued.from_person)
                    .filter(|mode| self.check_side_choice(thread_id, None, Some(mode)).is_ok());
                self.send_message(origin, &request, effective_share, None, log)
            }
            Err(outcome) => outcome,
        };
        if outcome.reply.as_ref().and_then(ReplyFrame::sent_turn).is_none() {
            let retry = matches!(
                outcome.reply.as_ref().and_then(ReplyFrame::refusal_code),
                Some(ErrorCode::StorageError)
            );
            if queued.requires_caller && !retry {
                self.drop_thread_send(thread_id, behind, queued, sender, broadcasts, log);
                return;
            }
            if let Some(share) = queued_share {
                self.turns.shares_mut().keep_queued_share(queued.id.clone(), share);
            }
            if retry {
                self.retry_delivery(&queued.id, permission);
                self.turns.retry_drain(thread_id, UNSAVED_RETRY);
            }
            self.record().queued_waits_again(thread_id, retry, log);
            return;
        }
        self.record().queued_went(thread_id, &queued.id, log);
        let mut sent = queued.clone();
        sent.state = QueuedState::Sent;
        broadcasts.push(Broadcast {
            thread_id: thread_id.to_owned(),
            message: queued_event(thread_id, behind, &sent),
        });
        broadcasts.extend(outcome.broadcasts);
    }

    fn defer_report(&mut self, target: TaskReturn, retry: bool, log: &mut Log) {
        match self.record().failed_goal_return(&target, retry) {
            Ok(true) => {}
            Ok(false) => self.record().keep_return(target, retry),
            Err(err) => {
                store_failed(log, &err);
                self.record().keep_return(target, true);
            }
        }
    }

    fn return_results(
        &mut self,
        ready: Vec<TaskReturn>,
        checked: &CheckedStarts,
        started: &mut HashSet<String>,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> BTreeMap<String, u8> {
        let mut waits = BTreeMap::new();
        for mut target in ready {
            let parent = &target.parent;
            match self.recorded().group_paused(&target.group) {
                Ok(false) => {}
                Ok(true) => {
                    self.record().keep_return(target, false);
                    continue;
                }
                Err(err) => {
                    store_failed(log, &err);
                    self.record().keep_return(target, true);
                    continue;
                }
            }
            if started.contains(parent)
                || self.recorded().return_waits_for_work(parent)
                || self.recorded().waits_for_retry(parent)
                || self
                    .thread_harness(parent)
                    .is_some_and(crate::harness::Harness::has_pending_events)
                || !self.free_for_results(parent)
            {
                self.record().keep_return(target, false);
                continue;
            }
            let mut hold = match self
                .recorded()
                .poll_goal_wake(parent, crate::store::GoalWake::Report(&target.group))
            {
                Ok(std::task::Poll::Ready(reason)) => reason,
                Ok(std::task::Poll::Pending) => {
                    self.record().keep_return(target, false);
                    continue;
                }
                Err(err) => {
                    store_failed(log, &err);
                    self.record().keep_return(target, true);
                    continue;
                }
            };
            let delivery = match if hold.is_some() {
                Ok(TaskDelivery::Hold)
            } else {
                self.task_delivery(&target)
            } {
                Ok(TaskDelivery::Send { text, tasks, inputs }) => {
                    match self.automatic_folder(
                        parent,
                        AutomaticWork::Results(target.recovered.then_some(&target.group)),
                        checked,
                    ) {
                        StartFolder::Ready(folder) => Some((text, tasks, inputs, folder)),
                        StartFolder::Denied => {
                            hold = Some("goal-access");
                            None
                        }
                        StartFolder::Changed => {
                            hold = Some("goal-folder");
                            None
                        }
                        status => {
                            if matches!(status, StartFolder::Retry) {
                                self.defer_report(target, true, log);
                            } else {
                                self.record().keep_return(target, false);
                            }
                            continue;
                        }
                    }
                }
                Ok(TaskDelivery::ProjectWait { task, limit }) => {
                    waits.insert(task, limit);
                    self.record().keep_return(target, false);
                    continue;
                }
                Ok(TaskDelivery::Wait) => {
                    self.record().keep_return(target, false);
                    continue;
                }
                Ok(TaskDelivery::Heard) => {
                    if let Err(err) = self.record().close_heard_group(&target) {
                        store_failed(log, &err);
                        self.record().keep_return(target, true);
                    }
                    continue;
                }
                Ok(TaskDelivery::Hold) => None,
                Err(err) => {
                    store_failed(log, &err);
                    self.record().keep_return(target, true);
                    continue;
                }
            };
            let Some((text, tasks, inputs, folder)) = delivery else {
                if let Err(err) = self.record().hold_group(&target, hold.unwrap_or("goal-access")) {
                    store_failed(log, &err);
                    self.record().keep_return(target, true);
                }
                continue;
            };
            target.tasks = tasks;
            let outcome = match SendRequest::to_thread(&target.parent, &text) {
                Ok(mut request) => {
                    request.catalog_folder = folder;
                    self.send_message(SendOrigin::TaskResult(&target, &inputs), &request, None, None, log)
                }
                Err(outcome) => outcome,
            };
            let reply = outcome.reply.as_ref();
            if reply.and_then(ReplyFrame::sent_turn).is_some() {
                started.insert(target.parent);
            } else if instance_unavailable(reply) {
                self.record().keep_return(target, false);
            } else {
                let retry = matches!(reply.and_then(ReplyFrame::refusal_code), Some(ErrorCode::StorageError));
                self.defer_report(target, retry, log);
            }
            broadcasts.extend(outcome.broadcasts);
        }
        waits
    }

    fn admit_reminder(
        &mut self,
        start: LaterTurn,
        target: ReminderTarget,
        checked: &CheckedStarts,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> Option<String> {
        let wait = &start.record;
        let child = &wait.thread_id;
        if self.checking_automatic_start(child) {
            return None;
        }
        let completed = checked
            .iter()
            .find(|item| item.start.thread == *child && item.start.reminder.is_some());
        let key = WaitCheck {
            id: wait.id.clone(),
            target,
            pending: wait.pending.clone(),
            due: wait.next_at,
            revision: self.project_revision(),
        };
        let mut state = self.turns.take_admission(child, &key);
        if state == State::Pending {
            let check = self.turns.next_reminder_check(None);
            let (next, effect) = decide(state, Event::Start(check), Facts::Current);
            if effect != Effect::CheckFolder {
                return None;
            }
            state = next;
        }
        let State::Checking(check) = state else {
            return None;
        };
        let handoff_folder = match &key.target {
            ReminderTarget::Handoff { folder_id, .. } => Some(folder_id.as_str()),
            _ => None,
        };
        let start_folder = self
            .recorded()
            .reminder_admission(&key.target)
            .map(|()| self.automatic_folder(child, AutomaticWork::Reminder(check, handoff_folder), checked));
        let (folder, facts) = match start_folder {
            Err(facts) => (None, facts),
            Ok(StartFolder::Checking) => {
                self.turns.keep_admission(child, key, state);
                return None;
            }
            Ok(StartFolder::Retry)
                if completed.is_some_and(|item| item.start.reminder == Some(check) && item.result.unanswered) =>
            {
                (None, Facts::TimedOut)
            }
            Ok(StartFolder::Retry) => (None, Facts::Storage),
            Ok(StartFolder::Denied) => (None, Facts::Withdrawn),
            Ok(StartFolder::Ready(folder)) if self.matches_wait_target(child, &wait.spec, folder) => {
                (folder, Facts::Current)
            }
            Ok(StartFolder::Ready(_) | StartFolder::Changed) => (None, Facts::Moved),
        };
        let (state, effect) = decide(state, Event::Checked(check), facts);
        let outcome = match effect {
            Effect::Claim => self.claim_reminder(&start, folder, key.target, state, check, log),
            Effect::Defer(Facts::TimedOut) => {
                let _ = log.write(
                    crate::log::Event::Harness,
                    "The reminder’s folder check timed out. Lever will check again.",
                );
                RequestOutcome::default()
            }
            Effect::Defer(Facts::Storage) => {
                store_failed(log, Facts::Storage.message());
                RequestOutcome::default()
            }
            Effect::Stop | Effect::Refuse(_) => {
                let held = match effect {
                    Effect::Stop => "stop",
                    Effect::Refuse(Facts::Withdrawn) => "assignment-changed",
                    _ => "moved",
                };
                match self.record().wait_held(&wait.id, held, unix_now()) {
                    Ok(Some(held)) => broadcasts.extend(self.moved_waits(&[held])),
                    Ok(None) => {}
                    Err(error) => self.retry_wait_after_error(&wait.id, &error, log),
                }
                return None;
            }
            _ => RequestOutcome::default(),
        };
        self.later_turn_sent(start.record, outcome, broadcasts)
    }

    fn claim_reminder(
        &mut self,
        start: &LaterTurn,
        folder: Option<FolderFingerprint>,
        target: ReminderTarget,
        state: State,
        check: Check,
        log: &mut Log,
    ) -> RequestOutcome {
        let wait = &start.record;
        let mut request = match self.wait_request(wait, &start.text, folder) {
            Ok(request) => request,
            Err(outcome) => return outcome,
        };
        request.catalog_folder = folder;
        let prepared = match self.prepare_turn(SendOrigin::Wait(wait), &request, None, None, log) {
            Ok(prepared) => prepared,
            Err(outcome) => return outcome,
        };
        let recorded = self.record_turn(prepared, Some(&target), log);
        let turn = recorded.as_ref().ok().map(|written| written.turn);
        let (state, effect) = decide(state, Event::Claimed(check, turn), Facts::Current);
        match (effect, recorded, target) {
            (Effect::StartSession, Ok(mut recorded), ReminderTarget::Assigned { owner, .. }) => {
                recorded.prepared.reminder = Some(Box::new(Reminder {
                    wait: wait.id.clone(),
                    owner,
                    state,
                }));
                self.launch_recorded_turn(recorded, log)
            }
            (Effect::StartSession, Ok(mut recorded), ReminderTarget::Handoff { owner, folder_id }) => {
                recorded.prepared.reminder_handoff = Some(Box::new(ReminderHandoff {
                    task: owner.task,
                    assigned: owner.child.turn,
                    folder_id,
                }));
                self.launch_recorded_turn(recorded, log)
            }
            (_, Err(outcome), _) => outcome,
            _ => RequestOutcome::default(),
        }
    }

    fn start_reminder_check(&mut self, child: &str, turn: u64, cwd: String, log: &mut Log) -> Vec<Broadcast> {
        let slot = self
            .recorded()
            .reminder_authority(child, turn)
            .and_then(|_| self.activity_generation(child).ok_or(Facts::Missing));
        let slot = match slot {
            Ok(slot) => slot,
            Err(facts) => {
                let effect = self.reminder_event(child, turn, Event::CheckBlocked(turn), facts);
                return self.reminder_blocked(child, turn, effect, log);
            }
        };
        let check = self.turns.next_reminder_check(Some((turn, slot)));
        let Some(active) = self.turns.working_turn_mut(child) else {
            return Vec::new();
        };
        let Some(reminder) = active.reminder.as_mut() else {
            return Vec::new();
        };
        if reminder.advance(Event::Start(check), Facts::Current) != Effect::CheckFolder {
            return Vec::new();
        }
        active.reminder_retry = None;
        active.dispatch = TurnDispatch::CheckingFolder;
        let project = ProjectCheck::Prompt {
            child: child.to_owned(),
            turn,
            reminder: Some(check),
            folders: self.folder_rules(cwd),
            needs_checked_folder: false,
        };
        let outcome = self.start_project_check(None, project);
        let Some(reply) = outcome.reply.as_ref() else {
            return Vec::new();
        };
        let facts = match reply.refusal_code() {
            Some(ErrorCode::Working) => Facts::Busy,
            Some(ErrorCode::StorageError) => Facts::Storage,
            Some(ErrorCode::Refused) => Facts::Withdrawn,
            _ => Facts::Missing,
        };
        let effect = self.reminder_event(child, turn, Event::Checked(check), facts);
        self.reminder_blocked(child, turn, effect, log)
    }

    pub(super) fn run_machine_turns(
        &mut self,
        checked: &CheckedStarts,
        due: Vec<String>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let mut broadcasts = self.deliver_private_inputs(checked, log);
        let mut started_threads = HashSet::new();
        let (after, before) = self.record().take_returns().into_iter().partition(|target| {
            !due.is_empty()
                && matches!(
                    self.recorded().latest_turn(&target.parent),
                    Ok(Some((_, _, Some(TurnOrigin::TaskResult))))
                )
        });
        let mut waits = self.return_results(before, checked, &mut started_threads, &mut broadcasts, log);
        for id in due {
            let Some(start) = self.prepare_later_turn(&id, &started_threads, &mut broadcasts, log) else {
                continue;
            };
            match self.recorded().reminder_assignment(&start.record) {
                Ok(Some(owner)) => {
                    if let Some(thread) = self.admit_reminder(start, owner, checked, &mut broadcasts, log) {
                        started_threads.insert(thread);
                    }
                    continue;
                }
                Ok(None) => {}
                Err(error) => {
                    self.retry_wait_after_error(&id, &error, log);
                    continue;
                }
            }
            let mut hold = None;
            let folder = match self.automatic_folder(
                &start.record.thread_id,
                AutomaticWork::Wait(start.retry_folder),
                checked,
            ) {
                StartFolder::Ready(folder)
                    if !self.matches_wait_target(&start.record.thread_id, &start.record.spec, folder) =>
                {
                    StartFolder::Changed
                }
                status => status,
            };
            let outcome = match folder {
                StartFolder::Checking => continue,
                StartFolder::Retry => RequestOutcome::default(),
                StartFolder::Denied => {
                    hold = Some("goal-access");
                    RequestOutcome::default()
                }
                StartFolder::Changed => {
                    hold = Some("goal-folder");
                    RequestOutcome::default()
                }
                StartFolder::Ready(folder) => match self.wait_request(&start.record, &start.text, folder) {
                    Ok(mut request) => {
                        request.catalog_folder = folder;
                        self.send_message(SendOrigin::Wait(&start.record), &request, None, None, log)
                    }
                    Err(outcome) => outcome,
                },
            };
            let refusal = if hold.is_some() {
                Some("The working folder changed. Check it and choose Retry.")
            } else {
                outcome
                    .reply
                    .as_ref()
                    .filter(|reply| reply.refusal_code() != Some(&ErrorCode::StorageError))
                    .and_then(ReplyFrame::refusal_message)
            };
            if let Some(message) = refusal
                && self.retry_not_sent(&start.record, message, &mut broadcasts, log)
            {
                broadcasts.extend(outcome.broadcasts);
                continue;
            }
            if outcome.reply.as_ref().and_then(ReplyFrame::sent_turn).is_none()
                && !instance_unavailable(outcome.reply.as_ref())
            {
                let reason = outcome
                    .reply
                    .as_ref()
                    .and_then(ReplyFrame::refusal_code)
                    .filter(|code| **code != ErrorCode::StorageError)
                    .map(|_| "goal-access");
                if self.hold_goal_wait(&start.record.id, hold.or(reason), &mut broadcasts, log) {
                    broadcasts.extend(outcome.broadcasts);
                    continue;
                }
                if hold.is_some()
                    && (self.recheck_after_pause(&start.record.thread_id)
                        || self
                            .recorded()
                            .parked_assignment(&start.record.thread_id, None, Some(&start.record.id))
                            .is_ok_and(|turn| turn.is_some()))
                {
                    match self.record().wait_held(&start.record.id, "moved", unix_now()) {
                        Ok(Some(wait)) => broadcasts.extend(self.moved_waits(&[wait])),
                        Ok(None) => {}
                        Err(err) => store_failed(log, &err),
                    }
                    continue;
                }
            }
            if let Some(thread_id) = self.later_turn_sent(start.record, outcome, &mut broadcasts) {
                started_threads.insert(thread_id);
            }
        }
        for item in checked {
            if let Some(check) = item.start.reminder {
                self.turns.forget_admission(&item.start.thread, check);
            }
        }
        waits.extend(self.return_results(after, checked, &mut started_threads, &mut broadcasts, log));
        if let Err(err) = self.record().set_answer_waits(&waits) {
            store_failed(log, &err);
        }
        self.tell_working_parents(log, |service, parent, turn| {
            service.notice_folder_ready(parent, turn, checked)
        });
        broadcasts
    }

    pub(super) fn finish_history_failed(&mut self, thread_id: String, message: &str) -> Effects {
        let readers = if self
            .recorded()
            .meta(&thread_id)
            .ok()
            .flatten()
            .is_some_and(|m| m.latest_turn.is_some())
        {
            self.discovery.take_resumes_waiting_on(&thread_id)
        } else {
            Vec::new()
        };
        let mut effects = self.fail_history_load(&thread_id, message);
        if !readers.is_empty()
            && let Some(stored) = self.resume_from_store(&thread_id).reply
        {
            for peer_id in readers {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: stored.clone(),
                    subscribe: Some(thread_id.clone()),
                });
            }
        }
        effects
    }

    pub(super) fn finish_history_loaded(
        &mut self,
        thread_id: &str,
        history: SessionHistory,
        catalog: Option<ModelCatalog>,
        log: &mut Log,
    ) -> Effects {
        self.discovery.clear_history_load_for(thread_id);
        let mut effects = Effects::default();
        if let Some(cat) = catalog
            && !self.slot_is_stale(&HarnessKey::Thread(thread_id.to_string()))
            && let Some(instance_id) = self.slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))
        {
            self.apply_model_catalog(
                &instance_id,
                CatalogSource::Session(thread_id),
                cat,
                false,
                log,
                &mut effects,
            );
        }
        let fallback_title = history
            .turns
            .first()
            .map(|t| initial_title(&t.message))
            .filter(|s| !s.is_empty());
        let chosen_effort = self
            .recorded()
            .meta(thread_id)
            .ok()
            .flatten()
            .and_then(|meta| meta.effort);
        let retired = match self
            .record()
            .history_imported(thread_id, &history, fallback_title.as_deref())
        {
            Ok(retired) => retired,
            Err(err) => {
                store_failed(log, &err);
                if let Some(h) = self.thread_harness_mut(thread_id) {
                    h.forget_session(thread_id);
                }
                effects.extend(self.fail_history_waiters(thread_id, ErrorCode::StorageError, &err));
                return effects;
            }
        };
        if retired {
            self.retire_session_for_move(thread_id, None, false);
            self.stop_harness_slot(
                &HarnessKey::Thread(thread_id.into()),
                "after importing a recovered thread",
                log,
            );
        } else if chosen_effort.is_none() {
            effects.broadcasts.extend(self.mirror_effort(thread_id, log));
        } else {
            self.note_session_efforts(thread_id, log);
        }
        self.release_uninstructed_session(thread_id);

        let resumed_outcome = self.resume_from_store(thread_id);
        let resumed_reply = resumed_outcome
            .reply
            .unwrap_or_else(|| error_reply(ErrorCode::StorageError, "Could not read imported thread."));
        let resumed = match resumed_reply.as_reply() {
            Some(WireReply::Resumed(resumed)) => Some(resumed),
            _ => None,
        };
        let is_resumed = resumed.is_some();

        if let Some(resumed) = resumed {
            effects.broadcasts.push(thread_updated(
                thread_id,
                ThreadChange {
                    title: Some(resumed.title.clone()),
                    model: resumed.model.clone(),
                    ..ThreadChange::default()
                },
            ));
        }

        for peer_id in self.discovery.take_resumes_waiting_on(thread_id) {
            effects.replies.push(PeerReply {
                peer_id,
                message: resumed_reply.clone(),
                subscribe: is_resumed.then(|| thread_id.to_string()),
            });
        }

        for item in self.discovery.take_set_models_waiting_on(thread_id) {
            let request = ClientRequest::SetModel {
                thread: item.thread_id,
                instance: item.instance,
                model: item.model,
            };
            let outcome = self.route_in_directory(item.client, request, log);
            effects.push_outcome(Some(item.client.peer_id), outcome);
        }

        for item in self.discovery.take_sends_waiting_on(thread_id) {
            if item.stopped {
                effects.replies.push(PeerReply {
                    peer_id: item.client.peer_id,
                    message: error_reply(
                        ErrorCode::Working,
                        "The thread was stopped before this message was sent. Send it again.",
                    ),
                    subscribe: None,
                });
                continue;
            }
            let outcome = self.send_from_client(item.client, &item.request, None, None, log);
            effects.broadcasts.extend(outcome.broadcasts);
            if let Some(reply) = outcome.reply {
                effects.replies.push(PeerReply {
                    peer_id: item.client.peer_id,
                    message: reply,
                    subscribe: outcome.subscribe,
                });
            }
        }

        effects
    }

    /// Finishes what waited on the captures that came: tool calls, inline
    /// Shares, and `send` requests, each of which goes with its captures.
    pub(super) fn capture_ready(&mut self, log: &mut Log) -> Effects {
        let mut effects = self.finish_captures(|service, id, mut send, effects| {
            if let Err(outcome) = service.check_conversation(&send.request, send.client.from_surface) {
                send.refused = Some(outcome);
            }
            if send.refused.is_none() {
                match service.check_capture_folder(id, &send.request) {
                    Ok(true) => {
                        service.hold_captured_send(id, send);
                        return;
                    }
                    Ok(false) => {}
                    Err(outcome) => send.refused = Some(outcome),
                }
            }
            service.send_captured(*send, effects, log);
        });
        self.save_shared_pictures();
        self.tell_threads_above(&mut effects.broadcasts, log);
        effects
    }

    fn check_capture_folder(&mut self, id: u64, request: &SendRequest) -> Result<bool, RequestOutcome> {
        let cwd = if let Some(thread) = &request.thread {
            let meta = self
                .recorded()
                .meta(thread)
                .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?
                .ok_or_else(|| error_outcome(ErrorCode::NoThread, "The thread is no longer available."))?;
            meta.cwd
        } else {
            request.cwd.clone().unwrap_or_else(default_cwd)
        };
        if cwd == default_cwd() && request.retry_folders.is_none() {
            return Ok(false);
        }
        let reserved = self
            .recorded()
            .reserved_project_folders()
            .map_err(|error| error_outcome(error.code(), error.message()))?;
        if reserved.is_empty() && request.retry_folders.is_none() {
            return Ok(false);
        }
        if request.catalog_folder.is_none() {
            return Err(error_outcome(
                ErrorCode::ProjectError,
                "Check the project folder and send the Share again.",
            ));
        }
        let outcome = self.start_project_check(
            None,
            ProjectCheck::Capture {
                id,
                thread: request.thread.clone(),
                copy: request
                    .first_copy()
                    .map(|(project, copy)| (project.to_owned(), copy.to_owned())),
                cwd,
                reserved,
            },
        );
        if outcome.reply.is_some() {
            return Err(outcome);
        }
        Ok(true)
    }

    pub(super) fn checked_capture(
        &mut self,
        id: u64,
        cwd: &str,
        result: ProjectResult,
        effects: &mut Effects,
        log: &mut Log,
    ) {
        let Some(mut send) = self.take_captured_send(id, effects) else {
            return;
        };
        if let Err(outcome) = self.check_conversation(&send.request, send.client.from_surface) {
            send.refused = Some(outcome);
            self.send_captured(send, effects, log);
            return;
        }
        let request = &mut send.request;
        let limits = self.check_first_copy(&result);
        let checked_copy = result.checked_copy.as_ref();
        request.copy_limits = limits.as_ref().ok().cloned().flatten();
        send.refused = match result.destination {
            Some(Ok(_)) if limits.is_err() => limits.err(),
            Some(Ok(checked)) if request.catalog_folder == Some(checked.fingerprint()) => {
                let folders = checked.projects();
                if let Some(thread) = &request.thread {
                    self.checked_thread_folder(thread, cwd, folders, checked_copy).err()
                } else {
                    let chosen = match &request.project {
                        Some(crate::store::ThreadProject::Chosen(id)) => Some(id.as_str()),
                        _ => None,
                    };
                    match self
                        .recorded()
                        .project_for_new_thread(chosen, request.workspace.as_ref(), folders)
                    {
                        Ok(project) => {
                            request.project = Some(project);
                            None
                        }
                        Err(error) => Some(error_outcome(error.code(), error.message())),
                    }
                }
            }
            Some(Err(error)) => Some(error_outcome(error.code(), error.message())),
            _ => Some(error_outcome(
                ErrorCode::ProjectError,
                "Check the project folder and send the Share again.",
            )),
        };
        self.send_captured(send, effects, log);
    }

    /// Sends a message whose captures came, or answers that one of them did
    /// not, and adds what follows to `effects`.
    fn send_captured(&mut self, send: CapturedSend, effects: &mut Effects, log: &mut Log) {
        let CapturedSend {
            client,
            request,
            thread_id,
            attached,
            refused,
        } = send;
        let outcome = if let Some(err_outcome) = refused {
            // Drop baselines cached earlier in this batch because the message was never sent.
            self.drop_thread_capture_sessions(&thread_id);
            err_outcome
        } else {
            self.refresh_idle_timer(&HarnessKey::Thread(thread_id.clone()));
            let out = self.send_from_client(client, &request, Some(attached), Some(thread_id.clone()), log);
            if out.reply.as_ref().is_some_and(ReplyFrame::is_error) {
                self.drop_thread_capture_sessions(&thread_id);
            }
            out
        };
        effects.broadcasts.extend(outcome.broadcasts);
        if let Some(reply) = outcome.reply {
            effects.replies.push(PeerReply {
                peer_id: client.peer_id,
                message: reply.for_draft(request.draft_key),
                subscribe: outcome.subscribe,
            });
        }
    }

    fn history_working_dir(&self, thread: &str) -> Option<String> {
        let meta = self.recorded().meta(thread).ok()??;
        if !meta.needs_history || meta.harness_session_id.as_deref().is_none_or(str::is_empty) {
            return None;
        }
        self.resolve_session_instance(self.history_instance(&meta), Some(&meta.harness_name))
            .ok()?;
        Some(meta.cwd)
    }

    pub(super) fn route_in_directory(
        &mut self,
        client: SendClient,
        mut request: ClientRequest,
        log: &mut Log,
    ) -> RequestOutcome {
        if let Err(outcome) = self.route_conversation(&mut request, client.from_surface) {
            return outcome;
        }
        if let ClientRequest::Send {
            retry: Some(retry),
            thread,
            delegate,
            ..
        } = &mut request
            && client.caller == SendCaller::Person
        {
            match self.recorded().retried_turn(thread.as_deref(), retry) {
                Ok(turn) => *delegate = turn.delegate.as_ref().map(TurnDelegate::request).map(Box::new),
                Err(outcome) => return outcome,
            }
        }
        if let ClientRequest::RecoverTasks(recovery) = request {
            if client.caller != SendCaller::Person {
                return error_outcome(
                    ErrorCode::Unauthorized,
                    "Only the person can resume assignments or return held results.",
                );
            }
            if self.checking_instances() {
                self.wait_for_saved_catalog(client, ClientRequest::RecoverTasks(recovery));
                return RequestOutcome::default();
            }
            let key = recovery.group.clone();
            let mut outcome = self.check_recovery(client, recovery, false);
            outcome.reply = outcome.reply.map(|reply| reply.for_request(key));
            return outcome;
        }
        if let Err(outcome) = self.place_first_message(&mut request) {
            return outcome;
        }
        if let ClientRequest::Send {
            delegate: Some(ref delegate),
            ref thread,
            ref cwd,
            ref draft_key,
            ..
        } = request
        {
            if client.caller != SendCaller::Person {
                return error_outcome(
                    ErrorCode::Unauthorized,
                    "Only the person can name a delegate target on a message.",
                );
            }
            if let Some(key) = draft_key.as_deref() {
                match self.recorded().draft_settled(key) {
                    Ok(true) => return error_outcome(ErrorCode::Refused, "This draft send is already settled."),
                    Err(error) => return error_outcome(ErrorCode::StorageError, &error),
                    Ok(false) => {}
                }
            }
            let (query_cwd, needs_check) = match self.check_send_delegate_preflight(thread.as_deref(), cwd.as_deref()) {
                Ok(checked) => checked,
                Err(outcome) => return outcome,
            };
            if self.checking_saved_catalog(&request, Some(query_cwd.as_str())) {
                self.wait_for_saved_catalog(client, request);
                return RequestOutcome::default();
            }
            if needs_check || matches!(delegate.as_ref(), SendDelegate::Saved { .. }) {
                return self.check_project_folders(
                    client.peer_id,
                    ProjectCheck::SendDelegate {
                        client,
                        request: Box::new(request),
                        folders: self.folder_rules(query_cwd),
                        models_read: false,
                    },
                );
            }
            return self.send_or_query(client, request, None, None, None, log);
        }
        let cwd = if let Some((thread, instance, mode)) = selection(&request) {
            if let Err((code, message)) =
                self.check_delegate_selection(thread, instance, mode, None, client.caller == SendCaller::Person)
            {
                return error_outcome(code, &message);
            }
            match self.selection_dir(thread, instance) {
                Some(dir) if dir != default_cwd() => Some(dir),
                _ if matches!(request, ClientRequest::SetModel { .. }) && !self.thread_busy(thread) => {
                    self.history_working_dir(thread)
                }
                _ => None,
            }
        } else {
            match &request {
                ClientRequest::Resume { thread, .. } => self.history_working_dir(thread),
                ClientRequest::SetProjectStart(change) => match self.project_start_folder(change) {
                    Ok(folder) => folder,
                    Err(outcome) => return outcome,
                },
                ClientRequest::Send { thread: None, cwd, .. }
                | ClientRequest::Models { cwd, .. }
                | ClientRequest::Efforts { cwd, .. } => cwd.clone(),
                _ => None,
            }
        };
        if self.checking_saved_catalog(&request, cwd.as_deref()) {
            self.wait_for_saved_catalog(client, request);
            return RequestOutcome::default();
        }
        let check_session = self.has_project_capabilities()
            && matches!(
                request,
                ClientRequest::Send { thread: None, .. } | ClientRequest::Resume { .. }
            );
        let cwd = cwd.or_else(|| {
            (check_session && matches!(request, ClientRequest::Send { thread: None, .. })).then(default_cwd)
        });
        if let Some(cwd) = cwd.filter(|cwd| check_session || *cwd != default_cwd()) {
            let reserved = match self.recorded().reserved_project_folders() {
                Ok(folders) => folders,
                Err(error) => return error_outcome(error.code(), error.message()),
            };
            if self.catalog_needs_folder(&reserved) {
                return self.check_project_folders(
                    client.peer_id,
                    ProjectCheck::Destination {
                        client,
                        request: Box::new(DirectoryRequest::Client(Box::new(request))),
                        cwd,
                        reserved,
                    },
                );
            }
        }
        self.send_or_query(client, request, None, None, None, log)
    }

    pub(super) fn checked_destination(
        &mut self,
        client: SendClient,
        request: DirectoryRequest,
        cwd: &str,
        result: ProjectResult,
        log: &mut Log,
    ) -> RequestOutcome {
        let mut request = request;
        let limits = match &mut request {
            DirectoryRequest::Client(request) => self.copy_for_message(client, request, &result),
            DirectoryRequest::Send(request) => self
                .check_conversation(request, client.from_surface)
                .and_then(|()| self.check_first_copy(&result)),
        };
        let limits = match limits {
            Ok(limits) => limits,
            Err(outcome) => return outcome,
        };
        let checked_copy = result.checked_copy.as_ref();
        match result.destination {
            Some(Ok(checked)) => {
                let fingerprint = checked.fingerprint();
                let selected = match &request {
                    DirectoryRequest::Client(request) => selection(request),
                    DirectoryRequest::Send(_) => None,
                };
                let target = if let Some((thread, instance, mode)) = selected {
                    if let Err((code, message)) =
                        self.check_delegate_selection(thread, instance, mode, None, client.caller == SendCaller::Person)
                    {
                        return error_outcome(code, &message);
                    }
                    Some(thread)
                } else {
                    match &request {
                        DirectoryRequest::Send(request) => request.thread.as_deref(),
                        DirectoryRequest::Client(client_req) => match client_req.as_ref() {
                            ClientRequest::Resume { thread, .. }
                            | ClientRequest::Send {
                                thread: Some(thread),
                                conversation: Some(_),
                                ..
                            } => Some(thread.as_str()),
                            _ => None,
                        },
                    }
                };
                if let Some(thread) = target {
                    let meta = match self.checked_thread_folder(thread, cwd, checked.projects(), checked_copy) {
                        Ok(meta) => meta,
                        Err(outcome) => return outcome,
                    };
                    if let Some(job) = result.verified_job
                        && self.session_wait(thread).is_some_and(|current| current.wait == job)
                    {
                        self.confirm_session_folder(thread, fingerprint);
                    }
                    if let Some((_, instance, _)) = selected
                        && let Err((code, message)) = self.select_session_folder(
                            thread,
                            instance.unwrap_or(&meta.harness_instance),
                            cwd,
                            fingerprint,
                            log,
                        )
                    {
                        return error_outcome(code, &message);
                    }
                }
                match request {
                    DirectoryRequest::Client(request) => {
                        self.send_or_query(client, *request, Some(&checked), None, limits, log)
                    }
                    DirectoryRequest::Send(mut request) => {
                        request.catalog_folder = Some(fingerprint);
                        request.retry_folders = Some(checked);
                        request.copy_limits = limits;
                        self.send_from_client(client, &request, None, None, log)
                    }
                }
            }
            Some(Err(error)) => error_outcome(error.code(), error.message()),
            None => error_outcome(
                ErrorCode::ProjectError,
                "Lever could not check the folder in time. Try again.",
            ),
        }
    }

    fn copy_for_message(
        &mut self,
        client: SendClient,
        request: &mut ClientRequest,
        result: &ProjectResult,
    ) -> Result<Option<CopyLimits>, RequestOutcome> {
        if self.route_conversation(request, client.from_surface)?.is_some()
            && matches!(request, ClientRequest::Send { thread: Some(_), .. })
        {
            return Ok(None);
        }
        self.check_first_copy(result)
    }

    pub(super) fn checked_copy_access(&self, result: &ProjectResult, instance: &str) -> Result<bool, RequestOutcome> {
        self.copy_harness_allowed(result.copy_limits(self)?.as_ref(), instance)
    }

    fn copy_harness_allowed(&self, limits: Option<&CopyLimits>, instance: &str) -> Result<bool, RequestOutcome> {
        let revision = self.project_revision();
        limits
            .filter(|_| self.project_settings_current(revision))
            .ok_or_else(CopyLimits::unchecked)
            .and_then(|limits| limits.permits(revision, instance))
            .map_err(|error| error_outcome(error.code(), error.message()))
    }

    fn check_copy_harness(&self, limits: Option<&CopyLimits>, instance: &str) -> Result<(), RequestOutcome> {
        if !self.copy_harness_allowed(limits, instance)? {
            return Err(error_outcome(
                ErrorCode::Refused,
                "This harness isn’t allowed in this project’s folder.",
            ));
        }
        Ok(())
    }

    fn check_first_copy(&self, result: &ProjectResult) -> Result<Option<CopyLimits>, RequestOutcome> {
        if let Some(Err(error)) = &result.destination {
            return Err(error_outcome(error.code(), error.message()));
        }
        let (Some((copy, _)), Some(others)) = (&result.checked_copy, &result.other_working_folders) else {
            return result.copy_limits(self);
        };
        match self.recorded().free_copy(copy) {
            Ok(now) if now.is_subset(others) => result.copy_limits(self),
            Ok(_) => Err(error_outcome(
                ErrorCode::ProjectError,
                "Another thread started while the copy was checked. Try again.",
            )),
            Err(error) => Err(error_outcome(error.code(), error.message())),
        }
    }

    pub(super) fn checked_send_delegate(
        &mut self,
        client: SendClient,
        request: ClientRequest,
        folders: &FolderRules,
        models_read: bool,
        result: &ProjectResult,
        log: &mut Log,
    ) -> RequestOutcome {
        let mut request = request;
        let checked_folders = match &result.destination {
            Some(Ok(found)) => Some(found),
            Some(Err(error)) => {
                if let Err(outcome) = self.route_conversation(&mut request, client.from_surface) {
                    return outcome;
                }
                return error_outcome(error.code(), error.message());
            }
            None => None,
        };
        let limits = match self.copy_for_message(client, &mut request, result) {
            Ok(limits) => limits,
            Err(outcome) => return outcome,
        };
        let request = match checked_folders.filter(|_| !models_read && result.checked_copy.is_some()) {
            Some(copy) => match self.wait_for_copy_models(client, request, &folders.cwd, copy.projects()) {
                Some(request) => request,
                None => return RequestOutcome::default(),
            },
            None => request,
        };
        self.send_or_query(client, request, checked_folders, Some((folders, result)), limits, log)
    }

    fn send_or_query(
        &mut self,
        client: SendClient,
        request: ClientRequest,
        checked: Option<&StartFolders>,
        folder_check: Option<(&FolderRules, &ProjectResult)>,
        copy_limits: Option<CopyLimits>,
        log: &mut Log,
    ) -> RequestOutcome {
        use super::catalog::CatalogDirectory;
        let mut request = request;
        let conversation = match self.route_conversation(&mut request, client.from_surface) {
            Ok(conversation) => conversation,
            Err(outcome) => return outcome,
        };
        let folders = checked.map(StartFolders::projects);
        let membership = match &request {
            ClientRequest::Send {
                thread: None,
                project,
                workspace,
                ..
            } => match folders {
                Some(checked) => {
                    let workspace = workspace.as_ref();
                    Some(
                        self.recorded()
                            .project_for_new_thread(project.as_deref(), workspace, checked),
                    )
                }
                None if project.is_some() => {
                    return error_outcome(ErrorCode::ProjectError, "Choose an available project folder.");
                }
                None => None,
            },
            ClientRequest::Models { .. } | ClientRequest::Efforts { .. } => {
                folders.map(|checked| self.recorded().starting_project(None, checked))
            }
            _ => None,
        };
        let project = match membership.transpose() {
            Ok(project) => project,
            Err(error) => return error_outcome(error.code(), error.message()),
        };
        let project_start = if client.caller == SendCaller::Person {
            match self.project_preferences(project.as_ref()) {
                Ok(start) => start.for_send(self.default_instance_id().as_deref()),
                Err(outcome) => return outcome,
            }
        } else {
            Default::default()
        };
        match request {
            ClientRequest::Resume { thread, .. } => {
                self.handle_resume(client.peer_id, &thread, checked.map(StartFolders::fingerprint), log)
            }
            ClientRequest::SetProjectStart(change) => self.set_project_start(change, folders),
            ClientRequest::SetMode { thread, mode } => self.handle_set_mode(client.peer_id, &thread, &mode, log),
            ClientRequest::SetModel {
                thread,
                model,
                instance,
            } => self.handle_set_model_request(
                client,
                &thread,
                instance.as_deref(),
                &model,
                checked.map(StartFolders::fingerprint),
                log,
            ),
            ClientRequest::SetEffort { thread, effort } => self.handle_set_effort(&thread, effort.as_deref(), log),
            ClientRequest::SetSwitch { thread, switch, on } => self.handle_set_switch(&thread, &switch, on, log),
            ClientRequest::Models {
                instance,
                cwd,
                refresh,
                include_hidden,
            } => self.handle_models(
                ModelQuery {
                    peer_id: client.peer_id,
                    include_hidden,
                    project_start,
                },
                instance.as_deref(),
                CatalogDirectory {
                    cwd: cwd.as_deref(),
                    folders: checked,
                },
                refresh,
                log,
            ),
            ClientRequest::Efforts { instance, model, cwd } => self.handle_efforts(
                client.peer_id,
                instance.as_deref().or(project_start.instance.as_deref()),
                CatalogDirectory {
                    cwd: cwd.as_deref(),
                    folders: checked,
                },
                &model,
                log,
            ),
            ClientRequest::Send {
                goal: _,
                conversation: _,
                draft_key,
                request: _,
                thread,
                retry,
                project: _,
                expected_mode,
                expected_start,
                text,
                has_quotes,
                cwd,
                workspace,
                instance,
                mode,
                model,
                effort,
                switches,
                shares,
                images,
                documents,
                secrets,
                delegate,
            } => {
                let resolved_delegate = if let Some(ref send_delegate) = delegate {
                    if client.caller != SendCaller::Person {
                        return error_outcome(
                            ErrorCode::Unauthorized,
                            "Only the person can name a delegate target on a message.",
                        );
                    }
                    let effective_cwd = cwd.clone().unwrap_or_else(default_cwd);
                    let default_inst = self.default_instance_id();
                    let (parent_instance, parent_mode) = if thread.is_some() {
                        (instance.as_deref(), mode.as_deref())
                    } else {
                        let parent_instance = instance.as_deref().or(project_start.instance.as_deref());
                        let parent_mode = mode.as_deref().or_else(|| {
                            parent_instance.or(default_inst.as_deref()).and_then(|id| {
                                let kind = self.instance_config(id)?.kind;
                                let mode = project_start.mode_for(id, default_inst.as_deref())?;
                                Some(kind.starting_mode(mode))
                            })
                        });
                        (parent_instance, parent_mode)
                    };
                    match self.resolve_send_delegate(&DelegateCheck {
                        thread: thread.as_deref(),
                        project: project.as_ref().and_then(|project| project.single()),
                        cwd: &effective_cwd,
                        parent_instance,
                        parent_mode,
                        delegate: send_delegate,
                        folders: folder_check.map(|(f, _)| f),
                        result: folder_check.map(|(_, r)| r),
                    }) {
                        Ok(resolved) => Some(resolved),
                        Err(outcome) => return outcome,
                    }
                } else {
                    None
                };
                let request = SendRequest {
                    linked: None,
                    conversation,
                    sent_by: None,
                    queued_id: None,
                    catalog_folder: checked.map(StartFolders::fingerprint),
                    retry_folders: checked.filter(|_| thread.is_some()).cloned(),
                    draft_key,
                    expected_mode,
                    expected_start: expected_start.or_else(|| {
                        (client.caller == SendCaller::Person && project.is_some()).then(|| Box::new(project_start))
                    }),
                    recheck: None,
                    thread,
                    retry,
                    origin: None,
                    project,
                    text,
                    has_quotes,
                    cwd,
                    workspace,
                    copy_limits,
                    instance,
                    mode,
                    model,
                    effort,
                    switches,
                    shares,
                    images,
                    documents,
                    secrets,
                    delegate,
                    resolved_delegate,
                    pre_saved_images: Vec::new(),
                    pre_saved_documents: Vec::new(),
                };
                self.send_from_client(client, &request, None, None, log)
            }
            _ => error_outcome(
                ErrorCode::InvalidRequest,
                "Choose a destination only when checking choices or starting a thread.",
            ),
        }
    }

    pub(super) fn resolve_draft(&mut self, key: String) -> RequestOutcome {
        use crate::store::DraftReceipt;
        let (thread, retired) = match self.record().resolve_draft(&key) {
            Ok(DraftReceipt::Sent(thread)) => (Some(thread), false),
            Ok(DraftReceipt::Unsent) => (None, false),
            Ok(DraftReceipt::Retired) => (None, true),
            Err(error) => return super::wire::error_outcome_for_request(ErrorCode::StorageError, &error, &key),
        };
        RequestOutcome {
            reply: Some(WireReply::DraftResolved { key, thread, retired }.into()),
            ..Default::default()
        }
    }

    pub(super) fn send_from_client(
        &mut self,
        client: SendClient,
        request: &SendRequest,
        attached: Option<AttachedSharePayload>,
        pre_thread_id: Option<String>,
        log: &mut Log,
    ) -> RequestOutcome {
        if !request.secrets.is_empty()
            && request
                .resolved_delegate
                .as_ref()
                .is_some_and(TurnDelegate::has_limited_member)
        {
            return error_outcome(
                ErrorCode::Refused,
                "Remove the secret before sending to a read-only delegate.",
            );
        }
        if let Err(outcome) = self.check_conversation(request, client.from_surface) {
            return outcome;
        }
        if request.conversation.is_none()
            && let Some(key) = &request.draft_key
        {
            match self.recorded().draft_settled(key) {
                Ok(true) => return error_outcome(ErrorCode::Refused, "This draft send is already settled."),
                Err(error) => return error_outcome(ErrorCode::StorageError, &error),
                Ok(false) => {}
            }
        }
        let mut client = client;
        let again;
        let request = match &request.retry {
            Some(retry) => {
                if client.caller != SendCaller::Person {
                    return error_outcome(ErrorCode::Unauthorized, "Only the person can send a message again.");
                }
                let turn = match self.recorded().retried_turn(request.thread.as_deref(), retry) {
                    Ok(turn) => turn,
                    Err(outcome) => return outcome,
                };
                if let Some(thread) = &request.thread
                    && retry.at.is_some()
                {
                    return self.schedule_retry(thread, &turn, retry, client, request, log);
                }
                let mut next = request.clone();
                if let Some(destination) = retry.move_to.as_deref() {
                    let thread = request.thread.as_deref().unwrap_or_default();
                    let mode = match self.retry_destination(thread, &turn, destination) {
                        Ok(mode) => mode,
                        Err(outcome) => return outcome,
                    };
                    next.instance = Some(destination.instance.clone());
                    next.model = Some(destination.model.clone());
                    next.mode = Some(mode);
                }
                let thread = request.thread.as_deref().unwrap_or_default();
                let sent_by = match self.recorded().sent_by(thread, retry.turn) {
                    Ok(sent_by) => sent_by,
                    Err(err) => return error_outcome(ErrorCode::StorageError, &err),
                };
                let has_quotes = match self.recorded().turn_has_quotes(thread, retry.turn) {
                    Ok(found) => found,
                    Err(err) => return error_outcome(ErrorCode::StorageError, &err),
                };
                again = SendRequest {
                    sent_by,
                    has_quotes,
                    text: turn.message,
                    pre_saved_images: turn.images,
                    pre_saved_documents: turn.documents,
                    origin: turn.origin,
                    ..next
                };
                &again
            }
            None => request,
        };
        if let Some(thread) = request.thread.as_deref() {
            let assignment = match self.recorded().read_only_thread(thread) {
                Ok(assignment) => assignment,
                Err(err) => return error_outcome(ErrorCode::StorageError, &err),
            };
            if let Some(expected) = &request.recheck
                && let Err(outcome) =
                    self.check_recheck(thread, expected, assignment.as_ref().map(|(source, _)| source))
            {
                return outcome;
            }
            if let Err(outcome) = self.check_place_for_message(thread) {
                return outcome;
            }
            if let Some((_, instance)) = &assignment {
                if client.caller == SendCaller::Thread {
                    return error_outcome(
                        ErrorCode::Unauthorized,
                        "Only the person can send a read-only child a message.",
                    );
                }
                if let Some(instance) = self.instance_config(instance)
                    && let Err(message) = crate::factory::check_limited_program(instance)
                {
                    return error_outcome(ErrorCode::Refused, message);
                }
                if request.delegate.is_some() || request.resolved_delegate.is_some() {
                    return error_outcome(
                        ErrorCode::Refused,
                        "You can’t choose a delegate in a message to a child that can only read. Send the message without one.",
                    );
                }
                if !request.images.is_empty()
                    || !request.documents.is_empty()
                    || !request.secrets.is_empty()
                    || !request.shares.is_empty()
                    || attached.is_some()
                {
                    return error_outcome(ErrorCode::Refused, "Send text only to a thread that can only read.");
                }
                client.from_surface = false;
            }
            if (request.instance.is_some()
                || request.mode.is_some()
                || request.cwd.is_some()
                || assignment.is_some()
                    && (request.model.is_some()
                        || request.effort.is_some()
                        || request.switches.as_ref().is_some_and(|asked| !asked.is_empty())))
                && let Err((code, message)) = self.check_delegate_selection(
                    thread,
                    request.instance.as_deref(),
                    request.mode.as_deref(),
                    request.cwd.as_deref(),
                    client.caller == SendCaller::Person,
                )
            {
                return error_outcome(code, &message);
            }
            if assignment.is_some()
                && let Some((turn, _)) = self.steerable_turn(thread, client.caller == SendCaller::Person)
            {
                let Some((_, session, false)) = self.limited_slot(thread) else {
                    return error_outcome(ErrorCode::Refused, "The child’s harness changed.");
                };
                return self.check_project_folders(
                    client.peer_id,
                    ProjectCheck::Steer {
                        client,
                        turn,
                        request: Box::new(request.clone()),
                        folders: self.folder_rules(session.cwd.clone()),
                    },
                );
            }
        }
        let mut outcome = self.send_client_message(client, request, attached, pre_thread_id, log);
        if request.conversation.is_some()
            && let Some(thread) = &request.thread
            && matches!(
                outcome.reply.as_ref().and_then(ReplyFrame::as_reply),
                Some(WireReply::Sent { .. } | WireReply::Queued { .. })
            )
        {
            self.keep_thread(thread);
            if client.from_surface
                && let Some(key) = &request.draft_key
            {
                outcome.reply = Some(
                    WireReply::DraftResolved {
                        retired: false,
                        key: key.clone(),
                        thread: Some(thread.clone()),
                    }
                    .into(),
                );
            }
        }
        outcome
    }

    fn check_place_for_message(&self, thread: &str) -> Result<(), RequestOutcome> {
        let storage = |err: String| error_outcome(ErrorCode::StorageError, &err);
        let record = self.recorded();
        let Some(parent) = record.task_parent(thread).map_err(storage)?.filter(|p| !p.independent) else {
            return Ok(());
        };
        self.require_place_for(thread, &parent.thread)
    }

    fn send_client_message(
        &mut self,
        client: SendClient,
        request: &SendRequest,
        attached: Option<AttachedSharePayload>,
        pre_thread_id: Option<String>,
        log: &mut Log,
    ) -> RequestOutcome {
        let mut outcome = self.send_message(SendOrigin::Client(client), request, attached, pre_thread_id, log);
        let reply = outcome.reply.as_ref().and_then(ReplyFrame::as_reply);
        if let Some(
            WireReply::Sent { thread, .. }
            | WireReply::Queued {
                thread,
                state: QueuedState::Queued,
                ..
            },
        ) = reply
        {
            outcome
                .broadcasts
                .extend(self.message_accepted(thread, client.caller, log));
            if matches!(reply, Some(WireReply::Queued { .. }))
                && client.caller == SendCaller::Person
                && !self.thread_busy(thread)
                && self.queue_needs_person(thread) == Ok(true)
            {
                self.drain_queue(
                    thread,
                    Drain::Person(request.retry_folders.as_ref()),
                    &mut outcome.broadcasts,
                    log,
                );
            }
        }
        outcome
    }

    pub(super) fn handle_watch(&self) -> RequestOutcome {
        let (working, waiting) = self.turns.current_activity(self.recorded().held_until_a_decision());
        RequestOutcome {
            reply: Some(WireReply::Activity { working, waiting }.into()),
            subscribe: Some(ACTIVITY.to_string()),
            broadcasts: Vec::new(),
        }
    }

    pub(super) fn handle_status(&self, is_person: bool) -> RequestOutcome {
        let settings_error = self.instances.settings_error().map(|err| {
            if is_person {
                err.to_string()
            } else {
                super::instances::SURFACE_SETTINGS_ERROR.to_string()
            }
        });
        let status = crowbar_protocol::lever::StatusInfo {
            lever_version: LEVER_VERSION.to_string(),
            harness_started: self.any_harness_runs(),
            harnesses: self.enabled_harness_infos(),
            free_hosted_models: self.free_hosted_models(),
            models_chosen: self.models_chosen(),
            default_mode: Some(self.default_mode()),
            new_thread: self.new_thread_start().clone(),
            last_pick: self.last_pick().clone(),
            settings_path: None,
            settings_error,
        };
        RequestOutcome {
            reply: Some(WireReply::Status(status).into()),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(crate) fn add_pending_requests(&self, threads: &mut [ThreadSummary]) -> Result<(), String> {
        let record = self.recorded();
        record.add_pending_requests(threads);
        let decisions = record.decisions(
            threads,
            self.goal_confirmations(),
            |peer| self.bridge_decision_reason(peer),
            false,
        )?;
        if decisions.is_empty() {
            return Ok(());
        }
        let mut by_thread = threads
            .iter_mut()
            .map(|row| (row.thread.as_str(), &mut row.decisions))
            .collect::<std::collections::HashMap<_, _>>();
        for decision in decisions {
            if let Some(rows) = by_thread.get_mut(decision.link.thread.as_str()) {
                rows.push(decision);
            }
        }
        Ok(())
    }

    pub(super) fn handle_list(&self, watch: bool, archived: bool, drawer: bool) -> RequestOutcome {
        let subscription = if drawer {
            DRAWER_LIST_SUBSCRIPTION
        } else {
            THREAD_LIST_SUBSCRIPTION
        };
        match self.thread_summaries(watch || archived, None) {
            Ok(mut threads) => {
                if drawer && let Err(err) = self.add_pending_requests(&mut threads) {
                    return error_outcome(ErrorCode::StorageError, &err);
                }
                RequestOutcome {
                    reply: Some(WireReply::List { threads }.into()),
                    subscribe: watch.then(|| subscription.into()),
                    broadcasts: Vec::new(),
                }
            }
            Err(err) => error_outcome(ErrorCode::StorageError, &err),
        }
    }

    /// The summaries in a thread list or a list update,
    /// with the archived threads or without them.
    pub(super) fn thread_summaries(
        &self,
        with_archived: bool,
        changed: Option<&HashSet<String>>,
    ) -> Result<Vec<ThreadSummary>, String> {
        let threads = self.recorded().threads(changed)?;
        Ok(threads
            .iter()
            .filter(|t| with_archived || !t.archived)
            .map(|t| {
                let name = self.resolve_thread_harness_name(&t.harness_instance, Some(&t.harness_name));
                let mut summary = thread_summary_wire(t, name);
                summary.titling = self.titles.is_writing(&t.id);
                summary.closing = self.closings().told(&t.id).cloned().map(Box::new);
                summary
            })
            .collect())
    }

    fn handle_resume(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        folder: Option<FolderFingerprint>,
        log: &mut Log,
    ) -> RequestOutcome {
        let meta = match self.recorded().meta(thread_id) {
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        if meta.needs_history
            && self.recorded().in_archived_project(thread_id) == Ok(false)
            && let Some(session_id) = meta.harness_session_id.as_deref().filter(|s| !s.is_empty())
        {
            let instance = self.history_instance(&meta);
            if let Err((code, msg)) =
                self.ensure_history_load_on(thread_id, session_id, &meta.cwd, instance, folder, log)
            {
                if matches!(
                    code,
                    ErrorCode::InstanceOff
                        | ErrorCode::InstanceRemoved
                        | ErrorCode::NotInstalled
                        | ErrorCode::UnsupportedVersion
                        | ErrorCode::Locked
                ) {
                    return self.resume_from_store(thread_id);
                }
                return error_outcome(code, &msg);
            }
            self.discovery.hold_resume(peer_id, thread_id);
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        self.resume_from_store(thread_id)
    }

    pub(super) fn resume_from_store(&self, thread_id: &str) -> RequestOutcome {
        match self.resume_snapshot(thread_id) {
            Ok(Some(record)) => RequestOutcome {
                reply: Some(WireReply::Resumed(Box::new(record)).into()),
                subscribe: Some(thread_id.to_string()),
                broadcasts: Vec::new(),
            },
            Ok(None) => error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
            Err(err) => error_outcome(ErrorCode::StorageError, &err),
        }
    }

    pub(super) fn open_history(
        &self,
        request: u64,
        link: crowbar_protocol::lever::HistoryLink,
        log: &mut Log,
    ) -> RequestOutcome {
        let record = self.recorded();
        let check = if link.point.is_some() {
            record
                .history_passage(&link)
                .map(|passage| (passage.is_some(), passage))
        } else {
            record.history_link_visible(&link).map(|visible| (visible, None))
        };
        let (visible, passage) = check.unwrap_or_else(|err| {
            store_failed(log, &err);
            (false, None)
        });
        self.history_source(request, visible.then_some(link.thread.as_str()), passage, log)
    }

    pub(super) fn open_goal_source(
        &self,
        query: &crowbar_protocol::lever::OpenGoalSource,
        log: &mut Log,
    ) -> RequestOutcome {
        let visible = self
            .recorded()
            .goal_source_available(query, self.goal_confirmations())
            .unwrap_or_else(|error| {
                if let ProjectError::Storage(err) = error {
                    store_failed(log, &err);
                }
                false
            });
        self.history_source(query.request, visible.then_some(query.link.thread.as_str()), None, log)
    }

    fn history_source(
        &self,
        request: u64,
        thread: Option<&str>,
        passage: Option<crowbar_protocol::lever::HistoryPassage>,
        log: &mut Log,
    ) -> RequestOutcome {
        let source = thread.and_then(|thread| {
            self.resume_snapshot(thread).unwrap_or_else(|err| {
                store_failed(log, &err);
                None
            })
        });
        RequestOutcome {
            subscribe: source.as_ref().map(|record| record.thread.clone()),
            reply: Some(
                WireReply::HistorySource {
                    request,
                    passage: source.as_ref().and(passage),
                    source: source.map(Box::new),
                }
                .into(),
            ),
            broadcasts: Vec::new(),
        }
    }

    pub(super) fn handle_open_request(&self, link: RequestLink, log: &mut Log) -> RequestOutcome {
        let record = self.recorded();
        let live = !record.being_deleted(&link.thread)
            && !record.holds_old_session(&link.thread)
            && self.closings().told(&link.thread).is_none()
            && record.pending_requests(&link.thread).iter().any(|r| r.link == link)
            && record.archived(&link.thread) == Ok(false);
        let source = if live {
            self.resume_snapshot(&link.thread).unwrap_or_else(|err| {
                store_failed(log, &err);
                None
            })
        } else {
            None
        };
        RequestOutcome {
            subscribe: source.as_ref().map(|record| record.thread.clone()),
            reply: Some(
                WireReply::RequestSource {
                    link,
                    source: source.map(Box::new),
                }
                .into(),
            ),
            broadcasts: Vec::new(),
        }
    }

    pub(super) fn handle_side_parent(&self, thread: String, log: &mut Log) -> RequestOutcome {
        let parent = if self.recorded().being_deleted(&thread) || self.recorded().archived(&thread) != Ok(false) {
            None
        } else {
            self.resume_snapshot(&thread).unwrap_or_else(|err| {
                store_failed(log, &err);
                None
            })
        };
        parent_reply(thread, parent)
    }

    pub(super) fn handle_task_parent(&self, thread: String, log: &mut Log) -> RequestOutcome {
        let parent = self.delegate_parent_snapshot(&thread).unwrap_or_else(|err| {
            store_failed(log, &err);
            None
        });
        parent_reply(thread, parent)
    }

    fn delegate_parent_snapshot(&self, child: &str) -> Result<Option<ResumedWire>, String> {
        let Some((parent, assignment)) = self.recorded().task_for_child(child)? else {
            return Ok(None);
        };
        if self.recorded().archived(child)? || self.recorded().archived(&parent)? {
            return Ok(None);
        }
        self.resume_snapshot_including(&parent, Some(&assignment.group))
    }

    pub(super) fn resume_snapshot(&self, thread_id: &str) -> Result<Option<ResumedWire>, String> {
        self.resume_snapshot_including(thread_id, None)
    }

    fn resume_snapshot_including(&self, thread_id: &str, group: Option<&str>) -> Result<Option<ResumedWire>, String> {
        let recorded = self.recorded();
        let (recent, first, newest) = recorded.resume_starts(thread_id, TURNS_READ_AT_ONCE)?;
        let Some(mut record) = self.thread_as_it_stands(thread_id, first, u64::MAX)? else {
            return Ok(None);
        };
        let name = self.resolve_thread_harness_name(&record.harness_instance, Some(&record.harness_name));
        let pending_move = record.pending_move.as_ref().map(|snap| {
            self.pending_move_wire(
                snap,
                &record.harness_instance,
                &record.harness_name,
                record.model.as_deref(),
                &record.mode,
            )
        });
        let retry = newest.and_then(|turn| recorded.offered_retry(&record, turn));
        let keep_from = record
            .turns
            .iter()
            .find(|turn| {
                let current = Some(turn.turn) == newest;
                can_change(turn, current) || current && retry.is_some()
            })
            .map(|turn| turn.turn);
        let mut part = Part::new(PART_BYTES, keep_from, newest);
        let from = keep_from.map_or(recent, |live| live.min(recent));
        let more = !record.turns.iter_mut().rev().all(|turn| {
            turn.turn >= from && {
                recorded.fill_pictures(thread_id, turn);
                part.take(turn)
            }
        }) || recorded.turn_before(thread_id, first)?.is_some();
        let turns = part.into_turns();
        let earlier_tasks = match turns.first() {
            Some(turn) if more => recorded.earlier_tasks(thread_id, turn.turn, group)?,
            _ => Vec::new(),
        };
        let part = RecordPart {
            earlier_tasks,
            current_turn: newest.filter(|number| turns.last().is_some_and(|last| last.turn > *number)),
            turns,
            seq: self.event_seq(),
            more,
        };
        let mut snapshot = resumed_thread(&record, name, pending_move, part);
        if let Some(turn) = snapshot.turns.iter_mut().rev().find(|turn| Some(turn.turn) == newest) {
            turn.retry = retry;
        }
        snapshot.suggestion = self.current_suggestion(thread_id);
        Ok(Some(snapshot))
    }

    pub(super) fn handle_read_changes(
        &self,
        thread: String,
        turn: u64,
        file: Option<u32>,
        log: &mut Log,
    ) -> RequestOutcome {
        let (files, diff) = match self.recorded().read_changes(&thread, turn, file) {
            Ok(Some(crate::store::ChangeData::Files(files))) => (Some(files), None),
            Ok(Some(crate::store::ChangeData::Diff(diff))) => (None, Some(diff)),
            Ok(None) => (None, None),
            Err(error) => {
                store_failed(log, error.message());
                (None, None)
            }
        };
        RequestOutcome {
            reply: Some(
                WireReply::Changes {
                    thread,
                    turn,
                    file,
                    files,
                    diff,
                }
                .into(),
            ),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// The turns of a thread older than `before` that the next part of its
    /// record holds.
    pub(super) fn handle_read_turns(&self, thread_id: &str, before: u64) -> RequestOutcome {
        if let Err(outcome) = self.thread_exists(thread_id) {
            return outcome;
        }
        let seq = self.event_seq();
        let newest = match self.recorded().latest_turn(thread_id) {
            Ok(newest) => newest.map(|(turn, ..)| turn),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let mut part = Part::new(PART_BYTES, None, newest);
        let mut more = false;
        let mut below = before;
        while !more {
            let last = match self.recorded().turn_before(thread_id, below) {
                Ok(Some(last)) => last,
                Ok(None) => break,
                Err(err) => return error_outcome(ErrorCode::StorageError, &err),
            };
            let first = last.saturating_sub(TURNS_READ_AT_ONCE - 1);
            let mut record = match self.thread_as_it_stands(thread_id, first, last) {
                Ok(Some(record)) => record,
                Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
                Err(err) => return error_outcome(ErrorCode::StorageError, &err),
            };
            more = !record.turns.iter_mut().rev().all(|turn| {
                self.recorded().fill_pictures(thread_id, turn);
                part.take(turn)
            });
            below = first;
        }
        RequestOutcome {
            reply: Some(
                WireReply::Turns(TurnsWire {
                    thread: thread_id.to_string(),
                    turns: part.into_turns(),
                    seq,
                    more,
                })
                .into(),
            ),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    fn thread_exists(&self, thread_id: &str) -> Result<(), RequestOutcome> {
        match self.recorded().meta(thread_id) {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(error_outcome(
                ErrorCode::NoThread,
                &format!("There is no thread {thread_id}."),
            )),
            Err(err) => Err(error_outcome(ErrorCode::StorageError, &err)),
        }
    }

    /// A slice of one text of a turn, whole as the record holds it.
    pub(super) fn handle_read_text(
        &self,
        thread_id: &str,
        turn: u64,
        name: TextName<'_>,
        offset: u64,
    ) -> RequestOutcome {
        let record = match self.thread_as_it_stands(thread_id, turn, turn) {
            Ok(Some(record)) => record,
            Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let Some(turn_record) = record.turns.iter().find(|t| t.turn == turn) else {
            return error_outcome(
                ErrorCode::InvalidRequest,
                &format!("Thread {thread_id} has no turn {turn}."),
            );
        };
        let whole = turn_wire(turn_record);
        let Some(text) = whole.text(name) else {
            return error_outcome(ErrorCode::InvalidRequest, "That turn has no such text.");
        };
        let Some(slice) = slice_from(text, offset) else {
            return error_outcome(
                ErrorCode::InvalidRequest,
                "Expected offset to be within the text and at the start of a character.",
            );
        };
        RequestOutcome {
            reply: Some(
                WireReply::Text(TextSliceWire {
                    thread: thread_id.to_string(),
                    turn,
                    text: name.text,
                    act: name.act.map(str::to_string),
                    thought: name.thought.map(str::to_string),
                    subagent: name.subagent.map(str::to_string),
                    index: name.index,
                    offset,
                    bytes: text.len() as u64,
                    slice: slice.to_string(),
                })
                .into(),
            ),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// A thread's record with what works and waits now: whether it works,
    /// and the Share cards that wait on its turns.
    fn thread_as_it_stands(&self, thread_id: &str, first: u64, last: u64) -> Result<Option<ThreadRecord>, String> {
        let Some(mut record) = self.recorded().thread_turns(thread_id, first, last)? else {
            return Ok(None);
        };
        let deleting = self.recorded().being_deleted(thread_id);
        for turn in &mut record.turns {
            for sub in &mut turn.subagents {
                if sub.state == SubagentState::Working && !deleting && !self.request_from_thread() {
                    sub.controls = self.live_subagent_controls(thread_id, &sub.id);
                }
            }
            for request in &mut turn.requests {
                if let Some(choice) = &mut request.choice {
                    choice.readable = self.recorded().request_readable(thread_id, turn.turn, &request.id);
                }
            }
            if deleting || self.turns.comparing_turn(thread_id, turn.turn) {
                turn.changes = None;
            }
            turn.notes.extend(self.notes_of_copies(thread_id, turn.turn));
            for act in &mut turn.acts {
                if matches!(
                    act.state,
                    crowbar_protocol::lever::ActState::Pending | crowbar_protocol::lever::ActState::Working
                ) && !crate::mcp::private_tool_detail(&act.kind, &act.title)
                    && !crate::mcp::unnamed_act(&act.kind, &act.title)
                    && crate::fulcrum::share_tool_kind(&act.title).is_none()
                    && let Some(live) = self.turns.live_act_output(thread_id, &act.id)
                {
                    match act.detail.as_mut() {
                        Some(existing) if !existing.is_empty() => {
                            if !existing.ends_with(live) {
                                existing.push('\n');
                                existing.push_str(live);
                            }
                        }
                        _ => act.detail = Some(live.to_string()),
                    }
                }
            }
        }
        record.working = self.turns.has_work_beside_a_turn(thread_id)
            || record.turns.iter().any(|turn| {
                turn.state == TurnState::Working || turn.subagents.iter().any(|sub| sub.state == SubagentState::Working)
            });
        if !self.request_from_thread() {
            for request in record.turns.iter_mut().flat_map(|turn| &mut turn.requests) {
                if matches!(
                    request.kind.as_str(),
                    crate::mcp::TOOL_REQUEST_THREAD | crate::mcp::TOOL_KEEP_NOTE
                ) && let Some(waiting) = self.recorded().waiting_request(&request.id)
                {
                    request.choice.clone_from(&waiting.record.choice);
                    request.note.clone_from(&waiting.record.note);
                }
                if crate::mcp::private_tool_detail(&request.kind, &request.title)
                    && let Some(waiting) = self.recorded().waiting_request(&request.id)
                {
                    request.detail.clone_from(&waiting.record.detail);
                    request.secret.clone_from(&waiting.record.secret);
                }
            }
        }
        let mut waiting_shares: Vec<_> = self
            .turns
            .shares()
            .waiting_shares()
            .filter(|w| w.thread_id == thread_id)
            .collect();
        waiting_shares.sort_by(|a, b| a.id.cmp(&b.id));
        for waiting in waiting_shares {
            if let Some(turn) = record.turns.iter_mut().find(|t| t.turn == waiting.turn) {
                turn.share_requests.push(waiting.record.clone());
            }
        }
        Ok(Some(record))
    }

    fn check_send_mode_kind(&self, instance_id: &str, mode: Option<&str>) -> Result<(), RequestOutcome> {
        if let Some(mode) = mode
            && self
                .instance_config(instance_id)
                .is_some_and(|instance| instance.enabled)
        {
            self.check_mode_kind(Some(instance_id), mode)?;
        }
        Ok(())
    }

    fn plan_send_target(
        &mut self,
        origin: SendOrigin<'_>,
        request: &SendRequest,
        parsed: &ParsedSend<'_>,
        queued_share: Option<AttachedSharePayload>,
        pre_thread_id: Option<String>,
        log: &mut Log,
    ) -> Result<SendPlan, RequestOutcome> {
        let Some(tid) = parsed.requested_thread else {
            let project = self.checked_start_for_send(request)?;
            let instance_id = parsed
                .requested_instance
                .or(project.instance.as_deref())
                .map(str::to_string)
                .or_else(|| self.default_instance_id())
                .ok_or_else(|| error_outcome(ErrorCode::NoHarness, "No harness is available."))?;
            self.check_send_mode_kind(&instance_id, parsed.requested_mode)?;
            let inst = self.resolve_send_instance(&instance_id, false, None)?;
            if let (Some(cwd), Some(folder)) = (parsed.requested_cwd, request.catalog_folder) {
                self.select_catalog_folder(&instance_id, cwd, folder);
            }
            let cwd = parsed.requested_cwd.map_or_else(default_cwd, str::to_string);
            let FirstChoices {
                model: desired_model,
                effort: desired_effort,
                effort_required,
                switches,
                mode,
                project_baseline,
                model_gave_way,
            } = self.first_choices(
                &instance_id,
                &cwd,
                &project,
                StartRequest::Send(Wanted {
                    mode: request.mode.as_deref(),
                    model: request.model.as_deref(),
                    effort: request.effort.as_deref(),
                    switches: request.switches.as_ref(),
                }),
            )?;
            let tid = pre_thread_id.unwrap_or_else(|| format!("t-{}", sys::random_hex(6)));
            let desired_effort = match origin {
                SendOrigin::Launch { record, .. } => record.receipt.effort.clone(),
                _ => desired_effort,
            };
            let switches = match origin {
                SendOrigin::Launch { record, .. } => record.switches.clone(),
                _ => switches,
            };
            let effort_changed = desired_effort.is_some() && !matches!(origin, SendOrigin::Launch { .. });
            return Ok(SendPlan::New(Box::new(SendTarget {
                recovery: None,
                thread_id: tid,
                instance_id,
                harness_name: inst.name,
                cwd,
                existing_session_id: None,
                desired_model,
                desired_effort,
                effort_required,
                switches,
                mode,
                project_baseline,
                new_thread: true,
                mode_changed: false,
                effort_changed,
                needs_handoff: false,
                handoff_kind: None,
                handoff_from_harness: None,
                move_commit: None,
                pre_turn_broadcasts: Vec::new(),
                woken: None,
                model_gave_way,
            })));
        };

        if self.updating_review(tid) {
            return Err(error_outcome(
                ErrorCode::Working,
                "Lever is updating this reviewer’s copy. Send the message after the update finishes.",
            ));
        }
        if self.ending_process_group(tid) {
            return Err(error_outcome(
                ErrorCode::Working,
                "This thread is still stopping. Send the message once it stops.",
            ));
        }
        if self.recorded().stop_pending(Some(tid)) {
            return Err(error_outcome(
                ErrorCode::StorageError,
                "Lever is still saving the Stop. Try again once it is saved.",
            ));
        }
        if let Err(error) = self.recorded().check_kept_copy(tid) {
            return Err(error_outcome(error.code(), error.message()));
        }
        let mut meta = match self.recorded().meta(tid) {
            Ok(Some(meta)) => meta,
            Ok(None) => {
                return Err(error_outcome(
                    ErrorCode::NoThread,
                    &format!("There is no thread {tid}."),
                ));
            }
            Err(err) => return Err(error_outcome(ErrorCode::StorageError, &err)),
        };

        match self.recorded().archived(tid) {
            Ok(true) => {
                return Err(error_outcome(
                    ErrorCode::Refused,
                    "Restore this thread before sending a message.",
                ));
            }
            Ok(false) => {}
            Err(err) => return Err(error_outcome(ErrorCode::StorageError, &err)),
        }
        if parsed.requested_mode.is_none()
            && let Some(link) = self
                .recorded()
                .held_link(tid)
                .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?
            && let Some(mode) = self.keep_side_mode(&link, &self.troubles_above(&link))?
        {
            meta.mode = mode;
        }
        let retry_move = request.retry.as_ref().is_some_and(|retry| retry.move_to.is_some());
        conversation::check_access(
            request,
            if retry_move {
                &meta.mode
            } else {
                parsed.requested_mode.unwrap_or(&meta.mode)
            },
        )?;
        let instance_id = parsed.requested_instance.unwrap_or(&meta.harness_instance).to_string();
        let requested_different_target = meta.harness_instance != instance_id;
        let running = self.turns.harness_turn_to_take_over(tid);
        let arriving = self.starting_own_turn(tid);
        let woken = running.filter(|&turn| {
            !arriving
                && matches!(origin, SendOrigin::Client(_))
                && request.conversation.as_ref().is_none_or(|send| send.goal.is_none())
                && matches!(
                    self.recorded().goal_turn(tid, turn),
                    Ok(crate::store::GoalTurn::Unscoped)
                )
        });
        let busy = if woken.is_some() {
            self.session_change_pending(tid)
        } else {
            meta.working_turn.is_some() || self.thread_busy(tid)
        };
        if busy
            && parsed.private.is_some()
            && meta.mode == CONFIGURED_ACCESS
            && let Some(active) = self.turns.working_turn(tid)
            && !matches!(
                active.dispatch,
                TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
            )
            && let Some(initial) = &active.access
            && AccessMode::parse(initial).is_some()
        {
            meta.mode.clone_from(initial);
        }
        let steer_pending = !self.turns.has_working_turn(tid) && self.turns.has_pending_steer(tid);
        if requested_different_target
            && (busy
                || self.recorded().session_at_work(tid)
                || (matches!(origin, SendOrigin::Client(_)) && steer_pending))
        {
            return Err(error_outcome(
                ErrorCode::Working,
                "This thread is already working on a turn.",
            ));
        }
        let for_existing = parsed.requested_instance.is_none();
        let recorded_name = for_existing.then_some(meta.harness_name.as_str());
        let first_queued = if matches!(origin, SendOrigin::Client(_)) {
            self.check_send_mode_kind(&instance_id, parsed.requested_mode)?;
            self.recorded()
                .next_queued(tid)
                .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?
        } else {
            None
        };
        let queue_first = matches!(origin, SendOrigin::Client(_))
            && (first_queued.is_some() || steer_pending || self.recorded().task_pending(tid));
        let steer = if busy
            && !queue_first
            && let SendOrigin::Client(client) = origin
            && woken.is_none()
            && request.conversation.as_ref().is_none_or(|c| c.key.is_none())
            && request.resolved_delegate.is_none()
            && !self.thread_control_requested(tid, &instance_id, parsed.text)
        {
            self.steerable_turn(tid, client.caller == SendCaller::Person)
                .map(|(turn, session)| (client, turn, session))
        } else {
            None
        };
        let purpose = if steer.is_some() {
            InstanceUse::ActiveTurn
        } else {
            InstanceUse::Send
        };
        let inst = self.resolve_instance(&instance_id, for_existing, recorded_name, purpose)?;
        if request.linked.is_some()
            && (busy
                || steer_pending
                || woken.is_some()
                || first_queued.is_some()
                || self.recorded().task_pending(tid)
                || meta.needs_history
                || meta.has_pending_move())
        {
            return Err(error_outcome(
                ErrorCode::Working,
                "Wait for the current work to finish, then open the thread again.",
            ));
        }
        let outside_home = meta.cwd != default_cwd();
        let shared_copy = if matches!(origin, SendOrigin::Client(_)) {
            self.recorded()
                .shared_copy(tid)
                .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?
        } else {
            None
        };
        if let Some(folder) = request.catalog_folder {
            self.select_session_folder(tid, &instance_id, &meta.cwd, folder, log)
                .map_err(|(code, message)| error_outcome(code, &message))?;
        } else if let SendOrigin::Client(client) = origin
            && (request.conversation.is_some()
                || !busy
                || shared_copy.is_some()
                || self.recorded().holds_old_session(tid))
            && queued_share.is_none()
            && (outside_home || first_queued.is_some() || self.has_project_capabilities())
        {
            let reserved = self
                .recorded()
                .reserved_project_folders()
                .map_err(|error| error_outcome(error.code(), error.message()))?;
            if self.catalog_needs_folder(&reserved)
                || first_queued.is_some()
                    && self
                        .recorded()
                        .has_checked_queue(tid)
                        .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?
            {
                return Err(self.check_project_folders(
                    client.peer_id,
                    ProjectCheck::Destination {
                        client,
                        request: Box::new(DirectoryRequest::Send(Box::new(request.clone()))),
                        cwd: meta.cwd,
                        reserved,
                    },
                ));
            }
        }
        if shared_copy == Some(crate::store::SharedCopy::Inherited) {
            self.check_copy_harness(request.copy_limits.as_ref(), &instance_id)?;
        }
        if retry_move
            && self
                .model_catalog(&instance_id, &self.models_dir(&instance_id, Some(&meta.cwd)))
                .is_none()
        {
            return Err(error_outcome(
                ErrorCode::Refused,
                "Check the Models available in this folder before moving the thread.",
            ));
        }
        let waited = matches!(origin, SendOrigin::Queued { .. });
        if let Some(m) = parsed.requested_mode.filter(|_| !waited) {
            self.check_mode(Some(&instance_id), Some(&meta.cwd), m)?;
        }

        let session_inst = meta.session_owner();
        let is_cross_instance_move = session_inst != instance_id;
        let old_ck = self.effective_session_continuation_key(&meta);
        let new_ck = self.continuation_key_for_instance(&instance_id);
        let shared_continuation_key = old_ck.is_some() && old_ck == new_ck;
        let had_needs_history = meta.needs_history;
        let base_mode = meta.mode_for_move();
        let moving_access = requested_different_target
            && is_cross_instance_move
            && if crate::factory::is_auto(base_mode) {
                let modes = self.model_catalog(&instance_id, &self.models_dir(&instance_id, Some(&meta.cwd)));
                self.auto_unavailable(&instance_id, &meta.cwd, parsed.requested_model)
                    .is_some()
                    || self
                        .reconcile_mode_for_target(base_mode, &instance_id, modes.map(|c| c.modes.as_slice()))
                        .1
            } else {
                inst.kind.configured_access() || self.configured_access(&meta.harness_instance)
            };
        let received_without_access =
            meta.mode == CHOOSE_ACCESS && meta.effective_handoff_kind() == Some(HandoffKind::Paired);
        let needs_mode = moving_access
            || received_without_access
            || !requested_different_target
                && (meta.mode == CHOOSE_ACCESS
                    || inst.kind.configured_access() && AccessMode::parse(&meta.mode).is_none());
        if received_without_access && !origin.can_choose_access() || needs_mode && parsed.requested_mode.is_none() {
            return Err(error_outcome(ErrorCode::InvalidMode, CHOOSE_FIRST));
        }

        let moves_tasks = is_cross_instance_move
            && self
                .recorded()
                .needs_parent_handoff(tid)
                .map_err(|e| error_outcome(ErrorCode::StorageError, &e))?;
        if moves_tasks
            && (!origin.can_choose_access() || !super::sides::known(parsed.requested_mode.unwrap_or(base_mode)))
        {
            return Err(error_outcome(
                ErrorCode::Refused,
                super::delegation::move_access_refusal(&meta),
            ));
        }

        if let SendOrigin::Client(client) = origin
            && meta.needs_history
            && let Some(session_id) = meta.harness_session_id.as_deref().filter(|s| !s.is_empty())
        {
            let source = if is_cross_instance_move && !shared_continuation_key {
                let old_recorded_name = meta
                    .pending_move
                    .as_ref()
                    .and_then(|p| p.harness_name.as_deref())
                    .or(Some(&meta.harness_name));
                if self.resolve_session_instance(session_inst, old_recorded_name).is_err() {
                    let old_name = self.resolve_thread_harness_name(session_inst, old_recorded_name);
                    return Err(error_outcome(
                        ErrorCode::NeedsHistory,
                        &format!("Turn {old_name} back on to load this thread's history before moving it."),
                    ));
                }
                session_inst
            } else {
                &instance_id
            };
            let mut pending = request.clone();
            pending.retry_folders = None;
            self.ensure_history_load_on(tid, session_id, &meta.cwd, source, pending.catalog_folder.take(), log)
                .map_err(|(code, msg)| error_outcome(code, &msg))?;
            self.discovery.hold_send(client, tid, pending);
            return Err(RequestOutcome::default());
        }

        if meta.needs_history && meta.needs_handoff {
            return Err(error_outcome(
                ErrorCode::NeedsHistory,
                "Open this thread to import its history before continuing in the recovered folder.",
            ));
        }
        let catalog_folder = outside_home.then(|| {
            request
                .catalog_folder
                .or_else(|| self.session_catalog_folder(tid))
                .map_or(QueuedFolder::Unchecked, QueuedFolder::Checked)
        });
        let wanted = Wanted {
            mode: parsed.requested_mode,
            model: parsed.requested_model,
            effort: parsed.requested_effort,
            switches: Some(parsed.requested_switches),
        };
        if request.retry.is_some()
            && (busy || steer_pending || self.turns.has_work_beside_a_turn(tid) || self.recorded().task_pending(tid))
        {
            return Err(error_outcome(
                ErrorCode::Working,
                "Wait for this thread's work to finish, then try again.",
            ));
        }
        if !origin.is_person_message() && self.turns_on_a_switch(&instance_id, parsed.text) {
            return Err(error_outcome(ErrorCode::Unauthorized, PERSON_SWITCHES));
        }
        if let SendOrigin::Client(client) = origin
            && request.retry.is_none()
            && queue_first
        {
            if !busy
                && client.caller == SendCaller::Person
                && first_queued.is_some_and(|(_, next)| !next.from_person)
                && (moves_tasks
                    || requested_different_target && parsed.requested_mode.is_some() && inst.kind.configured_access()
                    || self
                        .needs_access_choice(tid, &meta, &instance_id)
                        .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?)
            {
                let reason = if is_cross_instance_move {
                    "A message from another thread is first in line. Remove it or choose the original harness."
                } else {
                    "A message from another thread is first in line. Remove it before confirming access."
                };
                return Err(error_outcome(ErrorCode::Refused, reason));
            }
            if requested_different_target {
                if self.any_free_models_stale_for(&instance_id) {
                    return Err(error_outcome(
                        ErrorCode::Working,
                        "Lever is restarting the harness after its settings changed; try again when active turns finish.",
                    ));
                }
                if self.offers_no_model(&instance_id, &meta.cwd) {
                    return Err(self.no_model(&instance_id));
                }
                if let Some(model) = parsed.requested_model
                    && let Err(outcome) = self.check_cached_model(&instance_id, &meta.cwd, model)
                {
                    return Err(outcome);
                }
                let desired_model =
                    if meta.has_pending_move() && meta.session_instance.as_deref() == Some(instance_id.as_str()) {
                        parsed
                            .requested_model
                            .map(str::to_string)
                            .or_else(|| meta.pending_move.as_ref().and_then(|p| p.model.clone()))
                            .or_else(|| self.model_for_message(&instance_id, &meta.cwd, None, None))
                    } else {
                        self.model_for_message(&instance_id, &meta.cwd, parsed.requested_model, None)
                    };
                if let Some(effort) = parsed.requested_effort
                    && let Err(outcome) =
                        self.check_effort(Some(&instance_id), &meta.cwd, desired_model.as_deref(), effort)
                {
                    return Err(outcome);
                }
                self.check_switches(
                    Some(&instance_id),
                    &meta.cwd,
                    desired_model.as_deref(),
                    &meta.switches,
                    parsed.requested_switches,
                )?;
                if !request.images.is_empty()
                    && let Err(err) = crate::attachments::prepare_send_images(&request.images)
                {
                    return Err(error_outcome(ErrorCode::InvalidRequest, &err));
                }
                if !request.documents.is_empty()
                    && let Err(err) = crate::attachments::prepare_send_documents(&request.documents)
                {
                    return Err(error_outcome(ErrorCode::InvalidRequest, &err));
                }
                if !inst.sensitive_env.is_empty() {
                    match self.resolve_harness_config(&instance_id) {
                        Ok(_) => {}
                        Err(crate::keyring::KeyringError::Locked(msg)) => {
                            self.request_keyring_probe();
                            return Err(error_outcome(ErrorCode::Locked, &msg));
                        }
                        Err(crate::keyring::KeyringError::Failed(msg)) => {
                            return Err(error_outcome(ErrorCode::KeyringError, &msg));
                        }
                    }
                }
                let pre_attached_for_queue = if let Some(pre) = queued_share {
                    Some(pre)
                } else if client.from_surface && !parsed.shares.is_empty() {
                    self.validate_send_shares(&parsed.shares, false)?;
                    if parsed
                        .shares
                        .iter()
                        .any(|s| crowbar_protocol::lever::share_kind_is_use(&s.kind) && s.scope == "once")
                    {
                        return Err(error_outcome(
                            ErrorCode::Working,
                            "Wait for the current turn to finish before sharing use for the next turn, or allow use for this thread.",
                        ));
                    }
                    match self.prepare_attached_shares(tid, &parsed.shares, &request.secrets) {
                        Ok(super::shares::PreparedAttachedShares::Ready(attached)) => Some(attached),
                        Ok(super::shares::PreparedAttachedShares::NeedsVisuals {
                            pre_attached,
                            visual_shares,
                        }) => {
                            return Err(self.start_send_visual_captures(
                                client,
                                request.clone(),
                                tid.to_string(),
                                pre_attached,
                                visual_shares,
                            ));
                        }
                        Err(outcome) => return Err(outcome),
                    }
                } else {
                    None
                };
                let transition = self.apply_target_instance_transition(
                    super::catalog::TargetTransition {
                        thread_id: tid,
                        meta: &meta,
                        instance_id: &instance_id,
                        target_name: &inst.name,
                        model: desired_model.as_deref(),
                        requested_mode: parsed.requested_mode,
                        expected_mode: parsed.expected_mode,
                        private: parsed.private,
                        requested_effort: parsed.requested_effort,
                        known_modes: None,
                    },
                    log,
                )?;
                let (updated_meta, pre_broadcast, message) = match transition {
                    Some(t) => {
                        self.update_last_pick(
                            Some(&instance_id),
                            t.meta.model.as_deref(),
                            Some(t.effective_effort.as_deref()),
                            log,
                        );
                        (t.meta, Some(t.broadcast), t.message)
                    }
                    None => (meta, None, None),
                };
                let mut outcome = self.queue_message(
                    client,
                    message,
                    PendingTurnInput {
                        request,
                        catalog_folder,
                        thread_id: tid,
                        meta: &updated_meta,
                        text: parsed.text,
                        shares: &parsed.shares,
                        pre_attached: pre_attached_for_queue,
                        wanted: Wanted {
                            mode: parsed.requested_mode,
                            model: None,
                            effort: None,
                            switches: None,
                        },
                    },
                    log,
                );
                if let Some(bc) = pre_broadcast {
                    let mut switches = updated_meta.switches.clone();
                    switches.extend(parsed.requested_switches.clone());
                    let mut all = vec![bc];
                    all.extend(self.save_switches(tid, &switches, log));
                    all.extend(outcome.broadcasts);
                    outcome.broadcasts = all;
                }
                return Err(outcome);
            }
            return Err(self.queue_message(
                client,
                None,
                PendingTurnInput {
                    request,
                    catalog_folder,
                    thread_id: tid,
                    meta: &meta,
                    text: parsed.text,
                    shares: &parsed.shares,
                    pre_attached: queued_share,
                    wanted,
                },
                log,
            ));
        }
        if busy {
            if let Some((client, turn, session_id)) = steer {
                return Err(self.steer_into_turn(
                    client,
                    turn,
                    &session_id,
                    PendingTurnInput {
                        request,
                        catalog_folder,
                        thread_id: tid,
                        meta: &meta,
                        text: parsed.text,
                        shares: &parsed.shares,
                        pre_attached: queued_share,
                        wanted,
                    },
                    log,
                ));
            }
            if let SendOrigin::Client(client) = origin
                && woken.is_none()
                && (self.queueable_turn(tid) || (running.is_some() || arriving) && !self.session_change_pending(tid))
            {
                return Err(self.queue_message(
                    client,
                    None,
                    PendingTurnInput {
                        request,
                        catalog_folder,
                        thread_id: tid,
                        meta: &meta,
                        text: parsed.text,
                        shares: &parsed.shares,
                        pre_attached: queued_share,
                        wanted,
                    },
                    log,
                ));
            }
            return Err(error_outcome(
                ErrorCode::Working,
                "This thread is already working on a turn.",
            ));
        }
        if is_cross_instance_move && self.recorded().session_at_work(tid) {
            return Err(error_outcome(
                ErrorCode::Working,
                "This thread is already working on a turn.",
            ));
        }
        if self.subagent_request_holds_prompt(tid) {
            return Err(error_outcome(
                ErrorCode::SubagentAsks,
                "A subagent of this thread waits for your answer. Answer its request, or stop the thread, first.",
            ));
        }

        let desired_model = if requested_different_target {
            if meta.has_pending_move() && meta.session_instance.as_deref() == Some(instance_id.as_str()) {
                parsed
                    .requested_model
                    .map(str::to_string)
                    .or_else(|| meta.pending_move.as_ref().and_then(|p| p.model.clone()))
                    .or_else(|| self.model_for_message(&instance_id, &meta.cwd, None, None))
            } else {
                self.model_for_message(&instance_id, &meta.cwd, parsed.requested_model, None)
            }
        } else {
            self.model_for_message(&instance_id, &meta.cwd, parsed.requested_model, meta.model.clone())
        };

        Ok(SendPlan::Existing(Box::new(ExistingSendPlan {
            thread_id: tid.to_string(),
            instance_id,
            inst,
            desired_model,
            meta,
            requested_different_target,
            shared_continuation_key,
            old_ck,
            had_needs_history,
            woken,
        })))
    }

    fn apply_send_target<'a>(
        &mut self,
        plan: SendPlan,
        parsed: &ParsedSend<'a>,
        log: &mut Log,
    ) -> Result<(SendTarget, Option<PrivateMessage<'a>>), RequestOutcome> {
        let ExistingSendPlan {
            thread_id,
            instance_id,
            inst,
            desired_model,
            mut meta,
            requested_different_target,
            shared_continuation_key,
            old_ck,
            had_needs_history,
            woken,
        } = match plan {
            SendPlan::New(target) => return Ok((*target, None)),
            SendPlan::Existing(plan) => *plan,
        };
        let tid = thread_id.as_str();

        let another_model = parsed
            .requested_model
            .is_some_and(|model| meta.model.as_deref() != Some(model));
        let mut pre_turn_broadcasts = Vec::new();
        let mut message = None;
        if requested_different_target
            && let Some(transition) = self.apply_target_instance_transition(
                super::catalog::TargetTransition {
                    thread_id: tid,
                    meta: &meta,
                    instance_id: &instance_id,
                    target_name: &inst.name,
                    model: desired_model.as_deref(),
                    requested_mode: parsed.requested_mode,
                    expected_mode: parsed.expected_mode,
                    private: parsed.private,
                    requested_effort: parsed.requested_effort,
                    known_modes: None,
                },
                log,
            )?
        {
            meta = transition.meta;
            message = transition.message;
            pre_turn_broadcasts.push(transition.broadcast);
        }
        let mut switches = if another_model {
            turned_off(&meta.switches)
        } else {
            meta.switches.clone()
        };
        switches.extend(parsed.requested_switches.clone());

        let mode_changed = parsed
            .requested_mode
            .is_some_and(|m| m != meta.mode || self.configured_access(&instance_id));
        let effort_changed = parsed
            .requested_effort
            .is_some_and(|e| meta.effort.as_deref() != Some(e));
        let model = self.model_for_message(&instance_id, &meta.cwd, parsed.requested_model, meta.model.clone());
        let effort = parsed.requested_effort.map(str::to_string).or(meta.effort.clone());
        let mode = parsed.requested_mode.map(str::to_string).unwrap_or(meta.mode.clone());

        let handoff_kind = meta.effective_handoff_kind();
        let (move_commit, existing_session_id) = if let Some(from_id) =
            meta.session_instance.as_deref().filter(|s| *s != instance_id.as_str())
        {
            if !requested_different_target {
                self.check_goal_move_source(tid, &meta, log)?;
            }
            let old_sid = meta.harness_session_id.clone().filter(|s| !s.is_empty());
            let shared_resume =
                shared_continuation_key && old_sid.is_some() && matches!(handoff_kind, None | Some(HandoffKind::Tasks));
            let from_cfg = self.instance_config(from_id);
            let snap = meta.pending_move.as_ref();
            let from_harness_name = snap
                .and_then(|p| p.harness_name.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| self.resolve_thread_harness_name(from_id, None));
            let from_kind = snap.and_then(|p| p.kind).or_else(|| from_cfg.map(|c| c.kind));
            let from_accent = snap
                .and_then(|p| p.accent.clone())
                .or_else(|| from_cfg.map(|c| c.accent.clone()).filter(|s| !s.is_empty()));
            let from_model = snap.and_then(|p| p.model.clone());
            let mode_changed_to = snap
                .is_some_and(|p| p.mode_tightened && parsed.requested_mode.is_none())
                .then(|| mode.clone());
            let commit = PendingMoveCommit {
                from_instance: from_id.to_string(),
                from_harness_name,
                from_kind,
                from_accent,
                from_model,
                to_instance: instance_id.clone(),
                to_harness_name: inst.name.clone(),
                to_kind: Some(inst.kind),
                to_accent: (!inst.accent.is_empty()).then(|| inst.accent.clone()),
                to_model: model.clone(),
                old_session_id: old_sid.clone(),
                old_continuation_key: old_ck,
                mode_changed_to,
                shared_resume,
                retried_fresh: false,
                committed: false,
                had_needs_history,
                confirmed_access: None,
                ready_session: None,
            };
            let sess = if shared_resume { old_sid } else { None };
            (Some(commit), sess)
        } else {
            (None, meta.harness_session_id)
        };

        let target = SendTarget {
            recovery: None,
            thread_id,
            instance_id,
            harness_name: inst.name,
            cwd: meta.cwd,
            existing_session_id,
            desired_model: model,
            desired_effort: effort,
            effort_required: false,
            switches,
            mode,
            project_baseline: None,
            new_thread: false,
            mode_changed,
            effort_changed,
            needs_handoff: meta.needs_handoff,
            handoff_kind,
            handoff_from_harness: meta.handoff_from_harness,
            move_commit,
            pre_turn_broadcasts,
            woken,
            model_gave_way: false,
        };
        Ok((target, message))
    }

    pub(super) fn send_to_thread(
        &mut self,
        client: SendClient,
        request: &SendRequest,
        delivery: Delivery,
        permit: &ThreadPermit,
        meta: &ThreadMeta,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(thread_id) = request.thread.as_deref() else {
            return error_outcome(ErrorCode::NoThread, "Choose a destination thread.");
        };
        if meta.working_turn.is_none() {
            if delivery == Delivery::Steer || !self.free_for_thread_message(thread_id) {
                return error_outcome(ErrorCode::Working, "The destination changed before the send.");
            }
            return self.send_message(
                SendOrigin::Action {
                    permit,
                    peer: Some(client.peer_id),
                },
                request,
                None,
                None,
                log,
            );
        }
        let input = PendingTurnInput {
            request,
            catalog_folder: request.catalog_folder.map(QueuedFolder::Checked),
            thread_id,
            meta,
            text: &request.text,
            shares: &[],
            pre_attached: None,
            wanted: Wanted {
                mode: None,
                model: None,
                effort: None,
                switches: None,
            },
        };
        let mut permit = permit.clone();
        let outcome = if delivery != Delivery::Queue
            && let Some((turn, session)) = self.steerable_turn(thread_id, false)
        {
            self.steer_into_turn(client, turn, &session, input, log)
        } else if delivery != Delivery::Steer && self.queueable_turn(thread_id) {
            if !permit.bind_queue(self) {
                return error_outcome(
                    ErrorCode::Refused,
                    "The calling turn or session changed. The message was not queued.",
                );
            }
            self.queue_message(client, None, input, log)
        } else {
            return error_outcome(ErrorCode::Working, "The active turn cannot take this message.");
        };
        let id = match outcome.reply.as_ref().and_then(ReplyFrame::as_reply) {
            Some(WireReply::Queued { queued, .. }) => Some(queued.clone()),
            None if outcome.reply.is_none() => self
                .turns
                .pending_steers()
                .find(|steer| steer.peer_id == Some(client.peer_id) && steer.thread_id == thread_id)
                .map(|steer| steer.queued.id.clone()),
            _ => None,
        };
        if let Some(id) = id {
            self.turns.keep_delivery(
                id,
                Box::new(ThreadDelivery {
                    permit,
                    check: Default::default(),
                    peer: None,
                }),
            );
        }
        outcome
    }

    fn send_message(
        &mut self,
        origin: SendOrigin<'_>,
        request: &SendRequest,
        queued_share: Option<AttachedSharePayload>,
        pre_thread_id: Option<String>,
        log: &mut Log,
    ) -> RequestOutcome {
        let prepared = match self.prepare_turn(origin, request, queued_share, pre_thread_id, log) {
            Ok(prepared) => prepared,
            Err(outcome) => return outcome,
        };
        match self.record_turn(prepared, None, log) {
            Ok(recorded) => self.launch_recorded_turn(recorded, log),
            Err(outcome) => outcome,
        }
    }

    fn prepare_turn<'a>(
        &mut self,
        origin: SendOrigin<'a>,
        request: &'a SendRequest,
        queued_share: Option<AttachedSharePayload>,
        pre_thread_id: Option<String>,
        log: &mut Log,
    ) -> Result<PreparedTurn<'a>, RequestOutcome> {
        let parsed = ParsedSend::of(request);
        if parsed.requested_mode.is_some()
            && !origin.can_choose_access()
            && !matches!(origin, SendOrigin::Action { .. } | SendOrigin::Queued { .. })
        {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                "Only the person can choose a thread's access.",
            ));
        }

        // Refuse new turns while the previous turn's ending is still unsaved in SQLite.
        self.record().save_endings();
        if let Some(tid) = parsed.requested_thread
            && self.recorded().end_unsaved(tid)
        {
            return Err(error_outcome(
                ErrorCode::StorageError,
                "Lever is still saving how this thread's last turn ended.",
            ));
        }

        if let Some(thread) = parsed.requested_thread {
            self.require_unpaused(thread, None)?;
        }
        let parked_assignment = match (parsed.requested_thread, origin) {
            (Some(thread), SendOrigin::PrivateInput { source, .. }) => self.recorded().input_assignment(thread, source),
            (Some(thread), SendOrigin::Wait(wait)) => self.recorded().parked_assignment(thread, None, Some(&wait.id)),
            (Some(thread), SendOrigin::Queued { .. }) => {
                self.recorded()
                    .parked_assignment(thread, request.queued_id.as_deref(), None)
            }
            _ => Ok(None),
        }
        .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?;
        let plan = self.plan_send_target(origin, request, &parsed, queued_share.clone(), pre_thread_id, log)?;
        if self.any_free_models_stale_for(plan.instance_id()) {
            return Err(error_outcome(
                ErrorCode::Working,
                "Lever is restarting the harness after its settings changed; try again when active turns finish.",
            ));
        }
        if self.offers_no_model(plan.instance_id(), plan.cwd()) {
            return Err(self.no_model(plan.instance_id()));
        }
        if (plan.new_thread() || parsed.requested_instance.is_some())
            && let Some(model) = parsed.requested_model
        {
            self.check_cached_model(plan.instance_id(), plan.cwd(), model)?;
        }
        if let Some(effort) = parsed.requested_effort {
            self.check_effort(Some(plan.instance_id()), plan.cwd(), plan.desired_model(), effort)?;
        }
        if let SendPlan::Existing(existing) = &plan {
            self.check_switches(
                Some(plan.instance_id()),
                plan.cwd(),
                plan.desired_model(),
                &existing.meta.switches,
                parsed.requested_switches,
            )?;
        }
        if !origin.is_person_message() && self.turns_on_a_switch(plan.instance_id(), parsed.text) {
            return Err(error_outcome(ErrorCode::Unauthorized, PERSON_SWITCHES));
        }

        let attached = if let Some(pre) = queued_share {
            pre
        } else if let SendOrigin::Client(client) = origin
            && client.from_surface
            && !parsed.shares.is_empty()
        {
            self.validate_send_shares(&parsed.shares, plan.new_thread())?;
            match self.prepare_attached_shares(plan.thread_id(), &parsed.shares, &request.secrets)? {
                super::shares::PreparedAttachedShares::Ready(attached) => attached,
                super::shares::PreparedAttachedShares::NeedsVisuals {
                    pre_attached,
                    visual_shares,
                } => {
                    return Err(self.start_send_visual_captures(
                        client,
                        request.clone(),
                        plan.thread_id().to_string(),
                        pre_attached,
                        visual_shares,
                    ));
                }
            }
        } else {
            AttachedSharePayload::default()
        };

        let prepared_images = attachments::prepare_send_images(&request.images)
            .map_err(|err| error_outcome(ErrorCode::InvalidRequest, &err))?;
        let prepared_documents = attachments::prepare_send_documents(&request.documents)
            .map_err(|err| error_outcome(ErrorCode::InvalidRequest, &err))?;
        let thread_key = HarnessKey::Thread(plan.thread_id().to_string());
        let reconnect = match &plan {
            SendPlan::New(_) => false,
            SendPlan::Existing(existing) => existing
                .meta
                .harness_session_id
                .as_deref()
                .is_some_and(|session| self.lost_idle_connection(&thread_key, plan.instance_id(), session)),
        };
        let needs_spawn = reconnect || self.harness_would_start(&thread_key, plan.instance_id());
        let pre_resolved_cfg = if needs_spawn
            && self
                .instance_config(plan.instance_id())
                .is_some_and(|inst| !inst.sensitive_env.is_empty())
        {
            match self.resolve_launch_config(plan.instance_id(), None, log) {
                Ok(cfg) => {
                    self.note_launch_unlock(plan.instance_id(), log);
                    Some(cfg)
                }
                Err(crate::keyring::KeyringError::Locked(msg)) => {
                    self.request_keyring_probe();
                    return Err(error_outcome(ErrorCode::Locked, &msg));
                }
                Err(crate::keyring::KeyringError::Failed(msg)) => {
                    return Err(error_outcome(ErrorCode::KeyringError, &msg));
                }
            }
        } else {
            None
        };

        if let SendOrigin::Action { permit, .. } = origin
            && !permit.accepts_model(plan.desired_model())
        {
            return Err(error_outcome(ErrorCode::Refused, "The destination's Model changed."));
        }
        let (mut target, staged) = self.apply_send_target(plan, &parsed, log)?;
        if let SendOrigin::Action { permit, .. } = origin {
            if target.mode != permit.target_mode || !permit.accepts_model(target.desired_model.as_deref()) {
                return Err(error_outcome(ErrorCode::Refused, "The destination's settings changed."));
            }
            if target.desired_effort != permit.effort {
                target.desired_effort.clone_from(&permit.effort);
                target.effort_changed = true;
            }
        }
        let chose_mode = parsed.requested_mode.is_some() && !matches!(origin, SendOrigin::Action { .. });
        let launch = self.launch_prompt(origin, &target, chose_mode, request)?;
        let begun = target.new_thread.then(|| {
            let baseline = launch.as_ref().and_then(|start| start.project_baseline.as_deref());
            SavedAccess::begun(baseline.or(target.project_baseline.as_deref()))
        });
        let access = if self.configured_access(&target.instance_id) {
            Some(self.access_for_turn(origin, &target, begun.as_ref(), chose_mode)?)
        } else {
            None
        };

        if crate::factory::is_auto(&target.mode)
            && !matches!(origin, SendOrigin::Wait(_) | SendOrigin::Queued { .. })
            && let Some(reason) =
                self.auto_unavailable(&target.instance_id, &target.cwd, target.desired_model.as_deref())
        {
            return Err(error_outcome(ErrorCode::InvalidMode, reason));
        }
        if target.new_thread && request.expected_mode.is_some() {
            if target.mode == CONFIGURED_ACCESS
                && let Some(mode) = &access
            {
                target.mode.clone_from(mode);
            }
            conversation::check_access(request, &target.mode)?;
        }
        let mode = if target.mode == CONFIGURED_ACCESS {
            access.as_deref().unwrap_or(CONFIGURED_ACCESS)
        } else {
            &target.mode
        };
        let message = match staged {
            Some(message) => message,
            None => self.prepare_private_message(&target.thread_id, mode, request)?,
        };
        let started_at = unix_now();
        if let (Some(tid), Some(turn)) = (parsed.requested_thread, target.woken) {
            target.pre_turn_broadcasts.extend(self.end_harness_turn(tid, turn, log));
            if self.recorded().turn_end_unsaved(tid) {
                let mut outcome = error_outcome(
                    ErrorCode::StorageError,
                    "Lever is still saving how this thread's last turn ended.",
                );
                outcome.broadcasts = target.pre_turn_broadcasts;
                return Err(outcome);
            }
        }
        Ok(PreparedTurn {
            message,
            launch,
            origin,
            parked_assignment,
            reminder: None,
            reminder_handoff: None,
            request,
            target,
            attached,
            access,
            begun,
            reconnect,
            pre_resolved_cfg,
            images: prepared_images,
            documents: prepared_documents,
            started_at,
        })
    }

    fn access_for_turn(
        &self,
        origin: SendOrigin<'_>,
        target: &SendTarget,
        begun: Option<&SavedAccess>,
        chose_mode: bool,
    ) -> Result<String, RequestOutcome> {
        let storage = |err: String| error_outcome(ErrorCode::StorageError, &err);
        let asks = || error_outcome(ErrorCode::InvalidMode, CHOOSE_FIRST);
        if let Some(begun) = begun {
            if begun.named && target.mode == CONFIGURED_ACCESS {
                let default = self
                    .model_catalog(&target.instance_id, &target.cwd)
                    .and_then(|catalog| catalog.initial_mode());
                return Ok(default.map_or(CONFIGURED_ACCESS, String::as_str).to_owned());
            }
            return begun.next_request(&target.mode, begun.named).ok_or_else(asks);
        }
        let (thread, mode) = (target.thread_id.as_str(), target.mode.as_str());
        let confirmed = self.recorded().access_config(thread).map_err(storage)?;
        if !chose_mode && confirmed.is_none_or(|(_, cwd)| cwd != target.cwd) {
            if self
                .uses_limited_access(thread, &target.instance_id, &target.cwd, mode)
                .map_err(storage)?
            {
                return Ok(mode.to_owned());
            }
            let automatic = matches!(origin, SendOrigin::Action { permit, .. }
                if permit.to_idle_launch(self)
                    || target.move_commit.is_some() && super::thread_access::has_auto(permit.instance.kind, mode));
            if !automatic && !origin.can_choose_access() {
                return Err(asks());
            }
        }
        let mut saved = self.recorded().saved_access(thread).map_err(storage)?;
        saved.named |= chose_mode;
        let waited = matches!(origin, SendOrigin::Queued { .. });
        saved.next_request(mode, chose_mode && !waited).ok_or_else(asks)
    }

    fn access_begun(&self, target: &SendTarget) -> Option<String> {
        match self.recorded().saved_access(&target.thread_id) {
            Ok(saved) => saved.next_request(&target.mode, false),
            Err(_) => Some(target.mode.clone()),
        }
    }

    fn record_turn<'a>(
        &mut self,
        mut prepared: PreparedTurn<'a>,
        reminder: Option<&ReminderTarget>,
        log: &mut Log,
    ) -> Result<RecordedTurn<'a>, RequestOutcome> {
        let target = &prepared.target;
        let request = prepared.request;
        let message = &prepared.message;
        let dir = self.recorded().attachments_dir(&target.thread_id);
        let files = match TurnFiles::save(dir.as_deref(), &prepared) {
            Ok(files) => files,
            Err(err) => return Err(turn_write_failed(prepared.target.pre_turn_broadcasts, &err, log)),
        };
        let title = target.new_thread.then(|| files.title(&message.text));
        let thread = title.as_deref().map(|title| NewThread {
            project: request.project.as_ref(),
            title,
            cwd: &target.cwd,
            harness_instance: &target.instance_id,
            harness_name: &target.harness_name,
            mode: &target.mode,
        });
        let images_json = (!files.images.is_empty())
            .then(|| serde_json::to_string(&files.images).ok())
            .flatten();
        let documents_json = (!files.documents.is_empty())
            .then(|| serde_json::to_string(&files.documents).ok())
            .flatten();
        let delegate_json = request
            .resolved_delegate
            .as_ref()
            .and_then(|delegate| serde_json::to_string(delegate).ok());
        let copy = match self.copy_receipt(request, target, title.as_deref()) {
            Ok(copy) => copy,
            Err(error) => {
                if let Some(dir) = dir {
                    files.remove_fresh(&dir, &prepared);
                }
                return Err(error_outcome(error.code(), error.message()));
            }
        };
        self.cancel_chosen_integrations(&target.thread_id);
        let written = match prepared.origin {
            SendOrigin::Wait(wait) if request.retry.is_none() => self
                .record()
                .wait_turn_begun(
                    wait,
                    &request.text,
                    prepared.started_at,
                    reminder,
                    request.catalog_folder,
                )
                .map_err(crate::store::BeginTurnError::Storage),
            SendOrigin::PrivateInput { source, .. } => self
                .record()
                .private_input_turn_begun(&target.thread_id, source, &request.text, prepared.started_at)
                .map_err(crate::store::BeginTurnError::Storage),
            SendOrigin::TaskResult(group, inputs) => self
                .record()
                .result_turn_begun(group, &request.text, prepared.started_at, inputs)
                .map(|(turn, assignment)| {
                    prepared.parked_assignment = assignment;
                    turn
                })
                .map_err(crate::store::BeginTurnError::Storage),
            _ => self.record().turn_begun(
                &target.thread_id,
                thread,
                &message.text,
                request.mode.as_deref().filter(|_| !target.new_thread),
                crate::store::TurnAttachments {
                    private_activity: !request.secrets.is_empty()
                        || !prepared.attached.audits.is_empty()
                        || super::secrets::attached_file(&target.thread_id, &message.text),
                    queued_id: request.queued_id.as_deref(),
                    sent_by: request.sent_by,
                    has_quotes: request.has_quotes,
                    draft_key: request.draft_key.as_deref(),
                    linked: request.linked.as_deref(),
                    conversation: request.conversation.as_ref(),
                    images: images_json.as_deref(),
                    documents: documents_json.as_deref(),
                    delegate: delegate_json.as_deref(),
                    origin: request.origin.as_ref(),
                    from_person: prepared.origin.is_person_message() || request.retry.is_some(),
                    retry_wait: match prepared.origin {
                        SendOrigin::Wait(wait) => Some(wait),
                        _ => None,
                    },
                    retried_turn: request.retry.as_ref().map(|retry| retry.turn),
                    catalog_folder: request.catalog_folder,
                    copy: copy.as_ref().zip(request.catalog_folder),
                    access: prepared.begun.as_ref(),
                },
                prepared.started_at,
            ),
        };
        match written {
            Ok(turn) => {
                if prepared.origin.is_person_message()
                    && let Some(harness) = self.thread_harness_mut(&target.thread_id)
                {
                    harness.revoke_background_request(None);
                }
                if target.new_thread && request.project.is_none() {
                    self.schedule_project_matches();
                }
                Ok(RecordedTurn { prepared, files, turn })
            }
            Err(err) => {
                if let Some(dir) = dir {
                    files.remove_fresh(&dir, &prepared);
                }
                let events = prepared.target.pre_turn_broadcasts;
                Err(match err {
                    crate::store::BeginTurnError::Storage(message) => turn_write_failed(events, &message, log),
                    crate::store::BeginTurnError::RetryChanged => {
                        let mut outcome = error_outcome(
                            ErrorCode::Refused,
                            "The scheduled retry is no longer ready. Check the thread and choose Retry.",
                        );
                        outcome.broadcasts = events;
                        outcome
                    }
                })
            }
        }
    }

    pub(super) fn resume_authorized_prompts(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let ready: Vec<_> = self
            .turns
            .working_turns()
            .filter_map(|(thread, active)| {
                let TurnDispatch::WaitingForAuthorization { session, tasks } = &active.dispatch else {
                    return None;
                };
                if self.starting_own_turn(thread) || self.recorded().assignment_paused(thread) != Ok(false) {
                    return None;
                }
                Some((thread.clone(), active.turn, session.clone(), tasks.clone()))
            })
            .collect();
        let mut events = Vec::new();
        for (thread, turn, session, tasks) in ready {
            if let Some(mut delivery) = self.take_prompt_delivery(&thread, turn) {
                if let Ok(Some(meta)) = self.recorded().meta(&thread)
                    && meta.working_turn == Some(turn)
                    && meta.harness_session_id.as_ref() == Some(&session)
                    && delivery.permit.accepts_target(self, &meta)
                {
                    match delivery.check.poll(self, &mut delivery.permit) {
                        std::task::Poll::Pending => {
                            if let Some(active) = self.turns.working_turn_mut(&thread) {
                                active.delivery = Some(delivery);
                            } else {
                                delivery.check.cancel(self);
                            }
                            continue;
                        }
                        std::task::Poll::Ready(Ok(())) => {
                            events.extend(self.dispatch_checked_prompt(&thread, session, tasks, log));
                            continue;
                        }
                        std::task::Poll::Ready(Err(_)) => {}
                    }
                } else {
                    delivery.check.cancel(self);
                }
                if let Some(active) = self.turns.working_turn_mut(&thread) {
                    active.delivery = Some(delivery);
                }
            }
            events.extend(self.fail_turn(
                &thread,
                turn,
                "The sending thread no longer has permission to deliver this message.",
                log,
            ));
        }
        events
    }

    fn dispatch_checked_prompt(
        &mut self,
        thread: &str,
        session: String,
        tasks: Option<String>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let mut events = self.send_ready_prompt(thread, session, tasks, log);
        if self.turns.working_turn(thread).is_some_and(|active| {
            active.launch.as_ref().is_some_and(|launch| launch.session.is_some())
                && matches!(active.dispatch, TurnDispatch::PromptInFlight { .. })
        }) && matches!(self.recorded().title(thread), Ok(Some((_, None))))
        {
            events.extend(self.ask_for_first_title(thread, super::titles::FirstTitleAt::FirstMessage, log));
        }
        events
    }

    pub(super) fn next_authorized_prompt(&self) -> Option<std::time::Duration> {
        self.turns
            .working_turns()
            .filter_map(|(thread, active)| match active.dispatch {
                TurnDispatch::ReadyForFolderCheck => self.folder_check_wait(thread, active),
                TurnDispatch::WaitingForReport if self.recorded().assignment_paused(thread) == Ok(false) => {
                    self.own_turn_wait(thread)
                }
                TurnDispatch::WaitingForAuthorization { .. }
                    if self.recorded().assignment_paused(thread) == Ok(false) =>
                {
                    let wait = self.own_turn_wait(thread)?;
                    if wait.is_zero() {
                        active.delivery.as_ref()?.check.wait(self)
                    } else {
                        Some(wait)
                    }
                }
                _ => None,
            })
            .min()
    }

    fn folder_check_wait(&self, thread: &str, active: &WorkingTurn) -> Option<std::time::Duration> {
        use std::time::{Duration, Instant};
        if active.system_copy.is_some() && self.has_pending_act(thread, active.turn)
            || self.parent_starting(thread, active)
            || self
                .recorded()
                .assignment_paused(thread)
                .unwrap_or(active.reminder.is_none())
        {
            return None;
        }
        if active.reminder.is_none() {
            return Some(Duration::ZERO);
        }
        let wait = self.own_turn_wait(thread)?;
        let retry = active
            .reminder_retry
            .map_or(Duration::ZERO, |due| due.saturating_duration_since(Instant::now()));
        Some(wait.max(retry))
    }

    fn returning_to_goal(&self, thread: &str, active: &WorkingTurn) -> bool {
        active.wait_spec.is_some()
            || active.private_input.is_some()
            || matches!(
                active.task_context,
                Some(TaskContext::Report(_) | TaskContext::Handoff(Some(_)))
            ) && !active.from_person
                && !matches!(
                    self.recorded().goal_turn(thread, active.turn),
                    Ok(crate::store::GoalTurn::Unscoped)
                )
    }

    pub(super) fn check_prompt_folders(&mut self, log: &mut Log) -> Vec<Broadcast> {
        self.invalidate_held_isolation_checks();
        let ready: Vec<_> = self
            .turns
            .working_turns()
            .filter(|(thread, active)| {
                matches!(active.dispatch, TurnDispatch::ReadyForFolderCheck)
                    && self.folder_check_wait(thread, active) == Some(std::time::Duration::ZERO)
            })
            .map(|(thread, active)| {
                (
                    thread.clone(),
                    active.turn,
                    active.cwd.clone(),
                    active.task_context,
                    active.launch.is_some(),
                    active.reminder.is_some(),
                    self.returning_to_goal(thread, active)
                        || active.task_context == Some(TaskContext::Handoff(None))
                            && self.recorded().has_open_goals(thread).unwrap_or(true),
                )
            })
            .collect();
        let mut events = Vec::new();
        for (child, turn, cwd, context, launch, reminder, continuation) in ready {
            if reminder {
                events.extend(self.start_reminder_check(&child, turn, cwd, log));
                continue;
            }
            let project = if launch && context != Some(TaskContext::Delegate) {
                let Some(session) = self.thread_harness(&child).and_then(|h| h.session_for_thread(&child)) else {
                    events.extend(self.fail_turn(
                        &child,
                        turn,
                        "The launch session ended before the message could be sent.",
                        log,
                    ));
                    continue;
                };
                ProjectCheck::LaunchPrompt {
                    thread: child.clone(),
                    turn,
                    session: session.to_owned(),
                    folders: self.folder_rules(cwd),
                }
            } else if context == Some(TaskContext::Handoff(None))
                || context == Some(TaskContext::Report(None)) && !self.recheck_after_pause(&child)
                || continuation && context.is_none()
            {
                let Some(session) = self.thread_harness(&child).and_then(|h| h.session_for_thread(&child)) else {
                    events.extend(self.fail_turn(&child, turn, "The parent session ended before the handoff.", log));
                    continue;
                };
                ProjectCheck::Parent {
                    thread: child.clone(),
                    turn,
                    cwd,
                    session: session.to_owned(),
                    continuation,
                }
            } else {
                if !self.has_project_check_room() && self.recovery_parent_instance(&child, turn).is_none() {
                    events.extend(self.fail_turn(&child, turn, folder_unchecked(), log));
                    continue;
                }
                ProjectCheck::Prompt {
                    reminder: None,
                    child: child.clone(),
                    turn,
                    folders: self.folder_rules(cwd),
                    needs_checked_folder: continuation,
                }
            };
            let check = self.start_project_check(None, project);
            if let Some(reply) = check.reply {
                if self.recovery_parent_instance(&child, turn).is_some() {
                    events.extend(self.interrupt_recovery_prompt(&child, turn, log));
                    continue;
                }
                events.extend(self.fail_turn(
                    &child,
                    turn,
                    refusal(Some(&reply), "Cannot check the working folder."),
                    log,
                ));
            } else if let Some(active) = self.turns.working_turn_mut(&child) {
                active.dispatch = TurnDispatch::CheckingFolder;
            }
        }
        events
    }

    fn handoff_requires_goal_conversation(&self, thread: &str, active: &WorkingTurn) -> Result<bool, String> {
        if active.task_context != Some(TaskContext::Handoff(None)) {
            return Ok(false);
        }
        let record = self.recorded();
        let released_wait = active.wait_spec.is_some()
            && matches!(record.goal_turn(thread, active.turn)?, GoalTurn::Unscoped)
            && record.task_parent(thread)?.is_some_and(|parent| parent.independent);
        Ok(!released_wait)
    }

    pub(super) fn checked_goal_prompt(
        &mut self,
        thread: &str,
        turn: u64,
        session: String,
        result: &ProjectResult,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn(thread).filter(|active| {
            active.turn == turn
                && active.reminder.is_none()
                && matches!(active.dispatch, TurnDispatch::CheckingFolder)
                && active.stop_asked.is_none()
        }) else {
            return Vec::new();
        };
        let checked = result.checked_folders().and_then(|checked| {
            let folders = &checked.session;
            let current = result.folder()?;
            if !folders.first()?.is(&current.cwd, &current.identity)
                || (active.task_context != Some(TaskContext::Handoff(None)) || active.folder.is_some())
                    && active.folder != Some(FolderFingerprint::checked(folders))
                || !self.session_matches_folders(thread, folders)
            {
                return None;
            }
            self.checked_thread_folder(thread, &active.cwd, checked.projects(), result.checked_copy.as_ref())
                .ok()
        });
        let needs_conversation = match self.handoff_requires_goal_conversation(thread, active) {
            Ok(required) => required,
            Err(error) => return self.fail_turn(thread, turn, error, log),
        };
        if needs_conversation {
            if let Some(meta) = checked
                && self.recorded().is_goal_conversation(thread)
            {
                if active.carries_persons_goals()
                    && !active.unsaved
                    && active.move_commit.is_none()
                    && meta.working_turn == Some(turn)
                    && meta.mode == active.mode
                    && let Ok(goal @ (GoalTurn::Unscoped | GoalTurn::Open)) = self.recorded().goal_turn(thread, turn)
                    && self.can_omit_goal_account(thread, &session, &meta)
                {
                    if goal == GoalTurn::Open {
                        return self.fail_turn(
                            thread,
                            turn,
                            "This harness cannot confirm access for the chosen goal. Send the message without a goal or choose another harness.",
                            log,
                        );
                    }
                    if let Some(active) = self.turns.working_turn_mut(thread) {
                        active.handoff_pending = false;
                        active.handoff_prompt = None;
                    }
                    let mut events = Vec::new();
                    if self.first_goal_omission(thread, &session) {
                        events.extend(self.record_note(
                            thread, super::wire::NEW_SESSION_SOURCE,
                            "Lever left out the project goals because this harness cannot confirm access. You can keep talking here or choose a harness that can confirm access.",
                            false, log,
                        ));
                    }
                    events.extend(self.send_ready_prompt(thread, session, None, log));
                    return events;
                }
                return self.checked_parent_prompt(thread, turn, session, result.folder(), log);
            }
            return self.fail_turn(
                thread,
                turn,
                "The project folder changed. Check the destination before continuing.",
                log,
            );
        }
        let hold = match checked {
            None => "goal-folder",
            Some(meta)
                if meta.working_turn == Some(turn)
                    && meta.harness_session_id.as_ref() == Some(&session)
                    && meta.session_instance.as_ref() == Some(&meta.harness_instance)
                    && meta.mode == active.mode
                    && !self.recorded().being_deleted(thread)
                    && !self.recorded().stop_pending(Some(thread))
                    && self.can_continue_turn(thread)
                    && self.thread_harness(thread).is_some_and(|h| {
                        h.session_for_thread(thread) == Some(session.as_str())
                            && h.thread_for_session(&session) == Some(thread)
                            && !h.is_subagent_session(&session)
                    }) =>
            {
                if matches!(
                    active.task_context,
                    Some(TaskContext::Report(_) | TaskContext::Handoff(_))
                ) {
                    return self.checked_parent_prompt(thread, turn, session, result.folder(), log);
                }
                return self.send_ready_prompt(thread, session, None, log);
            }
            Some(_) => "goal-access",
        };
        if active.private_input.is_some() {
            return self.fail_turn(
                thread,
                turn,
                "The folder or access changed before the private input could be delivered.",
                log,
            );
        }
        let error = self.record().hold_goal_dispatch(thread, turn, hold);
        self.fail_turn(thread, turn, error, log)
    }

    pub(super) fn checked_parent_prompt(
        &mut self,
        thread: &str,
        turn: u64,
        session: String,
        folder: Option<&CheckedFolder>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn(thread).filter(|active| {
            active.turn == turn
                && active.reminder.is_none()
                && matches!(active.dispatch, TurnDispatch::CheckingFolder)
                && active.stop_asked.is_none()
        }) else {
            return Vec::new();
        };
        let Some(folder) = folder else {
            return self.fail_turn(thread, turn, "The parent's folder could not be verified.", log);
        };
        let evidence = match active.task_context {
            Some(TaskContext::Report(_)) => TaskEvidence::Report(turn),
            Some(TaskContext::Handoff(_)) => TaskEvidence::Handoff(turn),
            Some(TaskContext::Delegate | TaskContext::FollowUp(_)) | None => return Vec::new(),
        };
        if let Err(message) = self.verify_task_recipient(thread, active, &session, folder, evidence) {
            if self.returning_to_goal(thread, active) {
                let reason = self.record().hold_goal_dispatch(thread, turn, "goal-access");
                return self.fail_turn(thread, turn, reason, log);
            }
            return self.fail_turn(thread, turn, &message, log);
        }
        let tasks = if active.is_handoff() && !active.harness_command {
            match self.task_handoff(thread, turn, &folder.cwd) {
                Ok(context) => context,
                Err(message) => return self.fail_turn(thread, turn, &message, log),
            }
        } else {
            None
        };
        let mut events = match self.commit_ready_move(thread, &session, log) {
            Ok(events) => events,
            Err(events) => return events,
        };
        events.extend(self.send_ready_prompt(thread, session, tasks, log));
        events
    }

    pub(super) fn checked_task_steer(
        &mut self,
        client: SendClient,
        turn: u64,
        request: &SendRequest,
        folders: &FolderRules,
        result: &ProjectResult,
        log: &mut Log,
    ) -> RequestOutcome {
        let changed = || error_outcome(ErrorCode::Refused, "This turn has ended or is stopping.");
        let Some(child) = request.thread.as_deref() else {
            return changed();
        };
        let Some(active) = self
            .turns
            .working_turn(child)
            .filter(|active| active.turn == turn && active.stop_asked.is_none())
        else {
            return changed();
        };
        let TurnDispatch::PromptInFlight { session_id } = &active.dispatch else {
            return changed();
        };
        match self.verified_limited_session(child, active.into(), folders, result) {
            Ok(Some(id)) if id == *session_id => self.send_client_message(client, request, None, None, log),
            Ok(_) => changed(),
            Err(outcome) => outcome,
        }
    }

    pub(super) fn verified_limited_session(
        &self,
        child: &str,
        active: super::delegation::DelegateSession<'_>,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<Option<String>, RequestOutcome> {
        let refused = |message| error_outcome(ErrorCode::Refused, message);
        let Some((instance, session, false)) = self.limited_slot(child) else {
            return Err(refused("The child’s harness changed before the message was sent."));
        };
        let Some((harness, sid)) = self
            .thread_harness(child)
            .and_then(|h| h.session_for_thread(child).map(|id| (h, id)))
        else {
            return Err(refused("The read-only session ended before the message was sent."));
        };
        if harness.thread_for_session(sid) != Some(child)
            || harness.is_subagent_session(sid)
            || active.cwd != session.cwd
            || *active.mode != LIMITED_ACCESS.id()
            || active.model != Some(session.model.as_str())
            || active.effort != Some(session.effort.as_str())
            || harness.session_current_mode(sid) != Some(active.mode.as_str())
            || harness.session_current_model(sid) != Some(&session.model)
            || !harness
                .session_effort(sid)
                .is_some_and(|e| e.current == session.effort && e.offers(&session.effort))
        {
            return Err(refused(
                "The live session does not match the requested read-only settings.",
            ));
        }
        let ready = self.limited_prompt_ready(child, active, instance, session, folders, result)?;
        let Some(folder) = result.folder() else {
            return Err(refused("The task folder could not be checked."));
        };
        if (!active.from_person || active.paused_assignment.is_some())
            && !self
                .given_folder_matches(child, active.paused_assignment.unwrap_or(active.turn), folder)
                .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?
        {
            return Err(refused("The task’s folder changed before the message was sent."));
        }
        Ok(ready.then(|| sid.to_owned()))
    }

    fn given_folder_matches(&self, child: &str, turn: u64, folder: &CheckedFolder) -> Result<bool, String> {
        let record = self.recorded();
        let reports = matches!(
            record.latest_turn(child)?,
            Some((latest, _, Some(TurnOrigin::TaskResult))) if latest == turn
        );
        if reports && !record.task_folder_matches(child, folder, TaskEvidence::Report(turn))? {
            return Ok(false);
        }
        Ok(reports && !record.is_assigned_turn(child, turn)?
            || record.task_folder_matches(child, folder, TaskEvidence::Assignment(turn))?)
    }

    fn checked_assignment_parents(
        &self,
        child: &str,
        turn: u64,
        result: &ProjectResult,
    ) -> Result<AssignmentAccess, (Facts, crate::harness::Failure)> {
        if result.unanswered {
            return Err((Facts::TimedOut, folder_unchecked()));
        }
        let current = match self.recorded().assignment_parents(child, turn) {
            Ok(current) => current,
            Err(ProjectError::Refused(_)) => return Ok(AssignmentAccess::Withdrawn),
            Err(error) => {
                let facts = if matches!(error, ProjectError::Storage(_)) {
                    Facts::Storage
                } else {
                    Facts::Missing
                };
                return Err((facts, error.message().to_owned().into()));
            }
        };
        if !current.iter().eq(result.parents.iter().map(|item| &item.0)) {
            let retained = current.iter().all(|owner| {
                result.parents.iter().any(|(prior, _, _)| {
                    prior.task == owner.task
                        && prior.child.thread == owner.child.thread
                        && prior.child.turn <= owner.child.turn
                })
            });
            return Ok(if retained {
                AssignmentAccess::Retry
            } else {
                AssignmentAccess::Withdrawn
            });
        }
        for (owner, rules, checked) in &result.parents {
            if rules.revision != self.project_revision() {
                return Ok(AssignmentAccess::Retry);
            }
            if checked.assignment_folder_unavailable() {
                return Err((
                    Facts::Missing,
                    "Lever couldn’t check the task folder. Check that it’s available, then try again.".into(),
                ));
            }
            match self
                .verify_assignment_parent(&owner.child, rules, checked)
                .map_err(|reason| (Facts::Storage, reason.into()))?
            {
                AssignmentAccess::Current => {}
                access => return Ok(access),
            }
        }
        Ok(AssignmentAccess::Current)
    }

    pub(super) fn checked_task_prompt(
        &mut self,
        child: &str,
        turn: u64,
        folders: &FolderRules,
        result: &ProjectResult,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn(child).filter(|active| {
            active.turn == turn
                && active.reminder.is_none()
                && matches!(active.dispatch, TurnDispatch::CheckingFolder)
                && active.stop_asked.is_none()
        }) else {
            return Vec::new();
        };
        let scoped = match self.recorded().goal_turn(child, turn) {
            Ok(crate::store::GoalTurn::Open) => true,
            Ok(crate::store::GoalTurn::Unscoped) => false,
            _ => return self.stop_turn_work(child, Some(turn), false, false, log),
        };
        let access = if self.parent_starting(child, active) || self.recorded().assignment_paused(child) != Ok(false) {
            Ok(AssignmentAccess::Retry)
        } else if active.parked_assignment().is_some() {
            self.checked_assignment_parents(child, turn, result)
        } else {
            Ok(AssignmentAccess::Current)
        };
        match access {
            Ok(AssignmentAccess::Current) => {}
            Ok(AssignmentAccess::Retry) => {
                if let Some(active) = self.turns.working_turn_mut(child) {
                    active.dispatch = TurnDispatch::ReadyForFolderCheck;
                }
                return Vec::new();
            }
            Ok(AssignmentAccess::Withdrawn) => {
                return match self.record().hold_assignment_return(child, turn) {
                    Ok(Some(reason)) | Err(reason) => self.fail_turn(child, turn, reason, log),
                    Ok(None) => self.fail_turn(child, turn, "The assignment changed. Give the work again.", log),
                };
            }
            Err((_, reason)) => return self.fail_turn(child, turn, reason, log),
        }
        if matches!(
            active.task_context,
            Some(TaskContext::Delegate | TaskContext::Report(_))
        ) || (active.is_follow_up() || active.is_handoff()) && self.limited_slot(child).is_none()
        {
            return self.checked_delegate_prompt(child, turn, folders, result, log);
        }
        let continuation = if scoped && !active.from_person {
            match self.recorded().goal_return_prompt(child, turn, true) {
                Ok(prompt) => prompt,
                Err(reason) => return self.fail_turn(child, turn, reason, log),
            }
        } else {
            None
        };
        let session_id = match self.verified_limited_prompt(child, active, folders, result) {
            Ok(Some(sid)) => sid,
            Err(outcome) if continuation.is_some() && outcome.storage_failure() => {
                let why = refusal(outcome.reply.as_ref(), "The assignment could not be read.");
                return self.fail_turn(child, turn, why, log);
            }
            _ if continuation.is_some() => {
                let hold = match result
                    .folder()
                    .map(|folder| self.given_folder_matches(child, turn, folder))
                {
                    Some(Ok(true)) => "goal-access",
                    Some(Err(reason)) => return self.fail_turn(child, turn, reason, log),
                    Some(Ok(false)) | None => "goal-folder",
                };
                let reason = self.record().hold_goal_dispatch(child, turn, hold);
                return self.fail_turn(child, turn, reason, log);
            }
            Ok(None) => return self.interrupt_recovery_prompt(child, turn, log),
            Err(_) if self.recovery_verification_incomplete(child, active, result) => {
                return self.interrupt_recovery_prompt(child, turn, log);
            }
            Err(_) if result.unanswered => return self.fail_turn(child, turn, folder_unchecked(), log),
            Err(outcome) => {
                let why = refusal(outcome.reply.as_ref(), "The read-only session is unavailable.");
                return self.fail_turn(child, turn, why, log);
            }
        };
        if active.is_handoff() {
            return self.checked_parent_prompt(child, turn, session_id, result.folder(), log);
        }
        let experiment = self
            .limited_slot(child)
            .is_some_and(|(_, session, _)| session.system_copy);
        let follow_up = experiment
            && active.from_person
            && self
                .recorded()
                .task_parent(child)
                .ok()
                .flatten()
                .and_then(|parent| parent.system_copy)
                .is_some_and(|copy| copy.ended && copy.owner.as_deref() == Some(child));
        if experiment && !follow_up && !self.system_copy_ready(child, turn) {
            return self.prepare_system_copy(child, turn, log);
        }
        let mut message = active.message.clone();
        let (guide, inputs) = if follow_up {
            (Some(crate::handoff::AFTER_EXPERIMENT.into()), Vec::new())
        } else {
            match self.delegate_guide(child, turn) {
                Ok(guide) => guide,
                Err(err) => return self.fail_turn(child, turn, &err, log),
            }
        };
        let side = match self.recorded().side_origin(child) {
            Ok(side) => side,
            Err(err) => return self.fail_turn(child, turn, &err, log),
        };
        let mut events = Vec::new();
        if let Some(side) = side {
            if side.context == crowbar_protocol::lever::SideContext::Checking {
                match self.record().side_prompt(child) {
                    Ok(Some(history)) => message = format!("{history}\n\n{message}"),
                    Ok(None) => {
                        return self.fail_turn(child, turn, "Side could not recover the parent’s context.", log);
                    }
                    Err(err) => return self.fail_turn(child, turn, &err, log),
                }
                events.push(thread_updated(child, ThreadChange::default()));
            }
        } else {
            let Some(source) = result.observation.as_ref() else {
                return self.fail_turn(child, turn, "Could not check the read-only session’s folder.", log);
            };
            if let Err(err) = self.record().record_delegate_source(child, turn, source, &inputs) {
                return self.fail_turn(child, turn, &err, log);
            }
            if let Err(error) = self.check_goal_inputs(child, turn) {
                return self.fail_turn(child, turn, error, log);
            }
        }
        let guide = if let Some(context) = continuation {
            let combined = match guide {
                Some(guide) => format!("{guide}\n\n{context}"),
                None => context,
            };
            if let Err(error) = self.begin_goal_prompt(child, turn, true) {
                return self.fail_turn(child, turn, error, log);
            }
            Some(combined)
        } else {
            guide
        };
        self.begin_process_tracking(child, turn);
        if let Some(harness) = self.thread_harness_mut(child) {
            harness.send_prompt(
                child,
                turn,
                &session_id,
                guide.as_deref(),
                crate::harness::PromptAttachments {
                    images: &[],
                    documents: &[],
                },
                &message,
            );
            self.turns.session_ran(child, turn);
            self.record().prompt_sent(child, turn, log);
        }
        if let Some(active) = self.turns.working_turn_mut(child) {
            active.dispatch = TurnDispatch::PromptInFlight { session_id };
        }
        events
    }

    fn verified_limited_prompt(
        &self,
        child: &str,
        active: &WorkingTurn,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<Option<String>, RequestOutcome> {
        let session = self.verified_limited_session(child, active.into(), folders, result)?;
        if let Some(assigned) = active.parked_assignment() {
            self.recorded()
                .check_assignment_project(child, assigned)
                .map_err(|error| error_outcome(error.code(), error.message()))?;
        } else if self.turns.has_open_task(child) || active.is_follow_up() {
            let record = self.recorded();
            let storage = |err: String| error_outcome(ErrorCode::StorageError, &err);
            let changed = || error_outcome(ErrorCode::Refused, "The assignment changed. Give the work again.");
            let (_, task) = record.task_for_child(child).map_err(storage)?.ok_or_else(changed)?;
            if !task.independent && task.pause.is_some() {
                let assigned = task.child.ok_or_else(changed)?.turn;
                record
                    .check_assignment_project(child, assigned)
                    .map_err(|error| error_outcome(error.code(), error.message()))?;
                if !self
                    .given_folder_matches(child, assigned, result.folder().ok_or_else(changed)?)
                    .map_err(storage)?
                {
                    return Err(changed());
                }
            }
        }
        Ok(session)
    }

    fn checked_delegate_prompt(
        &mut self,
        child: &str,
        turn: u64,
        folders: &FolderRules,
        result: &ProjectResult,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn(child) else {
            return Vec::new();
        };
        let parent = matches!(
            active.task_context,
            Some(TaskContext::Report(_) | TaskContext::Handoff(_))
        );
        let goal = active.wait_spec.is_some() || parent && self.returning_to_goal(child, active);
        let session = match self.verified_delegate_session(child, active.into(), folders, result) {
            Ok(session) => session,
            Err(_) if result.unanswered => return self.fail_turn(child, turn, folder_unchecked(), log),
            Err(outcome) if goal && !outcome.storage_failure() => {
                let reason = self.record().hold_goal_dispatch(child, turn, "goal-access");
                return self.fail_turn(child, turn, reason, log);
            }
            Err(outcome) => {
                let why = refusal(outcome.reply.as_ref(), "The session for this work is unavailable.");
                return self.fail_turn(child, turn, why, log);
            }
        };
        if goal || active.is_follow_up() && active.needs_return_folder() {
            return self.checked_goal_prompt(child, turn, session, result, log);
        }
        if parent {
            return self.checked_parent_prompt(child, turn, session, result.folder(), log);
        }
        if active.is_follow_up() {
            return self.send_ready_prompt(child, session, None, log);
        }
        match self.recorded().assigned_mode(child, turn) {
            Ok(Some(given)) if !super::thread_access::within(&given, &active.mode) => {
                return self.fail_turn(child, turn, ALLOWS_LESS, log);
            }
            Ok(_) => {}
            Err(err) => return self.fail_turn(child, turn, &err, log),
        }
        let Some(source) = result.observation.as_ref() else {
            return self.fail_turn(child, turn, "Could not check the folder for this work.", log);
        };
        let (guide, inputs) = match self.delegate_guide(child, turn) {
            Ok(guide) => guide,
            Err(err) => return self.fail_turn(child, turn, &err, log),
        };
        if let Err(err) = self.record().record_delegate_source(child, turn, source, &inputs) {
            return self.fail_turn(child, turn, &err, log);
        }
        self.send_ready_prompt(child, session, guide, log)
    }

    pub(super) fn launch_side(
        &mut self,
        request: &crowbar_protocol::lever::AskSide,
        folders: &FolderRules,
        result: &ProjectResult,
        log: &mut Log,
    ) -> RequestOutcome {
        let plan = match self.plan_side(request, folders, result) {
            Ok(plan) => plan,
            Err(outcome) => return outcome,
        };
        let source = &request.source;
        let child = format!("t-{}", sys::random_hex(6));
        let mut message = match SendRequest::to_thread(&child, &request.text) {
            Ok(message) => message,
            Err(outcome) => return outcome,
        };
        message.catalog_folder = plan.catalog_folder;
        message.has_quotes = request.has_quotes;
        let now = unix_now();
        let start = crate::store::SideStart {
            request,
            child: &child,
            parent_turn: plan.parent_turn,
            title: &side_title(&request.text),
            mode: &plan.mode,
            copy: result
                .checked_copy
                .as_ref()
                .map(|(copy, _)| copy.id.as_str())
                .zip(plan.catalog_folder),
        };
        let turn = match self.record().begin_side(&start, now) {
            Ok(turn) => turn,
            Err(err) => return turn_write_failed(Vec::new(), &err, log),
        };
        let mut target = SendTarget::beside(
            child,
            &source.instance,
            plan.harness_name,
            &source.cwd,
            &source.model,
            &source.effort,
        );
        target.mode = plan.mode;
        let mut recorded = RecordedTurn::ready(SendOrigin::Side, &message, target, turn, now);
        if result.checked_copy.is_some() {
            recorded.prepared.launch = Some(Box::new(LaunchStart {
                independent: false,
                project_baseline: None,
                instance: source.instance.clone(),
                cwd: source.cwd.clone(),
                session: None,
                fingerprint: plan.catalog_folder,
                revision: folders.revision,
            }));
        }
        recorded.prepared.access = self.access_begun(&recorded.prepared.target);
        let shown = thread_updated(
            &recorded.prepared.target.thread_id,
            ThreadChange {
                mode: Some(recorded.prepared.target.mode.clone()),
                ..ThreadChange::default()
            },
        );
        let mut outcome = self.launch_recorded_turn(recorded, log);
        outcome.broadcasts.push(shown);
        outcome
    }

    pub(super) fn launch_group(
        &mut self,
        peer: u64,
        mut check: AssignmentCheck,
        requester: DelegateRequester,
        result: &ProjectResult,
        log: &mut Log,
    ) -> RequestOutcome {
        let parent = match self.admit_group(&check.request, check.prepared) {
            Ok(parent) => parent,
            Err(outcome) => return outcome,
        };
        let Some(folder) = result.folder().filter(|folder| folder.cwd == parent.cwd) else {
            return error_outcome(
                ErrorCode::Refused,
                "Check the task folders. The parent needs a real folder without links.",
            );
        };
        let by_person = matches!(requester, DelegateRequester::Person);
        let (plans, catalog_folder, project_limit) = match self
            .plan_delegates(&mut check, &requester, &parent, result, folder)
        {
            Ok(DelegatePlans::CheckBindings) => return self.check_project_folders(peer, ProjectCheck::Assign(check)),
            Ok(DelegatePlans::Copies(orders, places)) => return self.order_copies(peer, check, orders, places),
            Ok(DelegatePlans::Ready(plans, catalog, limit)) => (plans, catalog, limit),
            Err(outcome) => return outcome,
        };
        let request = &check.request;
        let mut launches = Vec::new();
        for (choice, plan) in request.assignments.iter().zip(&plans) {
            let copy = plan.copy();
            let work = Work {
                cwd: copy.map_or(&parent.cwd, |taken| &taken.copy.working.path),
                choice,
                prompt: &request.prompt(choice),
                catalog_folder: copy.map_or(catalog_folder, |taken| Some(taken.folder)),
            };
            match self.assignment_launch(&work, plan) {
                Ok(launch) => launches.extend(launch),
                Err(outcome) => return outcome,
            }
        }
        let started_at = unix_now();
        let admission = Admission {
            by_person,
            limits: self.branch_limits(),
            project_limit,
            now: started_at,
        };
        for launch in &launches {
            self.cancel_chosen_integrations(&launch.target.thread_id);
        }
        let super::record::RecordedGroup {
            receipt,
            mut broadcasts,
            turns,
        } = match self.record().begin_group(request, folder, &plans, admission, log) {
            Ok(saved) => saved,
            Err(err) => return turn_write_failed(Vec::new(), &err, log),
        };
        for (member, plan) in plans.iter().enumerate() {
            if matches!(plan, DelegatePlan::Waits { .. }) && request.assignments[member].after.is_empty() {
                let mode = self.access_now(&request.thread, &parent.mode);
                self.turns
                    .queue_policy_changed(&receipt.tasks[member].task, check.folders.revision, mode);
            }
            if plan.copy().is_some()
                && let Some(super::instances::Slot::Updated(review)) = self.slot(request, member)
            {
                review.accept();
            }
        }
        for (launch, turn) in launches.into_iter().zip(turns) {
            broadcasts.extend(self.launch_assignment(launch, turn, started_at, log));
        }
        let mut outcome = RequestOutcome {
            reply: Some(request.receipt(receipt).into()),
            subscribe: None,
            broadcasts,
        };
        if let Some(crate::store::FleetGroup::Handoff { offer, .. }) = &request.fleet {
            self.send_handoff(peer, offer, &mut outcome);
        }
        outcome
    }

    fn assignment_launch(
        &self,
        work: &Work<'_>,
        plan: &DelegatePlan,
    ) -> Result<Option<AssignmentLaunch>, RequestOutcome> {
        let choice = work.choice;
        let (child, name, existing_session_id, mode) = match plan {
            DelegatePlan::Limited {
                child,
                name,
                session_id,
                ..
            } => (child, name, session_id, LIMITED_ACCESS.id()),
            DelegatePlan::Parent {
                child,
                name,
                mode,
                session_id,
                ..
            } => (child, name, session_id, mode.clone()),
            DelegatePlan::Paired { .. } | DelegatePlan::Waits { .. } | DelegatePlan::Refused { .. } => return Ok(None),
        };
        let mut message = SendRequest::to_thread(child, work.prompt)?;
        message.model = Some(choice.model.clone());
        message.catalog_folder = work.catalog_folder;
        let target = SendTarget {
            new_thread: existing_session_id.is_none(),
            mode_changed: !plan.access().limited() && existing_session_id.is_some(),
            existing_session_id: existing_session_id.clone(),
            effort_required: true,
            mode,
            ..SendTarget::read_only(
                child.clone(),
                &choice.instance,
                name.clone(),
                work.cwd,
                &choice.model,
                &choice.effort,
            )
        };
        Ok(Some(AssignmentLaunch {
            target,
            message,
            given: plan.access(),
        }))
    }

    fn launch_assignment(
        &mut self,
        launch: AssignmentLaunch,
        turn: u64,
        started_at: i64,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let AssignmentLaunch { target, message, given } = launch;
        let mut recorded = RecordedTurn::ready(SendOrigin::Assignment(given), &message, target, turn, started_at);
        if !given.limited() {
            recorded.prepared.access = self.access_begun(&recorded.prepared.target);
        }
        self.launch_recorded_turn(recorded, log).broadcasts
    }

    pub(super) fn checked_task_start(
        &mut self,
        check: StartCheck,
        result: &ProjectResult,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let task = check.task.clone();
        let Some(copy) = &check.copy else {
            return self.start_task(check, result, log);
        };
        let made = self.start_copy_of(&task).and_then(StartCopy::made);
        if made != Some(&**copy) {
            return Vec::new();
        }
        let broadcasts = self.start_task(check, result, log);
        self.end_start_copies(|copied| copied == task);
        broadcasts
    }

    fn start_task(&mut self, check: StartCheck, result: &ProjectResult, log: &mut Log) -> Vec<Broadcast> {
        let task = check.task.clone();
        let PlannedStart { waiting, plan, catalog } = match self.plan_start(check, result) {
            Ok(planned) => planned,
            Err(why) => return self.start_put_off(&task, why, log),
        };
        let copy = plan.copy();
        let work = Work {
            cwd: copy.map_or(&waiting.folder.cwd, |taken| &taken.copy.working.path),
            choice: &waiting.assignment,
            prompt: &waiting.prompt(),
            catalog_folder: copy.map_or(catalog, |taken| Some(taken.folder)),
        };
        let launch = match self.assignment_launch(&work, &plan) {
            Ok(Some(launch)) => launch,
            Ok(None) => return Vec::new(),
            Err(outcome) => return self.start_put_off(&task, outcome.into(), log),
        };
        let now = unix_now();
        let limit = self.assignment_limit(waiting.project.as_deref());
        self.cancel_chosen_integrations(&launch.target.thread_id);
        match self.record().begin_waiting(&task, &plan, now, limit, log) {
            Ok(Some((turn, mut broadcasts))) => {
                broadcasts.extend(self.launch_assignment(launch, turn, now, log));
                broadcasts
            }
            Ok(None) => Vec::new(),
            Err(err) => {
                let copied = plan.copy().is_some();
                let broadcasts = self.start_put_off(&task, NoStart::Unsaved(err), log);
                if copied {
                    self.turns.copies_again(&task, false, std::time::Instant::now());
                }
                broadcasts
            }
        }
    }

    pub(super) fn launch_recovery(
        &mut self,
        check: RecoveryCheck,
        result: &ProjectResult,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(folder) = result.folder() else {
            return error_outcome(
                ErrorCode::Refused,
                "Check the parent’s folder before resuming assignments.",
            );
        };
        let checked = match self.plan_recovery(&check, result, folder) {
            Ok(checked) => checked,
            Err(NoRecovery::Unread(reads)) => {
                self.wait_for_models(check.client, ClientRequest::RecoverTasks(*check.request), reads);
                return RequestOutcome::default();
            }
            Err(NoRecovery::Refused(outcome)) => return outcome,
        };
        let RecoveryCheck { request, parent, .. } = check;
        let plan = checked.plan;
        let mut launches = Vec::new();
        for (saved, name) in plan.turns.iter().zip(checked.names) {
            let mut message = match SendRequest::to_thread(&saved.child.thread, &saved.message) {
                Ok(message) => message,
                Err(outcome) => return outcome,
            };
            message.model = Some(saved.model.clone());
            message.catalog_folder = checked.catalog;
            let target = SendTarget {
                recovery: Some(Box::new(RecoveryBinding {
                    thread: request.thread.clone(),
                    project: plan.project.clone(),
                    saved: (*parent).clone(),
                    child_key: saved.continuation_key.clone(),
                })),
                existing_session_id: saved.session.clone().filter(|_| !saved.session_empty),
                effort_required: true,
                ..SendTarget::read_only(
                    saved.child.thread.clone(),
                    &saved.instance,
                    name,
                    &folder.cwd,
                    &saved.model,
                    &saved.effort,
                )
            };
            launches.push((target, message, saved.access));
        }
        let now = unix_now();
        let admission = Admission {
            by_person: true,
            limits: self.branch_limits(),
            project_limit: checked.project_limit,
            now,
        };
        for (target, _, _) in &launches {
            self.cancel_chosen_integrations(&target.thread_id);
        }
        let turns = match self.record().begin_recovery(&request, folder, &plan, admission) {
            Ok(turns) => turns,
            Err(err) => return turn_write_failed(Vec::new(), &err, log),
        };
        let mut broadcasts = self.recorded().recovery_changes(log);
        if plan.turns.is_empty() {
            self.record().keep_return(plan.target, false);
        }
        for ((target, message, given), turn) in launches.into_iter().zip(turns) {
            let recorded = RecordedTurn::ready(SendOrigin::Assignment(given), &message, target, turn, now);
            broadcasts.extend(self.launch_recorded_turn(recorded, log).broadcasts);
        }
        RequestOutcome {
            reply: Some(WireReply::Ok.into()),
            subscribe: None,
            broadcasts,
        }
    }

    fn recheck_after_pause(&self, thread: &str) -> bool {
        self.turns.has_open_task(thread)
            && match self.recorded().task_for_child(thread) {
                Ok(Some((_, task))) => task.pause.is_some() && !task.access.limited(),
                Ok(None) | Err(_) => true,
            }
    }

    fn launch_recorded_turn(&mut self, recorded: RecordedTurn<'_>, log: &mut Log) -> RequestOutcome {
        let RecordedTurn { prepared, files, turn } = recorded;
        let PreparedTurn {
            mut message,
            launch,
            origin,
            parked_assignment,
            reminder,
            reminder_handoff,
            request,
            mut target,
            attached,
            access,
            reconnect,
            pre_resolved_cfg,
            ..
        } = prepared;
        let mut broadcasts = std::mem::take(&mut target.pre_turn_broadcasts);
        let thread_key = HarnessKey::Thread(target.thread_id.clone());
        if !target.new_thread && !matches!(origin, SendOrigin::Client(client) if client.caller == SendCaller::Person) {
            broadcasts.extend(self.end_scheduled_retries(&target.thread_id, log));
        }
        if request.retry.is_some() && request.origin == Some(TurnOrigin::Wait) {
            broadcasts.extend(self.retried_wait(&target.thread_id, turn, &request.text, log));
        }
        let msg_event = match origin {
            SendOrigin::Wait(wait) if request.retry.is_none() => EventFrame::WaitMessage(Box::new(WaitMessage {
                thread: target.thread_id.clone(),
                turn,
                text: message.text.to_string(),
                origin: TurnOrigin::Wait,
                wait: wait.id.clone(),
            })),
            _ => WireEvent::Message {
                thread: target.thread_id.clone(),
                turn,
                text: message.text.to_string(),
                origin: match origin {
                    SendOrigin::Assignment(_) => Some(TurnOrigin::Assignment),
                    SendOrigin::Launch { record, .. } if record.source.is_some() => Some(TurnOrigin::Launch),
                    SendOrigin::TaskResult(..) => Some(TurnOrigin::TaskResult),
                    _ => request.origin.clone(),
                },
                images: files.images.clone(),
                documents: files.documents.clone(),
                delegate: request.resolved_delegate.clone(),
                sender: self
                    .recorded()
                    .message_sender(&target.thread_id, turn)
                    .unwrap_or_else(|error| {
                        store_failed(log, &error);
                        None
                    }),
            }
            .into(),
        };
        if target.mode_changed {
            broadcasts.push(thread_updated(
                &target.thread_id,
                ThreadChange {
                    mode: Some(target.mode.clone()),
                    ..ThreadChange::default()
                },
            ));
        }
        // Persist the requested effort and switches upfront; on_choice_set_failed reverts them if refused.
        if target.effort_changed {
            broadcasts.extend(self.save_effort(&target.thread_id, target.desired_effort.as_deref(), log));
        }
        broadcasts.extend(self.save_switches(&target.thread_id, &target.switches, log));
        if !matches!(
            origin,
            SendOrigin::Assignment(_)
                | SendOrigin::TaskResult(..)
                | SendOrigin::PrivateInput { .. }
                | SendOrigin::Launch { .. }
                | SendOrigin::Action { .. }
        ) {
            self.remember_send_pick(&target, request, log);
        }
        broadcasts.push(Broadcast {
            thread_id: target.thread_id.clone(),
            message: msg_event,
        });
        if target.new_thread && launch.is_none() && !matches!(origin, SendOrigin::Assignment(_)) {
            broadcasts.extend(self.ask_for_first_title(
                &target.thread_id,
                super::titles::FirstTitleAt::FirstMessage,
                log,
            ));
        }

        let session = target.move_commit.is_none().then_some(target.thread_id.as_str());
        let is_slash = !request.has_quotes && self.has_harness_command(session, &target.instance_id, &request.text);
        let scheduled_retry = matches!(origin, SendOrigin::Wait(_)) && request.retry.is_some();
        let defer_goals = target.needs_handoff
            && !origin.is_person_message()
            && !scheduled_retry
            && self.recorded().has_open_goals(&target.thread_id).unwrap_or(true);
        let handoff_prompt = if target.new_thread || is_slash || defer_goals {
            None
        } else if let Some(ref mc) = target.move_commit {
            if mc.shared_resume {
                None
            } else {
                let kind = target
                    .handoff_kind
                    .map_or(HandoffKind::Harness, |cur| cur.combine(HandoffKind::Harness));
                self.render_handoff_for_turn(
                    &target.thread_id,
                    turn,
                    &target.cwd,
                    &target.harness_name,
                    kind,
                    Some(&mc.from_harness_name),
                )
            }
        } else if target.needs_handoff {
            let kind = target.handoff_kind.unwrap_or(HandoffKind::Project);
            self.render_handoff_for_turn(
                &target.thread_id,
                turn,
                &target.cwd,
                &target.harness_name,
                kind,
                target.handoff_from_harness.as_deref(),
            )
        } else {
            None
        };

        if target.move_commit.is_some() {
            self.reset_thread_for_harness_move(&target.thread_id, log);
        } else {
            self.flush_pending_session_reset(&target.thread_id);
        }

        self.secret_files().accept_message(&mut message, turn, None);
        if let Some(id) = &request.queued_id {
            self.secret_files().start_queued(id, turn);
        }

        if let Some(alias) = attached.pending_alias
            && let Some(evicted_alias) = self.turns.insert_pending_share_alias(target.thread_id.clone(), alias)
        {
            self.revoke_alias_shares(&evicted_alias);
        }

        let ordinary = matches!(origin, SendOrigin::Assignment(DelegateAccess::Parent));
        let rechecks =
            request.recheck.is_some() && matches!(self.recorded().read_only_thread(&target.thread_id), Ok(None));
        let task_context = if ordinary || rechecks {
            Some(TaskContext::Delegate)
        } else if reminder_handoff.is_some()
            || (target.move_commit.is_some() || target.needs_handoff && !defer_goals)
                && self.recorded().needs_parent_handoff(&target.thread_id).unwrap_or(true)
        {
            Some(TaskContext::Handoff(parked_assignment))
        } else if matches!(origin, SendOrigin::TaskResult(..))
            && !matches!(self.recorded().read_only_thread(&target.thread_id), Ok(Some(_)))
        {
            Some(TaskContext::Report(parked_assignment))
        } else if parked_assignment.is_some()
            || matches!(
                origin,
                SendOrigin::PrivateInput { .. } | SendOrigin::Wait(_) | SendOrigin::Queued { .. }
            ) && self.recheck_after_pause(&target.thread_id)
        {
            Some(TaskContext::FollowUp(parked_assignment))
        } else {
            None
        };
        let handoff_pending = handoff_prompt.is_some()
            || !is_slash
                && !defer_goals
                && (target.handoff_kind == Some(HandoffKind::Tasks)
                    || matches!(task_context, Some(TaskContext::Handoff(_))));
        if reconnect
            && let Some(session) = target.existing_session_id.as_deref()
            && self.lost_idle_connection(&thread_key, &target.instance_id, session)
        {
            self.stop_harness_slot(&thread_key, "after losing the route to the Model", log);
        }
        self.clear_idle_since(&thread_key);
        if origin.uses_surface() || !attached.audits.is_empty() {
            self.turns.shares_mut().turn_reached_fulcrum(&target.thread_id);
        }
        if self.limited_slot(&target.thread_id).is_some() {
            self.stop_harness_slot(&thread_key, "to verify the read-only session again", log);
        }
        let harness_start = if target.handoff_kind == Some(HandoffKind::Paired) && !is_slash && handoff_prompt.is_none()
        {
            Err("Lever could not read the moved conversation. No message was sent.".into())
        } else if target.handoff_kind == Some(HandoffKind::Fork) && !is_slash && handoff_prompt.is_none() {
            Err("Lever could not read the saved fork history. No message was sent.".into())
        } else {
            self.ensure_harness_with_config(thread_key, &target.instance_id, pre_resolved_cfg, log)
        };
        let folder = launch
            .as_ref()
            .and_then(|start| start.fingerprint)
            .or(request.catalog_folder);
        if harness_start.is_ok() {
            self.note_starting_session_folder(&target.thread_id, folder);
        }
        let starts_with = if target.new_thread {
            target.switches.clone()
        } else {
            Default::default()
        };
        let given_by_person = ordinary && self.recorded().person_gave_work(&target.thread_id);
        self.turns.begin_working_turn(
            target.thread_id.clone(),
            WorkingTurn {
                reminder,
                reminder_handoff,
                reminder_retry: None,
                launch,
                system_copy: None,
                turn,
                message: message.text.into_owned(),
                harness_command: is_slash,
                has_quotes: request.has_quotes,
                from_person: origin.is_person_message(),
                scheduled_retry,
                given_by_person,
                private_outcomes: None,
                private_input: match origin {
                    SendOrigin::PrivateInput { request, .. } => Some(request.to_owned()),
                    _ => None,
                },
                wait_spec: match origin {
                    SendOrigin::Wait(wait)
                        if !matches!(
                            self.recorded().goal_turn(&target.thread_id, turn),
                            Ok(crate::store::GoalTurn::Unscoped)
                        ) =>
                    {
                        Some(wait.spec.clone())
                    }
                    _ => None,
                },
                recovery: target.recovery,
                delivery: match origin {
                    SendOrigin::Action { permit, peer } => Some(Box::new(ThreadDelivery {
                        permit: permit.clone(),
                        check: Default::default(),
                        peer,
                    })),
                    _ => None,
                },
                handoff_prompt,
                handoff_pending,
                move_commit: target.move_commit,
                task_context,
                instructions: Default::default(),
                share_prompt: attached.prompt,
                share_images: attached.images,
                share_audits: attached.audits,
                user_images: files.images,
                user_documents: files.documents,
                delegate: request.resolved_delegate.clone(),
                cwd: target.cwd,
                folder,
                existing_session_id: target.existing_session_id,
                model_inherited: target.new_thread
                    && request.model.is_none()
                    && !request.expected_start.as_ref().is_some_and(|start| {
                        start.model.is_some()
                            && start.applies_to(&target.instance_id, self.default_instance_id().as_deref())
                    }),
                desired_model: target.desired_model,
                model_before_switch: None,
                desired_effort: target.desired_effort,
                effort_required: target.effort_required,
                desired_switches: target.switches,
                mode: target.mode,
                access,
                auto_verified: false,
                dispatch: TurnDispatch::WaitingForInit,
                unsaved: false,
                stop_asked: None,
                heard_before_prompt: false,
                handoff_receipts: BTreeMap::new(),
                reads: Vec::new(),
                search: None,
                notices: Default::default(),
            },
        );

        if let Err(err) = harness_start {
            broadcasts.extend(self.fail_turn(&target.thread_id, turn, err, log));
        } else if self
            .thread_harness(&target.thread_id)
            .is_some_and(|h| h.is_initialized() && !h.has_background_archive())
        {
            broadcasts.extend(self.dispatch_turn(&target.thread_id, log));
        } else {
            self.invalidate_held_isolation_checks();
        }

        RequestOutcome {
            reply: Some(
                WireReply::Sent {
                    thread: target.thread_id.clone(),
                    turn,
                    switches: starts_with,
                }
                .into(),
            ),
            subscribe: origin.is_person_message().then_some(target.thread_id),
            broadcasts,
        }
    }

    fn remember_send_pick(&mut self, target: &SendTarget, request: &SendRequest, log: &mut Log) {
        if target.new_thread && request.expected_start.as_ref().is_some_and(|start| !start.is_empty()) {
            return;
        }
        if target.new_thread && !target.model_gave_way {
            self.update_last_pick(
                Some(&target.instance_id),
                target.desired_model.as_deref(),
                target.desired_effort.as_deref().map(Some),
                log,
            );
        } else if request.instance.is_some() || request.model.is_some() || request.effort.is_some() {
            let pick_model = if request.instance.is_some() && !target.model_gave_way {
                target.desired_model.as_deref()
            } else {
                request.model.as_deref()
            };
            let pick_effort = if request.instance.is_some() && !target.model_gave_way {
                Some(target.desired_effort.as_deref())
            } else {
                request.effort.as_deref().map(Some)
            };
            self.update_last_pick(Some(&target.instance_id), pick_model, pick_effort, log);
        }
    }
}

fn parent_reply(thread: String, parent: Option<ResumedWire>) -> RequestOutcome {
    let subscribe = parent.as_ref().map(|parent| parent.thread.clone());
    RequestOutcome {
        subscribe,
        reply: Some(
            WireReply::TaskParent {
                thread,
                parent: parent.map(Box::new),
            }
            .into(),
        ),
        broadcasts: Vec::new(),
    }
}

fn refusal(reply: Option<&ReplyFrame>, unexplained: &'static str) -> crate::harness::Failure {
    let Some(reason) = reply.and_then(ReplyFrame::refusal_message) else {
        return unexplained.into();
    };
    crate::harness::Failure {
        ours: reply.and_then(ReplyFrame::refusal_code) == Some(&ErrorCode::Refused),
        ..reason.to_owned().into()
    }
}

fn folder_unchecked() -> crate::harness::Failure {
    crate::harness::Failure::passing(
        crate::harness::task_failure::FOLDER_CHECK,
        crowbar_protocol::lever::StartFailure::FolderCheck,
    )
}

fn turn_write_failed(broadcasts: Vec<Broadcast>, err: &str, log: &mut Log) -> RequestOutcome {
    store_failed(log, err);
    let mut outcome = error_outcome(ErrorCode::StorageError, err);
    outcome.broadcasts = broadcasts;
    outcome
}
