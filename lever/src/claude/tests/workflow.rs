use super::{heard, idle_claude, new_uuid_v4};
use crate::claude::{CLAUDE_CONFIG_DIR_ENV, ClaudeHarness, workflow::poll_due};
use crate::harness::HarnessEvent;
use serde_json::json;
use std::fs;
use std::time::{Duration, Instant};

const BLUE: &str = "a2000000000000002";
const RED: &str = "a1000000000000001";

enum Reject {
    DuringFinalRead,
    DuringHandoff,
    AfterCompletion,
}

#[test]
fn native_controls_a_resume_rejected_during_the_final_read_keeps_the_readers_transcript() {
    rejected_resume(Reject::DuringFinalRead);
}

#[test]
fn native_controls_a_resume_rejected_after_an_in_flight_read_keeps_the_readers_transcript() {
    rejected_resume(Reject::DuringHandoff);
}

#[test]
fn native_controls_a_resume_rejected_after_the_original_finished_keeps_the_readers_transcript() {
    rejected_resume(Reject::AfterCompletion);
}

fn reader_files(config: &std::path::Path, session: &str) {
    let project = config.join("projects/index");
    let folder = project.join(session).join("subagents/workflows/wf_index");
    fs::create_dir_all(&folder).unwrap();
    fs::write(project.join(format!("{session}.jsonl")), "").unwrap();
    let known = json!({"type":"result","agentId":RED,"result":"Red."});
    let start = json!({"type":"started","agentId":BLUE,"label":"Check blue"});
    let result = json!({"type":"result","agentId":BLUE,"result":"Blue."});
    fs::write(folder.join("journal.jsonl"), format!("{start}\n{result}\n{known}\n")).unwrap();
    let mut transcript = String::new();
    for (role, content) in [
        ("user", json!("Read blue.")),
        (
            "assistant",
            json!([{"type":"tool_use","name":"Read","id":"read-blue","input":{"file_path":"blue"}}]),
        ),
        (
            "user",
            json!([{"type":"tool_result","tool_use_id":"read-blue","content":"Blue chapter."}]),
        ),
        ("assistant", json!("Blue is complete.")),
    ] {
        let row = json!({"sessionId":session,"isSidechain":true,"agentId":BLUE,"type":role,
            "message":{"role":role,"content":content}});
        transcript.push_str(&format!("{row}\n"));
    }
    fs::write(folder.join(format!("agent-{BLUE}.jsonl")), transcript).unwrap();
}

fn poll_until(
    harness: &mut ClaudeHarness,
    events: &mut Vec<HarnessEvent>,
    ready: impl Fn(&ClaudeHarness, &[HarnessEvent]) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready(harness, events) {
        assert!(Instant::now() < deadline, "{events:?}");
        std::thread::sleep(Duration::from_millis(5));
        poll_due(harness, events);
    }
}

fn group_done(event: &HarnessEvent) -> bool {
    matches!(event, HarnessEvent::SubagentUpdated { harness_subagent_id, state: Some(state), .. }
        if harness_subagent_id == "group" && state == "done")
}

fn rejected_resume(when: Reject) {
    let mut harness = idle_claude();
    let session = new_uuid_v4();
    harness.thread_to_session.insert("t".into(), session.clone());
    let config = tempfile::tempdir().unwrap();
    harness
        .config
        .env
        .push((CLAUDE_CONFIG_DIR_ENV.into(), config.path().display().to_string()));
    reader_files(config.path(), &session);
    for event in [
        json!({"type":"system","subtype":"init","session_id":session}),
        json!({"type":"system","session_id":session,"subtype":"task_started","task_type":"local_workflow",
            "task_id":"group","tool_use_id":"launch","workflow_name":"Check the index"}),
        json!({"type":"user","session_id":session,"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"launch","content":"Workflow launched"}]},
            "tool_use_result":{"status":"async_launched","taskId":"group","taskType":"local_workflow","runId":"wf_index"}}),
        json!({"type":"system","session_id":session,"subtype":"task_progress","task_id":"group","tool_use_id":"launch",
            "workflow_progress":[{"type":"workflow_agent","agentId":RED,"label":"Check red","state":"start"}]}),
    ] {
        heard(&mut harness, event);
    }
    let mut events = Vec::new();
    if matches!(when, Reject::DuringHandoff) {
        poll_due(&mut harness, &mut events);
    }
    for event in [
        json!({"type":"assistant","session_id":session,"message":{"role":"assistant","content":[
            {"type":"tool_use","name":"Workflow","id":"second","input":{"resumeFromRunId":"wf_index"}}]}}),
        json!({"type":"system","session_id":session,"subtype":"task_notification","task_id":"group",
            "tool_use_id":"launch","status":"completed"}),
    ] {
        heard(&mut harness, event);
    }
    assert_eq!(
        harness.pending_subagent_launches["second"].resume.as_deref(),
        Some("wf_index")
    );
    poll_due(&mut harness, &mut events);
    poll_until(&mut harness, &mut events, |_, events| match when {
        Reject::DuringFinalRead => true,
        Reject::DuringHandoff => events
            .iter()
            .any(|event| matches!(event, HarnessEvent::SubagentMessage { text, .. } if text == "Red.")),
        Reject::AfterCompletion => events.iter().any(group_done),
    });
    assert!(!events.iter().any(
        |event| matches!(event, HarnessEvent::SubagentUpdated { title: Some(title), .. } if title == "Check blue")
    ));
    events.extend(heard(
        &mut harness,
        json!({"type":"user","session_id":session,"message":{"role":"user","content":[
        {"type":"tool_result","tool_use_id":"second","is_error":true,"content":"Workflow still running"}]}}),
    ));
    assert!(!harness.pending_subagent_launches.contains_key("second"));
    poll_until(&mut harness, &mut events, |h, _| !h.workflows.contains_key("group"));
    assert_eq!(events.iter().filter(|event| group_done(event)).count(), 1, "{events:?}");
    assert_eq!(
        events.last().is_some_and(group_done),
        !matches!(when, Reject::AfterCompletion)
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| { matches!(event, HarnessEvent::SubagentMessage { text, .. } if text == "Red.") })
            .count(),
        1,
        "{events:?}"
    );
    assert_reader(&harness, &events);
}

fn assert_reader(harness: &ClaudeHarness, events: &[HarnessEvent]) {
    let mut trace = Vec::new();
    for event in events {
        let (id, item) = match event {
            HarnessEvent::SubagentUpdated {
                harness_subagent_id,
                title,
                state: Some(state),
                ..
            } => (harness_subagent_id, (state.as_str(), title.as_deref())),
            HarnessEvent::SubagentMessage {
                harness_subagent_id,
                role,
                text,
                ..
            } => (harness_subagent_id, (role.as_str(), Some(text.as_str()))),
            HarnessEvent::SubagentAct {
                harness_subagent_id,
                state: Some(state),
                detail,
                ..
            } => (
                harness_subagent_id,
                (state.as_str(), detail.as_deref().filter(|_| state == "done")),
            ),
            _ => panic!("{event:?}"),
        };
        let owner = &harness.task_to_thread[id];
        if owner.native_task == BLUE {
            assert_eq!(owner.parent.as_deref(), Some("group"));
            assert!(!owner.stop && !owner.reported);
            trace.push(item);
        }
    }
    assert_eq!(
        trace,
        [
            ("working", Some("Check blue")),
            ("prompt", Some("Read blue.")),
            ("working", None),
            ("done", Some("Blue chapter.")),
            ("answer", Some("Blue is complete.")),
            ("done", None),
        ],
        "{events:?}"
    );
}
