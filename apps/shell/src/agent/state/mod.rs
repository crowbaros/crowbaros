// SPDX-License-Identifier: MIT
//! Core Agent state machine updated by Lever surface events.

use crowbar_protocol::lever::{HarnessInstanceStatus, HarnessKind};
use serde::Serialize;
mod events;
mod models;
mod shares;
#[cfg(test)]
mod snapshot_tests;
#[cfg(test)]
mod test_support;

use super::types::{
    CommandInfo, EffortInfo, LastPick, Mark, ModeInfo, ModelInfo, NewThreadStart, Offer, RequestView, ResumedThread,
    StatusInfo, Subagent, ThreadSummary, Turn, TurnState, WaitWire, request_view, share_request_view,
};
use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, ShareAllowance};

/// The shell's held state for the Agent drawer and mark.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct AgentState {
    list_view: bool,
    loading: bool,
    threads: Vec<ThreadSummary>,
    #[serde(skip)]
    list_received: bool,

    configured: bool,
    connected: bool,
    lever_version: Option<String>,
    harness_started: bool,
    harnesses: Vec<String>,
    /// Active thread's harness instance ID and display name, as Lever records them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_harness_name: Option<String>,
    /// Configured starting choices for new threads, from Lever.
    #[serde(default)]
    new_thread: NewThreadStart,
    /// Last server-reported `last_pick` from Lever, used to detect changes
    /// without clobbering an in-flight local pick on unrelated snapshots.
    #[serde(skip)]
    server_last_pick: LastPick,
    /// Enabled harness instance IDs in Lever's configured order.
    #[serde(skip)]
    enabled_instance_ids: Vec<String>,
    /// Full harness instances from Lever's last `instances` snapshot/event.
    #[serde(skip)]
    instances: Vec<HarnessInstanceStatus>,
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
    sending: bool,
    model: Option<String>,
    missing_model: Option<String>,
    thread: Option<String>,
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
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
    modes_error: Option<String>,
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
    /// The effort levels of each Model Lever has said them for.
    efforts: std::collections::BTreeMap<String, Vec<EffortInfo>>,
    /// The harness's commands, and those of the drawer's thread once Lever
    /// has said them.
    commands: Vec<CommandInfo>,
    thread_commands: Option<Vec<CommandInfo>>,
    /// The threads working and waiting, from Lever's `activity`.
    working_threads: Vec<String>,
    waiting_threads: Vec<String>,
    /// Every wait that outlasts its turn, on every thread, in the order they
    /// were set (ADR 0052, ADR 0058).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    waits: Vec<WaitWire>,
    /// The threads whose asks to act as root wait over the Agent's surface,
    /// from Fulcrum's `asks` event. Fulcrum draws each; the mark shows them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ask_threads: Vec<String>,
    /// Whether YOLO mode is on, from Fulcrum's `root` event (ADR 0054).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    yolo_mode: bool,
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
    SetThread { thread: String, value: String },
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
    pub(crate) fn waits_of(&self, thread: &str) -> Vec<&WaitWire> {
        self.waits.iter().filter(|w| w.thread == thread).collect()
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

    pub(crate) fn working(&self) -> bool {
        self.thread_mark == Mark::Working
            || self.turns.last().is_some_and(|t| matches!(t.state, TurnState::Working))
            || self.subagent_working()
    }

    /// Stop is offered while the thread works, or while a request of its
    /// waits: Stop withdraws it.
    pub(crate) fn can_stop(&self) -> bool {
        self.connected && (self.working() || self.waiting())
    }

    /// The drawer must ask where Models come from before sending anything:
    /// Lever is connected with a harness, no Model source has been chosen yet,
    /// and there are no existing threads to read.
    pub(crate) fn needs_model_choice(&self) -> bool {
        self.connected && !self.no_harness && !self.models_chosen && self.turns.is_empty() && self.threads.is_empty()
    }

    /// First-run card: either no harness is ready (`needs_model_choice`) or no
    /// harness instance is switched on (`no_harness`) with no threads yet.
    pub(crate) fn needs_first_run_card(&self) -> bool {
        self.connected && self.turns.is_empty() && self.threads.is_empty() && (self.no_harness || !self.models_chosen)
    }

    /// Enabled harness instances in Lever's configured order.
    pub(crate) fn enabled_instances(&self) -> Vec<&HarnessInstanceStatus> {
        self.instances.iter().filter(|i| i.config.enabled).collect()
    }

    /// ID of the OpenCode instance the picker's free hosted Models switch
    /// targets: the active instance if it is an enabled OpenCode instance, or
    /// the first enabled OpenCode instance otherwise.
    pub(crate) fn opencode_instance_id(&self) -> Option<&str> {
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
    pub(crate) fn opencode_free_hosted_models(&self) -> bool {
        self.opencode_instance_id()
            .and_then(|id| self.instances.iter().find(|i| i.config.id == id))
            .map(|i| i.config.free_hosted_models)
            .unwrap_or(self.free_hosted_models)
    }

    /// Whether an OpenCode instance is switched on (or instances have not
    /// loaded yet while a harness is configured).
    pub(crate) fn show_free_models_switch(&self) -> bool {
        if self.instances.is_empty() {
            !self.no_harness
        } else {
            self.opencode_instance_id().is_some()
        }
    }

    /// Whether the message box sends now. While a turn works, Lever takes
    /// the message into it where the harness can, and otherwise has it wait.
    pub(crate) fn can_send(&self) -> bool {
        self.connected && !self.sending && !self.loading && !self.no_harness && !self.needs_model_choice()
    }

    /// Lever has probed Models, supports Model selection, and offers none.
    pub(crate) fn no_models_available(&self) -> bool {
        self.connected && !self.no_harness && self.offer_known && !self.offer_unsupported && self.models.is_empty()
    }

    pub(crate) fn current_turn(&self) -> Option<u64> {
        self.active_turn.or_else(|| {
            self.turns
                .last()
                .filter(|t| matches!(t.state, TurnState::Working))
                .map(|t| t.turn)
        })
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
    fn base_mark(&self) -> Mark {
        // Fulcrum-held asks wait on the user regardless of Lever state (ADR 0054).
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
    pub(crate) fn mark_shows_stop(&self) -> bool {
        super::types::mark_shows_stop(self.mark) || matches!(self.base_mark(), Mark::Working | Mark::Waiting)
    }

    fn refresh_mark(&mut self) {
        let base = self.base_mark();
        // Active Using/Looking outrank Working so the user sees remote activity; Waiting stays first.
        self.mark = match base {
            Mark::Waiting => Mark::Waiting,
            _ if self.connected && self.any_window_in_use() => Mark::Using,
            _ if self.connected && self.any_capture_stream_active() => Mark::Looking,
            Mark::Working => Mark::Working,
            Mark::Idle | Mark::Done | Mark::Looking if self.connected && self.any_allowance_active() => Mark::Looking,
            other => other,
        };
    }

    /// Takes Lever's status: its version, whether a harness has started, the
    /// enabled harness instances, the free hosted Models, whether Models were
    /// chosen, the new-thread defaults, the default mode, and any settings
    /// error. Returns whether what the drawer shows changed.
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

    pub(crate) fn select_thread(&mut self, thread: Option<String>) -> bool {
        if self.is_busy() {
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
    pub(crate) fn listed(&self) -> impl Iterator<Item = &ThreadSummary> {
        self.threads.iter().filter(|t| !t.archived)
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

    fn acknowledge_done(&mut self) -> bool {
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

    pub(crate) fn sending(&self) -> bool {
        self.sending
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.sending || self.loading
    }

    pub(crate) fn threads(&self) -> &[ThreadSummary] {
        &self.threads
    }

    pub(crate) fn thread(&self) -> Option<&str> {
        self.thread.as_deref()
    }

    pub(crate) fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub(crate) fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    pub(crate) fn turns(&self) -> &[Turn] {
        &self.turns
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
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

    pub(crate) fn thread_harness_name(&self) -> Option<&str> {
        self.thread_harness_name.as_deref()
    }

    pub(crate) fn instances(&self) -> &[HarnessInstanceStatus] {
        &self.instances
    }

    pub(crate) fn free_hosted_models(&self) -> bool {
        self.free_hosted_models
    }

    pub(crate) fn no_harness(&self) -> bool {
        self.no_harness
    }

    pub(crate) fn can_share(&self) -> bool {
        self.connected && !self.no_harness && !self.needs_model_choice()
    }

    pub(crate) fn missing_model(&self) -> Option<&str> {
        self.missing_model.as_deref()
    }

    pub(crate) fn pending_mode(&self) -> Option<&str> {
        self.pending_mode.as_deref()
    }

    pub(crate) fn default_mode(&self) -> Option<&str> {
        self.default_mode.as_deref()
    }

    pub(crate) fn modes(&self) -> &[ModeInfo] {
        &self.modes
    }

    pub(crate) fn modes_loading(&self) -> bool {
        self.modes_loading
    }

    pub(crate) fn modes_error(&self) -> Option<&str> {
        self.modes_error.as_deref()
    }

    pub(crate) fn last_model(&self) -> Option<&str> {
        self.last_model.as_deref()
    }

    pub(crate) fn last_effort(&self) -> Option<&str> {
        self.last_effort.as_deref()
    }

    pub(crate) fn models(&self) -> &[ModelInfo] {
        &self.models
    }

    pub(crate) fn offer_known(&self) -> bool {
        self.offer_known
    }

    pub(crate) fn steering(&self) -> bool {
        self.steering
    }

    pub(crate) fn sign_in_launched(&self) -> bool {
        self.sign_in_launched
    }

    pub(crate) fn catalog_epoch(&self) -> u64 {
        self.catalog_epoch
    }

    pub(crate) fn mark(&self) -> Mark {
        self.mark
    }

    pub(crate) fn mark_highlighted(&self) -> bool {
        self.take_highlight || self.any_capture_stream_active()
    }

    pub(crate) fn effective_mark(&self) -> Mark {
        if self.take_highlight && self.mark == Mark::Idle {
            Mark::Looking
        } else {
            self.mark
        }
    }

    pub(crate) fn yolo_mode(&self) -> bool {
        self.yolo_mode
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

    pub(crate) fn hands_stopped(&self) -> bool {
        self.hands_stopped
    }

    pub(crate) fn enter_list_view(&mut self) {
        self.list_view = true;
    }

    pub(crate) fn clear_error(&mut self) {
        self.error = None;
    }

    pub(crate) fn show_error(&mut self, message: impl Into<String>) {
        self.error = Some(message.into());
    }

    pub(crate) fn begin_loading(&mut self) {
        self.loading = true;
        self.error = None;
    }

    pub(crate) fn begin_sending(&mut self) {
        self.sending = true;
        self.error = None;
    }

    pub(crate) fn report_no_models_available(&mut self) {
        let harness = self.active_harness_name();
        self.missing_model = Some(format!(
            "No Model is available. Turn on {harness}'s free hosted Models or sign in to a provider."
        ));
    }

    pub(crate) fn begin_choosing_free_models(&mut self, enabled: bool) {
        self.error = None;
        if enabled {
            self.sign_in_launched = false;
        }
    }

    pub(crate) fn begin_sign_in(&mut self) {
        self.error = None;
        self.sign_in_launched = true;
    }

    pub(crate) fn sign_in_launch_failed(&mut self, error: String) {
        self.sign_in_launched = false;
        self.error = Some(error);
    }
}
