use super::*;

mod goals;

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
    fs::write(root.join("text"), "One\nTwo\nThree\nFour\nBetween copies\n").unwrap();
    let second = create(&mut person, &make("second"));
    let copies = json!([first["id"], second["id"]]);
    let compare = json!({"type":"compare","copies":copies});
    fs::write(working(&first).join("text"), "A\nTwo\nThree\nFour\nUncommitted\n").unwrap();
    fs::write(working(&second).join("text"), "One\nTwo\nC\nFour\nBetween copies\n").unwrap();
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
    let lock = root.join(".git/index.lock");
    fs::write(&lock, "busy").unwrap();
    assert_eq!(call(&mut person, &project, apply.clone())["reply"], "error");
    fs::remove_file(lock).unwrap();
    git(&root, &["add", "text"]);
    assert_eq!(call(&mut person, &project, apply.clone())["reply"], "error");
    fs::write(root.join(".git/index"), &index).unwrap();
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
fn an_older_copy_started_at_a_commit_can_use_the_recorded_revision_without_trusting_its_new_head() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let head = repo(&root);
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &root);
    let copy = create(
        &mut person,
        &json!({"op":"create-project-copy","project":project,"key":"edition","start":{"revision":head}}),
    );
    let working = working(&copy);
    fs::write(working.join("text"), "in the copy").unwrap();
    git(working, &["add", "text"]);
    git(working, &["commit", "-m", "Another edition"]);
    for path in ["text", "remove"] {
        fs::set_permissions(working.join(path), fs::Permissions::from_mode(0o644)).unwrap();
    }
    lever.kill_and_wait();
    let book = rusqlite::Connection::open(dir.0.join("state/recovery.db")).unwrap();
    assert_eq!(book.execute("DELETE FROM points WHERE id LIKE 'c-%'", []).unwrap(), 1);
    drop(book);
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&restarted.person);
    let copies = json!([copy["id"]]);
    let compared = call(&mut person, &project, json!({"type":"compare","copies":copies}));
    assert_eq!(compared["type"], "compared", "{compared}");
    assert!(compared["sources"][0]["basis"].as_str().unwrap().contains(&head));
    assert_eq!(compared["changes"].as_array().unwrap().len(), 1);
    assert!(compared["changes"][0]["detail"].as_str().unwrap().contains("-original"));
    assert!(compared["changes"][0]["blocked"].is_null());
    assert!(compared["changes"][0]["needs_person"].is_string());
    assert_eq!(fs::read(working.join("text")).unwrap(), b"in the copy");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"original");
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

#[test]
fn a_git_stash_rewrite_keeps_content_selectable_and_preserves_the_destination_permissions() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    repo(&root);
    fs::set_permissions(root.join("text"), fs::Permissions::from_mode(0o640)).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &root);
    let copy = create(
        &mut person,
        &json!({"op":"create-project-copy","project":project,"key":"edition"}),
    );
    let folder = working(&copy);
    let text = folder.join("text");
    assert_eq!(fs::metadata(&text).unwrap().mode() & 0o777, 0o600);
    fs::write(&text, "in the copy").unwrap();
    git(folder, &["stash"]);
    git(folder, &["stash", "pop"]);
    for name in ["text", "remove"] {
        fs::set_permissions(folder.join(name), fs::Permissions::from_mode(0o644)).unwrap();
    }
    let copies = json!([copy["id"]]);
    let compare = json!({"type":"compare","copies":copies});
    let shown = call(&mut person, &project, compare.clone());
    assert_eq!(shown["changes"].as_array().unwrap().len(), 1, "{shown}");
    let edit = &shown["changes"][0];
    assert_eq!(edit["path"], "text");
    assert!(edit["blocked"].is_null(), "{edit}");
    let selected = json!([edit["id"]]);
    let preview = call(
        &mut person,
        &project,
        json!({"type":"preview","copies":copies,"selected":selected}),
    );
    assert!(preview["digest"].is_string(), "{preview}");
    let apply = json!({"type":"apply","copies":copies,"selected":selected,"preview":preview["digest"]});
    for mode in [0o755, 0o664, 0o666, 0o400] {
        fs::set_permissions(&text, fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(call(&mut person, &project, apply.clone())["reply"], "error");
        let protected = call(&mut person, &project, compare.clone());
        assert!(protected["changes"][0]["blocked"].is_string(), "{protected}");
    }
    fs::set_permissions(&text, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(call(&mut person, &project, apply)["state"], "applied");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"in the copy");
    assert_eq!(fs::metadata(root.join("text")).unwrap().mode() & 0o777, 0o640);
}
