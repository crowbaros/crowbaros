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
