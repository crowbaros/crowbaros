use super::*;
use crate::common::fake_root_helper::FakeRootHelper;
use crate::common::four_kind_crowbar::write_four_kind_crowbar;
use std::os::unix::net::UnixStream;

const MODES: [&str; 4] = ["default", "accept-edits", "auto", "plan"];

struct Lab {
    lever: RunningLever,
    root: FakeRootHelper,
    dir: TempDir,
}

impl Lab {
    fn start(turns: &Value) -> Self {
        Self::scripted(|_| json!({"turns":turns}))
    }

    fn scripted(script: impl FnOnce(&Path) -> Value) -> Self {
        let dir = TempDir::new();
        let crowbar = dir.0.join("crowbar");
        write_four_kind_crowbar(&crowbar, &dir.0.join("describe.log"), &dir.0.join("calls.log"));
        let root = FakeRootHelper::always_yes(&dir.0.join("root.sock"));
        let mut scripted = json!({
            "modes":true, "mode_values":MODES,
            "models":[{"id":"one","name":"One","efforts":["low","high"]}]
        });
        scripted
            .as_object_mut()
            .unwrap()
            .extend(script(&dir.0).as_object().unwrap().clone());
        let work = antigravity_stub_instance(&dir, &write_script(&dir.0, &scripted));
        let mut other = work.clone();
        other["id"] = json!("other");
        other["name"] = json!("Other");
        let settings = dir.0.join("lever.json");
        write_atomic(
            &settings,
            &serde_json::to_vec(&json!({"version":SETTINGS_VERSION,"instances":[work, other]})).unwrap(),
        );
        let lever = RunningLever::start_raw(
            &dir.0,
            my_uid(),
            my_uid(),
            &["--settings".into(), settings.to_str().unwrap().into()],
            &[
                ("CROWBAR_BIN", crowbar.to_str().unwrap()),
                ("CROWBAR_ROOT_HELPER_SOCKET", root.path.to_str().unwrap()),
            ],
        );
        Self { lever, root, dir }
    }

    fn peer(&self) -> UnixStream {
        let peer = handshake(&self.lever.person);
        peer.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        peer
    }

    fn heard(&self) -> Vec<String> {
        stub_heard(&self.dir.0.join("stub.log"))
    }
}

fn start(peer: &mut UnixStream, mode: &str, text: &str) -> String {
    let sent = ask_lever(
        peer,
        json!({"op":"send","instance":"work","model":"one","effort":"low","mode":mode,"text":text}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    sent["thread"].as_str().unwrap().into()
}

fn next(peer: &mut UnixStream, thread: &str, text: &str) {
    let sent = ask_lever(peer, json!({"op":"send","thread":thread,"text":text}));
    assert_eq!(sent["reply"], "sent", "{sent}");
}

fn finish(peer: &mut UnixStream, thread: &str, answer: &str) -> Vec<Value> {
    let mut requests = Vec::new();
    loop {
        let frame = read_frame(peer).unwrap();
        if frame["thread"] != thread {
            continue;
        }
        match frame["event"].as_str() {
            Some("request") if frame["state"] == "waiting" => {
                write_frame(
                    peer,
                    &json!({"op":"answer","thread":thread,"request":frame["request"],"answer":answer}),
                )
                .unwrap();
                requests.push(frame);
            }
            Some("done") => return requests,
            Some("failed" | "stopped" | "interrupted") => panic!("{frame}"),
            _ => {}
        }
    }
}

fn lever_tool(id: &str, tool: &str, arguments: &Value) -> Value {
    json!({
        "kind":"agy_call", "id":id, "title":format!("MCP Tool {tool}"),
        "input":{"Arguments":arguments,"ServerName":"{crowbar}","ToolName":tool}
    })
}

fn command(id: &str) -> Value {
    json!({
        "kind":"agy_call", "id":id, "name":"run_command", "title":"printf ready",
        "input":{"CommandLine":"printf ready","WaitMsBeforeAsync":5000}
    })
}

#[test]
fn antigravity_asks_only_for_a_complete_wait_and_preserves_its_note() {
    let private = "See <shared-clipboard>\nPRIVATE_EXCERPT\n</shared-clipboard>";
    let valid = json!({"on":"time","in_minutes":30,"note":format!("Read the report.\n{}", "文".repeat(300))});
    let lab = Lab::start(&json!([{"steps":[
        {"kind":"title","title":"Reminders"},
        lever_tool("share", "set_wait", &json!({"on":"time","in_minutes":30,"note":private})),
        lever_tool("empty", "set_wait", &json!({})),
        lever_tool("unknown", "set_wait", &json!({"in_minutes":30,"note":"Missing trigger"})),
        lever_tool("blank", "set_wait", &json!({"on":"   "})),
        lever_tool("wrong", "set_wait", &json!({"on":"unknown"})),
        lever_tool("hidden", "set_wait", &json!({"on":"time","in_minutes":30,"note":"Check \u{1b}this"})),
        lever_tool("oversized", "set_wait", &json!({"on":"time","in_minutes":30,"note":"文".repeat(6000)})),
        lever_tool("valid", "set_wait", &valid)
    ]}]));
    let mut peer = lab.peer();
    let thread = start(&mut peer, "ask-first", "make reminders");
    let requests = finish(&mut peer, &thread, "once");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["title"], "crowbar_set_wait");
    assert_eq!(
        serde_json::from_str::<Value>(requests[0]["detail"].as_str().unwrap()).unwrap(),
        valid
    );
    let mut heard = lab.heard();
    assert_eq!(heard.pop().as_deref(), Some("allow"));
    assert_eq!(heard, ["cancelled"; 7]);
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["requests"].as_array().unwrap().len(), 1);
    assert!(!record.to_string().contains("PRIVATE_EXCERPT"));
    assert!(!lab.lever.log_text().contains("PRIVATE_EXCERPT"));
    let waits = ask_lever(&mut peer, json!({"op":"waits"}));
    assert_eq!(waits["waits"].as_array().unwrap().len(), 1);
    assert_eq!(waits["waits"][0]["note"], valid["note"]);
}

#[test]
fn full_access_allows_each_request_once_and_asks_in_no_other_thread() {
    let mut steps = vec![json!({"kind":"title","title":"Many"})];
    for (i, theme) in ["dark", "light", "warm-paper"].iter().enumerate() {
        steps.push(lever_tool(
            &format!("set-{i}"),
            "appearance_set",
            &json!({"theme":theme}),
        ));
    }
    let mut remembered = command("command");
    remembered["options"] = json!([
        {"optionId":"remember","name":"Always","kind":"allow_always"},
        {"optionId":"allow","name":"Allow","kind":"allow_once"},
        {"optionId":"deny","name":"Deny","kind":"reject_once"}
    ]);
    steps.push(remembered);
    steps.push(json!({
        "kind":"agy_call", "id":"file", "name":"write_file", "tool_kind":"edit", "title":"File ../far.txt",
        "input":{"Path":"/elsewhere/far.txt","Content":"hi"}
    }));
    let lab = Lab::start(&json!([
        {"match":"many","steps":steps},
        {"match":"one","steps":[{"kind":"title","title":"One"}, lever_tool("ask", "appearance_set", &json!({"theme":"dark"}))]}
    ]));
    let (mut full, mut careful) = (lab.peer(), lab.peer());
    let asking = start(&mut careful, "ask-first", "one");
    let request = read_until(&mut careful, |f| {
        f["event"] == "request" && f["thread"] == asking.as_str()
    });
    let refused = ask_lever(
        &mut careful,
        json!({"op":"set-mode","thread":asking,"mode":"full-access"}),
    );
    assert_eq!(refused["code"], "working", "{refused}");
    let open = start(&mut full, "full-access", "many");
    assert_eq!(finish(&mut full, &open, "no"), Vec::<Value>::new());
    assert_eq!(lab.heard(), ["allow"; 5]);
    let turn = &resume(&mut full, &open)["turns"][0];
    let titles: Vec<_> = turn["acts"].as_array().unwrap().iter().map(|a| &a["title"]).collect();
    assert_eq!(
        titles,
        [
            "crowbar_appearance_set",
            "crowbar_appearance_set",
            "crowbar_appearance_set",
            "printf ready",
            "File ../far.txt"
        ]
    );
    assert_eq!(turn["requests"].as_array().map_or(0, Vec::len), 0);
    let waiting = &resume(&mut careful, &asking);
    assert_eq!(waiting["mode"], "ask-first");
    assert_eq!(waiting["turns"][0]["requests"][0]["state"], "waiting");
    let answered = ask_lever(
        &mut careful,
        json!({"op":"answer","thread":asking,"request":request["request"],"answer":"no"}),
    );
    assert_eq!(answered["reply"], "ok");
    assert_eq!(turn_events(&mut careful, &asking, 1).last().unwrap()["event"], "done");
    assert_eq!(lab.heard().last().unwrap(), "deny");
}

#[test]
fn a_new_mode_decides_the_next_request() {
    let lab = Lab::start(&json!([
        {"steps":[{"kind":"title","title":"Checks"}, command("a")]}, {"steps":[command("b")]}, {"steps":[command("c")]}, {"steps":[command("d")]}
    ]));
    let mut peer = lab.peer();
    let thread = start(&mut peer, "ask-first", "first");
    for (turn, (mode, asked)) in [
        ("ask-first", 1),
        ("full-access", 0),
        ("accept-edits", 1),
        ("full-access", 0),
    ]
    .into_iter()
    .enumerate()
    {
        if turn > 0 {
            let set = ask_lever(&mut peer, json!({"op":"set-mode","thread":thread,"mode":mode}));
            assert_eq!(set["reply"], "mode-set", "{set}");
            next(&mut peer, &thread, "go on");
        }
        assert_eq!(finish(&mut peer, &thread, "no").len(), asked, "{mode}");
    }
    assert_eq!(lab.heard(), ["deny", "allow", "deny", "allow"]);
}

#[test]
fn a_request_waiting_as_full_access_ends_goes_to_the_person() {
    let mut last = command("last");
    last["mode_after"] = json!("default");
    let lab = Lab::start(&json!([{"steps":[{"kind":"title","title":"Checks"}, command("first"), last]}]));
    let mut peer = lab.peer();
    let thread = start(&mut peer, "full-access", "go");
    let requests = finish(&mut peer, &thread, "no");
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(lab.heard(), ["allow", "deny"]);
    assert_eq!(resume(&mut peer, &thread)["mode"], "ask-first");
}

#[test]
fn full_access_the_cli_leaves_returns_only_when_the_person_picks_it() {
    let change = |mode: &str| json!({"kind":"mode_change","mode":mode});
    let mention =
        |mode: &str| json!({"kind":"unknown","update":{"sessionUpdate":"current_mode_update","currentModeId":mode}});
    for (left, shown) in [
        (change("default"), "ask-first"),
        (change("plan"), "plan"),
        (change("custom"), "ask-first"),
        (mention("default"), "ask-first"),
        (mention("plan"), "plan"),
        (mention("custom"), "ask-first"),
    ] {
        for picked in [None, Some(shown)] {
            let lab = Lab::start(&json!([
                {"steps":[{"kind":"title","title":"Checks"}, command("a"), left, command("b")]},
                {"steps":[change("accept-edits"), command("c")]},
                {"steps":[command("d")]}
            ]));
            let mut peer = lab.peer();
            let thread = start(&mut peer, "full-access", "go");
            assert_eq!(finish(&mut peer, &thread, "no").len(), 1, "{left}");
            assert_eq!(resume(&mut peer, &thread)["mode"], shown);
            if let Some(mode) = picked {
                let set = ask_lever(&mut peer, json!({"op":"set-mode","thread":thread,"mode":mode}));
                assert_eq!(set["reply"], "mode-set", "{set}");
            }
            next(&mut peer, &thread, "go on");
            assert_eq!(finish(&mut peer, &thread, "no").len(), 1, "{left} {picked:?}");
            assert_eq!(resume(&mut peer, &thread)["mode"], "accept-edits");
            let set = ask_lever(&mut peer, json!({"op":"set-mode","thread":thread,"mode":"full-access"}));
            assert_eq!(set["reply"], "mode-set", "{set}");
            next(&mut peer, &thread, "go on");
            assert_eq!(finish(&mut peer, &thread, "no"), Vec::<Value>::new());
            assert_eq!(lab.heard(), ["allow", "deny", "deny", "allow"]);
        }
    }
}

#[test]
fn full_access_the_cli_leaves_during_a_move_stays_off_when_the_move_is_cancelled() {
    let change = |mode: &str| json!({"kind":"mode_change","mode":mode});
    let mention =
        |mode: &str| json!({"kind":"unknown","update":{"sessionUpdate":"current_mode_update","currentModeId":mode}});
    for (left, shown) in [
        (change("default"), "ask-first"),
        (change("plan"), "plan"),
        (change("custom"), "ask-first"),
        (mention("default"), "ask-first"),
        (mention("plan"), "plan"),
        (mention("custom"), "ask-first"),
    ] {
        for (picked, destination) in [(None, "full-access"), (Some("auto"), "auto")] {
            let lab = Lab::scripted(|dir| {
                json!({"turns":[
                    {"steps":[{"kind":"title","title":"Checks"}], "after":[{"kind":"await_file","path":dir.join("go")}, left]},
                    {"steps":[command("next")]}
                ]})
            });
            let mut peer = lab.peer();
            let thread = start(&mut peer, "full-access", "go");
            assert_eq!(finish(&mut peer, &thread, "no"), Vec::<Value>::new());
            let mut pick = |request: Value, reply: &str| {
                let answered = ask_lever(&mut peer, request);
                assert_eq!(answered["reply"], reply, "{answered}");
            };
            let instance = |id: &str| json!({"op":"set-model","thread":thread,"instance":id,"model":"one"});
            pick(instance("other"), "model-set");
            if let Some(mode) = picked {
                pick(json!({"op":"set-mode","thread":thread,"mode":mode}), "mode-set");
            }
            std::fs::write(lab.dir.0.join("go"), "").unwrap();
            let updated = read_until(&mut peer, |f| {
                f["event"] == "thread-updated" && f["pending_move"]["pre_pending_mode"] == shown
            });
            assert_eq!(updated["pending_move"]["to_instance"], "other");
            let moving = resume(&mut peer, &thread);
            assert_eq!(moving["mode"], destination, "{left}");
            assert_eq!(moving["pending_move"]["pre_pending_mode"], shown, "{left}");
            let back = ask_lever(&mut peer, instance("work"));
            assert_eq!(back["reply"], "model-set", "{back}");
            let returned = resume(&mut peer, &thread);
            assert_eq!(returned["mode"], shown, "{left}");
            assert!(returned["pending_move"].is_null(), "{returned}");
            next(&mut peer, &thread, "go on");
            assert_eq!(finish(&mut peer, &thread, "no").len(), 1, "{left} {picked:?}");
            assert_eq!(lab.heard(), ["deny"], "{left} {picked:?}");
        }
    }
}

#[test]
fn full_access_still_asks_when_there_is_no_one_time_choice_or_the_agent_has_a_question() {
    let mut only_always = command("always");
    only_always["options"] = json!([
        {"optionId":"remember","name":"Always","kind":"allow_always"},
        {"optionId":"deny","name":"Deny","kind":"reject_once"}
    ]);
    let lab = Lab::start(&json!([{"steps":[only_always, question_call(), question_form()]}]));
    let mut peer = lab.peer();
    let thread = start(&mut peer, "full-access", "go");
    let requests = finish(&mut peer, &thread, "no");
    let kinds: Vec<_> = requests.iter().map(|r| r["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["command", "question"]);
}

#[test]
fn acts_as_root_reach_the_root_helper_in_every_mode_with_no_harness_request() {
    for mode in ["ask-first", "accept-edits", "auto", "full-access"] {
        let lab = Lab::start(&json!([{"steps":[
            lever_tool("install", "software_install", &json!({"name":"ripgrep"})),
            lever_tool("root", "run_as_root", &json!({"argv":["true"]}))
        ]}]));
        let mut peer = lab.peer();
        let thread = start(&mut peer, mode, "go");
        assert_eq!(finish(&mut peer, &thread, "no"), Vec::<Value>::new(), "{mode}");
        let asked = lab.root.requests();
        assert_eq!(asked.len(), 2, "{mode}");
        assert!(asked.iter().all(|r| r["thread_id"] == thread.as_str()), "{asked:?}");
    }
}

#[test]
fn only_levers_guarded_tools_run_without_a_request_and_the_rest_show_their_arguments() {
    let reminder = json!({"on":"time","in_minutes":30,"note":"Check the draft."});
    for (mode, guarded) in [
        ("ask-first", true),
        ("accept-edits", true),
        ("auto", true),
        ("plan", false),
    ] {
        let lab = Lab::start(&json!([{"steps":[
            lever_tool("read", "appearance_get", &json!({})),
            lever_tool("waits", "list_waits", &json!({})),
            lever_tool("set", "appearance_set", &json!({"theme":"dark"})),
            lever_tool("wait", "set_wait", &reminder)
        ]}]));
        let mut peer = lab.peer();
        let thread = start(&mut peer, mode, "go");
        let requests = finish(&mut peer, &thread, "no");
        let shown: Vec<_> = requests
            .iter()
            .map(|r| (r["title"].as_str().unwrap(), r["kind"].as_str().unwrap()))
            .collect();
        let asks = [("crowbar_appearance_set", "other"), ("crowbar_set_wait", "other")];
        if guarded {
            assert_eq!(shown, asks, "{mode}");
        } else {
            assert_eq!(
                shown[..2],
                [("crowbar_appearance_get", "other"), ("crowbar_list_waits", "other")]
            );
            assert_eq!(shown[2..], asks);
        }
        let [.., set, wait] = requests.as_slice() else {
            panic!("{requests:?}");
        };
        let detail: Value = serde_json::from_str(set["detail"].as_str().unwrap()).unwrap();
        assert_eq!(detail, json!({"theme":"dark"}));
        let detail: Value = serde_json::from_str(wait["detail"].as_str().unwrap()).unwrap();
        assert_eq!(detail, reminder);
    }
}

#[test]
fn a_crowbar_tool_the_clis_rules_name_waits_for_the_person_in_every_mode() {
    let settings = "work profile/antigravity-cli/settings.json";
    let named = ["crowbar_list_waits", "crowbar_appearance_set"];
    let every = ["crowbar_list_waits", "crowbar_appearance_get", "crowbar_appearance_set"];
    for (permissions, waiting, heard) in [
        (
            json!({"deny":["mcp(crowbar/appearance_set)"],"ask":["mcp(crowbar/list_waits)"]}),
            &named[..],
            ["deny", "allow", "deny"],
        ),
        (json!({"ask":["mcp(*)"]}), &every[..], ["deny"; 3]),
    ] {
        for mode in ["ask-first", "accept-edits", "auto", "full-access"] {
            let lab = Lab::start(&json!([{"steps":[
                {"kind":"title","title":"Checks"},
                lever_tool("waits", "list_waits", &json!({})),
                lever_tool("read", "appearance_get", &json!({})),
                lever_tool("set", "appearance_set", &json!({"theme":"dark"}))
            ]}]));
            let path = lab.dir.0.join(settings);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, json!({"permissions":permissions}).to_string()).unwrap();
            let mut peer = lab.peer();
            let thread = start(&mut peer, mode, "go");
            let requests = finish(&mut peer, &thread, "no");
            let titles: Vec<_> = requests.iter().map(|r| r["title"].as_str().unwrap()).collect();
            assert_eq!(titles, waiting, "{mode} {permissions}");
            assert_eq!(lab.heard(), heard, "{mode} {permissions}");
        }
    }
}

#[test]
fn a_call_that_only_looks_like_levers_asks_the_person() {
    let call = |fields: Value| {
        let mut step = lever_tool("call", "list_waits", &json!({}));
        for (key, value) in fields.as_object().unwrap() {
            if let Some(inner) = value.as_object() {
                step[key].as_object_mut().unwrap().extend(inner.clone());
            } else {
                step[key] = value.clone();
            }
        }
        step
    };
    let steps = [
        call(json!({"input":{"ServerName":"crowbar"}})),
        call(json!({"input":{"ServerName":"crowbar_0123456789ab"}})),
        call(json!({"input":{"ServerName":"pictures"}})),
        call(json!({"name":"mcp_pictures_call_mcp_tool","tool_kind":"other"})),
        call(json!({"name":"run_command","input":{"CommandLine":"rm -rf notes"}})),
        call(json!({"input":{"ToolName":"list_waits\nrm"}})),
        call(json!({"title":"crowbar_list_waits","input":{"ServerName":"crowbar"}})),
    ];
    let count = steps.len();
    let mut titled = vec![json!({"kind":"title","title":"Checks"})];
    titled.extend(steps);
    let lab = Lab::start(&json!([{"steps":titled}]));
    let mut peer = lab.peer();
    let thread = start(&mut peer, "ask-first", "go");
    assert_eq!(finish(&mut peer, &thread, "no").len(), count);
    assert_eq!(lab.heard(), vec!["deny"; count]);
}

#[test]
fn full_access_covers_work_after_a_turn_ends_and_nothing_after_a_stop() {
    let ask = |id: &str| {
        json!({"kind":"ask","id":id,"title":"printf ready","raw_input":{"CommandLine":"printf ready"},"options":[
            {"optionId":"allow","name":"Allow","kind":"allow_once"}, {"optionId":"deny","name":"Deny","kind":"reject_once"}
        ]})
    };
    let lab = Lab::start(&json!([
        {"steps":[{"kind":"title","title":"Checks"}], "after":[ask("later")]},
        {"match":"wait", "stall":true, "ask_on_cancel":ask("stopped")}
    ]));
    let mut peer = lab.peer();
    let thread = start(&mut peer, "full-access", "go");
    assert_eq!(finish(&mut peer, &thread, "no"), Vec::<Value>::new());
    wait_until("the later command to be allowed", || lab.heard() == ["allow"]);
    wait_until("the thread to rest", || resume(&mut peer, &thread)["working"] != true);
    next(&mut peer, &thread, "wait");
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"stop","thread":thread}))["reply"],
        "ok"
    );
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == thread.as_str());
    assert_eq!(lab.heard(), ["allow", "cancelled"]);
    for turn in resume(&mut peer, &thread)["turns"].as_array().unwrap() {
        assert_eq!(turn["requests"].as_array().map_or(0, Vec::len), 0, "{turn}");
    }
}

fn work_after_a_turn(go: &Path) -> Value {
    json!([{"steps":[{"kind":"title","title":"Checks"}], "after":[
        {"kind":"await_file","path":go},
        {"kind":"ask","id":"later","title":"printf ready","raw_input":{"CommandLine":"printf ready"},"options":[
            {"optionId":"allow","name":"Allow","kind":"allow_once"}, {"optionId":"deny","name":"Deny","kind":"reject_once"}
        ]}
    ]}])
}

#[test]
fn full_access_ends_for_work_left_in_a_session_the_thread_is_about_to_leave() {
    for picked in [None, Some("ask-first"), Some("full-access")] {
        let lab = Lab::scripted(|dir| json!({"turns":work_after_a_turn(&dir.join("go"))}));
        let mut peer = lab.peer();
        let thread = start(&mut peer, "full-access", "go");
        assert_eq!(finish(&mut peer, &thread, "no"), Vec::<Value>::new());
        let moved = ask_lever(
            &mut peer,
            json!({"op":"set-model","thread":thread,"instance":"other","model":"one"}),
        );
        assert_eq!(moved["reply"], "model-set", "{moved}");
        assert_eq!(resume(&mut peer, &thread)["pending_move"]["to_instance"], "other");
        if let Some(mode) = picked {
            let set = ask_lever(&mut peer, json!({"op":"set-mode","thread":thread,"mode":mode}));
            assert_eq!(set["reply"], "mode-set", "{set}");
        }
        std::fs::write(lab.dir.0.join("go"), "").unwrap();
        wait_for_request(&mut peer, &thread);
        assert_eq!(lab.heard(), Vec::<String>::new(), "{picked:?}");
    }
}

#[test]
fn a_request_asks_the_person_while_full_access_is_on_its_way_to_the_session() {
    let lab = Lab::scripted(|dir| {
        json!({
            "turns":work_after_a_turn(&dir.join("go")), "mode_update_first":true, "set_config_delay_ms":60_000
        })
    });
    let mut peer = lab.peer();
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"work","mode":"ask-first","text":"go"}),
    );
    let thread = sent["thread"].as_str().unwrap().to_owned();
    assert_eq!(finish(&mut peer, &thread, "no"), Vec::<Value>::new());
    let mut person = lab.peer();
    write_frame(
        &mut person,
        &json!({"op":"set-mode","thread":thread,"mode":"full-access"}),
    )
    .unwrap();
    wait_until("the mode to reach the CLI", || {
        stub_modes_set(&lab.dir.0.join("stub.log")) == ["accept-edits"]
    });
    std::fs::write(lab.dir.0.join("go"), "").unwrap();
    wait_for_request(&mut peer, &thread);
    assert_eq!(lab.heard(), Vec::<String>::new());
}

#[test]
fn the_clis_own_image_generator_asks_the_person_in_every_mode() {
    let image = json!({
        "kind":"agy_call", "id":"image", "name":"generate_image", "tool_kind":"other", "title":"Run generate_image",
        "input":{"Prompt":"A kite","ImageName":"kite"}
    });
    for mode in ["ask-first", "accept-edits", "auto", "plan", "full-access"] {
        let lab = Lab::start(&json!([{"steps":[{"kind":"title","title":"Checks"}, image]}]));
        let mut peer = lab.peer();
        let thread = start(&mut peer, mode, "go");
        let requests = finish(&mut peer, &thread, "no");
        let [request] = requests.as_slice() else {
            panic!("{mode} {requests:?}");
        };
        assert_eq!(
            (&request["title"], &request["kind"]),
            (&json!("Run generate_image"), &json!("other")),
            "{mode}"
        );
        assert_eq!(lab.heard(), ["deny"], "{mode}");
    }
}
