// SPDX-License-Identifier: MIT
pub(crate) use crate::launcher_client::git::{CloneJob, ClonePlan};
use crowbar_protocol::lever::{
    DirectoryIdentity, InstanceState, IntegrationNotice, ProjectSummary, RequestLink, RetryOffer, SendRetry, Switches,
    TaskParent, TaskSummary, TurnFailure, TurnOrigin,
};
use serde::Serialize;
use std::collections::BTreeMap;

use super::requests::{Request, ShareRequest};
use super::turn::{Act, Compaction, Note, Queued, Steer, Subagent, Turn};
use super::{
    CommandInfo, DirListing, DocumentAttachmentWire, EffortInfo, ErrorCode, ImageAttachmentWire, InstancesSnapshot,
    LastPick, NewThreadStart, Offer, PendingMoveWire, SendDelegate, SendDocument, SendImage, SendShare, ShareAudit,
    ThreadMoveWire, ThreadSummary, TurnDelegate, WaitWire,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SignInChecks {
    pub(crate) pending: Vec<String>,
    pub(crate) unknown: Vec<String>,
    pub(crate) ready: bool,
}

impl<'a> FromIterator<(&'a str, InstanceState)> for SignInChecks {
    fn from_iter<T: IntoIterator<Item = (&'a str, InstanceState)>>(instances: T) -> Self {
        let mut checks = Self::default();
        for (id, state) in instances {
            match state {
                InstanceState::CheckingSignIn => checks.pending.push(id.to_owned()),
                InstanceState::SignInUnknown => checks.unknown.push(id.to_owned()),
                InstanceState::SignedIn | InstanceState::Ready => checks.ready = true,
                _ => {}
            }
        }
        checks
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StatusInfo {
    pub(crate) lever_version: String,
    pub(crate) harness_started: bool,
    pub(crate) harnesses: Vec<String>,
    /// Enabled harness instance IDs, matching `harnesses` order when supplied.
    pub(crate) harness_ids: Vec<String>,
    pub(crate) sign_in: SignInChecks,
    pub(crate) free_hosted_models: bool,
    /// Whether the person has chosen a Model source (free hosted Models or a
    /// signed-in/configured provider).
    pub(crate) models_chosen: bool,
    /// The mode new threads start in, when Lever says.
    pub(crate) default_mode: Option<String>,
    /// Configured starting harness, Model, effort, and mode for new threads.
    pub(crate) new_thread: NewThreadStart,
    /// Person's last picked harness, Model, and effort persisted by Lever.
    pub(crate) last_pick: LastPick,
    /// Error from Lever's harness settings file, if unreadable or invalid.
    pub(crate) settings_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResumedThread {
    pub(crate) current_turn: Option<u64>,
    pub(crate) needs_history: bool,
    pub(crate) suggestion: Option<crowbar_protocol::lever::PromptSuggestion>,
    pub(crate) parent: Option<Box<TaskParent>>,
    pub(crate) side: Option<Box<crowbar_protocol::lever::SideOrigin>>,
    pub(crate) earlier_tasks: Vec<TaskSummary>,
    pub(crate) thread: String,
    pub(crate) title: String,
    pub(crate) cwd: String,
    pub(crate) instance: Option<String>,
    pub(crate) session_instance: Option<String>,
    pub(crate) harness_name: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    pub(crate) switches: Switches,
    pub(crate) mode: Option<String>,
    pub(crate) access_source: Option<crowbar_protocol::lever::AccessSource>,
    pub(crate) working: bool,
    pub(crate) pending_move: Option<PendingMoveWire>,
    pub(crate) moves: Vec<ThreadMoveWire>,
    pub(crate) turns: Vec<Turn>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CatalogScope {
    pub(crate) cwd: Option<String>,
    pub(crate) epoch: u64,
    pub(crate) hidden_project_model: Option<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DelegateTargetsKey {
    pub(crate) thread: Option<String>,
    pub(crate) project: Option<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) parent_instance: Option<String>,
    pub(crate) parent_mode: Option<String>,
}

pub(crate) fn next_history_request() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
    NEXT_REQUEST.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HistoryDelivery {
    Disconnected,
    Results {
        request: u64,
        page: Option<crowbar_protocol::lever::HistoryPage>,
    },
    Source {
        request: u64,
        source: Option<Box<ResumedThread>>,
        passage: Option<crowbar_protocol::lever::HistoryPassage>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LaunchOutcome {
    Started { thread: String, title: String },
    Refused(String),
    Unconfirmed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SendWorkspace {
    pub(crate) folder: String,
    pub(crate) workspace: crowbar_protocol::lever::LaunchWorkspace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileRequest {
    Preview(crowbar_protocol::lever::PreviewRecoveryPoint),
    Restore(crowbar_protocol::lever::RestoreRecoveryPoint),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileResult {
    Preview(Box<crowbar_protocol::lever::RecoveryPreview>),
    Restored(Box<crowbar_protocol::lever::RecoveredFiles>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CopyResponse {
    Integration {
        view: Box<crowbar_protocol::lever::IntegrationResult>,
        check: Option<Box<crowbar_protocol::lever::ProjectScriptRun>>,
    },
    CheckWithoutReview {
        run: Box<crowbar_protocol::lever::ProjectScriptRun>,
        message: String,
    },
    Review(Box<crowbar_protocol::lever::CopyReview>),
    Versions(Box<crowbar_protocol::lever::VersionReview>),
    Removed(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PairedJob {
    List(Option<crowbar_protocol::lever::PairedOwner>),
    Connect(crowbar_protocol::lever::FleetDestination),
    Call(crowbar_protocol::lever::PairedThreadsRequest),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PairedAnswer {
    List(crowbar_protocol::lever::ThreadListing),
    Reply(crowbar_protocol::lever::PairedThreadsReply),
}

/// Events sent from the surface-socket client to the shell's UI loop
/// (carried inside `Event::Agent(Box<AgentEvent>)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AgentEvent {
    PairedThreads {
        serial: u64,
        outcome: Result<Box<PairedAnswer>, String>,
    },
    LinkedProject {
        serial: u64,
        outcome: Result<Box<crowbar_protocol::lever::LinkedProjectReply>, String>,
    },
    LaunchFinished {
        key: String,
        outcome: LaunchOutcome,
    },
    Forked {
        key: String,
        thread: String,
        origin: crowbar_protocol::lever::ForkOrigin,
    },
    ForkFolder {
        thread: String,
        cwd: String,
        copy: Option<String>,
    },
    FilesReviewed {
        serial: u64,
        result: Result<FileResult, String>,
    },
    CopiesChecked {
        key: String,
        result: Result<CopyResponse, String>,
    },
    ProjectCopies {
        copies: Vec<crowbar_protocol::lever::ProjectCopyStatus>,
        before: Option<String>,
    },
    CopyFinished {
        key: String,
        made: Result<Box<crowbar_protocol::lever::ProjectCopy>, String>,
    },
    CopyFound(Box<crowbar_protocol::lever::ProjectCopy>),
    WorkFolder {
        request: crowbar_protocol::lever::CheckWorkFolder,
        found: Result<Box<crowbar_protocol::lever::WorkFolder>, String>,
    },
    FilesEdited(Option<IntegrationNotice>),
    PromptSuggestion {
        thread: String,
        turn: u64,
        text: Option<String>,
    },
    ThreadChanges {
        threads: Vec<ThreadSummary>,
        removed: Vec<String>,
        finished: bool,
    },
    Threads {
        threads: Vec<ThreadSummary>,
        finished: bool,
    },
    Lifecycle {
        thread: String,
        deleted: bool,
        warning: Option<String>,
        /// Lever told every watcher, rather than answering this drawer.
        announced: bool,
    },
    ThreadRestored(String),
    ThreadFinished {
        thread: String,
        turns: u64,
        finished: bool,
    },
    ProjectArchivePreview(Box<crowbar_protocol::lever::ProjectArchivePreview>),
    ProjectArchived {
        project: String,
        archive: Option<String>,
        request: Option<String>,
    },
    ProjectUpdated {
        project: String,
        revision: String,
    },
    Connected {
        status: StatusInfo,
        resumed: Option<Box<ResumedThread>>,
        preserved_thread: Option<String>,
        resume_error: Option<String>,
    },
    Disconnected,
    Status(StatusInfo),
    Resumed(ResumedThread),
    Recovered(ResumedThread),
    ActivityReport {
        request: u64,
        report: crowbar_protocol::lever::ActivityReport,
    },
    History(HistoryDelivery),
    DecisionSource {
        link: crowbar_protocol::lever::DecisionLink,
        source: Option<Box<ResumedThread>>,
    },
    RequestSource {
        link: RequestLink,
        source: Option<Box<ResumedThread>>,
    },
    Guidance(Box<crowbar_protocol::lever::Guidance>),
    GuidanceRefused(crowbar_protocol::lever::GuidanceTarget),
    TaskEvidence {
        thread: String,
        evidence: Option<Box<crowbar_protocol::lever::DelegateEvidence>>,
    },
    MessageSlice(crowbar_protocol::lever::TextSliceWire),
    AnswerSlice(crowbar_protocol::lever::TextSliceWire),
    ThoughtSlice(crowbar_protocol::lever::TextSliceWire),
    ActSlice(crowbar_protocol::lever::TextSliceWire),
    TaskParent {
        thread: String,
        parent: Option<Box<ResumedThread>>,
    },
    EarlierTurns {
        thread: String,
        turns: Vec<Turn>,
        more: bool,
    },
    DraftStorage {
        key: Option<String>,
        saved: bool,
    },
    DraftRetired(String),
    DraftResolved {
        key: String,
        thread: Option<String>,
    },
    Sent {
        thread: String,
        turn: u64,
    },
    Steered {
        thread: String,
        turn: u64,
        queued: Option<String>,
        steer: Steer,
    },
    MessageSaved {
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
        origin: Option<TurnOrigin>,
        images: Vec<ImageAttachmentWire>,
        documents: Vec<DocumentAttachmentWire>,
        delegate: Option<TurnDelegate>,
        sender: Option<crowbar_protocol::lever::MessageSender>,
    },
    Attachment {
        id: String,
        mime_type: String,
        width: u32,
        height: u32,
        data_base64: String,
    },
    TurnChanges {
        thread: String,
        turn: u64,
        changes: crowbar_protocol::lever::ChangeSummary,
    },
    Changes {
        thread: String,
        turn: u64,
        file: Option<u32>,
        files: Option<Vec<crowbar_protocol::lever::ChangedFile>>,
        diff: Option<String>,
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
    /// What Lever keeps of a picture the full-size view asked for.
    ViewedImage(crowbar_protocol::lever::ViewedImageReply),
    ViewedImageLaunch {
        thread: String,
        id: String,
        started: std::time::Instant,
        status: crowbar_protocol::lever::GeneratedImageLaunchStatus,
    },
    GeneratedImageLaunch {
        thread: String,
        id: String,
        started: std::time::Instant,
        status: crowbar_protocol::lever::GeneratedImageLaunchStatus,
    },
    /// A local video a reply embeds. It takes the place of the one with its ID.
    Video {
        thread: String,
        turn: u64,
        /// The subagent and which of its messages, when a message of its embeds it.
        message: Option<(String, usize)>,
        video: Box<crowbar_protocol::lever::VideoWire>,
    },
    VideoLaunch {
        thread: String,
        id: String,
        started: std::time::Instant,
        status: crowbar_protocol::lever::GeneratedImageLaunchStatus,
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
        at: Option<usize>,
        seq: Option<u64>,
    },
    Compaction {
        thread: String,
        turn: u64,
        compaction: Compaction,
    },
    Note {
        thread: String,
        turn: u64,
        note: Note,
    },
    NoteGone {
        thread: String,
        turn: u64,
        note: String,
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
    Task {
        thread: String,
        task: TaskSummary,
    },
    Subagent {
        thread: String,
        turn: u64,
        subagent: Subagent,
    },
    SubagentControlled {
        target: super::SubagentTarget,
        message: bool,
        error: Option<String>,
    },
    SubagentText {
        thread: String,
        turn: u64,
        subagent: String,
        role: String,
        text: String,
        seq: Option<u64>,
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
        instance: Option<String>,
        session_instance: Option<String>,
        harness_name: Option<String>,
        mode: Option<String>,
        access_source: Option<crowbar_protocol::lever::AccessSource>,
        model: Option<String>,
        effort: Option<Option<String>>,
        switches: Option<Switches>,
        pending_move: Option<Option<PendingMoveWire>>,
    },
    ThreadMoved {
        thread: String,
        moved: ThreadMoveWire,
    },
    Projects(Vec<ProjectSummary>, Vec<ProjectSummary>, Option<String>),
    CloneChecked(u64, Result<ClonePlan, crowbar_actions::git::CloneRefusal>),
    CloneFinished(CloneJob, Result<DirectoryIdentity, crowbar_actions::git::CloneRefusal>),
    ProjectSaved(Option<String>),
    Goals(GoalsEvent),
    Notes(NotesEvent),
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
        failure: Option<TurnFailure>,
        retry: Option<RetryOffer>,
    },
    Interrupted {
        thread: String,
        turn: u64,
        failure: Option<TurnFailure>,
        retry: Option<RetryOffer>,
    },
    Catalog {
        scope: CatalogScope,
        instance: Option<String>,
        reply: Box<AgentEvent>,
    },
    HomeOffer(Offer),
    Offer(Offer),
    FreeModels {
        instance: Option<String>,
        enabled: bool,
        models_chosen: Option<bool>,
    },
    Efforts {
        instance: Option<String>,
        model: String,
        efforts: Vec<EffortInfo>,
    },
    CommandFallback {
        thread: String,
        instance: Option<String>,
        commands: Vec<CommandInfo>,
    },
    Commands {
        thread: Option<String>,
        instance: Option<String>,
        commands: Vec<CommandInfo>,
        known: bool,
    },
    DelegateTargets {
        saved: Option<Box<crowbar_protocol::lever::SavedDelegates>>,
        parent_mode: String,
        capacity: Option<crowbar_protocol::lever::DelegateCapacity>,
        key: DelegateTargetsKey,
        targets: Vec<crowbar_protocol::lever::DelegateTarget>,
    },
    DelegateTargetsError {
        key: DelegateTargetsKey,
        message: String,
    },
    ModelSet {
        thread: String,
        model: String,
        instance: Option<String>,
        harness_name: Option<String>,
        mode: Option<String>,
    },
    EffortSet {
        thread: String,
        effort: Option<String>,
    },
    SwitchesSet {
        thread: String,
        switches: Switches,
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
    ProjectScript(Box<crowbar_protocol::lever::ProjectScriptRun>),
    /// Every wait that outlasts its turn.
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
    StillWaits,
    Kept {
        thread: String,
        request: Option<String>,
    },
    /// Lever refused to archive or delete a thread, and why. The thread
    /// may be a row's and not the one in front.
    EndRefused {
        thread: String,
        code: ErrorCode,
        message: String,
    },
    /// Lever refused a request, or the shell could not reach Lever.
    Error {
        code: ErrorCode,
        message: String,
        request: Option<String>,
    },
}

/// The code of the error the shell raises when Lever cannot be reached.
/// Lever sends none by this word.
pub(crate) const DISCONNECTED: &str = "disconnected";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ThreadSource {
    Conversation(String),
    Project { thread: String, project: String },
    History(crowbar_protocol::lever::HistoryLink),
    Returned(String),
}

impl ThreadSource {
    pub(crate) fn for_thread(thread: String, project: Option<String>) -> Self {
        match project {
            Some(project) => Self::Project { thread, project },
            None => Self::Conversation(thread),
        }
    }

    pub(crate) fn thread(&self) -> &str {
        match self {
            Self::Conversation(id) | Self::Returned(id) | Self::Project { thread: id, .. } => id,
            Self::History(link) => &link.thread,
        }
    }
}

/// Commands sent from the shell's UI/controller to the surface-socket adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AgentCommand {
    OpenGeneratedImage {
        request: crowbar_protocol::lever::OpenGeneratedImage,
        started: std::time::Instant,
    },
    ReadViewedImage(crowbar_protocol::lever::ViewedImageRequest),
    OpenViewedImage {
        request: crowbar_protocol::lever::ViewedImageRequest,
        started: std::time::Instant,
    },
    OpenVideo {
        request: crowbar_protocol::lever::VideoRequest,
        started: std::time::Instant,
    },
    AskSide(Box<crowbar_protocol::lever::AskSide>),
    Guidance {
        thread: String,
    },
    SideParent {
        thread: String,
    },
    PromoteSide {
        thread: String,
        parent: String,
    },
    Fork(crowbar_protocol::lever::ForkThread),
    PairedThreads {
        serial: u64,
        job: Box<PairedJob>,
    },
    PairedGoal {
        serial: u64,
        request: Box<crowbar_protocol::lever::LinkedProjectRequest>,
        send_to: Option<std::net::SocketAddr>,
    },
    LinkedProject {
        serial: u64,
        request: Box<crowbar_protocol::lever::LinkedProjectRequest>,
    },
    Launch(Box<crowbar_protocol::lever::LaunchThread>),
    Integrate {
        key: String,
        request: Box<crowbar_protocol::lever::IntegrateCopies>,
    },
    CancelIntegration(String),
    ManageCopies {
        key: String,
        target: crowbar_protocol::lever::ReviewCopies,
        confirmation: Option<String>,
    },
    Versions {
        key: String,
        request: crowbar_protocol::lever::VersionsRequest,
    },
    ProjectCopies(crowbar_protocol::lever::ProjectCopies),
    FindCopy {
        project: String,
        copy: String,
    },
    CreateProjectCopy(crowbar_protocol::lever::CreateProjectCopy),
    CancelProjectCopy(crowbar_protocol::lever::CancelProjectCopy),
    CheckWorkFolder(crowbar_protocol::lever::CheckWorkFolder),
    ChooseForkCopy(crowbar_protocol::lever::ChooseForkCopy),
    RecoverTasks(crowbar_protocol::lever::RecoverTasks),
    Promote {
        thread: String,
        task: String,
    },
    Recheck {
        thread: String,
        task: String,
        text: String,
        has_quotes: bool,
        request: Option<String>,
    },
    TaskEvidence {
        thread: String,
    },
    ReviewFiles {
        serial: u64,
        request: Box<FileRequest>,
    },
    ReadChanges {
        thread: String,
        turn: u64,
        file: Option<u32>,
    },
    ReadMessage {
        thread: String,
        turn: u64,
        offset: u64,
    },
    ReadAnswer {
        thread: String,
        turn: u64,
        offset: u64,
    },
    ReadThought {
        thread: String,
        turn: u64,
        thought: String,
        offset: u64,
    },
    ReadAct {
        thread: String,
        turn: u64,
        act: String,
        subagent: Option<String>,
        offset: u64,
    },
    TaskParent {
        thread: String,
    },
    EarlierTurns {
        thread: String,
        before: u64,
    },
    InspectActivity {
        request: u64,
        query: crowbar_protocol::lever::ActivityAction,
    },
    SearchHistory(crowbar_protocol::lever::HistoryQuery),
    LoadHistory(String),
    OpenHistory {
        request: u64,
        link: crowbar_protocol::lever::HistoryLink,
    },
    OpenRequest(RequestLink),
    OpenDecision(crowbar_protocol::lever::DecisionLink),
    RemoveProject(String),
    PreviewProjectArchive {
        project: String,
        request: String,
    },
    ArchiveProject {
        project: String,
        revision: String,
        request: String,
    },
    RestoreProject {
        project: String,
        archive: String,
        request: String,
    },
    FinishThread {
        thread: String,
        turns: u64,
        finished: bool,
    },
    RestoreThread(String),
    UpdateProject(crowbar_protocol::lever::UpdateProject),
    ProjectGoals(crowbar_protocol::lever::ProjectGoals),
    OpenGoalSource(Box<crowbar_protocol::lever::OpenGoalSource>),
    ChangeGoal(Box<crowbar_protocol::lever::ChangeGoal>),
    Notes(NotesCommand),
    RememberThread(ThreadSource),
    SelectConversation {
        thread: String,
        project: String,
    },
    Select {
        thread: Option<String>,
    },
    Lifecycle {
        thread: String,
        delete: bool,
    },
    DeleteMovedArchive(String),
    AnswerClosing {
        thread: String,
        revision: String,
        end: bool,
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
    DrawerThread(Option<String>),
    /// Ask for a thread as Markdown, to copy.
    Transcript {
        thread: String,
    },
    OpenProject {
        path: String,
        create: bool,
        expected_identity: Option<DirectoryIdentity>,
    },
    AddProjectFolder {
        project: String,
        path: String,
    },
    MoveToProject(Box<crowbar_protocol::lever::MoveToProject>),
    RecoverProjectFolder(Box<crowbar_protocol::lever::RecoverProjectFolder>),
    ChooseProject {
        thread: String,
        project: Option<String>,
    },
    MakeProject {
        thread: String,
        name: Option<String>,
        place: Option<String>,
        path: Option<String>,
    },
    ListDirs {
        path: Option<String>,
        exact: bool,
    },
    ResolveDraft {
        key: String,
    },
    Send {
        goal: Option<Box<crowbar_protocol::lever::GoalWork>>,
        conversation: Option<String>,
        expected_mode: Option<String>,
        draft_key: Option<String>,
        request: Option<String>,
        project: Option<Box<ProjectSummary>>,
        workspace: Option<Box<SendWorkspace>>,
        thread: Option<String>,
        instance: Option<String>,
        text: String,
        has_quotes: bool,
        mode: Option<String>,
        model: Option<String>,
        effort: Option<String>,
        switches: Option<Switches>,
        shares: Vec<SendShare>,
        images: Vec<SendImage>,
        documents: Vec<SendDocument>,
        secrets: BTreeMap<String, crowbar_protocol::lever::SecretValue>,
        delegate: Option<Box<SendDelegate>>,
    },
    Retry {
        conversation: Option<String>,
        expected_mode: Option<String>,
        workspace: Option<Box<SendWorkspace>>,
        thread: String,
        request: Option<String>,
        retry: SendRetry,
    },
    ReadAttachment {
        thread: String,
        id: String,
    },
    SetModel {
        thread: String,
        model: String,
        instance: Option<String>,
    },
    SetSwitch {
        thread: String,
        switch: String,
        on: bool,
    },
    SetEffort {
        thread: String,
        effort: Option<String>,
    },
    FetchEfforts {
        scope: CatalogScope,
        instance: Option<String>,
        model: String,
    },
    FetchCommands {
        thread: Option<String>,
        instance: Option<String>,
    },
    FetchDelegateTargets {
        key: DelegateTargetsKey,
    },
    Stop {
        thread: String,
        turn: Option<u64>,
    },
    ControlSubagent {
        target: super::SubagentTarget,
        text: Option<String>,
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
    GroupActivity {
        thread: String,
        group: String,
        action: crowbar_protocol::lever::GroupAction,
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
    AnswerSecret {
        thread: String,
        request: String,
        values: Option<BTreeMap<String, crowbar_protocol::lever::SecretValue>>,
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
    RememberMode {
        instance: String,
        cwd: Option<String>,
        model: Option<String>,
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
        instance: String,
        enabled: bool,
    },
    FetchInstances,
    FetchModes {
        scope: CatalogScope,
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

impl AgentEvent {
    pub(crate) fn record_thread(&self) -> Option<&str> {
        match self {
            Self::EarlierTurns { thread, .. }
            | Self::Steered { thread, .. }
            | Self::Queued { thread, .. }
            | Self::Message { thread, .. }
            | Self::TurnShares { thread, .. }
            | Self::TurnChanges { thread, .. }
            | Self::Text { thread, .. }
            | Self::Act { thread, .. }
            | Self::GeneratedImageLaunch { thread, .. }
            | Self::Video { thread, .. }
            | Self::VideoLaunch { thread, .. }
            | Self::ActOutput { thread, .. }
            | Self::Thought { thread, .. }
            | Self::Compaction { thread, .. }
            | Self::Note { thread, .. }
            | Self::NoteGone { thread, .. }
            | Self::Request { thread, .. }
            | Self::ShareRequest { thread, .. }
            | Self::Task { thread, .. }
            | Self::Subagent { thread, .. }
            | Self::SubagentText { thread, .. }
            | Self::SubagentAct { thread, .. }
            | Self::PromptSuggestion { thread, .. }
            | Self::ThreadUpdated { thread, .. }
            | Self::ThreadMoved { thread, .. }
            | Self::Done { thread, .. }
            | Self::Stopped { thread, .. }
            | Self::Failed { thread, .. }
            | Self::Interrupted { thread, .. } => Some(thread),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PairedGoalAnswer {
    Links(Vec<crowbar_protocol::lever::LinkedProject>),
    Targets(Box<crowbar_protocol::lever::FleetTaskReport>),
    Saved { task: String, contact: Result<(), String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GoalsEvent {
    Paired {
        serial: u64,
        result: Result<PairedGoalAnswer, String>,
    },
    Page(Box<crowbar_protocol::lever::GoalPage>),
    Saved(Box<crowbar_protocol::lever::GoalChanged>),
    Changed {
        project: String,
        thread: String,
        notice: Option<IntegrationNotice>,
    },
    Failed {
        request: String,
        message: String,
        unconfirmed: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NotesCommand {
    Find(crowbar_protocol::lever::FindNotes),
    Keep(crowbar_protocol::lever::KeepNote),
    Forget(crowbar_protocol::lever::ForgetNote),
}

impl From<NotesCommand> for crowbar_protocol::lever::ClientRequest {
    fn from(command: NotesCommand) -> Self {
        match command {
            NotesCommand::Find(query) => Self::ProjectNotes(query),
            NotesCommand::Keep(request) => Self::KeepNote(request),
            NotesCommand::Forget(request) => Self::ForgetNote(request),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NotesEvent {
    Found(crowbar_protocol::lever::FoundNotes),
    Answered(String, NoteReply),
    Stale(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NoteReply {
    Kept {
        note: Box<crowbar_protocol::lever::ProjectNote>,
        existing: bool,
    },
    Changed(Option<Box<crowbar_protocol::lever::ProjectNote>>),
    Forgotten,
    Refused(String),
}
