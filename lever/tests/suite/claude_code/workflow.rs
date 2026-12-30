use super::*;
use common::{ask_lever, wait_until};
use std::fs;
use std::io::Write;

const RED: &str = "a1000000000000001";
const BLUE: &str = "a2000000000000002";
const RUN: &str = "wf_12345678-abc";

fn event(subtype: &str, body: Value) -> Value {
    let mut message =
        json!({"type":"system","subtype":subtype,"task_id":"workflow-task","run_id":"live-run","tool_use_id":"launch"});
    message
        .as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    json!({"step":"session_event","message":message})
}

fn readers(red: &str, blue: &str) -> Value {
    event(
        "task_progress",
        json!({"description":"Read: Check blue","workflow_progress":[
            {"type":"workflow_phase","title":"Read"},
            {"type":"workflow_agent","index":1,"label":"Check red","agentId":RED,"state":red,"skipped":red=="error"},
            {"type":"workflow_agent","index":2,"label":"Check blue","agentId":BLUE,"state":blue}
        ]}),
    )
}

fn launch() -> Value {
    json!({"version":"2.1.358","rules":[{"contains":"start","steps":[
        {"step":"session_event","message":{"type":"assistant","message":{"role":"assistant","content":[
            {"type":"tool_use","id":"launch","name":"Workflow","input":{"script":"export const meta = {}"}}]}}},
        event("task_started",json!({"task_type":"local_workflow","workflow_name":"Survey","description":"Check the books","prompt":"export const meta = {}"})),
        {"step":"session_event","message":{"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"launch","content":"Workflow launched"}]},
            "tool_use_result":{"status":"async_launched","taskId":"workflow-task","taskType":"local_workflow","runId":RUN}}},
        readers("progress","start"),readers("progress","progress"),
        {"step":"text","text":"In progress."},{"step":"await_steer","timeout_ms":30000},
        readers("error","done"),
        event("task_notification",json!({"status":"completed"})),
        {"step":"text","text":"One reader finished."}
    ]}]})
}

fn append(file: &Path, row: &Value) {
    let mut out = fs::OpenOptions::new().append(true).create(true).open(file).unwrap();
    writeln!(out, "{row}").unwrap();
}

#[test]
fn native_controls_workflow_readers_have_their_own_work_and_stop_and_survive_restart() {
    let dir = TempDir::new();
    let (mut lever, mut peer, thread, turn) = own_turns::configured(&dir.0, &launch(), &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let mut other = handshake(&lever.person);
    let record = resume(&mut other, &thread);
    let rows = record["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[0]["title"], "Survey");
    assert!(rows[0]["messages"].as_array().unwrap().is_empty());
    for (reader, title) in rows[1..].iter().zip(["Check red", "Check blue"]) {
        assert_eq!(reader["title"], title);
        assert_eq!(reader["parent"], rows[0]["subagent"]);
        assert_eq!(reader["controls"]["stop"], true);
        assert_eq!(reader["controls"]["steer"], false);
        assert!(reader["controls"]["reason"].is_string());
    }
    let path = transcripts(&dir.0.join("claude-cfg")).pop().unwrap();
    let session = path.file_stem().unwrap().to_str().unwrap();
    let folder = path.with_extension("").join("subagents/workflows").join(RUN);
    fs::create_dir_all(&folder).unwrap();
    let reader = |agent: &str, role: &str, content: Value| {
        append(
            &folder.join(format!("agent-{agent}.jsonl")),
            &json!({
            "sessionId":session,"isSidechain":true,"agentId":agent,"type":role,
            "message":{"role":role,"content":content}}),
        );
    };
    for (id, color) in [(RED, "red"), (BLUE, "blue")] {
        append(
            &folder.join("journal.jsonl"),
            &json!({"type":"started","agentId":id,"label":format!("Check {color}")}),
        );
        reader(id, "user", json!(format!("Read {color}.")));
        reader(
            id,
            "assistant",
            json!([{"type":"text","text":format!("Checking {color}.")}]),
        );
        reader(
            id,
            "assistant",
            json!([{"type":"tool_use","id":format!("read-{color}"),"name":"Read","input":{"file_path":format!("/tmp/{color}")}}]),
        );
        reader(
            id,
            "user",
            json!([{"type":"tool_result","tool_use_id":format!("read-{color}"),"content":format!("{color} chapter")}]),
        );
    }
    read_until(&mut peer, |f| {
        f["event"] == "subagent-act" && f["subagent"] == rows[2]["subagent"] && f["state"] == "done"
    });
    let live = resume(&mut other, &thread);
    for (i, color) in [(1, "red"), (2, "blue")] {
        let row = &live["turns"][0]["subagents"][i];
        assert_eq!(row["messages"][0]["text"], format!("Read {color}."));
        assert_eq!(row["messages"][1]["text"], format!("Checking {color}."));
        assert_eq!(row["acts"][0]["state"], "done");
        assert!(row["acts"][0]["title"].as_str().unwrap().contains(color));
    }
    let mut stop =
        json!({"op":"stop-subagent","thread":thread,"subagent":rows[1]["subagent"],"run":rows[1]["controls"]["run"]});
    let mut steer_reader = stop.clone();
    steer_reader["op"] = json!("steer-subagent");
    steer_reader["text"] = json!("Do not send to the parent.");
    assert_eq!(ask_lever(&mut other, steer_reader)["reply"], "error");
    assert_eq!(ask_lever(&mut other, stop.clone())["reply"], "ok");
    assert_eq!(ask_lever(&mut other, stop.clone())["reply"], "error");
    wait_until("only the red reader to receive Stop", || {
        live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|v| v["event"] == "stop_task" && v["task_id"] == RED)
    });
    let stopped = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|v| v["event"] == "stop_task")
        .collect::<Vec<_>>();
    assert_eq!(stopped.len(), 1);
    assert_eq!(
        resume(&mut other, &thread)["turns"][0]["subagents"][2]["state"],
        "working"
    );
    reader(BLUE, "assistant", json!([{"type":"text","text":"Found blue."}]));
    append(
        &folder.join("journal.jsonl"),
        &json!({"type":"result","agentId":BLUE,"result":"Found blue.","sessionId":session}),
    );
    steer(&mut other, &thread, "Finish the survey");
    turn_events(&mut peer, &thread, turn);
    wait_until("the final transcript to be saved", || {
        resume(&mut other, &thread).to_string().contains("Found blue.")
    });
    lever.kill_and_wait();
    let restarted = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &[
            "--settings".into(),
            dir.0.join("lever-settings.json").display().to_string(),
        ],
        &[],
    );
    let mut peer = handshake(&restarted.person);
    let saved = resume(&mut peer, &thread);
    let group = &saved["turns"][0]["subagents"];
    assert_eq!(group[1]["state"], "stopped", "{group}");
    assert_eq!(group[2]["state"], "done");
    assert_eq!(group[2]["parent"], rows[0]["subagent"]);
    assert_eq!(group[2]["acts"], live["turns"][0]["subagents"][2]["acts"]);
    assert_eq!(group[2]["messages"].to_string().matches("Found blue.").count(), 1);
    assert!(group[2].get("controls").is_none());
    assert_no_claude_internals(&saved, &[RED, BLUE, RUN, "workflow-task", "export const meta"]);
    stop["subagent"] = group[2]["subagent"].clone();
    assert_eq!(ask_lever(&mut peer, stop)["reply"], "error");
}

#[test]
fn native_controls_reject_ambiguous_reader_ids_without_disabling_unrelated_readers() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps.splice(
        5..5,
        [
            event(
                "task_started",
                json!({"task_id":"other-group","tool_use_id":"second","run_id":"other-run",
            "task_type":"local_workflow","workflow_name":"Other"}),
            ),
            event(
                "task_progress",
                json!({"task_id":"other-group","tool_use_id":"second","run_id":"other-run",
            "workflow_progress":[{"type":"workflow_agent","label":"Another red","agentId":RED,"state":"start"}]}),
            ),
        ],
    );
    let (_lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let live = resume(&mut peer, &thread);
    let rows = live["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 5, "{rows:?}");
    assert_eq!(rows[2]["controls"]["stop"], true);
    for i in [0, 1, 3, 4] {
        let request = json!({"op":"stop-subagent","thread":thread,"subagent":rows[i]["subagent"],"run":rows[i]["controls"]["run"]});
        assert_eq!(rows[i]["controls"]["stop"], false, "{i}");
        assert_eq!(ask_lever(&mut peer, request)["reply"], "error");
    }
}

#[test]
fn native_controls_only_complete_matching_lines_can_add_work_and_files_cannot_enable_stop() {
    let dir = TempDir::new();
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &launch(), &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let mut other = handshake(&lever.person);
    let path = transcripts(&dir.0.join("claude-cfg")).pop().unwrap();
    let session = path.file_stem().unwrap().to_str().unwrap();
    let folder = path.with_extension("").join("subagents/workflows").join(RUN);
    fs::create_dir_all(&folder).unwrap();
    let green = "a3000000000000003";
    let row = |id: &str, owner: &str, text: &str| json!({"sessionId":owner,"agentId":id,"isSidechain":true,"type":"assistant","message":{"role":"assistant","content":text}});
    let file = folder.join(format!("agent-{green}.jsonl"));
    let outside = dir.0.join("outside");
    append(&outside, &row(RED, session, "Link target"));
    std::os::unix::fs::symlink(&outside, folder.join(format!("agent-{RED}.jsonl"))).unwrap();
    append(&file, &row(green, "another-session", "Wrong session"));
    append(&file, &row(RED, session, "Wrong reader"));
    let mut out = fs::OpenOptions::new().append(true).open(&file).unwrap();
    let line = row(green, session, "Green only.").to_string();
    write!(out, "{}", &line[..line.len() / 2]).unwrap();
    append(
        &folder.join("journal.jsonl"),
        &json!({"type":"started","agentId":green,"label":"Check green"}),
    );
    let blue = folder.join(format!("agent-{BLUE}.jsonl"));
    append(&blue, &row(BLUE, session, "Waiting for green."));
    read_until(&mut peer, |f| {
        f["event"] == "subagent-text" && f["text"] == "Waiting for green."
    });
    wait_until("the journal reader to appear", || {
        resume(&mut other, &thread)["turns"][0]["subagents"][3]["title"] == "Check green"
    });
    let saved = resume(&mut other, &thread);
    let added = &saved["turns"][0]["subagents"][3];
    assert_eq!(added["title"], "Check green");
    assert_eq!(added["controls"]["stop"], false);
    assert!(added["messages"].as_array().unwrap().is_empty());
    let stop =
        json!({"op":"stop-subagent","thread":thread,"subagent":added["subagent"],"run":added["controls"]["run"]});
    assert_eq!(ask_lever(&mut other, stop)["reply"], "error");
    writeln!(out, "{}", &line[line.len() / 2..]).unwrap();
    read_until(&mut peer, |f| {
        f["event"] == "subagent-text" && f["text"] == "Green only."
    });
    fs::rename(&file, folder.join("old")).unwrap();
    append(&file, &row(green, session, "Replacement"));
    append(&blue, &row(BLUE, session, "Read through."));
    read_until(&mut peer, |f| {
        f["event"] == "subagent-text" && f["text"] == "Read through."
    });
    let live = resume(&mut other, &thread);
    assert_eq!(live.to_string().matches("Green only.").count(), 1);
    assert_no_claude_internals(
        &live,
        &["Link target", "Wrong session", "Wrong reader", "Replacement", green],
    );
}

#[test]
fn native_controls_stop_only_the_named_local_agent_and_do_not_forward_to_its_parent() {
    let dir = TempDir::new();
    let start = |id: &str, kind: Value| {
        event(
            "task_started",
            json!({"task_id":id,"tool_use_id":format!("run-{id}"),
        "task_type":kind,"description":format!("Review {id}"),"prompt":"Check the index."}),
        )
    };
    let script = json!({"version":"2.1.358","rules":[{"contains":"start","steps":[
        start("red",json!("local_agent")),start("blue",json!("local_agent")),start("remote",json!("remote_agent")),
        {"step":"session_event","message":{"type":"assistant","parent_tool_use_id":"run-red","message":{"role":"assistant",
            "content":[{"type":"text","text":"Reading chapter one."}]}}},
        {"step":"text","text":"Both ready."},{"step":"await_steer","timeout_ms":30000},
        event("task_notification",json!({"task_id":"red","tool_use_id":"run-red","status":"stopped"})),
        event("task_notification",json!({"task_id":"blue","tool_use_id":"run-blue","status":"completed"})),
        {"step":"text","text":"Blue answered."}
    ]}]});
    let (lever, mut peer, thread, turn) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "Both ready.");
    let mut other = handshake(&lever.person);
    let live = resume(&mut other, &thread);
    let rows = &live["turns"][0]["subagents"];
    assert_eq!(rows[0]["messages"][1]["text"], "Reading chapter one.", "{rows}");
    for i in [0, 1, 2] {
        assert_eq!(rows[i]["controls"]["stop"], i < 2);
        assert_eq!(rows[i]["controls"]["steer"], false);
    }
    let stop = |i: usize| json!({"op":"stop-subagent","thread":thread,"subagent":rows[i]["subagent"],"run":rows[i]["controls"]["run"]});
    assert_eq!(ask_lever(&mut other, stop(2))["reply"], "error");
    assert_eq!(ask_lever(&mut other, stop(0))["reply"], "ok");
    wait_until("the local agent to receive Stop", || {
        live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|v| v["event"] == "stop_task" && v["task_id"] == "red")
    });
    let live = resume(&mut other, &thread);
    assert_eq!(live["turns"][0]["state"], "working");
    assert_eq!(live["turns"][0]["subagents"][1]["controls"]["stop"], true);
    steer(&mut other, &thread, "Finish the survey");
    turn_events(&mut peer, &thread, turn);
    let done = resume(&mut other, &thread);
    assert_eq!(done["turns"][0]["subagents"][0]["state"], "stopped");
    assert_eq!(done["turns"][0]["subagents"][1]["state"], "done");
}

#[test]
fn native_controls_an_unverified_version_still_shows_readers_without_stop() {
    let dir = TempDir::new();
    let mut script = launch();
    script["version"] = json!("2.1.359");
    let (_lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let live = resume(&mut peer, &thread);
    let reader = &live["turns"][0]["subagents"][1];
    assert_eq!(reader["title"], "Check red");
    assert_eq!(reader["controls"]["stop"], false);
    assert!(reader["controls"]["reason"].as_str().unwrap().contains("version"));
    let request =
        json!({"op":"stop-subagent","thread":thread,"subagent":reader["subagent"],"run":reader["controls"]["run"]});
    assert_eq!(ask_lever(&mut peer, request)["reply"], "error");
}

#[test]
fn native_controls_reader_final_text_precedes_its_end_even_when_progress_arrives_first() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps.truncate(3);
    steps.extend([
        event("task_progress",json!({"workflow_progress":[
            {"type":"workflow_agent","label":"Check red","agentId":RED,"state":"done","promptPreview":"Read red.","resultPreview":"Red is correct."}
        ]})),
        event("task_notification",json!({"status":"completed"})),
        json!({"step":"text","text":"The survey finished."}),
    ]);
    let (_lever, mut peer, _thread, _turn) = own_turns::configured(&dir.0, &script, &[]);
    let reader = read_until(&mut peer, |f| f["event"] == "subagent" && f["title"] == "Check red");
    let mut words = Vec::new();
    read_until(&mut peer, |event| {
        if event["subagent"] != reader["subagent"] {
            return false;
        }
        if event["event"] == "subagent-text" {
            words.push((event["role"].clone(), event["text"].clone()));
        }
        event["event"] == "subagent" && event["state"] == "done"
    });
    assert_eq!(
        words,
        [
            (json!("prompt"), json!("Read red.")),
            (json!("answer"), json!("Red is correct."))
        ]
    );
}

#[test]
fn native_controls_replacing_a_workflow_retires_its_readers() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps.insert(
        5,
        event(
            "task_started",
            json!({"task_type":"local_workflow","tool_use_id":"second","run_id":"replacement","workflow_name":"Index"}),
        ),
    );
    let (_lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    wait_until("the previous workflow to close", || {
        resume(&mut peer, &thread)["turns"][0]["subagents"][0]["state"] == "interrupted"
    });
    let saved = resume(&mut peer, &thread);
    let rows = saved["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for row in &rows[1..3] {
        assert_eq!(row["parent"], rows[0]["subagent"]);
        assert_eq!(row["state"], "interrupted");
        assert!(row.get("controls").is_none());
    }
    assert_eq!(rows[3]["title"], "Index");
    assert_eq!(rows[3]["state"], "working");
}

#[test]
fn native_controls_reader_titles_do_not_publish_their_native_ids() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps.remove(4);
    steps[3]["message"]["workflow_progress"][1]["label"] = json!(format!("Read {RED}"));
    let (_lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let saved = resume(&mut peer, &thread);
    let red = &saved["turns"][0]["subagents"][1];
    assert!(red["title"].as_str().is_some_and(|s| s.starts_with("Read")));
    assert_no_claude_internals(&saved, &[RED, BLUE]);
}

#[test]
fn native_controls_reader_keeps_the_journal_answer_when_the_transcript_ends_at_a_tool() {
    let dir = TempDir::new();
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &launch(), &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let path = transcripts(&dir.0.join("claude-cfg")).pop().unwrap();
    let session = path.file_stem().unwrap().to_str().unwrap();
    let folder = path.with_extension("").join("subagents/workflows").join(RUN);
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join(format!("agent-{BLUE}.jsonl"));
    let transcript = |role: &str, content: Value| {
        append(
            &file,
            &json!({"sessionId":session,"agentId":BLUE,"isSidechain":true,"type":role,
            "message":{"role":role,"content":content}}),
        );
    };
    transcript("user", json!("Read this."));
    transcript(
        "assistant",
        json!([{"type":"text","text":"Looking."},{"type":"tool_use","name":"Read","id":"toolu_read","input":{"file_path":"chapter"}}]),
    );
    transcript(
        "user",
        json!([{"type":"tool_result","tool_use_id":"toolu_read","content":"pages"}]),
    );
    append(
        &folder.join("journal.jsonl"),
        &json!({"type":"started","agentId":BLUE,"label":"Check blue"}),
    );
    append(
        &folder.join("journal.jsonl"),
        &json!({"type":"result","agentId":BLUE,"result":"Found the answer.","sessionId":session}),
    );
    read_until(&mut peer, |f| {
        f["event"] == "subagent" && f["title"] == "Check blue" && f["state"] == "done"
    });
    append(
        &folder.join("journal.jsonl"),
        &json!({"type":"result","agentId":BLUE,"result":"Found the answer.","sessionId":session}),
    );
    let mut other = handshake(&lever.person);
    steer(&mut other, &thread, "Finish the survey");
    read_until(&mut peer, |f| {
        f["event"] == "subagent" && f["title"] == "Survey" && f["state"] == "done"
    });
    let saved = resume(&mut other, &thread);
    let row = &saved["turns"][0]["subagents"][2];
    assert_eq!(row["messages"].as_array().unwrap().len(), 3, "{row}");
    assert_eq!(row["messages"][1]["text"], "Looking.");
    assert_eq!(row["acts"][0]["state"], "done");
    assert_eq!(row["messages"][2]["text"], "Found the answer.");
}
