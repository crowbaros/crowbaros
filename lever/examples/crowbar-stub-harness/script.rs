use agent_client_protocol_schema::v1::{Implementation, PermissionOption, StopReason, ToolCallStatus, ToolKind};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

#[derive(Debug, Clone, Deserialize)]
pub(super) struct StubModel {
    pub(super) id: String,
    pub(super) name: String,
    /// The Model's effort levels. A session at it also offers `default`.
    #[serde(default)]
    pub(super) efforts: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct StubCommand {
    pub(super) name: String,
    #[serde(default)]
    pub(super) description: String,
    #[serde(default)]
    pub(super) hint: Option<String>,
}

/// The effort a session begins at, and goes back to at a Model that does not
/// offer the one it had.
pub(super) const DEFAULT_EFFORT: &str = "default";

#[derive(Debug, Clone, Deserialize)]
pub(super) struct StubExternalSession {
    pub(super) session_id: String,
    pub(super) cwd: String,
    #[serde(default)]
    pub(super) title: Option<String>,
    #[serde(default)]
    pub(super) updated_at: Option<String>,
    #[serde(default)]
    pub(super) is_subagent: bool,
    #[serde(default)]
    pub(super) parent_session_id: Option<String>,
    #[serde(default)]
    pub(super) history: Vec<Step>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ChangeAfterList {
    on_start: usize,
    sessions: Value,
    /// If true, the change is made after the listing is read and before its
    /// answer is sent, not after.
    #[serde(default)]
    before_answer: bool,
    /// Which of the process's listings it follows: the first by default.
    #[serde(default = "first_listing")]
    listing: u64,
}

fn first_listing() -> u64 {
    1
}

/// Replaces the sessions file as `change_after_list` says, if this process
/// and its `listed`th listing are the ones it names, `before` its answer or
/// after it.
pub(super) fn change_store_after_listing(script: &Script, before: bool, listed: u64) {
    if script
        .change_after_list
        .as_ref()
        .is_none_or(|c| c.before_answer != before || c.listing != listed)
    {
        return;
    }
    let (Some(change), Some(starts), Some(file)) =
        (&script.change_after_list, &script.touch_on_start, &script.sessions_file)
    else {
        return;
    };
    let started = std::fs::read_to_string(starts).map_or(0, |t| t.lines().count());
    if started != change.on_start {
        return;
    }
    if !before {
        // Wait briefly so the writer thread flushes the response before modifying the store.
        std::thread::sleep(Duration::from_millis(50));
    }
    let tmp = format!("{file}.tmp");
    if std::fs::write(&tmp, change.sessions.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, file);
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct Script {
    #[serde(default)]
    pub(super) agent_info: Option<Implementation>,
    /// A file the stub appends a line to each time it starts, as OpenCode
    /// writes to its own store whenever it opens it.
    #[serde(default)]
    pub(super) touch_on_start: Option<String>,
    /// A file the stub writes its process ID to as it starts.
    #[serde(default)]
    pub(super) pid_file: Option<String>,
    /// If true, the stub goes on running once its input closes, and through
    /// `SIGTERM`, as a harness that has work to put away, until it is killed.
    #[serde(default)]
    pub(super) linger_after_close: bool,
    /// If set, the process that starts this many times (as
    /// `touch_on_start` counts) fails every `session/list`.
    #[serde(default)]
    pub(super) fail_list_on_start: Option<usize>,
    /// A file the stub appends a line to as it answers each listing, as a
    /// running harness's own turn writes to its store meanwhile.
    #[serde(default)]
    pub(super) touch_on_list: Option<String>,
    #[serde(default)]
    pub(super) list_sessions: bool,
    /// If set, the sessions file is replaced with these sessions once the
    /// process that starts the `on_start`th time (as `touch_on_start` counts)
    /// has answered a listing: the store changes after the listing was taken.
    #[serde(default)]
    pub(super) change_after_list: Option<ChangeAfterList>,
    /// If set, the mode a session this process did not begin is reported in
    /// when it is loaded, as OpenCode reports its own default agent.
    #[serde(default)]
    pub(super) load_mode: Option<String>,
    /// If true, `session/list` goes unanswered once this process has taken
    /// a prompt, as a harness that is busy and never gets to it.
    #[serde(default)]
    pub(super) withhold_list_after_prompt: bool,
    #[serde(default)]
    pub(super) sessions_file: Option<String>,
    #[serde(default)]
    pub(super) external_sessions: Vec<StubExternalSession>,
    #[serde(default)]
    pub(super) list_page_size: Option<usize>,
    #[serde(default)]
    pub(super) load_session_error: Option<ScriptError>,
    #[serde(default)]
    pub(super) delete_session: bool,
    #[serde(default)]
    pub(super) delete_session_error: Option<ScriptError>,
    /// Fails the first `session/delete` for this session ID, then succeeds on retry.
    #[serde(default)]
    pub(super) delete_fail_once_for: Option<String>,
    /// Always fails `session/delete` for these session IDs.
    #[serde(default)]
    pub(super) delete_fail_for: Vec<String>,
    /// Waits this long before it answers `session/delete`, and goes on with
    /// its other work meanwhile.
    #[serde(default)]
    pub(super) delete_delay_ms: u64,
    #[serde(default = "default_true")]
    pub(super) load_session: bool,
    #[serde(default = "default_session_prefix")]
    pub(super) session_prefix: String,
    /// If set, the ID of every session, in place of the prefix and a count.
    #[serde(default)]
    pub(super) session_id: Option<String>,
    #[serde(default)]
    pub(super) initialize_error: Option<ScriptError>,
    #[serde(default)]
    pub(super) new_session_waits_for: Option<std::path::PathBuf>,
    #[serde(default)]
    pub(super) new_session_error: Option<ScriptError>,
    #[serde(default)]
    pub(super) new_session_error_until: Option<std::path::PathBuf>,
    /// Waits this long before it answers `session/new`.
    #[serde(default)]
    pub(super) new_session_delay_ms: u64,
    /// Models advertised via ACP `configOptions`.
    #[serde(default)]
    pub(super) models: Option<Vec<StubModel>>,
    /// Default Model value for new sessions (defaults to the first entry in `models`).
    #[serde(default)]
    pub(super) default_model: Option<String>,
    /// If true and `OPENCODE_DISABLE_FREE_MODELS=1` is set in the environment,
    /// `session/new` fails with OpenCode's `CatalogNotReady` error.
    #[serde(default)]
    pub(super) no_models_when_free_disabled: bool,
    /// The one working directory whose `session/new` offers Models: in any
    /// other, it fails with OpenCode's `CatalogNotReady` error.
    #[serde(default)]
    pub(super) models_only_in: Option<String>,
    /// If true, sends an `available_commands_update` notification right after `session/new`.
    #[serde(default)]
    pub(super) emit_available_commands: bool,
    /// The commands named in an `available_commands_update` after each
    /// `session/new` and `session/load`.
    #[serde(default)]
    pub(super) commands: Vec<StubCommand>,
    /// An effort `session/set_config_option` refuses with an error, though a
    /// Model offers it.
    #[serde(default)]
    pub(super) refuse_effort: Option<String>,
    /// A mode (a harness value) `session/set_config_option` refuses with an
    /// error, though the harness offers it.
    #[serde(default)]
    pub(super) refuse_mode: Option<String>,
    /// With `refuse_mode`: the refusal comes in one write with a word that
    /// this subagent (a child session ID) still runs.
    #[serde(default)]
    pub(super) refusal_rides_with: Option<String>,
    /// A mode `session/set_config_option` takes is said in a
    /// `config_option_update` before the answer.
    #[serde(default)]
    pub(super) mode_update_first: bool,
    /// The answer to a mode change comes in one write with a request of this
    /// subagent's (a child session ID), as when the subagent asks just then.
    #[serde(default)]
    pub(super) mode_reply_rides_with_ask: Option<String>,
    /// The answer to a mode change comes in one write with this text of the
    /// session's, as when the harness goes on talking just then.
    #[serde(default)]
    pub(super) mode_reply_rides_with_text: Option<String>,
    /// If true, `session/set_config_option` for an effort is answered with
    /// the effort the session was at, and the new one comes in a
    /// `config_option_update` that follows, as OpenCode does while another
    /// of its sessions works.
    #[serde(default)]
    pub(super) effort_answer_lags: bool,
    /// If true, each new session also emits a `config_option_update` on all
    /// already-open sessions with their current options, as OpenCode does when
    /// reloading its catalog.
    #[serde(default)]
    pub(super) emit_catalog_update_on_new_session: bool,
    /// Updates sent on `session/load` before it is answered, as a harness
    /// replays a session's history.
    #[serde(default)]
    pub(super) load_replay: Vec<Step>,
    /// Waits this long before it answers `session/load`, and goes on taking
    /// requests meanwhile.
    #[serde(default)]
    pub(super) load_delay_ms: u64,
    #[serde(default)]
    pub(super) load_waits_for: Option<std::path::PathBuf>,
    /// Waits this long before it answers `session/set_config_option`, and goes
    /// on taking requests meanwhile.
    #[serde(default)]
    pub(super) set_config_delay_ms: u64,
    #[serde(default)]
    pub(super) set_config_waits_for: Option<std::path::PathBuf>,
    /// If true, every result also carries `"error": null`, and every update
    /// `"id": null`.
    #[serde(default)]
    pub(super) explicit_nulls: bool,
    /// If true, offers modes as OpenCode does (see the module's doc).
    #[serde(default)]
    pub(super) modes: bool,
    /// If set, the modes offered in place of OpenCode's, none of which asks,
    /// starting in the first.
    #[serde(default)]
    pub(super) mode_values: Option<Vec<String>>,
    /// If true, `session/set_config_option` is answered with only the option
    /// it set, as a harness that says only what changed.
    #[serde(default)]
    pub(super) partial_config_replies: bool,
    /// If true, says it can steer a turn, and steers as OpenCode does (see
    /// the module's doc).
    #[serde(default)]
    pub(super) steering: bool,
    /// If true, a steering message is never taken: each is answered
    /// `promptRequired`, as when the turn ends just as it comes.
    #[serde(default)]
    pub(super) steer_refused: bool,
    /// A steering message with this in it is never taken.
    #[serde(default)]
    pub(super) steer_refused_for: Option<String>,
    /// Waits this long before it answers a steering message, and goes on with
    /// its other work meanwhile, as the turn's end.
    #[serde(default)]
    pub(super) steer_delay_ms: u64,
    /// If true, the stub ends at once when a steering message comes, with
    /// nothing answered.
    #[serde(default)]
    pub(super) steer_exits: bool,
    #[serde(default)]
    pub(super) turns: Vec<TurnScript>,
}

fn default_true() -> bool {
    true
}

pub(super) fn default_true_pub() -> bool {
    true
}

fn default_session_prefix() -> String {
    format!("acp-stub-session-{}-", std::process::id())
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct ScriptError {
    pub(super) code: i32,
    pub(super) message: String,
    pub(super) data: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct TurnScript {
    #[serde(default)]
    pub(super) wait_for_prompt: bool,
    /// If set, matches prompts whose text contains this substring.
    #[serde(default)]
    pub(super) r#match: Option<String>,
    pub(super) when_file: Option<(std::path::PathBuf, String)>,
    #[serde(default)]
    pub(super) steps: Vec<Step>,
    /// If true, holds the turn open until `session/cancel` arrives.
    #[serde(default)]
    pub(super) stall: bool,
    /// Stop reason for `PromptResponse` (`end_turn`, `cancelled`, `refusal`, `max_tokens`).
    #[serde(default = "default_stop_reason")]
    pub(super) stop_reason: String,
    /// If set, responds to `session/prompt` with this JSON-RPC error instead of a result,
    /// whether the turn ran to its end or was cancelled.
    #[serde(default)]
    pub(super) error: Option<ScriptError>,
    /// If true, returns a JSON-RPC request-cancelled error when cancelled instead of `StopReason::Cancelled`.
    #[serde(default)]
    pub(super) cancel_with_error: bool,
    pub(super) ask_on_cancel: Option<AskStep>,
    /// Updates emitted after `PromptResponse` has been sent.
    #[serde(default)]
    pub(super) after: Vec<Step>,
    /// If true, exits the stub process abruptly mid-turn (after running `steps`).
    #[serde(default)]
    pub(super) crash: bool,
    /// Written on standard error before a `crash`.
    #[serde(default)]
    pub(super) stderr: Option<String>,
    /// If true, takes no notice of `session/cancel`: the turn goes on, and a
    /// `stall` holds it open for ever.
    #[serde(default)]
    pub(super) ignore_cancel: bool,
    /// If true, the stub ends at once when the turn is cancelled, with
    /// nothing answered, and leaves what it started running.
    #[serde(default)]
    pub(super) exit_on_cancel: bool,
}

fn default_stop_reason() -> String {
    "end_turn".to_string()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Step {
    UserText {
        text: String,
    },
    Text {
        text: String,
    },
    PauseMs {
        ms: u64,
    },
    /// Waits until this file exists, or a cancel.
    AwaitFile {
        path: String,
    },
    SendToThread {
        socket: String,
        text: String,
        reply: String,
    },
    Act {
        id: String,
        #[serde(default = "default_tool_kind")]
        tool_kind: String,
        title: String,
        #[serde(default = "default_tool_status")]
        status: String,
        #[serde(default)]
        content: Option<String>,
        #[serde(default)]
        raw_input: Option<Value>,
        #[serde(default)]
        raw_output: Option<Value>,
    },
    ActUpdate {
        id: String,
        #[serde(default)]
        tool_kind: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        content: Option<String>,
        #[serde(default)]
        raw_output: Option<Value>,
    },
    Title {
        title: String,
    },
    /// Waits for a steering message to the session, or a cancel, then says
    /// `text` with `{steer}` in it as the message's text.
    AwaitSteer {
        text: String,
    },
    Thought {
        text: String,
    },
    AvailableCommands,
    Unknown {
        update: Value,
    },
    /// Writes this many bytes with no line end.
    Flood {
        bytes: usize,
    },
    /// An act that asks first when the session's agent asks for its
    /// permission, and is carried out at once otherwise.
    Ask(AskStep),
    Elicit(ElicitStep),
    /// Starts `sleep 600` (or `command` via `sh -c` when set) as a child of the
    /// stub and writes its process ID to `pid_file`. With `detach`, a shell
    /// starts it and ends at once, so it is a child of no process of the
    /// stub's, as a command run in the background is.
    Spawn {
        pid_file: String,
        #[serde(default)]
        detach: bool,
        #[serde(default)]
        command: Option<String>,
    },
    /// The session's mode changes to `mode` (a harness value), as when the
    /// harness changes it itself.
    ModeChange {
        mode: String,
    },
    /// Starts a subagent session (`protocol`: `"opencode"` or `"acp"`). With
    /// `launched_by`, the subagent of that ID launches it, as OpenCode
    /// reports a nested launch: its launcher call comes as an update of the
    /// launching subagent's session.
    SubagentStart {
        id: String,
        title: String,
        #[serde(default)]
        prompt: Option<String>,
        #[serde(default)]
        call: Option<String>,
        #[serde(default = "default_subagent_protocol")]
        protocol: String,
        #[serde(default)]
        launched_by: Option<String>,
        /// Leaves the launcher call open, naming no child, and says nothing
        /// of the child: a launch the harness has yet to report.
        #[serde(default)]
        hold_launcher: bool,
        /// Ends the launcher call failed, after it named its child.
        #[serde(default)]
        launch_fails: bool,
        /// For a nested launch: waits this long between telling of the child
        /// and the launcher naming it.
        #[serde(default)]
        name_after_ms: u64,
        /// Resumes a child as OpenCode 2.4.1 does one from before it
        /// restarted: only the launcher's output names it, and nothing of
        /// what it does comes after.
        #[serde(default)]
        unfollowed: bool,
    },
    /// Streams an answer text chunk from a subagent.
    SubagentText {
        subagent: String,
        text: String,
        #[serde(default = "default_subagent_protocol")]
        protocol: String,
    },
    /// Emits a tool call inside a subagent.
    SubagentAct {
        subagent: String,
        #[serde(default)]
        update: bool,
        #[serde(default)]
        subagent_title: Option<String>,
        id: String,
        #[serde(default = "default_tool_kind")]
        tool_kind: String,
        title: String,
        #[serde(default = "default_tool_status")]
        status: String,
        #[serde(default)]
        content: Option<String>,
        #[serde(default)]
        raw_input: Option<Value>,
        #[serde(default)]
        raw_output: Option<Value>,
        #[serde(default = "default_subagent_protocol")]
        protocol: String,
    },
    /// Emits a permission request from a subagent and waits for the answer.
    SubagentAsk {
        subagent: String,
        #[serde(default)]
        subagent_title: Option<String>,
        #[serde(default = "default_subagent_protocol")]
        protocol: String,
        #[serde(default = "default_true_pub")]
        wait_for_answer: bool,
        #[serde(flatten)]
        ask: AskStep,
    },
    /// Ends a subagent (`completed`, `failed`, `interrupted`, `cancelled`).
    SubagentEnd {
        subagent: String,
        #[serde(default = "default_subagent_end")]
        status: String,
        #[serde(default)]
        error: Option<String>,
        #[serde(default = "default_subagent_protocol")]
        protocol: String,
    },
    /// Holds a subagent open until `session/cancel` arrives for it.
    SubagentStall {
        subagent: String,
        #[serde(default = "default_subagent_protocol")]
        protocol: String,
        /// Takes this long to stop once told to.
        #[serde(default)]
        linger_ms: u64,
    },
    /// Spawns a stdio MCP server passed in `session/new` (or `session/load`)
    /// and invokes one tool over real MCP JSON-RPC 2.0.
    McpCall {
        id: String,
        #[serde(default = "default_mcp_server")]
        server: String,
        tool: String,
        #[serde(default)]
        arguments: Value,
        /// Attaches `_meta["ai.opencode/sessionID"]` on `tools/call`.
        #[serde(default)]
        send_meta_session: bool,
        /// Uses the latest MCP server registered for this session's cwd,
        /// simulating OpenCode's shared-per-cwd MCP server.
        #[serde(default)]
        shared_by_cwd: bool,
        /// Optional reply text template emitted after the call (`{mcp_result}`).
        #[serde(default)]
        reply: Option<String>,
        /// Optional path to a file containing a PID to inject as `arguments.pid`
        /// right before calling the MCP tool.
        #[serde(default)]
        pid_from_file: Option<String>,
    },
    /// A tool call as Antigravity's CLI reports one (see [`AgyCallStep`]).
    AgyCall(AgyCallStep),
}

fn default_mcp_server() -> String {
    "crowbar".to_string()
}

fn default_subagent_protocol() -> String {
    "opencode".to_string()
}

fn default_subagent_end() -> String {
    "completed".to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct ElicitStep {
    pub(super) params: Value,
    #[serde(default)]
    pub(super) updates: Vec<Value>,
    #[serde(default)]
    pub(super) withdraw: bool,
    #[serde(default)]
    pub(super) finish: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct AskStep {
    pub(super) id: String,
    #[serde(default)]
    pub(super) options: Option<Vec<PermissionOption>>,
    #[serde(default = "default_tool_kind")]
    pub(super) tool_kind: String,
    pub(super) title: String,
    #[serde(default)]
    pub(super) raw_input: Option<Value>,
    /// For an edit: the file, what it held, and what it is to hold.
    #[serde(default)]
    pub(super) diff: Option<StubDiff>,
    /// What it prints when it runs.
    #[serde(default)]
    pub(super) output: Option<String>,
    /// Withdraws the request with `$/cancel_request` if it is not answered
    /// in this long, as a harness does that no longer needs it.
    #[serde(default)]
    pub(super) withdraw_after_ms: Option<u64>,
    /// The request does not say what kind of act it asks about.
    #[serde(default)]
    pub(super) request_without_kind: bool,
    /// The request is the first word of the act: no tool call comes before it.
    #[serde(default)]
    pub(super) request_without_call: bool,
    /// Once allowed, the act runs this long before it ends.
    #[serde(default)]
    pub(super) run_ms: u64,
}

/// A tool call as Antigravity's CLI reports one, which always asks. It runs
/// when `input` names a server the session was given.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct AgyCallStep {
    pub(super) id: String,
    #[serde(default = "default_agy_tool")]
    pub(super) name: String,
    #[serde(default = "default_tool_kind")]
    pub(super) tool_kind: String,
    pub(super) title: String,
    /// The tool's input. `{crowbar}` as the server becomes the name of the
    /// first server the session was given.
    pub(super) input: Value,
    #[serde(default = "default_agy_options")]
    pub(super) options: Value,
    /// The session changes to this mode in the same write as the request.
    #[serde(default)]
    pub(super) mode_after: Option<String>,
}

fn default_agy_tool() -> String {
    "call_mcp_tool".to_string()
}

fn default_agy_options() -> Value {
    json!([
        {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
        {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
    ])
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct StubDiff {
    pub(super) path: String,
    #[serde(default)]
    pub(super) old: Option<String>,
    pub(super) new: String,
}

fn default_tool_kind() -> String {
    "execute".to_string()
}

fn default_tool_status() -> String {
    "in_progress".to_string()
}

pub(super) fn parse_tool_kind(s: &str) -> ToolKind {
    match s {
        "read" => ToolKind::Read,
        "edit" => ToolKind::Edit,
        "delete" => ToolKind::Delete,
        "move" => ToolKind::Move,
        "search" => ToolKind::Search,
        "execute" => ToolKind::Execute,
        "think" => ToolKind::Think,
        "fetch" => ToolKind::Fetch,
        "switch_mode" => ToolKind::SwitchMode,
        _ => ToolKind::Other,
    }
}

pub(super) fn parse_tool_status(s: &str) -> ToolCallStatus {
    match s {
        "pending" => ToolCallStatus::Pending,
        "in_progress" => ToolCallStatus::InProgress,
        "completed" => ToolCallStatus::Completed,
        "failed" => ToolCallStatus::Failed,
        _ => ToolCallStatus::Pending,
    }
}

pub(super) fn parse_stop_reason(s: &str) -> StopReason {
    match s {
        "cancelled" => StopReason::Cancelled,
        "refusal" => StopReason::Refusal,
        "max_tokens" => StopReason::MaxTokens,
        "max_turn_requests" => StopReason::MaxTurnRequests,
        _ => StopReason::EndTurn,
    }
}

pub(super) struct ScriptPicker {
    pub(super) turns: Vec<TurnScript>,
    pub(super) next_unmatched: usize,
}

impl ScriptPicker {
    pub(super) fn pick(&mut self, prompt_text: &str) -> TurnScript {
        if let Some(found) = self.turns.iter().find(|t| {
            t.r#match.as_deref().is_some_and(|m| prompt_text.contains(m))
                && t.when_file
                    .as_ref()
                    .is_none_or(|(path, expected)| std::fs::read_to_string(path).is_ok_and(|text| text == *expected))
        }) {
            return found.clone();
        }
        while self.next_unmatched < self.turns.len() {
            let idx = self.next_unmatched;
            self.next_unmatched += 1;
            if self.turns[idx].r#match.is_none() {
                return self.turns[idx].clone();
            }
        }
        TurnScript {
            wait_for_prompt: false,
            r#match: None,
            when_file: None,
            steps: vec![Step::Text {
                text: format!("stub echo: {prompt_text}"),
            }],
            stall: false,
            stop_reason: "end_turn".to_string(),
            error: None,
            cancel_with_error: false,
            ask_on_cancel: None,
            after: Vec::new(),
            crash: false,
            stderr: None,
            ignore_cancel: false,
            exit_on_cancel: false,
        }
    }
}

/// The modes the stub offers: each primary agent in `OPENCODE_CONFIG_CONTENT`
/// with what it asks for, then `build` and `plan`, and the one a session
/// starts in.
pub(super) struct Modes {
    pub(super) offered: bool,
    pub(super) agents: Vec<(String, HashMap<String, String>)>,
    pub(super) default: String,
}

impl Modes {
    pub(super) fn read(offered: bool, values: Option<&[String]>) -> Modes {
        if let Some(values) = values {
            return Modes {
                offered,
                agents: values.iter().map(|v| (v.clone(), HashMap::new())).collect(),
                default: values.first().cloned().unwrap_or_default(),
            };
        }
        let config: Value = std::env::var("OPENCODE_CONFIG_CONTENT")
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or(Value::Null);
        let mut agents = Vec::new();
        if let Some(defined) = config.get("agent").and_then(Value::as_object) {
            for (name, agent) in defined {
                if agent.get("mode").and_then(Value::as_str) != Some("primary") {
                    continue;
                }
                let permission = agent.get("permission").and_then(Value::as_object).map_or_default(|p| {
                    p.iter()
                        .filter_map(|(k, v)| {
                            let rule = v.as_str().or_else(|| v.get("*").and_then(Value::as_str))?;
                            Some((k.clone(), rule.to_string()))
                        })
                        .collect()
                });
                agents.push((name.clone(), permission));
            }
        }
        agents.push(("build".to_string(), HashMap::new()));
        agents.push((
            "plan".to_string(),
            HashMap::from([("edit".to_string(), "deny".to_string())]),
        ));
        let default = config
            .get("default_agent")
            .and_then(Value::as_str)
            .filter(|d| agents.iter().any(|(name, _)| name == d))
            .unwrap_or("build")
            .to_string();
        Modes {
            offered,
            agents,
            default,
        }
    }

    pub(super) fn has(&self, mode: &str) -> bool {
        self.agents.iter().any(|(name, _)| name == mode)
    }

    /// What `mode` does for `permission`: `ask`, `deny`, or `allow`.
    pub(super) fn rule(&self, mode: &str, permission: &str) -> String {
        self.agents
            .iter()
            .find(|(name, _)| name == mode)
            .and_then(|(_, rules)| rules.get(permission).cloned())
            .unwrap_or_else(|| "allow".to_string())
    }

    /// What `mode` does for a concrete MCP tool key (such as
    /// `crowbar_appearance_get`), falling back to its server wildcard
    /// (`crowbar_*`), matching OpenCode's last-match-wins permission order.
    pub(super) fn rule_for_tool(&self, mode: &str, concrete: &str, wildcard: &str) -> String {
        self.agents
            .iter()
            .find(|(name, _)| name == mode)
            .and_then(|(_, rules)| rules.get(concrete).or_else(|| rules.get(wildcard)).cloned())
            .unwrap_or_else(|| "allow".to_string())
    }
}
