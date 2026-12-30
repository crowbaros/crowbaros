use super::{heard, idle_claude, new_uuid_v4};
use crate::claude::{CLAUDE_CONFIG_DIR_ENV, ClaudeHarness, workflow::poll_due};
use crate::harness::HarnessEvent;
use serde_json::json;
use std::fmt::Write;
use std::fs;
use std::time::{Duration, Instant};

const BLUE: &str = "a2000000000000002";
const RED: &str = "a1000000000000001";

#[derive(Clone, Copy)]
enum ResumeAt {
    DuringFinalRead,
    DuringHandoff,
    AfterCompletion,
}

#[test]
fn native_controls_a_resume_rejected_during_the_final_read_keeps_the_readers_transcript() {
    rejected_resume(ResumeAt::DuringFinalRead);
}

#[test]
fn native_controls_a_resume_rejected_after_an_in_flight_read_keeps_the_readers_transcript() {
    rejected_resume(ResumeAt::DuringHandoff);
}

#[test]
fn native_controls_a_resume_rejected_after_the_original_finished_keeps_the_readers_transcript() {
    rejected_resume(ResumeAt::AfterCompletion);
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
        writeln!(transcript, "{row}").unwrap();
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

fn start_workflow(harness: &mut ClaudeHarness, session: &str, task: &str, call: &str, run: &str) {
    for event in [
        json!({"type":"system","session_id":session,"subtype":"task_started","task_type":"local_workflow",
            "task_id":task,"tool_use_id":call,"workflow_name":"Check the index"}),
        json!({"type":"user","session_id":session,"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":call,"content":"Workflow launched"}]},
            "tool_use_result":{"status":"async_launched","taskId":task,"taskType":"local_workflow","runId":run}}),
    ] {
        heard(harness, event);
    }
}

fn pending_resume(when: ResumeAt, others: usize) -> (tempfile::TempDir, ClaudeHarness, String, Vec<HarnessEvent>) {
    let mut harness = idle_claude();
    let session = new_uuid_v4();
    harness.thread_to_session.insert("t".into(), session.clone());
    let config = tempfile::tempdir().unwrap();
    harness
        .config
        .env
        .push((CLAUDE_CONFIG_DIR_ENV.into(), config.path().display().to_string()));
    reader_files(config.path(), &session);
    heard(
        &mut harness,
        json!({"type":"system","subtype":"init","session_id":session}),
    );
    for index in 0..others {
        let task = format!("other-{index}");
        let run = format!("wf_other_{index}");
        start_workflow(&mut harness, &session, &task, &format!("call-{index}"), &run);
        assert_eq!(harness.task_to_thread[&task].workflow_folder.as_ref(), Some(&run));
    }
    start_workflow(&mut harness, &session, "group", "launch", "wf_index");
    assert_eq!(
        harness.task_to_thread["group"].workflow_folder.as_deref(),
        Some("wf_index")
    );
    heard(
        &mut harness,
        json!({"type":"system","session_id":session,"subtype":"task_progress","task_id":"group","tool_use_id":"launch",
        "workflow_progress":[{"type":"workflow_agent","agentId":RED,"label":"Check red","state":"start"}]}),
    );
    let mut events = Vec::new();
    if matches!(when, ResumeAt::DuringHandoff) {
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
        ResumeAt::DuringFinalRead => true,
        ResumeAt::DuringHandoff => events
            .iter()
            .any(|event| matches!(event, HarnessEvent::SubagentMessage { text, .. } if text == "Red.")),
        ResumeAt::AfterCompletion => events.iter().any(group_done),
    });
    assert!(!events.iter().any(
        |event| matches!(event, HarnessEvent::SubagentUpdated { title: Some(title), .. } if title == "Check blue")
    ));
    (config, harness, session, events)
}

fn rejected_resume(when: ResumeAt) {
    let (_config, mut harness, session, mut events) = pending_resume(when, 0);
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
        !matches!(when, ResumeAt::AfterCompletion)
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| { matches!(event, HarnessEvent::SubagentMessage { text, .. } if text == "Red.") })
            .count(),
        1,
        "{events:?}"
    );
    assert_reader(&harness, &events, "group", false);
}

#[test]
fn native_controls_a_successful_resume_shares_the_original_workflows_watcher_slot() {
    for (when, others) in [
        (ResumeAt::AfterCompletion, 15),
        (ResumeAt::DuringFinalRead, 15),
        (ResumeAt::AfterCompletion, 14),
    ] {
        let (_config, mut harness, session, mut events) = pending_resume(when, others);
        start_workflow(&mut harness, &session, "next", "second", "wf_index");
        assert_eq!(
            harness.task_to_thread["next"].workflow_folder.as_deref(),
            Some("wf_index")
        );
        start_workflow(&mut harness, &session, "unrelated", "fresh", "wf_fresh");
        assert_eq!(
            harness.task_to_thread["unrelated"].workflow_folder.as_deref(),
            (others == 14).then_some("wf_fresh")
        );
        events.extend(heard(
            &mut harness,
            json!({"type":"system","session_id":session,"subtype":"task_progress",
            "task_id":"next","tool_use_id":"second","workflow_progress":[
                {"type":"workflow_agent","agentId":BLUE,"label":"Check blue","state":"start"}]}),
        ));
        heard(
            &mut harness,
            json!({"type":"system","session_id":session,"subtype":"task_notification",
            "task_id":"next","tool_use_id":"second","status":"completed"}),
        );
        poll_until(&mut harness, &mut events, |h, _| !h.workflows.contains_key("next"));
        assert!(!harness.workflows.contains_key("group"));
        assert_eq!(events.iter().filter(|event| group_done(event)).count(), 1);
        assert_reader(&harness, &events, "next", true);
    }
}

fn assert_reader(harness: &ClaudeHarness, events: &[HarnessEvent], parent: &str, reported: bool) {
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
            assert_eq!(owner.parent.as_deref(), Some(parent));
            assert_eq!(owner.reported, reported);
            assert!(!owner.stop);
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
