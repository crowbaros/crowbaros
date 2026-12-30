// SPDX-License-Identifier: MIT

use super::capabilities::{
    CancelCapabilityRequest, CapabilitySettings, CapabilityStatus, GenerateImageRequest, GeneratedImageResult,
    ProjectCapabilityPolicy, ProjectCapabilityQuery, ProjectCapabilityStatus, ProviderConfig, ThreadImageStatus,
};
use super::copies::{
    CancelProjectCopy, ChooseForkCopy, CreateProjectCopy, ProjectCopies, ProjectCopy, ProjectCopyStatus,
};
use super::decisions::{Decision, DecisionLink, RequestLink};
use super::delegate::{DelegateAccess, DelegateTarget, MAX_ACTIVE_DELEGATES, SendDelegate, TurnDelegate};
use super::desktop::{McpImageBlock, SendShare, ShareAudit, ShareRequestWire};
use super::directory::DirectoryIdentity;
use super::harness::{
    CommandInfo, CopyOffer, DelegateCapacity, DelegationSettings, DelegationWhen, EffortInfo, HarnessInstanceConfig,
    HarnessInstanceStatus, InstancesSnapshot, LastPick, NewThreadStart, Offer, ProjectDelegation, SecretValue,
    StatusInfo, Switches, TitleModel,
};
use super::serde_helpers::{
    default_answer_role, default_error_code, default_error_message, default_failed_message, default_true,
    deserialize_double_option, deserialize_lenient_vec, is_false,
};
use super::starts::{ProjectStart, SetProjectStart};
use super::thread::{
    ActWire, ChangeSummary, ChangedFile, CompactionWire, DelegateEvidence, DirListing, DocumentAttachmentWire,
    ForkOrigin, ForkThread, HistoryLink, HistoryPage, HistoryPassage, HistoryQuery, ImageAttachmentWire, MessageSender,
    NoteWire, PendingMoveWire, ProjectSummary, QueuedWire, RequestWire, ResumedWire, SendDocument, SendImage,
    SteerWire, SubagentEventWire, TaskHistory, TaskSummary, TextSliceWire, ThreadMoveWire, ThreadSummary, TurnText,
    TurnsWire, WaitWire, WorkingFolderIdentity,
};
use super::words::{ClosedWhy, ErrorCode, QueuedState, TaskReport, TurnOrigin};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const SURFACE_MAX_FRAME: usize = 24 * 1024 * 1024;
pub const MAX_ASSIGNMENT_BYTES: usize = 64 * 1024;
pub const MAX_CONDITION_BYTES: usize = 4096;

fn condition<'de, D: Deserializer<'de>, T: Deserialize<'de>>(value: D) -> Result<Option<T>, D::Error> {
    T::deserialize(value).map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskSide {
    pub draft_key: String,
    pub source: super::thread::SideSource,
    pub text: String,
    /// The drawer composed this prose with quotes. Slash words in it are literal.
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_quotes: bool,
}

/// Gives work to one to three other threads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelegateRequest {
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    pub thread: String,
    pub turn: u64,
    /// Names the request, so that sending it again starts nothing twice.
    pub key: String,
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// Whether the delegates can exchange messages with each other and the
    /// parent.
    #[serde(default, skip_serializing_if = "is_false")]
    pub messages: bool,
    /// Whether the delegates get the parent's earlier turns.
    #[serde(default, skip_serializing_if = "is_false")]
    pub earlier_turns: bool,
    /// Start fresh, writable copies together only after checking that they agree.
    #[serde(default, skip_serializing_if = "is_false")]
    pub alternatives: bool,
    /// When the parent hears of the results once its turn has ended.
    #[serde(default = "each_result", skip_serializing_if = "is_each_result")]
    pub report: TaskReport,
    pub assignments: Vec<Assignment>,
}

fn each_result() -> TaskReport {
    TaskReport::Each
}

fn is_each_result(report: &TaskReport) -> bool {
    *report == TaskReport::Each
}

/// The work one delegate is given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub instance: String,
    pub model: String,
    pub effort: String,
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    pub brief: String,
    /// Less access than the parent, or `parent` when nothing less will do.
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub access: Option<DelegateAccess>,
    /// An earlier child of this parent that takes the work.
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub continue_child: Option<String>,
    /// Text chosen to go with the brief.
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// The files or folders the delegate is expected to change, relative to
    /// the thread's folder. They grant and restrict nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub done_when: Option<String>,
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub stop_when: Option<String>,
    /// Assignments of this request that must succeed first, counted from 1 in
    /// the order given. Each is listed before this one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<u32>,
    /// Where the delegate works, or none to let Lever choose.
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub workspace: Option<super::LaunchWorkspace>,
}

/// What became of a [`DelegateRequest`], with one entry for each assignment in
/// the order they were given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateReceipt {
    pub thread: String,
    pub turn: u64,
    pub key: String,
    pub group: String,
    pub tasks: Vec<DelegateMember>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateMember {
    pub task: String,
    #[serde(flatten)]
    pub outcome: DelegateOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DelegateOutcome {
    Paired {
        access: DelegateAccess,
        fleet: Box<super::FleetTaskView>,
    },
    Started {
        child: String,
        access: DelegateAccess,
        mode: String,
        /// Why the delegate has less access than its parent, or than was
        /// chosen for its target.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        /// Files this child may share with another thread that works now.
        #[serde(default)]
        overlaps: Vec<super::TaskOverlap>,
        /// The child's own copy, or none when it works in the thread's folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copy: Option<Box<super::TaskCopy>>,
    },
    /// Admitted and waiting for prerequisites or a project place.
    Waits {
        after: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_limit: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        needs: Option<super::StartNeed>,
        access: DelegateAccess,
        mode: String,
        /// Why the delegate gets less access than its parent although nobody
        /// asked for that.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        /// The copy it will work in, which Lever makes once it can start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copy: Option<Box<super::TaskCopy>>,
    },
    Refused {
        refusal: String,
    },
}

pub const MAX_TASK_PURPOSE_CHARS: usize = 96;

const GIVE_WORK: &str = "Give this work to another thread?";
pub const HANDOFF_TITLE: &str = "Send to another machine?";

/// The title of the card that asks the person before work goes to this many
/// threads.
pub fn give_work_title(threads: usize) -> String {
    if threads == 1 {
        GIVE_WORK.into()
    } else {
        format!("Give this work to {threads} threads?")
    }
}

/// Whether a card with this title asks the person before work goes to other
/// threads.
pub fn gives_work(title: &str) -> bool {
    matches!(title, GIVE_WORK | HANDOFF_TITLE)
        || (2..=MAX_ACTIVE_DELEGATES).any(|threads| title == give_work_title(threads))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadLocation {
    #[serde(deserialize_with = "Option::deserialize")]
    pub project: Option<String>,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_identity: Option<WorkingFolderIdentity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveToProject {
    pub thread: String,
    pub turns: u64,
    pub from: ThreadLocation,
    pub to: ThreadLocation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverProjectFolder {
    pub project: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<String>,
    pub path: String,
    pub identity: DirectoryIdentity,
    pub action: FolderRecovery,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FolderRecovery {
    TryAgain,
    Locate { path: String },
    Change { path: String, identity: DirectoryIdentity },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteStatus {
    pub roots: Vec<String>,
    pub shares: Vec<String>,
    pub prompts: BTreeMap<String, Vec<RequestWire>>,
    /// Threads with a question from one of Lever's own tools that only the desktop can answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub desktop: Vec<String>,
    /// The harness instances that are on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<super::HarnessInfo>,
    /// What a new thread starts with when a message leaves it out.
    #[serde(default, skip_serializing_if = "NewThreadStart::is_empty")]
    pub new_thread: NewThreadStart,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_instance: Option<String>,
}

/// Every client-to-Lever request frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum ClientRequest {
    Status,
    RemoteStatus,
    Watch,
    List {
        #[serde(default, skip_serializing_if = "is_false")]
        watch: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        archived: bool,
    },
    Resume {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
    },
    SearchHistory(HistoryQuery),
    OpenHistory {
        request: u64,
        link: HistoryLink,
    },
    Decisions {
        version: u8,
    },
    OpenDecision {
        version: u8,
        link: DecisionLink,
    },
    OpenRequest {
        link: RequestLink,
    },
    AskSide(AskSide),
    SideParent {
        thread: String,
    },
    PromoteSide {
        thread: String,
        parent: String,
    },
    RecoverTasks(super::RecoverTasks),
    /// The thread that gave a delegate its task, read beside the delegate.
    TaskParent {
        thread: String,
    },
    Promote {
        thread: String,
        task: String,
    },
    /// How a delegate's folder compares with what it was when its answer began.
    TaskEvidence {
        thread: String,
    },
    Recheck {
        thread: String,
        task: String,
        text: String,
        /// The drawer composed this prose with quotes. Slash words in it are literal.
        #[serde(default, skip_serializing_if = "is_false")]
        has_quotes: bool,
        /// The client's own ID for this message. A refusal carries it back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// With `watch`, the peer is also sent the thread's events after.
    Tasks {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u64>,
        #[serde(default, skip_serializing_if = "is_false")]
        watch: bool,
    },
    ReadTurns {
        thread: String,
        before: u64,
    },
    ReadChanges {
        thread: String,
        turn: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<u32>,
    },
    PreviewRecoveryPoint(super::PreviewRecoveryPoint),
    RestoreRecoveryPoint(super::RestoreRecoveryPoint),
    ReadText {
        thread: String,
        turn: u64,
        text: TurnText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        act: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thought: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u64>,
        #[serde(default)]
        offset: u64,
    },
    ForkThread(ForkThread),
    ChooseForkCopy(ChooseForkCopy),
    ResolveDraft {
        key: String,
    },
    Send {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goal: Option<Box<super::GoalWork>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft_key: Option<String>,
        /// The client's own ID for this message. A refusal carries it back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_start: Option<Box<ProjectStart>>,
        /// The access shown for this project message. Reject a change before accepting it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_mode: Option<String>,
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry: Option<super::SendRetry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        text: String,
        /// The drawer composed this prose with quotes. Slash words in it are literal.
        #[serde(default, skip_serializing_if = "is_false")]
        has_quotes: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        /// Where a new thread in `project` works. Left out, it works in the
        /// project's primary folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<super::LaunchWorkspace>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        /// Switches to turn on or off. Those left out keep the thread's
        /// choice, or a new thread's default. A new thread from a client that
        /// leaves out the field starts with every switch off.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        switches: Option<Switches>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        shares: Vec<SendShare>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<SendImage>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        documents: Vec<SendDocument>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        secrets: BTreeMap<String, SecretValue>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delegate: Option<Box<SendDelegate>>,
    },
    OpenGeneratedImage(super::OpenGeneratedImage),
    ReadViewedImage(super::ViewedImageRequest),
    OpenViewedImage(super::ViewedImageRequest),
    OpenVideo(super::VideoRequest),
    ReadAttachment {
        thread: String,
        id: String,
    },
    Stop {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<u64>,
    },
    StopSubagent {
        thread: String,
        subagent: String,
        run: u64,
    },
    SteerSubagent {
        thread: String,
        subagent: String,
        run: u64,
        text: String,
    },
    StopCommand {
        thread: String,
        act: String,
    },
    WithdrawTask {
        thread: String,
        task: String,
    },
    StopGroup {
        thread: String,
        group: String,
    },
    StopAll,
    Answer {
        thread: String,
        request: String,
        answer: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        responses: Option<BTreeMap<String, String>>,
    },
    AnswerSecret {
        thread: String,
        request: String,
        values: Option<BTreeMap<String, SecretValue>>,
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
    Archive {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
    },
    FinishThread {
        thread: String,
        turns: u64,
        finished: bool,
    },
    Delete {
        thread: String,
        #[serde(default, skip_serializing_if = "is_false")]
        reviewed_archive: bool,
    },
    /// The person's answer while an archive or a delete waits for the
    /// thread's windows ([`Reply::Closing`]): to end them now with what is
    /// unsaved in them, or to keep the thread. To end them counts only with
    /// the [`WindowsClosing::revision`](super::WindowsClosing::revision) the
    /// person was shown. For another one the reply is [`Reply::Closing`] with
    /// what waits now, and nothing ends. The thread is kept with any.
    AnswerClosing {
        thread: String,
        revision: String,
        end: bool,
    },
    /// The person names the thread. The title stays theirs until they ask
    /// for another.
    Rename {
        thread: String,
        title: String,
    },
    /// Have a Model write the thread's title again, from the thread so far.
    RegenerateTitle {
        thread: String,
    },
    /// Show the thread as one the person has not looked at since its last
    /// turn ended.
    MarkUnread {
        thread: String,
    },
    DrawerThread {
        thread: Option<String>,
    },
    /// The person looked at the thread.
    Seen {
        thread: String,
    },
    /// The thread as Markdown: its title, then each message and its answer.
    Transcript {
        thread: String,
    },
    Projects {
        #[serde(default, skip_serializing_if = "is_false")]
        watch: bool,
    },
    ListProjects(super::ListProjects),
    UpdateProject(super::UpdateProject),
    ProjectGoals(super::ProjectGoals),
    OpenGoalSource(Box<super::OpenGoalSource>),
    ChangeGoal(Box<super::ChangeGoal>),
    ProjectNotes(super::FindNotes),
    KeepNote(super::KeepNote),
    ForgetNote(super::ForgetNote),
    RemoveProject {
        project: String,
    },
    PreviewProjectArchive {
        project: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    ArchiveProject {
        project: String,
        revision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    RestoreProject {
        project: String,
        archive: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    RunProjectScript(super::RunProjectScript),
    CancelProjectScript(super::CancelProjectScript),
    SetProjectStart(SetProjectStart),
    CreateProjectCopy(CreateProjectCopy),
    ProjectCopies(ProjectCopies),
    ReviewCopies(super::ReviewCopies),
    Versions(super::VersionsRequest),
    IntegrateCopies(super::IntegrateCopies),
    RemoveCopies(super::RemoveCopies),
    CheckWorkFolder(super::CheckWorkFolder),
    CancelProjectCopy(CancelProjectCopy),
    OpenProject {
        path: String,
        #[serde(default, skip_serializing_if = "is_false")]
        create: bool,
        #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
        expected_identity: Option<DirectoryIdentity>,
    },
    AddProjectFolder {
        project: String,
        path: String,
    },
    ChooseProject {
        thread: String,
        project: Option<String>,
    },
    RecoverProjectFolder(Box<RecoverProjectFolder>),
    MoveToProject(Box<MoveToProject>),
    MakeProject {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        place: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    ListDirs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        exact: bool,
    },
    LaunchThread(super::LaunchThread),
    Delegate(DelegateRequest),
    /// Who can be given a task, and the access each would have. A thread that
    /// has not started yet is described by its folder, harness and mode.
    DelegateTargets {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_instance: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
    },
    Models {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        /// The working directory whose Models are wanted; the person's home
        /// when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        refresh: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        include_hidden: bool,
    },
    SetFreeModels {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        enabled: bool,
    },
    SetModel {
        thread: String,
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
    },
    Efforts {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        model: String,
    },
    SetEffort {
        thread: String,
        effort: Option<String>,
    },
    /// Turns one switch of a thread's Model on or off from its next turn.
    SetSwitch {
        thread: String,
        switch: String,
        on: bool,
    },
    Commands {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
    },
    SetMode {
        thread: String,
        mode: String,
    },
    RememberMode {
        instance: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        mode: String,
    },
    SetDefaultMode {
        mode: String,
    },
    Instances,
    AddInstance {
        instance: HarnessInstanceConfig,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        secrets: BTreeMap<String, SecretValue>,
    },
    UpdateInstance {
        instance: HarnessInstanceConfig,
    },
    InstanceAccess {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<super::AccessChange>,
    },
    InstanceRevision {
        instance: HarnessInstanceConfig,
    },
    UpdateInstanceIfUnchanged {
        instance: HarnessInstanceConfig,
        revision: String,
    },
    RemoveInstance {
        id: String,
    },
    ResetInstance {
        id: String,
    },
    SetInstanceSecret {
        instance: String,
        name: String,
        value: SecretValue,
    },
    RemoveInstanceSecret {
        instance: String,
        name: String,
    },
    CheckInstances {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    SetNewThread {
        new_thread: NewThreadStart,
    },
    SetLastPick {
        last_pick: LastPick,
    },
    SetProjectDelegation {
        expected: Vec<ProjectDelegation>,
        projects: Vec<ProjectDelegation>,
    },
    SetDelegation {
        expected: DelegationSettings,
        delegation: DelegationSettings,
    },
    SetTitleModel {
        titles: TitleModel,
    },
    AgentHome(super::AgentHomeRequest),
    Fleet(Box<super::FleetRequest>),
    PairedThreads(Box<super::PairedThreadsRequest>),
    LinkedProject(Box<super::LinkedProjectRequest>),
    Guidance(super::GuidanceTarget),
    CapabilityStatus,
    ThreadImageStatus {
        thread: String,
    },
    ProjectCapabilityStatus(ProjectCapabilityQuery),
    SetProjectCapabilities {
        expected: Vec<ProjectCapabilityPolicy>,
        projects: Vec<ProjectCapabilityPolicy>,
    },
    AddProvider {
        provider: ProviderConfig,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api_key: Option<SecretValue>,
    },
    UpdateProvider {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<Box<ProviderConfig>>,
        provider: ProviderConfig,
    },
    RemoveProvider {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<Box<ProviderConfig>>,
        id: String,
    },
    SetProviderSecret {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<Box<ProviderConfig>>,
        provider: String,
        value: SecretValue,
    },
    RemoveProviderSecret {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<Box<ProviderConfig>>,
        provider: String,
    },
    SetCapabilities {
        capabilities: CapabilitySettings,
    },
    GenerateImage(GenerateImageRequest),
    CancelCapability(CancelCapabilityRequest),
    Waits {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        watch: bool,
    },
    EndWait {
        wait: String,
    },
    /// The shell was given a notification by `app`, for the waits on one. Never its text. Lever
    /// takes it on the surface socket alone.
    Notified {
        app: String,
    },
    /// The text of a terminal the Agent asked to read, from the helper the
    /// terminal pipes it to. `scope` is `visible` or `scrollback`. Lever
    /// takes it on the person socket alone, and answers
    /// [`TerminalTextTaken`].
    TerminalText {
        scope: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        truncated: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total_bytes: Option<u64>,
    },
    McpServers,
    PreviewMcpServers,
    ImportMcpServers(super::McpSelection),
    CheckMcpServer {
        server: Box<super::SharedMcpServer>,
    },
    ChangeMcpServers(Box<super::McpChange>),
    McpListTools {
        auth: String,
    },
    McpCall {
        auth: String,
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meta_session: Option<String>,
        tool: String,
        #[serde(default)]
        arguments: Value,
    },
}

impl ClientRequest {
    /// Writes the request as one frame, wiping the encoded private answer after use.
    pub fn write_to(&self, stream: &mut impl std::io::Write) -> std::io::Result<()> {
        if matches!(self, Self::Send { secrets, .. } if !secrets.is_empty()) {
            crowbar_ipc::frames::write_private_frame(stream, self, SURFACE_MAX_FRAME)
        } else if matches!(
            self,
            Self::AnswerSecret { .. }
                | Self::ChangeMcpServers(_)
                | Self::Fleet(_)
                | Self::LinkedProject(_)
                | Self::PairedThreads(_)
        ) {
            crowbar_ipc::frames::write_private_frame(stream, self, 512 * 1024)
        } else {
            crowbar_ipc::frames::write_frame(stream, self)
        }
    }
}

/// Every Lever-to-client reply frame (`{"reply": ...}`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "kebab-case")]
pub enum Reply {
    RemoteStatus(RemoteStatus),
    Changes {
        thread: String,
        turn: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files: Option<Vec<ChangedFile>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<String>,
    },
    RecoveryPreview(Box<super::RecoveryPreview>),
    RecoveredFiles(super::RecoveredFiles),
    Ok,
    Error {
        #[serde(default = "default_error_code")]
        code: ErrorCode,
        #[serde(default = "default_error_message")]
        message: String,
        /// What was refused, so that a client with several requests on their
        /// way can tell which: the `request` or `draft_key` of a message, the
        /// thread of a `resume`, or the request ID of an answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        /// The thread an `archive` or `delete` that was refused asked
        /// about, so a client with another thread open does not take the
        /// refusal to be about that one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
    },
    Status(StatusInfo),
    Activity {
        #[serde(default)]
        working: Vec<String>,
        #[serde(default)]
        waiting: Vec<String>,
    },
    List {
        #[serde(default, deserialize_with = "deserialize_lenient_vec")]
        threads: Vec<ThreadSummary>,
    },
    Resumed(Box<ResumedWire>),
    HistoryResults {
        request: u64,
        page: Option<HistoryPage>,
    },
    HistorySource {
        request: u64,
        source: Option<Box<ResumedWire>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passage: Option<HistoryPassage>,
    },
    Decisions {
        version: u8,
        decisions: Vec<Decision>,
    },
    DecisionSource {
        link: DecisionLink,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<Box<ResumedWire>>,
    },
    RequestSource {
        link: RequestLink,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<Box<ResumedWire>>,
    },
    TaskParent {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<Box<ResumedWire>>,
    },
    TaskEvidence {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        evidence: Option<Box<DelegateEvidence>>,
    },
    Turns(TurnsWire),
    Tasks(TaskHistory),
    ThreadLaunched(super::ThreadLaunch),
    Delegated(DelegateReceipt),
    Text(TextSliceWire),
    ForkFolder {
        thread: String,
        cwd: String,
        copy: Option<String>,
    },
    Forked {
        key: String,
        thread: String,
        origin: ForkOrigin,
    },
    DraftResolved {
        key: String,
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        retired: bool,
    },
    /// `switches` is what a thread this message began starts with.
    Sent {
        thread: String,
        turn: u64,
        #[serde(default, skip_serializing_if = "Switches::is_empty")]
        switches: Switches,
    },
    /// Lever has saved a message sent while a turn worked. A `queued` event
    /// follows each change to it, and a `steered` event names it once the
    /// harness has taken it.
    Queued {
        thread: String,
        turn: u64,
        #[serde(default)]
        queued: String,
        /// `queued` when it waits for a turn of its own, or `steering` or
        /// `confirming` when Lever has asked the harness to take it into the
        /// turn.
        #[serde(default)]
        state: QueuedState,
    },
    Archived {
        thread: String,
        #[serde(default = "default_true")]
        archived: bool,
    },
    /// The `archive`, `delete` or `archive-project` waits for windows to
    /// close, and has changed nothing yet. The reply that request has without
    /// them, or [`Reply::Kept`], follows once they have gone or the person
    /// has chosen.
    Closing {
        thread: String,
        #[serde(flatten)]
        closing: super::WindowsClosing,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The thread, or the project, that waited for its windows to close is
    /// kept as it was. Also the last reply to a request that a different one
    /// for the same thread has replaced.
    Kept {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    ThreadFinished {
        thread: String,
        turns: u64,
        finished: bool,
    },
    ProjectArchivePreview(Box<super::ProjectArchivePreview>),
    ProjectArchived {
        project: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archive: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    Deleted {
        thread: String,
        #[serde(default)]
        warning: Option<String>,
    },
    Projects {
        #[serde(default)]
        home: Option<String>,
        projects: Vec<ProjectSummary>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hidden: Vec<ProjectSummary>,
    },
    ProjectList(super::ProjectPage),
    ProjectScript(Box<super::ProjectScriptRun>),
    ProjectUpdated {
        project: String,
        revision: String,
    },
    ProjectGoals(super::GoalPage),
    GoalChanged(Box<super::GoalChanged>),
    ProjectNotes(super::FoundNotes),
    NoteKept {
        project: String,
        note: super::ProjectNote,
        /// The project already kept this same note.
        #[serde(default, skip_serializing_if = "is_false")]
        existing: bool,
        /// The `request` of the `keep-note`, or the Agent's request that was
        /// answered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    NoteForgotten {
        project: String,
        note: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// The note changed since the client read it. Nothing was saved. `now`
    /// is the note as it stands, or `None` once it is forgotten.
    NoteChanged {
        project: String,
        note: String,
        now: Option<super::ProjectNote>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    ProjectCopy {
        copy: Box<ProjectCopy>,
    },
    ProjectCopies {
        copies: Vec<ProjectCopyStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
    },
    CopyReview(Box<super::CopyReview>),
    Versions(Box<super::VersionReview>),
    CopyIntegration(Box<super::IntegrationResult>),
    CopiesRemoved {
        copies: Vec<String>,
    },
    WorkFolder(Box<super::WorkFolder>),
    ProjectSaved {
        project: Option<String>,
    },
    ProjectMade {
        thread: String,
        cwd: String,
        #[serde(default)]
        created: bool,
    },
    Dirs(DirListing),
    DelegateTargets {
        thread: String,
        parent_mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delegation: Option<DelegationWhen>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capacity: Option<DelegateCapacity>,
        /// Whether a delegate from this thread can have its own project copy.
        /// Absent for a thread that has not started, and where no listed
        /// target could change files.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copies: Option<CopyOffer>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        saved: Option<Box<super::SavedDelegates>>,
        targets: Vec<DelegateTarget>,
    },
    Models {
        #[serde(flatten)]
        offer: Offer,
        #[serde(flatten, with = "super::starts::offer_start")]
        project_start: ProjectStart,
    },
    FreeModels {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        models_chosen: Option<bool>,
    },
    Efforts {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        model: String,
        #[serde(default)]
        efforts: Vec<EffortInfo>,
    },
    Commands {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        #[serde(default)]
        commands: Vec<CommandInfo>,
        #[serde(default = "default_true")]
        known: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        fallback: bool,
    },
    ModelSet {
        thread: String,
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harness_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
    },
    EffortSet {
        thread: String,
        #[serde(default)]
        effort: Option<String>,
    },
    SwitchesSet {
        thread: String,
        #[serde(default)]
        switches: Switches,
    },
    ModeSet {
        thread: String,
        mode: String,
    },
    DefaultMode {
        mode: String,
    },
    Instances(InstancesSnapshot),
    Instance {
        instance: HarnessInstanceStatus,
    },
    InstanceAccess(super::InstanceAccess),
    InstanceRevision {
        revision: String,
    },
    NewThread {
        new_thread: NewThreadStart,
    },
    LastPick {
        last_pick: LastPick,
    },
    TitleModel {
        titles: TitleModel,
    },
    AgentHome(super::AgentHomeReply),
    Fleet(Box<super::FleetReply>),
    PairedThreads(Box<super::PairedThreadsReply>),
    LinkedProject(Box<super::LinkedProjectReply>),
    Guidance(super::Guidance),
    /// Lever could not say what applies to this target.
    GuidanceRefused {
        #[serde(flatten)]
        target: super::GuidanceTarget,
        code: ErrorCode,
        message: String,
    },
    CapabilityStatus(CapabilityStatus),
    ThreadImageStatus(ThreadImageStatus),
    GeneratedImage(GeneratedImageResult),
    ProjectCapabilityStatus(ProjectCapabilityStatus),
    Transcript {
        thread: String,
        markdown: String,
    },
    GeneratedImageLaunch {
        thread: String,
        id: String,
        status: super::GeneratedImageLaunchStatus,
    },
    ViewedImage(super::ViewedImageReply),
    ViewedImageLaunch(super::ViewedImageLaunch),
    VideoLaunch(super::VideoLaunch),
    Attachment {
        id: String,
        mime_type: String,
        width: u32,
        height: u32,
        data_base64: String,
    },
    /// A request about a thread in the list (`rename`, `regenerate-title`,
    /// `mark-unread`, `seen`, `transcript`) was refused, and why. It is
    /// apart from `error` so that a client does not take it to be about
    /// the thread it has open or a message it is sending.
    ThreadRefused {
        #[serde(default)]
        thread: String,
        #[serde(default = "default_error_code")]
        code: ErrorCode,
        #[serde(default = "default_error_message")]
        message: String,
    },
    McpServers(super::McpSnapshot),
    McpPreview(super::McpPreview),
    McpServerChecked {
        tools: usize,
    },
    McpTools {
        #[serde(default)]
        tools: Vec<Value>,
        #[serde(default, skip_serializing_if = "is_false")]
        complete: bool,
    },
    Waits {
        #[serde(default, deserialize_with = "deserialize_lenient_vec")]
        waits: Vec<WaitWire>,
    },
    McpResult {
        ok: bool,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<McpImageBlock>,
    },
    /// Any unrecognized future reply tag, kept so clients can preserve reply
    /// accounting instead of dropping the connection.
    #[serde(other)]
    Unknown,
}

/// Lever's answer to `stop-all`: an `ok` reply that names the threads it
/// stopped. Read as a [`Reply`], it is [`Reply::Ok`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename = "ok")]
pub struct StoppedAll {
    #[serde(default)]
    pub stopped: Vec<String>,
}

/// Lever's answer to `terminal-text`: an `ok` reply that says whether a read
/// was waiting for the text. Read as a [`Reply`], it is [`Reply::Ok`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename = "ok")]
pub struct TerminalTextTaken {
    pub accepted: bool,
}

/// A `thread-refused` reply to a request that named no thread: it has no
/// `thread` field. Read as a [`Reply`], it is [`Reply::ThreadRefused`] with an
/// empty `thread`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename = "thread-refused")]
pub struct UnnamedThreadRefused {
    #[serde(default = "default_error_code")]
    pub code: ErrorCode,
    #[serde(default = "default_error_message")]
    pub message: String,
}

/// The `message` event of a turn that a wait started: its
/// `origin` is `wait`, and `wait` names the wait. Read as an [`Event`], it is
/// [`Event::Message`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename = "message")]
pub struct WaitMessage {
    pub thread: String,
    pub turn: u64,
    pub text: String,
    pub origin: TurnOrigin,
    pub wait: String,
}

/// Every Lever-to-client broadcast event frame (`{"event": ...}`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    TurnChanges {
        thread: String,
        turn: u64,
        changes: ChangeSummary,
    },
    PromptSuggestion {
        thread: String,
        turn: u64,
        text: Option<String>,
    },
    Activity {
        #[serde(default)]
        working: Vec<String>,
        #[serde(default)]
        waiting: Vec<String>,
    },
    ProjectScript(Box<super::ProjectScriptRun>),
    GoalsChanged {
        version: u8,
        project: String,
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check_run: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review_id: Option<String>,
    },
    /// A note of `project` was kept, corrected or forgotten.
    NotesChanged {
        project: String,
    },
    FilesEdited {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review_id: Option<String>,
    },
    Projects {
        projects: Vec<ProjectSummary>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hidden: Vec<ProjectSummary>,
    },
    ThreadChanges {
        #[serde(default, deserialize_with = "deserialize_lenient_vec")]
        threads: Vec<ThreadSummary>,
        #[serde(default, deserialize_with = "deserialize_lenient_vec")]
        removed: Vec<String>,
        #[serde(default)]
        finished: bool,
    },
    Threads {
        #[serde(default, deserialize_with = "deserialize_lenient_vec")]
        threads: Vec<ThreadSummary>,
        #[serde(default)]
        finished: bool,
    },
    Models(Offer),
    Instances(InstancesSnapshot),
    CapabilityStatus(CapabilityStatus),
    FreeModels {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        models_chosen: Option<bool>,
    },
    Commands {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        #[serde(default)]
        commands: Vec<CommandInfo>,
    },
    Archived {
        thread: String,
        #[serde(default = "default_true")]
        archived: bool,
    },
    Deleted {
        thread: String,
        /// Why Lever deleted the thread, or what of it could not be deleted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    ThreadUpdated {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_instance: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harness_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        access_source: Option<super::AccessSource>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_double_option"
        )]
        effort: Option<Option<String>>,
        /// Every switch of the thread, when one changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        switches: Option<Switches>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_double_option"
        )]
        pending_move: Option<Option<PendingMoveWire>>,
        /// Whether a turn ended since the person last looked, when that changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unread: Option<bool>,
        /// Whether a Model is writing the title, when that changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        titling: Option<bool>,
    },
    /// A thread moved between harness instances at the start of a turn, or the
    /// move failed while starting that turn.
    ThreadMoved {
        thread: String,
        #[serde(flatten)]
        moved: ThreadMoveWire,
    },
    /// A title the person asked a Model for was not written, and why, in
    /// words for the person. To connections that watch the thread list.
    TitleFailed {
        thread: String,
        message: String,
    },
    Message {
        thread: String,
        turn: u64,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<TurnOrigin>,
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "deserialize_lenient_vec"
        )]
        images: Vec<ImageAttachmentWire>,
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "deserialize_lenient_vec"
        )]
        documents: Vec<DocumentAttachmentWire>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delegate: Option<TurnDelegate>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sender: Option<MessageSender>,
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
    Steered {
        thread: String,
        turn: u64,
        /// The ID the message had while it waited for the harness to take it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queued: Option<String>,
        #[serde(flatten)]
        steer: SteerWire,
    },
    Queued {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        queued: QueuedWire,
    },
    Act {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        act: ActWire,
    },
    ActOutput {
        thread: String,
        turn: u64,
        act: String,
        text: String,
    },
    Thought {
        thread: String,
        turn: u64,
        thought: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<u64>,
        #[serde(rename = "order", default, skip_serializing_if = "Option::is_none")]
        seq: Option<u64>,
    },
    Compaction {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        compaction: CompactionWire,
    },
    Note {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        note: NoteWire,
    },
    /// A note of work under way is over.
    NoteGone {
        thread: String,
        turn: u64,
        note: String,
    },
    Request {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        request: RequestWire,
    },
    ShareRequest {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        request: ShareRequestWire,
    },
    Task {
        thread: String,
        task: Box<TaskSummary>,
    },
    Subagent {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        subagent: SubagentEventWire,
    },
    SubagentText {
        thread: String,
        turn: u64,
        subagent: String,
        #[serde(default = "default_answer_role")]
        role: String,
        text: String,
        /// The [`SubagentMessage`](super::SubagentMessage) order of the
        /// message this piece belongs to.
        #[serde(rename = "order", default, skip_serializing_if = "Option::is_none")]
        seq: Option<u64>,
    },
    SubagentAct {
        thread: String,
        turn: u64,
        subagent: String,
        #[serde(flatten)]
        act: ActWire,
    },
    /// A local video that a reply embeds: sent once Lever knows of the embed,
    /// and again, whole, once it has a still. It replaces what came before with
    /// the same ID.
    Video {
        thread: String,
        turn: u64,
        /// The subagent whose message embeds it. Without one, the turn's answer
        /// does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<String>,
        /// Which of the subagent's messages, counted from 0.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u64>,
        video: super::VideoWire,
    },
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
        #[serde(default = "default_failed_message")]
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<super::TurnFailure>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry: Option<super::RetryOffer>,
    },
    Interrupted {
        thread: String,
        turn: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<super::TurnFailure>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry: Option<super::RetryOffer>,
    },
    /// A wait was set, came, was held or lifted, or ended. `state` is
    /// `waiting`, `held`, or `ended`; an ended wait says `why`: `came`,
    /// `ended` (the person or the Agent ended it), or `thread` (its thread
    /// was deleted).
    Wait {
        state: String,
        wait: WaitWire,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// The last frame on a connection Lever closes though its peer did
    /// nothing wrong. `threads` are the threads it watched, which go on
    /// working; `resume` reads what it missed.
    Closed {
        why: ClosedWhy,
        #[serde(default)]
        threads: Vec<String>,
    },
    /// Any unrecognized future broadcast event tag, skipped cleanly by clients.
    #[serde(other)]
    Unknown,
}

/// Any message Lever sends on its surface or person socket: either a reply to
/// a client request or a broadcast event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ServerMessage {
    Reply(Reply),
    Event(Event),
}

impl<'de> Deserialize<'de> for ServerMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = serde_json::Map::<String, Value>::deserialize(deserializer)?;
        if map.contains_key("reply") {
            Reply::deserialize(Value::Object(map))
                .map(Self::Reply)
                .map_err(serde::de::Error::custom)
        } else if map.contains_key("event") {
            Event::deserialize(Value::Object(map))
                .map(Self::Event)
                .map_err(serde::de::Error::custom)
        } else {
            Err(serde::de::Error::custom(
                "expected a Lever message with a \"reply\" or \"event\" field",
            ))
        }
    }
}

impl ServerMessage {
    /// Parses a [`serde_json::Value`] into a typed [`ServerMessage`] without
    /// cloning the JSON tree.
    pub fn try_from_value(value: &Value) -> Result<Self, serde_json::Error> {
        let Some(map) = value.as_object() else {
            return Err(serde::de::Error::custom("expected a JSON object"));
        };
        if map.contains_key("reply") {
            Reply::deserialize(value).map(Self::Reply)
        } else if map.contains_key("event") {
            Event::deserialize(value).map(Self::Event)
        } else {
            Err(serde::de::Error::custom(
                "expected a Lever message with a \"reply\" or \"event\" field",
            ))
        }
    }

    /// Returns `true` if this message had an unrecognized `reply` or `event` tag.
    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Reply(Reply::Unknown) | Self::Event(Event::Unknown))
    }

    /// The event this message is, or `None` for a reply.
    pub fn as_event(&self) -> Option<&Event> {
        match self {
            Self::Reply(_) => None,
            Self::Event(event) => Some(event),
        }
    }

    /// The event this message is, or the reply it is instead.
    #[expect(
        clippy::result_large_err,
        reason = "a message is one or the other, whole, and its reader takes each apart at once"
    )]
    pub fn into_event(self) -> Result<Event, Reply> {
        match self {
            Self::Reply(reply) => Err(reply),
            Self::Event(event) => Ok(event),
        }
    }
}

/// Waits for the reply to a request made of Lever, and gives it.
///
/// Lever sends its replies and its events on one stream, so events may come
/// before the reply. `next_message` reads the next message from `source`, as
/// the client reads and decodes one. Each event that comes first is handed to
/// `on_event`, which keeps it, drops it, or ends the wait with its error. An
/// error of `next_message` ends the wait too. `source` is what the two share:
/// a stream, or the whole of a client's connection.
pub fn read_reply<S: ?Sized, E>(
    source: &mut S,
    mut next_message: impl FnMut(&mut S) -> Result<ServerMessage, E>,
    mut on_event: impl FnMut(&mut S, Event) -> Result<(), E>,
) -> Result<Reply, E> {
    loop {
        match next_message(source)? {
            ServerMessage::Reply(reply) => return Ok(reply),
            ServerMessage::Event(event) => on_event(source, event)?,
        }
    }
}
