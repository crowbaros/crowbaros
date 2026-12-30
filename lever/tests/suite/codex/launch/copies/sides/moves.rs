use super::*;

fn direct_fork(dir: &Path) -> (RunningLever, UnixStream, String, Value, PathBuf) {
    let (lever, parent, cwd, copy) = direct_parent(dir);
    let mut peer = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let side = beside(&mut drawer, direct_question(&mut peer, &parent));
    finished(&mut peer, &side);
    let promoted = call(&mut peer, json!({"op":"promote-side","thread":side,"parent":parent}));
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    let fork = call(&mut peer, json!({"op":"fork-thread","thread":side,"key":"edition"}));
    assert_eq!(fork["reply"], "forked", "{fork}");
    let thread = fork["thread"].as_str().unwrap().to_owned();
    (lever, peer, thread, copy, cwd)
}

fn movement(thread: &str, from: &Path, to: &Path) -> Value {
    json!({"op":"move-to-project","thread":thread,"turns":1,
        "from":{"project":null,"cwd":from},"to":{"project":null,"cwd":to}})
}

fn alternate_path(copy: &Value) -> PathBuf {
    let root = copy_path(copy);
    root.parent()
        .unwrap()
        .join(".")
        .join(root.file_name().unwrap())
        .join("Notes")
}

#[test]
fn a_different_spelling_of_a_shared_forks_folder_keeps_its_original_limits() {
    let dir = TempDir::new();
    let (_lever, mut peer, fork, copy, cwd) = direct_fork(&dir.0);
    let alternate = alternate_path(&copy);
    let moved = call(&mut peer, movement(&fork, &cwd, &alternate));
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    assert_eq!(resume(&mut peer, &fork)["cwd"], json!(alternate));
    let denied = json!([{"folder":copy["source"]["path"],"allowed":["desk"]}]);
    set_limits(&mut peer, &json!([]), &denied);
    let blocked = follow(&mut peer, &fork, "Withhold this");
    assert_eq!(blocked["code"], "refused", "{blocked}");
    assert_eq!(turn_count(&mut peer, &fork), 1);
    set_limits(&mut peer, &denied, &json!([]));
    assert_eq!(follow(&mut peer, &fork, "Continue")["turn"], 2);
    assert_eq!(turn_done(&mut peer, &fork, 2)["state"], "done");
}

#[test]
fn moving_a_shared_fork_to_an_equivalent_path_keeps_cleanup_away_while_it_works() {
    let dir = TempDir::new();
    let (_lever, mut peer, fork, copy, cwd) = direct_fork(&dir.0);
    let moved = call(&mut peer, movement(&fork, &cwd, &alternate_path(&copy)));
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    let review = json!({"op":"review-copies","type":"copy","project":copy["project"],"id":copy["id"]});
    protects_working_copy(&mut peer, &fork, review, &cwd);
}

#[test]
fn changing_the_spelling_cannot_adopt_a_replaced_shared_fork_folder() {
    let dir = TempDir::new();
    let (_lever, mut peer, fork, copy, cwd) = direct_fork(&dir.0);
    fs::rename(&cwd, dir.0.join("old-notes")).unwrap();
    fs::create_dir(&cwd).unwrap();
    let moved = call(&mut peer, movement(&fork, &cwd, &alternate_path(&copy)));
    assert_eq!(moved["code"], "project-error", "{moved}");
    assert_eq!(resume(&mut peer, &fork)["cwd"], json!(cwd));
    assert_eq!(follow(&mut peer, &fork, "Withhold this")["code"], "project-error");
}

#[test]
fn a_shared_fork_checks_the_copy_it_moves_into_and_ignores_the_one_it_left() {
    let dir = TempDir::new();
    let (lever, mut peer, fork, copy, cwd) = direct_fork(&dir.0);
    let next = dir.0.join("Next");
    fs::create_dir(&next).unwrap();
    let project = open(&mut peer, &next);
    let other = prepared(&mut peer, &project);
    let destination = copy_path(&other);
    let moved = call(&mut peer, movement(&fork, &cwd, destination));
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    assert_eq!(resume(&mut peer, &fork)["copy_id"], other["id"]);
    assert_unowned(&lever, &fork);
    let denied = json!([{"folder":next,"allowed":["desk"]}]);
    set_limits(&mut peer, &json!([]), &denied);
    let blocked = follow(&mut peer, &fork, "Withhold this");
    assert_eq!(blocked["code"], "refused", "{blocked}");
    let old = json!([{"folder":copy["source"]["path"],"allowed":["desk"]}]);
    set_limits(&mut peer, &denied, &old);
    assert_eq!(follow(&mut peer, &fork, "Continue")["turn"], 2);
    assert_eq!(turn_done(&mut peer, &fork, 2)["state"], "done");
}

#[test]
fn moving_a_fork_from_its_own_copy_to_a_shared_copy_uses_the_destination_fingerprint() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let (lever, mut peer, project, parent, _) = launch_copy_parent(&dir.0, Vec::new(), &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    let side = beside(
        &mut drawer,
        ask(&project, &resume(&mut peer, &parent), 1, "Check the book"),
    );
    finished(&mut peer, &side);
    assert_eq!(
        call(&mut peer, json!({"op":"promote-side","thread":side,"parent":parent}))["reply"],
        "ok"
    );
    let fork = call(&mut peer, json!({"op":"fork-thread","thread":side,"key":"edition"}));
    let thread = fork["thread"].as_str().unwrap();
    let own = prepared(&mut peer, &project);
    let choose = json!({"op":"choose-fork-copy","thread":thread,"project":project,"copy":own["id"],"original":false});
    assert_eq!(call(&mut peer, choose)["reply"], "fork-folder");
    let other = call(
        &mut peer,
        json!({"op":"create-project-copy","project":project,"key":"second"}),
    );
    let destination = copy_path(&other["copy"]);
    let mut moved = movement(thread, copy_path(&own), destination);
    moved["from"]["project"] = json!(project);
    moved["from"]["folder_identity"] = json!({(root.to_str().unwrap()):own["source"]["identity"]});
    let undo = json!({"op":"move-to-project","thread":thread,"turns":2,"from":moved["to"],"to":moved["from"]});
    let reply = call(&mut peer, moved);
    assert_eq!(reply["reply"], "project-saved", "{reply}");
    assert_unowned(&lever, thread);
    assert_eq!(resume(&mut peer, thread)["copy_id"], other["copy"]["id"]);
    let sent = follow(&mut peer, thread, "Continue in this copy");
    assert_eq!(sent["turn"], 2, "{sent}");
    let turn = turn_done(&mut peer, thread, 2);
    assert_eq!(turn["state"], "done", "{turn}");
    let restored = call(&mut peer, undo);
    assert_eq!(restored["reply"], "project-saved", "{restored}");
    assert_eq!(resume(&mut peer, thread)["copy_id"], own["id"]);
    assert_eq!(follow(&mut peer, thread, "Check the original copy")["turn"], 3);
    assert_eq!(turn_done(&mut peer, thread, 3)["state"], "done");
}
