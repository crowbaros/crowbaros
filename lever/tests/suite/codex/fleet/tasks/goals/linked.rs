mod ownership;
mod recovery;

use super::*;
use crate::codex::fleet::projects;

fn task_on_goal(origin: &mut Machine, read: &Value, task: &str) -> Value {
    let page = call(&mut origin.person, read.clone());
    let goal = page["goals"][0]["goal"].as_str().unwrap();
    page["status"][goal]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == task)
        .unwrap()
        .clone()
}

#[test]
fn a_goal_distinguishes_remote_work_from_a_local_thread_with_the_same_id() {
    let mut origin = Machine::new();
    let owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (read, _) = conversation(&mut origin);
    let (_route, address) = owner.route(&pair);
    let (_, task) = assign(&mut origin, 2, "review", member(&pair, &owner, "part 1"));
    let receipt = origin.status(&task, address, false);
    let child = receipt.child.unwrap();
    unrelated_thread(&origin.lever, &child.thread);
    let row = task_on_goal(&mut origin, &read, &task);
    assert_eq!(row["paired"]["view"]["machine"]["id"], pair.peer.id.0, "{row}");
    assert_eq!(row["paired"]["view"]["child"]["thread"], child.thread);
    assert_eq!(row["paired"]["revision"], 1);
    assert!(row.get("child").is_none());
    owner.release(1);
    owner.wait_for("done", 1);
    assert_eq!(origin.status(&task, address, false).state, State::Done);
    let row = task_on_goal(&mut origin, &read, &task);
    assert_eq!(row["paired"]["excerpt"], "Finding 1");
    assert!(row.get("child").is_none());
}

fn link(origin: &mut Machine, owner: &mut Machine, pair: &FleetPair, read: &Value) -> Value {
    let (remote, _) = conversation(owner);
    let (_share, destination) = projects::share(&owner.lever, &pair.reversed(), remote["project"].as_str().unwrap());
    let offer = call(
        &mut origin.person,
        json!({"op":"linked-project","action":"inspect","destination":destination}),
    );
    assert_eq!(offer["result"], "inspected", "{offer}");
    let saved = call(
        &mut origin.person,
        json!({
            "op":"linked-project","action":"link","local":read["project"],
            "destination":destination,"place":offer["offer"]["place"]
        }),
    );
    assert_eq!(saved["result"], "linked", "{saved}");
    saved["link"].clone()
}

fn targets(link: &Value, address: SocketAddr) -> Value {
    json!({"op":"linked-project","action":"goal-task","operation":{"kind":"targets","link":link,"address":address}})
}

#[test]
fn a_linked_goal_can_inspect_an_offered_thread_without_starting_work() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (read, _) = conversation(&mut origin);
    let link = link(&mut origin, &mut owner, &pair, &read);
    let (_route, address) = owner.route(&pair);
    let mut surface = handshake(&origin.lever.surface);
    let answer = call(&mut surface, targets(&link, address));
    assert_eq!(answer["result"], "received", "{answer}");
    let offer = &answer["response"];
    assert_eq!(offer["thread"], owner.thread);
    assert_eq!(offer["linked"]["place"], link["place"]);
    assert!(offer["linked"].get("copy").is_none());
    assert_eq!(offer["capacity"]["active"], 0);
    assert!(
        offer["targets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["instance"] == "fixture")
    );
    assert!(owner.tasks().is_empty() && origin.tasks().is_empty());
}

struct Linked {
    origin: Machine,
    owner: Machine,
    pair: FleetPair,
    link: Value,
    read: Value,
    stop: Value,
}

impl Linked {
    fn new() -> Self {
        Self::from_conversation(conversation)
    }

    fn from_conversation(source: impl FnOnce(&mut Machine) -> (Value, Value)) -> Self {
        let mut origin = Machine::new();
        let mut owner = Machine::new();
        let pair = pair_machines(&origin.lever, &owner.lever);
        let (read, stop) = source(&mut origin);
        let link = link(&mut origin, &mut owner, &pair, &read);
        Self {
            origin,
            owner,
            pair,
            link,
            read,
            stop,
        }
    }

    fn request(&self, key: &str, brief: &str) -> Value {
        let mut assignment = serde_json::to_value(member(&self.pair, &self.owner, brief)).unwrap();
        assignment["goal"] = json!({
            "project":self.read["project"],"goal":self.stop["change"]["goal"],
            "revision":1,"place":self.link["place"]
        });
        json!({"op":"linked-project","action":"goal-task","operation":{
            "kind":"assign","thread":self.origin.thread,"turn":1,"key":key,"assignment":assignment
        }})
    }

    fn assign(&self, key: &str, brief: &str) -> String {
        let request = self.request(key, brief);
        let mut surface = handshake(&self.origin.lever.surface);
        let saved = call(&mut surface, request.clone());
        assert_eq!(saved["result"], "assigned", "{saved}");
        assert_eq!(call(&mut surface, request), saved);
        saved["tasks"][0].as_str().unwrap().to_owned()
    }

    fn sync(&self, task: &str, address: SocketAddr) -> Value {
        let mut surface = handshake(&self.origin.lever.surface);
        call(
            &mut surface,
            json!({"op":"linked-project","action":"goal-task","operation":{
                "kind":"sync","thread":self.origin.thread,"task":task,"address":address
            }}),
        )
    }

    fn paired(&mut self, task: &str) -> Value {
        task_on_goal(&mut self.origin, &self.read, task)["paired"].clone()
    }
}

#[test]
fn one_linked_receipt_survives_a_lost_acknowledgement_a_local_result_and_a_restart() {
    let mut work = Linked::new();
    let (route, address) = work.owner.route(&work.pair);
    let task = work.assign("look", "part 1");
    let saved = work.paired(&task);
    assert_eq!(saved["view"]["state"], "unsent", "{saved}");
    assert_eq!(saved["origin"]["id"], work.pair.local.id.0);
    assert_eq!(saved["view"]["goal"]["place"], work.link["place"]);
    assert_eq!(saved["view"]["goal"]["goal"], work.stop["change"]["goal"]);
    assert_eq!(saved["view"]["goal"]["revision"], 1);
    assert!(work.owner.tasks().is_empty());
    lose_receipt(&mut work.origin, &task, address, false);
    drop(route);
    work.owner.wait_for("working", 1);
    let incoming = work.owner.tasks().remove(0);
    assert_eq!(incoming["fleet"]["goal"], saved["view"]["goal"]);
    assert_eq!(incoming["fleet"]["machine"]["id"], work.pair.local.id.0);
    let child = incoming["child"]["thread"].as_str().unwrap();
    let record = resume(&mut work.owner.person, child);
    assert_eq!(record["mode"], "read-only+never");
    assert_eq!(record["turns"][0]["message"], "part 1");
    assert!(!record.to_string().contains("Check references"));
    unrelated_thread(&work.origin.lever, child);
    std::fs::remove_file(work.origin.directory.0.join("limited-tools")).unwrap();
    let mut local = crate::codex::limited_task(&work.origin.thread, "sibling", "part 2");
    local["turn"] = json!(2);
    let local = call(&mut work.origin.person, local);
    assert_eq!(local["reply"], "delegated", "{local}");
    work.origin.release(2);
    work.origin.wait_for("done", 1);
    assert_eq!(work.paired(&task)["view"]["unconfirmed"], true);
    assert_eq!(
        work.origin
            .tasks()
            .iter()
            .filter(|row| row["excerpt"] == "Finding 2")
            .count(),
        1
    );
    work.origin.restart();
    assert_eq!(work.paired(&task)["view"]["unconfirmed"], true);
    work.owner.release(1);
    work.owner.wait_for("done", 1);
    let (_route, address) = work.owner.route(&work.pair);
    let done = work.sync(&task, address);
    assert_eq!(done["response"]["state"], "done", "{done}");
    assert_eq!(done["response"]["id"]["goal"], saved["view"]["goal"]);
    assert_eq!(done["response"]["child"]["thread"], child);
    assert_eq!(work.sync(&task, address), done);
    let row = task_on_goal(&mut work.origin, &work.read, &task);
    assert!(row.get("child").is_none());
    assert_eq!(row["paired"]["excerpt"], "Finding 1");
    assert!(row["paired"]["view"].get("check").is_none());
    assert_eq!(work.owner.tasks().len(), 1);
    let reviews = std::fs::read_to_string(work.owner.directory.0.join("reviews")).unwrap();
    assert_eq!(reviews.lines().collect::<Vec<_>>(), ["part 1"]);
    let guides = std::fs::read_to_string(work.owner.directory.0.join("guides")).unwrap_or_default();
    for private in ["Check references", "Read citations", "Finding 2"] {
        assert!(!guides.contains(private));
    }
    let local = work.origin.tasks();
    assert_eq!(local.len(), 2);
    assert_eq!(local.iter().filter(|row| row["excerpt"] == "Finding 1").count(), 1);
    assert_eq!(resume(&mut work.origin.person, child)["turns"], json!([]));
}

#[test]
fn a_different_goal_revision_link_or_origin_cannot_borrow_the_reviewed_destination() {
    let mut work = Linked::new();
    let mut surface = handshake(&work.origin.lever.surface);
    for (field, value) in [
        ("/turn", json!(2)),
        ("/assignment/goal/project", json!("different")),
        ("/assignment/goal/revision", json!(2)),
        ("/assignment/goal/goal", json!("missing")),
        ("/assignment/goal/place/identity", json!("moved")),
        ("/assignment/goal/place/folder", json!("/elsewhere")),
        ("/assignment/goal/place/project", json!("other")),
        ("/assignment/work/access", json!("parent")),
        ("/assignment/work/brief", json!("<shared-tree>private</shared-tree>")),
    ] {
        let mut request = work.request("invalid", "part 1");
        *request["operation"].pointer_mut(field).unwrap() = value;
        let refused = call(&mut surface, request);
        assert_eq!(refused["reply"], "error", "{field} {refused}");
    }
    assert!(work.origin.tasks().is_empty() && work.owner.tasks().is_empty());
    let (_route, address) = work.owner.route(&work.pair);
    let task = work.assign("look", "wait");
    let unlinked = call(
        &mut surface,
        json!({"op":"linked-project","action":"unlink","link":work.link}),
    );
    assert_eq!(unlinked["result"], "unlinked", "{unlinked}");
    assert_eq!(work.sync(&task, address)["reply"], "error");
    assert_eq!(work.paired(&task)["view"]["state"], "unsent");
    assert!(work.owner.tasks().is_empty());
}

#[test]
fn revocation_during_an_offline_goal_stop_cannot_transfer_authority_to_a_new_pairing() {
    let mut work = Linked::new();
    let (route, address) = work.owner.route(&work.pair);
    let task = work.assign("read", "wait");
    let started = work.sync(&task, address);
    assert_eq!(started["response"]["state"], "working", "{started}");
    drop(route);
    stop_goal(&mut work.origin, &work.stop);
    assert_eq!(work.paired(&task)["view"]["state"], "stopping");
    revoke(&work.origin.lever, &work.pair);
    revoke(&work.owner.lever, &work.pair.reversed());
    work.origin.restart();
    let pair = pair_machines(&work.origin.lever, &work.owner.lever);
    assert_ne!(pair.pairing, work.pair.pairing);
    let (_route, address) = work.owner.route(&pair);
    let rejected = work.sync(&task, address);
    assert_eq!(rejected["reply"], "error", "{rejected}");
    let row = work.paired(&task);
    assert_eq!(row["view"]["state"], "stopping", "{row}");
    assert_eq!(row["view"]["unconfirmed"], true);
    assert_eq!(work.owner.tasks()[0]["state"], "working");
    let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
    let (ok, printed) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    assert!(ok, "{printed}");
    for expected in ["Stop unconfirmed", "original pairing", &task, &work.pair.peer.id.0] {
        assert!(printed.contains(expected), "{expected} {printed}");
    }
    let status = call(&mut work.origin.person, work.read);
    assert_eq!(status["goals"][0]["pending_stops"], json!([work.origin.thread]));
    assert_eq!(status["goals"][0]["state"], "stopped");
}

#[test]
fn a_late_linked_result_reports_what_finished_without_reopening_a_stopped_goal() {
    let mut work = Linked::new();
    let (route, address) = work.owner.route(&work.pair);
    let task = work.assign("look", "part 1");
    lose_receipt(&mut work.origin, &task, address, false);
    drop(route);
    stop_goal(&mut work.origin, &work.stop);
    work.owner.release(1);
    work.owner.wait_for("done", 1);
    let (_route, address) = work.owner.route(&work.pair);
    let done = work.sync(&task, address);
    assert_eq!(done["response"]["state"], "done", "{done}");
    assert_eq!(work.paired(&task)["excerpt"], "Finding 1");
    let status = call(&mut work.origin.person, work.read);
    assert_eq!(status["goals"][0]["state"], "stopped");
    assert!(status["goals"][0].get("pending_stops").is_none());
    assert_eq!(
        resume(&mut work.origin.person, &work.origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn the_terminal_binds_the_inspected_destination_and_reports_only_a_recorded_remote_check() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let address = address.to_string();
    let directory = work.origin.directory.0.clone();
    let terminal = crate::codex::promotion::terminal(&directory, &work.origin.lever);
    let local = work.read["project"].as_str().unwrap();
    let goal = work.stop["change"]["goal"].as_str().unwrap();
    let id = &work.pair.peer.id.0;
    let (ok, offer) = terminal(&["fleet", "goal-targets", local, id, &address], "");
    assert!(ok, "{offer}");
    for expected in [
        id,
        work.link["place"]["folder"].as_str().unwrap(),
        "No copy",
        "fixture",
        "commands",
        "places in use",
    ] {
        assert!(offer.contains(expected), "{expected} {offer}");
    }
    let target = offer.lines().find_map(|line| line.strip_prefix("Target  ")).unwrap();
    let send = |to: &str| {
        terminal(
            &[
                "fleet",
                "assign-goal",
                local,
                id,
                &address,
                to,
                goal,
                "1",
                "check",
                "fixture",
                "fixture",
                "high",
                "commands",
                "Check assigned folder",
            ],
            "",
        )
    };
    assert!(!send(&"0".repeat(64)).0);
    assert!(work.origin.tasks().is_empty() && work.owner.tasks().is_empty());
    let (ok, started) = send(target);
    assert!(ok, "{started}");
    let task = work.origin.tasks()[0]["id"].as_str().unwrap().to_owned();
    work.owner.wait_for("done", 1);
    let (ok, done) = terminal(&["fleet", "sync", &work.origin.thread, &task, &address], "");
    assert!(ok && done.contains("Test command finished"), "{done}");
    let (ok, status) = terminal(&["project", local, "--status"], "");
    assert!(ok, "{status}");
    for expected in [
        goal,
        id,
        "Goal revision 1",
        "No copy",
        "Test command finished",
        "Nothing was verified in the local project",
        "Read the findings",
    ] {
        assert!(status.contains(expected), "{expected} {status}");
    }
    let page = call(&mut work.origin.person, work.read);
    assert!(page["status"][goal].get("check").is_none());
    assert_eq!(page["goals"][0]["state"], "open");
}

#[test]
fn a_question_that_cannot_be_forwarded_stays_on_the_assigned_machine() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let task = work.assign("edition", "Repeated prompts");
    let receipt = work.origin.status(&task, address, false);
    let child = receipt.child.unwrap().thread;
    let saved = work.owner.db();
    wait_until("a decision on the assigned machine", || {
        saved
            .query_row("SELECT count(*) FROM requests WHERE state='waiting'", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
            == 1
    });
    let protected = work.origin.status(&task, address, false);
    assert_eq!(protected.state, State::LocalDecision);
    assert!(protected.decision.is_none());
    let page = call(&mut work.origin.person, work.read.clone());
    let goal = work.stop["change"]["goal"].as_str().unwrap();
    assert_eq!(page["status"][goal]["kind"], "decision", "{page}");
    let remote = resume(&mut work.owner.person, &child);
    let request = &remote["turns"][0]["requests"][0]["request"];
    assert!(request.is_string(), "{remote}");
    assert!(!page.to_string().contains(request.as_str().unwrap()));
    assert!(!page.to_string().contains("Which edition?"));
    {
        let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
        let (ok, printed) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
        assert!(ok && printed.contains("Answer on the assigned machine"), "{printed}");
        assert!(!printed.contains("Which edition?"));
        assert!(!printed.contains("fleet decide"));
    }
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"yes"});
    assert_eq!(call(&mut work.origin.person, answer)["reply"], "error");
    let decline = json!({"op":"answer","thread":child,"request":request,"answer":"no"});
    assert_eq!(call(&mut work.owner.person, decline)["reply"], "ok");
    work.owner.wait_for("done", 1);
    let done = work.origin.status(&task, address, false);
    assert_eq!(done.result.as_deref(), Some("private"));
    assert_eq!(done.state, State::Done);
}

#[test]
fn a_protected_approval_for_the_goal_returns_only_to_the_origin() {
    let mut work = Linked::from_conversation(|origin| {
        let project = first_message(origin, "read-only", "Check references");
        assert_eq!(text_of(&turn_events(&mut origin.person, &origin.thread, 1)), "answered");
        first_goal(origin, &project)
    });
    let (_route, address) = work.owner.route(&work.pair);
    let task = work.assign("check", "part 1");
    let started = work.origin.status(&task, address, false);
    assert_eq!(started.state, State::Working);
    let goal = work.stop["change"]["goal"].as_str().unwrap();
    let thread = &work.origin.thread;
    let person = &mut work.origin.person;
    let sent = call(
        person,
        json!({
            "op":"send","thread":thread,"conversation":work.read["project"],"draft_key":"second",
            "expected_mode":"read-only","workspace":{"type":"root","folder":work.origin.directory.0.join("Book")},
            "text":"run","goal":{"goal":goal,"expected_revision":1}
        }),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    let approval = waiting(person);
    assert!(approval["act"].is_string());
    assert_eq!(
        std::fs::read_to_string(work.origin.directory.0.join("access")).unwrap(),
        "readOnly/on-request"
    );
    let mut drawer = handshake(&work.origin.lever.surface);
    let page = call(&mut drawer, work.read.clone());
    let status = &page["status"][goal];
    assert_eq!(status["kind"], "decision", "{status}");
    assert_eq!(status["requests"][0]["thread"], *thread);
    assert_eq!(status["requests"][0]["request"], approval["request"]);
    assert!(
        !work
            .owner
            .tasks()
            .iter()
            .any(|row| row.to_string().contains(approval["request"].as_str().unwrap()))
    );
    let decline = json!({"op":"answer","thread":thread,"request":approval["request"],"answer":"no"});
    assert_eq!(call(&mut work.owner.person, decline.clone())["reply"], "error");
    assert_eq!(call(&mut drawer, decline)["reply"], "ok");
    assert_eq!(text_of(&turn_events(person, thread, 2)), "decline");
    assert_eq!(work.origin.status(&task, address, false).state, State::Working);
    work.owner.release(1);
    work.owner.wait_for("done", 1);
    assert_eq!(work.sync(&task, address)["response"]["state"], "done");
    let saved = work.origin.db();
    wait_until("the later denial on this goal to hold the report", || {
        saved
            .query_row(
                "SELECT g.delivery='held' AND w.held='goal-denied' AND g.return_turn IS NULL
             FROM task_groups g JOIN goal_wakes w ON w.group_id=g.id JOIN tasks a ON a.group_id=g.id WHERE a.id=?1",
                [&task],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
    });
    let page = call(&mut drawer, work.read.clone());
    let row = &page["status"][goal]["tasks"][0];
    assert_eq!(row["id"], task);
    assert_eq!(row["paired"]["excerpt"], "Finding 1");
    let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
    let (ok, printed) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    let reason = "You declined a request.";
    assert!(row["waiting"].as_str().is_some_and(|s| s.contains(reason)), "{row}");
    assert!(
        ok && printed.contains(reason) && printed.contains("Finding 1"),
        "{printed}"
    );
}

#[test]
fn a_managed_repository_copy_keeps_its_identity_and_failure_on_the_verifying_machine() {
    let mut work = Linked::new();
    let root = work.owner.directory.0.join("Book");
    crate::projects::copies::repo(&root);
    let launched = call(
        &mut work.owner.person,
        json!({
            "op":"launch-thread","project":work.link["place"]["project"],"request_id":"reader",
            "instance":"fixture","workspace":{"type":"copy","branch":"edition"},
            "message":"Read the index"
        }),
    );
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    work.owner.thread = launched["thread_id"].as_str().unwrap().to_owned();
    wait_until("copy to finish opening", || {
        resume(&mut work.owner.person, &work.owner.thread)["turns"][0]["state"] == "done"
    });
    let (_route, address) = work.owner.route(&work.pair);
    let offer = call(&mut work.origin.person, targets(&work.link, address));
    assert_eq!(offer["result"], "received", "{offer}");
    let copy = &offer["response"]["linked"]["copy"];
    assert_eq!(copy["folder"], launched["cwd"], "{offer}");
    assert!(copy["id"].is_string());
    assert_ne!(copy["identity"], work.link["place"]["identity"]);
    let wrong = work.assign("wrong", "Check assigned folder");
    let refused = work.origin.status(&wrong, address, false);
    assert_eq!(refused.state, State::Refused);
    assert!(refused.child.is_none() && work.owner.tasks().is_empty());
    let mut request = work.request("review", "Fail assigned check");
    request["operation"]["assignment"]["goal"]["copy"] = copy.clone();
    let saved = call(&mut work.origin.person, request);
    assert_eq!(saved["result"], "assigned", "{saved}");
    let task = saved["tasks"][0].as_str().unwrap();
    let started = work.sync(task, address);
    assert_eq!(started["response"]["id"]["goal"]["copy"], *copy, "{started}");
    work.owner.wait_for("done", 1);
    let done = work.sync(task, address);
    assert_eq!(done["response"]["check"], "failed", "{done}");
    assert!(!done.to_string().contains("cargo test"));
    let view = work.paired(task);
    assert_eq!(view["view"]["check"], "failed");
    assert_eq!(view["view"]["goal"]["copy"], *copy);
    assert_eq!(std::fs::read_to_string(root.join("text")).unwrap(), "original");
    let child = done["response"]["child"]["thread"].as_str().unwrap();
    assert_eq!(resume(&mut work.owner.person, child)["cwd"], copy["folder"]);
}

#[test]
fn a_replaced_folder_at_the_same_path_cannot_receive_or_redirect_a_saved_assignment() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let offer = call(&mut work.origin.person, targets(&work.link, address));
    assert_eq!(offer["result"], "received", "{offer}");
    let task = work.assign("before-move", "part 1");
    let root = work.owner.directory.0.join("Book");
    std::fs::rename(&root, work.owner.directory.0.join("Original")).unwrap();
    std::fs::create_dir(&root).unwrap();
    let refusal = work.sync(&task, address);
    assert!(
        refusal["reply"] == "error" || refusal["response"]["state"] == "refused",
        "{refusal}"
    );
    assert!(work.owner.tasks().is_empty());
    let again = call(&mut work.origin.person, targets(&work.link, address));
    assert_ne!(again["response"]["outcome"], "targets", "{again}");
}

#[test]
fn an_edit_before_first_contact_keeps_the_old_brief_here() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let task = work.assign("first", "Check assigned folder");
    let changed = call(
        &mut work.origin.person,
        json!({
            "op":"change-goal","version":1,"key":format!("{:032x}",3),"project":work.read["project"],
            "thread":work.origin.thread,"change":{"kind":"edit","goal":work.stop["change"]["goal"],
            "expected_revision":1,"text":"Check only chapter two"}
        }),
    );
    assert_eq!(changed["goal"]["revision"], 2, "{changed}");
    let old = work.sync(&task, address);
    assert_eq!(old["reply"], "error", "{old}");
    let row = task_on_goal(&mut work.origin, &work.read, &task);
    assert_eq!(row["paired"]["revision"], 1);
    assert!(row.get("waiting").is_none(), "{row}");
    assert!(work.owner.tasks().is_empty());
    {
        let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
        let (ok, status) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
        assert!(ok && status.contains("The goal changed before sending"), "{status}");
        assert!(status.contains("crowbar-agent stop-group"), "{status}");
        assert!(!status.contains("fleet sync"), "{status}");
        let (ok, tasks) = terminal(&["tasks", &work.origin.thread], "");
        assert!(ok && tasks.contains("fleet stop"), "{tasks}");
        assert!(tasks.contains("Unsent tasks stay here."), "{tasks}");
        assert!(
            !tasks.contains("fleet sync") && !tasks.contains("fleet receipt"),
            "{tasks}"
        );
    }
    let stale = work.request("stale", "part 1");
    assert_eq!(call(&mut work.origin.person, stale)["reply"], "error");
    let mut next = work.request("chapter", "part 2");
    next["operation"]["assignment"]["goal"]["revision"] = json!(2);
    let saved = call(&mut work.origin.person, next);
    assert_eq!(saved["result"], "assigned", "{saved}");
    let new_task = saved["tasks"][0].as_str().unwrap();
    assert_ne!(task, new_task);
    assert_eq!(work.sync(new_task, address)["response"]["state"], "working");
    assert_eq!(work.paired(new_task)["revision"], 2);
    assert_eq!(work.owner.tasks().len(), 1);
}

#[test]
fn stopping_one_of_two_goals_on_the_same_turn_reaches_only_its_own_linked_child() {
    let mut work = Linked::new();
    let (route, address) = work.owner.route(&work.pair);
    let second = call(
        &mut work.origin.person,
        json!({
            "op":"change-goal","version":1,"key":format!("{:032x}",3),"project":work.read["project"],
            "thread":work.origin.thread,"change":{"kind":"add","turn":1,"text":"Check the second edition"}
        }),
    );
    assert_eq!(second["reply"], "goal-changed", "{second}");
    let sibling_goal = second["goal"]["goal"].as_str().unwrap();
    let first = work.assign("stop", "wait");
    let mut sibling = work.request("keep", "wait");
    sibling["operation"]["assignment"]["goal"]["goal"] = json!(sibling_goal);
    let sibling = call(&mut work.origin.person, sibling);
    assert_eq!(sibling["result"], "assigned", "{sibling}");
    let keep = sibling["tasks"][0].as_str().unwrap();
    let left = work.origin.status(&first, address, false).child.unwrap();
    let right = work.origin.status(keep, address, false).child.unwrap();
    assert_ne!(left, right);
    drop(route);
    stop_goal(&mut work.origin, &work.stop);
    let pending = call(&mut work.origin.person, work.read.clone());
    let goal = work.stop["change"]["goal"].as_str().unwrap();
    assert_eq!(
        pending["status"][goal]["tasks"][0]["paired"]["view"]["state"], "stopping",
        "{pending}"
    );
    assert_eq!(
        pending["status"][sibling_goal]["tasks"][0]["paired"]["view"]["state"],
        "working"
    );
    let (_route, address) = work.owner.route(&work.pair);
    work.sync(&first, address);
    work.owner.wait_for("stopped", 1);
    assert_eq!(work.sync(&first, address)["response"]["state"], "stopped");
    assert_eq!(work.sync(keep, address)["response"]["state"], "working");
    assert_eq!(
        resume(&mut work.owner.person, &right.thread)["turns"][0]["state"],
        "working"
    );
    let confirmed = call(&mut work.origin.person, work.read);
    assert_eq!(confirmed["status"][goal]["kind"], "stopped");
    assert!(
        confirmed["goals"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("pending_stops").is_none())
    );
    assert_eq!(confirmed["status"][sibling_goal]["tasks"][0]["id"], keep);
}

#[test]
fn deleting_the_remote_child_replaces_its_answer_and_check_on_the_next_contact() {
    let mut work = Linked::new();
    let (_route, address) = work.owner.route(&work.pair);
    let task = work.assign("checked", "Check assigned folder");
    let child = work.origin.status(&task, address, false).child.unwrap();
    work.owner.wait_for("done", 1);
    assert_eq!(work.sync(&task, address)["response"]["check"], "finished");
    let deleted = call(&mut work.owner.person, json!({"op":"delete","thread":child.thread}));
    assert_eq!(deleted["reply"], "deleted", "{deleted}");
    assert_eq!(work.paired(&task)["excerpt"], "Read the findings");
    let result = work.sync(&task, address);
    assert_eq!(result["response"]["notice"], "deleted", "{result}");
    assert!(result["response"].get("check").is_none());
    let row = work.paired(&task);
    assert_eq!(row["view"]["child"]["thread"], child.thread);
    assert_eq!(row["view"]["notice"], "deleted");
    assert!(row["view"].get("check").is_none());
    assert_eq!(row["excerpt"], "The answer was deleted on the assigned machine.");
    let terminal = crate::codex::promotion::terminal(&work.origin.directory.0, &work.origin.lever);
    let (ok, status) = terminal(&["project", work.read["project"].as_str().unwrap(), "--status"], "");
    assert!(ok && status.contains("The answer was deleted"), "{status}");
    let (ok, sync) = terminal(&["fleet", "sync", &work.origin.thread, &task, &address.to_string()], "");
    assert!(ok && sync.contains("The answer was deleted"), "{sync}");
    assert!(!sync.contains("No test command confirmed"), "{sync}");
    for stale in ["Read the findings", "Test command finished", "Review the answer."] {
        assert!(!status.contains(stale), "{status}");
    }
}

#[test]
fn a_private_side_in_the_project_cannot_send_work_or_supply_context_to_the_other_machine() {
    let mut work = Linked::new();
    let mut drawer = handshake(&work.origin.lever.surface);
    let private = "Which ending should we leave out of the review?";
    let opened = call(
        &mut drawer,
        json!({
            "op":"ask-side","draft_key":format!("{:032x}",8),"text":private,
            "source":{"thread":work.origin.thread,"instance":"fixture","model":"fixture","effort":"high",
                "cwd":work.origin.directory.0.join("Book"),"project":work.read["project"]}
        }),
    );
    assert_eq!(opened["reply"], "sent", "{opened}");
    let side = opened["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(&mut drawer, side, 1)), "answered");
    assert_eq!(resume(&mut drawer, side)["side"]["thread"], work.origin.thread);
    let mut wrong = work.request("side", "Read the index");
    wrong["operation"]["thread"] = json!(side);
    assert_eq!(call(&mut drawer, wrong)["reply"], "error");
    let (_route, address) = work.owner.route(&work.pair);
    let task = work.assign("index", "Check assigned folder");
    work.sync(&task, address);
    work.owner.wait_for("done", 1);
    let done = work.sync(&task, address);
    assert_eq!(done["response"]["state"], "done", "{done}");
    let child = done["response"]["child"]["thread"].as_str().unwrap();
    let record = resume(&mut work.owner.person, child);
    assert_eq!(record["turns"][0]["message"], "Check assigned folder");
    assert!(!record.to_string().contains(private));
    assert!(!done.to_string().contains(private));
    let reviews = std::fs::read_to_string(work.owner.directory.0.join("reviews")).unwrap();
    assert_eq!(reviews.lines().collect::<Vec<_>>(), ["Check assigned folder"]);
    let guide = std::fs::read_to_string(work.owner.directory.0.join("guides")).unwrap_or_default();
    assert!(!guide.contains(private));
    assert_eq!(work.owner.tasks().len(), 1);
}
