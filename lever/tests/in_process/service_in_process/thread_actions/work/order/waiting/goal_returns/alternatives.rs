mod applying;
mod ownership;

use super::super::super::super::{copies::repository, integration::report_text, versions::alternatives};
use super::*;
use std::fs;
use std::path::Path;

const ORIGINAL: &str = "One\nTwo\nThree\nFour\nFive\n";
const FIRST: &str = "Start\nTwo\nThree\nFour\nFive\n";
const SECOND: &str = "One\nTwo\nMiddle\nFour\nFive\n";

struct Versions {
    work: Working,
    thread: String,
    project: String,
    goal: String,
    group: Value,
}

impl Versions {
    fn returned(git: bool) -> Self {
        let (mut work, thread) = linked(&MemoryKeyring::unlocked());
        let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
        let goal = work.text("SELECT goal FROM goal_turns WHERE thread=?1 AND turn=2", &thread);
        fs::write(work.pair.project.join("text"), ORIGINAL).unwrap();
        if git {
            repository(&work.pair.project);
        }
        let mut request = alternatives("endings");
        if !git {
            request["assignments"].as_array_mut().unwrap().pop();
        }
        let group = receipt(&work.calls_tool(&thread, "delegate", request));
        work.finishes(&thread, 2);
        let tasks = group["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), if git { 3 } else { 2 });
        for (task, text) in tasks.iter().zip([FIRST, SECOND, "Keep this unique ending."]) {
            let child = task["child"].as_str().unwrap();
            let folder = Path::new(task["copy"]["copy_path"].as_str().unwrap());
            assert_eq!(fs::read_to_string(folder.join("text")).unwrap(), ORIGINAL);
            assert_eq!(
                task["copy"]["alternative"]["basis"],
                tasks[0]["copy"]["alternative"]["basis"]
            );
            assert!(work.opens(child, 1, MODEL).contains("your own copy"));
            report_text(&mut work, child, 1, folder, text);
        }
        let prompt = work.prompt_in(&thread, 3).unwrap();
        assert!(prompt.contains("Choosing saves a preference only"), "{prompt}");
        assert!(prompt.contains("Compare versions from the goal"), "{prompt}");
        for task in tasks {
            assert!(prompt.contains(task["task"].as_str().unwrap()), "{prompt}");
        }
        done_once(&mut work, &thread);
        Self {
            work,
            thread,
            project,
            goal,
            group,
        }
    }

    fn copies(&self) -> Value {
        json!([
            self.group["tasks"][0]["copy"]["copy_id"],
            self.group["tasks"][1]["copy"]["copy_id"]
        ])
    }

    fn review(&mut self) -> Value {
        self.work.all_compared();
        let request = json!({"op":"versions","thread":self.thread,"group":self.group["group"]});
        let answer = by_person(&mut self.work.pair, &request);
        assert_eq!(answer["reply"], "versions", "{answer}");
        answer
    }

    fn choose(&mut self, review: &Value, selected: &[usize]) -> Value {
        let tasks: Vec<_> = selected.iter().map(|&i| &self.group["tasks"][i]["task"]).collect();
        let save = json!({"op":"versions","thread":self.thread,"group":self.group["group"],
            "review":review["review"],"selected":tasks});
        person(&mut self.work.pair, &save)
    }

    fn saved(&mut self) -> Value {
        let review = self.review();
        let saved = self.choose(&review, &[0, 1]);
        assert_eq!(saved["reply"], "versions", "{saved}");
        saved
    }

    fn integrate(&mut self, revision: u64, action: Value) -> Value {
        let request = json!({"op":"integrate-copies","project":self.project,
            "goal":{"goal":self.goal,"expected_revision":revision},"action":action});
        by_person(&mut self.work.pair, &request)
    }

    fn compare(&mut self, revision: u64) -> Value {
        self.integrate(revision, json!({"type":"compare","copies":self.copies()}))
    }

    fn preview(&mut self, revision: u64) -> (Value, Value) {
        let comparison = self.compare(revision);
        assert_eq!(comparison["type"], "compared", "{comparison}");
        let selected = json!([comparison["changes"][0]["id"], comparison["changes"][1]["id"]]);
        let preview = self.integrate(
            revision,
            json!({"type":"preview","copies":self.copies(),"selected":selected}),
        );
        assert!(preview["digest"].is_string(), "{preview}");
        (selected, preview)
    }

    fn correct(&mut self) {
        let request = json!({"op":"change-goal","version":1,"project":self.project,"thread":self.thread,
            "key":format!("{:032x}",2),"change":{"kind":"correct","goal":self.goal,
                "expected_revision":1,"text":"Keep the last sentence.","stop_when":"Wait before sharing"}});
        let reply = by_person(&mut self.work.pair, &request);
        assert_eq!(reply["goal"]["revision"], 2, "{reply}");
    }

    fn original(&self) {
        assert_eq!(
            fs::read_to_string(self.work.pair.project.join("text")).unwrap(),
            ORIGINAL
        );
        assert_eq!(self.work.pair.count("goal_integrations"), 0);
    }
}

#[test]
fn goal_alternatives_an_earlier_review_cannot_choose_after_a_correction() {
    let mut versions = Versions::returned(false);
    let review = versions.review();
    versions.correct();
    let stale = versions.choose(&review, &[1]);
    assert_eq!(stale["reply"], "error", "{stale}");
    versions.original();
}

#[test]
fn goal_alternatives_a_correction_needs_a_fresh_choice_even_with_the_new_goal_number() {
    let mut versions = Versions::returned(true);
    versions.saved();
    versions.correct();
    let stale = versions.compare(2);
    assert_eq!(stale["reply"], "error", "{stale}");
    versions.original();
}

#[test]
fn goal_alternatives_a_changed_copy_after_restart_needs_review() {
    let mut versions = Versions::returned(false);
    versions.saved();
    let path = Path::new(versions.group["tasks"][1]["copy"]["copy_path"].as_str().unwrap()).join("note");
    fs::write(&path, "A separate change.").unwrap();
    versions.work = versions.work.restart();
    let stale = versions.compare(1);
    assert_eq!(stale["reply"], "error", "{stale}");
    assert_eq!(fs::read_to_string(path).unwrap(), "A separate change.");
    versions.original();
}

#[test]
fn goal_alternatives_a_failed_revision_cannot_choose_its_sibling_or_erase_either_copy() {
    let mut versions = Versions::returned(false);
    let saved = versions.saved();
    let thread = versions.group["tasks"][0]["child"].as_str().unwrap().to_owned();
    let path = |i: usize| Path::new(saved["versions"][i]["copy"]["copy_path"].as_str().unwrap()).join("text");
    let sent = person(
        &mut versions.work.pair,
        &json!({"op":"send","thread":thread,"text":"Try a different first sentence."}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    assert!(versions.work.prompt_in(&thread, 2).is_some());
    fs::write(path(0), "Only in this unfinished version.").unwrap();
    assert_eq!(versions.compare(1)["reply"], "error");
    versions.work.pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Failed(crowbar_lever::harness::Failure::new("Offline", None)),
    });
    versions.work.rows_until(|work| work.turn_state(&thread, 2) == "failed");
    let failed = versions.review();
    let first = &failed["versions"][0];
    assert_eq!(first["latest"]["outcome"], "failed", "{first}");
    assert!(first["blocked"].is_string());
    assert_eq!(first["alternative"], saved["versions"][0]["alternative"]);
    assert_eq!(failed["versions"][1], saved["versions"][1]);
    assert_eq!(versions.choose(&failed, &[0, 1])["reply"], "error");
    assert_eq!(versions.compare(1)["reply"], "error");
    let second = versions.copies()[1].clone();
    assert_eq!(
        versions.integrate(1, json!({"type":"compare","copies":[second]}))["reply"],
        "error"
    );
    assert_eq!(versions.review(), failed);
    assert_eq!(fs::read_to_string(path(0)).unwrap(), "Only in this unfinished version.");
    assert_eq!(fs::read_to_string(path(1)).unwrap(), SECOND);
    versions.original();
}

#[test]
fn goal_alternatives_changing_the_choice_invalidates_an_existing_preview() {
    let mut versions = Versions::returned(true);
    let saved = versions.saved();
    let (selected, preview) = versions.preview(1);
    let cleared = versions.choose(&saved, &[]);
    assert_eq!(cleared["reply"], "versions", "{cleared}");
    versions.saved();
    let apply = versions.integrate(
        1,
        json!({"type":"apply","copies":versions.copies(),
        "selected":selected,"preview":preview["digest"]}),
    );
    assert_eq!(apply["reply"], "error", "{apply}");
    versions.original();
}

#[test]
fn goal_alternatives_only_the_reviewed_pair_reaches_the_project_and_its_check() {
    let mut versions = Versions::returned(true);
    let tasks = versions.group["tasks"].clone();
    let path = |i: usize| Path::new(tasks[i]["copy"]["copy_path"].as_str().unwrap()).join("text");
    let child = &tasks[1]["child"];
    let before = versions.review();
    let sent = person(
        &mut versions.work.pair,
        &json!({"op":"send","thread":child,"text":"Revise just the middle."}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    let child = child.as_str().unwrap();
    assert!(
        versions
            .work
            .prompt_in(child, 2)
            .unwrap()
            .contains("Revise just the middle.")
    );
    fs::write(path(1), "One\nTwo\nRevised\nFour\nFive\n").unwrap();
    versions.work.finishes(child, 2);
    assert_eq!(versions.choose(&before, &[0, 1])["reply"], "error");
    let original_choice = versions.saved();
    assert_eq!(original_choice["versions"][1]["alternative"]["chosen"]["turn"], 2);
    versions.original();
    versions.correct();
    let review = versions.review();
    assert_eq!(review["goal"]["goal"], versions.goal);
    assert_eq!(review["goal"]["revision"], 1);
    assert_eq!(review["goal"]["current_revision"], 2);
    assert_eq!(review["goal"]["stop_when"], "Wait before sharing");
    assert_eq!(review["versions"][1]["alternative"]["chosen"]["goal_revision"], 1);
    let saved = versions.saved();
    versions.work = versions.work.restart();
    assert_eq!(versions.review(), saved);
    for i in 0..2 {
        let chosen = &saved["versions"][i]["alternative"]["chosen"];
        assert_eq!(chosen["goal_revision"], 2);
        assert_eq!(chosen["revision"], saved["versions"][i]["revision"]);
    }
    let changed = json!([tasks[0]["copy"]["copy_id"], tasks[2]["copy"]["copy_id"]]);
    let wrong = versions.integrate(2, json!({"type":"compare","copies":changed}));
    assert_eq!(wrong["reply"], "error", "{wrong}");
    let missing = versions.integrate(2, json!({"type":"compare","copies":[versions.copies()[0]]}));
    assert_eq!(missing["reply"], "error", "{missing}");
    versions.original();
    let project = versions.work.pair.project.clone();
    fs::write(project.join("text"), "One\nTwo\nThree\nFour\nLater\n").unwrap();
    let (selected, preview) = versions.preview(2);
    let saved_result = versions.integrate(
        2,
        json!({"type":"apply","copies":versions.copies(),
        "selected":selected,"preview":preview["digest"]}),
    );
    assert_eq!(saved_result["state"], "applied", "{saved_result}");
    assert_eq!(saved_result["sources"], preview["sources"]);
    assert_eq!(saved_result["goal"]["revision"], 2);
    assert!(saved_result["check"].is_null());
    for i in 0..2 {
        let version = &saved_result["sources"][i]["version"];
        assert_eq!(version["task"], tasks[i]["task"]);
        assert_eq!(version["group"], versions.group["group"]);
        assert_eq!(version["basis"], tasks[i]["copy"]["alternative"]["basis"]);
        assert_eq!(version["chosen"], saved["versions"][i]["alternative"]["chosen"]);
    }
    assert_eq!(
        fs::read_to_string(project.join("text")).unwrap(),
        "Start\nTwo\nRevised\nFour\nLater\n"
    );
    assert_eq!(fs::read_to_string(path(0)).unwrap(), FIRST);
    assert_eq!(fs::read_to_string(path(1)).unwrap(), "One\nTwo\nRevised\nFour\nFive\n");
    assert_eq!(fs::read_to_string(path(2)).unwrap(), "Keep this unique ending.");
    let point = &saved_result["point"];
    let inspect = json!({"type":"inspect","point":point});
    let before_check = versions.integrate(2, inspect.clone());
    assert_eq!(before_check["verified"], false, "{before_check}");
    let update = by_person(
        &mut versions.work.pair,
        &json!({"op":"update-project","project":versions.project,
        "scripts":[{"id":"proof","name":"Check the chapter","command":"grep -qx Start text && grep -qx Revised text && grep -qx Later text"}]}),
    );
    assert_eq!(update["reply"], "project-updated", "{update}");
    let pair = &mut versions.work.pair;
    thread_process(&mut pair.service, &mut pair.log, &pair._dir, &versions.thread);
    let checked = versions.integrate(
        2,
        json!({"type":"check","point":point,"script":"proof","revision":update["revision"]}),
    );
    assert_eq!(checked["status"], "failed", "{checked}");
    assert!(
        checked["diagnostic"]
            .as_str()
            .is_some_and(|message| message.contains("control group")),
        "{checked}"
    );
    assert_eq!(checked["cwd"], project.to_str().unwrap());
    let status = by_person(
        &mut versions.work.pair,
        &json!({"op":"project-goals","version":1,
        "project":versions.project,"thread":versions.thread}),
    );
    assert_eq!(status["goals"][0]["state"], "open", "{status}");
    let goal = &status["status"][&versions.goal];
    assert_eq!(goal["integration"]["point"], *point);
    assert_eq!(goal["tasks"][1]["version"]["chosen"]["turn"], 2);
    assert!(goal["tasks"][2]["version"]["chosen"].is_null());
    let inspected = versions.integrate(2, inspect.clone());
    assert_eq!(inspected["verified"], false, "{inspected}");
    assert_eq!(inspected["receipt"]["sources"], saved_result["sources"]);
    assert_eq!(inspected["receipt"]["check"]["status"], "failed");
    assert_eq!(inspected["receipt"]["check"]["run"], checked["run_id"]);
    assert_eq!(inspected["receipt"]["check"]["goal_revision"], 2);
    fs::write(project.join("text"), "A later edit.").unwrap();
    assert_eq!(versions.integrate(2, inspect)["current"], false);
}

#[test]
fn goal_alternatives_two_document_versions_can_stop_after_preview_without_losing_either() {
    let mut versions = Versions::returned(false);
    let no_choice = versions.compare(1);
    assert_eq!(no_choice["reply"], "error", "{no_choice}");
    let saved = versions.saved();
    let (selected, preview) = versions.preview(1);
    assert_eq!(
        preview["sources"][0]["version"]["chosen"],
        saved["versions"][0]["alternative"]["chosen"]
    );
    let request = json!({"op":"change-goal","version":1,"project":versions.project,"thread":versions.thread,
        "key":format!("{:032x}",2),"change":{"kind":"stop","goal":versions.goal,"expected_revision":1}});
    let stopped = person(&mut versions.work.pair, &request);
    assert_eq!(stopped["goal"]["state"], "stopped", "{stopped}");
    let stale = versions.integrate(
        1,
        json!({"type":"apply","copies":versions.copies(),
        "selected":selected,"preview":preview["digest"]}),
    );
    assert_eq!(stale["reply"], "error", "{stale}");
    let review = versions.review();
    assert_eq!(review["goal"]["state"], "stopped", "{review}");
    assert_eq!(versions.choose(&review, &[0])["reply"], "error");
    for (i, text) in [FIRST, SECOND].into_iter().enumerate() {
        let copy = Path::new(versions.group["tasks"][i]["copy"]["copy_path"].as_str().unwrap());
        assert_eq!(fs::read_to_string(copy.join("text")).unwrap(), text);
    }
    versions.original();
}
