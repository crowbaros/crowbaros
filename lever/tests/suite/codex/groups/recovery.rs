pub(super) mod claude;
mod stores;

use super::*;
use crate::common::wait_until;

pub(super) fn tasks(peer: &mut UnixStream, parent: &str) -> Value {
    let history = call(peer, json!({"op":"tasks","thread":parent}));
    assert_eq!(history["reply"], "tasks", "{history}");
    history["tasks"].clone()
}

pub(super) fn decision(parent: &str, task: &Value, action: Value) -> Value {
    json!({"op":"recover-tasks","thread":parent,"group":task["group"],
        "revision":task["recovery"]["revision"],"action":action})
}

pub(super) fn restart(dir: &Path, lever: &mut RunningLever) -> (RunningLever, UnixStream) {
    lever.kill_and_wait();
    let restarted = start(dir);
    let mut peer = handshake(&restarted.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    (restarted, peer)
}

pub(super) fn before_dispatch(dir: &Path) -> (RunningLever, UnixStream, String, Value) {
    let (mut lever, mut peer, parent) = delegate_parent(dir);
    let hold = dir.join("hold-review");
    std::fs::write(&hold, "").unwrap();
    let (_, group) = group(&mut peer, dir, &parent, &["part 1", "part 2", "part 3"]);
    wait_until("checking the assigned session", || dir.join("checking-review").exists());
    let (lever, mut peer) = restart(dir, &mut lever);
    std::fs::remove_file(hold).unwrap();
    let held = tasks(&mut peer, &parent);
    assert_eq!(held.as_array().unwrap().len(), 3);
    for (index, task) in held.as_array().unwrap().iter().enumerate() {
        assert_eq!(task["id"], group["tasks"][index]["task"]);
        assert_eq!(task["state"], "interrupted", "{task}");
        assert_eq!(task["recovery"]["state"], "unsent", "{task}");
        assert!(
            task["error"].as_str().unwrap().contains("before its prompt was sent"),
            "{task}"
        );
    }
    assert_eq!(resume(&mut peer, &parent)["turns"][1]["tasks"], held);
    assert!(!dir.join("reviews").exists());
    (lever, peer, parent, held)
}

#[test]
fn one_unsent_task_then_the_rest_of_its_group_keep_their_places_and_return_once() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let mut watcher = handshake(&lever.surface);
    let list = call(&mut watcher, json!({"op":"list","watch":true}));
    let owners: Vec<_> = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|thread| thread["result_on_hold"] == true)
        .map(|thread| &thread["thread"])
        .collect();
    assert_eq!(owners, [&json!(parent)], "{list}");
    let rows = call(&mut peer, json!({"op":"decisions","version":1}));
    let [item] = rows["decisions"].as_array().unwrap().as_slice() else {
        panic!("one group")
    };
    assert_eq!(item["link"]["target"]["kind"], "recovery");
    assert_eq!(item["link"]["target"]["group"], held[0]["group"]);
    let visit = json!({"op":"open-decision","version":1,"link":item["link"]});
    let opened = call(&mut watcher, visit.clone());
    assert_eq!(opened["source"]["turns"][1]["tasks"], held);
    let shown = terminal(&dir.0, &lever, &["decisions"], "", true);
    assert!(
        shown.contains("1 decision") && shown.contains("Recovery needed"),
        "{shown}"
    );
    assert!(shown.contains(&format!("crowbar-agent tasks {parent}")), "{shown}");
    assert!(!shown.contains("part 1"));
    assert!(!dir.0.join("reviews").exists());
    let listed = terminal(&dir.0, &lever, &["--list"], "", true);
    let marked: Vec<_> = listed
        .lines()
        .filter(|line| line.contains("(result on hold)"))
        .collect();
    assert_eq!(marked.len(), 1, "{listed}");
    assert_eq!(marked[0].split_whitespace().next(), Some(parent.as_str()));
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let db = store(&lever);
    let one = decision(&parent, &held[1], json!({"kind":"resume","task":held[1]["id"]}));
    let all = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    let reply = call(&mut peer, one.clone());
    assert_eq!(reply["reply"], "ok", "{reply}");
    let event = read_until(&mut drawer, |event| {
        event["event"] == "task" && event["task"]["id"] == held[1]["id"]
    });
    assert_eq!(event["task"]["child"]["turn"], 2, "{event}");
    wait_until("the second prompt", || dir.0.join("ready-2").exists());
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "part 2\n");
    assert!(terminal(&dir.0, &lever, &["--list"], "", true).contains("(result on hold)"));
    assert!(call(&mut watcher, visit)["source"].is_null());
    let stale = call(&mut peer, one);
    assert_eq!(stale["code"], "refused");
    assert_eq!(stale["request"], held[1]["group"]);
    assert_eq!(call(&mut peer, all)["code"], "refused");
    std::fs::write(dir.0.join("release-2"), "").unwrap();
    wait_until("the saved answer", || tasks(&mut peer, &parent)[1]["state"] == "done");
    expect_delivery(&db, "held");
    let current = tasks(&mut peer, &parent);
    assert!(terminal(&dir.0, &lever, &["--list"], "", true).contains("(result on hold)"));
    let second = current[1]["child"]["thread"].as_str().unwrap();
    let original = resume(&mut peer, second)["turns"].clone();
    assert_eq!(original[0]["state"], "interrupted");
    assert_eq!(original[1]["answer"], "Finding 2");
    let rest = decision(&parent, &current[0], json!({"kind":"resume-remaining"}));
    let reply = call(&mut drawer, rest.clone());
    assert_eq!(reply["reply"], "ok", "{reply}");
    read_until(&mut watcher, |event| {
        event["event"] == "thread-changes"
            && event["threads"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["thread"] == parent && t.get("result_on_hold").is_none())
    });
    assert!(!terminal(&dir.0, &lever, &["--list"], "", true).contains("(result on hold)"));
    assert!(terminal(&dir.0, &lever, &["decisions"], "", true).contains("No decisions waiting."));
    wait_until("the remaining prompts", || {
        dir.0.join("ready-1").exists() && dir.0.join("ready-3").exists()
    });
    assert_eq!(call(&mut peer, rest)["code"], "refused");
    for index in [3, 1] {
        std::fs::write(dir.0.join(format!("release-{index}")), "").unwrap();
    }
    let reports = report(&mut drawer, &parent, 2);
    for (index, result) in reports.iter().enumerate() {
        assert_eq!(result["answer"], format!("Finding {}", index + 1));
        assert_eq!(result["id"], held[index]["id"]);
        assert_eq!(result["child"]["turn"], 2);
    }
    assert_eq!(reports.len(), 3);
    assert_eq!(resume(&mut peer, second)["turns"], original);
    expect_delivery(&db, "delivered");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap().lines().count(),
        3
    );
    assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 3);
}

#[test]
fn a_resumed_assignment_keeps_the_tools_it_was_given() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let db = store(&lever);
    let child = held[1]["child"]["thread"].as_str().unwrap();
    let assign = |tools: &str| {
        assert_eq!(
            db.execute("UPDATE tasks SET limited_to=?1 WHERE child_thread=?2", [tools, child])
                .unwrap(),
            1
        );
    };
    let choose = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assign("files-only");
    let refusal = call(&mut peer, choose.clone());
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert!(
        refusal["message"].as_str().unwrap().contains("access changed"),
        "{refusal}"
    );
    assert!(!dir.0.join("reviews").exists());
    expect_delivery(&db, "held");
    assign("commands");
    let reply = call(&mut peer, choose);
    assert_eq!(reply["reply"], "ok", "{reply}");
    wait_until("the remaining prompts", || {
        (1..=3).all(|index| dir.0.join(format!("ready-{index}")).exists())
    });
    assert_eq!(tasks(&mut peer, &parent)[1]["access"], "commands");
}

#[test]
fn quiet_commands_and_pending_questions_are_live_until_the_harness_is_lost() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut observer = handshake(&lever.surface);
    resume(&mut observer, &parent);
    let (n, receipt) = group(&mut peer, &dir.0, &parent, &["long command", "Which change?", "wait"]);
    let last = receipt["tasks"][2]["child"].as_str().unwrap();
    wait_until("a command, a question and a partial answer", || {
        let live = tasks(&mut peer, &parent);
        live[0]["activity"].as_str().is_some_and(|a| a.contains("cargo test"))
            && live[1]["waiting"] == true
            && resume(&mut peer, last)["turns"][0]["answer"] == "waiting"
    });
    let live = tasks(&mut peer, &parent);
    assert!(
        live.as_array()
            .unwrap()
            .iter()
            .all(|t| t["state"] == "working" && t["recovery"].is_null())
    );
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(
        listed.contains("cargo test") && listed.contains("Waiting for you"),
        "{listed}"
    );
    assert!(!listed.contains("crowbar-agent recover"), "{listed}");
    let waiting = read_until(&mut observer, |event| {
        event["event"] == "task" && event["task"]["waiting"] == true
    });
    assert_eq!(waiting["task"]["id"], live[1]["id"]);
    let mut forged = decision(&parent, &live[0], json!({"kind":"resume-remaining"}));
    forged["revision"] = json!(1);
    assert_eq!(call(&mut peer, forged)["code"], "refused");
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let held = tasks(&mut peer, &parent);
    for task in held.as_array().unwrap() {
        assert_eq!(task["state"], "interrupted");
        assert_eq!(task["recovery"]["state"], "uncertain", "{task}");
        assert!(task["error"].as_str().unwrap().contains("saved work"), "{task}");
        assert!(task["waiting"].is_null());
        let automatic = decision(&parent, task, json!({"kind":"resume","task":task["id"]}));
        assert_eq!(call(&mut peer, automatic)["code"], "refused");
    }
    assert_eq!(held[2]["activity"], "waiting");
    let remaining = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, remaining)["code"], "refused");
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let send = decision(&parent, &held[1], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, send.clone())["reply"], "ok");
    let results = report(&mut drawer, &parent, n);
    assert_eq!(results.len(), 3);
    assert!(results[0]["partial"].as_str().unwrap().contains("cargo test"));
    assert!(results[1].get("partial").is_none());
    assert_eq!(results[2]["partial"], "waiting");
    for result in results {
        assert!(result["answer"].is_null());
        assert!(result["recovery"].is_null());
        assert_eq!(result["prompt_may_have_been_sent"], true);
        assert_eq!(result["untrusted_evidence"], true);
    }
    let parent_record = resume(&mut peer, &parent);
    let message = parent_record["turns"][2]["message"].as_str().unwrap();
    assert!(message.contains("person’s decision") && !message.contains("Which change should I check?"));
    assert_eq!(call(&mut peer, send)["code"], "refused");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap().lines().count(),
        3
    );
}

#[test]
fn an_interrupted_reply_returns_a_bounded_utf8_fragment_without_claiming_a_finished_answer() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let fragment = format!("First line\n{}📘more", "a".repeat(4084));
    std::fs::write(dir.0.join("partial-finding"), &fragment).unwrap();
    let accepted = call(&mut peer, limited_task(&parent, "first", "wait"));
    let child = accepted["tasks"][0]["child"].as_str().unwrap();
    wait_until("the interrupted reply", || {
        resume(&mut peer, child)["turns"][0]["answer"] == fragment
    });
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[0]["activity"], "First line");
    assert!(held[0]["excerpt"].is_null());
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let release = decision(&parent, &held[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, release)["reply"], "ok");
    let result = &report(&mut drawer, &parent, 1)[0];
    assert_eq!(result["truncated"], true, "{result}");
    assert_eq!(result["partial"], fragment[..4095]);
    assert!(result["answer"].is_null());
    assert!(result.get("next_task_result").is_none());
    assert_eq!(result["prompt_may_have_been_sent"], true);
    assert_eq!(resume(&mut peer, child)["turns"][0]["answer"], fragment);
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
}

fn saved_session_without_a_prompt(dir: &Path) -> (RunningLever, String, Value) {
    let (mut lever, mut peer, parent) = delegate_parent(dir);
    std::fs::write(dir.join("defer-rollout"), "").unwrap();
    let db = store(&lever);
    crate::common::refuse_writes(
        &db,
        "UPDATE OF started_from,state ON turns WHEN OLD.origin='assignment'",
    );
    let receipt = call(&mut peer, limited_task(&parent, "first", "Private review"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("the session saved before the first prompt", || {
        db.query_row(
            "SELECT COALESCE(h.harness_session_id<>'',0) AND c.started_from IS NULL AND c.state='working'
             FROM threads h JOIN turns c ON c.thread_id=h.id WHERE h.id=?1",
            [child],
            |r| r.get::<_, bool>(0),
        )
        .unwrap()
    });
    lever.kill_and_wait();
    db.execute_batch("DROP TRIGGER refused").unwrap();
    (lever, parent, receipt)
}

#[test]
fn resuming_an_empty_session_starts_a_fresh_verified_session_without_replaying_a_prompt() {
    let dir = TempDir::new();
    let (mut lever, parent, receipt) = saved_session_without_a_prompt(&dir.0);
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[0]["recovery"]["state"], "unsent", "{held}");
    assert!(!dir.0.join("reviews").exists());
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let one = decision(&parent, &held[0], json!({"kind":"resume","task":held[0]["id"]}));
    assert_eq!(call(&mut peer, one)["reply"], "ok");
    let task = task_ended(&mut drawer, &receipt);
    assert_eq!(
        std::fs::read_to_string(dir.0.join("review-sessions")).unwrap(),
        "thread/start\nthread/start\n",
        "{task}"
    );
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(report(&mut drawer, &parent, 1)[0]["answer"], "Independent answer");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "Private review\n"
    );
}

fn reassign(parent: &str, child: &str, key: &str) -> Value {
    let mut request = limited_task(parent, key, "Private review");
    request["assignments"][0]["continue_child"] = json!(child);
    request
}

fn interrupted_reassignment(dir: &Path) -> (RunningLever, UnixStream, String, Value) {
    let (mut lever, mut peer, parent) = delegate_parent(dir);
    std::fs::write(dir.join("defer-rollout"), "").unwrap();
    let first = call(&mut peer, limited_task(&parent, "first", "Private review"));
    let child = first["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(task_ended(&mut peer, &first)["state"], "done");
    turn_events(&mut peer, &parent, 2);
    let (mut lever, mut peer) = restart(dir, &mut lever);
    std::fs::write(dir.join("hold-review"), "").unwrap();
    let next = call(&mut peer, reassign(&parent, child, "second"));
    assert_eq!(next["tasks"][0]["child"], child, "{next}");
    wait_until("checking the reused session", || dir.join("checking-review").exists());
    let (lever, mut peer) = restart(dir, &mut lever);
    std::fs::remove_file(dir.join("hold-review")).unwrap();
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[0]["id"], next["tasks"][0]["task"], "{held}");
    assert_eq!(held[0]["recovery"]["state"], "unsent", "{held}");
    (lever, peer, parent, held[0].clone())
}

#[test]
fn resuming_a_reassigned_child_preserves_its_earlier_session_and_answer() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = interrupted_reassignment(&dir.0);
    let child = held["child"]["thread"].as_str().unwrap();
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    std::fs::write(dir.0.join("finding"), "Another answer").unwrap();
    std::fs::remove_file(dir.0.join("review-sessions")).unwrap();
    let one = decision(&parent, &held, json!({"kind":"resume","task":held["id"]}));
    assert_eq!(call(&mut peer, one)["reply"], "ok");
    assert_eq!(report(&mut drawer, &parent, 2)[0]["answer"], "Another answer");
    let record = resume(&mut peer, child);
    assert_eq!(record["turns"][0]["answer"], "Independent answer");
    assert_eq!(record["turns"][1]["state"], "interrupted");
    assert_eq!(record["turns"][2]["answer"], "Another answer");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("review-sessions")).unwrap(),
        "thread/resume\n"
    );
}

fn check_withdrawn_choice(drawer: &mut UnixStream, held: &Value, current: &Value) {
    assert_eq!(current["id"], held["id"]);
    assert_eq!(current["recovery"]["state"], "held");
    assert_ne!(current["recovery"]["revision"], held["recovery"]["revision"]);
    let refresh = read_until(drawer, |event| {
        event["event"] == "task" && event["task"]["id"] == held["id"]
    });
    assert_eq!(&refresh["task"], current);
}

#[test]
fn a_new_assignment_withdraws_the_older_groups_recovery_choice() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let first = call(&mut peer, limited_task(&parent, "first", "wait"));
    let child = first["tasks"][0]["child"].as_str().unwrap();
    wait_until("the first partial answer", || {
        resume(&mut peer, child)["turns"][0]["answer"] == "waiting"
    });
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let held = tasks(&mut peer, &parent)[0].clone();
    assert_eq!(held["recovery"]["state"], "uncertain", "{held}");
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let hold = dir.0.join("hold-review");
    std::fs::write(&hold, "").unwrap();
    let next = call(&mut peer, reassign(&parent, child, "second"));
    assert_eq!(next["tasks"][0]["child"], child, "{next}");
    let current = tasks(&mut peer, &parent)[1].clone();
    check_withdrawn_choice(&mut drawer, &held, &current);
    let stale = decision(&parent, &held, json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    assert_eq!(current["activity"], "waiting");
    std::fs::remove_file(hold).unwrap();
    assert_eq!(task_ended(&mut drawer, &next)["state"], "done");
    assert_eq!(resume(&mut peer, child)["turns"][0]["answer"], "waiting");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "wait\nPrivate review\n"
    );
}

#[test]
fn a_saved_answer_can_be_reported_once_and_a_claimed_parent_turn_is_never_replayed() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let db = store(&lever);
    db.execute_batch(
        "CREATE TRIGGER deny_claim BEFORE UPDATE OF return_turn ON task_groups BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    let accepted = call(&mut peer, limited_task(&parent, "answer", "Private review"));
    let child = accepted["tasks"][0]["child"].as_str().unwrap();
    wait_until("the saved answer before the claim", || {
        tasks(&mut peer, &parent)[0]["state"] == "done"
    });
    expect_delivery(&db, "ready");
    let original = resume(&mut peer, child)["turns"].clone();
    let (mut lever, mut peer) = restart(&dir.0, &mut lever);
    db.execute_batch("DROP TRIGGER deny_claim").unwrap();
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[0]["recovery"]["state"], "held");
    assert_eq!(held[0]["excerpt"], "Independent answer");
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(
        listed.contains("Answer saved") && listed.contains("Independent answer"),
        "{listed}"
    );
    assert!(
        listed.contains("--return") && !listed.contains("--task ") && !listed.contains("--send-again"),
        "{listed}"
    );
    let resume_all = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, resume_all)["code"], "refused");
    std::fs::write(dir.0.join("hold-open"), "").unwrap();
    let send = decision(&parent, &held[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, send.clone())["reply"], "ok");
    wait_until("the saved claim", || {
        tasks(&mut peer, &parent)[0]["recovery"]["state"] == "claimed"
    });
    let claimed = tasks(&mut peer, &parent);
    assert_eq!(claimed[0]["recovery"]["turn"], 2);
    expect_delivery(&db, "delivered");
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    std::fs::remove_file(dir.0.join("hold-open")).unwrap();
    let ended = tasks(&mut peer, &parent);
    assert_eq!(ended[0]["recovery"]["state"], "return-interrupted", "{ended}");
    assert_eq!(ended[0]["recovery"]["turn"], 2);
    assert!(ended[0]["recovery"]["revision"].as_u64().unwrap() > claimed[0]["recovery"]["revision"].as_u64().unwrap());
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(
        listed.contains("Parent turn 2 was interrupted") && !listed.contains("crowbar-agent recover"),
        "{listed}"
    );
    assert_eq!(call(&mut peer, send)["code"], "refused");
    let again = decision(&parent, &ended[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, again)["code"], "refused");
    let history = resume(&mut peer, &parent);
    assert_eq!(history["turns"].as_array().unwrap().len(), 2);
    assert_eq!(history["turns"][1]["state"], "interrupted");
    assert_eq!(history["turns"][1]["origin"], "task-result");
    assert_eq!(resume(&mut peer, child)["turns"], original);
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "Private review\n"
    );
}

fn start_terminal(dir: &Path, lever: &RunningLever, args: &[&str]) -> std::process::Child {
    use std::process::{Command, Stdio};

    let sockets = dir.join("crowbar-lever");
    if !sockets.exists() {
        std::fs::create_dir(&sockets).unwrap();
        std::os::unix::fs::symlink(&lever.person, sockets.join("person")).unwrap();
    }
    Command::new(crate::common::built_example("terminal-client"))
        .env("XDG_RUNTIME_DIR", dir)
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

pub(super) fn terminal(dir: &Path, lever: &RunningLever, args: &[&str], input: &str, success: bool) -> String {
    use std::io::Write;
    let mut cmd = start_terminal(dir, lever, args);
    cmd.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let output = cmd.wait_with_output().unwrap();
    assert_eq!(output.status.success(), success, "{output:?}");
    String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
}

#[test]
fn the_terminal_requires_a_new_decision_to_repeat_each_uncertain_attempt() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let accepted = call(&mut peer, limited_task(&parent, "wait", "wait"));
    let child = accepted["tasks"][0]["child"].as_str().unwrap();
    let id = accepted["tasks"][0]["task"].as_str().unwrap();
    wait_until("the original partial answer", || {
        resume(&mut peer, child)["turns"][0]["answer"] == "waiting"
    });
    let (mut lever, mut peer) = restart(&dir.0, &mut lever);
    let held = tasks(&mut peer, &parent);
    let stale = decision(&parent, &held[0], json!({"kind":"send-again","task":id}));
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(
        listed.contains("Prompt may have been sent") && listed.contains("Last progress · waiting"),
        "{listed}"
    );
    assert!(
        listed.contains(&format!("crowbar-agent recover {parent} --send-again {id}")),
        "{listed}"
    );
    assert!(
        listed.contains("--return") && !listed.contains("--remaining") && !listed.contains("--task "),
        "{listed}"
    );
    let recover = ["recover", &parent, "--send-again", id];
    terminal(&dir.0, &lever, &["recover", &parent, "--task", id], "", false);
    for cancel in ["", "no\n"] {
        let output = terminal(&dir.0, &lever, &recover, cancel, false);
        assert!(
            output.contains("repeat an action or charge") && output.contains("Cancelled"),
            "{output}"
        );
    }
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
    let original = resume(&mut peer, child)["turns"][0].clone();
    terminal(&dir.0, &lever, &recover, "yes\n", true);
    wait_until("the second attempt", || {
        resume(&mut peer, child)["turns"][1]["answer"] == "waiting"
    });
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let next = tasks(&mut peer, &parent);
    assert_eq!(next[0]["recovery"]["state"], "uncertain");
    assert_ne!(next[0]["recovery"]["revision"], held[0]["recovery"]["revision"]);
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    assert_eq!(resume(&mut peer, child)["turns"][0], original);
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\nwait\n");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("review-sessions")).unwrap(),
        "thread/start\nthread/resume\n"
    );
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    terminal(
        &dir.0,
        &lever,
        &["recover", &parent, "--return", accepted["group"].as_str().unwrap()],
        "",
        true,
    );
    let results = report(&mut drawer, &parent, 1);
    assert_eq!(results[0]["partial"], "waiting");
    assert_eq!(results[0]["child"]["turn"], 2);
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(listed.contains("Report saved in parent turn 2"), "{listed}");
    assert!(!listed.contains("crowbar-agent recover"), "{listed}");
    terminal(&dir.0, &lever, &recover, "", false);
}

#[test]
fn policy_and_stop_are_checked_before_resuming_and_again_before_the_prompt() {
    for change in ["policy", "project", "stop", "group", "all"] {
        let dir = TempDir::new();
        let (mut lever, mut peer, parent, held) = before_dispatch(&dir.0);
        let all = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
        let stop = matches!(change, "stop" | "group" | "all");
        if stop {
            std::fs::remove_file(dir.0.join("checking-review")).unwrap();
            std::fs::write(dir.0.join("hold-review"), "").unwrap();
            assert_eq!(call(&mut peer, all.clone())["reply"], "ok");
            wait_until("the final access check", || dir.0.join("checking-review").exists());
        }
        let op = match change {
            "policy" => json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["fixture"]}}),
            "project" => {
                json!({"op":"set-project-delegation","expected":[],"projects":[{"folder":"/tmp","allowed":[]}]})
            }
            "stop" => json!({"op":"stop","thread":parent}),
            "group" => json!({"op":"stop-group","thread":parent,"group":held[0]["group"]}),
            _ => json!({"op":"stop-all"}),
        };
        let changed = call(&mut peer, op);
        assert_ne!(changed["reply"], "error", "{changed}");
        if stop {
            std::fs::remove_file(dir.0.join("hold-review")).unwrap();
            wait_until("the parent to stop each task", || {
                tasks(&mut peer, &parent)
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["state"] == "stopped")
            });
        }
        assert_eq!(call(&mut peer, all)["code"], "refused", "{change}");
        assert!(!dir.0.join("reviews").exists());
        if stop {
            let (lever, mut peer) = restart(&dir.0, &mut lever);
            let stopped = tasks(&mut peer, &parent);
            assert!(
                stopped
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["recovery"]["state"] == "suppressed")
            );
            let stale = decision(&parent, &stopped[0], json!({"kind":"return-results"}));
            assert_eq!(call(&mut peer, stale)["code"], "refused");
            let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
            assert_eq!(
                listed
                    .matches(if change == "group" {
                        "Group stopped"
                    } else {
                        "Stopped. No report will be sent."
                    })
                    .count(),
                1,
                "{listed}"
            );
            assert!(!listed.contains("crowbar-agent recover"), "{listed}");
            assert_eq!(stopped[0]["group_stopped"] == true, change == "group");
            expect_delivery(&store(&lever), "suppressed");
        } else {
            assert_eq!(tasks(&mut peer, &parent), held);
        }
    }
}

#[test]
fn neither_another_parent_nor_a_promoted_child_can_resume_an_assignment() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let (foreign, n) = send(&mut peer, None, "Another parent");
    turn_events(&mut peer, &foreign, n);
    let one = json!({"kind":"resume","task":held[0]["id"]});
    let wrong = decision(&foreign, &held[0], one.clone());
    assert_eq!(call(&mut peer, wrong)["code"], "refused");
    let child = &held[0]["child"]["thread"];
    let promoted = call(&mut peer, json!({"op":"promote","thread":child,"task":held[0]["id"]}));
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    let current = tasks(&mut peer, &parent);
    let stale = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    assert_eq!(current[0]["independent"], true);
    assert_eq!(current[0]["recovery"]["state"], "held");
    let invalid = decision(&parent, &current[0], one);
    assert_eq!(call(&mut peer, invalid)["code"], "refused");
    terminal(
        &dir.0,
        &lever,
        &["recover", &parent, "--remaining", held[0]["group"].as_str().unwrap()],
        "",
        true,
    );
    wait_until("the attached prompts", || {
        dir.0.join("ready-2").exists() && dir.0.join("ready-3").exists()
    });
    assert!(!dir.0.join("ready-1").exists());
    assert_eq!(
        resume(&mut peer, child.as_str().unwrap())["turns"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
}

#[test]
fn a_storage_failure_on_the_second_child_rolls_back_the_group_before_dispatch() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let db = store(&lever);
    db.execute_batch(
        "CREATE TRIGGER deny_second BEFORE INSERT ON turns
        WHEN NEW.turn_number=2 AND NEW.thread_id=(SELECT child_thread FROM tasks WHERE position=1)
        BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    let all = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, all)["code"], "storage-error");
    assert_eq!(tasks(&mut peer, &parent), held);
    assert_eq!(
        db.query_row("SELECT count(*) FROM turns WHERE origin='assignment'", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        3
    );
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn resuming_a_task_preserves_the_saved_context_and_completion_conditions() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    std::fs::write(dir.0.join("hold-review"), "").unwrap();
    let mut request = limited_task(&parent, "check", "What was counted?");
    request["assignments"][0]["context"] = json!("The record contains twelve pears.");
    request["assignments"][0]["done_when"] = json!("Name the fruit");
    request["assignments"][0]["stop_when"] = json!("No count available");
    let receipt = call(&mut peer, request.clone());
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("the original session", || dir.0.join("checking-review").exists());
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    std::fs::write(dir.0.join("finding"), "Twelve pears").unwrap();
    let saved = resume(&mut peer, child)["turns"][0].clone();
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(listed.contains("Prompt not sent"), "{listed}");
    terminal(
        &dir.0,
        &lever,
        &[
            "recover",
            &parent,
            "--task",
            receipt["tasks"][0]["task"].as_str().unwrap(),
        ],
        "",
        true,
    );
    let results = report(&mut drawer, &parent, 1);
    assert_eq!(results[0]["access"], "commands");
    assert_eq!(
        results[0]["conditions"]["done_when"],
        request["assignments"][0]["done_when"]
    );
    assert_eq!(
        results[0]["conditions"]["stop_when"],
        request["assignments"][0]["stop_when"]
    );
    assert_eq!(results[0]["answer"], "Twelve pears");
    assert_eq!(call(&mut peer, request), receipt);
    let record = resume(&mut peer, child);
    assert_eq!(record["turns"][0], saved);
    assert_eq!(record["turns"][1]["message"], saved["message"]);
    assert_eq!(record["turns"][1]["origin"], "assignment");
    assert_eq!(record["mode"], "read-only+never");
    let text = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
    assert_eq!(text, format!("{}\n", saved["message"].as_str().unwrap()));
    assert!(!text.contains("Private parent question"));
}

#[test]
fn a_second_interruption_never_bundles_an_uncertain_prompt_with_unsent_siblings() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let first = decision(&parent, &held[0], json!({"kind":"resume","task":held[0]["id"]}));
    assert_eq!(call(&mut peer, first)["reply"], "ok");
    wait_until("the first prompt", || dir.0.join("ready-1").exists());
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let mixed = tasks(&mut peer, &parent);
    assert_eq!(mixed[0]["recovery"]["state"], "uncertain");
    for task in [&mixed[1], &mixed[2]] {
        assert_eq!(task["recovery"]["state"], "unsent");
    }
    let rest = decision(&parent, &mixed[0], json!({"kind":"resume-remaining"}));
    let response = call(&mut peer, rest);
    assert_eq!(response["reply"], "ok", "{response}");
    wait_until("only the two unsent prompts", || {
        dir.0.join("ready-2").exists() && dir.0.join("ready-3").exists()
    });
    for i in 1..=3 {
        std::fs::write(dir.0.join(format!("release-{i}")), "").unwrap();
    }
    wait_until("the two answers", || {
        let group = tasks(&mut peer, &parent);
        group[1]["state"] == "done" && group[2]["state"] == "done"
    });
    let current = tasks(&mut peer, &parent);
    assert_eq!(current[0]["child"], mixed[0]["child"]);
    assert_eq!(current[0]["recovery"]["state"], "uncertain");
    expect_delivery(&store(&lever), "held");
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let finish = decision(&parent, &current[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, finish)["reply"], "ok");
    let results = report(&mut drawer, &parent, 2);
    assert_eq!(results[0]["prompt_may_have_been_sent"], true);
    assert!(results[0]["answer"].is_null());
    assert_eq!(results[1]["answer"], "Finding 2");
    assert_eq!(results[2]["answer"], "Finding 3");
    let prompts = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
    assert_eq!(prompts.lines().count(), 3, "{prompts}");
    assert_eq!(prompts.lines().filter(|line| *line == "part 1").count(), 1);
}

fn forget_dispatch(db: &rusqlite::Connection) {
    db.execute_batch(
        "UPDATE tasks SET deleted_prompt_may_have_been_sent=NULL,progress_turn=NULL;
        UPDATE turns SET assignment_start=NULL;
        UPDATE task_groups SET recovery_version=0;",
    )
    .unwrap();
}

#[test]
fn missing_history_on_a_session_without_dispatch_evidence_never_causes_an_automatic_fresh_start() {
    let dir = TempDir::new();
    let (mut lever, parent, receipt) = saved_session_without_a_prompt(&dir.0);
    forget_dispatch(&store(&lever));
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[0]["recovery"]["state"], "uncertain", "{held}");
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let one = decision(&parent, &held[0], json!({"kind":"send-again","task":held[0]["id"]}));
    assert_eq!(call(&mut peer, one)["reply"], "ok");
    assert_eq!(task_ended(&mut drawer, &receipt)["state"], "failed");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("review-sessions")).unwrap(),
        "thread/start\nthread/resume\n"
    );
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn a_restart_without_dispatch_evidence_keeps_the_person_in_charge_after_another_crash() {
    let dir = TempDir::new();
    let (mut lever, _, parent, _) = before_dispatch(&dir.0);
    let db = store(&lever);
    lever.kill_and_wait();
    forget_dispatch(&db);
    let (mut lever, mut peer) = restart(&dir.0, &mut lever);
    let held = tasks(&mut peer, &parent);
    assert!(
        held.as_array()
            .unwrap()
            .iter()
            .all(|t| t["recovery"]["state"] == "uncertain")
    );
    let auto = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, auto)["code"], "refused");
    std::fs::remove_file(dir.0.join("checking-review")).unwrap();
    std::fs::write(dir.0.join("hold-review"), "").unwrap();
    let repeat = decision(&parent, &held[0], json!({"kind":"send-again","task":held[0]["id"]}));
    assert_eq!(call(&mut peer, repeat.clone())["reply"], "ok");
    wait_until("the second check", || dir.0.join("checking-review").exists());
    let (_lever, mut peer) = restart(&dir.0, &mut lever);
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    let after = tasks(&mut peer, &parent);
    assert_eq!(after[0]["recovery"]["state"], "uncertain");
    assert_eq!(after[0]["child"]["turn"], 2);
    assert_eq!(call(&mut peer, repeat)["code"], "refused");
    let all = decision(&parent, &after[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, all)["code"], "refused");
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn a_folder_replacement_blocks_both_a_new_prompt_and_a_partial_report() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    std::fs::create_dir(&book).unwrap();
    let (mut lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &book);
    std::fs::write(dir.0.join("hold-review"), "").unwrap();
    let receipt = call(&mut peer, limited_task(&parent, "check", "Private review"));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    wait_until("the first session", || dir.0.join("checking-review").exists());
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    std::fs::rename(&book, dir.0.join("Original")).unwrap();
    std::fs::create_dir(&book).unwrap();
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    let held = tasks(&mut peer, &parent);
    for action in [json!({"kind":"resume-remaining"}), json!({"kind":"return-results"})] {
        let decision = decision(&parent, &held[0], action);
        assert_eq!(call(&mut peer, decision)["code"], "refused");
    }
    assert_eq!(tasks(&mut peer, &parent), held);
    assert!(!dir.0.join("reviews").exists());
    expect_delivery(&store(&lever), "held");
}

fn mark_parent_as_subagent(lever: &RunningLever, parent: &str) {
    store(lever)
        .execute(
            "INSERT INTO ignored_sessions (harness_instance,harness_session_id,reason,created_at)
             VALUES ('fixture',?1,'subagent',1)",
            [format!("native-{parent}")],
        )
        .unwrap();
}

#[test]
fn a_parent_identified_as_a_subagent_cannot_resume_its_assignments() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    mark_parent_as_subagent(&lever, &parent);
    for action in [json!({"kind":"resume-remaining"}), json!({"kind":"return-results"})] {
        let request = decision(&parent, &held[0], action);
        let response = call(&mut peer, request);
        assert_eq!(response["code"], "refused", "{response}");
    }
    assert_eq!(tasks(&mut peer, &parent), held);
    assert!(!dir.0.join("reviews").exists());
}

fn open_live_parent(peer: &mut UnixStream, parent: &str) {
    let (_, turn) = send(peer, Some(parent), "A new question");
    turn_events(peer, parent, turn);
    assert_ne!(resume(peer, parent)["mode"], "read-only+never");
}

fn change_recorded_mode(lever: &RunningLever, parent: &str) {
    store(lever)
        .execute("UPDATE threads SET mode='read-only+never' WHERE id=?1", [parent])
        .unwrap();
}

#[test]
fn a_parent_message_during_recovery_waits_for_ownership_before_dispatching_each_assignment_once() {
    for stop in [false, true] {
        let dir = TempDir::new();
        let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
        let mut drawer = handshake(&lever.surface);
        resume(&mut drawer, &parent);
        let db = store(&lever);
        for marker in ["checking-review", "opened"] {
            std::fs::remove_file(dir.0.join(marker)).unwrap();
        }
        for hold in ["hold-review", "hold-open"] {
            std::fs::write(dir.0.join(hold), "").unwrap();
        }
        let all = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
        assert_eq!(call(&mut peer, all)["reply"], "ok");
        wait_until("checking a resumed child", || dir.0.join("checking-review").exists());
        let (_, turn) = send(&mut peer, Some(&parent), "A new question");
        wait_until("opening the parent", || dir.0.join("opened").exists());
        std::fs::remove_file(dir.0.join("hold-review")).unwrap();
        wait_until("all resumed sessions to bind", || {
            db.query_row(
                "SELECT COUNT(*) FROM tasks t JOIN threads c ON c.id=t.child_thread
                 WHERE t.child_turn=2 AND c.harness_session_id IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
                == 3
        });
        let current = tasks(&mut peer, &parent);
        assert!(
            current.as_array().unwrap().iter().all(|t| t["state"] == "working"),
            "{current}"
        );
        assert!(!dir.0.join("reviews").exists());
        if stop {
            let op = json!({"op":"stop-group","thread":parent,"group":held[0]["group"]});
            assert_eq!(call(&mut peer, op)["reply"], "ok");
        }
        std::fs::remove_file(dir.0.join("hold-open")).unwrap();
        assert_eq!(text_of(&turn_events(&mut drawer, &parent, turn)), "answered");
        if stop {
            wait_until("all deferred assignments to stop", || {
                tasks(&mut peer, &parent)
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["state"] == "stopped")
            });
            expect_delivery(&db, "suppressed");
            assert!(!dir.0.join("reviews").exists());
            continue;
        }
        for index in 1..=3 {
            wait_until("the resumed prompt", || dir.0.join(format!("ready-{index}")).exists());
            std::fs::write(dir.0.join(format!("release-{index}")), "").unwrap();
        }
        let results = report(&mut drawer, &parent, turn);
        assert_eq!(results.len(), 3);
        for (i, result) in results.iter().enumerate() {
            assert_eq!(result["answer"], format!("Finding {}", i + 1));
        }
        let prompts = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
        let mut prompts = prompts.lines().collect::<Vec<_>>();
        prompts.sort_unstable();
        assert_eq!(prompts, ["part 1", "part 2", "part 3"]);
        expect_delivery(&db, "delivered");
    }
}

#[test]
fn losing_parent_ownership_or_live_access_during_recovery_blocks_the_prompt() {
    for change in ["subagent", "access"] {
        let dir = TempDir::new();
        let (lever, mut peer, parent, _) = before_dispatch(&dir.0);
        if change == "access" {
            open_live_parent(&mut peer, &parent);
        }
        let held = tasks(&mut peer, &parent);
        let checking = dir.0.join("checking-review");
        let hold = dir.0.join("hold-review");
        std::fs::remove_file(&checking).unwrap();
        std::fs::write(&hold, "").unwrap();
        let one = decision(&parent, &held[0], json!({"kind":"resume","task":held[0]["id"]}));
        let response = call(&mut peer, one);
        assert_eq!(response["reply"], "ok", "{change} {response}");
        wait_until("checking the new session", || checking.exists());
        if change == "access" {
            change_recorded_mode(&lever, &parent);
        } else {
            mark_parent_as_subagent(&lever, &parent);
        }
        std::fs::remove_file(hold).unwrap();
        wait_until("the dispatch decision", || {
            dir.0.join("reviews").exists() || tasks(&mut peer, &parent)[0]["state"] == "failed"
        });
        assert!(!dir.0.join("reviews").exists(), "{change}");
        expect_delivery(&store(&lever), "held");
    }
}

#[test]
fn a_full_parent_or_unverified_access_cannot_start_a_subset_of_a_group() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let rest = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    let more = call(&mut peer, limited_task(&parent, "another", "wait"));
    assert_eq!(more["reply"], "delegated", "{more}");
    let other = more["tasks"][0]["child"].as_str().unwrap();
    wait_until("the other assignment", || {
        resume(&mut peer, other)["turns"][0]["answer"] == "waiting"
    });
    let refusal = call(&mut peer, rest.clone());
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert!(refusal["message"].as_str().unwrap().contains("2 of 3"));
    let db = store(&lever);
    db.execute("UPDATE threads SET access_instance=NULL WHERE id=?1", [&parent])
        .unwrap();
    let one = decision(&parent, &held[0], json!({"kind":"resume","task":held[0]["id"]}));
    assert_eq!(call(&mut peer, one)["code"], "refused");
    let report = decision(&parent, &held[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, report)["code"], "refused");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
}

#[test]
fn a_stale_recorded_mode_cannot_authorize_recovery_over_the_live_parent() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, _) = before_dispatch(&dir.0);
    open_live_parent(&mut peer, &parent);
    change_recorded_mode(&lever, &parent);
    let held = tasks(&mut peer, &parent);
    let resume = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    let response = call(&mut peer, resume);
    assert_eq!(response["code"], "refused", "{response}");
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn archiving_an_interrupted_child_withdraws_its_choice_and_invalidates_the_old_batch() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let archive = json!({"op":"archive","thread":held[0]["child"]["thread"],"archived":true});
    assert_eq!(call(&mut peer, archive)["reply"], "archived");
    let current = tasks(&mut peer, &parent);
    check_withdrawn_choice(&mut drawer, &held[0], &current[0]);
    let stale = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    let finish = decision(&parent, &current[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, finish)["reply"], "ok");
    assert_eq!(report(&mut drawer, &parent, 2)[0]["prompt_may_have_been_sent"], false);
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn restoring_an_archived_child_keeps_its_partial_answer_without_reopening_the_repeat_decision() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = call(&mut peer, limited_task(&parent, "wait", "wait"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("the partial answer", || {
        resume(&mut peer, child)["turns"][0]["answer"] == "waiting"
    });
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[0]["recovery"]["state"], "uncertain");
    for archived in [true, false] {
        let request = json!({"op":"archive","thread":child,"archived":archived});
        let reply = call(&mut peer, request);
        assert_eq!(reply["archived"], archived, "{reply}");
    }
    let restored = tasks(&mut peer, &parent);
    assert_eq!(restored[0]["recovery"]["state"], "held");
    for task in [&held[0], &restored[0]] {
        let repeat = decision(
            &parent,
            task,
            json!({"kind":"send-again","task":receipt["tasks"][0]["task"]}),
        );
        assert_eq!(call(&mut peer, repeat)["code"], "refused");
    }
    let record = resume(&mut peer, child);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(record["turns"][0]["answer"], "waiting");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let finish = decision(&parent, &restored[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, finish)["reply"], "ok");
    let results = report(&mut drawer, &parent, 1);
    assert_eq!(results[0]["partial"], "waiting");
    assert_eq!(results[0]["prompt_may_have_been_sent"], true);
}

#[test]
fn deleting_an_interrupted_child_publishes_only_the_current_choices_for_the_remaining_group() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let delete = json!({"op":"delete","thread":held[0]["child"]["thread"]});
    assert_eq!(call(&mut peer, delete)["reply"], "deleted");
    let current = tasks(&mut peer, &parent);
    assert!(current[0]["child"].is_null());
    assert_eq!(current[0]["prompt_may_have_been_sent"], false);
    check_withdrawn_choice(&mut drawer, &held[0], &current[0]);
    let stale = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    let rest = decision(&parent, &current[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, rest)["reply"], "ok");
    wait_until("both remaining prompts", || {
        dir.0.join("ready-2").exists() && dir.0.join("ready-3").exists()
    });
    assert!(!terminal(&dir.0, &lever, &["--list"], "", true).contains("(result on hold)"));
    assert!(!dir.0.join("ready-1").exists());
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
}

#[test]
fn a_personal_followup_retires_the_old_prompt_and_a_report_distinguishes_unsent_work() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let stale = decision(&parent, &held[1], json!({"kind":"resume","task":held[1]["id"]}));
    let child = held[1]["child"]["thread"].as_str().unwrap();
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let sent = call(&mut peer, json!({"op":"send","thread":child,"text":"Private review"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(text_of(&turn_events(&mut peer, child, 2)), "Independent answer");
    let refreshed = read_until(&mut drawer, |event| {
        event["event"] == "task" && event["task"]["id"] == held[1]["id"]
    });
    assert_eq!(refreshed["task"]["recovery"]["state"], "held");
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    let current = tasks(&mut peer, &parent);
    assert_eq!(current[1]["child"], held[1]["child"]);
    let again = decision(&parent, &current[1], json!({"kind":"send-again","task":held[1]["id"]}));
    assert_eq!(call(&mut peer, again)["code"], "refused");
    let finish = decision(&parent, &current[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, finish)["reply"], "ok");
    let results = report(&mut drawer, &parent, 2);
    assert_eq!(results[0]["prompt_may_have_been_sent"], false);
    assert_eq!(results[1]["prompt_may_have_been_sent"], false);
    assert_eq!(results[2]["prompt_may_have_been_sent"], false);
    assert!(!json!(results).to_string().contains("Independent answer"));
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "Private review\n"
    );
}

#[test]
fn a_held_group_stays_stopped_after_a_new_parent_message_and_restart() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert_eq!(listed.matches("Report on hold").count(), 1, "{listed}");
    assert_eq!(listed.matches("Prompt not sent").count(), 3, "{listed}");
    assert_eq!(listed.matches("--task ").count(), 3, "{listed}");
    assert_eq!(listed.matches("--remaining ").count(), 1, "{listed}");
    assert_eq!(listed.matches("crowbar-agent stop-group ").count(), 1, "{listed}");
    let stale = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    let (_, turn) = send(&mut peer, Some(&parent), "A new question");
    turn_events(&mut peer, &parent, turn);
    let (_lever, mut peer) = restart(&dir.0, &mut lever);
    let after = tasks(&mut peer, &parent);
    assert_eq!(after[0]["recovery"]["state"], "suppressed");
    for request in [
        stale,
        decision(&parent, &after[0], json!({"kind":"resume-remaining"})),
        decision(&parent, &after[0], json!({"kind":"return-results"})),
    ] {
        assert_eq!(call(&mut peer, request)["code"], "refused");
    }
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn a_child_stop_invalidates_the_batch_while_the_task_write_is_still_pending() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let db = store(&lever);
    crate::common::refuse_writes(&db, "UPDATE OF stop_scope ON tasks");
    let stop = call(&mut peer, json!({"op":"stop","thread":held[0]["child"]["thread"]}));
    assert_eq!(stop["code"], "storage-error", "{stop}");
    let current = tasks(&mut peer, &parent);
    check_withdrawn_choice(&mut drawer, &held[0], &current[0]);
    let stale = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    db.execute_batch("DROP TRIGGER refused").unwrap();
    wait_until("the task Stop saved on retry", || {
        db.query_row(
            "SELECT stop_scope IS 'thread' FROM tasks WHERE id=?1",
            [held[0]["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap()
    });
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn stopping_an_interrupted_child_withdraws_its_prompt_from_the_remaining_group() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let child = &held[0]["child"]["thread"];
    let stale = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":child}))["reply"], "ok");
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    let after = tasks(&mut peer, &parent);
    assert_eq!(after[0]["recovery"]["state"], "held");
    let one = decision(&parent, &after[0], json!({"kind":"resume","task":held[0]["id"]}));
    assert_eq!(call(&mut peer, one)["code"], "refused");
    let current = decision(&parent, &after[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, current)["reply"], "ok");
    wait_until("the other two prompts", || {
        dir.0.join("ready-2").exists() && dir.0.join("ready-3").exists()
    });
    assert!(!dir.0.join("ready-1").exists());
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    expect_delivery(&store(&lever), "suppressed");
}

#[test]
fn a_late_session_check_cannot_apply_the_parents_recovery_after_detaching_and_deleting_it() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let hold = dir.0.join("hold-review");
    let checking = dir.0.join("checking-review");
    std::fs::write(&hold, "").unwrap();
    let accepted = call(&mut peer, limited_task(&parent, "one", "Private review"));
    let child = accepted["tasks"][0]["child"].as_str().unwrap();
    wait_until("the first session check", || checking.exists());
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    std::fs::remove_file(&checking).unwrap();
    let held = tasks(&mut peer, &parent);
    let one = decision(&parent, &held[0], json!({"kind":"resume","task":held[0]["id"]}));
    assert_eq!(call(&mut peer, one)["reply"], "ok");
    wait_until("the new session check", || checking.exists());
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, child);
    let promote = json!({"op":"promote","thread":child,"task":held[0]["id"]});
    assert_eq!(call(&mut peer, promote)["reply"], "ok");
    assert_eq!(
        call(&mut peer, json!({"op":"archive","thread":parent}))["reply"],
        "archived"
    );
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":parent}))["reply"],
        "deleted"
    );
    std::fs::remove_file(hold).unwrap();
    let events = turn_events(&mut watcher, child, 2);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn group_stop_closes_a_held_group_with_no_live_child_and_survives_restart() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let stale = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    let stop = json!({"op":"stop-group","thread":parent,"group":held[0]["group"]});
    let reply = call(&mut peer, stop.clone());
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert_eq!(call(&mut peer, stale.clone())["code"], "refused");
    let stopped = tasks(&mut peer, &parent);
    for task in stopped.as_array().unwrap() {
        assert_eq!(task["group_stopped"], true);
        assert_eq!(task["recovery"]["state"], "suppressed");
        assert!(task.get("return_pending").is_none());
    }
    let (_lever, mut peer) = restart(&dir.0, &mut lever);
    assert_eq!(call(&mut peer, stop)["reply"], "ok");
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    assert_eq!(tasks(&mut peer, &parent), stopped);
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn group_stop_closes_recovery_while_the_stop_is_waiting_for_storage() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let db = store(&lever);
    crate::common::refuse_writes(&db, "UPDATE OF stopped ON task_groups");
    let stop = json!({"op":"stop-group","thread":parent,"group":held[0]["group"]});
    let reply = call(&mut peer, stop);
    assert_eq!(reply["code"], "storage-error", "{reply}");
    for action in [json!({"kind":"resume-remaining"}), json!({"kind":"return-results"})] {
        let reply = call(&mut peer, decision(&parent, &held[0], action));
        assert_eq!(reply["code"], "refused", "{reply}");
    }
    db.execute_batch("DROP TRIGGER refused").unwrap();
    wait_until("the group Stop saved on retry", || {
        tasks(&mut peer, &parent)[0]["group_stopped"] == true
    });
    assert!(!dir.0.join("reviews").exists());
    expect_delivery(&db, "suppressed");
}

#[test]
fn stopping_an_uncertain_assignment_keeps_one_warning_and_withdraws_the_repeat() {
    for group in [false, true] {
        let dir = TempDir::new();
        let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
        let receipt = call(&mut peer, limited_task(&parent, "wait", "wait"));
        let child = receipt["tasks"][0]["child"].as_str().unwrap();
        wait_until("the partial answer", || {
            resume(&mut peer, child)["turns"][0]["answer"] == "waiting"
        });
        let (mut lever, mut peer) = restart(&dir.0, &mut lever);
        let listed = |service: &RunningLever| terminal(&dir.0, service, &["tasks", &parent], "", true);
        let before = listed(&lever);
        assert_eq!(
            before.to_lowercase().matches("prompt may have been sent").count(),
            1,
            "{before}"
        );
        assert!(before.contains("--send-again"), "{before}");
        let stop = if group {
            json!({"op":"stop-group","thread":parent,"group":receipt["group"]})
        } else {
            json!({"op":"stop","thread":child})
        };
        assert_eq!(call(&mut peer, stop)["reply"], "ok");
        let stopped = listed(&lever);
        let (lever, _) = restart(&dir.0, &mut lever);
        for text in [stopped, listed(&lever)] {
            assert_eq!(
                text.to_lowercase().matches("prompt may have been sent").count(),
                1,
                "{text}"
            );
            assert!(text.contains("Last progress · waiting"), "{text}");
            assert!(!text.contains("--send-again"), "{text}");
        }
        assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
    }
}

#[test]
fn group_stop_closes_the_terminal_warning_without_waiting_for_a_late_yes() {
    use std::io::{BufRead, BufReader};
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let accepted = call(&mut peer, limited_task(&parent, "wait", "wait"));
    let child = accepted["tasks"][0]["child"].as_str().unwrap();
    let task = accepted["tasks"][0]["task"].as_str().unwrap();
    wait_until("the partial answer", || {
        resume(&mut peer, child)["turns"][0]["answer"] == "waiting"
    });
    let (mut lever, mut peer) = restart(&dir.0, &mut lever);
    let held = tasks(&mut peer, &parent);
    let stale = decision(&parent, &held[0], json!({"kind":"send-again","task":task}));
    let mut client = start_terminal(&dir.0, &lever, &["recover", &parent, "--send-again", task]);
    let mut output = BufReader::new(client.stderr.take().unwrap());
    let mut warning = Vec::new();
    output.read_until(b':', &mut warning).unwrap();
    assert!(
        String::from_utf8(warning)
            .unwrap()
            .contains("repeat an action or charge")
    );
    let stop = json!({"op":"stop-group","thread":parent,"group":accepted["group"]});
    assert_eq!(call(&mut peer, stop)["reply"], "ok");
    wait_until("the cancelled terminal confirmation", || {
        client.try_wait().unwrap().is_some()
    });
    assert!(!client.wait().unwrap().success());
    let mut message = String::new();
    output.read_line(&mut message).unwrap();
    assert_eq!(message.trim_end(), "");
    message.clear();
    output.read_line(&mut message).unwrap();
    assert!(message.starts_with("Cancelled."), "{message}");
    assert_eq!(call(&mut peer, stale.clone())["code"], "refused");
    let (_lever, mut peer) = restart(&dir.0, &mut lever);
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    assert_eq!(resume(&mut peer, child)["turns"][0]["answer"], "waiting");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
}

#[test]
fn stopping_a_partial_group_preserves_its_answer_and_only_the_other_group_resumes_and_reports() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let saved = held[1]["child"]["thread"].as_str().unwrap();
    let one = decision(&parent, &held[1], json!({"kind":"resume","task":held[1]["id"]}));
    std::fs::write(dir.0.join("release-2"), "").unwrap();
    assert_eq!(call(&mut peer, one)["reply"], "ok");
    wait_until("the saved result", || tasks(&mut peer, &parent)[1]["state"] == "done");
    let original = resume(&mut peer, saved)["turns"].clone();
    std::fs::remove_file(dir.0.join("checking-review")).unwrap();
    std::fs::write(dir.0.join("hold-review"), "").unwrap();
    let other = call(&mut peer, limited_task(&parent, "other", "Private review"));
    assert_eq!(other["reply"], "delegated", "{other}");
    wait_until("the second group", || dir.0.join("checking-review").exists());
    let (mut lever, mut peer) = restart(&dir.0, &mut lever);
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    let both = tasks(&mut peer, &parent);
    assert_eq!(both[0]["group"], other["group"]);
    assert_eq!(both[1]["group"], held[0]["group"]);
    let sibling = decision(&parent, &both[0], json!({"kind":"resume-remaining"}));
    let rest = decision(&parent, &both[1], json!({"kind":"resume-remaining"}));
    let close = decision(&parent, &both[1], json!({"kind":"return-results"}));
    let group = held[0]["group"].as_str().unwrap();
    terminal(&dir.0, &lever, &["stop-group", &parent, group], "", true);
    for request in [rest.clone(), close.clone()] {
        assert_eq!(call(&mut peer, request)["code"], "refused");
    }
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    for label in [
        "Group stopped",
        "Answer saved",
        "Finding 2",
        "Report on hold",
        "--task ",
        "--return ",
    ] {
        assert_eq!(listed.matches(label).count(), 1, "{listed}");
    }
    assert!(!listed.contains("--remaining"), "{listed}");
    assert_eq!(listed.matches("crowbar-agent stop-group ").count(), 1, "{listed}");
    assert!(
        listed.contains(&format!(
            "crowbar-agent stop-group {parent} {}",
            other["group"].as_str().unwrap()
        )),
        "{listed}"
    );
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let reply = call(&mut peer, sibling);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let result = report(&mut drawer, &parent, 2);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["id"], other["tasks"][0]["task"]);
    assert_eq!(result[0]["answer"], "Independent answer");
    assert!(result[0].get("return_pending").is_none());
    assert!(result[0].get("recovery").is_none());
    let (_lever, mut peer) = restart(&dir.0, &mut lever);
    for request in [rest, close] {
        assert_eq!(call(&mut peer, request)["code"], "refused");
    }
    let stopped = tasks(&mut peer, &parent);
    assert_eq!(stopped[2]["excerpt"], "Finding 2");
    assert_eq!(stopped[2]["group_stopped"], true);
    assert_eq!(resume(&mut peer, saved)["turns"], original);
    assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 3);
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "part 2\nPrivate review\n"
    );
}

#[test]
fn stopping_a_group_after_promotion_spares_the_resumed_child_but_closes_the_report() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let child = held[0]["child"]["thread"].as_str().unwrap();
    let one = decision(&parent, &held[0], json!({"kind":"resume","task":held[0]["id"]}));
    assert_eq!(call(&mut peer, one)["reply"], "ok");
    wait_until("the continued prompt", || dir.0.join("ready-1").exists());
    let promoted = call(&mut peer, json!({"op":"promote","thread":child,"task":held[0]["id"]}));
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    let current = tasks(&mut peer, &parent);
    let rest = decision(&parent, &current[1], json!({"kind":"resume-remaining"}));
    let stop = json!({"op":"stop-group","thread":parent,"group":held[0]["group"]});
    assert_eq!(call(&mut peer, stop)["reply"], "ok");
    let stopped = tasks(&mut peer, &parent);
    assert_eq!(stopped[0]["independent"], true);
    assert_eq!(stopped[0]["group_stopped"], true);
    assert_eq!(stopped[0]["state"], "working");
    assert_eq!(call(&mut peer, rest)["code"], "refused");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    wait_until("the independent answer", || {
        tasks(&mut peer, &parent)[0]["state"] == "done"
    });
    assert_eq!(resume(&mut peer, child)["turns"][1]["answer"], "Finding 1");
    assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 2);
    expect_delivery(&store(&lever), "suppressed");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "part 1\n");
}

#[test]
fn selective_undo_reads_scripted_codex_file_reports_and_recovers_the_group_after_lever_restarts() {
    use std::fs;

    let dir = TempDir::new();
    let guide = dir.0.join("Guide");
    fs::create_dir(&guide).unwrap();
    let chapter = guide.join("chapter.txt");
    let key = guide.join("key.txt");
    let original = "The ferry leaves at dawn.\nBoard at the pier.\nBring a map.\n";
    fs::write(&chapter, original).unwrap();
    fs::write(&key, "West\n").unwrap();
    fs::write(dir.0.join("review-edits"), "").unwrap();
    let (mut lever, mut peer, parent) = super::copies::at_work(&dir.0, Vec::new(), &guide);
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":guide}));
    let assignments = ["Update the crossing", "Correct the key"].map(|title| {
        json!({"instance":"fixture","model":"fixture","effort":"high","purpose":title,
               "brief":title,"workspace":{"type":"root"}})
    });
    let group = call(
        &mut peer,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"edit-guide",
        "purpose":"Edit the guide","report":"group","assignments":assignments}),
    );
    assert_eq!(group["reply"], "delegated", "{group}");
    assert_eq!(group["tasks"].as_array().map(Vec::len), Some(2), "{group}");
    let scope = json!({"kind":"group","group":group["group"]});
    let request = json!({"op":"preview-recovery-point","thread":parent,"scope":scope});
    wait_until("both children report their edits", || {
        let rows = tasks(&mut peer, &parent);
        rows[0]["state"] == "done" && rows[1]["state"] == "done" && call(&mut peer, request.clone())["turns"] == 2
    });
    let edited = original.replace("dawn", "noon");
    assert_eq!(fs::read_to_string(&chapter).unwrap(), edited);
    assert_eq!(fs::read(&key).unwrap(), b"East\n");
    let later = edited.replace("a map", "my notes");
    fs::write(&chapter, &later).unwrap();
    let seen = call(&mut peer, request.clone());
    assert_eq!(seen["turns"], 2, "{seen}");
    assert_eq!(seen["effects"][0]["title"], "Send proof", "{seen}");
    assert_eq!(seen["files"][0]["outcome"], "keeps-later-edits", "{seen}");
    assert_eq!(seen["files"][1]["outcome"], "restores", "{seen}");
    fs::write(&key, "My route\n").unwrap();
    let apply = |preview: &Value| {
        json!({"op":"restore-recovery-point","thread":parent,"scope":scope,
        "digest":preview["digest"]})
    };
    let stale = call(&mut peer, apply(&seen));
    assert_eq!(stale["stale"], true, "{stale}");
    assert_eq!(stale["files"][1]["conflict"], "changed-since", "{stale}");
    assert_eq!(fs::read_to_string(&chapter).unwrap(), later);
    let done = call(&mut peer, apply(&stale));
    assert_eq!(done["restored"], json!(["chapter.txt"]), "{done}");
    let (_lever, mut peer) = restart(&dir.0, &mut lever);
    assert_eq!(
        fs::read_to_string(&chapter).unwrap(),
        original.replace("a map", "my notes")
    );
    let mut review = request;
    review["restore"] = done["restore"].clone();
    let seen = call(&mut peer, review);
    let mut undo = apply(&seen);
    undo["restore"] = done["restore"].clone();
    assert_eq!(call(&mut peer, undo)["restored"], json!(["chapter.txt"]));
    assert_eq!(fs::read_to_string(&chapter).unwrap(), later);
    assert_eq!(fs::read(&key).unwrap(), b"My route\n");
}
