//! In-memory `FakeHarness`, `FakeHarnessFactory`, and `FakeSessionDiscoverer`
//! implementing Lever's `Harness`, `HarnessFactory`, and `SessionDiscoverer`
//! traits from outside the `crowbar_lever` crate.

use crowbar_fs::dir_watcher::Target;
use crowbar_lever::discovery::{Listing, SessionDiscoverer};
use crowbar_lever::harness::{
    Departing, EffortSelector, EffortTarget, ExternalSession, Harness, HarnessCapabilities, HarnessConfig,
    HarnessEvent, HarnessFactory, HarnessLaunchOptions, HarnessSpawnError, Switches,
};
use crowbar_lever::mcp::McpServerSpec;
use crowbar_protocol::lever::{SubagentControls, WaitWire};
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::fd::RawFd;
use std::sync::{Arc, Mutex};

/// Every outbound call `Service` makes into `FakeHarness`, recorded for
/// deterministic assertions in in-process tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordedCall {
    Spawn {
        free_hosted_models: bool,
    },
    PromptCheck {
        turn: u64,
    },
    ResolveForkDiscard {
        session_id: String,
        allowed: bool,
    },
    EnsureSession {
        thread_id: String,
        turn: u64,
        cwd: String,
        existing_session_id: Option<String>,
    },
    SendPrompt {
        thread_id: String,
        turn: u64,
        session_id: String,
        context: Option<String>,
        images: Vec<crowbar_lever::harness::PromptImage>,
        documents: Vec<crowbar_lever::harness::PromptDocument>,
        text: String,
    },
    Steer {
        thread_id: String,
        steer: u64,
        session_id: String,
        context: Option<String>,
        images: Vec<crowbar_lever::harness::PromptImage>,
        documents: Vec<crowbar_lever::harness::PromptDocument>,
        text: String,
    },
    CancelSession {
        session_id: String,
    },
    AnswerPermission {
        handle: u64,
        answer: Option<String>,
    },
    ProbeModels {
        cwd: String,
    },
    ProbeEfforts {
        cwd: String,
        model: String,
    },
    SetSessionModel {
        thread_id: String,
        turn: Option<u64>,
        session_id: String,
        model: String,
    },
    SetSessionMode {
        thread_id: String,
        turn: Option<u64>,
        session_id: String,
        mode: String,
    },
    SetSessionEffort {
        thread_id: String,
        turn: u64,
        session_id: String,
        effort: String,
    },
    LoadSessionHistory {
        thread_id: String,
        session_id: String,
        cwd: String,
    },
    DeleteSession {
        thread_id: String,
        session_id: String,
    },
    DetachSession {
        thread_id: String,
        retired_turn: Option<u64>,
    },
    ForgetSession {
        thread_id: String,
    },
    ListSessions,
    AbandonListSessions,
    Stopped,
    KilledTree,
}

#[derive(Default)]
struct Inner {
    processes: HashMap<String, crowbar_lever::channel::PeerProcess>,
    session_process_cwds: HashMap<String, std::path::PathBuf>,
    capabilities: HarnessCapabilities,
    decline_steer: bool,
    background_work: bool,
    session_wait: Option<Arc<WaitWire>>,
    pending_schedule: Option<String>,
    hurried: usize,
    stopped_commands: Vec<String>,
    cancelled_prompts: Vec<(String, Option<u64>)>,
    confirm_bridge: bool,
    hold_prompt_check: bool,
    planning: HashMap<String, bool>,
    covered_mode: Option<String>,
    initialized: bool,
    probing_models: bool,
    listing_sessions: bool,
    fault: Option<&'static str>,
    events: VecDeque<HarnessEvent>,
    buffered: HashMap<String, VecDeque<HarnessEvent>>,
    calls: Vec<RecordedCall>,
    thread_to_session: HashMap<String, String>,
    session_to_thread: HashMap<String, String>,
    subagent_sessions: HashSet<String>,
    subagent_controls: HashMap<String, SubagentControls>,
    launchers: HashMap<String, String>,
    retired_turns: HashMap<String, u64>,
    session_models: HashMap<String, String>,
    session_modes: HashMap<String, String>,
    session_efforts: HashMap<String, EffortSelector>,
    /// Pending outbound `set_session_mode` / `set_session_effort` requests,
    /// committed only when the matching `ModeSet` / `EffortSet` event is
    /// delivered (matching `AcpHarness`'s async RPC completion semantics).
    pending_mode_sets: HashMap<String, (String, String)>,
    pending_effort_sets: HashMap<String, (String, String)>,
    active_permissions: HashSet<u64>,
    probe_sessions: Vec<String>,
    mcp_servers: HashMap<String, Vec<McpServerSpec>>,
    /// Thread IDs whose fake harness process should report `has_exited() == true`
    /// even while stdout has not emitted `HarnessEvent::Exited` (simulating a
    /// surviving child holding the stdout pipe open).
    exited_threads: HashSet<String>,
    last_words: HashMap<String, HarnessEvent>,
    closed_inputs: HashSet<String>,
    restarts_on_read: HashSet<String>,
    deferred_reads: HashSet<String>,
    models_go_to_the_asker: bool,
    wayland_displays: Vec<(Option<String>, Option<std::path::PathBuf>)>,
    launch_options: Vec<(String, HarnessLaunchOptions)>,
    spawns: usize,
    start_failure: Option<HarnessSpawnError>,
}

impl Inner {
    fn bind_session(&mut self, thread_id: &str, session_id: &str) {
        if let Some(old) = self.thread_to_session.insert(thread_id.into(), session_id.into())
            && old != session_id
        {
            self.session_to_thread.remove(&old);
            self.session_models.remove(&old);
            self.session_modes.remove(&old);
            self.session_efforts.remove(&old);
        }
        self.session_to_thread.insert(session_id.into(), thread_id.into());
    }

    fn apply_event(&mut self, event: &HarnessEvent) {
        match event {
            HarnessEvent::Initialized => self.initialized = true,
            HarnessEvent::SessionReady {
                thread_id,
                session_id,
                current_model,
                ..
            } => {
                self.bind_session(thread_id, session_id);
                if let Some(m) = current_model {
                    self.session_models.insert(session_id.clone(), m.clone());
                }
            }
            HarnessEvent::ModelSet { thread_id, model, .. } => {
                if let Some(sid) = self.thread_to_session.get(thread_id).cloned() {
                    self.session_models.insert(sid, model.clone());
                }
            }
            HarnessEvent::ModeSet { thread_id, .. } => {
                if let Some((sid, mode)) = self.pending_mode_sets.remove(thread_id) {
                    self.session_modes.insert(sid, mode);
                }
            }
            HarnessEvent::ModeSetFailed { thread_id, .. } => {
                self.pending_mode_sets.remove(thread_id);
            }
            HarnessEvent::EffortSet { thread_id, .. } => {
                if let Some((sid, effort)) = self.pending_effort_sets.remove(thread_id)
                    && let Some(sel) = self.session_efforts.get_mut(&sid)
                {
                    sel.current = effort;
                }
            }
            HarnessEvent::EffortSetFailed { thread_id, .. } => {
                self.pending_effort_sets.remove(thread_id);
            }
            HarnessEvent::CatalogUpdated {
                thread_id,
                current_model,
                current_mode,
                ..
            } => {
                if let Some(sid) = self.thread_to_session.get(thread_id).cloned() {
                    if let Some(m) = current_model {
                        self.session_models.insert(sid.clone(), m.clone());
                    }
                    if let Some(mode) = current_mode {
                        self.session_modes.insert(sid, mode.clone());
                    }
                }
            }
            HarnessEvent::HistoryLoaded { thread_id, history, .. } => {
                if let Some(sid) = self.thread_to_session.get(thread_id).cloned()
                    && let Some(ref m) = history.model
                {
                    self.session_models.insert(sid, m.clone());
                }
            }
            HarnessEvent::ModelsProbed { .. } => self.probing_models = false,
            HarnessEvent::SessionsListed(_) => self.listing_sessions = false,
            HarnessEvent::PermissionRequested { handle, .. } => {
                self.active_permissions.insert(*handle);
            }
            HarnessEvent::PermissionWithdrawn { handle } => {
                self.active_permissions.remove(handle);
            }
            _ => {}
        }
    }
}

/// Shared handle held by both the test and the [`FakeHarness`] instances
/// spawned by [`FakeHarnessFactory`].
#[derive(Clone)]
pub(crate) struct FakeHarnessHandle {
    inner: Arc<Mutex<Inner>>,
}

impl FakeHarnessHandle {
    pub(crate) fn new(capabilities: HarnessCapabilities) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                capabilities,
                ..Inner::default()
            })),
        }
    }

    pub(crate) fn factory(&self) -> FakeHarnessFactory {
        FakeHarnessFactory {
            handle: self.clone(),
            session_continuation_key: None,
        }
    }

    pub(crate) fn wayland_displays(&self) -> Vec<(Option<String>, Option<std::path::PathBuf>)> {
        self.inner.lock().unwrap().wayland_displays.clone()
    }

    pub(crate) fn launch_options(&self) -> Vec<(String, HarnessLaunchOptions)> {
        self.inner.lock().unwrap().launch_options.clone()
    }

    pub(crate) fn set_process(&self, thread: &str, process: crowbar_lever::channel::PeerProcess) {
        self.inner.lock().unwrap().processes.insert(thread.into(), process);
    }

    pub(crate) fn set_session_process_cwd(&self, thread: &str, cwd: std::path::PathBuf) {
        self.inner
            .lock()
            .unwrap()
            .session_process_cwds
            .insert(thread.into(), cwd);
    }

    pub(crate) fn set_decline_steer(&self, decline: bool) {
        self.inner.lock().unwrap().decline_steer = decline;
    }

    pub(crate) fn confirm_account(&self, account: &str) {
        self.push_event(HarnessEvent::AccountChecked {
            request: crowbar_lever::harness::AccountRequest::start(),
            authenticated: true,
            signed_in_as: Some(account.to_owned()),
        });
    }

    pub(crate) fn set_planning(&self, thread: &str, on: bool) {
        self.inner.lock().unwrap().planning.insert(thread.into(), on);
    }

    pub(crate) fn cover_requests_in(&self, mode: &str) {
        self.inner.lock().unwrap().covered_mode = Some(mode.into());
    }

    pub(crate) fn hold_next_prompt_check(&self) {
        self.inner.lock().unwrap().hold_prompt_check = true;
    }

    pub(crate) fn require_bridge_confirmation(&self) {
        self.inner.lock().unwrap().confirm_bridge = true;
    }

    pub(crate) fn set_session_mode(&self, session_id: &str, mode: &str) {
        self.inner
            .lock()
            .unwrap()
            .session_modes
            .insert(session_id.to_string(), mode.to_string());
    }

    pub(crate) fn forget_session_mode(&self, session_id: &str) {
        self.inner.lock().unwrap().session_modes.remove(session_id);
    }

    pub(crate) fn stop_reporting_modes(&self) {
        self.inner.lock().unwrap().capabilities.supports_modes = false;
    }

    pub(crate) fn set_session_model(&self, session_id: &str, model: &str) {
        self.inner
            .lock()
            .unwrap()
            .session_models
            .insert(session_id.to_string(), model.to_string());
    }

    pub(crate) fn forget_session_model(&self, session_id: &str) {
        self.inner.lock().unwrap().session_models.remove(session_id);
    }

    pub(crate) fn set_session_effort(&self, session_id: &str, selector: EffortSelector) {
        self.inner
            .lock()
            .unwrap()
            .session_efforts
            .insert(session_id.to_string(), selector);
    }

    pub(crate) fn session_current_mode(&self, session_id: &str) -> Option<String> {
        self.inner.lock().unwrap().session_modes.get(session_id).cloned()
    }

    pub(crate) fn session_current_model(&self, session_id: &str) -> Option<String> {
        self.inner.lock().unwrap().session_models.get(session_id).cloned()
    }

    pub(crate) fn register_subagent(&self, child_session_id: &str, launcher: Option<&str>) {
        let mut g = self.inner.lock().unwrap();
        g.subagent_sessions.insert(child_session_id.to_string());
        if let Some(l) = launcher {
            g.launchers.insert(child_session_id.to_string(), l.to_string());
        }
    }

    pub(crate) fn set_subagent_controls(&self, session: &str, controls: SubagentControls) {
        self.inner
            .lock()
            .unwrap()
            .subagent_controls
            .insert(session.into(), controls);
    }

    pub(crate) fn push_event(&self, event: HarnessEvent) {
        self.inner.lock().unwrap().events.push_back(event);
    }

    pub(crate) fn allow_prompts_during_subagent_requests(&self) {
        self.inner
            .lock()
            .unwrap()
            .capabilities
            .holds_prompt_during_subagent_request = false;
    }

    pub(crate) fn report_own_turns(&self) {
        self.inner.lock().unwrap().capabilities.ends_its_own_turns = true;
    }

    pub(crate) fn push_events(&self, events: impl IntoIterator<Item = HarnessEvent>) {
        let mut g = self.inner.lock().unwrap();
        g.events.extend(events);
    }

    pub(crate) fn buffer_events(&self, thread: &str, events: impl IntoIterator<Item = HarnessEvent>) {
        self.inner
            .lock()
            .unwrap()
            .buffered
            .entry(thread.into())
            .or_default()
            .extend(events);
    }

    pub(crate) fn take_calls(&self) -> Vec<RecordedCall> {
        std::mem::take(&mut self.inner.lock().unwrap().calls)
    }

    pub(crate) fn take_hurried(&self) -> usize {
        std::mem::take(&mut self.inner.lock().unwrap().hurried)
    }

    pub(crate) fn take_stopped_commands(&self) -> Vec<String> {
        std::mem::take(&mut self.inner.lock().unwrap().stopped_commands)
    }

    pub(crate) fn set_pending_schedule(&self, thread: Option<String>) {
        self.inner.lock().unwrap().pending_schedule = thread;
    }

    pub(crate) fn set_session_wait(&self, wait: Option<WaitWire>) {
        self.inner.lock().unwrap().session_wait = wait.map(Arc::new);
    }

    pub(crate) fn set_background_work(&self, runs: bool) {
        self.inner.lock().unwrap().background_work = runs;
    }

    pub(crate) fn calls(&self) -> Vec<RecordedCall> {
        self.inner.lock().unwrap().calls.clone()
    }

    pub(crate) fn take_cancelled_prompts(&self) -> Vec<(String, Option<u64>)> {
        std::mem::take(&mut self.inner.lock().unwrap().cancelled_prompts)
    }

    pub(crate) fn mcp_servers_for(&self, thread_id: &str) -> Vec<McpServerSpec> {
        self.inner
            .lock()
            .unwrap()
            .mcp_servers
            .get(thread_id)
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn spawns(&self) -> usize {
        self.inner.lock().unwrap().spawns
    }

    pub(crate) fn send_models_to_the_asker(&self) {
        self.inner.lock().unwrap().models_go_to_the_asker = true;
    }

    pub(crate) fn defer_next_read(&self, thread_id: &str) {
        self.inner.lock().unwrap().deferred_reads.insert(thread_id.to_owned());
    }

    pub(crate) fn fail_next_start(&self, err: HarnessSpawnError) {
        self.inner.lock().unwrap().start_failure = Some(err);
    }

    pub(crate) fn set_fault(&self, fault: &'static str) {
        self.inner.lock().unwrap().fault = Some(fault);
    }

    pub(crate) fn close_input(&self, thread_id: &str) {
        self.inner.lock().unwrap().closed_inputs.insert(thread_id.to_owned());
    }

    /// The harness of `thread_id` starts anew in its slot when Lever next reads it, and takes input again.
    pub(crate) fn restart_on_next_read(&self, thread_id: &str) {
        self.inner.lock().unwrap().restarts_on_read.insert(thread_id.to_owned());
    }

    /// The harness of `thread_id` says `event` and exits just after Lever next looks and finds it running.
    pub(crate) fn exit_after_next_look(&self, thread_id: &str, event: HarnessEvent) {
        self.inner.lock().unwrap().last_words.insert(thread_id.into(), event);
    }

    pub(crate) fn mark_exited(&self, thread_id: &str) {
        self.inner.lock().unwrap().exited_threads.insert(thread_id.to_string());
    }
}

pub(crate) struct FakeHarnessFactory {
    handle: FakeHarnessHandle,
    pub(crate) session_continuation_key: Option<String>,
}

impl HarnessFactory for FakeHarnessFactory {
    fn spawn(
        &mut self,
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
    ) -> Result<Box<dyn Harness>, HarnessSpawnError> {
        let mut g = self.handle.inner.lock().unwrap();
        g.spawns += 1;
        if let Some(err) = g.start_failure.take() {
            return Err(err);
        }
        if let Some(group) = &options.cgroup_dir
            && group.read_dir().is_ok_and(|mut entries| entries.next().is_none())
        {
            std::fs::File::create_new(group.join("cgroup.procs")).unwrap();
        }
        g.launch_options.push((config.id.clone(), options.clone()));
        g.wayland_displays
            .push((options.thread_id.clone(), options.wayland_display.clone()));
        g.fault = None;
        if let Some(tid) = options.thread_id.as_deref() {
            if let Some(sid) = g.thread_to_session.remove(tid) {
                g.session_to_thread.remove(&sid);
                g.session_models.remove(&sid);
                g.session_modes.remove(&sid);
                g.session_efforts.remove(&sid);
            }
            g.pending_mode_sets.remove(tid);
            g.pending_effort_sets.remove(tid);
        }
        g.calls.push(RecordedCall::Spawn {
            free_hosted_models: options.free_hosted_models,
        });
        Ok(Box::new(FakeHarness {
            handle: self.handle.clone(),
            session_continuation_key: self.session_continuation_key.clone(),
            owner: options.thread_id,
            loading_history: None,
            scheduled: None,
            exited: false,
            deferred: false,
            initialized: false,
            probing_models: false,
            probing_efforts: HashSet::new(),
            listing_sessions: false,
            active_permissions: HashSet::new(),
            active_steers: HashSet::new(),
            active_deletes: HashSet::new(),
            thread_to_session: HashMap::new(),
            session_to_thread: HashMap::new(),
            launchers: HashMap::new(),
            session_models: HashMap::new(),
            session_modes: HashMap::new(),
            session_efforts: HashMap::new(),
        }))
    }
}

pub(crate) struct FakeHarness {
    handle: FakeHarnessHandle,
    session_continuation_key: Option<String>,
    owner: Option<String>,
    loading_history: Option<String>,
    scheduled: Option<String>,
    exited: bool,
    deferred: bool,
    initialized: bool,
    probing_models: bool,
    probing_efforts: HashSet<EffortTarget>,
    listing_sessions: bool,
    active_permissions: HashSet<u64>,
    active_steers: HashSet<u64>,
    active_deletes: HashSet<String>,
    // Synced from Arc<Mutex<Inner>> on events/mutations so `&self` trait getters return `&str` without `unsafe`.
    thread_to_session: HashMap<String, String>,
    session_to_thread: HashMap<String, String>,
    launchers: HashMap<String, String>,
    session_models: HashMap<String, String>,
    session_modes: HashMap<String, String>,
    session_efforts: HashMap<String, EffortSelector>,
}

impl FakeHarness {
    fn process(&self) -> Option<crowbar_lever::channel::PeerProcess> {
        self.handle
            .inner
            .lock()
            .unwrap()
            .processes
            .get(self.owner.as_ref()?)
            .copied()
    }

    fn sync(&mut self) {
        let g = self.handle.inner.lock().unwrap();
        if let Some(tid) = self.owner.as_deref() {
            self.thread_to_session.clear();
            self.session_to_thread.clear();
            if let Some(sid) = g.thread_to_session.get(tid) {
                self.thread_to_session.insert(tid.to_string(), sid.clone());
                self.session_to_thread.insert(sid.clone(), tid.to_string());
            }
        } else {
            self.thread_to_session.clear();
            self.session_to_thread.clear();
        }
        self.launchers = g.launchers.clone();
        self.session_models = g.session_models.clone();
        self.session_modes = g.session_modes.clone();
        self.session_efforts = g.session_efforts.clone();
    }

    fn event_belongs_to_self(&self, ev: &HarnessEvent) -> bool {
        match ev {
            HarnessEvent::AccountChecked { .. } | HarnessEvent::Initialized | HarnessEvent::InitializeFailed { .. } => {
                !self.initialized
            }
            HarnessEvent::PromptSuggestion { session_id, .. }
            | HarnessEvent::Compaction { session_id, .. }
            | HarnessEvent::Usage { session_id, .. }
            | HarnessEvent::ContextUsage { session_id, .. } => self.session_to_thread.contains_key(session_id),
            HarnessEvent::ModelsProbed { .. } | HarnessEvent::EffortsProbed { .. } => self.owner.is_none(),
            HarnessEvent::Commands { thread_id: None, .. } => self.owner.is_none(),
            HarnessEvent::Commands {
                thread_id: Some(tid), ..
            } => self.owner.as_deref() == Some(tid.as_str()),
            HarnessEvent::SessionsListed(_) => self.listing_sessions,
            HarnessEvent::SessionDeleted { thread_id, .. } => {
                self.active_deletes.contains(thread_id)
                    || self.owner.as_deref() == Some(thread_id.as_str())
                    || self.owner.is_none()
            }
            HarnessEvent::SteerAnswered { steer, .. }
            | HarnessEvent::SteerUnconfirmed { steer, .. }
            | HarnessEvent::SteerUncertain { steer } => self.active_steers.contains(steer),
            HarnessEvent::PermissionWithdrawn { handle } => self.active_permissions.contains(handle),
            HarnessEvent::SessionReady { thread_id, .. }
            | HarnessEvent::AccessChanged { thread_id, .. }
            | HarnessEvent::PlanningChanged { thread_id, .. }
            | HarnessEvent::AutoUnavailableBeforePrompt { thread_id, .. }
            | HarnessEvent::PromptAccessReady { thread_id, .. }
            | HarnessEvent::CheckForkDiscard { thread_id, .. }
            | HarnessEvent::PromptAccepted { thread_id, .. }
            | HarnessEvent::TurnBound { thread_id, .. }
            | HarnessEvent::SessionFailed { thread_id, .. }
            | HarnessEvent::ModelSet { thread_id, .. }
            | HarnessEvent::ModelSetFailed { thread_id, .. }
            | HarnessEvent::CatalogUpdated { thread_id, .. }
            | HarnessEvent::ModeSet { thread_id, .. }
            | HarnessEvent::ModeSetFailed { thread_id, .. }
            | HarnessEvent::EffortSet { thread_id, .. }
            | HarnessEvent::EffortSetFailed { thread_id, .. }
            | HarnessEvent::SwitchesSet { thread_id, .. }
            | HarnessEvent::SwitchesSetFailed { thread_id, .. }
            | HarnessEvent::SwitchesChanged { thread_id, .. }
            | HarnessEvent::PermissionRequested { thread_id, .. }
            | HarnessEvent::SubagentUpdated { thread_id, .. }
            | HarnessEvent::Launch { thread_id, .. }
            | HarnessEvent::SubagentOwner { thread_id, .. }
            | HarnessEvent::LaunchedPrompt { thread_id, .. }
            | HarnessEvent::LauncherRefused { thread_id, .. }
            | HarnessEvent::SubagentMessage { thread_id, .. }
            | HarnessEvent::SubagentAct { thread_id, .. }
            | HarnessEvent::TextChunk { thread_id, .. }
            | HarnessEvent::ThoughtChunk { thread_id, .. }
            | HarnessEvent::Act { thread_id, .. }
            | HarnessEvent::ActImages { thread_id, .. }
            | HarnessEvent::FilesEdited { thread_id, .. }
            | HarnessEvent::CommandProcess { thread_id, .. }
            | HarnessEvent::ActOutput { thread_id, .. }
            | HarnessEvent::TitleUpdated { thread_id, .. }
            | HarnessEvent::NoteOnce { thread_id, .. }
            | HarnessEvent::UnknownUpdate { thread_id, .. }
            | HarnessEvent::PromptFinished { thread_id, .. }
            | HarnessEvent::OwnTurnBegan { thread_id, .. }
            | HarnessEvent::OwnTurnFinished { thread_id, .. }
            | HarnessEvent::HistoryLoaded { thread_id, .. }
            | HarnessEvent::HistoryLoadFailed { thread_id, .. } => self.owner.as_deref() == Some(thread_id.as_str()),
            HarnessEvent::Exited => true,
        }
    }
}

impl Harness for FakeHarness {
    fn planning(&self) -> Option<bool> {
        let owner = self.owner.as_deref()?;
        self.handle.inner.lock().unwrap().planning.get(owner).copied()
    }

    fn mode_covers_request(&self, _handle: u64, mode: &str) -> bool {
        self.handle.inner.lock().unwrap().covered_mode.as_deref() == Some(mode)
    }

    fn prepare_prompt_access(&mut self, check: crowbar_lever::harness::PromptCheck) -> std::task::Poll<()> {
        let mut state = self.handle.inner.lock().unwrap();
        if std::mem::take(&mut state.hold_prompt_check) {
            state.calls.push(RecordedCall::PromptCheck { turn: check.turn });
            return std::task::Poll::Pending;
        }
        std::task::Poll::Ready(())
    }

    fn bridge_requires_confirmation(&self) -> Option<bool> {
        self.handle.inner.lock().unwrap().confirm_bridge.then_some(true)
    }

    fn session_process_cwd(&self) -> Option<std::path::PathBuf> {
        let owner = self.owner.as_deref()?;
        self.handle
            .inner
            .lock()
            .unwrap()
            .session_process_cwds
            .get(owner)
            .cloned()
    }

    fn pid(&self) -> Option<u32> {
        Some(self.process()?.pid)
    }

    fn start_time(&self) -> Option<u64> {
        self.process()?.start_time
    }

    fn stdout_fd(&self) -> Option<RawFd> {
        None
    }

    fn stdin_fd(&self) -> Option<RawFd> {
        None
    }

    fn wants_write(&self) -> bool {
        false
    }

    fn on_writable(&mut self) -> bool {
        self.owner
            .as_ref()
            .is_none_or(|id| !self.handle.inner.lock().unwrap().closed_inputs.contains(id))
    }

    fn has_pending_events(&self) -> bool {
        self.owner.as_deref().is_some_and(|id| {
            self.handle
                .inner
                .lock()
                .unwrap()
                .buffered
                .get(id)
                .is_some_and(|q| !q.is_empty())
        })
    }

    fn on_readable(&mut self) -> Vec<HarnessEvent> {
        let mut taken = Vec::new();
        {
            let mut g = self.handle.inner.lock().unwrap();
            if let Some(id) = self.owner.as_deref()
                && g.restarts_on_read.remove(id)
            {
                g.closed_inputs.remove(id);
            }
            self.deferred = self.owner.as_deref().is_some_and(|id| g.deferred_reads.remove(id));
            if self.deferred {
                return taken;
            }
            self.scheduled = self
                .owner
                .as_ref()
                .filter(|thread| g.pending_schedule.as_ref() == Some(thread))
                .and_then(|thread| self.thread_to_session.get(thread))
                .cloned();
            if let Some(event) = self.owner.as_deref().and_then(|id| g.buffered.get_mut(id)?.pop_front()) {
                g.events.push_back(event);
            }
            let mut kept = VecDeque::new();
            while let Some(ev) = g.events.pop_front() {
                let asked = match &ev {
                    HarnessEvent::ModelsProbed { .. } => self.probing_models,
                    HarnessEvent::EffortsProbed { target, .. } => self.probing_efforts.contains(target),
                    _ => true,
                };
                if self.event_belongs_to_self(&ev) && (asked || !g.models_go_to_the_asker) {
                    match &ev {
                        HarnessEvent::Initialized => self.initialized = true,
                        HarnessEvent::ModelsProbed { .. } => self.probing_models = false,
                        HarnessEvent::EffortsProbed { target, .. } => {
                            self.probing_efforts.remove(target);
                        }
                        HarnessEvent::SessionsListed(_) => self.listing_sessions = false,
                        HarnessEvent::PermissionRequested { handle, .. } => {
                            self.active_permissions.insert(*handle);
                        }
                        HarnessEvent::PermissionWithdrawn { handle } => {
                            self.active_permissions.remove(handle);
                        }
                        HarnessEvent::SessionDeleted { thread_id, .. } => {
                            self.active_deletes.remove(thread_id);
                        }
                        HarnessEvent::HistoryLoaded { thread_id, .. } => {
                            if let Some(session_id) = self.loading_history.take() {
                                g.bind_session(thread_id, &session_id);
                            }
                        }
                        HarnessEvent::HistoryLoadFailed { .. } => self.loading_history = None,
                        _ => {}
                    }
                    g.apply_event(&ev);
                    let is_exited = matches!(ev, HarnessEvent::Exited);
                    taken.push(ev);
                    if is_exited {
                        kept.append(&mut g.events);
                        break;
                    }
                } else {
                    kept.push_back(ev);
                }
            }
            g.events = kept;
        }
        for event in &taken {
            if let HarnessEvent::SteerAnswered { steer, .. }
            | HarnessEvent::SteerUnconfirmed { steer, .. }
            | HarnessEvent::SteerUncertain { steer } = event
            {
                self.active_steers.remove(steer);
            }
        }
        self.sync();
        taken
    }

    fn fault(&self) -> Option<&'static str> {
        self.handle.inner.lock().unwrap().fault
    }

    fn has_exited(&mut self) -> bool {
        let Some(tid) = self.owner.as_deref() else {
            return false;
        };
        let mut inner = self.handle.inner.lock().unwrap();
        if let Some(event) = inner.last_words.remove(tid) {
            inner.events.push_back(event);
            inner.exited_threads.insert(tid.to_owned());
            return false;
        }
        self.exited |= inner.exited_threads.remove(tid);
        self.exited && !self.deferred
    }

    fn kill_tree(self: Box<Self>, _keep_pids: &[u32]) {
        self.handle.inner.lock().unwrap().calls.push(RecordedCall::KilledTree);
    }

    fn stop(self: Box<Self>) -> Vec<Departing> {
        self.handle.inner.lock().unwrap().calls.push(RecordedCall::Stopped);
        Vec::new()
    }

    fn is_initialized(&self) -> bool {
        self.initialized
    }

    fn capabilities(&self) -> HarnessCapabilities {
        let g = self.handle.inner.lock().unwrap();
        let caps = g.capabilities;
        HarnessCapabilities {
            supports_modes: caps.supports_modes,
            supports_steering: self.initialized && caps.supports_steering,
            supports_list_sessions: self.initialized && caps.supports_list_sessions,
            supports_load_session: self.initialized && caps.supports_load_session,
            supports_delete_session: self.initialized && caps.supports_delete_session,
            supports_prompt_images: self.initialized && caps.supports_prompt_images,
            supports_prompt_documents: self.initialized && caps.supports_prompt_documents,
            supports_embedded_context: self.initialized && caps.supports_embedded_context,
            supports_resource_links: self.initialized && caps.supports_resource_links,
            holds_prompt_during_subagent_request: caps.holds_prompt_during_subagent_request,
            ends_its_own_turns: caps.ends_its_own_turns,
        }
    }

    fn session_for_thread(&self, thread_id: &str) -> Option<&str> {
        self.thread_to_session.get(thread_id).map(String::as_str)
    }

    fn thread_for_session(&self, session_id: &str) -> Option<&str> {
        self.session_to_thread.get(session_id).map(String::as_str)
    }

    fn is_subagent_session(&self, session_id: &str) -> bool {
        self.handle.inner.lock().unwrap().subagent_sessions.contains(session_id)
    }

    fn own_session_ids(&self) -> Vec<String> {
        let g = self.handle.inner.lock().unwrap();
        g.session_to_thread
            .keys()
            .chain(g.probe_sessions.iter())
            .cloned()
            .collect()
    }

    fn launcher_of(&self, child_session_id: &str) -> Option<&str> {
        self.launchers.get(child_session_id).map(String::as_str)
    }

    fn retired_turn_of(&self, child_session_id: &str) -> Option<u64> {
        self.handle
            .inner
            .lock()
            .unwrap()
            .retired_turns
            .get(child_session_id)
            .copied()
    }

    fn session_current_model(&self, session_id: &str) -> Option<&str> {
        self.session_models.get(session_id).map(String::as_str)
    }

    fn session_current_mode(&self, session_id: &str) -> Option<&str> {
        self.session_modes.get(session_id).map(String::as_str)
    }

    fn session_effort(&self, session_id: &str) -> Option<&EffortSelector> {
        self.session_efforts.get(session_id)
    }

    fn session_switches(&self, session_id: &str) -> Option<Switches> {
        self.session_models.get(session_id).map(|_| Switches::new())
    }

    fn session_continuation_key(&self) -> Option<&str> {
        self.session_continuation_key.as_deref()
    }

    fn resolve_fork_discard(&mut self, session_id: &str, allowed: bool) {
        let mut g = self.handle.inner.lock().unwrap();
        g.calls.push(RecordedCall::ResolveForkDiscard {
            session_id: session_id.to_string(),
            allowed,
        });
    }

    fn ensure_session(
        &mut self,
        thread_id: &str,
        turn: u64,
        cwd: &str,
        existing_session_id: Option<&str>,
        mcp_servers: &[McpServerSpec],
    ) {
        let mut g = self.handle.inner.lock().unwrap();
        g.mcp_servers.insert(thread_id.to_string(), mcp_servers.to_vec());
        g.calls.push(RecordedCall::EnsureSession {
            thread_id: thread_id.to_string(),
            turn,
            cwd: cwd.to_string(),
            existing_session_id: existing_session_id.map(str::to_string),
        });
    }

    fn load_session_history(
        &mut self,
        thread_id: &str,
        session_id: &str,
        cwd: &str,
        _mcp_servers: &[McpServerSpec],
    ) -> bool {
        let mut g = self.handle.inner.lock().unwrap();
        if !self.initialized || !g.capabilities.supports_load_session {
            return false;
        }
        self.loading_history = Some(session_id.to_owned());
        g.calls.push(RecordedCall::LoadSessionHistory {
            thread_id: thread_id.to_string(),
            session_id: session_id.to_string(),
            cwd: cwd.to_string(),
        });
        true
    }

    fn delete_session(&mut self, thread_id: &str, session_id: &str) -> bool {
        let mut g = self.handle.inner.lock().unwrap();
        if !self.initialized || !g.capabilities.supports_delete_session {
            return false;
        }
        self.active_deletes.insert(thread_id.to_string());
        g.calls.push(RecordedCall::DeleteSession {
            thread_id: thread_id.to_string(),
            session_id: session_id.to_string(),
        });
        true
    }

    fn detach_session(&mut self, thread_id: &str, retired_turn: Option<u64>) {
        {
            let mut g = self.handle.inner.lock().unwrap();
            if let Some(sid) = g.thread_to_session.remove(thread_id) {
                g.session_to_thread.remove(&sid);
                g.session_models.remove(&sid);
                g.session_modes.remove(&sid);
                g.session_efforts.remove(&sid);
            }
            g.pending_mode_sets.remove(thread_id);
            g.pending_effort_sets.remove(thread_id);
            g.calls.push(RecordedCall::DetachSession {
                thread_id: thread_id.to_string(),
                retired_turn,
            });
        }
        self.sync();
    }

    fn forget_session(&mut self, thread_id: &str) {
        {
            let mut g = self.handle.inner.lock().unwrap();
            if let Some(sid) = g.thread_to_session.remove(thread_id) {
                g.session_to_thread.remove(&sid);
                g.session_models.remove(&sid);
                g.session_modes.remove(&sid);
                g.session_efforts.remove(&sid);
            }
            g.pending_mode_sets.remove(thread_id);
            g.pending_effort_sets.remove(thread_id);
            g.calls.push(RecordedCall::ForgetSession {
                thread_id: thread_id.to_string(),
            });
        }
        self.sync();
    }

    fn send_prompt(
        &mut self,
        thread_id: &str,
        turn: u64,
        session_id: &str,
        context: Option<&str>,
        attachments: crowbar_lever::harness::PromptAttachments<'_>,
        text: &str,
    ) {
        self.handle.inner.lock().unwrap().calls.push(RecordedCall::SendPrompt {
            thread_id: thread_id.to_string(),
            turn,
            session_id: session_id.to_string(),
            context: context.map(str::to_string),
            images: attachments.images.to_vec(),
            documents: attachments.documents.to_vec(),
            text: text.to_string(),
        });
    }

    fn can_steer(&self, _session_id: &str) -> bool {
        let g = self.handle.inner.lock().unwrap();
        self.initialized && g.capabilities.supports_steering && !g.decline_steer
    }

    fn hurry_message(&mut self) {
        self.handle.inner.lock().unwrap().hurried += 1;
    }

    fn stop_moved_command(&mut self, harness_call_id: &str) {
        let mut inner = self.handle.inner.lock().unwrap();
        inner.stopped_commands.push(harness_call_id.to_owned());
    }

    fn scheduled_session(&self) -> Option<&str> {
        self.scheduled.as_deref()
    }

    fn scheduling(&self) -> bool {
        self.session_wait().is_some()
            || self
                .owner
                .as_ref()
                .is_some_and(|thread| self.handle.inner.lock().unwrap().pending_schedule.as_ref() == Some(thread))
    }

    fn session_wait(&self) -> Option<Arc<WaitWire>> {
        self.handle
            .inner
            .lock()
            .unwrap()
            .session_wait
            .clone()
            .filter(|wait| self.owner.as_ref() == Some(&wait.thread))
    }

    fn has_background_work(&self) -> bool {
        self.handle.inner.lock().unwrap().background_work
    }

    fn steer(
        &mut self,
        thread_id: &str,
        steer: u64,
        session_id: &str,
        context: Option<&str>,
        attachments: crowbar_lever::harness::PromptAttachments<'_>,
        text: &str,
    ) {
        let mut g = self.handle.inner.lock().unwrap();
        if !self.initialized || !g.capabilities.supports_steering || g.decline_steer {
            return;
        }
        self.active_steers.insert(steer);
        g.calls.push(RecordedCall::Steer {
            thread_id: thread_id.to_string(),
            steer,
            session_id: session_id.to_string(),
            context: context.map(str::to_string),
            images: attachments.images.to_vec(),
            documents: attachments.documents.to_vec(),
            text: text.to_string(),
        });
    }

    fn cancel_prompt(&mut self, session_id: &str, turn: Option<u64>) {
        self.handle
            .inner
            .lock()
            .unwrap()
            .cancelled_prompts
            .push((session_id.into(), turn));
        self.cancel_session(session_id);
    }

    fn subagent_controls(&self, session: &str) -> Option<SubagentControls> {
        self.handle
            .inner
            .lock()
            .unwrap()
            .subagent_controls
            .get(session)
            .cloned()
    }

    fn cancel_session(&mut self, session_id: &str) {
        self.handle
            .inner
            .lock()
            .unwrap()
            .calls
            .push(RecordedCall::CancelSession {
                session_id: session_id.to_string(),
            });
    }

    fn answer_permission(&mut self, handle: u64, answer: Option<&str>) -> bool {
        let mut g = self.handle.inner.lock().unwrap();
        self.active_permissions.remove(&handle);
        let existed = g.active_permissions.remove(&handle);
        if existed {
            g.calls.push(RecordedCall::AnswerPermission {
                handle,
                answer: answer.map(str::to_string),
            });
        }
        existed
    }

    fn probing_models(&self) -> bool {
        self.probing_models
    }

    fn probe_models(&mut self, cwd: &str) {
        self.probing_models = true;
        let mut g = self.handle.inner.lock().unwrap();
        g.probing_models = true;
        g.calls.push(RecordedCall::ProbeModels { cwd: cwd.to_string() });
    }

    fn probe_efforts(&mut self, cwd: &str, model: &str) {
        self.probing_efforts.insert(EffortTarget::new(cwd, model));
        self.handle
            .inner
            .lock()
            .unwrap()
            .calls
            .push(RecordedCall::ProbeEfforts {
                cwd: cwd.to_string(),
                model: model.to_string(),
            });
    }

    fn take_new_probe_sessions(&mut self) -> Vec<String> {
        std::mem::take(&mut self.handle.inner.lock().unwrap().probe_sessions)
    }

    fn set_session_model(&mut self, thread_id: &str, turn: Option<u64>, session_id: &str, model: &str) {
        self.handle
            .inner
            .lock()
            .unwrap()
            .calls
            .push(RecordedCall::SetSessionModel {
                thread_id: thread_id.to_string(),
                turn,
                session_id: session_id.to_string(),
                model: model.to_string(),
            });
    }

    fn set_session_mode(&mut self, thread_id: &str, turn: Option<u64>, session_id: &str, mode: &str) {
        let mut g = self.handle.inner.lock().unwrap();
        g.pending_mode_sets
            .insert(thread_id.to_string(), (session_id.to_string(), mode.to_string()));
        g.calls.push(RecordedCall::SetSessionMode {
            thread_id: thread_id.to_string(),
            turn,
            session_id: session_id.to_string(),
            mode: mode.to_string(),
        });
    }

    fn set_session_effort(&mut self, thread_id: &str, turn: u64, session_id: &str, effort: &str) {
        let mut g = self.handle.inner.lock().unwrap();
        g.pending_effort_sets
            .insert(thread_id.to_string(), (session_id.to_string(), effort.to_string()));
        g.calls.push(RecordedCall::SetSessionEffort {
            thread_id: thread_id.to_string(),
            turn,
            session_id: session_id.to_string(),
            effort: effort.to_string(),
        });
    }

    fn is_listing_sessions(&self) -> bool {
        self.listing_sessions
    }

    fn abandon_list_sessions(&mut self) {
        self.listing_sessions = false;
        let mut g = self.handle.inner.lock().unwrap();
        g.listing_sessions = false;
        g.calls.push(RecordedCall::AbandonListSessions);
    }

    fn list_sessions(&mut self) -> bool {
        let mut g = self.handle.inner.lock().unwrap();
        if !self.initialized || !g.capabilities.supports_list_sessions {
            return false;
        }
        self.listing_sessions = true;
        g.listing_sessions = true;
        g.calls.push(RecordedCall::ListSessions);
        true
    }

    fn remember_tool_ids(&mut self, _thread_id: &str, _ids: Vec<String>) {}

    fn remember_subagents(&mut self, _thread_id: &str, _sessions: HashMap<String, Option<u64>>) {}
}

/// Simple in-memory [`SessionDiscoverer`] for in-process discovery tests.
pub(crate) struct FakeSessionDiscoverer {
    sessions: Arc<Mutex<Vec<ExternalSession>>>,
}

impl FakeSessionDiscoverer {
    pub(crate) fn new(sessions: Vec<ExternalSession>) -> (Self, Arc<Mutex<Vec<ExternalSession>>>) {
        let shared = Arc::new(Mutex::new(sessions));
        (
            Self {
                sessions: Arc::clone(&shared),
            },
            shared,
        )
    }
}

impl SessionDiscoverer for FakeSessionDiscoverer {
    fn watch_specs(&self) -> Vec<Target> {
        Vec::new()
    }

    fn has_store_data(&self) -> bool {
        !self.sessions.lock().unwrap().is_empty()
    }

    fn list_sessions(&self) -> Result<Listing, String> {
        Ok(Listing {
            sessions: self.sessions.lock().unwrap().clone(),
            ..Listing::default()
        })
    }
}
