use super::asking::{FULL, by_person, receipt, request, with};
use super::copies::{project, repository, working};
use super::*;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

pub(super) fn alternatives(key: &str) -> Value {
    let work = ["Brief", "Detailed", "Illustrated"].map(|name| {
        with(
            "fake",
            &json!({"purpose":name,"brief":format!("Write a {name} ending."),"files":["text"]}),
        )
    });
    let mut group = request(key, &work);
    group["alternatives"] = json!(true);
    group["report"] = json!("group");
    group
}

fn start(git: bool) -> (Working, Value) {
    let mut pair = project(FULL);
    if git {
        repository(&pair.project);
        fs::write(pair.project.join("draft"), "untracked").unwrap();
    }
    let group = alternatives("endings");
    let call = tool(&pair, "main", "delegate", group);
    let given = receipt(&pair.response(&call));
    let mut work = working(pair);
    let mut folders = BTreeSet::new();
    let mut bases = BTreeSet::new();
    for member in given["tasks"].as_array().unwrap() {
        let copy = &member["copy"];
        let path = Path::new(copy["copy_path"].as_str().unwrap());
        let child = member["child"].as_str().unwrap();
        assert_eq!(fs::read(path.join("text")).unwrap(), b"original");
        if git {
            assert_eq!(fs::read(path.join("draft")).unwrap(), b"untracked");
            assert!(copy["alternative"]["start_revision"].is_string(), "{copy}");
        }
        folders.insert(copy["alternative"]["working_identity"].as_str().unwrap());
        bases.insert(copy["alternative"]["basis"].as_str().unwrap());
        let prompt = work.opens(child, 1, MODEL);
        assert!(prompt.contains("your own copy"), "{prompt}");
        assert_eq!(work.opened_in(child, 1), [path.to_str().unwrap()]);
    }
    assert_eq!((folders.len(), bases.len()), (3, 1));
    (work, given)
}

fn inspect(work: &mut Working, group: &Value) -> Value {
    work.all_compared();
    let query = json!({"op":"versions","thread":work.parent,"group":group["group"]});
    let result = by_person(&mut work.pair, &query);
    assert_eq!(result["reply"], "versions", "{result}");
    assert_eq!(result["versions"].as_array().unwrap().len(), 3);
    result
}

fn decision(review: &Value, positions: &[usize]) -> Value {
    let selected: Vec<_> = positions.iter().map(|&i| &review["versions"][i]["task"]).collect();
    json!({"op":"versions","thread":review["thread"],"group":review["group"],"review":review["review"],"selected":selected})
}

fn confirm(work: &mut Working, review: &Value) -> Value {
    let request = json!({"op":"remove-copies","confirmation":review["confirmation"]});
    by_person(&mut work.pair, &request)
}

#[test]
fn version_review_keeps_the_original_owner_after_a_nested_result_advances_the_assignment() {
    let (mut work, group) = start(false);
    let first = &group["tasks"][0];
    let child = first["child"].as_str().unwrap();
    let (helper, _) = work.child_of(child, "help", &super::asking::assign("fake"));
    work.finishes(&helper, 1);
    work.finishes(child, 1);
    assert!(work.prompt_in(child, 2).is_some());
    work.done(child, 2);
    let review = inspect(&mut work, &group);
    let row = &review["versions"][0];
    assert_eq!(row["child"]["turn"], 2, "{row}");
    assert_eq!(row["latest"]["turn"], 2, "{row}");
    assert_eq!(row["alternative"]["basis"], first["copy"]["alternative"]["basis"]);
    let saved = by_person(&mut work.pair, &decision(&review, &[0]));
    assert_eq!(saved["versions"][0]["alternative"]["chosen"]["turn"], 2, "{saved}");
}

#[test]
fn version_review_rejects_a_stopped_assignment_until_a_successful_later_revision() {
    let (mut work, group) = start(false);
    let child = group["tasks"][0]["child"].as_str().unwrap();
    let other = group["tasks"][1]["child"].as_str().unwrap();
    work.done(other, 1);
    let (helper, _) = work.child_of(child, "help", &super::asking::assign("fake"));
    let nested = work.row_of(child, &helper);
    work.finishes(child, 1);
    let stop = json!({"op":"stop-group","thread":child,"group":nested["group"]});
    assert_eq!(by_person(&mut work.pair, &stop)["reply"], "ok");
    work.stops(&helper, 1);
    work.rows_until(|w| w.task_of(child) == "stopped");
    let review = inspect(&mut work, &group);
    let row = &review["versions"][0];
    assert_eq!(row["assigned"], "stopped", "{row}");
    assert_eq!(row["latest"]["outcome"], "done", "{row}");
    assert!(row["blocked"].is_string(), "{row}");
    assert_eq!(by_person(&mut work.pair, &decision(&review, &[0, 1]))["reply"], "error");
    assert_eq!(inspect(&mut work, &group), review);
    let revise = json!({"op":"send","thread":child,"text":"Finish the work yourself."});
    let sent = person(&mut work.pair, &revise);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(work.prompt_in(child, 2).is_some());
    work.finishes(child, 2);
    let revised = inspect(&mut work, &group);
    assert_eq!(revised["versions"][0]["assigned"], "stopped");
    let saved = by_person(&mut work.pair, &decision(&revised, &[0, 1]));
    assert_eq!(saved["versions"][0]["alternative"]["chosen"]["turn"], 2, "{saved}");
    assert_eq!(saved["versions"][1]["alternative"]["chosen"]["turn"], 1, "{saved}");
}

#[test]
fn version_review_chooses_a_built_copy_and_rebuilding_does_not_stale_the_choice() {
    choose_after_build(true);
}

#[test]
fn version_recheck_ordinary_copies_can_be_chosen_after_building_and_rebuilding() {
    choose_after_build(false);
}

fn choose_after_build(git: bool) {
    let (mut work, group) = start(git);
    let first = &group["tasks"][0];
    let root = Path::new(first["copy"]["copy_path"].as_str().unwrap());
    let ignores = if git {
        "target/\nnode_modules/\ntext\n"
    } else {
        "text\n"
    };
    fs::write(root.join(".gitignore"), ignores).unwrap();
    fs::write(root.join("text"), "edited").unwrap();
    fs::create_dir_all(root.join("target/debug/deps")).unwrap();
    fs::write(root.join("target/debug/deps/app"), "build").unwrap();
    fs::hard_link(root.join("target/debug/deps/app"), root.join("target/debug/app")).unwrap();
    fs::create_dir_all(root.join("node_modules/.bin")).unwrap();
    std::os::unix::fs::symlink("../tools/check", root.join("node_modules/.bin/check")).unwrap();
    work.done(first["child"].as_str().unwrap(), 1);
    let review = inspect(&mut work, &group);
    assert!(review["versions"][0]["revision"].is_string(), "{review}");
    let saved = by_person(&mut work.pair, &decision(&review, &[0]));
    assert_eq!(saved["reply"], "versions", "{saved}");
    fs::write(root.join("target/debug/app"), "rebuilt").unwrap();
    assert_eq!(inspect(&mut work, &group), saved);
    let mut work = work.restart();
    assert_eq!(inspect(&mut work, &group)["versions"][0], saved["versions"][0]);
    fs::write(root.join("text"), "later").unwrap();
    let revised = inspect(&mut work, &group);
    assert_ne!(revised["versions"][0]["revision"], saved["versions"][0]["revision"]);
    assert_ne!(revised["review"], saved["review"]);
}

#[test]
fn three_alternatives_keep_their_own_edits_and_the_reviewed_choice_through_restart_and_discard() {
    let (mut work, group) = start(false);
    let member = |i: usize| &group["tasks"][i];
    let path = |i: usize| Path::new(member(i)["copy"]["copy_path"].as_str().unwrap()).join("text");
    let child = |i: usize| member(i)["child"].as_str().unwrap();
    for (i, text) in ["short", "long", "rough"].into_iter().enumerate() {
        fs::write(path(i), text).unwrap();
        if i != 2 {
            work.done(child(i), 1);
        }
    }
    let running = inspect(&mut work, &group);
    assert!(running["versions"][2]["blocked"].is_string(), "{running}");
    work.pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: child(2).into(),
        turn: 1,
        outcome: TurnOutcome::Failed(crowbar_lever::harness::Failure::new("Offline", None)),
    });
    work.rows_until(|w| w.task_of(child(2)) == "failed");
    let first = inspect(&mut work, &group);
    assert_eq!(first["versions"][2]["assigned"], "failed", "{first}");
    assert!(first["versions"][2]["error"].is_string(), "{first}");
    assert!(first["versions"][2]["blocked"].is_string(), "{first}");
    assert_eq!(by_person(&mut work.pair, &decision(&first, &[0, 2]))["reply"], "error");
    assert_eq!(inspect(&mut work, &group), first);
    let revise = json!({"op":"send","thread":child(1),"text":"Keep the final sentence."});
    let sent = person(&mut work.pair, &revise);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(
        work.prompt_in(child(1), 2)
            .unwrap()
            .contains("Keep the final sentence.")
    );
    fs::write(path(1), "revised").unwrap();
    work.finishes(child(1), 2);
    let stale = by_person(&mut work.pair, &decision(&first, &[1]));
    assert_eq!(stale["reply"], "error", "{stale}");
    let revised = inspect(&mut work, &group);
    let row = &revised["versions"][1];
    assert_eq!(row["child"]["turn"], 1);
    assert_eq!(row["latest"]["turn"], 2);
    assert_eq!(row["latest"]["outcome"], "done");
    assert!(row["latest"]["excerpt"].as_str().unwrap().contains("Answer 2"));
    assert_ne!(row["revision"], first["versions"][1]["revision"]);
    assert_eq!(
        row["alternative"]["basis"],
        first["versions"][1]["alternative"]["basis"]
    );
    let chosen = by_person(&mut work.pair, &decision(&revised, &[1]));
    assert_eq!(chosen["reply"], "versions", "{chosen}");
    let choice = &chosen["versions"][1]["alternative"]["chosen"];
    assert_eq!(choice["turn"], 2, "{chosen}");
    assert_eq!(choice["revision"], row["revision"]);
    assert_eq!(by_person(&mut work.pair, &decision(&revised, &[]))["reply"], "error");
    let before = work.pair.copies();
    let mut work = work.restart();
    assert_eq!(inspect(&mut work, &group), chosen);
    assert_eq!(work.pair.copies(), before);
    assert_eq!(fs::read(path(0)).unwrap(), b"short");
    assert_eq!(fs::read(path(1)).unwrap(), b"revised");
    assert_eq!(fs::read(path(2)).unwrap(), b"rough");
    assert_eq!(fs::read(work.pair.project.join("text")).unwrap(), b"original");
    let remove = json!({"op":"review-copies","type":"task","task":member(2)["task"]});
    let review = by_person(&mut work.pair, &remove);
    assert_eq!(review["discard"], false, "{review}");
    let unique = confirm(&mut work, &review);
    assert_eq!(unique["discard"], true, "{unique}");
    assert!(unique["copies"][0]["work"].to_string().contains("text"));
    assert_eq!(fs::read(path(2)).unwrap(), b"rough");
    let removed = confirm(&mut work, &unique);
    assert_eq!(removed["reply"], "copies-removed", "{removed}");
    assert!(!path(2).exists());
    let after = inspect(&mut work, &group);
    assert_eq!(after["versions"][2]["assigned"], "failed");
    assert_eq!(after["versions"][2]["copy"]["copy_removed"], true);
    assert_eq!(after["versions"][1]["alternative"]["chosen"], *choice);
    assert_eq!(fs::read(path(0)).unwrap(), b"short");
    assert_eq!(fs::read(path(1)).unwrap(), b"revised");
    assert_eq!(fs::read(work.pair.project.join("text")).unwrap(), b"original");
}

fn assert_unsent(pair: &mut Pair) {
    pair.nothing_left();
    assert_eq!(pair.count("task_groups"), 0);
    assert_eq!(pair.count("tasks"), 0);
    assert_eq!(pair.count("threads"), 2);
    assert!(
        !pair
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"original");
}

#[test]
fn competing_versions_never_fall_back_to_the_project_or_start_a_partial_group() {
    let mut pair = project(FULL);
    for (index, fields) in [
        json!({"workspace":{"type":"root"}}),
        json!({"continue_child":"earlier"}),
        json!({"access":"read-only"}),
        json!({"after":[1]}),
        json!({"instance":"missing"}),
        json!({"workspace":{"type":"copy","exclude":["text"]}}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut args = alternatives(&format!("refuse-{index}"));
        args["assignments"][1] = with("fake", &fields);
        let reply = pair.response(&tool(&pair, "main", "delegate", args));
        assert_eq!(reply["ok"], false, "{fields}: {reply}");
        assert_unsent(&mut pair);
    }
    repository(&pair.project);
    let mut args = alternatives("missing-base");
    args["assignments"][2]["workspace"] = json!({"type":"copy","compare_with":"0".repeat(40)});
    let reply = pair.response(&tool(&pair, "main", "delegate", args));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_unsent(&mut pair);
}

#[test]
fn one_decision_covers_only_the_proposed_copies_and_the_same_key_cannot_become_ordinary_work() {
    let mut pair = project("ask-first");
    let mut args = alternatives("ask");
    args["assignments"].as_array_mut().unwrap().truncate(2);
    let call = tool(&pair, "main", "delegate", args.clone());
    let card = asked(&mut pair, &call);
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains("same starting files"), "{detail}");
    assert_eq!(detail.matches("Works in its own copy").count(), 2, "{detail}");
    assert!(!card.to_string().contains("Allow in the project folder"));
    assert_eq!(pair.answer(&card, "no")["reply"], "ok");
    assert_eq!(pair.next()["ok"], false);
    assert_unsent(&mut pair);
    args["key"] = json!("allowed");
    let call = tool(&pair, "main", "delegate", args.clone());
    let card = asked(&mut pair, &call);
    assert!(pair.copies().is_empty());
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    let given = receipt(&pair.next());
    assert_eq!(given["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(pair.copies().len(), 2);
    assert_eq!(receipt(&pair.response(&call))["group"], given["group"]);
    args["alternatives"] = json!(false);
    let changed = tool(&pair, "main", "delegate", args);
    assert_eq!(pair.response(&changed)["ok"], false);
    assert_eq!((pair.count("tasks"), pair.copies().len()), (2, 2));
}

#[test]
fn a_git_combination_is_bound_to_the_reviewed_files_and_invalidates_an_earlier_removal() {
    let (mut work, group) = start(true);
    let tasks = &group["tasks"];
    let path = |i: usize| Path::new(tasks[i]["copy"]["copy_path"].as_str().unwrap()).join("text");
    for i in 0..3 {
        fs::write(path(i), format!("ending {i}")).unwrap();
        work.done(tasks[i]["child"].as_str().unwrap(), 1);
    }
    let review = inspect(&mut work, &group);
    let save = decision(&review, &[0, 2]);
    let mut wrong = save.clone();
    wrong["thread"] = tasks[1]["child"].clone();
    let mut foreign = save.clone();
    foreign["selected"][1] = json!("foreign");
    let mut missing = save.clone();
    missing["review"] = Value::Null;
    for request in [wrong, foreign, missing, decision(&review, &[0, 0])] {
        let refused = by_person(&mut work.pair, &request);
        assert_eq!(refused["reply"], "error", "{refused}");
    }
    for is_person in [false, true] {
        let pair = &mut work.pair;
        let refused = pair
            .service
            .handle_thread_request(PERSON, is_person, &work.parent, &save, &mut pair.log);
        let reply = refused.reply.unwrap();
        assert_eq!(reply["reply"], "error", "{reply}");
        assert_eq!(reply["code"], "unauthorized", "{reply}");
    }
    assert_eq!(inspect(&mut work, &group), review);
    let remove = json!({"op":"review-copies","type":"task","task":tasks[0]["task"]});
    let old = by_person(&mut work.pair, &remove);
    let unique = confirm(&mut work, &old);
    assert_eq!(unique["discard"], true, "{unique}");
    work.pair
        .db
        .execute_batch(
            "CREATE TRIGGER full BEFORE UPDATE OF copy ON tasks WHEN NEW.position=1
         BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let failed = by_person(&mut work.pair, &save);
    assert_eq!(failed["reply"], "error", "{failed}");
    assert!(failed["message"].as_str().unwrap().contains("save your choice"));
    work.pair.db.execute_batch("DROP TRIGGER full").unwrap();
    assert_eq!(inspect(&mut work, &group), review);
    let saved = by_person(&mut work.pair, &save);
    assert_eq!(saved["reply"], "versions", "{saved}");
    assert_eq!(confirm(&mut work, &unique)["reply"], "error");
    for i in 0..3 {
        let row = &saved["versions"][i];
        assert_eq!(row["alternative"]["chosen"].is_object(), i != 1, "{saved}");
        assert_eq!(row["alternative"]["decision"], 1);
        assert_eq!(
            row["alternative"]["basis"],
            review["versions"][i]["alternative"]["basis"]
        );
        assert_eq!(fs::read_to_string(path(i)).unwrap(), format!("ending {i}"));
    }
    fs::write(path(0), "editing!").unwrap();
    let stale = by_person(&mut work.pair, &decision(&saved, &[1]));
    assert_eq!(stale["reply"], "error", "{stale}");
    let edited = inspect(&mut work, &group);
    assert_ne!(edited["versions"][0]["revision"], saved["versions"][0]["revision"]);
    for i in 0..3 {
        assert_eq!(
            edited["versions"][i]["alternative"],
            saved["versions"][i]["alternative"]
        );
    }
    let cleared = by_person(&mut work.pair, &decision(&edited, &[]));
    assert_eq!(cleared["reply"], "versions", "{cleared}");
    for row in cleared["versions"].as_array().unwrap() {
        assert!(row["alternative"].get("chosen").is_none());
        assert_eq!(row["alternative"]["decision"], 2);
    }
    assert_eq!(work.pair.copies().len(), 3);
    assert_eq!(fs::read(path(0)).unwrap(), b"editing!");
    assert_eq!(fs::read(work.pair.project.join("text")).unwrap(), b"original");
    assert_eq!(fs::read(work.pair.project.join("draft")).unwrap(), b"untracked");
}

#[test]
fn a_failed_retry_after_an_interruption_needs_another_pass_even_when_the_copy_is_idle() {
    let (mut work, group) = start(false);
    let child = group["tasks"][2]["child"].as_str().unwrap();
    for n in [0, 1] {
        work.done(group["tasks"][n]["child"].as_str().unwrap(), 1);
    }
    let mut work = work.restart();
    let parent = work.parent.clone();
    let resume = json!({"op":"send","thread":parent,"text":"Try the last ending again."});
    assert_eq!(person(&mut work.pair, &resume)["reply"], "sent");
    super::groups::open_on(&mut work, &parent, "main", FULL, MODEL);
    assert!(work.prompt_in(&parent, 2).is_some());
    let again = request("retry", &[with("fake", &json!({"continue_child":child}))]);
    let given = receipt(&work.calls_tool(&parent, "delegate", again));
    assert_eq!(given["tasks"][0]["child"], child);
    work.opens(child, 2, MODEL);
    let live = inspect(&mut work, &group);
    assert!(live["versions"][2]["blocked"].as_str().unwrap().contains("in use"));
    work.pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: child.into(),
        turn: 2,
        outcome: TurnOutcome::Failed(crowbar_lever::harness::Failure::new("Offline", None)),
    });
    work.rows_until(|w| w.task_of(child) == "failed");
    let failed = inspect(&mut work, &group);
    let row = &failed["versions"][2];
    assert_eq!(row["assigned"], "interrupted", "{row}");
    assert_eq!(row["latest"]["outcome"], "failed", "{row}");
    assert_eq!(by_person(&mut work.pair, &decision(&failed, &[2]))["reply"], "error");
    assert!(row["blocked"].as_str().unwrap().contains("another pass"), "{row}");
}

#[test]
fn version_recheck_a_revised_interrupted_copy_can_be_chosen_while_removal_stays_blocked() {
    for continued in [false, true] {
        revise_after_interruption(continued);
    }
}

fn revise_after_interruption(continued: bool) {
    let (mut work, group) = start(false);
    for n in [0, 1] {
        work.done(group["tasks"][n]["child"].as_str().unwrap(), 1);
    }
    let last = &group["tasks"][2];
    let child = last["child"].as_str().unwrap();
    let path = Path::new(last["copy"]["copy_path"].as_str().unwrap()).join("text");
    let (held_group, assigned, turn) = if continued {
        work.done(child, 1);
        let parent = work.parent.clone();
        let again = request("later", &[with("fake", &json!({"continue_child":child}))]);
        let given = receipt(&work.calls_tool(&parent, "delegate", again));
        assert_eq!(given["tasks"][0]["child"], child);
        assert_eq!(given["tasks"][0]["copy"]["copy_id"], last["copy"]["copy_id"]);
        work.opens(child, 2, MODEL);
        (given["group"].clone(), "done", 3)
    } else {
        (group["group"].clone(), "interrupted", 2)
    };
    fs::write(&path, "unfinished").unwrap();
    let mut work = work.restart();
    let held = inspect(&mut work, &group);
    assert_eq!(held["versions"][2]["assigned"], assigned, "{held}");
    assert!(held["versions"][2]["blocked"].is_string(), "{held}");
    assert_eq!(by_person(&mut work.pair, &decision(&held, &[2]))["reply"], "error");
    let revise = json!({"op":"send","thread":child,"text":"Finish the ending."});
    let sent = person(&mut work.pair, &revise);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(work.opens(child, turn, MODEL).contains("Finish the ending."));
    let busy = inspect(&mut work, &group);
    assert!(busy["versions"][2]["blocked"].is_string(), "{busy}");
    assert_eq!(by_person(&mut work.pair, &decision(&busy, &[2]))["reply"], "error");
    fs::write(&path, "finished").unwrap();
    work.finishes(child, turn);
    work.compared(child, turn);
    let checked = inspect(&mut work, &group);
    let row = &checked["versions"][2];
    assert_eq!(row["assigned"], assigned, "{row}");
    assert_eq!(row["latest"]["turn"], turn, "{row}");
    assert_eq!(row["latest"]["outcome"], "done", "{row}");
    assert!(row["revision"].is_string(), "{row}");
    assert!(
        held["versions"][2]["blocked"]
            .as_str()
            .unwrap()
            .contains("another pass"),
        "{held}"
    );
    for (start, finish) in [
        (
            "INSERT INTO queued(id,thread_id,turn_number,text,state,created_at)
             VALUES ('q-version',?1,?2,'Read again','confirming',1)",
            "DELETE FROM queued WHERE id='q-version'",
        ),
        (
            "INSERT INTO acts(id,thread_id,turn_number,harness_call_id,kind,title,state,seq)
             VALUES ('a-version',?1,?2,'test-build','command','Build','background',1)",
            "DELETE FROM acts WHERE id='a-version'",
        ),
    ] {
        work.pair.db.execute(start, (child, turn as i64)).unwrap();
        let active = inspect(&mut work, &group);
        assert!(active["versions"][2]["blocked"].is_string(), "{active}");
        assert_eq!(by_person(&mut work.pair, &decision(&active, &[2]))["reply"], "error");
        work.pair.db.execute(finish, []).unwrap();
    }
    assert_eq!(inspect(&mut work, &group), checked);
    assert_eq!(by_person(&mut work.pair, &decision(&held, &[2]))["reply"], "error");
    let saved = by_person(&mut work.pair, &decision(&checked, &[0, 2]));
    assert_eq!(saved["versions"][2]["alternative"]["chosen"]["turn"], turn, "{saved}");
    let delivery = work.text(
        "SELECT delivery FROM task_groups WHERE id=?1",
        held_group.as_str().unwrap(),
    );
    assert_eq!(delivery, "held");
    let removal = json!({"op":"review-copies","type":"task","task":last["task"]});
    let refused = by_person(&mut work.pair, &removal);
    assert_eq!(refused["reply"], "error", "{refused}");
    assert!(refused.get("confirmation").is_none());
    assert_eq!(fs::read(path).unwrap(), b"finished");
    assert_eq!(inspect(&mut work, &group), saved);
}

#[test]
fn version_recheck_losing_the_starting_paths_prevents_a_new_choice_and_keeps_the_last_one() {
    let (mut work, group) = start(false);
    for task in group["tasks"].as_array().unwrap() {
        work.done(task["child"].as_str().unwrap(), 1);
    }
    let review = inspect(&mut work, &group);
    let saved = by_person(&mut work.pair, &decision(&review, &[0]));
    assert_eq!(saved["reply"], "versions", "{saved}");
    let id = group["group"].as_str().unwrap();
    let task = group["tasks"][0]["task"].as_str().unwrap();
    let copy = "SELECT copy FROM tasks WHERE id=?1";
    let before = work.text(copy, task);
    let query = json!({"op":"versions","thread":work.parent,"group":id});
    for loss in [
        "UPDATE task_version_paths SET paths=zeroblob(length(paths)) WHERE group_id=?1",
        "DELETE FROM task_version_paths WHERE group_id=?1",
    ] {
        assert_eq!(work.pair.db.execute(loss, [id]).unwrap(), 1);
        assert_eq!(by_person(&mut work.pair, &query)["reply"], "error");
        assert_eq!(by_person(&mut work.pair, &decision(&saved, &[1]))["reply"], "error");
        assert_eq!(work.text(copy, task), before);
    }
}

#[test]
fn disconnecting_during_a_save_and_restarting_during_a_turn_keep_the_last_completed_decision() {
    let (mut work, group) = start(false);
    let child = |i: usize| group["tasks"][i]["child"].as_str().unwrap();
    let unfinished = Path::new(group["tasks"][2]["copy"]["copy_path"].as_str().unwrap()).join("text");
    fs::write(&unfinished, "unfinished").unwrap();
    work.done(child(0), 1);
    work.done(child(1), 1);
    let review = inspect(&mut work, &group);
    let saved = by_person(&mut work.pair, &decision(&review, &[0]));
    assert_eq!(saved["reply"], "versions", "{saved}");
    let pair = &mut work.pair;
    let idle = pair.service.wait_poll_fds().len();
    let pending = pair
        .service
        .handle_request(PERSON, true, false, &decision(&saved, &[1]), &mut pair.log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    pair.service.on_peer_gone(PERSON);
    pair.until("the disconnected check ends", |pair| {
        pair.service.wait_poll_fds().len() <= idle
    });
    assert_eq!(inspect(&mut work, &group), saved);
    let before = work.pair.copies();
    let mut work = work.restart();
    let interrupted = inspect(&mut work, &group);
    let versions = &interrupted["versions"];
    assert_eq!(versions[2]["assigned"], "interrupted", "{interrupted}");
    assert!(versions[2]["error"].as_str().unwrap().contains("interrupted"));
    assert!(versions[2]["blocked"].is_string(), "{interrupted}");
    assert_eq!(
        by_person(&mut work.pair, &decision(&interrupted, &[2]))["reply"],
        "error"
    );
    assert_eq!(versions[0]["alternative"], saved["versions"][0]["alternative"]);
    assert_eq!(versions[1]["alternative"], saved["versions"][1]["alternative"]);
    assert_eq!(work.pair.copies(), before);
    assert_eq!(fs::read(&unfinished).unwrap(), b"unfinished");
    assert!(
        !work
            .pair
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn promotion_closes_the_old_comparison_to_later_independent_turns() {
    let (mut work, group) = start(false);
    let first = group["tasks"][0]["child"].as_str().unwrap();
    work.done(first, 1);
    let review = inspect(&mut work, &group);
    work.child = first.to_owned();
    assert_eq!(work.promote()["reply"], "ok");
    let revise = json!({"op":"send","thread":first,"text":"Separate request"});
    assert_eq!(person(&mut work.pair, &revise)["reply"], "sent");
    assert!(work.prompt_in(first, 2).is_some());
    work.finishes(first, 2);
    let later = inspect(&mut work, &group);
    let row = &later["versions"][0];
    assert!(row["blocked"].as_str().unwrap().contains("independent"), "{row}");
    assert!(row.get("latest").is_none() && row.get("revision").is_none(), "{row}");
    assert!(!later.to_string().contains("Answer 2"));
    for view in [&review, &later] {
        assert_eq!(by_person(&mut work.pair, &decision(view, &[0]))["reply"], "error");
    }
    assert_eq!(work.pair.copies().len(), 3);
}
