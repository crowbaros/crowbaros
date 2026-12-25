use super::*;

#[test]
fn deleting_a_caller_releases_its_reserved_copy_without_losing_the_branch_or_edits() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    repo(&root);
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let mut person = handshake(&lever.surface);
    let project = open(&mut person, &root);
    let caller = send_in_mode(&mut peer, &root, "workspace-write", "Private conversation");
    wait_for_project(&mut person, &caller, &project);
    let args = json!({"project":project,"workspace":{"type":"copy","branch":"proof"},
        "message":"Read page one","request_id":"review","instance":"fixture","mode":"read-only"});
    let n = send_calls(&dir.0, &mut peer, &caller, json!([launch(args)]));
    let prepare = approval(&mut peer, "Prepare a separate project copy?", &["New branch    proof"]);
    assert_eq!(answer(&mut person, &caller, &prepare, "once")["reply"], "ok");
    let card = approval(&mut peer, "Start an independent thread?", &["Git branch    proof"]);
    assert_eq!(answer(&mut person, &caller, &card, "no")["reply"], "ok");
    assert!(tool_results(&mut peer, &caller, n)["replies"][0]["error"].is_string());
    let copy = copies(&mut person, &project)[0]["copy"].clone();
    let path = copy_path(&copy);
    fs::write(path.join("draft"), "keep").unwrap();
    let claim = request(
        json!({"project":project,"workspace":{"type":"existing_copy","id":copy["id"]},
        "request_id":"recover"}),
    );
    assert_eq!(call(&mut person, claim.clone())["reply"], "error");
    assert_eq!(
        call(&mut person, json!({"op":"delete","thread":caller}))["reply"],
        "deleted"
    );
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut person = handshake(&restarted.person);
    let opened = call(&mut person, claim.clone());
    assert_eq!(opened["copy_id"], copy["id"], "{opened}");
    assert_eq!(call(&mut person, claim), opened);
    assert_eq!(copies(&mut person, &project).len(), 1);
    assert_eq!(git(path, &["branch", "--show-current"]), "proof");
    assert_eq!(fs::read(path.join("draft")).unwrap(), b"keep");
}

#[test]
fn a_reserved_copy_stays_with_its_caller_across_a_restart_and_a_change_of_choices() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let (mut lever, mut peer, caller) = delegate_parent_in(&dir.0, Vec::new(), &root);
    let project = open(&mut peer, &root);
    wait_for_project(&mut peer, &caller, &project);
    let other = send_in_mode(&mut peer, &root, "unrestricted", "Another thread");
    let original = json!({"project":project,"workspace":{"type":"copy"},
        "request_id":"work","model":"no-such-model","instance":"fixture"});
    let n = send_calls(&dir.0, &mut peer, &caller, json!([launch(original.clone())]));
    assert!(tool_results(&mut peer, &caller, n)["replies"][0]["error"].is_string());
    let copy = copies(&mut peer, &project)[0]["copy"].clone();
    let path = copy_path(&copy);
    fs::write(path.join("draft"), "keep").unwrap();
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let claim = json!({"project":project,"workspace":{"type":"existing_copy","id":copy["id"]},
        "request_id":"recover"});
    let by_path = json!({"project":project,"workspace":{"type":"existing_copy","path":path}});
    for args in [&claim, &by_path] {
        let denied = call(&mut peer, request(args.clone()));
        assert_eq!(denied["reply"], "error", "{denied}");
    }
    let n = send_calls(
        &dir.0,
        &mut peer,
        &other,
        json!([launch(claim.clone()), launch(by_path.clone())]),
    );
    let denied = tool_results(&mut peer, &other, n);
    for reply in denied["replies"].as_array().unwrap() {
        assert!(reply["error"].is_string(), "{denied}");
    }
    assert_eq!(list(&mut peer).len(), 2);
    let n = send_calls(
        &dir.0,
        &mut peer,
        &caller,
        json!([launch(claim.clone()), launch(claim)]),
    );
    let result = tool_results(&mut peer, &caller, n);
    let receipt = &result["replies"][0];
    assert_eq!(receipt["copy_id"], copy["id"], "{result}");
    assert_eq!(*receipt, result["replies"][1]);
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":receipt["thread_id"]}))["reply"],
        "deleted"
    );
    let n = send_calls(&dir.0, &mut peer, &caller, json!([launch(original)]));
    let closed = tool_results(&mut peer, &caller, n);
    assert!(closed["replies"][0]["error"].is_string(), "{closed}");
    let next = call(&mut peer, request(by_path));
    assert_eq!(next["copy_id"], copy["id"], "{next}");
    assert_eq!(copies(&mut peer, &project).len(), 1);
    assert_eq!(fs::read(path.join("draft")).unwrap(), b"keep");
}

#[test]
fn direct_starts_cannot_enter_a_reserved_or_owned_copy_through_its_path_an_alias_or_a_subfolder() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir_all(root.join("Notes")).unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let failed = request(
        json!({"project":project,"request_id":"work","workspace":{"type":"copy"},
        "model":"no-such-model","instance":"fixture"}),
    );
    assert_eq!(call(&mut peer, failed)["code"], "invalid-model");
    let copy = copies(&mut peer, &project)[0]["copy"].clone();
    let path = copy_path(&copy);
    let alias = dir.0.join("Reader");
    symlink(path, &alias).unwrap();
    let nested = path.join("Notes");
    let nested_project = open(&mut peer, &nested);
    let check = |peer: &mut UnixStream, count| {
        for cwd in [path, &nested, &alias, &alias.join("Notes")] {
            let direct = json!({"op":"send","cwd":cwd,"text":"Do not start","instance":"fixture"});
            let denied = call(peer, direct);
            assert_eq!(denied["reply"], "error", "{denied}");
            let launch = request(json!({"cwd":cwd,"message":"Do not start"}));
            assert_eq!(call(peer, launch)["reply"], "error");
        }
        let direct = json!({"op":"send","project":nested_project,"cwd":nested,"text":"Do not start"});
        assert_eq!(call(peer, direct)["reply"], "error");
        let launch = request(json!({"project":nested_project,"workspace":{"type":"root"}}));
        assert_eq!(call(peer, launch)["reply"], "error");
        assert_eq!(list(peer).len(), count);
        assert!(!dir.0.join("opened").exists());
        assert!(!dir.0.join("parent-prompts").exists());
    };
    check(&mut peer, 0);
    let recover = request(json!({"project":project,"request_id":"recover",
        "workspace":{"type":"existing_copy","id":copy["id"]}}));
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER hold_reservation BEFORE UPDATE OF preparing_copy ON launch_requests
         WHEN OLD.preparing_copy IS NOT NULL BEGIN SELECT RAISE(ABORT, 'busy'); END;",
    )
    .unwrap();
    let refused = call(&mut peer, recover.clone());
    assert_eq!(refused["reply"], "error", "{refused}");
    check(&mut peer, 0);
    db.execute_batch("DROP TRIGGER hold_reservation").unwrap();
    let owner = call(&mut peer, recover);
    assert_eq!(owner["copy_id"], copy["id"], "{owner}");
    check(&mut peer, 1);
    let id = owner["thread_id"].as_str().unwrap();
    let sent = call(&mut peer, json!({"op":"send","thread":id,"text":"Continue"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    finished(&mut peer, id);
    assert_eq!(
        fs::read_to_string(dir.0.join("parent-prompts")).unwrap(),
        "[\"Continue\"]\n"
    );
}

#[test]
fn a_direct_thread_cannot_follow_a_redirected_alias_into_an_owned_copy() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let other = dir.0.join("Notes");
    let alias = dir.0.join("Reader");
    fs::create_dir_all(root.join("Notes")).unwrap();
    fs::create_dir(&other).unwrap();
    symlink(&other, &alias).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let direct = send_in_mode(&mut peer, &alias, "read-only", "Read here");
    let owner = call(
        &mut peer,
        request(json!({"project":project,"workspace":{"type":"copy"}})),
    );
    let nested = Path::new(owner["cwd"].as_str().unwrap()).join("Notes");
    fs::remove_file(&alias).unwrap();
    symlink(&nested, &alias).unwrap();
    let follow = json!({"op":"send","thread":direct,"text":"Read again"});
    let denied = call(&mut peer, follow.clone());
    assert_eq!(denied["code"], "project-error", "{denied}");
    assert_eq!(resume(&mut peer, &direct)["turns"].as_array().unwrap().len(), 1);
    fs::remove_file(&alias).unwrap();
    symlink(&other, &alias).unwrap();
    let sent = call(&mut peer, follow);
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(turn_events(&mut peer, &direct, 2).last().unwrap()["event"], "done");
}

#[test]
fn project_creation_cannot_occupy_an_unpublished_copy_or_an_unknown_staging_folder() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let thread = send_in_mode(&mut peer, &root, "read-only", "Read the draft");
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    let alias = dir.0.join("Copies");
    symlink(path.parent().unwrap(), &alias).unwrap();
    let staged = path.with_file_name(format!(".preparing-{}", copy["id"].as_str().unwrap()));
    fs::rename(path, &staged).unwrap();
    for target in [path, &alias.join(".preparing-unknown"), &staged.join("Child")] {
        for request in [
            json!({"op":"make-project","thread":thread,"path":target}),
            json!({"op":"open-project","create":true,"path":target}),
        ] {
            let result = call(&mut peer, request);
            assert_eq!(result["reply"], "error", "{result}");
            assert!(!target.exists(), "{result}");
        }
    }
    assert_eq!(prepared(&mut peer, &project), copy);
    assert!(path.is_dir());
}

#[test]
fn making_the_current_copy_a_project_cannot_silently_release_its_session_or_ownership() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    fs::write(dir.0.join("record-folders"), "").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let work = request(
        json!({"project":project,"request_id":"chapter","title":"Chapter","message":"Read the draft",
        "workspace":{"type":"copy"}}),
    );
    let owner = call(&mut peer, work.clone());
    let id = owner["thread_id"].as_str().unwrap();
    let path = Path::new(owner["cwd"].as_str().unwrap());
    finished(&mut peer, id);
    let saved = dir.0.join("saved");
    fs::rename(path, &saved).unwrap();
    let result = call(&mut peer, json!({"op":"make-project","thread":id,"path":path}));
    assert_eq!(result["reply"], "error", "{result}");
    assert!(!path.exists());
    symlink(&root, path).unwrap();
    let result = call(&mut peer, json!({"op":"make-project","thread":id,"path":path}));
    assert_eq!(result["reply"], "error", "{result}");
    assert_eq!(resume(&mut peer, id)["copy_id"], owner["copy_id"]);
    fs::remove_file(path).unwrap();
    fs::rename(&saved, path).unwrap();
    let added = call(
        &mut peer,
        json!({"op":"add-project-folder","project":project,"path":path}),
    );
    assert_eq!(added["reply"], "project-saved", "{added}");
    let before = resume(&mut peer, id);
    let alias = dir.0.join("Reader");
    symlink(path, &alias).unwrap();
    let nested = alias.join("New");
    let result = call(&mut peer, json!({"op":"make-project","thread":id,"path":nested}));
    assert_eq!(result["reply"], "error", "{result}");
    assert!(!nested.exists(), "{result}");
    for folder in [path, &alias] {
        let result = call(&mut peer, json!({"op":"make-project","thread":id,"path":folder}));
        assert_eq!(result["reply"], "error", "{result}");
        assert_eq!(resume(&mut peer, id)["copy_id"], before["copy_id"]);
        assert_eq!(list(&mut peer)[0]["copy_id"], owner["copy_id"]);
        assert_eq!(call(&mut peer, work.clone())["thread_id"], id);
    }
    let sent = call(&mut peer, json!({"op":"send","thread":id,"text":"Continue"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(turn_events(&mut peer, id, 2).last().unwrap()["event"], "done");
    let sessions = observed(&dir.0);
    assert_eq!(
        sessions.iter().filter(|f| f[0] == "thread/start" && f[1] == id).count(),
        1,
        "{sessions:?}"
    );
}

#[test]
fn side_is_refused_for_a_thread_in_a_managed_copy_and_leaves_it_untouched() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(book.join("text"), "book").unwrap();
    for flag in ["full", "with-forks"] {
        fs::write(dir.0.join(flag), "").unwrap();
    }
    fs::write(dir.0.join("workspace"), "example").unwrap();
    let lever = start(&dir.0);
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut drawer, &book);
    let receipt = call(
        &mut drawer,
        request(
            json!({"project":project,"request_id":"work","title":"Book notes","instance":"fixture",
            "workspace":{"type":"copy"},"message":"Read the book"}),
        ),
    );
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let parent = receipt["thread_id"].as_str().unwrap();
    let path = receipt["copy_path"].clone();
    finished(&mut drawer, parent);
    wait_until("the note about suggested replies", || {
        resume(&mut drawer, parent).to_string().contains("suggested replies")
    });
    let before = resume(&mut drawer, parent);
    assert_eq!(before["title"], "Book notes", "{before}");
    call(&mut drawer, json!({"op":"instances"}));
    call(&mut drawer, json!({"op":"models","instance":"fixture","cwd":path}));
    let threads = list(&mut drawer).len();
    let ask = json!({"op":"ask-side","draft_key":format!("{:032x}", 1),"text":"Which chapter?",
        "source":{"thread":parent,"instance":"fixture","cwd":path,"model":before["model"],
            "effort":before["effort"],"project":project}});
    let reply = call(&mut drawer, ask);
    assert_eq!(reply["code"], "refused", "{reply}");
    assert_eq!(
        reply["message"],
        "Side isn’t available in a managed copy yet. Ask in the thread or start a new thread."
    );
    assert!(!dir.0.join("review-opened").exists());
    assert_eq!(list(&mut drawer).len(), threads);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let sides: i64 = db
        .query_row("SELECT count(*) FROM thread_sides", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sides, 0);
    assert_eq!(resume(&mut drawer, parent), before);
    let followup = call(&mut drawer, json!({"op":"send","thread":parent,"text":"Next page"}));
    assert_eq!(followup["reply"], "sent", "{followup}");
    assert_eq!(text_of(&turn_events(&mut drawer, parent, 2)), "answered");
}
