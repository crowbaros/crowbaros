//! Active turn state, dispatch, Stop handling, update routing, and activity tracking.

mod access;
mod changes;
mod instructions;
mod launches;
mod recovery;
mod retries;
mod rows;
mod search;
mod system_copy;

use super::command_process::{ReportOpening, ReportedProcess};
use super::compaction::{COMPACT, Candidate};
use super::journal::HelperStop;
use super::notices::{Notices, PendingNotice};
use super::secrets::{CallReply, OutputRedactor, Secrets};
use super::share_ledger::ShareLedger;
use super::shares::{AttachedShareImage, WaitingShare};
use super::wire::{
    ACTIVITY, Broadcast, HARNESS_EXITED_SOURCE, NOT_SENT_MESSAGE, PeerReply, ReplyFrame, ThreadChange, TurnEnd,
    UNSAVED_MESSAGE, UNSAVED_SESSION_MESSAGE, error_reply, refusal_about, share_request_event, store_failed,
    subagent_event, thread_moved, thread_updated, turn_ended, turn_shares_event, unix_now,
};
use super::{HarnessKey, Service};
use crate::harness::{Failure, Harness, LaunchEvent, OwnTurnSource, SubagentLaunch, task_failure};
use crate::log::Log;
use crate::store::{
    AttachedDelegate, CommitThreadMove, HandoffKind, NewThreadMove, QueuedRecord, RequestRecord, RetiredSession,
    Speaker, SubagentRecord, ThreadMeta, ThreadPlace,
};
use crowbar_protocol::lever::{
    ActState, ChangeSummary, CompactionState, DelegateAccess, ErrorCode, Event as WireEvent, FailureCause, HarnessKind,
    RequestState, ShareAudit, ShareRequestState, StartFailure, SubagentState, TaskSummary, TurnDelegate, TurnOrigin,
    TurnState,
};
pub(super) use instructions::{Given, SessionStart};
pub(super) use launches::Source;
use launches::{ParentStop, RecoveredCommand, ReportActivity, SessionLaunches, UnrecordedReport};
use retries::AfterFailure;
pub(super) use retries::{Missing, NextRead};
pub(super) use search::{SearchAccess, SearchHits, SearchPage, SearchRecipient};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque, hash_map};
use std::time::{Duration, Instant};
pub(super) use system_copy::COPY_SAVE_FAILED;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum TaskContext {
    FollowUp(Option<u64>),
    Handoff(Option<u64>),
    Report(Option<u64>),
    Delegate,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum HarnessStart {
    Continue,
    Separate,
    Stopping,
}

pub(super) struct SubagentSteer {
    pub(super) peer: u64,
    pub(super) thread: String,
    pub(super) turn: u64,
    pub(super) id: String,
    pub(super) text: String,
    pub(super) deadline: Instant,
}

pub(super) enum TurnDispatch {
    WaitingForInit,
    /// A start of an assignment failed before its prompt was sent. No harness
    /// runs until the next one.
    WaitingToStartAgain {
        due: Instant,
    },
    WaitingForAuthorization {
        session: String,
        tasks: Option<String>,
    },
    WaitingForPromptAccess {
        session_id: String,
    },
    ReadyForFolderCheck,
    CheckingFolder,
    WaitingForSession,
    WaitingForModel,
    WaitingForEffort,
    WaitingForSwitches,
    WaitingForMode,
    ChoosingAccess,
    WaitingForChanges,
    WaitingForReport,
    /// The prompt is ready, and waits while a subagent of the thread asks:
    /// harnesses with `holds_prompt_during_subagent_request` (e.g. OpenCode
    /// 2.4.1) strand a subagent's request on a new prompt.
    WaitingForSubagentAnswer,
    PromptInFlight {
        session_id: String,
    },
    /// A turn the harness began itself, as when a subagent's report wakes its
    /// parent session: no prompt is in flight, and none ends it. It ends when
    /// the harness has been quiet for `wake_quiet`, when the person sends a
    /// message, which the harness takes into the work it is doing, or when
    /// the person stops it.
    HarnessStarted {
        session_id: String,
        report_from: Option<u64>,
        waiting: Option<Box<WorkingTurn>>,
        last_heard: Instant,
        /// The turn's acts the harness says still work.
        open_acts: HashSet<String>,
    },
}

/// Cross-harness move metadata carried by a working turn until its new session
/// is established and committed atomically.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct PendingMoveCommit {
    pub(super) from_instance: String,
    pub(super) from_harness_name: String,
    pub(super) from_kind: Option<HarnessKind>,
    pub(super) from_accent: Option<String>,
    pub(super) from_model: Option<String>,
    pub(super) to_instance: String,
    pub(super) to_harness_name: String,
    pub(super) to_kind: Option<HarnessKind>,
    pub(super) to_accent: Option<String>,
    pub(super) to_model: Option<String>,
    pub(super) old_session_id: Option<String>,
    pub(super) old_continuation_key: Option<String>,
    pub(super) mode_changed_to: Option<String>,
    pub(super) shared_resume: bool,
    pub(super) retried_fresh: bool,
    pub(super) committed: bool,
    pub(super) had_needs_history: bool,
    pub(super) confirmed_access: Option<(String, String)>,
    pub(super) ready_session: Option<String>,
}

impl PendingMoveCommit {
    pub(super) fn matches_session(&self, meta: &ThreadMeta, instance: &str, session: &str, configured: bool) -> bool {
        meta.has_pending_move()
            && meta.session_instance.as_deref() == Some(&self.from_instance)
            && self.old_session_id.as_deref() == meta.harness_session_id.as_deref().filter(|sid| !sid.is_empty())
            && self.to_instance == instance
            && self.ready_session.as_deref() == Some(session)
            && (!configured || self.confirmed_access.as_ref().is_some_and(|(sid, _)| sid == session))
    }
}

pub(super) struct LaunchStart {
    pub(super) independent: bool,
    pub(super) project_baseline: Option<String>,
    pub(super) instance: String,
    pub(super) cwd: String,
    pub(super) session: Option<crate::harness::LaunchSession>,
    pub(super) fingerprint: Option<crate::project::FolderFingerprint>,
    pub(super) revision: u64,
}

pub(super) struct ThreadDelivery {
    pub(super) permit: super::thread_access::ThreadPermit,
    pub(super) check: super::thread_access::PermissionCheck,
    pub(super) peer: Option<u64>,
}

pub(super) struct RecoveryBinding {
    pub(super) thread: String,
    pub(super) project: Option<String>,
    pub(super) saved: ThreadMeta,
    pub(super) child_key: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) struct TurnStop {
    asked: Instant,
    whole_thread: bool,
}

pub(super) struct WorkingTurn {
    pub(super) system_copy: Option<Box<system_copy::CopySession>>,
    pub(super) recovery: Option<Box<RecoveryBinding>>,
    pub(super) wait_spec: Option<String>,
    pub(super) private_input: Option<String>,
    pub(super) private_outcomes: Option<String>,
    pub(super) delivery: Option<Box<ThreadDelivery>>,
    pub(super) launch: Option<Box<LaunchStart>>,
    pub(super) turn: u64,
    pub(super) message: String,
    pub(super) harness_command: bool,
    pub(super) has_quotes: bool,
    pub(super) from_person: bool,
    pub(super) scheduled_retry: bool,
    pub(super) given_by_person: bool,
    /// Bounded prior thread history handed to a fresh session when the thread
    /// moved to a new project folder. Kept apart from `context_prompt` so it
    /// is never recorded as desktop context.
    pub(super) handoff_prompt: Option<String>,
    /// True while this turn carries a pending `<thread-history>` handoff that
    /// the harness has not yet acknowledged; cleared in SQLite only once the
    /// harness answers or finishes the prompt so an early crash retries it.
    pub(super) handoff_pending: bool,
    /// Cross-harness move being committed with this turn, if any.
    pub(super) move_commit: Option<PendingMoveCommit>,
    pub(super) task_context: Option<TaskContext>,
    pub(super) instructions: SessionStart,
    /// Fenced explicit Share content fetched from Fulcrum once on send (held
    /// in memory only — never persisted to SQLite).
    pub(super) share_prompt: Option<String>,
    /// Attached image blocks from explicit Shares (held in memory only).
    pub(super) share_images: Vec<AttachedShareImage>,
    /// Lightweight audit metadata for explicit Shares attached to this turn.
    pub(super) share_audits: Vec<ShareAudit>,
    /// Persisted user-attached images for this turn.
    pub(super) user_images: Vec<crowbar_protocol::lever::ImageAttachmentWire>,
    /// Persisted user-attached documents for this turn.
    pub(super) user_documents: Vec<crowbar_protocol::lever::DocumentAttachmentWire>,
    /// Persisted delegate target named on this turn by the person, if any.
    pub(super) delegate: Option<TurnDelegate>,
    pub(super) cwd: String,
    /// The folder as it was checked for this turn's session.
    pub(super) folder: Option<crate::project::FolderFingerprint>,
    pub(super) existing_session_id: Option<String>,
    pub(super) desired_model: Option<String>,
    /// `desired_model` is the one a new thread took without asking for it,
    /// which gives way to the default of the thread's directory.
    pub(super) model_inherited: bool,
    /// The Model the session was on when Lever asked it to change to
    /// `desired_model`.
    pub(super) model_before_switch: Option<String>,
    /// The thread's effort, which the session is set to before the prompt
    /// when its Model offers it.
    pub(super) desired_effort: Option<String>,
    pub(super) effort_required: bool,
    pub(super) desired_switches: crate::harness::Switches,
    /// The thread's mode, which the session is set to before the prompt.
    pub(super) mode: String,
    pub(super) access: Option<String>,
    pub(super) auto_verified: bool,
    pub(super) dispatch: TurnDispatch,
    /// Something of this turn did not reach the database.
    pub(super) unsaved: bool,
    /// When the person asked to stop this turn and the harness was told.
    pub(super) stop_asked: Option<TurnStop>,
    /// The harness said something in this turn before its prompt went out:
    /// the person's message took over what it was doing.
    pub(super) heard_before_prompt: bool,
    pub(super) handoff_receipts: BTreeMap<String, (String, String)>,
    pub(super) reads: Vec<ThreadRead>,
    pub(super) search: Option<Box<SearchAccess>>,
    pub(super) notices: Notices,
}

pub(super) struct ThreadRead {
    pub(super) searched: bool,
    pub(super) request: String,
    pub(super) asking: String,
    pub(super) target: String,
    pub(super) from: ThreadPlace,
    pub(super) to: ThreadPlace,
}

impl WorkingTurn {
    pub(super) fn carries_persons_goals(&self) -> bool {
        self.from_person || self.scheduled_retry
    }

    pub(super) fn needs_return_folder(&self) -> bool {
        self.wait_spec.is_some() || self.private_input.is_some() && self.folder.is_some()
    }

    fn needs_folder_check(&self) -> bool {
        self.task_context.is_some() || self.launch.is_some() || self.needs_return_folder()
    }

    pub(super) fn is_follow_up(&self) -> bool {
        matches!(self.task_context, Some(TaskContext::FollowUp(_)))
    }

    pub(super) fn is_handoff(&self) -> bool {
        matches!(self.task_context, Some(TaskContext::Handoff(_)))
    }

    pub(super) fn parked_assignment(&self) -> Option<u64> {
        match self.task_context {
            Some(TaskContext::FollowUp(turn) | TaskContext::Report(turn) | TaskContext::Handoff(turn)) => turn,
            _ => None,
        }
    }

    pub(super) fn pause_prompt(&mut self, limited: bool) {
        match &mut self.dispatch {
            TurnDispatch::PromptInFlight { .. } => return,
            TurnDispatch::HarnessStarted { waiting, .. } => {
                if let Some(prompt) = waiting {
                    prompt.pause_prompt(limited);
                }
                return;
            }
            TurnDispatch::CheckingFolder => self.dispatch = TurnDispatch::ReadyForFolderCheck,
            _ => {}
        }
        if let Some(session) = self.system_copy.as_mut() {
            session.invalidate();
        }
        if !limited && self.task_context.is_none() && self.delivery.is_none() {
            self.task_context = Some(TaskContext::FollowUp(None));
        }
    }

    fn release_follow_up(&mut self) -> Option<u64> {
        if let TurnDispatch::HarnessStarted { waiting, .. } = &mut self.dispatch {
            return waiting.as_mut()?.release_follow_up();
        }
        let checking = matches!(self.dispatch, TurnDispatch::CheckingFolder);
        match &mut self.task_context {
            Some(TaskContext::FollowUp(_)) => {
                self.task_context = None;
                if checking || matches!(self.dispatch, TurnDispatch::ReadyForFolderCheck) {
                    self.dispatch = TurnDispatch::WaitingForReport;
                }
            }
            Some(TaskContext::Report(assignment) | TaskContext::Handoff(assignment @ Some(_))) => {
                *assignment = None;
                if checking {
                    self.dispatch = TurnDispatch::ReadyForFolderCheck;
                }
            }
            _ => return None,
        }
        checking.then_some(self.turn)
    }

    pub(super) fn waiting_prompt(&self) -> Option<&WorkingTurn> {
        match &self.dispatch {
            TurnDispatch::HarnessStarted { waiting, .. } => waiting.as_deref(),
            _ => None,
        }
    }

    fn covered_by_stop(&self, requested: Option<u64>) -> bool {
        self.stop_asked.is_some() || requested.is_none_or(|turn| turn == self.turn)
    }

    pub(super) fn stop_time(&self) -> Option<Instant> {
        self.stop_asked.map(|stop| stop.asked)
    }

    pub(super) fn stopped_and_quiet(&self, last_heard: Instant, timeout: Duration) -> bool {
        self.stop_asked
            .is_some_and(|stop| stop.asked.elapsed() >= timeout && last_heard <= stop.asked)
    }

    fn request_stop(&mut self, whole_thread: bool, asked: Instant) -> bool {
        match &mut self.stop_asked {
            None => {
                self.stop_asked = Some(TurnStop { asked, whole_thread });
                true
            }
            Some(stop) if whole_thread && !stop.whole_thread => {
                stop.whole_thread = true;
                true
            }
            Some(_) => false,
        }
    }

    fn take_waiting_prompt(&mut self, requested: Option<u64>) -> Option<Box<WorkingTurn>> {
        let TurnDispatch::HarnessStarted { waiting, .. } = &mut self.dispatch else {
            return None;
        };
        waiting.take_if(|prompt| requested.is_none_or(|turn| turn == prompt.turn))
    }

    pub(super) fn harness(turn: u64, meta: ThreadMeta, dispatch: TurnDispatch) -> Self {
        Self {
            system_copy: None,
            turn,
            message: String::new(),
            harness_command: false,
            has_quotes: false,
            recovery: None,
            wait_spec: None,
            private_input: None,
            private_outcomes: None,
            delivery: None,
            from_person: false,
            scheduled_retry: false,
            given_by_person: false,
            handoff_prompt: None,
            handoff_pending: false,
            move_commit: None,
            task_context: None,
            instructions: SessionStart::default(),
            launch: None,
            share_prompt: None,
            share_images: Vec::new(),
            share_audits: Vec::new(),
            user_images: Vec::new(),
            user_documents: Vec::new(),
            delegate: None,
            cwd: meta.cwd,
            folder: None,
            existing_session_id: meta.harness_session_id,
            desired_model: None,
            model_inherited: false,
            model_before_switch: None,
            desired_effort: None,
            effort_required: false,
            desired_switches: Default::default(),
            mode: meta.mode,
            access: None,
            auto_verified: false,
            dispatch,
            unsaved: false,
            stop_asked: None,
            heard_before_prompt: false,
            handoff_receipts: BTreeMap::new(),
            reads: Vec::new(),
            search: None,
            notices: Notices::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RequestTarget {
    Access,
    Harness(u64),
    Bridge(u64),
    DeferredSecret,
}

pub(super) struct Waiting {
    pub(super) target: RequestTarget,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    /// The request as the record has it, so how it ends can be said though
    /// the database takes nothing.
    pub(super) record: RequestRecord,
}

pub(super) struct SubagentUpdate<'a> {
    pub(super) title: Option<&'a str>,
    pub(super) state: Option<SubagentState>,
    pub(super) error: Option<&'a str>,
    pub(super) launch: Option<SubagentLaunch>,
}

#[derive(Clone)]
pub(super) struct ReportHelper {
    pub(super) source: Source,
    pub(super) state: SubagentState,
    pub(super) title: Option<String>,
    pub(super) error: Option<String>,
    pub(super) launch: Option<SubagentLaunch>,
}

pub(super) struct SessionTurn {
    pub(super) turn: u64,
    pub(super) matched: Vec<u64>,
    pub(super) helpers: BTreeMap<String, ReportHelper>,
}

impl SessionTurn {
    fn new(turn: u64) -> Self {
        Self {
            turn,
            matched: Vec::new(),
            helpers: BTreeMap::new(),
        }
    }
}

/// A subagent currently working on a thread, tracked so the thread stays
/// working and the harness stays alive even after the parent turn ends.
pub(super) struct WorkingSubagent {
    pub(super) parent: Option<String>,
    pub(super) controls: Option<crowbar_protocol::lever::SubagentControls>,
    pub(super) cancelled_run: Option<u64>,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) subagent_id: String,
    pub(super) harness_session_id: String,
    pub(super) title: String,
    pub(super) started: i64,
    pub(super) stop_asked: Option<HelperStop>,
    /// Whether the store last saved that a Stop was asked, once it saved either.
    pub(super) stop_saved: Option<bool>,
}

impl WorkingSubagent {
    pub(super) fn is_stopping(&self) -> bool {
        self.stop_asked.is_some() || self.controls.as_ref().is_some_and(|c| c.stopping)
    }

    fn requested_stop(&self) -> Option<HelperStop> {
        self.stop_asked
            .or_else(|| self.is_stopping().then(HelperStop::individual))
    }

    pub(super) fn thread_stop(&self) -> Option<Instant> {
        self.stop_asked.and_then(HelperStop::thread_time)
    }
}

#[derive(Default)]
struct HelperStops {
    matched: HashSet<String>,
    sessions: Vec<String>,
}

impl HelperStops {
    fn include(&mut self, sub: &mut WorkingSubagent, now: Instant) {
        self.matched.insert(sub.subagent_id.clone());
        if !sub.is_stopping() {
            self.sessions.push(sub.harness_session_id.clone());
        }
        if sub.thread_stop().is_none() {
            sub.stop_asked = Some(HelperStop::Thread(now));
        }
    }
}

pub(super) struct PendingHelper<'a> {
    pub(super) id: &'a str,
    pub(super) current_session: Option<&'a str>,
    pub(super) turn: u64,
    pub(super) stop: Option<HelperStop>,
}

struct SubagentRun {
    subagent_id: String,
    launches: Vec<u64>,
    turn: u64,
    stop: SubagentStop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SubagentStop {
    CheckRecord,
    NotAsked,
    Asked(HelperStop),
    Released(HelperStop),
}

impl SubagentStop {
    fn from_request(request: Option<HelperStop>) -> Self {
        request.map_or(Self::NotAsked, Self::Asked)
    }

    fn requested_stop(self) -> Option<HelperStop> {
        match self {
            Self::Asked(scope) | Self::Released(scope) => Some(scope),
            Self::CheckRecord | Self::NotAsked => None,
        }
    }

    fn ask(&mut self, scope: HelperStop) {
        *self = Self::from_request(HelperStop::combine(self.requested_stop(), Some(scope)));
    }
}

/// A message steered into a thread's turn under way, whose taking the
/// harness has yet to answer.
pub(super) struct PendingSteer {
    pub(super) checking_queue: bool,
    /// Lever's number for it, which the harness's answer comes with.
    pub(super) steer: u64,
    pub(super) caller: super::SendCaller,
    /// Peer waiting for the reply, or `None` if it went away.
    pub(super) peer_id: Option<u64>,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) text: String,
    /// Lightweight audit metadata for explicit Shares attached to this steer.
    pub(super) shares: Vec<ShareAudit>,
    /// Pre-strip audit metadata preserved for `queue_untaken` fallback in case
    /// volatile capture storage failed on steer dispatch but succeeds on drain.
    pub(super) pre_strip_shares: Vec<ShareAudit>,
    /// In-memory share prompt block kept so a steer that falls back to the
    /// queue retains its exact send-time clipboard/selection payload.
    pub(super) share_prompt: Option<String>,
    /// In-memory share images kept so a steer that falls back to the queue
    /// retains its exact send-time clipboard/capture image payload.
    pub(super) share_images: Vec<AttachedShareImage>,
    /// Persisted user-attached images carried by this steer.
    pub(super) images: Vec<crowbar_protocol::lever::ImageAttachmentWire>,
    /// Persisted user-attached documents carried by this steer.
    pub(super) documents: Vec<crowbar_protocol::lever::DocumentAttachmentWire>,
    /// The person stopped its turn before the harness answered: a message
    /// the harness did not take is dropped, not queued.
    pub(super) stopped: bool,
    /// Its place in the thread's queue, kept until the harness answers, so a
    /// message it did not take waits ahead of those sent after it.
    pub(super) queued: QueuedRecord,
}

/// What a message asks of its thread besides its text.
pub(super) struct Wanted<'a> {
    pub(super) mode: Option<&'a str>,
    pub(super) model: Option<&'a str>,
    pub(super) effort: Option<&'a str>,
    pub(super) switches: Option<&'a crate::harness::Switches>,
}

impl Wanted<'_> {
    /// Whether it asks for a mode, Model, effort, or switch the thread is
    /// not at.
    pub(super) fn changes(&self, meta: &ThreadMeta) -> bool {
        self.mode.is_some_and(|m| m != meta.mode)
            || self.model.is_some_and(|m| meta.model.as_deref() != Some(m))
            || self.effort.is_some_and(|e| meta.effort.as_deref() != Some(e))
            || self.switches.is_some_and(|s| {
                s.iter()
                    .any(|(id, on)| *on != meta.switches.get(id).is_some_and(|now| *now))
            })
    }
}

pub(super) struct DeleteTarget {
    pub(super) instance_id: String,
    pub(super) session_id: String,
    pub(super) continuation_key: Option<String>,
    pub(super) retired: bool,
}

pub(super) struct PendingDelete {
    pub(super) peers: Vec<u64>,
    pub(super) thread: String,
    pub(super) harness_key: HarnessKey,
    pub(super) remaining: VecDeque<DeleteTarget>,
    pub(super) in_flight: Option<DeleteTarget>,
    pub(super) warning: Option<String>,
}

impl PendingDelete {
    pub(super) fn replies(&self, reply: ReplyFrame) -> Vec<PeerReply> {
        let message = refusal_about(reply, &self.thread);
        self.peers
            .iter()
            .map(|&peer_id| PeerReply {
                peer_id,
                message: message.clone(),
                subscribe: None,
            })
            .collect()
    }
}

struct MovedCommand {
    turn: u64,
    subagent: Option<String>,
    act: Option<String>,
    opening: Option<ReportOpening>,
    stop_asked: Option<CommandStop>,
}

pub(super) enum CommandScope {
    Selected,
    Related,
}

#[derive(Clone, Copy)]
enum CommandStop {
    Scoped(Instant),
    Thread(Instant),
    ScopedTimeout(Instant),
    ThreadTimeout,
}

impl CommandStop {
    fn wait_from(self, latest: Option<Instant>) -> Option<Instant> {
        match (self, latest) {
            (Self::Thread(asked), Some(latest)) => Some(asked.max(latest)),
            _ => self.asked(),
        }
    }

    fn asked(self) -> Option<Instant> {
        match self {
            Self::Scoped(asked) | Self::Thread(asked) => Some(asked),
            Self::ScopedTimeout(_) | Self::ThreadTimeout => None,
        }
    }
}

enum StopUntil {
    PersonalMessage { asked: Instant, whole_thread: bool },
    EarlierTurns { asked: Instant, before: u64 },
    NextTurn(Instant),
}

#[derive(Default)]
pub(super) struct TurnTracker {
    secrets: Secrets,
    queued_deliveries: HashMap<String, Box<ThreadDelivery>>,
    retired_allowances: Vec<crate::wayland::AllowanceCheck>,
    working_turns: HashMap<String, WorkingTurn>,
    changes: changes::History,
    /// Subagents currently working, keyed by Lever's `sub-...` ID.
    working_subagents: HashMap<String, WorkingSubagent>,
    pending_helpers: HashMap<String, HashMap<String, u64>>,
    moved_commands: HashMap<String, HashMap<String, MovedCommand>>,
    /// Requests that wait, by Lever's request ID.
    waiting: HashMap<String, Waiting>,
    /// What the shares part keeps: the cards that wait, and what each
    /// thread was shown.
    shares: ShareLedger,
    /// Per-stream chunk-boundary-safe PNG redactors for live harness text
    /// (`(thread_id, "")` for main answers; `(thread_id, "{sub_id}:{role}")`
    /// for subagent messages) so a base64 PNG split across streamed chunks
    /// never reaches SQLite or its WAL.
    text_redactors: HashMap<(String, String), OutputRedactor>,
    /// What was said that has yet to be read for videos: by whom, and how much
    /// of it, in bytes, was.
    words_to_read: BTreeMap<Speaker, u64>,
    /// The threads whose files are being looked for, for a video or a picture.
    files_sought: HashSet<String>,
    thought_redactors: HashMap<(String, String), OutputRedactor>,
    act_output_redactors: HashMap<(String, String), OutputRedactor>,
    act_output_fences: HashMap<(String, String), crate::fulcrum::StreamingShareFenceStripper>,
    active_thoughts: HashMap<(String, u64), (u64, Option<String>)>,
    live_act_output: HashMap<(String, String), String>,
    pending_act_output: HashMap<(String, String), String>,
    last_task_activity: HashMap<String, (Option<String>, bool)>,
    rows: rows::RowsTold,
    child_thought_bytes: HashMap<String, usize>,
    pending_deletes: Vec<PendingDelete>,
    /// Threads that moved to a new project folder while a turn was in flight,
    /// mapped to the last turn number that ran on the pre-move session. The
    /// old harness session stays mapped while idle so late outliving subagents
    /// or harness continuations still route to the thread, and is detached
    /// before the next turn or session-level control runs.
    pending_session_resets: HashMap<String, Option<u64>>,
    /// Messages steered into turns under way, which the harness has yet to
    /// answer, and the number the next one gets.
    pending_steers: Vec<PendingSteer>,
    subagent_steers: HashMap<u64, SubagentSteer>,
    next_steer: u64,
    pending_notices: Vec<PendingNotice>,
    /// Threads whose next queued message may go as its own turn once the
    /// thread is free: its turn ended done or failed, or the person sent
    /// another message.
    drain_wanted: HashMap<String, Duration>,
    /// Threads whose next queued message Lever could not begin, logged once.
    drain_stuck: HashSet<String>,
    /// Threads that had a subagent in the harness now running: what their
    /// session says after their turn ended is a turn the harness began.
    subagent_threads: HashSet<String>,
    launches: HashMap<String, SessionLaunches>,
    held_stops: HashMap<String, StopUntil>,
    current_helper_stops: HashMap<String, HashSet<String>>,
    task_parents: HashMap<String, (String, Option<u64>)>,
    side_parents: HashMap<String, String>,
    /// How long an assignment waits before its second start, where it is not
    /// Lever's own wait.
    start_again_after: Option<Duration>,
    task_starts: retries::TaskStarts,
    /// The harness session IDs of the subagents heard of per thread since that
    /// thread's harness last started.
    harness_children: HashMap<String, HashMap<String, Vec<SubagentRun>>>,
    /// What `activity` last said: threads working, and threads waiting.
    activity: (Vec<String>, Vec<String>),
}

impl TurnTracker {
    pub(in crate::service) fn published_goal_result(&mut self, destination: &crowbar_protocol::lever::CopyFolder) {
        self.changes.published_goal_result(destination);
    }

    pub(super) fn take_notice(&mut self, steer: u64) -> Option<PendingNotice> {
        let at = self.pending_notices.iter().position(|notice| notice.steer == steer)?;
        Some(self.pending_notices.remove(at))
    }

    pub(super) fn look_for_notices(&mut self, parent: &str) {
        if let Some(active) = self.working_turn_mut(parent)
            && active.notices == Notices::Told
        {
            active.notices = Notices::Look;
        }
    }

    pub(super) fn forget_notices(&mut self, thread: &str) {
        self.pending_notices.retain(|notice| notice.thread != thread);
    }

    pub(super) fn change_secret_target(&mut self, thread: &str, reason: &'static str) {
        self.secrets.change_target(thread, reason);
        self.forget_stopped_secrets();
    }

    pub(super) fn retire_secret_files(&mut self, thread: &str, reason: &'static str) {
        self.secrets.retire(Some(thread), None, reason);
        self.forget_stopped_secrets();
    }

    /// Forgets the private answers of threads that nothing works for, once
    /// their words were read and their files found, which can hold one too.
    pub(super) fn forget_stopped_secrets(&mut self) {
        let mut secrets = std::mem::take(&mut self.secrets);
        secrets.forget_stopped(|thread| {
            self.works(thread)
                || self.words_to_read.keys().any(|speaker| speaker.thread == thread)
                || self.files_sought.contains(thread)
        });
        self.secrets = secrets;
    }

    pub(super) fn seek_files_of(&mut self, threads: HashSet<String>) {
        self.files_sought = threads;
        self.forget_stopped_secrets();
    }

    pub(super) fn secrets(&self) -> &Secrets {
        &self.secrets
    }

    pub(super) fn secrets_mut(&mut self) -> &mut Secrets {
        &mut self.secrets
    }

    /// What the shares part keeps, to be read.
    pub(super) fn shares(&self) -> &ShareLedger {
        &self.shares
    }

    /// What the shares part keeps, to be changed.
    pub(super) fn shares_mut(&mut self) -> &mut ShareLedger {
        &mut self.shares
    }

    /// Keeps the pending Fulcrum share key a new thread's shares were
    /// granted under, and gives the key it put out to make room, a thread's
    /// that works on no turn before any other's.
    pub(super) fn insert_pending_share_alias(&mut self, thread_id: String, alias: String) -> Option<String> {
        let working = &self.working_turns;
        self.shares
            .insert_pending_alias(thread_id, alias, |thread| working.contains_key(thread))
    }

    /// Keeps that a turn's answer or a subagent's messages grew.
    pub(super) fn keep_words_to_read(&mut self, thread: &str, turn: u64, subagent: Option<&str>) {
        self.words_to_read
            .entry(Speaker {
                thread: thread.to_owned(),
                turn,
                subagent: subagent.map(str::to_owned),
            })
            .or_default();
    }

    pub(super) fn speakers_to_read(&self, thread: Option<&str>) -> Vec<(Speaker, u64)> {
        self.words_to_read
            .iter()
            .filter(|(speaker, _)| thread.is_none_or(|thread| speaker.thread == thread))
            .map(|(speaker, read)| (speaker.clone(), *read))
            .collect()
    }

    pub(super) fn words_read(&mut self, speaker: &Speaker, settled: Option<u64>) {
        match settled {
            Some(settled) => {
                self.words_to_read.insert(speaker.clone(), settled);
            }
            None => {
                self.words_to_read.remove(speaker);
            }
        }
    }

    pub(super) fn drop_words_of(&mut self, thread: &str) {
        self.words_to_read.retain(|speaker, _| speaker.thread != thread);
    }

    /// Forgets the redactors of a thread's streams of text.
    pub(super) fn drop_text_redactors_of(&mut self, thread_id: &str) {
        self.text_redactors.retain(|(tid, _), _| tid != thread_id);
        self.thought_redactors.retain(|(tid, _), _| tid != thread_id);
        self.act_output_redactors.retain(|(tid, _), _| tid != thread_id);
        self.act_output_fences.retain(|(tid, _), _| tid != thread_id);
        self.active_thoughts.retain(|(tid, _), _| tid != thread_id);
        self.live_act_output.retain(|(tid, _), _| tid != thread_id);
        self.pending_act_output.retain(|(tid, _), _| tid != thread_id);
        self.last_task_activity.remove(thread_id);
        self.child_thought_bytes.remove(thread_id);
    }

    pub(super) fn redact_thought(&mut self, thread_id: &str, key: &str, text: &str) -> String {
        self.thought_redactors
            .entry((thread_id.to_string(), key.to_string()))
            .or_default()
            .push(&self.secrets, thread_id, text)
    }

    pub(super) fn flush_thoughts(&mut self, thread_id: &str, interrupted_turn: Option<u64>) -> Vec<(String, String)> {
        let anonymous = interrupted_turn.and_then(|turn| self.break_thought(thread_id, turn));
        let mut tails = Vec::new();
        self.thought_redactors.retain(|(thread, key), redactor| {
            if thread != thread_id {
                return true;
            }
            let can_resume = interrupted_turn.is_some() && anonymous.as_ref() != Some(key);
            let tail = if can_resume {
                redactor.flush_images()
            } else {
                redactor.flush(&self.secrets, thread_id)
            };
            if !tail.is_empty() {
                tails.push((key.clone(), tail));
            }
            redactor.has_pending_secret()
        });
        tails.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        tails
    }

    pub(super) fn redact_output(&mut self, thread_id: &str, act_id: &str, text: &str) -> String {
        self.act_output_redactors
            .entry((thread_id.to_string(), act_id.to_string()))
            .or_default()
            .push(&self.secrets, thread_id, text)
    }

    pub(super) fn take_act_output_redactor(&mut self, thread_id: &str, act_id: &str) -> Option<OutputRedactor> {
        self.act_output_redactors
            .remove(&(thread_id.to_string(), act_id.to_string()))
    }

    pub(super) fn act_output_fence_stripper(
        &mut self,
        thread_id: &str,
        act_id: &str,
    ) -> &mut crate::fulcrum::StreamingShareFenceStripper {
        self.act_output_fences
            .entry((thread_id.to_string(), act_id.to_string()))
            .or_default()
    }

    pub(super) fn take_act_output_fence_stripper(
        &mut self,
        thread_id: &str,
        act_id: &str,
    ) -> Option<crate::fulcrum::StreamingShareFenceStripper> {
        self.act_output_fences
            .remove(&(thread_id.to_string(), act_id.to_string()))
    }

    /// Returns the thought key for a reasoning chunk on `(thread_id, turn)`,
    /// coalescing contiguous anonymous chunks until [`Self::break_thought`] runs.
    pub(super) fn thought_key(&mut self, thread_id: &str, turn: u64, harness_thought_id: Option<&str>) -> String {
        if let Some(id) = harness_thought_id.filter(|s| !s.is_empty()) {
            return id.to_string();
        }
        let entry = self
            .active_thoughts
            .entry((thread_id.to_string(), turn))
            .or_insert((0, None));
        if let Some(current) = &entry.1 {
            return current.clone();
        }
        entry.0 += 1;
        let id = format!("stream-{turn}-{}", entry.0);
        entry.1 = Some(id.clone());
        id
    }

    /// Closes any active anonymous reasoning burst on `(thread_id, turn)` so
    /// reasoning after intervening text, acts, or compactions starts a new block.
    fn break_thought(&mut self, thread_id: &str, turn: u64) -> Option<String> {
        self.active_thoughts
            .get_mut(&(thread_id.to_string(), turn))
            .and_then(|(_, current)| current.take())
    }

    /// Appends a live stdout/stderr chunk to the bounded tail for `(thread_id, act_id)`.
    pub(super) fn append_live_act_output(&mut self, thread_id: &str, act_id: &str, chunk: &str) {
        const CAP: usize = 64 * 1024;
        if chunk.is_empty() {
            return;
        }
        let buf = self
            .live_act_output
            .entry((thread_id.to_string(), act_id.to_string()))
            .or_default();
        buf.push_str(chunk);
        if buf.len() > CAP {
            let cut = buf.ceil_char_boundary(buf.len() - CAP);
            buf.drain(..cut);
        }
    }

    pub(super) fn live_act_output(&self, thread_id: &str, act_id: &str) -> Option<&str> {
        self.live_act_output
            .get(&(thread_id.to_string(), act_id.to_string()))
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    pub(super) fn take_live_act_output(&mut self, thread_id: &str, act_id: &str) -> Option<String> {
        self.live_act_output
            .remove(&(thread_id.to_string(), act_id.to_string()))
            .filter(|s| !s.is_empty())
    }

    pub(super) fn push_pending_act_output(&mut self, thread_id: &str, act_id: &str, chunk: &str) -> &mut String {
        let buf = self
            .pending_act_output
            .entry((thread_id.to_string(), act_id.to_string()))
            .or_default();
        buf.push_str(chunk);
        buf
    }

    pub(super) fn take_pending_act_output(&mut self, thread_id: &str, act_id: &str) -> Option<String> {
        self.pending_act_output
            .remove(&(thread_id.to_string(), act_id.to_string()))
            .filter(|s| !s.is_empty())
    }

    pub(super) fn child_thought_needs_activity_refresh(&mut self, child_thread: &str, added_bytes: usize) -> bool {
        let already_full = self
            .last_task_activity
            .get(child_thread)
            .and_then(|(text, _)| text.as_deref())
            .is_some_and(|s| s.chars().count() >= 160);
        if already_full {
            return false;
        }
        let counter = self.child_thought_bytes.entry(child_thread.to_string()).or_default();
        *counter = counter.saturating_add(added_bytes);
        if *counter >= 32 {
            *counter = 0;
            true
        } else {
            false
        }
    }

    pub(super) fn note_child_task_activity(&mut self, child_thread: &str, task: &TaskSummary) -> bool {
        let next = (task.activity.clone(), task.waiting);
        if next == (None, false) && !self.last_task_activity.contains_key(child_thread) {
            return false;
        }
        if self.last_task_activity.get(child_thread) == Some(&next) {
            return false;
        }
        self.last_task_activity.insert(child_thread.to_string(), next);
        self.child_thought_bytes.insert(child_thread.to_string(), 0);
        true
    }

    /// The turn a thread works on, if it works on one.
    pub(super) fn working_turn(&self, thread_id: &str) -> Option<&WorkingTurn> {
        self.working_turns.get(thread_id)
    }

    pub(super) fn working_turn_mut(&mut self, thread_id: &str) -> Option<&mut WorkingTurn> {
        self.working_turns.get_mut(thread_id)
    }

    pub(super) fn search_access(&self, thread: &str, turn: u64) -> Option<&SearchAccess> {
        self.working_turn(thread)
            .filter(|active| active.turn == turn && active.stop_asked.is_none())?
            .search
            .as_deref()
    }

    pub(super) fn begin_search(
        &mut self,
        thread: &str,
        turn: u64,
        recipient: &SearchRecipient,
        place: ThreadPlace,
    ) -> Option<&SearchAccess> {
        let active = self
            .working_turn_mut(thread)
            .filter(|active| active.turn == turn && active.stop_asked.is_none())?;
        Some(
            active
                .search
                .get_or_insert_with(|| SearchAccess::new(recipient.clone(), place)),
        )
    }

    pub(super) fn forget_search_match(&mut self, thread: &str) {
        for active in self.working_turns.values_mut() {
            if let Some(search) = &mut active.search {
                search.forget(thread);
            }
        }
    }

    pub(super) fn approve_search(&mut self, thread: &str, turn: u64, recipient: &SearchRecipient) {
        if let Some(active) = self.working_turn_mut(thread)
            && active.turn == turn
            && active.stop_asked.is_none()
            && let Some(access) = &mut active.search
        {
            access.approve(recipient);
        }
    }

    pub(super) fn search_exclusions(
        &self,
        thread: &str,
        turn: u64,
        recipient: &SearchRecipient,
    ) -> Option<Vec<String>> {
        let access = self
            .search_access(thread, turn)
            .filter(|access| access.allows(recipient))?;
        Some(
            access
                .withdrawn()
                .chain(self.unavailable_history())
                .map(str::to_owned)
                .collect(),
        )
    }

    pub(super) fn has_working_turn(&self, thread_id: &str) -> bool {
        self.working_turns.contains_key(thread_id)
    }

    /// The number of the turn a thread works on.
    pub(super) fn working_turn_number(&self, thread_id: &str) -> Option<u64> {
        self.working_turns.get(thread_id).map(|active| active.turn)
    }

    /// The number of a thread's turn that waits for its harness session.
    pub(super) fn turn_waiting_for_session(&self, thread_id: &str) -> Option<u64> {
        self.working_turns
            .get(thread_id)
            .filter(|active| matches!(active.dispatch, TurnDispatch::WaitingForSession))
            .map(|active| active.turn)
    }

    /// Ends the tracking of a thread's turn, and gives the turn back.
    pub(super) fn take_working_turn(&mut self, thread_id: &str) -> Option<WorkingTurn> {
        self.active_thoughts.retain(|(tid, _), _| tid != thread_id);
        self.act_output_redactors.retain(|(tid, _), _| tid != thread_id);
        self.act_output_fences.retain(|(tid, _), _| tid != thread_id);
        self.live_act_output.retain(|(tid, _), _| tid != thread_id);
        self.pending_act_output.retain(|(tid, _), _| tid != thread_id);
        self.last_task_activity.remove(thread_id);
        self.child_thought_bytes.remove(thread_id);
        let mut active = self.working_turns.remove(thread_id);
        if let Some(request) = active.as_ref().and_then(|turn| turn.private_input.as_deref()) {
            self.secrets.abandon_input(request);
        }
        if let Some(waiting) = active.as_mut().and_then(|turn| turn.take_waiting_prompt(None)) {
            if matches!(waiting.dispatch, TurnDispatch::PromptInFlight { .. }) {
                let launches = self.session_launches(thread_id);
                launches.root = Some(waiting.turn);
                if waiting.stop_asked.is_none() {
                    launches.parent_stop = None;
                }
            }
            self.working_turns.insert(thread_id.to_owned(), *waiting);
        }
        if let Some(delivery) = active.as_mut().and_then(|turn| turn.delivery.as_mut()) {
            self.retire_delivery(delivery);
        }
        active
    }

    /// Tracks the turn a thread begins.
    pub(super) fn begin_working_turn(&mut self, thread_id: String, turn: WorkingTurn) -> Option<WorkingTurn> {
        if matches!(
            turn.dispatch,
            TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
        ) {
            self.session_ran(&thread_id, turn.turn);
            if turn.stop_asked.is_none() && self.session_launches(&thread_id).reopen(turn.turn) {
                self.lift_held_stop(&thread_id);
            }
        }
        if turn.from_person {
            self.lift_held_stop(&thread_id);
            if let Some(children) = self.harness_children.get_mut(&thread_id) {
                for run in children.values_mut().flatten() {
                    if let SubagentStop::Asked(scope) = run.stop {
                        run.stop = SubagentStop::Released(scope);
                    }
                }
            }
        } else if !matches!(turn.dispatch, TurnDispatch::HarnessStarted { .. }) {
            if self.stop_held_for_assignment(&thread_id) || turn.scheduled_retry && self.stop_held(&thread_id) {
                self.lift_held_stop(&thread_id);
            } else if let Some(hold) = self.held_stops.get_mut(&thread_id)
                && let StopUntil::PersonalMessage { asked, .. } = *hold
            {
                *hold = StopUntil::EarlierTurns {
                    asked,
                    before: turn.turn,
                };
                self.release_harness_stop(&thread_id);
            }
        }
        let mut replaced = self.working_turns.insert(thread_id, turn);
        if let Some(delivery) = replaced.as_mut().and_then(|turn| turn.delivery.as_mut()) {
            self.retire_delivery(delivery);
        }
        replaced
    }

    /// Every thread that works on a turn, with the turn.
    pub(super) fn working_turns(&self) -> hash_map::Iter<'_, String, WorkingTurn> {
        self.working_turns.iter()
    }

    /// The turn each working thread's Agent is in, which a harness's own
    /// compaction is not.
    pub(super) fn agents_turns(&self) -> BTreeMap<String, u64> {
        self.working_turns
            .iter()
            .filter(|(_, active)| active.from_person || active.message != COMPACT)
            .map(|(thread, active)| (thread.clone(), active.turn))
            .collect()
    }

    pub(super) fn any_turn_works(&self) -> bool {
        !self.working_turns.is_empty()
    }

    /// Every subagent that works.
    pub(super) fn working_subagents(&self) -> hash_map::Values<'_, String, WorkingSubagent> {
        self.working_subagents.values()
    }

    /// Every subagent that works, with Lever's ID for it.
    pub(super) fn working_subagents_by_id(&self) -> hash_map::Iter<'_, String, WorkingSubagent> {
        self.working_subagents.iter()
    }

    pub(super) fn working_subagent(&self, subagent_id: &str) -> Option<&WorkingSubagent> {
        self.working_subagents.get(subagent_id)
    }

    /// A thread's working subagent that runs in a harness session.
    pub(super) fn working_subagent_of_session(
        &self,
        thread_id: &str,
        harness_session_id: &str,
    ) -> Option<&WorkingSubagent> {
        self.working_subagents
            .values()
            .find(|s| s.thread_id == thread_id && s.harness_session_id == harness_session_id)
    }

    pub(super) fn await_launcher(&mut self, thread: &str, id: &str, run: u64) {
        self.pending_helpers
            .entry(thread.into())
            .or_default()
            .insert(id.into(), run);
    }

    pub(super) fn awaiting_launch(&self, thread: &str, pending: u64) -> Vec<PendingHelper<'_>> {
        let mut helpers = Vec::new();
        let Some(ids) = self.pending_helpers.get(thread) else {
            return helpers;
        };
        for (session, runs) in self.harness_children.get(thread).into_iter().flatten() {
            for (age, run) in runs.iter().rev().enumerate() {
                if ids.get(&run.subagent_id) != Some(&pending) {
                    continue;
                }
                let stop = run.stop.requested_stop().or_else(|| {
                    self.working_subagent(&run.subagent_id)
                        .and_then(WorkingSubagent::requested_stop)
                });
                helpers.push(PendingHelper {
                    id: &run.subagent_id,
                    current_session: (age == 0).then_some(session.as_str()),
                    turn: run.turn,
                    stop,
                });
            }
        }
        helpers
    }

    pub(super) fn launch_pending(&self, thread: &str, id: &str) -> bool {
        self.pending_helpers.get(thread).is_some_and(|ids| ids.contains_key(id))
    }

    pub(super) fn remember_launch(&mut self, thread: &str, session: &str, id: &str, launch: u64) {
        if let Some(run) = self
            .harness_children
            .get_mut(thread)
            .and_then(|sessions| sessions.get_mut(session))
            .and_then(|runs| runs.last_mut())
            && run.subagent_id == id
            && run.launches.last() != Some(&launch)
        {
            run.launches.push(launch);
        }
    }

    pub(super) fn launched_subagent(&self, thread: &str, session: &str, launch: u64) -> Option<(u64, String)> {
        let run = self
            .harness_children
            .get(thread)?
            .get(session)?
            .iter()
            .rev()
            .find(|run| run.launches.contains(&launch))?;
        Some((run.turn, run.subagent_id.clone()))
    }

    pub(super) fn identify_helper(&mut self, thread: &str, session: &str, id: &str, turn: u64, parent: Option<u64>) {
        if let Some(parent) = parent {
            self.await_launcher(thread, id, parent);
        } else if let Some(ids) = self.pending_helpers.get_mut(thread) {
            ids.remove(id);
        }
        if let Some(helper) = self.working_subagents.get_mut(id) {
            helper.turn = turn;
        }
        if let Some(run) = self
            .harness_children
            .get_mut(thread)
            .and_then(|sessions| sessions.get_mut(session))
            .and_then(|runs| runs.iter_mut().find(|r| r.subagent_id == id))
        {
            run.turn = turn;
        }
        for waiting in self
            .waiting
            .values_mut()
            .filter(|w| w.thread_id == thread && w.record.subagent.as_deref() == Some(id))
        {
            waiting.turn = turn;
        }
        for (_, cmd) in self
            .moved_commands
            .get_mut(thread)
            .into_iter()
            .flatten()
            .filter(|(_, cmd)| cmd.subagent.as_deref() == Some(id))
        {
            cmd.turn = turn;
        }
    }

    pub(super) fn is_working_subagent(&self, subagent_id: &str) -> bool {
        self.working_subagents.contains_key(subagent_id)
    }

    /// Notes what the store holds of a working subagent's Stop.
    pub(super) fn subagent_stop_saved(&mut self, subagent_id: &str, stopping: bool) {
        if let Some(sub) = self.working_subagents.get_mut(subagent_id) {
            sub.stop_saved = Some(stopping);
        }
    }

    /// Tracks a subagent that works.
    pub(super) fn hold_working_subagent(
        &mut self,
        subagent_id: String,
        subagent: WorkingSubagent,
    ) -> Option<WorkingSubagent> {
        let previous = self.working_subagents.get(&subagent_id);
        if previous.is_none_or(|prior| prior.is_stopping() != subagent.is_stopping())
            && let Some(runs) = self
                .harness_children
                .get_mut(&subagent.thread_id)
                .and_then(|sessions| sessions.get_mut(&subagent.harness_session_id))
        {
            let stop = SubagentStop::from_request(subagent.requested_stop());
            if let Some(run) = runs.last_mut().filter(|run| run.subagent_id == subagent_id) {
                if previous.is_some()
                    && let Some(scope) = stop.requested_stop()
                {
                    run.stop.ask(scope);
                } else {
                    run.stop = stop;
                }
            } else {
                runs.push(SubagentRun {
                    launches: Vec::new(),
                    subagent_id: subagent_id.clone(),
                    turn: subagent.turn,
                    stop,
                });
            }
        }
        self.working_subagents.insert(subagent_id, subagent)
    }

    /// Ends the tracking of a subagent, and gives it back.
    pub(super) fn take_working_subagent(&mut self, subagent_id: &str) -> Option<WorkingSubagent> {
        self.working_subagents.remove(subagent_id)
    }

    pub(super) fn command_owner(&self, thread: &str, call: &str) -> Option<(u64, Option<String>)> {
        let command = self.moved_commands.get(thread)?.get(call)?;
        Some((command.turn, command.subagent.clone()))
    }

    pub(super) fn command_turn(&self, thread_id: &str, call_id: &str, subagent: Option<&str>) -> Option<u64> {
        let command = self.moved_commands.get(thread_id)?.get(call_id)?;
        (command.subagent.as_deref() == subagent).then_some(command.turn)
    }

    pub(super) fn note_moved_command(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent: Option<&str>,
        call_id: &str,
        state: &ActState,
    ) -> bool {
        if *state == ActState::Background {
            let stop_asked = self
                .working_turn(thread_id)
                .filter(|active| active.turn == turn && !subagent.is_some_and(|id| self.launch_pending(thread_id, id)))
                .and_then(WorkingTurn::stop_time);
            let commands = self.moved_commands.entry(thread_id.to_owned()).or_default();
            if let hash_map::Entry::Vacant(slot) = commands.entry(call_id.to_owned()) {
                slot.insert(MovedCommand {
                    turn,
                    subagent: subagent.map(str::to_owned),
                    act: None,
                    opening: None,
                    stop_asked: stop_asked.map(CommandStop::Thread),
                });
                return true;
            }
            return false;
        }
        if !matches!(state, ActState::Done | ActState::Failed | ActState::Stopped) {
            return false;
        }
        let Some(commands) = self.moved_commands.get_mut(thread_id) else {
            return false;
        };
        let ended = commands
            .get(call_id)
            .is_some_and(|command| command.turn == turn && command.subagent.as_deref() == subagent);
        if ended {
            commands.remove(call_id);
        }
        if commands.is_empty() {
            self.moved_commands.remove(thread_id);
        }
        ended
    }

    pub(super) fn bind_command(&mut self, thread: &str, turn: u64, helper: Option<&str>, call: &str, act: &str) {
        if let Some(command) = self
            .moved_commands
            .get_mut(thread)
            .and_then(|calls| calls.get_mut(call))
            && command.turn == turn
            && command.subagent.as_deref() == helper
        {
            command.act = Some(act.into());
        }
    }

    pub(super) fn transfer_command_stop(&mut self, thread: &str, server: &str, command: &str) {
        if let Some(commands) = self.moved_commands.get_mut(thread)
            && let Some(stop) = commands.get(server).and_then(|cmd| cmd.stop_asked)
            && let Some(job) = commands.get_mut(command)
        {
            job.stop_asked.get_or_insert(stop);
        }
    }

    fn ask_command_to_stop(&mut self, thread: &str, act: &str) -> Option<String> {
        let (call, command) = self
            .moved_commands
            .get_mut(thread)?
            .iter_mut()
            .find(|(_, command)| command.act.as_deref() == Some(act))?;
        if command.stop_asked.is_some() {
            return None;
        }
        command.stop_asked = Some(CommandStop::Scoped(Instant::now()));
        Some(call.clone())
    }

    pub(super) fn has_moved_command(&self, thread_id: &str) -> bool {
        self.moved_commands.contains_key(thread_id) || self.has_unresolved_command(thread_id)
    }

    fn has_unresolved_command(&self, thread: &str) -> bool {
        self.launches
            .get(thread)
            .is_some_and(|session| !session.unresolved.is_empty())
    }

    pub(super) fn threads_with_deferred_background(&self) -> impl Iterator<Item = &String> {
        self.launches
            .iter()
            .filter(|(_, session)| !session.unresolved.is_empty())
            .map(|(thread, _)| thread)
    }

    pub(super) fn defer_background(&mut self, thread: &str, call: &str) {
        let owner = self
            .unrecorded_report(thread)
            .or_else(|| self.working_turn_number(thread).map(Source::Known));
        self.session_launches(thread)
            .unresolved
            .entry(call.into())
            .or_insert(owner);
    }

    fn command_for_process(&self, thread: &str, helper: Option<&str>, call: &str) -> Option<&MovedCommand> {
        let command = self.moved_commands.get(thread)?.get(call)?;
        let matches = match (helper, &command.subagent) {
            (None, None) => true,
            (Some(session), Some(id)) => self
                .harness_children
                .get(thread)
                .and_then(|sessions| sessions.get(session))
                .is_some_and(|runs| runs.iter().any(|run| &run.subagent_id == id)),
            _ => false,
        };
        matches.then_some(command)
    }

    pub(super) fn clear_deferred_background(&mut self, thread: &str, call: &str) {
        if let Some(session) = self.launches.get_mut(thread) {
            session.clear_deferred_background(call);
        }
    }

    pub(super) fn first_command_turn(&self, thread: &str) -> Option<u64> {
        self.moved_commands
            .get(thread)?
            .values()
            .map(|command| command.turn)
            .min()
    }

    pub(super) fn moved_command_calls(&self, thread_id: &str) -> Vec<String> {
        let commands = self.moved_commands.get(thread_id).into_iter().flatten();
        let mut calls: Vec<_> = commands.map(|(call_id, _)| call_id.clone()).collect();
        calls.sort_unstable();
        calls
    }

    pub(super) fn take_moved_commands(
        &mut self,
        thread_id: &str,
    ) -> impl Iterator<Item = (String, u64, Option<String>, bool)> + use<> {
        let commands = self.moved_commands.remove(thread_id).unwrap_or_default();
        commands
            .into_iter()
            .map(|(call_id, command)| (call_id, command.turn, command.subagent, command.stop_asked.is_some()))
    }

    fn ask_moved_commands_to_stop(&mut self, thread_id: &str, turn: Option<u64>, now: Instant) -> Vec<String> {
        let pending = self.pending_helpers.get(thread_id);
        let commands = self.moved_commands.get_mut(thread_id).into_iter().flatten();
        commands
            .filter(|(_, command)| {
                turn.is_none_or(|turn| {
                    command.turn == turn
                        && !command
                            .subagent
                            .as_ref()
                            .is_some_and(|id| pending.is_some_and(|ids| ids.contains_key(id)))
                })
            })
            .filter_map(|(call_id, command)| {
                let previous = command.stop_asked;
                command.stop_asked = match (previous, turn) {
                    (None, Some(_)) => Some(CommandStop::Scoped(now)),
                    (None, None) => Some(CommandStop::Thread(now)),
                    (Some(CommandStop::Scoped(asked) | CommandStop::ScopedTimeout(asked)), None) => {
                        Some(CommandStop::Thread(asked))
                    }
                    _ => previous,
                };
                previous.is_none().then(|| call_id.clone())
            })
            .collect()
    }

    fn moved_commands_were_asked_to_stop(&self, thread_id: &str) -> bool {
        let mut commands = self.moved_commands.get(thread_id).into_iter().flatten();
        !self.has_unresolved_command(thread_id) && commands.all(|(_, command)| command.stop_asked.is_some())
    }

    pub(super) fn has_unstopped_work(&self, thread: &str, stopping_turn: Option<u64>) -> bool {
        self.working_turn(thread).is_some_and(|turn| {
            let blocks_prompt = stopping_turn == Some(turn.turn);
            turn.stop_asked.is_none()
                || !blocks_prompt && turn.waiting_prompt().is_some_and(|prompt| prompt.stop_asked.is_none())
        }) || self
            .working_subagents()
            .any(|sub| sub.thread_id == thread && sub.stop_asked.is_none())
            || !self.moved_commands_were_asked_to_stop(thread)
    }

    pub(super) fn latest_stops(&self) -> HashMap<String, Instant> {
        let mut latest = HashMap::new();
        let mut record = |thread: &str, turn: u64, asked: Option<Instant>| {
            if let Some(asked) = asked
                && latest.get(thread).is_none_or(|&prior| asked > prior)
                && !self
                    .launches
                    .get(thread)
                    .is_some_and(|session| session.is_report_stop(turn, asked))
            {
                latest.insert(thread.to_owned(), asked);
            }
        };
        for (thread, turn) in self.working_turns() {
            record(thread, turn.turn, turn.stop_time());
            if let Some(prompt) = turn.waiting_prompt() {
                record(thread, prompt.turn, prompt.stop_time());
            }
        }
        for helper in self.working_subagents() {
            record(&helper.thread_id, helper.turn, helper.stop_asked.map(HelperStop::asked));
        }
        for (thread, commands) in &self.moved_commands {
            for command in commands.values() {
                record(thread, command.turn, command.stop_asked.and_then(CommandStop::asked));
            }
        }
        latest
    }

    pub(super) fn moved_command_stops(&self, latest: &HashMap<String, Instant>) -> impl Iterator<Item = Instant> {
        self.moved_commands.iter().flat_map(move |(thread, commands)| {
            let last = latest.get(thread).copied();
            commands
                .values()
                .filter_map(move |command| command.stop_asked?.wait_from(last))
        })
    }

    pub(super) fn overdue_commands(&mut self, timeout: Duration) -> Vec<(String, Option<String>)> {
        let mut overdue = Vec::new();
        if self.moved_commands.is_empty() {
            return overdue;
        }
        let latest = self.latest_stops();
        for (thread, commands) in &mut self.moved_commands {
            let last = latest.get(thread).copied();
            for (call, command) in commands {
                let Some(stop) = command.stop_asked else { continue };
                if let Some(asked) = stop.wait_from(last)
                    && asked.elapsed() >= timeout
                {
                    let scoped = matches!(stop, CommandStop::Scoped(_));
                    command.stop_asked = Some(if scoped {
                        CommandStop::ScopedTimeout(asked)
                    } else {
                        CommandStop::ThreadTimeout
                    });
                    overdue.push((thread.clone(), scoped.then(|| call.clone())));
                    if !scoped {
                        break;
                    }
                }
            }
        }
        overdue
    }

    pub(super) fn works(&self, thread_id: &str) -> bool {
        self.has_working_turn(thread_id) || self.has_work_beside_a_turn(thread_id)
    }

    pub(super) fn has_work_beside_a_turn(&self, thread_id: &str) -> bool {
        self.has_working_subagent(thread_id)
            || self.has_moved_command(thread_id)
            || self
                .launches
                .get(thread_id)
                .is_some_and(|launches| launches.unrecorded().is_some() || launches.unrecorded_work().next().is_some())
    }

    pub(super) fn threads_at_work(&self) -> impl Iterator<Item = &String> {
        self.working_turns
            .keys()
            .chain(self.working_subagents.values().map(|subagent| &subagent.thread_id))
            .chain(self.moved_commands.keys())
            .chain(self.threads_with_deferred_background())
            .chain(self.unrecorded_report_stops().map(|(thread, _)| thread))
    }

    fn confirmed_owners<'a>(&'a self, thread: &'a str) -> impl Iterator<Item = u64> + 'a {
        let helpers = self
            .working_subagents()
            .filter(move |sub| sub.thread_id == thread)
            .map(|sub| (Some(sub.subagent_id.as_str()), sub.turn));
        let runs = self
            .harness_children
            .get(thread)
            .into_iter()
            .flat_map(|sessions| sessions.values().flatten())
            .map(|run| (Some(run.subagent_id.as_str()), run.turn));
        let commands = self
            .moved_commands
            .get(thread)
            .into_iter()
            .flat_map(|commands| commands.values())
            .map(|command| (command.subagent.as_deref(), command.turn));
        helpers.chain(runs).chain(commands).filter_map(move |(helper, turn)| {
            (!helper.is_some_and(|id| self.launch_pending(thread, id))).then_some(turn)
        })
    }

    pub(super) fn knows_turn(&self, thread: &str, turn: u64) -> bool {
        self.working_prompt(thread, turn).is_some()
            || self
                .launches
                .get(thread)
                .is_some_and(|launches| launches.knows_turn(turn))
            || self.confirmed_owners(thread).any(|owner| owner == turn)
            || self
                .task_parents
                .values()
                .any(|(parent, owner)| parent == thread && *owner == Some(turn))
            || self.waiting_requests().any(|wait| {
                wait.thread_id == thread
                    && wait.turn == turn
                    && !wait
                        .record
                        .subagent
                        .as_deref()
                        .is_some_and(|id| self.launch_pending(thread, id))
            })
    }

    /// Notes when a thread's working subagents were asked to stop: those of
    /// `requested_turn`, or all of them when it names none.
    fn ask_subagents_to_stop(&mut self, thread_id: &str, requested_turn: Option<u64>, now: Instant) -> HelperStops {
        self.session_launches(thread_id).stop(requested_turn, now);
        if requested_turn.is_none() {
            let owners: HashSet<_> = self.confirmed_owners(thread_id).collect();
            let launches = self.session_launches(thread_id);
            for owner in owners {
                launches.stop(Some(owner), now);
            }
        }
        let pending = self.pending_helpers.get(thread_id);
        let includes = |id: &str, owner| {
            requested_turn.is_none_or(|turn| turn == owner && !pending.is_some_and(|ids| ids.contains_key(id)))
        };
        let mut stops = HelperStops::default();
        for sub in self.working_subagents.values_mut() {
            if sub.thread_id == thread_id && includes(&sub.subagent_id, sub.turn) {
                stops.include(sub, now);
            }
        }
        if let Some(sessions) = self.harness_children.get_mut(thread_id) {
            for run in sessions.values_mut().flatten() {
                if includes(&run.subagent_id, run.turn) {
                    run.stop.ask(HelperStop::Thread(now));
                }
            }
        }
        stops
    }

    pub(super) fn waiting_request(&self, request_id: &str) -> Option<&Waiting> {
        self.waiting.get(request_id)
    }

    pub(super) fn waiting_request_mut(&mut self, request_id: &str) -> Option<&mut Waiting> {
        self.waiting.get_mut(request_id)
    }

    /// Every request that waits.
    pub(super) fn waiting_requests(&self) -> hash_map::Values<'_, String, Waiting> {
        self.waiting.values()
    }

    /// Every request that waits, with Lever's ID for it.
    pub(super) fn waiting_requests_by_id(&self) -> hash_map::Iter<'_, String, Waiting> {
        self.waiting.iter()
    }

    /// Holds a request that waits for the person.
    pub(super) fn hold_request(&mut self, request_id: String, waiting: Waiting) -> Option<Waiting> {
        self.waiting.insert(request_id, waiting)
    }

    /// Lets go of a request that waited, and gives it back.
    pub(super) fn take_waiting_request(&mut self, request_id: &str) -> Option<Waiting> {
        self.waiting.remove(request_id)
    }

    /// The event for a card the person answered while it waited, whatever
    /// became of the act it let through: it shows what they chose.
    pub(super) fn answered_card_event(&mut self, waiting: WaitingShare, answer: &str) -> Broadcast {
        let mut record = waiting.record;
        record.state = ShareRequestState::Answered;
        record.answer = Some(answer.to_string());
        self.heard_from(&waiting.thread_id);
        Broadcast {
            thread_id: waiting.thread_id.clone(),
            message: share_request_event(&waiting.thread_id, waiting.turn, &record),
        }
    }

    /// The redactor of one stream of a thread's text, begun when it has none.
    pub(super) fn redact_text(&mut self, thread: &str, stream: String, text: &str) -> String {
        self.text_redactors
            .entry((thread.to_owned(), stream))
            .or_default()
            .push(&self.secrets, thread, text)
    }

    pub(super) fn take_text_redactor(&mut self, stream: &(String, String)) -> Option<OutputRedactor> {
        self.text_redactors.remove(stream)
    }

    /// Every stream of text that has a redactor: its thread, and which of
    /// the thread's streams it is.
    pub(super) fn text_redactor_streams(&self) -> hash_map::Keys<'_, (String, String), OutputRedactor> {
        self.text_redactors.keys()
    }

    pub(super) fn push_pending_delete(&mut self, pending: PendingDelete) {
        self.forget_search_match(&pending.thread);
        self.pending_deletes.push(pending);
    }

    /// Where the delete of a thread is among those under way.
    pub(super) fn pending_delete_position(&self, thread_id: &str) -> Option<usize> {
        self.pending_deletes.iter().position(|p| p.thread == thread_id)
    }

    /// The delete at a place [`Self::pending_delete_position`] gave.
    pub(super) fn pending_delete_at(&self, at: usize) -> &PendingDelete {
        &self.pending_deletes[at]
    }

    pub(super) fn pending_delete_at_mut(&mut self, at: usize) -> &mut PendingDelete {
        &mut self.pending_deletes[at]
    }

    pub(super) fn tell_of_delete(&mut self, thread: &str, peer: u64) {
        if let Some(at) = self.pending_delete_position(thread) {
            self.pending_deletes[at].peers.push(peer);
        }
    }

    pub(super) fn pending_deletes_mut(&mut self) -> std::slice::IterMut<'_, PendingDelete> {
        self.pending_deletes.iter_mut()
    }

    pub(super) fn remove_pending_delete(&mut self, at: usize) -> PendingDelete {
        self.pending_deletes.remove(at)
    }

    pub(super) fn unavailable_history(&self) -> Vec<&str> {
        self.pending_deletes
            .iter()
            .map(|p| p.thread.as_str())
            .chain(self.pending_session_resets.keys().map(String::as_str))
            .collect()
    }

    pub(super) fn session_reset_pending(&self, thread_id: &str) -> bool {
        self.pending_session_resets.contains_key(thread_id)
    }

    /// Has a thread's old session let go once it is idle. `retired_turn` is
    /// the last turn that ran on it.
    pub(super) fn mark_session_reset(&mut self, thread_id: String, retired_turn: Option<u64>) -> Option<Option<u64>> {
        self.forget_search_match(&thread_id);
        self.pending_session_resets.insert(thread_id, retired_turn)
    }

    pub(super) fn session_reset_mut(&mut self, thread_id: &str) -> Option<&mut Option<u64>> {
        self.pending_session_resets.get_mut(thread_id)
    }

    pub(super) fn take_session_reset(&mut self, thread_id: &str) -> Option<Option<u64>> {
        self.pending_session_resets.remove(thread_id)
    }

    pub(super) fn take_retired_allowances(&mut self) -> Vec<crate::wayland::AllowanceCheck> {
        std::mem::take(&mut self.retired_allowances)
    }

    fn retire_delivery(&mut self, delivery: &mut ThreadDelivery) {
        if let Some(check) = delivery.check.take_allowances() {
            self.retired_allowances.push(check);
        }
    }

    pub(super) fn keep_delivery(&mut self, id: String, delivery: Box<ThreadDelivery>) {
        if let Some(mut replaced) = self.queued_deliveries.insert(id, delivery) {
            self.retire_delivery(&mut replaced);
        }
    }

    pub(super) fn checking_delivery(&self, thread: &str) -> Option<&ThreadDelivery> {
        self.queued_deliveries
            .values()
            .find(|delivery| delivery.permit.target == thread && delivery.check.started())
            .map(Box::as_ref)
    }

    fn pending_parent_turns(&self) -> impl Iterator<Item = (&str, u64, &str, u64)> {
        self.working_turns().filter_map(|(parent, active)| {
            let active = active.waiting_prompt().unwrap_or(active);
            let permit = &active.delivery.as_ref()?.permit;
            permit.waits_for_parent().then_some((
                permit.owner.as_str(),
                permit.caller.turn,
                parent.as_str(),
                active.turn,
            ))
        })
    }

    pub(super) fn outgoing_deliveries(&self) -> HashMap<String, Vec<crowbar_protocol::lever::OutgoingDelivery>> {
        use crowbar_protocol::lever::OutgoingDelivery;
        let mut deliveries = HashMap::<String, Vec<OutgoingDelivery>>::new();
        for (message, delivery) in &self.queued_deliveries {
            let permit = &delivery.permit;
            if permit.caller.queued() {
                deliveries
                    .entry(permit.owner.clone())
                    .or_default()
                    .push(OutgoingDelivery::Queued {
                        thread: permit.target.clone(),
                        message: message.clone(),
                    });
            }
        }
        for (owner, _, parent, turn) in self.pending_parent_turns() {
            deliveries
                .entry(owner.into())
                .or_default()
                .push(OutgoingDelivery::Starting {
                    thread: parent.into(),
                    turn,
                });
        }
        for pending in deliveries.values_mut() {
            pending.sort();
        }
        deliveries
    }

    pub(super) fn release_caller_queue(
        &mut self,
        owner: &str,
        ends: impl Fn(&super::thread_access::ThreadPermit) -> bool,
    ) -> HashMap<String, HashSet<String>> {
        let mut released = HashMap::<String, HashSet<String>>::new();
        for (id, mut delivery) in self.queued_deliveries.extract_if(|_, delivery| {
            let permit = &delivery.permit;
            permit.owner == owner && permit.caller.queued() && ends(permit)
        }) {
            if let Some(check) = delivery.check.take_allowances() {
                self.retired_allowances.push(check);
            }
            released.entry(delivery.permit.target).or_default().insert(id);
        }
        released
    }

    pub(super) fn forget_deliveries(&mut self, thread: &str) {
        for (_, mut delivery) in self
            .queued_deliveries
            .extract_if(|_, delivery| delivery.permit.target == thread)
        {
            if let Some(check) = delivery.check.take_allowances() {
                self.retired_allowances.push(check);
            }
        }
    }

    pub(super) fn delivery_count(&self) -> usize {
        self.queued_deliveries.len()
    }

    pub(super) fn take_delivery(&mut self, id: &str) -> Option<Box<ThreadDelivery>> {
        self.queued_deliveries.remove(id)
    }

    pub(super) fn delivery(&self, id: &str) -> Option<&ThreadDelivery> {
        self.queued_deliveries.get(id).map(Box::as_ref)
    }

    pub(super) fn reserve_subagent_steer(&mut self, id: &str) -> Option<u64> {
        if self.subagent_steers.values().any(|pending| pending.id == id) {
            return None;
        }
        Some(self.next_steer_number())
    }

    pub(super) fn push_subagent_steer(&mut self, steer: u64, pending: SubagentSteer) {
        self.subagent_steers.insert(steer, pending);
    }

    pub(super) fn subagent_steer_thread(&self, steer: u64) -> Option<&str> {
        self.subagent_steers.get(&steer).map(|pending| pending.thread.as_str())
    }

    pub(super) fn take_subagent_steer(&mut self, steer: u64) -> Option<SubagentSteer> {
        self.subagent_steers.remove(&steer)
    }

    pub(super) fn subagent_steer_deadlines(&self) -> impl Iterator<Item = Instant> + '_ {
        self.subagent_steers.values().map(|s| s.deadline)
    }

    pub(super) fn take_unconfirmed_subagent_steers(
        &mut self,
        due: impl Fn(&SubagentSteer) -> bool,
    ) -> impl Iterator<Item = SubagentSteer> {
        self.subagent_steers
            .extract_if(move |_, pending| due(pending))
            .map(|(_, pending)| pending)
    }

    /// Every message steered into a turn that the harness has yet to answer.
    pub(super) fn pending_steers(&self) -> std::slice::Iter<'_, PendingSteer> {
        self.pending_steers.iter()
    }

    pub(super) fn push_pending_steer(&mut self, pending: PendingSteer) {
        self.pending_steers.push(pending);
    }

    /// The number the next steered message gets.
    pub(super) fn next_steer_number(&mut self) -> u64 {
        let steer = self.next_steer;
        self.next_steer += 1;
        steer
    }

    /// Takes the steered message the harness answered out of those that
    /// wait, by Lever's number for it.
    pub(super) fn take_pending_steer(&mut self, steer: u64) -> Option<PendingSteer> {
        let at = self
            .pending_steers
            .iter()
            .position(|p| p.steer == steer && !p.checking_queue)?;
        Some(self.pending_steers.remove(at))
    }

    /// Takes every steered message that waits, to give some back with
    /// [`Self::keep_pending_steers`].
    pub(super) fn take_pending_steers(&mut self) -> Vec<PendingSteer> {
        std::mem::take(&mut self.pending_steers)
    }

    pub(super) fn take_due_steers(&mut self, now: Instant) -> Vec<PendingSteer> {
        self.pending_steers
            .extract_if(.., |p| {
                p.checking_queue || p.deadline().is_some_and(|deadline| deadline <= now)
            })
            .collect()
    }

    pub(super) fn keep_pending_steers(&mut self, remaining: Vec<PendingSteer>) {
        self.pending_steers = remaining;
    }

    /// Marks a thread's steered messages as stopped: one the harness did
    /// not take is dropped, not queued.
    pub(super) fn stop_pending_steers(&mut self, thread_id: &str, turn: Option<u64>) {
        for pending in &mut self.pending_steers {
            if pending.thread_id == thread_id && turn.is_none_or(|turn| pending.turn == turn) {
                pending.stopped = true;
            }
        }
    }

    /// Forgets the Shares a thread's steered messages were sent with.
    pub(super) fn clear_pending_steer_shares(&mut self, thread_id: &str) {
        for steer in &mut self.pending_steers {
            if steer.thread_id == thread_id {
                steer.share_prompt = None;
                steer.share_images.clear();
                steer.pre_strip_shares.clear();
            }
        }
    }

    /// Has a thread's next queued message go once the thread is free.
    pub(super) fn want_drain(&mut self, thread_id: String) {
        self.drain_wanted.insert(thread_id, Duration::ZERO);
    }

    pub(super) fn retry_drain(&mut self, thread_id: &str, after: Duration) {
        if let Some(delay) = self.drain_wanted.get_mut(thread_id) {
            *delay = after;
        }
    }

    pub(super) fn drain_done(&mut self, thread_id: &str) {
        self.drain_wanted.remove(thread_id);
    }

    pub(super) fn capturing_changes(&self, thread: &str) -> bool {
        self.changes.pending(thread)
    }

    pub(super) fn comparing_turn(&self, thread: &str, turn: u64) -> bool {
        self.changes.has_turn(thread, turn)
    }

    pub(super) fn drain_pending(&self, thread: &str) -> bool {
        self.drain_wanted.contains_key(thread) && !self.is_drain_stuck(thread)
    }

    pub(super) fn threads_wanting_drain(&self) -> hash_map::Iter<'_, String, Duration> {
        self.drain_wanted.iter()
    }

    /// Notes that a thread's queued message could not begin, and says
    /// whether that is new.
    pub(super) fn mark_drain_stuck(&mut self, thread_id: String) -> bool {
        self.drain_stuck.insert(thread_id)
    }

    pub(super) fn clear_drain_stuck(&mut self, thread_id: &str) -> bool {
        self.drain_stuck.remove(thread_id)
    }

    pub(super) fn is_drain_stuck(&self, thread_id: &str) -> bool {
        self.drain_stuck.contains(thread_id)
    }

    pub(super) fn senders_allow(&self, thread: &str, id: &str, allowed: impl FnMut(u64) -> bool) -> bool {
        let Some(&pending) = self.pending_helpers.get(thread).and_then(|ids| ids.get(id)) else {
            return true;
        };
        self.launches
            .get(thread)
            .is_some_and(|launches| launches.all_senders(pending, allowed))
    }

    fn session_launches(&mut self, thread: &str) -> &mut SessionLaunches {
        self.launches.entry(thread.into()).or_default()
    }

    pub(super) fn launch_event(&mut self, thread: &str, event: LaunchEvent) -> Vec<(u64, Source)> {
        self.session_launches(thread).observe(event)
    }

    pub(super) fn launch_stop_time(&self, thread: &str, turn: u64) -> Option<Instant> {
        self.launches.get(thread)?.stop_time(turn)
    }

    pub(super) fn inherited_stop(&self, thread: &str, turn: u64) -> Option<Instant> {
        self.launch_stop_time(thread, turn)
            .or_else(|| match self.held_stops.get(thread)? {
                StopUntil::EarlierTurns { asked, before } => (turn < *before).then_some(*asked),
                StopUntil::NextTurn(asked) | StopUntil::PersonalMessage { asked, .. } => Some(*asked),
            })
    }

    pub(super) fn run_owner(&self, thread: &str, run: u64) -> Option<Source> {
        self.launches.get(thread)?.owner(run)
    }

    pub(super) fn call_owner(&self, thread: &str, call: u64) -> Option<Source> {
        self.launches.get(thread)?.source(call)
    }

    pub(super) fn unrecorded_report(&self, thread: &str) -> Option<Source> {
        self.launches.get(thread)?.unrecorded().map(Source::Unrecorded)
    }

    fn recovered_session_turn(&self, thread: &str, turn: u64) -> SessionTurn {
        let Some(launches) = self.launches.get(thread) else {
            return SessionTurn::new(turn);
        };
        let mut matched: Vec<_> = self
            .pending_helpers
            .get(thread)
            .into_iter()
            .flat_map(|pending| pending.values().copied())
            .filter(|&run| launches.owner(run) == Some(Source::Known(turn)))
            .collect();
        matched.sort_unstable();
        matched.dedup();
        let helpers: BTreeMap<_, _> = launches
            .helpers
            .iter()
            .filter(|(_, helper)| helper.source.turn() == Some(turn))
            .map(|(session, helper)| (session.clone(), helper.clone()))
            .collect();
        SessionTurn { turn, matched, helpers }
    }

    pub(super) fn report_helper(&self, thread: &str, session: &str) -> Option<&ReportHelper> {
        self.launches.get(thread)?.helpers.get(session)
    }

    pub(super) fn keep_report_helper(
        &mut self,
        thread: &str,
        session: &str,
        source: Source,
        update: &SubagentUpdate<'_>,
    ) -> bool {
        let helpers = &mut self.session_launches(thread).helpers;
        let prior = helpers.get(session).filter(|old| old.source == source);
        let state = update
            .state
            .clone()
            .or_else(|| prior.map(|old| old.state.clone()))
            .unwrap_or(SubagentState::Working);
        let finished = state != SubagentState::Working;
        let cancel = !finished && prior.is_none_or(|old| old.state != SubagentState::Working);
        let title = update
            .title
            .map(str::to_owned)
            .or_else(|| prior.and_then(|old| old.title.clone()));
        let error = if state == SubagentState::Working {
            None
        } else {
            update
                .error
                .map(str::to_owned)
                .or_else(|| prior.and_then(|old| old.error.clone()))
        };
        let launch = update.launch.or_else(|| prior.and_then(|old| old.launch));
        helpers.insert(
            session.into(),
            ReportHelper {
                source,
                state,
                title,
                error,
                launch,
            },
        );
        if finished {
            self.session_launches(thread).finish_helper_commands(session, source);
        }
        cancel
    }

    pub(super) fn release_report_helper(&mut self, thread: &str, session: &str, turn: u64) -> bool {
        self.launches
            .get_mut(thread)
            .is_some_and(|launches| launches.release_report_helper(session, turn))
    }

    pub(super) fn report_command(&self, thread: &str, helper: Option<&str>, call: &str) -> Option<Source> {
        self.launches.get(thread)?.report_command(helper, call)
    }

    fn pending_opening(
        &mut self,
        thread: &str,
        helper: Option<&str>,
        call: &str,
        turn: Option<u64>,
    ) -> Option<&mut ReportOpening> {
        self.launches.get_mut(thread)?.pending_command(helper, call, turn)
    }

    pub(super) fn has_unrecorded_report(&self, thread: &str) -> bool {
        self.unrecorded_report(thread).is_some()
    }

    pub(super) fn report_owns_session(&self, thread: &str) -> bool {
        let pending = self
            .pending_helpers
            .get(thread)
            .into_iter()
            .flatten()
            .filter_map(|(id, &run)| self.working_subagents.contains_key(id).then_some(run));
        self.launches
            .get(thread)
            .is_some_and(|launches| launches.report_owns_session(pending))
    }

    pub(super) fn unrecorded_report_stops(&self) -> impl Iterator<Item = (&String, Instant)> {
        self.launches.iter().filter_map(|(thread, launches)| {
            let asked = launches
                .unrecorded()
                .into_iter()
                .chain(launches.unrecorded_work())
                .min()?;
            Some((thread, asked))
        })
    }

    pub(super) fn note_quiet_reports(&mut self, timeout: Duration, reports_end: impl Fn(&str) -> bool) {
        for (thread, launches) in &mut self.launches {
            if let Some(stop) = &mut launches.parent_stop
                && !stop.whole_thread
                && let Some(report) = &mut stop.unrecorded
                && report.activity == ReportActivity::AwaitingEnd
                && report.asked.elapsed() >= timeout
                && !reports_end(thread)
            {
                report.activity = ReportActivity::Silent;
            }
        }
    }

    fn report_source(&mut self, thread: &str, source: OwnTurnSource) -> OwnTurnSource {
        let continues = self.report_owns_session(thread);
        let Some(launches) = self.launches.get_mut(thread) else {
            return source;
        };
        let Some(report) = launches.parent_stop.as_mut().and_then(|stop| stop.unrecorded.as_mut()) else {
            return source;
        };
        if !continues {
            launches.parent_stop = None;
            return source;
        }
        report.activity = ReportActivity::Continued;
        report.source.clone()
    }

    pub(super) fn unrecorded_report_ended(&mut self, thread: &str) {
        if let Some(launches) = self.launches.get_mut(thread) {
            launches.end_report();
        }
    }

    fn record_held_report(&mut self, thread: &str, session: &str, turn: u64) {
        let launches = self.session_launches(thread);
        if let Some(report) = launches
            .parent_stop
            .as_mut()
            .filter(|stop| stop.session == session)
            .and_then(|stop| stop.unrecorded.take())
        {
            launches.record_report(turn, report.asked);
        } else {
            self.session_ran(thread, turn);
        }
    }

    pub(super) fn session_ran(&mut self, thread: &str, turn: u64) {
        let launches = self.session_launches(thread);
        if launches.root != Some(turn) {
            launches.parent_stop = None;
            launches.root = Some(turn);
        }
    }

    pub(super) fn session_turn(&self, thread: &str) -> Option<u64> {
        self.launches.get(thread)?.root
    }

    /// Notes that a thread has had a subagent in the harness now running.
    pub(super) fn note_subagent_thread(&mut self, thread_id: String) -> bool {
        self.subagent_threads.insert(thread_id)
    }

    pub(super) fn had_subagent(&self, thread_id: &str) -> bool {
        self.subagent_threads.contains(thread_id)
    }

    pub(super) fn forget_subagent_thread(&mut self, thread_id: &str) -> bool {
        self.launches.remove(thread_id);
        self.pending_helpers.remove(thread_id);
        self.harness_children.remove(thread_id);
        self.subagent_threads.remove(thread_id)
    }

    /// Whether a Stop of the thread still holds, so that a turn the harness
    /// begins on it is stopped as it begins.
    pub(super) fn stop_held(&self, thread_id: &str) -> bool {
        self.held_stops.contains_key(thread_id)
    }

    pub(super) fn stop_deadline_ends_harness(&self, thread: &str, turn: Option<u64>, helper: Option<&str>) -> bool {
        self.harness_stop_time(thread).is_some()
            || self.working_turn(thread).is_some_and(|active| {
                std::iter::once(active).chain(active.waiting_prompt()).any(|working| {
                    Some(working.turn) == turn && working.stop_asked.is_some_and(|stop| stop.whole_thread)
                })
            })
            || helper.is_some_and(|id| {
                self.current_helper_stops
                    .get(thread)
                    .is_some_and(|covered| covered.contains(id))
            })
    }

    fn harness_stop_time(&self, thread_id: &str) -> Option<Instant> {
        match self.held_stops.get(thread_id)? {
            StopUntil::PersonalMessage { asked, whole_thread } => {
                (*whole_thread || self.moved_commands_were_asked_to_stop(thread_id)).then_some(*asked)
            }
            StopUntil::NextTurn(asked) => Some(*asked),
            StopUntil::EarlierTurns { .. } => None,
        }
    }

    fn hold_stop(&mut self, thread_id: String, asked: Instant, whole_thread: bool) {
        if whole_thread && let Some(session) = self.launches.get_mut(&thread_id) {
            session.stop_earlier_commands(asked);
        }
        match self.held_stops.get_mut(&thread_id) {
            Some(StopUntil::PersonalMessage { whole_thread: held, .. }) => *held |= whole_thread,
            Some(StopUntil::NextTurn(_)) => {}
            _ => {
                self.held_stops
                    .insert(thread_id, StopUntil::PersonalMessage { asked, whole_thread });
            }
        }
    }

    fn hold_assignment_stop(&mut self, thread_id: &str) {
        let asked = self.harness_stop_time(thread_id).unwrap_or_else(Instant::now);
        self.held_stops.insert(thread_id.into(), StopUntil::NextTurn(asked));
    }

    pub(super) fn stop_held_for_assignment(&self, thread_id: &str) -> bool {
        matches!(self.held_stops.get(thread_id), Some(StopUntil::NextTurn(_)))
    }

    pub(super) fn personal_message_accepted(&mut self, thread_id: &str) {
        if matches!(
            self.held_stops.get(thread_id),
            Some(StopUntil::PersonalMessage { .. } | StopUntil::EarlierTurns { .. })
        ) {
            self.lift_held_stop(thread_id);
        }
    }

    pub(super) fn lift_held_stop(&mut self, thread_id: &str) {
        self.held_stops.remove(thread_id);
        self.release_harness_stop(thread_id);
    }

    fn release_harness_stop(&mut self, thread_id: &str) {
        self.current_helper_stops.remove(thread_id);
        if let Some(commands) = self.moved_commands.get_mut(thread_id) {
            for command in commands.values_mut() {
                if let Some(CommandStop::Thread(asked)) = command.stop_asked {
                    command.stop_asked = Some(CommandStop::Scoped(asked));
                }
            }
        }
    }

    pub(super) fn remember_side(&mut self, child: &str, parent: Option<&str>) {
        if let Some(parent) = parent {
            self.forget_search_match(child);
            self.side_parents.insert(child.into(), parent.into());
        } else {
            self.side_parents.remove(child);
        }
    }

    pub(super) fn remember_parent(&mut self, child: &str, assignment: Option<&(String, TaskSummary)>) {
        if let Some((parent, task)) = assignment.filter(|(_, task)| !task.independent) {
            self.remember_delegate(AttachedDelegate {
                child: child.to_owned(),
                parent: parent.clone(),
                given_in: task.state.is_active().then_some(task.turn),
            });
        } else {
            self.task_parents.remove(child);
        }
    }

    pub(super) fn remember_delegate(&mut self, delegate: AttachedDelegate) {
        self.forget_search_match(&delegate.child);
        self.task_parents
            .insert(delegate.child, (delegate.parent, delegate.given_in));
    }

    pub(super) fn attached_task_parent(&self, child: &str) -> Option<&str> {
        self.task_parents.get(child).map(|(parent, _)| parent.as_str())
    }

    pub(super) fn any_open_task(&self) -> bool {
        self.task_parents.values().any(|(_, given)| given.is_some())
    }

    pub(super) fn has_open_task(&self, child: &str) -> bool {
        self.task_parents.get(child).is_some_and(|(_, given)| given.is_some())
    }

    pub(super) fn levels_above(&self, thread: &str) -> usize {
        self.parents_above(thread).count()
    }

    pub(super) fn parents_above<'a>(&'a self, thread: &'a str) -> impl Iterator<Item = &'a str> {
        let parent = |thread: &&str| {
            let side = || self.side_parents.get(*thread).map(String::as_str);
            self.attached_task_parent(thread).or_else(side)
        };
        std::iter::successors(Some(thread), parent)
            .skip(1)
            .take(self.task_parents.len() + self.side_parents.len())
    }

    pub(super) fn attached_task_children(&self) -> impl Iterator<Item = &str> {
        self.task_parents.keys().map(String::as_str)
    }

    pub(super) fn active_task_parents(&self, thread: Option<&str>, turn: Option<u64>) -> HashSet<&str> {
        self.task_parents
            .values()
            .filter_map(|(parent, active)| {
                let active = (*active)?;
                (thread.is_none_or(|t| t == parent) && turn.is_none_or(|n| n == active)).then_some(parent.as_str())
            })
            .collect()
    }

    pub(super) fn working_children(&self, thread: &str) -> impl Iterator<Item = String> {
        self.task_parents
            .iter()
            .filter(move |(child, (parent, _))| thread == parent && self.has_live_session_work(child))
            .map(|(child, _)| child.clone())
    }

    pub(super) fn working_below(&self, origin: &str) -> Vec<String> {
        let under_origin = |child: &&String| {
            std::iter::successors(Some(child.as_str()), |thread| self.attached_task_parent(thread))
                .skip(1)
                .take(self.task_parents.len())
                .any(|above| above == origin)
        };
        self.task_parents
            .keys()
            .filter(|child| self.has_live_session_work(child))
            .filter(under_origin)
            .cloned()
            .collect()
    }

    pub(super) fn known_children(&self, thread: &str, turn: Option<u64>) -> Vec<String> {
        let turn = turn.filter(|_| !self.has_open_task(thread));
        let mut attached: HashMap<&str, Vec<&str>> = HashMap::new();
        for (child, parent) in &self.side_parents {
            if parent != thread || turn.is_none() || turn == self.working_turn_number(thread) {
                attached.entry(parent).or_default().push(child);
            }
        }
        for (child, (parent, active)) in &self.task_parents {
            if parent != thread || turn.is_none() || turn == *active {
                attached.entry(parent).or_default().push(child);
            }
        }
        let mut children = Vec::new();
        let mut seen = HashSet::from([thread]);
        let mut pending = vec![thread];
        while let Some(owner) = pending.pop() {
            for child in attached.remove(owner).unwrap_or_default() {
                if seen.insert(child) {
                    children.push(child.to_owned());
                    pending.push(child);
                }
            }
        }
        children
    }

    /// Whether a thread has active work on its current harness session that
    /// prevents detaching or switching sessions right now.
    pub(super) fn has_live_session_work(&self, thread_id: &str) -> bool {
        self.works(thread_id) || self.has_session_request(thread_id) || self.has_pending_steer(thread_id)
    }

    pub(super) fn has_waiting_subagent_request(&self, thread_id: &str) -> bool {
        self.waiting.values().any(|w| {
            w.thread_id == thread_id && w.target != RequestTarget::DeferredSecret && w.record.subagent.is_some()
        })
    }

    fn has_working_subagent(&self, thread_id: &str) -> bool {
        self.working_subagents.values().any(|s| s.thread_id == thread_id)
    }

    pub(super) fn has_waiting_request(&self, thread_id: &str) -> bool {
        self.waiting.values().any(|w| w.thread_id == thread_id)
            || self.shares.waiting_shares().any(|w| w.thread_id == thread_id)
    }

    pub(super) fn has_session_request(&self, thread: &str) -> bool {
        self.waiting
            .values()
            .any(|w| w.thread_id == thread && w.target != RequestTarget::DeferredSecret)
            || self.shares.waiting_shares().any(|w| w.thread_id == thread)
    }

    pub(super) fn steer_is_pending(&self, queued_id: &str) -> bool {
        self.pending_steers.iter().any(|p| p.queued.id == queued_id)
    }

    pub(super) fn has_pending_steer(&self, thread_id: &str) -> bool {
        self.pending_steers.iter().any(|p| p.thread_id == thread_id)
    }

    /// Whether a thread is being deleted: what its harness says of it now
    /// goes nowhere.
    pub(super) fn deleting(&self, thread_id: &str) -> bool {
        self.pending_deletes.iter().any(|p| p.thread == thread_id)
    }

    pub(super) fn on_peer_gone(&mut self, peer_id: u64) {
        // Disconnecting peer detaches reply target only; an accepted steer remains part of the turn.
        for pending in &mut self.pending_steers {
            if pending.peer_id == Some(peer_id) {
                pending.peer_id = None;
            }
        }
    }

    pub(super) fn insert_harness_child(&mut self, thread_id: &str, child_sid: &str) -> bool {
        let sessions = self.harness_children.entry(thread_id.to_string()).or_default();
        if let hash_map::Entry::Vacant(slot) = sessions.entry(child_sid.to_string()) {
            slot.insert(Vec::new());
            return true;
        }
        false
    }

    pub(super) fn latest_helper_id(&self, thread: &str, session: &str) -> Option<&str> {
        Some(&self.harness_children.get(thread)?.get(session)?.last()?.subagent_id)
    }

    pub(super) fn subagent_stop(&self, thread_id: &str, session: &str) -> SubagentStop {
        self.harness_children
            .get(thread_id)
            .and_then(|children| children.get(session))
            .and_then(|runs| runs.last())
            .map_or(SubagentStop::CheckRecord, |run| run.stop)
    }

    pub(super) fn may_resume_subagent(&self, thread_id: &str, session: &str) -> bool {
        matches!(
            self.subagent_stop(thread_id, session),
            SubagentStop::Released(_) | SubagentStop::NotAsked
        )
    }

    pub(super) fn note_subagent_end(
        &mut self,
        thread_id: &str,
        session: &str,
        subagent_id: &str,
        turn: u64,
        stopped: Option<HelperStop>,
        launcher: Option<&str>,
    ) {
        let stop = match (stopped, launcher) {
            (Some(scope), _) => SubagentStop::Asked(scope),
            (None, Some(parent)) => match self.subagent_stop(thread_id, parent) {
                SubagentStop::Released(scope) => SubagentStop::Asked(scope),
                stop => stop,
            },
            (None, None) => SubagentStop::CheckRecord,
        };
        if let Some(runs) = self
            .harness_children
            .get_mut(thread_id)
            .and_then(|children| children.get_mut(session))
            && runs.last().is_none_or(|run| run.subagent_id != subagent_id)
        {
            runs.push(SubagentRun {
                launches: Vec::new(),
                subagent_id: subagent_id.into(),
                turn,
                stop,
            });
        }
    }

    pub(super) fn helper_stop(&self, thread: &str, helper: &str) -> Option<HelperStop> {
        self.harness_children
            .get(thread)
            .and_then(|sessions| sessions.values().flatten().find(|run| run.subagent_id == helper))
            .and_then(|run| run.stop.requested_stop())
            .or_else(|| self.working_subagent(helper).and_then(WorkingSubagent::requested_stop))
    }

    fn remember_helper_stop(&mut self, thread: &str, helper: &str, scope: HelperStop) {
        if let Some(sessions) = self.harness_children.get_mut(thread)
            && let Some(run) = sessions.values_mut().flatten().find(|r| r.subagent_id == helper)
        {
            run.stop.ask(scope);
        }
    }

    pub(super) fn contains_harness_child_where(
        &self,
        child_sid: &str,
        mut match_thread: impl FnMut(&str) -> bool,
    ) -> bool {
        self.harness_children
            .iter()
            .any(|(tid, set)| set.contains_key(child_sid) && match_thread(tid))
    }

    pub(super) fn subagent_owned_by_other_where(
        &self,
        thread_id: &str,
        child_sid: &str,
        mut match_thread: impl FnMut(&str) -> bool,
    ) -> bool {
        self.harness_children
            .iter()
            .any(|(tid, set)| tid != thread_id && set.contains_key(child_sid) && match_thread(tid))
            || self
                .working_subagents
                .values()
                .any(|s| s.thread_id != thread_id && s.harness_session_id == child_sid && match_thread(&s.thread_id))
    }

    pub(super) fn has_in_flight_delete_for(&self, key: &HarnessKey) -> bool {
        self.pending_deletes
            .iter()
            .any(|p| p.harness_key == *key && p.in_flight.is_some())
    }

    pub(super) fn has_undispatched_delete_for(&self, key: &HarnessKey) -> bool {
        self.pending_deletes
            .iter()
            .any(|p| p.harness_key == *key && p.in_flight.is_none())
    }

    pub(super) fn has_active_work_for(&self, key: &HarnessKey) -> bool {
        let has_delete = self.pending_deletes.iter().any(|p| p.harness_key == *key);
        match key {
            HarnessKey::Thread(tid) => self.has_live_session_work(tid) || has_delete,
            HarnessKey::Probe(_) | HarnessKey::Title(_) | HarnessKey::ImageGen(_) => has_delete,
        }
    }

    pub(super) fn harness_children_where(&self, mut match_thread: impl FnMut(&str) -> bool) -> Vec<String> {
        self.harness_children
            .iter()
            .filter(|(tid, _)| match_thread(tid))
            .flat_map(|(_, set)| set.keys().cloned())
            .collect()
    }

    pub(super) fn clear_thread_harness_ephemeral(&mut self, thread_id: &str) {
        self.launches.remove(thread_id);
        self.pending_session_resets.remove(thread_id);
        self.subagent_threads.remove(thread_id);
        self.held_stops.remove(thread_id);
        self.current_helper_stops.remove(thread_id);
        self.pending_helpers.remove(thread_id);
        self.harness_children.remove(thread_id);
    }

    pub(super) fn fail_pending_deletes_for(&mut self, key: &HarnessKey, message: &str, replies: &mut Vec<PeerReply>) {
        let mut remaining = Vec::new();
        for pending in self.pending_deletes.drain(..) {
            if pending.harness_key == *key {
                replies.extend(pending.replies(error_reply(ErrorCode::HarnessError, message)));
            } else {
                remaining.push(pending);
            }
        }
        self.pending_deletes = remaining;
    }

    /// Threads working (in their own turn, in a subagent or in a command that
    /// moved to the background), and threads that wait for the person: with a
    /// request, or in `on_hold`. Each is sorted.
    pub(super) fn current_activity(&self, on_hold: HashSet<String>) -> (Vec<String>, Vec<String>) {
        let mut working: Vec<String> = self.threads_at_work().cloned().collect();
        working.sort();
        working.dedup();
        let mut waiting: Vec<String> = self
            .waiting
            .values()
            .map(|w| w.thread_id.clone())
            .chain(self.shares.waiting_shares().map(|w| w.thread_id.clone()))
            .chain(on_hold)
            .collect();
        waiting.sort();
        waiting.dedup();
        (working, waiting)
    }

    /// An `activity` event for peers that watch, when what is working or
    /// waiting changed since it was last said.
    pub(super) fn activity_changed(&mut self, on_hold: HashSet<String>) -> Option<Broadcast> {
        let now = self.current_activity(on_hold);
        if now == self.activity {
            return None;
        }
        self.activity = now;
        Some(Broadcast {
            thread_id: ACTIVITY.to_string(),
            message: WireEvent::Activity {
                working: self.activity.0.clone(),
                waiting: self.activity.1.clone(),
            }
            .into(),
        })
    }

    /// The turn the harness began itself that works on a thread, if one does.
    pub(super) fn harness_turn(&self, thread_id: &str) -> Option<u64> {
        self.working_turns
            .get(thread_id)
            .filter(|active| matches!(active.dispatch, TurnDispatch::HarnessStarted { .. }))
            .map(|active| active.turn)
    }

    pub(super) fn working_prompt(&self, thread: &str, turn: u64) -> Option<&WorkingTurn> {
        let active = self.working_turn(thread)?;
        let prompt = active.waiting_prompt().unwrap_or(active);
        (prompt.turn == turn).then_some(prompt)
    }

    pub(super) fn working_prompt_mut(&mut self, thread: &str, turn: u64) -> Option<&mut WorkingTurn> {
        let active = self.working_turn_mut(thread)?;
        if active.turn == turn {
            return Some(active);
        }
        let TurnDispatch::HarnessStarted { waiting, .. } = &mut active.dispatch else {
            return None;
        };
        waiting.as_deref_mut().filter(|p| p.turn == turn)
    }

    fn withdraw_waiting_prompt(&mut self, thread: &str, turn: Option<u64>) -> Option<Box<WorkingTurn>> {
        let mut prompt = self.working_turn_mut(thread)?.take_waiting_prompt(turn)?;
        if let Some(request) = prompt.private_input.as_deref() {
            self.secrets.abandon_input(request);
        }
        if let Some(delivery) = prompt.delivery.as_mut() {
            self.retire_delivery(delivery);
        }
        Some(prompt)
    }

    pub(super) fn report_from(&self, thread: &str, turn: u64) -> Option<u64> {
        let active = self.working_turn(thread).filter(|active| active.turn == turn)?;
        match &active.dispatch {
            TurnDispatch::HarnessStarted { report_from, .. } => *report_from,
            _ => None,
        }
    }

    /// The turn the harness began on a thread, when a message may take it
    /// over: not one the person asked to stop, whose Stop must go through, and
    /// not one running on a pre-move session awaiting detach.
    pub(super) fn harness_turn_to_take_over(&self, thread_id: &str) -> Option<u64> {
        if self.pending_session_resets.contains_key(thread_id) {
            return None;
        }
        self.harness_turn(thread_id).filter(|_| {
            self.working_turns
                .get(thread_id)
                .is_some_and(|t| t.stop_asked.is_none() && t.waiting_prompt().is_none())
        })
    }

    /// Something that held a turn the harness began has let it go: a
    /// subagent or a request of its thread ended. The quiet it waits for
    /// counts from now, so the harness has time to answer.
    /// After a Stop, what ends is the Stop going through, not the harness
    /// going on: the clock is left as it was.
    pub(super) fn heard_from(&mut self, thread_id: &str) {
        if let Some(active) = self.working_turns.get_mut(thread_id)
            && active.stop_asked.is_none()
            && let TurnDispatch::HarnessStarted { last_heard, .. } = &mut active.dispatch
        {
            *last_heard = Instant::now();
        }
    }

    /// A turn the harness began is not quiet while an act of it works.
    pub(super) fn note_harness_act(&mut self, thread_id: &str, turn: u64, act_id: &str, state: &ActState) {
        if let Some(active) = self.working_turns.get_mut(thread_id)
            && active.turn == turn
            && let TurnDispatch::HarnessStarted { open_acts, .. } = &mut active.dispatch
        {
            if matches!(state, ActState::Pending | ActState::Working) {
                open_acts.insert(act_id.to_string());
            } else {
                open_acts.remove(act_id);
            }
        }
    }

    /// When a turn the harness began may be taken as done: it has been quiet
    /// for `wake_quiet`, and none of its acts works, no request of its thread
    /// waits, and no subagent of its thread works. `None` while one of those
    /// still holds it.
    pub(super) fn harness_turn_quiet_in(
        &self,
        thread_id: &str,
        active: &WorkingTurn,
        wake_quiet: Duration,
    ) -> Option<Duration> {
        let TurnDispatch::HarnessStarted {
            last_heard, open_acts, ..
        } = &active.dispatch
        else {
            return None;
        };
        if active.stop_asked.is_some()
            || !open_acts.is_empty()
            || self.waiting.values().any(|request| {
                request.thread_id == thread_id
                    && matches!(request.target, RequestTarget::Harness(_) | RequestTarget::Bridge(_))
            })
            || self.shares.waiting_shares().any(|share| share.thread_id == thread_id)
            || self.has_work_beside_a_turn(thread_id)
        {
            return None;
        }
        Some(wake_quiet.saturating_sub(last_heard.elapsed()))
    }
}

impl Service {
    pub(super) fn cancel_late_subagent(&mut self, thread: &str, id: &str, session: &str) {
        if let Some(stops) = self.in_harness_batch.as_mut() {
            stops.insert(id.to_owned());
        } else if let Some(harness) = self.thread_harness_mut(thread) {
            harness.cancel_session(session);
        }
    }

    pub(super) fn compact_idle_threads(&mut self, now: Instant, log: &mut Log) -> Vec<Broadcast> {
        self.due_compactions(now)
            .into_iter()
            .flat_map(|(key, candidate)| self.compact_idle(&key, candidate, log))
            .collect()
    }

    fn compact_idle(&mut self, key: &HarnessKey, candidate: Candidate, log: &mut Log) -> Vec<Broadcast> {
        let Some(thread) = key.thread_id() else {
            return Vec::new();
        };
        if self.slot_has_active_work(key)
            || self.session_change_pending(thread)
            || self.turns.session_reset_pending(thread)
            || !self.is_thread_instance_runnable(thread)
            || self.limited_slot(thread).is_some()
        {
            return Vec::new();
        }
        let Some(instance) = self.slot_instance_id(key) else {
            return Vec::new();
        };
        let Some(harness) = self.thread_harness(thread) else {
            return Vec::new();
        };
        let session = candidate.session;
        if harness.session_for_thread(thread) != Some(&session)
            || harness.session_current_model(&session) != candidate.model.as_deref()
            || self.session_disputed(&instance, &session)
        {
            return Vec::new();
        }
        let record = self.recorded();
        if record.holds_work(thread)
            || record.stop_stands(thread)
            || record.stop_pending(Some(thread))
            || record.end_unsaved(thread)
            || record.being_deleted(thread)
            || record.archived(thread) != Ok(false)
            || record.latest_turn(thread) != Ok(Some((candidate.turn, TurnState::Done, None)))
            || record.read_only_thread(thread).ok().flatten().is_some()
            || record
                .attached_children(thread, None)
                .map_or(true, |children| !children.is_empty())
        {
            return Vec::new();
        }
        let Some(meta) = record.meta(thread).ok().flatten() else {
            return Vec::new();
        };
        if meta.harness_session_id.as_deref() != Some(&session)
            || meta.session_instance.as_deref() != Some(instance.as_str())
            || meta.harness_instance != instance
            || meta.needs_handoff
            || meta.needs_history
            || meta.has_pending_move()
            || self.lost_idle_connection(key, &instance, &session)
        {
            return Vec::new();
        }
        self.cancel_chosen_integrations(thread);
        let Some(turn) = self
            .record()
            .idle_compaction(thread, &session, unix_now())
            .map_err(|err| store_failed(log, &err))
            .ok()
            .flatten()
        else {
            return Vec::new();
        };
        let compacting = self.context_prompt(thread, &session, turn, COMPACT, true);
        self.clear_idle_since(key);
        let dispatch = TurnDispatch::PromptInFlight {
            session_id: session.clone(),
        };
        self.turns.begin_working_turn(
            thread.into(),
            WorkingTurn {
                message: COMPACT.into(),
                harness_command: true,
                ..WorkingTurn::harness(turn, meta, dispatch)
            },
        );
        if let Some(harness) = self.thread_harness_mut(thread) {
            harness.send_prompt(thread, turn, &session, None, Default::default(), COMPACT);
        }
        let mut broadcasts = self
            .record()
            .settle_thread_compactions(thread, &CompactionState::Cancelled, log);
        broadcasts.push(Broadcast {
            thread_id: thread.into(),
            message: WireEvent::Message {
                thread: thread.into(),
                turn,
                text: COMPACT.into(),
                origin: Some(TurnOrigin::Harness),
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
                sender: None,
            }
            .into(),
        });
        if compacting
            && let Some(event) = self
                .record()
                .compaction(thread, turn, None, &CompactionState::InProgress, log)
        {
            broadcasts.push(event);
        }
        broadcasts
    }

    /// Whether Lever is still setting a thread's session to what the thread
    /// asks: until it has, what the harness says the session is at is not
    /// the thread's.
    pub(super) fn settling(&self, thread_id: &str) -> bool {
        self.turns.working_turn(thread_id).is_some_and(|active| {
            !matches!(
                active.dispatch,
                TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
            )
        }) || self.changing_model_or_mode(thread_id)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn checking_prompt_folder_for_test(&self, child: &str) -> bool {
        self.turns
            .working_turn(child)
            .is_some_and(|turn| matches!(turn.dispatch, TurnDispatch::CheckingFolder))
    }

    /// Leaves folder comparisons unfinished for as long as `hold` stands.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_comparisons_for_test(&mut self, hold: bool) {
        self.turns.changes.held_for_test = hold;
    }

    /// The ended turns whose folder comparison still runs.
    #[cfg(any(test, feature = "test-support"))]
    pub fn comparisons_for_test(&self) -> Vec<(String, u64)> {
        self.turns.changes.finishing_for_test()
    }

    pub(super) fn working_parents_to_tell(&self) -> Vec<String> {
        self.turns
            .working_turns()
            .filter(|(_, active)| active.notices == Notices::Look)
            .map(|(parent, _)| parent.clone())
            .collect()
    }

    pub(super) fn may_take_notice(&self, thread: &str, turn: u64) -> bool {
        self.turns
            .working_turn(thread)
            .is_some_and(|active| active.turn == turn && active.notices == Notices::Look)
            && !self
                .turns
                .pending_notices
                .iter()
                .any(|notice| notice.is_for(thread, turn))
            && !self.turns.has_pending_steer(thread)
            && !self.turns.has_session_request(thread)
    }

    pub(super) fn next_notice_number(&mut self) -> u64 {
        self.turns.next_steer_number()
    }

    pub(super) fn notice_sent(&mut self, notice: PendingNotice) {
        self.turns.forget_notices(&notice.thread);
        self.turns.pending_notices.push(notice);
    }

    pub(super) fn set_notices(&mut self, thread: &str, turn: u64, notices: Notices) {
        if let Some(active) = self.turns.working_turn_mut(thread).filter(|active| active.turn == turn) {
            active.notices = notices;
        }
    }

    pub(super) fn links_to_keep(&self) -> Vec<crate::store::SideLink> {
        let live = |child: &str| {
            self.thread_harness(child).is_some()
                || self.has_work_to_stop(child)
                || self.recorded().waits_for_delegates(child)
        };
        let mut links = self.recorded().sides_to_keep().unwrap_or_default();
        let children: Vec<_> = self
            .turns
            .attached_task_children()
            .filter(|child| live(child))
            .collect();
        if !children.is_empty() {
            links.extend(self.recorded().delegate_links_of(&children).unwrap_or_default());
        }
        let resting = self.recorded().take_delegates_to_keep().unwrap_or_default();
        links.extend(resting.into_iter().filter(|link| !live(&link.side)));
        links.sort_by_cached_key(|link| self.turns.levels_above(&link.side));
        links
    }

    pub(super) fn modes_in_use(&self, thread_id: &str) -> Vec<String> {
        let active = self.turns.working_turn(thread_id);
        if active.is_some_and(|active| active.stop_asked.is_some()) {
            return Vec::new();
        }
        let live = self
            .thread_harness(thread_id)
            .filter(|_| !self.settling(thread_id))
            .and_then(|harness| harness.session_current_mode(harness.session_for_thread(thread_id)?));
        active
            .map(|active| active.mode.clone())
            .or_else(|| {
                (self.has_work_to_stop(thread_id) || self.recorded().waits_for_delegates(thread_id))
                    .then(|| self.recorded().last_turn_mode(thread_id).unwrap_or_default())
            })
            .into_iter()
            .chain(live.map(str::to_owned))
            .collect()
    }

    /// Ends a turn the harness began as done: it went quiet, or the person's
    /// message takes it over.
    pub(super) fn end_harness_turn(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = self.withdraw_waiting_shares(
            |w| w.thread_id == thread_id && w.turn == turn,
            "The turn ended before the share request was answered.",
        );
        self.cancel_terminal_reads(
            |r| r.thread_id == thread_id && r.turn == turn,
            "The turn ended before the terminal read finished.",
            true,
        );
        self.cancel_turn_work(
            thread_id,
            turn,
            "The turn ended before the capture finished.",
            "The turn ended before the action finished.",
        );
        let unsaved = self
            .turns
            .take_working_turn(thread_id)
            .is_some_and(|active| active.unsaved);
        if unsaved {
            broadcasts.extend(self.end_turn(thread_id, turn, TurnState::Failed, Some(UNSAVED_MESSAGE), log));
            broadcasts.push(self.recorded().turn_unanswered(thread_id, turn, Some(UNSAVED_MESSAGE)));
            return broadcasts;
        }
        broadcasts.extend(self.end_turn(thread_id, turn, TurnState::Done, None, log));
        broadcasts.push(Broadcast {
            thread_id: thread_id.to_string(),
            message: turn_ended(TurnEnd::Done, thread_id, turn),
        });
        broadcasts
    }

    pub(super) fn release_promoted_prompt(&mut self, child: &str) {
        if let Some(active) = self.turns.working_turn_mut(child)
            && let Some(turn) = active.release_follow_up()
        {
            self.cancel_prompt_check(child, turn);
        }
    }

    pub(super) fn interrupt_recovery_prompt(&mut self, child: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        self.turns.take_working_turn(child);
        let mut broadcasts = self.end_turn(child, turn, TurnState::Interrupted, None, log);
        broadcasts.push(self.recorded().turn_unanswered(child, turn, None));
        self.refresh_idle_timers();
        broadcasts
    }

    /// Ends a thread's working turn as stopped, and tells who watches the
    /// thread.
    pub(super) fn end_turn_as_stopped(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        self.turns.take_working_turn(thread_id);
        let mut broadcasts = self.end_turn(thread_id, turn, TurnState::Stopped, None, log);
        broadcasts.push(Broadcast {
            thread_id: thread_id.to_string(),
            message: turn_ended(TurnEnd::Stopped, thread_id, turn),
        });
        broadcasts
    }

    pub(super) fn hurry_message(&mut self, thread_id: &str, from_person: bool) {
        if from_person && let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.hurry_message();
        }
    }

    /// Ends the subagents and the turn that worked for a thread whose
    /// harness is gone: as stopped where the person had asked for a Stop,
    /// and as interrupted otherwise.
    pub(super) fn interrupt_thread(&mut self, tid: &str, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = self.record().end_moved_commands(tid, log);
        let now = unix_now();
        let sub_ids: Vec<String> = self
            .turns
            .working_subagents_by_id()
            .filter(|(_, s)| s.thread_id == tid)
            .map(|(id, _)| id.clone())
            .collect();
        let mut ended_subs: Vec<WorkingSubagent> = sub_ids
            .into_iter()
            .filter_map(|id| self.turns.take_working_subagent(&id))
            .collect();
        ended_subs.sort_by(|a, b| a.thread_id.cmp(&b.thread_id).then(a.subagent_id.cmp(&b.subagent_id)));
        for sub in ended_subs {
            let state = if sub.is_stopping() {
                SubagentState::Stopped
            } else {
                SubagentState::Interrupted
            };
            broadcasts.extend(self.record().subagent_ended(
                &sub.thread_id,
                sub.turn,
                &sub.subagent_id,
                state.clone(),
                None,
                log,
            ));
            let record = SubagentRecord {
                parent: sub.parent,
                controls: None,
                id: sub.subagent_id,
                title: sub.title,
                state,
                error: None,
                started: sub.started,
                ended: Some(now),
                at: None,
                seq: None,
                messages: Vec::new(),
                acts: Vec::new(),
            };
            broadcasts.push(Broadcast {
                thread_id: sub.thread_id.clone(),
                message: subagent_event(&sub.thread_id, sub.turn, &record),
            });
        }

        while !self.choosing_access(tid)
            && let Some(active) = self.turns.take_working_turn(tid)
        {
            let sender = self.unprompted_sender(&active);
            broadcasts.extend(self.tell_side(sender, log));
            let state = if active.stop_asked.is_some() {
                TurnState::Stopped
            } else {
                self.note_failure(tid, active.turn, Some(FailureCause::HarnessStopped), None, false, log);
                TurnState::Interrupted
            };
            if active.stop_asked.is_none()
                && let Some(mc) = active.move_commit
            {
                let crash_msg = "The harness stopped unexpectedly.";
                if !mc.committed {
                    let failed_move = NewThreadMove {
                        turn_number: active.turn,
                        from_instance: &mc.from_instance,
                        from_harness_name: &mc.from_harness_name,
                        from_kind: mc.from_kind,
                        from_accent: mc.from_accent.as_deref(),
                        from_model: mc.from_model.as_deref(),
                        to_instance: &mc.to_instance,
                        to_harness_name: &mc.to_harness_name,
                        to_kind: mc.to_kind,
                        to_accent: mc.to_accent.as_deref(),
                        to_model: mc.to_model.as_deref(),
                        mode_changed_to: mc.mode_changed_to.as_deref(),
                        continued_session: false,
                        failed: true,
                        error: Some(crash_msg),
                    };
                    match self.record().upsert_thread_move(tid, &failed_move) {
                        Ok(rec) => broadcasts.push(thread_moved(tid, rec.to_wire())),
                        Err(err) => store_failed(log, &err),
                    }
                } else if active.handoff_pending {
                    match self.record().mark_thread_move_failed(tid, active.turn, crash_msg) {
                        Ok(Some(rec)) => broadcasts.push(thread_moved(tid, rec.to_wire())),
                        Ok(None) => {}
                        Err(err) => store_failed(log, &err),
                    }
                }
            }
            if state == TurnState::Interrupted && self.turns.has_open_task(tid) {
                broadcasts.extend(self.close_private_requests(tid, Some(active.turn), "interrupted", log));
            }
            broadcasts.extend(self.end_turn(tid, active.turn, state.clone(), None, log));
            broadcasts.push(self.recorded().turn_lost(tid, active.turn, state));
        }
        broadcasts.extend(
            self.record()
                .settle_thread_compactions(tid, &CompactionState::Cancelled, log),
        );
        self.settle_captures(tid, None, self.in_harness_batch.is_some());
        broadcasts
    }

    /// Every thread a Stop of all of them stops: each with something that
    /// works, waits, or is on its way.
    pub(super) fn threads_to_stop(&mut self, queued: Vec<String>, log: &mut Log) -> Vec<String> {
        self.check_idle_groups();
        let desktop = self.root_ask_thread_ids(log);
        let mut threads: Vec<String> = self
            .turns
            .threads_at_work()
            .cloned()
            .chain(self.threads_with_processes())
            .chain(self.threads_with_shared_servers().map(str::to_owned))
            .chain(self.session_waits().map(|wait| wait.thread.clone()))
            .chain(self.turns.waiting_requests().map(|w| w.thread_id.clone()))
            .chain(self.turns.shares().waiting_shares().map(|w| w.thread_id.clone()))
            .chain(self.terminal_reads.thread_ids())
            .chain(self.captures.pending_thread_ids())
            .chain(self.waits.active_thread_ids())
            .chain(queued)
            .chain(self.turns.threads_wanting_drain().map(|(tid, _)| tid.clone()))
            .chain(self.turns.shares().queued_shares().map(|s| s.thread_id.clone()))
            .chain(self.turns.pending_steers().map(|s| s.thread_id.clone()))
            .chain(self.discovery.pending_send_thread_ids())
            .chain(desktop)
            .chain(self.pending_actions.active_thread_ids())
            .chain(self.active_harness_image_thread_ids())
            .collect();
        threads.sort();
        threads.dedup();
        threads
    }

    pub(super) fn work_beside_a_turn_ended(&mut self, thread_id: &str) {
        if !self.turns.works(thread_id) {
            self.turns.forget_stopped_secrets();
            self.end_turn_in_fulcrum(thread_id);
        }
    }

    /// Whether something of a thread works, waits, or is on its way, so
    /// that a Stop of it has something to stop.
    pub(super) fn has_work_to_stop(&self, thread_id: &str) -> bool {
        self.thread_harness(thread_id).is_some_and(Harness::scheduling) || self.has_work_besides_session_jobs(thread_id)
    }

    pub(super) fn has_work_besides_session_jobs(&self, thread_id: &str) -> bool {
        self.turns.works(thread_id)
            || self.turns.has_waiting_request(thread_id)
            || self.turns.secrets().awaiting_input_delivery(thread_id)
            || self.terminal_reads.has_work_for_thread(thread_id)
            || self.captures.has_work_for_thread(thread_id)
            || self.waits.has_work_for_thread(thread_id)
            || self.has_root_ask(thread_id)
            || self.pending_actions.has_work_for_thread(thread_id)
            || self.has_harness_image_work_for_thread(thread_id)
            || self.setup_pending(thread_id)
    }

    /// The first part of a Stop of a thread, or of one of its turns: what
    /// the thread waits on and has on its way is withdrawn.
    pub(super) fn withdraw_stopped_work(
        &mut self,
        thread_id: &str,
        requested_turn: Option<u64>,
        current: bool,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        // Withdraw matching requests unconditionally since harnesses can emit requests after turn end.
        let pending = requested_turn.and_then(|_| self.turns.pending_helpers.get(thread_id).cloned());
        let private_turn = if current { None } else { requested_turn };
        let mut broadcasts = self.close_private_requests(thread_id, private_turn, "stopped", log);
        broadcasts.extend(self.withdraw_requests(
            |w| {
                w.thread_id == thread_id
                    && requested_turn.is_none_or(|t| {
                        w.turn == t
                            && !w
                                .record
                                .subagent
                                .as_ref()
                                .is_some_and(|id| pending.as_ref().is_some_and(|ids| ids.contains_key(id)))
                    })
            },
            log,
        ));
        broadcasts.extend(self.withdraw_waiting_shares(
            |w| w.thread_id == thread_id && requested_turn.is_none_or(|t| w.turn == t),
            "This turn was stopped.",
        ));
        self.cancel_terminal_reads(
            |r| r.thread_id == thread_id && requested_turn.is_none_or(|t| r.turn == t),
            "This turn was stopped.",
            true,
        );
        broadcasts.extend(self.cancel_waits(
            |tid, t, _| tid == thread_id && requested_turn.is_none_or(|rt| t == rt),
            "This turn was stopped.",
            true,
        ));
        self.captures
            .cancel_for_stop(thread_id, requested_turn, "This turn was stopped.");
        if current || requested_turn.is_none() {
            self.turns.retire_secret_files(thread_id, "stopped");
        } else {
            self.secret_files().stop_turn(Some(thread_id), requested_turn);
        }
        if current {
            self.withdraw_root_asks(thread_id, "The person stopped the thread.", log);
        }
        let cancelled_actions =
            self.pending_actions
                .cancel_for_turn(thread_id, requested_turn, "This turn was stopped.");
        self.reply_later_all(cancelled_actions);
        self.pending_actions.videos().cancel(thread_id, requested_turn);

        broadcasts
    }

    pub(super) fn hold_assignment_continuation(&mut self, thread_id: &str, assigned: u64) -> Option<u64> {
        self.turns.hold_assignment_stop(thread_id);
        self.turns.harness_turn(thread_id).filter(|&turn| turn > assigned)
    }

    pub(super) fn stop_steers_for_turn(&mut self, thread_id: &str, turn: u64) {
        self.turns.stop_pending_steers(thread_id, Some(turn));
    }

    /// The last part of a Stop of a thread, or of one of its turns, once
    /// its waits are held: its subagents and its turn are asked to stop, and
    /// a turn whose prompt is not out ends.
    pub(super) fn stop_turn(
        &mut self,
        thread_id: &str,
        requested_turn: Option<u64>,
        current: bool,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        self.stop_turn_work(thread_id, requested_turn, current, true, log)
    }

    pub(super) fn stop_unprompted(&mut self, sender: &str, sent_in: Option<u64>, log: &mut Log) -> Vec<Broadcast> {
        let unprompted: Vec<_> = self
            .turns
            .pending_parent_turns()
            .filter(|(owner, sent, _, _)| *owner == sender && sent_in.is_none_or(|turn| *sent == turn))
            .map(|(_, _, parent, turn)| (parent.to_owned(), turn))
            .collect();
        let mut broadcasts = Vec::new();
        for (parent, turn) in unprompted {
            broadcasts.extend(self.stop_working_turn(&parent, Some(turn), false, Instant::now(), log));
            self.record().withdrawn_turn(&parent, turn, sender);
            self.turns.want_drain(parent);
        }
        broadcasts
    }

    pub(super) fn tell_side(&mut self, sender: Option<(String, u64)>, log: &mut Log) -> Vec<Broadcast> {
        sender.map_or_else(Vec::new, |(side, turn)| {
            let why = super::sides::NOT_DELIVERED;
            self.record().note(&side, turn, why, why, true, log)
        })
    }

    fn unprompted_sender(&self, active: &WorkingTurn) -> Option<(String, u64)> {
        active.delivery.as_ref()?.permit.side_to_tell(self)
    }

    pub(super) fn stop_turn_work(
        &mut self,
        thread_id: &str,
        requested_turn: Option<u64>,
        current: bool,
        hold: bool,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        self.record().save_text(thread_id, log);
        let mut broadcasts = self.retry_background_commands(thread_id, log);
        if let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.revoke_background_request(requested_turn.filter(|_| !current));
        }
        if current {
            self.turns.stop_pending_steers(thread_id, None);
            self.discovery.mark_pending_sends_stopped(thread_id);
        }

        let now = Instant::now();
        let mut helpers = self.turns.ask_subagents_to_stop(thread_id, requested_turn, now);
        for (id, owner) in self.record().stop_launches(thread_id, requested_turn, now) {
            if let Some(turn) = owner {
                self.turns.session_launches(thread_id).stop(Some(turn), now);
            }
            self.turns.remember_helper_stop(thread_id, &id, HelperStop::Thread(now));
            if let Some(sub) = self.turns.working_subagents.get_mut(&id) {
                helpers.include(sub, now);
            }
        }
        let stopping: Vec<_> = self
            .turns
            .working_subagents()
            .filter(|sub| sub.thread_id == thread_id && sub.is_stopping())
            .map(|sub| sub.subagent_id.clone())
            .collect();
        for subagent in stopping {
            self.record().save_subagent_stop(&subagent, log);
        }
        let of_turn = requested_turn.filter(|_| !current);
        let commands_to_stop = self.turns.ask_moved_commands_to_stop(thread_id, of_turn, now);
        // Hold against post-Stop harness turns (e.g. OpenCode replying to stopped subagents) until user sends next message.
        let leaves_nothing = self
            .turns
            .working_subagents()
            .all(|s| s.thread_id != thread_id || s.stop_asked.is_some())
            && (current
                || self.turns.moved_commands_were_asked_to_stop(thread_id) && !self.has_private_work(thread_id))
            && self.turns.working_turn(thread_id).is_none_or(|active| {
                active.covered_by_stop(requested_turn)
                    && active
                        .waiting_prompt()
                        .is_none_or(|prompt| prompt.covered_by_stop(of_turn))
            });
        let stopped_helpers = !helpers.matched.is_empty();
        let stops_beside = stopped_helpers || !commands_to_stop.is_empty();
        if hold && leaves_nothing && (current || stops_beside) {
            self.turns.hold_stop(thread_id.to_string(), now, current);
        } else if current && stopped_helpers && requested_turn.is_some() {
            self.turns
                .current_helper_stops
                .entry(thread_id.into())
                .or_default()
                .extend(helpers.matched);
        }
        if stopped_helpers && let Some(harness) = self.thread_harness_mut(thread_id) {
            for child_sid in &helpers.sessions {
                harness.cancel_session(child_sid);
            }
        }
        if (stopped_helpers || self.turns.has_unrecorded_report(thread_id))
            && (current || hold && leaves_nothing)
            && !self.turns.has_working_turn(thread_id)
            && let Some(parent_sid) = self
                .thread_harness(thread_id)
                .and_then(|h| h.session_for_thread(thread_id))
                .map(str::to_owned)
        {
            self.cancel_parent(thread_id, &parent_sid, current, None);
        }

        self.abandon_run_behind_message(thread_id, requested_turn);
        broadcasts.extend(self.stop_working_turn(thread_id, requested_turn, current, now, log));
        for call_id in commands_to_stop {
            self.stop_command(thread_id, &call_id, CommandScope::Related);
        }
        broadcasts
    }

    pub(super) fn retry_deferred_background(&mut self, broadcasts: &mut Vec<Broadcast>, log: &mut Log) {
        let pending: Vec<_> = self.turns.threads_with_deferred_background().cloned().collect();
        for thread in pending {
            broadcasts.extend(self.retry_background_commands(&thread, log));
        }
    }

    fn retry_background_commands(&mut self, thread: &str, log: &mut Log) -> Vec<Broadcast> {
        let Some(session) = self.turns.launches.get_mut(thread) else {
            return Vec::new();
        };
        let pending = std::mem::take(&mut session.unresolved);
        let mut broadcasts = Vec::new();
        for (call, fallback) in pending {
            let Ok(place) = self.recorded().act_of_call(thread, None, &call) else {
                self.turns.session_launches(thread).unresolved.insert(call, fallback);
                continue;
            };
            let Some(owner) = place.map(|act| Source::Known(act.turn)).or(fallback) else {
                self.turns.clear_deferred_background(thread, &call);
                continue;
            };
            if let Some(turn) = owner.turn() {
                self.restore_background_command(thread, turn, None, &call, &mut broadcasts, log);
            } else {
                self.hold_report_command(thread, None, &call, Some(&ActState::Background), owner);
            }
        }
        broadcasts
    }

    pub(super) fn restore_report_commands(
        &mut self,
        thread: &str,
        turn: u64,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) {
        let Some(launches) = self.turns.launches.get(thread) else {
            return;
        };
        for (session, call) in launches.background_commands(turn) {
            self.restore_background_command(thread, turn, session.as_deref(), &call, broadcasts, log);
        }
    }

    fn restore_background_command(
        &mut self,
        thread: &str,
        turn: u64,
        session: Option<&str>,
        call: &str,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) {
        let id = if let Some(session) = session {
            let Some((_, id)) = self.recorded().launched_subagent(thread, session, turn, None) else {
                return;
            };
            Some(id)
        } else {
            None
        };
        let helper = id.as_deref().zip(session);
        let state = ActState::Background;
        let moved = self.track_harness_command(thread, turn, helper, call, &state);
        let patch = crate::store::ActPatch {
            thread_id: thread,
            turn_number: turn,
            harness_call_id: call,
            is_new: true,
            kind: Some("command"),
            title: None,
            state: Some(&state),
            detail: None,
            replace_detail: false,
        };
        broadcasts.extend(self.record().command_state(&patch, id.as_deref(), log));
        if moved {
            broadcasts.push(thread_updated(thread, ThreadChange::default()));
        }
    }

    pub(super) fn open_report_command(
        &mut self,
        thread: &str,
        helper: Option<&str>,
        call: &str,
        state: Option<&ActState>,
        source: Source,
    ) {
        if !matches!(state, Some(ActState::Done | ActState::Stopped | ActState::Failed))
            && self.turns.unrecorded_report(thread) == Some(source)
        {
            let opening = self.pending_report_command(thread);
            self.turns
                .session_launches(thread)
                .open_report_command(helper, call, source, opening);
        }
        self.hold_report_command(thread, helper, call, state, source);
    }

    fn start_report_command(
        &mut self,
        thread: &str,
        helper: Option<&str>,
        call: &str,
        turn: Option<u64>,
        state: Option<&ActState>,
    ) {
        if matches!(state, Some(ActState::Working | ActState::Background))
            && let Some(opening) = self.turns.pending_opening(thread, helper, call, turn).copied()
            && let Some(started) = self.start_report_process(thread, opening)
            && let Some(pending) = self.turns.pending_opening(thread, helper, call, turn)
        {
            *pending = started;
        }
    }

    pub(super) fn hold_report_command(
        &mut self,
        thread: &str,
        helper: Option<&str>,
        call: &str,
        state: Option<&ActState>,
        source: Source,
    ) {
        self.start_report_command(thread, helper, call, source.turn(), state);
        let can_stop = self.turns.command_owner(thread, call).is_none();
        if self
            .turns
            .session_launches(thread)
            .stop_report_command(helper, call, source, state, can_stop)
        {
            self.stop_command(thread, call, CommandScope::Related);
        }
    }

    pub(super) fn track_command(
        &mut self,
        thread: &str,
        turn: u64,
        helper: Option<&str>,
        call: &str,
        state: &ActState,
    ) -> bool {
        self.track_command_state(thread, turn, helper, call, state, RecoveredCommand::default())
    }

    pub(super) fn track_harness_command(
        &mut self,
        thread: &str,
        turn: u64,
        helper: Option<(&str, &str)>,
        call: &str,
        state: &ActState,
    ) -> bool {
        let sender = helper.map(|(_, session)| session);
        self.start_report_command(thread, sender, call, Some(turn), Some(state));
        let recovered = self
            .turns
            .launches
            .get_mut(thread)
            .map_or_else(RecoveredCommand::default, |session| {
                session.recover_command(sender, call, turn, state)
            });
        self.track_command_state(thread, turn, helper.map(|(id, _)| id), call, state, recovered)
    }

    fn track_command_state(
        &mut self,
        thread: &str,
        turn: u64,
        helper: Option<&str>,
        call: &str,
        state: &ActState,
        recovered: RecoveredCommand,
    ) -> bool {
        let changed = self.turns.note_moved_command(thread, turn, helper, call, state);
        if changed {
            self.turns.goal_work_changed(thread, turn);
        }
        if !changed || *state != ActState::Background {
            return changed;
        }
        if let Some(report) = recovered.process {
            self.watch_command(thread, call.into(), report);
        }
        let ends_harness = self.turns.stop_deadline_ends_harness(thread, Some(turn), helper);
        let owner_stop = match helper {
            Some(id) => self.turns.helper_stop(thread, id).map(HelperStop::asked),
            None => self
                .turns
                .launches
                .get(thread)
                .and_then(|session| session.command_stop_time(turn)),
        };
        let stopped = owner_stop.is_some() || helper.is_none() && self.recorded().turn_stopped(thread, turn);
        let launch_stop = owner_stop.or_else(|| self.turns.inherited_stop(thread, turn));
        let stopping = stopped
            || self.recorded().turn_stopping(thread, turn)
                && !helper.is_some_and(|id| self.turns.launch_pending(thread, id));
        let Some(command) = self
            .turns
            .moved_commands
            .get_mut(thread)
            .and_then(|commands| commands.get_mut(call))
        else {
            return changed;
        };
        command.opening = recovered.opening;
        if stopping {
            let asked = launch_stop
                .or_else(|| command.stop_asked.and_then(CommandStop::asked))
                .unwrap_or_else(Instant::now);
            command.stop_asked = Some(if ends_harness {
                CommandStop::Thread(asked)
            } else {
                CommandStop::Scoped(asked)
            });
            if recovered.cancelled {
                self.stop_process(thread, call, CommandScope::Related);
            } else {
                self.stop_command(thread, call, CommandScope::Related);
            }
        }
        changed
    }

    pub(super) fn on_command_process(&mut self, thread: &str, helper: Option<&str>, call: &str, pid: u32) {
        if let Some(report) = self
            .turns
            .launches
            .get_mut(thread)
            .and_then(|session| session.defer_process(helper, call, pid))
        {
            let opening = report.opening.take();
            if let Some(id) = report.id() {
                self.note_deferred_process(thread, id, opening);
            }
            return;
        }
        let Some(command) = self.turns.command_for_process(thread, helper, call) else {
            return;
        };
        let stop = command.stop_asked;
        let report = ReportedProcess::new(pid, command.opening);
        self.watch_command(thread, call.into(), report);
        match stop {
            Some(CommandStop::Scoped(_) | CommandStop::Thread(_)) => {
                self.stop_process(thread, call, CommandScope::Related);
            }
            Some(CommandStop::ScopedTimeout(_) | CommandStop::ThreadTimeout) => {
                self.force_stop_process(thread, call);
            }
            None => {}
        }
    }

    pub(super) fn stop_helper_commands(&mut self, thread: &str, helper: &str, scope: HelperStop) {
        self.turns.remember_helper_stop(thread, helper, scope);
        let now = scope.asked();
        let mut calls = Vec::new();
        for (call, command) in self.turns.moved_commands.get_mut(thread).into_iter().flatten() {
            if command.subagent.as_deref() == Some(helper) && command.stop_asked.is_none() {
                command.stop_asked = Some(CommandStop::Scoped(now));
                calls.push(call.clone());
            }
        }
        for call in calls {
            self.stop_command(thread, &call, CommandScope::Related);
        }
    }

    pub(super) fn stop_running_command(&mut self, thread: &str, act: &str) -> bool {
        let Some(call) = self.turns.ask_command_to_stop(thread, act) else {
            return false;
        };
        self.stop_command(thread, &call, CommandScope::Selected);
        true
    }

    fn stop_command(&mut self, thread: &str, call: &str, scope: CommandScope) {
        if !self.stop_process(thread, call, scope)
            && let Some(harness) = self.thread_harness_mut(thread)
        {
            harness.stop_moved_command(call);
        }
    }

    /// Stops a turn the harness began that goes on behind a message Lever has
    /// not sent yet, since that message's turn ends without a word to the harness.
    fn abandon_run_behind_message(&mut self, thread_id: &str, requested_turn: Option<u64>) {
        let waits = self.turns.working_turn(thread_id).is_some_and(|active| {
            requested_turn.is_none_or(|turn| active.turn == turn)
                && !matches!(
                    active.dispatch,
                    TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
                )
        });
        if waits
            && let Some(harness) = self.thread_harness_mut(thread_id)
            && harness.runs_own_turn()
            && let Some(session) = harness.session_for_thread(thread_id).map(str::to_string)
        {
            harness.abandon_own_turn(&session);
        }
    }

    fn hold_pending_setting(&mut self, thread_id: &str, active: &WorkingTurn) {
        match active.dispatch {
            TurnDispatch::WaitingForMode | TurnDispatch::WaitingForEffort | TurnDispatch::WaitingForSwitches => {
                self.catalog.mode_asked(thread_id);
            }
            TurnDispatch::WaitingForModel => {
                let instance_id = self
                    .slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))
                    .unwrap_or_default();
                let desired_model = active.desired_model.clone().unwrap_or_default();
                let revert_to = self.model_to_go_back_to(thread_id, &desired_model, active.model_before_switch.clone());
                self.catalog
                    .hold_for_set_model(instance_id, thread_id, desired_model, revert_to);
            }
            _ => {}
        }
    }

    pub(super) fn finish_waiting_prompt(
        &mut self,
        thread: &str,
        turn: u64,
        outcome: crate::harness::TurnOutcome,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(prompt) = self.turns.working_prompt(thread, turn) else {
            return Vec::new();
        };
        let (state, end) = match outcome {
            _ if prompt.stop_asked.is_some() => (TurnState::Stopped, TurnEnd::Stopped),
            crate::harness::TurnOutcome::Stopped => (TurnState::Stopped, TurnEnd::Stopped),
            crate::harness::TurnOutcome::Done => (TurnState::Done, TurnEnd::Done),
            crate::harness::TurnOutcome::Failed(failure) => return self.fail_turn(thread, turn, failure, log),
        };
        let Some(prompt) = self.turns.withdraw_waiting_prompt(thread, Some(turn)) else {
            return Vec::new();
        };
        self.hold_pending_setting(thread, &prompt);
        self.forget_changes(thread, turn, log);
        self.turns.shares_mut().turn_ended(thread, turn);
        let mut events = self.record().turn_ended(thread, turn, state, None, log);
        events.push(Broadcast {
            thread_id: thread.to_owned(),
            message: turn_ended(end, thread, turn),
        });
        events
    }

    fn cancel_parent(&mut self, thread: &str, session: &str, whole_thread: bool, prompt: Option<u64>) {
        let previous = self
            .turns
            .launches
            .get(thread)
            .and_then(|launches| launches.parent_stop.as_ref())
            .filter(|sent| sent.session == session);
        if previous.is_some_and(|sent| sent.whole_thread || !whole_thread) {
            return;
        }
        let unrecorded = previous.and_then(|sent| sent.unrecorded.clone());
        if let Some(harness) = self.thread_harness_mut(thread) {
            if whole_thread {
                harness.cancel_session(session);
            } else {
                harness.cancel_prompt(session, prompt);
            }
            self.turns.session_launches(thread).parent_stop = Some(ParentStop {
                session: session.to_owned(),
                whole_thread,
                unrecorded,
            });
        }
    }

    fn stop_working_turn(
        &mut self,
        thread_id: &str,
        requested_turn: Option<u64>,
        whole_thread: bool,
        now: Instant,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let mut ended = Vec::new();
        let target = requested_turn.filter(|_| !whole_thread);
        if let Some(WorkingTurn {
            dispatch: TurnDispatch::HarnessStarted {
                waiting: Some(prompt), ..
            },
            ..
        }) = self.turns.working_turn_mut(thread_id)
            && target.is_none_or(|turn| prompt.turn == turn)
            && let TurnDispatch::PromptInFlight { session_id } = &prompt.dispatch
        {
            let session = session_id.clone();
            let turn = prompt.turn;
            let cancel = prompt.request_stop(whole_thread, now);
            self.turns.session_launches(thread_id).stop(Some(turn), now);
            self.record().save_turn_stop(thread_id, turn, log);
            if cancel
                && !whole_thread
                && let Some(harness) = self.thread_harness_mut(thread_id)
            {
                harness.cancel_prompt(&session, Some(turn));
            }
        } else if let Some(waiting) = self.turns.working_turn(thread_id).and_then(WorkingTurn::waiting_prompt)
            && target.is_none_or(|turn| waiting.turn == turn)
        {
            ended = self.finish_waiting_prompt(thread_id, waiting.turn, crate::harness::TurnOutcome::Stopped, log);
        }
        let Some(active) = self
            .turns
            .working_turn_mut(thread_id)
            .filter(|active| requested_turn.is_none_or(|turn| active.turn == turn))
        else {
            return ended;
        };

        let stop_uncommitted_move = active.move_commit.as_ref().is_some_and(|mc| !mc.committed);
        match &active.dispatch {
            TurnDispatch::PromptInFlight { session_id } | TurnDispatch::HarnessStarted { session_id, .. } => {
                let sid = session_id.clone();
                let prompt = matches!(active.dispatch, TurnDispatch::PromptInFlight { .. }).then_some(active.turn);
                let turn = active.turn;
                let cancel = active.request_stop(whole_thread, now);
                self.turns.session_launches(thread_id).stop(Some(turn), now);
                self.record().save_turn_stop(thread_id, turn, log);
                if cancel {
                    self.cancel_parent(thread_id, &sid, whole_thread, prompt);
                }
                ended
            }
            TurnDispatch::WaitingForMode | TurnDispatch::WaitingForEffort | TurnDispatch::WaitingForSwitches
                if !stop_uncommitted_move =>
            {
                // End unprompted turn now, but track modes_in_flight so the thread stays busy until the mode/effort RPC settles.
                let turn = active.turn;
                self.turns.take_working_turn(thread_id);
                self.catalog.mode_asked(thread_id);
                let mut ended = self.end_turn(thread_id, turn, TurnState::Stopped, None, log);
                self.refresh_idle_timers();
                ended.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: turn_ended(TurnEnd::Stopped, thread_id, turn),
                });
                ended
            }
            TurnDispatch::WaitingForInit
            | TurnDispatch::ChoosingAccess
            | TurnDispatch::WaitingToStartAgain { .. }
            | TurnDispatch::WaitingForPromptAccess { .. }
            | TurnDispatch::ReadyForFolderCheck
            | TurnDispatch::CheckingFolder
            | TurnDispatch::WaitingForAuthorization { .. }
            | TurnDispatch::WaitingForSession
            | TurnDispatch::WaitingForMode
            | TurnDispatch::WaitingForEffort
            | TurnDispatch::WaitingForSwitches
            | TurnDispatch::WaitingForModel
            | TurnDispatch::WaitingForChanges
            | TurnDispatch::WaitingForReport
            | TurnDispatch::WaitingForSubagentAnswer => {
                let waiting_for_model =
                    !stop_uncommitted_move && matches!(active.dispatch, TurnDispatch::WaitingForModel);
                let desired_model = active.desired_model.clone().unwrap_or_default();
                let before_switch = active.model_before_switch.clone();
                let turn = active.turn;
                self.turns.take_working_turn(thread_id);
                if stop_uncommitted_move
                    || self
                        .thread_harness(thread_id)
                        .is_some_and(crate::harness::Harness::opening_session)
                {
                    let key = HarnessKey::Thread(thread_id.to_string());
                    self.stop_harness_slot(&key, "stopped while opening a session", log);
                }
                if waiting_for_model {
                    // Keep the thread locked via pending_set_models until the in-flight set_config_option RPC settles.
                    let instance_id = self
                        .slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))
                        .unwrap_or_default();
                    let revert_to = self.model_to_go_back_to(thread_id, &desired_model, before_switch);
                    self.catalog
                        .hold_for_set_model(instance_id, thread_id, desired_model, revert_to);
                }
                let mut ended = self.end_turn(thread_id, turn, TurnState::Stopped, None, log);
                let key = HarnessKey::Thread(thread_id.to_string());
                if !self.slot_has_active_work(&key) {
                    self.forget_hold(&key);
                }
                self.refresh_idle_timers();
                ended.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: turn_ended(TurnEnd::Stopped, thread_id, turn),
                });
                ended
            }
        }
    }

    /// The Model a thread's session goes back to if a change to
    /// `switching_to` lands after the turn that asked for it stopped: none
    /// when the thread's saved Model is `switching_to`, else the saved Model,
    /// or else the one its session was on when the change was asked.
    fn model_to_go_back_to(
        &self,
        thread_id: &str,
        switching_to: &str,
        before_switch: Option<String>,
    ) -> Option<String> {
        let saved = self
            .recorded()
            .meta(thread_id)
            .ok()
            .flatten()
            .and_then(|meta| meta.model);
        if saved.as_deref() == Some(switching_to) {
            return None;
        }
        saved.or(before_switch).filter(|model| model != switching_to)
    }

    pub(super) fn commit_ready_move(
        &mut self,
        thread_id: &str,
        session_id: &str,
        log: &mut Log,
    ) -> Result<Vec<Broadcast>, Vec<Broadcast>> {
        let Some(active) = self.turns.working_turn(thread_id) else {
            return Err(Vec::new());
        };
        let Some(mc) = active.move_commit.as_ref().filter(|mc| !mc.committed).cloned() else {
            return Ok(Vec::new());
        };
        let turn_number = active.turn;
        let continued_session = mc.shared_resume;
        let new_ck = self
            .session_store_key(&HarnessKey::Thread(thread_id.to_owned()))
            .map(str::to_owned)
            .or_else(|| self.continuation_key_for_instance(&mc.to_instance));
        let retire_old = (!continued_session)
            .then(|| {
                mc.old_session_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|sid| RetiredSession {
                        instance_id: &mc.from_instance,
                        session_id: sid,
                        continuation_key: mc.old_continuation_key.as_deref(),
                    })
            })
            .flatten();
        let handoff_spec = if !continued_session && !mc.had_needs_history {
            Some((HandoffKind::Harness, Some(mc.from_harness_name.as_str())))
        } else if active.is_handoff() {
            Some((HandoffKind::Tasks, None))
        } else {
            None
        };
        let commit_payload = CommitThreadMove {
            new_instance: &mc.to_instance,
            new_harness_name: &mc.to_harness_name,
            new_continuation_key: new_ck.as_deref(),
            new_session_id: session_id,
            retire_old_session: retire_old,
            handoff: handoff_spec,
            move_record: NewThreadMove {
                turn_number,
                from_instance: &mc.from_instance,
                from_harness_name: &mc.from_harness_name,
                from_kind: mc.from_kind,
                from_accent: mc.from_accent.as_deref(),
                from_model: mc.from_model.as_deref(),
                to_instance: &mc.to_instance,
                to_harness_name: &mc.to_harness_name,
                to_kind: mc.to_kind,
                to_accent: mc.to_accent.as_deref(),
                to_model: mc.to_model.as_deref(),
                mode_changed_to: mc.mode_changed_to.as_deref(),
                continued_session,
                failed: false,
                error: None,
            },
        };
        let goal_handoff = (active.is_handoff() && active.from_person).then_some(if active.harness_command {
            crate::store::GoalDelivery::Deferred
        } else {
            crate::store::GoalDelivery::ThisTurn
        });
        match self
            .record()
            .commit_thread_move(thread_id, &commit_payload, goal_handoff)
        {
            Ok(move_record) => {
                self.settle_session(&mc.to_instance, session_id);
                if let Some(active) = self.turns.working_turn_mut(thread_id)
                    && let Some(commit) = active.move_commit.as_mut()
                {
                    commit.committed = true;
                }
                Ok(vec![
                    thread_moved(thread_id, move_record.to_wire()),
                    thread_updated(
                        thread_id,
                        ThreadChange {
                            instance: Some(mc.to_instance.clone()),
                            session_instance: Some(mc.to_instance),
                            harness_name: Some(mc.to_harness_name),
                            pending_move: Some(None),
                            ..ThreadChange::default()
                        },
                    ),
                ])
            }
            Err(err) => {
                store_failed(log, &err);
                self.dispute_session(thread_id, &mc.to_instance, session_id);
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.forget_session(thread_id);
                }
                Err(self.fail_turn(thread_id, turn_number, UNSAVED_SESSION_MESSAGE, log))
            }
        }
    }

    pub(super) fn can_recover_background_archive_hold(&self, tid: &str) -> bool {
        let key = HarnessKey::Thread(tid.to_string());
        let turn_allows_recovery = self
            .turns
            .working_turn(tid)
            .is_none_or(|t| matches!(t.dispatch, TurnDispatch::WaitingForInit));
        let has_held_turn = self
            .turns
            .working_turn(tid)
            .is_some_and(|t| matches!(t.dispatch, TurnDispatch::WaitingForInit));
        let has_held_history = self.discovery.has_undispatched_history_load(tid);
        let has_held_delete = self.turns.has_undispatched_delete_for(&key);
        let no_active_work = !self.turns.has_work_beside_a_turn(tid)
            && !self.turns.has_session_request(tid)
            && !self.turns.has_pending_steer(tid)
            && !self.terminal_reads.has_work_for_thread(tid)
            && !self.captures.has_work_for_thread(tid)
            && !self.waits.has_work_for_thread(tid)
            && !self.pending_actions.has_work_for_thread(tid)
            && !self.has_harness_image_work_for_thread(tid)
            && !self.discovery.has_dispatched_history_load(tid)
            && !self.turns.has_in_flight_delete_for(&key);
        turn_allows_recovery && no_active_work && (has_held_turn || has_held_history || has_held_delete)
    }

    pub(super) fn dispatch_turn(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        if self
            .turns
            .working_turn(thread_id)
            .is_some_and(|a| matches!(a.dispatch, TurnDispatch::ChoosingAccess))
        {
            return Vec::new();
        }
        if self.turns.session_reset_pending(thread_id) {
            let blocked = self.turns.has_work_beside_a_turn(thread_id)
                || self.turns.has_session_request(thread_id)
                || self.turns.has_pending_steer(thread_id);
            debug_assert!(
                !blocked,
                "dispatch_turn reached with live work still holding pre-move session on {thread_id}"
            );
            if !blocked {
                let retired_turn = self.turns.take_session_reset(thread_id).flatten();
                self.detach_session_for_move(thread_id, retired_turn);
            }
        }
        if let Some((access, launch)) = self.turns.working_turn(thread_id).and_then(|active| {
            Some((
                active.access.clone()?,
                active.launch.as_ref().and_then(|launch| launch.session.clone()),
            ))
        }) && let Some(harness) = self.thread_harness_mut(thread_id)
        {
            harness.prepare_access(&access, launch);
        }
        let has_session = self
            .thread_harness(thread_id)
            .and_then(|h| h.session_for_thread(thread_id))
            .is_some();
        if has_session {
            let Some(session_id) = self
                .thread_harness(thread_id)
                .and_then(|h| h.session_for_thread(thread_id))
                .map(str::to_string)
            else {
                return Vec::new();
            };
            let current_model = self
                .thread_harness(thread_id)
                .and_then(|h| h.session_current_model(&session_id))
                .map(str::to_string);
            let change = self.turns.working_turn(thread_id).and_then(|active| {
                let model = active.desired_model.as_ref()?;
                (current_model.as_deref() != Some(model.as_str())).then(|| (active.turn, model.clone()))
            });
            if let Some((turn, model)) = change {
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.set_session_model(thread_id, Some(turn), &session_id, &model);
                }
                if let Some(active) = self.turns.working_turn_mut(thread_id) {
                    active.auto_verified = false;
                    active.dispatch = TurnDispatch::WaitingForModel;
                    active.model_before_switch = current_model;
                }
                self.invalidate_held_isolation_checks();
                Vec::new()
            } else {
                self.continue_turn(thread_id, log)
            }
        } else {
            let mcp_servers = self.mcp_servers_for_thread(thread_id);
            let (turn, cwd, existing_session_id) = {
                let Some(active) = self.turns.working_turn(thread_id) else {
                    return Vec::new();
                };
                (active.turn, active.cwd.clone(), active.existing_session_id.clone())
            };
            let slot_instance = self
                .slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))
                .unwrap_or_else(|| crate::settings::OPENCODE_INSTANCE_ID.to_string());
            let effective_existing = match existing_session_id.as_deref() {
                Some(sid)
                    if !sid.is_empty()
                        && (self.session_owned_or_loading_elsewhere(&slot_instance, thread_id, sid)
                            || self.session_disputed(&slot_instance, sid)) =>
                {
                    Some("")
                }
                other => other,
            };
            if self.thread_harness(thread_id).is_some() && self.hold_session_while_departing(thread_id) {
                return Vec::new();
            }
            if let Some(session) = effective_existing.filter(|s| !s.is_empty())
                && let Err(error) = self.recorded().check_session_resume(
                    &slot_instance,
                    self.continuation_key_for_instance(&slot_instance).as_deref(),
                    session,
                )
            {
                return self.fail_turn(thread_id, turn, error, log);
            }
            if self.awaits_instructions(thread_id, turn, &cwd) {
                return Vec::new();
            }
            if self.keeps_other_instructions(thread_id, &cwd) {
                return self.restart_for_instructions(thread_id, turn, &slot_instance, log);
            }
            let copy = match self.recorded().delegates_copy(&cwd) {
                Ok(copy) => copy,
                Err(error) => return self.fail_turn(thread_id, turn, error.message().to_owned(), log),
            };
            let thread_key = HarnessKey::Thread(thread_id.to_string());
            self.park_and_clear_pending_fork_discards(&thread_key);
            let fork = self.native_fork_for_turn(thread_id, turn, &slot_instance, effective_existing);
            let continued = match &fork {
                Some(fork) => Some((fork.session.as_str(), Some(fork.turns.len() as u64))),
                None => effective_existing.map(|session| (session, None)),
            };
            self.give_instructions(thread_id, turn, continued);
            let (tool_ids, sub_ids) = self.recorded().harness_ids(thread_id);
            let references = self
                .thread_harness(thread_id)
                .filter(|h| h.needs_turn_references() && tool_ids.is_some())
                .and_then(|_| self.recorded().turn_references(thread_id));
            let known = self.catalog.known_models(&slot_instance, &cwd);
            let Some(harness) = self.thread_harness_mut(thread_id) else {
                return Vec::new();
            };
            if let Some(copy) = copy {
                harness.prepare_copy(&copy);
            }
            harness.remember_models(known);
            // Re-seed historical act/subagent IDs so a restarted harness's references resolve cleanly.
            harness.prepare_fork(fork);
            harness.remember_turn_references(references);
            if let Some(ids) = tool_ids {
                harness.remember_tool_ids(thread_id, ids);
            }
            if let Some(ids) = sub_ids {
                harness.remember_subagents(thread_id, ids);
            }
            if let Some(active) = self.turns.working_turn_mut(thread_id) {
                active.dispatch = TurnDispatch::WaitingForSession;
            }
            self.invalidate_held_isolation_checks();
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.ensure_session(thread_id, turn, &cwd, effective_existing, &mcp_servers);
            }
            self.sync_fallback_pid(&HarnessKey::Thread(thread_id.to_string()));
            Vec::new()
        }
    }

    fn native_fork_for_turn(
        &self,
        thread_id: &str,
        turn: u64,
        slot_instance: &str,
        effective_existing: Option<&str>,
    ) -> Option<crate::harness::NativeFork> {
        let thread_key = HarnessKey::Thread(thread_id.to_string());
        self.turns
            .working_turn(thread_id)
            .filter(|active| {
                self.limited_slot(thread_id).is_none()
                    && effective_existing.is_none()
                    && active.handoff_prompt.is_some()
                    && active.move_commit.is_none()
            })
            .and_then(|_| {
                self.recorded()
                    .native_fork(thread_id, turn, slot_instance)
                    .or_else(|| self.recorded().native_side(thread_id, slot_instance))
            })
            .and_then(|mut fork| {
                fork.known_sessions = Some(self.known_sessions_for_fork_excluding(Some(&thread_key))?);
                Some(fork)
            })
    }

    pub(super) fn continue_after_setting(&mut self, thread: &str, log: &mut Log) -> Vec<Broadcast> {
        if let Some(WorkingTurn {
            dispatch: TurnDispatch::HarnessStarted {
                waiting: Some(prompt), ..
            },
            ..
        }) = self.turns.working_turn_mut(thread)
        {
            prompt.dispatch = TurnDispatch::WaitingForReport;
            return Vec::new();
        }
        self.continue_turn(thread, log)
    }

    /// A turn whose session has its Model: the session is set to the
    /// thread's mode, when the harness has modes and it is in another, and
    /// then the prompt is sent.
    pub(super) fn continue_turn(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        if self
            .turns
            .working_turn(thread_id)
            .is_some_and(|a| matches!(a.dispatch, TurnDispatch::ChoosingAccess))
        {
            return Vec::new();
        }
        if self.limited_slot(thread_id).is_some() {
            if let Some(active) = self.turns.working_turn_mut(thread_id)
                && matches!(
                    active.dispatch,
                    TurnDispatch::WaitingForSession | TurnDispatch::WaitingForInit | TurnDispatch::WaitingForReport
                )
            {
                self.catalog.forget_pending_effort(thread_id);
                active.dispatch = TurnDispatch::ReadyForFolderCheck;
            }
            return Vec::new();
        }
        let holds_prompt = self.holds_prompt_during_subagent_request(thread_id);
        let has_subagent_wait = self.turns.has_waiting_subagent_request(thread_id);
        let in_batch = self.in_harness_batch.is_some();
        let Some(session_id) = self
            .thread_harness(thread_id)
            .and_then(|h| h.session_for_thread(thread_id))
            .map(str::to_string)
        else {
            return Vec::new();
        };
        let Some(active) = self.turns.working_turn(thread_id) else {
            return Vec::new();
        };
        let turn = active.turn;
        let desired_effort = active.desired_effort.clone();
        let switches = active.desired_switches.clone();
        let mode = active.mode.clone();
        if let Some(effort) = desired_effort.as_deref() {
            let offered = self
                .thread_harness(thread_id)
                .and_then(|h| h.session_effort(&session_id))
                .filter(|selector| selector.offers(effort));
            if active.effort_required && offered.is_none() {
                return self.fail_turn(
                    thread_id,
                    turn,
                    format!(
                        "This Model no longer offers {effort} effort in this folder. The first message was withheld."
                    ),
                    log,
                );
            }
            if offered.is_some_and(|selector| selector.current != effort) {
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.set_session_effort(thread_id, turn, &session_id, effort);
                }
                if let Some(active) = self.turns.working_turn_mut(thread_id) {
                    active.auto_verified = false;
                    active.dispatch = TurnDispatch::WaitingForEffort;
                }
                self.invalidate_held_isolation_checks();
                return Vec::new();
            }
        }
        if let Some(harness) = self.thread_harness_mut(thread_id)
            && let Some(now) = harness.session_switches(&session_id)
            && let wanted = crate::harness::with_switches(now.clone(), &switches)
            && (wanted != now || !harness.switches_settled(&session_id))
        {
            harness.set_session_switches(thread_id, turn, &session_id, &wanted);
            if let Some(active) = self.turns.working_turn_mut(thread_id) {
                active.auto_verified = false;
                active.dispatch = TurnDispatch::WaitingForSwitches;
            }
            self.invalidate_held_isolation_checks();
            return Vec::new();
        }
        let mut verify_auto = false;
        if crate::factory::is_auto(&mode) {
            let Some(active) = self.turns.working_turn(thread_id) else {
                return Vec::new();
            };
            let key = HarnessKey::Thread(thread_id.to_owned());
            if let Some(instance) = self.slot_instance_id(&key)
                && let Some(reason) = self.auto_unavailable(&instance, &active.cwd, active.desired_model.as_deref())
            {
                return self.choose_access(thread_id, turn, reason, log);
            }
            if self
                .thread_harness(thread_id)
                .is_none_or(|h| !h.capabilities().supports_modes)
            {
                return self.choose_access(thread_id, turn, crowbar_protocol::lever::HARNESS_WITHOUT_AUTO, log);
            }
            verify_auto = mode == "auto" && !active.auto_verified;
        }
        let needs_mode = verify_auto
            || self.thread_harness(thread_id).is_some_and(|h| {
                h.capabilities().supports_modes && h.session_current_mode(&session_id) != Some(mode.as_str())
            });
        if needs_mode {
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.set_session_mode(thread_id, Some(turn), &session_id, &mode);
            }
            if let Some(active) = self.turns.working_turn_mut(thread_id) {
                active.auto_verified = false;
                active.dispatch = TurnDispatch::WaitingForMode;
            }
            self.invalidate_held_isolation_checks();
            return Vec::new();
        }
        if self.starting_own_turn(thread_id) || in_batch && self.harness_ends_its_own_turns(thread_id) {
            if let Some(active) = self.turns.working_turn_mut(thread_id) {
                active.dispatch = TurnDispatch::WaitingForReport;
            }
            return Vec::new();
        }
        if holds_prompt && (in_batch || has_subagent_wait) {
            // Defer prompt during a harness batch (or active subagent wait) until send_held_prompts after the batch.
            if let Some(active) = self.turns.working_turn_mut(thread_id) {
                active.dispatch = TurnDispatch::WaitingForSubagentAnswer;
            }
            return Vec::new();
        }

        if self.wait_for_changes(thread_id, turn, log) {
            if let Some(active) = self.turns.working_turn_mut(thread_id) {
                active.dispatch = TurnDispatch::WaitingForChanges;
            }
            return Vec::new();
        }
        self.catalog.forget_pending_effort(thread_id);
        if let Some(active) = self.turns.working_turn(thread_id)
            && (active.needs_folder_check() || active.move_commit.as_ref().is_some_and(|pending| !pending.committed))
        {
            let check = crate::harness::PromptCheck { turn };
            let Some(harness) = self.thread_harness_mut(thread_id) else {
                return self.fail_turn(thread_id, turn, "The session ended before sending the message.", log);
            };
            if harness.prepare_prompt_access(check).is_pending() {
                if let Some(active) = self.turns.working_turn_mut(thread_id) {
                    active.dispatch = TurnDispatch::WaitingForPromptAccess { session_id };
                }
                return Vec::new();
            }
            return self.prompt_access_ready(thread_id, session_id, log);
        }
        self.send_ready_prompt(thread_id, session_id, None, log)
    }

    pub(super) fn prompt_access_ready(&mut self, thread_id: &str, session_id: String, log: &mut Log) -> Vec<Broadcast> {
        if let Some(active) = self.turns.working_turn_mut(thread_id)
            && active.needs_folder_check()
        {
            active.dispatch = TurnDispatch::ReadyForFolderCheck;
            return Vec::new();
        }
        let mut events = match self.commit_ready_move(thread_id, &session_id, log) {
            Ok(events) => events,
            Err(events) => return events,
        };
        events.extend(self.send_ready_prompt(thread_id, session_id, None, log));
        events
    }

    fn change_target(&self, thread: &str, turn: u64, log: &mut Log) -> Option<crate::store::ChangeTarget> {
        self.recorded().change_target(thread, turn).unwrap_or_else(|error| {
            store_failed(log, error.message());
            None
        })
    }

    fn registered_identities(&self, log: &mut Log) -> Option<Vec<String>> {
        self.recorded().registered_identities().unwrap_or_else(|error| {
            store_failed(log, error.message());
            None
        })
    }

    fn wait_for_changes(&mut self, thread: &str, turn: u64, log: &mut Log) -> bool {
        if self.turns.capturing_changes(thread) {
            return true;
        }
        if self.turns.changes.has_turn(thread, turn) {
            return false;
        }
        let Some(target) = self.change_target(thread, turn, log) else {
            return false;
        };
        if target.compared
            && let Err(error) = self.record().begin_changes(&target)
        {
            store_failed(log, error.message());
            return false;
        }
        let point = self.begin_recovery_point(&target, log);
        let identities = self.registered_identities(log);
        self.turns.changes.start(thread, turn, target, point, identities)
    }

    pub(super) fn change_fds(&self) -> impl Iterator<Item = std::os::fd::RawFd> {
        self.turns
            .changes
            .waits()
            .map(|(fd, _)| fd)
            .chain(self.turns.changes.checking_fd())
    }

    pub(super) fn next_change_wait(&self) -> Option<Duration> {
        let now = Instant::now();
        self.turns
            .changes
            .waits()
            .map(|(_, deadline)| deadline.saturating_duration_since(now))
            .min()
    }

    fn record_changes(&mut self, finished: changes::Finished, log: &mut Log) -> Vec<Broadcast> {
        let changes::Finished {
            thread,
            turn,
            target,
            result,
            result_published,
        } = finished;
        if !target.compared {
            return Vec::new();
        }
        let Some(current) = self
            .change_target(&thread, turn, log)
            .filter(|current| current.project == target.project && current.id == target.id)
        else {
            return vec![super::wire::files_edited(None, None)];
        };
        let result = result.filter(|_| current == target);
        let ancestors = result
            .as_ref()
            .map_or(&[][..], |(comparison, _)| comparison.ancestors.as_slice());
        if !self
            .record()
            .confirm_change_project(&thread, &target.project, ancestors)
            .unwrap_or_else(|error| {
                self.record().lost_part(&thread, turn, error.message(), log);
                false
            })
        {
            return vec![super::wire::files_edited(None, None)];
        }
        let unchanged = result
            .as_ref()
            .is_some_and(|(comparison, _)| comparison.project_unchanged());
        let summary = result
            .filter(|(r, _)| !r.incomplete || !r.files.is_empty())
            .and_then(|(comparison, at)| {
                self.record()
                    .save_changes(&target, &comparison, at)
                    .map_err(|err| self.record().lost_part(&thread, turn, err.message(), log))
                    .ok()
            });
        let beside = self.recorded().changes_beside(&target).unwrap_or_else(|error| {
            store_failed(log, error.message());
            Vec::new()
        });
        let changed = !unchanged || summary.is_none();
        if summary.is_some() && (changed || self.turns.attached_task_parent(&thread).is_some()) {
            self.turns.goal_work_changed(&thread, turn);
        }
        let overlaps = self.record().file_events(&thread, turn, summary.is_some(), log);
        std::iter::once(changes_event(&thread, turn, summary))
            .chain((changed || result_published).then(|| super::wire::files_edited(Some(thread), None)))
            .chain(
                beside
                    .into_iter()
                    .map(|(other, turn, summary)| changes_event(&other, turn, Some(summary))),
            )
            .chain(overlaps)
            .collect()
    }

    pub(super) fn close_changes(&mut self, log: &mut Log) {
        for finished in self.turns.changes.close() {
            self.record_changes(finished, log);
        }
    }

    pub(super) fn advance_changes(&mut self, log: &mut Log) -> Vec<Broadcast> {
        self.settle_recovery_points(log);
        let mut events: Vec<_> = self
            .turns
            .changes
            .advance()
            .into_iter()
            .flat_map(|finished| self.record_changes(finished, log))
            .collect();
        let ready: Vec<_> = self
            .turns
            .working_turns()
            .filter(|(thread, active)| {
                matches!(active.dispatch, TurnDispatch::WaitingForChanges)
                    && active.stop_asked.is_none()
                    && !self.turns.capturing_changes(thread)
            })
            .map(|(thread, _)| thread.clone())
            .collect();
        for thread in ready {
            events.extend(self.continue_turn(&thread, log));
        }
        events
    }

    pub(super) fn action_prompt_sent(&self, thread: &str, turn: u64) -> std::task::Poll<bool> {
        use std::task::Poll;
        match self.turns.working_prompt(thread, turn) {
            None => Poll::Ready(false),
            Some(active) if matches!(active.dispatch, TurnDispatch::PromptInFlight { .. }) => Poll::Ready(true),
            Some(_) => Poll::Pending,
        }
    }

    pub(super) fn take_prompt_delivery(&mut self, thread: &str, turn: u64) -> Option<Box<ThreadDelivery>> {
        let active = self.turns.working_turn_mut(thread)?;
        let mut delivery = active.delivery.take()?;
        if active.turn == turn
            && !active.unsaved
            && active.stop_asked.is_none()
            && delivery
                .peer
                .is_none_or(|peer| self.mcp.awaiting_prompt(peer, thread, turn))
        {
            Some(delivery)
        } else {
            delivery.check.cancel(self);
            None
        }
    }

    pub(super) fn next_authorized_prompt(&self) -> Option<Duration> {
        self.turns
            .working_turns()
            .filter_map(|(thread, active)| match active.dispatch {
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

    fn background_request(&self, thread: &str) -> Option<crate::harness::BackgroundRequest> {
        let active = self.turns.working_turn(thread)?;
        if !active.from_person
            || active.unsaved
            || active.stop_asked.is_some()
            || !self.harness_ends_its_own_turns(thread)
            || self.delegation_settings().is_none()
            || self.recorded().side_parent(thread).ok()?.is_some()
            || self
                .recorded()
                .queued(thread)
                .ok()?
                .iter()
                .any(|(_, message)| message.from_person)
        {
            return None;
        }
        Some(crate::harness::BackgroundRequest {
            turn: active.turn,
            mode: active.mode.clone(),
            cwd: active.cwd.clone(),
            revision: self.project_revision(),
        })
    }

    pub(super) fn begin_goal_prompt(&mut self, thread_id: &str, turn: u64, continuation: bool) -> Result<(), String> {
        if continuation && !self.can_continue_turn(thread_id) {
            Err(self.record().hold_goal_dispatch(thread_id, turn, "goal-access"))
        } else {
            self.record().begin_goal_dispatch(thread_id, turn)
        }
    }

    pub(super) fn check_goal_inputs(&mut self, thread: &str, turn: u64) -> Result<(), String> {
        if !matches!(self.recorded().goal_inputs_visible(thread, turn), Ok(true)) {
            return Err(self.record().hold_goal_dispatch(thread, turn, "goal-note"));
        }
        if let Some(active) = self.turns.working_prompt(thread, turn)
            && let Some(spec) = active.wait_spec.as_deref()
            && !self.matches_wait_target(thread, spec, active.folder)
        {
            return Err(self.record().hold_goal_dispatch(thread, turn, "goal-folder"));
        }
        Ok(())
    }

    pub(super) fn send_ready_prompt(
        &mut self,
        thread_id: &str,
        session_id: String,
        tasks: Option<String>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        if self.starting_own_turn(thread_id) || self.recorded().assignment_paused(thread_id) != Ok(false) {
            if let Some(active) = self.turns.working_turn_mut(thread_id) {
                active.dispatch = TurnDispatch::WaitingForReport;
            }
            return Vec::new();
        }
        let Some(turn) = self.turns.working_turn_number(thread_id) else {
            return Vec::new();
        };
        let scoped = match self.recorded().goal_turn(thread_id, turn) {
            Ok(crate::store::GoalTurn::Open) => true,
            Ok(crate::store::GoalTurn::Unscoped) => false,
            _ => return self.stop_turn_work(thread_id, Some(turn), false, false, log),
        };
        if !matches!(self.recorded().unchecked_assignment(thread_id, turn), Ok(false)) {
            return self.fail_turn(thread_id, turn, task_failure::UNCHECKED, log);
        }
        if let Some(active) = self.turns.working_turn_mut(thread_id)
            && active.delivery.is_some()
        {
            active.dispatch = TurnDispatch::WaitingForAuthorization {
                session: session_id,
                tasks,
            };
            return Vec::new();
        }
        let (
            turn,
            message,
            harness_command,
            from_person,
            carries_goals,
            handoff_prompt,
            share_prompt,
            share_images,
            share_audits,
            user_images,
            user_documents,
            delegate,
        ) = {
            let Some(active) = self.turns.working_turn(thread_id) else {
                return Vec::new();
            };
            if let Err(reason) = self
                .turns
                .secrets()
                .prompt_ready(thread_id, turn, &active.message, &active.mode)
            {
                return self.fail_turn(thread_id, turn, reason, log);
            }
            (
                active.turn,
                active.message.clone(),
                active.harness_command,
                active.from_person,
                active.carries_persons_goals(),
                active.handoff_prompt.clone(),
                active.share_prompt.clone(),
                active.share_images.clone(),
                active.share_audits.clone(),
                active.user_images.clone(),
                active.user_documents.clone(),
                active.delegate.clone(),
            )
        };
        let chosen_goal = scoped && carries_goals;
        let handoff_prompt = if carries_goals
            && self
                .turns
                .working_turn(thread_id)
                .is_some_and(|active| active.handoff_pending && active.is_handoff())
            && self.recorded().has_open_goals(thread_id).unwrap_or(true)
        {
            let mut page = match self.recorded().goal_handoff(thread_id, self.goal_confirmations()) {
                Ok(page) => page,
                Err(error) => return self.fail_turn(thread_id, turn, error.message().to_owned(), log),
            };
            self.check_goal_files(&mut page);
            if let Err(reason) = self.record().deliver_goal_handoff(thread_id, turn) {
                return self.fail_turn(thread_id, turn, reason, log);
            }
            Some(super::goal_account::handoff(page, self.offers_main_tools(thread_id)))
        } else {
            handoff_prompt
        };
        let mut share_audits = share_audits;
        let (mut resolved_images, mut image_fallback_blocks) =
            self.resolve_share_images(thread_id, share_images, &mut share_audits);
        if !user_images.is_empty()
            && let Some(att_dir) = self.recorded().attachments_dir(thread_id)
        {
            let supports_images = self
                .thread_harness(thread_id)
                .is_some_and(|h| h.capabilities().supports_prompt_images);
            for att in &user_images {
                if let Some((prompt_image, path)) = crate::attachments::load_prompt_image(&att_dir, &att.id) {
                    if supports_images {
                        resolved_images.push(prompt_image);
                    } else {
                        image_fallback_blocks.push(crate::attachments::format_attached_image_path(
                            att.label.as_deref(),
                            &att.mime_type,
                            &path,
                        ));
                    }
                }
            }
        }
        let mut resolved_documents = Vec::new();
        if !user_documents.is_empty()
            && let Some(att_dir) = self.recorded().attachments_dir(thread_id)
        {
            let supports_docs = self.thread_harness(thread_id).is_some_and(|h| {
                let caps = h.capabilities();
                caps.supports_prompt_documents || caps.supports_embedded_context || caps.supports_resource_links
            });
            for att in &user_documents {
                if let Some(prompt_doc) = crate::attachments::load_prompt_document(&att_dir, att) {
                    if supports_docs {
                        resolved_documents.push(prompt_doc);
                    } else {
                        image_fallback_blocks.push(crate::attachments::format_attached_document_path(
                            &prompt_doc.name,
                            &prompt_doc.mime_type,
                            prompt_doc.size,
                            &prompt_doc.path,
                        ));
                    }
                }
            }
        }
        let delegate_prompt = delegate.as_ref().and_then(delegation_target_prompt);
        let continuation = if scoped && !chosen_goal {
            match self.recorded().goal_return_prompt(thread_id, turn, false) {
                Ok(prompt) => prompt,
                Err(reason) => return self.fail_turn(thread_id, turn, reason, log),
            }
        } else {
            None
        };
        let goal_prompt = (chosen_goal && self.offers_main_tools(thread_id))
            .then(|| self.recorded().routing_source(thread_id, turn).ok()?.1)
            .flatten()
            .map(|target| format!(
                "The person chose project goal {} at revision {} for this whole message. Keep all work on this goal. Use project_goal to check the current wording and where work went. A correction stops earlier work. Check what was sent before proceeding. This choice grants no access or approval.",
                target.goal, target.expected_revision,
            ));
        let private_input = self
            .turns
            .working_turn(thread_id)
            .and_then(|active| active.private_input.clone());
        let mut receipts = self.check_private_recipients(Some(thread_id), log);
        receipts.extend(self.private_receipts(log));
        self.defer_broadcasts(receipts);
        let private_context = if let Some(id) = private_input.as_deref() {
            let Some(context) = self.private_input_prompt(thread_id, turn, id) else {
                return self.fail_turn(
                    thread_id,
                    turn,
                    "The private input is no longer available to this session.",
                    log,
                );
            };
            Some(context)
        } else {
            None
        };
        let private_outcomes = if harness_command {
            None
        } else {
            self.record().private_outcomes(thread_id).unwrap_or_else(|error| {
                store_failed(log, &error);
                None
            })
        };
        let assigned = self
            .turns
            .working_turn(thread_id)
            .is_some_and(|active| active.task_context == Some(TaskContext::Delegate));
        let limits = if harness_command || assigned {
            None
        } else {
            match self.work_limits(thread_id, turn) {
                Ok(limits) => limits.prompt(false),
                Err(error) => {
                    store_failed(log, &error);
                    None
                }
            }
        };
        let standalone = limits.is_none()
            && private_context.is_none()
            && private_outcomes.is_none()
            && handoff_prompt.is_none()
            && tasks.is_none()
            && share_prompt.is_none()
            && delegate_prompt.is_none()
            && goal_prompt.is_none()
            && continuation.is_none()
            && image_fallback_blocks.is_empty()
            && resolved_images.is_empty()
            && resolved_documents.is_empty();
        let compacting = self.context_prompt(thread_id, &session_id, turn, &message, standalone);
        let mut context_parts = Vec::new();
        context_parts.extend(limits.as_deref());
        if let Some(handoff) = &handoff_prompt {
            context_parts.push(handoff.as_str());
        }
        if let Some(tasks) = &tasks {
            context_parts.push(tasks.as_str());
        }
        if let Some(target) = &delegate_prompt {
            context_parts.push(target.as_str());
        }
        if let Some(target) = goal_prompt.as_ref().or(continuation.as_ref()) {
            context_parts.push(target);
        }
        if let Some(shared) = &share_prompt {
            self.share_cards().text_attached(thread_id, shared);
            context_parts.push(shared.as_str());
        }
        for block in &image_fallback_blocks {
            context_parts.push(block.as_str());
        }
        context_parts.extend(private_outcomes.as_ref().map(|(context, _)| context.as_str()));
        context_parts.extend(private_context.as_deref());
        let combined_context = (!context_parts.is_empty()).then(|| context_parts.join("\n\n"));
        if !from_person && let Err(error) = self.check_goal_inputs(thread_id, turn) {
            return self.fail_turn(thread_id, turn, error, log);
        }
        if (chosen_goal || continuation.is_some())
            && self.thread_harness(thread_id).is_some()
            && let Err(error) = self.begin_goal_prompt(thread_id, turn, !from_person)
        {
            return self.fail_turn(thread_id, turn, error, log);
        }
        if let Some(request) = private_input.as_deref()
            && (self.thread_harness(thread_id).is_none() || !self.begin_private_delivery(request, log))
        {
            return self.fail_turn(
                thread_id,
                turn,
                "Lever couldn’t record delivery of the private input.",
                log,
            );
        }
        // Prime window-event baseline before send_prompt so early turn windows are not absorbed into a late snapshot.
        self.prime_turn_waits(thread_id);
        self.begin_process_tracking(thread_id, turn);
        if let Some(suggestion) = self.slot_suggestion_mut(&HarnessKey::Thread(thread_id.into())) {
            suggestion.start(&session_id, turn, &message, from_person);
        }
        let background = self.background_request(thread_id);
        if let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.send_prompt(
                thread_id,
                turn,
                &session_id,
                combined_context.as_deref(),
                crate::harness::PromptAttachments {
                    images: &resolved_images,
                    documents: &resolved_documents,
                },
                &message,
            );
            if let Some(request) = background {
                harness.begin_background_request(request);
            }
            if let Some(request) = private_input.as_deref() {
                self.secret_files().dispatch_input(request, turn);
            }
            if let Some(active) = self.turns.working_turn_mut(thread_id) {
                active.private_outcomes = private_outcomes.map(|(_, ids)| ids);
            }
            self.secret_files().prompt_sent(thread_id, turn);
            self.turns.session_ran(thread_id, turn);
            self.record().prompt_sent(thread_id, turn, log);
        }
        self.hurry_message(thread_id, from_person);
        if let Some(active) = self.turns.working_turn_mut(thread_id) {
            active.dispatch = TurnDispatch::PromptInFlight {
                session_id: session_id.clone(),
            };
            active.share_prompt = None;
            active.share_images.clear();
        }
        let mut broadcasts = self
            .record()
            .settle_thread_compactions(thread_id, &CompactionState::Cancelled, log);
        if compacting
            && let Some(event) = self
                .record()
                .compaction(thread_id, turn, None, &CompactionState::InProgress, log)
        {
            broadcasts.push(event);
        }
        if !share_audits.is_empty() {
            if let Ok(encoded) = serde_json::to_string(&share_audits) {
                self.record().turn_shares(thread_id, turn, &encoded, log);
            }
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: turn_shares_event(thread_id, turn, &share_audits),
            });
        }
        broadcasts
    }

    /// Fails the working turn of a thread. A failure that comes for a turn
    /// that has ended already, or for one before the turn now working,
    /// changes nothing: that turn's end is in the record.
    pub(super) fn fail_turn(
        &mut self,
        thread_id: &str,
        turn: u64,
        failure: impl Into<Failure>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Failure {
            message,
            cause,
            resets_at,
            passing,
            ours,
            ..
        } = failure.into();
        let message = self.turns.secrets().redact(thread_id, &message);
        let message = message.as_ref();
        if let Some(waiting) = self.turns.withdraw_waiting_prompt(thread_id, Some(turn)) {
            let sender = self.unprompted_sender(&waiting);
            self.forget_changes(thread_id, turn, log);
            self.turns.shares_mut().turn_ended(thread_id, turn);
            self.note_failure(thread_id, turn, cause, resets_at, ours, log);
            let mut events = self
                .record()
                .turn_ended(thread_id, turn, TurnState::Failed, Some(message), log);
            events.extend(self.tell_side(sender, log));
            events.push(self.recorded().turn_unanswered(thread_id, turn, Some(message)));
            return events;
        }
        if self
            .turns
            .working_turn(thread_id)
            .is_none_or(|active| active.turn != turn)
        {
            return Vec::new();
        }
        let passing =
            passing.or_else(|| (cause == Some(FailureCause::Unreachable)).then_some(StartFailure::Unreachable));
        let mut told = Vec::new();
        if let Some(reason) = passing {
            match self.start_failed(thread_id, turn, &reason, log) {
                AfterFailure::StartsAgain(broadcasts) => return broadcasts,
                AfterFailure::Spent(broadcasts) => told = broadcasts,
                AfterFailure::Ends => {}
            }
        }
        let mut broadcasts = told;
        broadcasts.extend(self.withdraw_waiting_shares(
            |w| w.thread_id == thread_id && w.turn == turn,
            "The turn failed before the share request was answered.",
        ));
        self.cancel_terminal_reads(
            |r| r.thread_id == thread_id && r.turn == turn,
            "The turn failed before the terminal read finished.",
            true,
        );
        self.cancel_turn_work(
            thread_id,
            turn,
            "The turn failed before the capture finished.",
            "The turn failed before the action finished.",
        );
        let active = self.turns.take_working_turn(thread_id);
        let sender = active.as_ref().and_then(|active| self.unprompted_sender(active));
        self.drop_thread_capture_sessions(thread_id);
        if let Some(active) = active
            && let Some(mc) = active.move_commit
        {
            if !mc.committed {
                let key = HarnessKey::Thread(thread_id.to_owned());
                if (active.task_context.is_some() || mc.ready_session.is_some())
                    && self.slot_instance_id(&key).as_deref() == Some(&mc.to_instance)
                {
                    self.stop_harness_slot(&key, "after a failed move", log);
                }
                let failed_move = NewThreadMove {
                    turn_number: turn,
                    from_instance: &mc.from_instance,
                    from_harness_name: &mc.from_harness_name,
                    from_kind: mc.from_kind,
                    from_accent: mc.from_accent.as_deref(),
                    from_model: mc.from_model.as_deref(),
                    to_instance: &mc.to_instance,
                    to_harness_name: &mc.to_harness_name,
                    to_kind: mc.to_kind,
                    to_accent: mc.to_accent.as_deref(),
                    to_model: mc.to_model.as_deref(),
                    mode_changed_to: mc.mode_changed_to.as_deref(),
                    continued_session: false,
                    failed: true,
                    error: Some(message),
                };
                match self.record().upsert_thread_move(thread_id, &failed_move) {
                    Ok(rec) => broadcasts.push(thread_moved(thread_id, rec.to_wire())),
                    Err(err) => store_failed(log, &err),
                }
            } else if active.handoff_pending {
                match self.record().mark_thread_move_failed(thread_id, turn, message) {
                    Ok(Some(rec)) => broadcasts.push(thread_moved(thread_id, rec.to_wire())),
                    Ok(None) => {}
                    Err(err) => store_failed(log, &err),
                }
            }
        }
        self.note_failure(thread_id, turn, cause, resets_at, ours, log);
        broadcasts.extend(self.end_turn(thread_id, turn, TurnState::Failed, Some(message), log));
        broadcasts.extend(self.tell_side(sender, log));
        self.refresh_idle_timers();
        broadcasts.push(self.recorded().turn_unanswered(thread_id, turn, Some(message)));
        broadcasts
    }

    /// Records how a turn ended. An end the database does not take is kept
    /// and tried again on each wake, so the thread is not left working in the
    /// record after its turn is over. Returns any flushed streaming text
    /// broadcasts that must precede the terminal turn event.
    pub(super) fn end_turn(
        &mut self,
        thread_id: &str,
        turn: u64,
        state: TurnState,
        error: Option<&str>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        self.finish_foreground_commands(thread_id, turn, None);
        let mut broadcasts = self.record().flush_turn_text(thread_id, turn, log);
        broadcasts.extend(self.take_image_broadcasts());
        let compaction_end = match state {
            TurnState::Failed => CompactionState::Failed,
            _ => CompactionState::Cancelled,
        };
        let settled_compactions = self.record().settle_compactions(thread_id, turn, &compaction_end, log);
        if !settled_compactions.is_empty() {
            self.cancel_compaction(&HarnessKey::Thread(thread_id.to_owned()));
            broadcasts.extend(settled_compactions);
        }
        let mut compared = false;
        if self.turns.changes.has_turn(thread_id, turn) {
            let target = self.change_target(thread_id, turn, log);
            let identities = self.registered_identities(log);
            if let Some(finished) = self.turns.changes.finish(thread_id, turn, target.as_ref(), identities) {
                broadcasts.extend(self.record_changes(finished, log));
                compared = true;
            }
        }
        // Clear unconsumed share audits at turn end (keeping share_act_calls for late updates) so future turns do not leak withholding.
        self.look_at_reported_pictures(thread_id);
        self.pending_actions.viewed().turn_ended(thread_id);
        self.settle_captures(thread_id, Some(turn), self.in_harness_batch.is_some());
        self.turns.shares_mut().turn_ended(thread_id, turn);
        self.end_turn_in_fulcrum(thread_id);
        let goes_on = self.queue_can_follow(thread_id, turn, &state);
        broadcasts.extend(self.record().turn_ended(thread_id, turn, state, error, log));
        broadcasts.extend(self.finish_ended_command_wait(thread_id, turn, log));
        broadcasts.extend(self.record().file_events(thread_id, turn, compared, log));
        if goes_on
            && !self.turns.has_working_turn(thread_id)
            && self.recorded().has_queued(thread_id)
            && !self.recorded().queue_waits_for_person(thread_id)
        {
            self.turns.want_drain(thread_id.to_string());
        }
        broadcasts.extend(self.show_settled_videos(thread_id));
        self.flush_retired_allowances();
        broadcasts
    }

    /// Sends the prompts that waited on a subagent's request, once no
    /// subagent of their thread asks.
    pub(super) fn send_held_prompts(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let ready: Vec<String> = self
            .turns
            .working_turns()
            .filter(|(tid, active)| match active.dispatch {
                TurnDispatch::WaitingForReport => !self.starting_own_turn(tid),
                TurnDispatch::WaitingForSubagentAnswer => {
                    !self.holds_prompt_during_subagent_request(tid) || !self.turns.has_waiting_subagent_request(tid)
                }
                _ => false,
            })
            .filter(|(tid, _)| self.recorded().assignment_paused(tid) == Ok(false))
            .map(|(tid, _)| tid.clone())
            .collect();
        let mut broadcasts = Vec::new();
        for thread_id in ready {
            broadcasts.extend(self.continue_turn(&thread_id, log));
        }
        broadcasts
    }

    /// Shows in a thread what its harness wrote outside its protocol before
    /// it ended.
    pub(super) fn note_harness_exit(&mut self, thread_id: &str, tail: &str, log: &mut Log) -> Vec<Broadcast> {
        if tail.is_empty() {
            return Vec::new();
        }
        let after_turn = !self.turns.has_working_turn(thread_id);
        let text = format!("The harness ended. The last it wrote:\n{tail}");
        self.record_note(thread_id, HARNESS_EXITED_SOURCE, &text, after_turn, log)
    }

    /// Keeps a note on a thread's newest turn and tells who is watching.
    pub(super) fn record_note(
        &mut self,
        thread_id: &str,
        raw_json: &str,
        plain_text: &str,
        after_turn: bool,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(turn) = self.turn_for_update(thread_id) else {
            return Vec::new();
        };
        self.record()
            .note(thread_id, turn, raw_json, plain_text, after_turn, log)
    }

    fn report_precedes_prompt(&self, thread: &str, source: &OwnTurnSource) -> bool {
        let Some(active) = self.turns.working_turn(thread) else {
            return false;
        };
        let in_flight = matches!(active.dispatch, TurnDispatch::PromptInFlight { .. });
        if !in_flight
            && !matches!(
                active.dispatch,
                TurnDispatch::WaitingForMode
                    | TurnDispatch::ChoosingAccess
                    | TurnDispatch::WaitingForEffort
                    | TurnDispatch::WaitingForSwitches
                    | TurnDispatch::WaitingForModel
                    | TurnDispatch::WaitingForChanges
                    | TurnDispatch::WaitingForReport
                    | TurnDispatch::WaitingForPromptAccess { .. }
                    | TurnDispatch::ReadyForFolderCheck
                    | TurnDispatch::CheckingFolder
                    | TurnDispatch::WaitingForAuthorization { .. }
                    | TurnDispatch::WaitingForSubagentAnswer
            )
        {
            return false;
        }
        let awaiting_access =
            !in_flight && (matches!(active.dispatch, TurnDispatch::ChoosingAccess) || active.mode == "auto");
        let scoped = |turn| {
            !matches!(
                self.recorded().goal_turn(thread, turn),
                Ok(crate::store::GoalTurn::Unscoped)
            )
        };
        match source {
            OwnTurnSource::Scheduled => true,
            OwnTurnSource::Report { turn, reference } => !reference.is_empty() && *turn != active.turn,
            OwnTurnSource::Callback if awaiting_access => {
                self.turns.had_subagent(thread) || self.harness_ends_its_own_turns(thread)
            }
            OwnTurnSource::Callback => {
                !in_flight
                    && self.turns.had_subagent(thread)
                    && !self.subagent_request_holds_prompt(thread)
                    && self
                        .turns
                        .session_turn(thread)
                        .is_some_and(|source| scoped(source) || scoped(active.turn))
            }
        }
    }

    fn stop_unrecorded_report(
        &mut self,
        thread: &str,
        session: Option<&str>,
        source: OwnTurnSource,
        reason: &'static str,
    ) {
        if self
            .turns
            .launches
            .get(thread)
            .and_then(|launches| launches.parent_stop.as_ref())
            .is_some_and(|stop| Some(stop.session.as_str()) == session && stop.unrecorded.is_some())
        {
            return;
        }
        let Some(session) = session.filter(|_| self.turns.harness_stop_time(thread).is_none()) else {
            self.request_kill_for_thread(thread, reason);
            return;
        };
        self.turns.session_launches(thread).parent_stop = None;
        self.cancel_parent(thread, session, false, None);
        if let Some(stop) = &mut self.turns.session_launches(thread).parent_stop {
            stop.unrecorded = Some(UnrecordedReport {
                asked: Instant::now(),
                source,
                activity: ReportActivity::AwaitingEnd,
            });
            self.await_report_processes(thread);
        }
    }

    pub(super) fn record_session_turn(
        &mut self,
        thread_id: &str,
        opens: bool,
        message: &str,
        source: OwnTurnSource,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> Option<SessionTurn> {
        let source = if opens {
            self.turns.report_source(thread_id, source)
        } else {
            source
        };
        let separate_prompt = opens && self.report_precedes_prompt(thread_id, &source);
        if !separate_prompt && self.choosing_access(thread_id) {
            return None;
        }
        // If harness starts speaking before a subagent-held prompt dispatches (without prior speech), fail unsent turn so it becomes its own turn.
        if opens
            && !separate_prompt
            && self.turns.had_subagent(thread_id)
            && self.subagent_request_holds_prompt(thread_id)
            && let Some(active) = self.turns.working_turn(thread_id)
            && !active.heard_before_prompt
            && !matches!(
                active.dispatch,
                TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
            )
        {
            let turn = active.turn;
            let active = self.turns.take_working_turn(thread_id)?;
            let sender = self.unprompted_sender(&active);
            // Hold the thread via modes_in_flight/pending_set_models until in-flight session config RPCs settle.
            self.hold_pending_setting(thread_id, &active);
            broadcasts.extend(self.end_turn(thread_id, turn, TurnState::Failed, Some(NOT_SENT_MESSAGE), log));
            broadcasts.extend(self.tell_side(sender, log));
            broadcasts.push(self.recorded().turn_unanswered(thread_id, turn, Some(NOT_SENT_MESSAGE)));
        }
        if !separate_prompt && let Some(active) = self.turns.working_turn_mut(thread_id) {
            // Mark pre-prompt harness output so a later subagent wait cannot drop this taken-over turn as unsent.
            if opens
                && !matches!(
                    active.dispatch,
                    TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
                )
            {
                active.heard_before_prompt = true;
            }
            // Ignore non-opening updates (e.g., closing acts) after Stop so quiet stop timers still fire.
            let goes_on = opens || active.stop_asked.is_none();
            if let TurnDispatch::HarnessStarted { last_heard, .. } = &mut active.dispatch
                && goes_on
            {
                *last_heard = Instant::now();
            }
            return Some(SessionTurn::new(active.turn));
        }
        let session_id = self
            .thread_harness(thread_id)
            .and_then(|h| h.session_for_thread(thread_id))
            .map(str::to_string);
        let settled = !self.turns.deleting(thread_id) && !self.recorded().turn_end_unsaved(thread_id);
        let held_on_failure = |service: &Self| {
            service.turns.stop_held(thread_id)
                || service.turns.has_unrecorded_report(thread_id)
                || match &source {
                    OwnTurnSource::Scheduled => false,
                    OwnTurnSource::Report { turn, reference } if !reference.is_empty() => service
                        .recorded()
                        .harness_source_stopped(thread_id, *turn)
                        .unwrap_or(true),
                    OwnTurnSource::Callback | OwnTurnSource::Report { .. } => {
                        service.turns.session_turn(thread_id).is_some_and(|turn| {
                            matches!(service.recorded().harness_source_stopped(thread_id, turn), Ok(true))
                        })
                    }
                }
        };
        if opens && self.recorded().turn_end_unsaved(thread_id) && held_on_failure(self) {
            self.stop_unrecorded_report(
                thread_id,
                session_id.as_deref().filter(|_| !separate_prompt),
                source,
                "it went on under a Stop while Lever could not record a turn for it",
            );
            return None;
        }
        let ends_its_own_turns = self.harness_ends_its_own_turns(thread_id);
        let begins = ends_its_own_turns || self.turns.had_subagent(thread_id);
        let (true, Some(session_id)) = (opens && settled && begins, session_id) else {
            if separate_prompt {
                self.request_kill_for_thread(thread_id, "could not start a separate turn for a report");
                return None;
            }
            return self.turn_for_update(thread_id).map(SessionTurn::new);
        };
        let meta = match self.recorded().meta(thread_id) {
            Ok(Some(meta)) => meta,
            Ok(None) => return None,
            Err(err) => {
                store_failed(log, &err);
                if separate_prompt || held_on_failure(self) {
                    self.stop_unrecorded_report(
                        thread_id,
                        (!separate_prompt).then_some(session_id.as_str()),
                        source,
                        "could not read the thread for a new harness turn",
                    );
                    return None;
                }
                return self.turn_for_update(thread_id).map(SessionTurn::new);
            }
        };
        let separate = separate_prompt || ends_its_own_turns || !matches!(source, OwnTurnSource::Callback);
        let (origin, report) = match &source {
            OwnTurnSource::Scheduled => (None, None),
            OwnTurnSource::Report { turn, reference }
                if !reference.is_empty()
                    && meta.latest_turn.is_some_and(|latest| (1..=latest).contains(turn))
                    && matches!(self.recorded().turn_state(thread_id, *turn), Ok(Some(_))) =>
            {
                (Some(*turn), Some((*turn, reference)))
            }
            OwnTurnSource::Report { .. } if separate_prompt => {
                self.request_kill_for_thread(thread_id, "could not verify the source of a report");
                return None;
            }
            OwnTurnSource::Callback | OwnTurnSource::Report { .. } => (self.turns.session_turn(thread_id), None),
        };
        let whole_thread = self.turns.harness_stop_time(thread_id).is_some();
        let held = self.turns.stop_held(thread_id)
            || self.turns.has_unrecorded_report(thread_id)
            || origin.is_some_and(|turn| self.recorded().harness_source_stopped(thread_id, turn).unwrap_or(true));
        let report_mode = if self.choosing_access(thread_id) {
            self.thread_harness(thread_id)
                .and_then(|harness| harness.session_current_mode(&session_id))
                .map(str::to_owned)
        } else {
            None
        };
        self.cancel_chosen_integrations(thread_id);
        let start = if held {
            HarnessStart::Stopping
        } else if separate {
            HarnessStart::Separate
        } else {
            HarnessStart::Continue
        };
        let Ok(turn) =
            self.record()
                .harness_turn_opened(thread_id, start, message, origin, report_mode.as_deref(), log)
        else {
            if separate_prompt || held {
                self.stop_unrecorded_report(
                    thread_id,
                    (!separate_prompt).then_some(session_id.as_str()),
                    source,
                    "could not record a separate harness turn",
                );
                return None;
            }
            return self.turn_for_update(thread_id).map(SessionTurn::new);
        };
        broadcasts.extend(self.end_scheduled_retries(thread_id, log));
        self.clear_idle_since(&HarnessKey::Thread(thread_id.to_string()));
        if let Some(slot) = self.turns.session_reset_mut(thread_id) {
            *slot = Some(turn);
        }
        if let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.own_turn_recorded(turn);
        }
        let recovered = held && self.turns.has_unrecorded_report(thread_id);
        if held {
            self.turns.record_held_report(thread_id, &session_id, turn);
            self.track_held_report(thread_id, turn, recovered);
            self.cancel_parent(thread_id, &session_id, whole_thread, None);
        }
        let report_from = if let Some((source, reference)) = report
            && source < turn
        {
            match self.record().bind_turn_reference(thread_id, turn, reference) {
                Ok(())
                    if !held
                        && self
                            .thread_harness(thread_id)
                            .and_then(|harness| harness.reporting_request())
                            .is_some_and(|request| request.turn == source) =>
                {
                    Some(source)
                }
                Ok(()) => None,
                Err(err) => {
                    store_failed(log, &err);
                    self.request_kill_for_thread(thread_id, "could not save the turn reference");
                    None
                }
            }
        } else {
            None
        };
        let waiting = if separate_prompt {
            let mut prompt = self.turns.working_turns.remove(thread_id)?;
            if !matches!(
                prompt.dispatch,
                TurnDispatch::PromptInFlight { .. }
                    | TurnDispatch::ChoosingAccess
                    | TurnDispatch::WaitingForMode
                    | TurnDispatch::WaitingForEffort
                    | TurnDispatch::WaitingForSwitches
                    | TurnDispatch::WaitingForModel
            ) {
                self.forget_changes(thread_id, prompt.turn, log);
                prompt.dispatch = TurnDispatch::WaitingForReport;
            }
            Some(Box::new(prompt))
        } else {
            None
        };
        let dispatch = TurnDispatch::HarnessStarted {
            session_id,
            report_from,
            waiting,
            last_heard: Instant::now(),
            open_acts: HashSet::new(),
        };
        let mut active = WorkingTurn::harness(turn, meta, dispatch);
        if held {
            let now = Instant::now();
            let asked = self.turns.launch_stop_time(thread_id, turn).unwrap_or(now);
            active.request_stop(whole_thread, asked);
            self.turns.session_launches(thread_id).stop_held_report(turn, asked);
        } else {
            self.begin_process_tracking(thread_id, turn);
        }
        self.turns.begin_working_turn(thread_id.to_string(), active);
        broadcasts.push(Broadcast {
            thread_id: thread_id.to_string(),
            message: WireEvent::Message {
                thread: thread_id.to_string(),
                turn,
                text: message.into(),
                origin: Some(TurnOrigin::Harness),
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
                sender: None,
            }
            .into(),
        });
        Some(if recovered {
            self.turns.recovered_session_turn(thread_id, turn)
        } else {
            SessionTurn::new(turn)
        })
    }

    /// Withdraws the requests that wait and match, answering each
    /// `cancelled` to a harness that still runs.
    pub(super) fn withdraw_requests(&mut self, which: impl Fn(&Waiting) -> bool, log: &mut Log) -> Vec<Broadcast> {
        let mut ids: Vec<String> = self
            .turns
            .waiting_requests_by_id()
            .filter(|(_, w)| w.target != RequestTarget::DeferredSecret && which(w))
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        let mut broadcasts = Vec::new();
        for id in ids {
            if let Some((tid, target)) = self.turns.waiting_request(&id).map(|w| (w.thread_id.clone(), w.target)) {
                match target {
                    RequestTarget::Access | RequestTarget::DeferredSecret => {}
                    RequestTarget::Harness(handle) => {
                        if let Some(harness) = self.thread_harness_mut(&tid) {
                            harness.answer_permission(handle, None);
                        }
                    }
                    RequestTarget::Bridge(peer) => {
                        if let Some(reply) = self.detach_expired_secret_call(peer) {
                            self.reply_later(reply);
                            continue;
                        }
                        if let Some((reply, allowances)) = self.mcp.decline(peer) {
                            if let Some(check) = allowances {
                                self.cancel_thread_allowances(check);
                            }
                            self.reply_later(reply);
                        }
                    }
                }
            }
            let reason = self
                .turns
                .waiting_request(&id)
                .filter(|waiting| waiting.record.kind == crate::mcp::TOOL_REQUEST_SECRET)
                .map(|_| "interrupted");
            if reason.is_some() {
                self.secret_files()
                    .answer_calls(&id, CallReply::Refused("The private request was interrupted."));
            }
            broadcasts.extend(self.record().request_ended(&id, RequestState::Withdrawn, reason, log));
        }
        broadcasts
    }

    /// Detaches a moved thread's pre-move harness session once no live work
    /// remains on it. Returns `true` when no pre-move session remains attached
    /// (either none was pending or it was just detached).
    pub(super) fn flush_pending_session_reset(&mut self, thread_id: &str) -> bool {
        if !self.turns.session_reset_pending(thread_id) {
            return true;
        }
        if self.turns.has_live_session_work(thread_id) {
            return false;
        }
        let retired_turn = self.turns.take_session_reset(thread_id).flatten();
        self.detach_session_for_move(thread_id, retired_turn);
        true
    }

    fn detach_session_for_move(&mut self, thread_id: &str, retired_turn: Option<u64>) {
        self.end_session_wait(thread_id);
        self.park_and_clear_pending_fork_discards(&HarnessKey::Thread(thread_id.to_string()));
        if let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.detach_session(thread_id, retired_turn);
        }
        if let Some(launches) = self.turns.launches.get_mut(thread_id) {
            launches.root = None;
            launches.parent_stop = None;
        }
        self.catalog.forget_session_folder(thread_id);
        self.drop_thread_capture_sessions(thread_id);
        self.mcp.forget_thread(thread_id);
    }

    /// Lets go of the session a thread had before it moved to another
    /// folder: now, or, when the move came from a turn of its own that
    /// still works on it, once that work is done.
    pub(super) fn retire_session_for_move(
        &mut self,
        thread_id: &str,
        latest_turn: Option<u64>,
        from_active_turn: bool,
    ) {
        let retired_turn = self.turns.session_turn(thread_id).or(latest_turn);
        if from_active_turn && self.turns.has_live_session_work(thread_id) {
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.retiring_after_move();
            }
            self.turns.mark_session_reset(thread_id.to_string(), retired_turn);
        } else {
            self.turns.take_session_reset(thread_id);
            self.detach_session_for_move(thread_id, retired_turn);
        }
    }

    pub(super) fn turn_for_update(&self, thread_id: &str) -> Option<u64> {
        if let Some(active) = self.turns.working_turn(thread_id) {
            return Some(active.turn);
        }
        self.recorded()
            .meta(thread_id)
            .ok()
            .flatten()
            .and_then(|m| m.current_turn)
    }
}

fn changes_event(thread: &str, turn: u64, summary: Option<ChangeSummary>) -> Broadcast {
    Broadcast {
        thread_id: thread.to_owned(),
        message: WireEvent::TurnChanges {
            thread: thread.to_owned(),
            turn,
            changes: summary.unwrap_or(ChangeSummary {
                files: 0,
                incomplete: true,
                with_others: 0,
            }),
        }
        .into(),
    }
}

fn delegation_target_prompt(target: &TurnDelegate) -> Option<String> {
    if let Some(choice) = &target.saved {
        let mut assignments = Vec::new();
        for member in &choice.members {
            let mut assignment = serde_json::to_value(&member.target).ok()?;
            assignment["role"] = member.role.as_str().into();
            if member.access.limited() {
                assignment["access"] = member.access.id().into();
            }
            if let Some(child) = &member.continue_child {
                assignment["continue_child"] = child.as_str().into();
            }
            assignments.push(assignment);
        }
        let mut payload = serde_json::json!({"assignments": assignments});
        if choice.members.iter().any(|member| member.continue_child.is_some()) {
            payload["messages"] = choice.messages.into();
        }
        if let Some(team) = &choice.team {
            payload["team"] = team.as_str().into();
        }
        let escaped = crate::format::escape_prompt_json(&payload.to_string());
        return Some(format!(
            "<delegation-target>\n\
             The person chose these assignments for this message: {escaped}\n\
             Give each member its own brief. Use `delegate` once with a new key and the exact fields above, in order. Leave out `access` and `continue_child` where absent.\n\
             Keep the usual project rules, access limits and confirmation. Ask the person before replacing a choice.\n\
             </delegation-target>"
        ));
    }
    let mut payload = serde_json::to_value(target).ok()?;
    if !DelegateAccess::LIMITS.contains(&target.access) {
        payload.as_object_mut()?.remove("access");
    }
    let escaped = crate::format::escape_prompt_json(&payload.to_string());
    Some(format!(
        "<delegation-target>\n\
         The person named this delegation target on this message for one assignment: {escaped}\n\
         Write the brief yourself and call `delegate` with one assignment using that exact `instance`, `model` and `effort`. Keep `access` when present. Otherwise leave it out.\n\
         Do not start a task group, do not treat this as extra access or skipped confirmation, and ask the person first before replacing this target.\n\
         </delegation-target>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::ProductionHarnessFactory;
    use crate::store::Store;

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "crowbar-lever-turns-test-{}-{}",
                std::process::id(),
                crate::sys::random_hex(6)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn failed_ownership_lookup_skips_native_fork() {
        let dir = TempDir::new();
        let db_path = dir.0.join("lever.sqlite");
        let now = unix_now();
        let store = Store::open(&db_path, now).unwrap();
        let mut service = Service::new(
            store,
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.0.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );

        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute_batch(
            "INSERT INTO threads (id, title, cwd, harness_instance, harness_name, session_instance, harness_session_id, session_continuation_key, mode, created_at, updated_at)
             VALUES ('source', 'Source', '/tmp', 'fixture', 'Fixture', 'fixture', 'sess-src', 'ck-1', 'ask-first', 1, 1);
             INSERT INTO turns (thread_id, turn_number, message, answer, state, continuation_ref, created_at, ended_at)
             VALUES ('source', 1, 'Hello', 'World', 'done', 'turn-1', 1, 2);
             INSERT INTO threads (id, title, cwd, harness_instance, harness_name, mode, needs_handoff, handoff_kind, created_at, updated_at)
             VALUES ('child', 'Child', '/tmp', 'fixture', 'Fixture', 'ask-first', 1, 'fork', 2, 2);
             INSERT INTO turns (thread_id, turn_number, message, answer, state, created_at, ended_at)
             VALUES ('child', 1, 'Hello', 'World', 'done', 1, 2);
             INSERT INTO thread_forks (thread_id, request_key, source, boundary, message, latest, native)
             VALUES ('child', 'k1', 'source', 1, 'reply', 1, 0);",
        )
        .unwrap();

        let meta = service.store.thread_meta("child").unwrap().unwrap();
        let mut working = WorkingTurn::harness(2, meta, TurnDispatch::WaitingForSession);
        working.handoff_prompt = Some("<thread-history>Hello</thread-history>".into());
        service.turns.begin_working_turn("child".into(), working);

        let ok = service.native_fork_for_turn("child", 2, "fixture", None);
        assert!(ok.is_some());
        assert!(
            ok.as_ref()
                .and_then(|f| f.known_sessions.as_ref())
                .is_some_and(|list| list.iter().any(|s| s == "sess-src"))
        );

        db.execute_batch("DROP TABLE ignored_sessions;").unwrap();
        assert!(service.native_fork_for_turn("child", 2, "fixture", None).is_none());
    }

    #[test]
    fn a_server_attached_to_its_command_keeps_the_same_stop_deadline() {
        let mut turns = TurnTracker::default();
        for call in ["server", "command", "another"] {
            assert!(turns.note_moved_command("thread", 1, None, call, &ActState::Background));
            turns.bind_command("thread", 1, None, call, call);
        }
        assert_eq!(turns.ask_command_to_stop("thread", "server").as_deref(), Some("server"));
        let deadline = turns.moved_command_stops(&turns.latest_stops()).next().unwrap();
        turns.transfer_command_stop("thread", "server", "command");
        assert!(turns.note_moved_command("thread", 1, None, "server", &ActState::Done));
        assert_eq!(
            turns.moved_command_stops(&turns.latest_stops()).collect::<Vec<_>>(),
            [deadline]
        );
        assert_eq!(turns.ask_command_to_stop("thread", "command"), None);
        assert_eq!(
            turns.overdue_commands(Duration::ZERO),
            [("thread".into(), Some("command".into()))]
        );
        assert!(turns.overdue_commands(Duration::ZERO).is_empty());
    }

    #[test]
    fn a_command_stop_has_one_deadline_and_only_a_thread_stop_can_widen_it() {
        let mut turns = TurnTracker::default();
        assert!(turns.note_moved_command("thread", 1, None, "command", &ActState::Background));
        turns.bind_command("thread", 1, None, "command", "act");
        assert_eq!(turns.ask_command_to_stop("thread", "act").as_deref(), Some("command"));
        assert_eq!(turns.ask_command_to_stop("thread", "act"), None);
        assert_eq!(
            turns.overdue_commands(Duration::ZERO),
            [("thread".into(), Some("command".into()))]
        );
        assert_eq!(turns.ask_command_to_stop("thread", "act"), None);
        assert!(turns.overdue_commands(Duration::ZERO).is_empty());
        assert!(
            turns
                .ask_moved_commands_to_stop("thread", None, Instant::now())
                .is_empty()
        );
        assert_eq!(turns.overdue_commands(Duration::ZERO), [("thread".into(), None)]);
    }

    #[test]
    fn a_wider_command_stop_keeps_the_first_deadline_before_and_after_timeout() {
        for expired in [false, true] {
            let mut turns = TurnTracker::default();
            assert!(turns.note_moved_command("thread", 1, None, "command", &ActState::Background));
            turns.bind_command("thread", 1, None, "command", "act");
            assert_eq!(turns.ask_command_to_stop("thread", "act").as_deref(), Some("command"));
            let first = turns.moved_command_stops(&turns.latest_stops()).next().unwrap();
            if expired {
                assert_eq!(
                    turns.overdue_commands(Duration::ZERO),
                    [("thread".into(), Some("command".into()))]
                );
            }
            let later = first + Duration::from_secs(1);
            assert!(turns.ask_moved_commands_to_stop("thread", None, later).is_empty());
            assert_eq!(turns.moved_command_stops(&turns.latest_stops()).next(), Some(first));
            assert_eq!(turns.overdue_commands(Duration::ZERO), [("thread".into(), None)]);
            assert!(turns.ask_moved_commands_to_stop("thread", None, later).is_empty());
            assert!(turns.overdue_commands(Duration::ZERO).is_empty());
        }
    }

    #[test]
    fn a_wider_stop_gives_an_inherited_helper_stop_a_deadline_without_cancelling_again() {
        let mut turns = TurnTracker::default();
        let mut helper = worker("reader", 1);
        helper.stop_asked = Some(HelperStop::individual());
        turns.hold_working_subagent("reader".into(), helper);
        let first = Instant::now();
        for (turn, asked) in [(Some(1), first), (None, first + Duration::from_secs(1))] {
            let stops = turns.ask_subagents_to_stop("thread", turn, asked);
            assert!(stops.matched.contains("reader") && stops.sessions.is_empty());
            assert_eq!(turns.working_subagents["reader"].thread_stop(), Some(first));
        }
    }

    #[test]
    fn a_stop_only_marks_matching_launchers_until_their_session_is_resumed_or_forgotten() {
        let mut tracker = TurnTracker::default();
        let subagent = || WorkingSubagent {
            parent: None,
            controls: None,
            cancelled_run: None,
            thread_id: "thread".into(),
            turn: 4,
            subagent_id: "subagent".into(),
            harness_session_id: "session".into(),
            title: "Worker".into(),
            started: 0,
            stop_asked: None,
            stop_saved: None,
        };
        for delete in [false, true] {
            assert!(tracker.insert_harness_child("thread", "session"));
            tracker.ask_subagents_to_stop("thread", Some(4), Instant::now());
            tracker.hold_working_subagent("subagent".into(), subagent());
            tracker.ask_subagents_to_stop("thread", Some(5), Instant::now());
            assert!(matches!(
                tracker.subagent_stop("thread", "session"),
                SubagentStop::NotAsked
            ));
            tracker.ask_subagents_to_stop("thread", Some(4), Instant::now());
            tracker.take_working_subagent("subagent");
            assert!(!tracker.insert_harness_child("thread", "session"));
            assert!(matches!(
                tracker.subagent_stop("thread", "session"),
                SubagentStop::Asked(_)
            ));
            for scope in [Some(4), None] {
                tracker.hold_working_subagent("subagent".into(), subagent());
                tracker.take_working_subagent("subagent");
                tracker.ask_subagents_to_stop("thread", Some(5), Instant::now());
                tracker.note_subagent_end("thread", "session", "subagent", 4, Some(HelperStop::individual()), None);
                assert!(matches!(
                    tracker.subagent_stop("thread", "session"),
                    SubagentStop::NotAsked
                ));
                let nested = format!("nested-{scope:?}");
                assert!(tracker.insert_harness_child("thread", &nested));
                assert!(!tracker.may_resume_subagent("thread", &nested));
                tracker.note_subagent_end("thread", &nested, &nested, 4, None, Some("session"));
                assert!(tracker.may_resume_subagent("thread", &nested));
                assert!(matches!(
                    tracker.subagent_stop("thread", &nested),
                    SubagentStop::NotAsked
                ));
                assert!(
                    tracker
                        .ask_subagents_to_stop("thread", scope, Instant::now())
                        .matched
                        .is_empty()
                );
                assert!(matches!(
                    tracker.subagent_stop("thread", "session"),
                    SubagentStop::Asked(_)
                ));
                assert!(matches!(
                    tracker.subagent_stop("thread", &nested),
                    SubagentStop::Asked(_)
                ));
                assert!(!tracker.may_resume_subagent("thread", &nested));
            }
            if delete {
                tracker.forget_subagent_thread("thread");
            } else {
                tracker.clear_thread_harness_ephemeral("thread");
            }
            assert!(matches!(
                tracker.subagent_stop("thread", "session"),
                SubagentStop::CheckRecord
            ));
        }
    }

    fn stopped_launcher(dir: &TempDir) -> (Service, rusqlite::Connection) {
        let path = dir.0.join("lever.sqlite");
        let service = Service::new(
            Store::open(&path, unix_now()).unwrap(),
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.0.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('thread','opencode','OpenCode','ask-first','Thread','/',1,1);
             INSERT INTO turns (thread_id,turn_number,message,state,created_at)
                VALUES ('thread',1,'Start','stopped',1),('thread',2,'Continue','working',2);
             INSERT INTO subagents (id,harness_instance,thread_id,turn_number,harness_session_id,title,state,created_at,seq)
                VALUES ('sub','opencode','thread',1,'launcher','Launcher','done',1,1);",
        )
        .unwrap();
        (service, db)
    }

    #[test]
    fn goal_integration_a_group_change_alone_notifies_project_watchers() {
        for changed in ["dependency", "figures"] {
            let dir = TempDir::new();
            let project = TempDir::new();
            let root = project.0.canonicalize().unwrap();
            std::fs::write(root.join("dependency"), "original").unwrap();
            std::fs::create_dir(root.join("figures")).unwrap();
            let (mut service, db) = stopped_launcher(&dir);
            let mut log = Log::open(dir.0.join("test.log")).unwrap();
            let folder = crate::project::Folder {
                path: root.to_str().unwrap().to_owned(),
                identity: crowbar_protocol::lever::DirectoryIdentity::at(&root).unwrap().0,
            };
            let id = service.record().open_project(&folder, None).unwrap();
            db.execute(
                "UPDATE threads SET cwd=?1,project_id=?2,project_state='chosen' WHERE id='thread'",
                [&folder.path, &id],
            )
            .unwrap();
            let target = service.change_target("thread", 2, &mut log).unwrap();
            service.record().begin_changes(&target).unwrap();
            let comparison =
                crate::project::history::Comparison::group_change_for_test(&target.scope, &root.join(changed));
            let finished = changes::Finished {
                thread: "thread".into(),
                turn: 2,
                target,
                result: Some((comparison, unix_now())),
                result_published: false,
            };
            let notices = service.record_changes(finished, &mut log);
            assert!(
                notices.iter().any(|notice| {
                    let crate::channel::EventFrame::Event(event) = &notice.message else {
                        return false;
                    };
                    notice.thread_id == "@projects"
                        && matches!(event.as_ref(), WireEvent::FilesEdited {
                            thread: Some(thread), run_id: None, review_id: None
                        } if thread == "thread")
                }),
                "The group change on {changed} went unreported"
            );
        }
    }

    fn worker(id: &str, turn: u64) -> WorkingSubagent {
        WorkingSubagent {
            parent: None,
            controls: None,
            cancelled_run: None,
            thread_id: "thread".into(),
            turn,
            subagent_id: id.into(),
            harness_session_id: id.into(),
            title: "Worker".into(),
            started: 1,
            stop_asked: None,
            stop_saved: None,
        }
    }

    #[test]
    fn native_controls_a_late_launch_never_borrows_a_replacement_runs_stop() {
        let mut tracker = TurnTracker::default();
        tracker.insert_harness_child("thread", "reader");
        tracker.hold_working_subagent("reader".into(), worker("reader", 1));
        tracker.await_launcher("thread", "reader", 11);
        tracker.take_working_subagent("reader");
        let mut replacement = worker("replacement", 2);
        replacement.harness_session_id = "reader".into();
        replacement.stop_asked = Some(HelperStop::individual());
        tracker.hold_working_subagent("replacement".into(), replacement);
        tracker.await_launcher("thread", "replacement", 12);
        let earlier = tracker.awaiting_launch("thread", 11);
        assert_eq!(earlier.len(), 1);
        assert_eq!(earlier[0].id, "reader");
        assert!(earlier[0].current_session.is_none());
        assert!(earlier[0].stop.is_none());
        let later = tracker.awaiting_launch("thread", 12);
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].id, "replacement");
        assert_eq!(later[0].current_session, Some("reader"));
        assert!(matches!(later[0].stop, Some(HelperStop::Individual(_))));
    }

    fn stopping_reader(dir: &TempDir) -> (Service, String, Log) {
        let (mut service, _db) = stopped_launcher(dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        service.handle_subagent_updated(
            "thread",
            "reader",
            crate::service::subagents::SubagentUpdate {
                title: Some("Reader"),
                state: Some(SubagentState::Working),
                error: None,
                launch: Some(crate::harness::SubagentLaunch {
                    turn: Some(2),
                    ..Default::default()
                }),
            },
            &mut log,
        );
        let id = service
            .recorded()
            .working_subagent_of_session("thread", "reader")
            .unwrap()
            .subagent_id
            .clone();
        assert_eq!(
            service
                .recorded()
                .tool_caller("thread", true, Some("reader"), "Stopped.")
                .unwrap(),
            (2, Some(id.clone()))
        );
        service.stop_helper_commands("thread", &id, HelperStop::individual());
        service.turns.working_subagents.get_mut(&id).unwrap().controls =
            Some(crowbar_protocol::lever::SubagentControls::stopping(7));
        (service, id, log)
    }

    #[test]
    fn native_controls_a_stopping_reader_loses_tool_access_and_cannot_launch_unstopped_work() {
        let dir = TempDir::new();
        let (mut service, id, _log) = stopping_reader(&dir);
        service.stop_timeout = Duration::ZERO;
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
        let record = service.recorded();
        assert!(record.subagent_stop_asked(&id));
        assert!(record.request_comes_too_late("thread", Some("reader")));
        let access = record.tool_caller("thread", true, Some("reader"), "Stopped.");
        let nested = record.stop_over_launcher("thread", "reader", "nested", 2);
        assert_eq!(
            (access.is_ok(), matches!(nested, Some(HelperStop::Individual(_)))),
            (false, true)
        );
        assert!(record.history_turn("thread", "reader", true).is_none());
        let mut child = worker("nested", 2);
        child.stop_asked = nested;
        service.turns.hold_working_subagent("nested".into(), child);
        assert!(service.recorded().subagent_stop_asked("nested"));
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
        service.turns.ask_subagents_to_stop("thread", None, Instant::now());
        assert!(
            service
                .turns
                .working_subagent("nested")
                .unwrap()
                .thread_stop()
                .is_some()
        );
    }

    #[test]
    fn an_expired_helper_gives_an_individually_stopped_child_its_own_response_time() {
        let dir = TempDir::new();
        let (mut service, parent, _log) = stopping_reader(&dir);
        service.stop_timeout = Duration::from_secs(60);
        let mut nested = worker("nested", 2);
        nested.stop_asked = service.recorded().stop_over_launcher("thread", "reader", "nested", 2);
        assert!(matches!(nested.stop_asked, Some(HelperStop::Individual(_))));
        service.turns.hold_working_subagent("nested".into(), nested);
        service.turns.take_working_subagent(&parent);
        let mut older = worker("older", 1);
        older.stop_asked = Some(HelperStop::Thread(
            Instant::now().checked_sub(service.stop_timeout).unwrap(),
        ));
        service.turns.hold_working_subagent("older".into(), older);
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
        service.stop_timeout = Duration::ZERO;
        assert_eq!(service.threads_overdue_to_stop_a_subagent(), ["thread"]);
        service.turns.take_working_subagent("older");
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
    }

    #[test]
    fn native_controls_a_refused_stop_allows_the_reader_to_start_new_commands() {
        let dir = TempDir::new();
        let (mut service, id, mut log) = stopping_reader(&dir);
        assert!(service.track_command("thread", 2, Some(&id), "before", &ActState::Background));
        assert!(service.turns.moved_commands["thread"]["before"].stop_asked.is_some());
        service.handle_subagent_updated(
            "thread",
            "reader",
            crate::service::subagents::SubagentUpdate {
                title: None,
                state: None,
                error: None,
                launch: None,
            },
            &mut log,
        );
        assert!(!service.recorded().subagent_stop_asked(&id));
        assert!(service.track_command("thread", 2, Some(&id), "after", &ActState::Background));
        assert!(service.turns.moved_commands["thread"]["after"].stop_asked.is_none());
        assert!(service.turns.moved_commands["thread"]["before"].stop_asked.is_some());
    }

    #[test]
    fn native_controls_one_helpers_unsaved_stop_preserves_other_callers_history() {
        let dir = TempDir::new();
        let (mut service, id, mut log) = stopping_reader(&dir);
        let db = rusqlite::Connection::open(dir.0.join("lever.sqlite")).unwrap();
        let prompt = WorkingTurn::harness(
            2,
            service.recorded().meta("thread").unwrap().unwrap(),
            TurnDispatch::PromptInFlight {
                session_id: "root".into(),
            },
        );
        service.turns.begin_working_turn("thread".into(), prompt);
        service
            .turns
            .hold_working_subagent("sibling".into(), worker("sibling", 2));
        db.execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_subagent:*'
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
        assert_eq!(
            service.recorded().history_turn("thread", "root", false),
            Some((2, None))
        );
        service.record().save_subagent_stop(&id, &mut log);
        let record = service.recorded();
        assert!(record.stop_pending(None));
        assert!(record.standing_choices("thread", 2).unwrap().is_empty());
        assert!(!record.work_stop_pending("thread"));
        assert_eq!(record.history_turn("thread", "reader", true), None);
        assert_eq!(record.history_turn("thread", "root", false), Some((2, None)));
        assert_eq!(
            record.history_turn("thread", "sibling", true),
            Some((2, Some("sibling".into())))
        );
        service
            .record()
            .retry_stop(crate::service::journal::PendingStop::Queue("other".into()));
        assert!(service.recorded().standing_choices("thread", 2).is_err());
    }

    #[test]
    fn native_controls_a_retry_after_a_refusal_cannot_stop_the_next_run() {
        for (block_clear, interrupt) in [(false, false), (true, false), (false, true), (true, true)] {
            let dir = TempDir::new();
            let (mut service, id, mut log) = stopping_reader(&dir);
            let db = rusqlite::Connection::open(dir.0.join("lever.sqlite")).unwrap();
            let reject = if block_clear {
                "DELETE ON meta WHEN OLD.key GLOB 'stopping_subagent:*'"
            } else {
                "INSERT ON meta WHEN NEW.key GLOB 'stopping_subagent:*'"
            };
            db.execute_batch(&format!(
                "CREATE TRIGGER full BEFORE {reject} BEGIN SELECT RAISE(ABORT,'full'); END;"
            ))
            .unwrap();
            db.execute_batch(
                "CREATE TRIGGER untouchable BEFORE UPDATE ON subagents BEGIN SELECT RAISE(ABORT,'busy'); END;",
            )
            .unwrap();
            service.record().save_subagent_stop(&id, &mut log);
            assert_eq!(service.recorded().stop_pending(None), !block_clear);
            service.handle_subagent_updated(
                "thread",
                "reader",
                crate::service::subagents::SubagentUpdate {
                    title: None,
                    state: None,
                    error: None,
                    launch: None,
                },
                &mut log,
            );
            assert!(!service.recorded().subagent_stop_asked(&id));
            assert_eq!(service.recorded().stop_pending(None), block_clear);
            let marks = "SELECT count(*) FROM meta WHERE key='stopping_subagent:'||?1";
            let marked = || db.query_row(marks, [&id], |row| row.get::<_, bool>(0)).unwrap();
            assert_eq!(marked(), block_clear);
            if interrupt {
                service.interrupt_thread("thread", &mut log);
                assert_eq!(service.recorded().stop_pending(None), block_clear);
                db.execute_batch("DROP TRIGGER full").unwrap();
                service.retry_stops(&mut log);
                assert!(!service.recorded().stop_pending(None));
                drop(service);
                db.execute_batch("DROP TRIGGER untouchable").unwrap();
                let store = Store::open(&dir.0.join("lever.sqlite"), unix_now()).unwrap();
                let row = store.subagent_summary("thread", "reader").unwrap().unwrap();
                assert_eq!(row.state, SubagentState::Interrupted);
                continue;
            }
            service.turns.working_subagents.get_mut(&id).unwrap().controls =
                Some(crowbar_protocol::lever::SubagentControls::stop_only(8, "Reading"));
            db.execute_batch("DROP TRIGGER full; DROP TRIGGER untouchable").unwrap();
            service.retry_stops(&mut log);
            assert!(!service.recorded().stop_pending(None));
            assert!(!marked());
            assert!(!service.recorded().subagent_stop_asked(&id));
            service.interrupt_thread("thread", &mut log);
            let row = service
                .recorded()
                .subagent_summary("thread", "reader")
                .unwrap()
                .unwrap();
            assert_eq!(row.state, SubagentState::Interrupted);
        }
    }

    #[test]
    fn native_controls_a_stopping_reader_is_stopped_on_interrupt_and_exit() {
        for (exit, reject_end) in [(false, true), (true, true), (false, false), (true, false)] {
            let dir = TempDir::new();
            let (mut service, id, mut log) = stopping_reader(&dir);
            let path = dir.0.join("lever.sqlite");
            let db = rusqlite::Connection::open(&path).unwrap();
            db.execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_subagent:*'
                 BEGIN SELECT RAISE(ABORT,'full'); END;",
            )
            .unwrap();
            if reject_end {
                db.execute_batch(
                    "CREATE TRIGGER refuse_end BEFORE UPDATE ON subagents BEGIN SELECT RAISE(ABORT,'busy'); END;",
                )
                .unwrap();
            }
            service.record().save_subagent_stop(&id, &mut log);
            assert!(service.recorded().stop_pending(None));
            if exit {
                service.interrupt_thread("thread", &mut log);
            } else {
                service.handle_subagent_updated(
                    "thread",
                    "reader",
                    crate::service::subagents::SubagentUpdate {
                        title: None,
                        state: Some(SubagentState::Interrupted),
                        error: None,
                        launch: None,
                    },
                    &mut log,
                );
            }
            assert_eq!(service.recorded().stop_pending(None), reject_end);
            db.execute_batch("DROP TRIGGER full").unwrap();
            if reject_end {
                service.retry_stops(&mut log);
                db.execute_batch("DROP TRIGGER refuse_end").unwrap();
            }
            assert!(!service.recorded().stop_pending(None));
            drop(service);
            let store = Store::open(&path, unix_now()).unwrap();
            let row = store.subagent_summary("thread", "reader").unwrap().unwrap();
            assert_eq!(
                row.state,
                SubagentState::Stopped,
                "exit={exit}, reject_end={reject_end}"
            );
        }
    }

    fn pending_reader_stop(dir: &TempDir, reject: Option<&str>) -> (Service, rusqlite::Connection, Log, String) {
        let (mut service, db) = stopped_launcher(dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        service.stop_timeout = Duration::ZERO;
        start_prompt(&mut service, 2);
        let run = crate::harness::SubagentLaunch::next_id();
        service.handle_subagent_updated(
            "thread",
            "reader",
            crate::service::subagents::SubagentUpdate {
                title: Some("Reader"),
                state: Some(SubagentState::Working),
                error: None,
                launch: Some(crate::harness::SubagentLaunch {
                    turn: Some(1),
                    pending: Some(run),
                    ..Default::default()
                }),
            },
            &mut log,
        );
        let id = service
            .recorded()
            .working_subagent_of_session("thread", "reader")
            .unwrap()
            .subagent_id
            .clone();
        service.turns.working_subagents.get_mut(&id).unwrap().controls =
            Some(crowbar_protocol::lever::SubagentControls::stopping(7));
        if let Some(reject) = reject {
            db.execute_batch(&format!(
                "CREATE TRIGGER full BEFORE {reject} BEGIN SELECT RAISE(ABORT,'full'); END;"
            ))
            .unwrap();
        }
        service.identify_launch("thread", run, None, Some(2), Default::default(), &mut log);
        assert_eq!(service.recorded().stop_pending(None), reject.is_some());
        assert!(!service.recorded().work_stop_pending("thread"));
        assert!(
            service
                .recorded()
                .working_subagent(&id)
                .unwrap()
                .thread_stop()
                .is_none()
        );
        (service, db, log, id)
    }

    #[test]
    fn native_controls_a_pending_launch_uses_its_confirmed_turn_for_the_stop_deadline() {
        let dir = TempDir::new();
        let (mut service, db, mut log, id) = pending_reader_stop(&dir, Some("UPDATE OF owner_turn ON subagents"));
        service.turns.hold_working_subagent("old".into(), worker("old", 1));
        let reply = service.handle_stop("thread", Some(2), &mut log).reply.unwrap();
        assert_eq!(reply.refusal_code(), Some(&ErrorCode::StorageError));
        service.turns.take_working_turn("thread");
        assert!(!service.recorded().subagent_stop_asked("old"));
        assert!(
            service
                .recorded()
                .working_subagent(&id)
                .unwrap()
                .thread_stop()
                .is_some()
        );
        assert_eq!(service.threads_overdue_to_stop_a_subagent(), ["thread"]);
        assert_eq!(service.own_next_wait(), Some(Duration::ZERO));
        db.execute_batch("DROP TRIGGER full").unwrap();
        service.retry_stops(&mut log);
        assert_eq!(service.threads_overdue_to_stop_a_subagent(), ["thread"]);
    }

    #[test]
    fn native_controls_stopping_the_last_pending_helper_holds_late_replies() {
        for already_stopping in [false, true] {
            let dir = TempDir::new();
            let (mut service, db, mut log, id) = pending_reader_stop(&dir, Some("UPDATE OF owner_turn ON subagents"));
            service.turns.take_working_turn("thread");
            db.execute_batch(
                "UPDATE turns SET state='done' WHERE turn_number=2;
                 INSERT INTO turns (thread_id,turn_number,message,state,created_at)
                 VALUES ('thread',3,'Independent','done',3);",
            )
            .unwrap();
            if already_stopping {
                service.stop_turn_work("thread", Some(2), false, false, &mut log);
            }
            assert!(!service.turns.stop_held("thread"));
            let before = service.recorded().working_subagent(&id).unwrap().thread_stop();
            let reply = service.handle_stop("thread", Some(2), &mut log).reply.unwrap();
            assert_eq!(reply.refusal_code(), Some(&ErrorCode::StorageError));
            assert!(
                service.turns.stop_held("thread"),
                "already stopping = {already_stopping}"
            );
            let asked = service.recorded().working_subagent(&id).unwrap().thread_stop().unwrap();
            if let Some(earlier) = before {
                assert_eq!(asked, earlier);
            }
        }
    }

    #[test]
    fn native_controls_a_turn_stop_reaches_a_helper_whose_launch_is_being_retried() {
        for reject in [
            None,
            Some("INSERT ON meta WHEN NEW.key GLOB 'stopping_subagent:*'"),
            Some("UPDATE OF owner_turn ON subagents"),
        ] {
            let retry = reject.is_some();
            let dir = TempDir::new();
            let (mut service, db, mut log, id) = pending_reader_stop(&dir, reject);
            let reply = service.handle_stop("thread", Some(2), &mut log).reply.unwrap();
            assert_eq!(
                reply.refusal_code(),
                retry.then_some(&ErrorCode::StorageError),
                "{reject:?}"
            );
            let deadline = |s: &Service| s.recorded().working_subagent(&id).unwrap().thread_stop();
            let asked = deadline(&service).unwrap();
            if retry {
                assert!(service.recorded().work_stop_pending("thread"));
                service.retry_stops(&mut log);
                assert_eq!(deadline(&service), Some(asked));
                db.execute_batch("DROP TRIGGER full").unwrap();
                service.retry_stops(&mut log);
            }
            assert!(!service.recorded().stop_pending(None));
            assert!(!service.recorded().launch_pending("thread", &id));
            assert_eq!(service.recorded().subagent_turn("thread", "reader").unwrap(), Some(2));
            service.turns.take_working_turn("thread");
            assert_eq!(deadline(&service), Some(asked));
            assert_eq!(service.threads_overdue_to_stop_a_subagent(), ["thread"]);
        }
    }

    #[test]
    fn native_controls_a_late_helper_cannot_commit_a_stopped_owner_without_the_stop() {
        for pending in [true, false] {
            let dir = TempDir::new();
            let (mut service, db) = stopped_launcher(&dir);
            let mut log = Log::open(dir.0.join("test.log")).unwrap();
            let run = crate::harness::SubagentLaunch::next_id();
            let start = |s: &mut Service, log: &mut Log| {
                s.handle_subagent_updated(
                    "thread",
                    "reader",
                    crate::service::subagents::SubagentUpdate {
                        title: Some("Reader"),
                        state: Some(SubagentState::Working),
                        error: None,
                        launch: Some(crate::harness::SubagentLaunch {
                            turn: Some(if pending { 2 } else { 1 }),
                            pending: pending.then_some(run),
                            ..Default::default()
                        }),
                    },
                    log,
                );
            };
            let assign = |s: &mut Service, log: &mut Log| {
                if pending {
                    s.identify_launch("thread", run, None, Some(1), Default::default(), log);
                } else {
                    start(s, log);
                }
            };
            if pending {
                start(&mut service, &mut log);
            }
            db.execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_subagent:*'
                 BEGIN SELECT RAISE(ABORT,'full'); END;",
            )
            .unwrap();
            assign(&mut service, &mut log);
            let owner = || {
                db.query_row(
                    "SELECT max(owner_turn) FROM subagents WHERE harness_session_id='reader'",
                    [],
                    |row| row.get::<_, Option<i64>>(0),
                )
                .unwrap()
            };
            assert_eq!(owner(), None, "pending={pending}");
            assert_eq!(
                service.recorded().subagent_turn("thread", "reader").unwrap(),
                pending.then_some(2)
            );
            db.execute_batch("DROP TRIGGER full").unwrap();
            assign(&mut service, &mut log);
            assert_eq!(owner(), Some(1));
            drop(service);
            let store = Store::open(&dir.0.join("lever.sqlite"), unix_now()).unwrap();
            assert_eq!(
                store.subagent_summary("thread", "reader").unwrap().unwrap().state,
                SubagentState::Stopped
            );
        }
    }

    #[test]
    fn goal_shutdown_a_pending_run_and_its_server_follow_only_the_confirmed_owner_or_whole_thread() {
        for (owner, whole_thread, finished) in [
            (1, false, false),
            (1, false, true),
            (1, true, false),
            (2, false, false),
            (2, true, false),
        ] {
            let dir = TempDir::new();
            let (mut service, db) = stopped_launcher(&dir);
            let mut log = Log::open(dir.0.join("test.log")).unwrap();
            db.execute_batch(
                "INSERT INTO projects (id,name) VALUES ('p','Checks');
                 INSERT INTO project_conversations(project,thread) VALUES ('p','thread');
                 INSERT INTO project_goals(id,project,thread,turn) VALUES ('g','p','thread',1);
                 INSERT INTO goal_keys VALUES (X'01'),(X'02');
                 INSERT INTO goal_revisions(goal,revision,text,state,actor,action,changed,key_hash,digest)
                    VALUES ('g',1,'Read','open','drawer','add',1,X'01',X'03'),('g',2,'Read','stopped','drawer','stop',2,X'02',X'04');
                 INSERT INTO goal_turns(thread,turn,goal,revision) VALUES ('thread',1,'g',1);"
            ).unwrap();
            let pending = crate::harness::SubagentLaunch::next_id();
            service.handle_subagent_updated(
                "thread",
                "reader",
                crate::service::subagents::SubagentUpdate {
                    title: Some("Reader"),
                    state: Some(SubagentState::Working),
                    error: None,
                    launch: Some(crate::harness::SubagentLaunch {
                        run: None,
                        turn: Some(1),
                        pending: Some(pending),
                        unfollowed: false,
                    }),
                },
                &mut log,
            );
            let id = service
                .recorded()
                .working_subagent_of_session("thread", "reader")
                .unwrap()
                .subagent_id
                .clone();
            assert!(!service.recorded().subagent_stop_asked(&id));
            let caller = |s: &Service| s.recorded().tool_caller("thread", true, Some("reader"), "Stopped.");
            assert!(caller(&service).unwrap_err().contains("turn"));
            assert!(service.track_command("thread", 1, Some(&id), "run", &ActState::Background));
            assert!(service.track_command("thread", 2, None, "other", &ActState::Background));
            if finished {
                service.handle_subagent_updated(
                    "thread",
                    "reader",
                    crate::service::subagents::SubagentUpdate {
                        title: None,
                        state: Some(SubagentState::Done),
                        error: None,
                        launch: Some(crate::harness::SubagentLaunch {
                            run: None,
                            turn: Some(1),
                            pending: Some(pending),
                            unfollowed: false,
                        }),
                    },
                    &mut log,
                );
            }
            let scope = (!whole_thread).then_some(1);
            service.stop_turn_work("thread", scope, whole_thread, whole_thread, &mut log);
            assert_eq!(
                service.turns.moved_commands["thread"]["run"].stop_asked.is_some(),
                whole_thread
            );
            assert_eq!(service.recorded().subagent_stop_asked(&id), whole_thread);
            let stopped_at = |s: &Service| {
                s.recorded()
                    .working_subagent(&id)
                    .and_then(WorkingSubagent::thread_stop)
            };
            let asked = stopped_at(&service);
            service.identify_launch("thread", pending, None, Some(owner), Default::default(), &mut log);
            if whole_thread {
                assert!(asked.is_some());
                assert_eq!(stopped_at(&service), asked);
            }
            if whole_thread || owner == 1 || finished {
                assert!(caller(&service).is_err());
            } else {
                assert_eq!(caller(&service).unwrap(), (owner, Some(id.clone())));
            }
            let commands = &service.turns.moved_commands["thread"];
            assert_eq!(commands["run"].turn, owner);
            assert_eq!(commands["run"].stop_asked.is_some(), whole_thread || owner == 1);
            assert_eq!(commands["other"].stop_asked.is_some(), whole_thread);
            assert_eq!(
                service.recorded().subagent_stop_asked(&id),
                !finished && (whole_thread || owner == 1)
            );
            assert_eq!(
                service.recorded().subagent_turn("thread", "reader").unwrap(),
                Some(owner)
            );
        }
    }

    #[test]
    fn goal_shutdown_a_pending_helper_remains_live_across_an_unrelated_turn_stop() {
        for (stopped, owner) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
            let dir = TempDir::new();
            let (mut service, db) = stopped_launcher(&dir);
            if stopped == 2 {
                db.execute("UPDATE turns SET state='done' WHERE turn_number=1", [])
                    .unwrap();
            }
            let mut log = Log::open(dir.0.join("test.log")).unwrap();
            service.stop_timeout = Duration::ZERO;
            let meta = service.recorded().meta("thread").unwrap().unwrap();
            let prompt = WorkingTurn::harness(
                2,
                meta,
                TurnDispatch::PromptInFlight {
                    session_id: "root".into(),
                },
            );
            service.turns.begin_working_turn("thread".into(), prompt);
            let pending = crate::harness::SubagentLaunch::next_id();
            service.handle_subagent_updated(
                "thread",
                "reader",
                crate::service::subagents::SubagentUpdate {
                    title: Some("Reader"),
                    state: Some(SubagentState::Working),
                    error: None,
                    launch: Some(crate::harness::SubagentLaunch {
                        run: None,
                        turn: Some(1),
                        pending: Some(pending),
                        unfollowed: false,
                    }),
                },
                &mut log,
            );
            if stopped == 2 {
                service.stop_turn("thread", Some(2), true, &mut log);
            }
            let (_, record) = service
                .ensure_subagent("thread", "reader", None, None, &mut Vec::new(), &mut log)
                .unwrap();
            assert!(!service.recorded().subagent_stop_asked(&record.id));
            assert!(!service.recorded().request_comes_too_late("thread", Some("reader")));
            assert!(service.track_command("thread", 1, Some(&record.id), "run", &ActState::Background));
            let parent = crate::harness::SubagentLaunch::next_id();
            service.identify_launch("thread", pending, Some(parent), Some(2), Default::default(), &mut log);
            assert_eq!(service.recorded().subagent_turn("thread", "reader").unwrap(), Some(2));
            assert!(service.recorded().launch_pending("thread", &record.id));
            assert!(
                service
                    .recorded()
                    .tool_caller("thread", true, Some("reader"), "Stopped.")
                    .unwrap_err()
                    .contains("turn")
            );
            assert!(!service.recorded().subagent_stop_asked(&record.id));
            assert!(!service.recorded().request_comes_too_late("thread", Some("reader")));
            let command = &service.turns.moved_commands["thread"]["run"];
            assert_eq!(command.turn, 2);
            assert!(command.stop_asked.is_none());
            service.identify_launch("thread", parent, None, Some(owner), Default::default(), &mut log);
            assert!(!service.recorded().launch_pending("thread", &record.id));
            assert_eq!(service.recorded().subagent_stop_asked(&record.id), owner == stopped);
            assert_eq!(
                service.recorded().request_comes_too_late("thread", Some("reader")),
                owner == stopped
            );
            assert_eq!(
                service.turns.moved_commands["thread"]["run"].stop_asked.is_some(),
                owner == stopped
            );
            service.turns.take_working_turn("thread");
            assert_eq!(
                service.threads_overdue_to_stop_a_subagent().is_empty(),
                owner != stopped
            );
        }
    }

    fn start_prompt(service: &mut Service, turn: u64) {
        let meta = service.recorded().meta("thread").unwrap().unwrap();
        let dispatch = TurnDispatch::PromptInFlight {
            session_id: "root".into(),
        };
        service
            .turns
            .begin_working_turn("thread".into(), WorkingTurn::harness(turn, meta, dispatch));
    }

    fn start_next_prompt(service: &mut Service, db: &rusqlite::Connection) {
        assert_eq!(service.turns.take_working_turn("thread").unwrap().stop_time(), None);
        db.execute_batch(
            "UPDATE turns SET state='done' WHERE turn_number=2;
             INSERT INTO turns (thread_id,turn_number,message,state,created_at) VALUES ('thread',3,'Continue','working',3);",
        ).unwrap();
        start_prompt(service, 3);
    }

    fn launch_reader(service: &mut Service, session: &str, owner: Option<u64>, log: &mut Log) {
        service.handle_subagent_updated(
            "thread",
            session,
            crate::service::subagents::SubagentUpdate {
                title: Some("Reader"),
                state: Some(SubagentState::Working),
                error: None,
                launch: owner.map(|turn| crate::harness::SubagentLaunch {
                    turn: Some(turn),
                    ..Default::default()
                }),
            },
            log,
        );
    }

    #[test]
    fn a_thread_stop_keeps_the_confirmed_owner_deadline_while_the_launch_waits_for_a_write() {
        let dir = TempDir::new();
        let (mut service, db, mut log, id) = pending_reader_stop(&dir, Some("UPDATE OF owner_turn ON subagents"));
        start_next_prompt(&mut service, &db);
        let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
        assert_eq!(reply.refusal_code(), Some(&ErrorCode::StorageError));
        let asked = service.recorded().working_subagent(&id).unwrap().thread_stop().unwrap();
        assert_eq!(service.turns.launch_stop_time("thread", 1), None);
        assert_eq!(service.turns.launch_stop_time("thread", 2), Some(asked));
        db.execute_batch("DROP TRIGGER full").unwrap();
        service.retry_stops(&mut log);
        assert!(service.track_command("thread", 2, Some(&id), "build", &ActState::Background));
        assert_eq!(
            service.turns.moved_command_stops(&service.turns.latest_stops()).next(),
            Some(asked)
        );
    }

    #[test]
    fn a_thread_stop_keeps_the_deadline_for_an_older_helpers_turn_and_its_late_work() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        db.execute("UPDATE turns SET state='done' WHERE turn_number=1", [])
            .unwrap();
        service.turns.session_ran("thread", 1);
        launch_reader(&mut service, "reader", Some(1), &mut log);
        start_prompt(&mut service, 2);
        let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
        assert!(reply.refusal_code().is_none());
        let asked = service.turns.working_turn("thread").unwrap().stop_time().unwrap();
        let reader = service
            .recorded()
            .working_subagent_of_session("thread", "reader")
            .unwrap();
        assert_eq!((reader.turn, reader.thread_stop()), (1, Some(asked)));
        let id = reader.subagent_id.clone();
        assert!(service.track_command("thread", 1, Some(&id), "build", &ActState::Background));
        launch_reader(&mut service, "late", Some(1), &mut log);
        let late = service
            .recorded()
            .working_subagent_of_session("thread", "late")
            .unwrap();
        assert_eq!((late.turn, late.thread_stop()), (1, Some(asked)));
        assert_eq!(
            service.turns.moved_command_stops(&service.turns.latest_stops()).next(),
            Some(asked)
        );
    }

    #[test]
    fn a_timed_out_command_cannot_cut_short_the_parents_first_stop() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        start_prompt(&mut service, 2);
        assert!(service.track_command("thread", 2, None, "build", &ActState::Background));
        let asked = Instant::now().checked_sub(service.stop_timeout).unwrap();
        assert_eq!(
            service.turns.ask_moved_commands_to_stop("thread", Some(2), asked),
            ["build"]
        );
        assert_eq!(
            service.commands_overdue_to_stop(),
            [("thread".into(), Some("build".into()))]
        );
        let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
        assert!(reply.refusal_code().is_none());
        assert!(service.commands_overdue_to_stop().is_empty());
        assert!(service.own_next_wait().is_some_and(|wait| !wait.is_zero()));
        service.end_turn_as_stopped("thread", 2, &mut log);
        assert_eq!(service.commands_overdue_to_stop(), [("thread".into(), None)]);
    }

    #[test]
    fn an_expired_command_waits_for_other_work_first_asked_to_stop_with_the_thread() {
        for helper in [false, true] {
            let dir = TempDir::new();
            let (mut service, db) = stopped_launcher(&dir);
            let mut log = Log::open(dir.0.join("test.log")).unwrap();
            db.execute("UPDATE turns SET state='done'", []).unwrap();
            assert!(service.track_command("thread", 1, None, "old", &ActState::Background));
            service.turns.session_ran("thread", 2);
            if helper {
                launch_reader(&mut service, "reader", Some(2), &mut log);
            } else {
                assert!(service.track_command("thread", 2, None, "new", &ActState::Background));
            }
            let first = Instant::now().checked_sub(service.stop_timeout).unwrap();
            assert_eq!(
                service.turns.ask_moved_commands_to_stop("thread", Some(1), first),
                ["old"]
            );
            assert_eq!(
                service.commands_overdue_to_stop(),
                [("thread".into(), Some("old".into()))]
            );
            for _ in 0..2 {
                let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
                assert!(reply.refusal_code().is_none());
                assert!(service.commands_overdue_to_stop().is_empty());
                assert!(service.own_next_wait().is_some_and(|wait| !wait.is_zero()));
            }
            if helper {
                let id = service
                    .recorded()
                    .working_subagent_of_session("thread", "reader")
                    .unwrap()
                    .subagent_id
                    .clone();
                service.turns.take_working_subagent(&id);
            } else {
                assert!(service.track_command("thread", 2, None, "new", &ActState::Stopped));
            }
            assert_eq!(service.commands_overdue_to_stop(), [("thread".into(), None)]);
        }
    }

    #[test]
    fn a_held_reports_work_cannot_renew_an_older_helpers_or_commands_stop() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        db.execute("UPDATE turns SET state='done' WHERE turn_number=1", [])
            .unwrap();
        launch_reader(&mut service, "older", Some(1), &mut log);
        assert!(service.track_command("thread", 1, None, "build", &ActState::Background));
        let first = Instant::now().checked_sub(service.stop_timeout).unwrap();
        assert_eq!(
            service.turns.ask_subagents_to_stop("thread", None, first).sessions,
            ["older"]
        );
        assert_eq!(
            service.turns.ask_moved_commands_to_stop("thread", None, first),
            ["build"]
        );
        service.turns.hold_stop("thread".into(), first, true);
        let report = Instant::now();
        service.turns.session_launches("thread").stop_held_report(2, report);
        launch_reader(&mut service, "fresh", Some(2), &mut log);
        assert!(service.track_command("thread", 2, None, "test", &ActState::Background));
        let reader = service
            .recorded()
            .working_subagent_of_session("thread", "fresh")
            .unwrap();
        assert_eq!(reader.thread_stop(), Some(report));
        let latest = service.turns.latest_stops();
        assert_eq!(latest["thread"], first);
        assert!(
            service
                .helper_stop_wait(reader, &latest)
                .is_some_and(|wait| !wait.is_zero())
        );
        assert_eq!(service.threads_overdue_to_stop_a_subagent(), ["thread"]);
        assert_eq!(service.commands_overdue_to_stop(), [("thread".into(), None)]);
        assert_eq!(service.turns.moved_command_stops(&latest).next(), Some(report));
    }

    #[test]
    fn an_expired_helper_waits_for_the_new_turns_first_stop_in_either_arrival_order() {
        for before in [false, true] {
            let dir = TempDir::new();
            let (mut service, _db) = stopped_launcher(&dir);
            let mut log = Log::open(dir.0.join("test.log")).unwrap();
            let first = Instant::now().checked_sub(service.stop_timeout).unwrap();
            service.turns.ask_subagents_to_stop("thread", Some(1), first);
            start_prompt(&mut service, 2);
            if before {
                launch_reader(&mut service, "late", Some(1), &mut log);
            }
            let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
            assert!(reply.refusal_code().is_none());
            if !before {
                launch_reader(&mut service, "late", Some(1), &mut log);
            }
            let late = service
                .recorded()
                .working_subagent_of_session("thread", "late")
                .unwrap();
            assert_eq!(late.thread_stop(), Some(first));
            assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
            assert!(service.own_next_wait().is_some_and(|wait| !wait.is_zero()));
            service.end_turn_as_stopped("thread", 2, &mut log);
            assert_eq!(service.threads_overdue_to_stop_a_subagent(), ["thread"]);
        }
    }

    #[test]
    fn a_helper_first_reported_after_its_parent_stopped_spares_an_older_helpers_work() {
        for earlier in [false, true] {
            let dir = TempDir::new();
            let (mut service, db) = stopped_launcher(&dir);
            let mut log = Log::open(dir.0.join("test.log")).unwrap();
            db.execute("UPDATE turns SET state='done' WHERE turn_number=1", [])
                .unwrap();
            service.turns.session_ran("thread", 1);
            launch_reader(&mut service, "old", Some(1), &mut log);
            start_prompt(&mut service, 2);
            if earlier {
                launch_reader(&mut service, "first", Some(2), &mut log);
            }
            let reply = service.handle_stop("thread", Some(2), &mut log).reply.unwrap();
            assert!(reply.refusal_code().is_none());
            let asked = service.turns.working_turn("thread").unwrap().stop_time().unwrap();
            service.end_turn_as_stopped("thread", 2, &mut log);
            if earlier {
                service.handle_subagent_updated(
                    "thread",
                    "first",
                    crate::service::subagents::SubagentUpdate {
                        title: None,
                        state: Some(SubagentState::Stopped),
                        error: None,
                        launch: None,
                    },
                    &mut log,
                );
            }
            service.stop_timeout = Duration::ZERO;
            launch_reader(&mut service, "late", Some(2), &mut log);
            let late = service
                .recorded()
                .working_subagent_of_session("thread", "late")
                .unwrap();
            assert_eq!(late.thread_stop(), Some(asked));
            assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
            let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
            assert!(reply.refusal_code().is_none());
            assert_eq!(service.threads_overdue_to_stop_a_subagent(), ["thread"]);
        }
    }

    #[test]
    fn a_stop_cannot_target_a_future_turn_when_the_store_is_unavailable() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        start_prompt(&mut service, 2);
        db.execute_batch("ALTER TABLE turns RENAME TO offline_turns").unwrap();
        let reply = service.handle_stop("thread", Some(3), &mut log).reply.unwrap();
        assert_eq!(reply.refusal_code(), Some(&ErrorCode::StorageError));
        assert_eq!(
            reply.refusal_message(),
            Some("Lever could not check that turn. Try Stop again.")
        );
        assert_eq!(service.turns.launch_stop_time("thread", 3), None);
        db.execute_batch("ALTER TABLE offline_turns RENAME TO turns").unwrap();
        service.retry_stops(&mut log);
        start_next_prompt(&mut service, &db);
        launch_reader(&mut service, "fresh", Some(3), &mut log);
        let late = service
            .recorded()
            .working_subagent_of_session("thread", "fresh")
            .unwrap();
        assert_eq!(late.thread_stop(), None);
    }

    #[test]
    fn a_stop_can_reach_a_known_older_turn_while_the_store_is_unavailable() {
        for helper in [false, true] {
            let dir = TempDir::new();
            let (mut service, db) = stopped_launcher(&dir);
            let mut log = Log::open(dir.0.join("test.log")).unwrap();
            db.execute("UPDATE turns SET state='done' WHERE turn_number=1", [])
                .unwrap();
            if helper {
                launch_reader(&mut service, "reader", Some(1), &mut log);
            } else {
                assert!(service.track_command("thread", 1, None, "build", &ActState::Background));
            }
            start_prompt(&mut service, 2);
            db.execute_batch("ALTER TABLE turns RENAME TO offline_turns").unwrap();
            let reply = service.handle_stop("thread", Some(1), &mut log).reply.unwrap();
            assert_eq!(reply.refusal_code(), Some(&ErrorCode::StorageError));
            let deadline = service.turns.launch_stop_time("thread", 1).unwrap();
            if helper {
                let reader = service
                    .recorded()
                    .working_subagent_of_session("thread", "reader")
                    .unwrap();
                assert_eq!(reader.thread_stop(), Some(deadline));
            } else {
                assert_eq!(
                    service.turns.moved_command_stops(&service.turns.latest_stops()).next(),
                    Some(deadline)
                );
            }
            db.execute_batch("ALTER TABLE offline_turns RENAME TO turns").unwrap();
            service.retry_stops(&mut log);
            assert_eq!(service.turns.working_turn("thread").unwrap().stop_time(), None);
        }
    }

    #[test]
    fn a_finished_helpers_late_command_keeps_its_first_deadline_after_the_turn_reopens() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        service.turns.session_ran("thread", 2);
        let first = Instant::now().checked_sub(service.stop_timeout).unwrap();
        launch_reader(&mut service, "old", Some(2), &mut log);
        service.turns.ask_subagents_to_stop("thread", Some(2), first);
        service.handle_subagent_updated(
            "thread",
            "old",
            crate::service::subagents::SubagentUpdate {
                title: None,
                state: Some(SubagentState::Stopped),
                error: None,
                launch: None,
            },
            &mut log,
        );
        service.turns.ask_subagents_to_stop("thread", Some(2), Instant::now());
        start_prompt(&mut service, 2);
        let id = service.turns.latest_helper_id("thread", "old").unwrap().to_owned();
        assert!(service.recorded().working_subagent(&id).is_none());
        assert!(service.track_command("thread", 2, Some(&id), "late", &ActState::Background));
        assert_eq!(
            service.turns.moved_commands["thread"]["late"]
                .stop_asked
                .and_then(CommandStop::asked),
            Some(first)
        );
        assert_eq!(
            service.commands_overdue_to_stop(),
            [("thread".into(), Some("late".into()))]
        );
        assert_eq!(service.turns.working_turn("thread").unwrap().stop_time(), None);
        let child = service.recorded().stop_over_launcher("thread", "old", "nested", 2);
        assert_eq!(child.and_then(HelperStop::thread_time), Some(first));
    }

    #[test]
    fn an_individually_stopped_helpers_late_commands_cannot_extend_the_current_turns_deadline() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        db.execute("UPDATE turns SET state='done' WHERE turn_number=1", [])
            .unwrap();
        launch_reader(&mut service, "reader", Some(1), &mut log);
        launch_reader(&mut service, "other", Some(1), &mut log);
        let id = service.turns.latest_helper_id("thread", "reader").unwrap().to_owned();
        let first = Instant::now().checked_sub(service.stop_timeout).unwrap();
        service.stop_helper_commands("thread", &id, HelperStop::Individual(first));
        service.turns.working_subagents.get_mut(&id).unwrap().controls =
            Some(crowbar_protocol::lever::SubagentControls::stopping(7));
        start_prompt(&mut service, 2);
        let reply = service.handle_stop("thread", Some(2), &mut log).reply.unwrap();
        assert!(reply.refusal_code().is_none());
        let asked = service.turns.working_turn("thread").unwrap().stop_time().unwrap();
        for call in ["build", "test"] {
            assert!(service.track_command("thread", 1, Some(&id), call, &ActState::Background));
            assert_eq!(service.turns.latest_stops()["thread"], asked);
            assert_eq!(
                service.commands_overdue_to_stop(),
                [("thread".into(), Some(call.into()))]
            );
        }
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
    }

    #[test]
    fn a_later_thread_stop_keeps_the_first_deadline_for_each_earlier_command() {
        let mut turns = TurnTracker::default();
        let second = Instant::now();
        let first = second.checked_sub(Duration::from_secs(1)).unwrap();
        for (turn, asked) in [(2, first), (4, second)] {
            turns.session_ran("thread", turn);
            turns.session_launches("thread").stop(None, asked);
            turns.hold_stop("thread".into(), asked, true);
            turns.personal_message_accepted("thread");
        }
        turns.session_ran("thread", 5);
        let session = turns.session_launches("thread");
        assert_eq!(session.command_stop_time(1), Some(first));
        session.stop(Some(1), second);
        assert_eq!(
            [1, 2, 3, 4, 5].map(|turn| session.command_stop_time(turn)),
            [Some(first), Some(first), Some(second), Some(second), None]
        );
    }

    #[test]
    fn a_group_stop_reaches_an_older_command_that_moves_to_the_background_late() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        db.execute("UPDATE turns SET state='done'", []).unwrap();
        service.turns.session_ran("thread", 2);
        service.hold_assignment_continuation("thread", 2);
        service.stop_turn("thread", None, true, &mut log);
        assert!(service.track_command("thread", 1, None, "late", &ActState::Background));
        assert_eq!(
            service.turns.overdue_commands(Duration::ZERO),
            [("thread".into(), None)]
        );
    }

    #[test]
    fn an_assignment_hold_does_not_backdate_the_first_stop_of_an_older_helper_or_command() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        db.execute("UPDATE turns SET state='done' WHERE turn_number=1", [])
            .unwrap();
        launch_reader(&mut service, "older", Some(1), &mut log);
        assert!(service.track_command("thread", 1, None, "build", &ActState::Background));
        let first = Instant::now().checked_sub(service.stop_timeout).unwrap();
        service.turns.hold_stop("thread".into(), first, true);
        service.hold_assignment_continuation("thread", 2);
        let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
        assert!(reply.refusal_code().is_none());
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
        assert!(service.commands_overdue_to_stop().is_empty());
    }

    #[test]
    fn a_stop_can_reach_an_earlier_launch_before_the_helper_is_reported_when_the_store_is_unavailable() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        db.execute("UPDATE turns SET state='done' WHERE turn_number=1", [])
            .unwrap();
        service.turns.session_ran("thread", 1);
        service.turns.launch_event(
            "thread",
            LaunchEvent::Sent {
                call: 7,
                sender: crate::harness::LaunchSender::Session,
            },
        );
        start_prompt(&mut service, 2);
        db.execute_batch("ALTER TABLE turns RENAME TO offline_turns").unwrap();
        let reply = service.handle_stop("thread", Some(1), &mut log).reply.unwrap();
        assert_eq!(reply.refusal_code(), Some(&ErrorCode::StorageError));
        let first = service.turns.launch_stop_time("thread", 1).unwrap();
        db.execute_batch("ALTER TABLE offline_turns RENAME TO turns").unwrap();
        service.retry_stops(&mut log);
        service
            .turns
            .launch_event("thread", LaunchEvent::Started { run: 8, calls: vec![7] });
        assert_eq!(service.turns.run_owner("thread", 8).unwrap().turn(), Some(1));
        launch_reader(&mut service, "reader", Some(1), &mut log);
        assert_eq!(
            service
                .recorded()
                .working_subagent_of_session("thread", "reader")
                .unwrap()
                .thread_stop(),
            Some(first)
        );
        assert_eq!(service.turns.working_turn("thread").unwrap().stop_time(), None);
    }

    #[test]
    fn a_message_from_another_thread_leaves_the_hold_on_earlier_work_and_reports() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        let first = Instant::now().checked_sub(service.stop_timeout).unwrap();
        service.turns.hold_stop("thread".into(), first, true);
        start_prompt(&mut service, 2);
        assert!(service.turns.stop_held("thread"));
        for (owner, name, expected) in [(1, "earlier", Some(first)), (2, "fresh", None)] {
            launch_reader(&mut service, name, Some(owner), &mut log);
            let helper = service.recorded().working_subagent_of_session("thread", name).unwrap();
            assert_eq!(helper.thread_stop(), expected);
            let id = helper.subagent_id.clone();
            assert!(service.track_command("thread", owner, Some(&id), name, &ActState::Background));
            let command = &service.turns.moved_commands["thread"][name];
            assert_eq!(command.stop_asked.and_then(CommandStop::asked), expected);
            let nested = service.recorded().stop_over_launcher("thread", name, "nested", owner);
            assert_eq!(nested.and_then(HelperStop::thread_time), expected);
        }
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
        assert_eq!(
            service.commands_overdue_to_stop(),
            [("thread".into(), Some("earlier".into()))]
        );
        service.turns.personal_message_accepted("thread");
        assert!(!service.turns.stop_held("thread"));
    }

    #[test]
    fn a_reopened_turns_helpers_inherit_only_its_current_deadline() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        service.turns.session_ran("thread", 2);
        let first = Instant::now().checked_sub(service.stop_timeout).unwrap();
        launch_reader(&mut service, "old", Some(2), &mut log);
        service.turns.ask_subagents_to_stop("thread", Some(2), first);
        start_prompt(&mut service, 2);
        let id = service
            .recorded()
            .working_subagent_of_session("thread", "old")
            .unwrap()
            .subagent_id
            .clone();
        assert!(service.track_command("thread", 2, Some(&id), "old", &ActState::Background));
        assert_eq!(
            service.turns.moved_commands["thread"]["old"]
                .stop_asked
                .and_then(CommandStop::asked),
            Some(first)
        );
        launch_reader(&mut service, "fresh", Some(2), &mut log);
        let reader = service
            .recorded()
            .working_subagent_of_session("thread", "fresh")
            .unwrap();
        assert_eq!(reader.thread_stop(), None);
        let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
        assert!(reply.refusal_code().is_none());
        let asked = service.turns.working_turn("thread").unwrap().stop_time().unwrap();
        launch_reader(&mut service, "late", Some(2), &mut log);
        let late = service
            .recorded()
            .working_subagent_of_session("thread", "late")
            .unwrap();
        assert_eq!(late.thread_stop(), Some(asked));
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
    }

    #[test]
    fn a_thread_stop_keeps_the_deadline_of_a_turn_with_only_a_moved_command() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        db.execute("UPDATE turns SET state='done' WHERE turn_number=1", [])
            .unwrap();
        service.turns.session_ran("thread", 1);
        assert!(service.track_command("thread", 1, None, "build", &ActState::Background));
        start_prompt(&mut service, 2);
        let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
        assert!(reply.refusal_code().is_none());
        let asked = service.turns.working_turn("thread").unwrap().stop_time().unwrap();
        assert_eq!(
            service.turns.moved_command_stops(&service.turns.latest_stops()).next(),
            Some(asked)
        );
        service.end_turn_as_stopped("thread", 2, &mut log);
        assert!(service.track_command("thread", 1, None, "build", &ActState::Stopped));
        assert!(service.track_command("thread", 1, None, "late", &ActState::Background));
        assert_eq!(
            service.turns.moved_commands["thread"]["late"]
                .stop_asked
                .and_then(CommandStop::asked),
            Some(asked)
        );
        launch_reader(&mut service, "late", Some(1), &mut log);
        let late = service
            .recorded()
            .working_subagent_of_session("thread", "late")
            .unwrap();
        assert_eq!(late.thread_stop(), Some(asked));
    }

    #[test]
    fn a_stop_for_a_future_turn_cannot_shorten_its_deadline_when_it_starts() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        start_prompt(&mut service, 2);
        let reply = service.handle_stop("thread", Some(3), &mut log).reply.unwrap();
        assert!(reply.refusal_code().is_none());
        assert_eq!(service.turns.launch_stop_time("thread", 3), None);
        start_next_prompt(&mut service, &db);
        let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
        assert!(reply.refusal_code().is_none());
        let asked = service.turns.working_turn("thread").unwrap().stop_time().unwrap();
        assert!(service.track_command("thread", 3, None, "build", &ActState::Background));
        assert_eq!(
            service.turns.moved_command_stops(&service.turns.latest_stops()).next(),
            Some(asked)
        );
    }

    #[test]
    fn a_held_stop_dates_work_reported_only_after_the_session_detaches() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        start_prompt(&mut service, 2);
        let reply = service.handle_stop("thread", None, &mut log).reply.unwrap();
        assert!(reply.refusal_code().is_none());
        let asked = service.turns.working_turn("thread").unwrap().stop_time().unwrap();
        service.end_turn_as_stopped("thread", 2, &mut log);
        service.retire_session_for_move("thread", Some(2), true);
        assert_eq!(service.turns.session_turn("thread"), None);
        assert_eq!(service.turns.launch_stop_time("thread", 1), None);
        launch_reader(&mut service, "late", Some(1), &mut log);
        let late = service
            .recorded()
            .working_subagent_of_session("thread", "late")
            .unwrap();
        assert_eq!(late.thread_stop(), Some(asked));
        assert!(service.track_command("thread", 1, None, "late", &ActState::Background));
        assert_eq!(
            service.turns.moved_command_stops(&service.turns.latest_stops()).next(),
            Some(asked)
        );
    }

    #[test]
    fn late_helpers_and_commands_keep_the_turns_stop_deadline_even_after_the_parent_ends() {
        for scope in [Some(2), None] {
            for (finished, detached) in [(false, false), (true, false), (true, true)] {
                let dir = TempDir::new();
                let (mut service, _db) = stopped_launcher(&dir);
                let mut log = Log::open(dir.0.join("test.log")).unwrap();
                start_prompt(&mut service, 2);
                let reply = service.handle_stop("thread", scope, &mut log).reply.unwrap();
                assert!(reply.refusal_code().is_none());
                let asked = service.turns.working_turn("thread").unwrap().stop_time().unwrap();
                if finished {
                    service.end_turn_as_stopped("thread", 2, &mut log);
                }
                if detached {
                    service.retire_session_for_move("thread", Some(2), true);
                    assert_eq!(service.turns.session_turn("thread"), None);
                }
                launch_reader(&mut service, "reader", scope, &mut log);
                let reader = service
                    .recorded()
                    .working_subagent_of_session("thread", "reader")
                    .unwrap();
                assert_eq!(reader.turn, 2);
                assert_eq!(
                    reader.thread_stop(),
                    Some(asked),
                    "finished = {finished}, detached = {detached}"
                );
                assert!(service.track_command("thread", 2, None, "build", &ActState::Background));
                assert_eq!(
                    service.turns.moved_command_stops(&service.turns.latest_stops()).next(),
                    Some(asked)
                );
            }
        }
    }

    fn report_over_prompt(service: &mut Service) {
        let meta = service.recorded().meta("thread").unwrap().unwrap();
        let prompt = WorkingTurn::harness(
            2,
            meta.clone(),
            TurnDispatch::PromptInFlight {
                session_id: "root".into(),
            },
        );
        let report = WorkingTurn::harness(
            3,
            meta,
            TurnDispatch::HarnessStarted {
                session_id: "root".into(),
                report_from: Some(1),
                waiting: Some(Box::new(prompt)),
                last_heard: Instant::now(),
                open_acts: HashSet::new(),
            },
        );
        service.turns.begin_working_turn("thread".into(), report);
    }

    #[test]
    fn group_pause_a_report_stop_holds_the_thread_only_if_it_covers_the_prompt() {
        for (current, stopped) in [(false, false), (true, false), (false, true)] {
            let dir = TempDir::new();
            let (mut service, _db) = stopped_launcher(&dir);
            let mut log = Log::open(dir.0.join("test.log")).unwrap();
            report_over_prompt(&mut service);
            if stopped {
                service.stop_turn("thread", Some(2), false, &mut log);
            }
            assert!(service.track_command("thread", 3, None, "check", &ActState::Background));
            service.stop_turn("thread", Some(3), current, &mut log);
            assert!(service.recorded().stop_caught("thread", 3));
            assert_eq!(service.turns.stop_held("thread"), current || stopped);
            service.turns.take_working_turn("thread");
            assert_eq!(service.recorded().stop_caught("thread", 2), current || stopped);
        }
    }

    #[test]
    fn a_repeated_stop_keeps_the_first_deadline_even_when_the_scope_widens() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        report_over_prompt(&mut service);
        let asked = |service: &Service| {
            let report = service.turns.working_turn("thread").unwrap();
            (report.stop_time(), report.waiting_prompt().unwrap().stop_time())
        };
        service.stop_turn("thread", Some(2), false, &mut log);
        let (report, prompt) = asked(&service);
        assert!(report.is_none() && prompt.is_some());
        service.stop_turn("thread", Some(3), false, &mut log);
        let (report, _) = asked(&service);
        assert!(report.is_some());
        service.stop_turn("thread", None, true, &mut log);
        service.stop_turn("thread", None, true, &mut log);
        assert_eq!(asked(&service), (report, prompt));
    }

    #[test]
    fn a_quiet_report_reaching_its_deadline_during_wake_spares_an_older_helper() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        service.turns.hold_working_subagent("old".into(), worker("old", 1));
        report_over_prompt(&mut service);
        service.stop_turn("thread", Some(3), true, &mut log);
        assert!(service.harness_turns_stopped_and_quiet().is_empty());
        service.stop_timeout = Duration::ZERO;
        for (thread, turn) in service.turns_overdue_to_stop() {
            service.finish_overdue_turn(&thread, turn, &mut log);
        }
        assert_eq!(service.turns.working_turn_number("thread"), Some(2));
        assert!(service.recorded().working_subagent("old").is_some());
    }

    #[test]
    fn goal_shutdown_stopping_a_report_keeps_the_waiting_prompts_deadline() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        service.stop_timeout = Duration::ZERO;
        service.turns.hold_working_subagent("old".into(), worker("old", 1));
        report_over_prompt(&mut service);
        service.stop_turn("thread", Some(3), true, &mut log);
        assert_eq!(service.turns_overdue_to_stop(), [("thread".into(), 3)]);
        service.turns.take_working_turn("thread");
        assert!(!service.recorded().subagent_stop_asked("old"));
        assert_eq!(service.turns_overdue_to_stop(), [("thread".into(), 2)]);
    }

    #[test]
    fn goal_shutdown_a_helper_of_the_current_turn_keeps_its_deadline_beside_an_older_helper() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        let mut log = Log::open(dir.0.join("test.log")).unwrap();
        service.stop_timeout = Duration::ZERO;
        service.turns.hold_working_subagent("old".into(), worker("old", 1));
        service.turns.hold_working_subagent("new".into(), worker("new", 2));
        service.stop_turn("thread", Some(2), true, &mut log);
        assert!(!service.recorded().subagent_stop_asked("old"));
        assert_eq!(service.threads_overdue_to_stop_a_subagent(), ["thread"]);
        let meta = service.recorded().meta("thread").unwrap().unwrap();
        let mut next = WorkingTurn::harness(3, meta, TurnDispatch::WaitingForSession);
        next.from_person = true;
        service.turns.begin_working_turn("thread".into(), next);
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
    }

    #[test]
    fn goal_shutdown_a_stopped_helpers_server_is_identified_after_the_next_message() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        assert!(service.turns.insert_harness_child("thread", "sub"));
        service.turns.hold_working_subagent("sub".into(), worker("sub", 1));
        service.turns.ask_subagents_to_stop("thread", None, Instant::now());
        service.turns.take_working_subagent("sub");
        let meta = service.recorded().meta("thread").unwrap().unwrap();
        let mut next = WorkingTurn::harness(2, meta, TurnDispatch::WaitingForSession);
        next.from_person = true;
        service.turns.begin_working_turn("thread".into(), next);
        assert!(service.track_command("thread", 1, Some("sub"), "late", &ActState::Background));
        service.turns.hold_working_subagent("sub".into(), worker("sub", 1));
        assert!(service.track_command("thread", 1, Some("sub"), "accepted", &ActState::Background));
        assert_eq!(
            service.turns.overdue_commands(Duration::ZERO),
            [("thread".into(), Some("late".into()))]
        );
    }

    #[test]
    fn goal_shutdown_a_late_helpers_stop_deadline_spares_the_new_message() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        service.stop_timeout = Duration::ZERO;
        service.turns.hold_working_subagent(
            "sub".into(),
            WorkingSubagent {
                parent: None,
                controls: None,
                cancelled_run: None,
                thread_id: "thread".into(),
                turn: 1,
                subagent_id: "sub".into(),
                harness_session_id: "launcher".into(),
                title: "Launcher".into(),
                started: 1,
                stop_asked: None,
                stop_saved: None,
            },
        );
        service.turns.hold_stop("thread".into(), Instant::now(), true);
        service.turns.ask_subagents_to_stop("thread", None, Instant::now());
        assert_eq!(service.threads_overdue_to_stop_a_subagent(), ["thread"]);
        let meta = service.recorded().meta("thread").unwrap().unwrap();
        let mut next = WorkingTurn::harness(2, meta, TurnDispatch::WaitingForSession);
        next.from_person = true;
        service.turns.begin_working_turn("thread".into(), next);
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
        db.execute("UPDATE turns SET state='done' WHERE turn_number=1", [])
            .unwrap();
        assert!(service.threads_overdue_to_stop_a_subagent().is_empty());
        service.turns.hold_stop("thread".into(), Instant::now(), true);
        assert_eq!(service.threads_overdue_to_stop_a_subagent(), ["thread"]);
    }

    #[test]
    fn goal_shutdown_a_late_commands_stop_deadline_spares_the_new_message() {
        let dir = TempDir::new();
        let (mut service, _db) = stopped_launcher(&dir);
        service.turns.hold_stop("thread".into(), Instant::now(), true);
        assert!(service.track_command("thread", 1, None, "late", &ActState::Background));
        assert!(service.track_command("thread", 2, None, "accepted", &ActState::Background));
        let meta = service.recorded().meta("thread").unwrap().unwrap();
        let mut next = WorkingTurn::harness(2, meta, TurnDispatch::WaitingForSession);
        next.from_person = true;
        service.turns.begin_working_turn("thread".into(), next);
        assert_eq!(
            service.turns.overdue_commands(Duration::ZERO),
            [("thread".into(), Some("late".into()))]
        );
    }

    #[test]
    fn a_launchers_saved_turn_and_unsaved_ending_apply_even_with_a_newer_turn() {
        let dir = TempDir::new();
        let (mut service, db) = stopped_launcher(&dir);
        let stopped = |service: &Service| {
            service
                .recorded()
                .stop_over_launcher("thread", "launcher", "child", 2)
                .is_some()
        };
        assert!(stopped(&service));
        assert!(service.turns.insert_harness_child("thread", "launcher"));
        service
            .turns
            .note_subagent_end("thread", "launcher", "sub", 1, None, None);
        assert!(stopped(&service));
        db.execute("UPDATE turns SET state='working' WHERE turn_number=1", [])
            .unwrap();
        assert!(!stopped(&service));
        let meta = service.recorded().meta("thread").unwrap().unwrap();
        let dispatch = TurnDispatch::PromptInFlight {
            session_id: "root".into(),
        };
        let mut active = WorkingTurn::harness(1, meta, dispatch);
        active.request_stop(true, Instant::now());
        service.turns.begin_working_turn("thread".into(), active);
        assert!(stopped(&service));
        service.turns.take_working_turn("thread");
        service.journal.push_turn_ending("thread", 1, TurnState::Stopped, None);
        assert!(stopped(&service));
        service.journal.push_turn_ending("thread", 1, TurnState::Done, None);
        assert!(!stopped(&service));
        db.execute("UPDATE subagents SET state='stopped'", []).unwrap();
        assert!(stopped(&service));
        assert!(service.turns.insert_harness_child("thread", "child"));
        service.turns.note_subagent_end(
            "thread",
            "child",
            "child-id",
            1,
            Some(HelperStop::individual()),
            Some("launcher"),
        );
        service.turns.ask_subagents_to_stop("thread", Some(1), Instant::now());
        for (number, from_person) in [(2, false), (3, true)] {
            let meta = service.recorded().meta("thread").unwrap().unwrap();
            let dispatch = TurnDispatch::PromptInFlight {
                session_id: "root".into(),
            };
            let mut next = WorkingTurn::harness(number, meta, dispatch);
            next.from_person = from_person;
            service.turns.begin_working_turn("thread".into(), next);
            assert_eq!(stopped(&service), !from_person);
            assert!(
                service
                    .recorded()
                    .stop_over_launcher("thread", "launcher", "late", 1)
                    .is_some()
            );
            service.turns.take_working_turn("thread");
        }
        service.turns.ask_subagents_to_stop("thread", Some(1), Instant::now());
        assert!(stopped(&service));
    }
}
