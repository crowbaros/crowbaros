use super::asking::{FULL, receipt, request};
use super::copies::{copying, project, working};
use super::*;
use std::fs;
use std::path::Path;

const REMOVE: &str = "remove_task_copies";

fn finished() -> (Working, String, String, String) {
    let mut working = working(project(FULL));
    let parent = working.parent.clone();
    let (child, _) = working.child_of(&parent, "draft", &copying(&json!({})));
    let task = working.text("SELECT id FROM tasks WHERE child_thread=?1", &child);
    let (_, path) = working.copy_of(&child);
    working.done(&child, 1);
    working.child.clone_from(&child);
    (working, child, task, path)
}

#[test]
fn a_removed_copy_can_be_read_but_its_reviewer_cannot_be_selected_again() {
    let mut working = working(project(FULL));
    let parent = working.parent.clone();
    let mut assignment = copying(&json!({}));
    assignment["role"] = json!("reviewer");
    let (child, _) = working.child_of(&parent, "review", &assignment);
    working.done(&child, 1);
    let pair = &mut working.pair;
    let query = json!({"op":"delegate-targets","thread":parent});
    let choices = person(pair, &query);
    let member = &choices["saved"]["members"][0];
    assert_eq!(member["child"], child, "{member}");
    let call = tool(pair, "main", REMOVE, json!({"task":member["task"]}));
    let card = pair.request(&call);
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    let removed = pair.next();
    assert_eq!(removed["ok"], true, "{removed}");
    let history = person(pair, &json!({"op":"resume","thread":child}));
    assert_eq!(history["copy_removed"], true, "{history}");
    let choices = person(pair, &query);
    let pick = json!({"kind":"saved","choice":{"members":[{
        "role":"reviewer","target":member["target"],"access":member["access"],"mode":member["mode"],"continue_child":child
    }]}});
    let request = json!({"op":"send","thread":parent,"text":"Check again.","delegate":pick});
    let sent = pair
        .service
        .handle_request(PERSON, true, false, &request, &mut pair.log)
        .reply
        .unwrap_or_else(|| {
            catalog::project_replies(&mut pair.service, &mut pair.log, 1)
                .remove(0)
                .message
        });
    assert_eq!(
        (&choices["saved"]["members"], &sent["code"]),
        (&Value::Null, &json!("refused")),
        "{sent}"
    );
}

#[test]
fn even_full_access_needs_the_person_twice_for_unique_work_and_the_thread_remains_readable() {
    let (mut working, child, task, path) = finished();
    let pair = &mut working.pair;
    let notes = Path::new(&path).join("notes");
    fs::write(&notes, "keep").unwrap();
    let call = tool(pair, "main", REMOVE, json!({"task":task}));
    let first = pair.request(&call);
    assert_eq!(first["title"], "Remove this copy?", "{first}");
    assert!(first["detail"].as_str().unwrap().contains(&child));
    assert_eq!(pair.answer(&first, "no")["reply"], "ok");
    assert_eq!(pair.next()["ok"], false);
    for answer in ["no", "once"] {
        let first = pair.request(&call);
        let ask = json!({"op":"answer","thread":pair.caller,"request":first["request"],"answer":"once"});
        let result = pair.service.handle_request(PERSON, true, false, &ask, &mut pair.log);
        let second = result
            .broadcasts
            .into_iter()
            .map(|message| message.message)
            .find(|event| event["event"] == "request" && event["request"] != first["request"])
            .expect("a separate decision about unique work");
        assert_eq!(second["title"], "Discard the unique work too?");
        assert!(second["detail"].as_str().unwrap().contains("notes"));
        assert_eq!(fs::read(&notes).unwrap(), b"keep");
        assert_eq!(pair.answer(&second, answer)["reply"], "ok");
        let response = pair.next();
        assert_eq!(response["ok"], answer == "once", "{response}");
        assert_eq!(notes.exists(), answer == "no");
    }
    let history = person(pair, &json!({"op":"resume","thread":child}));
    assert_eq!(history["reply"], "resumed", "{history}");
    assert_eq!(history["copy_removed"], true, "{history}");
    assert_eq!(history["turns"][0]["answer"], format!("Answer 1 of {child}."));
    let denied = person(pair, &json!({"op":"send","thread":child,"text":"continue"}));
    assert_eq!(denied["message"], crowbar_protocol::lever::COPY_REMOVED, "{denied}");
    let tasks = person(pair, &json!({"op":"tasks","thread":pair.caller}));
    assert!(tasks.to_string().contains("copy_removed"), "{tasks}");
}

#[test]
fn only_a_finished_group_can_go_and_the_tool_accepts_no_paths_or_unrelated_threads() {
    let mut working = working(project(FULL));
    let pair = &mut working.pair;
    let assignments = [copying(&json!({})), copying(&json!({}))];
    let call = tool(pair, "main", "delegate", request("team", &assignments));
    let group = receipt(&pair.response(&call));
    let args = json!({"group":group["group"]});
    let first = group["tasks"][0]["child"].as_str().unwrap();
    let second = group["tasks"][1]["child"].as_str().unwrap();
    working.opens(first, 1, MODEL);
    working.opens(second, 1, MODEL);
    working.done(first, 1);
    let pair = &mut working.pair;
    let remove = tool(pair, "main", REMOVE, args);
    let blocked = pair.response(&remove);
    assert_eq!(blocked["ok"], false, "{blocked}");
    assert!(blocked["text"].as_str().unwrap().contains("turn"), "{blocked}");
    assert_eq!(pair.copies().len(), 2);
    working.done(second, 1);
    let pair = &mut working.pair;
    for bad in [
        json!({}),
        json!({"task":"unknown"}),
        json!({"group":"unknown"}),
        json!({"group":group["group"],"confirmed":true}),
        json!({"task":group["tasks"][0]["task"],"group":group["group"]}),
        json!({"path":pair.project}),
        json!({"thread":first}),
        json!({"group":null}),
    ] {
        let rejected = pair.response(&tool(pair, "main", REMOVE, bad));
        assert_eq!(rejected["ok"], false, "{rejected}");
    }
    let ask = pair.request(&remove);
    assert_eq!(ask["title"], "Remove these copies?", "{ask}");
    assert_eq!(pair.copies().len(), 2);
    assert_eq!(pair.answer(&ask, "once")["reply"], "ok");
    let reply = pair.next();
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(pair.copies().is_empty());
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"original");
}

#[test]
fn an_automatic_report_cannot_ask_to_remove_the_task_it_reports_on() {
    let (mut working, _, task, path) = finished();
    let parent = working.parent.clone();
    working.end(&parent, 1);
    offer_high(&working.pair, "main");
    assert!(working.prompt_in(&parent, 2).is_some());
    assert_eq!(
        working.text("SELECT origin FROM turns WHERE thread_id=?1 AND turn_number=2", &parent),
        "task-result"
    );
    let pair = &mut working.pair;
    let rejected = pair.response(&tool(pair, "main", REMOVE, json!({"task":task})));
    assert_eq!(rejected["ok"], false, "{rejected}");
    assert!(rejected["text"].as_str().unwrap().contains("person"), "{rejected}");
    assert!(Path::new(&path).is_dir());
}

#[test]
fn a_second_call_on_the_same_bridge_cannot_replace_a_pending_confirmation() {
    let (mut working, _, task, path) = finished();
    let pair = &mut working.pair;
    let call = tool(pair, "main", REMOVE, json!({"task":task}));
    let first = pair.request(&call);
    let rejected = pair.response(&call);
    assert_eq!(rejected["ok"], false, "{rejected}");
    assert_eq!(pair.answer(&first, "no")["reply"], "ok");
    assert_eq!(pair.next()["ok"], false);
    assert!(Path::new(&path).is_dir());
}

#[test]
fn an_independent_child_keeps_its_copy_when_the_giver_asks_for_it() {
    let (mut working, _, task, path) = finished();
    let promoted = working.promote();
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    let pair = &mut working.pair;
    let reply = pair.response(&tool(pair, "main", REMOVE, json!({"task":task})));
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(Path::new(&path).is_dir());
}
