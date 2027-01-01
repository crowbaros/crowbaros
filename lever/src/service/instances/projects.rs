mod actions;
mod capabilities;
mod copies;
mod preparing;

pub(in crate::service) use actions::{ActionFolders, CheckedActions};
use capabilities::CapabilityFolders;
pub(in crate::service) use capabilities::ImageScope;
pub(in crate::service) use copies::{CancelledCopy, CopyCompletion, CopyOrder, CopyOrders, LaunchCopyJoin};
pub(super) use copies::{PendingCopy, UnusedCopies};
pub(in crate::service) use preparing::{Preparing, RequestKey, Slot, StartCopy};

use super::super::decode::{DiscussionCall, MainCaller, SendRequest, first_copy};
use super::super::proposed::{AssignmentChoices, Proposed};
use super::super::wire::{PeerReply, RequestOutcome, error_outcome, error_reply, mcp_result};
use super::super::{SendClient, Service};
use crate::observation::Observation;
use crate::project::copies::{CopyLimits, version};
use crate::project::{
    CheckedFolders, Folder, FolderFingerprint, FolderJob, PreparedProject, ProjectError, ProjectMaker, ProjectTarget,
    StartFolders, open_unfollowed,
};
use crate::store::{AssignedTurn, CheckedFolder, DelegateGroup, TaskResultPage};
use crowbar_protocol::lever::{
    ClientRequest, CopyFolder, DirectoryIdentity, ErrorCode, PendingWork, ProjectCapabilityPolicy, ProjectCopy,
    ProjectDelegation, RequestLink, SendDelegate, TaskChild,
};
use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub(in super::super) const COPY_CHANGED: &str =
    "The copy, its Git branch or its original folder is unavailable or changed. Check the project’s copies.";
const FOLDER_CHECK_TIME: Duration = Duration::from_secs(5);
const FILE_RESTORE_TIME: Duration = Duration::from_secs(120);
const ANSWER_TIME: Duration = Duration::from_secs(5);

#[derive(Clone, PartialEq, Eq)]
pub(in super::super) struct ProjectScope {
    pub(in super::super) project: Option<(String, String)>,
    source: String,
    pub(in super::super) destination: String,
    copies: [Option<CheckedCopy>; 2],
    pub(in super::super) revision: u64,
    rules: Vec<ProjectDelegation>,
}

#[derive(Clone, PartialEq, Eq)]
pub(in super::super) struct VerifiedScope {
    source: Vec<Folder>,
    pub(in super::super) destination: Vec<Folder>,
    restrictions: Vec<ProjectDelegation>,
}

pub(in super::super) type ScopeCheck = Arc<OnceLock<Option<VerifiedScope>>>;

pub(in super::super) enum ScopeStart {
    Started(ScopeCheck),
    Busy(RequestOutcome),
    Failed(RequestOutcome),
}

impl ProjectScope {
    pub(in super::super) fn in_copy(&self) -> bool {
        self.copies.iter().any(Option::is_some)
    }

    pub(in super::super) fn queued_copies_match(&self, service: &Service, side: &str, parent: &str) -> bool {
        let record = service.recorded();
        !self.in_copy()
            || [(side, &self.source), (parent, &self.destination)]
                .into_iter()
                .zip(&self.copies)
                .all(|((thread, cwd), saved)| {
                    matches!(record.meta(thread), Ok(Some(meta)) if meta.cwd == *cwd)
                        && record.copy_for_thread(thread).is_ok_and(|current| &current == saved)
                })
    }

    fn resolve(&self, processes: [Option<PathBuf>; 2], home: &Path, roots: &[Folder]) -> Option<VerifiedScope> {
        let mut restrictions = Vec::new();
        let paths: Vec<_> = self.rules.iter().map(|rule| PathBuf::from(&rule.folder)).collect();
        let mut inspect = |cwd: &str, process, copy: Option<&CheckedCopy>| {
            let mut resolved = resolve(Some(PathBuf::from(cwd)), &paths, true, process)?;
            let folders = resolved.launch_folders(home, roots, copy, &paths)?.session;
            restrictions.extend(
                self.rules
                    .iter()
                    .zip(resolved.matches)
                    .filter(|(_, applies)| *applies)
                    .map(|(rule, _)| rule.clone()),
            );
            Some(folders)
        };
        let [source, destination] = processes;
        Some(VerifiedScope {
            source: inspect(&self.source, source, self.copies[0].as_ref())?,
            destination: inspect(&self.destination, destination, self.copies[1].as_ref())?,
            restrictions,
        })
    }
}

impl VerifiedScope {
    pub(in super::super) fn matches(
        &self,
        service: &Service,
        caller: &str,
        target: &str,
        scope: &ProjectScope,
    ) -> bool {
        let record = service.recorded();
        let Some((project, _)) = &scope.project else {
            return matches!(record.side_link(caller), Ok(Some(link)) if link.parent == target)
                && (!scope.in_copy()
                    || service.session_matches_folders(caller, &self.source)
                        && service.session_matches_folders(target, &self.destination)
                        && record.catalog_folder_matches(caller, &self.source)
                        && record.catalog_folder_matches(target, &self.destination));
        };
        [
            (caller, &scope.source, &self.source),
            (target, &scope.destination, &self.destination),
        ]
        .into_iter()
        .all(|(thread, cwd, folders)| {
            service.session_matches_folders(thread, folders)
                && record
                    .verified_project(thread, cwd, folders)
                    .is_ok_and(|owner| owner.as_ref() == Some(project))
        })
    }

    pub(in super::super) fn permits(&self, instance: &str) -> bool {
        self.restrictions
            .iter()
            .all(|rule| rule.allowed.iter().any(|id| id == instance))
    }
}

pub(in super::super) struct FolderRules {
    pub(in super::super) cwd: String,
    pub(in super::super) revision: u64,
    pub(in super::super) rules: Vec<ProjectDelegation>,
}

pub(in super::super) struct ProjectCaller {
    pub(in super::super) auth: String,
    pub(in super::super) turn: u64,
    pub(in super::super) token: String,
    pub(in super::super) session: Option<String>,
}

#[derive(PartialEq, Eq)]
pub(in super::super) struct ProjectSource {
    cwd: String,
    turn: Option<u64>,
    instance: String,
    session: Option<String>,
    mode: String,
}

impl From<&crate::store::ThreadMeta> for ProjectSource {
    fn from(meta: &crate::store::ThreadMeta) -> Self {
        Self {
            cwd: meta.cwd.clone(),
            turn: meta.latest_turn,
            instance: meta.harness_instance.clone(),
            session: meta.harness_session_id.clone(),
            mode: meta.mode.clone(),
        }
    }
}

pub(in super::super) struct ProjectMove {
    pub(in super::super) thread: String,
    pub(in super::super) target: ProjectTarget,
    pub(in super::super) reserved: Vec<crate::project::Folder>,
    pub(in super::super) caller: Option<ProjectCaller>,
    pub(in super::super) expected: ProjectSource,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum AutomaticCopy {
    Direct,
    CheckLimits,
}

#[derive(PartialEq, Eq)]
pub(in super::super) struct AutomaticStart {
    pub(in super::super) reminder: Option<crate::service::reminder::Check>,
    pub(in super::super) thread: String,
    pub(in super::super) instance: String,
    pub(in super::super) cwd: String,
    pub(in super::super) queued: Option<String>,
    pub(in super::super) recovery_group: Option<String>,
    pub(in super::super) copy: Option<AutomaticCopy>,
}

pub(in super::super) enum DirectoryRequest {
    Client(Box<ClientRequest>),
    Send(Box<SendRequest>),
}

fn client_copy(request: &ClientRequest) -> Option<(&str, &str)> {
    match request {
        ClientRequest::Send { project, workspace, .. } => first_copy(project.as_deref(), workspace.as_ref()),
        _ => None,
    }
}

impl DirectoryRequest {
    pub(in super::super) fn draft_key(&self) -> Option<String> {
        match self {
            Self::Client(request) => match request.as_ref() {
                ClientRequest::Send { draft_key, .. } => draft_key.clone(),
                _ => None,
            },
            Self::Send(request) => request.draft_key.clone(),
        }
    }

    fn first_copy(&self) -> Option<(&str, &str)> {
        match self {
            Self::Client(request) => client_copy(request),
            Self::Send(request) => request.first_copy(),
        }
    }

    fn send_thread(&self) -> Option<&Option<String>> {
        match self {
            Self::Client(request) => match request.as_ref() {
                ClientRequest::Send { thread, .. } => Some(thread),
                _ => None,
            },
            Self::Send(request) => Some(&request.thread),
        }
    }
}

pub(in super::super) struct LaunchCallerFolder {
    pub(in super::super) thread: String,
    pub(in super::super) cwd: PathBuf,
    pub(in super::super) process: Option<PathBuf>,
    pub(in super::super) copy: Option<CheckedCopy>,
}

impl FolderRules {
    pub(in super::super) fn launch_instances(&self, resolved: &[bool]) -> Option<Vec<String>> {
        let mut rules = self
            .rules
            .iter()
            .zip(resolved)
            .filter_map(|(rule, applies)| applies.then_some(&rule.allowed));
        let mut allowed = rules.next()?.clone();
        for ids in rules {
            allowed.retain(|id| ids.contains(id));
        }
        Some(allowed.into_iter().collect())
    }
}

pub(in super::super) struct AssignmentCheck {
    pub(in super::super) incoming: Option<Box<crate::fleet::IncomingTask>>,
    pub(in super::super) caller: Option<Box<MainCaller>>,
    pub(in super::super) request: Box<DelegateGroup>,
    pub(in super::super) proposed: Vec<Proposed>,
    pub(in super::super) reviewed: Option<Box<AssignmentChoices>>,
    pub(in super::super) allowed: bool,
    pub(in super::super) folders: FolderRules,
    pub(in super::super) targets: Option<(CheckedFolder, BTreeSet<String>)>,
    pub(in super::super) copies: Vec<ProjectCopy>,
    pub(in super::super) prepared: bool,
}

impl AssignmentCheck {
    fn version_check_time(&self) -> Duration {
        if self.request.alternatives {
            version::CHECK_TIME * self.request.assignments.len() as u32
        } else {
            Duration::ZERO
        }
    }
}

pub(in super::super) struct StartCheck {
    pub(in super::super) policy_only: bool,
    pub(in super::super) task: String,
    pub(in super::super) parent: String,
    pub(in super::super) folders: FolderRules,
    pub(in super::super) targets: Option<(CheckedFolder, BTreeSet<String>)>,
    pub(in super::super) copy: Option<Box<ProjectCopy>>,
}

struct AssignmentFolder {
    owner: AssignedTurn,
    folders: FolderRules,
    process: Option<PathBuf>,
    copy: Option<CheckedCopy>,
}

impl AssignmentFolder {
    fn check(self, home: &Path, roots: Option<&[Folder]>) -> (AssignedTurn, FolderRules, ProjectResult) {
        let rules: Vec<_> = self
            .folders
            .rules
            .iter()
            .map(|rule| PathBuf::from(&rule.folder))
            .collect();
        let cwd = &self.folders.cwd;
        let mut resolved = resolve(Some(cwd.into()), &rules, true, self.process);
        let destination = roots
            .map(|reserved| destination_folders(cwd, home, reserved, self.copy.as_ref(), &rules, resolved.as_mut()));
        let result = ProjectResult {
            resolved,
            destination,
            checked_copy: self.copy,
            ..ProjectResult::default()
        };
        (self.owner, self.folders, result)
    }
}

struct ResumeFolder {
    folder: CheckedFolder,
    process: Option<PathBuf>,
    copy: Option<CheckedCopy>,
    rules: Vec<PathBuf>,
    matches: Vec<bool>,
}

impl ResumeFolder {
    fn current(self, home: &Path, roots: &[Folder]) -> bool {
        let path = &self.folder.cwd;
        let Some(mut found) = resolve(Some(path.into()), &self.rules, true, self.process) else {
            return false;
        };
        found.folder.as_ref() == Some(&self.folder)
            && (self.copy.is_none()
                || destination_folders(path, home, roots, self.copy.as_ref(), &self.rules, Some(&mut found)).is_ok())
            && found.matches == self.matches
    }
}

pub(in super::super) enum AssignmentAccess {
    Current,
    Withdrawn,
    Retry,
}

pub(in super::super) struct DesktopCheck {
    pub(in super::super) id: String,
    pub(in super::super) turn: u64,
    pub(in super::super) next: Option<(AssignedTurn, FolderRules)>,
    pub(in super::super) completed: Vec<(AssignedTurn, FolderRules, ProjectResult)>,
}

pub(in super::super) struct GroupResume {
    pub(in super::super) parent: String,
    pub(in super::super) group: String,
    pub(in super::super) revision: u64,
    pub(in super::super) waiting: Vec<(TaskChild, String)>,
    pub(in super::super) requests: BTreeSet<RequestLink>,
    pub(in super::super) checked: Vec<(FolderRules, ProjectResult)>,
    pub(in super::super) cancelled: bool,
}

pub(in super::super) struct RecoveryCheck {
    pub(in super::super) client: SendClient,
    pub(in super::super) request: Box<crowbar_protocol::lever::RecoverTasks>,
    pub(in super::super) parent: Box<crate::store::ThreadMeta>,
    pub(in super::super) folders: FolderRules,
    pub(in super::super) models_read: bool,
}

pub(in super::super) enum ProjectCheck {
    ReadRoles {
        reads: Vec<crate::agent_home::RoleRead>,
        request: Box<DelegateGroup>,
        bridge: Option<(
            Box<super::super::decode::MainCaller>,
            Box<super::super::proposed::RoleCall>,
        )>,
    },
    Handoff {
        folders: FolderRules,
        caller: Box<MainCaller>,
        request: Box<DelegateGroup>,
    },
    Fleet {
        thread: String,
        folders: FolderRules,
        check: Box<crate::fleet::TaskCheck>,
    },
    Destination {
        client: SendClient,
        request: Box<DirectoryRequest>,
        cwd: String,
        reserved: Vec<Folder>,
    },
    SendDelegate {
        client: SendClient,
        request: Box<ClientRequest>,
        folders: FolderRules,
        models_read: bool,
    },
    DrainDelegate {
        thread: String,
        queued_id: String,
        person_retry: bool,
        needs_checked_folder: bool,
        saved: bool,
        folders: FolderRules,
    },
    ReportFolder {
        report: crate::store::ReportFolder,
        reserved: Vec<Folder>,
        check_limits: bool,
    },
    Automatic {
        start: AutomaticStart,
        reserved: Option<Vec<Folder>>,
    },
    Capture {
        id: u64,
        thread: Option<String>,
        copy: Option<(String, String)>,
        cwd: String,
        reserved: Vec<Folder>,
    },
    Catalog {
        cwd: String,
        reserved: Vec<Folder>,
    },
    Probe {
        instance: String,
        cwd: String,
        check: u64,
        reserved: Vec<Folder>,
    },
    Make(Box<ProjectMove>),
    Folders(FolderJob),
    Actions(Box<ActionFolders>),
    Launch {
        source: Option<LaunchCallerFolder>,
        copy: Option<Box<ProjectCopy>>,
        folders: FolderRules,
        require_images: bool,
    },
    LaunchPrompt {
        thread: String,
        turn: u64,
        session: String,
        folders: FolderRules,
    },
    Scope {
        scope: Box<ProjectScope>,
        processes: [Option<PathBuf>; 2],
        checked: ScopeCheck,
    },
    Evidence {
        child: String,
        task: String,
        cwd: String,
    },
    Side {
        request: Box<crowbar_protocol::lever::AskSide>,
        folders: FolderRules,
    },
    Recover(RecoveryCheck),
    Assign(AssignmentCheck),
    StartTask(StartCheck),
    Steer {
        client: SendClient,
        turn: u64,
        request: Box<SendRequest>,
        folders: FolderRules,
    },
    Parent {
        thread: String,
        turn: u64,
        session: String,
        cwd: String,
        continuation: bool,
    },
    Result {
        caller: Box<MainCaller>,
        thread: String,
        page: TaskResultPage,
        cwd: String,
    },
    Discussion {
        call: Box<DiscussionCall>,
        folders: FolderRules,
    },
    Prompt {
        reminder: Option<crate::service::reminder::Check>,
        child: String,
        turn: u64,
        folders: FolderRules,
        needs_checked_folder: bool,
    },
    DesktopQuestion(DesktopCheck),
    ReleaseGroup(Box<GroupResume>),
    ResumeGroup {
        child: String,
        turn: u64,
        folders: FolderRules,
        resume: Box<GroupResume>,
    },
    Targets {
        caller: Option<Box<MainCaller>>,
        thread: Option<String>,
        project: Option<String>,
        parent_instance: Option<String>,
        parent_mode: Option<String>,
        instance: Option<String>,
        cwd: String,
        rules: Vec<ProjectDelegation>,
    },
    Capability(Box<CapabilityFolders>),
    ThreadImage {
        folders: Box<CapabilityFolders>,
        turn: u64,
    },
    Image(Box<CapabilityFolders>),
    ImagePrompt {
        run: u64,
        folders: Box<CapabilityFolders>,
        matched: Vec<bool>,
    },
    SaveCapabilities {
        revision: u64,
        expected: Vec<ProjectCapabilityPolicy>,
        projects: Vec<ProjectCapabilityPolicy>,
    },
    Save {
        revision: u64,
        expected: Vec<ProjectDelegation>,
        projects: Vec<ProjectDelegation>,
    },
}

impl ProjectCheck {
    fn first_copy(&self) -> Option<(&str, &str)> {
        match self {
            Self::Destination { request, .. } => request.first_copy(),
            Self::SendDelegate { request, .. } => client_copy(request),
            Self::Capture { copy, .. } => copy.as_ref().map(|(project, id)| (project.as_str(), id.as_str())),
            _ => None,
        }
    }

    fn copy_message_cwd(&self, service: &Service) -> Result<Option<&str>, String> {
        let cwd = match self {
            Self::Automatic { start, .. } if start.copy == Some(AutomaticCopy::CheckLimits) => {
                return Ok(Some(&start.cwd));
            }
            Self::ReportFolder {
                report,
                check_limits: true,
                ..
            } => return Ok(Some(&report.folder.path)),
            Self::Destination { cwd, request, .. } if request.send_thread().is_some() => cwd,
            Self::Capture { cwd, .. } => cwd,
            Self::SendDelegate { folders, .. } => &folders.cwd,
            _ => return Ok(None),
        };
        if self.first_copy().is_some() {
            return Ok(Some(cwd));
        }
        let Some(thread) = self.destination_thread() else {
            return Ok(None);
        };
        Ok((service.recorded().shared_copy(thread)? == Some(crate::store::SharedCopy::Inherited)).then_some(cwd))
    }

    fn destination_thread(&self) -> Option<&str> {
        match self {
            Self::Destination { request, .. } => match request.as_ref() {
                DirectoryRequest::Client(client_req) => match client_req.as_ref() {
                    ClientRequest::Resume { thread, .. }
                    | ClientRequest::SetMode { thread, .. }
                    | ClientRequest::SetModel { thread, .. }
                    | ClientRequest::SetEffort { thread, .. }
                    | ClientRequest::SetSwitch { thread, .. } => Some(thread),
                    ClientRequest::Send { thread, .. } => thread.as_deref(),
                    _ => None,
                },
                DirectoryRequest::Send(send) => send.thread.as_deref(),
            },
            Self::SendDelegate { request, .. } => match request.as_ref() {
                ClientRequest::Send { thread, .. } => thread.as_deref(),
                _ => None,
            },
            Self::DrainDelegate { thread, .. } => Some(thread),
            Self::Automatic { start, .. } => Some(&start.thread),
            Self::ReportFolder { report, .. } => Some(&report.thread),
            Self::Parent {
                thread,
                continuation: true,
                ..
            } => Some(thread),
            Self::Capture { thread, .. } => thread.as_deref(),
            Self::Capability(check)
            | Self::ThreadImage { folders: check, .. }
            | Self::Image(check)
            | Self::ImagePrompt { folders: check, .. } => check.thread(),
            Self::Targets { thread, .. } => thread.as_deref(),
            Self::Fleet { thread, .. } => Some(thread),
            Self::Handoff { request, .. } => Some(&request.thread),
            Self::Side { request, .. } => Some(&request.source.thread),
            Self::LaunchPrompt { thread, .. } => Some(thread),
            Self::Recover(check) => Some(&check.request.thread),
            Self::Assign(check) => Some(&check.request.thread),
            Self::StartTask(check) => Some(&check.parent),
            Self::Prompt { child, .. } | Self::ResumeGroup { child, .. } => Some(child),
            Self::DesktopQuestion(check) => Some(&check.next.as_ref()?.0.child.thread),
            Self::Discussion { call, .. } => Some(&call.scope.sender.thread),
            Self::Steer { request, .. } => request.thread.as_deref(),
            _ => None,
        }
    }

    fn folders(&self) -> (Option<PathBuf>, Vec<PathBuf>) {
        match self {
            Self::Automatic { start, .. } if start.copy == Some(AutomaticCopy::Direct) => {
                (Some(PathBuf::from(&start.cwd)), Vec::new())
            }
            Self::ReadRoles { .. }
            | Self::Destination { .. }
            | Self::Automatic { .. }
            | Self::ReportFolder { .. }
            | Self::ReleaseGroup(_)
            | Self::DesktopQuestion(DesktopCheck { next: None, .. })
            | Self::Capture { .. }
            | Self::Catalog { .. }
            | Self::Probe { .. }
            | Self::Scope { .. }
            | Self::Actions(_)
            | Self::Folders(_)
            | Self::Make(_) => (None, Vec::new()),
            Self::Evidence { cwd, .. } | Self::Parent { cwd, .. } | Self::Result { cwd, .. } => {
                (Some(PathBuf::from(cwd)), Vec::new())
            }
            Self::Fleet { folders, .. }
            | Self::Handoff { folders, .. }
            | Self::Launch { folders, .. }
            | Self::LaunchPrompt { folders, .. }
            | Self::Side { folders, .. }
            | Self::Recover(RecoveryCheck { folders, .. })
            | Self::Assign(AssignmentCheck { folders, .. })
            | Self::StartTask(StartCheck { folders, .. })
            | Self::Prompt { folders, .. }
            | Self::DesktopQuestion(DesktopCheck {
                next: Some((_, folders)),
                ..
            })
            | Self::ResumeGroup { folders, .. }
            | Self::Discussion { folders, .. }
            | Self::Steer { folders, .. }
            | Self::SendDelegate { folders, .. }
            | Self::DrainDelegate { folders, .. } => (
                Some(PathBuf::from(&folders.cwd)),
                folders.rules.iter().map(|r| PathBuf::from(&r.folder)).collect(),
            ),
            Self::Targets { cwd, rules, .. } => (
                Some(PathBuf::from(cwd)),
                rules.iter().map(|r| PathBuf::from(&r.folder)).collect(),
            ),
            Self::Capability(check)
            | Self::ThreadImage { folders: check, .. }
            | Self::Image(check)
            | Self::ImagePrompt { folders: check, .. } => check.folders(),
            Self::SaveCapabilities { expected, projects, .. } => (
                None,
                projects
                    .iter()
                    .filter(|new| !expected.contains(new))
                    .map(|r| PathBuf::from(&r.folder))
                    .collect(),
            ),
            Self::Save { expected, projects, .. } => (
                None,
                projects
                    .iter()
                    .filter(|new| !expected.iter().any(|old| old.folder == new.folder))
                    .map(|r| PathBuf::from(&r.folder))
                    .collect(),
            ),
        }
    }
}

fn directory(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    path.canonicalize().ok().filter(|p| p.is_dir())
}

fn follow(path: &Path, current: &mut PathBuf, links_left: &mut u8, visit: &mut impl FnMut(&Path)) -> Option<()> {
    visit(&current.join(path));
    for component in path.components() {
        match component {
            Component::RootDir => current.push("/"),
            Component::CurDir => continue,
            Component::ParentDir => {
                current.pop();
            }
            Component::Normal(name) => {
                current.push(name);
                if current.symlink_metadata().ok()?.is_symlink() {
                    *links_left = links_left.checked_sub(1)?;
                    visit(current);
                    let target = current.read_link().ok()?;
                    current.pop();
                    follow(&target, current, links_left, visit)?;
                }
            }
            Component::Prefix(_) => return None,
        }
        visit(current);
    }
    Some(())
}

struct FolderCheck {
    matches: Vec<bool>,
    folder: Option<CheckedFolder>,
}

impl FolderCheck {
    fn verified_folders(&self, home: &Path, reserved: &[Folder]) -> Option<StartFolders> {
        let folder = self.folder.as_ref()?;
        let folders = StartFolders::check(&folder.cwd, home, reserved).ok()?;
        if folders.projects().is_empty() && Path::new(&folder.cwd) != home {
            return None;
        }
        let current = folders.session.first()?;
        (Path::new(&current.path) == Path::new(&folder.cwd) && current.identity == folder.identity).then_some(folders)
    }

    fn launch_folders(
        &mut self,
        home: &Path,
        reserved: &[Folder],
        copy: Option<&CheckedCopy>,
        rules: &[PathBuf],
    ) -> Option<StartFolders> {
        let folders = self.verified_folders(home, reserved)?;
        if let Some((copy, exact_root)) = copy {
            verify_copy_destination(
                folders.projects(),
                home,
                reserved,
                copy,
                *exact_root,
                rules,
                Some(&mut self.matches),
            )
            .ok()?;
        }
        Some(folders)
    }
}

fn destination_folders(
    path: &str,
    home: &Path,
    reserved: &[Folder],
    copy: Option<&CheckedCopy>,
    rules: &[PathBuf],
    resolved: Option<&mut FolderCheck>,
) -> Result<StartFolders, ProjectError> {
    let checked = StartFolders::check(path, home, reserved)?;
    if let Some((copy, exact_root)) = copy {
        verify_copy_destination(
            checked.projects(),
            home,
            reserved,
            copy,
            *exact_root,
            rules,
            resolved.map(|check| check.matches.as_mut_slice()),
        )?;
    }
    Ok(checked)
}

fn verify_copy_destination(
    folders: &[Folder],
    home: &Path,
    reserved: &[Folder],
    copy: &ProjectCopy,
    exact_root: bool,
    rules: &[PathBuf],
    matches: Option<&mut [bool]>,
) -> Result<(), ProjectError> {
    let invalid = || ProjectError::Filesystem(COPY_CHANGED.into());
    let working = if exact_root {
        folders.first()
    } else {
        folders.iter().find(|folder| folder.path == copy.working.path)
    }
    .ok_or_else(invalid)?;
    if !copy.working.is(&working.path, &working.identity) {
        return Err(invalid());
    }
    crate::project::copies::verify_launch(copy)?;
    let source = resolve(Some(copy.source.path.clone().into()), rules, true, None).ok_or_else(invalid)?;
    let root = source
        .verified_folders(home, reserved)
        .and_then(|items| items.into_projects().into_iter().next())
        .ok_or_else(invalid)?;
    if !copy.source.is(&root.path, &root.identity) {
        return Err(invalid());
    }
    if let Some(matches) = matches {
        let given = given_under(&copy.from, rules);
        for ((applies, source), given) in matches.iter_mut().zip(source.matches).zip(given) {
            *applies |= source || given;
        }
    }
    Ok(())
}

fn check_task_copy(
    copy: &ProjectCopy,
    home: &Path,
    reserved: &[Folder],
    rules: &[PathBuf],
    compare_by: Option<Instant>,
) -> Result<CheckedTaskCopy, &'static str> {
    let mut check = resolve(Some(copy.working.path.clone().into()), rules, true, None).ok_or(COPY_CHANGED)?;
    let folders = check
        .verified_folders(home, reserved)
        .ok_or(COPY_CHANGED)?
        .into_projects();
    verify_copy_destination(&folders, home, reserved, copy, true, rules, Some(&mut check.matches)).map_err(
        |error| match error.message() {
            crate::project::copies::INTERRUPTED_UPDATE => crate::project::copies::INTERRUPTED_UPDATE,
            _ => COPY_CHANGED,
        },
    )?;
    Ok(CheckedTaskCopy {
        basis: compare_by
            .map(|until| version::start(copy, until))
            .transpose()
            .map_err(version::Unverified::message)?,
        folders,
        matches: check.matches,
    })
}

fn given_under(from: &[CopyFolder], rules: &[PathBuf]) -> impl Iterator<Item = bool> {
    rules.iter().map(|rule| {
        let real = directory(rule);
        let covers = |folder: &CopyFolder| {
            let folder = Path::new(&folder.path);
            folder.starts_with(rule) || real.as_ref().is_some_and(|real| folder.starts_with(real))
        };
        from.iter().any(covers)
    })
}

fn resolve(
    cwd: Option<PathBuf>,
    folders: &[PathBuf],
    require_real: bool,
    process_cwd: Option<PathBuf>,
) -> Option<FolderCheck> {
    let targets = folders.iter().map(|path| directory(path)).collect::<Option<Vec<_>>>()?;
    let Some(cwd) = cwd else {
        return Some(FolderCheck {
            matches: Vec::new(),
            folder: None,
        });
    };
    let real = directory(&cwd)?;
    if require_real && real != cwd {
        return None;
    }
    let mut matched = vec![false; folders.len()];
    let mut current = PathBuf::new();
    let mut links_left = 40;
    follow(&cwd, &mut current, &mut links_left, &mut |path| {
        for ((folder, target), applies) in folders.iter().zip(&targets).zip(&mut matched) {
            *applies |= path.starts_with(folder) || path.starts_with(target);
        }
    })?;
    if current != real {
        return None;
    }
    let folder = if require_real || process_cwd.is_some() {
        let path = if require_real { cwd } else { real };
        let project = open_unfollowed(&path).ok()?;
        if let Some(process_cwd) = process_cwd {
            let running = process_cwd.metadata().ok()?;
            let project = project.metadata().ok()?;
            if running.dev() != project.dev() || running.ino() != project.ino() {
                return None;
            }
        }
        Some(CheckedFolder {
            cwd: path.into_os_string().into_string().ok()?,
            identity: DirectoryIdentity::of(&project).ok()?.0,
        })
    } else {
        None
    };
    Some(FolderCheck {
        matches: matched,
        folder,
    })
}

pub(in super::super) type CheckedCopy = (Box<ProjectCopy>, bool);

enum VerifiedBinding {
    Account(Option<crate::harness::AccountIdentity>),
    Store(String),
}

struct CheckedInstance {
    instance: String,
    revision: u64,
    probes: (u64, u64),
    binding: VerifiedBinding,
}

#[derive(Default)]
pub(in super::super) struct ProjectResult {
    pub(in super::super) roster: Option<Result<crate::agent_home::Roster, crate::agent_home::Error>>,
    /// The check did not finish in time, or its worker ended without a result.
    pub(in super::super) unanswered: bool,
    pub(in super::super) resume_valid: bool,
    pub(in super::super) parents: Vec<(AssignedTurn, FolderRules, ProjectResult)>,
    instances: Vec<CheckedInstance>,
    pub(in super::super) actions: Option<CheckedActions>,
    pub(in super::super) launch_settings_current: bool,
    image_matches: Option<Vec<bool>>,
    pub(in super::super) destination: Option<Result<StartFolders, ProjectError>>,
    pub(in super::super) checked_copy: Option<CheckedCopy>,
    pub(in super::super) paired_source: Vec<Folder>,
    pub(in super::super) verified_job: Option<String>,
    limits: Option<FolderRules>,
    pub(in super::super) prepared: Option<Result<PreparedProject, ProjectError>>,
    pub(in super::super) scope: Option<VerifiedScope>,
    pub(in super::super) folders: Option<Result<CheckedFolders, ProjectError>>,
    pub(in super::super) source: Vec<Folder>,
    pub(in super::super) source_matches: Vec<bool>,
    pub(in super::super) other_working_folders: Option<BTreeSet<String>>,
    resolved: Option<FolderCheck>,
    pub(in super::super) observation: Option<Observation>,
    copies: BTreeMap<String, Result<CheckedTaskCopy, &'static str>>,
}

pub(in super::super) struct CheckedTaskCopy {
    pub(in super::super) basis: Option<version::Basis>,
    pub(in super::super) folders: Vec<Folder>,
    pub(in super::super) matches: Vec<bool>,
}

impl ProjectResult {
    fn binding(&self, service: &Service, instance: &str) -> Option<&VerifiedBinding> {
        self.instances
            .iter()
            .find(|checked| {
                checked.instance == instance
                    && checked.revision == service.project_revision()
                    && checked.probes == service.instance_probe_generation()
            })
            .map(|checked| &checked.binding)
    }

    pub(in super::super) fn bindings_current(&self, service: &Service, instances: &BTreeSet<String>) -> bool {
        instances.iter().all(|id| self.binding(service, id).is_some())
    }

    pub(in super::super) fn account_for(
        &self,
        service: &Service,
        instance: &str,
    ) -> Option<&crate::harness::AccountIdentity> {
        match self.binding(service, instance)? {
            VerifiedBinding::Account(identity) => identity.as_ref(),
            VerifiedBinding::Store(_) => None,
        }
    }

    pub(in super::super) fn verified_key(&self, service: &Service, instance: &str) -> Option<&str> {
        match self.binding(service, instance)? {
            VerifiedBinding::Account(identity) => Some(&identity.as_ref()?.continuation_key),
            VerifiedBinding::Store(key) => Some(key),
        }
    }

    pub(in super::super) fn first_assignment_key(&self, service: &Service, instance: &str) -> Option<String> {
        match self.binding(service, instance)? {
            VerifiedBinding::Account(None) => Some(
                service
                    .instances
                    .probe_of(instance)?
                    .account
                    .as_ref()?
                    .continuation_key
                    .clone(),
            ),
            _ => self.verified_key(service, instance).map(str::to_owned),
        }
    }

    pub(in super::super) fn checked_folders(&self) -> Option<&StartFolders> {
        self.destination.as_ref()?.as_ref().ok()
    }

    pub(in super::super) fn launch_folders(&self) -> Option<&[Folder]> {
        Some(&self.checked_folders()?.session)
    }

    pub(in super::super) fn into_checked_folders(self) -> Option<StartFolders> {
        self.destination?.ok()
    }

    pub(in super::super) fn matches(&self) -> Option<&[bool]> {
        self.resolved.as_ref().map(|check| check.matches.as_slice())
    }

    pub(in super::super) fn copy_rules_current(&self, service: &Service) -> bool {
        self.limits.as_ref().is_some_and(|limits| {
            limits.rules == service.project_delegation() && service.project_settings_current(limits.revision)
        })
    }

    pub(in super::super) fn task_copy(&self, copy: &ProjectCopy) -> Result<&CheckedTaskCopy, &'static str> {
        self.copies
            .get(&copy.id)
            .ok_or(COPY_CHANGED)?
            .as_ref()
            .map_err(|error| *error)
    }

    pub(in super::super) fn assignment_folder_unavailable(&self) -> bool {
        self.matches().is_none()
            || matches!(
                &self.destination,
                Some(Err(ProjectError::Filesystem(_) | ProjectError::MissingFolder(_)))
            )
    }

    pub(in super::super) fn folder(&self) -> Option<&CheckedFolder> {
        self.resolved.as_ref()?.folder.as_ref()
    }

    pub(in super::super) fn copy_limits(&self, service: &Service) -> Result<Option<CopyLimits>, RequestOutcome> {
        let Some(limits) = &self.limits else {
            return Ok(None);
        };
        let applies = self
            .matches()
            .filter(|applies| applies.len() == limits.rules.len() && limits.rules == service.project_delegation())
            .ok_or_else(CopyLimits::unchecked)
            .map_err(|error| error_outcome(error.code(), error.message()))?;
        Ok(Some(CopyLimits::new(limits.revision, limits.launch_instances(applies))))
    }
}

pub(in super::super) type CheckedProject = (Option<u64>, ProjectCheck, ProjectResult);

pub(super) struct PendingProject {
    activity_id: OnceLock<String>,
    publication: Option<copies::Publication>,
    moving: Option<String>,
    evidence: bool,
    request: Option<(Option<u64>, ProjectCheck)>,
    deadline: Instant,
    wake: UnixStream,
    result: Receiver<ProjectResult>,
}

impl PendingProject {
    fn send_thread(&self) -> Option<&str> {
        match &self.request.as_ref()?.1 {
            ProjectCheck::Destination { request, .. } => request.send_thread()?.as_deref(),
            ProjectCheck::SendDelegate { request, .. } => match request.as_ref() {
                ClientRequest::Send { thread, .. } => thread.as_deref(),
                _ => None,
            },
            _ => None,
        }
    }

    fn activity(&self) -> Option<(&str, PendingWork, &str)> {
        let (peer, request) = self.request.as_ref()?;
        let (thread, work) = match request {
            ProjectCheck::Automatic { start, .. } if start.recovery_group.is_some() => {
                (start.thread.as_str(), PendingWork::Recovery)
            }
            _ if peer.is_none() => return None,
            ProjectCheck::Side { request, .. } => (request.source.thread.as_str(), PendingWork::Side),
            ProjectCheck::Assign(check) => (check.request.thread.as_str(), PendingWork::Assignment),
            ProjectCheck::Recover(check) => (check.request.thread.as_str(), PendingWork::Recovery),
            _ => (self.send_thread()?, PendingWork::Message),
        };
        Some((
            thread,
            work,
            self.activity_id.get_or_init(|| crate::sys::random_hex(12)),
        ))
    }

    fn matching(&self) -> bool {
        matches!(self.request, Some((_, ProjectCheck::Folders(FolderJob::Match(_)))))
    }

    fn next_matches(pending: &mut [Self], scheduled: &mut bool, now: Instant) -> Option<Vec<String>> {
        let mut deferred = Vec::new();
        for job in pending.iter_mut() {
            if let Some((_, ProjectCheck::Folders(FolderJob::Match(batch)))) = &mut job.request {
                if batch.deferred().is_none() && now >= job.deadline {
                    batch.defer();
                    *scheduled = true;
                }
                deferred.push(batch.deferred()?.to_owned());
            }
        }
        if deferred.len() >= 3 || !Self::has_room(pending, None, false) {
            return None;
        }
        std::mem::take(scheduled).then_some(deferred)
    }

    fn deferred_scans(pending: &mut [Self]) -> Option<BTreeSet<String>> {
        let mut deferred = BTreeSet::new();
        for job in pending {
            if let Some((_, ProjectCheck::Folders(FolderJob::Availability(batch, _)))) = &mut job.request {
                if batch.deferred().is_none() {
                    batch.defer();
                }
                deferred.insert(batch.deferred()?.to_owned());
            }
        }
        (deferred.len() < 3).then_some(deferred)
    }

    fn has_room(pending: &[Self], peer: Option<u64>, evidence: bool) -> bool {
        pending.len() < 8
            && (!evidence || pending.iter().filter(|job| job.evidence).count() < 3)
            && !pending.iter().any(|job| {
                peer.is_some() && job.evidence == evidence && job.request.as_ref().is_some_and(|(id, _)| *id == peer)
            })
    }

    fn keeps_result(&self) -> bool {
        match &self.request {
            Some((_, ProjectCheck::Folders(FolderJob::Create { .. } | FolderJob::Recovery(_)))) => true,
            Some((_, ProjectCheck::Make(pending))) => pending.caller.is_none(),
            _ => false,
        }
    }

    fn timeout_message(&self) -> &'static str {
        match &self.request {
            Some((_, ProjectCheck::Folders(FolderJob::Recovery(job)))) if job.restores() => {
                "Lever is still putting files back. Look at the preview again before retrying."
            }
            Some((_, ProjectCheck::Folders(FolderJob::Recovery(_)))) => {
                "Lever is still checking the recovery point. Try the preview again shortly."
            }
            _ => "Lever is still preparing the folder. Check the project list before retrying.",
        }
    }

    fn deadline(&self) -> Option<Instant> {
        let (peer, check) = self.request.as_ref()?;
        if matches!(check, ProjectCheck::Folders(FolderJob::Match(batch)) if batch.deferred().is_some())
            || matches!(check, ProjectCheck::Folders(FolderJob::Availability(..)))
            || (peer.is_none() && self.keeps_result())
        {
            return None;
        }
        Some(self.deadline)
    }

    pub(super) fn forget(&mut self, peer: u64) {
        if self.request.as_ref().is_some_and(|(id, _)| *id == Some(peer)) {
            if self.keeps_result() {
                if let Some((id, _)) = &mut self.request {
                    *id = None;
                }
            } else {
                self.request = None;
            }
        }
    }

    fn cancel_assignment(&mut self, reason: &str, matches: impl FnOnce(&DelegateGroup) -> bool) -> Option<PeerReply> {
        let (Some(peer), check) = self.request.as_ref()? else {
            return None;
        };
        let (request, incoming, tool) = match check {
            ProjectCheck::ReadRoles { request, bridge, .. } => (request, None, bridge.is_some()),
            ProjectCheck::Assign(check) => (&check.request, check.incoming.as_ref(), check.caller.is_some()),
            _ => return None,
        };
        if !matches(request) {
            return None;
        }
        let reply = if let Some(incoming) = incoming {
            let _ = incoming.reply.send(crowbar_protocol::lever::FleetReport::Stale {});
            None
        } else {
            let message = if tool {
                mcp_result(false, reason.into(), None)
            } else {
                error_reply(ErrorCode::Refused, reason)
            };
            Some(PeerReply {
                peer_id: *peer,
                message,
                subscribe: None,
            })
        };
        self.request = None;
        reply
    }

    fn poll(&mut self, now: Instant, ready: &mut Vec<CheckedProject>, replies: &mut Vec<PeerReply>) -> bool {
        let result = self.result.try_recv();
        let pending = matches!(result, Err(TryRecvError::Empty));
        let timed_out = !self.matching() && self.deadline().is_some_and(|deadline| now >= deadline);
        if pending && timed_out && self.keeps_result() {
            let message = self.timeout_message();
            if let Some((peer, _)) = &mut self.request
                && let Some(peer_id) = peer.take()
            {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply(ErrorCode::ProjectError, message),
                    subscribe: None,
                });
            }
        } else if (!pending || timed_out) && self.request.is_some() {
            let unanswered = || ProjectResult {
                unanswered: true,
                ..ProjectResult::default()
            };
            let result = if timed_out && !self.keeps_result() {
                unanswered()
            } else {
                result.unwrap_or_else(|_| unanswered())
            };
            if let Some((peer, check)) = self.request.take() {
                ready.push((peer, check, result));
            }
        }
        pending
    }
}

impl Service {
    pub(in super::super) fn automatic_copy(&self, thread: &str, cwd: &str) -> Result<Option<AutomaticCopy>, String> {
        let record = self.recorded();
        if !record.in_managed_copy(Some(thread), cwd)? {
            return Ok(None);
        }
        Ok(Some(match record.shared_copy(thread)? {
            Some(crate::store::SharedCopy::Direct) => AutomaticCopy::Direct,
            _ => AutomaticCopy::CheckLimits,
        }))
    }

    pub(in super::super) fn check_held_report_folder(
        &mut self,
        owner: Option<&str>,
        after: &str,
        log: &mut crate::log::Log,
    ) {
        if !self.has_project_check_room()
            || self.instances.projects.iter().any(|pending| {
                matches!(&pending.request, Some((_, ProjectCheck::ReportFolder { report, .. }))
                    if owner.is_none() || report.owner.as_deref() == owner)
            })
        {
            return;
        }
        let cursor = if owner.is_some() {
            after
        } else {
            &self.instances.last_report_folder
        };
        let report = match self.recorded().held_report_folder(cursor, owner) {
            Ok(Some(report)) => report,
            Ok(None) => return,
            Err(error) => return super::super::wire::store_failed(log, error.message()),
        };
        let reserved = match self.recorded().reserved_project_folders() {
            Ok(roots) => roots,
            Err(error) => return super::super::wire::store_failed(log, error.message()),
        };
        if owner.is_none() {
            self.instances.last_report_folder.clone_from(&report.group);
        }
        let check_limits = match self.automatic_copy(&report.thread, &report.folder.path) {
            Ok(copy) => copy == Some(AutomaticCopy::CheckLimits),
            Err(error) => return super::super::wire::store_failed(log, &error),
        };
        self.start_project_check(
            None,
            ProjectCheck::ReportFolder {
                report,
                reserved,
                check_limits,
            },
        );
    }

    pub(in super::super) fn watch_projects(&mut self, peer: u64) {
        self.instances.project_watchers.insert(peer);
        self.instances.next_project_scan.get_or_insert_with(Instant::now);
    }

    pub(in super::super) fn take_project_scan(&mut self) -> Option<BTreeSet<String>> {
        let now = Instant::now();
        if now < self.instances.next_project_scan? {
            return None;
        }
        self.instances.next_project_scan = Some(now + Duration::from_secs(3));
        PendingProject::deferred_scans(&mut self.instances.projects)
    }

    pub(in super::super) fn schedule_project_matches(&mut self) {
        self.instances.match_projects = true;
    }

    pub(in super::super) fn take_project_matches(&mut self) -> Option<Vec<String>> {
        PendingProject::next_matches(
            &mut self.instances.projects,
            &mut self.instances.match_projects,
            Instant::now(),
        )
    }

    pub(in super::super) fn check_project_folders(&mut self, peer: u64, check: ProjectCheck) -> RequestOutcome {
        self.start_project_check(Some(peer), check)
    }

    #[cfg(feature = "test-support")]
    pub(in super::super) fn take_desktop_check_for_test(&mut self) -> Option<impl FnOnce(&mut Self) + use<>> {
        let projects = &mut self.instances.projects;
        let index = projects
            .iter()
            .position(|job| matches!(job.request, Some((_, ProjectCheck::DesktopQuestion(_)))))?;
        let job = projects.remove(index);
        Some(move |service: &mut Self| service.instances.projects.push(job))
    }

    pub(in super::super) fn checking_desktop_question(&self, id: &str) -> bool {
        self.instances
            .projects
            .iter()
            .any(|job| matches!(&job.request, Some((_, ProjectCheck::DesktopQuestion(check))) if check.id == id))
    }

    pub(in super::super) fn checking_automatic_start(&self, thread: &str) -> bool {
        self.instances.projects.iter().any(|job| match &job.request {
            Some((_, ProjectCheck::Automatic { start, .. })) => start.thread == thread,
            Some((_, ProjectCheck::DrainDelegate { thread: target, .. })) => target == thread,
            _ => false,
        })
    }

    pub(in super::super) fn task_start_check(&self, task: &str) -> Option<&StartCheck> {
        self.instances.projects.iter().find_map(|job| match &job.request {
            Some((_, ProjectCheck::StartTask(check))) if check.task == task => Some(check),
            _ => None,
        })
    }

    pub(in super::super) fn delegates_being_checked(&self) -> impl Iterator<Item = &SendDelegate> {
        self.instances.projects.iter().filter_map(|job| match &job.request {
            Some((_, ProjectCheck::SendDelegate { request, .. })) => match request.as_ref() {
                ClientRequest::Send { delegate, .. } => delegate.as_deref(),
                _ => None,
            },
            Some((_, ProjectCheck::Destination { request, .. })) => match request.as_ref() {
                DirectoryRequest::Send(message) => message.delegate.as_deref(),
                DirectoryRequest::Client(_) => None,
            },
            _ => None,
        })
    }

    pub(in super::super) fn returning_children(&self) -> impl Iterator<Item = &String> {
        let checking = self.instances.projects.iter().filter_map(|job| match &job.request {
            Some((_, ProjectCheck::ReadRoles { request, .. })) => Some(request.as_ref()),
            Some((_, ProjectCheck::Assign(check))) => Some(check.request.as_ref()),
            _ => None,
        });
        checking
            .chain(self.preparing_groups())
            .flat_map(|group| &group.assignments)
            .filter_map(|work| work.continue_child.as_ref())
    }

    fn checking_assignments(&self) -> impl Iterator<Item = &AssignmentCheck> {
        let pending = self
            .instances
            .projects
            .iter()
            .filter_map(|job| job.request.as_ref().map(|(_, check)| check));
        let ready = self
            .instances
            .ready_projects
            .as_slice()
            .iter()
            .map(|(_, check, _)| check);
        pending.chain(ready).filter_map(|check| match check {
            ProjectCheck::Assign(check) => Some(check),
            _ => None,
        })
    }

    pub(in super::super) fn pending_choices_for<'a>(
        &'a self,
        request: &'a DelegateGroup,
    ) -> impl Iterator<Item = &'a String> {
        self.checking_assignments()
            .filter(move |check| {
                request.retries.is_empty()
                    || check.request.replaces.is_empty()
                    || check.prepared
                    || check.targets.is_some()
            })
            .map(|check| check.request.as_ref())
            .chain(self.preparing_groups())
            .filter(move |pending| {
                pending.thread == request.thread && (pending.turn != request.turn || pending.key != request.key)
            })
            .flat_map(|pending| pending.retries.values().chain(&pending.replaces))
    }

    pub(in super::super) fn has_pending_assign(&self, thread: &str, turn: u64, key: &str) -> bool {
        self.checking_assignments()
            .map(|check| check.request.as_ref())
            .any(|pending| pending.thread == thread && pending.turn == turn && pending.key != key)
            || self.prepares_another(thread, turn, key)
    }

    pub(in super::super) fn checked_thread_folder(
        &self,
        thread: &str,
        cwd: &str,
        folders: &[Folder],
        checked_copy: Option<&CheckedCopy>,
    ) -> Result<crate::store::ThreadMeta, RequestOutcome> {
        let meta = self
            .recorded()
            .meta(thread)
            .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?
            .ok_or_else(|| error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread}.")))?;
        let copy_matches = match self.recorded().copy_for_thread(thread) {
            Ok(copy) => copy.as_ref() == checked_copy,
            Err(error @ ProjectError::Storage(_)) => {
                return Err(error_outcome(error.code(), error.message()));
            }
            Err(_) => false,
        };
        let copy_folder_ok =
            match self
                .recorded()
                .checked_copy_folder_matches(&meta.cwd, folders, checked_copy.is_some())
            {
                Ok(matches) => matches,
                Err(error @ ProjectError::Storage(_)) => {
                    return Err(error_outcome(error.code(), error.message()));
                }
                Err(_) => false,
            };
        if meta.cwd != cwd
            || !self.recorded().catalog_folder_matches(thread, folders)
            || !copy_matches
            || !copy_folder_ok
        {
            return Err(error_outcome(
                ErrorCode::ProjectError,
                "The working folder changed. Check its location and try again.",
            ));
        }
        Ok(meta)
    }

    pub(in super::super) fn session_matches_folders(&self, thread: &str, folders: &[Folder]) -> bool {
        match self.session_catalog_folder(thread) {
            Some(expected) => expected == FolderFingerprint::checked(folders),
            None => self.thread_harness(thread).is_none_or(|harness| {
                harness.session_for_thread(thread).is_none() || harness.session_process_cwd().is_some()
            }),
        }
    }

    pub(in super::super) fn project_scope(&self, caller: &str, target: &str) -> Option<ProjectScope> {
        let record = self.recorded();
        let project = match record.agent_history_access(caller, target)? {
            crate::store::HistoryAccess::Project(id) => {
                let name = record.action_project(&id).ok()?.name;
                Some((id, name))
            }
            crate::store::HistoryAccess::Parent => None,
            crate::store::HistoryAccess::OwnThread => return None,
        };
        Some(ProjectScope {
            project,
            source: record.meta(caller).ok()??.cwd,
            destination: record.meta(target).ok()??.cwd,
            copies: [
                record.copy_for_thread(caller).ok()?,
                record.copy_for_thread(target).ok()?,
            ],
            revision: self.instances.settings.project_revision(),
            rules: self.project_delegation().to_vec(),
        })
    }

    pub(in super::super) fn has_scope_check_room(&self) -> bool {
        PendingProject::has_room(&self.instances.projects, None, false)
    }

    pub(in super::super) fn check_scope(&mut self, scope: &ProjectScope, caller: &str, target: &str) -> ScopeStart {
        if !self.has_scope_check_room() {
            return ScopeStart::Busy(error_outcome(
                ErrorCode::Refused,
                "Project folders are being checked. Try again shortly.",
            ));
        }
        let checked = ScopeCheck::default();
        let processes = [caller, target].map(|thread| {
            self.thread_harness(thread)
                .and_then(crate::harness::Harness::session_process_cwd)
        });
        let started = self.start_project_check(
            None,
            ProjectCheck::Scope {
                scope: Box::new(scope.clone()),
                processes,
                checked: checked.clone(),
            },
        );
        if started.reply.is_some() {
            ScopeStart::Failed(started)
        } else {
            ScopeStart::Started(checked)
        }
    }

    pub(in super::super) fn changing_project(&self, scope: &crate::store::ArchiveScope) -> bool {
        let project = scope.project.id.as_str();
        let affected = |id: &str| scope.threads.iter().any(|thread| thread.id == id);
        let sending =
            |request: &ClientRequest| matches!(request, ClientRequest::Send { project: Some(id), .. } if id == project);
        self.instances
            .projects
            .iter()
            .filter_map(|job| job.request.as_ref())
            .any(|(_, check)| {
                if check.destination_thread().is_some_and(affected) {
                    return true;
                }
                match check {
                    ProjectCheck::Destination { request, .. } => match request.as_ref() {
                        DirectoryRequest::Client(request) => sending(request),
                        DirectoryRequest::Send(send) => match &send.project {
                            Some(crate::store::ThreadProject::Chosen(id)) => id == project,
                            Some(crate::store::ThreadProject::Matched(ids)) => ids.iter().any(|id| id == project),
                            _ => false,
                        },
                    },
                    ProjectCheck::SendDelegate { request, .. } => sending(request),
                    ProjectCheck::Side { request, .. } => affected(&request.source.thread),
                    ProjectCheck::Make(request) => affected(&request.thread),
                    ProjectCheck::Folders(FolderJob::Move(request, ..)) => {
                        affected(&request.thread) || request.to.project.as_deref() == Some(project)
                    }
                    ProjectCheck::Folders(FolderJob::ForkCopy(plan, ..)) => {
                        affected(&plan.choice.thread) || plan.choice.project == project
                    }
                    ProjectCheck::Folders(
                        FolderJob::Open { project: Some(id), .. } | FolderJob::Choose { project: Some(id), .. },
                    ) => id == project,
                    ProjectCheck::Folders(FolderJob::Recover(request, ..)) => {
                        request.project == project || request.shared.iter().any(|id| id == project)
                    }
                    _ => false,
                }
            })
    }

    pub(in super::super) fn checking_thread_send(&self, thread: &str) -> bool {
        self.instances
            .projects
            .iter()
            .any(|job| job.send_thread() == Some(thread))
    }

    pub(in super::super) fn activity_checks(&self) -> impl Iterator<Item = (&str, PendingWork, &str)> {
        self.instances.projects.iter().filter_map(PendingProject::activity)
    }

    pub(in super::super) fn folder_rules(&self, cwd: String) -> FolderRules {
        FolderRules {
            cwd,
            revision: self.project_revision(),
            rules: self.project_delegation().to_vec(),
        }
    }

    pub(in super::super) fn cancel_recoveries(&mut self, thread: Option<&str>, group: Option<&str>) {
        let mut replies = Vec::new();
        for pending in &mut self.instances.projects {
            if let Some((_, ProjectCheck::Automatic { start, .. })) = &pending.request
                && let Some(id) = &start.recovery_group
                && thread.is_none_or(|thread| thread == start.thread)
                && group.is_none_or(|group| group == id)
            {
                pending.request = None;
                continue;
            }
            if let Some((Some(peer), ProjectCheck::Recover(RecoveryCheck { request, .. }))) = &pending.request
                && thread.is_none_or(|id| id == request.thread)
                && group.is_none_or(|id| id == request.group)
            {
                replies.push(PeerReply {
                    peer_id: *peer,
                    message: error_reply(ErrorCode::Refused, "The assignments were stopped before recovery.")
                        .for_request(request.group.clone()),
                    subscribe: None,
                });
                pending.request = None;
            }
        }
        self.reply_later_all(replies);
    }

    pub(in super::super) fn cancel_checks(&mut self, thread: Option<&str>, turn: Option<u64>) {
        self.cancel_preparing(thread, turn);
        if turn.is_none() {
            self.cancel_linked_checks(thread);
            self.cancel_recoveries(thread, None);
        }
        let mut replies = Vec::new();
        for pending in &mut self.instances.projects {
            if turn.is_none()
                && let Some((Some(peer), ProjectCheck::SendDelegate { request, .. })) = &pending.request
                && let ClientRequest::Send {
                    thread: target,
                    draft_key,
                    ..
                } = request.as_ref()
                && thread.is_none_or(|id| target.as_deref() == Some(id))
            {
                let message = if target.is_some() {
                    "The thread was stopped before this message was sent."
                } else {
                    "The new thread was stopped before it began."
                };
                replies.push(PeerReply {
                    peer_id: *peer,
                    message: error_reply(ErrorCode::Refused, message).for_draft(draft_key.clone()),
                    subscribe: None,
                });
                pending.request = None;
                continue;
            }
            if turn.is_none()
                && let Some((_, ProjectCheck::DrainDelegate { thread: target, .. })) = &pending.request
                && thread.is_none_or(|id| target == id)
            {
                pending.request = None;
                continue;
            }
            if turn.is_none()
                && let Some((Some(peer), ProjectCheck::Destination { request, .. })) = &pending.request
                && let Some(target) = request.send_thread()
                && thread.is_none_or(|id| target.as_deref() == Some(id))
            {
                let message = if target.is_some() {
                    "The thread was stopped before this message was sent."
                } else {
                    "The new thread was stopped before it began."
                };
                replies.push(PeerReply {
                    peer_id: *peer,
                    message: error_reply(ErrorCode::Refused, message).for_draft(request.draft_key()),
                    subscribe: None,
                });
                pending.request = None;
                continue;
            }
            if turn.is_none()
                && let Some((Some(peer), ProjectCheck::Side { request, .. })) = &pending.request
                && thread.is_none_or(|id| id == request.source.thread)
            {
                replies.push(PeerReply {
                    peer_id: *peer,
                    message: error_reply(ErrorCode::Refused, "Side was stopped before it began.")
                        .for_draft(Some(request.draft_key.clone())),
                    subscribe: None,
                });
                pending.request = None;
                continue;
            }
            replies.extend(
                pending.cancel_assignment("The task was stopped before it began.", |request| {
                    thread.is_none_or(|id| id == request.thread)
                        && turn.is_none_or(|n| n == request.turn && !request.is_from_peer())
                }),
            );
        }
        self.reply_later_all(replies);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_role_read_held_for_test(&mut self, peer: u64, work: impl FnOnce(&mut Self)) {
        let reads: Vec<_> = self
            .instances
            .projects
            .extract_if(
                ..,
                |job| matches!(job.request, Some((Some(id), ProjectCheck::ReadRoles { .. })) if id == peer),
            )
            .collect();
        assert_eq!(reads.len(), 1);
        work(self);
        self.instances.projects.splice(..0, reads);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_reminder_admission_for_test(&mut self, thread: &str) -> Option<impl FnOnce(&mut Self) + use<>> {
        let job = self.instances.projects.iter_mut().find(|job| {
            matches!(&job.request, Some((_, ProjectCheck::Automatic { start, .. })) if start.thread == thread && start.reminder.is_some())
        })?;
        let result = job.result.recv_timeout(FOLDER_CHECK_TIME).ok()?;
        let (send, receiver) = mpsc::channel();
        job.result = receiver;
        Some(move |_: &mut Self| {
            let _ = send.send(result);
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::service) fn hold_reminder_result_for_test(
        &mut self,
        thread: &str,
    ) -> Option<(ProjectCheck, ProjectResult, impl FnMut(&mut Self) + use<>)> {
        let job = self.instances.projects.iter_mut().find(|job|
            matches!(&job.request, Some((_, ProjectCheck::Prompt { child, reminder: Some(_), .. })) if child == thread)
        )?;
        let (
            _,
            ProjectCheck::Prompt {
                child,
                turn,
                folders,
                reminder: Some(check),
                ..
            },
        ) = job.request.as_ref()?
        else {
            return None;
        };
        let (child, turn, check) = (child.clone(), *turn, *check);
        let folders = FolderRules {
            cwd: folders.cwd.clone(),
            rules: folders.rules.clone(),
            revision: folders.revision,
        };
        let result = job.result.recv_timeout(FOLDER_CHECK_TIME).ok()?;
        let (hold, receiver) = mpsc::channel();
        job.result = receiver;
        let mut hold = Some(hold);
        let prompt = ProjectCheck::Prompt {
            child,
            turn,
            folders,
            reminder: Some(check),
            needs_checked_folder: false,
        };
        Some((prompt, result, move |service: &mut Self| {
            hold.take();
            service.instances.projects.retain(|job| !matches!(&job.request, Some((_, ProjectCheck::Prompt { reminder: Some(id), .. })) if *id == check));
        }))
    }

    #[cfg(feature = "test-support")]
    pub fn hold_assignment_for_test(&mut self, peer: u64, prepared: bool) -> Option<impl FnOnce(&mut Self) + use<>> {
        let matches = move |job: &PendingProject| {
            matches!(
                &job.request,
                Some((Some(id), ProjectCheck::Assign(check))) if *id == peer && check.prepared == prepared
            )
        };
        let job = self.instances.projects.iter_mut().find(|job| matches(job))?;
        let (send, receiver) = mpsc::channel();
        let result = std::mem::replace(&mut job.result, receiver);
        Some(move |service: &mut Self| {
            let projects = &mut service.instances.projects;
            if let Some(index) = projects.iter().position(matches) {
                let mut job = projects.remove(index);
                job.result = result;
                projects.push(job);
            }
            drop(send);
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_prompt_folder_for_test(&mut self, thread: &str) -> Option<impl FnOnce(&mut Self) + use<>> {
        let projects = &mut self.instances.projects;
        let index = projects
            .iter()
            .position(|job| matches!(&job.request, Some((_, ProjectCheck::Prompt { child, .. })) if child == thread))?;
        let job = projects.remove(index);
        Some(move |service: &mut Self| service.instances.projects.push(job))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_probe_checks_held_for_test(&mut self, work: impl FnOnce(&mut Self)) {
        let checks: Vec<_> = self
            .instances
            .projects
            .extract_if(.., |job| matches!(job.request, Some((_, ProjectCheck::Probe { .. }))))
            .collect();
        assert!(!checks.is_empty());
        work(self);
        self.instances.projects.extend(checks);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::service) fn expire_pending_project_checks_for_test(&mut self) {
        for job in &mut self.instances.projects {
            job.deadline = Instant::now();
            job.result = mpsc::channel().1;
        }
    }

    pub(in crate::service) fn has_project_check_room(&self) -> bool {
        PendingProject::has_room(&self.instances.projects, None, false)
    }

    /// Drops the answer of a folder check for a prompt that goes to another
    /// session.
    pub(in crate::service) fn cancel_prompt_check(&mut self, thread: &str, number: u64) {
        for pending in &mut self.instances.projects {
            pending.request.take_if(|(_, check)| {
                matches!(check,
                    ProjectCheck::Prompt { child, turn, .. } | ProjectCheck::Parent { thread: child, turn, .. }
                    if child == thread && *turn == number)
            });
        }
    }

    pub(in crate::service) fn cancel_group_resume(&mut self, group: &str) {
        for pending in &mut self.instances.projects {
            if let Some((_, ProjectCheck::ResumeGroup { resume, .. } | ProjectCheck::ReleaseGroup(resume))) =
                &mut pending.request
            {
                resume.cancelled |= resume.group == group;
            }
        }
    }

    pub(in crate::service) fn pause_start_checks(&mut self, task: &str, child_thread: Option<&str>) {
        self.end_start_copies(|id| id == task);
        for pending in &mut self.instances.projects {
            pending.request.take_if(|(_, check)| match check {
                ProjectCheck::StartTask(start) => start.task == task,
                ProjectCheck::Prompt { child: thread, .. }
                | ProjectCheck::Parent { thread, .. }
                | ProjectCheck::LaunchPrompt { thread, .. } => Some(thread.as_str()) == child_thread,
                _ => false,
            });
        }
    }

    pub(in crate::service) fn forget_project_check(&mut self, peer: u64) {
        for job in &mut self.instances.projects {
            job.forget(peer);
        }
    }

    fn assignment_binding_check(
        &self,
        check: &ProjectCheck,
        timeout: &mut Duration,
    ) -> Option<impl FnOnce() -> Vec<CheckedInstance> + Send + 'static> {
        let mut ids = BTreeSet::new();
        match check {
            ProjectCheck::Assign(AssignmentCheck { targets, .. })
            | ProjectCheck::StartTask(StartCheck { targets, .. }) => ids.clone_from(&targets.as_ref()?.1),
            ProjectCheck::Recover(RecoveryCheck { request, parent, .. }) => {
                ids.insert(parent.session_instance.clone()?);
                ids.extend(self.recorded().recovery_instances(request).ok()?);
            }
            ProjectCheck::Automatic { start, .. } if start.recovery_group.is_some() => {
                ids.insert(start.instance.clone());
            }
            _ => {
                let turn = match check {
                    ProjectCheck::Discussion { call, .. } => call.caller.turn,
                    ProjectCheck::Prompt { turn, .. }
                    | ProjectCheck::ResumeGroup { turn, .. }
                    | ProjectCheck::Steer { turn, .. } => *turn,
                    _ => return None,
                };
                let child = check.destination_thread()?;
                let instance = self.limited_slot(child)?.0;
                if let Some(parent) = self.recovery_parent_instance(child, turn) {
                    ids.insert(parent.into());
                } else if !matches!(check, ProjectCheck::ResumeGroup { .. })
                    && self.limited_verification(instance) != Some(crate::factory::LimitedVerification::Store)
                {
                    return None;
                }
                ids.insert(instance.into());
            }
        }
        let mut accounts = Vec::new();
        let mut stores = Vec::new();
        for id in ids {
            let Some(instance) = self.instance_config(&id).filter(|inst| inst.enabled) else {
                continue;
            };
            match crate::factory::limited_verification(instance.kind) {
                Some(crate::factory::LimitedVerification::Account) => {
                    let runner = self.instances.probe_runner.as_ref()?;
                    *timeout += crate::probe::ACCOUNT_CHECK_BUDGET;
                    accounts.push((id, runner.account_check(instance.clone())));
                }
                Some(crate::factory::LimitedVerification::Store) => {
                    #[cfg(any(test, feature = "test-support"))]
                    let config = self.instances.discovery_instance_for_test(instance).into_owned();
                    #[cfg(not(any(test, feature = "test-support")))]
                    let config = instance.clone();
                    stores.push(config);
                }
                None => {}
            }
        }
        if accounts.is_empty() && stores.is_empty() {
            return None;
        }
        let keyring = self.instances.keyring();
        let current = self.instances.settings.check_on_worker();
        let revision = self.project_revision();
        let probes = self.instance_probe_generation();
        Some(move || {
            let accounts = accounts
                .into_iter()
                .map(|(id, check)| (id, VerifiedBinding::Account(check())));
            let stores = stores.into_iter().filter_map(|config| {
                let key = crate::factory::limited_store(&config, |variables| {
                    let values = if variables.is_empty() {
                        Vec::new()
                    } else {
                        keyring.read_env(&config.id, variables).ok()?
                    };
                    Some(crate::settings::to_harness_config_with_secrets(&config, &values))
                })?;
                Some((config.id, VerifiedBinding::Store(key)))
            });
            let answers = accounts
                .chain(stores)
                .map(|(instance, binding)| CheckedInstance {
                    instance,
                    revision,
                    probes,
                    binding,
                })
                .collect();
            if current() { answers } else { Vec::new() }
        })
    }

    pub(in super::super) fn time_for_copies(&self, check: &AssignmentCheck) -> Option<Instant> {
        let arrived = check.caller.as_ref()?.arrived;
        let accounts = check.targets.iter().flat_map(|(_, instances)| instances).filter(|id| {
            self.instance_config(id).is_some_and(|instance| {
                crate::factory::limited_verification(instance.kind)
                    == Some(crate::factory::LimitedVerification::Account)
            })
        });
        let after = FOLDER_CHECK_TIME
            + check.version_check_time()
            + crate::probe::ACCOUNT_CHECK_BUDGET * accounts.count() as u32
            + ANSWER_TIME;
        Some(arrived + crate::mcp::BRIDGE_LONG_CALL_TIMEOUT.saturating_sub(after))
    }

    fn retry_job(&self, check: &ProjectCheck) -> Option<(String, PathBuf, PathBuf)> {
        let ProjectCheck::Destination { request, cwd, .. } = check else {
            return None;
        };
        let DirectoryRequest::Send(request) = request.as_ref() else {
            return None;
        };
        request.retry.as_ref()?.at?;
        let thread = request.thread.as_deref()?;
        if self.session_catalog_folder(thread).is_some() {
            return None;
        }
        let job = self.session_wait(thread)?;
        let process = self.thread_harness(thread)?.session_process_cwd()?;
        Some((job.wait.clone(), PathBuf::from(cwd), process))
    }

    pub(in super::super) fn start_project_check(
        &mut self,
        peer: Option<u64>,
        mut check: ProjectCheck,
    ) -> RequestOutcome {
        let retry_job = self.retry_job(&check);
        let process_cwd = match &check {
            ProjectCheck::Automatic { start, .. } if start.copy.is_some() => self
                .thread_harness(&start.thread)
                .and_then(crate::harness::Harness::session_process_cwd),
            ProjectCheck::LaunchPrompt { thread: child, .. }
            | ProjectCheck::Prompt { child, .. }
            | ProjectCheck::ResumeGroup { child, .. }
            | ProjectCheck::Parent { thread: child, .. }
            | ProjectCheck::Result { thread: child, .. } => self
                .thread_harness(child)
                .and_then(crate::harness::Harness::session_process_cwd),
            ProjectCheck::Side { .. }
            | ProjectCheck::DesktopQuestion(_)
            | ProjectCheck::Discussion { .. }
            | ProjectCheck::Capability(_)
            | ProjectCheck::ThreadImage { .. }
            | ProjectCheck::Image(_)
            | ProjectCheck::ImagePrompt { .. } => check
                .destination_thread()
                .and_then(|thread| self.thread_harness(thread))
                .and_then(crate::harness::Harness::session_process_cwd),
            ProjectCheck::Steer { request, .. } => request
                .thread
                .as_deref()
                .and_then(|child| self.thread_harness(child))
                .and_then(crate::harness::Harness::session_process_cwd),
            _ => None,
        };
        let evidence = matches!(check, ProjectCheck::Evidence { .. });
        let pending = &self.instances.projects;
        let moving = match &check {
            ProjectCheck::Make(request) => Some(request.thread.clone()),
            ProjectCheck::Folders(FolderJob::Move(request, ..)) => Some(request.thread.clone()),
            ProjectCheck::Folders(FolderJob::ForkCopy(plan, ..)) => Some(plan.choice.thread.clone()),
            _ => None,
        };
        if moving.is_some() && pending.iter().any(|job| job.moving == moving) {
            return error_outcome(
                if matches!(check, ProjectCheck::Folders(_)) {
                    ErrorCode::ProjectError
                } else {
                    ErrorCode::Working
                },
                "Lever is already preparing a folder for this thread.",
            );
        }
        if !PendingProject::has_room(pending, peer, evidence) {
            return error_outcome(
                match &check {
                    ProjectCheck::Folders(_) | ProjectCheck::Destination { .. } => ErrorCode::ProjectError,
                    ProjectCheck::Fleet { .. } | ProjectCheck::Prompt { reminder: Some(_), .. } => ErrorCode::Working,
                    ProjectCheck::Assign(check) if check.incoming.is_some() => ErrorCode::Working,
                    _ => ErrorCode::Refused,
                },
                "Project folders are being checked. Try again shortly.",
            );
        }
        let automatic = matches!(
            check,
            ProjectCheck::Automatic { .. } | ProjectCheck::DrainDelegate { .. }
        );
        let failed = || {
            error_outcome(
                if automatic {
                    ErrorCode::Refused
                } else {
                    ErrorCode::ProjectError
                },
                "Lever could not check the project folders.",
            )
        };
        let Ok((wake, signal)) = UnixStream::pair() else {
            return failed();
        };
        let (tx, result) = mpsc::channel();
        let (mut cwd, mut folders) = check.folders();
        let mut parents = Vec::new();
        if let ProjectCheck::Prompt { child, turn, .. }
        | ProjectCheck::LaunchPrompt {
            thread: child, turn, ..
        } = &check
        {
            let record = self.recorded();
            let owners = match record.assignment_parents(child, *turn) {
                Ok(owners) => owners,
                Err(ProjectError::Refused(message)) => {
                    return match self.record().hold_assignment_return(child, *turn) {
                        Ok(reason) => error_outcome(ErrorCode::Refused, reason.as_deref().unwrap_or(message)),
                        Err(error) => error_outcome(ErrorCode::StorageError, &error),
                    };
                }
                Err(error) => return error_outcome(error.code(), error.message()),
            };
            for owner in owners {
                let meta = match record.meta(&owner.child.thread) {
                    Ok(Some(meta)) => meta,
                    Ok(None) => return failed(),
                    Err(error) => return error_outcome(ErrorCode::StorageError, &error),
                };
                let copy = match record.copy_for_thread(&owner.child.thread) {
                    Ok(copy) => copy,
                    Err(error) => return error_outcome(error.code(), error.message()),
                };
                parents.push(AssignmentFolder {
                    process: self
                        .thread_harness(&owner.child.thread)
                        .and_then(crate::harness::Harness::session_process_cwd),
                    folders: self.folder_rules(meta.cwd),
                    owner,
                    copy,
                });
            }
        }
        let reminder = matches!(check, ProjectCheck::Prompt { reminder: Some(_), .. });
        let parent_roots = if parents.is_empty() {
            None
        } else {
            let roots = match self.recorded().reserved_project_folders() {
                Ok(roots) => roots,
                Err(error) if reminder => return error_outcome(error.code(), error.message()),
                Err(_) => return failed(),
            };
            self.catalog_needs_folder(&roots).then_some(roots)
        };
        let image_folders = matches!(
            &check,
            ProjectCheck::Launch {
                require_images: true,
                ..
            }
        )
        .then(|| self.project_capability_paths().collect::<Vec<_>>());
        let limits = match check.copy_message_cwd(self) {
            Ok(folder) => folder.map(|folder| self.folder_rules(folder.to_owned())),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        if let Some(limits) = &limits {
            cwd = Some(PathBuf::from(&limits.cwd));
            folders = limits.rules.iter().map(|rule| PathBuf::from(&rule.folder)).collect();
        }
        let destination = match &mut check {
            ProjectCheck::Automatic { start, reserved } => reserved.take().map(|roots| (start.cwd.clone(), roots)),
            ProjectCheck::ReportFolder { report, reserved, .. } => {
                Some((report.folder.path.clone(), std::mem::take(reserved)))
            }
            ProjectCheck::Parent {
                cwd,
                continuation: true,
                ..
            } => match self.recorded().reserved_project_folders() {
                Ok(roots) => Some((cwd.clone(), roots)),
                Err(_) => return failed(),
            },
            ProjectCheck::Destination { cwd, reserved, .. }
            | ProjectCheck::Capture { cwd, reserved, .. }
            | ProjectCheck::Catalog { cwd, reserved }
            | ProjectCheck::Probe { cwd, reserved, .. } => Some((cwd.clone(), std::mem::take(reserved))),
            ProjectCheck::DrainDelegate {
                needs_checked_folder,
                folders: FolderRules { cwd, .. },
                ..
            }
            | ProjectCheck::Prompt {
                needs_checked_folder,
                folders: FolderRules { cwd, .. },
                ..
            } => match self.recorded().reserved_project_folders() {
                Ok(roots) => (*needs_checked_folder || self.catalog_needs_folder(&roots)).then(|| (cwd.clone(), roots)),
                Err(error) if reminder => return error_outcome(error.code(), error.message()),
                Err(_) => return failed(),
            },
            ProjectCheck::Capability(check)
            | ProjectCheck::ThreadImage { folders: check, .. }
            | ProjectCheck::Image(check)
            | ProjectCheck::ImagePrompt { folders: check, .. }
                if check.thread().is_some() =>
            {
                match self.recorded().reserved_project_folders() {
                    Ok(roots) => Some((check.cwd.clone(), roots)),
                    Err(_) => return failed(),
                }
            }
            ProjectCheck::Targets { cwd, .. }
            | ProjectCheck::Handoff {
                folders: FolderRules { cwd, .. },
                ..
            }
            | ProjectCheck::Fleet {
                folders: FolderRules { cwd, .. },
                ..
            }
            | ProjectCheck::SendDelegate {
                folders: FolderRules { cwd, .. },
                ..
            }
            | ProjectCheck::Side {
                folders: FolderRules { cwd, .. },
                ..
            }
            | ProjectCheck::Recover(RecoveryCheck {
                folders: FolderRules { cwd, .. },
                ..
            })
            | ProjectCheck::Assign(AssignmentCheck {
                folders: FolderRules { cwd, .. },
                ..
            })
            | ProjectCheck::StartTask(StartCheck {
                folders: FolderRules { cwd, .. },
                ..
            })
            | ProjectCheck::DesktopQuestion(DesktopCheck {
                next: Some((_, FolderRules { cwd, .. })),
                ..
            })
            | ProjectCheck::ResumeGroup {
                folders: FolderRules { cwd, .. },
                ..
            }
            | ProjectCheck::Discussion {
                folders: FolderRules { cwd, .. },
                ..
            }
            | ProjectCheck::Steer {
                folders: FolderRules { cwd, .. },
                ..
            } => match self.recorded().reserved_project_folders() {
                Ok(roots) => self.catalog_needs_folder(&roots).then(|| (cwd.clone(), roots)),
                Err(_) => return failed(),
            },
            _ => None,
        };
        let checked_folders: Option<Vec<_>> = match &check {
            ProjectCheck::ReleaseGroup(resume) => Some(
                resume
                    .waiting
                    .iter()
                    .zip(&resume.checked)
                    .map(|((child, _), (rules, result))| (child, rules, result))
                    .collect(),
            ),
            ProjectCheck::DesktopQuestion(DesktopCheck {
                next: None, completed, ..
            }) => Some(
                completed
                    .iter()
                    .map(|(owner, rules, result)| (&owner.child, rules, result))
                    .collect(),
            ),
            _ => None,
        };
        let release = if let Some(checked_folders) = checked_folders {
            let Ok(roots) = self.recorded().reserved_project_folders() else {
                return failed();
            };
            let mut pending = Vec::new();
            for (child, rules, checked) in checked_folders {
                let Some(folder) = checked.folder() else {
                    return failed();
                };
                pending.push(ResumeFolder {
                    folder: folder.clone(),
                    process: self
                        .thread_harness(&child.thread)
                        .and_then(crate::harness::Harness::session_process_cwd),
                    copy: checked.checked_copy.clone(),
                    rules: rules.rules.iter().map(|rule| PathBuf::from(&rule.folder)).collect(),
                    matches: checked.matches().unwrap_or_default().to_vec(),
                });
            }
            Some((pending, roots))
        } else {
            None
        };
        let scope = match &check {
            ProjectCheck::Scope { scope, processes, .. } => Some((scope.clone(), processes.clone())),
            _ => None,
        };
        let record = self.recorded();
        let destination_copy = match (check.first_copy(), check.destination_thread()) {
            (Some((project, id)), _) => record
                .managed_copy(project, id)
                .and_then(|copy| Ok((Some(record.free_copy(&copy)?), Some((copy, true))))),
            (None, Some(thread)) => record.copy_for_thread(thread).map(|copy| (None, copy)),
            (None, None) if let ProjectCheck::Targets { cwd, .. } = &check => {
                record.copy_in_path(cwd).map(|copy| (None, copy))
            }
            (None, None) => Ok((None, None)),
        };
        let (beside_first, destination_copy) = match destination_copy {
            Ok(copy) => copy,
            Err(error) => return error_outcome(error.code(), error.message()),
        };
        let job = match &check {
            ProjectCheck::Folders(job) => Some(job.clone()),
            _ => None,
        };
        let actions = match &mut check {
            ProjectCheck::Actions(job) => Some((std::mem::take(job), self.instances.settings.check_on_worker())),
            _ => None,
        };
        let launch_settings = matches!(check, ProjectCheck::Launch { .. } | ProjectCheck::LaunchPrompt { .. })
            .then(|| self.instances.settings.check_on_worker());
        let target = match &check {
            ProjectCheck::Make(request) => {
                let maker = if request.caller.is_some() {
                    match self.recorded().agent_project_folders(&request.thread) {
                        Ok(working_folders) => ProjectMaker::Agent { working_folders },
                        Err(error) => return error_outcome(error.code(), error.message()),
                    }
                } else {
                    ProjectMaker::Person
                };
                let copies = match self.recorded().copies_directory() {
                    Ok(path) => path,
                    Err(error) => return error_outcome(error.code(), error.message()),
                };
                Some((request.target.clone(), request.reserved.clone(), maker, copies))
            }
            _ => None,
        };
        let launch_roots = match &check {
            ProjectCheck::Launch { .. } | ProjectCheck::LaunchPrompt { .. } | ProjectCheck::Scope { .. } => {
                match self.recorded().reserved_project_folders() {
                    Ok(roots) => Some(roots),
                    Err(error) => return error_outcome(error.code(), error.message()),
                }
            }
            _ => None,
        };
        let other_working_folders = match &check {
            ProjectCheck::Launch {
                source,
                copy: Some(copy),
                ..
            } => {
                let caller = source.as_ref().map(|s| s.thread.as_str());
                match self.recorded().other_working_folders(copy, caller) {
                    Ok(paths) => paths,
                    Err(error) => return error_outcome(error.code(), error.message()),
                }
            }
            _ => None,
        };
        let (source, copy) = match &mut check {
            ProjectCheck::Launch { source, copy, .. } => (source.take(), copy.take()),
            _ => (None, None),
        };
        let reopening = match &job {
            Some(FolderJob::ReopenCopy(copy)) => Some(copy.clone()),
            _ => other_working_folders.as_ref().and(copy.as_ref()).cloned(),
        };
        let (publication, retry) = reopening
            .as_deref()
            .and_then(|copy| self.saved_publication(copy, source.as_ref().map(|s| s.thread.as_str())))
            .unzip();
        if publication.is_some() && wake.set_nonblocking(true).is_err() {
            return failed();
        }
        let require_real = matches!(
            check,
            ProjectCheck::Launch { .. }
                | ProjectCheck::LaunchPrompt { .. }
                | ProjectCheck::Side { .. }
                | ProjectCheck::Recover(_)
                | ProjectCheck::Assign(_)
                | ProjectCheck::Fleet { .. }
                | ProjectCheck::Handoff { .. }
                | ProjectCheck::StartTask(_)
                | ProjectCheck::Prompt { .. }
                | ProjectCheck::ResumeGroup { .. }
                | ProjectCheck::DesktopQuestion(_)
                | ProjectCheck::Discussion { .. }
                | ProjectCheck::Steer { .. }
                | ProjectCheck::Parent { .. }
                | ProjectCheck::Result { .. }
        );
        let task_copies = match &check {
            ProjectCheck::Assign(AssignmentCheck { copies, .. }) => copies.clone(),
            ProjectCheck::StartTask(StartCheck { copy, .. }) => copy.iter().map(|copy| (**copy).clone()).collect(),
            _ => Vec::new(),
        };
        let task_copies = if task_copies.is_empty() {
            None
        } else {
            match self.recorded().reserved_project_folders() {
                Ok(roots) => Some((task_copies, roots)),
                Err(error) => return error_outcome(error.code(), error.message()),
            }
        };
        let mut timeout = match &check {
            ProjectCheck::Folders(FolderJob::Recovery(job)) if job.restores() => FILE_RESTORE_TIME,
            _ => FOLDER_CHECK_TIME,
        };
        let binding_check = self.assignment_binding_check(&check, &mut timeout);
        let compare_by = match &check {
            ProjectCheck::Assign(assignment) if assignment.request.alternatives && !assignment.copies.is_empty() => {
                timeout += assignment.version_check_time();
                Some(Instant::now() + timeout)
            }
            _ => None,
        };
        let observed = match &check {
            ProjectCheck::Evidence { .. } => cwd.clone(),
            ProjectCheck::Prompt { child, .. } => match self.recorded().folder_beside_copy(child) {
                Ok(folder) => folder.map(PathBuf::from).or_else(|| cwd.clone()),
                Err(error) => return error_outcome(ErrorCode::StorageError, &error),
            },
            _ => None,
        };
        let role_read = match &mut check {
            ProjectCheck::Targets { .. } | ProjectCheck::DrainDelegate { saved: true, .. } => Some(None),
            ProjectCheck::SendDelegate { request, .. }
                if matches!(request.as_ref(),
                    ClientRequest::Send { delegate: Some(delegate), .. }
                        if matches!(delegate.as_ref(), crowbar_protocol::lever::SendDelegate::Saved { .. })
                ) =>
            {
                Some(None)
            }
            ProjectCheck::ReadRoles { reads, .. } => Some(Some(std::mem::take(reads))),
            _ => None,
        }
        .map(|reads| (self.pending_actions().definition_home(), reads));
        let paired = matches!(
            &check,
            ProjectCheck::Fleet { .. } | ProjectCheck::Assign(AssignmentCheck { incoming: Some(_), .. })
        );
        let settings = self.instances.settings.path().map(Path::to_path_buf);
        let deadline = Instant::now() + timeout;
        if std::thread::Builder::new()
            .spawn(move || {
                let home = PathBuf::from(super::super::wire::default_cwd());
                let instances = binding_check.map_or_else(Vec::new, |check| check());
                let publication = reopening
                    .as_deref()
                    .map_or(Ok(()), |copy| copies::recover(copy, retry, &signal, deadline));
                let folders_result = job.map(|job| publication.clone().and_then(|()| job.run(&home)));
                let actions = actions.and_then(|(job, check_settings)| job.verify(&home, check_settings));
                let prepared =
                    target.map(|(target, reserved, maker, copies)| target.prepare(&home, &reserved, maker, &copies));
                let observation = observed
                    .as_deref()
                    .map(|path| Observation::take(path, settings.as_deref(), super::super::wire::unix_now()));
                let mut resolved = if evidence || publication.is_err() {
                    None
                } else {
                    resolve(cwd, &folders, require_real, process_cwd)
                };
                let image_matches = image_folders.and_then(|paths| {
                    let verified = resolved.as_ref()?.folder.as_ref()?;
                    if paths.is_empty() {
                        return Some(Vec::new());
                    }
                    let check = resolve(Some(PathBuf::from(&verified.cwd)), &paths, true, None)?;
                    (check.folder.as_ref()? == verified).then_some(check.matches)
                });
                let other_working_folders = other_working_folders.filter(|paths| {
                    copy.as_ref()
                        .is_some_and(|copy| !crate::project::copies::used_through_alias(copy, paths))
                });
                let checked_copy = destination_copy.or_else(|| copy.map(|copy| (copy, true)));
                let destination = match &launch_roots {
                    Some(_) if let Err(error) = publication => Some(Err(error)),
                    Some(roots) => resolved
                        .as_mut()
                        .and_then(|check| check.launch_folders(&home, roots, checked_copy.as_ref(), &folders))
                        .map(Ok),
                    None if beside_first
                        .as_ref()
                        .zip(checked_copy.as_ref())
                        .is_some_and(|(paths, (copy, _))| crate::project::copies::used_through_alias(copy, paths)) =>
                    {
                        Some(Err(ProjectError::Invalid(
                            "Another thread already uses this copy. Choose a different copy.".into(),
                        )))
                    }
                    None => destination.map(|(path, reserved)| {
                        destination_folders(
                            &path,
                            &home,
                            &reserved,
                            checked_copy.as_ref(),
                            &folders,
                            resolved.as_mut(),
                        )
                    }),
                };
                let verified_job = retry_job.and_then(|(job, path, process)| {
                    let folders = destination.as_ref()?.as_ref().ok()?;
                    let running = resolve(Some(path), &[], false, Some(process))?.folder?;
                    folders
                        .session
                        .first()?
                        .is(&running.cwd, &running.identity)
                        .then_some(job)
                });
                let scope = scope
                    .zip(launch_roots.as_ref())
                    .and_then(|((scope, processes), roots)| scope.resolve(processes, &home, roots));
                let (source, source_matches) = source
                    .zip(launch_roots)
                    .and_then(|(source, roots)| {
                        let mut caller = resolve(Some(source.cwd), &folders, true, source.process)?;
                        let checked = caller.launch_folders(&home, &roots, source.copy.as_ref(), &folders)?;
                        Some((checked.session, caller.matches))
                    })
                    .unwrap_or_default();
                let copies = task_copies.map_or_else(BTreeMap::new, |(copies, roots)| {
                    let checked = |copy: ProjectCopy| {
                        let folders = check_task_copy(&copy, &home, &roots, &folders, compare_by);
                        (copy.id, folders)
                    };
                    copies.into_iter().map(checked).collect()
                });
                let resume_valid = release
                    .is_some_and(|(pending, roots)| pending.into_iter().all(|folder| folder.current(&home, &roots)));
                let paired_source = checked_copy
                    .as_ref()
                    .filter(|_| paired)
                    .map_or_default(|(copy, _)| Folder::ancestors(&copy.source.path));
                let _ = tx.send(ProjectResult {
                    roster: role_read
                        .map(|(home, reads)| crate::agent_home::Roster::read(home.as_deref(), reads.as_deref())),
                    unanswered: false,
                    resume_valid,
                    parents: parents
                        .into_iter()
                        .map(|parent| parent.check(&home, parent_roots.as_deref()))
                        .collect(),
                    instances,
                    actions,
                    launch_settings_current: launch_settings.is_some_and(|check| check()),
                    image_matches,
                    destination,
                    checked_copy,
                    paired_source,
                    verified_job,
                    limits,
                    prepared,
                    source,
                    source_matches,
                    other_working_folders: other_working_folders.or(beside_first),
                    scope,
                    resolved,
                    observation,
                    copies,
                    folders: folders_result,
                });
                drop(signal);
            })
            .is_err()
        {
            return failed();
        }
        self.instances.projects.push(PendingProject {
            activity_id: OnceLock::new(),
            publication,
            moving,
            evidence,
            request: Some((peer, check)),
            deadline,
            wake,
            result,
        });
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(in super::super) fn project_check_fds(&self) -> impl Iterator<Item = RawFd> {
        self.instances.projects.iter().map(|p| p.wake.as_raw_fd())
    }

    pub(in super::super) fn reopening_copy(&self, id: &str) -> bool {
        self.instances.projects.iter().any(|job| {
            matches!(&job.request, Some((_, ProjectCheck::Folders(FolderJob::ReopenCopy(copy)))) if copy.id == id)
        })
    }

    pub(in super::super) fn next_project_check(&self) -> Option<Duration> {
        self.instances
            .projects
            .iter()
            .filter_map(PendingProject::deadline)
            .chain(self.instances.next_project_scan)
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            .min()
    }

    pub(in super::super) fn collect_project_results(&mut self) {
        self.instances.ready_projects = self.checked_projects().into_iter();
    }

    pub(in super::super) fn next_project_result(&mut self) -> Option<CheckedProject> {
        self.instances.ready_projects.next()
    }

    pub(in super::super) fn checked_projects(&mut self) -> Vec<CheckedProject> {
        let mut ready = Vec::new();
        let now = Instant::now();
        let mut replies = Vec::new();
        for job in &self.instances.projects {
            if let Some(publication) = &job.publication {
                publication.answer(self, &job.wake, job.request.is_some() && now < job.deadline);
            }
        }
        self.instances
            .projects
            .retain_mut(|job| job.poll(now, &mut ready, &mut replies));
        self.reply_later_all(replies);
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stalled_scan_defers_only_the_project_being_checked_and_returns_no_stale_neighbors() {
        let folders = FolderJob::availability(
            ["a-slow", "b-local"]
                .into_iter()
                .map(|id| (id.into(), crate::project::ProjectPaths::default()))
                .collect(),
        );
        let mut jobs = [PendingProject {
            activity_id: OnceLock::new(),
            publication: None,
            moving: None,
            evidence: false,
            request: Some((None, ProjectCheck::Folders(folders.clone()))),
            deadline: Instant::now(),
            wake: UnixStream::pair().unwrap().0,
            result: mpsc::channel().1,
        }];
        for _ in 0..2 {
            assert_eq!(
                PendingProject::deferred_scans(&mut jobs),
                Some(BTreeSet::from(["a-slow".into()]))
            );
        }
        let CheckedFolders::Availability(changes) = folders.run(Path::new("/home/person")).unwrap() else {
            panic!()
        };
        assert_eq!(changes.keys().collect::<Vec<_>>(), ["a-slow"]);
    }

    #[test]
    fn a_slow_folder_has_a_deadline_and_cannot_block_unrelated_matches() {
        let start = Instant::now();
        let now = start + Duration::from_secs(5);
        let (tx, result) = mpsc::channel();
        let folders = FolderJob::Match(vec!["/work/slow".into(), "/work/local".into()].into());
        let pending = PendingProject {
            activity_id: OnceLock::new(),
            publication: None,
            moving: None,
            evidence: false,
            request: Some((None, ProjectCheck::Folders(folders.clone()))),
            deadline: now,
            wake: UnixStream::pair().unwrap().0,
            result,
        };
        assert_eq!(pending.deadline(), Some(now));
        let mut jobs = [pending];
        let mut scheduled = false;
        assert!(PendingProject::next_matches(&mut jobs, &mut scheduled, start).is_none());
        assert_eq!(
            PendingProject::next_matches(&mut jobs, &mut scheduled, now),
            Some(vec!["/work/slow".into()])
        );
        assert!(jobs[0].deadline().is_none());
        assert!(PendingProject::next_matches(&mut jobs, &mut scheduled, now).is_none());
        tx.send(ProjectResult {
            folders: Some(folders.run(Path::new("/home/person"))),
            ..Default::default()
        })
        .unwrap();
        let mut ready = Vec::new();
        assert!(!jobs[0].poll(now, &mut ready, &mut Vec::new()));
        let Some(Ok(CheckedFolders::Matches(paths))) = ready.pop().unwrap().2.folders else {
            panic!("late folder was not checked");
        };
        assert_eq!(paths.keys().collect::<Vec<_>>(), ["/work/slow"]);
    }

    #[test]
    fn a_bridge_move_expires_without_reusing_its_worker_or_applying_a_late_result() {
        let now = Instant::now();
        let (tx, result) = mpsc::channel();
        let request = ProjectMove {
            thread: "t-book".into(),
            target: ProjectTarget::Exact("/work/Book".into()),
            reserved: Vec::new(),
            caller: Some(ProjectCaller {
                auth: String::new(),
                turn: 1,
                token: String::new(),
                session: None,
            }),
            expected: ProjectSource {
                cwd: "/work".into(),
                turn: Some(1),
                instance: "opencode".into(),
                session: None,
                mode: "ask-first".into(),
            },
        };
        let mut job = PendingProject {
            activity_id: OnceLock::new(),
            publication: None,
            moving: Some(request.thread.clone()),
            evidence: false,
            request: Some((Some(12), ProjectCheck::Make(Box::new(request)))),
            deadline: now,
            wake: UnixStream::pair().unwrap().0,
            result,
        };
        let mut ready = Vec::new();
        let mut replies = Vec::new();
        assert!(job.poll(now, &mut ready, &mut replies));
        assert_eq!(job.moving.as_deref(), Some("t-book"));
        let (peer, _, result) = ready.pop().unwrap();
        assert_eq!(peer, Some(12));
        assert!(result.prepared.is_none());
        tx.send(ProjectResult {
            prepared: Some(Ok(PreparedProject {
                maker: ProjectMaker::Agent {
                    working_folders: Default::default(),
                },
                cwd: "/work/Book".into(),
                created: false,
                enclosing: Vec::new(),
                folder: crate::project::Folder {
                    path: "/work/Book".into(),
                    identity: "1:2".into(),
                },
            })),
            ..Default::default()
        })
        .unwrap();
        assert!(!job.poll(now, &mut ready, &mut replies));
        assert!(ready.is_empty() && replies.is_empty());
    }

    #[test]
    fn three_stalled_batches_leave_room_for_the_person_and_resume_after_one_returns() {
        let now = Instant::now();
        let mut jobs = (0..3)
            .map(|i| PendingProject {
                activity_id: OnceLock::new(),
                publication: None,
                moving: None,
                evidence: false,
                request: Some((
                    None,
                    ProjectCheck::Folders(FolderJob::Match(vec![format!("/work/{i}")].into())),
                )),
                deadline: now,
                wake: UnixStream::pair().unwrap().0,
                result: mpsc::channel().1,
            })
            .collect::<Vec<_>>();
        let mut scheduled = false;
        assert!(PendingProject::next_matches(&mut jobs, &mut scheduled, now).is_none());
        assert!(scheduled && jobs.iter().all(|job| job.deadline().is_none()));
        assert!(PendingProject::has_room(&jobs, Some(11), false));
        jobs.remove(0);
        assert_eq!(
            PendingProject::next_matches(&mut jobs, &mut scheduled, now),
            Some(vec!["/work/1".into(), "/work/2".into()])
        );
    }

    #[test]
    fn creation_keeps_its_result_past_the_reply_deadline() {
        for already_finished in [false, true] {
            let (tx, result) = mpsc::channel();
            let now = Instant::now();
            let mut job = PendingProject {
                activity_id: OnceLock::new(),
                publication: None,
                moving: None,
                evidence: false,
                request: Some((
                    Some(7),
                    ProjectCheck::Folders(FolderJob::Create {
                        path: "/work/Book".into(),
                        copies: "/state/copies".into(),
                        reserved: vec![],
                    }),
                )),
                deadline: now,
                wake: UnixStream::pair().unwrap().0,
                result,
            };
            let mut ready = Vec::new();
            let mut replies = Vec::new();
            if !already_finished {
                assert!(job.poll(now, &mut ready, &mut replies));
                assert_eq!(replies.len(), 1);
                assert_eq!(replies[0].peer_id, 7);
                assert!(job.deadline().is_none());
                assert!(job.poll(now, &mut ready, &mut replies));
                assert!(ready.is_empty());
            }
            tx.send(ProjectResult {
                folders: Some(Ok(CheckedFolders::Opened {
                    folder: crate::project::Folder {
                        path: "/work/Book".into(),
                        identity: "1:2".into(),
                    },
                    project: None,
                })),
                ..Default::default()
            })
            .unwrap();
            assert!(!job.poll(now, &mut ready, &mut replies));
            assert_eq!(replies.len(), usize::from(!already_finished));
            let (peer, _, result) = ready.pop().unwrap();
            assert_eq!(peer, already_finished.then_some(7));
            assert!(matches!(
                result.folders,
                Some(Ok(CheckedFolders::Opened { project: None, .. }))
            ));
        }
    }

    #[test]
    fn task_evidence_checks_have_a_separate_share_of_the_worker_limit() {
        let job = |peer, evidence| PendingProject {
            activity_id: OnceLock::new(),
            publication: None,
            moving: None,
            evidence,
            request: Some((
                Some(peer),
                if evidence {
                    ProjectCheck::Evidence {
                        child: "child".into(),
                        task: "task".into(),
                        cwd: "/work".into(),
                    }
                } else {
                    ProjectCheck::Save {
                        revision: 0,
                        expected: vec![],
                        projects: vec![],
                    }
                },
            )),
            deadline: Instant::now(),
            wake: UnixStream::pair().unwrap().0,
            result: mpsc::channel().1,
        };
        let mut pending = vec![job(1, false), job(2, false), job(3, false)];
        assert!(PendingProject::has_room(&pending, Some(1), true));
        assert!(!PendingProject::has_room(&pending, Some(1), false));
        pending.push(job(1, true));
        assert!(!PendingProject::has_room(&pending, Some(1), true));
        pending.push(job(2, true));
        pending.push(job(3, true));
        pending[5].forget(3);
        assert!(!PendingProject::has_room(&pending, Some(4), true));
        assert!(PendingProject::has_room(&pending, Some(4), false));
        pending[5] = job(4, false);
        pending.push(job(5, false));
        pending.push(job(6, false));
        assert!(!PendingProject::has_room(&pending, Some(7), true));
        assert!(!PendingProject::has_room(&pending, None, false));
    }
}
