use super::*;

fn linked(peer: &mut UnixStream, project: &Value, goal: &Value, revision: u64, action: Value) -> Value {
    ask_lever(
        peer,
        json!({"op":"integrate-copies", "project":project,
        "goal":{"goal":goal,"expected_revision":revision}, "action":action}),
    )
}

fn selected_edits(view: &Value, copies: &Value, path: &str, lines: [u32; 2]) -> [Value; 2] {
    assert_eq!(view["type"], "compared", "{view}");
    let changes = view["changes"]
        .as_array()
        .unwrap_or_else(|| panic!("Missing changes in {view}"));
    assert_eq!(changes.iter().filter(|row| row["path"] == path).count(), 2, "{view}");
    [0, 1].map(|copy| {
        let line = lines[copy];
        let change = changes
            .iter()
            .find(|row| row["copy"] == copies[copy] && row["path"] == path && row["line"] == line)
            .unwrap_or_else(|| panic!("Missing edit to {path} line {line} in copy {copy} in {view}"));
        assert!(change["id"].is_string() && change["blocked"].is_null(), "{change}");
        change["id"].clone()
    })
}

#[track_caller]
fn stale_preview(reply: Value) {
    assert_eq!(reply["reply"], "error", "{reply}");
    assert_eq!(reply["code"], "project-changed", "{reply}");
    assert_eq!(reply["message"], crowbar_protocol::lever::INTEGRATION_STALE, "{reply}");
}

#[track_caller]
fn refused_goal(reply: Value) {
    assert_eq!(reply["reply"], "error", "{reply}");
    assert_eq!(reply["code"], "refused", "{reply}");
    assert!(
        reply["message"].as_str().is_some_and(|why| why.contains("goal")),
        "{reply}"
    );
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
    fs::write(working(&second).join("remove"), "competing").unwrap();
    let compare = json!({"type":"compare","copies":copies});
    let changes = linked(&mut drawer, &project, &goal, 1, compare.clone());
    assert_eq!(changes["type"], "compared", "{changes}");
    assert_eq!(changes["goal"]["thread"], thread, "{changes}");
    assert_eq!(changes["goal"]["stop_when"], "Wait before sharing", "{changes}");
    let preview = |selected: &[Value]| json!({"type":"preview","copies":copies,"selected":selected});
    let apply = |selected: &[Value], shown: &Value| json!({"type":"apply","copies":copies,"selected":selected,"preview":shown["digest"]});
    let competing = selected_edits(&changes, &copies, "remove", [1, 1]);
    let conflict = linked(&mut drawer, &project, &goal, 1, preview(&competing));
    assert_eq!(conflict["type"], "preview", "{conflict}");
    assert_eq!(conflict["files"][0]["path"], "remove", "{conflict}");
    assert!(
        conflict["files"][0]["conflict"]
            .as_str()
            .is_some_and(|why| !why.is_empty()),
        "{conflict}"
    );
    assert!(conflict["digest"].is_null(), "{conflict}");
    assert_eq!(fs::read(root.join("remove")).unwrap(), b"old");
    let initial = selected_edits(&changes, &copies, "text", [1, 3]);
    let old = linked(&mut person, &project, &goal, 1, preview(&initial));
    assert!(old["digest"].is_string(), "{old}");
    let before = ask_lever(&mut person, page.clone());
    assert_eq!(before["reply"], "project-goals", "{before}");
    assert!(
        before["status"][goal.as_str().unwrap()]["integration"].is_null(),
        "{before}"
    );
    let later = "One\nTwo\nThree\nFour\nLater\n";
    fs::write(root.join("text"), later).unwrap();
    stale_preview(linked(&mut drawer, &project, &goal, 1, apply(&initial, &old)));
    stale_preview(linked(&mut drawer, &project, &goal, 1, preview(&initial)));
    let fresh = linked(&mut drawer, &project, &goal, 1, compare.clone());
    assert_eq!(selected_edits(&fresh, &copies, "remove", [1, 1]), competing, "{fresh}");
    let chosen = selected_edits(&fresh, &copies, "text", [1, 3]);
    assert!(chosen.iter().all(|id| !initial.contains(id)), "{fresh}");
    let updated = linked(&mut drawer, &project, &goal, 1, preview(&chosen));
    assert!(updated["digest"].is_string(), "{updated}");
    assert_ne!(updated["digest"], old["digest"], "{updated}");
    stale_preview(linked(&mut person, &project, &goal, 1, apply(&chosen, &old)));
    let edit = ask_lever(
        &mut person,
        json!({"op":"change-goal","version":1,"project":project,"thread":thread,
        "key":format!("{:032x}",2),"change":{"kind":"edit","goal":goal,"expected_revision":1,"text":"Keep my new ending too"}}),
    );
    assert_eq!(edit["reply"], "goal-changed", "{edit}");
    refused_goal(linked(&mut drawer, &project, &goal, 1, apply(&chosen, &updated)));
    stale_preview(linked(&mut drawer, &project, &goal, 2, apply(&chosen, &updated)));
    stale_preview(call(&mut person, &project, apply(&chosen, &updated)));
    assert_eq!(fs::read_to_string(root.join("text")).unwrap(), later);
    let revised = linked(&mut person, &project, &goal, 2, compare.clone());
    assert_eq!(selected_edits(&revised, &copies, "text", [1, 3]), chosen, "{revised}");
    let shown = linked(&mut drawer, &project, &goal, 2, preview(&chosen));
    assert_eq!(shown["goal"]["text"], "Keep my new ending too", "{shown}");
    assert!(shown["digest"].is_string(), "{shown}");
    assert_ne!(shown["digest"], updated["digest"], "{shown}");
    let saved = linked(&mut person, &project, &goal, 2, apply(&chosen, &shown));
    assert_eq!(saved["state"], "applied", "{saved}");
    assert_eq!(saved["goal"]["revision"], 2, "{saved}");
    assert_eq!(saved["written"], json!(["text"]), "{saved}");
    assert_eq!(saved["sources"].as_array().map(Vec::len), Some(2), "{saved}");
    assert_eq!(saved["selected"].as_array().map(Vec::len), Some(2), "{saved}");
    for id in &chosen {
        assert!(
            saved["selected"].as_array().unwrap().iter().any(|row| row["id"] == *id),
            "{saved}"
        );
    }
    assert!(saved["check"].is_null(), "{saved}");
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
    stale_preview(linked(&mut drawer, &project, &goal, 2, apply(&chosen, &shown)));
    let history = call(&mut person, &project, json!({"type":"history"}));
    assert_eq!(history["receipts"].as_array().map(Vec::len), Some(1), "{history}");
    assert_eq!(history["receipts"][0]["goal"]["goal"], goal);
    let stopped = ask_lever(
        &mut person,
        json!({"op":"change-goal","version":1,"project":project,
        "thread":thread,"key":format!("{:032x}",3),"change":{"kind":"stop","goal":goal,"expected_revision":2}}),
    );
    assert_eq!(stopped["reply"], "goal-changed", "{stopped}");
    refused_goal(linked(&mut person, &project, &goal, 3, compare));
    refused_goal(linked(&mut drawer, &project, &goal, 2, inspect));
    let receipt = call(&mut person, &project, review.clone());
    assert_eq!(receipt["receipt"]["goal"]["current_revision"], 3, "{receipt}");
    assert_eq!(receipt["receipt"]["goal"]["state"], "stopped");
    assert_eq!(receipt["verified"], false);
    assert_eq!(receipt["checks"], json!([]));
    assert!(receipt["recovery"]["digest"].is_string(), "{receipt}");
    fs::write(root.join("text"), "A\nTwo\nC\nFour\nNewer\n").unwrap();
    let stale = json!({"type":"recover","point":point,"preview":receipt["recovery"]["digest"]});
    stale_preview(call(&mut person, &project, stale));
    let result = call(&mut person, &project, review);
    assert_eq!(result["current"], false, "{result}");
    assert!(result["recovery"]["digest"].is_string(), "{result}");
    let fresh = json!({"type":"recover","point":point,"preview":result["recovery"]["digest"]});
    let restored = call(&mut drawer, &project, fresh);
    assert_eq!(restored["state"], "recovered", "{restored}");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"One\nTwo\nThree\nFour\nNewer\n");
    assert_eq!(fs::read(working(&first).join("remove")).unwrap(), b"unique");
    assert_eq!(fs::read(working(&second).join("remove")).unwrap(), b"competing");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(ask_lever(&mut person, page)["goals"][0]["state"], "stopped");
}
