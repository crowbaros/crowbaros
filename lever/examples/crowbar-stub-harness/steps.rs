use super::script::{AgyCallStep, AskStep, ElicitStep, Step, parse_tool_kind, parse_tool_status};
use super::{Asked, Asking, CancelFlag, Writer};
use agent_client_protocol_schema::v1::{
    AvailableCommandsUpdate, CLIENT_METHOD_NAMES, ContentBlock, ContentChunk, Diff, JsonRpcMessage, McpServer,
    McpServerStdio, PROTOCOL_LEVEL_METHOD_NAMES, PermissionOption, PermissionOptionKind, Request, RequestId,
    RequestPermissionRequest, SessionId, SessionInfoUpdate, SessionUpdate, TextContent, ToolCall, ToolCallContent,
    ToolCallId, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

pub(super) fn act_update(writer: &Writer, session_id: &SessionId, id: &str, status: ToolCallStatus, text: &str) {
    let fields = ToolCallUpdateFields::new()
        .status(status)
        .content(vec![ToolCallContent::from(ContentBlock::from(text.to_string()))]);
    writer.send_update(
        session_id,
        SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(ToolCallId::new(id.to_string()), fields)),
    );
}

pub(super) fn ask(
    writer: &Writer,
    session_id: &SessionId,
    asking: &Asking<'_>,
    cancel: Option<&CancelFlag>,
    step: &AskStep,
) -> Asked {
    let AskStep {
        id,
        options,
        tool_kind,
        title,
        raw_input,
        diff,
        output,
        withdraw_after_ms,
        request_without_kind,
        request_without_call,
        run_ms,
    } = step;
    let (id, title, raw_input, diff, output) = (
        id.as_str(),
        title.as_str(),
        raw_input.as_ref(),
        diff.as_ref(),
        output.as_deref(),
    );
    let kind = parse_tool_kind(tool_kind);
    let permission = if kind == ToolKind::Execute { "bash" } else { "edit" };
    let mut fields = ToolCallUpdateFields::new().title(title.to_string());
    if !request_without_kind {
        fields = fields.kind(kind);
    }
    if let Some(input) = raw_input {
        fields = fields.raw_input(input.clone());
    }
    if let Some(d) = diff {
        let mut change = Diff::new(PathBuf::from(&d.path), d.new.clone());
        if let Some(old) = &d.old {
            change = change.old_text(old.clone());
        }
        fields = fields.content(vec![ToolCallContent::Diff(change)]);
    }
    let mut call = ToolCall::new(ToolCallId::new(id.to_string()), title.to_string())
        .kind(kind)
        .status(ToolCallStatus::InProgress);
    if let Some(input) = raw_input {
        call = call.raw_input(input.clone());
    }
    if !request_without_call {
        writer.send_update(session_id, SessionUpdate::ToolCall(call));
    }

    let sid = session_id.0.as_ref().to_string();
    let mode = asking
        .session_modes
        .lock()
        .unwrap()
        .get(&sid)
        .cloned()
        .unwrap_or_else(|| asking.modes.default.clone());
    let rule = if asking.modes.offered {
        asking.modes.rule(&mode, permission)
    } else {
        "allow".to_string()
    };
    let allowed_always = asking
        .always
        .lock()
        .unwrap()
        .get(&sid)
        .is_some_and(|granted| granted.iter().any(|p| p == permission));
    if rule == "deny" {
        act_update(
            writer,
            session_id,
            id,
            ToolCallStatus::Failed,
            "Not allowed in this mode",
        );
        return Asked::Went;
    }
    if (rule == "ask" || options.is_some()) && !allowed_always {
        let n = asking.next_request.fetch_add(1, Ordering::Relaxed);
        let request_id = RequestId::Number(n as i64);
        let (tx, rx) = std::sync::mpsc::channel();
        asking.replies.lock().unwrap().insert(n.to_string(), tx);
        let options = options.clone().unwrap_or_else(|| {
            vec![
                PermissionOption::new("once", "Allow once", PermissionOptionKind::AllowOnce),
                PermissionOption::new("always", "Always allow", PermissionOptionKind::AllowAlways),
                PermissionOption::new("reject", "Reject", PermissionOptionKind::RejectOnce),
            ]
        });
        let request = RequestPermissionRequest::new(
            session_id.clone(),
            ToolCallUpdate::new(ToolCallId::new(id.to_string()), fields),
            options,
        );
        writer.send(
            &serde_json::to_value(JsonRpcMessage::wrap(Request {
                id: request_id.clone(),
                method: CLIENT_METHOD_NAMES.session_request_permission.into(),
                params: Some(&request),
            }))
            .expect("serialize permission request"),
        );
        let asked_at = std::time::Instant::now();
        let answer = loop {
            let given_up = withdraw_after_ms.is_some_and(|ms| asked_at.elapsed() >= Duration::from_millis(ms));
            if given_up || cancel.is_some_and(CancelFlag::is_cancelled) {
                asking.replies.lock().unwrap().remove(&n.to_string());
                writer.send(&json!({
                    "jsonrpc": "2.0",
                    "method": PROTOCOL_LEVEL_METHOD_NAMES.cancel_request,
                    "params": { "requestId": n },
                }));
                break None;
            }
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(reply) => break Some(reply),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break None,
            }
        };
        let chosen = answer
            .as_ref()
            .and_then(|r| r.pointer("/result/outcome"))
            .filter(|o| o.get("outcome").and_then(Value::as_str) == Some("selected"))
            .and_then(|o| o.get("optionId").and_then(Value::as_str))
            .and_then(|id| request.options.iter().find(|o| o.option_id.0.as_ref() == id))
            .map(|option| option.kind);
        match chosen {
            Some(PermissionOptionKind::AllowOnce) => {}
            Some(PermissionOptionKind::AllowAlways) => {
                asking
                    .always
                    .lock()
                    .unwrap()
                    .entry(sid)
                    .or_default()
                    .push(permission.to_string());
            }
            _ => {
                act_update(
                    writer,
                    session_id,
                    id,
                    ToolCallStatus::Failed,
                    "The user declined this tool call",
                );
                return Asked::Ended;
            }
        }
    }
    thread::sleep(Duration::from_millis(*run_ms));
    act_update(
        writer,
        session_id,
        id,
        ToolCallStatus::Completed,
        output.unwrap_or("ran"),
    );
    Asked::Went
}

pub(super) fn elicit(writer: &Writer, session_id: &SessionId, asking: &Asking<'_>, step: &ElicitStep) {
    let n = asking.next_request.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = std::sync::mpsc::channel();
    asking.replies.lock().unwrap().insert(n.to_string(), tx);
    let mut params = step.params.clone();
    if params.get("sessionId").is_none() && params.get("requestId").is_none() {
        params["sessionId"] = json!(session_id);
    }
    writer.send(&json!({
        "jsonrpc": "2.0", "id": n, "method": CLIENT_METHOD_NAMES.elicitation_create, "params": params
    }));
    for update in &step.updates {
        writer.send_raw_update(session_id, update.clone());
    }
    if step.withdraw {
        writer.send(&json!({
            "jsonrpc": "2.0", "method": PROTOCOL_LEVEL_METHOD_NAMES.cancel_request, "params": {"requestId": n}
        }));
    }
    if !step.finish {
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}

pub(super) fn emit_step(
    writer: &Writer,
    session_id: &SessionId,
    step: &Step,
    cancel: Option<&CancelFlag>,
    model: Option<&str>,
) -> bool {
    match step {
        Step::PauseMs { ms } => {
            let dur = Duration::from_millis(*ms);
            if let Some(flag) = cancel {
                return flag.sleep_or_cancel(dur);
            }
            thread::sleep(dur);
        }
        Step::AwaitFile { path } => {
            let poll = Duration::from_millis(10);
            while !Path::new(path).exists() {
                match cancel {
                    Some(flag) if flag.sleep_or_cancel(poll) => return true,
                    Some(_) => {}
                    None => thread::sleep(poll),
                }
            }
        }
        Step::SendToThread { socket, text, reply } => {
            use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, FramedStream, VERSION_1};
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let mut peer = FramedStream::connect_before(Path::new(socket), DEFAULT_MAX_FRAME, deadline).unwrap();
            peer.handshake_before(VERSION_1, deadline).unwrap();
            let thread = std::env::var(super::ENV_THREAD_ID).unwrap();
            peer.write_frame_before(&json!({"op":"send","thread":thread,"text":text}), deadline)
                .unwrap();
            loop {
                let message: Value = peer.read_frame_before(deadline).unwrap();
                if message.get("reply").is_some() {
                    let temp = Path::new(reply).with_extension("part");
                    std::fs::write(&temp, message.to_string()).unwrap();
                    std::fs::rename(temp, reply).unwrap();
                    break;
                }
            }
        }
        Step::UserText { text } => {
            writer.send_update(
                session_id,
                SessionUpdate::UserMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(text.clone())))),
            );
        }
        Step::Text { text } => {
            let rendered = match model {
                Some(m) => text.replace("{model}", m),
                None => text.clone(),
            };
            writer.send_update(
                session_id,
                SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(rendered)))),
            );
        }
        Step::Act {
            id,
            tool_kind,
            title,
            status,
            content,
            raw_input,
            raw_output,
        } => {
            let mut tc = ToolCall::new(ToolCallId::new(id.clone()), title.clone())
                .kind(parse_tool_kind(tool_kind))
                .status(parse_tool_status(status));
            if let Some(text) = content {
                tc = tc.content(vec![ToolCallContent::from(ContentBlock::from(text.clone()))]);
            }
            if let Some(input) = raw_input {
                tc = tc.raw_input(input.clone());
            }
            if let Some(output) = raw_output {
                tc = tc.raw_output(output.clone());
            }
            writer.send_update(session_id, SessionUpdate::ToolCall(tc));
        }
        Step::ActUpdate {
            id,
            tool_kind,
            title,
            status,
            content,
            raw_output,
        } => {
            let mut fields = ToolCallUpdateFields::new();
            if let Some(kind) = tool_kind {
                fields = fields.kind(parse_tool_kind(kind));
            }
            if let Some(title) = title {
                fields = fields.title(title.clone());
            }
            if let Some(status) = status {
                fields = fields.status(parse_tool_status(status));
            }
            if let Some(text) = content {
                fields = fields.content(vec![ToolCallContent::from(ContentBlock::from(text.clone()))]);
            }
            if let Some(output) = raw_output {
                fields = fields.raw_output(output.clone());
            }
            writer.send_update(
                session_id,
                SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(ToolCallId::new(id.clone()), fields)),
            );
        }
        Step::Title { title } => {
            writer.send_update(
                session_id,
                SessionUpdate::SessionInfoUpdate(SessionInfoUpdate::new().title(title.clone())),
            );
        }
        Step::Thought { text } => {
            writer.send_update(
                session_id,
                SessionUpdate::AgentThoughtChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(text.clone())))),
            );
        }
        Step::AvailableCommands => {
            writer.send_update(
                session_id,
                SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(Vec::new())),
            );
        }
        Step::Unknown { update } => {
            writer.send_raw_update(session_id, update.clone());
        }
        Step::Flood { bytes } => writer.send_unfinished(&vec![b'x'; *bytes]),
        Step::Spawn {
            pid_file,
            detach: true,
            command,
        } => {
            let body = command.as_deref().unwrap_or("sleep 600");
            let script = format!("({body}) >/dev/null 2>&1 & echo $! > \"$1\"");
            let _ = std::process::Command::new("sh")
                .arg("-c")
                .arg(&script)
                .arg("sh")
                .arg(pid_file)
                .status();
        }
        Step::Spawn {
            pid_file,
            detach: false,
            command,
        } => {
            let spawned = if let Some(body) = command.as_deref() {
                std::process::Command::new("sh").arg("-c").arg(body).spawn()
            } else {
                std::process::Command::new("sleep").arg("600").spawn()
            };
            if let Ok(child) = spawned {
                let _ = std::fs::write(pid_file, child.id().to_string());
                // Leave child running intentionally so Lever or stub shutdown handles it.
                std::mem::forget(child);
            }
        }
        Step::Ask(_)
        | Step::Elicit(_)
        | Step::AwaitSteer { .. }
        | Step::ModeChange { .. }
        | Step::SubagentStart { .. }
        | Step::SubagentText { .. }
        | Step::SubagentAct { .. }
        | Step::SubagentAsk { .. }
        | Step::SubagentEnd { .. }
        | Step::SubagentStall { .. }
        | Step::McpCall { .. }
        | Step::AgyCall(_) => {}
    }
    false
}

pub(super) struct McpCallSpec<'a> {
    pub(super) id: &'a str,
    pub(super) server: &'a str,
    pub(super) tool: &'a str,
    pub(super) arguments: &'a Value,
    pub(super) send_meta_session: bool,
    pub(super) reply: Option<&'a str>,
}

/// Runs one scripted MCP tool call step: checks the session's permission rule
/// (raising `session/request_permission` in Ask first mode), spawns the stdio
/// MCP command from `mcp_servers`, performs MCP `initialize` + `tools/list` +
/// `tools/call`, and reports the act and optional reply text.
pub(super) fn run_mcp_call(
    writer: &Writer,
    session_id: &SessionId,
    session_cwd: &str,
    asking: &Asking<'_>,
    cancel: &CancelFlag,
    mcp_servers: &[McpServer],
    spec: McpCallSpec<'_>,
) -> Asked {
    let McpCallSpec {
        id,
        server,
        tool,
        arguments,
        send_meta_session,
        reply,
    } = spec;
    let title = format!("{server}_{tool}");
    let permission = format!("{server}_*");
    let mut call = ToolCall::new(ToolCallId::new(id.to_string()), title.clone())
        .kind(ToolKind::Other)
        .status(ToolCallStatus::InProgress)
        .raw_input(arguments.clone());
    writer.send_update(session_id, SessionUpdate::ToolCall(call.clone()));

    let sid = session_id.0.as_ref().to_string();
    let mode = asking
        .session_modes
        .lock()
        .unwrap()
        .get(&sid)
        .cloned()
        .unwrap_or_else(|| asking.modes.default.clone());
    let rule = if asking.modes.offered {
        asking.modes.rule_for_tool(&mode, &title, &permission)
    } else {
        "allow".to_string()
    };
    let allowed_always = asking
        .always
        .lock()
        .unwrap()
        .get(&sid)
        .is_some_and(|granted| granted.iter().any(|p| p == &title || p == &permission));
    if rule == "deny" {
        act_update(
            writer,
            session_id,
            id,
            ToolCallStatus::Failed,
            "Not allowed in this mode",
        );
        return Asked::Went;
    }
    if rule == "ask" && !allowed_always {
        let n = asking.next_request.fetch_add(1, Ordering::Relaxed);
        let request_id = RequestId::Number(n as i64);
        let (tx, rx) = std::sync::mpsc::channel();
        asking.replies.lock().unwrap().insert(n.to_string(), tx);
        let options = vec![
            PermissionOption::new("once", "Allow once", PermissionOptionKind::AllowOnce),
            PermissionOption::new("always", "Always allow", PermissionOptionKind::AllowAlways),
            PermissionOption::new("reject", "Reject", PermissionOptionKind::RejectOnce),
        ];
        let fields = ToolCallUpdateFields::new()
            .title(title.clone())
            .kind(ToolKind::Other)
            .raw_input(arguments.clone());
        let req = RequestPermissionRequest::new(
            session_id.clone(),
            ToolCallUpdate::new(ToolCallId::new(id.to_string()), fields),
            options,
        );
        writer.send(
            &serde_json::to_value(JsonRpcMessage::wrap(Request {
                id: request_id,
                method: CLIENT_METHOD_NAMES.session_request_permission.into(),
                params: Some(req),
            }))
            .expect("serialize permission request"),
        );
        let Some(answer) = wait_for_answer(writer, asking, cancel, n, &rx) else {
            return Asked::Ended;
        };
        let chosen = answer
            .pointer("/result/outcome")
            .filter(|o| o.get("outcome").and_then(Value::as_str) == Some("selected"))
            .and_then(|o| o.get("optionId").and_then(Value::as_str));
        match chosen {
            Some("once") => {}
            Some("always") => {
                asking
                    .always
                    .lock()
                    .unwrap()
                    .entry(sid.clone())
                    .or_default()
                    .push(permission);
            }
            _ => {
                act_update(writer, session_id, id, ToolCallStatus::Failed, "Rejected by the person");
                return Asked::Ended;
            }
        }
    }

    let Some(stdio) = mcp_servers.iter().find_map(|s| match s {
        McpServer::Stdio(stdio) if stdio.name == server || stdio.name.starts_with(&format!("{server}_")) => Some(stdio),
        _ => None,
    }) else {
        let msg = format!("MCP server '{server}' not found");
        act_update(writer, session_id, id, ToolCallStatus::Failed, &msg);
        return Asked::Went;
    };

    let outcome = invoke_stdio_mcp(
        stdio,
        session_cwd,
        tool,
        arguments,
        send_meta_session.then_some(sid.as_str()),
    );
    call.status = if outcome.0 {
        ToolCallStatus::Completed
    } else {
        ToolCallStatus::Failed
    };
    act_update(writer, session_id, id, call.status, &outcome.1);
    if cancel.is_cancelled() {
        return Asked::Ended;
    }
    if let Some(template) = reply {
        let text = template.replace("{mcp_result}", &outcome.1);
        writer.send_update(
            session_id,
            SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::from(text))),
        );
    }
    Asked::Went
}

fn wait_for_answer(
    writer: &Writer,
    asking: &Asking<'_>,
    cancel: &CancelFlag,
    request: u64,
    replies: &std::sync::mpsc::Receiver<Value>,
) -> Option<Value> {
    loop {
        if cancel.is_cancelled() {
            asking.replies.lock().unwrap().remove(&request.to_string());
            writer.send(&json!({
                "jsonrpc": "2.0",
                "method": PROTOCOL_LEVEL_METHOD_NAMES.cancel_request,
                "params": { "requestId": request },
            }));
            return None;
        }
        match replies.recv_timeout(Duration::from_millis(20)) {
            Ok(reply) => return Some(reply),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

pub(super) struct AgyCallSpec<'a> {
    pub(super) step: &'a AgyCallStep,
    pub(super) mode_after: Option<Value>,
}

pub(super) fn run_agy_call(
    writer: &Writer,
    session_id: &SessionId,
    session_cwd: &str,
    asking: &Asking<'_>,
    cancel: &CancelFlag,
    mcp_servers: &[McpServer],
    spec: AgyCallSpec<'_>,
) -> Asked {
    let AgyCallSpec { step, mode_after } = spec;
    let server = |name: &str| {
        mcp_servers.iter().find_map(|server| match server {
            McpServer::Stdio(stdio) if name == "{crowbar}" || stdio.name == name => Some(stdio),
            _ => None,
        })
    };
    let mut input = step.input.clone();
    let stdio = input["ServerName"].as_str().and_then(server);
    if let Some(stdio) = stdio {
        input["ServerName"] = json!(stdio.name);
    }
    let call = |status: &str| {
        json!({
            "sessionUpdate": "tool_call", "toolCallId": step.id, "name": step.name, "args": input,
            "status": status, "kind": step.tool_kind, "title": step.title, "rawInput": input
        })
    };
    let ended = |status: &str, text: &str| {
        let mut update = call(status);
        update["sessionUpdate"] = json!("tool_call_update");
        update["rawOutput"] = json!(text);
        update["content"] = json!([{"type": "content", "content": {"type": "text", "text": text}}]);
        writer.send_raw_update(session_id, update);
    };
    writer.send_raw_update(session_id, call("in_progress"));
    let n = asking.next_request.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = std::sync::mpsc::channel();
    asking.replies.lock().unwrap().insert(n.to_string(), tx);
    let mut messages = vec![json!({
        "jsonrpc": "2.0", "id": n, "method": CLIENT_METHOD_NAMES.session_request_permission,
        "params": {"sessionId": session_id.0.as_ref(), "toolCall": call("pending"), "options": step.options}
    })];
    messages.extend(mode_after);
    writer.send_together(&messages);
    let Some(answer) = wait_for_answer(writer, asking, cancel, n, &rx) else {
        return Asked::Ended;
    };
    let chosen = &answer["result"]["outcome"]["optionId"];
    let allowed = step.options.as_array().into_iter().flatten().any(|option| {
        option["optionId"] == *chosen && option["kind"].as_str().is_some_and(|kind| kind.starts_with("allow"))
    });
    if !allowed {
        ended("failed", "user denied permission");
        return Asked::Went;
    }
    let (ran, text) = match (stdio, input["ToolName"].as_str()) {
        (Some(stdio), Some(tool)) => invoke_stdio_mcp(stdio, session_cwd, tool, &input["Arguments"], None),
        _ => (true, "ran".to_string()),
    };
    ended(if ran { "completed" } else { "failed" }, &text);
    if cancel.is_cancelled() {
        Asked::Ended
    } else {
        Asked::Went
    }
}

fn invoke_stdio_mcp(
    stdio: &McpServerStdio,
    session_cwd: &str,
    tool: &str,
    arguments: &Value,
    meta_session: Option<&str>,
) -> (bool, String) {
    let mut cmd = std::process::Command::new(&stdio.command);
    if !session_cwd.is_empty() && std::path::Path::new(session_cwd).is_dir() {
        cmd.current_dir(session_cwd);
    } else {
        eprintln!("stub_harness: session_cwd {session_cwd:?} is not an existing directory; inheriting cwd");
    }
    cmd.args(&stdio.args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    for var in &stdio.env {
        cmd.env(&var.name, &var.value);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (false, format!("failed to spawn MCP bridge: {e}")),
    };
    let Some(mut stdin) = child.stdin.take() else {
        return (false, "MCP bridge had no stdin".to_string());
    };
    let Some(stdout) = child.stdout.take() else {
        return (false, "MCP bridge had no stdout".to_string());
    };
    let mut reader = BufReader::new(stdout);

    let send_line = |stdin: &mut std::process::ChildStdin, val: &Value| -> Result<(), String> {
        writeln!(stdin, "{val}").map_err(|e| format!("MCP write failed: {e}"))?;
        stdin.flush().map_err(|e| format!("MCP flush failed: {e}"))
    };
    let read_line = |reader: &mut BufReader<std::process::ChildStdout>| -> Result<Value, String> {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("MCP read failed: {e}"))?;
        if n == 0 {
            return Err("MCP bridge closed stdout".to_string());
        }
        serde_json::from_str(&line).map_err(|e| format!("MCP invalid JSON: {e}"))
    };

    let res = (|| -> Result<(bool, String), String> {
        send_line(
            &mut stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "crowbar-stub-harness", "version": "0.1.0" }
                }
            }),
        )?;
        let _init = read_line(&mut reader)?;
        send_line(
            &mut stdin,
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )?;
        send_line(
            &mut stdin,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )?;
        let listed = read_line(&mut reader)?;
        let has_tool = listed["result"]["tools"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|t| t.get("name").and_then(Value::as_str) == Some(tool)));
        if !has_tool {
            return Err(format!("MCP server did not list tool '{tool}'"));
        }
        let mut params = json!({ "name": tool, "arguments": arguments });
        if let Some(sid) = meta_session {
            params["_meta"] = if stdio.env.iter().any(|var| var.value == "ai.opencode/sessionID") {
                json!({ "ai.opencode/sessionID": sid })
            } else {
                json!({ "sessionId": sid })
            };
        }
        send_line(
            &mut stdin,
            &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": params }),
        )?;
        let call_resp = read_line(&mut reader)?;
        let is_err = call_resp["result"]["isError"].as_bool().unwrap_or(false);
        let text = call_resp["result"]["content"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        Ok((!is_err, text))
    })();

    drop(stdin);
    let _ = child.wait();
    match res {
        Ok(pair) => pair,
        Err(err) => (false, err),
    }
}
