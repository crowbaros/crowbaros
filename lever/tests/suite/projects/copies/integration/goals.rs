use super::*;

fn linked(peer: &mut UnixStream, project: &Value, goal: &Value, revision: u64, action: Value) -> Value {
    ask_lever(
        peer,
        json!({"op":"integrate-copies", "project":project,
        "goal":{"goal":goal,"expected_revision":revision}, "action":action}),
    )
}

fn conversation(person: &mut UnixStream, project: &Value, root: &Path) -> (String, Value) {
    let sent = ask_lever(
        person,
        json!({"op":"send","project":project,"conversation":project,
        "draft_key":"book","cwd":root,"mode":"full-access","text":"Prepare the chapter"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    assert_eq!(text_of(&turn_events(person, &thread, 1)), "Ready.");
    let add = ask_lever(
        person,
        json!({"op":"change-goal","version":1,"project":project,"thread":thread,
        "key":format!("{:032x}",1),"change":{"kind":"add","turn":1,"text":"Combine the edits",
            "done_when":"Check both edits","stop_when":"Wait before sharing"}}),
    );
    assert_eq!(add["reply"], "goal-changed", "{add}");
    (thread, add["goal"]["goal"].clone())
}

#[test]
fn goal_integration_tracks_only_the_selected_revision_and_resumes_at_one_recovery_point() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let head = repo(&root);
    fs::write(root.join("text"), "One\nTwo\nThree\nFour\nFive\n").unwrap();
    let index = fs::read(root.join(".git/index")).unwrap();
    let script = write_script(
        &dir.0,
        &json!({"modes":true,"turns":[
            {"match":"Prepare the chapter","steps":[{"kind":"text","text":"Ready."}]}
        ]}),
    );
    let start = || {
        Stub::opencode(&script)
            .lever_args(&["--cgroup-dir", dir.0.join("no-cgroups").to_str().unwrap()])
            .start(&dir.0, my_uid())
    };
    let mut lever = start();
    let mut drawer = handshake(&lever.surface);
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &root);
    let (thread, goal) = conversation(&mut person, &project, &root);
    let page = json!({"op":"project-goals","version":1,"project":project,"thread":thread});
    let make = |key| json!({"op":"create-project-copy","project":project,"key":key});
    let first = create(&mut person, &make("opening"));
    let second = create(&mut person, &make("middle"));
    let copies = json!([first["id"], second["id"]]);
    fs::write(working(&first).join("text"), "A\nTwo\nThree\nFour\nFive\n").unwrap();
    fs::write(working(&second).join("text"), "One\nTwo\nC\nFour\nFive\n").unwrap();
    fs::write(working(&first).join("remove"), "unique").unwrap();
    let compare = json!({"type":"compare","copies":copies});
    let changes = linked(&mut drawer, &project, &goal, 1, compare.clone());
    assert_eq!(changes["type"], "compared", "{changes}");
    assert_eq!(changes["goal"]["thread"], thread);
    assert_eq!(changes["goal"]["stop_when"], "Wait before sharing");
    let chosen: Vec<_> = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|change| change["path"] == "text")
        .map(|change| change["id"].clone())
        .collect();
    assert_eq!(chosen.len(), 2);
    let preview = json!({"type":"preview","copies":copies,"selected":chosen});
    let apply = |shown: &Value| json!({"type":"apply","copies":copies,"selected":chosen,"preview":shown["digest"]});
    let old = linked(&mut person, &project, &goal, 1, preview.clone());
    assert!(old["digest"].is_string(), "{old}");
    assert!(ask_lever(&mut person, page.clone())["status"][goal.as_str().unwrap()]["integration"].is_null());
    let later = "One\nTwo\nThree\nFour\nLater\n";
    fs::write(root.join("text"), later).unwrap();
    assert_eq!(linked(&mut drawer, &project, &goal, 1, apply(&old))["reply"], "error");
    let updated = linked(&mut drawer, &project, &goal, 1, preview.clone());
    assert!(updated["digest"].is_string());
    let edit = ask_lever(
        &mut person,
        json!({"op":"change-goal","version":1,"project":project,"thread":thread,
        "key":format!("{:032x}",2),"change":{"kind":"edit","goal":goal,"expected_revision":1,"text":"Keep my new ending too"}}),
    );
    assert_eq!(edit["reply"], "goal-changed", "{edit}");
    for revision in [1, 2] {
        assert_eq!(
            linked(&mut drawer, &project, &goal, revision, apply(&updated))["reply"],
            "error"
        );
    }
    assert_eq!(call(&mut person, &project, apply(&updated))["reply"], "error");
    assert_eq!(fs::read_to_string(root.join("text")).unwrap(), later);
    let shown = linked(&mut drawer, &project, &goal, 2, preview);
    assert_eq!(shown["goal"]["text"], "Keep my new ending too");
    let saved = linked(&mut person, &project, &goal, 2, apply(&shown));
    assert_eq!(saved["state"], "applied", "{saved}");
    assert_eq!(saved["goal"]["revision"], 2);
    assert_eq!(saved["sources"].as_array().unwrap().len(), 2);
    assert!(saved["check"].is_null());
    let point = &saved["point"];
    let inspect = json!({"type":"inspect","point":point});
    let review = json!({"type":"review","point":point});
    let merged = "A\nTwo\nC\nFour\nLater\n";
    assert_eq!(fs::read_to_string(root.join("text")).unwrap(), merged);
    assert_eq!(fs::read(root.join("remove")).unwrap(), b"old");
    lever.kill_and_wait();
    let restarted = start();
    let mut person = handshake(&restarted.person);
    let mut drawer = handshake(&restarted.surface);
    let goals = ask_lever(&mut person, page.clone());
    assert_eq!(goals["goals"][0]["state"], "open", "{goals}");
    assert_eq!(
        goals["status"][goal.as_str().unwrap()]["integration"],
        json!({"point": point, "revision":2})
    );
    let view = linked(&mut drawer, &project, &goal, 2, inspect.clone());
    assert_eq!(view["type"], "inspection", "{view}");
    assert_eq!(view["current"], true);
    assert_eq!(view["verified"], false);
    assert!(view["recovery"].is_null());
    assert_eq!(linked(&mut drawer, &project, &goal, 2, apply(&shown))["reply"], "error");
    let history = call(&mut person, &project, json!({"type":"history"}));
    assert_eq!(history["receipts"].as_array().unwrap().len(), 1);
    assert_eq!(history["receipts"][0]["goal"]["goal"], goal);
    let stopped = ask_lever(
        &mut person,
        json!({"op":"change-goal","version":1,"project":project,
        "thread":thread,"key":format!("{:032x}",3),"change":{"kind":"stop","goal":goal,"expected_revision":2}}),
    );
    assert_eq!(stopped["reply"], "goal-changed", "{stopped}");
    assert_eq!(linked(&mut person, &project, &goal, 3, compare)["reply"], "error");
    assert_eq!(linked(&mut drawer, &project, &goal, 2, inspect)["reply"], "error");
    let receipt = call(&mut person, &project, review.clone());
    assert_eq!(receipt["receipt"]["goal"]["current_revision"], 3, "{receipt}");
    assert_eq!(receipt["receipt"]["goal"]["state"], "stopped");
    assert_eq!(receipt["verified"], false);
    assert_eq!(receipt["checks"], json!([]));
    assert!(receipt["recovery"]["digest"].is_string());
    fs::write(root.join("text"), "A\nTwo\nC\nFour\nNewer\n").unwrap();
    let stale = json!({"type":"recover","point":point,"preview":receipt["recovery"]["digest"]});
    assert_eq!(call(&mut person, &project, stale)["reply"], "error");
    let result = call(&mut person, &project, review);
    assert_eq!(result["current"], false);
    let fresh = json!({"type":"recover","point":point,"preview":result["recovery"]["digest"]});
    assert_eq!(call(&mut drawer, &project, fresh)["state"], "recovered");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"One\nTwo\nThree\nFour\nNewer\n");
    assert_eq!(fs::read(working(&first).join("remove")).unwrap(), b"unique");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(ask_lever(&mut person, page)["goals"][0]["state"], "stopped");
}
