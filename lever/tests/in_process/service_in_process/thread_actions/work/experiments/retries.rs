use super::*;

mod groups;

fn choose(pair: &Pair, model: &Value, access: &str) {
    let named = json!({"instance":"opencode","name":"OpenCode","model":model,"effort":"high","access":access});
    pair.db
        .execute(
            "UPDATE turns SET delegate=?1 WHERE thread_id=?2",
            (named.to_string(), &pair.caller),
        )
        .unwrap();
}

fn failed_experiment(as_reviewer: bool) -> (Working, Value) {
    let mut work = parent_on(HarnessKind::OpenCode, FULL);
    let parent = work.parent.clone();
    let pair = &mut work.pair;
    install_copy_tools(pair);
    let marker = pair._dir.0.join("no-copy");
    std::fs::write(&marker, "").unwrap();
    let mut choice = with(
        "opencode",
        &json!({"access":"parent","workspace":{"type":"system_copy"}}),
    );
    let first = if as_reviewer {
        choose(pair, &choice["model"], "parent");
        choice["role"] = json!("reviewer");
        let mut ordinary = choice.clone();
        ordinary.as_object_mut().unwrap().remove("workspace");
        let call = tool(pair, "main", "delegate", asking::request("first", &[ordinary]));
        let card = pair.request(&call);
        assert_eq!(pair.answer(&card, "in-system-copy")["reply"], "ok");
        asking::receipt(&pair.next())
    } else {
        by_person(
            pair,
            &json!({"op":"delegate","thread":parent,"turn":1,"key":"first","assignments":[choice]}),
        )
    };
    let task = &first["tasks"][0];
    assert_eq!(task["system_copy"]["state"], "preparing", "{first}");
    let child = task["child"].as_str().unwrap();
    child.clone_into(&mut work.child);
    open_on(&mut work, child, "first", READS, choice["model"].as_str().unwrap());
    until(&mut work, "copy creation to fail", |work| {
        work.task_of(child) == "failed"
    });
    work.finishes(&parent, 1);
    work.prompt_in(&parent, 2).unwrap();
    std::fs::remove_file(marker).unwrap();
    (work, choice)
}

fn replacement(work: &mut Working, choice: Value) -> Value {
    let as_reviewer = choice["role"].is_string();
    let call = tool(&work.pair, "main", "delegate", asking::request("another", &[choice]));
    if as_reviewer {
        work.pair.request(&call)
    } else {
        asked(&mut work.pair, &call)
    }
}

#[test]
fn a_failed_experiment_can_retry_once_in_a_fresh_system_copy() {
    for as_reviewer in [false, true] {
        let (mut work, choice) = failed_experiment(as_reviewer);
        let retry = replacing(&work, 0, 0, choice.clone());
        let call = tool(
            &work.pair,
            "main",
            "delegate",
            asking::request("retry", std::slice::from_ref(&retry)),
        );
        let given = asking::receipt(&work.pair.response(&call));
        let task = &given["tasks"][0];
        assert_eq!(task["access"], "files-only", "{task}");
        assert_ne!(task["child"], work.child);
        assert_eq!(task["system_copy"]["owner"], task["child"], "{task}");
        let consumed = asking::reply(&mut work.pair, asking::request("used", &[retry]));
        assert_eq!(consumed["ok"], false, "{consumed}");
        assert_eq!(work.pair.count("meta WHERE key GLOB 'task_retry:*'"), 1);
        let card = replacement(&mut work, choice);
        assert!(card["detail"].as_str().unwrap().contains("Requested:"), "{card}");
        assert_eq!(asking::tasks(&work.pair), 2);
    }
}

#[test]
fn a_skipped_member_link_leaves_the_original_experiment_available_to_retry() {
    let (mut work, choice) = failed_experiment(true);
    let choice = replacing(&work, 0, 0, choice);
    let pair = &mut work.pair;
    pair.db
        .execute_batch(
            "CREATE TRIGGER skip_member BEFORE INSERT ON meta WHEN NEW.key GLOB 'message_member:*'
             BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    let reply = asking::reply(pair, asking::request("retry", std::slice::from_ref(&choice)));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(asking::tasks(pair), 1);
    assert_eq!(pair.count("meta WHERE key GLOB 'task_retry:*'"), 0);
    pair.db.execute_batch("DROP TRIGGER skip_member").unwrap();
    let given = asking::receipt(&asking::reply(pair, asking::request("fresh", &[choice])));
    assert_eq!(given["tasks"][0]["system_copy"]["state"], "preparing", "{given}");
    assert_eq!(
        pair.count("meta WHERE key GLOB 'message_member:*' AND value->>'$.retry'=1"),
        1
    );
}

#[test]
fn a_refused_experiment_in_a_partial_group_keeps_its_placement_for_a_retry() {
    let mut work = parent_on(HarnessKind::OpenCode, FULL);
    install_copy_tools(&mut work.pair);
    let missing = with("codex", &json!({"model":"missing"}));
    let mut experiment = with("opencode", &json!({"workspace":{"type":"system_copy"},"after":[1]}));
    let request = json!({
        "op":"delegate","thread":work.parent,"turn":1,"key":"partial",
        "assignments":[missing,experiment,asking::assign("fake")]
    });
    work.pair
        .db
        .execute_batch(
            "CREATE TRIGGER skip_copy BEFORE INSERT ON meta WHEN NEW.key GLOB 'refused_system_copy:*'
         BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    let blocked = by_person(&mut work.pair, &request);
    assert_eq!(blocked["reply"], "error", "{blocked}");
    assert_eq!(asking::tasks(&work.pair), 0);
    work.pair.db.execute_batch("DROP TRIGGER skip_copy").unwrap();
    let given = by_person(&mut work.pair, &request);
    assert!(given["tasks"][0]["refusal"].is_string(), "{given}");
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    assert!(given["tasks"][2]["child"].is_string(), "{given}");
    let ordinary = replacing(&work, 0, 1, asking::assign("opencode"));
    let card = replacement(&mut work, ordinary);
    assert!(card["detail"].as_str().unwrap().contains(" · System copy"), "{card}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    experiment.as_object_mut().unwrap().remove("after");
    experiment["replaces_task"] = given["tasks"][1]["task"].clone();
    let call = tool(&work.pair, "main", "delegate", asking::request("retry", &[experiment]));
    let again = asking::receipt(&work.pair.response(&call));
    assert_eq!(again["tasks"][0]["system_copy"]["state"], "preparing", "{again}");
}

#[test]
fn a_refused_experiment_in_a_partial_group_cannot_raise_a_chosen_limit() {
    let mut work = parent_on(HarnessKind::OpenCode, FULL);
    let pair = &mut work.pair;
    install_copy_tools(pair);
    let experiment = with(
        "opencode",
        &json!({"access":"parent","workspace":{"type":"system_copy"}}),
    );
    choose(pair, &experiment["model"], "files-only");
    let request = asking::request("partial", &[experiment, asking::assign("fake")]);
    let call = tool(pair, "main", "delegate", request);
    let card = asked(pair, &call);
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    let given = asking::receipt(&pair.next());
    let task = &given["tasks"][0];
    assert!(
        task["refusal"].as_str().unwrap().contains("permission to edit"),
        "{given}"
    );
    assert!(given["tasks"][1]["child"].is_string(), "{given}");
    let id = task["task"].as_str().unwrap();
    assert_eq!(
        work.text(
            "SELECT limited_to FROM tasks WHERE id=?1 AND person_chose AND system_copy IS NULL",
            id
        ),
        "files-only"
    );
    groups::report_failure(&mut work, &given["tasks"][1], MODEL);
    let ordinary = replacing(&work, 0, 0, asking::asks("opencode", "files-only"));
    let again = asking::receipt(&asking::reply(&mut work.pair, asking::request("retry", &[ordinary])));
    assert_eq!(again["tasks"][0]["access"], "files-only", "{again}");
    assert!(again["tasks"][0].get("system_copy").is_none(), "{again}");
}

#[test]
fn a_failed_experiment_needs_confirmation_to_move_into_the_project() {
    for as_reviewer in [false, true] {
        let (mut work, mut choice) = failed_experiment(as_reviewer);
        let fields = choice.as_object_mut().unwrap();
        fields.remove("workspace");
        if as_reviewer {
            fields.remove("access");
        }
        let choice = replacing(&work, 0, 0, choice);
        let card = replacement(&mut work, choice);
        let detail = card["detail"].as_str().unwrap();
        assert!(detail.lines().next().unwrap().ends_with(" · System copy"), "{detail}");
        assert!(detail.contains("Access: Full access"), "{detail}");
        assert!(!detail.contains("more than you chose"), "{detail}");
        assert_eq!(asking::tasks(&work.pair), 1);
        assert_eq!(work.pair.answer(&card, "in-system-copy")["reply"], "ok");
        let given = asking::receipt(&work.pair.next());
        let task = &given["tasks"][0];
        assert_eq!(task["access"], "files-only", "{task}");
        assert_eq!(task["system_copy"]["owner"], task["child"], "{task}");
    }
}

#[test]
fn moving_an_ordinary_retry_into_a_system_copy_needs_consent_and_a_writable_choice() {
    for access in ["parent", "files-only"] {
        let mut work = parent_on(HarnessKind::OpenCode, FULL);
        let parent = work.parent.clone();
        install_copy_tools(&mut work.pair);
        let ordinary = asking::asks("opencode", access);
        let first = by_person(
            &mut work.pair,
            &json!({"op":"delegate","thread":parent,"turn":1,"key":"first","assignments":[ordinary]}),
        );
        let task = &first["tasks"][0];
        let child = task["child"].as_str().unwrap();
        open_on(
            &mut work,
            child,
            "first",
            task["mode"].as_str().unwrap(),
            ordinary["model"].as_str().unwrap(),
        );
        work.prompt_in(child, 1).unwrap();
        work.pair.selected(HarnessEvent::PromptFinished {
            thread_id: child.to_owned(),
            turn: 1,
            outcome: TurnOutcome::Failed("No result".into()),
        });
        until(&mut work, "the ordinary assignment to fail", |work| {
            work.task_of(child) == "failed"
        });
        work.finishes(&parent, 1);
        work.prompt_in(&parent, 2).unwrap();
        let experiment = with(
            "opencode",
            &json!({"access":"parent","workspace":{"type":"system_copy"}}),
        );
        let experiment = replacing(&work, 0, 0, experiment);
        if access == "parent" {
            let card = replacement(&mut work, experiment);
            let detail = card["detail"].as_str().unwrap();
            assert!(
                detail.starts_with("Requested:") && detail.contains("In a system copy"),
                "{detail}"
            );
        } else {
            let call = tool(&work.pair, "main", "delegate", asking::request("retry", &[experiment]));
            refused(&work.pair.response(&call), "permission to edit");
            let writer = replacing(&work, 0, 0, asking::asks("opencode", "parent"));
            let card = replacement(&mut work, writer);
            assert!(!card.to_string().contains("in-system-copy"), "{card}");
            assert!(
                card["detail"]
                    .as_str()
                    .unwrap()
                    .contains("more than you chose for it: Files only"),
                "{card}"
            );
        }
        assert_eq!(asking::tasks(&work.pair), 1);
    }
}
