use super::super::copies::{own, repository};
use super::*;
use std::fs;

const HOUR: Duration = Duration::from_secs(3600);
const MINUTE: Duration = Duration::from_secs(60);

fn in_a_copy(name: &str, after: &[u32]) -> Value {
    in_a_copy_on("fake", name, after)
}

fn in_a_copy_on(instance: &str, name: &str, after: &[u32]) -> Value {
    let mut step = step(instance, name, after);
    step["workspace"] = own()["workspace"].clone();
    step
}

fn in_a_repository(mode: &str) -> Working {
    let working = parent_on(HarnessKind::OpenCode, mode);
    fs::write(working.pair.project.join("text"), "original").unwrap();
    repository(&working.pair.project);
    working
}

fn planned(mode: &str, later: &[Value]) -> Plan {
    let working = in_a_repository(mode);
    let mut steps = vec![step("fake", "Write it", &[])];
    steps.extend_from_slice(later);
    let mut plan = Plan::on(working, "group", &steps);
    plan.open(0);
    plan
}

impl Plan {
    fn copies(&self) -> usize {
        self.working.pair.copies().len()
    }

    fn published(&self) -> Option<PathBuf> {
        let name = self
            .working
            .pair
            .copies()
            .into_iter()
            .find(|name| !name.starts_with('.'))?;
        Some(self.working.pair._dir.0.join("state/copies").join(name))
    }

    fn copies_begin(&mut self) {
        self.until("a copy begins", |plan| plan.copies() == 1);
    }

    fn due(mode: &str, later: &[Value]) -> Self {
        let mut plan = planned(mode, later);
        plan.working.pair.service.hold_copies_for_test(true);
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        plan.copies_begin();
        plan
    }

    pub(super) fn copy_is_published(&mut self) -> PathBuf {
        self.working.pair.service.hold_copies_for_test(false);
        self.until("the copy is saved", |plan| {
            plan.working.pair.count("project_copies") == 1
        });
        let deadline = Instant::now() + LIMIT;
        loop {
            if let Some(copy) = self.published() {
                return copy;
            }
            assert!(Instant::now() < deadline, "the copy is not published");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn copy_goes(&mut self) {
        self.until("the copy goes", |plan| {
            plan.copies() == 0 && plan.working.pair.count("project_copies") == 0
        });
    }

    fn starts_in_a_copy(&mut self, index: usize) -> (String, PathBuf) {
        self.open(index);
        let child = self.child(index).unwrap();
        let (id, path) = self.working.copy_of(&child);
        assert_eq!(self.working.opened_in(&child, 1), [path.as_str()]);
        assert_eq!(self.working.text("SELECT cwd FROM threads WHERE id=?1", &child), path);
        (id, path.into())
    }
}

#[test]
fn a_task_gets_its_copy_once_it_is_due_and_starts_in_it_once() {
    for mode in [FULL, "ask-first"] {
        let later = in_a_copy("Check it", &[1]);
        let mut plan = planned(mode, std::slice::from_ref(&later));
        let project = plan.working.pair.project.clone();
        let threads = plan.working.pair.count("threads");
        if let [card] = plan.shown.as_slice() {
            let place = format!(
                "\nWorks in its own copy of {}, made when it starts, from its current files, with uncommitted and untracked work\n",
                project.display()
            );
            assert!(card["detail"].as_str().unwrap().contains(&place), "{card}");
        }
        assert_eq!(plan.shown.is_empty(), mode == FULL);
        let same = request("group", &[step("fake", "Write it", &[]), later]);
        assert_eq!(plan.give(&same)["tasks"][1]["copy"], json!({}));
        assert_eq!(plan.row(1)["copy"], json!({}));
        plan.rest();
        assert_eq!(plan.copies(), 0);

        fs::write(project.join("text"), "written meanwhile").unwrap();
        fs::write(project.join("idea"), "untracked").unwrap();
        plan.working.pair.service.hold_copies_for_test(true);
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        plan.copies_begin();
        plan.waits(1);
        assert_eq!(plan.copies(), 1);
        plan.working.pair.service.hold_copies_for_test(false);
        let (id, path) = plan.starts_in_a_copy(1);
        assert_eq!(fs::read_to_string(path.join("text")).unwrap(), "written meanwhile");
        assert_eq!(fs::read_to_string(path.join("idea")).unwrap(), "untracked");
        let child = plan.child(1).unwrap();
        let folder = plan.working.text("SELECT cwd FROM tasks WHERE child_thread=?1", &child);
        assert_eq!(folder, project.to_str().unwrap());
        let read = "SELECT json_type(copy,'$.read.at') FROM tasks WHERE child_thread=?1";
        assert_eq!(plan.working.text(read, &child), "integer");
        let brief = plan.working.prompt_in(&child, 1).unwrap();
        assert!(brief.starts_with("Check it now."), "{brief}");
        let own = format!(
            "your own copy of \"{}\", made from its current files",
            project.display()
        );
        assert!(
            brief.contains(&own) && !brief.contains("changing the same folder"),
            "{brief}"
        );
        plan.rest();
        assert_eq!((plan.copies(), plan.working.pair.count("threads")), (1, threads + 1));
        assert_eq!(plan.give(&same)["tasks"][1]["copy"]["copy_id"], json!(id));
        assert_eq!(plan.shown.len(), usize::from(mode != FULL));
        plan.ends(1, "It holds.", TurnOutcome::Done);
        let more = json!({"op":"send","thread":child,"text":"Look again."});
        let sent = person(&mut plan.working.pair, &more);
        assert_eq!(sent["reply"], "sent", "{sent}");
        assert!(plan.working.prompt_in(&child, 2).unwrap().starts_with("Look again."));
    }
}

#[test]
fn a_later_task_starts_where_lever_or_the_person_decided_and_not_where_the_request_said() {
    let shares = |name: &str, after: &[u32]| step("fake", name, after);
    let by_default = json!("This project starts work in copies.");
    let in_the_folder = {
        let mut first = shares("Write it", &[]);
        first["workspace"] = json!({"type":"root"});
        first
    };
    for (mode, starts_in_copies, first, later, answer, copy) in [
        (
            FULL,
            true,
            in_the_folder,
            shares("Check it", &[1]),
            "once",
            Some(json!({"why":by_default})),
        ),
        (
            FULL,
            true,
            shares("Write it", &[]),
            shares("Check it", &[1]),
            "once",
            None,
        ),
        (
            FULL,
            true,
            shares("Write it", &[]),
            in_a_copy("Check it", &[1]),
            "once",
            Some(json!({})),
        ),
        (
            "ask-first",
            false,
            in_a_copy("Write it", &[]),
            shares("Check it", &[1]),
            "elsewhere",
            Some(json!({})),
        ),
        (
            "ask-first",
            false,
            in_a_copy("Write it", &[]),
            in_a_copy("Check it", &[1]),
            "elsewhere",
            None,
        ),
        (
            "ask-first",
            true,
            in_a_copy("Write it", &[]),
            shares("Check it", &[1]),
            "elsewhere",
            None,
        ),
    ] {
        let working = in_a_repository(mode);
        if starts_in_copies {
            let set = "UPDATE projects SET default_workspace='copy'";
            working.pair.db.execute(set, []).unwrap();
        }
        let before = usize::from(copy.is_some() && first["workspace"]["type"] == "copy");
        let mut plan = Plan::allowed(working, "group", &[first, later], answer);
        let project = plan.working.pair.project.display().to_string();
        assert_eq!(plan.row(1).get("copy"), copy.as_ref());
        assert_eq!(plan.copies(), before);
        plan.open(0);
        fs::write(plan.working.pair.project.join("text"), "written meanwhile").unwrap();
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        let folder = if let Some(copy) = &copy {
            let (id, path) = plan.starts_in_a_copy(1);
            let row = plan.row(1);
            assert_eq!(
                (&row["copy"]["copy_id"], row["copy"].get("why")),
                (&json!(id), copy.get("why"))
            );
            path.display().to_string()
        } else {
            plan.open(1);
            assert_eq!(plan.row(1).get("copy"), None);
            project
        };
        let child = plan.child(1).unwrap();
        assert_eq!(plan.working.opened_in(&child, 1), [folder.as_str()]);
        assert_eq!(plan.working.text("SELECT cwd FROM threads WHERE id=?1", &child), folder);
        assert_eq!(
            fs::read_to_string(format!("{folder}/text")).unwrap(),
            "written meanwhile"
        );
        assert_eq!(plan.copies(), before + usize::from(copy.is_some()));
        assert_eq!(plan.shown.len(), usize::from(mode != FULL));
    }
}

#[test]
fn a_later_task_whose_copy_lever_chose_and_cannot_make_ends_with_the_way_to_share_the_folder() {
    for chosen in [true, false] {
        let working = in_a_repository(FULL);
        let set = "UPDATE projects SET default_workspace='copy'";
        working.pair.db.execute(set, []).unwrap();
        let mut first = step("fake", "Write it", &[]);
        first["workspace"] = json!({"type":"root"});
        let later = if chosen {
            step("fake", "Check it", &[1])
        } else {
            in_a_copy("Check it", &[1])
        };
        let mut plan = Plan::on(working, "group", &[first, later]);
        plan.open(0);
        let rules = plan.working.pair._dir.0.join("rules.json");
        fs::write(&rules, "{}").unwrap();
        std::os::unix::fs::symlink(rules, plan.working.pair.project.join("opencode.json")).unwrap();
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        plan.until("the task ends", |plan| plan.row(1).get("ended").is_some());
        let row = plan.row(1);
        let error = row["error"].as_str().unwrap();
        assert!(
            error.starts_with("A copy could not be made. A copy can’t take opencode.json"),
            "{error}"
        );
        let way_out = " Nothing was sent. Give workspace as root to share the folder.";
        assert_eq!(error.ends_with(way_out), chosen, "{error}");
        assert_eq!(plan.child(1), None);
        plan.copy_goes();
    }
}

fn again(plan: Plan, kept: usize) -> Plan {
    let mut plan = plan.restart(|store, harness, fulcrum, dir, log| {
        serve_fleet(HarnessKind::OpenCode, store, harness, fulcrum, dir, log)
    });
    let deadline = Instant::now() + LIMIT;
    loop {
        let pair = &mut plan.working.pair;
        pair.service.clear_unfinished_copies(&mut pair.log);
        if plan.copies() == kept {
            return plan;
        }
        assert!(Instant::now() < deadline, "unfinished copies are left");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_restart_makes_the_copy_anew_and_starts_the_task_at_most_once() {
    for at in ["due", "copying", "copied", "checked again", "stopped", "started"] {
        let mut plan = if at == "due" {
            let mut plan = planned(FULL, &[in_a_copy("Check it", &[1])]);
            plan.ends(0, "Twelve calls.", TurnOutcome::Done);
            plan
        } else {
            Plan::due(FULL, &[in_a_copy("Check it", &[1])])
        };
        let mut first = None;
        match at {
            "copied" | "checked again" => {
                first = Some(plan.copy_is_published());
                if at == "checked again" {
                    plan.wake();
                }
            }
            "stopped" => {
                let stop = json!({"op":"stop","thread":plan.working.parent});
                assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
            }
            "started" => {
                plan.working.pair.service.hold_copies_for_test(false);
                plan.started(1);
                first = plan.published();
            }
            _ => {}
        }
        assert_eq!(plan.child(1).is_some(), at == "started", "{at}");
        let project = plan.working.pair.project.clone();
        fs::write(project.join("text"), "written before it started").unwrap();
        let mut plan = again(plan, usize::from(at == "started"));
        if at == "stopped" {
            plan.copy_goes();
            plan.rest();
            assert_eq!(plan.row(1)["state"], "stopped");
            assert_eq!((plan.child(1), plan.copies()), (None, 0));
            continue;
        }
        if at == "started" {
            plan.rest();
            assert_eq!(plan.row(1)["state"], "interrupted");
            assert_eq!((plan.published(), plan.copies()), (first, 1));
            let calls = plan.working.pair.harness.calls();
            let sent = calls.iter().any(|call| matches!(call, RecordedCall::SendPrompt { .. }));
            assert!(!sent, "{calls:?}");
            continue;
        }
        let (_, path) = plan.starts_in_a_copy(1);
        assert_eq!(
            fs::read_to_string(path.join("text")).unwrap(),
            "written before it started",
            "{at}"
        );
        assert_ne!(first.as_ref(), Some(&path), "{at}");
        plan.until("one copy is left", |plan| plan.copies() == 1);
        assert_eq!(plan.working.pair.count("project_copies"), 1, "{at}");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AtWork {
    Both,
    AtTheOrder,
    AtTheAnswer,
    Nobody,
}

#[test]
fn a_folder_that_keeps_changing_ends_a_start_only_when_nobody_at_work_there_explains_it() {
    let mut plan = planned(FULL, &[in_a_copy_on("claude", "Check it", &[1])]);
    let parent = plan.working.parent.clone();
    let project = plan.working.pair.project.clone();
    let beside = "SELECT thread_id FROM turns WHERE state='working' AND thread_id NOT IN (
        SELECT child_thread FROM tasks WHERE child_thread IS NOT NULL) AND thread_id<>?1";
    let beside = plan.working.text(beside, &parent);
    plan.working.end(&beside, 1);
    plan.working.pair.service.set_start_again_after(HOUR);
    plan.working.pair.service.hold_copies_for_test(true);
    let mut turn = 1;
    let mut works = true;
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    let tries = [
        (AtWork::Both, 1),
        (AtWork::Both, 4),
        (AtWork::Both, 30),
        (AtWork::AtTheOrder, 30),
        (AtWork::Nobody, 30),
        (AtWork::Nobody, 30),
        (AtWork::AtTheAnswer, 30),
        (AtWork::Nobody, 30),
        (AtWork::Nobody, 30),
        (AtWork::Nobody, 0),
    ];
    for (step, &(who, hours)) in tries.iter().enumerate() {
        plan.copies_begin();
        match who {
            AtWork::AtTheOrder => {
                plan.end_parent(turn);
                works = false;
            }
            AtWork::AtTheAnswer => {
                let sent = json!({"op":"send","thread":parent,"text":"Go on."});
                assert_eq!(person(&mut plan.working.pair, &sent)["reply"], "sent");
                turn += 1;
                assert!(plan.working.prompt_in(&parent, turn).is_some());
                works = true;
            }
            _ => {}
        }
        assert_eq!(plan.copies(), 1, "{step}");
        plan.working.pair.service.end_copies_as_changing_for_test();
        if hours == 0 {
            let reason = format!(
                "A copy could not be made. Files in {} kept changing. Nothing was sent.",
                project.display()
            );
            plan.never_starts(1, &reason);
            break;
        }
        plan.until("the copy goes", |plan| plan.copies() == 0);
        plan.waits(1);
        assert_eq!(plan.copies(), 0, "{step} {who:?}");
        let rest = HOUR * hours;
        let pair = &mut plan.working.pair;
        pair.service
            .advance_waiting_tasks_after(rest.saturating_sub(MINUTE), &mut pair.log);
        plan.waits(1);
        assert_eq!(plan.copies(), 0, "{step} {who:?} was tried again too soon");
        if works && tries[step + 1].0 == AtWork::Nobody {
            plan.end_parent(turn);
            works = false;
        }
        let pair = &mut plan.working.pair;
        pair.service.advance_waiting_tasks_after(rest, &mut pair.log);
    }
    plan.copy_goes();
}

fn leave_out(plan: &mut Plan, folder: &std::path::Path) {
    let rules = json!([{"folder":folder,"allowed":[]}]);
    let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
    assert_eq!(by_person(&mut plan.working.pair, &set)["reply"], "ok");
}

#[test]
fn what_changes_while_its_copy_is_made_ends_the_task_unsent() {
    type Change = fn(&mut Plan);
    let changes: [(&str, Change); 5] = [
        (
            "The parent has to ask before work like this starts now. Give it again.",
            |plan| ask_before(&mut plan.working.pair),
        ),
        (
            "The parent’s access changed after this work was given. Give it again.",
            |plan| parent_reports(&mut plan.working, HarnessKind::OpenCode, "ask-first"),
        ),
        (
            "Fake can’t take this work: this project does not allow delegation to this harness.",
            |plan| leave_out(plan, &plan.working.pair.project.clone()),
        ),
        (
            "Fake can’t take this work: this project does not allow delegation to this harness.",
            |plan| leave_out(plan, &plan.working.pair._dir.0.join("state")),
        ),
        ("The parent’s folder changed after this work was given.", |plan| {
            let project = &plan.working.pair.project;
            fs::rename(project, project.with_extension("moved")).unwrap();
            fs::create_dir(project).unwrap();
        }),
    ];
    for (reason, change) in changes {
        let mut plan = Plan::due(FULL, &[in_a_copy("Check it", &[1])]);
        if reason.contains("folder changed") {
            plan.copy_is_published();
            change(&mut plan);
        } else {
            change(&mut plan);
            plan.working.pair.service.hold_copies_for_test(false);
        }
        plan.until("the task ends", |plan| plan.row(1).get("ended").is_some());
        let row = plan.row(1);
        assert_eq!(row["state"], "failed", "{row}");
        assert!(row["error"].as_str().unwrap().starts_with(reason), "{row}");
        assert_eq!(plan.child(1), None);
        plan.copy_goes();
    }
}

#[test]
fn a_copy_ordered_with_full_access_is_not_used_once_the_parent_is_limited_again() {
    const HAS_COMMANDS: &str = "but not in";
    const LESS_ACCESS: &str = "The parent’s access changed after this work was given. Give it again.";
    for (at_the_order, at_the_start, refusal) in [
        ("ask-first", "ask-first", Some(HAS_COMMANDS)),
        (FULL, "ask-first", Some(LESS_ACCESS)),
        (FULL, FULL, None),
    ] {
        let mut plan = planned("ask-first", &[in_a_copy("Check it", &[1])]);
        let commands = plan.working.pair._dir.0.join("state/.opencode/command");
        fs::create_dir_all(&commands).unwrap();
        fs::write(commands.join("publish.md"), "Publish it.").unwrap();
        if at_the_order == FULL {
            parent_reports(&mut plan.working, HarnessKind::OpenCode, FULL);
            plan.working.pair.service.hold_copies_for_test(true);
            plan.ends(0, "Twelve calls.", TurnOutcome::Done);
            plan.copies_begin();
            parent_reports(&mut plan.working, HarnessKind::OpenCode, at_the_start);
            plan.working.pair.service.hold_copies_for_test(false);
        } else {
            plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        }
        let Some(refusal) = refusal else {
            plan.starts_in_a_copy(1);
            continue;
        };
        plan.until("the task ends or starts", |plan| {
            plan.child(1).is_some() || plan.row(1).get("ended").is_some()
        });
        let row = plan.row(1);
        assert_eq!((&row["state"], plan.child(1)), (&json!("failed"), None), "{row}");
        assert!(row["error"].as_str().unwrap().contains(refusal), "{row}");
        plan.copy_goes();
    }
}

#[test]
fn a_folder_that_moves_while_it_is_copied_ends_the_task_unsent() {
    let mut plan = Plan::due(FULL, &[in_a_copy("Check it", &[1])]);
    let project = plan.working.pair.project.clone();
    fs::rename(&project, project.with_extension("moved")).unwrap();
    plan.working.pair.service.hold_copies_for_test(false);
    plan.until("the task ends", |plan| plan.row(1).get("ended").is_some());
    let row = plan.row(1);
    assert_eq!((&row["state"], plan.child(1)), (&json!("failed"), None), "{row}");
    assert!(!project.exists());
    plan.copy_goes();
}

#[test]
fn a_copy_that_was_replaced_before_the_task_starts_is_not_worked_in() {
    let mut plan = Plan::due(FULL, &[in_a_copy("Check it", &[1])]);
    let copy = plan.copy_is_published();
    fs::rename(&copy, plan.working.pair._dir.0.join("aside")).unwrap();
    fs::create_dir(&copy).unwrap();
    plan.until("the task ends", |plan| plan.row(1).get("ended").is_some());
    let row = plan.row(1);
    let reason = "A copy could not be made. The copy, its Git branch or its original folder";
    assert!(row["error"].as_str().unwrap().starts_with(reason), "{row}");
    assert_eq!(plan.child(1), None);
    plan.until("the copy is free", |plan| {
        plan.working.pair.count("project_copies WHERE setup IS NULL") == 1
    });
}

#[test]
fn a_copy_whose_check_never_answered_is_removed_and_the_task_starts_in_a_new_one() {
    let mut plan = Plan::due(FULL, &[in_a_copy("Check it", &[1])]);
    plan.working.pair.service.set_start_again_after(HOUR);
    let first = plan.copy_is_published();
    plan.until("the copy goes", |plan| {
        plan.working.pair.service.expire_project_checks_for_test();
        plan.copies() == 0 && plan.working.pair.count("project_copies") == 0
    });
    plan.waits(1);
    let pair = &mut plan.working.pair;
    pair.service.advance_waiting_tasks_after(HOUR, &mut pair.log);
    let (_, path) = plan.starts_in_a_copy(1);
    assert_ne!(path, first);
    assert_eq!(plan.copies(), 1);
}

#[test]
fn a_task_in_the_folder_is_told_that_what_came_before_it_changed_only_a_copy() {
    for copied in [false, true] {
        let working = parent_on(HarnessKind::OpenCode, FULL);
        fs::write(working.pair.project.join("text"), "original").unwrap();
        let first = if copied {
            in_a_copy("Write it", &[])
        } else {
            step("fake", "Write it", &[])
        };
        let mut plan = Plan::on(working, "group", &[first, step("fake", "Check it", &[1])]);
        let copy = copied.then(|| plan.starts_in_a_copy(0).1);
        plan.finish(0, "Twelve calls.");
        let prompt = plan.open(1);
        let before: Value = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
        assert_eq!(before[0].get("copy"), copy.map(|copy| json!(copy)).as_ref(), "{prompt}");
        let elsewhere = "Its changes are only in that copy, not in this folder.";
        assert_eq!(prompt.contains(elsewhere), copied, "{prompt}");
    }
}

#[test]
fn a_copy_that_cannot_be_made_ends_the_task_and_what_comes_after_it() {
    let mut last = in_a_copy("Compare it", &[1]);
    last["workspace"]["compare_with"] = json!("0".repeat(40));
    let mut plan = planned(FULL, &[last, step("fake", "Sum it up", &[2])]);
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    plan.until("the task ends", |plan| plan.row(1).get("ended").is_some());
    let error = plan.row(1)["error"].as_str().unwrap().to_owned();
    assert!(
        error.starts_with("A copy could not be made. Commit 0000000") && error.ends_with(" Nothing was sent."),
        "{error}"
    );
    assert_eq!(plan.child(1), None);
    plan.never_starts(2, "This task waited for “Compare it”, which didn’t start.");
    plan.copy_goes();
}

#[test]
fn a_task_that_is_stopped_while_its_copy_is_made_or_checked_never_starts_and_leaves_no_copy() {
    for checked in [false, true] {
        for how in ["stop", "stop everything", "archive", "the parent"] {
            let mut plan = Plan::due(FULL, &[in_a_copy("Check it", &[1])]);
            if checked {
                plan.copy_is_published();
                plan.wake();
            }
            let parent = plan.working.parent.clone();
            match how {
                "the parent" => {
                    let stopped = plan.call("cancel_task", json!({"task":plan.ids[1]}));
                    assert_eq!(stopped["ok"], true, "{stopped}");
                }
                "archive" => {
                    let archive = json!({"op":"archive","thread":parent,"archived":true});
                    assert_eq!(by_person(&mut plan.working.pair, &archive)["reply"], "archived");
                }
                "stop" => {
                    let stop = json!({"op":"stop","thread":parent});
                    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
                }
                _ => assert_eq!(
                    by_person(&mut plan.working.pair, &json!({"op":"stop-all"}))["reply"],
                    "ok"
                ),
            }
            if !checked {
                plan.rest();
                plan.working.pair.service.hold_copies_for_test(false);
            }
            plan.copy_goes();
            plan.rest();
            assert_eq!(plan.child(1), None, "{how} {checked}");
            assert_eq!(plan.copies(), 0, "{how} {checked}");
        }
    }
}

#[test]
fn a_start_that_cannot_be_saved_copies_again_only_after_a_longer_rest_each_time() {
    let mut plan = Plan::due(FULL, &[in_a_copy("Check it", &[1])]);
    let full = "CREATE TRIGGER full BEFORE UPDATE OF state ON tasks
         WHEN OLD.state='starting' BEGIN SELECT RAISE(ABORT,'full'); END";
    plan.working.pair.db.execute_batch(full).unwrap();
    plan.working.pair.service.set_start_again_after(HOUR);
    plan.copy_is_published();
    for hours in [1, 4] {
        plan.copy_goes();
        let rest = HOUR * hours;
        let pair = &mut plan.working.pair;
        pair.service
            .advance_waiting_tasks_after(rest.saturating_sub(MINUTE), &mut pair.log);
        plan.waits(1);
        assert_eq!(plan.copies(), 0, "{hours}");
        if hours == 4 {
            plan.working.pair.db.execute_batch("DROP TRIGGER full").unwrap();
        }
        let pair = &mut plan.working.pair;
        pair.service.advance_waiting_tasks_after(rest, &mut pair.log);
        if hours == 1 {
            plan.copies_begin();
        }
    }
    plan.starts_in_a_copy(1);
    assert_eq!(plan.copies(), 1);
}
