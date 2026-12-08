// SPDX-License-Identifier: MIT
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::requests::{Request, ShareRequest};
use super::turn::{Act, Note, Queued, Steer, Subagent, Turn};
use super::{
    CommandInfo, DesktopContext, DirListing, EffortInfo, InstancesSnapshot, LastPick, NewThreadStart, Offer, SendShare,
    ShareAudit, ThreadSummary, WaitWire,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StatusInfo {
    pub(crate) lever_version: String,
    pub(crate) harness_started: bool,
    pub(crate) harnesses: Vec<String>,
    /// Enabled harness instance IDs, matching `harnesses` order when supplied.
    #[serde(default)]
    pub(crate) harness_ids: Vec<String>,
    pub(crate) free_hosted_models: bool,
    /// Whether the person has chosen a Model source (free hosted Models or a
    /// signed-in/configured provider).
    #[serde(default = "default_true")]
    pub(crate) models_chosen: bool,
    /// The mode new threads start in, when Lever says.
    pub(crate) default_mode: Option<String>,
    /// Configured starting harness, Model, effort, and mode for new threads.
    #[serde(default)]
    pub(crate) new_thread: NewThreadStart,
    /// Person's last picked harness, Model, and effort persisted by Lever.
    #[serde(default)]
    pub(crate) last_pick: LastPick,
    /// Error from Lever's harness settings file, if unreadable or invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) settings_error: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResumedThread {
    pub(crate) thread: String,
    pub(crate) title: String,
    pub(crate) cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) harness_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mode: Option<String>,
    pub(crate) working: bool,
    pub(crate) turns: Vec<Turn>,
}

/// Every reply or event Lever sends on its surface socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LeverMessage {
    Threads {
        threads: Vec<ThreadSummary>,
        finished: bool,
    },
    Lifecycle {
        thread: String,
        deleted: bool,
        warning: Option<String>,
    },
    Status(StatusInfo),
    List {
        threads: Vec<ThreadSummary>,
    },
    Resumed(ResumedThread),
    Sent {
        thread: String,
        turn: u64,
    },
    SteerTaken {
        thread: String,
        turn: u64,
    },
    Steered {
        thread: String,
        turn: u64,
        steer: Steer,
    },
    QueueTaken {
        thread: String,
        turn: u64,
    },
    Queued {
        thread: String,
        turn: u64,
        queued: Queued,
    },
    Ok,
    Error {
        code: String,
        message: String,
        request: Option<String>,
    },
    Message {
        thread: String,
        turn: u64,
        text: String,
        context: Option<DesktopContext>,
        from_harness: bool,
        from_wait: bool,
    },
    TurnContext {
        thread: String,
        turn: u64,
        context: DesktopContext,
    },
    TurnShares {
        thread: String,
        turn: u64,
        shares: Vec<ShareAudit>,
    },
    Text {
        thread: String,
        turn: u64,
        text: String,
    },
    Act {
        thread: String,
        turn: u64,
        act: Act,
    },
    Note {
        thread: String,
        turn: u64,
        note: Note,
    },
    Request {
        thread: String,
        turn: u64,
        request: Request,
    },
    ShareRequest {
        thread: String,
        turn: u64,
        request: ShareRequest,
    },
    Subagent {
        thread: String,
        turn: u64,
        subagent: Subagent,
    },
    SubagentText {
        thread: String,
        turn: u64,
        subagent: String,
        role: String,
        text: String,
    },
    SubagentAct {
        thread: String,
        turn: u64,
        subagent: String,
        act: Act,
    },
    ThreadUpdated {
        thread: String,
        title: Option<String>,
        cwd: Option<String>,
        mode: Option<String>,
        model: Option<String>,
        effort: Option<Option<String>>,
    },
    ProjectMade {
        thread: String,
        cwd: String,
        created: bool,
    },
    Dirs(DirListing),
    Done {
        thread: String,
        turn: u64,
    },
    Stopped {
        thread: String,
        turn: u64,
    },
    Failed {
        thread: String,
        turn: u64,
        message: String,
    },
    Interrupted {
        thread: String,
        turn: u64,
    },
    Models(Offer),
    FreeModels {
        enabled: bool,
        models_chosen: Option<bool>,
    },
    Efforts {
        instance: Option<String>,
        model: String,
        efforts: Vec<EffortInfo>,
    },
    Commands {
        thread: Option<String>,
        instance: Option<String>,
        commands: Vec<CommandInfo>,
        known: bool,
    },
    ModelSet {
        thread: String,
        model: String,
    },
    EffortSet {
        thread: String,
        effort: Option<String>,
    },
    ModeSet {
        thread: String,
        mode: String,
    },
    DefaultMode {
        mode: String,
    },
    Activity {
        working: Vec<String>,
        waiting: Vec<String>,
    },
    /// Every wait that outlasts its turn, as `waits` lists them.
    Waits(Vec<WaitWire>),
    /// A wait was set, came, was held or lifted, or ended.
    Wait {
        ended: bool,
        wait: WaitWire,
    },
    /// Harness instances snapshot from Lever.
    Instances(InstancesSnapshot),
    /// A thread as Markdown, which the person asked to copy.
    Transcript {
        thread: String,
        markdown: String,
    },
    /// Something the person asked of a thread from its row was refused, or
    /// a title they asked a Model for was not written, and why.
    RowRefused {
        thread: String,
        message: String,
    },
    /// Lever refused to archive or delete a thread, and why. The thread
    /// may be a row's and not the one in front.
    EndRefused {
        thread: String,
        code: String,
        message: String,
    },
}

/// Events sent from the surface-socket client to the shell's UI loop
/// (carried inside `Event::Agent(Box<AgentEvent>)`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "AgentEvent is already boxed inside Event::Agent(Box<AgentEvent>)"
)]
pub(crate) enum AgentEvent {
    Threads {
        threads: Vec<ThreadSummary>,
        finished: bool,
    },
    Lifecycle {
        thread: String,
        deleted: bool,
        warning: Option<String>,
    },
    Connected {
        status: StatusInfo,
        resumed: Option<ResumedThread>,
        preserved_thread: Option<String>,
        resume_error: Option<String>,
    },
    Disconnected,
    Status(StatusInfo),
    Resumed(ResumedThread),
    Recovered(ResumedThread),
    Sent {
        thread: String,
        turn: u64,
    },
    SteerTaken {
        thread: String,
        turn: u64,
    },
    Steered {
        thread: String,
        turn: u64,
        steer: Steer,
    },
    QueueTaken {
        thread: String,
        turn: u64,
    },
    Queued {
        thread: String,
        turn: u64,
        queued: Queued,
    },
    Message {
        thread: String,
        turn: u64,
        text: String,
        context: Option<DesktopContext>,
        from_harness: bool,
        from_wait: bool,
    },
    TurnContext {
        thread: String,
        turn: u64,
        context: DesktopContext,
    },
    TurnShares {
        thread: String,
        turn: u64,
        shares: Vec<ShareAudit>,
    },
    Text {
        thread: String,
        turn: u64,
        text: String,
    },
    Act {
        thread: String,
        turn: u64,
        act: Act,
    },
    Note {
        thread: String,
        turn: u64,
        note: Note,
    },
    Request {
        thread: String,
        turn: u64,
        request: Request,
    },
    ShareRequest {
        thread: String,
        turn: u64,
        request: ShareRequest,
    },
    Subagent {
        thread: String,
        turn: u64,
        subagent: Subagent,
    },
    SubagentText {
        thread: String,
        turn: u64,
        subagent: String,
        role: String,
        text: String,
    },
    SubagentAct {
        thread: String,
        turn: u64,
        subagent: String,
        act: Act,
    },
    ThreadUpdated {
        thread: String,
        title: Option<String>,
        cwd: Option<String>,
        mode: Option<String>,
        model: Option<String>,
        effort: Option<Option<String>>,
    },
    ProjectMade {
        thread: String,
        cwd: String,
        created: bool,
    },
    Dirs(DirListing),
    Done {
        thread: String,
        turn: u64,
    },
    Stopped {
        thread: String,
        turn: u64,
    },
    Failed {
        thread: String,
        turn: u64,
        message: String,
    },
    Interrupted {
        thread: String,
        turn: u64,
    },
    Offer(Offer),
    FreeModels {
        enabled: bool,
        models_chosen: Option<bool>,
    },
    Efforts {
        instance: Option<String>,
        model: String,
        efforts: Vec<EffortInfo>,
    },
    Commands {
        thread: Option<String>,
        instance: Option<String>,
        commands: Vec<CommandInfo>,
        known: bool,
    },
    ModelSet {
        thread: String,
        model: String,
    },
    EffortSet {
        thread: String,
        effort: Option<String>,
    },
    ModeSet {
        thread: String,
        mode: String,
    },
    DefaultMode(String),
    Activity {
        working: Vec<String>,
        waiting: Vec<String>,
    },
    /// Every wait that outlasts its turn (ADR 0052, ADR 0058).
    Waits(Vec<WaitWire>),
    /// One wait changed, or ended.
    WaitChanged {
        ended: bool,
        wait: WaitWire,
    },
    /// Harness instances or new-thread defaults changed in Lever.
    Instances(InstancesSnapshot),
    /// A thread as Markdown, which the person asked to copy.
    Transcript {
        thread: String,
        markdown: String,
    },
    /// Something the person asked of a thread from its row was refused, or
    /// a title they asked a Model for was not written, and why.
    RowRefused {
        thread: String,
        message: String,
    },
    /// Lever refused to archive or delete a thread, and why. The thread
    /// may be a row's and not the one in front.
    EndRefused {
        thread: String,
        code: String,
        message: String,
    },
    Error {
        code: String,
        message: String,
        request: Option<String>,
    },
}

impl LeverMessage {
    pub(crate) fn into_agent_event(self) -> Option<AgentEvent> {
        match self {
            LeverMessage::Threads { threads, finished } => Some(AgentEvent::Threads { threads, finished }),
            LeverMessage::List { threads } => Some(AgentEvent::Threads {
                threads,
                finished: false,
            }),
            LeverMessage::Lifecycle {
                thread,
                deleted,
                warning,
            } => Some(AgentEvent::Lifecycle {
                thread,
                deleted,
                warning,
            }),
            LeverMessage::Status(s) => Some(AgentEvent::Status(s)),
            LeverMessage::Resumed(r) => Some(AgentEvent::Resumed(r)),
            LeverMessage::Sent { thread, turn } => Some(AgentEvent::Sent { thread, turn }),
            LeverMessage::SteerTaken { thread, turn } => Some(AgentEvent::SteerTaken { thread, turn }),
            LeverMessage::Steered { thread, turn, steer } => Some(AgentEvent::Steered { thread, turn, steer }),
            LeverMessage::QueueTaken { thread, turn } => Some(AgentEvent::QueueTaken { thread, turn }),
            LeverMessage::Queued { thread, turn, queued } => Some(AgentEvent::Queued { thread, turn, queued }),
            LeverMessage::Message {
                thread,
                turn,
                text,
                context,
                from_harness,
                from_wait,
            } => Some(AgentEvent::Message {
                thread,
                turn,
                text,
                context,
                from_harness,
                from_wait,
            }),
            LeverMessage::TurnContext { thread, turn, context } => {
                Some(AgentEvent::TurnContext { thread, turn, context })
            }
            LeverMessage::TurnShares { thread, turn, shares } => Some(AgentEvent::TurnShares { thread, turn, shares }),
            LeverMessage::Text { thread, turn, text } => Some(AgentEvent::Text { thread, turn, text }),
            LeverMessage::Act { thread, turn, act } => Some(AgentEvent::Act { thread, turn, act }),
            LeverMessage::Note { thread, turn, note } => Some(AgentEvent::Note { thread, turn, note }),
            LeverMessage::Request { thread, turn, request } => Some(AgentEvent::Request { thread, turn, request }),
            LeverMessage::ShareRequest { thread, turn, request } => {
                Some(AgentEvent::ShareRequest { thread, turn, request })
            }
            LeverMessage::Subagent { thread, turn, subagent } => Some(AgentEvent::Subagent { thread, turn, subagent }),
            LeverMessage::SubagentText {
                thread,
                turn,
                subagent,
                role,
                text,
            } => Some(AgentEvent::SubagentText {
                thread,
                turn,
                subagent,
                role,
                text,
            }),
            LeverMessage::SubagentAct {
                thread,
                turn,
                subagent,
                act,
            } => Some(AgentEvent::SubagentAct {
                thread,
                turn,
                subagent,
                act,
            }),
            LeverMessage::ThreadUpdated {
                thread,
                title,
                cwd,
                mode,
                model,
                effort,
            } => Some(AgentEvent::ThreadUpdated {
                thread,
                title,
                cwd,
                mode,
                model,
                effort,
            }),
            LeverMessage::ProjectMade { thread, cwd, created } => {
                Some(AgentEvent::ProjectMade { thread, cwd, created })
            }
            LeverMessage::Dirs(listing) => Some(AgentEvent::Dirs(listing)),
            LeverMessage::Models(offer) => Some(AgentEvent::Offer(offer)),
            LeverMessage::FreeModels { enabled, models_chosen } => {
                Some(AgentEvent::FreeModels { enabled, models_chosen })
            }
            LeverMessage::Efforts {
                instance,
                model,
                efforts,
            } => Some(AgentEvent::Efforts {
                instance,
                model,
                efforts,
            }),
            LeverMessage::Commands {
                thread,
                instance,
                commands,
                known,
            } => Some(AgentEvent::Commands {
                thread,
                instance,
                commands,
                known,
            }),
            LeverMessage::ModelSet { thread, model } => Some(AgentEvent::ModelSet { thread, model }),
            LeverMessage::EffortSet { thread, effort } => Some(AgentEvent::EffortSet { thread, effort }),
            LeverMessage::ModeSet { thread, mode } => Some(AgentEvent::ModeSet { thread, mode }),
            LeverMessage::DefaultMode { mode } => Some(AgentEvent::DefaultMode(mode)),
            LeverMessage::Activity { working, waiting } => Some(AgentEvent::Activity { working, waiting }),
            LeverMessage::Waits(waits) => Some(AgentEvent::Waits(waits)),
            LeverMessage::Wait { ended, wait } => Some(AgentEvent::WaitChanged { ended, wait }),
            LeverMessage::Instances(snapshot) => Some(AgentEvent::Instances(snapshot)),
            LeverMessage::Done { thread, turn } => Some(AgentEvent::Done { thread, turn }),
            LeverMessage::Stopped { thread, turn } => Some(AgentEvent::Stopped { thread, turn }),
            LeverMessage::Failed { thread, turn, message } => Some(AgentEvent::Failed { thread, turn, message }),
            LeverMessage::Interrupted { thread, turn } => Some(AgentEvent::Interrupted { thread, turn }),
            // Ignore `no-wait`: a wait ending just before the click is already removed by its `wait` event.
            LeverMessage::Error { code, .. } if code == "no-wait" => None,
            LeverMessage::Error { code, message, request } => Some(AgentEvent::Error { code, message, request }),
            LeverMessage::Ok => None,
            LeverMessage::Transcript { thread, markdown } => Some(AgentEvent::Transcript { thread, markdown }),
            LeverMessage::RowRefused { thread, message } => Some(AgentEvent::RowRefused { thread, message }),
            LeverMessage::EndRefused { thread, code, message } => {
                Some(AgentEvent::EndRefused { thread, code, message })
            }
        }
    }
}

/// Commands sent from the shell's UI/controller to the surface-socket adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AgentCommand {
    Select {
        thread: Option<String>,
    },
    Lifecycle {
        thread: String,
        delete: bool,
    },
    /// The person names a thread.
    Rename {
        thread: String,
        title: String,
    },
    /// Have a Model write a thread's title again.
    RegenerateTitle {
        thread: String,
    },
    /// The person marks a thread unread, or has looked at it.
    MarkUnread {
        thread: String,
        unread: bool,
    },
    /// Ask for a thread as Markdown, to copy.
    Transcript {
        thread: String,
    },
    MakeProject {
        thread: String,
        name: Option<String>,
        place: Option<String>,
        path: Option<String>,
    },
    ListDirs {
        path: Option<String>,
    },
    Send {
        thread: Option<String>,
        instance: Option<String>,
        text: String,
        mode: Option<String>,
        model: Option<String>,
        effort: Option<String>,
        shares: Vec<SendShare>,
    },
    SetModel {
        thread: String,
        model: String,
    },
    SetEffort {
        thread: String,
        effort: Option<String>,
    },
    FetchEfforts {
        instance: Option<String>,
        model: String,
    },
    FetchCommands {
        thread: Option<String>,
        instance: Option<String>,
    },
    Stop {
        thread: String,
        turn: Option<u64>,
    },
    StopAll,
    Answer {
        thread: String,
        request: String,
        answer: String,
    },
    AnswerQuestion {
        thread: String,
        request: String,
        responses: BTreeMap<String, String>,
    },
    AnswerShare {
        thread: String,
        request: String,
        answer: String,
    },
    Unqueue {
        thread: String,
        queued: String,
    },
    SetMode {
        thread: String,
        mode: String,
    },
    SetDefaultMode {
        mode: String,
    },
    SetLastPick {
        instance: Option<String>,
        model: Option<String>,
        effort: Option<String>,
    },
    SetFreeModels {
        instance: Option<String>,
        enabled: bool,
    },
    FetchInstances,
    FetchModes {
        instance: Option<String>,
        refresh: bool,
    },
    RefreshStatus,
    /// End a wait that outlasts its turn.
    EndWait {
        wait: String,
    },
    /// Tell Lever which app sent a notification the shell was given, for a
    /// thread's wait on one. Never its text.
    Notified {
        app: String,
    },
}

/// Where a control the drawer drew is on its display, in the display's
/// logical pixels, so a check can click it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct ControlBounds {
    pub(crate) id: String,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
}

/// Snapshot exposed on the shell's own `crowbar-shell`-only control socket for
/// desktop checks to inspect drawer and mark state without touching logs.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct AgentViewSnapshot {
    pub(crate) drawer_up: bool,
    /// The display the drawer is on. None while the surface is a window.
    pub(crate) drawer_output: Option<String>,
    /// The surface is up as a window of its own, not as the drawer. Its
    /// controls are then placed from the window's corner, not the display's.
    pub(crate) popped_out: bool,
    pub(crate) mark_overlay: bool,
    pub(crate) mark_overlay_output: Option<String>,
    /// Bounds of the stop control on the Agent mark (bar or fullscreen overlay),
    /// in the display's logical pixels, when shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mark_stop: Option<ControlBounds>,
    /// Bounds of YOLO mode's state on the mark, which turns it off, when
    /// shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mark_yolo: Option<ControlBounds>,
    /// Last rendered width of the top bar (display width), used to compute
    /// display-relative coordinates for `MarkOverlay`'s right-anchored stop button.
    #[serde(skip)]
    pub(crate) bar_width: f32,
    /// The list open above the message box, if one is.
    pub(crate) list: Option<ListSnapshot>,
    /// What the message box holds.
    pub(crate) draft: String,
    /// The drawer's controls in view as it last drew.
    pub(crate) controls: Vec<ControlBounds>,
    pub(crate) state: super::super::state::AgentState,
}

/// The list open above the drawer's message box, as the control socket
/// says it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct ListSnapshot {
    /// `commands`, `models`, `efforts`, `modes`, or `defaultmodes`.
    pub(crate) kind: String,
    pub(crate) items: Vec<String>,
    pub(crate) highlighted: Option<String>,
    /// The provider whose Models a list of Models shows.
    pub(crate) provider: Option<String>,
    /// What the list says in place of rows.
    pub(crate) note: Option<String>,
}
