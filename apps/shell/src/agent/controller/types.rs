// SPDX-License-Identifier: MIT
mod drafts;
mod goals;
mod navigation;
mod notes;

pub(crate) use drafts::{
    DraftArchive, DraftPlace, DraftWorkspace, LinkedDraft, LinkedSubmission, RecheckDraft, SecretLabel, Submission,
};
pub(crate) use goals::{
    GoalAction, GoalCopies, GoalPasteErrors, GoalPlace, GoalTarget, GoalWords, PairedGoalAction, StagedGoal,
};
pub(super) use navigation::ProjectOrder;
pub(crate) use navigation::{DrawerHistory, Selection};
pub(crate) use notes::NoteAction;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

use super::super::types::{
    AgentCommand, Mark, Request, RequestQuestion, ShareRequest, human_app_name, is_terminal_app,
};
use crate::agent::slash::Run;
use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, ShareAllowance, Snapshot};
pub(crate) use crate::compositor::{ShareKind, ShareScope, YoloDuration};
use crowbar_protocol::lever::{
    RecoveryScope, SHARE_KIND_DISPLAY, SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW, Switches,
};
use crowbar_protocol::quote::{MAX_PATH_CHARS, MAX_TITLE_CHARS, MAX_URL_CHARS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PasteFailure {
    Incomplete,
    TooLong,
}

#[derive(Debug)]
pub(super) struct DiscardedDraft {
    pub(super) index: usize,
    pub(super) row: UnsentThreadDraft,
    pub(super) quotes: Vec<StagedQuote>,
    pub(super) images: Vec<StagedImage>,
    pub(super) documents: Vec<StagedDocument>,
    pub(super) secrets: Vec<SecretLabel>,
    pub(super) delegate: Option<crowbar_protocol::lever::TurnDelegate>,
    pub(super) workspace: Option<DraftWorkspace>,
}

/// Active clipboard Share mode shown in the composer for the current thread (or new thread).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ClipboardShareMode {
    #[default]
    Off,
    Once,
    Allowance,
}

/// Which composer Share popover is currently open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShareMenuKind {
    Clipboard,
    Visual,
    Use,
}

/// A pinned visual Share target: either a specific Fulcrum window ID or a display name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum VisualShareTarget {
    Window(String),
    Display(String),
}

impl VisualShareTarget {
    pub(crate) fn kind(&self) -> ShareKind {
        match self {
            VisualShareTarget::Window(_) => ShareKind::Window,
            VisualShareTarget::Display(_) => ShareKind::Display,
        }
    }

    pub(crate) fn use_kind(&self) -> ShareKind {
        match self {
            VisualShareTarget::Window(_) => ShareKind::UseWindow,
            VisualShareTarget::Display(_) => ShareKind::UseDisplay,
        }
    }

    pub(crate) fn target(&self) -> &str {
        match self {
            VisualShareTarget::Window(id) => id,
            VisualShareTarget::Display(name) => name,
        }
    }

    pub(crate) fn from_kind_target(kind: &str, target: String) -> Option<Self> {
        match kind {
            SHARE_KIND_WINDOW if !target.is_empty() => Some(VisualShareTarget::Window(target)),
            SHARE_KIND_DISPLAY if !target.is_empty() => Some(VisualShareTarget::Display(target)),
            _ => None,
        }
    }

    pub(crate) fn from_use_kind_target(kind: &str, target: String) -> Option<Self> {
        match kind {
            SHARE_KIND_USE_WINDOW if !target.is_empty() => Some(VisualShareTarget::Window(target)),
            SHARE_KIND_USE_DISPLAY if !target.is_empty() => Some(VisualShareTarget::Display(target)),
            _ => None,
        }
    }
}

/// Active visual (Window or Display) Share mode shown in the composer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum VisualShareMode {
    #[default]
    Off,
    Once(VisualShareTarget),
    Allowance(VisualShareTarget),
}

impl VisualShareMode {
    pub(crate) fn target(&self) -> Option<&VisualShareTarget> {
        match self {
            VisualShareMode::Off => None,
            VisualShareMode::Once(t) | VisualShareMode::Allowance(t) => Some(t),
        }
    }

    pub(crate) fn is_allowance(&self) -> bool {
        matches!(self, VisualShareMode::Allowance(_))
    }
}

pub(crate) use crowbar_protocol::settings_bridge::AGENT_APP_ID as WINDOW_APP_ID;

/// One live non-Agent window available for visual sharing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShareableWindow {
    pub(crate) personal: bool,
    pub(crate) id: String,
    pub(crate) app_id: String,
    pub(crate) title: String,
    pub(crate) workspace: i32,
    pub(crate) output: String,
}

impl ShareableWindow {
    pub(crate) fn is_terminal(&self) -> bool {
        is_terminal_app(&self.app_id)
    }

    pub(crate) fn short_label(&self) -> String {
        if self.is_terminal() {
            return "Terminal".into();
        }
        let app = human_app_name(&self.app_id);
        if !app.is_empty() {
            app
        } else if !self.title.trim().is_empty() {
            self.title.trim().to_string()
        } else {
            self.id.clone()
        }
    }

    pub(crate) fn detail_label(&self) -> Option<String> {
        let title = self.title.trim();
        let short = self.short_label();
        (!title.is_empty() && title != short && title != self.app_id.trim()).then(|| title.to_string())
    }
}

/// Parameters for granting a human-verified Share to Fulcrum over the shell control channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShareGrant {
    pub(crate) thread: String,
    pub(crate) kind: ShareKind,
    pub(crate) target: Option<String>,
    pub(crate) scope: ShareScope,
    /// Optional single-use token binding a `"once"` grant to one exact send or
    /// inline Share card request.
    pub(crate) token: Option<String>,
    /// Given to a recording. A share for once then pays for no capture.
    pub(crate) for_recording: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskPlace {
    Answer,
    Assignment,
    Parent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum IntegrationChoice {
    Copy(String),
    Compare,
    Chosen(String),
    Keep(String),
    Preview,
    Reselect,
    Apply(String),
    History(Option<String>),
    Review(String),
    Recover {
        point: String,
        preview: String,
    },
    Check {
        point: String,
        script: String,
        revision: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FolderAction {
    Integrate(IntegrationChoice),
    Manage,
    Compare { thread: String, group: String },
    RefreshVersions,
    ToggleVersion { review: String, task: String },
    OpenVersion { review: String, task: String },
    SaveVersions { review: String },
    Review(crowbar_protocol::lever::ReviewCopies),
    ConfirmRemoval { confirmation: String, discard: bool },
    Show,
    ShowFork,
    More,
    Branches,
    RecoveryPoints,
    Root(String),
    Folder,
    Create(crowbar_protocol::lever::CopyStart),
    Choose(String),
    Cancel,
    Retry,
    Check,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DraftRecovery {
    Folder(Box<crowbar_protocol::lever::RecoverProjectFolder>),
    ChooseDestination(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShowGuidance {
    Hidden,
    Summary,
    Everything,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum BriefPlace {
    Turn(u64),
    Prompt { subagent: String, message: usize },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum RetryChoice {
    #[default]
    Now,
    At(i64),
    Choose,
    Move(Box<crowbar_protocol::lever::RetryMove>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RetryStage {
    Ask,
    Pick,
    Confirm,
    Sent,
}

#[derive(Clone, Debug)]
pub(super) struct PendingRetry {
    pub(super) turn: u64,
    pub(super) choice: RetryChoice,
    pub(super) repeat: bool,
    pub(super) stage: RetryStage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UndoAction {
    Choose,
    Select(RecoveryScope),
    TakeBack(String),
    Apply(String),
    Retry,
    Cancel,
}

/// Actions triggered by the person from the Agent drawer's controls and shortcuts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ThreadAction {
    BackFromSide,
    SideChoices(Option<usize>),
    Side {
        thread: String,
        quote: Option<Box<SideQuote>>,
    },
    AddToConversation {
        thread: String,
        quote: Box<SideQuote>,
    },
    Fork {
        thread: String,
        point: crowbar_protocol::lever::ForkPoint,
    },
    EditMessage {
        thread: String,
        point: crowbar_protocol::lever::ForkPoint,
    },
    CopyMessage {
        thread: String,
        point: crowbar_protocol::lever::ForkPoint,
    },
    WorkFolder(FolderAction),
    OpenOrigin {
        thread: String,
        point: crowbar_protocol::lever::ForkPoint,
    },
    List,
    New,
    CheckDelivery(String),
    ProjectConversation(String),
    OpenConversation {
        project: String,
        thread: String,
    },
    NewInProject(String),
    LauncherPrompt {
        text: String,
        send: bool,
    },
    FocusProject(Option<String>),
    MoveProject {
        project: String,
        up: bool,
    },
    RecentProjects,
    RemoveProject(String),
    UpdateProject(Box<crowbar_protocol::lever::UpdateProject>),
    Goal(GoalAction),
    Note(NoteAction),
    FindDestination {
        new_thread: bool,
    },
    SetDestination(Option<String>),
    LaunchIn(Option<Box<crowbar_protocol::lever::ProjectSummary>>),
    RetryLaunch(String),
    DismissLaunch(String),
    Open(String),
    VisitActivity(String),
    OpenRequest(crowbar_protocol::lever::RequestLink),
    OpenDecision(crowbar_protocol::lever::DecisionLink),
    BackFromVisit,
    BackFromList,
    OpenAssignment {
        thread: String,
        turn: u64,
    },
    Archive,
    FinishThread {
        thread: String,
        finished: bool,
    },
    RestoreThread(String),
    PairedThreads,
    Archived,
    ArchivedProject(String),
    ArchivedThread(String),
    PreviewProjectArchive(String),
    ConfirmProjectArchive {
        project: String,
        revision: String,
    },
    RestoreProject {
        project: String,
        archive: String,
    },
    UndoOrganization,
    DismissUndo,
    AddProject,
    HiddenProjects,
    CloneProject,
    ReviewClone,
    ConfirmClone,
    EditClone,
    CancelClone,
    OpenClone,
    InspectProject(String),
    ReviewAction {
        action: std::sync::Arc<crate::agent::types::SavedAction>,
        copy: Option<String>,
    },
    ViewRun(u64),
    OpenProjectFolder {
        project: String,
        index: usize,
        path: String,
        app: crowbar_protocol::launcher::FolderApp,
    },
    AskMove(Option<std::sync::Arc<str>>),
    SetMoveExcerpt(String),
    MoveConversation,
    StartFresh,
    UndoMove,
    RecoverFolder(String),
    RecoverDraft(DraftRecovery),
    BrowseRecovery {
        locate: bool,
    },
    ConfirmRecovery,
    AskChooseProject,
    ChooseProject(Option<String>),
    AskMakeProject,
    CancelMakeProject,
    ConfirmMakeProject,
    PickProjectPlace(String),
    BrowseProjectParent,
    ToggleProjectBrowse,
    BrowseProjectDir(String),
    UseProjectFolder(String),
    AskDelete,
    AnswerClosing {
        thread: String,
        revision: String,
        end: bool,
    },
    Delete,
    CancelDelete,
    /// Name a thread from its row in the list.
    Rename {
        thread: String,
        title: String,
    },
    /// Have a Model write a thread's title again.
    RegenerateTitle(String),
    /// Show a thread as not looked at since its last turn ended.
    MarkUnread(String),
    /// Archive a thread from its row, whichever thread is in front.
    ArchiveThread(String),
    /// Ask before deleting a thread from its row.
    AskDeleteThread(String),
    /// Copy a thread's folder, the thread as Markdown, or its ID.
    Copy {
        thread: String,
        what: CopyWhat,
    },
    SignIn(Option<String>),
    AskRetry(u64),
    RetryChoice(u64, RetryChoice),
    ConfirmRetryMove(u64),
    CancelRetry,
    RetryTurn {
        turn: u64,
        repeat: bool,
    },
    ContinueTurn(u64),
    OpenSettings {
        page: Option<String>,
    },
    Act(String),
    /// Show all of what an act gave, or its first lines again.
    ActWhole(String),
    /// Show all of a settled request's questions and answers, or their first lines again.
    RequestWhole(String),
    /// Expand or collapse one grouped work-burst summary row.
    WorkBurst(String),
    /// Expand or collapse one settled reasoning trace row.
    Thought(String),
    Brief(BriefPlace),
    BriefWhole(BriefPlace),
    /// Load the next page of a truncated reasoning trace from Lever.
    ReadThought {
        thread: String,
        turn: u64,
        thought: String,
    },
    OpenGeneratedImage(crowbar_protocol::lever::OpenGeneratedImage),
    OpenVideo(crowbar_protocol::lever::VideoRequest),
    /// Load the next page of a truncated act detail from Lever.
    ReadAct {
        thread: String,
        turn: u64,
        act: String,
        subagent: Option<String>,
    },
    Context(u64),
    UndoFiles(UndoAction),
    ChangeView,
    Changes {
        thread: String,
        turn: u64,
        file: Option<u32>,
    },
    /// Open or close a native subagent in the right-side pane.
    Subagent(String),
    /// Return from a delegated child to its parent thread and open a native subagent there.
    OpenParentSubagent {
        parent: String,
        subagent: String,
    },
    /// Close the right-side native subagent pane.
    CloseSubagent,
    StopSubagent(crate::agent::types::SubagentTarget),
    MessageSubagent(crate::agent::types::SubagentTarget),
    LoadHistory(crowbar_protocol::lever::HistoryLink),
    EarlierTurns,
    TaskDetails(String),
    Guidance {
        thread: String,
        show: ShowGuidance,
    },
    AskRepeat(crowbar_protocol::lever::RecoverTasks),
    CancelRepeat,
    RecoverTasks(crowbar_protocol::lever::RecoverTasks),
    AskPromotion(String),
    ConfirmPromotion(String),
    CancelPromotion,
    CheckEvidence(String),
    CopyRevision(String),
    DraftRecheck(String),
    ClearRecheck(String),
    TaskSource {
        child: String,
        target: TaskPlace,
    },
    ReadAnswer {
        thread: String,
        turn: u64,
    },
    /// Fold or show again what the thread waits for, over the message box.
    Waits,
    /// Collapse or expand the active turn's `Working for <elapsed>` live footer.
    ToggleLiveFooter(u64),
    ToggleSubagentFooter(String),
    /// Stop a specific delegated child thread from the unified `Waiting` row.
    StopWaitingChild(String),
    /// Interrupt the active turn from an in-turn waiting command in the unified `Waiting` row.
    StopWaitingTurn,
    StopRunning(String),
    /// Open or close the menu of a thread's further actions, in its header.
    HeaderMenu,
    /// Take back a message that waits behind a turn.
    Unqueue(String),
    /// End a wait that outlasts its turn.
    EndWait(String),
    /// Toggle the composer's Clipboard Share popover.
    ToggleShareMenu,
    /// Pick one-shot or thread Allowance clipboard sharing from the composer.
    PickClipboardShare(ClipboardShareMode),
    /// Switch off the active clipboard Share or Allowance in one click.
    ClearClipboardShare,
    /// Take back what the desktop plays from the current thread's recordings.
    ClearDesktopSoundShare,
    /// Toggle the composer's Window/Display Share popover.
    ToggleVisualShareMenu,
    /// Highlight a specific window or display inside the open Visual Share popover.
    SelectVisualTarget(VisualShareTarget),
    /// Pick one-shot or thread Allowance sharing for a specific window or display.
    PickVisualShare {
        target: VisualShareTarget,
        scope: ShareScope,
    },
    /// Switch off the active visual Share or Allowance(s) in one click.
    ClearVisualShare,
    /// Revoke one specific visual Allowance target on the current thread.
    RevokeVisualAllowance(VisualShareTarget),
    /// Toggle the composer's Use Share popover.
    ToggleUseShareMenu,
    /// Pick turn-scoped (`Once`) or thread Allowance use sharing for a window or display.
    PickUseShare {
        target: VisualShareTarget,
        scope: ShareScope,
    },
    /// Switch off all active/staged use Shares on the current thread in one click.
    ClearUseShare,
    /// Revoke one specific active use Share (allowance or live turn-use) on the current thread.
    RevokeUseShare(VisualShareTarget),
    /// Resume an unsent new-thread draft row by its local draft ID.
    OpenDraft(String),
    /// Discard an unsent new-thread draft row by its local draft ID.
    DiscardDraft(String),
}

impl ThreadAction {
    pub(crate) fn project_settings(project: &str) -> Self {
        Self::OpenSettings {
            page: Some(crowbar_protocol::lever::project_settings_page(project)),
        }
    }
}

/// Where a quote came from: a window, the clipboard, or a place in a thread.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct QuoteSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thread: Option<crate::agent::quote_place::QuotePlace>,
    pub(crate) app_id: Option<String>,
    pub(crate) title: Option<String>,
    #[serde(skip)]
    pub(crate) window_id: Option<String>,
    pub(crate) workspace: Option<u32>,
    pub(crate) url: Option<String>,
    pub(crate) file_path: Option<String>,
    pub(crate) line_start: Option<u32>,
    pub(crate) line_end: Option<u32>,
    pub(crate) page: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timestamp_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timestamp_end_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) region: Option<crowbar_protocol::quote::QuoteRegion>,
    pub(crate) from_clipboard: bool,
}

impl QuoteSource {
    pub(crate) fn from_thread(place: crate::agent::quote_place::QuotePlace) -> Self {
        Self {
            thread: Some(place),
            ..Self::default()
        }
    }

    pub(crate) fn is_native_document(&self) -> bool {
        !self.from_clipboard && self.app_id.as_deref().is_some_and(Self::is_document_app)
    }

    pub(crate) fn is_document_app(app: &str) -> bool {
        matches!(
            app,
            "com.crowbaros.Files" | "com.crowbaros.Editor" | "com.crowbaros.Transfer" | "com.crowbaros.Viewer"
        )
    }

    fn app_label(&self) -> Option<String> {
        let raw = sanitize_single_line(self.app_id.as_deref()?);
        if raw.is_empty() {
            return None;
        }
        let lower = raw.to_ascii_lowercase();
        if lower == crate::catalog::AGENT_CHROME {
            return Some(crate::catalog::unlisted_name(&lower).to_string());
        }
        if let Some(host) = crowbar_actions::apps::web_app_host(&raw) {
            return Some(host.to_string());
        }
        if lower.starts_with("google-chrome") || lower == "chrome" {
            return Some("Chrome".to_string());
        }
        if lower.contains("chromium") || lower.starts_with("chrome-") {
            return Some("Chromium".to_string());
        }
        if lower == "foot" || lower == "footclient" {
            return Some("Terminal".to_string());
        }
        let tail = raw.rsplit('.').next().unwrap_or(&raw);
        let mut chars = tail.chars();
        let first = chars.next()?;
        Some(format!("{}{}", first.to_uppercase(), chars.as_str()))
    }

    fn clean_title(&self) -> Option<String> {
        let raw = sanitize_single_line(self.title.as_deref()?);
        if raw.is_empty() {
            return None;
        }
        let stripped = raw
            .strip_suffix(" - Chromium")
            .or_else(|| raw.strip_suffix(" — Chromium"))
            .or_else(|| raw.strip_suffix(" - Google Chrome"))
            .or_else(|| raw.strip_suffix(" — Google Chrome"))
            .unwrap_or(&raw)
            .trim();
        (!stripped.is_empty()).then(|| stripped.to_string())
    }

    pub(crate) fn displayable_file_path(path: &str) -> bool {
        !path.trim().is_empty() && path.chars().count() <= MAX_PATH_CHARS && !path.chars().any(char::is_control)
    }

    fn clean_file_ref(&self) -> Option<String> {
        use std::fmt::Write as _;
        let mut out = self
            .file_path
            .as_deref()
            .filter(|p| Self::displayable_file_path(p))?
            .to_owned();
        if let Some(start) = self.line_start.filter(|&n| n > 0) {
            match self.line_end.filter(|&end| end > start) {
                Some(end) => {
                    let _ = write!(out, ":{start}-{end}");
                }
                None => {
                    let _ = write!(out, ":{start}");
                }
            }
        }
        Some(out)
    }

    fn file_card_detail(&self) -> Option<String> {
        use std::fmt::Write as _;
        let path = self.file_path.as_deref().filter(|p| Self::displayable_file_path(p))?;
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            return None;
        }
        let base = trimmed.rsplit('/').next().unwrap_or(trimmed);
        let mut out = base.to_string();
        if let Some(start) = self.line_start.filter(|&n| n > 0) {
            match self.line_end.filter(|&end| end > start) {
                Some(end) => {
                    let _ = write!(out, ":{start}-{end}");
                }
                None => {
                    let _ = write!(out, ":{start}");
                }
            }
        } else if let Some(page) = self.page.filter(|&n| n > 0) {
            let _ = write!(out, " p.{page}");
        }
        Some(out)
    }

    fn visual_location(&self) -> Vec<String> {
        let mut location = Vec::new();
        if let Some(start) = self.timestamp_ms {
            location.push(match self.timestamp_end_ms {
                Some(end) => format!("{start}–{end} ms"),
                None => format!("{start} ms"),
            });
        }
        if let Some(r) = self.region {
            location.push(format!("{} × {} px at {}, {}", r.width, r.height, r.x, r.y));
        }
        location
    }

    pub(crate) fn review_label(&self) -> String {
        let mut label = if self.is_native_document()
            && let Some(path) = self.clean_file_ref()
            && let Some(app) = self.app_label()
        {
            match self.page.filter(|&n| n > 0) {
                Some(page) => format!("{app}\n{path} p.{page}"),
                None => format!("{app}\n{path}"),
            }
        } else {
            self.card_label()
        };
        for location in self.visual_location() {
            label.push_str(" · ");
            label.push_str(&location);
        }
        label
    }

    pub(crate) fn card_label(&self) -> String {
        if let Some(place) = &self.thread {
            return truncate_chars(place.name(), 64);
        }
        if self.from_clipboard {
            return "From clipboard".to_string();
        }
        let app = self.app_label();
        let detail = self.clean_title().or_else(|| self.file_card_detail());
        let raw = match (app, detail) {
            (Some(a), Some(t)) if !a.eq_ignore_ascii_case(&t) => format!("{a} · {t}"),
            (Some(a), _) => a,
            (None, Some(t)) => t,
            (None, None) => "External".to_string(),
        };
        truncate_chars(&raw, 64)
    }

    pub(crate) fn markdown_header(&self) -> Option<String> {
        if let Some(place) = &self.thread {
            return place.header();
        }
        if self.from_clipboard {
            return Some("From clipboard:".to_string());
        }
        let app = self.app_label();
        let title = self.clean_title().map(|t| truncate_chars(&t, MAX_TITLE_CHARS));
        let subject = match (app, title) {
            (Some(a), Some(t)) if !a.eq_ignore_ascii_case(&t) => format!("{a} — {t}"),
            (Some(a), _) => a,
            (None, Some(t)) => t,
            (None, None) => String::new(),
        };
        let mut coords = Vec::new();
        if let Some(id) = self
            .window_id
            .as_deref()
            .map(sanitize_single_line)
            .filter(|s| !s.is_empty())
        {
            coords.push(format!("window id: {id}"));
        }
        if let Some(app_id) = self
            .app_id
            .as_deref()
            .map(sanitize_single_line)
            .filter(|s| !s.is_empty())
        {
            coords.push(format!("app_id: {app_id}"));
        }
        if let Some(ws) = self.workspace {
            coords.push(format!("workspace: {ws}"));
        }
        if let Some(url) = self.url.as_deref().map(sanitize_single_line).filter(|s| !s.is_empty()) {
            coords.push(format!("url: {}", truncate_chars(&url, MAX_URL_CHARS)));
        }
        if let Some(file_ref) = self.clean_file_ref() {
            coords.push(format!("file: {file_ref}"));
        }
        if let Some(page) = self.page.filter(|&n| n > 0) {
            coords.push(format!("page: {page}"));
        }
        coords.extend(self.visual_location());
        if subject.is_empty() && coords.is_empty() {
            return None;
        }
        if coords.is_empty() {
            Some(format!("From {subject}:"))
        } else if subject.is_empty() {
            Some(format!("From ({}):", coords.join(", ")))
        } else {
            Some(format!("From {subject} ({}):", coords.join(", ")))
        }
    }
}

fn sanitize_single_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = true;
    for ch in text.chars() {
        if matches!(ch, '\n' | '\r' | '\t' | ' ') {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else if !ch.is_control() {
            out.push(ch);
            last_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// One PNG image staged inside a quote card or composer draft before sending to Lever.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StagedImage {
    pub(crate) id: u64,
    pub(crate) mime_type: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) label: Option<String>,
    pub(crate) data_base64: std::sync::Arc<str>,
    pub(crate) source_path: Option<String>,
}

/// One local document staged in the composer attachment strip before sending to Lever.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StagedDocument {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) canonical_path: String,
    pub(crate) size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StagedSecret {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) missing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DraftIntake {
    PasteText,
    PrivatePaste,
    SecretForm,
    PasteFiles,
    Attach,
    Reference,
}

#[derive(Default)]
pub(crate) struct SkippedAtLimit {
    first: Option<String>,
    more: usize,
}

impl SkippedAtLimit {
    pub(crate) fn record(&mut self, name: &str) {
        if self.first.is_some() {
            self.more += 1;
        } else {
            let label = sanitize_single_line(name);
            self.first = Some(truncate_chars(if label.is_empty() { "file" } else { &label }, 80));
        }
    }

    pub(crate) fn notice(self, kind: &str, limit: usize) -> Option<String> {
        let first = self.first?;
        let others = if self.more == 0 {
            String::new()
        } else {
            format!(" and {} more", self.more)
        };
        Some(format!("{kind} limit reached ({limit}). Skipped “{first}”{others}."))
    }
}

/// Snapshot of already-staged attachment counts, source paths, and labels for worker intake.
#[derive(Clone, Debug, Default)]
pub(crate) struct IntakeContext {
    pub(crate) existing_image_count: usize,
    pub(crate) existing_document_count: usize,
    pub(crate) existing_image_paths: HashSet<String>,
    pub(crate) existing_document_paths: HashSet<String>,
    pub(crate) existing_image_labels: Vec<String>,
}

/// Destination for a global quote staged from outside the drawer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QuoteTarget {
    Thread(String),
    Draft(String),
    NewThread,
    Conversation {
        project: Box<crowbar_protocol::lever::ProjectSummary>,
        thread: Option<String>,
    },
    NewInProject(Box<crowbar_protocol::lever::ProjectSummary>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuoteChoice {
    pub(crate) target: QuoteTarget,
    pub(crate) title: String,
    pub(crate) detail: String,
    pub(super) project: Option<String>,
}

/// Where a quote is staged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum QuoteAt {
    /// The thread or draft in view, or a new draft when neither is.
    #[default]
    Current,
    /// A destination the person chose, where later quotes go first.
    Chosen(QuoteTarget),
}

/// A quote to stage: what it quotes, the person's comment, where it came
/// from and its pictures.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct QuoteInput {
    pub(crate) at: QuoteAt,
    pub(crate) preview: String,
    pub(crate) markdown: String,
    pub(crate) is_code: bool,
    pub(crate) code_language: Option<String>,
    pub(crate) comment: String,
    pub(crate) source: Option<QuoteSource>,
    pub(crate) images: Vec<StagedImage>,
}

pub(super) struct NewStagedQuote {
    pub(super) target: QuoteTarget,
    pub(super) preview: String,
    pub(super) markdown: String,
    pub(super) is_code: bool,
    pub(super) code_language: Option<String>,
    pub(super) comment: String,
    pub(super) source: Option<QuoteSource>,
    pub(super) images: Vec<StagedImage>,
    pub(super) set_sticky: bool,
}

/// One quoted excerpt paired with an optional comment, staged above the message box.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StagedQuote {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) conversation: Option<String>,
    pub(crate) id: u64,
    pub(crate) preview: String,
    pub(crate) markdown: String,
    pub(crate) is_code: bool,
    pub(crate) code_language: Option<String>,
    pub(crate) comment: String,
    pub(crate) source: Option<QuoteSource>,
    pub(crate) images: Vec<StagedImage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SideQuote {
    pub(crate) preview: String,
    pub(crate) markdown: String,
    pub(crate) is_code: bool,
    pub(crate) code_language: Option<String>,
    pub(crate) place: Option<crate::agent::quote_place::QuotePlace>,
}

/// An unsent new thread with typed text or staged quotes, shown as a `Draft` row at the top of the thread list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UnsentThreadDraft {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) conversation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) side: Option<Box<crowbar_protocol::lever::SideSource>>,
    pub(crate) project: Option<crowbar_protocol::lever::ProjectSummary>,
    pub(crate) effort: Option<String>,
    #[serde(default, skip_serializing_if = "Switches::is_empty")]
    pub(crate) switches: Switches,
    pub(crate) mode: Option<String>,
    pub(crate) id: String,
    pub(crate) text: String,
    pub(crate) fallback_title: Option<String>,
    #[serde(default)]
    pub(crate) inherited_instance: bool,
    pub(crate) instance: Option<String>,
    pub(crate) model: Option<String>,
}

impl UnsentThreadDraft {
    pub(crate) fn for_side(id: String, source: crowbar_protocol::lever::SideSource, text: String) -> Self {
        Self {
            instance: Some(source.instance.clone()),
            model: Some(source.model.clone()),
            effort: Some(source.effort.clone()),
            side: Some(Box::new(source)),
            id,
            text,
            ..Default::default()
        }
    }

    pub(crate) fn project_in<'a>(
        &'a self,
        projects: &'a [crowbar_protocol::lever::ProjectSummary],
    ) -> Option<&'a crowbar_protocol::lever::ProjectSummary> {
        match &self.side {
            Some(side) => projects.iter().find(|p| side.project.as_deref() == Some(p.id.as_str())),
            None => self.project.as_ref(),
        }
    }

    pub(crate) fn folder(&self) -> Option<&str> {
        self.side
            .as_deref()
            .map(|s| s.cwd.as_str())
            .or_else(|| self.project.as_ref().map(|p| p.primary.as_str()))
    }

    /// First non-empty trimmed line of the draft text (or first quote fallback), used as the row's title.
    pub(crate) fn title(&self) -> String {
        self.text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.fallback_title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "New thread".to_string())
    }
}

/// What of a thread its row's menu copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyWhat {
    /// The folder the thread works in.
    Path,
    /// The thread as Markdown: its title, then each message and its answer.
    Thread,
    /// The thread's ID.
    Id,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PendingQuestionDraft {
    pub(crate) ignored: crowbar_spelling::IgnoredWords,
    pub(crate) selected: Vec<String>,
    pub(crate) custom: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingQuestionSnapshot {
    pub(crate) thread: String,
    pub(crate) request_id: String,
    pub(crate) question_index: usize,
    pub(crate) question_count: usize,
    pub(crate) active_question: RequestQuestion,
    pub(crate) selected_options: Vec<String>,
    pub(crate) custom_answer: String,
    pub(crate) input_notice: Option<String>,
    pub(crate) collapsed: bool,
    pub(crate) can_advance: bool,
    pub(crate) is_last_question: bool,
    pub(crate) is_complete: bool,
    pub(crate) sending: bool,
    pub(crate) dismissible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PendingAskKind {
    QuestionPrompt {
        prompt: String,
    },
    Question(PendingQuestionSnapshot),
    Request {
        request: Request,
        subagent_title: Option<String>,
        sending: Option<String>,
    },
    Share {
        request: ShareRequest,
        sending: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingAskSnapshot {
    pub(crate) link: crowbar_protocol::lever::RequestLink,
    pub(crate) kind: PendingAskKind,
    pub(crate) collapsed: bool,
    pub(crate) pending_count: usize,
}

impl PendingAskSnapshot {
    pub(crate) fn private_request(&self) -> Option<&crowbar_protocol::lever::SecretRequest> {
        match &self.kind {
            PendingAskKind::Request {
                request, sending: None, ..
            } if request.private() && !self.collapsed => request.secret.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn thread_request(&self) -> Option<&crowbar_protocol::lever::ThreadRequest> {
        match &self.kind {
            PendingAskKind::Request {
                request, sending: None, ..
            } if request.chooses_thread() && !self.collapsed => request.choice.as_deref(),
            _ => None,
        }
    }

    pub(crate) fn note_request(&self) -> Option<&crowbar_protocol::lever::NoteDraft> {
        match &self.kind {
            PendingAskKind::Request {
                request, sending: None, ..
            } if request.suggests_note() && !self.collapsed => request.note.as_deref(),
            _ => None,
        }
    }

    pub(crate) fn needs_height(&self) -> bool {
        self.thread_request().is_some() || self.note_request().is_some()
    }

    pub(crate) fn same_request(&self, other: &Self) -> bool {
        self.link == other.link && self.kind == other.kind
    }
}

/// Which focusable element inside the Agent drawer should hold keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusTarget {
    Surface,
    SubagentInput,
    List,
    Composer,
    Request,
    TaskDecision,
    ProjectName,
    ProjectRemote,
    ProjectParent,
    ProjectFolder,
    Branches,
    RecoveryPoints,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ListPlace {
    pub(crate) expanded: HashSet<String>,
    pub(crate) details: HashSet<String>,
    pub(crate) pages: std::collections::HashMap<String, usize>,
    pub(crate) offset: i32,
    pub(crate) focus: Option<String>,
    pub(crate) filter: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReadingPlace {
    pub(crate) message: Option<crowbar_protocol::lever::ForkMessage>,
    pub(crate) offset: i32,
    pub(crate) turn: u64,
    pub(crate) distance: i32,
    pub(crate) height: i32,
    pub(crate) at_bottom: bool,
    pub(crate) composer: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LinkedAction {
    Machines,
    Back,
    Address(String),
    Input(String),
    Inspect,
    Link,
    ReviewUnlink(String),
    Unlink,
    RecoverDraft(usize),
    CopyDraft,
    ReviewDiscard,
    DiscardDraft,
    Visit(String),
    Search,
    More,
    Open(String),
    Refresh,
    Earlier,
    Stop,
    Compose,
    Edit(String),
    Images,
    Send,
    Resolve,
    Revise,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PairedAction {
    Refresh,
    Back,
    Address(String),
    Input(String),
    Connect,
    Local(String),
    DeleteArchive(String),
    Read { pairing: String, thread: String },
    Earlier,
    Latest,
    Choose(String),
    Review(String),
    Confirm(u64),
    More(Option<String>),
}

/// All intents from the person or shell handled by [`AgentController`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AgentIntent {
    VisitHistory {
        link: crowbar_protocol::lever::HistoryLink,
        source: Box<super::super::types::ResumedThread>,
    },
    ReturnHistory(Option<Box<super::super::types::ResumedThread>>),
    DrawerOpened,
    DrawerClosed,
    ThreadCovered(bool),
    ListShown,
    RememberList(ListPlace),
    RememberPlace {
        thread: String,
        place: ReadingPlace,
    },
    TakeKeyboard,
    DraftChanged(String),
    DraftAt {
        text: String,
        caret: Option<usize>,
    },
    AcceptSuggestion(String),
    Paired(PairedAction),
    Linked(LinkedAction),
    ProjectNameChanged(String),
    ProjectRemoteChanged(String),
    ProjectPlaceChanged(String),
    Enter,
    TakeMenuRow,
    ClickMenuRow(usize),
    HoverMenuRow(usize),
    StepMenu(isize),
    StepProvider(isize),
    SelectProvider(String),
    Dismiss,
    StopTurn,
    StopListed(String),
    CancelOpenRequest,
    StopParent {
        child: String,
        parent: String,
    },
    WithdrawTask {
        parent: String,
        task: String,
    },
    StopGroup {
        parent: String,
        group: String,
    },
    GroupActivity {
        parent: String,
        group: String,
        action: crowbar_protocol::lever::GroupAction,
    },
    /// Person clicked the stop control on the Agent mark (bar or fullscreen overlay).
    StopAllFromMark,
    /// Fulcrum reported the global stop key binding (`Super+Escape`), which already
    /// halted Fulcrum's Agent input; Lever still needs `stop-all`.
    StopAllFromCompositor,
    AnswerSecret {
        request: String,
        values: Option<BTreeMap<String, crowbar_protocol::lever::SecretValue>>,
    },
    OpenSecretUrl(String),
    AnswerThread {
        request: String,
        chosen: Option<String>,
    },
    TakeBackThread(String),
    AnswerNote {
        request: String,
        note: Option<crowbar_protocol::lever::NoteDraft>,
    },
    AnswerRequest {
        request: String,
        answer: String,
    },
    QuestionToggleOption {
        request: String,
        question_id: String,
        option_label: String,
    },
    QuestionAdvance {
        request: String,
    },
    QuestionPrevious {
        request: String,
    },
    AskToggleCollapsed,
    QuestionDismiss {
        request: String,
    },
    AnswerShare {
        request: String,
        answer: String,
    },
    AnswerWaiting(usize),
    Action(ThreadAction),
    ModelPickerFreeModels {
        instance: String,
        enabled: bool,
    },
    /// The picker of Model, effort, and mode came up from the message box:
    /// what it lists is asked of Lever.
    PickerOpened,
    /// A menu of a row, a message or the commands came up, in place of the
    /// header and Share menus.
    MenuOpened,
    /// The picker of Model, effort, and mode was put away.
    PickerClosed,
    /// A pick made in that picker. What the message box holds stays.
    Pick(Run),
    SignInLaunchResult(Result<(), String>),
    FolderLaunchResult(u64, Result<(), String>),
    /// Fulcrum reported the current set of live thread Allowances.
    #[cfg(any(test, feature = "gallery"))]
    SharesChanged(Vec<ShareAllowance>),
    /// Fulcrum reported live thread Allowances, active window uses, active capture streams, and global stop state atomically.
    SharesState {
        allowances: Vec<ShareAllowance>,
        active_uses: Vec<ActiveWindowUse>,
        active_streams: Vec<ActiveCaptureStream>,
        stopped: bool,
    },
    /// The threads whose asks wait over the Agent's surface, from Fulcrum:
    /// the mark shows them as waiting for the person.
    AsksWaiting(Vec<String>),
    /// YOLO mode, when a timed YOLO mode ends, and the threads' root
    /// allowances, from Fulcrum's `root` event.
    RootState {
        yolo: bool,
        until: Option<u64>,
        allowances: Vec<String>,
    },
    /// The person picked how long YOLO mode stays on, from the bar's YOLO
    /// switch: raises Fulcrum's ask.
    AskYoloMode(YoloDuration),
    /// Turns YOLO mode off at once, from the bar's YOLO switch or the YOLO
    /// state on the mark.
    YoloModeOff,
    /// The person pressed the root allowance control in the thread's header:
    /// on raises Fulcrum's ask for the thread in front, off ends its
    /// allowance at once.
    SwitchRootAllowance(bool),
    /// Fulcrum raised no ask for YOLO mode or a root allowance.
    RootAskFailed(String),
    /// Live `share_take` highlight turned on or off for the bar mark.
    ShareTakeHighlight(bool),
    /// Fulcrum desktop snapshot / display list changed (for Window/Display Share picker & auto-clear).
    DesktopSnapshot {
        snapshot: Snapshot,
        displays: Vec<String>,
    },
    /// Authoritative display list pushed by Fulcrum on output hotplug/unplug.
    DisplaysChanged(Vec<String>),
    /// A Fulcrum `grant_share` / `grant_shares` call failed while answering a card or sending.
    ShareGrantFailed {
        thread: Option<String>,
        request: Option<String>,
        kind: Option<ShareKind>,
        target: Option<String>,
        message: String,
    },
    /// A send the share worker held back from Lever, because the person
    /// stopped the Agent's hands or Fulcrum would not give them back.
    SendNotSent {
        thread: Option<String>,
        draft_key: Option<String>,
        message: String,
    },
    /// Stage a quote, with its optional comment, above a message box.
    AddQuote(Box<QuoteInput>),
    /// Update the comment on an already-staged quote card.
    UpdateQuote {
        id: u64,
        comment: String,
    },
    /// Remove a single image thumbnail from a staged quote card (dropping the card if empty).
    RemoveQuoteImage {
        quote_id: u64,
        image_id: u64,
    },
    /// Remove a staged quote card from the current thread.
    RemoveQuote {
        id: u64,
        comment: Option<String>,
    },
    /// Remove all staged quote cards from the current thread.
    ClearQuotes,
    /// Put back the staged quotes removed last, each where it was.
    RestoreQuotes,
    /// Stop offering to put the removed quotes back.
    ForgetRemovedQuotes,
    TextInputFailed(String),
    /// Stage pasted or picked images and documents into `target_key` (or current draft).
    StageAttachments {
        target_key: String,
        images: Vec<StagedImage>,
        documents: Vec<StagedDocument>,
        notice: Option<String>,
    },
    /// Remove a single staged draft image chip from the current thread.
    RemoveStagedImage(u64),
    StageSecrets(BTreeMap<String, crowbar_protocol::lever::SecretValue>),
    RemoveStagedSecret(u64),
    /// Remove a single staged draft document chip from the current thread.
    RemoveStagedDocument(u64),
    /// Remove the staged delegate target chip from the current thread.
    RemoveStagedDelegate,
    RemoveStagedGoal,
    /// Remove all staged draft images and documents from the current thread.
    ClearAttachments,
    /// Dismiss any inline attachment notice banner.
    DismissAttachmentNotice,
    /// Open a local or snapshotted document in the default desktop app via launcher service.
    OpenDocument(String),
}

/// What the shell asks of Fulcrum for YOLO mode and a thread's root
/// allowance, and what it tells Fulcrum of a thread its asks
/// name. Each turns on only through Fulcrum's own ask, and off with one
/// act.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RootOp {
    AskYoloMode(YoloDuration),
    YoloModeOff,
    AskRootAllowance(String),
    EndRootAllowance(String),
    /// A thread's title, or an empty one where it has none.
    ThreadTitle(String, String),
}

/// Declarative side effects returned by [`AgentController`] for the shell
/// runtime and GPUI view to carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AgentEffect {
    History(super::super::types::HistoryDelivery),
    CheckClone {
        request: u64,
        args: crowbar_protocol::launcher::GitCloneArgs,
    },
    CloneRepository(super::super::types::CloneJob),
    SaveDrafts(std::sync::Arc<DraftArchive>),
    SendLeverCommand(AgentCommand),
    /// Grants a human-verified Share in Fulcrum.
    GrantShare(ShareGrant),
    /// Revokes one or all Shares/Allowances for a thread in Fulcrum (or only a
    /// single one-shot grant when `token` is provided).
    RevokeShare {
        thread: String,
        kind: Option<ShareKind>,
        target: Option<String>,
        token: Option<String>,
    },
    /// Moves a new-thread pending Share grant in Fulcrum onto the real thread ID.
    BindShare {
        from: String,
        thread: String,
    },
    /// Grants one or more Shares in Fulcrum FIRST (when `grants` is non-empty;
    /// multiple grants use Fulcrum's atomic `grant_shares`) and then dispatches
    /// `command` to Lever on the serialized share worker so it never overtakes
    /// an in-flight `GrantShare`.
    SendWithShare {
        grants: Vec<ShareGrant>,
        command: AgentCommand,
    },
    /// Clears Fulcrum's global stop hold FIRST (plus any staged `grants`) and then
    /// dispatches `command` to Lever on the serialized share worker so the person's
    /// next message carries on without re-sharing.
    ResumeAndSend {
        grants: Vec<ShareGrant>,
        command: AgentCommand,
    },
    /// Stops all Agent input in Fulcrum and
    /// interrupts every active turn in Lever (`stop-all`) on the serialized share
    /// worker without revoking active shares or allowances.
    StopAgentHands,
    /// Asks Fulcrum for YOLO mode or a root allowance, or ends one.
    Root(RootOp),
    /// Grants what a card's yes shares in Fulcrum FIRST and then answers Lever's paused Share card.
    AnswerShareWithGrant {
        grants: Vec<ShareGrant>,
        thread: String,
        request: String,
        answer: String,
    },
    LaunchSignIn(Option<String>),
    OpenFolder(u64, crowbar_protocol::launcher::FolderLaunch),
    LaunchSettings {
        page: Option<String>,
    },
    /// Opens a local file path in the default desktop app via the launcher service.
    OpenFile(String),
    OpenUrl(String),
    /// Puts text on the person's clipboard.
    Copy(String),
    AgentKeyboard(bool),
    SyncMarkOverlay,
    SyncAgentView,
    SetComposerText(String),
    ClearSubagentInput(crate::agent::types::SubagentTarget, String),
    SetComposerPlaceholder(String),
    SetProjectNameText(String),
    SetProjectPlaceText(String),
    SyncComposerMenu {
        list_open: bool,
        list_arrows: bool,
        rail_open: bool,
    },
    Focus(FocusTarget),
    /// Opens the file picker in path-reference mode (`@"/path/to/file"`).
    OpenFileReferencePicker,
    OpenSecretForm,
    /// The project form came up: it starts from its first step.
    ProjectFormOpened,
    ScrollToBottom,
    ScrollToBottomIfNearBottom,
    ResetScroll,
    LogMarkChange {
        prev: Mark,
        next: Mark,
    },
    LogRequestAnswer(String),
    NotifyDrawer,
    NotifyMarkOverlay,
    RefreshWindows,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn the_agents_window_has_the_app_id_fulcrum_knows_it_by() {
        let known: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/app-ids/app-ids.json"
        )))
        .unwrap();
        assert_eq!(WINDOW_APP_ID, known["agent"]);
    }
}
