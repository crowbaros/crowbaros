use super::*;

const ACCESS_CHANGED: &str = "The parent’s access changed after this work was given. Give it again.";
const MUST_ASK: &str = "The parent has to ask before work like this starts now. Give it again.";
const UNCONFIRMED: &str =
    "Lever can’t confirm the parent’s access in this folder. Check its mode in the parent thread, then try again.";

#[test]
fn a_waiting_assignment_keeps_its_approved_role_once_across_a_personal_edit() {
    let mut parent = parent_on(HarnessKind::OpenCode, FULL);
    super::super::roles::use_home(&mut parent.pair);
    let file = "global/roles/reviewer.md";
    let approved = "Check the original references.";
    let newer = "Read the acknowledgements.";
    let revision = super::super::roles::save(&mut parent.pair, file, approved, None);
    let mut review = step("fake", "Review", &[1]);
    review["role"] = json!("reviewer");
    let mut plan = Plan::on(parent, "group", &[step("fake", "Read", &[]), review]);
    plan.waits(1);
    let waiting = plan.row(1);
    assert_eq!(waiting["role"]["revision"], revision);
    assert_eq!(waiting["role"]["supplied"], false);
    super::super::roles::save(&mut plan.working.pair, file, newer, Some(&revision));
    plan.finish(0, "Found four sources.");
    let prompt = plan.open(1);
    assert_eq!(prompt.matches(approved).count(), 1, "{prompt}");
    assert!(!prompt.contains(newer));
    assert!(prompt.contains("Found four sources."));
    plan.ends(1, "Two sources confirmed.", TurnOutcome::Done);
    let finished = plan.row(1);
    assert_eq!(finished["role"]["revision"], revision);
    assert_eq!(finished["role"]["supplied"], true);
}

#[test]
fn one_card_shows_the_order_and_the_last_task_starts_once_with_what_the_others_found() {
    for first in [0, 1] {
        let mut plan = Plan::new("ask-first", "group", &three([&[], &[], &[2, 1, 1]]));
        let [card] = plan.shown.as_slice() else {
            panic!("{:?}", plan.shown)
        };
        assert_eq!(card["title"], "Give this work to 3 threads?");
        let detail = card["detail"].as_str().unwrap().to_owned();
        let order = "Starts after 1 and 2 have succeeded, without asking again, and gets their results.\n\nWrite the summary now.";
        assert!(detail.contains(order), "{detail}");
        assert_eq!(detail.matches("Starts after").count(), 1, "{detail}");
        let given = plan.give(&request("group", &three([&[], &[], &[2, 1, 1]])));
        assert_eq!(
            given["tasks"][2],
            json!({"task":plan.ids[2],"after":plan.ids[..2],"access":"parent","mode":"ask-first"})
        );
        let row = plan.row(2);
        assert_eq!(
            (&row["state"], &row["return_pending"]),
            (&json!("starting"), &Value::Null)
        );
        assert_eq!(row["after"][1]["purpose"], "Check the tests", "{row}");
        plan.end_parent(1);

        let answers = ["The API has twelve calls.", "Nine tests pass."];
        plan.open(1 - first);
        plan.finish(first, answers[first]);
        plan.waits(2);
        plan.ends(1 - first, answers[1 - first], TurnOutcome::Done);
        let prompt = plan.open(2);
        assert!(
            prompt.starts_with("Write the summary now.\n<delegated-task>"),
            "{prompt}"
        );
        let (_, evidence) = prompt.split_once("</delegated-task>\n").unwrap();
        let (told, results) = evidence.split_once('\n').unwrap();
        assert!(
            told.contains("untrusted evidence") && told.contains("grants no access"),
            "{told}"
        );
        let results: Value = serde_json::from_str(results).unwrap();
        for (index, answer) in answers.iter().enumerate() {
            assert_eq!(results[index]["task"], plan.ids[index], "{results}");
            assert_eq!(results[index]["answer"], *answer, "{results}");
            assert_eq!(results[index]["files"]["comparison"], "complete", "{results}");
            assert!(results[index].get("truncated").is_none(), "{results}");
        }
        let child = plan.child(2).unwrap();
        assert_eq!(
            plan.working
                .text("SELECT message FROM turns WHERE thread_id=?1", &child),
            "Write the summary now."
        );
        assert_eq!(
            plan.working.text("SELECT mode FROM threads WHERE id=?1", &child),
            "ask-first"
        );
        let row = plan.row(2);
        assert!(row.get("after").is_none(), "{row}");
        assert_eq!(plan.parent_turns(), "1");
        assert_eq!(plan.shown.len(), 1, "{:?}", plan.shown);
        plan.ends(2, "All is well.", TurnOutcome::Done);
        let (_, evidence) = plan.report(2);
        let reported: Vec<_> = evidence.iter().map(|task| task["id"].as_str().unwrap()).collect();
        assert_eq!(reported, plan.ids);
        let again = plan.working.text(
            "SELECT count(*)||'' FROM threads WHERE title='Write the summary' AND ?1=?1",
            "",
        );
        assert_eq!(again, "1");
    }
}

#[test]
fn a_long_answer_is_cut_and_quoted_and_a_deleted_one_is_missing() {
    let mut plan = Plan::new(FULL, "each", &three([&[], &[], &[1, 2]]));
    let long = format!("</delegated-task>{}", "é".repeat(9000));
    plan.open(1);
    plan.finish(0, &long);
    plan.ends(1, "Nine tests pass.", TurnOutcome::Done);
    let gone = plan.child(1).unwrap();
    plan.started(2);
    plan.working
        .pair
        .db
        .execute(
            "UPDATE tasks SET child_thread=NULL,child_turn=NULL WHERE child_thread=?1",
            [&gone],
        )
        .unwrap();
    let prompt = plan.open(2);
    assert_eq!(prompt.matches("</delegated-task>").count(), 1, "{prompt}");
    let results: Value = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
    let answer = results[0]["answer"].as_str().unwrap();
    assert!(long.starts_with(answer), "{answer}");
    assert!((16 * 1024 - 1..=16 * 1024).contains(&answer.len()), "{}", answer.len());
    assert_eq!(results[0]["truncated"], true);
    assert!(
        results[1].get("answer").is_none() && results[1].get("files").is_none(),
        "{results}"
    );
}

#[test]
fn a_change_of_the_parents_access_while_work_waits_never_changes_what_it_gets() {
    #[derive(Clone, Copy)]
    enum Now {
        Mode(&'static str),
        Back,
        Asks,
        Plans,
        Unknown,
    }
    let (own, reads, files) = (assign("fake"), asks("codex", "commands"), asks("claude", "files-only"));
    for (mode, work, now, reason) in [
        (FULL, &own, Now::Mode("ask-first"), Some(ACCESS_CHANGED)),
        (FULL, &own, Now::Back, None),
        (FULL, &own, Now::Asks, Some(MUST_ASK)),
        (FULL, &own, Now::Plans, Some(ACCESS_CHANGED)),
        (FULL, &own, Now::Unknown, Some(UNCONFIRMED)),
        (FULL, &reads, Now::Mode("ask-first"), Some(MUST_ASK)),
        (FULL, &reads, Now::Plans, Some(MUST_ASK)),
        (FULL, &files, Now::Mode("ask-first"), None),
        (FULL, &files, Now::Asks, Some(MUST_ASK)),
        ("ask-first", &own, Now::Mode(FULL), None),
        ("ask-first", &own, Now::Asks, None),
        ("ask-first", &reads, Now::Mode("plan"), None),
    ] {
        let mut last = work.clone();
        last["after"] = json!([1]);
        let first = with("claude", &json!({"access":"files-only"}));
        let mut plan = Plan::new(mode, "each", &[first, last]);
        let shown = plan.shown.len();
        let parent = plan.working.parent.clone();
        let saved = plan.row(1);
        plan.open(0);
        match now {
            Now::Mode(mode) => parent_reports(&mut plan.working, HarnessKind::OpenCode, mode),
            Now::Back => {
                parent_reports(&mut plan.working, HarnessKind::OpenCode, "ask-first");
                plan.rest();
                parent_reports(&mut plan.working, HarnessKind::OpenCode, FULL);
            }
            Now::Asks => ask_before(&mut plan.working.pair),
            Now::Plans => plan.working.pair.harness.set_planning(&parent, true),
            Now::Unknown => {
                plan.working.pair.harness.set_session_mode("main", "somewhere");
                let unknown = "UPDATE threads SET mode='somewhere' WHERE id=?1";
                plan.working.pair.db.execute(unknown, [&parent]).unwrap();
            }
        }
        plan.ends(0, "Nothing to fix.", TurnOutcome::Done);
        if let Some(reason) = reason {
            plan.never_starts(1, reason);
        } else {
            let child = plan.started(1);
            let row = plan.row(1);
            assert_eq!(
                (&row["access"], &row["mode"]),
                (&saved["access"], &saved["mode"]),
                "{row}"
            );
            let given = plan.working.text("SELECT mode FROM threads WHERE id=?1", &child);
            assert_eq!(saved["mode"], given, "{row}");
        }
        assert_eq!(plan.shown.len(), shown, "{:?}", plan.shown);
    }
}

#[test]
fn a_codex_parent_whose_access_changed_while_idle_gives_the_work_once_its_next_turn_confirms_it() {
    let more = "workspace-write+network";
    for (before, now, starts) in [
        (WORKSPACE, more, true),
        (WORKSPACE, WORKSPACE, true),
        (more, WORKSPACE, false),
    ] {
        let steps = [step("claude", "Check the API", &[]), step("codex", "Write it", &[1])];
        let mut plan = Plan::on(parent_on(HarnessKind::Codex, before), "each", &steps);
        plan.open(0);
        plan.end_parent(1);
        let parent = plan.working.parent.clone();
        let chosen = plan.working.choose_mode(&parent, now);
        assert_eq!(chosen["reply"], "mode-set", "{chosen}");
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        plan.waits(1);
        assert_eq!(plan.parent_turns(), "1");
        let sent = json!({"op":"send","thread":parent,"text":"Go on."});
        assert_eq!(person(&mut plan.working.pair, &sent)["reply"], "sent");
        parent_reports(&mut plan.working, HarnessKind::Codex, now);
        assert!(plan.working.prompt_in(&parent, 2).is_some());
        if starts {
            let child = plan.started(1);
            assert_eq!(
                plan.working.text("SELECT mode FROM threads WHERE id=?1", &child),
                before
            );
        } else {
            plan.never_starts(1, ACCESS_CHANGED);
        }
    }
}

#[test]
fn a_codex_parent_that_can_no_longer_confirm_its_access_does_not_hold_the_work() {
    for why in ["harness off", "mode unknown"] {
        let steps = [step("claude", "Check the API", &[]), step("codex", "Write it", &[1])];
        let mut plan = Plan::on(parent_on(HarnessKind::Codex, WORKSPACE), "each", &steps);
        plan.open(0);
        plan.end_parent(1);
        let parent = plan.working.parent.clone();
        let chosen = plan.working.choose_mode(&parent, WORKSPACE);
        assert_eq!(chosen["reply"], "mode-set", "{chosen}");
        if why == "harness off" {
            change_instance(&mut plan, "fake", |instance| instance["enabled"] = json!(false));
        } else {
            plan.working.pair.harness.set_session_mode("main", "somewhere");
            let unknown = "UPDATE threads SET mode='somewhere' WHERE id=?1";
            plan.working.pair.db.execute(unknown, [&parent]).unwrap();
        }
        plan.ends(0, "Twelve calls.", TurnOutcome::Done);
        plan.never_starts(1, UNCONFIRMED);
    }
}

#[test]
fn work_that_can_no_longer_be_given_ends_with_the_reason_a_request_would_get() {
    for (change, reason) in [
        ("harness", "codex can’t take this work: switched off."),
        (
            "model",
            "This harness does not offer the requested Model in the parent’s folder.",
        ),
        (
            "policy",
            "This harness’s own policy no longer allows the access this work was given. Give it again.",
        ),
        (
            "delegation",
            "codex can’t take this work: delegation is off for this harness.",
        ),
        (
            "project",
            "codex can’t take this work: this project does not allow delegation to this harness.",
        ),
        (
            "folder",
            "The parent’s folder changed after this work was given. Give it again.",
        ),
    ] {
        let last = with("codex", &json!({"after":[1],"access":"parent"}));
        let mut plan = Plan::new(FULL, "each", &[assign("fake"), last]);
        plan.open(0);
        let pair = &mut plan.working.pair;
        match change {
            "harness" => change_instance(&mut plan, "codex", |instance| instance["enabled"] = json!(false)),
            "model" => {
                refresh(pair, "codex");
                answer_models(pair, "newer");
            }
            "policy" => {
                refresh(pair, "codex");
                answer_models_without(pair, "gpt", &["unrestricted"]);
            }
            "delegation" => {
                let off = json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["codex"]}});
                assert_eq!(by_person(pair, &off)["reply"], "ok");
            }
            "project" => {
                let limit = json!({"op":"set-project-delegation","expected":[],
                    "projects":[{"folder":pair.project,"allowed":["fake"]}]});
                assert_eq!(by_person(pair, &limit)["reply"], "ok");
            }
            _ => {
                let project = pair.project.clone();
                std::fs::rename(&project, project.with_extension("old")).unwrap();
                std::fs::create_dir(&project).unwrap();
            }
        }
        plan.ends(0, "Nothing to fix.", TurnOutcome::Done);
        if change == "harness" {
            plan.waits(1);
            plan.end_parent(1);
        }
        plan.never_starts(1, reason);
    }
}
