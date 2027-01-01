mod lifecycle;
mod reports;

use super::format::crowbar_mcp_tool_name;
use crate::mcp;
use crowbar_protocol::lever::MCP_TOOL_PREFIX;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub(super) const DENIED: &str = "Only the main session can make this call on its current turn. A native helper should return its findings to the main session.";
pub(super) const PROMPT: &str = "lever-prompt";
pub(super) const SCHEDULE: &str = "lever-schedule";
pub(super) const SCHEDULE_STOP: &str = "lever-schedule-stop";
const CALL: &str = "lever-delegation";

pub(super) fn hooks() -> Value {
    let names = mcp::MAIN_TOOLS.join("|");
    json!({
        "UserPromptSubmit":[{"hookCallbackIds":[PROMPT]}],
        "Stop":[{"hookCallbackIds":[SCHEDULE_STOP]}],
        "PreToolUse":[
            {"matcher":format!("^{MCP_TOOL_PREFIX}({names})$"),"hookCallbackIds":[CALL]},
            {"matcher":"^(CronCreate|ScheduleWakeup)$","hookCallbackIds":[SCHEDULE]}
        ]
    })
}

#[derive(Default)]
enum Prompt {
    #[default]
    Idle,
    Sent(String),
    Started,
    Active(String),
    Submitted(String, reports::Origin),
    Reporting(String, reports::Origin),
}

enum Call {
    Observed(String, Value),
    Verified(String, Value),
    Waiting(u64, String, Value),
    Claimed,
}

struct RequestCall {
    owner: String,
    tool: String,
    arguments: Value,
    ordinary_only: bool,
    helper_timer: bool,
}

#[derive(Default)]
pub(super) struct ParentCalls {
    session: Option<String>,
    prompt: Prompt,
    seen_prompts: Option<HashSet<String>>,
    turn_digests: Vec<String>,
    calls: HashMap<String, Call>,
    request_calls: HashMap<String, RequestCall>,
    reports: Option<reports::Reports>,
    origins: reports::Origins,
}

pub(super) fn main_only(value: &Value) -> bool {
    no_replay_marker(value) && main_sender(value)
}

fn main_sender(value: &Value) -> bool {
    no_agent(value) && value.get("subagent_type").is_none()
}

pub(super) fn one_command(ids: &Value, command: &str) -> bool {
    ids.as_array()
        .is_some_and(|ids| matches!(ids.as_slice(), [id] if id == command))
}

pub(super) fn main_event(value: &Value) -> bool {
    no_replay_marker(value) && main_source(value)
}

pub(super) fn main_steer(value: &Value) -> bool {
    main_source(value) && live(value)
}

pub(super) fn callback_result(value: &Value) -> bool {
    value["type"] == "result" && value["origin"]["kind"] == "task-notification" && main_reply(value) && live(value)
}

fn live(value: &Value) -> bool {
    ["isReplay", "is_replay"]
        .iter()
        .all(|key| value.get(*key).is_none_or(|flag| flag == false))
}

fn main_source(value: &Value) -> bool {
    value.get("origin").is_none() && main_reply(value)
}

fn main_reply(value: &Value) -> bool {
    main_sender(value) && value["parent_tool_use_id"].is_null() && value.get("wakeup_source").is_none()
}

fn unowned(value: &Value) -> bool {
    no_replay_marker(value) && no_agent(value)
}

fn no_replay_marker(value: &Value) -> bool {
    value.get("isReplay").is_none() && value.get("is_replay").is_none()
}

fn no_agent(value: &Value) -> bool {
    [
        "agent_id",
        "agentId",
        "agent_type",
        "owned_by_subagent",
        "parent_task_id",
        "parentToolUseId",
    ]
    .iter()
    .all(|key| value.get(key).is_none())
}

impl ParentCalls {
    pub(super) fn observe(&mut self, value: &Value, seen: &mut HashSet<String>) {
        let message = &value["message"];
        let Some(blocks) = message["content"].as_array() else {
            return;
        };
        for block in blocks.iter().filter(|b| b["type"] == "tool_use") {
            let Some(id) = block["id"].as_str().filter(|s| !s.trim().is_empty()) else {
                continue;
            };
            self.finish(id);
            let fresh = seen.insert(id.into());
            if fresh
                && self.session.as_deref() == value["session_id"].as_str()
                && value.get("parent_tool_use_id") == Some(&Value::Null)
                && main_event(value)
                && main_event(message)
                && main_event(block)
                && message["role"] == "assistant"
                && block["input"].is_object()
            {
                if let Some(tool) = block["name"]
                    .as_str()
                    .and_then(crowbar_mcp_tool_name)
                    .filter(|t| mcp::is_main_tool(t))
                {
                    if matches!(self.prompt, Prompt::Active(_)) || self.reporting_request().is_some() {
                        self.calls
                            .insert(id.into(), Call::Observed(tool.into(), block["input"].clone()));
                    }
                } else {
                    self.origins.launch(id, block);
                }
            }
        }
    }

    fn submit_prompt(&mut self, id: &str, input: &Value) -> Option<String> {
        let reference = format!("{:x}", Sha256::digest(id.as_bytes()));
        let fresh = self
            .seen_prompts
            .as_mut()
            .is_some_and(|seen| seen.insert(reference.clone()));
        match &self.prompt {
            Prompt::Started if fresh => {
                if self
                    .reports
                    .as_ref()
                    .is_some_and(|reports| !reports.mode_matches(&input["permission_mode"]))
                {
                    self.reports = None;
                }
                self.prompt = Prompt::Active(id.into());
            }
            Prompt::Active(current) if current == id => {}
            Prompt::Idle | Prompt::Sent(_) if fresh => {
                if let Some(origin) = self.submit_report(input) {
                    self.turn_digests.clear();
                    self.prompt = Prompt::Submitted(id.into(), origin);
                } else {
                    self.end();
                }
            }
            Prompt::Submitted(current, origin) | Prompt::Reporting(current, origin) if current == id => {
                let origin = *origin;
                if self.submit_report(input) != Some(origin) {
                    self.end();
                }
            }
            _ => self.end(),
        }
        if !fresh {
            return None;
        }
        self.turn_digests.push(reference);
        Some(self.turn_digests.join(" "))
    }

    pub(super) fn callback(&mut self, req: &Value) -> (Value, Option<String>) {
        let input = &req["input"];
        let main = self.ready()
            && main_event(req)
            && req.get("parent_tool_use_id").is_none()
            && self.session.as_deref() == input["session_id"].as_str()
            && main_event(input)
            && input.get("parent_tool_use_id").is_none();
        if req["callback_id"] == PROMPT {
            if main
                && input["hook_event_name"] == "UserPromptSubmit"
                && let Some(id) = input["prompt_id"].as_str().filter(|s| !s.trim().is_empty())
            {
                return (json!({}), self.submit_prompt(id, input));
            }
            self.end();
            return (json!({}), None);
        }

        let id = req["tool_use_id"].as_str().unwrap_or_default();
        if input["tool_use_id"] != id
            && let Some(other) = input["tool_use_id"].as_str()
        {
            self.finish(other);
        }
        let report_mode_changed = matches!(self.prompt, Prompt::Reporting(..))
            && self
                .reports
                .as_ref()
                .is_some_and(|reports| !reports.mode_matches(&input["permission_mode"]));
        if let Some(Call::Observed(tool, arguments)) = self.calls.remove(id)
            && main
            && req["callback_id"] == CALL
            && input["hook_event_name"] == "PreToolUse"
            && match &self.prompt {
                Prompt::Active(prompt) => input["prompt_id"] == *prompt,
                Prompt::Reporting(prompt, _) => {
                    self.reporting_request().is_some() && input["prompt_id"] == *prompt && !report_mode_changed
                }
                _ => false,
            }
            && input["mcp_server"]["name"] == mcp::MCP_SERVER_NAME
            && input["mcp_server"]["source"] == "dynamic"
            && input["tool_use_id"] == id
            && input["tool_name"].as_str().and_then(crowbar_mcp_tool_name) == Some(&tool)
            && input["tool_input"] == arguments
        {
            self.calls.insert(id.into(), Call::Verified(tool, arguments));
            return (json!({}), None);
        }
        let reason = if main && report_mode_changed {
            "Claude Code’s access no longer matches the request that started this work. Ask the person to send a new message to continue."
        } else if main && self.reporting_request().is_some() {
            "Lever can’t verify this tool call against Claude Code’s background report. Ask the person to send a new message to continue."
        } else if main
            && matches!(
                self.prompt,
                Prompt::Idle | Prompt::Submitted(..) | Prompt::Reporting(..)
            )
        {
            mcp::UNVERIFIED_REPORT
        } else {
            DENIED
        };
        (
            json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny",
            "permissionDecisionReason":reason}}),
            None,
        )
    }

    pub(super) fn permits(&mut self, req: &Value) -> bool {
        let tool = req["tool_name"]
            .as_str()
            .and_then(crowbar_mcp_tool_name)
            .filter(|name| mcp::is_main_tool(name));
        let id = req["tool_use_id"].as_str();
        let ids = [id, req["toolUseID"].as_str()];
        if tool.is_none() && !ids.into_iter().flatten().any(|key| self.calls.contains_key(key)) {
            return true;
        }
        if let (Some(id), Some(tool)) = (id, tool)
            && req.get("toolUseID").is_none()
            && main_event(req)
            && req.get("parent_tool_use_id").is_none()
            && matches!(self.calls.get(id), Some(Call::Verified(name, input)) if name == tool && *input == req["input"])
        {
            return true;
        }
        for key in ids.into_iter().flatten() {
            self.finish(key);
        }
        false
    }

    pub(super) fn wait_for_permission(&mut self, id: &str, handle: u64) {
        if let Some(Call::Verified(name, input)) = self.calls.remove(id) {
            self.calls.insert(id.into(), Call::Waiting(handle, name, input));
        }
    }

    pub(super) fn answer_permission(&mut self, id: &str, handle: u64, allowed: bool) {
        if let Some(Call::Waiting(owner, name, input)) = self.calls.remove(id)
            && owner == handle
            && allowed
        {
            self.calls.insert(id.into(), Call::Verified(name, input));
        }
    }

    pub(super) fn claim(&mut self, id: &str, tool: &str, arguments: &Value) -> bool {
        if let Some(Call::Verified(name, input)) = self.calls.remove(id)
            && name == tool
            && input == *arguments
        {
            self.calls.insert(id.into(), Call::Claimed);
            return true;
        }
        false
    }

    pub(super) fn current(&self, session: &str, id: &str) -> bool {
        self.session.as_deref() == Some(session) && matches!(self.calls.get(id), Some(Call::Claimed))
    }

    pub(super) fn observe_request(
        &mut self,
        message: &Value,
        id: &str,
        session: &str,
        child: Option<&str>,
        tool: &str,
        input: &Value,
    ) {
        if message["session_id"] == session
            && message["message"]["role"] == "assistant"
            && input.is_object()
            && message.get("isReplay").is_none()
            && message.get("is_replay").is_none()
            && (child.is_some() || (message.get("parent_tool_use_id") == Some(&Value::Null) && main_only(message)))
        {
            self.request_calls.insert(
                id.to_owned(),
                RequestCall {
                    owner: child.unwrap_or(session).to_owned(),
                    tool: tool.to_owned(),
                    arguments: input.clone(),
                    helper_timer: child.is_some() && mcp::is_time_wait(tool, input),
                    ordinary_only: child.is_none()
                        && (crate::mcp::names_read_caller(tool, input) || tool == crate::mcp::TOOL_REQUEST_THREAD)
                        && !main_event(message),
                },
            );
        }
    }

    fn observed_request(&self, id: &str, tool: &str, arguments: &Value) -> Option<&RequestCall> {
        self.request_calls
            .get(id)
            .filter(|call| call.tool == tool && call.arguments == *arguments)
    }

    pub(super) fn ordinary_read_session(&self, id: &str, arguments: &Value) -> Option<&str> {
        self.observed_request(id, crate::mcp::TOOL_READ_THREAD, arguments)
            .map(|call| call.owner.as_str())
    }

    pub(super) fn request_session(&self, id: &str, tool: &str, arguments: &Value) -> Option<&str> {
        self.observed_request(id, tool, arguments)
            .filter(|call| !call.ordinary_only)
            .map(|call| call.owner.as_str())
    }

    pub(super) fn retire_subagent(&mut self, task: &str) {
        self.request_calls.retain(|_, call| call.owner != task);
    }

    pub(super) fn finish(&mut self, id: &str) {
        self.origins.finish_call(id);
        self.calls.remove(id);
        self.request_calls.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parent() -> ParentCalls {
        let mut calls = ParentCalls::default();
        calls.restore(Some(vec![]));
        calls.initialize("owner", true, Some("2.1.345"));
        calls.begin("command");
        calls.started("command", Some("owner"), false);
        calls.callback(&json!({"callback_id":PROMPT,"input":{
            "hook_event_name":"UserPromptSubmit","session_id":"owner","prompt_id":"prompt"
        }}));
        calls
    }

    fn message() -> Value {
        json!({"session_id":"owner","parent_tool_use_id":null,"message":{"role":"assistant","content":[
            {"type":"tool_use","id":"one","name":"mcp__crowbar__cancel_task","input":{"task":"item"}}
        ]}})
    }

    fn hook() -> Value {
        json!({"callback_id":CALL,"tool_use_id":"one","input":{
            "session_id":"owner","prompt_id":"prompt","hook_event_name":"PreToolUse",
            "tool_use_id":"one","tool_name":"mcp__crowbar__cancel_task","tool_input":{"task":"item"},
            "mcp_server":{"name":"crowbar","source":"dynamic"}
        }})
    }

    fn claim(calls: &mut ParentCalls) -> bool {
        calls.claim("one", "cancel_task", &json!({"task":"item"}))
    }

    #[test]
    fn only_a_supported_cli_initialized_with_hooks_offers_task_tools() {
        let mut unavailable = ParentCalls::default();
        assert!(!unavailable.ready());
        unavailable.restore(None);
        unavailable.initialize("owner", true, Some("2.1.345"));
        assert!(!unavailable.ready());
        for (hooks, version, ready) in [
            (true, None, false),
            (true, Some("2.1.344"), false),
            (false, Some("2.1.345"), false),
            (true, Some("2.1.345"), true),
        ] {
            let mut calls = ParentCalls::default();
            calls.restore(Some(vec![]));
            calls.initialize("owner", hooks, version);
            assert_eq!(calls.ready(), ready);
            calls.close();
            assert!(!calls.ready());
        }
    }

    #[test]
    fn a_thread_action_requires_a_single_matching_main_message_hook_and_call() {
        for (tool, args) in [
            (
                "project_goal",
                json!({"action":"add","key":"chapter","text":"Read the chapter"}),
            ),
            ("send_thread", json!({"thread_id":"chapter","message":"Read this."})),
            ("stop_thread", json!({"thread_id":"chapter"})),
        ] {
            let name = format!("mcp__crowbar__{tool}");
            assert!(hooks()["PreToolUse"][0]["matcher"].as_str().unwrap().contains(tool));
            assert_eq!(crate::mcp::needs_no_second_ask(tool, &[]), tool == "project_goal");
            let mut msg = message();
            msg["message"]["content"][0]["name"] = json!(name);
            msg["message"]["content"][0]["input"] = args.clone();
            let mut req = hook();
            req["input"]["tool_name"] = json!(name);
            req["input"]["tool_input"] = args.clone();
            let permission = json!({"tool_use_id":"one","tool_name":name,"input":args});
            for change in ["child", "changed", "ok"] {
                let mut calls = parent();
                let mut callback = req.clone();
                match change {
                    "child" => callback["input"]["agent_id"] = json!("helper"),
                    "changed" => callback["input"]["tool_input"]["thread_id"] = json!("other"),
                    _ => {}
                }
                calls.observe(&msg, &mut HashSet::new());
                calls.callback(&callback);
                assert_eq!(calls.permits(&permission), change == "ok");
                assert_eq!(calls.claim("one", tool, &args), change == "ok");
                assert!(!calls.claim("one", tool, &args));
            }
        }
    }

    #[test]
    fn stop_retires_a_verified_call_before_its_result_arrives() {
        let mut calls = parent();
        calls.observe(&message(), &mut HashSet::new());
        calls.callback(&hook());
        let req = json!({"tool_use_id":"one","tool_name":"mcp__crowbar__cancel_task","input":{"task":"item"}});
        assert!(calls.permits(&req));
        calls.end();
        assert!(!calls.permits(&req));
        assert!(!claim(&mut calls));
    }

    #[test]
    fn a_prompt_cannot_be_replayed_after_stop_even_for_a_fresh_tool_id() {
        for reopen in [false, true] {
            let mut calls = parent();
            calls.end();
            if reopen {
                calls.close();
                calls.restore(Some(vec![]));
                calls.initialize("owner", true, Some("2.1.345"));
            }
            calls.begin("next-command");
            calls.started("next-command", Some("owner"), false);
            calls.callback(&json!({"callback_id":PROMPT,"input":{
                "hook_event_name":"UserPromptSubmit","session_id":"owner","prompt_id":"prompt"
            }}));
            calls.observe(&message(), &mut HashSet::new());
            calls.callback(&hook());
            assert!(!claim(&mut calls));
        }
    }

    #[test]
    fn a_late_prompt_cannot_replace_an_earlier_prompt_in_the_turn_record() {
        let mut calls = parent();
        calls.end();
        let reference = calls.submit_prompt("late", &Value::Null).unwrap();
        assert!(matches!(calls.prompt, Prompt::Idle));
        assert!(calls.submit_prompt("late", &Value::Null).is_none());
        for replay in ["prompt", "late"] {
            let mut resumed = ParentCalls::default();
            resumed.restore(Some(vec![reference.clone()]));
            resumed.initialize("owner", true, Some("2.1.345"));
            resumed.begin("next");
            resumed.started("next", Some("owner"), false);
            assert!(resumed.submit_prompt(replay, &Value::Null).is_none());
            assert!(matches!(resumed.prompt, Prompt::Idle));
        }
    }

    #[test]
    fn conflicting_permissions_retire_the_call_even_if_they_are_malformed() {
        for req in [
            json!({"tool_use_id":"one"}),
            json!({"toolUseID":"one","tool_name":"Read"}),
            json!({"toolUseID":"one","tool_use_id":"two","tool_name":"Read"}),
            json!({"tool_use_id":"one","tool_name":"mcp__crowbar__cancel_task","input":{"task":"other"}}),
            json!({"tool_use_id":"one","tool_name":"mcp__crowbar__task_result","input":{"task":"item"}}),
        ] {
            let mut calls = parent();
            calls.observe(&message(), &mut HashSet::new());
            calls.callback(&hook());
            assert!(!calls.permits(&req), "{req}");
            assert!(!claim(&mut calls));
        }
    }

    #[test]
    fn claude_requires_the_main_message_and_hook_for_the_same_prompt_and_call() {
        for (key, value) in [
            ("session_id", json!("other")),
            ("agent_id", json!("unknown")),
            ("agentId", Value::Null),
            ("parent_tool_use_id", json!("unseen")),
            ("parent_tool_use_id", json!(false)),
            ("isReplay", json!(true)),
        ] {
            let mut calls = parent();
            let mut msg = message();
            msg[key] = value;
            calls.observe(&msg, &mut HashSet::new());
            calls.callback(&hook());
            assert!(!claim(&mut calls), "{key}");
        }
        let mut calls = parent();
        let mut msg = message();
        msg.as_object_mut().unwrap().remove("parent_tool_use_id");
        calls.observe(&msg, &mut HashSet::new());
        calls.callback(&hook());
        assert!(!claim(&mut calls));

        for (key, value) in [
            ("session_id", Value::Null),
            ("prompt_id", json!("old")),
            ("agent_id", json!("helper")),
            ("tool_name", json!("mcp__crowbar__delegate")),
            ("tool_input", json!({"task":"other"})),
            ("mcp_server", json!({"name":"crowbar","source":"project"})),
            ("tool_use_id", json!("other")),
        ] {
            let mut calls = parent();
            calls.observe(&message(), &mut HashSet::new());
            let mut req = hook();
            req["input"][key] = value;
            let (response, _) = calls.callback(&req);
            assert_eq!(response["hookSpecificOutput"]["permissionDecision"], "deny");
            assert!(!claim(&mut calls), "{key}");
        }
    }

    #[test]
    fn a_buffered_native_result_retires_a_parent_call_awaiting_confirmation() {
        use super::super::{ClaudeHarness, tests::claude_thread_config};
        use crate::harness::{Harness, HarnessLaunchOptions};

        let options = HarnessLaunchOptions {
            thread_id: Some("thread".into()),
            ..Default::default()
        };
        let mut harness = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
        harness.active_turn = Some((1, "thread".into()));
        harness.caller = parent();
        harness.caller.observe(&message(), &mut HashSet::new());
        harness.caller.callback(&hook());
        assert!(claim(&mut harness.caller));
        assert!(harness.task_call_current("owner", "one"));
        harness.handle_message(
            json!({"type":"user","parent_tool_use_id":"unknown","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"one","content":"Done"}
            ]}}),
            &mut Vec::new(),
        );
        assert!(harness.buffered_child_messages.contains_key("unknown"));
        assert!(!harness.task_call_current("owner", "one"));
    }

    #[test]
    fn conflicting_callback_ids_retire_both_candidates() {
        let mut calls = parent();
        let mut msg = message();
        let mut second = msg["message"]["content"][0].clone();
        second["id"] = json!("two");
        msg["message"]["content"].as_array_mut().unwrap().push(second);
        calls.observe(&msg, &mut HashSet::new());
        calls.callback(&hook());
        let mut conflict = hook();
        conflict["tool_use_id"] = json!("two");
        let (response, _) = calls.callback(&conflict);
        assert_eq!(response["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(!claim(&mut calls));
        conflict["input"]["tool_use_id"] = json!("two");
        calls.callback(&conflict);
        assert!(!calls.claim("two", "cancel_task", &json!({"task":"item"})));
    }

    #[test]
    fn a_prompt_from_another_command_cannot_enable_delegation() {
        for (command, session) in [("other", Some("owner")), ("command", None), ("command", Some("other"))] {
            let mut calls = ParentCalls::default();
            calls.restore(Some(vec![]));
            calls.initialize("owner", true, Some("2.1.345"));
            calls.begin("command");
            calls.started(command, session, false);
            calls.callback(&json!({"callback_id":PROMPT,"input":{
                "hook_event_name":"UserPromptSubmit","session_id":"owner","prompt_id":"prompt"
            }}));
            calls.observe(&message(), &mut HashSet::new());
            calls.callback(&hook());
            assert!(!claim(&mut calls));
        }
    }

    #[test]
    fn a_conflicting_command_or_prompt_retires_calls_but_an_accepted_steer_keeps_its_prompt() {
        for event in ["steer", "command", "session", "prompt"] {
            let mut calls = parent();
            calls.observe(&message(), &mut HashSet::new());
            calls.callback(&hook());
            assert!(claim(&mut calls));
            let prompt = if event == "prompt" { "changed" } else { "prompt" };
            calls.callback(&json!({"callback_id":PROMPT,"input":{
                "hook_event_name":"UserPromptSubmit","session_id":"owner","prompt_id":prompt
            }}));
            match event {
                "steer" => calls.started("steer", Some("owner"), true),
                "command" => calls.started("another", Some("owner"), false),
                "session" => calls.started("steer", Some("other"), true),
                _ => {}
            }
            assert_eq!(calls.current("owner", "one"), event == "steer");
            let mut fresh = message();
            fresh["message"]["content"][0]["id"] = json!("next");
            let mut req = hook();
            req["tool_use_id"] = json!("next");
            req["input"]["tool_use_id"] = json!("next");
            calls.observe(&fresh, &mut HashSet::new());
            calls.callback(&req);
            assert_eq!(
                calls.claim("next", "cancel_task", &json!({"task":"item"})),
                event == "steer"
            );
        }
    }

    #[test]
    fn a_permission_only_releases_the_live_call_it_approved() {
        for action in ["pending", "withdrawn", "declined", "stopped", "different", "approved"] {
            let mut calls = parent();
            calls.observe(&message(), &mut HashSet::new());
            calls.callback(&hook());
            calls.wait_for_permission("one", 1);
            match action {
                "pending" => {}
                "withdrawn" => calls.finish("one"),
                "stopped" => {
                    calls.end();
                    calls.answer_permission("one", 1, true);
                }
                "different" => calls.answer_permission("one", 2, true),
                _ => calls.answer_permission("one", 1, action == "approved"),
            }
            assert_eq!(claim(&mut calls), action == "approved", "{action}");
        }
    }

    #[test]
    fn an_automatic_read_needs_its_observed_call_and_cannot_use_a_private_grant() {
        use crate::mcp::{TOOL_LIST_THREADS, TOOL_READ_THREAD, TOOL_REQUEST_THREAD};

        for (field, value) in [
            ("origin", json!({"kind":"task-notification"})),
            ("wakeup_source", json!("schedule_wakeup")),
            ("wakeup_source", json!("loop_wakeup")),
        ] {
            let mut calls = parent();
            let mut event = message();
            event[field] = value;
            let input = json!({"thread_id":"t-local"});
            calls.observe_request(&event, "read", "owner", None, TOOL_READ_THREAD, &input);
            assert_eq!(calls.ordinary_read_session("read", &input), Some("owner"));
            assert_eq!(calls.request_session("read", TOOL_READ_THREAD, &input), None);
            assert_eq!(calls.ordinary_read_session("unseen", &input), None);
            assert_eq!(
                calls.ordinary_read_session("read", &json!({"thread_id":"t-other"})),
                None
            );
            for tool in [TOOL_LIST_THREADS, TOOL_REQUEST_THREAD] {
                let search = json!({"search":"ochre"});
                calls.observe_request(&event, tool, "owner", None, tool, &search);
                assert_eq!(calls.request_session(tool, tool, &search), None);
                assert_eq!(calls.ordinary_read_session(tool, &search), None);
            }
            calls.finish("read");
            assert_eq!(calls.ordinary_read_session("read", &input), None);
        }
    }

    #[test]
    fn request_calls_end_with_their_owner_and_ignore_replayed_messages() {
        let mut calls = parent();
        let input = json!({"label":"Code","reason":"Pair the tablet"});
        let message = json!({"session_id":"owner","message":{"role":"assistant"},"parent_tool_use_id":null});
        calls.observe_request(&message, "first", "owner", None, "request_secret", &input);
        calls.observe_request(&message, "second", "owner", Some("child"), "request_secret", &input);
        assert_eq!(calls.request_session("second", "request_secret", &input), Some("child"));
        calls.retire_subagent("child");
        assert_eq!(calls.request_session("second", "request_secret", &input), None);
        assert_eq!(calls.request_session("first", "request_secret", &input), Some("owner"));
        assert_eq!(calls.request_session("first", "list_threads", &input), None);
        calls.close();
        assert_eq!(calls.request_session("first", "request_secret", &input), None);
        for flag in ["isReplay", "is_replay"] {
            let mut replay = message.clone();
            replay[flag] = json!(true);
            for child in [None, Some("child")] {
                calls.observe_request(&replay, "late", "owner", child, "request_secret", &input);
                assert_eq!(calls.request_session("late", "request_secret", &input), None);
            }
        }
    }

    #[test]
    fn claude_binds_a_single_call_to_its_arguments_until_the_result_or_stop() {
        let verified = || {
            let mut calls = parent();
            calls.observe(&message(), &mut HashSet::new());
            assert_eq!(calls.callback(&hook()), (json!({}), None));
            calls
        };
        assert!(!verified().claim("one", "task_result", &json!({"task":"item"})));
        assert!(!verified().claim("one", "cancel_task", &json!({"task":"other"})));
        let mut calls = verified();
        assert!(claim(&mut calls));
        assert!(calls.current("owner", "one"));
        assert!(!calls.current("other", "one"));
        assert!(!claim(&mut calls));
        for stop in [true, false] {
            let mut calls = verified();
            assert!(claim(&mut calls));
            if stop {
                calls.end();
            } else {
                calls.finish("one");
            }
            assert!(!calls.current("owner", "one"));
        }
        let mut calls = parent();
        calls.observe(&message(), &mut HashSet::new());
        assert!(!claim(&mut calls));
        let mut calls = verified();
        calls.observe(&message(), &mut HashSet::from(["one".into()]));
        calls.callback(&hook());
        assert!(!claim(&mut calls));
    }
}
