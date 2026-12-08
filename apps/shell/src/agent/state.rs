// SPDX-License-Identifier: MIT
//! Core Agent state machine updated by Lever surface events.

use crowbar_ipc::protocol::{HarnessInstanceStatus, HarnessKind, InstanceState};
use serde::Serialize;
use std::collections::BTreeMap;

use super::types::{
    AgentEvent, CommandInfo, EffortInfo, LastPick, Mark, ModeInfo, ModelInfo, NewThreadStart, Offer, RequestState,
    RequestView, ResumedThread, RootSign, StatusInfo, Subagent, SubagentMessage, SubagentState, ThreadSummary, Turn,
    TurnState, WaitWire, calm_turn_error, request_view, share_request_view, unix_now,
};
use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, ShareAllowance};

/// The shell's held state for the Agent drawer and mark.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AgentState {
    pub list_view: bool,
    pub loading: bool,
    pub threads: Vec<ThreadSummary>,
    #[serde(skip)]
    list_received: bool,

    pub configured: bool,
    pub connected: bool,
    pub lever_version: Option<String>,
    pub harness_started: bool,
    pub harnesses: Vec<String>,
    /// Active thread's harness instance ID and display name, as Lever records them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_harness_name: Option<String>,
    /// Configured starting choices for new threads, from Lever.
    #[serde(default)]
    pub new_thread: NewThreadStart,
    /// Last server-reported `last_pick` from Lever, used to detect changes
    /// without clobbering an in-flight local pick on unrelated snapshots.
    #[serde(skip)]
    server_last_pick: LastPick,
    /// Enabled harness instance IDs in Lever's configured order.
    #[serde(skip)]
    enabled_instance_ids: Vec<String>,
    /// Full harness instances from Lever's last `instances` snapshot/event.
    #[serde(skip)]
    pub instances: Vec<HarnessInstanceStatus>,
    /// Per-instance Model/mode offers cached for the multi-instance picker.
    #[serde(skip)]
    pub instance_offers: std::collections::BTreeMap<String, Offer>,
    /// The name each Model was last given in an offer, kept while an offer
    /// is fetched again, so a thread's Model never shows as its bare ID.
    #[serde(skip)]
    model_names: std::collections::BTreeMap<String, String>,
    /// Active default harness instance ID for new threads.
    #[serde(skip)]
    default_instance: Option<String>,
    /// Harness instance ID picked explicitly for the drawer's new thread.
    #[serde(skip)]
    pub pending_instance: Option<String>,
    /// Harness instance ID that supplied the current Model/mode offer.
    #[serde(skip)]
    pub offer_instance: Option<String>,
    /// Error from Lever's harness settings file, if unreadable or invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_error: Option<String>,
    pub free_hosted_models: bool,
    /// Whether the person has chosen a Model source (free hosted Models or a
    /// signed-in/configured provider).
    pub models_chosen: bool,
    pub no_harness: bool,
    pub sending: bool,
    pub model: Option<String>,
    pub missing_model: Option<String>,
    pub thread: Option<String>,
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_turn: Option<u64>,
    pub turns: Vec<Turn>,
    pub error: Option<String>,
    /// The mark across every thread: `waiting` while any request waits,
    /// else `working` while any thread works, else `done` until the drawer
    /// is summoned or put away after a turn ended, else `idle`.
    pub mark: Mark,
    /// The thread's mode, as Lever has it.
    pub mode: Option<String>,
    /// The mode picked for the drawer's new thread, sent with its first message.
    pub pending_mode: Option<String>,
    /// The mode new threads start in, from Lever's `status`.
    pub default_mode: Option<String>,
    /// The modes Lever offers, fetched when the person asks for a list of
    /// them or of the Models.
    pub modes: Vec<ModeInfo>,
    pub modes_loading: bool,
    pub modes_error: Option<String>,
    /// The thread's effort, as Lever has it.
    pub effort: Option<String>,
    /// The Model and effort picked for the drawer's new thread, sent with
    /// its first message.
    pub pending_model: Option<String>,
    pub pending_effort: Option<String>,
    /// The Model the person last picked, and the effort picked for it since,
    /// which a new thread starts with.
    pub last_model: Option<String>,
    pub last_effort: Option<String>,
    /// The Models Lever offers, and the one a thread works with when none
    /// was picked for it, fetched with the modes.
    pub models: Vec<ModelInfo>,
    pub default_model: Option<String>,
    /// Lever has said what the harness offers on this connection.
    pub offer_known: bool,
    /// Lever explicitly reported `supported: false` for Model selection, so an
    /// empty `models` list does not mean "no Model available".
    #[serde(skip)]
    pub offer_unsupported: bool,
    /// The harness can take a message into a turn under way, as Lever said
    /// in its last `models`.
    pub steering: bool,
    /// True once the person clicked Sign in from the drawer and Models have not
    /// refreshed (or failed to launch) yet.
    #[serde(skip)]
    pub sign_in_launched: bool,
    /// Bumped whenever the drawer should retry catalog/effort/command lookups
    /// (on disconnect, reconnect, error, or free-models toggle).
    #[serde(skip)]
    pub catalog_epoch: u64,
    /// The effort levels of each Model Lever has said them for.
    pub efforts: std::collections::BTreeMap<String, Vec<EffortInfo>>,
    /// The harness's commands, and those of the drawer's thread once Lever
    /// has said them.
    pub commands: Vec<CommandInfo>,
    pub thread_commands: Option<Vec<CommandInfo>>,
    /// The threads working and waiting, from Lever's `activity`.
    pub working_threads: Vec<String>,
    pub waiting_threads: Vec<String>,
    /// Every wait that outlasts its turn, on every thread, in the order they
    /// were set (ADR 0052, ADR 0058).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits: Vec<WaitWire>,
    /// The threads whose asks to act as root wait over the Agent's surface,
    /// from Fulcrum's `asks` event. Fulcrum draws each; the mark shows them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ask_threads: Vec<String>,
    /// Whether YOLO mode is on, from Fulcrum's `root` event (ADR 0054).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yolo_mode: bool,
    /// The threads that hold a root allowance, from Fulcrum's `root` event.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub root_allowances: Vec<String>,
    /// Active Fulcrum Allowances across all threads (`shares_changed` / `list_shares`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_allowances: Vec<ShareAllowance>,
    /// Windows where an Agent thread's pointer is currently at work in Fulcrum
    /// (`shares_changed` / `list_shares` `active_uses`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_uses: Vec<ActiveWindowUse>,
    /// Windows or displays currently watched by an open capture stream in Fulcrum
    /// (`shares_changed` / `list_shares` `active_streams`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_streams: Vec<ActiveCaptureStream>,
    /// True while Fulcrum's global stop hold is active (`Super+Escape` or mark stop control).
    #[serde(default)]
    pub hands_stopped: bool,
    /// True briefly right after Fulcrum serves a live `share_take`, highlighting the bar mark.
    #[serde(skip)]
    pub take_highlight: bool,
    /// Lever has said which threads work and wait on this connection.
    #[serde(skip)]
    pub(super) watching: bool,
    /// The mark from the drawer's own thread alone: what the mark is before
    /// Lever's `activity` arrives, and where `done` is held after it does.
    #[serde(skip)]
    pub(super) thread_mark: Mark,
    #[serde(skip)]
    working_before_disconnect: Option<String>,
}

/// What picking a Model or an effort in the drawer does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingPick {
    /// Ask Lever to set it on the thread.
    SetThread { thread: String, value: String },
    /// Held for the drawer's new thread, and sent with its first message.
    Pending,
    /// The thread works, or the drawer cannot reach Lever; nothing changes.
    Refused,
}

/// What picking a mode in the drawer does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModePick {
    /// Ask Lever to set the thread's mode.
    SetThread { thread: String, mode: String },
    /// Held for the drawer's new thread, and sent with its first message.
    Pending,
    /// The thread works, or the drawer cannot reach Lever; nothing changes.
    Refused,
}

impl AgentState {
    pub fn new(configured: bool) -> Self {
        Self {
            configured,
            list_view: true,
            ..Default::default()
        }
    }

    /// The harness name to show for the active thread, or the first enabled
    /// harness when no thread is open.
    pub fn active_harness_name(&self) -> &str {
        self.thread_harness_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.harnesses.first().map(String::as_str).filter(|s| !s.is_empty()))
            .unwrap_or("the harness")
    }

    /// Whether any subagent of the drawer's thread is still working.
    pub fn subagent_working(&self) -> bool {
        self.turns
            .iter()
            .any(|t| t.subagents.iter().any(|s| s.state.is_working()))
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

    fn mark_after_turn_ends(&self, drawer_up: bool, finished_done: bool) -> Mark {
        if self.subagent_working() {
            Mark::Working
        } else if finished_done || !drawer_up {
            Mark::Done
        } else {
            Mark::Idle
        }
    }

    /// A thread's waits that outlast their turn, in the order they were set.
    pub fn waits_of(&self, thread: &str) -> Vec<&WaitWire> {
        self.waits.iter().filter(|w| w.thread == thread).collect()
    }

    /// What a thread's row in the list says of its waits: how many, and how
    /// many of them are held.
    pub fn waits_note(&self, thread: &str) -> Option<String> {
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

    pub fn working(&self) -> bool {
        self.thread_mark == Mark::Working
            || self.turns.last().is_some_and(|t| matches!(t.state, TurnState::Working))
            || self.subagent_working()
    }

    /// Stop is offered while the thread works, or while a request of its
    /// waits: Stop withdraws it.
    pub fn can_stop(&self) -> bool {
        self.connected && (self.working() || self.waiting())
    }

    /// The drawer must ask where Models come from before sending anything:
    /// Lever is connected with a harness, no Model source has been chosen yet,
    /// and there are no existing threads to read.
    pub fn needs_model_choice(&self) -> bool {
        self.connected && !self.no_harness && !self.models_chosen && self.turns.is_empty() && self.threads.is_empty()
    }

    /// First-run card: either no harness is ready (`needs_model_choice`) or no
    /// harness instance is switched on (`no_harness`) with no threads yet.
    pub fn needs_first_run_card(&self) -> bool {
        self.connected && self.turns.is_empty() && self.threads.is_empty() && (self.no_harness || !self.models_chosen)
    }

    /// Enabled harness instances in Lever's configured order.
    pub fn enabled_instances(&self) -> Vec<&HarnessInstanceStatus> {
        self.instances.iter().filter(|i| i.config.enabled).collect()
    }

    /// ID of the OpenCode instance the picker's free hosted Models switch
    /// targets: the active instance if it is an enabled OpenCode instance, or
    /// the first enabled OpenCode instance otherwise.
    pub fn opencode_instance_id(&self) -> Option<&str> {
        if let Some(active) = self.active_instance()
            && self
                .instances
                .iter()
                .any(|i| i.config.enabled && i.config.kind == HarnessKind::OpenCode && i.config.id == active)
        {
            return Some(active);
        }
        self.instances
            .iter()
            .find(|i| i.config.enabled && i.config.kind == HarnessKind::OpenCode)
            .map(|i| i.config.id.as_str())
    }

    /// Free hosted Models state of the OpenCode instance returned by
    /// [`Self::opencode_instance_id`], falling back to the top-level status
    /// flag before instances have loaded.
    pub fn opencode_free_hosted_models(&self) -> bool {
        self.opencode_instance_id()
            .and_then(|id| self.instances.iter().find(|i| i.config.id == id))
            .map(|i| i.config.free_hosted_models)
            .unwrap_or(self.free_hosted_models)
    }

    /// Whether an OpenCode instance is switched on (or instances have not
    /// loaded yet while a harness is configured).
    pub fn show_free_models_switch(&self) -> bool {
        if self.instances.is_empty() {
            !self.no_harness
        } else {
            self.opencode_instance_id().is_some()
        }
    }

    /// Whether the message box sends now. While a turn works, Lever takes
    /// the message into it where the harness can, and otherwise has it wait.
    pub fn can_send(&self) -> bool {
        self.connected && !self.sending && !self.loading && !self.no_harness && !self.needs_model_choice()
    }

    /// Lever has probed Models, supports Model selection, and offers none.
    pub fn no_models_available(&self) -> bool {
        self.connected && !self.no_harness && self.offer_known && !self.offer_unsupported && self.models.is_empty()
    }

    pub fn current_turn(&self) -> Option<u64> {
        self.active_turn.or_else(|| {
            self.turns
                .last()
                .filter(|t| matches!(t.state, TurnState::Working))
                .map(|t| t.turn)
        })
    }

    /// A request (or inline Share request) of the drawer's thread waits for the person.
    pub fn waiting(&self) -> bool {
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

    /// Whether `thread` holds an active Allowance in Fulcrum matching `(kind, target)`.
    pub fn has_allowance(&self, thread: &str, kind: &str, target: Option<&str>) -> bool {
        self.active_allowances
            .iter()
            .any(|a| !a.turn_only && a.thread == thread && a.kind == kind && a.target.as_deref() == target)
    }

    /// Whether `thread` holds an active clipboard Allowance in Fulcrum.
    pub fn has_clipboard_allowance(&self, thread: &str) -> bool {
        self.has_allowance(thread, "clipboard", None)
    }

    /// Active visual (`window` or `display`) Allowance held by `thread` in Fulcrum, if any.
    /// Returns `(kind, target)`.
    pub fn visual_allowance(&self, thread: &str) -> Option<(String, String)> {
        self.visual_allowances(thread).into_iter().next()
    }

    /// All active visual (`window` or `display`) Allowances held by `thread` in Fulcrum.
    /// Returns `(kind, target)` pairs in Fulcrum's stable order.
    pub fn visual_allowances(&self, thread: &str) -> Vec<(String, String)> {
        self.active_allowances
            .iter()
            .filter_map(|a| {
                if !a.turn_only
                    && a.thread == thread
                    && matches!(a.kind.as_str(), "window" | "display")
                    && let Some(target) = a.target.as_deref().filter(|t| !t.is_empty())
                {
                    Some((a.kind.clone(), target.to_string()))
                } else {
                    None
                }
            })
            .collect()
    }

    /// All active use (`use_window` or `use_display`) Allowances held by `thread` in Fulcrum.
    /// Returns `(kind, target)` pairs in Fulcrum's stable order.
    pub fn use_allowances(&self, thread: &str) -> Vec<(String, String)> {
        self.active_allowances
            .iter()
            .filter_map(|a| {
                if !a.turn_only
                    && a.thread == thread
                    && matches!(a.kind.as_str(), "use_window" | "use_display")
                    && let Some(target) = a.target.as_deref().filter(|t| !t.is_empty())
                {
                    Some((a.kind.clone(), target.to_string()))
                } else {
                    None
                }
            })
            .collect()
    }

    /// All live turn-scoped (`once`) use shares (`use_window` or `use_display`)
    /// held by `thread` in Fulcrum for the active turn.
    pub fn turn_uses(&self, thread: &str) -> Vec<(String, String)> {
        self.active_allowances
            .iter()
            .filter_map(|a| {
                if a.turn_only
                    && a.thread == thread
                    && matches!(a.kind.as_str(), "use_window" | "use_display")
                    && let Some(target) = a.target.as_deref().filter(|t| !t.is_empty())
                {
                    Some((a.kind.clone(), target.to_string()))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Whether any thread currently holds a live Allowance in Fulcrum
    /// (excluding turn-scoped `once` use shares).
    pub fn any_allowance_active(&self) -> bool {
        self.active_allowances.iter().any(|a| !a.turn_only)
    }

    /// Whether any thread's Agent pointer is currently at work in a window.
    pub fn any_window_in_use(&self) -> bool {
        !self.active_uses.is_empty()
    }

    /// Whether any thread currently has an open capture stream watching a
    /// window or display.
    pub fn any_capture_stream_active(&self) -> bool {
        !self.active_streams.is_empty()
    }

    /// Atomically updates active Fulcrum allowances, active window uses, active
    /// capture streams, and global stop state from `shares_changed` / `list_shares`.
    pub fn set_shares_state(
        &mut self,
        allowances: Vec<ShareAllowance>,
        active_uses: Vec<ActiveWindowUse>,
        active_streams: Vec<ActiveCaptureStream>,
        stopped: bool,
    ) -> bool {
        let before_mark = self.mark;
        let changed = self.active_allowances != allowances
            || self.active_uses != active_uses
            || self.active_streams != active_streams
            || self.hands_stopped != stopped;
        self.active_allowances = allowances;
        self.active_uses = active_uses;
        self.active_streams = active_streams;
        self.hands_stopped = stopped;
        self.refresh_mark();
        changed || self.mark != before_mark
    }

    /// Sets YOLO mode and the threads' root allowances as Fulcrum holds
    /// them. Returns whether anything changed.
    pub fn set_root_state(&mut self, yolo: bool, allowances: Vec<String>) -> bool {
        let changed = self.yolo_mode != yolo || self.root_allowances != allowances;
        self.yolo_mode = yolo;
        self.root_allowances = allowances;
        changed
    }

    /// Whether the thread in front holds a root allowance.
    pub fn thread_has_root_allowance(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| self.root_allowances.contains(thread))
    }

    /// What the mark shows of root, beside its state: YOLO mode, or that
    /// some thread holds a root allowance.
    pub fn root_sign(&self) -> Option<RootSign> {
        if self.yolo_mode {
            Some(RootSign::Yolo)
        } else if !self.root_allowances.is_empty() {
            Some(RootSign::Allowance)
        } else {
            None
        }
    }

    /// Sets the threads whose asks wait over the Agent's surface. Returns
    /// whether anything the person sees changed.
    pub fn set_ask_threads(&mut self, threads: Vec<String>) -> bool {
        let before_mark = self.mark;
        let changed = self.ask_threads != threads;
        self.ask_threads = threads;
        self.refresh_mark();
        changed || self.mark != before_mark
    }

    /// Sets or clears the transient live-take highlight on the bar mark.
    pub fn set_take_highlight(&mut self, highlight: bool) -> bool {
        if self.take_highlight == highlight {
            return false;
        }
        self.take_highlight = highlight;
        true
    }

    /// The mode the drawer shows: the thread's, or for the drawer's new
    /// thread, the one picked for it or the starting mode.
    pub fn shown_mode(&self) -> Option<String> {
        if self.thread.is_some() {
            self.mode.clone()
        } else {
            self.pending_mode.clone().or_else(|| self.default_mode.clone())
        }
    }

    /// The Model the drawer shows.
    pub fn shown_model(&self) -> Option<String> {
        if self.thread.is_some() {
            return self.model.clone().or_else(|| self.default_model.clone());
        }
        self.new_thread_model().or_else(|| self.default_model.clone())
    }

    /// The Model a new thread's first message asks for, if any.
    pub fn new_thread_model(&self) -> Option<String> {
        self.pending_model.clone().or_else(|| {
            self.last_model
                .clone()
                .filter(|model| self.models.is_empty() || self.models.iter().any(|m| &m.id == model))
        })
    }

    /// The effort the drawer shows.
    pub fn shown_effort(&self) -> Option<String> {
        if self.thread.is_some() {
            return self.effort.clone();
        }
        self.new_thread_effort()
    }

    /// The effort a new thread's first message asks for, if any.
    pub fn new_thread_effort(&self) -> Option<String> {
        self.pending_effort.clone().or_else(|| {
            let model = self.new_thread_model()?;
            (self.last_model.as_deref() == Some(model.as_str()))
                .then(|| self.last_effort.clone())
                .flatten()
        })
    }

    /// The name of a Model: the one Lever gave in the drawer's offer, its
    /// harness's, or the last any offer gave, else what its ID has after its
    /// provider.
    pub fn model_label(&self, id: &str) -> String {
        let named = |models: &[ModelInfo]| models.iter().find(|m| m.id == id).map(|m| m.label().to_string());
        named(&self.models)
            .or_else(|| {
                self.active_instance()
                    .and_then(|instance| self.instance_offers.get(instance))
                    .and_then(|offer| named(&offer.models))
            })
            .or_else(|| self.model_names.get(id).cloned())
            .unwrap_or_else(|| id.split_once('/').map(|(_, rest)| rest).unwrap_or(id).to_string())
    }

    fn remember_model_names(&mut self, offer: &Offer) {
        for model in &offer.models {
            if !model.name.trim().is_empty() {
                self.model_names.insert(model.id.clone(), model.name.clone());
            }
        }
    }

    /// The name of an effort level of a Model.
    pub fn effort_label(&self, model: Option<&str>, id: &str) -> String {
        if let Some(level) = model
            .and_then(|m| self.efforts.get(m))
            .and_then(|levels| levels.iter().find(|l| l.id == id))
            .filter(|level| !level.name.trim().is_empty())
        {
            return level.name.clone();
        }
        let mut chars = id.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        }
    }

    /// The harness's commands for the drawer's thread.
    pub fn harness_commands(&self) -> &[CommandInfo] {
        self.thread_commands.as_deref().unwrap_or(&self.commands)
    }

    /// The person picked a Model from a specific enabled harness instance.
    pub fn pick_instance_model(&mut self, instance: &str, model: &str) -> SettingPick {
        if self.mode_locked() {
            return SettingPick::Refused;
        }
        if self.thread.is_some() {
            return self.pick_model(model);
        }
        let switched = self.active_instance() != Some(instance);
        self.pending_instance = Some(instance.to_string());
        if let Some(offer) = self.instance_offers.get(instance).cloned() {
            self.offer_instance = Some(instance.to_string());
            self.models = offer.models;
            self.modes = offer.modes;
            if !self.modes.is_empty()
                && self
                    .pending_mode
                    .as_deref()
                    .is_some_and(|m| !self.modes.iter().any(|o| o.id == m))
            {
                self.pending_mode = None;
            }
            self.default_model = offer.default_model;
            self.steering = offer.steering;
            self.offer_known = true;
            self.offer_unsupported = !offer.supported;
        } else if switched {
            self.offer_known = false;
        }
        if switched {
            self.efforts.clear();
            self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
        }
        if switched || self.last_model.as_deref() != Some(model) {
            self.last_effort = None;
            self.pending_effort = None;
        }
        self.last_model = Some(model.to_string());
        self.pending_model = Some(model.to_string());
        SettingPick::Pending
    }

    /// The person picked a Model for the thread.
    pub fn pick_model(&mut self, model: &str) -> SettingPick {
        if self.mode_locked() {
            return SettingPick::Refused;
        }
        if self.last_model.as_deref() != Some(model) {
            self.last_effort = None;
        }
        self.last_model = Some(model.to_string());
        match &self.thread {
            Some(thread) => SettingPick::SetThread {
                thread: thread.clone(),
                value: model.to_string(),
            },
            None => {
                if self.pending_model.as_deref() != Some(model) {
                    self.pending_effort = None;
                }
                self.pending_model = Some(model.to_string());
                SettingPick::Pending
            }
        }
    }

    /// The person picked an effort for the thread, one of its Model's.
    pub fn pick_effort(&mut self, effort: &str) -> SettingPick {
        if self.mode_locked() {
            return SettingPick::Refused;
        }
        if let Some(model) = self.shown_model() {
            if self.last_model.as_deref() != Some(model.as_str()) {
                self.last_model = Some(model);
            }
            self.last_effort = Some(effort.to_string());
        }
        match &self.thread {
            Some(thread) => SettingPick::SetThread {
                thread: thread.clone(),
                value: effort.to_string(),
            },
            None => {
                self.pending_effort = Some(effort.to_string());
                SettingPick::Pending
            }
        }
    }

    /// The thread's mode, Model, and effort cannot change now.
    pub fn mode_locked(&self) -> bool {
        let turn_works = match self.turns.last() {
            Some(turn) => matches!(turn.state, TurnState::Working),
            None => self.thread_mark == Mark::Working,
        };
        !self.connected || self.no_harness || self.sending || self.loading || turn_works
    }

    /// A list needs what the harness offers: ask Lever for its Models and modes.
    pub fn ask_offer(&mut self) -> bool {
        if !self.connected || self.no_harness {
            return false;
        }
        self.modes_loading = true;
        self.modes_error = None;
        true
    }

    /// The person picked a mode for the thread.
    pub fn pick_mode(&mut self, mode: &str) -> ModePick {
        if self.mode_locked() {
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

    /// The person answered a request.
    pub fn begin_answer(&mut self, request: &str, answer: &str) -> Option<String> {
        if !self.connected {
            return None;
        }
        let thread = self.thread.clone()?;
        let turn = self
            .turns
            .iter_mut()
            .find(|t| t.requests.iter().any(|r| r.id == request))?;
        let state = turn.state.clone();
        let req = turn.requests.iter_mut().find(|r| r.id == request)?;
        if request_view(&state, req) != RequestView::Waiting || !req.answers.iter().any(|a| a.answer == answer) {
            return None;
        }
        req.sending = Some(answer.to_string());
        Some(thread)
    }

    /// The person answered a structured question request.
    pub fn begin_answer_question(&mut self, request: &str, responses: &BTreeMap<String, String>) -> Option<String> {
        if !self.connected || responses.is_empty() {
            return None;
        }
        let thread = self.thread.clone()?;
        let turn = self
            .turns
            .iter_mut()
            .find(|t| t.requests.iter().any(|r| r.id == request))?;
        let state = turn.state.clone();
        let req = turn.requests.iter_mut().find(|r| r.id == request)?;
        if request_view(&state, req) != RequestView::Waiting || req.kind != "question" {
            return None;
        }
        let summary = if responses.len() == 1 {
            responses
                .values()
                .next()
                .cloned()
                .unwrap_or_else(|| "reply".to_string())
        } else {
            format!("{} answers", responses.len())
        };
        req.sending = Some(summary);
        Some(thread)
    }

    /// The person answered an inline Share request. Returns `(thread_id, kind, target)`.
    pub fn begin_answer_share(&mut self, request: &str, answer: &str) -> Option<(String, String, Option<String>)> {
        if !self.connected || !matches!(answer, "once" | "allowance" | "no") {
            return None;
        }
        let thread = self.thread.clone()?;
        let turn = self
            .turns
            .iter_mut()
            .find(|t| t.share_requests.iter().any(|r| r.id == request))?;
        let state = turn.state.clone();
        let req = turn.share_requests.iter_mut().find(|r| r.id == request)?;
        if share_request_view(&state, req) != RequestView::Waiting {
            return None;
        }
        req.sending = Some(answer.to_string());
        req.error = None;
        Some((thread, req.kind.clone(), req.target.clone()))
    }

    /// Records a Fulcrum grant failure on a pending inline Share card or the drawer banner.
    pub fn share_grant_failed(&mut self, request: Option<&str>, message: String) -> bool {
        if let Some(req_id) = request {
            for turn in &mut self.turns {
                if let Some(req) = turn.share_requests.iter_mut().find(|r| r.id == req_id) {
                    req.sending = None;
                    req.error = Some(message);
                    return true;
                }
            }
        }
        self.sending = false;
        self.error = Some(message);
        true
    }

    fn base_mark(&self) -> Mark {
        // An ask Fulcrum holds for a thread waits for the person whatever
        // Lever says: the mark is how they find out (ADR 0054).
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
        } else if self.connected && self.list_received {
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

    /// Whether the bar mark and fullscreen overlay should show the `Stop`
    /// control: whenever the Agent is actively using a window, working on a
    /// turn (even while `Looking` is shown on top for an active capture
    /// stream), or waiting on a request.
    pub fn mark_shows_stop(&self) -> bool {
        crate::chrome::mark_shows_stop(self.mark) || matches!(self.base_mark(), Mark::Working | Mark::Waiting)
    }

    fn refresh_mark(&mut self) {
        let base = self.base_mark();
        // Mark precedence: Waiting > Using > Looking (active stream) > Working > Looking (allowance) > Done > Idle.
        // While any thread's Agent pointer is actively working in a window,
        // the mark shows `Using` (even over `Working` so the person notices
        // when looking elsewhere). While any thread has a live capture stream
        // watching a window or display, the mark shows `Looking` (even over
        // `Working`). A waiting request still wins so the person sees when
        // their answer is needed.
        self.mark = match base {
            Mark::Waiting => Mark::Waiting,
            _ if self.connected && self.any_window_in_use() => Mark::Using,
            _ if self.connected && self.any_capture_stream_active() => Mark::Looking,
            Mark::Working => Mark::Working,
            Mark::Idle | Mark::Done | Mark::Looking if self.connected && self.any_allowance_active() => Mark::Looking,
            other => other,
        };
    }

    /// The harness instance ID for the currently viewed thread, or the chosen
    /// / default instance when starting a new thread.
    pub fn active_instance(&self) -> Option<&str> {
        if self.thread.is_some() {
            self.thread_instance.as_deref()
        } else {
            self.pending_instance.as_deref().or(self.default_instance.as_deref())
        }
    }

    /// The harnesses on the Model picker's rail: each that is on, and the
    /// thread's own though it is off.
    pub fn picker_instances(&self) -> Vec<&HarnessInstanceStatus> {
        let own = self.thread.as_ref().and(self.thread_instance.as_deref());
        self.instances
            .iter()
            .filter(|inst| inst.config.enabled || own == Some(inst.config.id.as_str()))
            .collect()
    }

    /// Whether the picker lists `instance`'s Models for the person to pick
    /// from. A thread stays on its harness, so only its own are.
    pub fn picker_offers(&self, instance: &str) -> bool {
        self.thread.is_none() || self.thread_instance.as_deref() == Some(instance)
    }

    /// The harness whose providers and Models the picker lists: the one
    /// the person turned to on the rail, else the thread's, else the first
    /// on the rail.
    pub fn picker_instance(&self, turned_to: Option<&str>) -> Option<&HarnessInstanceStatus> {
        let rail: Vec<_> = self
            .picker_instances()
            .into_iter()
            .filter(|inst| self.picker_offers(&inst.config.id))
            .collect();
        let by_id = |id: &str| rail.iter().copied().find(|inst| inst.config.id == id);
        turned_to
            .and_then(by_id)
            .or_else(|| self.active_instance().and_then(by_id))
            .or_else(|| rail.first().copied())
    }

    /// What `instance` offers, once Lever has said: its own offer, or the
    /// drawer's where that is the instance the drawer is on.
    pub fn offer_models(&self, instance: &str) -> Option<&[ModelInfo]> {
        if let Some(offer) = self.instance_offers.get(instance) {
            return Some(offer.models.as_slice());
        }
        let shown = self.offer_instance.as_deref().or(self.active_instance());
        ((self.offer_known || !self.models.is_empty()) && shown == Some(instance)).then_some(self.models.as_slice())
    }

    fn recompute_default_instance(&mut self) {
        let is_enabled =
            |id: &str| self.enabled_instance_ids.is_empty() || self.enabled_instance_ids.iter().any(|e| e == id);
        self.default_instance = self
            .new_thread
            .instance
            .as_deref()
            .filter(|id| is_enabled(id))
            .map(str::to_string)
            .or_else(|| {
                self.server_last_pick
                    .instance
                    .as_deref()
                    .filter(|id| is_enabled(id))
                    .map(str::to_string)
            })
            .or_else(|| self.enabled_instance_ids.first().cloned());
    }

    fn reset_catalog_for_instance_switch(&mut self, prev_active: Option<String>) {
        let next_active = self.active_instance().map(str::to_string);
        let offer_mismatched =
            self.offer_instance.is_some() && next_active.is_some() && self.offer_instance != next_active;
        let active_switched = prev_active.is_some() && next_active.is_some() && prev_active != next_active;
        if offer_mismatched || active_switched {
            self.offer_known = false;
            self.offer_unsupported = false;
            self.offer_instance = None;
            self.models.clear();
            self.modes.clear();
            self.default_model = None;
            self.efforts.clear();
            self.commands.clear();
            self.modes_loading = false;
            self.modes_error = None;
            self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
        }
    }

    fn apply_new_thread_defaults(&mut self, new_thread: &NewThreadStart, last_pick: &LastPick) -> bool {
        let prev_mode = self.new_thread.mode.clone();
        let prev_server_model = self
            .new_thread
            .model
            .clone()
            .or_else(|| self.server_last_pick.model.clone());
        let defaults_changed = self.new_thread != *new_thread || self.server_last_pick != *last_pick;
        let mut changed = defaults_changed;
        self.new_thread = new_thread.clone();
        self.server_last_pick = last_pick.clone();
        if !defaults_changed {
            return false;
        }
        if let Some(ref mode) = new_thread.mode {
            if self.default_mode.as_deref() != Some(mode.as_str()) {
                self.default_mode = Some(mode.clone());
                changed = true;
            }
        } else if prev_mode.is_some() && self.default_mode.as_deref() != Some("ask-first") {
            self.default_mode = Some("ask-first".to_string());
            changed = true;
        }
        // Lever owns the persisted starting pick: explicit new_thread start
        // wins over last_pick; when a starting harness is pinned without a
        // pinned Model, never inherit a last_pick made on a different harness.
        let last_pick_matches_start = new_thread.instance.is_none() || new_thread.instance == last_pick.instance;
        if let Some(ref model) = new_thread.model {
            if self.last_model.as_deref() != Some(model.as_str()) || self.last_effort != new_thread.effort {
                changed = true;
            }
            self.last_model = Some(model.clone());
            self.last_effort = new_thread.effort.clone();
        } else if last_pick_matches_start && let Some(ref model) = last_pick.model {
            if self.last_model.as_deref() != Some(model.as_str()) || self.last_effort != last_pick.effort {
                changed = true;
            }
            self.last_model = Some(model.clone());
            self.last_effort = last_pick.effort.clone();
        } else if (prev_server_model.is_some() || !last_pick_matches_start)
            && (self.last_model.is_some() || self.last_effort.is_some())
        {
            self.last_model = None;
            self.last_effort = None;
            changed = true;
        }
        changed
    }

    /// Provisionally mirrors Lever's `models_chosen()` readiness rule so live
    /// `Event::Instances` broadcasts (when Lever Settings switches on a
    /// harness, adds an ACP command, adds a custom Model, or toggles free
    /// hosted Models) update the first-run card without waiting for a separate
    /// `Status` reply. Authoritative updates still arrive on `Status`/`Offer`.
    fn compute_models_chosen_from_instances(&self) -> bool {
        for inst in self.instances.iter().filter(|i| i.config.enabled) {
            if let Some(offer) = self.instance_offers.get(&inst.config.id) {
                if !offer.supported || !offer.models.is_empty() || !inst.config.models.added.is_empty() {
                    return true;
                }
                continue;
            }
            if inst.config.kind == HarnessKind::OpenCode && inst.config.free_hosted_models {
                return true;
            }
            if !inst.config.models.added.is_empty()
                && !matches!(
                    inst.state,
                    InstanceState::NotInstalled
                        | InstanceState::Locked
                        | InstanceState::UnsupportedVersion
                        | InstanceState::Off
                )
            {
                return true;
            }
            if matches!(inst.state, InstanceState::Ready | InstanceState::SignedIn) {
                return true;
            }
        }
        false
    }

    fn apply_status(&mut self, status: StatusInfo) -> bool {
        let prev_active = self.active_instance().map(str::to_string);
        let no_harness = status.harnesses.is_empty();
        let lever_version = Some(status.lever_version);
        let mut changed = self.lever_version != lever_version
            || self.harness_started != status.harness_started
            || self.harnesses != status.harnesses
            || self.free_hosted_models != status.free_hosted_models
            || self.models_chosen != status.models_chosen
            || self.no_harness != no_harness
            || self.new_thread != status.new_thread
            || self.settings_error != status.settings_error
            || (status.default_mode.is_some() && self.default_mode != status.default_mode);
        let free_changed = self.free_hosted_models != status.free_hosted_models;
        let harness_came_up = !self.harness_started && status.harness_started && self.models.is_empty();
        if status.default_mode.is_some() {
            self.default_mode = status.default_mode;
        }
        self.lever_version = lever_version;
        self.harness_started = status.harness_started;
        self.harnesses = status.harnesses;
        self.enabled_instance_ids = status.harness_ids;
        self.free_hosted_models = status.free_hosted_models;
        self.models_chosen = status.models_chosen;
        self.no_harness = no_harness;
        self.settings_error = status.settings_error;
        changed |= self.apply_new_thread_defaults(&status.new_thread, &status.last_pick);
        self.recompute_default_instance();
        self.reset_catalog_for_instance_switch(prev_active);
        if free_changed || harness_came_up {
            self.offer_known = false;
            self.modes_error = None;
            if free_changed {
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
        self.sending = false;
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
        self.cwd = (!resumed.cwd.is_empty()).then_some(resumed.cwd);
        self.thread_instance = resumed.instance;
        self.thread_harness_name = resumed.harness_name;
        self.reset_catalog_for_instance_switch(prev_active);
        self.model = resumed.model;
        self.effort = resumed.effort;
        self.mode = resumed.mode;
        self.pending_mode = None;
        self.pending_model = None;
        self.pending_effort = None;
        self.active_turn = resumed
            .turns
            .last()
            .filter(|t| matches!(t.state, TurnState::Working))
            .map(|t| t.turn);
        let was_working = self.thread_mark == Mark::Working
            || self
                .working_before_disconnect
                .take()
                .is_some_and(|t| self.thread.as_deref() == Some(t.as_str()));
        let any_subagent_working = resumed
            .turns
            .iter()
            .any(|t| t.subagents.iter().any(|s| s.state.is_working()));
        let next_mark = if resumed.working || any_subagent_working {
            Mark::Working
        } else {
            match resumed.turns.last().map(|t| &t.state) {
                Some(TurnState::Working) => Mark::Working,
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
        self.turns = resumed.turns;
        self.thread_mark = next_mark;
    }

    /// Forgets the drawer's thread, as for a thread Lever no longer has.
    fn clear_thread(&mut self) {
        self.thread = None;
        self.title = None;
        self.cwd = None;
        self.thread_instance = None;
        self.thread_harness_name = None;
        self.model = None;
        self.effort = None;
        self.mode = None;
        self.active_turn = None;
        self.turns.clear();
        self.thread_commands = None;
        self.thread_mark = Mark::Idle;
    }

    pub fn select_thread(&mut self, thread: Option<String>) -> bool {
        if self.sending || self.loading {
            return false;
        }
        let prev_active = self.active_instance().map(str::to_string);
        self.clear_thread();
        self.thread = thread;
        self.pending_instance = None;
        self.pending_mode = None;
        self.pending_model = None;
        self.pending_effort = None;
        self.working_before_disconnect = None;
        if self.thread.is_none() {
            self.reset_catalog_for_instance_switch(prev_active);
        }
        self.refresh_mark();
        self.error = None;
        self.missing_model = None;
        self.loading = self.thread.is_some();
        self.list_view = false;
        true
    }

    /// The threads the list shows, newest activity first as Lever gives
    /// them: every thread that is not archived.
    pub fn listed(&self) -> impl Iterator<Item = &ThreadSummary> {
        self.threads.iter().filter(|t| !t.archived)
    }

    /// Applies an event from Lever. Returns true if visible state changed.
    /// Says whose a refused archive or delete is. Asked of the thread in
    /// front, it is that thread's error, as it would be from the thread's
    /// own Archive or Delete. Asked of any other thread from its row, it
    /// is the row's, and ends nothing in the thread in front. Any other
    /// event is given back as it is.
    pub fn placed(&self, event: AgentEvent) -> AgentEvent {
        match event {
            AgentEvent::EndRefused { thread, code, message } => {
                if self.thread.as_deref() == Some(thread.as_str()) {
                    AgentEvent::Error {
                        code,
                        message,
                        request: None,
                    }
                } else {
                    AgentEvent::RowRefused { thread, message }
                }
            }
            other => other,
        }
    }

    pub fn apply(&mut self, event: AgentEvent, drawer_up: bool) -> bool {
        let before = self.mark;
        let changed = self.apply_event(event, drawer_up);
        self.refresh_mark();
        changed || self.mark != before
    }

    fn apply_event(&mut self, event: AgentEvent, drawer_up: bool) -> bool {
        match event {
            AgentEvent::Threads { threads, finished } => {
                let ended = self
                    .threads
                    .iter()
                    .any(|old| old.working && threads.iter().any(|t| t.thread == old.thread && !t.working));
                let busy = threads.iter().any(|t| t.working || t.waiting);
                if let Some(selected) = threads
                    .iter()
                    .find(|t| Some(t.thread.as_str()) == self.thread.as_deref())
                {
                    self.title = (!selected.title.is_empty()).then(|| selected.title.clone());
                    if !selected.cwd.is_empty() {
                        self.cwd = Some(selected.cwd.clone());
                    }
                    if selected.model.is_some() {
                        self.model = selected.model.clone();
                    }
                    if selected.instance.is_some() {
                        self.thread_instance = selected.instance.clone();
                    }
                    if selected.harness_name.is_some() {
                        self.thread_harness_name = selected.harness_name.clone();
                    }
                }
                self.threads = threads;
                self.list_received = true;
                if !busy && (finished || ended) && !drawer_up {
                    self.thread_mark = Mark::Done;
                }
                true
            }
            // The controller puts it on the clipboard: nothing on screen changes.
            AgentEvent::Transcript { .. } => false,
            AgentEvent::Lifecycle {
                thread,
                deleted,
                warning,
            } => {
                if self.thread.as_deref() == Some(thread.as_str()) {
                    self.loading = false;
                }
                if warning.is_some() {
                    self.error = warning;
                }
                if deleted {
                    self.threads.retain(|t| t.thread != thread);
                } else if let Some(t) = self.threads.iter_mut().find(|t| t.thread == thread) {
                    t.archived = true;
                }
                if self.thread.as_deref() == Some(&thread) {
                    self.clear_thread();
                    self.pending_mode = None;
                    self.list_view = true;
                }
                true
            }
            AgentEvent::Connected {
                status,
                resumed,
                preserved_thread,
                resume_error,
            } => {
                let mut changed = !self.connected || self.error != resume_error || self.missing_model.is_some();
                self.connected = true;
                self.sending = false;
                self.error = resume_error;
                self.missing_model = None;
                self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
                changed |= self.apply_status(status);
                if let Some(resumed) = resumed {
                    if self.thread.is_none() {
                        self.list_view = false;
                    }
                    self.apply_resumed(resumed, drawer_up);
                    changed = true;
                } else if let Some(tid) = preserved_thread {
                    if self.working_before_disconnect.as_deref() != Some(tid.as_str()) {
                        self.working_before_disconnect = None;
                    }
                    if self.thread.as_deref() != Some(tid.as_str()) {
                        self.clear_thread();
                        self.thread = Some(tid);
                        changed = true;
                    } else {
                        if self.active_turn.take().is_some() || self.thread_mark != Mark::Idle {
                            self.thread_mark = Mark::Idle;
                            changed = true;
                        }
                        for turn in &mut self.turns {
                            if matches!(turn.state, TurnState::Working) {
                                turn.state = TurnState::Interrupted;
                                changed = true;
                            }
                            let mut gone = Vec::new();
                            for sub in &mut turn.subagents {
                                if sub.state.is_working() {
                                    sub.state = SubagentState::Interrupted;
                                    gone.push(sub.id.clone());
                                    changed = true;
                                }
                            }
                            for req in &mut turn.requests {
                                if req.state == RequestState::Waiting
                                    && req.subagent.as_ref().is_some_and(|s| gone.contains(s))
                                {
                                    req.state = RequestState::Withdrawn;
                                }
                            }
                        }
                    }
                } else if self.thread.is_some() {
                    self.clear_thread();
                    self.working_before_disconnect = None;
                    changed = true;
                } else {
                    self.working_before_disconnect = None;
                }
                changed
            }
            AgentEvent::Disconnected => {
                self.loading = false;
                let changed = self.connected
                    || self.sending
                    || self.lever_version.is_some()
                    || self.harness_started
                    || !self.harnesses.is_empty()
                    || self.no_harness
                    || self.missing_model.is_some()
                    || self.modes_loading
                    || self.thread_mark != Mark::Idle;
                if self.working()
                    && let Some(thread) = self.thread.clone()
                {
                    self.working_before_disconnect = Some(thread);
                }
                self.watching = false;
                self.working_threads.clear();
                self.waiting_threads.clear();
                // Lever lists them again when the surface connects again.
                self.waits.clear();
                self.modes_loading = false;
                self.modes_error = None;
                self.offer_known = false;
                self.offer_unsupported = false;
                self.sign_in_launched = false;
                self.efforts.clear();
                self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
                self.connected = false;
                self.sending = false;
                self.active_turn = None;
                self.lever_version = None;
                self.harness_started = false;
                self.harnesses.clear();
                self.enabled_instance_ids.clear();
                self.instances.clear();
                self.instance_offers.clear();
                self.pending_instance = None;
                self.default_instance = None;
                self.server_last_pick = LastPick::default();
                self.offer_instance = None;
                self.free_hosted_models = false;
                self.models_chosen = false;
                self.no_harness = false;
                self.missing_model = None;
                self.thread_mark = Mark::Idle;
                changed
            }
            AgentEvent::Status(status) => self.apply_status(status),
            AgentEvent::Recovered(ref resumed) if self.thread.as_deref() != Some(resumed.thread.as_str()) => false,
            AgentEvent::Resumed(resumed) | AgentEvent::Recovered(resumed) => {
                self.error = None;
                self.apply_resumed(resumed, drawer_up);
                true
            }
            AgentEvent::Sent { thread, turn } => {
                self.sending = false;
                self.working_before_disconnect = None;
                if self.thread.as_deref() != Some(thread.as_str()) {
                    self.turns.clear();
                    self.title = None;
                    self.thread_instance = self.pending_instance.take().or_else(|| self.default_instance.clone());
                    self.thread_harness_name = self
                        .thread_instance
                        .as_deref()
                        .and_then(|id| self.instances.iter().find(|i| i.config.id == id))
                        .map(|i| i.config.name.clone());
                    self.model = self.new_thread_model();
                    self.effort = self.new_thread_effort();
                    self.pending_model = None;
                    self.pending_effort = None;
                    self.thread_commands = None;
                    self.mode = self.pending_mode.take().or_else(|| self.default_mode.clone());
                } else {
                    self.pending_instance = None;
                }
                self.thread = Some(thread);
                self.active_turn = Some(turn);
                self.error = None;
                self.missing_model = None;
                self.thread_mark = Mark::Working;
                true
            }
            AgentEvent::Message {
                thread,
                turn,
                text,
                context,
                from_harness,
                from_wait,
            } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if !from_harness && !from_wait {
                    self.sending = false;
                }
                self.active_turn = Some(turn);
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.message = text;
                    existing.context = context;
                    existing.from_wait = from_wait;
                    if from_harness {
                        existing.from_harness = true;
                        existing.state = TurnState::Working;
                        existing.ended = None;
                    }
                } else {
                    self.turns.push(Turn {
                        turn,
                        message: text,
                        context,
                        shares: Vec::new(),
                        acts: Vec::new(),
                        notes: Vec::new(),
                        requests: Vec::new(),
                        share_requests: Vec::new(),
                        subagents: Vec::new(),
                        mode: self.mode.clone(),
                        answer: String::new(),
                        state: TurnState::Working,
                        started: Some(unix_now()),
                        ended: None,
                        from_harness,
                        from_wait,
                        steered: Vec::new(),
                        queued: Vec::new(),
                    });
                }
                self.error = None;
                self.thread_mark = Mark::Working;
                true
            }
            AgentEvent::TurnContext { thread, turn, context } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.context = Some(context);
                    true
                } else {
                    false
                }
            }
            AgentEvent::TurnShares { thread, turn, shares } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.shares = shares;
                    true
                } else {
                    false
                }
            }
            AgentEvent::SteerTaken { thread, .. } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                self.sending = false;
                self.error = None;
                true
            }
            AgentEvent::QueueTaken { thread, .. } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                self.sending = false;
                self.error = None;
                true
            }
            AgentEvent::Queued { thread, turn, queued } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                let gone = matches!(queued.state.as_str(), "sent" | "removed");
                match existing.queued.iter().position(|q| q.id == queued.id) {
                    Some(at) if gone => {
                        existing.queued.remove(at);
                    }
                    Some(at) => existing.queued[at] = queued,
                    None if gone => {}
                    None => existing.queued.push(queued),
                }
                true
            }
            AgentEvent::Steered {
                thread,
                turn,
                mut steer,
            } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    steer.at = existing.answer.len();
                    existing.steered.push(steer);
                    return true;
                }
                false
            }
            AgentEvent::Text { thread, turn, text } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.answer.push_str(&text);
                    return true;
                }
                false
            }
            AgentEvent::Act { thread, turn, mut act } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    // An act Lever gave no place falls where the answer has
                    // come to as it begins, and stays there.
                    if let Some(existing_act) = existing_turn.acts.iter_mut().find(|a| a.id == act.id) {
                        act.at = act.at.or(existing_act.at);
                        *existing_act = act;
                    } else {
                        act.at = act.at.or(Some(existing_turn.answer.len()));
                        existing_turn.acts.push(act);
                    }
                    return true;
                }
                false
            }
            AgentEvent::Note { thread, turn, note } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    if let Some(existing_note) = existing_turn.notes.iter_mut().find(|n| n.id == note.id) {
                        existing_note.text = note.text;
                    } else {
                        existing_turn.notes.push(note);
                    }
                    return true;
                }
                false
            }
            AgentEvent::Request { thread, turn, request } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                if let Some(existing) = existing_turn.requests.iter_mut().find(|r| r.id == request.id) {
                    *existing = request;
                } else {
                    existing_turn.requests.push(request);
                }
                true
            }
            AgentEvent::ShareRequest { thread, turn, request } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                if let Some(existing) = existing_turn.share_requests.iter_mut().find(|r| r.id == request.id) {
                    *existing = request;
                } else {
                    existing_turn.share_requests.push(request);
                }
                true
            }
            AgentEvent::Subagent { thread, turn, subagent } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                let Some(existing_turn) = self.turns.iter_mut().find(|t| t.turn == turn) else {
                    return false;
                };
                let is_working = subagent.state.is_working();
                let is_done = matches!(subagent.state, SubagentState::Done);
                if let Some(existing) = existing_turn.subagents.iter_mut().find(|s| s.id == subagent.id) {
                    if !subagent.title.trim().is_empty() {
                        existing.title = subagent.title;
                    }
                    existing.state = subagent.state;
                    if subagent.started.is_some() {
                        existing.started = subagent.started;
                    }
                    if subagent.ended.is_some() {
                        existing.ended = subagent.ended;
                    } else if is_working {
                        existing.ended = None;
                    }
                } else {
                    existing_turn.subagents.push(subagent);
                }
                if is_working {
                    self.thread_mark = Mark::Working;
                } else if !self.turns.last().is_some_and(|t| matches!(t.state, TurnState::Working))
                    && !self.subagent_working()
                {
                    self.thread_mark = if is_done || !drawer_up { Mark::Done } else { Mark::Idle };
                }
                true
            }
            AgentEvent::SubagentText {
                thread,
                turn,
                subagent,
                role,
                text,
            } => {
                let Some(existing_sub) = self.subagent_mut(&thread, turn, &subagent) else {
                    return false;
                };
                if let Some(last) = existing_sub.messages.last_mut()
                    && last.role == role
                {
                    if role == "prompt" && last.text.trim() == text.trim() {
                        return false;
                    }
                    last.text.push_str(&text);
                } else {
                    existing_sub.messages.push(SubagentMessage { role, text });
                }
                true
            }
            AgentEvent::SubagentAct {
                thread,
                turn,
                subagent,
                mut act,
            } => {
                let Some(existing_sub) = self.subagent_mut(&thread, turn, &subagent) else {
                    return false;
                };
                // As a turn's act: one Lever gave no place falls where the
                // subagent's answer has come to, and stays there.
                if let Some(existing_act) = existing_sub.acts.iter_mut().find(|a| a.id == act.id) {
                    act.at = act.at.or(existing_act.at);
                    *existing_act = act;
                } else {
                    act.at = act.at.or(Some(existing_sub.answered_len()));
                    existing_sub.acts.push(act);
                }
                true
            }
            AgentEvent::ThreadUpdated {
                thread,
                title,
                cwd,
                mode,
                model,
                effort,
            } => {
                let mut changed = false;
                if let Some(cwd_val) = &cwd
                    && let Some(summary) = self.threads.iter_mut().find(|t| t.thread == thread)
                    && summary.cwd != *cwd_val
                {
                    summary.cwd = cwd_val.clone();
                    changed = true;
                }
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return changed;
                }
                if let Some(cwd) = cwd
                    && self.cwd.as_deref() != Some(cwd.as_str())
                {
                    self.cwd = Some(cwd);
                    changed = true;
                }
                if let Some(model) = model
                    && self.model.as_deref() != Some(model.as_str())
                {
                    self.model = Some(model);
                    changed = true;
                }
                if let Some(effort) = effort
                    && self.effort != effort
                {
                    self.effort = effort;
                    changed = true;
                }
                if let Some(title) = title {
                    let next = if title.is_empty() { None } else { Some(title) };
                    if self.title != next {
                        self.title = next;
                        changed = true;
                    }
                }
                if let Some(mode) = mode
                    && self.mode.as_deref() != Some(mode.as_str())
                {
                    self.mode = Some(mode);
                    changed = true;
                }
                changed
            }
            AgentEvent::ProjectMade { thread, cwd, .. } => {
                self.loading = false;
                self.error = None;
                if let Some(summary) = self.threads.iter_mut().find(|t| t.thread == thread) {
                    summary.cwd = cwd.clone();
                }
                if self.thread.as_deref() == Some(thread.as_str()) {
                    self.cwd = Some(cwd);
                }
                true
            }
            AgentEvent::Dirs(_) => false,
            AgentEvent::ModeSet { thread, mode } => {
                if self.thread.as_deref() != Some(thread.as_str()) || self.mode.as_deref() == Some(mode.as_str()) {
                    return false;
                }
                self.mode = Some(mode);
                true
            }
            AgentEvent::DefaultMode(mode) => {
                if self.default_mode.as_deref() == Some(mode.as_str()) {
                    return false;
                }
                self.default_mode = Some(mode);
                true
            }
            AgentEvent::Offer(offer) => {
                self.remember_model_names(&offer);
                if let Some(ref offer_inst) = offer.instance
                    && let Some(active) = self.active_instance()
                    && offer_inst != active
                {
                    if self
                        .instances
                        .iter()
                        .any(|i| i.config.id == *offer_inst && i.config.enabled)
                    {
                        let changed = self.instance_offers.get(offer_inst) != Some(&offer);
                        self.instance_offers.insert(offer_inst.clone(), offer);
                        return changed;
                    }
                    return false;
                }
                if let Some(ref offer_inst) = offer.instance {
                    self.instance_offers.insert(offer_inst.clone(), offer.clone());
                }
                let was_choosing = self.needs_model_choice();
                self.modes_loading = false;
                self.modes_error = None;
                let prev_ids: Vec<String> = self.models.iter().map(|m| m.id.clone()).collect();
                self.offer_instance = offer.instance;
                self.modes = offer.modes;
                if !self.modes.is_empty()
                    && self
                        .pending_mode
                        .as_deref()
                        .is_some_and(|m| !self.modes.iter().any(|o| o.id == m))
                {
                    self.pending_mode = None;
                }
                self.models = offer.models;
                self.default_model = offer.default_model;
                self.free_hosted_models = offer.free_hosted_models;
                self.steering = offer.steering;
                self.offer_known = true;
                self.offer_unsupported = !offer.supported;
                let other_instance_ready = self.instances.iter().any(|i| {
                    i.config.enabled
                        && Some(i.config.id.as_str()) != self.offer_instance.as_deref()
                        && matches!(i.state, InstanceState::Ready | InstanceState::SignedIn)
                }) || self.instance_offers.iter().any(|(id, cached)| {
                    Some(id.as_str()) != self.offer_instance.as_deref() && !cached.models.is_empty()
                });
                self.models_chosen =
                    !offer.supported || !self.models.is_empty() || self.free_hosted_models || other_instance_ready;
                let new_ids: Vec<String> = self.models.iter().map(|m| m.id.clone()).collect();
                if new_ids != prev_ids {
                    self.efforts.retain(|id, _| self.models.iter().any(|m| &m.id == id));
                }
                if !self.models.is_empty() {
                    self.missing_model = None;
                    self.error = None;
                    self.sign_in_launched = false;
                }
                if was_choosing && !self.needs_model_choice() && self.threads.is_empty() && self.thread.is_none() {
                    self.list_view = false;
                }
                true
            }
            AgentEvent::FreeModels { enabled, models_chosen } => {
                let was_choosing = self.needs_model_choice();
                let next_chosen = models_chosen.unwrap_or(enabled || self.models_chosen);
                let changed = self.free_hosted_models != enabled || self.models_chosen != next_chosen;
                self.free_hosted_models = enabled;
                self.models_chosen = next_chosen;
                if enabled {
                    self.missing_model = None;
                    self.error = None;
                    self.sign_in_launched = false;
                }
                if changed {
                    self.offer_known = false;
                    self.offer_unsupported = false;
                    self.models.clear();
                    self.default_model = None;
                    self.efforts.clear();
                    self.modes_loading = false;
                    self.modes_error = None;
                    self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
                }
                if was_choosing && !self.needs_model_choice() && self.threads.is_empty() && self.thread.is_none() {
                    self.list_view = false;
                }
                changed || was_choosing != self.needs_model_choice()
            }
            AgentEvent::Efforts {
                instance,
                model,
                efforts,
            } => {
                if let Some(ref eff_inst) = instance
                    && let Some(active) = self.active_instance()
                    && eff_inst != active
                {
                    return false;
                }
                self.efforts.insert(model, efforts);
                true
            }
            AgentEvent::Commands {
                thread,
                instance,
                commands,
                known,
            } => {
                if !known {
                    return false;
                }
                match thread {
                    Some(thread) if self.thread.as_deref() == Some(thread.as_str()) => {
                        let changed = self.thread_commands.as_ref() != Some(&commands);
                        self.thread_commands = Some(commands);
                        changed
                    }
                    Some(_) => false,
                    None => {
                        if let Some(ref cmd_inst) = instance
                            && let Some(active) = self.active_instance()
                            && cmd_inst != active
                        {
                            return false;
                        }
                        let changed = self.commands != commands;
                        self.commands = commands;
                        changed
                    }
                }
            }
            AgentEvent::ModelSet { thread, model } => {
                if self.thread.as_deref() != Some(thread.as_str()) || self.model.as_deref() == Some(model.as_str()) {
                    return false;
                }
                self.model = Some(model);
                true
            }
            AgentEvent::EffortSet { thread, effort } => {
                if self.thread.as_deref() != Some(thread.as_str()) || self.effort == effort {
                    return false;
                }
                self.effort = effort;
                true
            }
            AgentEvent::Waits(waits) => {
                let changed = self.waits != waits;
                self.waits = waits;
                changed
            }
            AgentEvent::WaitChanged { ended, wait } => {
                let at = self.waits.iter().position(|w| w.wait == wait.wait);
                match (ended, at) {
                    (true, Some(at)) => {
                        self.waits.remove(at);
                        true
                    }
                    (true, None) => false,
                    (false, Some(at)) => {
                        let changed = self.waits[at] != wait;
                        self.waits[at] = wait;
                        changed
                    }
                    (false, None) => {
                        self.waits.push(wait);
                        true
                    }
                }
            }
            AgentEvent::Activity { working, waiting } => {
                let was_busy = self.watching && (!self.working_threads.is_empty() || !self.waiting_threads.is_empty());
                let busy = !working.is_empty() || !waiting.is_empty();
                if was_busy && !busy && !drawer_up {
                    self.thread_mark = Mark::Done;
                } else if busy && self.thread_mark != Mark::Working {
                    self.thread_mark = Mark::Idle;
                }
                let changed = !self.watching || self.working_threads != working || self.waiting_threads != waiting;
                self.watching = true;
                self.working_threads = working;
                self.waiting_threads = waiting;
                changed
            }
            AgentEvent::Done { thread, turn } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.state = TurnState::Done;
                    existing.ended.get_or_insert_with(unix_now);
                }
                if self.active_turn == Some(turn) {
                    self.active_turn = None;
                }
                self.thread_mark = self.mark_after_turn_ends(drawer_up, true);
                true
            }
            AgentEvent::Stopped { thread, turn } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.state = TurnState::Stopped;
                    existing.ended.get_or_insert_with(unix_now);
                }
                if self.active_turn == Some(turn) {
                    self.active_turn = None;
                }
                self.thread_mark = self.mark_after_turn_ends(drawer_up, false);
                true
            }
            AgentEvent::Failed { thread, turn, message } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                self.sending = false;
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.state = TurnState::Failed(calm_turn_error(&message));
                    existing.ended.get_or_insert_with(unix_now);
                }
                if self.active_turn == Some(turn) {
                    self.active_turn = None;
                }
                self.thread_mark = self.mark_after_turn_ends(drawer_up, false);
                true
            }
            AgentEvent::Interrupted { thread, turn } => {
                if self.thread.as_deref() != Some(thread.as_str()) {
                    return false;
                }
                self.sending = false;
                if let Some(existing) = self.turns.iter_mut().find(|t| t.turn == turn) {
                    existing.state = TurnState::Interrupted;
                    existing.ended.get_or_insert_with(unix_now);
                }
                if self.active_turn == Some(turn) {
                    self.active_turn = None;
                }
                self.thread_mark = self.mark_after_turn_ends(drawer_up, false);
                true
            }
            AgentEvent::Instances(snapshot) => {
                let was_first_run = self.needs_first_run_card();
                let prev_active = self.active_instance().map(str::to_string);
                let prev_default = self.default_instance.clone();
                let enabled_ids: Vec<String> = snapshot
                    .instances
                    .iter()
                    .filter(|i| i.config.enabled)
                    .map(|i| i.config.id.clone())
                    .collect();
                let enabled_names: Vec<String> = snapshot
                    .instances
                    .iter()
                    .filter(|i| i.config.enabled)
                    .map(|i| i.config.name.clone())
                    .collect();
                let no_harness = enabled_names.is_empty();
                let mut changed = self.harnesses != enabled_names
                    || self.enabled_instance_ids != enabled_ids
                    || self.instances != snapshot.instances
                    || self.no_harness != no_harness
                    || self.new_thread != snapshot.new_thread
                    || self.settings_error != snapshot.settings_error;
                let mut catalog_invalidated = false;
                let mut active_offer_invalidated = false;
                for next in &snapshot.instances {
                    let prev = self.instances.iter().find(|p| p.config.id == next.config.id);
                    let offer_changed = match prev {
                        Some(old) => {
                            old.config.models != next.config.models
                                || old.config.free_hosted_models != next.config.free_hosted_models
                                || old.config.program != next.config.program
                                || old.config.config_dir != next.config.config_dir
                                || old.config.args != next.config.args
                                || old.config.env != next.config.env
                                || old.state != next.state
                                || (!old.config.enabled && next.config.enabled)
                        }
                        None => next.config.enabled,
                    };
                    if offer_changed {
                        self.instance_offers.remove(&next.config.id);
                        catalog_invalidated = true;
                        if prev_active.as_deref() == Some(next.config.id.as_str()) {
                            active_offer_invalidated = true;
                        }
                    }
                }
                self.harnesses = enabled_names;
                self.enabled_instance_ids = enabled_ids.clone();
                self.instances = snapshot.instances.clone();
                if let Some(ref pending) = self.pending_instance
                    && !enabled_ids.iter().any(|id| id == pending)
                {
                    self.pending_instance = None;
                    self.pending_model = None;
                    self.pending_effort = None;
                    changed = true;
                }
                self.instance_offers.retain(|id, _| enabled_ids.iter().any(|e| e == id));
                if let Some(oc_id) = self.opencode_instance_id().map(str::to_string)
                    && let Some(oc_inst) = self.instances.iter().find(|i| i.config.id == oc_id)
                    && self.free_hosted_models != oc_inst.config.free_hosted_models
                {
                    self.free_hosted_models = oc_inst.config.free_hosted_models;
                    changed = true;
                }
                self.no_harness = no_harness;
                let next_models_chosen = self.compute_models_chosen_from_instances();
                if self.models_chosen != next_models_chosen {
                    self.models_chosen = next_models_chosen;
                    changed = true;
                }
                self.settings_error = snapshot.settings_error;
                changed |= self.apply_new_thread_defaults(&snapshot.new_thread, &snapshot.last_pick);
                self.recompute_default_instance();
                let pinned_fell_back = self.new_thread.instance.is_some()
                    && self.default_instance.is_some()
                    && self.new_thread.instance != self.default_instance;
                if (pinned_fell_back
                    || (prev_default != self.default_instance
                        && self.new_thread.model.is_none()
                        && self.server_last_pick.instance != self.default_instance))
                    && (self.last_model.is_some() || self.last_effort.is_some())
                {
                    self.last_model = None;
                    self.last_effort = None;
                    changed = true;
                }
                self.reset_catalog_for_instance_switch(prev_active);
                if active_offer_invalidated {
                    self.offer_known = false;
                    self.offer_unsupported = false;
                    self.modes_error = None;
                    self.efforts.clear();
                }
                if catalog_invalidated {
                    self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
                    changed = true;
                }
                if was_first_run && !self.needs_first_run_card() && self.threads.is_empty() && self.thread.is_none() {
                    self.list_view = false;
                    changed = true;
                }
                if let Some(ref tid) = self.thread_instance
                    && let Some(inst) = snapshot.instances.iter().find(|i| i.config.id == *tid)
                    && self.thread_harness_name.as_deref() != Some(inst.config.name.as_str())
                {
                    self.thread_harness_name = Some(inst.config.name.clone());
                    changed = true;
                }
                changed
            }
            // What was asked of a thread from its row and refused, or a title
            // that was not written, says so, and ends nothing the person has
            // under way in the thread in front.
            AgentEvent::RowRefused { message, .. } => {
                self.error = Some(message);
                true
            }
            AgentEvent::EndRefused { .. } => {
                let placed = self.placed(event);
                self.apply(placed, drawer_up)
            }
            AgentEvent::Error { code, message, request } => {
                // Request-correlated `answer-share` errors intentionally return
                // early without clearing unrelated `loading`/`sending` flags or
                // other in-flight cards' `sending` state.
                if let Some(req_id) = request.as_deref() {
                    let card_error = if code == "no-request" {
                        "That request no longer waits for an answer.".to_string()
                    } else {
                        calm_turn_error(&message)
                    };
                    let mut matched_card = false;
                    for turn in &mut self.turns {
                        for share_req in &mut turn.share_requests {
                            if share_req.id == req_id {
                                share_req.sending = None;
                                share_req.error = Some(card_error.clone());
                                matched_card = true;
                            }
                        }
                    }
                    if !matched_card {
                        self.error = Some(card_error);
                    }
                    return true;
                }
                self.loading = false;
                self.sending = false;
                for turn in &mut self.turns {
                    for request in &mut turn.requests {
                        request.sending = None;
                    }
                    for request in &mut turn.share_requests {
                        request.sending = None;
                    }
                }
                if self.modes_loading && !matches!(code.as_str(), "no-model" | "no-thread" | "disconnected") {
                    self.modes_loading = false;
                    self.modes_error = Some("Models and modes are not available right now.".into());
                    return true;
                }
                self.modes_loading = false;
                if code == "no-model" {
                    self.missing_model = Some(message);
                    self.error = None;
                } else if code == "no-thread" {
                    self.clear_thread();
                    self.working_before_disconnect = None;
                    self.error = None;
                } else if code == "no-queued" {
                    self.error = Some("That message no longer waits.".into());
                } else if code == "no-request" {
                    self.error = Some("That request no longer waits for an answer.".into());
                } else if code == "invalid-mode" {
                    self.error = Some("The Agent does not offer that mode.".into());
                } else if code == "invalid-model" {
                    self.error = Some("The Agent does not offer that Model.".into());
                } else if code == "invalid-effort" {
                    self.error = Some("This thread's Model does not offer that effort.".into());
                } else if code == "working" {
                    self.error = Some("The Agent is working on this thread. /stop ends the turn.".into());
                } else {
                    self.error = Some(calm_turn_error(&message));
                }
                true
            }
        }
    }

    /// Summoning the drawer acknowledges a finished turn's `Done` mark.
    pub fn on_drawer_opened(&mut self) -> bool {
        self.acknowledge_done()
    }

    /// Putting the drawer away clears `Done` (already seen in the drawer),
    /// while leaving `Working` and `Waiting` so the mark tracks what goes on
    /// behind it.
    pub fn on_drawer_closed(&mut self) -> bool {
        self.acknowledge_done()
    }

    fn acknowledge_done(&mut self) -> bool {
        let before = self.mark;
        if self.thread_mark == Mark::Done {
            self.thread_mark = Mark::Idle;
        }
        self.refresh_mark();
        self.mark != before
    }
}
