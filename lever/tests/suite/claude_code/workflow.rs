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
    wait_until("the blue reader to finish", || {
        resume(&mut other, &thread)["turns"][0]["subagents"][2]["state"] == "done"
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
            permission(RED, "conflict"),
        ],
    );
    let (_lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let live = resume(&mut peer, &thread);
    let rows = live["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 5, "{rows:?}");
    assert!(
        live["turns"][0]["requests"].as_array().is_none_or(Vec::is_empty),
        "{live}"
    );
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
    script["version"] = json!("2.1.357");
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

#[test]
fn native_controls_newer_versions_offer_stop_until_the_live_reader_declines() {
    let dir = TempDir::new();
    let mut script = launch();
    script["version"] = json!("2.1.359");
    script["refuse_stop"] = json!(true);
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let mut other = handshake(&lever.person);
    let live = resume(&mut other, &thread);
    let reader = &live["turns"][0]["subagents"][1];
    assert_eq!(reader["controls"]["stop"], true, "{reader}");
    let stop =
        json!({"op":"stop-subagent","thread":thread,"subagent":reader["subagent"],"run":reader["controls"]["run"]});
    assert_eq!(ask_lever(&mut other, stop.clone())["reply"], "ok");
    read_until(&mut peer, |f| {
        f["event"] == "subagent"
            && f["subagent"] == reader["subagent"]
            && f["controls"]["reason"].as_str().is_some_and(|s| s.contains("declined"))
    });
    assert_eq!(ask_lever(&mut other, stop)["reply"], "error");
    let live = resume(&mut other, &thread);
    assert_eq!(live["turns"][0]["subagents"][2]["controls"]["stop"], true);
}

fn permission(agent: &str, call: &str) -> Value {
    json!({"step":"session_event","message":{"type":"control_request","request_id":format!("request-{call}"),
        "request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},
            "tool_use_id":call,"agent_id":agent}}})
}

#[test]
fn native_controls_a_readers_stop_outlasts_lever_unless_the_harness_declined_it() {
    for (declined, state) in [(false, "stopped"), (true, "interrupted")] {
        let dir = TempDir::new();
        let mut script = launch();
        script["refuse_stop"] = json!(declined);
        let (mut lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
        read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
        let mut other = handshake(&lever.person);
        let live = resume(&mut other, &thread);
        let red = &live["turns"][0]["subagents"][1];
        let stop =
            json!({"op":"stop-subagent","thread":thread,"subagent":red["subagent"],"run":red["controls"]["run"]});
        assert_eq!(ask_lever(&mut other, stop)["reply"], "ok");
        if declined {
            read_until(&mut peer, |f| {
                f["event"] == "subagent"
                    && f["subagent"] == red["subagent"]
                    && f["controls"]["reason"].as_str().is_some_and(|s| s.contains("declined"))
            });
        }
        assert_eq!(
            resume(&mut other, &thread)["turns"][0]["subagents"][1]["state"],
            "working"
        );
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
        let saved = resume(&mut handshake(&restarted.person), &thread);
        let rows = &saved["turns"][0]["subagents"];
        assert_eq!(rows[1]["title"], "Check red");
        assert_eq!(rows[1]["state"], state, "{rows}");
        assert_eq!(rows[2]["state"], "interrupted", "{rows}");
    }
}

#[test]
fn native_controls_readers_own_their_permission_requests_and_stop_withdraws_just_one() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps.insert(5, permission(BLUE, "blue-list"));
    steps.splice(3..3, [
        permission(RED, "red-list"),
        permission(BLUE, "cancelled"),
        json!({"step":"session_event","message":{"type":"control_cancel_request","request_id":"request-cancelled"}}),
    ]);
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let mut other = handshake(&lever.person);
    let live = resume(&mut other, &thread);
    let turn = &live["turns"][0];
    let requests = turn["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 2, "{turn}");
    let (session, folder) = files(&dir.0);
    for (i, request) in requests.iter().enumerate() {
        let row = &turn["subagents"][i + 1];
        assert_eq!(request["subagent"], row["subagent"], "{request}");
        assert_eq!(request["state"], "waiting");
        assert!(request["act"].is_string(), "{request}");
        assert_eq!(request["act"], row["acts"][0]["act"]);
        let (agent, call) = [(RED, "red-list"), (BLUE, "blue-list")][i];
        append(
            &folder.join(format!("agent-{agent}.jsonl")),
            &json!({
                "agentId":agent, "isSidechain":true,"sessionId":session,"type":"assistant",
                "message":{"role":"assistant","content":[
                    {"type":"tool_use","name":"Bash","id":call,"input":{"command":"ls"}},
                    {"type":"text","text":"Waiting for permission."}
                ]}
            }),
        );
    }
    wait_until("both reader transcripts", || {
        let live = resume(&mut other, &thread);
        [1, 2]
            .into_iter()
            .all(|i| live["turns"][0]["subagents"][i]["messages"][0]["text"] == "Waiting for permission.")
    });
    let reader = &turn["subagents"][1];
    let stop =
        json!({"op":"stop-subagent","thread":thread,"subagent":reader["subagent"],"run":reader["controls"]["run"]});
    assert_eq!(ask_lever(&mut other, stop)["reply"], "ok");
    let saved = resume(&mut other, &thread);
    for i in [1, 2] {
        assert_eq!(
            saved["turns"][0]["subagents"][i]["acts"].as_array().unwrap().len(),
            1,
            "{saved}"
        );
    }
    assert_eq!(saved["turns"][0]["requests"][0]["state"], "withdrawn");
    assert_eq!(saved["turns"][0]["requests"][1]["state"], "waiting");
    assert_eq!(saved["turns"][0]["subagents"][2]["state"], "working");
}

#[test]
fn native_controls_permission_waits_for_reader_progress_after_a_short_delay() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps.splice(3..3, [permission(RED, "delayed"), json!({"step":"sleep_ms","ms":2600})]);
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
    let live = resume(&mut handshake(&lever.person), &thread);
    let turn = &live["turns"][0];
    assert_eq!(
        turn["requests"][0]["subagent"], turn["subagents"][1]["subagent"],
        "{turn}"
    );
    assert_eq!(turn["requests"][0]["state"], "waiting");
}

#[test]
fn native_controls_a_missing_reader_times_out_without_asking_as_the_parent() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps.insert(3, permission("a3000000000000003", "never-started"));
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let live = resume(&mut handshake(&lever.person), &thread);
    assert!(
        live["turns"][0]["requests"].as_array().is_none_or(Vec::is_empty),
        "{live}"
    );
    wait_until("Claude Code to receive a refusal for an unidentified reader", || {
        live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|v| v["event"] == "denied" && v["request_id"] == "request-never-started")
    });
}

#[test]
fn native_controls_a_later_workflow_cannot_inherit_an_unidentified_request() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    let mut second = steps[1].clone();
    second["message"]["task_id"] = json!("replacement");
    second["message"]["tool_use_id"] = json!("second");
    second["message"]["run_id"] = json!("next-run");
    let mut progress = readers("start", "start");
    progress["message"]["task_id"] = json!("replacement");
    progress["message"]["tool_use_id"] = json!("second");
    progress["message"]["run_id"] = json!("next-run");
    steps.splice(
        3..5,
        [
            permission(RED, "old"),
            event("task_notification", json!({"status":"completed"})),
            second,
            progress,
        ],
    );
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let saved = resume(&mut handshake(&lever.person), &thread);
    assert_eq!(saved["turns"][0]["subagents"].as_array().unwrap().len(), 4, "{saved}");
    assert!(
        saved["turns"][0]["requests"].as_array().is_none_or(Vec::is_empty),
        "{saved}"
    );
    wait_until("Claude Code to receive a refusal for a stale request", || {
        live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|v| v["event"] == "denied" && v["request_id"] == "request-old")
    });
}

#[test]
fn native_controls_file_only_or_stopping_readers_cannot_ask_for_permission() {
    let dir = TempDir::new();
    let mut script = launch();
    let file_only = "a3000000000000003";
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps.splice(
        7..7,
        [
            permission(RED, "late"),
            permission(file_only, "unconfirmed"),
            event(
                "task_progress",
                json!({"workflow_progress":[
                    {"type":"workflow_agent","agentId":"a4000000000000004","label":"Checked requests","state":"start"}
                ]}),
            ),
        ],
    );
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
    let (_, folder) = files(&dir.0);
    append(
        &folder.join("journal.jsonl"),
        &json!({"type":"started","agentId":file_only,"label":"Other reader"}),
    );
    read_until(&mut peer, |v| v["event"] == "subagent" && v["title"] == "Other reader");
    let mut other = handshake(&lever.person);
    let live = resume(&mut other, &thread);
    let reader = &live["turns"][0]["subagents"][1];
    let stop =
        json!({"op":"stop-subagent","thread":thread,"subagent":reader["subagent"],"run":reader["controls"]["run"]});
    assert_eq!(ask_lever(&mut other, stop)["reply"], "ok");
    steer(&mut other, &thread, "Continue");
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Checked requests"
    });
    let saved = resume(&mut other, &thread);
    assert!(
        saved["turns"][0]["requests"].as_array().is_none_or(Vec::is_empty),
        "{saved}"
    );
}

#[test]
fn native_controls_exit_after_completion_keeps_the_workflow_end() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps.truncate(5);
    steps.extend([
        readers("error", "done"),
        event("task_notification", json!({"status":"completed"})),
        json!({"step":"exit_mid_turn","code":1}),
    ]);
    let (lever, mut peer, thread, turn) = own_turns::configured(&dir.0, &script, &[]);
    turn_events(&mut peer, &thread, turn);
    let saved = resume(&mut handshake(&lever.person), &thread);
    let rows = &saved["turns"][0]["subagents"];
    assert_eq!(rows[0]["state"], "done", "{rows}");
    assert_eq!(rows[1]["state"], "stopped");
    assert_eq!(rows[2]["state"], "done");
}

fn files(dir: &Path) -> (String, std::path::PathBuf) {
    let path = transcripts(&dir.join("claude-cfg")).pop().unwrap();
    let session = path.file_stem().unwrap().to_str().unwrap().to_owned();
    let folder = path.with_extension("").join("subagents/workflows").join(RUN);
    fs::create_dir_all(&folder).unwrap();
    (session, folder)
}

#[test]
fn native_controls_a_journal_result_waits_for_an_incomplete_transcript_record() {
    let dir = TempDir::new();
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &launch(), &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let (session, folder) = files(&dir.0);
    let file = folder.join(format!("agent-{BLUE}.jsonl"));
    let line = |role: &str, content: Value| json!({"sessionId":session,"isSidechain":true,"agentId":BLUE,"type":role,"message":{"role":role,"content":content}});
    append(&file, &line("user", json!("Check blue.")));
    append(
        &file,
        &line(
            "assistant",
            json!([{"type":"tool_use","name":"Read","id":"call","input":{"file_path":"chapter"}}]),
        ),
    );
    let result = line(
        "user",
        json!([{"type":"tool_result","tool_use_id":"call","content":"Blue chapter."}]),
    )
    .to_string();
    let mut out = fs::OpenOptions::new().append(true).open(&file).unwrap();
    write!(out, "{}", &result[..result.len() / 2]).unwrap();
    let journal = folder.join("journal.jsonl");
    append(&journal, &json!({"type":"started","agentId":BLUE,"label":"Check blue"}));
    append(
        &journal,
        &json!({"type":"result","agentId":BLUE,"result":"Found blue."}),
    );
    append(
        &journal,
        &json!({"type":"started","agentId":"a3000000000000003","label":"Other reader"}),
    );
    read_until(&mut peer, |v| v["event"] == "subagent" && v["title"] == "Other reader");
    writeln!(out, "{}", &result[result.len() / 2..]).unwrap();
    append(&file, &line("assistant", json!("Found blue.")));
    let mut other = handshake(&lever.person);
    steer(&mut other, &thread, "Finish the survey");
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Survey" && v["state"] == "done"
    });
    let saved = resume(&mut other, &thread);
    let blue = &saved["turns"][0]["subagents"][2];
    assert_eq!(blue["acts"][0]["state"], "done", "{blue}");
    assert_eq!(blue["acts"][0]["detail"], "Blue chapter.");
    assert_eq!(blue.to_string().matches("Found blue.").count(), 1, "{blue}");
}

#[test]
fn native_controls_an_incomplete_record_cannot_hold_a_finished_sibling_open() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps.splice(
        7..,
        [
            readers("progress", "done"),
            event(
                "task_progress",
                json!({"workflow_progress":[
                    {"type":"workflow_agent","agentId":"a3000000000000003","label":"Next phase","state":"start"}
                ]}),
            ),
            json!({"step":"await_steer","timeout_ms":30000}),
        ],
    );
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
    let (_, folder) = files(&dir.0);
    fs::write(folder.join(format!("agent-{RED}.jsonl")), r#"{"message":"incomplete"#).unwrap();
    let mut other = handshake(&lever.person);
    steer(&mut other, &thread, "Continue");
    read_until(&mut peer, |v| v["event"] == "subagent" && v["title"] == "Next phase");
    for (agent, label) in [
        ("a4000000000000004", "First scan"),
        ("a5000000000000005", "Second scan"),
    ] {
        append(
            &folder.join("journal.jsonl"),
            &json!({"type":"started","agentId":agent,"label":label}),
        );
        read_until(&mut peer, |v| v["event"] == "subagent" && v["title"] == label);
    }
    let live = resume(&mut other, &thread);
    let rows = &live["turns"][0]["subagents"];
    assert_eq!(rows[0]["state"], "working");
    assert_eq!(rows[1]["state"], "working");
    assert_eq!(rows[2]["state"], "done", "{rows}");
}

#[test]
fn native_controls_a_permanently_partial_transcript_cannot_hold_the_workflow_open() {
    let dir = TempDir::new();
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &launch(), &[]);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
    let (_, folder) = files(&dir.0);
    fs::write(folder.join(format!("agent-{BLUE}.jsonl")), r#"{"message":"incomplete"#).unwrap();
    let journal = folder.join("journal.jsonl");
    append(&journal, &json!({"type":"started","agentId":BLUE,"label":"Check blue"}));
    append(
        &journal,
        &json!({"type":"result","agentId":BLUE,"result":"Confirmed answer."}),
    );
    let mut other = handshake(&lever.person);
    steer(&mut other, &thread, "Finish the survey");
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Survey" && v["state"] == "done"
    });
    let saved = resume(&mut other, &thread);
    let blue = &saved["turns"][0]["subagents"][2];
    assert_eq!(blue["state"], "done");
    assert_eq!(blue["messages"][0]["text"], "Confirmed answer.");
    assert!(!blue.to_string().contains("incomplete"));
}

fn preview_only() -> Value {
    event(
        "task_progress",
        json!({"workflow_progress":[
            {"type":"workflow_agent","agentId":BLUE,"label":"Check blue","state":"done",
             "promptPreview":"Read blue.","resultPreview":"Blue is complete."}
        ]}),
    )
}

fn read_blue(dir: &Path, answer: Option<&str>) -> std::path::PathBuf {
    let (session, folder) = files(dir);
    let file = folder.join(format!("agent-{BLUE}.jsonl"));
    let mut transcript = vec![
        ("user", json!("Read blue.")),
        (
            "assistant",
            json!([{"type":"text","text":"Checking blue."},{"type":"tool_use","name":"Read","id":"toolu_read_blue","input":{"file_path":"blue"}}]),
        ),
        (
            "user",
            json!([{"type":"tool_result","tool_use_id":"toolu_read_blue","content":"Blue chapter."}]),
        ),
    ];
    if let Some(answer) = answer {
        transcript.push(("assistant", json!(answer)));
    }
    for (role, content) in transcript {
        append(
            &file,
            &json!({"sessionId":session,"isSidechain":true,"agentId":BLUE,"type":role,
            "message":{"role":role,"content":content}}),
        );
    }
    folder
}

#[test]
fn native_controls_commentary_before_a_tool_does_not_replace_the_final_preview() {
    let dir = TempDir::new();
    let mut script = launch();
    script["rules"][0]["steps"][7] = preview_only();
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
    read_blue(&dir.0, None);
    read_until(&mut peer, |v| v["event"] == "subagent-act" && v["state"] == "done");
    let mut other = handshake(&lever.person);
    steer(&mut other, &thread, "Finish the survey");
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Check blue" && v["state"] == "done"
    });
    let saved = resume(&mut other, &thread);
    let row = &saved["turns"][0]["subagents"][2];
    assert_eq!(row["messages"][1]["text"], "Checking blue.");
    assert_eq!(row["acts"][0]["state"], "done");
    assert_eq!(row["messages"][2]["text"], "Blue is complete.", "{row}");
}

#[test]
fn native_controls_a_finished_reader_uses_previews_when_files_never_arrive() {
    for (exit, bound) in [(true, true), (true, false), (false, true), (false, false)] {
        let dir = TempDir::new();
        let mut script = launch();
        let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
        steps[4] = preview_only();
        if exit {
            steps.truncate(5);
            steps.push(json!({"step":"exit_mid_turn","code":1}));
        }
        if !bound {
            steps.remove(2);
        }
        let (lever, mut peer, thread, turn) = own_turns::configured(&dir.0, &script, &[]);
        if exit {
            turn_events(&mut peer, &thread, turn);
        } else {
            read_until(&mut peer, |v| {
                v["event"] == "subagent" && v["title"] == "Check blue" && v["state"] == "done"
            });
        }
        let saved = resume(&mut handshake(&lever.person), &thread);
        let rows = &saved["turns"][0]["subagents"];
        assert_eq!(rows[0]["state"], if exit { "interrupted" } else { "working" });
        assert_eq!(rows[2]["state"], "done", "{rows}");
        assert_eq!(rows[2]["messages"][0]["text"], "Read blue.");
        assert_eq!(rows[2]["messages"][1]["text"], "Blue is complete.");
    }
}

#[test]
fn native_controls_file_text_supersedes_previews_while_the_workflow_is_open() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps[4] = event(
        "task_progress",
        json!({"workflow_progress":[
        {"type":"workflow_agent","agentId":BLUE,"label":"Check blue","state":"done",
        "promptPreview":"Short prompt","resultPreview":"Short answer"}]}),
    );
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let (session, folder) = files(&dir.0);
    let journal = folder.join("journal.jsonl");
    for (agent, label) in [
        ("a3000000000000003", "Other reader"),
        ("a4000000000000004", "Next reader"),
    ] {
        append(&journal, &json!({"type":"started","agentId":agent,"label":label}));
        read_until(&mut peer, |v| v["event"] == "subagent" && v["title"] == label);
    }
    let file = folder.join(format!("agent-{BLUE}.jsonl"));
    for (role, text) in [("user", "Read the blue book."), ("assistant", "Found blue.")] {
        append(
            &file,
            &json!({"sessionId":session,"isSidechain":true,"agentId":BLUE,"type":role,"message":{"role":role,"content":text}}),
        );
    }
    append(
        &journal,
        &json!({"type":"result","agentId":BLUE,"result":"Found blue."}),
    );
    let mut other = handshake(&lever.person);
    steer(&mut other, &thread, "Finish the survey");
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Survey" && v["state"] == "done"
    });
    let saved = resume(&mut other, &thread);
    let messages = &saved["turns"][0]["subagents"][2]["messages"];
    assert_eq!(messages.as_array().unwrap().len(), 2, "{messages}");
    assert_eq!(messages[0]["text"], "Read the blue book.");
    assert_eq!(messages[1]["text"], "Found blue.");
}

fn relaunch(steps: &[Value], resume: bool) -> Vec<Value> {
    let mut relaunch = steps[..4].to_vec();
    let call = &mut relaunch[0]["message"]["message"]["content"][0];
    call["id"] = json!("second");
    if resume {
        call["input"]["resumeFromRunId"] = json!(RUN);
    }
    for i in [1, 3] {
        relaunch[i]["message"]["task_id"] = json!("next");
        relaunch[i]["message"]["run_id"] = json!("second-run");
        relaunch[i]["message"]["tool_use_id"] = json!("second");
    }
    relaunch[2]["message"]["message"]["content"][0]["tool_use_id"] = json!("second");
    relaunch[2]["message"]["tool_use_result"]["taskId"] = json!("next");
    if !resume {
        relaunch[2]["message"]["tool_use_result"]["runId"] = json!("wf_another");
    }
    relaunch
}

fn cached_reader(first_progress: bool, backlog: usize, group_state: &str) {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps[0]["message"]["message"]["content"][0]["input"]["resumeFromRunId"] = json!(RUN);
    let result = steps[2].clone();
    let pause = steps[5..7].to_vec();
    let mut preview = preview_only();
    let row = &mut preview["message"]["workflow_progress"][0];
    row["cached"] = json!(true);
    row["resultPreview"] = json!("Blue is…");
    steps.truncate(2);
    steps.extend(pause.clone());
    if first_progress {
        steps.push(preview);
        steps.extend(pause.clone());
        steps.push(result);
    } else {
        steps.extend([result, preview]);
    }
    if group_state == "working" {
        steps.extend(pause);
    } else {
        if group_state == "done" {
            steps.push(event("task_notification", json!({"status":"completed"})));
        }
        steps.push(json!({"step":"exit_mid_turn","code":1}));
    }
    let (lever, mut peer, thread, turn) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
    let folder = read_blue(&dir.0, Some("Blue is complete."));
    fs::write(folder.join("journal.jsonl"), "{\"type\":\"phase\"}\n".repeat(backlog)).unwrap();
    let mut other = handshake(&lever.person);
    steer(&mut other, &thread, "Resume the survey");
    if first_progress {
        read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
        let saved = resume(&mut other, &thread);
        let reader = &saved["turns"][0]["subagents"][1];
        assert_ne!(reader["controls"]["stop"], true, "{reader}");
        assert_eq!(reader["state"], "working", "{reader}");
        steer(&mut other, &thread, "Continue the survey");
    }
    if group_state == "working" {
        read_until(&mut peer, |v| {
            v["event"] == "subagent" && v["title"] == "Check blue" && v["state"] == "done"
        });
    } else {
        turn_events(&mut peer, &thread, turn);
    }
    let saved = resume(&mut other, &thread);
    let rows = &saved["turns"][0]["subagents"];
    assert_eq!(rows[0]["state"], group_state, "{rows}");
    let reader = &rows[1];
    assert_eq!(reader["state"], "done");
    assert_eq!(reader["acts"][0]["detail"], "Blue chapter.", "{reader}");
    assert_eq!(reader["messages"][0]["text"], "Read blue.");
    assert_eq!(reader["messages"][1]["text"], "Checking blue.");
    assert_eq!(reader["messages"][2]["text"], "Blue is complete.");
    assert_eq!(reader["messages"].as_array().unwrap().len(), 3);
}

#[test]
fn native_controls_cached_completion_before_the_launch_result_keeps_the_full_read() {
    cached_reader(true, 0, "working");
}

#[test]
fn native_controls_cached_completion_waits_for_a_large_journal_to_drain() {
    cached_reader(false, 32_768, "working");
}

#[test]
fn native_controls_cached_completion_drains_a_large_journal_when_claude_exits() {
    for state in ["interrupted", "done"] {
        cached_reader(false, 32_768, state);
    }
}

fn rejected_resume(call: &str, replay: bool) -> Value {
    json!({"step":"session_event","message":{"type":"user","isReplay":replay,"message":{"role":"user","content":[
        {"type":"tool_result","tool_use_id":call,"is_error":true,"content":"Workflow still running"}]}}})
}

#[test]
fn native_controls_a_rejected_resume_keeps_the_original_workflows_journal_only_reader() {
    rejected_resume_reader(false);
}

#[test]
fn native_controls_a_late_rejection_keeps_the_reader_under_its_completed_workflow() {
    rejected_resume_reader(true);
}

fn rejected_resume_reader(late: bool) {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    let mut batch = steps[..3].to_vec();
    let mut red = readers("done", "start");
    red["message"]["workflow_progress"].as_array_mut().unwrap().pop();
    batch.extend([red, relaunch(steps, true)[0].clone()]);
    if !late {
        batch.push(rejected_resume("second", false));
    }
    batch.push(event("task_notification", json!({"status":"completed"})));
    let frames = batch.iter().map(|step| &step["message"]).collect::<Vec<_>>();
    *steps = steps[5..7].to_vec();
    steps.push(json!({"step":"session_event","message":frames}));
    if late {
        steps.push(steps[1].clone());
        steps.push(rejected_resume("second", false));
    }
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
    let journal = read_blue(&dir.0, Some("Blue is complete.")).join("journal.jsonl");
    fs::write(&journal, "{\"type\":\"phase\"}\n".repeat(300)).unwrap();
    append(&journal, &json!({"type":"started","agentId":BLUE,"label":"Check blue"}));
    append(&journal, &json!({"type":"result","agentId":BLUE,"result":"Blue."}));
    let mut other = handshake(&lever.person);
    steer(&mut other, &thread, "Finish the survey");
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Survey" && v["state"] == "done"
    });
    if late {
        let original = resume(&mut other, &thread);
        assert_eq!(original["turns"][0]["subagents"].as_array().unwrap().len(), 2);
        steer(&mut other, &thread, "Resolve the resume");
        read_until(&mut peer, |v| {
            v["event"] == "subagent" && v["title"] == "Check blue" && v["state"] == "done"
        });
    }
    let saved = resume(&mut other, &thread);
    let rows = saved["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    let blue = &rows[2];
    assert_eq!(blue["parent"], rows[0]["subagent"]);
    assert_eq!(blue["title"], "Check blue");
    assert_eq!(blue["state"], "done");
    assert_eq!(blue["acts"][0]["detail"], "Blue chapter.");
    assert_eq!(blue["messages"][0]["text"], "Read blue.");
    assert_eq!(blue["messages"][2]["text"], "Blue is complete.");
}

#[test]
fn native_controls_an_immediate_resume_preserves_the_previous_workflows_last_read() {
    for (replacement, pause_before) in [
        (false, None),
        (true, None),
        (true, Some("result")),
        (true, Some("start")),
    ] {
        let dir = TempDir::new();
        let mut script = launch();
        let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
        let mut second = relaunch(steps, true);
        second[1]["message"]["workflow_name"] = json!("Second survey");
        second[3]["message"]["workflow_progress"].as_array_mut().unwrap().pop();
        let green = "a3000000000000003";
        let mut batch = steps[..4].to_vec();
        if replacement {
            batch.push(readers("error", "done"));
            second[3]["message"]["workflow_progress"][1] = json!({
                "type":"workflow_agent","index":1,"agentId":green,"label":"Check green","state":"start"
            });
        }
        batch.push(event("task_notification", json!({"status":"completed"})));
        let delayed = match pause_before {
            Some("start") => second.split_off(1),
            Some("result") => vec![second.remove(2)],
            _ => Vec::new(),
        };
        batch.extend(second);
        if pause_before == Some("start") {
            batch.push(rejected_resume("second", true));
            batch.push(rejected_resume("unrelated", false));
        }
        let finished = event(
            "task_notification",
            json!({"status":"completed","task_id":"next","run_id":"second-run","tool_use_id":"second"}),
        );
        let mut after = Vec::new();
        if delayed.is_empty() {
            batch.push(finished);
        } else {
            after.push(steps[6].clone());
            after.extend(delayed);
            after.push(finished);
        }
        let frames = batch.iter().map(|step| &step["message"]).collect::<Vec<_>>();
        *steps = steps[5..7].to_vec();
        steps.push(json!({"step":"session_event","message":frames}));
        steps.extend(after);
        steps.push(json!({"step":"text","text":"Both surveys finished."}));
        let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
        read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
        let folder = read_blue(&dir.0, Some("Blue is complete."));
        let journal = folder.join("journal.jsonl");
        fs::write(&journal, "{\"type\":\"phase\"}\n".repeat(300)).unwrap();
        let second_answer = if replacement {
            (green, "Green.")
        } else {
            (RED, "Red is complete.")
        };
        for (id, answer) in [(BLUE, "Blue."), second_answer] {
            append(&journal, &json!({"type":"started","agentId":id}));
            append(&journal, &json!({"type":"result","agentId":id,"result":answer}));
        }
        if replacement {
            let (session, _) = files(&dir.0);
            let path = folder.join(format!("agent-{green}.jsonl"));
            for (role, content) in [
                (
                    "assistant",
                    json!([{"type":"tool_use","id":"read-green","name":"Read","input":{"file_path":"green"}}]),
                ),
                (
                    "user",
                    json!([{"type":"tool_result","tool_use_id":"read-green","content":"Green chapter."}]),
                ),
                ("assistant", json!("Green is complete.")),
            ] {
                append(
                    &path,
                    &json!({"sessionId":session,"isSidechain":true,"agentId":green,"type":role,
                "message":{"role":role,"content":content}}),
                );
            }
        }
        let mut other = handshake(&lever.person);
        steer(&mut other, &thread, "Resume the survey");
        if let Some(pause_before) = pause_before {
            read_until(&mut peer, |v| {
                v["event"] == "subagent" && v["title"] == "Survey" && v["state"] == "done"
            });
            let saved = resume(&mut other, &thread);
            let rows = saved["turns"][0]["subagents"].as_array().unwrap();
            if pause_before == "start" {
                assert_eq!(rows.len(), 3, "{rows:?}");
            } else {
                assert_eq!(rows.len(), 5, "{rows:?}");
                assert!(rows[4]["acts"].as_array().unwrap().is_empty());
            }
            steer(&mut other, &thread, "Confirm the launch");
        }
        read_until(&mut peer, |v| {
            v["event"] == "subagent" && v["title"] == "Second survey" && v["state"] == "done"
        });
        let saved = resume(&mut other, &thread);
        let rows = saved["turns"][0]["subagents"].as_array().unwrap();
        assert_eq!(rows.len(), 5, "{rows:?}");
        assert_eq!(rows[0]["state"], "done");
        assert_eq!(rows[2]["parent"], rows[0]["subagent"]);
        assert_eq!(rows[2]["state"], "done", "{rows:?}");
        assert_eq!(rows[2]["messages"][2]["text"], "Blue is complete.");
        assert_eq!(rows[2]["messages"].as_array().unwrap().len(), 3);
        assert_eq!(rows[2]["acts"][0]["detail"], "Blue chapter.");
        assert_eq!(rows[4]["parent"], rows[3]["subagent"]);
        if replacement {
            assert_eq!(rows[1]["state"], "stopped");
            assert_eq!(rows[4]["title"], "Check green");
            assert_eq!(rows[4]["acts"][0]["detail"], "Green chapter.");
            assert_eq!(rows[4]["messages"][0]["text"], "Green is complete.");
        } else {
            assert_eq!(rows[4]["messages"][0]["text"], "Red is complete.");
        }
    }
}

#[test]
fn native_controls_a_resumed_request_waits_for_matching_launch_result_and_progress() {
    for (matching, progress_first) in [(true, false), (true, true), (false, true)] {
        let dir = TempDir::new();
        let mut script = launch();
        let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
        let mut second = relaunch(steps, true);
        if !matching {
            second[2]["message"]["tool_use_result"]["runId"] = json!("wf_other");
        }
        if progress_first {
            second.swap(2, 3);
            second.splice(
                3..3,
                [
                    json!({"step":"text","text":"Waiting for the launch result."}),
                    json!({"step":"await_steer","timeout_ms":30000}),
                ],
            );
        }
        second.insert(2, permission(RED, "early"));
        second.insert(0, event("task_notification", json!({"status":"stopped"})));
        steps.splice(5..5, second);
        let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
        let mut other = handshake(&lever.person);
        if progress_first {
            read_until(&mut peer, |v| {
                v["event"] == "text" && v["text"] == "Waiting for the launch result."
            });
            let live = resume(&mut other, &thread);
            assert_eq!(live["turns"][0]["requests"], json!([]), "{live}");
            steer(&mut other, &thread, "Continue the survey");
        }
        read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
        let saved = resume(&mut other, &thread);
        let turn = &saved["turns"][0];
        let requests = turn["requests"].as_array().unwrap();
        assert_eq!(requests.len(), usize::from(matching), "{turn}");
        if matching {
            assert_eq!(requests[0]["subagent"], turn["subagents"][4]["subagent"]);
            assert_eq!(requests[0]["state"], "waiting");
        }
    }
}

#[test]
fn native_controls_a_resumed_reader_can_ask_again_only_under_its_explicit_resume() {
    for resume in [true, false] {
        let dir = TempDir::new();
        let mut script = launch();
        let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
        let mut relaunch = relaunch(steps, resume);
        relaunch.insert(3, permission(RED, "returning-red"));
        relaunch.push(permission(BLUE, "returning-blue"));
        relaunch.insert(0, event("task_notification", json!({"status":"stopped"})));
        steps.splice(5..5, relaunch);
        let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
        read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
        let live = super::resume(&mut handshake(&lever.person), &thread);
        let turn = &live["turns"][0];
        let rows = turn["subagents"].as_array().unwrap();
        assert_eq!(rows.len(), 6, "{turn}");
        let requests = turn["requests"].as_array().unwrap();
        assert_eq!(requests.len(), if resume { 2 } else { 0 }, "{turn}");
        for (index, request) in requests.iter().enumerate() {
            let row = &rows[index + 4];
            assert_eq!(row["parent"], rows[3]["subagent"]);
            assert_eq!(request["subagent"], row["subagent"]);
            assert_eq!(request["state"], "waiting");
        }
    }
}

#[test]
fn native_controls_a_resumed_workflow_only_shows_readers_in_its_own_progress() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    steps[0]["message"]["message"]["content"][0]["input"]["resumeFromRunId"] = json!(RUN);
    steps[4] = event(
        "task_progress",
        json!({"workflow_progress":[
        {"type":"workflow_agent","agentId":BLUE,"label":"Check blue","state":"done",
            "cached":true,"resultPreview":"Previous answer."}]}),
    );
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "In progress.");
    let (_, folder) = files(&dir.0);
    let journal = folder.join("journal.jsonl");
    for (agent, label) in [
        ("a3000000000000003", "Abandoned reader"),
        (BLUE, "Check blue"),
        (RED, "Check red"),
    ] {
        append(&journal, &json!({"type":"started","agentId":agent,"label":label}));
    }
    append(
        &journal,
        &json!({"type":"result","agentId":BLUE,"result":"Previous answer in full."}),
    );
    let mut other = handshake(&lever.person);
    steer(&mut other, &thread, "Finish the survey");
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Survey" && v["state"] == "done"
    });
    let saved = resume(&mut other, &thread);
    let rows = saved["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[2]["messages"].as_array().unwrap().len(), 1, "{rows:?}");
    assert_eq!(rows[2]["messages"][0]["text"], "Previous answer in full.");
}

#[test]
fn native_controls_only_one_live_launcher_can_read_a_workflow_folder() {
    let dir = TempDir::new();
    let mut script = launch();
    let steps = script["rules"][0]["steps"].as_array_mut().unwrap();
    let mut other_start = steps[1].clone();
    other_start["message"]["task_id"] = json!("other");
    other_start["message"]["tool_use_id"] = json!("second");
    other_start["message"]["run_id"] = json!("other-run");
    other_start["message"]["workflow_name"] = json!("Index");
    let mut other_result = steps[2].clone();
    other_result["message"]["message"]["content"][0]["tool_use_id"] = json!("second");
    other_result["message"]["tool_use_result"]["taskId"] = json!("other");
    let other_tool = json!({"step":"session_event","message":{"type":"assistant","message":{"role":"assistant","content":[
        {"type":"tool_use","id":"second","name":"Workflow","input":{"script":"return 1"}}]}}});
    steps.remove(7);
    steps.splice(3..5, [other_tool, other_start, other_result]);
    steps.insert(
        steps.len() - 1,
        event(
            "task_notification",
            json!({"status":"completed","task_id":"other","tool_use_id":"second","run_id":"other-run"}),
        ),
    );
    let (lever, mut peer, thread, _) = own_turns::configured(&dir.0, &script, &[]);
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "In progress.");
    let (_, folder) = files(&dir.0);
    append(
        &folder.join("journal.jsonl"),
        &json!({"type":"started","agentId":RED,"label":"Unique reader"}),
    );
    let mut other = handshake(&lever.person);
    steer(&mut other, &thread, "Finish the survey");
    let mut finished = 0;
    read_until(&mut peer, |f| {
        if f["event"] == "subagent" && f["state"] == "done" && (f["title"] == "Survey" || f["title"] == "Index") {
            finished += 1;
        }
        finished == 2
    });
    let live = resume(&mut other, &thread);
    let rows = live["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[2]["parent"], rows[0]["subagent"]);
    assert_eq!(rows[2]["title"], "Unique reader");
}
