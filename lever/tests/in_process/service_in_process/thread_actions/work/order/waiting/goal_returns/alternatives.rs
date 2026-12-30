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
