use super::*;
use std::fs;
use std::path::PathBuf;

struct Check {
    lever: RunningLever,
    person: UnixStream,
    folder: PathBuf,
    script: PathBuf,
    log: PathBuf,
    project: Value,
    thread: String,
    goal: Value,
}

fn start(dir: &Path, script: &Path, log: &Path) -> RunningLever {
    Stub::opencode(script)
        .log(log)
        .lever_args(&["--cgroup-dir", dir.join("no-cgroups").to_str().unwrap()])
        .start(dir, my_uid())
}

impl Check {
    fn open(dir: &Path, steps: Vec<Value>, rules: Vec<Value>) -> Self {
        Self::open_in(dir, steps, rules, false)
    }

    fn open_in(dir: &Path, steps: Vec<Value>, mut rules: Vec<Value>, in_copy: bool) -> Self {
        rules.extend([
            json!({"match":"Start the check","steps":steps}),
            json!({"match":"Plan a release","steps":[{"kind":"text","text":"Ready."}]}),
        ]);
        let folder = dir.join("Drafts");
        fs::create_dir(&folder).unwrap();
        let script = write_script(dir, &json!({"modes":true,"turns":rules}));
        let log = dir.join("harness.log");
        let lever = start(dir, &script, &log);
        let mut person = handshake(&lever.person);
        let project = ask_lever(&mut person, json!({"op":"open-project","path":folder}))["project"].clone();
        let mut send = json!({"op":"send","project":project,"conversation":project,
            "draft_key":"release-plan","cwd":folder,"mode":"full-access","text":"Plan a release"});
        let (folder, workspace) = if in_copy {
            let copy = ask_lever(
                &mut person,
                json!({"op":"create-project-copy","project":project,"key":"proof"}),
            );
            assert_eq!(copy["reply"], "project-copy", "{copy}");
            let id = &copy["copy"]["id"];
            let path = &copy["copy"]["working"]["path"];
            send["cwd"] = path.clone();
            send["workspace"] = json!({"type":"existing_copy","id":id});
            (
                PathBuf::from(path.as_str().unwrap()),
                json!({"type":"existing_copy","id":id,"path":path}),
            )
        } else {
            let workspace = json!({"type":"root","folder":folder});
            (folder, workspace)
        };
        let sent = ask_lever(&mut person, send);
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap().to_owned();
        assert_eq!(text_of(&turn_events(&mut person, &thread, 1)), "Ready.");
        let saved = ask_lever(
            &mut person,
            json!({"op":"change-goal","version":1,"project":project,"thread":thread,"key":format!("{:032x}",1),
            "change":{"kind":"add","turn":1,"text":"Check the draft","done_when":"Current checks pass","stop_when":"Review before publication"}}),
        );
        assert_eq!(saved["reply"], "goal-changed", "{saved}");
        let goal = saved["goal"]["goal"].clone();
        let linked = ask_lever(
            &mut person,
            json!({"op":"send","conversation":project,"thread":thread,"draft_key":"linked-check",
            "workspace":workspace,"expected_mode":"full-access",
            "goal":{"goal":goal,"expected_revision":1},"text":"Start the check"}),
        );
        assert_eq!(linked["reply"], "sent", "{linked}");
        let events = turn_events(&mut person, &thread, 2);
        let wait = tool_result(&events, "SET=");
        assert!(wait["wait"].is_string(), "{wait}");
        let mut check = Check {
            lever,
            person,
            folder,
            script,
            log,
            project,
            thread,
            goal,
        };
        let row = check.goal();
        let dependency = &row["continuations"][0];
        assert_eq!(dependency["wait"], wait["wait"], "{row}");
        assert_eq!(dependency["state"], "waiting", "{row}");
        assert_eq!(dependency["source_turn"], 2);
        assert_eq!(dependency["revision"], 1);
        assert_eq!(dependency["folder"], check.folder.to_str().unwrap());
        assert_eq!(dependency["copy"], workspace["id"]);
        check
    }

    fn goal(&mut self) -> Value {
        let page = ask_lever(
            &mut self.person,
            json!({"op":"project-goals","version":1,"project":self.project,"thread":self.thread}),
        );
        assert_eq!(page["reply"], "project-goals", "{page}");
        let goal = page["goals"][0].clone();
        assert_eq!(goal["goal"], self.goal);
        assert_eq!(goal["state"], "open");
        goal
    }

    fn file_evidence(&mut self) -> Value {
        let page = ask_lever(
            &mut self.person,
            json!({"op":"project-goals","version":1,"project":self.project,"thread":self.thread}),
        );
        let evidence = &page["status"][self.goal.as_str().unwrap()]["evidence"];
        assert_eq!(evidence.as_array().map(Vec::len), Some(1), "{page}");
        assert_eq!(evidence[0]["kind"], "file");
        assert_eq!(evidence[0]["thread"], self.thread);
        assert_eq!(evidence[0]["turn"], 3);
        assert_eq!(evidence[0]["path"], "proof.pdf");
        evidence[0].clone()
    }

    fn change(&mut self, kind: &str) {
        let change = ask_lever(
            &mut self.person,
            json!({"op":"change-goal","version":1,"project":self.project,"thread":self.thread,
            "key":format!("{:032x}",2),"change":{"kind":kind,"goal":self.goal,"expected_revision":1,
                "text":"Read the latest revision and leave it for review"}}),
        );
        assert_eq!(change["reply"], "goal-changed", "{change}");
    }

    fn restart(&mut self) {
        self.lever = start(self.script.parent().unwrap(), &self.script, &self.log);
        self.person = handshake(&self.lever.person);
    }

    fn returned(&mut self, expected: &str) -> Value {
        wait_until("the linked return to finish", || {
            let state = self.goal()["continuations"][0]["state"].clone();
            assert_ne!(state, "held");
            state == "returned"
        });
        let goal = self.goal();
        assert_eq!(goal["continuations"].as_array().unwrap().len(), 1);
        let work = &goal["continuations"][0];
        assert_eq!(work["source_turn"], 2);
        assert_eq!(work["return_turn"], 3);
        assert_eq!(work["revision"], 1);
        assert_eq!(work["thread"], self.thread);
        let history = resume(&mut self.person, &self.thread);
        let turns = history["turns"].as_array().unwrap();
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[2]["origin"], "wait");
        assert_eq!(turns[2]["answer"], expected, "{history}");
        assert!(list_waits(&self.lever.person).is_empty());
        let prompts = stub_prompts(&self.log);
        let returns: Vec<_> = prompts.iter().filter(|message| message.contains(CAME)).collect();
        assert_eq!(returns.len(), 1);
        assert!(returns[0].contains("Review before publication"));
        assert!(returns[0].contains(self.goal.as_str().unwrap()));
        work.clone()
    }
}

fn file_check(dir: &Path) -> Check {
    Check::open(
        dir,
        vec![set_wait_step(
            "proof",
            json!({"on":"file_changed","path":"proof.pdf","note":"Check the proof."}),
            "SET",
        )],
        vec![json!({"match":CAME,"steps":[{"kind":"text","text":"The proof needs review."}]})],
    )
}

#[test]
fn goal_continuation_a_success_report_in_a_copy_leaves_the_original_unverified() {
    let dir = TempDir::new();
    let answer = "The build passed.";
    let mut check = Check::open_in(
        &dir.0,
        vec![set_wait_step(
            "build",
            json!({"on":"file_changed","path":"build.txt"}),
            "SET",
        )],
        vec![json!({"match":CAME,"steps":[{"kind":"text","text":answer}]})],
        true,
    );
    let waiting = check.goal()["continuations"][0].clone();
    assert!(waiting["copy"].is_string());
    let original = dir.0.join("Drafts").join("build.txt");
    assert_ne!(check.folder, dir.0.join("Drafts"));
    fs::write(&original, b"pending").unwrap();
    assert_eq!(check.goal()["continuations"][0], waiting);
    check.lever.kill_and_wait();
    fs::write(check.folder.join("build.txt"), b"passed").unwrap();
    check.restart();
    let receipt = check.returned(answer);
    assert_eq!(receipt["folder"], waiting["folder"]);
    assert_eq!(receipt["copy"], waiting["copy"]);
    assert!(receipt["reason"].as_str().unwrap().contains("original"));
    assert!(receipt["observed"].as_str().unwrap().contains("6 bytes"));
    assert!(!receipt["observed"].as_str().unwrap().contains("passed"));
    assert_eq!(fs::read_to_string(original).unwrap(), "pending");
    check.change("correct");
    let earlier = &check.goal()["continuations"][0];
    assert_eq!(earlier["state"], "returned");
    assert_eq!(earlier["revision"], 1);
    assert_eq!(earlier["return_turn"], 3);
    assert_eq!(earlier["observed"], receipt["observed"]);
    assert!(earlier["reason"].as_str().unwrap().contains("earlier instructions"));
    check.lever.kill_and_wait();
}

#[test]
fn goal_continuation_rechecks_a_lost_file_change_and_keeps_the_original_receipt() {
    let dir = TempDir::new();
    let mut check = file_check(&dir.0);
    check.change("edit");
    check.lever.kill_and_wait();
    fs::write(check.folder.join("proof.pdf"), b"new proof").unwrap();
    check.restart();
    let work = check.returned("The proof needs review.");
    assert!(
        work["observed"]
            .as_str()
            .unwrap()
            .contains("proof.pdf · created · 9 bytes")
    );
    let prompts = stub_prompts(&check.log);
    let latest = prompts.last().unwrap();
    assert!(latest.contains("Read the latest revision and leave it for review"));
    assert!(latest.contains("\"source_revision\":1") && latest.contains("\"revision\":2"));
    assert_eq!(check.file_evidence()["state"], "unchanged");
    fs::write(check.folder.join("proof.pdf"), b"later").unwrap();
    check.lever.kill_and_wait();
    check.restart();
    assert_eq!(check.file_evidence()["state"], "stale");
    fs::remove_file(check.folder.join("proof.pdf")).unwrap();
    assert_eq!(check.file_evidence()["state"], "unavailable");
    let private = dir.0.join("outside");
    fs::write(&private, b"private draft").unwrap();
    std::os::unix::fs::symlink(&private, check.folder.join("proof.pdf")).unwrap();
    assert_eq!(check.file_evidence()["state"], "unavailable");
    assert_eq!(check.goal()["continuations"], json!([work]));
    assert_eq!(
        resume(&mut check.person, &check.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    check.lever.kill_and_wait();
}

#[test]
fn goal_handoff_a_link_at_the_recorded_root_cannot_revalidate_file_evidence() {
    let dir = TempDir::new();
    let mut check = file_check(&dir.0);
    fs::write(check.folder.join("proof.pdf"), b"proof").unwrap();
    let work = check.returned("The proof needs review.");
    assert_eq!(check.file_evidence()["state"], "unchanged");
    let moved = dir.0.join("Renamed");
    fs::rename(&check.folder, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &check.folder).unwrap();
    assert_eq!(check.file_evidence()["state"], "unavailable");
    assert_eq!(check.goal()["continuations"], json!([work]));
    assert_eq!(
        stub_prompts(&check.log)
            .iter()
            .filter(|text| text.contains(CAME))
            .count(),
        1
    );
    check.lever.kill_and_wait();
}

#[test]
fn goal_continuation_observes_a_live_file_once_and_never_follows_a_replacement_link() {
    let dir = TempDir::new();
    let mut check = file_check(&dir.0);
    let file = check.folder.join("proof.pdf");
    fs::write(&file, b"proof").unwrap();
    fs::write(&file, b"proof").unwrap();
    let work = check.returned("The proof needs review.");
    assert!(work["observed"].as_str().unwrap().contains("proof.pdf"));
    check.lever.kill_and_wait();

    let dir = TempDir::new();
    let mut check = file_check(&dir.0);
    check.lever.kill_and_wait();
    let private = dir.0.join("outside");
    fs::write(&private, b"private draft").unwrap();
    std::os::unix::fs::symlink(&private, check.folder.join("proof.pdf")).unwrap();
    check.restart();
    wait_until("a replaced path to be held", || {
        check.goal()["continuations"][0]["state"] == "held"
    });
    let goal = check.goal();
    assert!(goal["continuations"][0]["reason"].as_str().unwrap().contains("folder"));
    assert!(goal["continuations"][0].get("observed").is_none());
    assert_eq!(list_waits(&check.lever.person)[0]["held"], "goal-folder");
    assert!(!stub_prompts(&check.log).iter().any(|prompt| prompt.contains(CAME)));
    check.lever.kill_and_wait();
}

#[test]
fn goal_continuation_a_repeating_named_wait_holds_an_unsafe_file() {
    let dir = TempDir::new();
    let mut check = Check::open(
        &dir.0,
        vec![set_wait_step(
            "proof",
            json!({"on":"file_changed","path":"proof.pdf","repeat":true,"note":"Check the proof."}),
            "SET",
        )],
        vec![came_turn()],
    );
    let private = dir.0.join("outside");
    fs::write(&private, b"private draft").unwrap();
    std::os::unix::fs::symlink(&private, check.folder.join("proof.pdf")).unwrap();
    wait_until("the repeated file event to be checked", || {
        let goal = check.goal();
        goal["continuations"][0]["state"] != "waiting" || goal["continuations"].as_array().unwrap().len() > 1
    });
    let entry = &check.goal()["continuations"][0];
    assert_eq!(entry["state"], "held", "{entry}");
    assert!(entry.get("observed").is_none());
    assert_eq!(list_waits(&check.lever.person)[0]["held"], "goal-folder");
    assert!(!stub_prompts(&check.log).iter().any(|prompt| prompt.contains(CAME)));
    check.lever.kill_and_wait();
}

#[test]
fn goal_continuation_a_directory_entry_without_safe_metadata_still_matches_the_wait() {
    let dir = TempDir::new();
    let mut check = Check::open(
        &dir.0,
        vec![set_wait_step(
            "folder",
            json!({"on":"file_changed","note":"Check the next change."}),
            "SET",
        )],
        vec![came_turn()],
    );
    let private = dir.0.join("outside");
    fs::write(&private, b"private draft").unwrap();
    std::os::unix::fs::symlink(&private, check.folder.join("entry")).unwrap();
    let work = check.returned("Seen it.");
    let observed = work["observed"].as_str().unwrap();
    assert!(observed.contains("entry"), "{observed}");
    assert!(!observed.contains("bytes"));
    assert!(!stub_prompts(&check.log).last().unwrap().contains("private draft"));
    check.lever.kill_and_wait();
}

#[test]
fn goal_continuation_a_message_after_stop_discards_old_changes_and_recovers_the_next_one() {
    let dir = TempDir::new();
    let mut check = file_check(&dir.0);
    let stop = ask_lever(&mut check.person, json!({"op":"stop","thread":check.thread}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    assert_eq!(list_waits(&check.lever.person)[0]["held"], "stop");
    let proof = check.folder.join("proof.pdf");
    fs::write(&proof, b"while stopped").unwrap();
    let sent = ask_lever(
        &mut check.person,
        json!({"op":"send","thread":check.thread,"text":"Plan a release"}),
    );
    assert_eq!(sent["turn"], 3, "{sent}");
    assert_eq!(text_of(&turn_events(&mut check.person, &check.thread, 3)), "Ready.");
    check.lever.kill_and_wait();
    check.restart();
    assert_eq!(check.goal()["continuations"][0]["state"], "waiting");
    assert_eq!(list_waits(&check.lever.person).len(), 1);
    check.lever.kill_and_wait();
    fs::write(proof, b"next").unwrap();
    check.restart();
    wait_until("the file change after Stop to reach the goal", || {
        check.goal()["continuations"][0]["state"] == "returned"
    });
    let row = &check.goal()["continuations"][0];
    assert_eq!(row["return_turn"], 4);
    assert!(row["observed"].as_str().unwrap().contains("written · 4 bytes"), "{row}");
    assert_eq!(
        stub_prompts(&check.log)
            .iter()
            .filter(|text| text.contains(CAME))
            .count(),
        1
    );
    check.lever.kill_and_wait();
}

#[test]
fn goal_continuation_declining_private_input_holds_a_linked_file_event() {
    let dir = TempDir::new();
    let mut check = Check::open(
        &dir.0,
        vec![set_wait_step(
            "proof",
            json!({"on":"file_changed","path":"proof.pdf","note":"Check the proof."}),
            "SET",
        )],
        vec![
            json!({"match":"Check the account","steps":[{"kind":"mcp_call","id":"confirm",
            "tool":"request_secret","arguments":{"label":"Account code","reason":"Confirm this check"}}]}),
            came_turn(),
        ],
    );
    let sent = ask_lever(
        &mut check.person,
        json!({"op":"send","thread":check.thread,"conversation":check.project,
        "draft_key":"confirm","expected_mode":"full-access","workspace":{"type":"root","folder":check.folder},
        "goal":{"goal":check.goal,"expected_revision":1},"text":"Check the account"}),
    );
    assert_eq!(sent["turn"], 3, "{sent}");
    let request = read_until(&mut check.person, |v| {
        matches!(v["event"].as_str(), Some("request" | "done" | "failed" | "interrupted"))
    });
    assert_eq!(request["kind"], "request_secret", "{request}");
    let declined = ask_lever(
        &mut handshake(&check.lever.person),
        json!({"op":"answer-secret","thread":check.thread,"request":request["request"],"values":null}),
    );
    assert_eq!(declined["reply"], "ok", "{declined}");
    assert_eq!(
        turn_events(&mut check.person, &check.thread, 3).last().unwrap()["event"],
        "done"
    );
    fs::write(check.folder.join("proof.pdf"), b"proof").unwrap();
    wait_until("the declined request holds the next match", || {
        let row = &check.goal()["continuations"][0];
        assert!(row.get("return_turn").is_none(), "{row}");
        row["state"] == "held"
    });
    assert_eq!(list_waits(&check.lever.person)[0]["held"], "goal-denied");
    assert!(!stub_prompts(&check.log).iter().any(|text| text.contains(CAME)));
    check.lever.kill_and_wait();
}

#[test]
fn goal_continuation_keeps_an_uncertain_wait_return_out_of_retry() {
    let dir = TempDir::new();
    let mut check = Check::open(
        &dir.0,
        vec![set_wait_step(
            "proof",
            json!({"on":"file_changed","path":"proof.pdf"}),
            "SET",
        )],
        vec![json!({"match":CAME,"error":{"code":-32000,"message":"The provider went away."}})],
    );
    fs::write(check.folder.join("proof.pdf"), b"new proof").unwrap();
    let events = turn_events(&mut check.person, &check.thread, 3);
    let end = events.last().unwrap();
    assert_eq!(end["event"], "failed", "{end}");
    assert!(end.get("retry").is_none(), "{end}");
    let entry = &check.goal()["continuations"][0];
    assert_eq!(entry["state"], "held");
    assert_eq!(entry["return_turn"], 3);
    assert!(entry["reason"].as_str().unwrap().contains("may have reached"));
    let retry = ask_lever(
        &mut check.person,
        json!({"op":"send","thread":check.thread,"text":"","retry":{"turn":3,"repeat":true}}),
    );
    assert_eq!(retry["code"], "refused", "{retry}");
    assert_eq!(stub_prompts(&check.log).iter().filter(|s| s.contains(CAME)).count(), 1);
    check.lever.kill_and_wait();
}

#[test]
fn goal_continuation_a_mode_change_holds_a_late_file_even_across_restart() {
    let dir = TempDir::new();
    let mut check = file_check(&dir.0);
    let mode = ask_lever(
        &mut check.person,
        json!({"op":"set-mode","thread":check.thread,"mode":"plan"}),
    );
    assert_eq!(mode["reply"], "mode-set", "{mode}");
    fs::write(check.folder.join("proof.pdf"), b"late").unwrap();
    wait_until("the changed access to hold the event", || {
        check.goal()["continuations"][0]["state"] == "held"
    });
    check.lever.kill_and_wait();
    check.restart();
    let entry = &check.goal()["continuations"][0];
    assert!(entry.get("return_turn").is_none());
    assert!(entry["reason"].as_str().unwrap().contains("Access"));
    assert_eq!(list_waits(&check.lever.person)[0]["held"], "goal-access");
    assert!(!stub_prompts(&check.log).iter().any(|s| s.contains(CAME)));
    check.lever.kill_and_wait();
}

#[test]
fn goal_continuation_a_correction_beats_a_late_file_change_even_after_restart() {
    let dir = TempDir::new();
    let mut check = file_check(&dir.0);
    check.change("correct");
    fs::write(check.folder.join("proof.pdf"), b"late proof").unwrap();
    check.lever.kill_and_wait();
    check.restart();
    let row = check.goal();
    assert_eq!(row["revision"], 2);
    let work = &row["continuations"][0];
    assert_eq!(work["state"], "held");
    assert!(work.get("return_turn").is_none());
    assert_eq!(list_waits(&check.lever.person)[0]["held"], "goal");
    assert!(!stub_prompts(&check.log).iter().any(|prompt| prompt.contains(CAME)));
    check.lever.kill_and_wait();
}

#[test]
fn goal_continuation_an_unknown_pr_check_exit_reads_the_new_head_before_deciding() {
    let dir = TempDir::new();
    let gate = child_gate(&dir.0);
    let pr = dir.0.join("pr");
    let pid_file = dir.0.join("check.pid");
    let old = "17 draft-a pending";
    let current = "17 draft-b failed";
    let answer = "The check failed on draft-b. Fix the index and rerun it before review. Nothing was published.";
    fs::write(&pr, old).unwrap();
    fs::write(
        dir.0.join("gh"),
        r#"set -eu
test "$*" = "pr checks 17 --watch"
cd "$(dirname "$0")"
read -r go < go.fifo
read -r number head state < pr || test -n "$state"
test "$state" = passed
"#,
    )
    .unwrap();
    let mut check = Check::open(
        &dir.0,
        vec![
            json!({"kind":"spawn","detach":true,"pid_file":pid_file,
            "command":r#"exec sh "$(dirname "$1")/gh" pr checks 17 --watch"#}),
            json!({"kind":"mcp_call","id":"checks","tool":"set_wait","arguments":{"on":"process_exited",
            "note":"Read PR 17 and its current head before reporting the checks. Stop for review."},
            "pid_from_file":pid_file,"reply":"SET={mcp_result}\n|"}),
        ],
        vec![
            json!({"match":"\"exit_code\":null","when_file":[pr,old],"steps":[{"kind":"text","text":"Stale head."}]}),
            json!({"match":"\"exit_code\":null","when_file":[pr,current],"steps":[{"kind":"text","text":answer}]}),
            json!({"match":CAME,"steps":[{"kind":"text","text":"Unknown result."}]}),
        ],
    );
    let pid = fs::read_to_string(pid_file).unwrap().trim().parse().unwrap();
    assert!(alive(pid));
    check.lever.kill_and_wait();
    fs::write(&pr, current).unwrap();
    release_child(&gate);
    wait_until("the scripted PR check to end", || !alive(pid));
    check.restart();
    let work = check.returned(answer);
    assert!(work["observed"].as_str().unwrap().contains("Exit status unknown"));
    assert!(!work["observed"].as_str().unwrap().contains("failed"));
    assert!(
        stub_prompts(&check.log)
            .last()
            .unwrap()
            .contains("read the current result again")
    );
    assert_eq!(fs::read_to_string(pr).unwrap(), current);
    check.lever.kill_and_wait();
}
