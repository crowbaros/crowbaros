// SPDX-License-Identifier: MIT
use std::collections::{HashMap, HashSet};

use super::super::state::AgentState;
use super::super::types::{
    AgentCommand, DirEntry, ListSnapshot, Mark, Request, RequestQuestion, ShareRequest, human_app_name,
};
use crate::agent::slash::{Menu, Run};
use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, ShareAllowance, Snapshot};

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

/// Share scope chosen in a composer Share popover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShareScope {
    Once,
    Allowance,
}

/// A pinned visual Share target: either a specific Fulcrum window ID or a display name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum VisualShareTarget {
    Window(String),
    Display(String),
}

impl VisualShareTarget {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            VisualShareTarget::Window(_) => "window",
            VisualShareTarget::Display(_) => "display",
        }
    }

    pub(crate) fn use_kind(&self) -> &'static str {
        match self {
            VisualShareTarget::Window(_) => "use_window",
            VisualShareTarget::Display(_) => "use_display",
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
            "window" if !target.is_empty() => Some(VisualShareTarget::Window(target)),
            "display" if !target.is_empty() => Some(VisualShareTarget::Display(target)),
            _ => None,
        }
    }

    pub(crate) fn from_use_kind_target(kind: &str, target: String) -> Option<Self> {
        match kind {
            "use_window" if !target.is_empty() => Some(VisualShareTarget::Window(target)),
            "use_display" if !target.is_empty() => Some(VisualShareTarget::Display(target)),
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

/// The app ID of the Agent's surface as a window. Fulcrum takes a window
/// with it for the Agent's surface only from the shell.
pub(crate) const WINDOW_APP_ID: &str = "com.crowbaros.Agent";

/// One live non-Agent window available for visual sharing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShareableWindow {
    pub(crate) id: String,
    pub(crate) app_id: String,
    pub(crate) title: String,
    pub(crate) workspace: i32,
    pub(crate) output: String,
}

impl ShareableWindow {
    pub(crate) fn short_label(&self) -> String {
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
        (!title.is_empty() && title != short).then(|| title.to_string())
    }
}

/// Parameters for granting a human-verified Share to Fulcrum over the shell control channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShareGrant {
    pub(crate) thread: String,
    pub(crate) kind: String,
    pub(crate) target: Option<String>,
    pub(crate) scope: String,
    /// Optional single-use token binding a `"once"` grant to one exact send or
    /// inline Share card request.
    pub(crate) token: Option<String>,
}

/// Actions triggered by the person from the Agent drawer's controls and shortcuts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ThreadAction {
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
pub(crate) enum CopyWhat {
    /// The folder the thread works in.
    Path,
    /// The thread as Markdown: its title, then each message and its answer.
    Thread,
    /// The thread's ID.
    Id,
}

pub(super) const DEFAULT_COMPOSER_PLACEHOLDER: &str = "Ask the Agent. / for commands";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PendingQuestionDraft {
    pub(crate) selected: Vec<String>,
    pub(crate) custom: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingQuestionSnapshot {
    pub(crate) request_id: String,
    pub(crate) question_index: usize,
    pub(crate) question_count: usize,
    pub(crate) active_question: RequestQuestion,
    pub(crate) selected_options: Vec<String>,
    pub(crate) custom_answer: String,
    pub(crate) collapsed: bool,
    pub(crate) can_advance: bool,
    pub(crate) is_last_question: bool,
    pub(crate) is_complete: bool,
    pub(crate) sending: bool,
    pub(crate) dismissible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PendingAskKind {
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
    pub(crate) id: String,
    pub(crate) kind: PendingAskKind,
    pub(crate) collapsed: bool,
    pub(crate) pending_count: usize,
}

pub(super) enum QueuedAsk<'a> {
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
    pub(super) fn id(&self) -> &str {
        match self {
            QueuedAsk::Request { request, .. } => &request.id,
            QueuedAsk::Share { request, .. } => &request.id,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct SavedQuestionProgress {
    pub(super) question_index: usize,
    pub(super) drafts: HashMap<String, PendingQuestionDraft>,
}

#[derive(Clone, Debug)]
pub(super) struct PendingQuestionState {
    pub(super) request_id: String,
    pub(super) question_index: usize,
    pub(super) collapsed: bool,
    pub(super) drafts: HashMap<String, PendingQuestionDraft>,
    pub(super) stashed_composer_draft: Option<(String, String)>,
}

/// Which focusable element inside the Agent drawer should hold keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusTarget {
    Surface,
    Composer,
    ProjectName,
    ProjectFolder,
}

/// All intents from the person or shell handled by [`AgentController`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AgentIntent {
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
pub(crate) enum RootOp {
    AskYoloMode,
    YoloModeOff,
    AskRootAllowance(String),
    EndRootAllowance(String),
}

/// Declarative side effects returned by [`AgentController`] for the shell
/// runtime and GPUI view to carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AgentEffect {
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
pub(crate) struct ProjectFormState {
    pub(crate) making: bool,
    pub(crate) name: String,
    pub(crate) folder: String,
    /// Parent place (`~/Projects`, `~/Code`, `~`, etc.) while the folder field
    /// tracks `<place>/<name>`; `None` once the person edits Folder directly or
    /// chooses an exact folder.
    pub(crate) place: Option<String>,
    pub(crate) browse_open: bool,
    pub(crate) browse_loading: bool,
    pub(crate) browse_dir: Option<String>,
    pub(crate) browse_parent: Option<String>,
    pub(crate) browse_home: Option<String>,
    pub(crate) browse_entries: Vec<DirEntry>,
    pub(crate) error: Option<String>,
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
    pub(crate) fn close(&mut self) -> bool {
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
pub(crate) struct AgentRenderSnapshot {
    pub(crate) state: AgentState,
    pub(crate) draft: String,
    pub(crate) menu: Option<Menu>,
    pub(crate) list_snapshot: Option<ListSnapshot>,
    pub(crate) highlight: usize,
    pub(crate) confirm_delete: bool,
    /// The thread the delete question is about, when it is not the one in
    /// front.
    pub(crate) delete_target: Option<String>,
    /// The thread the person is looking at: the one in front, once Lever
    /// has given it, unless they marked it unread while it was in front. Its
    /// row shows it read whatever the list says.
    pub(crate) looked_at: Option<String>,
    pub(crate) project: ProjectFormState,
    pub(crate) project_form_open: bool,
    pub(crate) expanded_acts: HashSet<String>,
    pub(crate) whole_acts: HashSet<String>,
    pub(crate) expanded_context: HashSet<u64>,
    pub(crate) opened_turns: HashSet<u64>,
    pub(crate) expanded_subagents: HashSet<String>,
    pub(crate) clipboard_share: ClipboardShareMode,
    pub(crate) visual_share: VisualShareMode,
    /// All active visual (`window` or `display`) Allowances held by the current
    /// thread (including any in-flight composer grant before `SharesChanged`).
    pub(crate) visual_allowances: Vec<VisualShareTarget>,
    /// Staged or active use (`use_window` or `use_display`) share for the current thread.
    pub(crate) use_share: VisualShareMode,
    /// All active use (`use_window` or `use_display`) Allowances held by the current
    /// thread (including any in-flight composer grant before `SharesChanged`).
    pub(crate) use_allowances: Vec<VisualShareTarget>,
    /// All live turn-scoped (`once`) use shares held in Fulcrum for the current thread.
    pub(crate) live_turn_uses: Vec<VisualShareTarget>,
    /// Unsent staged `Once` use share for the next message, visible even when
    /// the thread already holds a use Allowance on another target.
    pub(crate) staged_once_use: Option<VisualShareTarget>,
    pub(crate) share_menu: Option<ShareMenuKind>,
    pub(crate) visual_picker_target: Option<VisualShareTarget>,
    pub(crate) shareable_windows: Vec<ShareableWindow>,
    pub(crate) shareable_displays: Vec<String>,
    pub(crate) active_window_id: Option<String>,
    pub(crate) active_workspace: i32,
    pub(crate) pending_question: Option<PendingQuestionSnapshot>,
    pub(crate) pending_ask: Option<PendingAskSnapshot>,
}

/// Identifies one scoped Allowance slot in Fulcrum: `(thread, kind, target)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct AllowanceKey {
    pub(super) thread: String,
    pub(super) kind: String,
    pub(super) target: Option<String>,
}

impl AllowanceKey {
    pub(super) fn clipboard(thread: impl Into<String>) -> Self {
        Self {
            thread: thread.into(),
            kind: "clipboard".to_string(),
            target: None,
        }
    }

    pub(super) fn visual(thread: impl Into<String>, target: &VisualShareTarget) -> Self {
        Self {
            thread: thread.into(),
            kind: target.kind().to_string(),
            target: Some(target.target().to_string()),
        }
    }

    pub(super) fn use_target(thread: impl Into<String>, target: &VisualShareTarget) -> Self {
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
pub(super) enum AllowanceHolder {
    Composer,
    Card(String),
}

/// New-thread pending shares waiting for Lever's `Sent { thread }`.
#[derive(Clone, Debug)]
pub(super) struct PendingNewThreadShares {
    pub(super) pending_key: String,
    /// `(kind, target, is_allowance)` entries granted under `pending_key`.
    pub(super) grants: Vec<(String, Option<String>, bool)>,
}

/// One existing thread's attach-on-next-send flags, kept while its send waits
/// for Lever.
#[derive(Debug)]
pub(super) struct UnsentAttach {
    pub(super) thread: String,
    pub(super) clipboard: bool,
    pub(super) visual: Option<VisualShareTarget>,
    pub(super) use_target: Option<VisualShareTarget>,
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
