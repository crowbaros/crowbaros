// SPDX-License-Identifier: MIT

mod attachments;
mod commands;
mod delegation;
mod details;
mod diffs;
mod history;
mod keep;
mod projects;

pub use attachments::{Attachment, Quote, UploadKind};
pub use commands::{Command, CommandKind};
pub use delegation::{
    DelegateTarget, Evidence, EvidenceTurn, Paired, Places, TargetModel, Task, TaskChild, TaskPage, TaskState,
    ThreadParent, Wait,
};
pub use details::{
    Cause, Failure, HarnessMark, MAX_SWITCH_ID_BYTES, Outcome, Retry, Suggestion, Switch, Switches, ThreadDetails,
    TurnDetails,
};
pub use diffs::{FileDiff, ReadDiff};
pub use history::{ForkSource, MessagePart, SearchCursor, SearchMatch, ThreadHistory};
pub use projects::{
    Action, ArchiveScope, Branches, CopyStart, Note, Place, ProjectCopy, ProjectDetails, Run, RunStatus,
};

use super::{Cursor, Scope, Secret};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TurnId(#[serde(with = "super::decimal")] pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Projects {},
    Threads {
        archived: bool,
    },
    Turns {
        thread: String,
        before: Option<TurnId>,
    },
    Choices {
        project: Option<String>,
        thread: Option<String>,
    },
    ReadText {
        thread: String,
        turn: TurnId,
        #[serde(deserialize_with = "super::object")]
        source: TextSource,
        offset: u32,
    },
    TurnChanges {
        thread: String,
        turn: TurnId,
    },
    ReadDiff(ReadDiff),
    ReadImage {
        thread: String,
        image: String,
    },
    Send {
        #[serde(deserialize_with = "super::object")]
        target: Target,
        text: String,
        #[serde(default, deserialize_with = "super::records", skip_serializing_if = "Vec::is_empty")]
        quotes: Vec<Quote>,
        /// Complete uploads of this device, in the order to show them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uploads: Vec<String>,
    },
    BeginUpload {
        kind: UploadKind,
        name: String,
        bytes: u32,
    },
    AppendUpload {
        upload: String,
        offset: u32,
        data_base64: String,
    },
    CancelUpload {
        upload: String,
    },
    Stop {
        thread: String,
        turn: TurnId,
    },
    Answer {
        thread: String,
        prompt: String,
        answer: String,
        responses: BTreeMap<String, String>,
    },
    AnswerSecret {
        thread: String,
        prompt: String,
        #[serde(deserialize_with = "super::object")]
        answer: SecretAnswer,
    },
    Seen {
        thread: String,
    },
    MarkUnread {
        thread: String,
    },
    SetModel {
        thread: String,
        instance: String,
        model: String,
    },
    SetEffort {
        thread: String,
        effort: Option<String>,
    },
    SetMode {
        thread: String,
        mode: String,
    },
    /// Turns one switch of the thread's Model on or off from its next turn.
    SetSwitch {
        thread: String,
        switch: String,
        on: bool,
    },
    Rename {
        thread: String,
        title: String,
    },
    Archive {
        thread: String,
        archived: bool,
    },
    /// The commands of a thread or, before there is one, of a harness instance.
    Commands {
        thread: Option<String>,
        instance: Option<String>,
    },
    Unqueue {
        thread: String,
        queued: String,
    },
    StopCommand {
        thread: String,
        work: String,
    },
    /// Take back a task that waits to start.
    WithdrawTask {
        thread: String,
        task: String,
    },
    StopGroup {
        thread: String,
        group: String,
    },
    Search {
        text: String,
        project: Option<String>,
        #[serde(default, deserialize_with = "super::optional_record")]
        cursor: Option<SearchCursor>,
    },
    Delete {
        thread: String,
    },
    RegenerateTitle {
        thread: String,
    },
    Finish {
        thread: String,
        /// The count in [`ThreadHistory::turns`] that the person saw.
        turns: u32,
        finished: bool,
    },
    Fork {
        thread: String,
        /// Made by the client. The same key gives the same fork again.
        key: String,
        turn: TurnId,
        #[serde(deserialize_with = "super::object")]
        part: MessagePart,
        /// Leave this message out, and what follows it.
        before: bool,
    },
    Retry {
        thread: String,
        turn: TurnId,
        /// The person read [`Reply::ConfirmRetry`] and chose to go on.
        repeat: bool,
    },
    Waits {},
    EndWait {
        thread: String,
        wait: String,
    },
    Tasks {
        thread: String,
        before: Option<TaskPage>,
    },
    DelegateTargets {
        thread: String,
    },
    /// Names the delegate's own thread.
    TaskEvidence {
        thread: String,
    },
    ProjectStart {
        project: String,
    },
    ProjectCopies {
        project: String,
        before: Option<String>,
    },
    ProjectActions {
        project: String,
    },
    ProjectNotes {
        project: String,
        search: Option<String>,
        before: Option<String>,
    },
    PreviewProjectArchive {
        project: String,
    },
    /// Folders below `path`, which starts at the person's home. Empty for home.
    ListFolders {
        path: String,
    },
    /// Open the folder as a project, or add it to `project`.
    OpenProject {
        path: String,
        project: Option<String>,
    },
    CreateProject {
        parent: String,
        name: String,
    },
    /// Turn a thread into a project of its own.
    MakeProject {
        thread: String,
        name: String,
    },
    /// Null leaves a field as it is.
    UpdateProject {
        project: String,
        name: Option<String>,
        pinned: Option<bool>,
        icon: Option<String>,
    },
    /// The revision comes from `preview_project_archive`.
    ArchiveProject {
        project: String,
        revision: String,
    },
    RestoreProject {
        project: String,
    },
    /// Take the project off the list. Its files and threads stay.
    RemoveProject {
        project: String,
    },
    /// Ask again with the same key until the copy is ready.
    PrepareCopy {
        project: String,
        key: String,
        #[serde(deserialize_with = "super::object")]
        start: CopyStart,
    },
    CancelCopy {
        project: String,
        key: String,
    },
    /// The revision comes from `project_actions`.
    RunAction {
        project: String,
        action: String,
        revision: String,
        copy: Option<String>,
    },
    StopAction {
        run: String,
    },
}

impl Request {
    pub fn required_scope(&self) -> Scope {
        match self {
            Self::Projects {}
            | Self::Threads { .. }
            | Self::Turns { .. }
            | Self::Choices { .. }
            | Self::ReadText { .. }
            | Self::TurnChanges { .. }
            | Self::ReadImage { .. }
            | Self::Commands { .. }
            | Self::Search { .. }
            | Self::Waits {}
            | Self::Tasks { .. }
            | Self::DelegateTargets { .. }
            | Self::TaskEvidence { .. }
            | Self::ReadDiff(_)
            | Self::ProjectStart { .. }
            | Self::ProjectCopies { .. }
            | Self::ProjectActions { .. }
            | Self::ProjectNotes { .. }
            | Self::PreviewProjectArchive { .. } => Scope::LeverRead,
            Self::Send { .. }
            | Self::BeginUpload { .. }
            | Self::AppendUpload { .. }
            | Self::CancelUpload { .. }
            | Self::Stop { .. }
            | Self::Answer { .. }
            | Self::Seen { .. }
            | Self::MarkUnread { .. }
            | Self::SetModel { .. }
            | Self::SetEffort { .. }
            | Self::SetMode { .. }
            | Self::SetSwitch { .. }
            | Self::Rename { .. }
            | Self::Archive { .. }
            | Self::Unqueue { .. }
            | Self::StopCommand { .. }
            | Self::WithdrawTask { .. }
            | Self::StopGroup { .. }
            | Self::Delete { .. }
            | Self::RegenerateTitle { .. }
            | Self::Finish { .. }
            | Self::Fork { .. }
            | Self::Retry { .. }
            | Self::EndWait { .. }
            | Self::ListFolders { .. }
            | Self::OpenProject { .. }
            | Self::CreateProject { .. }
            | Self::MakeProject { .. }
            | Self::UpdateProject { .. }
            | Self::ArchiveProject { .. }
            | Self::RestoreProject { .. }
            | Self::RemoveProject { .. }
            | Self::PrepareCopy { .. }
            | Self::CancelCopy { .. }
            | Self::RunAction { .. }
            | Self::StopAction { .. } => Scope::LeverOperate,
            Self::AnswerSecret { .. } => Scope::LeverSecrets,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SecretAnswer {
    Provide { values: BTreeMap<String, Secret> },
    Decline {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    Thread {
        thread: String,
    },
    New {
        project: Option<String>,
        instance: String,
        model: String,
        effort: Option<String>,
        mode: String,
        #[serde(
            default,
            deserialize_with = "super::optional_record",
            skip_serializing_if = "Option::is_none"
        )]
        place: Option<Place>,
        /// The switches to start with. Every other one starts off.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        switches: Option<Switches>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TextSource {
    Message {},
    Answer {},
    Work {
        id: String,
    },
    Thought {
        id: String,
    },
    /// Zero-based index counting only messages in the ordered items.
    SubagentMessage {
        subagent: String,
        index: u32,
    },
    SubagentWork {
        subagent: String,
        id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Ok {},
    Error {
        message: String,
    },
    Sent {
        thread: String,
    },
    Queued {
        thread: String,
        turn: TurnId,
        id: String,
        state: QueuedState,
    },
    /// How much of the file the host holds. All of it completes the upload.
    Upload {
        upload: String,
        received: u32,
    },
    Projects {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        #[serde(deserialize_with = "super::records")]
        projects: Vec<Project>,
    },
    Threads {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        #[serde(deserialize_with = "super::records")]
        threads: Vec<Thread>,
    },
    Turns {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        #[serde(deserialize_with = "super::records")]
        turns: Vec<Turn>,
        more: bool,
    },
    Choices {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        #[serde(deserialize_with = "super::records")]
        instances: Vec<Instance>,
    },
    Text {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        text: String,
        next_offset: Option<u32>,
    },
    TurnChanges {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        #[serde(deserialize_with = "super::object")]
        summary: Changes,
        #[serde(deserialize_with = "super::records")]
        files: Vec<ChangedFile>,
    },
    Diff {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        #[serde(deserialize_with = "super::object")]
        diff: FileDiff,
    },
    Image {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        mime_type: String,
        data_base64: String,
    },
    Commands {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        #[serde(deserialize_with = "super::records")]
        commands: Vec<Command>,
        /// False while the harness has yet to say what it offers. The list can still hold a command of Lever's own.
        known: bool,
        more: bool,
    },
    SearchResults {
        #[serde(deserialize_with = "super::records")]
        matches: Vec<SearchMatch>,
        #[serde(default, deserialize_with = "super::optional_record")]
        next: Option<SearchCursor>,
    },
    Deleted {
        thread: String,
        /// What of the thread could not be deleted.
        warning: Option<String>,
    },
    Forked {
        thread: String,
        /// The thread it came from works in a copy of its project. The fork does not.
        left_copy: bool,
    },
    /// Nothing was sent, because some work may happen twice.
    ConfirmRetry {
        ask: String,
    },
    Waits {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        #[serde(deserialize_with = "super::records")]
        waits: Vec<Wait>,
    },
    Tasks {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        thread: String,
        #[serde(deserialize_with = "super::records")]
        tasks: Vec<Task>,
        before: Option<TaskPage>,
    },
    DelegateTargets {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        thread: String,
        #[serde(deserialize_with = "super::optional_record")]
        places: Option<Places>,
        #[serde(deserialize_with = "super::records")]
        targets: Vec<DelegateTarget>,
    },
    TaskEvidence {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        thread: String,
        #[serde(deserialize_with = "super::optional_record")]
        evidence: Option<Evidence>,
    },
    ProjectStart {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        /// Whether a new thread needs a `copy` place unless told otherwise.
        copy_by_default: bool,
        /// None when the folder is not the root of a Git repository.
        #[serde(deserialize_with = "super::optional_record")]
        branches: Option<Branches>,
        /// Actions the desktop offers to run in a new copy. A prepared copy
        /// leaves them to `run_action`.
        setup: Vec<String>,
        /// Who else can change files in the folder now.
        notice: Option<String>,
    },
    ProjectCopies {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        #[serde(deserialize_with = "super::records")]
        copies: Vec<ProjectCopy>,
        before: Option<String>,
    },
    ProjectActions {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        revision: String,
        #[serde(deserialize_with = "super::records")]
        actions: Vec<Action>,
        #[serde(deserialize_with = "super::records")]
        runs: Vec<Run>,
    },
    ProjectNotes {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        #[serde(deserialize_with = "super::records")]
        notes: Vec<Note>,
        total: u32,
        before: Option<String>,
    },
    ArchivePreview {
        #[serde(deserialize_with = "super::object")]
        cursor: Cursor,
        revision: String,
        #[serde(deserialize_with = "super::object")]
        scope: ArchiveScope,
    },
    Folders {
        /// The folder listed, from home, after any links.
        path: String,
        folders: Vec<String>,
        /// Whether this is the root of a Git repository.
        repository: bool,
        /// Whether the folder may hold more than the ones listed.
        more: bool,
    },
    ProjectSaved {
        project: String,
    },
    Copy {
        #[serde(deserialize_with = "super::object")]
        copy: ProjectCopy,
    },
    /// The work goes on. The same request with the same key learns how it went.
    Preparing {},
    Run {
        run: String,
    },
}

/// Each update replaces its named record except for answer deltas, which append.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Projects {
        #[serde(deserialize_with = "super::records")]
        projects: Vec<Project>,
    },
    Threads {
        #[serde(deserialize_with = "super::records")]
        threads: Vec<Thread>,
        removed: Vec<String>,
    },
    Turn {
        #[serde(deserialize_with = "super::object")]
        turn: Box<Turn>,
    },
    AnswerDelta {
        thread: String,
        turn: TurnId,
        text: String,
    },
    TurnChanges {
        thread: String,
        turn: TurnId,
        #[serde(deserialize_with = "super::object")]
        summary: Changes,
    },
    /// The thread offers other commands than before. Ask for them again.
    CommandsChanged {
        thread: String,
    },
    Waits {
        #[serde(deserialize_with = "super::records")]
        waits: Vec<Wait>,
        removed: Vec<String>,
    },
    Task {
        thread: String,
        #[serde(deserialize_with = "super::object")]
        task: Box<Task>,
    },
    NotesChanged {
        project: String,
    },
    ProjectRun {
        #[serde(deserialize_with = "super::object")]
        run: Run,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    #[serde(deserialize_with = "super::records")]
    pub projects: Vec<Project>,
    #[serde(deserialize_with = "super::records")]
    pub threads: Vec<Thread>,
    #[serde(deserialize_with = "super::records")]
    pub turns: Vec<Turn>,
    /// None when Lever could not read them.
    #[serde(
        default,
        deserialize_with = "delegation::optional_waits",
        skip_serializing_if = "Option::is_none"
    )]
    pub waits: Option<Vec<Wait>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(
        default,
        deserialize_with = "super::optional_record",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<ProjectDetails>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    pub id: String,
    pub name: String,
    #[serde(deserialize_with = "super::records")]
    pub models: Vec<Model>,
    #[serde(deserialize_with = "super::records")]
    pub modes: Vec<Choice>,
    #[serde(
        default,
        deserialize_with = "super::optional_record",
        skip_serializing_if = "Option::is_none"
    )]
    pub mark: Option<HarnessMark>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub name: String,
    #[serde(deserialize_with = "super::records")]
    pub efforts: Vec<Choice>,
    /// Absent until Lever reads them.
    #[serde(
        default,
        deserialize_with = "super::optional_records",
        skip_serializing_if = "Option::is_none"
    )]
    pub switches: Option<Vec<Switch>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thread {
    pub updated: SortKey,
    pub order: Option<SortKey>,
    pub id: String,
    pub title: String,
    pub project: Option<String>,
    pub instance: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<String>,
    pub archived: bool,
    pub unread: bool,
    pub working: bool,
    #[serde(deserialize_with = "super::records")]
    pub pending: Vec<Prompt>,
    pub desktop_waiting: Vec<DesktopWait>,
    #[serde(
        default,
        deserialize_with = "super::optional_record",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<ThreadDetails>,
    #[serde(
        default,
        deserialize_with = "super::optional_record",
        skip_serializing_if = "Option::is_none"
    )]
    pub history: Option<ThreadHistory>,
    #[serde(
        default,
        deserialize_with = "super::optional_record",
        skip_serializing_if = "Option::is_none"
    )]
    pub delegation: Option<ThreadParent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopWait {
    RootAsk,
    /// A share, or a question from one of Lever's own tools that only the drawer can answer.
    WindowShare,
}

/// A question the phone can answer by its ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Prompt {
    Permission {
        id: String,
        title: String,
        detail: Option<String>,
        #[serde(deserialize_with = "super::records")]
        answers: Vec<Choice>,
    },
    Questions {
        id: String,
        #[serde(deserialize_with = "super::records")]
        questions: Vec<Question>,
    },
    Secret {
        id: String,
        reason: String,
        #[serde(deserialize_with = "super::records")]
        fields: Vec<SecretField>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub id: String,
    pub prompt: String,
    pub multi_select: bool,
    #[serde(deserialize_with = "super::records")]
    pub options: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretField {
    pub name: String,
    pub label: String,
    pub optional: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub thread: String,
    pub turn: TurnId,
    pub state: State,
    pub message: String,
    pub answer: String,
    pub error: Option<String>,
    #[serde(deserialize_with = "super::records")]
    pub rows: Vec<Row>,
    #[serde(deserialize_with = "super::records")]
    pub queued: Vec<Queued>,
    #[serde(deserialize_with = "super::records")]
    pub cut: Vec<TextSource>,
    pub images: Vec<String>,
    #[serde(default, deserialize_with = "super::optional_record")]
    pub changes: Option<Changes>,
    #[serde(default, deserialize_with = "super::records", skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(
        default,
        deserialize_with = "super::optional_record",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<TurnDetails>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Done,
    Stopped,
    Failed,
    Interrupted,
}

/// Rows are ordered. The byte position in the UTF-8 answer locates each fold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Row {
    Steer {
        at: u32,
        text: String,
        #[serde(default, deserialize_with = "super::records", skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
    },
    Thought {
        at: u32,
        id: String,
        preview: String,
    },
    Work {
        at: u32,
        #[serde(deserialize_with = "super::object")]
        work: Work,
    },
    Subagent {
        at: u32,
        id: String,
        title: String,
        state: State,
        #[serde(deserialize_with = "super::records")]
        items: Vec<SubagentItem>,
    },
    /// The harness shortened the history it sends its Model.
    Compaction {
        at: u32,
        id: String,
        state: State,
        started: Option<i64>,
        ended: Option<i64>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Work {
    pub id: String,
    pub title: String,
    pub state: State,
    pub preview: String,
    /// The command runs on beside the turn, so it can be stopped by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SubagentItem {
    Message {
        role: String,
        text: String,
    },
    Work {
        #[serde(deserialize_with = "super::object")]
        work: Work,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Queued {
    pub id: String,
    pub text: String,
    pub state: QueuedState,
    #[serde(default, deserialize_with = "super::records", skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuedState {
    Queued,
    Steering,
    Confirming,
    Uncertain,
    Going,
    Dropped,
    Sent,
    Removed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SortKey(pub i64);

impl From<SortKey> for String {
    fn from(key: SortKey) -> Self {
        key.0.to_string()
    }
}

impl TryFrom<String> for SortKey {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse::<i64>()
            .ok()
            .filter(|n| n.to_string() == text)
            .map(Self)
            .ok_or("expected canonical signed decimal")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changes {
    pub files: u32,
    pub incomplete: bool,
    pub with_others: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangedFile {
    pub path: String,
    pub kind: ChangeKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[cfg(test)]
mod tests;
