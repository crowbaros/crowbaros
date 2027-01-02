// SPDX-License-Identifier: MIT
//! Core Agent state machine updated by Lever surface events.

use crowbar_protocol::lever::{
    HarnessInstanceStatus, InstanceState, ProjectSummary, RetryOffer, Switches, TaskParent, TaskSummary, TurnFailure,
};
use serde::Serialize;
mod events;
mod models;
mod retry;
pub(crate) use models::{Inherited, ShownSwitch};
mod shares;
pub(crate) use shares::YoloMode;
#[cfg(test)]
mod snapshot_tests;
#[cfg(test)]
mod test_support;

use super::types::{
    Act, ActState, Attachments, CatalogScope, CommandInfo, EffortInfo, LastPick, Mark, ModeInfo, ModelInfo,
    NewThreadStart, Offer, PendingMoveWire, RequestView, ResumedThread, SignInChecks, StatusInfo, Subagent,
    ThreadMoveWire, ThreadSummary, Turn, TurnState, WaitWire, request_view, share_request_view,
};
use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, ShareAllowance};
use crowbar_protocol::lever::DelegateTarget;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct ThreadCommands {
    commands: Vec<CommandInfo>,
    #[serde(skip)]
    fallback: bool,
}

/// Why the active thread's or composer's target harness instance cannot send right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InstanceUnusable {
    NoInstanceOn,
    SettingsFile,
    Off { name: String },
    Removed { name: String },
    NotInstalled { name: String },
    CheckingSignIn { name: String },
    SignInUnknown { name: String },
    NotSignedIn { name: String },
    Locked { name: String },
    UnsupportedVersion { name: String },
}

impl InstanceUnusable {
    fn for_harness(inst: &HarnessInstanceStatus, has_models: impl FnOnce() -> bool) -> Option<Self> {
        let name = || inst.config.name.clone();
        if !inst.config.enabled {
            return Some(Self::Off { name: name() });
        }
        match inst.state.for_work(inst.config.kind) {
            InstanceState::Off => Some(Self::Off { name: name() }),
            InstanceState::NotInstalled => Some(Self::NotInstalled { name: name() }),
            InstanceState::CheckingSignIn => (!has_models()).then(|| Self::CheckingSignIn { name: name() }),
            InstanceState::SignInUnknown => Some(Self::SignInUnknown { name: name() }),
            InstanceState::NotSignedIn => {
                let free_hosted = inst.config.kind.supports_free_hosted_models() && inst.config.free_hosted_models;
                (!free_hosted && !has_models()).then(|| Self::NotSignedIn { name: name() })
            }
            InstanceState::Locked => Some(Self::Locked { name: name() }),
            InstanceState::UnsupportedVersion => Some(Self::UnsupportedVersion { name: name() }),
            InstanceState::SignedIn | InstanceState::Ready => None,
        }
    }

    /// Whether the person can resolve this state in Lever Settings.
    pub(crate) fn fixable_in_settings(&self) -> bool {
        !matches!(self, Self::Removed { .. } | Self::CheckingSignIn { .. })
    }

    pub(crate) fn fixed_harness_hint(&self) -> &'static str {
        match self {
            Self::Removed { .. } => "This harness was removed. Start a new thread",
            Self::NoInstanceOn | Self::Off { .. } => "Turn on this harness in Lever Settings",
            Self::SettingsFile => "Lever couldn’t read its settings file",
            Self::CheckingSignIn { .. } => "Checking sign-in…",
            Self::SignInUnknown { .. } => "Choose Check harnesses in Lever Settings",
            Self::NotSignedIn { .. } => "Sign in to this harness",
            Self::NotInstalled { .. } | Self::Locked { .. } | Self::UnsupportedVersion { .. } => {
                "Check this harness in Lever Settings"
            }
        }
    }

    /// Short status word shown in parentheses on the muted composer chip.
    pub(crate) fn badge_tag(&self) -> &'static str {
        match self {
            Self::NoInstanceOn => "No harness",
            Self::SettingsFile => "Settings file error",
            Self::Off { .. } => "Off",
            Self::Removed { .. } => "Removed",
            Self::NotInstalled { .. } => "Not installed",
            Self::CheckingSignIn { .. } => "Checking sign-in…",
            Self::SignInUnknown { .. } => "Sign-in unknown",
            Self::NotSignedIn { .. } => "Not signed in",
            Self::Locked { .. } => "Locked",
            Self::UnsupportedVersion { .. } => "Unsupported",
        }
    }

    /// Label shown on the muted composer harness chip.
    pub(crate) fn chip_label(&self) -> String {
        match self {
            Self::NoInstanceOn | Self::SettingsFile => self.badge_tag().into(),
            Self::Off { name }
            | Self::Removed { name }
            | Self::NotInstalled { name }
            | Self::CheckingSignIn { name }
            | Self::SignInUnknown { name }
            | Self::NotSignedIn { name }
            | Self::Locked { name }
            | Self::UnsupportedVersion { name } => format!("{name} ({})", self.badge_tag()),
        }
    }

    /// Short reason shown in the composer input placeholder.
    pub(crate) fn placeholder(&self, has_other_enabled: bool) -> String {
        match self {
            Self::NoInstanceOn => "No harness is on — open Lever Settings".into(),
            Self::SettingsFile => self.fixed_harness_hint().into(),
            Self::Off { name } => format!("{name} is off — pick another harness below to continue"),
            Self::Removed { name } => format!("{name} was removed — pick another harness below to continue"),
            Self::NotInstalled { name } if has_other_enabled => {
                format!("{name} is not installed — pick another harness or open Lever Settings")
            }
            Self::NotInstalled { name } => format!("{name} is not installed — open Lever Settings"),
            Self::CheckingSignIn { name } => format!("Checking sign-in for {name}…"),
            Self::SignInUnknown { name } => {
                format!("Lever couldn’t check sign-in for {name}. Choose Check harnesses in Lever Settings.")
            }
            Self::NotSignedIn { name } if has_other_enabled => {
                format!("{name} is not signed in — sign in below or pick another harness")
            }
            Self::NotSignedIn { name } => format!("{name} is not signed in — sign in below to send"),
            Self::Locked { name } if has_other_enabled => {
                format!("{name} is locked — unlock keyring or pick another harness")
            }
            Self::Locked { name } => format!("{name} is locked — unlock keyring or open Lever Settings"),
            Self::UnsupportedVersion { name } if has_other_enabled => {
                format!("{name} has an unsupported version — pick another harness or open Lever Settings")
            }
            Self::UnsupportedVersion { name } => format!("{name} has an unsupported version — open Lever Settings"),
        }
    }
}

fn serialize_efforts<S: serde::Serializer>(
    efforts: &std::collections::BTreeMap<(Option<String>, String), Vec<EffortInfo>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let mut map = serializer.serialize_map(Some(efforts.len()))?;
    for ((instance, model), levels) in efforts {
        match instance {
            Some(inst) => map.serialize_entry(&format!("{inst}:{model}"), levels)?,
            None => map.serialize_entry(model, levels)?,
        }
    }
    map.end()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct WaitList {
    items: Vec<WaitWire>,
    #[serde(skip)]
    refusal: Option<(String, String)>,
}

impl WaitList {
    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn replace(&mut self, items: Vec<WaitWire>) -> bool {
        let changed = self.refusal.take().is_some() || self.items != items;
        self.items = items;
        changed
    }

    fn update(&mut self, ended: bool, wait: WaitWire) -> bool {
        let at = self.items.iter().position(|w| w.wait == wait.wait);
        match (ended, at) {
            (true, Some(at)) => {
                self.items.remove(at);
                if self.refusal.as_ref().is_some_and(|(id, _)| *id == wait.wait) {
                    self.refusal = None;
                }
                true
            }
            (true, None) => false,
            (false, Some(at)) => {
                let changed = self.items[at] != wait;
                self.items[at] = wait;
                changed
            }
            (false, None) => {
                self.items.push(wait);
                true
            }
        }
    }

    fn is_session(&self, id: &str) -> bool {
        self.items.iter().any(|wait| wait.wait == id && wait.on == "session")
    }

    fn refusal_for(&self, thread: &str) -> Option<&str> {
        let (id, message) = self.refusal.as_ref()?;
        self.items
            .iter()
            .any(|wait| wait.thread == thread && wait.wait == *id)
            .then_some(message)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Outgoing {
    unanswered: Vec<UnansweredSend>,
    sent: u64,
    opening: Vec<String>,
    answered: Option<String>,
}

impl Outgoing {
    fn waits_from(&self, thread: Option<&str>) -> bool {
        self.unanswered.iter().any(|sent| sent.thread.as_deref() == thread)
    }

    fn retry_scheduled(&mut self, wait: &WaitWire) -> bool {
        let Some(turn) = wait.retry_turn else { return false };
        let Some(at) = self
            .unanswered
            .iter()
            .position(|sent| sent.thread.as_deref() == Some(wait.thread.as_str()) && sent.scheduling == Some(turn))
        else {
            return false;
        };
        self.unanswered.remove(at);
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UnansweredSend {
    key: String,
    scheduling: Option<u64>,
    pub(crate) thread: Option<String>,
    message: std::sync::Arc<str>,
}

impl Serialize for Outgoing {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(!self.unanswered.is_empty())
    }
}

pub(crate) use super::types::DelegateTargetsKey;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct CatalogError {
    message: String,
    #[serde(skip)]
    project: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DelegateTargetsCache {
    saved: Option<Box<crowbar_protocol::lever::SavedDelegates>>,
    parent_mode: String,
    capacity: Option<crowbar_protocol::lever::DelegateCapacity>,
    key: DelegateTargetsKey,
    targets: Vec<DelegateTarget>,
    error: Option<String>,
    known: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct InstanceCatalog {
    items: Vec<HarnessInstanceStatus>,
    sign_in: SignInChecks,
    known: bool,
    delegate_targets: DelegateTargetsCache,
}

impl InstanceCatalog {
    fn known(&self) -> bool {
        self.known
    }

    fn reset(&mut self) {
        self.items.clear();
        self.sign_in = SignInChecks::default();
        self.known = false;
        self.clear_delegate_targets();
    }

    fn checking_sign_in(&self) -> bool {
        !self.sign_in.pending.is_empty()
    }

    fn checking(&self, id: &str) -> bool {
        self.sign_in.pending.iter().any(|pending| pending == id)
    }

    fn unknown(&self, id: &str) -> bool {
        self.sign_in.unknown.iter().any(|unknown| unknown == id)
    }

    fn update_sign_in(&mut self, checks: SignInChecks) -> bool {
        let changed = self.sign_in != checks;
        self.sign_in = checks;
        changed
    }

    fn update(&mut self, items: Vec<HarnessInstanceStatus>) {
        self.items = items;
        self.known = true;
        self.clear_delegate_targets();
    }

    fn clear_delegate_targets(&mut self) {
        self.delegate_targets.saved = None;
        self.delegate_targets.capacity = None;
        self.delegate_targets.targets.clear();
        self.delegate_targets.error = None;
        self.delegate_targets.known = false;
    }

    fn set_delegate_targets(
        &mut self,
        key: DelegateTargetsKey,
        parent_mode: String,
        capacity: Option<crowbar_protocol::lever::DelegateCapacity>,
        targets: Vec<DelegateTarget>,
        saved: Option<Box<crowbar_protocol::lever::SavedDelegates>>,
    ) -> bool {
        let changed = !self.delegate_targets.known
            || self.delegate_targets.key != key
            || self.delegate_targets.parent_mode != parent_mode
            || self.delegate_targets.capacity != capacity
            || self.delegate_targets.targets != targets
            || self.delegate_targets.saved != saved
            || self.delegate_targets.error.is_some();
        self.delegate_targets.key = key;
        self.delegate_targets.parent_mode = parent_mode;
        self.delegate_targets.capacity = capacity;
        self.delegate_targets.saved = saved;
        self.delegate_targets.targets = targets;
        self.delegate_targets.error = None;
        self.delegate_targets.known = true;
        changed
    }

    fn set_delegate_targets_error(&mut self, key: DelegateTargetsKey, message: String) -> bool {
        let changed = self.delegate_targets.key != key
            || self.delegate_targets.error.as_deref() != Some(message.as_str())
            || !self.delegate_targets.targets.is_empty()
            || self.delegate_targets.known;
        self.delegate_targets.key = key;
        self.delegate_targets.targets.clear();
        self.delegate_targets.saved = None;
        self.delegate_targets.capacity = None;
        self.delegate_targets.error = Some(message);
        self.delegate_targets.known = false;
        changed
    }

    fn delegate_targets_for(&self, key: &DelegateTargetsKey) -> Option<&[DelegateTarget]> {
        (self.delegate_targets.known && &self.delegate_targets.key == key)
            .then_some(self.delegate_targets.targets.as_slice())
    }

    fn delegate_targets_error_for(&self, key: &DelegateTargetsKey) -> Option<&str> {
        (&self.delegate_targets.key == key)
            .then_some(self.delegate_targets.error.as_deref())
            .flatten()
    }

    fn as_slice(&self) -> &[HarnessInstanceStatus] {
        &self.items
    }
}

impl std::ops::Deref for InstanceCatalog {
    type Target = [HarnessInstanceStatus];

    fn deref(&self) -> &Self::Target {
        &self.items
    }
}

impl std::ops::DerefMut for InstanceCatalog {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.items
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct ThreadInstanceState {
    #[serde(skip_serializing_if = "Option::is_none")]
    access_source: Option<crowbar_protocol::lever::AccessSource>,
    #[serde(skip)]
    current_turn: Option<u64>,
    #[serde(skip)]
    needs_history: bool,
    #[serde(skip)]
    suggestion: Option<crowbar_protocol::lever::PromptSuggestion>,
    #[serde(skip)]
    awaiting_history: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<Box<TaskParent>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    side: Option<Box<crowbar_protocol::lever::SideOrigin>>,
    #[serde(skip)]
    side_draft: Option<Box<crowbar_protocol::lever::SideSource>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    earlier_tasks: Vec<TaskSummary>,
    #[serde(skip)]
    reached_start: bool,
    #[serde(default, rename = "thread_instance", skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(default, rename = "session_instance", skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_move: Option<PendingMoveWire>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    moves: Vec<ThreadMoveWire>,
    #[serde(default, skip_serializing_if = "Switches::is_empty")]
    switches: Switches,
}

impl ThreadInstanceState {
    fn as_deref(&self) -> Option<&str> {
        self.target.as_deref()
    }

    fn set_target(&mut self, target: Option<String>) {
        self.access_source = None;
        self.target = target;
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum FolderChoice {
    #[default]
    Unset,
    Draft,
    Sent(Option<String>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct WorkingFolder {
    #[serde(rename = "cwd", skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip)]
    choice: FolderChoice,
    #[serde(skip)]
    source: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct NewThreadChoices {
    settings: NewThreadStart,
    #[serde(skip)]
    offline_instance: Option<String>,
    #[serde(skip)]
    project: Option<ProjectSummary>,
    #[serde(skip)]
    checked_hidden: Option<(String, String)>,
    #[serde(skip)]
    switches: Switches,
}

/// The shell's held state for the Agent drawer and mark.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct AgentState {
    list_view: bool,
    loading: bool,
    threads: std::sync::Arc<Vec<ThreadSummary>>,
    #[serde(skip)]
    list_received: u64,

    configured: bool,
    connected: bool,
    lever_version: Option<String>,
    harness_started: bool,
    harnesses: Vec<String>,
    /// Active thread's target/session harness instance and move history, as Lever records them.
    #[serde(flatten)]
    thread_instance: ThreadInstanceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_harness_name: Option<String>,
    /// Configured starting choices for new threads, from Lever.
    #[serde(default)]
    new_thread: NewThreadChoices,
    /// Last server-reported `last_pick` from Lever, used to detect changes
    /// without clobbering an in-flight local pick on unrelated snapshots.
    #[serde(skip)]
    server_last_pick: LastPick,
    /// Enabled harness instance IDs in Lever's configured order.
    #[serde(skip)]
    enabled_instance_ids: Vec<String>,
    /// Full harness instances from Lever's last `instances` snapshot/event.
    #[serde(skip)]
    instances: InstanceCatalog,
    /// Per-instance Model/mode offers cached for the multi-instance picker.
    #[serde(skip)]
    instance_offers: std::collections::BTreeMap<String, Offer>,
    /// The name each Model was last given in an offer, kept while an offer
    /// is fetched again, so a thread's Model never shows as its bare ID.
    #[serde(skip)]
    model_names: std::collections::BTreeMap<String, String>,
    /// Active default harness instance ID for new threads.
    #[serde(skip)]
    default_instance: Option<String>,
    /// Harness instance ID picked explicitly for the drawer's new thread.
    #[serde(skip)]
    pending_instance: Option<String>,
    /// Harness instance ID that supplied the current Model/mode offer.
    #[serde(skip)]
    offer_instance: Option<String>,
    /// Error from Lever's harness settings file, if unreadable or invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings_error: Option<String>,
    free_hosted_models: bool,
    /// Whether the person has chosen a Model source (free hosted Models or a
    /// signed-in/configured provider).
    models_chosen: bool,
    no_harness: bool,
    sending: Outgoing,
    model: Option<String>,
    missing_model: Option<String>,
    thread: Option<String>,
    title: Option<String>,
    #[serde(flatten)]
    cwd: WorkingFolder,
    #[serde(skip_serializing_if = "Option::is_none")]
    active_turn: Option<u64>,
    turns: Vec<Turn>,
    error: Option<String>,
    /// The mark across every thread: `waiting` while any request waits,
    /// else `working` while any thread works, else `done` until the drawer
    /// is summoned or put away after a turn ended, else `idle`.
    mark: Mark,
    /// The thread's mode, as Lever has it.
    mode: Option<String>,
    /// The mode picked for the drawer's new thread, sent with its first message.
    pending_mode: Option<String>,
    /// The mode new threads start in, from Lever's `status`.
    default_mode: Option<String>,
    /// The modes Lever offers, fetched when the person asks for a list of
    /// them or of the Models.
    modes: Vec<ModeInfo>,
    modes_loading: bool,
    modes_error: Option<CatalogError>,
    /// The thread's effort, as Lever has it.
    effort: Option<String>,
    /// The Model and effort picked for the drawer's new thread, sent with
    /// its first message.
    pending_model: Option<String>,
    pending_effort: Option<String>,
    /// The Model the person last picked, and the effort picked for it since,
    /// which a new thread starts with.
    last_model: Option<String>,
    last_effort: Option<String>,
    /// The Models Lever offers, and the one a thread works with when none
    /// was picked for it, fetched with the modes.
    models: Vec<ModelInfo>,
    default_model: Option<String>,
    /// Lever has said what the harness offers on this connection.
    offer_known: bool,
    /// Lever explicitly reported `supported: false` for Model selection, so an
    /// empty `models` list does not mean "no Model available".
    #[serde(skip)]
    offer_unsupported: bool,
    /// The harness can take a message into a turn under way, as Lever said
    /// in its last `models`.
    steering: bool,
    /// True once the person clicked Sign in from the drawer and Models have not
    /// refreshed (or failed to launch) yet.
    #[serde(skip)]
    sign_in_launched: bool,
    /// Bumped whenever the drawer should retry catalog/effort/command lookups
    /// (on disconnect, reconnect, error, or free-models toggle).
    #[serde(skip)]
    catalog_epoch: u64,
    /// The effort levels of each Model Lever has said them for, keyed by `(instance, model)`.
    #[serde(serialize_with = "serialize_efforts")]
    efforts: std::collections::BTreeMap<(Option<String>, String), Vec<EffortInfo>>,
    /// The harness's commands, and those of the drawer's thread once Lever
    /// has said them.
    commands: Vec<CommandInfo>,
    thread_commands: Option<ThreadCommands>,
    /// The threads working and waiting, from Lever's `activity`.
    working_threads: Vec<String>,
    waiting_threads: Vec<String>,
    /// Every wait that outlasts its turn, on every thread, in the order they
    /// were set.
    #[serde(default, skip_serializing_if = "WaitList::is_empty")]
    waits: WaitList,
    /// The threads whose asks to act as root wait over the Agent's surface,
    /// from Fulcrum's `asks` event. Fulcrum draws each; the mark shows them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ask_threads: Vec<String>,
    /// Whether YOLO mode is on, and until when, from Fulcrum's `root` event.
    #[serde(default, skip_serializing_if = "YoloMode::is_off")]
    yolo_mode: YoloMode,
    /// The threads that hold a root allowance, from Fulcrum's `root` event.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    root_allowances: Vec<String>,
    /// Active Fulcrum Allowances across all threads (`shares_changed` / `list_shares`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    active_allowances: Vec<ShareAllowance>,
    /// Windows where an Agent thread's pointer is currently at work in Fulcrum
    /// (`shares_changed` / `list_shares` `active_uses`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    active_uses: Vec<ActiveWindowUse>,
    /// Windows or displays currently watched by an open capture stream in Fulcrum
    /// (`shares_changed` / `list_shares` `active_streams`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    active_streams: Vec<ActiveCaptureStream>,
    /// True while Fulcrum's global stop hold is active (`Super+Escape` or mark stop control).
    #[serde(default)]
    hands_stopped: bool,
    /// True briefly right after Fulcrum serves a live `share_take`, highlighting the bar mark.
    #[serde(skip)]
    take_highlight: bool,
    /// Lever has said which threads work and wait on this connection.
    #[serde(skip)]
    watching: bool,
    /// The mark from the drawer's own thread alone: what the mark is before
    /// Lever's `activity` arrives, and where `done` is held after it does.
    #[serde(skip)]
    thread_mark: Mark,
    #[serde(skip)]
    working_before_disconnect: Option<String>,
}

/// What picking a Model or an effort in the drawer does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SettingPick {
    /// Ask Lever to set it on the thread.
    SetThread {
        thread: String,
        instance: Option<String>,
        value: String,
    },
    /// Held for the drawer's new thread, and sent with its first message.
    Pending,
    /// The thread works, or the drawer cannot reach Lever; nothing changes.
    Refused,
}

/// What picking a mode in the drawer does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ModePick {
    /// Ask Lever to set the thread's mode.
    SetThread { thread: String, mode: String },
    /// Held for the drawer's new thread, and sent with its first message.
    Pending,
    /// The thread works, or the drawer cannot reach Lever; nothing changes.
    Refused,
}

impl AgentState {
    pub(crate) fn new(configured: bool) -> Self {
        Self {
            configured,
            list_view: true,
            ..Default::default()
        }
    }

    /// The harness name to show for the active thread, or the first enabled
    /// harness when no thread is open.
    pub(crate) fn active_harness_name(&self) -> &str {
        self.thread_harness_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.harnesses.first().map(String::as_str).filter(|s| !s.is_empty()))
            .unwrap_or("the harness")
    }

    /// Whether any subagent of the drawer's thread is still working.
    pub(crate) fn subagent_working(&self) -> bool {
        self.turns
            .iter()
            .any(|t| t.subagents.iter().any(|s| s.state.is_working()))
    }

    /// Finds a native subagent by ID in the open thread along with its owning turn.
    pub(crate) fn find_subagent(&self, id: &str) -> Option<(&Turn, &Subagent)> {
        self.turns
            .iter()
            .rev()
            .find_map(|turn| turn.subagents.iter().find(|sub| sub.id == id).map(|sub| (turn, sub)))
    }

    fn subagent_mut(&mut self, thread: &str, turn: u64, subagent: &str) -> Option<&mut Subagent> {
        if self.thread.as_deref() != Some(thread) {
            return None;
        }
        self.turns
            .iter_mut()
            .find(|t| t.turn == turn)?
            .subagents
            .iter_mut()
            .find(|s| s.id == subagent)
    }

    pub(crate) fn background_commands(&self) -> impl Iterator<Item = (u64, &Act)> {
        self.turns.iter().flat_map(|turn| {
            turn.acts
                .iter()
                .chain(turn.subagents.iter().flat_map(|helper| &helper.acts))
                .filter(|act| act.state == ActState::Background)
                .map(move |act| (turn.turn, act))
        })
    }

    fn command_runs_on(&self) -> bool {
        self.background_commands().next().is_some()
    }

    pub(crate) fn only_multiple_background_commands(&self) -> bool {
        self.current_turn().is_none()
            && self.background_commands().nth(1).is_some()
            && !self.subagent_working()
            && !self.attached_work()
            && !self.waiting()
            && self.thread().is_some_and(|thread| self.waits_of(thread).is_empty())
    }

    fn mark_after_turn_ends(&self, drawer_up: bool, finished_done: bool) -> Mark {
        if self.current_turn().is_some() || self.subagent_working() || self.command_runs_on() {
            Mark::Working
        } else if finished_done || !drawer_up {
            Mark::Done
        } else {
            Mark::Idle
        }
    }

    /// A thread's waits that outlast their turn, in the order they were set.
    pub(crate) fn waits_of(&self, thread: &str) -> Vec<&WaitWire> {
        self.waits.items.iter().filter(|w| w.thread == thread).collect()
    }

    fn wait_move_restriction(&self) -> Option<&'static str> {
        WaitWire::move_restriction(&self.waits.items, self.thread()?)
    }

    /// What a thread's row in the list says of its waits: how many, and how
    /// many of them are held.
    pub(crate) fn waits_note(&self, thread: &str) -> Option<String> {
        let waits = self.waits_of(thread);
        if waits.is_empty() {
            return None;
        }
        // A wait that passed while held is not held: it will not come.
        let held = waits
            .iter()
            .filter(|w| w.held.as_deref().is_some_and(|h| h != "passed"))
            .count();
        let count = match waits.len() {
            1 => "1 wait".to_string(),
            n => format!("{n} waits"),
        };
        Some(match held {
            0 => count,
            n if n == waits.len() => format!("{count} held"),
            n => format!("{count}, {n} held"),
        })
    }

    pub(crate) fn recovering_work(&self) -> bool {
        self.working_before_disconnect.is_some() && self.working_before_disconnect == self.thread
    }

    pub(crate) fn working(&self) -> bool {
        self.thread_mark == Mark::Working
            || self.current_turn().is_some()
            || self.subagent_working()
            || self.command_runs_on()
    }

    pub(crate) fn tasks(&self) -> impl Iterator<Item = &TaskSummary> + Clone {
        self.thread_instance
            .earlier_tasks
            .iter()
            .chain(self.turns.iter().flat_map(|turn| &turn.tasks))
    }

    pub(crate) fn active_tasks(&self) -> impl Iterator<Item = &TaskSummary> {
        self.tasks().filter(|task| task.state.is_active())
    }

    fn has_active_attached_task(&self) -> bool {
        self.active_tasks().any(|task| !task.independent)
    }

    pub(crate) fn elapsed_time_running(&self) -> bool {
        self.working()
            || self.active_tasks().any(|task| !task.waits_to_start())
            || self.has_active_compaction()
            || self.has_countdown_wait()
    }

    pub(crate) fn has_active_compaction(&self) -> bool {
        self.turns.iter().any(|turn| {
            turn.compactions
                .iter()
                .any(|c| matches!(c.state, crowbar_protocol::lever::CompactionState::InProgress))
        })
    }

    pub(crate) fn has_countdown_wait(&self) -> bool {
        self.thread().is_some_and(|thread| {
            self.waits_of(thread)
                .into_iter()
                .any(|w| matches!(w.on.as_str(), "time" | "session") && w.held.is_none() && !w.came && w.next.is_some())
        })
    }

    pub(crate) fn has_active_wait_shimmer(&self) -> bool {
        if self.list_view() || self.needs_first_run_card() {
            return false;
        }
        let lever_wait = self
            .thread()
            .is_some_and(|thread| self.waits_of(thread).into_iter().any(|w| w.held.is_none() && !w.came));
        let command_wait = self
            .working_turn()
            .is_some_and(|turn| !turn.waiting_commands().is_empty());
        lever_wait || command_wait || self.command_runs_on()
    }

    pub(crate) fn has_active_turn_shimmer(&self, collapsed_live_footers: &std::collections::HashSet<u64>) -> bool {
        if self.list_view() || self.needs_first_run_card() {
            return false;
        }
        self.turns.iter().any(|turn| {
            let footer_open = !collapsed_live_footers.contains(&turn.turn);
            if matches!(turn.state, TurnState::Working) {
                if turn.is_background_compaction() {
                    return true;
                }
                if !turn.has_waiting_ask()
                    && !turn.sending_answer()
                    && footer_open
                    && turn.live_footer().is_some_and(|footer| footer.has_rows())
                {
                    return true;
                }
            }
            let live_compaction_in_hidden_or_blocked_footer = matches!(turn.state, TurnState::Working)
                && !turn.is_background_compaction()
                && (!footer_open || turn.has_waiting_ask() || turn.sending_answer());
            !live_compaction_in_hidden_or_blocked_footer
                && turn
                    .compactions
                    .iter()
                    .any(|c| matches!(c.state, crowbar_protocol::lever::CompactionState::InProgress))
        })
    }

    pub(crate) fn has_subagent_shimmer(&self, id: &str) -> bool {
        self.find_subagent(id).is_some_and(|(turn, sub)| {
            turn.open_requests_of(id).next().is_none() && sub.live_footer(turn).is_some_and(|footer| footer.has_rows())
        })
    }

    fn child_work(&self, owner: Option<&str>) -> bool {
        owner.is_some_and(|owner| {
            let attachments = Attachments::of(&self.threads);
            self.threads
                .iter()
                .any(|child| (child.working || child.waiting) && attachments.is_under(child, owner))
        })
    }

    pub(crate) fn attached_work(&self) -> bool {
        self.has_active_attached_task() || self.child_work(self.thread())
    }

    pub(crate) fn can_stop_parent(&self, parent: &Self) -> bool {
        self.connected
            && !self.list_view()
            && !self.loading()
            && self.beside_parent().is_some_and(|id| Some(id) == parent.thread())
            && (parent.working()
                || parent.waiting()
                || parent.has_active_attached_task()
                || self.child_work(parent.thread()))
    }

    pub(crate) fn turn_to_stop(&self) -> Option<u64> {
        self.current_turn().filter(|_| !self.attached_work())
    }

    pub(crate) fn stopping(&self, threads: &std::collections::HashSet<String>) -> bool {
        self.thread().is_some_and(|id| threads.contains(id)) && (self.working() || self.waiting())
    }

    pub(crate) fn can_stop_listed(&self, id: &str) -> bool {
        self.connected
            && self.threads.iter().any(|t| {
                t.thread == id && !t.archived && (t.working || t.waiting || t.queued || self.child_work(Some(id)))
            })
    }

    pub(crate) fn can_stop(&self) -> bool {
        self.connected && (self.working() || self.waiting() || self.attached_work())
    }

    /// The drawer must ask where Models come from before sending anything:
    /// Lever is connected with a harness, no Model source has been chosen yet,
    /// and there are no existing threads to read.
    pub(crate) fn needs_model_choice(&self) -> bool {
        !self.destination_chosen()
            && self.connected
            && !self.no_harness
            && !self.models_chosen
            && self.turns.is_empty()
            && self.threads.is_empty()
    }

    /// First-run card: either no harness is ready (`needs_model_choice`) or no
    /// harness instance is switched on (`no_harness`) with no threads yet.
    pub(crate) fn needs_first_run_card(&self) -> bool {
        !self.destination_chosen() && self.turns.is_empty() && self.new_thread_needs_setup()
    }

    pub(crate) fn new_thread_needs_setup(&self) -> bool {
        self.connected && self.threads.is_empty() && (self.no_harness || !self.models_chosen)
    }

    pub(crate) fn setup_progress(&self) -> Option<&'static str> {
        (self.new_thread_needs_setup() && self.instances.checking_sign_in()).then_some("Checking sign-in…")
    }

    pub(crate) fn new_thread_instance_unusable(&self) -> Option<InstanceUnusable> {
        let target = self.inherited_instance(None)?;
        self.target_problem(target, || {
            self.cwd().is_none() && self.offer_models(target).is_some_and(|models| !models.is_empty())
        })
    }

    fn target_problem(&self, target: &str, has_models: impl FnOnce() -> bool) -> Option<InstanceUnusable> {
        if self.instances.unknown(target) {
            return Some(InstanceUnusable::SignInUnknown {
                name: self.enabled_harness_name(target).unwrap_or(target).to_owned(),
            });
        }
        if self.instances.checking(target) {
            return (!has_models()).then(|| InstanceUnusable::CheckingSignIn {
                name: self.enabled_harness_name(target).unwrap_or(target).to_owned(),
            });
        }
        let instance = self.instances.iter().find(|i| i.config.id == target)?;
        InstanceUnusable::for_harness(instance, has_models)
    }

    /// Enabled harness instances in Lever's configured order.
    pub(crate) fn enabled_instances(&self) -> Vec<&HarnessInstanceStatus> {
        self.instances.iter().filter(|i| i.config.enabled).collect()
    }

    fn current_record_index(&self) -> Option<usize> {
        match self.thread_instance.current_turn {
            Some(number) => self.turns.iter().rposition(|turn| turn.turn == number),
            None => self.turns.len().checked_sub(1),
        }
    }

    fn current_record(&self) -> Option<&Turn> {
        self.turns.get(self.current_record_index()?)
    }

    pub(crate) fn retry_turn(&self) -> Option<&Turn> {
        self.current_record()
            .filter(|turn| !turn.from_harness && turn.retry.is_some())
    }

    pub(crate) fn retry_offer(&self, turn: u64) -> Option<&RetryOffer> {
        self.retry_turn().filter(|offered| offered.turn == turn)?.retry.as_ref()
    }

    pub(crate) fn queue_waits_for_person(&self) -> bool {
        self.current_turn().is_none()
            && (self.waits_for_retry()
                || self
                    .current_record()
                    .is_some_and(|turn| turn.state == TurnState::Interrupted))
    }

    fn waits_for_retry(&self) -> bool {
        self.retry_turn()
            .is_some_and(|turn| turn.failure.as_ref().is_some_and(TurnFailure::stops_queue))
    }

    pub(crate) fn result_waits_behind(&self, turn: u64) -> bool {
        self.retry_offer(turn).is_some() && self.waits_for_retry() && self.tasks().any(TaskSummary::result_waits)
    }

    fn unusable(&self, instance: &HarnessInstanceStatus) -> Option<InstanceUnusable> {
        InstanceUnusable::for_harness(instance, || {
            self.offer_models(&instance.config.id)
                .is_some_and(|models| !models.is_empty())
        })
    }

    fn signs_in(&self, instance: &HarnessInstanceStatus) -> bool {
        matches!(self.unusable(instance), Some(InstanceUnusable::NotSignedIn { .. }))
            && instance.config.kind.offers_signin()
    }

    pub(crate) fn active_needs_sign_in(&self) -> Option<&HarnessInstanceStatus> {
        let active = self.active_instance()?;
        self.instances
            .iter()
            .find(|instance| instance.config.id == active && self.signs_in(instance))
            .filter(|_| matches!(self.instance_unusable(), Some(InstanceUnusable::NotSignedIn { .. })))
    }

    pub(crate) fn offered_sign_in(&self) -> Option<&HarnessInstanceStatus> {
        self.active_needs_sign_in().or_else(|| {
            self.no_harness_signed_in()
                .filter(|_| self.connected && self.thread.is_none())
        })
    }

    pub(crate) fn no_harness_signed_in(&self) -> Option<&HarnessInstanceStatus> {
        let enabled = self.enabled_instances();
        if self.instances.checking_sign_in() || enabled.iter().any(|instance| self.unusable(instance).is_none()) {
            return None;
        }
        let signed_out = || enabled.iter().filter(|instance| self.signs_in(instance));
        let active = self.active_instance();
        signed_out()
            .find(|instance| Some(instance.config.id.as_str()) == active)
            .or(signed_out().next())
            .copied()
    }

    pub(crate) fn sign_in_unknown(&self) -> bool {
        !self.instances.sign_in.unknown.is_empty()
            && !self.instances.sign_in.ready
            && !self.instances.checking_sign_in()
            && !self.enabled_instances().iter().any(|i| self.unusable(i).is_none())
    }

    pub(crate) fn can_sign_in_to(&self, id: &str) -> bool {
        self.instances
            .iter()
            .any(|i| i.config.id == id && i.config.enabled && i.config.kind.offers_signin())
    }

    pub(crate) fn sign_in_instance(&self) -> Option<&str> {
        let id = self.last_pick_instance()?;
        self.instances
            .iter()
            .find(|i| i.config.id == id && i.config.enabled && i.config.kind.offers_signin())
            .map(|i| i.config.id.as_str())
    }

    pub(crate) fn free_models_instance(&self, id: &str) -> Option<&HarnessInstanceStatus> {
        self.instances
            .iter()
            .find(|i| i.config.id == id && i.config.enabled && i.config.kind.supports_free_hosted_models())
    }

    pub(crate) fn active_free_models_instance(&self) -> Option<&HarnessInstanceStatus> {
        self.free_models_instance(self.last_pick_instance()?)
    }

    /// Why the active thread's or new thread's target harness instance cannot send right now.
    pub(crate) fn instance_unusable(&self) -> Option<InstanceUnusable> {
        if !self.connected {
            return None;
        }
        if self.no_harness {
            return Some(if self.settings_error.is_some() {
                InstanceUnusable::SettingsFile
            } else {
                InstanceUnusable::NoInstanceOn
            });
        }
        let target_id = self.active_instance()?;
        if self.instances.unknown(target_id)
            && self.thread.is_some()
            && self.current_turn().is_some()
            && self.active_offer_loaded_before()
            && self.steering()
            && !self.has_pending_follow_up()
        {
            return None;
        }
        if self.instances.checking(target_id)
            || self.instances.unknown(target_id)
            || self.instances.iter().any(|i| i.config.id == target_id)
        {
            return self.target_problem(target_id, || {
                self.confirmed_hidden_model().is_some()
                    || self.offer_models(target_id).is_some_and(|models| !models.is_empty())
                    || self.new_thread.project.is_some() && !self.offer_known
            });
        }
        if (self.thread.is_some()
            || self.destination_chosen()
                && (self.pending_instance.is_some()
                    || self.draft_project().is_some_and(|p| p.start.instance.is_some())))
            && self.instances.known()
        {
            let name = self
                .thread_harness_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(target_id)
                .to_string();
            return Some(InstanceUnusable::Removed { name });
        }
        None
    }

    pub(crate) fn fixed_harness_problem(&self) -> Option<InstanceUnusable> {
        if self.beside_a_parent() || self.task_parent().is_some() {
            self.instance_unusable()
        } else {
            None
        }
    }

    /// Whether at least one enabled harness instance other than the active target exists.
    pub(crate) fn has_other_enabled_instance(&self) -> bool {
        let active = self.active_instance();
        self.instances
            .iter()
            .any(|i| i.config.enabled && Some(i.config.id.as_str()) != active)
    }

    /// Whether the active target instance is enabled (or instances are not yet known).
    pub(crate) fn active_instance_enabled(&self) -> bool {
        if !self.instances.known() {
            return true;
        }
        let Some(active) = self.active_instance() else {
            return !self.no_harness;
        };
        self.instances
            .iter()
            .any(|i| i.config.id == active && i.config.enabled && i.state != InstanceState::Off)
    }

    pub(crate) fn cancels_pending_move(&self, target: &str) -> bool {
        self.pending_move()
            .is_some_and(|pending| pending.from_instance == target || self.session_instance() == Some(target))
    }

    pub(crate) fn mode_after_move(&self, target: &str) -> Option<&str> {
        use crowbar_protocol::lever::{AccessMode, CHOOSE_ACCESS, CONFIGURED_ACCESS};

        let pending = self.pending_move();
        let original = pending.and_then(|pm| pm.pre_pending_mode.as_deref());
        if self.cancels_pending_move(target) {
            return original.or(self.mode.as_deref());
        }
        let current = self.thread_instance();
        if pending.is_none() && current == Some(target) {
            return self.mode.as_deref();
        }
        let configured = self.configured_access(Some(target));
        let mode = if pending.is_some_and(|pm| pm.mode_changed_to.is_some()) {
            original.or(self.mode.as_deref())?
        } else {
            self.mode.as_deref()?
        };
        if crowbar_protocol::lever::is_auto_mode(mode) {
            return Some(
                self.offer_modes(target)?
                    .iter()
                    .find(|item| crowbar_protocol::lever::is_auto_mode(&item.id))
                    .map_or(CHOOSE_ACCESS, |item| item.id.as_str()),
            );
        }
        if current.is_some_and(|id| id != target) && (configured || self.configured_access(current)) {
            return Some(CHOOSE_ACCESS);
        }
        let access = AccessMode::parse(mode).is_some();
        if configured {
            return Some(if access { mode } else { CHOOSE_ACCESS });
        }
        if matches!(mode, CHOOSE_ACCESS | CONFIGURED_ACCESS) || access {
            return Some(CHOOSE_ACCESS);
        }
        if mode == "ask-first" {
            return Some(mode);
        }
        let modes = self.offer_modes(target)?;
        Some(if modes.iter().any(|m| m.id == mode) {
            mode
        } else {
            "ask-first"
        })
    }

    pub(super) fn set_session_instance(&mut self, session_instance: String) -> bool {
        if self.thread_instance.session.as_deref() == Some(session_instance.as_str()) {
            return false;
        }
        self.thread_instance.session = Some(session_instance);
        true
    }

    pub(super) fn apply_pending_move_update(&mut self, next_pending: Option<PendingMoveWire>) -> bool {
        let mut changed = false;
        if let Some(ref pm) = next_pending
            && self.thread_instance.session.is_none()
        {
            self.thread_instance.session = Some(pm.from_instance.clone());
            changed = true;
        }
        if self.thread_instance.pending_move != next_pending {
            self.thread_instance.pending_move = next_pending;
            changed = true;
        }
        changed
    }

    pub(super) fn apply_thread_moved(&mut self, moved: ThreadMoveWire) -> bool {
        let mut changed = false;
        let latest_turn = self.thread_instance.moves.iter().map(|m| m.turn).max().unwrap_or(0);
        if !moved.failed && moved.turn >= latest_turn {
            if self
                .thread_instance
                .pending_move
                .as_ref()
                .is_some_and(|p| p.to_instance == moved.to_instance)
            {
                self.thread_instance.pending_move = None;
                changed = true;
            }
            if self.thread_instance.session.as_deref() != Some(moved.to_instance.as_str()) {
                self.thread_instance.session = Some(moved.to_instance.clone());
                changed = true;
            }
        }
        if let Some(existing) = self.thread_instance.moves.iter_mut().find(|m| m.turn == moved.turn) {
            if *existing != moved {
                *existing = moved;
                changed = true;
            }
        } else {
            self.thread_instance.moves.push(moved);
            self.thread_instance.moves.sort_by_key(|m| m.turn);
            changed = true;
        }
        changed
    }

    /// Whether the message box sends now. While a turn works, Lever takes
    /// the message into it where the harness can, and otherwise has it wait.
    pub(crate) fn can_send(&self) -> bool {
        self.connected
            && !self.sending()
            && !self.loading
            && !self.no_harness
            && !self.needs_model_choice()
            && self.instance_unusable().is_none()
    }

    /// Restores a saved unsent new-thread draft's harness instance and Model selection.
    pub(crate) fn restore_new_thread_pick(
        &mut self,
        instance: Option<&str>,
        inherited_instance: bool,
        model: Option<&str>,
        mode: Option<String>,
        effort: Option<String>,
        switches: Switches,
    ) {
        if self.thread.is_some() {
            return;
        }
        if inherited_instance {
            self.new_thread.offline_instance = instance.map(str::to_owned);
        } else if let Some(instance) = instance {
            self.select_draft_instance(instance, None);
        }
        self.pending_model = model.map(str::to_owned);
        self.pending_mode = mode;
        self.pending_effort = effort;
        self.new_thread.switches = switches;
    }

    pub(crate) fn mode_options_available(&self) -> bool {
        self.options_ready()
            && self
                .task_parent()
                .is_none_or(|parent| !parent.access.limited() && self.instance_unusable().is_none())
    }

    pub(crate) fn mode_locked(&self) -> bool {
        self.selection_busy() || !self.mode_options_available()
    }

    pub(crate) fn pick_mode(&mut self, mode: &str) -> ModePick {
        if self.mode_locked()
            || !self.permits_mode(mode)
            || crowbar_protocol::lever::is_auto_mode(mode) && self.auto_unavailable().is_some()
            || (self.task_parent().is_some() || self.access_problem().is_some()) && !self.picker_modes().contains(&mode)
        {
            return ModePick::Refused;
        }
        match &self.thread {
            Some(thread) => ModePick::SetThread {
                thread: thread.clone(),
                mode: mode.to_string(),
            },
            None => {
                self.pending_mode = Some(mode.to_string());
                ModePick::Pending
            }
        }
    }

    /// The person picked a Model from a specific enabled harness instance.
    pub(crate) fn pick_instance_model(&mut self, instance: &str, model: &str) -> SettingPick {
        if self.settings_locked() {
            return SettingPick::Refused;
        }
        if let Some(thread) = &self.thread {
            return SettingPick::SetThread {
                thread: thread.clone(),
                instance: Some(instance.to_string()),
                value: model.to_string(),
            };
        }
        self.select_draft_instance(instance, Some(model));
        SettingPick::Pending
    }

    fn select_draft_instance(&mut self, instance: &str, model: Option<&str>) {
        let switched = self.active_instance() != Some(instance);
        self.pending_instance = Some(instance.to_string());
        if switched {
            self.pending_mode = None;
            self.on_instance_switch();
        }
        self.apply_draft_offer(instance, model, switched, self.destination_chosen());
    }

    fn on_instance_switch(&mut self) {
        self.missing_model = None;
        if self.instances.known() {
            self.free_hosted_models = self
                .active_free_models_instance()
                .is_some_and(|i| i.config.free_hosted_models);
        }
    }

    fn reset_catalog_for_instance_switch(&mut self, prev_active: Option<String>) {
        let Some(next) = self.active_instance().map(str::to_owned) else {
            return;
        };
        let switched = prev_active.is_some_and(|prev| prev != next);
        if switched {
            if !self.destination_chosen() {
                self.pending_mode = None;
            }
            self.on_instance_switch();
        }
        self.refresh_instance_catalog(&next, switched);
    }

    /// Lever has probed Models, supports Model selection, and offers none.
    pub(crate) fn no_models_available(&self) -> bool {
        self.connected
            && !self.no_harness
            && self.instance_unusable().is_none()
            && self.offer_known
            && !self.offer_unsupported
            && self.models.is_empty()
            && self.confirmed_hidden_model().is_none()
    }

    pub(crate) fn current_turn(&self) -> Option<u64> {
        self.active_turn.or_else(|| self.working_turn().map(|turn| turn.turn))
    }

    pub(crate) fn working_turn(&self) -> Option<&Turn> {
        Turn::working_in(&self.turns)
    }

    pub(crate) fn has_pending_follow_up(&self) -> bool {
        use super::types::QueuedState;
        self.turns
            .iter()
            .any(|t| t.queued.iter().any(|q| q.state == QueuedState::Queued))
    }

    pub(crate) fn queues_follow_up(&self) -> bool {
        (self.current_turn().is_some() && self.offer_known() && !self.steering()) || self.has_pending_follow_up()
    }

    /// A request (or inline Share request) of the drawer's thread waits for the person.
    pub(crate) fn waiting(&self) -> bool {
        self.turns.iter().any(|t| {
            t.requests.iter().any(|r| {
                matches!(
                    request_view(&t.state, r),
                    RequestView::Waiting | RequestView::Sending(_)
                )
            }) || t.share_requests.iter().any(|r| {
                matches!(
                    share_request_view(&t.state, r),
                    RequestView::Waiting | RequestView::Sending(_)
                )
            })
        })
    }

    /// Whether any thread currently holds a live Allowance in Fulcrum
    /// (excluding turn-scoped `once` use shares).
    pub(crate) fn any_allowance_active(&self) -> bool {
        self.active_allowances.iter().any(|a| !a.turn_only)
    }

    /// Whether any thread's Agent pointer is currently at work in a window.
    pub(crate) fn any_window_in_use(&self) -> bool {
        !self.active_uses.is_empty()
    }

    /// Whether any thread currently has an open capture stream watching a
    /// window or display.
    pub(crate) fn any_capture_stream_active(&self) -> bool {
        !self.active_streams.is_empty()
    }

    /// The mark from the threads' turns and requests alone, before
    /// `refresh_mark` lays a window in use, a capture stream, or an Allowance
    /// over it: `Waiting` while Fulcrum holds an ask or any thread's request
    /// waits for the person, `Working` while any thread works, and otherwise
    /// the mark of the drawer's own thread.
    fn work_mark(&self) -> Mark {
        // Fulcrum-held asks wait on the user regardless of Lever state.
        if !self.ask_threads.is_empty() {
            return Mark::Waiting;
        }
        if self.watching {
            if !self.waiting_threads.is_empty() {
                Mark::Waiting
            } else if !self.working_threads.is_empty() {
                Mark::Working
            } else if self.thread_mark == Mark::Done {
                Mark::Done
            } else {
                Mark::Idle
            }
        } else if self.connected && self.list_received > 0 {
            if self.threads.iter().any(|t| t.waiting) {
                Mark::Waiting
            } else if self.threads.iter().any(|t| t.working) {
                Mark::Working
            } else {
                self.thread_mark
            }
        } else if self.connected && self.waiting() {
            Mark::Waiting
        } else {
            self.thread_mark
        }
    }

    /// The active thread's `delegate_targets` lookup key (or draft folder,
    /// harness and mode when starting a new thread).
    pub(crate) fn delegate_targets_key(&self) -> DelegateTargetsKey {
        let cwd = self.cwd.source.clone().or_else(|| self.cwd().map(str::to_owned));
        DelegateTargetsKey {
            thread: self.thread.clone(),
            project: self.draft_project().map(|project| project.id.clone()),
            cwd,
            parent_instance: self.active_instance().map(str::to_owned),
            parent_mode: self.shown_mode(),
        }
    }

    /// Whether the cached `delegate_targets` match the current thread/draft context.
    pub(crate) fn delegate_targets_known(&self) -> bool {
        self.instances
            .delegate_targets_for(&self.delegate_targets_key())
            .is_some()
    }

    /// Error returned by `delegate_targets` for the current thread/draft context, if any.
    pub(crate) fn delegate_targets_error(&self) -> Option<&str> {
        self.instances.delegate_targets_error_for(&self.delegate_targets_key())
    }

    pub(crate) fn delegate_parent_mode(&self) -> &str {
        &self.instances.delegate_targets.parent_mode
    }

    pub(crate) fn saved_delegates(&self) -> Option<&crowbar_protocol::lever::SavedDelegates> {
        self.delegate_targets_known()
            .then_some(self.instances.delegate_targets.saved.as_deref())
            .flatten()
    }

    pub(crate) fn delegate_capacity(&self) -> Option<crowbar_protocol::lever::DelegateCapacity> {
        self.delegate_targets_known()
            .then_some(self.instances.delegate_targets.capacity)
            .flatten()
    }

    /// Cached `delegate_targets` for the current thread/draft context, if loaded.
    pub(crate) fn delegate_targets(&self) -> &[DelegateTarget] {
        self.instances
            .delegate_targets_for(&self.delegate_targets_key())
            .unwrap_or(&[])
    }

    /// Invalidates cached `delegate_targets` so the next `@` menu re-fetches from Lever.
    pub(crate) fn invalidate_delegate_targets(&mut self) {
        self.instances.clear_delegate_targets();
    }

    /// Whether the bar mark and fullscreen overlay should show the `Stop`
    /// control: whenever the Agent is actively using a window, working on a
    /// turn (even while `Looking` is shown on top for an active capture
    /// stream), or waiting on a request.
    pub(crate) fn mark_shows_stop(&self) -> bool {
        super::types::mark_shows_stop(self.work_mark()) || self.connected && self.any_window_in_use()
    }

    pub(crate) fn has_held_decisions(&self) -> bool {
        self.connected && self.threads.iter().any(|row| row.held_decisions().next().is_some())
    }

    fn refresh_mark(&mut self) {
        self.mark = match self.work_mark() {
            Mark::Waiting => Mark::Waiting,
            _ if self.connected && self.any_window_in_use() => Mark::Using,
            _ if self.connected && self.any_capture_stream_active() => Mark::Looking,
            Mark::Idle | Mark::Working | Mark::Looking if self.has_held_decisions() => Mark::Waiting,
            Mark::Working => Mark::Working,
            Mark::Idle | Mark::Done | Mark::Looking if self.connected && self.any_allowance_active() => Mark::Looking,
            other => other,
        };
    }

    fn no_harness_refusal(&self) -> String {
        match self.harness_settings_error() {
            Some(problem) => format!("{problem}. Open Lever Settings for details."),
            None => "Draft not sent. Turn on a harness in Lever Settings.".into(),
        }
    }

    fn update_harness_availability(&mut self, no_harness: bool, settings_error: Option<String>) {
        if self.no_harness
            && (!no_harness || self.settings_error.is_some() != settings_error.is_some())
            && self.error == Some(self.no_harness_refusal())
        {
            self.error = self.draft_folder_error().map(str::to_owned);
        }
        self.no_harness = no_harness;
        self.settings_error = settings_error;
    }

    /// Takes Lever's status: its version, whether a harness has started, the
    /// enabled harness instances, the free hosted Models, whether Models were
    /// chosen, the new-thread defaults, the default mode, and any settings
    /// error. Returns whether what the drawer shows changed.
    fn apply_status(&mut self, mut status: StatusInfo) -> bool {
        if status.default_mode.is_none() && status.new_thread.mode.is_none() {
            status.new_thread.mode.clone_from(&self.new_thread.settings.mode);
        }
        let prev_active = self.active_instance().map(str::to_string);
        let no_harness = status.harnesses.is_empty();
        let lever_version = Some(status.lever_version);
        let free_changed = !self.instances.known() && self.free_hosted_models != status.free_hosted_models;
        let mut changed = self.lever_version != lever_version
            || self.harness_started != status.harness_started
            || self.harnesses != status.harnesses
            || free_changed
            || self.models_chosen != status.models_chosen
            || self.no_harness != no_harness
            || self.new_thread.settings != status.new_thread
            || self.settings_error != status.settings_error
            || (status.default_mode.is_some() && self.default_mode != status.default_mode);
        let harness_came_up =
            !self.harness_started && status.harness_started && self.models.is_empty() && !self.modes_loading();
        self.lever_version = lever_version;
        self.harness_started = status.harness_started;
        self.harnesses = status.harnesses;
        self.enabled_instance_ids = status.harness_ids;
        changed |= self.instances.update_sign_in(status.sign_in);
        self.models_chosen = status.models_chosen;
        self.update_harness_availability(no_harness, status.settings_error);
        changed |= self.apply_new_thread_defaults(&status.new_thread, &status.last_pick, status.default_mode);
        self.reset_catalog_for_instance_switch(prev_active);
        if free_changed || harness_came_up {
            self.offer_known = false;
            self.modes_error = None;
            if free_changed {
                self.free_hosted_models = status.free_hosted_models;
                self.efforts.clear();
            }
            self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
        }
        if self.no_harness {
            self.error = None;
        }
        changed
    }

    fn apply_resumed(&mut self, resumed: ResumedThread, drawer_up: bool) {
        self.loading = false;
        self.title = if resumed.title.is_empty() {
            None
        } else {
            Some(resumed.title)
        };
        if self.thread.as_deref() != Some(resumed.thread.as_str()) {
            self.thread_commands = None;
        }
        let prev_active = self.active_instance().map(str::to_string);
        self.thread = Some(resumed.thread);
        self.set_cwd((!resumed.cwd.is_empty()).then_some(resumed.cwd));
        self.thread_instance = ThreadInstanceState {
            access_source: resumed.access_source,
            current_turn: resumed.current_turn,
            needs_history: resumed.needs_history,
            suggestion: resumed.suggestion,
            awaiting_history: false,
            parent: resumed.parent,
            side: resumed.side,
            side_draft: None,
            earlier_tasks: resumed.earlier_tasks,
            reached_start: false,
            target: resumed.instance,
            session: resumed.session_instance,
            pending_move: resumed.pending_move,
            moves: resumed.moves,
            switches: resumed.switches,
        };
        self.thread_harness_name = resumed.harness_name;
        self.reset_catalog_for_instance_switch(prev_active);
        self.model = resumed.model;
        self.effort = resumed.effort;
        self.mode = resumed.mode;
        self.pending_mode = None;
        self.pending_model = None;
        self.pending_effort = None;
        self.new_thread.switches.clear();
        self.turns = resumed.turns;
        self.active_turn = self.working_turn().map(|turn| turn.turn);
        let was_working = self.thread_mark == Mark::Working || self.recovering_work();
        self.working_before_disconnect = None;
        let next_mark = if resumed.working || self.active_turn.is_some() || self.subagent_working() {
            Mark::Working
        } else {
            match self.current_record().map(|t| &t.state) {
                Some(TurnState::Done) if was_working => Mark::Done,
                Some(TurnState::Stopped | TurnState::Failed(_) | TurnState::Interrupted)
                    if was_working && !drawer_up =>
                {
                    Mark::Done
                }
                _ if was_working => Mark::Idle,
                _ => self.thread_mark,
            }
        };
        self.thread_mark = next_mark;
    }

    fn clear_thread(&mut self) {
        self.waits.refusal = None;
        self.thread = None;
        self.title = None;
        self.set_cwd(None);
        self.thread_instance.clear();
        self.thread_harness_name = None;
        self.model = None;
        self.effort = None;
        self.mode = None;
        self.active_turn = None;
        self.turns.clear();
        self.thread_commands = None;
        self.thread_mark = Mark::Idle;
    }

    pub(crate) fn select_thread(&mut self, thread: Option<String>) {
        let prev_active = self.active_instance().map(str::to_string);
        self.clear_thread();
        self.thread = thread;
        self.pending_instance = None;
        self.pending_mode = None;
        self.pending_model = None;
        self.pending_effort = None;
        self.new_thread.switches.clear();
        self.working_before_disconnect = None;
        if self.thread.is_none() {
            self.reset_catalog_for_instance_switch(prev_active);
        }
        self.refresh_mark();
        self.error = None;
        self.missing_model = None;
        self.loading = self.thread.is_some();
        self.thread_instance.awaiting_history = self.loading;
        self.list_view = false;
    }

    pub(crate) fn listed(&self, searching: bool) -> impl Iterator<Item = &ThreadSummary> {
        let visible = self
            .threads
            .iter()
            .filter(move |t| !t.archived && (searching || t.side.as_ref().is_none_or(|s| s.independent)));
        let attachments = Attachments::of(&self.threads);
        let mut seen = std::collections::HashSet::new();
        visible.filter_map(move |thread| {
            let row = if searching {
                thread
            } else {
                attachments.originating(thread)
            };
            seen.insert(row.thread.as_str()).then_some(row)
        })
    }

    /// Summoning the drawer acknowledges a finished turn's `Done` mark.
    pub(crate) fn on_drawer_opened(&mut self) -> bool {
        self.acknowledge_done()
    }

    /// Putting the drawer away clears `Done` (already seen in the drawer),
    /// while leaving `Working` and `Waiting` so the mark tracks what goes on
    /// behind it.
    pub(crate) fn on_drawer_closed(&mut self) -> bool {
        self.acknowledge_done()
    }

    pub(super) fn acknowledge_done(&mut self) -> bool {
        let before = self.mark;
        if self.thread_mark == Mark::Done {
            self.thread_mark = Mark::Idle;
        }
        self.refresh_mark();
        self.mark != before
    }

    pub(crate) fn list_view(&self) -> bool {
        self.list_view
    }

    pub(crate) fn loading(&self) -> bool {
        self.loading
    }

    pub(crate) fn needs_history(&self, link: &crowbar_protocol::lever::HistoryLink) -> bool {
        self.thread_instance.needs_history
            && self.thread() == Some(&link.thread)
            && link.point.is_none()
            && self.threads.iter().any(|row| link.matches(row))
    }

    pub(crate) fn sending(&self) -> bool {
        self.sends_from(self.thread())
    }

    pub(crate) fn sends_from(&self, thread: Option<&str>) -> bool {
        self.sending.waits_from(thread)
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.loading
    }

    pub(crate) fn may_leave(&self) -> bool {
        !self.loading || self.thread_instance.awaiting_history || self.sends_unanswered()
    }

    pub(crate) fn decision_waits(&self, link: &crowbar_protocol::lever::DecisionLink) -> bool {
        if let Some(request) = link.request() {
            return self.request_waits(&request);
        }
        link.target.group().is_some()
            && self.threads.iter().any(|row| {
                row.thread == link.thread
                    && !row.archived
                    && row.closing.is_none()
                    && (row.result_on_hold && link.target.held()
                        || row.waiting && (!self.watching || self.waiting_threads.contains(&link.thread)))
                    && row.decisions.iter().any(|decision| decision.link == *link)
            })
    }

    pub(crate) fn request_waits(&self, link: &crowbar_protocol::lever::RequestLink) -> bool {
        (!self.watching || self.waiting_threads.contains(&link.thread))
            && self.threads.iter().any(|row| {
                !row.archived
                    && row.thread == link.thread
                    && row.closing.is_none()
                    && row.waiting
                    && row.pending.iter().any(|request| request.link == *link)
            })
    }

    pub(crate) fn working_threads(&self) -> &[String] {
        &self.working_threads
    }

    pub(crate) fn watching(&self) -> bool {
        self.watching
    }

    pub(crate) fn waiting_threads(&self) -> &[String] {
        &self.waiting_threads
    }

    pub(crate) fn threads(&self) -> &[ThreadSummary] {
        &self.threads
    }

    pub(crate) fn open_thread_summary(&self) -> Option<&ThreadSummary> {
        if self.list_view() {
            return None;
        }
        let id = self.thread()?;
        self.threads().iter().find(|thread| thread.thread == id)
    }

    pub(crate) fn working_copy(&self) -> Option<&crowbar_protocol::lever::ThreadCopy> {
        let row = if let Some(source) = self.side_draft().filter(|_| !self.list_view()) {
            self.threads()
                .iter()
                .find(|row| row.thread == source.thread && row.cwd == source.cwd)?
        } else {
            self.open_thread_summary()?
        };
        row.copy.as_deref()
    }

    pub(crate) fn copy_removed(&self) -> bool {
        self.working_copy().is_some_and(|copy| copy.copy_removed)
    }

    pub(crate) fn movable_thread(&self) -> Option<&ThreadSummary> {
        self.open_thread_summary().filter(|thread| {
            !thread.archived && thread.project_choices.is_empty() && thread.parent.is_none() && thread.side.is_none()
        })
    }

    pub(crate) fn open_thread_project(&self) -> Option<&str> {
        if self.list_view() {
            return None;
        }
        match &self.cwd.choice {
            FolderChoice::Sent(project) => project.as_deref(),
            _ => self.open_thread_summary()?.project.as_deref(),
        }
    }

    pub(crate) fn awaiting_thread_summary(&self) -> bool {
        matches!(self.cwd.choice, FolderChoice::Sent(_))
    }

    pub(crate) fn list_revision(&self) -> u64 {
        self.list_received
    }

    pub(crate) fn thread(&self) -> Option<&str> {
        self.thread.as_deref()
    }

    pub(crate) fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub(crate) fn draft_problem(&self) -> Option<String> {
        if self.in_side() || !self.destination_chosen() {
            return None;
        }
        if self.draft_project().is_some()
            && let Some(reason) = self.instance_unusable()
        {
            if matches!(
                reason,
                InstanceUnusable::CheckingSignIn { .. } | InstanceUnusable::SignInUnknown { .. }
            ) {
                return Some(reason.placeholder(false));
            }
            if self.no_harness {
                return Some(self.no_harness_refusal());
            }
            return Some(format!(
                "{}. Choose another harness or check Project settings.",
                reason.chip_label()
            ));
        }
        if !self.offer_known || self.awaiting_instance_access() {
            return None;
        }
        if let Some(model) = self.new_thread_model()
            && (self.offer_unsupported
                || !self.models.iter().any(|m| m.id == model) && self.confirmed_hidden_model() != Some(model.as_str()))
        {
            return Some(format!(
                "Model {model} is unavailable in this folder. Choose another Model or change the destination."
            ));
        }
        if let Some(reason) = self.access_problem() {
            return Some(reason.to_owned());
        }
        if let Some(mode) = self.draft_mode_pick().or_else(|| self.project_mode()) {
            if !self.picker_modes().contains(&mode) {
                return Some(format!(
                    "Mode {mode} is unavailable in this folder. Choose another mode or change the destination."
                ));
            }
            if self.pending_mode.is_none() && !self.project_mode_allowed(mode) {
                return Some(format!(
                    "The project’s {mode} mode would widen access. Choose a more restricted mode or reset it in Project settings."
                ));
            }
        }
        if let Some(effort) = self.new_thread_effort() {
            let Some(model) = self.shown_model() else {
                return Some(format!("Choose a Model in this folder to check {effort} effort."));
            };
            if self
                .efforts_for(&model)
                .is_some_and(|options| !options.iter().any(|option| option.id == effort))
            {
                return Some(format!(
                    "Model {model} does not offer {effort} effort in this folder. Choose another effort, Model or destination."
                ));
            }
        }
        None
    }

    pub(crate) fn refresh_project_label(&mut self, projects: &[ProjectSummary]) {
        if let Some(project) = &mut self.new_thread.project {
            project.refresh_label(projects);
        }
    }

    pub(crate) fn destination_chosen(&self) -> bool {
        self.cwd.choice == FolderChoice::Draft
    }

    pub(crate) fn choose_destination(&mut self, project: Option<ProjectSummary>) {
        let cwd = project.as_ref().map(|p| p.primary.clone());
        if self.cwd.path == cwd && self.draft_project() != project.as_ref() {
            self.forget_folder_catalog();
        }
        self.set_cwd(cwd);
        self.cwd.choice = FolderChoice::Draft;
        self.new_thread.project = project;
        self.on_instance_switch();
        self.error = None;
    }

    pub(crate) fn folder_choices_shown(&self) -> bool {
        self.offer_known() || self.modes_loading() || self.new_thread_model().is_some()
    }

    pub(crate) fn work_in(&mut self, folder: String, source: String) {
        if self.cwd.path.as_ref() != Some(&folder) {
            self.forget_folder_catalog();
            self.cwd.path = Some(folder);
        }
        self.cwd.source = Some(source);
    }

    pub(crate) fn catalog_scope(&self) -> CatalogScope {
        CatalogScope {
            cwd: self.cwd.path.clone(),
            epoch: self.catalog_epoch,
            hidden_project_model: self.hidden_project_model(),
        }
    }

    fn forget_changes(&mut self) {
        for turn in &mut self.turns {
            turn.changes = None;
        }
    }

    fn set_cwd(&mut self, cwd: Option<String>) {
        if self.cwd.path != cwd {
            if self.cwd.path.is_some() {
                self.forget_changes();
            }
            self.forget_folder_catalog();
        }
        self.new_thread.project = None;
        self.new_thread.offline_instance = None;
        self.cwd = WorkingFolder {
            path: cwd,
            ..Default::default()
        };
    }

    pub(crate) fn cwd(&self) -> Option<&str> {
        self.cwd.path.as_deref()
    }

    pub(crate) fn suggestion(&self) -> Option<&crowbar_protocol::lever::PromptSuggestion> {
        let hint = self.thread_instance.suggestion.as_ref()?;
        let last = self.current_record()?;
        (last.turn == hint.turn
            && matches!(last.state, TurnState::Done)
            && !last.from_task
            && !last.assignment
            && !last.from_wait
            && !last.from_harness
            && self
                .task_parent()
                .is_none_or(|parent| parent.independent && !parent.access.limited())
            && !self.in_side()
            && self.pending_move().is_none()
            && self.can_send()
            && !self.working()
            && !self.waiting()
            && !self
                .instances()
                .iter()
                .any(|i| Some(i.config.id.as_str()) == self.active_instance() && !i.config.prompt_suggestions))
        .then_some(hint)
    }

    pub(crate) fn turns(&self) -> &[Turn] {
        &self.turns
    }

    pub(crate) fn change_turns(&self) -> impl DoubleEndedIterator<Item = &Turn> {
        self.turns
            .iter()
            .filter(|t| t.state != TurnState::Working && t.changes.is_some())
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn wait_refusal(&self) -> Option<&str> {
        self.waits.refusal_for(self.thread()?)
    }

    pub(crate) fn configured(&self) -> bool {
        self.configured
    }

    pub(crate) fn connected(&self) -> bool {
        self.connected
    }

    pub(crate) fn harness_started(&self) -> bool {
        self.harness_started
    }

    pub(crate) fn harnesses(&self) -> &[String] {
        &self.harnesses
    }

    pub(crate) fn enabled_harness_name(&self, instance: &str) -> Option<&str> {
        let index = self.enabled_instance_ids.iter().position(|id| id == instance)?;
        self.harnesses.get(index).map(String::as_str).filter(|s| !s.is_empty())
    }

    pub(crate) fn side(&self) -> Option<&crowbar_protocol::lever::SideOrigin> {
        self.thread_instance.side.as_deref()
    }

    pub(crate) fn side_draft(&self) -> Option<&crowbar_protocol::lever::SideSource> {
        self.thread_instance.side_draft.as_deref()
    }

    pub(crate) fn promotion_source(&self) -> Option<&str> {
        self.task_parent()
            .filter(|p| !p.independent)
            .map(|p| p.task.as_str())
            .or_else(|| self.side().filter(|s| !s.independent).map(|s| s.thread.as_str()))
    }

    pub(crate) fn side_parent(&self) -> Option<&str> {
        self.side_draft()
            .map(|s| s.thread.as_str())
            .or_else(|| self.side().map(|s| s.thread.as_str()))
    }

    pub(crate) fn beside_parent(&self) -> Option<&str> {
        self.attached_parent().map(|p| p.thread.as_str()).or_else(|| {
            self.side_parent().filter(|id| {
                self.side().is_none_or(|s| !s.independent)
                    && (self.list_received == 0 || self.threads.iter().any(|t| &t.thread == id && !t.archived))
            })
        })
    }

    pub(crate) fn side_refusal(&self) -> &'static str {
        if self.copy_removed() {
            crowbar_protocol::lever::COPY_REMOVED
        } else {
            "Side needs an open conversation with a known folder, harness, Model and effort."
        }
    }

    pub(crate) fn side_source(&self) -> Option<crowbar_protocol::lever::SideSource> {
        let thread = self.thread()?;
        if !self.connected()
            || self.list_view()
            || self.is_busy()
            || self.task_parent().is_some()
            || self.in_side()
            || self.pending_move().is_some()
            || self.turns.is_empty()
        {
            return None;
        }
        let row = self.threads.iter().find(|t| {
            t.thread == thread
                && !t.archived
                && t.project_choices.is_empty()
                && !t.copy.as_ref().is_some_and(|c| c.copy_removed)
        })?;
        Some(crowbar_protocol::lever::SideSource {
            thread: thread.to_owned(),
            cwd: self.cwd()?.to_owned(),
            project: row.project.clone(),
            instance: self.thread_instance()?.to_owned(),
            model: self.model.clone().or_else(|| row.model.clone())?,
            effort: self.effort.clone().or_else(|| row.effort.clone())?,
        })
    }

    pub(crate) fn begin_side(&mut self, source: &crowbar_protocol::lever::SideSource) {
        self.set_cwd(Some(source.cwd.clone()));
        self.cwd.choice = FolderChoice::Draft;
        self.restore_new_thread_pick(
            Some(&source.instance),
            false,
            Some(&source.model),
            None,
            Some(source.effort.clone()),
            Switches::new(),
        );
        self.thread_instance.side_draft = Some(Box::new(source.clone()));
    }

    pub(crate) fn task_parent(&self) -> Option<&TaskParent> {
        self.thread_instance.parent.as_deref()
    }

    pub(crate) fn assignment_access_limit(&self) -> Option<String> {
        use crowbar_protocol::lever::TaskSystemCopy;

        let parent = self.task_parent().filter(|parent| parent.access.limited())?;
        let description = parent.access.description();
        Some(match parent.system_copy.as_deref() {
            Some(copy) if copy.ended => format!("{description} {}", TaskSystemCopy::FOLLOW_UP),
            Some(_) => TaskSystemCopy::SCOPE.into(),
            None => description.into(),
        })
    }

    pub(crate) fn mode_of(&self, thread: &str) -> Option<&str> {
        if self.thread.as_deref() == Some(thread) {
            return self.mode.as_deref();
        }
        let row = self.threads.iter().find(|row| row.thread == thread)?;
        row.mode.as_deref()
    }

    pub(crate) fn is_assignment(&self, turn: &Turn) -> bool {
        turn.assignment || turn.turn == 1 && self.task_parent().is_some()
    }

    pub(crate) fn visible_parent(&self) -> Option<&TaskParent> {
        self.task_parent().filter(|parent| {
            self.list_received == 0 || self.threads.iter().any(|t| t.thread == parent.thread && !t.archived)
        })
    }

    pub(crate) fn attached_parent(&self) -> Option<&TaskParent> {
        self.visible_parent().filter(|link| !link.independent)
    }

    pub(crate) fn earlier_tasks(&self) -> &[TaskSummary] {
        &self.thread_instance.earlier_tasks
    }

    pub(crate) fn earlier_before(&self) -> Option<u64> {
        let first = self.turns.first()?.turn;
        (first > 1 && !self.thread_instance.reached_start).then_some(first)
    }

    pub(crate) fn thread_instance(&self) -> Option<&str> {
        self.thread_instance.as_deref()
    }

    pub(crate) fn session_instance(&self) -> Option<&str> {
        self.thread_instance.session.as_deref()
    }

    pub(crate) fn thread_harness_name(&self) -> Option<&str> {
        self.thread_harness_name.as_deref()
    }

    pub(crate) fn pending_move(&self) -> Option<&PendingMoveWire> {
        self.thread_instance.pending_move.as_ref()
    }

    pub(crate) fn moves(&self) -> &[ThreadMoveWire] {
        &self.thread_instance.moves
    }

    pub(crate) fn instances(&self) -> &[HarnessInstanceStatus] {
        self.instances.as_slice()
    }

    #[cfg(test)]
    pub(crate) fn free_hosted_models(&self) -> bool {
        self.free_hosted_models
    }

    pub(crate) fn no_harness(&self) -> bool {
        self.no_harness
    }

    pub(crate) fn harness_settings_error(&self) -> Option<&'static str> {
        (self.no_harness && self.settings_error.is_some()).then(|| InstanceUnusable::SettingsFile.fixed_harness_hint())
    }

    pub(crate) fn accepts_attachments(&self, thread: &str) -> bool {
        if self.thread() == Some(thread) {
            self.thread_options_available() && !self.takes_text_only()
        } else {
            self.threads.iter().any(|t| t.thread == thread && t.parent.is_none())
        }
    }

    pub(crate) fn can_share(&self) -> bool {
        self.connected
            && !self.no_harness
            && !self.needs_model_choice()
            && self.instance_unusable().is_none()
            && self.thread_options_available()
            && !self.takes_text_only()
    }

    pub(crate) fn missing_model(&self) -> Option<&str> {
        self.missing_model.as_deref()
    }

    pub(crate) fn modes_error(&self) -> Option<&str> {
        self.modes_error.as_ref().map(|error| error.message.as_str())
    }

    fn draft_folder_error(&self) -> Option<&str> {
        if self.thread().is_some() || self.draft_project().is_none() {
            return None;
        }
        self.modes_error
            .as_ref()
            .filter(|error| error.project)
            .map(|error| error.message.as_str())
    }

    pub(crate) fn showing_project_error(&self) -> bool {
        self.draft_folder_error()
            .is_some_and(|message| self.error() == Some(message))
    }

    pub(crate) fn models(&self) -> &[ModelInfo] {
        &self.models
    }

    pub(crate) fn catalog_epoch(&self) -> u64 {
        self.catalog_epoch
    }

    pub(crate) fn mark(&self) -> Mark {
        self.mark
    }

    pub(super) fn watched_threads(&self) -> Option<(&[String], &[String])> {
        self.watching.then_some((&self.working_threads, &self.waiting_threads))
    }

    pub(crate) fn active_allowances(&self) -> &[ShareAllowance] {
        &self.active_allowances
    }

    pub(crate) fn active_uses(&self) -> &[ActiveWindowUse] {
        &self.active_uses
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn active_streams(&self) -> &[ActiveCaptureStream] {
        &self.active_streams
    }

    pub(crate) fn enter_list_view(&mut self) {
        self.list_view = true;
    }

    pub(crate) fn return_from_list(&mut self, thread: &str) -> bool {
        if !self.list_view || self.thread() != Some(thread) || !self.connected || self.is_busy() || self.error.is_some()
        {
            return false;
        }
        let Some(row) = self.threads.iter().find(|t| t.thread == thread && !t.archived) else {
            return false;
        };
        if !self.thread_options_available()
            || row.turns > self.turns.last().map_or(0, |t| t.turn)
            || row.working != self.working()
            || row.queued != self.has_pending_follow_up()
            || row.waiting
            || self.waiting()
        {
            return false;
        }
        self.list_view = false;
        true
    }

    pub(crate) fn clear_error(&mut self) {
        self.waits.refusal = None;
        self.error = self.draft_folder_error().map(str::to_owned);
    }

    pub(crate) fn show_error(&mut self, message: impl Into<String>) {
        self.error = Some(message.into());
    }

    pub(crate) fn begin_loading(&mut self) {
        self.loading = true;
        self.sending.answered = None;
        self.error = None;
    }

    pub(crate) fn begin_ending_windows(&mut self) {
        self.begin_loading();
        self.sending.answered.clone_from(&self.thread);
    }

    pub(crate) fn begin_sending(&mut self, message: &str, draft_key: Option<String>) -> String {
        self.begin_send(message, draft_key, None)
    }

    pub(crate) fn begin_scheduling_retry(&mut self, turn: u64) -> String {
        self.begin_send("", None, Some(turn))
    }

    fn begin_send(&mut self, message: &str, draft_key: Option<String>, scheduling: Option<u64>) -> String {
        self.sending.sent += 1;
        let key = draft_key.unwrap_or_else(|| format!("send-{}", self.sending.sent));
        self.sending.unanswered.push(UnansweredSend {
            key: key.clone(),
            scheduling,
            thread: self.thread.clone(),
            message: message.into(),
        });
        self.error = None;
        key
    }

    pub(super) fn sends_unanswered(&self) -> bool {
        !self.sending.unanswered.is_empty()
    }

    pub(super) fn send_that_became(&self, thread: &str) -> Option<&UnansweredSend> {
        let sent = &self.sending.unanswered;
        sent.iter()
            .find(|sent| sent.thread.as_deref() == Some(thread))
            .or_else(|| sent.iter().find(|sent| sent.thread.is_none()))
    }

    pub(super) fn unanswered_send(&self, key: &str) -> Option<&UnansweredSend> {
        self.sending.unanswered.iter().find(|sent| sent.key == key)
    }

    pub(super) fn end_sending(&mut self, thread: Option<&str>) -> Option<UnansweredSend> {
        let sent = &mut self.sending.unanswered;
        let at = sent.iter().position(|sent| sent.thread.as_deref() == thread)?;
        Some(sent.remove(at))
    }

    pub(super) fn asked_to_open(&mut self, thread: &str) {
        self.sending.opening.push(thread.to_owned());
    }

    fn is_opening(&self) -> bool {
        self.sending
            .opening
            .iter()
            .any(|asked| Some(asked.as_str()) == self.thread())
    }

    pub(super) fn answered_opening(&mut self, thread: &str) -> bool {
        let opening = &mut self.sending.opening;
        let at = opening.iter().position(|asked| asked == thread);
        at.map(|at| opening.remove(at)).is_some()
    }

    pub(crate) fn report_no_models_available(&mut self) {
        self.missing_model = Some(self.no_models_message(self.last_pick_instance()));
    }

    pub(crate) fn no_models_message(&self, instance: Option<&str>) -> String {
        let target = instance
            .and_then(|id| self.instances.iter().find(|i| i.config.id == id && i.config.enabled))
            .map(|i| &i.config);
        let hint = match target {
            Some(i) if i.can_enable_free_models() => {
                format!("Turn on {}'s free hosted Models or sign in to a provider.", i.name)
            }
            Some(i) if i.kind.offers_signin() => {
                format!(
                    "Sign in to {} if needed, then refresh Models in Lever Settings.",
                    i.name
                )
            }
            Some(i) => format!("Check Models for {} in Lever Settings.", i.name),
            None => "Check the harness in Lever Settings.".to_string(),
        };
        format!("No Model is available. {hint}")
    }
}
