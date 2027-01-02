mod access;
mod access_settings;
mod commands;
mod copies;
mod discovery;
mod events;
mod extras;
mod failure;
mod fork;
mod requests;
mod review;
mod setup;

use crate::harness::{
    Departing, EffortOption, EffortSelector, EffortTarget, Failure, GivenInstructions, Harness, HarnessCapabilities,
    HarnessConfig, HarnessEvent as Event, HarnessLaunchOptions, HarnessSpawnError, LaunchSession, MAX_IMAGES_IN_ACT,
    ModelCatalog, ModelOption, PromptAttachments, PromptCheck, SessionHistory, Switches, TurnOutcome, ViewedImage,
};
use crate::harness_process::HarnessProcess;
use crate::mcp::{self, McpServerSpec};
use access::Access;
#[cfg(test)]
pub(crate) use access::opened_mode;
pub(crate) use access_settings::instance_access;
use copies::InCopy;
use crowbar_protocol::lever::{CODEX_HOME_ENV, ProjectCopy, StartFailure};
pub(crate) use discovery::discoverer;
pub(crate) use extras::compact_command;
use extras::{Ability, Control, Extras, SettingsChange};
use requests::Request;
use serde::Deserialize;
use serde_json::{Value, json};
pub(crate) use setup::{HARNESS_SPEC, builtin_instance, configured_store, import_mcp, plausible_account_key};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::os::fd::RawFd;
use std::path::Path;
use std::time::{Duration, Instant};

const MALFORMED: &str = "sent a malformed message";
const NO_ANSWER: &str = "did not answer in time";

const CHANGED_INSTRUCTIONS: &str = "The person's instructions changed. These replace the earlier ones.";
const WITHDRAWN_INSTRUCTIONS: &str = "The person's earlier instructions for this thread no longer apply.";
const FORK_ARCHIVE_TIMEOUT: Duration = Duration::from_secs(2);

const SCRUB: &[&str] = &[
    CODEX_HOME_ENV,
    "CODEX_THREAD_ID",
    "CODEX_INTERNAL_ORIGINATOR_OVERRIDE",
    "CODEX_API_KEY",
    "OPENAI_API_KEY",
    crate::actions::ENV_THREAD_ID,
    mcp::ENV_MCP_SOCKET,
    mcp::ENV_MCP_AUTH,
    mcp::ENV_MCP_SESSION,
    mcp::ENV_MCP_META_SESSION_KEY,
];

fn args(config: &HarnessConfig, limited: bool) -> Vec<String> {
    let mut args = config.args.clone();
    if limited {
        review::restrict(&mut args);
    }
    args.extend(["app-server".into(), "--stdio".into()]);
    args
}

fn command(config: &HarnessConfig) -> std::process::Command {
    config.command(&args(config, false), &config.env, SCRUB)
}

fn initialize() -> Value {
    json!({"id":0,"method":"initialize","params":{
        "clientInfo":{"name":"crowbar_lever","title":"Lever","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"experimentalApi":true}
    }})
}

fn spawn(config: &HarnessConfig, options: HarnessLaunchOptions) -> Result<Box<dyn Harness>, HarnessSpawnError> {
    setup::prepare_home(&config.env)
        .map_err(|e| HarnessSpawnError::Harness(format!("Cannot prepare the Codex home: {e}")))?;
    let store = setup::configured_store(config).map_err(|e| HarnessSpawnError::Harness(e.to_string()))?;
    let mut env = config.env.clone();
    env.retain(|(name, _)| !name.starts_with("CROWBAR_MCP_") && name != crate::actions::ENV_THREAD_ID);
    if !options.unsaved
        && let Some(tid) = &options.thread_id
    {
        env.push((crate::actions::ENV_THREAD_ID.into(), tid.clone()));
        if let Some(display) = &options.wayland_display {
            env.push(("WAYLAND_DISPLAY".into(), display.to_string_lossy().into_owned()));
        }
    }
    let cmd = config.command(&args(config, options.limited.is_some()), &env, SCRUB);
    let mut process = HarnessProcess::launch(&config.name, cmd, options.cgroup_dir.as_deref())?;
    process.require_json();
    process.queue_line(&initialize());
    Ok(Box::new(Codex {
        process,
        in_cgroup: options.cgroup_dir.is_some(),
        unsaved: options.unsaved,
        protocol: Protocol {
            background_compaction: options.background_compaction,
            limited: options.limited.map(review::Limited::new),
            instance: config.id.clone(),
            store,
            account: options.session_continuation_key,
            non_archive_unflushed: true,
            ..Default::default()
        },
    }))
}

struct Codex {
    process: HarnessProcess,
    in_cgroup: bool,
    unsaved: bool,
    protocol: Protocol,
}

#[derive(Default)]
struct Protocol {
    background_compaction: Option<bool>,
    limited: Option<review::Limited>,
    bridge_start: review::BridgeStart,
    checked_prompt: Option<(String, PromptCheck)>,
    launch: Option<LaunchSession>,
    initialized: bool,
    instance: String,
    store: String,
    account: Option<String>,
    sequence: u64,
    pending: HashMap<u64, Pending>,
    events: Vec<Event>,
    models: Vec<Model>,
    extras: Extras,
    noted_planning: Option<(String, bool)>,
    thread: String,
    cwd: String,
    session: Option<String>,
    loading: Option<String>,
    fork: Option<crate::harness::NativeFork>,
    fork_candidate: Option<String>,
    discarding_fork: Option<ForkDiscard>,
    deferred_archive: Option<String>,
    background_archives: HashMap<u64, BackgroundArchive>,
    unflushed_fork_archives: Vec<String>,
    abandoned_fork_archives: Vec<String>,
    fork_archive_unflushed: bool,
    non_archive_unflushed: bool,
    exited: bool,
    forked: bool,
    model: Option<String>,
    effort: Option<EffortSelector>,
    mode: String,
    requested: String,
    access: Option<Access>,
    copies: copies::Copies,
    work: Option<Work>,
    probes: VecDeque<Work>,
    turn: Option<u64>,
    turn_id: Option<String>,
    completed_turn: Option<(u64, String)>,
    stopping: bool,
    offline: failure::Offline,
    requests: HashMap<u64, Request>,
    children: HashMap<String, HelperSession>,
    answer_end: AnswerEnd,
    streamed: HashSet<(String, String)>,
    items: HashMap<(String, String), Value>,
    commands: commands::Commands,
    completed: HashSet<(String, String)>,
    history: SessionHistory,
    cursors: HashSet<String>,
    child_turns: HashMap<String, HelperTurn>,
    unclaimed_turns: HashMap<String, HelperTurn>,
    ended_helpers: HashMap<String, Option<u64>>,
    instructions: GivenInstructions,
    configured_instructions: Option<String>,
    instruction_change: Option<String>,
}

#[derive(Default)]
enum AnswerEnd {
    #[default]
    Paragraph,
    Line,
    Text,
    Question,
    QuestionLine,
}

#[derive(Clone, Copy)]
enum PendingHelper {
    Direct(u64),
    Inherited(u64),
    Unverified(u64),
}

impl PendingHelper {
    fn id(self) -> u64 {
        match self {
            Self::Direct(id) | Self::Inherited(id) | Self::Unverified(id) => id,
        }
    }
}

struct HelperSession {
    parent: String,
    turn: Option<u64>,
    input: Option<HelperInput>,
    pending: Option<PendingHelper>,
    answer_end: AnswerEnd,
}

impl HelperSession {
    fn launch(&self) -> crate::harness::SubagentLaunch {
        crate::harness::SubagentLaunch {
            turn: self.turn,
            pending: self.pending.map(PendingHelper::id),
            ..Default::default()
        }
    }
}

struct HelperInput {
    sender: String,
    turn: u64,
    pending: Option<u64>,
    call: String,
    consumed: bool,
}

struct HelperTurn {
    run: u64,
    stop_notice: Option<(String, String)>,
    stop_refused: bool,
    id: String,
    parent_turn: Option<u64>,
    stopping: bool,
    offline: failure::Offline,
    ended: Option<HelperEnd>,
    early_answer: String,
}

type HelperEnd = (&'static str, Option<String>);

fn helper_end(outcome: crate::harness::TurnOutcome) -> HelperEnd {
    match outcome {
        crate::harness::TurnOutcome::Done => ("done", None),
        crate::harness::TurnOutcome::Stopped => ("stopped", None),
        crate::harness::TurnOutcome::Failed(failure) => ("failed", Some(failure.message)),
    }
}

impl HelperTurn {
    fn new(id: &str, parent_turn: Option<u64>) -> Self {
        Self {
            run: crate::harness::SubagentLaunch::next_id(),
            stop_notice: None,
            stop_refused: false,
            id: id.into(),
            parent_turn,
            stopping: false,
            offline: failure::Offline::default(),
            ended: None,
            early_answer: String::new(),
        }
    }
}

struct BackgroundArchive {
    session_id: String,
    deadline: Instant,
}

enum DiscardPhase {
    AwaitingForkReply { open_id: u64 },
    AwaitingApproval { session_id: String },
    Archiving { session_id: String, request_id: u64 },
}

struct ForkDiscard {
    phase: DiscardPhase,
    message: Failure,
    after: AfterDiscard,
    deadline: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterDiscard {
    Fail,
    StopForAccess,
    /// Opens a new session with the thread's history.
    Reopen,
}

impl ForkDiscard {
    fn session_id(&self) -> Option<&str> {
        match &self.phase {
            DiscardPhase::AwaitingForkReply { .. } => None,
            DiscardPhase::AwaitingApproval { session_id } | DiscardPhase::Archiving { session_id, .. } => {
                Some(session_id.as_str())
            }
        }
    }

    fn pending_id(&self) -> Option<u64> {
        match self.phase {
            DiscardPhase::AwaitingForkReply { open_id } => Some(open_id),
            DiscardPhase::AwaitingApproval { .. } => None,
            DiscardPhase::Archiving { request_id, .. } => Some(request_id),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiscardEnd {
    Done,
    Refused,
    NoCandidate,
    Failed,
    TimedOut,
    Exited,
}

#[derive(Deserialize)]
struct Frame {
    id: Option<Value>,
    method: Option<String>,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    result: Value,
    error: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    id: String,
    display_name: String,
    #[serde(default)]
    is_default: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    supported_reasoning_efforts: Vec<Level>,
    default_reasoning_effort: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Level {
    reasoning_effort: String,
}

impl Model {
    fn efforts(&self) -> Vec<EffortOption> {
        self.supported_reasoning_efforts
            .iter()
            .map(|l| EffortOption {
                id: l.reasoning_effort.clone(),
                name: l.reasoning_effort.clone(),
            })
            .collect()
    }
}

enum Pending {
    Suggestion(u64, String),
    Models,
    Extra(&'static str),
    Compaction,
    Account,
    Config,
    Features(Box<Access>),
    Requirements(Box<Access>),
    Hooks(Box<Access>),
    Scope,
    ForkScope,
    ForkTurns,
    ForkGoal(Box<Value>),
    Open,
    LimitedFeatures(Box<Value>),
    LimitedTools(Box<Value>),
    History,
    Turn(u64),
    Instructions(Box<Value>),
    InCopy(Box<Value>),
    Compact(u64),
    Settings(u64, extras::SettingsChange),
    Steer(u64, String),
    SteerHelper(u64, String),
    StopHelper(String, u64),
    StopNotice,
    Interrupt,
    Unsubscribe,
    DiscardFork,
    BackgroundDiscard,
}

enum Work {
    Probe(String),
    Effort(EffortTarget),
    Open {
        turn: u64,
        servers: Vec<McpServerSpec>,
        recovered: bool,
    },
    CheckPrompt(PromptCheck),
    Send {
        message: String,
        input: Value,
    },
    History,
}

impl Protocol {
    fn answer_end(&mut self, sid: &str) -> &mut AnswerEnd {
        match self.children.get_mut(sid) {
            Some(helper) => &mut helper.answer_end,
            None => &mut self.answer_end,
        }
    }

    fn next(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    fn catalog(&self) -> ModelCatalog {
        ModelCatalog {
            supported: true,
            efforts: self
                .models
                .iter()
                .filter(|m| !m.hidden)
                .map(|m| (m.id.clone(), m.efforts()))
                .collect(),
            switches: self
                .models
                .iter()
                .filter(|m| !m.hidden)
                .filter_map(|m| Some((m.id.clone(), self.extras.offers(&m.id)?)))
                .collect(),
            models: self
                .models
                .iter()
                .filter(|m| !m.hidden)
                .map(|m| ModelOption {
                    auto_unavailable: false,
                    id: m.id.clone(),
                    name: m.display_name.clone(),
                    provider: None,
                })
                .collect(),
            default_model: self.models.iter().find(|m| m.is_default).map(|m| m.id.clone()),
            modes: self.access.as_ref().map_or_else(Vec::new, Access::modes),
            forbidden: self.access.as_ref().map_or_else(Vec::new, Access::forbidden),
            access_source: self.access.as_ref().and_then(Access::source),
            requires_mode: self.access.as_ref().is_some_and(Access::requires_mode),
        }
    }

    fn select_model(&mut self, model: Option<String>, effort: Option<&str>) {
        self.effort = self
            .models
            .iter()
            .find(|m| Some(&m.id) == model.as_ref())
            .map(|m| EffortSelector {
                options: m.efforts(),
                current: effort
                    .or(m.default_reasoning_effort.as_deref())
                    .unwrap_or_default()
                    .into(),
            });
        self.extras.select_model(model.as_deref());
        self.model = model;
    }

    fn discard_timeout(&self) -> Option<Duration> {
        self.discarding_fork
            .as_ref()
            .map(|discard| discard.deadline.saturating_duration_since(Instant::now()))
    }

    fn discard_timed_out(&self) -> bool {
        self.discarding_fork
            .as_ref()
            .is_some_and(|discard| Instant::now() >= discard.deadline)
    }

    fn background_archive_timeout(&self) -> Option<Duration> {
        let now = Instant::now();
        self.background_archives
            .values()
            .map(|archive| archive.deadline.saturating_duration_since(now))
            .min()
    }

    fn background_archive_timed_out(&self) -> bool {
        let now = Instant::now();
        self.background_archives.values().any(|archive| now >= archive.deadline)
    }

    fn insert_background_archive(&mut self, request_id: u64, session_id: String) {
        self.background_archives.insert(
            request_id,
            BackgroundArchive {
                session_id,
                deadline: Instant::now() + FORK_ARCHIVE_TIMEOUT,
            },
        );
    }

    fn note_planning(&mut self) {
        let planning = self.session.clone().zip(self.extras.planning());
        if planning != self.noted_planning
            && let Some((session_id, on)) = planning.clone()
        {
            self.events.push(Event::PlanningChanged {
                thread_id: self.thread.clone(),
                session_id,
                on,
            });
            self.noted_planning = planning;
        }
    }

    fn push_unflushed_fork_archive(&mut self, session_id: String) {
        if !self
            .unflushed_fork_archives
            .iter()
            .any(|existing| fork::same_thread_id(existing, &session_id))
        {
            self.unflushed_fork_archives.push(session_id);
        }
    }

    fn push_abandoned_fork_archive(&mut self, session_id: String) {
        if !self
            .abandoned_fork_archives
            .iter()
            .any(|existing| fork::same_thread_id(existing, &session_id))
        {
            self.abandoned_fork_archives.push(session_id);
        }
    }

    fn prune_open_pending(&mut self) {
        self.bridge_start = review::BridgeStart::default();
        self.pending.retain(|_, task| {
            !matches!(
                task,
                Pending::Open
                    | Pending::ForkScope
                    | Pending::ForkTurns
                    | Pending::ForkGoal(_)
                    | Pending::Instructions(_)
                    | Pending::InCopy(_)
                    | Pending::LimitedFeatures(_)
                    | Pending::LimitedTools(_)
            )
        });
    }

    fn prune_session_pending(&mut self) {
        self.bridge_start = review::BridgeStart::default();
        self.pending.retain(|_, task| {
            !matches!(
                task,
                Pending::Models
                    | Pending::Account
                    | Pending::Config
                    | Pending::Features(_)
                    | Pending::Requirements(_)
                    | Pending::Hooks(_)
                    | Pending::Scope
                    | Pending::History
                    | Pending::Open
                    | Pending::ForkScope
                    | Pending::ForkTurns
                    | Pending::ForkGoal(_)
                    | Pending::Instructions(_)
                    | Pending::InCopy(_)
                    | Pending::LimitedFeatures(_)
                    | Pending::LimitedTools(_)
            )
        });
    }

    fn take_discard(&mut self) -> Option<ForkDiscard> {
        let discard = self.discarding_fork.take()?;
        if let Some(id) = discard.pending_id() {
            self.pending.remove(&id);
        }
        Some(discard)
    }

    fn clear_discard(&mut self) {
        let _ = self.take_discard();
    }

    fn fail(&mut self, failure: impl Into<Failure>) {
        let thread_id = self.thread.clone();
        let failure = failure.into();
        self.loading = None;
        self.fork = None;
        self.fork_candidate = None;
        self.bridge_start = review::BridgeStart::default();
        self.clear_discard();
        let event = match self.work.take() {
            Some(Work::Probe(cwd)) => Event::ModelsProbed {
                cwd,
                result: Err(failure.message),
            },
            Some(Work::Effort(target)) => Event::EffortsProbed {
                target,
                result: Err(failure.message),
            },
            Some(Work::Open { turn, .. } | Work::CheckPrompt(PromptCheck { turn, .. })) => {
                self.launch = None;
                Event::SessionFailed {
                    thread_id,
                    turn,
                    failure,
                    no_models: false,
                }
            }
            Some(Work::History) => Event::HistoryLoadFailed {
                thread_id,
                message: failure.message,
            },
            Some(Work::Send { .. }) => {
                self.finish(TurnOutcome::Failed(failure.refused_prompt()));
                return;
            }
            None => {
                self.finish(TurnOutcome::Failed(failure));
                return;
            }
        };
        self.events.push(event);
    }

    fn assign_helpers(&mut self, pending: u64, owner: Option<u64>, parent: Option<u64>) {
        if parent == Some(pending) {
            return;
        }
        let owner = owner.or_else(|| {
            self.children.values().find_map(|helper| match helper.pending {
                Some(PendingHelper::Direct(id)) if id == pending => helper.turn,
                _ => None,
            })
        });
        if owner.is_none() && parent.is_none() {
            for helper in self.children.values_mut() {
                if matches!(helper.pending, Some(PendingHelper::Direct(id)) if id == pending) {
                    helper.pending = Some(PendingHelper::Unverified(pending));
                }
            }
            return;
        }
        let mut launchers = HashMap::new();
        for (sid, helper) in &mut self.children {
            if let Some(input) = helper.input.as_mut().filter(|i| i.pending == Some(pending)) {
                input.pending = parent;
                input.turn = owner.unwrap_or(input.turn);
            }
            if helper.pending.map(PendingHelper::id) == Some(pending) {
                launchers.insert(sid.clone(), helper.parent.clone());
                helper.pending = parent.map(PendingHelper::Inherited);
                helper.turn = owner.or(helper.turn);
                if let Some(ended) = self.ended_helpers.get_mut(sid) {
                    *ended = helper.turn;
                }
                if let Some(turn) = self.child_turns.get_mut(sid) {
                    turn.parent_turn = helper.turn;
                }
            }
        }
        self.events.push(Event::SubagentOwner {
            thread_id: self.thread.clone(),
            pending,
            parent,
            turn: owner,
            launchers,
        });
    }

    fn report_early_helpers(&mut self) {
        let pending: HashSet<_> = self
            .children
            .values()
            .filter_map(|helper| match helper.pending {
                Some(PendingHelper::Direct(id)) => Some(id),
                _ => None,
            })
            .collect();
        for id in pending {
            self.assign_helpers(id, None, None);
        }
    }

    fn finish(&mut self, outcome: TurnOutcome) {
        let Some(turn) = self.turn.take() else { return };
        self.report_early_helpers();
        self.pending.retain(|_, task| {
            if let Pending::Steer(steer, _) = task {
                self.events.push(Event::SteerUncertain { steer: *steer });
                return false;
            }
            true
        });
        self.extras.last_usage_turn = self.turn_id.take().filter(|_| matches!(outcome, TurnOutcome::Done));
        self.completed_turn = self.extras.last_usage_turn.clone().map(|id| (turn, id));
        self.work = None;
        self.launch = None;
        self.stopping = false;
        self.withdraw_parent();
        self.events.push(Event::PromptFinished {
            thread_id: self.thread.clone(),
            turn,
            outcome,
        });
    }

    fn live_helper(&self, sid: &str) -> Option<&HelperTurn> {
        let helper = self.child_turns.get(sid)?;
        if helper.id.is_empty()
            || self.session.as_deref() == Some(sid)
            || !self.children.contains_key(sid)
            || self.ended_helpers.contains_key(sid)
        {
            return None;
        }
        Some(helper)
    }

    fn helper_controls_changed(&mut self, sid: String) {
        self.events.push(Event::SubagentUpdated {
            thread_id: self.thread.clone(),
            harness_subagent_id: sid,
            title: None,
            state: None,
            error: None,
            launch: None,
        });
    }

    /// Records that this Codex version lacks `ability` and stops offering it.
    /// Tells the person once when nothing else would.
    fn lose(&mut self, ability: Ability) {
        if !self.extras.lose(ability) || self.thread.is_empty() {
            return;
        }
        if self.limited.is_none() {
            self.events.push(self.extras.commands(Some(&self.thread)));
        }
        if ability == Ability::Steering {
            let active = self
                .child_turns
                .keys()
                .filter(|sid| self.live_helper(sid).is_some_and(|helper| !helper.stopping))
                .cloned()
                .collect::<Vec<_>>();
            for sid in active {
                self.helper_controls_changed(sid);
            }
        }
        if ability == Ability::Fast {
            self.events.push(Event::CatalogUpdated {
                thread_id: self.thread.clone(),
                catalog: Some(self.catalog()),
                current_model: None,
                current_mode: None,
                effort_changed: false,
            });
            self.events.push(Event::SwitchesChanged {
                thread_id: self.thread.clone(),
                typed: false,
                note: None,
            });
        }
        if ability.silent() {
            self.events.push(Event::NoteOnce {
                thread_id: self.thread.clone(),
                text: ability.missing(),
            });
        }
    }

    fn note(&mut self, text: &str) {
        self.events.push(Event::UnknownUpdate {
            thread_id: self.thread.clone(),
            plain_text: text.into(),
            raw_json: "{}".into(),
        });
    }
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str, Failure> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Codex omitted {key}.").into())
}

fn input(context: Option<&str>, attachments: PromptAttachments<'_>, message: &str) -> Value {
    let mut blocks = Vec::new();
    if let Some(text) = context.filter(|s| !s.is_empty()) {
        blocks.push(json!({"type":"text","text":text}));
    }
    for image in attachments.images {
        blocks.push(json!({"type":"image","url":format!("data:{};base64,{}",image.mime_type,image.data_base64)}));
    }
    if !message.is_empty() {
        blocks.push(json!({"type":"text","text":message}));
    }
    Value::Array(blocks)
}

impl Harness for Codex {
    fn keeps_model_connection(&self) -> bool {
        true
    }

    fn pid(&self) -> Option<u32> {
        Some(self.process.pid())
    }
    fn start_time(&self) -> Option<u64> {
        Some(self.process.started())
    }
    fn group_handle(&self) -> Option<std::sync::Arc<crate::sys::GroupHandle>> {
        self.process.group.clone()
    }

    fn stdout_fd(&self) -> Option<RawFd> {
        Some(self.process.stdout_fd())
    }
    fn stdin_fd(&self) -> Option<RawFd> {
        self.process.stdin_fd()
    }
    fn wants_write(&self) -> bool {
        self.process.wants_write()
    }
    fn on_writable(&mut self) -> bool {
        if !self.process.on_writable() {
            if self.protocol.discarding_fork.is_some() {
                self.finish_fork_discard(DiscardEnd::Exited);
                self.push_exited();
            } else if self.protocol.limited.is_some() && !self.protocol.initialized {
                self.push_exited();
            }
            return false;
        }
        if !self.process.wants_write() {
            self.protocol.fork_archive_unflushed = false;
            self.protocol.non_archive_unflushed = false;
            self.protocol.unflushed_fork_archives.clear();
        }
        true
    }
    fn on_readable(&mut self) -> Vec<Event> {
        if matches!(self.protocol.events.last(), Some(Event::Exited)) {
            return std::mem::take(&mut self.protocol.events);
        }
        let mut lines = Vec::new();
        let exit = self.process.read_messages(|line| lines.push(line));
        for line in lines {
            match serde_json::from_value::<Frame>(line) {
                Ok(frame) => {
                    self.receive(frame);
                    if matches!(self.protocol.events.last(), Some(Event::Exited)) {
                        break;
                    }
                }
                Err(_) => {
                    self.finish_fork_discard(DiscardEnd::Exited);
                    self.process.refuse(MALFORMED);
                    self.push_exited();
                    break;
                }
            }
        }
        if exit {
            self.finish_fork_discard(DiscardEnd::Exited);
            self.push_exited();
        } else if self.protocol.discard_timed_out() {
            self.finish_fork_discard(DiscardEnd::TimedOut);
        } else if self.protocol.bridge_start.timed_out()
            && let Some(limited) = &self.protocol.limited
        {
            let failure = limited.tools_failure();
            self.protocol.fail(failure);
        }
        if !matches!(self.protocol.events.last(), Some(Event::Exited)) && self.protocol.background_archive_timed_out() {
            self.finish_fork_discard(DiscardEnd::Exited);
            let mut drained: Vec<(u64, BackgroundArchive)> = self.protocol.background_archives.drain().collect();
            drained.sort_by_key(|(id, _)| *id);
            for (id, archive) in drained {
                self.protocol.pending.remove(&id);
                self.protocol.push_abandoned_fork_archive(archive.session_id);
            }
            self.process.refuse(NO_ANSWER);
            self.push_exited();
        }
        std::mem::take(&mut self.protocol.events)
    }
    fn fault(&self) -> Option<&'static str> {
        self.process.fault()
    }
    fn has_exited(&mut self) -> bool {
        self.process.has_exited()
    }
    fn kill_tree(self: Box<Self>, keep_pids: &[u32]) {
        self.process.kill_tree(keep_pids);
    }
    fn finish_kill(self: Box<Self>, _: &[u32]) {
        self.process.finish_kill();
    }
    fn prepare_stop(&mut self) {
        if self.process.stdin_fd().is_none() {
            return;
        }
        if self.protocol.fork_archive_unflushed && !self.protocol.non_archive_unflushed {
            let ok = self.process.on_writable();
            if ok && !self.process.wants_write() {
                self.protocol.fork_archive_unflushed = false;
                self.protocol.unflushed_fork_archives.clear();
            }
        }
        self.process.close_stdin();
    }
    fn stop(mut self: Box<Self>) -> Vec<Departing> {
        self.prepare_stop();
        self.process.stop().into_iter().collect()
    }
    fn is_initialized(&self) -> bool {
        self.protocol.initialized
    }
    fn has_pending_events(&self) -> bool {
        !self.protocol.events.is_empty()
            || self.protocol.discard_timed_out()
            || self.protocol.background_archive_timed_out()
            || self.protocol.bridge_start.timed_out()
    }
    fn next_timeout(&self) -> Option<Duration> {
        [
            self.protocol.discard_timeout(),
            self.protocol.background_archive_timeout(),
            self.protocol.bridge_start.timeout(),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    fn is_in_cgroup(&self) -> bool {
        self.in_cgroup
    }
    fn capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            supports_modes: true,
            supports_steering: true,
            supports_load_session: true,
            supports_prompt_images: true,
            ..Default::default()
        }
    }
    fn session_for_thread(&self, tid: &str) -> Option<&str> {
        self.protocol.session.as_deref().filter(|_| self.protocol.thread == tid)
    }
    fn thread_for_session(&self, sid: &str) -> Option<&str> {
        (self.protocol.session.as_deref() == Some(sid)).then_some(&self.protocol.thread)
    }
    fn is_loading_session(&self, sid: &str) -> bool {
        self.protocol.loading.as_deref() == Some(sid)
    }
    fn is_subagent_session(&self, sid: &str) -> bool {
        self.protocol.children.contains_key(sid)
    }
    fn own_session_ids(&self) -> Vec<String> {
        self.protocol
            .session
            .as_deref()
            .into_iter()
            .chain(self.protocol.loading.as_deref())
            .chain(self.protocol.fork_candidate.as_deref())
            .chain(self.protocol.discarding_fork.as_ref().and_then(ForkDiscard::session_id))
            .chain(self.protocol.deferred_archive.as_deref())
            .chain(
                self.protocol
                    .background_archives
                    .values()
                    .map(|archive| archive.session_id.as_str()),
            )
            .chain(self.protocol.unflushed_fork_archives.iter().map(String::as_str))
            .chain(self.protocol.abandoned_fork_archives.iter().map(String::as_str))
            .chain(self.protocol.children.keys().map(String::as_str))
            .map(str::to_string)
            .collect()
    }
    fn launcher_of(&self, sid: &str) -> Option<&str> {
        self.protocol.children.get(sid).map(|helper| helper.parent.as_str())
    }
    fn retired_turn_of(&self, _: &str) -> Option<u64> {
        None
    }
    fn session_current_model(&self, sid: &str) -> Option<&str> {
        self.thread_for_session(sid).and(self.protocol.model.as_deref())
    }
    fn session_current_mode(&self, sid: &str) -> Option<&str> {
        self.thread_for_session(sid).map(|_| self.protocol.mode.as_str())
    }
    fn session_effort(&self, sid: &str) -> Option<&EffortSelector> {
        self.thread_for_session(sid).and(self.protocol.effort.as_ref())
    }
    fn session_switches(&self, sid: &str) -> Option<Switches> {
        self.thread_for_session(sid).map(|_| self.protocol.extras.switches())
    }
    fn prepare_access(&mut self, mode: &str, launch: Option<LaunchSession>) {
        self.protocol.requested = if launch.as_ref().is_some_and(|s| s.configured_access) {
            crowbar_protocol::lever::CONFIGURED_ACCESS.into()
        } else {
            mode.into()
        };
        self.protocol.launch = launch;
        self.protocol.checked_prompt = None;
    }
    fn prepare_copy(&mut self, copy: &ProjectCopy) {
        self.protocol.copies.add(&copy.working.path, &copy.source.path);
    }
    fn prepare_prompt_access(&mut self, check: PromptCheck) -> std::task::Poll<()> {
        self.protocol.checked_prompt = None;
        self.protocol.work = Some(Work::CheckPrompt(check));
        self.config();
        std::task::Poll::Pending
    }
    fn planning(&self) -> Option<bool> {
        self.protocol.extras.planning()
    }
    fn bridge_requires_confirmation(&self) -> Option<bool> {
        Some(!self.protocol.access.as_ref().is_some_and(Access::full_access))
    }
    fn session_continuation_key(&self) -> Option<&str> {
        self.protocol.account.as_deref()
    }
    fn store_identity(&self) -> Option<&str> {
        (!self.protocol.store.is_empty()).then_some(self.protocol.store.as_str())
    }
    fn opening_session(&self) -> bool {
        matches!(self.protocol.work, Some(Work::Open { .. } | Work::CheckPrompt(_)))
    }
    fn allows_fresh_fallback(&self) -> bool {
        false
    }
    fn prepare_fork(&mut self, history: Option<crate::harness::NativeFork>) {
        self.protocol.fork = history;
    }
    fn prepare_instructions(&mut self, given: GivenInstructions) -> Result<(), String> {
        self.protocol.instructions = given;
        Ok(())
    }
    fn forked_session(&self, session: &str) -> bool {
        self.protocol.forked && self.protocol.session.as_deref() == Some(session)
    }
    fn same_session_id(&self, a: &str, b: &str) -> bool {
        fork::same_thread_id(a, b)
    }
    fn has_unresolved_session_open(&self) -> bool {
        matches!(
            self.protocol.discarding_fork.as_ref().map(|d| &d.phase),
            Some(DiscardPhase::AwaitingForkReply { .. })
        ) || (self.protocol.loading.is_none()
            && self.protocol.fork_candidate.is_none()
            && self.protocol.pending.values().any(|task| matches!(task, Pending::Open)))
    }
    fn pending_fork_discard(&self) -> Option<&str> {
        match self.protocol.discarding_fork.as_ref() {
            Some(ForkDiscard {
                phase: DiscardPhase::AwaitingApproval { session_id },
                ..
            }) => Some(session_id.as_str()),
            _ => self
                .protocol
                .fork_candidate
                .as_deref()
                .or(self.protocol.deferred_archive.as_deref()),
        }
    }
    fn pending_fork_discards(&self) -> Vec<String> {
        let mut ids = Vec::new();
        let mut push = |sid: &str| {
            if !ids.iter().any(|existing: &String| fork::same_thread_id(existing, sid)) {
                ids.push(sid.to_string());
            }
        };
        if let Some(sid) = self.protocol.fork_candidate.as_deref() {
            push(sid);
        }
        if let Some(sid) = self.protocol.discarding_fork.as_ref().and_then(ForkDiscard::session_id) {
            push(sid);
        }
        if let Some(sid) = self.protocol.deferred_archive.as_deref() {
            push(sid);
        }
        let mut background: Vec<(u64, &str)> = self
            .protocol
            .background_archives
            .iter()
            .map(|(id, archive)| (*id, archive.session_id.as_str()))
            .collect();
        background.sort_by_key(|(id, _)| *id);
        for (_, sid) in background {
            push(sid);
        }
        for sid in &self.protocol.unflushed_fork_archives {
            push(sid);
        }
        for sid in &self.protocol.abandoned_fork_archives {
            push(sid);
        }
        ids
    }
    fn pending_fork_discards_on_stop(&self) -> Vec<String> {
        let mut ids = Vec::new();
        let mut push = |sid: &str| {
            if !ids.iter().any(|existing: &String| fork::same_thread_id(existing, sid)) {
                ids.push(sid.to_string());
            }
        };
        if let Some(sid) = self.protocol.fork_candidate.as_deref() {
            push(sid);
        }
        if let Some(discard) = self.protocol.discarding_fork.as_ref() {
            match &discard.phase {
                DiscardPhase::AwaitingApproval { session_id } => push(session_id),
                DiscardPhase::Archiving { session_id, .. } if self.protocol.fork_archive_unflushed => push(session_id),
                DiscardPhase::AwaitingForkReply { .. } | DiscardPhase::Archiving { .. } => {}
            }
        }
        if let Some(sid) = self.protocol.deferred_archive.as_deref() {
            push(sid);
        }
        if self.protocol.fork_archive_unflushed {
            let mut background: Vec<(u64, &str)> = self
                .protocol
                .background_archives
                .iter()
                .map(|(id, archive)| (*id, archive.session_id.as_str()))
                .collect();
            background.sort_by_key(|(id, _)| *id);
            for (_, sid) in background {
                push(sid);
            }
            for sid in &self.protocol.unflushed_fork_archives {
                push(sid);
            }
        }
        for sid in &self.protocol.abandoned_fork_archives {
            push(sid);
        }
        ids
    }
    fn clear_deferred_fork_discards(&mut self) {
        self.protocol.fork_candidate = None;
        self.protocol.deferred_archive = None;
        self.protocol.unflushed_fork_archives.clear();
        self.protocol.abandoned_fork_archives.clear();
    }
    fn take_abandoned_fork_archives(&mut self) -> Vec<String> {
        std::mem::take(&mut self.protocol.abandoned_fork_archives)
    }
    fn resolve_fork_discard(&mut self, session_id: &str, allowed: bool) {
        if let Some(ForkDiscard {
            phase: DiscardPhase::AwaitingApproval { session_id: expected },
            ..
        }) = self.protocol.discarding_fork.as_ref()
            && expected == session_id
        {
            if !allowed {
                self.finish_fork_discard(DiscardEnd::Refused);
                return;
            }
            if self.protocol.discard_timed_out() {
                let Some(discard) = self.protocol.take_discard() else {
                    return;
                };
                self.protocol.fork = None;
                if discard.after == AfterDiscard::StopForAccess {
                    self.protocol.deferred_archive = Some(session_id.to_string());
                    self.stop_for_access(discard.message);
                } else {
                    self.protocol.fail(discard.message);
                    if self.can_start_background_archive() {
                        let request_id = self.queue_fork_archive(session_id, Some(Pending::BackgroundDiscard));
                        self.protocol
                            .insert_background_archive(request_id, session_id.to_string());
                    } else {
                        self.protocol.deferred_archive = Some(session_id.to_string());
                    }
                }
                return;
            }
            let request_id = self.queue_fork_archive(session_id, Some(Pending::DiscardFork));
            if let Some(discard) = self.protocol.discarding_fork.as_mut() {
                discard.phase = DiscardPhase::Archiving {
                    session_id: session_id.to_string(),
                    request_id,
                };
            }
            return;
        }
        if self.protocol.fork_candidate.as_deref() == Some(session_id) {
            self.protocol.fork_candidate = None;
            if allowed {
                if !self.protocol.non_archive_unflushed
                    && !self.protocol.exited
                    && self.process.stdin_fd().is_some()
                    && !self.process.wants_write()
                {
                    let _ = self.queue_fork_archive(session_id, None);
                } else {
                    self.protocol.push_abandoned_fork_archive(session_id.to_string());
                }
            }
            return;
        }
        if self.protocol.deferred_archive.as_deref() == Some(session_id) {
            if !allowed {
                self.protocol.deferred_archive = None;
            } else if self.can_start_background_archive() {
                self.protocol.deferred_archive = None;
                let request_id = self.queue_fork_archive(session_id, Some(Pending::BackgroundDiscard));
                self.protocol
                    .insert_background_archive(request_id, session_id.to_string());
            }
        }
    }
    fn archive_orphan_session(&mut self, session_id: &str) -> bool {
        if !self.can_start_background_archive() {
            return false;
        }
        let request_id = self.queue_fork_archive(session_id, Some(Pending::BackgroundDiscard));
        self.protocol
            .insert_background_archive(request_id, session_id.to_string());
        if !self.process.on_writable() {
            self.protocol.pending.remove(&request_id);
            self.protocol.background_archives.remove(&request_id);
            self.protocol.fork_archive_unflushed = false;
            self.protocol.unflushed_fork_archives.clear();
            return false;
        }
        self.protocol.fork_archive_unflushed = self.process.wants_write();
        if !self.protocol.fork_archive_unflushed {
            self.protocol.unflushed_fork_archives.clear();
        }
        true
    }
    fn has_background_archive(&self) -> bool {
        !self.protocol.background_archives.is_empty()
    }
    fn ensure_session(&mut self, tid: &str, turn: u64, cwd: &str, existing: Option<&str>, servers: &[McpServerSpec]) {
        let p = &mut self.protocol;
        p.fork_candidate = None;
        p.deferred_archive = None;
        p.clear_discard();
        p.prune_session_pending();
        p.forked = false;
        if existing.is_some() || self.unsaved {
            p.fork = None;
        }
        tid.clone_into(&mut p.thread);
        cwd.clone_into(&mut p.cwd);
        p.work = Some(Work::Open {
            turn,
            servers: servers.to_vec(),
            recovered: false,
        });
        if existing == Some("") {
            p.fail("Another thread owns this session. Close it before continuing.");
            return;
        }
        p.loading = existing.map(str::to_string);
        p.cursors.clear();
        self.models(None);
    }
    fn load_session_history(&mut self, tid: &str, sid: &str, cwd: &str, _: &[McpServerSpec]) -> bool {
        let p = &mut self.protocol;
        if p.work.is_some() || p.turn.is_some() {
            return false;
        }
        tid.clone_into(&mut p.thread);
        cwd.clone_into(&mut p.cwd);
        p.loading = Some(sid.into());
        p.history = SessionHistory::default();
        p.cursors.clear();
        p.work = Some(Work::History);
        self.config();
        true
    }
    fn delete_session(&mut self, _: &str, _: &str) -> bool {
        false
    }
    fn detach_session(&mut self, tid: &str, _: Option<u64>) {
        self.forget_session(tid);
    }
    fn forget_session(&mut self, tid: &str) {
        if self.protocol.thread != tid {
            return;
        }
        self.cancel_suggestion();
        if let Some(sid) = self.protocol.session.take() {
            self.call("thread/unsubscribe", json!({"threadId":sid}), Pending::Unsubscribe);
        }
        self.protocol.fork_candidate = None;
        self.protocol.deferred_archive = None;
        self.protocol.clear_discard();
        self.protocol.prune_session_pending();
        self.protocol.forked = false;
        self.protocol.children.clear();
        self.protocol.child_turns.clear();
        self.protocol.unclaimed_turns.clear();
        self.protocol.ended_helpers.clear();
        self.protocol.commands = Default::default();
        self.protocol.withdraw(None);
        self.protocol.work = None;
        self.protocol.launch = None;
        self.protocol.checked_prompt = None;
        self.protocol.loading = None;
        self.protocol.fork = None;
        self.protocol.extras = Extras::default();
    }
    fn cancel_suggestion(&mut self) {
        let id = self
            .protocol
            .pending
            .iter()
            .find_map(|(id, task)| matches!(task, Pending::Suggestion(..)).then_some(*id));
        if let Some(id) = id {
            self.protocol.pending.remove(&id);
            self.call("thread/sample/cancel", json!({"requestId":id}), Pending::Interrupt);
        }
    }

    fn request_suggestion(&mut self, turn: u64) {
        let Some((_, expected)) = self.protocol.completed_turn.take().filter(|(n, _)| *n == turn) else {
            return;
        };
        if self.protocol.extras.lacks(Ability::Suggestions) {
            return;
        }
        let Some(session) = self.protocol.session.as_ref() else {
            return;
        };
        let params = json!({
            "threadId":session, "expectedTurnId":expected, "effort":"low",
            "prompt":"Predict the person's next message in their own voice. Return only that message in under 20 words. Use no tools. Return nothing if there is no clear next step."
        });
        self.call("thread/sample", params, Pending::Suggestion(turn, expected));
    }

    fn send_prompt(
        &mut self,
        _: &str,
        turn: u64,
        session: &str,
        context: Option<&str>,
        attachments: PromptAttachments<'_>,
        text: &str,
    ) {
        self.cancel_suggestion();
        let p = &mut self.protocol;
        p.turn = Some(turn);
        p.turn_id = None;
        p.extras.last_usage_turn = None;
        p.stopping = false;
        p.offline = failure::Offline::default();
        p.unclaimed_turns.clear();
        p.answer_end = AnswerEnd::default();
        p.streamed.clear();
        p.completed.clear();
        p.items.clear();
        let checked = p.checked_prompt.take();
        let matches = checked
            .as_ref()
            .is_some_and(|(sid, check)| sid == session && check.turn == turn);
        p.work = Some(Work::Send {
            message: text.into(),
            input: input(context, attachments, text),
        });
        if (p.launch.is_some() || checked.is_some()) && !matches {
            p.fail("The checked session changed before sending.");
        } else if p.limited.is_some() || matches {
            if let Err(message) = self.submit() {
                self.protocol.fail(message.refused_prompt());
            }
        } else {
            self.config();
        }
    }
    fn requires_steer_confirmation(&self) -> bool {
        true
    }
    fn can_steer(&self, sid: &str) -> bool {
        self.thread_for_session(sid).is_some()
            && self.protocol.turn_id.is_some()
            && !self.protocol.stopping
            && !self.protocol.extras.lacks(Ability::Steering)
    }
    fn steer(
        &mut self,
        _: &str,
        steer: u64,
        sid: &str,
        context: Option<&str>,
        attachments: PromptAttachments<'_>,
        text: &str,
    ) {
        let Some(expected) = self.protocol.turn_id.clone().filter(|_| self.can_steer(sid)) else {
            self.protocol.events.push(Event::SteerAnswered {
                steer,
                taken: Err("The turn ended.".into()),
            });
            return;
        };
        let mut blocks = input(context, attachments, text);
        if self.protocol.limited.is_none() {
            self.protocol.extras.add_skills(text, &mut blocks);
        }
        self.call(
            "turn/steer",
            json!({"threadId":sid,"expectedTurnId":expected,
            "input":blocks}),
            Pending::Steer(steer, expected),
        );
    }
    fn terminal_command<'a>(&self, call: &str, title: Option<&'a str>, _detail: Option<&'a str>) -> Option<&'a str> {
        title.filter(|_| self.protocol.commands.tracks(call))
    }

    fn stop_moved_command(&mut self, harness_call_id: &str) {
        if let Some(params) = self.protocol.commands.stop(harness_call_id) {
            self.call("thread/backgroundTerminals/terminate", params, Pending::Interrupt);
        }
    }
    fn subagent_controls(&self, sid: &str) -> Option<crowbar_protocol::lever::SubagentControls> {
        use crowbar_protocol::lever::SubagentControls;
        let helper = self.protocol.live_helper(sid)?;
        if helper.stopping {
            return Some(SubagentControls::stopping(helper.run));
        }
        let steer = !self.protocol.extras.lacks(Ability::Steering);
        let reason = match (helper.stop_refused, steer) {
            (false, true) => None,
            (true, true) => Some("Codex declined Stop for this subagent.".into()),
            (false, false) => Some(
                "Codex can’t take messages during this turn. If you stop this subagent, Lever can’t notify its parent."
                    .into(),
            ),
            (true, false) => Some("Codex can’t stop or message this subagent.".into()),
        };
        Some(SubagentControls {
            run: helper.run,
            stop: !helper.stop_refused,
            steer,
            stopping: false,
            reason,
        })
    }

    fn steer_subagent(&mut self, sid: &str, steer: u64, text: &str) -> bool {
        if !self.subagent_controls(sid).is_some_and(|c| c.steer) {
            return false;
        }
        let Some(helper) = self.protocol.child_turns.get(sid) else {
            return false;
        };
        let expected = helper.id.clone();
        self.call(
            "turn/steer",
            json!({"threadId":sid, "expectedTurnId":expected,
            "input":[{"type":"text","text":text}]}),
            Pending::SteerHelper(steer, expected),
        );
        true
    }

    fn stop_subagent(&mut self, sid: &str) -> bool {
        if !self.subagent_controls(sid).is_some_and(|c| c.stop) {
            return false;
        }
        let notice = self.protocol.stop_notice_target(sid);
        let Some(helper) = self.protocol.child_turns.get_mut(sid) else {
            return false;
        };
        helper.stopping = true;
        helper.stop_notice = notice;
        let pending = Pending::StopHelper(sid.into(), helper.run);
        let params = json!({"threadId":sid,"turnId":helper.id});
        self.call("turn/interrupt", params, pending);
        true
    }

    fn cancel_session(&mut self, sid: &str) {
        if let Some(helper) = self.protocol.child_turns.get_mut(sid) {
            helper.stopping = true;
            self.interrupt_helper(sid);
        } else if self.thread_for_session(sid).is_some() {
            self.protocol.stopping = true;
            self.interrupt();
        }
    }
    fn answer_permission(&mut self, handle: u64, answer: Option<&str>) -> bool {
        self.respond(handle, answer, None)
    }
    fn answer_question(&mut self, handle: u64, answers: &BTreeMap<String, String>) -> bool {
        self.respond(handle, None, Some(answers))
    }
    fn probing_models(&self) -> bool {
        matches!(self.protocol.work, Some(Work::Probe(_) | Work::Effort(_)))
    }
    fn probe_models(&mut self, cwd: &str) {
        self.protocol.probes.push_back(Work::Probe(cwd.into()));
        self.next_probe();
    }
    fn probe_efforts(&mut self, cwd: &str, model: &str) {
        self.protocol
            .probes
            .push_back(Work::Effort(EffortTarget::new(cwd, model)));
        self.next_probe();
    }
    fn take_new_probe_sessions(&mut self) -> Vec<String> {
        Vec::new()
    }
    fn set_session_model(&mut self, tid: &str, turn: Option<u64>, _: &str, model: &str) {
        self.protocol.select_model(Some(model.into()), None);
        self.protocol.events.push(Event::ModelSet {
            thread_id: tid.into(),
            turn,
            model: model.into(),
            catalog: None,
        });
        self.protocol.events.push(self.protocol.extras.commands(Some(tid)));
    }
    fn set_session_mode(&mut self, tid: &str, turn: Option<u64>, _: &str, mode: &str) {
        let p = &mut self.protocol;
        if turn.is_some() {
            mode.clone_into(&mut p.mode);
            p.events.push(Event::ModeSet {
                thread_id: tid.into(),
                turn,
            });
            return;
        }
        let requested = format!("choose:{mode}");
        let selected = p
            .access
            .as_ref()
            .ok_or_else(|| "Codex access is unknown.".into())
            .and_then(|a| a.select(&requested, &p.cwd));
        match selected {
            Ok(a) => {
                p.mode = a.id();
                p.requested = requested;
                p.access = Some(a);
                p.events.push(Event::ModeSet {
                    thread_id: tid.into(),
                    turn,
                });
            }
            Err(failure) => p.events.push(Event::ModeSetFailed {
                thread_id: tid.into(),
                turn,
                message: failure.message,
            }),
        }
    }
    fn set_session_effort(&mut self, tid: &str, turn: u64, _: &str, effort: &str) {
        let event = if let Some(e) = self.protocol.effort.as_mut().filter(|e| e.offers(effort)) {
            effort.clone_into(&mut e.current);
            Event::EffortSet {
                thread_id: tid.into(),
                turn,
            }
        } else {
            Event::EffortSetFailed {
                thread_id: tid.into(),
                turn,
                message: "This Model does not offer that effort.".into(),
            }
        };
        self.protocol.events.push(event);
    }
    fn set_session_switches(&mut self, tid: &str, turn: u64, _: &str, switches: &Switches) {
        let p = &mut self.protocol;
        p.extras.set_switches(switches);
        p.events.push(Event::SwitchesSet {
            thread_id: tid.into(),
            turn,
        });
        p.events.push(p.extras.commands(Some(tid)));
    }
    fn is_listing_sessions(&self) -> bool {
        false
    }
    fn abandon_list_sessions(&mut self) {}
    fn list_sessions(&mut self) -> bool {
        false
    }
    fn remember_tool_ids(&mut self, _: &str, _: Vec<String>) {}
    fn remember_subagents(&mut self, _: &str, sessions: HashMap<String, Option<u64>>) {
        let p = &mut self.protocol;
        for (sid, turn) in sessions {
            if !p.children.contains_key(&sid) {
                p.ended_helpers.insert(sid, turn);
            }
        }
    }
}

impl Protocol {
    fn report_efforts(&mut self, target: EffortTarget) {
        let efforts = self
            .models
            .iter()
            .find(|m| m.id == target.model)
            .map_or_else(Vec::new, Model::efforts);
        self.events.push(Event::EffortsProbed {
            target,
            result: Ok(efforts),
        });
    }
}

fn queue_non_archive(process: &mut HarnessProcess, protocol: &mut Protocol, value: &Value) {
    process.queue_line(value);
    protocol.non_archive_unflushed = true;
}

impl Codex {
    fn can_start_background_archive(&self) -> bool {
        self.protocol.initialized
            && !self.protocol.exited
            && self.process.stdin_fd().is_some()
            && !self.process.wants_write()
            && !self.protocol.non_archive_unflushed
            && self.protocol.work.is_none()
            && self.protocol.turn.is_none()
            && self.protocol.turn_id.is_none()
            && !self.protocol.stopping
            && self.protocol.child_turns.is_empty()
            && self.protocol.requests.is_empty()
            && self.protocol.background_archives.is_empty()
            && self.protocol.discarding_fork.is_none()
            && !matches!(self.protocol.events.last(), Some(Event::Exited))
    }

    pub(super) fn respond(
        &mut self,
        handle: u64,
        answer: Option<&str>,
        responses: Option<&BTreeMap<String, String>>,
    ) -> bool {
        let Some(req) = self.protocol.requests.remove(&handle) else {
            return false;
        };
        if matches!(req.kind, requests::Kind::Recover) {
            if answer == Some("once")
                && let Some(Work::Open { recovered, .. }) = &mut self.protocol.work
            {
                *recovered = true;
                self.protocol.loading = None;
                self.config();
            } else {
                self.protocol
                    .fail("The original Codex session could not be resumed. Your thread is still readable.");
            }
        } else {
            let result = req.answer(answer, responses);
            queue_non_archive(
                &mut self.process,
                &mut self.protocol,
                &json!({"id":req.id,"result":result}),
            );
        }
        true
    }
}

impl Protocol {
    pub(super) fn withdraw_parent(&mut self) {
        self.withdraw_for(None);
    }

    pub(super) fn withdraw_child(&mut self, sid: &str) {
        self.withdraw_for(Some(sid));
    }

    fn withdraw_for(&mut self, sid: Option<&str>) {
        self.requests.retain(|handle, req| {
            if req.child.as_deref() == sid {
                self.events.push(Event::PermissionWithdrawn { handle: *handle });
                return false;
            }
            true
        });
    }

    pub(super) fn withdraw(&mut self, id: Option<&Value>) {
        self.requests.retain(|handle, req| {
            let remove = id.is_none_or(|id| id == &req.id);
            if remove {
                self.events.push(Event::PermissionWithdrawn { handle: *handle });
            }
            !remove
        });
    }
}
