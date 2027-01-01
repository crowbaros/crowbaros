use super::super::super::{bridge_assignment, send_calls, tool_results};
use super::*;
use crowbar_protocol::lever::HANDOFF_TITLE;

fn handoffs(origin: &Machine, owner: &Machine, pair: &FleetPair, address: SocketAddr) -> FleetRequest {
    FleetRequest::Handoffs {
        parent: origin.thread.clone(),
        thread: owner.thread.clone(),
        destination: FleetDestination {
            pair: pair.clone(),
            address,
        },
    }
}

pub(super) fn open(origin: &Machine, owner: &Machine, pair: &FleetPair, address: SocketAddr) -> UnixStream {
    let mut route = handshake(&origin.lever.person);
    let FleetReply::Received {
        destination,
        response: FleetReport::Task(report),
    } = request(&mut route, handoffs(origin, owner, pair, address))
    else {
        panic!("expected the verified destination")
    };
    assert_eq!(
        destination,
        FleetDestination {
            pair: pair.clone(),
            address
        }
    );
    assert!(matches!(*report, FleetTaskReport::Targets { thread, .. } if thread == owner.thread));
    write(&mut route, FleetRequest::Wait {});
    route
}

fn relayed(origin: &Machine, owner: &Machine, pair: &FleetPair, address: SocketAddr) -> (UnixStream, TcpListener) {
    let proxy = TcpListener::bind(loopback()).unwrap();
    let mut control = handshake(&origin.lever.person);
    write(&mut control, handoffs(origin, owner, pair, proxy.local_addr().unwrap()));
    relay(&proxy, address, true);
    assert!(matches!(read(&mut control), Ok(FleetReply::Received { .. })));
    write(&mut control, FleetRequest::Wait {});
    (control, proxy)
}

pub(super) fn approve(origin: &mut Machine, owner: &Machine, pair: &FleetPair, brief: &str) -> (u64, Value) {
    let offer = origin.offer(owner, pair);
    let (turn, card) = origin.propose(json!([give(&offer, brief)]));
    (turn, origin.respond(turn, &card, "once"))
}

fn give(offer: &str, brief: &str) -> Value {
    let mut task = bridge_assignment("review", brief);
    task["arguments"]["paired"] = json!(offer);
    task
}

fn targets() -> Value {
    json!({"name":"delegate_targets", "arguments":{}})
}

impl Machine {
    fn ask_agent(&mut self, calls: Value) -> Value {
        let turn = send_calls(&self.directory.0, &mut self.person, &self.thread, calls);
        tool_results(&mut self.person, &self.thread, turn)["replies"].take()
    }

    fn without_review(&mut self, calls: Value) -> Value {
        send_calls(&self.directory.0, &mut self.person, &self.thread, calls);
        let mut answer = String::new();
        let event = read_until(&mut self.person, |frame| {
            if frame["event"] == "text" {
                answer.push_str(frame["text"].as_str().unwrap());
            }
            frame["event"] == "request" && frame["state"] == "waiting"
                || matches!(frame["event"].as_str(), Some("failed" | "done"))
        });
        assert_eq!(event["event"], "done", "{event}");
        serde_json::from_str::<Value>(&answer).unwrap()["replies"].take()
    }

    fn offer(&mut self, owner: &Machine, pair: &FleetPair) -> String {
        let reply = self.ask_agent(json!([targets()]));
        let offers = reply[0]["paired"].as_array().unwrap_or_else(|| panic!("{reply}"));
        assert_eq!(offers.len(), 1);
        let choice = &offers[0];
        assert_eq!(choice["machine"]["id"], pair.peer.id.0);
        assert_eq!(choice["thread"], owner.thread);
        assert_eq!(choice["targets"][0]["instance"], "fixture");
        assert!(
            choice["targets"][0]["access"]
                .as_array()
                .unwrap()
                .contains(&json!("commands"))
        );
        let offered = choice.to_string();
        for private in [pair.pairing.as_str(), "address", "Private parent", "/tmp"] {
            assert!(!offered.contains(private), "{offered}");
        }
        choice["offer"].as_str().unwrap().into()
    }

    fn propose(&mut self, calls: Value) -> (u64, Value) {
        let turn = send_calls(&self.directory.0, &mut self.person, &self.thread, calls);
        (turn, self.handoff_card())
    }

    fn handoff_card(&mut self) -> Value {
        let card = read_until(&mut self.person, |v| {
            v["event"] == "request" && v["state"] == "waiting" || matches!(v["event"].as_str(), Some("failed" | "done"))
        });
        assert_eq!(card["state"], "waiting", "{card}");
        assert_eq!(card["title"], HANDOFF_TITLE, "{card}");
        assert!(card.to_string().contains("Allow once"), "{card}");
        assert!(!card.to_string().contains("Allow for this thread"));
        card
    }

    fn answer_card(&self, card: &Value, choice: &str) {
        let mut person = handshake(&self.lever.person);
        let answer = json!({"op":"answer","thread":self.thread,"request":card["request"],"answer":choice});
        let reply = call(&mut person, answer);
        assert_eq!(reply["reply"], "ok", "{reply}");
    }

    fn respond(&mut self, turn: u64, card: &Value, choice: &str) -> Value {
        self.answer_card(card, choice);
        tool_results(&mut self.person, &self.thread, turn)["replies"].take()
    }

    fn withdrawn(&mut self, turn: u64, card: &Value) {
        let result = tool_results(&mut self.person, &self.thread, turn);
        assert!(result["replies"][0]["error"].is_string(), "{result}");
        let answer = json!({"op":"answer","thread":self.thread,"request":card["request"],"answer":"once"});
        assert_eq!(call(&mut self.person, answer)["reply"], "error");
    }
}

#[test]
fn readable_script_and_emoji_survive_a_handoff_review() {
    let mut origin = Machine::new();
    let owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let text = "ที่ हिन्दी ⚠️";
    let mut proposal = give(&offer, text);
    proposal["arguments"]["purpose"] = json!(text);
    proposal["arguments"]["assignments"][0]["done_when"] = json!(text);
    let (turn, card) = origin.propose(json!([proposal]));
    origin.respond(turn, &card, "no");
    let detail = card["detail"].as_str().unwrap();
    assert_eq!(detail.matches(text).count(), 3, "{detail}");
}

#[test]
fn a_brief_cannot_disguise_sent_text_as_a_local_group_purpose() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let mut local = give(&offer, "Review");
    local["arguments"]["purpose"] = json!("Draft");
    let (turn, kept) = origin.propose(json!([local]));
    origin.respond(turn, &kept, "no");
    let sent = give(&offer, "Review\n\nGroup on this machine\nDraft");
    let (turn, shared) = origin.propose(json!([sent]));
    origin.respond(turn, &shared, "no");
    assert!(owner.tasks().is_empty());
    assert_ne!(kept["detail"], shared["detail"]);
}

#[test]
fn cancelling_by_task_id_suppresses_a_finished_handoffs_pending_report() {
    let mut origin = Machine::new();
    let owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let mut another = give(&offer, "wait");
    another["arguments"]["key"] = json!("another");
    let cancel = json!({"name":"cancel_task","arguments":{"task":"receipt"}});
    let lookup = json!({"name":"task_result","arguments":{"task":"receipt"}});
    let (turn, card) = origin.propose(json!([give(&offer, "part 1"), another, cancel, lookup]));
    origin.answer_card(&card, "once");
    let next = origin.handoff_card();
    owner.release(1);
    origin.wait_for("done", 1);
    let db = origin.db();
    let delivery = || {
        db.query_row("SELECT delivery FROM task_groups", [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    assert_eq!(delivery(), "ready");
    let replies = origin.respond(turn, &next, "no");
    assert_eq!(replies[2]["reply"], "ok", "{}", replies[2]);
    assert_eq!(delivery(), "suppressed");
    assert_eq!(replies[3]["answer"], "Finding 1");
    assert_eq!(
        resume(&mut origin.person, &origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len() as u64,
        turn
    );
}

#[test]
fn an_undelivered_start_hides_the_offer_even_if_the_parent_closes_the_task_before_polling() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (_control, proxy) = relayed(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let work = give(&offer, "wait");
    let (turn, card) = origin.propose(json!([work, work, targets()]));
    origin.answer_card(&card, "once");
    drop(contact_at(&proxy));
    let replies = tool_results(&mut origin.person, &origin.thread, turn)["replies"].take();
    let saved = &replies[0]["tasks"][0];
    assert_eq!(saved["fleet"]["unconfirmed"], true, "{replies}");
    assert_eq!(replies[0], replies[1], "{replies}");
    assert!(replies[2].get("paired").is_none(), "{replies}");
    let task = saved["task"].as_str().unwrap();
    let mut watcher = handshake(&origin.lever.person);
    resume(&mut watcher, &origin.thread);
    assert_eq!(lifecycle::close(&mut origin, task)["result"], "closed-task");
    let closed = groups::report(&mut watcher, &origin.thread, turn);
    assert_eq!(closed[0]["fleet"]["state"], "outcome-unknown");
    let blocked = origin.without_review(json!([targets(), give(&offer, "part 1")]));
    assert!(blocked[0].get("paired").is_none(), "{blocked}");
    assert!(blocked[1]["error"].is_string(), "{blocked}");
    assert_eq!(origin.tasks().len(), 1);
    assert!(owner.tasks().is_empty());
}

#[test]
fn an_invalid_assignment_listener_closes_the_offer_on_the_first_start() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (mut control, proxy) = relayed(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (_questions, other) = route(&owner.lever, &pair.reversed(), &owner.thread);
    let (turn, card) = origin.propose(json!([give(&offer, "wait"), targets()]));
    origin.answer_card(&card, "once");
    relay(&proxy, other.address, true);
    let replies = tool_results(&mut origin.person, &origin.thread, turn)["replies"].take();
    assert_eq!(replies[0]["tasks"][0]["fleet"]["unconfirmed"], true, "{replies}");
    assert!(replies[1].get("paired").is_none(), "{replies}");
    assert!(read(&mut control).unwrap_err().contains("assignment route"));
    assert!(owner.tasks().is_empty());
}

#[test]
fn a_failed_sync_can_pause_only_the_handoff_route_it_contacted() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (_control, proxy) = relayed(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "wait")]));
    origin.answer_card(&card, "once");
    relay(&proxy, address, true);
    let saved = tool_results(&mut origin.person, &origin.thread, turn);
    let task = saved["replies"][0]["tasks"][0]["task"].as_str().unwrap();
    lifecycle::miss_contact(&mut origin, task);
    assert_eq!(origin.offer(&owner, &pair), offer);
    let route = proxy.local_addr().unwrap();
    drop(proxy);
    rejected(&mut origin.person, sync(&origin.thread, task, route, false));
    let choices = origin.ask_agent(json!([targets()]));
    assert!(choices[0].get("paired").is_none(), "{choices}");
    assert_eq!(owner.tasks().len(), 1);
}

#[test]
fn a_full_destination_withdraws_its_offer_even_from_an_open_review_until_a_place_returns() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let mut another = give(&offer, "part 1");
    another["arguments"]["key"] = json!("another");
    let (turn, card) = origin.propose(json!([give(&offer, "wait"), another, targets()]));
    origin.answer_card(&card, "once");
    let next = origin.handoff_card();
    let back = pair.reversed();
    let (_, waiting) = owner.start_group(
        "waiting",
        vec![member(&back, &origin, "part 2"), member(&back, &origin, "wait")],
    );
    let mut watcher = handshake(&origin.lever.person);
    let tasks = call(&mut watcher, json!({"op":"tasks","thread":origin.thread}));
    let task = tasks["tasks"][0]["id"].as_str().unwrap();
    let full = receipt(request(&mut watcher, sync(&origin.thread, task, address, false)));
    let capacity = full.limits.capacity.unwrap();
    assert_eq!(capacity.active, 3);
    assert_eq!(capacity.available, 0);
    let replies = origin.respond(turn, &next, "once");
    let reason = replies[1]["error"].as_str().unwrap();
    assert!(
        reason.contains("no free places") && reason.contains("Nothing was sent"),
        "{reason}"
    );
    assert!(replies[2].get("paired").is_none(), "{replies}");
    assert_eq!(origin.tasks().len(), 1);
    assert_eq!(owner.tasks().len(), 3);
    let denied = origin.without_review(json!([give(&offer, "part 1")]));
    assert!(denied[0]["error"].is_string(), "{denied}");
    assert_eq!(owner.status(&waiting[0], loopback(), true).state, State::Stopped);
    let ready = origin.status(task, address, false);
    assert_eq!(ready.limits.capacity.unwrap().available, 1);
    assert_eq!(origin.offer(&owner, &pair), offer);
}

#[test]
fn a_full_project_pauses_handoffs_even_when_the_destination_thread_has_room() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let folder = owner.directory.0.join("lever-home/Book");
    let project = projects::project(&owner.lever, &folder, None);
    let send = json!({"op":"send","project":project,"cwd":folder,"instance":"fixture","text":"Read the draft"});
    let sent = call(&mut owner.person, send);
    assert_eq!(sent["reply"], "sent", "{sent}");
    owner.thread = sent["thread"].as_str().unwrap().to_owned();
    turn_events(&mut owner.person, &owner.thread, 1);
    let models = json!({"op":"models","instance":"fixture","cwd":folder});
    assert_eq!(call(&mut owner.person, models)["reply"], "models");
    let one = json!({"per_project":1});
    let limit = json!({"op":"set-delegation","expected":{},"delegation":one});
    assert_eq!(call(&mut owner.person, limit)["reply"], "ok");
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "part 1"), targets()]));
    let replies = origin.respond(turn, &card, "once");
    let task = replies[0]["tasks"][0]["task"].as_str().unwrap();
    wait_until("the read-only child to start in the project", || {
        owner.directory.0.join("ready-1").exists()
    });
    let full = origin.status(task, address, false);
    assert_eq!(full.state, State::Working, "{full:?}");
    let capacity = full.limits.capacity.unwrap();
    assert_eq!(capacity.available, 2);
    assert_eq!(capacity.project.unwrap().available(), 0);
    assert!(replies[1].get("paired").is_none(), "{replies}");
    let denied = origin.without_review(json!([give(&offer, "wait")]));
    assert!(denied[0]["error"].is_string(), "{denied}");
    assert_eq!(owner.tasks().len(), 1);
    let raised = json!({"op":"set-delegation","expected":one,"delegation":{"per_project":2}});
    assert_eq!(call(&mut owner.person, raised)["reply"], "ok");
    let ready = origin.status(task, address, false);
    assert_eq!(ready.state, State::Working, "{ready:?}");
    assert_eq!(ready.limits.capacity.unwrap().project.unwrap().available(), 1);
    assert_eq!(origin.offer(&owner, &pair), offer);
}

#[test]
fn a_reconnected_owner_without_capacity_cannot_restore_an_unknown_tasks_offer() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (_control, proxy) = relayed(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let reverse = pair.reversed();
    let (_back, returning) = origin.route(&reverse);
    let _outbound = open(&owner, &origin, &reverse, returning);
    let other = owner.offer(&origin, &reverse);
    let (turn, card) = origin.propose(json!([give(&offer, "wait")]));
    origin.answer_card(&card, "once");
    drop(contact_at(&proxy));
    let saved = tool_results(&mut origin.person, &origin.thread, turn);
    assert_eq!(saved["replies"][0]["tasks"][0]["fleet"]["unconfirmed"], true, "{saved}");
    drop(contact_at(&proxy));
    let settings = json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["fixture"]}});
    assert_eq!(call(&mut owner.person, settings)["reply"], "ok");
    assert_eq!(owner.offer(&origin, &reverse), other);
    let status = contact_at(&proxy);
    let choices = origin.ask_agent(json!([targets()]));
    assert!(choices[0].get("paired").is_none(), "{choices}");
    forward(status, address, true);
    let choices = origin.ask_agent(json!([targets()]));
    assert!(choices[0].get("paired").is_none(), "{choices}");
    let blocked = origin.without_review(json!([give(&offer, "part 1")]));
    assert!(blocked[0]["error"].is_string(), "{blocked}");
    assert_eq!(origin.tasks().len(), 1);
    assert!(owner.tasks().is_empty());
}

fn sibling_after_missing_start(stop: bool) {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (_control, proxy) = relayed(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let mut sibling = give(&offer, "part 1");
    sibling["arguments"]["key"] = json!("sibling");
    let (turn, card) = origin.propose(json!([sibling, give(&offer, "wait")]));
    origin.answer_card(&card, "once");
    relay(&proxy, address, true);
    let next = origin.handoff_card();
    let active_check = contact_at(&proxy);
    origin.answer_card(&next, "once");
    drop(contact_at(&proxy));
    let result = tool_results(&mut origin.person, &origin.thread, turn);
    let active = &result["replies"][0]["tasks"][0];
    let missing = &result["replies"][1]["tasks"][0];
    forward(active_check, address, true);
    relay(&proxy, address, true);
    let status = contact_at(&proxy);
    assert_eq!(missing["fleet"]["unconfirmed"], true, "{result}");
    assert_eq!(active["fleet"]["state"], "working", "{result}");
    let mut watcher = handshake(&origin.lever.person);
    let expected = if stop {
        let request = json!({"op":"stop-group","thread":origin.thread,"group":result["replies"][0]["group"]});
        assert_eq!(call(&mut watcher, request)["reply"], "ok");
        "stopped"
    } else {
        owner.release(1);
        "done"
    };
    forward(status, address, true);
    wait_until("the sibling to finish on its original route", || {
        if let Ok((client, _)) = proxy.accept() {
            forward(client, address, true);
        }
        let reply = call(&mut watcher, json!({"op":"tasks","thread":origin.thread}));
        let tasks = reply["tasks"].as_array().unwrap();
        let first = tasks.iter().find(|t| t["id"] == missing["task"]).unwrap();
        let second = tasks.iter().find(|t| t["id"] == active["task"]).unwrap();
        assert_eq!(first["fleet"]["unconfirmed"], true);
        assert_eq!(second["fleet"]["unconfirmed"], false, "{}", second["fleet"]);
        second["fleet"]["state"] == expected
    });
    assert_eq!(owner.tasks().len(), 1);
    assert_eq!(owner.tasks()[0]["state"], expected);
    if !stop {
        let delivered = groups::report(&mut origin.person, &origin.thread, turn);
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0]["id"], active["task"]);
        assert_eq!(delivered[0]["answer"], "Finding 1");
    }
}

#[test]
fn an_unconfirmed_start_keeps_the_siblings_pending_stop_on_the_same_route() {
    sibling_after_missing_start(true);
}

#[test]
fn an_unconfirmed_start_keeps_the_siblings_answer_on_the_same_route() {
    sibling_after_missing_start(false);
}

#[test]
fn replay_after_losing_the_receipt_and_the_offer_finds_only_the_approved_work() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (control, proxy) = relayed(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let mut first = give(&offer, "wait");
    first["arguments"]["purpose"] = json!("Check the text");
    let mut another = give(&offer, "part 1");
    another["arguments"]["key"] = json!("another");
    let mut changed = first.clone();
    changed["arguments"]["assignments"][0]["brief"] = json!("different");
    let mut wrong = first.clone();
    wrong["arguments"]["paired"] = json!("never-offered");
    let (turn, card) = origin.propose(json!([
        first,
        another,
        first,
        changed,
        give(&offer, "wait"),
        wrong,
        another
    ]));
    origin.answer_card(&card, "once");
    let start = contact_at(&proxy);
    drop(control);
    forward(start, address, false);
    let replies = tool_results(&mut origin.person, &origin.thread, turn)["replies"].take();
    assert_eq!(replies[0]["tasks"][0]["fleet"]["unconfirmed"], true);
    assert_eq!(replies[2], replies[0]);
    for index in [1, 3, 4, 5, 6] {
        assert!(replies[index]["error"].is_string(), "{replies}");
    }
    assert_eq!(owner.tasks().len(), 1);
    assert_eq!(origin.tasks().len(), 1);
}

fn answer_during_missed_status(choice: &str) {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (_control, proxy) = relayed(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let mut another = give(&offer, "wait");
    another["arguments"]["key"] = json!("another");
    let (turn, card) = origin.propose(json!([give(&offer, "part 1"), another]));
    origin.answer_card(&card, "once");
    relay(&proxy, address, true);
    let next = origin.handoff_card();
    drop(contact_at(&proxy));
    let mut watcher = handshake(&origin.lever.person);
    wait_until("the disconnected task to be marked unconfirmed", || {
        call(&mut watcher, json!({"op":"tasks","thread":origin.thread}))["tasks"][0]["fleet"]["unconfirmed"] == true
    });
    let replies = origin.respond(turn, &next, choice);
    assert!(replies[1]["error"].is_string(), "{replies}");
    if choice == "once" {
        let message = replies[1]["error"].as_str().unwrap();
        assert!(message.contains("reach") && message.contains("again"), "{message}");
    }
    assert_eq!(origin.tasks().len(), 1);
    owner.release(1);
    owner.wait_for("done", 1);
    relay(&proxy, address, true);
    let delivered = groups::report(&mut origin.person, &origin.thread, turn);
    assert_eq!(delivered[0]["id"], replies[0]["tasks"][0]["task"]);
    assert_eq!(delivered[0]["answer"], "Finding 1");
    assert_eq!(owner.tasks().len(), 1);
    assert_eq!(origin.offer(&owner, &pair), offer);
    assert_eq!(
        std::fs::read_to_string(owner.directory.0.join("reviews")).unwrap(),
        "part 1\n"
    );
}

#[test]
fn a_missed_status_keeps_an_unrelated_card_open_and_retries_without_a_second_start() {
    answer_during_missed_status("no");
}

#[test]
fn allowing_an_open_card_while_unreachable_explains_how_to_try_again_without_saving_or_sending() {
    answer_during_missed_status("once");
}

#[test]
fn unconfirmed_parent_access_hides_paired_targets_and_refuses_a_known_offer_before_review() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let mut another = give(&offer, "part 1");
    another["arguments"]["key"] = json!("another");
    let (turn, card) = origin.propose(json!([give(&offer, "wait"), targets(), another]));
    assert_eq!(
        origin
            .db()
            .execute(
                "UPDATE threads SET access_session_id=NULL WHERE id=?1",
                [&origin.thread]
            )
            .unwrap(),
        1
    );
    origin.answer_card(&card, "no");
    let mut answer = String::new();
    let next = read_until(&mut origin.person, |frame| {
        if frame["event"] == "text" {
            answer.push_str(frame["text"].as_str().unwrap());
        }
        frame["event"] == "request" && frame["state"] == "waiting"
            || matches!(frame["event"].as_str(), Some("failed" | "done"))
    });
    let replies = if next["event"] == "request" {
        origin.respond(turn, &next, "no")
    } else {
        assert_eq!(next["event"], "done", "{next}");
        serde_json::from_str::<Value>(&answer).unwrap()["replies"].take()
    };
    assert_eq!(
        next["event"], "done",
        "found a second card after discovery returned {}",
        replies[1]
    );
    assert!(replies[1].get("paired").is_none(), "{replies}");
    assert!(replies[1]["message"].as_str().unwrap().contains("access"), "{replies}");
    assert!(replies[2]["error"].is_string());
    assert!(origin.tasks().is_empty());
    assert!(owner.tasks().is_empty());
}

#[test]
fn a_verified_offer_is_local_to_one_parent_and_cannot_carry_implicit_context_or_more_access() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let mut pending = handshake(&origin.lever.person);
    let action = handoffs(&origin, &owner, &pair, address);
    let mut wrong = action.clone();
    let FleetRequest::Handoffs { thread, .. } = &mut wrong else {
        unreachable!()
    };
    thread.push_str("-different");
    rejected(&mut pending, wrong);
    assert!(matches!(
        request(&mut pending, action.clone()),
        FleetReply::Received { .. }
    ));
    let closed = origin.ask_agent(json!([targets(), give("not-an-offer", "wait")]));
    assert!(closed[0].get("paired").is_none());
    assert!(closed[1]["error"].is_string());
    write(&mut pending, FleetRequest::Wait {});
    rejected(&mut origin.person, action);
    let offered = origin.offer(&owner, &pair);
    let mut filtered = targets();
    filtered["arguments"]["instance"] = json!("fixture");
    let mut helper = targets();
    helper["caller"] = json!("worker");
    let mut missing = give(&offered, "wait");
    missing["caller"] = json!("absent");
    let mut calls = vec![
        filtered,
        helper,
        missing,
        give(&offered, "<shared-tree>synthetic marker</shared-tree>"),
    ];
    for (field, value) in [
        ("thread", json!(owner.thread)),
        ("turn", json!(1)),
        ("messages", json!(true)),
        ("earlier_turns", json!(true)),
        ("team", json!("second-look")),
        ("address", json!(address)),
        ("paired", json!(pair)),
        ("assignments", json!([])),
        (
            "assignments",
            json!([member(&pair, &owner, "one").work, member(&pair, &owner, "two").work]),
        ),
    ] {
        let mut task = give(&offered, "wait");
        task["arguments"][field] = value;
        calls.push(task);
    }
    for (field, value) in [
        ("access", json!("parent")),
        ("access", json!(null)),
        ("instance", json!("different")),
        ("model", json!("different")),
        ("effort", json!("different")),
        ("context", json!("earlier conversation")),
        ("role", json!("reviewer")),
        ("files", json!(["report"])),
        ("workspace", json!({"type":"copy"})),
        ("continue_child", json!("other")),
        ("after", json!([1])),
        ("deadline", json!("2030-06-01T18:00:00Z")),
    ] {
        let mut task = give(&offered, "wait");
        task["arguments"]["assignments"][0][field] = value;
        calls.push(task);
    }
    let replies = origin.ask_agent(json!(calls));
    assert!(replies[0].get("paired").is_none());
    for refusal in &replies.as_array().unwrap()[1..] {
        assert!(refusal["error"].is_string(), "{refusal}");
    }
    let local = json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["fixture"]}});
    assert_eq!(call(&mut origin.person, local)["reply"], "ok");
    let remote_only = origin.ask_agent(json!([targets()]));
    assert_eq!(remote_only[0]["paired"][0]["offer"], offered, "{remote_only}");
    assert_eq!(remote_only[0]["targets"], json!([]));
    assert!(remote_only[0]["capacity"]["available"].is_number());
    let (other, n) = send(&mut origin.person, None, "A separate thread");
    turn_events(&mut origin.person, &other, n);
    let turn = send_calls(
        &origin.directory.0,
        &mut origin.person,
        &other,
        json!([targets(), give(&offered, "wait")]),
    );
    let replies = tool_results(&mut origin.person, &other, turn);
    assert!(replies["replies"][0].get("paired").is_none(), "{replies}");
    assert!(replies["replies"][1]["error"].is_string());
    assert!(owner.tasks().is_empty());
    assert!(origin.tasks().is_empty());
}

#[test]
fn a_paired_offer_cannot_silently_replace_a_local_role_or_team_on_the_same_model() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let catalog = origin.ask_agent(json!([targets()]));
    let offer = catalog[0]["paired"][0]["offer"].as_str().unwrap();
    let saved = &catalog[0]["saved"];
    assert!(
        saved["roles"]["fixture"]
            .as_array()
            .unwrap()
            .iter()
            .any(|role| role["name"] == "reviewer")
    );
    assert!(
        saved["teams"]
            .as_array()
            .unwrap()
            .iter()
            .any(|team| team["name"] == "second-look")
    );
    let pick = |role: &str| {
        json!({
            "role":role,"access":"commands","target":{"instance":"fixture","model":"fixture","effort":"high"}
        })
    };
    for (choice, requested) in [
        (json!({"members":[pick("reviewer")]}), "Requested: Role reviewer"),
        (
            json!({"team":"second-look","members":[pick("researcher"),pick("reviewer")]}),
            "Requested: Team second-look",
        ),
    ] {
        let calls = json!([give(offer, "Check the citations.")]);
        std::fs::write(origin.directory.0.join("tool-calls"), calls.to_string()).unwrap();
        let send = json!({"op":"send","thread":origin.thread,"text":"Use the review tools",
            "delegate":{"kind":"saved","choice":choice}});
        let sent = call(&mut origin.person, send);
        assert_eq!(sent["reply"], "sent", "{sent}");
        let card = origin.handoff_card();
        let detail = card["detail"].as_str().unwrap();
        assert!(
            detail.contains(requested) && detail.contains("Check the citations."),
            "{detail}"
        );
        let replies = origin.respond(sent["turn"].as_u64().unwrap(), &card, "no");
        assert!(replies[0]["error"].is_string(), "{replies}");
        assert!(origin.tasks().is_empty());
        assert!(owner.tasks().is_empty());
    }
    let mut local = bridge_assignment("local", "Review the figures.");
    local["arguments"]["assignments"][0]["role"] = json!("reviewer");
    let reply = origin.ask_agent(json!([local]));
    let task = &reply[0]["tasks"][0];
    assert!(task["child"].is_string() && task.get("fleet").is_none(), "{reply}");
    assert_eq!(origin.tasks()[0]["role"]["name"], "reviewer");
    assert!(owner.tasks().is_empty());
}

#[test]
fn group_pause_holds_a_handoff_report_while_the_assigned_machine_finishes() {
    let mut origin = Machine::new();
    let owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "part 1")]));
    let sent = origin.respond(turn, &card, "once");
    let task = &sent[0]["tasks"][0];
    assert_eq!(task["fleet"]["state"], "working", "{sent}");
    let mut person = handshake(&origin.lever.person);
    let thread = origin.thread.clone();
    let control = |op: &str| json!({"op":op,"thread":thread,"group":sent[0]["group"]});
    assert_eq!(call(&mut person, control("pause-group"))["reply"], "ok");
    assert_eq!(origin.tasks()[0]["pause"]["state"], "unsupported");
    owner.release(1);
    origin.wait_for("done", 1);
    assert_eq!(origin.tasks()[0]["pause"]["state"], "paused");
    assert_eq!(
        resume(&mut person, &origin.thread)["turns"].as_array().unwrap().len() as u64,
        turn
    );
    assert_eq!(call(&mut person, control("resume-group"))["reply"], "ok");
    let delivered = groups::report(&mut origin.person, &origin.thread, turn);
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0]["id"], task["task"]);
    assert_eq!(delivered[0]["answer"], "Finding 1");
}

#[test]
fn a_handoff_needs_local_review_even_with_full_access_and_returns_one_attributed_answer() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (_decisions, check) = route(&origin.lever, &pair, &origin.thread);
    let _handoffs = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let mut first = give(&offer, "Private review");
    first["arguments"]["assignments"][0]["purpose"] = json!("Review the draft");
    first["arguments"]["assignments"][0]["done_when"] = json!("Identify the missing section.");
    first["arguments"]["assignments"][0]["stop_when"] = json!("The revision differs.");
    let (turn, card) = origin.propose(json!([first]));
    for expected in [
        pair.peer.name.as_str(),
        pair.peer.id.0.as_str(),
        &origin.thread,
        &owner.thread,
        "fixture",
        "high",
        "Private review",
        "Review the draft",
        "Identify the missing section.",
        "The revision differs.",
    ] {
        assert!(card.to_string().contains(expected), "{card}");
    }
    assert_eq!(
        report(&owner.lever, &check, FleetCall::Pending {}),
        FleetReport::LocalOnly {}
    );
    let mut phone = handshake(&origin.lever.person);
    let status = call(&mut phone, json!({"op":"remote-status"}));
    assert_eq!(status["desktop"], json!([origin.thread]));
    assert_eq!(status["prompts"], json!({}));
    assert!(!status.to_string().contains("Private review"));
    assert!(!card.to_string().contains(&pair.pairing));
    assert!(owner.tasks().is_empty());
    let declined = origin.respond(turn, &card, "no");
    assert!(declined[0]["error"].is_string());
    assert!(origin.tasks().is_empty());
    assert!(owner.tasks().is_empty());
    let mut task = give(&offer, "part 1");
    task["arguments"]["purpose"] = json!("Draft review on the parent");
    let (turn, card) = origin.propose(json!([task, task, give(&offer, "different")]));
    assert!(card.to_string().contains("Draft review on the parent"));
    let replies = origin.respond(turn, &card, "once");
    assert_eq!(replies[0]["reply"], "delegated", "{replies}");
    assert_eq!(replies[0], replies[1]);
    assert!(replies[2]["error"].is_string());
    let member = &replies[0]["tasks"][0];
    let task = member["task"].as_str().unwrap();
    assert_eq!(member["access"], "commands");
    assert_eq!(member["fleet"]["machine"]["id"], pair.peer.id.0);
    assert_eq!(member["fleet"]["thread"], owner.thread);
    assert_eq!(member["fleet"]["handoff"], true);
    assert_eq!(member["fleet"]["state"], "working");
    assert!(member.get("child").is_none());
    let child = member["fleet"]["child"]["thread"].as_str().unwrap();
    wait_until("one remote read-only child", || {
        owner.directory.0.join("ready-1").exists()
    });
    let record = resume(&mut owner.person, child);
    assert_eq!(record["mode"], "read-only+never");
    assert_eq!(record["parent"]["fleet"]["machine"]["id"], pair.local.id.0);
    assert_eq!(record["parent"]["fleet"]["task"], task);
    assert_eq!(record["turns"][0]["message"], "part 1");
    assert!(!record.to_string().contains("Private parent question"));
    assert!(!record.to_string().contains("Draft review on the parent"));
    assert!(!origin.directory.0.join("reviews").exists());
    assert_eq!(owner.tasks().len(), 1);
    owner.release(1);
    let delivered = groups::report(&mut origin.person, &origin.thread, turn);
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0]["fleet"]["child"]["thread"], child);
    assert_eq!(delivered[0]["fleet"]["machine"]["id"], pair.peer.id.0);
    assert_eq!(delivered[0]["id"], task);
    assert_eq!(delivered[0]["answer"], "Finding 1");
    assert_eq!(origin.status(task, address, false).state, State::Done);
    let found = origin.ask_agent(json!([{"name":"task_result","arguments":{"task":task}}]));
    assert_eq!(found[0]["answer"], "Finding 1", "{found}");
    assert!(!found.to_string().contains(&pair.pairing));
    assert_eq!(origin.tasks().len(), 1);
    assert_eq!(
        std::fs::read_to_string(owner.directory.0.join("reviews")).unwrap(),
        "part 1\n"
    );
}

#[test]
fn closing_the_persons_route_or_removing_the_pair_invalidates_an_open_approval() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let offered = open(&origin, &owner, &pair, address);
    let first = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&first, "wait")]));
    drop(offered);
    origin.withdrawn(turn, &card);
    let mut reopened = open(&origin, &owner, &pair, address);
    let next = origin.offer(&owner, &pair);
    assert_ne!(first, next);
    let (turn, card) = origin.propose(json!([give(&next, "wait")]));
    revoke(&origin.lever, &pair);
    assert!(read(&mut reopened).is_err());
    origin.withdrawn(turn, &card);
    assert!(origin.tasks().is_empty());
    assert!(owner.tasks().is_empty());
    assert!(origin.ask_agent(json!([targets()]))[0].get("paired").is_none());
}

#[test]
fn stopping_the_parent_withdraws_its_card_and_a_late_allow_cannot_send_work() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "wait")]));
    let mut person = handshake(&origin.lever.person);
    let mut answer = json!({"op":"answer","thread":origin.thread,"request":card["request"],"answer":"always"});
    assert_eq!(call(&mut person, answer.clone())["reply"], "error");
    let stop = json!({"op":"stop","thread":origin.thread});
    assert_eq!(call(&mut person, stop)["reply"], "ok");
    answer["answer"] = json!("once");
    assert_eq!(call(&mut person, answer)["reply"], "error");
    turn_events(&mut origin.person, &origin.thread, turn);
    assert!(origin.tasks().is_empty());
    assert!(owner.tasks().is_empty());
    assert!(!owner.directory.0.join("reviews").exists());
}

#[test]
fn the_selected_machine_gets_the_work_and_the_parents_stop_even_if_its_namesake_is_revoked() {
    let mut origin = Machine::new();
    let mut other = Machine::new();
    let mut owner = Machine::new();
    let first = pair_machines(&origin.lever, &other.lever);
    let second = pair_machines(&origin.lever, &owner.lever);
    assert_eq!(first.peer.name, second.peer.name);
    assert_ne!(first.peer.id, second.peer.id);
    let (_one, a) = other.route(&first);
    let (_two, b) = owner.route(&second);
    let mut discarded = open(&origin, &other, &first, a);
    let _active = open(&origin, &owner, &second, b);
    let reply = origin.ask_agent(json!([targets()]));
    let offered = reply[0]["paired"].as_array().unwrap();
    assert_eq!(offered.len(), 2);
    let offer = offered
        .iter()
        .find(|entry| entry["machine"]["id"] == second.peer.id.0)
        .unwrap();
    let (turn, card) = origin.propose(json!([give(offer["offer"].as_str().unwrap(), "wait")]));
    assert!(card.to_string().contains(&second.peer.id.0));
    assert!(!card.to_string().contains(&first.peer.id.0));
    revoke(&origin.lever, &first);
    assert!(read(&mut discarded).is_err());
    let replies = origin.respond(turn, &card, "once");
    let fleet = &replies[0]["tasks"][0]["fleet"];
    assert_eq!(fleet["machine"]["id"], second.peer.id.0, "{replies}");
    assert_eq!(fleet["child"], owner.tasks()[0]["child"]);
    let stop = json!({"op":"stop","thread":origin.thread});
    assert_eq!(call(&mut origin.person, stop)["reply"], "ok");
    owner.wait_for("stopped", 1);
    origin.wait_for("stopped", 1);
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "stopped");
    assert!(other.tasks().is_empty());
    assert!(!other.directory.0.join("reviews").exists());
}

#[test]
fn losing_the_destination_pairing_stops_advertising_the_unreachable_offer() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (mut accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "wait")]));
    let reply = origin.respond(turn, &card, "once");
    assert_eq!(reply[0]["tasks"][0]["fleet"]["state"], "working");
    revoke(&owner.lever, &pair.reversed());
    assert!(read(&mut accepted).is_err());
    wait_until("the next status check to miss the owner", || {
        origin.tasks()[0]["fleet"]["unconfirmed"] == true
    });
    let choices = origin.ask_agent(json!([targets()]));
    assert!(choices[0].get("paired").is_none(), "{choices}");
    let blocked = origin.without_review(json!([give(&offer, "part 1")]));
    assert!(blocked[0]["error"].is_string(), "{blocked}");
    assert_eq!(origin.tasks().len(), 1);
    assert_eq!(owner.tasks().len(), 1);
}

#[test]
fn a_new_pairing_with_the_same_machine_cannot_take_over_an_accepted_handoff() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let mut control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "wait")]));
    let replies = origin.respond(turn, &card, "once");
    let task = replies[0]["tasks"][0]["task"].as_str().unwrap();
    let child = &replies[0]["tasks"][0]["fleet"]["child"];
    assert_eq!(owner.tasks()[0]["child"], *child);
    revoke(&origin.lever, &pair);
    assert!(read(&mut control).is_err());
    assert_eq!(origin.tasks()[0]["fleet"]["unconfirmed"], true);
    revoke(&owner.lever, &pair.reversed());
    let renewed = pair_machines(&origin.lever, &owner.lever);
    assert_eq!(renewed.peer, pair.peer);
    assert_ne!(renewed.pairing, pair.pairing);
    let (_accepted, address) = owner.route(&renewed);
    let _control = open(&origin, &owner, &renewed, address);
    let fresh = origin.offer(&owner, &renewed);
    assert_ne!(fresh, offer);
    assert!(origin.ask_agent(json!([give(&offer, "wait")]))[0]["error"].is_string());
    let group = &replies[0]["group"];
    let pending = lifecycle::cancel(&mut origin, json!({"group":group}));
    assert_eq!(pending["reply"], "ok", "{pending}");
    rejected(&mut origin.person, sync(&origin.thread, task, address, false));
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "stopping");
    assert_eq!(lifecycle::close(&mut origin, task)["result"], "closed-task");
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "outcome-unknown");
    let owned = owner.tasks();
    assert_eq!(owned.len(), 1);
    assert_eq!(owned[0]["child"], *child);
    assert_eq!(owned[0]["state"], "working");
}

#[test]
fn both_machines_recheck_delegation_after_the_card_opens() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _offered = open(&origin, &owner, &pair, address);
    let offered = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offered, "wait")]));
    let rules = json!([{"folder":"/tmp","allowed":[]}]);
    let mut person = handshake(&origin.lever.person);
    let restrict = json!({"op":"set-project-delegation","expected":[],"projects":rules});
    assert_eq!(call(&mut person, restrict)["reply"], "ok");
    let denied = origin.respond(turn, &card, "once");
    assert!(denied[0]["error"].is_string(), "{denied}");
    assert!(origin.tasks().is_empty());
    assert!(owner.tasks().is_empty());
    assert!(origin.ask_agent(json!([targets()]))[0].get("paired").is_none());
    let blocked = origin.without_review(json!([give(&offered, "part 1")]));
    assert!(
        blocked[0]["error"].as_str().unwrap().contains("local harnesses"),
        "{blocked}"
    );
    assert!(origin.tasks().is_empty());
    assert!(owner.tasks().is_empty());
    let unrelated = json!([{"folder":origin.directory.0,"allowed":[]}]);
    let restore = json!({"op":"set-project-delegation","expected":rules,"projects":unrelated});
    assert_eq!(call(&mut person, restore)["reply"], "ok");
    let work = give(&offered, "wait");
    let (turn, card) = origin.propose(json!([work, work, bridge_assignment("local", "wait")]));
    let disabled = json!({"disabled":["fixture"]});
    let settings = json!({"op":"set-delegation","expected":{},"delegation":disabled});
    assert_eq!(call(&mut owner.person, settings)["reply"], "ok");
    origin.answer_card(&card, "once");
    let local = read_until(&mut origin.person, |frame| {
        frame["event"] == "request" && frame["state"] == "waiting"
            || matches!(frame["event"].as_str(), Some("failed" | "done"))
    });
    assert_eq!(local["title"], crowbar_protocol::lever::give_work_title(1), "{local}");
    assert!(local["detail"].as_str().unwrap().contains(&pair.peer.name), "{local}");
    let denied = origin.respond(turn, &local, "no");
    assert_eq!(denied[1], denied[0], "{denied}");
    assert!(denied[2]["error"].is_string(), "{denied}");
    let task = &denied[0]["tasks"][0];
    assert_eq!(task["fleet"]["state"], "refused", "{denied}");
    assert!(task["fleet"].get("child").is_none());
    assert!(owner.tasks().is_empty());
    let delivered = groups::report(&mut origin.person, &origin.thread, turn);
    assert_eq!(delivered[0]["fleet"]["state"], "refused");
    assert_eq!(delivered[0]["person_chose_target"], true);
    assert_eq!(delivered[0]["id"], task["task"]);
    let settings = json!({"op":"set-delegation","expected":disabled,"delegation":{}});
    assert_eq!(call(&mut owner.person, settings)["reply"], "ok");
    assert_eq!(
        origin.status(task["task"].as_str().unwrap(), address, false).state,
        State::Refused
    );
    assert!(!owner.directory.0.join("reviews").exists());
    assert!(!origin.directory.0.join("reviews").exists());
}

#[test]
fn a_saved_stop_reaches_only_the_bound_child_after_the_parent_restarts_and_reconnects() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (accepted, address) = owner.route(&pair);
    let control = open(&origin, &owner, &pair, address);
    let (turn, receipt) = approve(&mut origin, &owner, &pair, "wait");
    let task = &receipt[0]["tasks"][0];
    assert_eq!(task["fleet"]["state"], "working", "{receipt}");
    let id = &task["task"];
    let child = &task["fleet"]["child"]["thread"];
    wait_until("a read-only delegate", || owner.directory.0.join("reviews").exists());
    drop(control);
    drop(accepted);
    wait_until("an unconfirmed handoff", || {
        origin.tasks()[0]["fleet"]["unconfirmed"] == true
    });
    let stopped = lifecycle::cancel(&mut origin, json!({"task":id}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    assert!(stopped["message"].as_str().unwrap().contains("pending"));
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "stopping");
    assert_eq!(owner.tasks()[0]["state"], "working");
    origin.restart();
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    owner.wait_for("stopped", 1);
    origin.wait_for("stopped", 1);
    assert_eq!(origin.tasks()[0]["fleet"]["child"]["thread"], *child);
    assert_eq!(owner.tasks().len(), 1);
    assert_eq!(
        std::fs::read_to_string(owner.directory.0.join("reviews")).unwrap(),
        "wait\n"
    );
    assert_eq!(
        resume(&mut origin.person, &origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len() as u64,
        turn + 1
    );
}

#[test]
fn a_question_never_enters_the_agent_receipt_and_only_a_person_can_answer_it() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "Review questions")]));
    let replies = origin.respond(turn, &card, "once");
    let id = replies[0]["tasks"][0]["task"].as_str().unwrap();
    wait_until("a decision on the destination", || {
        origin.tasks()[0]["fleet"]["state"] == "question"
    });
    let snapshot = origin.tasks();
    for private in [
        "Which draft?",
        "Which section?",
        "One detail.",
        "ticket",
        pair.pairing.as_str(),
    ] {
        assert!(!replies.to_string().contains(private));
        assert!(!snapshot[0].to_string().contains(private));
    }
    let mut person = handshake(&origin.lever.person);
    let question = receipt(request(
        &mut person,
        FleetRequest::TaskQuestion {
            thread: origin.thread.clone(),
            task: id.into(),
            address,
        },
    ));
    assert_eq!(question.state, State::Question);
    let response = decide(&question, address);
    assert!(receipt(request(&mut person, response.clone())).answered.is_some());
    rejected(&mut person, response);
    let report = groups::report(&mut origin.person, &origin.thread, turn);
    assert!(report[0]["answer"].as_str().unwrap().ends_with("Reviewed."));
    assert_eq!(owner.tasks().len(), 1);
}

#[test]
fn a_lost_start_receipt_reconnects_to_the_existing_child_without_a_second_brief() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (control, proxy) = relayed(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "part 1")]));
    let mut person = handshake(&origin.lever.person);
    let yes = json!({"op":"answer","thread":origin.thread,"request":card["request"],"answer":"once"});
    assert_eq!(call(&mut person, yes)["reply"], "ok");
    relay(&proxy, address, false);
    let result = tool_results(&mut origin.person, &origin.thread, turn);
    let saved = &result["replies"][0];
    assert_eq!(saved["tasks"][0]["fleet"]["unconfirmed"], true, "{saved}");
    assert!(saved["message"].as_str().unwrap().contains("unconfirmed"));
    assert!(saved["tasks"][0]["fleet"].get("child").is_none());
    drop(control);
    drop(proxy);
    wait_until("the first brief", || owner.directory.0.join("ready-1").exists());
    let original = owner.tasks()[0]["child"].clone();
    let _back = open(&origin, &owner, &pair, address);
    wait_until("the existing child on the new route", || {
        call(&mut person, json!({"op":"tasks","thread":origin.thread}))["tasks"][0]["fleet"]["child"] == original
    });
    owner.release(1);
    let delivered = groups::report(&mut origin.person, &origin.thread, turn);
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0]["id"], saved["tasks"][0]["task"]);
    assert_eq!(delivered[0]["answer"], "Finding 1");
    assert_eq!(owner.tasks().len(), 1);
    assert_eq!(
        std::fs::read_to_string(owner.directory.0.join("reviews")).unwrap(),
        "part 1\n"
    );
}

#[test]
fn reopening_after_an_undelivered_start_checks_status_and_only_an_explicit_sync_sends_the_brief() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (route, proxy) = relayed(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "part 1")]));
    drop(proxy);
    let replies = origin.respond(turn, &card, "once");
    let saved = &replies[0]["tasks"][0];
    assert_eq!(saved["fleet"]["unconfirmed"], true, "{replies}");
    let advice = replies[0]["message"].as_str().unwrap();
    assert!(advice.contains("fleet sync can send the brief"), "{advice}");
    drop(route);
    let (_back, proxy) = relayed(&origin, &owner, &pair, address);
    relay(&proxy, address, true);
    assert!(owner.tasks().is_empty());
    assert!(!owner.directory.0.join("reviews").exists());
    assert_eq!(origin.tasks()[0]["fleet"]["unconfirmed"], true);
    let task = saved["task"].as_str().unwrap();
    let started = origin.status(task, address, false);
    assert_eq!(started.state, State::Working);
    wait_until("the explicit retry", || owner.directory.0.join("ready-1").exists());
    owner.release(1);
    owner.wait_for("done", 1);
    relay(&proxy, address, true);
    let delivered = groups::report(&mut origin.person, &origin.thread, turn);
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0]["id"], task);
    assert_eq!(delivered[0]["answer"], "Finding 1");
    assert_eq!(owner.tasks().len(), 1);
}

#[test]
fn independence_keeps_the_assigned_answer_available_but_removes_the_parents_stop() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "part 1")]));
    let reply = origin.respond(turn, &card, "once");
    let task = &reply[0]["tasks"][0]["task"];
    wait_until("the delegate to be running", || {
        owner.directory.0.join("ready-1").exists()
    });
    let home = &owner.tasks()[0];
    let promotion = json!({"op":"promote","thread":home["child"]["thread"],"task":home["id"]});
    assert_eq!(call(&mut owner.person, promotion)["reply"], "ok");
    wait_until("the owner to confirm independence", || {
        origin.tasks()[0]["fleet"]["independent"] == true
    });
    let report = activity(&mut origin, json!({"action":"read"}));
    assert!(report["threads"][0].get("paired").is_none(), "{report}");
    drop(control);
    let _again = open(&origin, &owner, &pair, address);
    let refused = lifecycle::cancel(&mut origin, json!({"task":task}));
    assert!(refused["error"].as_str().unwrap().contains("independent"), "{refused}");
    assert_eq!(owner.tasks()[0]["state"], "working");
    owner.release(1);
    origin.wait_for("done", 1);
    assert_eq!(origin.tasks()[0]["excerpt"], "Finding 1");
}

#[test]
fn a_protected_question_stays_on_the_destination_and_the_parent_can_still_stop_work() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "Repeated prompts")]));
    let reply = origin.respond(turn, &card, "once");
    let task = &reply[0]["tasks"][0]["task"];
    wait_until("a local decision", || {
        origin.tasks()[0]["fleet"]["state"] == "local-decision"
    });
    let status = origin.status(task.as_str().unwrap(), address, false);
    assert_eq!(status.state, State::LocalDecision);
    assert!(status.decision.is_none());
    assert!(!reply.to_string().contains("Which edition?"));
    assert!(!origin.tasks()[0].to_string().contains("Which edition?"));
    let answer = lifecycle::cancel(&mut origin, json!({"task":task}));
    assert_eq!(answer["reply"], "ok", "{answer}");
    owner.wait_for("stopped", 1);
    origin.wait_for("stopped", 1);
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "stopped");
    assert_eq!(owner.tasks()[0]["state"], "stopped");
}

fn activity(machine: &mut Machine, query: Value) -> Value {
    let reply = call(
        &mut machine.person,
        json!({"op":"inspect-activity","request":7,"query":query}),
    );
    assert_eq!(reply["reply"], "activity-report", "{reply}");
    reply["report"].clone()
}

#[test]
fn machine_activity_names_the_paired_assignment_before_a_handoff_can_send_stop() {
    let mut origin = Machine::new();
    let owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let (turn, card) = origin.propose(json!([give(&offer, "wait")]));
    let result = origin.respond(turn, &card, "once");
    let task = &result[0]["tasks"][0]["task"];
    owner.wait_for("working", 1);
    let preview = json!({"action":"preview","thread":origin.thread});
    let report = activity(&mut origin, preview);
    let paired = &report["targets"][0]["paired"][0];
    assert_eq!(paired["task"], *task, "{report}");
    assert_eq!(paired["machine"]["id"], pair.peer.id.0);
    assert_eq!(paired["contacted"], true);
    assert!(!report.to_string().contains(&pair.pairing));
    let stop = json!({"action":"stop","thread":origin.thread,"preview":report["preview"]});
    assert_eq!(activity(&mut origin, stop)["view"], "stopped");
    owner.wait_for("stopped", 1);
    origin.wait_for("stopped", 1);
}

#[test]
fn machine_activity_rechecks_before_a_local_cancellation_can_reach_a_paired_machine() {
    let mut origin = Machine::new();
    let owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group("review", vec![member(&pair, &owner, "wait")]);
    let preview = json!({"action":"preview","thread":origin.thread});
    let initial = activity(&mut origin, preview.clone());
    assert_eq!(initial["targets"][0]["paired"][0]["contacted"], false, "{initial}");
    assert_eq!(origin.status(&tasks[0], address, false).state, State::Working);
    owner.wait_for("working", 1);
    let thread = origin.thread.clone();
    let confirm = |report: &Value| json!({"action":"stop","thread":thread,"preview":report["preview"]});
    let stale = confirm(&initial);
    assert_eq!(activity(&mut origin, stale)["view"], "unavailable");
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "working");
    let next = activity(&mut origin, preview);
    assert_eq!(next["targets"][0]["paired"][0]["contacted"], true, "{next}");
    let approved = confirm(&next);
    assert_eq!(activity(&mut origin, approved)["view"], "stopped");
    assert_eq!(origin.tasks()[0]["fleet"]["state"], "stopping");
    let pending = activity(&mut origin, json!({"action":"read"}));
    let row: crowbar_protocol::lever::ActivityThread = serde_json::from_value(pending["threads"][0].clone()).unwrap();
    assert_eq!(row.status(), "Waiting for Stop confirmation");
    assert!(!row.can_stop());
    let sent = origin.status(&tasks[0], address, false);
    assert!(matches!(sent.state, State::Stopping | State::Stopped));
    owner.wait_for("stopped", 1);
    assert_eq!(origin.status(&tasks[0], address, false).state, State::Stopped);
    let finished = activity(&mut origin, json!({"action":"read"}));
    assert!(finished["threads"][0].get("paired").is_none(), "{finished}");
}

#[test]
fn a_paired_handoff_rechecks_the_persons_choice_after_approval() {
    for changed in [false, true] {
        let mut origin = Machine::new();
        let mut owner = Machine::new();
        let pair = pair_machines(&origin.lever, &owner.lever);
        let (_accepted, address) = owner.route(&pair);
        let _control = open(&origin, &owner, &pair, address);
        let offer = origin.offer(&owner, &pair);
        let calls = json!([give(&offer, "part 1")]);
        std::fs::write(origin.directory.0.join("tool-calls"), calls.to_string()).unwrap();
        let request = json!({"op":"send","thread":origin.thread,"text":"Use the review tools",
            "delegate":{"kind":"exact","instance":"fixture","model":"fixture","effort":"high","access":"commands"}});
        let sent = call(&mut origin.person, request);
        assert_eq!(sent["reply"], "sent", "{sent}");
        let turn = sent["turn"].as_u64().unwrap();
        let card = origin.handoff_card();
        let db = origin.db();
        if changed {
            db.execute_batch(
                "CREATE TRIGGER change_choice AFTER UPDATE OF state ON requests WHEN NEW.state='answered'
                 BEGIN
                   UPDATE turns SET delegate=NULL WHERE thread_id=NEW.thread_id AND turn_number=NEW.turn_number;
                 END;",
            )
            .unwrap();
        }
        let replies = origin.respond(turn, &card, "once");
        let saved: bool = db
            .query_row(
                "SELECT delegate IS NOT NULL FROM turns WHERE thread_id=?1 AND turn_number=?2",
                rusqlite::params![origin.thread, i64::try_from(turn).unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(saved, !changed);
        if changed {
            assert!(replies[0]["error"].is_string(), "{replies}");
            assert!(origin.tasks().is_empty() && owner.tasks().is_empty());
        } else {
            assert_eq!(replies[0]["tasks"][0]["fleet"]["state"], "working", "{replies}");
        }
    }
}

#[test]
fn a_paired_handoff_cannot_use_approval_from_before_a_local_failure() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accepted, address) = owner.route(&pair);
    let _control = open(&origin, &owner, &pair, address);
    let offer = origin.offer(&owner, &pair);
    let mut next = give(&offer, "part 1");
    next["arguments"]["key"] = json!("after");
    let (turn, card) = origin.propose(json!([give(&offer, "part 1"), next]));
    std::fs::write(origin.directory.0.join("fail-finding"), "").unwrap();
    let mut task = super::super::super::limited_task(&origin.thread, "local", "Check the draft");
    task["turn"] = json!(turn);
    let mut person = handshake(&origin.lever.person);
    let given = call(&mut person, task);
    assert_eq!(given["reply"], "delegated", "{given}");
    origin.wait_for("failed", 1);
    origin.answer_card(&card, "once");
    let fresh = origin.handoff_card();
    assert!(fresh["detail"].as_str().unwrap().contains("Requested:"), "{fresh}");
    assert_eq!(origin.tasks().len(), 1);
    assert!(owner.tasks().is_empty());
    let replies = origin.respond(turn, &fresh, "once");
    assert!(replies[0]["error"].is_string(), "{replies}");
    assert_eq!(replies[1]["tasks"][0]["fleet"]["state"], "working", "{replies}");
    assert_eq!(origin.tasks().len(), 2);
    assert_eq!(owner.tasks().len(), 1);
}
