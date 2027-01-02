use super::*;

fn choice() -> Value {
    let pick = |role: &str| {
        json!({
            "role": role,
            "target": {"instance":"review-codex","model":"gpt-5.4","effort":"high"},
            "access":"commands"
        })
    };
    json!({"kind":"saved","choice":{"team":"second-look","members":[pick("researcher"), pick("reviewer")]}})
}

fn send(svc: &mut Service, log: &mut Log, thread: &str, delegate: &Value) -> Value {
    let request = json!({"op":"send","thread":thread,"text":"Check the total.","delegate":delegate});
    svc.handle_request(1, true, false, &request, log)
        .reply
        .unwrap_or_else(|| project_reply(svc, log, 1))
}

#[test]
fn a_message_with_a_team_checks_the_whole_pick_and_keeps_the_persons_limits() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path, thread, auth) = setup_delegate_environment(&dir);
    let db = rusqlite::Connection::open(&path).unwrap();
    let whenever = json!({"op":"set-delegation","expected":{},"delegation":{"when":"whenever-useful"}});
    assert_eq!(
        svc.handle_request(1, true, false, &whenever, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    let mut pick = choice();
    for (field, wrong) in [("model", "missing"), ("instance", "missing"), ("effort", "missing")] {
        let mut old = pick.clone();
        old["choice"]["members"][1]["target"][field] = json!(wrong);
        let reply = send(&mut svc, &mut log, &thread, &old);
        assert_eq!(reply["code"], "refused", "{reply}");
        assert_eq!(turn_count(&db, &thread), 1);
    }
    for field in ["role", "continue_child", "source"] {
        let mut old = pick.clone();
        old["choice"]["members"][1][field] = json!(if field == "source" {
            "global/roles/reviewer.md"
        } else {
            "missing"
        });
        if field == "source" {
            old["choice"]["members"][1]["blob"] = json!("a".repeat(40));
        }
        assert_eq!(send(&mut svc, &mut log, &thread, &old)["code"], "refused");
        assert_eq!(turn_count(&db, &thread), 1);
    }
    let mut incomplete = pick.clone();
    incomplete["choice"]["members"].as_array_mut().unwrap().pop();
    assert_eq!(send(&mut svc, &mut log, &thread, &incomplete)["code"], "refused");
    pick["choice"]["members"][0]["access"] = json!("parent");
    handle.take_calls();
    let sent = send(&mut svc, &mut log, &thread, &pick);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let ctx = drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 2).unwrap();
    let section = ctx
        .split_once("<delegation-target>")
        .unwrap()
        .1
        .split_once("</delegation-target>")
        .unwrap()
        .0;
    for expected in [
        r#""team":"second-look""#,
        r#""role":"researcher""#,
        r#""role":"reviewer""#,
        r#""access":"commands""#,
    ] {
        assert!(section.contains(expected), "{section}");
    }
    assert!(!section.contains(r#""access":"parent""#));
    let record = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert_eq!(record["turns"][1]["delegate"]["saved"], pick["choice"]);
    assert_eq!(task_count(&db), 0);
    let member = |role: &str| json!({"role":role,"instance":"review-codex","model":"gpt-5.4","effort":"high","brief":"Check the total."});
    let mut call = delegate_call(&auth, "exact", json!([member("researcher"), member("reviewer")]));
    call["arguments"]["team"] = json!("second-look");
    let reply = svc
        .handle_request(2, false, true, &call, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 2));
    assert_eq!(reply["ok"], true, "{reply}");
    let receipt: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(receipt["tasks"][0]["access"], "parent", "{receipt}");
    assert_eq!(receipt["tasks"][1]["access"], "commands", "{receipt}");
    assert_eq!(task_count(&db), 2);
    let chosen: i64 = db
        .query_row("SELECT count(*) FROM tasks WHERE person_chose", [], |r| r.get(0))
        .unwrap();
    assert_eq!(chosen, 2);
}

#[test]
fn active_private_input_cannot_enter_a_role_or_an_escaped_team_field() {
    let dir = TempDir::new();
    let runtime = TempDir::mounted();
    std::fs::set_permissions(&runtime.0, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let mut parent = Parent::new(&dir);
    parent.svc.set_secret_runtime_dir_for_test(runtime.0.clone());
    parent.svc.use_agent_home_for_test(dir.0.clone());
    let message = json!({"op":"send","thread":parent.thread,"text":"Review","secrets":{"Example":"example-value"}});
    assert_eq!(parent.ask(&message)["reply"], "sent");
    for (path, text) in [
        ("global/roles/reviewer.md", "Use example-value."),
        ("global/roles/example-value.md", "Check the figure."),
        ("project/example-value/roles/reviewer.md", "Check the figure."),
        (
            "harness/example-value/teams/check.json",
            r#"{"members":[{"role":"reviewer"}]}"#,
        ),
        (
            "global/teams/check.json",
            r#"{"members":[{"role":"\u0065xample-value"}]}"#,
        ),
    ] {
        let save = json!({"op":"agent-home","action":"edit","path":path,"text":text});
        let reply = parent.ask(&save);
        assert_eq!(reply["code"], "refused", "{reply}");
        assert!(!reply.to_string().contains("example-value"));
    }
    let list = parent.ask(&json!({"op":"agent-home","action":"list"}));
    assert_eq!(list["paths"], json!([]), "{list}");
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn a_secret_cannot_follow_a_team_with_a_read_only_member_in_either_position() {
    let dir = TempDir::new();
    let mut parent = Parent::new(&dir);
    for index in [0, 1] {
        let mut pick = choice();
        pick["choice"]["members"][index]["access"] = json!("parent");
        let request = json!({"op":"send","thread":parent.thread,"text":"Check the sum.",
            "delegate":pick,"secrets":{"Example":"synthetic-field"}});
        let blocked = parent.ask(&request);
        assert_eq!(blocked["code"], "refused");
        assert_eq!(
            blocked["message"],
            "Remove the secret before sending to a read-only delegate."
        );
        assert_eq!(turn_count(&parent.db, &parent.thread), 1);
        assert_eq!(task_count(&parent.db), 0);
    }
}

fn personal_choice(parent: &mut Parent) -> Value {
    let listed = parent.ask(&json!({"op":"delegate-targets","thread":parent.thread}));
    let selected = &listed["saved"];
    let role = selected["roles"]["review-codex"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["name"] == "reviewer")
        .unwrap();
    let team = selected["teams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|team| team["name"] == "second-look")
        .unwrap();
    let mut pick = choice();
    assert!(role["blob"].is_string() && team["blob"].is_string(), "{listed}");
    pick["choice"]["members"][1]["source"] = role["source"]["selected"].clone();
    pick["choice"]["members"][1]["blob"] = role["blob"].clone();
    pick["choice"]["team_source"] = team["source"]["selected"].clone();
    pick["choice"]["team_blob"] = team["blob"].clone();
    pick
}

const TEAM: &str = "global/teams/second-look.json";
const ROLE: &str = "global/roles/reviewer.md";

fn save_definitions(parent: &mut Parent) -> Value {
    let save = json!({"op":"agent-home","action":"edit","path":ROLE,"text":"Check footnotes."});
    assert_eq!(parent.ask(&save)["result"], "saved");
    let team = json!({"members":[{"role":"researcher"},{"role":"reviewer"}]});
    let save = json!({"op":"agent-home","action":"edit","path":TEAM,"text":team.to_string()});
    let saved = parent.ask(&save);
    assert_eq!(saved["result"], "saved", "{saved}");
    saved["revision"].clone()
}

#[test]
fn an_unrelated_save_keeps_the_exact_team_choice_after_send() {
    let dir = TempDir::new();
    let mut parent = Parent::new(&dir);
    parent.svc.use_agent_home_for_test(dir.0.clone());
    let whenever = json!({"op":"set-delegation","expected":{},"delegation":{"when":"whenever-useful"}});
    assert_eq!(parent.ask(&whenever)["reply"], "ok");
    save_definitions(&mut parent);
    let pick = personal_choice(&mut parent);
    assert_eq!(
        send(&mut parent.svc, &mut parent.log, &parent.thread, &pick)["reply"],
        "sent"
    );
    parent.prompted(2);
    let edit = json!({"op":"agent-home","action":"edit","path":"global/instructions/style.md","text":"Check tables."});
    assert_eq!(parent.ask(&edit)["result"], "saved");
    assert_eq!(personal_choice(&mut parent), pick);
    let member = |role: &str| json!({"role":role,"instance":"review-codex","model":"gpt-5.4","effort":"high","brief":"Check the total."});
    let mut call = delegate_call(&parent.auth, "exact", json!([member("researcher"), member("reviewer")]));
    call["arguments"]["team"] = json!("second-look");
    let result = parent
        .svc
        .handle_request(2, false, true, &call, &mut parent.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut parent.svc, &mut parent.log, 2));
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(task_count(&parent.db), 2);
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn a_queued_team_rechecks_only_the_files_the_person_chose() {
    for edit in [None, Some("global/instructions/style.md"), Some(ROLE), Some(TEAM)] {
        let dir = TempDir::new();
        let mut parent = Parent::new(&dir);
        parent.svc.use_agent_home_for_test(dir.0.clone());
        parent.begins(2, None);
        let revision = save_definitions(&mut parent);
        let pick = personal_choice(&mut parent);
        let request = json!({"op":"send","thread":parent.thread,"text":"Review the change.","delegate":pick});
        let queued = parent
            .svc
            .handle_request(1, true, false, &request, &mut parent.log)
            .reply
            .unwrap_or_else(|| queued_reply(&mut parent.svc, &mut parent.log, 1));
        assert_eq!(queued["reply"], "queued", "{queued}");
        let change = matches!(edit, Some(ROLE | TEAM));
        if let Some(edited) = edit {
            let mut newer = json!({"op":"agent-home","action":"edit","path":edited,"text":"Check calculations."});
            if change {
                newer["expected"] = revision;
            }
            if edited == TEAM {
                newer["text"] = json!(
                    r#"{"members":[{"role":"researcher"},{"role":"reviewer","target":{"instance":"review-codex","model":"gpt-5.4","effort":"high"}}]}"#
                );
            }
            assert_eq!(parent.ask(&newer)["result"], "saved");
        }
        parent.ends(2);
        let start = std::time::Instant::now();
        loop {
            parent.svc.on_wake(&mut parent.log);
            let record = parent.ask(&json!({"op":"resume","thread":parent.thread}));
            if record.to_string().contains("The saved role or team changed.") {
                assert!(change, "An unrelated edit dropped the queued message: {edit:?}");
                assert_eq!(turn_count(&parent.db, &parent.thread), 2);
                break;
            }
            if !change && turn_count(&parent.db, &parent.thread) == 3 {
                assert_eq!(record["turns"][2]["delegate"]["saved"], pick["choice"], "{record}");
                parent.prompted(3);
                break;
            }
            assert!(start.elapsed() < LIMIT, "{record}");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(task_count(&parent.db), 0);
        parent.svc.shutdown(&mut parent.log).unwrap();
    }
}

#[test]
fn a_substitute_role_on_the_same_model_still_needs_confirmation() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path, thread, auth) = setup_delegate_environment(&dir);
    let db = rusqlite::Connection::open(path).unwrap();
    let whenever = json!({"op":"set-delegation","expected":{},"delegation":{"when":"whenever-useful"}});
    assert_eq!(
        svc.handle_request(1, true, false, &whenever, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    let member = &choice()["choice"]["members"][1];
    let role = json!({"kind":"saved","choice":{"members":[member]}});
    assert_eq!(send(&mut svc, &mut log, &thread, &role)["reply"], "sent");
    drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 2).unwrap();
    let changed = delegate_call(
        &auth,
        "changed",
        json!([{"role":"researcher","instance":"review-codex","model":"gpt-5.4","effort":"high","access":"commands","brief":"Read the table."}]),
    );
    let asked = svc.handle_request(2, false, true, &changed, &mut log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    let deadline = std::time::Instant::now() + LIMIT;
    loop {
        let effects = svc.on_wake(&mut log);
        assert!(effects.replies.iter().all(|reply| reply.peer_id != 2));
        if let Some(card) = effects.broadcasts.into_iter().find(|b| b.message["event"] == "request") {
            let text = card.message["detail"].as_str().unwrap();
            assert!(
                text.contains("Requested: Role reviewer") && text.contains("Role researcher"),
                "{text}"
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(task_count(&db), 0);
}

fn begin_reviewer(parent: &mut Parent, turn: u64) {
    let member = &choice()["choice"]["members"][1];
    let role = json!({"kind":"saved","choice":{"members":[member]}});
    let reply = send(&mut parent.svc, &mut parent.log, &parent.thread, &role);
    assert_eq!(reply["turn"], turn, "{reply}");
    parent.prompted(turn);
}

fn assignment_for(role: &str) -> Value {
    let mut choices = target("gpt-5.4");
    choices[0]["role"] = json!(role);
    choices
}

fn require_replacement(parent: &mut Parent, choices: Value) {
    require_review(parent, choices, "Requested: Role reviewer");
}

fn receipt_or_card(parent: &mut Parent, key: &str, choices: Value) -> Result<Value, Value> {
    let call = delegate_call(&parent.auth, key, choices);
    let asked = parent.svc.handle_request(2, false, true, &call, &mut parent.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    if let Some(card) = asked.broadcasts.into_iter().find(|b| b.message["event"] == "request") {
        return Err(card.message);
    }
    let deadline = std::time::Instant::now() + LIMIT;
    loop {
        let effects = parent.svc.on_wake(&mut parent.log);
        if let Some(reply) = effects.replies.into_iter().find(|reply| reply.peer_id == 2) {
            assert_eq!(reply.message["ok"], true, "{}", reply.message);
            return Ok(serde_json::from_str(reply.message["text"].as_str().unwrap()).unwrap());
        }
        if let Some(card) = effects.broadcasts.into_iter().find(|b| b.message["event"] == "request") {
            return Err(card.message);
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn require_review(parent: &mut Parent, choices: Value, requested: &str) {
    let before = task_count(&parent.db);
    let card = receipt_or_card(parent, "replacement", choices).expect_err("Substitution went through without approval");
    let text = card["detail"].as_str().unwrap();
    assert!(text.contains(requested), "{text}");
    assert_eq!(parent.answers(&card["request"], "no")["ok"], false);
    assert_eq!(task_count(&parent.db), before);
}

fn whenever_useful(dir: &TempDir) -> Parent {
    let mut parent = Parent::new(dir);
    let whenever = json!({"op":"set-delegation","expected":{},"delegation":{"when":"whenever-useful"}});
    assert_eq!(parent.ask(&whenever)["reply"], "ok");
    parent
}

fn wait_for_checks(svc: &Service, idle: &[std::os::fd::RawFd], expected: usize) {
    let mut ready = 0;
    for fd in svc.wait_poll_fds().into_iter().filter(|fd| !idle.contains(fd)) {
        let mut check = [libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        }];
        assert_eq!(
            crowbar_lever::sys::poll(&mut check, LIMIT.as_millis() as i32).unwrap(),
            1
        );
        ready += 1;
    }
    assert_eq!(ready, expected);
}

#[test]
fn a_chosen_reviewer_needs_confirmation_for_a_second_concurrent_assignment() {
    let dir = TempDir::new();
    let mut parent = whenever_useful(&dir);
    begin_reviewer(&mut parent, 2);
    let idle = parent.svc.wait_poll_fds();
    let start = |svc: &mut Service, log: &mut Log, peer, key| {
        let call = delegate_call(&parent.auth, key, assignment_for("reviewer"));
        let asked = svc.handle_request(peer, false, true, &call, log);
        assert!(asked.reply.is_none(), "{:?}", asked.reply);
        assert!(asked.broadcasts.iter().all(|event| event.message["event"] != "request"));
    };
    start(&mut parent.svc, &mut parent.log, 2, "slow");
    parent.svc.with_role_read_held_for_test(2, |svc| {
        start(svc, &mut parent.log, 3, "fast");
        wait_for_checks(svc, &idle, 1);
        let effects = svc.on_wake(&mut parent.log);
        assert!(effects.replies.iter().all(|reply| reply.peer_id != 3));
        assert!(
            effects
                .broadcasts
                .iter()
                .all(|event| event.message["event"] != "request")
        );
    });
    wait_for_checks(&parent.svc, &idle, 2);
    let deadline = std::time::Instant::now() + LIMIT;
    let mut assigned = false;
    let mut review = None;
    let card = loop {
        let effects = parent.svc.on_wake(&mut parent.log);
        for reply in effects.replies {
            assert_ne!(reply.peer_id, 2, "Expected approval, got {}", reply.message);
            if reply.peer_id == 3 {
                assert_eq!(reply.message["ok"], true, "{}", reply.message);
                assigned = true;
            }
        }
        for event in effects.broadcasts {
            if event.message["event"] == "request" {
                review = Some(event.message);
            }
        }
        if assigned && let Some(card) = review {
            break card;
        }
        assert!(std::time::Instant::now() < deadline, "{assigned} {review:?}");
        std::thread::sleep(Duration::from_millis(1));
    };
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains("additional assignment"), "{detail}");
    assert_eq!(task_count(&parent.db), 1);
    assert_eq!(parent.answers(&card["request"], "no")["ok"], false);
    assert_eq!(task_count(&parent.db), 1);
    parent.svc.shutdown(&mut parent.log).unwrap();
}

fn two_reviewers() -> Value {
    let reviewer = assignment_for("reviewer")[0].clone();
    let mut extra = reviewer.clone();
    extra["brief"] = json!("Also check the figures.");
    json!([reviewer, extra])
}

#[test]
fn a_failed_reviewer_cannot_be_replaced_or_duplicated_in_its_report() {
    let dir = TempDir::new();
    let mut parent = whenever_useful(&dir);
    begin_reviewer(&mut parent, 2);
    let first = parent.gives("first", assignment_for("reviewer"));
    assert!(parent.chose(&first));
    parent.child_ends(&first, failed());
    let (_, report) = parent.reported(2);
    assert_eq!(report["state"], "failed");
    require_replacement(&mut parent, replacing(&first, assignment_for("researcher")));
    require_replacement(&mut parent, replacing(&first, two_reviewers()));
    let request = replacing(&first, assignment_for("reviewer"));
    let again = parent.gives("retry", request.clone());
    assert!(parent.chose(&again));
    assert_eq!(parent.gives("retry", request), again);
    require_replacement(&mut parent, assignment_for("reviewer"));
    parent.child_ends(&again, failed());
    let (_, report) = parent.reported(3);
    assert_eq!(report["state"], "failed");
    require_replacement(&mut parent, replacing(&again, assignment_for("researcher")));
    require_replacement(&mut parent, replacing(&again, two_reviewers()));
    let retry = receipt_or_card(&mut parent, "next", replacing(&again, assignment_for("reviewer"))).unwrap();
    assert!(parent.chose(&retry));
    require_replacement(&mut parent, assignment_for("reviewer"));
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn a_retry_that_could_not_be_saved_keeps_the_original_choice_available() {
    let dir = TempDir::new();
    let mut parent = whenever_useful(&dir);
    begin_reviewer(&mut parent, 2);
    let first = parent.gives("first", assignment_for("reviewer"));
    parent.child_ends(&first, failed());
    parent.reported(2);
    parent
        .db
        .execute_batch(
            "CREATE TRIGGER reject_role_retry AFTER INSERT ON meta
             WHEN NEW.key LIKE 'task_retry:%'
             BEGIN SELECT RAISE(ABORT,'full'); END",
        )
        .unwrap();
    let assignments = replacing(&first, assignment_for("reviewer"));
    let request = delegate_call(&parent.auth, "retry", assignments.clone());
    let reply = parent
        .svc
        .handle_request(2, false, true, &request, &mut parent.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut parent.svc, &mut parent.log, 2));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(task_count(&parent.db), 1);
    parent.db.execute_batch("DROP TRIGGER reject_role_retry").unwrap();
    let retry = receipt_or_card(&mut parent, "retry", assignments).unwrap();
    assert!(parent.chose(&retry));
    assert_eq!(task_count(&parent.db), 2);
    require_replacement(&mut parent, assignment_for("reviewer"));
    parent.svc.shutdown(&mut parent.log).unwrap();
}

fn start_team(parent: &mut Parent, together: bool) -> [Value; 2] {
    start_chosen_team(parent, together, choice())
}

fn start_chosen_team(parent: &mut Parent, together: bool, picked: Value) -> [Value; 2] {
    let sent = send(&mut parent.svc, &mut parent.log, &parent.thread, &picked);
    assert_eq!(sent["turn"], 2, "{sent}");
    parent.prompted(2);
    let assignments = [0, 1].map(|index| {
        let pick = &picked["choice"]["members"][index];
        let mut member = assignment_for(pick["role"].as_str().unwrap())[0].clone();
        member["access"] = pick["access"].clone();
        member
    });
    let mut call = delegate_call(&parent.auth, "team", json!(assignments));
    call["arguments"]["team"] = json!("second-look");
    if together {
        call["arguments"]["report"] = json!("group");
    }
    let answer = parent
        .svc
        .handle_request(2, false, true, &call, &mut parent.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut parent.svc, &mut parent.log, 2));
    assert_eq!(answer["ok"], true, "{answer}");
    let group: Value = serde_json::from_str(answer["text"].as_str().unwrap()).unwrap();
    [0, 1].map(|i| json!({"tasks":[group["tasks"][i]]}))
}

#[test]
fn the_failed_member_of_a_team_can_retry_alone_without_replacing_the_choice() {
    let dir = TempDir::new();
    let mut parent = whenever_useful(&dir);
    let [research, review] = start_team(&mut parent, true);
    parent.child_ends(&research, TurnOutcome::Done);
    parent.child_ends(&review, failed());
    let (report, _) = parent.reported(2);
    assert!(report.contains("failed") && report.contains("done"), "{report}");
    require_review(&mut parent, assignment_for("researcher"), "Requested: Team second-look");
    let retry = parent.gives("retry", replacing(&review, assignment_for("reviewer")));
    assert!(parent.chose(&retry));
    assert_ne!(retry["tasks"][0]["child"], review["tasks"][0]["child"]);
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn a_running_retry_cannot_be_duplicated_on_another_members_result_turn() {
    for index in [0, 1] {
        let dir = TempDir::new();
        let mut parent = whenever_useful(&dir);
        let members = start_team(&mut parent, false);
        let role = ["researcher", "reviewer"][index];
        parent.child_ends(&members[index], failed());
        let (_, report) = parent.reported(2);
        assert_eq!(report["state"], "failed", "{report}");
        let retry = parent.gives("retry", replacing(&members[index], assignment_for(role)));
        assert!(parent.chose(&retry));
        parent.child_ends(&members[1 - index], TurnOutcome::Done);
        let (_, report) = parent.reported(3);
        assert_eq!(report["state"], "done", "{report}");
        require_review(&mut parent, assignment_for(role), "Requested: Team second-look");
        parent.svc.shutdown(&mut parent.log).unwrap();
    }
}

#[test]
fn a_group_report_allows_one_separate_retry_for_each_failed_member() {
    let dir = TempDir::new();
    let mut parent = whenever_useful(&dir);
    let members = start_team(&mut parent, true);
    for member in &members {
        parent.child_ends(member, failed());
    }
    parent.reported(2);
    for (role, member) in ["researcher", "reviewer"].into_iter().zip(&members) {
        let assignments = replacing(member, assignment_for(role));
        let retry = receipt_or_card(&mut parent, role, assignments).expect("An exact retry needed confirmation");
        assert!(parent.chose(&retry));
        require_review(&mut parent, assignment_for(role), "Requested: Team second-look");
    }
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn a_partial_refusal_does_not_multiply_the_failed_members_retry() {
    let dir = TempDir::new();
    let mut parent = whenever_useful(&dir);
    let members = start_team(&mut parent, true);
    for member in &members {
        parent.child_ends(member, failed());
    }
    parent.reported(2);
    let mut review = assignment_for("reviewer")[0].clone();
    review.as_object_mut().unwrap().remove("access");
    review["files"] = json!(["src/main.rs"]);
    let mut choices = json!([assignment_for("researcher")[0], review]);
    for (index, member) in members.iter().enumerate() {
        choices[index]["replaces_task"] = member["tasks"][0]["task"].clone();
    }
    let partial = receipt_or_card(&mut parent, "both", choices).unwrap();
    assert_eq!(partial["tasks"][0]["access"], "commands", "{partial}");
    assert!(partial["tasks"][1]["refusal"].is_string(), "{partial}");
    let retry = receipt_or_card(&mut parent, "retry", replacing(&members[1], assignment_for("reviewer"))).unwrap();
    assert_eq!(retry["tasks"][0]["access"], "commands", "{retry}");
    require_review(&mut parent, assignment_for("reviewer"), "Requested: Team second-look");
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn ordinary_delegates_in_one_group_can_retry_separately() {
    let dir = TempDir::new();
    let mut parent = whenever_useful(&dir);
    let models = ["gpt-5.4", "gpt-5.4-mini"];
    let assignments = models.map(|model| target(model)[0].clone());
    let first = parent.ask(&json!({
        "op":"delegate","thread":parent.thread,"turn":1,"key":"both","report":"group","assignments":assignments
    }));
    assert_eq!(first["reply"], "delegated", "{first}");
    for i in [0, 1] {
        let member = json!({"tasks":[first["tasks"][i]]});
        assert!(parent.chose(&member));
        parent.child_ends(&member, failed());
    }
    parent.prompted(2);
    for (index, model) in models.into_iter().enumerate() {
        let mut assignment = target(model);
        assignment[0]["replaces_task"] = first["tasks"][index]["task"].clone();
        let retry = receipt_or_card(&mut parent, model, assignment).expect("An ordinary retry needed confirmation");
        assert!(parent.chose(&retry));
        assert_eq!(retry["tasks"][0]["access"], "commands");
        require_review(&mut parent, target(model), "Requested: Review Codex");
    }
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn retries_keep_the_separate_access_of_two_roles_on_one_model() {
    for (full, explicit) in [(0, false), (1, false), (0, true), (1, true)] {
        let dir = TempDir::new();
        let mut parent = whenever_useful(&dir);
        let mut pick = choice();
        pick["choice"]["members"][full]["access"] = json!("parent");
        let members = start_chosen_team(&mut parent, true, pick);
        for (i, member) in members.iter().enumerate() {
            let task = &member["tasks"][0];
            let expected = if i == full { "parent" } else { "commands" };
            assert_eq!(task["access"], expected, "{task}");
            parent.child_ends(member, failed());
        }
        parent.reported(2);
        let roles = ["researcher", "reviewer"];
        require_review(&mut parent, chosen_target("gpt-5.4"), "Access: Read-only commands");
        let mut wider = replacing(&members[1 - full], assignment_for(roles[1 - full]));
        wider[0]["access"] = json!("parent");
        require_review(&mut parent, wider, "Requested: Team second-look");
        for i in if explicit { [1, 0] } else { [0, 1] } {
            let role = roles[i];
            let expected = if i == full { "parent" } else { "commands" };
            let mut assignment = replacing(&members[i], assignment_for(role));
            if explicit {
                assignment[0]["access"] = json!(expected);
            } else {
                assignment[0].as_object_mut().unwrap().remove("access");
            }
            let retry = receipt_or_card(&mut parent, role, assignment).unwrap();
            assert_eq!(retry["tasks"][0]["access"], expected, "{retry}");
        }
        parent.svc.shutdown(&mut parent.log).unwrap();
    }
}
