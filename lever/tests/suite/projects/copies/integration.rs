use super::*;

fn call(peer: &mut UnixStream, project: &Value, action: Value) -> Value {
    ask_lever(peer, json!({"op":"integrate-copies","project":project,"action":action}))
}

#[test]
fn the_drawer_and_terminal_can_bring_back_parts_of_two_git_copies_and_recover_after_restart() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let head = repo(&root);
    fs::write(root.join("text"), "One\nTwo\nThree\nFour\nFive\n").unwrap();
    git(&root, &["add", "text"]);
    fs::write(root.join("text"), "One\nTwo\nThree\nFour\nUncommitted\n").unwrap();
    let index = fs::read(root.join(".git/index")).unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut person, &root);
    let make = |key| json!({"op":"create-project-copy","project":project,"key":key});
    let first = create(&mut person, &make("first"));
    let second = create(&mut person, &make("second"));
    let copies = json!([first["id"], second["id"]]);
    let compare = json!({"type":"compare","copies":copies});
    fs::write(working(&first).join("text"), "A\nTwo\nThree\nFour\nUncommitted\n").unwrap();
    fs::write(working(&second).join("text"), "One\nTwo\nC\nFour\nUncommitted\n").unwrap();
    fs::write(working(&second).join("remove"), "unselected").unwrap();
    fs::write(root.join("text"), "One\nTwo\nThree\nFour\nLater\n").unwrap();
    let view = call(&mut drawer, &project, compare.clone());
    assert_eq!(view["reply"], "copy-integration", "{view}");
    assert_eq!(view["type"], "compared");
    let selected: Vec<_> = view["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["path"] == "text")
        .map(|change| change["id"].clone())
        .collect();
    assert_eq!(selected.len(), 2);
    let preview = call(
        &mut person,
        &project,
        json!({"type":"preview","copies":copies,"selected":selected}),
    );
    assert!(preview["digest"].is_string(), "{preview}");
    let apply = json!({"type":"apply","copies":copies,"selected":selected,"preview":preview["digest"]});
    fs::write(working(&first).join("text"), "a new proposal").unwrap();
    assert_eq!(call(&mut person, &project, apply.clone())["reply"], "error");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"One\nTwo\nThree\nFour\nLater\n");
    fs::write(working(&first).join("text"), "A\nTwo\nThree\nFour\nUncommitted\n").unwrap();
    let saved = call(&mut drawer, &project, apply.clone());
    assert_eq!(saved["state"], "applied", "{saved}");
    assert_eq!(saved["destination"]["path"], json!(root));
    assert_eq!(saved["written"], json!(["text"]));
    assert!(saved["check"].is_null());
    assert_eq!(fs::read(root.join("text")).unwrap(), b"A\nTwo\nC\nFour\nLater\n");
    assert_eq!(fs::read(root.join("remove")).unwrap(), b"old");
    assert_eq!(fs::read(working(&second).join("remove")).unwrap(), b"unselected");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    lever.kill_and_wait();
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&restarted.person);
    assert_eq!(call(&mut person, &project, apply)["reply"], "error");
    let history = call(&mut person, &project, json!({"type":"history"}));
    assert_eq!(history["receipts"].as_array().unwrap().len(), 1);
    let point = &saved["point"];
    assert_eq!(history["receipts"][0]["point"], *point);
    let result = call(&mut person, &project, json!({"type":"review","point":point}));
    for field in [
        "point",
        "project",
        "destination",
        "sources",
        "selected",
        "state",
        "written",
        "check",
    ] {
        assert_eq!(result["receipt"][field], saved[field]);
    }
    let undo = json!({"type":"recover","point":point,"preview":result["recovery"]["digest"]});
    assert_eq!(call(&mut person, &project, undo.clone())["state"], "recovered");
    assert_eq!(call(&mut person, &project, undo)["reply"], "error");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"One\nTwo\nThree\nFour\nLater\n");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    let fresh = call(&mut person, &project, compare);
    assert_eq!(fresh["changes"], view["changes"]);
}

#[test]
fn the_preview_is_bound_to_the_folder_and_selection_and_does_not_accept_paths_or_commands() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &root);
    let copy = create(
        &mut person,
        &json!({"op":"create-project-copy","project":project,"key":"version"}),
    );
    let ids = json!([copy["id"]]);
    let file = working(&copy).join("page");
    fs::write(&file, "one").unwrap();
    fs::write(working(&copy).join("cover"), b"\0picture").unwrap();
    let comparison = call(&mut person, &project, json!({"type":"compare","copies":ids}));
    assert_eq!(comparison["changes"].as_array().unwrap().len(), 2);
    let selected = json!([comparison["changes"][0]["id"]]);
    let other = json!([comparison["changes"][1]["id"]]);
    let shown = call(
        &mut person,
        &project,
        json!({"type":"preview","copies":ids,"selected":selected}),
    );
    let digest = &shown["digest"];
    assert!(digest.is_string(), "{shown}");
    for action in [
        json!({"type":"compare","copies":ids,"destination":root}),
        json!({"type":"compare","copies":[file]}),
        json!({"type":"compare","copies":[copy["id"],copy["id"]]}),
        json!({"type":"preview","copies":ids,"selected":[]}),
        json!({"type":"apply","copies":ids,"selected":other,"preview":digest}),
        json!({"type":"apply","copies":ids,"selected":selected,"preview":digest,"command":"touch extra"}),
        json!({"type":"apply","copies":ids,"selected":selected,"preview":digest,"force":true}),
        json!({"type":"apply","copies":ids,"selected":selected,"preview":digest,"parent":"invented"}),
        json!({"type":"check","point":"invented","script":"touch extra","revision":"old"}),
    ] {
        let blocked = call(&mut person, &project, action);
        assert_eq!(blocked["reply"], "error", "{blocked}");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }
}
