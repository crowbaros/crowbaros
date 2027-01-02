//! Reads a request frame as the wire contract's [`ClientRequest`].
//!
//! A frame that is not the request its op names is refused here, in the
//! words Lever has for what is wrong with it, and the fields are checked in
//! the order a client is told about them.

use super::wire::{RequestOutcome, error_outcome, error_outcome_for_request, to_wire};
use crate::settings;
use crowbar_protocol::lever::{
    CHOOSE_ACCESS, ClientRequest, DelegateAccess, DelegateRequest, DocumentAttachmentWire, ErrorCode,
    HarnessInstanceConfig, ImageAttachmentWire, LastPick, LaunchWorkspace, MAX_ASSIGNMENT_BYTES, MAX_CONDITION_BYTES,
    MAX_DELEGATE_NAME_BYTES, MAX_SEND_DOCUMENTS, MAX_SEND_IMAGES, NewThreadStart, SHARE_KIND_CLIPBOARD,
    SHARE_KIND_DISPLAY, SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW, SecretValue, SendDelegate,
    SendDocument, SendImage, SendRetry, SendShare, Switches, TaskReport, TitleModel, TurnDelegate, TurnText,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

type Decoded<T> = Result<T, Box<RequestOutcome>>;

fn refused<T>(message: &str) -> Decoded<T> {
    Err(Box::new(error_outcome(ErrorCode::InvalidRequest, message)))
}

/// How a thread is put away. An `archive` carries the frame's `archived`
/// field as it came: what it must be is said once the thread is known.
#[derive(Clone, Copy)]
pub(super) enum ThreadEnd<'a> {
    Archive { archived: Option<&'a Value> },
    Delete { reviewed_archive: bool },
}

/// A tool call as the bridge sent it. A field the bridge left out, or sent
/// as something other than text, is empty here.
pub(super) struct McpCall<'a> {
    pub(super) auth: &'a str,
    pub(super) session: &'a str,
    pub(super) meta_session: Option<&'a str>,
    pub(super) tool: &'a str,
    pub(super) arguments: &'a Value,
}

#[derive(Clone)]
pub(super) enum MainProof {
    Call {
        process: Option<crate::channel::PeerProcess>,
        evidence: String,
    },
    Queued(crate::channel::PeerProcess),
}

#[derive(Clone)]
pub(super) struct MainCaller {
    pub(super) proof: MainProof,
    pub(super) turn: u64,
    pub(super) auth: String,
    pub(super) token: String,
    pub(super) session: String,
    pub(super) arrived: std::time::Instant,
}

pub(super) struct DiscussionCall {
    pub(super) caller: Box<MainCaller>,
    pub(super) scope: crate::store::DiscussionScope,
    pub(super) action: DiscussionAction,
}

pub(super) enum DiscussionAction {
    Post(crate::store::NewTaskMessage),
    Read { after: u64, until: std::time::Instant },
}

/// A message for a thread, or one that begins a thread, that passed the
/// checks Lever makes of a `send` request.
#[derive(Clone)]
pub(super) struct SendRequest {
    pub(super) linked: Option<Box<crate::store::LinkedMessage>>,
    pub(super) conversation: Option<crate::store::ConversationSend>,
    pub(super) queued_id: Option<String>,
    pub(super) sent_by: Option<crate::store::MessageSource>,
    pub(super) catalog_folder: Option<crate::project::FolderFingerprint>,
    pub(super) retry_folders: Option<crate::project::StartFolders>,
    pub(super) draft_key: Option<String>,
    pub(super) expected_mode: Option<String>,
    pub(super) expected_start: Option<Box<crowbar_protocol::lever::ProjectStart>>,
    pub(super) project: Option<crate::store::ThreadProject>,
    pub(super) thread: Option<String>,
    pub(super) retry: Option<SendRetry>,
    pub(super) origin: Option<crowbar_protocol::lever::TurnOrigin>,
    pub(super) recheck: Option<String>,
    pub(super) text: String,
    pub(super) has_quotes: bool,
    pub(super) cwd: Option<String>,
    pub(super) workspace: Option<LaunchWorkspace>,
    pub(super) copy_limits: Option<crate::project::copies::CopyLimits>,
    pub(super) instance: Option<String>,
    pub(super) mode: Option<String>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) switches: Option<Switches>,
    pub(super) shares: Vec<SendShare>,
    pub(super) images: Vec<SendImage>,
    pub(super) documents: Vec<SendDocument>,
    pub(super) secrets: BTreeMap<String, SecretValue>,
    pub(super) delegate: Option<Box<SendDelegate>>,
    pub(super) resolved_delegate: Option<TurnDelegate>,
    pub(super) pre_saved_images: Vec<ImageAttachmentWire>,
    pub(super) pre_saved_documents: Vec<DocumentAttachmentWire>,
}

impl SendRequest {
    pub(super) fn for_launch(
        launch: &crowbar_protocol::lever::ThreadLaunch,
        message: &str,
        has_quotes: bool,
        catalog_folder: Option<crate::project::FolderFingerprint>,
    ) -> Result<Self, RequestOutcome> {
        let frame = to_wire(&ClientRequest::Send {
            secrets: Default::default(),
            goal: None,
            conversation: None,
            draft_key: None,
            request: None,
            thread: None,
            retry: None,
            expected_mode: None,
            expected_start: None,
            project: launch.project_id.clone(),
            text: message.to_string(),
            has_quotes,
            cwd: Some(launch.cwd.clone()),
            workspace: None,
            instance: Some(launch.instance.clone()),
            mode: Some(launch.mode.clone()),
            model: Some(launch.model.clone()),
            effort: launch.effort.clone(),
            switches: Default::default(),
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
        });
        let mut request = send(&frame, None).map_err(|outcome| *outcome)?;
        request.catalog_folder = catalog_folder;
        Ok(request)
    }

    /// A message Lever sends a thread itself: one that waited behind a turn,
    /// or one a wait starts a turn with. It is checked as a client's is.
    pub(super) fn to_thread(thread: &str, text: &str) -> Result<Self, RequestOutcome> {
        let frame = to_wire(&ClientRequest::Send {
            secrets: Default::default(),
            goal: None,
            conversation: None,
            draft_key: None,
            request: None,
            expected_mode: None,
            expected_start: None,
            project: None,
            thread: Some(thread.to_string()),
            retry: None,
            text: text.to_string(),
            has_quotes: false,
            cwd: None,
            workspace: None,
            instance: None,
            mode: None,
            model: None,
            effort: None,
            switches: Default::default(),
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
        });
        send(&frame, None).map_err(|outcome| *outcome)
    }

    pub(super) fn to_thread_with_attachments(
        thread: &str,
        text: &str,
        pre_saved_images: Vec<ImageAttachmentWire>,
        pre_saved_documents: Vec<DocumentAttachmentWire>,
    ) -> Result<Self, RequestOutcome> {
        if text.trim().is_empty() && pre_saved_images.is_empty() && pre_saved_documents.is_empty() {
            return Err(error_outcome(
                ErrorCode::InvalidRequest,
                "Expected a non-empty string text field.",
            ));
        }
        Ok(Self {
            linked: None,
            conversation: None,
            sent_by: None,
            queued_id: None,
            catalog_folder: None,
            retry_folders: None,
            draft_key: None,
            expected_mode: None,
            expected_start: None,
            recheck: None,
            project: None,
            thread: Some(thread.to_string()),
            retry: None,
            origin: None,
            text: text.to_string(),
            has_quotes: false,
            cwd: None,
            workspace: None,
            copy_limits: None,
            instance: None,
            mode: None,
            model: None,
            effort: None,
            switches: Default::default(),
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            secrets: BTreeMap::new(),
            delegate: None,
            resolved_delegate: None,
            pre_saved_images,
            pre_saved_documents,
        })
    }
}

impl From<SendRequest> for ClientRequest {
    fn from(request: SendRequest) -> Self {
        Self::Send {
            goal: request.conversation.as_ref().and_then(|send| send.goal.clone()),
            conversation: request.conversation.map(|send| send.project),
            draft_key: request.draft_key,
            request: None,
            expected_mode: request.expected_mode,
            expected_start: request.expected_start,
            project: match request.project {
                Some(crate::store::ThreadProject::Chosen(id)) => Some(id),
                _ => None,
            },
            thread: request.thread,
            retry: request.retry,
            text: request.text,
            has_quotes: request.has_quotes,
            cwd: request.cwd,
            workspace: request.workspace,
            instance: request.instance,
            mode: request.mode,
            model: request.model,
            effort: request.effort,
            switches: request.switches,
            shares: request.shares,
            images: request.images,
            documents: request.documents,
            secrets: request.secrets,
            delegate: request.delegate,
        }
    }
}

pub(super) fn first_copy<'a>(
    project: Option<&'a str>,
    workspace: Option<&'a LaunchWorkspace>,
) -> Option<(&'a str, &'a str)> {
    match workspace {
        Some(LaunchWorkspace::ExistingCopy { id: Some(id), .. }) => Some((project?, id)),
        _ => None,
    }
}

impl SendRequest {
    pub(super) fn first_copy(&self) -> Option<(&str, &str)> {
        let project = match &self.project {
            Some(crate::store::ThreadProject::Chosen(id)) => Some(id.as_str()),
            _ => None,
        };
        first_copy(project, self.workspace.as_ref())
    }
}

/// Whether Lever refuses `request` while its settings file cannot be read:
/// each such request would write that file.
pub(super) fn writes_settings(request: &ClientRequest) -> bool {
    match request {
        ClientRequest::SetFreeModels { .. }
        | ClientRequest::RememberMode { .. }
        | ClientRequest::SetDefaultMode { .. }
        | ClientRequest::SetTitleModel { .. }
        | ClientRequest::SetProjectDelegation { .. }
        | ClientRequest::SetCopyRetention(_)
        | ClientRequest::SetDelegation { .. }
        | ClientRequest::AddInstance { .. }
        | ClientRequest::UpdateInstance { .. }
        | ClientRequest::UpdateInstanceIfUnchanged { .. }
        | ClientRequest::RemoveInstance { .. }
        | ClientRequest::ResetInstance { .. }
        | ClientRequest::SetInstanceSecret { .. }
        | ClientRequest::RemoveInstanceSecret { .. }
        | ClientRequest::ChangeMcpServers(_)
        | ClientRequest::ImportMcpServers(_)
        | ClientRequest::AddProvider { .. }
        | ClientRequest::UpdateProvider { .. }
        | ClientRequest::RemoveProvider { .. }
        | ClientRequest::SetProviderSecret { .. }
        | ClientRequest::RemoveProviderSecret { .. }
        | ClientRequest::SetCapabilities { .. }
        | ClientRequest::SetProjectCapabilities { .. }
        | ClientRequest::SetNewThread { .. } => true,
        ClientRequest::Status
        | ClientRequest::RemoteStatus
        | ClientRequest::Watch
        | ClientRequest::List { .. }
        | ClientRequest::Resume { .. }
        | ClientRequest::SearchHistory(_)
        | ClientRequest::OpenHistory { .. }
        | ClientRequest::InspectActivity { .. }
        | ClientRequest::Decisions { .. }
        | ClientRequest::OpenDecision { .. }
        | ClientRequest::OpenRequest { .. }
        | ClientRequest::AskSide(_)
        | ClientRequest::SideParent { .. }
        | ClientRequest::PromoteSide { .. }
        | ClientRequest::TaskParent { .. }
        | ClientRequest::RecoverTasks(_)
        | ClientRequest::Promote { .. }
        | ClientRequest::TaskEvidence { .. }
        | ClientRequest::Recheck { .. }
        | ClientRequest::Tasks { .. }
        | ClientRequest::ReadTurns { .. }
        | ClientRequest::ReadChanges { .. }
        | ClientRequest::ReadText { .. }
        | ClientRequest::ForkThread(_)
        | ClientRequest::ChooseForkCopy(_)
        | ClientRequest::ResolveDraft { .. }
        | ClientRequest::Send { .. }
        | ClientRequest::ReadAttachment { .. }
        | ClientRequest::OpenGeneratedImage(_)
        | ClientRequest::ReadViewedImage(_)
        | ClientRequest::OpenViewedImage(_)
        | ClientRequest::OpenVideo(_)
        | ClientRequest::Stop { .. }
        | ClientRequest::StopSubagent { .. }
        | ClientRequest::SteerSubagent { .. }
        | ClientRequest::StopCommand { .. }
        | ClientRequest::WithdrawTask { .. }
        | ClientRequest::StopGroup { .. }
        | ClientRequest::StopAll
        | ClientRequest::Answer { .. }
        | ClientRequest::AnswerSecret { .. }
        | ClientRequest::AnswerShare { .. }
        | ClientRequest::Unqueue { .. }
        | ClientRequest::Archive { .. }
        | ClientRequest::FinishThread { .. }
        | ClientRequest::Delete { .. }
        | ClientRequest::AnswerClosing { .. }
        | ClientRequest::Rename { .. }
        | ClientRequest::RegenerateTitle { .. }
        | ClientRequest::MarkUnread { .. }
        | ClientRequest::Seen { .. }
        | ClientRequest::DrawerThread { .. }
        | ClientRequest::Transcript { .. }
        | ClientRequest::ListProjects(_)
        | ClientRequest::UpdateProject(_)
        | ClientRequest::ProjectGoals(_)
        | ClientRequest::OpenGoalSource(_)
        | ClientRequest::ChangeGoal(_)
        | ClientRequest::ProjectNotes(_)
        | ClientRequest::KeepNote(_)
        | ClientRequest::ForgetNote(_)
        | ClientRequest::RemoveProject { .. }
        | ClientRequest::PreviewProjectArchive { .. }
        | ClientRequest::ArchiveProject { .. }
        | ClientRequest::RestoreProject { .. }
        | ClientRequest::RunProjectScript(_)
        | ClientRequest::CancelProjectScript(_)
        | ClientRequest::Projects { .. }
        | ClientRequest::SetProjectStart(_)
        | ClientRequest::CreateProjectCopy(_)
        | ClientRequest::ProjectCopies(_)
        | ClientRequest::IntegrateCopies(_)
        | ClientRequest::CopyStorage
        | ClientRequest::ReviewCopies(_)
        | ClientRequest::Versions(_)
        | ClientRequest::RemoveCopies(_)
        | ClientRequest::CheckWorkFolder(_)
        | ClientRequest::PreviewRecoveryPoint(_)
        | ClientRequest::RestoreRecoveryPoint(_)
        | ClientRequest::CancelProjectCopy(_)
        | ClientRequest::OpenProject { .. }
        | ClientRequest::AddProjectFolder { .. }
        | ClientRequest::ChooseProject { .. }
        | ClientRequest::RecoverProjectFolder(_)
        | ClientRequest::MoveToProject(_)
        | ClientRequest::MakeProject { .. }
        | ClientRequest::ListDirs { .. }
        | ClientRequest::LaunchThread(_)
        | ClientRequest::Delegate(_)
        | ClientRequest::DelegateTargets { .. }
        | ClientRequest::Models { .. }
        | ClientRequest::SetModel { .. }
        | ClientRequest::Efforts { .. }
        | ClientRequest::SetEffort { .. }
        | ClientRequest::SetSwitch { .. }
        | ClientRequest::Commands { .. }
        | ClientRequest::SetMode { .. }
        | ClientRequest::Instances
        | ClientRequest::AgentHome(_)
        | ClientRequest::Fleet(_)
        | ClientRequest::PairedThreads(_)
        | ClientRequest::LinkedProject(_)
        | ClientRequest::Guidance(_)
        | ClientRequest::CapabilityStatus
        | ClientRequest::ThreadImageStatus { .. }
        | ClientRequest::ProjectCapabilityStatus(_)
        | ClientRequest::InstanceAccess { .. }
        | ClientRequest::InstanceRevision { .. }
        | ClientRequest::CheckInstances { .. }
        | ClientRequest::GenerateImage(_)
        | ClientRequest::CancelCapability(_)
        | ClientRequest::SetLastPick { .. }
        | ClientRequest::Waits { .. }
        | ClientRequest::EndWait { .. }
        | ClientRequest::Notified { .. }
        | ClientRequest::TerminalText { .. }
        | ClientRequest::McpServers
        | ClientRequest::PreviewMcpServers
        | ClientRequest::CheckMcpServer { .. }
        | ClientRequest::McpListTools { .. }
        | ClientRequest::McpCall { .. } => false,
    }
}

/// [`writes_settings`] for a frame that is not the request its `op` names,
/// which Lever refuses for its settings file before it says what is wrong
/// with the frame.
pub(super) fn unread_frame_writes_settings(op: &str) -> bool {
    matches!(
        op,
        "set-free-models"
            | "remember-mode"
            | "set-default-mode"
            | "set-title-model"
            | "set-project-delegation"
            | "set-project-capabilities"
            | "set-copy-retention"
            | "set-delegation"
            | "add-instance"
            | "update-instance"
            | "update-instance-if-unchanged"
            | "remove-instance"
            | "reset-instance"
            | "set-instance-secret"
            | "remove-instance-secret"
            | "change-mcp-servers"
            | "import-mcp-servers"
            | "add-provider"
            | "update-provider"
            | "remove-provider"
            | "set-provider-secret"
            | "remove-provider-secret"
            | "set-capabilities"
            | "set-new-thread"
    )
}

fn non_empty<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn filled<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

fn optional_filled(value: &Value, field: &str, message: &str) -> Decoded<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.clone())),
        _ => refused(message),
    }
}

fn switches(value: Option<&Value>) -> Decoded<Option<Switches>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match Switches::deserialize(value) {
            Ok(switches) if switches.keys().all(|id| !id.trim().is_empty()) => Ok(Some(switches)),
            _ => refused("Expected switches to be an object of switch IDs, each true or false."),
        },
    }
}

fn optional_absolute(value: &Value, field: &str) -> Decoded<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if Path::new(s).is_absolute() => Ok(Some(s.clone())),
        _ => refused(&format!("Expected {field} to be an absolute path.")),
    }
}

fn optional_bool(value: &Value, field: &str, message: &str) -> Decoded<bool> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        _ => refused(message),
    }
}

fn read_text(value: &Value) -> Decoded<ClientRequest> {
    let thread = thread(value)?;
    let Some(turn) = value.get("turn").and_then(Value::as_u64) else {
        return refused("Expected turn to be a number.");
    };
    let text = match value
        .get("text")
        .map(|text| serde_json::from_value::<TurnText>(text.clone()))
    {
        Some(Ok(text)) if text != TurnText::Other => text,
        _ => return refused("Expected text to be message, answer, act, thought, subagent-message, or subagent-act."),
    };
    let offset = match value.get("offset") {
        None => 0,
        Some(offset) => match offset.as_u64() {
            Some(offset) => offset,
            None => return refused("Expected offset to be a number of bytes."),
        },
    };
    let name = |field: &str| non_empty(value, field).map(str::to_string);
    let index = value.get("index").and_then(Value::as_u64);
    let named = match text {
        TurnText::Message | TurnText::Answer => true,
        TurnText::Act => name("act").is_some(),
        TurnText::Thought => name("thought").is_some(),
        TurnText::SubagentMessage => name("subagent").is_some() && index.is_some(),
        TurnText::SubagentAct => name("subagent").is_some() && name("act").is_some(),
        TurnText::Other => false,
    };
    if !named {
        return refused("Expected the act, thought, subagent, or index that names the text.");
    }
    let names_act = matches!(text, TurnText::Act | TurnText::SubagentAct);
    let names_subagent = matches!(text, TurnText::SubagentMessage | TurnText::SubagentAct);
    Ok(ClientRequest::ReadText {
        thread,
        turn,
        text,
        act: name("act").filter(|_| names_act),
        thought: name("thought").filter(|_| text == TurnText::Thought),
        subagent: name("subagent").filter(|_| names_subagent),
        index: index.filter(|_| text == TurnText::SubagentMessage),
        offset,
    })
}

fn thread(value: &Value) -> Decoded<String> {
    match non_empty(value, "thread") {
        Some(thread) => Ok(thread.to_string()),
        None => refused("Expected a non-empty string thread field."),
    }
}

fn listed_thread(value: &Value) -> Decoded<String> {
    match non_empty(value, "thread") {
        Some(thread) => Ok(thread.to_string()),
        None => refused("Expected a non-empty thread ID."),
    }
}

const INSTANCE_OR_NULL: &str = "Expected instance to be a non-empty string or null.";

const MAX_EXPECTED_FILES: usize = 32;
const MAX_EXPECTED_FILE_BYTES: usize = 1024;

const DELEGATE_FIELDS: &str = "Give a key and one to three assignments, each with an instance, Model, effort and brief. \
     Role, access, after, replaces_task, continue_child, context, files, workspace, deadline, done_when and stop_when belong to one assignment. \
     Team, messages, earlier_turns, alternatives and report belong to the whole request.";

pub(super) fn delegate_request(value: Value) -> Result<DelegateRequest, RequestOutcome> {
    let invalid = |message: &str| error_outcome(ErrorCode::InvalidRequest, message);
    let assignments = value.get("assignments").and_then(Value::as_array);
    if !assignments.is_some_and(|assignments| assignments.iter().all(Value::is_object)) {
        return Err(invalid("Give assignments as a list of objects."));
    }
    let asked = assignments
        .into_iter()
        .flatten()
        .filter_map(|choice| choice.get("access"));
    for access in asked {
        if access.as_str().and_then(DelegateAccess::parse).is_none() {
            return Err(invalid(
                "Give access as parent, files-only, commands or commands-with-scratch.",
            ));
        }
    }
    let request: DelegateRequest = serde_json::from_value(value).map_err(|_| invalid(DELEGATE_FIELDS))?;
    if matches!(request.report, TaskReport::Other(_)) {
        return Err(invalid(
            "Choose each or group for report, or omit it to hear each result.",
        ));
    }
    Ok(request)
}

fn check_order(group: &crate::store::DelegateGroup) -> Result<(), String> {
    let count = group.assignments.len();
    for (index, choice) in group.assignments.iter().enumerate() {
        if choice.after.is_empty() {
            continue;
        }
        if group.messages {
            return Err("Delegates that exchange messages start together. Leave out messages or the order.".into());
        }
        if choice.continue_child.is_some() {
            return Err("A task that waits starts a new thread. Leave out continue_child or the order.".into());
        }
        let number = index + 1;
        for &before in &choice.after {
            let before = before as usize;
            if !(1..=count).contains(&before) {
                return Err(format!(
                    "Assignment {number} waits for assignment {before}, and this request has {count}."
                ));
            }
            if before >= number {
                return Err(format!(
                    "Assignment {number} can’t wait for assignment {before}. List each assignment after the ones it waits for, so that none waits for itself."
                ));
            }
        }
    }
    Ok(())
}

fn check_workspace(choice: &crowbar_protocol::lever::Assignment) -> Result<(), RequestOutcome> {
    let invalid = |message: &str| Err(error_outcome(ErrorCode::InvalidRequest, message));
    let Some(workspace) = &choice.workspace else {
        return Ok(());
    };
    if choice.continue_child.is_some() && workspace.update_revision().is_none() {
        return invalid(
            "A child stays in the folder it works in. Leave out workspace, or give only copy and start.revision with a full commit ID to update its copy.",
        );
    }
    match workspace {
        LaunchWorkspace::Root { folder: None } => return Ok(()),
        LaunchWorkspace::SystemCopy {} if choice.files.is_empty() => {}
        LaunchWorkspace::SystemCopy {} => return invalid("A system copy has no project files. Leave out files."),
        LaunchWorkspace::Copy(options) if options.folder.is_none() => {}
        _ => {
            return invalid(
                "Give workspace as root for this folder, copy for a project copy or system_copy for a system experiment.",
            );
        }
    }
    if choice.access.is_some_and(DelegateAccess::limited) {
        return invalid("This assignment asks for its own copy and for read-only access. Leave out one of them.");
    }
    Ok(())
}

pub(super) fn validate_group(group: &crate::store::DelegateGroup) -> Result<(), RequestOutcome> {
    let valid = |s: &str, max: usize| !s.trim().is_empty() && s.len() <= max && !s.contains(char::is_control);
    let text = |s: &str, max: usize| !s.trim().is_empty() && s.len() <= max && !s.contains('\0');
    let invalid = |message: &str| Err(error_outcome(ErrorCode::InvalidRequest, message));
    let named = |file: &String| {
        valid(file, MAX_EXPECTED_FILE_BYTES)
            && std::path::Path::new(file)
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_) | std::path::Component::CurDir))
    };
    if let Some(team) = &group.team {
        if crowbar_protocol::lever::DefinitionPath::try_from(format!("global/teams/{team}.json")).is_err() {
            return invalid("Choose a team by name from the available teams.");
        }
        if group.assignments.iter().any(|choice| choice.role.is_none()) {
            return invalid("Give each team member a role in the team’s order.");
        }
    }
    if group.earlier_turns && !group.messages {
        return invalid(
            "Earlier turns go only to delegates that exchange messages. Turn messages on or choose text for context.",
        );
    }
    if group.alternatives {
        if !(2..=crowbar_protocol::lever::MAX_ACTIVE_DELEGATES).contains(&group.assignments.len()) {
            return invalid("Give two or three alternatives to compare.");
        }
        for choice in &group.assignments {
            if choice.continue_child.is_some()
                || !choice.after.is_empty()
                || choice.access.is_some_and(DelegateAccess::limited)
                || !matches!(choice.workspace, None | Some(LaunchWorkspace::Copy(_)))
            {
                return invalid(
                    "Each alternative needs a fresh thread and a writable copy. Leave out after and continue_child.",
                );
            }
        }
    }
    if let Err(reason) = check_order(group) {
        return invalid(&reason);
    }
    for choice in &group.assignments {
        if let Some(role) = &choice.role
            && crowbar_protocol::lever::DefinitionPath::try_from(format!("global/roles/{role}.md")).is_err()
        {
            return invalid("Choose a role by name from the available roles.");
        }
        if let Some(due) = &choice.deadline
            && !(due.len() == 20
                && due.ends_with('Z')
                && due.parse::<jiff::Timestamp>().is_ok_and(|at| at.to_string() == *due))
        {
            return invalid(
                "Give deadline as a UTC date and time to the second, such as 2030-06-01T18:00:00Z, or omit it.",
            );
        }
        check_workspace(choice)?;
        if matches!(choice.workspace, Some(LaunchWorkspace::SystemCopy {})) && (group.messages || group.fleet.is_some())
        {
            return invalid("A system copy needs a local delegate without group messages.");
        }
    }
    let mut replaced = std::collections::HashSet::new();
    let mut continued = std::collections::HashSet::new();
    for choice in &group.assignments {
        if group.earlier_turns && choice.context.is_some() {
            return invalid("Choose selected text or earlier turns for context, not both.");
        }
        if choice
            .context
            .as_ref()
            .is_some_and(|context| !text(context, MAX_ASSIGNMENT_BYTES))
        {
            return invalid("Give context as nonempty text of up to 64 KiB, or omit it.");
        }
        if let Some(task) = &choice.replaces_task {
            if !task
                .strip_prefix("task-")
                .is_some_and(|id| id.len() == 24 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            {
                return invalid("Give the original task ID from the receipt or omit replaces_task for new work.");
            }
            if !replaced.insert(task) {
                return invalid("Only one assignment can retry or replace each task.");
            }
        }
        if let Some(child) = &choice.continue_child {
            if !valid(child, 128) {
                return invalid("Give the child thread ID or omit continue_child to start fresh.");
            }
            if !continued.insert(child) {
                return invalid("Give each child one assignment at a time.");
            }
        }
        if choice.files.len() > MAX_EXPECTED_FILES || !choice.files.iter().all(named) {
            return invalid(
                "Give files as up to 32 paths inside this thread’s folder, such as src/main.rs or docs. Omit it when you don’t know.",
            );
        }
        if !choice.files.is_empty() && choice.access.is_some_and(DelegateAccess::limited) {
            return invalid(
                "This assignment names files to change but asks for read-only access. Leave out one of them.",
            );
        }
    }
    let max = crowbar_protocol::lever::MAX_TASK_PURPOSE_CHARS;
    for purpose in group
        .purpose
        .iter()
        .chain(group.assignments.iter().filter_map(|a| a.purpose.as_ref()))
    {
        if purpose.is_empty()
            || purpose.chars().count() > max
            || purpose.contains(['\u{2028}', '\u{2029}'])
            || crowbar_protocol::notifications::clean_text(purpose, max, false) != *purpose
        {
            return Err(error_outcome(
                ErrorCode::InvalidRequest,
                &format!("Use a single line of up to {max} characters for the task purpose."),
            ));
        }
    }
    if !(1..=i64::MAX as u64).contains(&group.turn)
        || !valid(&group.thread, 128)
        || !valid(&group.key, 128)
        || !(1..=crowbar_protocol::lever::MAX_ACTIVE_DELEGATES).contains(&group.assignments.len())
        || group.assignments.iter().any(|choice| {
            !valid(&choice.instance, 128)
                || !valid(&choice.model, 512)
                || !valid(&choice.effort, 64)
                || !text(&choice.brief, MAX_ASSIGNMENT_BYTES)
        })
    {
        return Err(error_outcome(
            ErrorCode::InvalidRequest,
            "Choose a turn, key and one to three assignments with a harness, Model, effort and brief of up to 64 KiB.",
        ));
    }
    for choice in &group.assignments {
        if choice
            .done_when
            .iter()
            .chain(&choice.stop_when)
            .any(|s| !text(s, MAX_CONDITION_BYTES))
        {
            return Err(error_outcome(
                ErrorCode::InvalidRequest,
                "Give done_when and stop_when as nonempty text of up to 4 KiB each, or omit them.",
            ));
        }
        if group.prompt(choice).len() > MAX_ASSIGNMENT_BYTES {
            return Err(error_outcome(
                ErrorCode::InvalidRequest,
                if choice.role.is_some() {
                    "Keep the role, brief, conditions and selected context within 64 KiB including formatting."
                } else {
                    "Keep the brief, conditions and selected context within 64 KiB including formatting."
                },
            ));
        }
    }
    Ok(())
}

/// The request `value` is, when it is the one `op` names. `op` is the frame's
/// own `op` field, and one Lever takes.
pub(super) fn request(op: &str, value: &Value) -> Result<ClientRequest, RequestOutcome> {
    decode(op, value).map_err(|outcome| *outcome)
}

fn expected_provider(value: &Value) -> Decoded<Option<Box<crowbar_protocol::lever::ProviderConfig>>> {
    match value.get("expected") {
        None => Ok(None),
        Some(expected) => match serde_json::from_value(expected.clone()) {
            Ok(provider) => Ok(Some(provider)),
            Err(_) => refused("Expected the Provider settings shown when the edit began."),
        },
    }
}

fn decode(op: &str, value: &Value) -> Decoded<ClientRequest> {
    Ok(match op {
        "status" => ClientRequest::Status,
        "remote-status" => ClientRequest::RemoteStatus,
        "watch" => ClientRequest::Watch,
        "stop" | "stop-all" if value.get("task").is_some() => {
            return refused("Use withdraw-task to stop a waiting task.");
        }
        "stop" | "stop-all" if value.get("group").is_some() => return refused("Use stop-group to stop a task group."),
        "stop" | "stop-all" if value.get("act").is_some() => return refused("Use stop-command to stop one command."),
        "stop-all" => ClientRequest::StopAll,
        "instances" => ClientRequest::Instances,
        "paired-threads" => match ClientRequest::deserialize(value) {
            Ok(request @ ClientRequest::PairedThreads(_)) => request,
            _ => return refused("Check the machine, thread and action."),
        },
        "linked-project" => match ClientRequest::deserialize(value) {
            Ok(request @ ClientRequest::LinkedProject(_)) => request,
            _ => return refused("Check the linked project, destination and action."),
        },
        "fleet" => match ClientRequest::deserialize(value) {
            Ok(request @ ClientRequest::Fleet(_)) => request,
            _ => return refused("Check the machines, address and fleet action."),
        },
        "mcp-servers" | "change-mcp-servers" | "check-mcp-server" | "preview-mcp-servers" | "import-mcp-servers" => {
            match ClientRequest::deserialize(value) {
                Ok(
                    request @ (ClientRequest::McpServers
                    | ClientRequest::PreviewMcpServers
                    | ClientRequest::ImportMcpServers(_)
                    | ClientRequest::ChangeMcpServers(_)
                    | ClientRequest::CheckMcpServer { .. }),
                ) => request,
                _ => return refused("Check the MCP server name, command or address and variables."),
            }
        }
        "agent-home" => match serde_json::from_value::<ClientRequest>(value.clone()) {
            Ok(request @ ClientRequest::AgentHome(_)) => request,
            _ => return refused("Check the definition path, scope and action."),
        },
        "guidance" => match serde_json::from_value::<ClientRequest>(value.clone()) {
            Ok(request @ ClientRequest::Guidance(_)) => request,
            _ => return refused("Choose one thread or project to inspect."),
        },
        "capability-status" => ClientRequest::CapabilityStatus,
        "thread-image-status" => ClientRequest::ThreadImageStatus { thread: thread(value)? },
        "project-capability-status" | "set-project-capabilities" => {
            match serde_json::from_value::<ClientRequest>(value.clone()) {
                Ok(
                    request
                    @ (ClientRequest::ProjectCapabilityStatus(_) | ClientRequest::SetProjectCapabilities { .. }),
                ) => request,
                _ => return refused("Invalid project capability settings."),
            }
        }
        "add-provider" | "update-provider" => {
            let provider = match value.get("provider").map(|raw| serde_json::from_value(raw.clone())) {
                Some(Ok(provider)) => provider,
                Some(Err(e)) => return refused(&format!("Invalid Provider: {e}")),
                None => return refused("Expected a provider object."),
            };
            if op == "update-provider" {
                if value.get("api_key").is_some() {
                    return refused("Use set-provider-secret to replace a Provider's API key.");
                }
                ClientRequest::UpdateProvider {
                    expected: expected_provider(value)?,
                    provider,
                }
            } else {
                let api_key = match value.get("api_key") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(key)) => Some(SecretValue::new(key.as_str())),
                    Some(_) => return refused("Expected api_key to be a string."),
                };
                ClientRequest::AddProvider { provider, api_key }
            }
        }
        "remove-provider" => ClientRequest::RemoveProvider {
            expected: expected_provider(value)?,
            id: instance_id(value)?,
        },
        "set-provider-secret" => {
            let Some(provider) = non_empty(value, "provider") else {
                return refused("Expected a non-empty string provider field.");
            };
            let Some(secret) = value.get("value").and_then(Value::as_str) else {
                return refused("Expected a string value field.");
            };
            ClientRequest::SetProviderSecret {
                expected: expected_provider(value)?,
                provider: provider.to_string(),
                value: SecretValue::new(secret),
            }
        }
        "remove-provider-secret" => {
            let Some(provider) = non_empty(value, "provider") else {
                return refused("Expected a non-empty string provider field.");
            };
            ClientRequest::RemoveProviderSecret {
                expected: expected_provider(value)?,
                provider: provider.to_string(),
            }
        }
        "set-capabilities" => {
            let Some(raw) = value.get("capabilities") else {
                return refused("Expected a capabilities object.");
            };
            match serde_json::from_value(raw.clone()) {
                Ok(capabilities) => ClientRequest::SetCapabilities { capabilities },
                Err(e) => return refused(&format!("Invalid capabilities settings: {e}")),
            }
        }
        "list" => {
            for field in ["watch", "archived"] {
                if value.get(field).is_some_and(|v| !v.is_boolean()) {
                    return refused("Expected watch and archived to be booleans.");
                }
            }
            ClientRequest::List {
                watch: value.get("watch").and_then(Value::as_bool).unwrap_or(false),
                archived: value.get("archived").and_then(Value::as_bool).unwrap_or(false),
            }
        }
        "resume" => ClientRequest::Resume {
            thread: thread(value)?,
            conversation: optional_filled(value, "conversation", "Expected the project ID for the conversation.")?,
        },
        "search-history" => {
            let Ok(ClientRequest::SearchHistory(query)) = serde_json::from_value(value.clone()) else {
                return refused("Enter text to find in saved messages.");
            };
            if query.text.len() > crowbar_protocol::lever::HistoryQuery::MAX_BYTES
                || query.project.as_ref().is_some_and(|id| id.is_empty() || id.len() > 256)
                || query.cursor.is_some_and(|cursor| cursor.record <= 0)
            {
                return refused("Check the project and search text.");
            }
            ClientRequest::SearchHistory(query)
        }
        "open-history" => {
            let Ok(ClientRequest::OpenHistory { request, link }) = serde_json::from_value(value.clone()) else {
                return refused("Choose a thread or message.");
            };
            if link.thread.is_empty()
                || link.project.as_ref().is_some_and(|id| id.is_empty() || id.len() > 256)
                || link.position.is_some() != link.point.is_some()
                || link.position.as_ref().is_some_and(|position| {
                    position.text.is_empty()
                        || position.text.len() > 4 * crowbar_protocol::lever::HistoryQuery::MAX_BYTES
                        || i64::try_from(position.offset).is_err()
                })
                || link
                    .point
                    .is_some_and(|point| point.turn == 0 || i64::try_from(point.turn).is_err())
            {
                return refused("Choose a thread or message.");
            }
            ClientRequest::OpenHistory { request, link }
        }
        "inspect-activity" => {
            use crowbar_protocol::lever::ActivityAction;
            let Ok(ClientRequest::InspectActivity { request, query }) = serde_json::from_value(value.clone()) else {
                return refused("Check the Activity request.");
            };
            let valid = match &query {
                ActivityAction::Read => true,
                ActivityAction::Preview { thread } => crate::project::copies::valid_id(thread),
                ActivityAction::Stop { thread, preview } => {
                    crate::project::copies::valid_id(thread)
                        && preview.len() == 64
                        && preview.bytes().all(|b| b.is_ascii_hexdigit())
                }
            };
            if !valid || value.as_object().is_none_or(|fields| fields.len() != 3) {
                return refused("Check the thread and its Stop preview.");
            }
            ClientRequest::InspectActivity { request, query }
        }
        "decisions" | "open-decision" => {
            use crowbar_protocol::lever::{DECISION_VERSION, DecisionTarget, StartNeed};
            let valid = crate::project::copies::valid_id;
            let number = |n: u64| (1..=i64::MAX as u64).contains(&n);
            let Some(fields) = value.as_object() else {
                return refused("Check the decision request.");
            };
            match serde_json::from_value(value.clone()) {
                Ok(ClientRequest::Decisions { version }) if version == DECISION_VERSION && fields.len() == 2 => {
                    ClientRequest::Decisions { version }
                }
                Ok(ClientRequest::OpenDecision { version, link })
                    if version == DECISION_VERSION
                        && fields.len() == 3
                        && valid(&link.thread)
                        && number(link.turn)
                        && match &link.target {
                            DecisionTarget::Recovery { group, revision }
                            | DecisionTarget::Review { group, revision } => valid(group) && number(*revision),
                            DecisionTarget::Start { group, task, need } => {
                                valid(group) && valid(task) && !matches!(need, StartNeed::Other(_))
                            }
                            _ => false,
                        } =>
                {
                    ClientRequest::OpenDecision { version, link }
                }
                _ => return refused("Check the decision and its version."),
            }
        }
        "open-request" => {
            let Ok(ClientRequest::OpenRequest { link }) = serde_json::from_value(value.clone()) else {
                return refused("Choose a waiting request.");
            };
            if link.thread.is_empty() || link.turn == 0 || link.request.is_empty() {
                return refused("Choose a waiting request.");
            }
            ClientRequest::OpenRequest { link }
        }
        "ask-side" => {
            let Ok(ClientRequest::AskSide(request)) = serde_json::from_value(value.clone()) else {
                return refused("Ask in Side with a source and text only.");
            };
            draft_key(&value["draft_key"])?;
            if request.text.trim().is_empty() || request.source.thread.is_empty() {
                return refused("Choose a parent and enter a question for Side.");
            }
            ClientRequest::AskSide(request)
        }
        "side-parent" => ClientRequest::SideParent { thread: thread(value)? },
        "promote-side" => {
            let Some(parent) =
                filled(value, "parent").filter(|_| value.as_object().is_some_and(|fields| fields.len() == 3))
            else {
                return refused("Confirm the Side thread and its parent.");
            };
            ClientRequest::PromoteSide {
                thread: thread(value)?,
                parent: parent.into(),
            }
        }
        "task-parent" => ClientRequest::TaskParent { thread: thread(value)? },
        "recover-tasks" => {
            let Ok(ClientRequest::RecoverTasks(request)) = serde_json::from_value(value.clone()) else {
                return refused("Choose an assignment or group and how to continue.");
            };
            if request.thread.trim().is_empty()
                || request.group.trim().is_empty()
                || !(1..=i64::MAX as u64).contains(&request.revision)
                || request.action.task().is_some_and(|task| task.trim().is_empty())
            {
                return refused("Choose the current version of a group in its parent thread.");
            }
            ClientRequest::RecoverTasks(request)
        }
        "promote" => {
            let Some(task) =
                filled(value, "task").filter(|_| value.as_object().is_some_and(|fields| fields.len() == 3))
            else {
                return refused("Confirm the child thread and its current task.");
            };
            ClientRequest::Promote {
                thread: thread(value)?,
                task: task.into(),
            }
        }
        "task-evidence" => ClientRequest::TaskEvidence { thread: thread(value)? },
        "recheck" => {
            let (Some(task), Some(text)) = (filled(value, "task"), filled(value, "text")) else {
                return refused("A recheck needs a task and a message.");
            };
            if value.as_object().is_none_or(|fields| {
                fields.keys().any(|name| {
                    !matches!(
                        name.as_str(),
                        "op" | "thread" | "task" | "text" | "has_quotes" | "request"
                    )
                })
            }) {
                return refused("Send text only for a recheck.");
            }
            ClientRequest::Recheck {
                thread: thread(value)?,
                task: task.into(),
                text: text.into(),
                has_quotes: optional_bool(value, "has_quotes", "Expected has_quotes to be true or false.")?,
                request: request_key(value)?,
            }
        }
        "tasks" => ClientRequest::Tasks {
            thread: thread(value)?,
            before: match value.get("before") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_i64() {
                    Some(n) if n > 0 => Some(n as u64),
                    _ => return refused("Expected a positive task history cursor."),
                },
            },
            watch: optional_bool(value, "watch", "Expected watch to be a boolean.")?,
        },
        "read-turns" => {
            let thread = thread(value)?;
            let Some(before) = value.get("before").and_then(Value::as_u64) else {
                return refused("Expected before to be a turn number.");
            };
            ClientRequest::ReadTurns { thread, before }
        }
        "read-changes" => {
            let Some(turn) = value.get("turn").and_then(Value::as_i64).filter(|&turn| turn > 0) else {
                return refused("Expected a positive turn number.");
            };
            let file = match value.get("file") {
                None | Some(Value::Null) => None,
                Some(index) => match index.as_u64().and_then(|n| u32::try_from(n).ok()) {
                    Some(n) => Some(n),
                    None => return refused("Expected a file number."),
                },
            };
            ClientRequest::ReadChanges {
                thread: thread(value)?,
                turn: turn as u64,
                file,
            }
        }
        "read-text" => read_text(value)?,
        "fork-thread" => {
            let Ok(request) = serde_json::from_value(value.clone()) else {
                return refused("Check the source thread, message and fork key.");
            };
            request
        }
        "resolve-draft" => ClientRequest::ResolveDraft {
            key: draft_key(&value["key"])?,
        },
        "send" => {
            let key = request_key(value)?;
            let project = optional_filled(value, "conversation", "Expected the project ID for the conversation.")?;
            let mut request = ClientRequest::from(send(value, project.as_deref())?);
            if let ClientRequest::Send {
                request,
                conversation,
                goal,
                thread,
                retry,
                draft_key,
                expected_mode,
                workspace,
                ..
            } = &mut request
            {
                if let Some(raw) = value.get("goal") {
                    let Ok(work) = serde_json::from_value::<crowbar_protocol::lever::GoalWork>(raw.clone()) else {
                        return refused("Choose one goal and its current revision.");
                    };
                    if !crate::project::copies::valid_id(&work.goal)
                        || !(1..=i64::MAX as u64).contains(&work.expected_revision)
                        || project.is_none()
                        || thread.is_none()
                        || draft_key.is_none()
                        || expected_mode.is_none()
                        || workspace.is_none()
                        || retry.is_some()
                    {
                        return refused(
                            "Send goal work in its conversation with the current revision, access, folder and message key.",
                        );
                    }
                    *goal = Some(Box::new(work));
                }
                *conversation = project;
                *request = key;
            }
            request
        }
        "stop-subagent" | "steer-subagent" => {
            let steer = op == "steer-subagent";
            let Some(subagent) = filled(value, "subagent")
                .filter(|_| value.as_object().is_some_and(|v| v.len() == if steer { 5 } else { 4 }))
            else {
                return refused("Choose one working subagent and its thread.");
            };
            let Some(run) = value["run"].as_u64().filter(|n| *n != 0) else {
                return refused("Choose the subagent’s current run.");
            };
            let thread = thread(value)?;
            if steer {
                let Some(text) = filled(value, "text").filter(|text| text.len() <= 65536 && !text.contains('\0'))
                else {
                    return refused("Write a message of up to 64 KiB for this subagent.");
                };
                ClientRequest::SteerSubagent {
                    thread,
                    subagent: subagent.into(),
                    run,
                    text: text.into(),
                }
            } else {
                ClientRequest::StopSubagent {
                    thread,
                    subagent: subagent.into(),
                    run,
                }
            }
        }
        "stop-command" => {
            let Some(act) = filled(value, "act").filter(|_| value.as_object().is_some_and(|v| v.len() == 3)) else {
                return refused("Choose one running command and its thread.");
            };
            ClientRequest::StopCommand {
                thread: thread(value)?,
                act: act.into(),
            }
        }
        "withdraw-task" => {
            let Some(task) = filled(value, "task").filter(|_| value.as_object().is_some_and(|v| v.len() == 3)) else {
                return refused("Choose one waiting task and its parent thread.");
            };
            ClientRequest::WithdrawTask {
                thread: thread(value)?,
                task: task.into(),
            }
        }
        "stop-group" => {
            let Some(group) = filled(value, "group").filter(|_| value.as_object().is_some_and(|v| v.len() == 3)) else {
                return refused("Choose one group ID and its parent thread.");
            };
            ClientRequest::StopGroup {
                thread: thread(value)?,
                group: group.into(),
            }
        }
        "stop" => ClientRequest::Stop {
            thread: thread(value)?,
            turn: match value.get("turn") {
                None | Some(Value::Null) => None,
                Some(turn) => match turn.as_u64() {
                    Some(turn) => Some(turn),
                    None => return refused("Expected turn to be a number or null."),
                },
            },
        },
        "answer" => answer(value)?,
        "answer-secret" => {
            let thread = thread(value)?;
            let Some(request) = non_empty(value, "request") else {
                return refused("Expected a non-empty string request field.");
            };
            let values = match value.get("values") {
                Some(Value::Null) => None,
                Some(Value::Object(fields)) if fields.len() <= crowbar_protocol::lever::MAX_SECRET_FIELDS => {
                    let mut values = BTreeMap::new();
                    for (key, field) in fields {
                        let Some(text) = field
                            .as_str()
                            .filter(|v| crowbar_protocol::lever::valid_secret_field(v))
                        else {
                            return refused("Use one line of at most 8192 bytes per field.");
                        };
                        values.insert(key.clone(), SecretValue::new(text));
                    }
                    Some(values)
                }
                _ => return refused("Provide the fields or decline the request."),
            };
            ClientRequest::AnswerSecret {
                thread,
                request: request.to_owned(),
                values,
            }
        }
        "answer-share" => {
            let thread = thread(value)?;
            let Some(request) = non_empty(value, "request") else {
                return refused("Expected a non-empty string request field.");
            };
            let Some(answer) = value.get("answer").and_then(Value::as_str) else {
                return Err(Box::new(error_outcome_for_request(
                    ErrorCode::InvalidRequest,
                    "Expected a string answer field.",
                    request,
                )));
            };
            ClientRequest::AnswerShare {
                thread,
                request: request.to_string(),
                answer: answer.to_string(),
            }
        }
        "unqueue" => {
            let (Some(thread), Some(queued)) = (non_empty(value, "thread"), non_empty(value, "queued")) else {
                return refused("Expected non-empty string thread and queued fields.");
            };
            ClientRequest::Unqueue {
                thread: thread.to_string(),
                queued: queued.to_string(),
            }
        }
        "archive" => ClientRequest::Archive {
            thread: listed_thread(value)?,
            archived: value.get("archived").and_then(Value::as_bool),
        },
        "finish-thread" => {
            let thread = listed_thread(value)?;
            let (Some(turns), Some(finished)) = (value["turns"].as_u64(), value["finished"].as_bool()) else {
                return refused("Check the thread’s turn count and finished state.");
            };
            ClientRequest::FinishThread {
                thread,
                turns,
                finished,
            }
        }
        "delete" => ClientRequest::Delete {
            thread: listed_thread(value)?,
            reviewed_archive: value["reviewed_archive"] == true,
        },
        "answer-closing" => {
            let thread = listed_thread(value)?;
            let Some(end) = value["end"].as_bool() else {
                return refused("Say whether to end the windows that are still open.");
            };
            let Some(revision) = value["revision"].as_str() else {
                return refused("Give the revision of the wait that is answered.");
            };
            ClientRequest::AnswerClosing {
                thread,
                revision: revision.into(),
                end,
            }
        }
        "rename" => {
            let thread = listed_thread(value)?;
            let Some(title) = value.get("title").and_then(Value::as_str) else {
                return refused("Expected a string title field.");
            };
            ClientRequest::Rename {
                thread,
                title: title.to_string(),
            }
        }
        "regenerate-title" => ClientRequest::RegenerateTitle {
            thread: listed_thread(value)?,
        },
        "mark-unread" => ClientRequest::MarkUnread {
            thread: listed_thread(value)?,
        },
        "drawer-thread" => ClientRequest::DrawerThread {
            thread: if value.get("thread") == Some(&Value::Null) {
                None
            } else {
                Some(listed_thread(value)?)
            },
        },
        "seen" => ClientRequest::Seen {
            thread: listed_thread(value)?,
        },
        "transcript" => ClientRequest::Transcript {
            thread: listed_thread(value)?,
        },
        "open-generated-image" => {
            let Ok(ClientRequest::OpenGeneratedImage(request)) = serde_json::from_value(value.clone()) else {
                return refused("Choose a generated image and an app.");
            };
            if !crate::attachments::is_plain_thread_id(&request.thread)
                || !crate::attachments::is_plain_attachment_id(&request.id)
            {
                return refused("Invalid thread or generated image ID.");
            }
            ClientRequest::OpenGeneratedImage(request)
        }
        "read-viewed-image" | "open-viewed-image" => {
            let Ok(request) = serde_json::from_value(value.clone()) else {
                return refused("Choose a picture the Agent looked at.");
            };
            if let ClientRequest::ReadViewedImage(named) | ClientRequest::OpenViewedImage(named) = &request
                && (!crate::attachments::is_plain_thread_id(&named.thread)
                    || !crate::attachments::is_plain_attachment_id(&named.id))
            {
                return refused("Invalid thread or picture ID.");
            }
            request
        }
        "open-video" => {
            let Ok(ClientRequest::OpenVideo(request)) = serde_json::from_value(value.clone()) else {
                return refused("Choose a video from a reply.");
            };
            if !crate::attachments::is_plain_thread_id(&request.thread)
                || !crate::attachments::is_plain_attachment_id(&request.id)
            {
                return refused("Invalid thread or video ID.");
            }
            ClientRequest::OpenVideo(request)
        }
        "read-attachment" => {
            let Some(thread) = non_empty(value, "thread") else {
                return refused("read-attachment requires a thread ID.");
            };
            let Some(id) = non_empty(value, "id") else {
                return refused("read-attachment requires an attachment ID.");
            };
            ClientRequest::ReadAttachment {
                thread: thread.to_string(),
                id: id.to_string(),
            }
        }
        "list-projects" | "update-project" | "run-project-script" | "cancel-project-script" => {
            if !crate::mcp::valid_project_arguments(value) {
                return refused("Omit project options you have not chosen.");
            }
            match serde_json::from_value(value.clone()) {
                Ok(request) => request,
                Err(_) => return refused("Check the project choices and action definitions."),
            }
        }
        "project-goals" | "change-goal" | "open-goal-source" => {
            if value["version"].as_u64() != Some(crowbar_protocol::lever::GOAL_VERSION.into()) {
                return refused("Check the version of the goal request.");
            }
            if op == "change-goal" {
                operation_key(&value["key"], "Expected a goal key of 32 hexadecimal digits.")?;
            } else if op == "project-goals" {
                request_key(value)?;
            }
            let valid = |name: &str| {
                value
                    .get(name)
                    .and_then(Value::as_str)
                    .is_some_and(crate::project::copies::valid_id)
            };
            if !valid("project") || !valid("thread") {
                return refused("Choose a project conversation.");
            }
            let number = |n: u64| (1..=i64::MAX as u64).contains(&n);
            match serde_json::from_value(value.clone()) {
                Ok(ClientRequest::OpenGoalSource(query))
                    if valid("goal")
                        && number(query.revision)
                        && number(query.link.turn)
                        && crate::project::copies::valid_id(&query.link.thread) =>
                {
                    ClientRequest::OpenGoalSource(query)
                }
                Ok(ClientRequest::ProjectGoals(query))
                    if query.after.is_none_or(number)
                        && query.source_turn.is_none_or(number)
                        && query.goal.as_deref().is_none_or(crate::project::copies::valid_id) =>
                {
                    ClientRequest::ProjectGoals(query)
                }
                Ok(ClientRequest::ChangeGoal(request)) => {
                    use crowbar_protocol::lever::GoalChange;
                    let valid = match &request.change {
                        GoalChange::Add { turn, .. } => number(*turn),
                        GoalChange::Edit {
                            goal,
                            expected_revision,
                            ..
                        }
                        | GoalChange::Correct {
                            goal,
                            expected_revision,
                            ..
                        }
                        | GoalChange::Finish {
                            goal,
                            expected_revision,
                        }
                        | GoalChange::Reopen {
                            goal,
                            expected_revision,
                        }
                        | GoalChange::Stop {
                            goal,
                            expected_revision,
                        }
                        | GoalChange::Resume {
                            goal,
                            expected_revision,
                        } => crate::project::copies::valid_id(goal) && number(*expected_revision),
                    };
                    if !valid {
                        return refused("Choose a message or the current revision of a goal.");
                    }
                    ClientRequest::ChangeGoal(request)
                }
                _ => return refused("Check the goal, its source and its revision."),
            }
        }
        "project-notes" | "keep-note" | "forget-note" => match serde_json::from_value(value.clone()) {
            Ok(request) => request,
            Err(_) => return refused("Check the project, the note and its revision."),
        },
        "versions" => {
            let Ok(ClientRequest::Versions(request)) = serde_json::from_value(value.clone()) else {
                return refused("Give a thread and an alternatives group.");
            };
            if request.thread.is_empty()
                || request.thread.len() > 128
                || request.group.is_empty()
                || request.group.len() > 128
                || value.get("review").is_some() != request.selected.is_some()
                || value.get("selected").is_some() != request.review.is_some()
                || request
                    .review
                    .as_ref()
                    .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
                || request.selected.as_ref().is_some_and(|tasks| {
                    tasks.len() > crowbar_protocol::lever::MAX_ACTIVE_DELEGATES
                        || tasks
                            .iter()
                            .enumerate()
                            .any(|(i, task)| task.is_empty() || task.len() > 128 || tasks[..i].contains(task))
                })
            {
                return refused(
                    "To choose versions, give the review and each chosen task once. Give an empty list to clear your choice.",
                );
            }
            ClientRequest::Versions(request)
        }
        "create-project-copy"
        | "project-copies"
        | "integrate-copies"
        | "copy-storage"
        | "set-copy-retention"
        | "review-copies"
        | "remove-copies"
        | "check-work-folder"
        | "cancel-project-copy"
        | "choose-fork-copy" => {
            let Ok(request) = serde_json::from_value(value.clone()) else {
                return refused("Check the project, key and copy choices.");
            };
            request
        }
        "preview-recovery-point" | "restore-recovery-point" => {
            let Ok(request) = serde_json::from_value(value.clone()) else {
                return refused("Check the thread, turn, preview and files.");
            };
            request
        }
        "set-project-start" => match serde_json::from_value(value.clone()) {
            Ok(request) => request,
            Err(_) => return refused("Check the project, its current choices and the new starting choices."),
        },
        "projects"
        | "open-project"
        | "remove-project"
        | "preview-project-archive"
        | "archive-project"
        | "restore-project"
        | "add-project-folder"
        | "choose-project"
        | "move-to-project"
        | "recover-project-folder" => {
            if op == "choose-project" && value.get("project").is_none() {
                return refused("Choose a project or explicitly choose No project.");
            }
            match serde_json::from_value(value.clone()) {
                Ok(request) => request,
                Err(_) => return refused("Check the project, folder and thread."),
            }
        }
        "make-project" => {
            let Some(thread) = non_empty(value, "thread") else {
                return refused("make-project requires a thread ID.");
            };
            let text = |field: &str| value.get(field).and_then(Value::as_str);
            if value.get("name").is_some() && text("name").is_none() {
                return refused("name must be a string.");
            }
            for (field, message) in [
                ("place", "place must be a string or null."),
                ("path", "path must be a string or null."),
            ] {
                if value.get(field).is_some_and(|v| !v.is_null()) && text(field).is_none() {
                    return refused(message);
                }
            }
            ClientRequest::MakeProject {
                thread: thread.to_string(),
                name: text("name").map(str::to_string),
                place: text("place").map(str::to_string),
                path: text("path").map(str::to_string),
            }
        }
        "list-dirs" => {
            let path = value.get("path").and_then(Value::as_str);
            if value.get("path").is_some_and(|v| !v.is_null()) && path.is_none() {
                return refused("path must be a string or null.");
            }
            let exact = optional_bool(value, "exact", "Expected exact to be a boolean.")?;
            if exact && path.is_none() {
                return refused("An exact listing needs a folder path.");
            }
            ClientRequest::ListDirs {
                path: path.map(str::to_string),
                exact,
            }
        }
        "launch-thread" => {
            if !crate::mcp::launch_fields_present(value) {
                return refused("Omit launch options you have not chosen.");
            }
            let Ok(ClientRequest::LaunchThread(launch)) = serde_json::from_value(value.clone()) else {
                return refused("Use only supported launch fields and a single destination.");
            };
            ClientRequest::LaunchThread(launch)
        }
        "delegate" => {
            let mut fields = value.clone();
            if let Some(fields) = fields.as_object_mut() {
                fields.remove("op");
            }
            let request = delegate_request(fields).map_err(Box::new)?;
            if request.assignments.iter().any(|choice| choice.replaces_task.is_some()) {
                return refused("Only the Agent can retry a task by ID. Leave out replaces_task to give new work.");
            }
            validate_group(&request.clone().into()).map_err(Box::new)?;
            ClientRequest::Delegate(request)
        }
        "delegate-targets" => {
            let thread = optional_filled(value, "thread", "Expected thread to be a non-empty string or null.")?;
            let cwd = optional_absolute(value, "cwd")?;
            let project = optional_filled(value, "project", "Expected a project ID or null.")?;
            if project.is_some() && (thread.is_some() || cwd.is_none()) {
                return refused("Give a project and folder for a new thread, or the existing thread alone.");
            }
            let parent_instance = optional_filled(value, "parent_instance", INSTANCE_OR_NULL)?;
            let parent_mode = optional_filled(
                value,
                "parent_mode",
                "Expected parent_mode to be a non-empty string or null.",
            )?;
            if thread.is_none()
                && let Some(mode) = parent_mode.as_deref()
                && !crate::harness::is_mode(mode)
            {
                return Err(Box::new(error_outcome(
                    ErrorCode::InvalidMode,
                    &format!("There is no mode {mode}."),
                )));
            }
            let instance = optional_filled(value, "instance", INSTANCE_OR_NULL)?;
            ClientRequest::DelegateTargets {
                thread,
                project,
                cwd,
                parent_instance,
                parent_mode,
                instance,
            }
        }
        "models" => {
            let refresh = optional_bool(value, "refresh", "Expected refresh to be a boolean.")?;
            let include_hidden = optional_bool(value, "include_hidden", "Expected include_hidden to be a boolean.")?;
            ClientRequest::Models {
                instance: optional_filled(value, "instance", INSTANCE_OR_NULL)?,
                cwd: optional_absolute(value, "cwd")?,
                refresh,
                include_hidden,
            }
        }
        "set-free-models" => {
            let Some(enabled) = value.get("enabled").and_then(Value::as_bool) else {
                return refused("Expected a boolean enabled field.");
            };
            ClientRequest::SetFreeModels {
                instance: optional_filled(value, "instance", INSTANCE_OR_NULL)?,
                enabled,
            }
        }
        "set-model" => {
            let thread = thread(value)?;
            let Some(model) = filled(value, "model") else {
                return refused("Expected a non-empty string model field.");
            };
            ClientRequest::SetModel {
                thread,
                model: model.to_string(),
                instance: optional_filled(value, "instance", INSTANCE_OR_NULL)?,
            }
        }
        "efforts" => {
            let Some(model) = filled(value, "model") else {
                return refused("Expected a non-empty string model field.");
            };
            ClientRequest::Efforts {
                cwd: optional_absolute(value, "cwd")?,
                instance: optional_filled(value, "instance", INSTANCE_OR_NULL)?,
                model: model.to_string(),
            }
        }
        "set-effort" => ClientRequest::SetEffort {
            thread: thread(value)?,
            effort: optional_filled(value, "effort", "Expected effort to be a non-empty string or null.")?,
        },
        "set-switch" => {
            let (Some(switch), Some(on)) = (filled(value, "switch"), value["on"].as_bool()) else {
                return refused("Expected a non-empty string switch field and a boolean on field.");
            };
            ClientRequest::SetSwitch {
                thread: thread(value)?,
                switch: switch.to_string(),
                on,
            }
        }
        "commands" => {
            let thread = match value.get("thread") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                _ => return refused("Expected thread to be a string or null."),
            };
            ClientRequest::Commands {
                thread,
                instance: optional_filled(value, "instance", INSTANCE_OR_NULL)?,
            }
        }
        "set-mode" => {
            let thread = thread(value)?;
            let Some(mode) = value.get("mode").and_then(Value::as_str) else {
                return refused("Expected a string mode field.");
            };
            ClientRequest::SetMode {
                thread,
                mode: mode.to_string(),
            }
        }
        "remember-mode" => {
            let (Some(instance), Some(mode)) = (filled(value, "instance"), filled(value, "mode")) else {
                return refused("Choose a harness instance and a mode.");
            };
            if value.as_object().is_none_or(|fields| {
                fields
                    .keys()
                    .any(|name| !matches!(name.as_str(), "op" | "instance" | "cwd" | "model" | "mode"))
            }) {
                return refused("Only the access choice can be remembered.");
            }
            ClientRequest::RememberMode {
                instance: instance.into(),
                cwd: optional_absolute(value, "cwd")?,
                model: optional_filled(value, "model", "Expected model to be a non-empty string or null.")?,
                mode: mode.into(),
            }
        }
        "set-default-mode" => {
            let Some(mode) = value.get("mode").and_then(Value::as_str) else {
                return refused("Expected a string mode field.");
            };
            ClientRequest::SetDefaultMode { mode: mode.to_string() }
        }
        "add-instance" => {
            let instance = instance(value)?;
            let secrets: BTreeMap<String, SecretValue> = match value.get("secrets") {
                None | Some(Value::Null) => BTreeMap::new(),
                Some(raw) => match serde_json::from_value(raw.clone()) {
                    Ok(secrets) => secrets,
                    Err(_) => return refused("Expected secrets to be an object of strings."),
                },
            };
            ClientRequest::AddInstance { instance, secrets }
        }
        "update-instance" => ClientRequest::UpdateInstance {
            instance: instance(value)?,
        },
        "instance-access" => match ClientRequest::deserialize(value) {
            Ok(request @ ClientRequest::InstanceAccess { .. }) => request,
            _ => return refused("Choose a harness and a valid access setting."),
        },
        "instance-revision" => ClientRequest::InstanceRevision {
            instance: instance(value)?,
        },
        "update-instance-if-unchanged" => {
            let instance = instance(value)?;
            let Some(revision) = non_empty(value, "revision") else {
                return refused("Expected a non-empty string revision field.");
            };
            ClientRequest::UpdateInstanceIfUnchanged {
                instance,
                revision: revision.to_string(),
            }
        }
        "remove-instance" => ClientRequest::RemoveInstance {
            id: instance_id(value)?,
        },
        "reset-instance" => ClientRequest::ResetInstance {
            id: instance_id(value)?,
        },
        "set-instance-secret" => {
            let Some(instance) = non_empty(value, "instance") else {
                return refused("Expected a non-empty string instance field.");
            };
            let Some(name) = value.get("name").and_then(Value::as_str) else {
                return refused("Expected a string name field.");
            };
            if !settings::is_valid_env_name(name) {
                return refused(&format!("Invalid sensitive environment variable name {name:?}."));
            }
            let Some(secret) = value.get("value").and_then(Value::as_str) else {
                return refused("Expected a string value field.");
            };
            ClientRequest::SetInstanceSecret {
                instance: instance.to_string(),
                name: name.to_string(),
                value: SecretValue::new(secret),
            }
        }
        "remove-instance-secret" => {
            let Some(instance) = non_empty(value, "instance") else {
                return refused("Expected a non-empty string instance field.");
            };
            let Some(name) = non_empty(value, "name") else {
                return refused("Expected a non-empty string name field.");
            };
            ClientRequest::RemoveInstanceSecret {
                instance: instance.to_string(),
                name: name.to_string(),
            }
        }
        "check-instances" => ClientRequest::CheckInstances {
            id: optional_filled(value, "id", "Expected id to be a non-empty string or null.")?,
        },
        "set-new-thread" => {
            let Some(raw) = value.get("new_thread") else {
                return refused("Expected a new_thread object.");
            };
            match serde_json::from_value::<NewThreadStart>(raw.clone()) {
                Ok(new_thread) => ClientRequest::SetNewThread { new_thread },
                Err(e) => return refused(&format!("Invalid new_thread settings: {e}")),
            }
        }
        "set-last-pick" => {
            let Some(raw) = value.get("last_pick") else {
                return refused("Expected a last_pick object.");
            };
            match serde_json::from_value::<LastPick>(raw.clone()) {
                Ok(last_pick) => ClientRequest::SetLastPick { last_pick },
                Err(e) => return refused(&format!("Invalid last_pick: {e}")),
            }
        }
        "set-delegation" | "set-project-delegation" => match serde_json::from_value::<ClientRequest>(value.clone()) {
            Ok(request @ (ClientRequest::SetDelegation { .. } | ClientRequest::SetProjectDelegation { .. })) => request,
            _ => return refused("Expected current and proposed delegation settings."),
        },
        "set-title-model" => {
            let Some(raw) = value.get("titles") else {
                return refused("Expected a titles object.");
            };
            match serde_json::from_value::<TitleModel>(raw.clone()) {
                Ok(titles) => ClientRequest::SetTitleModel { titles },
                Err(e) => return refused(&format!("Invalid titles settings: {e}")),
            }
        }
        "generate-image" => match serde_json::from_value::<ClientRequest>(value.clone()) {
            Ok(request @ ClientRequest::GenerateImage(_)) => request,
            Err(e) => return refused(&format!("Invalid generate-image request: {e}")),
            _ => return refused("Invalid generate-image request."),
        },
        "cancel-capability" => match serde_json::from_value::<ClientRequest>(value.clone()) {
            Ok(request @ ClientRequest::CancelCapability(_)) => request,
            Err(e) => return refused(&format!("Invalid cancel-capability request: {e}")),
            _ => return refused("Invalid cancel-capability request."),
        },
        "waits" => {
            let thread = match value.get("thread") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                Some(_) => return refused("Expected thread to be a thread ID."),
            };
            ClientRequest::Waits {
                thread,
                watch: optional_bool(value, "watch", "Expected watch to be a boolean.")?,
            }
        }
        "end-wait" => match non_empty(value, "wait") {
            Some(wait) => ClientRequest::EndWait { wait: wait.to_string() },
            None => return refused("Expected a non-empty string wait field."),
        },
        "notified" => match value.get("app").and_then(Value::as_str) {
            Some(app) => ClientRequest::Notified { app: app.to_string() },
            None => return refused("Expected a string app field."),
        },
        "terminal-text" => {
            let Some(scope) = value.get("scope").and_then(Value::as_str).filter(|s| {
                matches!(
                    *s,
                    crate::terminal_pipe::SCOPE_VISIBLE | crate::terminal_pipe::SCOPE_SCROLLBACK
                )
            }) else {
                return refused("terminal-text requires scope 'visible' or 'scrollback'.");
            };
            let Some(text) = value.get("text").and_then(Value::as_str) else {
                return refused("terminal-text requires a string text field.");
            };
            let truncated = match value.get("truncated") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                _ => return refused("terminal-text truncated must be a boolean."),
            };
            let total_bytes = match value.get("total_bytes") {
                None | Some(Value::Null) => None,
                Some(total) => match total.as_u64() {
                    Some(total) => Some(total),
                    None => return refused("terminal-text total_bytes must be an integer."),
                },
            };
            ClientRequest::TerminalText {
                scope: scope.to_string(),
                text: text.to_string(),
                truncated,
                total_bytes,
            }
        }
        "mcp-list-tools" => ClientRequest::McpListTools {
            auth: value.get("auth").and_then(Value::as_str).unwrap_or("").to_string(),
        },
        "mcp-call" => ClientRequest::McpCall {
            auth: value.get("auth").and_then(Value::as_str).unwrap_or("").to_string(),
            session: value.get("session").and_then(Value::as_str).unwrap_or("").to_string(),
            meta_session: non_empty(value, "meta_session").map(str::to_string),
            tool: value.get("tool").and_then(Value::as_str).unwrap_or("").to_string(),
            arguments: value.get("arguments").cloned().unwrap_or(Value::Null),
        },
        _ => {
            return Err(Box::new(error_outcome(
                ErrorCode::Unsupported,
                "This request is not supported.",
            )));
        }
    })
}

fn instance(value: &Value) -> Decoded<HarnessInstanceConfig> {
    let Some(raw) = value.get("instance") else {
        return refused("Expected an instance object.");
    };
    match serde_json::from_value(raw.clone()) {
        Ok(instance) => Ok(instance),
        Err(e) => refused(&format!("Invalid harness instance: {e}")),
    }
}

fn instance_id(value: &Value) -> Decoded<String> {
    match non_empty(value, "id") {
        Some(id) => Ok(id.to_string()),
        None => refused("Expected a non-empty string id field."),
    }
}

fn answer(value: &Value) -> Decoded<ClientRequest> {
    let thread = thread(value)?;
    let Some(request) = non_empty(value, "request") else {
        return refused("Expected a non-empty string request field.");
    };
    let Some(answer) = value.get("answer").and_then(Value::as_str) else {
        return refused("Expected a string answer field.");
    };
    let responses = match value.get("responses") {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => {
            let mut parsed = BTreeMap::new();
            for (id, response) in map {
                let Some(response) = response.as_str() else {
                    return refused("Expected question responses to be strings.");
                };
                if id.is_empty() || response.contains('\0') {
                    return refused("Invalid question response.");
                }
                parsed.insert(id.clone(), response.to_string());
            }
            Some(parsed)
        }
        Some(_) => return refused("Expected responses to be an object mapping question IDs to answers."),
    };
    Ok(ClientRequest::Answer {
        thread,
        request: request.to_string(),
        answer: answer.to_string(),
        responses,
    })
}

fn operation_key(value: &Value, message: &str) -> Decoded<String> {
    match value.as_str() {
        Some(key) if key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(key.to_owned()),
        _ => refused(message),
    }
}

pub(super) fn draft_key(value: &Value) -> Decoded<String> {
    operation_key(value, "Expected a draft key of 32 hexadecimal digits.")
}

fn send_retry(value: &Value, continuing: bool) -> Decoded<Option<SendRetry>> {
    let Some(raw) = value.get("retry").filter(|raw| !raw.is_null()) else {
        return Ok(None);
    };
    let Ok(retry) = serde_json::from_value::<SendRetry>(raw.clone()) else {
        return refused("Name the turn whose message to send again.");
    };
    if retry.move_to.is_some() && retry.at.is_some() {
        return refused("Choose a harness now or the current harness at its reset time.");
    }
    let says_nothing = |field: &Value| match field {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(list) => list.is_empty(),
        _ => false,
    };
    let changed = value.as_object().into_iter().flatten().find(|(name, field)| {
        if continuing && name.as_str() == "workspace" {
            return false;
        }
        !matches!(
            name.as_str(),
            "op" | "thread" | "retry" | "conversation" | "request" | "expected_mode"
        ) && !says_nothing(field)
    });
    if let Some((name, _)) = changed {
        return refused(&format!(
            "Retry sends the message as it was, so it cannot carry `{name}`."
        ));
    }
    Ok(Some(retry))
}

fn expected_workspace(raw: &Value) -> Decoded<LaunchWorkspace> {
    let path = |folder: &str| Path::new(folder).is_absolute() && !folder.contains(char::is_control);
    if let Ok(workspace) = serde_json::from_value::<LaunchWorkspace>(raw.clone()) {
        match &workspace {
            LaunchWorkspace::Root { folder: Some(folder) } if path(folder) => return Ok(workspace),
            LaunchWorkspace::ExistingCopy {
                id: Some(id),
                path: Some(folder),
            } if crate::project::copies::valid_id(id) && path(folder) => return Ok(workspace),
            _ => {}
        }
    }
    refused("Include the displayed working folder or the copy ID and its working path.")
}

fn send(value: &Value, conversation: Option<&str>) -> Decoded<SendRequest> {
    let continuing = conversation.is_some() && filled(value, "thread").is_some();
    let retry = send_retry(value, continuing)?;
    let images = send_images(value)?;
    let documents = send_documents(value)?;
    let secrets = send_secrets(value, &images, &documents)?;
    let delegate = send_delegate(value)?.map(Box::new);
    let text = match value.get("text").and_then(Value::as_str) {
        text if retry.is_some() => text.unwrap_or_default(),
        Some(s)
            if !s.trim().is_empty()
                || (delegate.is_none() && (!images.is_empty() || !documents.is_empty() || !secrets.is_empty())) =>
        {
            s
        }
        Some(_) if delegate.is_some() => {
            return refused("Write a message describing what to delegate.");
        }
        _ => return refused("Expected a non-empty string text field."),
    };
    let thread = match value.get("thread") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => return refused("Expected thread to be a string or null."),
    };
    let cwd = optional_absolute(value, "cwd")?;
    let project = optional_filled(value, "project", "Expected a project ID or null.")?;
    if project.is_some() && (thread.is_some() || cwd.is_none()) {
        return refused("Choose a project and its folder only on a new thread.");
    }
    let instance = optional_filled(value, "instance", INSTANCE_OR_NULL)?;
    let model = optional_filled(value, "model", "Expected model to be a non-empty string or null.")?;
    let mode = match value.get("mode") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if !crate::harness::is_mode(s) {
                return Err(Box::new(error_outcome(
                    ErrorCode::InvalidMode,
                    &format!("There is no mode {s}."),
                )));
            }
            Some(s.clone())
        }
        _ => return refused("Expected mode to be a string or null."),
    };
    let effort = optional_filled(value, "effort", "Expected effort to be a non-empty string or null.")?;
    let switches = switches(value.get("switches"))?;
    let shares = send_shares(value)?;
    let draft_key = value
        .get("draft_key")
        .filter(|v| !v.is_null())
        .map(|key| match key.as_str() {
            Some(key)
                if conversation.is_some()
                    && !key.trim().is_empty()
                    && key.len() <= MAX_REQUEST_KEY_BYTES
                    && !key.contains(char::is_control) =>
            {
                Ok(key.to_owned())
            }
            _ => draft_key(key),
        })
        .transpose()?;
    if let Some(id) = conversation {
        if thread.is_none() && (project.as_deref() != Some(id) || draft_key.is_none()) {
            return refused("Start the project conversation with its project ID, folder and message key.");
        }
        if thread.is_some() && cwd.is_some() {
            return refused("An existing conversation keeps its working folder.");
        }
    } else if draft_key.is_some() && thread.is_some() {
        return refused("Use a draft key only for the first message.");
    }
    let workspace = match value.get("workspace") {
        Some(raw) if continuing => Some(expected_workspace(raw)?),
        None | Some(Value::Null) => None,
        Some(raw) if project.is_some() => match serde_json::from_value(raw.clone()) {
            Ok(LaunchWorkspace::SystemCopy {}) => {
                return refused("Only a fresh delegate can work in a system copy.");
            }
            Ok(LaunchWorkspace::Copy(_)) => {
                return refused("Prepare the copy with create-project-copy, then send the message there.");
            }
            Ok(LaunchWorkspace::ExistingCopy { .. }) if draft_key.is_none() => {
                return refused("Start in a copy with a draft key, or use launch-thread.");
            }
            Ok(workspace) => Some(workspace),
            Err(_) => return refused("Choose the project folder or one of its copies."),
        },
        Some(_) => return refused("Choose where to work only on a first message in a project."),
    };
    let expected_mode = optional_filled(value, "expected_mode", "Expected an access mode or null.")?;
    if let Some(mode) = &expected_mode {
        let receipt_only = mode == CHOOSE_ACCESS && thread.is_some() && draft_key.is_some();
        if conversation.is_none() || !receipt_only && !crate::harness::is_mode(mode) {
            return refused("Check the access shown for the project conversation.");
        }
    }
    let expected_start = match value.get("expected_start") {
        None => None,
        Some(raw) if thread.is_none() && cwd.is_some() => match serde_json::from_value(raw.clone()) {
            Ok(start) => Some(start),
            Err(_) => return refused("Check the expected project preferences."),
        },
        Some(_) => return refused("Check project preferences only for a first message in a folder."),
    };
    Ok(SendRequest {
        linked: None,
        conversation: None,
        queued_id: None,
        sent_by: None,
        expected_mode,
        expected_start,
        catalog_folder: None,
        retry_folders: None,
        draft_key,
        recheck: None,
        project: project.map(crate::store::ThreadProject::Chosen),
        thread,
        retry,
        origin: None,
        text: text.to_string(),
        has_quotes: optional_bool(value, "has_quotes", "Expected has_quotes to be true or false.")?,
        cwd,
        workspace,
        copy_limits: None,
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
        resolved_delegate: None,
        pre_saved_images: Vec::new(),
        pre_saved_documents: Vec::new(),
    })
}

const MAX_REQUEST_KEY_BYTES: usize = 128;

fn request_key(value: &Value) -> Decoded<Option<String>> {
    let key = optional_filled(value, "request", "Expected request to be a non-empty string or null.")?;
    if key.as_ref().is_some_and(|key| key.len() > MAX_REQUEST_KEY_BYTES) {
        return refused("Expected a request ID of at most 128 bytes.");
    }
    Ok(key)
}

fn send_delegate(value: &Value) -> Decoded<Option<SendDelegate>> {
    let Some(raw) = value.get("delegate") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Ok(delegate) = serde_json::from_value::<SendDelegate>(raw.clone()) else {
        return refused("Choose a delegation target with exact instance, Model and effort, or a name.");
    };
    let valid_part = |s: &str| {
        !s.is_empty() && s == s.trim() && s.len() <= MAX_DELEGATE_NAME_BYTES && !s.chars().any(char::is_control)
    };
    match &delegate {
        SendDelegate::Exact {
            instance,
            model,
            effort,
            ..
        } if valid_part(instance) && valid_part(model) && valid_part(effort) => Ok(Some(delegate)),
        SendDelegate::Saved { choice } if choice.is_valid() => Ok(Some(delegate)),
        SendDelegate::Named { name }
            if !name.trim().is_empty()
                && name.len() <= MAX_DELEGATE_NAME_BYTES
                && !name.chars().any(char::is_control) =>
        {
            Ok(Some(delegate))
        }
        _ => refused("Choose a delegation target with valid non-empty fields."),
    }
}

fn send_secrets(
    value: &Value,
    images: &[SendImage],
    documents: &[SendDocument],
) -> Decoded<BTreeMap<String, SecretValue>> {
    let Some(raw) = value.get("secrets") else {
        return Ok(BTreeMap::new());
    };
    let Some(fields) = raw
        .as_object()
        .filter(|fields| fields.len() <= crowbar_protocol::lever::MAX_SECRET_FIELDS)
    else {
        return refused("Attach up to eight named secrets.");
    };
    let text = value["text"].as_str().unwrap_or_default();
    let mut secrets = BTreeMap::new();
    for (name, field) in fields {
        let Some(secret) = field
            .as_str()
            .filter(|s| !s.is_empty() && crowbar_protocol::lever::valid_secret_field(s))
        else {
            return refused("Each secret must be one line of up to 8192 bytes.");
        };
        if !crowbar_protocol::lever::valid_attached_secret_name(name)
            || text.contains(secret)
            || fields.keys().any(|key| key.contains(secret))
            || images.iter().any(|image| {
                image.label.as_ref().is_some_and(|label| label.contains(secret))
                    || crate::attachments::sanitize_label(image.label.as_deref())
                        .is_some_and(|label| label.contains(secret))
            })
            || documents.iter().any(|document| {
                document.path.contains(secret)
                    || document.name.as_ref().is_some_and(|name| name.contains(secret))
                    || crate::attachments::sanitize_document_name(
                        document.name.as_deref(),
                        std::path::Path::new(&document.path),
                    )
                    .contains(secret)
            })
        {
            return refused("Give each secret a public name and keep its value out of the message.");
        }
        secrets.insert(name.clone(), SecretValue::new(secret));
    }
    Ok(secrets)
}

fn send_documents(value: &Value) -> Decoded<Vec<SendDocument>> {
    let Some(raw) = value.get("documents") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Ok(documents) = serde_json::from_value::<Vec<SendDocument>>(raw.clone()) else {
        return refused("Expected documents to be a list of document objects.");
    };
    if documents.len() > MAX_SEND_DOCUMENTS {
        return refused("Too many attached documents in one message.");
    }
    Ok(documents)
}

fn send_images(value: &Value) -> Decoded<Vec<SendImage>> {
    let Some(raw) = value.get("images") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Ok(images) = serde_json::from_value::<Vec<SendImage>>(raw.clone()) else {
        return refused("Expected images to be a list of image objects.");
    };
    if images.len() > MAX_SEND_IMAGES {
        return refused("Too many attached images in one message.");
    }
    Ok(images)
}

fn send_shares(value: &Value) -> Decoded<Vec<SendShare>> {
    let Some(raw) = value.get("shares") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Ok(shares) = serde_json::from_value::<Vec<SendShare>>(raw.clone()) else {
        return refused("Expected shares to be a list of share objects.");
    };
    for share in &shares {
        if !matches!(
            share.kind.as_str(),
            SHARE_KIND_CLIPBOARD
                | SHARE_KIND_WINDOW
                | SHARE_KIND_DISPLAY
                | SHARE_KIND_USE_WINDOW
                | SHARE_KIND_USE_DISPLAY
        ) {
            return refused(&format!("Unsupported share kind {}.", share.kind));
        }
        if !matches!(share.scope.as_str(), "once" | "allowance") {
            return refused(&format!("Unsupported share scope {}.", share.scope));
        }
        if share.kind == SHARE_KIND_CLIPBOARD {
            if share.target.is_some() {
                return refused("Clipboard shares take no target.");
            }
        } else if share.target.as_deref().is_none_or(|t| t.trim().is_empty()) {
            return refused(&format!("{} shares require a non-empty target.", share.kind));
        }
    }
    Ok(shares)
}

#[cfg(test)]
mod tests {
    use super::{delegate_request, request, to_wire, unread_frame_writes_settings, validate_group, writes_settings};
    use crowbar_protocol::lever::{
        AddedModel, CapabilitySettings, CapabilityTarget, ClientRequest, ErrorCode, HarnessInstanceConfig, HarnessKind,
        InstanceModelsConfig, LastPick, NewThreadStart, ProjectCapabilityQuery, ProjectCapabilityScope, ProviderConfig,
        ProviderKind, SecretValue, SendDocument, SendImage, SendShare, TitleModel, TurnText,
    };
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet};

    fn an_instance() -> HarnessInstanceConfig {
        HarnessInstanceConfig {
            id: "added".into(),
            kind: HarnessKind::Acp,
            name: "Added".into(),
            accent: "#6D8191".into(),
            enabled: true,
            program: "a-harness".into(),
            config_dir: Some("/tmp/a-harness".into()),
            args: vec!["--flag".into()],
            env: BTreeMap::from([("A".to_string(), "b".to_string())]),
            sensitive_env: vec!["EXAMPLE_KEY".into()],
            free_hosted_models: true,
            background_compaction: None,
            prompt_suggestions: true,
            models: InstanceModelsConfig {
                hidden: vec!["a/hidden".into()],
                starred: vec!["a/starred".into()],
                order: vec!["a/starred".into(), "a/added".into()],
                added: vec![AddedModel {
                    id: "a/added".into(),
                    name: "Added".into(),
                    provider: Some("a".into()),
                    provider_name: Some("A".into()),
                }],
            },
            watch_paths: vec!["/tmp/a-harness/sessions".into()],
        }
    }

    #[test]
    fn only_the_agent_can_name_one_distinct_task_per_replacement() {
        let first = "task-0123456789abcdef01234567";
        let other = "task-0123456789abcdef01234568";
        let assignment = json!({"instance":"work","model":"one","effort":"high","brief":"Look"});
        let mut whole = json!({"thread":"parent","turn":1,"key":"again","assignments":[assignment,assignment]});
        let accepts = |fields: &serde_json::Value| {
            delegate_request(fields.clone()).is_ok_and(|group| validate_group(&group.into()).is_ok())
        };
        assert!(accepts(&whole));
        assert!(request("delegate", &whole).is_ok());
        whole["assignments"][1]["replaces_task"] = json!(first);
        assert!(accepts(&whole));
        assert!(request("delegate", &whole).is_err());
        for invalid in [
            json!(null),
            json!(1),
            json!(" "),
            json!("task-"),
            json!("task-0123456789abcdef0123456G"),
            json!(first),
        ] {
            whole["assignments"][0]["replaces_task"] = invalid;
            assert!(!accepts(&whole), "{whole}");
        }
        whole["assignments"][0]["replaces_task"] = json!(other);
        assert!(accepts(&whole));
    }

    #[test]
    fn an_order_is_taken_exactly_when_every_assignment_waits_for_earlier_ones() {
        const POSITIONS: u32 = 5;
        let assignment = json!({"instance":"work","model":"one","effort":"high","brief":"Look"});
        let subsets: Vec<Vec<u32>> = (0..1u32 << POSITIONS)
            .map(|bits| (0..POSITIONS).filter(|n| bits & 1 << n != 0).collect())
            .collect();
        for count in 1..=3usize {
            let whole = json!({"thread":"t","turn":1,"key":"one","assignments":vec![&assignment; count]});
            let mut group: crate::store::DelegateGroup = delegate_request(whole).ok().unwrap().into();
            for case in 0..subsets.len().pow(count as u32) {
                let orders: Vec<_> = (0..count)
                    .map(|index| &subsets[case / subsets.len().pow(index as u32) % subsets.len()])
                    .collect();
                for (choice, order) in group.assignments.iter_mut().zip(&orders) {
                    choice.after.clone_from(order);
                }
                let first_wrong = orders.iter().enumerate().find_map(|(index, order)| {
                    let number = index as u32 + 1;
                    let wrong = order.iter().find(|before| !(1..number).contains(before))?;
                    Some((number, *wrong))
                });
                let refusal = validate_group(&group).err();
                let reply = refusal.as_ref().and_then(|outcome| outcome.reply.as_ref());
                let Some((number, wrong)) = first_wrong else {
                    assert!(refusal.is_none(), "{orders:?}");
                    continue;
                };
                assert_eq!(reply.unwrap().refusal_code(), Some(&ErrorCode::InvalidRequest));
                let said = reply.unwrap().refusal_message().unwrap();
                let expected = if (1..=count as u32).contains(&wrong) {
                    format!(
                        "Assignment {number} can’t wait for assignment {wrong}. List each assignment after the ones it waits for"
                    )
                } else {
                    format!("Assignment {number} waits for assignment {wrong}, and this request has {count}.")
                };
                assert!(said.starts_with(&expected), "{orders:?}: {said}");
            }
        }
    }

    fn a_provider() -> ProviderConfig {
        ProviderConfig {
            id: "images".into(),
            kind: ProviderKind::OpenaiImages,
            name: "Images".into(),
            base_url: Some("http://127.0.0.1:8080/v1".into()),
            api_key_secret: Some("API_KEY".into()),
            default_model: Some("gpt-image-1".into()),
            models: vec!["gpt-image-1".into()],
            enabled: false,
            allow_insecure_http: true,
        }
    }

    fn every_request_with_every_field_and_with_the_fewest() -> Vec<ClientRequest> {
        use crowbar_protocol::lever::{ChangeGoal, GOAL_VERSION, GoalChange, ProjectGoals};

        let thread = || "t-1".to_string();
        let some = |text: &str| Some(text.to_string());
        let change_goal = |change| {
            ClientRequest::ChangeGoal(Box::new(ChangeGoal {
                version: GOAL_VERSION,
                project: "p-book".into(),
                thread: thread(),
                key: "0123456789abcdef0123456789abcdef".into(),
                change,
            }))
        };
        let server = crowbar_protocol::lever::SharedMcpServer {
            id: "0123456789ab".into(),
            revision: "a".repeat(32),
            setup: crowbar_protocol::lever::McpSetup {
                name: "books".into(),
                target: crowbar_protocol::lever::McpTarget::Command {
                    program: "books".into(),
                    args: vec![],
                },
                variables: vec!["KEY".into()],
                enabled: true,
                start_with_session: false,
                excluded: vec!["example".into()],
            },
        };
        let mut requests = vec![
            ClientRequest::McpServers,
            ClientRequest::PreviewMcpServers,
            ClientRequest::ImportMcpServers(crowbar_protocol::lever::McpSelection {
                preview: "example".into(),
                selected: vec![crowbar_protocol::lever::McpChoice {
                    index: 0,
                    name: "books".into(),
                }],
            }),
            ClientRequest::CheckMcpServer {
                server: Box::new(server.clone()),
            },
            ClientRequest::ChangeMcpServers(Box::new(crowbar_protocol::lever::McpChange::Save {
                expected: None,
                setup: server.setup.clone(),
                values: [("KEY".into(), SecretValue::new("example"))].into(),
            })),
            ClientRequest::ChangeMcpServers(Box::new(crowbar_protocol::lever::McpChange::Remove {
                expected: server,
            })),
            ClientRequest::Status,
            ClientRequest::RemoteStatus,
            ClientRequest::Watch,
            ClientRequest::List {
                watch: true,
                archived: true,
            },
            ClientRequest::List {
                watch: false,
                archived: false,
            },
            ClientRequest::Resume {
                thread: thread(),
                conversation: None,
            },
            ClientRequest::SearchHistory(crowbar_protocol::lever::HistoryQuery {
                request: 1,
                text: "summer".into(),
                project: some("p-1"),
                cursor: Some(crowbar_protocol::lever::HistoryCursor { record: 2, part: 1 }),
            }),
            ClientRequest::OpenHistory {
                request: 2,
                link: crowbar_protocol::lever::HistoryLink {
                    thread: thread(),
                    project: None,
                    position: None,
                    point: None,
                },
            },
            ClientRequest::InspectActivity {
                request: 1,
                query: crowbar_protocol::lever::ActivityAction::Read,
            },
            ClientRequest::Decisions { version: 1 },
            ClientRequest::OpenDecision {
                version: 1,
                link: crowbar_protocol::lever::DecisionLink {
                    thread: thread(),
                    turn: 1,
                    target: crowbar_protocol::lever::DecisionTarget::Recovery {
                        group: "g-1".into(),
                        revision: 2,
                    },
                },
            },
            ClientRequest::OpenRequest {
                link: crowbar_protocol::lever::RequestLink {
                    thread: thread(),
                    turn: 1,
                    request: "r-1".into(),
                    share: true,
                },
            },
            ClientRequest::AskSide(crowbar_protocol::lever::AskSide {
                source: crowbar_protocol::lever::SideSource {
                    thread: thread(),
                    cwd: "/tmp".into(),
                    project: None,
                    instance: "fixture".into(),
                    model: "fixture".into(),
                    effort: "high".into(),
                },
                text: "Why?".into(),
                has_quotes: true,
                draft_key: "1".repeat(32),
            }),
            ClientRequest::PromoteSide {
                thread: thread(),
                parent: "source".into(),
            },
            ClientRequest::SideParent { thread: thread() },
            ClientRequest::TaskParent { thread: thread() },
            ClientRequest::RecoverTasks(crowbar_protocol::lever::RecoverTasks {
                thread: thread(),
                group: "group".into(),
                revision: 1,
                action: crowbar_protocol::lever::RecoveryAction::ResumeRemaining {},
            }),
            ClientRequest::Promote {
                thread: thread(),
                task: "task".into(),
            },
            ClientRequest::TaskEvidence { thread: thread() },
            ClientRequest::Recheck {
                thread: thread(),
                task: "task".into(),
                text: "Check the fix".into(),
                has_quotes: true,
                request: some("send-2"),
            },
            ClientRequest::Tasks {
                thread: thread(),
                before: None,
                watch: true,
            },
            ClientRequest::Tasks {
                thread: thread(),
                before: Some(3),
                watch: false,
            },
            ClientRequest::ReadTurns {
                thread: thread(),
                before: 7,
            },
            ClientRequest::ReadChanges {
                thread: thread(),
                turn: 2,
                file: None,
            },
            ClientRequest::ReadChanges {
                thread: thread(),
                turn: 2,
                file: Some(0),
            },
            ClientRequest::PreviewRecoveryPoint(crowbar_protocol::lever::PreviewRecoveryPoint {
                scope: Default::default(),
                thread: thread(),
                turn: 2,
                restore: None,
            }),
            ClientRequest::PreviewRecoveryPoint(crowbar_protocol::lever::PreviewRecoveryPoint {
                scope: Default::default(),
                thread: thread(),
                turn: 2,
                restore: some("restore-1"),
            }),
            ClientRequest::RestoreRecoveryPoint(crowbar_protocol::lever::RestoreRecoveryPoint {
                scope: Default::default(),
                thread: thread(),
                turn: 2,
                restore: None,
                digest: "preview".into(),
                include: Vec::new(),
            }),
            ClientRequest::RestoreRecoveryPoint(crowbar_protocol::lever::RestoreRecoveryPoint {
                scope: Default::default(),
                thread: thread(),
                turn: 2,
                restore: some("restore-1"),
                digest: "preview".into(),
                include: vec!["chapter".into()],
            }),
            ClientRequest::ReadText {
                thread: thread(),
                turn: 3,
                text: TurnText::SubagentMessage,
                act: None,
                thought: None,
                subagent: some("sub-1"),
                index: Some(2),
                offset: 65536,
            },
            ClientRequest::ReadText {
                thread: thread(),
                turn: 3,
                text: TurnText::SubagentAct,
                act: some("act-1"),
                thought: None,
                subagent: some("sub-1"),
                index: None,
                offset: 0,
            },
            ClientRequest::ReadText {
                thread: thread(),
                turn: 3,
                text: TurnText::Thought,
                act: None,
                thought: some("th-1"),
                subagent: None,
                index: None,
                offset: 0,
            },
            ClientRequest::ReadText {
                thread: thread(),
                turn: 3,
                text: TurnText::Answer,
                act: None,
                thought: None,
                subagent: None,
                index: None,
                offset: 0,
            },
            ClientRequest::Send {
                secrets: BTreeMap::from([("Example".into(), SecretValue::new("example-only"))]),
                goal: None,
                conversation: None,
                draft_key: None,
                request: some("send-1"),
                expected_mode: None,
                expected_start: None,
                project: None,
                thread: some("t-1"),
                retry: None,
                text: "hello".into(),
                has_quotes: true,
                cwd: some("/tmp"),
                workspace: None,
                instance: some("opencode"),
                mode: some("ask-first"),
                model: some("a/model"),
                effort: some("high"),
                switches: Some([("fast".to_owned(), true), ("ultracode".to_owned(), false)].into()),
                shares: vec![
                    SendShare {
                        kind: "window".into(),
                        scope: "once".into(),
                        target: some("0x1"),
                        share_thread: some("pending:1"),
                        token: some("token"),
                    },
                    SendShare {
                        kind: "clipboard".into(),
                        scope: "allowance".into(),
                        target: None,
                        share_thread: None,
                        token: None,
                    },
                ],
                images: vec![SendImage {
                    mime_type: "image/png".into(),
                    data_base64: "iVBORw0KGgo=".into(),
                    label: some("Chromium"),
                }],
                documents: vec![SendDocument {
                    path: "/tmp/notes.pdf".into(),
                    name: some("notes.pdf"),
                }],
                delegate: Some(Box::new(crowbar_protocol::lever::SendDelegate::Exact {
                    access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
                    instance: "claude-code".into(),
                    model: "claude-opus-4-6".into(),
                    effort: "high".into(),
                })),
            },
            ClientRequest::ChooseForkCopy(crowbar_protocol::lever::ChooseForkCopy {
                thread: "t-one".into(),
                project: "p-book".into(),
                copy: "c-edits".into(),
                original: false,
            }),
            ClientRequest::ForkThread(crowbar_protocol::lever::ForkThread {
                thread: thread(),
                key: "example".into(),
                point: Some(crowbar_protocol::lever::ForkPoint {
                    turn: 2,
                    message: crowbar_protocol::lever::ForkMessage::Message,
                }),
                before: true,
            }),
            ClientRequest::ResolveDraft { key: "a".repeat(32) },
            ClientRequest::Send {
                secrets: Default::default(),
                goal: None,
                conversation: None,
                draft_key: Some("a".repeat(32)),
                request: None,
                expected_mode: None,
                expected_start: None,
                project: some("p-book"),
                thread: None,
                retry: None,
                text: "hello".into(),
                has_quotes: false,
                cwd: some("/work/Book"),
                workspace: Some(crowbar_protocol::lever::LaunchWorkspace::ExistingCopy {
                    id: some("c-edits"),
                    path: None,
                }),
                instance: None,
                mode: None,
                model: None,
                effort: None,
                switches: Default::default(),
                shares: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
            },
            ClientRequest::OpenGeneratedImage(crowbar_protocol::lever::OpenGeneratedImage {
                thread: thread(),
                id: "image-1".into(),
                target: crowbar_protocol::lever::GeneratedImageTarget::Viewer,
            }),
            ClientRequest::ReadViewedImage(crowbar_protocol::lever::ViewedImageRequest {
                thread: thread(),
                id: "viewed-1".into(),
            }),
            ClientRequest::OpenViewedImage(crowbar_protocol::lever::ViewedImageRequest {
                thread: thread(),
                id: "viewed-1".into(),
            }),
            ClientRequest::OpenVideo(crowbar_protocol::lever::VideoRequest {
                thread: thread(),
                id: "video-1".into(),
            }),
            ClientRequest::ReadAttachment {
                thread: thread(),
                id: "img-1".into(),
            },
            ClientRequest::Stop {
                thread: thread(),
                turn: Some(3),
            },
            ClientRequest::Stop {
                thread: thread(),
                turn: None,
            },
            ClientRequest::StopSubagent {
                thread: thread(),
                subagent: "sub-1".into(),
                run: 1,
            },
            ClientRequest::SteerSubagent {
                thread: thread(),
                subagent: "sub-1".into(),
                run: 2,
                text: "Read chapter two.".into(),
            },
            ClientRequest::StopCommand {
                thread: thread(),
                act: "a-1".into(),
            },
            ClientRequest::WithdrawTask {
                thread: thread(),
                task: "task-missing".into(),
            },
            ClientRequest::StopGroup {
                thread: thread(),
                group: "g-1".into(),
            },
            ClientRequest::StopAll,
            ClientRequest::Answer {
                thread: thread(),
                request: "r-1".into(),
                answer: "once".into(),
                responses: Some(BTreeMap::from([("q-1".to_string(), "blue".to_string())])),
            },
            ClientRequest::Answer {
                thread: thread(),
                request: "r-1".into(),
                answer: String::new(),
                responses: None,
            },
            ClientRequest::AnswerSecret {
                thread: thread(),
                request: "r-1".into(),
                values: Some(BTreeMap::from([("secret".into(), SecretValue::new("example-only"))])),
            },
            ClientRequest::AnswerSecret {
                thread: thread(),
                request: "r-1".into(),
                values: None,
            },
            ClientRequest::AnswerShare {
                thread: thread(),
                request: "sh-1".into(),
                answer: "allowance".into(),
            },
            ClientRequest::Unqueue {
                thread: thread(),
                queued: "q-1".into(),
            },
            ClientRequest::Archive {
                thread: thread(),
                archived: Some(false),
            },
            ClientRequest::Archive {
                thread: thread(),
                archived: None,
            },
            ClientRequest::Delete {
                thread: thread(),
                reviewed_archive: false,
            },
            ClientRequest::Rename {
                thread: thread(),
                title: "A title".into(),
            },
            ClientRequest::RegenerateTitle { thread: thread() },
            ClientRequest::MarkUnread { thread: thread() },
            ClientRequest::Seen { thread: thread() },
            ClientRequest::DrawerThread { thread: Some(thread()) },
            ClientRequest::DrawerThread { thread: None },
            ClientRequest::Transcript { thread: thread() },
            ClientRequest::Projects { watch: false },
            ClientRequest::RemoveProject {
                project: "p-book".into(),
            },
            ClientRequest::FinishThread {
                thread: thread(),
                turns: 1,
                finished: true,
            },
            ClientRequest::AnswerClosing {
                thread: thread(),
                revision: "r1".into(),
                end: true,
            },
            ClientRequest::PreviewProjectArchive {
                project: "p-book".into(),
                request: some("preview-1"),
            },
            ClientRequest::ArchiveProject {
                project: "p-book".into(),
                revision: "one".into(),
                request: some("archive-1"),
            },
            ClientRequest::RestoreProject {
                project: "p-book".into(),
                archive: "one".into(),
                request: some("restore-1"),
            },
            ClientRequest::ListProjects(Default::default()),
            ClientRequest::RunProjectScript(crowbar_protocol::lever::RunProjectScript {
                project: "p-book".into(),
                script_id: "pdf".into(),
                expected_revision: None,
                thread_id: None,
                copy_path: None,
                setup: false,
                request_id: some("run-1"),
            }),
            ClientRequest::CancelProjectScript(crowbar_protocol::lever::CancelProjectScript {
                run_id: "a-test".into(),
            }),
            ClientRequest::UpdateProject(crowbar_protocol::lever::UpdateProject {
                project: "p-book".into(),
                expected_revision: None,
                name: Some("Book".into()),
                pinned: Some(true),
                defaults: None,
                scripts: Some(Vec::new()),
                trusted_setup: None,
                icon: None,
            }),
            ClientRequest::OpenGoalSource(Box::new(crowbar_protocol::lever::OpenGoalSource {
                version: GOAL_VERSION,
                request: 1,
                project: "p-book".into(),
                thread: thread(),
                goal: "g-map".into(),
                revision: 1,
                link: crowbar_protocol::lever::GoalLink {
                    thread: thread(),
                    turn: 2,
                    target: crowbar_protocol::lever::GoalDestination::Source,
                },
            })),
            ClientRequest::ProjectGoals(ProjectGoals {
                version: GOAL_VERSION,
                project: "p-book".into(),
                thread: thread(),
                goal: some("g-map"),
                source_turn: Some(2),
                request: some("goals-1"),
                after: Some(1),
            }),
            ClientRequest::ProjectGoals(ProjectGoals {
                version: GOAL_VERSION,
                project: "p-book".into(),
                thread: thread(),
                goal: None,
                source_turn: None,
                request: None,
                after: None,
            }),
            change_goal(GoalChange::Add {
                turn: 2,
                text: "Check the map".into(),
                done_when: some("Check every label"),
                stop_when: some("Before printing"),
            }),
            change_goal(GoalChange::Add {
                turn: 2,
                text: "Check the map".into(),
                done_when: None,
                stop_when: None,
            }),
            change_goal(GoalChange::Edit {
                goal: "g-map".into(),
                expected_revision: 1,
                text: "Check the grid".into(),
                done_when: some("Check every square"),
                stop_when: some(""),
            }),
            change_goal(GoalChange::Edit {
                goal: "g-map".into(),
                expected_revision: 2,
                text: "Check the legend".into(),
                done_when: None,
                stop_when: None,
            }),
            change_goal(GoalChange::Correct {
                goal: "g-map".into(),
                expected_revision: 2,
                text: "Use the new key".into(),
                done_when: some("No missing labels"),
                stop_when: None,
            }),
            change_goal(GoalChange::Finish {
                goal: "g-map".into(),
                expected_revision: 3,
            }),
            change_goal(GoalChange::Reopen {
                goal: "g-map".into(),
                expected_revision: 4,
            }),
            change_goal(GoalChange::Stop {
                goal: "g-map".into(),
                expected_revision: 5,
            }),
            change_goal(GoalChange::Resume {
                goal: "g-map".into(),
                expected_revision: 6,
            }),
            ClientRequest::Send {
                secrets: Default::default(),
                goal: Some(Box::new(crowbar_protocol::lever::GoalWork {
                    goal: "g-map".into(),
                    expected_revision: 7,
                })),
                conversation: some("p-book"),
                draft_key: some("check-map"),
                request: None,
                expected_mode: some("ask-first"),
                expected_start: None,
                project: None,
                thread: Some(thread()),
                retry: None,
                text: "Check the legend".into(),
                has_quotes: false,
                cwd: None,
                workspace: Some(crowbar_protocol::lever::LaunchWorkspace::Root {
                    folder: some("/work/Book"),
                }),
                instance: None,
                mode: None,
                model: None,
                effort: None,
                switches: Default::default(),
                shares: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
            },
            ClientRequest::ProjectNotes(crowbar_protocol::lever::FindNotes {
                project: "p-book".into(),
                search: some("sqlite"),
                kind: Some(crowbar_protocol::lever::NoteKind::Fact),
            }),
            ClientRequest::ProjectNotes(crowbar_protocol::lever::FindNotes {
                project: "p-book".into(),
                ..Default::default()
            }),
            ClientRequest::KeepNote(crowbar_protocol::lever::KeepNote {
                project: "p-book".into(),
                note: some("n-1"),
                expected_revision: Some(2),
                draft: crowbar_protocol::lever::NoteDraft {
                    text: "Short".into(),
                    source: some("plan.md"),
                    ..Default::default()
                },
                ..Default::default()
            }),
            ClientRequest::KeepNote(crowbar_protocol::lever::KeepNote {
                project: "p-book".into(),
                from_agent: true,
                request: some("note-1"),
                ..Default::default()
            }),
            ClientRequest::ForgetNote(crowbar_protocol::lever::ForgetNote {
                project: "p-book".into(),
                note: "n-1".into(),
                expected_revision: 2,
                request: some("note-2"),
            }),
            ClientRequest::Projects { watch: true },
            ClientRequest::SetProjectStart(crowbar_protocol::lever::SetProjectStart {
                project: "p-book".into(),
                expected: Default::default(),
                start: Default::default(),
            }),
            ClientRequest::UpdateProject(crowbar_protocol::lever::UpdateProject {
                project: "p-book".into(),
                name: some("Notes"),
                pinned: Some(true),
                icon: Some(crowbar_protocol::lever::ProjectIcon::Pencil),
                ..Default::default()
            }),
            ClientRequest::UpdateProject(crowbar_protocol::lever::UpdateProject {
                project: "p-book".into(),
                pinned: Some(false),
                ..Default::default()
            }),
            ClientRequest::CreateProjectCopy(crowbar_protocol::lever::CreateProjectCopy {
                project: "p-book".into(),
                key: "draft".into(),
                folder: some("/work/art"),
                start: crowbar_protocol::lever::CopyStart::Branch("main".into()),
                branch: some("draft"),
                exclude: vec!["notes".into()],
                compare_with: None,
            }),
            ClientRequest::CheckWorkFolder(crowbar_protocol::lever::CheckWorkFolder {
                project: "p-book".into(),
                folder: Some("/work/art".into()),
                request_id: Some("first-1".into()),
            }),
            ClientRequest::ProjectCopies(crowbar_protocol::lever::ProjectCopies {
                project: "p-book".into(),
                before: some("c-one"),
                id: None,
            }),
            ClientRequest::CopyStorage,
            ClientRequest::SetCopyRetention(crowbar_protocol::lever::SetCopyRetention {
                expected: Default::default(),
                retention: crowbar_protocol::lever::CopyRetention::SevenDays,
            }),
            ClientRequest::ReviewCopies(crowbar_protocol::lever::ReviewCopies::Project {
                project: "p-book".into(),
                before: None,
            }),
            ClientRequest::ReviewCopies(crowbar_protocol::lever::ReviewCopies::Project {
                project: "p-book".into(),
                before: some("c-one"),
            }),
            ClientRequest::ReviewCopies(crowbar_protocol::lever::ReviewCopies::Copy {
                project: "p-book".into(),
                id: "c-one".into(),
            }),
            ClientRequest::ReviewCopies(crowbar_protocol::lever::ReviewCopies::Group { group: "team".into() }),
            ClientRequest::ReviewCopies(crowbar_protocol::lever::ReviewCopies::Task { task: "one".into() }),
            ClientRequest::Versions(crowbar_protocol::lever::VersionsRequest {
                thread: "parent".into(),
                group: "team".into(),
                review: None,
                selected: None,
            }),
            ClientRequest::Versions(crowbar_protocol::lever::VersionsRequest {
                thread: "parent".into(),
                group: "team".into(),
                review: Some("a".repeat(64)),
                selected: Some(vec!["one".into(), "two".into()]),
            }),
            ClientRequest::IntegrateCopies(crowbar_protocol::lever::IntegrateCopies {
                project: "project".into(),
                goal: None,
                action: crowbar_protocol::lever::IntegrationAction::Compare {
                    copies: vec!["first".into()],
                },
            }),
            ClientRequest::RemoveCopies(crowbar_protocol::lever::RemoveCopies {
                confirmation: "choice".into(),
            }),
            ClientRequest::CancelProjectCopy(crowbar_protocol::lever::CancelProjectCopy {
                project: "p-book".into(),
                key: "draft".into(),
            }),
            ClientRequest::OpenProject {
                expected_identity: None,
                path: "~/book".into(),
                create: true,
            },
            ClientRequest::OpenProject {
                expected_identity: None,
                path: "~/book".into(),
                create: false,
            },
            ClientRequest::AddProjectFolder {
                project: "p-book".into(),
                path: "~/art".into(),
            },
            ClientRequest::ChooseProject {
                thread: thread(),
                project: None,
            },
            ClientRequest::ChooseProject {
                thread: thread(),
                project: some("p-book"),
            },
            ClientRequest::RecoverProjectFolder(Box::new(crowbar_protocol::lever::RecoverProjectFolder {
                project: "p-book".into(),
                shared: Vec::new(),
                path: "/work/book".into(),
                identity: crowbar_protocol::lever::DirectoryIdentity("1:2".into()),
                action: crowbar_protocol::lever::FolderRecovery::TryAgain,
            })),
            ClientRequest::MoveToProject(Box::new(crowbar_protocol::lever::MoveToProject {
                thread: thread(),
                turns: 2,
                from: crowbar_protocol::lever::ThreadLocation {
                    project: None,
                    cwd: "/home/person".into(),
                    folder_identity: None,
                },
                to: crowbar_protocol::lever::ThreadLocation {
                    project: Some("p-book".into()),
                    cwd: "/work/book".into(),
                    folder_identity: Some(crowbar_protocol::lever::WorkingFolderIdentity::Registered(
                        crowbar_protocol::lever::DirectoryIdentity("1:2".into()),
                    )),
                },
            })),
            ClientRequest::MakeProject {
                thread: thread(),
                name: some("project"),
                place: some("/tmp"),
                path: some("/tmp/project"),
            },
            ClientRequest::MakeProject {
                thread: thread(),
                name: None,
                place: None,
                path: None,
            },
            ClientRequest::ListDirs {
                path: some("/tmp"),
                exact: true,
            },
            ClientRequest::ListDirs {
                path: None,
                exact: false,
            },
            ClientRequest::LaunchThread(crowbar_protocol::lever::LaunchThread {
                plain_talk: true,
                ..Default::default()
            }),
            ClientRequest::LaunchThread(crowbar_protocol::lever::LaunchThread {
                project: Some("Book".into()),
                title: Some("Check the ending".into()),
                message: Some("Check the final chapter.".into()),
                instance: Some("desk".into()),
                model: Some("writer".into()),
                effort: Some("high".into()),
                mode: Some("ask-first".into()),
                workspace: Some(crowbar_protocol::lever::LaunchWorkspace::Root { folder: None }),
                request_id: Some("ending".into()),
                ..Default::default()
            }),
            ClientRequest::Delegate(crowbar_protocol::lever::DelegateRequest {
                team: None,
                thread: thread(),
                turn: 4,
                key: "council".into(),
                purpose: some("Check the count"),
                messages: true,
                earlier_turns: false,
                alternatives: false,
                report: crowbar_protocol::lever::TaskReport::Group,
                assignments: vec![crowbar_protocol::lever::Assignment {
                    role: None,
                    instance: "work".into(),
                    model: "chosen".into(),
                    effort: "high".into(),
                    purpose: some("Read the change"),
                    brief: "Read the change.".into(),
                    access: Some(crowbar_protocol::lever::DelegateAccess::Commands),
                    replaces_task: None,
                    continue_child: some("t-child"),
                    context: some("Only this."),
                    files: Vec::new(),
                    done_when: some("Name a line."),
                    stop_when: some("Stop before pushing."),
                    deadline: None,
                    after: Vec::new(),
                    workspace: None,
                }],
            }),
            ClientRequest::DelegateTargets {
                thread: Some(thread()),
                project: None,
                cwd: None,
                parent_instance: None,
                parent_mode: None,
                instance: some("work"),
            },
            ClientRequest::DelegateTargets {
                thread: None,
                project: some("p-book"),
                cwd: some("/tmp/project"),
                parent_instance: some("opencode"),
                parent_mode: some("full-access"),
                instance: None,
            },
            ClientRequest::Models {
                instance: some("opencode"),
                cwd: some("/tmp/project"),
                refresh: true,
                include_hidden: true,
            },
            ClientRequest::Models {
                instance: None,
                cwd: None,
                refresh: false,
                include_hidden: false,
            },
            ClientRequest::SetFreeModels {
                instance: some("opencode"),
                enabled: true,
            },
            ClientRequest::SetFreeModels {
                instance: None,
                enabled: false,
            },
            ClientRequest::SetModel {
                thread: thread(),
                model: "a/model".into(),
                instance: None,
            },
            ClientRequest::Efforts {
                cwd: some("/work/Book"),
                instance: some("opencode"),
                model: "a/model".into(),
            },
            ClientRequest::Efforts {
                cwd: None,
                instance: None,
                model: "a/model".into(),
            },
            ClientRequest::SetSwitch {
                thread: "t-1".into(),
                switch: "fast".into(),
                on: true,
            },
            ClientRequest::SetEffort {
                thread: thread(),
                effort: some("high"),
            },
            ClientRequest::SetEffort {
                thread: thread(),
                effort: None,
            },
            ClientRequest::Commands {
                thread: some("t-1"),
                instance: some("opencode"),
            },
            ClientRequest::Commands {
                thread: None,
                instance: None,
            },
            ClientRequest::SetMode {
                thread: thread(),
                mode: "full-access".into(),
            },
            ClientRequest::RememberMode {
                instance: "work".into(),
                cwd: some("/project"),
                model: some("a/model"),
                mode: "plan".into(),
            },
            ClientRequest::RememberMode {
                instance: "work".into(),
                cwd: None,
                model: None,
                mode: "ask-first".into(),
            },
            ClientRequest::SetDefaultMode {
                mode: "ask-first".into(),
            },
            ClientRequest::Instances,
            ClientRequest::AddInstance {
                instance: an_instance(),
                secrets: BTreeMap::from([("EXAMPLE_KEY".to_string(), SecretValue::new("not-a-secret"))]),
            },
            ClientRequest::AddInstance {
                instance: an_instance(),
                secrets: BTreeMap::new(),
            },
            ClientRequest::UpdateInstance {
                instance: an_instance(),
            },
            ClientRequest::InstanceAccess {
                id: "added".into(),
                change: None,
            },
            ClientRequest::InstanceAccess {
                id: "added".into(),
                change: Some(crowbar_protocol::lever::AccessChange {
                    choice: crowbar_protocol::lever::AccessChoice::Auto,
                    version: "version".into(),
                }),
            },
            ClientRequest::InstanceRevision {
                instance: an_instance(),
            },
            ClientRequest::UpdateInstanceIfUnchanged {
                instance: an_instance(),
                revision: "example".into(),
            },
            ClientRequest::RemoveInstance { id: "added".into() },
            ClientRequest::ResetInstance { id: "added".into() },
            ClientRequest::SetInstanceSecret {
                instance: "added".into(),
                name: "EXAMPLE_KEY".into(),
                value: SecretValue::new("not-a-secret"),
            },
            ClientRequest::RemoveInstanceSecret {
                instance: "added".into(),
                name: "EXAMPLE_KEY".into(),
            },
            ClientRequest::CheckInstances { id: some("added") },
            ClientRequest::CheckInstances { id: None },
            ClientRequest::SetNewThread {
                new_thread: NewThreadStart {
                    remembered_modes: Default::default(),
                    instance: some("opencode"),
                    model: some("a/model"),
                    effort: some("high"),
                    switches: [("fast".to_owned(), true)].into(),
                    mode: some("ask-first"),
                },
            },
            ClientRequest::SetNewThread {
                new_thread: NewThreadStart::default(),
            },
            ClientRequest::SetLastPick {
                last_pick: LastPick {
                    instance: some("opencode"),
                    model: some("a/model"),
                    effort: some("high"),
                },
            },
            ClientRequest::SetLastPick {
                last_pick: LastPick::default(),
            },
            ClientRequest::SetTitleModel {
                titles: TitleModel {
                    instance: some("opencode"),
                    model: some("a/model"),
                },
            },
            ClientRequest::SetProjectDelegation {
                expected: vec![],
                projects: vec![],
            },
            ClientRequest::SetDelegation {
                expected: Default::default(),
                delegation: Default::default(),
            },
            ClientRequest::SetTitleModel {
                titles: TitleModel::default(),
            },
            ClientRequest::AgentHome(crowbar_protocol::lever::AgentHomeRequest::List {}),
            ClientRequest::Fleet(Box::new(crowbar_protocol::lever::FleetRequest::List {})),
            ClientRequest::PairedThreads(Box::new(crowbar_protocol::lever::PairedThreadsRequest::Owners {})),
            ClientRequest::LinkedProject(Box::new(crowbar_protocol::lever::LinkedProjectRequest::Links {
                local: None,
            })),
            ClientRequest::Guidance(crowbar_protocol::lever::GuidanceTarget::Thread("t1".into())),
            ClientRequest::CapabilityStatus,
            ClientRequest::ThreadImageStatus { thread: "t1".into() },
            ClientRequest::ProjectCapabilityStatus(ProjectCapabilityQuery::folder("/work".into())),
            ClientRequest::ProjectCapabilityStatus(ProjectCapabilityQuery {
                scope: ProjectCapabilityScope::Thread("t-book".into()),
                backend: Some(crowbar_protocol::lever::CapabilityBackend::Provider),
                provider: some("images"),
                model: some("paint"),
                instance: None,
            }),
            ClientRequest::SetProjectCapabilities {
                expected: vec![],
                projects: vec![],
            },
            ClientRequest::AddProvider {
                provider: a_provider(),
                api_key: Some(SecretValue::new("not-a-secret")),
            },
            ClientRequest::AddProvider {
                provider: ProviderConfig {
                    base_url: None,
                    api_key_secret: None,
                    default_model: None,
                    models: Vec::new(),
                    enabled: true,
                    allow_insecure_http: false,
                    ..a_provider()
                },
                api_key: None,
            },
            ClientRequest::UpdateProvider {
                expected: Some(Box::new(a_provider())),
                provider: a_provider(),
            },
            ClientRequest::RemoveProvider {
                expected: Some(Box::new(a_provider())),
                id: "images".into(),
            },
            ClientRequest::SetProviderSecret {
                expected: Some(Box::new(a_provider())),
                provider: "images".into(),
                value: SecretValue::new("not-a-secret"),
            },
            ClientRequest::RemoveProviderSecret {
                expected: Some(Box::new(a_provider())),
                provider: "images".into(),
            },
            ClientRequest::SetCapabilities {
                capabilities: CapabilitySettings {
                    image_generation: CapabilityTarget::Provider {
                        provider: "images".into(),
                        model: some("gpt-image-1"),
                    },
                },
            },
            ClientRequest::SetCapabilities {
                capabilities: CapabilitySettings {
                    image_generation: CapabilityTarget::Harness {
                        instance: "builtin-antigravity".into(),
                    },
                },
            },
            ClientRequest::SetCapabilities {
                capabilities: CapabilitySettings {
                    image_generation: CapabilityTarget::Off,
                },
            },
            ClientRequest::SetCapabilities {
                capabilities: CapabilitySettings::default(),
            },
            ClientRequest::GenerateImage(crowbar_protocol::lever::GenerateImageRequest {
                request_id: some("cap-1"),
                prompt: "A minimal landscape".into(),
                reference_images: vec!["/tmp/ref.png".into()],
                aspect_ratio: some("16:9"),
                size: some("2K"),
                output_path: some("/tmp/out.png"),
                backend: None,
                provider: some("openai"),
                expected_provider: None,
                model: some("gpt-image-1"),
            }),
            ClientRequest::CancelCapability(crowbar_protocol::lever::CancelCapabilityRequest {
                request_id: "cap-1".into(),
            }),
            ClientRequest::Waits {
                thread: some("t-1"),
                watch: true,
            },
            ClientRequest::Waits {
                thread: None,
                watch: false,
            },
            ClientRequest::EndWait { wait: "w-1".into() },
            ClientRequest::Notified {
                app: "org.example.App".into(),
            },
            ClientRequest::TerminalText {
                scope: "visible".into(),
                text: "$ ls".into(),
                truncated: Some(true),
                total_bytes: Some(4),
            },
            ClientRequest::TerminalText {
                scope: "scrollback".into(),
                text: String::new(),
                truncated: None,
                total_bytes: None,
            },
            ClientRequest::McpListTools { auth: "token".into() },
            ClientRequest::McpCall {
                auth: "token".into(),
                session: "s-1".into(),
                meta_session: some("s-2"),
                tool: "a_tool".into(),
                arguments: json!({ "a": 1 }),
            },
            ClientRequest::McpCall {
                auth: "token".into(),
                session: "s-1".into(),
                meta_session: None,
                tool: "a_tool".into(),
                arguments: serde_json::Value::Null,
            },
        ];
        requests.extend(
            include_str!("../../fleet-tasks.md")
                .split("```json\n")
                .skip(1)
                .filter_map(|block| {
                    let frame: serde_json::Value = serde_json::from_str(block.split_once("```").unwrap().0).unwrap();
                    frame
                        .get("op")
                        .is_some()
                        .then(|| serde_json::from_value::<ClientRequest>(frame).unwrap())
                }),
        );
        requests
    }

    fn ops_the_wire_defines() -> BTreeSet<String> {
        let refused = serde_json::from_value::<ClientRequest>(json!({ "op": "no-such-op" }))
            .expect_err("no request has this op")
            .to_string();
        let (_, expected) = refused
            .split_once("expected one of ")
            .unwrap_or_else(|| panic!("serde no longer lists the ops it expects: {refused}"));
        expected.split('`').skip(1).step_by(2).map(str::to_string).collect()
    }

    #[test]
    fn lever_reads_each_request_the_wire_contract_writes_as_that_request() {
        let mut read = BTreeSet::new();
        for written in every_request_with_every_field_and_with_the_fewest() {
            let frame = serde_json::to_value(&written).expect("a request is JSON");
            let op = frame["op"].as_str().expect("a request names its op").to_string();
            match request(&op, &frame) {
                Ok(decoded) => assert_eq!(decoded, written, "Lever read {frame} as another request"),
                Err(outcome) => panic!("Lever refused {frame}: {:?}", outcome.reply),
            }
            read.insert(op);
        }
        assert_eq!(
            read,
            ops_the_wire_defines(),
            "this test writes a request of every kind the wire defines"
        );
    }

    #[test]
    fn command_lookup_quote_flags_are_boolean_and_cannot_override_a_retry() {
        for op in ["send", "recheck"] {
            let mut frame = json!({"op":op, "thread":"t-one", "text":"> /review\n\nGo on"});
            if op == "recheck" {
                frame["task"] = json!("task");
            }
            let ordinary = request(op, &frame).unwrap_or_else(|outcome| panic!("{:?}", outcome.reply));
            assert!(to_wire(&ordinary).get("has_quotes").is_none());
            frame["has_quotes"] = json!(true);
            let quoted = request(op, &frame).unwrap_or_else(|outcome| panic!("{:?}", outcome.reply));
            assert_eq!(to_wire(&quoted)["has_quotes"], true);
            frame["has_quotes"] = json!("yes");
            assert!(request(op, &frame).is_err());
        }
        let retry = json!({"op":"send","thread":"t-one","retry":{"turn":2}, "has_quotes":true});
        assert!(request("send", &retry).is_err());
    }

    #[test]
    fn an_explicit_null_draft_key_means_an_ordinary_send() {
        let frame = json!({"op":"send", "thread":"t-one", "text":"Continue", "draft_key":null});
        assert!(matches!(
            request("send", &frame),
            Ok(ClientRequest::Send { draft_key: None, .. })
        ));
        assert!(request("resolve-draft", &json!({"op":"resolve-draft","key":null})).is_err());
    }

    #[test]
    fn assignment_conditions_must_fit_alongside_the_formatted_brief_and_context() {
        let decode = |assignment: &serde_json::Value| {
            request(
                "delegate",
                &json!({"op":"delegate","thread":"parent","turn":1,"key":"one","assignments":[assignment]}),
            )
        };
        for extra in [
            json!({}),
            json!({"access":"commands","context":"<".repeat(1000)}),
            json!({"files":["src/main.rs"],"continue_child":"t-child"}),
        ] {
            let mut assignment =
                json!({"instance":"work","model":"example","effort":"high","brief":"x".repeat(64 * 1024)});
            assert!(decode(&assignment).is_ok());
            assignment["done_when"] = json!("Check both files.");
            assert!(decode(&assignment).is_err());
            for (field, value) in extra.as_object().unwrap() {
                assignment[field] = value.clone();
            }
            assignment["brief"] = json!("Verify the count.");
            assignment["stop_when"] = json!("é".repeat(2048));
            let Ok(ClientRequest::Delegate(whole)) = decode(&assignment) else {
                panic!("expected a request to delegate")
            };
            let group: crate::store::DelegateGroup = whole.into();
            let [choice] = group.assignments.as_slice() else {
                panic!("expected one assignment")
            };
            let spare = 64 * 1024 - group.prompt(choice).len();
            assignment["brief"] = json!(format!("{}{}", choice.brief, "x".repeat(spare)));
            assert!(decode(&assignment).is_ok());
            assignment["brief"] = json!(format!("{}<", assignment["brief"].as_str().unwrap()));
            assert!(decode(&assignment).is_err());
            assignment["brief"] = json!("Verify the count.");
            for field in ["done_when", "stop_when"] {
                for value in [
                    json!(null),
                    json!(" "),
                    json!("bad\0"),
                    json!("é".repeat(2049)),
                    json!({"access":"full"}),
                ] {
                    let mut invalid = assignment.clone();
                    invalid[field] = value;
                    assert!(decode(&invalid).is_err(), "{extra} {field}");
                }
            }
        }
    }

    #[test]
    fn recovery_requires_a_specific_current_choice_without_permission_or_prompt_overrides() {
        let mut frame = json!({"op":"recover-tasks","thread":"parent","group":"g","revision":1,
            "action":{"kind":"resume","task":"t"}});
        assert!(request("recover-tasks", &frame).is_ok());
        for invalid in [
            json!({"kind":"resume"}),
            json!({"kind":"resume","task":" "}),
            json!({"kind":"send-again","task":""}),
            json!({"kind":"send-again","task":"t","brief":"Different prompt"}),
            json!({"kind":"resume-remaining","task":"t"}),
            json!({"kind":"return-results","mode":"full-access"}),
            json!({"kind":"retry"}),
        ] {
            frame["action"] = invalid;
            assert!(request("recover-tasks", &frame).is_err(), "{frame}");
        }
        frame["action"] = json!({"kind":"return-results"});
        for revision in [json!(0), json!(-1), json!(1.5), json!(u64::MAX), json!(null)] {
            frame["revision"] = revision;
            assert!(request("recover-tasks", &frame).is_err(), "{frame}");
        }
        frame["revision"] = json!(1);
        frame["instance"] = json!("other");
        assert!(request("recover-tasks", &frame).is_err());
    }

    #[test]
    fn malformed_capability_choices_and_misplaced_keys_are_refused() {
        for frame in [
            json!({"op":"set-capabilities","capabilities":{"image_generaton":{"mode":"off"}}}),
            json!({"op":"set-capabilities","capabilities":{"image_generation":{"mode":"provider","provider":"art","modle":"paint"}}}),
            json!({"op":"add-provider","provider":{"id":"art","kind":"openai-images","name":"Art","api_key":"example"}}),
            json!({"op":"update-provider","provider":a_provider(),"api_key":"example"}),
        ] {
            let op = frame["op"].as_str().unwrap();
            assert!(request(op, &frame).is_err(), "{op}");
        }
    }

    #[test]
    fn a_read_text_that_does_not_name_its_text_whole_is_refused() {
        for frame in [
            json!({"op":"read-changes","thread":"t-1","turn":0}),
            json!({"op":"read-changes","thread":"t-1","turn":1,"file":-1}),
            json!({"op":"read-changes","thread":"t-1","turn":1,"file":4294967296u64}),
            json!({"op":"read-changes","thread":"t-1","turn":1,"file":"name"}),
            json!({"op":"read-text","thread":"t-1","turn":1,"text":"act"}),
            json!({"op":"read-text","thread":"t-1","turn":1,"text":"subagent-message","subagent":"sub-1"}),
            json!({"op":"read-text","thread":"t-1","turn":1,"text":"subagent-act","act":"act-1"}),
            json!({"op":"read-text","thread":"t-1","turn":1,"text":"later-text"}),
            json!({"op":"read-text","thread":"t-1","text":"answer"}),
            json!({"op":"read-text","thread":"t-1","turn":1,"text":"answer","offset":-1}),
            json!({"op":"tasks","thread":"t-1","before":0}),
            json!({"op":"tasks","thread":"t-1","before":"3"}),
            json!({"op":"tasks","thread":"t-1","watch":"yes"}),
            json!({"op":"read-turns","thread":"t-1"}),
        ] {
            assert!(request(frame["op"].as_str().unwrap(), &frame).is_err(), "{frame}");
        }
    }

    #[test]
    fn a_subagent_message_allows_only_plain_text_within_the_byte_limit() {
        let op = "steer-subagent";
        let full = "é".repeat(32_768);
        let mut frame = json!({"op":op,"thread":"t-1","subagent":"sub-1","run":3,"text":full});
        assert!(matches!(request(op, &frame), Ok(ClientRequest::SteerSubagent { text, .. }) if text == full));
        for invalid in [
            json!(format!("{full}a")),
            json!("a\0b"),
            json!("  "),
            json!(["message"]),
        ] {
            frame["text"] = invalid;
            assert!(request(op, &frame).is_err());
        }
        frame["text"] = json!("Read this.");
        for extra in ["mode", "shares", "images", "skills", "cwd"] {
            let mut request_with_access = frame.clone();
            request_with_access[extra] = json!("extra");
            assert!(request(op, &request_with_access).is_err(), "{extra}");
        }
    }

    #[test]
    fn the_requests_that_write_the_settings_file_are_recognized_read_or_unread() {
        let mut writers = BTreeSet::new();
        let mut classified = BTreeSet::new();
        for written in every_request_with_every_field_and_with_the_fewest() {
            let frame = serde_json::to_value(&written).expect("a request is JSON");
            let op = frame["op"].as_str().expect("a request names its op").to_string();
            assert_eq!(
                unread_frame_writes_settings(&op),
                writes_settings(&written),
                "{op} read and {op} unread must be refused alike"
            );
            if writes_settings(&written) {
                writers.insert(op.clone());
            }
            classified.insert(op);
        }
        assert_eq!(classified, ops_the_wire_defines());
        assert_eq!(
            writers.iter().map(String::as_str).collect::<Vec<_>>(),
            [
                "add-instance",
                "add-provider",
                "change-mcp-servers",
                "import-mcp-servers",
                "remember-mode",
                "remove-instance",
                "remove-instance-secret",
                "remove-provider",
                "remove-provider-secret",
                "reset-instance",
                "set-capabilities",
                "set-copy-retention",
                "set-default-mode",
                "set-delegation",
                "set-free-models",
                "set-instance-secret",
                "set-new-thread",
                "set-project-capabilities",
                "set-project-delegation",
                "set-provider-secret",
                "set-title-model",
                "update-instance",
                "update-instance-if-unchanged",
                "update-provider",
            ]
        );
        assert!(!unread_frame_writes_settings("no-such-op"));
    }

    #[test]
    fn a_frame_whose_op_the_wire_does_not_define_is_refused_as_unsupported() {
        let Err(outcome) = request("no-such-op", &json!({ "op": "no-such-op" })) else {
            panic!("an op the wire does not define was read as a request");
        };
        assert_eq!(
            outcome
                .reply
                .as_ref()
                .and_then(|reply| reply.refusal_code())
                .map(ErrorCode::as_str),
            Some("unsupported")
        );
    }
}
