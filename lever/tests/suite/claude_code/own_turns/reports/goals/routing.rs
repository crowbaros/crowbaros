use super::*;

fn project_goal(id: &str, arguments: Value) -> Value {
    json!({"step":"call_mcp","id":id,"server":"crowbar","tool":"project_goal","arguments":arguments})
}

fn add(id: &str, text: &str) -> Value {
    project_goal(id, json!({"action":"add","key":id,"text":text}))
}

fn give(id: &str, receipt: &str) -> Value {
    let mut step = delegation(id);
    step["arguments"]["key"] = json!(id);
    step["arguments"]["goal"] = json!({"receipt":receipt});
    step
}

struct Project {
    _lever: RunningLever,
    peer: UnixStream,
    person: UnixStream,
    thread: String,
    project: Value,
    folder: PathBuf,
}

impl Project {
    fn open(dir: &Path, rules: Vec<Value>) -> Self {
        Self::open_in(dir, rules, false)
    }

    fn open_in(dir: &Path, mut rules: Vec<Value>, in_copy: bool) -> Self {
        rules.extend([
            json!({"contains":"Check the fixture","steps":[{"step":"sleep_ms","ms":60000}]}),
            json!({"contains":"","steps":[{"step":"text","text":"Ready."}]}),
        ]);
        let script = json!({"version":"2.1.358","lists_tools":true,"rules":rules});
        let (lever, mut peer) = configured_parent(dir, script);
        let mut person = handshake(&lever.person);
        let folder = dir.join("work");
        std::fs::create_dir(&folder).unwrap();
        let project = call(&mut person, json!({"op":"open-project","path":folder}))["project"].clone();
        let mut send = json!({
            "op":"send","conversation":project,"project":project,"draft_key":"book","instance":"claude-code",
            "mode":"full-access","cwd":folder,"text":"Plan the book"
        });
        let folder = if in_copy {
            let copy = call(
                &mut person,
                json!({"op":"create-project-copy","project":project,"key":"review"}),
            );
            assert_eq!(copy["reply"], "project-copy", "{copy}");
            send["cwd"] = copy["copy"]["working"]["path"].clone();
            send["workspace"] = json!({"type":"existing_copy","id":copy["copy"]["id"]});
            PathBuf::from(send["cwd"].as_str().unwrap())
        } else {
            folder
        };
        let sent = call(&mut peer, send);
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap().to_owned();
        assert_eq!(text_of(&turn_events(&mut peer, &thread, 1)), "Ready.");
        call(&mut peer, json!({"op":"models","instance":"claude-code"}));
        Self {
            _lever: lever,
            peer,
            person,
            thread,
            project,
            folder,
        }
    }

    fn send(&mut self, message: &str) -> u64 {
        send_to(&mut self.peer, Some(&self.thread), None, message, &self.folder).1
    }

    fn answer(&mut self, turn: u64) -> String {
        let events = turn_events(&mut self.peer, &self.thread, turn);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        text_of(&events)
    }

    fn goals(&mut self) -> Value {
        let page = call(
            &mut self.person,
            json!({
                "op":"project-goals","version":1,"project":self.project,"thread":self.thread
            }),
        );
        assert_eq!(page["reply"], "project-goals", "{page}");
        page["goals"].clone()
    }

    fn tasks(&mut self) -> Value {
        call(&mut self.person, json!({"op":"tasks","thread":self.thread}))["tasks"].clone()
    }
}

#[test]
fn project_routing_scripted_main_turn_splits_a_request_and_corrects_only_one_goal() {
    let dir = TempDir::new();
    let refs = add("references", "Check the references");
    let mut retry = refs.clone();
    retry["id"] = json!("receipt");
    let mut give_again = give("read", "references");
    give_again["id"] = json!("retry");
    let mut changed = give("read", "endings");
    changed["id"] = json!("wrong-retry");
    let mut project = Project::open(
        &dir.0,
        vec![
            json!({"contains":"What is a proof?","steps":[{"step":"text","text":"A copy for checking."}]}),
            json!({"contains":"Send it to the printer","steps":[{"step":"text","text":"Which ending should the printer receive?"}]}),
            json!({"contains":"Check references and draft endings","steps":[
                targets("choices"), refs, retry, add("endings","Draft two endings"),
                give("read","references"), give_again, changed, give("write","endings"),
                project_goal("status",json!({"action":"list"})), {"step":"text","text":"Two reviews started."}
            ]}),
            json!({"contains":"Keep the second ending","steps":[
                project_goal("fix",json!({"action":"correct","key":"fix","goal":{"receipt":"endings"},
                    "text":"Keep the second ending and restore the last sentence"})),
                give("obsolete","endings"), {"step":"text","text":"Check the earlier draft before using it."}
            ]}),
        ],
    );
    for (message, reply) in [
        ("What is a proof?", "A copy for checking."),
        ("Send it to the printer", "Which ending should the printer receive?"),
    ] {
        let turn = project.send(message);
        assert_eq!(project.answer(turn), reply);
        assert_eq!(project.goals(), json!([]));
        assert_eq!(project.tasks(), json!([]));
        assert!(calls(&dir.0).is_empty());
    }
    let split = project.send("Check references and draft endings");
    assert_eq!(project.answer(split), "Two reviews started.");
    assert_eq!(
        json!(calls(&dir.0)),
        json!([
            ["choices", true],
            ["references", true],
            ["receipt", true],
            ["endings", true],
            ["read", true],
            ["retry", true],
            ["wrong-retry", false],
            ["write", true],
            ["status", true]
        ])
    );
    let log = live_log_entries(&dir.0.join("log"));
    assert!(log.iter().any(|entry| entry["event"] == "tools"
        && entry["routes"] == true
        && entry["names"].as_array().unwrap().contains(&json!("project_goal"))));
    assert!(log.iter().any(|entry| entry["event"] == "goal"
        && entry["id"] == "receipt"
        && entry["replayed"] == true
        && entry["linked"] == true));
    assert!(
        log.iter()
            .filter(|entry| entry["event"] == "goal")
            .all(|entry| entry["source_included"] == false)
    );
    assert!(
        log.iter()
            .any(|entry| entry["event"] == "goal" && entry["id"] == "status" && entry["routes"] == 2)
    );
    common::wait_until("both assigned messages sent", || {
        let goals = project.goals();
        goals[0]["routes"][0]["sent"] == true && goals[1]["routes"][0]["sent"] == true
    });
    let before = project.goals();
    assert_eq!(before.as_array().unwrap().len(), 2);
    let tasks = project.tasks();
    assert_eq!(tasks.as_array().unwrap().len(), 2);
    for goal in before.as_array().unwrap() {
        assert_eq!(goal["turn"], split);
        assert_eq!(goal["changed_turn"], split);
        assert_eq!(goal["actor"], "agent");
        assert_eq!(goal["scope"]["working"], 1);
        let route = &goal["routes"][0];
        assert_eq!(route["instance"], "claude-code");
        assert_eq!(route["limit"], "files-only");
        let task = tasks
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == route["task"])
            .unwrap();
        assert_eq!(route["destination"], task["child"]);
    }
    let fix = project.send("Keep the second ending but restore the last sentence");
    assert_eq!(project.answer(fix), "Check the earlier draft before using it.");
    assert!(calls(&dir.0).ends_with(&[json!(["fix", true]), json!(["obsolete", false])]));
    let after = project.goals();
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1]["revision"], 2);
    assert_eq!(after[1]["changed_turn"], fix);
    assert_eq!(after[1]["change"], "correct");
    assert_eq!(after[1]["routes"][0]["review"], true);
    assert!(after[1].get("scope").is_none());
    assert_eq!(project.tasks().as_array().unwrap().len(), 2);
}

#[test]
fn project_routing_scripted_target_preserves_exact_access_and_declines_more() {
    let dir = TempDir::new();
    let mut named = delegation("named");
    named["arguments"]["assignments"][0]
        .as_object_mut()
        .unwrap()
        .remove("access");
    let mut more = delegation("more");
    more["arguments"]["key"] = json!("additional");
    more["arguments"]["assignments"][0]["access"] = json!("parent");
    let mut project = Project::open(
        &dir.0,
        vec![
            json!({"contains":"Record the chapters","steps":[add("one","Index"),add("two","Endings")]}),
            json!({"contains":"Use my reviewer","steps":[
                project_goal("target",json!({"action":"list"})),
                give("misroute","two"), add("unrelated","Another chapter"), named, more,
                {"step":"text","text":"Only the named reviewer started."}
            ]}),
        ],
    );
    let turn = project.send("Record the chapters");
    project.answer(turn);
    let goals = project.goals();
    let target = &goals[0]["goal"];
    let sent = call(
        &mut project.peer,
        json!({
            "op":"send","thread":project.thread,"conversation":project.project,"draft_key":"target",
            "workspace":{"type":"root","folder":project.folder},"expected_mode":"full-access",
            "goal":{"goal":target,"expected_revision":1},"text":"Use my reviewer",
            "delegate":{"kind":"exact","instance":"claude-code","model":"sonnet","effort":"high","access":"files-only"}
        }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let turn = sent["turn"].as_u64().unwrap();
    let card = approval(&mut project.peer, turn);
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.contains(target.as_str().unwrap()) && detail.contains("more than you chose"),
        "{card}"
    );
    let answer = call(
        &mut project.person,
        json!({"op":"answer","thread":project.thread,"request":card["request"],"answer":"no"}),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    assert_eq!(project.answer(turn), "Only the named reviewer started.");
    let tasks = project.tasks();
    assert_eq!(tasks.as_array().unwrap().len(), 1);
    assert_eq!(tasks[0]["access"], "files-only");
    assert_eq!(tasks[0]["instance"], "claude-code");
    let saved = project.goals();
    assert_eq!(saved[1], goals[1]);
    assert_eq!(saved[0]["routes"].as_array().unwrap().len(), 2);
    assert_eq!(saved[0]["routes"][0]["task"], tasks[0]["id"]);
    assert!(
        live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|entry| { entry["event"] == "goal" && entry["id"] == "target" && entry["targeted"] == true })
    );
    assert!(calls(&dir.0).ends_with(&[
        json!(["target", true]),
        json!(["misroute", false]),
        json!(["unrelated", false]),
        json!(["named", true]),
        json!(["more", false]),
    ]));
}

#[test]
fn project_routing_scripted_plan_honors_a_named_reader() {
    named_reader("plan", false);
}

#[test]
fn project_routing_scripted_a_reader_in_the_conversations_folder_shares_its_copy() {
    named_reader("full-access", true);
}

fn named_reader(mode: &str, in_copy: bool) {
    let dir = TempDir::new();
    let mut named = delegation("named");
    named["arguments"]["assignments"][0]
        .as_object_mut()
        .unwrap()
        .remove("access");
    let mut project = Project::open_in(
        &dir.0,
        vec![
            json!({"contains":"Plan the book","steps":[add("one","Index"),{"step":"text","text":"Ready."}]}),
            json!({"contains":"Use my reviewer","steps":[
                add("unrelated","Another goal"),named,{"step":"text","text":"Checked."}
            ]}),
        ],
        in_copy,
    );
    let goals = project.goals();
    assert_eq!(goals.as_array().unwrap().len(), 1, "{goals}");
    if mode == "plan" {
        let set = call(
            &mut project.person,
            json!({"op":"set-mode","thread":project.thread,"mode":mode}),
        );
        assert_eq!(set["reply"], "mode-set", "{set}");
    }
    let workspace = if in_copy {
        let list = call(&mut project.person, json!({"op":"list"}));
        json!({"type":"existing_copy","id":list["threads"][0]["copy_id"],"path":project.folder})
    } else {
        json!({"type":"root","folder":project.folder})
    };
    let sent = call(
        &mut project.peer,
        json!({
            "op":"send","thread":project.thread,"conversation":project.project,"draft_key":"named",
            "workspace":workspace,"expected_mode":mode,
            "goal":{"goal":goals[0]["goal"],"expected_revision":1},"text":"Use my reviewer",
            "delegate":{"kind":"exact","instance":"claude-code","model":"sonnet","effort":"high","access":"files-only"}
        }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(project.answer(sent["turn"].as_u64().unwrap()), "Checked.");
    let calls = calls(&dir.0);
    assert!(
        calls.ends_with(&[json!(["unrelated", false]), json!(["named", true])]),
        "{calls:?}"
    );
    let current = project.goals();
    assert_eq!(current.as_array().unwrap().len(), 1);
    assert_eq!(current[0]["revision"], 1);
    let routes = &current[0]["routes"];
    assert_eq!(routes.as_array().unwrap().len(), 2, "{routes}");
    assert_eq!(routes[0]["limit"], "files-only");
    assert_eq!(routes[1]["copy"].is_string(), in_copy);
    assert_eq!(routes[0]["copy"], routes[1]["copy"], "{routes}");
}

#[test]
fn project_routing_scripted_calls_cannot_turn_private_input_helpers_or_stale_authority_into_work() {
    for action in ["correct", "edit"] {
        revise_proposed_assignment(action);
    }
}

fn revise_proposed_assignment(action: &str) {
    let dir = TempDir::new();
    let mut positional = give("positional", "verified");
    positional["arguments"]["goal"]["positional"] = json!(true);
    let rules = vec![json!({"contains":"Read the book","steps":[
        {"step":"subagent","task_id":"helper","tool_use_id":"launch","description":"Check","prompt":"Help","steps":[
            add("native","Send a copy"), project_goal("native-read",json!({"action":"list"}))]},
        add("private","<shared-clipboard>\nPrivate text\n</shared-clipboard>"),
        project_goal("spoof",json!({"action":"add","key":"claim","turn":1,"text":"Check the chapter"})),
        project_goal("stop",json!({"action":"stop","goal":"g-1","expected_revision":1})),
        add("verified","Read the book"), positional, give("pending","verified"), {"step":"text","text":"Nothing started."}
    ]})];
    let mut project = Project::open(&dir.0, rules);
    let policy = call(
        &mut project.person,
        json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}}),
    );
    assert_eq!(policy["reply"], "ok", "{policy}");
    let turn = project.send("Read the book");
    let card = approval(&mut project.peer, turn);
    assert_eq!(calls(&dir.0).last(), Some(&json!(["positional", false])));
    let goals = project.goals();
    assert_eq!(goals.as_array().unwrap().len(), 1);
    let page = call(
        &mut project.person,
        json!({"op":"project-goals","version":1,"project":project.project,"thread":project.thread}),
    );
    let status = &page["status"][goals[0]["goal"].as_str().unwrap()];
    assert_eq!(status["kind"], "decision", "{page}");
    assert_eq!(
        status["requests"],
        json!([{"thread":project.thread,"turn":turn,"request":card["request"]}])
    );
    let correction = call(
        &mut project.person,
        json!({
            "op":"change-goal","version":1,"key":format!("{:032x}",1),"thread":project.thread,"project":project.project,
            "change":{"kind":action,"goal":goals[0]["goal"],"expected_revision":1,"text":"Read the introduction only"}
        }),
    );
    assert_eq!(correction["goal"]["revision"], 2, "{correction}");
    let late = call(
        &mut project.person,
        json!({"op":"answer","thread":project.thread,"request":card["request"],"answer":"once"}),
    );
    assert_ne!(late["reply"], "ok");
    assert_eq!(project.answer(turn), "Nothing started.");
    assert_eq!(project.tasks(), json!([]));
    assert_eq!(
        json!(calls(&dir.0)),
        json!([
            ["native", false],
            ["native-read", false],
            ["private", false],
            ["spoof", false],
            ["stop", false],
            ["verified", true],
            ["positional", false],
            ["pending", false]
        ])
    );
}

#[test]
fn project_routing_scripted_edit_keeps_the_proposal_inherited_from_the_persons_message() {
    let dir = TempDir::new();
    let rules = vec![json!({"contains":"Review the book","steps":[
        delegation("inherited"), {"step":"text","text":"Checked the request."}
    ]})];
    let mut project = Project::open(&dir.0, rules);
    let policy = call(
        &mut project.person,
        json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}}),
    );
    assert_eq!(policy["reply"], "ok");
    let change = |kind: Value, key: u32| {
        json!({"op":"change-goal","version":1,"key":format!("{key:032x}"),
        "project":project.project,"thread":project.thread,"change":kind})
    };
    let goal = call(
        &mut project.person,
        change(json!({"kind":"add","turn":1,"text":"Read the book"}), 1),
    )["goal"]["goal"]
        .clone();
    assert!(goal.is_string());
    let sent = call(
        &mut project.peer,
        json!({"op":"send","thread":project.thread,"conversation":project.project,
        "draft_key":"review","workspace":{"type":"root","folder":project.folder},
        "expected_mode":"full-access","text":"Review the book","goal":{"goal":goal,"expected_revision":1}}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let turn = sent["turn"].as_u64().unwrap();
    let card = approval(&mut project.peer, turn);
    let edited = call(
        &mut project.person,
        change(
            json!({"kind":"edit","goal":goal,"expected_revision":1,"text":"Read the whole book"}),
            2,
        ),
    );
    assert_eq!(edited["goal"]["revision"], 2, "{edited}");
    let page = call(
        &mut project.person,
        json!({"op":"project-goals","version":1,"project":project.project,"thread":project.thread}),
    );
    assert_eq!(
        page["status"][goal.as_str().unwrap()]["requests"],
        json!([{"thread":project.thread,"turn":turn,"request":card["request"]}])
    );
    let decline = call(
        &mut project.person,
        json!({"op":"answer","thread":project.thread,"request":card["request"],"answer":"no"}),
    );
    assert_eq!(decline["reply"], "ok");
    assert_eq!(project.answer(turn), "Checked the request.");
    assert_eq!(project.tasks(), json!([]));
}

#[test]
fn project_routing_scripted_full_parent_or_missing_target_leaves_an_open_goal_without_a_fallback() {
    let dir = TempDir::new();
    let mut missing = give("missing", "pdf");
    missing["arguments"]["assignments"][0]["instance"] = json!("not-configured");
    let mut project = Project::open(
        &dir.0,
        vec![json!({"contains":"Read three chapters","steps":[
            add("pdf","Prepare the PDF"), missing, add("chapters","Read the chapters"),
            give("first","chapters"),give("second","chapters"),give("third","chapters"),
            give("full","pdf"), {"step":"text","text":"The PDF has not started."}
        ]})],
    );
    let turn = project.send("Read three chapters and prepare the PDF");
    assert_eq!(project.answer(turn), "The PDF has not started.");
    assert_eq!(
        json!(calls(&dir.0)),
        json!([
            ["pdf", true],
            ["missing", false],
            ["chapters", true],
            ["first", true],
            ["second", true],
            ["third", true],
            ["full", false]
        ])
    );
    let goals = project.goals();
    assert_eq!(goals[0]["state"], "open");
    assert!(goals[0].get("routes").is_none());
    assert!(goals[0].get("scope").is_none());
    assert_eq!(goals[1]["routes"].as_array().unwrap().len(), 3);
    assert_eq!(project.tasks().as_array().unwrap().len(), 3);
}
