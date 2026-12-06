// SPDX-License-Identifier: MIT
//! In-process Model-View-Update (MVU) reducer for the Agent's surface.
//!
//! Consolidates `AgentState`, per-thread drafts, submitted-message
//! reconciliation, the "Make this a project" form, slash-menu highlight and
//! fetch guards, `catalog_epoch` invalidation, onboarding focus transitions,
//! and Mark transitions behind a pure `handle_intent` / `handle_event` ->
//! `Vec<AgentEffect>` seam. `AgentSurface::render` performs zero Lever IPC and
//! zero `Model`/entity mutations during paint, and the Agent UX is
//! unit-testable in-process without GPUI.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::state::{AgentState, ModePick, SettingPick};
use super::types::{
    AgentCommand, AgentEvent, DirEntry, DirListing, ListSnapshot, Mark, Request, RequestQuestion, RequestView,
    SendShare, ShareRequest, draft_after_send, human_app_name, request_view, share_request_view,
};
use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, ShareAllowance, Snapshot};
use crate::drawer::WINDOW_APP_ID;
use crate::slash::{self, Menu, MenuKind, Resolve, Run, Take, Wants};

/// Active clipboard Share mode shown in the composer for the current thread (or new thread).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClipboardShareMode {
    #[default]
    Off,
    Once,
    Allowance,
}

/// Which composer Share popover is currently open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareMenuKind {
    Clipboard,
    Visual,
    Use,
}

/// Share scope chosen in a composer Share popover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareScope {
    Once,
    Allowance,
}

/// A pinned visual Share target: either a specific Fulcrum window ID or a display name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum VisualShareTarget {
    Window(String),
    Display(String),
}

impl VisualShareTarget {
    pub fn kind(&self) -> &'static str {
        match self {
            VisualShareTarget::Window(_) => "window",
            VisualShareTarget::Display(_) => "display",
        }
    }

    pub fn use_kind(&self) -> &'static str {
        match self {
            VisualShareTarget::Window(_) => "use_window",
            VisualShareTarget::Display(_) => "use_display",
        }
    }

    pub fn target(&self) -> &str {
        match self {
            VisualShareTarget::Window(id) => id,
            VisualShareTarget::Display(name) => name,
        }
    }

    pub fn from_kind_target(kind: &str, target: String) -> Option<Self> {
        match kind {
            "window" if !target.is_empty() => Some(VisualShareTarget::Window(target)),
            "display" if !target.is_empty() => Some(VisualShareTarget::Display(target)),
            _ => None,
        }
    }

    pub fn from_use_kind_target(kind: &str, target: String) -> Option<Self> {
        match kind {
            "use_window" if !target.is_empty() => Some(VisualShareTarget::Window(target)),
            "use_display" if !target.is_empty() => Some(VisualShareTarget::Display(target)),
            _ => None,
        }
    }
}

/// Active visual (Window or Display) Share mode shown in the composer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum VisualShareMode {
    #[default]
    Off,
    Once(VisualShareTarget),
    Allowance(VisualShareTarget),
}

impl VisualShareMode {
    pub fn target(&self) -> Option<&VisualShareTarget> {
        match self {
            VisualShareMode::Off => None,
            VisualShareMode::Once(t) | VisualShareMode::Allowance(t) => Some(t),
        }
    }

    pub fn is_allowance(&self) -> bool {
        matches!(self, VisualShareMode::Allowance(_))
    }
}

/// One live non-Agent window available for visual sharing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareableWindow {
    pub id: String,
    pub app_id: String,
    pub title: String,
    pub workspace: i32,
    pub output: String,
}

impl ShareableWindow {
    pub fn short_label(&self) -> String {
        let app = human_app_name(&self.app_id);
        if !app.is_empty() {
            app
        } else if !self.title.trim().is_empty() {
            self.title.trim().to_string()
        } else {
            self.id.clone()
        }
    }

    pub fn detail_label(&self) -> Option<String> {
        let title = self.title.trim();
        let short = self.short_label();
        (!title.is_empty() && title != short).then(|| title.to_string())
    }
}

/// Parameters for granting a human-verified Share to Fulcrum over the shell control channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareGrant {
    pub thread: String,
    pub kind: String,
    pub target: Option<String>,
    pub scope: String,
    /// Optional single-use token binding a `"once"` grant to one exact send or
    /// inline Share card request.
    pub token: Option<String>,
}

/// Actions triggered by the person from the Agent drawer's controls and shortcuts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadAction {
    List,
    New,
    Open(String),
    Archive,
    AskMakeProject,
    CancelMakeProject,
    ConfirmMakeProject,
    PickProjectPlace(String),
    ToggleProjectBrowse,
    BrowseProjectDir(String),
    UseProjectFolder(String),
    AskDelete,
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
    ChooseFreeModels(bool),
    SignIn,
    OpenSettings {
        page: Option<String>,
    },
    Act(String),
    /// Show all of what an act gave, or its first lines again.
    ActWhole(String),
    Context(u64),
    /// Open or fold the acts of a turn.
    Acts(u64),
    /// Open or fold a subagent in its turn.
    Subagent(String),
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
}

/// What of a thread its row's menu copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyWhat {
    /// The folder the thread works in.
    Path,
    /// The thread as Markdown: its title, then each message and its answer.
    Thread,
    /// The thread's ID.
    Id,
}

const DEFAULT_COMPOSER_PLACEHOLDER: &str = "Ask the Agent. / for commands";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PendingQuestionDraft {
    pub selected: Vec<String>,
    pub custom: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingQuestionSnapshot {
    pub request_id: String,
    pub question_index: usize,
    pub question_count: usize,
    pub active_question: RequestQuestion,
    pub selected_options: Vec<String>,
    pub custom_answer: String,
    pub collapsed: bool,
    pub can_advance: bool,
    pub is_last_question: bool,
    pub is_complete: bool,
    pub sending: bool,
    pub dismissible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingAskKind {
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
pub struct PendingAskSnapshot {
    pub id: String,
    pub kind: PendingAskKind,
    pub collapsed: bool,
    pub pending_count: usize,
}

enum QueuedAsk<'a> {
    Request {
        request: &'a Request,
        subagent_title: Option<&'a str>,
        sending: Option<String>,
    },
    Share {
        request: &'a ShareRequest,
        sending: Option<String>,
    },
}

impl QueuedAsk<'_> {
    fn id(&self) -> &str {
        match self {
            QueuedAsk::Request { request, .. } => &request.id,
            QueuedAsk::Share { request, .. } => &request.id,
        }
    }
}

#[derive(Clone, Debug)]
struct SavedQuestionProgress {
    question_index: usize,
    drafts: HashMap<String, PendingQuestionDraft>,
}

#[derive(Clone, Debug)]
struct PendingQuestionState {
    request_id: String,
    question_index: usize,
    collapsed: bool,
    drafts: HashMap<String, PendingQuestionDraft>,
    stashed_composer_draft: Option<(String, String)>,
}

/// Which focusable element inside the Agent drawer should hold keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusTarget {
    Surface,
    Composer,
    ProjectName,
    ProjectFolder,
}

/// All intents from the person or shell handled by [`AgentController`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentIntent {
    DrawerOpened,
    DrawerClosed,
    TakeKeyboard,
    DraftChanged(String),
    ProjectNameChanged(String),
    ProjectFolderChanged(String),
    Enter,
    TakeMenuRow,
    ClickMenuRow(usize),
    HoverMenuRow(usize),
    StepMenu(isize),
    StepProvider(isize),
    SelectProvider(String),
    Dismiss,
    StopTurn,
    /// Person clicked the stop control on the Agent mark (bar or fullscreen overlay).
    StopAllFromMark,
    /// Fulcrum reported the global stop key binding (`Super+Escape`), which already
    /// halted Fulcrum's Agent input; Lever still needs `stop-all`.
    StopAllFromCompositor,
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
    ModelPickerFreeModels(bool),
    /// The picker of Model, effort, and mode came up from the message box:
    /// what it lists is asked of Lever.
    PickerOpened,
    /// The picker of Model, effort, and mode was put away.
    PickerClosed,
    /// A pick made in that picker. What the message box holds stays.
    Pick(Run),
    SignInLaunchResult(Result<(), String>),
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
    /// YOLO mode and the threads' root allowances, from Fulcrum's `root`
    /// event (ADR 0054).
    RootState {
        yolo: bool,
        allowances: Vec<String>,
    },
    /// The person pressed YOLO mode's switch in the Agent's surface header:
    /// on raises Fulcrum's ask, off turns it off at once. The YOLO state on
    /// the mark sends off too.
    SwitchYoloMode(bool),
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
        kind: Option<String>,
        target: Option<String>,
        message: String,
    },
    /// A send the share worker held back from Lever, because the person
    /// stopped the Agent's hands or Fulcrum would not give them back.
    SendNotSent {
        message: String,
    },
}

/// What the shell asks of Fulcrum for YOLO mode and a thread's root
/// allowance (ADR 0054). Each turns on only through Fulcrum's own ask, and
/// off with one act.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootOp {
    AskYoloMode,
    YoloModeOff,
    AskRootAllowance(String),
    EndRootAllowance(String),
}

/// Declarative side effects returned by [`AgentController`] for the shell
/// runtime and GPUI view to carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentEffect {
    SendLeverCommand(AgentCommand),
    /// Grants a human-verified Share in Fulcrum.
    GrantShare(ShareGrant),
    /// Revokes one or all Shares/Allowances for a thread in Fulcrum (or only a
    /// single one-shot grant when `token` is provided).
    RevokeShare {
        thread: String,
        kind: Option<String>,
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
    /// Optionally grants a Share in Fulcrum FIRST and then answers Lever's paused Share card.
    AnswerShareWithGrant {
        grant: Option<ShareGrant>,
        thread: String,
        request: String,
        answer: String,
    },
    LaunchSignIn,
    LaunchSettings {
        page: Option<String>,
    },
    /// Puts text on the person's clipboard.
    Copy(String),
    AgentKeyboard(bool),
    SyncMarkOverlay,
    SyncAgentView,
    SetComposerText(String),
    SetComposerPlaceholder(String),
    SetProjectNameText(String),
    SetProjectFolderText(String),
    SyncComposerMenu {
        list_open: bool,
        rail_open: bool,
    },
    Focus(FocusTarget),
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

/// State of the inline "Make this a project" form inside the drawer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFormState {
    pub making: bool,
    pub name: String,
    pub folder: String,
    /// Parent place (`~/Projects`, `~/Code`, `~`, etc.) while the folder field
    /// tracks `<place>/<name>`; `None` once the person edits Folder directly or
    /// chooses an exact folder.
    pub place: Option<String>,
    pub browse_open: bool,
    pub browse_loading: bool,
    pub browse_dir: Option<String>,
    pub browse_parent: Option<String>,
    pub browse_home: Option<String>,
    pub browse_entries: Vec<DirEntry>,
    pub error: Option<String>,
}

impl Default for ProjectFormState {
    fn default() -> Self {
        Self {
            making: false,
            name: String::new(),
            folder: String::new(),
            place: Some("~/Projects".into()),
            browse_open: false,
            browse_loading: false,
            browse_dir: None,
            browse_parent: None,
            browse_home: None,
            browse_entries: Vec::new(),
            error: None,
        }
    }
}

impl ProjectFormState {
    pub fn close(&mut self) -> bool {
        let was_open = self.making || self.browse_open || self.browse_loading;
        self.making = false;
        self.browse_open = false;
        self.browse_loading = false;
        self.browse_dir = None;
        self.browse_parent = None;
        self.browse_entries.clear();
        self.error = None;
        was_open
    }
}

/// Narrow read-only projection of [`AgentController`] for one `AgentSurface`
/// render pass, omitting saved drafts, in-flight submission tracking, and
/// slash-menu fetch guards.
#[derive(Clone, Debug)]
pub struct AgentRenderSnapshot {
    pub state: AgentState,
    pub draft: String,
    pub menu: Option<Menu>,
    pub list_snapshot: Option<ListSnapshot>,
    pub highlight: usize,
    pub confirm_delete: bool,
    /// The thread the delete question is about, when it is not the one in
    /// front.
    pub delete_target: Option<String>,
    /// The thread the person is looking at: the one in front, once Lever
    /// has given it, unless they marked it unread while it was in front. Its
    /// row shows it read whatever the list says.
    pub looked_at: Option<String>,
    pub project: ProjectFormState,
    pub project_form_open: bool,
    pub expanded_acts: HashSet<String>,
    pub whole_acts: HashSet<String>,
    pub expanded_context: HashSet<u64>,
    pub opened_turns: HashSet<u64>,
    pub expanded_subagents: HashSet<String>,
    pub clipboard_share: ClipboardShareMode,
    pub visual_share: VisualShareMode,
    /// All active visual (`window` or `display`) Allowances held by the current
    /// thread (including any in-flight composer grant before `SharesChanged`).
    pub visual_allowances: Vec<VisualShareTarget>,
    /// Staged or active use (`use_window` or `use_display`) share for the current thread.
    pub use_share: VisualShareMode,
    /// All active use (`use_window` or `use_display`) Allowances held by the current
    /// thread (including any in-flight composer grant before `SharesChanged`).
    pub use_allowances: Vec<VisualShareTarget>,
    /// All live turn-scoped (`once`) use shares held in Fulcrum for the current thread.
    pub live_turn_uses: Vec<VisualShareTarget>,
    /// Unsent staged `Once` use share for the next message, visible even when
    /// the thread already holds a use Allowance on another target.
    pub staged_once_use: Option<VisualShareTarget>,
    pub share_menu: Option<ShareMenuKind>,
    pub visual_picker_target: Option<VisualShareTarget>,
    pub shareable_windows: Vec<ShareableWindow>,
    pub shareable_displays: Vec<String>,
    pub active_window_id: Option<String>,
    pub active_workspace: i32,
    pub pending_question: Option<PendingQuestionSnapshot>,
    pub pending_ask: Option<PendingAskSnapshot>,
}

/// Identifies one scoped Allowance slot in Fulcrum: `(thread, kind, target)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AllowanceKey {
    thread: String,
    kind: String,
    target: Option<String>,
}

impl AllowanceKey {
    fn clipboard(thread: impl Into<String>) -> Self {
        Self {
            thread: thread.into(),
            kind: "clipboard".to_string(),
            target: None,
        }
    }

    fn visual(thread: impl Into<String>, target: &VisualShareTarget) -> Self {
        Self {
            thread: thread.into(),
            kind: target.kind().to_string(),
            target: Some(target.target().to_string()),
        }
    }

    fn use_target(thread: impl Into<String>, target: &VisualShareTarget) -> Self {
        Self {
            thread: thread.into(),
            kind: target.use_kind().to_string(),
            target: Some(target.target().to_string()),
        }
    }
}

/// Tracks which UI action(s) currently hold or provisionally requested an
/// Allowance for a specific `(thread, kind, target)` so failed/rejected grants
/// revoke orphaned Allowances accurately without disturbing any other active
/// or pending holder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AllowanceHolder {
    Composer,
    Card(String),
}

/// New-thread pending shares waiting for Lever's `Sent { thread }`.
#[derive(Clone, Debug)]
struct PendingNewThreadShares {
    pending_key: String,
    /// `(kind, target, is_allowance)` entries granted under `pending_key`.
    grants: Vec<(String, Option<String>, bool)>,
}

/// One existing thread's attach-on-next-send flags, kept while its send waits
/// for Lever.
#[derive(Debug)]
struct UnsentAttach {
    thread: String,
    clipboard: bool,
    visual: Option<VisualShareTarget>,
    use_target: Option<VisualShareTarget>,
}

/// Deep in-process MVU controller owning all Agent domain and drawer UI state.
#[derive(Debug)]
pub struct AgentController {
    state: AgentState,
    drawer_up: bool,
    drafts: HashMap<String, String>,
    current_draft: String,
    submitted: Option<(String, String)>,
    confirm_delete: bool,
    /// The thread the delete question is about, when it was asked from a
    /// row of the list and not of the thread in front.
    delete_target: Option<String>,
    /// The threads the person asked to copy, whose Markdown has yet to come.
    copying: HashSet<String>,
    /// The thread in front that the person marked unread: it stays so while
    /// it stays in front.
    kept_unread: Option<String>,
    /// The thread in front that Lever has given the shell: one the person
    /// picked is not looked at until it has opened, and never if it could
    /// not be.
    opened: Option<String>,
    /// The thread Lever was last told the person looked at, until its list
    /// says so too.
    seen_sent: Option<String>,
    project: ProjectFormState,
    expanded_acts: HashSet<String>,
    whole_acts: HashSet<String>,
    expanded_context: HashSet<u64>,
    opened_turns: HashSet<u64>,
    expanded_subagents: HashSet<String>,
    highlight: usize,
    list_for: String,
    dismissed: Option<String>,
    said_of: Option<String>,
    provider: Option<String>,
    effort_after: Option<String>,
    seen_catalog_epoch: u64,
    last_menu_kind: Option<MenuKind>,
    asked_offer: bool,
    asked_instances: bool,
    asked_instance_offers: HashSet<String>,
    /// The picker of Model, effort, and mode is up.
    picker_open: bool,
    /// Which composer Share popover is up, if any.
    share_menu: Option<ShareMenuKind>,
    /// Selected target inside the open Visual Share popover.
    visual_picker_target: Option<VisualShareTarget>,
    /// Whether at least one `DesktopSnapshot` has been observed.
    desktop_known: bool,
    /// Active workspace reported by Fulcrum's latest snapshot.
    active_workspace: i32,
    /// Last non-Agent active window ID behind the Agent's surface (default when
    /// opening the Window picker; never moves an already-pinned target).
    last_active_window: Option<String>,
    /// Open non-Agent windows from Fulcrum's latest snapshot.
    shareable_windows: Vec<ShareableWindow>,
    /// Connected display names from Fulcrum.
    shareable_displays: Vec<String>,
    /// True once Fulcrum has supplied an authoritative display list so cached
    /// window `output` names never reintroduce a disconnected display.
    displays_authoritative: bool,
    /// Clipboard share mode staged on a new thread before its first message is sent.
    new_thread_clipboard: ClipboardShareMode,
    /// Visual share mode staged on a new thread before its first message is sent.
    new_thread_visual: VisualShareMode,
    /// Use share mode staged on a new thread before its first message is sent.
    new_thread_use: VisualShareMode,
    /// Existing threads with a one-shot clipboard share staged for their next send.
    pending_once_clipboard: HashSet<String>,
    /// Existing threads with a one-shot visual share staged for their next send.
    pending_once_visual: HashMap<String, VisualShareTarget>,
    /// Existing threads with a turn-scoped (`once`) use share staged for their next send.
    pending_once_use: HashMap<String, VisualShareTarget>,
    /// Existing threads with an in-flight `GrantShare(clipboard, allowance)` before
    /// Fulcrum's `SharesChanged` event returns, so a quick `Enter` or off-click
    /// stays synchronized with the pending grant.
    pending_clipboard_allowance: HashSet<String>,
    /// Existing threads with an in-flight `GrantShare(window|display, allowance)` before
    /// Fulcrum's `SharesChanged` event returns.
    pending_visual_allowance: HashMap<String, VisualShareTarget>,
    /// Existing threads with an in-flight `GrantShare(use_window|use_display, allowance)` before
    /// Fulcrum's `SharesChanged` event returns.
    pending_use_allowance: HashMap<String, VisualShareTarget>,
    /// Existing threads whose newly enabled clipboard Allowance should attach once on the next send.
    clipboard_attach_on_next_send: HashSet<String>,
    /// Existing threads whose newly enabled visual Allowance should attach once on the next send.
    visual_attach_on_next_send: HashMap<String, VisualShareTarget>,
    /// Existing threads whose newly enabled use Allowance should attach once on the next send.
    use_attach_on_next_send: HashMap<String, VisualShareTarget>,
    /// Monotonic counter for new-thread `pending:<hex>` share keys.
    pending_share_seq: u64,
    /// The person stopped the Agent's hands and Fulcrum has not yet reported
    /// `stopped: true`, so an earlier `stopped: false` still in flight must
    /// not clear the stop.
    stop_unconfirmed: bool,
    /// New-thread pending shares waiting for Lever's `Sent { thread }`.
    pending_new_thread_shares: Option<PendingNewThreadShares>,
    /// Existing-thread one-shot grants (paired with their single-use token)
    /// awaiting Lever's `Sent` reply so a rejected send revokes only those
    /// exact unused tokens in Fulcrum.
    pending_once_sends: Vec<(AllowanceKey, Option<String>)>,
    /// An existing thread's attach-on-next-send flags as they stood when the
    /// send awaiting Lever's `Sent` began, so a send that never reached Lever
    /// can attach its Allowances again.
    unsent_attach: Option<UnsentAttach>,
    /// Active and provisional Allowance holders per `(thread, kind, target)`.
    allowance_holders: HashMap<AllowanceKey, HashSet<AllowanceHolder>>,
    /// Keys where a failed Share card deferred revoking its Allowance because
    /// another provisional holder was still in flight; if that holder later
    /// fails and leaves zero holders, the orphaned Allowance is revoked.
    orphaned_allowances: HashSet<AllowanceKey>,
    /// In-flight Share card answers keyed by exact `request_id`:
    /// `(key, is_allowance)`.
    pending_share_answers: HashMap<String, (AllowanceKey, bool)>,
    asked_efforts: HashSet<String>,
    asked_commands: Option<Option<String>>,
    /// Lever was asked where the person's home is, on this connection.
    asked_home: bool,
    was_choosing: bool,
    pending_question: Option<PendingQuestionState>,
    saved_question_progress: HashMap<String, SavedQuestionProgress>,
    collapsed_ask_id: Option<String>,
    last_composer_placeholder: String,
}

impl AgentController {
    pub fn new(configured: bool) -> Self {
        let state = AgentState::new(configured);
        let seen_catalog_epoch = state.catalog_epoch;
        let was_choosing = state.needs_first_run_card();
        Self {
            state,
            drawer_up: false,
            drafts: HashMap::new(),
            current_draft: String::new(),
            submitted: None,
            confirm_delete: false,
            delete_target: None,
            copying: HashSet::new(),
            kept_unread: None,
            opened: None,
            seen_sent: None,
            project: ProjectFormState::default(),
            expanded_acts: HashSet::new(),
            whole_acts: HashSet::new(),
            expanded_context: HashSet::new(),
            opened_turns: HashSet::new(),
            expanded_subagents: HashSet::new(),
            highlight: 0,
            list_for: String::new(),
            dismissed: None,
            said_of: None,
            provider: None,
            effort_after: None,
            seen_catalog_epoch,
            last_menu_kind: None,
            asked_offer: false,
            asked_instances: false,
            asked_instance_offers: HashSet::new(),
            picker_open: false,
            share_menu: None,
            visual_picker_target: None,
            desktop_known: false,
            active_workspace: 1,
            last_active_window: None,
            shareable_windows: Vec::new(),
            shareable_displays: Vec::new(),
            displays_authoritative: false,
            new_thread_clipboard: ClipboardShareMode::Off,
            new_thread_visual: VisualShareMode::Off,
            new_thread_use: VisualShareMode::Off,
            pending_once_clipboard: HashSet::new(),
            pending_once_visual: HashMap::new(),
            pending_once_use: HashMap::new(),
            pending_clipboard_allowance: HashSet::new(),
            pending_visual_allowance: HashMap::new(),
            pending_use_allowance: HashMap::new(),
            clipboard_attach_on_next_send: HashSet::new(),
            visual_attach_on_next_send: HashMap::new(),
            use_attach_on_next_send: HashMap::new(),
            pending_share_seq: 0,
            stop_unconfirmed: false,
            pending_new_thread_shares: None,
            pending_once_sends: Vec::new(),
            unsent_attach: None,
            allowance_holders: HashMap::new(),
            orphaned_allowances: HashSet::new(),
            pending_share_answers: HashMap::new(),
            asked_efforts: HashSet::new(),
            asked_commands: None,
            asked_home: false,
            was_choosing,
            pending_question: None,
            saved_question_progress: HashMap::new(),
            collapsed_ask_id: None,
            last_composer_placeholder: DEFAULT_COMPOSER_PLACEHOLDER.to_string(),
        }
    }

    pub fn state(&self) -> &AgentState {
        &self.state
    }

    #[cfg(test)]
    pub fn drawer_up(&self) -> bool {
        self.drawer_up
    }

    #[cfg(test)]
    pub fn draft_for(&self, key: &str) -> Option<&str> {
        self.drafts.get(key).map(String::as_str)
    }

    pub fn project(&self) -> &ProjectFormState {
        &self.project
    }

    pub fn confirm_delete(&self) -> bool {
        self.confirm_delete
    }

    /// Whether a composer Share popover is currently open.
    pub fn share_menu_open(&self) -> bool {
        self.share_menu.is_some()
    }

    /// Current structured Q&A ask snapshot without cloning full `AgentState`.
    pub fn pending_question(&self) -> Option<PendingQuestionSnapshot> {
        self.pending_question_snapshot()
    }

    /// Current head of the unified docked-ask queue without cloning full `AgentState`.
    pub fn pending_ask(&self) -> Option<PendingAskSnapshot> {
        let pq = self.pending_question_snapshot();
        self.pending_ask_snapshot(pq.as_ref())
    }

    pub fn current_draft(&self) -> &str {
        &self.current_draft
    }

    pub fn project_form_open(&self) -> bool {
        self.project.making && self.state.thread.is_some() && !self.state.list_view
    }

    /// Active clipboard share mode for the currently open thread (or new thread).
    pub fn current_clipboard_share(&self) -> ClipboardShareMode {
        match self.state.thread.as_deref() {
            Some(tid) => {
                if self.state.has_clipboard_allowance(tid) || self.pending_clipboard_allowance.contains(tid) {
                    ClipboardShareMode::Allowance
                } else if self.pending_once_clipboard.contains(tid) {
                    ClipboardShareMode::Once
                } else {
                    ClipboardShareMode::Off
                }
            }
            None => self.new_thread_clipboard,
        }
    }

    /// Active visual (Window or Display) share mode for the currently open thread (or new thread).
    pub fn current_visual_share(&self) -> VisualShareMode {
        match self.state.thread.as_deref() {
            Some(tid) => {
                if let Some(target) = self.pending_visual_allowance.get(tid) {
                    VisualShareMode::Allowance(target.clone())
                } else if let Some((kind, target)) = self.state.visual_allowance(tid)
                    && let Some(parsed) = VisualShareTarget::from_kind_target(&kind, target)
                {
                    VisualShareMode::Allowance(parsed)
                } else if let Some(target) = self.pending_once_visual.get(tid) {
                    VisualShareMode::Once(target.clone())
                } else {
                    VisualShareMode::Off
                }
            }
            None => self.new_thread_visual.clone(),
        }
    }

    /// All live (or in-flight) visual Allowances on the currently open thread.
    pub fn active_visual_allowances(&self) -> Vec<VisualShareTarget> {
        match self.state.thread.as_deref() {
            Some(tid) => {
                let mut out: Vec<VisualShareTarget> = self
                    .state
                    .visual_allowances(tid)
                    .into_iter()
                    .filter_map(|(k, t)| VisualShareTarget::from_kind_target(&k, t))
                    .collect();
                if let Some(pending) = self.pending_visual_allowance.get(tid)
                    && !out.contains(pending)
                {
                    out.insert(0, pending.clone());
                }
                out
            }
            None => match &self.new_thread_visual {
                VisualShareMode::Allowance(target) => vec![target.clone()],
                _ => Vec::new(),
            },
        }
    }

    /// Staged or active use share mode for the currently open thread (or new thread).
    pub fn current_use_share(&self) -> VisualShareMode {
        match self.state.thread.as_deref() {
            Some(tid) => {
                if let Some(target) = self.pending_use_allowance.get(tid) {
                    VisualShareMode::Allowance(target.clone())
                } else if let Some((kind, target)) = self.state.use_allowances(tid).into_iter().next()
                    && let Some(parsed) = VisualShareTarget::from_use_kind_target(&kind, target)
                {
                    VisualShareMode::Allowance(parsed)
                } else if let Some(target) = self.pending_once_use.get(tid) {
                    VisualShareMode::Once(target.clone())
                } else if let Some((kind, target)) = self.state.turn_uses(tid).into_iter().next()
                    && let Some(parsed) = VisualShareTarget::from_use_kind_target(&kind, target)
                {
                    VisualShareMode::Once(parsed)
                } else {
                    VisualShareMode::Off
                }
            }
            None => self.new_thread_use.clone(),
        }
    }

    /// All live (or in-flight) use Allowances on the currently open thread.
    pub fn active_use_allowances(&self) -> Vec<VisualShareTarget> {
        match self.state.thread.as_deref() {
            Some(tid) => {
                let mut out: Vec<VisualShareTarget> = self
                    .state
                    .use_allowances(tid)
                    .into_iter()
                    .filter_map(|(k, t)| VisualShareTarget::from_use_kind_target(&k, t))
                    .collect();
                if let Some(pending) = self.pending_use_allowance.get(tid)
                    && !out.contains(pending)
                {
                    out.insert(0, pending.clone());
                }
                out
            }
            None => match &self.new_thread_use {
                VisualShareMode::Allowance(target) => vec![target.clone()],
                _ => Vec::new(),
            },
        }
    }

    /// All live turn-scoped (`once`) use shares confirmed in Fulcrum for the open thread.
    pub fn active_live_turn_uses(&self) -> Vec<VisualShareTarget> {
        let Some(tid) = self.state.thread.as_deref() else {
            return Vec::new();
        };
        let allowances = self.active_use_allowances();
        self.state
            .turn_uses(tid)
            .into_iter()
            .filter_map(|(k, t)| VisualShareTarget::from_use_kind_target(&k, t))
            .filter(|t| !allowances.contains(t))
            .collect()
    }

    /// Unsent staged `Once` use share for the current thread (or new thread),
    /// kept independent of `current_use_share()` so it stays visible and
    /// clearable even when the thread already holds a use Allowance.
    pub fn staged_once_use(&self) -> Option<VisualShareTarget> {
        match self.state.thread.as_deref() {
            Some(tid) => self.pending_once_use.get(tid).cloned(),
            None => match &self.new_thread_use {
                VisualShareMode::Once(target) => Some(target.clone()),
                _ => None,
            },
        }
    }

    /// Default visual Share target: the active window behind the Agent's surface
    /// on the current workspace, falling back to the topmost shareable window on
    /// the current workspace. Never silently defaults to a window on another
    /// workspace or to a whole display — those require explicit selection.
    pub fn default_visual_target(&self) -> Option<VisualShareTarget> {
        if let Some(id) = self.last_active_window.as_deref()
            && self
                .shareable_windows
                .iter()
                .any(|w| w.id == id && w.workspace == self.active_workspace)
        {
            return Some(VisualShareTarget::Window(id.to_string()));
        }
        self.shareable_windows
            .iter()
            .find(|w| w.workspace == self.active_workspace)
            .map(|w| VisualShareTarget::Window(w.id.clone()))
    }

    fn is_visual_target_live(&self, target: &VisualShareTarget) -> bool {
        if !self.desktop_known {
            return true;
        }
        match target {
            VisualShareTarget::Window(id) => self.shareable_windows.iter().any(|w| w.id == *id),
            VisualShareTarget::Display(name) => self.shareable_displays.iter().any(|d| d == name),
        }
    }

    /// Checks whether `target` can be visibly captured right now: displays must
    /// be connected, and windows must be open AND on `self.active_workspace`
    /// (Fulcrum refuses off-workspace captures with `not_visible`).
    fn check_visual_target_capturable_for(&self, target: &VisualShareTarget, for_use: bool) -> Result<(), String> {
        if !self.desktop_known {
            return Ok(());
        }
        match target {
            VisualShareTarget::Window(id) => {
                let Some(win) = self.shareable_windows.iter().find(|w| w.id == *id) else {
                    return Err("That window or display is no longer available.".to_string());
                };
                if win.workspace != self.active_workspace {
                    let verb = if for_use { "use" } else { "share" };
                    return Err(format!("Switch to workspace W{} to {verb} that window.", win.workspace));
                }
                Ok(())
            }
            VisualShareTarget::Display(name) => {
                if self.shareable_displays.iter().any(|d| d == name) {
                    Ok(())
                } else {
                    Err("That window or display is no longer available.".to_string())
                }
            }
        }
    }

    fn check_visual_target_capturable(&self, target: &VisualShareTarget) -> Result<(), String> {
        self.check_visual_target_capturable_for(target, false)
    }

    fn effective_visual_picker_target(&self) -> Option<VisualShareTarget> {
        if let Some(target) = self.visual_picker_target.as_ref()
            && self.check_visual_target_capturable(target).is_ok()
        {
            return Some(target.clone());
        }
        if self.share_menu == Some(ShareMenuKind::Use) {
            if let Some(staged) = self.staged_once_use()
                && self.check_visual_target_capturable(&staged).is_ok()
            {
                return Some(staged);
            }
            if let Some(active) = self.current_use_share().target().cloned()
                && self.check_visual_target_capturable(&active).is_ok()
            {
                return Some(active);
            }
        } else if let Some(active) = self.current_visual_share().target().cloned()
            && self.check_visual_target_capturable(&active).is_ok()
        {
            return Some(active);
        }
        self.default_visual_target()
    }

    /// Builds a narrow read-only snapshot for a single `AgentSurface::render`
    /// frame without cloning saved drafts, submission tracking, or fetch guards.
    pub fn render_snapshot(&self) -> AgentRenderSnapshot {
        let menu = self.menu();
        let list_snapshot = self.list_snapshot(menu.as_ref());
        let pending_question = self.pending_question_snapshot();
        let pending_ask = self.pending_ask_snapshot(pending_question.as_ref());
        AgentRenderSnapshot {
            state: self.state.clone(),
            draft: self.current_draft.clone(),
            menu,
            list_snapshot,
            highlight: self.highlight,
            confirm_delete: self.confirm_delete,
            delete_target: self.delete_target.clone(),
            looked_at: self.looked_at().map(str::to_string),
            project: self.project.clone(),
            project_form_open: self.project_form_open(),
            expanded_acts: self.expanded_acts.clone(),
            whole_acts: self.whole_acts.clone(),
            expanded_context: self.expanded_context.clone(),
            opened_turns: self.opened_turns.clone(),
            expanded_subagents: self.expanded_subagents.clone(),
            clipboard_share: self.current_clipboard_share(),
            visual_share: self.current_visual_share(),
            visual_allowances: self.active_visual_allowances(),
            use_share: self.current_use_share(),
            use_allowances: self.active_use_allowances(),
            live_turn_uses: self.active_live_turn_uses(),
            staged_once_use: self.staged_once_use(),
            share_menu: self.share_menu,
            visual_picker_target: self.effective_visual_picker_target(),
            shareable_windows: self.shareable_windows.clone(),
            shareable_displays: self.shareable_displays.clone(),
            active_window_id: self.last_active_window.clone(),
            active_workspace: self.active_workspace,
            pending_question,
            pending_ask,
        }
    }

    pub fn composer_placeholder(&self) -> String {
        match self.pending_question_snapshot() {
            Some(q) => {
                if q.active_question.options.is_empty() {
                    "Type your answer".to_string()
                } else {
                    "Type your own answer, or leave this blank to use the selected option".to_string()
                }
            }
            None => DEFAULT_COMPOSER_PLACEHOLDER.to_string(),
        }
    }

    /// Pure read-only calculation of the open slash menu, if any.
    pub fn menu(&self) -> Option<Menu> {
        if self.pending_question.is_some()
            || self.state.needs_first_run_card()
            || self.state.list_view
            || self.confirm_delete
            || self.project_form_open()
        {
            return None;
        }
        if self.dismissed.as_deref() == Some(self.current_draft.as_str()) {
            return None;
        }
        slash::menu(&self.current_draft, &self.state, self.provider.as_deref())
    }

    /// Snapshot of the open slash list for the control socket.
    pub fn list_snapshot(&self, menu: Option<&Menu>) -> Option<ListSnapshot> {
        menu.map(|menu| ListSnapshot {
            kind: format!("{:?}", menu.kind).to_lowercase(),
            items: menu.items.iter().map(|item| item.id.clone()).collect(),
            highlighted: menu
                .items
                .get(self.highlight.min(menu.items.len().saturating_sub(1)))
                .map(|item| item.id.clone()),
            provider: menu.provider.clone(),
            note: menu.note.clone(),
        })
    }

    /// Resets transient per-drawer-session UI state while preserving `state`,
    /// `drafts`, and `submitted`.
    fn reset_ephemeral_drawer_ui(&mut self) {
        self.take_pending_question(true);
        self.collapsed_ask_id = None;
        self.last_composer_placeholder = DEFAULT_COMPOSER_PLACEHOLDER.to_string();
        self.current_draft.clear();
        self.confirm_delete = false;
        self.delete_target = None;
        // Where home is does not change with the drawer going up and away.
        self.project = ProjectFormState {
            browse_home: self.project.browse_home.take(),
            ..ProjectFormState::default()
        };
        self.expanded_acts.clear();
        self.whole_acts.clear();
        self.expanded_context.clear();
        self.opened_turns.clear();
        self.expanded_subagents.clear();
        self.highlight = 0;
        self.list_for.clear();
        self.dismissed = None;
        self.said_of = None;
        self.provider = None;
        self.effort_after = None;
        self.seen_catalog_epoch = self.state.catalog_epoch;
        self.last_menu_kind = None;
        self.asked_offer = false;
        self.asked_instances = false;
        self.asked_instance_offers.clear();
        self.asked_efforts.clear();
        self.asked_commands = None;
        self.picker_open = false;
        self.share_menu = None;
        self.visual_picker_target = None;
        self.was_choosing = self.state.needs_first_run_card();
    }

    /// Handles an event arriving from Lever's surface socket.
    pub fn handle_event(&mut self, event: AgentEvent) -> Vec<AgentEffect> {
        let mut effects = Vec::new();
        // A refused archive or delete is the thread in front's error, or a
        // row's, from here on.
        let event = self.state.placed(event);
        // A thread Lever archived or deleted keeps nothing here: not its
        // draft, not what was picked to share with its next message, and no
        // Share. Until Lever says so the thread may yet stay, so all of it
        // is kept while the answer is awaited.
        if let AgentEvent::Lifecycle { thread, .. } = &event {
            self.forget_ended_thread(thread, &mut effects);
        }
        let is_sent = matches!(
            event,
            AgentEvent::Sent { .. } | AgentEvent::SteerTaken { .. } | AgentEvent::QueueTaken { .. }
        );
        let is_disconnected = matches!(event, AgentEvent::Disconnected);
        let is_lifecycle = matches!(event, AgentEvent::Lifecycle { .. });
        let is_project_made = matches!(event, AgentEvent::ProjectMade { .. });
        let is_error = matches!(event, AgentEvent::Error { .. });
        // Whether Lever heard that a thread was looked at is not known
        // across a lost connection: it is told again.
        if matches!(event, AgentEvent::Connected { .. } | AgentEvent::Disconnected) {
            self.seen_sent = None;
        }
        // What the drawer shows of a thread once Lever is out of reach is
        // what it had: the thread is looked at again when Lever gives it.
        if matches!(event, AgentEvent::Disconnected) {
            self.opened = None;
        }
        // Lever gave the thread, or took the message that began it: the
        // drawer shows it now.
        match &event {
            AgentEvent::Resumed(thread) | AgentEvent::Recovered(thread) => self.opened = Some(thread.thread.clone()),
            AgentEvent::Connected {
                resumed: Some(thread), ..
            } => self.opened = Some(thread.thread.clone()),
            AgentEvent::Sent { thread, .. } => self.opened = Some(thread.clone()),
            _ => {}
        }
        // A thread the person asked to copy goes to the clipboard as it comes.
        if let AgentEvent::Transcript { thread, markdown } = &event
            && self.copying.remove(thread)
        {
            effects.push(AgentEffect::Copy(markdown.clone()));
        }
        let (error_code, error_request) = match &event {
            AgentEvent::Error { code, request, .. } => (Some(code.clone()), request.clone()),
            _ => (None, None),
        };
        let resolved_share_request = match &event {
            AgentEvent::ShareRequest { request, .. } if request.state != super::types::RequestState::Waiting => Some((
                request.id.clone(),
                request.state == super::types::RequestState::Withdrawn,
            )),
            _ => None,
        };
        let dirs_listing = match &event {
            AgentEvent::Dirs(listing) => Some(listing.clone()),
            _ => None,
        };
        let should_scroll = matches!(
            event,
            AgentEvent::Message { .. }
                | AgentEvent::TurnContext { .. }
                | AgentEvent::TurnShares { .. }
                | AgentEvent::Steered { .. }
                | AgentEvent::Queued { .. }
                | AgentEvent::Act { .. }
                | AgentEvent::Note { .. }
                | AgentEvent::Request { .. }
                | AgentEvent::ShareRequest { .. }
                | AgentEvent::Subagent { .. }
                | AgentEvent::SubagentText { .. }
                | AgentEvent::SubagentAct { .. }
                | AgentEvent::Text { .. }
                | AgentEvent::Done { .. }
                | AgentEvent::Stopped { .. }
                | AgentEvent::Failed { .. }
                | AgentEvent::Interrupted { .. }
                | AgentEvent::Resumed(_)
                | AgentEvent::Recovered(_)
                | AgentEvent::Connected { resumed: Some(_), .. }
        );
        let turn_ended = matches!(
            event,
            AgentEvent::Done { .. }
                | AgentEvent::Stopped { .. }
                | AgentEvent::Failed { .. }
                | AgentEvent::Interrupted { .. }
        ) || matches!(
            &event,
            AgentEvent::Subagent { subagent, .. } if !subagent.state.is_working()
        );

        let prev_mark = self.state.mark;
        let prev_shows_stop = self.state.mark_shows_stop();
        let was_sign_in_launched = self.state.sign_in_launched;
        let changed = self.state.apply(event, self.drawer_up);
        let sign_in_finished =
            self.drawer_up && was_sign_in_launched && !self.state.sign_in_launched && self.state.error.is_none();
        let needs_status_refresh = changed && (turn_ended || (is_sent && !self.state.harness_started));
        if needs_status_refresh && self.state.configured {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus));
        }

        let next_mark = self.state.mark;
        let mark_changed = next_mark != prev_mark;
        let stop_changed = self.state.mark_shows_stop() != prev_shows_stop;
        if mark_changed {
            effects.push(AgentEffect::LogMarkChange {
                prev: prev_mark,
                next: next_mark,
            });
        }
        effects.push(AgentEffect::SyncMarkOverlay);
        if mark_changed || stop_changed {
            effects.push(AgentEffect::NotifyMarkOverlay);
        }

        let mut notify_drawer = false;
        if self.drawer_up {
            if (self.state.list_view || self.state.thread.is_none()) && self.project.close() {
                notify_drawer = true;
            }
            if is_lifecycle && self.state.list_view {
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            if (is_disconnected || (is_error && error_request.is_none())) && self.on_agent_error() {
                notify_drawer = true;
            }
            if is_project_made && self.project.making {
                self.project.close();
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
                effects.push(AgentEffect::SyncAgentView);
                notify_drawer = true;
            }
        }
        // A list of folders says where home is, whether or not the drawer is
        // up to show it: the next thing drawn shows folders under it as `~`.
        if let Some(listing) = dirs_listing {
            let learned = self.project.browse_home.as_deref() != Some(listing.home.as_str());
            if self.on_dirs_listed(listing) || learned {
                effects.push(AgentEffect::SyncAgentView);
                notify_drawer = true;
            }
        }

        if let Some((req_id, withdrawn)) = resolved_share_request
            && let Some((key, is_allowance)) = self.pending_share_answers.remove(&req_id)
        {
            if withdrawn {
                self.release_failed_share_card(&key, &req_id, is_allowance, true, &mut effects);
            } else if is_allowance {
                // Card succeeded with an Allowance: any prior deferred orphan is now owned by this card.
                self.orphaned_allowances.remove(&key);
            } else if !matches!(key.kind.as_str(), "use_window" | "use_display") {
                // A one-time share serves its card alone, so it goes once Lever
                // answers the card, used or not: Lever answers a card though
                // the act it let through failed and left the share unused.
                // A use share lasts the turn instead.
                effects.push(AgentEffect::RevokeShare {
                    thread: key.thread,
                    kind: Some(key.kind),
                    target: key.target,
                    token: Some(req_id),
                });
            }
        }

        if is_disconnected {
            self.take_pending_question(true);
            self.submitted = None;
            self.unsent_attach = None;
            self.pending_clipboard_allowance.clear();
            self.pending_visual_allowance.clear();
            self.pending_use_allowance.clear();
            self.orphaned_allowances.clear();
            if let Some(pending) = self.pending_new_thread_shares.take() {
                effects.push(AgentEffect::RevokeShare {
                    thread: pending.pending_key,
                    kind: None,
                    target: None,
                    token: None,
                });
            }
            for (key, token) in std::mem::take(&mut self.pending_once_sends) {
                if token.is_some()
                    || (!self.state.has_allowance(&key.thread, &key.kind, key.target.as_deref())
                        && !self.has_allowance_holder(&key))
                {
                    effects.push(AgentEffect::RevokeShare {
                        thread: key.thread,
                        kind: Some(key.kind),
                        target: key.target,
                        token,
                    });
                }
            }
            let pending: Vec<_> = self.pending_share_answers.drain().collect();
            for (req_id, (key, is_allowance)) in pending {
                self.release_failed_share_card(&key, &req_id, is_allowance, true, &mut effects);
            }
        }
        if is_error {
            if let Some(req_id) = error_request.as_deref() {
                // Error belongs to a specific `answer-share` request: correlate
                // by exact request ID and release this card's holder so an
                // orphaned grant is revoked iff no other holder owns an Allowance.
                if let Some((key, is_allowance)) = self.pending_share_answers.remove(req_id) {
                    let should_cleanup = error_code.as_deref() != Some("not-shared");
                    self.release_failed_share_card(&key, req_id, is_allowance, should_cleanup, &mut effects);
                }
            } else {
                self.revoke_unsent_shares(&mut effects);
            }
        }

        if is_sent {
            self.pending_once_sends.clear();
            self.unsent_attach = None;
            if let Some(pending) = self.pending_new_thread_shares.take()
                && let Some(thread) = self.state.thread.clone()
            {
                let mut any_bind = false;
                for (kind, target, is_allowance) in pending.grants {
                    if matches!(kind.as_str(), "use_window" | "use_display") {
                        any_bind = true;
                    }
                    if is_allowance {
                        any_bind = true;
                        let key = AllowanceKey {
                            thread: thread.clone(),
                            kind: kind.clone(),
                            target: target.clone(),
                        };
                        self.add_allowance_holder(key, AllowanceHolder::Composer);
                        if kind == "clipboard" {
                            if !self.state.has_clipboard_allowance(&thread) {
                                self.pending_clipboard_allowance.insert(thread.clone());
                            }
                        } else if let Some(t) = target.clone()
                            && let Some(parsed) = VisualShareTarget::from_kind_target(&kind, t)
                            && !self.state.has_allowance(&thread, parsed.kind(), Some(parsed.target()))
                        {
                            self.pending_visual_allowance.insert(thread.clone(), parsed);
                        } else if let Some(t) = target
                            && let Some(parsed) = VisualShareTarget::from_use_kind_target(&kind, t)
                            && !self
                                .state
                                .has_allowance(&thread, parsed.use_kind(), Some(parsed.target()))
                        {
                            self.pending_use_allowance.insert(thread.clone(), parsed);
                        }
                    }
                }
                if any_bind {
                    effects.push(AgentEffect::BindShare {
                        from: pending.pending_key,
                        thread,
                    });
                }
            }
            if let Some((key, submitted_text)) = self.submitted.take() {
                let new_key = draft_key(&self.state);
                let open_input = self.drawer_up.then_some(self.current_draft.as_str());
                if let Some(next) =
                    reconcile_draft_on_sent(&mut self.drafts, &key, &new_key, &submitted_text, open_input)
                {
                    if self.dismissed.as_deref().is_some_and(|closed| closed != next) {
                        self.dismissed = None;
                    }
                    self.current_draft = next.clone();
                    effects.push(AgentEffect::SetComposerText(next));
                }
            }
            if self.drawer_up {
                effects.push(AgentEffect::ScrollToBottomIfNearBottom);
                notify_drawer = true;
            }
        } else if changed && should_scroll && self.drawer_up {
            effects.push(AgentEffect::ScrollToBottomIfNearBottom);
            notify_drawer = true;
        }

        self.sync_pending_question(&mut effects);
        self.mark_thread_in_front_seen(&mut effects);

        if self.drawer_up {
            self.reconcile_ui(&mut effects);
            if sign_in_finished && !effects.iter().any(|e| matches!(e, AgentEffect::AgentKeyboard(true))) {
                effects.push(AgentEffect::AgentKeyboard(true));
            }
        }

        if mark_changed || stop_changed {
            effects.push(AgentEffect::RefreshWindows);
        } else if (changed || notify_drawer) && self.drawer_up {
            effects.push(AgentEffect::NotifyDrawer);
        }

        effects
    }

    /// Handles an intent from the person or shell.
    pub fn handle_intent(&mut self, intent: AgentIntent) -> Vec<AgentEffect> {
        let mut effects = Vec::new();
        match intent {
            AgentIntent::DrawerOpened => {
                self.drawer_up = true;
                self.reset_ephemeral_drawer_ui();
                let prev_mark = self.state.mark;
                if self.state.on_drawer_opened() {
                    effects.push(AgentEffect::LogMarkChange {
                        prev: prev_mark,
                        next: self.state.mark,
                    });
                }
                let draft = self.drafts.get(&draft_key(&self.state)).cloned().unwrap_or_default();
                self.current_draft = draft.clone();
                if !draft.is_empty() {
                    effects.push(AgentEffect::SetComposerText(draft));
                }
                self.sync_pending_question(&mut effects);
                if !self.state.turns.is_empty() {
                    effects.push(AgentEffect::ScrollToBottom);
                }
                let target = if self.state.list_view || self.state.needs_first_run_card() {
                    FocusTarget::Surface
                } else {
                    FocusTarget::Composer
                };
                effects.push(AgentEffect::Focus(target));
                if self.state.configured {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus));
                }
                self.reconcile_ui(&mut effects);
                effects.push(AgentEffect::SyncMarkOverlay);
                effects.push(AgentEffect::AgentKeyboard(true));
                effects.push(AgentEffect::RefreshWindows);
            }
            AgentIntent::DrawerClosed => {
                self.drawer_up = false;
                let prev_mark = self.state.mark;
                if self.state.on_drawer_closed() {
                    effects.push(AgentEffect::LogMarkChange {
                        prev: prev_mark,
                        next: self.state.mark,
                    });
                }
                self.reset_ephemeral_drawer_ui();
                effects.push(AgentEffect::SyncMarkOverlay);
                effects.push(AgentEffect::AgentKeyboard(false));
                effects.push(AgentEffect::RefreshWindows);
            }
            AgentIntent::TakeKeyboard => {
                let target = if self.state.list_view || self.state.needs_first_run_card() {
                    FocusTarget::Surface
                } else {
                    FocusTarget::Composer
                };
                effects.push(AgentEffect::Focus(target));
                if self.state.configured {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus));
                }
                effects.push(AgentEffect::AgentKeyboard(true));
            }
            AgentIntent::DraftChanged(text) => {
                if let Some(pq) = &mut self.pending_question {
                    let req_id = pq.request_id.clone();
                    let active_qid = self
                        .state
                        .turns
                        .iter()
                        .flat_map(|t| t.requests.iter())
                        .find(|r| r.id == req_id)
                        .and_then(|r| r.questions.get(pq.question_index))
                        .map(|q| q.id.clone());
                    self.current_draft = text.clone();
                    if let Some(qid) = active_qid {
                        pq.drafts.entry(qid).or_default().custom = text;
                    }
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                    return effects;
                }
                let text_changed = text != self.current_draft;
                self.current_draft = text.clone();
                if self.dismissed.as_deref().is_some_and(|closed| closed != text) {
                    self.dismissed = None;
                }
                if !self.state.list_view {
                    if text_changed && self.said_of.as_deref() != Some(text.as_str()) {
                        self.said_of = None;
                        self.state.error = None;
                    }
                    let key = draft_key(&self.state);
                    if text.trim().is_empty() || slash::is_drawer_command(&text) {
                        self.drafts.remove(&key);
                    } else {
                        self.drafts.insert(key, text);
                    }
                }
                self.reconcile_ui(&mut effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::ProjectNameChanged(name) => {
                let changed = name != self.project.name;
                self.project.name = name.clone();
                if changed {
                    self.project.error = None;
                    self.state.error = None;
                }
                if let Some(place) = self.project.place.clone() {
                    let offered = join_project_place(&place, &name);
                    if self.project.folder != offered {
                        self.project.folder = offered.clone();
                        effects.push(AgentEffect::SetProjectFolderText(offered));
                    }
                }
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::ProjectFolderChanged(folder) => {
                let changed = folder != self.project.folder;
                self.project.folder = folder.clone();
                if changed {
                    self.project.error = None;
                    self.state.error = None;
                }
                if let Some(place) = self.project.place.as_deref() {
                    let offered = join_project_place(place, &self.project.name);
                    if folder != offered {
                        self.project.place = None;
                    }
                }
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::Enter => {
                self.enter(&mut effects);
            }
            AgentIntent::TakeMenuRow => {
                if let Some(menu) = self.menu() {
                    self.take(&menu, &mut effects);
                }
            }
            AgentIntent::ClickMenuRow(at) => {
                self.highlight = at;
                if let Some(menu) = self.menu() {
                    self.take(&menu, &mut effects);
                }
                if !effects.iter().any(|e| matches!(e, AgentEffect::Focus(_))) {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            AgentIntent::HoverMenuRow(at) => {
                if self.highlight != at {
                    self.highlight = at;
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::StepMenu(by) => {
                if let Some(menu) = self.menu() {
                    let rows = menu.items.len() as isize;
                    if rows > 0 {
                        self.highlight = (self.highlight as isize + by).rem_euclid(rows) as usize;
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::StepProvider(by) => {
                if let Some(menu) = self.menu() {
                    let at = menu
                        .rail
                        .iter()
                        .position(|p| Some(&p.id) == menu.provider.as_ref())
                        .unwrap_or(0) as isize;
                    let rows = menu.rail.len() as isize;
                    if rows > 0 {
                        self.provider = Some(menu.rail[(at + by).rem_euclid(rows) as usize].id.clone());
                        self.reconcile_ui(&mut effects);
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::SelectProvider(provider) => {
                self.provider = Some(provider);
                self.reconcile_ui(&mut effects);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::Dismiss => {
                if self.share_menu.is_some() {
                    self.share_menu = None;
                    self.visual_picker_target = None;
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                } else if self.confirm_delete {
                    self.apply_action(ThreadAction::CancelDelete, &mut effects);
                } else if self.project_form_open() {
                    self.apply_action(ThreadAction::CancelMakeProject, &mut effects);
                } else if self.menu().is_some() {
                    self.dismissed = Some(self.current_draft.clone());
                    self.reconcile_ui(&mut effects);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::StopTurn => {
                self.stop_turn(&mut effects);
            }
            // Fulcrum already stopped for its key, but a resume still queued
            // on the share worker could clear that stop, so both paths tell
            // Fulcrum again, in order behind it.
            AgentIntent::StopAllFromMark | AgentIntent::StopAllFromCompositor => {
                self.stop_all_hands(&mut effects);
            }
            AgentIntent::AnswerRequest { request, answer } => {
                self.answer_request(request, answer, &mut effects);
                self.sync_pending_question(&mut effects);
            }
            AgentIntent::QuestionToggleOption {
                request,
                question_id,
                option_label,
            } => {
                self.question_toggle_option(request, question_id, option_label, &mut effects);
            }
            AgentIntent::QuestionAdvance { request } => {
                self.question_advance(request, &mut effects);
            }
            AgentIntent::QuestionPrevious { request } => {
                self.question_previous(request, &mut effects);
            }
            AgentIntent::AskToggleCollapsed => {
                if let Some(pq) = &mut self.pending_question {
                    pq.collapsed = !pq.collapsed;
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                } else if let Some(head_id) = self.active_ask_queue().into_iter().next().map(|a| a.id().to_string()) {
                    if self.collapsed_ask_id.as_deref() == Some(head_id.as_str()) {
                        self.collapsed_ask_id = None;
                    } else {
                        self.collapsed_ask_id = Some(head_id);
                    }
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::QuestionDismiss { request } => {
                self.answer_request(request, "no".into(), &mut effects);
                self.sync_pending_question(&mut effects);
            }
            AgentIntent::AnswerShare { request, answer } => {
                self.answer_share(request, answer, &mut effects);
                self.sync_pending_question(&mut effects);
            }
            AgentIntent::AnswerWaiting(place) => {
                self.answer_waiting(place, &mut effects);
            }
            AgentIntent::Action(action) => {
                self.apply_action(action, &mut effects);
            }
            #[cfg(any(test, feature = "gallery"))]
            AgentIntent::SharesChanged(allowances) => {
                let active_uses = self.state.active_uses.clone();
                let active_streams = self.state.active_streams.clone();
                let stopped = self.state.hands_stopped;
                self.apply_shares_state(allowances, active_uses, active_streams, stopped, &mut effects);
            }
            AgentIntent::SharesState {
                allowances,
                active_uses,
                active_streams,
                stopped,
            } => {
                self.apply_shares_state(allowances, active_uses, active_streams, stopped, &mut effects);
            }
            AgentIntent::AsksWaiting(threads) => {
                if self.state.set_ask_threads(threads) {
                    effects.push(AgentEffect::SyncMarkOverlay);
                    effects.push(AgentEffect::NotifyMarkOverlay);
                    effects.push(AgentEffect::RefreshWindows);
                    if self.drawer_up {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::RootState { yolo, allowances } => {
                if self.state.set_root_state(yolo, allowances) {
                    effects.push(AgentEffect::SyncMarkOverlay);
                    effects.push(AgentEffect::NotifyMarkOverlay);
                    effects.push(AgentEffect::RefreshWindows);
                    if self.drawer_up {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::SwitchYoloMode(on) => {
                effects.push(AgentEffect::Root(if on {
                    RootOp::AskYoloMode
                } else {
                    RootOp::YoloModeOff
                }));
            }
            AgentIntent::SwitchRootAllowance(on) => {
                if let Some(thread) = self.state.thread.clone() {
                    effects.push(AgentEffect::Root(if on {
                        RootOp::AskRootAllowance(thread)
                    } else {
                        RootOp::EndRootAllowance(thread)
                    }));
                }
            }
            AgentIntent::RootAskFailed(message) => {
                self.state.error = Some(message);
                if self.drawer_up {
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::ShareTakeHighlight(highlight) => {
                if self.state.set_take_highlight(highlight) {
                    effects.push(AgentEffect::SyncMarkOverlay);
                    effects.push(AgentEffect::NotifyMarkOverlay);
                    effects.push(AgentEffect::RefreshWindows);
                }
            }
            AgentIntent::DesktopSnapshot { snapshot, displays } => {
                let changed = self.apply_desktop_snapshot(snapshot, displays);
                if changed && self.drawer_up {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::DisplaysChanged(displays) => {
                let changed = self.apply_authoritative_displays(displays);
                if changed && self.drawer_up {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::ShareGrantFailed {
                thread,
                request,
                kind,
                target,
                message,
            } => {
                if let Some(req_id) = request.as_deref() {
                    let removed = self.pending_share_answers.remove(req_id);
                    let card_key = removed.map(|(k, _)| k).or_else(|| {
                        thread.as_ref().map(|tid| AllowanceKey {
                            thread: tid.clone(),
                            kind: kind.clone().unwrap_or_else(|| "clipboard".to_string()),
                            target: target.clone(),
                        })
                    });
                    if let Some(key) = card_key {
                        self.remove_allowance_holder(&key, &AllowanceHolder::Card(req_id.to_string()));
                        if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                            effects.push(AgentEffect::RevokeShare {
                                thread: key.thread,
                                kind: Some(key.kind),
                                target: key.target,
                                token: None,
                            });
                        }
                    }
                } else {
                    if let Some(pending) = self.pending_new_thread_shares.take() {
                        effects.push(AgentEffect::RevokeShare {
                            thread: pending.pending_key,
                            kind: None,
                            target: None,
                            token: None,
                        });
                    }
                    let failed_tid = thread.as_deref().or(self.state.thread.as_deref()).map(str::to_string);
                    if let Some(tid) = failed_tid {
                        let affects_clip = kind.is_none() || kind.as_deref() == Some("clipboard");
                        let affects_vis = kind.is_none() || matches!(kind.as_deref(), Some("window" | "display"));
                        let affects_use =
                            kind.is_none() || matches!(kind.as_deref(), Some("use_window" | "use_display"));
                        if affects_clip {
                            let was_pending = self.pending_clipboard_allowance.remove(&tid);
                            self.clipboard_attach_on_next_send.remove(&tid);
                            if was_pending {
                                let key = AllowanceKey::clipboard(tid.clone());
                                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                                if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                                    effects.push(AgentEffect::RevokeShare {
                                        thread: key.thread,
                                        kind: Some(key.kind),
                                        target: key.target,
                                        token: None,
                                    });
                                }
                            }
                        }
                        if affects_vis {
                            let matches_pending = self.pending_visual_allowance.get(&tid).is_some_and(|pending| {
                                kind.as_deref().is_none_or(|k| k == pending.kind())
                                    && target.as_deref().is_none_or(|t| t == pending.target())
                            });
                            if matches_pending && let Some(pending_target) = self.pending_visual_allowance.remove(&tid)
                            {
                                let key = AllowanceKey::visual(tid.clone(), &pending_target);
                                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                                if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                                    effects.push(AgentEffect::RevokeShare {
                                        thread: key.thread,
                                        kind: Some(key.kind),
                                        target: key.target,
                                        token: None,
                                    });
                                }
                            }
                            self.visual_attach_on_next_send.remove(&tid);
                        }
                        if affects_use {
                            let matches_pending = self.pending_use_allowance.get(&tid).is_some_and(|pending| {
                                kind.as_deref().is_none_or(|k| k == pending.use_kind())
                                    && target.as_deref().is_none_or(|t| t == pending.target())
                            });
                            if matches_pending && let Some(pending_target) = self.pending_use_allowance.remove(&tid) {
                                let key = AllowanceKey::use_target(tid.clone(), &pending_target);
                                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                                if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                                    effects.push(AgentEffect::RevokeShare {
                                        thread: key.thread,
                                        kind: Some(key.kind),
                                        target: key.target,
                                        token: None,
                                    });
                                }
                            }
                            self.use_attach_on_next_send.remove(&tid);
                        }
                        self.pending_once_sends.retain(|(k, _)| {
                            !(k.thread == tid
                                && kind.as_deref().is_none_or(|kd| kd == k.kind)
                                && target.as_deref().is_none_or(|t| Some(t) == k.target.as_deref()))
                        });
                    } else {
                        self.pending_once_sends.clear();
                    }
                }
                self.state.share_grant_failed(request.as_deref(), message);
                if request.is_none() {
                    self.on_agent_error();
                }
                if self.drawer_up {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::SendNotSent { message } => {
                // Held back by a Stop, or Fulcrum kept the hands: either way
                // they stay stopped, so the next message resumes them first.
                self.state.hands_stopped = true;
                self.submitted = None;
                // The message stays in the composer with the shares picked
                // for it, so sending it again carries them; the grants made
                // for this attempt go.
                self.restore_unsent_picks();
                self.revoke_unsent_shares(&mut effects);
                self.state.share_grant_failed(None, message);
                if self.drawer_up {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::ModelPickerFreeModels(enabled) => {
                self.set_composer_text("", &mut effects);
                if !self.apply_action(ThreadAction::ChooseFreeModels(enabled), &mut effects) {
                    self.reconcile_ui(&mut effects);
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::PickerOpened => {
                self.picker_open = true;
                self.share_menu = None;
                self.visual_picker_target = None;
                self.ask_for_picker(&mut effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::PickerClosed => {
                self.picker_open = false;
                // What could not be had while the picker was up is asked
                // for again the next time it opens.
                if self.state.modes_error.is_some() || self.state.models.is_empty() || self.state.modes.is_empty() {
                    self.asked_offer = false;
                }
                if self.state.instances.is_empty() {
                    self.asked_instances = false;
                }
                self.asked_instance_offers
                    .retain(|id| self.state.instance_offers.contains_key(id));
                self.asked_efforts.retain(|m| self.state.efforts.contains_key(m));
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::Pick(run) => {
                self.run_with(run, false, &mut effects);
                effects.push(AgentEffect::SyncAgentView);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::SignInLaunchResult(result) => {
                if let Err(error) = result {
                    self.state.sign_in_launched = false;
                    self.state.error = Some(error);
                    effects.push(AgentEffect::SyncAgentView);
                    if self.drawer_up {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
        }
        self.mark_thread_in_front_seen(&mut effects);
        effects
    }

    fn apply_shares_state(
        &mut self,
        allowances: Vec<ShareAllowance>,
        active_uses: Vec<ActiveWindowUse>,
        active_streams: Vec<ActiveCaptureStream>,
        stopped: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        // Only clear pending allowances that Fulcrum has actually confirmed
        // in this snapshot so a stale earlier `SharesChanged` (e.g. from a
        // prior revoke or another thread) cannot defeat a queued grant.
        let before_clip_len = self.pending_clipboard_allowance.len();
        let mut confirmed_keys = Vec::new();
        self.pending_clipboard_allowance.retain(|tid| {
            let confirmed = allowances
                .iter()
                .any(|a| a.thread == *tid && a.kind == "clipboard" && a.target.is_none());
            if confirmed {
                confirmed_keys.push(AllowanceKey::clipboard(tid.clone()));
            }
            !confirmed
        });
        let before_vis_len = self.pending_visual_allowance.len();
        self.pending_visual_allowance.retain(|tid, target| {
            let confirmed = allowances.iter().any(|a| {
                !a.turn_only
                    && a.thread == *tid
                    && a.kind == target.kind()
                    && a.target.as_deref() == Some(target.target())
            });
            if confirmed {
                confirmed_keys.push(AllowanceKey::visual(tid.clone(), target));
            }
            !confirmed
        });
        let before_use_len = self.pending_use_allowance.len();
        self.pending_use_allowance.retain(|tid, target| {
            let confirmed = allowances.iter().any(|a| {
                !a.turn_only
                    && a.thread == *tid
                    && a.kind == target.use_kind()
                    && a.target.as_deref() == Some(target.target())
            });
            if confirmed {
                confirmed_keys.push(AllowanceKey::use_target(tid.clone(), target));
            }
            !confirmed
        });
        let confirmed_pending = self.pending_clipboard_allowance.len() != before_clip_len
            || self.pending_visual_allowance.len() != before_vis_len
            || self.pending_use_allowance.len() != before_use_len;
        for key in &confirmed_keys {
            // Composer Allowance confirmed: any deferred orphan is now owned by Composer.
            self.orphaned_allowances.remove(key);
        }
        // Keep `allowance_holders` synchronized with Fulcrum's snapshot:
        // adopt externally/pre-existing allowances as `Composer` when no
        // card holds them, and drop confirmed holders no longer present
        // unless they are still provisional/in-flight.
        for a in &allowances {
            if !a.turn_only
                && matches!(
                    a.kind.as_str(),
                    "clipboard" | "window" | "display" | "use_window" | "use_display"
                )
            {
                let key = AllowanceKey {
                    thread: a.thread.clone(),
                    kind: a.kind.clone(),
                    target: a.target.clone(),
                };
                if !self.has_allowance_holder(&key) {
                    self.add_allowance_holder(key, AllowanceHolder::Composer);
                }
            }
        }
        let pending_cards: HashSet<&str> = self.pending_share_answers.keys().map(String::as_str).collect();
        let pending_clip = &self.pending_clipboard_allowance;
        let pending_vis = &self.pending_visual_allowance;
        let pending_use = &self.pending_use_allowance;
        self.allowance_holders.retain(|key, holders| {
            let live_in_fulcrum = allowances
                .iter()
                .any(|a| !a.turn_only && a.thread == key.thread && a.kind == key.kind && a.target == key.target);
            if !live_in_fulcrum {
                let composer_pending = match key.kind.as_str() {
                    "clipboard" => key.target.is_none() && pending_clip.contains(&key.thread),
                    "window" | "display" => pending_vis
                        .get(&key.thread)
                        .is_some_and(|t| t.kind() == key.kind && Some(t.target()) == key.target.as_deref()),
                    "use_window" | "use_display" => pending_use
                        .get(&key.thread)
                        .is_some_and(|t| t.use_kind() == key.kind && Some(t.target()) == key.target.as_deref()),
                    _ => false,
                };
                holders.retain(|h| match h {
                    AllowanceHolder::Composer => composer_pending,
                    AllowanceHolder::Card(req) => pending_cards.contains(req.as_str()),
                });
            }
            !holders.is_empty()
        });
        let prev_mark = self.state.mark;
        let prev_stream_active = self.state.any_capture_stream_active();
        if stopped {
            self.stop_unconfirmed = false;
        }
        let stopped = stopped || self.stop_unconfirmed;
        let changed = self
            .state
            .set_shares_state(allowances, active_uses, active_streams, stopped)
            || confirmed_pending;
        let mark_changed = self.state.mark != prev_mark;
        let stream_changed = self.state.any_capture_stream_active() != prev_stream_active;
        if mark_changed {
            effects.push(AgentEffect::LogMarkChange {
                prev: prev_mark,
                next: self.state.mark,
            });
        }
        effects.push(AgentEffect::SyncMarkOverlay);
        if mark_changed || stream_changed {
            effects.push(AgentEffect::NotifyMarkOverlay);
            effects.push(AgentEffect::RefreshWindows);
        }
        if changed && self.drawer_up {
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
        }
    }

    /// Archives or deletes `thread`, whichever thread is in front. Work in
    /// the thread in front is stopped before it is deleted, and Lever
    /// refuses to delete any other thread that is working.
    fn end_thread(&mut self, thread: String, delete: bool, effects: &mut Vec<AgentEffect>) {
        let in_front = self.state.thread.as_deref() == Some(thread.as_str());
        if !self.state.configured || (delete && in_front && self.state.can_stop()) {
            return;
        }
        // Only the thread in front waits on Lever's answer to be shown.
        if in_front {
            self.state.loading = true;
        }
        self.state.error = None;
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Lifecycle {
            thread,
            delete,
        }));
    }

    /// Drops what the shell kept for a thread that Lever archived or
    /// deleted, and ends its Shares.
    fn forget_ended_thread(&mut self, thread: &str, effects: &mut Vec<AgentEffect>) {
        self.drafts.remove(thread);
        self.pending_once_clipboard.remove(thread);
        self.pending_once_visual.remove(thread);
        self.pending_once_use.remove(thread);
        self.pending_clipboard_allowance.remove(thread);
        self.pending_visual_allowance.remove(thread);
        self.pending_use_allowance.remove(thread);
        self.clipboard_attach_on_next_send.remove(thread);
        self.visual_attach_on_next_send.remove(thread);
        self.use_attach_on_next_send.remove(thread);
        self.allowance_holders.retain(|key, _| key.thread != thread);
        self.orphaned_allowances.retain(|key| key.thread != thread);
        effects.push(AgentEffect::RevokeShare {
            thread: thread.to_string(),
            kind: None,
            target: None,
            token: None,
        });
    }

    /// Tells Lever the person has looked at the thread in front, once, when
    /// the drawer shows it and it is unread. A thread the person marked
    /// unread while it was in front stays so until they leave it.
    fn mark_thread_in_front_seen(&mut self, effects: &mut Vec<AgentEffect>) {
        let unread =
            |id: &str, threads: &[super::types::ThreadSummary]| threads.iter().any(|t| t.thread == id && t.unread);
        if let Some(sent) = self.seen_sent.as_deref()
            && !unread(sent, &self.state.threads)
        {
            self.seen_sent = None;
        }
        if !self.drawer_up || !self.state.configured || !self.state.connected {
            return;
        }
        let Some(thread) = self.looked_at().map(str::to_string) else {
            return;
        };
        if !unread(&thread, &self.state.threads) || self.seen_sent.as_deref() == Some(thread.as_str()) {
            return;
        }
        self.seen_sent = Some(thread.clone());
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::MarkUnread {
            thread,
            unread: false,
        }));
    }

    /// The thread the person is looking at: the one in front, once Lever
    /// has given it. A thread still being opened has not been shown, one
    /// that could not be opened never is, and one the person marked unread
    /// while it was in front stays unread until they leave it.
    fn looked_at(&self) -> Option<&str> {
        let thread = self.state.thread.as_deref()?;
        // The question before a delete takes the thread's place on screen.
        (!self.state.list_view
            && !self.confirm_delete
            && self.opened.as_deref() == Some(thread)
            && self.kept_unread.as_deref() != Some(thread))
        .then_some(thread)
    }

    fn set_composer_text(&mut self, text: impl Into<String>, effects: &mut Vec<AgentEffect>) {
        let text = text.into();
        self.current_draft = text.clone();
        if self.dismissed.as_deref().is_some_and(|closed| closed != text) {
            self.dismissed = None;
        }
        if !self.state.list_view {
            let key = draft_key(&self.state);
            if text.trim().is_empty() || slash::is_drawer_command(&text) {
                self.drafts.remove(&key);
            } else {
                self.drafts.insert(key, text.clone());
            }
        }
        if let Some(prev) = effects
            .iter_mut()
            .rev()
            .find(|e| matches!(e, AgentEffect::SetComposerText(_)))
        {
            *prev = AgentEffect::SetComposerText(text);
        } else {
            effects.push(AgentEffect::SetComposerText(text));
        }
    }

    fn on_dirs_listed(&mut self, listing: DirListing) -> bool {
        self.project.browse_loading = false;
        self.project.browse_home = Some(listing.home);
        if self.project.making && self.project.browse_open {
            self.project.browse_dir = Some(listing.path);
            self.project.browse_parent = listing.parent;
            self.project.browse_entries = listing.entries;
            self.project.error = None;
            true
        } else {
            false
        }
    }

    fn on_agent_error(&mut self) -> bool {
        if self.project.browse_loading {
            self.project.browse_loading = false;
            if self.project.browse_dir.is_none() {
                self.project.browse_open = false;
            }
            true
        } else {
            false
        }
    }

    /// Reconciles onboarding focus, post-`/model` `/effort ` autofill,
    /// `catalog_epoch` fetch-guard invalidation, menu close resets, highlight
    /// initialization, and on-demand Lever catalog fetches (`models`, `efforts`,
    /// `commands`). Previously lived inside `AgentSurface::render`.
    /// Asks Lever for what the open picker lists and does not have yet:
    /// what the harness offers, and the effort levels of the thread's
    /// Model. Each is asked for once.
    fn ask_for_picker(&mut self, effects: &mut Vec<AgentEffect>) {
        if !(self.state.configured && self.state.connected && !self.state.no_harness) {
            return;
        }
        if !self.asked_instances && self.state.instances.is_empty() {
            self.asked_instances = true;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchInstances));
        }
        if !self.asked_offer && !self.state.offer_known {
            self.asked_offer = true;
            if self.state.ask_offer() {
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                    instance: self.state.active_instance().map(str::to_string),
                    refresh: false,
                }));
            }
        }
        // Ask Lever for each enabled instance's Models so the picker lists
        // every enabled instance with its Models.
        let active = self.state.active_instance().map(str::to_string);
        let extra_instances: Vec<String> = self
            .state
            .enabled_instances()
            .into_iter()
            .map(|i| i.config.id.clone())
            .filter(|id| {
                Some(id.as_str()) != active.as_deref()
                    && !self.state.instance_offers.contains_key(id)
                    && !self.asked_instance_offers.contains(id)
            })
            .collect();
        for inst_id in extra_instances {
            self.asked_instance_offers.insert(inst_id.clone());
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                instance: Some(inst_id),
                refresh: false,
            }));
        }
        if let Some(model) = self.state.shown_model()
            && !self.state.efforts.contains_key(&model)
            && self.asked_efforts.insert(model.clone())
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                instance: self.state.active_instance().map(str::to_string),
                model,
            }));
        }
    }

    fn reconcile_ui(&mut self, effects: &mut Vec<AgentEffect>) {
        let needs_choice = self.state.needs_first_run_card();
        if self.was_choosing && !needs_choice {
            self.was_choosing = false;
            if !self.state.list_view {
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            effects.push(AgentEffect::AgentKeyboard(true));
        } else if !self.was_choosing && needs_choice {
            self.was_choosing = true;
            effects.push(AgentEffect::Focus(FocusTarget::Surface));
        }

        // The Model just picked is at hand, and Lever has said its effort
        // levels: they are offered next, in the message box that is empty.
        if let Some(model) = self.effort_after.clone() {
            if self.state.error.is_some() {
                self.effort_after = None;
            } else if self.state.shown_model().as_deref() == Some(model.as_str())
                && let Some(levels) = self.state.efforts.get(&model)
            {
                let has_levels = !levels.is_empty();
                self.effort_after = None;
                if has_levels && self.current_draft.is_empty() && !self.state.mode_locked() {
                    self.set_composer_text("/effort ", effects);
                }
            }
        }

        // Reset cached fetch guards whenever Lever connects, disconnects, or
        // changes free hosted Models / harness availability.
        if self.seen_catalog_epoch != self.state.catalog_epoch {
            self.seen_catalog_epoch = self.state.catalog_epoch;
            self.asked_offer = false;
            self.asked_instance_offers.clear();
            if self.state.instances.is_empty() {
                self.asked_instances = false;
            }
            self.asked_efforts.clear();
            self.asked_commands = None;
            self.asked_home = false;
        }

        // Where the person's home is, so that a folder under it shows as
        // `~`: Lever says with any list of folders, so one is asked for,
        // once a connection.
        if self.state.configured && self.state.connected && !self.asked_home && self.project.browse_home.is_none() {
            self.asked_home = true;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::ListDirs { path: None }));
        }

        let menu = self.menu();
        let menu_kind = menu.as_ref().map(|m| m.kind);
        if self.last_menu_kind != menu_kind {
            if self.last_menu_kind == Some(MenuKind::Models) {
                self.provider = None;
            }
            if should_reset_offer_on_menu_close(self.last_menu_kind, &self.state) {
                self.asked_offer = false;
            }
            if self.last_menu_kind == Some(MenuKind::Efforts) {
                self.asked_efforts.retain(|m| self.state.efforts.contains_key(m));
            }
            if self.last_menu_kind == Some(MenuKind::Commands) && self.state.harness_commands().is_empty() {
                self.asked_commands = None;
            }
            self.last_menu_kind = menu_kind;
        }

        // The list starts on the choice the thread is at each time it is a
        // list of something else, or once its choices arrive from Lever.
        let list_for = menu
            .as_ref()
            .map(|menu| list_for_key(menu, &self.current_draft))
            .unwrap_or_default();
        if list_for != self.list_for {
            self.highlight = menu.as_ref().map(Menu::start).unwrap_or(0);
            self.list_for = list_for;
        }

        // A harness that is running says what it offers without being
        // started for it, so the thread's Model shows by its name.
        if self.state.configured
            && !self.asked_offer
            && self.state.connected
            && self.state.harness_started
            && !self.state.offer_known
        {
            self.asked_offer = true;
            if self.state.ask_offer() {
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                    instance: self.state.active_instance().map(str::to_string),
                    refresh: false,
                }));
            }
        }

        // The picker that is up learns the thread's Model when the harness
        // says what it offers, and needs that Model's effort levels then.
        if self.picker_open {
            self.ask_for_picker(effects);
        }

        // What the open list needs of Lever is asked for once.
        if let Some(menu) = &menu
            && self.state.configured
        {
            match &menu.wants {
                Some(Wants::Offer) if !self.asked_offer => {
                    self.asked_offer = true;
                    if self.state.ask_offer() {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                            instance: self.state.active_instance().map(str::to_string),
                            refresh: false,
                        }));
                    }
                }
                Some(Wants::Efforts(model)) if self.asked_efforts.insert(model.clone()) => {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                        instance: self.state.active_instance().map(str::to_string),
                        model: model.clone(),
                    }));
                }
                _ => {}
            }
            if menu.kind == MenuKind::Commands
                && self.state.connected
                && !self.state.no_harness
                && self.asked_commands.as_ref() != Some(&self.state.thread)
            {
                self.asked_commands = Some(self.state.thread.clone());
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchCommands {
                    thread: self.state.thread.clone(),
                    instance: self
                        .state
                        .thread
                        .is_none()
                        .then(|| self.state.active_instance().map(str::to_string))
                        .flatten(),
                }));
            }
        }

        let list_open = menu.is_some();
        let rail_open = menu.as_ref().is_some_and(|m| !m.rail.is_empty());
        effects.push(AgentEffect::SyncComposerMenu { list_open, rail_open });
    }

    fn apply_desktop_snapshot(&mut self, snapshot: Snapshot, displays: Vec<String>) -> bool {
        let mut changed = !self.desktop_known;
        self.desktop_known = true;
        if self.active_workspace != snapshot.workspace {
            self.active_workspace = snapshot.workspace;
            changed = true;
        }
        let next_windows: Vec<ShareableWindow> = snapshot
            .clients
            .iter()
            .filter(|c| !c.address.is_empty() && c.class != WINDOW_APP_ID)
            .map(|c| ShareableWindow {
                id: c.address.clone(),
                app_id: c.class.clone(),
                title: c.title.clone(),
                workspace: c.workspace.id,
                output: c.output.clone(),
            })
            .collect();
        let mut next_displays = Vec::new();
        for d in displays {
            if !d.trim().is_empty() && !next_displays.contains(&d) {
                next_displays.push(d);
            }
        }
        if !next_displays.is_empty() {
            self.displays_authoritative = true;
        } else if !self.displays_authoritative {
            for w in &next_windows {
                if !w.output.trim().is_empty() && !next_displays.contains(&w.output) {
                    next_displays.push(w.output.clone());
                }
            }
        }
        if self.shareable_windows != next_windows {
            self.shareable_windows = next_windows;
            changed = true;
        }
        if self.shareable_displays != next_displays {
            self.shareable_displays = next_displays;
            changed = true;
        }
        // Update the default active window behind the Agent's surface without
        // ever moving an already-pinned visual Share target.
        if !snapshot.active.address.is_empty() && snapshot.active.class != WINDOW_APP_ID {
            let next_active = Some(snapshot.active.address);
            if self.last_active_window != next_active {
                self.last_active_window = next_active;
                changed = true;
            }
        } else if let Some(id) = self.last_active_window.as_deref()
            && !self
                .shareable_windows
                .iter()
                .any(|w| w.id == id && w.workspace == self.active_workspace)
        {
            self.last_active_window = None;
            changed = true;
        }
        if self.prune_stale_visual_targets() {
            changed = true;
        }
        changed
    }

    fn apply_authoritative_displays(&mut self, displays: Vec<String>) -> bool {
        let mut changed = !self.desktop_known;
        self.desktop_known = true;
        self.displays_authoritative = true;
        let mut next_displays = Vec::new();
        for d in displays {
            if !d.trim().is_empty() && !next_displays.contains(&d) {
                next_displays.push(d);
            }
        }
        if self.shareable_displays != next_displays {
            self.shareable_displays = next_displays;
            changed = true;
        }
        if self.prune_stale_visual_targets() {
            changed = true;
        }
        changed
    }

    fn prune_stale_visual_targets(&mut self) -> bool {
        let mut changed = false;
        // Automatically clear any staged/pending visual share whose pinned
        // window closed or display disconnected.
        let live_windows: HashSet<&str> = self.shareable_windows.iter().map(|w| w.id.as_str()).collect();
        let live_displays: HashSet<&str> = self.shareable_displays.iter().map(String::as_str).collect();
        let is_live = |target: &VisualShareTarget| match target {
            VisualShareTarget::Window(id) => live_windows.contains(id.as_str()),
            VisualShareTarget::Display(name) => live_displays.contains(name.as_str()),
        };
        if let Some(target) = self.new_thread_visual.target()
            && !is_live(target)
        {
            self.new_thread_visual = VisualShareMode::Off;
            changed = true;
        }
        if let Some(target) = self.new_thread_use.target()
            && !is_live(target)
        {
            self.new_thread_use = VisualShareMode::Off;
            changed = true;
        }
        if let Some(target) = self.visual_picker_target.as_ref()
            && !is_live(target)
        {
            self.visual_picker_target = None;
            changed = true;
        }
        let before_once = self.pending_once_visual.len();
        self.pending_once_visual.retain(|_, target| is_live(target));
        if self.pending_once_visual.len() != before_once {
            changed = true;
        }
        let before_once_use = self.pending_once_use.len();
        self.pending_once_use.retain(|_, target| is_live(target));
        if self.pending_once_use.len() != before_once_use {
            changed = true;
        }
        let mut stale_pending_visual = Vec::new();
        self.pending_visual_allowance.retain(|tid, target| {
            let keep = is_live(target);
            if !keep {
                stale_pending_visual.push((tid.clone(), target.clone()));
            }
            keep
        });
        let mut stale_pending_use = Vec::new();
        self.pending_use_allowance.retain(|tid, target| {
            let keep = is_live(target);
            if !keep {
                stale_pending_use.push((tid.clone(), target.clone()));
            }
            keep
        });
        let before_attach = self.visual_attach_on_next_send.len();
        self.visual_attach_on_next_send.retain(|_, target| is_live(target));
        if self.visual_attach_on_next_send.len() != before_attach {
            changed = true;
        }
        let before_use_attach = self.use_attach_on_next_send.len();
        self.use_attach_on_next_send.retain(|_, target| is_live(target));
        if self.use_attach_on_next_send.len() != before_use_attach {
            changed = true;
        }
        if !stale_pending_visual.is_empty() {
            changed = true;
            for (tid, target) in stale_pending_visual {
                let key = AllowanceKey::visual(tid.clone(), &target);
                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                self.orphaned_allowances.remove(&key);
                if self.visual_attach_on_next_send.get(&tid) == Some(&target) {
                    self.visual_attach_on_next_send.remove(&tid);
                }
            }
        }
        if !stale_pending_use.is_empty() {
            changed = true;
            for (tid, target) in stale_pending_use {
                let key = AllowanceKey::use_target(tid.clone(), &target);
                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                self.orphaned_allowances.remove(&key);
                if self.use_attach_on_next_send.get(&tid) == Some(&target) {
                    self.use_attach_on_next_send.remove(&tid);
                }
            }
        }
        changed
    }

    /// Applies a `ThreadAction`. Returns `true` when it ran reconciliation and
    /// drawer notification, or `false` if it returned early without doing so.
    fn apply_action(&mut self, action: ThreadAction, effects: &mut Vec<AgentEffect>) -> bool {
        let allowed_while_busy = matches!(
            action,
            ThreadAction::Act(_)
                | ThreadAction::ActWhole(_)
                | ThreadAction::Context(_)
                | ThreadAction::Acts(_)
                | ThreadAction::Subagent(_)
                | ThreadAction::SignIn
                | ThreadAction::OpenSettings { .. }
                | ThreadAction::ChooseFreeModels(_)
                | ThreadAction::Unqueue(_)
                | ThreadAction::EndWait(_)
                | ThreadAction::CancelMakeProject
                | ThreadAction::ToggleShareMenu
                | ThreadAction::PickClipboardShare(_)
                | ThreadAction::ClearClipboardShare
                | ThreadAction::ToggleVisualShareMenu
                | ThreadAction::SelectVisualTarget(_)
                | ThreadAction::PickVisualShare { .. }
                | ThreadAction::ClearVisualShare
                | ThreadAction::RevokeVisualAllowance(_)
                | ThreadAction::ToggleUseShareMenu
                | ThreadAction::PickUseShare { .. }
                | ThreadAction::ClearUseShare
                | ThreadAction::RevokeUseShare(_)
                | ThreadAction::Rename { .. }
                | ThreadAction::RegenerateTitle(_)
                | ThreadAction::MarkUnread(_)
                | ThreadAction::Copy { .. }
        );
        if (self.state.sending || self.state.loading) && !allowed_while_busy {
            return false;
        }
        match action {
            ThreadAction::List => {
                self.take_pending_question(true);
                self.collapsed_ask_id = None;
                self.sync_composer_placeholder(effects);
                self.state.list_view = true;
                self.kept_unread = None;
                self.confirm_delete = false;
                self.delete_target = None;
                self.share_menu = None;
                self.visual_picker_target = None;
                self.project.close();
                effects.push(AgentEffect::ResetScroll);
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::New | ThreadAction::Open(_) => {
                if !self.state.connected {
                    return false;
                }
                self.take_pending_question(true);
                self.collapsed_ask_id = None;
                self.kept_unread = None;
                self.confirm_delete = false;
                self.delete_target = None;
                self.share_menu = None;
                self.visual_picker_target = None;
                self.project.close();
                let thread = match action {
                    ThreadAction::Open(t) => Some(t),
                    _ => {
                        self.new_thread_clipboard = ClipboardShareMode::Off;
                        self.new_thread_visual = VisualShareMode::Off;
                        self.new_thread_use = VisualShareMode::Off;
                        None
                    }
                };
                if self.state.select_thread(thread.clone()) {
                    // A thread that is picked is read from Lever again, the
                    // one in front too when it is picked from the list: it
                    // is not shown until Lever has given it.
                    self.opened = None;
                    if self.state.configured {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Select { thread }));
                    }
                }
                let draft = self.drafts.get(&draft_key(&self.state)).cloned().unwrap_or_default();
                self.set_composer_text(draft, effects);
                self.sync_pending_question(effects);
                self.expanded_acts.clear();
                self.whole_acts.clear();
                self.expanded_context.clear();
                self.opened_turns.clear();
                self.expanded_subagents.clear();
                self.asked_commands = None;
                self.provider = None;
                self.effort_after = None;
                effects.push(AgentEffect::ResetScroll);
                effects.push(AgentEffect::ScrollToBottom);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::AskMakeProject => {
                let can_open = self.state.thread.is_some() && self.state.connected && !self.state.mode_locked();
                if !can_open {
                    return false;
                }
                self.confirm_delete = false;
                self.project.close();
                self.project.making = true;
                self.project.place = Some("~/Projects".into());
                self.project.name.clear();
                self.project.folder = "~/Projects".into();
                self.state.error = None;
                effects.push(AgentEffect::SetProjectNameText(String::new()));
                effects.push(AgentEffect::SetProjectFolderText("~/Projects".into()));
                effects.push(AgentEffect::ProjectFormOpened);
                effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
            }
            ThreadAction::CancelMakeProject => {
                self.project.close();
                self.state.error = None;
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::PickProjectPlace(place) => {
                let next = join_project_place(&place, &self.project.name);
                self.project.place = Some(place);
                self.project.browse_open = false;
                self.project.browse_loading = false;
                self.project.error = None;
                self.state.error = None;
                self.project.folder = next.clone();
                effects.push(AgentEffect::SetProjectFolderText(next));
                if self.project.name.trim().is_empty() {
                    effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
                } else {
                    effects.push(AgentEffect::Focus(FocusTarget::ProjectFolder));
                }
            }
            ThreadAction::ToggleProjectBrowse => {
                if self.project.browse_open {
                    self.project.browse_open = false;
                    self.project.browse_loading = false;
                } else if self.state.configured {
                    self.project.error = None;
                    self.project.browse_open = true;
                    self.project.browse_loading = true;
                    let start = browse_start_path(&self.project.folder);
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::ListDirs { path: start }));
                } else {
                    self.project.error = Some("The Agent is not reachable right now.".into());
                }
            }
            ThreadAction::BrowseProjectDir(dir) => {
                if self.state.configured {
                    self.project.error = None;
                    self.project.browse_open = true;
                    self.project.browse_loading = true;
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::ListDirs {
                        path: Some(dir),
                    }));
                }
            }
            ThreadAction::UseProjectFolder(folder) => {
                self.project.place = None;
                self.project.browse_open = false;
                self.project.browse_loading = false;
                self.project.error = None;
                self.state.error = None;
                self.project.folder = folder.clone();
                effects.push(AgentEffect::SetProjectFolderText(folder));
                effects.push(AgentEffect::Focus(FocusTarget::ProjectFolder));
            }
            ThreadAction::ConfirmMakeProject => {
                let validated =
                    validate_project_form(&self.project.name, &self.project.folder, self.project.place.as_deref());
                let (req_name, req_place, req_path) = match validated {
                    Ok(triple) => triple,
                    Err(why) => {
                        self.project.error = Some(why);
                        effects.push(AgentEffect::SyncAgentView);
                        effects.push(AgentEffect::NotifyDrawer);
                        return true;
                    }
                };
                self.project.error = None;
                if self.state.connected
                    && !self.state.mode_locked()
                    && self.state.configured
                    && let Some(thread) = self.state.thread.clone()
                {
                    self.state.loading = true;
                    self.state.error = None;
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::MakeProject {
                        thread,
                        name: req_name,
                        place: req_place,
                        path: req_path,
                    }));
                }
            }
            ThreadAction::AskDelete => {
                self.project.close();
                self.confirm_delete = true;
                self.delete_target = None;
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::AskDeleteThread(thread) => {
                self.project.close();
                self.share_menu = None;
                self.confirm_delete = true;
                // The thread in front is asked about as it always was.
                self.delete_target = (self.state.thread.as_deref() != Some(thread.as_str())).then_some(thread);
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::CancelDelete => {
                self.confirm_delete = false;
                self.delete_target = None;
                effects.push(AgentEffect::Focus(
                    if self.state.list_view || self.state.thread.is_none() {
                        FocusTarget::Surface
                    } else {
                        FocusTarget::Composer
                    },
                ));
            }
            ThreadAction::Archive | ThreadAction::Delete => {
                let delete = matches!(action, ThreadAction::Delete);
                let target = self
                    .delete_target
                    .take()
                    .filter(|_| delete)
                    .or_else(|| self.state.thread.clone());
                if let Some(thread) = target {
                    self.end_thread(thread, delete, effects);
                }
                self.confirm_delete = false;
            }
            ThreadAction::ArchiveThread(thread) => self.end_thread(thread, false, effects),
            ThreadAction::Rename { thread, title } => {
                let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                let named = self
                    .state
                    .threads
                    .iter()
                    .find(|t| t.thread == thread)
                    .map(|t| t.title.as_str());
                if title.is_empty() {
                    self.state.error = Some("A thread's title cannot be empty.".into());
                } else if named != Some(title.as_str()) && self.state.configured {
                    self.state.error = None;
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::Rename { thread, title }));
                }
            }
            ThreadAction::RegenerateTitle(thread) => {
                if self.state.configured {
                    self.state.error = None;
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::RegenerateTitle { thread }));
                }
            }
            ThreadAction::MarkUnread(thread) => {
                if self.state.configured {
                    if self.state.thread.as_deref() == Some(thread.as_str()) {
                        self.kept_unread = Some(thread.clone());
                    }
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::MarkUnread {
                        thread,
                        unread: true,
                    }));
                }
            }
            ThreadAction::Copy { thread, what } => match what {
                CopyWhat::Id => effects.push(AgentEffect::Copy(thread)),
                CopyWhat::Path => {
                    let folder = self
                        .state
                        .threads
                        .iter()
                        .find(|t| t.thread == thread)
                        .map(|t| t.cwd.clone())
                        .filter(|cwd| !cwd.is_empty());
                    match folder {
                        Some(folder) => effects.push(AgentEffect::Copy(folder)),
                        None => self.state.error = Some("This thread has no folder to copy.".into()),
                    }
                }
                CopyWhat::Thread => {
                    if self.state.configured {
                        self.state.error = None;
                        self.copying.insert(thread.clone());
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Transcript { thread }));
                    }
                }
            },
            ThreadAction::Unqueue(id) => {
                if self.state.configured
                    && let Some(thread) = self.state.thread.clone()
                {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::Unqueue {
                        thread,
                        queued: id,
                    }));
                }
            }
            ThreadAction::EndWait(wait) => {
                if self.state.configured {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::EndWait { wait }));
                }
            }
            ThreadAction::Act(id) => {
                if !self.expanded_acts.remove(&id) {
                    self.expanded_acts.insert(id);
                }
            }
            ThreadAction::ActWhole(id) => {
                if !self.whole_acts.remove(&id) {
                    self.whole_acts.insert(id);
                }
            }
            ThreadAction::Context(turn) => {
                if !self.expanded_context.remove(&turn) {
                    self.expanded_context.insert(turn);
                }
            }
            ThreadAction::Acts(turn) => {
                if !self.opened_turns.remove(&turn) {
                    self.opened_turns.insert(turn);
                }
            }
            ThreadAction::Subagent(id) => {
                if !self.expanded_subagents.remove(&id) {
                    self.expanded_subagents.insert(id);
                }
            }
            ThreadAction::ChooseFreeModels(enabled) => {
                if self.state.connected && !self.state.no_harness && self.state.configured {
                    self.state.error = None;
                    if enabled {
                        self.state.sign_in_launched = false;
                    }
                    let instance = self.state.opencode_instance_id().map(str::to_string);
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetFreeModels {
                        instance,
                        enabled,
                    }));
                }
            }
            ThreadAction::SignIn => {
                if self.state.connected && !self.state.no_harness {
                    self.state.error = None;
                    self.state.sign_in_launched = true;
                    effects.push(AgentEffect::AgentKeyboard(false));
                    effects.push(AgentEffect::LaunchSignIn);
                }
            }
            ThreadAction::OpenSettings { page } => {
                self.state.error = None;
                effects.push(AgentEffect::AgentKeyboard(false));
                effects.push(AgentEffect::LaunchSettings { page });
            }
            ThreadAction::ToggleShareMenu => {
                if self.state.connected && !self.state.no_harness && !self.state.needs_model_choice() {
                    self.share_menu = if self.share_menu == Some(ShareMenuKind::Clipboard) {
                        None
                    } else {
                        Some(ShareMenuKind::Clipboard)
                    };
                    self.visual_picker_target = None;
                    self.state.error = None;
                }
            }
            ThreadAction::PickClipboardShare(mode) => {
                self.share_menu = None;
                self.state.error = None;
                match (self.state.thread.clone(), mode) {
                    (None, ClipboardShareMode::Off) => {
                        self.new_thread_clipboard = ClipboardShareMode::Off;
                    }
                    (None, ClipboardShareMode::Once) => {
                        self.new_thread_clipboard = ClipboardShareMode::Once;
                    }
                    (None, ClipboardShareMode::Allowance) => {
                        self.new_thread_clipboard = ClipboardShareMode::Allowance;
                    }
                    (Some(tid), ClipboardShareMode::Off) => {
                        self.clear_clipboard_share_for_thread(tid, effects);
                    }
                    (Some(tid), ClipboardShareMode::Once) => {
                        self.pending_once_clipboard.insert(tid);
                    }
                    (Some(tid), ClipboardShareMode::Allowance) => {
                        self.pending_once_clipboard.remove(&tid);
                        self.add_allowance_holder(AllowanceKey::clipboard(tid.clone()), AllowanceHolder::Composer);
                        if !self.state.has_clipboard_allowance(&tid) {
                            self.pending_clipboard_allowance.insert(tid.clone());
                        }
                        self.clipboard_attach_on_next_send.insert(tid.clone());
                        effects.push(AgentEffect::GrantShare(ShareGrant {
                            thread: tid,
                            kind: "clipboard".to_string(),
                            target: None,
                            scope: "allowance".to_string(),
                            token: None,
                        }));
                    }
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::ClearClipboardShare => {
                self.share_menu = None;
                self.state.error = None;
                match self.state.thread.clone() {
                    None => {
                        self.new_thread_clipboard = ClipboardShareMode::Off;
                    }
                    Some(tid) => {
                        self.clear_clipboard_share_for_thread(tid, effects);
                    }
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::ToggleVisualShareMenu => {
                if self.state.connected && !self.state.no_harness && !self.state.needs_model_choice() {
                    if self.share_menu == Some(ShareMenuKind::Visual) {
                        self.share_menu = None;
                        self.visual_picker_target = None;
                    } else {
                        self.share_menu = Some(ShareMenuKind::Visual);
                        self.visual_picker_target = self.effective_visual_picker_target();
                    }
                    self.state.error = None;
                }
            }
            ThreadAction::SelectVisualTarget(target) => match self.check_visual_target_capturable(&target) {
                Ok(()) => {
                    self.visual_picker_target = Some(target);
                    self.state.error = None;
                }
                Err(msg) => {
                    self.state.error = Some(msg);
                }
            },
            ThreadAction::PickVisualShare { target, scope } => {
                self.share_menu = None;
                self.visual_picker_target = None;
                self.state.error = None;
                if let Err(msg) = self.check_visual_target_capturable(&target) {
                    self.state.error = Some(msg);
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                } else {
                    match (self.state.thread.clone(), scope) {
                        (None, ShareScope::Once) => {
                            self.new_thread_visual = VisualShareMode::Once(target);
                        }
                        (None, ShareScope::Allowance) => {
                            self.new_thread_visual = VisualShareMode::Allowance(target);
                        }
                        (Some(tid), ShareScope::Once) => {
                            self.revoke_visual_allowance_for_thread(&tid, None, effects);
                            self.pending_once_visual.insert(tid, target);
                        }
                        (Some(tid), ShareScope::Allowance) => {
                            self.pending_once_visual.remove(&tid);
                            // Revoke any previous visual Allowance on a different target before pinning the new one.
                            self.revoke_visual_allowance_for_thread(&tid, Some(&target), effects);
                            let key = AllowanceKey::visual(tid.clone(), &target);
                            self.add_allowance_holder(key, AllowanceHolder::Composer);
                            if !self.state.has_allowance(&tid, target.kind(), Some(target.target())) {
                                self.pending_visual_allowance.insert(tid.clone(), target.clone());
                            }
                            self.visual_attach_on_next_send.insert(tid.clone(), target.clone());
                            effects.push(AgentEffect::GrantShare(ShareGrant {
                                thread: tid,
                                kind: target.kind().to_string(),
                                target: Some(target.target().to_string()),
                                scope: "allowance".to_string(),
                                token: None,
                            }));
                        }
                    }
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            ThreadAction::ClearVisualShare => {
                self.share_menu = None;
                self.visual_picker_target = None;
                self.state.error = None;
                match self.state.thread.clone() {
                    None => {
                        self.new_thread_visual = VisualShareMode::Off;
                    }
                    Some(tid) => {
                        self.pending_once_visual.remove(&tid);
                        self.revoke_visual_allowance_for_thread(&tid, None, effects);
                    }
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::RevokeVisualAllowance(target) => {
                self.state.error = None;
                match self.state.thread.clone() {
                    None => {
                        if self.new_thread_visual.target() == Some(&target) {
                            self.new_thread_visual = VisualShareMode::Off;
                        }
                    }
                    Some(tid) => {
                        let key = AllowanceKey::visual(tid.clone(), &target);
                        self.allowance_holders.remove(&key);
                        self.orphaned_allowances.remove(&key);
                        if self.pending_visual_allowance.get(&tid) == Some(&target) {
                            self.pending_visual_allowance.remove(&tid);
                        }
                        if self.visual_attach_on_next_send.get(&tid) == Some(&target) {
                            self.visual_attach_on_next_send.remove(&tid);
                        }
                        effects.push(AgentEffect::RevokeShare {
                            thread: tid,
                            kind: Some(target.kind().to_string()),
                            target: Some(target.target().to_string()),
                            token: None,
                        });
                    }
                }
            }
            ThreadAction::ToggleUseShareMenu => {
                if self.state.connected && !self.state.no_harness && !self.state.needs_model_choice() {
                    if self.share_menu == Some(ShareMenuKind::Use) {
                        self.share_menu = None;
                        self.visual_picker_target = None;
                    } else {
                        self.share_menu = Some(ShareMenuKind::Use);
                        self.visual_picker_target = self.effective_visual_picker_target();
                    }
                    self.state.error = None;
                }
            }
            ThreadAction::PickUseShare { target, scope } => {
                self.share_menu = None;
                self.visual_picker_target = None;
                self.state.error = None;
                if let Err(msg) = self.check_visual_target_capturable_for(&target, true) {
                    self.state.error = Some(msg);
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                } else {
                    match (self.state.thread.clone(), scope) {
                        (None, ShareScope::Once) => {
                            self.new_thread_use = VisualShareMode::Once(target);
                        }
                        (None, ShareScope::Allowance) => {
                            self.new_thread_use = VisualShareMode::Allowance(target);
                        }
                        (Some(tid), ShareScope::Once) => {
                            self.pending_once_use.insert(tid, target);
                        }
                        (Some(tid), ShareScope::Allowance) => {
                            if self.pending_once_use.get(&tid) == Some(&target) {
                                self.pending_once_use.remove(&tid);
                            }
                            let key = AllowanceKey::use_target(tid.clone(), &target);
                            self.add_allowance_holder(key, AllowanceHolder::Composer);
                            if !self.state.has_allowance(&tid, target.use_kind(), Some(target.target())) {
                                self.pending_use_allowance.insert(tid.clone(), target.clone());
                            }
                            self.use_attach_on_next_send.insert(tid.clone(), target.clone());
                            effects.push(AgentEffect::GrantShare(ShareGrant {
                                thread: tid,
                                kind: target.use_kind().to_string(),
                                target: Some(target.target().to_string()),
                                scope: "allowance".to_string(),
                                token: None,
                            }));
                        }
                    }
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            ThreadAction::ClearUseShare => {
                self.share_menu = None;
                self.visual_picker_target = None;
                self.state.error = None;
                match self.state.thread.clone() {
                    None => {
                        self.new_thread_use = VisualShareMode::Off;
                    }
                    Some(tid) => {
                        self.pending_once_use.remove(&tid);
                        self.revoke_use_shares_for_thread(&tid, effects);
                    }
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::RevokeUseShare(target) => {
                self.state.error = None;
                match self.state.thread.clone() {
                    None => {
                        if self.new_thread_use.target() == Some(&target) {
                            self.new_thread_use = VisualShareMode::Off;
                        }
                    }
                    Some(tid) => {
                        let was_staged = if self.pending_once_use.get(&tid) == Some(&target) {
                            self.pending_once_use.remove(&tid);
                            true
                        } else {
                            false
                        };
                        let key = AllowanceKey::use_target(tid.clone(), &target);
                        let had_holder = self.allowance_holders.remove(&key).is_some();
                        self.orphaned_allowances.remove(&key);
                        let was_pending_allow = if self.pending_use_allowance.get(&tid) == Some(&target) {
                            self.pending_use_allowance.remove(&tid);
                            true
                        } else {
                            false
                        };
                        if self.use_attach_on_next_send.get(&tid) == Some(&target) {
                            self.use_attach_on_next_send.remove(&tid);
                        }
                        let is_live_in_fulcrum =
                            self.state.has_allowance(&tid, target.use_kind(), Some(target.target()))
                                || self
                                    .state
                                    .turn_uses(&tid)
                                    .iter()
                                    .any(|(k, t)| k == target.use_kind() && t == target.target());
                        if !was_staged || had_holder || was_pending_allow || is_live_in_fulcrum {
                            effects.push(AgentEffect::RevokeShare {
                                thread: tid,
                                kind: Some(target.use_kind().to_string()),
                                target: Some(target.target().to_string()),
                                token: None,
                            });
                        }
                    }
                }
            }
        }
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
        true
    }

    fn clear_clipboard_share_for_thread(&mut self, tid: String, effects: &mut Vec<AgentEffect>) {
        let key = AllowanceKey::clipboard(tid.clone());
        self.pending_once_clipboard.remove(&tid);
        self.clipboard_attach_on_next_send.remove(&tid);
        self.allowance_holders.remove(&key);
        self.orphaned_allowances.remove(&key);
        let was_pending = self.pending_clipboard_allowance.remove(&tid);
        if was_pending || self.state.has_clipboard_allowance(&tid) {
            effects.push(AgentEffect::RevokeShare {
                thread: tid,
                kind: Some("clipboard".to_string()),
                target: None,
                token: None,
            });
        }
    }

    /// Revokes any pending or active visual (`window` / `display`) Allowance on
    /// `tid`, optionally keeping `keep_target` intact when re-pinning.
    fn revoke_visual_allowance_for_thread(
        &mut self,
        tid: &str,
        keep_target: Option<&VisualShareTarget>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let mut to_revoke: Vec<VisualShareTarget> = Vec::new();
        if let Some(pending) = self.pending_visual_allowance.get(tid)
            && keep_target != Some(pending)
            && let Some(removed) = self.pending_visual_allowance.remove(tid)
        {
            to_revoke.push(removed);
        }
        for a in &self.state.active_allowances {
            if a.thread == tid
                && let Some(target_str) = a.target.as_ref()
                && let Some(parsed) = VisualShareTarget::from_kind_target(&a.kind, target_str.clone())
                && keep_target != Some(&parsed)
                && !to_revoke.contains(&parsed)
            {
                to_revoke.push(parsed);
            }
        }
        if let Some(attach) = self.visual_attach_on_next_send.get(tid)
            && keep_target != Some(attach)
        {
            self.visual_attach_on_next_send.remove(tid);
        }
        for target in to_revoke {
            let key = AllowanceKey::visual(tid.to_string(), &target);
            self.allowance_holders.remove(&key);
            self.orphaned_allowances.remove(&key);
            effects.push(AgentEffect::RevokeShare {
                thread: tid.to_string(),
                kind: Some(target.kind().to_string()),
                target: Some(target.target().to_string()),
                token: None,
            });
        }
    }

    /// Revokes all pending or active use (`use_window` / `use_display`) shares
    /// (both Allowances and live turn-scoped `once` uses) on `tid`.
    fn revoke_use_shares_for_thread(&mut self, tid: &str, effects: &mut Vec<AgentEffect>) {
        let mut to_revoke: Vec<VisualShareTarget> = Vec::new();
        if let Some(removed) = self.pending_use_allowance.remove(tid) {
            to_revoke.push(removed);
        }
        for a in &self.state.active_allowances {
            if a.thread == tid
                && let Some(target_str) = a.target.as_ref()
                && let Some(parsed) = VisualShareTarget::from_use_kind_target(&a.kind, target_str.clone())
                && !to_revoke.contains(&parsed)
            {
                to_revoke.push(parsed);
            }
        }
        self.use_attach_on_next_send.remove(tid);
        for target in to_revoke {
            let key = AllowanceKey::use_target(tid.to_string(), &target);
            self.allowance_holders.remove(&key);
            self.orphaned_allowances.remove(&key);
            effects.push(AgentEffect::RevokeShare {
                thread: tid.to_string(),
                kind: Some(target.use_kind().to_string()),
                target: Some(target.target().to_string()),
                token: None,
            });
        }
    }

    fn refuse(&mut self, why: String, effects: &mut Vec<AgentEffect>) {
        self.said_of = Some(self.current_draft.clone());
        self.state.error = Some(why);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn take(&mut self, menu: &Menu, effects: &mut Vec<AgentEffect>) {
        let Some(item) = menu.items.get(self.highlight.min(menu.items.len().saturating_sub(1))) else {
            return;
        };
        match item.take.clone() {
            Take::Fill(text) => {
                self.state.error = None;
                self.set_composer_text(text, effects);
                self.reconcile_ui(effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            Take::Run(run) => self.run(run, effects),
            Take::Refuse(why) => self.refuse(why, effects),
        }
    }

    fn run(&mut self, run: Run, effects: &mut Vec<AgentEffect>) {
        self.run_with(run, true, effects);
    }

    /// Carries out a pick or a command. From the message box (`typed`) it
    /// takes what was typed out of the box, and offers a picked Model's
    /// effort levels next; from the picker it leaves the box as it is.
    fn run_with(&mut self, run: Run, typed: bool, effects: &mut Vec<AgentEffect>) {
        match run {
            Run::PickInstanceModel { instance, model } => {
                let pick = self.state.pick_instance_model(&instance, &model);
                if pick == SettingPick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                let known = self.state.efforts.contains_key(&model);
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                self.provider = None;
                if self.state.configured {
                    if let SettingPick::SetThread { thread, value } = pick {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetModel {
                            thread,
                            model: value,
                        }));
                    } else {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetLastPick {
                            instance: Some(instance.clone()),
                            model: self.state.last_model.clone(),
                            effort: self.state.last_effort.clone(),
                        }));
                    }
                    if !known && self.asked_efforts.insert(model.clone()) {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                            instance: Some(instance),
                            model: model.clone(),
                        }));
                    }
                }
                if typed {
                    self.effort_after = Some(model);
                }
            }
            Run::PickModel(model) => {
                let pick = self.state.pick_model(&model);
                if pick == SettingPick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                let known = self.state.efforts.contains_key(&model);
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                self.provider = None;
                if self.state.configured {
                    if let SettingPick::SetThread { thread, value } = pick {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetModel {
                            thread,
                            model: value,
                        }));
                    } else {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetLastPick {
                            instance: self
                                .state
                                .active_instance()
                                .map(str::to_string)
                                .or_else(|| self.state.offer_instance.clone()),
                            model: self.state.last_model.clone(),
                            effort: self.state.last_effort.clone(),
                        }));
                    }
                    if !known && self.asked_efforts.insert(model.clone()) {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                            instance: self.state.active_instance().map(str::to_string),
                            model: model.clone(),
                        }));
                    }
                }
                if typed {
                    self.effort_after = Some(model);
                }
            }
            Run::PickEffort(effort) => {
                let pick = self.state.pick_effort(&effort);
                if pick == SettingPick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.state.configured {
                    if let SettingPick::SetThread { thread, value } = pick {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetEffort {
                            thread,
                            effort: Some(value),
                        }));
                    } else {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetLastPick {
                            instance: self
                                .state
                                .active_instance()
                                .map(str::to_string)
                                .or_else(|| self.state.offer_instance.clone()),
                            model: self.state.last_model.clone(),
                            effort: self.state.last_effort.clone(),
                        }));
                    }
                }
            }
            Run::PickMode(mode) => {
                let pick = self.state.pick_mode(&mode);
                if pick == ModePick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.state.configured
                    && let ModePick::SetThread { thread, mode } = pick
                {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetMode { thread, mode }));
                }
            }
            Run::PickDefaultMode(mode) => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.state.configured {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetDefaultMode { mode }));
                }
            }
            Run::SetFreeModels(enabled) => {
                if typed {
                    self.set_composer_text("", effects);
                }
                if self.apply_action(ThreadAction::ChooseFreeModels(enabled), effects) {
                    return;
                }
            }
            Run::SignIn => {
                if typed {
                    self.set_composer_text("", effects);
                }
                if self.apply_action(ThreadAction::SignIn, effects) {
                    return;
                }
            }
            Run::Settings => {
                self.picker_open = false;
                if typed || self.current_draft.starts_with('/') {
                    self.set_composer_text("", effects);
                }
                if self.apply_action(ThreadAction::OpenSettings { page: None }, effects) {
                    return;
                }
            }
            Run::New => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.apply_action(ThreadAction::New, effects) {
                    return;
                }
            }
            Run::Threads => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.apply_action(ThreadAction::List, effects) {
                    return;
                }
            }
            Run::MakeProject => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.apply_action(ThreadAction::AskMakeProject, effects) {
                    return;
                }
            }
            Run::Stop => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                self.stop_turn(effects);
            }
            Run::Archive => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.apply_action(ThreadAction::Archive, effects) {
                    return;
                }
            }
            Run::Delete => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.apply_action(ThreadAction::AskDelete, effects) {
                    return;
                }
            }
        }
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn enter(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.state.needs_first_run_card() || self.state.list_view || self.confirm_delete || self.project_form_open()
        {
            return;
        }
        if let Some(pq) = &self.pending_question {
            let req_id = pq.request_id.clone();
            self.question_advance(req_id, effects);
            return;
        }
        if let Some(menu) = self.menu()
            && !menu.items.is_empty()
        {
            return self.take(&menu, effects);
        }
        let resolved = slash::resolve(self.current_draft.trim_end(), &self.state);
        match resolved {
            Resolve::Send => self.send(effects),
            Resolve::Run(run) => self.run(run, effects),
            Resolve::Fill(text) => {
                self.set_composer_text(text, effects);
                self.reconcile_ui(effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            Resolve::Refuse(why) => self.refuse(why, effects),
        }
    }

    fn send(&mut self, effects: &mut Vec<AgentEffect>) {
        let query = self.current_draft.clone();
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.state.needs_first_run_card() {
            return;
        }
        if self.state.no_models_available() {
            let harness = self.state.active_harness_name();
            self.state.missing_model = Some(format!(
                "No Model is available. Turn on {harness}'s free hosted Models or sign in to a provider."
            ));
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        if !self.state.can_send() || !self.state.configured {
            return;
        }
        let thread = self.state.thread.clone();
        // Validate any staged visual attachment before consuming it or starting
        // a send so switching workspaces keeps the attachment intact to retry.
        let staged_visual_to_attach: Option<VisualShareTarget> = match thread.as_deref() {
            None => self
                .new_thread_visual
                .target()
                .filter(|t| self.is_visual_target_live(t))
                .cloned(),
            Some(tid) => self
                .pending_once_visual
                .get(tid)
                .filter(|t| self.is_visual_target_live(t))
                .cloned()
                .or_else(|| {
                    self.visual_attach_on_next_send
                        .get(tid)
                        .filter(|t| {
                            let pending_allow = self.pending_visual_allowance.get(tid) == Some(*t);
                            let confirmed_allow = self.state.has_allowance(tid, t.kind(), Some(t.target()));
                            (confirmed_allow || pending_allow) && self.is_visual_target_live(t)
                        })
                        .cloned()
                }),
        };
        if let Some(target) = staged_visual_to_attach.as_ref()
            && let Err(msg) = self.check_visual_target_capturable(target)
        {
            self.refuse(msg, effects);
            return;
        }
        let staged_use_to_attach: Option<VisualShareTarget> = match thread.as_deref() {
            None => self
                .new_thread_use
                .target()
                .filter(|t| self.is_visual_target_live(t))
                .cloned(),
            Some(tid) => self
                .pending_once_use
                .get(tid)
                .filter(|t| self.is_visual_target_live(t))
                .cloned()
                .or_else(|| {
                    self.use_attach_on_next_send
                        .get(tid)
                        .filter(|t| {
                            let pending_allow = self.pending_use_allowance.get(tid) == Some(*t);
                            let confirmed_allow = self.state.has_allowance(tid, t.use_kind(), Some(t.target()));
                            (confirmed_allow || pending_allow) && self.is_visual_target_live(t)
                        })
                        .cloned()
                }),
        };
        if let Some(target) = staged_use_to_attach.as_ref()
            && let Err(msg) = self.check_visual_target_capturable_for(target, true)
        {
            self.refuse(msg, effects);
            return;
        }
        let has_queued_or_steering = self.state.turns.iter().any(|t| {
            t.queued
                .iter()
                .any(|q| matches!(q.state.as_str(), "queued" | "steering"))
        });
        if let Some(tid) = thread.as_deref()
            && self.state.working()
            && (!self.state.steering || has_queued_or_steering)
            && self.pending_once_use.contains_key(tid)
        {
            self.refuse(
                "Wait for the current turn to finish before sharing use for the next turn, or allow use for this thread."
                    .into(),
                effects,
            );
            return;
        }
        self.state.sending = true;
        self.state.error = None;
        let (mode, model, effort) = if thread.is_none() {
            (
                self.state.pending_mode.clone(),
                self.state.new_thread_model(),
                self.state.new_thread_effort(),
            )
        } else {
            (None, None, None)
        };
        let text = trimmed.to_string();
        let key = thread.clone().unwrap_or_default();
        self.share_menu = None;
        self.visual_picker_target = None;

        // Determine whether this send carries explicit Clipboard and/or Visual
        // shares and whether Fulcrum must receive human-verified grant(s) first.
        let mut shares = Vec::new();
        let mut grants_before_send: Vec<ShareGrant> = Vec::new();
        let mut route_via_share_worker = false;
        self.unsent_attach = None;
        match thread.as_deref() {
            None => {
                let clip_mode = self.new_thread_clipboard;
                let vis_mode = self.new_thread_visual.clone();
                let use_mode = self.new_thread_use.clone();
                let vis_active = match &vis_mode {
                    VisualShareMode::Off => None,
                    VisualShareMode::Once(t) if self.is_visual_target_live(t) => Some((t.clone(), false)),
                    VisualShareMode::Allowance(t) if self.is_visual_target_live(t) => Some((t.clone(), true)),
                    _ => None,
                };
                let use_active = match &use_mode {
                    VisualShareMode::Off => None,
                    VisualShareMode::Once(t) if self.is_visual_target_live(t) => Some((t.clone(), false)),
                    VisualShareMode::Allowance(t) if self.is_visual_target_live(t) => Some((t.clone(), true)),
                    _ => None,
                };
                self.new_thread_clipboard = ClipboardShareMode::Off;
                self.new_thread_visual = VisualShareMode::Off;
                self.new_thread_use = VisualShareMode::Off;

                if clip_mode != ClipboardShareMode::Off || vis_active.is_some() || use_active.is_some() {
                    self.pending_share_seq = self.pending_share_seq.wrapping_add(1);
                    let pending_key = format!("pending:{:x}-{:x}", std::process::id(), self.pending_share_seq);
                    let mut pending_grants = Vec::new();

                    if clip_mode != ClipboardShareMode::Off {
                        let is_allowance = clip_mode == ClipboardShareMode::Allowance;
                        let scope = if is_allowance { "allowance" } else { "once" };
                        let token = (!is_allowance).then(|| format!("tok:{pending_key}:clip"));
                        pending_grants.push(("clipboard".to_string(), None, is_allowance));
                        shares.push(SendShare {
                            kind: "clipboard".to_string(),
                            scope: scope.to_string(),
                            target: None,
                            share_thread: Some(pending_key.clone()),
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: pending_key.clone(),
                            kind: "clipboard".to_string(),
                            target: None,
                            scope: scope.to_string(),
                            token,
                        });
                    }
                    if let Some((target, is_allowance)) = vis_active {
                        let scope = if is_allowance { "allowance" } else { "once" };
                        let token = (!is_allowance).then(|| format!("tok:{pending_key}:vis"));
                        pending_grants.push((
                            target.kind().to_string(),
                            Some(target.target().to_string()),
                            is_allowance,
                        ));
                        shares.push(SendShare {
                            kind: target.kind().to_string(),
                            scope: scope.to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: Some(pending_key.clone()),
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: pending_key.clone(),
                            kind: target.kind().to_string(),
                            target: Some(target.target().to_string()),
                            scope: scope.to_string(),
                            token,
                        });
                    }
                    if let Some((target, is_allowance)) = use_active {
                        let scope = if is_allowance { "allowance" } else { "once" };
                        let token = (!is_allowance).then(|| format!("tok:{pending_key}:use"));
                        pending_grants.push((
                            target.use_kind().to_string(),
                            Some(target.target().to_string()),
                            is_allowance,
                        ));
                        shares.push(SendShare {
                            kind: target.use_kind().to_string(),
                            scope: scope.to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: Some(pending_key.clone()),
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: pending_key.clone(),
                            kind: target.use_kind().to_string(),
                            target: Some(target.target().to_string()),
                            scope: scope.to_string(),
                            token,
                        });
                    }
                    self.pending_new_thread_shares = Some(PendingNewThreadShares {
                        pending_key,
                        grants: pending_grants,
                    });
                    route_via_share_worker = true;
                }
            }
            Some(tid) => {
                self.unsent_attach = Some(UnsentAttach {
                    thread: tid.to_string(),
                    clipboard: self.clipboard_attach_on_next_send.contains(tid),
                    visual: self.visual_attach_on_next_send.get(tid).cloned(),
                    use_target: self.use_attach_on_next_send.get(tid).cloned(),
                });
                if self.pending_once_clipboard.remove(tid) {
                    self.pending_share_seq = self.pending_share_seq.wrapping_add(1);
                    let token = Some(format!(
                        "tok:{:x}-{:x}:clip",
                        std::process::id(),
                        self.pending_share_seq
                    ));
                    self.pending_once_sends
                        .push((AllowanceKey::clipboard(tid), token.clone()));
                    shares.push(SendShare {
                        kind: "clipboard".to_string(),
                        scope: "once".to_string(),
                        target: None,
                        share_thread: None,
                        token: token.clone(),
                    });
                    grants_before_send.push(ShareGrant {
                        thread: tid.to_string(),
                        kind: "clipboard".to_string(),
                        target: None,
                        scope: "once".to_string(),
                        token,
                    });
                    route_via_share_worker = true;
                } else {
                    let pending_allow = self.pending_clipboard_allowance.contains(tid);
                    if (self.state.has_clipboard_allowance(tid) || pending_allow)
                        && self.clipboard_attach_on_next_send.remove(tid)
                    {
                        shares.push(SendShare {
                            kind: "clipboard".to_string(),
                            scope: "allowance".to_string(),
                            target: None,
                            share_thread: None,
                            token: None,
                        });
                        // Ensure the queued `GrantShare(allowance)` finishes in
                        // Fulcrum before Lever receives this `Send`.
                        route_via_share_worker |= pending_allow;
                    }
                }

                if let Some(target) = self.pending_once_visual.remove(tid) {
                    if self.is_visual_target_live(&target) {
                        self.pending_share_seq = self.pending_share_seq.wrapping_add(1);
                        let token = Some(format!("tok:{:x}-{:x}:vis", std::process::id(), self.pending_share_seq));
                        self.pending_once_sends
                            .push((AllowanceKey::visual(tid, &target), token.clone()));
                        shares.push(SendShare {
                            kind: target.kind().to_string(),
                            scope: "once".to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: None,
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: tid.to_string(),
                            kind: target.kind().to_string(),
                            target: Some(target.target().to_string()),
                            scope: "once".to_string(),
                            token,
                        });
                        route_via_share_worker = true;
                    }
                } else if let Some(attach_target) = self.visual_attach_on_next_send.remove(tid) {
                    let pending_allow = self.pending_visual_allowance.get(tid) == Some(&attach_target);
                    let confirmed_allow =
                        self.state
                            .has_allowance(tid, attach_target.kind(), Some(attach_target.target()));
                    if (confirmed_allow || pending_allow) && self.is_visual_target_live(&attach_target) {
                        shares.push(SendShare {
                            kind: attach_target.kind().to_string(),
                            scope: "allowance".to_string(),
                            target: Some(attach_target.target().to_string()),
                            share_thread: None,
                            token: None,
                        });
                        route_via_share_worker |= pending_allow;
                    }
                }

                if let Some(target) = self.pending_once_use.remove(tid) {
                    if self.is_visual_target_live(&target) {
                        self.pending_share_seq = self.pending_share_seq.wrapping_add(1);
                        let token = Some(format!("tok:{:x}-{:x}:use", std::process::id(), self.pending_share_seq));
                        self.pending_once_sends
                            .push((AllowanceKey::use_target(tid, &target), token.clone()));
                        shares.push(SendShare {
                            kind: target.use_kind().to_string(),
                            scope: "once".to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: None,
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: tid.to_string(),
                            kind: target.use_kind().to_string(),
                            target: Some(target.target().to_string()),
                            scope: "once".to_string(),
                            token,
                        });
                        route_via_share_worker = true;
                    }
                } else if let Some(attach_target) = self.use_attach_on_next_send.remove(tid) {
                    let pending_allow = self.pending_use_allowance.get(tid) == Some(&attach_target);
                    let confirmed_allow =
                        self.state
                            .has_allowance(tid, attach_target.use_kind(), Some(attach_target.target()));
                    if (confirmed_allow || pending_allow) && self.is_visual_target_live(&attach_target) {
                        shares.push(SendShare {
                            kind: attach_target.use_kind().to_string(),
                            scope: "allowance".to_string(),
                            target: Some(attach_target.target().to_string()),
                            share_thread: None,
                            token: None,
                        });
                        route_via_share_worker |= pending_allow;
                    }
                }
            }
        }

        self.submitted = Some((key, query));
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        let instance = if thread.is_none() {
            self.state.active_instance().map(str::to_string)
        } else {
            None
        };
        let cmd = AgentCommand::Send {
            thread,
            instance,
            text,
            mode,
            model,
            effort,
            shares,
        };
        if self.state.hands_stopped {
            // Leave `hands_stopped` set until Fulcrum confirms `stopped: false`
            // via `shares_changed`, so a transient `resume_agent` failure is
            // retried automatically on the next message. The resume is queued
            // behind the stop, so Fulcrum's next `stopped: false` is its answer.
            self.stop_unconfirmed = false;
            effects.push(AgentEffect::ResumeAndSend {
                grants: grants_before_send,
                command: cmd,
            });
        } else if route_via_share_worker {
            effects.push(AgentEffect::SendWithShare {
                grants: grants_before_send,
                command: cmd,
            });
        } else {
            effects.push(AgentEffect::SendLeverCommand(cmd));
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn answer_request(&mut self, request: String, answer: String, effects: &mut Vec<AgentEffect>) {
        if let Some(thread) = self.state.begin_answer(&request, &answer)
            && self.state.configured
        {
            effects.push(AgentEffect::LogRequestAnswer(answer.clone()));
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Answer {
                thread,
                request,
                answer,
            }));
        }
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn answer_question(
        &mut self,
        request: String,
        responses: BTreeMap<String, String>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if let Some(thread) = self.state.begin_answer_question(&request, &responses)
            && self.state.configured
        {
            effects.push(AgentEffect::LogRequestAnswer("reply".into()));
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::AnswerQuestion {
                thread,
                request,
                responses,
            }));
        }
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn set_composer_text_only(&mut self, text: impl Into<String>, effects: &mut Vec<AgentEffect>) {
        let text = text.into();
        self.current_draft = text.clone();
        if let Some(prev) = effects
            .iter_mut()
            .rev()
            .find(|e| matches!(e, AgentEffect::SetComposerText(_)))
        {
            *prev = AgentEffect::SetComposerText(text);
        } else {
            effects.push(AgentEffect::SetComposerText(text));
        }
    }

    fn sync_composer_placeholder(&mut self, effects: &mut Vec<AgentEffect>) {
        let desired = self.composer_placeholder();
        if desired != self.last_composer_placeholder {
            self.last_composer_placeholder = desired.clone();
            if let Some(prev) = effects
                .iter_mut()
                .rev()
                .find(|e| matches!(e, AgentEffect::SetComposerPlaceholder(_)))
            {
                *prev = AgentEffect::SetComposerPlaceholder(desired);
            } else {
                effects.push(AgentEffect::SetComposerPlaceholder(desired));
            }
        }
    }

    fn active_ask_queue(&self) -> Vec<QueuedAsk<'_>> {
        if self.state.list_view {
            return Vec::new();
        }
        let mut queue = Vec::new();
        for turn in &self.state.turns {
            for req in &turn.requests {
                let sending = match request_view(&turn.state, req) {
                    RequestView::Waiting => None,
                    RequestView::Sending(name) => Some(name),
                    _ => continue,
                };
                let subagent_title = req
                    .subagent
                    .as_deref()
                    .and_then(|sid| turn.subagents.iter().find(|s| s.id == sid).map(|s| s.title.as_str()));
                queue.push(QueuedAsk::Request {
                    request: req,
                    subagent_title,
                    sending,
                });
            }
        }
        for turn in &self.state.turns {
            for req in &turn.share_requests {
                let sending = match share_request_view(&turn.state, req) {
                    RequestView::Waiting => None,
                    RequestView::Sending(name) => Some(name),
                    _ => continue,
                };
                queue.push(QueuedAsk::Share { request: req, sending });
            }
        }
        queue
    }

    fn active_structured_question(&self) -> Option<(&Request, bool)> {
        match self.active_ask_queue().into_iter().next()? {
            QueuedAsk::Request { request, sending, .. }
                if request.kind == "question" && !request.questions.is_empty() =>
            {
                Some((request, sending.is_some()))
            }
            _ => None,
        }
    }

    fn pending_ask_snapshot(&self, pq: Option<&PendingQuestionSnapshot>) -> Option<PendingAskSnapshot> {
        let queue = self.active_ask_queue();
        let pending_count = queue.len();
        let head = queue.into_iter().next()?;
        match head {
            QueuedAsk::Request {
                request,
                subagent_title,
                sending,
            } => {
                if request.kind == "question" && !request.questions.is_empty() {
                    let q = pq?.clone();
                    return Some(PendingAskSnapshot {
                        id: q.request_id.clone(),
                        collapsed: q.collapsed,
                        kind: PendingAskKind::Question(q),
                        pending_count,
                    });
                }
                let id = request.id.clone();
                let collapsed = self.collapsed_ask_id.as_deref() == Some(id.as_str());
                Some(PendingAskSnapshot {
                    id,
                    kind: PendingAskKind::Request {
                        request: request.clone(),
                        subagent_title: subagent_title.map(str::to_string),
                        sending,
                    },
                    collapsed,
                    pending_count,
                })
            }
            QueuedAsk::Share { request, sending } => {
                let id = request.id.clone();
                let collapsed = self.collapsed_ask_id.as_deref() == Some(id.as_str());
                Some(PendingAskSnapshot {
                    id,
                    kind: PendingAskKind::Share {
                        request: request.clone(),
                        sending,
                    },
                    collapsed,
                    pending_count,
                })
            }
        }
    }

    fn resolved_question_answer(q: &RequestQuestion, draft: Option<&PendingQuestionDraft>) -> Option<String> {
        let draft = draft?;
        let custom = draft.custom.trim();
        if !custom.is_empty() {
            return Some(custom.to_string());
        }
        if draft.selected.is_empty() {
            return None;
        }
        if q.multi_select {
            Some(draft.selected.join(", "))
        } else {
            draft.selected.first().cloned()
        }
    }

    fn pending_question_snapshot(&self) -> Option<PendingQuestionSnapshot> {
        let pq = self.pending_question.as_ref()?;
        let (req, sending) = self.active_structured_question()?;
        if req.id != pq.request_id {
            return None;
        }
        let idx = pq.question_index.min(req.questions.len().saturating_sub(1));
        let active_q = req.questions.get(idx)?.clone();
        let active_draft = pq.drafts.get(&active_q.id);
        let custom_answer = active_draft.map(|d| d.custom.clone()).unwrap_or_default();
        let selected_options = if !custom_answer.trim().is_empty() {
            Vec::new()
        } else {
            active_draft.map(|d| d.selected.clone()).unwrap_or_default()
        };
        let can_advance = Self::resolved_question_answer(&active_q, active_draft).is_some();
        let is_complete = req
            .questions
            .iter()
            .all(|q| Self::resolved_question_answer(q, pq.drafts.get(&q.id)).is_some());
        let dismissible = req.answers.iter().any(|a| a.answer == "no");
        Some(PendingQuestionSnapshot {
            request_id: req.id.clone(),
            question_index: idx,
            question_count: req.questions.len(),
            active_question: active_q,
            selected_options,
            custom_answer,
            collapsed: pq.collapsed,
            can_advance,
            is_last_question: idx + 1 >= req.questions.len(),
            is_complete,
            sending,
            dismissible,
        })
    }

    /// Takes active `pending_question`, optionally saving its multi-question
    /// progress for later drawer/thread re-entry, and restores any stashed
    /// thread draft back into `self.drafts`.
    ///
    /// Returns `None` if no question was active, `Some(None)` if a question
    /// was active with no prior composer draft, or `Some(Some((key, draft)))`
    /// if a prior draft was stashed.
    fn take_pending_question(&mut self, preserve_progress: bool) -> Option<Option<(String, String)>> {
        let prev = self.pending_question.take()?;
        if preserve_progress {
            if self.saved_question_progress.len() >= 16
                && let Some(evict_key) = self.saved_question_progress.keys().next().cloned()
            {
                self.saved_question_progress.remove(&evict_key);
            }
            self.saved_question_progress.insert(
                prev.request_id,
                SavedQuestionProgress {
                    question_index: prev.question_index,
                    drafts: prev.drafts,
                },
            );
        }
        let restored = if let Some((stash_key, stashed)) = prev.stashed_composer_draft {
            if stashed.trim().is_empty() || slash::is_drawer_command(&stashed) {
                self.drafts.remove(&stash_key);
            } else {
                self.drafts.insert(stash_key.clone(), stashed.clone());
            }
            Some((stash_key, stashed))
        } else {
            None
        };
        Some(restored)
    }

    fn sync_pending_question(&mut self, effects: &mut Vec<AgentEffect>) {
        // Drop saved progress for any request known in the current thread that is
        // no longer waiting or sending.
        self.saved_question_progress.retain(|req_id, _| {
            !self.state.turns.iter().any(|turn| {
                turn.requests.iter().any(|r| {
                    &r.id == req_id
                        && !matches!(
                            request_view(&turn.state, r),
                            RequestView::Waiting | RequestView::Sending(_)
                        )
                })
            })
        });

        let head_matches_collapsed = self
            .active_ask_queue()
            .into_iter()
            .next()
            .is_some_and(|head| self.collapsed_ask_id.as_deref() == Some(head.id()));
        if !head_matches_collapsed {
            self.collapsed_ask_id = None;
        }
        if let Some((req_id, q_count, q_ids)) = self.active_structured_question().map(|(req, _)| {
            let ids: Vec<String> = req.questions.iter().map(|q| q.id.clone()).collect();
            (req.id.clone(), req.questions.len(), ids)
        }) {
            if self.pending_question.as_ref().is_some_and(|p| p.request_id == req_id) {
                if let Some(pq) = &mut self.pending_question {
                    pq.question_index = pq.question_index.min(q_count.saturating_sub(1));
                }
                self.sync_composer_placeholder(effects);
                return;
            }
            let prev = self.take_pending_question(false);
            let had_pending = prev.is_some();
            let restored = prev.flatten();
            let key = draft_key(&self.state);
            let to_stash = restored
                .filter(|(k, _)| k == &key)
                .map(|(_, s)| s)
                .or_else(|| {
                    (!had_pending && !self.current_draft.is_empty() && !slash::is_drawer_command(&self.current_draft))
                        .then(|| self.current_draft.clone())
                })
                .or_else(|| self.drafts.get(&key).cloned());
            let saved = self.saved_question_progress.remove(&req_id);
            let question_index = saved
                .as_ref()
                .map(|s| s.question_index.min(q_count.saturating_sub(1)))
                .unwrap_or(0);
            let drafts = saved.map(|s| s.drafts).unwrap_or_default();
            let initial_custom = q_ids
                .get(question_index)
                .and_then(|qid| drafts.get(qid))
                .map(|d| d.custom.clone())
                .unwrap_or_default();
            self.pending_question = Some(PendingQuestionState {
                request_id: req_id,
                question_index,
                collapsed: false,
                drafts,
                stashed_composer_draft: to_stash.map(|s| (key, s)),
            });
            self.dismissed = None;
            self.set_composer_text_only(initial_custom, effects);
            self.sync_composer_placeholder(effects);
            return;
        }

        if let Some(stashed_opt) = self.take_pending_question(false) {
            if !self.state.list_view {
                let key = draft_key(&self.state);
                let restored = match stashed_opt {
                    Some((stash_key, stashed)) if stash_key == key => stashed,
                    _ => self.drafts.get(&key).cloned().unwrap_or_default(),
                };
                self.set_composer_text_only(restored, effects);
            }
            self.sync_composer_placeholder(effects);
        } else {
            self.sync_composer_placeholder(effects);
        }
    }

    fn question_toggle_option(
        &mut self,
        request: String,
        question_id: String,
        option_label: String,
        effects: &mut Vec<AgentEffect>,
    ) {
        let Some((req, sending)) = self.active_structured_question() else {
            return;
        };
        if sending || req.id != request {
            return;
        }
        let Some(q) = req.questions.iter().find(|q| q.id == question_id) else {
            return;
        };
        let multi = q.multi_select;
        if !q.options.iter().any(|o| o.label == option_label) {
            return;
        }
        let Some(pq) = &mut self.pending_question else {
            return;
        };
        if pq.request_id != request {
            return;
        }
        let entry = pq.drafts.entry(question_id).or_default();
        entry.custom.clear();
        if multi {
            if let Some(pos) = entry.selected.iter().position(|v| v == &option_label) {
                entry.selected.remove(pos);
            } else {
                entry.selected.push(option_label);
            }
        } else {
            entry.selected = vec![option_label];
        }
        self.set_composer_text_only(String::new(), effects);
        self.sync_composer_placeholder(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn question_advance(&mut self, request: String, effects: &mut Vec<AgentEffect>) {
        let Some((req_id, questions, sending)) = self
            .active_structured_question()
            .map(|(req, sending)| (req.id.clone(), req.questions.clone(), sending))
        else {
            return;
        };
        if sending || req_id != request {
            return;
        }
        let (idx, drafts) = match &self.pending_question {
            Some(pq) if pq.request_id == request => (
                pq.question_index.min(questions.len().saturating_sub(1)),
                pq.drafts.clone(),
            ),
            _ => return,
        };
        let Some(active_q) = questions.get(idx) else {
            return;
        };
        if Self::resolved_question_answer(active_q, drafts.get(&active_q.id)).is_none() {
            return;
        }
        if idx + 1 < questions.len() {
            let next_idx = idx + 1;
            let next_custom = questions
                .get(next_idx)
                .and_then(|q| drafts.get(&q.id))
                .map(|d| d.custom.clone())
                .unwrap_or_default();
            if let Some(pq) = &mut self.pending_question {
                pq.question_index = next_idx;
            }
            self.set_composer_text_only(next_custom, effects);
            self.sync_composer_placeholder(effects);
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        let mut responses = BTreeMap::new();
        for q in &questions {
            let Some(ans) = Self::resolved_question_answer(q, drafts.get(&q.id)) else {
                return;
            };
            responses.insert(q.id.clone(), ans);
        }
        self.answer_question(request, responses, effects);
        self.sync_pending_question(effects);
    }

    fn question_previous(&mut self, request: String, effects: &mut Vec<AgentEffect>) {
        let Some((req_id, questions, sending)) = self
            .active_structured_question()
            .map(|(req, sending)| (req.id.clone(), req.questions.clone(), sending))
        else {
            return;
        };
        if sending || req_id != request {
            return;
        }
        let prev_custom = {
            let Some(pq) = &mut self.pending_question else {
                return;
            };
            if pq.request_id != request || pq.question_index == 0 {
                return;
            }
            pq.question_index = pq.question_index.saturating_sub(1);
            questions
                .get(pq.question_index)
                .and_then(|q| pq.drafts.get(&q.id))
                .map(|d| d.custom.clone())
                .unwrap_or_default()
        };
        self.set_composer_text_only(prev_custom, effects);
        self.sync_composer_placeholder(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn add_allowance_holder(&mut self, key: AllowanceKey, holder: AllowanceHolder) {
        self.allowance_holders.entry(key).or_default().insert(holder);
    }

    fn remove_allowance_holder(&mut self, key: &AllowanceKey, holder: &AllowanceHolder) {
        if let Some(holders) = self.allowance_holders.get_mut(key) {
            holders.remove(holder);
            if holders.is_empty() {
                self.allowance_holders.remove(key);
            }
        }
    }

    fn has_allowance_holder(&self, key: &AllowanceKey) -> bool {
        self.allowance_holders.get(key).is_some_and(|h| !h.is_empty())
    }

    fn is_composer_allowance_pending(&self, key: &AllowanceKey) -> bool {
        match key.kind.as_str() {
            "clipboard" => key.target.is_none() && self.pending_clipboard_allowance.contains(&key.thread),
            "window" | "display" => self
                .pending_visual_allowance
                .get(&key.thread)
                .is_some_and(|t| t.kind() == key.kind && Some(t.target()) == key.target.as_deref()),
            "use_window" | "use_display" => self
                .pending_use_allowance
                .get(&key.thread)
                .is_some_and(|t| t.use_kind() == key.kind && Some(t.target()) == key.target.as_deref()),
            _ => false,
        }
    }

    fn release_failed_share_card(
        &mut self,
        key: &AllowanceKey,
        request: &str,
        is_allowance: bool,
        should_cleanup: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        if is_allowance {
            self.remove_allowance_holder(key, &AllowanceHolder::Card(request.to_string()));
        }
        if !should_cleanup {
            return;
        }
        let other_holder = self.has_allowance_holder(key);
        let composer_pending = self.is_composer_allowance_pending(key);
        let confirmed_composer_holder = self
            .allowance_holders
            .get(key)
            .is_some_and(|h| h.contains(&AllowanceHolder::Composer))
            && !composer_pending;
        if is_allowance {
            if confirmed_composer_holder {
                // Thread already had a confirmed Composer Allowance; keep it and do not mark orphaned.
                self.orphaned_allowances.remove(key);
            } else if other_holder {
                // Another provisional holder is still active; remember that an
                // Allowance was granted so if that holder is later rejected we
                // still revoke the orphaned Allowance.
                self.orphaned_allowances.insert(key.clone());
            } else {
                self.orphaned_allowances.remove(key);
                effects.push(AgentEffect::RevokeShare {
                    thread: key.thread.clone(),
                    kind: Some(key.kind.clone()),
                    target: key.target.clone(),
                    token: None,
                });
            }
        } else {
            // One-shot card grants are token-scoped (`token: Some(request)`), so
            // revoking this token removes only this unused one-shot entry without
            // disturbing any live Allowance or concurrent one-shot grant.
            effects.push(AgentEffect::RevokeShare {
                thread: key.thread.clone(),
                kind: Some(key.kind.clone()),
                target: key.target.clone(),
                token: Some(request.to_string()),
            });
        }
    }

    fn answer_share(&mut self, request: String, answer: String, effects: &mut Vec<AgentEffect>) {
        if let Some((thread, req_kind, req_target)) = self.state.begin_answer_share(&request, &answer)
            && self.state.configured
        {
            effects.push(AgentEffect::LogRequestAnswer(format!("share:{answer}")));
            // Both `clipboard` and `selection` MCP reads are unlocked by a Fulcrum
            // `clipboard` share grant; `window`, `display`, `use_window`, and
            // `use_display` use their own kind and target (ADR 0044, ADR 0046).
            let (fulcrum_kind, fulcrum_target) = match req_kind.as_str() {
                "window" => ("window".to_string(), req_target),
                "display" => ("display".to_string(), req_target),
                "use_window" => ("use_window".to_string(), req_target),
                "use_display" => ("use_display".to_string(), req_target),
                _ => ("clipboard".to_string(), None),
            };
            let grant = match answer.as_str() {
                "once" | "allowance" => {
                    let is_allowance = answer == "allowance";
                    let key = AllowanceKey {
                        thread: thread.clone(),
                        kind: fulcrum_kind.clone(),
                        target: fulcrum_target.clone(),
                    };
                    if is_allowance {
                        self.add_allowance_holder(key.clone(), AllowanceHolder::Card(request.clone()));
                    }
                    self.pending_share_answers.insert(request.clone(), (key, is_allowance));
                    Some(ShareGrant {
                        thread: thread.clone(),
                        kind: fulcrum_kind,
                        target: fulcrum_target,
                        scope: answer.clone(),
                        token: (!is_allowance).then(|| request.clone()),
                    })
                }
                _ => None,
            };
            effects.push(AgentEffect::AnswerShareWithGrant {
                grant,
                thread,
                request,
                answer,
            });
        }
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn answer_waiting(&mut self, place: usize, effects: &mut Vec<AgentEffect>) {
        if self.confirm_delete || self.project_form_open() {
            return;
        }
        let Some(head) = self.active_ask_queue().into_iter().next() else {
            return;
        };
        match head {
            QueuedAsk::Request { request, sending, .. } => {
                if sending.is_some() || (request.kind == "question" && !request.questions.is_empty()) {
                    return;
                }
                if let Some(choice) = request.answers.get(place) {
                    let req_id = request.id.clone();
                    let answer = choice.answer.clone();
                    self.answer_request(req_id, answer, effects);
                    self.sync_pending_question(effects);
                }
            }
            QueuedAsk::Share { request, sending } => {
                if sending.is_some() {
                    return;
                }
                const SHARE_ANSWERS: [&str; 3] = ["once", "allowance", "no"];
                if let Some(&answer) = SHARE_ANSWERS.get(place) {
                    let req_id = request.id.clone();
                    self.answer_share(req_id, answer.to_string(), effects);
                    self.sync_pending_question(effects);
                }
            }
        }
    }

    fn stop_turn(&self, effects: &mut Vec<AgentEffect>) {
        if self.state.configured
            && let Some(thread) = self.state.thread.clone()
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Stop {
                thread,
                turn: self.state.current_turn(),
            }));
        }
    }

    /// Revokes the grants staged for a send Lever never took: a new thread's
    /// pending shares and the one-shot grants of an existing thread's send.
    fn revoke_unsent_shares(&mut self, effects: &mut Vec<AgentEffect>) {
        self.unsent_attach = None;
        if let Some(pending) = self.pending_new_thread_shares.take() {
            effects.push(AgentEffect::RevokeShare {
                thread: pending.pending_key,
                kind: None,
                target: None,
                token: None,
            });
        }
        for (key, token) in std::mem::take(&mut self.pending_once_sends) {
            if token.is_some()
                || (!self.state.has_allowance(&key.thread, &key.kind, key.target.as_deref())
                    && !self.is_composer_allowance_pending(&key)
                    && !self.has_allowance_holder(&key))
            {
                effects.push(AgentEffect::RevokeShare {
                    thread: key.thread,
                    kind: Some(key.kind),
                    target: key.target,
                    token,
                });
            }
        }
    }

    /// Picks the composer again for a send that never reached Lever: a new
    /// thread's share modes and an existing thread's one-shot picks.
    fn restore_unsent_picks(&mut self) {
        fn target_of(kind: &str, target: Option<&String>) -> Option<VisualShareTarget> {
            let target = target?.clone();
            match kind {
                "window" | "use_window" => Some(VisualShareTarget::Window(target)),
                "display" | "use_display" => Some(VisualShareTarget::Display(target)),
                _ => None,
            }
        }
        if let Some(pending) = &self.pending_new_thread_shares {
            for (kind, target, is_allowance) in &pending.grants {
                if kind == "clipboard" {
                    self.new_thread_clipboard = if *is_allowance {
                        ClipboardShareMode::Allowance
                    } else {
                        ClipboardShareMode::Once
                    };
                    continue;
                }
                let Some(target) = target_of(kind, target.as_ref()) else {
                    continue;
                };
                let mode = if *is_allowance {
                    VisualShareMode::Allowance(target)
                } else {
                    VisualShareMode::Once(target)
                };
                if kind.starts_with("use_") {
                    self.new_thread_use = mode;
                } else {
                    self.new_thread_visual = mode;
                }
            }
        }
        for (key, _) in &self.pending_once_sends {
            if key.kind == "clipboard" {
                self.pending_once_clipboard.insert(key.thread.clone());
            } else if let Some(target) = target_of(&key.kind, key.target.as_ref()) {
                if key.kind.starts_with("use_") {
                    self.pending_once_use.insert(key.thread.clone(), target);
                } else {
                    self.pending_once_visual.insert(key.thread.clone(), target);
                }
            }
        }
        if let Some(attach) = self.unsent_attach.take() {
            if attach.clipboard {
                self.clipboard_attach_on_next_send.insert(attach.thread.clone());
            }
            if let Some(target) = attach.visual {
                self.visual_attach_on_next_send.insert(attach.thread.clone(), target);
            }
            if let Some(target) = attach.use_target {
                self.use_attach_on_next_send.insert(attach.thread, target);
            }
        }
    }

    fn stop_all_hands(&mut self, effects: &mut Vec<AgentEffect>) {
        self.state.hands_stopped = true;
        self.stop_unconfirmed = true;
        effects.push(AgentEffect::StopAgentHands);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::SyncMarkOverlay);
        effects.push(AgentEffect::NotifyMarkOverlay);
        effects.push(AgentEffect::RefreshWindows);
    }
}

/// The key a thread's unsent words are kept under: its ID, or nothing for
/// the thread that has not begun.
pub fn draft_key(state: &AgentState) -> String {
    state.thread.clone().unwrap_or_default()
}

/// Reconciles `drafts` when Lever acknowledges `Sent` for
/// `(submitted_key, submitted_text)`.
pub fn reconcile_draft_on_sent(
    drafts: &mut HashMap<String, String>,
    submitted_key: &str,
    new_thread_key: &str,
    submitted_text: &str,
    open_input: Option<&str>,
) -> Option<String> {
    let store = |drafts: &mut HashMap<String, String>, key: &str, text: &str| {
        if text.trim().is_empty() || slash::is_drawer_command(text) {
            drafts.remove(key);
        } else {
            drafts.insert(key.to_string(), text.to_string());
        }
    };
    match open_input {
        Some(current) => {
            if let Some(next) = draft_after_send(current, submitted_text) {
                drafts.remove(submitted_key);
                store(drafts, new_thread_key, &next);
                Some(next)
            } else {
                if submitted_key != new_thread_key {
                    drafts.remove(submitted_key);
                }
                store(drafts, new_thread_key, current);
                None
            }
        }
        None => {
            let stored = drafts.get(submitted_key).cloned();
            if let Some(stored) = stored {
                if let Some(next) = draft_after_send(&stored, submitted_text) {
                    drafts.remove(submitted_key);
                    store(drafts, new_thread_key, &next);
                } else if submitted_key != new_thread_key {
                    drafts.remove(submitted_key);
                    store(drafts, new_thread_key, &stored);
                }
            }
            None
        }
    }
}

/// Whether closing `closed` should reset `asked_offer`.
pub fn should_reset_offer_on_menu_close(closed: Option<MenuKind>, state: &AgentState) -> bool {
    if closed == Some(MenuKind::Models) {
        return true;
    }
    matches!(
        closed,
        Some(MenuKind::Modes | MenuKind::DefaultModes | MenuKind::Efforts)
    ) && (state.modes_error.is_some() || state.models.is_empty() || state.modes.is_empty())
}

/// Identity key for the open slash menu used to reset highlight to `menu.start()`.
pub fn list_for_key(menu: &Menu, draft: &str) -> String {
    let named = match slash::typed(draft) {
        slash::Typed::Name(query) => query.to_string(),
        slash::Typed::Command { arg, .. } => arg.to_string(),
        slash::Typed::Words => String::new(),
    };
    format!("{:?}|{named}|{:?}|{}", menu.kind, menu.provider, menu.items.is_empty())
}

/// Joins a base place (`~/Projects`, `~/Code`, `/home/crowbar`, etc.) with a project name when given.
pub fn join_project_place(place: &str, name: &str) -> String {
    let base = place.trim_start().trim_end_matches('/');
    let base = if base.trim().is_empty() { "/" } else { base };
    let trimmed = name.trim();
    if trimmed.is_empty() {
        base.to_string()
    } else if base == "/" {
        format!("/{trimmed}")
    } else {
        format!("{base}/{trimmed}")
    }
}

/// Normalizes a folder input for `list-dirs` browsing while preserving trailing spaces.
pub fn browse_start_path(folder: &str) -> Option<String> {
    (!folder.trim().is_empty()).then(|| folder.trim_start().to_string())
}

/// Validated `(name, place, path)` arguments for Lever's `make-project` command.
pub type ProjectFormResult = Result<(Option<String>, Option<String>, Option<String>), String>;

/// Validates the inline "Make this a project" form and returns `(name, place, path)` for Lever.
pub fn validate_project_form(name: &str, folder: &str, place: Option<&str>) -> ProjectFormResult {
    let name = name.trim();
    if let Some(place) = place {
        if name.is_empty() {
            return Err("Enter a project name.".into());
        }
        if name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\\')
            || name.chars().any(char::is_control)
        {
            return Err("Project name must be a single folder name.".into());
        }
        let place_arg = (place != "~/Projects").then(|| place.to_string());
        return Ok((Some(name.to_string()), place_arg, None));
    }
    let folder = folder.trim_start();
    if folder.trim().is_empty() {
        return Err("Enter or choose a folder.".into());
    }
    if folder.chars().any(char::is_control) {
        return Err("Folder path contains an invalid character.".into());
    }
    if !folder.starts_with('/') && folder.trim() != "~" && !folder.starts_with("~/") {
        return Err("Enter an absolute folder path or start with ~/.".into());
    }
    Ok((None, None, Some(folder.to_string())))
}

/// Formats an absolute path using `~` only when Lever has supplied the person's
/// actual home directory.
pub fn display_folder_path(path: &str, known_home: Option<&str>) -> String {
    if let Some(home) = known_home.map(|h| h.trim_end_matches('/')).filter(|h| !h.is_empty()) {
        if path == home {
            return "~".into();
        }
        if let Some(rest) = path.strip_prefix(home).and_then(|r| r.strip_prefix('/')) {
            return format!("~/{rest}");
        }
    }
    path.to_string()
}
