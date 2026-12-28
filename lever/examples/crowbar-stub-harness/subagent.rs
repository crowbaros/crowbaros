use super::script::{Step, parse_tool_kind, parse_tool_status};
use super::steps::act_update;
use super::{Asking, CancelFlag, Writer};
use agent_client_protocol_schema::v1::{
    CLIENT_METHOD_NAMES, ContentBlock, ContentChunk, PROTOCOL_LEVEL_METHOD_NAMES, SessionId, SessionUpdate,
    TextContent, ToolCall, ToolCallContent, ToolCallId, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn send_opencode_child_status(
    writer: &Writer,
    root_sid: &SessionId,
    child_sid: &str,
    title: Option<&str>,
    status: &str,
    error: Option<&str>,
) {
    send_opencode_nested_status(writer, root_sid, None, child_sid, title, status, error);
}

/// A child's status, as OpenCode says it of a child of `parent_sid` (a
/// subagent) or, with none, of the root.
fn send_opencode_nested_status(
    writer: &Writer,
    root_sid: &SessionId,
    parent_sid: Option<&str>,
    child_sid: &str,
    title: Option<&str>,
    status: &str,
    error: Option<&str>,
) {
    let mut params = json!({
        "rootSessionId": root_sid.0.as_ref(),
        "childSessionId": child_sid,
        "parentSessionId": parent_sid.unwrap_or(root_sid.0.as_ref()),
        "depth": if parent_sid.is_some() { 2 } else { 1 },
        "type": "status",
        "status": status,
    });
    if let Some(t) = title {
        params["title"] = json!(t);
    }
    if let Some(err) = error {
        params["error"] = json!({ "message": err });
    }
    writer.send(&json!({
        "jsonrpc": "2.0",
        "method": "opencode/session/child_update",
        "params": params,
    }));
}

fn send_opencode_child_update(
    writer: &Writer,
    root_sid: &SessionId,
    child_sid: &str,
    title: Option<&str>,
    update: Value,
) {
    let mut params = json!({
        "rootSessionId": root_sid.0.as_ref(),
        "childSessionId": child_sid,
        "parentSessionId": root_sid.0.as_ref(),
        "depth": 1,
        "type": "update",
        "update": update,
    });
    if let Some(t) = title {
        params["title"] = json!(t);
    }
    writer.send(&json!({
        "jsonrpc": "2.0",
        "method": "opencode/session/child_update",
        "params": params,
    }));
}

pub(super) fn run_subagent_step(
    writer: &Writer,
    session_id: &SessionId,
    asking: &Asking<'_>,
    active_cancels: &Mutex<HashMap<String, Arc<CancelFlag>>>,
    subagent_titles: &mut HashMap<String, String>,
    step: &Step,
) {
    match step {
        Step::SubagentStart {
            id,
            title,
            prompt,
            protocol,
            launched_by: Some(parent),
            name_after_ms,
            ..
        } => {
            // Mirror OpenCode 2.4.1: nested subagent launches emit updates on the parent subagent session.
            subagent_titles.insert(id.clone(), title.clone());
            active_cancels
                .lock()
                .unwrap()
                .entry(id.clone())
                .or_insert_with(|| Arc::new(CancelFlag::new()));
            let parent_title = subagent_titles.get(parent).cloned();
            let wrapper_id = format!("{parent}:call_subagent_{id}");
            let wrapper_title = match &parent_title {
                Some(t) => format!("{t}: subagent"),
                None => "subagent".to_string(),
            };
            let mut input = json!({ "description": title, "agent": "general" });
            if let Some(p) = prompt {
                input["prompt"] = json!(p);
            }
            let meta =
                json!({ "opencode/child-session": { "id": parent, "parentID": session_id.0.as_ref(), "depth": 1 } });
            let _ = protocol;
            send_opencode_child_update(
                writer,
                session_id,
                parent,
                parent_title.as_deref(),
                json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": wrapper_id,
                    "title": wrapper_title,
                    "kind": "think",
                    "status": "pending",
                    "rawInput": input,
                    "_meta": meta,
                }),
            );
            send_opencode_nested_status(writer, session_id, Some(parent), id, Some(title), "created", None);
            thread::sleep(Duration::from_millis(*name_after_ms));
            send_opencode_child_update(
                writer,
                session_id,
                parent,
                parent_title.as_deref(),
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": wrapper_id,
                    "status": "completed",
                    "content": [{ "type": "content", "content": { "type": "text", "text": format!("The subagent is working in the background (sessionID: {id}).") } }],
                    "rawOutput": { "metadata": { "sessionID": id, "status": "running" } },
                    "_meta": meta,
                }),
            );
            send_opencode_nested_status(writer, session_id, Some(parent), id, Some(title), "running", None);
        }
        Step::SubagentStart {
            id,
            title,
            prompt,
            protocol,
            launched_by: None,
            call,
            hold_launcher,
            launch_fails,
            unfollowed,
            ..
        } => {
            let known = subagent_titles.insert(id.clone(), title.clone()).is_some();
            active_cancels
                .lock()
                .unwrap()
                .entry(id.clone())
                .or_insert_with(|| Arc::new(CancelFlag::new()));
            if protocol == "acp" {
                writer.send_raw_update(
                    session_id,
                    json!({
                        "sessionUpdate": "subagent_update",
                        "sessionId": id,
                        "title": title,
                        "state": { "state": "running" }
                    }),
                );
                if let Some(p) = prompt {
                    writer.send_raw_update(
                        session_id,
                        json!({
                            "sessionUpdate": "session_message",
                            "messageId": format!("msg-{id}"),
                            "senderSessionId": session_id.0.as_ref(),
                            "recipientSessionId": id,
                            "content": [{ "type": "text", "text": p }]
                        }),
                    );
                }
            } else {
                // Mirror OpenCode 2.4.1: parent subagent wrapper call + child_update notifications.
                let wrapper_id = call.clone().unwrap_or_else(|| format!("call_subagent_{id}"));
                let mut input = json!({ "description": title, "agent": "general" });
                if let Some(p) = prompt {
                    input["prompt"] = json!(p);
                }
                if known {
                    input["sessionID"] = json!(id);
                }
                let tc = ToolCall::new(ToolCallId::new(wrapper_id.clone()), "subagent".to_string())
                    .kind(ToolKind::Think)
                    .status(ToolCallStatus::Pending);
                writer.send_update(session_id, SessionUpdate::ToolCall(tc));
                let in_prog = ToolCallUpdateFields::new()
                    .status(ToolCallStatus::InProgress)
                    .raw_input(input);
                writer.send_update(
                    session_id,
                    SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(ToolCallId::new(wrapper_id.clone()), in_prog)),
                );
                if *hold_launcher {
                    return;
                }
                // Failed/unfollowed launches skip the initial child status update.
                if !*launch_fails && !*unfollowed {
                    send_opencode_child_status(writer, session_id, id, Some(title), "created", None);
                }
                let (end, said) = if *launch_fails {
                    (
                        ToolCallStatus::Failed,
                        format!("Could not start the subagent (sessionID: {id})."),
                    )
                } else {
                    (
                        ToolCallStatus::Completed,
                        format!("The subagent is working in the background (sessionID: {id})."),
                    )
                };
                let completed = ToolCallUpdateFields::new()
                    .status(end)
                    .content(vec![ToolCallContent::from(ContentBlock::from(said))])
                    .raw_output(json!({
                        "metadata": { "sessionID": id, "status": "running", "truncated": false }
                    }));
                writer.send_update(
                    session_id,
                    SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(ToolCallId::new(wrapper_id), completed)),
                );
                if !*launch_fails && !*unfollowed {
                    send_opencode_child_status(writer, session_id, id, Some(title), "running", None);
                }
            }
        }
        Step::SubagentText {
            subagent,
            text,
            protocol,
        } => {
            let title = subagent_titles.get(subagent).map(String::as_str);
            if protocol == "acp" {
                writer.send_update(
                    &SessionId::new(subagent.clone()),
                    SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(
                        text.clone(),
                    )))),
                );
            } else {
                send_opencode_child_update(
                    writer,
                    session_id,
                    subagent,
                    title,
                    json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": text },
                        "_meta": {
                            "opencode/child-session": {
                                "id": subagent,
                                "parentID": session_id.0.as_ref(),
                                "depth": 1,
                                "title": title.unwrap_or("Subagent"),
                            }
                        }
                    }),
                );
            }
        }
        Step::SubagentAct {
            subagent,
            update,
            subagent_title,
            id,
            tool_kind,
            title,
            status,
            content,
            raw_input,
            raw_output,
            protocol,
        } => {
            let child_title = subagent_title
                .as_deref()
                .or_else(|| subagent_titles.get(subagent).map(String::as_str));
            if protocol == "acp" {
                let mut tc = ToolCall::new(ToolCallId::new(id.clone()), title.clone())
                    .kind(parse_tool_kind(tool_kind))
                    .status(parse_tool_status(status));
                if let Some(c) = content {
                    tc = tc.content(vec![ToolCallContent::from(ContentBlock::from(c.clone()))]);
                }
                if let Some(inp) = raw_input {
                    tc = tc.raw_input(inp.clone());
                }
                if let Some(out) = raw_output {
                    tc = tc.raw_output(out.clone());
                }
                writer.send_update(&SessionId::new(subagent.clone()), SessionUpdate::ToolCall(tc));
            } else {
                let prefixed_title = match child_title {
                    Some(ct) => format!("{ct}: {title}"),
                    None => title.clone(),
                };
                let mut upd = json!({
                    "sessionUpdate": if *update { "tool_call_update" } else { "tool_call" },
                    "toolCallId": format!("{subagent}:{id}"),
                    "title": prefixed_title,
                    "kind": tool_kind,
                    "status": status,
                    "_meta": {
                        "opencode/child-session": {
                            "id": subagent,
                            "parentID": session_id.0.as_ref(),
                            "depth": 1,
                            "title": child_title.unwrap_or("Subagent"),
                        }
                    }
                });
                if let Some(c) = content {
                    upd["content"] = json!([{ "type": "content", "content": { "type": "text", "text": c } }]);
                }
                if let Some(inp) = raw_input {
                    upd["rawInput"] = inp.clone();
                }
                if let Some(out) = raw_output {
                    upd["rawOutput"] = out.clone();
                }
                send_opencode_child_update(writer, session_id, subagent, child_title, upd);
            }
        }
        Step::SubagentAsk {
            subagent,
            subagent_title,
            protocol,
            wait_for_answer,
            ask: step,
        } => {
            let child_title = subagent_title
                .as_deref()
                .or_else(|| subagent_titles.get(subagent).map(String::as_str));
            let cancel = active_cancels.lock().unwrap().get(subagent).cloned();
            let call_id = if protocol == "acp" {
                step.id.clone()
            } else {
                format!("{subagent}:{}", step.id)
            };
            let req_title = if protocol == "acp" {
                step.title.clone()
            } else if let Some(ct) = child_title {
                format!("{ct}: {}", step.title)
            } else {
                step.title.clone()
            };
            let n = asking.next_request.fetch_add(1, Ordering::Relaxed);
            let (tx, rx) = std::sync::mpsc::channel();
            asking.replies.lock().unwrap().insert(n.to_string(), tx);
            let mut tool_call = json!({
                "toolCallId": call_id,
                "title": req_title,
                "status": "pending",
            });
            if !step.request_without_kind {
                tool_call["kind"] = json!(step.tool_kind);
            }
            if let Some(inp) = &step.raw_input {
                tool_call["rawInput"] = inp.clone();
            }
            if let Some(d) = &step.diff {
                let mut diff = json!({ "type": "diff", "path": d.path, "newText": d.new });
                if let Some(old) = &d.old {
                    diff["oldText"] = json!(old);
                }
                tool_call["content"] = json!([diff]);
            }
            let target_sid = if protocol == "acp" {
                subagent.as_str()
            } else {
                tool_call["_meta"] = json!({
                    "opencode/child-session": {
                        "id": subagent,
                        "parentID": session_id.0.as_ref(),
                        "depth": 1,
                        "title": child_title.unwrap_or("Subagent"),
                    }
                });
                session_id.0.as_ref()
            };
            writer.send(&json!({
                "jsonrpc": "2.0",
                "id": n,
                "method": CLIENT_METHOD_NAMES.session_request_permission,
                "params": {
                    "sessionId": target_sid,
                    "toolCall": tool_call,
                    "options": [
                        { "optionId": "once", "name": "Allow once", "kind": "allow_once" },
                        { "optionId": "always", "name": "Always allow", "kind": "allow_always" },
                        { "optionId": "reject", "name": "Reject", "kind": "reject_once" }
                    ]
                }
            }));
            if !*wait_for_answer {
                return;
            }
            let asked_at = std::time::Instant::now();
            let answer = loop {
                let given_up = step
                    .withdraw_after_ms
                    .is_some_and(|ms| asked_at.elapsed() >= Duration::from_millis(ms));
                if given_up || cancel.as_deref().is_some_and(CancelFlag::is_cancelled) {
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
                .map(str::to_string);
            let (status_str, out_text) = match chosen.as_deref() {
                Some("once" | "always") => ("completed", step.output.as_deref().unwrap_or("ran")),
                _ => ("failed", "The user declined this tool call"),
            };
            if protocol == "acp" {
                act_update(
                    writer,
                    &SessionId::new(subagent.clone()),
                    &step.id,
                    parse_tool_status(status_str),
                    out_text,
                );
            } else {
                send_opencode_child_update(
                    writer,
                    session_id,
                    subagent,
                    child_title,
                    json!({
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": call_id,
                        "status": status_str,
                        "content": [{ "type": "content", "content": { "type": "text", "text": out_text } }],
                        "_meta": {
                            "opencode/child-session": {
                                "id": subagent,
                                "parentID": session_id.0.as_ref(),
                                "depth": 1,
                                "title": child_title.unwrap_or("Subagent"),
                            }
                        }
                    }),
                );
            }
        }
        Step::SubagentEnd {
            subagent,
            status,
            error,
            protocol,
        } => {
            let title = subagent_titles.get(subagent).map(String::as_str);
            active_cancels.lock().unwrap().remove(subagent);
            if protocol == "acp" {
                let state = match status.as_str() {
                    "cancelled" | "interrupted" => json!({ "state": "idle", "stopReason": "cancelled" }),
                    "failed" => json!({
                        "state": "idle",
                        "stopReason": "error",
                        "error": { "code": -32000, "message": error.as_deref().unwrap_or("The subagent failed.") }
                    }),
                    _ => json!({ "state": "idle", "stopReason": "end_turn" }),
                };
                writer.send_raw_update(
                    session_id,
                    json!({
                        "sessionUpdate": "subagent_update",
                        "sessionId": subagent,
                        "state": state,
                    }),
                );
            } else {
                send_opencode_child_status(writer, session_id, subagent, title, status, error.as_deref());
            }
        }
        Step::SubagentStall {
            subagent,
            protocol,
            linger_ms,
        } => {
            let flag = active_cancels
                .lock()
                .unwrap()
                .entry(subagent.clone())
                .or_insert_with(|| Arc::new(CancelFlag::new()))
                .clone();
            flag.wait_cancelled();
            thread::sleep(Duration::from_millis(*linger_ms));
            let title = subagent_titles.get(subagent).map(String::as_str);
            active_cancels.lock().unwrap().remove(subagent);
            if protocol == "acp" {
                writer.send_raw_update(
                    session_id,
                    json!({
                        "sessionUpdate": "subagent_update",
                        "sessionId": subagent,
                        "state": { "state": "idle", "stopReason": "cancelled" }
                    }),
                );
            } else {
                send_opencode_child_status(writer, session_id, subagent, title, "interrupted", None);
            }
        }
        _ => {}
    }
}
