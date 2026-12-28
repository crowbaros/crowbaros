mod continuations;
mod routing;

use super::*;
use std::path::PathBuf;

struct Conversation {
    _lever: RunningLever,
    peer: UnixStream,
    person: UnixStream,
    thread: String,
    project: Value,
    folder: PathBuf,
    goals: [Value; 2],
}

impl Conversation {
    fn start(dir: &Path, next: Value, report: Value) -> Self {
        Self::with_launch(dir, next, command("draft", report))
    }

    fn with_launch(dir: &Path, next: Value, launch: Value) -> Self {
        Self::configured(dir, next, launch, &[])
    }

    fn configured(dir: &Path, next: Value, launch: Value, args: &[String]) -> Self {
        Self::scripted(dir, next, launch, args, json!({}))
    }

    fn scripted(dir: &Path, next: Value, launch: Value, args: &[String], script: Value) -> Self {
        let mut book = Self::prepared(dir, next, launch, args, script);
        book.send(0, "Read the index");
        assert_eq!(text_of(&turn_events(&mut book.peer, &book.thread, 2)), "Waiting.");
        let status = book.page();
        assert_eq!(status["goals"][0]["scope"]["background"], 1, "{status}");
        book
    }

    fn prepared(dir: &Path, next: Value, mut launch: Value, args: &[String], mut script: Value) -> Self {
        launch["until"] = json!(dir.join("ready"));
        script["version"] = json!("2.1.358");
        let mut rules = script["rules"].as_array().cloned().unwrap_or_default();
        rules.extend([
            json!({"contains":"Read the index","steps":[launch,
                {"step":"emit","message":{"type":"user","message":{"role":"user","content":[
                    {"type":"tool_result","tool_use_id":"start-draft","content":"Running","is_error":false}]}}},
                {"step":"text","text":"Waiting."}]}),
            json!({"contains":"Compare endings","steps":next}),
            json!({"contains":"","steps":[{"step":"text","text":"Ready."}]}),
        ]);
        script["rules"] = Value::Array(rules);
        let (lever, mut peer) = configured_parent_with_args(dir, script, args);
        let mut person = handshake(&lever.person);
        let folder = dir.join("work");
        std::fs::create_dir(&folder).unwrap();
        let project = call(&mut person, json!({"op":"open-project","path":folder}))["project"].clone();
        assert!(project.is_string());
        let sent = call(
            &mut peer,
            json!({"op":"send","conversation":project,"project":project,
            "draft_key":"begin","instance":"claude-code","mode":"ask-first","cwd":folder,"text":"Plan the book"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap().to_owned();
        assert_eq!(turn_events(&mut peer, &thread, 1).last().unwrap()["event"], "done");
        let goals = [1,2].map(|id| {
            let saved = call(&mut person, json!({"op":"change-goal","project":project,"thread":thread,
                "version":1,"key":format!("{id:032x}"),"change":{"kind":"add","turn":1,"text":format!("Chapter {id}")}}));
            assert_eq!(saved["reply"], "goal-changed", "{saved}");
            saved["goal"]["goal"].clone()
        });
        Self {
            _lever: lever,
            peer,
            person,
            thread,
            project,
            folder,
            goals,
        }
    }

    fn send(&mut self, index: usize, text: &str) {
        let saved = self.submit(index, text);
        assert_eq!(saved["reply"], "sent", "{saved}");
    }

    fn submit(&mut self, index: usize, text: &str) -> Value {
        let req = json!({"op":"send","thread":self.thread,"conversation":self.project,
            "draft_key":format!("chapter-{index}"),"workspace":{"type":"root","folder":self.folder},
            "expected_mode":"ask-first","text":text,"goal":{"goal":self.goals[index],"expected_revision":1}});
        call(&mut self.peer, req)
    }

    fn page(&mut self) -> Value {
        call(
            &mut self.person,
            json!({"op":"project-goals","version":1,"project":self.project,"thread":self.thread}),
        )
    }

    fn change(&mut self, index: usize, action: &str, revision: u64) {
        let request = json!({"op":"change-goal","project":self.project,"thread":self.thread,
            "version":1,"key":format!("{:032x}",10 + revision * 2 + index as u64),
            "change":{"kind":action,"goal":self.goals[index],"expected_revision":revision}});
        let receipt = call(&mut self.person, request);
        assert_eq!(receipt["goal"]["change"], action, "{receipt}");
    }
}

#[test]
fn goal_review_claude_stopping_the_prompt_spares_another_goals_background_command() {
    let dir = TempDir::new();
    let next = json!([{"step":"text","text":"Comparing."},{"step":"sleep_ms","ms":30000}]);
    let mut book = Conversation::start(&dir.0, next, json!([{"step":"text","text":"Read."}]));
    book.send(1, "Compare endings");
    read_until(&mut book.peer, |event| event["event"] == "text" && event["turn"] == 3);
    book.change(1, "stop", 1);
    let ending = turn_events(&mut book.peer, &book.thread, 3);
    assert_eq!(ending.last().unwrap()["event"], "stopped", "{ending:?}");
    std::fs::write(dir.0.join("ready"), "").unwrap();
    assert_eq!(own_turn(&mut book.peer), 4);
    let report = turn_events(&mut book.peer, &book.thread, 4);
    let log = live_log_entries(&dir.0.join("log"));
    assert!(log.iter().any(|event| event["event"] == "interrupt"));
    assert!(
        !log.iter()
            .any(|event| event["event"] == "stop_task" && event["task_id"] == "draft")
    );
    assert_eq!(report.last().unwrap()["event"], "done", "{report:?}");
    assert_eq!(text_of(&report), "Read.");
}

#[test]
fn goal_review_claude_reports_under_the_giving_goal_without_the_newer_prompts_access() {
    let dir = TempDir::new();
    let next = json!([targets("other")]);
    let report = json!([targets("late"),{"step":"text","text":"Reporting."},{"step":"sleep_ms","ms":30000}]);
    let mut book = Conversation::start(&dir.0, next, report);
    book.send(1, "Compare endings");
    turn_events(&mut book.peer, &book.thread, 3);
    std::fs::write(dir.0.join("ready"), "").unwrap();
    assert_eq!(own_turn(&mut book.peer), 4);
    read_until(&mut book.peer, |event| event["event"] == "text" && event["turn"] == 4);
    let page = book.page();
    assert_eq!(page["goals"][0]["scope"]["turn"], 4, "{page}");
    assert!(page["goals"][1].get("scope").is_none(), "{page}");
    assert_eq!(json!(calls(&dir.0)), json!([["other", true], ["late", false]]));
    book.change(0, "stop", 1);
    let ending = turn_events(&mut book.peer, &book.thread, 4);
    assert_eq!(ending.last().unwrap()["event"], "stopped", "{ending:?}");
}

#[test]
fn goal_review_claude_a_revoked_report_cannot_rejoin_after_resume_and_another_goal() {
    let dir = TempDir::new();
    let mut book = Conversation::start(
        &dir.0,
        json!([{"step":"text","text":"Compared."}]),
        json!([{"step":"sleep_ms","ms":500},{"step":"text","text":"Old work."}]),
    );
    book.change(0, "stop", 1);
    book.change(0, "resume", 2);
    book.send(1, "Compare endings");
    turn_events(&mut book.peer, &book.thread, 3);
    std::fs::write(dir.0.join("ready"), "").unwrap();
    assert_eq!(own_turn(&mut book.peer), 4);
    let report = turn_events(&mut book.peer, &book.thread, 4);
    assert_eq!(report.last().unwrap()["event"], "stopped", "{report:?}");
    assert_eq!(text_of(&report), "");
    let page = book.page();
    assert_eq!(page["goals"][0]["revision"], 3, "{page}");
    assert!(page["goals"][1].get("scope").is_none(), "{page}");
}
