//! MCP tool socket auth/session tokens and project-folder actions
//! (`list-dirs`, `make-project`, and `mcp-call`).

use super::shares::PendingInputOp;
use super::turns::TurnDispatch;
use super::wire::{Broadcast, RequestOutcome, default_cwd, error_outcome, store_failed, unix_now};
use super::{HarnessKey, Service};
use crate::fulcrum;
use crate::log::Log;
use crate::mcp::{self, McpServerSpec};
use crate::project;
use crate::store::ThreadMeta;
use crate::sys;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub(super) struct McpTools {
    /// Path to this `crowbar-lever` executable resolved once at startup so
    /// spawning `mcp-bridge` still works if the binary is replaced on disk.
    self_exe: PathBuf,
    /// Private Unix socket served to `crowbar-lever mcp-bridge` subprocesses.
    tool_socket: PathBuf,
    /// Per-harness authentication tokens given to MCP bridges spawned by each
    /// thread's harness process.
    harness_auth: BTreeMap<HarnessKey, String>,
    /// Maps each opaque per-session MCP token to its owning Lever thread ID.
    sessions: HashMap<String, String>,
}

impl McpTools {
    pub(super) fn new(tool_socket: PathBuf) -> Self {
        let self_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/usr/local/bin/crowbar-lever"));
        Self {
            self_exe,
            tool_socket,
            harness_auth: BTreeMap::new(),
            sessions: HashMap::new(),
        }
    }

    /// Registers a per-harness MCP auth token for `key` and returns the
    /// spawn-time shared MCP server spec (for thread harnesses; `Probe` needs
    /// no MCP server).
    pub(super) fn register_harness(
        &mut self,
        key: &HarnessKey,
        action_permissions: Vec<crate::actions::ActionPermission>,
    ) -> Option<McpServerSpec> {
        let HarnessKey::Thread(tid) = key else {
            return None;
        };
        let auth = sys::random_hex(16);
        self.sessions.retain(|_, owner| owner != tid);
        self.harness_auth.insert(key.clone(), auth.clone());
        Some(
            McpServerSpec::crowbar(self.self_exe.clone(), &self.tool_socket, &auth, "")
                .with_action_permissions(action_permissions),
        )
    }

    pub(super) fn remove_harness(&mut self, key: &HarnessKey) {
        self.harness_auth.remove(key);
        if let HarnessKey::Thread(tid) = key {
            self.forget_thread(tid);
        }
    }

    pub(super) fn forget_thread(&mut self, thread_id: &str) {
        self.sessions.retain(|_, tid| tid != thread_id);
    }

    /// Builds the harness-agnostic MCP server configuration for `thread_id`,
    /// minting a per-session token bound to `thread_id` while keeping that
    /// thread's harness-lifetime auth secret in the bridge's environment.
    pub(super) fn servers_for_thread(
        &mut self,
        thread_id: &str,
        action_permissions: Vec<crate::actions::ActionPermission>,
    ) -> Vec<McpServerSpec> {
        let key = HarnessKey::Thread(thread_id.to_string());
        let Some(auth) = self.harness_auth.get(&key).cloned() else {
            return Vec::new();
        };
        let session_token = self
            .sessions
            .iter()
            .find(|(_, tid)| tid.as_str() == thread_id)
            .map(|(tok, _)| tok.clone())
            .unwrap_or_else(|| {
                let tok = sys::random_hex(16);
                self.sessions.insert(tok.clone(), thread_id.to_string());
                tok
            });
        let exe = self.self_exe.clone();
        vec![
            McpServerSpec::crowbar(exe, &self.tool_socket, &auth, &session_token)
                .with_action_permissions(action_permissions),
        ]
    }

    /// Authenticates `auth` in constant time across active harness tokens and
    /// returns the owning [`HarnessKey`].
    pub(super) fn authenticate(&self, auth: &str) -> Option<HarnessKey> {
        if auth.is_empty() {
            return None;
        }
        let mut matched: Option<HarnessKey> = None;
        for (key, expected) in &self.harness_auth {
            if !expected.is_empty() && constant_time_eq(auth.as_bytes(), expected.as_bytes()) {
                matched = Some(key.clone());
            }
        }
        matched
    }

    pub(super) fn thread_for_session_token(&self, token: &str) -> Option<&str> {
        self.sessions.get(token).map(String::as_str)
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

impl Service {
    pub(super) fn mcp_servers_for_thread(&mut self, thread_id: &str) -> Vec<McpServerSpec> {
        let perms = self.actions.permission_specs();
        self.mcp.servers_for_thread(thread_id, perms)
    }

    /// Handles `op: "mcp-list-tools"` from `crowbar-lever mcp-bridge` over
    /// Lever's private tool Unix socket, returning all dynamic OS action tools
    /// discovered from `crowbar describe`.
    pub(super) fn handle_mcp_list_tools(&mut self, value: &Value) -> RequestOutcome {
        let Some(obj) = value.as_object() else {
            return error_outcome("invalid-request", "Expected a JSON object.");
        };
        let auth = obj.get("auth").and_then(Value::as_str).unwrap_or("");
        if self.mcp.authenticate(auth).is_none() {
            return error_outcome("unauthorized", "MCP bridge authentication failed.");
        }
        self.refresh_actions();
        RequestOutcome {
            reply: Some(json!({
                "reply": "mcp-tools",
                "tools": self.actions.mcp_tool_definitions(),
            })),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Handles `op: "list-dirs"` for the shell's inline project folder picker
    /// (since `crowbaros-shell` runs under its own account and cannot read a
    /// `0700` home directory on Base).
    pub(super) fn handle_list_dirs(&self, value: &Value) -> RequestOutcome {
        let Some(obj) = value.as_object() else {
            return error_outcome("invalid-request", "Expected a JSON object.");
        };
        let path = obj.get("path").and_then(Value::as_str);
        if obj.contains_key("path") && !obj["path"].is_null() && path.is_none() {
            return error_outcome("invalid-request", "path must be a string or null.");
        }
        let home_str = default_cwd();
        let home = PathBuf::from(&home_str);
        match project::list_subdirectories(path, &home) {
            Ok(listing) => {
                let Some(path_str) = listing.path.to_str() else {
                    return error_outcome("invalid-request", "Folder resolves to a path that is not valid UTF-8.");
                };
                let parent = match listing.parent.as_deref() {
                    Some(p) => p.to_str().map(str::to_string),
                    None => None,
                };
                let entries: Vec<Value> = listing
                    .entries
                    .into_iter()
                    .filter_map(|(name, p)| p.to_str().map(|ps| json!({ "name": name, "path": ps })))
                    .collect();
                RequestOutcome {
                    reply: Some(json!({
                        "reply": "dirs",
                        "path": path_str,
                        "home": home_str,
                        "parent": parent,
                        "entries": entries,
                    })),
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
            Err(err) => error_outcome(err.code(), err.message()),
        }
    }

    /// Handles `op: "make-project"` from the drawer or `crowbar-agent`.
    pub(super) fn handle_make_project(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        let Some(obj) = value.as_object() else {
            return error_outcome("invalid-request", "Expected a JSON object.");
        };
        let Some(thread_id) = obj.get("thread").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "make-project requires a thread ID.");
        };
        let name = obj.get("name").and_then(Value::as_str);
        let place = obj.get("place").and_then(Value::as_str);
        let path = obj.get("path").and_then(Value::as_str);
        if obj.contains_key("name") && name.is_none() {
            return error_outcome("invalid-request", "name must be a string.");
        }
        if obj.contains_key("place") && !obj["place"].is_null() && place.is_none() {
            return error_outcome("invalid-request", "place must be a string or null.");
        }
        if obj.contains_key("path") && !obj["path"].is_null() && path.is_none() {
            return error_outcome("invalid-request", "path must be a string or null.");
        }
        if path.is_some() && (place.is_some() || name.is_some()) {
            return error_outcome("invalid-request", "Provide either path or name/place, not both.");
        }
        let home = PathBuf::from(default_cwd());
        let target = match (path, name) {
            (Some(exact), None) => project::resolve_exact_path(exact, &home),
            (None, Some(name)) => project::resolve_project_path(name, place, &home),
            (None, None) | (Some(_), Some(_)) => Err(project::ProjectError::Invalid(
                "make-project requires a project name or folder path.".to_string(),
            )),
        };
        let target = match target {
            Ok(p) => p,
            Err(err) => return error_outcome(err.code(), err.message()),
        };

        self.save_endings();
        if self.journal.has_unsaved_for_thread(thread_id) {
            return error_outcome(
                "storage-error",
                "Lever is still saving how this thread's last turn ended.",
            );
        }
        let meta = match self.store.thread_meta(thread_id) {
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome("no-thread", &format!("There is no thread {thread_id}.")),
            Err(err) => {
                store_failed(log, &err);
                return error_outcome("storage-error", &err);
            }
        };
        if meta.needs_history {
            return error_outcome(
                "working",
                "Open this thread first so Lever imports its history before making it a project.",
            );
        }
        if meta.working_turn.is_some()
            || self.thread_busy(thread_id)
            || self.turns.has_live_session_work(thread_id)
            || self.discovery.has_pending_send(thread_id)
        {
            return error_outcome(
                "working",
                "Wait for the current turn, subagents, and requests to finish before making this thread a project.",
            );
        }

        match self.apply_make_project(thread_id, &meta, &target, false, log) {
            Ok((cwd, created, broadcasts)) => RequestOutcome {
                reply: Some(json!({
                    "reply": "project-made",
                    "thread": thread_id,
                    "cwd": cwd,
                    "created": created,
                })),
                subscribe: None,
                broadcasts,
            },
            Err((code, msg)) => error_outcome(code, &msg),
        }
    }

    /// Handles `op: "mcp-call"` from `crowbar-lever mcp-bridge` over Lever's
    /// private tool Unix socket.
    pub(super) fn handle_mcp_call(&mut self, peer_id: u64, value: &Value, log: &mut Log) -> RequestOutcome {
        let mcp_error = |text: &str| RequestOutcome {
            reply: Some(json!({ "reply": "mcp-result", "ok": false, "text": text })),
            subscribe: None,
            broadcasts: Vec::new(),
        };
        let Some(obj) = value.as_object() else {
            return mcp_error("Invalid MCP tool request.");
        };
        let auth = obj.get("auth").and_then(Value::as_str).unwrap_or("");
        let Some(HarnessKey::Thread(owner_tid)) = self.mcp.authenticate(auth) else {
            return mcp_error("MCP bridge authentication failed.");
        };
        let session = obj.get("session").and_then(Value::as_str).unwrap_or("");
        let meta_session = obj
            .get("meta_session")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let Some(tool) = obj.get("tool").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return mcp_error("Missing tool name.");
        };
        let arguments = obj.get("arguments").unwrap_or(&Value::Null);

        let (thread_id, caller_session_id, is_subagent) = if let Some(sid) = meta_session {
            let Some(harness) = self.thread_harness(&owner_tid) else {
                return mcp_error("No active harness session for this tool call.");
            };
            let is_subagent = harness.is_subagent_session(sid);
            let tid = if is_subagent {
                self.turns
                    .working_subagents
                    .values()
                    .find(|s| s.thread_id == owner_tid && s.harness_session_id == sid)
                    .map(|s| s.thread_id.clone())
            } else {
                harness
                    .thread_for_session(sid)
                    .filter(|&tid| tid == owner_tid)
                    .map(str::to_string)
            };
            match tid {
                Some(tid) => (tid, Some(sid.to_string()), is_subagent),
                None => return mcp_error("Could not identify the calling thread for this tool call."),
            }
        } else {
            match self.mcp.thread_for_session_token(session) {
                Some(tid) if tid == owner_tid => {
                    let sid = self
                        .thread_harness(tid)
                        .and_then(|h| h.session_for_thread(tid))
                        .map(str::to_string);
                    (tid.to_string(), sid, false)
                }
                _ => return mcp_error("Could not identify the calling thread for this tool call."),
            }
        };

        if self.turns.deleting(&thread_id) {
            return mcp_error("The calling thread is being deleted.");
        }

        let require_active_main_turn = |stopped_msg: &str| -> Result<(), String> {
            let Some(active) = self.turns.working_turns.get(&thread_id) else {
                return Err("Could not identify an active turn for this tool call.".to_string());
            };
            if active.stop_asked.is_some() {
                return Err(stopped_msg.to_string());
            }
            if !matches!(
                active.dispatch,
                TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
            ) {
                return Err("Could not identify an active turn for this tool call.".to_string());
            }
            Ok(())
        };

        match tool {
            mcp::TOOL_MAKE_PROJECT => {
                if is_subagent {
                    return mcp_error("Only the main thread can be made into a project, not a subagent.");
                }
                if let Err(msg) =
                    require_active_main_turn("This turn was stopped; cannot make the thread into a project.")
                {
                    return mcp_error(&msg);
                }
                let Some(args_obj) = arguments.as_object() else {
                    return mcp_error("make_project arguments must be a JSON object.");
                };
                let Some(name) = args_obj.get("name").and_then(Value::as_str) else {
                    return mcp_error("make_project requires a string 'name' argument.");
                };
                let place = match args_obj.get("place") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.as_str()),
                    Some(_) => return mcp_error("make_project 'place' must be a string."),
                };
                let home = PathBuf::from(default_cwd());
                let target = match project::resolve_project_path(name, place, &home) {
                    Ok(p) => p,
                    Err(err) => return mcp_error(err.message()),
                };
                let meta = match self.store.thread_meta(&thread_id) {
                    Ok(Some(meta)) => meta,
                    Ok(None) => return mcp_error("The calling thread no longer exists."),
                    Err(err) => {
                        store_failed(log, &err);
                        return mcp_error(&format!("Could not read thread record: {err}"));
                    }
                };
                if meta.needs_history {
                    return mcp_error("The calling thread's history has not been imported yet.");
                }
                match self.apply_make_project(&thread_id, &meta, &target, true, log) {
                    Ok((cwd, created, broadcasts)) => {
                        let status = if created {
                            format!("Created project folder {cwd} and tied this thread to it.")
                        } else {
                            format!("Tied this thread to existing folder {cwd} without changing its contents.")
                        };
                        let text = format!(
                            "{status} Subsequent turns will run in {cwd} automatically with the thread's conversation history preserved. If you run any command in this current turn, use {cwd} as the working directory."
                        );
                        RequestOutcome {
                            reply: Some(json!({
                                "reply": "mcp-result",
                                "ok": true,
                                "text": text,
                            })),
                            subscribe: None,
                            broadcasts,
                        }
                    }
                    Err((_, msg)) => mcp_error(&msg),
                }
            }
            mcp::TOOL_DESKTOP_CONTEXT => {
                if is_subagent {
                    let live_sub = caller_session_id.as_deref().is_some_and(|sid| {
                        self.turns
                            .working_subagents
                            .values()
                            .any(|s| s.harness_session_id == sid && s.stop_asked.is_none())
                    });
                    if !live_sub {
                        return mcp_error("Could not identify an active subagent for this tool call.");
                    }
                } else if let Err(msg) = require_active_main_turn("This turn was stopped.") {
                    return mcp_error(&msg);
                }
                match arguments {
                    Value::Null => {}
                    Value::Object(map) if map.is_empty() => {}
                    Value::Object(_) => return mcp_error("desktop_context takes no arguments."),
                    _ => return mcp_error("desktop_context arguments must be a JSON object."),
                }
                let Some(snapshot) = self.fetch_fulcrum_snapshot() else {
                    return mcp_error("Desktop context is not available right now.");
                };
                let can_remember =
                    !is_subagent && (meta_session.is_some() || !self.turns.has_working_subagent(&thread_id));
                if can_remember && let Some(sid) = caller_session_id.as_deref() {
                    if self.turns.has_pending_context_steer(&thread_id, sid) {
                        // A context-bearing steer is still in flight on this session and
                        // may be applied by the harness after this tool result; keep the
                        // session invalidated so the next turn re-baselines cleanly.
                        self.turns.mark_overlapping_steers_ambiguous(&thread_id, sid);
                    } else {
                        let seq = self.turns.next_desktop_context_seq();
                        self.turns
                            .remember_desktop_context(&thread_id, sid, seq, snapshot.clone());
                    }
                }
                RequestOutcome {
                    reply: Some(json!({
                        "reply": "mcp-result",
                        "ok": true,
                        "text": fulcrum::format_desktop_context_json(&snapshot, Some(&thread_id)),
                    })),
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
            mcp::TOOL_READ_CLIPBOARD
            | mcp::TOOL_READ_SELECTION
            | mcp::TOOL_CAPTURE_WINDOW
            | mcp::TOOL_CAPTURE_DISPLAY
            | mcp::TOOL_CAPTURE
            | mcp::TOOL_READ_TREE => {
                let turn = if is_subagent {
                    let Some(sub_turn) = caller_session_id.as_deref().and_then(|sid| {
                        self.turns
                            .working_subagents
                            .values()
                            .find(|s| s.harness_session_id == sid && s.stop_asked.is_none())
                            .map(|s| s.turn)
                    }) else {
                        return mcp_error("Could not identify an active subagent for this tool call.");
                    };
                    sub_turn
                } else {
                    if let Err(msg) = require_active_main_turn("This turn was stopped.") {
                        return mcp_error(&msg);
                    }
                    self.turns
                        .working_turns
                        .get(&thread_id)
                        .map(|active| active.turn)
                        .unwrap_or(1)
                };
                let (target, fresh) = match tool {
                    mcp::TOOL_READ_CLIPBOARD | mcp::TOOL_READ_SELECTION => match arguments {
                        Value::Null => (None, false),
                        Value::Object(map) if map.is_empty() => (None, false),
                        Value::Object(map) => {
                            if map.keys().any(|k| k != "source") {
                                return mcp_error(&format!("{tool} only accepts the optional 'source' argument."));
                            }
                            let src = match map.get("source") {
                                None | Some(Value::Null) => None,
                                Some(Value::String(s)) if s == "person" => None,
                                Some(Value::String(s)) if s == "agent" => Some("agent".to_string()),
                                _ => return mcp_error(&format!("{tool} 'source' must be 'person' or 'agent'.")),
                            };
                            (src, false)
                        }
                        _ => return mcp_error(&format!("{tool} arguments must be a JSON object.")),
                    },
                    mcp::TOOL_CAPTURE_WINDOW | mcp::TOOL_CAPTURE => {
                        let Some(map) = arguments.as_object() else {
                            return mcp_error(&format!("{tool} arguments must be a JSON object."));
                        };
                        if map.keys().any(|k| !matches!(k.as_str(), "id" | "fresh")) {
                            return mcp_error(&format!("{tool} only accepts the 'id' and optional 'fresh' arguments."));
                        }
                        let Some(id) = map
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        else {
                            return mcp_error(&format!("{tool} requires a non-empty string 'id' argument."));
                        };
                        let fresh = match map.get("fresh") {
                            None | Some(Value::Null) => false,
                            Some(Value::Bool(b)) => *b,
                            _ => return mcp_error(&format!("{tool} 'fresh' must be a boolean.")),
                        };
                        (Some(id.to_string()), fresh)
                    }
                    mcp::TOOL_READ_TREE => {
                        let Some(map) = arguments.as_object() else {
                            return mcp_error("read_tree arguments must be a JSON object.");
                        };
                        if map.keys().any(|k| k != "id") {
                            return mcp_error("read_tree only accepts the 'id' argument.");
                        }
                        let Some(id) = map
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        else {
                            return mcp_error("read_tree requires a non-empty string 'id' argument.");
                        };
                        (Some(id.to_string()), false)
                    }
                    mcp::TOOL_CAPTURE_DISPLAY => {
                        let Some(map) = arguments.as_object() else {
                            return mcp_error("capture_display arguments must be a JSON object.");
                        };
                        if map.keys().any(|k| !matches!(k.as_str(), "name" | "fresh")) {
                            return mcp_error(
                                "capture_display only accepts the 'name' and optional 'fresh' arguments.",
                            );
                        }
                        let Some(name) = map
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        else {
                            return mcp_error("capture_display requires a non-empty string 'name' argument.");
                        };
                        let fresh = match map.get("fresh") {
                            None | Some(Value::Null) => false,
                            Some(Value::Bool(b)) => *b,
                            _ => return mcp_error("capture_display 'fresh' must be a boolean."),
                        };
                        (Some(name.to_string()), fresh)
                    }
                    other => return mcp_error(&format!("Unknown share tool: {other}")),
                };
                self.handle_mcp_share_tool(peer_id, &thread_id, turn, tool, target, fresh)
            }
            mcp::TOOL_CLICK
            | mcp::TOOL_DOUBLE_CLICK
            | mcp::TOOL_DRAG
            | mcp::TOOL_SCROLL
            | mcp::TOOL_TYPE
            | mcp::TOOL_KEY
            | mcp::TOOL_ZOOM => {
                let (turn, subagent_id) = if is_subagent {
                    let Some((sub_turn, sub_id)) = caller_session_id.as_deref().and_then(|sid| {
                        self.turns
                            .working_subagents
                            .values()
                            .find(|s| s.harness_session_id == sid && s.stop_asked.is_none())
                            .map(|s| (s.turn, s.subagent_id.clone()))
                    }) else {
                        return mcp_error("Could not identify an active subagent for this tool call.");
                    };
                    (sub_turn, Some(sub_id))
                } else {
                    if let Err(msg) = require_active_main_turn("This turn was stopped.") {
                        return mcp_error(&msg);
                    }
                    let turn = self
                        .turns
                        .working_turns
                        .get(&thread_id)
                        .map(|active| active.turn)
                        .unwrap_or(1);
                    (turn, None)
                };
                let op = match parse_input_tool_args(tool, arguments) {
                    Ok(op) => op,
                    Err(msg) => {
                        let broadcasts = if tool == mcp::TOOL_ZOOM {
                            Vec::new()
                        } else {
                            self.record_failed_input_parse_act(&thread_id, turn, subagent_id.as_deref(), tool, &msg)
                        };
                        let mut outcome = mcp_error(&msg);
                        outcome.broadcasts = broadcasts;
                        return outcome;
                    }
                };
                self.handle_mcp_input_tool(peer_id, &thread_id, turn, subagent_id, tool, op)
            }
            mcp::TOOL_WAIT => {
                let (turn, subagent_id) = if is_subagent {
                    let Some((sub_turn, sub_id)) = caller_session_id.as_deref().and_then(|sid| {
                        self.turns
                            .working_subagents
                            .values()
                            .find(|s| s.harness_session_id == sid && s.stop_asked.is_none())
                            .map(|s| (s.turn, s.subagent_id.clone()))
                    }) else {
                        return mcp_error("Could not identify an active subagent for this tool call.");
                    };
                    (sub_turn, Some(sub_id))
                } else {
                    if let Err(msg) = require_active_main_turn("This turn was stopped.") {
                        return mcp_error(&msg);
                    }
                    let turn = self
                        .turns
                        .working_turns
                        .get(&thread_id)
                        .map(|active| active.turn)
                        .unwrap_or(1);
                    (turn, None)
                };
                self.handle_mcp_wait_tool(peer_id, &thread_id, turn, subagent_id, arguments)
            }
            mcp::TOOL_READ_TERMINAL => {
                let (turn, subagent_id) = if is_subagent {
                    let Some((sub_turn, sub_id)) = caller_session_id.as_deref().and_then(|sid| {
                        self.turns
                            .working_subagents
                            .values()
                            .find(|s| s.harness_session_id == sid && s.stop_asked.is_none())
                            .map(|s| (s.turn, s.subagent_id.clone()))
                    }) else {
                        return mcp_error("Could not identify an active subagent for this tool call.");
                    };
                    (sub_turn, Some(sub_id))
                } else {
                    if let Err(msg) = require_active_main_turn("This turn was stopped.") {
                        return mcp_error(&msg);
                    }
                    let turn = self
                        .turns
                        .working_turns
                        .get(&thread_id)
                        .map(|active| active.turn)
                        .unwrap_or(1);
                    (turn, None)
                };
                let (id, scope) = match super::terminal::parse_read_terminal_args(arguments) {
                    Ok(parsed) => parsed,
                    Err(msg) => return mcp_error(&msg),
                };
                self.handle_mcp_read_terminal(peer_id, &thread_id, turn, subagent_id, id, scope)
            }
            mcp::TOOL_SET_WAIT | mcp::TOOL_LIST_WAITS | mcp::TOOL_END_WAIT => {
                // A wait belongs to the thread, whichever of its sessions sets it.
                if is_subagent {
                    let live_sub = caller_session_id.as_deref().is_some_and(|sid| {
                        self.turns
                            .working_subagents
                            .values()
                            .any(|s| s.harness_session_id == sid && s.stop_asked.is_none())
                    });
                    if !live_sub {
                        return mcp_error("Could not identify an active subagent for this tool call.");
                    }
                } else if let Err(msg) =
                    require_active_main_turn("The person stopped this thread. No wait is set until their next message.")
                {
                    return mcp_error(&msg);
                }
                match tool {
                    mcp::TOOL_SET_WAIT => self.handle_mcp_set_wait(&thread_id, arguments, log),
                    mcp::TOOL_LIST_WAITS => self.handle_mcp_list_waits(&thread_id, log),
                    _ => self.handle_mcp_end_wait(&thread_id, arguments, log),
                }
            }
            mcp::TOOL_RUN_AS_ROOT | mcp::TOOL_RUN_AS_ROOT_IN_ORDER => {
                let turn = if is_subagent {
                    let Some(sub_turn) = caller_session_id.as_deref().and_then(|sid| {
                        self.turns
                            .working_subagents
                            .values()
                            .find(|s| s.harness_session_id == sid && s.stop_asked.is_none())
                            .map(|s| s.turn)
                    }) else {
                        return mcp_error("Could not identify an active subagent for this tool call.");
                    };
                    sub_turn
                } else {
                    if let Err(msg) = require_active_main_turn("This turn was stopped.") {
                        return mcp_error(&msg);
                    }
                    self.turns
                        .working_turns
                        .get(&thread_id)
                        .map(|active| active.turn)
                        .unwrap_or(1)
                };
                let acts = if tool == mcp::TOOL_RUN_AS_ROOT {
                    super::root_asks::parse_command(arguments).map(|act| vec![act])
                } else {
                    super::root_asks::parse_list(arguments)
                };
                match acts {
                    Ok(acts) => self.begin_root_ask(peer_id, &thread_id, turn, acts, log),
                    Err(msg) => mcp_error(&msg),
                }
            }
            other => {
                super::refresh_actions_catalog(&mut self.actions, &mut self.harnesses);
                let Some(action) = self.actions.get(other).cloned() else {
                    return mcp_error(&format!("Unknown tool: {other}"));
                };
                if is_subagent {
                    let live_sub = caller_session_id.as_deref().is_some_and(|sid| {
                        self.turns
                            .working_subagents
                            .values()
                            .any(|s| s.harness_session_id == sid && s.stop_asked.is_none())
                    });
                    if !live_sub {
                        return mcp_error("Could not identify an active subagent for this tool call.");
                    }
                } else if let Err(msg) = require_active_main_turn("This turn was stopped.") {
                    return mcp_error(&msg);
                }
                // An action that changes the system as root waits on the
                // person's ask over the Agent's surface (ADR 0054, #566).
                if action.needs_root && action.mutates {
                    let args = match arguments {
                        Value::Null => json!({}),
                        Value::Object(_) => arguments.clone(),
                        _ => return mcp_error(&format!("{} arguments must be a JSON object.", action.tool_name)),
                    };
                    let turn = caller_session_id
                        .as_deref()
                        .filter(|_| is_subagent)
                        .and_then(|sid| {
                            self.turns
                                .working_subagents
                                .values()
                                .find(|s| s.harness_session_id == sid)
                                .map(|s| s.turn)
                        })
                        .or_else(|| self.turns.working_turns.get(&thread_id).map(|active| active.turn))
                        .unwrap_or(1);
                    let act = crowbar_ipc::root_helper::RootAct::Action {
                        thing: action.thing.clone(),
                        act: action.act.clone(),
                        args,
                    };
                    return self.begin_root_ask(peer_id, &thread_id, turn, vec![act], log);
                }
                let Some(bin) = self.actions.binary().map(Path::to_path_buf) else {
                    return mcp_error("The crowbar command is not configured.");
                };
                if !matches!(arguments, Value::Null | Value::Object(_)) {
                    return mcp_error(&format!("{} arguments must be a JSON object.", action.tool_name));
                }
                let cgroup_dir = self.cgroups.prepare_thread_group(&thread_id, log);
                // Every action runs with the thread's own Wayland socket, so
                // one that reaches Fulcrum does so as this thread.
                let wayland_display = self.thread_wayland_socket(&thread_id, log);
                self.sync_fulcrum_wayland_generation();
                let turn = self.turns.working_turns.get(&thread_id).map(|t| t.turn);
                self.pending_actions.spawn(
                    peer_id,
                    thread_id,
                    turn,
                    bin,
                    action,
                    arguments.clone(),
                    cgroup_dir,
                    wayland_display,
                );
                RequestOutcome {
                    reply: None,
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
        }
    }

    /// Creates the target project directory (if missing) and updates the thread
    /// record and harness session lifecycle.
    fn apply_make_project(
        &mut self,
        thread_id: &str,
        meta: &ThreadMeta,
        target: &Path,
        from_active_turn: bool,
        log: &mut Log,
    ) -> Result<(String, bool, Vec<Broadcast>), (&'static str, String)> {
        let Some(target_str) = target.to_str().map(str::to_string) else {
            return Err((
                "invalid-request",
                "Project folder resolves to a path that is not valid UTF-8.".to_string(),
            ));
        };
        let created = project::ensure_project_dir(target).map_err(|e| (e.code(), e.message().to_string()))?;
        if target_str == meta.cwd {
            return Ok((target_str, created, Vec::new()));
        }

        let has_prior = meta.latest_turn.is_some();
        let old_session = meta.harness_session_id.clone().filter(|s| !s.is_empty()).or_else(|| {
            self.thread_harness(thread_id)
                .and_then(|h| h.session_for_thread(thread_id))
                .map(str::to_string)
        });

        self.store
            .move_thread_to_project(thread_id, &target_str, has_prior, old_session.as_deref(), unix_now())
            .map_err(|err| {
                store_failed(log, &err);
                ("storage-error", err)
            })?;

        // A wait on a file hears the new project folder, not the old one.
        self.forget_thread_file_scopes(thread_id);

        // Any active turn on the old session must no longer clear `needs_handoff`
        // when it emits output or finishes: the flag in SQLite now belongs to
        // this newer move, not the old session's handoff.
        if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
            active.handoff_pending = false;
        }

        let retired_turn = self
            .turns
            .working_turns
            .get(thread_id)
            .map(|active| active.turn)
            .or(meta.latest_turn);
        if from_active_turn && self.turns.has_live_session_work(thread_id) {
            self.turns
                .pending_session_resets
                .insert(thread_id.to_string(), retired_turn);
        } else {
            self.turns.pending_session_resets.remove(thread_id);
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.detach_session(thread_id, retired_turn);
            }
            self.turns.forget_desktop_context(thread_id);
            self.drop_thread_capture_sessions(thread_id);
            self.mcp.forget_thread(thread_id);
        }

        let broadcasts = vec![Broadcast {
            thread_id: thread_id.to_string(),
            message: json!({
                "event": "thread-updated",
                "thread": thread_id,
                "cwd": target_str,
            }),
        }];
        Ok((target_str, created, broadcasts))
    }

    /// Detaches a moved thread's pre-move harness session once no live work
    /// remains on it. Returns `true` when no pre-move session remains attached
    /// (either none was pending or it was just detached).
    pub(super) fn flush_pending_session_reset(&mut self, thread_id: &str) -> bool {
        if !self.turns.pending_session_resets.contains_key(thread_id) {
            return true;
        }
        if self.turns.has_live_session_work(thread_id) {
            return false;
        }
        let retired_turn = self.turns.pending_session_resets.remove(thread_id).flatten();
        if let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.detach_session(thread_id, retired_turn);
        }
        self.turns.forget_desktop_context(thread_id);
        self.drop_thread_capture_sessions(thread_id);
        self.mcp.forget_thread(thread_id);
        true
    }

    /// Clears `needs_handoff` in SQLite once the harness acknowledges or
    /// answers a turn that carried `<thread-history>`.
    pub(super) fn mark_handoff_delivered(&mut self, thread_id: &str, log: &mut Log) {
        if let Some(active) = self.turns.working_turns.get_mut(thread_id)
            && active.handoff_pending
            && matches!(active.dispatch, TurnDispatch::PromptInFlight { .. })
        {
            active.handoff_pending = false;
            if let Err(err) = self.store.clear_needs_handoff(thread_id) {
                store_failed(log, &err);
            }
        }
    }
}

fn parse_input_tool_args(tool: &str, arguments: &Value) -> Result<PendingInputOp, String> {
    let map = arguments
        .as_object()
        .ok_or_else(|| format!("{tool} arguments must be a JSON object."))?;
    let id = map
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{tool} requires a non-empty string 'id' argument."))?
        .to_string();
    if id.len() > 64 {
        return Err(format!("{tool} 'id' exceeds 64 bytes."));
    }
    if !super::turns::is_valid_window_id(&id) {
        let guidance = if tool == mcp::TOOL_ZOOM {
            "Zoom targets an open app window; call desktop_context to find a window ID and capture(id=\"0x...\") first."
        } else {
            "Input tools only target open app windows, not displays or bare desktop space; call desktop_context to find a window ID first."
        };
        return Err(format!(
            "{id:?} is not a window ID (window IDs look like \"0x5\" from desktop_context). {guidance}"
        ));
    }

    let parse_i32 = |key: &str| -> Result<i32, String> {
        let v = map
            .get(key)
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("{tool} requires an integer '{key}' argument."))?;
        i32::try_from(v).map_err(|_| format!("{tool} '{key}' is out of range."))
    };
    let parse_opt_i32 = |key: &str, default: i32| -> Result<i32, String> {
        match map.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(val) => {
                let v = val
                    .as_i64()
                    .ok_or_else(|| format!("{tool} '{key}' must be an integer."))?;
                i32::try_from(v).map_err(|_| format!("{tool} '{key}' is out of range."))
            }
        }
    };
    let parse_button = || -> Result<String, String> {
        match map.get("button") {
            None | Some(Value::Null) => Ok("left".to_string()),
            Some(Value::String(s)) if matches!(s.as_str(), "left" | "right" | "middle") => Ok(s.clone()),
            _ => Err(format!("{tool} 'button' must be 'left', 'right', or 'middle'.")),
        }
    };
    let parse_wait_ms = || -> Result<Option<u64>, String> {
        match map.get("wait_ms") {
            None | Some(Value::Null) => Ok(None),
            Some(val) => {
                let v = val
                    .as_u64()
                    .filter(|&ms| ms <= 5000)
                    .ok_or_else(|| format!("{tool} 'wait_ms' must be an integer between 0 and 5000."))?;
                Ok(Some(v))
            }
        }
    };
    let parse_capture = || -> Result<bool, String> {
        match map.get("capture") {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            _ => Err(format!("{tool} 'capture' must be a boolean.")),
        }
    };
    let check_allowed = |allowed: &[&str]| -> Result<(), String> {
        if let Some(extra) = map.keys().find(|k| !allowed.contains(&k.as_str())) {
            return Err(format!("{tool} does not accept the '{extra}' argument."));
        }
        Ok(())
    };

    match tool {
        mcp::TOOL_CLICK | mcp::TOOL_DOUBLE_CLICK => {
            check_allowed(&["id", "x", "y", "button", "wait_ms", "capture"])?;
            Ok(PendingInputOp::Click {
                id,
                x: parse_i32("x")?,
                y: parse_i32("y")?,
                button: parse_button()?,
                count: if tool == mcp::TOOL_DOUBLE_CLICK { 2 } else { 1 },
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_DRAG => {
            check_allowed(&["id", "from_x", "from_y", "to_x", "to_y", "button", "wait_ms", "capture"])?;
            Ok(PendingInputOp::Drag {
                id,
                from_x: parse_i32("from_x")?,
                from_y: parse_i32("from_y")?,
                to_x: parse_i32("to_x")?,
                to_y: parse_i32("to_y")?,
                button: parse_button()?,
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_SCROLL => {
            check_allowed(&["id", "x", "y", "dx", "dy", "wait_ms", "capture"])?;
            let dx = parse_opt_i32("dx", 0)?;
            let dy = parse_opt_i32("dy", 0)?;
            if dx == 0 && dy == 0 {
                return Err("scroll requires a non-zero 'dx' or 'dy' argument.".to_string());
            }
            if !(-100..=100).contains(&dx) || !(-100..=100).contains(&dy) {
                return Err("scroll 'dx' and 'dy' must be between -100 and 100.".to_string());
            }
            Ok(PendingInputOp::Scroll {
                id,
                x: parse_i32("x")?,
                y: parse_i32("y")?,
                dx,
                dy,
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_TYPE => {
            check_allowed(&["id", "text", "wait_ms", "capture"])?;
            let text = map
                .get("text")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "type requires a non-empty string 'text' argument.".to_string())?
                .to_string();
            if text.len() > 2048 {
                return Err("type 'text' exceeds 2048 bytes per call; split longer text into chunks.".to_string());
            }
            if serde_json::to_string(&text).map_or(usize::MAX, |s| s.len()) > 3584 {
                return Err(
                    "type 'text' is too large after JSON escaping for Fulcrum's 4096-byte frame limit; split into smaller chunks."
                        .to_string(),
                );
            }
            Ok(PendingInputOp::Type {
                id,
                text,
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_KEY => {
            check_allowed(&["id", "key", "wait_ms", "capture"])?;
            let key = map
                .get("key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "key requires a non-empty string 'key' argument.".to_string())?
                .to_string();
            if key.len() > 128 {
                return Err("key 'key' exceeds 128 bytes.".to_string());
            }
            Ok(PendingInputOp::Key {
                id,
                key,
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_ZOOM => {
            check_allowed(&["id", "x", "y", "width", "height"])?;
            let x = parse_i32("x")?;
            let y = parse_i32("y")?;
            let width = parse_i32("width")?;
            let height = parse_i32("height")?;
            if x < 0 || y < 0 || width <= 0 || height <= 0 {
                return Err("zoom requires non-negative 'x'/'y' and positive 'width'/'height'.".to_string());
            }
            Ok(PendingInputOp::Zoom {
                id,
                x,
                y,
                width,
                height,
            })
        }
        other => Err(format!("Unknown input tool: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_input_tool_args_rejects_display_names_and_bare_hex_prefix_across_all_input_tools() {
        let cases = [
            (mcp::TOOL_CLICK, json!({ "id": "HDMI-A-2", "x": 10, "y": 20 })),
            (mcp::TOOL_TYPE, json!({ "id": "HDMI-A-2", "text": "hi" })),
            (mcp::TOOL_KEY, json!({ "id": "DP-1", "key": "Return" })),
            (mcp::TOOL_TYPE, json!({ "id": "0x", "text": "hi" })),
            (mcp::TOOL_KEY, json!({ "id": "0xZZ", "key": "Return" })),
            (
                mcp::TOOL_ZOOM,
                json!({ "id": "HDMI-A-2", "x": 0, "y": 0, "width": 50, "height": 50 }),
            ),
        ];
        for (tool, args) in cases {
            let err = parse_input_tool_args(tool, &args).unwrap_err();
            assert!(
                err.contains("not a window ID"),
                "{tool} with {args} should reject non-window ID cleanly, got: {err}"
            );
        }
        assert!(parse_input_tool_args(mcp::TOOL_TYPE, &json!({ "id": "0x2a", "text": "ok" })).is_ok());
        assert!(parse_input_tool_args(mcp::TOOL_KEY, &json!({ "id": "0x2a", "key": "Return" })).is_ok());
    }
}
